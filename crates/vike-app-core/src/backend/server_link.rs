//! The desktop connects itself to its own server, and its owner manages who else may (decision
//! `docs/decisions/0288-every-device-signs-with-its-own-key-one-access-list-decides-who-and-a-guest-joins-by-one-invitation.md`):
//! the pure decisions behind the Data Manager's "Server" and "Access" groups and the start-up tunnel,
//! plus the ONE runner that runs a connect IN THIS PROCESS (or `ssh` for the access verbs) on a
//! thread of its own and keeps its words for the screen.
//!
//! **In this process, and no `vike-trader`.** A user who downloads `vike-desktop` alone connects: the
//! registration over ssh or `docker exec -i`, a guest's invitation, the tunnel and its Windows
//! launcher and this PC's device key (made once in its `device_key` table, its private half never
//! leaving it) are `vike_client::attach`, the one implementation `vike-trader backend connect` calls
//! too. The REMOTE side is unchanged: over ssh the server runs its OWN `vike-trader access add`. This side
//! runs the system `ssh` client (Windows ships OpenSSH) and, for a server on this computer, `docker`.
//! A connect's verdict is the server's three hubs and their ONE judge, `vike-trader backend connect`'s
//! (`vike_client::attach::hub_answers::hubs_verify`, run by [`start_link`]): done when any hub answers,
//! a tradehub that is not running included. Then the desktop reconnects (`take_reconnect`) to the dial
//! address the connect stored, which reads the device key out of the store.
//! On a brand-new PC the first connect makes that store too, EMPTY (`ensure_store`): the desktop is
//! the one download (the owner's rule, 2026-11-16), so nothing else may be needed before it.
//!
//! - **A remote server**: one address line `user@host:/project` (`vikectl install` and `status` print
//!   it), read by `vike-trader connect`'s own parser ([`link_of_line`]), then [`BackendLink::Server`], which
//!   registers this PC's PUBLIC key as the owner's device; a bare ssh host is [`BackendLink::Tunnel`] for the
//!   key this PC holds.
//! - **The research cloud**: a web address (`https://…`) is [`BackendLink::Cloud`], the cloud connect
//!   `vike-trader connect https://…` runs (`vike_client::attach::cloud`), here in this process: this PC's key
//!   registered through the browser (the registration's code shown as it comes), the cloud tunnel (this
//!   program again, in its hidden `--cloud-tunnel` mode), `config.backtest_addr` and `config.datahub_addr`,
//!   the proof. No tradehub, so nothing to reconnect to.
//! - **A server on this computer** (a Docker Desktop container): [`BackendLink::ThisComputer`],
//!   `vikectl`'s container `vike`.
//! - **A guest**: ONE paste of the owner's invitation (`is_invitation`, [`BackendLink::Invitation`]); the
//!   line stays in this process's memory, never on a command line.
//! - **The owner's Access group**: `vikectl access list|invite|revoke` and `vike-trader access role` on
//!   the server over the owner's own ssh (`access_args`); an invitation is shown once and copied.
//! - **After a reboot**: a tunnel a connect recorded whose mouth is silent is raised again at start
//!   (`tunnel_to_raise`, [`raise_tunnel_at_start`]), and so is a recorded cloud tunnel whose port is
//!   silent (`cloud_tunnel_to_raise_in`), from its record and registering nothing. When a tunnel it raised
//!   listens on `config.hub_proxy` (`proxy_to_wait_for`), the start then waits, bounded, until it answers
//!   (`tunnel_answers_by`): the trading channel is dialled once.
//! - **Close the tunnels**: `vike-trader backend disconnect`'s body, run here (`start_disconnect`): the cloud tunnel
//!   stopped, the ssh tunnel closed, the `config.hub_proxy` a tunnel's connect filed removed, the dial addresses left as
//!   they are.
//! - **A connect's datahub**: the `config.datahub_addr` it filed is the running desktop's datahub address at
//!   once ([`datahub_dial_row`]), with no restart and no tradehub's advertisement needed; the `config.hub_proxy`
//!   it filed is the port every hub dial goes through from then on ([`hub_proxy_row`]).
//! - **The Studio's toolbar**: the server it names and the server's hub ports the recorded tunnel carries through
//!   its one local port ([`studio_server`]).
//!
//! ssh must log in without asking (a key in the agent, or one with no passphrase): the desktop has no
//! terminal to answer a prompt in, so a run that fails shows the command to type into one instead
//! (`BackendLinkRun::by_hand`).

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use vike_change_journal::{Change, ChangeActor, ChangeJournal, ChangeOutcome, ChangeProcess};
use vike_client::attach::cloud::{cloud_attach, cloud_verify};
use vike_client::attach::cloud_tunnel::{
    cloud_tunnel_raise_recorded, cloud_tunnel_read, cloud_tunnel_record_path, cloud_tunnel_to_raise,
};
use vike_client::attach::disconnect::disconnect;
use vike_client::attach::invitation::parse_invitation;
use vike_client::attach::target::{BackendLinkAddress, ConnectTarget, parse_target};
use vike_client::attach::{
    Attached, DATAHUB_DIAL_KEY, HUB_PROXY_KEY, Source, Words, attach, hide_window,
};
use vike_client::settings_row::write_setting_journalled;
use vike_config::config::DEFAULT_TRADEHUB_PORT;
use vike_utility::mutex::lock;

/// The container `vikectl` runs the server in: what "the server on this computer" names.
pub(crate) const LOCAL_CONTAINER: &str = "vike";

/// Where the server on this computer is dialled: behind no tunnel.
const LOCAL_HOST: &str = "127.0.0.1";

/// How many output lines a run keeps for the screen; older ones are dropped first.
const KEPT_LINES: usize = 200;

/// How long a dial row's write waits for the settings database, `vike-trader`'s own wait: the connect
/// runs on a thread of its own, never the frame's.
const ROW_LOCK_BUDGET: Duration = Duration::from_millis(3_000);

/// What one connect run attaches: the Server group's three buttons and the start-up tunnel, each the
/// `vike-trader backend connect` form named beside it. No `Debug`: an invitation is a secret.
pub enum BackendLink {
    /// A remote server, its device key registered over ssh (`connect HOST --server-project DIR`).
    Server(BackendLinkAddress),
    /// The server on this computer, `vikectl`'s container (`connect --local-server docker:vike`).
    ThisComputer,
    /// A guest's pasted invitation (`connect --invitation`).
    Invitation(String),
    /// The recorded tunnel, raised again for the key this PC holds (`connect HOST`).
    Tunnel(String),
    /// The research cloud's door, `vike_hub_protocol::device::door_base`'s form (`connect https://HOST`).
    Cloud(String),
}

/// The ssh host and the run the Server line's text asks for, read by the one parser `vike-trader connect` reads its
/// target with (`vike_client::attach::target::parse_target`): an address line registers this PC there, a bare ssh
/// host raises the tunnel for the key this PC holds, and a web address is the research cloud's door. PURE.
///
/// # Errors
/// The parser's refusal, for the button's hover text.
pub(crate) fn link_of_line(line: &str) -> Result<(String, BackendLink), String> {
    Ok(match parse_target(line)? {
        ConnectTarget::Server(server) => (server.host.clone(), BackendLink::Server(server)),
        ConnectTarget::Host(host) => (host.clone(), BackendLink::Tunnel(host)),
        ConnectTarget::Cloud(door) => (door.clone(), BackendLink::Cloud(door)),
    })
}

/// Whether `text` looks like an invitation (`vike-invite-1 …`, as `vikectl access invite` prints it).
/// PURE: the connect reads the whole line and refuses a malformed one in its own words.
pub(crate) fn is_invitation(text: &str) -> bool {
    text.trim_start().starts_with("vike-invite-1 ")
}

/// Attach this PC IN THIS PROCESS (`vike_client::attach`): no `vike-trader` is looked for or started.
/// A PC with no settings database gets one first (`ensure_store`).
/// Then the two dial rows `vike-trader backend connect` writes (`config.node_addr`,
/// `config.datahub_addr`), each recorded in the change journal under the GUI actor as `process`;
/// with no `process` (the start-up tunnel, re-raising what a connect already recorded) no row is
/// rewritten. Returns what it attached (`vike_client::attach::Attached`): the hubs [`start_link`]'s proof
/// asks, and the tradehub address this PC now dials (its `dial`, the `config.node_addr` the connect files),
/// where the desktop reconnects (`take_reconnect`).
/// [`BackendLink::Cloud`] is the cloud connect (`vike_client::attach::cloud`) instead: its dial rows
/// are `config.backtest_addr` and `config.datahub_addr`, its proof its own, and it returns `None`, no tradehub. With no
/// `process` it is the start-up cloud tunnel: the recorded one raised again when its port is silent
/// (`vike_client::attach::cloud_tunnel::cloud_tunnel_raise_recorded`), nothing registered or verified.
///
/// # Errors
/// The step that refused, in its own words.
pub fn connect_now(
    link: &BackendLink,
    settings_dir: &Path,
    process: Option<&ChangeProcess>,
    words: &Words<'_>,
) -> Result<Option<Attached>, String> {
    let state = settings_dir.join(vike_paths::state_path::STATE_SUBDIR);
    let now_ms = vike_model::now_ms();
    let local = format!("docker:{LOCAL_CONTAINER}");
    let invitation;
    let (host, source) = match link {
        BackendLink::Server(line) => (line.host.as_str(), Source::Server(&line.project)),
        BackendLink::ThisComputer => (LOCAL_HOST, Source::ThisComputer(&local)),
        BackendLink::Invitation(text) => {
            invitation = parse_invitation(text)?;
            (invitation.host.as_str(), Source::Invitation(&invitation))
        }
        BackendLink::Tunnel(host) => (host.as_str(), Source::Held),
        // The start-up tunnel: the recorded cloud tunnel raised again, nothing registered, filed or verified.
        BackendLink::Cloud(_) if process.is_none() => {
            return match cloud_tunnel_raise_recorded(&state, now_ms, words) {
                Some(Err(e)) => Err(e.message),
                _ => Ok(None),
            };
        }
        BackendLink::Cloud(door) => {
            ensure_store(settings_dir, words)?;
            let attached =
                cloud_attach(door, settings_dir, &state, now_ms, words).map_err(|e| e.message)?;
            if let Some(process) = process {
                let rows = vike_client::attach::cloud_tunnel::dial_rows(attached.port);
                let rows = rows.iter().map(|(key, value)| (*key, value.as_str()));
                write_dial_rows(settings_dir, &state, process, now_ms, rows, words)?;
            }
            cloud_verify(door, &attached, now_ms, words).map_err(|e| e.message)?;
            return Ok(None);
        }
    };
    // The start-up tunnel re-raises what a connect made, so only a connect may make the store.
    if !matches!(link, BackendLink::Tunnel(_)) {
        ensure_store(settings_dir, words)?;
    }
    let attached = attach(
        host,
        DEFAULT_TRADEHUB_PORT,
        false,
        source,
        settings_dir,
        Some(&state),
        now_ms,
        words,
    )
    .map_err(|e| e.message)?;
    if let Some(process) = process {
        let rows = attached.dial_rows();
        let rows = rows.iter().map(|(key, value)| (*key, value.as_str()));
        write_dial_rows(settings_dir, &state, process, now_ms, rows, words)?;
        // A direct dial after a tunnel: the tunnel's port would carry every dial to a tunnel no longer raised.
        if attached.proxy.is_none() {
            clear_hub_proxy(settings_dir, &state, process, now_ms, words)?;
        }
    }
    Ok(Some(attached))
}

/// This PC's settings database, created EMPTY on its first connect when it has none: the owner's
/// one-download rule (2026-11-16), through the ONE creator `vike-trader secrets init` runs
/// (`vike_secrets::create_store`), so the result is the same: no account, no key until the
/// connect makes this PC's device key. A database that exists is never written here, and one that
/// exists and cannot be read (another schema, not a database) is refused in its own words.
fn ensure_store(settings_dir: &Path, words: &Words<'_>) -> Result<(), String> {
    let dir = settings_dir.to_str().ok_or("this PC's settings folder is not a UTF-8 path")?;
    // The frame thread reads the device key every frame: it must not find the store half-made.
    let made =
        crate::backend::registry::while_making_the_store(|| vike_secrets::create_store(Some(dir)));
    let done = made.map_err(|e| format!("this PC's settings database cannot be used: {e}"))?;
    if done.created {
        (words.say)(&format!("made this PC's {done}"));
    }
    Ok(())
}

/// A connect's dial rows (`vike_client::attach::Attached::dial_rows`, or a cloud connect's
/// `vike_client::attach::cloud_tunnel::dial_rows`), each written and recorded in the change journal under
/// the GUI actor by the rule `vike-trader backend connect` records them by
/// (`vike_client::settings_row::write_setting_journalled`): a refused row is recorded too, and stops
/// the run in its words; a record the journal could not take is said, never a failure.
fn write_dial_rows<'a>(
    settings_dir: &Path,
    state: &Path,
    process: &ChangeProcess,
    now_ms: i64,
    rows: impl IntoIterator<Item = (&'a str, &'a str)>,
    words: &Words<'_>,
) -> Result<(), String> {
    let journal = ChangeJournal::in_state_dir(state, process.clone());
    (words.say)("settings:");
    for (key, value) in rows {
        let record = |outcome: ChangeOutcome, change: &Change| {
            if let Err(e) = journal.append(now_ms, change) {
                (words.warn)(&match outcome {
                    ChangeOutcome::Refused => {
                        format!(
                            "{key} is not saved, and its ledger record of that is not either: {e}"
                        )
                    }
                    _ => format!("{key} is saved; its ledger record is not: {e}"),
                });
            }
        };
        let report = write_setting_journalled(
            settings_dir,
            key,
            value,
            ROW_LOCK_BUDGET,
            ChangeActor::Gui,
            record,
        )
        .map_err(|e| format!("could not write {key}: {e}"))?;
        (words.say)(&format!("  {key} = {} (settings database)", report.new_value));
        // `report.new_value` is the row's JSON scalar (quoted); the address the writer stored is the trimmed text.
        if key == DATAHUB_DIAL_KEY {
            *lock(&DATAHUB_DIAL_FILED) = Some(value.trim().to_string());
        }
        // The writer refused a row that is not an IP and a port, so a stored one parses.
        if key == HUB_PROXY_KEY {
            *lock(&HUB_PROXY_FILED) = Some(value.trim().parse().ok());
        }
    }
    Ok(())
}

/// The `config.hub_proxy` a connect of THIS process filed ([`write_dial_rows`]) or a disconnect took back
/// ([`clear_hub_proxy`], the inner `None`), once either has: the [`DATAHUB_DIAL_FILED`] twin, for the one local
/// SOCKS5 port every hub dial goes through (decision 0342).
static HUB_PROXY_FILED: Mutex<Option<Option<std::net::SocketAddr>>> = Mutex::new(None);

/// **This desktop's own `config.hub_proxy` as it stands now**, the [`datahub_dial_row`] twin: what a
/// connect or a disconnect of this process left, else `at_start`, the row as `main` read it. Every hub dial the
/// desktop makes from then on pairs it with the hub's address (`vike_client::resolved::hub_dial`), with no restart.
pub fn hub_proxy_row(at_start: Option<std::net::SocketAddr>) -> Option<std::net::SocketAddr> {
    lock(&HUB_PROXY_FILED).unwrap_or(at_start)
}

/// The `config.datahub_addr` a connect of THIS process filed ([`write_dial_rows`]), once one has. `main` reads the
/// row once, at start: an ssh connect's new datahub reached the running desktop only through its tradehub's
/// advertisement, and a cloud connect, which has no tradehub, reached it not at all until a restart.
static DATAHUB_DIAL_FILED: Mutex<Option<String>> = Mutex::new(None);

/// **This desktop's own `config.datahub_addr` as it stands now**, the explicit rung of
/// `crate::data::datahub::resolve_datahub_address`: what a connect of this process filed (an ssh tunnel's mouth, the
/// cloud tunnel's port), else `at_start`, the row as `main` read it. The datahub clients re-resolve on the next frame
/// and dial the new address, as after a backend switch.
pub fn datahub_dial_row(at_start: Option<&str>) -> Option<String> {
    lock(&DATAHUB_DIAL_FILED).clone().or_else(|| at_start.map(str::to_string))
}

/// One verb of the owner's Access group, run on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BackendAccessVerb {
    /// Every person, device and invitation, and the ssh lines.
    List,
    /// A new invitation for a person at a role: ONE line, shown once.
    Invite { person: String, role: String },
    /// A person's (or one device's) new role.
    Role { who: String, role: String },
    /// A person (every device and the ssh line) or one device.
    Revoke { who: String },
}

/// `PERSON` or `PERSON/DEVICE`, each a name the access list takes. PURE.
fn valid_who(who: &str) -> bool {
    let mut parts = who.splitn(2, '/');
    parts.next().is_some_and(vike_hub_protocol::access::valid_name)
        && parts.next().is_none_or(vike_hub_protocol::access::valid_name)
}

/// The `ssh` arguments that run `verb` on the server of `line`, over the owner's own login: `vikectl`
/// for what touches the ssh lines (list, invite, revoke), the project's `vike-trader` for a role. No
/// prompt (`BatchMode`: the desktop has no terminal) and no terminal on the far side. PURE.
///
/// An invite passes the host this PC reached the server by (`--host`), for the invitation to name: the
/// server's own name is often one no other PC resolves (`deploy/docker/vikectl`'s `address_line`). A host
/// that is not a plain name or IP address is left out, and vikectl names the server's own address.
///
/// ⚠ Every word reaches the REMOTE shell, so a name or a role that is not the access list's own shape
/// is refused here and nothing runs.
pub(crate) fn access_args(
    line: &BackendLinkAddress,
    verb: &BackendAccessVerb,
) -> Result<Vec<String>, String> {
    let root = &line.project;
    let vikectl = format!("'{root}/bin/vikectl' --project '{root}' access");
    let remote = match verb {
        BackendAccessVerb::List => format!("{vikectl} list"),
        BackendAccessVerb::Invite { person, role }
            if vike_hub_protocol::access::valid_name(person) =>
        {
            let role = checked_role(role)?;
            let host = line.host.rsplit_once('@').map_or(line.host.as_str(), |(_, host)| host);
            let plain = host.starts_with(|c: char| c.is_ascii_alphanumeric())
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'));
            if plain {
                format!("{vikectl} invite {person} --role {role} --host {host}")
            } else {
                format!("{vikectl} invite {person} --role {role}")
            }
        }
        BackendAccessVerb::Role { who, role } if valid_who(who) => format!(
            "VIKE_SETTINGS_DIR='{root}/settings' '{root}/bin/vike-trader' access role {who} {}",
            checked_role(role)?
        ),
        BackendAccessVerb::Revoke { who } if valid_who(who) => format!("{vikectl} revoke {who}"),
        _ => {
            return Err("a person is lower-case letters, digits, `_` and `-` (PERSON or \
                        PERSON/DEVICE)"
                .to_string());
        }
    };
    Ok(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", &line.host, &remote]
        .map(str::to_string)
        .to_vec())
}

/// `role`, when it is a role's word; the refusal names the roles of `ROLES`, in their order.
fn checked_role(role: &str) -> Result<&str, String> {
    use vike_hub_protocol::access::{ROLES, Role};
    Role::from_word(role).map(Role::word).ok_or_else(|| {
        let [lower @ .., highest] = ROLES.map(Role::word);
        format!("a role is {} or {highest}", lower.join(", "))
    })
}

/// The invitation line in a run's output, when an `invite` printed one.
pub(crate) fn invitation_in(lines: &[String]) -> Option<&str> {
    lines.iter().map(String::as_str).find(|line| is_invitation(line))
}

/// The tunnel a connect recorded under `<settings>/state/`, as `(host, port)`. A missing or
/// unreadable record is `None`: there is nothing to raise.
pub(crate) fn recorded_tunnel(settings_dir: &Path) -> Option<(String, u16)> {
    let state = settings_dir.join(vike_paths::state_path::STATE_SUBDIR);
    vike_client::attach::read_tunnel(&vike_client::attach::tunnel_record_path(Some(&state))?)
}

/// What the Studio's toolbar names its backtest server by: the desktop's active server, `(name,
/// address)` of the Backend list's active record, and the server's hub ports the recorded tunnel carries
/// (`vike_client::attach::forward_ports`: the tradehub's, the datahub's and the backtest server's, each dialled
/// as the server names it, `localhost:7880`, through the tunnel's one local SOCKS5 port, decision 0342),
/// empty when none is recorded. ⚠ The tunnel is what was raised, not what is up.
pub fn studio_server(settings_dir: Option<&Path>) -> (Option<(String, String)>, Vec<u16>) {
    let active = crate::backend::registry::active_record().map(|r| (r.name, r.address));
    let tunnel = settings_dir.and_then(recorded_tunnel);
    (active, tunnel.map_or_else(Vec::new, |(_, port)| vike_client::attach::forward_ports(port)))
}

/// The tunnel a connect recorded under `<settings>/state/`, as `(host, its one local port)`; a record from before
/// that port was recorded is `None`, as a missing one is.
pub(crate) fn recorded_tunnel_port(settings_dir: &Path) -> Option<(String, u16)> {
    let state = settings_dir.join(vike_paths::state_path::STATE_SUBDIR);
    let record = vike_client::attach::tunnel_record_path(Some(&state))?;
    let (host, _) = vike_client::attach::read_tunnel(&record)?;
    Some((host, vike_client::attach::read_tunnel_local_port(&record)?))
}

/// **`config.hub_proxy` in the Server group's words** (`vike_client::attach::hub_proxy_words`), for `proxy` and the
/// tunnel records under `settings_dir`'s state. The group draws every frame, so the records are read again only when
/// `proxy` or either record's modification time moves: a connect or a disconnect, this process's or `vike-trader`'s,
/// replaces or removes a record whole.
pub(crate) fn hub_proxy_caption(settings_dir: &Path, proxy: std::net::SocketAddr) -> String {
    // The state folder, the proxy, and the two records' modification times (`None`: no record).
    type Seen = (std::path::PathBuf, std::net::SocketAddr, Option<SystemTime>, Option<SystemTime>);
    use std::time::SystemTime;
    static SEEN: Mutex<Option<(Seen, String)>> = Mutex::new(None);
    let state = settings_dir.join(vike_paths::state_path::STATE_SUBDIR);
    let stamp = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let ssh = stamp(&state.join(vike_config::config::TUNNEL_RECORD));
    let cloud = stamp(&cloud_tunnel_record_path(&state));
    let mut seen = lock(&SEEN);
    let key: Seen = (state, proxy, ssh, cloud);
    if let Some((_, words)) = seen.as_ref().filter(|(was, _)| *was == key) {
        return words.clone();
    }
    let tunnel = vike_client::attach::hub_proxy_tunnel(Some(key.0.as_path()), proxy);
    let words = vike_client::attach::hub_proxy_words(proxy, tunnel);
    *seen = Some((key, words.clone()));
    words
}

/// The host whose tunnel to raise at start, if any. PURE: a tunnel was `recorded` with its local port
/// ([`recorded_tunnel_port`]), the desktop dials through that port (`hub_proxy`, its `config.hub_proxy`), and
/// nothing answers there.
pub(crate) fn tunnel_to_raise(
    recorded: Option<(String, u16)>,
    hub_proxy: Option<std::net::SocketAddr>,
    answers: impl Fn(u16) -> bool,
) -> Option<String> {
    let (host, port) = recorded?;
    let mouth = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    (!host.is_empty() && hub_proxy == Some(mouth) && !answers(port)).then_some(host)
}

/// The door of the cloud tunnel a cloud connect recorded under `<settings>/state/`, when its port is
/// silent (`vike_client::attach::cloud_tunnel::cloud_tunnel_to_raise`): after a reboot, what to raise again.
pub(crate) fn cloud_tunnel_to_raise_in(settings_dir: &Path) -> Option<String> {
    let state = settings_dir.join(vike_paths::state_path::STATE_SUBDIR);
    let recorded = cloud_tunnel_read(&cloud_tunnel_record_path(&state));
    cloud_tunnel_to_raise(recorded, vike_client::attach::port_answers)
}

/// How long the start-up waits for a tunnel it raised to answer on `config.hub_proxy` ([`raise_tunnel_at_start`]).
const TUNNEL_ANSWER_DEADLINE: Duration = Duration::from_secs(15);

/// How often that wait asks the port.
const TUNNEL_ANSWER_POLL: Duration = Duration::from_millis(100);

/// Raise the recorded tunnels, each run on a thread of its own and shown in the Server group: the cloud tunnel when
/// its port is silent ([`cloud_tunnel_to_raise_in`]), and the ssh tunnel when `tunnel_to_raise` says so. When a tunnel
/// it raised listens on `hub_proxy` ([`proxy_to_wait_for`]), it RETURNS only once that port answers, or after
/// [`TUNNEL_ANSWER_DEADLINE`], or once the run has failed ([`tunnel_answers_by`]): the caller dials the trading channel
/// ONCE right after this (`crate::backend::observe_bridge::connect_control`, no retry), and a dial the tunnel is not
/// up for yet is refused and leaves the desktop read-only for its whole session. The observe bridge and the datahub
/// clients dial on by themselves.
pub fn raise_tunnel_at_start(settings_dir: Option<&Path>, hub_proxy: Option<std::net::SocketAddr>) {
    let Some(dir) = settings_dir else { return };
    // The local ports of the tunnels whose raise started: one run at a time, so a second raise is refused.
    let mut raised = Vec::new();
    if let Some(door) = cloud_tunnel_to_raise_in(dir) {
        tracing::info!(door, "the recorded cloud tunnel's port is silent: raising it again");
        // Its recorded port, the one its connect filed as `config.hub_proxy`, read before the raise rewrites it.
        let state = dir.join(vike_paths::state_path::STATE_SUBDIR);
        let record = cloud_tunnel_read(&cloud_tunnel_record_path(&state));
        let port = record.map_or(0, |record| record.port);
        let title = format!("raising the cloud tunnel to {door}");
        match start_link(&title, String::new(), BackendLink::Cloud(door), dir, None, false) {
            Ok(()) => raised.push(port),
            Err(e) => tracing::warn!("could not raise the cloud tunnel: {e}"),
        }
    }
    let recorded = recorded_tunnel_port(dir);
    let mouth = recorded.as_ref().map(|(_, port)| *port);
    if let Some(host) = tunnel_to_raise(recorded, hub_proxy, vike_client::attach::port_answers) {
        tracing::info!(host, "the recorded tunnel's mouth is silent: raising it again");
        let title = format!("raising the tunnel to {host}");
        let by_hand = format!("ssh {host}");
        match start_link(&title, by_hand, BackendLink::Tunnel(host.clone()), dir, None, false) {
            Ok(()) => raised.extend(mouth),
            Err(e) => tracing::warn!("could not raise the tunnel to {host}: {e}"),
        }
    }
    let Some(proxy) = proxy_to_wait_for(hub_proxy, &raised) else {
        return;
    };
    let started = std::time::Instant::now();
    let answers = || vike_client::attach::port_answers(proxy.port());
    let failed = || current().is_some_and(|run| run.ok == Some(false));
    if tunnel_answers_by(started + TUNNEL_ANSWER_DEADLINE, answers, failed) {
        tracing::info!(%proxy, waited = ?started.elapsed(), "the raised tunnel answers: dialling through it");
    } else {
        tracing::warn!(
            %proxy,
            waited = ?started.elapsed(),
            "the raised tunnel does not answer: the trading channel may stay read-only until the desktop is \
             restarted with the tunnel up"
        );
    }
}

/// **The `hub_proxy` the start-up waits on**: a loopback one that a tunnel it `raised` (their local ports) listens on.
/// A raise that was refused, or a tunnel on another port, is not waited for: nothing will answer there. PURE.
pub(crate) fn proxy_to_wait_for(
    hub_proxy: Option<std::net::SocketAddr>,
    raised: &[u16],
) -> Option<std::net::SocketAddr> {
    hub_proxy.filter(|proxy| proxy.ip().is_loopback() && raised.contains(&proxy.port()))
}

/// **Whether the tunnel answers by `deadline`**: `answers` asked at once, then every [`TUNNEL_ANSWER_POLL`], given up
/// at `deadline` or as soon as its run has `failed`. No network or run of its own: both are the caller's closures.
pub(crate) fn tunnel_answers_by(
    deadline: std::time::Instant,
    mut answers: impl FnMut() -> bool,
    mut failed: impl FnMut() -> bool,
) -> bool {
    loop {
        if answers() {
            return true;
        }
        if failed() || std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(TUNNEL_ANSWER_POLL);
    }
}

/// One run, as the Server group shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BackendLinkRun {
    /// What the run does, in words.
    pub(crate) title: String,
    /// The command a person can type into a terminal instead, shown when the run fails (empty: none).
    pub(crate) by_hand: String,
    /// Its lines, as they come (the last [`KEPT_LINES`]).
    pub(crate) lines: Vec<String>,
    /// `None` while it runs, then whether it succeeded.
    pub(crate) ok: Option<bool>,
    /// Where the desktop reconnects for this ended run, until it has: the tradehub address the run
    /// attached this PC at and filed as `config.node_addr` ([`connect_now`]'s answer).
    reconnect: Option<String>,
    /// Which run a line belongs to, so a late line of an old run lands nowhere.
    generation: u64,
}

/// The latest run: one at a time, process-wide (the start-up tunnel runs before any window). ⚠ Its
/// lines may hold an invitation (a secret): they are drawn, never logged.
static RUN: Mutex<Option<BackendLinkRun>> = Mutex::new(None);

fn with_run<T>(f: impl FnOnce(&mut Option<BackendLinkRun>) -> T) -> T {
    f(&mut lock(&RUN))
}

/// The latest run, if any.
pub(crate) fn current() -> Option<BackendLinkRun> {
    with_run(|r| r.clone())
}

/// The address to reconnect to, ONCE, after a run that attached this PC has ended: its OWN stored
/// dial address (`config.node_addr`, the tunnel's mouth or the server's own address), never an
/// assumed port. The desktop then reconnects, which reads the device key the run made out of the store.
pub(crate) fn take_reconnect() -> Option<String> {
    with_run(|r| r.as_mut().and_then(|run| run.reconnect.take()))
}

/// Run `link` IN THIS PROCESS on a thread of its own ([`connect_now`]), its words kept for the
/// screen. Refused while a run is going. `process` is who records the dial rows (`None`: none
/// rewritten); `reconnect` marks a run whose successful end reconnects to the address it stored.
///
/// An ssh connect (one with a `process`) ends, as `vike-trader backend connect` does, on the server's three hubs
/// asked through the tunnel and their ONE judge (`vike_client::attach::hub_answers::hubs_verify`), so the run's
/// verdict is that judge's: done when any hub answers (its lines say which, a tradehub that is not running
/// included), failed only when none answers or one refuses this PC's key. The start-up tunnel only raises what a
/// connect made.
pub(crate) fn start_link(
    title: &str,
    by_hand: String,
    link: BackendLink,
    settings_dir: &Path,
    process: Option<ChangeProcess>,
    reconnect: bool,
) -> Result<(), String> {
    let settings_dir = settings_dir.to_path_buf();
    start_run(title, by_hand, move |words| {
        let attached = connect_now(&link, &settings_dir, process.as_ref(), words)?;
        if let Some(attached) = attached.as_ref().filter(|_| process.is_some()) {
            attached.hubs_verify(words).map_err(|e| e.message)?;
        }
        Ok(attached.map(|attached| attached.dial).filter(|_| reconnect))
    })
}

/// Run `vike-trader backend disconnect`'s body IN THIS PROCESS (`vike_client::attach::disconnect`) on a thread of its
/// own, its words kept for the screen: the cloud tunnel stopped and the ssh tunnel closed, then the `config.hub_proxy`
/// a tunnel's connect filed removed ([`clear_hub_proxy`], recorded under `process`), the dial addresses left as they are.
/// Refused while a run is going.
pub(crate) fn start_disconnect(settings_dir: &Path, process: ChangeProcess) -> Result<(), String> {
    let settings_dir = settings_dir.to_path_buf();
    let state = settings_dir.join(vike_paths::state_path::STATE_SUBDIR);
    start_run("disconnecting", String::new(), move |words| {
        disconnect(Some(&state), None, words).map_err(|e| e.message)?;
        clear_hub_proxy(&settings_dir, &state, &process, vike_model::now_ms(), words)?;
        Ok(None)
    })
}

/// **Take back the `config.hub_proxy` a tunnel's connect filed**, so every hub this desktop dials is dialled directly
/// again, at once ([`hub_proxy_row`]): the row removed and recorded by the rule [`write_dial_rows`] records by. A
/// store with no such row is nothing to do.
fn clear_hub_proxy(
    settings_dir: &Path,
    state: &Path,
    process: &ChangeProcess,
    now_ms: i64,
    words: &Words<'_>,
) -> Result<(), String> {
    let journal = ChangeJournal::in_state_dir(state, process.clone());
    let record = |_: ChangeOutcome, change: &Change| {
        if let Err(e) = journal.append(now_ms, change) {
            (words.warn)(&format!("{HUB_PROXY_KEY}: its ledger record is not saved: {e}"));
        }
    };
    let removed = vike_client::settings_row::unset_setting_journalled(
        settings_dir,
        HUB_PROXY_KEY,
        ROW_LOCK_BUDGET,
        ChangeActor::Gui,
        record,
    )
    // The writer's own words (its ids, or "NOTHING was written. Re-run"): the refusal is recorded with the key.
    .map_err(|e| e.to_string())?;
    *lock(&HUB_PROXY_FILED) = Some(None);
    if removed.is_some() {
        (words.say)(&format!("removed {HUB_PROXY_KEY}: every hub is dialled directly again"));
    }
    Ok(())
}

/// Run `body` on a thread of its own as the latest run, its words kept for the screen; its `Ok` is where the desktop
/// reconnects once it has ended (`take_reconnect`). Refused while a run is going.
fn start_run(
    title: &str,
    by_hand: String,
    body: impl FnOnce(&Words<'_>) -> Result<Option<String>, String> + Send + 'static,
) -> Result<(), String> {
    let generation = begin(title, by_hand)?;
    std::thread::Builder::new()
        .name("ui-server-link".into())
        .spawn(move || {
            let say = |line: &str| append(generation, line.to_string());
            let words = Words { say: &say, warn: &say, inherit: false };
            match body(&words) {
                Ok(reconnect) => finish(generation, None, true, reconnect),
                Err(why) => finish(generation, Some(why), false, None),
            }
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Start `ssh <args>` in the background (the Access group's [`access_args`]), its output kept for the
/// screen. Refused while a run is going.
pub(crate) fn start_ssh(title: &str, args: Vec<String>) -> Result<(), String> {
    let generation = begin(title, format!("ssh {}", args.join(" ")))?;
    let mut command = Command::new("ssh");
    command.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_window(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let why = format!("could not start ssh: {e}. ssh comes with the system (OpenSSH)");
            finish(generation, Some(why.clone()), false, None);
            return Err(why);
        }
    };
    if let Some(out) = child.stdout.take() {
        read_lines(generation, out);
    }
    if let Some(err) = child.stderr.take() {
        read_lines(generation, err);
    }
    std::thread::Builder::new()
        .name("ui-server-link".into())
        .spawn(move || {
            let ok = child.wait().is_ok_and(|s| s.success());
            finish(generation, None, ok, None);
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Forget the latest run's output: an invitation is shown once.
pub(crate) fn forget_output() {
    with_run(|r| {
        if let Some(run) = r.as_mut().filter(|run| run.ok.is_some()) {
            run.lines.clear();
        }
    });
}

/// Open a new run, unless one is going: its generation.
fn begin(title: &str, by_hand: String) -> Result<u64, String> {
    with_run(|r| {
        if r.as_ref().is_some_and(|run| run.ok.is_none()) {
            return Err("a connection is already being made".to_string());
        }
        let generation = r.as_ref().map_or(1, |run| run.generation + 1);
        *r = Some(BackendLinkRun {
            title: title.to_string(),
            by_hand,
            generation,
            ..BackendLinkRun::default()
        });
        Ok(generation)
    })
}

/// Append `line` to run `generation` while it is the latest.
fn append(generation: u64, line: String) {
    with_run(|r| {
        if let Some(run) = r.as_mut().filter(|run| run.generation == generation) {
            run.lines.push(line);
            let over = run.lines.len().saturating_sub(KEPT_LINES);
            run.lines.drain(..over);
        }
    });
}

/// Append each line of `pipe` to run `generation`, on a thread of its own.
fn read_lines(generation: u64, pipe: impl Read + Send + 'static) {
    let _ = std::thread::Builder::new().name("ui-server-read".into()).spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            append(generation, line);
        }
    });
}

/// End run `generation`: its last line, its verdict, and where the desktop reconnects for it.
fn finish(generation: u64, line: Option<String>, ok: bool, reconnect: Option<String>) {
    with_run(|r| {
        if let Some(run) = r.as_mut().filter(|run| run.generation == generation) {
            run.lines.extend(line);
            run.ok = Some(ok);
            // Only a connect that stored its dial address has one to reconnect to; a failed run leaves
            // the desktop where it is (its bridge reads the device key afresh at every dial anyway).
            run.reconnect = reconnect;
        }
    });
}

#[path = "server_link_tests.rs"]
#[cfg(test)]
mod server_link_tests;
