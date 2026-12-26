//! Hyperliquid market-data normalizers — one WS frame → `Bar` / quote / trade prints / L2 snapshot.
//! Pure, fixture-tested (NO socket); the decode half of [`crate::feed`], the HL twin of
//! bybit's/okx's `market_data` normalizers. Ports the wire shapes in
//! `docs/research/2026-07-16-hyperliquid-adapters/README.md` §7/§9.
//!
//! Each function takes the WHOLE decoded frame (`{"channel":<c>,"data":<d>}`) and self-checks the
//! `channel`, so a mis-routed frame yields `None`/empty rather than a wrong decode (same convention
//! as bybit's `parse_trades` / okx's `route_frame`). HL wire facts that shape these:
//! - **candle** (`channel:"candle"`, `data` is ONE object): `t`=open ms (a JSON NUMBER), `o/h/l/c/v`
//!   are decimal STRINGS. There is **no `confirm`/closed flag** — closed-vs-forming is decided by the
//!   feed via open-time rollover (see [`crate::feed`]), so this only produces the `Bar`.
//! - **bbo** (`channel:"bbo"`): `data.bbo` is `[bidLevel, askLevel]`, each `{px,sz,n}` or `null`; a
//!   one-sided top is NOT a quote (`None`).
//! - **trades** (`channel:"trades"`, `data` is an ARRAY): each `{coin,side,px,sz,time,…}`. `side` is
//!   the AGGRESSOR/taker side — **`"A"`=sell, `"B"`=buy** — mapped to `is_buyer_maker` the same way
//!   every other venue is (`"A"` ⇒ the taker SOLD ⇒ the buyer was the MAKER ⇒ `true`).
//! - **l2Book** (`channel:"l2Book"`): `data.levels` is `[bids, asks]` (`levels[0]`=bids,
//!   `levels[1]`=asks), each level `{px,sz,n}`. HL pushes a **FULL snapshot every frame — no deltas,
//!   no removals, no sequence** (§7, cross-validated 4×); `time` is the only ordering key. The feed
//!   REPLACES the book each frame, never merges.
//!
//! The depth lane reads an `l2Book` push off its TEXT ([`decode_l2book`]): [`scan_l2book`], a typed borrowed
//! scan, with [`l2book_to_snapshot`] as its fallback on every frame the scan declines.

use std::fmt;

use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use vike_bridge_core::frame_scan::{
    DecimalStr, Fields, I64, Object, Skip, StrRef, missing, set, skip,
};
// The non-finite/non-positive trade guard every venue shares: a downstream volume fold would spin
// on `+Inf` or corrupt on a zero/garbage size.
use vike_bridge_core::is_valid_trade;
use vike_marketdata::{Bar, L2BookLevel, TickQuote, TickTrade};

/// A decimal-string field → f64 (HL sends prices/sizes as strings so the JSON and the signed bytes
/// can never diverge — §3). `None` if absent or unparseable.
fn fstr(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_str).and_then(|s| s.parse::<f64>().ok())
}

/// The frame's `channel` string, if present.
fn channel(frame: &Value) -> Option<&str> {
    frame.get("channel").and_then(Value::as_str)
}

/// One `{px,sz,n}` order-book level → `(price, size)`. `None` for a `null` side or a level missing
/// `px`/`sz` (both are decimal strings on the wire).
fn level_px_sz(level: &Value) -> Option<L2BookLevel> {
    Some(L2BookLevel::new(fstr(level.get("px"))?, fstr(level.get("sz"))?))
}

/// One side of an l2Book (`[{px,sz,n},…]`) → `Vec<L2BookLevel>`, skipping any malformed level. An absent
/// / non-array side yields an empty vec.
fn side_levels(side: Option<&Value>) -> Vec<L2BookLevel> {
    side.and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(level_px_sz).collect())
        .unwrap_or_default()
}

/// One HL `candle` frame → a [`Bar`] (open-time `t` as `ts`). `None` unless it is a `candle`-channel
/// frame with a `data` object and all required price fields present. Volume defaults to `0.0` on a
/// parse miss; `funding`/`bid`/`ask`/`symbol` are `None`/empty (OHLCV bar, same as every venue).
/// Closed-vs-forming is NOT decided here (HL sends no confirm flag) — the feed does it via open-time
/// rollover.
pub fn candle_to_bar(frame: &Value) -> Option<Bar> {
    if channel(frame) != Some("candle") {
        return None;
    }
    candle_data_to_bar(frame.get("data")?)
}

/// The `data` object of a candle frame → a [`Bar`]. Split out from [`candle_to_bar`] so a REST
/// `candleSnapshot` row (identical field names) could reuse it verbatim.
pub fn candle_data_to_bar(d: &Value) -> Option<Bar> {
    Some(Bar {
        timestamp: d.get("t").and_then(Value::as_i64)?, // open millis — a JSON number, not a string
        open: fstr(d.get("o"))?,
        high: fstr(d.get("h"))?,
        low: fstr(d.get("l"))?,
        close: fstr(d.get("c"))?,
        volume: fstr(d.get("v")).unwrap_or(0.0),
        symbol: None,
    })
}

/// One HL `bbo` frame → a [`TickQuote`] (`local_ts`/`symbol` left unset — the feed stamps machine
/// receive time and the series label just before emit, same "0 = not stamped" convention as the
/// bybit/okx mappers). `data.bbo` is `[bidLevel, askLevel]`; `None` unless BOTH sides are present
/// (a one-sided top is not a quote — mirrors bybit's `top_quote`).
pub fn bbo_to_quote(frame: &Value) -> Option<TickQuote> {
    if channel(frame) != Some("bbo") {
        return None;
    }
    let d = frame.get("data")?;
    let bbo = d.get("bbo").and_then(Value::as_array)?;
    let L2BookLevel { price: bid, qty: bid_size } = level_px_sz(bbo.first()?)?;
    let L2BookLevel { price: ask, qty: ask_size } = level_px_sz(bbo.get(1)?)?;
    Some(TickQuote {
        timestamp: d.get("time").and_then(Value::as_i64).unwrap_or(0),
        local_timestamp: 0,
        bid,
        ask,
        bid_size,
        ask_size,
        symbol: Default::default(),
    })
}

/// One `trades` data row → its `tid` (where it states one) and a [`TickTrade`] (`local_ts` left at the not-stamped
/// sentinel `0`; the feed stamps receive time and overwrites `symbol` with the series label before emit). `None` on a
/// missing/unparseable field, a non-finite/non-positive price or size, or an unrecognized `side`.
fn row_to_trade(row: &Value) -> Option<(Option<u64>, TickTrade)> {
    let price = fstr(row.get("px"))?;
    let size = fstr(row.get("sz"))?;
    if !is_valid_trade(price, size) {
        return None;
    }
    let ts = row.get("time").and_then(Value::as_i64)?;
    let is_buyer_maker = match row.get("side").and_then(Value::as_str)? {
        "A" => true, // taker SOLD (hit the ask) → the buyer was the MAKER (Binance `m` convention)
        "B" => false, // taker BOUGHT (lifted the bid)
        _ => return None,
    };
    let symbol = row.get("coin").and_then(Value::as_str).unwrap_or_default().into();
    let tid = row.get("tid").and_then(Value::as_u64);
    Some((
        tid,
        TickTrade { timestamp: ts, local_timestamp: 0, price, size, is_buyer_maker, symbol },
    ))
}

/// PURE: one HL `trades` frame → its prints, each with its `tid` (fixture-tested, no socket). `None` for anything that
/// is not a `trades`-channel push with a `data` array, so an EMPTY one (a never-traded coin's answer to the subscribe)
/// is told from a frame that is no trades frame at all; a malformed individual row is skipped in place rather than
/// failing the whole push (mirrors bybit's/okx's per-element tolerance).
pub fn trades_from_frame(frame: &Value) -> Option<Vec<(Option<u64>, TickTrade)>> {
    if channel(frame) != Some("trades") {
        return None;
    }
    let rows = frame.get("data").and_then(Value::as_array)?;
    Some(rows.iter().filter_map(row_to_trade).collect())
}

/// A full L2 depth snapshot decoded from one HL `l2Book` frame: `bids`/`asks` as `(price, size)`
/// levels plus the venue `time` (epoch-ms, the only ordering key HL provides). HL sends a full
/// snapshot every frame, so this always REPLACES the book — there is no delta/merge variant.
#[derive(Debug, Clone, PartialEq)]
pub struct L2Snapshot {
    pub bids: Vec<L2BookLevel>,
    pub asks: Vec<L2BookLevel>,
    /// Venue event-time (epoch-ms); `0` if absent.
    pub time: i64,
}

/// One HL `l2Book` frame → a full [`L2Snapshot`] (`levels[0]`=bids, `levels[1]`=asks, each level
/// `{px,sz,n}`). `None` unless it is an `l2Book`-channel frame with a `data.levels` array. Empty /
/// malformed level entries are skipped; a missing side yields an empty vec (never merged — HL
/// pushes the whole book each frame, §7).
pub fn l2book_to_snapshot(frame: &Value) -> Option<L2Snapshot> {
    if channel(frame) != Some("l2Book") {
        return None;
    }
    let d = frame.get("data")?;
    let levels = d.get("levels").and_then(Value::as_array)?;
    Some(L2Snapshot {
        bids: side_levels(levels.first()),
        asks: side_levels(levels.get(1)),
        time: d.get("time").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// One `l2Book` frame's TEXT → its [`L2Snapshot`]: [`scan_l2book`], or (when it declines) the `Value`
/// decode [`l2book_to_snapshot`]. The same answer either way; the depth lane's decode.
pub fn decode_l2book(text: &str) -> Option<L2Snapshot> {
    scan_l2book(text).ok().or_else(|| l2book_to_snapshot(&serde_json::from_str(text).ok()?))
}

/// **The typed fast path in front of [`l2book_to_snapshot`]**: an `l2Book` frame read straight into an
/// [`L2Snapshot`] with no `serde_json::Value` tree (that tree is ~6 heap objects per `{px,sz,n}` level, 40
/// levels on every push). It answers only the venue's own shape and DECLINES (`Err`) anything else, so a
/// declined frame decodes exactly as before ([`decode_l2book`]). Accepted: one object with `channel` the
/// unescaped string `"l2Book"` and a `data` object, each once, in any order, other keys skipped; in `data`,
/// `levels` exactly two arrays (bids, asks) of objects whose `px` and `sz` are unescaped decimal strings, each
/// key once, and `time` an integer (absent: `0`). A level the `Value` decode would skip, a repeated key, an
/// escape, a third side, trailing text or invalid JSON anywhere declines the WHOLE frame. Equality with
/// [`l2book_to_snapshot`] on every input is `crates/bridges/hyperliquid/tests/l2book_scan_oracle.rs`; the
/// blocks and why they are not `#[derive(Deserialize)]`: `crates/vike-bridge-core/src/frame_scan.rs`.
pub fn scan_l2book(text: &str) -> Result<L2Snapshot, serde_json::Error> {
    let mut reader = serde_json::Deserializer::from_str(text);
    let mut frame = FrameFields::default();
    Object(&mut frame).deserialize(&mut reader)?;
    reader.end()?;
    if frame.channel.map(|c| c.0) != Some("l2Book") {
        // not-a-refusal: the scan's decline, never shown: `decode_l2book` hands the frame to the `Value` decode
        return Err(de::Error::custom("not an l2Book frame"));
    }
    missing(frame.data, "data").map(|BookData(snapshot)| snapshot)
}

#[derive(Default)]
struct FrameFields<'de> {
    channel: Option<StrRef<'de>>,
    data: Option<BookData>,
}

impl<'de> Fields<'de> for FrameFields<'de> {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<(), A::Error> {
        match key {
            "channel" => set(&mut self.channel, map.next_value()?),
            "data" => set(&mut self.data, map.next_value()?),
            _ => skip(map),
        }
    }
}

#[derive(Default)]
struct DataFields {
    levels: Option<Sides>,
    time: Option<I64>,
}

impl<'de> Fields<'de> for DataFields {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<(), A::Error> {
        match key {
            "levels" => set(&mut self.levels, map.next_value()?),
            "time" => set(&mut self.time, map.next_value()?),
            _ => skip(map),
        }
    }
}

/// The `data` object of an `l2Book` frame.
struct BookData(L2Snapshot);

impl<'de> Deserialize<'de> for BookData {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut f = DataFields::default();
        Object(&mut f).deserialize(d)?;
        let Sides(bids, asks) = missing::<_, D::Error>(f.levels, "levels")?;
        Ok(BookData(L2Snapshot { bids, asks, time: f.time.map_or(0, |t| t.0) }))
    }
}

/// `[bids, asks]`: exactly two sides.
struct Sides(Vec<L2BookLevel>, Vec<L2BookLevel>);

impl<'de> Deserialize<'de> for Sides {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Sides;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("[bids, asks]")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Sides, A::Error> {
                let Some(LevelObjects(bids)) = seq.next_element()? else {
                    return Err(de::Error::invalid_length(0, &self));
                };
                let Some(LevelObjects(asks)) = seq.next_element()? else {
                    return Err(de::Error::invalid_length(1, &self));
                };
                if seq.next_element::<Skip>()?.is_some() {
                    return Err(de::Error::invalid_length(3, &self));
                }
                Ok(Sides(bids, asks))
            }
        }
        d.deserialize_any(V)
    }
}

/// One side: an array of `{px, sz, ..}` level objects.
struct LevelObjects(Vec<L2BookLevel>);

impl<'de> Deserialize<'de> for LevelObjects {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LevelObjects;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array of {px, sz} levels")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<LevelObjects, A::Error> {
                let mut out = Vec::with_capacity(20); // the venue's 20 levels a side
                while let Some(LevelFields { px, sz }) = seq.next_element()? {
                    let (px, sz) =
                        (missing::<_, A::Error>(px, "px")?, missing::<_, A::Error>(sz, "sz")?);
                    out.push(L2BookLevel::new(px.0, sz.0));
                }
                Ok(LevelObjects(out))
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Default)]
struct LevelFields {
    px: Option<DecimalStr>,
    sz: Option<DecimalStr>,
}

impl<'de> Fields<'de> for LevelFields {
    fn field<A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<(), A::Error> {
        match key {
            "px" => set(&mut self.px, map.next_value()?),
            "sz" => set(&mut self.sz, map.next_value()?),
            _ => skip(map),
        }
    }
}

impl<'de> Deserialize<'de> for LevelFields {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut f = LevelFields::default();
        Object(&mut f).deserialize(d)?;
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn candle_decodes_with_exact_bits() {
        // HL candle: t/T are numbers; o/h/l/c/v are decimal strings; s/i/n are metadata.
        let frame = json!({
            "channel": "candle",
            "data": {
                "t": 1_700_000_060_000_i64,
                "T": 1_700_000_119_999_i64,
                "s": "BTC",
                "i": "1m",
                "o": "27010.25",
                "c": "27080.10",
                "h": "27100.00",
                "l": "27000.00",
                "v": "8.10000000",
                "n": 42
            }
        });
        let b = candle_to_bar(&frame).expect("candle → Bar");
        assert_eq!(b.timestamp, 1_700_000_060_000);
        assert_eq!(b.open.to_bits(), 27010.25_f64.to_bits());
        assert_eq!(b.high.to_bits(), 27100.00_f64.to_bits());
        assert_eq!(b.low.to_bits(), 27000.00_f64.to_bits());
        assert_eq!(b.close.to_bits(), 27080.10_f64.to_bits());
        assert_eq!(b.volume.to_bits(), 8.1_f64.to_bits());
        assert!(b.symbol.is_none());
    }

    #[test]
    fn non_candle_channel_is_none() {
        assert!(candle_to_bar(&json!({"channel": "bbo", "data": {}})).is_none());
        // a candle frame missing a required price → None (not a partial bar)
        assert!(candle_to_bar(&json!({"channel": "candle", "data": {"t": 1, "o": "1"}})).is_none());
    }

    #[test]
    fn bbo_decodes_both_sides() {
        let frame = json!({
            "channel": "bbo",
            "data": {
                "coin": "BTC",
                "time": 1_700_000_000_123_i64,
                "bbo": [
                    {"px": "60000.1", "sz": "1.5", "n": 3},
                    {"px": "60000.2", "sz": "2.0", "n": 5}
                ]
            }
        });
        let q = bbo_to_quote(&frame).expect("bbo → quote");
        assert_eq!(q.bid, 60000.1);
        assert_eq!(q.ask, 60000.2);
        assert_eq!(q.bid_size, 1.5);
        assert_eq!(q.ask_size, 2.0);
        assert_eq!(q.timestamp, 1_700_000_000_123);
        assert_eq!(q.local_timestamp, 0, "left unstamped for the feed");
        assert!(q.symbol.is_empty(), "left unlabeled for the feed");
    }

    #[test]
    fn bbo_one_sided_is_no_quote() {
        // a `null` ask (no resting ask) is not a two-sided quote
        let frame = json!({
            "channel": "bbo",
            "data": {"coin": "BTC", "time": 1, "bbo": [{"px": "100.0", "sz": "1"}, null]}
        });
        assert!(bbo_to_quote(&frame).is_none());
    }

    #[test]
    fn trades_map_aggressor_side() {
        let frame = json!({
            "channel": "trades",
            "data": [
                {"coin": "BTC", "side": "A", "px": "60000.7", "sz": "0.4", "time": 1_700_i64,
                 "hash": "0xabc", "tid": 111},
                {"coin": "BTC", "side": "B", "px": "60001.0", "sz": "0.1", "time": 1_701_i64,
                 "hash": "0xdef", "tid": 222}
            ]
        });
        let rows = trades_from_frame(&frame).expect("a trades frame");
        assert_eq!(rows.iter().map(|(tid, _)| *tid).collect::<Vec<_>>(), [Some(111), Some(222)]);
        let ticks: Vec<TickTrade> = rows.into_iter().map(|(_, t)| t).collect();
        assert_eq!(ticks.len(), 2);
        // side "A" = sell (taker sold) → buyer was the maker
        assert_eq!(ticks[0].price, 60000.7);
        assert_eq!(ticks[0].size, 0.4);
        assert_eq!(ticks[0].timestamp, 1_700);
        assert!(ticks[0].is_buyer_maker, "side A (sell) → buyer was the maker");
        assert_eq!(ticks[0].symbol, "BTC");
        // side "B" = buy (taker bought) → buyer was the taker
        assert!(!ticks[1].is_buyer_maker, "side B (buy) → buyer was the taker");
    }

    #[test]
    fn trades_skip_bad_rows_and_wrong_channel() {
        // a zero size and an unknown side are each dropped in place; the good row survives
        let frame = json!({
            "channel": "trades",
            "data": [
                {"side": "A", "px": "1.0", "sz": "0", "time": 1},        // zero size → dropped
                {"side": "X", "px": "1.0", "sz": "1", "time": 2},        // bad side → dropped
                {"coin": "ETH", "side": "B", "px": "3000.0", "sz": "2", "time": 3}
            ]
        });
        let rows = trades_from_frame(&frame).expect("a trades frame");
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].0, rows[0].1.symbol.as_str()), (None, "ETH"), "no tid stated: none");
        // a non-trades frame is none; an empty trades frame is one, with no prints
        assert!(trades_from_frame(&json!({"channel": "l2Book", "data": {}})).is_none());
        let empty = trades_from_frame(&json!({"channel": "trades", "data": []}));
        assert!(empty.is_some_and(|rows| rows.is_empty()));
    }

    #[test]
    fn l2book_full_snapshot_splits_bids_and_asks() {
        let frame = json!({
            "channel": "l2Book",
            "data": {
                "coin": "BTC",
                "time": 1_700_000_000_500_i64,
                "levels": [
                    [{"px": "60000.0", "sz": "5", "n": 2}, {"px": "59999.0", "sz": "3", "n": 1}],
                    [{"px": "60001.0", "sz": "4", "n": 3}]
                ]
            }
        });
        let snap = l2book_to_snapshot(&frame).expect("l2Book → snapshot");
        assert_eq!(snap.bids, vec![L2BookLevel::new(60000.0, 5.0), L2BookLevel::new(59999.0, 3.0)]);
        assert_eq!(snap.asks, vec![L2BookLevel::new(60001.0, 4.0)]);
        assert_eq!(snap.time, 1_700_000_000_500);
        // wrong channel → None
        assert!(l2book_to_snapshot(&json!({"channel": "bbo", "data": {}})).is_none());
    }
}
