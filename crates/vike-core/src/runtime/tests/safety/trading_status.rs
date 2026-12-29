//! The trading-status cache (`crates/vike-core/src/runtime/cold/trading_status.rs`, decision 0305) on the test thread:
//! the cause each writer leaves, the fold's precedence, the host's facts, the two reconcile waits, a mount's latch and
//! legs, the publish and its clock, and the invariant that no fact writes an engine's `trading_state`. Every read asks
//! `status_is_fresh` first: these tests drive `dispatch` directly, never the run loop whose boundary the debug build
//! checks the cache at, so each test checks the cache itself.

use std::sync::atomic::{AtomicI64, Ordering as AtomicOrdering};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_execution::{ReconcileReports, TradingStatusFact as Fact};
use vike_model::TradingState::{Active, Halted, Reducing};
use vike_model::TradingStatusCause as Cause;
use vike_model::{DeadManAction, TradingStatusCause};

use crate::runtime::test_support::{core_of, publish_now};
use vike_model::SymbolId;

#[path = "trading_status/writer_causes.rs"]
#[cfg(test)]
mod writer_causes;

#[path = "trading_status/waits_and_publish.rs"]
#[cfg(test)]
mod waits_and_publish;

#[path = "trading_status/not_started_account.rs"]
#[cfg(test)]
mod not_started_account;

#[path = "trading_status/first_pass_wait.rs"]
#[cfg(test)]
mod first_pass_wait;

#[path = "trading_status/operator_closing.rs"]
#[cfg(test)]
mod operator_closing;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// The primary's venue (and route key) and the second account's.
const SIM: Venue = Venue::Sim;
const ALT: Venue = Venue::User;

/// A strategy that does nothing: a mount for the latch's fold.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

/// Two accounts on two venues, each its venue's sole account, and an injected clock (`dispatch` re-stamps every
/// message from it) the test moves.
fn two_at(
    mut config: CoreConfig,
    alt: Engine<RecordingClient<OrderSessions>>,
) -> (Core, Arc<AtomicI64>) {
    let clock = Arc::new(AtomicI64::new(0));
    let read = Arc::clone(&clock);
    config.clock = Box::new(move || read.load(AtomicOrdering::Relaxed));
    let primary = engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    (core_of(primary, vec![(1.0, alt)], config), clock)
}

fn alt_engine() -> Engine<RecordingClient<OrderSessions>> {
    engine_on(ALT, "BTCUSDT", RecordingClient::<OrderSessions>::default())
}

fn two(config: CoreConfig) -> Core {
    two_at(config, alt_engine()).0
}

/// Engine `index`'s `(state, cause)` as the cache says it, once the cache is checked against a fresh fold.
fn said(c: &Core, index: usize) -> (TradingState, Option<TradingStatusCause>) {
    assert!(c.status_is_fresh(), "the cache must be a fresh fold");
    let status = c.engine_status(index).expect("an engine of the core");
    (status.state(), status.cause())
}

/// Mount `mount`'s `(state, cause)`, checked as [`said`] is.
fn mount_said(c: &Core, mount: usize) -> (TradingState, Option<TradingStatusCause>) {
    assert!(c.status_is_fresh(), "the cache must be a fresh fold");
    let status = c.mount_status(mount).expect("a mount slot");
    (status.state(), status.cause())
}

fn command(c: &mut Core, command: Command) {
    c.dispatch(Ingest::Command(command));
}

fn account(c: &mut Core, route_key: &str, state: TradingState) {
    command(
        c,
        Command::SetAccountTradingState {
            route_key: vike_execution::testing::account_key(route_key),
            state,
        },
    );
}

fn fact(c: &mut Core, fact: Fact) {
    c.dispatch(Ingest::TradingStatusFact(fact));
}

/// One DELIVERED, empty reconcile pass of `venue`'s sole account, under `quarantine`, whose fetch began at
/// `started_ms` on the manager's clock.
fn pass(c: &mut Core, venue: &str, started_ms: i64) {
    command(c, Command::ReconcileReports(Box::new(reports_of(venue, started_ms))));
}

/// [`pass`]'s payload.
fn reports_of(venue: &str, started_ms: i64) -> ReconcileReports {
    ReconcileReports {
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        since: 0,
        orders: Vec::new(),
        fills: Vec::new(),
        positions: Vec::new(),
        policy: vike_execution::recon::ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Quarantine,
            ..Default::default()
        },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: Some(started_ms),
        balance_read_ms: None,
        balance_failed: false,
    }
}

/// The engines' own ladder states: what every fact must leave alone.
fn own_states(c: &Core) -> [TradingState; 2] {
    [c.hot.engine.trading_state, c.hot.extra_engines[0].1.trading_state]
}
