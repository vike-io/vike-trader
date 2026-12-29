//! Which foreign labels each lane's replay reads ([`on_lane`], the `admit` both venues' replays hand
//! `vike_bridge_core::execution_client::resync::replay_foreign`), and the replay's liquidation refusal.

use super::*;
use serde_json::json;
use vike_bridge_core::execution_client::resync::replay_foreign;
use vike_order_sessions::test_support::table;

/// **A replayed liquidation trade with no price or no quantity closes nothing** (the stream's refusal,
/// `vike_bridge_core::event_map::liquidation_is_bookable`): the intact trade is one `PositionLiquidated`, and the trade
/// with its `price` or `qty` absent, empty, 0 or negative is no event at all, never a close at 0.
#[test]
fn a_replayed_liquidation_with_no_price_or_quantity_closes_nothing() {
    let orders = json!([{
        "orderId": 9, "clientOrderId": "autoclose-1596107620040000020", "status": "FILLED", "updateTime": 5,
    }]);
    let trade = json!({
        "id": 7, "orderId": 9, "price": "58000", "qty": "0.5", "commission": "0.1",
        "commissionAsset": "USDT", "time": 5, "side": "SELL", "maker": false, "positionSide": "BOTH",
    });
    let replay = |trade: &Value| {
        map_perp_history(
            &orders,
            &json!([trade]),
            vike_model::Venue::Binance,
            "BTCUSDT.P",
            None,
            &table(),
        )
    };
    let intact = replay(&trade);
    let [Event::PositionLiquidated(liquidated)] = intact.as_slice() else {
        panic!("one PositionLiquidated: {intact:?}")
    };
    assert_eq!((liquidated.qty, liquidated.liquidation_price), (0.5, 58_000.0));
    for field in ["price", "qty"] {
        for value in [None, Some(json!("")), Some(json!("0")), Some(json!("-1"))] {
            let mut broken = trade.clone();
            match &value {
                Some(value) => broken[field] = value.clone(),
                None => {
                    broken.as_object_mut().expect("an object").remove(field);
                }
            }
            assert_eq!(replay(&broken), Vec::new(), "{field}={value:?}");
        }
    }
}

/// The foreign labels `replay_foreign` reads on the perp lane (`perp`) or the spot lane, `on_lane` as its admit, in
/// the order it reads them.
fn read_on(perp: bool, foreign: &[&str]) -> Vec<String> {
    let foreign: Vec<String> = foreign.iter().map(|label| (*label).to_string()).collect();
    let mut read = Vec::new();
    replay_foreign(
        "binance",
        "SOLUSDT.P",
        &foreign,
        |label| on_lane(label, perp),
        |_| false,
        |_| Vec::new(),
        |label, _| {
            read.push(label.to_string());
            Vec::new()
        },
    );
    read
}

/// **A dated contract is replayed on the PERP engine and never on the spot one** (decision 0290: its user name
/// `BTCUSDT_261225` carries no `.P`, and no spot book lists it): read on the futures lane under its exchange symbol, as
/// binance's own lane name `BTCUSDT_261225.P` is; a perpetual stays the perp lane's and a spot pair the spot lane's,
/// and a tail that is no delivery day is no dated contract.
#[test]
fn a_dated_label_is_replayed_on_the_perp_engine_and_not_on_the_spot_one() {
    let foreign = ["BTCUSDT_261225", "BTCUSDT_261225.P", "ETHUSDT.P", "ETHUSDT", "BTCUSDT_261399"];
    assert_eq!(read_on(true, &foreign), ["BTCUSDT_261225", "BTCUSDT_261225.P", "ETHUSDT.P"]);
    assert_eq!(read_on(false, &foreign), ["ETHUSDT", "BTCUSDT_261399"]);
    for label in ["BTCUSDT_261225", "BTCUSDT_261225.P"] {
        assert_eq!(vike_venues::split_perp(label).0, "BTCUSDT_261225", "the fapi symbol read");
    }
}
