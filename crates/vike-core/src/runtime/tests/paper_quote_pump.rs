//! A paper quote asks only the books it reached for events (`CoreThread::quote_paper_books`), and delivers only when
//! there is something to deliver: its twin (`CoreCold::quote_pump_whole`) pumps every engine's client and delivers
//! after every paper quote, as the quote did before. One scripted session on two paper engines (a mounted strategy's
//! limits, markets and cancels on the first, quotes of the second's pair between them, so a quote often reaches a
//! book that holds nothing while the other book holds resting orders) folded by both: every hook the strategy heard,
//! with every number it read, and both engines' state hashes are the same.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use crate::testkit::mount_of;
use crate::{CoreConfig, LiveBroker};
use vike_execution::{Account, BalanceMode, Engine, Ingest};
use vike_marketdata::TickQuote;
use vike_model::{
    Fill, OrderBroker, OrderEvent, OrderPlacement, OrderStrategyId, RiskLimits, Strategy, SymbolId,
    Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

const START: i64 = 1_700_000_000_000;

/// Places, fills and cancels on its own pair's quotes, noting every hook with what it read.
struct Trader {
    heard: Arc<Mutex<Vec<String>>>,
    k: i64,
    resting: Vec<OrderStrategyId>,
}

impl Trader {
    fn note(&self, line: String) {
        self.heard.lock().unwrap().push(line);
    }
}

impl Strategy<LiveBroker<'_>> for Trader {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, q: &TickQuote) {
        self.k += 1;
        self.note(format!(
            "quote {} {:#x} {:#x} position {:#x} equity {:#x}",
            self.k,
            q.bid.to_bits(),
            q.ask.to_bits(),
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
        match self.k % 12 {
            1 => {
                let limit = OrderPlacement::Limit { price: q.bid - 0.75 };
                self.resting.push(broker.place(SymbolId::OWN, "buy", 1, 0.5, limit, false));
            }
            5 => {
                let limit = OrderPlacement::Limit { price: q.ask + 0.75 };
                self.resting.push(broker.place(SymbolId::OWN, "sell", -1, 0.5, limit, false));
            }
            8 if self.k % 36 == 8 => {
                broker.place(SymbolId::OWN, "market", 1, 0.25, OrderPlacement::Market, false);
            }
            11 => {
                if let Some(id) = self.resting.first().copied() {
                    self.resting.remove(0);
                    broker.cancel(id);
                }
            }
            _ => {}
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.note(format!(
            "fill {} {:#x} {:#x} {:?} position {:#x} equity {:#x}",
            fill.side,
            fill.size.to_bits(),
            fill.price.to_bits(),
            fill.order_strategy_id,
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        self.note(format!(
            "event {:?} {:?} equity {:#x}",
            event.order_strategy_id,
            event.kind,
            broker.equity.to_bits()
        ));
    }
}

fn paper_engine(venue: Venue, symbol: &str) -> Engine<ExecutionClientPaper> {
    let mut e = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0),
        venue,
        symbol,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.set_tier(vike_model::AccountTier::Paper);
    e
}

/// Quote `k` of the session: BTC on the mounted engine's venue twice in three, ETH on the other's.
fn quote(k: i64) -> Ingest {
    let (venue, symbol, base) = if k % 3 == 2 {
        (Venue::Binance, "ETHUSDT", 2_000.0)
    } else {
        (Venue::Sim, "BTCUSDT", 100.0)
    };
    let bid = base + ((k % 20) as f64 - 10.0).abs() * 0.5;
    let ts = START + k * 1_000;
    Ingest::Quote(vike_execution::QuoteUpdate {
        venue,
        symbol: symbol.into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: ts,
            bid,
            ask: bid + 0.25,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: symbol.into(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    })
}

/// The session on a core whose paper quotes pump every engine (`whole`) or only the books they reached: what the
/// strategy heard and both engines' state hashes.
fn session(whole: bool) -> (Vec<String>, [u64; 2]) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let trader = Box::new(Trader { heard: Arc::clone(&heard), k: 0, resting: Vec::new() });
    let now = Arc::new(AtomicI64::new(START));
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", trader)),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        order_client_id_session: Some(("W00000000abcd".to_string(), 0)),
        ..CoreConfig::default()
    };
    let mut engine = paper_engine(Venue::Sim, "BTCUSDT");
    let mut extras = vec![(100_000.0, paper_engine(Venue::Binance, "ETHUSDT"))];
    crate::runtime::prepare_engines(&mut engine, &mut extras, &config);
    let mut core = crate::runtime::test_support::core_of(engine, extras, config);
    core.cold.quote_pump_whole = whole;
    for k in 0..360 {
        now.store(START + k * 1_000, Ordering::Relaxed);
        let _ = core.handle(quote(k));
    }
    let hash = |i: usize| {
        vike_order_sessions::test_support::in_table(|| {
            vike_execution::engine_snapshot::state_hash(&[core.engine(i).snapshot_state()])
        })
    };
    let hashes = [hash(0), hash(1)];
    let heard = heard.lock().unwrap().clone();
    (heard, hashes)
}

/// **The row's pump and the whole pump fold one session the same, hook by hook and number by number.**
#[test]
fn a_paper_quote_that_asks_only_its_books_folds_as_the_whole_pump() {
    let (row, row_hashes) = session(false);
    let (whole, whole_hashes) = session(true);
    assert_eq!(row, whole, "what the strategy heard");
    assert_eq!(row_hashes, whole_hashes, "the engines' states");
    // PREMISE: the session filled, cancelled and heard every quote of its pair
    assert!(row.iter().any(|l| l.starts_with("fill ")), "a fill was heard: {row:?}");
    assert!(row.iter().any(|l| l.contains("Canceled")), "a cancel was heard: {row:?}");
    assert_eq!(
        row.iter().filter(|l| l.starts_with("quote ")).count(),
        240,
        "every BTC quote heard"
    );
}
