//! `vike-trader backend connect|status|disconnect` — the CLIENT's side: register this box's device key,
//! raise the tunnel, record where the node is, and prove the whole chain with a real round trip.
//!
//! This is the sixth of the six manual steps [`super`] replaces, and it is the one that used to be
//! documented rather than performed: `skills/connect-to-a-node/SKILL.md` step 3 TAUGHT the ssh
//! command an operator then typed by hand, and step 4 had to explain that the store the client
//! resolves is *your* project's settings database, not the daemon's.
//!
//! # The registration and the tunnel live in `vike_client::attach`
//!
//! Steps 2 and 3 — this box's device key and its registration (`--server-project`, `--local-server`,
//! `--invitation`), the ssh tunnel (and why its flags are the flags), its record — are
//! `crates/vike-client/src/attach.rs`'s `attach`: ONE implementation that the desktop's Server group
//! runs in its own process too, so a user with only `vike-desktop` needs no `vike-trader`. This verb
//! keeps what is the CLI's: the precondition checks, the invitation read from STDIN, the dial rows
//! it writes through the journalled settings writer, the verification, and `status`. `disconnect` is
//! `crates/vike-client/src/attach/disconnect.rs`'s `disconnect`, which the desktop's Server group runs too.
//!
//! `--no-tunnel` is for a client already inside the trust boundary; it dials `<host>:<port>`
//! directly and raises nothing. The daemon's listener is loopback-only unless
//! `flags.tradehub_allow_public_bind` is set (`crates/vike-tradehub/src/server.rs`'s
//! `bind_decision`), so on a default deployment the tunnel is not a convenience — it is the only
//! route.
//!
//! # ⚠ Every local precondition is checked BEFORE anything is consumed
//!
//! The settings directory and the store's existence are settled before the tunnel is raised and
//! before stdin is read, so a refusal never costs a guest the invitation it pasted.
//!
//! # The verification is the point, not a courtesy
//!
//! A `connect` that wrote files and stopped would report success for a chain with three untested
//! links (the tunnel, the key, the node's own arming). So it finishes with a real
//! `Request::StrategyStatus` round trip under the OBSERVE scope — read-only, unable to place or
//! change anything — signed with the device key, and prints the node's identity and the key's id,
//! the id the server's `vike-trader access ls` shows beside this device.
//!
//! The datahub gets a line of its own after that ([`report_datahub`]), under the same observe
//! scope, in `connect` and in `status`. It never fails the verb: a tradehub with no datahub beside it
//! is a working attachment.

use std::io::{self, BufRead as _, IsTerminal as _};

use vike_client::attach::invitation::{DEVICE_OWNER, Invitation, held_device, parse_invitation};
use vike_client::attach::{
    DATAHUB_DIAL_KEY, DIAL_ADDRESS_KEY, HUB_PROXY_KEY, Source, Words, attach, hub_proxy_tunnel,
    hub_proxy_words,
};
use vike_client::health::{DatahubAnswer, ask_datahub};
use vike_client::resolved::hub_dial;
use vike_hub_protocol::access::DeviceKey;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::frame::HubDial;
use vike_tradehub_client::node_words::running_tiers;
use vike_tradehub_client::wire::{CoreSnapshotWire, StrategyStatusWire};
use vike_utility::errors::FailureOutcome;

use super::{Args, Context, open_store};
use crate::exit::{CliError, CommandResult};

/// Where a `connect` run's words go: this terminal, its lines on stdout and its warnings on stderr,
/// and ssh's and docker's own output straight to the terminal they inherit.
pub(super) const PRINTED: Words<'static> =
    Words { say: &print_line, warn: &print_warning, inherit: true };

fn print_line(line: &str) {
    println!("{line}");
}

fn print_warning(line: &str) {
    eprintln!("{line}");
}

/// The invitation from STDIN (never argv). A terminal gets a prompt on stderr.
fn read_invitation_from_stdin() -> CommandResult<Invitation> {
    if io::stdin().is_terminal() {
        eprint!("invitation: ");
    }
    let mut line = String::new();
    io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| CliError::failed(format!("could not read the invitation from stdin: {e}")))?;
    parse_invitation(&line).map_err(|why| {
        CliError::usage(format!(
            "{why}. `vike-trader backend connect --invitation` reads it from stdin, never the command \
             line. Nothing was sent."
        ))
    })
}

/// Run `backend connect`. The order is the module doc's: preconditions, the device key's
/// registration (when `--server-project`, `--local-server` or `--invitation` asks), tunnel, record,
/// verify.
pub(super) fn run_connect(args: &Args, ctx: &Context<'_>) -> CommandResult<()> {
    let port = args.port.unwrap_or(vike_config::config::DEFAULT_TRADEHUB_PORT);

    // 1. Local preconditions, all of them, before the network and before stdin. The settings
    // directory is asked about FIRST: with no project above the working directory the store path
    // degrades to a relative last resort, and refusing there names the real problem instead of
    // reporting a missing store in a directory nothing reads.
    if ctx.settings_dir.is_none() {
        return Err(CliError::failed(
            "no settings directory resolved, so there is no store to write and nowhere to record \
             the dial address — `cd` into the project, or name one with $VIKE_SETTINGS_DIR. \
             `vike-trader secrets path` prints what that resolved to. Nothing was done."
                .to_string(),
        ));
    }
    // The store must exist: this box's device key is a row of it. `open_store` names the cure.
    let dir = super::settings_dir(ctx);
    open_store(&dir, ctx.scope)?;
    // A guest's invitation, from stdin after every local precondition: the host is its own.
    let invitation = args.invitation.then(read_invitation_from_stdin).transpose()?;
    let host = match &invitation {
        Some(invitation) => invitation.host.as_str(),
        None => args.host.as_deref().expect("parse refuses `connect` with no host"),
    };

    // 2. and 3. This box's device key and its registration, BEFORE the tunnel (a server that will
    // not take it raises nothing here), then the tunnel and its record: `vike_client::attach`.
    let source = match (&invitation, &args.server_project, &args.local_server) {
        (Some(invitation), _, _) => Source::Invitation(invitation),
        (None, Some(project), _) => Source::Server(project),
        (None, None, Some(server)) => Source::ThisComputer(server),
        (None, None, None) => Source::Held,
    };
    let attached =
        attach(host, port, args.no_tunnel, source, &dir, ctx.state_dir, ctx.now_ms, &PRINTED)?;

    // 4. The dial addresses: where `backend status`, `report account:` and this box's datahub reads
    // look, and the node every `trade` verb and `vike-mcp` dial without `--node` (`Resolved::node_addr`).
    println!("settings:");
    for (key, value) in attached.dial_rows() {
        super::set_setting_journalled(ctx, key, &value)?;
    }
    // A direct dial after a tunnel: the tunnel's port would carry every dial to a tunnel no longer raised.
    if attached.proxy.is_none() {
        remove_hub_proxy(ctx)?;
    }

    // 5. The proof, signed with the device key, through the port this connect filed (not the one read at start).
    verify(&hub_dial(&attached.dial, attached.proxy), &attached.device)?;
    report_datahub(
        &hub_dial(&attached.datahub_dial, attached.proxy),
        Some(&device_keys(&attached.device)),
    );
    Ok(())
}

/// The datahub keys of a box that signs with its device key alone.
fn device_keys(key: &DeviceKey) -> HubKeys {
    HubKeys::of_device(key.clone())
}

/// Run `backend status` — what this box is configured to reach, and whether that answers right now.
///
/// It is deliberately a REPORT plus a live round trip rather than either alone: the configuration
/// half answers "what would the next command do", which a failed connection cannot, and the round
/// trip answers "is the tunnel actually up", which no file on disk can.
///
/// The datahub is asked whatever the node said (a dead node and a dead datahub are two answers), and
/// as in `connect` its answer never fails the verb: the exit is the node's.
pub(super) fn run_status(ctx: &Context<'_>) -> CommandResult<()> {
    for line in status_lines(ctx) {
        println!("{line}");
    }
    let device = held_device(&super::settings_dir(ctx))?;
    match &device {
        Some((key, device)) => println!("device key: {} ({DEVICE_OWNER}/{device})", key.key_id()),
        // The cure is the node half's, one wording for where the node is (`status_of_node`).
        None => println!("device key: NONE"),
    }
    let device = device.map(|(key, _)| key);
    let node = status_of_node(ctx, device.as_ref());
    report_datahub(
        &hub_dial(
            &vike_client::resolved::datahub_dial_address(None, ctx.datahub_addr),
            ctx.hub_proxy,
        ),
        device.as_ref().map(device_keys).as_ref(),
    );
    node
}

/// The node half of `status`: the round trip (with this box's device key when it holds one), or why
/// there is none to make.
fn status_of_node(ctx: &Context<'_>, device: Option<&DeviceKey>) -> CommandResult<()> {
    let Some(dial) = ctx.node_addr else {
        return Err(CliError::failed(format!(
            "no {DIAL_ADDRESS_KEY} on this box, so there is no node to ask. `vike-trader backend \
             connect <host>` records one; `--node HOST:PORT` still names one per command."
        )));
    };
    let Some(key) = device else {
        let cure = vike_hub_protocol::conn::no_device_key_cure(
            vike_hub_protocol::conn::names_this_box(dial),
        );
        return Err(CliError::failed(format!(
            "this box holds no device key, so there is nothing to sign the round trip with. {cure}"
        )));
    };
    verify(&hub_dial(dial, ctx.hub_proxy), key)
}

/// Run `backend disconnect`: `crates/vike-client/src/attach/disconnect.rs`'s `disconnect`, the ONE body the desktop's
/// Server group runs too (the cloud tunnel stopped, the ssh tunnel [`run_connect`] raised closed), its words on this
/// terminal; then the `config.hub_proxy` a connect filed is removed, so every hub is dialled directly again. The
/// dial addresses stay.
pub(super) fn run_disconnect(args: &Args, ctx: &Context<'_>) -> CommandResult<()> {
    vike_client::attach::disconnect::disconnect(ctx.state_dir, args.port, &PRINTED)?;
    remove_hub_proxy(ctx)
}

/// Remove the `config.hub_proxy` a tunnel's connect filed, journalled: a disconnect's, and a direct connect's after a
/// tunnel.
fn remove_hub_proxy(ctx: &Context<'_>) -> CommandResult<()> {
    // The row as this run booted with it: none (or no store at all) is nothing to remove.
    if ctx.hub_proxy.is_none() {
        return Ok(());
    }
    let settings = crate::cmd::settings_write::Context {
        settings_dir: ctx.settings_dir,
        state_dir: ctx.state_dir,
        now_ms: ctx.now_ms,
        surface: "vike-trader backend",
    };
    if crate::cmd::settings_write::unset_setting_journalled_if_set(&settings, HUB_PROXY_KEY)? {
        println!("removed {HUB_PROXY_KEY}: every hub is dialled directly again");
    }
    Ok(())
}

/// The configuration half of `status`, as lines. Every cell is an address, a key NAME, a provenance label or a
/// `key_id`, and no branch can reach a key value; the one read is the tunnel records `config.hub_proxy`'s port is
/// matched against (`vike_client::attach::hub_proxy_tunnel`), under `ctx.state_dir`.
fn status_lines(ctx: &Context<'_>) -> Vec<String> {
    let mut lines = vec![match ctx.node_addr {
        Some(a) => format!("dial address: {a}   ({DIAL_ADDRESS_KEY})"),
        None => format!(
            "dial address: NONE — {DIAL_ADDRESS_KEY} is unset, so this verb has no node to ask (the \
             `trade` verbs and `vike-mcp` then need --node)"
        ),
    }];
    // With no row every hub is dialled directly, and nothing more is said.
    lines.extend(ctx.hub_proxy.map(|proxy| {
        let words = hub_proxy_words(proxy, hub_proxy_tunnel(ctx.state_dir, proxy));
        format!("{words}   ({HUB_PROXY_KEY})")
    }));
    let plane = ["read", "write"];
    for (i, resolved) in [ctx.keys.observe(), ctx.keys.control()].into_iter().enumerate() {
        let name = format!("tradehub {} key", plane[i]);
        lines.push(match resolved {
            Some((key, origin)) => format!(
                "{name:<26} {}   {} plane, from the {}",
                signer_id(key),
                plane[i],
                origin.label()
            ),
            None => format!("{name:<26} absent          {} plane", plane[i]),
        });
    }
    // The control key's presence says nothing about whether the NODE admits orders — that is
    // `flags.tradehub_control` on the daemon's box, which this side cannot see. Saying so here is
    // cheaper than letting somebody conclude a resolved write key means an armed write channel.
    if ctx.keys.control().is_some() {
        lines.push(
            "⚠ a write key resolved here; whether the NODE admits orders is flags.tradehub_control \
             on the daemon's box, which this side cannot read."
                .to_string(),
        );
    }
    let dial = vike_client::resolved::datahub_dial_address(None, ctx.datahub_addr);
    let source = if ctx.datahub_addr.map(str::trim) == Some(dial.as_str()) {
        DATAHUB_DIAL_KEY.to_string()
    } else {
        format!("the default: {DATAHUB_DIAL_KEY} is unset")
    };
    lines.push(format!("datahub address: {dial}   ({source})"));
    let name = "datahub key";
    let datahub_id = ctx
        .datahub_keys
        .and_then(|keys| keys.device().map(DeviceKey::key_id).or_else(|| keys.key_id(Scope::Read)));
    lines.push(match datahub_id {
        Some(id) => format!("{name:<26} {id}   the datahub's read plane"),
        None => format!("{name:<26} absent          the datahub's read plane"),
    });
    lines
}

/// The printable id of what a dial signs with: a device key's own, or a shared key's fingerprint (the tests' seam).
fn signer_id(key: vike_hub_protocol::access::Signer<'_>) -> String {
    match key {
        vike_hub_protocol::access::Signer::Device(device) => device.key_id(),
        vike_hub_protocol::access::Signer::Shared(bytes) => {
            vike_hub_protocol::auth::key_fingerprint(bytes)
        }
    }
}

/// The round trip both `connect` and `status` finish with: one short-lived OBSERVE connection,
/// `Request::StrategyStatus` signed with this box's device key, and the node's identity printed beside
/// the key's id, the one the server's `vike-trader access ls` shows.
///
/// ⚠ The failure mapping is `crate::cmd::trade::status`' rule, applied here for the same reason it
/// exists there: **the node ANSWERED**. A key the access list refuses, a node too old for the verb and
/// a node-side refusal are all configuration facts about a REACHABLE box, so they exit on the FAILED
/// rung (`HubCallError::failure_outcome`'s `Refused`); only a socket that never got an
/// answer, and a node still starting, are the CONNECT rung a wrapper should back off and retry.
fn verify(node: &HubDial, key: &DeviceKey) -> CommandResult<()> {
    let dial = &node.target;
    match vike_tradehub_client::strategy_status(node, key) {
        Ok(status) => {
            // A second read, for what the node runs: an account with no strategy mounted has no mount row. A node that
            // does not answer it is still verified, and its mount rows speak instead.
            let frame = vike_tradehub_client::snapshot_once(node, key).ok();
            println!();
            println!("{}", verified_line(&status, frame.as_ref()));
            println!("  reached at {dial}, {} mount(s)", status.mounts.len());
            println!(
                "  device key id {} — the server's `vike-trader access ls` shows it beside this device",
                key.key_id()
            );
            Ok(())
        }
        Err(e) => Err(match (&e, e.failure_outcome()) {
            (HubCallError::AccessDenied(_), _) => CliError::failed(format!(
                "the node at {dial} refused this device: {e}\nThis box presented its device key id \
                 {}. The server's access list does not admit it (never registered, or revoked): \
                 `vike-trader backend connect HOST --server-project DIR` registers it, or its owner \
                 sends a new invitation.",
                key.key_id()
            )),
            (_, FailureOutcome::Refused) => {
                CliError::failed(format!("the node at {dial} answered, but not with a status: {e}"))
            }
            (_, FailureOutcome::NotNow) => CliError::connect(format!(
                "the node at {dial} answered, but not yet: {e}\nAsk again shortly."
            )),
            _ => CliError::connect(format!(
                "cannot reach a node at {dial}: {e}\nThe tunnel may be up while the daemon is not, \
                 or the daemon may have no node server at all — `config.tradehub_addr` unset is a \
                 daemon that trades headless with no network surface."
            )),
        }),
    }
}

/// The line that says which node answered and what it runs. PURE, so its words are pinned without a node.
fn verified_line(status: &StrategyStatusWire, frame: Option<&CoreSnapshotWire>) -> String {
    let id = &status.identity;
    let runs = running_tiers(frame, &status.mounts);
    format!("verified: node {} — {runs} — build {}", id.name, id.build)
}

/// The datahub half of the proof: the read `trade health`'s gatewayhub row makes, under this box's
/// device key, and one line about it. Never a failure of the verb: see the module doc.
pub(super) fn report_datahub(datahub: &HubDial, keys: Option<&HubKeys>) {
    let dial = &datahub.target;
    match ask_datahub(datahub, keys).answer {
        DatahubAnswer::Said(_) | DatahubAnswer::TooOld => println!("datahub reached at {dial}"),
        DatahubAnswer::Refused(why) => println!("⚠ the datahub at {dial} refused this box: {why}"),
        DatahubAnswer::NoAnswer(why) => println!(
            "⚠ no datahub answered at {dial}: {why}. `data` reads and `trade health`'s gatewayhub \
             row wait for one; the node is judged apart from it."
        ),
    }
}

#[cfg(test)]
mod tests {
    use vike_config::SettingsSection;

    use super::*;
    use vike_client::hubkeys::KeyOrigin;
    use vike_tradehub_client::wire::{HubIdentityWire, MountViewWire, VenueBlockWire};

    /// The proof line says what runs, from the frame when there is one and off the mount rows when not; never from
    /// `flags.tradehub_live`.
    #[test]
    fn the_verified_line_says_what_runs_and_not_the_switch() {
        let identity = HubIdentityWire {
            name: "node-a".to_string(),
            strategy: "".into(),
            params: String::new(),
            live: false,
            build: "vike-tradehub 0.1.0".into(),
            advertise_addr: String::new(),
            priced_venues: None,
        };
        let mount: MountViewWire = serde_json::from_value(serde_json::json!({
            "strategy": "s", "params": "", "live": true, "tier": "demo",
        }))
        .expect("a mount row");
        let status =
            StrategyStatusWire { identity, effective_params: String::new(), mounts: vec![mount] };
        assert_eq!(
            verified_line(&status, None),
            "verified: node node-a — demo — build vike-tradehub 0.1.0"
        );
        let block: VenueBlockWire = serde_json::from_value(serde_json::json!({
            "venue": "bybit", "balance": 0.0, "realized_pnl": 0.0, "commissions_paid": 0.0,
            "funding_paid": 0.0, "equity": 0.0, "unrealized": 0.0, "missing_prices": 0,
            "margin_used": 0.0, "free_buying_power": 0.0, "positions": [], "trading_state": "Active",
            "route_key": "bybit", "tier": "live",
        }))
        .expect("a venue block");
        let mut frame = CoreSnapshotWire::empty();
        frame.sequence = 1;
        frame.venues = vec![block];
        assert_eq!(
            verified_line(&status, Some(&frame)),
            "verified: node node-a — LIVE — build vike-tradehub 0.1.0",
            "the frame's engines outrank the mount rows"
        );
    }

    /// The dial key is the dotted spelling `vike_config::set_setting` takes, and it is a real
    /// settings key rather than a name invented here — a mismatch would fail at run time on a
    /// command that had already raised a tunnel and written credentials.
    #[test]
    fn the_dial_key_is_a_real_config_setting() {
        assert_eq!(DIAL_ADDRESS_KEY.split('.').next(), Some(SettingsSection::Config.section()));
        let keys = vike_config::provenance::setting_keys();
        assert!(
            keys.iter().any(|k| k.key == DIAL_ADDRESS_KEY),
            "{DIAL_ADDRESS_KEY} is not a setting"
        );
        assert!(keys.iter().any(|k| k.key == DATAHUB_DIAL_KEY), "{DATAHUB_DIAL_KEY} is not one");
    }

    /// `status`'s configuration half names the dial key in BOTH states, prints a `key_id` for a
    /// resolved key and the word `absent` for one that did not resolve — and never a key.
    #[test]
    fn status_lines_report_both_planes_without_a_key() {
        use std::collections::HashMap;
        use vike_client::hubkeys::resolve;

        let store: HashMap<String, String> =
            [(vike_client::hubkeys::OBSERVE_KEY_ENV.to_string(), "SUPER-SECRET-OBS".to_string())]
                .into_iter()
                .collect();
        let keys = resolve(&store, None);
        let ctx = Context {
            settings_dir: None,
            settings_dir_override: None,
            state_dir: None,
            node_addr: Some("127.0.0.1:17879"),
            keys: &keys,
            // `status` does not reach this one — it is `ping`'s, and a second context type to omit
            // an unread field would be more to keep in step than it saves (the `datahub` dispatch
            // arm already argues that for `keys`).
            backtest_addr: None,
            datahub_addr: None,
            datahub_keys: None,
            hub_proxy: None,
            scope: vike_secrets::CredentialScope::Full,
            now_ms: 0,
        };
        let text = status_lines(&ctx).join("\n");
        assert!(text.contains("127.0.0.1:17879") && text.contains(DIAL_ADDRESS_KEY), "{text}");
        assert!(text.contains(&super::super::key_id("SUPER-SECRET-OBS")), "{text}");
        assert!(!text.contains("SUPER-SECRET-OBS"), "a key leaked into status:\n{text}");
        assert!(text.contains("absent"), "the un-resolved plane must say so: {text}");
        assert!(!text.contains("write key resolved here"), "no control key exists here: {text}");

        // …and with NO dial address the line says what is missing rather than printing nothing.
        let none = Context { node_addr: None, ..ctx };
        assert!(status_lines(&none)[0].contains("--node"), "{:?}", status_lines(&none));
    }

    /// **With no device key, the node half refuses before any dial with the hub protocol's ONE cure for
    /// where the node is**: this box's own hubs (`mint-missing`) on loopback, another server's
    /// (`backend connect`) for a node dialled directly, never a server verb sent to a laptop.
    #[test]
    fn status_of_node_without_a_device_key_gives_the_shared_cure_for_where_the_node_is() {
        use vike_hub_protocol::conn::no_device_key_cure;
        let keys = vike_client::hubkeys::HubKeyring::default();
        let at = |node| Context {
            settings_dir: None,
            settings_dir_override: None,
            state_dir: None,
            node_addr: Some(node),
            keys: &keys,
            backtest_addr: None,
            datahub_addr: None,
            datahub_keys: None,
            hub_proxy: None,
            scope: vike_secrets::CredentialScope::Full,
            now_ms: 0,
        };
        let said = |node| status_of_node(&at(node), None).unwrap_err().message;
        let local = said("127.0.0.1:1");
        assert!(local.contains(no_device_key_cure(true)), "{local}");
        let remote = said("the CI box.lan:9301");
        assert!(remote.contains(no_device_key_cure(false)), "{remote}");
        assert!(!remote.contains("mint-missing"), "{remote}");
    }

    /// `status` names the datahub this box would dial, whose address it is and which observe key it
    /// holds: the row's address or the stated default, and a key's id, never the key.
    #[test]
    fn status_lines_report_the_datahub_address_and_key_without_the_key() {
        use std::collections::HashMap;
        use vike_client::hubkeys::resolve;

        let keys = resolve(&HashMap::new(), None);
        let datahub = HubKeys::new(b"SUPER-SECRET-DATAHUB".to_vec(), Vec::new());
        let ctx = Context {
            settings_dir: None,
            settings_dir_override: None,
            state_dir: None,
            node_addr: None,
            keys: &keys,
            backtest_addr: None,
            datahub_addr: None,
            datahub_keys: None,
            hub_proxy: None,
            scope: vike_secrets::CredentialScope::Full,
            now_ms: 0,
        };
        let text = status_lines(&ctx).join("\n");
        assert!(text.contains(vike_config::DEFAULT_DATAHUB_ADDRESS), "{text}");
        assert!(text.contains(&format!("the default: {DATAHUB_DIAL_KEY} is unset")), "{text}");
        let line = |text: &str, needle: &str| {
            text.lines().find(|l| l.contains(needle)).unwrap_or_default().to_string()
        };
        assert!(line(&text, "datahub key").contains("absent"), "{text}");

        let aimed =
            Context { datahub_addr: Some("<host>:7878"), datahub_keys: Some(&datahub), ..ctx };
        let text = status_lines(&aimed).join("\n");
        assert!(text.contains(&format!("<host>:7878   ({DATAHUB_DIAL_KEY})")), "{text}");
        let id = datahub.key_id(Scope::Read).expect("an observe key has an id");
        assert!(line(&text, "datahub key").contains(&id), "{text}");
        assert!(!text.contains("SUPER-SECRET-DATAHUB"), "a key leaked into status:\n{text}");
    }

    /// Through the ssh tunnel `status` says, right under the node's address, that the server is reached over ssh on the
    /// port the tunnel's record names (a host whose `~/.ssh/config` says `Port 2222`) and every hub through ONE port on
    /// this computer (decision 0342), with the row's name; with no `config.hub_proxy` it says nothing of a tunnel.
    #[test]
    fn status_lines_say_the_ssh_server_port_and_the_local_port_only_when_the_row_is_set() {
        let keys = vike_client::hubkeys::HubKeyring::default();
        let state = tempfile::tempdir().expect("a temp dir");
        let quiet = |_: &str| {};
        let words = Words { say: &quiet, warn: &quiet, inherit: false };
        let (host, port, local) = ("user@the CI box", 7879, 7877);
        vike_client::attach::record_tunnel(
            Some(state.path()),
            host,
            port,
            local,
            Some(2222),
            0,
            &words,
        );
        let ctx = Context {
            settings_dir: None,
            settings_dir_override: None,
            state_dir: Some(state.path()),
            node_addr: Some("localhost:17879"),
            keys: &keys,
            backtest_addr: None,
            datahub_addr: None,
            datahub_keys: None,
            hub_proxy: Some(vike_client::attach::tunnel_proxy(7877)),
            scope: vike_secrets::CredentialScope::Full,
            now_ms: 0,
        };
        assert_eq!(
            status_lines(&ctx)[1],
            "connected over ssh (server port 2222), local port 7877   (config.hub_proxy)"
        );
        let direct = Context { hub_proxy: None, ..ctx };
        let text = status_lines(&direct).join("\n");
        assert!(!text.contains("local port") && !text.contains(HUB_PROXY_KEY), "{text}");
    }

    /// The `KeyOrigin` label reaches the report, so an operator debugging a rejected handshake can
    /// see WHERE the key answered from without echoing anything.
    #[test]
    fn status_names_where_each_key_came_from() {
        use std::collections::HashMap;
        use vike_client::hubkeys::resolve;

        let store: HashMap<String, String> =
            [(vike_client::hubkeys::CONTROL_KEY_ENV.to_string(), "ctl".to_string())]
                .into_iter()
                .collect();
        let keys = resolve(&store, None);
        let ctx = Context {
            settings_dir: None,
            settings_dir_override: None,
            state_dir: None,
            node_addr: None,
            keys: &keys,
            backtest_addr: None,
            datahub_addr: None,
            datahub_keys: None,
            hub_proxy: None,
            scope: vike_secrets::CredentialScope::Full,
            now_ms: 0,
        };
        let text = status_lines(&ctx).join("\n");
        assert!(text.contains(KeyOrigin::Store.label()), "{text}");
        assert!(text.contains("write key resolved here"), "{text}");
    }
}
