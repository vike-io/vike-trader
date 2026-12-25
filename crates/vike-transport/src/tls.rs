//! **The rustls client configs a raw TLS socket is wrapped with**: the verified one (ring provider, the webpki roots,
//! the safe default protocol versions) and the loopback-only one that verifies nothing. Behind the `server` feature,
//! the one SERVER config ([`server_config`]: a certificate and key from PEM files, a client certificate required when
//! a CA file is named) and the accept that runs its handshake under a deadline ([`accept`]).
//!
//! ureq and tungstenite build their own configs from the same pieces; these are for a socket a crate opens itself:
//! cTrader's protobuf-over-TLS connection (`crates/bridges/ctrader/src/transport/connection/stream.rs`'s `wrap_tls`),
//! the gatewayhub's base-host probe (`crates/vike-gatewayhub/src/url_probe.rs`'s `handshake`) and the IBKR Client
//! Portal's loopback WebSocket (`crates/bridges/vike-ibkr/src/transport/cpapi/mod.rs`'s `connect_websocket`). The
//! aws-lc provider rustls defaults to is off workspace-wide (the root manifest's `rustls` note), so the provider is
//! named explicitly: [`ring_provider`], which every ureq agent is handed too (`crate::http::agent_following`).

use std::net::TcpStream;
use std::sync::Arc;

/// **The one crypto provider of every TLS connection in the workspace**: rustls's ring provider. ureq is built with
/// `rustls-no-provider` (its `rustls` feature turns on aws-lc-rs since 3.6, which `deny.toml` bans), so an agent is
/// handed this one and never falls back to a process default.
///
/// `expect(deprecated)`: rustls 0.23.48 deprecated it for lacking post-quantum key exchange, which ring does not
/// offer; the alternative is the aws-lc provider the one-stack rule refuses (decision 0299).
#[expect(deprecated)]
pub fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A verified TLS client stream over a TCP socket: what [`verified_tls_stream`] wraps a dialed socket in.
/// `conn` drives the handshake (`complete_io` over `sock`), and the stream reads and writes plaintext.
pub type TlsStream = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// The verified client config: ring, the webpki roots, the safe default protocol versions, no client auth.
pub fn verified_client_config() -> Result<rustls::ClientConfig, rustls::Error> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Ok(rustls::ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

/// `tcp` wrapped for `host` under [`verified_client_config`]. Nothing is sent yet: the handshake runs inside the
/// first read or write (or an explicit `conn.complete_io(&mut sock)`). The error is the failed step's own words (the
/// config, the server name, the connection).
pub fn verified_tls_stream(host: &str, tcp: TcpStream) -> Result<TlsStream, String> {
    let config = verified_client_config().map_err(|e| e.to_string())?;
    let server_name =
        rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|e| e.to_string())?;
    let conn =
        rustls::ClientConnection::new(Arc::new(config), server_name).map_err(|e| e.to_string())?;
    Ok(rustls::StreamOwned::new(conn, tcp))
}

/// A client config (ring provider) that accepts ANY server cert. ONLY ever handed to a loopback connection (the
/// caller gates it with `vike_utility::url::is_loopback_url`): the IBKR Client Portal Gateway's self-signed loopback
/// cert, the WebSocket twin of `crate::http::blocking_agent_loopback_insecure`. NEVER use this for a non-loopback host.
pub fn loopback_insecure_client_config() -> rustls::ClientConfig {
    let provider = ring_provider();
    rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("ring provider supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
        .with_no_client_auth()
}

/// A TLS server stream over an accepted socket: what [`accept`] hands back once the handshake is done. Its reads go
/// through `crate::server::ServerStream::read_within` (one deadline across socket reads), its writes through `Write`.
#[cfg(feature = "server")]
pub type TlsServerStream = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;

/// A loaded server config ([`server_config`]), what [`accept`] runs a handshake under: one per listener, cheap to clone.
#[cfg(feature = "server")]
#[derive(Clone, Debug)]
pub struct TlsServer(Arc<rustls::ServerConfig>);

/// Why [`server_config`] refused: the file, and the PEM reader's or rustls's own words (never a key byte).
#[cfg(feature = "server")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfigRefusal {
    /// The file whose content was refused.
    pub path: std::path::PathBuf,
    /// The reader's or rustls's words.
    pub why: String,
}

#[cfg(feature = "server")]
impl std::fmt::Display for ServerConfigRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.why)
    }
}

/// **The server config**: ring, TLS 1.2 and 1.3, ALPN `http/1.1` alone, the certificate chain in the PEM file `cert`
/// and its private key in the PEM file `key`; with `client_ca` (a PEM file of one or more CA certificates) a client
/// must present a certificate that CA signed, and a handshake without one fails.
///
/// # Errors
/// A file that cannot be read or holds no certificate or key, or a certificate rustls refuses.
#[cfg(feature = "server")]
pub fn server_config(
    cert: &std::path::Path,
    key: &std::path::Path,
    client_ca: Option<&std::path::Path>,
) -> Result<TlsServer, ServerConfigRefusal> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let refused =
        |path: &std::path::Path, why: String| ServerConfigRefusal { path: path.to_path_buf(), why };
    let certificates =
        |path: &std::path::Path| -> Result<Vec<CertificateDer<'static>>, ServerConfigRefusal> {
            let all = CertificateDer::pem_file_iter(path)
                .and_then(|each| each.collect::<Result<Vec<_>, _>>())
                .map_err(|e| refused(path, e.to_string()))?;
            if all.is_empty() {
                return Err(refused(path, "no certificate in the file".to_string()));
            }
            Ok(all)
        };
    let chain = certificates(cert)?;
    let private = PrivateKeyDer::from_pem_file(key).map_err(|e| refused(key, e.to_string()))?;
    let provider = ring_provider();
    let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| refused(cert, e.to_string()))?;
    let builder = match client_ca {
        Some(ca) => {
            let mut roots = rustls::RootCertStore::empty();
            for root in certificates(ca)? {
                roots.add(root).map_err(|e| refused(ca, e.to_string()))?;
            }
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider,
            )
            .build()
            .map_err(|e| refused(ca, e.to_string()))?;
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    let mut config =
        builder.with_single_cert(chain, private).map_err(|e| refused(cert, e.to_string()))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsServer(Arc::new(config)))
}

/// **The server side of a handshake** over an accepted `sock`, done before `deadline` or refused: every socket read
/// waits only what is left of it. A client certificate the config requires and the client lacks fails here.
///
/// # Errors
/// The deadline (`TimedOut`), the peer's end of stream, or the handshake's own failure (`InvalidData`).
#[cfg(feature = "server")]
pub fn accept(
    server: &TlsServer,
    mut sock: TcpStream,
    deadline: std::time::Instant,
) -> std::io::Result<TlsServerStream> {
    use std::io::{Error, ErrorKind};
    let mut conn = rustls::ServerConnection::new(Arc::clone(&server.0)).map_err(Error::other)?;
    while conn.is_handshaking() {
        while conn.wants_write() {
            conn.write_tls(&mut sock)?;
        }
        if !conn.is_handshaking() {
            break;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        sock.set_read_timeout(Some(left))?;
        let read = conn.read_tls(&mut sock).map_err(|e| match e.kind() {
            ErrorKind::WouldBlock => ErrorKind::TimedOut.into(),
            _ => e,
        })?;
        if read == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        if let Err(e) = conn.process_new_packets() {
            // The alert rustls queued tells the client why.
            let _ = conn.write_tls(&mut sock);
            return Err(Error::new(ErrorKind::InvalidData, e));
        }
    }
    while conn.wants_write() {
        conn.write_tls(&mut sock)?;
    }
    Ok(rustls::StreamOwned::new(conn, sock))
}

/// Certificate verifier that trusts everything. Sound ONLY behind a caller's loopback gate.
#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
