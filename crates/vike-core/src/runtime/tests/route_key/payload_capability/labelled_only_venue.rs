//! A venue of labelled accounts only: its events reach its own engines, the cold rungs, the unattributed log.

use super::*;
use vike_order_sessions::OrderSessions;

// -------------------------------------------------------------------------------------------
// A VENUE EVENT NEVER REACHES AN ENGINE OF ANOTHER EXCHANGE — the venue that runs only LABELLED
// accounts.
//
// `multi_account` means "two engines share one exchange". With binance's DEFAULT account at engine 0
// and bybit's ONLY account the labelled `bybit#DEMO`, nothing is shared, so the flag is false and the
// venue lookup (`sole_account_of("bybit")`, a route key that is exactly the bare venue) finds NO
// engine: bybit has no default account. The last line of `route_event_via` then answered ENGINE 0,
// which is binance's. A bybit fill on a symbol binance also mounts PANICKED the fold at
// `Account::apply_fill`'s venue assert; an UNSTAMPED bybit funding payment was booked into binance's
// balance (the engine has no venue check there) while a STAMPED one was dropped by binance's own key
// check, so the labelled account lost every funding payment, liquidation and balance it was sent;
// and `bybit#DEMO`, whose own orders carry an `order_client_id_venue` row, never saw a fill of its own.
//
// The rule these tests hold: an event reaches an engine of ITS OWN venue, found by the payload's
// stamped route key, then its order client id, then (a fill) its ring, then, for an event that names nothing,
// the venue's ONLY live engine (there is only one account it can belong to: no guess). With none
// or several, a stamped key that names no engine, or a ring that names an account nobody runs
// here, it is FOREIGN: logged as UNATTRIBUTED, folded nowhere, never a panic.
// -------------------------------------------------------------------------------------------

const DEMO_KEY: &str = "bybit#DEMO";
const LIVE_KEY: &str = "bybit#LIVE";

/// binance's DEFAULT account at engine 0 and bybit's ONLY account, labelled, at engine 1, both on
/// [`SYMBOL`] (the same ticker on two exchanges is ordinary; it is what lets engine 0 ACCEPT a bybit
/// fill, which is what used to reach the assert).
fn default_binance_and_labelled_only_bybit() -> CoreThread<RecordingClient<OrderSessions>> {
    core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![(0.0, engine_with_account_venue(BYBIT, DEMO_KEY, BYBIT, SYMBOL))],
        CoreConfig::default(),
    )
}

/// A bybit fill as the venue emits it: the canonical venue, no account, the order client id the caller names.
fn bybit_fill(symbol: &str, order_client_id: &str, trade_id: &'static str, qty: f64) -> Event {
    let mut event = wire_fill(symbol, trade_id, qty);
    if let Event::Fill(f) = &mut event {
        f.venue = BYBIT;
        f.order_client_id = vike_order_sessions::test_support::key(order_client_id);
    }
    event
}

fn bybit_funding(route_key: Option<&str>, amount: f64) -> Event {
    Event::Funding(vike_model::events::FundingEvent {
        venue: BYBIT,
        symbol: SYMBOL.into(),
        position_side: vike_model::events::PositionSide::Both,
        funding_rate: 0.0001,
        amount,
        mark_price: None,
        timestamp: 1,
        route_key: route_key.map(vike_execution::testing::account_key),
        currency: None,
    })
}

fn bybit_account_state(route_key: Option<&str>, balance: f64) -> Event {
    Event::AccountState(vike_model::events::AccountState {
        venue: BYBIT,
        balances: vec![(vike_model::Asset::USDT, balance)],
        timestamp: 1,
        route_key: route_key.map(vike_execution::testing::account_key),
    })
}

fn bybit_liquidation(route_key: Option<&str>, qty: f64, trade_id: &str) -> Event {
    Event::PositionLiquidated(vike_model::events::PositionLiquidated {
        venue: BYBIT,
        symbol: SYMBOL.into(),
        position_side: vike_model::events::PositionSide::Both,
        qty,
        liquidation_price: 100.0,
        fee: 0.0,
        timestamp: 1,
        trade_id: vike_model::events::TradeId::new(trade_id).ok(),
        route_key: route_key.map(vike_execution::testing::account_key),
        fee_currency: None,
    })
}

fn no_position_anywhere(core: &CoreThread<RecordingClient<OrderSessions>>) -> bool {
    (0..=core.hot.extra_engines.len()).all(|i| core.engine(i).account.positions.is_empty())
}

/// How many `UNATTRIBUTED` notes the core said, of any kind (one id per kind).
fn unattributed_notes(core: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    let words: Vec<&str> = NoteCoreRoutingId::ALL
        .into_iter()
        .filter(|id| id.template().starts_with("UNATTRIBUTED"))
        .map(NoteCoreRoutingId::word)
        .collect();
    crate::runtime::test_support::said_notes(core, &words).len()
}

/// ⚠ **THE MEASURED PANIC, and its answer.** A ring-less fill of bybit with an order client id nobody here placed,
/// on a symbol binance's engine 0 accepts: it used to route to engine 0 and abort the fold at the
/// venue assert. Bybit runs exactly ONE account, `bybit#DEMO` at engine 1, so that account is the
/// only one it can belong to: it books THERE, and binance's engine never sees it.
#[test]
fn a_ring_less_order_client_id_less_fill_of_a_labelled_only_venue_books_into_its_only_account() {
    let mut core = default_binance_and_labelled_only_bybit();
    assert!(core.rare & RARE_MULTI_ACCOUNT == 0, "no exchange has two engines: the flag is false");
    assert_eq!(
        core.engine_index_for_sole_account_of(BYBIT),
        None,
        "premise: bybit has no DEFAULT account, so the venue lookup finds no engine"
    );

    for (order_client_id, trade_id) in [("somebody-elses", "f-1"), ("", "f-2")] {
        let fill = bybit_fill(SYMBOL, order_client_id, trade_id, 2.0);
        // The fold FIRST: this call is the one that panicked, at `Account::apply_fill`'s venue assert.
        core.dispatch(Ingest::Event(fill.clone()));
        assert_eq!(core.route_event(&fill), Some(1), "bybit's only account, not engine 0");
    }
    assert_eq!(held_at(&core, 1, BYBIT.word(), SYMBOL), 4.0, "both booked into bybit#DEMO");
    assert!(core.engine(0).account.positions.is_empty(), "…and nothing into binance's account");
    assert_eq!(unattributed_notes(&core), 0, "an attributed fill says nothing");
}

/// **The same fill of a venue with TWO labelled accounts is FOREIGN**: nothing says which one it
/// belongs to and none is picked. Routed nowhere, said once per fill, nothing booked anywhere.
#[test]
fn a_ring_less_order_client_id_less_fill_of_a_venue_with_two_labelled_accounts_is_unattributed() {
    let mut core = default_and_two_labelled(BYBIT, DEMO_KEY, LIVE_KEY);
    assert!(core.rare & RARE_MULTI_ACCOUNT != 0, "bybit holds two engines");
    assert_eq!(core.engine_index_for_venue_symbol(BYBIT, SYMBOL), None, "the symbol cannot decide");

    let fill = bybit_fill(SYMBOL, "somebody-elses", "f-3", 2.0);
    core.dispatch(Ingest::Event(fill.clone()));
    assert!(no_position_anywhere(&core), "booked into NONE of the three accounts");
    assert_eq!(unattributed_notes(&core), 1, "and said, once");
    assert_eq!(core.route_event(&fill), None, "not engine 0, which is binance's");
}

/// A ring only claims a fill of its OWN exchange. A binance ring on a bybit fill names nothing of
/// bybit's and is ignored: with ONE bybit account the fill still goes to that account, with TWO it is
/// foreign — never to the binance account the ring names. A ring that names ANOTHER bybit account
/// (one this core runs no engine for) says the fill belongs to THAT account, which is not ours to
/// book it into: foreign, even though bybit has exactly one engine here.
#[test]
fn a_ring_of_another_exchange_does_not_claim_a_labelled_only_venues_fill() {
    let mut one = default_binance_and_labelled_only_bybit();
    let fill = bybit_fill(SYMBOL, "", "f-4", 2.0);
    assert_eq!(one.route_event_via(&fill, ring(ACCOUNT_A)), Some(1));
    for other in ["bybit#NEVERMOUNTED", "bybit#OTHER", BYBIT.word()] {
        assert_eq!(one.route_event_via(&fill, ring(other)), None, "a ring naming {other}");
    }
    one.dispatch(from_ring(fill, ACCOUNT_A, 1));
    assert_eq!(held_at(&one, 1, BYBIT.word(), SYMBOL), 2.0, "the only bybit account's");
    assert!(one.engine(0).account.positions.is_empty());
    one.dispatch(from_ring(bybit_fill(SYMBOL, "", "f-6", 5.0), "bybit#OTHER", 2));
    assert_eq!(
        held_at(&one, 1, BYBIT.word(), SYMBOL),
        2.0,
        "bybit#OTHER's fill is not bybit#DEMO's"
    );
    assert_eq!(unattributed_notes(&one), 1, "…and it is said");

    let mut two = default_and_two_labelled(BYBIT, DEMO_KEY, LIVE_KEY);
    let fill = bybit_fill(SYMBOL, "", "f-5", 2.0);
    assert_eq!(two.route_event_via(&fill, ring(ACCOUNT_A)), None);
    assert_eq!(two.route_event_via(&fill, ring("bybit#NEVERMOUNTED")), None);
    two.dispatch(from_ring(fill, ACCOUNT_A, 1));
    assert!(no_position_anywhere(&two));
    assert_eq!(unattributed_notes(&two), 1);
}

/// **The fill of an order OF OURS follows its order client id to its account**, whatever the flag says: the
/// row `order_client_id_venue` holds for a labelled account's order was never read on a core where
/// `multi_account` is false, so the labelled account's own fills were booked nowhere (or, with a
/// symbol engine 0 accepts, panicked the fold).
#[test]
fn a_labelled_only_venues_own_order_fills_into_its_account() {
    let mut core = default_binance_and_labelled_only_bybit();
    core.set_row_of_name(&oid("ours-on-bybit"), 1);

    let fill = bybit_fill(SYMBOL, "ours-on-bybit", "o-1", 2.0);
    assert_eq!(core.route_event(&fill), Some(1));

    core.dispatch(Ingest::Event(fill));
    assert_eq!(held_at(&core, 1, BYBIT.word(), SYMBOL), 2.0, "booked into bybit#DEMO");
    assert!(core.engine(0).account.positions.is_empty(), "…and not into binance's account");
    assert_eq!(unattributed_notes(&core), 0, "an attributed fill says nothing");
}

/// A fill that arrives in the labelled account's ring is that account's, with no order client id of ours.
#[test]
fn a_ring_tagged_fill_of_a_labelled_only_venue_books_into_that_account() {
    let mut core = default_binance_and_labelled_only_bybit();
    let fill = bybit_fill(SYMBOL, "manual-trade", "r-1", 3.0);
    assert_eq!(core.route_event_via(&fill, ring(DEMO_KEY)), Some(1));

    core.dispatch(from_ring(fill, DEMO_KEY, 1));
    assert_eq!(held_at(&core, 1, BYBIT.word(), SYMBOL), 3.0);
    assert!(core.engine(0).account.positions.is_empty());
    assert_eq!(unattributed_notes(&core), 0);
}

/// The three payloads without an order client id carry the account's route key, stamped by its lane: that key is
/// the whole answer for a labelled-only venue. UNSTAMPED, they go to the venue's ONLY account when
/// it has exactly one (an unstamped funding payment used to be booked into binance's balance, with no
/// error anywhere) and are foreign when it has several. A key that names no account of the venue is
/// foreign even when the venue has one: the payload said it belongs to another account.
#[test]
fn the_stamped_payloads_of_a_labelled_only_venue_reach_their_account_and_unstamped_ones_the_only_one()
 {
    let mut one = default_binance_and_labelled_only_bybit();

    for stamped in [
        bybit_funding(Some(DEMO_KEY), -5.0),
        bybit_account_state(Some(DEMO_KEY), 900.0),
        bybit_liquidation(Some(DEMO_KEY), 1.0, "liq-1"),
    ] {
        assert_eq!(one.route_event(&stamped), Some(1), "stamped: bybit#DEMO's");
    }
    for unstamped in [
        bybit_funding(None, -5.0),
        bybit_account_state(None, 900.0),
        bybit_liquidation(None, 1.0, "liq-2"),
    ] {
        assert_eq!(one.route_event(&unstamped), Some(1), "unstamped: the only bybit account's");
    }
    for elsewhere in [
        bybit_funding(Some("bybit#NEVERMOUNTED"), -5.0),
        bybit_account_state(Some(ACCOUNT_A), 900.0),
        bybit_liquidation(Some("bybit#NEVERMOUNTED"), 1.0, "liq-3"),
    ] {
        assert_eq!(one.route_event(&elsewhere), None, "a key naming another account is not ours");
    }

    one.dispatch(Ingest::Event(bybit_funding(None, -5.0)));
    assert_eq!(one.engine(1).account.funding_paid, -5.0, "bybit#DEMO paid it");
    assert_eq!(one.engine(0).account.funding_paid, 0.0, "binance paid nothing bybit owes");

    let mut two = default_and_two_labelled(BYBIT, DEMO_KEY, LIVE_KEY);
    for unstamped in [
        bybit_funding(None, -5.0),
        bybit_account_state(None, 900.0),
        bybit_liquidation(None, 1.0, "liq-4"),
    ] {
        assert_eq!(two.route_event(&unstamped), None, "two accounts: no account to give it to");
    }
    two.dispatch(Ingest::Event(bybit_funding(None, -5.0)));
    assert!((0..=2).all(|i| two.engine(i).account.funding_paid == 0.0), "nobody paid it");
    two.dispatch(Ingest::Event(bybit_funding(Some(LIVE_KEY), -7.0)));
    assert_eq!(two.engine(2).account.funding_paid, -7.0, "the stamped one is bybit#LIVE's");
    assert_eq!(two.engine(1).account.funding_paid, 0.0);
}

/// **A STOPPED account is no account of the exchange** (decision 0169): the only LIVE bybit engine
/// takes an unlabelled event although a retired one sits beside it, and a venue whose only engine is
/// retired has no account left to give it to.
#[test]
fn a_retired_engine_does_not_count_as_an_account_of_the_venue() {
    let mut core = default_and_two_labelled(BYBIT, DEMO_KEY, LIVE_KEY);
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1)); // bybit#DEMO was stopped, bybit#LIVE runs
    let fill = bybit_fill(SYMBOL, "", "t-1", 1.0);
    assert_eq!(core.route_event(&fill), Some(2), "the one live bybit account");
    core.dispatch(Ingest::Event(fill));
    assert_eq!(held_at(&core, 2, BYBIT.word(), SYMBOL), 1.0);
    assert!(
        core.engine(1).account.positions.is_empty() && core.engine(0).account.positions.is_empty()
    );

    let mut none_left = default_binance_and_labelled_only_bybit();
    none_left.cold.retired_engines.with(&mut none_left.rare, |r| r.push(1));
    assert_eq!(none_left.route_event(&bybit_fill(SYMBOL, "", "t-2", 1.0)), None);
}

/// A venue no engine of this process runs (okx here) is foreign whole: its fill reaches no engine.
#[test]
fn a_fill_of_a_venue_this_process_does_not_run_is_unattributed() {
    let mut core = default_binance_and_labelled_only_bybit();
    let mut fill = bybit_fill(SYMBOL, "", "k-1", 1.0);
    if let Event::Fill(f) = &mut fill {
        f.venue = vike_model::Venue::Okx;
    }
    assert_eq!(core.route_event(&fill), None);
    core.dispatch(Ingest::Event(fill));
    assert!(no_position_anywhere(&core));
}

/// The same hole on a node that IS multi-account elsewhere: binance holds two engines, bybit one
/// labelled engine on a symbol of its own. The symbol rung still answers for a bybit fill on bybit's
/// symbol (it always did); a bybit fill on binance's symbol falls through every rung and used to land
/// on engine 0. It reaches bybit's only account now, which does not trade the symbol and drops it:
/// nothing is booked, and nothing panics.
#[test]
fn a_labelled_only_venue_on_a_multi_account_node_is_never_answered_by_engine_zero() {
    const BYBIT_SYMBOL: &str = "SOLUSDT";
    let mut core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![
            (0.0, engine_with_account_venue(CANON, ALT, CANON, SYMBOL)),
            (0.0, engine_with_account_venue(BYBIT, DEMO_KEY, BYBIT, BYBIT_SYMBOL)),
        ],
        CoreConfig::default(),
    );
    assert!(core.rare & RARE_MULTI_ACCOUNT != 0, "binance holds two engines");
    core.set_row_of_name(&oid("ours-on-bybit"), 2);

    // Unchanged answers: the symbol rung, the order client id rung, the ring rung.
    assert_eq!(core.route_event(&bybit_fill(BYBIT_SYMBOL, "", "m-1", 1.0)), Some(2));
    assert_eq!(core.route_event(&bybit_fill(SYMBOL, "ours-on-bybit", "m-2", 1.0)), Some(2));
    assert_eq!(core.route_event_via(&bybit_fill(SYMBOL, "", "m-3", 1.0), ring(DEMO_KEY)), Some(2));

    // The hole: no rung names bybit's engine, and engine 0 is binance's.
    let foreign = bybit_fill(SYMBOL, "somebody-elses", "m-4", 1.0);
    core.dispatch(Ingest::Event(foreign.clone()));
    assert!(no_position_anywhere(&core), "bybit's only account does not trade it: dropped there");
    assert_eq!(core.route_event(&foreign), Some(2), "…and it was bybit's, not engine 0's");
    assert_eq!(
        core.route_event_via(&foreign, ring("bybit#OTHER")),
        None,
        "a ring naming a bybit account nobody runs here is not bybit#DEMO's either"
    );
}

/// **CONTROLS: what routed correctly before routes identically.** One default account per venue (the
/// gated shape): the venue decides, an order client id row, a ring and the symbol are never consulted, and every
/// fill books exactly where it always did.
#[test]
fn one_default_account_per_venue_books_every_fill_where_it_always_did() {
    let mut core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![(0.0, engine_with_account_venue(BYBIT, BYBIT.word(), BYBIT, SYMBOL))],
        CoreConfig::default(),
    );
    assert!(core.rare & RARE_MULTI_ACCOUNT == 0);
    core.set_row_of_name(&oid("ours-on-bybit"), 1);

    let binance = wire_fill(SYMBOL, "c-1", 1.0);
    let bybit_plain = bybit_fill(SYMBOL, "", "c-2", 2.0);
    let bybit_ours = bybit_fill(SYMBOL, "ours-on-bybit", "c-3", 3.0);
    assert_eq!(core.route_event(&binance), Some(0));
    assert_eq!(core.route_event(&bybit_plain), Some(1));
    assert_eq!(core.route_event(&bybit_ours), Some(1));
    assert_eq!(
        core.route_event_via(&bybit_plain, ring("binance")),
        Some(1),
        "the ring is not read"
    );

    core.dispatch(Ingest::Event(binance));
    core.dispatch(Ingest::Event(bybit_plain));
    core.dispatch(from_ring(bybit_ours, BYBIT.word(), 1));
    assert_eq!(held_at(&core, 0, CANON.word(), SYMBOL), 1.0);
    assert_eq!(held_at(&core, 1, BYBIT.word(), SYMBOL), 5.0);
    assert_eq!(unattributed_notes(&core), 0);
}

// -------------------------------------------------------------------------------------------
// THE ORDER CLIENT ID AND RING RUNGS OF THE COLD RESOLVER — each pinned by the one case the "only live engine"
// rung cannot answer, so deleting the rung turns a test red.
//
// With ONE live bybit engine the sole-engine rung names it whatever the order client id row or ring say, so the
// two rungs above it only differ when the venue's ONLY engine is STOPPED (decision 0169): the
// sole-engine rung then counts no account and answers `None`. That is the owner-principle case: a
// stopped account's last fill of an order OF OURS (it carries an `order_client_id_venue` row, or arrives in the
// account's own ring) follows its order's id to that engine. `Engine::on_event` folds it
// there like any other (a stopped engine stays in the list "to fold its last events",
// `Self::engine_index_for_route_key`), so what the code does is: ROUTED to the stopped engine and
// BOOKED into its account; nothing reaches another engine, and nothing is dropped as foreign.
// -------------------------------------------------------------------------------------------

/// The stopped sole engine and a late fill of ITS OWN order, which has a row: it books into that
/// engine's account. A fill that names no order of ours (the control) stays foreign.
#[test]
fn a_late_fill_of_a_stopped_accounts_own_order_follows_its_order_client_id_to_that_engine() {
    let mut core = default_binance_and_labelled_only_bybit();
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1)); // bybit#DEMO was stopped, and it is bybit's only engine
    core.set_row_of_name(&oid("ours-on-bybit"), 1);

    let fill = bybit_fill(SYMBOL, "ours-on-bybit", "s-1", 2.0);
    assert_eq!(core.route_event(&fill), Some(1), "its own order's engine, stopped or not");
    core.dispatch(Ingest::Event(fill));
    assert_eq!(
        held_at(&core, 1, BYBIT.word(), SYMBOL),
        2.0,
        "the stopped engine still folds its last fill"
    );
    assert!(core.engine(0).account.positions.is_empty(), "…and binance's engine never sees it");
    assert_eq!(unattributed_notes(&core), 0, "…and it is not dropped as foreign");

    // CONTROL: the same stopped venue, a fill naming no order of ours: no live account is left.
    assert_eq!(core.route_event(&bybit_fill(SYMBOL, "", "s-2", 1.0)), None);
}

/// The same through the gateway door: the stopped account's OWN ring names its engine (the route-key
/// lookup answers a stopped engine when no live one carries the key), with no order client id of ours on the fill.
#[test]
fn a_late_fill_in_a_stopped_accounts_own_ring_follows_the_ring_to_that_engine() {
    let mut core = default_binance_and_labelled_only_bybit();
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1));

    let fill = bybit_fill(SYMBOL, "", "s-3", 3.0);
    assert_eq!(core.route_event_via(&fill, ring(DEMO_KEY)), Some(1));
    core.dispatch(from_ring(fill, DEMO_KEY, 1));
    assert_eq!(held_at(&core, 1, BYBIT.word(), SYMBOL), 3.0);
    assert!(core.engine(0).account.positions.is_empty());
    assert_eq!(unattributed_notes(&core), 0);

    // CONTROL: no ring, no row: nothing names the stopped account.
    assert_eq!(core.route_event(&bybit_fill(SYMBOL, "", "s-4", 1.0)), None);
}

/// A row that names an engine of ANOTHER exchange (no core path writes one; a venue echoing an order client id it
/// was never given is the only way to meet it) never books there. The cold resolver ignores it: with
/// one live bybit account the fill goes to that account (the sole-engine rung). The multi-account
/// branch trusts its row as it always has (a compare fewer per fill), so there the fill IS routed to
/// the binance engine, and `Account::apply_fill` refuses it: nothing is booked, nothing panics.
#[test]
fn an_order_client_id_row_naming_another_exchanges_engine_never_books_there() {
    let mut one = default_binance_and_labelled_only_bybit();
    one.set_row_of_name(&oid("row-to-binance"), 0);
    assert_eq!(one.route_event(&bybit_fill(SYMBOL, "row-to-binance", "w-1", 1.0)), Some(1));

    let mut two = default_and_two_labelled(BYBIT, DEMO_KEY, LIVE_KEY);
    two.set_row_of_name(&oid("row-to-binance"), 0);
    let fill = bybit_fill(SYMBOL, "row-to-binance", "w-2", 1.0);
    assert_eq!(two.route_event(&fill), Some(0), "the multi-account branch trusts its row");
    two.dispatch(Ingest::Event(fill));
    assert!(no_position_anywhere(&two), "…and the account refuses a fill of another venue");
}

// -------------------------------------------------------------------------------------------
// THE UNATTRIBUTED LOG IS RATE LIMITED — it now covers funding, liquidation, account state and
// venues no engine runs, and it allocates on the fold thread.
//
// The first `UNATTRIBUTED_FULL_LINES` events of each KIND log in full (a WARN and a recent-events
// note); after that the arm only counts, allocating nothing, and one summary WARN per
// `UNATTRIBUTED_WINDOW_MS` of core clock carries the counts. Nothing is serialized.
// -------------------------------------------------------------------------------------------

use tracing_test::traced_test;

/// What only a FULL UNATTRIBUTED line says, and what only the summary says.
const FULL_LINE: &str = "it names no order this process placed";
const SUMMARY_LINE: &str = "SUPPRESSED";

fn lines_with(lines: &[&str], needle: &str) -> usize {
    lines.iter().filter(|l| l.contains(needle)).count()
}

/// `default_and_two_labelled(BYBIT, DEMO_KEY, LIVE_KEY)` on a clock the test steps.
fn two_labelled_bybit_on_a_step_clock()
-> (CoreThread<RecordingClient<OrderSessions>>, std::sync::Arc<std::sync::atomic::AtomicI64>) {
    let clock = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
    let read = std::sync::Arc::clone(&clock);
    let core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        vec![
            (0.0, engine_with_account_venue(BYBIT, DEMO_KEY, BYBIT, SYMBOL)),
            (0.0, engine_with_account_venue(BYBIT, LIVE_KEY, BYBIT, SYMBOL)),
        ],
        CoreConfig {
            clock: Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed)),
            ..CoreConfig::default()
        },
    );
    (core, clock)
}

fn foreign_fill_at(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    clock: &std::sync::atomic::AtomicI64,
    ms: i64,
    n: usize,
) {
    clock.store(ms, std::sync::atomic::Ordering::Relaxed);
    for _ in 0..n {
        core.dispatch(Ingest::Event(bybit_fill(SYMBOL, "", "u-1", 1.0)));
    }
}

/// A flood of one kind logs five full lines and says nothing more inside the window; the allowance
/// is PER KIND, so the first funding payments after a fill flood still get their lines.
#[traced_test]
#[test]
fn the_first_unattributed_events_of_each_kind_log_in_full_and_the_flood_does_not() {
    let (mut core, clock) = two_labelled_bybit_on_a_step_clock();
    foreign_fill_at(&mut core, &clock, 1_000, 20);
    assert_eq!(unattributed_notes(&core), 5, "five full notes for twenty fills");

    for _ in 0..20 {
        core.dispatch(Ingest::Event(bybit_funding(None, -1.0)));
    }
    assert_eq!(unattributed_notes(&core), 10, "a second kind gets its own five");
    logs_assert(|lines: &[&str]| match lines_with(lines, FULL_LINE) {
        10 => Ok(()),
        n => Err(format!("wanted 10 full UNATTRIBUTED lines for 40 events, got {n}")),
    });
}

/// After the allowance the arm counts, and ONE summary per window carries the counts; a quiet window
/// emits nothing, and the next window starts clean.
#[traced_test]
#[test]
fn the_unattributed_flood_is_summarised_once_per_window() {
    let (mut core, clock) = two_labelled_bybit_on_a_step_clock();
    foreign_fill_at(&mut core, &clock, 0, 8); // 5 full, 3 suppressed: the window opens at 0
    foreign_fill_at(&mut core, &clock, 9_999, 1); // inside the window: nothing said
    foreign_fill_at(&mut core, &clock, 10_000, 1); // the window closes: ONE summary, 5 events
    foreign_fill_at(&mut core, &clock, 10_001, 3); // the next window: nothing yet
    foreign_fill_at(&mut core, &clock, 20_000, 1); // ONE more summary, 4 events

    assert_eq!(unattributed_notes(&core), 5, "the summaries are log lines, not notes");
    logs_assert(|lines: &[&str]| {
        let (full, summaries) = (lines_with(lines, FULL_LINE), lines_with(lines, SUMMARY_LINE));
        if (full, summaries) != (5, 2) {
            return Err(format!("wanted 5 full lines and 2 summaries, got {full} and {summaries}"));
        }
        match (lines_with(lines, "fills=5"), lines_with(lines, "fills=4")) {
            (1, 1) => Ok(()),
            counts => Err(format!("the summaries must carry 5 then 4 fills, got {counts:?}")),
        }
    });
}
