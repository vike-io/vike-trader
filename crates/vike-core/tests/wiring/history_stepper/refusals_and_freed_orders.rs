//! What the stepper refuses (bars out of order, the GTD sweep, a clock moving back) and the finished order it frees.

use super::*;

#[test]
#[should_panic(expected = "a stepped series' bars open at strictly increasing times")]
fn a_stepped_series_refuses_bars_out_of_order() {
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), CoreConfig::default(), START);
    let mut bars = source_bars(3);
    bars.swap(1, 2);
    let _ = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        Arc::new(bars),
    );
}

/// Buys 1 at market on its first bar, placed under an id so its events are heard (decision 0313), and records the
/// id of every order that ended (the one its place returned: a strategy hears no order client id, plan D's B3).
struct BuyOnce {
    placed: bool,
    ended: Arc<std::sync::Mutex<Vec<Option<vike_model::OrderStrategyId>>>>,
}

impl Strategy<LiveBroker<'_>> for BuyOnce {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.placed, true) {
            let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
            vike_model::OrderBroker::place(
                broker,
                own,
                "buy",
                1,
                1.0,
                vike_model::OrderPlacement::Market,
                false,
            );
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if event.kind.is_terminal() {
            self.ended.lock().expect("ended").push(event.order_strategy_id);
        }
    }
}

/// **A history core frees a finished order, its id with it, and still refuses the id brought again**
/// (`OrderRegistry::free_finished`, which `CoreStepper::new` sets): the strategy's filled order leaves the registry at
/// the end of the dispatch that saw it fill (a history core keeps no linger), no spent id is kept (`status_of` answers
/// `None`, the owner's «yes» of 2026-12-15), and an operator's submit under it is refused all the same, as an id of the
/// core's own minted space that no order holds (`refuse_minted_space_ids`, decision 0207's amendment of 2026-11-28):
/// nothing registered, nothing held under it.
#[test]
fn a_stepped_core_frees_a_finished_order_and_its_id_stays_refused() {
    use vike_execution::Command;
    use vike_model::{OrderIntent, OrderRequest};

    let ended = Arc::new(std::sync::Mutex::new(Vec::new()));
    let strategy = BuyOnce { placed: false, ended: Arc::clone(&ended) };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_of(vike_model::Venue::Sim, "BTCUSDT", "1h", Box::new(strategy))),
        ..CoreConfig::default()
    };
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    // the order's client id, read off the registry while it holds the order (the strategy hears none)
    let mut held = None;
    for k in 0..4 {
        stepper.at(START + (k + 1) * HOUR);
        stepper.send(bar_close(k));
        stepper.boundary();
        held = held.or_else(|| stepper.engine(0).registry.keys().next());
    }
    assert_eq!(
        *ended.lock().expect("ended"),
        vec![vike_model::OrderStrategyId::new(1)],
        "the market order filled, heard under the id its place returned"
    );
    let id = held.expect("the registry held the order");
    let registry = &stepper.engine(0).registry;
    assert!(registry.get(&id).is_none(), "freed: {:?}", registry.keys().collect::<Vec<_>>());
    assert_eq!(registry.status_of(&id), None, "no spent id kept");
    let kept = registry.len();
    stepper.send(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        order_client_id: id,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        ..Default::default()
    })))));
    let registry = &stepper.engine(0).registry;
    assert_eq!(registry.len(), kept, "the reused id registered nothing");
    assert_eq!(
        registry.status_of(&id),
        None,
        "and holds nothing under it (refused: of our space, no order holds it)"
    );
    assert_eq!(stepper.fault(), None);

    // The paper book's own fill folded past the trade-id ledger (it mints each id once); a fill sent in as a venue
    // message meets the ledger as on a live core: its redelivery folds nothing.
    assert_eq!(stepper.engine(0).seen_trade_ids().count(), 0, "the own-book fill is not ledgered");
    let before = stepper_position(&stepper);
    let sent = || {
        Ingest::Event(vike_model::events::Event::Fill(vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::new("venue-1").expect("a non-empty trade id"),
            order_client_id: Default::default(),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            last_qty: 0.5,
            last_price: 100.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".into(),
            timestamp: START,
            mark_price: Some(100.0),
            position_side: vike_model::events::PositionSide::Both,
        }))
    };
    stepper.send(sent());
    stepper.send(sent());
    assert_eq!(stepper.engine(0).seen_trade_ids().collect::<Vec<_>>(), ["venue-1"]);
    assert_eq!(stepper_position(&stepper), before + 0.5, "the redelivery folded nothing");
}

/// The engine's net position on the test symbol.
fn stepper_position<C: vike_execution::ExecutionClient>(stepper: &CoreStepper<C>) -> f64 {
    stepper
        .engine(0)
        .position_and_average_of_key("BTCUSDT".into(), vike_model::events::PositionSide::Both)
        .0
}

#[test]
#[should_panic(expected = "a history core runs no GTD sweep")]
fn the_stepper_refuses_the_core_gtd_sweep() {
    let config = CoreConfig { gtd_sweep: Some(Duration::from_secs(1)), ..CoreConfig::default() };
    let _ = CoreStepper::new(sim_engine(), Vec::new(), config, START);
}

#[test]
#[should_panic(expected = "the history clock moves forward only")]
fn the_history_clock_never_moves_back() {
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), CoreConfig::default(), START);
    stepper.at(START - 1);
}
