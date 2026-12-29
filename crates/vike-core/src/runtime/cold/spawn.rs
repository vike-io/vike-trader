//! Spawning the single-writer core thread (`spawn_core`, the cross-venue `spawn_core_multi`,
//! `spawn_core_without_accounts`), the placeholder engine of an account that did not start, and the account key a
//! mount names.

use super::*;

/// Spawn the single-writer core thread owning `engine`.
///
/// How often: once per core thread started (a process start).
pub fn spawn_core<C: ExecutionClient + Send + 'static>(
    engine: Engine<C>,
    config: CoreConfig,
) -> CoreHandle {
    spawn_core_multi(engine, Vec::new(), config)
}

/// The account key of the PLACEHOLDER a core with no account holds at index 0 ([`spawn_core_without_accounts`]):
/// `Venue::User`'s default account (the book with no venue behind it), held by a STAND-IN
/// (`vike_execution::Engine::stand_in`), so no lookup by an account's route key ever reaches it. The placeholder IS
/// a stopped engine: a journaled copy of it (this key and `vike_execution::EngineSnapshot::stand_in`; a build before
/// journal format 40 wrote the word `no-account#stopped`, `vike_execution::NO_ACCOUNT_WORD`) is skipped at INFO by the
/// boot restore and names no re-admission target.
pub const NO_ACCOUNT_ROUTE_KEY: AccountRef = AccountRef::sole_account_of(vike_model::Venue::User);

/// **Spawn a core in which NO account runs yet**: a box whose every account failed at its adapter start must not
/// exit (the owner, 2026-11-15). Index 0 holds a PLACEHOLDER: an engine on no venue, under [`NO_ACCOUNT_ROUTE_KEY`],
/// with no capital (seed 0), STOPPED from birth (`assemble_core` lists it in `CoreCold::placeholders`), so the
/// core is in the state a core whose primary account was stopped is in (decision 0169 item 7): an order that reaches
/// it is refused terminally (`ACCOUNT_NOT_RUNNING`), the published totals and the drawdown latch follow the first LIVE engine,
/// and every account joins by `AccountChange::AddEngine` (appended after `placeholders`), a mount whose strategy
/// arrives later by `AccountChange::AddMounts`. `placeholders` are the [`not_running_placeholder`]s of the accounts
/// the node's mounts trade, at index 1 on, with no capital. `client` is the primary placeholder's: the core never
/// sends it an order, so a no-op client (`crate::replay::ExecutionClientJournalReplay`) serves; it fixes `C`, the
/// type of the engines that join.
///
/// Nothing on the fold changes: the placeholder is a tombstone every per-event path already skips.
///
/// How often: once per process start that found no account running.
pub fn spawn_core_without_accounts<C: ExecutionClient + Send + 'static>(
    client: C,
    placeholders: Vec<Engine<C>>,
    mut config: CoreConfig,
) -> CoreHandle {
    let primary = placeholder_engine(client, "", NO_ACCOUNT_ROUTE_KEY);
    config.seed_cash = 0.0; // the primary's seed: a placeholder holds no capital
    spawn_core_multi(primary, placeholders.into_iter().map(|p| (0.0, p)).collect(), config)
}

/// **The engine a strategy mount on an account that did NOT start is bound to** (decision 0305, ruling 3): the
/// mount starts, hears `Halted` with `AccountNotRunning` and the account's block (`CoreConfig::not_running`), and
/// every order it sends is `Denied` before the mint. An engine on the account's `venue` and `symbol` with no book
/// and no capital (append it with seed 0), STOPPED from birth (`assemble_core` lists every one in
/// `CoreCold::placeholders`), under the account's own key `account`, a STAND-IN (`vike_execution::Engine::stand_in`):
///
/// * no lookup by the account's route key reaches it (an operator's order still meets `refuse_unheld_account`), and
///   the mount resolves to it only while no engine of the account exists (`assemble.rs`'s `mount_engine_resolution`);
/// * `CoreThread::write_snap` never journals it, so its EMPTY book never replaces the account's restore base: that
///   book is held for the account's join (`late_join.rs`'s `AwaitingRestore`) and rides every `Snapshot`, and a record
///   it produces (a halted mount's cancel, the latch's flatten) names the ACCOUNT's key (`CoreThread::account_key`);
/// * a restored order of the account gets no row to it: the row is owed (`AwaitingRestore::rows`) and written onto
///   the account's engine at its start, so no fill, held release or lifecycle event of it folds into the placeholder;
/// * the tradehub's publish carries no block of it (`crates/vike-tradehub/src/publish.rs`'s `current_venue_blocks`);
/// * the account's start (`AccountChange::AddEngine`) appends its real engine with the journaled book restored, and
///   rebinds the mount to it (`account_change.rs`'s `add_engine_hot`).
///
/// `client` is never sent an order: a no-op client serves.
///
/// `account` is the mount's account, typed once by the caller where the mount's words enter: a mount may name a word
/// that is no venue (an account no arming row names, decision 0305's ruling 3 starts its mount all the same), and the
/// caller then names `Venue::User`'s account of that label, the book with no venue behind it (`mount_venue`).
///
/// How often: once per account that did not start, per core built over it (a live start, a replay).
pub fn not_running_placeholder<C: ExecutionClient>(
    client: C,
    account: AccountRef,
    symbol: &str,
) -> Engine<C> {
    placeholder_engine(client, symbol, account)
}

/// **The venue a MOUNT's word names, for the account key it trades on**: the venue, or `Venue::User` (the book with
/// no venue behind it) for a word that names none. Read ONCE where a mount's words enter (its resolution, its
/// placeholder), so the key it yields is the one both sides build.
///
/// How often: once per mount whose words are resolved at assembly (its engine resolution, its placeholder); never
/// per bar.
pub(crate) fn mount_venue(word: &str) -> vike_model::Venue {
    vike_model::Venue::from_word(word).unwrap_or(vike_model::Venue::User)
}

/// **The label `key` is an account of `venue` by** (its venue compared with `venue` as a value), `None` when the key
/// is another venue's: what reading the key's word back through
/// `vike_model::accounts::account_keys::label_of_route_key` answered, with no word rendered or read.
///
/// How often: once per emulated order, held release, journaled label, POSITION WITHOUT STOP line or restored order
/// that asks an account's label on a venue.
pub(crate) fn label_on_venue(
    key: AccountRef,
    venue: vike_model::Venue,
) -> Option<vike_model::accounts::account_keys::AccountLabel> {
    (key.venue == venue).then_some(key.label)
}

/// **The account key a mount (or a leg) names**: its venue (a word read through [`mount_venue`]) and its label, the
/// default account when it names none. The one composition of a mount's account, so a mount resolves, waits and
/// rebinds under the key its placeholder carries.
///
/// How often: once per mount start or rebind, and once per order or read of a mount whose leg names an account of
/// its own; never for a mount with no such leg.
pub(crate) fn mount_account(
    venue: vike_model::Venue,
    account: Option<vike_model::accounts::account_keys::AccountLabel>,
) -> AccountRef {
    AccountRef { venue, label: account.unwrap_or_default() }
}

/// **Whether `engine` at routing `index` is a PLACEHOLDER**: a STAND-IN extra ([`not_running_placeholder`]), or the
/// primary STAND-IN under [`NO_ACCOUNT_ROUTE_KEY`]. A PRIMARY stand-in under another key is the journal's tombstone of a
/// stopped primary (`CoreThread::write_snap`), which a replay core is built over, and no placeholder: it was an
/// account's book. The account a placeholder stands for is its own key.
///
/// How often: once per engine at assembly and at a journal snap, and once per engine per snapshot build of a live
/// run.
pub(crate) fn is_placeholder_engine<C: ExecutionClient>(index: usize, engine: &Engine<C>) -> bool {
    engine.stand_in && (index != 0 || engine.route_key == NO_ACCOUNT_ROUTE_KEY)
}

/// An engine with no book, no capital and no limits, standing in for `account`.
///
/// How often: once per placeholder built: a start with no account, or an account that did not start.
fn placeholder_engine<C: ExecutionClient>(
    client: C,
    symbol: &str,
    account: AccountRef,
) -> Engine<C> {
    let venue = account.venue;
    let mut placeholder = Engine::new(
        vike_execution::Account::new(1.0, venue, None, BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        client,
        venue,
        symbol,
    );
    placeholder.route_key = account;
    placeholder.stand_in = true;
    placeholder
}

/// What a core's engines take from its `config` before `assemble_core` (each extra its own seed): the live spawn's
/// ([`spawn_core_multi`]) and the history stepper's (`crate::history::CoreStepper::new`).
///
/// How often: once per core built: a live spawn, or a history stepper's `new`.
pub(crate) fn prepare_engines<C: ExecutionClient>(
    engine: &mut Engine<C>,
    extra_engines: &mut [(f64, Engine<C>)],
    config: &CoreConfig,
) {
    // Off the hot path: the first interning builds the process table, so it is done here, before the core thread
    // spawns and before any venue feed connects, and the first live fill or quote never pays for it.
    vike_model::events::prewarm_interner();

    // applied-fill capture (Strategy::on_fill delivery) only when a strategy is mounted,
    // so a GUI-only engine never grows the buffer
    engine.collect_applied_fills = config.strategy.is_some() || !config.extra_mounts.is_empty();
    engine.equity_seed = config.seed_cash;
    // The ONE resolver-config source (`CoreConfig::price_config`), imposed on every engine's own
    // `price_config` so the exec-internal decision sites (the pre-trade gate) read the SAME knobs
    // the snapshot/sampler/watchdog pass explicitly. Like `equity_seed`, config-not-state:
    // re-imposed here on restore too.
    engine.price_config = config.price_config;
    // Same config-not-state discipline for the account mark-slot ownership windows (streamed AND
    // reconcile): the law lives in `Account::set_mark_from`, so both knobs have to reach every
    // Account the core folds.
    engine.account.set_mark_staleness_ms(config.mark_staleness_ms);
    engine.account.set_reconcile_staleness_ms(config.reconcile_mark_staleness_ms);
    // ...and the trade-id window each `Snapshot` keeps, from the node's reconcile read-back (`None`: each engine's own).
    if let Some(lookback_ms) = config.reconcile_lookback_ms {
        engine.size_fill_window(lookback_ms);
    }
    for (seed, e) in extra_engines.iter_mut() {
        e.equity_seed = *seed;
        e.price_config = config.price_config;
        e.account.set_mark_staleness_ms(config.mark_staleness_ms);
        e.account.set_reconcile_staleness_ms(config.reconcile_mark_staleness_ms);
        if let Some(lookback_ms) = config.reconcile_lookback_ms {
            e.size_fill_window(lookback_ms);
        }
    }
}

/// Cross-venue entry: ONE core thread driving the primary engine plus one engine per extra account (another
/// venue's, or a second account of one venue), each `(seed_cash, engine)` with its own `Account` and `RiskGate`.
/// An event reaches its engine through `cold/ingest.rs`'s `route_event`, an order through `hot/routing.rs`'s
/// `route_of_venue`, an order's lifecycle replies by its engine row (`OrderFacts::row`), and a mount binds to the
/// engine of the account it names (`assemble.rs`'s `mount_engine_resolution`).
/// Use `C = Box<dyn ExecutionClient<Sessions = S> + Send>` (the host's table type `S`) for heterogeneous venue adapters.
///
/// How often: once per core thread started (a process start, or a replay's core).
pub fn spawn_core_multi<C: ExecutionClient + Send + 'static>(
    engine: Engine<C>,
    extra_engines: Vec<(f64, Engine<C>)>,
    config: CoreConfig,
) -> CoreHandle {
    spawn_core_recording(engine, extra_engines, config, None)
}

/// [`spawn_core_multi`] of a core that states what its accounts book for the tail it folds onto
/// `closed_tail_recorder` (`CoreCold::closed_tail_recorder`): the refold's replay core
/// (`crates/vike-core/src/replay/refold.rs`'s `run_replay_core`) hands `Some`, every other core is `spawn_core_multi`'s,
/// with `None`. A parameter and no `CoreConfig` field: the config sits in the hot struct, whose size is fenced.
/// How often: once per core.
pub(crate) fn spawn_core_recording<C: ExecutionClient + Send + 'static>(
    mut engine: Engine<C>,
    mut extra_engines: Vec<(f64, Engine<C>)>,
    mut config: CoreConfig,
    closed_tail_recorder: Option<
        std::sync::mpsc::Sender<vike_journal::fold::TradeClosedTailBooked>,
    >,
) -> CoreHandle {
    // a history core's rule alone (`CoreConfig::rests_reduce_only_while_flat`): no live broker rests such an order
    assert!(
        !config.rests_reduce_only_while_flat,
        "rests_reduce_only_while_flat is a backtest rule (the owner's ruling of 2026-11-10)"
    );
    prepare_engines(&mut engine, &mut extra_engines, &config);
    let watchdog_timeout = config.submit_ack_timeout; // copy out before `config` moves into CoreThread
    let deadman_timeout = config.deadman.as_ref().map(|c| c.timeout); // ditto — waker cadence below
    // The LINK dead-man's grace joins the SAME waker fold below: an idle core (an armed venue whose
    // link died is, by construction, a core receiving nothing from it) must still reach the
    // drain-loop boundary on cadence, or the sweep that trips the switch never runs.
    let link_deadman_grace = config.link_deadman.as_ref().map(|c| c.grace);
    // …and so does the price-only sweep's interval (an idle core must still reach the boundary on cadence).
    let price_only_interval = config.price_only.as_ref().map(|c| c.sweep_interval);
    // The managed-GTD sweep and the periodic portfolio snapshot ride the SAME boundary waker (no thread of their
    // own). The portfolio one counts only when a journal exists, as its arm condition does (`arm_boundary_timers`):
    // no journal, no timer, nothing to wake for.
    let gtd_interval = config.gtd_sweep;
    let portfolio_snap_interval = config.journal.as_ref().and(config.portfolio_snapshot_interval);
    let inflight_interval = config.inflight_confirm; // the in-flight confirm's waker cadence below
    let (tx, rx) = mpsc::channel::<Ingest>(config.ingest_capacity);
    let market = Arc::new(MarketConflation {
        state: Mutex::new(MarketConflationState::default()),
        drops: AtomicU64::new(0),
    });
    let snapshot = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        engine.venue.word(),
        &engine.symbol,
        engine.registry.sessions().clone(),
    )));
    let rejected = Arc::new(AtomicU64::new(0));

    // The composition root's steps over the journaled books (`CoreConfig::restored_engine_steps`), opened where the
    // client type is known to be 'static, run here over the boot's books against the engines this core holds, and
    // kept for a late join's book (`late_join.rs`): one function at both.
    let restore_steps = super::late_join::open_restored_engine_steps::<C>(
        config.restored_engine_steps.take(),
        &mut config.restore_notes,
    );
    if let Some(run) = restore_steps {
        let engines: Vec<&Engine<C>> =
            std::iter::once(&engine).chain(extra_engines.iter().map(|(_, e)| e)).collect();
        run(&mut config.restored_engines, &engines);
    }
    let mut core = assemble_core(
        engine,
        extra_engines,
        config,
        Arc::clone(&market),
        Arc::clone(&snapshot),
        Arc::clone(&rejected),
    );
    // The one place the client type is known to be 'static: the door `Ingest::Accounts` is opened with.
    core.cold.engine_door = Some(super::account_change::engine_of_parcel::<C>);
    core.cold.restore_steps = restore_steps;
    core.cold.closed_tail_recorder = closed_tail_recorder;
    // the boot's mounts start WARM (`warm_start.rs`); a replay core runs no strategy
    if !core.hot.config.replay_core {
        core.warm_due_at_boot();
    }
    // A waiting moment wakes its own core at its timeout (`moment.rs`); a WEAK sender, so it never keeps the lane
    // open (the waker below's linchpin).
    core.cold.self_wake = Some(tx.downgrade());
    let journal_durable_watch =
        core.cold.journal.as_ref().map(vike_journal::Journal::durable_watch);
    // An order command's sender wakes the write thread ahead of the order's fence; a replay core fences nothing
    // (`CoreThread::journal_send_fence`), so nothing wakes its scratch journal's thread either.
    let journal_writer = match core.cold.journal.as_ref() {
        Some(journal) if !core.hot.config.replay_core => Some(journal.write_fence()),
        _ => None,
    };
    // The session is recorded BEFORE the core thread can mint an id under it (a strategy may order as soon as it runs).
    if let Some(record) = core.hot.config.order_client_id_session_recorder.take() {
        let (session, sequence) = core.hot.order_client_id_gen.state();
        record(&session, sequence);
    }
    let order_client_id_session: Arc<str> = core.hot.order_client_id_gen.session_str().into();
    // the core's one table, the primary's, by its render face: a host opens it to parse (the fence's P9)
    let order_sessions: Arc<dyn OrderSessionsRender> = core.hot.engine.registry.sessions().clone();
    let bar_lanes = Arc::clone(&core.cold.bar_lanes.get_or_insert_with(Box::default).registry);
    let tick_lanes = core.tick_lanes();
    let join = std::thread::Builder::new()
        .name("th-core".into())
        .spawn(move || {
            // Opt-in HFT pinning (`config.pin_cores` = `core:N`): keep the single-writer hot hop on a
            // fixed core. No-op unless the row names the `core` role — the default desktop path.
            vike_utility::affinity::pin_current_thread(
                vike_utility::affinity::Role::Core,
                "th-core",
            );
            core.run(rx)
        })
        .expect("spawn th-core");

    // The opt-in boundary WAKER thread. A WEAK sender is the linchpin: it does NOT keep the ingest channel open, so
    // the core's "every sender dropped -> break" clean exit still fires, and the thread exits when `upgrade()`
    // returns `None`. `Ingest::Watchdog` is a NO-OP in `dispatch`: every sweep runs at the drain-loop boundary off
    // the `TimerWheel`, and the waker only guarantees an idle core reaches that boundary on cadence. The tick is the
    // SMALLEST half-interval among the enabled cadences, so every sweep fires on time. Never spawned when none is
    // enabled (the default), so zero idle cost.
    let waker_tick = [
        watchdog_timeout,
        deadman_timeout,
        link_deadman_grace,
        price_only_interval,
        gtd_interval,
        portfolio_snap_interval,
        inflight_interval,
    ]
    .into_iter()
    .flatten()
    .map(|t| (t / 2).max(Duration::from_millis(50)))
    .min();
    if let Some(tick) = waker_tick {
        let weak = tx.downgrade();
        std::thread::Builder::new()
            .name("th-core-watchdog".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(tick);
                    match weak.upgrade() {
                        Some(tx) => {
                            // Full = a wake is already queued; Closed = shutting down.
                            let _ = tx.try_send(Ingest::Watchdog);
                        }
                        None => break,
                    }
                }
            })
            .expect("spawn th-core-watchdog");
    }

    CoreHandle {
        ingest: tx,
        market,
        snapshot,
        rejected,
        join,
        journal_durable_watch,
        journal_writer,
        order_client_id_session,
        order_sessions,
        bar_lanes,
        tick_lanes,
    }
}
