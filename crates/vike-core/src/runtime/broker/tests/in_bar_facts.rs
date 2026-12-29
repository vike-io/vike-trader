//! **A book that asks hears an order's in-bar facts before its submit** (`ExecutionClient::wants_in_bar_facts`,
//! `ExecutionClient::in_bar_facts`, `vike_model::InBarOrderFacts`). White-box over a `RecordingClient` engine on
//! `(sim, BTCUSDT)`, driven through the real `Ingest::BarClose` arm and the venue's answer folded and delivered
//! (`dispatch_applied_fills`).
//!
//! What each test pins:
//!
//! * an exit leg (`OrderBroker::place_exit_leg`) tells its book the exit it belongs to (its mount and its FIRST
//!   leg's id, the id of the leg itself when it joins none) right before that leg's own submit, leg by leg;
//! * an order a fill's hook placed carries that fill's price (`InBarOrderFacts::delivered_at`); one a bar placed
//!   carries no facts at all;
//! * an order the `Filled` end of an order placed carries that order's own fill's price, heard in the fill's own
//!   delivery or in a later message (the order-ends lane), and never another order's;
//! * a leg routed to another account's book that asks tells that book its facts, and the mount's own book none;
//! * a book that asks for none hears none, and is sent the very requests a book that asks is sent; the core asks a
//!   book whether it wants them where its engines are made, never per order;
//! * the strategy wrapper (`runtime/cold/in_bar_facts.rs`'s `StrategyInBarFacts`) forwards every method of
//!   `vike_model::Strategy`, read from both sources.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use vike_order_sessions::OrderSessions;

use super::*;
use vike_execution::testing::RecordingClient;
use vike_model::events::{
    FillEvent, OrderAccepted, OrderFilled, OrderSubmitted, PositionSide, TradeId,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    Fill, InBarExit, InBarOrderFacts, OrderBroker, OrderPlacement, OrderRequest, OrderStrategyId,
    SymbolId, Venue,
};

use crate::runtime::test_support::{core_of, sim_engine_with};

type Core = CoreThread<RecordingClient<OrderSessions>>;
/// What the strategy does on its first bar, or on each fill.
type Verbs = fn(&mut LiveBroker);
/// A scenario run against a book that asks for the facts (`true`) or not.
type Scenario = fn(bool) -> Core;

/// Runs `on_bar` on its first bar, `on_fill` on every fill it hears and `on_end` on every `Filled` end.
struct Placer {
    bars: usize,
    on_bar: Verbs,
    on_fill: Verbs,
    on_end: Verbs,
}

impl Strategy<LiveBroker<'_>> for Placer {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &vike_marketdata::Bar) {
        self.bars += 1;
        if self.bars == 1 {
            (self.on_bar)(broker);
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, _fill: &Fill) {
        (self.on_fill)(broker);
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if event.kind == vike_model::OrderEventKind::Filled {
            (self.on_end)(broker);
        }
    }
}

/// Places nothing.
fn idle(_: &mut LiveBroker) {}

/// A market buy of 1.
fn buy(b: &mut LiveBroker) {
    OrderBroker::place(b, SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
}

/// A sell limit of 1 at 105.
fn sell(b: &mut LiveBroker) {
    OrderBroker::place(
        b,
        SymbolId::OWN,
        "",
        -1,
        1.0,
        OrderPlacement::Limit { price: 105.0 },
        false,
    );
}

/// The id `n`: the n-th order a mount places (decision 0313).
fn sid(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

/// A core whose one engine's book answers `wants`, with one [`Placer`] mount on `(sim, BTCUSDT, 1m)`.
fn core(wants: bool, on_bar: Verbs, on_fill: Verbs, on_end: Verbs) -> Core {
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("facts".to_string()),
        underlying_symbol: None,
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(Placer { bars: 0, on_bar, on_fill, on_end }).into(),
    };
    let client = RecordingClient::<OrderSessions> {
        wants_in_bar_facts: wants,
        ..RecordingClient::<OrderSessions>::default()
    };
    // A fixed clock at the bar's close: a bar step's orders are born at the core's clock, so two runs compare equal.
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        clock: Box::new(|| 120_000),
        ..CoreConfig::default()
    };
    let mut c = core_of(sim_engine_with(client), Vec::new(), config);
    // What `spawn_core` turns on for a mounted primary, which `core_of` does not.
    c.hot.engine.collect_applied_fills = true;
    c
}

/// One closed 1m bar at 100 opened at `open`, through the real `Ingest::BarClose` arm.
fn bar(c: &mut Core, open: i64) {
    c.dispatch(Ingest::BarClose(vike_execution::BarUpdate {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        bar: vike_marketdata::Bar::ohlcv(open, 100.0, 100.0, 100.0, 100.0, 1.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
}

/// Trade `trade` of order `order`: a buy of 1, whole, at `price`.
fn fill_of(order: OrderIdKey, price: f64, trade: &str) -> FillEvent {
    FillEvent {
        trade_id: TradeId::prefixed("t-", trade),
        order_client_id: order,
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: price,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 120_000,
        mark_price: Some(price),
        position_side: PositionSide::Both,
    }
}

/// The wrap (`OrderFilled`) of trade `trade`, which ends order `order`.
fn wrap_of(order: OrderIdKey, price: f64, trade: &str) -> Event {
    Event::OrderFilled(OrderFilled {
        order_client_id: order,
        fill: fill_of(order, price, trade),
        timestamp: 120_000,
    })
}

/// Order `order` accepted and filled whole at `price` by trade `trade`, folded in one message and delivered; with its
/// wrap in that message when `ends` (the order ends with its fill), without it otherwise (it ends in a later one).
fn filled(c: &mut Core, order: OrderIdKey, price: f64, trade: &str, ends: bool) {
    let mut events = vec![
        Event::OrderSubmitted(OrderSubmitted { order_client_id: order, timestamp: 120_000 }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: order,
            venue_order_id: Some(format!("v-{trade}").into()),
            timestamp: 120_000,
        }),
        Event::Fill(fill_of(order, price, trade)),
    ];
    if ends {
        events.push(wrap_of(order, price, trade));
    }
    for event in events {
        c.dispatch(Ingest::Event(event));
    }
    c.dispatch_applied_fills();
}

/// The wrap of trade `trade` alone, a message after its fill: order `order`'s `Filled` end is delivered on the
/// order-ends lane, apart from the fill.
fn ended(c: &mut Core, order: OrderIdKey, price: f64, trade: &str) {
    c.dispatch(Ingest::Event(wrap_of(order, price, trade)));
    c.dispatch_applied_fills();
}

/// The id of the `n`-th order the core sent (from 0).
fn sent_id(c: &Core, n: usize) -> OrderIdKey {
    c.hot.engine.client.submissions[n].order_client_id
}

/// On bar 1 a stop at 95 (a new exit), then a limit at 110 joining it: an exit's two legs.
fn exit_legs(wants: bool) -> Core {
    let mut c = core(
        wants,
        |b| {
            let stop = OrderPlacement::Stop { trigger: 95.0 };
            let a = OrderBroker::place_exit_leg(b, SymbolId::OWN, None, "", -1, 1.0, stop);
            let limit = OrderPlacement::Limit { price: 110.0 };
            OrderBroker::place_exit_leg(b, SymbolId::OWN, Some(a), "", -1, 1.0, limit);
        },
        idle,
        idle,
    );
    bar(&mut c, 60_000);
    c
}

/// On bar 1 a market buy of 1, filled at 100; the fill's hook places a sell limit at 105.
fn fill_hook(wants: bool) -> Core {
    let mut c = core(wants, buy, sell, idle);
    bar(&mut c, 60_000);
    let bought = sent_id(&c, 0);
    filled(&mut c, bought, 100.0, "a", true);
    c
}

/// On bar 1 two market buys, A and B. A's fill at 100 is heard alone, then (when `between`) B's at 90, and then A's
/// wrap ends it in a later message: the order-ends lane. That end's hook places a sell limit at 105.
fn later_end(wants: bool, between: bool) -> Core {
    let mut c = core(
        wants,
        |b| {
            buy(b);
            buy(b);
        },
        idle,
        sell,
    );
    bar(&mut c, 60_000);
    let (a, b) = (sent_id(&c, 0), sent_id(&c, 1));
    filled(&mut c, a, 100.0, "a", false);
    if between {
        filled(&mut c, b, 90.0, "b", false);
    }
    ended(&mut c, a, 100.0, "a");
    c
}

/// What the book was sent, each request's order client id aside (each core mints its own).
fn sent(c: &Core) -> Vec<OrderRequest> {
    let id = vike_order_sessions::test_support::key("c");
    c.hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| OrderRequest { order_client_id: id, ..r.clone() })
        .collect()
}

#[test]
fn an_exit_leg_tells_its_book_its_exit_before_the_submit() {
    let c = exit_legs(true);
    let subs = &c.hot.engine.client.submissions;
    let shapes: Vec<_> = subs.iter().map(|r| (r.trigger_price, r.price, r.reduce_only)).collect();
    assert_eq!(
        shapes,
        vec![(Some(95.0), None, true), (None, Some(110.0), true)],
        "both legs were sent, reduce-only, the stop first"
    );
    let exit =
        InBarOrderFacts { exit: Some(InBarExit { mount: 0, first: sid(1) }), delivered_at: None };
    let btc = vike_marketdata::Symbol::new("BTCUSDT");
    assert_eq!(
        c.hot.engine.client.in_bar_facts,
        vec![(0, btc, subs[0].order_client_id, exit), (1, btc, subs[1].order_client_id, exit)],
        "each leg's facts come right before its own submit, both naming the exit by mount 0 and its first leg, A"
    );
}

#[test]
fn a_fill_hook_order_carries_the_fill_price() {
    let c = fill_hook(true);
    let subs = &c.hot.engine.client.submissions;
    assert_eq!(subs.len(), 2, "the bar's buy, then the fill hook's sell");
    assert_eq!((subs[1].side, subs[1].price), (-1, Some(105.0)));
    let at = InBarOrderFacts { exit: None, delivered_at: Some(100.0) };
    let btc = vike_marketdata::Symbol::new("BTCUSDT");
    assert_eq!(
        c.hot.engine.client.in_bar_facts,
        vec![(1, btc, subs[1].order_client_id, at)],
        "the hook's sell carries the fill's price before its submit; the bar's buy carries no facts"
    );
}

#[test]
fn a_book_that_wants_no_facts_hears_none() {
    let scenarios: [(&str, Scenario); 2] = [("exit legs", exit_legs), ("fill hook", fill_hook)];
    for (scenario, run) in scenarios {
        let (asked, deaf) = (run(true), run(false));
        assert!(
            !asked.hot.engine.client.in_bar_facts.is_empty(),
            "{scenario}: a book that asks hears"
        );
        assert!(
            deaf.hot.engine.client.in_bar_facts.is_empty(),
            "{scenario}: one that asks nothing hears none"
        );
        assert_eq!(sent(&deaf), sent(&asked), "{scenario}: the same requests either way");
    }
}

#[test]
fn an_order_a_later_filled_end_placed_carries_that_orders_fill_price() {
    let c = later_end(true, false);
    let subs = &c.hot.engine.client.submissions;
    assert_eq!(subs.len(), 3, "the bar's two buys, then the end hook's sell");
    assert_eq!((subs[2].side, subs[2].price), (-1, Some(105.0)));
    let at = InBarOrderFacts { exit: None, delivered_at: Some(100.0) };
    let btc = vike_marketdata::Symbol::new("BTCUSDT");
    assert_eq!(
        c.hot.engine.client.in_bar_facts,
        vec![(2, btc, subs[2].order_client_id, at)],
        "the sell A's end placed carries A's fill's price, though the end came a message after the fill"
    );
}

#[test]
fn an_end_never_carries_another_orders_fill_price() {
    let c = later_end(true, true);
    let subs = &c.hot.engine.client.submissions;
    assert_eq!(subs.len(), 3, "the bar's two buys, then the end hook's sell");
    assert!(
        c.hot.engine.client.in_bar_facts.is_empty(),
        "B's fill at 90 came last, so the sell A's end placed carries no price, never B's: {:?}",
        c.hot.engine.client.in_bar_facts
    );
}

/// The `Filled` end heard in its fill's own delivery (the fill and its wrap in one message): the sell its hook places
/// carries that fill's price.
#[test]
fn an_order_its_fills_own_filled_end_placed_carries_that_fills_price() {
    let mut c = core(true, buy, idle, sell);
    bar(&mut c, 60_000);
    let bought = sent_id(&c, 0);
    filled(&mut c, bought, 100.0, "a", true);
    let subs = &c.hot.engine.client.submissions;
    assert_eq!(subs.len(), 2, "the bar's buy, then the end hook's sell");
    assert_eq!((subs[1].side, subs[1].price), (-1, Some(105.0)));
    let at = InBarOrderFacts { exit: None, delivered_at: Some(100.0) };
    let btc = vike_marketdata::Symbol::new("BTCUSDT");
    assert_eq!(
        c.hot.engine.client.in_bar_facts,
        vec![(1, btc, subs[1].order_client_id, at)],
        "the sell the buy's end placed, in the fill's delivery, carries the fill's price"
    );
}

/// The perp both bybit accounts trade, and the leg that names the second one (decision 0293).
const PERP: &str = "BTCUSDT.P";
const LIVE_LEG: &str = "BTCUSDT.P@bybit/LIVE";

/// Places one exit leg, a reduce-only limit at 110, on its leg [`LIVE_LEG`] on the feed lane.
struct ExitOnLeg;

impl Strategy<LiveBroker<'_>> for ExitOnLeg {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: vike_model::FeedStatus) {
        let leg = OrderBroker::symbol(broker, LIVE_LEG).expect("a declared leg");
        let limit = OrderPlacement::Limit { price: 110.0 };
        OrderBroker::place_exit_leg(broker, leg, None, "", -1, 1.0, limit);
    }
}

/// One bybit engine on [`PERP`] under the routing key `route_key`, its book answering `wants`.
fn bybit(route_key: &str, wants: bool) -> vike_execution::Engine<RecordingClient<OrderSessions>> {
    let client = RecordingClient::<OrderSessions> {
        wants_in_bar_facts: wants,
        ..RecordingClient::<OrderSessions>::default()
    };
    let account = vike_execution::Account::new(
        1_000.0,
        Venue::Bybit,
        None,
        vike_execution::BalanceMode::Delta,
    );
    let risk = vike_risk::RiskGate::new(vike_model::RiskLimits::new());
    let mut e = vike_execution::Engine::new(account, risk, client, Venue::Bybit, PERP);
    e.share_sessions(vike_order_sessions::test_support::table());
    e.route_key = vike_execution::testing::account_key(route_key);
    e.collect_applied_fills = true;
    e
}

/// **A leg routed to another account's book that asks tells that book its facts**: the mount trades bybit `DEMO`,
/// its leg [`LIVE_LEG`] bybit `LIVE`, whose book asks. The leg's exit is told to LIVE right before its submit, and
/// DEMO, the mount's own book, is told nothing, whether it asks or not.
#[test]
fn a_leg_on_another_accounts_asking_book_tells_that_book_alone() {
    for demo_asks in [false, true] {
        let mount = Mount {
            order_client_id_code: None,
            account: Some(vike_model::accounts::account_keys::AccountLabel::Named("DEMO".into())),
            symbols: vec![
                crate::runtime::MountLeg::named(LIVE_LEG, Venue::Bybit)
                    .expect("a leg on another account of the venue"),
            ],
            controller_id: None,
            underlying_symbol: None,
            venue: Venue::Bybit,
            symbol: PERP.into(),
            interval: "1m".into(),
            strategy: Box::new(ExitOnLeg).into(),
        };
        let config =
            CoreConfig { seed_cash: 1_000.0, strategy: Some(mount), ..CoreConfig::default() };
        let demo = bybit("bybit#DEMO", demo_asks);
        let mut c = core_of(demo, vec![(1_000.0, bybit("bybit#LIVE", true))], config);
        assert!(
            c.hot.mounts[0].is_some(),
            "DEMO asks {demo_asks}: the mount runs: {:?}",
            c.hot.recent
        );
        c.drive_strategy_feed_status(
            Venue::Bybit,
            PERP.into(),
            vike_model::FeedStatus::Disconnected,
        );
        let live = &c.engine(1).client;
        assert_eq!(live.submissions.len(), 1, "DEMO asks {demo_asks}: the exit reaches LIVE");
        let exit = InBarOrderFacts {
            exit: Some(InBarExit { mount: 0, first: sid(1) }),
            delivered_at: None,
        };
        let perp = vike_marketdata::Symbol::new(PERP);
        assert_eq!(
            live.in_bar_facts,
            vec![(0, perp, live.submissions[0].order_client_id, exit)],
            "DEMO asks {demo_asks}: LIVE hears the leg's exit right before its submit"
        );
        let own = &c.engine(0).client;
        assert!(
            own.submissions.is_empty() && own.in_bar_facts.is_empty(),
            "DEMO asks {demo_asks}: the mount's own book is sent and told nothing: {:?}",
            own.in_bar_facts
        );
    }
}

/// The core asks a book whether it wants the facts where its engines are made, never per order or per fill.
#[test]
fn a_book_is_asked_where_the_engines_are_made_not_per_order() {
    let mut c = core(true, buy, sell, idle);
    let asked = c.hot.engine.client.wants_in_bar_facts_asked.load(Ordering::Relaxed);
    assert!(asked > 0, "asked where the core was assembled");
    bar(&mut c, 60_000);
    let bought = sent_id(&c, 0);
    filled(&mut c, bought, 100.0, "a", true);
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "a buy and the fill hook's sell");
    assert_eq!(
        c.hot.engine.client.wants_in_bar_facts_asked.load(Ordering::Relaxed),
        asked,
        "two orders and a fill asked it nothing more"
    );
}

/// Every `fn` declared in the brace-balanced block that opens at `header` in `src`: a declaration line only (`fn
/// name(` first on its trimmed line), so neither a doc comment nor a default body's closure counts.
fn fns_in(src: &str, header: &str) -> BTreeSet<String> {
    let at = src.find(header).unwrap_or_else(|| panic!("`{header}` must still be declared"));
    let open = at + src[at..].find('{').expect("the header is followed by its body");
    let mut depth = 0usize;
    let mut end = open;
    for (i, b) in src.bytes().enumerate().skip(open) {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    assert!(end > open, "`{header}`'s body must be brace-balanced");
    let names: BTreeSet<String> = src[open..end]
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("fn "))
        .filter_map(|l| l.split('(').next())
        .filter(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .map(str::to_string)
        .collect();
    assert!(names.len() > 5, "`{header}`: only {names:?} found, which cannot be the whole block");
    names
}

/// **The strategy wrapper forwards every method of `vike_model::Strategy`**, both read from their sources: a method
/// it missed would fall to the trait's default on exactly the mounts whose book asked for the facts (a hook would go
/// unheard, a `hears_*` or `stated_*` answer would change what the core delivers), with no other signal.
#[test]
fn the_strategy_wrapper_forwards_every_strategy_method() {
    let read = |rel: &str| {
        let path = format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
    };
    let declared =
        fns_in(&read("../vike-model/src/strategy/mod.rs"), "pub trait Strategy<B: OrderBroker>");
    let forwarded = fns_in(
        &read("src/runtime/cold/in_bar_facts.rs"),
        "impl<'a> Strategy<LiveBroker<'a>> for StrategyInBarFacts",
    );
    assert_eq!(
        forwarded, declared,
        "`StrategyInBarFacts` must forward every `vike_model::Strategy` method to its inner strategy"
    );
}
