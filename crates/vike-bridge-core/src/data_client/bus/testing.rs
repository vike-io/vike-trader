//! **A test's fake venue wire for the market-data engine** (test support): [`FakeWire::dial`] hands an engine
//! (`super::engine::DataClientBusEngine::with_dial`) a dial whose every connection records each message the engine
//! sent it, with when, and reads the frames the test pushes into it. A venue's own suite drives its REAL venue half
//! (its reader, decoders and messages) on it, with no socket.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use vike_utility::mutex::lock;

use super::engine::DataClientBusDial;
use crate::websocket_session::market::WebsocketSessionMarketStream;
use crate::websocket_session::user::WebsocketSessionUserError;

/// Every connection the engine dialled, in order.
#[derive(Default)]
pub struct FakeWire {
    conns: Mutex<Vec<Arc<FakeWireConn>>>,
}

/// One dialled connection.
pub struct FakeWireConn {
    /// The address it was dialled at.
    pub url: String,
    sent: Mutex<Vec<(Instant, String)>>,
    inbox: Mutex<VecDeque<String>>,
    ready: Condvar,
    reset: AtomicBool,
}

impl FakeWireConn {
    /// The venue sends `frame`.
    pub fn push(&self, frame: &str) {
        lock(&self.inbox).push_back(frame.to_string());
        self.ready.notify_one();
    }

    /// What the engine sent, in order.
    #[must_use]
    pub fn sent(&self) -> Vec<String> {
        lock(&self.sent).iter().map(|(_, text)| text.clone()).collect()
    }

    /// What the engine sent, each with its instant.
    #[must_use]
    pub fn sent_at(&self) -> Vec<(Instant, String)> {
        lock(&self.sent).clone()
    }

    /// The venue resets the socket: its next read fails.
    pub fn reset(&self) {
        self.reset.store(true, Ordering::Relaxed);
    }

    /// Whether the venue reset it.
    #[must_use]
    pub fn is_reset(&self) -> bool {
        self.reset.load(Ordering::Relaxed)
    }
}

struct FakeWireSocket(Arc<FakeWireConn>);

impl WebsocketSessionMarketStream for FakeWireSocket {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        if self.0.is_reset() {
            return Err(WebsocketSessionUserError::Closed(
                "the fake venue reset the socket".into(),
            ));
        }
        let inbox = lock(&self.0.inbox);
        let (mut inbox, _) = self
            .0
            .ready
            .wait_timeout_while(inbox, Duration::from_millis(5), |q| q.is_empty())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inbox.pop_front().ok_or(WebsocketSessionUserError::Timeout)
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        lock(&self.0.sent).push((Instant::now(), s.to_string()));
        Ok(())
    }
}

impl FakeWire {
    /// A wire with no connection yet.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The dial an engine is built over: each call is a new connection of this wire.
    #[must_use]
    pub fn dial(self: &Arc<Self>) -> DataClientBusDial {
        let wire = Arc::clone(self);
        Arc::new(move |url, _| {
            let conn = Arc::new(FakeWireConn {
                url: url.to_string(),
                sent: Mutex::default(),
                inbox: Mutex::default(),
                ready: Condvar::new(),
                reset: AtomicBool::new(false),
            });
            lock(&wire.conns).push(Arc::clone(&conn));
            Ok(Box::new(FakeWireSocket(conn)) as Box<dyn WebsocketSessionMarketStream + Send>)
        })
    }

    /// Every connection dialled, in order.
    #[must_use]
    pub fn conns(&self) -> Vec<Arc<FakeWireConn>> {
        lock(&self.conns).clone()
    }

    /// The newest connection the venue has not reset whose sent messages hold `text`.
    #[must_use]
    pub fn conn_sent(&self, text: &str) -> Option<Arc<FakeWireConn>> {
        self.conns()
            .into_iter()
            .rev()
            .find(|c| !c.is_reset() && c.sent().iter().any(|sent| sent.contains(text)))
    }
}

/// Wait (20 s at most, panicking past it) until `done`.
pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}
