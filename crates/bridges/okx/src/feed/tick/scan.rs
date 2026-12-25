//! The typed fast path in front of [`super::route_frame`]: reads an OKX `bbo-tbt` or `trades` push straight into the
//! quote or the prints, WITHOUT the `serde_json::Value` tree the old decode built for every frame (about 20 heap
//! objects to read the four numbers of a `bbo-tbt` tick, the most frequent frame of this lane).
//!
//! # It only ever answers a frame it fully understood
//!
//! [`scan_frame`] returns `Err` ("decline") for anything but the shape the venue sends, and the caller then runs the
//! `Value` decoder on the same text. Accepted: an object whose FIRST key is `arg`, an object whose `channel` is the
//! unescaped string `bbo-tbt` or `trades` (any other channel declines, `books5` included: the `Value` decoder folds
//! it); then keys in any order, neither `arg` nor `data` repeated, and `data` an array.
//!
//! - On `bbo-tbt` the FIRST row is an object with `bids` and `asks`, each an array whose first level starts with two
//!   decimal strings (`[price, size, …]`), and an optional unescaped string `ts`. Every other level and row, and a
//!   row's other fields, are only validated, as the `Value` decoder reads none of them.
//! - On `trades` EVERY row is an object with decimal strings `px` and `sz` and optional unescaped strings `side` and
//!   `ts`, and every row becomes a print, in frame order (an empty array is a frame of none). The trade guard is the
//!   caller's, as on the `Value` path.
//!
//! A wrong type, an escape, a missing field, a repeated key, trailing text, invalid JSON anywhere or ONE off-shape
//! row declines the WHOLE frame, so on those inputs the answer is the old decoder's by construction. Equality with
//! the old decoder on the frames this accepts is the proptest in `crates/bridges/okx/tests/typed_frame_property_tests.rs`,
//! which keeps the old `route_frame` verbatim as the oracle. The scanning blocks, and why they are not
//! `#[derive(Deserialize)]`: `crates/vike-bridge-core/src/frame_scan.rs`.

use std::fmt;

use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use vike_bridge_core::frame_scan::{
    DecimalStr, Fields, Key, Object, Skip, StrRef, missing, set, skip,
};
use vike_marketdata::{TickQuote, TickTrade};

/// What a fully-read frame is.
#[derive(Debug)]
pub(super) enum TickScan {
    /// A `bbo-tbt` frame's top of book.
    Quote(TickQuote),
    /// EVERY row of a `trades` frame, in frame order, before the trade guard; empty for `"data":[]`.
    Trades(Vec<TickTrade>),
}

/// Read `text` as one OKX `bbo-tbt` or `trades` push, or decline (`Err`).
pub(super) fn scan_frame(text: &str, symbol: &str) -> Result<TickScan, serde_json::Error> {
    let mut de = serde_json::Deserializer::from_str(text);
    let scanned = Envelope { symbol }.deserialize(&mut de)?;
    de.end()?;
    Ok(scanned)
}

fn decline<E: de::Error>(why: &'static str) -> E {
    E::custom(why)
}

/// The venue's `ts`, epoch-ms as a decimal string; absent or unparsable is 0, as on the `Value` path.
fn timestamp(ts: Option<StrRef<'_>>) -> i64 {
    ts.and_then(|t| t.0.parse().ok()).unwrap_or(0)
}

struct Envelope<'s> {
    symbol: &'s str,
}

impl<'de> DeserializeSeed<'de> for Envelope<'_> {
    type Value = TickScan;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<TickScan, D::Error> {
        d.deserialize_map(self)
    }
}

#[derive(Clone, Copy)]
enum Channel {
    Bbo,
    Trades,
}

#[derive(Default)]
struct ArgFields<'de> {
    channel: Option<StrRef<'de>>,
}

impl<'de> Fields<'de> for ArgFields<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<(), A::Error> {
        match key {
            "channel" => set(&mut self.channel, map.next_value()?),
            _ => skip(map),
        }
    }
}

impl<'de> Visitor<'de> for Envelope<'_> {
    type Value = TickScan;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an OKX public push")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<TickScan, A::Error> {
        // `arg` first is how the venue sends a push, and it is what lets `data` be read once, straight into its shape.
        match map.next_key::<Key<'de>>()? {
            Some(Key(k)) if k == "arg" => {}
            _ => return Err(decline("arg is not the first key")),
        }
        let mut arg = ArgFields::default();
        map.next_value_seed(Object(&mut arg))?;
        let channel = match arg.channel.map(|c| c.0) {
            Some("bbo-tbt") => Channel::Bbo,
            Some("trades") => Channel::Trades,
            _ => return Err(decline("a channel the scan does not read")),
        };
        let mut scanned = None;
        while let Some(Key(k)) = map.next_key::<Key<'de>>()? {
            match &*k {
                "data" => {
                    let symbol = self.symbol;
                    let data = match channel {
                        Channel::Bbo => TickScan::Quote(map.next_value_seed(FirstBbo { symbol })?),
                        Channel::Trades => {
                            TickScan::Trades(map.next_value_seed(AllTrades { symbol })?)
                        }
                    };
                    set::<_, A::Error>(&mut scanned, data)?;
                }
                "arg" => return Err(decline("arg twice")),
                _ => skip(&mut map)?,
            }
        }
        missing(scanned, "data")
    }
}

// ---------------------------------------------------------------------------------------------
// `bbo-tbt` data
// ---------------------------------------------------------------------------------------------

/// The `data` array of a `bbo-tbt` push: its FIRST row is the quote; the rows after it are only validated.
struct FirstBbo<'s> {
    symbol: &'s str,
}

impl<'de> DeserializeSeed<'de> for FirstBbo<'_> {
    type Value = TickQuote;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<TickQuote, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for FirstBbo<'_> {
    type Value = TickQuote;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an array of bbo-tbt rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<TickQuote, A::Error> {
        let mut row = BboFields::default();
        if seq.next_element_seed(Object(&mut row))?.is_none() {
            return Err(decline("bbo-tbt without a row"));
        }
        while seq.next_element::<Skip>()?.is_some() {}
        let Level(bid, bid_size) = missing::<_, A::Error>(row.bids, "bids")?;
        let Level(ask, ask_size) = missing::<_, A::Error>(row.asks, "asks")?;
        Ok(TickQuote {
            timestamp: timestamp(row.ts),
            local_timestamp: 0,
            bid,
            ask,
            bid_size,
            ask_size,
            symbol: self.symbol.into(),
        })
    }
}

#[derive(Default)]
struct BboFields<'de> {
    bids: Option<Level>,
    asks: Option<Level>,
    ts: Option<StrRef<'de>>,
}

impl<'de> Fields<'de> for BboFields<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<(), A::Error> {
        match key {
            "bids" => set(&mut self.bids, map.next_value::<Top>()?.0),
            "asks" => set(&mut self.asks, map.next_value::<Top>()?.0),
            "ts" => set(&mut self.ts, map.next_value()?),
            _ => skip(map),
        }
    }
}

/// A book side read for its FIRST level only, as the `Value` decoder's `top` reads it; the levels after it are only
/// validated.
struct Top(Level);

impl<'de> Deserialize<'de> for Top {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Top, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Top;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a book side whose first level is [price, size, …]")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Top, A::Error> {
                let Some(first) = seq.next_element::<Level>()? else {
                    return Err(decline("a side without a level"));
                };
                while seq.next_element::<Skip>()?.is_some() {}
                Ok(Top(first))
            }
        }
        d.deserialize_seq(V)
    }
}

/// `[price, size, …]`: two decimal strings, then whatever the venue adds after them (a deprecated `"0"` and the order
/// count), only validated.
struct Level(f64, f64);

impl<'de> Deserialize<'de> for Level {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Level, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Level;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a [price, size, …] level")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Level, A::Error> {
                let Some(DecimalStr(price)) = seq.next_element()? else {
                    return Err(decline("a level without a price"));
                };
                let Some(DecimalStr(size)) = seq.next_element()? else {
                    return Err(decline("a level without a size"));
                };
                while seq.next_element::<Skip>()?.is_some() {}
                Ok(Level(price, size))
            }
        }
        d.deserialize_seq(V)
    }
}

// ---------------------------------------------------------------------------------------------
// `trades` data
// ---------------------------------------------------------------------------------------------

/// The `data` array of a `trades` push: EVERY row becomes a print, in frame order. A row that is not in the venue's
/// own shape fails the whole read (the caller then declines to the `Value` decoder).
struct AllTrades<'s> {
    symbol: &'s str,
}

impl<'de> DeserializeSeed<'de> for AllTrades<'_> {
    type Value = Vec<TickTrade>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Vec<TickTrade>, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for AllTrades<'_> {
    type Value = Vec<TickTrade>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an array of trades")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<TickTrade>, A::Error> {
        // A hostile length hint cannot reserve more than a frame could carry.
        let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(1024));
        while let Some(trade) = seq.next_element_seed(TradeSeed { symbol: self.symbol })? {
            out.push(trade);
        }
        Ok(out)
    }
}

struct TradeSeed<'s> {
    symbol: &'s str,
}

#[derive(Default)]
struct TradeFields<'de> {
    price: Option<DecimalStr>,
    size: Option<DecimalStr>,
    side: Option<StrRef<'de>>,
    ts: Option<StrRef<'de>>,
}

impl<'de> Fields<'de> for TradeFields<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<(), A::Error> {
        match key {
            "px" => set(&mut self.price, map.next_value()?),
            "sz" => set(&mut self.size, map.next_value()?),
            "side" => set(&mut self.side, map.next_value()?),
            "ts" => set(&mut self.ts, map.next_value()?),
            _ => skip(map),
        }
    }
}

impl<'de> DeserializeSeed<'de> for TradeSeed<'_> {
    type Value = TickTrade;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<TickTrade, D::Error> {
        let mut f = TradeFields::default();
        Object(&mut f).deserialize(d)?;
        Ok(TickTrade {
            timestamp: timestamp(f.ts),
            local_timestamp: 0,
            price: missing::<_, D::Error>(f.price, "px")?.0,
            size: missing::<_, D::Error>(f.size, "sz")?.0,
            // `side` is the taker side, so a taker "sell" means the buyer was the maker.
            is_buyer_maker: f.side.is_some_and(|s| s.0 == "sell"),
            symbol: self.symbol.into(),
        })
    }
}
