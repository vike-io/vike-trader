//! **What the core says of the EMULATED orders it works** ([`NoteCoreEmulated`], `emulated.rs`), by catalog id and typed
//! params, never in words: the core writes the id word as the line and the note as its typed twin
//! (`crate::runtime::journaling::ring`'s `say_emulated`), and a screen puts the words back (`vike_errors_table::words`). Each
//! template is the sentence the core wrote itself before, byte for byte
//! (`crates/vike-core/src/runtime/tests/notes/mounts_liveness_notes.rs` keeps the old `format!`s and proves it per variant).
//!
//! Why a parent places nothing now is [`NoteCoreEmulatedWait`]: the parent holds it (`crate::emulator`'s
//! `OrderEmulation::waiting`), its line says it, and the order's view writes its words.

use vike_errors::List;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{MountId, OrderClientId, Venue};

vike_errors::error_enum! {
    /// **A line of an emulated order** (decision 0275): armed, waiting, a child step, its end, and the boot's rework.
    /// `order` is the parent's order client id, `account` the route key it works on.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreEmulated with ids NoteCoreEmulatedId {
        /// A chase armed: `venue` holds no such pegged order.
        ArmedChase { order: OrderClientId, venue: Venue } => "core.emulated.armed_chase":
            "order {order} EMULATED: {venue} holds no such pegged order; the node works it as plain limits, one at a \
             time, re-priced on every move of its anchor",
        /// An iceberg armed: `venue` shows no visible size.
        ArmedIceberg { order: OrderClientId, venue: Venue } => "core.emulated.armed_iceberg":
            "order {order} EMULATED: {venue} shows no visible size; the node works it as plain limits of the visible \
             size, one at a time, at its price",
        /// The parent places nothing now, for `wait`: said once per change of it.
        Waits { order: OrderClientId, wait: NoteCoreEmulatedWait } => "core.emulated.waits":
            "emulated order {order} waits: {wait}",
        /// A step whose parent the core does not hold.
        StepUnknown { order: OrderClientId } => "core.emulated.step_unknown":
            "emulated step for {order} not applied: no such emulated order",
        /// A child verb not sent: the parent's account runs no engine.
        ChildNotSent { order: OrderClientId, account: AccountRef } => "core.emulated.child_not_sent":
            "emulated order {order}: its account {account} runs no engine; the child verb is not sent",
        /// A child placed.
        ChildPlaced { order: OrderClientId, child: OrderClientId } => "core.emulated.child_placed":
            "emulated order {order}: child {child} placed",
        /// The parent ended where its account runs no engine.
        EndedNoEngine { order: OrderClientId, account: AccountRef } => "core.emulated.ended_no_engine":
            "emulated order {order} ended (its account {account} runs no engine)",
        /// The parent filled, `filled` of `qty`.
        Filled { order: OrderClientId, filled: f64, qty: f64 } => "core.emulated.filled":
            "emulated order {order} FILLED: {filled} of {qty}",
        /// The parent ended for `cause` (`vike_model::events::CancelCause::word`), `filled` of `qty` filled.
        Ended { order: OrderClientId, cause: &'static str, filled: f64, qty: f64 } => "core.emulated.ended":
            "emulated order {order} ENDED: {cause} ({filled} of {qty} filled)",
        /// The boot worked `count` restored parents again (`orders`).
        Restored { count: usize, orders: List } => "core.emulated.restored":
            "RESTORE EMULATED: {count} emulated order(s) worked again, each awaiting its child's confirmation \
             ({orders})",
    }
}

vike_errors::error_enum! {
    /// **Why an emulated parent places nothing now** (`CoreThread::drive_parent`, the boot's restore): held by the
    /// parent, said in its [`NoteCoreEmulated::Waits`] line, and written as its view's `waiting` and `waiting_says`;
    /// and why a restored trigger kind's arm fires on nothing yet ([`Self::HeldForFirstPass`], its view's alone).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreEmulatedWait with ids NoteCoreEmulatedWaitId {
        /// Its account runs no engine on this node now.
        AccountDown { account: AccountRef } => "core.emulated.wait.account_down":
            "its account {account} runs no engine on this node now",
        /// Its strategy is not mounted.
        NotMounted { mount: MountId } => "core.emulated.wait.not_mounted": "its strategy {mount} is not mounted",
        /// A chase with no fresh touch of `symbol` on `venue`.
        NoFreshTouch { symbol: Symbol, venue: Venue } => "core.emulated.wait.no_fresh_touch":
            "no fresh touch of {symbol} on {venue}: a chase follows the book and never prices off a stale or missing \
             one",
        /// Restored with a live `child` the venue has not confirmed yet.
        ChildUnconfirmed { child: OrderClientId } => "core.emulated.wait.child_unconfirmed":
            "waiting for the venue to confirm child {child} (a restart never cancels it)",
        /// A trigger kind's arm restored from the journal and held until its account's first reconcile pass
        /// (`CoreCold::stop_holds`): said on its view only, never on the ring. And a working parent with no live child
        /// that would open while its account owes that pass (decision 0246's amendment of 2026-12-20), said on both.
        HeldForFirstPass => "core.emulated.wait.held_for_first_pass":
            "restored: held until its account's first reconcile pass",
    }
}
