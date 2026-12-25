//! TLS provider bootstrap.
//!
//! reqwest 0.13 is built with `rustls-no-provider`: the rustls crypto
//! provider must be installed by the application before the first client is
//! built, or client construction panics. Crosstrees standardizes on `ring`
//! across the fleet stack (rcgen, tokio-rustls, rustls), so this module
//! installs ring as the process-wide rustls default. Root certificates come
//! from the platform verifier that reqwest enables alongside the feature.

use std::sync::Once;

static INSTALL: Once = Once::new();

/// Install the ring crypto provider as rustls' process-wide default.
/// Idempotent; safe to call from every client construction site.
//
// ring's default_provider is deprecated since rustls 0.23.48 because ring
// lacks post-quantum key agreement. Crosstrees standardizes on ring across
// the whole fleet stack (rcgen, tokio-rustls, rustls), so we keep it here
// for consistency; a stack-wide move to aws-lc-rs is a separate effort.
#[allow(deprecated)]
pub fn ensure_ring_provider() {
    INSTALL.call_once(|| {
        // A provider may already be installed by another bootstrap path;
        // rustls surfaces genuine failures at client construction time.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}
