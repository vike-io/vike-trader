//! An account STOPPED in a running core (decision 0169, slice S2), driven on the test thread: the
//! pieces that need the private state of a `CoreThread` — the tombstone list, the route-key lookup, the
//! venue counts, the capital base and the link dead-man's windows. The same change through a spawned core
//! is `tests/wiring/hot_engine_stop.rs`.

use super::*;
use vike_execution::testing::RecordingClient;
use vike_model::DeadManAction;
use vike_model::TradingState;
use vike_model::Venue;
use vike_model::{FeedStatus, OrderRequest};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use crate::runtime::test_support::{core_of, param, said_note, said_notes};
use vike_execution::testing::engine_on;

const VENUE: Venue = Venue::Sim;
const ALT_KEY: &str = "sim#ALT";

fn alt_label() -> vike_model::accounts::account_keys::AccountLabel {
    vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label")
}

/// The second account of the venue, trading `symbol`.
fn alt_engine(symbol: &str) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(VENUE, symbol, RecordingClient::<OrderSessions>::default());
    e.route_key = vike_execution::testing::account_key(ALT_KEY);
    e
}

/// The account `label` of the test venue, listed NOT RUNNING.
fn stop_of(
    label: vike_model::accounts::account_keys::AccountLabel,
) -> vike_execution::ArmingNotRunningView {
    vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(VENUE.word(), label),
        tier: None,
        reason: "account inactive".to_string(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }
}

fn stop_of_alt() -> vike_execution::ArmingNotRunningView {
    stop_of(alt_label())
}

/// ⚠ The clock is injected (always 0): `dispatch` re-stamps every message from `config.clock`, and under
/// the wall clock a disclosed disconnect is stamped with an epoch no injected sweep time is past, so the
/// trip tests would read green for the wrong reason (`safety/link_deadman.rs`'s `StepClock` argues it).
fn dead_man(action: DeadManAction) -> CoreConfig {
    CoreConfig {
        clock: Box::new(|| 0),
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(1000),
            action,
            venues: [VENUE].into_iter().collect(),
            clock: None,
        }),
        ..Default::default()
    }
}

/// A resting order in the book of engine `index`, placed through the engine route so a two-account venue
/// does not refuse it as ambiguous.
fn rest(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    index: usize,
    order_client_id: &str,
    symbol: &str,
    cancel_intent: OrderCancelIntent,
) {
    c.apply_intent_routed(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: VENUE,
            symbol: symbol.into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        0,
        cancel_intent,
        EngineRoute::Engine(index),
    );
}

fn trade_link<C: ExecutionClient>(c: &mut CoreThread<C>, symbol: &str, status: FeedStatus) {
    c.dispatch(Ingest::StreamStatus(Box::new(StreamStatusUpdate {
        venue: VENUE,
        symbol: symbol.into(),
        stream: vike_model::StreamWord::TradeLink,
        status,
    })));
}

/// Two accounts of one venue, each on its own symbol, each holding one resting order.
fn two_accounts(config: CoreConfig) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core_of(
        engine_on(VENUE, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        vec![(500.0, alt_engine("ETHUSDT"))],
        config,
    );
    rest(&mut c, 0, "d1", "BTCUSDT", OrderCancelIntent::Unspecified);
    rest(&mut c, 1, "a1", "ETHUSDT", OrderCancelIntent::Unspecified);
    c
}

#[path = "account_stop/stop_effects.rs"]
#[cfg(test)]
mod stop_effects;

#[path = "account_stop/refused_verbs.rs"]
#[cfg(test)]
mod refused_verbs;

#[path = "account_stop/start_again.rs"]
#[cfg(test)]
mod start_again;
