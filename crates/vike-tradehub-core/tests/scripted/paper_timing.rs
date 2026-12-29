//! The owner's four timing examples of 2026-11-16 END TO END (decision 0285's amendment): a paper mount
//! driven the way the tradehub drives one, its candles and two-sided quotes through the node's
//! `CoreLaneSink`, a manual order as `Command::Order`, a strategy's orders from `on_bar`. On 1m and on 1h:
//! the 12:00 bar opens 100.00 and closes 101.00, the next bar's first price is 101.20, 300 ms into it.
//! Each price is the ASK (a buy pays it), the bid 0.10 under it. A sandboxed mount runs here too, its child on a
//! thread behind the real proxy and supervisor: its bar order's fill time, and its ids against the core's own.

use crate::common;
use vike_model::Venue;
use vike_order_sessions::test_support::key;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use vike_core::LiveBroker;
use vike_data::DataClientSink;
use vike_execution::{Command, MountSpec};
use vike_log::poll::wait_until;
use vike_marketdata::{Bar, TickQuote};
use vike_model::InstrumentKey;
use vike_model::SymbolId;
use vike_model::{
    Fill, OrderBroker, OrderIntent, OrderPlacement, OrderRequest, OrderStrategyId, OrderType,
    RebalanceOptions, Strategy,
};
use vike_tradehub_core::remote_strategy::protocol::ViewBroker;
use vike_tradehub_core::remote_strategy::{
    ChildExit, Launched, Launcher, RemoteHandle, RemoteSpec, SandboxChild, StrategySandboxed, serve,
};
use vike_tradehub_core::{
    CoreLaneSink, MountPlacement, StrategyCorePaper, StrategyCorePaperConfig, StrategyHosted,
    build_paper_strategy_core_with,
};

const HALT_ROOT_PREFIX: &str = "vike-tradehub-core-paper-timing-owns-this-halt-";
const VENUE: Venue = Venue::Binance;
const SYMBOL: &str = "BTCUSDT";
/// The build both ends of the sandboxed mount's pipe state (the binary hands in its own).
const BUILD: &str = "paper_timing";
/// 2026-11-15 12:00:00 UTC: the bar "12:00".
const T0: i64 = 1_794_744_000_000;
const SPREAD: f64 = 0.10;
const WIDTHS: [(&str, i64); 2] = [("1m", 60_000), ("1h", 3_600_000)];

/// The mount's series of `interval`.
fn series(interval: &str) -> vike_model::SeriesKey {
    vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, interval).expect("a series")
}

/// What the strategy does on the 12:00 close.
#[derive(Clone, Copy, PartialEq)]
enum Plan {
    Nothing,
    BuyMarket,
    /// a market buy and a stop-loss at 99.50 (`LiveBrokerState::submit_stop`, the core's emulated stop)
    BuyWithStopLoss,
}

/// The strategy: its plan on the 12:00 close, and every bar and quote it heard (the test's clock).
struct Scripted {
    plan: Plan,
    heard: Arc<Mutex<Vec<i64>>>,
}

impl Strategy<LiveBroker<'_>> for Scripted {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == T0 {
            if self.plan != Plan::Nothing {
                b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
            }
            if self.plan == Plan::BuyWithStopLoss {
                b.submit_stop(-1, 1.0, 99.50);
            }
        }
        self.heard.lock().unwrap().push(bar.timestamp);
    }

    fn on_tick_quote(&mut self, _b: &mut LiveBroker, q: &TickQuote) {
        self.heard.lock().unwrap().push(q.timestamp);
    }
}

struct Node {
    mount: StrategyCorePaper,
    sink: CoreLaneSink,
    /// What the boot strategy heard, `None` when it is not a [`Scripted`] (the core's mark is the clock then).
    heard: Option<Arc<Mutex<Vec<i64>>>>,
    interval: &'static str,
    width: i64,
    _halt_root: tempfile::TempDir,
}

impl Node {
    /// A paper mount of `plan` on `interval`; `fill_at_close` is its file's `fill = "close"`.
    fn new(plan: Plan, interval: &'static str, width: i64, fill_at_close: bool) -> Node {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let strategy =
            StrategyHosted::InProcess(Box::new(Scripted { plan, heard: Arc::clone(&heard) }));
        Node::with(strategy, Some(heard), (interval, width), fill_at_close, None)
    }

    /// A paper mount of `strategy` on `(interval, width)` whose file says `fill_at_close`, the core resolving a
    /// run-time mount through `factory`; a sandboxed one mounts with its gate ([`StrategyHosted::into_build`]).
    fn with(
        strategy: StrategyHosted,
        heard: Option<Arc<Mutex<Vec<i64>>>>,
        (interval, width): (&'static str, i64),
        fill_at_close: bool,
        strategy_factory: Option<vike_core::StrategyFactory>,
    ) -> Node {
        let (halt_root, halt) = common::no_halt(HALT_ROOT_PREFIX);
        let mut spec = MountPlacement::new(VENUE, SYMBOL, 1_000_000.0, 0.01);
        (spec.interval, spec.fill_at_close) =
            (vike_marketdata::test_support::bar_interval(interval), fill_at_close);
        assert_eq!(
            spec.interval.step_ms(),
            Some(width),
            "the mount's window is its interval's width"
        );
        let mount = build_paper_strategy_core_with(
            strategy.into_build(spec),
            StrategyCorePaperConfig { halt, strategy_factory, ..Default::default() },
        );
        let h = &mount.handle;
        let sink = CoreLaneSink::new(h.bar_sender(), h.market_sender(), h.tick_sender());
        let seed = Bar::ohlcv(T0 - width, 99.0, 99.0, 99.0, 99.0, 1.0);
        sink.seed_bars(series(interval), vec![seed]);
        Node { mount, sink, heard, interval, width, _halt_root: halt_root }
    }

    /// One quote whose ask is `ask` (the bid `SPREAD` under it), once the strategy heard it.
    fn quote(&self, at: i64, ask: f64) {
        self.quote_sides(at, ask - SPREAD, ask);
    }

    fn quote_sides(&self, at: i64, bid: f64, ask: f64) {
        let q = TickQuote {
            timestamp: at,
            local_timestamp: 0,
            bid,
            ask,
            bid_size: 10.0,
            ask_size: 10.0,
            symbol: SYMBOL.into(),
        };
        self.sink.quote(InstrumentKey::new(VENUE, SYMBOL), q);
        // With no scripted strategy to hear it there is nothing to wait for: the quote rides the core's one ingest
        // lane (`vike_execution::TickSender::quote`) ahead of every bar, command and venue reply sent after it, and a
        // quote of a pair nothing holds publishes nothing (`vike_core`'s priced pairs; the published `marks` this
        // waited on are listed only at the core's end).
        if self.heard.is_some() {
            self.wait_heard(at);
        }
    }

    /// The 12:00 bar: its quotes as they came (100.00 at the open, 100.60 halfway, 101.00 last), then
    /// its close, once the strategy stepped it.
    fn noon_bar(&self) {
        self.quote(T0 + 100, 100.00);
        self.quote(T0 + self.width / 2 - 100, 100.60);
        self.quote(T0 + self.width - 100, 101.00);
        let bar = Bar::ohlcv(T0, 99.95, 100.95, 99.95, 100.95, 1.0);
        self.sink.close_bar(series(self.interval), bar);
        if self.heard.is_some() {
            self.wait_heard(T0);
        }
    }

    fn wait_heard(&self, at: i64) {
        let heard = self.heard.as_ref().expect("a scripted boot strategy");
        let stepped = || heard.lock().unwrap().contains(&at);
        assert!(wait_until(Duration::from_secs(10), stepped), "the core never stepped {at}");
    }

    fn manual(&self, kind: OrderType, price: Option<f64>, at: i64) {
        self.mount.handle.send_command(Command::Order(OrderIntent::Submit(Box::new(
            OrderRequest {
                order_client_id: key("manual-1"),
                venue: VENUE,
                symbol: SYMBOL.into(),
                side: 1,
                qty: 1.0,
                order_type: kind,
                price,
                timestamp: at,
                ..Default::default()
            },
        ))));
    }

    /// A sell stop of 1 at `trigger`, placed at `at`: the operator's reduce-only stop the paper book holds (a paper engine
    /// is never refused one, decision 0201), or with `core` the operator's arm of it the core holds
    /// (`OrderIntent::ArmConditional`, judged on each quote by `fire_paper_conditionals`). Waits until it rests or is
    /// armed, or fills.
    fn sell_stop(&self, core: bool, trigger: f64, at: i64) {
        let intent = if core {
            OrderIntent::ArmConditional(vike_model::ConditionalIntent {
                venue: VENUE,
                symbol: SYMBOL.into(),
                side: -1,
                qty: 1.0,
                price: Some(trigger),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            })
        } else {
            OrderIntent::Submit(Box::new(OrderRequest {
                order_client_id: key("manual-stop"),
                venue: VENUE,
                symbol: SYMBOL.into(),
                side: -1,
                qty: 1.0,
                order_type: OrderType::Stop,
                trigger_price: Some(trigger),
                reduce_only: true,
                timestamp: at,
                ..Default::default()
            }))
        };
        let fills = self.fills_now().len();
        self.mount.handle.send_command(Command::Order(intent));
        let placed = || {
            let s = self.mount.handle.snapshot();
            s.orders.iter().any(|o| o.order_type == OrderType::Stop)
                || !s.emulated_orders.is_empty()
                || self.fills_now().len() > fills
        };
        assert!(wait_until(Duration::from_secs(10), placed), "the stop was never placed");
    }

    /// The fills once there are `n` (a bounded wait: a fill folds on the core's thread).
    fn fills(&self, n: usize) -> Vec<Fill> {
        let fills = || self.mount.fills.lock().unwrap().clone();
        assert!(wait_until(Duration::from_secs(10), || fills().len() >= n), "{:?}", fills());
        fills()
    }

    /// The fills now (every caller waited for what it sent to fold: `wait_heard`, `wait_resting`).
    fn fills_now(&self) -> Vec<Fill> {
        self.mount.fills.lock().unwrap().clone()
    }

    /// Wait until the manual order rests in the published book, so a quote sent next meets it.
    fn wait_resting(&self) {
        let rests = || !self.mount.handle.snapshot().orders.is_empty();
        assert!(wait_until(Duration::from_secs(10), rests), "the manual order never rested");
    }

    fn end(self) {
        let cell = self.mount.handle.snapshot_cell();
        self.mount.handle.shutdown_and_join();
        assert!(cell.load_full().fault.is_none(), "the core faulted");
    }
}

fn price_at(f: &Fill) -> (f64, i64) {
    (f.price, f.timestamp)
}

/// Example 1, `next_open`: the strategy's market buy on the 12:00 close fills at 101.20, REPORTED as
/// the next bar's first quote comes (12:01:00.3, on 1h 13:00:00.3), with no later bar sent at all.
#[test]
fn a_strategy_order_fills_at_the_next_bars_first_price_the_moment_it_comes() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let node = Node::new(Plan::BuyMarket, interval, width, false);
        node.noon_bar();
        assert!(node.fills_now().is_empty(), "{interval}: nothing at the 12:00 close");
        node.quote(T0 + width + 300, 101.20);
        let fills = node.fills(1);
        assert_eq!(fills.iter().map(price_at).collect::<Vec<_>>(), [(101.20, T0 + width + 300)]);
        node.end();
    }
}

/// Example 1, `close`: the same order of a file declaring `fill = "close"` fills at the 12:00 close,
/// 101.00, at 12:01:00 (on 1h 13:00:00), the moment the bar closes, against `next_open`'s 101.20.
#[test]
fn a_close_files_strategy_order_fills_at_that_bars_close_against_next_open() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let close = Node::new(Plan::BuyMarket, interval, width, true);
        close.noon_bar();
        assert_eq!(
            close.fills(1).iter().map(price_at).collect::<Vec<_>>(),
            [(101.00, T0 + width)],
            "{interval}: the close"
        );
        close.quote(T0 + width + 300, 101.20);
        assert_eq!(close.fills_now().len(), 1, "{interval}: filled once");
        close.end();
    }
}

/// Example 2: a strategy's stop-loss at 99.50 under its long (the core's emulated stop) SELLS at 99.50
/// the moment the bid reaches it, 20 s into the next bar, not two bars later at an open.
#[test]
fn a_strategy_stop_loss_sells_the_moment_the_bid_reaches_it() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let node = Node::new(Plan::BuyWithStopLoss, interval, width, false);
        node.noon_bar();
        let next = T0 + width;
        node.quote(next + 300, 101.20);
        assert_eq!(node.fills(1)[0].price, 101.20, "{interval}: the long");
        node.quote_sides(next + 10_000, 99.80, 99.90);
        assert_eq!(node.fills_now().len(), 1, "{interval}: the bid above the stop");
        node.quote_sides(next + 20_000, 99.50, 99.60);
        let fills = node.fills(2);
        assert_eq!(
            (fills[1].side, price_at(&fills[1])),
            (-1, (99.50, next + 20_000)),
            "{interval}"
        );
        node.end();
    }
}

/// R22: a stop placed with the bid ALREADY under it fills at the NEXT quote's bid, whoever holds it: the paper book
/// (the operator's reduce-only stop) and the core's own arm of it on the same paper engine, bit for bit. Neither
/// fills at the quote that stood when it was placed: the core judges an arm from the next price, never at the arm.
/// Long 1 at 100.00; the bid falls to 98.90; a sell stop at 99.50 is placed; the next bid, 98.80, fills it.
#[test]
fn a_stop_already_past_its_trigger_fills_at_the_next_quote_as_the_cores_own_stop_does() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let mut exits = Vec::new();
        for core in [false, true] {
            let node = Node::new(Plan::Nothing, interval, width, false);
            node.quote(T0 + 100, 100.00);
            node.manual(OrderType::Market, None, T0 + 200);
            assert_eq!(node.fills(1)[0].price, 100.00, "{interval}: the long");
            node.quote(T0 + 300, 99.00);
            node.sell_stop(core, 99.50, T0 + 400);
            assert_eq!(
                node.fills_now().len(),
                1,
                "{interval} core {core}: not at the standing bid"
            );
            node.quote_sides(T0 + 1_000, 98.80, 98.90);
            let exit = node.fills(2)[1].clone();
            assert_eq!(
                (exit.side, price_at(&exit)),
                (-1, (98.80, T0 + 1_000)),
                "{interval} core {core}"
            );
            exits.push(exit);
            node.end();
        }
        let bits = |f: &Fill| (f.price.to_bits(), f.size.to_bits(), f.timestamp, f.mode);
        assert_eq!(bits(&exits[0]), bits(&exits[1]), "{interval}: the book's stop is the core's");
    }
}

/// Example 3: a manual market buy at 12:00:30, the ask 100.60 then, fills at 100.60 at once (on 1h,
/// halfway through the bar), never at the 12:00 open, a price from before the order. It is dated at its birth, the
/// core's clock at its entry (T2: the core stamps an operator's order, whatever its sender wrote), which on this node
/// is the wall's (`vike_model::ClockLive`: the paper node's config takes no clock), after every scripted quote: so the
/// stamp is pinned between the wall's readings either side of the order's flight, never the sender's `at` nor any
/// later instant.
#[test]
fn a_manual_market_buy_fills_at_the_standing_ask_at_once() {
    use vike_model::Clock;
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let node = Node::new(Plan::Nothing, interval, width, false);
        let at = T0 + width / 2;
        node.quote(T0 + 100, 100.00);
        node.quote(at - 100, 100.60);
        let sent = vike_model::ClockLive.now_ms();
        node.manual(OrderType::Market, None, at);
        let fills = node.fills(1);
        let heard = vike_model::ClockLive.now_ms();
        let stamps: Vec<(f64, i64)> = fills.iter().map(|f| (f.price, f.timestamp)).collect();
        assert!(
            matches!(stamps[..], [(price, ts)] if price == 100.60 && (sent..=heard).contains(&ts)),
            "{interval}: one fill at 100.60 stamped at the core's clock at entry, in {sent}..={heard}: {stamps:?}"
        );
        node.end();
    }
}

/// Example 4: a manual buy limit at 100.20, placed with the ask at 100.60, fills at 100.20 when the ask
/// touches it (12:00:45; on 1h three quarters into the bar). The ask under it before the order is no
/// fill, and neither is the 12:00 bar whose path holds it.
#[test]
fn a_manual_limit_fills_when_the_ask_touches_it() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let node = Node::new(Plan::Nothing, interval, width, false);
        let at = T0 + width / 2;
        node.quote(T0 + 100, 100.00);
        node.quote(T0 + width / 6, 100.10);
        node.quote(at - 100, 100.60);
        node.manual(OrderType::Limit, Some(100.20), at);
        node.wait_resting();
        assert!(node.fills_now().is_empty(), "{interval}: the ask is above it");
        let touch = T0 + width * 3 / 4;
        node.quote(touch, 100.20);
        assert_eq!(node.fills(1).iter().map(price_at).collect::<Vec<_>>(), [(100.20, touch)]);
        node.end();
    }
}

/// A strategy mounted while the node RUNS (`Command::MountStrategy`, its file resolved by the strategy
/// factory) whose file declares `fill = "close"` fills its bar order at the 12:00 close, at the bar's end,
/// exactly as one present at boot (`vike_core::MountStrategyFile::fill_at_close`).
#[test]
fn a_run_time_mount_of_a_close_file_fills_at_that_bars_close() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let its = Arc::clone(&heard);
        let factory: vike_core::StrategyFactory = Box::new(move |_: &MountSpec| {
            let strategy = Scripted { plan: Plan::BuyMarket, heard: Arc::clone(&its) };
            let file = vike_journal::JournalStrategyFile {
                path: "trend/closes.rhai".into(),
                sha256: "00".into(),
                sdk: None,
            };
            let file = vike_core::MountStrategyFile { file, fill_at_close: true };
            Ok((Box::new(strategy) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, Some(file)))
        });
        let boot = Box::new(Scripted { plan: Plan::Nothing, heard: Arc::clone(&heard) });
        let boot = StrategyHosted::InProcess(boot);
        let node = Node::with(boot, Some(heard), (interval, width), false, Some(factory));
        node.mount.handle.send_command(Command::MountStrategy(Box::new(MountSpec {
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval: vike_marketdata::test_support::bar_interval(interval),
            account: None,
            controller_id: Some("runtime_close".into()),
            file: Some("trend/closes.rhai".into()),
            name: None,
            rhai: None,
            params: vike_model::params::Params::new(),
            order_client_id_code: None,
        })));
        let mounted = || {
            node.mount.handle.snapshot().mounts.iter().any(|m| m.mount_id.name() == "runtime_close")
        };
        assert!(
            wait_until(Duration::from_secs(10), mounted),
            "{interval}: never mounted: {:?}",
            node.mount.handle.snapshot().recent_events
        );
        node.noon_bar();
        assert_eq!(
            node.fills(1).iter().map(price_at).collect::<Vec<_>>(),
            [(101.00, T0 + width)],
            "{interval}: the close, as a boot mount's"
        );
        node.end();
    }
}

/// The sandboxed `.rs` child: a market buy on the 12:00 close.
/// It answers that bar only once the test opens `gate` (or a while passes), so the test can fold a quote of
/// the next bar into the core first: the gap a sandboxed reply always has.
struct BuysAtNoon {
    gate: Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>,
}

impl Strategy<ViewBroker> for BuysAtNoon {
    fn on_bar(&mut self, b: &mut ViewBroker, bar: &Bar) {
        if bar.timestamp == T0 {
            // within the supervisor's hook deadline, or the child is killed as hung
            let _ = self.gate.lock().unwrap().recv_timeout(Duration::from_millis(800));
            b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
        }
    }
}

/// The child half of a sandboxed mount on a thread: the real proxy, supervisor and protocol, no process.
struct ThreadChild;

impl SandboxChild for ThreadChild {
    fn kill(&mut self) {}
    fn wait(&mut self) -> ChildExit {
        ChildExit::Said("a test thread".to_string())
    }
}

/// A `.rs` strategy file's mount as the tradehub opens one, its child [`serve`] on a thread over two pipes.
fn sandboxed(interval: &str) -> (StrategySandboxed, RemoteHandle, std::sync::mpsc::Sender<()>) {
    let (open, gate) = std::sync::mpsc::channel();
    let gate = Arc::new(std::sync::Mutex::new(gate));
    let (proxy, remote) = sandboxed_of(interval, move || BuysAtNoon { gate: Arc::clone(&gate) });
    (proxy, remote, open)
}

/// [`sandboxed`] of the child strategy `make` builds at each start.
fn sandboxed_of<S: Strategy<ViewBroker> + 'static>(
    interval: &str,
    make: impl Fn() -> S + Send + Sync + 'static,
) -> (StrategySandboxed, RemoteHandle) {
    let make = Arc::new(make);
    let launcher: Launcher = Box::new(move || {
        let (child_in, to_child) = std::io::pipe()?;
        let (from_child, child_out) = std::io::pipe()?;
        let make = Arc::clone(&make);
        std::thread::spawn(move || {
            let _ = serve(child_in, child_out, BUILD, None, |_| Ok((make(), None)));
        });
        Ok(Launched {
            child: Box::new(ThreadChild),
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: None,
            ring: None,
        })
    });
    let spec = RemoteSpec {
        file: "trend/buys_at_noon.rs".into(),
        sha256: "00".into(),
        params: String::new(),
        facts: vike_model::params::MountFacts {
            symbol: Some(vike_marketdata::Symbol::new(SYMBOL)),
            venue: Some(VENUE),
            interval: Some(vike_marketdata::test_support::bar_interval(interval)),
            ..Default::default()
        },
        controller_id: None,
        build: BUILD.into(),
        held_reply_max_age: std::time::Duration::from_millis(
            vike_core::MOMENT_TIMEOUT_DEFAULT_MS.unsigned_abs(),
        ),
    };
    StrategySandboxed::open(spec, launcher).expect("the sandboxed strategy opens")
}

/// A strategy that buys on the first bar it is stepped on.
struct BuysOnItsFirstBar(bool);

impl Strategy<LiveBroker<'_>> for BuysOnItsFirstBar {
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
        }
    }
}

/// The two bar stamps a close fill meets end to end (review FIX, finding 3): a venue candle through the
/// node's `CoreLaneSink` is stamped at its window's START (the examples above), and a bar the tick
/// synthesizer folds from quotes (`TickSink`: the cTrader and Polymarket mounts) at its END. The close
/// fill lands at the bar's end on both: here the [12:00, 12:01) window, stamped 12:01, fills at 12:01
/// (13:00 on 1h), not a bar later.
#[test]
fn a_close_fill_on_a_synthesized_bar_is_stamped_at_the_bars_end() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let (_halt_root, halt) = common::no_halt(HALT_ROOT_PREFIX);
        let mut spec = MountPlacement::new(VENUE, SYMBOL, 1_000_000.0, 0.01);
        (spec.interval, spec.fill_at_close) =
            (vike_marketdata::test_support::bar_interval(interval), true);
        assert_eq!(
            spec.interval.step_ms(),
            Some(width),
            "the mount's window is its interval's width"
        );
        let mount = build_paper_strategy_core_with(
            vike_tradehub_core::MountBuild {
                strategy: Box::new(BuysOnItsFirstBar(false)).into(),
                spec: spec.clone(),
            },
            StrategyCorePaperConfig { halt, ..Default::default() },
        );
        let sink = vike_tradehub_core::TickSink::new(&mount.handle, VENUE, SYMBOL, spec.interval);
        let quote = |at: i64, ask: f64| {
            let q = TickQuote {
                timestamp: at,
                local_timestamp: 0,
                bid: ask - SPREAD,
                ask,
                bid_size: 10.0,
                ask_size: 10.0,
                symbol: SYMBOL.into(),
            };
            sink.quote(InstrumentKey::new(VENUE, SYMBOL), q);
        };
        quote(T0 + 100, 100.00);
        quote(T0 + width / 2, 100.60);
        quote(T0 + width - 100, 101.00);
        // the next window's first quote closes [12:00, 12:01), stamped 12:01, and the strategy buys on it
        quote(T0 + width + 300, 101.20);
        let fills = || mount.fills.lock().unwrap().clone();
        assert!(wait_until(Duration::from_secs(10), || !fills().is_empty()), "{interval}: no fill");
        assert_eq!(
            fills().iter().map(price_at).collect::<Vec<_>>(),
            [(101.00, T0 + width)],
            "{interval}: the window's close, at its end"
        );
        let cell = mount.handle.snapshot_cell();
        mount.handle.shutdown_and_join();
        assert!(cell.load_full().fault.is_none(), "{interval}: the core faulted");
    }
}

/// A `.rs` file runs in a sandboxed process, so its bar order reaches the core LATER, in the reply to that
/// bar (`vike_execution::MountReply::on_bar`), and a quote of the next bar can come first: here the ask
/// 101.20, 920 ms into it. Its file declaring `fill = "close"`, the order still fills at the 12:00 close,
/// 101.00, at the bar's end, never at that quote (review FIX, finding 2).
#[test]
fn a_sandboxed_close_files_bar_order_fills_at_that_bars_close_past_a_later_quote() {
    vike_log::test_init();
    for (interval, width) in WIDTHS {
        let (proxy, remote, open) = sandboxed(interval);
        let node =
            Node::with(StrategyHosted::Sandboxed(proxy), None, (interval, width), true, None);
        remote.attach(node.mount.handle.event_sender());
        node.noon_bar();
        // the core folded the 12:00 bar (the child now waits at the gate), then a quote of the next bar
        let key = series(interval);
        let closed = || {
            let s = node.mount.handle.snapshot();
            s.bars.get(&key).is_some_and(|b| b.closed.iter().any(|bar| bar.timestamp == T0))
        };
        assert!(wait_until(Duration::from_secs(10), closed), "{interval}: the bar never folded");
        node.quote(T0 + width + 920, 101.20);
        open.send(()).expect("the child waits at its gate");
        assert_eq!(
            node.fills(1).iter().map(price_at).collect::<Vec<_>>(),
            [(101.00, T0 + width)],
            "{interval}: the close, not the later quote"
        );
        node.end();
        drop(remote);
    }
}

/// The child of [`a_sandboxed_mounts_ids_and_the_cores_never_meet_across_a_held_reply`]: on the 12:00 close a rebalance
/// of a sliver of its equity into its own symbol and a buy resting far under the market, then a market buy on each
/// later close; every id its broker answered recorded, and every fill it heard (a fill names its order's id and its
/// rebalance's only as the mount hears it: the paper book's own capture names neither).
///
/// The first buy is a limit at 50, never a market one, and why is proven, not guessed: the rebalance's accept cancels
/// the mount's working opening orders on its legs (wave 0, `vike_execution::rebalance`'s module doc). A market buy
/// placed beside the rebalance is cancelled unfilled (`Canceled { cause: User }`) when the accept finds it working, and
/// fills at the first quote when it does not. That race made the fills `[3, 4]` in 4 of 130 lane runs of the market
/// variant (the child heard the cancel each time, and the paper book held exactly the child's and buy 4's fills: no
/// order vanished, no id moved). The buy at 50 is working at the accept on EVERY run, so wave 0 cancels it every time:
/// a certain cancel, which is why the race is gone.
#[derive(Clone, Default)]
struct RebalancesThenBuys {
    minted: Arc<Mutex<Vec<OrderStrategyId>>>,
    filled: Arc<Mutex<Vec<Fill>>>,
}

impl Strategy<ViewBroker> for RebalancesThenBuys {
    fn on_fill(&mut self, _b: &mut ViewBroker, fill: &Fill) {
        self.filled.lock().unwrap().push(fill.clone());
    }

    fn on_bar(&mut self, b: &mut ViewBroker, bar: &Bar) {
        let mut ids = self.minted.lock().unwrap();
        if bar.timestamp == T0 {
            ids.push(b.rebalance(
                "sliver",
                &[(SymbolId::OWN, 0.0005)],
                RebalanceOptions::default(),
            ));
            let rests = OrderPlacement::Limit { price: 50.0 };
            ids.push(b.place(SymbolId::OWN, "", 1, 1.0, rests, false));
        } else if bar.timestamp > T0 {
            ids.push(b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false));
        }
    }
}

/// **A sandboxed mount's ids and the core's own never meet: a real supervisor on a real paper core** (decision 0313 as
/// amended 2026-12-21, `vike_core::MintGate`). The 12:00 close's reply (a rebalance, 1, and a resting buy, 2) comes
/// before the host attached the core's lane, so it is held with the mount's gate shut. Once the lane comes it is
/// applied, and the core mints the rebalance's child (3) above the reply's ids IN that apply: the test's own turn,
/// taken while the reply was held, was refused, so the open owes the core its turn (`vike_core::MintGate::open`). The
/// child's id stays on the gate as the core's last, and the next close's buy is minted above it (4). No reply is
/// refused, the child's ids are its own, and each fill names its own order's id.
#[test]
fn a_sandboxed_mounts_ids_and_the_cores_never_meet_across_a_held_reply() {
    vike_log::test_init();
    let (interval, width) = WIDTHS[0];
    let child = RebalancesThenBuys::default();
    let (minted, heard) = (Arc::clone(&child.minted), Arc::clone(&child.filled));
    let (proxy, remote) = sandboxed_of(interval, move || child.clone());
    let gate = remote.mint_gate();
    let node = Node::with(StrategyHosted::Sandboxed(proxy), None, (interval, width), false, None);
    node.sink.close_bar(series(interval), Bar::ohlcv(T0, 99.95, 100.95, 99.95, 100.95, 1.0));
    let answered = || minted.lock().unwrap().len() == 2;
    assert!(wait_until(Duration::from_secs(10), answered), "the child never heard the 12:00 close");
    // its reply reaches the supervisor with no lane to hand it to: held, the event still in flight
    std::thread::sleep(Duration::from_millis(200));
    assert!(gate.turn().is_none(), "the gate stays shut while the reply is held");
    remote.attach(node.mount.handle.event_sender());
    // quotes 10 ms apart from `from`, inside the bar it opens, until `done` holds of the fills the mount heard
    let quoted = |from: i64, done: &dyn Fn(&[Fill]) -> bool| {
        let at = std::cell::Cell::new(from);
        wait_until(Duration::from_secs(10), || {
            at.set(at.get() + 10);
            node.quote(at.get(), 101.0);
            done(&heard.lock().unwrap())
        })
    };
    let said = || {
        let events = node.mount.handle.snapshot().recent_events.clone();
        let (ids, fills) = (minted.lock().unwrap().clone(), heard.lock().unwrap().clone());
        format!("minted {ids:?}, heard {fills:?}, {events:?}, {:?}", remote.last_reason())
    };
    let of = OrderStrategyId::new;
    let rebalanced = |fills: &[Fill]| fills.iter().any(|f| f.rebalance_strategy_id == of(1));
    assert!(quoted(T0 + width, &rebalanced), "the rebalance's child never filled: {}", said());
    assert_eq!(gate.core_last(), of(3), "the core minted its child above the reply's ids");
    node.sink.close_bar(series(interval), Bar::ohlcv(T0 + width, 101.0, 101.0, 101.0, 101.0, 1.0));
    let next = |fills: &[Fill]| fills.iter().any(|f| f.order_strategy_id == of(4));
    assert!(quoted(T0 + 2 * width, &next), "the next close's buy never filled: {}", said());
    // the id law before the fills: no reply refused, then the ids the child minted
    assert_eq!(remote.crashes(), 0, "no reply refused: {}", said());
    let ids: Vec<u64> = minted.lock().unwrap().iter().copied().map(OrderStrategyId::get).collect();
    assert_eq!(
        ids,
        [1, 2, 4],
        "the child's ids: the rebalance, its resting buy, the next buy above the core's child: {}",
        said()
    );
    let ids_of = |fills: &[Fill]| -> Vec<u64> {
        fills.iter().filter_map(|f| f.order_strategy_id).map(OrderStrategyId::get).collect()
    };
    let mut filled = ids_of(&heard.lock().unwrap());
    filled.sort_unstable();
    filled.dedup();
    assert_eq!(filled, [3, 4], "the child and the next buy, each under its own id: {}", said());
    node.end();
}
