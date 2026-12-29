//! Event, report, quote and bar builders.

use vike_execution::QuoteUpdate;
use vike_marketdata::{Bar, TickQuote};
use vike_model::FillReport;
use vike_model::events::{Event, FillEvent, LiquiditySide, TradeId};
use vike_order_sessions::test_support::key;

/// A bare external fill on the sim venue (empty order client id) — the journaled `Ingest::Event` that folds
/// into position/pnl and the `seen_trade_ids` dedup set without any client involvement, so replay
/// reproduces it exactly.
///
/// DEFAULTS: venue `"sim"`, symbol `"BTCUSDT"`, `side 1` (a buy), no commission, `"taker"`,
/// `ts 1`, `mark_price: Some(px)`, position side `"BOTH"`. No mark reaches the account from a fill
/// (fills carry none into the account), so `margin_call_journal.rs` lets a CLOSED BAR set the mark
/// its margin sweep values against. A test that reads the mark, the timestamp or the trade-id bytes
/// builds its fill itself (`mark_slot_semantics.rs`'s and `runtime_smoke/mod.rs`'s carry no mark).
pub(crate) fn sim_bare_fill(tid: &str, qty: f64, px: f64) -> Event {
    sim_bare_fill_on("BTCUSDT", tid, qty, px)
}

/// [`sim_bare_fill`] on `symbol` — an admitted symbol other than the mounted one.
///
/// DEFAULTS: those of [`sim_bare_fill`], with the symbol a caller names.
pub(crate) fn sim_bare_fill_on(symbol: &str, tid: &str, qty: f64, px: f64) -> Event {
    Event::Fill(FillEvent {
        // `&str`: restart_restore's watchdog-replay test mints `w{i}` per iteration, so this cannot be
        // `&'static`. A literal id builds the same `TradeId` value through either constructor.
        trade_id: TradeId::new(tid).expect("test trade ids are non-empty"),
        order_client_id: Default::default(),
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(px),
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// A `venue` BTCUSDT fill report local state has never folded (its trade id is new), echoing `order_client_id` as
/// the order client id. The order client id is the subject, so it is a parameter rather than a default.
///
/// DEFAULTS: the venue order id is the trade id, `side 1`, at 100.0, no commission in `"USDT"`,
/// taker, `ts 5`.
pub(crate) fn fill_report_echoing(
    venue: &str,
    trade_id: &'static str,
    order_client_id: &str,
    qty: f64,
) -> FillReport {
    FillReport {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        symbol: "BTCUSDT".into(),
        trade_id: trade_id.into(),
        venue_order_id: trade_id.into(),
        order_client_id: Some(key(order_client_id)),
        side: 1,
        last_qty: qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 5,
    }
}

/// A sim/BTCUSDT quote whose bid and ask are both `px`, at `ts`.
///
/// DEFAULTS: `local_timestamp` equals `ts`, both sizes are `1.0`, and the tick carries the symbol
/// `"BTCUSDT"`. A test that reads a size or quotes a spread builds its quote itself.
pub(crate) fn sim_quote(px: f64, ts: i64) -> QuoteUpdate {
    QuoteUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: ts,
            bid: px,
            ask: px,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: "BTCUSDT".into(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }
}

/// A binance/BTCUSDT quote at `ts`, 100.0 bid over 100.2 ask.
///
/// DEFAULTS: `local_timestamp` is `0` ("not stamped"), both sizes are `1.0`, and the tick's own `symbol`
/// is EMPTY (the update carries it). [`sim_quote`] is a different shape (sim venue, `bid == ask`,
/// stamped). A test that reads a size or the tick's symbol builds its quote itself.
pub(crate) fn binance_quote(ts: i64) -> QuoteUpdate {
    QuoteUpdate {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 100.0,
            ask: 100.2,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }
}

/// A BTCUSDT quote tick at `ts`, 99 bid over 101 ask.
///
/// DEFAULTS: `local_timestamp` is `0` ("not stamped"), both sizes are `1.0`, symbol `"BTCUSDT"`.
pub(crate) fn quote_tick(ts: i64) -> TickQuote {
    TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid: 99.0,
        ask: 101.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    }
}

/// A symbol-less OHLC bar at `ts` — the five-argument shape `vike_marketdata::test_support`'s module
/// doc lists as having no builder there.
///
/// DEFAULTS: `volume` is `1.0`, and `funding`, `bid`, `ask` and `symbol` are all `None` (the shape a
/// feed hands the engine before dispatch stamps a symbol). A flat bar of volume `1.0` is
/// `vike_marketdata::test_support::flat_bar_unit_volume`; a bar that carries a symbol is built by
/// hand.
pub(crate) fn ohlc_bar(ts: i64, open: f64, high: f64, low: f64, close: f64) -> Bar {
    Bar { timestamp: ts, open, high, low, close, volume: 1.0, symbol: None }
}
