//! **A delivery's hook reads the figures it read when each was valued before the hook** (the xv census' A1 and A2,
//! the owner's «yes» of 2026-12-25 to valuing them when they are asked for): a strategy that DOES read inside
//! `on_fill` and `on_order_event` the closed bars of its own symbol and of its declared leg, and the price of the
//! filled symbol or of its own, gets the very numbers the core lent when it followed the bar rows and valued the
//! account mark at every delivery. Two runs: a spread across binance and bybit whose mount declares the bybit leg and
//! trades both (a history run of two engines, which keeps its bar rows from hook to hook), and the same reader on a
//! mount of one symbol on one engine. Each run's reads are pinned by their digest, taken off the core that valued
//! every figure before the hook; each bar read is its series' source up to one length, the own and the leg's alike;
//! and the price of a fill's symbol is that symbol's last close, not the fill's own price (the bars gap at their
//! opens, so the two differ).

use super::*;

use std::sync::Mutex;
use vike_model::{Fill, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement};

const STEPS: i64 = 300;

/// One read of a delivery's hook: which hook (0 `on_fill`, 1 an `Accepted`, 2 a `Filled`), its fill's time and
/// price (an order event's: `0` and `NAN`), whether its fill is the leg's, the price read (a fill's symbol's, an
/// order event's own symbol's), and the length and last close of the own and the leg's closed bars.
#[derive(Clone, Copy, Debug)]
struct Read {
    hook: u8,
    at: i64,
    leg: bool,
    fill_price: f64,
    price: f64,
    own: (usize, f64),
    legs: (usize, f64),
}

impl Read {
    /// The read as words, its numbers by their bits.
    fn words(&self) -> [u64; 9] {
        [
            u64::from(self.hook),
            self.at as u64,
            u64::from(self.leg),
            self.fill_price.to_bits(),
            self.price.to_bits(),
            self.own.0 as u64,
            self.own.1.to_bits(),
            self.legs.0 as u64,
            self.legs.1.to_bits(),
        ]
    }
}

/// Every read of a run, in delivery order, and their digest (FNV-1a over the words).
fn digest(reads: &[Read]) -> u64 {
    reads
        .iter()
        .flat_map(Read::words)
        .fold(0xcbf2_9ce4_8422_2325, |h, w| (h ^ w).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Long 1 of its own symbol while its close less the leg's last close (`0` with no leg) is above that spread's EMA,
/// short 1 below, from its tenth own bar on, each reversing the other at market, the leg (when it declares one) the
/// other way; every delivery's hook reads its figures into `reads`.
struct Reader {
    ema: f64,
    seen: usize,
    side: i32,
    leg: bool,
    reads: Arc<Mutex<Vec<Read>>>,
}

/// The leg's id: the mount's second symbol.
fn leg() -> SymbolId {
    SymbolId::from_index(1)
}

impl Reader {
    /// The length and last close of `symbol`'s closed bars (`NAN` with none).
    fn bars<B: OrderBroker>(broker: &B, symbol: SymbolId) -> (usize, f64) {
        let bars = broker.bars(symbol);
        (bars.len(), bars.last().map_or(f64::NAN, |b| b.close))
    }

    fn read<B: OrderBroker>(&self, broker: &B, hook: u8, fill: Option<&Fill>) {
        let symbol = match fill {
            Some(f) => broker.symbol_id(f.symbol).expect("a fill of the mount's own or its leg"),
            None => SymbolId::OWN,
        };
        let read = Read {
            hook,
            at: fill.map_or(0, |f| f.timestamp),
            leg: symbol == leg(),
            fill_price: fill.map_or(f64::NAN, |f| f.price),
            price: broker.price(symbol),
            own: Self::bars(broker, SymbolId::OWN),
            legs: Self::bars(broker, leg()),
        };
        self.reads.lock().unwrap().push(read);
    }
}

impl<B: OrderBroker> Strategy<B> for Reader {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        if bar.symbol.and_then(|s| broker.symbol_id(s)) != Some(SymbolId::OWN) {
            return;
        }
        let reference =
            if self.leg { broker.bars(leg()).last().map(|b| b.close) } else { Some(0.0) };
        let Some(reference) = reference else { return };
        let spread = bar.close - reference;
        self.ema = if self.seen == 0 { spread } else { self.ema + 0.2 * (spread - self.ema) };
        self.seen += 1;
        let side = if spread > self.ema { 1 } else { -1 };
        if self.seen < 10 || side == self.side {
            return;
        }
        let qty = if self.side == 0 { 1.0 } else { 2.0 };
        self.side = side;
        broker.place(SymbolId::OWN, "", side, qty, OrderPlacement::Market, false);
        if self.leg {
            broker.place(leg(), "", -side, qty, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        self.read(broker, 0, Some(fill));
    }
    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        match event.kind {
            OrderEventKind::Accepted => self.read(broker, 1, None),
            OrderEventKind::Filled => self.read(broker, 2, None),
            _ => {}
        }
    }
}

/// `STEPS` 1h bars of `symbol` from `START`: a price pulled to `anchor` with LCG noise of its own `seed`, each bar
/// opening off the last close by a gap of its own.
fn gapped(symbol: &str, anchor: f64, seed: u64) -> Vec<Bar> {
    let mut state = seed;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let mut price = anchor;
    let symbol = Some(vike_marketdata::Symbol::new(symbol));
    (0..STEPS)
        .map(|k| {
            let open = price * (1.0 + 0.01 * noise());
            price = open + 0.05 * (anchor - open) + 0.02 * open * noise();
            let (high, low) = (open.max(price) * 1.001, open.min(price) / 1.001);
            Bar { symbol, ..Bar::ohlcv(START + k * HOUR, open, high, low, price, 10.0) }
        })
        .collect()
}

/// The reads of a history run of the reader on binance BTCUSDT: with its leg ETHUSDT declared on bybit (a core of
/// both engines, both series stepped one moment a close) when `leg`, else alone on one engine; filling at the next
/// open.
fn run(leg: bool, btc: &Arc<Vec<Bar>>, eth: &Arc<Vec<Bar>>) -> Vec<Read> {
    let reads = Arc::new(Mutex::new(Vec::new()));
    let reader = Reader { ema: 0.0, seen: 0, side: 0, leg, reads: Arc::clone(&reads) };
    let mut mount = mount_of(Venue::Binance, "BTCUSDT", "1h", Box::new(reader));
    if leg {
        mount.symbols = vec![vike_core::MountLeg::at("ETHUSDT", Venue::Bybit)];
    }
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let extras = if leg {
        vec![(100_000.0, super::cross_venue::paper_on(Venue::Bybit, "ETHUSDT"))]
    } else {
        Vec::new()
    };
    let primary = super::cross_venue::paper_on(Venue::Binance, "BTCUSDT");
    let mut core = CoreStepper::new(primary, extras, config, START);
    let key = |venue: Venue, symbol: &str| {
        vike_model::SeriesKey::from_words(venue.word(), symbol, "1h").expect("a key")
    };
    let own = core.series(key(Venue::Binance, "BTCUSDT"), Arc::clone(btc));
    if leg {
        let eth = core.series(key(Venue::Bybit, "ETHUSDT"), Arc::clone(eth));
        core.run(&[own, eth]);
    } else {
        core.run(&[own]);
    }
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core.finish());
    Arc::into_inner(reads).expect("the core is dropped").into_inner().unwrap()
}

/// Whether `read` (`len`, last close) is `source` up to `len` bars: its last close that bar's, by its bits.
fn is_prefix(read: (usize, f64), source: &[Bar]) -> bool {
    read.0 > 0 && source.get(read.0 - 1).is_some_and(|b| b.close.to_bits() == read.1.to_bits())
}

/// What `reads` hold, beyond their digest: real trading, both hooks heard, each fill's price read as its symbol's
/// last close rather than its own price, and, with a leg, each bar read its series' source up to the own one's
/// length.
fn assert_reads(reads: &[Read], leg: bool, btc: &[Bar], eth: &[Bar]) {
    let count = |hook: u8| reads.iter().filter(|r| r.hook == hook).count();
    let fills: Vec<&Read> = reads.iter().filter(|r| r.hook == 0).collect();
    assert!(fills.len() > 20, "the reads need real trading: {} fills", fills.len());
    assert!(count(1) > 20 && count(2) > 20, "both order events heard: {reads:?}");
    assert_eq!(fills.iter().any(|r| r.leg), leg, "the leg's fills");
    for r in reads {
        assert!(is_prefix(r.own, btc), "the own bars read in a hook are the source's: {r:?}");
        if leg {
            assert!(
                is_prefix(r.legs, eth),
                "the leg's bars read in a hook are its source's: {r:?}"
            );
            assert_eq!(r.own.0, r.legs.0, "the own and the leg's bars are of one moment: {r:?}");
        } else {
            assert_eq!(r.legs.0, 0, "a mount of one symbol reads no leg: {r:?}");
        }
    }
    for r in &fills {
        let last = if r.leg { r.legs.1 } else { r.own.1 };
        assert_eq!(
            r.price.to_bits(),
            last.to_bits(),
            "a fill's price read is its symbol's last close: {r:?}"
        );
    }
    assert!(
        fills.iter().all(|r| r.price.to_bits() != r.fill_price.to_bits()),
        "the bars gap at their opens, so a fill's own price is no close: {fills:?}"
    );
}

/// The digest of the cross-venue run's reads, taken off the core that followed the bar rows and valued the account
/// mark at every delivery (`180151667d`).
const CROSS_VENUE_DIGEST: u64 = 0x767c_5693_7169_7f79;
/// The digest of the one-symbol run's reads, off that same core.
const ONE_SYMBOL_DIGEST: u64 = 0xaf96_6ea1_b63a_79cd;

#[test]
fn a_cross_venue_hook_reads_its_bars_and_its_price_as_valued_before_it() {
    let btc = Arc::new(gapped("BTCUSDT", 30_000.0, 7));
    let eth = Arc::new(gapped("ETHUSDT", 2_000.0, 11));
    let reads = run(true, &btc, &eth);
    assert_reads(&reads, true, &btc, &eth);
    assert_eq!(
        digest(&reads),
        CROSS_VENUE_DIGEST,
        "the cross-venue reads moved: {:#x}, {} reads",
        digest(&reads),
        reads.len()
    );
}

#[test]
fn a_one_symbol_hook_reads_its_price_as_valued_before_it() {
    let btc = Arc::new(gapped("BTCUSDT", 30_000.0, 7));
    let eth = Arc::new(Vec::new());
    let reads = run(false, &btc, &eth);
    assert_reads(&reads, false, &btc, &eth);
    assert_eq!(
        digest(&reads),
        ONE_SYMBOL_DIGEST,
        "the one-symbol reads moved: {:#x}, {} reads",
        digest(&reads),
        reads.len()
    );
}
