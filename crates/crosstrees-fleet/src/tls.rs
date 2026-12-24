//! TLS for fleet links (`wss://`, ADR 0016/0020).
//!
//! The trust anchor stays the pairing event and the Ed25519 node identity —
//! TLS here encrypts the link and authenticates the peer at the transport
//! layer with the *same* identity, not a separate CA hierarchy:
//!
//! - A node's certificate is **self-signed by its own Ed25519 identity key**,
//!   so the certificate's SubjectPublicKeyInfo *is* the identity public key.
//!   Both DER structures are fixed, deterministic encodings of the 32 key
//!   bytes — anyone holding a peer's node id can compute what its certificate
//!   must look like without any extra exchange.
//! - The client therefore verifies with a **pinned-identity verifier**: it
//!   accepts a certificate only when its SPKI equals the SPKI derived from the
//!   expected node id, and verifies the TLS 1.3 handshake signatures with the
//!   ring provider. TLS 1.2 is not offered.
//! - The authenticated challenge-response handshake (ADR 0016) still runs on
//!   top; TLS is transport encryption + peer authentication at the socket,
//!   never the anchor of trust.
//!
//! Plaintext `ws://` remains available for loopback/LAN setups where the
//! operator accepts the plaintext posture; `wss://` is the WAN posture.

use std::net::SocketAddr;
use std::sync::Arc;

use crosstrees_protocol::jsonrpc::{error_code, RpcError};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ClientConfig, ServerConfig, SignatureScheme};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::client::TlsStream as ClientTlsStream;
use tokio_rustls::server::TlsStream as ServerTlsStream;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::{accept_async, client_async, WebSocketStream};

use crate::identity::NodeIdentity;

/// Only TLS 1.3 is offered: the pinned verifier checks TLS 1.3 handshake
/// signatures; there is no TLS 1.2 path to maintain.
const TLS_1_3: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];

/// The ring provider — the same crypto rustls uses process-wide via reqwest.
/// Marked deprecated upstream only for missing post-quantum KX, which fleet
/// links do not need in v1.
fn ring_provider() -> rustls::crypto::CryptoProvider {
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
}

/// The DER `SubjectPublicKeyInfo` for an Ed25519 public key (RFC 8410):
/// `SEQUENCE { SEQUENCE { OID 1.3.101.112 }, BIT STRING { 0x00, key } }`.
/// Deterministic — the same key always yields these bytes, on both sides.
fn spki_der_for_ed25519(public_key: &[u8; 32]) -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2a, // SEQUENCE (42)
        0x30, 0x05, //   SEQUENCE (5) — AlgorithmIdentifier
        0x06, 0x03, 0x2b, 0x65, 0x70, //     OID 1.3.101.112 (Ed25519)
        0x03, 0x21, 0x00, //   BIT STRING (33): unused bits 0x00 + key
    ];
    der.extend_from_slice(public_key);
    der
}

/// The PKCS#8 encoding of an Ed25519 signing key from its 32-byte seed
/// (RFC 5208 PrivateKeyInfo with the RFC 8410 key wrapping ring expects),
/// so rcgen can wrap the identity key it already has.
fn pkcs8_der_for_ed25519(seed: &[u8; 32]) -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, // SEQUENCE (46) — PrivateKeyInfo
        0x02, 0x01, 0x00, //   INTEGER 0 (version)
        0x30, 0x05, //   SEQUENCE (5) — AlgorithmIdentifier
        0x06, 0x03, 0x2b, 0x65, 0x70, //     OID 1.3.101.112 (Ed25519)
        0x04, 0x22, //   OCTET STRING (34) — the curve key below
        0x04, 0x20, //     OCTET STRING (32) — the seed
    ];
    der.extend_from_slice(seed);
    der
}

/// The SPKI DER that a node id's certificate must carry.
fn expected_spki_from_node_id(node_id: &str) -> Result<Vec<u8>, RpcError> {
    let key = crate::identity::decode_node_id(node_id).ok_or_else(|| {
        RpcError::new(
            error_code::INVALID_PARAMS,
            format!("not a node id: {node_id:?}"),
        )
    })?;
    if key.len() != 32 {
        return Err(RpcError::new(
            error_code::INVALID_PARAMS,
            format!("not a node id: {node_id:?}"),
        ));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&key);
    Ok(spki_der_for_ed25519(&arr))
}

/// A node's TLS material: its certificate and key, both derived from (and
/// bound to) its Ed25519 node identity.
pub struct NodeTlsMaterial {
    cert_der: Vec<u8>,
    key_pkcs8_der: Vec<u8>,
}

impl NodeTlsMaterial {
    /// Build the node's self-signed certificate from its identity: signed by
    /// the identity key, carrying the identity public key.
    pub fn for_identity(identity: &NodeIdentity) -> Result<Self, RpcError> {
        let bad = |m: String| RpcError::new(error_code::INTERNAL_ERROR, m);
        let pkcs8 = pkcs8_der_for_ed25519(&identity.to_signing_bytes());
        let key = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(
            &rustls::pki_types::PrivatePkcs8KeyDer::from(pkcs8.clone()),
            &rcgen::PKCS_ED25519,
        )
        .map_err(|e| bad(format!("identity key is not a usable Ed25519 key: {e}")))?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())
            .map_err(|e| bad(format!("certificate params: {e}")))?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, identity.node_id());
        let cert = params
            .self_signed(&key)
            .map_err(|e| bad(format!("self-signing the node certificate: {e}")))?;
        Ok(Self {
            cert_der: cert.der().to_vec(),
            key_pkcs8_der: key.serialize_der(),
        })
    }

    /// The certificate's SPKI — equal to the SPKI of the identity public key
    /// (the binding this module exists for).
    pub fn cert_spki(&self) -> Result<Vec<u8>, RpcError> {
        let cert_der = CertificateDer::from(self.cert_der.clone());
        let parsed = webpki::EndEntityCert::try_from(&cert_der).map_err(|e| {
            RpcError::new(
                error_code::INTERNAL_ERROR,
                format!("own certificate is malformed: {e}"),
            )
        })?;
        Ok(parsed.subject_public_key_info().as_ref().to_vec())
    }

    /// A rustls server configuration presenting this material.
    pub fn server_config(&self) -> Result<ServerConfig, RpcError> {
        let bad = |m: String| RpcError::new(error_code::INTERNAL_ERROR, m);
        let signing_key = rustls::crypto::ring::sign::any_supported_type(
            &PrivateKeyDer::try_from(self.key_pkcs8_der.clone())
                .map_err(|e| bad(format!("server key: {e}")))?,
        )
        .map_err(|e| bad(format!("server signing key: {e}")))?;
        let certified = CertifiedKey::new(
            vec![CertificateDer::from(self.cert_der.clone())],
            signing_key,
        );
        let config = ServerConfig::builder_with_provider(Arc::new(ring_provider()))
            .with_protocol_versions(TLS_1_3)
            .map_err(|e| bad(format!("protocol versions: {e}")))?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(FixedCert {
                certified: Arc::new(certified),
            }));
        Ok(config)
    }

    /// The client-side configuration that pins `expected_node_id`: the link
    /// is only established if the peer's certificate carries that identity's
    /// public key.
    pub fn pinned_client_config(expected_node_id: &str) -> Result<ClientConfig, RpcError> {
        let bad = |m: String| RpcError::new(error_code::INTERNAL_ERROR, m);
        let expected_spki = expected_spki_from_node_id(expected_node_id)?;
        let config = ClientConfig::builder_with_provider(Arc::new(ring_provider()))
            .with_protocol_versions(TLS_1_3)
            .map_err(|e| bad(format!("protocol versions: {e}")))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedIdentity { expected_spki }))
            .with_no_client_auth();
        Ok(config)
    }
}

/// A resolver that always presents the node's own certificate.
#[derive(Debug)]
struct FixedCert {
    certified: Arc<CertifiedKey>,
}

impl ResolvesServerCert for FixedCert {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.certified.clone())
    }
}

/// Accepts a certificate only when it carries the pinned identity's public
/// key. Chain validation, expiry, and hostnames are deliberately not
/// consulted: the pin *is* the trust decision, and the identity is already
/// in the pairing allowlist (ADR 0016).
#[derive(Debug)]
struct PinnedIdentity {
    expected_spki: Vec<u8>,
}

impl ServerCertVerifier for PinnedIdentity {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let parsed = webpki::EndEntityCert::try_from(end_entity)
            .map_err(|_| rustls::Error::General("peer certificate is malformed".into()))?;
        if parsed.subject_public_key_info().as_ref() == self.expected_spki.as_slice() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "peer certificate does not carry the pinned node identity".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // TLS 1.2 is never negotiated (TLS_1_3 only); unreachable.
        Err(rustls::Error::General("TLS 1.2 is not supported".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let provider = ring_provider();
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

/// A TLS listener: peer connections are wrapped in TLS (server side) before
/// the WebSocket handshake.
pub struct TlsListener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
}

impl TlsListener {
    /// Bind a TLS listener presenting `identity`'s certificate.
    pub async fn bind(addr: &str, identity: &NodeIdentity) -> Result<Self, RpcError> {
        let material = NodeTlsMaterial::for_identity(identity)?;
        let tcp = TcpListener::bind(addr)
            .await
            .map_err(|e| RpcError::new(error_code::INTERNAL_ERROR, format!("bind failed: {e}")))?;
        Ok(Self {
            tcp,
            acceptor: TlsAcceptor::from(Arc::new(material.server_config()?)),
        })
    }

    /// The bound address (useful with port 0 in tests).
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.tcp.local_addr()
    }

    /// Wait for the next peer. A failed TLS or WebSocket handshake rejects
    /// that one connection and keeps listening.
    pub async fn accept(
        &self,
    ) -> Result<(WebSocketStream<ServerTlsStream<TcpStream>>, SocketAddr), RpcError> {
        loop {
            let (stream, addr) = self.tcp.accept().await.map_err(|e| {
                RpcError::new(error_code::INTERNAL_ERROR, format!("accept failed: {e}"))
            })?;
            if let Ok(tls) = self.acceptor.accept(stream).await {
                if let Ok(ws) = accept_async(tls).await {
                    return Ok((ws, addr));
                }
            }
            // Unpinned (or plaintext) peer: rejected, keep listening.
        }
    }
}

/// Dial a peer over TLS and hand back the upgraded socket once the WebSocket
/// handshake completes. The peer's certificate must carry
/// `expected_node_id`'s public key or the connection fails.
pub async fn connect_tls(
    addr: &str,
    expected_node_id: &str,
) -> Result<WebSocketStream<ClientTlsStream<TcpStream>>, RpcError> {
    let bad = |m: String| RpcError::new(error_code::INTERNAL_ERROR, m);
    let host_port = addr
        .trim_start_matches("wss://")
        .trim_start_matches("ws://")
        .trim_end_matches('/');
    let config = NodeTlsMaterial::pinned_client_config(expected_node_id)?;
    let stream = TcpStream::connect(host_port)
        .await
        .map_err(|e| bad(format!("connect to {host_port} failed: {e}")))?;
    let domain =
        ServerName::try_from("crosstrees.peer").map_err(|e| bad(format!("server name: {e}")))?;
    let tls = TlsConnector::from(Arc::new(config))
        .connect(domain, stream)
        .await
        .map_err(|e| {
            bad(format!(
                "TLS handshake with {host_port} failed (is {expected_node_id} the peer's identity?): {e}"
            ))
        })?;
    let (ws, _upgrade_response) = client_async(format!("wss://{host_port}/"), tls)
        .await
        .map_err(|e| bad(format!("websocket handshake failed: {e}")))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::Session;
    use crosstrees_protocol::jsonrpc::Incoming;
    use serde_json::json;
    use tokio_tungstenite::connect_async;

    #[test]
    fn spki_template_matches_rcgen_for_the_same_key() {
        // The DER template must equal what rcgen produces for a key with the
        // same public bytes — otherwise pinning would compare different forms.
        let seed: [u8; 32] = [7u8; 32];
        let public = NodeIdentity::from_signing_bytes(&seed).verifying_bytes();
        let key = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(
            &rustls::pki_types::PrivatePkcs8KeyDer::from(pkcs8_der_for_ed25519(&seed)),
            &rcgen::PKCS_ED25519,
        )
        .unwrap();
        use rcgen::PublicKeyData as _;
        assert_eq!(key.subject_public_key_info(), spki_der_for_ed25519(&public));
    }

    #[test]
    fn certificate_is_bound_to_the_identity_key() {
        let identity = NodeIdentity::generate();
        let material = NodeTlsMaterial::for_identity(&identity).unwrap();
        // The cert's SPKI is exactly the SPKI derived from the node id — the
        // property that lets both sides pin without an extra exchange.
        assert_eq!(
            material.cert_spki().unwrap(),
            expected_spki_from_node_id(&identity.node_id()).unwrap()
        );
    }

    #[tokio::test]
    async fn wss_round_trips_with_the_pinned_identity() {
        let server_identity = NodeIdentity::generate();
        let listener = TlsListener::bind("127.0.0.1:0", &server_identity)
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move { listener.accept().await.unwrap() });

        let client_ws = connect_tls(&format!("wss://{addr}"), &server_identity.node_id())
            .await
            .unwrap();
        let (server, server_addr) = accept.await.unwrap();
        assert!(server_addr.ip().is_loopback());

        let client = Session::from_socket(client_ws);
        let server = Session::from_socket(server);
        let server_task = tokio::spawn(async move {
            match server.next_incoming().await {
                Some(Incoming::Request(req)) => {
                    server.respond(req.id, json!({"ok": true})).unwrap();
                }
                other => panic!("expected a request, got {other:?}"),
            }
        });
        let result = client.call("ping", json!({})).await.unwrap();
        assert_eq!(result, json!({"ok": true}));
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn wss_rejects_the_wrong_pinned_identity() {
        let server_identity = NodeIdentity::generate();
        let stranger = NodeIdentity::generate();
        let listener = TlsListener::bind("127.0.0.1:0", &server_identity)
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        // Serve the connection so the client actually receives the server's
        // certificate and can reject it (a TCP connect alone would just hang).
        let accept = tokio::spawn(async move { listener.accept().await });
        let dial = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            connect_tls(&format!("wss://{addr}"), &stranger.node_id()),
        )
        .await;
        accept.abort();
        let err = dial
            .expect("the handshake must fail, not hang")
            .expect_err("a stranger's certificate must not pass the pin");
        assert!(err.message.contains("TLS handshake"), "{}", err.message);
    }

    #[tokio::test]
    async fn plaintext_client_cannot_reach_a_tls_listener() {
        let server_identity = NodeIdentity::generate();
        let listener = TlsListener::bind("127.0.0.1:0", &server_identity)
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        // A plaintext ws:// dial against the TLS listener must fail (the TLS
        // handshake never completes), not silently succeed.
        let dial = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            connect_async(format!("ws://{addr}")),
        )
        .await;
        match dial {
            Err(_elapsed) => {} // hung handshake: still "cannot reach"
            Ok(Err(_)) => {}    // refused/error: the expected outcome
            Ok(Ok(_)) => panic!("plaintext connected to a TLS listener"),
        }
    }

    #[test]
    fn not_a_node_id_is_rejected() {
        assert!(expected_spki_from_node_id("nope").is_err());
        let identity = NodeIdentity::generate();
        assert!(expected_spki_from_node_id(&identity.node_id()).is_ok());
    }
}
