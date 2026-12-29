//! The single-writer live core — one thread owns all mutable trading state; ingest via the
//! vike-execution lanes; it PUBLISHES lossy arc-swap `vike_execution::CoreSnapshot`s that a reader loads
//! without ever back-pressuring the fold. The snapshot TYPES are vike-execution's read model, so a
//! reader names them without linking this crate; what stays here is the producer,
//! [`snapshot::build`]. The readers are the host's own threads — in `vike-tradehub`, its
//! summary (which drives its alert mount), its Telegram channel and the publisher that projects
//! each snapshot to a `CoreSnapshotWire` for its observe server (`vike-run`'s standalone mount bins,
//! deleted on 2026-09-28, loaded the same cell too). The GUI holds no core: it gets that
//! `CoreSnapshotWire` over the wire and
//! rebuilds a `CoreSnapshot` from it in
//! `crates/vike-tradehub-client/src/observe_decode.rs`'s `wire_to_core`. Extracted from
//! vike-execution (crate-reorg Phase 2, spec D3). Producer lanes live in vike_execution::lanes so venue
//! bridges never depend on this crate.
//!
//! ⚠ The first sentence said "GUI reads lossy arc-swap CoreSnapshots" until 2026-09-28. The
//! desktop has mounted no core since its local-core wiring was deleted (#1727, 2026-09-09).

#![warn(unreachable_pub)]
#![warn(clippy::undocumented_unsafe_blocks)]
#![warn(clippy::allow_attributes)]

pub mod control;
pub mod emulator;
// The live fold stepped through history on the calling thread (`CoreStepper`): its module doc is the contract.
pub mod history;
// `pub mod latency_budget;` stood here until 2026-11-22: `P99_BUDGET_NS` is
// `vike_execution::latency_budget`'s now, so `vike-docs` publishes it without linking this crate.
// ⚠ `pub mod journal;` and `pub mod journal_lock;` stood here until 2026-09-23. Both are the
// `vike-journal` crate now (layer 25, under this one): the write-ahead command journal and the
// single-writer directory lock that nothing outside it ever named.
//
// No rank was unblocked by the move and none was the reason for it. `vike-report` named THIS
// crate for exactly two things and both of them were the journal — a reporting crate linking the
// live trading core to read a log file — and the journal is the part of this crate that grows
// with execution volume. A thing that keeps growing is better off with its own boundary than
// inside a crate named for something else.
//
// ⚠ The append path is STILL in this crate's gated fold: `tests/runtime_latency.rs` has three
// variants and two are journal-on. The crate boundary is new, the `JOURNAL_P99_NS` budget is not.
pub mod order_owners;
pub mod replay;
pub mod runtime;
// The owned `/tmp` scratch guard this crate's journal tests allocate through. `#[cfg(test)]`, so a
// production build never compiles it; the `tests/` binaries pull the SAME file in with
// `#[path = "../src/scratch.rs"]`. Its module doc carries the leak this closed.
#[cfg(test)]
mod scratch;
pub mod snapshot;
// The builders the white-box suites and the `integration` binary's kit share (`test-support` or
// `cfg(test)` only): its module doc carries what is and is not here.
#[cfg(any(test, feature = "test-support"))]
pub mod testkit;
pub mod timer_wheel;

pub use emulator::{ConditionalArms, OrderEmulationFire};
pub use runtime::{
    AsDebug, BarHistory, BrokerBuffer, BrokerFlag, CONFIRM_VERDICT_TARGET, ComboLegsHook,
    CommandRejected, CommandSink, CoreConfig, CoreHandle, DeadManSilenceConfig, DequeuedHook,
    FaultCore, FaultCoreId, FundingHistory, HaltedAt, InputOpener, InputRead, InputsAt,
    JournalConfig, JournalHold, LiveBroker, LiveBrokerState, MAX_PRICE_AGE,
    MOMENT_TIMEOUT_DEFAULT_MS, MintGate, MintTurn, Mount, MountLeg, MountReplyIntents,
    MountStrategyFile, MountTopologyHook, MountTradingStatus, MountUniverse, NO_ACCOUNT_ROUTE_KEY,
    NoteCoreAccount, NoteCoreAccountId, NoteCoreEmulated, NoteCoreEmulatedId, NoteCoreEmulatedWait,
    NoteCoreEmulatedWaitId, NoteCoreFault, NoteCoreFaultId, NoteCoreLiveness, NoteCoreLivenessId,
    NoteCoreMount, NoteCoreMountId, NoteCoreRisk, NoteCoreRiskId, NoteCoreVenueResumed,
    NoteCoreVenueResumedId, NoteCoreWatchdog, NoteCoreWatchdogId, OrderClientIdSessionRecorder,
    PriceOnlyConfig, ReconcileJournalViewHook, RefusalCoreCountBarMount,
    RefusalCoreCountBarMountId, RefusalCoreDrain, RefusalCoreDrainId, RefusalCoreMount,
    RefusalCoreMountId, RefusalCoreMountLeg, RefusalCoreMountLegId, RefusalCoreOrder,
    RefusalCoreOrderId, RefusalCoreOrphanDrop, RefusalCoreOrphanDropId, RefusalCoreUnlatch,
    RefusalCoreUnlatchId, RefusalCoreVenueResume, RefusalCoreVenueResumeId, StrategyFactory,
    StrategyMounted, WARM_DENIAL_ROUNDS, not_running_placeholder, spawn_core, spawn_core_multi,
    spawn_core_without_accounts,
};
// The runtime notes of the dispatch, funding, restore, link and journal-health lines (their catalog ids, read by tests
// and the refusal-catalog walk), and the list a boot note waits in.
pub use runtime::{
    NoteCoreData, NoteCoreDataId, NoteCoreHealth, NoteCoreHealthId, NoteCoreRestore,
    NoteCoreRestoreBook, NoteCoreRestoreBookId, NoteCoreRestoreDropped, NoteCoreRestoreDroppedId,
    NoteCoreRestoreId, NoteCoreRestoreKept, NoteCoreRestoreKeptId, NoteCoreRestoreSample,
    NoteCoreRestoreSampleId, NoteCoreRestoreSeq, NoteCoreRestoreSeqId, NoteCoreRestoreSkip,
    NoteCoreRestoreSkipId, NoteCoreRouting, NoteCoreRoutingId, PendingNote,
};
// The runtime notes of an operator's order verb, its figures and the reconcile cancel lines.
pub use runtime::{
    NoteCoreFigure, NoteCoreFigureId, NoteCoreOrder, NoteCoreOrderId, NoteCoreReconCancel,
    NoteCoreReconCancelId,
};
pub use runtime::{
    NoteCoreHeldClose, NoteCoreHeldCloseId, NoteCoreHeldOpen, NoteCoreHeldOpenId,
    NoteCoreHeldRelease, NoteCoreHeldReleaseId, NoteCoreHeldStop, NoteCoreHeldStopId,
    NoteCoreHeldWait, NoteCoreHeldWaitId, NoteCoreRecon, NoteCoreReconBare, NoteCoreReconBareId,
    NoteCoreReconGap, NoteCoreReconGapId, NoteCoreReconHeld, NoteCoreReconHeldId, NoteCoreReconId,
    NoteCoreReconOutcome, NoteCoreReconOutcomeId, NoteCoreReconWhy, NoteCoreReconWhyId,
};
// What a note's list names, item by item (typed sub-notes).
pub use runtime::{NoteCoreItem, NoteCoreItemId};
pub use timer_wheel::{TimerId, TimerWheel};
// ⚠ `pub use vike_model::{PositionControllerParams, SpreadMakerParams, StrategyParams};` stood here until
// 2026-10-10: second names of
// vike-model's types. Every caller names `vike_model::X` now (one name per symbol);
// `crates/vike-core/tests/wiring/control_boundary.rs`'s `no_lower_crate_symbol_is_re_exported`
// refuses a `pub use vike_*::` anywhere under `src/`.
