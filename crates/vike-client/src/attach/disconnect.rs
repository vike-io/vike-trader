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
//! # On Windows it asks Windows what holds the tunnel's port
//!
//! `pkill` does not exist there, and ssh is no child of this process (`super::launch_detached` starts it through
//! PowerShell's `Start-Process`). So a hidden PowerShell ([`port_holder_script`]) asks Windows which process listens
//! on the record's local port, its name, its command line and whether its owner is this user (its SID): no Win32 call
//! here, so no `unsafe`. Only an `ssh.exe` of this user whose command line carries the forward spec and ends at the
//! recorded host ([`is_the_tunnel`]) is stopped, by that pid (`taskkill /F /PID`), never by a name. Anything else on
//! the port is left running: the tunnel's ssh would hold it, so the tunnel is gone. The pid is read when the
//! disconnect runs, not recorded at the raise, so a tunnel raised by an older build, or a port named with no record,
//! closes the same way. Only a probe or a stop that fails refuses, with the PowerShell an operator can run instead
//! ([`close_by_hand_message`]) and the record kept ([`close_on_windows`]).

use std::path::Path;
use std::process::{Command, Stdio};

use super::cloud_tunnel::cloud_tunnel_stop;
use super::{
    AttachError, AttachResult, Words, forward_args, hide_window, read_tunnel,
    read_tunnel_local_port, tunnel_record_path,
};
use crate::refusals::RefusalClientConnect;

/// **Stop the cloud tunnel and close the ssh tunnel this box recorded under `state_dir`** (the module doc), or the ssh
/// forward of `port` when one is named. Nothing recorded is a success that says so: a person running it twice, or on a
/// box whose tunnel was raised by hand, is not handed a failure for the state they asked for.
///
/// # Errors
/// `pkill` that would not run, or, on Windows, a port Windows would not say the holder of, or a stop that failed
/// ([`close_on_windows`]).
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
        return close_on_windows(
            record.as_deref(),
            local,
            &host,
            &spec,
            words,
            probe_port_holder,
            stop_pid,
        );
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

/// What listens on a tunnel's local port on Windows, as [`port_holder_script`] reads it from `Win32_Process`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PortHolder {
    /// Its `ProcessId`.
    pid: u32,
    /// Whether its owner's SID is this user's.
    mine: bool,
    /// Its `Name` (`ssh.exe`).
    name: String,
    /// Its `CommandLine`, as Windows keeps it.
    command_line: String,
}

/// What [`port_holder_script`] answers for a port.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PortHeld {
    /// Nothing listens on it.
    Free,
    /// This process listens on it.
    By(PortHolder),
}

/// The Windows arm of [`disconnect`] (the module doc): what holds the tunnel's local `port` is asked (`probe`,
/// [`probe_port_holder`] in a run), and only the ssh of the tunnel `spec` names to `host` is stopped (`stop`,
/// [`stop_pid`]). Not `cfg`'d, and the two calls are parameters, so every branch is tested where tests run.
///
/// ⚠ A record says a tunnel was RAISED, never that it is up: it outlives a sleeping laptop or a reboot. So a port
/// that nothing holds, or that a process other than this tunnel's ssh holds, means the tunnel is gone: the record is
/// removed and the words say so. Only a probe or a stop that fails keeps the record and refuses.
fn close_on_windows(
    record: Option<&Path>,
    port: u16,
    host: &str,
    spec: &str,
    words: &Words<'_>,
    probe: impl Fn(u16) -> Option<PortHeld>,
    stop: impl Fn(u32) -> Result<(), String>,
) -> AttachResult<()> {
    let refused = |why: &str| AttachError::failed(close_by_hand_message(record, spec, why));
    let said = match probe(port) {
        None => return Err(refused(&format!("Windows did not say what holds local port {port}"))),
        Some(PortHeld::Free) => {
            format!("nothing listens on local port {port}: the tunnel is already down")
        }
        Some(PortHeld::By(holder)) if is_the_tunnel(&holder, spec, host) => {
            stop(holder.pid)
                .map_err(|e| refused(&format!("taskkill of pid {}: {e}", holder.pid)))?;
            format!("closed the ssh tunnel on local port {port} (pid {})", holder.pid)
        }
        Some(PortHeld::By(holder)) => format!(
            "local port {port} is held by pid {} ({}), which is not this tunnel's ssh, so it was left \
             running: the tunnel is already down",
            holder.pid, holder.name
        ),
    };
    if let Some(path) = record {
        let _ = std::fs::remove_file(path);
    }
    (words.say)(&format!("{said}, and no record of it is left."));
    Ok(())
}

/// **Whether `holder` is the ssh of the tunnel `spec` names to `host`**: an `ssh.exe` whose owner is this user, whose
/// command line carries `spec` as words of its own (so `-D 127.0.0.1:1787` is not `-D 127.0.0.1:17877`) and, when a
/// host was recorded, ends at that host, as `super::ssh_args` puts it last. PURE.
fn is_the_tunnel(holder: &PortHolder, spec: &str, host: &str) -> bool {
    let line: Vec<&str> = holder.command_line.split_whitespace().collect();
    let spec: Vec<&str> = spec.split_whitespace().collect();
    holder.mine
        && holder.name.eq_ignore_ascii_case("ssh.exe")
        && !spec.is_empty()
        && line.windows(spec.len()).any(|words| words == spec.as_slice())
        && (host.is_empty() || line.last() == Some(&host))
}

/// The PowerShell that says what listens on `127.0.0.1:<port>`: nothing on stdout when nothing does, else its pid,
/// whether its owner's SID is this user's (`True`/`False`), its name and its command line, one per line
/// ([`read_port_holder`]). It reads, and stops nothing. No double quote, so it is the same text however the argument
/// is quoted on its way to `powershell.exe`. PURE.
fn port_holder_script(port: u16) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $l = @(Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort {port} -State Listen \
         -ErrorAction SilentlyContinue)[0]; \
         if ($null -eq $l) {{ exit 0 }}; \
         $p = Get-CimInstance Win32_Process -Filter ('ProcessId=' + $l.OwningProcess); \
         if ($null -eq $p) {{ exit 0 }}; \
         $sid = (Invoke-CimMethod -InputObject $p -MethodName GetOwnerSid).Sid; \
         $mine = $sid -eq [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; \
         [Console]::Out.Write(($p.ProcessId, $mine, $p.Name, $p.CommandLine) -join [char]10)"
    )
}

/// [`port_holder_script`]'s answer: [`PortHeld::Free`] for none, the holder for its four lines, `None` for an answer
/// it cannot read. PURE.
fn read_port_holder(out: &str) -> Option<PortHeld> {
    let out = out.trim_start_matches('\u{feff}');
    if out.trim().is_empty() {
        return Some(PortHeld::Free);
    }
    let mut lines = out.splitn(4, '\n').map(str::trim);
    let pid = lines.next()?.parse().ok()?;
    let mine = match lines.next()? {
        "True" => true,
        "False" => false,
        _ => return None,
    };
    let name = lines.next()?.to_string();
    let command_line = lines.next().unwrap_or_default().to_string();
    Some(PortHeld::By(PortHolder { pid, mine, name, command_line }))
}

/// Ask Windows what holds `port` ([`port_holder_script`], in a hidden `powershell.exe`). `None`: it would not run, it
/// failed, or its answer could not be read.
fn probe_port_holder(port: u16) -> Option<PortHeld> {
    let mut ps = Command::new("powershell.exe");
    ps.args(["-NoProfile", "-NonInteractive", "-Command", &port_holder_script(port)])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    hide_window(&mut ps);
    let out = ps.output().ok().filter(|out| out.status.success())?;
    read_port_holder(&String::from_utf8_lossy(&out.stdout))
}

/// `taskkill`'s arguments that stop the one process `pid`, forcibly (a console process with no window takes no
/// polite close). A pid, never an image name. PURE.
fn stop_args(pid: u32) -> [String; 3] {
    ["/F".to_string(), "/PID".to_string(), pid.to_string()]
}

/// Stop the process `pid` ([`stop_args`]). The error is `taskkill`'s own words.
fn stop_pid(pid: u32) -> Result<(), String> {
    let mut kill = Command::new("taskkill");
    kill.args(stop_args(pid)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    hide_window(&mut kill);
    let out = kill.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
}

/// The refusal of [`close_on_windows`] for the forward `spec` names, `why` it could not close it, and the PowerShell
/// line an operator can run instead, ending in the record's removal so that the line leaves no record of the tunnel
/// it closed. PURE, so the quoting is unit-tested.
fn close_by_hand_message(record: Option<&Path>, spec: &str, why: &str) -> String {
    let forget = record.map_or_else(String::new, |path| {
        // A single-quoted PowerShell string is literal but for its own quote, which doubles.
        let path = path.display().to_string().replace('\'', "''");
        format!("; Remove-Item -LiteralPath '{path}' -ErrorAction Ignore")
    });
    format!(
        "could not close the ssh tunnel ({why}). Close it by hand:\n  \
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
    use std::cell::{Cell, RefCell};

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

    /// The tunnel's ssh as Windows keeps it: the program, then `super::ssh_args`' Windows shape as the launcher joins it.
    fn ssh_holder(pid: u32, host: &str, local_port: u16) -> PortHolder {
        let args = crate::attach::ssh_args(host, local_port, false);
        let line = crate::attach::windows_command_line(&args);
        PortHolder {
            pid,
            mine: true,
            name: "ssh.exe".to_string(),
            command_line: format!("\"C:\\WINDOWS\\System32\\OpenSSH\\ssh.exe\" {line}"),
        }
    }

    /// **Only this tunnel's ssh is the tunnel**: an `ssh.exe` of this user whose line carries the forward spec as its
    /// own words and ends at the recorded host. Another port (a prefix of it too), another host, another user's
    /// process, or another program carrying the same words (the launcher's PowerShell holds them in its script) is not.
    #[test]
    fn a_holder_with_another_port_host_owner_or_program_is_not_the_tunnel() {
        let (spec, _) = forward_spec(Some(17877), 17879);
        let ours = ssh_holder(4242, "app@box", 17877);
        assert!(is_the_tunnel(&ours, &spec, "app@box"), "{ours:?}");
        assert!(is_the_tunnel(&ours, &spec, ""), "a port named with no record has no host");

        let other_port = ssh_holder(4242, "app@box", 17878);
        assert!(!is_the_tunnel(&other_port, &spec, "app@box"), "another tunnel's ssh");
        assert!(!is_the_tunnel(&ours, "-D 127.0.0.1:1787", "app@box"), "a prefix of its port");
        assert!(!is_the_tunnel(&ours, &spec, "app@other"), "another host's");
        assert!(!is_the_tunnel(&ours, &spec, "box"), "a host is a whole word");
        let theirs = PortHolder { mine: false, ..ours.clone() };
        assert!(!is_the_tunnel(&theirs, &spec, "app@box"), "another user's ssh");
        let launcher = PortHolder {
            name: "powershell.exe".to_string(),
            command_line: format!("powershell.exe -Command \"{}\"", ours.command_line),
            ..ours.clone()
        };
        assert!(!is_the_tunnel(&launcher, &spec, "app@box"), "not an ssh");

        // A record from before decision 0342: three `-L` forwards, the node's first, then the host.
        let (old, _) = forward_spec(None, 17879);
        let three = PortHolder {
            command_line: "ssh.exe -N -L 17879:localhost:17879 -L 7878:localhost:7878 \
                           -L 7880:localhost:7880 app@box"
                .to_string(),
            ..ours
        };
        assert!(is_the_tunnel(&three, &old, "app@box"), "{three:?}");
    }

    /// **What the record becomes on each answer**: nothing on the port, or a process that is not this tunnel's ssh,
    /// clears it and stops nothing; this tunnel's ssh is stopped by its pid and the record cleared; a probe with no
    /// answer or a stop that fails keeps it and refuses with the line to run by hand.
    #[test]
    fn closing_on_windows_stops_only_the_tunnels_ssh_and_clears_the_record_of_a_gone_one() {
        let dir = tempfile::TempDir::new().expect("a scratch directory");
        let path = dir.path().join("tunnel.json");
        let said = RefCell::new(Vec::<String>::new());
        let say = |line: &str| said.borrow_mut().push(line.to_string());
        let words = Words { say: &say, warn: &say, inherit: false };
        let (spec, port) = forward_spec(Some(17877), 17879);
        let stopped = Cell::new(None::<u32>);
        let stop = |pid: u32| -> Result<(), String> {
            stopped.set(Some(pid));
            Ok(())
        };
        let close = |held: Option<PortHeld>, stop: &dyn Fn(u32) -> Result<(), String>| {
            std::fs::write(&path, "{}\n").unwrap();
            said.borrow_mut().clear();
            stopped.set(None);
            close_on_windows(Some(&path), port, "app@box", &spec, &words, |_| held.clone(), stop)
        };

        close(Some(PortHeld::Free), &stop).expect("nothing listens: the tunnel is down");
        assert!(!path.exists() && stopped.get().is_none(), "{:?}", said.borrow());
        assert!(said.borrow()[0].contains("already down"), "{:?}", said.borrow());

        close(Some(PortHeld::By(ssh_holder(4242, "app@box", 17877))), &stop).expect("closed");
        assert_eq!(stopped.get(), Some(4242), "the tunnel's ssh, by its pid");
        assert!(!path.exists(), "the record of the closed tunnel goes");
        assert!(said.borrow()[0].contains("closed the ssh tunnel"), "{:?}", said.borrow());

        close(Some(PortHeld::By(ssh_holder(4343, "app@box", 17878))), &stop)
            .expect("another tunnel's ssh on the port: this tunnel is gone");
        assert!(stopped.get().is_none(), "another tunnel's ssh is left running");
        assert!(!path.exists(), "a gone tunnel's record goes");
        assert!(said.borrow()[0].contains("pid 4343 (ssh.exe)"), "{:?}", said.borrow());

        let refused = close(None, &stop).expect_err("no answer from Windows");
        assert!(path.exists() && stopped.get().is_none(), "kept: {}", refused.message);
        assert!(refused.message.contains("Stop-Process"), "{}", refused.message);

        let fails = |_: u32| -> Result<(), String> { Err("Access is denied.".to_string()) };
        let refused = close(Some(PortHeld::By(ssh_holder(4242, "app@box", 17877))), &fails)
            .expect_err("the stop failed");
        assert!(path.exists(), "a tunnel that may be up keeps its record");
        assert!(refused.message.contains("pid 4242: Access is denied."), "{}", refused.message);

        close_on_windows(None, port, "", &spec, &words, |_| Some(PortHeld::Free), stop)
            .expect("and with no project");
    }

    /// The probe's answer is read whole or not at all: nothing is a free port, the four lines are its holder (a
    /// Windows line end and a byte-order mark included), anything else is no answer.
    #[test]
    fn the_probe_answer_is_a_free_port_a_holder_or_unreadable() {
        assert_eq!(read_port_holder(""), Some(PortHeld::Free));
        assert_eq!(read_port_holder("\r\n"), Some(PortHeld::Free));
        let line = "\"C:\\WINDOWS\\System32\\OpenSSH\\ssh.exe\" -N -D 127.0.0.1:17877 app@box";
        let held = read_port_holder(&format!("\u{feff}4242\r\nTrue\r\nssh.exe\r\n{line}\r\n"));
        let holder = PortHolder {
            pid: 4242,
            mine: true,
            name: "ssh.exe".to_string(),
            command_line: line.to_string(),
        };
        assert_eq!(held, Some(PortHeld::By(holder)));
        let theirs = read_port_holder("7\nFalse\nssh.exe\n");
        assert!(matches!(theirs, Some(PortHeld::By(PortHolder { mine: false, .. }))), "{theirs:?}");
        assert_eq!(read_port_holder("not a pid\nTrue\nssh.exe\nssh"), None);
        assert_eq!(read_port_holder("7\nyes\nssh.exe\nssh"), None);
        assert_eq!(read_port_holder("7\nTrue"), None, "a cut answer");
    }

    /// The probe asks the one port's listener, and its owner by SID; the stop names a pid, never an image.
    #[test]
    fn the_probe_asks_the_ports_listener_and_the_stop_names_a_pid() {
        let script = port_holder_script(17877);
        assert!(
            script.contains("-LocalAddress 127.0.0.1 -LocalPort 17877 -State Listen"),
            "{script}"
        );
        assert!(script.contains("-Filter ('ProcessId=' + $l.OwningProcess)"), "{script}");
        assert!(script.contains("GetOwnerSid"), "{script}");
        assert!(script.contains("[Security.Principal.WindowsIdentity]::GetCurrent().User.Value"));
        assert!(!script.contains("Stop-Process"), "the probe stops nothing: {script}");
        assert!(
            !script.contains('"'),
            "no double quote to survive the argument's quoting: {script}"
        );
        assert_eq!(stop_args(4242), ["/F", "/PID", "4242"]);
    }

    /// The printed line removes the record it was printed for, quoted, so it leaves no stale file.
    #[test]
    fn the_printed_line_removes_the_record_and_quotes_its_path() {
        let path = Path::new("C:/o'brien/state/node/tunnel.json");
        let line = close_by_hand_message(Some(path), "-D 127.0.0.1:17877", "a reason");
        assert!(line.starts_with("could not close the ssh tunnel (a reason)"), "{line}");
        assert!(line.contains("-like '*-D 127.0.0.1:17877*'"), "{line}");
        assert!(
            line.ends_with(
                "; Remove-Item -LiteralPath 'C:/o''brien/state/node/tunnel.json' -ErrorAction Ignore"
            ),
            "{line}"
        );
        let bare = close_by_hand_message(None, "-L 17879:localhost:17879", "a reason");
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
