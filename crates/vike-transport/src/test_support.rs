//! **A self-signed test certificate** (feature `test-support`, which only a dev edge turns on): an Ed25519 key and an
//! X.509 v3 certificate for `localhost` and `127.0.0.1`, made by the test that needs it, so no private key is ever
//! committed. Self-signed, so a client trusts it by adding the certificate itself as its root, and a server that
//! requires client certificates trusts a client's by naming its PEM as the CA. Valid 2020 to 2049.

use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// One key and its self-signed certificate, in DER and in PEM.
pub struct TestCert {
    /// The certificate, DER.
    pub cert: CertificateDer<'static>,
    /// Its PKCS#8 private key, DER.
    pub key: PrivateKeyDer<'static>,
    /// The certificate, PEM (`CERTIFICATE`).
    pub cert_pem: String,
    /// The key, PEM (`PRIVATE KEY`).
    pub key_pem: String,
}

/// A fresh key and a certificate for `common_name`, valid for `localhost` and `127.0.0.1`.
///
/// # Panics
/// When the system's random source fails: a test cannot go on without a key.
#[must_use]
pub fn self_signed(common_name: &str) -> TestCert {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("a random key");
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("the key just made");
    // Ed25519 (RFC 8410): the OID 1.3.101.112 and no parameters.
    let algorithm = tlv(0x30, &tlv(0x06, &[0x2B, 0x65, 0x70]));
    // CN = common_name.
    let name = tlv(
        0x30,
        &tlv(
            0x31,
            &tlv(
                0x30,
                &[tlv(0x06, &[0x55, 0x04, 0x03]), tlv(0x0C, common_name.as_bytes())].concat(),
            ),
        ),
    );
    let validity = tlv(0x30, &[tlv(0x17, b"200101000000Z"), tlv(0x17, b"491231235959Z")].concat());
    let public = tlv(0x30, &[algorithm.clone(), bit_string(pair.public_key().as_ref())].concat());
    // subjectAltName (2.5.29.17): dNSName `localhost`, iPAddress 127.0.0.1.
    let names = tlv(0x30, &[tlv(0x82, b"localhost"), tlv(0x87, &[127, 0, 0, 1])].concat());
    let alt = tlv(0x30, &[tlv(0x06, &[0x55, 0x1D, 0x11]), tlv(0x04, &names)].concat());
    let tbs = tlv(
        0x30,
        &[
            tlv(0xA0, &tlv(0x02, &[2])), // version v3
            tlv(0x02, &[1]),             // serial
            algorithm.clone(),
            name.clone(),
            validity,
            name,
            public,
            tlv(0xA3, &tlv(0x30, &alt)),
        ]
        .concat(),
    );
    let signature = pair.sign(&tbs);
    let cert = tlv(0x30, &[tbs, algorithm, bit_string(signature.as_ref())].concat());
    let key = pkcs8.as_ref().to_vec();
    TestCert {
        cert_pem: pem("CERTIFICATE", &cert),
        key_pem: pem("PRIVATE KEY", &key),
        cert: CertificateDer::from(cert),
        key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
    }
}

/// **A test's TLS client** over `tcp`, trusting `server` alone and asking for `localhost`: the other end of a test
/// server, so a test outside this crate builds no rustls config of its own. The handshake runs in the first write.
///
/// # Panics
/// When rustls refuses the certificate as a root: the test's own setup is broken.
#[must_use]
pub fn client(server: &TestCert, tcp: std::net::TcpStream) -> crate::tls::TlsStream {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(server.cert.clone()).expect("the test certificate as a root");
    let config = rustls::ClientConfig::builder_with_provider(crate::tls::ring_provider())
        .with_safe_default_protocol_versions()
        .expect("ring supports the default versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from("localhost").expect("a name");
    let conn = rustls::ClientConnection::new(std::sync::Arc::new(config), name).expect("a client");
    rustls::StreamOwned::new(conn, tcp)
}

/// A DER tag, its length and `body`.
fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = body.len();
    match n {
        0..0x80 => out.push(n as u8),
        0x80..0x100 => out.extend([0x81, n as u8]),
        _ => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(body);
    out
}

/// A BIT STRING with no unused bits.
fn bit_string(bytes: &[u8]) -> Vec<u8> {
    tlv(0x03, &[&[0u8][..], bytes].concat())
}

/// `der` as a PEM block labelled `label`.
fn pem(label: &str, der: &[u8]) -> String {
    let text = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> =
        text.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap_or_default()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}
