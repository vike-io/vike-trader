//! Historical execution-trade import — the backfill counterpart to the live execution stream's sink
//! in the datahub (unified-journaling #2, Tier-2 feeder 2). Both write the SAME `kind=exec_fill` series, so live
//! and historical fills converge into one queryable log. This module owns the pure venue-export
//! parsers (fixture-tested, no I/O) and [`import_exec_fills`], the store half of the datahub's
//! `ImportExecFills` verb (`vike-trader data history import binance-my-trades --file … --symbol …`; the
//! `exec_trade_backfill` bin it replaced is deleted, 2026-11-28: only the datahub writes the store),
//! idempotent per commit key — the exact ingest-and-commit pattern the `eod`/`pmxt` backfills use.
//!
//! v1 ingests a venue TRADE-HISTORY EXPORT (JSON), which needs no live credentials and is CI-clean.
//! A live signed-REST source (binance `myTrades`, etc.) is an additive follow-up: implement
//! [`ExecutionTradeSource::fetch`] for a venue and register it, reusing the bridge's signer/transport —
//! the parser here already produces the rows either path yields.

use vike_data::{ExecFillRow, HistoryStore};
use vike_model::{SeriesOrigin, Venue};

use crate::error::CollectError;

vike_errors::error_enum! {
    /// A trade-history export the datahub's import refuses, before anything is written.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBackfillExecImport with ids RefusalBackfillExecImportId {
        /// A venue whose trade-history export this build reads none of; `known` is every one it reads.
        VenueUnknown { venue: String, known: String }
            => "backfill.exec_import.venue.unknown":
               "`{venue}` has no trade-history export this datahub reads (it reads {known}). Nothing was written",
        /// A symbol no series can be named by.
        SymbolInvalid { symbol: String }
            => "backfill.exec_import.symbol.invalid":
               "`{symbol}` is no symbol a fill series can be kept under: it is empty or holds a slash, a \
                backslash or a space. Nothing was written",
        /// The export is not the venue's trade-history JSON.
        ExportUnparsable { why: String }
            => "backfill.exec_import.export.unparsable":
               "the export is not a Binance `myTrades` JSON array: {why}. Nothing was written",
    }
}

/// The venues whose trade-history export [`import_exec_fills`] reads: Binance's `myTrades` JSON.
pub const EXPORT_VENUES: &[Venue] = &[Venue::Binance];

/// **Import one venue trade-history export into `kind=exec_fill` for `(venue, symbol)`**, the store half of the
/// datahub's `ImportExecFills` verb: [`parse_binance_my_trades`], then ONE append under the key
/// `import-{venue}-{symbol}-{first}-{last}` (the fill window's first and last `ts`), so importing the same export
/// again is a store no-op. Returns `(rows written, first ts, last ts)`; an export holding no trade writes nothing
/// and answers `(0, None, None)`.
///
/// # Errors
/// [`RefusalBackfillExecImport`] (as [`CollectError::Refused`]) for an unknown venue, a symbol no series can carry, or an
/// export that does not parse; the store's error.
pub fn import_exec_fills(
    store: &dyn HistoryStore,
    venue: &str,
    symbol: &str,
    export: &str,
) -> Result<(usize, Option<i64>, Option<i64>), CollectError> {
    let refused = |refusal: RefusalBackfillExecImport| CollectError::Refused(refusal.carried());
    // The request's word, typed once here: the fills are kept under that venue's own origin.
    let Some(&origin) = EXPORT_VENUES.iter().find(|v| v.word() == venue) else {
        let known = EXPORT_VENUES.iter().map(|v| format!("`{v}`")).collect::<Vec<_>>().join(", ");
        return Err(refused(RefusalBackfillExecImport::VenueUnknown {
            venue: venue.to_string(),
            known,
        }));
    };
    if symbol.is_empty() || symbol.contains(['/', '\\', ' ']) {
        return Err(refused(RefusalBackfillExecImport::SymbolInvalid {
            symbol: symbol.to_string(),
        }));
    }
    let rows = parse_binance_my_trades(export, venue, symbol).map_err(|e| {
        let why = match e {
            CollectError::Fetch(why) => why.to_string(),
            other => other.to_string(),
        };
        refused(RefusalBackfillExecImport::ExportUnparsable { why })
    })?;
    let (Some(first), Some(last)) = (rows.first().map(|r| r.ts), rows.last().map(|r| r.ts)) else {
        return Ok((0, None, None));
    };
    // idempotent per fill window — re-importing the same export is a no-op
    let key = format!("import-{venue}-{symbol}-{first}-{last}");
    let written =
        store.append_exec_fills(SeriesOrigin::venue(origin), symbol, &rows, Some(&key))?;
    Ok((written, Some(first), Some(last)))
}

/// A pluggable execution-trade-history source. One impl per venue (live REST) — the export-file
/// path in the bin uses the parsers directly and needs no source impl.
pub trait ExecutionTradeSource {
    /// Provider name — used as the default store `venue` and in logs.
    fn name(&self) -> &str;
    /// Account fills for `symbol` in `[since_ms, until_ms]`, ts-ascending. Live impls sign + page
    /// the venue REST; the returned rows are the SAME `ExecFillRow`s the export parser produces.
    fn fetch(
        &self,
        symbol: &str,
        since_ms: i64,
        until_ms: i64,
    ) -> Result<Vec<ExecFillRow>, CollectError>;
}

/// Parse a Binance `myTrades` response / export (a JSON array of trade objects) into `ExecFillRow`s
/// for `(venue, symbol)`. Pure — no clock, no network. Unknown/short rows are skipped tolerantly
/// (a malformed row never aborts a bulk import); numeric strings are Binance's wire format.
///
/// Shape (Binance spot `GET /api/v3/myTrades`): `[{ "id": u64, "orderId": u64, "price": "…",
/// "qty": "…", "commission": "…", "time": ms, "isBuyer": bool, … }]`. `side` = +1 buyer / -1 seller;
/// `commission` is a positive cost (Binance reports the charged commission).
///
/// ⚠ **Two ids, two columns.** `orderId` is the VENUE's order id and lands in
/// `ExecFillRow::venue_order_id`; `order_client_id` holds OUR id only when the export carries a
/// `clientOrderId` (`myTrades` does not), and is EMPTY otherwise — it is never filled with the
/// venue's id. `account` is `None`: the export names none and this parser takes none.
pub fn parse_binance_my_trades(
    json: &str,
    venue: &str,
    symbol: &str,
) -> Result<Vec<ExecFillRow>, CollectError> {
    let v: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| CollectError::Fetch(format!("myTrades json: {e}").into()))?;
    let arr = v.as_array().ok_or_else(|| CollectError::Fetch("myTrades: not an array".into()))?;
    let mut rows = Vec::with_capacity(arr.len());
    for t in arr {
        // required fields; skip a row missing any (tolerant bulk import)
        let (Some(id), Some(px), Some(qty), Some(time)) = (
            t.get("id").and_then(trade_id_str),
            t.get("price").and_then(number_str),
            t.get("qty").and_then(number_str),
            t.get("time").and_then(serde_json::Value::as_i64),
        ) else {
            continue;
        };
        let is_buyer = t.get("isBuyer").and_then(serde_json::Value::as_bool).unwrap_or(true);
        // "isMaker" is present on the real myTrades shape; absent (e.g. a minimal export) → not
        // surfaced, so liquidity_side stays "" rather than guessing.
        let liquidity_side = match t.get("isMaker").and_then(serde_json::Value::as_bool) {
            Some(true) => "maker",
            Some(false) => "taker",
            None => "",
        };
        rows.push(ExecFillRow {
            ts: time,
            trade_id: id,
            // OUR order client id ONLY when the export carries one (`clientOrderId`, which a
            // hand-built export may hold and `myTrades` does not); otherwise EMPTY. The venue's
            // own `orderId` is not ours and goes to `venue_order_id` — written here it would never
            // join an `execution_order` row and would read as an order this platform placed.
            order_client_id: t.get("clientOrderId").and_then(trade_id_str).unwrap_or_default(),
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            side: if is_buyer { 1 } else { -1 },
            qty,
            px,
            commission: t.get("commission").and_then(number_str).unwrap_or(0.0),
            // the venue trade-history export has no mark price field — not surfaced by this source.
            mark_price: None,
            liquidity_side: liquidity_side.to_string(),
            commission_asset: t
                .get("commissionAsset")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            venue_order_id: t.get("orderId").and_then(trade_id_str),
            // The export names no account, and this parser takes none: `None` is the column's
            // own "not known" rather than a guessed label.
            account: None,
            // Neither does it state a hedge leg, and a trade export carries no later correction.
            position_side: None,
            corrects_trade_id: None,
            correction_seq: None,
            // an export names no strategy of ours
            mount_id: None,
            received_ms: None,
            ownership: None,
            journal_sequence: None,
            journal_generation: None,
            quote_currency: None,
            account_per_quote: None,
        });
    }
    rows.sort_by_key(|r| r.ts);
    Ok(rows)
}

/// A Binance numeric field is a quoted string ("64000.0"); also accept a bare number.
fn number_str(v: &serde_json::Value) -> Option<f64> {
    v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64())
}

/// A Binance id is an integer; render it to the `String` `ExecFillRow` carries.
///
/// An EMPTY rendered id is `None`, not `Some("")`. `ExecFillRow::trade_id` stays a `String` (the
/// stored schema must keep reading Parquet written before `vike_model::events::TradeId` existed), so
/// this is the WRITE-side door: a row whose `id` is `""` would persist an id that can never dedup,
/// and that `TradeId` refuses the moment the row is turned back into a `FillEvent`. Refusing it
/// here means it is never written.
/// For the required `id` field the caller's `let else` skips the whole row — the same tolerant
/// treatment a row missing `id` already gets; for the optional `orderId` it is indistinguishable
/// from absent, which is what `unwrap_or_default()` already assumed.
fn trade_id_str(v: &serde_json::Value) -> Option<String> {
    v.as_u64()
        .map(|n| n.to_string())
        .or_else(|| v.as_str().map(str::to_string))
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"[
        {"symbol":"BTCUSDT","id":28457,"orderId":100234,"price":"64000.0","qty":"0.5",
         "commission":"0.001","commissionAsset":"BNB","time":1499865549590,"isBuyer":true,"isMaker":false},
        {"symbol":"BTCUSDT","id":28458,"orderId":100235,"price":"64100.0","qty":"0.25",
         "commission":"0.0005","commissionAsset":"BNB","time":1499865549000,"isBuyer":false,"isMaker":true},
        {"garbage":"missing fields"}
    ]"#;

    #[test]
    fn parses_and_sorts_binance_my_trades_skipping_malformed() {
        let rows = parse_binance_my_trades(SAMPLE, "binance", "BTCUSDT").unwrap();
        assert_eq!(rows.len(), 2, "the malformed row is skipped, the two valid ones kept");
        // sorted ascending by ts → the seller (earlier time) is first
        assert_eq!(rows[0].trade_id, "28458");
        assert_eq!(rows[0].side, -1, "isBuyer:false → sell");
        assert_eq!(rows[0].ts, 1499865549000);
        assert_eq!(rows[0].liquidity_side, "maker", "isMaker:true → maker");
        assert_eq!(rows[0].commission_asset, "BNB");
        assert_eq!(rows[1].trade_id, "28457");
        assert_eq!(rows[1].side, 1);
        assert!((rows[1].px - 64000.0).abs() < 1e-9);
        assert!((rows[1].qty - 0.5).abs() < 1e-9);
        // the venue's `orderId` is the VENUE order id, never our order client id
        assert_eq!(rows[1].order_client_id, "", "myTrades carries no clientOrderId");
        assert_eq!(rows[1].venue_order_id.as_deref(), Some("100234"));
        assert_eq!(rows[1].account, None, "the export names no account");
        assert_eq!(rows[1].venue, "binance");
        assert_eq!(rows[1].liquidity_side, "taker", "isMaker:false → taker");
        assert_eq!(rows[1].commission_asset, "BNB");
    }

    #[test]
    fn missing_is_maker_and_commission_asset_default_to_empty() {
        // A minimal export lacking "isMaker"/"commissionAsset" must not guess — both default to "".
        let sample = r#"[{"id":1,"orderId":2,"price":"1.0","qty":"1.0","commission":"0.0",
            "time":1000,"isBuyer":true}]"#;
        let rows = parse_binance_my_trades(sample, "binance", "BTCUSDT").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].liquidity_side, "");
        assert_eq!(rows[0].commission_asset, "");
    }

    /// An EXPORT row whose `id` renders empty is skipped exactly like a row missing `id`: the
    /// stored `trade_id` is the fill dedup key, and a persisted `""` can never dedup (it is what
    /// `vike_model::events::TradeId` exists to forbid). The good row in the same array survives —
    /// one unusable row must never abort a bulk import.
    #[test]
    fn an_empty_trade_id_row_is_skipped_and_does_not_abort_the_import() {
        let sample = r#"[
            {"id":"","orderId":2,"price":"1.0","qty":"1.0","commission":"0.0","time":1000,"isBuyer":true},
            {"id":7,"orderId":"","price":"2.0","qty":"1.0","commission":"0.0","time":2000,"isBuyer":true}
        ]"#;
        let rows = parse_binance_my_trades(sample, "binance", "BTCUSDT").unwrap();
        assert_eq!(rows.len(), 1, "the empty-id row is skipped, the valid one kept");
        assert_eq!(rows[0].trade_id, "7");
        // an empty OPTIONAL `orderId` is indistinguishable from absent — no venue order id
        assert_eq!(rows[0].order_client_id, "");
        assert_eq!(rows[0].venue_order_id, None);
    }

    /// An export that DOES carry our `clientOrderId` keeps it in `order_client_id`, beside the
    /// venue's `orderId` in `venue_order_id` — both ids, each in its own column.
    #[test]
    fn an_order_client_id_in_the_export_is_kept_beside_the_venue_order_id() {
        let sample = r#"[{"id":1,"orderId":2,"clientOrderId":"vk-abc","price":"1.0","qty":"1.0",
            "commission":"0.0","time":1000,"isBuyer":true}]"#;
        let rows = parse_binance_my_trades(sample, "binance", "BTCUSDT").unwrap();
        assert_eq!(rows[0].order_client_id, "vk-abc");
        assert_eq!(rows[0].venue_order_id.as_deref(), Some("2"));
    }

    #[test]
    fn non_array_is_an_error_empty_array_is_empty() {
        assert!(parse_binance_my_trades("{}", "binance", "BTCUSDT").is_err());
        assert!(parse_binance_my_trades("[]", "binance", "BTCUSDT").unwrap().is_empty());
    }
    /// The datahub's import writes the export's fills once, under the fill window's key, so importing it again is a
    /// no-op; an export with no trade writes nothing; an unknown venue, a symbol no series can carry and a body that
    /// is no `myTrades` array are refused, typed, and write nothing.
    #[test]
    fn an_export_is_imported_once_and_every_refusal_writes_nothing() {
        use vike_utility::errors::Declared;
        let (_dir, store) = crate::test_support::store();
        let first = import_exec_fills(&store, "binance", "BTCUSDT", SAMPLE).unwrap();
        assert_eq!(first, (2, Some(1499865549000), Some(1499865549590)));
        let again = import_exec_fills(&store, "binance", "BTCUSDT", SAMPLE).unwrap();
        assert_eq!(again.0, 0, "the same export again is a store no-op");
        assert_eq!(import_exec_fills(&store, "binance", "BTCUSDT", "[]").unwrap(), (0, None, None));
        let id = |e: CollectError| e.carried().declared_id().map(str::to_string);
        let cases = [
            ("bybit", "BTCUSDT", SAMPLE, "backfill.exec_import.venue.unknown"),
            ("binance", "", SAMPLE, "backfill.exec_import.symbol.invalid"),
            ("binance", "BTC/USDT", SAMPLE, "backfill.exec_import.symbol.invalid"),
            ("binance", "ETHUSDT", "{}", "backfill.exec_import.export.unparsable"),
        ];
        for (venue, symbol, export, want) in cases {
            let refused = import_exec_fills(&store, venue, symbol, export).expect_err(want);
            assert_eq!(id(refused).as_deref(), Some(want), "{venue}/{symbol}");
        }
        assert!(
            store
                .scan_exec_fills(SeriesOrigin::venue(Venue::Binance), "ETHUSDT")
                .map_or(true, |rows| rows.is_empty()),
            "nothing was written"
        );
    }
}
