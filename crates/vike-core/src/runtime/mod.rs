//! HOT: tests one bit of the rare word on every order of a usual run (`ambiguous_accounts`); no split without an F0.
//! The single-writer live core runtime — plan §1's pinned architecture.
//!
//! One dedicated OS thread ("th-core") owns the [`Engine`] (account, registry, gate,
//! client) and is the ONLY mutator. Everything reaches it through ONE totally-ordered
//! ingest queue, so determinism is by construction, not by locking:
//!
//! - **Exec events** (fills/orders/account/funding/liq): `tokio::mpsc` `send().await` /
//!   `blocking_send` — LOSSLESS, back-pressures the venue task, never the GUI.
//! - **Commands** (GUI → core): `try_send` into the same queue — the GUI thread NEVER
//!   blocks; a full-queue rejection is returned to the caller AND counted in the snapshot
//!   (`counters.commands_rejected_queue_full`) so it can't be silent.
//! - **Market data**: a latest-wins conflation slot + a marker message. The producer
//!   overwrites the slot (drop counter surfaced); at most ONE marker is ever in flight, so
//!   a slow core sees the freshest price without unbounded queueing.
//! - Core side: `blocking_recv()` (no tokio runtime on the hot thread), then an opportunistic
//!   `try_recv` drain (bounded batch) before the coalesced snapshot publish.
//!
//! **Snapshot cadence:** dirty-flag + coalesced publish (≥ every `snapshot_interval`
//! (~16 ms) while busy, immediately when the queue goes idle) into an `arc_swap` cell the
//! GUI reads on repaint — the lossy-observer seam. The idle publish is NOT interval-gated, so on a
//! sporadic feed the build runs once per event and its cost is inside the gated core hop. ⚠ Amended
//! 2026-12-16 («do»): a change of PRICES alone (`CoreHot::prices_moved`) publishes on the
//! `snapshot_interval` cadence, the idle core waiting for the next message or that deadline
//! (`cold/run_loop.rs`' `wait_for_due`, no runtime, no thread), and so does a figure that flips on the clock
//! alone, once it falls due (`cold/publish.rs`' `clock_flags_due_in`).
//!
//! **Panic policy** (plan: catch_unwind per handler + supervisor + safe-state): every
//! dispatch runs under `catch_unwind`, and so does every block of the work the drain loop does
//! between batches (`run_loop.rs`'s `run_guarded`: the timer arms one by one, modifies,
//! emulated orders). On a panic the core does NOT die and does NOT keep trading: it enters
//! SAFE-STATE — `trading_state = HALTED` (the RiskGate now denies every new order), best-effort
//! cancel of all non-terminal working orders ONCE per core life (a repeat only re-asserts the
//! halt), `fault` surfaced in the snapshot. `AssertUnwindSafe` is sound here because a
//! possibly-inconsistent engine is never traded on again — only read for display — until the
//! process restarts: a node-wide `resume` is refused on a faulted core (decision 0302, which
//! amends 0188). A core thread that dies all the same closes its ingest lane, and the tradehub
//! exits `vike_utility::cli::CORE_DIED_EXIT` for its supervisor to restart it.

use arc_swap::ArcSwap;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

use vike_marketdata::{Bar, L2BookLevel};
use vike_model::events::{Event, OrderRejected};
use vike_model::{
    Clock, ClockLive, EquitySample, EventRingCursor, FeedStatus, Fill, FlowToxicity, MountId,
    OrderBracket, OrderBroker, OrderCancelIntent, OrderClientId, OrderRequest, Strategy, TickMark,
    TradingState, amount_to_order, build_bracket,
};

use crate::emulator::OrderEmulationArmRoute;

use vike_execution::lanes::{MarketConflation, MarketConflationState}; // doc-hidden: vike-core is the lane consumer
use vike_execution::price_board::PriceBoardResolution;
use vike_execution::{
    AccountChange, BalanceMode, BarSeed, BarSender, BarSeries, BarUpdate, BookUpdate, Command,
    ContingencyCoreBook, CoreSnapshot, DataDelayUpdate, Engine, EventBus, EventBusFold,
    EventBusOutbox, EventSender, ExecutionClient, FlowUpdate, GatewayEvent, Ingest, MarginUpdate,
    MarkSource, MarketSender, MountAttribution, MountView, ParamsUpdate, PriceBoardConfig,
    QuoteUpdate, ReconcileReports, StreamStatusUpdate, TickSender, TradeUpdate,
};
use vike_model::MountBudget;
use vike_model::accounts::account_keys::AccountRef;
// the render face's methods, in scope for every runtime module (`use super::*`): a key renders through its table
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};
use vike_model::{ConditionalIntent, OrderIntent};
use vike_model::{ReconcileDivergenceKind, SeriesKey};

use crate::timer_wheel::{TimerId, TimerWheel};
use vike_execution::OrderCoreId;

// The runtime is split into sibling modules, one role each: the configuration (`config`), the
// mount types (`mount`), the `CoreThread` struct (`core_thread`) and its `impl` regions (`dispatch`,
// `routing`, `ingest`, `journaling`, `apply`, `strategy_drive`, ...), the note and refusal lists
// (`notes`, `refusals`), the non-fold sides (`broker`, `handle`, ...), and each role's backtest path in
// `hot` and its rare code in `cold` (there: `run_loop`, `mount_runtime`, `reconcile`, `publish`, the
// spawn/assemble pair, the watchdogs). The fold's code was MOVED into them, not changed: every
// method keeps its body, and no per-event path gained a call. Re-exported so
// `runtime::{LiveBroker, CoreHandle, ...}` and the crate-root `vike_core::*` paths
// are unchanged.
mod apply;
mod broker;
// A role's rare code, beside its backtest path in `hot` (the owner's layout of 2026-12-24).
pub(crate) mod cold;
mod config;
mod core_thread;
mod dispatch;
mod order_client_id_labels;
pub(crate) mod order_facts;
// What the OMS states after each fold (`vike_model::orders::ExecutionReport`): ownership, attribution, the build.
mod execution_report;
mod handle;
// A role's backtest path, its rare code in `cold` (the owner's layout of 2026-12-24).
mod hot;
mod ingest;
mod journaling;
mod mount;
mod notes;
mod plans;
mod refusals;
mod routing;
// The core's bar series: a closed history lent by refcount, appended in place, or read off a stepper's source.
mod series;
// The tick lane's rows: one per (venue, symbol) a tick named, its account, kept slots and audience read by number.
mod tick_rows;
// A LIVE MOMENT (decision 0307's step 3): the bars of one venue closing at one instant, assembled and folded as one,
// or released by their timeout; it replaced decision 0271's shared close.
mod moment;
mod strategy_drive;

#[path = "tests/audience.rs"]
#[cfg(test)]
mod audience_tests;

#[path = "tests/boot_restore.rs"]
#[cfg(test)]
mod boot_restore_tests;

#[path = "tests/account_stop.rs"]
#[cfg(test)]
mod account_stop_tests;

#[path = "tests/account_trading_state.rs"]
#[cfg(test)]
mod account_trading_state_tests;

#[path = "tests/set_margin.rs"]
#[cfg(test)]
mod set_margin_tests;

#[path = "tests/safety/journal_stall.rs"]
#[cfg(test)]
mod journal_stall_tests;

#[path = "tests/journal_ride.rs"]
#[cfg(all(test, target_os = "linux"))]
mod journal_ride_tests;

#[path = "tests/bar_grid.rs"]
#[cfg(test)]
mod bar_grid_tests;

#[path = "tests/mount/closed_trades.rs"]
#[cfg(test)]
mod closed_trades_tests;

#[path = "tests/rare.rs"]
#[cfg(test)]
mod rare_tests;

#[path = "tests/conversion_intake.rs"]
#[cfg(test)]
mod conversion_intake_tests;

#[path = "tests/core_held_stops.rs"]
#[cfg(test)]
mod core_held_stops_tests;

#[path = "tests/notes/order_path_notes.rs"]
#[cfg(test)]
mod order_path_notes_tests;

#[path = "tests/strategy_reduce_only_stop.rs"]
#[cfg(test)]
mod strategy_reduce_only_stop_tests;

#[path = "tests/data_delay.rs"]
#[cfg(test)]
mod data_delay_tests;
#[path = "tests/paper_funding.rs"]
#[cfg(test)]
mod paper_funding_tests;

#[path = "tests/safety/deadman.rs"]
#[cfg(test)]
mod deadman_tests;

#[path = "tests/denied_orders.rs"]
#[cfg(test)]
mod denied_orders_tests;

#[path = "tests/notes/recent_notes.rs"]
#[cfg(test)]
mod recent_notes_tests;

#[path = "tests/notes/risk_notes.rs"]
#[cfg(test)]
mod risk_notes_tests;

#[path = "tests/notes/mounts_liveness_notes.rs"]
#[cfg(test)]
mod mounts_liveness_notes_tests;

#[path = "tests/notes/recon_notes.rs"]
#[cfg(test)]
mod recon_notes_tests;

#[path = "tests/safety/denial_streaks.rs"]
#[cfg(test)]
mod denial_streaks_tests;

#[path = "tests/held_release.rs"]
#[cfg(test)]
mod held_release_tests;

#[path = "tests/notes/order_notes.rs"]
#[cfg(test)]
mod order_notes_tests;

#[path = "tests/attributes.rs"]
#[cfg(test)]
mod attributes_tests;

#[path = "tests/emulated.rs"]
#[cfg(test)]
mod emulated_tests;

#[path = "tests/safety/link_deadman.rs"]
#[cfg(test)]
mod link_deadman_tests;

#[path = "tests/mount_account.rs"]
#[cfg(test)]
mod mount_account_tests;

#[path = "tests/mount/inputs.rs"]
#[cfg(test)]
mod inputs_tests;

#[path = "tests/mount/inputs_perp_symbols.rs"]
#[cfg(test)]
mod inputs_perp_symbols_tests;

#[path = "tests/moment.rs"]
#[cfg(test)]
mod moment_tests;

#[path = "tests/held_steps.rs"]
#[cfg(test)]
mod held_steps_tests;

#[path = "tests/warmup.rs"]
#[cfg(test)]
mod warmup_tests;

#[path = "tests/warm_start.rs"]
#[cfg(test)]
mod warm_start_tests;

#[path = "tests/multi_mount.rs"]
#[cfg(test)]
mod multi_mount_tests;

#[path = "tests/nothing_to_reduce.rs"]
#[cfg(test)]
mod nothing_to_reduce_tests;

#[path = "tests/recon_held.rs"]
#[cfg(test)]
mod reconcile_held_tests;

#[path = "tests/reconcile_stops.rs"]
#[cfg(test)]
mod reconcile_stops_tests;

#[path = "tests/boot_reads_from_the_snapshot.rs"]
#[cfg(test)]
mod boot_reads_from_the_snapshot_tests;
#[path = "tests/lean_journal.rs"]
#[cfg(test)]
mod lean_journal_tests;
#[path = "tests/mount/mount_rows.rs"]
#[cfg(test)]
mod mount_rows_tests;
#[path = "tests/order_owners.rs"]
#[cfg(test)]
mod order_owners_tests;
#[path = "tests/paper_quote_pump.rs"]
#[cfg(test)]
mod paper_quote_pump_tests;
#[path = "tests/priced_publish.rs"]
#[cfg(test)]
mod priced_publish_tests;
#[path = "tests/restore.rs"]
#[cfg(test)]
mod restore_tests;
#[path = "tests/route_key.rs"]
#[cfg(test)]
mod route_key_tests;
#[path = "tests/mount/runtime_mount.rs"]
#[cfg(test)]
mod runtime_mount_tests;
#[path = "tests/strategy_file_journal.rs"]
#[cfg(test)]
mod strategy_file_journal_tests;
#[path = "tests/tick_mirror.rs"]
#[cfg(test)]
mod tick_mirror_tests;

#[path = "tests/series.rs"]
#[cfg(test)]
mod series_tests;

#[path = "tests/notes/refusals.rs"]
#[cfg(test)]
mod refusals_tests;

#[path = "tests/notes/notes_render_back.rs"]
#[cfg(test)]
mod notes_render_back_tests;

#[path = "tests/support.rs"]
#[cfg(test)]
mod test_support;
#[cfg(test)]
use test_support::oid;

#[path = "tests/unheld_cancel.rs"]
#[cfg(test)]
mod unheld_cancel_tests;

#[path = "tests/safety/trading_status.rs"]
#[cfg(test)]
mod trading_status_tests;

#[path = "tests/mount/mount_policy.rs"]
#[cfg(test)]
mod mount_policy_tests;

#[path = "tests/trading_status_hook.rs"]
#[cfg(test)]
mod trading_status_hook_tests;

#[path = "tests/now_per_hook.rs"]
#[cfg(test)]
mod now_per_hook_tests;

#[path = "tests/hears.rs"]
#[cfg(test)]
mod hears_tests;

// Old paths kept for the files other branches hold; each line goes when its last such caller names `cold`.
use cold::core_held; // `core_thread.rs`, `dispatch.rs`
use cold::held_release; // `core_thread.rs`
use cold::late_join; // `account_change.rs`, `core_thread.rs`, `spawn.rs`, `cold/risk.rs`
use cold::recent_order_client_ids; // `core_thread.rs`, `cold/publish.rs`
use cold::restore; // `core_thread.rs`

pub use notes::conditional_notes::{
    NoteCoreConditional, NoteCoreConditionalId, NoteCoreHeldStopArm, NoteCoreHeldStopArmId,
    NoteCoreHeldStopTerm, NoteCoreHeldStopTermId,
};
pub use notes::contingency_notes::{NoteCoreContingency, NoteCoreContingencyId};
// The history stepper (`crate::history`) assembles and drives the same `CoreThread` with no thread.
pub use account_notes::{NoteCoreAccount, NoteCoreAccountId};
pub(crate) use cold::assemble::assemble_core;
// a replay stamps an operator's journaled order as the live core did (`CoreThread::enter_operator_order`)
pub(crate) use cold::apply::stamp_at_entry;

pub use broker::LiveBroker;
pub use broker::state::{
    BrokerBuffer, BrokerFlag, LiveBrokerState, MountTradingStatus, MountUniverse,
};
use cold::assemble::{
    EngineRoute, mount_engine_resolution, mount_legs_resolution, mounted_route_keys,
};
use cold::boot_restore::{
    RestoreArmRoute, RestoreSavedBooks, apply_restored_engines, forget_refused_mount_ledgers,
    merge_journal_owners,
};
use cold::closed_trades;
use cold::inputs;
use cold::mint_gate;
use cold::mount_policy;
use cold::mount_rows;
use cold::reconcile_pass;
use cold::restore::OrderStageRestore;
use cold::routing::{event_route_key, event_symbol};
use cold::spawn;
use cold::{deadman, execution_link, journal_stall, trading_status};
pub use config::{
    ComboLegsHook, CoreConfig, DequeuedHook, EquitySampleHook, FundingHistory, JournalConfig,
    MAX_PRICE_AGE, MountStrategyFile, MountTopologyHook, OrderClientIdSessionRecorder,
    PriceOnlyConfig, ReconcileJournalViewHook, StrategyFactory,
};
pub(crate) use core_thread::CoreThread;
use core_thread::{
    AccountHold, CoreCold, CoreHot, DEAF_TO_FILLS, Fault, HEARS_ORDER_UPDATES, LeverageFreed,
    LeverageRowKey, LeverageScratch, LeverageVerb, LeverageVerbRow, MountIds, MountTable,
    OrderEmulationStopClose, OrderEmulationStopWait, OrderEmulationStopWaitEnd, OrderOwnerPending,
    RARE_FIRST_PASS_OWED, RARE_HELD_ORDERS, RARE_HELD_RELEASES, RARE_LIQUIDATION, RARE_PAPER_BOOKS,
    RARE_RESTORE_FILLED, RARE_STATUS_NOT_ACTIVE, ReconcileHeldAlert, RestingPlaced,
    RestoreCounters, UnitCandidate, UnmountStage,
};
// the rare word's bits from 8 up (`CoreThread::rare`), its owed mask, its flags' writer and a container's door;
// `history.rs` reads the timers', the open moments' and the intake work's bits
pub use cold::warm_start::WARM_DENIAL_ROUNDS;
use core_thread::{
    RARE_ADMITTED_FANOUT, RARE_ASSEMBLE_MOMENTS, RARE_BOUNDARY, RARE_CLOSED_ARCHIVE,
    RARE_CLOSING_IDS, RARE_CONTINGENCY, RARE_CONTINGENCY_RACES, RARE_DATA_DELAYS, RARE_DEADMAN,
    RARE_DRAINS_LATE, RARE_EMULATED_ARMS, RARE_EMULATED_WORKING, RARE_EXECUTION_REPORTS,
    RARE_FIRED_STOPS, RARE_INPUTS, RARE_JOURNAL, RARE_JOURNAL_FENCE_HALT, RARE_MODIFIES,
    RARE_MOMENT_TAIL, RARE_MOUNT_BUDGET, RARE_MOUNT_LEVERAGE_CAP, RARE_MOUNT_MULTI,
    RARE_MOUNT_POLICY_DUE, RARE_MOUNT_REF, RARE_MOUNT_SNAP_DUE, RARE_MOUNT_WARM_DUE,
    RARE_MOUNT_WARMING, RARE_MULTI_ACCOUNT, RARE_OPERATOR_STOPS, RARE_ORDER_KINDS,
    RARE_ORDER_OWNERS, RARE_OWED, RARE_PENDING_MODIFIES, RARE_PENDING_OWNERS, RARE_PLACEHOLDERS,
    RARE_PLACING_REBALANCE, RARE_RELEASING, RARE_RESTORED_CHAIN_ENDS, RARE_RESTORED_ORDERS,
    RARE_RETIRED_ENGINES, RARE_ROW_AFTER_FOLD, RARE_RUN_CLOSE_PLAIN, RARE_SHARES_PARKED,
    RARE_STATUS_TELL, RARE_STEP_TAIL, RARE_SUCCESSOR, RARE_TICK_CONDITIONALS, RARE_TICK_KINDS,
    RARE_UNMOUNT_CLOSES, RARE_WORKS_ORDERS, Rare, set_rare_flag,
};
pub(crate) use core_thread::{RARE_INTAKE_WORK, RARE_OPEN_MOMENTS, RARE_TIMERS};
pub use data_notes::{NoteCoreData, NoteCoreDataId};
use deadman::DeadManSilence;
pub use deadman::DeadManSilenceConfig;
pub(crate) use dispatch::{MomentBar, RunBook, RunMember, RunPlan};
pub use emulated_notes::{
    NoteCoreEmulated, NoteCoreEmulatedId, NoteCoreEmulatedWait, NoteCoreEmulatedWaitId,
};
pub use handle::{CommandSink, CoreHandle};
pub use health_notes::{NoteCoreHealth, NoteCoreHealthId};
pub use held_notes::{
    NoteCoreHeldClose, NoteCoreHeldCloseId, NoteCoreHeldOpen, NoteCoreHeldOpenId,
    NoteCoreHeldRelease, NoteCoreHeldReleaseId, NoteCoreHeldStop, NoteCoreHeldStopId,
    NoteCoreHeldWait, NoteCoreHeldWaitId,
};
use ingest::ContingencyDrive;
pub use inputs::{InputOpener, InputRead, InputsAt};
use inputs::{MountInputs, open_mount_inputs};
pub use item_notes::{NoteCoreItem, NoteCoreItemId};
pub use journal_stall::{HaltedAt, JournalHold};
pub use journaling::PendingNote;
use journaling::denial_streaks;
pub use mint_gate::{MintGate, MintTurn};
pub use moment::MOMENT_TIMEOUT_DEFAULT_MS;
use mount::mount_types;
pub use mount_notes::{NoteCoreMount, NoteCoreMountId, RefusalCoreMount, RefusalCoreMountId};
use mount_rows::MountViewCache;
use mount_types::MountState;
pub use mount_types::{
    BufferedBracket, BufferedCombo, BufferedConditional, BufferedModify, BufferedOrderList,
    BufferedSubmit, BufferedSubmitTerms, Mount, MountLeg, MountReplyIntents, StrategyMounted,
};
pub use notes::drive_notes::{
    NoteCoreOrderFlow, NoteCoreOrderFlowId, NoteCoreStrategyDrive, NoteCoreStrategyDriveId,
};
pub use notes::liveness_notes::{
    AsDebug, NoteCoreFault, NoteCoreFaultId, NoteCoreLiveness, NoteCoreLivenessId,
    NoteCoreVenueResumed, NoteCoreVenueResumedId, RefusalCoreVenueResume, RefusalCoreVenueResumeId,
};
pub use notes::risk_notes::{
    NoteCoreRisk, NoteCoreRiskId, RefusalCoreUnlatch, RefusalCoreUnlatchId,
};
pub use notes::watchdog_notes::{NoteCoreWatchdog, NoteCoreWatchdogId};
use notes::{
    account_notes, data_notes, emulated_notes, health_notes, held_notes, item_notes, mount_notes,
    order_notes, reconcile_notes, restore_notes, routing_notes,
};
pub use order_notes::{
    NoteCoreFigure, NoteCoreFigureId, NoteCoreOrder, NoteCoreOrderId, NoteCoreReconCancel,
    NoteCoreReconCancelId,
};
pub use reconcile_notes::{
    NoteCoreRecon, NoteCoreReconBare, NoteCoreReconBareId, NoteCoreReconGap, NoteCoreReconGapId,
    NoteCoreReconHeld, NoteCoreReconHeldId, NoteCoreReconId, NoteCoreReconOutcome,
    NoteCoreReconOutcomeId, NoteCoreReconWhy, NoteCoreReconWhyId,
};
pub use reconcile_pass::CONFIRM_VERDICT_TARGET;
pub use refusals::{
    FaultCore, FaultCoreId, RefusalCoreCountBarMount, RefusalCoreCountBarMountId, RefusalCoreDrain,
    RefusalCoreDrainId, RefusalCoreMountLeg, RefusalCoreMountLegId, RefusalCoreOrder,
    RefusalCoreOrderId, RefusalCoreOrphanDrop, RefusalCoreOrphanDropId,
};
pub use restore_notes::{
    NoteCoreRestore, NoteCoreRestoreBook, NoteCoreRestoreBookId, NoteCoreRestoreDropped,
    NoteCoreRestoreDroppedId, NoteCoreRestoreId, NoteCoreRestoreKept, NoteCoreRestoreKeptId,
    NoteCoreRestoreSample, NoteCoreRestoreSampleId, NoteCoreRestoreSeq, NoteCoreRestoreSeqId,
    NoteCoreRestoreSkip, NoteCoreRestoreSkipId,
};
pub use routing_notes::{NoteCoreRouting, NoteCoreRoutingId};
pub use series::BarHistory;
pub(crate) use series::CoreSeries;
pub(crate) use spawn::prepare_engines;
pub use spawn::{
    NO_ACCOUNT_ROUTE_KEY, not_running_placeholder, spawn_core, spawn_core_multi,
    spawn_core_without_accounts,
};
pub(crate) use spawn::{is_placeholder_engine, mount_account, spawn_core_recording};
use spawn::{label_on_venue, mount_venue};
use vike_execution::link_deadman::{
    DeadManLink, DeadManLinkConfig, DeadManLinkObservation, DeadManLinkTrip, LinkMarketHours,
};
use vike_utility::panic::payload_text;

/// How long a TERMINAL order's `order_client_id -> mount` attribution entry and `order_client_id -> engine` row LINGER
/// before [`CoreThread::prune_terminal_order_client_ids`] retires them (5 minutes on the core clock). Past it a late
/// fill finds its engine by `CoreThread::engine_of_order_key` and, for a v2 strategy id, its mount by
/// `CoreThread::mount_of_fill`; a v1 id's fill then books into the residual row, as it always did past the window.
///
/// The window exists entirely to protect the LATE FILL. `Event::Fill` and the FSM terminal that
/// accompanies it are SEPARATE events with no ordering contract between them, and `Account` folds a
/// fill regardless of FSM state (the terminal-drop guard is on the FSM lane only) — so a partial
/// fill racing its own `OrderCanceled` ack, or a WS reconnect re-delivering executions after a
/// cancel, arrives AFTER the order is terminal. Erasing the entry on the terminal itself would leave
/// those fills OWNERLESS, and an ownerless fill books into the residual row instead of the mount
/// that traded it — the exact silent-attribution-loss shape the budget-latch flatten had, let back
/// in through the side door. Bounding a map is not worth that.
///
/// 5 minutes is far beyond any plausible venue reordering (sub-second) or reconnect-replay gap
/// (seconds), while still bounding the map by the terminal RATE rather than by session length: a
/// maker terminalizing 10 orders/second holds ~3k entries, flat, forever, instead of one per order
/// ever placed. Not configurable — there is no operational reason to tune it, and a knob would need
/// a `SETTINGS` row for nothing. A history core lingers 0 (`assemble_core`: no answer comes after a paper book's end).
const ORDER_CLIENT_ID_PRUNE_LINGER_MS: i64 = 5 * vike_model::MS_PER_MINUTE;

/// What a fired [`TimerWheel`] entry asks the drain-loop boundary to do. One variant today
/// (the stuck-order watchdog sweep cadence, audit co6); the freshness/dead-man/order-TTL timers the
/// wheel is meant to consolidate land as future variants. `Copy` so the boundary can pop fired
/// kinds out of the reusable buffer without borrowing the wheel while it acts on them.
/// `pub(crate)` because `CoreThread`'s wheel is, for the history stepper (`crate::history`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimerKind {
    /// run [`CoreThread::sweep_stuck_orders`] and re-arm the next sweep — the audit-C3 watchdog's
    /// cadence, moved off the per-message `Ingest::Watchdog` dispatch onto the coalesced boundary.
    StuckSweep,
    /// run [`CoreThread::sample_equity`] and re-arm while any position is still open — the
    /// portfolio-observer PR-3 equity sampler's cadence. Armed/disarmed at the drain-loop
    /// boundary by [`CoreThread::maintain_equity_timer`], gated behind
    /// [`CoreConfig::equity_sample`]; never armed at all when that config is `None`.
    EquitySample,
    /// run [`CoreThread::save_all_strategy_state`] and re-arm while any mount exists — the
    /// portfolio-observer PR-4 strategy-state periodic save cadence. Armed/disarmed at the
    /// drain-loop boundary by [`CoreThread::maintain_state_save_timer`], gated behind
    /// [`CoreConfig::state_save`] AND [`CoreConfig::state_dir`] both being `Some`; never armed at
    /// all when either is `None`. UNLIKE [`Self::EquitySample`], this does NOT additionally gate
    /// on any position being open — a strategy's durable state (e.g. a breaker or an A-S
    /// accumulator) matters whether the book is flat or not.
    StateSave,
    /// run [`CoreThread::sweep_deadman`] and re-arm the next sweep — the dead-man's-switch
    /// (auto cancel-on-disconnect) cadence. Armed at [`CoreThread::arm_boundary_timers`] ONLY when
    /// [`CoreConfig::deadman`] is `Some`; never armed at all (the default) otherwise, so the wheel
    /// stays empty and the boundary advance is skipped. Self-rescheduling like [`Self::StuckSweep`]
    /// (the switch, once armed, stays armed for the core's life — no disarm condition).
    DeadManSweep,
    /// run [`CoreThread::sweep_link_deadman`] and re-arm the next sweep — the CONNECTION-state
    /// dead-man's cadence (M13). Armed at [`CoreThread::arm_boundary_timers`] ONLY when
    /// [`CoreConfig::link_deadman`] is `Some`; never armed at all (the default) otherwise.
    /// Self-rescheduling like [`Self::DeadManSweep`], and INDEPENDENT of it — either, both or
    /// neither switch may be armed, and the two evaluate different signals on their own cadences.
    LinkDeadManSweep,
    /// run [`CoreThread::sweep_risk_clock`] and re-arm — the margin-call and drawdown cadence of EVERY live
    /// engine, the ones a mount drives and the ones none does (owner ruling 2026-10-25). Armed at
    /// [`CoreThread::arm_boundary_timers`] ONLY when [`CoreConfig::price_only`] is `Some`; never armed at
    /// all (the default) otherwise.
    RiskClockSweep,
    /// run [`CoreThread::sweep_gtd_expiry`] and re-arm the next sweep — the MANAGED good-till-date
    /// cadence (core-ergonomics). Armed at [`CoreThread::arm_boundary_timers`] ONLY when
    /// [`CoreConfig::gtd_sweep`] is `Some`; never armed at all (the default) otherwise, so the
    /// wheel stays empty and the boundary advance is skipped. Self-rescheduling like
    /// [`Self::StuckSweep`] (once armed it stays armed for the core's life).
    GtdSweep,
    /// run [`CoreThread::write_portfolio_snap`] and re-arm — the opt-in periodic portfolio
    /// (equity + positions) journal record's cadence, [`CoreConfig::portfolio_snapshot_interval`].
    /// Armed ONLY when that interval AND [`CoreConfig::journal`] are BOTH `Some` (there is nowhere
    /// to write otherwise); never armed at all by default.
    PortfolioSnapshot,
    /// run [`CoreThread::sweep_inflight_confirms`] and re-arm the next sweep — the FAST in-flight
    /// confirm cadence (recon path-to-superset, F1-A). Armed at [`CoreThread::arm_boundary_timers`]
    /// ONLY when [`CoreConfig::inflight_confirm`] is `Some`; never armed at all (the default)
    /// otherwise, so the wheel stays empty and the boundary advance is skipped. Self-rescheduling
    /// like [`Self::StuckSweep`] (once armed it stays armed for the core's life). This is the
    /// REJECT-FREE early rung of the stuck-order ladder — it only re-queries, never terminalizes.
    InflightConfirm,
    /// run [`CoreThread::refresh_exposure_pairs`] and re-arm — hand each engine that names an
    /// `Engine::exposure_partner` (the Binance lane twin) the gross exposure of that partner,
    /// so the row's account-exposure ceiling bounds BOTH engines' books together. Armed at
    /// [`CoreThread::arm_boundary_timers`] and by `add_engine_hot` ONLY when some engine names a
    /// partner; never armed at all otherwise (every node without a lane twin). Self-rescheduling like
    /// [`Self::StuckSweep`], every [`EXPOSURE_PAIR_TICK_MS`].
    ExposurePair,
    /// run [`CoreThread::release_due`] — send every order the core holds whose release now holds
    /// (`held_release.rs`). Armed once per held order at its release time, and again at
    /// `held_release::RELEASE_PRICE_POLL_MS` while a conditional one waits for its price; never armed
    /// on a core that holds nothing, nor on the replay core ([`CoreConfig::release_timer`]).
    Release,
    /// run [`CoreThread::settle_due_funding`] — book every PAPER engine's funding settlement whose time
    /// has come (`funding.rs`), so it is charged on the position held at that instant. Armed once per
    /// settlement time a paper engine's funding clock learns; never armed without
    /// [`CoreConfig::charge_paper_funding`] (every replay core) nor on a core with no paper engine.
    Funding,
    /// run [`CoreThread::say_waiting_steps`] — say `STRATEGY WAITING` of every held step whose hold outlived
    /// [`CoreConfig::moment_timeout_ms`] (`moment.rs`'s `HeldStep`). Armed once per hold, at its start plus that
    /// timeout; never armed on a core no strategy step is held on.
    StepAwaiting,
}

/// How many [`TimerKind`]s there are: the length of [`CoreCold::periodic_due_ms`], indexed by `kind as usize`.
/// `InflightConfirm` is the last variant, so adding one after it fails the `as` index in a test before it can
/// index past the array.
const TIMER_KINDS: usize = TimerKind::InflightConfirm as usize + 1;

/// The cadence of [`TimerKind::ExposurePair`], in ms: the age the partner's exposure figure an
/// engine judges an order against can have. An exposure bound over two engines that is exact for the
/// judged engine's own book and at most this stale for its partner's.
const EXPOSURE_PAIR_TICK_MS: i64 = 1_000;

/// Why a command was not accepted — surfaced to the caller, never swallowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRejected {
    /// ingest queue full — retry after a repaint; also counted in the snapshot
    Busy,
    /// core thread has exited
    Gone,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **§4.2's table, ROW 1, `N ≥ 2` cell** — `Some(every candidate account)` when the sender named
    /// NO account and this process runs several accounts of the payload's venue, `None` when the
    /// destination is determined.
    ///
    /// This is the question the account-routing spec's ONE RULE reduces to: *"The destination must
    /// be determined by what the sender said. Where the sender's words admit more than one account,
    /// the system must refuse rather than pick."* It is asked at every RISK-INCREASING lowering site
    /// beside that site's existing [`Self::route_of_venue`] call, rather than inside `route_of_venue` itself,
    /// because `route_of_venue` cannot express a refusal — its `None` already means *"no engine claims
    /// this payload; apply your historical fallback"*, and collapsing "nobody" into "everybody"
    /// would turn the refusal back into the `unwrap_or(0)` it replaces.
    ///
    /// # What it covers, and what it deliberately does not
    ///
    /// * **`EngineRoute::Payload`** — every EXTERNAL command (a DOM click, a tradehub ticket, a CLI
    ///   verb). This is the misroute the whole spec is about.
    /// * **§9 item 2, the FOREIGN-VENUE FALLTHROUGH** — an `EngineRoute::Mount`/`Engine` whose named
    ///   engine is on a DIFFERENT exchange than the payload. [`Self::routed_engine`] filters that
    ///   deference away (correctly — *"the mount's account is a fact about its OWN venue"*), and
    ///   before this guard the fallthrough landed on the foreign venue's DEFAULT account, so a
    ///   labelled mount's cross-venue declared leg could reach an account nobody named. Covered here
    ///   by construction: `routed_engine` answering `None` IS the fallthrough.
    /// * **NOT the risk-REDUCING venue verbs.** `MarketExit`, `MassCancel { venue: Some(_) }` and
    ///   `Flatten` resolve through [`Self::exit_scope_engines`] and never ask this — §4.5's law,
    ///   quoted at each of those arms.
    /// * **NOT the market-data or inbound-event lanes.** A price is a fact about the EXCHANGE
    ///   ([`Self::mirror_venue_price`]); refusing there would be a defect.
    ///
    /// # ⚠ `N = 0` keeps `unwrap_or(0)` and does NOT refuse
    ///
    /// §4.2's table says an unroutable venue refuses. This does not, deliberately: an unknown venue
    /// is not AMBIGUITY, it is a different question with a different blast radius — `capabilities_venue`'s
    /// unknown-venue affordance exists for paper/sim engines behind non-roster ids, and
    /// [`Self::exit_scope_engines`]'s own doc records that engine 0 there is *"load-bearing for the
    /// `MassCancel` arm's own tests"*. Refusing it would change SINGLE-account behaviour, which is
    /// the one thing Stage 1 may not do. It is named here so it is a decision rather than an
    /// oversight, and it belongs to whichever stage widens the table's other two rows.
    ///
    /// Cold path — one `Vec` per order-lowering call, sized by the accounts of one exchange —
    /// and short-circuited to a single bool test on every single-account process.
    #[inline]
    fn ambiguous_accounts(
        &self,
        route: EngineRoute,
        payload_venue: vike_model::Venue,
    ) -> Option<Vec<String>> {
        if self.rare & RARE_MULTI_ACCOUNT == 0 {
            return None;
        }
        self.ambiguous_accounts_of_several(route, payload_venue)
    }

    /// [`Self::ambiguous_accounts`] on a core that runs several accounts, out of line so the single-account order
    /// lowering keeps its one bool test. The payload's venue is typed, so it is compared as a value.
    #[inline(never)]
    fn ambiguous_accounts_of_several(
        &self,
        route: EngineRoute,
        payload_venue: vike_model::Venue,
    ) -> Option<Vec<String>> {
        if self.routed_engine(route, payload_venue).is_some() {
            return None;
        }
        let all = self.engines_of_venue(payload_venue);
        // the candidates' words: the refusal sentence names them
        (all.len() > 1).then(|| all.into_iter().map(|i| self.engine(i).route_key.word()).collect())
    }
}

#[path = "tests/safe_state.rs"]
#[cfg(test)]
mod safe_state_tests;
