//! The held family's runtime notes (`typed_runtime_notes_spec.md`'s family C): what the HELD-FOR-RELEASE table
//! (`held_release.rs`) and the restored and fired core-held stops (`core_held.rs`) say in the recent-events ring, each by
//! catalog id and typed params. The core writes the id's word as the ring line and the note as its twin
//! (`journaling/ring.rs`'s `say_held_release`, `say_held_stop`), and renders no words: a screen puts them back from the
//! catalog (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`). Each template is the sentence the line
//! carried before, byte for byte (`crates/vike-core/src/runtime/tests/notes/recon_notes.rs` renders every variant back), and each WARN or INFO
//! beside a line prints the note's `Display`, the same words.

use super::*;
use vike_errors::List;
use vike_marketdata::Symbol;
use vike_model::{OrderReleasePriceSide, Venue};

vike_errors::error_enum! {
    /// **What the HELD-FOR-RELEASE table says** of an order it holds (`held_release.rs`), each naming the order.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHeldRelease with ids NoteCoreHeldReleaseId {
        /// Held until the time `at`.
        Held { order: OrderClientId, at: i64 } => "core.held_release.held":
            "order {order} HELD: releases at {at} (epoch ms)",
        /// Held until the time `at` and a price of `symbol` on its own venue at or past `level`.
        HeldOnPrice { order: OrderClientId, at: i64, symbol: Symbol, side: OrderReleasePriceSide, level: f64 }
            => "core.held_release.held_on_price":
            "order {order} HELD: releases at {at} (epoch ms) once {symbol} is at or {side} {level}",
        /// Held until the time `at` and a price of `symbol` on the price venue `venue` at or past `level`.
        HeldOnVenuePrice {
            order: OrderClientId,
            at: i64,
            symbol: Symbol,
            venue: Venue,
            side: OrderReleasePriceSide,
            level: f64,
        } => "core.held_release.held_on_venue_price":
            "order {order} HELD: releases at {at} (epoch ms) once {symbol} on {venue} is at or {side} {level}",
        /// An order whose time has come still waits for its price, for `wait`.
        StillHeld { order: OrderClientId, wait: NoteCoreHeldWait } => "core.held_release.still_held":
            "order {order} still HELD: {wait}",
        /// Its mount's leverage cap refused the release: the order ends.
        NotReleasedLeverage { order: OrderClientId, refusal: vike_risk::RefusalExecutionRisk }
            => "core.held_release.not_released.leverage":
            "order {order} NOT RELEASED: {refusal}",
        /// Its account runs no engine at the release: it stays held.
        NotReleasedNoEngine { order: OrderClientId, account: AccountRef }
            => "core.held_release.not_released.no_engine":
            "order {order} NOT RELEASED: its account {account} runs no engine; it stays held until that account runs \
             or it is cancelled",
        /// A cancel ended it before its release.
        Ended { order: OrderClientId } => "core.held_release.ended":
            "held order {order} canceled before its release",
        /// A mass-cancel ended it before its release.
        EndedMassCancel { order: OrderClientId } => "core.held_release.ended_mass_cancel":
            "held order {order} canceled before its release (mass-cancel)",
        /// A cancel ended it before its release, its account running no engine.
        EndedNoEngine { order: OrderClientId, account: AccountRef } => "core.held_release.ended_no_engine":
            "held order {order} canceled before its release (its account {account} runs no engine)",
        /// A mass-cancel ended it before its release, its account running no engine.
        EndedMassCancelNoEngine { order: OrderClientId, account: AccountRef }
            => "core.held_release.ended_mass_cancel_no_engine":
            "held order {order} canceled before its release (mass-cancel) (its account {account} runs no engine)",
        /// A price modify of an adjustable held stop: refused, its terms kept
        /// (`vike_execution::execution_engine::ADJUSTABLE_MODIFY_REASON`'s words).
        ModifyRefusedAdjustable { order: OrderClientId } => "core.held_release.modify_refused_adjustable":
            "held order {order} NOT modified: an adjustable stop's price is not changed: its adjustment may already \
             have made it another stop, a stop-limit or a trailing stop, so nothing was sent and the order keeps its \
             terms: cancel it and place a new one",
        /// Modified in place.
        Modified { order: OrderClientId } => "core.held_release.modified": "held order {order} modified in place",
        /// A restart held `count` orders again, each listed.
        Restored { count: usize, orders: List } => "core.held_release.restored":
            "RESTORE HELD: {count} order(s) held for their release are held again ({orders})",
    }
}

vike_errors::error_enum! {
    /// **Why a held order whose time has come still waits for its price** ([`NoteCoreHeldRelease::StillHeld`]'s
    /// `wait`, `CoreThread::release_price`'s answer): its HELD row carries it too (`OrderHeldView::waiting_says`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHeldWait with ids NoteCoreHeldWaitId {
        /// `venue`'s last `symbol` price is older than the bound.
        PriceStale { venue: Venue, symbol: Symbol, age_s: i64, max_s: u64 } => "core.held_release.wait.price_stale":
            "{venue}'s last {symbol} price is {age_s} s old, and a price older than {max_s} s never releases",
        /// No price of `symbol` on `venue` yet.
        PriceMissing { symbol: Symbol, venue: Venue } => "core.held_release.wait.price_missing":
            "no price of {symbol} on {venue} on this node yet",
        /// The order's account runs no engine on this node now.
        NoEngine { account: AccountRef, symbol: Symbol } => "core.held_release.wait.no_engine":
            "its account {account} runs no engine on this node now, so its {symbol} price is not read",
        /// The condition names the price venue `venue`, and no account of it runs on this node now.
        NoVenueAccount { venue: Venue, symbol: Symbol } => "core.held_release.wait.no_venue_account":
            "no {venue} account runs on this node now, so its {symbol} price is not read",
        /// Its time has come, it would open, and its account `account` owes its first reconcile pass (decision 0246's
        /// amendment of 2026-12-20).
        FirstPass { account: AccountRef } => "core.held_release.wait.first_pass":
            "its account {account} has not had its first reconcile pass since the start, so no limit has seen the \
             orders the venue still holds; an order that would open is released after that pass",
    }
}

vike_errors::error_enum! {
    /// **What the restored and fired core-held stops say** (`core_held.rs`): a hold, its release or lapse, a fired
    /// stop withdrawn, cleared or re-armed, or given up.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHeldStop with ids NoteCoreHeldStopId {
        /// A restored stop's hold lapsed at its crossing: it fires now.
        HoldLapsed { arm: OrderClientId, secs: i64 } => "core.held_stop.hold_lapsed":
            "CORE-HELD STOP {arm} hold LAPSED: no reconcile pass reached its account in {secs} s (reconcile off, or \
             its fetch keeps failing), so it is released and fires NOW against the book as it stands",
        /// A restored stop crossed its trigger while held for its account's first pass.
        CrossedWhileHeld {
            arm: OrderClientId,
            venue: Venue,
            symbol: Symbol,
            trigger: f64,
            account: AccountRef,
            secs: i64,
        } => "core.held_stop.crossed_while_held":
            "CORE-HELD STOP {arm} on {venue} {symbol} crossed its trigger {trigger} while HELD: it was restored from \
             the journal and account {account} has not had its first reconcile pass yet, so the book it would be \
             capped against is the last snapshot's and not the venue's. It fires the moment that pass lands, at the \
             price then, or after {secs} s if none comes.",
        /// A restored OPENING arm crossed its trigger while its account owes its first pass (decision 0246's amendment
        /// of 2026-12-20): held with no lapse, said once.
        EntryWaitsFirstPass { arm: OrderClientId, venue: Venue, symbol: Symbol, trigger: f64, account: AccountRef }
            => "core.held_stop.entry_waits_first_pass":
            "CORE ARM {arm} on {venue} {symbol} crossed its trigger {trigger} while HELD: it was restored from the \
             journal and would open a position on account {account}, whose first reconcile pass has not landed, so no \
             limit has seen the orders the venue still holds. It fires the moment that pass lands, at the price then, \
             judged on the full book; it never lapses, and a cancel takes it out.",
        /// A core-held stop crossed its trigger while its account's trade link is down: held with its crossing, said once.
        CrossedWhileLinkDown { arm: OrderClientId, venue: Venue, symbol: Symbol, trigger: f64, account: AccountRef }
            => "core.held_stop.crossed_while_link_down":
            "CORE-HELD STOP {arm} on {venue} {symbol} crossed its trigger {trigger} while the trade link of account \
             {account} is DOWN: a close sent now would not reach the venue, so it is HELD with its crossing and fires \
             the moment that link is back, at the price then, whether or not the price is still through it.",
        /// The trade link of `account` is back up: the `count` stops it held fire now.
        ReleasedLinkUp { count: usize, account: AccountRef } => "core.held_stop.released_link_up":
            "CORE-HELD STOP(S) RELEASED: the trade link of account {account} is back up; the {count} stop(s) that \
             crossed while it was down fire NOW, at the price as it stands.",
        /// The account's first pass landed: its `count` held stops are released, the `crossed` fire now.
        Released { count: usize, account: AccountRef, crossed: usize } => "core.held_stop.released":
            "CORE-HELD STOP(S) RELEASED: {count} restored stop(s) of {account} were waiting for its first reconcile \
             pass, which has landed; the {crossed} a price crossed while held, or the restore walk found crossed \
             while the node was down, fire NOW, at the price as it stands, and the rest fire on the next tick that \
             crosses them.",
        /// `count` holds lapsed with no pass: released, the `crossed` fire now.
        HoldsLapsed { count: usize, secs: i64, crossed: usize } => "core.held_stop.holds_lapsed":
            "CORE-HELD STOP(S) hold LAPSED: {count} restored stop(s) waited {secs} s for a reconcile pass of their \
             account and none came (reconcile off, or its fetch keeps failing); they are released against the book \
             as it stands: the {crossed} a price crossed while held, or the restore walk found crossed while the node \
             was down, fire NOW, the rest on the next tick that crosses them",
        /// An operator's cancel `id` of a stop that had fired: it is not re-armed.
        Withdrawn { id: OrderClientId, arm: OrderClientId, venue: Venue, symbol: Symbol, close: NoteCoreHeldClose }
            => "core.held_stop.withdrawn":
            "cancel {id}: CORE-HELD STOP {arm} on {venue} {symbol} had FIRED; it will not be re-armed. The close it \
             sent {close}.",
        /// Its position is flat, closed by another order: the stop is disarmed.
        ClearedFlat { id: OrderClientId, venue: Venue, symbol: Symbol } => "core.held_stop.cleared_flat":
            "CORE-HELD STOP {id} CLEARED: its position in {venue} {symbol} is now flat, closed by another order, so a \
             stop that outlived it would close the next position opened on the far side of its trigger. Arm another \
             if you want one.",
        /// Its position is on the other side, at `position`: the stop is disarmed.
        ClearedOtherSide { id: OrderClientId, venue: Venue, symbol: Symbol, position: f64 }
            => "core.held_stop.cleared_other_side":
            "CORE-HELD STOP {id} CLEARED: its position in {venue} {symbol} is now on the other side ({position}), \
             closed by another order, so a stop that outlived it would close the next position opened on the far \
             side of its trigger. Arm another if you want one.",
        /// Its close was refused the same way as the one before: no re-arm.
        GaveUpSameRefusal { arm: OrderClientId, close: NoteCoreHeldClose, open: NoteCoreHeldOpen }
            => "core.held_stop.gave_up.same_refusal":
            "CORE-HELD STOP {arm} GAVE UP: the close it sent {close}, and the venue refused it the same way as the \
             close before it: a re-arm would be refused again, so {open} is UNPROTECTED. Look at the account, then \
             arm a stop again.",
        /// `max` re-arms in a row did not take the position: no re-arm.
        GaveUpMaxRearms { arm: OrderClientId, close: NoteCoreHeldClose, max: u8, open: NoteCoreHeldOpen }
            => "core.held_stop.gave_up.max_rearms":
            "CORE-HELD STOP {arm} GAVE UP: the close it sent {close}, {max} re-arms in a row did not take the \
             position and {open} is UNPROTECTED. Look at the account, then arm a stop again.",
        /// Armed again as `new_arm`, re-arm `n` of `max`.
        Rearmed {
            arm: OrderClientId,
            new_arm: OrderClientId,
            close: NoteCoreHeldClose,
            open: NoteCoreHeldOpen,
            qty: f64,
            trigger: f64,
            n: u8,
            max: u8,
        } => "core.held_stop.rearmed":
            "CORE-HELD STOP {arm} RE-ARMED as {new_arm}: the close it sent {close}, and {open} is still open. Armed \
             again for {qty} at {trigger} (re-arm {n} of {max}).",
        /// The re-arm itself failed.
        RearmFailed { arm: OrderClientId, close: NoteCoreHeldClose, open: NoteCoreHeldOpen }
            => "core.held_stop.rearm_failed":
            "CORE-HELD STOP {arm} could NOT be re-armed (its close {close}): {open} is UNPROTECTED. Arm a stop again.",
    }
}

vike_errors::error_enum! {
    /// **How a fired core-held stop's close ended** ([`NoteCoreHeldStop`]'s `close`): refused before it was
    /// registered, or the venue's orders `closes`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHeldClose with ids NoteCoreHeldCloseId {
        /// Refused before it was registered.
        RefusedBeforeRegistered => "core.held_stop.close.refused_before_registered":
            "was refused before it was registered",
        /// Its orders ended with the position still open.
        EndedOpen { closes: List } => "core.held_stop.close.ended_open":
            "({closes}) ended with the position still open (refused, or filled only in part)",
        /// Its orders are the venue's, which a cancel of the stop does not reach.
        VenuesOrder { closes: List } => "core.held_stop.close.venues_order":
            "({closes}) is the venue's order and is not cancelled by this",
    }
}

vike_errors::error_enum! {
    /// **What of a position a core-held stop leaves open** ([`NoteCoreHeldStop`]'s `open`): one field, so the widest
    /// sentence ([`NoteCoreHeldStop::Rearmed`]) holds `vike_errors::MAX_PARAMS` holes.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHeldOpen with ids NoteCoreHeldOpenId {
        /// `room` of `venue` `symbol`.
        Open { room: f64, venue: Venue, symbol: Symbol } => "core.held_stop.open": "{room} of {venue} {symbol}",
    }
}
