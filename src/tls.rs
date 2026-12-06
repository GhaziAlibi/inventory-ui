//! TLS for outgoing requests. The image has no CA store: public hosts are checked against
//! Mozilla's roots, built into the binary; the Kubernetes API against the cluster's own CA.

/// For public hosts (Cloudflare Access keys, an HTTPS OTLP endpoint)
pub fn public_roots() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()
}

/// aws-lc is the only crypto provider in the build; installed once, before any client is built
pub fn install_crypto() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}
