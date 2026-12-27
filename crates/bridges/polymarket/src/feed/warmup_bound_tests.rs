//! The tick read a book lane's subscribe makes ([`super::PolymarketBus`]'s `book_grid`): its bounded agent, and the
//! predicate in front of every request of it.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use vike_bridge_core::signer::Signer;
use vike_bridge_core::transport::{RestTransport, VenueApiError};

/// The CLOB base the read is handed; the stub answers by path and never reads it.
const NO_HOST: &str = "https://unused.invalid";

/// A transport that answers nothing and COUNTS. `stop_after` requests in, it raises `stop` — standing in for the read's
/// bound running out mid-read.
struct CountingStub {
    seen: AtomicUsize,
    stop: Arc<AtomicBool>,
    stop_after: usize,
}

impl RestTransport for CountingStub {
    fn signed(
        &self,
        _b: &str,
        _p: &str,
        _m: &str,
        _q: &[(&str, String)],
        _s: &dyn Signer,
    ) -> Result<serde_json::Value, VenueApiError> {
        unreachable!("the tick read is unauthenticated")
    }

    fn public(
        &self,
        _b: &str,
        _p: &str,
        _q: &[(&str, String)],
    ) -> Result<serde_json::Value, VenueApiError> {
        let n = self.seen.fetch_add(1, Ordering::Relaxed) + 1;
        if n >= self.stop_after {
            self.stop.store(true, Ordering::Relaxed);
        }
        // A network failure, the shape a black-holed request takes, and the one that sends
        // `fetch_token_tick_size_while` on to its `/markets` page walk.
        Err(VenueApiError { code: 0, msg: "stubbed: no wire".into(), http_status: None })
    }
}

/// **The tick read rides a BOUNDED agent, not the order path's 30 s one.**
///
/// MUTATION PROOF: point [`feed_warmup_agent`] back at `crate::transport::agent()` — assertion one fails on the value
/// (30 s ≠ 10 s) and assertion two on the ordering. Reads only agent configuration, no clock and no network.
#[test]
fn the_feed_warmup_runs_on_a_bounded_agent_not_the_order_paths() {
    let warmup = feed_warmup_agent().config().timeouts().global;
    assert_eq!(
        warmup,
        Some(FEED_WARMUP_TIMEOUT),
        "the tick read must run on its own bounded agent: it blocks the subscribing caller"
    );
    let order_path = crate::transport::agent()
        .config()
        .timeouts()
        .global
        .expect("the shared polymarket agent has always carried a global timeout");
    assert!(
        FEED_WARMUP_TIMEOUT < order_path,
        "the read's bound ({FEED_WARMUP_TIMEOUT:?}) must be shorter than the order path's ({order_path:?}), or this \
         test is satisfied by the defect"
    );
    assert!(
        FEED_WARMUP_TIMEOUT <= vike_bridge_core::websocket_session::spec::CONNECT_10S,
        "the polymarket tick read ({FEED_WARMUP_TIMEOUT:?}) is now a larger window than the dial ({:?}) \
         `crates/vike-datahub/src/recorder.rs`'s FEED_STOP_BUDGET_SECS is derived from. Shorten it, or re-derive that \
         budget deliberately.",
        vike_bridge_core::websocket_session::spec::CONNECT_10S
    );
}

/// **A bound that runs out mid-read stops the NEXT request**: one token's read is up to 51 requests (the point read,
/// then the `/markets` walk), so a per-request ceiling alone bounds nothing that matters. The stub raises the flag while
/// answering the first request, so the read issues exactly ONE and reads no tick (never a guessed one).
///
/// MUTATION PROOF: delete the `if !keep_going()` guard at the top of
/// `crates/bridges/polymarket/src/instrument/properties.rs`'s `fetch_token_tick_size_while` and its twin in
/// `fetch_token_tick_size_paged_while` — the count goes from 1 to 2.
#[test]
fn a_stop_raised_during_the_warmup_stops_the_next_request() {
    let stop = Arc::new(AtomicBool::new(false));
    let stub = CountingStub { seen: AtomicUsize::new(0), stop: Arc::clone(&stop), stop_after: 1 };
    let keep_going = || !stop.load(Ordering::Relaxed);
    let token = vike_model::PolymarketTokenId::from_word("111").unwrap();
    assert_eq!(fetch_token_tick_size_while(&stub, NO_HOST, token, &keep_going), None);
    assert_eq!(
        stub.seen.load(Ordering::Relaxed),
        1,
        "only the request in flight when the bound ran out"
    );
}

/// The control the test above needs to mean anything: with the flag DOWN, the same stub runs the read to its end (the
/// point read, then the walk, whose ERRORED first page ends it), so a predicate wired to a constant `false` cannot pass
/// the assertion above by doing nothing.
#[test]
fn with_no_stop_the_warmup_resolves_every_token() {
    let stop = Arc::new(AtomicBool::new(false));
    let stub =
        CountingStub { seen: AtomicUsize::new(0), stop: Arc::clone(&stop), stop_after: usize::MAX };
    let token = vike_model::PolymarketTokenId::from_word("111").unwrap();
    assert_eq!(fetch_token_tick_size_while(&stub, NO_HOST, token, &|| true), None);
    assert_eq!(stub.seen.load(Ordering::Relaxed), 2, "the point read and one walk page");
}
