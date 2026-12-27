//! The `data.vike.io` HOURLY ASSET PANEL — `/v1/{exchange}/assets/hourly` — as a
//! `kind=perp_metrics` producer: one `PerpMetric { ts, open_interest, .. }` per hour.
//!
//! # Why this collector exists, stated as the measurement that forced it
//!
//! The panel is the price-context source the dissolved research engine read directly (its
//! `sources/panel.rs`), and it is the ONLY historical source for Hyperliquid open interest —
//! the venue's own `/info` surface serves OI as a current snapshot and nothing else
//! (`crates/vike-data/src/store/store_kind.rs`'s `perp_metrics` row carries the whole argument). When
//! the cohort study moved onto the store (ADR 0029) its price panel was reassembled from the
//! candle and funding-rate collectors, neither of which carries OI, and the study's 17 OI-derived
//! features silently left the matrix — `oi_share_3xWhale` among them, the column the study's own
//! record names as the size axis's working part. This module is the missing producer.
//!
//! # What is written, and what is deliberately NOT
//!
//! `(ts, open_interest)` becomes a [`PerpMetric`], its other fields `None`. That is ALL this collector
//! writes.
//!
//! ⚠ **It writes only the hours the series does not hold** (decision 0328: one value per field per hour):
//! [`panel_rows_unheld`] drops every panel hour that already holds open interest before the rows are appended.
//! ⚠ The series is the perp's STORE symbol ([`crate::vikedata::store_symbol`]: `--asset BTC` lands in `BTCUSDC.P`,
//! decision 0290), the one the funding collector writes; under the bare coin the skip rule would see none of it.
//!
//! ⚠ **It wrote the panel's `premium` too, until 2026-12-15** (decision 0328: one producer per field). The
//! venue's own funding collector writes the premium beside the rate from the venue's response, so two
//! producers wrote one field for the same Hyperliquid hour and could disagree; the panel keeps the field
//! no venue serves as history, open interest, and its rows of before keep their premium (a reader takes a
//! field from the first row that sets it, `vike_data::perp_metrics_log::merged_by_ts`).
//!
//! ⚠ It used to write two more series, and the reason they are gone is worth carrying: the panel's
//! `close` column was also emitted as close-only `interval=1h` bars (`--panel-bars`) and its
//! `funding_rate` column as `interval=funding` bars (`--panel-funding`). Both were SECOND producers
//! of series the venue's own collectors already produce, and both existed for exactly one purpose —
//! letting a store reproduce the dissolved Python research engine's runs, which read the panel's
//! series rather than the venue's. That purpose was retired on 2026-09-07
//! (`docs/decisions/0049-the-dissolved-engines-reproduction-halves-are-removed.md`).
//!
//! They were not interchangeable with what they duplicated, which is why removing them is a
//! DECISION rather than a tidy-up. The panel's close and the venue's `candleSnapshot` are distinct
//! series — a full-window diff measured **238 of 2880 hours (8.3%) differing by a tick or two** —
//! and the funding case is louder still: the panel's hourly snapshot aggregate and
//! `fundingHistory`'s settled interval rate ran **~4× apart** on measured hours.
//!
//! What their removal buys is that `kind=bar/venue=<venue>/interval=1h` now has ONE producer. While
//! both wrote there, a close-only bar (`open=high=low=close`, `volume=0`) was indistinguishable
//! from a real candle at the same address — so a backtest silently lost stops, trailing, ranges,
//! intrabar fills and market impact, and reported a confident number anyway.
//!
//! # Decode rules (the old engine's, kept on purpose)
//!
//! * **A null stays a skip, never a zero.** An hour the panel did not sample is not an hour whose OI
//!   was zero: a null `open_interest` SKIPS the row (a row of no field says nothing), and the skip is
//!   counted and logged.
//! * **Every `ts` must be ON THE HOUR** — an off-hour timestamp means the endpoint changed shape,
//!   and the whole fetch is refused rather than rounded.
//! * Timestamps arrive in SECONDS and are stored in MILLISECONDS; the conversion happens here, at
//!   the row boundary, in one place.

use serde::Deserialize;
use vike_marketdata::PerpMetric;

use crate::error::CollectError;
use crate::vikedata::client::{API_KEY_HEADER, CTX};
use vike_model::SECONDS_PER_HOUR;
use vike_model::time::utc_rfc3339;

/// The exact column order the endpoint serves. Positional — a drifted list means the endpoint
/// changed shape, and every cell read below would be silently wrong, so it is checked first. The
/// second column is `symbol` since the endpoint renamed it from `asset` (seen 2026-12-16).
const PANEL_COLUMNS: [&str; 6] =
    ["ts", "symbol", "close", "open_interest", "funding_rate", "premium"];

/// `{base}/{exchange}/assets/hourly?symbols={asset}&start=…&end=…` — the panel URL for ONE asset.
///
/// One asset per fetch, deliberately: the commit key below is per-asset (the store partitions by
/// symbol), and a multi-symbol fetch would need splitting back apart for no saving — the server
/// pages nothing on this endpoint.
pub fn panel_url(
    base: &str,
    exchange: &str,
    asset: &str,
    start_secs: i64,
    end_secs: i64,
) -> String {
    let base = base.trim_end_matches('/');
    format!(
        "{base}/{exchange}/assets/hourly?symbols={asset}&start={}&end={}",
        utc_rfc3339(start_secs),
        utc_rfc3339(end_secs)
    )
}

#[derive(Deserialize)]
struct PanelBody {
    columns: Vec<String>,
    rows: Vec<Vec<serde_json::Value>>,
}

/// The decoded panel: the rows to write plus the null-open-interest skip count the caller logs.
pub struct PanelRows {
    pub rows: Vec<PerpMetric>,
    /// ⚠ REMOVED 2026-09-07 with `--panel-bars`/`--panel-funding`: the panel's `funding_rate` and
    /// its close hours used to be decoded here as second producers of `interval=funding` and
    /// `interval=1h`. Both existed for ONE reason — reproducing the dissolved Python research
    /// engine's runs, which read the panel's series rather than the venue's — and that reason was
    /// retired (`docs/decisions/0049`). The venue's own collectors — the datahub's `Backfill`
    /// kline and funding lanes, since docs/decisions/0094 deleted the `hyperliquid_backfill` and
    /// `funding_rate_backfill` programs that fronted them — are now the only producers of
    /// those two series, which is what makes a bar loaded from this store a real bar.
    ///
    /// The hours skipped because the panel's `open_interest` was null.
    pub skipped_null_open_interest: usize,
}

/// Decode one panel body for one asset. Pure — the fixture-testable seam.
pub fn panel_rows(body: &str, url: &str) -> Result<PanelRows, CollectError> {
    let decoded: PanelBody = serde_json::from_str(body)
        .map_err(|e| CollectError::Fetch(format!("{CTX} {url}: {e}").into()))?;
    if decoded.columns != PANEL_COLUMNS {
        return Err(CollectError::Fetch(
            format!(
                "{CTX} {url}: columns are {:?}, expected {PANEL_COLUMNS:?} — the endpoint changed \
             shape, and every positional cell read after this point would be silently wrong",
                decoded.columns
            )
            .into(),
        ));
    }
    let cell_f64 = |v: &serde_json::Value| -> Option<f64> { v.as_f64() };
    let mut rows = Vec::with_capacity(decoded.rows.len());
    let mut skipped = 0usize;
    for (i, r) in decoded.rows.iter().enumerate() {
        if r.len() != PANEL_COLUMNS.len() {
            return Err(CollectError::Fetch(
                format!(
                    "{CTX} {url}: row {i} has {} cells, expected {} — the endpoint changed shape",
                    r.len(),
                    PANEL_COLUMNS.len()
                )
                .into(),
            ));
        }
        let timestamp_secs = r[0].as_i64().ok_or_else(|| {
            CollectError::Fetch(format!("{CTX} {url}: row {i} ts is not an integer").into())
        })?;
        if timestamp_secs % SECONDS_PER_HOUR != 0 {
            return Err(CollectError::Fetch(format!(
                "{CTX} {url}: row {i} ts {timestamp_secs} is not on the hour — the endpoint serves \
                 hourly buckets, so an off-hour timestamp means it changed shape"
            ).into()));
        }
        // A null open_interest SKIPS the row: it is the one field this producer writes (the `premium`
        // cell is the venue funding collector's field since decision 0328 and is not read).
        let Some(open_interest) = cell_f64(&r[3]) else {
            skipped += 1;
            continue;
        };
        rows.push(PerpMetric {
            ts: timestamp_secs * 1_000,
            open_interest: Some(open_interest),
            ..PerpMetric::default()
        });
    }
    Ok(PanelRows { rows, skipped_null_open_interest: skipped })
}

/// The widest window one scheduled panel fetch asks for: 120 days, the widest measured served whole (2026-08-22,
/// one asset, 2,881 hourly rows). The endpoint states no limit and pages nothing, so a wider span is split
/// ([`panel_windows`]) rather than trusted to come back whole.
pub const PANEL_MAX_WINDOW_SECS: i64 = 120 * 24 * SECONDS_PER_HOUR;

/// `[start_secs, end_secs)` cut into consecutive windows of at most [`PANEL_MAX_WINDOW_SECS`], oldest first (the
/// wire's `end` is exclusive, so adjacent windows share no hour).
pub fn panel_windows(start_secs: i64, end_secs: i64) -> Vec<(i64, i64)> {
    (start_secs..end_secs)
        .step_by(PANEL_MAX_WINDOW_SECS as usize)
        .map(|s| (s, (s + PANEL_MAX_WINDOW_SECS).min(end_secs)))
        .collect()
}

/// Fetch one asset's panel window and decode it.
pub fn fetch_panel(
    api_key: &str,
    base: &str,
    exchange: &str,
    asset: &str,
    start_secs: i64,
    end_secs: i64,
) -> Result<PanelRows, CollectError> {
    let url = panel_url(base, exchange, asset, start_secs, end_secs);
    let headers = [(API_KEY_HEADER, api_key), ("Accept", "application/json")];
    let opts = crate::http::GetOptions { headers: &headers, ..Default::default() };
    let body = crate::http::get_to_string(&url, &opts, CTX)?;
    panel_rows(&body, &url)
}

/// The panel's `rows` that the series `(venue, series)` (its STORE symbol, [`crate::vikedata::store_symbol`]) does not hold yet:
/// an hour that already holds open interest (an earlier, overlapping panel window) has its one value and is dropped.
/// Returns the rows to append and how many were dropped.
pub fn panel_rows_unheld<H: vike_data::HistoryStore + ?Sized>(
    hist: &H,
    venue: vike_model::SeriesOrigin,
    series: &str,
    mut rows: Vec<PerpMetric>,
) -> Result<(Vec<PerpMetric>, usize), vike_data::HistoryStoreError> {
    let (Some(first), Some(last)) =
        (rows.iter().map(|r| r.ts).min(), rows.iter().map(|r| r.ts).max())
    else {
        return Ok((rows, 0));
    };
    let span = vike_data::TimestampRange { start: Some(first), end: Some(last) };
    let held: std::collections::HashSet<i64> = hist
        .scan_perp_metrics(venue, series, span)?
        .iter()
        .filter(|r| r.open_interest.is_some())
        .map(|r| r.ts)
        .collect();
    let before = rows.len();
    rows.retain(|r| !held.contains(&r.ts));
    let dropped = before - rows.len();
    Ok((rows, dropped))
}

/// The commit key one `(exchange, asset, window)` panel ingest writes under.
///
/// ⚠ `asset` is the data.vike.io COIN the window was fetched for (`BTC`), not the series' store symbol
/// ([`crate::vikedata::store_symbol`]): a key is kept per series, so the coin cannot collide with another instrument's, and
/// the panel series decision 0290 renamed (`BTC` → `BTCUSDC.P`) kept their keys, so a window run again before the
/// rename stays a no-op after it.
///
/// ⚠ A DIFFERENT prefix from the funding-rate collector's key on purpose — the two are different
/// producers of the same kind, and the module doc above says why one store must pick one of them.
pub fn panel_commit_key(exchange: &str, asset: &str, start_secs: i64, end_secs: i64) -> String {
    format!("perp_panel:{exchange}:{asset}:{start_secs}-{end_secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://data.vike.io/v1/hyperliquid/assets/hourly?symbols=BTC";

    fn body(rows: &str) -> String {
        format!(
            r#"{{"symbols":["BTC"],"tz":"UTC","columns":["ts","symbol","close","open_interest","funding_rate","premium"],"rows":[{rows}]}}"#
        )
    }

    /// **A row is the hour in ms and its open interest, and nothing else**: the panel's `premium` and
    /// `funding_rate` cells are the venue funding collector's fields (decision 0328).
    #[test]
    fn a_row_decodes_to_ms_with_oi_alone() {
        let got = panel_rows(&body(r#"[1775538000,"BTC",68628.0,27788.4,2.4e-06,-0.0005]"#), URL)
            .unwrap();
        assert_eq!(
            got.rows,
            vec![PerpMetric {
                ts: 1_775_538_000_000,
                open_interest: Some(27_788.4),
                ..PerpMetric::default()
            }]
        );
        assert_eq!(got.skipped_null_open_interest, 0);
    }

    #[test]
    fn a_null_oi_skips_the_row_and_a_null_premium_does_not() {
        let got = panel_rows(
            &body(
                r#"[1775538000,"BTC",68628.0,null,2.4e-06,-0.0005],
                   [1775541600,"BTC",68542.0,27873.4,null,null]"#,
            ),
            URL,
        )
        .unwrap();
        assert_eq!(got.rows.len(), 1, "the null-OI row is skipped, not zeroed");
        assert_eq!(got.rows[0].open_interest, Some(27_873.4));
        assert_eq!(got.rows[0].premium, None, "the panel writes no premium");
        assert_eq!(got.skipped_null_open_interest, 1);
    }

    /// **The panel writes none of the hours the series holds**: hours 0..5 asked, hours 1 and 3 held by earlier
    /// panel windows, so hours 0, 2 and 4 are kept; a series holding nothing keeps every row.
    #[test]
    fn the_panel_skips_held_hours() {
        use vike_data::HistoryStore;

        const H: i64 = 3_600_000;
        let t0 = 1_775_538_000_000;
        let dir = tempfile::tempdir().expect("a temporary directory");
        let store = vike_store::HistoryStoreDataFusion::open(dir.path()).expect("the store opens");
        let venue =
            vike_data::series_origin(vike_model::StoreKindId::PerpMetrics, "hyperliquid").unwrap();
        let row = |ts| PerpMetric { ts, open_interest: Some(1.0), ..PerpMetric::default() };
        let asked: Vec<PerpMetric> = (0..5).map(|h| row(t0 + h * H)).collect();
        assert_eq!(
            panel_rows_unheld(&store, venue, "BTCUSDC.P", asked.clone()).unwrap(),
            (asked.clone(), 0)
        );
        store
            .append_perp_metrics(venue, "BTCUSDC.P", &[row(t0 + H)], Some("perp_panel:x"))
            .unwrap();
        store
            .append_perp_metrics(venue, "BTCUSDC.P", &[row(t0 + 3 * H)], Some("perp_panel:y"))
            .unwrap();
        let (kept, dropped) = panel_rows_unheld(&store, venue, "BTCUSDC.P", asked).unwrap();
        assert_eq!(kept.iter().map(|r| r.ts).collect::<Vec<_>>(), vec![t0, t0 + 2 * H, t0 + 4 * H]);
        assert_eq!(dropped, 2);
    }

    /// **A panel run for `BTC` lands in the perp's store series `BTCUSDC.P`** (decision 0290), the bin's steps in
    /// its order: the kept row listed as `BTC` names the series, the skip rule reads THAT series and so sees its
    /// held hour 2, and the append writes there. Hours 0..4 fetched: hours 0, 1 and 3 are written, hour 2 keeps
    /// its held value; nothing lands under the bare coin, and a coin no kept row lists has no store symbol.
    #[test]
    fn a_panel_run_for_btc_lands_in_btcusdc_p_and_sees_its_held_hours() {
        use vike_data::HistoryStore;

        const H: i64 = 3_600_000;
        let t0 = 1_775_538_000_000;
        crate::vikedata::hold_btc_perp_kept_row();
        let dir = tempfile::tempdir().expect("a temporary directory");
        let store = vike_store::HistoryStoreDataFusion::open(dir.path()).expect("the store opens");
        let venue =
            vike_data::series_origin(vike_model::StoreKindId::PerpMetrics, "hyperliquid").unwrap();
        let held = PerpMetric { ts: t0 + 2 * H, open_interest: Some(9.0), ..PerpMetric::default() };
        store.append_perp_metrics(venue, "BTCUSDC.P", &[held], Some("perp_panel:x")).unwrap();

        let fetched = panel_rows(
            &body(
                r#"[1775538000,"BTC",1.0,1.0,null,null],[1775541600,"BTC",1.0,2.0,null,null],
                   [1775545200,"BTC",1.0,3.0,null,null],[1775548800,"BTC",1.0,4.0,null,null]"#,
            ),
            URL,
        )
        .unwrap();
        let series = crate::vikedata::store_symbol("hyperliquid", "BTC")
            .expect("the kept row listed as BTC");
        assert_eq!(series, "BTCUSDC.P");
        let (rows, held) = panel_rows_unheld(&store, venue, &series, fetched.rows).unwrap();
        assert_eq!(held, 1, "the held hour");
        let key = panel_commit_key("hyperliquid", "BTC", 1_775_538_000, 1_775_548_800);
        assert_eq!(store.append_perp_metrics(venue, &series, &rows, Some(&key)).unwrap(), 3);

        let read = |symbol: &str| -> Vec<(i64, Option<f64>)> {
            store
                .scan_perp_metrics(venue, symbol, vike_data::TimestampRange::all())
                .unwrap()
                .iter()
                .map(|r| (r.ts, r.open_interest))
                .collect()
        };
        assert_eq!(
            read("BTCUSDC.P"),
            vec![
                (t0, Some(1.0)),
                (t0 + H, Some(2.0)),
                (t0 + 2 * H, Some(9.0)),
                (t0 + 3 * H, Some(4.0))
            ]
        );
        assert_eq!(read("BTC"), vec![], "nothing under the bare coin");
        assert_eq!(crate::vikedata::store_symbol("hyperliquid", "NOSUCHCOIN"), None);
    }

    /// A span wider than [`PANEL_MAX_WINDOW_SECS`] is cut into adjacent windows, the last ending at the span's end;
    /// an empty span asks for nothing.
    #[test]
    fn a_wide_span_is_cut_into_adjacent_windows() {
        let (start, max) = (1_775_520_000, PANEL_MAX_WINDOW_SECS);
        let end = start + 2 * max + 3_600;
        assert_eq!(
            panel_windows(start, end),
            vec![(start, start + max), (start + max, start + 2 * max), (start + 2 * max, end)]
        );
        assert_eq!(panel_windows(start, start + 3_600), vec![(start, start + 3_600)]);
        assert_eq!(panel_windows(start, start), vec![]);
    }

    #[test]
    fn a_drifted_column_list_and_an_off_hour_timestamp_are_both_refused() {
        let drifted = r#"{"columns":["ts","asset","close"],"rows":[]}"#;
        assert!(panel_rows(drifted, URL).is_err(), "a drifted column list must refuse");
        let renamed = r#"{"columns":["ts","asset","close","open_interest","funding_rate","premium"],"rows":[]}"#;
        assert!(panel_rows(renamed, URL).is_err(), "the retired `asset` column name must refuse");
        let off_hour = body(r#"[1775538001,"BTC",68628.0,1.0,2.4e-06,-0.0005]"#);
        assert!(panel_rows(&off_hour, URL).is_err(), "an off-hour ts must refuse");
    }

    #[test]
    fn the_url_and_key_spell_the_window_the_same_way() {
        assert_eq!(
            panel_url(
                "https://data.vike.io/v1/",
                "hyperliquid",
                "BTC",
                1_775_538_000,
                1_775_541_600
            ),
            "https://data.vike.io/v1/hyperliquid/assets/hourly?symbols=BTC\
             &start=2026-04-07T05:00:00Z&end=2026-04-07T06:00:00Z"
        );
        assert_eq!(
            panel_commit_key("hyperliquid", "BTC", 1_775_538_000, 1_775_541_600),
            "perp_panel:hyperliquid:BTC:1775538000-1775541600"
        );
    }
}
