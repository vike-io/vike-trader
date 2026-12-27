//! **`vike-cloud-tunnel tunnel DOOR`**: this computer's hub ports, each connection carried to the door's
//! `/v1/tunnel/<hub>` (`vike_hub_protocol::device::tunnel_url`) by the [`crate::pump`].
//!
//! It runs detached, started by `vike-trader connect https://…` (`vike_client::attach::cloud_tunnel`), for as long as
//! its record names its door: `vike-trader` writes the record BEFORE it starts the cloud tunnel and removes it to stop
//! it (`vike-trader backend disconnect`), and a connect to another door rewrites it; the cloud tunnel looks every
//! [`WATCH`] and exits once the record is gone or names another door. A port it cannot bind ends it at once, non-zero, which the
//! starter sees.
//!
//! A connection the door cannot be reached for is closed at once: the dialling program reads its hub as unreachable.
//! What the door refused is said in the hub handshake's own words, which the dialling program shows.

use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use vike_hub_protocol::device::{CloudTunnelRecord, tunnel_url};
use vike_transport::websocket::configure_websocket_stream;
use vike_transport::websocket_proxy::connect_websocket;

use crate::pump::{POLL, pump};

/// How often the cloud tunnel looks at its record.
pub const WATCH: Duration = Duration::from_secs(1);
/// How long one dial of the door may take, its lookup, its TLS and its upgrade each.
pub const DIAL_WAIT: Duration = Duration::from_secs(15);

/// Whether the record at `record` names `door`: a missing or unreadable record names none.
pub fn record_names(record: &Path, door: &str) -> bool {
    std::fs::read_to_string(record)
        .ok()
        .and_then(|text| serde_json::from_str::<CloudTunnelRecord>(&text).ok())
        .is_some_and(|recorded| recorded.door == door)
}

/// **Serve `listens` (each a local address and the hub it carries to) for `door` while `record` names it.** Exit 0
/// once the record is gone or names another door; 1 when a port cannot be bound.
pub fn run(door: &str, listens: &[(String, &'static str)], record: &Path) -> ExitCode {
    let mut bound = Vec::new();
    for (address, hub) in listens {
        match TcpListener::bind(address) {
            Ok(listener) => bound.push((listener, *hub)),
            Err(e) => {
                eprintln!("vike-cloud-tunnel:could not listen on {address} for the {hub}: {e}");
                return ExitCode::from(1);
            }
        }
    }
    for (listener, hub) in bound {
        let url = tunnel_url(door, hub);
        let spawned = std::thread::Builder::new()
            .name(format!("tunnel-{hub}"))
            .spawn(move || serve(&listener, &url));
        if let Err(e) = spawned {
            eprintln!("vike-cloud-tunnel:no thread for the {hub}'s port: {e}");
            return ExitCode::from(1);
        }
    }
    while record_names(record, door) {
        std::thread::sleep(WATCH);
    }
    ExitCode::SUCCESS
}

/// **Each connection to `listener`, carried to `url`** (a door's tunnel, `vike_hub_protocol::device::tunnel_url`) on a
/// thread of its own, for as long as the listener lives.
pub fn serve(listener: &TcpListener, url: &str) {
    for incoming in listener.incoming() {
        let Ok(local) = incoming else { continue };
        let url = url.to_string();
        let _ = std::thread::Builder::new()
            .name("tunnel-conn".into())
            .spawn(move || carry(&url, local));
    }
}

/// One connection carried: the door dialled, then the pump; a door not reached closes `local`.
fn carry(url: &str, local: TcpStream) {
    let _ = local.set_nodelay(true);
    match connect_websocket(url, None, Some(DIAL_WAIT)) {
        Ok(mut ws) => {
            configure_websocket_stream(&ws, POLL);
            pump(&mut ws, local, &[]);
        }
        Err(e) => eprintln!("vike-cloud-tunnel:the door at {url} was not reached: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record names its door alone; no file, or a file that is no record, names none.
    #[test]
    fn the_record_names_its_door_alone() {
        let dir = tempfile::tempdir().expect("a folder");
        let record = dir.path().join("cloud_tunnel.json");
        assert!(!record_names(&record, "https://door.example.org"), "no file");
        std::fs::write(&record, "not json").unwrap();
        assert!(!record_names(&record, "https://door.example.org"), "no record");
        let written = CloudTunnelRecord { door: "https://door.example.org".into(), raised_ms: 1 };
        std::fs::write(&record, serde_json::to_string(&written).unwrap()).unwrap();
        assert!(record_names(&record, "https://door.example.org"));
        assert!(!record_names(&record, "https://other.example.org"), "another door");
    }
}
