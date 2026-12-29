//! One okx account, many instruments (offline): [`VenueRestPerSymbol`] signs every order, cancel, modify
//! and status query on the ORDER's own `instId`, with THAT instrument's tick/lot grid AND its `ctVal`
//! (okx sizes in CONTRACTS, so the contract size is part of the wire). A fake transport records the
//! wire params. The mounted instrument (BTC-USDT-SWAP: ctVal 0.01, tick 0.1, lot 0.01) is the
//! default for an order on it or with no symbol, byte for byte; a foreign instrument (ETH-USDT-SWAP:
//! ctVal 0.1, tick 0.01, lot 0.01) is built by the factory; an instrument whose row cannot be read
//! is a terminal `OrderRejected` with nothing signed. The second half pins the FILL side: a fill of a
//! foreign instrument is converted to base with THAT instrument's `ctVal`, never the mounted one's.
//!
//! A cancel and a status query name the order by key, as the exec thread's do: the router keeps its
//! order -> instrument map by key.

use std::assert_matches;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use vike_bridge_core::execution_drive;
use vike_bridge_core::per_symbol::{ClientFactory, OrderClientIdSymbols, VenueRestPerSymbol};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::SignerJson;
use vike_bridge_core::transport::VenueApiError;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType, SymbolProperties};
use vike_okx::execution::event_mapper::map_okx_perp_by_instrument;
use vike_okx::execution::rest::VenueRestOkx;
use vike_okx::execution::rest::per_symbol::{ContractSizes, refused_no_client};
use vike_okx::refusals::RefusalOkxSign;
use vike_okx::signer::OkxV5Signer;
use vike_order_sessions::test_support::{key, keys, table};
use vike_secrets::credentials::Credentials;

type Call = (String, String, Vec<(String, Value)>);

/// Every signed request, from every client of one router, in order: (path, method, params).
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<Call>>>);

impl Log {
    fn calls(&self) -> Vec<Call> {
        self.0.lock().unwrap().clone()
    }
}

struct Wire(Log);
impl RestTransportJson for Wire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        let owned = params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        self.0.0.lock().unwrap().push((path.to_string(), method.to_string(), owned));
        Ok(json!({
            "code": "0", "msg": "",
            "data": [{ "ordId": "oid-1", "algoId": "algo-1", "sCode": "0" }],
        }))
    }
    vike_bridge_core::no_public_call!();
}

fn param(call: &Call, key: &str) -> Option<String> {
    call.2.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.as_str().map(str::to_string))
}

fn client(instrument: &str, ct_val: f64, tick: f64, lot: f64, log: &Log) -> VenueRestOkx<Wire> {
    VenueRestOkx {
        signer: OkxV5Signer::new(
            &Credentials {
                api_key: "k".to_string().into(),
                api_secret: "s".to_string().into(),
                passphrase: Some("p".to_string().into()),
            },
            || 0,
        ),
        transport: Wire(log.clone()),
        base_url: "https://unused.invalid".to_string(),
        symbol: instrument.to_string(),
        properties: SymbolProperties { tick_size: tick, step_size: lot, ..Default::default() },
        ct_val,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

const BTC: &str = "BTC-USDT-SWAP";
const ETH: &str = "ETH-USDT-SWAP";

/// The refusal of an instrument whose row cannot be read, as the bridge's own factory refuses it (`foreign_rest`).
fn no_row(instrument: &str) -> RefusalOkxSign {
    RefusalOkxSign::NoSwapRow { instrument: instrument.to_string() }
}

/// A router mounted on BTC-USDT-SWAP whose factory builds an ETH-USDT-SWAP client (ctVal 0.1, tick
/// 0.01, lot 0.01) for any other instrument, or fails with [`no_row`].
fn router(
    log: &Log,
    fetches: &Arc<AtomicUsize>,
    row_fetch_ok: bool,
) -> VenueRestPerSymbol<VenueRestOkx<Wire>> {
    let (factory_log, fetches) = (log.clone(), fetches.clone());
    let make: ClientFactory<VenueRestOkx<Wire>> = Box::new(move |instrument: &str| {
        fetches.fetch_add(1, Ordering::SeqCst);
        if row_fetch_ok {
            Ok(client(&instrument.to_uppercase(), 0.1, 0.01, 0.01, &factory_log))
        } else {
            Err(vike_bridge_core::refusals::VenueFailure::own(0, no_row(instrument)))
        }
    });
    VenueRestPerSymbol::new(
        BTC,
        client(BTC, 0.01, 0.1, 0.01, log),
        make,
        Arc::new(OrderClientIdSymbols::default()),
        refused_no_client,
    )
}

fn limit(order_client_id: &str, symbol: &str) -> OrderRequest {
    execution_drive::limit(vike_model::Venue::Okx, order_client_id, symbol, 1.239, 2500.126)
}

/// The router names the foreign instruments a command touched (what the gap-sentinel replays, beside the
/// mounted one), once each and upper-cased; the mounted instrument and an order client id it never saw name nothing; a
/// drain starts the list again.
#[test]
fn the_router_records_the_foreign_instruments_a_command_named() {
    let log = Log::default();
    let order_client_ids = Arc::new(OrderClientIdSymbols::default());
    let factory_log = log.clone();
    let make: ClientFactory<VenueRestOkx<Wire>> = Box::new(move |instrument: &str| {
        Ok(client(&instrument.to_uppercase(), 0.1, 0.01, 0.01, &factory_log))
    });
    let r = VenueRestPerSymbol::new(
        BTC,
        client(BTC, 0.01, 0.1, 0.01, &log),
        make,
        Arc::clone(&order_client_ids),
        refused_no_client,
    );
    r.submit_order(&limit("c1", BTC), &table());
    r.submit_order(&limit("c2", "eth-usdt-swap"), &table());
    r.submit_order(&limit("c3", ETH), &table());
    let _ = r.cancel_order(key("c2"), &table());
    let _ = r.cancel_order(key("never-seen"), &table());
    assert_eq!(order_client_ids.take_touched(), [ETH]);
    assert!(order_client_ids.take_touched().is_empty(), "a drain starts the list again");
    let _ = r.cancel_order(key("c2"), &table());
    assert_eq!(
        order_client_ids.take_touched(),
        [ETH],
        "a cancel of a foreign order names its instrument"
    );
}

#[test]
fn a_foreign_instrument_is_signed_on_its_own_instid_grid_and_contract_size() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true);
    let events = r.submit_order(&limit("c1", ETH), &table());
    assert_matches!(events.last(), Some(Event::OrderAccepted(a)) if a.order_client_id == key("c1"));
    let calls = log.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].0, "/api/v5/trade/order");
    assert_eq!(param(&calls[0], "instId").as_deref(), Some(ETH));
    // 1.239 base / ctVal 0.1 = 12.39 contracts (BTC's 0.01 would have sent 123.90)
    assert_eq!(param(&calls[0], "sz").as_deref(), Some("12.39"), "ETH ctVal 0.1, not BTC's 0.01");
    assert_eq!(param(&calls[0], "px").as_deref(), Some("2500.12"), "ETH tick 0.01, not 0.1");
}

#[test]
fn the_mounted_instrument_and_an_empty_symbol_stay_on_the_mounted_client() {
    let log = Log::default();
    let fetches = Arc::new(AtomicUsize::new(0));
    let r = router(&log, &fetches, true);
    r.submit_order(&limit("c1", BTC), &table());
    r.submit_order(&limit("c2", ""), &table());
    r.submit_order(&limit("c3", "btc-usdt-swap"), &table());
    let calls = log.calls();
    assert_eq!(calls.len(), 3);
    for c in &calls {
        assert_eq!(param(c, "instId").as_deref(), Some(BTC));
        assert_eq!(param(c, "sz").as_deref(), Some("123.90"));
        assert_eq!(param(c, "px").as_deref(), Some("2500.1"));
    }
    assert_eq!(fetches.load(Ordering::SeqCst), 0, "the mounted path never asks for a row");
}

#[test]
fn an_instruments_row_is_fetched_once() {
    let log = Log::default();
    let fetches = Arc::new(AtomicUsize::new(0));
    let r = router(&log, &fetches, true);
    r.submit_order(&limit("c1", ETH), &table());
    r.submit_order(&limit("c2", ETH), &table());
    r.submit_order(&limit("c3", "eth-usdt-swap"), &table());
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    assert_eq!(log.calls().len(), 3);
}

#[test]
fn a_foreign_stop_is_an_algo_order_on_its_own_instrument() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true);
    let stop = OrderRequest {
        order_type: OrderType::Stop,
        trigger_price: Some(2400.126),
        reduce_only: true,
        ..limit("s1", ETH)
    };
    r.submit_order(&stop, &table());
    let calls = log.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].0, "/api/v5/trade/order-algo");
    assert_eq!(param(&calls[0], "instId").as_deref(), Some(ETH));
    assert_eq!(param(&calls[0], "sz").as_deref(), Some("12.39"));
    assert_eq!(param(&calls[0], "slTriggerPx").as_deref(), Some("2400.12"));
}

#[test]
fn cancel_modify_and_status_of_a_foreign_order_use_its_instrument() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true);
    let order = limit("c1", ETH);
    r.submit_order(&order, &table());

    r.cancel_order(key("c1"), &table()).expect("cancel");
    let events = r.modify_order(&order, &table(), Some(1.239), Some(2500.126));
    assert_matches!(events.as_slice(), [Event::OrderModified(_)]);
    let status = r.confirm_order(key("c1"), &table(), 7);
    assert_matches!(status.as_slice(), [Event::OrderAccepted(_)]);

    let calls = log.calls();
    let paths: Vec<&str> = calls.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/api/v5/trade/order",
            "/api/v5/trade/cancel-order",
            "/api/v5/trade/amend-order",
            "/api/v5/trade/order"
        ]
    );
    assert_eq!(calls[3].1, "GET", "the status query is the by-clOrdId GET");
    for c in &calls {
        assert_eq!(param(c, "instId").as_deref(), Some(ETH), "{}", c.0);
    }
    let modify = &calls[2];
    assert_eq!(param(modify, "newSz").as_deref(), Some("12.39"));
    assert_eq!(param(modify, "newPx").as_deref(), Some("2500.12"));
}

/// A router like [`router`] with a LIGHT factory (no grid fetch) for cancel and status.
fn router_with_light(
    log: &Log,
    fetches: &Arc<AtomicUsize>,
    row_fetch_ok: bool,
) -> VenueRestPerSymbol<VenueRestOkx<Wire>> {
    let light_log = log.clone();
    let light: ClientFactory<VenueRestOkx<Wire>> = Box::new(move |instrument: &str| {
        Ok(client(&instrument.to_uppercase(), 0.1, 0.01, 0.01, &light_log))
    });
    router(log, fetches, row_fetch_ok).with_light_factory(light)
}

/// After a restart a foreign order's CANCEL (and status) must not need `public/instruments`: with the
/// grid fetch DOWN the cancel still reaches the venue on the order's own instrument, the factory is
/// never asked for it, and HALT's cancel over several uncached instruments costs no fetch each. A
/// submit still needs the grid and is still refused.
#[test]
fn a_foreign_cancel_and_status_succeed_with_the_grid_fetch_down() {
    let log = Log::default();
    let fetches = Arc::new(AtomicUsize::new(0));
    let r = router_with_light(&log, &fetches, false);
    // The order client id map knows the instrument (as `adopt_restored` teaches it after a restart); the
    // submit itself is refused (its grid fetch fails), which is what makes the fetch "down".
    let events = r.submit_order(&limit("c1", ETH), &table());
    assert_matches!(events.last(), Some(Event::OrderRejected(_)));
    assert_eq!(fetches.load(Ordering::SeqCst), 1);

    r.cancel_order(key("c1"), &table()).expect("the cancel needs no grid");
    assert_matches!(r.confirm_order(key("c1"), &table(), 7).as_slice(), [Event::OrderAccepted(_)]);
    let calls = log.calls();
    let paths: Vec<&str> = calls.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(paths, ["/api/v5/trade/cancel-order", "/api/v5/trade/order"], "{calls:?}");
    for c in &calls {
        assert_eq!(param(c, "instId").as_deref(), Some(ETH), "{}", c.0);
    }
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "the factory was not asked again");

    // The batch HALT sends: every foreign id cancels, none waits for a fetch.
    for c in ["c2", "c3"] {
        r.submit_order(&limit(c, ETH), &table());
    }
    let before = fetches.load(Ordering::SeqCst);
    r.cancel_batch(&keys(&["c1", "c2", "c3"]), &table()).expect("batch cancel");
    assert_eq!(fetches.load(Ordering::SeqCst), before);
}

#[test]
fn an_order_client_id_the_router_never_saw_is_cancelled_on_the_mounted_instrument() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), true);
    r.cancel_order(key("adopted"), &table()).expect("cancel");
    r.confirm_order(key("adopted"), &table(), 7);
    for c in log.calls() {
        assert_eq!(param(&c, "instId").as_deref(), Some(BTC), "{}", c.0);
    }
}

#[test]
fn a_failed_row_fetch_is_a_terminal_rejection_and_nothing_is_signed() {
    let log = Log::default();
    let r = router(&log, &Arc::default(), false);
    let events = r.submit_order(&limit("c1", ETH), &table());
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(&events[0], Event::OrderSubmitted(s) if s.order_client_id == key("c1"));
    match &events[1] {
        Event::OrderRejected(reject) => {
            assert_eq!(reject.order_client_id, key("c1"));
            let want = no_row(ETH).checked_error();
            assert!(want.is_some());
            assert_eq!(
                reject.error.map(vike_errors::NestedError::written),
                want,
                "the factory's refusal, NOT sent"
            );
        }
        other => panic!("expected a terminal OrderRejected, got {other:?}"),
    }
    assert!(log.calls().is_empty(), "a mis-sized order is worse than a refused one");

    let err = r
        .cancel_order(key("c1"), &table())
        .expect_err("no client for the instrument, so no cancel");
    assert_eq!(err.msg, no_row(ETH).to_string());
    let modified = r.modify_order(&limit("c1", ETH), &table(), Some(1.0), None);
    assert_matches!(modified.as_slice(), [Event::OrderModifyRejected(_)]);
    assert!(log.calls().is_empty());
}

// ---------------------------------------------------------------------------------------------
// The fill side: contracts -> base uses the FILLED instrument's ctVal.

/// One `orders`-channel frame carrying a partial fill of `fill_sz` CONTRACTS on `instrument`.
fn fill_frame(instrument: &str, fill_sz: &str) -> Value {
    json!({
        "arg": { "channel": "orders", "instType": "SWAP" },
        "data": [{
            "instId": instrument, "clOrdId": "c1", "ordId": "o1", "tradeId": "t1",
            "fillSz": fill_sz, "fillPx": "2500", "fillFee": "-0.1", "fillFeeCcy": "USDT",
            "side": "buy", "state": "partially_filled", "sz": "50", "accFillSz": fill_sz,
            "execType": "T", "posSide": "net", "fillTime": "1700000000000",
        }],
    })
}

fn fill_qty(events: &[Event]) -> Vec<f64> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f.last_qty),
            _ => None,
        })
        .collect()
}

/// BTC mounted (ctVal 0.01), ETH registered (ctVal 0.1).
fn sizes() -> ContractSizes {
    let s = ContractSizes::new(BTC, 0.01);
    s.register(ETH, 0.1);
    s
}

#[test]
fn a_foreign_fill_is_converted_with_its_own_contract_size() {
    let s = sizes();
    let load = || -> Option<f64> { panic!("a registered instrument needs no fetch") };
    let eth = map_okx_perp_by_instrument(
        &fill_frame(ETH, "12"),
        vike_model::Venue::Okx,
        BTC,
        |i| s.get_or_load(i, load),
        &table(),
    );
    let btc = map_okx_perp_by_instrument(
        &fill_frame(BTC, "12"),
        vike_model::Venue::Okx,
        BTC,
        |i| s.get_or_load(i, load),
        &table(),
    );
    assert_eq!(fill_qty(&eth).len(), 1);
    assert!((fill_qty(&eth)[0] - 1.2).abs() < 1e-12, "12 ETH contracts * 0.1 = 1.2 base");
    assert!((fill_qty(&btc)[0] - 0.12).abs() < 1e-12, "12 BTC contracts * 0.01 = 0.12 base");
    match &eth[0] {
        Event::Fill(f) => assert_eq!(f.symbol.as_str(), ETH, "the fill names its instrument"),
        other => panic!("expected the bare Fill first, got {other:?}"),
    }
}

#[test]
fn an_unregistered_instrument_is_loaded_once_and_remembered() {
    let s = ContractSizes::new(BTC, 0.01);
    let loads = AtomicUsize::new(0);
    let load = || {
        loads.fetch_add(1, Ordering::SeqCst);
        Some(1000.0)
    };
    assert_eq!(s.get_or_load("DOGE-USDT-SWAP", load), Some(1000.0));
    assert_eq!(s.get_or_load("doge-usdt-swap", load), Some(1000.0));
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    // the mounted instrument never loads
    assert_eq!(s.get_or_load(BTC, || panic!("mounted")), Some(0.01));
}

#[test]
fn a_fill_whose_contract_size_cannot_be_read_is_dropped_never_mis_sized() {
    let s = ContractSizes::new(BTC, 0.01);
    let events = map_okx_perp_by_instrument(
        &fill_frame(ETH, "12"),
        vike_model::Venue::Okx,
        BTC,
        |i| s.get_or_load(i, || None),
        &table(),
    );
    assert!(
        events.is_empty(),
        "a fill scaled by another instrument's ctVal is wrong money: {events:?}"
    );
    // a lifecycle row (no fill) of the same unknown instrument still passes: it carries no size
    let mut live = fill_frame(ETH, "0");
    live["data"][0]["state"] = json!("live");
    live["data"][0]["tradeId"] = json!("");
    let events = map_okx_perp_by_instrument(
        &live,
        vike_model::Venue::Okx,
        BTC,
        |i| s.get_or_load(i, || None),
        &table(),
    );
    assert_matches!(events.as_slice(), [Event::OrderAccepted(_)]);
}

#[test]
fn the_mounted_wrapper_is_unchanged() {
    // `map_okx_perp` (the pinned parity entry) still scales every row by the ONE ctVal it is given.
    let events = vike_okx::execution::event_mapper::map_okx_perp(
        &fill_frame(BTC, "12"),
        vike_model::Venue::Okx,
        BTC,
        0.01,
        &table(),
    );
    assert!((fill_qty(&events)[0] - 0.12).abs() < 1e-12);
}

// ---------------------------------------------------------------------------------------------
// A contract value the venue changes (G4): the lent cell carries it to the order and to its fill.

/// A lent cell of okx's row as the gatewayhub holds it: the CONTRACTS grid and `contract_size` = `ctVal x ctMult`.
fn cell_row(tick: f64, lot: f64, contract_value: f64) -> SymbolProperties {
    SymbolProperties {
        tick_size: tick,
        step_size: lot,
        contract_size: contract_value,
        ..Default::default()
    }
}

/// **An order is sized on the contract value its lent cell states, and a value the venue changed is picked up**
/// (G4): the clients were built on their rows' `ctVal` (BTC 0.01, ETH 0.1); the venue then made each contract ten
/// times bigger and the lender's refresh stored the rows, so the next order of each sends a tenth of the contracts,
/// with no row read, and a fill comes back converted by the value its order was signed on.
#[test]
fn an_order_and_its_fill_follow_a_contract_value_the_venue_changed() {
    use vike_bridge_core::grid_cell::{GridCell, GridLender};
    let (btc_user, eth_user) = (crate::user(BTC), crate::user(ETH));
    let (btc_cell, eth_cell) =
        (GridCell::new(cell_row(0.1, 0.01, 0.01)), GridCell::new(cell_row(0.01, 0.01, 0.1)));
    let cells = [(btc_user.clone(), btc_cell.clone()), (eth_user.clone(), eth_cell.clone())];
    let lender = GridLender::new(move |symbol| {
        cells
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(symbol))
            .map(|(_, cell)| cell.clone())
            .ok_or_else(|| format!("no cell for {symbol}"))
    });
    let sizes = Arc::new(ContractSizes::new(BTC, 0.01));
    let (log, fetches) = (Log::default(), Arc::new(AtomicUsize::new(0)));
    let (factory_log, factory_fetches) = (log.clone(), fetches.clone());
    let make: ClientFactory<VenueRestOkx<Wire>> = Box::new(move |user: &str| {
        factory_fetches.fetch_add(1, Ordering::SeqCst);
        let inst = vike_okx::instrument::inst_id_of(user)
            .map_err(|why| vike_bridge_core::refusals::VenueFailure::own(0, why))?;
        Ok(client(&inst, 0.1, 0.01, 0.01, &factory_log))
    });
    let r = VenueRestPerSymbol::new(
        btc_user.as_str(),
        client(BTC, 0.01, 0.1, 0.01, &log),
        make,
        Arc::default(),
        refused_no_client,
    )
    .with_grids(sizes.lending(lender));
    let sz = |at: usize| param(&log.calls()[at], "sz");

    r.submit_order(&limit("m1", &btc_user), &table());
    r.submit_order(&limit("f1", &eth_user), &table());
    assert_eq!(sz(0).as_deref(), Some("123.90"), "1.239 BTC / ctVal 0.01");
    assert_eq!(sz(1).as_deref(), Some("12.39"), "1.239 ETH / ctVal 0.1");

    btc_cell.store(cell_row(0.1, 0.01, 0.1));
    eth_cell.store(cell_row(0.01, 0.01, 1.0));
    r.submit_order(&limit("m2", &btc_user), &table());
    r.submit_order(&limit("f2", &eth_user), &table());
    assert_eq!(sz(2).as_deref(), Some("12.39"), "1.239 BTC / the new 0.1, not 123.90 of them");
    assert_eq!(sz(3).as_deref(), Some("1.23"), "1.239 ETH / the new 1.0, on the 0.01 lot");
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "one ETH client, never rebuilt");

    let fill = |instrument: &str| {
        fill_qty(&map_okx_perp_by_instrument(
            &fill_frame(instrument, "12"),
            vike_model::Venue::Okx,
            BTC,
            |i| sizes.get_or_load(i, || panic!("a lent instrument reads no row")),
            &table(),
        ))
    };
    assert!((fill(ETH)[0] - 12.0).abs() < 1e-12, "12 ETH contracts x the new 1.0, not x 0.1");
    assert!((fill(BTC)[0] - 1.2).abs() < 1e-12, "12 BTC contracts x the new 0.1, not x 0.01");
    assert!((sizes.mounted() - 0.1).abs() < 1e-15, "the replays size the mounted fills alike");
}

/// A lent cell moves no factor that is not a linear contract's: a coin-margined contract's cell states its value in
/// DOLLARS (its engine counts contracts, factor 1.0) and a spot pair's states none (it counts the base).
#[test]
fn a_coin_margined_contract_and_a_spot_pair_keep_their_factor_under_a_lent_cell() {
    use vike_bridge_core::grid_cell::GridBorrower;
    vike_okx::instrument::kept_list_for_tests();
    let mut coin = client("BTC-USD-SWAP", 1.0, 0.1, 1.0, &Log::default());
    coin.regrid(cell_row(0.1, 1.0, 100.0));
    assert_eq!(coin.to_contracts(3.0), 3.0, "3 contracts stay 3, never 0.03");
    let mut spot = client("BTC-USDT", 1.0, 0.1, 0.00001, &Log::default());
    spot.regrid(cell_row(0.1, 0.00001, 0.0));
    assert_eq!(spot.ct_val, 1.0);
    let mut linear = client(BTC, 0.01, 0.1, 0.01, &Log::default());
    linear.regrid(cell_row(0.1, 0.01, 0.1));
    assert_eq!(linear.ct_val, 0.1, "a linear contract takes its cell's value");
}

// ---------------------------------------------------------------------------------------------
// An instrument whose row cannot be read costs ONE blocking fetch, not one per order or per fill.

#[test]
fn a_failed_row_fetch_is_remembered_so_a_burst_costs_one_fetch() {
    let log = Log::default();
    let fetches = Arc::new(AtomicUsize::new(0));
    let r = router(&log, &fetches, false);
    for n in 0..5 {
        let events = r.submit_order(&limit(&format!("c{n}"), ETH), &table());
        assert_matches!(events.last(), Some(Event::OrderRejected(reject))
            if reject.error.map(vike_errors::NestedError::written) == no_row(ETH).checked_error());
    }
    r.cancel_order(key("c0"), &table()).expect_err("still no client");
    r.confirm_order(key("c0"), &table(), 1);
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "the failure is remembered for a while");
    // the mounted instrument is untouched by a bad neighbour
    assert_matches!(
        r.submit_order(&limit("m", BTC), &table()).last(),
        Some(Event::OrderAccepted(_))
    );
}

#[test]
fn an_unreadable_contract_size_is_not_asked_again_at_once() {
    let s = ContractSizes::new(BTC, 0.01);
    let loads = AtomicUsize::new(0);
    let load = || {
        loads.fetch_add(1, Ordering::SeqCst);
        None
    };
    assert_eq!(s.get_or_load("DOGE-USDT-SWAP", load), None);
    assert_eq!(s.get_or_load("doge-usdt-swap", load), None);
    assert_eq!(s.get_or_load("DOGE-USDT-SWAP", load), None);
    assert_eq!(loads.load(Ordering::SeqCst), 1, "a stalled pump must not re-ask on every fill");
    // another instrument is its own question
    assert_eq!(s.get_or_load("SOL-USDT-SWAP", || Some(1.0)), Some(1.0));
}

// ---------------------------------------------------------------------------------------------
// The fill dedup key: OKX `tradeId` is not promised unique across instruments.

fn trade_ids(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f.trade_id.to_string()),
            Event::OrderFilled(w) => Some(w.fill.trade_id.to_string()),
            Event::OrderPartiallyFilled(w) => Some(w.fill.trade_id.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_fill_of_another_instrument_carries_an_instrument_qualified_trade_id() {
    let s = sizes();
    let ids = |instrument: &str| {
        trade_ids(&map_okx_perp_by_instrument(
            &fill_frame(instrument, "12"),
            vike_model::Venue::Okx,
            BTC,
            |i| s.get_or_load(i, || None),
            &table(),
        ))
    };
    let eth = ids(ETH);
    assert!(!eth.is_empty());
    assert!(eth.iter().all(|t| t == "ETH-USDT-SWAP:t1"), "{eth:?}");
    // the mounted instrument keeps the bare id (resync, reconcile and a restored ledger spell it so)
    let btc = ids(BTC);
    assert!(!btc.is_empty());
    assert!(btc.iter().all(|t| t == "t1"), "{btc:?}");
    assert!(ids("btc-usdt-swap").iter().all(|t| t == "t1"), "the mounted id in any case is bare");
}

/// The measured case (the OKX demo, 2026-10-28): a BTC-USDT-SWAP limit at `80925.93` is held by the engine
/// as `round_to_step`'s `n * tick`, `80925.93000000001`, and the order table printed all of it. The wire
/// never carried it: every price this bridge sends (the submit, the batch's builder, a modify, a stop's
/// trigger) goes through `format_to_step_f`, the Decimal grid multiple, so the venue got and echoed
/// `80925.93` (`tests/fixtures/orders_channel/limit_fine_tick_live.json`'s `px`).
#[test]
fn the_engines_float_noise_in_a_price_never_reaches_the_wire() {
    let log = Log::default();
    // the demo's BTC-USDT-SWAP in 2026: tick 0.01, lot 0.01, ctVal 0.01
    let c = client(BTC, 0.01, 0.01, 0.01, &log);
    let engine_price = 8_092_593.0_f64 * 0.01;
    assert_eq!(engine_price.to_string(), "80925.93000000001", "the value the table printed");
    let venue_row: Value =
        serde_json::from_str(include_str!("../fixtures/orders_channel/limit_fine_tick_live.json"))
            .expect("the capture is JSON");
    assert_eq!(venue_row["data"][0]["px"], "80925.93", "the venue holds the grid multiple");

    for price in [engine_price, 80925.93] {
        let order = OrderRequest { qty: 0.0001, price: Some(price), ..limit("c1", BTC) };
        let built = c.build_order_params(&order, None).expect("a limit builds");
        let px = built.iter().find(|(k, _)| *k == "px").and_then(|(_, v)| v.as_str());
        assert_eq!(px, Some("80925.93"), "the submit's and the batch's builder, price {price}");
        c.modify_order(&"c1".into(), None, Some(price));
        let stop = OrderRequest {
            order_type: OrderType::Stop,
            trigger_price: Some(price),
            reduce_only: true,
            ..order
        };
        c.submit_order(&stop, &table());
    }
    let calls = log.calls();
    let paths: Vec<&str> = calls.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/api/v5/trade/amend-order",
            "/api/v5/trade/order-algo",
            "/api/v5/trade/amend-order",
            "/api/v5/trade/order-algo"
        ]
    );
    for call in &calls {
        let key = if call.0.ends_with("amend-order") { "newPx" } else { "slTriggerPx" };
        assert_eq!(param(call, key).as_deref(), Some("80925.93"), "{}", call.0);
    }
}
