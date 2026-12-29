//! HOT: runs on every snapshot publish of a live run (`build_published`); no split without an F0.
//! Building a snapshot from the engines: the account-set digest and `build`.
//!
//! The snapshot TYPES are vike-execution's read model (`vike_execution::CoreSnapshot` and its rows); this
//! file is the one producer that fills them from the core's engines, as free functions because an
//! inherent `impl` cannot live outside the crate that owns the type.
//!
//! `src/snapshot/build.rs`'s `build_published` (the publish's build; `build` is it with the epoch derived and the ring copied) is a short orchestrator over four private free functions beside it:
//! `venue_block` (one `resolve_equity` per engine), `margin_figures` (the margin fields and the liq-pool
//! inputs, returned as the private Copy `MarginFigures`), `position_views` and `order_views` (the registry
//! walk). ALL of it is on the gated path: `build_published` runs on every publish and a publish runs on every idle
//! transition after anything but a price (prices alone: once per `snapshot_interval`, the latency gate's amendment
//! of 2026-12-16), so on a sporadic feed it runs once per event, and a change INSIDE any of
//! them needs the latency A/B (`tests/runtime_latency.rs`). `margin_figures` publishes `free_buying_power` as the gate judges it, walking the registry through
//! `Engine::live_order_margin` per publish with the margin lane armed (no allocation, zero steps on an empty registry; `margin_used` stays the
//! position margin). Two facts worth knowing before you touch it: the cross liq badge prices its leg on the
//! price board as `margin_used` and equity do (`Engine::resolved_position_price`: a long at the bid, a short at the ask) and the isolated one reads the leg's
//! average price, so none of them reads the account mark slot (`Account::mark_of`); and `0.0_f64.signum()` is `+1`, so the
//! `p.size != 0.0` guard is what keeps a flat isolated leg from showing a long liq badge. A published row COPIES the
//! engine's interned names (`Interned::from(k.symbol)`, the venue's word through `Account::word_of`; an order row copies its typed key, venue and symbol) and a venue block takes its extra symbols from
//! `Engine::published_extra_symbols` (a shared `Arc`, nothing while empty); a name made with `to_string()` or
//! `String::from` here puts the two allocations per row back (`Symbol::to_string` also runs a `Display` formatter per
//! call), and the published text is held byte-identical by `snapshot/snapshot_tests/admitted_symbols.rs`'s
//! `the_published_text_is_what_the_string_builder_published`.
//! `order_views` walks only what `crates/vike-core/src/snapshot/order_window.rs`'s `OrderWindows` (kept in `CoreHot`
//! across publishes) still publishes, and rebuilds only the rows of orders that moved; that module doc is the contract (the
//! `ENDED_ORDER_PUBLISH_MS` hour, the sweep, the kept rows). ⚠ An order the window let go that is made LIVE again over its own key
//! comes back in (`OrderRegistry::live_positions`). ⚠ A new field of `OrderView` read off anything but the registry
//! record must join that test in `Kept::refresh` AND the `Unmoved` test of `OrderWindows::publish` (a window nothing moved in is not walked at all), or its row goes stale (proof:
//! `crates/vike-tradehub/src/publish_order_list_tests.rs`; a new field does not compile until
//! `crates/vike-core/src/snapshot/order_window_tests.rs`'s `every_published_row_field_is_classified_by_what_moves_it`
//! classifies it). ⚠ The hour runs on the CORE clock (`OrderWindows::clock`, one store on the fold), never on an engine's `now_ms`.
//! Ended orders go TOGETHER once the oldest is `ENDED_ORDER_SWEEP_MS` past its hour: every order after one that goes moves up a
//! place, and a patched observer is sent each of those again, so one by one would cost a patch per order.
//! `order_view` (each row the window rebuilds) also fills `OrderView::pending_price` (`order_pending_price`) (a modify the venue has not answered: `crates/vike-execution/CLAUDE.md`'s "The published
//! read model"): a linear search of the engine's few unanswered modifies per row (`KeyedTable`: no hash, decision 0317) only while a modify is in flight or a dead entry waits for the next modify's sweep
//! (`snapshot-build-*` and `submit-hop-*resting` are the labels that walk the registry).
//! `venue_block` also publishes the conversion-rate table of an account that holds a foreign-quoted symbol
//! (`Account::quote_rate_table` into `VenueBlock::quote_rates` and `quote_rates_in`, decision 0183): the rates behind its
//! valuations with a `stale` flag judged on the ENGINE's own `now_ms` (no clock read here) and, for a stale row only, a `held` flag (a position is
//! open in that currency; one scan of the positions per stale row, none for a fresh one). An account without such a symbol
//! answers an empty table after one `Option` test and allocates nothing, so keep that test first; the table is
//! per-publish work, which is why the latency harness's foreign-quoted variants exist.
//! `build_published` folds the cross-engine totals (`equity_total`, `capital_base`, `margin_used_total`) over ONE currency group
//! (decision 0183, item 13; `crates/vike-core/CLAUDE.md`'s "Local traps" has the rest),
//! the first block's group in `VenueBlock::ledger_currency`: `venue_block` calls
//! `Engine::ledger_currency_key` once per engine (a copy of a cached key: the dollar answer is the empty key, no allocation, no
//! intern), the loop that already builds the blocks learns `mixed` with one key compare each, a node of ONE currency runs the three
//! plain folds it always ran, and only a node with several calls the `#[cold]` `grouped_totals`. When engine 0 is a stopped account in
//! another group the publish site restates the three for the first LIVE engine's group (`CoreThread::state_groups`).
//! `accounts_epoch_of` sorts its route keys in a stack array (`ACCOUNTS_EPOCH_STACK_KEYS`) and takes a
//! heap `Vec` only past that many engines; the value rides the wire (`CoreSnapshotWire::accounts_epoch`) and
//! is compared across tradehub restarts, so it must never change, and
//! `crates/vike-core/src/snapshot/account_fields_tests.rs`'s `reference` is the frozen old derivation the
//! tests hold it equal to. The array is initialized whole on every derivation (a publish derives the epoch again only when an engine's key moved: `AccountsEpochCache`), so raising the constant costs
//! even a one-engine core.
//!
//! The published liquidation badge (`PositionView::liquidation_price`) is LINEAR in both arms, so an
//! inverse contract withholds it (`0.0`) in both; its `PositionView::leverage` (`1 / initial_margin`) is published either way. The GUI paints neither, but `vike-trader`'s position table prints both raw
//! (`crates/vike-trader/src/cmd/trade/describe.rs`). A cross leg is badged, and counted in the pool, at the price it can be closed
//! at (`Engine::resolved_position_price`, the basis its equity and margin read), never at the account slot's mid
//! (`crates/vike-core/src/snapshot/snapshot_tests/armed_margin_gate.rs`'s
//! `a_cross_leg_is_badged_at_its_bid_never_at_the_account_slots_mid`). One KNOWN gap, in what it SHOWS and not in its
//! arithmetic: under per-symbol-only margin a leg with no explicit rate is priced into `margin_used` and the cross pool at
//! the fallback rate but gets `0.0`/`0.0`: the fallback is a conservative stand-in for risk accounting, not a
//! venue-declared rate, so a leverage or a liquidation price derived from it would be an invented number on a safety
//! display. Read `0.0` as UNKNOWN.

use vike_execution::{
    CoreSnapshot, Engine, ExecutionClient, Interned, MountView, OrderHeldView, OrderView,
    Portfolio, PositionView, PriceBoardConfig, PriceBoardEquity, ReconcileBlock, VenueBlock,
};

/// [`CoreSnapshot::accounts_epoch`]'s derivation: an FNV-1a digest over this process's route
/// keys, SORTED so the same set of accounts answers the same value whatever order the mount
/// fan-out registered them in.
///
/// Never `0` for a non-empty set — a digest that landed there is mapped to `1`, so `0` keeps
/// meaning exactly "no fold yet" ([`CoreSnapshot::empty`]).
///
/// Allocation-free up to `ACCOUNTS_EPOCH_STACK_KEYS` keys: they are sorted in a stack array,
/// and only a longer set is collected into a heap `Vec` first. Both paths hand the same keys to
/// the same in-place slice sort and the same fold, so which one ran cannot show in the value —
/// and `crates/vike-core/src/snapshot/account_fields_tests.rs`'s `reference` (the heap-only
/// derivation this replaced, kept verbatim) is what the tests beside it hold it equal to.
///
/// The keys are their WORDS ([`EpochKey`]): a `&str` as written, an engine's typed key through
/// [`EngineEpochKey`], which hands the digest the bytes of the word the engine is published and journaled
/// under without rendering a `String`, so a build publishes the value the text keys gave.
#[must_use]
pub fn accounts_epoch_of<K: EpochKey>(route_keys: impl IntoIterator<Item = K>) -> u64 {
    let mut route_keys = route_keys.into_iter();
    let Some(first) = route_keys.next() else { return 0 };
    let mut stack: [K; ACCOUNTS_EPOCH_STACK_KEYS] = [first; ACCOUNTS_EPOCH_STACK_KEYS];
    let mut len = 1;
    while len < ACCOUNTS_EPOCH_STACK_KEYS {
        match route_keys.next() {
            Some(key) => {
                stack[len] = key;
                len += 1;
            }
            None => return epoch_digest(&mut stack[..len]),
        }
    }
    // The stack is full and the iterator has not yet said `None`. One more key decides the
    // path; `next` is never called again after a `None`, so either path digests exactly the
    // keys a plain `collect` would have taken.
    match route_keys.next() {
        None => epoch_digest(&mut stack),
        Some(key) => {
            let mut keys: Vec<K> =
                stack.into_iter().chain(std::iter::once(key)).chain(route_keys).collect();
            epoch_digest(&mut keys)
        }
    }
}

/// **One route key as [`accounts_epoch_of`] digests it: the bytes of its WORD**, compared and hashed as
/// those bytes, so two spellings of one word are one key.
pub trait EpochKey: Copy {
    /// The word's bytes, in order.
    fn epoch_bytes(&self) -> impl Iterator<Item = u8> + '_;
}

impl EpochKey for &str {
    fn epoch_bytes(&self) -> impl Iterator<Item = u8> + '_ {
        self.bytes()
    }
}

/// **An ENGINE's route key as the epoch digests it**: the word the engine is published and journaled under,
/// as up to four static parts (no `String`): its venue, then `#` and its label for a labelled account, then
/// `vike_execution::RETIRED_ROUTE_KEY_SUFFIX` for a stand-in (`Engine::stand_in`); the no-account placeholder
/// (`vike_core::NO_ACCOUNT_ROUTE_KEY` at index 0) is `vike_execution::NO_ACCOUNT_WORD` and the suffix, the word
/// `vike_execution::EngineSnapshot::route_word` names it by.
#[derive(Clone, Copy)]
pub struct EngineEpochKey {
    parts: [&'static str; 4],
}

impl EngineEpochKey {
    /// The word of the engine at routing `index`.
    #[must_use]
    pub fn of<C: ExecutionClient>(index: usize, e: &Engine<C>) -> Self {
        if crate::runtime::is_placeholder_engine(index, e) && index == 0 {
            let suffix = vike_execution::RETIRED_ROUTE_KEY_SUFFIX;
            return EngineEpochKey { parts: [vike_execution::NO_ACCOUNT_WORD, "", "", suffix] };
        }
        let key = e.route_key;
        let (hash, label) = key.label.text().map_or(("", ""), |label| ("#", label));
        let suffix = if e.stand_in { vike_execution::RETIRED_ROUTE_KEY_SUFFIX } else { "" };
        EngineEpochKey { parts: [key.venue.word(), hash, label, suffix] }
    }
}

impl EpochKey for EngineEpochKey {
    fn epoch_bytes(&self) -> impl Iterator<Item = u8> + '_ {
        self.parts.iter().flat_map(|p| p.bytes())
    }
}

/// [`build`]'s epoch: [`accounts_epoch_of`] over each engine's [`EngineEpochKey`], primary first.
fn engines_epoch<C: ExecutionClient>(
    engine: &Engine<C>,
    extra_engines: &[(f64, Engine<C>)],
) -> u64 {
    accounts_epoch_of(
        std::iter::once(engine)
            .chain(extra_engines.iter().map(|(_, e)| e))
            .enumerate()
            .map(|(index, e)| EngineEpochKey::of(index, e)),
    )
}

/// **[`CoreSnapshot::accounts_epoch`] as the core's last publish derived it**, with what it was derived from: each
/// engine's route key and stand-in flag, primary first (all [`EngineEpochKey::of`] reads). A publish that finds them as
/// they were hands the same value on: comparing a key per engine, not sorting and digesting every word again (10-18%
/// of a ten-engine publish, the quote-path audit of 2026-12-16).
#[derive(Debug, Default)]
pub(crate) struct AccountsEpochCache {
    keys: Vec<(vike_model::accounts::account_keys::AccountRef, bool)>,
    epoch: u64,
}

impl AccountsEpochCache {
    /// The epoch of `engine` and `extra_engines`, derived again only when an engine's key moved.
    pub(crate) fn of<C: ExecutionClient>(
        &mut self,
        engine: &Engine<C>,
        extra_engines: &[(f64, Engine<C>)],
    ) -> u64 {
        let engines = || std::iter::once(engine).chain(extra_engines.iter().map(|(_, e)| e));
        let same = self.keys.len() == 1 + extra_engines.len()
            && engines().zip(&self.keys).all(|(e, &key)| (e.route_key, e.stand_in) == key);
        if !same {
            self.keys = engines().map(|e| (e.route_key, e.stand_in)).collect();
            self.epoch = engines_epoch(engine, extra_engines);
        }
        self.epoch
    }
}

/// Whether `e`'s margin lane is armed: the published margin figures (`margin_figures`) and a live order's place in
/// its free buying power exist only then.
pub(crate) fn margin_on<C: ExecutionClient>(e: &Engine<C>) -> bool {
    e.gate.limits.initial_margin_requirement.is_some()
        || e.gate.limits.symbol_rows.holds_initial_margins()
}

/// Build a [`CoreSnapshot`] from the engines — the one producer of a published snapshot, with every account mark
/// listed: [`build_published`] with the epoch derived and the ring copied.
// runtime-internal ctor: the counters are overlaid by the loop's publish
#[allow(clippy::too_many_arguments, clippy::allow_attributes)]
pub fn build<C: ExecutionClient>(
    seq: u64,
    engine: &Engine<C>,
    extra_engines: &[(f64, Engine<C>)],
    seed_cash: f64,
    price_config: PriceBoardConfig,
    mm_rate: f64,
    recent_events: &std::collections::VecDeque<std::sync::Arc<str>>,
    bars: &indexmap::IndexMap<vike_model::SeriesKey, vike_execution::BarSeries>,
    mounts: std::sync::Arc<[MountView]>,
    fault: &Option<String>,
    recon: ReconcileBlock,
    held_exits: Vec<OrderHeldView>,
    windows: &mut super::OrderWindows,
) -> CoreSnapshot {
    build_published(
        seq,
        engine,
        engine.registry.sessions().clone(),
        extra_engines,
        seed_cash,
        price_config,
        mm_rate,
        recent_events.iter().cloned().collect(),
        bars,
        mounts,
        fault,
        recon,
        held_exits,
        windows,
        // No core: no mount minted any order (`OrderView::mount` stays `None`, nothing asked).
        &|_, _, _| None,
        None,
        engines_epoch(engine, extra_engines),
        true,
    )
}

/// [`build`] as the core loop's publish calls it, which is coalesced to
/// `snapshot_interval` while the core is busy but ALSO runs on every idle transition — so on a
/// sporadic feed it runs once per event, and its cost sits inside the gated core hop
/// (`crates/vike-core/tests/runtime_latency.rs`'s `run_snapshot_build` measures it alone). The ring and the epoch
/// come as the publish keeps them between publishes, and `marks` says whether the account marks are listed (the
/// core's last publish only: no reader asks them while it runs, `CoreSnapshot::marks`).
#[allow(clippy::too_many_arguments, clippy::allow_attributes)]
pub(crate) fn build_published<C: ExecutionClient>(
    seq: u64,
    engine: &Engine<C>,
    // The engine's one order table, by its render face (`CoreSnapshot::order_sessions`): the primary's registry's.
    order_sessions: std::sync::Arc<dyn vike_model::orders::client_id::OrderSessionsRender>,
    extra_engines: &[(f64, Engine<C>)],
    seed_cash: f64,
    price_config: PriceBoardConfig,
    // The ONE maintenance rate (the scope-parameterized liquidation law's rate source):
    // the operator's `MarginCallConfig::maintenance_margin_requirement` when the watchdog is configured,
    // else that config's default — resolved by the caller (see `publish`). Feeds the
    // per-position liq-price badge; the retired `initial_margin * 0.5` hardcode is dead.
    mm_rate: f64,
    // The ring arrives RENDERED (`Arc<str>` lines) and copied out once: the fold formats each note at push, and the
    // publish hands the list the last one carried while no line landed (`CoreThread::published_recent_events`). Perf
    // audit finding #2 (#887) had deferred the render to this publish on the premise that it is coalesced (>=16ms);
    // it is not — it also runs on every idle transition, i.e. per event on a sporadic feed — so #896 moved the render
    // back (`crates/vike-core/src/runtime/cold/ring.rs`'s `note_event` carries the measurement).
    recent_events: std::sync::Arc<[std::sync::Arc<str>]>,
    bars: &indexmap::IndexMap<vike_model::SeriesKey, vike_execution::BarSeries>,
    // An `Arc` list, taken by value: the caller (`CoreThread::published_mount_rows`) either
    // reuses the list the previous publish carried (a refcount bump) or builds one fresh, and
    // `build` only stores it. It used to take a slice and `to_vec()` it, which cloned every row
    // and its three `String`s a second time on every publish.
    mounts: std::sync::Arc<[MountView]>,
    fault: &Option<String>,
    // Task 17: the GUI-facing reconcile block (held alerts + last pass ts), built by the
    // caller from its held-alert store (`CoreThread::reconcile_block`) — an owned value (not a
    // `&`) since the caller already builds a fresh one per publish.
    recon: ReconcileBlock,
    // Live-runtime OTO/OCO: pending bracket exits held off the venue, built by the caller from
    // `CoreCold::held_orders` (an empty `Vec` — no allocation — on every non-bracket run).
    // By value for the same reason as `mounts`: moved into the snapshot, not copied again.
    held_exits: Vec<OrderHeldView>,
    // Which registry orders this publish carries (`super::OrderWindows`): the open ones and those that ended within
    // the hour. The core keeps one across publishes, so the walk never reaches the orders that ended long ago.
    windows: &mut super::OrderWindows,
    // The live mount that minted an engine's order (by the engine's place, the order's number and key) and the core's
    // mount epoch it answers as of (`super::OrderWindows::publish`): `OrderView::mount`. No epoch: no owner is named
    // and nothing is asked.
    mount_of: &dyn Fn(
        usize,
        Option<vike_execution::OrderCoreId>,
        vike_model::orders::client_id::OrderIdKey,
    ) -> Option<vike_model::MountId>,
    mounts_epoch: Option<u64>,
    // The account-set digest (§6.3) over the SAME engines whose blocks are published: `accounts_epoch_of` over their
    // keys, which the publish keeps between publishes (`AccountsEpochCache`).
    accounts_epoch: u64,
    marks: bool,
) -> CoreSnapshot {
    let account = &engine.account;
    // Publish path: coalesced (≥16ms) while the core is busy, but ALSO run on every idle
    // transition, so on a sporadic feed this fn runs once per event, inside the gated hop.
    // `price_config` is caller-tunable (`CoreConfig::price_config`, threaded through from PR-3's
    // equity sampler, which resolves prices through the SAME cfg); permissive default
    // (`PriceBoardConfig::default()`: no freshness windows, mark enabled) unless the caller opts in.
    let config = price_config;
    // Compute the primary block first so the top-level scalar `equity` and `positions`
    // can be reused from it verbatim (they are documented mirrors of the primary venue —
    // see the struct docs above `equity`/`positions`).
    let primary = venue_block(engine, seed_cash, &config, mm_rate);
    let top_equity = primary.equity;
    // The primary block's money, as published (a coin ledger's in the account's currency, decision 0258).
    let (top_balance, top_realized, top_commissions, top_funding) =
        (primary.balance, primary.realized_pnl, primary.commissions_paid, primary.funding_paid);
    // The currency GROUP the cross-engine totals below fold: the first engine's. A total adds one
    // currency's figures only, so a block of an engine in another currency is left out of it
    // (`Portfolio::ledger_totals` has a row per group). With every engine in one group (every node
    // today) the totals are the plain folds they were. The publish site restates them for the first LIVE
    // engine's group when the first engine is a tombstone in another one (`CoreThread::state_groups`).
    let primary_currency = primary.ledger_currency;
    let top_positions = primary.positions.clone();
    let mut venues = Vec::with_capacity(1 + extra_engines.len());
    venues.push(primary);
    // Whether any engine is in another currency group than the first's, learned in the loop that
    // already builds the blocks (a pointer compare each). A node of one currency (every node today) never
    // takes the grouped folds below.
    let mut mixed = false;
    for (seed, e) in extra_engines {
        let block = venue_block(e, *seed, &config, mm_rate);
        mixed |= block.ledger_currency != primary_currency;
        venues.push(block);
    }
    let missing_prices_total: u32 = venues.iter().map(|v| v.missing_prices).sum();
    let (equity_total, capital_base, margin_used_total) = if mixed {
        grouped_totals(&venues, seed_cash, extra_engines.iter().map(|(s, _)| *s), primary_currency)
    } else {
        // The three folds a node of ONE currency always ran, verbatim: the single-group path pays
        // nothing for the grouping but the `mixed` test above.
        //
        // CrossVenueDriver::aggregate_equity law: compensated_sum in venue registration order
        let equity_total = vike_math::summation::compensated_sum(venues.iter().map(|v| v.equity));
        // The drawdown latch's frozen capital base — SAME fold law, SAME order (primary first,
        // then extras in registration order) as `CoreThread::sweep_drawdown_latch` computes it
        // from `seed_of`, so the published `Portfolio::drawdown_curve` is bit-identical to the
        // number the latch acted on. See `Portfolio::capital_base`.
        let capital_base = vike_math::summation::compensated_sum(
            std::iter::once(seed_cash).chain(extra_engines.iter().map(|(s, _)| *s)),
        );
        let margin_used_total: f64 = venues.iter().map(|v| v.margin_used).sum();
        (equity_total, capital_base, margin_used_total)
    };
    let orders = order_views(engine, extra_engines, &venues, windows, mount_of, mounts_epoch);
    CoreSnapshot {
        sequence: seq,
        // Copies of the engine's typed names, and its one order table (a refcount): nothing rendered.
        venue: Some(engine.venue),
        symbol: engine.symbol,
        order_sessions,
        trading_state: engine.trading_state,
        balance: top_balance,
        balance_mode: account.balance_mode,
        portfolio: Portfolio {
            equity: top_equity,
            equity_total,
            realized_pnl: top_realized,
            commissions_paid: top_commissions,
            funding_paid: top_funding,
            margin_used_total,
            capital_base,
            missing_prices_total,
            balances_by_asset: account
                .balances_by_asset
                .iter()
                .map(|(a, q)| (a.word().to_string(), *q))
                .collect(),
            venues,
            // The core's keys are typed: it names no account it cannot read.
            unreadable_accounts: Vec::new(),
            // The core's own list keeps the primary engine's block first, stopped or not.
            primary_currency_stated: None,
            // Filled at the publish site, and only for a node with several currency groups.
            group_curves: Vec::new(),
        },
        positions: top_positions,
        // The interned names copied, not formatted into `String`s; each the engine's account mark (a bar close or a
        // tick lives in its board cell, decision 0309 as amended), in the slot's order. Empty unless asked, as the wire
        // carries it: no reader asks it while the core runs (`CoreSnapshot::marks`).
        marks: if marks {
            engine
                .account_marks()
                .map(|(k, px)| {
                    (Interned::from(account.word_of(k.venue)), Interned::from(k.symbol), px)
                })
                .collect()
        } else {
            Vec::new()
        },
        orders,
        held_exits,
        // Overlaid at the publish site (`runtime::cold::publish`) from the core-held stops, like
        // `reconcile_coin_deltas` below: an empty `Vec` here allocates nothing.
        core_held_stops: Vec::new(),
        emulated_orders: Vec::new(),
        bars: bars.clone(), // Arc clones for the closed series — cheap by design
        mounts,
        recent_events,
        // Overlaid at the publish site (`runtime::cold::publish`) once the core denied an order.
        denied_orders: None,
        // ...and once the core wrote a note about a linked group (`note_group`).
        group_notes: None,
        // ...and once a line that names an order got its typed twin (`note_twin`).
        recent_notes: None,
        fault: fault.clone(),
        // Overlaid at the publish site (`runtime::cold::publish`) with the fault, its cause's catalog id and params.
        error: None,
        // Overlaid at the publish site (`runtime::cold::publish`) once the journal fence halted the core, and once a
        // stall's halt lifted itself.
        journal_fence_halt: false,
        journal_fence_lifted: None,
        // Overlaid at the publish site (`runtime::cold::publish`) while a strategy's step is held past the moment's timeout.
        strategies_waiting: Vec::new(),
        // Overlaid at the publish site (`runtime::cold::publish`): the account rules' count of cut orders.
        orders_reduced: 0,
        // Overlaid at the publish site (`runtime::cold::publish`'s `collect_counters`), like
        // `reconcile_coin_deltas` below: zero on the test/direct-build path.
        counters: vike_execution::CoreCounters::default(),
        reconcile: recon,
        // The reconcile-path coin deltas are a side map the caller overwrites at the publish
        // site (`runtime::cold::publish`) from `CoreCold::reconcile_coin_deltas` — kept out of this
        // ctor's arg list (already `too_many_arguments`) since it is retained fold-thread state,
        // not derived from the engine here. Empty on the test/direct-build path.
        reconcile_coin_deltas: indexmap::IndexMap::new(),
        accounts_epoch,
        // EMPTY from the core, on purpose (decision 0156): the accounts that do not run are fixed
        // at assembly, the core keeps them for its refusals (`CoreThread::not_running`), and the
        // node's publisher appends them to the wire frame off this hop. An empty `Vec` allocates
        // nothing — no work added to the gated publish.
        not_running: Vec::new(),
    }
}

/// The three cross-engine totals of a node whose engines are NOT all in one currency (decision 0183,
/// item 13): the folds of `build`, over the blocks of the `primary_currency` group only, in the same order and
/// with the same laws. `seeds` is the extras' seeds in registration order; the primary's is `seed_cash`,
/// and they are zipped with the blocks (one per engine, same order). Out of line and cold: only a node with
/// several currencies calls it.
#[inline(never)]
#[cold]
fn grouped_totals(
    venues: &[VenueBlock],
    seed_cash: f64,
    seeds: impl Iterator<Item = f64>,
    primary_currency: Interned,
) -> (f64, f64, f64) {
    let in_group = |v: &&VenueBlock| v.ledger_currency == primary_currency;
    let equity_total =
        vike_math::summation::compensated_sum(venues.iter().filter(in_group).map(|v| v.equity));
    let capital_base = vike_math::summation::compensated_sum(
        std::iter::once(seed_cash)
            .chain(seeds)
            .zip(venues.iter())
            .filter(|(_, v)| v.ledger_currency == primary_currency)
            .map(|(s, _)| s),
    );
    let margin_used_total: f64 = venues.iter().filter(in_group).map(|v| v.margin_used).sum();
    (equity_total, capital_base, margin_used_total)
}

/// One engine's `VenueBlock`: its margin figures, its position views and the block itself, all
/// from ONE `resolve_equity` call. Its venue is always `e.venue`, so that is not a parameter.
fn venue_block<C: ExecutionClient>(
    e: &Engine<C>,
    seed: f64,
    config: &PriceBoardConfig,
    mm_rate: f64,
) -> VenueBlock {
    // One resolve per engine, parallel to `account.positions` insertion order. Builds a
    // whole VenueBlock from a `PriceBoardEquity` so `equity`/`unrealized`/`missing_prices`
    // and each PositionView's `unrealized`/`mark_source` all come from the SAME resolve
    // call — never a second, possibly-stale board read.
    let re: PriceBoardEquity = e.resolve_equity(seed, config);
    let margin = margin_figures(e, seed, config, &re);
    let positions = position_views(e, config, &re, &margin, mm_rate);
    let MarginFigures { margin_used, free_buying_power: free_bp, margin_ratio, .. } = margin;
    // The conversion rates behind a foreign-quoted symbol's valuation and their age at THIS publish.
    // An account with no such symbol answers `("", [])` after one `Option` test: no allocation, no
    // clock read (the engine's own `now_ms` is the clock the staleness verdict is judged on).
    let (quote_rates_in, quote_rates) = e.account.quote_rate_table(e.now_ms);
    // What the foreign-currency ledger left out or booked at a stale rate (`(0, 0)` after one `Option`
    // test for an account with no foreign-quoted symbol).
    let (commissions_unconverted, commissions_at_stale_rate) = e.account.fx_commission_counts();
    // A COIN LEDGER's money is published in the account's currency, times the coin's price (decision 0258), so
    // every screen and sum reads dollars as it always did; any other engine's figure as it is (one `Option` test).
    let usd = e.account_money(config);
    VenueBlock {
        venue: e.venue,
        // The ROUTING half of the canonical/routing split, published so a consumer can tell
        // two accounts of one exchange apart — `venue` above cannot, and on a two-account
        // node it is the same string in both blocks. The label is the INVERSE of the same
        // renderer the mount stamped the engine with, so the two cannot drift.
        // ⚠ `AccountLabel::Default` renders as an ABSENT field, never as `Some(Default)`:
        // that is the convention `AccountLabel`'s own doc states for every carrier of the
        // type (*"an account-less mount emits no key and a pre-change file still parses"*),
        // and it is what keeps a single-account node's published shape indistinguishable
        // from the one it published before this field existed.
        account: Some(e.route_key.label).filter(|l| !l.is_default()),
        route_key: e.route_key,
        stand_in: e.stand_in,
        // What the engine trades and the tier of the account behind it (the Trade window design,
        // §4.3; decision 0156).
        // One small `String` clone, the same kind of work as `route_key` above; the extra symbols
        // are shared with the engine's last list (an `Arc` bump), and an empty list holds no
        // allocation, which is every venue mount.
        symbol: e.symbol.to_string(),
        extra_symbols: e.published_extra_symbols(),
        tier: Some(e.tier),
        balance: usd(e.account.balance),
        realized_pnl: usd(e.account.realized_pnl),
        commissions_paid: usd(e.account.commissions_paid),
        funding_paid: usd(e.account.funding_paid),
        balance_mode: e.account.balance_mode,
        equity: re.equity,
        unrealized: re.unrealized_total,
        missing_prices: re.missing,
        margin_used,
        free_buying_power: free_bp,
        margin_ratio,
        commission_schedule: e.commission_schedule,
        trading_state: e.trading_state,
        // The folded status is the core's cache, not the engine's: the publish site fills it
        // (`CoreThread::publish`), so this pure build reads no core state.
        trading_status: None,
        // Pointer-copy of the engine's immutable contract-value grid — one `Arc` refcount
        // bump per venue per publish, no allocation (same cost profile as `bars`).
        contract_values: e.account.contract_value_grid(),
        contract_value_default: e.account.contract_value_default(),
        // The capability, read off the flag the mount set from the node door's table: a bool copy.
        admits_symbols: e.gate.limits.deny_unadmitted_symbols,
        quote_rates,
        quote_rates_in,
        // The currency group of every figure above: EMPTY for the dollar group. A copy of the key the
        // engine cached when it was told its currency, so the publish interns nothing.
        ledger_currency: e.ledger_currency_key(),
        // Whether that currency is only the owner's assumed USD (presentation): a bool copy.
        currency_assumed: e.account_currency_assumed(),
        colliding_fills_refused: e.account.colliding_fills_refused,
        commissions_unconverted,
        commissions_at_stale_rate,
        // The account code a client stamps into an id for this account (decision 0270), once the root told
        // the engine one: a copy.
        account_code: (e.account_code
            != vike_model::orders::client_id::OrderClientIdAccountCode::NONE)
            .then_some(e.account_code),
        // ...and the shape a CLIENT mints for it, said once the root told the engine either input of its own shape:
        // the venue's fit for the broker code with no instance tag (a client never carries one). `None` (an engine
        // nobody told, every test core) is the full shape, and the block is the one it always was.
        order_client_id_shape: (e.account_code
            != vike_model::orders::client_id::OrderClientIdAccountCode::NONE
            || e.broker_code_len > 0)
            .then(|| vike_model::orders::client_id::OrderClientIdShape {
                tag: false,
                ..vike_venues::venue_order_client_id_budget::order_client_id_shape_for(
                    e.venue,
                    usize::from(e.broker_code_len),
                    0,
                )
            }),
        positions,
    }
}

/// The margin fields and the liq-badge pool inputs of one engine's block, priced under the
/// SAME `config` as that block's `resolve_equity`.
fn margin_figures<C: ExecutionClient>(
    e: &Engine<C>,
    seed: f64,
    config: &PriceBoardConfig,
    re: &PriceBoardEquity,
) -> MarginFigures {
    // Margin fields are computed ONLY when the gate is armed — this keeps the snapshot
    // publish (which is on the measured core-hop) zero-cost on the default/off path (the
    // latency gate runs with the gate off), and byte-identical to the pre-margin builder.
    let margin_on = margin_on(e);
    let mut margin_used = 0.0;
    let mut fallback = 0.0;
    if margin_on {
        // THE gate's position fold (`Engine::cross_margin_in_use`), so the published
        // number counts every position the gate counts. (These snapshot fields are GUI-only:
        // the auto-liquidation watchdog computes its own margin from `maintenance_margin_requirement` via
        // `check_margin_call_priced` and never reads this number.) RATE POLICY: each position
        // uses its own initial margin, falling back — for a no-override position — to the account's MOST
        // CONSERVATIVE armed initial-margin rate (the max of `initial_margin_by_symbol` and any global
        // `initial_margin_requirement`): there is no order symbol here, and the max prices such a position
        // no lower than any single gate check would, so the published free_buying_power is never rosier
        // than the gate's admission basis. When `initial_margin_requirement` IS set (global default),
        // `initial_margin_for` never returns None and this fallback is never consulted.
        //
        // KNOWN GUI ARTIFACT (cosmetic, deliberate): because the fallback is the max over
        // ALL armed rates, a no-override position's displayed margin shifts when an
        // UNRELATED symbol's rate is armed/disarmed via `Command::SetMargin`. It settles
        // once every held symbol has its own override or a global `initial_margin_requirement` is set.
        // Never dangerous (overstates, never understates, GUI-only).
        fallback = e
            .gate
            .limits
            .symbol_rows
            .initial_margin_rates()
            .chain(e.gate.limits.initial_margin_requirement)
            .fold(0.0_f64, f64::max);
        // POOL POLICY (the gate's, `Engine::cross_margin_in_use`): CROSS positions price into
        // this shared number at their rate. An Isolated position is backed by its own walled-off
        // wallet (surfaced per-position via `PositionView::isolated_margin`), so folding it in would
        // double-charge a mixed account. A holding an `Authoritative` equity values whole (a `Cash`
        // coin, a paid long premium: `Account::margin_is_whole_value`) is in at its whole value, so
        // the published free_buying_power is the cash, never the cash plus the coin a second time.
        // All-cross accounts: the filter is a no-op → byte-identical to the pre-filter number (the
        // dedup-A1 pins still hold).
        // PRICE BASIS (risk-lane completion): the fold is resolver-priced under the SAME
        // `config` as `resolve_equity` above,
        // so the published `margin_ratio`'s numerator and denominator — and the free_buying_power
        // crossing — share one price basis; a stale `Account.marks` scalar can no longer
        // overstate margin against a fresh-quote equity. Rate/pool policy unchanged.
        margin_used = e.cross_margin_in_use(config, fallback);
    }
    // gate off ⇒ free_buying_power == equity floored at 0.0 (nothing locked; a negative equity publishes 0),
    // ratio 0. Gate on ⇒ what the gate judges (`Engine::gate_margin_used` on the capped equity):
    // `margin_used` stays the position margin and the live un-filled orders count here alone. The walk is
    // per publish, armed only, over the live orders alone (never the ended ones the registry keeps); with no ceiling the cap returns the
    // figure verbatim, so a book with nothing resting publishes what it always did.
    let free_bp = if margin_on {
        vike_model::free_buying_power(
            e.cap_sizing_equity(e.cap_at_coin_seed(re.equity, seed, e.coin_rate(config))),
            margin_used
                + e.live_order_margin(
                    config,
                    fallback,
                    &vike_model::orders::client_id::OrderIdKey::EMPTY,
                ),
            0.0,
            e.gate.limits.required_free_buying_power_percent,
        )
    } else {
        re.equity.max(0.0)
    };
    let margin_ratio = if margin_on && re.equity > 0.0 { margin_used / re.equity } else { 0.0 };
    // Liq-badge pool inputs (GUI-only; on the publish path, which runs per event on an idle
    // core, so they are computed only when the gate is armed) — the scope-parameterized
    // law's cross pool over THIS venue's account: total marked CROSS notional, and the
    // pool equity = resolved equity minus every isolated position's walled-off pool
    // (wallet + its own uPnL) and every `Cash` holding's unpledged part (below). With neither (the
    // default) the pool equity IS `re.equity`.
    let mut cross_notional_total = 0.0;
    let mut pool_equity = re.equity;
    if margin_on {
        for (((k, _ps), p), rp) in e.account.positions.iter().zip(re.per_position.iter()) {
            if p.size == 0.0 {
                continue;
            }
            if p.margin_mode.is_isolated() {
                pool_equity -= p.isolated_margin.unwrap_or(0.0) + rp.unrealized;
            } else if p.margin_mode.is_cross()
                && let Some(mark) = e.resolved_position_price(*k, p.size, config)
            {
                cross_notional_total +=
                    e.account.contract_value_of_key(k.symbol).gross_notional(p.size, mark);
            }
        }
        // ...and the part of each `Cash` holding the venue does not pledge, as the margin clock leaves it out
        // (`Account::collateral_excluded_priced`; `0.0` with no walk on a book whose equity values no holding whole).
        // The block reads no trading status, so in a restart window, where the clock counts an unstated coin whole
        // until the first pass, the badge leaves it out: a nearer liquidation for those seconds, on the screen only.
        // How often: once per engine per publish with the margin gate armed.
        pool_equity -= e.account.collateral_excluded_priced(
            &|(k, _), p| e.resolved_position_price(*k, p.size, config),
            false,
        );
    }
    MarginFigures {
        margin_on,
        margin_used,
        free_buying_power: free_bp,
        margin_ratio,
        cross_notional_total,
        pool_equity,
    }
}

/// One engine's `PositionView`s, parallel to `account.positions` and to `re.per_position`.
fn position_views<C: ExecutionClient>(
    e: &Engine<C>,
    config: &PriceBoardConfig,
    re: &PriceBoardEquity,
    margin: &MarginFigures,
    mm_rate: f64,
) -> Vec<PositionView> {
    let MarginFigures { margin_on, cross_notional_total, pool_equity, .. } = *margin;
    e.account
        .positions
        .iter()
        .zip(re.per_position.iter())
        .map(|(((k, ps), p), rp)| {
            // Per-symbol leverage + the liq-price badge, from the ONE liquidation law
            // (`vike_risk::liquidation`) at the ONE maintenance rate (`mm_rate` — the
            // `initial_margin * 0.5` hardcode is dead). 0.0 when the gate is off or the leg is flat;
            // skips the per-position `initial_margin_for` lookup entirely on the off path. By mode:
            // - Isolated → `ContractValue::isolated_liquidation_price`, the closed form at the REAL
            //   maint rate (its own wallet is its pool, so a per-position price is exact in shape); it
            //   is the LINEAR form, so an INVERSE contract withholds (0.0), as in the cross arm below;
            // - Cross → `ContractValue::cross_liquidation_price`: the mark at which the SHARED
            //   pool first hits the law's line, others frozen (a per-position cross liq
            //   price is inherently an estimate — the venue-UI shape, advisory only;
            //   the watchdog acts on the account-level law, never on this number); an INVERSE
            //   contract's notional does not contain the price (decision 0170), so the badge is
            //   withheld (0.0, the unmarked answer) rather than shown wrong;
            // - Cash → no badge (structurally cannot breach).
            let initial_margin = margin_on.then(|| e.gate.limits.initial_margin_for(k.symbol));
            let (leverage, liq_price) = match initial_margin {
                Some(Some(initial_margin)) if initial_margin > 0.0 && p.size != 0.0 => {
                    let liquidation = if p.margin_mode.is_isolated() {
                        e.account.contract_value_of_key(k.symbol).isolated_liquidation_price(
                            p.average_price,
                            p.size.signum() as i32,
                            initial_margin,
                            mm_rate,
                        )
                    } else if p.margin_mode.is_cross() {
                        // The price the position can be closed at, as its equity reads it (owner,
                        // 2026-11-15: a long at the bid, a short at the ask), never the slot's mid.
                        match e.resolved_position_price(*k, p.size, config) {
                            Some(mark) => {
                                let value = e.account.contract_value_of_key(k.symbol);
                                let own = value.gross_notional(p.size, mark);
                                value.cross_liquidation_price(
                                    pool_equity,
                                    p.size,
                                    mark,
                                    cross_notional_total - own,
                                    mm_rate,
                                )
                            }
                            None => 0.0, // unmarked → the pool can't be judged here
                        }
                    } else {
                        0.0 // Cash: never liquidates
                    };
                    (1.0 / initial_margin, liquidation)
                }
                _ => (0.0, 0.0),
            };
            PositionView {
                // Overlaid at the publish site (`runtime::cold::publish`) for a row a live mount holds: empty here.
                shares: Vec::new(),
                // The engine's own interned names, copied: no allocation per row.
                venue: Interned::from(e.account.word_of(k.venue)),
                symbol: Interned::from(k.symbol),
                position_side: *ps,
                size: p.size,
                average_price: p.average_price,
                unrealized: rp.unrealized,
                mark_source: rp.mark_source,
                leverage,
                liquidation_price: liq_price,
                // Carried straight from the account's PositionEntry (Cross/None by
                // default → byte-identical to the pre-field view).
                margin_mode: p.margin_mode,
                isolated_margin: p.isolated_margin,
                // the lot the fold stored on the entry (`PositionEntry::lot`): a copy, no grid read per row
                lot: p.lot,
            }
        })
        .collect()
}

/// The registry orders `windows` publishes of every engine (the open ones and those that ended within
/// `super::ENDED_ORDER_PUBLISH_MS`), primary first and in registry order, each as an `OrderView` that reads its
/// account label from the block `venues` already holds for its engine. A row whose order did not move is the `Arc`
/// the last publish carried (`super::OrderWindows::publish`).
fn order_views<C: ExecutionClient>(
    engine: &Engine<C>,
    extra_engines: &[(f64, Engine<C>)],
    venues: &[VenueBlock],
    windows: &mut super::OrderWindows,
    mount_of: &dyn Fn(
        usize,
        Option<vike_execution::OrderCoreId>,
        vike_model::orders::client_id::OrderIdKey,
    ) -> Option<vike_model::MountId>,
    mounts_epoch: Option<u64>,
) -> Vec<std::sync::Arc<OrderView>> {
    let mut orders = Vec::new();
    // One (engine, block) pair per engine: `venues` was filled above from exactly these engines
    // in exactly this order, primary first. The block already carries the label
    // `label_of_route_key` derived from the engine's route key, so an order reads THAT instead of
    // parsing the key a second time per engine per publish — and `OrderView::account` cannot
    // disagree with `VenueBlock::account` about which account it is.
    //
    // The zip is only right while `venues` holds exactly one block per engine, so the invariant
    // is checked here. `debug_assert_eq!` is compiled out of release builds: nothing is logged
    // and nothing allocates on this per-event path (the formatting runs only on a failure).
    debug_assert_eq!(
        venues.len(),
        1 + extra_engines.len(),
        "one venue block per engine, primary first: the order loop below zips them"
    );
    for (at, (e, block)) in
        std::iter::once(engine).chain(extra_engines.iter().map(|(_, e)| e)).zip(venues).enumerate()
    {
        windows.publish(at, e, &block.account, mount_of, mounts_epoch, &mut orders);
    }
    orders
}

/// The registry order at `index` of `e` as published, its account `account` (its engine's block's) and its live minting
/// mount as `mount_of` answers it by the order's number and key (`None`: no owner is named, nothing asked), built anew;
/// `None` past the end. Only [`super::OrderWindows::publish`] calls it, for an order written since its last view.
pub(super) fn order_view<C: ExecutionClient>(
    e: &Engine<C>,
    account: &Option<vike_model::accounts::account_keys::AccountLabel>,
    index: usize,
    mount_of: Option<
        &dyn Fn(
            Option<vike_execution::OrderCoreId>,
            vike_model::orders::client_id::OrderIdKey,
        ) -> Option<vike_model::MountId>,
    >,
) -> Option<OrderView> {
    let (order_client_id, mo) = e.registry.get_index(index)?;
    let error = order_rejection(e, &order_client_id, mo.status);
    Some(OrderView {
        // The order's key, the venue and the symbol: `Copy`s of the core's own typed names, nothing rendered or
        // allocated (a reader renders the key through the snapshot's `order_sessions`, off the fold).
        order_client_id,
        venue: vike_model::Named::Known(e.venue),
        // `None` for the default account (every node today): a `Copy`.
        account: *account,
        symbol: mo.request.symbol,
        side: mo.request.side,
        qty: mo.request.qty,
        order_type: mo.request.order_type.clone(),
        price: mo.request.price,
        trigger_price: mo.request.trigger_price,
        status: mo.status,
        venue_order_id: mo.venue_order_id.clone(),
        filled_qty: mo.filled_qty,
        average_fill_price: mo.average_fill_price,
        // One `Copy` of an `Option` per order (decision 0140), no allocation.
        data_delay: mo.request.data_delay,
        // The refusal travels as its error alone (its words kept by value), no words beside it (SPEC_NO_TEXT §5).
        error: error.cloned(),
        pending_price: order_pending_price(e, &order_client_id, mo.status),
        // Two `Copy`s of an `Option` per order, no allocation.
        trail: mo.request.trail,
        limit_offset: mo.request.limit_offset,
        // The attributes wave's four: `Copy`s of an `Option` each (no `Box`, no `String`), no allocation.
        attributes: mo.request.attributes,
        trail_percent: mo.request.trail_percent,
        adjust: mo.request.adjust,
        release: mo.request.release,
        // A `Copy` of an `Option` too: zero is a HIDDEN order.
        display_quantity: mo.request.display_quantity,
        // The flag as sent (a `Copy`), and the live mount that minted the order off the core's facts (`None` for an
        // operator's order and on a node with no mount): the per-owner closing law's readings.
        reduce_only: mo.request.reduce_only,
        mount: mount_of.and_then(|of| {
            of(e.registry.handle(index).and_then(|h| h.order_core_id), order_client_id)
        }),
    })
}

/// `OrderView::error` of an order in `status` (`Engine::rejection`): read off the engine's side table in one lookup,
/// so it moves without a registry write (a newer refusal evicts it). Cold: only a refused order (or a live one whose
/// last modify was refused) has an entry; the lookup is a no-op while the table is empty.
pub(super) fn order_rejection<'e, C: ExecutionClient>(
    e: &'e Engine<C>,
    order_client_id: &vike_model::orders::client_id::OrderIdKey,
    status: vike_model::OrderStatus,
) -> Option<&'e vike_errors::KeptError> {
    if matches!(status, vike_model::OrderStatus::Rejected | vike_model::OrderStatus::Denied)
        || status.is_modifiable()
    {
        e.rejection(order_client_id)
    } else {
        None
    }
}

/// `OrderView::pending_price` of an order in `status`: read off the engine's side table and judged on its clock, so it
/// moves without a registry write. Cold: a modify in flight; one `is_empty` test per order while none is, which is
/// nearly always, and no allocation either way.
pub(super) fn order_pending_price<C: ExecutionClient>(
    e: &Engine<C>,
    order_client_id: &vike_model::orders::client_id::OrderIdKey,
    status: vike_model::OrderStatus,
) -> Option<f64> {
    if status.is_modifiable() { e.pending_modify_price(order_client_id) } else { None }
}

/// The margin half of one engine's `VenueBlock`, handed from `margin_figures` to the
/// position views and the block: Copy scalars, so the hand-off allocates nothing.
#[derive(Clone, Copy)]
struct MarginFigures {
    margin_on: bool,
    margin_used: f64,
    free_buying_power: f64,
    margin_ratio: f64,
    cross_notional_total: f64,
    pool_equity: f64,
}

/// How many route keys [`accounts_epoch_of`] sorts in a STACK array before it falls
/// back to a heap `Vec`, the only path it had before. `build` hands it one key per engine, and the core's
/// publish whenever an engine's key moved (`AccountsEpochCache`), so this is sized for the
/// shapes that exist: one engine per armed venue, up to the whole of `vike_model::VENUES` armed at
/// once (fourteen venues when this was sized). A core holding more engines than this (the
/// account-routing design's many-accounts-per-venue scale) takes the pre-buffer path, one `Vec` per
/// derivation, unchanged rather than slower.
///
/// ⚠ Raising it is not free on the common path: the array is initialized WHOLE on every call, a
/// one-engine core included, so the cost grows with this number and not with the engine count.
pub(super) const ACCOUNTS_EPOCH_STACK_KEYS: usize = 16;

/// [`accounts_epoch_of`]'s digest over keys it SORTS IN PLACE: `0` for an empty set,
/// otherwise FNV-1a over the NUL-terminated keys in sorted order, mapped off `0`. Equal keys are
/// equal bytes, so the unstable sort cannot make the order of two of them show in the value.
fn epoch_digest<K: EpochKey>(keys: &mut [K]) -> u64 {
    if keys.is_empty() {
        return 0;
    }
    // a word's bytes in order: the order a `&str` sorts in
    keys.sort_unstable_by(|a, b| a.epoch_bytes().cmp(b.epoch_bytes()));
    // FNV-1a, 64-bit, from `vike_utility::fnv`, whose algorithm is frozen: never
    // `std::hash::DefaultHasher`, which is documented as not stable across Rust releases, while
    // this value is compared across a node RESTART — which is also a node UPGRADE. A toolchain
    // bump must not read as an account-set change. Each key is followed by its NUL terminator.
    let mut digest = vike_utility::fnv::Fnv1a64::new();
    for key in keys.iter() {
        for b in key.epoch_bytes() {
            digest.write(&[b]);
        }
        digest.write(&[0]);
    }
    let h = digest.finish();
    if h == 0 { 1 } else { h }
}
