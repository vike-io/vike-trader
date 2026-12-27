//! A series' TRADE COUNT and its ORIGIN, answered from the manifests: what `HistoryStore::trade_ordinal` numbers a
//! trade-count bar run's first trade by (decision 0315: one continuous count per symbol, no day reset).
//!
//! - [`HistoryStoreDataFusion::count_trades`] counts the rows `scan_trades` answers over `[t0, t1)` WITHOUT reading
//!   them: a per-symbol part inside the range adds its manifest `rows`, and only a part the range CUTS is read, its
//!   `ts` column alone under the range's filter. A `group=` part holds many symbols, so each one overlapping the range
//!   is read with the `symbol_col` filter too (`timestamp_edges`' shape, `crate::datafusion_hist::query`).
//! - [`HistoryStoreDataFusion::trade_origin`] is the first trade of the series' LIVE tape: the smallest
//!   `first_timestamp` among the recorder's `live-{venue}-{symbol}-trade-{first_timestamp}-{last_timestamp}-{seq}`
//!   commit keys that sit on a part of the per-symbol series, or the instant its market's recorded trades became
//!   SINGLE fills ([`single_fills_since`]) when that is later. A key no part holds (`Manifest::orphan_commits`) sets
//!   nothing: its rows are not there to count. Nothing is stored: the answer is read off the cached index each time.
//! - One tick is one single fill (the owner's Q2), so a count never numbers an aggregated row: a run starting before
//!   its market's [`single_fills_since`] is refused by name (`vike_data::refusals::RefusalData::TradeCountAggregated`).
//
// Engineering notes (not rendered): the origin is the START of the live tape so recording only appends and an
// archive import older than everything only extends backward, and neither moves a number (the owner's ruling of
// 2026-12-01, «1-А: считать из сделок»). A grouped series' keys name its group, not the symbol, so a grouped tape
// has no origin and is refused count bars by the harness.

use datafusion::prelude::{ParquetReadOptions, SessionConfig, SessionContext, col, lit};

use vike_data::refusals::RefusalData;
use vike_data::store::hist::{HistoryStoreError, TimestampRange};
use vike_model::StoreKindId;

use super::{HistoryStoreDataFusion, file_url, io, part_dir, q};

/// When Binance's USDⓈ-M futures trade tape became single fills (`@trade`, #1018, `b60150a3e8`): the first trade of
/// the CI box's first continuous `@trade` flush of BTCUSDT.P, 2026-08-02T22:16:00.572Z. Before it that series holds only
/// the REST `aggTrades` warm-up windows each start of the old build recorded (14:45:55 to 18:56:55 that day, apart
/// by 8 to 92 minutes), read off its manifest's commit keys on 2026-12-01; the host journal no longer reaches August.
pub(crate) const BINANCE_USDM_SINGLE_FILLS_SINCE: i64 = 1_785_708_960_572;

/// When Binance's spot and COIN-M trade tapes became single fills (`@trade`, #3776, batch `0641ba0e12`): the CI box's
/// `vike.service`, which runs the gatewayhub's feeds and the datahub's recorder, started at 2026-12-01T17:34:34.888Z
/// (its user journal; the datahub logged `git 0641ba0e127` at 17:34:36.825Z). The old build stopped at 17:34:23.6Z.
pub(crate) const BINANCE_SPOT_COIN_M_SINGLE_FILLS_SINCE: i64 = 1_796_146_474_888;

/// Since when `(venue, symbol)`'s recorded trade tape is single fills, `None` when it always was. Binance's USDⓈ-M
/// books (`.P`, a USDT or USDC pair) from [`BINANCE_USDM_SINGLE_FILLS_SINCE`]; every other Binance book (spot, and
/// COIN-M's `<COIN>USD_PERP.P` and dated `.P` books) from the later [`BINANCE_SPOT_COIN_M_SINGLE_FILLS_SINCE`], so a
/// name this reads wrong gets the later instant and loses history, never counts an aggregated row.
// shortcut: the instants are the CI box's deploys; a store recorded on another box switched when that box took the builds.
pub(crate) fn single_fills_since(venue: &str, symbol: &str) -> Option<i64> {
    if venue != "binance" {
        return None;
    }
    let usdm = symbol.strip_suffix(".P").is_some_and(|lane| {
        let pair = lane.split('_').next().unwrap_or(lane);
        pair.ends_with("USDT") || pair.ends_with("USDC")
    });
    Some(if usdm {
        BINANCE_USDM_SINGLE_FILLS_SINCE
    } else {
        BINANCE_SPOT_COIN_M_SINGLE_FILLS_SINCE
    })
}

/// The first timestamp a recorder commit key of `(venue, symbol)`'s trades names, `None` for any other key.
fn live_trade_first_timestamp(key: &str, prefix: &str) -> Option<i64> {
    key.strip_prefix(prefix)?.split('-').next()?.parse().ok()
}

impl HistoryStoreDataFusion {
    /// How many trade rows of `(venue, symbol)` lie in `[t0, t1)`, over every layout a trade read of the symbol
    /// reads (its own series and each `group=` series of the venue): the count `scan_trades` would answer over
    /// that span (the module doc). An empty span (`t1 <= t0`) is 0.
    ///
    /// # Errors
    /// A manifest or a part that cannot be read.
    pub fn count_trades(
        &self,
        venue: &str,
        symbol: &str,
        t0: i64,
        t1: i64,
    ) -> Result<u64, HistoryStoreError> {
        if t1 <= t0 {
            return Ok(0);
        }
        // `TimestampRange`'s end is inclusive.
        let range = TimestampRange::of(t0, t1 - 1);
        let mut whole = 0u64;
        // The parts read row by row, and the symbol a grouped part's rows are filtered on.
        let mut cut: Vec<(String, Option<&str>)> = Vec::new();
        for layout in self.tick_layouts(StoreKindId::Trade, venue, symbol)? {
            if !layout.dir.try_exists().map_err(io)? {
                continue;
            }
            let listed = self.listed(&layout.dir)?;
            for f in listed.manifest.files().iter().filter(|f| f.overlaps(range)) {
                let url = file_url(&part_dir(&layout.dir, f.date).join(&f.name));
                if layout.symbol.is_none() && f.ts_min >= t0 && f.ts_max < t1 {
                    whole += f.rows as u64;
                } else {
                    cut.push((url, layout.symbol));
                }
            }
        }
        if cut.is_empty() {
            return Ok(whole);
        }
        self.rt.block_on(async move {
            // One partition: a count beside the live planes must not fan out over every core.
            let ctx =
                SessionContext::new_with_config(SessionConfig::new().with_target_partitions(1));
            let mut counted = whole;
            // Per-FILE reads, for `collect_for_symbol`'s schema-tolerance reason.
            for (url, symbol) in cut {
                let mut df =
                    ctx.read_parquet(vec![url], ParquetReadOptions::default()).await.map_err(q)?;
                df = df.filter(col("ts").gt_eq(lit(t0))).map_err(q)?;
                df = df.filter(col("ts").lt(lit(t1))).map_err(q)?;
                if let Some(s) = symbol
                    && df.schema().field_with_unqualified_name("symbol_col").is_ok()
                {
                    df = df.filter(col("symbol_col").eq(lit(s))).map_err(q)?;
                }
                let n = df.select(vec![col("ts")]).map_err(q)?.count().await.map_err(q)?;
                counted += n as u64;
            }
            Ok(counted)
        })
    }

    /// The first trade of `(venue, symbol)`'s live-recorded tape, or its market's `single_fills_since` when that
    /// is later (the module doc); `None` when no recorder key of its trades sits on a part of its own series.
    ///
    /// # Errors
    /// A manifest that cannot be read.
    pub fn trade_origin(
        &self,
        venue: &str,
        symbol: &str,
    ) -> Result<Option<i64>, HistoryStoreError> {
        let dir = self.ticks_dir(StoreKindId::Trade, venue, symbol);
        if !dir.try_exists().map_err(io)? {
            return Ok(None);
        }
        let prefix = format!("live-{venue}-{symbol}-{}-", StoreKindId::Trade);
        let listed = self.listed(&dir)?;
        let first = listed
            .manifest
            .files()
            .iter()
            .flat_map(|f| &f.commit_keys)
            .filter_map(|key| live_trade_first_timestamp(key, &prefix))
            .min();
        Ok(first.map(|first| single_fills_since(venue, symbol).map_or(first, |s| s.max(first))))
    }

    /// `HistoryStore::trade_ordinal`'s answer: the count from the origin to `at`, negative before it; refused before
    /// the market's [`single_fills_since`].
    pub(super) fn trade_ordinal_at(
        &self,
        venue: &str,
        symbol: &str,
        at: i64,
    ) -> Result<Option<i64>, HistoryStoreError> {
        let Some(origin) = self.trade_origin(venue, symbol)? else { return Ok(None) };
        if let Some(since) = single_fills_since(venue, symbol)
            && at < since
        {
            let refusal = RefusalData::TradeCountAggregated {
                venue: venue.to_string(),
                symbol: symbol.to_string(),
                since: vike_model::time::epoch_ms_to_utc_timestamp_ms(since),
            };
            return Err(HistoryStoreError::Unsupported(refusal.rendered()));
        }
        let ordinal = if at >= origin {
            i64::try_from(self.count_trades(venue, symbol, origin, at)?).map_err(q)?
        } else {
            -i64::try_from(self.count_trades(venue, symbol, at, origin)?).map_err(q)?
        };
        Ok(Some(ordinal))
    }
}

#[path = "trade_count_tests.rs"]
#[cfg(test)]
mod trade_count_tests;
