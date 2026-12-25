//! The PAPER arm's phases before its mount: venues, wire seeds, `data_only` refusal, banner.

use crate::MountResolved;
use crate::venue_backend::gateway::trade_lease_registry::rows_state_cash;
use vike_model::accounts::account_keys::AccountLabel;
use vike_tradehub_core::MountPlacement;

use super::mount_rows::{MountViewWireSeed, mounts_wire_params};

/// The DISTINCT venues across the mount set, in mount order — see the comment at [`run`]'s call
/// for why this vec is a log line and never the lock claims. The live start's setup refusal reads it too
/// (`super::live_runtime`'s `refuse_a_box_without_the_gatewayhub_key`): the price gate holds the accounts of exactly
/// these venues.
pub(super) fn distinct_mount_venues(resolved: &[MountResolved]) -> Vec<String> {
    let mut mount_venues: Vec<String> = Vec::new();
    for m in resolved {
        if !mount_venues.iter().any(|v| v == m.spec.venue.word()) {
            mount_venues.push(m.spec.venue.word().to_string());
        }
    }
    mount_venues
}

/// One [`MountViewWireSeed`] per resolved mount — the half of each `StrategyStatus` wire row that
/// exists BEFORE the mount runs. [`ready_banner`] completes them into rows once the arming record
/// does.
pub(super) fn wire_mount_seeds_for(
    resolved: &[MountResolved],
    multi: bool,
    strategy_name: &str,
    strategy_params: &str,
) -> Vec<MountViewWireSeed> {
    resolved
        .iter()
        .map(|m| MountViewWireSeed {
            // A `[[mounts]]` daemon publishes one SELF-ADDRESSED row per mount (the `params`
            // string opens with the mount's own venue/symbol/interval — the OLD route to a
            // mount's key, kept for the human-readable line now that the row struct carries the
            // structured fields; see `mounts_wire_params`); a single-mount daemon's one row
            // carries the identity block's own two strings — byte-identical to the row
            // `server.rs`'s `Request::StrategyStatus` arm used to DERIVE from the identity when
            // this daemon published no rows at all. Only that row's `live` changes, and it
            // changes from a lie to a fact.
            strategy: if multi {
                m.row.strategy_name().to_string()
            } else {
                strategy_name.to_string()
            },
            params: if multi { mounts_wire_params(m) } else { strategy_params.to_string() },
            venue: m.spec.venue.word().to_string(),
            account: m.spec.account.unwrap_or(AccountLabel::Default),
            asset_class: m.row.asset_class.clone(),
            // The id the core gives this mount: the same function over the same spec fields the mount builders hand it.
            mount_id: vike_model::mount_id_with(
                m.spec.controller_id.as_deref(),
                m.spec.venue.word(),
                &m.spec.symbol,
                m.spec.interval.word().as_str(),
            ),
            order_client_id_code: m.spec.order_client_id_code,
        })
        .collect()
}

/// **Paper-mount phase — `flags.tradehub_live` is OFF, and that is a STOP, not a demotion**
/// (decision 0156 item 4). Every `demo`/`live` account is NOT RUNNING with that switch as its
/// reason (`vike_model::ArmingBlock::LiveSwitchOff`). A strategy mount on one — or on an account the
/// table does not run at all (no row, none active, two active tiers), or naming one in a leg — STARTS
/// HALTED on that account's placeholder, as the live arm's does (decision 0305's ruling 3,
/// `crates/vike-tradehub-core/src/node/accounts.rs`'s `unstarted_mount_accounts`): it hears why, every
/// order it sends there is refused before the mint, and the paper simulator never stands in for its
/// account. Each such account is said once at `error`, the cure first.
///
/// It returns every account that does not run here: the ones the switch stops over the wired venues
/// (`vike_tradehub_core::stopped_by_the_live_switch`) and each mount's or leg's account the table does
/// not run, with its block. The node publishes them so a client says WHY each does not run, and the
/// paper core waits on them (`vike_tradehub_core::StrategyCorePaperConfig::not_running`). Reads the
/// `account` table ALONE — through the boot's credential-store handle, as the live arm does — and
/// no credential. `settings_unread` is `vike_config::Settings::store_refusal`: the switch is off because the
/// settings did not read, and the log says so instead of naming the switch.
///
/// A `paper` account whose row states `account.margin_mode = 'Cash'` (decision 0338) is a CASH account here as on
/// the live node: it is listed in [`PaperArmAccounts::cash`], so its paper book books every symbol `Cash` and the
/// core refuses a short and an over-cash buy; and when a mount trades a perpetual or a dated future on it, it does not
/// run (`vike_model::ArmingBlock::CashAccountDerivative`, the live mount's refusal), said once at `error`. Each paper
/// account runs a book of its own (`vike_tradehub_core::build_paper_multi_strategy_core_with`), so a cash account
/// beside a margin one of its venue, and a waiting DEFAULT account beside a paper book of its venue, both start.
pub(super) fn paper_arm_accounts(
    resolved: &[MountResolved],
    accounts: vike_secrets::account_directory::AccountDirectory,
    settings_unread: Option<&str>,
) -> PaperArmAccounts {
    let policy = vike_tradehub_core::AdapterPolicy {
        accounts,
        ..vike_tradehub_core::AdapterPolicy::default()
    };
    let venues: Vec<&str> =
        vike_tradehub_core::wired_markets().iter().map(|m| m.venue.word()).collect();
    let mut not_running: Vec<vike_execution::ArmingNotRunningView> =
        vike_tradehub_core::stopped_by_the_live_switch(&venues, &policy)
            .iter()
            .map(vike_tradehub_core::ArmingNotRunning::view)
            .collect();
    // Every account a mount trades, its own and each leg's it names, in mount order.
    let mut routes: Vec<(String, Option<AccountLabel>)> = Vec::new();
    for m in resolved {
        routes.push((m.spec.venue.word().to_string(), m.spec.account));
        for leg in m.spec.legs.iter().filter(|l| l.names_an_account()) {
            let venue = leg.venue.unwrap_or(m.spec.venue);
            routes.push((venue.word().to_string(), leg.account));
        }
    }
    let mut halted: Vec<vike_model::accounts::account_keys::AccountRef> = Vec::new();
    let mut cash: Vec<vike_model::accounts::account_keys::AccountRef> = Vec::new();
    for (venue, account) in routes {
        let label = account.unwrap_or_default();
        // The mount's venue word read once: a word no build knows names no account (the profile refuses its mount).
        let Some(key) = crate::server::symbol_admission::account_of(&venue, label) else {
            continue;
        };
        let tier =
            vike_config::account_arming::account_tier(Some(&policy.accounts), &venue, &label);
        if matches!(tier, Ok(vike_model::AccountTier::Paper)) {
            if !cash.contains(&key) && rows_state_cash(&policy.accounts, key) {
                cash.push(key);
            }
            continue;
        }
        if halted.contains(&key) {
            continue;
        }
        // The command that cures it leads the line: the live switch for an account at a real tier, a paper
        // account row for one the table does not run at all.
        let (cure, block, tier) = match (tier, settings_unread) {
            // The switch is not believed from settings that did not read (`super::settings::live_switch`), so the
            // cure is the store, not the switch.
            (Ok(tier), Some(_)) => (
                "vike-trader config check".to_string(),
                vike_model::ArmingBlock::LiveSwitchOff,
                Some(tier),
            ),
            (Ok(tier), None) => (
                "vike-trader config set flags.tradehub_live true".to_string(),
                vike_model::ArmingBlock::LiveSwitchOff,
                Some(tier),
            ),
            (Err(block), _) => (
                format!("vike-trader account add --venue {venue} --tier paper --no-label"),
                block,
                None,
            ),
        };
        if !not_running.iter().any(|nr| nr.account_key() == Some(key)) {
            let row = vike_tradehub_core::ArmingNotRunning {
                venue: venue.clone(),
                account: label,
                tier,
                block,
            };
            not_running.push(row.view());
        }
        let unread = settings_unread.map_or(String::new(), |why| format!("; {why}"));
        tracing::error!(
            venue = %venue, route_key = %key,
            "ARMING: account {key} does NOT RUN on this paper node ({}{unread}): the strategy mount(s) trading it \
             START HALTED (account not running), every order they send on it is refused before it is minted, and \
             the paper simulator never stands in for it. Run `{cure}` (the live switch runs it at its tier; an \
             account row at tier `paper` rehearses it on the simulator), or drop the mount",
            block.as_str()
        );
        halted.push(key);
    }
    // A CASH account holds no perpetual and no dated future: it does not run, as on the live node, and the mounts
    // trading it start halted on its placeholder.
    cash.retain(|&key| {
        let symbols = symbols_traded_on(resolved, key);
        let Some((symbol, legs)) = symbols.split_first() else { return true };
        let Some(refusal) =
            vike_tradehub_core::cash_account_refusal(key.venue.word(), &key.label, symbol, legs)
        else {
            return true;
        };
        tracing::error!(route_key = %key, "ARMING: {}", refusal.rendered());
        let row = vike_tradehub_core::ArmingNotRunning {
            venue: key.venue.word().to_string(),
            account: key.label,
            tier: Some(vike_model::AccountTier::Paper),
            block: vike_model::ArmingBlock::CashAccountDerivative,
        };
        not_running.push(row.view());
        false
    });
    PaperArmAccounts { not_running, cash }
}

/// What [`paper_arm_accounts`] reads off the `account` table for the paper core.
#[derive(Debug)]
pub(super) struct PaperArmAccounts {
    /// Every account that does not run here, with why (`vike_tradehub_core::StrategyCorePaperConfig::not_running`).
    pub not_running: Vec<vike_execution::ArmingNotRunningView>,
    /// The `paper` accounts the mounts trade that are CASH accounts and run
    /// (`vike_tradehub_core::StrategyCorePaperConfig::cash_accounts`).
    pub cash: Vec<vike_model::accounts::account_keys::AccountRef>,
}

/// Every symbol the mounts trade on account `key`, the mounts' own before their legs: a leg that names an account
/// trades that one, a plain leg its mount's account on the mount's venue and its venue's default account elsewhere.
fn symbols_traded_on(
    resolved: &[MountResolved],
    key: vike_model::accounts::account_keys::AccountRef,
) -> Vec<String> {
    use vike_model::accounts::account_keys::AccountRef;
    let mut symbols: Vec<String> = Vec::new();
    for m in resolved {
        let own = AccountRef { venue: m.spec.venue, label: m.spec.account.unwrap_or_default() };
        if own == key {
            symbols.push(m.spec.symbol.clone());
        }
        for leg in &m.spec.legs {
            let venue = leg.venue.unwrap_or(m.spec.venue);
            let on = if leg.names_an_account() {
                AccountRef { venue, label: leg.account.unwrap_or_default() }
            } else if venue == m.spec.venue {
                own
            } else {
                AccountRef { venue, label: AccountLabel::Default }
            };
            if on == key {
                symbols.push(leg.symbol.clone());
            }
        }
    }
    symbols
}

/// **Paper-mount phase — refuse `data_only` on a PAPER daemon.** An `Err` is the refusal, on stderr,
/// logged once by `super::refused`.
pub(super) fn refuse_data_only_on_paper(resolved: &[MountResolved]) -> Result<(), String> {
    // The data-only declaration is a LIVE-mount fact (it tells `live_runtime` which venue's
    // credentials to withhold from exec) — the paper daemon mounts no venue feed and exec is
    // already paper, so a declared key here would configure NOTHING while reading as real,
    // the declared-but-unread failure the settings rule exists for. Refuse, like the removed
    // env variables do, rather than warn: an operator who wrote it believes it decides
    // something about THIS run.
    if resolved.iter().any(|m| m.row.data_only_effective()) {
        let msg = "the profile declares `data_only = true` but the live gate is OFF — the \
                   PAPER daemon mounts no venue feed and exec is already paper, so the key \
                   configures nothing here. Drop it, or arm the live gate (`vike-trader config set \
                   flags.tradehub_live true`) for the data-only live \
                   mount";
        eprintln!("vike-tradehub: {msg}");
        return Err(msg.to_string());
    }
    Ok(())
}

/// **NEVER SILENT** (the owner, 2026-11-16): a mount on a venue the paper-only node does not price (`priced`, what
/// `paper_feeds.rs`'s `wire_paper_feeds` wired) gets no bar and never trades. Said once per such mount, in the words the
/// door refuses its orders with and `trade health` lists it with.
pub(super) fn announce_unpriced_mounts(configs: &[MountPlacement], priced: &[vike_model::Venue]) {
    for config in configs.iter().filter(|c| !priced.contains(&c.venue)) {
        tracing::warn!(
            venue = %config.venue,
            symbol = %config.symbol,
            interval = %config.interval,
            "{}: this mount gets no bar on this node and never trades (a keyless venue is priced once the datahub, \
             its gatewayhub and the strategy-lane key answer and this tradehub restarts; any other venue needs \
             `vike-trader config set flags.tradehub_live true`, then a restart)",
            vike_tradehub_client::wire::no_price_feed(config.venue.word())
        );
    }
}

/// **Paper-mount phase — say what is about to be mounted and which sentinel it watches.** The
/// startup line (venue, token, interval, strategy and its echoed params) and the HALT-sentinel
/// advisory, in that order.
pub(super) fn announce_paper_start(
    mount_venues: &[String],
    config: &MountPlacement,
    resolved: &[MountResolved],
    strategy_name: &str,
    strategy_params: &str,
    profile: &crate::config::ProfileDaemon,
) {
    // ⚠ NO `qty` AND NO `resolution_ts` FIELD HERE — their absence IS the fix, not an omission.
    //
    // Both are A-S MAKER knobs (the maker's own params table, never the mount's), and this daemon
    // no longer mounts only that maker. On a grid mount NOTHING reads either one, so
    // `qty = config.qty` printed the A-S default beside `strategy=grid` while the grid's real size
    // sat in `strategy_params`. MEASURED: a grid profile with `[strategy.params] size = 2.0`
    // logged `… qty=20.0 strategy=grid strategy_params=… size=2 …`. `qty` is the field an
    // operator scans for ORDER SIZE, so that line made a positive claim about a knob that
    // configures nothing — the same class as echoing the raw `[strategy.params]` table, which
    // `MountResolvedStrategy::effective_params`' own doc records this daemon having done and undone.
    //
    // Nothing is lost where the claim IS true: on a maker mount its file's echo reports `qty=…`
    // and `resolution_ts=…` INSIDE `strategy_params`, so both still print — from the one place
    // that knows which strategy was mounted, instead of from a second copy that cannot. That is also why the cure is deletion rather than a relabel: a second
    // field would be a second authority for the same number, and the two can then disagree.
    // `crates/vike-tradehub/tests/daemon/any_strategy_mount.rs`'s
    // `the_mount_line_states_order_size_only_where_it_is_true` pins both directions.
    tracing::info!(
        venue = %mount_venues.join("+"),
        token = %config.symbol,
        interval = %config.interval,
        mounts = resolved.len(),
        strategy = %strategy_name,
        strategy_params = %strategy_params,
        summary_ms = profile.daemon.summary_ms,
        "mounting the PAPER strategy (headless daemon; live feeds for the keyless venues only — `vike-trader config \
         set flags.tradehub_live true`, for the live assemble_runtime core)"
    );
    // ⚠ SAY OUT LOUD WHICH SENTINEL THIS MOUNT IS WATCHING.
    //
    // This line said the OPPOSITE until the paper mount was armed, and the reversal is the
    // point of the comment. It used to read "the HALT sentinel reaches NOTHING on a PAPER
    // mount", argued from a grep that returned nothing for `halt` anywhere under
    // `crates/vike-paper/src/`, and every word of it was true when it was written. It became
    // false in the commit that armed `crates/vike-tradehub-core/src/run/paper.rs`'s `paper_client_for` — and a
    // startup advisory that survives the fix it describes is WORSE than no advisory, because an
    // operator reads a `warn!` in today's journal as a statement about today's binary. So this
    // is the fix and the tombstone in one.
    //
    // What was always wrong, and is what this line is actually for, is the SILENCE. A PAPER
    // mount builds no `ExecutionClientActor`, so nothing calls `vike_boot::halt::halt_path_from_env()` at spawn and
    // nothing emits the arming report `docs/ops/kill-switches.md` section C tells an operator to
    // grep for. An absent report is ALSO what an older binary and a not-yet-mounted venue look
    // like, so the three were indistinguishable at exactly the moment the difference matters —
    // the shape `crates/vike-boot/src/halt.rs` exists to refuse: a kill switch that is
    // not armed looks exactly like one that is, right up until it is needed.
    //
    // It NAMES THE PATH now, and that reversal is deliberate too. The old comment refused to
    // print one on the grounds that "a printed path reads as a working target rather than an
    // inert one" — correct while the mount was inert, and exactly backwards now: the path IS
    // the working target, it is the file an operator has to `touch`, and the resolution is a
    // precedence (`<project>/settings/state/HALT`, else `<exe_dir>/HALT`; a `VIKE_HALT_FILE`
    // override outranked both until decision 0099 retired it) that they cannot compute from the
    // unit file alone. `halt_path_from_env` is the same
    // memoized resolver the mount itself uses (`vike_boot::halt`), so this cannot print a
    // different answer from the one being enforced, and it adds NO new `env::var` call site —
    // `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `LIBRARY_PIN` is untouched.
    //
    // `warn!`, not `info!`: an operator scanning for what stops trading must find this without
    // knowing to look for it.
    //
    // Bound to a NAMED const so `crates/vike-ops/tests/docs/kill_switch_gate.rs` can key its row on
    // an identifier instead of on this prose: the wording will be improved, and a gate keyed on
    // the message text would either break on every reword or (worse) be quietly loosened until
    // deleting the line stopped reddening it. Deleting `PAPER_START_HALT_ADVISORY` is what must
    // fail the gate.
    // ⚠ The tail used to read "This mount emits no ExecutionClientActor arming report … so this line is the
    // report", and that inference was FALSE — the second false claim this one advisory has
    // carried. No `ExecutionClientActor` is built here, true; but the report is emitted by
    // `halt_path_from_env`'s own one-per-process resolution, and the `halt_sentinel` field below
    // IS a call to it. So the `NOT ARMABLE` error reaches a paper node too, which is the half an
    // operator rehearsing the switch is told to check for.
    // ⚠ That last sentence follows from the CALL GRAPH, not from a measurement — and the draft
    // that replaced the false claim above carried a false citation of its own, "MEASURED
    // read-only on the CI box's PAPER tradehub". the CI box's journal does not say that: it holds exactly
    // one `vike_boot::halt` line, from the LIVE bybit mount's pid, while eleven distinct
    // pids logged a paper mount and none emitted one. Their silence is not counter-evidence
    // (they predate this advisory) — it is why the argument may not be a journal grep. The third
    // false claim on one advisory would have been a citation, which is the kind a reader trusts
    // most.
    const PAPER_START_HALT_ADVISORY: &str = "HALT kill switch is ARMED on this PAPER mount: `touch` the sentinel below and every \
         order that OPENS risk is refused (a reduce_only submit still passes, so you can always \
         flatten). This mount builds no venue adapter, so nothing else here would name the file \
         — the halt_sentinel field is that name, and resolving it emits the usual \
         vike_boot::halt arming report beside this line \
         (docs/ops/kill-switches.md section C).";
    tracing::warn!(
        halt_sentinel = %vike_boot::halt::halt_path_from_env().display(),
        "{PAPER_START_HALT_ADVISORY}"
    );
}
