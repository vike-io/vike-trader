//! One binance lane, many symbols (offline): [`VenueRestPerSymbol`] signs every order, cancel, modify and
//! status query on the ORDER's own symbol with THAT symbol's price/qty grid. A fake transport records
//! the wire params; the mounted symbol (BTCUSDT, tick 0.1 / step 0.001) is the default for an order
//! on it or with no symbol, and a symbol whose grid cannot be fetched is a terminal `OrderRejected`
//! with nothing signed. Perp and spot are separate clients of the same router type.
//! `crates/bridges/aster/tests/offline/per_symbol.rs` is this file's aster twin.

use std::assert_matches;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use vike_binance::execution::rest::per_symbol::refused_no_client;
use vike_binance::execution::rest::perp::VenueRestBinancePerp;
use vike_binance::execution::rest::spot::VenueRestBinanceSpot;
use vike_binance::refusals::RefusalBinanceOrder;
use vike_bridge_core::execution_drive;
use vike_bridge_core::per_symbol::{ClientFactory, OrderClientIdSymbols, VenueRestPerSymbol};
use vike_bridge_core::refusals::VenueFailure;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::Signer;
use vike_bridge_core::transport::{RestTransport, VenueApiError};
use vike_model::events::Event;
use vike_model::{OrderRequest, SymbolProperties};
use vike_order_sessions::test_support::{key, keys, table};

use crate::time_in_force_gate::NullSigner;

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

fn perp(symbol: &str, tick: f64, step: f64, log: &Log) -> VenueRestBinancePerp<NullSigner, Wire> {
    VenueRestBinancePerp {
        link_id: None,
        signer: NullSigner,
        transport: Wire(log.clone()),
        base_url: "https://unused.invalid".to_string(),
        ty: vike_venues::venue_urls::UrlType::Live,
        margining: vike_model::Margining::Linear,
        algo_order_client_ids: Default::default(),
        symbol: symbol.to_string(),
        properties: grid(tick, step),
        leverage: 1.0,
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn spot(symbol: &str, tick: f64, step: f64, log: &Log) -> VenueRestBinanceSpot<NullSigner, Wire> {
    VenueRestBinanceSpot {
        link_id: None,
        signer: NullSigner,
        transport: Wire(log.clone()),
        base_url: "https://unused.invalid".to_string(),
        symbol: symbol.to_string(),
        properties: grid(tick, step),
        base_asset: String::new(),
        sessions: vike_order_sessions::test_support::table(),
    }
}

/// The failure of a factory that could read no grid for `symbol`: production's ([`RefusalBinanceOrder::NoGrid`],
/// nothing sent).
fn no_grid(symbol: &str) -> VenueFailure {
    VenueFailure::own(0, RefusalBinanceOrder::NoGrid { label: symbol.to_string() })
}

/// A router mounted on BTCUSDT (tick 0.1, step 0.001) whose factory builds an ETHUSDT-style client
/// (tick 0.01, step 0.01) for any other symbol, or fails as a grid read that found none ([`no_grid`]).
fn router<R: VenueRest + 'static>(
    log: &Log,
    fetches: &Arc<AtomicUsize>,
    grid_fetch_ok: bool,
    build: fn(&str, f64, f64, &Log) -> R,
) -> VenueRestPerSymbol<R> {
    let (factory_log, fetches) = (log.clone(), fetches.clone());
    let make: ClientFactory<R> = Box::new(move |symbol: &str| {
        fetches.fetch_add(1, Ordering::SeqCst);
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
    execution_drive::limit(vike_model::Venue::Binance, order_client_id, symbol, 1.239, 2500.126)
}

/// The router names the foreign symbols a command touched (what the gap-sentinel replays, beside the mounted
/// one), once each and upper-cased; the mounted symbol and an order client id it never saw name nothing; a drain starts
/// the list again. (binance and aster share this router.)
#[test]
fn the_router_records_the_foreign_symbols_a_command_named() {
    let log = Log::default();
    let order_client_ids = Arc::new(OrderClientIdSymbols::default());
    let factory_log = log.clone();
    let make: ClientFactory<VenueRestBinancePerp<NullSigner, Wire>> =
        Box::new(move |symbol: &str| Ok(perp(symbol, 0.01, 0.01, &factory_log)));
    let r = VenueRestPerSymbol::new(
        "BTCUSDT",
        perp("BTCUSDT", 0.1, 0.001, &log),
        make,
        Arc::clone(&order_client_ids),
        refused_no_client,
    );
    r.submit_order(&limit("c1", "BTCUSDT"), &table());
    r.submit_order(&limit("c2", "ethusdt.p"), &table());
    r.submit_order(&limit("c3", "ETHUSDT.P"), &table());
    let _ = r.cancel_order(key("c2"), &table());
    let _ = r.cancel_order(key("never-seen"), &table());
    assert_eq!(order_client_ids.take_touched(), ["ETHUSDT.P"]);
    assert!(order_client_ids.take_touched().is_empty(), "a drain starts the list again");
    let _ = r.cancel_order(key("c2"), &table());
    assert_eq!(
        order_client_ids.take_touched(),
        ["ETHUSDT.P"],
        "a cancel of a foreign order names its symbol"
    );
}

#[test]
fn a_foreign_perp_order_is_signed_on_its_own_symbol_and_grid() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true, perp);
    let events = r.submit_order(&limit("c1", "ETHUSDT"), &table());
    assert_matches!(events.last(), Some(Event::OrderAccepted(a)) if a.order_client_id == key("c1"));
    let calls = log.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!((calls[0].0.as_str(), calls[0].1.as_str()), ("POST", "/fapi/v1/order"));
    assert_eq!(param(&calls[0], "symbol").as_deref(), Some("ETHUSDT"));
    assert_eq!(param(&calls[0], "quantity").as_deref(), Some("1.23"), "ETH step, not BTC's");
    assert_eq!(param(&calls[0], "price").as_deref(), Some("2500.12"), "ETH tick, not BTC's");
}

#[test]
fn a_foreign_spot_order_is_signed_on_its_own_symbol_and_grid() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true, spot);
    let order = limit("c1", "ETHUSDT");
    let events = r.submit_order(&order, &table());
    assert_matches!(events.last(), Some(Event::OrderAccepted(_)));
    r.cancel_order(key("c1"), &table()).expect("cancel");
    r.confirm_order(key("c1"), &table(), 7);
    let calls = log.calls();
    let wire: Vec<(&str, &str)> = calls.iter().map(|c| (c.0.as_str(), c.1.as_str())).collect();
    assert_eq!(
        wire,
        [("POST", "/api/v3/order"), ("DELETE", "/api/v3/order"), ("GET", "/api/v3/order")]
    );
    for c in &calls {
        assert_eq!(param(c, "symbol").as_deref(), Some("ETHUSDT"), "{}", c.1);
    }
    assert_eq!(param(&calls[0], "quantity").as_deref(), Some("1.23"));
    assert_eq!(param(&calls[0], "price").as_deref(), Some("2500.12"));
}

#[test]
fn the_mounted_symbol_and_an_empty_symbol_stay_on_the_mounted_client() {
    let log = Log::default();
    let fetches = Arc::new(AtomicUsize::new(0));
    let r = router(&log, &fetches, true, perp);
    r.submit_order(&limit("c1", "BTCUSDT"), &table());
    r.submit_order(&limit("c2", ""), &table());
    r.submit_order(&limit("c3", "btcusdt"), &table());
    let calls = log.calls();
    assert_eq!(calls.len(), 3);
    for c in &calls {
        assert_eq!(param(c, "symbol").as_deref(), Some("BTCUSDT"));
        assert_eq!(param(c, "quantity").as_deref(), Some("1.239"));
        assert_eq!(param(c, "price").as_deref(), Some("2500.1"));
    }
    assert_eq!(fetches.load(Ordering::SeqCst), 0, "the mounted path never asks for a grid");
}

#[test]
fn a_symbols_grid_is_fetched_once() {
    let log = Log::default();
    let fetches = Arc::new(AtomicUsize::new(0));
    let r = router(&log, &fetches, true, perp);
    r.submit_order(&limit("c1", "ETHUSDT"), &table());
    r.submit_order(&limit("c2", "ETHUSDT"), &table());
    r.submit_order(&limit("c3", "ethusdt"), &table());
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    assert_eq!(log.calls().len(), 3);
}

#[test]
fn cancel_modify_and_status_of_a_foreign_perp_order_use_its_symbol() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true, perp);
    let order = limit("c1", "ETHUSDT");
    r.submit_order(&order, &table());

    r.cancel_order(key("c1"), &table()).expect("cancel");
    let events = r.modify_order(&order, &table(), Some(1.239), Some(2500.126));
    assert_matches!(events.as_slice(), [Event::OrderModified(_)]);
    r.confirm_order(key("c1"), &table(), 7);

    let calls = log.calls();
    let wire: Vec<(&str, &str)> = calls.iter().map(|c| (c.0.as_str(), c.1.as_str())).collect();
    assert_eq!(
        wire,
        [
            ("POST", "/fapi/v1/order"),
            ("DELETE", "/fapi/v1/order"),
            ("PUT", "/fapi/v1/order"),
            ("GET", "/fapi/v1/order")
        ]
    );
    for c in &calls {
        assert_eq!(param(c, "symbol").as_deref(), Some("ETHUSDT"), "{} {}", c.0, c.1);
    }
    let modify = &calls[2];
    assert_eq!(param(modify, "quantity").as_deref(), Some("1.23"));
    assert_eq!(param(modify, "price").as_deref(), Some("2500.12"));
}

/// After a restart a foreign perp order's CANCEL (and status) must not need `exchangeInfo`: with the
/// grid fetch DOWN the cancel still reaches the venue on the order's own symbol and the grid factory
/// is never asked again, so HALT's cancel over several uncached symbols costs no fetch each.
#[test]
fn a_foreign_cancel_and_status_succeed_with_the_grid_fetch_down() {
    let log = Log::default();
    let fetches = Arc::new(AtomicUsize::new(0));
    let light_log = log.clone();
    let light: ClientFactory<VenueRestBinancePerp<NullSigner, Wire>> =
        Box::new(move |symbol: &str| Ok(perp(&symbol.to_uppercase(), 0.01, 0.01, &light_log)));
    let r = router(&log, &fetches, false, perp).with_light_factory(light);
    // The order client id map knows the symbol (as `adopt_restored` teaches it after a restart); the submit is
    // refused because its grid fetch fails, which is what makes the fetch "down".
    let events = r.submit_order(&limit("c1", "ETHUSDT"), &table());
    assert_matches!(events.last(), Some(Event::OrderRejected(_)));
    assert_eq!(fetches.load(Ordering::SeqCst), 1);

    r.cancel_order(key("c1"), &table()).expect("the cancel needs no grid");
    r.confirm_order(key("c1"), &table(), 7);
    for c in ["c2", "c3"] {
        r.submit_order(&limit(c, "ETHUSDT"), &table());
    }
    r.cancel_batch(&keys(&["c1", "c2", "c3"]), &table()).expect("batch cancel");

    let calls = log.calls();
    let wire: Vec<(&str, &str)> = calls.iter().map(|c| (c.0.as_str(), c.1.as_str())).collect();
    assert_eq!(
        wire,
        [
            ("DELETE", "/fapi/v1/order"),
            ("GET", "/fapi/v1/order"),
            ("DELETE", "/fapi/v1/order"),
            ("DELETE", "/fapi/v1/order"),
            ("DELETE", "/fapi/v1/order")
        ],
        "{calls:?}"
    );
    for c in &calls {
        assert_eq!(param(c, "symbol").as_deref(), Some("ETHUSDT"), "{} {}", c.0, c.1);
    }
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "the grid factory was never asked again");
}

#[test]
fn an_order_client_id_the_router_never_saw_is_cancelled_on_the_mounted_symbol() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true, perp);
    r.cancel_order(key("adopted"), &table()).expect("cancel");
    r.confirm_order(key("adopted"), &table(), 7);
    for c in log.calls() {
        assert_eq!(param(&c, "symbol").as_deref(), Some("BTCUSDT"), "{}", c.1);
    }
}

#[test]
fn a_failed_grid_fetch_is_a_terminal_rejection_and_nothing_is_signed() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), false, perp);
    let events = r.submit_order(&limit("c1", "ETHUSDT"), &table());
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(&events[0], Event::OrderSubmitted(s) if s.order_client_id == key("c1"));
    // the factory's own refusal, nothing sent: each door carries it as its `error`
    let why = RefusalBinanceOrder::NoGrid { label: "ETHUSDT".to_string() };
    assert_eq!(
        why.to_string(),
        "binance: cannot sign \"ETHUSDT\": exchangeInfo has no usable grid for it (unknown symbol, a symbol this \
         account's network does not list (the demo list is shorter than mainnet's, TradFi perpetuals above all), or \
         the venue was unreachable); the order was not sent"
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
    assert!(log.calls().is_empty(), "a mis-signed order is worse than a refused one");

    let err =
        r.cancel_order(key("c1"), &table()).expect_err("no client for the symbol, so no cancel");
    assert_eq!(err.msg, why.to_string());
    let failure = r.cancel_order_typed(key("c1"), &table()).expect_err("the same, typed");
    assert_eq!(failure, no_grid("ETHUSDT"));
    assert_matches!(
        vike_bridge_core::rest::cancel_rejected_by(key("c1"), &failure),
        Event::OrderCancelRejected(c) if c.error.map(vike_errors::NestedError::written) == error
    );
    let modified = r.modify_order(&limit("c1", "ETHUSDT"), &table(), Some(1.0), None);
    assert_matches!(
        modified.as_slice(),
        [Event::OrderModifyRejected(m)] if m.error.map(vike_errors::NestedError::written) == error
    );
    assert!(log.calls().is_empty());
}

/// **An order after the venue made a grid finer is written on the NEW tick and step** (G4): the router borrows each
/// symbol's lent cell (`VenueRestPerSymbol::with_grids`), the mounted one's and a foreign one's, and the next order of
/// each after the lender stored the venue's new grid goes out on it. The clients were built on the old grid; nothing
/// is fetched for the new one.
#[test]
fn an_order_after_a_finer_lent_grid_is_written_on_the_new_tick() {
    use vike_bridge_core::grid_cell::{GridCell, GridLender};
    let (mounted, foreign) = (GridCell::new(grid(0.1, 0.001)), GridCell::new(grid(0.01, 0.01)));
    let cells = [("BTCUSDT", mounted.clone()), ("ETHUSDT", foreign.clone())];
    let lender = GridLender::new(move |symbol| {
        cells
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(symbol))
            .map(|(_, cell)| cell.clone())
            .ok_or_else(|| format!("no cell for {symbol}"))
    });
    let (log, fetches) = (Log::default(), Arc::new(AtomicUsize::new(0)));
    let r = router(&log, &fetches, true, perp).with_grids(lender);
    let price = |at: usize| param(&log.calls()[at], "price");
    let quantity = |at: usize| param(&log.calls()[at], "quantity");

    r.submit_order(&limit("m1", "BTCUSDT"), &table());
    r.submit_order(&limit("f1", "ETHUSDT"), &table());
    assert_eq!((price(0).as_deref(), quantity(0).as_deref()), (Some("2500.1"), Some("1.239")));
    assert_eq!((price(1).as_deref(), quantity(1).as_deref()), (Some("2500.12"), Some("1.23")));

    // The venue made both grids finer; the lender's refresh stored them.
    mounted.store(grid(0.01, 0.001));
    foreign.store(grid(0.001, 0.001));
    r.submit_order(&limit("m2", "BTCUSDT"), &table());
    r.submit_order(&limit("f2", "ETHUSDT"), &table());
    assert_eq!(price(2).as_deref(), Some("2500.12"), "the mounted order on the new tick");
    assert_eq!(
        (price(3).as_deref(), quantity(3).as_deref()),
        (Some("2500.126"), Some("1.239")),
        "the foreign order on the new tick and step"
    );
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "one client built for ETHUSDT, never rebuilt");
}
