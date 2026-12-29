//! LIVE end-to-end proof that the user-data silent-stall watchdog actually RECOVERS a terminal —
//! the piece neither the unit tests nor the idle-cadence soaks establish.
//!
//!     cargo test -p vike-bybit --test integration -- --ignored --nocapture bybit_watchdog_recovery_smoke::
//!
//! Double-gated: `#[ignore]` + demo creds. **Places REAL demo orders** (market in, reduce-only
//! market out) and leaves the position flat.
//!
//! ## What was still unproven
//!
//! `execution/user_data.rs`'s unit tests prove the watchdog TRIPS on a synthetic stalled stream, and
//! `bybit_userdata_soak.rs` proves a healthy socket never trips it. Neither shows the thing the
//! feature exists for: that a trip on a stalled session leads, through the REAL machinery, to a
//! fill that would otherwise have been lost actually reaching the core.
//!
//! ## The shape of the proof
//!
//! The pump is driven with a stream that NEVER yields a frame and NEVER errors — the half-dead
//! socket, the one condition the watchdog was added for. Everything downstream of that is real:
//! the reconnect, `on_reconnect`'s generation bump, the [`run_user_resync`] thread, the
//! genuine Bybit REST history fetch, `map_bybit_history`, and the ingest lane.
//!
//! A real demo order is then placed while the session is dark. Because the stream yields nothing —
//! on the first session OR any session after it — there is exactly ONE path by which that order's
//! fill can reach the ingest channel: watchdog trip -> reconnect -> gen bump -> A3 resync -> REST
//! replay. Observing the fill therefore proves the whole chain end-to-end.
//!
//! Contrast the control: with `idle_threshold: None` the same stalled stream parks forever, no
//! reconnect ever happens, and the fill never arrives. That is precisely the production bug this
//! feature closes, and `watchdog_off_never_recovers` asserts it stays broken without the watchdog —
//! so this smoke fails if the recovery were ever accidentally coming from somewhere else.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use vike_bridge_core::transport::json::{RestTransportJson, RestTransportJsonUreq};
use vike_bridge_core::websocket_session::user::{
    WebsocketSessionUserError, WebsocketSessionUserMessage, WebsocketSessionUserOpenOutcome,
    WebsocketSessionUserResyncSpec, WebsocketSessionUserStream, spawn_user_with_resync,
};
use vike_bybit::execution::rest::{
    PATH_INSTRUMENTS, VenueRestBybit, parse_bybit_perp_instruments, seed_endpoints,
};
use vike_bybit::execution::resync::map_bybit_history;
use vike_bybit::signer::BybitV5Signer;
use vike_bybit::transport::client::rest_transport;
use vike_execution::Ingest;
use vike_execution::event_channel;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::now_ms;
use vike_secrets::credentials::api_credentials;
use vike_venues::reconnect::ReconnectBackoff;

/// The linear perpetual's USER name (decision 0290): what the orders and the history replay name, signed as its kept
/// row's `BTCUSDT` in `linear` (`vike_bybit::history::kept_list_for_tests` holds the row; the bare `BTCUSDT` is the
/// spot pair, whose replay would net a spot commission).
const SYMBOL: &str = "BTCUSDT.P";

/// The half-dead socket: open, never a frame, never an error, never a close. The open COUNT is
/// tracked by the open closure (which is what proves a re-open happened), so the stream itself
/// carries no state.
struct StalledStream;

impl WebsocketSessionUserStream for StalledStream {
    fn recv(&mut self) -> Result<WebsocketSessionUserMessage, WebsocketSessionUserError> {
        std::thread::sleep(Duration::from_millis(50));
        Err(WebsocketSessionUserError::Timeout)
    }
    fn pong(&mut self, _payload: Vec<u8>) -> Result<(), WebsocketSessionUserError> {
        Ok(())
    }
}

/// The order-client-id an event is about, for the variants this proof can observe.
fn order_client_id_of(event: &Event) -> Option<vike_model::orders::client_id::OrderIdKey> {
    match event {
        Event::Fill(f) => Some(f.order_client_id),
        Event::OrderFilled(e) => Some(e.order_client_id),
        Event::OrderPartiallyFilled(e) => Some(e.order_client_id),
        Event::OrderAccepted(e) => Some(e.order_client_id),
        Event::OrderCanceled(e) => Some(e.order_client_id),
        _ => None,
    }
}

/// Does this event represent execution (as opposed to a mere acceptance echo)? Only an execution
/// proves the resync recovered something that would otherwise have been LOST.
fn is_fill_shaped(event: &Event) -> bool {
    matches!(event, Event::Fill(_) | Event::OrderFilled(_) | Event::OrderPartiallyFilled(_))
}

/// Build the REST client the smoke trades and resyncs through (same setup as the capture smoke).
/// The trade side and the resync side each get their OWN instance, mirroring production where the
/// resync fetch never shares the order-submit client's transport.
fn rest_client() -> VenueRestBybit<RestTransportJsonUreq> {
    let transport =
        rest_transport().with_rate_gate(vike_bybit::transport::ratelimit::rest_rate_gate());
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("bybit", &AccountLabel::Default, AccountTier::Demo);
    let creds = api_credentials(&account, "bybit").expect("creds checked by the caller");
    let demo = seed_endpoints(AccountTier::Demo).rest; // the demo host, from the release seed's rows
    let info = transport
        .signed(
            &demo,
            PATH_INSTRUMENTS,
            "GET",
            &[("category", json!("linear")), ("symbol", json!("BTCUSDT"))],
            &BybitV5Signer::new(&creds, now_ms),
        )
        .expect("instruments-info");
    let instrument = parse_bybit_perp_instruments(&info)["BTCUSDT"].clone();
    VenueRestBybit {
        sessions: vike_order_sessions::test_support::table(),
        category: vike_bybit::history::Category::Linear,
        signer: BybitV5Signer::new(&creds, now_ms),
        transport: rest_transport()
            .with_rate_gate(vike_bybit::transport::ratelimit::rest_rate_gate()),
        base_url: demo,
        mainnet: false,
        symbol: "BTCUSDT".to_string(),
        properties: instrument.properties,
        leverage: 2.0,
    }
}

/// Drive one dark-session scenario and report whether the order's activity reached the ingest lane.
///
/// `idle_threshold` is the ONLY difference between the proof and its control.
fn run_dark_session(idle_threshold: Option<Duration>, wait: Duration) -> (bool, usize) {
    vike_bybit::history::kept_list_for_tests();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("bybit", &AccountLabel::Default, AccountTier::Demo);
    let _ = api_credentials(&account, "bybit").expect("creds");

    let rest_trade = rest_client();
    let rest_resync = rest_client();
    let qty = rest_trade.properties.min_qty.max(0.001);

    let (events_tx, mut rx) = event_channel(4096);
    let opens = Arc::new(AtomicUsize::new(0));
    let opens_o = Arc::clone(&opens);

    // The resync fetch is REAL: genuine Bybit REST history through the real mapper.
    let seen_history = Arc::new(Mutex::new(Vec::<Event>::new()));
    let seen_h = Arc::clone(&seen_history);
    // the process's test table, the one the REST clients render in: the fetch runs on the session's thread
    let replay_table = vike_order_sessions::test_support::table();
    // The shared spawn every venue's stream runs on: its own poll, settle and reconnect ceiling.
    let feed = spawn_user_with_resync(WebsocketSessionUserResyncSpec {
        venue: "bybit",
        lane: "bybit-watchdog-proof",
        symbol: String::new(),
        events: events_tx,
        fence: None,
        resync_fetch: move || {
            // Both getters already unwrap the v5 envelope down to `result.list`, so these ARE the
            // arrays `map_bybit_history` wants — do not reach for `.get("list")` again.
            let oh = rest_resync.get_order_history(50).unwrap_or_else(|_| json!([]));
            let eh = rest_resync.get_execution_history(50).unwrap_or_else(|_| json!([]));
            let evs = map_bybit_history(&oh, &eh, vike_model::Venue::Bybit, SYMBOL, &replay_table);
            seen_h.lock().unwrap().extend(evs.iter().cloned());
            evs
        },
        on_reconcile: None,
        open: move |_stop: &AtomicBool| {
            opens_o.fetch_add(1, Ordering::Relaxed);
            WebsocketSessionUserOpenOutcome::Ready(StalledStream)
        },
        decode: |_: &serde_json::Value| Vec::new(), // the stream never yields a frame, so this never runs
        notice: None,
        keepalive: None,
        idle_threshold,
        backoff: ReconnectBackoff::from_row(&vike_venues::venue_timings::BYBIT.exec().reconnect()),
        history_lag: None, // the proof is the first replay's; a second would only repeat it
    });

    // --- place a REAL order while the session is dark ---
    let order_client_id = format!("wdog{}", now_ms() % 100_000_000);
    let buy: vike_model::OrderRequest = vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            serde_json::from_value(json!({
                "order_client_id": order_client_id, "venue": "bybit", "symbol": SYMBOL,
                "side": 1, "qty": qty, "order_type": "market", "ts": now_ms()
            }))
        },
    )
    .expect("order request");
    let submit_events = rest_trade.submit_batch(std::slice::from_ref(&buy));
    tracing::info!(target: "vike_bybit", order_client_id = %order_client_id, events = submit_events.len(), "dark-window order placed");

    // --- did the activity reach the ingest lane? Only the A3 resync can deliver it here. ---
    // Scoped to THIS order's order client id, deliberately. The resync replays the last 50 history rows, which
    // on a reused demo account contain fills from earlier runs — accepting any fill would let the
    // proof pass on stale history without the dark-window order ever being recovered.
    let deadline = Instant::now() + wait;
    let mut recovered = false;
    while Instant::now() < deadline && !recovered {
        match rx.try_recv() {
            Ok(Ingest::Event(event)) => {
                if order_client_id_of(&event)
                    .is_some_and(|c| c == vike_order_sessions::test_support::key(&order_client_id))
                    && is_fill_shaped(&event)
                {
                    tracing::info!(target: "vike_bybit", ?event, "dark-window order recovered via A3 resync");
                    recovered = true;
                }
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }

    // --- flatten, always, before tearing the pump down ---
    let sell: vike_model::OrderRequest = vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            serde_json::from_value(json!({
                "order_client_id": format!("wdogX{}", now_ms() % 100_000_000),
                "venue": "bybit", "symbol": SYMBOL,
                "side": -1, "qty": qty, "order_type": "market", "reduce_only": true, "ts": now_ms()
            }))
        },
    )
    .expect("flatten request");
    let _ = rest_trade.submit_batch(std::slice::from_ref(&sell));

    let _ = feed.shutdown();
    (recovered, opens.load(Ordering::Relaxed))
}

/// THE PROOF: watchdog armed ⇒ the stalled session is detected, re-opened, and the A3 resync
/// replays the fill that landed in the dark window.
#[test]
#[ignore = "network + demo creds — places REAL demo orders (see module doc)"]
fn watchdog_trip_recovers_a_fill_lost_in_a_dark_session() {
    vike_log::test_init();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("bybit", &AccountLabel::Default, AccountTier::Demo);
    if api_credentials(&account, "bybit").is_none() {
        tracing::warn!(target: "vike_bybit", "SKIP: BYBIT_DEMO creds absent");
        return;
    }

    let (recovered, opens) =
        run_dark_session(Some(Duration::from_secs(3)), Duration::from_secs(45));

    assert!(
        opens >= 2,
        "the watchdog never forced a re-open (opens={opens}) — the trip half of the chain failed"
    );
    assert!(
        recovered,
        "the dark-window fill NEVER reached the ingest lane. The stream yields no frames, so the \
         A3 resync is the only possible path — trip -> reconnect -> gen bump -> REST replay is broken"
    );
}

/// THE CONTROL: same stalled session, watchdog OFF. This is production BEFORE the fix — the pump
/// parks forever, nothing reconnects, and the fill is lost. Asserting the failure keeps the proof
/// above honest: if this ever starts "recovering", the recovery is coming from somewhere else and
/// the sibling test proves nothing.
#[test]
#[ignore = "network + demo creds — places REAL demo orders (see module doc)"]
fn watchdog_off_never_recovers() {
    vike_log::test_init();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("bybit", &AccountLabel::Default, AccountTier::Demo);
    if api_credentials(&account, "bybit").is_none() {
        tracing::warn!(target: "vike_bybit", "SKIP: BYBIT_DEMO creds absent");
        return;
    }

    let (recovered, opens) = run_dark_session(None, Duration::from_secs(20));

    assert_eq!(opens, 1, "with no threshold the session must never re-open (opens={opens})");
    assert!(
        !recovered,
        "a fill reached the lane with the watchdog OFF — then the sibling proof does not isolate \
         the watchdog, and both tests need rethinking"
    );
}
