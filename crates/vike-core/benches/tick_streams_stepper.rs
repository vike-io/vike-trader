//! **The history stepper on INTERLEAVED ticks of several symbols**: `crates/vike-core/benches/tick_stepper.rs`'s quotes
//! (the same LCG, price and times, made here again; no quote is written to disk) dealt in turn to `streams` symbols, as
//! that bench's `sim-streams` deals them, each sent to the core as an `Ingest::Quote` (`tick_stepper`'s `core-msg`), and
//! [`Probe`], which places one unlabelled market order of 1, buy and sell in turn, on every `every`-th quote of the first
//! symbol (`every` 0: never). The engine is one `ExecutionClientPaperMulti` (a paper book a symbol, no costs), taking
//! every symbol and STATED paper, so each quote is its book's clock; the mount is on the first symbol at `1h`.
//!
//! Every quote names another pair than the one before, as an interleaved multi-symbol stream does; each carries its
//! pair's number on the core's tick lane (`CoreStepper::pair_no`, asked once per pair, as a live feed's sink asks), so
//! it reads its tick row at that number (`CoreThread::tick_row`) where an unnumbered one would look past the last row
//! hit (`CoreThread::tick_row`'s miss, then `CoreCold::tick_row_index`). The F0 rows `tick-core-msg-streams`
//! (`crates/vike-core/benches/core_stepper.sh`'s `f0`).
//!
//! In its own binary: beside `tick_stepper`'s one-book core, a second client type moved that bench's `core` and
//! `core-msg` rows +31 instr/quote (F0 2026-12-14, nothing of theirs changed: the paper book's quote door gained a
//! caller, `ExecutionClientPaperMulti`'s).
//!
//! - `core-msg-streams <ticks> <every> <streams>` (defaults 100 000, 10, 4): one line, `ns_per_tick`, the counts and a
//!   hash of the fills' bits (every run prints the same), and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-core --bench tick_streams_stepper -- core-msg-streams 1000000 100 4
//! ```

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_core::CoreConfig;
use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_execution::{Account, BalanceMode, Engine, Ingest, TickLaneNo};
use vike_marketdata::{Symbol, TickQuote};
use vike_model::{
    Fill, InstrumentKey, OrderBroker, OrderEvent, OrderPlacement, RiskLimits, Strategy, SymbolId,
    Venue,
};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;

const VENUE: Venue = Venue::Sim;
/// The first symbol: the mount's, and `tick_stepper`'s one symbol.
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1h";
/// 2020-01-01T00:00Z, the first quote's time.
const START: i64 = 1_577_836_800_000;
const CASH: f64 = 100_000.0;
const DEFAULT_TICKS: usize = 100_000;
/// The quotes' LCG seed (the bar bench's).
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
/// The spacing between two quotes.
const TICK_MS: i64 = 100;

/// `tick_stepper`'s synthetic quotes, each stamped with the symbol it is dealt to.
struct TickGen {
    state: u64,
    price: f64,
    i: i64,
}

impl TickGen {
    fn new() -> Self {
        TickGen { state: SEED, price: 30_000.0, i: 0 }
    }

    #[inline]
    fn next_quote(&mut self, symbol: Symbol) -> TickQuote {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let noise = (self.state >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
        self.price += 0.001 * (30_000.0 - self.price) + 0.0005 * self.price * noise;
        let quote = TickQuote {
            timestamp: START + self.i * TICK_MS,
            local_timestamp: 0,
            bid: self.price - 0.5,
            ask: self.price + 0.5,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol,
        };
        self.i += 1;
        quote
    }
}

/// What [`Probe`] heard, handed out when the engine drops it.
#[derive(Default)]
struct Heard {
    ticks: u64,
    placed: u64,
    fills: u64,
    order_events: u64,
    terminal: u64,
    hash: u64,
}

/// The strategy (the module doc): on every `every`-th quote it hears one unlabelled market order of 1, buy and sell in
/// turn; `every` 0 places none.
struct Probe {
    every: u64,
    side: i32,
    heard: Heard,
    out: Arc<Mutex<Heard>>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        *self.out.lock().expect("probe lock") = std::mem::take(&mut self.heard);
    }
}

impl<B: OrderBroker> Strategy<B> for Probe {
    fn on_tick_quote(&mut self, broker: &mut B, _quote: &TickQuote) {
        self.heard.ticks += 1;
        if self.every == 0 || !self.heard.ticks.is_multiple_of(self.every) {
            return;
        }
        self.side = -self.side;
        broker.place(SymbolId::OWN, "", self.side, 1.0, OrderPlacement::Market, false);
        self.heard.placed += 1;
    }
    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.heard.fills += 1;
        let words =
            [fill.timestamp as u64, fill.side as u64, fill.size.to_bits(), fill.price.to_bits()];
        for w in words {
            for b in w.to_le_bytes() {
                self.heard.hash =
                    (self.heard.hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    fn on_order_event(&mut self, _broker: &mut B, event: &OrderEvent) {
        self.heard.order_events += 1;
        self.heard.terminal += u64::from(event.kind.is_terminal());
    }
}

/// The peak resident set in kB (`VmHWM`), where the OS states one.
fn peak_rss_kb() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("VmHWM:").map(|v| v.trim().trim_end_matches(" kB").to_string())
            })
        })
        .unwrap_or_else(|| "n/a".to_string())
}

/// The run (the module doc): what [`Probe`] heard and the wall time from construction to drop.
#[inline(never)]
fn run_core_streams(ticks: usize, every: u64, streams: usize) -> (Heard, Duration) {
    let out = Arc::new(Mutex::new(Heard::default()));
    let t0 = Instant::now();
    let names: Vec<String> =
        (0..streams).map(|j| if j == 0 { SYMBOL.to_string() } else { format!("SYM{j}") }).collect();
    let mut client = ExecutionClientPaperMulti::new();
    for name in &names {
        // the history driver reads its fills from the engine, never the book's capture, and its core folds the book's
        // typed answers (decision 0310)
        client.add_book(
            ExecutionClientPaper::new(VENUE, name, 0.0, 0.0, 0.0)
                .without_fill_capture()
                .answering_typed(),
        );
    }
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    engine.set_extra_symbols(names[1..].iter().map(|name| Symbol::new(name)).collect());
    // a quote is a paper book's clock only on an engine STATED paper (`CoreThread::quote_paper_books`)
    engine.set_tier(vike_model::AccountTier::Paper);
    let heard = Heard { hash: 0xcbf2_9ce4_8422_2325, ..Heard::default() };
    let strategy = Box::new(Probe { every, side: -1, heard, out: Arc::clone(&out) });
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, strategy)),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    // the door's names, typed once, as a feed's sink types them, each with its pair's number on the core's tick lane,
    // asked once (`CoreLaneSink`'s `TickSender::pair_no`)
    let keys: Vec<(InstrumentKey, TickLaneNo)> = names
        .iter()
        .map(|name| {
            let key = InstrumentKey::new(VENUE, name);
            (key, core.pair_no(key))
        })
        .collect();
    let mut g = TickGen::new();
    for i in 0..ticks {
        let (key, lane) = keys[i % streams];
        let quote = g.next_quote(key.symbol);
        let at = quote.timestamp;
        core.at(at);
        core.send(Ingest::Quote(vike_execution::QuoteUpdate {
            venue: key.venue,
            symbol: key.symbol,
            quote,
            lane,
        }));
        core.boundary();
        let next = if i + 1 < ticks { at + TICK_MS } else { i64::MAX };
        while let Some(due) = core.next_deadline().filter(|&due| due < next) {
            core.at(due);
            core.boundary();
        }
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core.finish());
    let wall = t0.elapsed();
    let heard = std::mem::take(&mut *out.lock().expect("probe lock"));
    (heard, wall)
}

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's, the rest is `[mode] [ticks] [every] [streams]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let mode = args.first().map_or("core-msg-streams", String::as_str);
    assert_eq!(mode, "core-msg-streams", "mode `{mode}`: the one mode is core-msg-streams");
    let ticks: usize = args.get(1).map_or(DEFAULT_TICKS, |s| s.parse().expect("ticks: a count"));
    let every: u64 = args.get(2).map_or(10, |s| s.parse().expect("every: a count"));
    let streams: usize = args.get(3).map_or(4, |s| s.parse().expect("streams: a count"));
    assert!(streams > 0, "core-msg-streams needs a stream");
    let (h, wall) = run_core_streams(ticks, every, streams);
    println!(
        "tick_streams_stepper mode={mode} ticks={ticks} every={every} streams={streams} ns_per_tick={:.1} \
         wall_ms={:.1} heard_ticks={} placed={} fills={} order_events={} terminal={} hash={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / ticks as f64,
        wall.as_secs_f64() * 1e3,
        h.ticks,
        h.placed,
        h.fills,
        h.order_events,
        h.terminal,
        h.hash,
        peak_rss_kb()
    );
}
