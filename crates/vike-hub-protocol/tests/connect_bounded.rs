//! `connect_bounded`, the one way a node CLIENT dials (moved here from `vike-datahub-client`, whose
//! copy `vike-strategy-builder` duplicated verbatim, and now also used by `vike-tradehub-client`).
//!
//! The stream it hands back is ALREADY bounded both ways for the handshake and has Nagle off; an
//! address that resolves to nothing is its own `InvalidInput`. Through a SOCKS5 proxy (a `HubDial` naming one,
//! decision 0342) the same holds once the exchange is over, and every way the proxy can fail is a named error within
//! the handshake deadline: a stub proxy on loopback plays each one.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use vike_hub_protocol::frame::{HubDial, connect_bounded};
use vike_hub_protocol::limits::CLIENT_HANDSHAKE_DEADLINE;

/// The stream is bounded both ways at [`CLIENT_HANDSHAKE_DEADLINE`]. Proven against a listener
/// never accepted from: the connect completes anyway (the kernel's backlog), the shape a
/// wrong-service-on-the-port peer has.
#[test]
fn connect_bounded_arms_the_handshake_deadline_both_ways() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let stream = connect_bounded(listener.local_addr().expect("local_addr"))
        .expect("connect to a bound loopback listener");

    assert_eq!(stream.read_timeout().expect("read_timeout"), Some(CLIENT_HANDSHAKE_DEADLINE));
    assert_eq!(stream.write_timeout().expect("write_timeout"), Some(CLIENT_HANDSHAKE_DEADLINE));
}

/// The dialled stream carries `TCP_NODELAY`, so a request is not held for the server's delayed ACK.
#[test]
fn connect_bounded_turns_nagle_off() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let stream = connect_bounded(listener.local_addr().expect("local_addr"))
        .expect("connect to a bound loopback listener");

    assert!(stream.nodelay().expect("read TCP_NODELAY"), "the dialled stream has Nagle on");
}

/// An address that resolves to NOTHING gets its own `InvalidInput`: the walk has no `last_err` to
/// report in that case.
#[test]
fn connect_bounded_reports_an_address_that_resolves_to_nothing() {
    // An empty `SocketAddr` slice yields no candidates, without a DNS lookup in a test.
    let empty: &[SocketAddr] = &[];
    let err = connect_bounded(empty).expect_err("no candidates must not be an Ok connection");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(err.to_string().contains("no socket addresses"), "legible message: {err}");
}

/// A [`HubDial`] with no proxy dials its target directly: the plain address's dial, armed the same way.
#[test]
fn a_hub_dial_without_a_proxy_dials_its_target_directly() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let hub = listener.local_addr().expect("local_addr");
    let stream =
        connect_bounded(HubDial { proxy: None, target: hub.to_string() }).expect("a direct dial");

    assert_eq!(stream.peer_addr().expect("peer_addr"), hub);
    assert_eq!(stream.read_timeout().expect("read_timeout"), Some(CLIENT_HANDSHAKE_DEADLINE));
    assert!(stream.nodelay().expect("read TCP_NODELAY"), "the dialled stream has Nagle on");
}

/// A SOCKS5 stub on loopback: accepts ONE connection and runs `serve` on it (a panic inside reaches the test through
/// the handle's `join`).
fn socks5_stub(serve: impl FnOnce(TcpStream) + Send + 'static) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let proxy = listener.local_addr().expect("local_addr");
    let stub = thread::spawn(move || serve(listener.accept().expect("accept the client").0));
    (proxy, stub)
}

/// The stub's side of the greeting: the client offers no authentication alone, and the stub takes it.
fn greet(proxy_side: &mut TcpStream) {
    let mut greeting = [0u8; 3];
    proxy_side.read_exact(&mut greeting).expect("the greeting");
    assert_eq!(greeting, [0x05, 0x01, 0x00], "version 5, one method, no authentication");
    proxy_side.write_all(&[0x05, 0x00]).expect("choose no authentication");
}

/// The stub reads the CONNECT and checks it names [`HUB`] as a DOMAIN, never an address.
fn read_connect(proxy_side: &mut TcpStream) {
    let mut want = vec![0x05, 0x01, 0x00, 0x03, 9];
    want.extend_from_slice(b"localhost");
    want.extend_from_slice(&17879u16.to_be_bytes());
    let mut request = vec![0u8; want.len()];
    proxy_side.read_exact(&mut request).expect("the CONNECT");
    assert_eq!(request, want, "the hub goes out by its name");
}

/// A hub as the far end of a tunnel names it. Only the stub reads it, nothing dials it, and its port is no hub's
/// (`crates/vike-ops/tests/hygiene/hub_port_dial_gate.rs`).
const HUB: &str = "localhost:17879";

/// [`HUB`] through `proxy`.
fn through(proxy: SocketAddr) -> HubDial {
    HubDial { proxy: Some(proxy), target: HUB.to_string() }
}

/// An accepted CONNECT hands back a stream at the hub's first byte that carries bytes BOTH ways, armed like a direct
/// dial; the bound address of the reply (an IPv4 one as ssh sends, or a name) is read off and never reaches the hub
/// protocol.
#[test]
fn an_accepted_connect_carries_the_hub_protocol_both_ways() {
    let ipv4 = vec![0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0];
    let mut domain = vec![0x05, 0x00, 0x00, 0x03, 4];
    domain.extend_from_slice(b"door");
    domain.extend_from_slice(&[0x1e, 0xc7]);
    for reply in [ipv4, domain] {
        let (proxy, stub) = socks5_stub(move |mut proxy_side| {
            greet(&mut proxy_side);
            read_connect(&mut proxy_side);
            proxy_side.write_all(&reply).expect("the reply");
            let mut hello = [0u8; 5];
            proxy_side.read_exact(&mut hello).expect("the client's first bytes");
            assert_eq!(&hello, b"hello", "the hub reads exactly what the client wrote");
            proxy_side.write_all(b"welcome").expect("the hub's answer");
        });
        let mut stream = connect_bounded(through(proxy)).expect("a CONNECT the proxy accepts");
        assert_eq!(stream.read_timeout().expect("read_timeout"), Some(CLIENT_HANDSHAKE_DEADLINE));
        assert_eq!(stream.write_timeout().expect("write_timeout"), Some(CLIENT_HANDSHAKE_DEADLINE));
        assert!(stream.nodelay().expect("read TCP_NODELAY"), "the dialled stream has Nagle on");

        stream.write_all(b"hello").expect("write through the proxy");
        let mut welcome = [0u8; 7];
        stream.read_exact(&mut welcome).expect("read through the proxy");
        assert_eq!(
            &welcome, b"welcome",
            "the reply's bound address was read off before the hub's bytes"
        );
        stub.join().expect("the stub saw the exchange it expects");
    }
}

/// A refused CONNECT (reply code 0x05) is `ConnectionRefused` naming the proxy, the hub and the code.
#[test]
fn a_refused_connect_names_the_proxy_and_the_reply_code() {
    let (proxy, stub) = socks5_stub(|mut proxy_side| {
        greet(&mut proxy_side);
        read_connect(&mut proxy_side);
        proxy_side.write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).expect("the refusal");
    });
    let err = connect_bounded(through(proxy)).expect_err("a refused CONNECT is no connection");
    stub.join().expect("the stub saw the exchange it expects");

    assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused);
    let text = err.to_string();
    for says in [proxy.to_string().as_str(), HUB, "reply code 0x05 (connection refused)"] {
        assert!(text.contains(says), "{says:?} missing from: {text}");
    }
}

/// A proxy that answers something that is not SOCKS5 (an HTTP server on the port) is `InvalidData` naming the proxy.
#[test]
fn a_proxy_answering_garbage_is_named() {
    let (proxy, stub) = socks5_stub(|mut proxy_side| {
        let mut greeting = [0u8; 3];
        proxy_side.read_exact(&mut greeting).expect("the greeting");
        proxy_side.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").expect("the garbage");
    });
    let err = connect_bounded(through(proxy)).expect_err("garbage is no connection");
    stub.join().expect("the stub saw the greeting");

    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    let text = err.to_string();
    assert!(text.contains(&proxy.to_string()) && text.contains("not a SOCKS5 proxy"), "{text}");
}

/// A proxy that never answers costs the handshake deadline, not a hang: the port accepts (the kernel's backlog) and
/// nothing reads the greeting.
#[test]
fn a_proxy_that_never_answers_is_bounded_by_the_handshake_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let proxy = listener.local_addr().expect("local_addr");
    let started = Instant::now();
    let err = connect_bounded(through(proxy)).expect_err("silence is no connection");
    let took = started.elapsed();

    assert!(took < CLIENT_HANDSHAKE_DEADLINE + Duration::from_secs(5), "took {took:?}");
    let text = err.to_string();
    assert!(
        text.contains(&proxy.to_string()) && text.contains("reading its method choice"),
        "{text}"
    );
    drop(listener);
}

/// A proxy port nobody listens on (the tunnel is down) is named as the proxy that does not answer, with the hub it
/// was dialling. A borrowed [`HubDial`] dials as the owned one does.
#[test]
fn a_dead_proxy_port_is_named() {
    let proxy =
        TcpListener::bind("127.0.0.1:0").expect("bind loopback").local_addr().expect("local_addr");
    let dial = through(proxy);
    let err = connect_bounded(&dial).expect_err("a closed port is no connection");
    let text = err.to_string();
    assert!(
        text.contains(&format!("SOCKS5 proxy {proxy}"))
            && text.contains(&dial.target)
            && text.contains("does not answer"),
        "{text}"
    );
}

/// A hub address a SOCKS5 CONNECT cannot carry is refused before the proxy is dialled.
#[test]
fn a_hub_address_without_a_port_is_refused_before_the_dial() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let dial = HubDial {
        proxy: Some(listener.local_addr().expect("local_addr")),
        target: "localhost".to_string(),
    };
    let err = connect_bounded(dial).expect_err("no port");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    listener.set_nonblocking(true).expect("nonblocking");
    assert!(listener.accept().is_err(), "nothing was dialled");
}
