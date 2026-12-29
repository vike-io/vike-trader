//! Golden field-for-field mapping of Aster user-data frames → Event. Frames are Binance-shaped
//! (Aster clones the schema); values below mirror the Aster futures-v3 / spot-v3 doc examples.
use serde_json::json;
use vike_aster::execution::event_mapper::perp::map_aster_perp;
use vike_aster::execution::event_mapper::spot::map_aster_private;
use vike_binance::family::execution::event_mapper::spot::map_execution_report;
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::test_support::table;

/// `event` as JSON, its order's key written as its text in the test table.
fn json_of(event: &Event) -> serde_json::Value {
    with_order_table(&table(), || serde_json::to_value(event)).unwrap()
}

#[test]
fn spot_execution_report_new_maps_to_order_accepted() {
    let frame = json!({
        "e": "executionReport", "s": "BTCUSDT", "c": "c-1", "S": "BUY",
        "x": "NEW", "X": "NEW", "i": 42, "T": 1_700_000_000_000_i64
    });
    let evs = map_execution_report(&frame, vike_model::Venue::Aster, "BTCUSDT", None, &table());
    assert_eq!(evs.len(), 1);
    // matches Event::OrderAccepted { order_client_id: "c-1", venue_order_id: Some("42"), .. }
    let v = json_of(&evs[0]);
    assert_eq!(v["type"], "OrderAccepted");
    assert_eq!(v["order_client_id"], "c-1");
}

#[test]
fn spot_execution_report_trade_dual_publishes_fill_and_wrap() {
    let frame = json!({
        "e": "executionReport", "s": "BTCUSDT", "c": "c-1", "S": "BUY", "x": "TRADE", "X": "FILLED",
        "t": 7, "l": "0.01", "L": "50000", "n": "0.5", "N": "USDT", "m": false, "T": 1_700_000_000_000_i64
    });
    let evs = map_execution_report(&frame, vike_model::Venue::Aster, "BTCUSDT", None, &table());
    assert_eq!(evs.len(), 2, "bare Fill + OrderFilled wrap");
    assert_eq!(json_of(&evs[1])["type"], "OrderFilled");
}

#[test]
fn perp_order_trade_update_trade_emits_fill() {
    let frame = json!({
        "e": "ORDER_TRADE_UPDATE", "T": 1_700_000_000_000_i64,
        "o": { "s": "BTCUSDT", "c": "c-1", "S": "BUY", "x": "TRADE", "X": "PARTIALLY_FILLED",
               "t": 9, "l": "0.01", "L": "50000", "n": "0.5", "ps": "BOTH" }
    });
    let evs = map_aster_perp(&frame, vike_model::Venue::Aster, "BTCUSDT", &table());
    assert!(evs.iter().any(|e| json_of(e)["type"] == "OrderPartiallyFilled"));
}

#[test]
fn spot_account_position_maps_to_account_state() {
    let frame = json!({
        "e": "outboundAccountPosition", "E": 1_700_000_000_000_i64,
        "B": [ { "a": "USDT", "f": "1000.0", "l": "0.0" } ]
    });
    let evs = map_aster_private(&frame, vike_model::Venue::Aster, "BTCUSDT", &table());
    assert_eq!(json_of(&evs[0])["type"], "AccountState");
}

/// Aster's spot lane runs the family's commission rule (`vike_binance::family::execution::spot_commission`): a commission the venue
/// STATES in the symbol's base coin is booked at the fill price in the quote AND comes out of the BUY's
/// quantity (the wallet holds what is left), a quote commission is untouched on both counts. What aster's spot
/// actually charges is unmeasured (no spot fill was ever journaled); the rule keys on the asset the
/// frame names, so it converts only a commission aster itself calls a base-coin commission. Offline only: no aster
/// order is placed by this or any test.
#[test]
fn spot_commission_in_the_base_coin_is_booked_in_the_quote_and_a_quote_commission_is_not_touched() {
    let fill_of = |asset: &str, fee: &str| {
        let frame = json!({
            "e": "executionReport", "s": "BTCUSDT", "c": "c-1", "S": "BUY", "x": "TRADE",
            "X": "FILLED", "t": 7, "l": "0.001", "L": "60000", "n": fee, "N": asset, "m": false,
            "T": 1_700_000_000_000_i64
        });
        map_aster_private(&frame, vike_model::Venue::Aster, "BTCUSDT", &table())
            .into_iter()
            .find_map(|e| match e {
                vike_model::events::Event::Fill(f) => Some(f),
                _ => None,
            })
            .expect("a bare Fill")
    };
    let base = fill_of("BTC", "0.000001");
    assert!((base.commission - 0.06).abs() < 1e-12, "0.000001 BTC x 60000 = 0.06 USDT");
    assert_eq!(base.commission_asset, vike_model::Asset::from_word("USDT"));
    assert!((base.last_qty - 0.000_999).abs() < 1e-15, "0.001 less the 0.000001 BTC fee");
    let quote = fill_of("USDT", "0.06");
    assert_eq!((quote.commission, vike_model::asset_word(&quote.commission_asset)), (0.06, "USDT"));
    assert_eq!(quote.last_qty, 0.001);
    // a BNB-discounted commission has no rate source registered for aster: as stated, quantity whole
    let bnb = fill_of("BNB", "0.0001");
    assert_eq!(
        (bnb.commission, vike_model::asset_word(&bnb.commission_asset), bnb.last_qty),
        (0.0001, "BNB", 0.001)
    );
}
