//! Decision 0169, slice S1: an engine APPENDED to a RUNNING core (`Ingest::Accounts`).
//!
//! What an append must keep true, each one test: the new account joins the published set and folds
//! its own events; the existing account is untouched; the venue turns ambiguous (an untargeted order
//! is refused by name, never routed to either book); an engine added under a closed risk state
//! starts closed; a duplicate route key and a parcel of the wrong type are refused and the core
//! keeps running.

use vike_core::{NO_ACCOUNT_ROUTE_KEY, spawn_core_multi, spawn_core_without_accounts};
use vike_execution::testing::{RecordingClient, dyn_engine};
use vike_execution::{AccountChange, Command, Engine, ExecutionClient, Ingest};
use vike_model::OrderIntent;
use vike_model::TradingState;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{AccountState, Event};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use crate::kit::handle::CoreJoinGuard;
use vike_core::NoteCoreAccountId;
use vike_execution::testing::{said_note_in, said_notes_in};

/// The account each ACCOUNT STARTED line named, oldest first.
fn started(snap: &vike_execution::CoreSnapshot) -> Vec<String> {
    said_note_in(snap, NoteCoreAccountId::Started.word())
        .iter()
        .filter_map(|n| vike_execution::testing::param_text(n, "account"))
        .collect()
}

/// Whether the core said an ACCOUNT ADD refused line, of any of its causes.
fn add_refused(snap: &vike_execution::CoreSnapshot) -> bool {
    let causes = [
        NoteCoreAccountId::AddRefusedNoDoor,
        NoteCoreAccountId::AddRefusedParcel,
        NoteCoreAccountId::AddRefusedRunning,
    ];
    !said_notes_in(snap, &causes.map(|id| id.word())).is_empty()
}
use crate::kit::requests::binance_limit_for;
use vike_core::testkit::test_config;

type EngineBoxed = Engine<Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>>;

fn binance() -> EngineBoxed {
    dyn_engine(Venue::Binance, "BTCUSDT", Box::new(RecordingClient::<OrderSessions>::default()))
}

/// A second binance account: same canonical venue, its own route key.
fn binance_alt() -> EngineBoxed {
    let mut e = binance();
    e.route_key = vike_execution::testing::account_key("binance#ALT");
    e
}

fn balance(venue: &str, usdt: f64) -> Event {
    Event::AccountState(AccountState {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        balances: vec![(vike_model::Asset::USDT, usdt)],
        timestamp: 2,
        route_key: None,
    })
}

#[test]
fn an_added_engine_joins_the_published_set_and_folds_only_its_own_events() {
    let handle = CoreJoinGuard::new(spawn_core_multi(binance(), Vec::new(), test_config(10_000.0)));
    let cell = handle.snapshot_cell();
    handle.event_sender().add_account_engine(500.0, binance_alt()).unwrap();
    // The NEW account's lane stamps its route key; the default account's balance is not it.
    handle
        .event_sender()
        .routed(vike_execution::testing::account_key("binance#ALT"))
        .blocking_send(balance("binance", 700.0))
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert_eq!(snap.portfolio.venues.len(), 2, "the appended engine is a published block");
    assert_eq!(snap.portfolio.venues[0].balance, 0.0, "the account that was running is untouched");
    assert_eq!(snap.portfolio.venues[1].balance, 700.0, "the new account folded its own event");
    assert_eq!(snap.portfolio.venues[1].venue, Venue::Binance);
    assert_eq!(
        started(&snap),
        ["binance#ALT"],
        "the start is said in the recent-events ring: {:?}",
        snap.recent_events
    );
}

#[test]
fn after_the_add_an_untargeted_order_to_the_venue_is_refused_and_a_targeted_one_is_not() {
    let handle = CoreJoinGuard::new(spawn_core_multi(binance(), Vec::new(), test_config(10_000.0)));
    let cell = handle.snapshot_cell();
    handle.event_sender().add_account_engine(500.0, binance_alt()).unwrap();
    // The venue now has two accounts: an order that names only the EXCHANGE reaches neither book ...
    handle
        .try_command(Command::Order(OrderIntent::Submit(Box::new(binance_limit_for("u1", None)))))
        .unwrap();
    // ... while one that names the new account reaches its engine.
    let alt = AccountLabel::parse("ALT").unwrap();
    handle
        .try_command(Command::Order(OrderIntent::Submit(Box::new(binance_limit_for(
            "t1",
            Some(alt),
        )))))
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    let books = ["binance".to_string(), "binance#ALT".to_string()];
    let ambiguous =
        vike_model::accounts::account_ambiguity::refusal("submit", Venue::Binance, &books);
    assert!(
        said_note_in(&snap, ambiguous.id().word()).contains(&ambiguous.error_code()),
        "the untargeted order is refused by name, naming both candidates: {:?}",
        snap.recent_events
    );
    assert!(
        snap.orders.iter().all(|o| o.order_client_id != key("u1")),
        "the refused order is in no book"
    );
    assert!(
        snap.orders.iter().any(|o| o.order_client_id == key("t1")),
        "the order that named the new account was placed"
    );
}

#[test]
fn an_engine_added_under_a_halt_starts_halted() {
    let handle = CoreJoinGuard::new(spawn_core_multi(binance(), Vec::new(), test_config(10_000.0)));
    let cell = handle.snapshot_cell();
    handle.send_command(Command::SetTradingState(TradingState::Halted));
    handle.event_sender().add_account_engine(500.0, binance_alt()).unwrap();
    let alt = AccountLabel::parse("ALT").unwrap();
    handle
        .try_command(Command::Order(OrderIntent::Submit(Box::new(binance_limit_for(
            "h1",
            Some(alt),
        )))))
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    let placed = snap.orders.iter().find(|o| o.order_client_id == key("h1"));
    assert!(
        placed.is_none_or(|o| o.status.is_terminal()),
        "a hot start never reopens risk the core has closed: {placed:?}"
    );
}

#[test]
fn a_duplicate_route_key_is_refused_and_the_core_keeps_running() {
    let handle = CoreJoinGuard::new(spawn_core_multi(binance(), Vec::new(), test_config(10_000.0)));
    let cell = handle.snapshot_cell();
    // "binance" is the primary's own route key.
    handle.event_sender().add_account_engine(500.0, binance()).unwrap();
    handle.event_sender().blocking_send(balance("binance", 900.0)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert_eq!(snap.portfolio.venues.len(), 1, "no second engine for one account");
    assert_eq!(snap.portfolio.venues[0].balance, 900.0, "and the core still folds");
    assert!(add_refused(&snap), "{:?}", snap.recent_events);
}

/// Owner 2026-11-15 ("1.a"): a core with NO account. Its placeholder primary takes no order (refused terminally,
/// never resting anywhere), carries no capital, and the first account joins through the hot add like any other:
/// it trades, folds its own events, and is the whole capital base.
#[test]
fn a_core_with_no_account_refuses_every_order_until_an_account_joins_and_then_that_account_trades()
{
    let placeholder: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(vike_core::replay::ExecutionClientJournalReplay::<OrderSessions>::default());
    let handle = CoreJoinGuard::new(spawn_core_without_accounts(
        placeholder,
        Vec::new(),
        test_config(10_000.0),
    ));
    let cell = handle.snapshot_cell();
    // Before any account: an order for the venue reaches no engine that could send it.
    handle
        .try_command(Command::Order(OrderIntent::Submit(Box::new(binance_limit_for("n1", None)))))
        .unwrap();
    handle.event_sender().add_account_engine(500.0, binance()).unwrap();
    handle
        .try_command(Command::Order(OrderIntent::Submit(Box::new(binance_limit_for("t1", None)))))
        .unwrap();
    handle.event_sender().blocking_send(balance("binance", 700.0)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    let refused = snap.orders.iter().find(|o| o.order_client_id == key("n1"));
    assert!(
        refused.is_none_or(|o| o.status.is_terminal()),
        "an order before any account is refused, never resting: {refused:?}"
    );
    assert!(
        snap.orders.iter().any(|o| o.order_client_id == key("t1") && !o.status.is_terminal()),
        "the account that joined takes its order: {:?}",
        snap.orders
    );
    assert_eq!(snap.portfolio.venues.len(), 2, "the placeholder, then the account that joined");
    assert_eq!(snap.portfolio.venues[0].route_key, NO_ACCOUNT_ROUTE_KEY);
    assert_eq!(snap.portfolio.venues[1].route_key, vike_execution::testing::account_key("binance"));
    assert_eq!(snap.portfolio.venues[1].balance, 700.0, "the joined account folds its own events");
    assert_eq!(snap.portfolio.capital_base, 500.0, "the placeholder is no capital");
    assert_eq!(started(&snap), ["binance"], "{:?}", snap.recent_events);
}

#[test]
fn a_parcel_of_the_wrong_type_is_refused_and_the_core_keeps_running() {
    let handle = CoreJoinGuard::new(spawn_core_multi(binance(), Vec::new(), test_config(10_000.0)));
    let cell = handle.snapshot_cell();
    let wrong = AccountChange::AddEngine { seed: 1.0, engine: Box::new(7_u8), facts: Vec::new() };
    handle.event_sender().ingest.blocking_send(Ingest::Accounts(Box::new(wrong))).unwrap();
    handle.event_sender().blocking_send(balance("binance", 900.0)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert_eq!(snap.portfolio.venues.len(), 1);
    assert_eq!(snap.portfolio.venues[0].balance, 900.0);
    assert!(add_refused(&snap), "{:?}", snap.recent_events);
}
