//! Live sandbox smokes — #[ignore], self-skip unless the credential store holds a DEMO alpaca
//! account (its `CLIENT_ID` / `CLIENT_SECRET` / `ACCOUNT_ID`).
//! Run one at a time, e.g.:
//!   cargo test -p vike-alpaca --test integration -- --ignored --nocapture alpaca_live_smoke::alpaca_oauth_login

use crate::common::kept_rows;

use std::sync::Arc;
use vike_alpaca::{AlpacaTransport, TokenSource, create_test_account, fund_test_account};
use vike_marketdata::Symbol;
use vike_model::AccountTier;
use vike_model::InstrumentKey;
use vike_model::accounts::account_keys::AccountLabel;
use vike_order_sessions::test_support::key;

/// The default DEMO alpaca account's config, from the credential store; `None` (→ self-skip) when
/// the store holds no such account or it lacks a field.
fn config() -> Option<vike_alpaca::AlpacaConfig> {
    // Orders, reads and subscriptions name a user name's kept-row spelling; this process reads no project folder.
    kept_rows::hold_kept_rows();
    let dir = vike_secrets::smoke_directory();
    let creds = dir.credentials_for("alpaca", &AccountLabel::Default, AccountTier::Demo);
    let seed = vike_venues::venue_urls::VenueUrls::seed("alpaca");
    vike_alpaca::load_alpaca_config_from(AccountTier::Demo, &creds, &seed)
        .map(|c| c.expect("the seed's sandbox rows"))
}

fn rest_and_config() -> Option<(AlpacaTransport, vike_alpaca::AlpacaConfig)> {
    let c = config()?;
    let token = Arc::new(TokenSource::new(
        c.client_id.expose().clone(),
        c.client_secret.expose().clone(),
        c.hosts.authx.to_string(),
    ));
    Some((AlpacaTransport::new(token), c))
}

#[test]
#[ignore = "live sandbox; needs a demo alpaca account's credentials"]
fn alpaca_oauth_login() {
    let Some((rest, c)) = rest_and_config() else {
        eprintln!("skip: no creds");
        return;
    };
    let accounts = rest.get(&c.hosts.broker, "/v1/accounts", "page_size=2").expect("list accounts");
    println!("accounts: {accounts}");
    assert!(accounts.is_array());
}

#[test]
#[ignore = "live sandbox; creates a test account"]
fn alpaca_sandbox_provision() {
    let Some((rest, c)) = rest_and_config() else {
        eprintln!("skip: no creds");
        return;
    };
    let email = format!("vike.test.{}@example.com", std::process::id());
    let id = create_test_account(&rest, &c, &email, "587-24-9310").expect("create account");
    println!("created account_id={id}");
    // Best-effort fund; print the response so we can confirm/iterate the transfer body shape.
    match fund_test_account(&rest, &c, &id, 100000.0) {
        Ok(v) => println!("fund resp: {v}"),
        Err(e) => println!("fund err (iterate body): {e}"),
    }
    assert_eq!(id.len(), 36);
}

#[test]
#[ignore = "live sandbox; places a real crypto order on the pinned account"]
fn alpaca_execution_smoke() {
    use tokio::sync::mpsc;
    use vike_execution::{EventSender, ExecutionClient, Ingest};
    use vike_model::events::Event;
    use vike_model::{OrderRequest, TimeInForce};

    let Some(c) = config() else {
        eprintln!("skip: no creds");
        return;
    };
    let rt =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    rt.block_on(async move {
        let (tx, mut rx) = mpsc::channel::<Ingest>(256);
        let mut client = vike_alpaca::execution::spawn(
            c,
            EventSender {
                ingest: tx,
                route_key: None,
                sessions: None,
                lost_unread: Arc::default(),
            },
            vike_order_sessions::test_support::table(),
            // The smoke states its order on the venue's grid itself: the lent grid steps nothing.
            Some(vike_bridge_core::grid_cell::lender_of(vike_model::SymbolProperties::default())),
        );
        let order = OrderRequest {
            order_client_id: key(&format!("smoke-{}", std::process::id())),
            venue: vike_model::Venue::Alpaca,
            symbol: "BTCUSD".into(),
            side: 1,
            qty: 0.001,
            order_type: vike_model::OrderType::Market,
            price: None,
            trigger_price: None,
            time_in_force: TimeInForce::Gtc,
            timestamp: 1,
            ..Default::default()
        };
        client
            .submit(&order, &vike_order_sessions::test_support::table())
            .expect("a key the table gave");
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(Ingest::Event(event))) =
                tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await
            {
                println!("event: {event:?}");
                if matches!(event, Event::OrderFilled(_) | Event::OrderRejected(_)) {
                    break;
                }
            }
        }
        client.detach();
    });
}

#[test]
#[ignore = "live sandbox; subscribes to crypto quotes"]
fn alpaca_data_smoke() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vike_data::{DataClient, DataClientSink};
    // A counting sink.
    struct CountSink(Arc<AtomicUsize>);
    impl DataClientSink for CountSink {
        fn seed_bars(&self, _: vike_model::SeriesKey, _: Vec<vike_marketdata::Bar>) {}
        fn close_bar(&self, _: vike_model::SeriesKey, _: vike_marketdata::Bar) {}
        fn forming_bar(&self, _: vike_model::SeriesKey, _: vike_marketdata::Bar) {}
        fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
        fn quote(&self, _: InstrumentKey, _: vike_marketdata::TickQuote) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn trade(&self, _: InstrumentKey, _: vike_marketdata::TickTrade) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn book(&self, _: InstrumentKey, _: Arc<vike_marketdata::L2Book>) {}
    }
    let Some(c) = config() else {
        eprintln!("skip: no creds");
        return;
    };
    let count = Arc::new(AtomicUsize::new(0));
    // The gatewayhub's `ALPACA_ROW` shape: every class but the book on the route's one connection, one per route.
    let row = vike_data::market_data_limits::MarketDataLimits {
        streams_per_connection: [None, Some(64), Some(64), Some(64)],
        max_connections: Some(2),
        seed: vike_data::market_data_limits::MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        ..vike_bridge_core::data_client::bus::engine::row_for_tests("alpaca", 64)
    };
    let engine = vike_alpaca::feed::DataClientSpecAlpaca::new(c).engine(row).expect("the engine");
    let mut client = vike_bridge_core::data_client::bus::client::DataClientBusClient::new(
        Arc::new(engine),
        Arc::new(CountSink(count.clone())),
        || {},
    );
    // Subscribe TWO verbs on the same (crypto) symbol. Pre-multiplex, each verb opened its own WS
    // connection and the 2nd hit Alpaca's `406 connection limit exceeded`; the single-connection
    // multiplex must carry both over one connection. A 3rd, equity-class subscription opens a
    // SECOND connection (different endpoint) concurrently — proving the per-class model.
    let _q = client.subscribe_quotes(Symbol::new("BTCUSD")).expect("subscribe quotes");
    let _t = client.subscribe_trades(Symbol::new("BTCUSD")).expect("subscribe trades");
    let _e = client.subscribe_quotes(Symbol::new("AAPL")).expect("subscribe equity quotes");
    // Sandbox crypto data is sparse (~0.5 msg/s), so a short window can legitimately see zero;
    // wait long enough to reliably catch some. Crypto trades 24/7, so this is independent of US
    // equity market hours.
    std::thread::sleep(std::time::Duration::from_secs(20));
    client.shutdown();
    println!("crypto quote+trade msgs received: {}", count.load(Ordering::SeqCst));
    assert!(count.load(Ordering::SeqCst) > 0, "no crypto quote/trade msgs received in 20s");
}

/// End-to-end live exercise of the exec client + SSE trade-events reader (which now opens with the
/// `since_id` reconnect watermark). Places a resting limit equity order (queues, won't fill) and
/// asserts the order lifecycle flows back through the ingest lane. Needs a FUNDED account.
#[test]
#[ignore = "live sandbox; funded account; places a resting equity order"]
fn alpaca_events_stream_smoke() {
    use tokio::sync::mpsc;
    use vike_execution::{EventSender, ExecutionClient, Ingest};
    use vike_model::events::Event;
    use vike_model::{OrderRequest, TimeInForce};

    let Some(c) = config() else {
        eprintln!("skip: no creds");
        return;
    };
    let rt =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    rt.block_on(async move {
        let (tx, mut rx) = mpsc::channel::<Ingest>(256);
        let mut client = vike_alpaca::execution::spawn(
            c,
            EventSender {
                ingest: tx,
                route_key: None,
                sessions: None,
                lost_unread: Arc::default(),
            },
            vike_order_sessions::test_support::table(),
            // The smoke states its order on the venue's grid itself: the lent grid steps nothing.
            Some(vike_bridge_core::grid_cell::lender_of(vike_model::SymbolProperties::default())),
        );
        let order_key = key(&format!("evt-{}", std::process::id()));
        let order = OrderRequest {
            order_client_id: order_key,
            venue: vike_model::Venue::Alpaca,
            symbol: "NVDA".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(1.00), // far below market → rests, does not fill
            trigger_price: None,
            time_in_force: TimeInForce::Gtc,
            timestamp: 1,
            ..Default::default()
        };
        client
            .submit(&order, &vike_order_sessions::test_support::table())
            .expect("a key the table gave");
        let mut saw_submitted = false;
        let mut saw_accepted = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
        while tokio::time::Instant::now() < deadline && !(saw_submitted && saw_accepted) {
            if let Ok(Some(Ingest::Event(event))) =
                tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await
            {
                println!("event: {event:?}");
                match &event {
                    Event::OrderSubmitted(s) if s.order_client_id == order_key => {
                        saw_submitted = true
                    }
                    Event::OrderAccepted(a) if a.order_client_id == order_key => {
                        saw_accepted = true
                    }
                    _ => {}
                }
            }
        }
        let unspecified = vike_model::OrderCancelIntent::Unspecified;
        client
            .cancel(order_key, &vike_order_sessions::test_support::table(), unspecified)
            .expect("a key the table gave");
        client.detach();
        assert!(saw_submitted, "OrderSubmitted not observed");
        assert!(saw_accepted, "OrderAccepted not observed (exec POST + SSE path)");
    });
}
