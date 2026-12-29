//! One aster lane, many symbols (offline): `vike_bridge_core::per_symbol::VenueRestPerSymbol` over aster's
//! clients signs every order, cancel, modify and status query on the ORDER's own symbol with THAT
//! symbol's grid. `crates/bridges/binance/tests/offline/per_symbol.rs` is the full pin of the router
//! (mounted default, fetch once, unknown order client id, failure); this twin proves aster's own wire paths
//! (`/fapi/v3`, `/api/v3`) and that a failed grid fetch is a terminal rejection. The router records a foreign order
//! by its key, so the cancel and the status query of one go through its key doors.

use std::assert_matches;
use std::sync::{Arc, Mutex};

use vike_aster::execution::rest::perp::VenueRestAsterPerp;
use vike_aster::execution::rest::spot::VenueRestAsterSpot;
use vike_aster::refusals::RefusalAsterOrder;
use vike_binance::execution::rest::per_symbol::refused_no_client;
use vike_bridge_core::execution_drive;
use vike_bridge_core::per_symbol::{ClientFactory, OrderClientIdSymbols, VenueRestPerSymbol};
use vike_bridge_core::refusals::VenueFailure;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::{PreparedRequest, Signer};
use vike_bridge_core::transport::{RestTransport, VenueApiError};
use vike_model::events::Event;
use vike_model::{OrderRequest, SymbolProperties};
use vike_order_sessions::test_support::{key, table};

struct NullSigner;
impl Signer for NullSigner {
    fn prepare(&self, _p: &[(&str, String)], _m: &str, _path: &str) -> PreparedRequest {
        PreparedRequest::default()
    }
}

type Call = (String, String, Vec<(String, String)>);

/// Every signed request `(method, path, params)`, from every client of one router, in order.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<Call>>>);

impl Log {
    fn calls(&self) -> Vec<Call> {
        self.0.lock().unwrap().clone()
    }
}

struct Wire(Log);
impl RestTransport for Wire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<serde_json::Value, VenueApiError> {
        let owned = params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        self.0.0.lock().unwrap().push((method.to_string(), path.to_string(), owned));
        Ok(serde_json::json!({ "orderId": 777, "status": "NEW" }))
    }
    vike_bridge_core::no_public_call!("no public call expected");
}

fn param(call: &Call, key: &str) -> Option<String> {
    call.2.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn grid(tick: f64, step: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: step, ..Default::default() }
}

fn perp(symbol: &str, tick: f64, step: f64, log: &Log) -> VenueRestAsterPerp<NullSigner, Wire> {
    VenueRestAsterPerp {
        signer: NullSigner,
        transport: Wire(log.clone()),
        base_url: "https://unused.invalid".to_string(),
        symbol: symbol.to_string(),
        properties: grid(tick, step),
        leverage: 1.0,
        builder: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn spot(symbol: &str, tick: f64, step: f64, log: &Log) -> VenueRestAsterSpot<NullSigner, Wire> {
    VenueRestAsterSpot {
        signer: NullSigner,
        transport: Wire(log.clone()),
        base_url: "https://unused.invalid".to_string(),
        symbol: symbol.to_string(),
        properties: grid(tick, step),
        base_asset: String::new(),
        builder: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

/// The failure of a factory that could read no grid for `symbol`: production's ([`RefusalAsterOrder::NoGrid`],
/// nothing sent).
fn no_grid(symbol: &str) -> VenueFailure {
    VenueFailure::own(0, RefusalAsterOrder::NoGrid { label: symbol.to_string() })
}

/// Mounted on BTCUSDT (tick 0.1, step 0.001); any other symbol gets an ETHUSDT-style client (tick
/// 0.01, step 0.01), or fails as a grid read that found none ([`no_grid`]) when `grid_fetch_ok` is false.
fn router<R: VenueRest + 'static>(
    log: &Log,
    grid_fetch_ok: bool,
    build: fn(&str, f64, f64, &Log) -> R,
) -> VenueRestPerSymbol<R> {
    let factory_log = log.clone();
    let make: ClientFactory<R> = Box::new(move |symbol: &str| {
        if grid_fetch_ok {
            Ok(build(symbol, 0.01, 0.01, &factory_log))
        } else {
            Err(no_grid(symbol))
        }
    });
    VenueRestPerSymbol::new(
        "BTCUSDT",
        build("BTCUSDT", 0.1, 0.001, log),
        make,
        Arc::new(OrderClientIdSymbols::default()),
        refused_no_client,
    )
}

fn limit(order_client_id: &str, symbol: &str) -> OrderRequest {
    execution_drive::limit(vike_model::Venue::Aster, order_client_id, symbol, 1.239, 2500.126)
}

fn wire(calls: &[Call]) -> Vec<(&str, &str)> {
    calls.iter().map(|c| (c.0.as_str(), c.1.as_str())).collect()
}

#[test]
fn a_foreign_perp_order_lifecycle_uses_its_own_symbol_and_grid() {
    let log = Log::default();
    let r = router(&log, true, perp);
    let order = limit("c1", "ETHUSDT");
    let events = r.submit_order(&order, &table());
    assert_matches!(events.last(), Some(Event::OrderAccepted(_)));
    r.cancel_order(key("c1"), &table()).expect("cancel");
    assert_matches!(
        r.modify_order(&order, &table(), Some(1.239), Some(2500.126)).as_slice(),
        [Event::OrderModified(_)]
    );
    r.confirm_order(key("c1"), &table(), 7);

    let calls = log.calls();
    assert_eq!(
        wire(&calls),
        [
            ("POST", "/fapi/v3/order"),
            ("DELETE", "/fapi/v3/order"),
            ("PUT", "/fapi/v3/order"),
            ("GET", "/fapi/v3/order")
        ]
    );
    for c in &calls {
        assert_eq!(param(c, "symbol").as_deref(), Some("ETHUSDT"), "{} {}", c.0, c.1);
    }
    for c in [&calls[0], &calls[2]] {
        assert_eq!(param(c, "quantity").as_deref(), Some("1.23"));
        assert_eq!(param(c, "price").as_deref(), Some("2500.12"));
    }
}

#[test]
fn a_foreign_spot_order_lifecycle_uses_its_own_symbol_and_grid() {
    let log = Log::default();
    let r = router(&log, true, spot);
    r.submit_order(&limit("c1", "ETHUSDT"), &table());
    r.cancel_order(key("c1"), &table()).expect("cancel");
    r.confirm_order(key("c1"), &table(), 7);
    let calls = log.calls();
    assert_eq!(
        wire(&calls),
        [("POST", "/api/v3/order"), ("DELETE", "/api/v3/order"), ("GET", "/api/v3/order")]
    );
    for c in &calls {
        assert_eq!(param(c, "symbol").as_deref(), Some("ETHUSDT"), "{}", c.1);
    }
    assert_eq!(param(&calls[0], "quantity").as_deref(), Some("1.23"));
    assert_eq!(param(&calls[0], "price").as_deref(), Some("2500.12"));
}

#[test]
fn the_mounted_symbol_is_unchanged_and_a_failed_grid_fetch_signs_nothing() {
    let log = Log::default();
    let r = router(&log, false, perp);
    r.submit_order(&limit("m1", "BTCUSDT"), &table());
    let calls = log.calls();
    assert_eq!(param(&calls[0], "symbol").as_deref(), Some("BTCUSDT"));
    assert_eq!(param(&calls[0], "quantity").as_deref(), Some("1.239"));
    assert_eq!(param(&calls[0], "price").as_deref(), Some("2500.1"));

    let events = r.submit_order(&limit("c1", "ETHUSDT"), &table());
    assert_eq!(events.len(), 2, "{events:?}");
    // the factory's own refusal, nothing sent: each door carries it as its `error`
    let why = RefusalAsterOrder::NoGrid { label: "ETHUSDT".to_string() };
    assert_eq!(
        why.to_string(),
        "aster: cannot sign \"ETHUSDT\": exchangeInfo has no usable grid for it (unknown symbol, or the venue was \
         unreachable); the order was not sent"
    );
    let error = why.checked_error();
    assert!(error.is_some(), "{why:?} renders back to its words");
    match &events[1] {
        Event::OrderRejected(reject) => {
            assert_eq!(reject.order_client_id, key("c1"));
            assert_eq!(
                reject.error.map(vike_errors::NestedError::written),
                error,
                "the grid read's refusal, not sent"
            );
        }
        other => panic!("expected a terminal OrderRejected, got {other:?}"),
    }
    let failure = r.cancel_order_typed(key("c1"), &table()).expect_err("no client, so no cancel");
    assert_eq!(failure, no_grid("ETHUSDT"));
    assert_matches!(
        vike_bridge_core::rest::cancel_rejected_by(key("c1"), &failure),
        Event::OrderCancelRejected(c) if c.error.map(vike_errors::NestedError::written) == error
    );
    assert_matches!(
        r.modify_order(&limit("c1", "ETHUSDT"), &table(), Some(1.0), None).as_slice(),
        [Event::OrderModifyRejected(m)] if m.error.map(vike_errors::NestedError::written) == error
    );
    assert_eq!(log.calls().len(), 1, "nothing signed for the refused order");
}
