//! The core's typed runtime notes, one module per family: what each line says, by catalog id (`CoreThread::say`).
//!
//! **The mount, account-change, liveness, watchdog and emulated lines are typed notes the same way**:
//! `crates/vike-core/src/runtime/notes/mount_notes.rs`'s `NoteCoreMount` (a refusal's reason is its `RefusalCoreMount`),
//! `crates/vike-core/src/runtime/notes/account_notes.rs`'s `NoteCoreAccount`, `crates/vike-core/src/runtime/notes/liveness_notes.rs`'s
//! `NoteCoreLiveness` (a venue resume's verdict and a fault are sub-notes), `crates/vike-core/src/runtime/notes/watchdog_notes.rs`'s
//! `NoteCoreWatchdog` and `crates/vike-core/src/runtime/notes/emulated_notes.rs`'s `NoteCoreEmulated`; the un-latch says
//! `NoteCoreRisk`'s lines with a `RefusalCoreUnlatch`. Each site calls its `say_*` shim beside `say_risk` (`say_mount`,
//! `say_account`, `say_liveness`, `say_watchdog`, `say_emulated`); the boot door's mount refusals are rung as
//! `PendingNote::Said` right after the restore's lines, which are typed too (`crates/vike-core/src/replay/boot/notes.rs`'s
//! `NoteCoreJournalRestore`: the core rings no note of its own in words any more). The render-back proof is `crates/vike-core/src/runtime/tests/notes/mounts_liveness_notes.rs`; a unit test
//! reads a note with `crates/vike-core/src/runtime/tests/support.rs`'s `said_note`, `param`, `listed` and `nested`, an
//! integration test with `vike_execution::testing::said_note_in`.

use super::*;

// What a running core says of an account it stops, detaches or starts, by catalog id (`NoteCoreAccount`).
pub(super) mod account_notes;
/// What an arm, a disarm and a core-held stop say in the recent-events ring (`conditional_notes.rs`'s module doc).
pub(crate) mod conditional_notes;
/// What the OTO/OCO/OUO drive says in the recent-events ring (`contingency_notes.rs`'s module doc).
pub(crate) mod contingency_notes;
// What the core says about its data (a book moving, paper funding, a moment, an input): typed runtime notes.
pub(super) mod data_notes;
// What the strategy drive and the order flow say in the recent-events ring (`drive_notes.rs`'s module doc).
pub(super) mod drive_notes;
// What the core says of an emulated order, by catalog id (`NoteCoreEmulated`).
pub(super) mod emulated_notes;
// What the core says about its health (a trade link, the journal fence): typed runtime notes.
pub(super) mod health_notes;
// The held family's runtime notes: the HELD-FOR-RELEASE table's and the core-held stops' lines, typed.
pub(super) mod held_notes;
// What a note's list names, item by item (`NoteCoreItem`): typed sub-notes.
pub(super) mod item_notes;
pub(super) mod liveness_notes;
// What the mount doors say, and why a mount is refused, by catalog id (`NoteCoreMount`, `RefusalCoreMount`).
pub(super) mod mount_notes;
pub(super) mod order_notes;
// The reconcile family's runtime notes: a pass's, a confirm's and POSITION WITHOUT STOP's lines, typed.
pub(super) mod reconcile_notes;
// What the restore says (the boot's engines, owners, arms; a pass's restored orders; a late join): typed runtime notes.
pub(super) mod restore_notes;
pub(super) mod risk_notes;
// What the core says about routing (an admission, an unattributed event): typed runtime notes.
pub(super) mod routing_notes;
pub(super) mod watchdog_notes;
