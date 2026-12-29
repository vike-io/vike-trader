//! **The cloud tunnel a cloud connect starts** (the research-cloud plan's row 11.3): the connecting program itself
//! (`std::env::current_exe`, `vike-trader` or `vike-desktop`) launched again in its hidden mode [`CLOUD_TUNNEL_MODE`],
//! which is `vike_cloud_tunnel::run`, listening on ONE local SOCKS5 port (`super::tunnel_port`, decision 0342) and
//! carrying each CONNECT to the door's tunnel of the hub its port names. No release ships a separate tunnel program
//! (decision 0320's amendment of 2026-12-27). A cloud connect (`super::cloud`) starts it the way `vike-trader connect`
//! starts ssh for a server of one's own, and the programs of this computer then reach each hub through that port
//! (`super::tunnel_hub`, [`dial_rows`]).
//!
//! # One mode word, read by both programs
//!
//! [`CLOUD_TUNNEL_MODE`] is the FIRST argument; both programs' `main` ask [`cloud_tunnel_mode_args`] before anything
//! else and hand the words after it to `vike_cloud_tunnel::run`. Neither program's help lists it: nobody types it.
//!
//! # Its life is its record
//!
//! The cloud tunnel runs detached, with no pid kept (a Windows launcher starts it, as it starts ssh:
//! `super::launch_detached`). What says it should run is its record, `<state>/node/cloud_tunnel.json`
//! (`vike_config::config::CLOUD_TUNNEL_RECORD`, `vike_hub_protocol::device::CloudTunnelRecord`, the door and the port):
//! it is written BEFORE the cloud tunnel starts, the cloud tunnel exits within a second of it going or naming another
//! door or port, so [`cloud_tunnel_stop`] is the record's removal, on every platform. A second connect to the same door
//! whose port still answers is left as it is. A reboot keeps the record and ends the process, so the desktop at its
//! start and a program that dials its hubs raise it again from the record ([`cloud_tunnel_raise_recorded`]), on the
//! recorded port while it is free, registering nothing.
//!
//! # Nothing secret on its command line
//!
//! Its arguments are a door's address, ports, a file and, to register ([`register_args`]), this box's
//! device key's PUBLIC half and a signature the connecting process made with the private one (decision 0036): the
//! private half never leaves that process.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vike_config::config::{CLOUD_TUNNEL_RECORD, DEFAULT_BACKTEST_PORT, DEFAULT_DATAHUB_PORT};
use vike_hub_protocol::device::CloudTunnelRecord;

use super::cloud::own_path;
use super::{
    AttachError, AttachResult, BACKTEST_DIAL_KEY, DATAHUB_DIAL_KEY, HUB_PROXY_KEY, Launch, Words,
    launch_detached, port_answers, tunnel_hub, tunnel_hub_greets, tunnel_port, tunnel_proxy,
    wait_for_forwards,
};
use crate::refusals::RefusalClientConnect;

/// **The first argument that makes `vike-trader` or `vike-desktop` the cloud tunnel** (`vike_cloud_tunnel::run`): the
/// words after it are [`tunnel_args`]' or [`register_args`]'. Hidden from both programs' help.
pub const CLOUD_TUNNEL_MODE: &str = "--cloud-tunnel";
/// How long a starting cloud tunnel may take to answer on its port, and then again to carry a hub's greeting.
pub const CLOUD_TUNNEL_WAIT: Duration = Duration::from_secs(15);
/// How long a stopped cloud tunnel may take to free its port (it looks at its record every second).
const STOP_WAIT: Duration = Duration::from_secs(5);
/// The record of `vike-relay`, this program's name in v0.1.104 to v0.1.108, in the same shape: a relay still running
/// after the upgrade exits once it is gone, so [`cloud_tunnel_stop`] removes it too.
// shortcut: only an upgraded PC can hold one, delete this once no PC runs v0.1.108 or older.
const RELAY_RECORD: &str = "node/relay.json";

/// The words after [`CLOUD_TUNNEL_MODE`] when it is the FIRST argument of `argv` (`argv[0]` the program), else `None`:
/// what `vike-trader`'s and `vike-desktop`'s `main` hand `vike_cloud_tunnel::run`. The first word only, as the desktop's
/// `--mcp` is read (`crates/vike-app-core/src/backend/mcp_mode.rs`'s `mcp_flags`). PURE.
pub fn cloud_tunnel_mode_args(
    argv: impl IntoIterator<Item = OsString>,
) -> Option<impl Iterator<Item = OsString>> {
    let mut args = argv.into_iter().skip(1).peekable();
    args.next_if(|first| first == CLOUD_TUNNEL_MODE).map(|_| args)
}

/// **The settings rows a cloud connect files**: where this box dials its backtest and data hubs, each as the door's
/// server names it (`super::tunnel_hub`), and `config.hub_proxy`, the cloud tunnel at `port` every hub dial of this
/// box then goes through. A disconnect takes the proxy row back (`super::disconnect`'s doc).
pub fn dial_rows(port: u16) -> Vec<(&'static str, String)> {
    let hub = |hub_port| tunnel_hub(port, hub_port).target;
    vec![
        (BACKTEST_DIAL_KEY, hub(DEFAULT_BACKTEST_PORT)),
        (DATAHUB_DIAL_KEY, hub(DEFAULT_DATAHUB_PORT)),
        (HUB_PROXY_KEY, tunnel_proxy(port).to_string()),
    ]
}

/// `<state_dir>/node/cloud_tunnel.json`.
pub fn cloud_tunnel_record_path(state_dir: &Path) -> PathBuf {
    state_dir.join(CLOUD_TUNNEL_RECORD)
}

/// The cloud tunnel `record` names, when it is a record.
pub fn cloud_tunnel_read(record: &Path) -> Option<CloudTunnelRecord> {
    serde_json::from_str(&std::fs::read_to_string(record).ok()?).ok()
}

/// The cloud tunnel's `tunnel` words for `door` on `port`, watching `record`: what follows [`CLOUD_TUNNEL_MODE`]. The
/// hubs' ports are the ones [`dial_rows`] names, by which the tunnel carries each CONNECT. PURE.
pub fn tunnel_args(door: &str, port: u16, record: &Path) -> Vec<String> {
    [
        "tunnel",
        door,
        "--port",
        &port.to_string(),
        "--datahub-port",
        &DEFAULT_DATAHUB_PORT.to_string(),
        "--backtesthub-port",
        &DEFAULT_BACKTEST_PORT.to_string(),
        "--record",
        &record.display().to_string(),
    ]
    .map(str::to_string)
    .to_vec()
}

/// The cloud tunnel's `register` words (what follows [`CLOUD_TUNNEL_MODE`]): `door`, this box's `device` name, its key's
/// PUBLIC half and the proof (`vike_hub_protocol::access::registration_proof`) signed at `issued_at`, both as lower-case
/// hex. PURE.
pub fn register_args(
    door: &str,
    device: &str,
    public_key: &[u8],
    issued_at: i64,
    proof: &[u8],
) -> Vec<String> {
    [
        "register",
        door,
        "--device",
        device,
        "--public-key",
        &vike_utility::hex::hex_lower(public_key),
        "--issued-at",
        &issued_at.to_string(),
        "--proof",
        &vike_utility::hex::hex_lower(proof),
    ]
    .map(str::to_string)
    .to_vec()
}

/// **Stop the cloud tunnel this box recorded**: its record removed (and `RELAY_RECORD`, an old relay's), then, when
/// one was there, a wait of at most a few seconds for its recorded port to go quiet. The door it carried to; `None`
/// when no cloud tunnel was recorded.
pub fn cloud_tunnel_stop(state_dir: &Path) -> Option<String> {
    let (mut door, mut ports) = (None, Vec::new());
    for record in [cloud_tunnel_record_path(state_dir), state_dir.join(RELAY_RECORD)] {
        let recorded = cloud_tunnel_read(&record);
        if std::fs::remove_file(&record).is_ok() {
            // An old relay's record names no port (0): its own were the hubs', which no new start binds.
            ports.extend(recorded.as_ref().map(|r| r.port).filter(|port| *port != 0));
        }
        door = door.or(recorded.map(|r| r.door));
    }
    let until = Instant::now() + STOP_WAIT;
    while ports.iter().any(|port| port_answers(*port)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    door
}

/// **Start `exe` (this program's own path) in [`CLOUD_TUNNEL_MODE`], carrying this box's hub connections to `door`**
/// through one local port (`super::tunnel_port`, the recorded one while it is free), recorded under `state_dir` at
/// `now_ms`: a cloud tunnel this box recorded is stopped first, unless it is for this door and its port answers, when
/// it is left up. Returns the port once a hub greets through it.
///
/// # Errors
/// A record that cannot be written, or a cloud tunnel that did not come up (nothing is left running, nor recorded).
pub fn cloud_tunnel_raise(
    exe: &Path,
    door: &str,
    state_dir: &Path,
    now_ms: i64,
    words: &Words<'_>,
) -> AttachResult<u16> {
    let record = cloud_tunnel_record_path(state_dir);
    let recorded = cloud_tunnel_read(&record);
    if let Some(up) = recorded.as_ref().filter(|r| r.door == door && port_answers(r.port)) {
        (words.say)(&format!(
            "cloud tunnel already up: 127.0.0.1:{} carries this computer's hub connections to {door}",
            up.port
        ));
        return Ok(up.port);
    }
    cloud_tunnel_stop(state_dir);
    let port = tunnel_port(recorded.map_or(0, |r| r.port));
    let body = CloudTunnelRecord { door: door.to_string(), raised_ms: now_ms, port };
    let written = record.parent().map(std::fs::create_dir_all).transpose().and_then(|_| {
        let text = serde_json::to_string(&body).map_err(std::io::Error::other)?;
        vike_utility::atomic_file::write_atomic(&record, format!("{text}\n").as_bytes())
    });
    if let Err(e) = written {
        let path = record.display().to_string();
        let refused = RefusalClientConnect::CloudTunnelRecord { path, why: e.to_string() };
        return Err(AttachError::failed(refused.rendered()));
    }
    if let Err(why) = start(exe, &tunnel_args(door, port, &record), port) {
        // The cloud tunnel, if it runs, exits within a second of its record going.
        let _ = std::fs::remove_file(&record);
        let refused = RefusalClientConnect::CloudTunnelNotUp { door: door.to_string(), why };
        return Err(AttachError::connect(refused.rendered()));
    }
    (words.say)(&format!(
        "cloud tunnel up: 127.0.0.1:{port} (SOCKS5) carries the data and backtest hubs to {door}"
    ));
    Ok(port)
}

/// **The door whose cloud tunnel to raise again**: the one this box `recorded` ([`cloud_tunnel_read`]) when its port
/// does not `answer` ([`port_answers`] in a run; a record older than its port names 0, which never answers). The ssh
/// tunnel's law (`super::tunnel_is_up`, which the desktop raises again at its start): a record says what was raised,
/// never what is up, so after a reboot the record is there and nothing listens. A port that answers is the cloud
/// tunnel's own or another program's, and nothing is raised over either. PURE given `answers`.
pub fn cloud_tunnel_to_raise(
    recorded: Option<CloudTunnelRecord>,
    answers: impl Fn(u16) -> bool,
) -> Option<String> {
    let recorded = recorded?;
    (!answers(recorded.port)).then_some(recorded.door)
}

/// **Raise again the cloud tunnel this box recorded under `state_dir`, when [`cloud_tunnel_to_raise`] says so**: this
/// program in [`CLOUD_TUNNEL_MODE`] to the record's door ([`cloud_tunnel_raise`]), on the recorded port while it is
/// free, else on another, written back to the record. Nothing is registered (the door has known this box's key since
/// its connect) and no row is filed. The desktop runs it at its start, and a program that dials its hubs before it
/// dials them. `None`: nothing to raise; else the port it raised.
pub fn cloud_tunnel_raise_recorded(
    state_dir: &Path,
    now_ms: i64,
    words: &Words<'_>,
) -> Option<AttachResult<u16>> {
    let recorded = cloud_tunnel_read(&cloud_tunnel_record_path(state_dir));
    let was = recorded.as_ref().map_or(0, |r| r.port);
    let door = cloud_tunnel_to_raise(recorded, port_answers)?;
    (words.say)(&format!("the recorded cloud tunnel's port is silent: raising it again to {door}"));
    let raised =
        own_path().and_then(|exe| cloud_tunnel_raise(&exe, &door, state_dir, now_ms, words));
    // shortcut: a raise again files no row, so on another port `config.hub_proxy` still names the old one; it is said,
    // and a connect files it. Re-file the row here if a silent port that cannot be bound turns up in the field.
    if let Ok(port) = &raised
        && was != 0
        && *port != was
    {
        (words.warn)(&format!(
            "the cloud tunnel's port {was} was taken, so it listens on {port} now, which no setting names: \
             `vike-trader connect {door}` files it"
        ));
    }
    Some(raised)
}

/// `exe` started in [`CLOUD_TUNNEL_MODE`] with `args` after it, detached and with no window (the desktop is a GUI
/// program on Windows, `vike-trader` a console one: the launcher hides either), until its `port` answers and then a
/// hub greets through it ([`wait_for_greeting`]).
fn start(exe: &Path, args: &[String], port: u16) -> Result<(), String> {
    let args: Vec<String> =
        std::iter::once(CLOUD_TUNNEL_MODE.to_string()).chain(args.iter().cloned()).collect();
    if cfg!(windows) {
        let launched = launch_detached(&exe.display().to_string(), &args, vec![port], port_answers);
        launched.map_err(|e| match e {
            Launch::NoLauncher(e) => {
                format!("powershell.exe, which starts it on Windows, would not run: {e}")
            }
            Launch::NotUp(why) => why,
        })?;
        return wait_for_greeting(port);
    }
    let mut command = Command::new(exe);
    command.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    own_group(&mut command);
    let spawned = command.spawn();
    // not-a-refusal: the cause `cloud_tunnel_raise` names inside its own typed refusal (`CloudTunnelNotUp`)
    let mut child = spawned.map_err(|e| format!("could not run {}: {e}", exe.display()))?;
    // On success the child is left running: dropping its handle neither waits for it nor stops it.
    wait_for_forwards(&mut child, vec![port], port_answers, CLOUD_TUNNEL_WAIT)?;
    wait_for_greeting(port)
}

/// Wait [`CLOUD_TUNNEL_WAIT`] at most for the data hub to greet through the cloud tunnel at `port`
/// (`super::tunnel_hub_greets`): its port answering says the tunnel runs, never that the door carries.
fn wait_for_greeting(port: u16) -> Result<(), String> {
    let until = Instant::now() + CLOUD_TUNNEL_WAIT;
    loop {
        let why = match tunnel_hub_greets(port, DEFAULT_DATAHUB_PORT) {
            Ok(()) => return Ok(()),
            Err(why) => why,
        };
        if Instant::now() >= until {
            // not-a-refusal: the cause `cloud_tunnel_raise` names inside its own typed refusal (`CloudTunnelNotUp`)
            return Err(format!(
                "no hub greeted through its port 127.0.0.1:{port} within {}s ({why})",
                CLOUD_TUNNEL_WAIT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A process group of its own, so a terminal's Ctrl-C to this program does not reach the cloud tunnel.
#[cfg(unix)]
fn own_group(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    command.process_group(0);
}

/// Windows starts the cloud tunnel through its launcher instead.
#[cfg(not(unix))]
fn own_group(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;

    /// The mode is the FIRST argument alone, and the words after it are handed on as they came; anything else (no
    /// argument, the word later, another first word) opens no tunnel.
    #[test]
    fn the_cloud_tunnel_mode_is_the_first_argument_alone() {
        let argv = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        let words: Vec<OsString> =
            cloud_tunnel_mode_args(argv(&["vike-trader", CLOUD_TUNNEL_MODE, "check", "https://d"]))
                .expect("the mode")
                .collect();
        assert_eq!(words, argv(&["check", "https://d"]));
        for not in [
            &["vike-trader"][..],
            &["vike-trader", "connect", CLOUD_TUNNEL_MODE],
            &["vike-desktop", "--mcp"],
            &[CLOUD_TUNNEL_MODE],
        ] {
            assert!(cloud_tunnel_mode_args(argv(not)).is_none(), "{not:?}");
        }
    }

    /// The tunnel's arguments name the door, its one port, the hubs' ports and the record, and the registration's
    /// carry the public half and the proof as hex, never a private key.
    #[test]
    fn the_cloud_tunnels_arguments_name_the_door_the_ports_and_the_public_half_alone() {
        let record = Path::new("/p/settings/state/node/cloud_tunnel.json");
        let args = tunnel_args("https://door.example.org", 17877, record).join(" ");
        assert_eq!(
            args,
            format!(
                "tunnel https://door.example.org --port 17877 --datahub-port {DEFAULT_DATAHUB_PORT} \
                 --backtesthub-port {DEFAULT_BACKTEST_PORT} --record /p/settings/state/node/cloud_tunnel.json"
            )
        );
        let args = register_args("https://door.example.org", "laptop", &[0xab; 32], 7, &[0xcd; 64]);
        assert_eq!(args[..4], ["register", "https://door.example.org", "--device", "laptop"]);
        assert_eq!(args[5], "ab".repeat(32));
        assert_eq!(args[9], "cd".repeat(64));
    }

    /// After a reboot (a record, its port silent) the record's door is raised again; its port answering, the cloud
    /// tunnel's or another program's, or no record raises nothing, and another port answering changes nothing.
    #[test]
    fn a_recorded_cloud_tunnel_is_raised_again_only_while_its_port_is_silent() {
        let recorded = || {
            Some(CloudTunnelRecord {
                door: "https://door.example.org".into(),
                raised_ms: 1,
                port: 17877,
            })
        };
        let door = Some("https://door.example.org");
        assert_eq!(cloud_tunnel_to_raise(recorded(), |_| false).as_deref(), door);
        assert_eq!(cloud_tunnel_to_raise(recorded(), |p| p == 17877), None, "up, or held");
        assert_eq!(cloud_tunnel_to_raise(recorded(), |p| p != 17877).as_deref(), door);
        assert_eq!(cloud_tunnel_to_raise(None, |_| false), None, "no record");
    }

    /// Stopping with no record stops nothing; stopping with one removes it and names its door.
    #[test]
    fn stopping_the_cloud_tunnel_is_removing_its_record() {
        let state = tempfile::tempdir().expect("a state root");
        assert_eq!(cloud_tunnel_stop(state.path()), None);
        let record = cloud_tunnel_record_path(state.path());
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        // Port 1: refused at once, so the stop's wait for it to go quiet ends at once.
        let body =
            CloudTunnelRecord { door: "https://door.example.org".into(), raised_ms: 1, port: 1 };
        std::fs::write(&record, serde_json::to_string(&body).unwrap()).unwrap();
        assert_eq!(cloud_tunnel_read(&record), Some(body));
        assert_eq!(cloud_tunnel_stop(state.path()).as_deref(), Some("https://door.example.org"));
        assert!(!record.exists());
    }

    /// The rows name each hub as the door's server does and the tunnel's port as every dial's proxy, and the hub dial
    /// carries that port as its proxy.
    #[test]
    fn the_dial_rows_name_each_hub_as_the_server_does_and_the_port_as_the_proxy() {
        assert_eq!(
            dial_rows(17877),
            [
                (BACKTEST_DIAL_KEY, format!("localhost:{DEFAULT_BACKTEST_PORT}")),
                (DATAHUB_DIAL_KEY, format!("localhost:{DEFAULT_DATAHUB_PORT}")),
                (HUB_PROXY_KEY, "127.0.0.1:17877".to_string()),
            ]
        );
        let hub = tunnel_hub(17877, DEFAULT_DATAHUB_PORT);
        assert_eq!(hub.proxy, Some(SocketAddr::from(([127, 0, 0, 1], 17877))));
        assert_eq!(hub.target, format!("localhost:{DEFAULT_DATAHUB_PORT}"));
    }

    /// An old relay's record (v0.1.108 or older) is removed by the same stop, which names its door.
    #[test]
    fn stopping_the_cloud_tunnel_removes_an_old_relays_record_too() {
        let state = tempfile::tempdir().expect("a state root");
        let relay = state.path().join(RELAY_RECORD);
        std::fs::create_dir_all(relay.parent().unwrap()).unwrap();
        std::fs::write(&relay, r#"{"door":"https://door.example.org","raised_ms":1}"#).unwrap();
        assert_eq!(cloud_tunnel_stop(state.path()).as_deref(), Some("https://door.example.org"));
        assert!(!relay.exists());
    }
}
