//! The scripted session folded in place and through the bus: by number, and a book that answers typed, out of a run's
//! fill scope and in one (each copy of `CoreThread::fold_book_in_place` a session drives is counted, `BOOK_FOLDS`).

use super::*;

/// The verbs a history core takes by the order's NUMBER (plan D's N2: decision 0317's history step), none it takes by
/// text (no group, bracket, emulated order or rebalance), each heard with what it read: a market, a limit modified in
/// price and then in size, a reduce-only stop and its cancel, the strategy's own refusal, a `gtd` limit that expires,
/// two limits a mass cancel pulls, a modify and a cancel of an order that ended, a reversal.
struct ByNumber {
    heard: Arc<Mutex<Vec<String>>>,
    limit: Option<OrderStrategyId>,
    stop: Option<OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for ByNumber {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let k = (bar.timestamp - START) / HOUR;
        let close = bar.close;
        self.heard.lock().unwrap().push(format!(
            "bar {k} position {} equity {:#x}",
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
        match k {
            2 => {
                broker.place(SymbolId::OWN, "m1", 1, 1.0, OrderPlacement::Market, false);
            }
            4 => {
                let limit = OrderPlacement::Limit { price: close * 1.2 };
                self.limit = Some(broker.place(SymbolId::OWN, "l1", -1, 0.5, limit, false));
            }
            5 => broker.modify(self.limit.expect("placed"), None, Some(close * 1.15), None),
            6 => broker.modify(self.limit.expect("placed"), Some(0.4), None, None),
            7 => {
                let stop = OrderPlacement::Stop { trigger: close * 0.8 };
                self.stop = Some(broker.place(SymbolId::OWN, "s1", -1, 0.5, stop, true));
            }
            9 => broker.cancel(self.stop.expect("placed")),
            10 => {
                broker.deny(
                    SymbolId::OWN,
                    "d1",
                    1.0,
                    vike_model::RefusalOrderDenial::StrategyRefused.error_code(),
                );
            }
            11 => {
                broker.submit_limit_time_in_force(
                    SymbolId::OWN,
                    1,
                    1.0,
                    close * 0.5,
                    TimeInForce::Gtd,
                    Some(bar.timestamp + 2 * HOUR),
                );
                let id = broker.ids.mint();
                if let Some(s) = broker.buffer().submissions.last_mut() {
                    s.id = Some(id);
                }
            }
            14 => {
                broker.place(
                    SymbolId::OWN,
                    "b1",
                    1,
                    1.0,
                    OrderPlacement::Limit { price: close * 0.5 },
                    false,
                );
                broker.place(
                    SymbolId::OWN,
                    "a1",
                    -1,
                    1.0,
                    OrderPlacement::Limit { price: close * 2.0 },
                    false,
                );
            }
            15 => broker.mass_cancel(),
            16 => {
                let stop = self.stop.expect("placed");
                broker.modify(stop, None, Some(close), None);
                broker.cancel(stop);
            }
            20 => {
                broker.place(SymbolId::OWN, "m2", -1, 3.0, OrderPlacement::Market, false);
            }
            _ => {}
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.heard.lock().unwrap().push(format!(
            "fill {} {:#x} {:#x} {:#x} {} {:?} position {:#x} equity {:#x}",
            fill.side,
            fill.size.to_bits(),
            fill.price.to_bits(),
            fill.commission.to_bits(),
            fill.timestamp,
            fill.order_strategy_id,
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(format!(
            "event {:?} {:?} equity {:#x}",
            event.order_strategy_id,
            event.kind,
            broker.equity.to_bits()
        ));
    }
}

/// **A history order under its number folds as its named twin** (plan D's N2): the session of every verb a history
/// core takes by number ([`ByNumber`]), on a history core (its registry freeing its orders, its own book's answers
/// folded in place, typed), against the same session on a core that keeps its orders as a live engine does, whose
/// verbs lower by text and whose bus folds every answer by its name: every hook and every number the strategy heard
/// are the same. The history core asks nothing by name all session: its registry never files its orders by text and
/// its name index is never built; and folded through the bus instead, it ends in the same engine state.
#[test]
fn a_history_order_under_its_number_folds_as_its_named_twin() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let run = |(in_place, typed, freeing): (bool, bool, bool)| {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let strategy = ByNumber { heard: Arc::clone(&heard), limit: None, stop: None };
        let ran = session_of(Box::new(strategy), (in_place, typed, freeing), &fresh);
        let heard = heard.lock().unwrap().clone();
        (heard, ran)
    };
    let flat = flat_rows_now();
    let (numbered, history) = run((true, true, true));
    let flat = flat_rows_now() - flat;
    let kept = flat_rows_now();
    let (named, _) = run((false, false, false));
    assert_eq!(flat_rows_now(), kept, "a registry that keeps its orders registers none flat");
    let (by_bus, bus) = run((false, true, true));
    for word in ["Accepted", "Canceled", "Expired", "Denied", "ModifyDenied", "Filled"] {
        assert!(
            numbered.iter().any(|l| l.contains(word)),
            "the session hears {word}: {numbered:#?}"
        );
    }
    assert!(numbered.iter().filter(|l| l.starts_with("fill")).count() >= 3, "{numbered:#?}");
    assert_eq!(
        numbered, named,
        "every hook and every number the strategy heard, by number and by name"
    );
    assert!(!history.filed_by_key, "a history core's registry never files its orders by key");
    assert!(!history.names_indexed, "a history core never asks an order by its name");
    assert!(
        flat > 0 || cfg!(not(debug_assertions)),
        "the history core registered its numbered orders as flat rows (the registry's \"A flat row\")"
    );
    assert_eq!(by_bus, numbered, "folded through the bus: every hook and every number");
    assert_eq!(bus.hash, history.hash, "folded through the bus: the engine's state");
}

/// **Every birth of a history core takes the one write** (`vike_execution::Engine::fold_book_born`): [`ByNumber`] on
/// a history core whose drain's submits are answered by return, its registry kept flat, and [`Tour`], whose bracket
/// files the registry by key so its later births are rows kept as records, fold none of them step by step
/// (`CoreThread::fold_born_general`, `cold/ingest.rs`'s `BORN_STEPS`); a debug build counts the births each made and
/// compares each one write with its steps' general fold where it writes it.
#[test]
fn every_birth_of_a_history_core_takes_the_one_write() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let steps = || crate::runtime::cold::ingest::BORN_STEPS.with(std::cell::Cell::get);
    let before = steps();
    let strategy = ByNumber { heard: Arc::new(Mutex::new(Vec::new())), limit: None, stop: None };
    let ran = session_of(Box::new(strategy), (true, true, true), &fresh);
    if cfg!(debug_assertions) {
        assert!(ran.births.iter().sum::<u64>() >= 5, "orders were born: {:?}", ran.births);
    }
    assert!(!ran.filed_by_key, "its registry kept every order flat");
    assert_eq!(steps() - before, 0, "no birth folded step by step");
    let tour = Tour { heard: Arc::new(Mutex::new(Vec::new())), limit: None, stop: None };
    let ran = session_of(Box::new(tour), (true, true, true), &fresh);
    if cfg!(debug_assertions) {
        assert!(
            ran.births[12..].iter().sum::<u64>() >= 2,
            "orders born after the bracket: {:?}",
            ran.births
        );
    }
    assert!(ran.filed_by_key, "the bracket filed its registry by key");
    assert_eq!(steps() - before, 0, "no birth of a registry filed by key folded step by step");
}

#[test]
fn own_book_events_fold_in_place_as_the_bus_folds_them() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let (by_bus, bus_hash) = session(false, false, &fresh);
    let (in_place, in_place_hash) = session(true, false, &fresh);
    let fills = by_bus.iter().filter(|l| l.starts_with("fill")).count();
    let events = by_bus.iter().filter(|l| l.starts_with("event")).count();
    assert!(fills >= 4 && events >= 8, "the session trades: {fills} fills, {events} order events");
    assert!(by_bus.iter().any(|l| l.contains("Expired")), "the gtd limit expired: {by_bus:#?}");
    assert!(by_bus.iter().any(|l| l.contains("Canceled")), "the stop was canceled: {by_bus:#?}");
    assert_eq!(in_place, by_bus, "every hook and every number the strategy read");
    assert_eq!(in_place_hash, bus_hash, "the engine's state");
}

/// A book that answers typed (`ExecutionClientPaper::answering_typed`, decision 0310) gives the same session as one
/// that answers in events: its answers folded typed in place (`Engine::fold_book`), and through the bus as the events
/// the engine writes for them (`Engine::book_event_as_events`).
#[test]
fn a_typed_books_answers_fold_as_its_events_do() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    book_folds_taken();
    let (by_events, events_hash) = session(false, false, &fresh);
    assert_eq!(book_folds_taken(), [[0; 2]; 2], "the event book's answers enter no typed fold");
    let (typed_in_place, in_place_hash) = session(true, true, &fresh);
    // `[PLAIN][SCOPED]`: the session's messages fold out of a fill scope, with no pair in the contingency book and,
    // from the bracket's fill on, with its exits in it
    let folds = book_folds_taken();
    assert!(folds[1][0] > 0 && folds[0][0] > 0, "both unscoped copies folded: {folds:?}");
    assert_eq!((folds[1][1], folds[0][1]), (0, 0), "no message folds in a fill scope: {folds:?}");
    let (typed_by_bus, bus_hash) = session(false, true, &fresh);
    assert!(
        by_events.iter().any(|l| l.contains("Accepted")),
        "orders were accepted: {by_events:#?}"
    );
    assert_eq!(typed_in_place, by_events, "folded typed in place: every hook and every number");
    assert_eq!(in_place_hash, events_hash, "folded typed in place: the engine's state");
    assert_eq!(
        typed_by_bus, by_events,
        "written as events for the bus: every hook and every number"
    );
    assert_eq!(bus_hash, events_hash, "written as events for the bus: the engine's state");
}

/// Does nothing: the mount of a run's second series.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

/// [`session`]'s tour folded by a history RUN of two series on ONE engine (`crate::history::CoreStepper::run`: each
/// moment's fills at the open fold inside the primary's fill scope, `CoreThread::pump_client_scoped`), its books
/// answering typed or in events: what the strategy heard, the engine's state hash and the typed folds the run made, by
/// copy ([`book_folds_taken`]).
fn scoped_session(typed: bool, order_client_id_session: &str) -> (Vec<String>, u64, [[u64; 2]; 2]) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let tour = Box::new(Tour { heard: Arc::clone(&heard), limit: None, stop: None });
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", tour)),
        extra_mounts: vec![mount_of(Venue::Sim, "ETHUSDT", "1h", Box::new(Idle))],
        order_client_id_session: Some((order_client_id_session.to_string(), 0)),
        ..CoreConfig::default()
    };
    let mut client = vike_paper::ExecutionClientPaperMulti::new();
    for symbol in ["BTCUSDT", "ETHUSDT"] {
        let book = ExecutionClientPaper::new(Venue::Sim, symbol, 0.0, 0.0, 0.0);
        client.add_book(if typed { book.answering_typed() } else { book });
    }
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    let mut stepper = crate::history::CoreStepper::new(engine, Vec::new(), config, START);
    let members = ["BTCUSDT", "ETHUSDT"].map(|symbol| {
        let key = vike_model::SeriesKey::from_words("sim", symbol, "1h").expect("a roster venue");
        stepper.series(key, Arc::new((0..40).map(bar).collect()))
    });
    book_folds_taken();
    stepper.run(&members);
    let folds = book_folds_taken();
    assert_eq!(stepper.fault(), None);
    let hash = vike_order_sessions::test_support::in_table(|| {
        vike_execution::engine_snapshot::state_hash(&[stepper.engine(0).snapshot_state()])
    });
    let heard = heard.lock().unwrap().clone();
    (heard, hash, folds)
}

/// **A typed book's answers fold in a run's fill scope as its events do** (`CoreThread::fold_book_in_place`'s `SCOPED`
/// copies): the tour on a run of two series on one engine, whose fills fold inside the primary's fill scope, on books
/// that answer typed against the same run on books that answer in events, which enters no typed fold at all. The
/// typed run folds in the scope with no pair in the contingency book (`PLAIN`) and with the bracket's exits in it;
/// every hook, every number and the engine's state are the event run's.
#[test]
fn a_typed_books_answers_fold_in_a_runs_fill_scope_as_its_events_do() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let (by_events, events_hash, event_folds) = scoped_session(false, &fresh);
    let (typed, typed_hash, folds) = scoped_session(true, &fresh);
    assert_eq!(event_folds, [[0; 2]; 2], "the event books' answers enter no typed fold");
    // `[PLAIN][SCOPED]`
    assert!(folds[1][1] > 0, "a fold in the scope with no pair in the book: {folds:?}");
    assert!(folds[0][1] > 0, "a fold in the scope with the bracket's exits in the book: {folds:?}");
    let fills = by_events.iter().filter(|l| l.starts_with("fill")).count();
    assert!(fills >= 4, "the session trades: {fills} fills in {by_events:#?}");
    assert_eq!(typed, by_events, "every hook and every number");
    assert_eq!(typed_hash, events_hash, "the engine's state");
}

/// The events the engine writes for a typed book's answers (`Engine::book_event_as_events`) are the event book's own,
/// byte for byte and in its order: a numbered market buy, a limit sell and a stop that fill over three bars (their
/// submits, accepts, bare fills and wraps).
#[test]
fn a_typed_books_answers_are_written_as_its_event_books_bytes() {
    use vike_execution::{EventBusOutbox, ExecutionClient, OrderSlab, Polled};
    let engine = |typed: bool| {
        let book = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
        let mut engine = Engine::new(
            Account::new(100_000.0, Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            if typed { book.answering_typed() } else { book },
            Venue::Sim,
            "BTCUSDT",
        );
        engine.share_sessions(vike_order_sessions::test_support::table());
        engine
    };
    let (mut typed, mut events) = (engine(true), engine(false));
    let order = |id: &str, side, order_type, price, trigger| vike_model::OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        qty: 1.0,
        order_type,
        price,
        trigger_price: trigger,
        timestamp: START,
        ..Default::default()
    };
    let orders = [
        order("ord-m", 1, vike_model::OrderType::Market, None, None),
        order("ord-l", -1, vike_model::OrderType::Limit, Some(115.0), None),
        order("ord-s", -1, vike_model::OrderType::Stop, None, Some(90.0)),
    ];
    let mut numbers = OrderSlab::default();
    for request in &orders {
        let number = numbers.insert(());
        for engine in [&mut typed, &mut events] {
            engine.submit_order_as(request, Some(number), START, &mut EventBusOutbox::default());
        }
    }
    for k in 0..3 {
        let b = bar(k * 8);
        typed.client.on_bar(&b);
        events.client.on_bar(&b);
    }
    let mut written = Vec::new();
    while let Some(polled) = typed.client.poll_numbered() {
        match polled {
            Polled::Event(event, _) => written.push(event),
            Polled::Book(answer) => {
                let (event, wrap) = typed.book_event_as_events(&answer).expect("a held order");
                written.push(event);
                written.extend(wrap);
            }
        }
    }
    let said: Vec<_> = std::iter::from_fn(|| events.client.poll_events()).collect();
    let fills = said.iter().filter(|e| matches!(e, vike_model::events::Event::Fill(_))).count();
    assert!(fills >= 2, "the orders filled: {said:#?}");
    assert_eq!(written, said, "every event, byte for byte, in the book's order");
}
