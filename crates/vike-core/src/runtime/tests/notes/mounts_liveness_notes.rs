//! **Every mount, account-change, liveness, order-watchdog and emulated note renders back to the words its line said**
//! (`mount_notes.rs`'s `NoteCoreMount` and `RefusalCoreMount`, `account_notes.rs`'s `NoteCoreAccount`,
//! `watchdog/liveness_notes.rs`'s `NoteCoreLiveness` and its three sub-notes, `watchdog/order_notes.rs`'s
//! `NoteCoreWatchdog`, `emulated_notes.rs`'s `NoteCoreEmulated` and `NoteCoreEmulatedWait`): each variant, built at the
//! edge values its holes take, gives `checked_error() == Some(error_code())`, and its words, its `Display` and the
//! generated table's for its code (`vike_execution::testing::said`, what a screen runs), equal the `format!` body the
//! core wrote before, kept here as the reference. The core builds a note's code through `error_code()` and renders no
//! words, so THIS suite is the proof that a screen says the old line. The un-latch's five ids and its refusal are the
//! risk catalog's, proved beside it (`risk_notes.rs`).
//!
//! The one sentence that changed on purpose: the parcel door's duplicate refusal now gives the runtime door's
//! `controller_id` hint too (`NoteCoreMount::RefusedDuplicate`).

use std::collections::BTreeSet;

use super::core_thread::Fault;
use super::test_support::{FIGURES, figure};
use super::{
    AsDebug, FaultCore, NoteCoreAccount, NoteCoreAccountId, NoteCoreEmulated, NoteCoreEmulatedId,
    NoteCoreEmulatedWait, NoteCoreEmulatedWaitId, NoteCoreFault, NoteCoreFaultId, NoteCoreLiveness,
    NoteCoreLivenessId, NoteCoreMount, NoteCoreMountId, NoteCoreVenueResumed,
    NoteCoreVenueResumedId, NoteCoreWatchdog, NoteCoreWatchdogId, RefusalCoreCountBarMount,
    RefusalCoreMount, RefusalCoreMountId, RefusalCoreMountLeg, RefusalCoreVenueResume,
    RefusalCoreVenueResumeId,
};
use super::{cold::assemble, mount_engine_resolution};
use vike_errors::List;
use vike_execution::testing::said;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::{MountId, OrderClientId, TradingState, TradingStatusCause, Venue};

/// The counts a `usize` hole is rendered at.
const COUNTS: [usize; 3] = [0, 1, usize::MAX];

/// The whole hours an `i64` hole is rendered at.
const HOURS: [i64; 4] = [i64::MIN, 0, 6, i64::MAX];

/// The three trading states.
const STATES: [TradingState; 3] =
    [TradingState::Active, TradingState::Reducing, TradingState::Halted];

/// The texts a free-text hole (a mount id, a panic's payload, a factory's words) is rendered at: empty, plain,
/// non-ASCII, and one holding a backtick and braces (a template's own marks).
const TEXTS: [&str; 4] = ["", "maker_a", "ЖЁЛТЫЙ_mount", "a `b` {c}"];

/// The symbols a line names: empty, plain, non-ASCII.
fn symbols() -> [Symbol; 3] {
    [Symbol::EMPTY, Symbol::new("ETHUSDT"), Symbol::new("ЖЁЛТЫЙ-PERP")]
}

/// The route keys a line names: a default account and a labelled one.
fn routes() -> [AccountRef; 2] {
    [AccountRef::sole_account_of(Venue::Okx), AccountRef::from_word("bybit#ALT").expect("a key")]
}

/// The lists a list hole is rendered at: none, one, several (a non-ASCII one among them).
fn lists() -> [Vec<&'static str>; 3] {
    [Vec::new(), vec!["okx"], vec!["okx", "bybit#ALT", "ЖЁЛТЫЙ"]]
}

/// The order client ids a line names: empty, plain, non-ASCII.
fn orders() -> [OrderClientId; 3] {
    [OrderClientId::new(""), OrderClientId::new("vk-1-abc"), OrderClientId::new("ЖЁЛТЫЙ-7")]
}

/// `$note` renders back: its checked code is its code, and its words, `Display` and the screen's alike, are `$old`;
/// its id is recorded in `$built`.
macro_rules! renders {
    ($note:expr, $old:expr, $built:expr) => {{
        let note = &$note;
        let old: &str = &$old;
        assert_eq!(
            note.checked_error(),
            Some(note.error_code()),
            "{note:?} does not render back to {old:?}"
        );
        assert_eq!(note.to_string(), old, "{note:?}: its words are the old line's");
        let screen = said(Some(&note.error_code()), "<not in the table>");
        assert_eq!(screen, old, "{note:?}: a screen's words");
        $built.insert(note.id().word());
    }};
}

/// The words of a fault with its flags: `core_thread.rs`'s `Fault` `Display`, kept as the reference.
fn fault_words(cause: &FaultCore, sweep: bool, snapshot: bool) -> String {
    format!(
        "{cause}{}{}",
        if sweep { " (cancel-all sweep also panicked)" } else { "" },
        if snapshot { " (its Snapshot could not be journaled)" } else { "" }
    )
}

#[path = "mounts_liveness_notes/mount.rs"]
#[cfg(test)]
mod mount;

#[path = "mounts_liveness_notes/account.rs"]
#[cfg(test)]
mod account;

#[path = "mounts_liveness_notes/liveness.rs"]
#[cfg(test)]
mod liveness;

#[path = "mounts_liveness_notes/watchdog_and_emulated.rs"]
#[cfg(test)]
mod watchdog_and_emulated;
