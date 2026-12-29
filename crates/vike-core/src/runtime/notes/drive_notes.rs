//! **What the strategy drive and the order flow say in the recent-events ring** ([`NoteCoreStrategyDrive`],
//! [`NoteCoreOrderFlow`]), by catalog id and typed params, never in words: the core writes the id word as the line and
//! the note as its typed twin ([`CoreThread::say_strategy_drive`], [`CoreThread::say_order_flow`]), and a screen puts
//! the words back (`vike_errors_table::words_of`). Each template is the sentence the core wrote itself before, byte for
//! byte (`crates/vike-core/src/runtime/tests/notes/order_path_notes.rs` keeps the old `format!`s and proves it per
//! variant), but two: an unrouted order event names its kind by its word and its order by its id, where the old line
//! printed both as their `Debug`, and an unrouted fill names its order by its id, where the old line printed the key's
//! `Debug`.
//!
//! shortcut: the mount-control lines sit in this file's own enum, not in the mounts family's catalog; the batch that
//! lands both may fold them in, ids unchanged.

use super::*;
use vike_errors::List;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::Venue;
use vike_risk::RefusalExecutionRisk;

vike_errors::error_enum! {
    /// **A line of the strategy drive** (`strategy_drive.rs`, `strategy_drive/hooks.rs`,
    /// `strategy_drive/broker_drain.rs`): a step broker dropped with verbs no drain reached, a re-tune that reached no
    /// mount, a sandboxed reply dropped, a strategy's modify refused before the gate. `mount` is a mount id.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreStrategyDrive with ids NoteCoreStrategyDriveId {
        /// Slot `slot`'s step broker was dropped holding `rows` buffered verbs no drain reached.
        BufferedDropped { slot: usize, mount: vike_model::MountId, rows: usize } => "core.broker.buffered_dropped":
            "BUFFERED ORDER DROPPED: mount {slot} (`{mount}`)'s step broker was dropped holding {rows} buffered \
             verb(s) no drain reached; none was sent",
        /// A re-tune of a mount its not-active policy stopped.
        ParamsStopped { mount: MountId } => "mount.params.stopped":
            "PARAMS REFUSED: mount `{mount}` is stopped by its not-active policy; `vike-trader trade strategy resume \
             {mount}` runs it again",
        /// A re-tune by series that no live mount hears.
        ParamsNoMountOn { venue: Venue, symbol: String, interval: BarInterval } => "mount.params.no_mount_on":
            "PARAMS REFUSED: no live strategy mount on {venue}/{symbol} @ {interval}",
        /// A re-tune by series that `count` live mounts hear (`mounts`, each in backticks): none is a safe guess.
        ParamsAmbiguous { count: usize, venue: Venue, symbol: String, interval: BarInterval, mounts: List }
            => "mount.params.ambiguous":
            "PARAMS REFUSED: {count} mounts share {venue}/{symbol} @ {interval} ({mounts}) — address one by mount id",
        /// A re-tune naming an empty mount id.
        ParamsEmptyId => "mount.params.empty_id": "PARAMS REFUSED: empty mount id",
        /// A re-tune naming a mount id (as stored) no live mount carries.
        ParamsNoSuchMount { mount: String } => "mount.params.no_such_mount":
            "PARAMS REFUSED: no live strategy mount with id `{mount}`",
        /// A re-tune naming a mount that runs another series than the sender believes.
        ParamsOtherSeries {
            mount: MountId,
            runs_venue: Venue,
            runs_symbol: String,
            runs_interval: String,
            venue: Venue,
            symbol: String,
            interval: BarInterval,
        } => "mount.params.other_series":
            "PARAMS REFUSED: mount `{mount}` runs {runs_venue}/{runs_symbol} @ {runs_interval}, not \
             {venue}/{symbol} @ {interval} (the sender's view of it is stale)",
        /// A sandboxed strategy's reply for a mount that is gone.
        ReplyNoMount { mount: MountId } => "mount.reply.no_mount":
            "REPLY DROPPED: no live strategy mount with id `{mount}`",
        /// A sandboxed strategy's reply whose parcel is of another type.
        ReplyWrongParcel { mount: MountId } => "mount.reply.wrong_parcel":
            "REPLY DROPPED: mount `{mount}` was sent a parcel of another type",
        /// A strategy's modify of `order` refused before the gate by its mount's budget latch or leverage cap
        /// (`refusal`, a latch's as its plain lane): the order keeps its terms.
        ModifyRefused { order: OrderClientId, refusal: RefusalExecutionRisk } => "order.strategy_modify_refused":
            "strategy modify of order {order} REFUSED, its terms kept: {refusal}",
        /// An account rule of `[risk]` (`vike_model::AccountRules`) cut an order of mount `mount` from `asked` to `sent`
        /// before it left (`broker_drain.rs`'s `tell_orders_resized`).
        OrderReduced { mount: MountId, asked: f64, sent: f64 } => "order.account_rule_reduced":
            "ORDER REDUCED by an account rule of [risk]: mount `{mount}`'s order from {asked} to {sent}, before it \
             left",
    }
}

vike_errors::error_enum! {
    /// **A line of the order flow no strategy owns, a rebalance's end and an order priced off delayed data**
    /// (`runtime/cold/order_events.rs`, `rebalance.rs`, `cold/data_delay.rs`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreOrderFlow with ids NoteCoreOrderFlowId {
        /// A terminal order event (`kind`, its `OrderEventKind` variant's word) on a pair a live mount sits on, whose
        /// order no mount minted.
        UnroutedEvent { kind: &'static str, order: OrderClientId, venue: Venue, symbol: Symbol }
            => "core.order.unrouted_event":
            "order event {kind} for {order} ({venue} {symbol}) reached no strategy: no mount minted it",
        /// A fill on a pair a live mount sits on, whose order no mount minted.
        UnroutedFill { side: i32, qty: f64, symbol: Symbol, price: f64, order: OrderClientId }
            => "core.order.unrouted_fill":
            "fill {side} {qty} {symbol} @ {price} for {order} reached no strategy: no mount minted its order",
        /// A rebalance of `mount` ended with every child gone as planned.
        RebalanceFilled { rebalance: String, mount: MountId } => "core.rebalance.filled":
            "{rebalance} of mount {mount} FILLED: every child went as planned",
        /// A rebalance of `mount` ended early, by `cause` (`CancelCause::word`).
        RebalanceEnded { rebalance: String, mount: MountId, cause: &'static str } => "core.rebalance.ended":
            "{rebalance} of mount {mount} ENDED: {cause}",
        /// An order that passed pre-trade was priced off data that is not real-time (`delay`, its word).
        PricedOffDelayed { order: OrderClientId, symbol: Symbol, delay: &'static str }
            => "core.order.priced_off_delayed":
            "PRE-TRADE {order} {symbol}: priced off {delay} data (recorded with the order; not a gate)",
    }
}

/// The word an unrouted order event names its kind by: its variant's name, its payload left to its own twin.
pub(in crate::runtime) fn event_kind_word(kind: &vike_model::OrderEventKind) -> &'static str {
    use vike_model::OrderEventKind;
    match kind {
        OrderEventKind::Accepted => "Accepted",
        OrderEventKind::Rejected { .. } => "Rejected",
        OrderEventKind::Denied { .. } => "Denied",
        OrderEventKind::Canceled { .. } => "Canceled",
        OrderEventKind::Expired => "Expired",
        OrderEventKind::Filled => "Filled",
        OrderEventKind::ModifyDenied { .. } => "ModifyDenied",
        OrderEventKind::ModifyRejected { .. } => "ModifyRejected",
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// `journaling/ring.rs`'s `say` of a strategy-drive note: its id word and its code, built only by a core that keeps
    /// the line.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_strategy_drive(&mut self, note: NoteCoreStrategyDrive) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }

    /// `journaling/ring.rs`'s `say` of an order-flow note.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_order_flow(&mut self, note: NoteCoreOrderFlow) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }
}
