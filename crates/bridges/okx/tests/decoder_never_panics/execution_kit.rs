//! The exec-plane kit of the OKX decoder harness: private / REST row shapes, drivers, a canned transport.

use super::kit::{INSTRUMENT, INSTRUMENTS, KIT, idv, instrument_row, junk_or};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::Value;
use vike_bridge_core::json_arb::{array_of, obj_of};
use vike_bridge_core::signer::SignerJson;
use vike_bridge_core::transport::VenueApiError;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_model::SymbolProperties;
use vike_okx::execution::rest::{VenueRestOkx, parse_okx_perp_instruments};
use vike_okx::signer::OkxV5Signer;
use vike_okx::transport::client::unwrap_okx;
use vike_okx::{
    account::identity,
    execution::{event_mapper, funding, resync},
    reconcile,
    transport::ws_auth,
};
use vike_order_sessions::test_support::table;
use vike_secrets::credentials::Credentials;

pub const PRIVATE_CHANNELS: &[&str] = &["orders", "orders", "account", "positions", ""];
pub const PRIVATE_KEYS: &[&str] = &[
    "event",
    "arg",
    "data",
    "channel",
    "code",
    "msg",
    "state",
    "clOrdId",
    "ordId",
    "fillTime",
    "uTime",
    "posSide",
    "fillSz",
    "tradeId",
    "instId",
    "side",
    "fillPx",
    "fillFee",
    "fillFeeCcy",
    "execType",
    "accFillSz",
    "sz",
    "category",
    "px",
    "fillMarkPx",
    "markPx",
    "cancelSource",
    "details",
    "ccy",
    "cashBal",
];
pub const ALL_KEYS: &[&str] = &[
    "data",
    "code",
    "msg",
    "instId",
    "ordId",
    "clOrdId",
    "tradeId",
    "side",
    "ordType",
    "sz",
    "px",
    "accFillSz",
    "avgPx",
    "state",
    "uTime",
    "ts",
    "fillSz",
    "fillPx",
    "fee",
    "feeCcy",
    "execType",
    "pos",
    "posSide",
    "mgnMode",
    "margin",
    "markPx",
    "details",
    "ccy",
    "cashBal",
    "makerU",
    "takerU",
    "maker",
    "taker",
    "type",
    "pnl",
    "balChg",
    "billId",
    "uid",
    "mainUid",
    "sCode",
    "sMsg",
    "event",
    "last",
    "instType",
    "tickSz",
    "lotSz",
    "minSz",
    "maxMktSz",
    "ctVal",
    "ctMult",
    "ctValCcy",
    "lever",
];

/// One `orders` channel / `orders-pending` row.
pub fn order_row() -> BoxedStrategy<Value> {
    obj_of(vec![
        ("code", KIT.pick(&["0", "0", "0", "51000", ""])),
        ("msg", KIT.arb_leaf()),
        (
            "state",
            KIT.pick(&["live", "canceled", "mmp_canceled", "filled", "partially_filled", ""]),
        ),
        ("clOrdId", idv()),
        ("ordId", idv()),
        ("ordType", KIT.pick(&["limit", "market", "post_only", "LIMIT", ""])),
        ("fillTime", KIT.numv()),
        ("uTime", KIT.numv()),
        ("posSide", KIT.pick(&["long", "short", "net", ""])),
        ("fillSz", KIT.numv()),
        ("tradeId", idv()),
        ("instId", KIT.pick(INSTRUMENTS)),
        ("side", KIT.pick(&["buy", "sell", "BUY", ""])),
        ("fillPx", KIT.numv()),
        ("fillFee", KIT.numv()),
        ("fillFeeCcy", KIT.pick(&["USDT", "BTC", ""])),
        ("execType", KIT.pick(&["M", "T", ""])),
        ("accFillSz", KIT.numv()),
        ("sz", KIT.numv()),
        ("px", KIT.numv()),
        ("avgPx", KIT.numv()),
        ("category", KIT.pick(&["normal", "full_liquidation", "partial_liquidation", "adl"])),
        ("fillMarkPx", KIT.numv()),
        ("markPx", KIT.numv()),
        ("cancelSource", KIT.arb_leaf()),
        ("amendResult", KIT.pick(&["", "0", "-1", "1"])),
    ])
}

/// One `fills` / `fills-history` row.
pub fn fill_row() -> BoxedStrategy<Value> {
    obj_of(vec![
        ("tradeId", idv()),
        ("ordId", idv()),
        ("clOrdId", idv()),
        ("instId", KIT.pick(INSTRUMENTS)),
        ("side", KIT.pick(&["buy", "sell", ""])),
        ("fillSz", KIT.numv()),
        ("fillPx", KIT.numv()),
        ("fee", KIT.numv()),
        ("feeCcy", KIT.pick(&["USDT", ""])),
        ("execType", KIT.pick(&["M", "T", ""])),
        ("fillMarkPx", KIT.numv()),
        ("ts", KIT.numv()),
    ])
}

/// One `account/positions` row.
fn position_row() -> BoxedStrategy<Value> {
    obj_of(vec![
        ("instId", KIT.pick(INSTRUMENTS)),
        ("posSide", KIT.pick(&["long", "short", "net", ""])),
        ("pos", KIT.numv()),
        ("avgPx", KIT.numv()),
        ("markPx", KIT.numv()),
        ("uTime", KIT.numv()),
        ("mgnMode", KIT.pick(&["isolated", "cross", "ISOLATED", ""])),
        ("margin", KIT.numv()),
    ])
}

/// One `account/balance` / `account` channel entry.
pub fn account_row() -> BoxedStrategy<Value> {
    let detail = obj_of(vec![("ccy", KIT.pick(&["USDT", "BTC", ""])), ("cashBal", KIT.numv())]);
    obj_of(vec![("uTime", KIT.numv()), ("details", junk_or(array_of(detail, 4)))])
}

/// One account-bill row (funding is `type` "8").
pub fn bill_row() -> BoxedStrategy<Value> {
    obj_of(vec![
        ("type", KIT.pick(&["8", "2", ""])),
        ("pnl", KIT.numv()),
        ("balChg", KIT.numv()),
        ("ts", KIT.numv()),
        ("billId", idv()),
        ("instId", KIT.pick(INSTRUMENTS)),
    ])
}

/// One `trade-fee` row, one `account/config` row, one per-order result row.
pub fn misc_row() -> BoxedStrategy<Value> {
    obj_of(vec![
        ("makerU", KIT.numv()),
        ("takerU", KIT.numv()),
        ("maker", KIT.numv()),
        ("taker", KIT.numv()),
        ("uid", KIT.pick(&["111", " ", ""])),
        ("mainUid", KIT.pick(&["111", " ", ""])),
        ("sCode", KIT.pick(&["0", "51000", ""])),
        ("sMsg", KIT.arb_leaf()),
        ("last", KIT.numv()),
    ])
}

pub fn any_row() -> BoxedStrategy<Value> {
    prop_oneof![
        order_row(),
        fill_row(),
        position_row(),
        account_row(),
        bill_row(),
        misc_row(),
        instrument_row(),
        KIT.arb_json(ALL_KEYS),
    ]
    .boxed()
}

pub fn rows(max: usize) -> BoxedStrategy<Value> {
    array_of(any_row(), max)
}

pub fn ct_val() -> BoxedStrategy<f64> {
    prop_oneof![Just(0.01), Just(1.0), Just(0.0), Just(-1.0), any::<f64>()].boxed()
}

/// The three private-WS dispatchers on one frame; no event flood (a row yields <= 2 events,
/// the account arm <= 1).
pub fn check_private(frame: &Value, contract: f64) -> Result<(), TestCaseError> {
    let n_rows = frame.get("data").and_then(Value::as_array).map_or(0, Vec::len);
    let bound = 2 * n_rows + 1;
    let spot = event_mapper::map_okx_private(frame, vike_model::Venue::Okx, INSTRUMENT, &table());
    prop_assert!(spot.len() <= bound, "spot flood: {} events from {n_rows} rows", spot.len());
    let perp =
        event_mapper::map_okx_perp(frame, vike_model::Venue::Okx, INSTRUMENT, contract, &table());
    prop_assert!(perp.len() <= bound, "perp flood: {} events from {n_rows} rows", perp.len());
    let one = event_mapper::map_okx_order(frame, vike_model::Venue::Okx, INSTRUMENT, &table());
    prop_assert!(one.len() <= 2, "one row flooded: {} events", one.len());
    Ok(())
}

/// Every REST-body text decoder of the reconcile client on one body.
pub fn drive_reconcile_text(body: &str, contract: f64) {
    let _ = reconcile::parse_orders_pending(
        body,
        contract,
        &vike_order_sessions::test_support::table(),
    );
    let _ = reconcile::parse_fills(body, contract, &vike_order_sessions::test_support::table());
    let _ = reconcile::parse_positions(body, INSTRUMENT, contract);
    let _ = reconcile::parse_balance(body);
    let _ = reconcile::parse_commission_rate(body);
}

/// Every exec-plane `Value` decoder on one payload.
pub fn drive_execution_value(v: &Value, contract: f64) {
    let _ = reconcile::parse_mgn_mode(v);
    let _ = identity::parse_account_identity(v);
    let _ = parse_okx_perp_instruments(v);
    let _ = unwrap_okx(v.clone());
    for event in ["login", "subscribe", "error", ""] {
        let _ = ws_auth::match_event_ack(v, event);
    }
    let empty = Value::Null;
    let _ =
        resync::map_okx_history(v, &empty, vike_model::Venue::Okx, INSTRUMENT, contract, &table());
    let _ =
        resync::map_okx_history(&empty, v, vike_model::Venue::Okx, INSTRUMENT, contract, &table());
    let _ = resync::map_okx_history(v, v, vike_model::Venue::Okx, INSTRUMENT, contract, &table());
    if let Some(bills) = v.as_array() {
        let _ = funding::decode_okx_funding_bills(bills, vike_model::Venue::Okx, INSTRUMENT);
    }
}

/// Answers every request, signed or public, with the same canned body: drives the decoder INSIDE
/// `VenueRestOkx` (`last_price`) that no free function exposes.
pub struct Canned(Value);

impl RestTransportJson for Canned {
    fn signed(
        &self,
        _base_url: &str,
        _path: &str,
        _method: &str,
        _params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        Ok(self.0.clone())
    }

    fn public(
        &self,
        _base_url: &str,
        _path: &str,
        _params: &[(&str, String)],
    ) -> Result<Value, VenueApiError> {
        Ok(self.0.clone())
    }
}

pub fn rest_over(body: Value, contract: f64) -> VenueRestOkx<Canned> {
    VenueRestOkx {
        signer: OkxV5Signer::new(
            &Credentials {
                api_key: "k".to_string().into(),
                api_secret: "s".to_string().into(),
                passphrase: Some("p".to_string().into()),
            },
            || 0,
        ),
        transport: Canned(body),
        base_url: "https://unused.invalid".to_string(),
        symbol: INSTRUMENT.to_string(),
        properties: SymbolProperties {
            tick_size: 0.1,
            step_size: 0.01,
            min_qty: 0.01,
            ..Default::default()
        },
        ct_val: contract,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}
