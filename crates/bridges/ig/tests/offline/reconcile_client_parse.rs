//! Pure parse tests for the IG `ReconcileClient` report parsers (ReconFactory seam) — NO network, just
//! representative JSON bodies shaped like IG's real REST responses (`GET /positions` v2, `GET
//! /workingorders` v2, `GET /history/activity` v3 `detailed=true`, `GET /accounts` v1). Asserts the
//! tricky bits the module doc calls out: per-deal position AGGREGATION into one signed net-qty row
//! per direction, the `BOTH` position side for deals in one direction (so the report matches IG's
//! `BOTH`-keyed local state) and a `LONG` + `SHORT` pair for side-by-side deals, the
//! order-client-id (`None` unless the exec half's `dealId -> order_client_id` lookup names it), the executed-deal activity filter, and the number-or-string flex
//! parse (positions quote numbers, the activity `details` block quotes strings).

use vike_ig::reconcile::{
    ms_to_ig_datetime, parse_activity_fills, parse_balance, parse_positions, parse_working_orders,
    parse_working_orders_with_ids,
};
use vike_model::events::{LiquiditySide, PositionSide};
use vike_model::{OrderVenueId, Venue};
use vike_order_sessions::test_support::key;

// --- parse_positions -----------------------------------------------------------------------

const EPIC: &str = "CS.D.EURUSD.MINI.IP";

#[test]
fn parses_single_long_position_every_field() {
    let body = r#"{"positions":[
        {"position":{"dealId":"DIAAA1","direction":"BUY","size":2.0,"level":1.0930,
                     "createdDateUTC":"2022-01-15T14:00:00","currency":"USD"},
         "market":{"epic":"CS.D.EURUSD.MINI.IP","instrumentName":"EUR/USD"}}
    ]}"#;
    let r = parse_positions(body, EPIC).unwrap();
    assert_eq!(r.len(), 1);
    let p = &r[0];
    assert_eq!(p.venue, Venue::Ig);
    assert_eq!(p.symbol, EPIC);
    assert_eq!(p.position_side, PositionSide::Both, "IG local state keys on BOTH");
    assert_eq!(p.qty, 2.0, "BUY -> positive net qty");
    assert_eq!(p.average_price, 1.093);
    assert_eq!(p.timestamp, 1_642_255_200_000);
}

#[test]
fn short_position_is_negative_quantity_still_both_side() {
    let body = r#"{"positions":[
        {"position":{"dealId":"D2","direction":"SELL","size":3.0,"level":1.10},
         "market":{"epic":"CS.D.EURUSD.MINI.IP"}}
    ]}"#;
    let r = parse_positions(body, EPIC).unwrap();
    assert_eq!(r[0].qty, -3.0, "SELL -> negative net qty");
    assert_eq!(r[0].position_side, PositionSide::Both);
}

#[test]
fn aggregates_multiple_deals_into_one_net_row_with_weighted_average() {
    // IG is position-per-deal: two BUY deals on one epic net to a single 3.0 report,
    // avg_px = size-weighted mean = (1*1.10 + 2*1.15) / 3 = 1.1333...
    let body = r#"{"positions":[
        {"position":{"dealId":"D1","direction":"BUY","size":1.0,"level":1.10},
         "market":{"epic":"CS.D.EURUSD.MINI.IP"}},
        {"position":{"dealId":"D2","direction":"BUY","size":2.0,"level":1.15},
         "market":{"epic":"CS.D.EURUSD.MINI.IP"}}
    ]}"#;
    let r = parse_positions(body, EPIC).unwrap();
    assert_eq!(r.len(), 1, "one aggregated row, not two deal rows");
    assert_eq!(r[0].qty, 3.0);
    assert!((r[0].average_price - (1.0 * 1.10 + 2.0 * 1.15) / 3.0).abs() < 1e-12);
}

/// **Side-by-side deals (`forceOpen: true`) are a `LONG` and a `SHORT` row, never one net row** (owner,
/// 2026-11-12, IG variant A: the locked-pair rule of every bridge whose rows come from legs). A BUY 3 and a
/// SELL 1 on one epic used to be ONE `BOTH` row of +2, which hid the hedge IG charges on both deals; now each
/// direction is its own row at its own deals' level, and the rows still sum to the net.
#[test]
fn side_by_side_deals_are_a_long_and_a_short_row_each_at_its_own_level() {
    let body = r#"{"positions":[
        {"position":{"direction":"BUY","size":3.0,"level":1.10,"createdDateUTC":"2022-01-15T14:00:00"},"market":{"epic":"CS.D.EURUSD.MINI.IP"}},
        {"position":{"direction":"SELL","size":1.0,"level":1.12,"createdDateUTC":"2022-01-15T15:00:00"},"market":{"epic":"CS.D.EURUSD.MINI.IP"}}
    ]}"#;
    let r = parse_positions(body, EPIC).unwrap();
    let rows: Vec<_> = r.iter().map(|p| (p.position_side, p.qty, p.timestamp)).collect();
    assert_eq!(
        rows,
        [
            (PositionSide::Long, 3.0, 1_642_255_200_000),
            (PositionSide::Short, -1.0, 1_642_258_800_000)
        ],
        "{r:?}"
    );
    assert!(
        (r[0].average_price - 1.10).abs() < 1e-12 && (r[1].average_price - 1.12).abs() < 1e-12,
        "{r:?}"
    );
    assert_eq!(r[0].qty + r[1].qty, 2.0, "the rows still sum to the net");
    assert!(r.iter().all(|p| p.venue == Venue::Ig && p.symbol == EPIC));
}

/// The wave-2 audit's case, long 10 at 1.1000 and short 4 at 1.1100 (two `forceOpen` deals, both open): each
/// row carries its own deals' P&L, so the two rows' summed P&L is the deals' at every price. Offsetting deals
/// (4 and 4) are two rows too, never a flat one: IG holds both.
#[test]
fn opposing_rows_carry_their_deals_pnl_and_offsetting_deals_are_not_flat() {
    let body = r#"{"positions":[
        {"position":{"direction":"BUY","size":10.0,"level":1.1000},"market":{"epic":"CS.D.EURUSD.MINI.IP"}},
        {"position":{"direction":"SELL","size":4.0,"level":1.1100},"market":{"epic":"CS.D.EURUSD.MINI.IP"}}
    ]}"#;
    let r = parse_positions(body, EPIC).unwrap();
    assert_eq!(r.iter().map(|p| p.qty).collect::<Vec<_>>(), [10.0, -4.0]);
    for p in [1.05, 1.10, 1.2] {
        let deals = 10.0 * (p - 1.1000) - 4.0 * (p - 1.1100);
        let rows: f64 = r.iter().map(|row| row.qty * (p - row.average_price)).sum();
        assert!((rows - deals).abs() < 1e-12, "the P&L at {p}");
    }
    let offset = parse_positions(&body.replace("10.0", "4.0"), EPIC).unwrap();
    let rows: Vec<_> = offset.iter().map(|p| (p.position_side, p.qty)).collect();
    assert_eq!(rows, [(PositionSide::Long, 4.0), (PositionSide::Short, -4.0)]);
}

/// Deals in ONE direction keep the old row bit for bit: the old `Σ s·L / Σ s` over SIGNED sizes and the shared
/// `Σ|s|·L / Σ|s|` are the same IEEE bits for a short book too (negation is exact).
#[test]
fn deals_in_one_direction_keep_the_old_level_bit_for_bit() {
    let body = r#"{"positions":[
        {"position":{"direction":"SELL","size":3.0,"level":1.1},"market":{"epic":"CS.D.EURUSD.MINI.IP"}},
        {"position":{"direction":"SELL","size":7.0,"level":1.13},"market":{"epic":"CS.D.EURUSD.MINI.IP"}}
    ]}"#;
    let r = parse_positions(body, EPIC).unwrap();
    let old: f64 = (-3.0 * 1.1 + -7.0 * 1.13) / (-3.0 + -7.0);
    assert_eq!((r.len(), r[0].position_side, r[0].qty), (1, PositionSide::Both, -10.0));
    assert_eq!(r[0].average_price.to_bits(), old.to_bits(), "{} vs {old}", r[0].average_price);
}

#[test]
fn filters_out_other_epics() {
    let body = r#"{"positions":[
        {"position":{"direction":"BUY","size":5.0,"level":1.0},"market":{"epic":"CS.D.GBPUSD.MINI.IP"}}
    ]}"#;
    // no row for the engine epic -> synthesized flat row (never empty).
    let r = parse_positions(body, EPIC).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].symbol, EPIC);
    assert_eq!(r[0].qty, 0.0);
    assert_eq!(r[0].position_side, PositionSide::Both);
}

#[test]
fn empty_positions_array_synthesizes_a_flat_row() {
    let r = parse_positions(r#"{"positions":[]}"#, EPIC).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].qty, 0.0);
    assert_eq!(r[0].average_price, 0.0);
    assert_eq!(r[0].timestamp, 0);
}

#[test]
fn positions_malformed_body_is_an_error_not_a_panic() {
    assert!(parse_positions("not json", EPIC).is_err());
    assert!(parse_positions("{}", EPIC).is_err(), "missing `positions` array is an error");
    assert!(parse_positions("null", EPIC).is_err());
}

// --- parse_working_orders ------------------------------------------------------------------

#[test]
fn parses_limit_working_order_every_field() {
    let body = r#"{"workingOrders":[
        {"workingOrderData":{"dealId":"DIWO1","epic":"CS.D.EURUSD.MINI.IP","direction":"BUY",
                             "orderType":"LIMIT","orderSize":1.5,"orderLevel":1.05,
                             "timeInForce":"GOOD_TILL_CANCELLED","createdDateUTC":"2022-01-15T14:00:00"},
         "marketData":{"epic":"CS.D.EURUSD.MINI.IP","instrumentName":"EUR/USD"}}
    ]}"#;
    let r = parse_working_orders(body, EPIC).unwrap();
    assert_eq!(r.len(), 1);
    let o = &r[0];
    assert_eq!(o.venue, Venue::Ig);
    assert_eq!(o.symbol, EPIC);
    assert_eq!(o.venue_order_id.as_str(), "DIWO1");
    assert_eq!(o.order_client_id, None, "IG echoes no client id");
    assert_eq!(o.side, 1, "BUY -> +1");
    assert_eq!(o.order_type, vike_model::OrderType::Limit);
    assert_eq!(o.qty, 1.5);
    assert_eq!(o.filled_qty, 0.0, "a working order is unfilled by definition");
    assert_eq!(o.average_price, 0.0);
    assert_eq!(o.status, vike_model::OrderStatus::Accepted);
    assert_eq!(o.timestamp, 1_642_255_200_000);
    assert_eq!(
        (o.price, o.trigger_price),
        (Some(1.05), None),
        "a LIMIT's `orderLevel` is its price"
    );
}

#[test]
fn stop_working_order_sell_side() {
    let body = r#"{"workingOrders":[
        {"workingOrderData":{"dealId":"D2","epic":"CS.D.EURUSD.MINI.IP","direction":"SELL",
                             "orderType":"STOP","orderSize":1.0,"orderLevel":1.0412}}
    ]}"#;
    let r = parse_working_orders(body, EPIC).unwrap();
    assert_eq!(r[0].order_type, vike_model::OrderType::Stop);
    assert_eq!(r[0].side, -1, "SELL -> -1");
    assert_eq!(
        (r[0].price, r[0].trigger_price),
        (None, Some(1.0412)),
        "a STOP's level is its trigger"
    );
}

#[test]
fn working_order_epic_falls_back_to_market_data() {
    // workingOrderData without an epic — the marketData epic scopes the row.
    let body = r#"{"workingOrders":[
        {"workingOrderData":{"dealId":"D3","direction":"BUY","orderType":"LIMIT","orderSize":1.0},
         "marketData":{"epic":"CS.D.EURUSD.MINI.IP"}}
    ]}"#;
    let r = parse_working_orders(body, EPIC).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].venue_order_id.as_str(), "D3");
}

#[test]
fn working_orders_filters_out_other_epics() {
    let body = r#"{"workingOrders":[
        {"workingOrderData":{"dealId":"a","epic":"CS.D.EURUSD.MINI.IP","direction":"BUY","orderType":"LIMIT","orderSize":1.0}},
        {"workingOrderData":{"dealId":"b","epic":"CS.D.GBPUSD.MINI.IP","direction":"BUY","orderType":"LIMIT","orderSize":1.0}}
    ]}"#;
    let r = parse_working_orders(body, EPIC).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].venue_order_id.as_str(), "a");
}

/// The order-client-id-keyed reconcile paths apply to IG for the orders THIS process placed: given the exec
/// half's `dealId -> order_client_id` lookup the report carries the local order's own order client id, so
/// `recon::diff` matches it (no `UnknownOrder` + `OrphanLocalOrder` pair). A `dealId` the lookup does
/// not know — placed before a restart, or in the IG UI — stays the externally-placed `None`.
#[test]
fn a_working_order_this_process_placed_reports_under_its_own_order_client_id() {
    let body = r#"{"workingOrders":[
        {"workingOrderData":{"dealId":"MINE","epic":"CS.D.EURUSD.MINI.IP","direction":"BUY","orderType":"LIMIT","orderSize":1.0}},
        {"workingOrderData":{"dealId":"THEIRS","epic":"CS.D.EURUSD.MINI.IP","direction":"BUY","orderType":"LIMIT","orderSize":1.0}}
    ]}"#;
    let lookup = |deal_id: &OrderVenueId| {
        (*deal_id == OrderVenueId::new("MINE")).then(|| key("order-client-id-7"))
    };
    let r = parse_working_orders_with_ids(body, EPIC, &lookup).unwrap();
    assert_eq!(r[0].order_client_id, Some(key("order-client-id-7")));
    assert_eq!(r[1].order_client_id, None, "an unknown dealId is externally placed");
    // an empty order client id is no order client id
    let empty = |_: &OrderVenueId| Some(key(""));
    assert_eq!(parse_working_orders_with_ids(body, EPIC, &empty).unwrap()[0].order_client_id, None);
}

#[test]
fn working_orders_malformed_body_is_an_error_not_a_panic() {
    assert!(parse_working_orders("not json", EPIC).is_err());
    assert!(parse_working_orders("{}", EPIC).is_err(), "missing `workingOrders` array is an error");
}

// --- parse_activity_fills ------------------------------------------------------------------

#[test]
fn parses_executed_position_activity_as_a_fill() {
    let body = r#"{"activities":[
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"DIAAA9","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"SELL","size":"-2","level":"1.0955","dealReference":"REF9","currency":"USD"}}
    ]}"#;
    let r = parse_activity_fills(body, EPIC).unwrap();
    assert_eq!(r.len(), 1);
    let f = &r[0];
    assert_eq!(f.venue, Venue::Ig);
    assert_eq!(f.symbol, EPIC);
    assert_eq!(f.trade_id, "DIAAA9");
    assert_eq!(f.venue_order_id.as_str(), "REF9", "prefers details.dealReference");
    assert_eq!(f.order_client_id, None);
    assert_eq!(f.side, -1, "SELL -> -1");
    assert_eq!(f.last_qty, 2.0, "abs of the signed size string");
    assert_eq!(f.last_price, 1.0955);
    assert_eq!(f.commission, 0.0);
    assert_eq!(f.liquidity_side, LiquiditySide::Unknown);
    assert_eq!(f.timestamp, 1_642_255_200_000);
}

#[test]
fn activity_venue_order_id_falls_back_to_deal_id() {
    let body = r#"{"activities":[
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"DEAL7","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1","level":"1.10"}}
    ]}"#;
    let r = parse_activity_fills(body, EPIC).unwrap();
    assert_eq!(r[0].venue_order_id.as_str(), "DEAL7", "no dealReference -> dealId");
    assert_eq!(r[0].side, 1);
    assert_eq!(r[0].last_qty, 1.0);
}

#[test]
fn activity_skips_non_position_and_non_accepted_and_other_epic() {
    let body = r#"{"activities":[
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"w","type":"WORKING_ORDER","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1","level":"1.1"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"r","type":"POSITION","status":"REJECTED",
         "details":{"direction":"BUY","size":"1","level":"1.1"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.GBPUSD.MINI.IP","dealId":"g","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1","level":"1.1"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"keep","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1","level":"1.1"}}
    ]}"#;
    let r = parse_activity_fills(body, EPIC).unwrap();
    assert_eq!(r.len(), 1, "only the executed POSITION on the mounted epic survives");
    assert_eq!(r[0].trade_id, "keep");
}

#[test]
fn activity_sign_falls_back_to_size_when_direction_absent() {
    let body = r#"{"activities":[
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"d","type":"POSITION","status":"ACCEPTED",
         "details":{"size":"-4","level":"1.2"}}
    ]}"#;
    let r = parse_activity_fills(body, EPIC).unwrap();
    assert_eq!(r[0].side, -1, "no direction -> sign of the size");
    assert_eq!(r[0].last_qty, 4.0);
}

/// An executed row with no usable `details.size` or `details.level` is skipped, never reported at 0; the same row
/// with both (quoted or a JSON number) is a fill at that level.
#[test]
fn activity_without_a_level_or_size_is_skipped() {
    let body = r#"{"activities":[
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"a","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"b","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1","level":"0"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"c","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1","level":null}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"d","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","level":"1.1"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"e","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"0","level":"1.1"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"f","type":"POSITION","status":"ACCEPTED"},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"g","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"BUY","size":"1","level":"1.0955"}},
        {"date":"2022-01-15T14:00:00","epic":"CS.D.EURUSD.MINI.IP","dealId":"h","type":"POSITION","status":"ACCEPTED",
         "details":{"direction":"SELL","size":0.04,"level":1.33048}}
    ]}"#;
    let r = parse_activity_fills(body, EPIC).unwrap();
    let rows: Vec<_> =
        r.iter().map(|f| (f.trade_id.to_string(), f.side, f.last_qty, f.last_price)).collect();
    assert_eq!(rows, [("g".to_string(), 1, 1.0, 1.0955), ("h".to_string(), -1, 0.04, 1.33048)]);
}

#[test]
fn activity_malformed_body_is_an_error_not_a_panic() {
    assert!(parse_activity_fills("not json", EPIC).is_err());
    assert!(parse_activity_fills("{}", EPIC).is_err(), "missing `activities` array is an error");
}

// --- parse_balance -------------------------------------------------------------------------
// IG `accountId`s are short alphanumeric codes (the `/accounts` v1 shape — e.g. the docs' `PYZFT`),
// NOT tickers; these are IG-shaped synthetic values, never a real demo account id.

#[test]
fn parses_matching_account_balance() {
    let body = r#"{"accounts":[
        {"accountId":"Z8DPF","balance":{"balance":1000.50,"deposit":900.0,"profitLoss":100.5,"available":800.0}},
        {"accountId":"Z9K4T","balance":{"balance":42.0}}
    ]}"#;
    assert_eq!(parse_balance(body, "Z9K4T").unwrap(), Some(42.0), "picks the matching account");
    assert_eq!(parse_balance(body, "Z8DPF").unwrap(), Some(1000.50));
}

/// **Another account's funds are never this engine's balance**: the login lists every account it can see, each in
/// its own currency, so a started account the list does not name is "not reported" and the first account's figure
/// is NOT taken in its place (the old fallback; a foreign-quoted ledger adopts the balance like any other now).
#[test]
fn a_balance_of_another_account_is_never_taken() {
    let body = r#"{"accounts":[{"accountId":"Z8DPF","balance":{"balance":7.0}}]}"#;
    assert_eq!(parse_balance(body, "ZQXRW").unwrap(), None);
    let two = r#"{"accounts":[
        {"accountId":"Z8DPF","balance":{"balance":7.0}},
        {"accountId":"Z9K4T","balance":{"balance":42.0}}
    ]}"#;
    assert_eq!(parse_balance(two, "ZQXRW").unwrap(), None);
    assert_eq!(parse_balance(two, "Z9K4T").unwrap(), Some(42.0), "the named account still lands");
}

#[test]
fn balance_missing_field_is_none() {
    let body = r#"{"accounts":[{"accountId":"Z8DPF","balance":{"deposit":1.0}}]}"#;
    assert_eq!(parse_balance(body, "Z8DPF").unwrap(), None);
    let body2 = r#"{"accounts":[{"accountId":"Z8DPF"}]}"#;
    assert_eq!(parse_balance(body2, "Z8DPF").unwrap(), None);
}

#[test]
fn balance_malformed_body_is_an_error_not_a_panic() {
    assert!(parse_balance("not json", "Z8DPF").is_err());
    assert!(parse_balance("{}", "Z8DPF").is_err(), "missing `accounts` array is an error");
    assert!(parse_balance("[]", "Z8DPF").is_err());
}

// --- ms_to_ig_datetime ---------------------------------------------------------------------

#[test]
fn ms_to_ig_datetime_is_the_inverse_of_parse_ig_time_utc() {
    // 2022-01-15T14:00:00 UTC == 1_642_255_200_000 ms (the pin history/prices.rs::time_parse_utc asserts).
    assert_eq!(ms_to_ig_datetime(1_642_255_200_000), "2022-01-15T14:00:00");
    assert_eq!(ms_to_ig_datetime(0), "1970-01-01T00:00:00");
    // round-trip through the existing parser
    let s = ms_to_ig_datetime(1_642_255_259_000);
    assert_eq!(vike_ig::parse_ig_time_utc(&s), 1_642_255_259_000);
}
