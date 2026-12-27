//! **Disconnect this box: its cloud tunnel stopped and the ssh tunnel a connect raised closed.** ONE body for
//! `vike-trader backend disconnect` and the desktop's Server group, which runs it in its own process. It touches no
//! dial row: the addresses a connect filed stay, and each caller then removes the `config.hub_proxy` a tunnel's connect
//! filed (`crate::settings_row::unset_setting_journalled`, under its own actor), so the next dial is direct.
//!
//! 1. The cloud tunnel first (`super::cloud_tunnel::cloud_tunnel_stop`): its record removed, it exits within a second,
//!    on every platform.
//! 2. The ssh tunnel `super::attach` recorded (`super::tunnel_record_path`): its ONE `-D` port (decision 0342), or, for
//!    a record from before it or a port named with none recorded, that node port's old `-L` ([`forward_spec`]).
//!
//! # ⚠ It matches the FORWARD SPEC, and it cannot hold a pid
//!
//! `ssh -f` forks, so the process `super::raise_tunnel` spawned has already exited by the time a connect returns;
//! there is no child to keep. The stable identity of the tunnel is its command line, which is what
//! `vike_config::config::TUNNEL_RECORD` stores and what [`forward_pattern`] matches on.
//!
//! # ⚠ On Windows it REFUSES rather than guessing
//!
//! The residual is declared rather than papered over: `pkill` does not exist there, `taskkill` cannot filter on a
//! command line, and reading another process's arguments needs a Win32 call this workspace's `unsafe`-forbidding lint
//! policy rules out. So that arm ([`close_by_hand`]) gives the exact PowerShell an operator can run and refuses on the
//! FAILED rung: an honest "I did not do this" rather than a success that closed nothing.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use super::cloud_tunnel::cloud_tunnel_stop;
use super::{
    AttachError, AttachResult, Words, forward_args, read_tunnel, read_tunnel_local_port,
    tunnel_record_path,
};
use crate::refusals::RefusalClientConnect;

/// **Stop the cloud tunnel and close the ssh tunnel this box recorded under `state_dir`** (the module doc), or the ssh
/// forward of `port` when one is named. Nothing recorded is a success that says so: a person running it twice, or on a
/// box whose tunnel was raised by hand, is not handed a failure for the state they asked for.
///
/// # Errors
/// `pkill` that would not run, or, on Windows, an ssh forward that still answers ([`close_by_hand`]).
pub fn disconnect(
    state_dir: Option<&Path>,
    port: Option<u16>,
    words: &Words<'_>,
) -> AttachResult<()> {
    let cloud = state_dir.and_then(cloud_tunnel_stop);
    if let Some(door) = &cloud {
        (words.say)(&format!("stopped the cloud tunnel to {door}"));
    }
    let record = tunnel_record_path(state_dir);
    let recorded = record.as_deref().and_then(read_tunnel);
    let Some((host, recorded_port)) = recorded.or_else(|| port.map(|p| (String::new(), p))) else {
        if cloud.is_none() {
            (words.say)(
                "no tunnel recorded by `vike-trader connect` on this box, and no cloud tunnel — nothing to close. \
                 (A tunnel raised by hand is not recorded here; close it where you raised it.)",
            );
        }
        return Ok(());
    };
    let local_port = record.as_deref().and_then(read_tunnel_local_port);
    let (spec, local) = forward_spec(local_port, port.unwrap_or(recorded_port));
    let pattern = forward_pattern(&host, &spec);

    if cfg!(windows) {
        return close_by_hand(record.as_deref(), local, &spec, words);
    }
    let status = Command::new("pkill").arg("-f").arg("--").arg(&pattern).status().map_err(|e| {
        let refused = RefusalClientConnect::DisconnectNoPkill { why: e.to_string() };
        AttachError::failed(refused.rendered())
    })?;
    // pkill exits 1 when nothing matched, which is not a failure of this command — the tunnel is
    // gone either way, which is the state the operator asked for.
    if status.success() {
        (words.say)(&format!("closed the ssh forward matching `{pattern}`"));
    } else {
        (words.say)(&format!("no ssh process matched `{pattern}` — the tunnel was already down"));
    }
    if let Some(p) = record.as_deref() {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// The forward a disconnect closes, as ssh's arguments spell it, and the local port it binds: the recorded tunnel's
/// ONE SOCKS5 port (`super::forward_args`), or, with none recorded (a record from before decision 0342, or `port`
/// named with no record), the node `port`'s `-L` the tunnel had before it. PURE.
fn forward_spec(local_port: Option<u16>, port: u16) -> (String, u16) {
    match local_port {
        Some(local) => (forward_args(local).join(" "), local),
        None => (format!("-L {port}:localhost:{port}"), port),
    }
}

/// The Windows arm of [`disconnect`]: the operator closes the forward `spec` names, by the line
/// [`close_by_hand_message`] gives. Not `cfg`'d, so it is tested where tests run.
///
/// ⚠ A record says a tunnel was RAISED, never that it is up: it outlives one closed by that line, a sleeping laptop
/// or a reboot. So its local `port` is asked, and a port that answers nothing means there is nothing left to close
/// and no record worth keeping.
fn close_by_hand(
    record: Option<&Path>,
    port: u16,
    spec: &str,
    words: &Words<'_>,
) -> AttachResult<()> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    if std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok() {
        return Err(AttachError::failed(close_by_hand_message(record, spec)));
    }
    if let Some(path) = record {
        let _ = std::fs::remove_file(path);
    }
    (words.say)(&format!(
        "nothing answers on local port {port}: the tunnel is already down, and no record of it is left."
    ));
    Ok(())
}

/// The refusal of [`close_by_hand`] for the forward `spec` names, its PowerShell line ending in the record's removal,
/// so that the line leaves no record of the tunnel it closed. PURE, so the quoting is unit-tested.
fn close_by_hand_message(record: Option<&Path>, spec: &str) -> String {
    let forget = record.map_or_else(String::new, |path| {
        // A single-quoted PowerShell string is literal but for its own quote, which doubles.
        let path = path.display().to_string().replace('\'', "''");
        format!("; Remove-Item -LiteralPath '{path}' -ErrorAction Ignore")
    });
    format!(
        "closing an ssh forward is not automated on Windows — `pkill` does not exist here, \
         `taskkill` cannot filter on a command line, and reading another process's arguments \
         needs a Win32 call this workspace forbids. Close it by hand:\n  \
         Get-CimInstance Win32_Process -Filter \"Name='ssh.exe'\" | \
         Where-Object CommandLine -like '*{spec}*' | \
         ForEach-Object {{ Stop-Process -Id $_.ProcessId }}{forget}"
    )
}

/// The `pkill -f` pattern that identifies one raised tunnel: its forward `spec` ([`forward_spec`]), and the host when
/// one was recorded. PURE, so the escaping is unit-tested.
///
/// ⚠ Every regex metacharacter is escaped. `pkill -f` takes an ERE, and an ssh destination is not a safe one —
/// `user@host.example.com` alone carries three `.`, each of which would match any character and widen what this kills;
/// so does the `127.0.0.1` of a `-D`.
fn forward_pattern(host: &str, spec: &str) -> String {
    let mut out = escape_ere(spec);
    if !host.is_empty() {
        out.push_str(".*");
        out.push_str(&escape_ere(host));
    }
    out
}

/// Escape every POSIX ERE metacharacter, so a pattern built from an operator-supplied host matches that host and
/// nothing else.
fn escape_ere(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.^$*+?()[]{}|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use vike_hub_protocol::device::CloudTunnelRecord;

    use super::*;
    use crate::attach::cloud_tunnel::cloud_tunnel_record_path;

    /// **The kill pattern escapes its host**, so a destination full of regex metacharacters matches
    /// itself and not half the process table. `pkill -f` takes an ERE and an ssh destination is
    /// routinely `user@host.example.com` — three unescaped `.` would each match any character.
    #[test]
    fn the_forward_pattern_escapes_every_metacharacter_in_the_host() {
        let p = forward_pattern("user@a.b.example.com", "-D 127.0.0.1:17877");
        assert!(p.starts_with("-D 127\\.0\\.0\\.1:17877.*"), "the address's dots too: {p}");
        assert!(p.contains("a\\.b\\.example\\.com"), "the dots must be escaped: {p}");
        assert!(!p.contains("a.b.example"), "an unescaped host survived: {p}");
        // With no recorded host the pattern is the forward spec alone — still specific enough to
        // name one port pair, and deliberately not widened with a trailing `.*`.
        let bare = forward_pattern("", "-L 9200:localhost:9200");
        assert_eq!(bare, "-L 9200:localhost:9200");
    }

    /// **Disconnect finds the tunnel by its NEW argument**: a record with its one port is that `-D`; a record from
    /// before decision 0342 (no port), or a port named with none recorded, is that node port's old `-L`. Each comes
    /// with the local port that answers while it is up.
    #[test]
    fn the_forward_closed_is_the_recorded_socks_port_or_an_old_records_node_forward() {
        assert_eq!(forward_spec(Some(17877), 17879), ("-D 127.0.0.1:17877".to_string(), 17877));
        assert_eq!(forward_spec(None, 17879), ("-L 17879:localhost:17879".to_string(), 17879));
    }

    #[test]
    fn ere_escaping_covers_the_metacharacter_set() {
        assert_eq!(
            escape_ere("a.b*c+d?e(f)g[h]i{j}k|l^m$n\\o"),
            "a\\.b\\*c\\+d\\?e\\(f\\)g\\[h\\]i\\{j\\}k\\|l\\^m\\$n\\\\o"
        );
        assert_eq!(escape_ere("plain-host9"), "plain-host9");
    }

    /// The kill pattern matches the command line `crate::attach` raises, on either shape of it: its forward spec,
    /// then the host.
    #[test]
    fn the_kill_pattern_matches_the_tunnel_attach_raises() {
        let (spec, _) = forward_spec(Some(17877), 17879);
        for fork in [true, false] {
            let line = crate::attach::ssh_args("app@box", 17877, fork).join(" ");
            let at = line.find(&spec).unwrap_or_else(|| panic!("{line} / {spec}"));
            assert!(line[at + spec.len()..].ends_with(" app@box"), "{line}");
        }
    }

    /// **A record of a tunnel that is gone is cleared, and a live one is left to the operator's line.**
    /// The arm only Windows reaches: it used to refuse for ever, keeping a record of a closed tunnel.
    #[test]
    fn closing_by_hand_clears_a_dead_tunnels_record_and_refuses_a_live_one() {
        let dir = tempfile::TempDir::new().expect("a scratch directory");
        let path = dir.path().join("tunnel.json");
        std::fs::write(&path, "{}\n").unwrap();
        let words = Words { say: &|_| {}, warn: &|_| {}, inherit: false };

        let live = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = live.local_addr().expect("local_addr").port();
        let spec = "-D 127.0.0.1:17877";
        close_by_hand(Some(&path), port, spec, &words).expect_err("a forward that answers is up");
        assert!(path.exists(), "the operator has not closed it yet");

        // Port 1 is the dead tunnel, not `live` dropped: a released port can be handed to another
        // test's listener before the dial, and nothing listens on port 1.
        let dead = 1;
        close_by_hand(Some(&path), dead, spec, &words)
            .expect("nothing answers, so nothing is left to close");
        assert!(!path.exists(), "the record of a dead tunnel must go");
        close_by_hand(Some(&path), dead, spec, &words)
            .expect("with no record it is the same answer");
        close_by_hand(None, dead, spec, &words).expect("and with no project");
    }

    /// The printed line removes the record it was printed for, quoted, so it leaves no stale file.
    #[test]
    fn the_printed_line_removes_the_record_and_quotes_its_path() {
        let path = Path::new("C:/o'brien/state/node/tunnel.json");
        let line = close_by_hand_message(Some(path), "-D 127.0.0.1:17877");
        assert!(line.contains("-like '*-D 127.0.0.1:17877*'"), "{line}");
        assert!(
            line.ends_with(
                "; Remove-Item -LiteralPath 'C:/o''brien/state/node/tunnel.json' -ErrorAction Ignore"
            ),
            "{line}"
        );
        let bare = close_by_hand_message(None, "-L 17879:localhost:17879");
        assert!(bare.contains("-like '*-L 17879:localhost:17879*'"), "an old tunnel: {bare}");
        assert!(bare.ends_with("Stop-Process -Id $_.ProcessId }"), "no project, no record: {bare}");
    }

    /// **A box with only a cloud tunnel is disconnected by stopping it**: its record goes, the door is named, and the
    /// ssh half has nothing to close and says nothing; with nothing recorded at all the answer is a success that says
    /// so.
    #[test]
    fn a_cloud_tunnel_alone_is_stopped_and_nothing_else_is_closed() {
        let state = tempfile::tempdir().expect("a state root");
        let said = RefCell::new(Vec::<String>::new());
        let say = |line: &str| said.borrow_mut().push(line.to_string());
        let words = Words { say: &say, warn: &say, inherit: false };

        disconnect(Some(state.path()), None, &words).expect("nothing recorded is a success");
        assert!(said.borrow()[0].contains("nothing to close"), "{:?}", said.borrow());

        said.borrow_mut().clear();
        let record = cloud_tunnel_record_path(state.path());
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        // Port 1: refused at once, so the stop's wait for it to go quiet ends at once.
        let body =
            CloudTunnelRecord { door: "https://door.example.org".into(), raised_ms: 1, port: 1 };
        std::fs::write(&record, serde_json::to_string(&body).unwrap()).unwrap();
        disconnect(Some(state.path()), None, &words).expect("the cloud tunnel is stopped");
        assert!(!record.exists(), "its record is its life");
        assert_eq!(*said.borrow(), ["stopped the cloud tunnel to https://door.example.org"]);
    }
}
