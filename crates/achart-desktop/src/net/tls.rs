//! TLS for the network: rustls with ring's cryptography, checking certificates with the
//! operating system's verifier (ADR 0072).

use std::sync::{Arc, OnceLock};

use achart_abi::HostError;
use rustls::client::WantsClientCert;
use rustls::crypto::CryptoProvider;
use rustls::{ClientConfig, ConfigBuilder};
use rustls_platform_verifier::BuilderVerifierExt;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use super::failed;

/// The TLS settings every connection shares: one ring provider, which ureq builds its client
/// settings from, and one rustls `ClientConfig` for `WebSocket`s, built on first use.
#[derive(Debug)]
pub(super) struct Tls {
    provider: Arc<CryptoProvider>,
    /// Building it asks the system for its verifier, which may fail, so a failure is kept
    /// and fails each secure WebSocket with its message. The network's tests set one that
    /// trusts their server.
    pub(super) websocket: OnceLock<Result<Arc<ClientConfig>, String>>,
}

impl Tls {
    pub(super) fn new() -> Self {
        Self {
            provider: Arc::new(ring_provider()),
            websocket: OnceLock::new(),
        }
    }

    /// ureq's TLS settings: rustls on the shared provider, with the platform verifier. ureq
    /// builds its `ClientConfig` from them once per agent.
    pub(super) fn for_ureq(&self) -> TlsConfig {
        TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::clone(&self.provider))
            .root_certs(RootCerts::PlatformVerifier)
            .build()
    }

    /// The client settings for a secure WebSocket.
    ///
    /// # Errors
    ///
    /// A failure if the system's verifier can't be set up.
    pub(super) fn websocket(&self) -> Result<Arc<ClientConfig>, HostError> {
        self.websocket
            .get_or_init(|| build_client_config(&self.provider).map(Arc::new))
            .clone()
            .map_err(failed)
    }
}

/// ring's provider: its cipher suites and key exchanges.
#[expect(
    deprecated,
    reason = "ring has no post-quantum key exchange, and aws-lc-rs, which has, needs a C toolchain (ADR 0072)"
)]
fn ring_provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// A `ClientConfig` on `provider` that speaks TLS 1.2 and 1.3, checks certificates with the
/// platform verifier, and offers no client certificate.
fn build_client_config(provider: &Arc<CryptoProvider>) -> Result<ClientConfig, String> {
    ClientConfig::builder_with_provider(Arc::clone(provider))
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .and_then(BuilderVerifierExt::with_platform_verifier)
        .map(ConfigBuilder::<ClientConfig, WantsClientCert>::with_no_client_auth)
        .map_err(|error| format!("TLS couldn't be set up: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ureq_and_websockets_share_rings_provider_and_the_platform_verifier() {
        let tls = Tls::new();
        let ureq = tls.for_ureq();
        assert_eq!(ureq.provider(), TlsProvider::Rustls, "ureq uses rustls");
        assert!(
            matches!(ureq.root_certs(), RootCerts::PlatformVerifier),
            "ureq checks certificates with the platform verifier"
        );
        assert!(!ureq.disable_verification(), "ureq checks certificates");
        let shared = ureq.unversioned_rustls_crypto_provider().as_ref().unwrap();
        assert!(
            Arc::ptr_eq(shared, &tls.provider),
            "ureq gets the shared provider"
        );
        let websocket = tls.websocket().unwrap();
        assert!(
            Arc::ptr_eq(websocket.crypto_provider(), &tls.provider),
            "WebSockets get the shared provider"
        );
        assert!(
            Arc::ptr_eq(&websocket, &tls.websocket().unwrap()),
            "every WebSocket shares one config"
        );
    }

    #[test]
    fn the_provider_is_rings_and_offers_no_client_certificate() {
        let tls = Tls::new();
        let ring = ring_provider();
        assert_eq!(
            tls.provider.cipher_suites.len(),
            ring.cipher_suites.len(),
            "the provider is ring's"
        );
        let config = tls.websocket().unwrap();
        assert!(
            config.alpn_protocols.is_empty(),
            "a WebSocket offers no ALPN protocol"
        );
        assert!(
            !config.client_auth_cert_resolver.has_certs(),
            "no client certificate is offered"
        );
    }
}
