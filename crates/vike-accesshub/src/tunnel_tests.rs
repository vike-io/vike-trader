//! The tunnel's route before any hub: which paths are tunnels, a page's upgrade refused, and a handshake's read ended
//! at its deadline however many pings come. The handshake through a real hub, a key the door never registered and the
//! per-user bound are `e2e_tests.rs`'s.

use std::net::{SocketAddr, TcpListener};
use std::time::Duration;

use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::HandshakeError;
use vike_hub_protocol::access::DeviceKey;
use vike_hub_protocol::pass::Caller;

use super::*;
use crate::door::serve;

#[test]
fn a_tunnels_path_names_one_of_the_two_research_hubs() {
    assert_eq!(plane_of("/v1/tunnel/backtesthub"), Some(Plane::Backtest));
    assert_eq!(plane_of("/v1/tunnel/datahub"), Some(Plane::Data));
    for other in ["/v1/tunnel/tradehub", "/v1/tunnel/", "/v1/tunnel/datahub/x", "/tunnel/datahub"] {
        assert_eq!(plane_of(other), None, "{other}");
    }
}

/// A pass check that takes no pass: a tunnel asks none.
struct NoPass;

impl crate::pass::PassCheck for NoPass {
    fn has_keys(&self) -> bool {
        true
    }

    fn caller(&self, _: Option<&str>, _: &str) -> Option<Caller> {
        None
    }

    fn ws_pass(
        &self,
        _: &str,
    ) -> Result<vike_hub_protocol::pass::Pass, vike_hub_protocol::pass::RefusalPass> {
        Err(vike_hub_protocol::pass::RefusalPass::Signature)
    }
}

/// A door on loopback with tunnels to hubs nobody serves, its registrations under `state`.
fn door(state: &std::path::Path) -> SocketAddr {
    let (device, _) = DeviceKey::generate().expect("the door's device key");
    let nowhere = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let tunnels = Tunnels::new(
        nowhere.clone(),
        nowhere,
        HubKeys::of_device(device),
        Arc::new(DialSlots::new(8)),
        vike_secrets::cloud_devices::devices_path(state),
    );
    let open_server = Box::new(|_: &Caller| -> vike_mcp::Server { unreachable!("no /mcp here") });
    let door = Door::new(Box::new(NoPass), open_server, Some("https://site.example"), None, None)
        .with_tunnels(tunnels);
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address");
    let door = Arc::new(door);
    std::thread::spawn(move || serve(&listener, &door, None));
    address
}

/// The status a tunnel's upgrade with `origin` is answered.
fn upgraded(door: SocketAddr, origin: Option<&str>) -> Result<(), u16> {
    let mut request = format!("ws://{door}/v1/tunnel/datahub").into_client_request().unwrap();
    if let Some(origin) = origin {
        request.headers_mut().insert("Origin", origin.parse().unwrap());
    }
    match tungstenite::client(request, TcpStream::connect(door).unwrap()) {
        Ok(_) => Ok(()),
        Err(HandshakeError::Failure(tungstenite::Error::Http(answer))) => {
            Err(answer.status().as_u16())
        }
        Err(e) => panic!("the upgrade failed otherwise: {e}"),
    }
}

/// **No page opens a tunnel**: an upgrade carrying an `Origin`, even the site's own, is 403; a hub nobody serves is
/// 502 before any upgrade.
#[test]
fn a_page_opens_no_tunnel_and_a_silent_hub_is_502() {
    let state = tempfile::tempdir().expect("a state root");
    let door = door(state.path());
    assert_eq!(upgraded(door, Some("https://site.example")), Err(403));
    assert_eq!(upgraded(door, Some("https://evil.example")), Err(403));
    assert_eq!(upgraded(door, None), Err(502));
}

/// **Pings carry no byte and no extra time**: a handshake read over a peer that sends nothing but a ping every 50 ms
/// ends at its deadline (300 ms here), where it once looped on them until the peer left.
#[test]
fn a_handshake_read_over_pings_alone_ends_at_its_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let addr = listener.local_addr().expect("its address");
    let pinger = std::thread::spawn(move || {
        let tcp = TcpStream::connect(addr).expect("the door");
        let mut ws = WebSocket::from_raw_socket(tcp, tungstenite::protocol::Role::Client, None);
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && ws.send(Message::Ping(Vec::new().into())).is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let (server, _) = listener.accept().expect("the stranger");
    let sock = server.try_clone().expect("its socket");
    let mut ws = WebSocket::from_raw_socket(server, tungstenite::protocol::Role::Server, None);
    let by = Instant::now() + Duration::from_millis(300);
    let mut bytes = WsBytes { ws: &mut ws, sock, held: Vec::new(), at: 0, by };
    let started = Instant::now();
    let kind = bytes.read(&mut [0u8; 4]).expect_err("pings carry no byte").kind();
    assert!(matches!(kind, io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock), "{kind:?}");
    assert!(started.elapsed() < Duration::from_secs(2), "the read outlived its deadline");
    drop(bytes);
    drop(ws);
    pinger.join().expect("the pinger");
}
