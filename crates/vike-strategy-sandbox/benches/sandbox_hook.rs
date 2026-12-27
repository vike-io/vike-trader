//! **A sandboxed mount's hook through the pipe** (decision 0321): the event the tradehub's supervisor sends the child
//! for a bar hook (`vike_tradehub_core::remote_strategy::protocol`), every name of production's texts in it (the own
//! symbol `BTCUSDT.P`, a declared leg `ETHUSDT.P`, the account `binance` or `binance#DEMO`), and the reads a strategy
//! file then makes through the interface (`vike_rust_strategy::guest::HostBroker` over
//! `vike_rust_strategy::host::broker_vtable`). The F0 rows `sandbox-hook` (`crates/vike-core/benches/core_stepper.sh`'s
//! `f0`), so every core PR proves the sandboxed hook too.
//!
//! - `hook <n> <own|leg> [prod|prodl] [build|enc|dec|full] [still|moving]`: `n` bar hooks after the first (whose
//!   event carries every name and the whole history, taken in before the count starts), each a new bar a series.
//!   `build` makes the event the supervisor sends (the hook, the rows that changed as `SentRows` sends them, the new
//!   bars, every name numbered as `SentNames` numbers it, a series' change `SeriesDelta::between`); `enc` also frames
//!   it (`protocol::write_event`: the fixed layout when it carries the event); `dec` also reads the frame
//!   (`protocol::read_to_child`); `full` (the default) also takes it into the child's `ViewBroker`
//!   (`ViewBroker::receive`). Per hook, net of a phase before: the pipe is `full - build`, the child `full - enc` (the
//!   split the spec's study measured). `own` is an undeclared mount, `leg` a declared one with one leg; `prodl` the
//!   labelled account. `still` (the default, the F0 rows) keeps every row as it was, so no row is sent after the
//!   first event; `moving` moves the own row's price every hook, so one row is (a live mount's common case).
//! - `trip <n> <own|leg> [prod|prodl] [still|moving]`: `n` hooks' ROUND TRIPS over two OS pipes, as the supervisor and
//!   the child make them: the host writes the event (`protocol::write_event`), a thread standing for the child reads
//!   it (`protocol::read_to_child`), takes it in (`ViewBroker::receive`) and answers an empty reply
//!   (`protocol::write_reply`), which the host reads (`protocol::read_from_child`). The child is a thread, not the
//!   sandboxed process: the same reads, writes and wake-ups, none of the jail. Prints `trip_ns=` the mean wall time
//!   of one round trip (varies run to run; the instructions and the syscalls are the stable part).
//! - `read <n> <own|leg> [prod|prodl] <verb>`: `n` reads of the leg (`own`: the own symbol) after the first event,
//!   through the interface, or `direct-<verb>` on the `ViewBroker`: `nop`, `position`, `bars`, `status`, `symbol_id`.
//!   Per read, net of `nop`.
//!
//! One line: `frame=` the last frame's bytes (`hook`) or `sink=` the reads' sum (`read`), the same on every run.
//!
//! ```sh
//! cargo bench -p vike-strategy-sandbox --bench sandbox_hook -- hook 100000 leg prodl full
//! ```

use std::hint::black_box;

use vike_marketdata::{Bar, Symbol};
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{LeverageCeiling, OrderBroker, SymbolId, TradingStatus};
use vike_rust_strategy::abi::BrokerRef;
use vike_rust_strategy::guest::HostBroker;
use vike_rust_strategy::host::broker_vtable;
use vike_tradehub_core::remote_strategy::protocol::{
    self, Event, FromChild, Hook, PipeStatus, SentNames, SentRows, SeriesDelta, ToChild, View,
    ViewBroker, ViewRow,
};

const OWN: &str = "BTCUSDT.P";
const LEG: &str = "ETHUSDT.P";
/// The default account's key (`prod`).
const ROUTE: &str = "binance";
/// A labelled account's key (`prodl`).
const ROUTE_L: &str = "binance#DEMO";
/// The bars each series holds before the count starts.
const HISTORY: usize = 1_000;

/// The core's side of a mount: its universe, its account's status, each series' history as the child was sent it.
struct Mount {
    universe: Vec<Symbol>,
    status: TradingStatus,
    series: Vec<Vec<Bar>>,
    /// What the child holds of each series: its length and its last bar.
    sent: Vec<Option<(usize, Bar)>>,
    names: SentNames,
    /// The rows as last sent: only a changed row is sent again.
    rows: SentRows,
    /// Whether the own row's price moves every hook.
    moving: bool,
}

fn bar(symbol: Symbol, i: usize) -> Bar {
    let px = 30_000.0 + (i % 17) as f64;
    Bar {
        symbol: Some(symbol),
        ..Bar::ohlcv(i as i64 * 3_600_000, px, px + 5.0, px - 5.0, px, 1.0)
    }
}

fn row(position: f64, status: TradingStatus) -> ViewRow {
    ViewRow {
        position,
        price: 30_000.0,
        average_price: 29_000.0,
        data_delay: None,
        grid: None,
        contract_value: None,
        market_day: vike_model::MarketDayKind::Utc,
        trading_status: PipeStatus::of(status),
    }
}

impl Mount {
    fn new(leg: bool, labelled: bool) -> Mount {
        let route = AccountRef::from_word(if labelled { ROUTE_L } else { ROUTE }).ok();
        let universe: Vec<Symbol> =
            if leg { vec![OWN.into(), LEG.into()] } else { vec![OWN.into()] };
        let series = universe.iter().map(|s| (0..HISTORY).map(|i| bar(*s, i)).collect()).collect();
        let sent = vec![None; universe.len()];
        let (names, rows) = (SentNames::default(), SentRows::default());
        let status = TradingStatus::active(route, 0);
        Mount { universe, status, series, sent, names, rows, moving: false }
    }

    /// The core's side of hook `i`: its bar, the rows, each series one bar longer.
    fn build(&mut self, i: usize) -> (Hook, Vec<ViewRow>) {
        for (series, symbol) in self.series.iter_mut().zip(&self.universe) {
            series.push(bar(*symbol, HISTORY + i));
        }
        let moved = if self.moving { i as f64 } else { 0.0 };
        let rows = (0..self.universe.len())
            .map(|k| ViewRow {
                price: if k == 0 { 30_000.0 + moved } else { 30_000.0 },
                ..row(k as f64 + 1.0, self.status)
            })
            .collect();
        (Hook::Bar(bar(self.universe[0], HISTORY + i)), rows)
    }

    /// Hook `i` as the supervisor sends it (`Sent::event`'s numbering): the universe on the first, every status's
    /// route and every bar's symbol numbered, each series as its change.
    fn event(&mut self, i: usize, hook: Hook, mut rows: Vec<ViewRow>) -> Event {
        let names = &mut self.names;
        let universe = (i == 0).then(|| self.universe.iter().map(|s| names.number(*s)).collect());
        // In place, as a loop: what the in-place `collect` compiled to, without hanging on its inlining (F0 2026-12-27:
        // an upstream change moved that collect out of this fn, 27 instructions a hook).
        for row in &mut rows {
            row.trading_status = names.status(row.trading_status.status);
        }
        let (rows, places, seq) = self.rows.rows(rows);
        let mut bars = Vec::new();
        for (place, (now, sent)) in self.series.iter().zip(&mut self.sent).enumerate() {
            let id = SymbolId::from_index(place).get();
            bars.extend(SeriesDelta::between(id, sent.as_ref(), now, names));
            *sent = now.last().map(|last| (now.len(), last.clone()));
        }
        let view = View {
            rows,
            places,
            seq,
            equity: 100_000.0,
            index: HISTORY + i,
            now: 0,
            bars,
            inputs: Vec::new(),
            closed_from: 0,
            closed: Vec::new(),
            closed_symbols: Vec::new(),
            trading_status: names.status(self.status),
            leverage_ceiling: LeverageCeiling::default(),
            universe,
            perp_metrics: Vec::new(),
        };
        let (hook, symbol) = names.hook(hook);
        let sequence = i as u64;
        Event {
            sequence,
            hook,
            view: Some(view),
            order_ids_floor: None,
            names: names.fresh(),
            symbol,
        }
    }
}

/// The frame of `event`, as the supervisor writes it.
fn encode(frame: &mut Vec<u8>, event: Event) {
    frame.clear();
    protocol::write_event(frame, event).expect("an event frames");
}

/// The event `frame` holds, as the child reads it.
fn decode(frame: &[u8]) -> Event {
    let mut read = frame;
    match protocol::read_to_child(&mut read).expect("the frame reads") {
        ToChild::Event(event) => *event,
        ToChild::Open(_) => panic!("an event, not an open"),
    }
}

/// The mount and its child after the first event (every name, the whole history).
fn opened(leg: bool, labelled: bool, moving: bool) -> (Mount, ViewBroker, Vec<u8>) {
    let mut mount = Mount { moving, ..Mount::new(leg, labelled) };
    let (hook, rows) = mount.build(0);
    let mut frame = Vec::new();
    encode(&mut frame, mount.event(0, hook, rows));
    let mut child = ViewBroker::for_mount(Some(OWN.into()), &[]);
    child.receive(decode(&frame)).expect("the first event fits");
    (mount, child, frame)
}

fn hooks(n: usize, leg: bool, labelled: bool, phase: &str, moving: bool) {
    let (mut mount, mut child, mut frame) = opened(leg, labelled, moving);
    for i in 1..=n {
        let (hook, rows) = mount.build(i);
        let event = mount.event(i, hook, rows);
        if phase == "build" {
            black_box(event);
            continue;
        }
        encode(&mut frame, event);
        if phase == "enc" {
            black_box(&frame);
            continue;
        }
        let event = decode(&frame);
        if phase == "dec" {
            black_box(event);
            continue;
        }
        black_box(child.receive(event).expect("the event fits"));
    }
    println!("frame={}", frame.len());
}

/// One round trip of hook `i` (the `trip` mode).
fn trip(
    mount: &mut Mount,
    i: usize,
    to_child: &mut std::io::PipeWriter,
    from_child: &mut std::io::PipeReader,
) {
    let (hook, rows) = mount.build(i);
    protocol::write_event(to_child, mount.event(i, hook, rows)).expect("the event goes");
    match protocol::read_from_child(from_child).expect("the reply comes") {
        FromChild::Reply { sequence, calls } => {
            assert_eq!((sequence, calls.len()), (i as u64, 0), "the empty reply to hook {i}");
        }
        other => panic!("a reply, not {other:?}"),
    }
}

fn trips(n: usize, leg: bool, labelled: bool, moving: bool) {
    let (mut to_child_r, mut to_child) = std::io::pipe().expect("a pipe");
    let (mut from_child, mut from_child_w) = std::io::pipe().expect("a pipe");
    let child = std::thread::spawn(move || {
        let mut broker = ViewBroker::for_mount(Some(OWN.into()), &[]);
        // the host closing its end ends the loop
        while let Ok(ToChild::Event(event)) = protocol::read_to_child(&mut to_child_r) {
            let sequence = event.sequence;
            broker.receive(*event).expect("the event fits");
            protocol::write_reply(&mut from_child_w, sequence, Vec::new()).expect("the reply goes");
        }
    });
    let mut mount = Mount { moving, ..Mount::new(leg, labelled) };
    trip(&mut mount, 0, &mut to_child, &mut from_child);
    let started = std::time::Instant::now();
    for i in 1..=n {
        trip(&mut mount, i, &mut to_child, &mut from_child);
    }
    let ns = started.elapsed().as_nanos() / u128::try_from(n.max(1)).expect("a count");
    drop(to_child);
    child.join().expect("the child ends");
    println!("trip_ns={ns}");
}

fn reads(n: usize, leg: bool, labelled: bool, word: &str) {
    let (_, mut child, _) = opened(leg, labelled, false);
    let (id, key) = if leg { (SymbolId::from_index(1), LEG) } else { (SymbolId::OWN, OWN) };
    let key = Symbol::new(key);
    let (direct, verb) = word.strip_prefix("direct-").map_or((false, word), |v| (true, v));
    let mut sink = 0.0;
    macro_rules! each {
        ($b:ident, $e:expr) => {
            for _ in 0..n {
                let $b = black_box(&$b);
                sink += black_box($e);
            }
        };
    }
    macro_rules! verbs {
        ($b:ident) => {
            match verb {
                "nop" => each!($b, {
                    let _ = $b;
                    0.0
                }),
                "position" => each!($b, $b.position(black_box(id))),
                "bars" => each!($b, $b.bars(black_box(id)).len() as f64),
                "status" => each!($b, $b.trading_status(Some(black_box(id))).since_ms() as f64),
                "symbol_id" => {
                    each!($b, $b.symbol_id(black_box(key)).map_or(-1.0, |s| s.index() as f64))
                }
                other => panic!("unknown read {other}"),
            }
        };
    }
    if direct {
        let b = &child;
        verbs!(b);
    } else {
        let ctx = std::ptr::from_mut(&mut child).cast::<std::ffi::c_void>();
        let b = HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<ViewBroker>() });
        let b = &b;
        verbs!(b);
    }
    println!("sink={sink}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let arg = |k: usize| args.get(k).map_or("", String::as_str);
    let n: usize = arg(1).parse().expect("a count");
    let leg = match arg(2) {
        "own" => false,
        "leg" => true,
        other => panic!("own or leg, not {other:?}"),
    };
    let labelled = match arg(3) {
        "" | "prod" => false,
        "prodl" => true,
        other => panic!("prod or prodl, not {other:?}"),
    };
    match arg(0) {
        "hook" => {
            let phase = if arg(4).is_empty() { "full" } else { arg(4) };
            let moving = match arg(5) {
                "" | "still" => false,
                "moving" => true,
                other => panic!("still or moving, not {other:?}"),
            };
            hooks(n, leg, labelled, phase, moving);
        }
        "trip" => {
            let moving = match arg(4) {
                "" | "still" => false,
                "moving" => true,
                other => panic!("still or moving, not {other:?}"),
            };
            trips(n, leg, labelled, moving);
        }
        "read" => reads(n, leg, labelled, arg(4)),
        other => panic!("hook, trip or read, not {other:?}"),
    }
}
