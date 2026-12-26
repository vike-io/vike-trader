//! **A recovered session must clear the status string it faulted with** — a bybit lane on the one market-data
//! engine (`vike_bybit::feed::bus::BybitBus`, its session client `DataClientBusClient`), driven over scripted
//! connections.
//!
//! # The defect, measured on the live box
//!
//! the CI box's trading daemon suppressed bybit's reconcile leg once a minute for 42 hours — 2,516
//! occurrences, no gaps — while the venue was perfectly healthy: four ESTABLISHED sockets, ~2,100
//! core events a minute, the public API answering in 204 ms, zero faults logged in the window. The
//! wallet figure it should have been re-reading stayed frozen at one value across all 2,209
//! summaries.
//!
//! The gate read the LAST WRITTEN status, not a connection. `vike_tradehub::reconcile_config`'s
//! `build_reconcile_config` looks the venue up in `vike_tradehub::feeds`'s
//! `StrategyLanesLive::reconcile_feed_statuses` and maps it through `health_from_feed_status`. And the
//! write path had no way back: the feed published its healthy string ONCE, before the pump
//! started, and the pump's only status writer was the session-ERROR hook. One transient blip wrote
//! `"… ws error (reconnecting): …"`, the driver silently reconnected and resumed streaming, and
//! nothing ever rewrote it. Only a process restart cleared it — and a deliberate restart on
//! 2026-09-10 04:46 proved that, with the latch re-arming twenty minutes later.
//!
//! # What this file pins
//!
//! The BEHAVIOUR, at the venue level, over the real pieces: connection 1 faults, connection 2 is acknowledged, and
//! the status must read healthy afterwards. It drives bybit's REAL venue half (its reader classifies the
//! acknowledgement as the connection's own frame, which confirms the session) through the engine's real session
//! client and reads the STATE the client set — the field `health_from_feed_status` reads. (The `Error → Degraded`
//! half is pinned by `reconcile_config`'s own unit tests, so the state here closes the loop.)
//!
//! # Kill proof
//!
//! Remove the `DataClientBusHolderEvent::Live` arm from the engine's session lane
//! (`crates/vike-bridge-core/src/data_client/bus/client.rs`'s `DataClientBusLane`) and the second wait below never
//! reads `Connected` — which is exactly what ran on the CI box for 42 hours.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::{DataClientBusDial, DataClientBusEngine};
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketStream;
use vike_bridge_core::websocket_session::user::WebsocketSessionUserError;
use vike_bybit::feed::bus::{BybitBus, row_for_tests};
use vike_data::{DataClient, NoopSink};
use vike_marketdata::Symbol;
use vike_model::feed_status::{DataClientConnectionState, DataClientStatus};

const SERIES: &str = "BTCUSDT";

/// A real Bybit subscribe ACK, the frame bybit's reader names the connection's own and the engine reads as the
/// session's confirm. Deliberately the ACK rather than a datum: it is the DATALESS proof the venue accepted the
/// subscription, so a success disclosure keyed on the first confirm must fire on it — a quiet-but-accepted stream is
/// exactly the case a data-keyed disclosure would miss.
const ACK_FRAME: &str = r#"{"op":"subscribe","success":true,"ret_msg":"","conn_id":"x"}"#;

/// Connection 2: the ACK once, then a quiet, healthy socket.
/// One read tick, then the stream ends as an exhausted script does (`Closed("script exhausted")`): the commonest real
/// fault shape, a transport close. `Send`, as an engine dial's stream is.
struct ExhaustsAfterATick {
    ticked: bool,
}

impl WebsocketSessionMarketStream for ExhaustsAfterATick {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        if !self.ticked {
            self.ticked = true;
            return Err(WebsocketSessionUserError::Timeout);
        }
        Err(WebsocketSessionUserError::Closed("script exhausted".into()))
    }

    fn send_text(&mut self, _s: &str) -> Result<(), WebsocketSessionUserError> {
        Ok(())
    }
}

struct AckThenQuiet {
    delivered: bool,
}

impl WebsocketSessionMarketStream for AckThenQuiet {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        if !self.delivered {
            self.delivered = true;
            return Ok(ACK_FRAME.to_string());
        }
        std::thread::sleep(Duration::from_millis(5));
        Err(WebsocketSessionUserError::Timeout)
    }

    fn send_text(&mut self, _s: &str) -> Result<(), WebsocketSessionUserError> {
        Ok(())
    }
}

/// Wait until `client`'s status is in `state` (20 s at most); the status it read.
fn wait_for(
    client: &DataClientBusClient<BybitBus>,
    state: DataClientConnectionState,
) -> DataClientStatus {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = client.status();
        if status.state == state {
            return status;
        }
        assert!(Instant::now() < deadline, "the status never read {state:?}: {status:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// **The bar test.** A connection that faults and a connection that then succeeds, over bybit's REAL venue half
/// on the engine's REAL session client — and the status the reconcile health gate reads must follow.
///
/// Connection 1 is a stream that exhausts after a read tick, `Closed("script exhausted")` as a scripted one; the
/// lane writes `Error` `"BTCUSDT trades ws error (reconnecting): script exhausted"`. Connection 2 is dialled only once
/// that `Error` was read, and the venue ACKs. After that ack the status must be `Connected`.
///
/// ⚠ The wall-clock cost is the venue's own reconnect backoff — the pump row's bybit backoff, walked in stop-poll
/// ticks — and it is deliberately NOT overridden: the row IS the production lifecycle, and a test that substitutes
/// its own knobs stops being evidence about the venue.
#[test]
fn a_recovered_session_clears_the_faulted_status() {
    vike_bybit::history::kept_list_for_tests();
    let (seen_error, error_seen) = mpsc::channel::<()>();
    let error_seen = Mutex::new(error_seen);
    let dials = AtomicUsize::new(0);
    let dial: DataClientBusDial = Arc::new(move |_url, _opts| {
        match dials.fetch_add(1, Ordering::SeqCst) {
            // Connection 1: a script that exhausts == a transport close, the commonest real fault shape.
            0 => Ok(Box::new(ExhaustsAfterATick { ticked: false })
                as Box<dyn WebsocketSessionMarketStream + Send>),
            1 => {
                let seen = error_seen.lock().unwrap().recv_timeout(Duration::from_secs(20));
                seen.map_err(|_| "the fault was never read".to_string())?;
                Ok(Box::new(AckThenQuiet { delivered: false })
                    as Box<dyn WebsocketSessionMarketStream + Send>)
            }
            _ => Err("a third connect".into()),
        }
    });
    let bus = BybitBus::new(&vike_venues::venue_urls::VenueUrls::seed("bybit"))
        .expect("the seed holds bybit's public rows");
    let engine =
        DataClientBusEngine::with_dial(bus, row_for_tests(1), dial, Arc::new(vike_model::now_ms))
            .expect("the engine serves bybit's row");
    let mut client = DataClientBusClient::new(Arc::new(engine), Arc::new(NoopSink), || {});
    client.subscribe_trades(Symbol::new(SERIES)).expect("held");

    // Half 1 — the fault reached the status. (If this ever reads otherwise the test has stopped
    // reproducing the incident and every later assertion is vacuous.)
    let after_fault = wait_for(&client, DataClientConnectionState::Error);
    assert!(
        after_fault.text.contains("ws error (reconnecting)"),
        "connection 1's fault must reach the status the health gate reads: {after_fault:?}"
    );
    seen_error.send(()).expect("connection 2's dial waits for it");

    // Half 2 — THE DEFECT. The venue accepted connection 2's subscription; the status must say so.
    // Against the latched code this reads `Error`, and stays `Error` forever, which is the 42-hour suppression.
    let after_recovery = wait_for(&client, DataClientConnectionState::Connected);
    assert_eq!(after_recovery.text, "LIVE · Bybit");
    client.shutdown();
}
