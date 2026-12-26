//! The Binance-grammar live market data — shared by vike-binance (`crate::feed`'s `BinanceBus`) and vike-aster
//! (`vike_aster::feed`'s `AsterBus`), each a [`bus::FamilyBusVenue`] delta of [`bus::FamilyBus`] (F17, dedup rung 2).
//!
//! Aster's kline/depth wire grammar is Binance-verbatim (same `@kline_<interval>` / `@depth@100ms` stream names,
//! 12-element klines, the same two depth-sequence grammars — see [`crate::family::feed::tick`]'s module doc, which is
//! where the two are told apart), so the frame decoders live here once.
//!
//! **The one market-data engine runs every stream** (`vike_bridge_core::data_client::bus::engine`, decision 0333):
//! its connections, routing, books, seeds, status words and the sink emission are the engine's. Only the PROTOCOL
//! stays here: [`bus`]'s stream names, routes and messages, the fixture-tested frame decoders ([`decode_kline_frame`],
//! [`decode_mark_frame`]), the depth grammar and the venues' REST seeds.
//!
//! **Host resolution is the one real delta** and is passed in, never decided here: Binance hands in a
//! [`super::UrlTable`] from its `venue_url` rows (`crate::feed::BinanceTables`, its linear or its COIN-M table), never
//! env-resolved; Aster maps its own rows into the same shape. The kline stream also reads the book's volume column
//! ([`decode_kline_frame`]'s `volume`): binance COIN-M states its base-asset amount in the frame's `q` where every
//! other book of both venues states it in `v`.

pub mod bus;
pub(crate) mod decode;
pub mod tick;

use serde::Deserialize;
use vike_bridge_core::data_client::event::BarKline;
use vike_bridge_core::klines::kline_to_bar;
use vike_marketdata::FundingRate;
use vike_venues::venue_timings::{BINANCE_SPOT, VenueTimingsDepth};

use crate::family::history::klines::VolumeColumn;

/// Newest N klines for the REST warmup seed.
pub const SEED_LIMIT: usize = 1000;

// --- kline frames --------------------------------------------------------------------------

#[derive(Deserialize)]
struct KlineMessage {
    k: KlineData,
}
#[derive(Deserialize)]
struct KlineData {
    t: i64,
    o: String,
    h: String,
    l: String,
    c: String,
    v: String,
    /// The OTHER amount (quote asset on spot, USDⓈ-M and aster; the base asset on COIN-M), read
    /// only for [`VolumeColumn::Index7`]. A raw value, so that on the `v` books a `q` of any shape
    /// costs the frame nothing, as when it was not declared.
    #[serde(default)]
    q: Option<serde_json::Value>,
    x: bool,
}

/// Decode ONE `@kline_<interval>` text frame — the bar plus whether the venue marked it CLOSED (`x`) —
/// the bar's volume read from the field `volume` names
/// (`v` for [`VolumeColumn::Index5`], `q` for [`VolumeColumn::Index7`]: the frame twin of the REST
/// row's column, see [`VolumeColumn`]). `Ok(None)` = not a kline frame (the caller skips it); `Err` =
/// a malformed numeric field (the caller drops the session so it reconnects) — exactly the two-tier
/// handling both venues' pre-driver session loops had inline. The volume defaults to 0.0 on a miss.
pub fn decode_kline_frame(
    txt: &str,
    volume: VolumeColumn,
) -> Result<Option<BarKline>, std::num::ParseFloatError> {
    let Ok(m) = serde_json::from_str::<KlineMessage>(txt) else {
        return Ok(None);
    };
    let amount = match volume {
        VolumeColumn::Index5 => Some(m.k.v.as_str()),
        VolumeColumn::Index7 => m.k.q.as_ref().and_then(serde_json::Value::as_str),
    };
    let bar = kline_to_bar(
        m.k.t,
        m.k.o.parse::<f64>()?,
        m.k.h.parse::<f64>()?,
        m.k.l.parse::<f64>()?,
        m.k.c.parse::<f64>()?,
        amount.and_then(|a| a.parse::<f64>().ok()).unwrap_or(0.0),
    );
    Ok(Some(BarKline { bar, closed: m.k.x }))
}

// --- live perp mark-price stream (mark-slot semantics, W2-T4) --------------------------------
// The USDⓈ-M `<symbol>@markPrice@1s` stream: the venue's REAL mark price (the price liquidation
// and funding key off), pushed every second. Feeds `DataClientSink::mark_tick` — the `PriceBoard`
// MARK slot — while the kline pump's candle closes ride `bar_close_tick`. Perp-only: spot has no
// mark price. A bars+mark class stream of the engine, like the kline stream.

#[derive(Deserialize)]
struct MarkMessage {
    e: String,
    #[serde(rename = "E")]
    event_ts: i64,
    p: String,
    /// The current funding rate (a decimal string; empty on a contract with none). Read as a raw value
    /// so a malformed funding field can never cost the frame its mark.
    #[serde(default)]
    r: Option<serde_json::Value>,
    /// The next funding settlement time (ms), raw for the same reason.
    #[serde(rename = "T", default)]
    next_funding_ts: Option<serde_json::Value>,
}

/// One decoded `markPriceUpdate` frame: the venue's REAL mark price + its event time (ms), and the
/// public funding rate with its next settlement time when the frame states both (`r`, `T`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkFrame {
    pub px: f64,
    pub ts: i64,
    /// `(rate, next settlement ms)`; `None` when either is absent or `r` is not a finite decimal (a
    /// funding field never ends the session: the mark is the lane's data).
    pub funding: Option<(f64, i64)>,
}

impl MarkFrame {
    /// The frame's funding as the sink's [`FundingRate`] for `series_symbol`, when it states one. The
    /// frame states no interval (binance's is per symbol), so `interval_ms` is `None`.
    pub fn funding_rate(&self, series_symbol: &str) -> Option<FundingRate> {
        let (rate, next_ts) = self.funding?;
        Some(FundingRate {
            timestamp: self.ts,
            symbol: series_symbol.to_string(),
            rate,
            interval_ms: None,
            next_timestamp: Some(next_ts),
            predicted: None,
            price: None,
        })
    }
}

/// Decode ONE `@markPrice@1s` text frame. `Ok(None)` = not a mark frame OR a dead (0/neg/NaN)
/// mark price (skipped in place — a conflating lane tolerates a dropped frame); `Err` = a
/// malformed `p` decimal (the caller drops the session so it reconnects) — the same two-tier
/// handling as [`decode_kline_frame`].
pub fn decode_mark_frame(txt: &str) -> Result<Option<MarkFrame>, std::num::ParseFloatError> {
    let Ok(m) = serde_json::from_str::<MarkMessage>(txt) else {
        return Ok(None);
    };
    if m.e != "markPriceUpdate" {
        return Ok(None);
    }
    let px = m.p.parse::<f64>()?;
    if !vike_bridge_core::is_valid_mark(px) {
        return Ok(None);
    }
    let rate =
        m.r.as_ref()
            .and_then(serde_json::Value::as_str)
            .and_then(|r| r.parse::<f64>().ok())
            .filter(|r| r.is_finite());
    let next = m.next_funding_ts.as_ref().and_then(serde_json::Value::as_i64).filter(|t| *t > 0);
    let funding = rate.zip(next);
    Ok(Some(MarkFrame { px, ts: m.event_ts, funding }))
}

// --- L2 depth (full managed book) ------------------------------------------------------------
// The diff-depth stream `<symbol>@depth@100ms`, managed the documented way by the engine: seed from a REST depth
// snapshot, then fold diffs under whichever sequence rule the FRAME declares (`crate::family::feed::tick`'s
// `apply_depth_event` reads that off the frame's `pu` field); a gap re-seeds that book. The DOM receives the top
// [`DEPTH_LEVELS`] of the maintained book (`DataClientSink::l2_snapshot`) on every applied diff, so it renders a deep
// book rather than a 20-level partial.

/// How many levels per side to publish to the DOM (the managed book holds far more; this is the
/// render/transmit window — deep enough for a grouped ladder, cheap to clone each 100 ms).
pub(crate) const DEPTH_LEVELS: usize = 200;
/// The engine's four knobs of a family book, and the reason behind each number, are the `depth` block of
/// `vike_venues::venue_timings`' `BINANCE_SPOT` row — read here rather than restated:
///
/// - `backoff` — the reconnect pause after a socket error or sequence gap; it throttles the resync so
///   a persistent gap can't hammer the weight-50 depth snapshot into a rate-limit ban.
/// - `idle_threshold` — net-hardening §B dead-transport watchdog: no depth frame of ANY kind (a
///   `@depth@100ms` diff OR a server WS Ping) for this long means the socket is silently dead, so the
///   driver discloses a gap and reconnects + re-seeds.
/// - `freshness_threshold` — §B data-freshness threshold: how long the book may go without an applied
///   update, behind a still-live transport, before disclosing `Stale` (disclose-only, no auto-action;
///   the fast dead-socket signal is the idle threshold).
/// - `reseed_interval` — net-hardening timed book re-seed, a forced fresh snapshot on a cadence,
///   IN PLACE: the engine's seed worker fetches it while the connection keeps reading and publishing,
///   then splices the diffs that arrived meanwhile onto it by `apply_depth_event`'s own rule — no
///   reconnect, no transport gap; the engine phases it per book and stretches it to the seed budget.
///
/// ONE block serves binance spot, binance perp and BOTH aster markets: `BINANCE_PERP` shares
/// `BINANCE_SPOT`'s block and aster's rows declare equal numbers, which
/// `depth_timings_tests::every_row_this_driver_serves_declares_the_same_knobs` holds (aster's freshness
/// threshold is binance's carried over, provisional until its testnet smoke runs).
pub(super) const DEPTH_TIMINGS: VenueTimingsDepth = BINANCE_SPOT.depth();
#[cfg(test)]
mod mark_tests {
    use super::{MarkFrame, decode_mark_frame};

    /// A real-shaped `markPriceUpdate` frame decodes to the exact `p` bits + the event time `E`.
    #[test]
    fn mark_price_update_decodes_price_and_event_time() {
        let frame = serde_json::json!({
            "e": "markPriceUpdate",
            "E": 1_562_305_380_000_i64,
            "s": "BTCUSDT",
            "p": "11794.15000000",
            "i": "11784.62659091",
            "P": "11784.25641265",
            "r": "0.00038167",
            "T": 1_562_306_400_000_i64
        })
        .to_string();
        let m = decode_mark_frame(&frame).unwrap().expect("a mark frame");
        assert_eq!(m.px.to_bits(), 11794.15_f64.to_bits(), "the MARK price `p`, not the index");
        assert_eq!(m.ts, 1_562_305_380_000);
        assert_eq!(
            m,
            MarkFrame {
                px: 11794.15,
                ts: 1_562_305_380_000,
                funding: Some((0.00038167, 1_562_306_400_000))
            }
        );
    }

    /// **The funding fields of a real frame.** The values are BTCUSDT's of 2026-11-08 15:59 UTC, read from
    /// `GET /fapi/v1/premiumIndex` (`markPrice`, `lastFundingRate`, `nextFundingTime`, `time`: the REST twin
    /// of this stream's `p`, `r`, `T`, `E`; the dev box reaches binance's REST host and not its stream
    /// host), put in the stream's documented frame. The rate is the CURRENT period's, for the settlement
    /// at `T`, and it reaches the sink under the series symbol with no interval (the frame states none).
    #[test]
    fn a_recorded_mark_frame_states_the_funding_rate_and_its_settlement() {
        let frame = r#"{"e":"markPriceUpdate","E":1794153563000,"s":"BTCUSDT","p":"76034.80000000","i":"76071.80847826","P":"76071.14700806","r":"0.00003420","T":1794153600000}"#;
        let m = decode_mark_frame(frame).unwrap().expect("a mark frame");
        assert_eq!(m.funding, Some((0.0000342, 1_794_153_600_000)));
        let f = m.funding_rate("BTCUSDT.P").expect("the frame states a funding rate");
        assert_eq!(
            f,
            vike_marketdata::FundingRate {
                timestamp: 1_794_153_563_000,
                symbol: "BTCUSDT.P".to_string(),
                rate: 0.0000342,
                interval_ms: None,
                next_timestamp: Some(1_794_153_600_000),
                predicted: None,
                price: None,
            }
        );
        // A frame without the funding fields, or with a malformed one, keeps its mark and states none.
        for frame in [
            r#"{"e":"markPriceUpdate","E":1,"p":"100.0"}"#,
            r#"{"e":"markPriceUpdate","E":1,"p":"100.0","r":"","T":1794153600000}"#,
            r#"{"e":"markPriceUpdate","E":1,"p":"100.0","r":"0.0001","T":"soon"}"#,
            r#"{"e":"markPriceUpdate","E":1,"p":"100.0","r":7,"T":1794153600000}"#,
        ] {
            let m = decode_mark_frame(frame).unwrap().expect("the mark still decodes");
            assert_eq!((m.px, m.funding), (100.0, None), "{frame}");
        }
    }

    /// Non-mark frames and dead marks are skipped in place; a malformed decimal is an error (the engine drops
    /// that frame).
    #[test]
    fn non_mark_and_dead_frames_are_skipped_malformed_is_fatal() {
        // a kline frame on the same socket shape is not a mark frame
        let kline = r#"{"e":"kline","E":1,"k":{}}"#;
        assert!(decode_mark_frame(kline).unwrap().is_none());
        // not JSON at all (keepalives)
        assert!(decode_mark_frame("ping").unwrap().is_none());
        // a dead (zero) mark is dropped, not emitted
        let dead = r#"{"e":"markPriceUpdate","E":1,"p":"0.00000000"}"#;
        assert!(decode_mark_frame(dead).unwrap().is_none());
        // a malformed decimal is an error
        let bad = r#"{"e":"markPriceUpdate","E":1,"p":"not-a-number"}"#;
        assert!(decode_mark_frame(bad).is_err());
    }
}

#[cfg(test)]
mod depth_timings_tests {
    use std::time::Duration;

    use vike_venues::venue_timings::{ASTER_PERP, ASTER_SPOT, BINANCE_PERP};

    use vike_bridge_core::websocket_session::spec::{self, READ_POLL};

    use super::DEPTH_TIMINGS;

    /// The knobs the family's books run on, as the literals the private constants held before
    /// they moved into `venue_timings`: a retune of the row is then a deliberate edit here too,
    /// beside the matrix pin in vike-model.
    #[test]
    fn the_depth_driver_runs_with_the_knobs_it_had_before_the_table() {
        assert_eq!(DEPTH_TIMINGS.idle_threshold(), Duration::from_secs(30), "dead-socket watchdog");
        assert_eq!(DEPTH_TIMINGS.freshness_threshold(), Duration::from_secs(120));
        assert_eq!(DEPTH_TIMINGS.reseed_interval(), Duration::from_secs(300));
        assert_eq!(DEPTH_TIMINGS.backoff(), Duration::from_secs(3));
        // The driver's stop-flag poll (the former `READ_TIMEOUT` here and in `family::feed::tick`).
        assert_eq!(READ_POLL, Duration::from_secs(2));
        // ...which the engine reads off the venue's pump row, the one read timeout of its lanes.
        assert_eq!(spec::row("binance").read_timeout, READ_POLL);
    }

    /// ONE block serves binance spot, binance perp and both aster markets, so every row it serves must
    /// declare the same four numbers (their `why`s differ on purpose). A divergent row would be a
    /// declaration the engine does not honour.
    #[test]
    fn every_row_this_driver_serves_declares_the_same_knobs() {
        for (who, row) in
            [("binance perp", BINANCE_PERP), ("aster spot", ASTER_SPOT), ("aster perp", ASTER_PERP)]
        {
            let depth = row.depth();
            assert_eq!(depth.idle_threshold(), DEPTH_TIMINGS.idle_threshold(), "{who}");
            assert_eq!(depth.freshness_threshold(), DEPTH_TIMINGS.freshness_threshold(), "{who}");
            assert_eq!(depth.reseed_interval(), DEPTH_TIMINGS.reseed_interval(), "{who}");
            assert_eq!(depth.backoff(), DEPTH_TIMINGS.backoff(), "{who}");
        }
    }
}
