//! PromoShot's one HTTPS client. Every download and provider call — voice
//! packages, the SoundFont, music models, speech and transcription — goes
//! through [`agent`] (or [`builder`], for a caller that adds a timeout).
//!
//! The roots are ureq's own bundled set (webpki-roots), so a host with no
//! system certificate store — the iOS app, a bare container — trusts what
//! it always did. On top of them goes the CA a host names, for a network
//! whose proxy re-terminates TLS with its own certificate (issue #30):
//! every PEM certificate in `PROMOSHOT_CA_BUNDLE`, else in `SSL_CERT_FILE`
//! (the variable curl, pip, cargo and OpenSSL already read), else in
//! `CURL_CA_BUNDLE` / `REQUESTS_CA_BUNDLE`. A named file that cannot be
//! read is said once on stderr, not silently skipped.

use std::sync::{Arc, OnceLock};

/// The variables a CA bundle is read from, first set wins.
pub const CA_BUNDLE_VARS: [&str; 4] = [
    "PROMOSHOT_CA_BUNDLE",
    "SSL_CERT_FILE",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
];

/// The shared agent: bundled roots plus the host's CA.
pub fn agent() -> ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| builder().build()).clone()
}

/// An agent builder with the TLS configuration already set, for a caller
/// that needs its own timeouts.
pub fn builder() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_config(tls_config())
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let bundle = CA_BUNDLE_VARS.iter().find_map(|var| {
                std::env::var_os(var)
                    .filter(|v| !v.is_empty())
                    .map(|v| (*var, std::path::PathBuf::from(v)))
            });
            let extra = match &bundle {
                Some((var, path)) => match read_pem(path) {
                    Ok(certs) => certs,
                    Err(e) => {
                        eprintln!(
                            "promo: {var}={}: {e} — using the bundled roots",
                            path.display()
                        );
                        Vec::new()
                    }
                },
                None => Vec::new(),
            };
            let roots = root_store(extra);
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("ring supports the default protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

/// The bundled roots plus `extra`; a certificate rustls cannot parse is
/// skipped (a bundle often carries a few it never needs).
pub fn root_store(extra: Vec<rustls_pki_types::CertificateDer<'static>>) -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    roots.add_parsable_certificates(extra);
    roots
}

/// Every certificate in a PEM file.
pub fn read_pem(
    path: &std::path::Path,
) -> Result<Vec<rustls_pki_types::CertificateDer<'static>>, String> {
    use rustls_pki_types::pem::PemObject;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let certs: Vec<_> = rustls_pki_types::CertificateDer::pem_slice_iter(&bytes)
        .collect::<Result<_, _>>()
        .map_err(|e| format!("not a PEM bundle ({e})"))?;
    if certs.is_empty() {
        return Err("no certificates in it".into());
    }
    Ok(certs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A self-signed CA, as a TLS-intercepting proxy hands out.
    const CA: &str = "-----BEGIN CERTIFICATE-----
MIIBZDCCAQqgAwIBAgIUP6XMnf8htLNGnyml5+QJ7ikzAcIwCgYIKoZIzj0EAwIw
GDEWMBQGA1UEAwwNVGVzdCBQcm94eSBDQTAeFw0yNjExMjgyMzA2NTRaFw0zNjEx
MjUyMzA2NTRaMBgxFjAUBgNVBAMMDVRlc3QgUHJveHkgQ0EwWTATBgcqhkjOPQIB
BggqhkjOPQMBBwNCAASiWoetgOnYbGqXoWBB4gEbzPcLpB2uK0tfI9JaD3FGZg9y
lAdGldsiRIUYXJm3ar6tdQlZb6Zi2zCHZRaj4G2zozIwMDAdBgNVHQ4EFgQUAFsC
RDQqNchFxqKVonCDWGOuEnowDwYDVR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNI
ADBFAiAkzUGXHEjilUU054qKip748fxGHx9/hT0EESbyft8sPQIhAM1UpL0ImZZ5
bG/eh97wxH/b29q7OgAlO07ea0kniOLV
-----END CERTIFICATE-----
";

    #[test]
    fn a_named_bundle_adds_to_the_bundled_roots() {
        let dir = std::env::temp_dir().join(format!("promo-net-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bundle = dir.join("proxy.pem");
        std::fs::write(&bundle, CA).unwrap();
        let certs = read_pem(&bundle).unwrap();
        assert_eq!(certs.len(), 1);
        let base = root_store(Vec::new()).len();
        assert!(base > 100, "the bundled roots are there: {base}");
        assert_eq!(
            root_store(certs).len(),
            base + 1,
            "the proxy's CA is trusted too"
        );

        let empty = dir.join("empty.pem");
        std::fs::write(&empty, "").unwrap();
        assert!(read_pem(&empty).unwrap_err().contains("no certificates"));
        assert!(read_pem(&dir.join("missing.pem")).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_agent_builds() {
        let _ = agent();
    }
}
