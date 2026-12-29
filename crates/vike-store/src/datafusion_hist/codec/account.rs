//! Account codecs: execution fills and orders, realized perp funding, and a live mount's published forecasts.

use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef};
use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::arrow::record_batch::RecordBatch;

use vike_data::funding_log::ExecutionHistoryFundingRow;
use vike_data::store::hist::HistoryStoreError;
use vike_data::{ExecFillRow, ExecForecastRow, ExecOrderRow};

use super::{
    SeriesCodec, f64_col, gather_f64, gather_i64, gather_opt_f64, gather_opt_i64, gather_opt_str,
    gather_opt_string, gather_str, i64_col, opt_f64_col, opt_i64_col, opt_str_col,
    opt_str_nullable_col, str_values, str_values_required,
};

// ---- execution trade-log (kind=exec_fill / kind=execution_order) -----------------------------------
// The ACCOUNT fill/order series (Tier-2) — DISTINCT kinds from the market `kind=trade` series so
// account fills never collide with a symbol's public prints. Row types live in `vike_data::exec_log`
// (always compiled, model-only); the codecs sit here because `SeriesCodec` is module-private.
//
// Unlike the equity/quote/trade codecs (which strip venue/symbol and re-inject one of them from the
// scan's `ctx`), these rows carry BOTH `venue` and `symbol` as fields — a single `ctx: &str` can't
// re-inject two values — so every field is stored as a real column and `decode` ignores `ctx`
// (exactly like `BarCodec`/`BookCodec`). This also makes the `compact_roundtrip` re-encode (which
// passes `ctx=""`) preserve venue/symbol verbatim.

series_codec! {
    Codec = ExecFillCodec,
    Row = ExecFillRow,
    rows = rows,
    schema_fn = exec_fill_schema,
    columns_fn = exec_fill_columns,
    decode_fn = exec_fills_from_batch,
    fields {
        ts: i64 = |&i| rows[i].ts,
        trade_id: str = |&i| rows[i].trade_id.as_str(),
        client_order_id: str = |&i| rows[i].order_client_id.as_str(),
        venue: str = |&i| rows[i].venue.as_str(),
        symbol: str = |&i| rows[i].symbol.as_str(),
        side: i64 = |&i| rows[i].side as i64,
        qty: f64 = |&i| rows[i].qty,
        px: f64 = |&i| rows[i].px,
        commission: f64 = |&i| rows[i].commission,
        // additive: appended LAST + nullable so old parts (lacking it) still decode, exactly like
        // quote/trade's `local_ts` (the `f64_add` flavor reads through `opt_f64_col`, not `f64_col`).
        // Perp venues (bybit/okx) surface it at fill time; not every venue does.
        mark_price: f64_add = |&i| rows[i].mark_price,
        // additive, appended AFTER mark_price (MM fill-rate/adverse-selection analytics): "maker" |
        // "taker" | "" (not surfaced). `str_add` reads through `opt_str_col`, so parts written before
        // this column existed decode with `""` per row.
        liquidity_side: str_add = |&i| rows[i].liquidity_side.as_str(),
        // additive, appended LAST: commission currency of `commission` (e.g. "USDT", "BNB"); "" if not
        // surfaced. Same `str_add`/`opt_str_col` schema-tolerance contract as `liquidity_side`.
        commission_asset: str_add = |&i| rows[i].commission_asset.as_str(),
        // additive, appended AFTER commission_asset: the VENUE's order id, kept apart from
        // `order_client_id` so an import never writes a venue id where ours belongs. `str_add_null`:
        // a NULL cell is "not known" (distinct from a present id), and a part written before this
        // column existed decodes to `None` (`opt_str_nullable_col`).
        venue_order_id: str_add_null = |&i| rows[i].venue_order_id.clone(),
        // additive, appended LAST: the account label the fill was booked on, `None` when the writer
        // did not know it. Same `str_add_null` old-part contract as `venue_order_id`.
        account: str_add_null = |&i| rows[i].account.clone(),
        // additive, appended LAST: a hedge fill's leg, and a commission correction row's two columns
        // (`ExecFillRow::commission_correction_row`). NULL on a one-way fill; a part written before them
        // decodes to `None`, which a reader takes as the one-way fill it always took it for.
        position_side: str_add_null = |&i| rows[i].position_side.clone(),
        corrects_trade_id: str_add_null = |&i| rows[i].corrects_trade_id.clone(),
        correction_seq: i64_add_null = |&i| rows[i].correction_seq,
        // additive, appended LAST: the mount that minted the fill's order, `None` for an operator's order
        // or when the writer did not know it. Same `str_add_null` old-part contract as `venue_order_id`.
        mount_id: str_add_null = |&i| rows[i].mount_id.clone(),
        // additive, appended LAST: when a commission correction row's event was RECEIVED (its `ts` is its
        // fill's), NULL on a fill. Same `i64_add_null` old-part contract as `correction_seq`.
        received_ms: i64_add_null = |&i| rows[i].received_ms,
        // additive, appended LAST: `ours` / `foreign` as the execution stream stated it, NULL on a row written
        // before the stream. Same `str_add_null` old-part contract as `venue_order_id`.
        ownership: str_add_null = |&i| rows[i].ownership.clone(),
        // additive, appended LAST: the stream report's journal sequence and its journal's generation (`ExecOrderCodec`'s
        // twins), where the fill falls against a position snapshot. NULL on a row written before the stream.
        journal_sequence: i64_add_null = |&i| rows[i].journal_sequence,
        journal_generation: i64_add_null = |&i| rows[i].journal_generation,
        // additive, appended LAST: the fill's quote currency and the rate the engine booked it at (decision 0243
        // item 6), NULL on every other fill. Same old-part contracts as `venue_order_id` and `mark_price`.
        quote_currency: str_add_null = |&i| rows[i].quote_currency.clone(),
        account_per_quote: f64_add = |&i| rows[i].account_per_quote,
    },
    decode_row = |i| ExecFillRow {
        ts: ts.value(i),
        trade_id: std::mem::take(&mut trade_id[i]),
        order_client_id: std::mem::take(&mut client_order_id[i]),
        venue: std::mem::take(&mut venue[i]),
        symbol: std::mem::take(&mut symbol[i]),
        side: side.value(i) as i32,
        qty: qty.value(i),
        px: px.value(i),
        commission: commission.value(i),
        // absent in pre-mark_price parts → None
        mark_price: mark_price.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
        // absent in pre-liquidity_side/commission_asset parts → ""
        liquidity_side: liquidity_side
            .as_mut()
            .map(|v| std::mem::take(&mut v[i]))
            .unwrap_or_default(),
        commission_asset: commission_asset
            .as_mut()
            .map(|v| std::mem::take(&mut v[i]))
            .unwrap_or_default(),
        // absent in parts written before these columns, or a NULL cell → None
        venue_order_id: venue_order_id.as_ref().and_then(|c| c[i].clone()),
        account: account.as_ref().and_then(|c| c[i].clone()),
        position_side: position_side.as_ref().and_then(|c| c[i].clone()),
        corrects_trade_id: corrects_trade_id.as_ref().and_then(|c| c[i].clone()),
        correction_seq: correction_seq.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
        mount_id: mount_id.as_ref().and_then(|c| c[i].clone()),
        received_ms: received_ms.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
        ownership: ownership.as_ref().and_then(|c| c[i].clone()),
        journal_sequence: journal_sequence.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
        journal_generation: journal_generation.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
        quote_currency: quote_currency.as_ref().and_then(|c| c[i].clone()),
        account_per_quote: account_per_quote.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
    },
    sort_key = |row| (row.ts, 0),
}

series_codec! {
    Codec = ExecOrderCodec,
    Row = ExecOrderRow,
    rows = rows,
    schema_fn = exec_order_schema,
    columns_fn = exec_order_columns,
    decode_fn = exec_orders_from_batch,
    fields {
        ts: i64 = |&i| rows[i].ts,
        client_order_id: str = |&i| rows[i].order_client_id.as_str(),
        venue: str = |&i| rows[i].venue.as_str(),
        symbol: str = |&i| rows[i].symbol.as_str(),
        side: i64 = |&i| rows[i].side as i64,
        qty: f64 = |&i| rows[i].qty,
        order_type: str = |&i| rows[i].order_type.as_str(),
        status: str = |&i| rows[i].status.as_str(),
        price: f64_null = |&i| rows[i].price,
        trigger_price: f64_null = |&i| rows[i].trigger_price,
        venue_order_id: str_null = |&i| rows[i].venue_order_id.as_deref(),
        filled_qty: f64 = |&i| rows[i].filled_qty,
        avg_fill_px: f64 = |&i| rows[i].avg_fill_px,
        // additive, appended LAST: the account label the order was routed to (`ExecFillCodec`'s
        // `account` contract — `str_add_null`, an old part decodes to `None`).
        account: str_add_null = |&i| rows[i].account.clone(),
        // additive, appended LAST: the mount that minted the order (`ExecFillCodec`'s `mount_id` contract).
        mount_id: str_add_null = |&i| rows[i].mount_id.clone(),
        // additive, appended LAST: `ExecFillCodec`'s `ownership`, and the report's journal sequence, the total order
        // of one order's stream rows (`i64_add_null`, NULL on a row written before the stream).
        ownership: str_add_null = |&i| rows[i].ownership.clone(),
        journal_sequence: i64_add_null = |&i| rows[i].journal_sequence,
        // additive, appended LAST: which journal the sequence counts in (the datahub's first-contact order), so one
        // order's rows stay ordered across a journal moved aside. NULL on a row written before the stream.
        journal_generation: i64_add_null = |&i| rows[i].journal_generation,
        // additive, appended LAST: why the order ended this way, as the stream's report stated it (a deny's, a
        // reject's, a cancel the core made up). Same `str_add_null` old-part contract as `account`.
        reason: str_add_null = |&i| rows[i].reason.clone(),
        // additive, appended LAST: a cancel's cause, its `CancelCause` code (SPEC_NO_TEXT §1, K1), NULL on every other
        // row. Same `i64_add_null` old-part contract as `journal_sequence`.
        cancel_cause: i64_add_null = |&i| rows[i].cancel_cause.map(i64::from),
        // additive, appended LAST: the refusal as the stream's report carried it (decision 0319), its `ErrorCode`'s JSON
        // (`{"id":…,"params":[…]}`, SPEC_NO_TEXT Q3), NULL on a row that carried none. Same `str_add_null` old-part
        // contract as `account`.
        error: str_add_null = |&i| rows[i].error.as_ref().and_then(|e| serde_json::to_string(&vike_errors::code_serde::Bare(e)).ok()),
    },
    decode_row = |i| ExecOrderRow {
        ts: ts.value(i),
        order_client_id: std::mem::take(&mut client_order_id[i]),
        venue: std::mem::take(&mut venue[i]),
        symbol: std::mem::take(&mut symbol[i]),
        side: side.value(i) as i32,
        qty: qty.value(i),
        order_type: std::mem::take(&mut order_type[i]),
        status: std::mem::take(&mut status[i]),
        price: (!price.is_null(i)).then(|| price.value(i)),
        trigger_price: (!trigger_price.is_null(i)).then(|| trigger_price.value(i)),
        venue_order_id: venue_order_id[i].take(),
        filled_qty: filled_qty.value(i),
        avg_fill_px: avg_fill_px.value(i),
        // absent in parts written before these columns, or a NULL cell → None
        account: account.as_ref().and_then(|c| c[i].clone()),
        mount_id: mount_id.as_ref().and_then(|c| c[i].clone()),
        ownership: ownership.as_ref().and_then(|c| c[i].clone()),
        journal_sequence: journal_sequence.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
        journal_generation: journal_generation.and_then(|c| (!c.is_null(i)).then(|| c.value(i))),
        reason: reason.as_ref().and_then(|c| c[i].clone()),
        // a code past `u8` is no code any build wrote: read as no cause
        cancel_cause: cancel_cause
            .and_then(|c| (!c.is_null(i)).then(|| c.value(i)))
            .and_then(|code| u8::try_from(code).ok()),
        // a cell this build cannot read (a newer writer's) is no error, as `vike_errors::error_or_none` reads one
        error: error.as_ref().and_then(|c| c[i].as_deref()).and_then(|json| serde_json::from_str::<vike_errors::code_serde::Bare<_>>(json).ok()).map(|code| code.0),
    },
    sort_key = |row| (row.ts, 0),
}

// ---- realized perp funding (kind=exec_funding) -------------------------------------------------
// The ACCOUNT realized-funding series (Tier-2) — a DISTINCT kind from the market `kind=trade` series
// so account funding never collides with a symbol's public prints. Row type lives in
// `vike_data::funding_log` (always compiled, model-only); the codec sits here because `SeriesCodec` is
// module-private. Identity `(venue, symbol=<coin>)` is the partition path only — every field
// (`ts`/`account`/`usdc`/`szi`/`funding_rate`/`hash`) is intrinsic to the row, so `decode` ignores
// `ctx` (exactly like `BarCodec`/`ExecFillCodec`), and the `compact_roundtrip` re-encode (which
// passes `ctx=""`) preserves every column verbatim.
//
// ⚠ `account` is a STORED COLUMN rather than a partition level, per `docs/decisions/0080-the-account-funding-kind-takes-the-qualified-name.md` — the
// partition is `(venue, coin)` and the commit key carries `{account}`, so without this column two
// accounts' payments for one coin were indistinguishable once written (`hash` is the venue
// TRANSACTION hash and names no account). It is added with NO schema-version metadata deliberately:
// that record MEASURED zero partitions of this kind (under its old name `funding`) in every store root, so there are no v0 parts
// to read tolerantly. If that measurement is ever falsified, this becomes a schema revision and
// needs the `meta = (…)` treatment `ChainCodec` carries.

series_codec! {
    Codec = FundingCodec,
    Row = ExecutionHistoryFundingRow,
    rows = rows,
    schema_fn = funding_schema,
    columns_fn = funding_columns,
    decode_fn = funding_from_batch,
    fields {
        ts: i64 = |&i| rows[i].ts,
        account: str = |&i| rows[i].account.as_str(),
        usdc: f64 = |&i| rows[i].usdc,
        szi: f64 = |&i| rows[i].szi,
        funding_rate: f64 = |&i| rows[i].funding_rate,
        hash: str = |&i| rows[i].hash.as_str(),
    },
    decode_row = |i| ExecutionHistoryFundingRow {
        ts: ts.value(i),
        account: std::mem::take(&mut account[i]),
        usdc: usdc.value(i),
        szi: szi.value(i),
        funding_rate: funding_rate.value(i),
        hash: std::mem::take(&mut hash[i]),
    },
    sort_key = |row| (row.ts, 0),
}

// ---- a live mount's published forecasts (kind=exec_forecast, book W35) ----------------------------------
// The account-plane series `vike_datahub::execution_stream` writes from the stream's `Forecast` records. Identity
// `(venue, symbol)` is the partition path only; every field is intrinsic to the row (`mount_id` tells two
// mounts apart), so `decode` ignores `ctx` and the `compact_roundtrip` re-encode keeps every column.
// `confidence` is `f64_null`: always PRESENT, NULL where the strategy stated none. A new kind, so no part older
// than these columns exists to read tolerantly.

series_codec! {
    Codec = ForecastCodec,
    Row = ExecForecastRow,
    rows = rows,
    schema_fn = forecast_schema,
    columns_fn = forecast_columns,
    decode_fn = forecasts_from_batch,
    fields {
        ts: i64 = |&i| rows[i].ts,
        mount_id: str = |&i| rows[i].mount_id.as_str(),
        value: f64 = |&i| rows[i].value,
        horizon_ms: i64 = |&i| rows[i].horizon_ms,
        confidence: f64_null = |&i| rows[i].confidence,
    },
    decode_row = |i| ExecForecastRow {
        ts: ts.value(i),
        mount_id: std::mem::take(&mut mount_id[i]),
        value: value.value(i),
        horizon_ms: horizon_ms.value(i),
        confidence: (!confidence.is_null(i)).then(|| confidence.value(i)),
    },
    sort_key = |row| (row.ts, 0),
}
