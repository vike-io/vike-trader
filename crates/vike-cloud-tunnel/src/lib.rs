//! **`vike-cloud-tunnel`, the PC's half of the research cloud's door** (the cloud plan's row 11.3; the door is
//! `vike-accesshub`, decision 0320).
//!
//! No program of its own (decision 0320's amendment of 2026-12-27): `vike-trader` and `vike-desktop` each carry it, and
//! a cloud connect launches its OWN program in the hidden mode `vike_client::attach::cloud_tunnel::CLOUD_TUNNEL_MODE`,
//! whose words are [`run`]'s. The programs of the PC (vike-trader, the desktop, a local vike-mcp) then reach the door's
//! hubs through the tunnel's ONE local SOCKS5 port (decision 0342), naming each hub as the server sees it.
//!
//! ```text
//! <program> --cloud-tunnel tunnel DOOR --port PORT --datahub-port P --backtesthub-port P --record FILE
//!                                                                    carry PORT's CONNECTs to DOOR's tunnels
//! <program> --cloud-tunnel register DOOR --device NAME --public-key HEX --issued-at S --proof HEX
//!                                                                    register this PC's key through the browser
//! <program> --cloud-tunnel check DOOR                                does DOOR's tunnel answer
//! ```
//!
//! - [`tunnel`]: each SOCKS5 CONNECT to the one port is carried, by the hub port it names, over a WebSocket to the
//!   door's `/v1/tunnel/<hub>`, bytes both ways ([`pump`]). The hub handshake inside is the dialling program's own,
//!   signed by this PC's device key; the tunnel never holds that key, so only the signature crosses the network.
//! - [`register`]: this PC's device key registered through the browser (RFC 8628's device flow): the key's public
//!   half and the connecting program's proof of holding it go to the door, the person confirms the code on the site's
//!   page, and the door records the key for that person.
//! - [`pump`]: the one byte pump between a WebSocket and a socket, which the door's end of a tunnel runs too.
//!
//! No key is ever on its command line: `register` takes the PUBLIC half and a signature the connecting program made
//! with the private one (decision 0036). Exit codes: 0 done, 1 refused, 2 the command line, 3 the door not reached.
//!
//! The wire both ends speak (the door's address, the paths, the JSON) is `vike_hub_protocol::device`'s.

pub mod pump;
pub mod register;
pub mod tunnel;

use std::ffi::OsString;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use vike_hub_protocol::device::{StartRequest, door_base, tunnel_url};
use vike_hub_protocol::frame::{read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_utility::cli::Program;

/// The name a stderr line and a usage line open with.
const BIN: &str = "vike-cloud-tunnel";

#[derive(clap::Parser, Debug)]
#[command(
    about = "The PC's half of the research cloud's door: its hub ports carried to the door, and this PC's key \
                   registered through the browser. A cloud connect runs it."
)]
struct Cli {
    #[command(subcommand)]
    sub: Sub,
}

#[derive(clap::Subcommand, Debug)]
enum Sub {
    /// Carry each SOCKS5 CONNECT to 127.0.0.1:PORT to DOOR's tunnel of the hub it names, while FILE names DOOR and PORT.
    Tunnel {
        /// The door: https://HOST[:PORT] (plain http on a loopback address only).
        door: String,
        /// The one local SOCKS5 port, bound on 127.0.0.1.
        #[arg(long)]
        port: u16,
        /// The data hub's port as the server sees it: a CONNECT naming it reaches the door's data hub.
        #[arg(long, value_name = "PORT")]
        datahub_port: u16,
        /// The backtest hub's port as the server sees it.
        #[arg(long, value_name = "PORT")]
        backtesthub_port: u16,
        /// The record the connect keeps: the cloud tunnel exits once it is gone or names another door or port.
        #[arg(long, value_name = "FILE")]
        record: PathBuf,
    },
    /// Register this PC's device key at DOOR: the person confirms a code on the site's page.
    Register {
        /// The door.
        door: String,
        /// This PC's device name.
        #[arg(long)]
        device: String,
        /// The device key's PUBLIC half, 64 hex characters.
        #[arg(long, value_name = "HEX")]
        public_key: String,
        /// When the proof was signed, in Unix seconds.
        #[arg(long, value_name = "S", allow_negative_numbers = true)]
        issued_at: i64,
        /// The proof of holding the private half (the connecting program signs it), 128 hex characters.
        #[arg(long, value_name = "HEX")]
        proof: String,
    },
    /// Whether DOOR's tunnel answers: its backtest hub's handshake, read once.
    Check {
        /// The door.
        door: String,
    },
}

/// **The cloud tunnel's mode, whole**: `args` are the words after `vike_client::attach::cloud_tunnel::CLOUD_TUNNEL_MODE`
/// (the module doc's three forms), and the answer is the process's exit. `vike-trader`'s and `vike-desktop`'s `main`
/// call it, the one entry of this crate. `version` is the calling program's own `-V` line: a library is never wired to
/// `vike-buildinfo` (that crate's trap 5), and the program running is the caller.
pub fn run(version: &str, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let cli: Cli = match Program::new(BIN, version).try_parse_from(args) {
        Ok(cli) => cli,
        Err(exit) => return exit.finish(),
    };
    let door = match &cli.sub {
        Sub::Tunnel { door, .. } | Sub::Register { door, .. } | Sub::Check { door } => {
            door_base(door)
        }
    };
    let door = match door {
        Ok(door) => door,
        Err(why) => {
            eprintln!("{BIN}: {}", why.rendered());
            return ExitCode::from(2);
        }
    };
    match cli.sub {
        Sub::Tunnel { port, datahub_port, backtesthub_port, record, .. } => {
            let hubs = [(datahub_port, "datahub"), (backtesthub_port, "backtesthub")];
            tunnel::run(&door, port, &hubs, &record)
        }
        Sub::Register { device, public_key, issued_at, proof, .. } => {
            let start = StartRequest { public_key, device, issued_at, proof };
            match register::run(&door, &start, &mut std::io::stdout()) {
                Ok(registered) => {
                    let tariff = registered.tariff.as_deref().unwrap_or("none");
                    println!(
                        "registered {} (key {}) at {door} for user {} (tariff {tariff}) until {} (Unix seconds)",
                        registered.device, registered.key_id, registered.sub, registered.expires_at
                    );
                    ExitCode::SUCCESS
                }
                Err(ended) => {
                    let (register::Ended::Refused(why) | register::Ended::Unreached(why)) = &ended;
                    eprintln!("{BIN}: {why}");
                    ended.exit()
                }
            }
        }
        Sub::Check { .. } => check(&door),
    }
}

/// `check`: one `Hello` through `door`'s backtest hub tunnel, its `Welcome` said.
fn check(door: &str) -> ExitCode {
    let url = tunnel_url(door, "backtesthub");
    let mut ws = match vike_transport::websocket_proxy::connect_websocket(
        &url,
        None,
        Some(tunnel::DIAL_WAIT),
    ) {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("{BIN}: the door's tunnel at {url} was not reached: {e}");
            return ExitCode::from(3);
        }
    };
    let mut hello = Vec::new();
    // Any version: a hub greets with its own whatever the client's, and this asks nothing more.
    if write_frame(&mut hello, &HandshakeFrame::Hello { proto_version: 0 }).is_err()
        || ws.send(tungstenite::Message::binary(hello)).is_err()
    {
        eprintln!("{BIN}: the door's tunnel at {url} took no request");
        return ExitCode::from(3);
    }
    let mut bytes = Vec::new();
    let welcome = loop {
        match ws.read() {
            Ok(tungstenite::Message::Binary(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(tungstenite::Message::Close(_)) | Err(_) => break None,
            Ok(_) => continue,
        }
        let mut reader = &bytes[..];
        if let Ok(body) = read_frame_raw(&mut reader) {
            break serde_json::from_slice::<HandshakeReply>(&body).ok();
        }
    };
    let _ = ws.close(None);
    let _ = ws.flush();
    match welcome {
        Some(HandshakeReply::Welcome { proto_version, .. }) => {
            let _ = writeln!(
                std::io::stdout(),
                "the door at {door} answers: its backtest hub speaks protocol {proto_version}"
            );
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("{BIN}: the door at {door} answered {} where a hub greets", other.kind());
            ExitCode::from(1)
        }
        None => {
            eprintln!("{BIN}: the door at {door} closed its tunnel without a greeting");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// **What a cloud connect launches this mode with is what it reads** (`vike_client::attach::cloud_tunnel`'s two
    /// argument lists): the tunnel's door, its one port, the hubs' ports and the record, and the registration's public
    /// half and proof.
    #[test]
    fn the_arguments_a_connect_starts_it_with_are_its_own() {
        use vike_client::attach::cloud_tunnel::{register_args, tunnel_args};

        let program = Program::new(BIN, "vike-cloud-tunnel test");
        let record = Path::new("/p/settings/state/node/cloud_tunnel.json");
        let args = tunnel_args("https://door.example.org", 17877, record);
        let Ok(Cli {
            sub: Sub::Tunnel { door, port, datahub_port, backtesthub_port, record: read },
        }) = program.try_parse_from::<Cli, _, _>(args)
        else {
            panic!("the tunnel's arguments do not parse");
        };
        assert_eq!((door.as_str(), port), ("https://door.example.org", 17877));
        assert!(datahub_port != 0 && backtesthub_port != 0 && datahub_port != backtesthub_port);
        assert_eq!(read, record);
        let args = register_args("https://door.example.org", "laptop", &[1; 32], -1, &[2; 64]);
        let Ok(Cli { sub: Sub::Register { device, public_key, issued_at, proof, .. } }) =
            program.try_parse_from::<Cli, _, _>(args)
        else {
            panic!("the registration's arguments do not parse");
        };
        assert_eq!((device.as_str(), issued_at), ("laptop", -1));
        assert_eq!((public_key.len(), proof.len()), (64, 128));
    }
}
