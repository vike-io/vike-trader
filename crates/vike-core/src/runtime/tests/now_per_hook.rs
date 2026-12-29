//! **What `OrderBroker::now` answers in EVERY hook of a live mount** (ruled 2026-11-30): the bar's CLOSE in
//! `on_bar` and `on_bar_step`, where a bar step decides (`LiveBroker::now`), and the hook's own time (the lent
//! broker's `now` field, the drain's clock) in every other hook. [`Hook`] names every hook of `vike_model::Strategy`
//! in exhaustive matches, and [`the_hook_list_is_the_strategy_traits`] reads the trait, so a new hook fails here
//! until it is named; the simulator's twin is `crates/vike-simulator/tests/laws/now_per_hook.rs`.

use std::sync::{Arc, Mutex};
use vike_order_sessions::OrderSessions;

use vike_execution::ParamsUpdate;
use vike_execution::testing::RecordingClient;
use vike_marketdata::{L2Book, TickQuote, TickTrade};
use vike_model::events::{FillEvent, OrderAccepted, OrderSubmitted, TradeId};
use vike_model::{
    BarStep, FeedStatus, Fill, FlowToxicity, OrderBroker, OrderEvent, OrderPlacement,
    StrategyParams, TickMark, TradingStatus, Venue,
};

use super::*;
use crate::runtime::test_support::core_with;
use vike_model::SymbolId;

/// Every hook of `vike_model::Strategy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Hook {
    Start,
    Bar,
    BarStep,
    QuoteTick,
    TradeTick,
    OrderBook,
    Fill,
    FeedStatus,
    TradingStatus,
    Mark,
    ReferenceQuote,
    Flow,
    OrderEvent,
    OrderResized,
    ParamsUpdated,
    Stop,
}

impl Hook {
    const ALL: [Hook; 16] = [
        Hook::Start,
        Hook::Bar,
        Hook::BarStep,
        Hook::QuoteTick,
        Hook::TradeTick,
        Hook::OrderBook,
        Hook::Fill,
        Hook::FeedStatus,
        Hook::TradingStatus,
        Hook::Mark,
        Hook::ReferenceQuote,
        Hook::Flow,
        Hook::OrderEvent,
        Hook::OrderResized,
        Hook::ParamsUpdated,
        Hook::Stop,
    ];

    /// The trait method's name.
    fn name(self) -> &'static str {
        match self {
            Hook::Start => "on_start",
            Hook::Bar => "on_bar",
            Hook::BarStep => "on_bar_step",
            Hook::QuoteTick => "on_tick_quote",
            Hook::TradeTick => "on_tick_trade",
            Hook::OrderBook => "on_l2_book",
            Hook::Fill => "on_fill",
            Hook::FeedStatus => "on_feed_status",
            Hook::TradingStatus => "on_trading_status",
            Hook::Mark => "on_tick_mark",
            Hook::ReferenceQuote => "on_tick_quote_reference",
            Hook::Flow => "on_flow_toxicity",
            Hook::OrderEvent => "on_order_event",
            Hook::OrderResized => "on_order_resized",
            Hook::ParamsUpdated => "on_strategy_params",
            Hook::Stop => "on_stop",
        }
    }

    /// Whether the hook is a bar step's DECISION, where `now()` answers the bar's close; every other hook reads its
    /// own time. No `_` arm: a new hook is decided here.
    fn decides(self) -> bool {
        match self {
            Hook::Bar | Hook::BarStep => true,
            Hook::Start
            | Hook::QuoteTick
            | Hook::TradeTick
            | Hook::OrderBook
            | Hook::Fill
            | Hook::FeedStatus
            | Hook::TradingStatus
            | Hook::Mark
            | Hook::ReferenceQuote
            | Hook::Flow
            | Hook::OrderEvent
            | Hook::OrderResized
            | Hook::ParamsUpdated
            | Hook::Stop => false,
        }
    }
}

/// The mount's bar length (`1h`).
const H: i64 = 3_600_000;

/// One hook call: the hook, what `now()` answered, what the rule says it answers.
type Heard = (Hook, i64, i64);

/// Notes every hook against the rule, and sends one tagged market order at its first bar.
struct Probe {
    heard: Arc<Mutex<Vec<Heard>>>,
    placed: bool,
}

impl Probe {
    /// `hook` heard over `b`: a decision on the bar opened at `open` closes one bar length later; any other hook
    /// reads the lent broker's own clock.
    fn note(&self, hook: Hook, b: &LiveBroker, open: i64) {
        let rule =
            if hook.decides() { vike_marketdata::interval::bar_close(open, H) } else { b.now };
        self.heard.lock().unwrap().push((hook, OrderBroker::now(b), rule));
    }
}

impl Strategy<LiveBroker<'_>> for Probe {
    fn hears_bar_steps(&self) -> bool {
        true
    }
    fn on_start(&mut self, b: &mut LiveBroker) {
        self.note(Hook::Start, b, b.now);
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        self.note(Hook::Bar, b, bar.timestamp);
        if !std::mem::replace(&mut self.placed, true) {
            b.place(SymbolId::OWN, "t", 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_bar_step(&mut self, b: &mut LiveBroker, step: &BarStep<'_>) {
        self.note(Hook::BarStep, b, step.timestamp);
    }
    fn on_tick_quote(&mut self, b: &mut LiveBroker, _q: &TickQuote) {
        self.note(Hook::QuoteTick, b, b.now);
    }
    fn on_tick_trade(&mut self, b: &mut LiveBroker, _t: &TickTrade) {
        self.note(Hook::TradeTick, b, b.now);
    }
    fn on_l2_book(&mut self, b: &mut LiveBroker, _book: &L2Book) {
        self.note(Hook::OrderBook, b, b.now);
    }
    fn on_fill(&mut self, b: &mut LiveBroker, _fill: &Fill) {
        self.note(Hook::Fill, b, b.now);
    }
    fn on_feed_status(&mut self, b: &mut LiveBroker, _status: FeedStatus) {
        self.note(Hook::FeedStatus, b, b.now);
    }
    fn on_trading_status(&mut self, b: &mut LiveBroker, _status: &TradingStatus) {
        self.note(Hook::TradingStatus, b, b.now);
    }
    fn on_tick_mark(&mut self, b: &mut LiveBroker, _mark: &TickMark) {
        self.note(Hook::Mark, b, b.now);
    }
    fn on_tick_quote_reference(&mut self, b: &mut LiveBroker, _venue: Venue, _q: &TickQuote) {
        self.note(Hook::ReferenceQuote, b, b.now);
    }
    fn on_flow_toxicity(&mut self, b: &mut LiveBroker, _flow: FlowToxicity) {
        self.note(Hook::Flow, b, b.now);
    }
    fn on_order_event(&mut self, b: &mut LiveBroker, _event: &OrderEvent) {
        self.note(Hook::OrderEvent, b, b.now);
    }
    fn on_order_resized(
        &mut self,
        b: &mut LiveBroker,
        _order: vike_model::OrderStrategyId,
        _asked: f64,
        _sent: f64,
    ) {
        self.note(Hook::OrderResized, b, b.now);
    }
    fn on_strategy_params(&mut self, b: &mut LiveBroker, _params: &StrategyParams) {
        self.note(Hook::ParamsUpdated, b, b.now);
    }
    fn on_stop(&mut self, b: &mut LiveBroker) {
        self.note(Hook::Stop, b, b.now);
    }
}

/// A core whose one mount is a [`Probe`] on `(sim, BTCUSDT, 1h)`, with `legs` and `underlying` (the reference and
/// the mark lanes).
fn probe_core(
    heard: &Arc<Mutex<Vec<Heard>>>,
    legs: Vec<MountLeg>,
    underlying: Option<&str>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            symbols: legs,
            controller_id: Some("probe".to_string()),
            underlying_symbol: underlying.map(str::to_string),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: "1h".into(),
            strategy: Box::new(Probe { heard: Arc::clone(heard), placed: false }).into(),
        }),
        clock: Box::new(|| 5_000_i64),
        ..CoreConfig::default()
    });
    // what `spawn_core` arms for a core with a mount, so a fill reaches its strategy
    core.hot.engine.collect_applied_fills = true;
    core
}

/// **Every hook a live mount hears answers `now()` by the rule**: its bar's close in `on_bar` and `on_bar_step`,
/// its own time in every other, and every hook of the trait is heard.
#[test]
fn every_live_hook_answers_now_by_the_rule() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut core = probe_core(&heard, Vec::new(), None);
    // the bar step: start, status, the bar and its step; the bar's order goes to the venue
    let bar = Bar::ohlcv(0, 100.0, 100.0, 100.0, 100.0, 1.0);
    core.dispatch(Ingest::BarClose(BarUpdate {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1h"),
        bar,
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
    let sent =
        core.hot.engine.client.submissions.first().expect("the bar's order was sent").clone();
    // the venue takes it and acknowledges it (an order event; `RecordingClient` emits neither itself), then fills it
    // whole
    let id = || sent.order_client_id;
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: id(), timestamp: 3_000 }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: id(),
            venue_order_id: None,
            timestamp: 4_000,
        }),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    let fill = FillEvent {
        trade_id: TradeId::prefixed(
            "t-",
            format_args!("{}", vike_order_sessions::test_support::name(sent.order_client_id)),
        ),
        order_client_id: sent.order_client_id,
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: sent.side,
        last_qty: sent.qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 4_500,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
    core.dispatch_applied_fills();
    // the lanes beside the market
    core.hot.engine.now_ms = 6_000;
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    core.drive_strategy_flow(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 1 },
    );
    core.drive_strategy_params(&ParamsUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1h"),
        mount_id: Some("probe".into()),
        params: StrategyParams::Xemm(vike_model::XemmParams::default()),
    });
    // an account rule's cut, told at the drain-loop boundary's status tell (`broker_drain.rs`'s `tell_resizes`)
    core.cold.resizes_due.push(crate::runtime::core_thread::ResizeDue {
        slot: 0,
        mount: core.hot.mount_ids.slot(0),
        order: vike_model::OrderStrategyId::new(1).expect("an id"),
        asked: 2.0,
        sent: 1.0,
    });
    core.rare |= RARE_STATUS_TELL;
    core.drive_strategy_trading_status();
    let q = TickQuote {
        timestamp: 8_000,
        local_timestamp: 8_000,
        bid: 99.9,
        ask: 100.1,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    core.drive_strategy_tick_named("sim", "BTCUSDT", 99.9, 100.1, 8_000, |s, ctx| {
        s.on_tick_quote(ctx, &q)
    });
    let t = TickTrade {
        timestamp: 8_500,
        local_timestamp: 8_500,
        price: 100.0,
        size: 1.0,
        is_buyer_maker: false,
        symbol: "BTCUSDT".into(),
    };
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 8_500, |s, ctx| {
        s.on_tick_trade(ctx, &t)
    });
    let book = L2Book::new(0.1);
    core.drive_strategy_tick_named("sim", "BTCUSDT", 99.9, 100.1, 9_000, |s, ctx| {
        s.on_l2_book(ctx, &book)
    });
    core.drive_strategy_lifecycle(0, false, 9_500);
    // the mark and reference lanes: a mount that watches an underlying and declares a leg on another venue
    let mut lanes =
        probe_core(&heard, vec![MountLeg::at("BTC-USDT-SWAP", Venue::Okx)], Some("SPOT"));
    lanes.hot.engine.now_ms = 6_000;
    lanes.drive_strategy_mark(Venue::Sim, vike_marketdata::Symbol::from("SPOT"), 7.5, 6_000);
    let okx = vike_marketdata::Symbol::from("BTC-USDT-SWAP");
    let reference = lanes.tick_row(lanes.hot.tick_row_last, Venue::Okx, okx);
    lanes.drive_strategy_reference_quote(reference, 99.0, 101.0, 1.0, 1.0, 7_000);

    let heard = heard.lock().unwrap().clone();
    for &(hook, now, rule) in &heard {
        assert_eq!(
            now,
            rule,
            "{} answered now() = {now}, the rule says {rule}: {heard:?}",
            hook.name()
        );
    }
    assert!(
        heard.iter().any(|&(h, now, _)| h == Hook::Bar && now == H),
        "the bar opened at 0 decided at its close: {heard:?}"
    );
    let mut missed: Vec<&str> = Hook::ALL
        .iter()
        .filter(|h| !heard.iter().any(|(x, _, _)| x == *h))
        .map(|h| h.name())
        .collect();
    missed.sort_unstable();
    assert!(missed.is_empty(), "every hook is heard live, these were not: {missed:?}");
}

/// **[`Hook`] is the trait's hook list**: every `fn on_*` of `vike_model::Strategy`, read from its source, and no
/// other, so a hook added to the trait fails here until the rule above names it.
#[test]
fn the_hook_list_is_the_strategy_traits() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../vike-model/src/strategy/mod.rs");
    let text = std::fs::read_to_string(path).expect("vike-model's strategy module");
    let start = text.find("pub trait Strategy<B: OrderBroker> {").expect("the Strategy trait");
    let body = &text[start..];
    let body = &body[..body.find("\n}\n").expect("the trait's end")];
    let mut in_trait: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("fn "))
        .filter_map(|l| l.split('(').next())
        .filter(|name| name.starts_with("on_"))
        .collect();
    in_trait.sort_unstable();
    let mut named: Vec<&str> = Hook::ALL.iter().map(|h| h.name()).collect();
    named.sort_unstable();
    assert_eq!(in_trait, named, "the hooks of `vike_model::Strategy` and `Hook`");
}
