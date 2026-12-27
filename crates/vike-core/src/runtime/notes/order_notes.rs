//! What the core's recent-events ring says about an operator's order verbs, by catalog id and typed params (decision
//! 0319): a line is its id alone, and its twin (`vike_execution::RecentLine::Runtime`) carries the note, which a screen
//! puts into words from the generated table (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`). The core
//! renders none of them; each literal is the bytes its line wrote before it was typed, and
//! `crates/vike-core/src/runtime/tests/notes/order_notes.rs` proves each renders back.
//!
//! [`NoteCoreOrder`] is the verbs' notes (a linked group's, a combo's, a modify's, an exercise's, a cancel's that
//! reached no row), [`NoteCoreFigure`] a price one of them names or leaves out, and [`NoteCoreReconCancel`] the
//! operator's `recon cancel <id>` (decision 0196's rule (b)). The refusals of an order client id or an account a
//! command names are `vike_model::RefusalOrderClientId` and `vike_model::RefusalOrderAccount`, which other producers say
//! too. Each is said through `CoreThread::say_note`, cold, never on the per-message fold.

use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{OrderClientId, Venue};

vike_errors::error_enum! {
    /// What the core says about an operator's order verb (this module's doc). `venue` is the venue whose row judged
    /// it (the routed engine's, else the payload's); `legs` a group's leg count; `order` an id as the command named
    /// it, `root` the id a modify was asked of and `old`/`new` the orders it moves between.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreOrder with ids NoteCoreOrderId {
        /// A paper engine admitted a reduce-only order its venue's live adapter refuses (decision 0201): `venue` and
        /// `kind` are `live`'s own words, once per venue and order type.
        PaperLiveWouldRefuse { venue: vike_model::Venue, kind: String, live: vike_venues::PreflightDeny }
            => "core.order.paper_live_would_refuse":
            "paper: the live {venue} adapter would refuse this ({kind}): a demo or live account refuses it ({live}), so \
             what works here does not work there",
        /// A bracket refused whole for its `leg` leg, which the venue's row refuses.
        BracketLegRefused { venue: Venue, leg: &'static str, refusal: vike_venues::PreflightDeny }
            => outcome NotSent, "core.order.bracket.leg_refused":
            "bracket for {venue} REFUSED WHOLE, nothing was sent: its {leg} leg is refused ({refusal})",
        /// A bracket refused whole before anything was journaled: its sender's stem.
        BracketRefusedWhole { venue: Venue, symbol: Symbol, refusal: vike_model::RefusalOrderGroup }
            => outcome NotSent, "core.order.bracket.refused_whole":
            "bracket on {venue} {symbol} REFUSED WHOLE, nothing was sent: {refusal}",
        /// A bracket's exit held off the venue until its entry fills.
        BracketExitHeld { order: OrderClientId } => "core.order.bracket.exit_held":
            "bracket exit {order} held pending entry fill",
        /// An order list's leg held off the venue until its parent fills.
        ListLegHeld { order: OrderClientId } => "core.order.list.leg_held":
            "order list leg {order} held pending entry fill",
        /// An order list that cannot be built as stated (`vike_model::build_order_list`).
        ListRefused { venue: Venue, symbol: Symbol, refusal: vike_model::RefusalOrderList }
            => outcome NotSent, "core.order.list.refused":
            "order list on {venue} {symbol} REFUSED, nothing was sent: {refusal}",
        /// An order list refused whole for a leg its venue's row refuses.
        ListLegRefusedWhole { legs: usize, venue: Venue, symbol: Symbol, refusal: vike_venues::PreflightDeny }
            => outcome NotSent, "core.order.list.leg_refused_whole":
            "order list of {legs} legs on {venue} {symbol} REFUSED WHOLE, nothing was sent: {refusal}",
        /// An order list refused whole because its venue cannot hold it (`vike_venues::order_list_refusal`).
        ListVenueCannotHold {
            legs: usize,
            venue: Venue,
            symbol: Symbol,
            refusal: vike_venues::refusals::RefusalVenuesOrder,
        } => outcome NotSent, "core.order.list.venue_cannot_hold":
            "order list of {legs} legs on {venue} {symbol} REFUSED WHOLE, nothing was sent: {refusal}",
        /// An order list refused whole because a leg's id `order` is in use.
        ListOrderIdInUse { legs: usize, venue: Venue, symbol: Symbol, order: OrderClientId }
            => outcome NotSent, "core.order.list.order_id_in_use":
            "order list of {legs} legs on {venue} {symbol} REFUSED WHOLE, nothing was sent: its order id {order} is \
             already used",
        /// A hand-built combo its own rules refuse, before an id is minted.
        ComboRefused { refusal: vike_model::ComboError } => outcome NotSent, "core.order.combo.refused":
            "combo REFUSED: {refusal}",
        /// A combo refused whole because its sender's id `order` is in use.
        ComboOrderIdInUse { venue: Venue, order: OrderClientId } => outcome NotSent,
            "core.order.combo.order_id_in_use":
            "combo on {venue} REFUSED WHOLE, nothing was sent: its order id {order} is already used",
        /// A combo whose spec failed its second validation (unreachable: the first one passed).
        ComboRevalidationFailed => outcome NotSent, "core.order.combo.revalidation_failed":
            "combo REFUSED: spec failed re-validation",
        /// A cancel-then-new modify of a limit order begun: the replacement's terms and what the venue does.
        ModifyBegunLimit {
            root: OrderClientId,
            price: NoteCoreFigure,
            qty: f64,
            mode: vike_venues::venue_modify_mode::NoteVenuesModifyMode,
        } => "core.order.modify.begun.limit":
            "MODIFY {root} (new price {price}, qty {qty}): {mode}",
        /// [`Self::ModifyBegunLimit`] of a stop-limit or a take-profit: its limit, with the trigger it keeps.
        ModifyBegunStopLimit {
            root: OrderClientId,
            limit: NoteCoreFigure,
            trigger: NoteCoreFigure,
            qty: f64,
            mode: vike_venues::venue_modify_mode::NoteVenuesModifyMode,
        } => "core.order.modify.begun.stop_limit":
            "MODIFY {root} (new limit {limit}, trigger {trigger}, qty {qty}): {mode}",
        /// [`Self::ModifyBegunLimit`] of every other kind: its trigger.
        ModifyBegunTrigger {
            root: OrderClientId,
            trigger: NoteCoreFigure,
            qty: f64,
            mode: vike_venues::venue_modify_mode::NoteVenuesModifyMode,
        } => "core.order.modify.begun.trigger":
            "MODIFY {root} (new trigger {trigger}, qty {qty}): {mode}",
        /// A cancel-first modify whose cancel of `old` the venue has not confirmed yet.
        ModifyCancelUnconfirmedYet { root: OrderClientId, old: OrderClientId } => "core.order.modify.cancel_unconfirmed_yet":
            "MODIFY {root}: the venue has not confirmed the cancel of {old} yet; the new terms are placed the moment it \
             does",
        /// A modify that did what was asked: `old` replaced by `new`.
        ModifyReplaced { root: OrderClientId, old: OrderClientId, new: OrderClientId } => "core.order.modify.replaced":
            "MODIFY {root}: order {old} was replaced by {new}",
        /// A cancel of `order` that reached no live order and withdrew the modify of `old` in flight, whose cancel had
        /// landed and whose replacement was not placed yet (`CoreThread::withdraw_modifies`).
        CancelWithdrewModify { order: OrderClientId, old: OrderClientId } => "core.order.cancel.withdrew_modify":
            "cancel {order}: the move of {old} was withdrawn before its replacement was placed, so nothing of this \
             order rests",
        /// An option exercise its own terms refuse, or a venue off the roster.
        ExerciseRefused { qty: f64, symbol: Symbol, venue: Venue, refusal: vike_model::RefusalOrderExercise }
            => outcome NotSent, "core.order.exercise.refused":
            "exercise of {qty} {symbol} on {venue} REFUSED, nothing was sent: {refusal}",
        /// An option exercise on a STOPPED account (decision 0169).
        ExerciseAccountStopped { qty: f64, symbol: Symbol, venue: Venue, refusal: crate::RefusalCoreOrder }
            => outcome NotSent, "core.order.exercise.account_stopped":
            "exercise of {qty} {symbol} on {venue} REFUSED, nothing was sent: {refusal}",
        /// An option exercise its venue refuses (`vike_venues::venue_caps::exercise_refusal`).
        ExerciseVenueRefused {
            qty: f64,
            symbol: Symbol,
            venue: Venue,
            refusal: vike_venues::refusals::RefusalVenuesOrder,
        } => outcome NotSent, "core.order.exercise.venue_refused":
            "exercise of {qty} {symbol} on {venue} REFUSED, nothing was sent: {refusal}",
        /// A command that carries a rebalance, a strategy's verb (`rebalance` its name).
        RebalanceCommanded { rebalance: String, denial: vike_model::RefusalOrderDenial }
            => outcome NotSent, "core.order.rebalance.commanded":
            "{rebalance} REFUSED, nothing was sent: {denial}: a rebalance is a strategy's verb, worked by its mount's \
             drain, and no command carries one",
        /// A mass cancel naming a symbol and no venue: it cancels nothing.
        MassCancelSymbolWithoutVenue => "core.order.mass_cancel.symbol_without_venue":
            "MassCancel: symbol without venue is ignored",
        /// A market exit under HALT, flattening its `legs` anyway (a halt admits a covered reduce).
        MarketExitHalted { legs: usize } => "core.order.market_exit.halted":
            "MarketExit: HALTED — flattening anyway ({legs} leg(s)); halt admits covered reduces",
        /// A flatten's close of `venue` `symbol` (an operator's, a margin call's, a budget latch's) took the `count`
        /// resting orders `orders` that would open the opposite side once it filled (`CoreThread::take_resting_closes`).
        ClosesTaken { venue: Venue, symbol: Symbol, count: usize, orders: String } => "core.order.flatten.closes_taken":
            "closing {venue} {symbol}: {count} resting order(s) that would open the opposite side once the close \
             fills were taken before it was sent (cancelled, cut down to what stays, or held by the node until the \
             close ends): {orders}",
        /// [`Self::ClosesTaken`] of a close the gate refuses here: nothing was cancelled, and `orders` still rest.
        ClosesLeftRefused { venue: Venue, symbol: Symbol, count: usize, orders: String }
            => "core.order.flatten.closes_left_refused":
            "closing {venue} {symbol}: the close is refused here, so NOTHING was cancelled; {count} resting order(s) \
             would open the opposite side if the position is closed another way: {orders}",
        /// [`Self::ClosesTaken`] of a close sent while the market is closed: nothing was cancelled.
        ClosesLeftMarketClosed { venue: Venue, symbol: Symbol, count: usize, orders: String }
            => "core.order.flatten.closes_left_market_closed":
            "closing {venue} {symbol}: the market is closed, so NOTHING was cancelled; the close goes to the venue, \
             which may refuse it while closed: flatten again once it opens. {count} resting order(s) would open the \
             opposite side once it fills: {orders}",
        /// A flatten's close of `venue` `symbol` did not fill all of it (it ended so, or a restored one is still out at
        /// the end of its wait) while `open` of the position still stands (`CoreThread::settle_takes`), and the
        /// `count` closing orders `orders` it took are not back whole: the venue orders whose cancel landed (each owner
        /// heard its end), the held exits it dropped, a cut-down order that landed and an arm or held order put back cut
        /// (each named with the size it rests at), and what the core held that no longer fits what is open. What fits is
        /// back.
        ProtectionLost { venue: Venue, symbol: Symbol, count: usize, orders: String, open: f64 }
            => "core.order.flatten.protection_lost":
            "PROTECTION LOST closing {venue} {symbol}: the close did not fill all of it and {open} is still open, \
             but {count} closing order(s) it took are not back whole: {orders}. Place the protection again",
        /// [`Self::ProtectionLost`]'s other half: the `count` venue orders `orders` the close took whose cancel was
        /// refused or never sent still rest at the venue, within what is still open beside what else of their class
        /// rests, so they still protect and are not to be placed again.
        ClosesStillResting { venue: Venue, symbol: Symbol, count: usize, orders: String }
            => "core.order.flatten.closes_still_resting":
            "closing {venue} {symbol}: the close did not fill all of it, and {count} order(s) it took still rest at \
             the venue (cancel refused, still resting), so they still protect: {orders}. Do not place them again",
        /// A flatten's close of `venue` `symbol` filled, all of it or part, but the `count` venue orders `orders` it took
        /// still rest (their cancel was refused or never sent) and would close more than is still open beside what else
        /// of it rests: each would open the opposite side, so it is cancelled again.
        ClosesCancelRefused { venue: Venue, symbol: Symbol, count: usize, orders: String }
            => "core.order.flatten.closes_cancel_refused":
            "closing {venue} {symbol}: {count} order(s) it took still rest at the venue (cancel refused, still \
             resting) and would close more than is still open beside what else of it rests, so each would open the \
             opposite side: {orders}. Their cancel is sent again; cancel them at the venue if they stay",
        /// A flatten's close of `venue` `symbol` was settled at the end of its wait (`CoreThread::closes_wait_bound`),
        /// but what the `count` orders `orders` of it are now is not known: a cancel or cut it sent, or the close itself,
        /// is not answered, or the node restarted and no reconcile pass has read the venue's orders back. `again` of
        /// them, each larger than what may stay, had their cancel sent again.
        ClosesUnconfirmed { venue: Venue, symbol: Symbol, count: usize, orders: String, again: usize }
            => "core.order.flatten.closes_unconfirmed":
            "closing {venue} {symbol}: {count} order(s) of the close are UNCONFIRMED (a cancel, a cut or the close \
             itself is not answered, or the venue's orders are not read back since the restart): {orders}. Check \
             them at the venue: one still resting may close more than is open, one gone protects nothing. Cancels \
             sent again, each for one larger than what may stay: {again}",
        /// A flatten's close of `venue` `symbol` settled while its account is STOPPED: the stop cancelled the account's
        /// orders and nothing may rest on a stopped account, so none of the `count` orders `orders` it took goes back.
        ClosesAccountStopped { venue: Venue, symbol: Symbol, count: usize, orders: String }
            => "core.order.flatten.closes_account_stopped":
            "closing {venue} {symbol}: the account is stopped, so nothing it took goes back: {count} order(s): \
             {orders}. The stop cancelled the account's orders; check the venue before the account runs again",
        /// A latched mount's close of `venue` `symbol` restored after a restart whose mount was never mounted again by
        /// the end of its wait: its share is not known, so none of the `count` orders `orders` it took goes back.
        ClosesOwnerGone { venue: Venue, symbol: Symbol, count: usize, orders: String }
            => "core.order.flatten.closes_owner_gone":
            "closing {venue} {symbol}: the latched mount whose close this was is not mounted again, so its share is \
             not known and nothing it took goes back: {count} order(s): {orders}. Each the venue may still hold had \
             its cancel sent again; place the mount's protection again once it runs",
        /// A refolded `OrderOn` naming no engine.
        OrderOnNoEngine { route_key: String } => outcome NotSent, "core.order.order_on.no_engine":
            "OrderOn REFUSED: no engine for route key {route_key}",
        /// An operator's cancel scope on `venue` whose `count` held `UnknownOrder` rows (`rows` names them) its
        /// registry walk cannot reach (`verb`: `MassCancel`, `MarketExit (its cancel leg)`).
        UnreachedRows { verb: &'static str, venue: Venue, count: usize, rows: String } => outcome NotSent,
            "core.order.cancel.unreached_rows":
            "{verb} on {venue}: {count} order(s) the venue reports are NOT cancelled, because this node's order \
             registry does not hold them (held as UnknownOrder {rows}; see `vike-trader trade reconcile ls`). Nothing \
             was sent for them: cancel them at the venue",
        /// [`Self::UnreachedRows`] of a scope naming no venue: every engine's.
        UnreachedRowsNode { verb: &'static str, count: usize, rows: String } => outcome NotSent,
            "core.order.cancel.unreached_rows_node":
            "{verb} on this node: {count} order(s) the venue reports are NOT cancelled, because this node's order \
             registry does not hold them (held as UnknownOrder {rows}; see `vike-trader trade reconcile ls`). Nothing \
             was sent for them: cancel them at the venue",
        /// [`Self::UnreachedRows`] of a scope naming a symbol, which a held row is not filed by: `count` is a bound.
        UnreachedRowsUpTo { verb: &'static str, venue: Venue, count: usize, rows: String } => outcome NotSent,
            "core.order.cancel.unreached_rows_up_to":
            "{verb} on {venue} (a symbol was named): up to {count} order(s) the venue reports are NOT cancelled, \
             because this node's order registry does not hold them (held as UnknownOrder {rows}; the held rows are \
             not filed by symbol, so some may rest on another one; see `vike-trader trade reconcile ls`). Nothing was \
             sent for them: cancel them at the venue",
        /// The per-owner closing-only law admitted `order` on `venue` `symbol` but did not let it leave `reduce_only`
        /// (door spec §1 step 8): the flag does not fit the account's position at the venue, or the venue cannot flag
        /// its kind. It leaves plain and is counted against its owner's own share.
        ReduceOnlyNotSet { order: OrderClientId, venue: Venue, symbol: Symbol }
            => "core.order.reduce_only_not_set":
            "{order} on {venue} {symbol} leaves WITHOUT reduce_only: the flag does not fit the account's position at \
             the venue (it would be cut or refused there), so the order is counted against its owner's own share",
    }
}

vike_errors::error_enum! {
    /// A price a [`NoteCoreOrder`] names, or leaves out: written as Rust writes the figure, `-` when there is none.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum NoteCoreFigure with ids NoteCoreFigureId {
        /// The figure.
        Set { value: f64 } => "core.figure.set": "{value}",
        /// No figure.
        Unset => "core.figure.unset": "-",
    }
}

impl NoteCoreFigure {
    /// `value`'s note: [`Self::Set`], or [`Self::Unset`] for none.
    pub(crate) fn of(value: Option<f64>) -> Self {
        value.map_or(Self::Unset, |value| Self::Set { value })
    }
}

vike_errors::error_enum! {
    /// The operator's `recon cancel <row>` (`CoreThread::cancel_reconcile_order`): the cancel SENT for the venue order
    /// one held `UnknownOrder` row names, or why nothing was sent. `account` is the row's route key.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreReconCancel with ids NoteCoreReconCancelId {
        /// The cancel left for `order` (`detail` the row's words); nothing was folded.
        Sent { row: u64, venue: Venue, order: OrderClientId, account: AccountRef, detail: String }
            => "core.recon_cancel.sent":
            "RECON cancel #{row}: cancel SENT to {venue} for order client id {order} [account {account}] ({detail}). \
             Nothing was folded and the row stays until a reconcile pass no longer raises it; if it is still listed \
             after the next pass the venue did not cancel the order",
        /// No held row has the id.
        NoRow { row: u64 } => outcome NotSent, "core.recon_cancel.refused.no_row":
            "RECON cancel #{row}: REFUSED, nothing sent: no held row has that id (cleared by a later pass, or not \
             raised since the restart): run `vike-trader trade reconcile ls`",
        /// The row is of another kind than `UnknownOrder` (`kind` its word, `ReconcileDivergenceKind::word`).
        NotUnknownOrder { row: u64, kind: &'static str } => outcome NotSent,
            "core.recon_cancel.refused.not_unknown_order":
            "RECON cancel #{row}: REFUSED, nothing sent: this is a {kind} row; the verb cancels the venue order of an \
             UnknownOrder row and nothing else (`vike-trader trade reconcile confirm` resolves the other kinds)",
        /// The account's latest pass no longer raises the row.
        Stale { row: u64, account: AccountRef } => outcome NotSent, "core.recon_cancel.refused.stale":
            "RECON cancel #{row}: REFUSED, nothing sent: the latest pass of {account} no longer raises it; nothing was \
             sent",
        /// The node runs no engine for the row's account.
        NoEngine { row: u64, account: AccountRef } => outcome NotSent, "core.recon_cancel.refused.no_engine":
            "RECON cancel #{row}: REFUSED, nothing sent: this node runs no engine for {account}",
        /// The account runs at `tier`, and the verb works on a demo account only (decision 0196).
        NotDemo { row: u64, account: AccountRef, tier: &'static str } => outcome NotSent,
            "core.recon_cancel.refused.not_demo":
            "RECON cancel #{row}: REFUSED, nothing sent: {account} runs at the {tier} tier and this verb works on a \
             demo account only: cancel the order at the venue",
        /// The row carries no id the venue can cancel by.
        NoOrderId { row: u64 } => outcome NotSent, "core.recon_cancel.refused.no_order_id":
            "RECON cancel #{row}: REFUSED, nothing sent: this row carries no id the venue can cancel by: cancel the \
             order at the venue",
        /// The node's order registry holds the row's `order`: `cancel` reaches it.
        RegistryHolds { row: u64, order: OrderClientId } => outcome NotSent,
            "core.recon_cancel.refused.registry_holds":
            "RECON cancel #{row}: REFUSED, nothing sent: this node's order registry holds {order}: use `vike-trader trade \
             order cancel {order}`; this verb is for orders the registry does not hold",
        /// The account's client did not send the cancel (`why` its words).
        NotSent { row: u64, why: &'static str } => outcome NotSent, "core.recon_cancel.refused.not_sent":
            "RECON cancel #{row}: REFUSED, nothing sent: the cancel was not sent: {why}",
    }
}
