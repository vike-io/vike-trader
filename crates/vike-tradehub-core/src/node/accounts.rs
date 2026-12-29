//! Which accounts arm: the pre-assembly live set, the mount accounts and the ones they wait on, the lock
//! backstop, the fan-out.

use std::collections::HashSet;

use vike_core::CoreConfig;

#[cfg(doc)]
use super::RuntimeAssembly;
#[cfg(doc)]
use super::RuntimeMarket;
#[cfg(doc)]
use super::build::assemble_runtime;
use super::mounts::declared_legs_for;
use super::{RuntimeConfig, RuntimeError};

/// **The accounts this node will actually ARM live — computed BEFORE anything is constructed.**
///
/// For each wired-market venue ([`crate::ArmingTable::wired_markets`], in MOUNT order),
/// every `crate::venue_account_arming` row whose effective tier is a venue client (`demo`/`live`) —
/// the projection [`assemble_runtime`]'s fan-out mounts from, asked from a PURE function that opens no
/// socket, signs nothing and builds no client.
///
/// # Why
///
/// The B11 live-account lock (`vike_boot::live_lock`) claims one sentinel per venue ACCOUNT, worth
/// something only if it covers what is actually live and is held BEFORE the first exec client
/// exists. Neither composition root could compute that set on its own:
///
/// * `vike-tradehub` locked its RUN PROFILE's mount set — which pairs carry a STRATEGY — while this
///   node arms an exec client for every credentialled wired venue. MEASURED on the CI box, one startup
///   of the shipped daemon, two lines apart:
///   `live_venues={"hyperliquid","deribit","okx","bybit","alpaca","aster","binance","ig","oanda"}`
///   beside `{"kind":"ready","mode":"LIVE (venue=bybit)"}` — nine live sessions, one lock; a second
///   process with another profile locked a venue the first never had, and both traded one account.
/// * `vike-app` locked the RIGHT set ([`RuntimeAssembly::live_venues`]) at the WRONG TIME: it exists only
///   after [`assemble_runtime`] built every exec client, and three arms
///   (`crates/bridges/bybit/src/execution/mod.rs`, `crates/bridges/okx/src/execution/mod.rs`,
///   `crates/bridges/aster/src/execution/mod.rs` — each posts `set_leverage` at startup) make a
///   post-construction refusal no longer side-effect-free.
///
/// # Direction of error
///
/// The probe is INTENT-based, so this set can be a strict SUPERSET of the [`RuntimeAssembly::live_venues`] the
/// mount records: a venue whose synchronous connect fails (ctrader/ibkr) or whose factory declines
/// a present-but-bad key (hyperliquid/polymarket) probes live and then does not run — one extra
/// sentinel, a SECOND process refused there. The other direction, a venue arming with nothing
/// holding its lock, is what this seam prevents; [`refuse_unarmed_live_venues`] is its backstop.
///
/// # ⚠ It answers ROUTE KEYS, one per ACCOUNT — not venue ids
///
/// The lock protects a venue ACCOUNT, and the mount fans out per account. A route key IS that
/// identity — `vike_execution::Engine::route_key`, the name `make_engine_accounts` records in
/// `live_venues`, the `LIVE-<route_key>.lock` filename — so the claimed, recorded and compared sets
/// share one vocabulary. A DEFAULT account's key is the bare venue id, so a box with no labelled
/// account claims the sentinel filenames it always did. It walks
/// `crate::venue_account_arming`, not the coarser `crate::would_go_live_under`, because only the
/// finer one enumerates ACCOUNTS and reads the policy the mount reads.
///
/// # ⚠ It does NOT depend on the strategy mount set
///
/// A labelled account ARMS on its ACTIVE `account` row's tier plus its own credentials,
/// and `crate::make_engine_accounts` mounts every active account whether or not a strategy names
/// it, so the sentinels to claim are a fact about the SETTINGS alone. Which account a strategy
/// TRADES on is answered in `vike_core`, and one that does not run gets a placeholder here
/// ([`unstarted_mount_accounts`]).
#[must_use]
pub fn armed_live_venues(
    table: &crate::ArmingTable,
    policy: &crate::AdapterPolicy,
) -> Vec<vike_model::accounts::account_keys::AccountRef> {
    table
        .wired_markets()
        .iter()
        .flat_map(|m| crate::venue_account_arming(table, m.venue.word(), Some(policy)))
        .filter(|row| row.effective.is_some_and(|t| t != vike_model::AccountTier::Paper))
        .map(|row| row.route_key())
        .collect()
}

/// **One strategy mount's ROUTING declaration, as strings** — what [`account_symbols_for`] and
/// [`unstarted_mount_accounts`] read. A named type, not a tuple, because three same-typed slots
/// say nothing about which is which. Built from a [`vike_core::CoreConfig`]'s mounts by
/// [`runnable_accounts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountRoute {
    /// The mount's venue — a `vike_model::VENUES` id.
    pub venue: String,
    /// The instrument this mount trades, which is the symbol its ACCOUNT is armed on.
    pub symbol: String,
    /// Which account of that venue, `None` for the venue's default one.
    pub account: Option<vike_model::accounts::account_keys::AccountLabel>,
}

/// The [`MountRoute`] rows a built [`CoreConfig`] declares, read back off the config so
/// [`assemble_runtime`]'s named-account refusal and per-account symbols judge the very mount set it is
/// about to assemble.
#[must_use]
pub fn runnable_accounts(core: &CoreConfig) -> Vec<MountRoute> {
    core.strategy
        .iter()
        .chain(core.extra_mounts.iter())
        .map(|m| MountRoute {
            venue: m.venue.word().to_string(),
            symbol: m.symbol.clone(),
            account: m.account,
        })
        .collect()
}

/// **A strategy mount that names no account keeps meaning the venue's DEFAULT account when a lane twin
/// runs beside it.** `engines` is `(venue, route key)` of every engine this core is spawned with.
///
/// The core refuses an account-less mount on a venue it runs more than one engine of (it will not pick:
/// `vike_core`'s `mount_engine_resolution`), and a derived twin (`vike_venues::lane_twin`) makes its venue
/// such a venue. Every shipped mount is account-less and means the default account (the spot engine it was
/// written for), so stating a margin leverage on the account would have refused every strategy on it at the
/// next start. An explicit `DEFAULT` names the unlabelled account and routes to it at any engine count,
/// which is the engine the account-less spelling reached before the twin existed: nothing else changes.
/// A mount that names an account is left as it is, and so is every venue without a DERIVED twin
/// (`AccountDirectory::is_derived_lane_twin`, not the label).
pub(super) fn name_the_default_account_where_a_lane_twin_runs(
    core: &mut CoreConfig,
    engines: &[(String, vike_model::accounts::account_keys::AccountRef)],
    accounts: &vike_secrets::account_directory::AccountDirectory,
) {
    let twin_venues: Vec<&str> = engines
        .iter()
        .filter(|(venue, key)| {
            key.venue.word() == venue
                && key.label.text().is_some_and(|text| accounts.is_derived_lane_twin(venue, text))
        })
        .map(|(venue, _)| venue.as_str())
        .collect();
    if twin_venues.is_empty() {
        return;
    }
    for mount in core.strategy.iter_mut().chain(core.extra_mounts.iter_mut()) {
        if mount.account.is_none() && twin_venues.contains(&mount.venue.word()) {
            mount.account = Some(vike_model::accounts::account_keys::AccountLabel::Default);
        }
    }
}

/// **The node's steps over the journaled engines before the core restores them**
/// (`vike_core::CoreConfig::restored_engine_steps`): [`adopt_stated_currency_in_restored_engines`], then
/// [`restore_spot_positions_cash`]. The core runs them wherever it restores a book, at the assembly over the booted
/// engines and at an account's late join over its own (`crates/vike-core/src/runtime/cold/late_join.rs`): one path.
pub(super) fn restored_engine_steps<C: vike_execution::ExecutionClient>(
    snaps: &mut [vike_execution::EngineSnapshot],
    engines: &[&vike_execution::Engine<C>],
) {
    adopt_stated_currency_in_restored_engines(snaps, engines);
    restore_spot_positions_cash(snaps, engines);
}

/// **A journaled engine whose ledger label was the constructor's GUESS is restored under the label the engine now
/// states, when the numbers it journaled are already in that currency** (decision 0183, item 1).
///
/// `assemble_engine` tells an engine of a converting account its currency (`set_account_currency`), which relabels it from
/// the `"USDT"` guess to `"USD"`. `vike_core`'s `apply_restored_engines` SKIPS the journal restore of a DEFAULT
/// account's engine (a snapshot with no route key) whose `quote_asset` differs from the live engine's, so the first
/// restart after the relabel came up flat: harmless where a reconcile client re-seeds the book, a position and a
/// resting order lost from the books of a venue whose reconcile leg holds and never folds (`Wiring::SidecarExecutionReconcile`:
/// dukascopy under `quarantine`), whose venue keeps them. The core is not changed for it (it is measured); the snapshot is told the label instead, here, before
/// the core reads it.
///
/// The adoption is made only when it cannot misstate a number: the snapshot never named a currency (the guess, not
/// told), the engine mounts the same symbol, and that symbol is QUOTED in the engine's currency, as its KEPT row states
/// or, with no row stating one, as a six-letter pair's name does (`crate::engine::mount_money`: ibkr's `AAPL` whose row
/// says `USD`, `EURUSD` for `USD`), so what the old run booked at par was already in it. A snapshot that was told its
/// currency, a labelled account's (it is matched by route key and never skipped), an engine mounted on a symbol in
/// another money than its stated currency and one whose money nothing states (an ibkr stock with no row) are left as
/// they were: the core skips those as before, at WARN, and at ERROR naming what the book held when it held a position
/// or a resting order. The next snapshot the core writes carries the new label, so the restart after this one matches
/// on its own. (the CI box, 2026-11-17: ibkr's `AAPL` engine journaled under the guess `USDT` while ibkr had no kept list,
/// and the next start, anchored to the account's `USD` over the row the operator added since, skipped it.)
///
/// ⚠ It vouches for the UNITS, not for whose state the snapshot is, except for the account's TIER: a snapshot
/// carries the tier of the engine that journaled it (`EngineSnapshot::tier`), and one whose tier is `Some(t)` with
/// `t` another than the live engine's is NOT adopted (a `paper` run's snapshot is not handed to the demo engine of
/// the same venue after a tier flip: the core's restore refuses it by the same field). `None` is a snapshot
/// journaled before the field existed, whose tier is unknown, and it is adopted as it always was. It carries no
/// account identity beyond the route key: the boot restore matches by route key, venue and, for a default
/// account, market, and a venue with a reconcile client re-seeds its book from the venue.
pub(super) fn adopt_stated_currency_in_restored_engines<C: vike_execution::ExecutionClient>(
    snaps: &mut [vike_execution::EngineSnapshot],
    engines: &[&vike_execution::Engine<C>],
) {
    for snap in snaps.iter_mut().filter(|s| s.route_key.is_none()) {
        let Some(engine) =
            engines.iter().find(|e| e.route_key.is_default() && e.venue == snap.venue)
        else {
            continue;
        };
        if !engine.account_currency_known()
            || snap.symbol != engine.symbol
            || snap.tier.is_some_and(|tier| tier != engine.tier)
            || snap.account_currency_set
            // The label was the constructor's guess, not a statement.
            || snap.quote_asset != vike_execution::execution_engine::DEFAULT_QUOTE_ASSET
            || snap.quote_asset == engine.quote_asset
            // The mount's money as the anchor fence reads it (its kept row's, else a six-letter pair's), asked last:
            // it looks the row up.
            || !crate::engine::mount_money(engine.venue.word(), &engine.symbol)
                .is_some_and(|money| money.eq_ignore_ascii_case(engine.quote_asset.word()))
        {
            continue;
        }
        tracing::info!(
            venue = %snap.venue,
            journaled = %snap.quote_asset,
            now = %engine.quote_asset,
            "the journaled {} engine never stated its currency (its ledger label was the guess) and its mounted \
             symbol {} is quoted in {}: its state is restored under {}",
            snap.venue,
            engine.symbol,
            engine.quote_asset,
            engine.quote_asset
        );
        snap.quote_asset = engine.quote_asset;
    }
}

/// **A journaled position of a SPOT pair on a spot mount is restored `Cash`**, whatever mode the run that journaled
/// it booked it in.
///
/// `assemble_engine` states `Cash` for a spot mount's symbol, but an entry that already exists keeps the mode it was
/// born in (`vike_execution::Account`'s fold reads the grids only on a miss, a flat entry included), so a book journaled
/// before that statement would keep its `Cross` entry, and the margin-call sweep its false breach against a wallet
/// net of the holding's cost, for good. As [`adopt_stated_currency_in_restored_engines`] tells the snapshot a label,
/// this tells it the mode, before the core reads it: the core is measured and is not changed for it. Only the snapshot
/// of an engine that states `Cash` for its own symbol (matched by route key and venue, as the core's restore matches:
/// a `paper` engine states none) is read, and in it only the entries `vike_catalog::books_cash` names move (a spot
/// pair, or every entry on a venue whose ONLY margin mode is `Cash`: polymarket's outcome shares); every other entry,
/// snapshot and engine is left as it was. Idempotent.
pub(super) fn restore_spot_positions_cash<C: vike_execution::ExecutionClient>(
    snaps: &mut [vike_execution::EngineSnapshot],
    engines: &[&vike_execution::Engine<C>],
) {
    for snap in snaps.iter_mut() {
        // the snapshot's account read once (`EngineSnapshot::account`)
        let (key, _) = snap.account();
        if !engines.iter().any(|e| {
            e.route_key == key
                && e.venue == snap.venue
                && e.account.default_margin_mode_of(&e.symbol) == vike_model::MarginMode::Cash
        }) {
            continue;
        }
        for ((_, symbol, _), entry) in &mut snap.account.positions {
            if entry.margin_mode.is_cross()
                && vike_catalog::books_cash(snap.venue.word(), symbol.as_str())
            {
                entry.margin_mode = vike_model::MarginMode::Cash;
            }
        }
    }
}

/// **WHICH SYMBOL each account of `venue` is armed on**, so a labelled account's ENGINE mounts on
/// the instrument its own strategy trades.
///
/// ⚠ Two accounts may land on the SAME symbol: that is a spread (`vike_config::venue_accounts`),
/// and nothing about this map is a uniqueness claim.
///
/// * the DEFAULT account is on the symbol its row STATES (`vike_config::account_arming::account_symbol`:
///   `account.symbol` of its active row; owner, 2026-11-13, decision 0156's amendment), even if a mount
///   names it on another instrument: `vike_tradehub::config::ProfileDaemon::validate_for_live` refuses an
///   account-less live row naming anything else. A default row that states none gets NO entry: that
///   account does not run (`ArmingBlock::NoAccountSymbol`), and no symbol is chosen for it;
/// * one entry per DISTINCT labelled account a mount on this venue names, on that mount's own
///   `symbol` — the mount decides the instrument and names the account, so no settings key
///   restates it;
/// * a labelled account NO mount names is mounted on the symbol its ACTIVE account row STATES
///   (`vike_secrets::AccountRow::symbol`, `vike-trader account set-symbol`); the mount, when there
///   is one, still decides. The boot and the account watcher's hot start (decision 0169) both reach
///   this through the rows they just read (`accounts`), so activating such a row starts its engine on
///   its own symbol;
/// * a labelled account that neither a mount names nor its row states a symbol for gets no entry, and
///   does not run (`ArmingBlock::NoAccountSymbol`): nothing falls back to another account's symbol;
/// * a venue's LANE TWIN (`vike_venues::lane_twin`: the second engine over the default account's
///   row, for the exec lane its default engine does not trade) gets an entry on the symbol its DERIVED
///   row states (the parent's `lane_twin_symbol` fact, on the twin's lane), unless a mount already
///   named that label, and ONLY when `accounts` DERIVED it (`AccountDirectory::is_derived_lane_twin`);
///   an operator's own `PERP` account is an ordinary labelled row above;
/// * mounts on OTHER venues contribute nothing.
///
/// Order: `Default` first (load-bearing: `crate::make_engine_accounts` returns its engine at `[0]`
/// and callers bind it), then labelled accounts in DECLARATION order, then the stated symbols in
/// row order, then the lane twin.
///
/// ⚠ **Two mounts naming ONE labelled account on TWO symbols is a LOAD refusal**
/// (`vike_tradehub::config::ProfileDaemon`'s multi-mount validation names both rows); this function
/// takes the FIRST mount's symbol only so that it is total.
#[must_use]
pub fn account_symbols_for(
    mounts: &[MountRoute],
    venue: &str,
    accounts: &vike_secrets::account_directory::AccountDirectory,
) -> Vec<(vike_model::accounts::account_keys::AccountLabel, String)> {
    use vike_config::account_arming::account_symbol;
    use vike_model::accounts::account_keys::AccountLabel;
    let mut out: Vec<(AccountLabel, String)> =
        account_symbol(Some(accounts), venue, &AccountLabel::Default)
            .map(|symbol| (AccountLabel::Default, symbol.to_string()))
            .into_iter()
            .collect();
    for m in mounts {
        if m.venue != venue {
            continue;
        }
        let Some(label) = m.account.as_ref().filter(|l| !l.is_default()) else { continue };
        if out.iter().any(|(l, _)| l == label) {
            continue;
        }
        out.push((*label, m.symbol.clone()));
    }
    // The symbol a labelled ACTIVE row states for its engine (the default row's is above, a derived lane twin's
    // below).
    let rows = accounts.rows().and_then(Result::ok).and_then(vike_secrets::AccountRows::known);
    for row in rows.unwrap_or_default().iter().filter(|a| a.active && a.venue == venue) {
        let (Some(text), Some(symbol)) = (row.label.as_deref(), row.symbol.as_deref()) else {
            continue;
        };
        if accounts.is_derived_lane_twin(venue, text) {
            continue;
        }
        if let Ok(label) = AccountLabel::parse(text)
            && !out.iter().any(|(l, _)| *l == label)
        {
            out.push((label, stated_engine_symbol(row, symbol)));
        }
    }
    if let Some(twin) = vike_venues::lane_twin(venue)
        && accounts.is_derived_lane_twin(venue, twin.label)
        && let Ok(label) = AccountLabel::parse(twin.label)
        && !out.iter().any(|(l, _)| *l == label)
        && let Some(symbol) = account_symbol(Some(accounts), venue, &label)
    {
        out.push((label, symbol.to_string()));
    }
    out
}

/// **A row's stated symbol as `vike-trader account set-symbol` stores one** (`vike_catalog::venue_engine_symbol`:
/// the user name the venue's KEPT row answers, decision 0290, `vike_catalog::kept_list_now` read at this cold start; the
/// C-D4 follow-up): a row written any other way (by hand, or in another case) is mounted on the user name,
/// `btcusdt.p` on `BTCUSDT.P`. A name the door or the kept list refuses (an old spelling, no list kept: its words name
/// the refresh) is mounted as stated, as before, and said at `error!` in its words: the adapter's start then answers
/// it, and an account it parks is asked again when the venue's list is written (`vike-tradehub`'s account watcher).
fn stated_engine_symbol(row: &vike_secrets::AccountRow, symbol: &str) -> String {
    let kept = vike_catalog::kept_list_now(&row.venue).unwrap_or_default();
    vike_catalog::venue_engine_symbol(&row.venue, symbol, &kept).unwrap_or_else(|why| {
        tracing::error!(
            venue = %row.venue, account = row.id, %symbol,
            "the account's stated symbol is not one `account set-symbol` would store: {why}"
        );
        symbol.to_string()
    })
}

/// The [`MountRoute`] of every declared leg a strategy mount names by its ACCOUNT (`SYMBOL@venue/LABEL`, decision
/// 0293), read off the config the assembly is about to consume: a leg on an account that does not run gets that
/// account's placeholder, as the mount's own account does ([`unstarted_mount_accounts`]). Never an input of
/// [`account_symbols_for`]: a leg's symbol is not the symbol its account is armed on.
pub(super) fn leg_accounts(core: &CoreConfig) -> Vec<MountRoute> {
    core.strategy
        .iter()
        .chain(core.extra_mounts.iter())
        .flat_map(|m| {
            m.symbols.iter().filter(|leg| leg.names_an_account()).map(move |leg| MountRoute {
                venue: leg.venue.unwrap_or(m.venue).word().to_string(),
                symbol: leg.symbol.clone(),
                account: leg.account,
            })
        })
        .collect()
}

/// **The accounts the strategy mounts and their declared legs (`routes`) trade that this node built no engine
/// for** (decision 0305's ruling 3: a mount on an account that did NOT start STARTS, whatever the cause): each
/// comes back once, as `(route key, the first route naming it)`, what its placeholder is built on
/// (`vike_core::not_running_placeholder`). The mount is bound to it, hears `Halted` with `AccountNotRunning` and
/// the account's reason, every order it sends is `Denied` before the mint, every other account runs, and when the
/// account starts (`super::HotAccounts::start_account`) the core appends its engine, its journaled book restored,
/// and rebinds the mount to it. A strategy never falls through to its venue's DEFAULT account: the placeholder is
/// the named account's own.
///
/// An account no arming row names (no row at all, a venue the roster does not carry) is listed NOT RUNNING here as
/// `vike_model::ArmingBlock::NoAccountRow` (`not_running` grows), so the core, the GUI and the CLI say why, and a
/// row added later starts it like any other. (Decision 0156's amendment of 2026-11-25: such a mount no longer
/// refuses the node, and one whose venue is not connected is no longer deactivated.)
pub(super) fn unstarted_mount_accounts(
    routes: &[MountRoute],
    engine_route_keys: &[vike_model::accounts::account_keys::AccountRef],
    not_running: &mut Vec<crate::ArmingNotRunning>,
) -> Vec<(vike_model::accounts::account_keys::AccountRef, MountRoute)> {
    use vike_model::accounts::account_keys::AccountLabel;
    let mut unstarted: Vec<(vike_model::accounts::account_keys::AccountRef, MountRoute)> =
        Vec::new();
    for m in routes {
        let label = m.account.unwrap_or(AccountLabel::Default);
        // the mount's account, typed once (a venue word that names none is `Venue::User`'s, as the core reads it)
        let venue = vike_model::Venue::from_word(&m.venue).unwrap_or(vike_model::Venue::User);
        let key = vike_model::accounts::account_keys::AccountRef { venue, label };
        if engine_route_keys.contains(&key) || unstarted.iter().any(|(k, _)| *k == key) {
            continue;
        }
        if !not_running.iter().any(|nr| nr.account_key() == key) {
            not_running.push(crate::ArmingNotRunning {
                venue: m.venue.clone(),
                account: label,
                tier: None,
                block: vike_model::ArmingBlock::NoAccountRow,
            });
        }
        let reason = not_running
            .iter()
            .find(|nr| nr.account_key() == key)
            .map(|nr| nr.view().reason)
            .unwrap_or_default();
        tracing::error!(
            venue = %m.venue, route_key = %key,
            "ARMING: account {key} does NOT RUN ({reason}): the strategy mount(s) trading it START HALTED (account \
             not running), every order they send on it is refused before it is minted, every other account runs, and \
             they trade it once it starts (`vike-trader account ls`, `account activate --id N` / `account add`, and its \
             credential keys for a demo or live tier)"
        );
        unstarted.push((key, m.clone()));
    }
    unstarted
}

/// **What the placeholder of `m`'s account trades beside `m.symbol`**: the symbols that account's engine will trade
/// when it starts (the one it is armed on, [`account_symbols_for`] over `mounts`, and the venue's declared legs,
/// `declared_legs_for`, both as `super::HotAccounts::start_account` builds it). A strategy that mounts on the
/// placeholder later (a `.rs` file's late mount) declares only the legs its engine trades, and the account's start
/// rebinds it without judging them again, so a placeholder that traded one symbol dropped every other leg for good.
pub(super) fn placeholder_legs(
    core: &CoreConfig,
    accounts: &vike_secrets::account_directory::AccountDirectory,
    mounts: &[MountRoute],
    m: &MountRoute,
) -> Vec<vike_marketdata::Symbol> {
    use vike_model::accounts::account_keys::AccountLabel;
    let label = m.account.unwrap_or(AccountLabel::Default);
    let armed = account_symbols_for(mounts, &m.venue, accounts);
    let default_symbol = vike_config::account_arming::account_symbol(
        Some(accounts),
        &m.venue,
        &AccountLabel::Default,
    );
    let legs = std::iter::once(crate::symbol_for_account(&armed, &label).to_string())
        .chain(declared_legs_for(core, &m.venue, default_symbol))
        .collect::<Vec<_>>();
    crate::engine::admitted_legs(&m.symbol, &legs)
}

/// **THE BACKSTOP: nothing may arm live outside the set that was locked.**
///
/// [`armed_live_venues`] is a pre-assembly probe, and a live arm it misses was otherwise caught only
/// by the post-merge RISK-BUDGET backstop (`crate::venue_arming_under`'s doc). For a LOCK,
/// under-counting is the dangerous direction: the venue arms, places real orders, and no sentinel
/// is held for its account — the accident the lock exists to refuse, looking like a correct start.
///
/// So [`assemble_runtime`] compares the pre-assembly armed set the caller locked from with the post-assembly
/// `live_venues` record the mount (`crate::make_engine_accounts`) wrote, and refuses the whole node
/// when the record is not a SUBSET. One-directional on purpose: `armed ⊋ live_venues` is the
/// accepted over-count, and refusing it would fail an ordinary bad-key/failed-connect startup.
///
/// ⚠ **Both sides are ROUTE KEYS**: an armed `binance#ALT` the probe did not name would otherwise
/// be masked by a `binance` in both sets — exactly the unlocked account this refusal catches.
pub fn refuse_unarmed_live_venues(
    armed: &[vike_model::accounts::account_keys::AccountRef],
    live_venues: &HashSet<vike_model::accounts::account_keys::AccountRef>,
) -> Result<(), RuntimeError> {
    let mut unarmed: Vec<vike_model::accounts::account_keys::AccountRef> =
        live_venues.iter().filter(|v| !armed.contains(v)).copied().collect();
    if unarmed.is_empty() {
        return Ok(());
    }
    unarmed.sort();
    // the words the refusal names: text at the boundary it is
    let words = |keys: &[vike_model::accounts::account_keys::AccountRef]| {
        keys.iter().map(|k| k.word()).collect()
    };
    Err(RuntimeError::UnarmedLiveVenues { venues: words(&unarmed), armed: words(armed) })
}

/// The per-account extras the wired-market loop accumulates: engines to append to `extra` (after
/// every default engine), their reconcile legs, and every account that does NOT RUN (decision
/// 0156). A venue's SECOND account is the same market mounted again, not a second market.
#[derive(Default)]
pub(super) struct AccountExtras {
    #[expect(clippy::type_complexity)] // a boxed client names its table type (0317, 2026-12-28)
    pub engines: Vec<(
        f64,
        vike_execution::Engine<
            Box<
                dyn vike_execution::ExecutionClient<Sessions = vike_order_sessions::OrderSessions>
                    + Send,
            >,
        >,
    )>,
    pub(super) reconcile: Vec<crate::ReconcileLeg>,
    pub(super) not_running: Vec<crate::ArmingNotRunning>,
}

/// Mount every account of one wired market that RUNS, hand back the DEFAULT account's engine
/// (placed in the core by the row's `engine_rank`) — `None` when the default account does not run —
/// and push the rest into `extras`, the accounts that do not run included.
///
/// ⚠ `crate::make_engine_accounts` guarantees the default account is FIRST when it runs; with one
/// account per venue `extras` never grows an engine.
///
/// Each extra account's reconcile handle becomes a `vike_tradehub_core::ReconcileLeg` carrying TWO facts: the
/// CANONICAL venue id and that account's route key (`venue#LABEL`). The fold thread routes the pass
/// by route key; every venue-shaped job — the health probe, the ring notes, the held-alert dedup
/// identity — reads a real `vike_model::VENUES` id.
///
/// ⚠ **Keyed by route key ALONE, the leg reached `vike_core`'s per-venue health gate as an unknown
/// venue, which reads `Healthy` on a miss.** Two accounts are different books, but the probe asks
/// whether THE EXCHANGE'S FEED is mid-gap — one fact both passes read through — so a degraded
/// binance feed must suppress both binance legs.
pub(super) fn runnable_accounts_of(
    venue: &str,
    config: &RuntimeConfig,
    table: &crate::ArmingTable,
    live_events: &vike_execution::EventSender,
    live_venues: &mut HashSet<vike_model::accounts::account_keys::AccountRef>,
    reconcile_trigger: Option<std::sync::mpsc::Sender<String>>,
    extras: &mut AccountExtras,
) -> Result<Option<crate::EngineAndReconcile>, RuntimeError> {
    // ⚠ ONE row per ACCOUNT, derived from the MOUNTS in `config.core_config` (not passed in), the same
    // `runnable_accounts` set `unstarted_mount_accounts` reads; `refuse_unarmed_live_venues`
    // then fails the node if what armed is not a subset of what the root locked.
    let account_symbols = account_symbols_for(
        &runnable_accounts(&config.core_config),
        venue,
        &config.policy.accounts,
    );
    let default_symbol = vike_config::account_arming::account_symbol(
        Some(&config.policy.accounts),
        venue,
        &vike_model::accounts::account_keys::AccountLabel::Default,
    );
    let mut env = crate::AdapterEnv::new(&*config.backend, table, live_events, live_venues);
    env.reconcile_enabled = config.reconcile_enabled;
    env.reconcile_trigger = reconcile_trigger;
    env.properties_rec = config.properties_rec.clone();
    env.risk_profile = config.risk_profile.as_ref();
    env.policy = Some(&config.policy);
    let crate::EngineAccounts { running, not_running } = crate::make_engine_accounts(
        &mut env,
        venue,
        &account_symbols,
        &declared_legs_for(&config.core_config, venue, default_symbol),
    )
    .map_err(RuntimeError::RiskBudget)?;
    extras.not_running.extend(not_running);
    // The default account is first when it runs (that function's order contract).
    let mut running = running.into_iter().peekable();
    let default = running.next_if(|(label, _)| label.is_default()).map(|(_, engine)| engine);
    for (label, (extra_engine, extra_reconcile)) in running {
        let route_key = extra_engine.route_key;
        // ⚠ The engine's OWN symbol: the default account's would name another book's market.
        let account_symbol = extra_engine.symbol;
        tracing::warn!(
            venue,
            symbol = %account_symbol,
            account = %label,
            route_key = %route_key,
            "mounting {venue} account `{label}` — its fills, positions and reconcile are its own \
             book, separate from every other {venue} account's"
        );
        extras.engines.push((crate::engine_seed(&extra_engine, config.seed_cash), extra_engine));
        if let Some(rc) = extra_reconcile {
            // BOTH facts: the canonical venue id (health gate, notes) and THIS account's route key
            // (which of the venue's engines the reports belong to).
            extras.reconcile.push(crate::ReconcileLeg::account(route_key.venue, route_key, rc));
        }
    }
    Ok(default)
}
