//! The ready banner: its paper-vs-live mode string and sentinels, and the node identity it carries.

use super::mount_rows::{MountViewWireSeed, wire_mount_rows};
use super::settings::credential_store_health;
use vike_model::accounts::account_keys::AccountNamed;

/// What the ready banner's `venue=` renders when the LIVE gate is on and the mount armed NOTHING —
/// an empty credential store, or a store holding no key for any wired venue.
///
/// It is a SENTINEL in a field whose other values are venue ids, so it must not be one: `main`'s
/// `banner_sentinel_is_not_a_venue_id` pins it against `vike_model::VENUES` (the roster is derived
/// from the `crates/bridges/*` tree, so a future bridge named `none` reddens that test rather than
/// silently making this line ambiguous).
///
/// ⚠ It is not `PAPER`. The gate being ON is an operator-visible fact independent of what armed:
/// the venue FEEDS are live, the `[[mounts]]` strategies are quoting against real prices, the B11
/// live-account locks are held, and one credential appearing in the store arms real exec on the
/// next start with no config change. Collapsing that to `PAPER` would hide the arm; rendering an
/// empty `LIVE (venue=)` would read as a truncated line rather than as a statement.
pub(super) const NO_VENUE_ARMED: &str = "none";

/// What an EMPTY node (`super::empty_node`: a settings database with no ACTIVE daemon profile) is called, in the
/// two places an operator reads it: its ready banner's `mode` leads with it (a PREFIX, as
/// [`STORE_UNREADABLE_BANNER`] is, so the `PAPER` / `LIVE (venue=…)` grammar stays at the end), and its identity
/// block is NAMED it, which is what the GUI's daemon label and `vike-trader trade health`'s `build` row print. Blanks
/// keep it from ever being a profile's name.
pub(super) const NO_DAEMON_PROFILE: &str = "NO DAEMON PROFILE";

/// What the ready banner leads with when the credential store EXISTS and could not be OPENED.
///
/// ⚠ **It is a PREFIX, never a replacement, and both halves are load-bearing.** The suffix keeps
/// the existing `PAPER` / `LIVE (venue=…)` grammar verbatim, so every operator grep, every runbook
/// and `crates/vike-tradehub/tests/daemon_spawn/sigterm_stop.rs`'s exact-string check keep working — the banner
/// still answers paper-vs-live, which is its job. The prefix is what the banner did NOT say: an
/// empty credential map reaches the mount as *no credentials*, the live gate drops every venue to
/// paper, nothing fails, and the line an operator greps came back `LIVE (venue=none)` — which
/// `deploy/vike-tradehub.service`'s own header documents as a legitimate answer ("gate on,
/// nothing armed"). This is the one fact that tells those two boxes apart at the place the operator
/// is already looking.
///
/// UPPERCASE and leading because it is competing with a line that reads as normal. The reason and
/// the repair are NOT in here — a banner is one line and this one is already the widest field in
/// it; they are in the `tracing::error!` [`credential_store_health`] drives, and, for the commonest
/// cause, in `vike_secrets::StoreErrorKind::ReadOnlyRollback`'s own message.
pub(super) const STORE_UNREADABLE_BANNER: &str = "CREDENTIAL STORE UNREADABLE";

/// The ready banner's `"mode"` — the string `docs/ops/tradehub-the CI box.md` and
/// `deploy/vike-tradehub.service` both name as the ONE authority on paper-vs-live, and which
/// operators grep for (`grep '"kind":"ready"'`).
///
/// ⚠ **It is a function of the ARMING RECORD, and the profile's mount set is not a parameter.**
/// That signature is the fix. The string used to be built from the daemon's `mount_venues` — the
/// DISTINCT venues the profile mounts a strategy on — which answers a different question and is
/// neither a subset nor a superset of what armed: `vike_tradehub_core::assemble_runtime` calls
/// `vike_tradehub_core::make_engine_with_legs` straight-line for every `wired_markets` row and arms a real
/// exec client wherever the credential store answers, so the armed set is decided by the STORE,
/// not by the profile. MEASURED on the CI box, one startup of the shipped daemon, two lines apart:
///
/// ```text
/// live_venues={"hyperliquid","deribit","okx","bybit","alpaca","aster","binance","ig","oanda"}
/// {"kind":"ready","mode":"LIVE (venue=bybit)"}
/// ```
///
/// Nine live authenticated exec sessions; the banner named the one venue the profile mounted.
///
/// `venues` is `vike_tradehub_core::assemble_runtime`'s own `live_venues` — a venue is in it exactly when
/// `make_engine_with_legs` constructed a REAL `ExecutionClient` for it, so the set excludes a venue
/// with no credentials, a `data_only = true` venue whose keys [`crate::venue_arming::withhold_data_only_credentials`] took
/// away, a ctrader/ibkr venue whose synchronous connect failed and demoted it, and polymarket's
/// recon-only fallback. Sorted before rendering: a `HashSet` iterates in an order that changes
/// between runs of the same binary, and an operator diffing two startups must not read a
/// reordering as a change.
///
/// ⚠ **`health` is the THIRD state, and it is not paper-vs-live.** An unreadable credential store
/// produces the same EMPTY map an unconfigured box produces, so the mount arms nothing and this
/// function would otherwise render `LIVE (venue=none)` — the exact string a correctly-unarmed box
/// prints. [`STORE_UNREADABLE_BANNER`] carries that argument; the rendering is a PREFIX so the
/// paper-vs-live half stays byte-identical in both arms.
pub(super) fn ready_mode_line(
    live: bool,
    venues: &std::collections::HashSet<vike_model::accounts::account_keys::AccountRef>,
    health: &vike_secrets::credentials::StoreHealth,
) -> String {
    let mode = if live {
        let mut armed: Vec<String> =
            venues.iter().map(vike_model::accounts::account_keys::AccountRef::word).collect();
        armed.sort_unstable();
        let named = if armed.is_empty() { NO_VENUE_ARMED.to_string() } else { armed.join("+") };
        format!("LIVE (venue={named})")
    } else {
        // ⚠ UNCHANGED, and deliberately not routed through the `venue=` rendering above. A PAPER
        // daemon builds no live client by any path, so there is no set to name and nothing an
        // operator's existing `grep PAPER` should have to learn.
        "PAPER".to_string()
    };
    if health.is_readable() {
        // The ABSENT store is this arm — `StoreHealth::Readable` covers `Source::None`, because an
        // empty map from a box with no store is a real measurement of a real answer. So an
        // unconfigured daemon's banner is byte-for-byte what it was before this parameter existed.
        return mode;
    }
    // ...and the PAPER arm is prefixed too, deliberately. The gate being off does not make an
    // unreadable store harmless: the same store supplies the alert webhook targets, so a paper
    // daemon with this fault is silently running without the surface that would have told anyone
    // about it.
    format!("{STORE_UNREADABLE_BANNER} — {mode}")
}

/// The ready banner's `mode` with a PRICE FEED outage in front of it, or `mode` unchanged when the feeds are
/// not what waits (`why` is the late-arm plan's `feeds_why`).
///
/// ⚠ A PREFIX, never a replacement, for the reason [`STORE_UNREADABLE_BANNER`] is one: the `PAPER` /
/// `LIVE (venue=...)` grammar every grep and runbook reads stays verbatim at the end. A start with no
/// strategy-lane key (or an away datahub) is UP and prints a ready banner, a paper mount gets no prices, and
/// nothing exits or pages; the one line an operator is already looking at must say so, in the words the error
/// line carries (`PRICE FEEDS UNAVAILABLE`), with the cause that tells them what to do ("no strategy-lane key":
/// mint it, the process notices at its next poll).
pub(super) fn feeds_unavailable_mode(
    mode: String,
    why: Option<&crate::feeds::FeedsDown>,
) -> String {
    match why {
        None => mode,
        Some(why) => format!(
            "{}: {} — {mode}",
            crate::feed_gate::PRICE_FEEDS_UNAVAILABLE,
            crate::feeds::short_cause(why)
        ),
    }
}

/// What the ready banner leads with when strategy mounts start HALTED on accounts that do not run
/// ([`halted_mounts_mode`]).
pub(super) const MOUNTS_HALTED: &str = "STRATEGY MOUNT(S) HALTED: account not running";

/// The ready banner's `mode` with the mounts that start HALTED in front of it, or `mode` unchanged when every mount's
/// account runs. `mounts` are the completed wire rows, `not_running` the node's NOT RUNNING list.
///
/// ⚠ A PREFIX, for the reason [`STORE_UNREADABLE_BANNER`] is one. A mount whose account did not start no longer
/// refuses the node (decision 0305's ruling 3, where it used to exit 78 and page once): the node starts, the mount
/// hears `Halted` and every order it sends is refused, so a box whose every account is broken would otherwise print a
/// green `LIVE (venue=none)`. The count and the accounts lead (`2 STRATEGY MOUNT(S) HALTED: account not running
/// (bybit, fxcm) — LIVE (venue=none)`); why each does not run is on its `ARMING:` line and `vike-trader trade health`.
pub(super) fn halted_mounts_mode(
    mode: String,
    mounts: &[vike_tradehub_client::wire::MountViewWire],
    not_running: &[vike_execution::ArmingNotRunningView],
) -> String {
    // A NOT RUNNING row of the mount's account, compared as typed keys: a known key by the row's own reading of its
    // account (`ArmingNotRunningView::account_key`, which reads a venue with no bridge too), any other as named.
    let names = |nr: &vike_execution::ArmingNotRunningView, key: &AccountNamed| match key {
        AccountNamed::Known(key) => nr.account_key() == Some(*key),
        unknown => nr.account == *unknown,
    };
    let halted: Vec<&vike_tradehub_client::wire::MountViewWire> = mounts
        .iter()
        .filter(|m| {
            m.route_key.as_ref().is_some_and(|key| not_running.iter().any(|nr| names(nr, key)))
        })
        .collect();
    if halted.is_empty() {
        return mode;
    }
    let mut keys: Vec<String> = Vec::new();
    for key in halted.iter().filter_map(|m| m.route_key.as_ref()) {
        let word = key.word();
        if !keys.contains(&word) {
            keys.push(word);
        }
    }
    format!("{} {MOUNTS_HALTED} ({}) — {mode}", halted.len(), keys.join(", "))
}

/// **Startup phase — the ready banner's `mode` and the completed wire rows**, both rendered from
/// the mount's ARMING RECORD (`live_venues`) so the two reports cannot disagree about one startup.
pub(super) fn ready_banner(
    live: bool,
    live_venues: &std::collections::HashSet<vike_model::accounts::account_keys::AccountRef>,
    wire_mount_seeds: Vec<MountViewWireSeed>,
) -> (String, Vec<vike_tradehub_client::wire::MountViewWire>) {
    // ⚠ THE PAPER-VS-LIVE BANNER, and it names the set that is ACTUALLY ARMED — never the set the
    // profile mounts. See the `mount_venues` comment far above for the measured the CI box startup this
    // replaces: nine armed venues under a banner reading `LIVE (venue=bybit)`, because the string
    // was built from the profile. `live_venues` is `assemble_runtime`'s own record, so the banner can no
    // longer disagree with the mount that produced it.
    //
    // SORTED, because a `HashSet` iterates in an order that changes between runs of the same
    // binary — an operator diffing two startups must not see a reordering and read it as a change.
    //
    // The PAPER arm is untouched: the string is still exactly `"PAPER"`.
    //
    // The rendering itself is [`ready_mode_line`] — a pure function of exactly these two values, so
    // that what the banner says can be TESTED rather than read off this call site, and so that the
    // profile's mount set is not merely unused here but structurally out of reach of the renderer.
    // ⚠ ...and the THIRD state the banner has to be able to say: the credential store EXISTS and
    // would not OPEN. That produces the same EMPTY map an unconfigured box produces, so every
    // venue drops to paper, the mount's arming record is empty, NOTHING FAILS — `Restart=on-failure`
    // never fires and `OnFailure=vike-notify@` never pages — and this line used to print
    // `LIVE (venue=none)`, the exact string a correctly-unarmed box prints. See
    // [`credential_store_health`] for why this daemon announces the fault rather than refusing to
    // start, argued against `docs/decisions/0013-degrade-vs-refuse.md`.
    //
    // The read itself is the one `vike_boot::boot` already performed through
    // [`workspace_credentials`] at startup; this is its memoized verdict, not a second open.
    let store_health = credential_store_health();
    if let vike_secrets::credentials::StoreHealth::Unreadable(why) = store_health {
        // `StoreReadError`'s own Display — a path and a reason, never file contents (its doc says
        // so), and for a killed writer's rollback journal it is
        // `vike_secrets::StoreErrorKind::ReadOnlyRollback`'s message, which names the repair itself.
        tracing::error!(
            reason = %why,
            "THE CREDENTIAL STORE IS PRESENT AND UNREADABLE — this daemon is running with NO \
             credentials, so NO ACCOUNT IS RUNNING and no order can reach a venue. This is NOT \
             the absent-credential gate: an unreadable store and an unconfigured box must never \
             look the same to an operator. ⚠ THE DAEMON CANNOT REPAIR THIS ITSELF — it opens the \
             store read-only, and a read-only open may not replay a journal, so a restart \
             meets the identical state. Repair it from an OPERATOR SHELL, where the \
             directory is writable: run any `vike-trader secrets` command (`vike-trader secrets ls` is \
             enough — opening the store read-write is what replays a rollback journal a killed \
             writer left behind), fix what the reason above names, then restart this daemon. The \
             ready banner below leads with the same finding"
        );
    }

    let mode = ready_mode_line(live, live_venues, store_health);

    // ...and the SAME arming record decides each wire row's `live` — ONE value feeding both
    // reports, so the banner and the `StrategyStatus` verb cannot disagree about one startup.
    let wire_mounts = wire_mount_rows(wire_mount_seeds, live_venues);
    (mode, wire_mounts)
}

/// **Startup phase — WHO this daemon is**, stamped into every published frame (split-plane B3):
/// the identity block, with this box's address resolved and announced.
pub(super) fn node_identity(
    settings: &vike_config::Settings,
    active_daemon: &Option<String>,
    strategy_name: &str,
    strategy_params: &str,
    live: bool,
) -> vike_tradehub_client::wire::HubIdentityWire {
    // WHICH BOX this daemon is running on, resolved ONCE here and stamped into the identity block
    // below. ⚠ This is the ONE identity fact the client cannot derive: both listeners bind
    // loopback, so a thin client reaches them through an SSH tunnel and its own socket address is
    // always the tunnel mouth — every client on every box reads `127.0.0.1:7879` whichever daemon
    // it is attached to. `crate::self_address` argues the whole discovery: a configured
    // `tradehub_advertise_addr` wins, else the source address the kernel's own routing table names
    // for an off-box destination (a route LOOKUP — no packet leaves this machine and nothing is
    // contacted), else an empty string, which a client renders as "the daemon said nothing" and
    // never as an address.
    //
    // It is resolved into a local rather than inlined below because it is the one part of that
    // block that is not already-resolved — the literal keeps the wiring-only rule.
    let advertise_addr = crate::self_address::advertise_addr(
        settings.config.tradehub_advertise_addr.as_deref(),
        settings.config.tradehub_addr.as_deref(),
    );
    // WHO this daemon is, stamped into every published frame (split-plane B3) so an observer
    // holding several backends can label them and tell paper from live. A struct literal over
    // already-resolved locals — no new reads, no logic (the wiring-only rule).
    let identity = vike_tradehub_client::wire::HubIdentityWire {
        // ⚠ 0086: the identity name is the ACTIVE DAEMON ROW's name — the same name a `config profile
        // create daemon`/`config profile activate daemon` call gave it — never a `--config` file's stem, which this
        // binary no longer reads at all. No row is the EMPTY node (`super::empty_node`), named so:
        // the GUI's daemon label and `trade health`'s `build` row then say why nothing runs.
        name: active_daemon.clone().unwrap_or_else(|| NO_DAEMON_PROFILE.to_string()),
        strategy: vike_marketdata::Symbol::new(strategy_name),
        params: strategy_params.to_string(),
        live,
        build: vike_marketdata::Symbol::new(&vike_buildinfo::summary()),
        advertise_addr,
        priced_venues: None,
    };
    // Say out loud which box this daemon decided it is, and whether the operator told it or the
    // kernel did. An EMPTY answer is the one an operator has to be able to act on — it is what a
    // client renders as "nothing was said" — so it is logged as a WARNING naming the key that
    // fixes it, rather than passing in silence like a successful lookup.
    if identity.advertise_addr.is_empty() {
        tracing::warn!(
            "this daemon could not determine its own address (no route to name a source address \
             from, e.g. a loopback-only container) — an observing client will be told nothing \
             about which box this is. `vike-trader config set config.tradehub_advertise_addr <addr>` \
             to name it."
        );
    } else {
        tracing::info!(
            advertise_addr = %identity.advertise_addr,
            source = if settings.config.tradehub_advertise_addr.is_some() {
                "config.tradehub_advertise_addr"
            } else {
                "discovered from this box's routing table"
            },
            "reporting this box's address to observing clients"
        );
    }
    identity
}
