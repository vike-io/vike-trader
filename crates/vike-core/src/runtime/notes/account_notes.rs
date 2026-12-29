//! **What a running core says of an account it stops, detaches or starts** ([`NoteCoreAccount`], `account_change.rs`),
//! by catalog id and typed params, never in words: the core writes the id word as the line and the note as its typed
//! twin (`crate::runtime::journaling::ring`'s `say_account`), and a screen puts the words back (`vike_errors_table::words_of`).
//! Each template is the sentence the core wrote itself before, byte for byte
//! (`crates/vike-core/src/runtime/tests/notes/mounts_liveness_notes.rs` keeps the old `format!`s and proves it per variant).
//!
//! `account` is the account's route key, `engine` its engine's index.

use vike_model::accounts::account_keys::AccountRef;

vike_errors::error_enum! {
    /// **A line of a running core's account change** (`vike_execution::AccountChange`): said once per stop, detach or
    /// start, and per refused one.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreAccount with ids NoteCoreAccountId {
        /// A stop of an account no running engine carries (`account` the stop's route key word, which may name no
        /// key this build reads).
        StopIgnored { account: String } => "core.account.stop_ignored":
            "ACCOUNT STOP ignored: `{account}` is not running",
        /// The account stopped, for `reason` (the hub's words, `vike_execution::ArmingNotRunningView::reason`).
        Stopped { account: AccountRef, engine: usize, reason: String } => "core.account.stopped":
            "ACCOUNT STOPPED: `{account}` (engine {engine}) — {reason}",
        /// A detach of an account that was not stopped.
        DetachIgnored { account: AccountRef } => "core.account.detach_ignored":
            "ACCOUNT DETACH ignored: `{account}` was not stopped",
        /// The stopped account's client is detaching.
        Detached { account: AccountRef, engine: usize } => "core.account.detached":
            "ACCOUNT DETACHED: `{account}` (engine {engine})",
        /// The stopped account's `dropped` held reconcile divergences were dropped: nothing would clear them now.
        StoppedReconcileDropped { account: AccountRef, dropped: usize } => "core.account.stopped_reconcile_dropped":
            "ACCOUNT STOPPED: `{account}` — {dropped} held reconcile divergence(s) dropped",
        /// An add on a core built with no engine door.
        AddRefusedNoDoor => "core.account.add_refused_no_door":
            "ACCOUNT ADD refused: this core was built without an engine door",
        /// An add whose parcel is no engine of this core's client type.
        AddRefusedParcel => "core.account.add_refused_parcel":
            "ACCOUNT ADD refused: the parcel is not an engine of this core's client type",
        /// An add of an account that already runs.
        AddRefusedRunning { account: AccountRef } => "core.account.add_refused_running":
            "ACCOUNT ADD refused: `{account}` already runs",
        /// The account started on engine `engine`, `mounts` mounts following it.
        Started { account: AccountRef, engine: usize, mounts: usize } => "core.account.started":
            "ACCOUNT STARTED: `{account}` (engine {engine}, {mounts} mount(s) follow it)",
    }
}
