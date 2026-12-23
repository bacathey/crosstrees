//! Authenticated session handshake (ADR 0016/0020).
//!
//! The controller-side [`controller_handshake`] issues a one-shot nonce as an
//! `auth.challenge` notification; the node answers with a `hello` **call**
//! whose `Hello.signature` proves possession of the paired identity key over
//! that nonce. The controller checks, in order: protocol version, pairing
//! allowlist, signature — answering `HelloAck` on success or a JSON-RPC
//! error (`UNSUPPORTED_VERSION` / `NOT_PAIRED` / `AUTH_FAILED`) on failure.
//!
//! The challenge rides as a notification (not a request) so the whole dance
//! uses only `notify` + `call`: one request, one response, no orphan frames.
//! Rejection reasons surface to the controller as errors to log and audit;
//! the node simply sees the failed call (or a closed socket).

use std::collections::HashMap;

use serde_json::json;

use crosstrees_protocol::jsonrpc::{error_code, Incoming, RpcError};
use crosstrees_protocol::messages::{
    is_version_supported, method, AuthChallenge, Hello, HelloAck, NodeCapabilities, NodeKind,
    PROTOCOL_VERSION,
};

use crate::identity::NodeIdentity;
use crate::transport::Session;

/// Generate a one-shot handshake nonce (32 random bytes, hex).
pub fn random_nonce() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("system RNG must be available for nonces");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The pairing allowlist: which node ids may connect. Membership **is**
/// revocation (ADR 0016) — a departed node is removed, not just disconnected.
/// A node id is the hex of its Ed25519 public key, so the allowlist is
/// self-describing.
#[derive(Debug, Clone, Default)]
pub struct Allowlist {
    paired: HashMap<String, String>,
}

impl Allowlist {
    /// An empty allowlist: nobody is paired yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pair a node id under a human label.
    pub fn pair(&mut self, node_id: &str, label: &str) {
        self.paired.insert(node_id.to_string(), label.to_string());
    }

    /// Remove a node (revocation).
    pub fn unpair(&mut self, node_id: &str) -> Option<String> {
        self.paired.remove(node_id)
    }

    /// The label a paired node id was paired under.
    pub fn label(&self, node_id: &str) -> Option<&str> {
        self.paired.get(node_id).map(String::as_str)
    }

    /// Whether a node id is paired.
    pub fn is_paired(&self, node_id: &str) -> bool {
        self.paired.contains_key(node_id)
    }
}

/// Verify a presented hello against the issued nonce and the allowlist.
///
/// Checks in order: protocol version, pairing, signature — so the error an
/// operator sees names the most fundamental problem.
pub fn verify_hello(
    hello: &Hello,
    nonce: &str,
    allowlist: &Allowlist,
) -> Result<HelloAck, RpcError> {
    if !is_version_supported(hello.protocol_version) {
        return Err(RpcError::new(
            error_code::UNSUPPORTED_VERSION,
            format!(
                "node speaks protocol v{}; this build supports up to v{}",
                hello.protocol_version, PROTOCOL_VERSION
            ),
        ));
    }
    if !allowlist.is_paired(&hello.node_id) {
        return Err(RpcError::new(
            error_code::NOT_PAIRED,
            "node id is not on the pairing allowlist",
        ));
    }
    NodeIdentity::verify(&hello.node_id, nonce, &hello.signature).map_err(|e| {
        RpcError::new(
            error_code::AUTH_FAILED,
            format!("identity proof failed: {e:?}"),
        )
    })?;
    Ok(HelloAck {
        protocol_version: hello.protocol_version,
        session_id: random_nonce(),
    })
}

/// Controller side: challenge a freshly connected peer and verify its hello.
///
/// Returns the verified [`Hello`] and the issued [`HelloAck`] (sent to the
/// node) on success; on failure the node is answered with the JSON-RPC error
/// and the error is returned for the caller to log and audit.
pub async fn controller_handshake(
    session: &Session,
    allowlist: &Allowlist,
) -> Result<(Hello, HelloAck), RpcError> {
    let nonce = random_nonce();
    session.notify(
        method::AUTH_CHALLENGE,
        serde_json::to_value(AuthChallenge {
            nonce: nonce.clone(),
        })
        .expect("challenge is valid JSON"),
    )?;

    let incoming = session.next_incoming().await.ok_or_else(|| {
        RpcError::new(
            error_code::INTERNAL_ERROR,
            "peer disconnected during handshake",
        )
    })?;
    let Incoming::Request(request) = incoming else {
        return Err(RpcError::new(
            error_code::INVALID_REQUEST,
            "expected a hello request after the challenge",
        ));
    };
    if request.method != method::HELLO {
        return Err(RpcError::new(
            error_code::METHOD_NOT_FOUND,
            format!("expected '{}', got '{}'", method::HELLO, request.method),
        ));
    }
    let hello: Hello = serde_json::from_value(request.params.clone().unwrap_or(json!(null)))
        .map_err(|e| RpcError::new(error_code::INVALID_PARAMS, format!("malformed hello: {e}")))?;

    match verify_hello(&hello, &nonce, allowlist) {
        Ok(ack) => {
            session.respond(
                request.id,
                serde_json::to_value(&ack).expect("ack is valid JSON"),
            )?;
            Ok((hello, ack))
        }
        Err(error) => {
            session.respond_err(request.id.clone(), error.clone())?;
            Err(error)
        }
    }
}

/// Node side: answer the controller's challenge with an identity proof and
/// wait for the session ack.
pub async fn node_handshake(
    session: &Session,
    identity: &NodeIdentity,
    node_name: &str,
    kind: NodeKind,
    capabilities: NodeCapabilities,
) -> Result<HelloAck, RpcError> {
    let incoming = session.next_incoming().await.ok_or_else(|| {
        RpcError::new(
            error_code::INTERNAL_ERROR,
            "controller disconnected during handshake",
        )
    })?;
    let Incoming::Notification(note) = incoming else {
        return Err(RpcError::new(
            error_code::INVALID_REQUEST,
            "expected an auth.challenge notification",
        ));
    };
    if note.method != method::AUTH_CHALLENGE {
        return Err(RpcError::new(
            error_code::METHOD_NOT_FOUND,
            format!(
                "expected '{}', got '{}'",
                method::AUTH_CHALLENGE,
                note.method
            ),
        ));
    }
    let challenge: AuthChallenge =
        serde_json::from_value(note.params.clone().unwrap_or(json!(null))).map_err(|e| {
            RpcError::new(
                error_code::INVALID_PARAMS,
                format!("malformed challenge: {e}"),
            )
        })?;

    let hello = Hello {
        protocol_version: PROTOCOL_VERSION,
        node_id: identity.node_id(),
        node_name: node_name.to_string(),
        kind,
        signature: identity.sign(&challenge.nonce),
        capabilities,
    };
    let result = session
        .call(
            method::HELLO,
            serde_json::to_value(&hello).expect("hello is valid JSON"),
        )
        .await?;
    serde_json::from_value(result)
        .map_err(|e| RpcError::new(error_code::INTERNAL_ERROR, format!("malformed ack: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crosstrees_protocol::jsonrpc::error_code;

    fn hello_from(identity: &NodeIdentity, nonce: &str, version: u32) -> Hello {
        Hello {
            protocol_version: version,
            node_id: identity.node_id(),
            node_name: "test box".into(),
            kind: NodeKind::Peer,
            signature: identity.sign(nonce),
            capabilities: NodeCapabilities::default(),
        }
    }

    #[test]
    fn verify_accepts_a_paired_node_with_a_good_signature() {
        let identity = NodeIdentity::generate();
        let mut allowlist = Allowlist::new();
        allowlist.pair(&identity.node_id(), "workshop");
        let ack = verify_hello(&hello_from(&identity, "nonce", 1), "nonce", &allowlist).unwrap();
        assert_eq!(ack.protocol_version, 1);
        assert!(!ack.session_id.is_empty());
    }

    #[test]
    fn verify_rejects_unpaired_bad_signature_and_bad_version() {
        let identity = NodeIdentity::generate();
        let other = NodeIdentity::generate();
        let mut allowlist = Allowlist::new();
        allowlist.pair(&identity.node_id(), "workshop");

        // Unpaired (valid signature, but the id is unknown).
        let err = verify_hello(&hello_from(&other, "nonce", 1), "nonce", &allowlist).unwrap_err();
        assert_eq!(err.code, error_code::NOT_PAIRED);

        // Paired but signing with the wrong key over someone else's id.
        let mut forged = hello_from(&identity, "nonce", 1);
        forged.signature = other.sign("nonce");
        let err = verify_hello(&forged, "nonce", &allowlist).unwrap_err();
        assert_eq!(err.code, error_code::AUTH_FAILED);

        // Signature valid over the wrong nonce.
        let err =
            verify_hello(&hello_from(&identity, "stale", 1), "nonce", &allowlist).unwrap_err();
        assert_eq!(err.code, error_code::AUTH_FAILED);

        // Version the build cannot understand.
        let err =
            verify_hello(&hello_from(&identity, "nonce", 99), "nonce", &allowlist).unwrap_err();
        assert_eq!(err.code, error_code::UNSUPPORTED_VERSION);
    }

    #[test]
    fn unpairing_revokes() {
        let mut allowlist = Allowlist::new();
        let identity = NodeIdentity::generate();
        allowlist.pair(&identity.node_id(), "workshop");
        assert_eq!(
            allowlist.unpair(&identity.node_id()),
            Some("workshop".to_string())
        );
        assert!(!allowlist.is_paired(&identity.node_id()));
        let err = verify_hello(&hello_from(&identity, "n", 1), "n", &allowlist).unwrap_err();
        assert_eq!(err.code, error_code::NOT_PAIRED);
    }

    #[tokio::test]
    async fn full_handshake_over_a_websocket() {
        let listener = crate::transport::Listener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let identity = NodeIdentity::generate();
        let mut allowlist = Allowlist::new();
        allowlist.pair(&identity.node_id(), "test box");
        let allowlist_for_server = allowlist.clone();

        let controller = tokio::spawn(async move {
            let (session, _) = listener.accept().await.unwrap();
            let result = controller_handshake(&session, &allowlist_for_server).await;
            (session, result)
        });

        // Node side: connect and run the node handshake concurrently with the
        // controller's (both wait on each other's messages).
        let node_session = crate::transport::Session::connect(&format!("ws://{addr}"))
            .await
            .unwrap();
        let node = node_handshake(
            &node_session,
            &identity,
            "test box",
            NodeKind::Peer,
            NodeCapabilities::default(),
        )
        .await;
        let ack = node.unwrap();
        assert_eq!(ack.protocol_version, 1);

        let (session, controller_result) = controller.await.unwrap();
        let (hello, controller_ack) = controller_result.unwrap();
        assert_eq!(hello.node_id, identity.node_id());
        assert_eq!(controller_ack.session_id, ack.session_id);
        drop(session);
    }

    #[tokio::test]
    async fn unpaired_node_is_rejected_with_not_paired() {
        let listener = crate::transport::Listener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let controller = tokio::spawn(async move {
            let (session, _) = listener.accept().await.unwrap();
            controller_handshake(&session, &Allowlist::new()).await
        });

        let identity = NodeIdentity::generate();
        let node_session = crate::transport::Session::connect(&format!("ws://{addr}"))
            .await
            .unwrap();
        let err = node_handshake(
            &node_session,
            &identity,
            "stranger",
            NodeKind::Peer,
            NodeCapabilities::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, error_code::NOT_PAIRED);
        let _ = controller.await.unwrap();
    }
}
