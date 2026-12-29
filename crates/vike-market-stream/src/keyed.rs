//! **A frame's names under its key** (decision 0167's amendment of 2026-12-16): a key `k` binds its symbol ONCE (the
//! key's `StreamDown::SubscribeOk` or `StreamDown::Key`), so a frame of the key does not repeat the name as text. A
//! tick, a bar and a funding row whose `symbol` is the key's own name cross with the field left out; a name that is
//! NOT the key's (a feed that spelled another symbol under the key, a bar stamped with its qualified name, an empty
//! single-symbol name) crosses as the text it is. Nothing is ever substituted.
//!
//! In memory the left-out name is [`key_name`]: the writer turns the key's own name into it just before a frame is
//! serialized ([`mark`]: `crate::writer`), the serde forms here leave it out and read an absent field back as it, and
//! the receiver's decode turns it back into the name the key bound ([`resolve`]:
//! `crate::binary_ticks::decode_stream_down_bound`), so the receiver's sink is handed the tick it was sent. The binary
//! tick body says the same with its name flag (`crate::binary_ticks`' "Version 2").
//!
//! ⚠ **[`key_name`] is a text no frame can carry**: longer than [`Symbol::MAX_READ_LEN`], which a serde read of a
//! symbol and the binary tick body both refuse before interning, so a name a peer sent is never mistaken for it. A
//! sender's row that is ALREADY named it (a feed's own spelling, however unlikely) cannot be told from the key's, so
//! [`mark`] refuses the frame (the writer discloses it as a hole) rather than send it as the key's: nothing is ever
//! substituted. (A one-character marker, a NUL, was a feed's own spelling to the tube's round-trip property, and a
//! book delta named it came back named after its key.)
//!
//! The serde forms are remote twins of the shared types (`vike_marketdata`'s rows are SDK boundary and cross other
//! wires as they are: their own serde is never touched), with the struct's own name for the wire-text probe and the
//! same field order as the type's own serde, so a frame that keeps its name is the bytes it always was.

use std::sync::LazyLock;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use vike_marketdata::{
    Bar, FundingRate, L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol, TickQuote, TickTrade,
};

use crate::wire::StreamDown;

/// Interned once: comparing a row's symbol with it is one pointer compare. Its text is one NUL past
/// [`Symbol::MAX_READ_LEN`], longer than any name a frame's read admits (the module doc's ⚠).
static KEY_NAME: LazyLock<Symbol> =
    LazyLock::new(|| Symbol::new(&"\u{0}".repeat(Symbol::MAX_READ_LEN + 1)));

/// The name a frame's row carries in memory when the field is left out on the wire: "the name the key bound".
#[must_use]
pub fn key_name() -> Symbol {
    *KEY_NAME
}

fn is_key_name(symbol: &Symbol) -> bool {
    *symbol == key_name()
}

fn some_key_name() -> Option<Symbol> {
    Some(key_name())
}

fn is_some_key_name(symbol: &Option<Symbol>) -> bool {
    *symbol == Some(key_name())
}

fn key_name_text() -> String {
    key_name().as_str().to_string()
}

fn is_key_name_text(symbol: &str) -> bool {
    symbol == key_name().as_str()
}

/// The sender's half: every name in `frame` that is exactly `name` (the name its key bound) becomes [`key_name`], so
/// it is left out of the frame. Called by the writer on a frame it serializes; a frame of any other kind is unchanged.
/// `false`, the frame untouched, when a row of it is already named [`key_name`] (and the key bound another name): it
/// cannot cross as itself, and the writer refuses it (the module doc's ⚠).
#[must_use]
pub fn mark(frame: &mut StreamDown, name: Symbol) -> bool {
    if name != key_name() && holds(frame, key_name()) {
        return false;
    }
    swap(frame, name, key_name());
    true
}

/// The receiver's half: every [`key_name`] in `frame` becomes `name`, the name its key bound. Called by the decode
/// of a frame whose key is bound; any other name stays the frame's own.
pub fn resolve(frame: &mut StreamDown, name: Symbol) {
    swap(frame, key_name(), name);
}

/// [`mark`] for a seed's or a fill's bars the writer frames itself (`crate::writer`), refused as [`mark`] refuses.
#[must_use]
pub(crate) fn mark_bars(bars: &mut [Bar], name: Symbol) -> bool {
    let key = key_name();
    if name != key && bars.iter().any(|bar| bar.symbol == Some(key)) {
        return false;
    }
    for bar in bars {
        swap_bar(bar, name, key);
    }
    true
}

/// Whether a row of `frame` is named `name` (the rows [`swap`] walks).
fn holds(frame: &StreamDown, name: Symbol) -> bool {
    match frame {
        StreamDown::Quote { quote, .. } => quote.symbol == name,
        StreamDown::Trade { trade, .. } => trade.symbol == name,
        StreamDown::BookDelta { update, .. } => update.symbol == name,
        StreamDown::Seed { bars, .. } | StreamDown::BarFill { bars, .. } => {
            bars.iter().any(|bar| bar.symbol == Some(name))
        }
        StreamDown::BarClose { bar, .. } | StreamDown::Forming { bar, .. } => {
            bar.symbol == Some(name)
        }
        StreamDown::Funding { funding, .. } => funding.symbol == name.as_str(),
        StreamDown::SubscribeOk { .. }
        | StreamDown::SubscribeError { .. }
        | StreamDown::Key { .. }
        | StreamDown::Mark { .. }
        | StreamDown::BarCloseTick { .. }
        | StreamDown::Depth { .. }
        | StreamDown::Book { .. }
        | StreamDown::Status { .. }
        | StreamDown::Delay { .. }
        | StreamDown::Gap { .. }
        | StreamDown::Delivery { .. }
        | StreamDown::Heartbeat
        | StreamDown::Bye(_)
        | StreamDown::GridMoved { .. } => false,
    }
}

fn swap_bar(bar: &mut Bar, from: Symbol, to: Symbol) {
    if bar.symbol == Some(from) {
        bar.symbol = Some(to);
    }
}

/// Every name in `frame` that is `from` becomes `to`.
fn swap(frame: &mut StreamDown, from: Symbol, to: Symbol) {
    let one = |symbol: &mut Symbol| {
        if *symbol == from {
            *symbol = to;
        }
    };
    match frame {
        StreamDown::Quote { quote, .. } => one(&mut quote.symbol),
        StreamDown::Trade { trade, .. } => one(&mut trade.symbol),
        StreamDown::BookDelta { update, .. } => one(&mut update.symbol),
        StreamDown::Seed { bars, .. } | StreamDown::BarFill { bars, .. } => {
            for bar in bars {
                swap_bar(bar, from, to);
            }
        }
        StreamDown::BarClose { bar, .. } | StreamDown::Forming { bar, .. } => {
            swap_bar(bar, from, to);
        }
        StreamDown::Funding { funding, .. } => {
            if funding.symbol == from.as_str() {
                funding.symbol = to.as_str().to_string();
            }
        }
        StreamDown::SubscribeOk { .. }
        | StreamDown::SubscribeError { .. }
        | StreamDown::Key { .. }
        | StreamDown::Mark { .. }
        | StreamDown::BarCloseTick { .. }
        | StreamDown::Depth { .. }
        | StreamDown::Book { .. }
        | StreamDown::Status { .. }
        | StreamDown::Delay { .. }
        | StreamDown::Gap { .. }
        | StreamDown::Delivery { .. }
        | StreamDown::Heartbeat
        | StreamDown::Bye(_)
        | StreamDown::GridMoved { .. } => {}
    }
}

/// [`TickQuote`] in a frame: its own serde, the symbol left out where it is [`key_name`].
#[derive(Serialize, Deserialize)]
#[serde(remote = "TickQuote", rename = "TickQuote")]
pub(crate) struct QuoteKeyed {
    timestamp: i64,
    #[serde(default)]
    local_timestamp: i64,
    bid: f64,
    ask: f64,
    #[serde(default)]
    bid_size: f64,
    #[serde(default)]
    ask_size: f64,
    #[serde(default = "key_name", skip_serializing_if = "is_key_name")]
    symbol: Symbol,
}

/// [`TickTrade`] in a frame, as [`QuoteKeyed`] is a quote.
#[derive(Serialize, Deserialize)]
#[serde(remote = "TickTrade", rename = "TickTrade")]
pub(crate) struct TradeKeyed {
    timestamp: i64,
    #[serde(default)]
    local_timestamp: i64,
    price: f64,
    size: f64,
    #[serde(default)]
    is_buyer_maker: bool,
    #[serde(default = "key_name", skip_serializing_if = "is_key_name")]
    symbol: Symbol,
}

/// [`Bar`] in a frame: a bare bar's `None` is still `null`, the key's own name is left out, any other name is text.
#[derive(Serialize, Deserialize)]
#[serde(remote = "Bar", rename = "Bar")]
pub(crate) struct BarKeyed {
    timestamp: i64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    #[serde(default)]
    volume: f64,
    #[serde(default = "some_key_name", skip_serializing_if = "is_some_key_name")]
    symbol: Option<Symbol>,
}

/// [`FundingRate`] in a frame: the symbol left out where it is the key's own name.
#[derive(Serialize, Deserialize)]
#[serde(remote = "FundingRate", rename = "FundingRate")]
pub(crate) struct FundingKeyed {
    timestamp: i64,
    #[serde(default = "key_name_text", skip_serializing_if = "is_key_name_text")]
    symbol: String,
    rate: f64,
    #[serde(default)]
    interval_ms: Option<u64>,
    #[serde(default)]
    next_timestamp: Option<i64>,
    #[serde(default)]
    predicted: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    price: Option<f64>,
}

/// [`L2BookUpdate`] in a frame: its kind as its code on a binary body, its symbol left out where it is the key's.
#[derive(Serialize, Deserialize)]
#[serde(remote = "L2BookUpdate", rename = "L2BookUpdate")]
pub(crate) struct BookUpdateKeyed {
    timestamp: i64,
    #[serde(default)]
    local_timestamp: i64,
    sequence: u64,
    #[serde(with = "crate::wire::book_kind")]
    kind: L2BookUpdateKind,
    tick_size: f64,
    bids: Vec<L2BookLevel>,
    asks: Vec<L2BookLevel>,
    #[serde(default = "key_name", skip_serializing_if = "is_key_name")]
    symbol: Symbol,
}

/// A boxed [`L2BookUpdate`] field (`StreamDown::BookDelta`) through [`BookUpdateKeyed`].
pub(crate) mod book_update {
    use super::*;

    pub fn serialize<S: Serializer>(update: &L2BookUpdate, s: S) -> Result<S::Ok, S::Error> {
        BookUpdateKeyed::serialize(update, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Box<L2BookUpdate>, D::Error> {
        BookUpdateKeyed::deserialize(d).map(Box::new)
    }
}

/// One bar through [`BarKeyed`]: an element of [`bars`], and what the writer's seed cut measures a bar by.
pub(crate) struct BarOut<'a>(pub(crate) &'a Bar);

impl Serialize for BarOut<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        BarKeyed::serialize(self.0, s)
    }
}

/// One bar read through [`BarKeyed`].
struct BarIn(Bar);

impl<'de> Deserialize<'de> for BarIn {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        BarKeyed::deserialize(d).map(BarIn)
    }
}

/// A seed's or a fill's bars (`StreamDown::Seed`, `StreamDown::BarFill`, and the writer's borrowed seed) through
/// [`BarKeyed`].
pub(crate) mod bars {
    use super::*;

    pub fn serialize<S: Serializer>(bars: &[Bar], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(bars.iter().map(BarOut))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Bar>, D::Error> {
        Ok(Vec::<BarIn>::deserialize(d)?.into_iter().map(|bar| bar.0).collect())
    }
}

#[cfg(test)]
#[path = "keyed_tests.rs"]
mod keyed_tests;
