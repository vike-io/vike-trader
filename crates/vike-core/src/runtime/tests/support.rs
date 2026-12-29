//! The white-box test support of `crate::runtime`: ONE spelling of the synchronous `CoreThread`
//! assembly that the runtime's in-crate test modules had each re-typed — the engine, the `MarketConflation`
//! market slot, the `ArcSwap` snapshot cell and the rejected-command counter `spawn_core` builds,
//! handed to `assemble_core` with no OS thread — plus the one read every multi-mount test made of
//! the order client id attribution map.
//!
//! Declared ONCE, in `crates/vike-core/src/runtime/mod.rs`, as a `#[cfg(test)]` module behind a
//! `#[path]`, so no production build compiles it. Every item is `pub(super)`: anything under
//! `crate::runtime` — `apply`'s and `safe_state_tests`' child modules included — names it as
//! `crate::runtime::test_support::NAME`. The items need the crate-private `assemble_core` and
//! `CoreThread`, which is why they cannot live in the integration kit
//! (`crates/vike-core/tests/support/mod.rs`) or in `vike_execution::testing`. Before this file each copy
//! said it was "duplicated rather than shared because a private helper in a sibling test module is
//! not reachable from here"; this module is the shared home they lacked.
//!
//! # The contract: every builder fixes its DEFAULTS, and says which
//!
//! The contract of `vike_marketdata::test_support`, applied to this crate's vocabulary. A builder
//! takes only what its callers vary and pins everything else to the value its own doc names, so a
//! hand-written copy may be replaced by the builder exactly when its signature AND every pinned value
//! match. A test that READS a pinned value — a venue string, a multiplier, a `BalanceMode`, a risk limit —
//! keeps building that engine itself, so the value it depends on stays visible at its own site.
//! Where two shapes differ in one pinned value, each gets its own NAME, never one builder with a
//! default that is wrong for half its callers.
//!
//! ⚠ **A change to a default here moves every test that takes it, at once.** That is the cost of one
//! spelling, and this paragraph is the only guard against it: no test asserts that a default is
//! unread, only that the scenarios which DO read one build their engine by hand. Widening a default
//! is a change to every caller, so give the new shape a new name instead.
//!
//! # What is deliberately NOT here
//!
//! - The wrappers whose SUBJECT is their difference. They stay in their own files and build ON this
//!   one: `apply`'s `test_core_with` (any client, extra engines), `reconcile_held_tests`' one-venue `1_000`
//!   `core`, `link_deadman_tests`' two-venue `core_with_venues` with its `StepClock`,
//!   `drawdown_latch`'s `drawdown_core_with_venue_wallet`, and the route-key engines of `route_key_tests`
//!   and `mount_account_tests`.
//! - The integration kit's twin of [`sim_engine_with`] (`crates/vike-core/tests/support/engines.rs`'s
//!   `sim_engine_with`, same name, same signature, same defaults): the two small copies are accepted
//!   rather than shared. A `src/` file may not include one under `tests/` (the direction
//!   `xtask/src/ci/graph.rs`'s `is_test_target_source` classifies by path), and lifting the shape
//!   into `vike_execution::testing` is a coordinated shared-home change of its own.
//! - What needs no crate-private item: the default strategy mount (`mount_of`) and the
//!   `AlwaysSubmitStrategy` double are `crate::testkit`'s, which both test homes reach.
//! - Any clock, scratch directory or compile-time path. Nothing here needs one, and a test that does
//!   keeps it at its own site, where the gates that police those reads can name it.

use super::*;
use vike_execution::Account;
use vike_execution::testing::RecordingClient;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_risk::RiskGate;

/// One engine on the sim venue driving `client` — the shape every white-box core here starts from.
///
/// DEFAULTS: venue `"sim"`, symbol `"BTCUSDT"`, contract multiplier `1.0` on an account labelled `"sim"` (so
/// `route_key` is `"sim"` too), `BalanceMode::Delta`, and `RiskLimits::new()` — every limit
/// disarmed, `max_orders_per_window` among them. A test whose subject is one of those builds its
/// engine itself.
pub(super) fn sim_engine_with<C: ExecutionClient<Sessions = vike_order_sessions::OrderSessions>>(
    client: C,
) -> Engine<C> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine
}

/// Assemble a `CoreThread` exactly the way [`spawn_core`] does, minus the OS-thread spawn — so a
/// private method like [`CoreThread::enter_safe_state`] can be driven synchronously ON THE TEST
/// THREAD. That matters for `#[traced_test]`: its subscriber is a thread-local default, so the
/// fault event must fire on this thread to be captured.
///
/// DEFAULTS: a fresh `MarketConflation` market slot with zero drops, a snapshot cell holding
/// `CoreSnapshot::empty` for `primary`'s own venue and symbol, and a rejected-command counter at
/// zero — what `spawn_core` builds. `primary`, `extras` and `config` reach `assemble_core` as given.
pub(super) fn core_of<C: ExecutionClient>(
    primary: Engine<C>,
    extras: Vec<(f64, Engine<C>)>,
    config: CoreConfig,
) -> CoreThread<C> {
    let market = Arc::new(MarketConflation {
        state: Mutex::new(MarketConflationState::default()),
        drops: AtomicU64::new(0),
    });
    let snapshot = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        primary.venue.word(),
        &primary.symbol,
        vike_order_sessions::test_support::table(),
    )));
    assemble_core(primary, extras, config, market, snapshot, Arc::new(AtomicU64::new(0)))
}

/// [`core_of`] over one [`sim_engine_with`] `RecordingClient` engine and a caller-supplied
/// [`CoreConfig`] — for the tests that need what `CoreConfig::default()` does not allow: a mounted
/// strategy plus `readiness_gate`, a pre-set `deadman`, the `oco_cancel_sibling_on_dead_exit` knob,
/// a `state_dir`, a strategy factory, mount budgets.
///
/// DEFAULTS: those of [`sim_engine_with`], a fresh `RecordingClient` (it records but emits nothing
/// of its own, so an accepted order RESTS until a test says otherwise), and no extra engine. Every
/// config field the caller does not set stays at its inert default.
pub(super) fn core_with(config: CoreConfig) -> CoreThread<RecordingClient<OrderSessions>> {
    core_of(sim_engine_with(RecordingClient::<OrderSessions>::default()), Vec::new(), config)
}

/// [`core_with`] over `CoreConfig::default()`.
///
/// DEFAULTS: those of [`core_with`], and every config field at its default — no mount, no journal,
/// no dead-man, no budget.
pub(super) fn test_core() -> CoreThread<RecordingClient<OrderSessions>> {
    core_with(CoreConfig::default())
}

/// The order client id `mount_index` owns — the strategy-submit path files it under that mount.
///
/// ⚠ The three copies this replaced said "its first, in insertion order", and `order_client_id_mount` is a
/// `HashMap`: with more than one order client id attributed to the mount this answers ONE of them, not the
/// first. Every caller asks right after driving its mount into a single submit, where the two agree.
/// Panics when the mount has submitted nothing — for these callers that is the defect under test.
pub(super) fn order_client_id_of(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    mount_index: usize,
) -> OrderClientId {
    core.hot
        .orders
        .names_where(|f| f.mount == Some(mount_index))
        .into_iter()
        .next()
        .expect("mount submitted at least one order")
}

/// The order client id `text`: the white-box tests' one spelling of a typed id (`crate::runtime` imports it, so
/// every test module's `use super::*` names it).
pub(super) fn oid(text: &str) -> OrderClientId {
    OrderClientId::new(text)
}

/// The id words of every line a dying protective exit says (`cold/contingency.rs`'s dead-exit drive): what a test
/// reads where it looked for the words "died unfilled".
pub(super) fn dead_exit_notes() -> [&'static str; 6] {
    [
        NoteCoreContingencyId::DeadExitSiblingDroppedHeld.word(),
        NoteCoreContingencyId::DeadExitSiblingCanceled.word(),
        NoteCoreContingencyId::DeadExitSiblingsCanceled.word(),
        NoteCoreContingencyId::DeadExitStopKept.word(),
        NoteCoreContingencyId::DeadExitNoSibling.word(),
        NoteCoreContingencyId::DeadExitKeptNotStop.word(),
    ]
}

/// The code of the newest ring line when that line is a runtime note (its id word, its twin the note's code), else
/// `None`: what a test reads where it read the newest line's words.
pub(super) fn last_said<C: ExecutionClient>(
    core: &CoreThread<C>,
) -> Option<vike_errors::ErrorCode> {
    let line = core.hot.recent.back()?;
    let vike_execution::RecentLine::Runtime { says } = &core.cold.recent_notes.back()?.line else {
        return None;
    };
    let code = says.code();
    (code.id == word_id(line)).then_some(code)
}

/// The notes `core`'s ring says itself (each `RecentLine::Runtime` twin's id and params), oldest first: what a test
/// decides on, the line being the id alone (`CoreThread::say_note`).
pub(super) fn said<C: ExecutionClient>(core: &CoreThread<C>) -> Vec<vike_errors::ErrorCode> {
    core.cold
        .recent_notes
        .iter()
        .filter_map(|n| match &n.line {
            vike_execution::RecentLine::Runtime { says } => Some(says.code()),
            _ => None,
        })
        .collect()
}

/// The errors the typed twins of `core`'s `kind` lines carry, oldest first (`RecentLine::Order`): where a refusal
/// whose line names only its order says why.
pub(super) fn twin_errors<C: ExecutionClient>(
    core: &CoreThread<C>,
    kind: vike_model::events::EventKind,
) -> Vec<Option<vike_errors::ErrorCode>> {
    core.cold
        .recent_notes
        .iter()
        .filter_map(|n| match &n.line {
            vike_execution::RecentLine::Order { kind: k, error, .. } if *k == kind => {
                Some(error.as_deref().map(vike_errors::KeptError::code))
            }
            _ => None,
        })
        .collect()
}

/// The params of `code` that name something, in order (an id, a symbol, a verb, a venue's word): what a test finds a
/// name among (`vike_errors::ParamValue::named`).
pub(super) fn texts(code: &vike_errors::ErrorCode) -> Vec<String> {
    code.params().iter().filter_map(vike_errors::ParamValue::named).collect()
}

/// Publish through the real guarded path and return the snapshot that landed in the cell.
pub(super) fn publish_now(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
) -> std::sync::Arc<vike_execution::CoreSnapshot> {
    core.publish_guarded();
    core.cold.snapshot.load_full()
}

/// The signed `BOTH` size the engine at routing index `index` holds under the position key
/// `(key, symbol)`, `0.0` when it holds none — the one read of a book's size the routing and
/// reconcile suites each spelled (their `held`/`held_quantity` pin the key or the symbol on top of it).
pub(super) fn held_at(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    index: usize,
    key: &str,
    symbol: &str,
) -> f64 {
    let account = &core.engine(index).account;
    vike_model::Venue::from_word(key)
        .and_then(|venue| {
            let instrument = vike_model::InstrumentKey::new(venue, symbol);
            account.positions.get(&(instrument, vike_model::events::PositionSide::Both))
        })
        .map(|p| p.size)
        .unwrap_or(0.0)
}

/// Phases P3 to P7 of `CoreThread::fold_moment` (the closing price, the account checks, the conditionals, the
/// strategies, the close fills) for the last bar of `history`, driven by hand over that history rather than the series' own, with
/// what a filed series would hand them: the key's instrument typed (`CoreSeries::key`) and
/// the venue's sole-account engine (`CoreThread::series_route`), resolved here.
pub(super) fn drive_bar<C: ExecutionClient>(
    core: &mut CoreThread<C>,
    key: &vike_model::SeriesKey,
    history: &crate::BarHistory,
) {
    let instrument = key.instrument;
    let route = core.engine_index_for_route_key(
        vike_model::accounts::account_keys::AccountRef::sole_account_of(instrument.venue),
    );
    let id = core.series_id(*key);
    if let Some(bar) = core.moment_mark(id, instrument, route, history) {
        core.moment_account_checks(bar.timestamp);
        core.fire_conditionals_on_bar(instrument, bar, None);
        core.moment_steps::<false>(id, instrument.symbol, bar, history);
        core.fill_held_closes(&[]);
    }
}

/// How many verbs [`OrderIntent`] has: [`order_verb_ordinal`]'s range.
pub(super) const ORDER_VERBS: usize = 16;

/// Each [`OrderIntent`] verb's place in a walk of every verb (a rule's verb table walked against the core, decision
/// 0207's amendment of 2026-11-28). Exhaustive with no `_` arm, so a new verb does not compile until every walk that
/// asserts its ordinals cover `0..ORDER_VERBS` walks it too.
pub(super) fn order_verb_ordinal(intent: &OrderIntent) -> usize {
    match intent {
        OrderIntent::Submit(_) => 0,
        OrderIntent::SubmitBatch(_) => 1,
        OrderIntent::Cancel(_) => 2,
        OrderIntent::CancelBatch(_) => 3,
        OrderIntent::Modify { .. } => 4,
        OrderIntent::Confirm(_) => 5,
        OrderIntent::MassCancel { .. } => 6,
        OrderIntent::Flatten { .. } => 7,
        OrderIntent::MarketExit { .. } => 8,
        OrderIntent::Bracket(_) => 9,
        OrderIntent::ArmConditional(_) => 10,
        OrderIntent::DisarmConditional { .. } => 11,
        OrderIntent::Combo(_) => 12,
        OrderIntent::OrderList(_) => 13,
        OrderIntent::Exercise(_) => 14,
        OrderIntent::Rebalance(_) => 15,
    }
}

/// Asserts `walk` holds every [`OrderIntent`] verb exactly once ([`order_verb_ordinal`]).
pub(super) fn assert_every_order_verb_once(walk: &[OrderIntent]) {
    let mut walked: Vec<usize> = walk.iter().map(order_verb_ordinal).collect();
    walked.sort_unstable();
    assert_eq!(walked, (0..ORDER_VERBS).collect::<Vec<_>>(), "every verb is walked, once");
}

/// Every id whose line began `DRAWDOWN LATCH` (a trip or a disarm, of the node or of a group): what a test that read
/// that prefix off the ring decides on now (`notes/risk_notes.rs`).
pub(super) const DRAWDOWN_LATCH_NOTES: [NoteCoreRiskId; 4] = [
    NoteCoreRiskId::LatchTripped,
    NoteCoreRiskId::LatchTrippedGroup,
    NoteCoreRiskId::LatchDisarmed,
    NoteCoreRiskId::LatchDisarmedGroup,
];

/// Every id whose line began `MOUNT BUDGET LATCH`.
pub(super) const MOUNT_BUDGET_NOTES: [NoteCoreRiskId; 4] = [
    NoteCoreRiskId::MountBudgetLatched,
    NoteCoreRiskId::MountFlattenOfferedAgain,
    NoteCoreRiskId::MountFlattenClamped,
    NoteCoreRiskId::MountFlattenSkipped,
];

/// The id number of a catalog id's `word` (any family's `…Id::word()`): what a twin's code carries.
pub(super) fn word_id(word: &str) -> vike_errors::ErrorId {
    vike_errors::ErrorId(vike_utility::fnv::fnv1a64(word.as_bytes()))
}

/// The runtime notes of any family the core said under any of the id `words` (`…Id::word()`), oldest first: the
/// `RecentLine::Runtime` twins of `CoreCold::recent_notes`. A test decides on the id and the typed params (compare
/// the code a note builds, `error_code()`, or read one param with [`param`]), never on a line's words.
pub(super) fn said_notes<C: ExecutionClient>(
    core: &CoreThread<C>,
    words: &[&str],
) -> Vec<vike_errors::ErrorCode> {
    let numbers: Vec<vike_errors::ErrorId> = words.iter().map(|w| word_id(w)).collect();
    core.cold
        .recent_notes
        .iter()
        .filter_map(|n| match &n.line {
            vike_execution::RecentLine::Runtime { says } => Some(says.code()),
            _ => None,
        })
        .filter(|code| numbers.contains(&code.id))
        .collect()
}

/// [`said_notes`] of one id word.
pub(super) fn said_note<C: ExecutionClient>(
    core: &CoreThread<C>,
    word: &str,
) -> Vec<vike_errors::ErrorCode> {
    said_notes(core, &[word])
}

/// `code`'s param `name` (its field's name in the generated directory) as text: a text's or a venue's own, a number's
/// `Display` (`vike_execution::testing::param_text`). Panics when there is none: a test reads what is there.
pub(super) fn param(code: &vike_errors::ErrorCode, name: &str) -> String {
    vike_execution::testing::param_text(code, name)
        .unwrap_or_else(|| panic!("{code:?} carries no text {name}"))
}

/// `code`'s list param `name` (a `vike_errors::List`), item by item (`vike_execution::testing::param_items`).
/// Panics when there is none: a test reads what is there.
pub(super) fn listed(code: &vike_errors::ErrorCode, name: &str) -> Vec<String> {
    vike_execution::testing::param_items(code, name)
        .unwrap_or_else(|| panic!("{code:?} carries no list {name}"))
}

/// The mount refusals the core said of mount `mid` (`NoteCoreMount::Refused`), each as its reason's code.
pub(super) fn mount_refusals<C: ExecutionClient>(
    core: &CoreThread<C>,
    mid: &str,
) -> Vec<vike_errors::ErrorCode> {
    said_note(core, super::NoteCoreMountId::Refused.word())
        .iter()
        .filter(|c| param(c, "mount") == mid)
        .map(|c| nested(c, "reason"))
        .collect()
}

/// `code`'s nested note `name` (a sub-note, a carried refusal): its own code.
pub(super) fn nested(code: &vike_errors::ErrorCode, name: &str) -> vike_errors::ErrorCode {
    vike_execution::testing::nested(code, name)
        .unwrap_or_else(|| panic!("{code:?} carries no note {name}"))
}

/// The figures the render-back suites render a note's figure hole at: zero of both signs, a value `.2` rounds, a huge
/// one and the three that are not finite (which travel as text).
pub(super) const FIGURES: [f64; 7] =
    [0.0, -0.0, 0.125, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// The `k`-th rotation of [`FIGURES`]: field `j` of a note takes `FIGURES[(k + j) % 7]`, so every field meets every
/// figure across `k`.
pub(super) fn figure(k: usize, j: usize) -> f64 {
    FIGURES[(k + j) % FIGURES.len()]
}

/// How many runtime notes the core said that are exactly `code`: its id and every typed param (a note a test builds
/// as its line was meant, `error_code()`).
pub(super) fn said_times<C: ExecutionClient>(
    core: &CoreThread<C>,
    code: vike_errors::ErrorCode,
) -> usize {
    core.cold
        .recent_notes
        .iter()
        .filter(|n| matches!(&n.line, vike_execution::RecentLine::Runtime { says } if says.code() == code))
        .count()
}

/// `code`'s params `names` as text ([`param`]), in that order.
pub(super) fn params_of(code: &vike_errors::ErrorCode, names: &[&str]) -> Vec<String> {
    names.iter().map(|name| param(code, name)).collect()
}

/// Every id whose line began `MOMENT TIMEOUT`, one per cause (`data_notes.rs`).
pub(super) const MOMENT_TIMEOUT_NOTES: [&str; 3] = [
    NoteCoreDataId::MomentDeadline.word(),
    NoteCoreDataId::MomentSuperseded.word(),
    NoteCoreDataId::MomentShutdown.word(),
];

/// Every id whose line began `BOOK ` (moved, moved with no bar, back, silent).
pub(super) const BOOK_NOTES: [&str; 4] = [
    NoteCoreDataId::BookMoved.word(),
    NoteCoreDataId::BookMovedNoBar.word(),
    NoteCoreDataId::BookBack.word(),
    NoteCoreDataId::BookSilent.word(),
];

/// Every id whose line began `INPUT STALE` (its newest bar too old, a bar of open market missing).
pub(super) const INPUT_STALE_NOTES: [&str; 2] =
    [NoteCoreDataId::InputStale.word(), NoteCoreDataId::InputMissing.word()];

/// Every restore note the core said whose line began `RESTORE ` (the restore catalog's ids whose words do), oldest
/// first: what a test that counted those lines decides on now.
pub(super) fn said_restore_lines<C: ExecutionClient>(
    core: &CoreThread<C>,
) -> Vec<vike_errors::ErrorCode> {
    let words: Vec<&str> = NoteCoreRestoreId::ALL
        .into_iter()
        .filter(|id| id.template().starts_with("RESTORE "))
        .map(NoteCoreRestoreId::word)
        .collect();
    said_notes(core, &words)
}

/// The names a restore note's sample lists (its nested `NoteCoreRestoreSample` under `name`: the first of them, the
/// count of the rest in its own param), each as written.
pub(super) fn sampled(code: &vike_errors::ErrorCode, name: &str) -> Vec<String> {
    listed(&nested(code, name), "names")
}

/// The notes `c`'s ring says under any of the reconcile ids `ids`, oldest first, as live codes.
pub(super) fn said_recon<C: ExecutionClient>(
    c: &CoreThread<C>,
    ids: &[crate::runtime::NoteCoreReconId],
) -> Vec<vike_errors::ErrorCode> {
    let words: Vec<&str> = ids.iter().map(|id| id.word()).collect();
    said_notes(c, &words)
}

/// The ring's `RECON booked` notes (`NoteCoreRecon::BookedOwnFills` and its `More` twin), oldest first: each carries
/// its `fills` as param 0 and its shutdown-`seam` count as param 3.
pub(super) fn booked_own_fills<C: ExecutionClient>(
    c: &CoreThread<C>,
) -> Vec<vike_errors::ErrorCode> {
    use crate::runtime::NoteCoreReconId;
    said_recon(c, &[NoteCoreReconId::BookedOwnFills, NoteCoreReconId::BookedOwnFillsMore])
}

/// The refusal `code` carries as its param number `at` (a nested catalog field), `None` for another kind.
pub(super) fn error_at(code: &vike_errors::ErrorCode, at: usize) -> Option<vike_errors::ErrorCode> {
    match code.params().get(at)? {
        vike_errors::ParamValue::Error(nested) => nested.get(),
        _ => None,
    }
}

/// The words `code` carries as its param number `at` (its field's place in the variant): a text, an identity's name,
/// a venue's or an enum value's word (`vike_errors::ParamValue::named`); `None` for a number, a carried error, a list.
pub(super) fn text_at(code: &vike_errors::ErrorCode, at: usize) -> Option<String> {
    code.params().get(at)?.named()
}

/// The count `code` carries as its param number `at`, `None` for another kind.
pub(super) fn uint_at(code: &vike_errors::ErrorCode, at: usize) -> Option<u64> {
    match code.params().get(at)? {
        vike_errors::ParamValue::Uint(n) => Some(*n),
        _ => None,
    }
}

/// The FLAG bits of `CoreThread::rare` (bits 35 to 50, `core_thread.rs`'s `RARE_WORKS_ORDERS` to
/// `RARE_MOUNT_BUDGET`, bit 56, `RARE_RUN_CLOSE_PLAIN`, bit 57, `RARE_FILED_REBALANCE`, bit 58,
/// `RARE_SHARES_PARKED`, and bit 60, `RARE_MOUNT_WARMING`) and the status cache's
/// gate bit (`RARE_STATUS_NOT_ACTIVE`): what the core's shape, phase and status say, not what a container holds (a new core has
/// `RARE_INTAKE_WORK`, a halted one `RARE_STATUS_NOT_ACTIVE`).
/// A test of the containers' bits reads the word without them: `rare & !RARE_FLAGS`.
pub(super) const RARE_FLAGS: u64 = super::core_thread::RARE_STATUS_NOT_ACTIVE
    | super::core_thread::RARE_WORKS_ORDERS
    | super::core_thread::RARE_RELEASING
    | super::core_thread::RARE_MULTI_ACCOUNT
    | super::core_thread::RARE_STEP_TAIL
    | super::core_thread::RARE_MOMENT_TAIL
    | super::core_thread::RARE_TICK_CONDITIONALS
    | super::core_thread::RARE_EXECUTION_REPORTS
    | super::core_thread::RARE_STATUS_TELL
    | super::core_thread::RARE_INTAKE_WORK
    | super::core_thread::RARE_ROW_AFTER_FOLD
    | super::core_thread::RARE_ASSEMBLE_MOMENTS
    | super::core_thread::RARE_MOUNT_SNAP_DUE
    | super::core_thread::RARE_MOUNT_MULTI
    | super::core_thread::RARE_DRAINS_LATE
    | super::core_thread::RARE_MOUNT_REF
    | super::core_thread::RARE_MOUNT_BUDGET
    | super::core_thread::RARE_FILED_REBALANCE
    | super::core_thread::RARE_SHARES_PARKED
    | super::core_thread::RARE_MOUNT_WARMING
    | super::core_thread::RARE_RUN_CLOSE_PLAIN;

/// A recording [`MountTopologyHook`]: what the core asked the mount-topology file to do, in call order, as
/// `"upsert <mount id>"` / `"remove <mount id>"`, and every spec it was handed to record. The file itself is
/// `vike_tradehub_core::mount_topology`'s, which a white-box test here cannot hand the core: this build links a
/// second copy of vike-core through that dev-dependency, so its `MountTopologyHook` is another trait.
/// `failing` answers every call with an error (a full disk).
#[derive(Clone, Default)]
pub(super) struct MountTopologyCalls {
    calls: Arc<std::sync::Mutex<Vec<String>>>,
    specs: Arc<std::sync::Mutex<Vec<vike_execution::MountSpec>>>,
    failing: bool,
}

impl MountTopologyCalls {
    /// A double whose every call fails.
    pub(super) fn failing() -> Self {
        Self { failing: true, ..Self::default() }
    }

    /// The hook for `CoreConfig::mount_topology`, sharing this double's record.
    pub(super) fn hook(&self) -> Option<Box<dyn MountTopologyHook>> {
        Some(Box::new(self.clone()))
    }

    /// Every call so far, oldest first.
    pub(super) fn said(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// Every spec an `upsert` was handed, oldest first.
    pub(super) fn upserted(&self) -> Vec<vike_execution::MountSpec> {
        self.specs.lock().unwrap().clone()
    }

    fn answer(&self) -> std::io::Result<()> {
        if self.failing { Err(std::io::Error::other("the test's full disk")) } else { Ok(()) }
    }
}

impl MountTopologyHook for MountTopologyCalls {
    fn upsert(&self, spec: &vike_execution::MountSpec, _now_ms: i64) -> std::io::Result<()> {
        let id = vike_model::mount_id_with(
            spec.controller_id.as_deref(),
            spec.venue.word(),
            &spec.symbol,
            spec.interval.word().as_str(),
        );
        self.calls.lock().unwrap().push(format!("upsert {id}"));
        self.specs.lock().unwrap().push(spec.clone());
        self.answer()
    }

    fn remove(&self, mount_id: &str) -> std::io::Result<()> {
        self.calls.lock().unwrap().push(format!("remove {mount_id}"));
        self.answer()
    }
}
