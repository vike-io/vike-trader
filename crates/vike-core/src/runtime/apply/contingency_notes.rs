//! **What the OTO/OCO/OUO drive says in the recent-events ring** ([`NoteCoreContingency`]), by catalog id and typed
//! params, never in words: the core writes the id word as the line and the note as its typed twin
//! ([`CoreThread::say_contingency`]), and a screen puts the words back (`vike_errors_table::words`). Each template is
//! the sentence the core wrote itself before, byte for byte (`crates/vike-core/src/runtime/tests/notes/order_path_notes.rs`
//! keeps the old `format!`s and proves it per variant). A clause a line said only sometimes is an id of its own, so a
//! reader decides on the id, never on a word.

use super::*;
use vike_errors::List;

vike_errors::error_enum! {
    /// **A line of the contingency drive** (`apply/contingency.rs`, a held leg's hold in `apply/submit.rs` and its
    /// in-place modify in `apply/routed.rs`): a leg held, released, dropped, cancelled or resized, a double fill and a
    /// dead protective exit. A note, not a refusal: what the mount hears is its own typed `Canceled`. `law` is the
    /// group's word (`OCO`, `OUO`), every order an order client id.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreContingency with ids NoteCoreContingencyId {
        /// A bracket's exit is held off the venue until its parent fills.
        OtoHeld { child: OrderClientId } => "core.contingency.oto_held":
            "OTO child {child} held pending parent fill",
        /// A held exit went to the venue on its parent's full fill, or at its end after a partial one (at its share).
        OtoReleased { child: OrderClientId, parent: OrderClientId } => "core.contingency.oto_released":
            "OTO child {child} released by {parent} fill",
        /// A held exit was dropped: its parent ended unfilled.
        OtoDropped { child: OrderClientId, parent: OrderClientId } => "core.contingency.oto_dropped":
            "OTO child {child} dropped: parent {parent} terminated",
        /// A held sibling was dropped (never sent): its twin `filled` filled.
        SiblingDroppedHeld { law: &'static str, sibling: OrderClientId, filled: OrderClientId }
            => "core.contingency.sibling_dropped_held":
            "{law} sibling {sibling} dropped (was held) on {filled} fill",
        /// A resting sibling's cancel was sent: its twin `filled` filled.
        SiblingCanceled { law: &'static str, sibling: OrderClientId, filled: OrderClientId }
            => "core.contingency.sibling_canceled":
            "{law} sibling {sibling} canceled on {filled} fill",
        /// The engine sent no cancel for a sibling the book still lists, whose registry row is terminal.
        SiblingNotCancelledNotLive { law: &'static str, sibling: OrderClientId, filled: OrderClientId }
            => "core.contingency.sibling_not_cancelled.not_live":
            "{law} sibling {sibling} NOT cancelled: not live in the registry (its twin {filled} filled; check the \
             sibling at the venue)",
        /// The engine sent no cancel for a sibling the book still lists, which its registry does not hold.
        SiblingNotCancelledNotInRegistry { law: &'static str, sibling: OrderClientId, filled: OrderClientId }
            => "core.contingency.sibling_not_cancelled.not_in_registry":
            "{law} sibling {sibling} NOT cancelled: not in the registry (its twin {filled} filled; check the sibling \
             at the venue)",
        /// An OUO leg's resize to `left` was sent on `filled`'s fill.
        OuoResized { sibling: OrderClientId, left: f64, filled: OrderClientId } => "core.contingency.ouo_resized":
            "OUO sibling {sibling} resized to {left} on {filled} fill",
        /// A HELD OUO leg was resized to `left` on `filled`'s fill.
        OuoResizedHeld { sibling: OrderClientId, left: f64, filled: OrderClientId }
            => "core.contingency.ouo_resized_held":
            "OUO sibling {sibling} resized to {left} (held) on {filled} fill",
        /// An OUO leg's resize waits for its modify in flight to end.
        OuoResizeDeferred { sibling: OrderClientId, left: f64, filled: OrderClientId }
            => "core.contingency.ouo_resize_deferred":
            "OUO sibling {sibling} to be resized to {left} on {filled} fill, once its modify in flight ends",
        /// The resize a fill moved while the leg's modify was in flight was sent once that modify ended.
        OuoResizedAfterModify { sibling: OrderClientId, left: f64 } => "core.contingency.ouo_resized_after_modify":
            "OUO sibling {sibling} resized to {left} once its modify ended",
        /// `leg` filled `qty` though its twin `twin` filled first.
        DoubleFill { leg: OrderClientId, qty: f64, twin: OrderClientId } => "core.contingency.double_fill":
            "DOUBLE FILL: {leg} filled {qty} though its twin {twin} filled first (the venue filled both before the \
             cancel landed): check the position at the venue",
        /// The operator cancelled a held exit before its parent filled.
        HeldExitCanceled { exit: OrderClientId } => "core.contingency.held_exit_canceled":
            "held bracket exit {exit} canceled before its parent filled",
        /// The operator modified a held exit, in place.
        HeldExitModified { exit: OrderClientId } => "core.contingency.held_exit_modified":
            "held bracket exit {exit} modified in place",
        /// A dead protective exit dropped its held OCO sibling (the opt-in knob on).
        DeadExitSiblingDroppedHeld { sibling: OrderClientId, exit: OrderClientId }
            => "core.contingency.dead_exit.sibling_dropped_held":
            "OCO sibling {sibling} dropped (was held): protective exit {exit} died unfilled",
        /// A dead protective exit cancelled its resting OCO sibling (the opt-in knob on).
        DeadExitSiblingCanceled { sibling: OrderClientId, exit: OrderClientId }
            => "core.contingency.dead_exit.sibling_canceled":
            "OCO sibling {sibling} canceled: protective exit {exit} died unfilled",
        /// A dead protective exit's surviving OCO siblings were cancelled (the opt-in knob on).
        DeadExitSiblingsCanceled { exit: OrderClientId, parent: OrderClientId }
            => "core.contingency.dead_exit.siblings_canceled":
            "protective exit {exit} died unfilled (parent {parent}); surviving OCO sibling CANCELED",
        /// A dead protective exit's surviving STOP sibling is kept: the position keeps a stop.
        DeadExitStopKept { exit: OrderClientId, parent: OrderClientId } => "core.contingency.dead_exit.stop_kept":
            "protective exit {exit} died unfilled (parent {parent}); surviving OCO sibling KEPT",
        /// A dead protective exit left no sibling: no stop from this bracket.
        DeadExitNoSibling { exit: OrderClientId, parent: OrderClientId } => "core.contingency.dead_exit.no_sibling":
            "protective exit {exit} died unfilled (parent {parent}); no OCO sibling left: NO stop from this bracket",
        /// A dead protective exit's surviving `siblings` are kept, none a stop: no stop from this bracket.
        DeadExitKeptNotStop { exit: OrderClientId, parent: OrderClientId, siblings: List }
            => "core.contingency.dead_exit.kept_not_stop":
            "protective exit {exit} died unfilled (parent {parent}); surviving OCO sibling {siblings} KEPT, but it is \
             not a stop: NO stop from this bracket",
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// `journaling/ring.rs`'s `say` of a contingency note: its id word and its code, built only by a core that keeps the
    /// line (a history core interns no text for a note it drops).
    #[cold]
    #[inline(never)]
    pub(crate) fn say_contingency(&mut self, note: NoteCoreContingency) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }
}
