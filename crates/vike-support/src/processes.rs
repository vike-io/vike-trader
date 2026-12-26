//! `processes.txt` (decision 0306, verdict 7): vike's OWN processes and their TCP sockets at the moment of
//! collection, best effort, for the server door. It answers "which local process dialled" (the loopback
//! handshake bursts of 2026-11-16) and "is the sidecar still there" (the Dukascopy death of 2026-10-26).
//!
//! - **Whose.** A process whose executable's file name starts `vike-` (`vike-backend` under every multicall
//!   name, `vike-trader`, `vike-mcp`, `vike-desktop`), and every process below one (a sidecar a hub spawned).
//!   Never another program of the machine. A process whose executable is private to another user is not
//!   looked at, but COUNTED, in a line of its own, with how many of them `comm` names `vike-*`: a hub run as
//!   a service user while the operator collects as himself must not read as a hub that is down.
//! - **What.** Each one's pid, parent and executable, and each TCP socket it holds with its state
//!   (`LISTEN`, `ESTABLISHED`, ...), read from Linux's `/proc` (`/proc/<pid>/fd` and `/proc/net/tcp`,
//!   `/proc/net/tcp6`). Read, never run: no `ss` or `ps` is spawned.
//! - ⚠ **A command line only for a vike program**, masked as `vike-trader`'s log file masks its own
//!   ([`vike_argv`]). Any other process below one (IBC's `ibcstart.sh … --pw=…`, the gateway's `java …
//!   <user> <password>`) is listed by its executable's name with `argv withheld: not a vike program`:
//!   its arguments carry logins no name or shape gives away, and the questions this file answers need
//!   none of them.
//! - **The limit**, in the file's first line and the manifest: it shows the moment of collection, not of
//!   the incident. Off Linux, or when `/proc` cannot be read, the file is one line saying so.
//!
//! The text is masked like every other part (`crate::mask`), so an address other than a loopback one is
//! masked unless the user keeps addresses.

/// The whole `processes.txt`, collected at `now_utc` (the manifest's rendering of the bundle's clock).
pub(crate) fn processes_text(now_utc: &str) -> String {
    format!(
        "vike's own processes and their TCP sockets at {now_utc}: the moment of collection, not of the \
         incident\n{}",
        body()
    )
}

#[cfg(target_os = "linux")]
fn body() -> String {
    // A vike program: `vike-backend` under every multicall name, `vike-trader`, `vike-mcp`, ...
    linux::list(std::path::Path::new("/proc"), |exe| exe.starts_with("vike-"))
        .unwrap_or_else(|e| format!("not collected: /proc could not be read: {e}\n"))
}

#[cfg(not(target_os = "linux"))]
fn body() -> String {
    "not collected: it reads Linux's /proc, and this machine is not Linux\n".to_string()
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::collections::{BTreeSet, HashMap};
    use std::fmt::Write as _;
    use std::fs;
    use std::io;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::path::Path;

    use vike_config::redact::REDACTED;

    use crate::mask::names_a_secret;

    /// What stands for the arguments of a process that is not a vike program.
    pub(crate) const WITHHELD: &str = "argv withheld: not a vike program";

    /// The verbs whose tail is the credential surface (decision 0036): after one, every token but the
    /// sub-verb word is masked, as `vike-trader`'s log file does.
    const CREDENTIAL_VERBS: [&str; 2] = ["secrets", "account"];

    /// A vike program's command line, masked by the STRICT rule as `vike-trader`'s log file masks its own:
    /// a token whose name (a flag without its dashes, the part before `=`, a dotted key's leaf) the rule
    /// calls secret keeps the name and loses its value, inline or as the next token; after a credential
    /// verb every token but the sub-verb word (lowercase letters and `-`) is masked.
    pub(crate) fn vike_argv(argv: &[String]) -> String {
        let mut out = Vec::with_capacity(argv.len());
        let (mut mask_next, mut credential_tail) = (false, None);
        for token in argv {
            if let Some(first) = credential_tail.as_mut() {
                let verb_word = std::mem::take(first)
                    && token.bytes().all(|c| c.is_ascii_lowercase() || c == b'-');
                out.push(if verb_word { token.clone() } else { REDACTED.to_string() });
                continue;
            }
            if std::mem::take(&mut mask_next) {
                out.push(REDACTED.to_string());
                continue;
            }
            match token.split_once('=') {
                Some((name, _)) if names_a_secret(name) => out.push(format!("{name}={REDACTED}")),
                Some(_) => out.push(token.clone()),
                None => {
                    mask_next = names_a_secret(token);
                    out.push(token.clone());
                }
            }
            if CREDENTIAL_VERBS.contains(&token.as_str()) {
                credential_tail = Some(true);
            }
        }
        out.join(" ")
    }

    struct Process {
        pid: u32,
        parent: u32,
        exe: String,
    }

    /// The listing under `proc` (`/proc`, or a test's), of the processes whose executable's file name
    /// `own` accepts and everything below them; a command line only where `own` accepts the process's
    /// own executable ([`vike_argv`]). `Err` only when `proc` cannot be listed.
    pub(crate) fn list(proc: &Path, own: impl Fn(&str) -> bool) -> io::Result<String> {
        let mut all = Vec::new();
        // Processes whose executable is private to another user, and how many of those are named `vike-*`.
        let (mut private, mut private_vike) = (0usize, 0usize);
        for entry in fs::read_dir(proc)?.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let dir = entry.path();
            let Ok(exe) = fs::read_link(dir.join("exe")) else {
                // A process of another user has a command line everyone may read and an executable
                // private to its user; a kernel thread (or a process gone since the listing) has neither.
                if fs::read(dir.join("cmdline")).is_ok_and(|line| !line.is_empty()) {
                    private += 1;
                    // `comm` is readable by everyone; a multicall name (`tradehub`) does not show here.
                    let comm = fs::read_to_string(dir.join("comm")).unwrap_or_default();
                    private_vike += usize::from(own(comm.trim()));
                }
                continue;
            };
            let exe = exe.file_name().map(|n| n.to_string_lossy().into_owned());
            let parent = fs::read_to_string(dir.join("stat")).ok().and_then(|s| parent_of(&s));
            if let (Some(exe), Some(parent)) = (exe, parent) {
                all.push(Process { pid, parent, exe });
            }
        }
        let unread = (private > 0).then(|| {
            format!(
                "could not read {private} processes of other users ({private_vike} of them named \
                 vike-*): their executables are private to their user, so a vike hub running as \
                 another user is not listed here; run the bundle as that user to list it\n"
            )
        });
        all.sort_by_key(|p| p.pid);
        let mut ours: BTreeSet<u32> = all.iter().filter(|p| own(&p.exe)).map(|p| p.pid).collect();
        loop {
            let before = ours.len();
            let below: Vec<u32> =
                all.iter().filter(|p| ours.contains(&p.parent)).map(|p| p.pid).collect();
            ours.extend(below);
            if ours.len() == before {
                break;
            }
        }
        let mut out = unread.unwrap_or_default();
        if ours.is_empty() {
            out.push_str("no vike process this user can read is running\n");
            return Ok(out);
        }
        let sockets = tcp_sockets(proc);
        for p in all.iter().filter(|p| ours.contains(&p.pid)) {
            let dir = proc.join(p.pid.to_string());
            let shown = if own(&p.exe) {
                let argv: Vec<String> = fs::read(dir.join("cmdline"))
                    .map(|b| {
                        String::from_utf8_lossy(&b)
                            .split('\0')
                            .filter(|t| !t.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                vike_argv(&argv)
            } else {
                WITHHELD.to_string()
            };
            let _ = writeln!(out, "pid {} (parent {}) {}: {shown}", p.pid, p.parent, p.exe);
            let mut held: Vec<&String> =
                socket_inodes(&dir).iter().filter_map(|inode| sockets.get(inode)).collect();
            held.sort();
            for socket in held {
                let _ = writeln!(out, "  {socket}");
            }
        }
        Ok(out)
    }

    /// The parent pid of a `/proc/<pid>/stat` line: the second field after the command's closing `)`
    /// (the command itself may hold spaces and parentheses).
    pub(crate) fn parent_of(stat: &str) -> Option<u32> {
        stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    }

    /// The socket inodes among `<pid dir>/fd`'s links (`socket:[12345]`).
    fn socket_inodes(dir: &Path) -> Vec<u64> {
        let Ok(fds) = fs::read_dir(dir.join("fd")) else { return Vec::new() };
        fds.flatten()
            .filter_map(|fd| fs::read_link(fd.path()).ok())
            .filter_map(|link| {
                link.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
            })
            .collect()
    }

    /// Every TCP socket of the machine's `/proc/net/tcp` and `tcp6`, by inode, rendered.
    fn tcp_sockets(proc: &Path) -> HashMap<u64, String> {
        ["net/tcp", "net/tcp6"]
            .iter()
            .filter_map(|table| fs::read_to_string(proc.join(table)).ok())
            .flat_map(|text| text.lines().skip(1).filter_map(socket_line).collect::<Vec<_>>())
            .collect()
    }

    /// One row of `/proc/net/tcp[6]` (`sl local remote st ... uid timeout inode`) → its inode and
    /// `tcp LISTEN 0.0.0.0:7001` or `tcp ESTABLISHED 127.0.0.1:40000 -> 127.0.0.1:7001`.
    pub(crate) fn socket_line(row: &str) -> Option<(u64, String)> {
        let fields: Vec<&str> = row.split_whitespace().collect();
        let (local, remote) = (address(fields.get(1)?)?, address(fields.get(2)?)?);
        let state = match *fields.get(3)? {
            "01" => "ESTABLISHED",
            "02" => "SYN_SENT",
            "03" => "SYN_RECV",
            "04" => "FIN_WAIT1",
            "05" => "FIN_WAIT2",
            "06" => "TIME_WAIT",
            "07" => "CLOSE",
            "08" => "CLOSE_WAIT",
            "09" => "LAST_ACK",
            "0A" => "LISTEN",
            "0B" => "CLOSING",
            other => other,
        };
        let inode = fields.get(9)?.parse().ok()?;
        let text = if state == "LISTEN" {
            format!("tcp {state} {local}")
        } else {
            format!("tcp {state} {local} -> {remote}")
        };
        Some((inode, text))
    }

    /// `0100007F:1F90` → `127.0.0.1:8080`: the kernel prints each 32-bit word of the address as the
    /// machine holds it, and the port in host order.
    pub(crate) fn address(hex: &str) -> Option<SocketAddr> {
        let (addr, port) = hex.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        let word = |i: usize| -> Option<[u8; 4]> {
            Some(u32::from_str_radix(addr.get(i * 8..i * 8 + 8)?, 16).ok()?.to_ne_bytes())
        };
        let ip = match addr.len() {
            8 => IpAddr::V4(Ipv4Addr::from(word(0)?)),
            32 => {
                let mut bytes = [0u8; 16];
                for i in 0..4 {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
                }
                IpAddr::V6(Ipv6Addr::from(bytes))
            }
            _ => return None,
        };
        Some(SocketAddr::new(ip, port))
    }
}

#[cfg(test)]
#[path = "processes_tests.rs"]
mod tests;
