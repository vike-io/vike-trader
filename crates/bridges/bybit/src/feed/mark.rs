//! The perp mark-price stream: the `tickers` classifier and its funding fold.

use serde_json::Value;
use vike_bridge_core::data_client::event::DataClientMark;
use vike_bridge_core::feed_frame::FeedFrame;
use vike_marketdata::FundingRate;

use crate::feed::bar::subscribe_envelope;

// --- Perp mark-price feed (mark-slot semantics, W2-T4) ---------------------------------------
// Bybit V5 `tickers.<SYMBOL>` on the socket of the symbol's book (linear or inverse): the venue's REAL
// `markPrice` (the price its liquidation/funding engine keys off), pushed as a `snapshot` then field-sparse
// `delta`s — a delta that doesn't move the mark simply omits `markPrice` and is ignored here. Feeds
// `DataClientSink::mark_tick` (the `PriceBoard` MARK slot); the kline stream's candle closes ride
// `bar_close_tick`. Perp-only: held automatically next to a `.P` bars subscription (a `mark_streams = 0` row
// disables). Same subscribe/ack grammar as the kline stream. ⚠ `tickers.BTCUSD` on the linear host answers
// `error:handler not found` (MEASURED 2026-09-16), so the stream reads the book its bars do.

/// Route ONE Bybit WS text frame from the `tickers` channel → a classified mark frame,
/// [`route_frame`]'s mark-pump twin. Pure — fixture-tested without a socket. The subscribe OUTCOME
/// envelope is classified first ([`subscribe_envelope`]); then a `tickers.*` data push yields
/// `data.markPrice` (a decimal string; ABSENT in a delta that didn't move the mark → Ignored)
/// stamped with the frame's top-level `ts`. A non-tickers frame or a dead (0/neg/NaN) mark is
/// [`FeedFrame::Ignored`].
///
/// [`route_frame`]: crate::feed::bar::route_frame
pub fn route_mark_frame(text: &str) -> FeedFrame<DataClientMark> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return FeedFrame::Ignored; // bare-text keepalive is not JSON
    };
    route_mark_value(&v)
}

/// [`route_mark_frame`] over a frame already parsed (the engine's decode parses each frame once and also folds
/// its funding fields, [`TickerFunding`]).
pub(crate) fn route_mark_value(v: &Value) -> FeedFrame<DataClientMark> {
    if let Some(envelope) = subscribe_envelope(v) {
        return envelope;
    }
    let topic = v.get("topic").and_then(Value::as_str);
    if !topic.is_some_and(|t| t.starts_with("tickers.")) {
        return FeedFrame::Ignored;
    }
    let Some(px) = v
        .get("data")
        .and_then(|d| d.get("markPrice"))
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<f64>().ok())
    else {
        return FeedFrame::Ignored; // a delta without a mark move
    };
    if !vike_bridge_core::is_valid_mark(px) {
        return FeedFrame::Ignored;
    }
    let ts = v.get("ts").and_then(Value::as_i64).unwrap_or(0);
    FeedFrame::Data(DataClientMark { px, ts })
}

/// The `tickers` channel's FUNDING fields, folded across a `snapshot` and its field-sparse `delta`s: a
/// delta names `fundingRate`, `nextFundingTime` or `fundingIntervalHour` only when it moves them, so the
/// lane remembers the last of each. One per mark lane (its state survives a reconnect, whose first frame
/// is a fresh snapshot that replaces it).
#[derive(Debug, Default)]
pub struct TickerFunding {
    rate: Option<f64>,
    next_timestamp: Option<i64>,
    interval_h: Option<u64>,
}

impl TickerFunding {
    /// Fold one `tickers.*` frame: the funding observation of `symbol` (the series symbol) when the frame
    /// moved a funding field and both the rate and the next settlement are known; `None` otherwise (a
    /// delta that moved only the mark, a dated future whose `fundingRate` is empty, another channel).
    pub fn fold(&mut self, v: &Value, symbol: &str) -> Option<FundingRate> {
        if !v.get("topic").and_then(Value::as_str).is_some_and(|t| t.starts_with("tickers.")) {
            return None;
        }
        let data = v.get("data")?;
        if v.get("type").and_then(Value::as_str) == Some("snapshot") {
            *self = Self::default();
        }
        let field = |k: &str| data.get(k).and_then(Value::as_str);
        let mut moved = false;
        if let Some(r) =
            field("fundingRate").and_then(|s| s.parse::<f64>().ok()).filter(|r| r.is_finite())
        {
            self.rate = Some(r);
            moved = true;
        }
        if let Some(t) =
            field("nextFundingTime").and_then(|s| s.parse::<i64>().ok()).filter(|t| *t > 0)
        {
            self.next_timestamp = Some(t);
            moved = true;
        }
        if let Some(h) = field("fundingIntervalHour").and_then(|s| s.parse::<u64>().ok()) {
            self.interval_h = Some(h);
            moved = true;
        }
        if !moved {
            return None;
        }
        Some(FundingRate {
            timestamp: v.get("ts").and_then(Value::as_i64).unwrap_or(0),
            symbol: symbol.to_string(),
            rate: self.rate?,
            interval_ms: self.interval_h.map(|h| h * 3_600_000),
            next_timestamp: Some(self.next_timestamp?),
            predicted: None,
            price: None,
        })
    }
}
