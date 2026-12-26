//! A tick run folds as its quotes one by one do, a plain quote turning rare and a stop its fill arms included.

use super::*;

/// What [`HearQuotes`] heard: each quote's time, its bid's bits and the position the broker read.
type QuotesHeard = Arc<std::sync::Mutex<Vec<(i64, u64, f64)>>>;

/// Records every quote it hears and places one market buy of 1 on its `buy_at`-th.
struct HearQuotes {
    heard: QuotesHeard,
    n: usize,
    buy_at: usize,
}

impl Strategy<LiveBroker<'_>> for HearQuotes {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, quote: &vike_marketdata::TickQuote) {
        self.n += 1;
        let row = (quote.timestamp, quote.bid.to_bits(), broker.position_now().0);
        self.heard.lock().unwrap().push(row);
        if self.n == self.buy_at {
            let market = vike_model::OrderPlacement::Market;
            let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
            vike_model::OrderBroker::place(broker, own, "", 1, 1.0, market, false);
        }
    }
}

/// **A tick run folds as its quotes handed one by one do** (`CoreStepper::run_quotes` against `at`, `quote`,
/// `boundary` per quote): the mount hears every quote with the same position, its buy fills on the same quote at the
/// same price, and the history clock ends at the last quote.
#[test]
fn a_tick_run_folds_as_its_quotes_one_by_one_do() {
    let quote = |k: i64| vike_marketdata::TickQuote {
        timestamp: START + k * 1_000,
        local_timestamp: 0,
        bid: 100.0 + k as f64,
        ask: 101.0 + k as f64,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    let fold = |run: bool| {
        let heard: QuotesHeard = Arc::default();
        let strategy = Box::new(HearQuotes { heard: Arc::clone(&heard), n: 0, buy_at: 2 });
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", strategy)),
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
        let symbol = vike_marketdata::Symbol::new("BTCUSDT");
        if run {
            stepper.run_quotes(Venue::Sim, symbol, (0..5).map(quote));
        } else {
            for k in 0..5 {
                let q = quote(k);
                stepper.at(q.timestamp);
                stepper.quote(Venue::Sim, symbol, &q);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        assert_eq!(stepper.engine(0).now_ms, START + 4_000, "the last quote's time");
        let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
        let fills: Vec<(i64, u64)> =
            fills.iter().map(|f| (f.timestamp, f.price.to_bits())).collect();
        let heard = heard.lock().unwrap().clone();
        (heard, fills)
    };
    let (by_quote, fills) = fold(false);
    assert_eq!(by_quote.len(), 5, "every quote reached the mount");
    assert_eq!(fills.len(), 1, "the buy filled");
    assert_eq!(fold(true), (by_quote, fills), "the run hears and fills as quote by quote");
}

/// What [`LimitOnQuote`] mounts heard: the mount, each quote's time, its bid's bits and the position the broker read.
type LabelledQuotes = Arc<std::sync::Mutex<Vec<(&'static str, i64, u64, f64)>>>;

/// Records every quote it hears and, on its `buy_at`-th (counted from 1), rests one limit buy of 1 at `limit`.
struct LimitOnQuote {
    label: &'static str,
    heard: LabelledQuotes,
    n: usize,
    buy_at: usize,
    limit: f64,
}

impl Strategy<LiveBroker<'_>> for LimitOnQuote {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, quote: &vike_marketdata::TickQuote) {
        self.n += 1;
        let row = (self.label, quote.timestamp, quote.bid.to_bits(), broker.position_now().0);
        self.heard.lock().unwrap().push(row);
        if self.n == self.buy_at {
            let limit = vike_model::OrderPlacement::Limit { price: self.limit };
            let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
            vike_model::OrderBroker::place(broker, own, "", 1, 1.0, limit, false);
        }
    }
}

/// **A tick run folds as its quotes handed one by one do when its plain quotes stop being plain**
/// (`CoreThread::fold_quote_plain`): two mounts on one paper pair, the first resting a limit buy on its second quote (a
/// plain quote whose first hearer buffers an order: its drain and the second hearer's step are the rare rest's) that a
/// later, falling quote reaches (a plain quote whose book made an event: the fill folds, then both hearers step). Run and
/// quote by quote, every step reads the same position and the book makes the same fill.
#[test]
fn a_tick_run_folds_as_its_quotes_one_by_one_do_when_a_plain_quote_turns_rare() {
    let quote = |k: i64| vike_marketdata::TickQuote {
        timestamp: START + k * 1_000,
        local_timestamp: 0,
        bid: 110.0 - k as f64,
        ask: 111.0 - k as f64,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    let fold = |run: bool| {
        let heard: LabelledQuotes = Arc::default();
        let mount = |label: &'static str, buy_at| {
            let heard = Arc::clone(&heard);
            let strategy = Box::new(LimitOnQuote { label, heard, n: 0, buy_at, limit: 107.5 });
            let mut mount = mount_of(Venue::Sim, "BTCUSDT", "1h", strategy);
            mount.controller_id = Some(label.to_string());
            mount
        };
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("buyer", 2)),
            extra_mounts: vec![mount("reader", usize::MAX)],
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
        let symbol = vike_marketdata::Symbol::new("BTCUSDT");
        if run {
            stepper.run_quotes(Venue::Sim, symbol, (0..7).map(quote));
        } else {
            for k in 0..7 {
                let q = quote(k);
                stepper.at(q.timestamp);
                stepper.quote(Venue::Sim, symbol, &q);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
        let fills: Vec<(i64, u64)> =
            fills.iter().map(|f| (f.timestamp, f.price.to_bits())).collect();
        let heard = heard.lock().unwrap().clone();
        (heard, fills)
    };
    let (by_quote, fills) = fold(false);
    assert_eq!(by_quote.len(), 14, "both mounts heard every quote: {by_quote:?}");
    assert_eq!(fills.len(), 1, "the limit filled once: {fills:?}");
    assert_eq!(fills[0].0, START + 4_000, "on the first quote whose ask reached it");
    assert_eq!(fold(true), (by_quote, fills), "the run hears and fills as quote by quote");
}

/// Records every quote and every fill it hears ([`LabelledQuotes`] rows: the hook's word, its time, its price's bits,
/// then the position a quote's broker read or a fill's signed size); rests one limit buy of 1 at 107.5 on its second
/// quote and, in that buy's fill hook, arms a sell stop of 1 at `stop`.
struct StopOnFill {
    heard: LabelledQuotes,
    n: usize,
    stop: f64,
}

impl Strategy<LiveBroker<'_>> for StopOnFill {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, quote: &vike_marketdata::TickQuote) {
        self.n += 1;
        let row = ("quote", quote.timestamp, quote.bid.to_bits(), broker.position_now().0);
        self.heard.lock().unwrap().push(row);
        if self.n == 2 {
            let limit = vike_model::OrderPlacement::Limit { price: 107.5 };
            let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
            vike_model::OrderBroker::place(broker, own, "", 1, 1.0, limit, false);
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &vike_model::Fill) {
        let size = f64::from(fill.side) * fill.size;
        self.heard.lock().unwrap().push(("fill", fill.timestamp, fill.price.to_bits(), size));
        if fill.side > 0 {
            broker.submit_stop(-1, 1.0, self.stop);
        }
    }
}

/// **A tick run judges a stop on the plain quote whose fill armed it, as quote by quote does**
/// (`CoreThread::quote_plain_rest`'s test of `RARE_TICK_KINDS`, read after the fill's delivery, whose arm is
/// `tick_kinds_fire_at_quote`): the run's fifth quote enters plain (nothing armed), its book fills the resting buy, the
/// fill's hook arms a sell stop at 106.5 above that quote's bid of 106, and the stop fires on that same quote: its sell
/// fills at that quote's time, at its bid. Judged first on the next quote it would fill a second later, at 105.
#[test]
fn a_tick_run_judges_a_stop_on_the_plain_quote_whose_fill_armed_it() {
    let quote = |k: i64| vike_marketdata::TickQuote {
        timestamp: START + k * 1_000,
        local_timestamp: 0,
        bid: 110.0 - k as f64,
        ask: 111.0 - k as f64,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    let fold = |run: bool| {
        let heard: LabelledQuotes = Arc::default();
        let strategy = Box::new(StopOnFill { heard: Arc::clone(&heard), n: 0, stop: 106.5 });
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", strategy)),
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
        let symbol = vike_marketdata::Symbol::new("BTCUSDT");
        if run {
            stepper.run_quotes(Venue::Sim, symbol, (0..7).map(quote));
        } else {
            for k in 0..7 {
                let q = quote(k);
                stepper.at(q.timestamp);
                stepper.quote(Venue::Sim, symbol, &q);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
        let fills: Vec<(i64, i32, u64)> =
            fills.iter().map(|f| (f.timestamp, f.side, f.price.to_bits())).collect();
        let heard = heard.lock().unwrap().clone();
        (heard, fills)
    };
    let (heard, fills) = fold(true);
    let at = START + 4_000;
    assert_eq!(fills.len(), 2, "the buy and the stop's sell: {fills:?}");
    assert_eq!(
        (fills[0].0, fills[0].1),
        (at, 1),
        "the buy fills on the first quote whose ask reached it"
    );
    assert_eq!(
        fills[1],
        (at, -1, 106.0_f64.to_bits()),
        "the stop's sell fills on the SAME quote, at its bid"
    );
    let heard_fills: Vec<(i64, f64)> =
        heard.iter().filter(|r| r.0 == "fill").map(|r| (r.1, r.3)).collect();
    assert_eq!(
        heard_fills,
        [(at, 1.0), (at, -1.0)],
        "the mount hears both fills at that quote's time"
    );
    assert_eq!(fold(false), (heard, fills), "the run hears and fills as quote by quote");
}
