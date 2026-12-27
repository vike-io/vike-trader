//! The test builders BOTH of this crate's test homes share — the white-box suites under
//! `src/runtime/tests/` (through `crate::runtime::test_support` and `cfg(test)`) and the
//! `integration` binary's kit under `tests/support/` (through the `test-support` feature, which only
//! dev edges turn on: the self dev-dependency, and vike-tradehub-core's for the reconcile-manager
//! suites' `crates/vike-tradehub-core/tests/common/core_kit.rs`) — spelled once here instead of once
//! per home. Only shapes built from PUBLIC items live here; a builder that needs the crate-private
//! `assemble_core` or `CoreThread` stays in `crate::runtime::test_support`.
//!
//! The contract is `vike_marketdata::test_support`'s: every builder fixes its DEFAULTS and says which,
//! and a test that READS a pinned field builds by hand.
//!
//! ⚠ No clock, scratch directory, environment or compile-time path: the source-walking gates read
//! this file as production code (`any(test, feature = ..)` is not a test-only marker to them).
//! [`test_config`]'s clock is a counter, not a clock read, which is the point.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

use vike_marketdata::TickQuote;
use vike_model::{OrderBroker, OrderPlacement, Strategy, SymbolId};

use crate::{CoreConfig, LiveBroker, Mount};

/// `strategy` mounted on the `venue`/`symbol`/`interval` bar series — the ONE spelling of the default
/// mount shape.
///
/// DEFAULTS: `account: None` (the venue's DEFAULT account, so the mount trades the engine whose
/// `route_key` is the bare venue id), `symbols` empty (no extra legs: the single-symbol contract, in
/// which an order verb's `symbol` argument is ignored), `controller_id: None` (so the mount id is
/// the derived `{venue}__{symbol}__{interval}`, which names its state sidecar, its budget keys and
/// its journal attribution), and `underlying_symbol: None` (no cross-symbol mark is routed to
/// `on_tick_mark`). The interval stays an argument because the callers do not share one. A test whose
/// subject is one of those — an account label, declared legs, a controller id, an underlying, or the
/// derived mount id itself — builds its `Mount` by hand.
pub fn mount_of(
    venue: vike_model::Venue,
    symbol: &str,
    interval: &str,
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue,
        symbol: symbol.into(),
        interval: interval.into(),
        strategy: strategy.into(),
    }
}

/// Submits a 1-lot market buy of the mount's own symbol on EVERY quote tick and counts the ticks it saw into `calls`.
pub struct AlwaysSubmitStrategy {
    pub calls: Arc<AtomicUsize>,
}

impl Strategy<LiveBroker<'_>> for AlwaysSubmitStrategy {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
    }
}

/// A core config with a self-advancing clock: every call advances an `AtomicI64` by one, so message
/// `k` dispatches at `now_ms == k` and no real wall-clock wait is needed to reach a future instant.
///
/// DEFAULTS: every other field is `CoreConfig::default()` — no strategy mount, no journal. Built
/// with struct-update rather than by reassigning fields of a `Default::default()` value, which the
/// workspace clippy gate forbids.
pub fn test_config(seed_cash: f64) -> CoreConfig {
    let t = Arc::new(AtomicI64::new(0));
    CoreConfig {
        seed_cash,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    }
}

/// `step` until it answers `Ok`, asked again after each 1 ms nap: a wait on the journal write thread's PROGRESS,
/// never on a time bound. The live order fence and `vike_journal::Journal::flush` give up once the write thread has
/// written nothing for 1 s (`crates/vike-journal/src/handoff.rs`'s `FENCE_BOUND`), as a node must (decision 0279);
/// on a loaded CI box a filesystem stall that long refused the orders a test needs NOT SENT, or failed its flush
/// (#3634's first run, #3640). A test whose subject is not the fence waits the stall out through here: its core with
/// [`CoreConfig::journal_fence_waits_out_stalls`], a journal it writes by hand as `waiting_out_stalls(|| j.flush())`.
/// A minute of naps at most, so a journal that never writes again fails the test with its own answer.
pub fn waiting_out_stalls<T, E>(mut step: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let mut answer = step();
    for _ in 0..60_000 {
        if answer.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        answer = step();
    }
    answer
}
