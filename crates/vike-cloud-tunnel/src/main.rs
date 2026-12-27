//! `vike-cloud-tunnel` — the PC's half of the research cloud's door (`vike_cloud_tunnel`'s crate doc).
//! `vike-trader connect https://…` starts it from beside itself; nobody needs to type it.
//!
//! ```text
//! vike-cloud-tunnel tunnel DOOR --backtesthub ADDR --datahub ADDR --record FILE   carry those ports to DOOR's tunnels
//! vike-cloud-tunnel register DOOR --device NAME --public-key HEX --issued-at S --proof HEX
//!                                                                    register this PC's key through the browser
//! vike-cloud-tunnel check DOOR                                       does DOOR's tunnel answer
//! ```
//!
//! No key is ever on its command line: `register` takes the PUBLIC half and a signature `vike-trader` made with the
//! private one (decision 0036). Exit codes: 0 done, 1 refused, 2 the command line, 3 the door not reached.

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
                   registered through the browser. vike-trader connect https://… runs it."
)]
struct Cli {
    #[command(subcommand)]
    sub: Sub,
}

#[derive(clap::Subcommand, Debug)]
enum Sub {
    /// Carry this computer's hub ports to DOOR's tunnels, while FILE names DOOR.
    Tunnel {
        /// The door: https://HOST[:PORT] (plain http on a loopback address only).
        door: String,
        /// Where the backtest hub is dialled on this computer (127.0.0.1:PORT).
        #[arg(long, value_name = "ADDR")]
        backtesthub: String,
        /// Where the data hub is dialled on this computer.
        #[arg(long, value_name = "ADDR")]
        datahub: String,
        /// The record `vike-trader` keeps: the cloud tunnel exits once it is gone or names another door.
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
        /// The proof of holding the private half (`vike-trader` signs it), 128 hex characters.
        #[arg(long, value_name = "HEX")]
        proof: String,
    },
    /// Whether DOOR's tunnel answers: its backtest hub's handshake, read once.
    Check {
        /// The door.
        door: String,
    },
}

fn main() -> ExitCode {
    let version = vike_buildinfo::version_line(env!("CARGO_PKG_NAME"));
    let cli: Cli = match Program::new(BIN, &version).try_parse_from(std::env::args_os().skip(1)) {
        Ok(cli) => cli,
        Err(exit) => exit.emit(),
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
        Sub::Tunnel { backtesthub, datahub, record, .. } => vike_cloud_tunnel::tunnel::run(
            &door,
            &[(backtesthub, "backtesthub"), (datahub, "datahub")],
            &record,
        ),
        Sub::Register { device, public_key, issued_at, proof, .. } => {
            let start = StartRequest { public_key, device, issued_at, proof };
            match vike_cloud_tunnel::register::run(&door, &start, &mut std::io::stdout()) {
                Ok(registered) => {
                    let tariff = registered.tariff.as_deref().unwrap_or("none");
                    println!(
                        "registered {} (key {}) at {door} for user {} (tariff {tariff}) until {} (Unix seconds)",
                        registered.device, registered.key_id, registered.sub, registered.expires_at
                    );
                    ExitCode::SUCCESS
                }
                Err(ended) => {
                    let (vike_cloud_tunnel::register::Ended::Refused(why)
                    | vike_cloud_tunnel::register::Ended::Unreached(why)) = &ended;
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
        Some(vike_cloud_tunnel::tunnel::DIAL_WAIT),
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

    /// **What `vike-trader connect` starts this program with is what it reads** (`vike_client::attach::cloud_tunnel`'s
    /// two argument lists): the tunnel's door, ports and record, and the registration's public half and proof.
    #[test]
    fn the_arguments_vike_trader_starts_it_with_are_its_own() {
        use vike_client::attach::cloud_tunnel::{register_args, tunnel_args};

        let program = Program::new(BIN, "vike-cloud-tunnel test");
        let record = Path::new("/p/settings/state/node/cloud_tunnel.json");
        let Ok(Cli { sub: Sub::Tunnel { door, backtesthub, datahub, record: read } }) =
            program.try_parse_from::<Cli, _, _>(tunnel_args("https://door.example.org", record))
        else {
            panic!("the tunnel's arguments do not parse");
        };
        assert_eq!(door, "https://door.example.org");
        assert!(backtesthub.starts_with("127.0.0.1:") && datahub.starts_with("127.0.0.1:"));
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
