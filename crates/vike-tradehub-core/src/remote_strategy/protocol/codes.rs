//! **The pipe's numbers** (the owner's rule of 2026-12-02: our wires carry typed numbers, text only for a venue, a
//! setting or a person's display): how a value serde would write as a WORD crosses the sandbox pipe instead.
//!
//! - **A variant crosses as its INDEX**, its place in its enum's declaration. rmp-serde writes a derived enum's
//!   variant by its NAME (a string written, checked as UTF-8 and matched, per message) and has no other form, but
//!   the derived `Deserialize` reads a variant by its name or by its index alike. So the pipe's own enums
//!   ([`ToChild`], [`Hook`], [`FromChild`], [`BrokerCall`]) and the model's enums they carry are WRITTEN here, by
//!   hand, in the derive's externally tagged form with the index for the name ([`tagged`]: a one-entry map from the
//!   index to the payload, a struct variant's payload the tuple of its fields in order; a unit variant the bare
//!   index), and the other end reads them through its unchanged derive. ⚠ So an index written here IS the variant's
//!   place in its declaration: a variant goes LAST, never between two, and a reorder is a change to both.
//! - **A payload's symbol crosses as its index** ([`super::Event::symbol`], decision 0321), so its field is not
//!   written at all ([`TickQuote`], [`TickTrade`], [`TickMark`], [`Fill`], [`TradeClosedRow`]): a tick's symbol is its
//!   LAST field, defaulted, so the derive reads the tick without it; the others are read back here ([`read_mark`],
//!   [`read_fill`], [`read_closed`]), the symbol empty until the child puts it back.
//! - **A value whose serde is a hand-written WORD** (a cancel's cause, a denial) crosses as its code and is read back
//!   here ([`read_order_event`]), since its own `Deserialize` reads only the word. The arming block of a not-running
//!   account's status stays its word ([`NotRunningReason`]'s form says why).
//!
//! Both ends are one build, checked at the handshake (`vike_hub_protocol::child_pipe::check_build`), so an index or a
//! code no value of this build holds is refused, which two copies of one build never send.

use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Deserializer, Serialize, de};
use vike_errors::NestedError;
use vike_errors::code_serde::Bare;
use vike_marketdata::{Symbol, TickQuote, TickTrade};
use vike_model::events::{CancelCause, RejectCause};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    ContingencyType, ContractValue, Fill, FillMode, NotRunningReason, OrderEvent, OrderEventKind,
    OrderListLeg, OrderPlacement, OrderStrategyId, OrderTerms, OrderType, RefusalOrderDenial,
    RefusalOrderDenialId, StreamDelay, TickMark, TimeInForce, TradeClosedRow, TradingState,
    TradingStatus, TradingStatusCause,
};

use super::{BrokerCall, FromChild, Hook, ToChild};

/// Variant `index` of an enum with its `payload`, as the derived `Deserialize` reads it (the module doc). The payload
/// goes as a newtype named `variant` (`Enum::Variant`), which msgpack writes as the payload itself and the wire's text
/// guard (`vike_hub_protocol::test_support::wire_text`) names the payload's text by.
fn tagged<S: Serializer, T: Serialize + ?Sized>(
    s: S,
    index: u8,
    variant: &'static str,
    payload: &T,
) -> Result<S::Ok, S::Error> {
    struct Payload<'a, T: ?Sized>(&'static str, &'a T);
    impl<T: Serialize + ?Sized> Serialize for Payload<'_, T> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_newtype_struct(self.0, self.1)
        }
    }
    let mut map = s.serialize_map(Some(1))?;
    map.serialize_entry(&index, &Payload(variant, payload))?;
    map.end()
}

/// A value the pipe writes in a form of its own (the module doc), through [`Coded`] or [`coded`].
pub(super) trait PipeForm {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error>;
}

/// `T` written in its [`PipeForm`]: a payload or a field of a form written by hand.
pub(super) struct Coded<'a, T: ?Sized>(pub(super) &'a T);

impl<T: PipeForm + ?Sized> Serialize for Coded<'_, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.write(s)
    }
}

/// A derived struct's field in its [`PipeForm`] (`#[serde(serialize_with = "codes::coded")]`).
pub(super) fn coded<T: PipeForm, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
    value.write(s)
}

impl<T: PipeForm> PipeForm for Option<T> {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Some(value) => s.serialize_some(&Coded(value)),
            None => s.serialize_none(),
        }
    }
}

impl<T: PipeForm> PipeForm for Vec<T> {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter().map(Coded))
    }
}

/// A payload that crosses as a NAMED island (`vike_hub_protocol::child_pipe::named`): its type leaves a field out
/// before its last one.
pub(super) struct Island<'a, T>(pub(super) &'a T);

impl<T: Serialize> Serialize for Island<'_, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        vike_hub_protocol::child_pipe::named::serialize(self.0, s)
    }
}

impl Serialize for ToChild {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            ToChild::Open(open) => tagged(s, 0, "ToChild::Open", open),
            ToChild::Event(event) => tagged(s, 1, "ToChild::Event", event),
        }
    }
}

impl Serialize for Hook {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Hook::Start => s.serialize_u8(0),
            Hook::Stop => s.serialize_u8(1),
            Hook::Bar(bar) => tagged(s, 2, "Hook::Bar", bar),
            Hook::TickQuote(quote) => tagged(s, 3, "Hook::TickQuote", &Coded(quote)),
            Hook::TickTrade(trade) => tagged(s, 4, "Hook::TickTrade", &Coded(trade)),
            Hook::OrderBook(book) => tagged(s, 5, "Hook::OrderBook", &**book),
            Hook::Fill(fill) => tagged(s, 6, "Hook::Fill", &Coded(fill)),
            Hook::FeedStatus(feed) => tagged(s, 7, "Hook::FeedStatus", &(*feed as u8)),
            Hook::TradingStatus(status) => tagged(s, 8, "Hook::TradingStatus", status),
            Hook::Mark(mark) => tagged(s, 9, "Hook::Mark", &Coded(mark)),
            Hook::ReferenceQuote { venue, quote } => {
                tagged(s, 10, "Hook::ReferenceQuote", &(venue.code(), Coded(quote)))
            }
            Hook::Flow(flow) => tagged(s, 11, "Hook::Flow", flow),
            Hook::OrderEvent(event) => tagged(s, 12, "Hook::OrderEvent", &Coded(event)),
            Hook::ParamsUpdated(params) => tagged(s, 13, "Hook::ParamsUpdated", &Island(params)),
            Hook::LoadState(state) => tagged(s, 14, "Hook::LoadState", state),
            Hook::BarStep(step) => tagged(s, 15, "Hook::BarStep", step),
            Hook::OrderResized { order, asked, sent } => {
                tagged(s, 16, "Hook::OrderResized", &(order, asked, sent))
            }
            Hook::BarWarm(bar) => tagged(s, 17, "Hook::BarWarm", bar),
        }
    }
}

impl Serialize for FromChild {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            FromChild::Opened(opened) => tagged(s, 0, "FromChild::Opened", opened),
            FromChild::Refused { reason, id } => tagged(s, 1, "FromChild::Refused", &(reason, id)),
            FromChild::Reply { sequence, calls } => {
                tagged(s, 2, "FromChild::Reply", &(sequence, calls))
            }
            FromChild::State { state, params } => {
                tagged(s, 3, "FromChild::State", &(state, Island(params)))
            }
        }
    }
}

impl Serialize for BrokerCall {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            BrokerCall::Place { id, symbol, label, side, qty, order, reduce_only } => tagged(
                s,
                0,
                "BrokerCall::Place",
                &(id, symbol, label, side, qty, Coded(order), reduce_only),
            ),
            BrokerCall::PlaceGroup { first, symbol, legs } => {
                let legs: Vec<(&String, Coded<'_, OrderListLeg>)> =
                    legs.iter().map(|(label, leg)| (label, Coded(leg))).collect();
                tagged(s, 1, "BrokerCall::PlaceGroup", &(first, symbol, legs))
            }
            BrokerCall::Modify { order, new_qty, new_price, new_trigger } => {
                tagged(s, 2, "BrokerCall::Modify", &(order, new_qty, new_price, new_trigger))
            }
            BrokerCall::Cancel { order } => tagged(s, 3, "BrokerCall::Cancel", &(order,)),
            BrokerCall::Deny { id, symbol, label, qty, error } => {
                tagged(s, 4, "BrokerCall::Deny", &(id, symbol, label, qty, Bare(error)))
            }
            BrokerCall::PublishForecast { symbol, forecast } => {
                tagged(s, 5, "BrokerCall::PublishForecast", &(symbol, forecast))
            }
            BrokerCall::Rebalance { id, label, legs, options } => {
                tagged(s, 6, "BrokerCall::Rebalance", &(id, label, legs, options))
            }
            BrokerCall::PlaceOnTerms {
                id,
                symbol,
                label,
                side,
                qty,
                order,
                reduce_only,
                terms,
            } => {
                let fields =
                    (id, symbol, label, side, qty, Coded(order), reduce_only, Coded(terms));
                tagged(s, 7, "BrokerCall::PlaceOnTerms", &fields)
            }
        }
    }
}

/// An order's terms by position, its time in force by index as a leg's ([`OrderListLeg`]'s form); read back by
/// [`read_terms`].
impl PipeForm for OrderTerms {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let OrderTerms { time_in_force, gtd_expiry, release } = self;
        (*time_in_force as u8, gtd_expiry, release).serialize(s)
    }
}

/// [`BrokerCall::PlaceOnTerms`]'s terms.
pub(super) fn read_terms<'de, D: Deserializer<'de>>(d: D) -> Result<OrderTerms, D::Error> {
    let (time_in_force, gtd_expiry, release) =
        <(TimeInForce, Option<i64>, Option<i64>)>::deserialize(d)?;
    Ok(OrderTerms { time_in_force, gtd_expiry, release })
}

/// A quote without its symbol, its LAST field: the derive reads it back empty.
impl PipeForm for TickQuote {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let TickQuote { timestamp, local_timestamp, bid, ask, bid_size, ask_size, symbol } = self;
        debug_assert!(symbol.is_empty(), "a quote's symbol crosses as its index");
        (timestamp, local_timestamp, bid, ask, bid_size, ask_size).serialize(s)
    }
}

/// A trade without its symbol, its LAST field: the derive reads it back empty.
impl PipeForm for TickTrade {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let TickTrade { timestamp, local_timestamp, price, size, is_buyer_maker, symbol } = self;
        debug_assert!(symbol.is_empty(), "a trade's symbol crosses as its index");
        (timestamp, local_timestamp, price, size, is_buyer_maker).serialize(s)
    }
}

/// A mark without its symbol, read back by [`read_mark`].
impl PipeForm for TickMark {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let TickMark { symbol, price, timestamp } = self;
        debug_assert!(symbol.is_empty(), "a mark's symbol crosses as its index");
        (price, timestamp).serialize(s)
    }
}

/// [`Hook::Mark`]'s mark, its symbol empty.
pub(super) fn read_mark<'de, D: Deserializer<'de>>(d: D) -> Result<TickMark, D::Error> {
    let (price, timestamp) = <(f64, i64)>::deserialize(d)?;
    Ok(TickMark { symbol: Symbol::default(), price, timestamp })
}

/// A fill without its symbol and with its mode's index, read back by [`read_fill`].
impl PipeForm for Fill {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Fill {
            side,
            size,
            price,
            commission,
            timestamp,
            is_maker,
            symbol,
            mode,
            order_strategy_id,
            rebalance_strategy_id,
        } = self;
        debug_assert!(symbol.is_empty(), "a fill's symbol crosses as its index");
        let mode = *mode as u8;
        (
            side,
            size,
            price,
            commission,
            timestamp,
            is_maker,
            mode,
            order_strategy_id,
            rebalance_strategy_id,
        )
            .serialize(s)
    }
}

/// The fields of a [`Fill`] as the pipe carries them, in order.
type FillParts =
    (i32, f64, f64, f64, i64, bool, FillMode, Option<OrderStrategyId>, Option<OrderStrategyId>);

/// [`Hook::Fill`]'s fill, its symbol empty.
pub(super) fn read_fill<'de, D: Deserializer<'de>>(d: D) -> Result<Fill, D::Error> {
    let (
        side,
        size,
        price,
        commission,
        timestamp,
        is_maker,
        mode,
        order_strategy_id,
        rebalance_strategy_id,
    ) = FillParts::deserialize(d)?;
    let symbol = Symbol::default();
    Ok(Fill {
        side,
        size,
        price,
        commission,
        timestamp,
        is_maker,
        symbol,
        mode,
        order_strategy_id,
        rebalance_strategy_id,
    })
}

/// An order event's kind by index, a cause by its code ([`CancelCause::code`]) and a denial by its id's place
/// ([`RefusalOrderDenialId::ALL`]), read back by [`read_order_event`].
impl PipeForm for OrderEvent {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (self.order_strategy_id, self.rebalance_strategy_id, Coded(&self.kind)).serialize(s)
    }
}

impl PipeForm for OrderEventKind {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            OrderEventKind::Accepted => s.serialize_u8(0),
            OrderEventKind::Rejected { error, cause } => tagged(
                s,
                1,
                "OrderEventKind::Rejected",
                &(Bare(&error.written()), cause.map(|cause| cause as u8)),
            ),
            OrderEventKind::Denied { error, denial } => tagged(
                s,
                2,
                "OrderEventKind::Denied",
                &(Bare(&error.written()), denial_code(*denial)),
            ),
            OrderEventKind::Canceled { cause, error } => tagged(
                s,
                3,
                "OrderEventKind::Canceled",
                &(cause.code(), error.map(NestedError::written).as_ref().map(Bare)),
            ),
            OrderEventKind::Expired => s.serialize_u8(4),
            OrderEventKind::Filled => s.serialize_u8(5),
            OrderEventKind::ModifyDenied { error, denial } => tagged(
                s,
                6,
                "OrderEventKind::ModifyDenied",
                &(Bare(&error.written()), denial_code(*denial)),
            ),
            OrderEventKind::ModifyRejected { error } => {
                tagged(s, 7, "OrderEventKind::ModifyRejected", &Bare(&error.written()))
            }
        }
    }
}

/// A denial's code: its id's place in [`RefusalOrderDenialId::ALL`].
fn denial_code(denial: RefusalOrderDenial) -> u8 {
    let id = denial.id();
    let place = RefusalOrderDenialId::ALL.iter().position(|known| *known == id);
    // every id is in `ALL` (its defining form), and there are under 256
    place.and_then(|place| u8::try_from(place).ok()).unwrap_or(u8::MAX)
}

/// [`OrderEventKind`] as [`PipeForm`] writes it: the derive reads it by index, the cause and the denial as codes.
#[derive(Deserialize)]
enum KindParts {
    Accepted,
    Rejected(#[serde(with = "vike_errors::code_serde::nested")] NestedError, Option<RejectCause>),
    Denied(#[serde(with = "vike_errors::code_serde::nested")] NestedError, u8),
    Canceled(u8, #[serde(with = "vike_errors::code_serde::nested::option")] Option<NestedError>),
    Expired,
    Filled,
    ModifyDenied(#[serde(with = "vike_errors::code_serde::nested")] NestedError, u8),
    ModifyRejected(#[serde(with = "vike_errors::code_serde::nested")] NestedError),
}

/// [`Hook::OrderEvent`]'s event.
pub(super) fn read_order_event<'de, D: Deserializer<'de>>(d: D) -> Result<OrderEvent, D::Error> {
    let (order_strategy_id, rebalance_strategy_id, kind) =
        <(Option<OrderStrategyId>, Option<OrderStrategyId>, KindParts)>::deserialize(d)?;
    let denial = |code: u8| {
        RefusalOrderDenialId::ALL
            .get(usize::from(code))
            .map(|id| RefusalOrderDenial::of_id(*id))
            .ok_or_else(|| {
                de::Error::invalid_value(
                    de::Unexpected::Unsigned(code.into()),
                    &"an order denial code this build holds",
                )
            })
    };
    let kind = match kind {
        KindParts::Accepted => OrderEventKind::Accepted,
        KindParts::Rejected(error, cause) => OrderEventKind::Rejected { error, cause },
        KindParts::Denied(error, code) => OrderEventKind::Denied { error, denial: denial(code)? },
        KindParts::Canceled(code, error) => {
            OrderEventKind::Canceled { cause: CancelCause::of_code(code.into()), error }
        }
        KindParts::Expired => OrderEventKind::Expired,
        KindParts::Filled => OrderEventKind::Filled,
        KindParts::ModifyDenied(error, code) => {
            OrderEventKind::ModifyDenied { error, denial: denial(code)? }
        }
        KindParts::ModifyRejected(error) => OrderEventKind::ModifyRejected { error },
    };
    Ok(OrderEvent { order_strategy_id, rebalance_strategy_id, kind })
}

impl PipeForm for OrderPlacement {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match *self {
            OrderPlacement::Market => s.serialize_u8(0),
            OrderPlacement::Limit { price } => tagged(s, 1, "OrderPlacement::Limit", &(price,)),
            OrderPlacement::Stop { trigger } => tagged(s, 2, "OrderPlacement::Stop", &(trigger,)),
            OrderPlacement::StopLimit { trigger, limit } => {
                tagged(s, 3, "OrderPlacement::StopLimit", &(trigger, limit))
            }
            OrderPlacement::TakeProfit { trigger, limit } => {
                tagged(s, 4, "OrderPlacement::TakeProfit", &(trigger, limit))
            }
            OrderPlacement::Trailing { trail, activation } => {
                tagged(s, 5, "OrderPlacement::Trailing", &(trail, activation))
            }
            OrderPlacement::Pegged { peg } => {
                tagged(s, 6, "OrderPlacement::Pegged", &((peg.anchor as u8, peg.offset),))
            }
            OrderPlacement::Iceberg { price, display } => {
                tagged(s, 7, "OrderPlacement::Iceberg", &(price, display))
            }
        }
    }
}

/// A group's leg by position, every field written, its time in force and contingency by index, its order type by its
/// place in [`OrderType::KNOWN`] or, for a venue's word the type keeps verbatim ([`OrderType::Unrecognized`]), that
/// word. Read back by [`read_legs`]: the type's derive reads no index (its untagged variant).
impl PipeForm for OrderListLeg {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let OrderListLeg {
            side,
            qty,
            order_type,
            price,
            trigger_price,
            trail,
            reduce_only,
            time_in_force,
            parent,
            contingency,
            linked,
            order_client_id,
        } = self;
        let order_type = match order_type {
            OrderType::Unrecognized(word) => TypeParts::Word(word.clone()),
            known => {
                let place = OrderType::KNOWN.iter().position(|kind| kind == known);
                // every kind but `Unrecognized` is in `KNOWN` (its test), and there are under 256
                TypeParts::Known(
                    place.and_then(|place| u8::try_from(place).ok()).unwrap_or(u8::MAX),
                )
            }
        };
        let time_in_force = *time_in_force as u8;
        let contingency = contingency.map(|contingency| contingency as u8);
        let fields = (
            side,
            qty,
            order_type,
            price,
            trigger_price,
            trail,
            reduce_only,
            time_in_force,
            parent,
            contingency,
            linked,
            order_client_id,
        );
        s.serialize_newtype_struct("OrderListLeg", &fields)
    }
}

/// An [`OrderListLeg`]'s order type as [`PipeForm`] writes it.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum TypeParts {
    Known(u8),
    Word(String),
}

/// The fields of an [`OrderListLeg`] as the pipe carries them, in order.
type LegParts = (
    i32,
    f64,
    TypeParts,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    bool,
    TimeInForce,
    Option<usize>,
    Option<ContingencyType>,
    Vec<usize>,
    Option<OrderIdKey>,
);

/// [`BrokerCall::PlaceGroup`]'s legs.
pub(super) fn read_legs<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<(String, OrderListLeg)>, D::Error> {
    let legs = Vec::<(String, LegParts)>::deserialize(d)?;
    legs.into_iter()
        .map(|(label, parts)| {
            let (side, qty, order_type, price, trigger_price, trail, reduce_only) =
                (parts.0, parts.1, parts.2, parts.3, parts.4, parts.5, parts.6);
            let order_type = match order_type {
                TypeParts::Word(word) => OrderType::Unrecognized(word),
                TypeParts::Known(place) => {
                    OrderType::KNOWN.get(usize::from(place)).cloned().ok_or_else(|| {
                        de::Error::invalid_value(
                            de::Unexpected::Unsigned(place.into()),
                            &"an order type code this build holds",
                        )
                    })?
                }
            };
            let leg = OrderListLeg {
                side,
                qty,
                order_type,
                price,
                trigger_price,
                trail,
                reduce_only,
                time_in_force: parts.7,
                parent: parts.8,
                contingency: parts.9,
                linked: parts.10,
                order_client_id: parts.11,
            };
            Ok((label, leg))
        })
        .collect()
}

/// A view row's delay by index; the derive reads it.
impl PipeForm for StreamDelay {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            StreamDelay::RealTime => s.serialize_u8(0),
            StreamDelay::Delayed { lag_ms } => tagged(s, 1, "StreamDelay::Delayed", &(lag_ms,)),
            StreamDelay::Frozen => s.serialize_u8(2),
        }
    }
}

/// A view row's contract value, its kind by index; the derive reads it.
impl PipeForm for ContractValue {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (self.kind as u8, self.per_unit).serialize(s)
    }
}

/// [`super::PipeStatus::status`] as numbers: its state's index, its cause in [`TradingStatusCause`]'s form (`None` on
/// every `Active` status, so almost always absent) and its time; never the route, always `None` here
/// ([`super::SentNames::status`] carries it beside, as two numbers). Read back by [`read_status`].
impl PipeForm for TradingStatus {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        debug_assert!(self.route().is_none(), "a status's route crosses as its two numbers");
        (self.state() as u8, Coded(&self.cause()), self.since_ms()).serialize(s)
    }
}

/// [`super::PipeStatus::status`]: a cause off its state's step, or a state other than `Active` with none, is refused,
/// which one build's two ends never send.
pub(super) fn read_status<'de, D: Deserializer<'de>>(d: D) -> Result<TradingStatus, D::Error> {
    let (state, cause, since_ms) =
        <(TradingState, Option<TradingStatusCause>, i64)>::deserialize(d)?;
    match cause {
        None if state == TradingState::Active => Ok(TradingStatus::active(None, since_ms)),
        // not-a-refusal: one build's supervisor writes only a status it holds; another is a pipe bug for the log
        None => Err(de::Error::custom("a trading status that is not Active names no cause")),
        Some(cause) => TradingStatus::new(None, state, cause, since_ms)
            // not-a-refusal: as above, a cause off its step is a pipe bug, never a person's input
            .ok_or_else(|| de::Error::custom("a trading status's cause off its step")),
    }
}

/// A cause by index. ⚠ EXHAUSTIVE, no `_` arm: a new cause does not compile until it is listed, at its place.
impl PipeForm for TradingStatusCause {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use TradingStatusCause as C;
        let index = match self {
            C::Operator => 0,
            C::OperatorAccount => 1,
            C::AccountHold => 2,
            C::Restored => 3,
            C::SilenceDeadman => 4,
            C::LinkDeadman => 5,
            C::Fault => 6,
            C::JournalFence => 7,
            C::DrawdownLatch => 8,
            C::HaltFile => 9,
            C::GatewayLinkDown => 10,
            C::VenueLinkDown => 11,
            C::AccountNotRunning(reason) => {
                return tagged(s, 12, "TradingStatusCause::AccountNotRunning", &Coded(reason));
            }
            C::OrdersHeld => 13,
            C::AccountStopped => 14,
            C::MountBudgetLatch => 15,
            C::AwaitingFirstBalance => 16,
            C::AwaitingReconcile => 17,
            C::Unknown => 18,
        };
        s.serialize_u8(index)
    }
}

/// A reason by index. Its arming block stays the block's WORD: its serde reads only that, the strategy ABI carries
/// it as that word too, and only a not-running account's status names one. ⚠ EXHAUSTIVE, as the cause's.
impl PipeForm for NotRunningReason {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use NotRunningReason as R;
        let index = match self {
            R::Arming(block) => return tagged(s, 0, "NotRunningReason::Arming", block),
            R::RestartRequired => 1,
            R::Restarting => 2,
            R::LaneTwinGone => 3,
            R::RestoredWithoutAccount => 4,
            R::Unknown => 5,
        };
        s.serialize_u8(index)
    }
}

/// A closed trade without its symbol (its index rides [`super::View::closed_symbols`]), every other field by
/// position, read back by [`read_closed`]. Its tag is the strategy's own words.
impl PipeForm for TradeClosedRow {
    fn write<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let TradeClosedRow {
            symbol,
            tag,
            side,
            entry_timestamp,
            entry_bar,
            entry_price,
            exit_timestamp,
            exit_bar,
            exit_price,
            qty,
            pnl,
            commission,
            net,
        } = self;
        debug_assert!(symbol.is_empty(), "a closed trade's symbol crosses as its index");
        let entry = (entry_timestamp, entry_bar, entry_price);
        let exit = (exit_timestamp, exit_bar, exit_price);
        let fields = (tag.as_str(), side, entry, exit, qty, pnl, commission, net);
        s.serialize_newtype_struct("TradeClosedRow", &fields)
    }
}

/// The fields of a [`TradeClosedRow`] as the pipe carries them, in order.
type ClosedParts = (String, i32, (i64, usize, f64), (i64, usize, f64), f64, f64, f64, f64);

/// [`super::View::closed`], each row's symbol empty.
pub(super) fn read_closed<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<TradeClosedRow>, D::Error> {
    let rows = Vec::<ClosedParts>::deserialize(d)?;
    Ok(rows
        .into_iter()
        .map(|(tag, side, entry, exit, qty, pnl, commission, net)| TradeClosedRow {
            symbol: Symbol::default(),
            tag: tag.into(),
            side,
            entry_timestamp: entry.0,
            entry_bar: entry.1,
            entry_price: entry.2,
            exit_timestamp: exit.0,
            exit_bar: exit.1,
            exit_price: exit.2,
            qty,
            pnl,
            commission,
            net,
        })
        .collect())
}
