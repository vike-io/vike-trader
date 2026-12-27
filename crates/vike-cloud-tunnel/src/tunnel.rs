//! **`<program> --cloud-tunnel tunnel DOOR`**: this computer's ONE local SOCKS5 port (decision 0342), each CONNECT
//! carried by the hub port it names to the door's `/v1/tunnel/<hub>` (`vike_hub_protocol::device::tunnel_url`) by the
//! [`crate::pump`].
//!
//! It runs detached, the connecting program launched again in its hidden mode by `vike-trader connect https://…` or the
//! desktop's Server line (`vike_client::attach::cloud_tunnel`), for as long as its record names its door and port: the
//! connect writes the record BEFORE it starts the cloud tunnel, `vike-trader backend disconnect` removes it to stop it,
//! and a connect to another door rewrites it; the cloud tunnel looks every [`WATCH`] and exits once the record is gone
//! or names another door or port. A port it cannot bind ends it at once, non-zero, which the starter sees.
//!
//! **Each connection** speaks the SERVER half of SOCKS5 (`vike_hub_protocol::socks5::accept_connect`: no
//! authentication, CONNECT alone, the target a domain name or an IP), and is mapped by its TARGET PORT alone: the data
//! hub's port to the door's datahub tunnel, the backtest hub's to its backtesthub tunnel, anything else refused
//! «connection not allowed by ruleset» and closed (the door carries no tradehub, decision 0320). Success is replied only
//! once the door's tunnel is open, as OpenSSH holds its own; a door not reached is replied «host unreachable», so the
//! dialling program reads its hub as unreachable. What the door refused inside the tunnel is said in the hub
//! handshake's own words, which the dialling program shows.

use std::io::Write as _;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use vike_hub_protocol::device::{CloudTunnelRecord, tunnel_url};
use vike_hub_protocol::limits::SERVER_HANDSHAKE_DEADLINE;
use vike_hub_protocol::socks5::{
    REPLY_HOST_UNREACHABLE, REPLY_NOT_ALLOWED, REPLY_SUCCEEDED, accept_connect, reply,
};
use vike_transport::websocket::configure_websocket_stream;
use vike_transport::websocket_proxy::connect_websocket;

use crate::pump::{POLL, pump};

/// How often the cloud tunnel looks at its record.
pub const WATCH: Duration = Duration::from_secs(1);
/// How long one dial of the door may take, its lookup, its TLS and its upgrade each.
pub const DIAL_WAIT: Duration = Duration::from_secs(15);

/// Whether the record at `record` names `door` and `port`: a missing or unreadable record names none.
pub fn record_names(record: &Path, door: &str, port: u16) -> bool {
    std::fs::read_to_string(record)
        .ok()
        .and_then(|text| serde_json::from_str::<CloudTunnelRecord>(&text).ok())
        .is_some_and(|recorded| recorded.door == door && recorded.port == port)
}

/// **Serve the SOCKS5 port `127.0.0.1:port` for `door` while `record` names both**, each CONNECT carried to the hub
/// its port names in `hubs` (a port as the server sees it, and the door's name of that hub's tunnel). Exit 0 once the
/// record is gone or names another door or port; 1 when the port cannot be bound.
pub fn run(door: &str, port: u16, hubs: &[(u16, &'static str)], record: &Path) -> ExitCode {
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("vike-cloud-tunnel: could not listen on 127.0.0.1:{port}: {e}");
            return ExitCode::from(1);
        }
    };
    let (serving, hubs) = (door.to_string(), hubs.to_vec());
    let spawned = std::thread::Builder::new()
        .name("tunnel-socks".into())
        .spawn(move || serve(&listener, &serving, &hubs));
    if let Err(e) = spawned {
        eprintln!("vike-cloud-tunnel: no thread for the port: {e}");
        return ExitCode::from(1);
    }
    while record_names(record, door, port) {
        std::thread::sleep(WATCH);
    }
    ExitCode::SUCCESS
}

/// **Each connection to `listener`, carried to `door`'s tunnel of the hub its CONNECT names in `hubs`**, on a thread of
/// its own, for as long as the listener lives.
pub fn serve(listener: &TcpListener, door: &str, hubs: &[(u16, &'static str)]) {
    for incoming in listener.incoming() {
        let Ok(local) = incoming else { continue };
        let (door, hubs) = (door.to_string(), hubs.to_vec());
        let _ = std::thread::Builder::new()
            .name("tunnel-conn".into())
            .spawn(move || carry(&door, &hubs, local));
    }
}

/// One connection carried: its CONNECT read and mapped, the door dialled, success replied, then the pump. A CONNECT
/// to no hub of `hubs` is refused, a door not reached is replied a failure, and either closes `local`.
fn carry(door: &str, hubs: &[(u16, &'static str)], mut local: TcpStream) {
    let _ = local.set_nodelay(true);
    // A client that says nothing, or trickles, is cut off: the exchange is a few reads of known length.
    let _ = local.set_read_timeout(Some(SERVER_HANDSHAKE_DEADLINE));
    let _ = local.set_write_timeout(Some(SERVER_HANDSHAKE_DEADLINE));
    let port = match accept_connect(&mut local) {
        Ok(port) => port,
        Err(e) => {
            eprintln!(
                "vike-cloud-tunnel: a local connection that is no SOCKS5 CONNECT was closed: {e}"
            );
            return;
        }
    };
    let Some(&(_, hub)) = hubs.iter().find(|(hub_port, _)| *hub_port == port) else {
        eprintln!(
            "vike-cloud-tunnel: a CONNECT to port {port} was refused: the door carries no such hub"
        );
        let _ = local.write_all(&reply(REPLY_NOT_ALLOWED));
        return;
    };
    let url = tunnel_url(door, hub);
    let mut ws = match connect_websocket(&url, None, Some(DIAL_WAIT)) {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("vike-cloud-tunnel: the door at {url} was not reached: {e}");
            let _ = local.write_all(&reply(REPLY_HOST_UNREACHABLE));
            return;
        }
    };
    if local.write_all(&reply(REPLY_SUCCEEDED)).is_err() {
        return;
    }
    // The hub connection after it may wait on a long run: the pump's own bounds hold it from here.
    let _ = local.set_read_timeout(None);
    let _ = local.set_write_timeout(None);
    configure_websocket_stream(&ws, POLL);
    pump(&mut ws, local, &[]);
}

#[cfg(test)]
#[path = "tunnel_tests.rs"]
mod tests;
