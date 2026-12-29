//! **Attach this box to a tradehub** (decision
//! `docs/decisions/0288-every-device-signs-with-its-own-key-one-access-list-decides-who-and-a-guest-joins-by-one-invitation.md`):
//! this box's device key and its registration with the server, the ssh tunnel, and its record. ONE
//! implementation for both callers: `vike-trader backend connect` (which then writes the dial rows and
//! verifies) and the desktop's Server group, which runs it IN ITS OWN PROCESS, so a user who has only
//! `vike-desktop` needs no `vike-trader` beside it. The REMOTE side is unchanged: over ssh the server runs
//! its OWN `vike-trader access add`; locally this box runs the system `ssh` client and, for a server on
//! this computer, `docker exec -i`.
//!
//! # The tunnel, and why the exact flags are the flags
//!
//! ```text
//! ssh -N -f -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 -o ServerAliveCountMax=3 \
//!     -o Compression=yes -D 127.0.0.1:<local port> <host>
//! ```
//!
//! - `-D` is ONE local SOCKS5 port (decision
//!   `docs/decisions/0342-a-pc-reaches-a-servers-hubs-through-one-local-port-socks5-through-the-tunnel.md`):
//!   every hub the server runs is reached through it, named as the SERVER sees it (`localhost:<port>` the
//!   node, `localhost:7878` the datahub, `localhost:7880` the backtesthub, [`tunnel_hub`]), so a PC that
//!   runs its own server keeps its 7878-7880. The port is [`TUNNEL_PORT`] when free, else one the system
//!   hands out ([`tunnel_port`]); a recorded tunnel's port is asked for again, so an earlier tunnel still
//!   holding it is refused by ssh rather than left running unrecorded. One ssh, so one `vike-trader backend
//!   disconnect` closes it.
//! - ⚠ **Up is a hub's greeting THROUGH the port, never the port answering** ([`tunnel_hub_greets`]):
//!   OpenSSH holds a SOCKS5 CONNECT's success until the server opens the channel, so a forward the server
//!   refuses arrives as a CLOSE, and the local port answers whatever the server does. ANY hub's greeting
//!   (the node's, the datahub's or the backtesthub's, [`tunnel_any_hub_greets`]): one port carries them all,
//!   so a server whose tradehub is down (an install without one, or its planned restart) still has its
//!   tunnel. Whether the node answers is the connect's final verify, alike on every box.
//! - `-N` runs no remote command: this is a forward, not a login.
//! - `-f` backgrounds ssh **after** the forward is established, which is what makes the pair below
//!   work at all: with `ExitOnForwardFailure=yes`, a non-zero exit from this command means the
//!   FORWARD failed, so the tunnel's success is synchronously observable instead of being something
//!   to poll for. ⚠ It is also why `disconnect` cannot simply hold a child handle.
//!   ⚠ **Windows' OpenSSH does not detach on `-f`** (System32's 9.5p2, measured 2026-11-07: a bare
//!   `ssh -N -f` still ran at 25 s, its forward answering after 1.0 s), so waiting for it hung
//!   `connect` silently. There ssh runs WITHOUT `-f` and the forward IS something to poll for:
//!   [`raise_unforked_tunnel`], until a hub greets through it. ⚠ **`creation_flags` and null stdio are
//!   not enough, measured the same day**: `std::process::Command` always creates a child with `bInheritHandles`, so ssh still held
//!   every inheritable handle of this process, and a caller capturing this command's stdout read no
//!   EOF until the tunnel died (and so did `cmd /c start`). Clearing the flag needs a Win32 call and
//!   this workspace forbids `unsafe`, so PowerShell's `Start-Process` starts ssh instead: the pipe ended
//!   at 1.5 s, ssh outlived its launcher, a bad name passed ssh's 255 through, and a silent address was
//!   stopped at the limit. No test runs on Windows, so the argument list, the script and the poll are
//!   tested on Linux, and only a run of this build on Windows proves the code does the same.
//! - `ExitOnForwardFailure=yes` turns "the port was already taken" from a silent success (an ssh
//!   session sitting there forwarding nothing) into a refusal.
//! - `ServerAliveInterval=30` / `ServerAliveCountMax=3` bound the SILENT death — a sleeping laptop,
//!   a dropped VPN — that the socket never reports.
//! - `Compression=yes` because everything the three hubs answer is JSON, and the link to a server is
//!   the slow part. Measured 2026-11-16 (the owner's PC to the CI box, 23% packet loss on that route): a
//!   Studio run of 66,786 bars took 2.6 s to compute and about 75 s to cross (an answer of about
//!   2.8 MB). 1.97 MB of that run's saved JSON (its equity series and trades) is about 5x smaller
//!   gzipped, and crossed the same ssh in 58 and 63 s compressed against 131 and 118 s plain.
//!
//! # The device key, and the three registrations
//!
//! This box signs with its OWN Ed25519 key ([`invitation::this_device`], made once and kept in this
//! box's `device_key` table), and no server secret is copied to it. [`Source::Server`] pipes the
//! key's PUBLIC half over ONE ssh session into `DIR/bin/vike-trader access add owner DEVICE --role admin`
//! ([`fetch_args`], [`remote_command`], [`send_public_key`]): whoever holds a shell there is the
//! server's owner. [`Source::ThisComputer`] is the same pipe into a server on THIS computer (a Docker
//! Desktop container by `docker exec -i`, or a host install's own `bin/`, [`local_command`]), dialled
//! at 127.0.0.1 with no tunnel. [`Source::Invitation`] is a guest's ONE paste ([`invitation`]).
//! [`Source::Held`] registers nothing and raises the tunnel for the key this box already holds.
//!
//! # A second connect
//!
//! Is the first one again: `access add` of a key the server already lists writes nothing, the dial rows are the same
//! values, and a tunnel this box recorded for the same host and port through which a hub still greets is left as
//! it is ([`tunnel_is_up`]) rather than raised twice, which ssh would refuse with its port taken.
//!
//! What a connect names (`vike-trader connect TARGET`, the desktop's Server line) is read by [`target`]; a web address
//! is the research cloud's door, which both reach through [`cloud`]. Both undo a connect through [`disconnect`], and
//! both end an ssh connect on [`hub_answers`]'s proof: the server's three hubs asked, ONE judge of what they say.

pub mod cloud;
pub mod cloud_tunnel;
pub mod disconnect;
pub mod hub_answers;
pub mod invitation;
pub mod target;

use std::fmt;
use std::io::{self, BufRead as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use vike_config::config::{DEFAULT_BACKTEST_PORT, DEFAULT_DATAHUB_PORT, TUNNEL_RECORD};
use vike_hub_protocol::access::{DeviceKey, OWNER_DEVICE_ROLE};
use vike_hub_protocol::frame::{HubDial, connect_bounded, read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};

use invitation::{DEVICE_OWNER, Invitation, held_device, join, this_device};

/// Which rung a refusal belongs on: `vike-trader`'s exit ladder maps each one (`Usage` 2, `Failed` 1,
/// `Connect` 3, `Refused` 4); the desktop shows the message. [`attach`] uses the first three, the live
/// account report (`crate::account_report`'s `ReportError`) all four.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rung {
    /// The command line (or the pasted text) was wrong.
    Usage,
    /// This box refused, or a server answered no.
    Failed,
    /// A service could not be reached.
    Connect,
    /// The answer would be wrong, so none is given (`vike-trader`'s `Exit::Refused`).
    Refused,
}

/// A refusal of [`attach`] or one of its steps, in the words the verb always printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachError {
    /// The rung it exits on.
    pub rung: Rung,
    /// What went wrong.
    pub message: String,
}

impl AttachError {
    /// The command line was wrong.
    pub fn usage(message: impl Into<String>) -> Self {
        Self { rung: Rung::Usage, message: message.into() }
    }

    /// This box refused, or a server answered no.
    pub fn failed(message: impl Into<String>) -> Self {
        Self { rung: Rung::Failed, message: message.into() }
    }

    /// A service could not be reached.
    pub fn connect(message: impl Into<String>) -> Self {
        Self { rung: Rung::Connect, message: message.into() }
    }
}

impl fmt::Display for AttachError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// A result of this module.
pub type AttachResult<T> = Result<T, AttachError>;

/// Where a run's words go. The CLI prints them; the desktop keeps them for its Server group, which
/// has no terminal.
pub struct Words<'a> {
    /// Each line the run says.
    pub say: &'a dyn Fn(&str),
    /// A warning that does not stop the run (the CLI's stderr).
    pub warn: &'a dyn Fn(&str),
    /// A child's (ssh's, docker's, the cloud registration's) own output: `true` lets it write to this
    /// process's streams as a terminal shows it (the CLI); `false` reads it and hands each line to
    /// [`Self::say`] as it comes (the desktop: the registration's code must show while it waits).
    pub inherit: bool,
}

impl Words<'_> {
    /// Run `command` to its end with its output where [`Self::inherit`] says, and its stdin piped
    /// only when `input` is given (written, then closed).
    fn run(&self, mut command: Command, input: Option<&str>) -> io::Result<ExitStatus> {
        // Captured: ONE pipe for both streams, read to its end, so each line is said as it comes.
        let captured = if self.inherit {
            command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
            None
        } else {
            let (reader, writer) = io::pipe()?;
            command.stdout(writer.try_clone()?).stderr(writer);
            Some(reader)
        };
        command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        hide_window(&mut command);
        let mut child = command.spawn()?;
        // This process's copies of the pipe's writing end: the pipe ends when the child's do.
        drop(command);
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            // Dropping the pipe closes it, which ends the input.
            let _ = writeln!(stdin, "{text}");
        }
        if let Some(reader) = captured {
            // Bytes, not `lines()`: a line that is not UTF-8 must not stop the read, or a child still writing would
            // block on a full pipe and `wait` with it.
            for line in io::BufReader::new(reader).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches('\r');
                if !line.trim().is_empty() {
                    (self.say)(line);
                }
            }
        }
        child.wait()
    }
}

/// Where this box registers its device key, if anywhere, before the tunnel.
pub enum Source<'a> {
    /// A remote server's project folder, reached over ssh (`connect HOST --server-project DIR`).
    Server(&'a str),
    /// The server on THIS computer: `docker:NAME` or its project folder (`connect --local-server`),
    /// dialled at 127.0.0.1 with no tunnel.
    ThisComputer(&'a str),
    /// A guest's invitation (`connect --invitation`).
    Invitation(&'a Invitation),
    /// None: the device key this box already holds.
    Held,
}

/// The `config` section's CLIENT-side dial key of the tradehub, the address [`Attached::dial`] is
/// filed under and the one `vike-trader backend status` asks. `crates/vike-config/src/config.rs`'s
/// `Config::node_addr` sorts every address by whose box holds the value and whether that box listens
/// or dials.
pub const DIAL_ADDRESS_KEY: &str = "config.node_addr";

/// The same box's dial key of its datahub (`Config::datahub_addr`), for [`Attached::datahub_dial`].
pub const DATAHUB_DIAL_KEY: &str = "config.datahub_addr";

/// The same box's dial key of its backtest hub (`Config::backtest_addr`), which a tunnelled connect files beside the
/// datahub's ([`Attached::backtest_dial`]), and a cloud connect too (`cloud_tunnel::dial_rows`).
pub const BACKTEST_DIAL_KEY: &str = "config.backtest_addr";

/// The same box's ONE local SOCKS5 port every hub dial goes through (`Config::hub_proxy`, decision 0342): the row a
/// tunnel's connect files beside the dial addresses, and the one a running desktop adopts at once.
pub const HUB_PROXY_KEY: &str = "config.hub_proxy";

/// A tunnel's ONE local port when it is free (decision 0342): beside the hubs' 7878-7880, which a PC that runs its own
/// server keeps. The ssh tunnel and the cloud tunnel both ask for it first ([`tunnel_port`]).
pub const TUNNEL_PORT: u16 = 7877;

/// What [`attach`] leaves: this box's device key and the addresses it is now dialled at.
pub struct Attached {
    /// The key every dial of this box signs with.
    pub device: DeviceKey,
    /// The tradehub's dial address (`config.node_addr`).
    pub dial: String,
    /// The datahub's dial address (`config.datahub_addr`).
    pub datahub_dial: String,
    /// The backtest hub's dial address (`config.backtest_addr`), filed only through a tunnel ([`Attached::dial_rows`]):
    /// a direct dial leaves the row as it was, since it is also a backtest hub's bind on a box that runs one, and only
    /// asks it ([`hub_answers::hubs_verify`]).
    pub backtest_dial: String,
    /// The ssh tunnel's ONE local SOCKS5 port every address above is dialled through ([`tunnel_hub`]); `None` for a
    /// direct dial.
    pub proxy: Option<SocketAddr>,
}

impl Attached {
    /// The settings rows a connect files once attached, in the order it writes them: `vike-trader backend
    /// connect` and the desktop's Server group each write them through
    /// [`crate::settings_row::write_setting_journalled`]. Through a tunnel the last is [`HUB_PROXY_KEY`], the port
    /// every address before it is reached through; a direct dial files none, and the caller removes one an earlier
    /// tunnel filed (a row holds an IP and a port or nothing).
    pub fn dial_rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = vec![
            (DIAL_ADDRESS_KEY, self.dial.clone()),
            (DATAHUB_DIAL_KEY, self.datahub_dial.clone()),
        ];
        if let Some(proxy) = self.proxy {
            rows.push((BACKTEST_DIAL_KEY, self.backtest_dial.clone()));
            rows.push((HUB_PROXY_KEY, proxy.to_string()));
        }
        rows
    }
}

/// `connect`'s steps 2 and 3: this box's device key and its registration (BEFORE the tunnel: a
/// server that will not take it raises nothing), then the tunnel and its record. `--no-tunnel`
/// (`no_tunnel`) dials the host itself, and so does [`Source::ThisComputer`] (a server on this
/// computer has no forward to raise); otherwise each dial address is the hub as the SERVER names it,
/// reached through the tunnel's one local port ([`Attached::proxy`]), which is what makes a
/// loopback-bound daemon reachable at all.
///
/// `state_dir` is where the tunnel's record goes ([`record_tunnel`]); `now_ms` stamps it.
///
/// # Errors
/// The step that refused, on its rung.
pub fn attach(
    host: &str,
    port: u16,
    no_tunnel: bool,
    source: Source<'_>,
    settings_dir: &Path,
    state_dir: Option<&Path>,
    now_ms: i64,
    words: &Words<'_>,
) -> AttachResult<Attached> {
    let local = matches!(source, Source::ThisComputer(_));
    let device = match source {
        Source::Invitation(invitation) => join(invitation, settings_dir, words)?.0,
        Source::Server(project) => {
            let (key, device) = this_device(settings_dir, words)?;
            let mut ssh = Command::new("ssh");
            ssh.args(fetch_args(host, &remote_command(project, &device)?));
            send_public_key(ssh, host, &key, &device, words)?;
            key
        }
        Source::ThisComputer(server) => {
            let (key, device) = this_device(settings_dir, words)?;
            let from = format!("the server on this computer ({server})");
            send_public_key(local_command(server, &device)?, &from, &key, &device, words)?;
            key
        }
        Source::Held => held_device(settings_dir)?.map(|(key, _)| key).ok_or_else(|| {
            AttachError::failed(format!(
                "this box holds no device key, so it has nothing to sign with. Register one with \
                 the server: `vike-trader connect {host}:<its project folder>` (over your ssh \
                 login), or paste its owner's invitation into `vike-trader connect --invitation`. \
                 Nothing was done."
            ))
        })?,
    };
    if no_tunnel || local {
        let why = if no_tunnel { "--no-tunnel" } else { "--local-server" };
        (words.say)(&format!("{why}: dialling {host}:{port} directly, raising no ssh forward"));
        let [datahub_dial, backtest_dial] = [DEFAULT_DATAHUB_PORT, DEFAULT_BACKTEST_PORT]
            .map(|hub_port| format!("{host}:{hub_port}"));
        let dial = format!("{host}:{port}");
        return Ok(Attached { device, dial, datahub_dial, backtest_dial, proxy: None });
    }
    let record = tunnel_record_path(state_dir);
    let recorded = record.as_deref().and_then(read_tunnel);
    let recorded_local = record.as_deref().and_then(read_tunnel_local_port);
    let up = tunnel_is_up(recorded, recorded_local, host, port, tunnel_hub_greets);
    let local_port = match recorded_local {
        Some(local) if up => {
            (words.say)(&format!("tunnel already up: {} {host}", forward_args(local).join(" ")));
            local
        }
        // The recorded port even when held, unlike the cloud tunnel's raise, which stops its own first: an earlier ssh
        // still holding it is refused by ssh, never left running unrecorded beside this one.
        _ => {
            let local = recorded_local.unwrap_or_else(|| tunnel_port(0));
            raise_tunnel(host, port, local, words)?;
            (words.say)(&format!("tunnel up: {} {host}", forward_args(local).join(" ")));
            record_tunnel(state_dir, host, port, local, ssh_server_port(host), now_ms, words);
            local
        }
    };
    let hub = |hub_port| tunnel_hub(local_port, hub_port);
    Ok(Attached {
        device,
        dial: hub(port).target,
        datahub_dial: hub(DEFAULT_DATAHUB_PORT).target,
        backtest_dial: hub(DEFAULT_BACKTEST_PORT).target,
        proxy: hub(port).proxy,
    })
}

/// The `vike-trader` words that register this box's device key on a server: the OWNER's device at the
/// role `admin` (whoever runs a command there owns that server), the public key on stdin. `device` is
/// a `valid_name`, so it needs no quoting.
fn register_words(device: &str) -> [&str; 6] {
    ["access", "add", DEVICE_OWNER, device, "--role", OWNER_DEVICE_ROLE.word()]
}

/// The command `--server-project DIR` runs on the server, over ssh: that project's own `vike-trader`,
/// aimed at that project's settings, registering this box's device key from the pipe ssh gives it.
/// PURE.
///
/// ⚠ The path is put inside single quotes on the REMOTE shell's command line, so it is held to an
/// absolute path of plain characters (letters, digits, `/`, `.`, `_`, `-`): anything else — a quote,
/// a space, a `$` — is refused rather than escaped, and nothing is sent.
///
/// # Errors
/// A folder that is not such a path.
pub fn remote_command(project: &str, device: &str) -> AttachResult<String> {
    let root = project.trim_end_matches('/');
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-');
    if !root.starts_with('/') || !root.chars().all(plain) {
        return Err(AttachError::usage(format!(
            "--server-project takes the server's project folder as an absolute path of letters, \
             digits, `/`, `.`, `_` and `-` (the folder that holds bin/vike-trader and settings/), not \
             '{project}'. Nothing was sent."
        )));
    }
    let words = register_words(device).join(" ");
    Ok(format!("VIKE_SETTINGS_DIR='{root}/settings' '{root}/bin/vike-trader' {words}"))
}

/// The `ssh` argument list of the registration: no terminal on the far side (`-T`, so `access add`
/// reads the pipe), a bounded connect, the host and the one command. PURE.
pub fn fetch_args(host: &str, remote: &str) -> Vec<String> {
    ["-T", "-o", "ConnectTimeout=15", host, remote].map(str::to_string).to_vec()
}

/// The command `--local-server WHERE` runs on THIS computer, the pipe twin of [`remote_command`]:
/// `docker:NAME` runs the image's own `vike-trader` inside the container `NAME` (`docker exec -i`,
/// which inherits the container's `VIKE_SETTINGS_DIR` and passes the pipe), and an absolute folder
/// runs `WHERE/bin/vike-trader` aimed at `WHERE/settings` (the host install). No shell reads either
/// line, so nothing is quoted. Whoever can run either already owns that server's `vike.db`.
///
/// # Errors
/// A container name that reads as a flag, or a folder that is not absolute.
pub fn local_command(server: &str, device: &str) -> AttachResult<Command> {
    let words = register_words(device);
    if let Some(name) = server.strip_prefix("docker:") {
        if name.is_empty() || name.starts_with('-') {
            return Err(AttachError::usage(format!(
                "--local-server docker:NAME names the server's container (vikectl names it `vike`), \
                 not '{server}'. Nothing was sent."
            )));
        }
        let mut docker = Command::new("docker");
        docker.args(["exec", "-i", name, "/opt/vike/bin/vike-trader"]).args(words);
        return Ok(docker);
    }
    let root = Path::new(server);
    if !root.is_absolute() {
        return Err(AttachError::usage(format!(
            "--local-server takes `docker:NAME` or the server's project folder as an absolute path \
             (the folder that holds bin/vike-trader and settings/), not '{server}'. Nothing was sent."
        )));
    }
    let mut cli = Command::new(root.join("bin").join("vike-trader"));
    cli.args(words).env(vike_paths::state_path::SETTINGS_DIR_ENV, root.join("settings"));
    Ok(cli)
}

/// Register this box's device key at `from` by running `command` ([`fetch_args`]' ssh, or
/// [`local_command`]): the key's PUBLIC half, 64 lower-case hex characters, goes to its stdin, and
/// its own words go where `words` says. The private half never leaves this box.
///
/// # Errors
/// A command that would not run, or that exited non-zero.
pub fn send_public_key(
    command: Command,
    from: &str,
    key: &DeviceKey,
    device: &str,
    words: &Words<'_>,
) -> AttachResult<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = words
        .run(command, Some(&vike_utility::hex::hex_lower(&key.public_key())))
        .map_err(|e| {
            AttachError::connect(format!(
                "could not run `{program}` to register this box at {from}: {e}. Nothing was \
                 registered."
            ))
        })?;
    if !status.success() {
        let code = status.code().map_or_else(|| "signal".to_string(), |c| c.to_string());
        return Err(AttachError::connect(format!(
            "{from} did not register this box's device key (`{program}` exit {code}; its own words \
             are above). The usual causes: the host is unreachable or your ssh key is not accepted \
             there, --server-project or --local-server does not name the folder holding \
             bin/vike-trader (or the container is not running), or that vike-trader is older than \
             `access add` (decision 0288)."
        )));
    }
    let role = OWNER_DEVICE_ROLE.word();
    (words.say)(&format!(
        "registered this box's device key {} at {from} as {DEVICE_OWNER}/{device}, role {role} (its \
         public half only)",
        key.key_id()
    ));
    Ok(())
}

/// The tunnel's forward: ONE `-D`, a SOCKS5 port on this box's loopback at `local_port` (the module doc), which
/// `vike-trader backend disconnect`'s pattern matches and then the host, with anything between. PURE.
pub fn forward_args(local_port: u16) -> Vec<String> {
    vec!["-D".to_string(), format!("127.0.0.1:{local_port}")]
}

/// The whole `ssh` argument list. `fork` is every box's but Windows' (the module doc): `-f`, or else
/// `BatchMode=yes`, because an ssh with no console a person can see must fail at once where it would
/// ask. PURE, so both shapes are unit-tested here, where no Windows test runs.
pub fn ssh_args(host: &str, local_port: u16, fork: bool) -> Vec<String> {
    let mut args = vec!["-N".to_string()];
    if fork {
        args.push("-f".to_string());
    } else {
        args.extend(["-o".to_string(), "BatchMode=yes".to_string()]);
    }
    for option in [
        "ExitOnForwardFailure=yes",
        "ServerAliveInterval=30",
        "ServerAliveCountMax=3",
        "Compression=yes",
    ] {
        args.extend(["-o".to_string(), option.to_string()]);
    }
    args.extend(forward_args(local_port));
    args.push(host.to_string());
    args
}

/// The refusal of a tunnel at `local_port` that did not come up, `why` in ssh's own terms.
fn refused_to_forward(host: &str, local_port: u16, why: &str) -> AttachError {
    AttachError::connect(format!(
        "ssh refused to open 127.0.0.1:{local_port} to {host} ({why}). The usual causes, in \
         order: the local port is already taken, by an earlier tunnel (`vike-trader backend \
         disconnect` closes the one this command raised) or by another program, the host is \
         unreachable, your ssh key is not accepted there, or no hub greets there. Nothing was \
         written."
    ))
}

/// Raise the forward at `local_port` to `host`, whose node listens on `port`. Blocks until ssh has either
/// established it or refused — see the module doc for why `-f` plus `ExitOnForwardFailure=yes` is what buys that,
/// and for Windows, where it does not and a hub's greeting through the port is waited for ([`tunnel_any_hub_greets`]).
/// ⚠ ssh's output is this process's own or nothing, never a pipe: a forked ssh would hold a pipe
/// open for the tunnel's whole life.
///
/// # Errors
/// An ssh that would not start or did not forward.
pub fn raise_tunnel(host: &str, port: u16, local_port: u16, words: &Words<'_>) -> AttachResult<()> {
    if cfg!(windows) {
        return raise_unforked_tunnel(host, port, local_port);
    }
    let mut ssh = Command::new("ssh");
    ssh.args(ssh_args(host, local_port, true));
    if !words.inherit {
        ssh.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    }
    let status = ssh.status().map_err(no_ssh(host))?;
    if !status.success() {
        let code = status.code().map_or_else(|| "signal".to_string(), |c| c.to_string());
        return Err(refused_to_forward(host, local_port, &format!("exit {code}")));
    }
    Ok(())
}

/// The failure of an ssh that would not start.
fn no_ssh(host: &str) -> impl Fn(io::Error) -> AttachError + '_ {
    move |e| {
        AttachError::connect(format!(
            "could not run `ssh` to raise the tunnel to {host}: {e}. Pass --no-tunnel if this \
             client is already inside the trust boundary."
        ))
    }
}

/// How long the launcher of [`raise_unforked_tunnel`] gives ssh to log in, bind its port and carry a hub's
/// greeting, for a host that takes a connection and then says nothing.
pub const TUNNEL_WAIT: Duration = Duration::from_secs(30);

/// What that launcher exits with when [`TUNNEL_WAIT`] ran out and it stopped ssh.
const TUNNEL_GAVE_UP: i32 = 124;

/// This side's limit on the launcher itself, past [`TUNNEL_WAIT`] so that it is the launcher that
/// stops ssh. Meeting it means the launcher hung, which can leave an ssh behind, and the refusal says so.
const LAUNCHER_WAIT: Duration = Duration::from_secs(40);

/// [`raise_tunnel`] where `-f` does not return (the module doc): a launcher starts ssh with nothing
/// inherited and stays beside it until a hub of the server whose node is at `port` greets through `local_port`
/// ([`tunnel_any_hub_greets`]), and is then ended, which leaves ssh up; with no greeting the launcher stops ssh at
/// [`TUNNEL_WAIT`].
///
/// ⚠ A port that answers BEFORE ssh runs is somebody else's, and asking afterwards could not tell: it
/// would answer at once while ssh, still logging in, has not yet met `ExitOnForwardFailure`. So it is
/// refused first, as ssh itself refuses it on every other box.
fn raise_unforked_tunnel(host: &str, port: u16, local_port: u16) -> AttachResult<()> {
    if port_answers(local_port) {
        let why = format!("local port {local_port} already answers");
        return Err(refused_to_forward(host, local_port, &why));
    }
    let greets = |local: u16| tunnel_any_hub_greets(local, port, tunnel_hub_greets);
    match launch_detached("ssh", &ssh_args(host, local_port, false), vec![local_port], greets) {
        Ok(()) => Ok(()),
        Err(Launch::NoLauncher(e)) => Err(AttachError::connect(format!(
            "could not run `powershell.exe`, which starts ssh on Windows, to raise the tunnel to \
             {host}: {e}. Pass --no-tunnel if this client is already inside the trust boundary."
        ))),
        Err(Launch::NotUp(why)) => Err(refused_to_forward(host, local_port, &why)),
    }
}

/// Why [`launch_detached`] left nothing running.
pub(crate) enum Launch {
    /// `powershell.exe` would not start.
    NoLauncher(io::Error),
    /// The program's ports did not all answer: why, in words.
    NotUp(String),
}

/// **Start `program` with `args` on Windows so it outlives this process and holds none of its handles** (the module
/// doc says why `Command` cannot): a hidden PowerShell `Start-Process` ([`detached_script`]), stayed beside until
/// every one of `ports` `answers` ([`wait_for_forwards`]), then ended, which leaves `program` up. The ssh tunnel starts
/// this way (a hub greeting through its port), and so does the cloud tunnel (`crate::attach::cloud_tunnel`, its port).
pub(crate) fn launch_detached(
    program: &str,
    args: &[String],
    ports: Vec<u16>,
    answers: impl Fn(u16) -> bool,
) -> Result<(), Launch> {
    let script = detached_script(program, args);
    let mut launcher = Command::new("powershell.exe");
    launcher
        .args(["-NoProfile", "-NonInteractive", "-Command", script.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_window(&mut launcher);
    let mut child = launcher.spawn().map_err(Launch::NoLauncher)?;
    wait_for_forwards(&mut child, ports, answers, LAUNCHER_WAIT).map_err(Launch::NotUp)?;
    // It holds the caller's pipes for as long as it lives. The program is no child it can take with it.
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

/// The launcher's script. `Start-Process` starts `program` (ssh, or the cloud tunnel) through the shell, which inherits no
/// handle, and keeps its own console hidden; the script then waits on it, so the launcher's exit IS the program's, and
/// stops it at [`TUNNEL_WAIT`]. PURE, so it is tested where no Windows test runs. `Start-Process` joins an
/// `-ArgumentList` array with bare spaces and quotes nothing (a state path under `C:\Users\John Smith` became two
/// arguments), so the arguments go as ONE string, [`windows_command_line`]. The program and that string are each a
/// single-quoted literal, which PowerShell ends at any of its five single quotes (`'` and U+2018 to U+201B) and reads
/// each one doubled as itself: so each is doubled.
fn detached_script(program: &str, args: &[String]) -> String {
    let quote = |text: &str| {
        let doubled = |c: char| matches!(c, '\'' | '\u{2018}'..='\u{201b}');
        let body: String = text
            .chars()
            .flat_map(|c| std::iter::repeat_n(c, 1 + usize::from(doubled(c))))
            .collect();
        format!("'{body}'")
    };
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $p = Start-Process {} -WindowStyle Hidden -PassThru -ArgumentList {}; \
         $null = $p.Handle; \
         if ($p.WaitForExit({})) {{ exit $p.ExitCode }}; \
         Stop-Process -Id $p.Id -Force; exit {TUNNEL_GAVE_UP}",
        quote(program),
        quote(&windows_command_line(args)),
        TUNNEL_WAIT.as_millis()
    )
}

/// `args` as one Windows command line that `CommandLineToArgvW` (and the C runtime ssh and this program read
/// their arguments with) splits back into exactly `args`. An argument that is empty or holds a space, a tab or a
/// double quote is put in double quotes; inside them a double quote is escaped with a backslash, and the backslashes
/// before an escaped quote or the closing one are doubled. Every other backslash is read as itself, so it is left
/// as it is. PURE.
fn windows_command_line(args: &[String]) -> String {
    let one = |arg: &String| {
        if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
            return arg.clone();
        }
        let mut quoted = String::from('"');
        let mut backslashes = 0;
        for c in arg.chars() {
            if c == '\\' {
                backslashes += 1;
                continue;
            }
            let run = if c == '"' { 2 * backslashes + 1 } else { backslashes };
            quoted.extend(std::iter::repeat_n('\\', run));
            quoted.push(c);
            backslashes = 0;
        }
        quoted.extend(std::iter::repeat_n('\\', 2 * backslashes));
        quoted.push('"');
        quoted
    };
    args.iter().map(one).collect::<Vec<_>>().join(" ")
}

/// The server's hub ports one tunnel carries, the node's first, then the datahub's and the backtesthub's, none
/// twice: [`tunnel_any_hub_greets`] asks them in that order, and the desktop's Studio reads a loopback address on one
/// of them as the tunnel's server.
pub fn forward_ports(port: u16) -> Vec<u16> {
    let mut ports = vec![port];
    for other in [DEFAULT_DATAHUB_PORT, DEFAULT_BACKTEST_PORT] {
        if !ports.contains(&other) {
            ports.push(other);
        }
    }
    ports
}

/// **A tunnel's ONE local port** for a new start, the cloud tunnel's and the ssh tunnel's: the `recorded` one (its
/// record's, 0 for none) when it is free on `127.0.0.1`, so a raise again keeps the port this box dials; else
/// [`TUNNEL_PORT`] when free; otherwise one the system hands out.
// shortcut: the port is let go before the tunnel binds it, so another program may take it between; the start then
// fails on its bind and says so.
pub fn tunnel_port(recorded: u16) -> u16 {
    let free = |port: u16| port != 0 && TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok();
    if let Some(port) = [recorded, TUNNEL_PORT].into_iter().find(|port| free(*port)) {
        return port;
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|l| l.local_addr())
        .map_or(TUNNEL_PORT, |addr| addr.port())
}

/// **A hub through the tunnel at `port`**: `hub_port` as the far end names it (`localhost:<hub_port>`: an ssh server
/// matches the guest's `permitopen="localhost:…"` against that word, and the cloud tunnel carries a CONNECT by its
/// port alone), reached through the tunnel's SOCKS5 port on this box's loopback ([`tunnel_proxy`]), paired by
/// `crate::resolved::hub_dial` as every hub dial is.
pub fn tunnel_hub(port: u16, hub_port: u16) -> HubDial {
    crate::resolved::hub_dial(&format!("localhost:{hub_port}"), Some(tunnel_proxy(port)))
}

/// A tunnel's SOCKS5 port at `port` on this box's loopback, as `config.hub_proxy` names it.
pub fn tunnel_proxy(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// **The port ssh reaches `host` on**, as ssh itself resolves it, once, when a connect raises the tunnel: the
/// configuration `ssh -G HOST` resolves, the `Port` of `~/.ssh/config` included ([`ssh_config_port`]). `None` when
/// ssh would not run or say: the record then names no server port, and no line guesses one.
pub fn ssh_server_port(host: &str) -> Option<u16> {
    let mut ssh = Command::new("ssh");
    ssh.args(["-G", host]).stdin(Stdio::null()).stderr(Stdio::null());
    hide_window(&mut ssh);
    let out = ssh.output().ok().filter(|out| out.status.success())?;
    ssh_config_port(&String::from_utf8_lossy(&out.stdout))
}

/// The `port` line of `ssh -G`'s output (one `keyword value` per line, the keywords lower-case). PURE.
pub fn ssh_config_port(config: &str) -> Option<u16> {
    config.lines().find_map(|line| line.trim().strip_prefix("port ")?.trim().parse().ok())
}

/// **Which recorded tunnel a set `config.hub_proxy` is** ([`hub_proxy_tunnel`]), for its words ([`hub_proxy_words`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubProxyTunnel {
    /// The ssh tunnel ([`tunnel_record_path`]'s record names the port), and the ssh port its server is reached on as
    /// the record names it ([`read_tunnel_ssh_port`]): `None` for a record written before it was recorded.
    Ssh {
        /// The server's ssh port, as `ssh -G` resolved it at the connect ([`ssh_server_port`]).
        server_port: Option<u16>,
    },
    /// The research cloud's tunnel (`cloud_tunnel::cloud_tunnel_record_path`'s record names it).
    Cloud,
    /// No record of this box names the port: a row set by hand, or one whose tunnel's record is gone.
    Unrecorded,
}

/// Which tunnel recorded under `state_dir` listens on `proxy`'s port: the cloud tunnel's record, then the ssh
/// tunnel's. Reads the two records; no `state_dir` is [`HubProxyTunnel::Unrecorded`].
pub fn hub_proxy_tunnel(state_dir: Option<&Path>, proxy: SocketAddr) -> HubProxyTunnel {
    let Some(state) = state_dir else { return HubProxyTunnel::Unrecorded };
    let port = proxy.port();
    let cloud = cloud_tunnel::cloud_tunnel_read(&cloud_tunnel::cloud_tunnel_record_path(state));
    let ssh = state.join(TUNNEL_RECORD);
    if cloud.is_some_and(|record| record.port == port) {
        HubProxyTunnel::Cloud
    } else if read_tunnel_local_port(&ssh) == Some(port) {
        HubProxyTunnel::Ssh { server_port: read_tunnel_ssh_port(&ssh) }
    } else {
        HubProxyTunnel::Unrecorded
    }
}

/// **A set `config.hub_proxy` in words**, the one line `vike-trader backend status` and the desktop's Server group both
/// show: how the server is reached (ssh on its recorded server port, or the cloud) and the port on THIS computer every
/// hub goes through (decision 0342). A record that names no server port says none. A proxy off loopback is no tunnel
/// of this box and is named whole. PURE.
pub fn hub_proxy_words(proxy: SocketAddr, tunnel: HubProxyTunnel) -> String {
    let local = proxy.port();
    match tunnel {
        _ if !proxy.ip().is_loopback() => format!("every hub goes through the proxy at {proxy}"),
        HubProxyTunnel::Ssh { server_port: Some(server) } => {
            format!("connected over ssh (server port {server}), local port {local}")
        }
        HubProxyTunnel::Ssh { server_port: None } => {
            format!("connected over ssh, local port {local}")
        }
        HubProxyTunnel::Cloud => format!("connected through the cloud, local port {local}"),
        HubProxyTunnel::Unrecorded => format!("local port {local}, no tunnel recorded on it"),
    }
}

/// **Whether a hub greets through the tunnel at `port`**: a CONNECT to `hub_port` through it ([`tunnel_hub`], the one
/// dial `connect_bounded`), a `Hello`, and a `Welcome` read back. Any version: a hub greets with its own whatever the
/// client's. The port answering says only that the tunnel runs: a CONNECT the far end refuses comes back as a refusal
/// code or, from OpenSSH, as a close, and only the greeting says a hub is behind it.
///
/// # Errors
/// The dial, the CONNECT or the read failed, or the first frame is no greeting.
pub fn tunnel_hub_greets(port: u16, hub_port: u16) -> io::Result<()> {
    let mut stream = connect_bounded(tunnel_hub(port, hub_port))?;
    write_frame(&mut stream, &HandshakeFrame::Hello { proto_version: 0 })?;
    match serde_json::from_slice(&read_frame_raw(&mut stream)?) {
        Ok(HandshakeReply::Welcome { .. }) => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the first frame through to localhost:{hub_port} is no hub's greeting"),
        )),
    }
}

/// **Whether any hub greets through the tunnel at `local_port`**: the node at `port` first, then the datahub and the
/// backtesthub ([`forward_ports`]), stopping at the first that greets, each asked once by `greets(local_port,
/// hub_port)` ([`tunnel_hub_greets`] in a run, one bounded dial). With ONE port (decision 0342) any greeting proves the
/// forward reaches the server, so a server whose tradehub is down still has its tunnel up; whether the node answers is
/// the connect's final verify. The one readiness of the ssh tunnel: Windows' wait ([`raise_unforked_tunnel`]) and a
/// second connect's ([`tunnel_is_up`]). PURE given `greets`.
pub fn tunnel_any_hub_greets(
    local_port: u16,
    port: u16,
    greets: impl Fn(u16, u16) -> io::Result<()>,
) -> bool {
    forward_ports(port).into_iter().any(|hub_port| greets(local_port, hub_port).is_ok())
}

/// Whether the tunnel this box `recorded` ([`read_tunnel`], its port [`read_tunnel_local_port`]) is the one a connect
/// to `host` on `port` would raise and is still up: a hub greets through its port ([`tunnel_any_hub_greets`] over
/// `greets`). PURE given `greets` ([`tunnel_hub_greets`] in a run). A record says what was raised, never what is up, so
/// a record alone is not enough; one with no port (the three `-L` forwards before decision 0342) is no tunnel this
/// connect raises.
pub fn tunnel_is_up(
    recorded: Option<(String, u16)>,
    local_port: Option<u16>,
    host: &str,
    port: u16,
    greets: impl Fn(u16, u16) -> io::Result<()>,
) -> bool {
    recorded.is_some_and(|(h, p)| h == host && p == port)
        && local_port.is_some_and(|local| tunnel_any_hub_greets(local, port, greets))
}

/// Whether something takes a connection on this box's `port`. Once a tunnel has bound it that is the
/// tunnel's listener, so this says it runs and nothing of the daemon behind it ([`tunnel_hub_greets`] does).
pub fn port_answers(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

/// No console window of its own for a child, on a caller that has none to share (the desktop has
/// none, and starts every child through here).
#[cfg(windows)]
pub fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Unreached: only Windows opens a console for a console child.
#[cfg(not(windows))]
pub fn hide_window(_command: &mut Command) {}

/// One look at a raising tunnel.
#[derive(Debug, PartialEq, Eq)]
enum TunnelLook {
    Up,
    Wait,
    Refused(String),
}

/// What one look says. PURE. An exit outranks everything: ssh gone means the ports that answer are not
/// its own.
fn tunnel_look(exit: Option<i32>, all_answer: bool, out_of_time: bool) -> TunnelLook {
    match exit {
        Some(TUNNEL_GAVE_UP) => TunnelLook::Refused(format!(
            "its forwards did not answer within {}s, so it was stopped",
            TUNNEL_WAIT.as_secs()
        )),
        // Its stderr went nowhere: nothing it inherits may hold the caller's pipe.
        Some(code) => {
            TunnelLook::Refused(format!("exit {code}; `ssh -N <host>` by hand shows its own words"))
        }
        None if all_answer => TunnelLook::Up,
        None if out_of_time => TunnelLook::Refused(
            "its launcher did not answer in time, and an ssh may be left running: `Get-Process \
             ssh` shows it"
                .to_string(),
        ),
        None => TunnelLook::Wait,
    }
}

/// Wait for every one of `ports` to answer while `child` lives, for `wait` at most, each asked until it
/// has answered once. On a refusal the child is stopped and gone; on an answer it is left running.
///
/// # Errors
/// Why the forwards did not come up.
pub fn wait_for_forwards(
    child: &mut Child,
    mut ports: Vec<u16>,
    answers: impl Fn(u16) -> bool,
    wait: Duration,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        // An exit with no code (a Unix signal, never on Windows) or that cannot be read is an exit.
        let exit = match child.try_wait() {
            Ok(status) => status.map(|s| s.code().unwrap_or(-1)),
            Err(_) => Some(-1),
        };
        ports.retain(|port| !answers(*port));
        match tunnel_look(exit, ports.is_empty(), started.elapsed() >= wait) {
            TunnelLook::Up => return Ok(()),
            TunnelLook::Wait => std::thread::sleep(Duration::from_millis(200)),
            TunnelLook::Refused(why) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(why);
            }
        }
    }
}

/// `<state_dir>/node/tunnel.json`: one file, overwritten by each `connect`, removed by a disconnect
/// ([`disconnect`]), and read by the desktop, which raises the forward again at its start. ⚠ It
/// records the FORWARD, not a pid, and that is forced by `-f`: ssh forks and the process this module
/// spawned exits immediately, so there is no child handle to keep and no pid to store that would
/// still be the tunnel's. What CAN be recorded is the thing that identifies it on any box — the
/// forward spec and the host: `host`, the node's `port` on it, and `local_port`, the one SOCKS5 port
/// (absent from a record of the three `-L` forwards before decision 0342), and beside it `ssh_port`, the
/// server's ssh port as `ssh -G` resolved it ([`ssh_server_port`]; absent from an older record, or when
/// ssh would not say). On Windows ssh is no child of this process either ([`raise_unforked_tunnel`]),
/// and the record says the same true thing.
pub fn tunnel_record_path(state_dir: Option<&Path>) -> Option<PathBuf> {
    state_dir.map(|d| d.join(TUNNEL_RECORD))
}

/// Record the forward just raised: to `host`, its node on `port`, through `local_port`, its server reached on
/// `ssh_port` (none is left out). Best-effort by design: a tunnel that is UP with no record is a working client that
/// `disconnect` cannot close automatically, while failing `connect` over an unwritable state directory would refuse a
/// chain that otherwise works.
pub fn record_tunnel(
    state_dir: Option<&Path>,
    host: &str,
    port: u16,
    local_port: u16,
    ssh_port: Option<u16>,
    now_ms: i64,
    words: &Words<'_>,
) {
    let Some(path) = tunnel_record_path(state_dir) else { return };
    let mut body = serde_json::json!({
        "host": host, "port": port, "local_port": local_port, "raised_ms": now_ms
    });
    if let Some(ssh_port) = ssh_port {
        body["ssh_port"] = ssh_port.into();
    }
    let wrote = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| {
        vike_utility::atomic_file::write_atomic(&path, format!("{body}\n").as_bytes())
    });
    if let Err(e) = wrote {
        (words.warn)(&format!(
            "vike-trader backend: ⚠ the tunnel is up, but it could not be recorded in {} ({e}) — \
             `backend disconnect` will not find it; close it by hand.",
            path.display()
        ));
    }
}

/// The `(host, port)` a previous `connect` recorded, or `None` when there is no readable record.
///
/// A malformed record is `None` rather than an error: it is a convenience file this module wrote,
/// and the honest answer to an unreadable one is "I have no record", not a refusal to proceed.
/// ⚠ `Some` is what was raised, not what is up.
pub fn read_tunnel(path: &Path) -> Option<(String, u16)> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let host = v.get("host")?.as_str()?.to_string();
    let port = u16::try_from(v.get("port")?.as_u64()?).ok()?;
    Some((host, port))
}

/// The ONE local SOCKS5 port the tunnel a previous `connect` recorded listens on, or `None`: no readable record, or
/// one written before decision 0342, whose three `-L` forwards had none. ⚠ `Some` is what was raised, not what is up.
pub fn read_tunnel_local_port(path: &Path) -> Option<u16> {
    read_record_port(path, "local_port")
}

/// The ssh port the server of the tunnel a previous `connect` recorded is reached on ([`ssh_server_port`]), or `None`:
/// no readable record, or one written before the port was recorded.
pub fn read_tunnel_ssh_port(path: &Path) -> Option<u16> {
    read_record_port(path, "ssh_port")
}

/// The port the record at `path` holds under `field`, or `None`.
fn read_record_port(path: &Path, field: &str) -> Option<u16> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    u16::try_from(v.get(field)?.as_u64()?).ok()
}

#[cfg(test)]
#[path = "attach_tests.rs"]
mod attach_tests;
