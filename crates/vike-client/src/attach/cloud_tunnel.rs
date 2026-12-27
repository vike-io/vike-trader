//! **The cloud tunnel a cloud connect starts** (the research-cloud plan's row 11.3): `vike-cloud-tunnel`, which every
//! release ships beside `vike-trader` ([`cloud_tunnel_beside`]), listening on this computer's backtest and data hub ports
//! and carrying each connection to the door's tunnel. `vike-trader connect https://…` starts it the way it starts ssh for
//! a server of one's own, and the programs of this computer then dial their hubs as they always do ([`dial_rows`]).
//!
//! # Its life is its record
//!
//! The cloud tunnel runs detached, with no pid kept (a Windows launcher starts it, as it starts ssh:
//! `super::launch_detached`). What says it should run is its record, `<state>/node/cloud_tunnel.json`
//! (`vike_config::config::CLOUD_TUNNEL_RECORD`, `vike_hub_protocol::device::CloudTunnelRecord`): it is written BEFORE the
//! cloud tunnel starts, the cloud tunnel exits within a second of it going or naming another door, so
//! [`cloud_tunnel_stop`] is the record's removal, on every platform. A second connect to the same door whose ports still
//! answer is left as it is.
//!
//! # Nothing secret on its command line
//!
//! Its arguments are a door's address, two local addresses, a file and, to register ([`register_args`]), this box's
//! device key's PUBLIC half and a signature `vike-trader` made with the private one (decision 0036): the private half
//! never leaves this program's process.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vike_config::config::{CLOUD_TUNNEL_RECORD, DEFAULT_BACKTEST_PORT, DEFAULT_DATAHUB_PORT};
use vike_hub_protocol::device::CloudTunnelRecord;

use super::{
    AttachError, AttachResult, DATAHUB_DIAL_KEY, Launch, Words, launch_detached, port_answers,
    wait_for_forwards,
};
use crate::refusals::RefusalClientConnect;

/// The cloud tunnel's file name, beside this program's.
pub const CLOUD_TUNNEL_PROGRAM: &str =
    if cfg!(windows) { "vike-cloud-tunnel.exe" } else { "vike-cloud-tunnel" };
/// How long a starting cloud tunnel may take to answer on both ports.
pub const CLOUD_TUNNEL_WAIT: Duration = Duration::from_secs(15);
/// How long a stopped cloud tunnel may take to free its ports (it looks at its record every second).
const STOP_WAIT: Duration = Duration::from_secs(5);
/// This box's dial key of its backtest hub (`Config::backtest_addr`), which a cloud connect files beside the
/// datahub's.
pub const BACKTEST_DIAL_KEY: &str = "config.backtest_addr";

/// **`vike-cloud-tunnel` beside `exe`** (this program's own path): every release and install puts the two in one folder.
///
/// # Errors
/// [`RefusalClientConnect::CloudTunnelMissing`]'s line, naming where it was looked for.
pub fn cloud_tunnel_beside(exe: &Path) -> Result<PathBuf, String> {
    let tunnel = exe.with_file_name(CLOUD_TUNNEL_PROGRAM);
    if tunnel.is_file() {
        return Ok(tunnel);
    }
    Err(RefusalClientConnect::CloudTunnelMissing { path: tunnel.display().to_string() }.rendered())
}

/// The local ports the cloud tunnel listens on: the backtest hub's, then the data hub's.
pub fn cloud_tunnel_ports() -> [u16; 2] {
    [DEFAULT_BACKTEST_PORT, DEFAULT_DATAHUB_PORT]
}

/// `127.0.0.1:port`.
fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// The settings rows a cloud connect files: where this box dials its backtest and data hubs, the cloud tunnel's ports.
pub fn dial_rows() -> [(&'static str, String); 2] {
    [
        (BACKTEST_DIAL_KEY, local(DEFAULT_BACKTEST_PORT)),
        (DATAHUB_DIAL_KEY, local(DEFAULT_DATAHUB_PORT)),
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

/// `vike-cloud-tunnel tunnel`'s arguments for `door`, watching `record`. PURE.
pub fn tunnel_args(door: &str, record: &Path) -> Vec<String> {
    let [backtest, data] = cloud_tunnel_ports().map(local);
    vec![
        "tunnel".to_string(),
        door.to_string(),
        "--backtesthub".to_string(),
        backtest,
        "--datahub".to_string(),
        data,
        "--record".to_string(),
        record.display().to_string(),
    ]
}

/// `vike-cloud-tunnel register`'s arguments: `door`, this box's `device` name, its key's PUBLIC half and the proof
/// (`vike_hub_protocol::access::registration_proof`) signed at `issued_at`, both as lower-case hex. PURE.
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

/// **Stop the cloud tunnel this box recorded**: its record removed, then a wait of at most a few seconds for its ports
/// to go quiet. The door it carried to; `None` when no cloud tunnel was recorded.
pub fn cloud_tunnel_stop(state_dir: &Path) -> Option<String> {
    let record = cloud_tunnel_record_path(state_dir);
    let recorded = cloud_tunnel_read(&record);
    let _ = std::fs::remove_file(&record);
    let door = recorded?.door;
    let until = Instant::now() + STOP_WAIT;
    while cloud_tunnel_ports().into_iter().any(port_answers) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    Some(door)
}

/// **Start `tunnel` carrying this box's hub ports to `door`**, recorded under `state_dir` at `now_ms`: a cloud tunnel
/// this box recorded for another door is stopped first, and one for this door whose ports answer is left up. Returns
/// once both ports answer.
///
/// # Errors
/// A port another program holds, a record that cannot be written, or a cloud tunnel that did not come up (nothing is
/// left running, nor recorded).
pub fn cloud_tunnel_raise(
    tunnel: &Path,
    door: &str,
    state_dir: &Path,
    now_ms: i64,
    words: &Words<'_>,
) -> AttachResult<()> {
    let record = cloud_tunnel_record_path(state_dir);
    let ports = cloud_tunnel_ports();
    if cloud_tunnel_read(&record).is_some_and(|r| r.door == door)
        && ports.into_iter().all(port_answers)
    {
        (words.say)(&format!(
            "cloud tunnel already up: this computer's hub ports carried to {door}"
        ));
        return Ok(());
    }
    cloud_tunnel_stop(state_dir);
    if let Some(taken) = ports.into_iter().find(|p| port_answers(*p)) {
        return Err(AttachError::connect(
            RefusalClientConnect::CloudTunnelPortTaken { port: taken }.rendered(),
        ));
    }
    let body = CloudTunnelRecord { door: door.to_string(), raised_ms: now_ms };
    let written = record.parent().map(std::fs::create_dir_all).transpose().and_then(|_| {
        let text = serde_json::to_string(&body).map_err(std::io::Error::other)?;
        vike_utility::atomic_file::write_atomic(&record, format!("{text}\n").as_bytes())
    });
    if let Err(e) = written {
        let path = record.display().to_string();
        let refused = RefusalClientConnect::CloudTunnelRecord { path, why: e.to_string() };
        return Err(AttachError::failed(refused.rendered()));
    }
    if let Err(why) = start(tunnel, &tunnel_args(door, &record)) {
        let _ = std::fs::remove_file(&record);
        let refused = RefusalClientConnect::CloudTunnelNotUp { door: door.to_string(), why };
        return Err(AttachError::connect(refused.rendered()));
    }
    let [backtest, data] = ports;
    (words.say)(&format!(
        "cloud tunnel up: 127.0.0.1:{backtest} (backtest hub) and 127.0.0.1:{data} (data hub) carried to {door}"
    ));
    Ok(())
}

/// `tunnel` started with `args`, detached, until both its ports answer.
fn start(tunnel: &Path, args: &[String]) -> Result<(), String> {
    let ports = cloud_tunnel_ports().to_vec();
    if cfg!(windows) {
        return launch_detached(&tunnel.display().to_string(), args, ports).map_err(|e| match e {
            Launch::NoLauncher(e) => {
                format!("powershell.exe, which starts it on Windows, would not run: {e}")
            }
            Launch::NotUp(why) => why,
        });
    }
    let mut command = Command::new(tunnel);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    own_group(&mut command);
    let spawned = command.spawn();
    // not-a-refusal: the cause `cloud_tunnel_raise` names inside its own typed refusal (`CloudTunnelNotUp`)
    let mut child = spawned.map_err(|e| format!("could not run {}: {e}", tunnel.display()))?;
    // On success the child is left running: dropping its handle neither waits for it nor stops it.
    wait_for_forwards(&mut child, ports, port_answers, CLOUD_TUNNEL_WAIT)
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
    use super::*;

    /// The cloud tunnel is looked for beside the program, by its platform's file name, and its absence names the cure.
    #[test]
    fn the_cloud_tunnel_is_found_beside_the_program_or_its_absence_named() {
        let dir = tempfile::tempdir().expect("a folder");
        let exe = dir.path().join("vike-trader");
        let missing = cloud_tunnel_beside(&exe).expect_err("no cloud tunnel yet");
        assert!(missing.starts_with("error [connect.cloud.tunnel_missing]: "), "{missing}");
        assert!(missing.contains(CLOUD_TUNNEL_PROGRAM), "{missing}");
        std::fs::write(dir.path().join(CLOUD_TUNNEL_PROGRAM), b"").unwrap();
        assert_eq!(cloud_tunnel_beside(&exe), Ok(dir.path().join(CLOUD_TUNNEL_PROGRAM)));
    }

    /// The tunnel's arguments name the door, the two hub ports and the record, and the registration's carry the
    /// public half and the proof as hex, never a private key.
    #[test]
    fn the_cloud_tunnels_arguments_name_the_door_the_ports_and_the_public_half_alone() {
        let record = Path::new("/p/settings/state/node/cloud_tunnel.json");
        let args = tunnel_args("https://door.example.org", record).join(" ");
        assert_eq!(
            args,
            format!(
                "tunnel https://door.example.org --backtesthub 127.0.0.1:{DEFAULT_BACKTEST_PORT} --datahub \
                 127.0.0.1:{DEFAULT_DATAHUB_PORT} --record /p/settings/state/node/cloud_tunnel.json"
            )
        );
        let args = register_args("https://door.example.org", "laptop", &[0xab; 32], 7, &[0xcd; 64]);
        assert_eq!(args[..4], ["register", "https://door.example.org", "--device", "laptop"]);
        assert_eq!(args[5], "ab".repeat(32));
        assert_eq!(args[9], "cd".repeat(64));
    }

    /// Stopping with no record stops nothing; stopping with one removes it and names its door.
    #[test]
    fn stopping_the_cloud_tunnel_is_removing_its_record() {
        let state = tempfile::tempdir().expect("a state root");
        assert_eq!(cloud_tunnel_stop(state.path()), None);
        let record = cloud_tunnel_record_path(state.path());
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        let body = CloudTunnelRecord { door: "https://door.example.org".into(), raised_ms: 1 };
        std::fs::write(&record, serde_json::to_string(&body).unwrap()).unwrap();
        assert_eq!(cloud_tunnel_read(&record), Some(body));
        assert_eq!(cloud_tunnel_stop(state.path()).as_deref(), Some("https://door.example.org"));
        assert!(!record.exists());
    }
}
