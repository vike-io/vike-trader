//! The one SOCKS5 port over loopback, against a stub door: each hub port reaches its own tunnel, bytes cross through
//! `connect_bounded`'s proxy dial, and a port that is no hub, a door not reached and a greeting that is no SOCKS5 are
//! each refused. Hub ports here are a test's own, off the hubs' 7878-7880
//! (`crates/vike-ops/tests/hygiene/hub_port_dial_gate.rs`).

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tungstenite::Message;
use tungstenite::handshake::server::{Request, Response};
use vike_hub_protocol::frame::{HubDial, connect_bounded};

use super::*;

/// The hubs the stub door carries, by the port a CONNECT names.
const HUBS: [(u16, &str); 2] = [(17878, "datahub"), (17880, "backtesthub")];

/// **A stub door** on a loopback port: every tunnel it upgrades first sends the path it was asked for, then echoes
/// every binary message. Its address (`http://…`, a loopback door) and how many tunnels it opened.
fn stub_door() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let addr = listener.local_addr().expect("its address");
    let opened = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&opened);
    std::thread::spawn(move || {
        for sock in listener.incoming().flatten() {
            let counted = Arc::clone(&counted);
            std::thread::spawn(move || {
                let mut path = String::new();
                let upgraded =
                    tungstenite::accept_hdr(sock, |request: &Request, answer: Response| {
                        path = request.uri().path().to_string();
                        Ok(answer)
                    });
                let Ok(mut ws) = upgraded else { return };
                counted.fetch_add(1, Ordering::SeqCst);
                if ws.send(Message::binary(path.into_bytes())).is_err() {
                    return;
                }
                while let Ok(message) = ws.read() {
                    match message {
                        Message::Binary(bytes) => {
                            if ws.send(Message::binary(bytes)).is_err() {
                                return;
                            }
                        }
                        Message::Close(_) => return,
                        _ => {}
                    }
                }
            });
        }
    });
    (format!("http://{addr}"), opened)
}

/// The cloud tunnel's SOCKS5 port serving `door` with [`HUBS`]: its address.
fn socks_port(door: &str) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let addr = listener.local_addr().expect("its address");
    let door = door.to_string();
    std::thread::spawn(move || serve(&listener, &door, &HUBS));
    addr
}

/// `hub_port` dialled through the SOCKS5 port at `proxy` by the one dial every hub client makes.
fn dial(proxy: SocketAddr, hub_port: u16) -> std::io::Result<TcpStream> {
    connect_bounded(HubDial { proxy: Some(proxy), target: format!("localhost:{hub_port}") })
}

fn read_exactly(sock: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; n];
    sock.read_exact(&mut bytes).expect("the bytes");
    bytes
}

/// The record names its door and port alone; no file, or a file that is no record, names none.
#[test]
fn the_record_names_its_door_and_port_alone() {
    let dir = tempfile::tempdir().expect("a folder");
    let record = dir.path().join("cloud_tunnel.json");
    assert!(!record_names(&record, "https://door.example.org", 17877), "no file");
    std::fs::write(&record, "not json").unwrap();
    assert!(!record_names(&record, "https://door.example.org", 17877), "no record");
    let written =
        CloudTunnelRecord { door: "https://door.example.org".into(), raised_ms: 1, port: 17877 };
    std::fs::write(&record, serde_json::to_string(&written).unwrap()).unwrap();
    assert!(record_names(&record, "https://door.example.org", 17877));
    assert!(!record_names(&record, "https://other.example.org", 17877), "another door");
    assert!(!record_names(&record, "https://door.example.org", 17999), "another port");
    std::fs::write(&record, r#"{"door":"https://door.example.org","raised_ms":1}"#).unwrap();
    assert!(!record_names(&record, "https://door.example.org", 17877), "a record with no port");
}

/// **Each hub port reaches the door's tunnel of that hub, and no other**: the data hub's port the datahub tunnel, the
/// backtest hub's the backtesthub tunnel, whatever host the CONNECT names.
#[test]
fn each_hub_port_reaches_its_own_door_tunnel() {
    let (door, opened) = stub_door();
    let proxy = socks_port(&door);
    for (hub_port, hub) in HUBS {
        let mut sock = dial(proxy, hub_port).expect("the CONNECT succeeds once the tunnel is open");
        let path = format!("/v1/tunnel/{hub}");
        assert_eq!(read_exactly(&mut sock, path.len()), path.as_bytes(), "port {hub_port}");
    }
    let by_ip = connect_bounded(HubDial { proxy: Some(proxy), target: "127.0.0.1:17880".into() });
    let path = "/v1/tunnel/backtesthub";
    assert_eq!(read_exactly(&mut by_ip.expect("an IP target"), path.len()), path.as_bytes());
    assert_eq!(opened.load(Ordering::SeqCst), 3);
}

/// **End to end**: a hub client's own dial (`connect_bounded` with a proxy) gets bytes through the one port and the
/// door's tunnel, both ways, the stream starting at the far end's first byte.
#[test]
fn bytes_cross_the_one_port_both_ways() {
    let (door, _) = stub_door();
    let mut sock = dial(socks_port(&door), 17878).expect("through the port");
    assert_eq!(read_exactly(&mut sock, 18), b"/v1/tunnel/datahub");
    let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    for chunk in [&b"hello"[..], &big[..]] {
        sock.write_all(chunk).expect("written");
        assert_eq!(read_exactly(&mut sock, chunk.len()), chunk, "echoed");
    }
}

/// **A port that is no hub of the door's is refused «not allowed by ruleset»**, and no tunnel is opened for it.
#[test]
fn a_port_that_is_no_hub_is_refused_and_opens_no_tunnel() {
    let (door, opened) = stub_door();
    let refused = dial(socks_port(&door), 17879).expect_err("the tradehub's place");
    assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused, "{refused}");
    assert!(refused.to_string().contains("0x02 (connection not allowed by ruleset)"), "{refused}");
    assert_eq!(opened.load(Ordering::SeqCst), 0);
}

/// **A door not reached is a failure reply, never a success**: the CONNECT is refused «host unreachable».
#[test]
fn a_door_not_reached_is_a_failure_reply() {
    // Port 1: refused at once, and privileged, so no test's listener holds it.
    let refused = dial(socks_port("http://127.0.0.1:1"), 17878).expect_err("no door");
    assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused, "{refused}");
    assert!(refused.to_string().contains("0x04 (host unreachable)"), "{refused}");
}

/// **A greeting that is no SOCKS5 is closed with nothing said**, and no tunnel is opened for it.
#[test]
fn a_garbage_greeting_is_closed_with_nothing_said() {
    let (door, opened) = stub_door();
    let mut sock = TcpStream::connect(socks_port(&door)).expect("the port");
    sock.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    sock.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").expect("written");
    let mut said = Vec::new();
    let ended = sock.read_to_end(&mut said);
    // The close may come as a reset (the rest of the request was never read), never as a read that timed out.
    let closed = match &ended {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
    };
    assert!(closed, "closed: {ended:?}");
    assert!(said.is_empty(), "nothing said to a stranger: {said:?}");
    assert_eq!(opened.load(Ordering::SeqCst), 0);
}
