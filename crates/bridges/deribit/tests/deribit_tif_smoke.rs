//! tif step-2 LIVE Deribit smoke (network + testnet creds — run manually):
//!     cargo test -p vike-deribit --test integration -- --ignored --nocapture deribit_tif_smoke::
//!
//! Proves the deribit TIF flip against test.deribit.com on the most liquid BTC option: a
//! far-below LIMIT BUY submitted with IOC then FOK carries the mapped `time_in_force`
//! (`immediate_or_cancel`/`fill_or_kill`) and the venue confirms immediate-cancel semantics
//! (order history: requested TIF + `cancelled` + zero filled); a Day request maps to
//! `good_til_day`, RESTS, and is cancelled; a Gtd request is loud-denied client-side (terminal
//! OrderRejected, wire untouched). Ends flat. Double-gated like the other smokes: `#[ignore]` +
//! self-skip when the demo account's creds are absent.

use std::assert_matches;
use std::time::{Duration, Instant};

use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::smoke::buy;
use vike_bridge_core::transport::{RestTransport, UreqTransport};
use vike_deribit::execution::rest::{VenueRestDeribit, parse_deribit_option_instruments};
use vike_deribit::test_support::{TESTNET_REST, TESTNET_WEBSOCKET, testnet_urls};
use vike_deribit::transport::client::DeribitTransport;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::{OrderRequest, TimeInForce, now_ms};
use vike_order_sessions::test_support::{key, table};
use vike_secrets::credentials::api_credentials;
use vike_venues::refusals::RefusalVenuesOrder;

// Takes `symbol` (the BTC option picked at run time): binance's and
// `crates/bridges/bybit/tests/bybit_tif_smoke.rs`'s `time_in_force_request` fix `BTCUSDT`.
fn time_in_force_request(
    order_client_id: &str,
    symbol: &str,
    qty: f64,
    price: f64,
    tif: TimeInForce,
) -> OrderRequest {
    buy(
        order_client_id,
        vike_model::Venue::Deribit,
        symbol,
        qty,
        vike_model::OrderType::Limit,
        Some(price),
        tif,
    )
}

/// Poll order history until our label shows up (WS submit is sync but history can lag briefly).
fn history_row(rest: &VenueRestDeribit, order_client_id: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let hist = rest.get_order_history(50).expect("order history");
        if let Some(row) = hist
            .as_array()
            .unwrap_or(&vec![])
            .iter()
            .find(|o| o.get("label").and_then(|l| l.as_str()) == Some(order_client_id))
        {
            return row.clone();
        }
        assert!(Instant::now() < deadline, "{order_client_id} never appeared in order history");
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[test]
#[ignore = "network + testnet creds — run manually (see module doc)"]
fn deribit_time_in_force_ladder() {
    vike_log::test_init();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("deribit", &AccountLabel::Default, AccountTier::Demo);
    let Some(creds) = api_credentials(&account, "deribit") else {
        tracing::warn!(target: "vike_deribit", "SKIP: DERIBIT_DEMO creds absent");
        return;
    };

    // most liquid BTC option with a live ask (same discovery as deribit_smoke)
    let public = UreqTransport::new("deribit");
    let book = public
        .public(
            TESTNET_REST,
            "/api/v2/public/get_book_summary_by_currency",
            &[("currency", "BTC".into()), ("kind", "option".into())],
        )
        .expect("book summary");
    let mut best: Option<(String, f64, f64)> = None;
    for row in book["result"].as_array().unwrap_or(&vec![]) {
        let Some(ask) = row.get("ask_price").and_then(|a| a.as_f64()) else { continue };
        let oi = row.get("open_interest").and_then(|o| o.as_f64()).unwrap_or(0.0);
        let name = row.get("instrument_name").and_then(|n| n.as_str()).unwrap_or("");
        if ask > 0.0 && !name.is_empty() && best.as_ref().is_none_or(|(_, b_oi, _)| oi > *b_oi) {
            best = Some((name.to_string(), oi, ask));
        }
    }
    let (symbol, oi, ask) = best.expect("a live-ask BTC option on testnet");
    tracing::info!(target: "vike_deribit", "instrument: {symbol} (oi={oi}, ask={ask})");

    let info = public
        .public(
            TESTNET_REST,
            "/api/v2/public/get_instruments",
            &[("currency", "BTC".into()), ("kind", "option".into())],
        )
        .expect("instruments");
    let instrument = parse_deribit_option_instruments(&info)[&symbol].clone();

    let mut transport = DeribitTransport::new(
        TESTNET_WEBSOCKET,
        creds.api_key.expose(),
        creds.api_secret.expose(),
        None,
    );
    transport.connect().expect("order-WS auth");
    let rest = VenueRestDeribit::new(transport, &symbol, instrument.properties, "BTC")
        .with_order_sessions(vike_order_sessions::test_support::table());
    // Resting orders as the live reconcile pass reads them (its own authed socket).
    let sessions = vike_order_sessions::test_support::table();
    let recon = vike_deribit::recon_client(&testnet_urls(), &creds, &symbol, &sessions)
        .expect("the reconcile socket's auth");
    let resting = |what: &str| -> Vec<String> {
        let reports = recon.fetch_order_status_reports(0).expect(what);
        reports
            .into_iter()
            .filter_map(|o| o.order_client_id.map(|k| String::from(sessions.render(k))))
            .collect()
    };

    let qty = instrument.properties.min_qty;
    // far below the ask, under the tiered-tick boundary (same rule as deribit_smoke)
    let low_price = (ask * 0.25).min(0.004).max(instrument.properties.tick_size);

    // IOC / FOK: accepted then immediately cancelled at the venue, mapped TIF on the record
    for (tag, tif, wire) in
        [("I", TimeInForce::Ioc, "immediate_or_cancel"), ("F", TimeInForce::Fok, "fill_or_kill")]
    {
        let order_client_id = format!("vtrtif{tag}{}", now_ms() % 100_000_000);
        let events = rest.submit_order(
            &time_in_force_request(&order_client_id, &symbol, qty, low_price, tif),
            &table(),
        );
        tracing::debug!(target: "vike_deribit", "submit events: {events:?}");
        assert_matches!(
            events.last(),
            Some(Event::OrderAccepted(_)),
            "{wire} submit must be accepted: {events:?}"
        );
        let row = history_row(&rest, &order_client_id);
        let got_time_in_force = row.get("time_in_force").and_then(|v| v.as_str());
        let state = row.get("order_state").and_then(|v| v.as_str());
        let filled = row.get("filled_amount").and_then(|v| v.as_f64()).unwrap_or(1.0);
        tracing::info!(
            target: "vike_deribit",
            "{order_client_id}: time_in_force={got_time_in_force:?} order_state={state:?} filled={filled}"
        );
        assert_eq!(got_time_in_force, Some(wire), "the mapped TIF must be on the venue's record");
        assert_eq!(state, Some("cancelled"), "a non-crossing {wire} limit cancels immediately");
        assert_eq!(filled, 0.0, "no fill far from market");
    }

    // Day -> good_til_day: RESTS (open order carries the mapped TIF), then cancel
    let day_order_client_id = format!("vtrtifD{}", now_ms() % 100_000_000);
    let events = rest.submit_order(
        &time_in_force_request(&day_order_client_id, &symbol, qty, low_price, TimeInForce::Day),
        &table(),
    );
    assert_matches!(
        events.last(),
        Some(Event::OrderAccepted(_)),
        "good_til_day submit must be accepted: {events:?}"
    );
    assert!(
        resting("reconcile while resting").contains(&day_order_client_id),
        "the good_til_day order must REST in open orders"
    );
    rest.cancel_order(key(day_order_client_id.as_str()), &table())
        .expect("cancel the resting Day order");
    let row = history_row(&rest, &day_order_client_id);
    let got_time_in_force = row.get("time_in_force").and_then(|v| v.as_str());
    tracing::info!(
        target: "vike_deribit",
        "{day_order_client_id}: time_in_force={got_time_in_force:?} order_state={:?}",
        row.get("order_state").and_then(|v| v.as_str())
    );
    assert_eq!(got_time_in_force, Some("good_til_day"), "Day must ride as good_til_day");

    // Gtd is Unsupported on deribit — loud client-side deny, wire untouched
    let gtd_order_client_id = format!("vtrtifG{}", now_ms() % 100_000_000);
    let mut req =
        time_in_force_request(&gtd_order_client_id, &symbol, qty, low_price, TimeInForce::Gtd);
    req.gtd_expiry = Some(now_ms() + 86_400_000);
    let events = rest.submit_order(&req, &table());
    assert_matches!(
        &events[1], Event::OrderRejected(r) if r.error.map(vike_errors::NestedError::written) == RefusalVenuesOrder::TimeInForceUnsupported {
            tif: "Gtd".into(),
            venue: "deribit".into(),
        }.checked_error(),
        "Gtd must be loud-denied: {events:?}"
    );

    // flat: no smoke order rests
    assert!(
        resting("final reconcile")
            .iter()
            .all(|order_client_id| !order_client_id.starts_with("vtrtif")),
        "no tif-smoke order may rest"
    );
    rest.detach();
    tracing::info!(target: "vike_deribit", "deribit TIF ladder green: IOC/FOK mapped + cancelled at venue, Day rests as good_til_day + cancelled, Gtd loud-denied, book flat");
}
