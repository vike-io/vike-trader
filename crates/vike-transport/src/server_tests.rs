//! The server half over loopback: the TLS handshake against a self-signed certificate, the client certificate a named CA
//! requires, and each bound and deadline of the request read.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use crate::test_support::{TestCert, self_signed};

/// A connected loopback pair: (client, server).
fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let client = TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
    let (server, _) = listener.accept().expect("accept");
    (client, server)
}

/// What the server side reads when the client writes `bytes` (then keeps the socket open) under `within`.
fn read_after(bytes: &[u8], within: Duration) -> Result<Request, RequestError> {
    let (mut client, mut server) = pair();
    client.write_all(bytes).expect("write");
    RequestReader::default().next(&mut server, Instant::now() + within)
}

/// `cert`'s PEM files in `dir`: (certificate, key).
fn files(
    dir: &std::path::Path,
    name: &str,
    cert: &TestCert,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let (c, k) = (dir.join(format!("{name}.crt")), dir.join(format!("{name}.key")));
    std::fs::write(&c, &cert.cert_pem).expect("cert");
    std::fs::write(&k, &cert.key_pem).expect("key");
    (c, k)
}

/// A client config that trusts `server` alone, presenting `own` when given.
fn client_config(server: &TestCert, own: Option<&TestCert>) -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(server.cert.clone()).expect("root");
    let builder = rustls::ClientConfig::builder_with_provider(crate::tls::ring_provider())
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots);
    let mut config = match own {
        Some(own) => builder
            .with_client_auth_cert(vec![own.cert.clone()], own.key.clone_key())
            .expect("client cert"),
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

/// One request through a TLS server built by `config`, from a client built by `client`: the server's accept, the
/// client's whole response.
fn tls_round_trip(
    config: crate::tls::TlsServer,
    client: rustls::ClientConfig,
) -> (std::io::Result<()>, std::io::Result<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (sock, _) = listener.accept()?;
        let mut tls = crate::tls::accept(&config, sock, Instant::now() + Duration::from_secs(5))?;
        assert_eq!(tls.conn.alpn_protocol(), Some(&b"http/1.1"[..]), "ALPN is http/1.1");
        let request = RequestReader::default()
            .next(&mut tls, Instant::now() + Duration::from_secs(5))
            .map_err(|e| std::io::Error::other(format!("{e:?}")))?;
        write_response(&mut tls, 200, &[("Content-Type", "text/plain")], &request.body)
    });
    let name = rustls::pki_types::ServerName::try_from("localhost").expect("name");
    let conn = rustls::ClientConnection::new(Arc::new(client), name).expect("client");
    let mut stream = rustls::StreamOwned::new(conn, TcpStream::connect(address).expect("dial"));
    let answer = (|| {
        stream.write_all(
            b"POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello",
        )?;
        let mut text = String::new();
        stream.read_to_string(&mut text).or_else(|e| match e.kind() {
            // The server closes without close_notify once it has answered.
            std::io::ErrorKind::UnexpectedEof if !text.is_empty() => Ok(0),
            _ => Err(e),
        })?;
        Ok(text)
    })();
    (server.join().expect("the server thread"), answer)
}

#[test]
fn a_tls_client_completes_the_handshake_and_a_request_round_trips() {
    let dir = tempfile::tempdir().expect("dir");
    let cert = self_signed("vike test server");
    let (c, k) = files(dir.path(), "server", &cert);
    let config = crate::tls::server_config(&c, &k, None).expect("the config");
    let (served, answer) = tls_round_trip(config, client_config(&cert, None));
    served.expect("served");
    let answer = answer.expect("answered");
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(answer.ends_with("\r\n\r\nhello"), "the body came back: {answer}");
}

#[test]
fn a_named_ca_refuses_a_client_without_its_certificate_and_takes_one_with_it() {
    let dir = tempfile::tempdir().expect("dir");
    let (server_cert, client_cert) =
        (self_signed("vike test server"), self_signed("vike test client"));
    let (c, k) = files(dir.path(), "server", &server_cert);
    let (ca, _) = files(dir.path(), "client", &client_cert);
    let config = || crate::tls::server_config(&c, &k, Some(&ca)).expect("the config");
    let (served, answer) = tls_round_trip(config(), client_config(&server_cert, None));
    assert!(served.is_err(), "the handshake fails without a client certificate");
    assert!(answer.is_err(), "and the client is told: {answer:?}");
    let (served, answer) =
        tls_round_trip(config(), client_config(&server_cert, Some(&client_cert)));
    served.expect("served with the certificate");
    assert!(answer.expect("answered").starts_with("HTTP/1.1 200 OK"));
}

#[test]
fn a_missing_or_empty_file_is_refused_naming_it() {
    let dir = tempfile::tempdir().expect("dir");
    let cert = self_signed("vike test server");
    let (c, k) = files(dir.path(), "server", &cert);
    let empty = dir.path().join("empty.pem");
    std::fs::write(&empty, "").expect("empty");
    let why = crate::tls::server_config(&empty, &k, None).expect_err("no certificate");
    assert_eq!(
        (why.path.as_path(), why.why.as_str()),
        (empty.as_path(), "no certificate in the file")
    );
    let why =
        crate::tls::server_config(&c, &dir.path().join("absent.key"), None).expect_err("no key");
    assert!(why.to_string().contains("absent.key"), "{why}");
}

#[test]
fn a_request_reads_whole_and_a_pipelined_one_waits_for_the_next_read() {
    let (mut client, mut server) = pair();
    client
        .write_all(
            b"POST /mcp HTTP/1.1\r\nHost: x\r\nMcp-Session-Id: ab\r\nContent-Length: 2\r\n\r\n{}\
              GET /next HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .expect("write");
    let mut reader = RequestReader::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    let first = reader.next(&mut server, deadline).expect("the first");
    assert_eq!((first.method.as_str(), first.path.as_str()), ("POST", "/mcp"));
    assert_eq!(first.header("MCP-SESSION-ID"), Some("ab"), "a header is found in any case");
    assert_eq!(first.body, b"{}");
    let second = reader.next(&mut server, deadline).expect("the second");
    assert_eq!(second.path, "/next");
    assert!(second.wants_close() && second.body.is_empty());
    drop(client);
    assert!(matches!(reader.next(&mut server, deadline), Err(RequestError::Closed)));
}

#[test]
fn a_chunked_body_is_decoded() {
    let request = read_after(
        b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n1;ext=1\r\n!\r\n0\r\nX-T: 1\r\n\r\n",
        Duration::from_secs(5),
    )
    .expect("read");
    assert_eq!(request.body, b"hello!");
}

#[test]
fn each_bound_refuses_with_its_own_status() {
    let wide = format!("GET / HTTP/1.1\r\nX-Pad: {}\r\n\r\n", "a".repeat(MAX_HEAD_BYTES));
    let head = read_after(wide.as_bytes(), Duration::from_secs(5)).expect_err("a head too large");
    assert_eq!(head.status(), Some(431));
    let length = format!("POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n", MAX_BODY_BYTES + 1);
    let body = read_after(length.as_bytes(), Duration::from_secs(5)).expect_err("a body too large");
    assert_eq!(body.status(), Some(413), "refused on the declared length, before a byte of it");
    let chunk = format!(
        "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
        MAX_BODY_BYTES + 1
    );
    let chunked =
        read_after(chunk.as_bytes(), Duration::from_secs(5)).expect_err("a chunk too large");
    assert_eq!(chunked.status(), Some(413), "a chunked body is held to the same bound");
    let both = read_after(
        b"POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
        Duration::from_secs(5),
    )
    .expect_err("both framings");
    assert_eq!(both.status(), Some(400));
    let gzip =
        read_after(b"POST / HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n", Duration::from_secs(5))
            .expect_err("another coding");
    assert_eq!(gzip.status(), Some(400));
}

#[test]
fn a_client_that_dribbles_is_cut_at_the_one_deadline() {
    let (mut client, mut server) = pair();
    let writer = std::thread::spawn(move || {
        for byte in b"GET / HTTP/1.1\r\nHost: slow\r\n" {
            if client.write_all(&[*byte]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    });
    let started = Instant::now();
    let read = RequestReader::default().next(&mut server, started + Duration::from_millis(300));
    assert!(matches!(read, Err(RequestError::TimedOut)), "{read:?}");
    assert!(started.elapsed() < Duration::from_secs(2), "cut at the deadline, not per byte");
    drop(server);
    writer.join().expect("the writer");
}

#[test]
fn a_streamed_response_is_chunked_and_ends() {
    let mut out = Vec::new();
    write_chunked_head(&mut out, 200, &[("Content-Type", "text/event-stream")]).expect("head");
    write_chunk(&mut out, b": alive\n\n").expect("chunk");
    write_chunk(&mut out, b"").expect("an empty part sends nothing");
    write_last_chunk(&mut out).expect("end");
    assert_eq!(
        String::from_utf8(out).expect("text"),
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n\
         9\r\n: alive\n\n\r\n0\r\n\r\n"
    );
}

/// **A WebSocket upgrade is accepted on the request already read**: the client's handshake completes against the `101`,
/// a message crosses to the server end, one over the bound is refused there; a plain `GET` is no upgrade.
#[test]
fn an_upgrade_is_answered_as_a_bounded_websocket_and_a_plain_get_is_not_one() {
    use tungstenite::Message;
    let (client, mut server) = pair();
    let dial = std::thread::spawn(move || {
        tungstenite::client("ws://localhost/v1/ws", client).map(|(ws, _)| ws).ok()
    });
    let mut reader = RequestReader::default();
    let request = reader.next(&mut server, Instant::now() + Duration::from_secs(5)).expect("read");
    let key = websocket_accept_key(&request).expect("an upgrade");
    let mut ws = accept_websocket(server, &key, reader.into_leftover(), 64).expect("accepted");
    let mut client = dial.join().expect("the client thread").expect("the client's handshake");
    client.send(Message::text("hello")).expect("sent");
    assert_eq!(ws.read().expect("a message"), Message::text("hello"));
    client.send(Message::text("x".repeat(65))).expect("sent");
    assert!(ws.read().is_err(), "a message over the bound is refused");

    let plain = read_after(b"GET /v1/ws HTTP/1.1\r\nHost: a\r\n\r\n", Duration::from_secs(5));
    assert!(websocket_accept_key(&plain.expect("read")).is_none(), "no Upgrade header");
}
