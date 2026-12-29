//! `OrderBroker::contract_value` on a DECLARED mount: every leg answers the value its ACCOUNT books it by,
//! so a strategy that folds its own PnL (the position executor) and the ledger cannot disagree.
//!
//! FAILS BEFORE `LiveBrokerState::leg_values`: a named leg on a declared mount read `None`, so a
//! `ControllerHarness` executor folded a 50-point future at a multiplier of 1.

use vike_execution::{Command, SymbolAdmission};
use vike_model::{ContractValue, SymbolGrid, TripleBarrier};
use vike_strategy::{ControllerHarness, PositionExecutorOutcome};
use vike_strategy_lab::takers::momentum::MomentumController;

use super::*;
use vike_model::SymbolId;

/// Leg B is a 50-point future: one unit of its quantity is worth 50 of its price.
const FUTURE: ContractValue = ContractValue::linear(50.0);
/// Leg C is inverse: one unit is 100 of its quote currency.
const INVERSE: ContractValue = ContractValue::inverse(100.0);
/// Neither declared by the mount nor known to the account.
const NOWHERE: &str = "XRPUSDT";

/// Leg A at the account's default unit, leg B a future and leg C inverse — as the ACCOUNT books them.
fn valued_engine(client: ProbeClient) -> Engine<ProbeClient> {
    let mut e = engine(VENUE, LEG_A, client);
    e.account.admit_contract_value(LEG_B, FUTURE);
    e.account.admit_contract_value(LEG_C, INVERSE);
    e
}

/// Mounted on leg A, declaring legs B and C on the same venue.
fn mount_of(strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: vec![MountLeg::same_venue(LEG_B), MountLeg::same_venue(LEG_C)],
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: LEG_A.into(),
        interval: INTERVAL.into(),
        strategy: strategy.into(),
    }
}

type Reads = [Option<ContractValue>; 4];

/// What `contract_value` answered for legs A, B, C and an undeclared name, on every bar.
struct Values(Arc<Mutex<Vec<Reads>>>);

impl Strategy<LiveBroker<'_>> for Values {
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        let reads =
            [LEG_A, LEG_B, LEG_C, NOWHERE].map(|s| OrderBroker::contract_value(&*b, id_of(&*b, s)));
        self.0.lock().unwrap().push(reads);
    }
}

fn admit_leg_b_at(value: ContractValue) -> Command {
    admit_at(LEG_B, value)
}

fn admit_at(symbol: &str, value: ContractValue) -> Command {
    Command::AdmitSymbol(Box::new(SymbolAdmission {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE),
        symbol: symbol.into(),
        grid: SymbolGrid { tick_size: Some(0.01), lot_size: Some(0.001), ..SymbolGrid::default() },
        contract_value: Some(value),
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    }))
}

/// Each declared leg reads its account's own value on the mount's bar AND on a leg's bar: linear 1
/// for leg A, the 50-point future for leg B, the inverse value for leg C, and `None` for a symbol the
/// mount never declared. An admission that restates leg B's value is what the next dispatch reads.
#[test]
fn every_declared_leg_reads_the_value_its_account_books_it_by() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let w = wires();
    let probe = Box::new(Values(Arc::clone(&seen)));
    let handle = spawn_core(valued_engine(w.client), config(mount_of(probe)));
    // the first moment waits for every series the mount trades (decision 0307): legs B and C close with A
    for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, PRICE_B), (LEG_C, PRICE_C)] {
        close_bar(&handle, leg, 60_000, price);
    }
    // One FIFO lane: the admission folds before the next bar dispatches.
    handle.send_command(admit_leg_b_at(ContractValue::linear(25.0)));
    // the next close of every series the mount trades: it decides only with all of them (decision 0307 as amended
    // 2026-12-13)
    for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, PRICE_B), (LEG_C, PRICE_C)] {
        close_bar(&handle, leg, 180_000, price);
    }
    handle.shutdown_and_join();

    let seen = seen.lock().unwrap();
    let declared = [Some(ContractValue::linear(1.0)), Some(FUTURE), Some(INVERSE), None];
    assert_eq!(seen.len(), 6, "two closes of three bars reach the mount: {seen:?}");
    assert_eq!(seen[0], declared, "on the mount's own bar");
    assert_eq!(seen[1], declared, "on leg B's bar");
    assert_eq!(seen[2], declared, "on leg C's bar");
    assert_eq!(
        seen[3],
        [Some(ContractValue::linear(1.0)), Some(ContractValue::linear(25.0)), Some(INVERSE), None],
        "an admission that restates a leg's value re-resolves the table"
    );
}

/// **A declared leg quoted in another currency reads its value in the ACCOUNT's money**: leg B, a 50-point future
/// admitted in yen on a dollar account, answers its unit at the rate (`ContractValue::in_account`, the value its
/// account books it by), so a size a strategy works out from the account's money on it buys that money. It answered
/// the venue's unit at no rate: 128 times too few units here.
#[test]
fn a_declared_leg_quoted_in_another_currency_reads_its_value_at_its_rate() {
    const RATE: f64 = 1.0 / 128.0;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let w = wires();
    let mut e = valued_engine(w.client);
    e.quote_asset = vike_model::Asset::USD;
    let handle = spawn_core(e, config(mount_of(Box::new(Values(Arc::clone(&seen))))));
    let Command::AdmitSymbol(leg) = admit_leg_b_at(FUTURE) else { unreachable!() };
    handle.send_command(Command::AdmitSymbol(Box::new(SymbolAdmission {
        quote_currency: vike_model::currency_asset("JPY"),
        quote_rate: Some(RATE),
        rate_as_of_ms: Some(0),
        ..*leg
    })));
    for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, PRICE_B), (LEG_C, PRICE_C)] {
        close_bar(&handle, leg, 60_000, price);
    }
    handle.shutdown_and_join();

    let seen = seen.lock().unwrap();
    let in_dollars = FUTURE.in_account(RATE);
    assert_eq!(in_dollars, Some(ContractValue::linear(50.0 / 128.0)));
    assert_eq!(
        seen.first(),
        Some(&[Some(ContractValue::linear(1.0)), in_dollars, Some(INVERSE), None]),
        "leg B at its rate, the legs quoted in the account's currency as they stand"
    );
}

/// What `contract_value("")` (the mount's own value, the bar-step broker's field) answered on every bar.
struct OwnValue(Arc<Mutex<Vec<Option<ContractValue>>>>);

impl Strategy<LiveBroker<'_>> for OwnValue {
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        self.0.lock().unwrap().push(OrderBroker::contract_value(&*b, SymbolId::OWN));
    }
}

/// The mount's OWN contract value is read again once the account's values moved: the bar-step broker keeps it
/// between steps and re-reads it only when `Account::values_epoch` changed, so an admission that restates the
/// mounted symbol's unit on a paper engine (the one admission that writes it) reaches the next bar, and a bar with
/// nothing written reads the value it read before.
#[test]
fn the_mounts_own_value_is_read_again_once_an_admission_moves_it() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let w = wires();
    let mut e = engine(VENUE, LEG_A, w.client);
    e.set_tier(vike_model::AccountTier::Paper);
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: LEG_A.into(),
        interval: INTERVAL.into(),
        strategy: Box::new(OwnValue(Arc::clone(&seen))).into(),
    };
    let handle = spawn_core(e, config(mount));
    close_bar(&handle, LEG_A, 60_000, PRICE_A);
    close_bar(&handle, LEG_A, 120_000, PRICE_A);
    handle.send_command(admit_at(LEG_A, ContractValue::linear(4.0)));
    close_bar(&handle, LEG_A, 180_000, PRICE_A);
    close_bar(&handle, LEG_A, 240_000, PRICE_A);
    handle.shutdown_and_join();

    let seen = seen.lock().unwrap();
    let (unit, restated) = (Some(ContractValue::linear(1.0)), Some(ContractValue::linear(4.0)));
    assert_eq!(*seen, [unit, unit, restated, restated], "the restated unit from the next bar on");
}

/// A grid's (tick, lot), `None` when `instrument_grid` answered none.
type TickLot = Option<(Option<f64>, Option<f64>)>;

/// What `instrument_grid` of the mount's OWN symbol answered on every bar.
struct OwnGrid(Arc<Mutex<Vec<TickLot>>>);

impl Strategy<LiveBroker<'_>> for OwnGrid {
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        let grid = OrderBroker::instrument_grid(&*b, SymbolId::OWN);
        self.0.lock().unwrap().push(grid.map(|g| (g.tick_size, g.lot_size)));
    }
}

/// **The mount's OWN grid follows a statement of it alone** (decision 0337: the venue's grid moved): the bar before the
/// statement reads the grid the engine was built with, every bar after it the new one. The slot's broker keeps the grid
/// it took and takes it again only after a grid writer said it moved (`CoreThread::grid_moved`), so a statement's arm
/// that said nothing would read the old grid on the second bar.
#[test]
fn the_mounts_own_grid_follows_a_statement_of_it_alone() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let w = wires();
    let mut e = engine(VENUE, LEG_A, w.client);
    e.gate.limits.tick_size = Some(0.1);
    e.gate.limits.lot_size = Some(0.001);
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: LEG_A.into(),
        interval: INTERVAL.into(),
        strategy: Box::new(OwnGrid(Arc::clone(&seen))).into(),
    };
    let handle = spawn_core(e, config(mount));
    close_bar(&handle, LEG_A, 60_000, PRICE_A);
    let coarser =
        SymbolGrid { tick_size: Some(0.5), lot_size: Some(0.01), ..SymbolGrid::default() };
    let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE);
    handle.send_command(Command::AdmitSymbol(Box::new(SymbolAdmission::mount_grid(
        route_key, LEG_A, coarser,
    ))));
    close_bar(&handle, LEG_A, 120_000, PRICE_A);
    close_bar(&handle, LEG_A, 180_000, PRICE_A);
    handle.shutdown_and_join();

    let seen = seen.lock().unwrap();
    let (built, moved) = (Some((Some(0.1), Some(0.001))), Some((Some(0.5), Some(0.01))));
    assert_eq!(*seen, [built, moved, moved], "the new grid from the bar after the statement on");
}

/// What `instrument_grid` answered for legs B and C on every bar.
struct Grids(Arc<Mutex<Vec<[Option<vike_model::Grid>; 2]>>>);

impl Strategy<LiveBroker<'_>> for Grids {
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        let reads = [LEG_B, LEG_C].map(|s| OrderBroker::instrument_grid(&*b, id_of(&*b, s)));
        self.0.lock().unwrap().push(reads);
    }
}

/// A declared LEG reads the grid its engine's gate rounds its orders on (one broker plan, step 12: a
/// leg read `None`, so the order language could not snap a leg's level or count a trail on it): none
/// while the gate holds no row of its own for the leg, the row once an admission installs it, on the
/// mount's bar and on the leg's.
#[test]
fn a_declared_leg_reads_the_grid_its_engine_rounds_it_on() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let w = wires();
    let probe = Box::new(Grids(Arc::clone(&seen)));
    let handle = spawn_core(valued_engine(w.client), config(mount_of(probe)));
    // the first moment waits for every series the mount trades (decision 0307): legs B and C close with A
    for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, PRICE_B), (LEG_C, PRICE_C)] {
        close_bar(&handle, leg, 60_000, price);
    }
    handle.send_command(admit_leg_b_at(ContractValue::linear(25.0)));
    // the next close of every series the mount trades: it decides only with all of them (decision 0307 as amended
    // 2026-12-13)
    for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, PRICE_B), (LEG_C, PRICE_C)] {
        close_bar(&handle, leg, 120_000, price);
    }
    handle.shutdown_and_join();

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 6, "two closes of three bars reach the mount: {seen:?}");
    assert_eq!(seen[..3], [[None, None]; 3], "no row of its own for either leg yet");
    let ticks = seen[3][0].map(|g| (g.tick_size, g.lot_size));
    assert_eq!(ticks, Some((Some(0.01), Some(0.001))), "leg B's admitted row: {seen:?}");
    assert_eq!(seen[3][1], None, "leg C still holds no row of its own");
}

/// **A declared leg's grid follows a statement of it alone** (decision 0337 items 3 and 6: the datahub recorded a new
/// row of the leg and the tradehub's grid follower sent it, `SymbolAdmission::mount_grid`): the moment before the
/// statement reads the row the leg was declared with, the moment after it the new one. It is a core GRID WRITER: where
/// a slot's broker keeps its grid copy, the statement's dispatch must tell the mounts, or the second moment reads the
/// old row.
#[test]
fn a_declared_legs_grid_follows_a_statement_of_it_alone() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let w = wires();
    let mut e = valued_engine(w.client);
    // leg B declared at assembly on its own row (`declared_symbol_grids`), so never on demand
    let declared =
        SymbolGrid { tick_size: Some(0.01), lot_size: Some(0.001), ..SymbolGrid::default() };
    e.gate.limits.symbol_rows.set_grid(vike_marketdata::Symbol::new(LEG_B), declared);
    let handle = spawn_core(e, config(mount_of(Box::new(Grids(Arc::clone(&seen))))));
    for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, PRICE_B), (LEG_C, PRICE_C)] {
        close_bar(&handle, leg, 60_000, price);
    }
    let finer =
        SymbolGrid { tick_size: Some(0.005), lot_size: Some(0.0001), ..SymbolGrid::default() };
    let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE);
    handle.send_command(Command::AdmitSymbol(Box::new(SymbolAdmission::mount_grid(
        route_key, LEG_B, finer,
    ))));
    for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, PRICE_B), (LEG_C, PRICE_C)] {
        close_bar(&handle, leg, 120_000, price);
    }
    handle.shutdown_and_join();

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 6, "two closes of three bars reach the mount: {seen:?}");
    let leg_b = |at: usize| seen[at][0].map(|g| (g.tick_size, g.lot_size));
    assert_eq!(leg_b(0), Some((Some(0.01), Some(0.001))), "the row leg B was declared with");
    assert_eq!(leg_b(3), Some((Some(0.005), Some(0.0001))), "the new row, at the next moment");
}

/// The live core's `ControllerHarness`, observed: its terminal outcomes copied out after each hook.
struct Recorded {
    inner: ControllerHarness<MomentumController>,
    outcomes: Arc<Mutex<Vec<PositionExecutorOutcome>>>,
}

impl Recorded {
    fn publish(&self) {
        *self.outcomes.lock().unwrap() = self.inner.outcomes().to_vec();
    }
}

impl Strategy<LiveBroker<'_>> for Recorded {
    /// Leg B's bars alone reach the harness: the mount decides on every bar of its set (decision 0307 as amended
    /// 2026-12-13), and the momentum origin is one mark whatever symbol last invited it.
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        if bar.symbol.is_some_and(|s| s.as_str() == LEG_B) {
            self.inner.on_bar(b, bar);
        }
        self.publish();
    }
    fn on_fill(&mut self, b: &mut LiveBroker, f: &Fill) {
        self.inner.on_fill(b, f);
        self.publish();
    }
    fn on_order_event(&mut self, b: &mut LiveBroker, event: &OrderEvent) {
        self.inner.on_order_event(b, event);
    }
}

/// A long round trip on the 50-point future leg, entered at 50 and closed at 55: the executor
/// realizes 50 × (55 − 50) × 1 = 250, the ledger's number, not the 5 it folded at a unit of 1.
#[test]
fn the_harness_values_a_future_legs_pnl_at_its_account_value() {
    let outcomes = Arc::new(Mutex::new(Vec::new()));
    // Momentum threshold 0: the second leg-B bar opens long; take-profit +5 closes it.
    let controller =
        MomentumController::new(1.0, 0.0, TripleBarrier::new(Some(5.0), None, None, None));
    let recorded = Recorded {
        inner: ControllerHarness::new(controller, 10_000_000),
        outcomes: Arc::clone(&outcomes),
    };
    let w = wires();
    let handle = spawn_core(valued_engine(w.client), config(mount_of(Box::new(recorded))));
    let event = handle.event_sender();
    // every series the mount trades closes at each instant (decision 0307 as amended 2026-12-13): A and C flat
    let close_all = |ts: i64, b: f64| {
        for (leg, price) in [(LEG_A, PRICE_A), (LEG_B, b), (LEG_C, PRICE_C)] {
            close_bar(&handle, leg, ts, price);
        }
    };

    close_all(60_000, 50.0); // the momentum reference
    close_all(120_000, 51.0); // +1: the entry market order
    let order_client_ids = wait_for_submissions(&w.submissions, 1);
    event
        .blocking_send(Event::Fill(fill(&order_client_ids[0], VENUE.word(), LEG_B, 1, 1.0, 50.0)))
        .unwrap();
    close_all(180_000, 56.0); // through the 55 target: the close market order
    let order_client_ids = wait_for_submissions(&w.submissions, 2);
    event
        .blocking_send(Event::Fill(fill(&order_client_ids[1], VENUE.word(), LEG_B, -1, 1.0, 55.0)))
        .unwrap();
    handle.shutdown_and_join();

    let outcomes = outcomes.lock().unwrap();
    assert_eq!(outcomes.len(), 1, "one closed round trip on leg B: {outcomes:?}");
    assert_eq!((outcomes[0].entry_price, outcomes[0].exit_price), (50.0, 55.0));
    assert_eq!(outcomes[0].realized_pnl, 250.0, "50 × (55 − 50) × 1, at the account's value");
}
