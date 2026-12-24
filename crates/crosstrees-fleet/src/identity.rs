//! Node identity keys (ADR 0016).
//!
//! Pairing establishes a long-lived Ed25519 identity per node; the fleet's
//! trust anchor is the pairing event, and sessions prove key possession by
//! signing a controller-issued challenge nonce. Identities are hex-encoded so
//! operators can verify fingerprints out-of-band (WAN pairing UX), and the
//! node id **is** the public-key fingerprint — identity and address are one
//! thing, which keeps the pairing allowlist self-describing.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

/// A node's long-lived identity key.
#[derive(Clone)]
pub struct NodeIdentity {
    signing: SigningKey,
}

/// Manual Debug: show the public node id only — never the signing key.
impl std::fmt::Debug for NodeIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeIdentity")
            .field("node_id", &self.node_id())
            .finish()
    }
}

impl NodeIdentity {
    /// Generate a fresh random identity.
    pub fn generate() -> Self {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret)
            .expect("system RNG must be available for identity key generation");
        Self {
            signing: SigningKey::from_bytes(&secret),
        }
    }

    /// Rebuild an identity from its 32-byte signing key.
    pub fn from_signing_bytes(secret: &[u8; 32]) -> Self {
        Self {
            signing: SigningKey::from_bytes(secret),
        }
    }

    /// The signing key bytes (persist in the OS keychain, never SQLite —
    /// ADR 0015/0016).
    pub fn to_signing_bytes(&self) -> [u8; 32] {
        self.signing.to_bytes()
    }

    /// The public verifying key bytes.
    pub fn verifying_bytes(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }

    /// The node id: hex of the verifying key. Doubles as the allowlist key
    /// and the out-of-band fingerprint material.
    pub fn node_id(&self) -> String {
        hex(&self.verifying_bytes())
    }

    /// The short verification code ([`Self::short_code_from_node_id`]): an
    /// SSH-style human-comparable digest of the identity, shown on both
    /// sides at pairing time so the operator confirms the match out-of-band.
    pub fn short_code(&self) -> String {
        Self::short_code_from_node_id(&self.node_id())
            .expect("a fresh identity always yields a code")
    }

    /// Derive the short verification code from a hex node id. Format:
    /// `xxxx-xxxx` — the first four bytes of SHA-256 over the *decoded*
    /// public key, hex-encoded. Deterministic on both sides; not a secret
    /// (the public key is), just a digest an operator can compare by eye.
    pub fn short_code_from_node_id(node_id: &str) -> Option<String> {
        let key = hex_decode(node_id)?;
        if key.len() != 32 {
            return None;
        }
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(&key);
        Some(format!(
            "{:02x}{:02x}-{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3]
        ))
    }

    /// Sign a challenge nonce; the controller verifies against [`Self::node_id`].
    pub fn sign(&self, nonce: &str) -> String {
        let signature: Signature = self.signing.sign(nonce.as_bytes());
        hex(&signature.to_bytes())
    }

    /// Verify a signature over a nonce against a node id (hex public key).
    pub fn verify(node_id: &str, nonce: &str, signature_hex: &str) -> Result<(), VerifyError> {
        let key_bytes = hex_decode(node_id).ok_or(VerifyError::BadNodeId)?;
        if key_bytes.len() != 32 {
            return Err(VerifyError::BadNodeId);
        }
        let mut key_arr = [0u8; 32];
        key_arr.copy_from_slice(&key_bytes);
        let verifying = VerifyingKey::from_bytes(&key_arr).map_err(|_| VerifyError::BadNodeId)?;

        let sig_bytes = hex_decode(signature_hex).ok_or(VerifyError::BadSignature)?;
        if sig_bytes.len() != 64 {
            return Err(VerifyError::BadSignature);
        }
        let mut sig_arr = [0u8; 64];
        sig_arr.copy_from_slice(&sig_bytes);
        let signature = Signature::from_bytes(&sig_arr);

        verifying
            .verify(nonce.as_bytes(), &signature)
            .map_err(|_| VerifyError::BadSignature)
    }
}

/// Load the signing key from `path`, generating and persisting it on first
/// run (file mode 600 on unix). Shared by the node CLI and the controller
/// app: a machine's worker identity is its default identity file, so the
/// controller can recognise — and refuse — a node that is *this machine*.
/// One worker per machine: the controller and a locally-run node share the
/// same identity by construction, which is exactly what makes the
/// self-pairing guard enforceable.
pub fn load_or_create_identity(path: &std::path::Path) -> Result<NodeIdentity, String> {
    if path.exists() {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read identity file {}: {e}", path.display()))?;
        let hex = text.trim();
        if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!(
                "identity file {} must hold exactly 64 hex characters",
                path.display()
            ));
        }
        let mut secret = [0u8; 32];
        for (i, pair) in hex.as_bytes().chunks(2).enumerate() {
            let hi = (pair[0] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = (pair[1] as char).to_digit(16).unwrap_or(0) as u8;
            secret[i] = hi * 16 + lo;
        }
        Ok(NodeIdentity::from_signing_bytes(&secret))
    } else {
        let identity = NodeIdentity::generate();
        let hex = identity
            .to_signing_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        std::fs::write(path, format!("{hex}\n"))
            .map_err(|e| format!("cannot write identity file {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(identity)
    }
}

/// Why an identity proof failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    /// The presented node id is not a valid hex Ed25519 public key.
    BadNodeId,
    /// The signature does not verify against the node id over the nonce.
    BadSignature,
}

/// Decode a hex node id back to its 32-byte verifying key (the TLS pin
/// material is derived from this — see [`crate::tls`]).
pub fn decode_node_id(node_id: &str) -> Option<Vec<u8>> {
    hex_decode(node_id)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push((hi * 16 + lo) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_round_trip() {
        let identity = NodeIdentity::generate();
        let sig = identity.sign("nonce-123");
        NodeIdentity::verify(&identity.node_id(), "nonce-123", &sig).unwrap();
    }

    #[test]
    fn wrong_nonce_or_signature_is_rejected() {
        let identity = NodeIdentity::generate();
        let sig = identity.sign("nonce-123");
        assert!(NodeIdentity::verify(&identity.node_id(), "other", &sig).is_err());
        assert!(NodeIdentity::verify(&identity.node_id(), "nonce-123", &sig[..63]).is_err());
    }

    #[test]
    fn malformed_node_ids_and_signatures_are_rejected() {
        assert!(NodeIdentity::verify("not-hex!!", "n", "ab").is_err());
        assert!(NodeIdentity::verify("abcd", "n", "ab").is_err()); // too short for a key
        let identity = NodeIdentity::generate();
        assert!(NodeIdentity::verify(&identity.node_id(), "n", "zz").is_err());
    }

    #[test]
    fn identities_survive_persistence_round_trip() {
        let identity = NodeIdentity::generate();
        let restored = NodeIdentity::from_signing_bytes(&identity.to_signing_bytes());
        assert_eq!(identity.node_id(), restored.node_id());
        let sig = restored.sign("nonce");
        NodeIdentity::verify(&identity.node_id(), "nonce", &sig).unwrap();
    }

    #[test]
    fn node_id_is_stable_hex_of_the_public_key() {
        let identity = NodeIdentity::generate();
        let id = identity.node_id();
        assert_eq!(id.len(), 64);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn identity_file_round_trip_and_creation() {
        let dir = std::env::temp_dir().join(format!(
            "crosstrees-identity-test-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("node-identity.hex");
        // First load creates and persists.
        let identity = load_or_create_identity(&path).unwrap();
        assert!(path.exists());
        // Second load yields the same identity (stable machine worker).
        let again = load_or_create_identity(&path).unwrap();
        assert_eq!(identity.node_id(), again.node_id());
        // Garbage content is rejected, not silently replaced.
        std::fs::write(&path, "nope\n").unwrap();
        assert!(load_or_create_identity(&path).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn short_code_is_deterministic_and_shape_safe() {
        let identity = NodeIdentity::generate();
        let id = identity.node_id();
        let code = identity.short_code();
        assert_eq!(code, NodeIdentity::short_code_from_node_id(&id).unwrap());
        // Restored identity yields the same code (both sides derive alike).
        let restored = NodeIdentity::from_signing_bytes(&identity.to_signing_bytes());
        assert_eq!(restored.short_code(), code);
        assert_eq!(code.len(), 9); // xxxx-xxxx
        assert_eq!(code.as_bytes()[4], b'-');
        // Garbage ids yield no code.
        assert!(NodeIdentity::short_code_from_node_id("nope").is_none());
        assert!(NodeIdentity::short_code_from_node_id(&"ab".repeat(16)).is_none());
    }
}
