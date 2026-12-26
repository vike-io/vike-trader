//! A born order: verb by verb as its polled twin, the births table, a panicking fold, a quote book.

use super::*;

/// **A history order born accepted folds as its polled twin** (plan D's C2): [`Tour`] on a history core whose book
/// answers typed, its drain's submits answered by return, against the twin that takes every answer through the book's
/// queue: every hook, every number and the engine's state are the same, and the engine dropped no answer.
#[test]
fn a_history_order_born_accepted_folds_as_its_polled_twin() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let run = |by_queue: bool| {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let tour = Box::new(Tour { heard: Arc::clone(&heard), limit: None, stop: None });
        let ran = session_by(tour, (true, true, true), by_queue, &fresh);
        let heard = heard.lock().unwrap().clone();
        (heard, ran)
    };
    let (born, birth) = run(false);
    let (polled, twin) = run(true);
    assert!(born.iter().any(|l| l.contains("Accepted")), "orders were accepted: {born:#?}");
    if cfg!(debug_assertions) {
        // the drain's submits of bars 2, 4, 7, 15 and 20 are born; bar 11's bracket goes its own way
        for k in [2, 4, 7, 15, 20] {
            assert_eq!(birth.births[k], 1, "bar {k}'s order is born: {:?}", birth.births);
        }
        assert_eq!(birth.births[11], 0, "a bracket is not born: {:?}", birth.births);
    }
    assert_eq!(twin.births.iter().sum::<u64>(), 0, "the twin answers through the queue");
    assert_eq!(born, polled, "every hook and every number the strategy heard");
    assert_eq!(birth.hash, twin.hash, "the engine's state");
    assert_eq!((birth.dropped, twin.dropped), (0, 0), "no answer dropped");
}

/// What a strategy hears of a fill: every number it read.
fn heard_fill(broker: &LiveBroker, fill: &Fill) -> String {
    format!(
        "fill {} {:#x} {:#x} {:#x} {} {:?} position {:#x} equity {:#x}",
        fill.side,
        fill.size.to_bits(),
        fill.price.to_bits(),
        fill.commission.to_bits(),
        fill.timestamp,
        fill.order_strategy_id,
        broker.position_now().0.to_bits(),
        broker.equity.to_bits()
    )
}

/// What a strategy hears of an order event (no order client id since plan D's B3, sdk-9).
fn heard_event(broker: &LiveBroker, event: &OrderEvent) -> String {
    format!(
        "event {:?} {:?} equity {:#x}",
        event.order_strategy_id,
        event.kind,
        broker.equity.to_bits()
    )
}

/// The verbs of plan D's C2 table (`c2_history_book_flat_row_verb_table.md`'s Table 1, rows A and B) a strategy
/// places once ([`OneVerb`]).
#[derive(Clone, Copy, Debug)]
enum Verb {
    Market,
    Limit,
    Stop,
    StopLimit,
    TakeProfit,
    Trailing,
    ReduceOnly,
    ExitLeg,
    AtClose,
    OrderTarget,
    OrderTargetPercent,
    MarketReduce,
    StopReduce,
    TrailingReduce,
    SubmitStopLimit,
    SubmitTakeProfit,
    LimitAttributed,
    Ioc,
    Fok,
    Gtd,
    PostOnly,
    PostOnlyCrossing,
    Bracket,
    StopArm,
    TrailingArm,
    MarketAt,
}

/// Each verb and whether its order is BORN: a drain's submit by number (`CoreHot::submit_by_number`) is, a crossing
/// post-only one too (its book answers `Submitted` by return and refuses it through the queue); a bracket, an arm the
/// core holds and an order it holds for its release go their own way and are not, nor is what they later send.
const VERBS: [(Verb, bool); 26] = [
    (Verb::Market, true),
    (Verb::Limit, true),
    (Verb::Stop, true),
    (Verb::StopLimit, true),
    (Verb::TakeProfit, true),
    (Verb::Trailing, true),
    (Verb::ReduceOnly, true),
    (Verb::ExitLeg, true),
    (Verb::AtClose, true),
    (Verb::OrderTarget, true),
    (Verb::OrderTargetPercent, true),
    (Verb::MarketReduce, true),
    (Verb::StopReduce, true),
    (Verb::TrailingReduce, true),
    (Verb::SubmitStopLimit, true),
    (Verb::SubmitTakeProfit, true),
    (Verb::LimitAttributed, true),
    (Verb::Ioc, true),
    (Verb::Fok, true),
    (Verb::Gtd, true),
    (Verb::PostOnly, true),
    (Verb::PostOnlyCrossing, true),
    (Verb::Bracket, false),
    (Verb::StopArm, false),
    (Verb::TrailingArm, false),
    (Verb::MarketAt, false),
];

/// A market buy at bar 2, then `verb` at bar 4, then a mass cancel at bar 8, each hook heard with what it read.
struct OneVerb {
    verb: Verb,
    heard: Arc<Mutex<Vec<String>>>,
}

impl OneVerb {
    fn place(&self, broker: &mut LiveBroker, bar: &Bar) {
        let close = bar.close;
        match self.verb {
            Verb::Market => {
                broker.place(SymbolId::OWN, "v", 1, 0.5, OrderPlacement::Market, false);
            }
            Verb::Limit => {
                broker.place(
                    SymbolId::OWN,
                    "v",
                    1,
                    0.5,
                    OrderPlacement::Limit { price: close * 0.95 },
                    false,
                );
            }
            Verb::Stop => {
                broker.place(
                    SymbolId::OWN,
                    "v",
                    -1,
                    0.5,
                    OrderPlacement::Stop { trigger: close * 0.95 },
                    false,
                );
            }
            Verb::StopLimit => {
                let stop_limit =
                    OrderPlacement::StopLimit { trigger: close * 0.95, limit: close * 0.94 };
                broker.place(SymbolId::OWN, "v", -1, 0.5, stop_limit, false);
            }
            Verb::TakeProfit => {
                let take = OrderPlacement::TakeProfit { trigger: close * 1.05, limit: None };
                broker.place(SymbolId::OWN, "v", -1, 0.5, take, false);
            }
            Verb::Trailing => {
                let trailing = OrderPlacement::Trailing { trail: 3.0, activation: None };
                broker.place(SymbolId::OWN, "v", -1, 0.5, trailing, false);
            }
            Verb::ReduceOnly => {
                broker.place(SymbolId::OWN, "v", -1, 0.5, OrderPlacement::Market, true);
            }
            Verb::ExitLeg => {
                broker.place_exit_leg(SymbolId::OWN, None, "v", -1, 0.5, OrderPlacement::Market);
            }
            Verb::AtClose => {
                broker.place_at_close(SymbolId::OWN, "v", -1, 0.5, false);
            }
            Verb::OrderTarget => broker.order_target(0.0),
            Verb::OrderTargetPercent => broker.order_target_percent(0.001),
            Verb::MarketReduce => broker.submit_market_reduce(-1, 0.5),
            Verb::StopReduce => broker.submit_stop_reduce(-1, 0.5, close * 0.95),
            Verb::TrailingReduce => broker.submit_trailing_reduce(-1, 0.5, 3.0, None, None),
            Verb::SubmitStopLimit => broker.submit_stop_limit(-1, 0.5, close * 0.95, close * 0.94),
            Verb::SubmitTakeProfit => broker.submit_take_profit(-1, 0.5, close * 1.05, None),
            Verb::LimitAttributed => {
                broker.submit_limit_attributed(1, 0.5, close * 0.95, Default::default());
            }
            Verb::Ioc => {
                broker.submit_limit_time_in_force(
                    SymbolId::OWN,
                    1,
                    0.5,
                    close * 0.95,
                    TimeInForce::Ioc,
                    None,
                );
            }
            Verb::Fok => {
                broker.submit_limit_time_in_force(
                    SymbolId::OWN,
                    1,
                    0.5,
                    close * 0.95,
                    TimeInForce::Fok,
                    None,
                );
            }
            Verb::Gtd => {
                let expiry = Some(bar.timestamp + 2 * HOUR);
                broker.submit_limit_time_in_force(
                    SymbolId::OWN,
                    1,
                    0.5,
                    close * 0.5,
                    TimeInForce::Gtd,
                    expiry,
                );
            }
            Verb::PostOnly => broker.submit_limit_post_only(SymbolId::OWN, 1, 0.5, close * 0.95),
            Verb::PostOnlyCrossing => {
                broker.submit_limit_post_only(SymbolId::OWN, 1, 0.5, close * 1.05)
            }
            Verb::Bracket => broker.submit_bracket(1, 0.5, None, close * 0.9, close * 1.1),
            Verb::StopArm => broker.submit_stop(-1, 0.5, close * 0.95),
            Verb::TrailingArm => broker.submit_trailing(-1, 0.5, 3.0),
            Verb::MarketAt => {
                let release =
                    vike_model::OrderRelease { at: bar.timestamp + 2 * HOUR, price: None };
                broker.submit_market_at(SymbolId::OWN, 1, 0.5, release);
            }
        }
    }
}

impl Strategy<LiveBroker<'_>> for OneVerb {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let k = (bar.timestamp - START) / HOUR;
        self.heard.lock().unwrap().push(format!(
            "bar {k} position {} equity {:#x}",
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
        match k {
            2 => {
                broker.place(SymbolId::OWN, "m1", 1, 1.0, OrderPlacement::Market, false);
            }
            4 => self.place(broker, bar),
            8 => broker.mass_cancel(),
            _ => {}
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.heard.lock().unwrap().push(heard_fill(broker, fill));
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(heard_event(broker, event));
    }
}

/// `verb`'s session on a history core whose book answers typed, born (`by_queue` false) or through the queue.
fn verb_session(verb: Verb, by_queue: bool, order_client_id_session: &str) -> (Vec<String>, Ran) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let strategy = Box::new(OneVerb { verb, heard: Arc::clone(&heard) });
    let ran = session_by(strategy, (true, true, true), by_queue, order_client_id_session);
    let heard = heard.lock().unwrap().clone();
    (heard, ran)
}

/// **Every verb of the C2 table, born, is heard as its polled twin** (plan D's C2): each verb's session, its drain's
/// submits answered by return, against the twin that takes every answer through the book's queue: every hook and every
/// number the strategy heard, the engine's state, and no answer dropped.
#[test]
fn every_plain_verb_born_accepted_is_heard_as_its_polled_twin() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    for (verb, _) in VERBS {
        let (heard, birth) = verb_session(verb, false, &fresh);
        let (polled, twin) = verb_session(verb, true, &fresh);
        assert!(
            heard.iter().any(|l| l.starts_with("fill")),
            "{verb:?}: the session trades: {heard:#?}"
        );
        assert_eq!(heard, polled, "{verb:?}: every hook and every number the strategy heard");
        assert_eq!(birth.hash, twin.hash, "{verb:?}: the engine's state");
        assert_eq!((birth.dropped, twin.dropped), (0, 0), "{verb:?}: no answer dropped");
    }
}

/// **The birth happens for exactly the verbs its table names** ([`VERBS`]): the opening buy at bar 2 is born, and after
/// it a verb's session births an order if and only if its row says so; the twin births none.
#[test]
#[cfg(debug_assertions)]
fn the_birth_happens_for_exactly_the_verbs_its_table_names() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    for (verb, born) in VERBS {
        let (_, birth) = verb_session(verb, false, &fresh);
        let (_, twin) = verb_session(verb, true, &fresh);
        assert_eq!(birth.births[2], 1, "{verb:?}: the opening buy is born: {:?}", birth.births);
        let after: u64 = birth.births[3..].iter().sum();
        assert_eq!(after > 0, born, "{verb:?}: births after the opening buy {:?}", birth.births);
        assert_eq!(twin.births.iter().sum::<u64>(), 0, "{verb:?}: the twin births none");
    }
}

/// What a session whose fold of an answer panicked left ([`panicked_session`]).
#[derive(Debug)]
struct Panicked {
    /// The answers it lost, with their engine, read where `CoreThread::fold_guarded` drains them.
    lost: Vec<(usize, vike_execution::BookEventKind)>,
    /// The lines the drain said them in.
    said: Vec<String>,
    /// Every hook the strategy heard, with what it read.
    heard: Vec<String>,
    hash: u64,
}

/// The session of [`OneVerb`]'s limit whose answer of `step` is forced to panic at its first fold
/// (`CoreCold::panic_folding`), after `bars` bars. The opening buy's answers (bar 2) are the first folded.
fn panicked_session(
    by_queue: bool,
    step: vike_model::LifecycleStep,
    bars: i64,
    order_client_id_session: &str,
) -> Panicked {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let strategy = Box::new(OneVerb { verb: Verb::Limit, heard: Arc::clone(&heard) });
    let (mut core, now) =
        session_core(strategy, (true, true, true), by_queue, false, order_client_id_session);
    core.hot.config.recent_events_cap = 64;
    core.cold.panic_folding = Some(step);
    let mut lost = Vec::new();
    for k in 0..bars {
        now.store(START + (k + 1) * HOUR, Ordering::Relaxed);
        let message = Ingest::BarClose(BarUpdate {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval("1h"),
            bar: bar(k),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        });
        // `CoreThread::fold_guarded`'s guard, the lost answers read before its drain says them
        let folded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            core.dispatch(message);
            core.dispatch_applied_fills();
        }));
        if folded.is_err() {
            lost.extend(
                core.cold.lost_book_answers.iter().map(|(index, answer)| (*index, answer.kind)),
            );
            core.enter_safe_state("a test's panic".to_string());
            core.drain_poisoned();
        }
    }
    let said =
        core.hot.recent.iter().filter(|l| l.starts_with("LOST")).map(|l| l.to_string()).collect();
    let heard = heard.lock().unwrap().clone();
    Panicked { lost, said, heard, hash: ran(&core, Vec::new()).hash }
}

/// **A born answer whose fold panics is said lost as a pumped one is** (plan D's C2, decision 0310's item 5): a fold
/// forced to panic on the opening buy's `Accepted` leaves that one answer on `CoreCold::lost_book_answers`, born or
/// through the queue alike, the panic's drain says it in the same line, and the session after it is heard the same. A
/// fold that panics on the `Submitted` leaves the born `Accepted` lost beside it: the core took it out of the book, as
/// it takes a pumped wrap, where the queue's twin leaves it in the book for its next pump.
#[test]
fn a_born_answer_whose_fold_panics_is_said_lost_as_a_pumped_one_is() {
    use vike_execution::BookEventKind;
    use vike_model::LifecycleStep;
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let born = panicked_session(false, LifecycleStep::Accepted, 10, &fresh);
    let polled = panicked_session(true, LifecycleStep::Accepted, 10, &fresh);
    assert_eq!(born.lost, vec![(0, BookEventKind::Accepted)], "the one answer lost: {born:#?}");
    assert_eq!(born.lost, polled.lost, "lost alike");
    assert_eq!(born.said.len(), 1, "one line: {:#?}", born.said);
    assert!(born.said[0].contains("OrderAccepted"), "said as its event: {:#?}", born.said);
    assert_eq!(born.said, polled.said, "the drain's line");
    assert_eq!(born.heard, polled.heard, "every hook and every number the strategy heard");
    assert_eq!(born.hash, polled.hash, "the engine's state");

    // the bar of the panic only: after it the two hold the opening buy in different steps
    let born = panicked_session(false, LifecycleStep::Submitted, 3, &fresh);
    let polled = panicked_session(true, LifecycleStep::Submitted, 3, &fresh);
    let both = vec![(0, BookEventKind::Submitted), (0, BookEventKind::Accepted)];
    assert_eq!(born.lost, both, "the answer the fold panicked on, and the one after it: {born:#?}");
    assert_eq!(polled.lost, both[..1], "the queue's twin loses the one it folded: {polled:#?}");
    assert_eq!(born.said.len(), 2, "a line each: {:#?}", born.said);
    assert!(born.said[0].contains("OrderSubmitted"), "said in order: {:#?}", born.said);
    assert!(born.said[1].contains("OrderAccepted"), "said in order: {:#?}", born.said);
    assert_eq!(born.said[..1], polled.said, "the drain's line of the answer both lost");
}

/// On its first quote, buys at market and with a limit through the ask; notes every quote it hears with what it read.
struct OnQuote {
    heard: Arc<Mutex<Vec<String>>>,
    quotes: u32,
}

impl Strategy<LiveBroker<'_>> for OnQuote {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, q: &vike_marketdata::TickQuote) {
        self.heard.lock().unwrap().push(format!(
            "quote {} position {} equity {:#x}",
            self.quotes,
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
        if self.quotes == 0 {
            broker.place(SymbolId::OWN, "m1", 1, 1.0, OrderPlacement::Market, false);
            broker.place(
                SymbolId::OWN,
                "l1",
                1,
                1.0,
                OrderPlacement::Limit { price: q.ask * 1.01 },
                false,
            );
        }
        self.quotes += 1;
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.heard.lock().unwrap().push(heard_fill(broker, fill));
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(heard_event(broker, event));
    }
}

/// **A born order on a quote book fills in its submit round as its polled twin** (plan D's C2): a market buy and a
/// limit buy through the ask, placed on a quote, are accepted and filled at that quote before the next is heard, born
/// or through the queue alike, every number the same.
#[test]
fn a_born_order_on_a_quote_book_fills_in_its_submit_round_as_its_polled_twin() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let run = |by_queue: bool| {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let strategy = Box::new(OnQuote { heard: Arc::clone(&heard), quotes: 0 });
        let (mut core, now) = session_core(strategy, (true, true, true), by_queue, true, &fresh);
        let mut births = Vec::new();
        for k in 0..3 {
            let before = births_now();
            let at = START + k * 1_000;
            now.store(at, Ordering::Relaxed);
            let step = k as f64;
            core.dispatch(Ingest::Quote(vike_execution::QuoteUpdate {
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                quote: vike_marketdata::TickQuote {
                    timestamp: at,
                    local_timestamp: at,
                    bid: 100.0 + step,
                    ask: 100.2 + step,
                    bid_size: 10.0,
                    ask_size: 10.0,
                    symbol: Default::default(),
                },
                lane: vike_execution::TickLaneNo::NONE,
            }));
            core.dispatch_applied_fills();
            births.push(births_now() - before);
        }
        let heard = heard.lock().unwrap().clone();
        (heard, ran(&core, births))
    };
    let (born, birth) = run(false);
    let (polled, twin) = run(true);
    let round: Vec<&String> = born.iter().take_while(|l| !l.starts_with("quote 1")).collect();
    assert_eq!(round.iter().filter(|l| l.starts_with("fill")).count(), 2, "{born:#?}");
    assert_eq!(round.iter().filter(|l| l.contains("Filled")).count(), 2, "{born:#?}");
    if cfg!(debug_assertions) {
        assert_eq!(birth.births[0], 2, "both orders are born: {:?}", birth.births);
    }
    assert_eq!(twin.births.iter().sum::<u64>(), 0, "the twin answers through the queue");
    assert_eq!(born, polled, "every hook and every number the strategy heard");
    assert_eq!(birth.hash, twin.hash, "the engine's state");
    assert_eq!((birth.dropped, twin.dropped), (0, 0), "no answer dropped");
}
