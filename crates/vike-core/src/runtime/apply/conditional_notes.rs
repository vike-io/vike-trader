//! **What an arm, a disarm and a core-held stop say in the recent-events ring** ([`NoteCoreConditional`],
//! [`NoteCoreHeldStopArm`], whose wide arm sentence nests [`NoteCoreHeldStopTerm`]s), by catalog id and typed params,
//! never in words: the core writes the id word as the line and the note as its typed twin
//! ([`CoreThread::say_conditional`], [`CoreThread::say_held_stop_arm`]), and a screen puts the words back
//! (`vike_errors_table::words`). Each template is the sentence the core wrote itself before, byte for byte
//! (`crates/vike-core/src/runtime/tests/notes/order_path_notes.rs` keeps the old `format!`s and proves it per variant). A
//! clause a line said only sometimes is an id of its own, so a reader decides on the id, never on a word.
//!
//! shortcut: the arm refusals (`order.conditional.*`) sit in this file's own enum, not in `refusals.rs`'s
//! `RefusalCoreOrder` (the operator-verb half's file), and the core-held stop's lines in [`NoteCoreHeldStopArm`], not
//! beside `core_held.rs`'s (the reconcile family's); the batch that lands both families may fold them in, ids
//! unchanged.

use super::*;
use vike_errors::List;
use vike_marketdata::Symbol;
use vike_model::Venue;
use vike_risk::RefusalExecutionRisk;

vike_errors::error_enum! {
    /// **A line of an emulated conditional's arm or disarm** (`apply/conditional.rs`'s `arm_conditional_as` and
    /// `disarm_conditional`). An arm refused here armed nothing and minted no arm id, so each says `NotSent`; `arm` is
    /// an arm id.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreConditional with ids NoteCoreConditionalId {
        /// An arm on a STOPPED (or not running) account, refused by `refusal`, the submit tail's own.
        AccountStopped { refusal: RefusalCoreOrder } => outcome NotSent, "order.conditional.account_stopped":
            "ArmConditional REFUSED, nothing armed: {refusal}",
        /// An arm triggered by an index price: the core has no index lane, so it could never fire.
        IndexTrigger => outcome NotSent, "order.conditional.index_trigger":
            "ArmConditional REFUSED: trigger_by Index — the core has no index lane",
        /// An arm with no level: neither a price nor a trail.
        NoLevel => outcome NotSent, "order.conditional.no_level":
            "ArmConditional: neither price nor trail set — ignored",
        /// A trailing arm with no activation level and no mark to seed its extreme from.
        TrailingNoMark => outcome NotSent, "order.conditional.trailing_no_mark":
            "trailing-stop REFUSED: no mark to seed the extreme",
        /// An arm without a term its kind reads, or of a kind the core does not hold.
        NoKindTerms => outcome NotSent, "order.conditional.no_kind_terms":
            "ArmConditional REFUSED: an arm without a term its kind reads (a stop-limit's limit, a trailing-limit's \
             offset), or of a kind the core does not hold",
        /// An arm its journal record cannot restate whole.
        Unstatable => outcome NotSent, "order.conditional.unstatable":
            "ArmConditional REFUSED: the journal cannot state this arm whole (its kind or one of its terms), so a \
             restart would re-arm another order",
        /// The book refused a duplicate arm id (a resume contract broken upstream).
        DuplicateArm { arm: OrderClientId } => outcome NotSent, "order.conditional.duplicate_arm":
            "ArmConditional: duplicate arm id {arm} — REFUSED",
        /// An arm was disarmed by its id.
        Disarmed { arm: OrderClientId } => "core.conditional.disarmed": "conditional {arm} DISARMED",
        /// A disarm named no arm: a loud no-op.
        UnknownArm { arm: OrderClientId } => "core.conditional.unknown_arm":
            "DisarmConditional: unknown arm id {arm} — ignored",
    }
}

vike_errors::error_enum! {
    /// **A line of a core-held reduce-only stop's arm and fire** (`apply/conditional.rs`'s `arm_reduce_only_stop`,
    /// `strategy_drive/conditionals.rs`'s fire): armed, its part past the position not sent, dropped at the fire with
    /// nothing to send, fired. `arm` is the arm id, `side` the side's word (`vike_model::side_word`), `trigger` the
    /// level it fired at.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHeldStopArm with ids NoteCoreHeldStopArmId {
        /// A reduce-only stop the venue cannot hold is held by this node: what it is (`order`), when it fires
        /// (`when`), what the venue lacks (`what`), what it sends (`sends`) and how it is cancelled (`cancel`), each a
        /// [`NoteCoreHeldStopTerm`] (boxed: five inline would make this variant the enum's whole size).
        Armed {
            arm: OrderClientId,
            order: Box<NoteCoreHeldStopTerm>,
            when: Box<NoteCoreHeldStopTerm>,
            position: f64,
            venue: Venue,
            what: Box<NoteCoreHeldStopTerm>,
            sends: Box<NoteCoreHeldStopTerm>,
            cancel: Box<NoteCoreHeldStopTerm>,
        } => "core.held_stop.armed":
            "CORE-HELD STOP {arm} armed: {order} {when} (reduce-only; the position now is {position}). {venue} has NO \
             native reduce-only {what}, so THIS NODE holds it: it protects only while the node runs, NOT through an \
             outage or a restart gap. At the trigger it sends {sends} for at most the open position, or drops itself \
             if there is none. {cancel}",
        /// A stop fired with the closes in flight covering its position: its `qty`, which would open the other way,
        /// was refused by the gate (`refusal`) and not sent.
        FirePastPositionClosing {
            arm: OrderClientId,
            venue: Venue,
            symbol: Symbol,
            qty: f64,
            refusal: RefusalExecutionRisk,
        } => "core.held_stop.fire_past_position.closing":
            "STOP {arm} on {venue} {symbol} fired with its position already closing (the closes in flight cover it), \
             and the {qty} past it would open the other way, so it was NOT sent ({refusal})",
        /// A stop fired larger than its position: the close went out, and the `qty` past it, refused by the gate
        /// (`refusal`), was not sent.
        FirePastPositionLarger {
            arm: OrderClientId,
            venue: Venue,
            symbol: Symbol,
            qty: f64,
            refusal: RefusalExecutionRisk,
        } => "core.held_stop.fire_past_position.larger":
            "STOP {arm} on {venue} {symbol} fired larger than the position: the close went out, and the {qty} past it \
             would open the other way, so it was NOT sent ({refusal})",
        /// A core-held stop fired with no position on its side to reduce: nothing was sent.
        FireDroppedNoPosition { arm: OrderClientId, venue: Venue, symbol: Symbol, trigger: f64 }
            => "core.held_stop.fire_dropped.no_position":
            "REDUCE-ONLY STOP DROPPED: core-held stop {arm} on {venue} {symbol} fired at {trigger} but there is no \
             position on its side to reduce, so NOTHING was sent",
        /// A core-held stop fired with the closes in flight covering its whole position: nothing was sent.
        FireDroppedClosesCover { arm: OrderClientId, venue: Venue, symbol: Symbol, trigger: f64 }
            => "core.held_stop.fire_dropped.closes_cover":
            "REDUCE-ONLY STOP DROPPED: core-held stop {arm} on {venue} {symbol} fired at {trigger} but the closes \
             already in flight (market closes, crossing limits and the limits a fire released) cover the whole \
             position (if they fail the position is UNPROTECTED: re-arm the stop), so NOTHING was sent",
        /// A core-held stop fired its reduce-only market as `sent`, live: the stop is spent.
        FiredSpent {
            arm: OrderClientId,
            trigger: f64,
            side: &'static str,
            qty: f64,
            venue: Venue,
            symbol: Symbol,
            sent: List,
        } => "core.held_stop.fired.spent":
            "CORE-HELD STOP {arm} FIRED at {trigger}: {side} {qty} {venue} {symbol} reduce-only market sent as {sent}; \
             the stop is spent: if that order is refused or fills only in part, the rest of the position is \
             UNPROTECTED (re-arm the stop)",
        /// A core-held stop fired its reduce-only market as `sent`, refused at once: the position is unprotected.
        FiredRefused {
            arm: OrderClientId,
            trigger: f64,
            side: &'static str,
            qty: f64,
            venue: Venue,
            symbol: Symbol,
            sent: List,
        } => "core.held_stop.fired.refused":
            "CORE-HELD STOP {arm} FIRED at {trigger}: {side} {qty} {venue} {symbol} reduce-only market sent as {sent}; \
             that order was REFUSED at once, so the position is UNPROTECTED: re-arm the stop",
        /// A core-held stop fired and its reduce-only market minted no order: the position is unprotected.
        FiredNoOrder { arm: OrderClientId, trigger: f64, side: &'static str, qty: f64, venue: Venue, symbol: Symbol }
            => "core.held_stop.fired.no_order":
            "CORE-HELD STOP {arm} FIRED at {trigger}: {side} {qty} {venue} {symbol} reduce-only market sent as no \
             order; that order was REFUSED at once, so the position is UNPROTECTED: re-arm the stop",
        /// [`Self::FiredSpent`] of a reduce-only limit at `limit`.
        FiredLimitSpent {
            arm: OrderClientId,
            trigger: f64,
            side: &'static str,
            qty: f64,
            venue: Venue,
            symbol: Symbol,
            limit: f64,
            sent: List,
        } => "core.held_stop.fired_limit.spent":
            "CORE-HELD STOP {arm} FIRED at {trigger}: {side} {qty} {venue} {symbol} reduce-only limit at {limit} sent \
             as {sent}; the stop is spent: if that order is refused or fills only in part, the rest of the position \
             is UNPROTECTED (re-arm the stop)",
        /// [`Self::FiredRefused`] of a reduce-only limit at `limit`.
        FiredLimitRefused {
            arm: OrderClientId,
            trigger: f64,
            side: &'static str,
            qty: f64,
            venue: Venue,
            symbol: Symbol,
            limit: f64,
            sent: List,
        } => "core.held_stop.fired_limit.refused":
            "CORE-HELD STOP {arm} FIRED at {trigger}: {side} {qty} {venue} {symbol} reduce-only limit at {limit} sent \
             as {sent}; that order was REFUSED at once, so the position is UNPROTECTED: re-arm the stop",
        /// [`Self::FiredNoOrder`] of a reduce-only limit at `limit`.
        FiredLimitNoOrder {
            arm: OrderClientId,
            trigger: f64,
            side: &'static str,
            qty: f64,
            venue: Venue,
            symbol: Symbol,
            limit: f64,
        } => "core.held_stop.fired_limit.no_order":
            "CORE-HELD STOP {arm} FIRED at {trigger}: {side} {qty} {venue} {symbol} reduce-only limit at {limit} sent \
             as no order; that order was REFUSED at once, so the position is UNPROTECTED: re-arm the stop",
    }
}

vike_errors::error_enum! {
    /// **A phrase of [`NoteCoreHeldStopArm::Armed`]'s sentence**, never a line of its own: the order, when it fires
    /// (and how far a trailing one trails, and what an adjustment makes it), what the venue lacks, what it sends and
    /// how it is cancelled. Each phrase is one the arm's note wrote before (`core_held_terms`), byte for byte.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHeldStopTerm with ids NoteCoreHeldStopTermId {
        /// The order: its side's word, size and instrument.
        Order { side: &'static str, qty: f64, venue: Venue, symbol: Symbol } => "core.held_stop.term.order":
            "{side} {qty} {venue} {symbol}",
        /// A stop (or stop-limit) fires when the price crosses its trigger.
        Crosses { trigger: f64 } => "core.held_stop.term.crosses": "when the price crosses {trigger}",
        /// A take-profit fires when the price touches its trigger.
        Touches { trigger: f64 } => "core.held_stop.term.touches": "when the price touches {trigger}",
        /// A trailing kind fires when the price comes back `distance` from its best.
        ComesBack { distance: Box<NoteCoreHeldStopTerm> } => "core.held_stop.term.comes_back":
            "when the price comes back {distance} from its best",
        /// …once it has reached its `activation` level.
        ComesBackOnce { distance: Box<NoteCoreHeldStopTerm>, activation: f64 }
            => "core.held_stop.term.comes_back_once":
            "when the price comes back {distance} from its best once it has reached {activation}",
        /// A trailing take-profit that sells fires when the price rises `distance` off its low.
        RisesOffLow { distance: Box<NoteCoreHeldStopTerm> } => "core.held_stop.term.rises_off_low":
            "when the price rises {distance} off its low",
        /// A trailing take-profit that buys fires when the price falls `distance` off its high.
        FallsOffHigh { distance: Box<NoteCoreHeldStopTerm> } => "core.held_stop.term.falls_off_high":
            "when the price falls {distance} off its high",
        /// A stop with an adjustment: when it fires, and what it becomes once the price reaches `at`.
        Adjusted { when: Box<NoteCoreHeldStopTerm>, at: f64, target: Box<NoteCoreHeldStopTerm> }
            => "core.held_stop.term.adjusted": "{when}, and once the price reaches {at} it becomes {target}",
        /// A trail in price.
        Trail { trail: f64 } => "core.held_stop.term.trail": "{trail}",
        /// A trail in percent.
        TrailPercent { percent: f64 } => "core.held_stop.term.trail_percent": "{percent}%",
        /// An adjustment's target: a stop.
        BecomesStop { stop: f64 } => "core.held_stop.term.becomes_stop": "a stop at {stop}",
        /// An adjustment's target: a stop-limit.
        BecomesStopLimit { stop: f64, limit: f64 } => "core.held_stop.term.becomes_stop_limit":
            "a stop-limit at {stop}, limit {limit}",
        /// An adjustment's target: a trailing stop from `stop` by `distance`.
        BecomesTrailing { stop: f64, distance: Box<NoteCoreHeldStopTerm> }
            => "core.held_stop.term.becomes_trailing": "a trailing stop from {stop} by {distance}",
        /// What the venue lacks: the kind.
        LacksKind { kind: vike_model::OrderType } => "core.held_stop.term.lacks_kind": "{kind}",
        /// What the venue lacks: the kind with its adjustment.
        LacksAdjustable { kind: vike_model::OrderType } => "core.held_stop.term.lacks_adjustable":
            "adjustable {kind}",
        /// What the venue lacks: the kind with a percent trail.
        LacksPercent { kind: vike_model::OrderType } => "core.held_stop.term.lacks_percent": "percent {kind}",
        /// It sends a market.
        SendsMarket => "core.held_stop.term.sends_market": "a market",
        /// It sends a limit at `limit`.
        SendsLimit { limit: f64 } => "core.held_stop.term.sends_limit": "a limit at {limit}",
        /// It sends a limit `offset` past the level it fires at.
        SendsLimitOffset { offset: f64 } => "core.held_stop.term.sends_limit_offset":
            "a limit {offset} past the stop level it fires at",
        /// The operator cancels it by its arm id.
        CancelById => "core.held_stop.term.cancel_by_id": "Cancel it by this id.",
        /// …or by the explicit id it was armed under.
        CancelByIdOrNamed { named: OrderClientId } => "core.held_stop.term.cancel_by_id_or_named":
            "Cancel it by this id or by {named}.",
        /// A mount armed it: its own mass-cancel clears it.
        CancelByIdMount { mount: &'static str } => "core.held_stop.term.cancel_by_id_mount":
            "Cancel it by this id. Armed by the strategy mount `{mount}`, which cancels it with its own mass-cancel.",
        /// A mount armed it under an explicit id.
        CancelByIdOrNamedMount { named: OrderClientId, mount: &'static str }
            => "core.held_stop.term.cancel_by_id_or_named_mount":
            "Cancel it by this id or by {named}. Armed by the strategy mount `{mount}`, which cancels it with its own \
             mass-cancel.",
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// `journaling/ring.rs`'s `say` of an arm's or a disarm's note: its id word and its code, built only by a core that
    /// keeps the line.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_conditional(&mut self, note: NoteCoreConditional) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }

    /// `journaling/ring.rs`'s `say` of a core-held stop's note. Lent: the caller logs the same note first, so it is
    /// not copied into this call.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_held_stop_arm(&mut self, note: &NoteCoreHeldStopArm) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }
}

/// The arm note's two phrases for the core-held arm of `req` (its `trigger` as armed, its fire's
/// `limit`, if any): when it fires, and what it sends. A stop's words are the words its note always had.
pub(crate) fn core_held_terms(
    req: &OrderRequest,
    trigger: f64,
    limit: Option<f64>,
) -> (NoteCoreHeldStopTerm, NoteCoreHeldStopTerm) {
    use vike_model::{OrderStopAdjustTo, OrderType};
    // how far a trailing kind trails: its percent, else its trail in price
    let trail_of = |trail: Option<f64>, percent: Option<f64>| {
        Box::new(match percent {
            Some(percent) => NoteCoreHeldStopTerm::TrailPercent { percent },
            None => NoteCoreHeldStopTerm::Trail { trail: trail.unwrap_or(0.0) },
        })
    };
    let when = if req.order_type == OrderType::TrailingTakeProfit {
        let distance = trail_of(req.trail, req.trail_percent);
        if req.side < 0 {
            NoteCoreHeldStopTerm::RisesOffLow { distance }
        } else {
            NoteCoreHeldStopTerm::FallsOffHigh { distance }
        }
    } else if req.order_type.is_trailing() {
        let distance = trail_of(req.trail, req.trail_percent);
        match req.trigger_price {
            Some(activation) => NoteCoreHeldStopTerm::ComesBackOnce { distance, activation },
            None => NoteCoreHeldStopTerm::ComesBack { distance },
        }
    } else if req.order_type == OrderType::TakeProfit {
        NoteCoreHeldStopTerm::Touches { trigger }
    } else {
        NoteCoreHeldStopTerm::Crosses { trigger }
    };
    let when = match req.adjust {
        Some(a) => {
            let target = match a.to {
                OrderStopAdjustTo::Stop { stop } => NoteCoreHeldStopTerm::BecomesStop { stop },
                OrderStopAdjustTo::StopLimit { stop, limit } => {
                    NoteCoreHeldStopTerm::BecomesStopLimit { stop, limit }
                }
                OrderStopAdjustTo::Trailing { stop, trail, trail_percent } => {
                    let distance = trail_of(trail, trail_percent);
                    NoteCoreHeldStopTerm::BecomesTrailing { stop, distance }
                }
            };
            NoteCoreHeldStopTerm::Adjusted {
                when: Box::new(when),
                at: a.at,
                target: Box::new(target),
            }
        }
        None => when,
    };
    let sends = match (limit, req.limit_offset) {
        (Some(limit), _) => NoteCoreHeldStopTerm::SendsLimit { limit },
        (None, Some(offset)) => NoteCoreHeldStopTerm::SendsLimitOffset { offset },
        (None, None) => NoteCoreHeldStopTerm::SendsMarket,
    };
    (when, sends)
}
