//! Pins the binance-perp AND aster (same `Mapped` CONTRACT_PRICE/MARK_PRICE, Index denied at
//! submit — aster's fapi fork documents the same `workingType` param, see the trigger module
//! doc) rows of the ONE cross-venue trigger-source authority
//! (`vike_bridge_core::trigger::venue_trigger_by`) against the builder each venue's STOP goes
//! through. Byte-identity pin: a `None` request emits no `workingType` at all — the venue default
//! CONTRACT_PRICE rules, the exact pre-`trigger_by` bytes.
//!
//! * **aster** consumes THIS shared family builder's perp STOP arm (`STOP_MARKET` + `stopPrice`).
//! * **binance** does not: since 2025-12-09 the venue refuses that wire shape on `/fapi/v1/order`
//!   (`-4120`) and takes a stop on `/fapi/v1/algoOrder` (`crate::execution::rest::algo::build_perp_algo_params`:
//!   `triggerPrice` is the tail, `workingType` follows it). The binance-perp rows are pinned against
//!   that builder below; the shared builder keeps the binance lane key only for limit/market.
use vike_bridge_core::trigger::{TriggerByOutcome, venue_trigger_by};
use vike_model::TriggerBy::{Index, Last, Mark};
use vike_model::{OrderRequest, SymbolProperties, TriggerBy};
use vike_order_sessions::test_support::{key, table};

use super::build_perp_order_params;
use crate::execution::rest::algo::build_perp_algo_params;
use vike_venues::venue_time_in_force::OrderApiLane;

fn stop_request(tb: Option<TriggerBy>) -> OrderRequest {
    OrderRequest {
        order_client_id: key("c-trig"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 0.01,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(58000.0),
        reduce_only: true,
        trigger_by: tb,
        ..Default::default()
    }
}

fn working_type(params: &[(&'static str, String)]) -> Option<String> {
    params.iter().find(|(k, _)| *k == "workingType").map(|(_, v)| v.clone())
}

/// Byte-identity: a stop with NO requested source emits exactly the pre-field params —
/// `triggerPrice` is the tail, no `workingType` anywhere.
#[test]
fn perp_stop_without_trigger_by_is_byte_identical() {
    let properties = SymbolProperties::default();
    let params = build_perp_algo_params(
        &stop_request(None),
        "BTCUSDT",
        &properties,
        OrderApiLane::BinancePerp,
        None,
        &table(),
    );
    assert_eq!(working_type(&params), None, "None = venue default CONTRACT_PRICE, no param");
    assert_eq!(params.last().unwrap().0, "triggerPrice", "triggerPrice stays the stop tail");
}

#[test]
fn perp_stop_maps_last_and_mark_onto_working_type() {
    let properties = SymbolProperties::default();
    for (tb, wire) in [(Last, "CONTRACT_PRICE"), (Mark, "MARK_PRICE")] {
        assert_eq!(
            venue_trigger_by(OrderApiLane::BinancePerp, tb),
            TriggerByOutcome::Mapped(wire),
            "{tb:?}"
        );
        let params = build_perp_algo_params(
            &stop_request(Some(tb)),
            "BTCUSDT",
            &properties,
            OrderApiLane::BinancePerp,
            None,
            &table(),
        );
        assert_eq!(working_type(&params).as_deref(), Some(wire), "{tb:?}");
        // workingType directly follows triggerPrice (additive tail — nothing reordered)
        assert_eq!(params[params.len() - 2].0, "triggerPrice");
    }
}

/// Index is denied at submit (`deny_unsupported_trigger_by`, pinned in
/// `tests/offline/trigger_gate.rs`); if it reaches the builder anyway, NO workingType is emitted —
/// never a silently substituted series.
#[test]
fn perp_stop_index_emits_no_working_type() {
    assert_eq!(venue_trigger_by(OrderApiLane::BinancePerp, Index), TriggerByOutcome::Unsupported);
    let properties = SymbolProperties::default();
    let params = build_perp_algo_params(
        &stop_request(Some(Index)),
        "BTCUSDT",
        &properties,
        OrderApiLane::BinancePerp,
        None,
        &table(),
    );
    assert_eq!(working_type(&params), None);
}

/// **The capability rows' `reduce_only_kinds`, executed for the binance family.** Every kind the binance and aster
/// rows list reduce-only carries the flag onto the wire (`reduceOnly=true`) through the builder that kind goes
/// through (binance's stop is the Algo Service's, everything else and all of aster's is the shared one), so a bracket's
/// stop-loss and take-profit are what the row says they are: placed, and not refused by name.
#[test]
fn every_reduce_only_kind_the_family_rows_list_carries_the_flag_onto_the_wire() {
    let properties = SymbolProperties::default();
    for venue in ["binance", "aster"] {
        let capabilities =
            vike_venues::capabilities_for(vike_model::Venue::from_word(venue).unwrap());
        for kind in capabilities.reduce_only_kinds.iter() {
            let req = OrderRequest {
                order_type: kind.clone(),
                price: Some(60000.0),
                trigger_price: Some(58000.0),
                ..stop_request(None)
            };
            assert!(req.reduce_only, "the fixture is a reduce-only order");
            let params = match (venue, kind) {
                ("binance", vike_model::OrderType::Stop) => build_perp_algo_params(
                    &req,
                    "BTCUSDT",
                    &properties,
                    OrderApiLane::BinancePerp,
                    None,
                    &table(),
                ),
                ("binance", _) => build_perp_order_params(
                    &req,
                    "BTCUSDT",
                    &properties,
                    OrderApiLane::BinancePerp,
                    None,
                    &table(),
                ),
                _ => build_perp_order_params(
                    &req,
                    "BTCUSDT",
                    &properties,
                    OrderApiLane::Venue(vike_model::Venue::Aster),
                    None,
                    &table(),
                ),
            };
            let flag = params.iter().find(|(k, _)| *k == "reduceOnly").map(|(_, v)| v.as_str());
            assert_eq!(flag, Some("true"), "{venue}/{kind}: the wire carries the flag");
        }
    }
}

/// **Aster's stop wire is the SHARED builder's `Stop` arm, and this is its pin** (binance's own stop
/// moved to the Algo Service and is pinned above and in `execution/rest/algo_tests.rs`; nothing in binance calls this
/// arm any more, so without these aster's `STOP_MARKET` + `stopPrice` shape would lose its only
/// pins). No requested source: no `workingType` anywhere, `stopPrice` the tail — the exact bytes
/// before `trigger_by` existed.
#[test]
fn aster_stop_without_trigger_by_is_byte_identical() {
    let properties = SymbolProperties::default();
    let params = build_perp_order_params(
        &stop_request(None),
        "BTCUSDT",
        &properties,
        OrderApiLane::Venue(vike_model::Venue::Aster),
        None,
        &table(),
    );
    assert_eq!(working_type(&params), None, "None = venue default CONTRACT_PRICE, no param");
    assert_eq!(params.last().unwrap().0, "stopPrice", "stopPrice stays the stop tail");
}

/// The whole shape of the shared `Stop` arm, names and order: a conditional `STOP_MARKET` on the
/// regular order endpoint with `stopPrice` (not `triggerPrice`) and `newClientOrderId` (not
/// `clientAlgoId`), `workingType` directly after `stopPrice` when asked for.
#[test]
fn the_shared_stop_arm_is_asters_wire_shape() {
    let properties = SymbolProperties::default();
    let names = |tb| -> Vec<&'static str> {
        build_perp_order_params(
            &stop_request(tb),
            "BTCUSDT",
            &properties,
            OrderApiLane::Venue(vike_model::Venue::Aster),
            None,
            &table(),
        )
        .iter()
        .map(|(k, _)| *k)
        .collect()
    };
    let head = [
        "symbol",
        "side",
        "type",
        "quantity",
        "newClientOrderId",
        "newOrderRespType",
        "positionSide",
        "reduceOnly",
        "stopPrice",
    ];
    assert_eq!(names(None), head);
    assert_eq!(names(Some(Mark)), [&head[..], &["workingType"]].concat());
    let params = build_perp_order_params(
        &stop_request(None),
        "BTCUSDT",
        &properties,
        OrderApiLane::Venue(vike_model::Venue::Aster),
        None,
        &table(),
    );
    let get = |k: &str| params.iter().find(|(pk, _)| *pk == k).map(|(_, v)| v.as_str());
    assert_eq!(get("type"), Some("STOP_MARKET"));
    assert_eq!(get("side"), Some("SELL"));
    assert_eq!(get("reduceOnly"), Some("true"));
    assert_eq!(get("newClientOrderId"), Some("c-trig"));
}

/// Aster shares binance-perp's law exactly (its fapi fork documents the same `workingType`
/// param — see the trigger module doc, not assumed from binance alone): Last/Mark map onto
/// `workingType`, directly following `stopPrice` (additive tail — nothing reordered).
#[test]
fn aster_stop_maps_last_and_mark_onto_working_type() {
    let properties = SymbolProperties::default();
    for (tb, wire) in [(Last, "CONTRACT_PRICE"), (Mark, "MARK_PRICE")] {
        assert_eq!(
            venue_trigger_by(vike_model::Venue::Aster, tb),
            TriggerByOutcome::Mapped(wire),
            "{tb:?}"
        );
        let params = build_perp_order_params(
            &stop_request(Some(tb)),
            "BTCUSDT",
            &properties,
            OrderApiLane::Venue(vike_model::Venue::Aster),
            None,
            &table(),
        );
        assert_eq!(working_type(&params).as_deref(), Some(wire), "{tb:?}");
        assert_eq!(params[params.len() - 2].0, "stopPrice");
    }
}

/// Index has no fapi index `workingType` on aster either (same fork, same gap): denied at
/// submit (`deny_unsupported_trigger_by`, pinned in `aster`'s `tests/offline/trigger_gate.rs`); if it
/// reaches the builder anyway, NO workingType is emitted — never a silently substituted series.
#[test]
fn aster_stop_index_emits_no_working_type() {
    assert_eq!(venue_trigger_by(vike_model::Venue::Aster, Index), TriggerByOutcome::Unsupported);
    let properties = SymbolProperties::default();
    let params = build_perp_order_params(
        &stop_request(Some(Index)),
        "BTCUSDT",
        &properties,
        OrderApiLane::Venue(vike_model::Venue::Aster),
        None,
        &table(),
    );
    assert_eq!(working_type(&params), None);
    assert_eq!(params.last().unwrap().0, "stopPrice", "unchanged tail");
}

/// The field is stop-arm-only: limit/market params never grow a workingType, whatever the
/// request carries.
#[test]
fn non_stop_orders_carry_no_working_type() {
    let properties = SymbolProperties::default();
    for ot in [vike_model::OrderType::Limit, vike_model::OrderType::Market] {
        let mut req = stop_request(Some(Mark));
        req.order_type = ot.clone();
        req.price = Some(50000.0);
        req.trigger_price = None;
        let params = build_perp_order_params(
            &req,
            "BTCUSDT",
            &properties,
            OrderApiLane::BinancePerp,
            None,
            &table(),
        );
        assert_eq!(working_type(&params), None, "{ot}");
    }
}
