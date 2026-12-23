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

/// The WAN token admission gate: consulted for unpaired nodes; `Some(())`
/// admits (and is expected to consume) the presented token.
pub type TokenAdmission<'a> = &'a (dyn Fn(&str) -> Option<()> + Sync);

/// Verify a presented hello against the issued nonce and the allowlist.
///
/// Checks in order: protocol version, pairing, signature — so the error an
/// operator sees names the most fundamental problem.
pub fn verify_hello(
    hello: &Hello,
    nonce: &str,
    allowlist: &Allowlist,
) -> Result<HelloAck, RpcError> {
    verify_hello_ext(hello, nonce, allowlist, None).map(|(ack, _)| ack)
}

/// Verify a hello, admitting unpaired nodes that present a valid pairing
/// token (WAN pairing: the controller invites, the token is the invitation).
///
/// `token_admission` is consulted **only** for nodes not on the allowlist;
/// `Some(())` admits, `None` rejects. It is expected to *consume* the token
/// (single use) — a hello whose signature then fails has spent the token,
/// which is honest: the holder proved nothing but possession of the invite.
pub fn verify_hello_ext(
    hello: &Hello,
    nonce: &str,
    allowlist: &Allowlist,
    token_admission: Option<TokenAdmission<'_>>,
) -> Result<(HelloAck, Option<String>), RpcError> {
    if !is_version_supported(hello.protocol_version) {
        return Err(RpcError::new(
            error_code::UNSUPPORTED_VERSION,
            format!(
                "node speaks protocol v{}; this build supports up to v{}",
                hello.protocol_version, PROTOCOL_VERSION
            ),
        ));
    }
    // Pairing: the allowlist, or a valid one-time token for unknown nodes.
    let mut paired_via_token = None;
    if !allowlist.is_paired(&hello.node_id) {
        let token = hello.pair_token.as_deref().ok_or_else(|| {
            RpcError::new(
                error_code::NOT_PAIRED,
                "node id is not on the pairing allowlist",
            )
        })?;
        match token_admission {
            Some(admit) if admit(token).is_some() => {}
            _ => {
                return Err(RpcError::new(
                    error_code::NOT_PAIRED,
                    "pairing token is invalid, expired, or already used",
                ))
            }
        }
        paired_via_token = Some(token.to_string());
    }
    NodeIdentity::verify(&hello.node_id, nonce, &hello.signature).map_err(|e| {
        RpcError::new(
            error_code::AUTH_FAILED,
            format!("identity proof failed: {e:?}"),
        )
    })?;
    let ack = HelloAck {
        protocol_version: hello.protocol_version,
        session_id: random_nonce(),
    };
    Ok((ack, paired_via_token))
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
    controller_handshake_ext(session, allowlist, None)
        .await
        .map(|(hello, ack, _)| (hello, ack))
}

/// Controller side with WAN token pairing: unpaired nodes may present a
/// one-time pairing token (see [`verify_hello_ext`]). The third tuple element
/// is the token that admitted the node — the caller persists the pairing it
/// just witnessed.
pub async fn controller_handshake_ext(
    session: &Session,
    allowlist: &Allowlist,
    token_admission: Option<TokenAdmission<'_>>,
) -> Result<(Hello, HelloAck, Option<String>), RpcError> {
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

    match verify_hello_ext(&hello, &nonce, allowlist, token_admission) {
        Ok((ack, paired_via_token)) => {
            session.respond(
                request.id,
                serde_json::to_value(&ack).expect("ack is valid JSON"),
            )?;
            Ok((hello, ack, paired_via_token))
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
    node_handshake_ext(session, identity, node_name, kind, capabilities, None).await
}

/// Node side presenting a one-time WAN pairing token so a controller that
/// has never seen this node can pair it on the spot.
pub async fn node_handshake_ext(
    session: &Session,
    identity: &NodeIdentity,
    node_name: &str,
    kind: NodeKind,
    capabilities: NodeCapabilities,
    pair_token: Option<String>,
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
        pair_token,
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
            pair_token: None,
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

    #[test]
    fn token_pairs_unpaired_nodes_and_is_consulted_only_when_needed() {
        let identity = NodeIdentity::generate();
        let stranger = NodeIdentity::generate();
        let mut allowlist = Allowlist::new();
        allowlist.pair(&identity.node_id(), "workshop");

        // The admission gate: knows exactly one token.
        let admit = |token: &str| -> Option<()> {
            if token == "good-token" {
                Some(())
            } else {
                None
            }
        };

        // Unpaired + valid token → admitted, and the token rides back.
        let mut hello = hello_from(&stranger, "nonce", 1);
        hello.pair_token = Some("good-token".into());
        let (_ack, used) = verify_hello_ext(&hello, "nonce", &allowlist, Some(&admit)).unwrap();
        assert_eq!(used.as_deref(), Some("good-token"));

        // Unpaired + bad token → NOT_PAIRED.
        let mut bad = hello.clone();
        bad.pair_token = Some("bad-token".into());
        let err = verify_hello_ext(&bad, "nonce", &allowlist, Some(&admit)).unwrap_err();
        assert_eq!(err.code, error_code::NOT_PAIRED);

        // Unpaired + no token → NOT_PAIRED (the classic path).
        let err = verify_hello_ext(
            &hello_from(&stranger, "nonce", 1),
            "nonce",
            &allowlist,
            Some(&admit),
        )
        .unwrap_err();
        assert_eq!(err.code, error_code::NOT_PAIRED);

        // No admission gate configured at all → tokens mean nothing.
        let err = verify_hello_ext(&hello, "nonce", &allowlist, None).unwrap_err();
        assert_eq!(err.code, error_code::NOT_PAIRED);

        // Already-paired node: the token is ignored, nothing reported used.
        let mut paired_hello = hello_from(&identity, "nonce", 1);
        paired_hello.pair_token = Some("never-consumed".into());
        let (_ack, used) =
            verify_hello_ext(&paired_hello, "nonce", &allowlist, Some(&admit)).unwrap();
        assert_eq!(used, None, "paired nodes do not consume tokens");

        // Token does not excuse a bad signature.
        let mut forged = hello.clone();
        forged.pair_token = Some("good-token".into());
        forged.signature = identity.sign("nonce"); // wrong key over stranger's id
        let err = verify_hello_ext(&forged, "nonce", &allowlist, Some(&admit)).unwrap_err();
        assert_eq!(err.code, error_code::AUTH_FAILED);
    }

    #[tokio::test]
    async fn token_pairing_over_a_websocket_end_to_end() {
        let listener = crate::transport::Listener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        // The controller knows no one; one token invites one node.
        let controller = tokio::spawn(async move {
            let (session, _) = listener.accept().await.unwrap();
            let admit = |token: &str| -> Option<()> { (token == "invite").then_some(()) };
            controller_handshake_ext(&session, &Allowlist::new(), Some(&admit)).await
        });

        let identity = NodeIdentity::generate();
        let node_session = crate::transport::Session::connect(&format!("ws://{addr}"))
            .await
            .unwrap();
        let ack = node_handshake_ext(
            &node_session,
            &identity,
            "wan box",
            NodeKind::Peer,
            NodeCapabilities::default(),
            Some("invite".into()),
        )
        .await
        .expect("token pairing succeeds");
        assert_eq!(ack.protocol_version, 1);

        let (_hello, _ack, used) = controller.await.unwrap().expect("controller accepts");
        assert_eq!(used.as_deref(), Some("invite"));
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
