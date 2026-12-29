//! The tick pump lane's unit tests: the book encoder, the message translator and the shared hub, over a
//! scripted pump (a `TickSender` the test holds) and the shared recording sink. No socket, no venue.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use vike_data::{RecordingSink, SinkCall};
use vike_execution::testing::Lcg;
use vike_execution::{
    DataDelayUpdate, FlowUpdate, Ingest, QuoteUpdate, StreamStatusUpdate, TickSender, TradeUpdate,
};
use vike_marketdata::{L2Book, L2BookLevel, L2BookUpdateKind, TickQuote, TickTrade};
use vike_model::{FeedStatus, FlowToxicity, StreamDelay, StreamStatus};

use super::*;
use vike_log::poll::wait_for;

fn make_level(price: f64, qty: f64) -> L2BookLevel {
    L2BookLevel::new(price, qty)
}

fn book(tick: f64, seq: u64, bids: &[(f64, f64)], asks: &[(f64, f64)]) -> L2Book {
    let mut b = L2Book::new(tick);
    let bids: Vec<_> = bids.iter().map(|&(p, q)| make_level(p, q)).collect();
    let asks: Vec<_> = asks.iter().map(|&(p, q)| make_level(p, q)).collect();
    b.apply_snapshot(seq, &bids, &asks);
    b
}

/// The kit's quote at `ts` 1: the tests compare what arrives with this same fixture.
fn quote_tick(symbol: &str, x: f64) -> TickQuote {
    crate::testkit::events::quote(symbol, 1, x)
}

fn trade_tick(symbol: &str, x: f64) -> TickTrade {
    TickTrade {
        timestamp: 3,
        local_timestamp: 4,
        price: x,
        size: 0.25,
        is_buyer_maker: true,
        symbol: symbol.into(),
    }
}

fn t0() -> Instant {
    Instant::now()
}

// ---- The hub over a scripted pump ----------------------------------------------------------------------

/// One spawned pump: its venue and symbol, the grid its book was started on, and the sender the test plays it through.
type Spawned = (String, String, Option<f64>, TickSender);

/// What a scripted spawner remembers.
#[derive(Default)]
struct Script {
    /// One entry per spawned pump.
    pumps: Mutex<Vec<Spawned>>,
    /// Stop flags, one per pump, raised by `FeedTickHandle::signal`.
    stops: Mutex<Vec<Arc<AtomicBool>>>,
    /// Every grid a pump's book was moved onto (`FeedTickHandle::regrid`), in order.
    regrids: Mutex<Vec<f64>>,
    /// How many handles were dropped (joined, in a real pump).
    dropped: AtomicUsize,
    /// How long a handle takes to drop.
    drop_takes: Mutex<Duration>,
    /// The next spawn fails with this text.
    fail: Mutex<Option<String>>,
}

struct ScriptedStop {
    flag: Arc<AtomicBool>,
    script: Arc<Script>,
}

impl ScriptedStop {
    fn stop(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    fn regrid(&self, tick: f64) {
        self.script.regrids.lock().unwrap_or_else(PoisonError::into_inner).push(tick);
    }
}

impl Drop for ScriptedStop {
    fn drop(&mut self) {
        let takes = *self.script.drop_takes.lock().unwrap_or_else(PoisonError::into_inner);
        std::thread::sleep(takes);
        self.script.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

fn scripted_spawner(script: &Arc<Script>) -> FeedTickSpawner {
    let for_spawner = Arc::clone(script);
    Box::new(move |venue, symbol, grid, ticks| {
        if let Some(why) = for_spawner.fail.lock().unwrap_or_else(PoisonError::into_inner).take() {
            return Err(why);
        }
        let flag = Arc::new(AtomicBool::new(false));
        for_spawner.stops.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::clone(&flag));
        for_spawner.pumps.lock().unwrap_or_else(PoisonError::into_inner).push((
            venue.into(),
            symbol.into(),
            grid,
            ticks,
        ));
        Ok(FeedTickHandle::new(
            ScriptedStop { flag, script: Arc::clone(&for_spawner) },
            ScriptedStop::stop,
            ScriptedStop::regrid,
        ))
    })
}

fn scripted_hub(max: usize) -> (Arc<FeedTickHub>, Arc<Script>) {
    let script = Arc::new(Script::default());
    (FeedTickHub::with_max(scripted_spawner(&script), max), script)
}

/// A scripted hub lending the cells `grids` answers (the grids a pump's book stands on).
fn lending_hub(
    grids: impl Fn(Venue, &str) -> Result<GridCell, DataClientError> + Send + Sync + 'static,
) -> (Arc<FeedTickHub>, Arc<Script>) {
    let script = Arc::new(Script::default());
    let grids: FeedTickGrids = Arc::new(grids);
    (FeedTickHub::lending(scripted_spawner(&script), grids), script)
}

fn sink() -> Arc<RecordingSink> {
    Arc::new(RecordingSink::default())
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(10);

fn spawned(script: &Script) -> usize {
    script.pumps.lock().unwrap_or_else(PoisonError::into_inner).len()
}

fn sender(script: &Script, n: usize) -> TickSender {
    script.pumps.lock().unwrap_or_else(PoisonError::into_inner)[n].3.clone()
}

// ---- A joiner onto an up pump, and a lost book frame --------------------------------------------------

fn quote_update(x: f64) -> QuoteUpdate {
    QuoteUpdate {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        quote: quote_tick("BTCUSDT", x),
        lane: vike_execution::TickLaneNo::NONE,
    }
}

fn link_update(status: FeedStatus) -> StreamStatusUpdate {
    StreamStatusUpdate {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        stream: StreamWord::TickLink,
        status,
    }
}

/// A hub subscriber whose session loses a book frame: the counter the test moves stands for the wire
/// sink's `book_losses`.
fn tracked(
    hub: &Arc<FeedTickHub>,
    losses: &Arc<AtomicU64>,
) -> (Arc<RecordingSink>, FeedTickSubscription) {
    let heard = sink();
    let figure = Arc::clone(losses);
    let lease = hub
        .join_with(
            "binance",
            "BTCUSDT",
            FeedTickSink::tracked(heard.clone(), Arc::new(move || figure.load(Ordering::SeqCst))),
        )
        .expect("join");
    (heard, lease)
}

fn kinds(sink: &RecordingSink) -> Vec<L2BookUpdateKind> {
    sink.recorded()
        .iter()
        .filter_map(|c| match c {
            SinkCall::BookUpdate { update, .. } => Some(update.kind),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
#[path = "feed_tick_tests/anchor_timer.rs"]
mod anchor_timer;
#[cfg(test)]
#[path = "feed_tick_tests/encoder.rs"]
mod encoder;
#[cfg(test)]
#[path = "feed_tick_tests/joiner.rs"]
mod joiner;
#[cfg(test)]
#[path = "feed_tick_tests/pumps.rs"]
mod pumps;
#[cfg(test)]
#[path = "feed_tick_tests/translator.rs"]
mod translator;
