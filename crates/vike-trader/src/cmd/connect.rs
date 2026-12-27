//! `vike-trader connect TARGET` — attach this box to its server in ONE command, from the line the server printed.
//!
//! ```text
//! vike-trader connect user@host:/folder   register this box's device key there over ssh, raise the tunnel,
//!                                      record the dial rows, verify
//! vike-trader connect HOST                the tunnel, for the device key this box already holds
//! vike-trader connect --invitation        a guest's invitation, from STDIN
//! vike-trader connect https://HOST        the research cloud's door: this box's device key registered through the
//!                                      browser, the cloud tunnel (this program, in its hidden mode) started,
//!                                      the dial rows, verify
//! ```
//!
//! # One body, two spellings
//!
//! This verb is `backend connect` behind one target word, and nothing more: it reads its TARGET with the parser the
//! desktop's Server line reads its text with (`vike_client::attach::target::parse_target`), and runs
//! `crate::cmd::backend`'s `run_connect_to`, which hands `backend connect`'s own arguments to that verb's one body.
//! The registration, the tunnel and its record are `vike_client::attach` (the desktop runs them in its own process);
//! the dial rows (`config.node_addr`, `config.datahub_addr`), the rows `vike-trader`, `vike-mcp` and the desktop all
//! read, go through the journalled settings writer; the proof is a signed round trip. `backend connect` keeps the
//! rarer forms (`--no-tunnel`, `--local-server`), and `backend status` / `backend disconnect` stay where they are.
//!
//! # A second connect is the first one again
//!
//! The server's `access add` of a key it already lists writes nothing, the dial rows are rewritten to the same
//! values, and a tunnel this box recorded for the same host and port through which the node still greets is left up
//! (`vike_client::attach::tunnel_is_up`): ssh would refuse a second forward of the port the first one holds.
//!
//! # A web address: the research cloud's door
//!
//! `connect https://…` (the research-cloud plan's row 11.3) is `crate::cmd::backend`'s `cloud` module over
//! `vike_client::attach::cloud`, the body the desktop's Server line runs too: no ssh. It starts this program again in its
//! hidden cloud-tunnel mode (`vike_client::attach::cloud_tunnel`'s `CLOUD_TUNNEL_MODE`; no separate tunnel program
//! ships), and registers this box's device key through the browser when the door does not know it yet. A web address that is no door's (plain
//! http off loopback, a path) is refused on the usage rung before anything runs.
//!
//! # Nothing secret on the command line
//!
//! TARGET is an ssh destination and a folder (`docs/decisions/0036-credentials-are-read-only-from-the-cli-and-the-mcp-surface.md`):
//! the device key's private half never leaves this box, its PUBLIC half goes to the server on a pipe, and an
//! invitation is read from stdin. The `ssh` command lines carry the host, the forwards and the remote `access add`
//! words, never a key.

use std::process::ExitCode;

use vike_client::attach::target::{ConnectTarget, parse_target};

use crate::cmd::args::{self, Stop};
use crate::cmd::backend::{self, Context};

/// The program name this verb is read under.
const BIN: &str = "vike-trader connect";

const LONG_ABOUT: &str = "\
Attach this box to its server in one command, from the line the server printed.

  vike-trader connect user@host:/folder
      The address line `vikectl install` and `vikectl status` print: register this box's own
      device key there over your ssh login (its PUBLIC half, into that folder's access list),
      raise the ssh tunnel (one local port), record config.node_addr, config.datahub_addr,
      config.backtest_addr and config.hub_proxy (that port), and VERIFY with a signed round trip.
  vike-trader connect HOST
      The same for the device key this box already holds: the tunnel, the rows and the proof,
      no registration.
  vike-trader connect --invitation
      A guest with no login on the server: the ONE invitation its owner sent, read from STDIN,
      never the command line.

Running it again is safe: a key the server already lists is not added twice, and a tunnel this box
raised to the same host through which the server still answers is left up. ssh must log in without a password prompt
(a key in your agent).

  vike-trader connect https://HOST
      The research cloud: this box's device key is registered through your browser (sign in on
      the site and confirm the code shown), this program's own cloud tunnel carries the
      backtest and data hub ports to the door, config.backtest_addr and config.datahub_addr are
      recorded, and a signed round trip verifies. A registration lasts 30 days; connect again to renew it.
`vike-trader backend status` says what this box reaches; `vike-trader backend disconnect` closes the
tunnel.";

/// The `connect` command line.
#[derive(clap::Parser, Debug)]
#[command(
    about = "attach this box to its server in one command, from the line the server printed \
             (user@host:/folder): register its device key over ssh, raise the tunnel, record the \
             dial rows, verify",
    long_about = LONG_ABOUT
)]
struct Cli {
    #[arg(
        value_name = "TARGET",
        help = "user@host:/folder (the line `vikectl status` prints), a bare ssh HOST for the \
                device key this box already holds, or the research cloud's https://HOST"
    )]
    target: Option<String>,
    // Kept RAW: the port's own refusal names the value (`crate::cmd::backend`'s `parse_port`).
    #[arg(
        long,
        value_name = "N",
        help = "the node port to forward and dial, when the server's tradehub is not on the default"
    )]
    port: Option<String>,
    #[arg(
        long,
        help = "a guest's invitation (`vikectl access invite` on the server printed it), read from \
                STDIN, never the command line; it names its own server, so no TARGET"
    )]
    invitation: bool,
}

/// This verb as a `clap` command, for the published reference (`crate::surface`).
pub(crate) fn command() -> clap::Command {
    args::command::<Cli>(BIN)
}

/// Read `connect`'s argv tail into the target (`None`: `--invitation`) and the port. PURE: every refusal, a web
/// address's typed one included, is a usage [`Stop`] before anything is read, run or written.
fn parse(argv: impl Iterator<Item = String>) -> Result<(Option<ConnectTarget>, Option<u16>), Stop> {
    let cli: Cli = args::parse(BIN, argv)?;
    let refuse = |msg: String| Stop::message(BIN, msg);
    let port = cli.port.as_deref().map(backend::parse_port).transpose().map_err(refuse)?;
    let target = match (cli.target, cli.invitation) {
        (Some(text), false) => match parse_target(&text).map_err(refuse)? {
            ConnectTarget::Cloud(_) if port.is_some() => {
                return Err(refuse(
                    "--port is an ssh tunnel's node port: a web address takes none".to_string(),
                ));
            }
            target => Some(target),
        },
        (None, true) => None,
        (Some(_), true) => {
            return Err(refuse(
                "--invitation names its own server, so `connect` takes no TARGET with it"
                    .to_string(),
            ));
        }
        (None, false) => {
            // A PLACEHOLDER host, never a real box's name (`crate::cmd::backend`'s `check_flag_scope` says why).
            return Err(refuse(
                "`connect` needs a TARGET: the line the server printed (`vikectl status`), e.g. \
                 `vike-trader connect app@my-node:/srv/vike`, or --invitation for a guest"
                    .to_string(),
            ));
        }
    };
    Ok((target, port))
}

/// PARSE ONLY, for `crate::cmd::accepts`: would `connect`'s parser take this argv tail?
#[cfg(test)]
pub(super) fn accepts(argv: &[&str]) -> Result<(), String> {
    parse(argv.iter().map(|s| (*s).to_string())).map(|_| ()).map_err(|stop| stop.to_string())
}

/// Run `connect`. Returns the process exit code: `backend connect`'s rungs, a bad target on the usage rung.
pub(crate) fn run(argv: impl Iterator<Item = String>, ctx: &Context<'_>) -> ExitCode {
    let (target, port) = match parse(argv) {
        Ok(parsed) => parsed,
        Err(stop) => return args::finish(&stop),
    };
    match backend::run_connect_to(target, port, ctx) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{BIN}: {}", e.message);
            e.exit.into()
        }
    }
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod connect_tests;
