//! The REBALANCE scenarios as data (the specification's §6.2, S1 to S8, the ones a backtest can run, and S9, the
//! owner's ruling of 2026-11-30 on a modify of a child): each one a universe of bars, a run's terms, the strategy's
//! own orders and its rebalances, each at its bar's close, and its modifies, each in a fill's hook. ONE
//! list both engines are run over: `rebalance_law` holds the simulator's children to the pure law
//! (`vike_execution::rebalance`'s `plan` then `fit`) on the book the engine read, and a live parity test drives
//! the core over the same scenarios. Self-contained (it names nothing of another test module), so a test binary
//! of its own may `#[path]`-include it.
//!
//! Every universe is three symbols at flat prices, BTC 60 000, ETH 4 000 and SOL 200, lots 0.0001, 0.0001 and
//! 0.01, one bar a minute, so a plan's close, the next open and the next close are one price and only the
//! times tell the points apart. The book the owner's example starts from (§2.3) is seeded by market buys with
//! no label at bar 0, filled at bar 1's open: 0.1 BTC and 1 ETH out of 10 010 at a 0.1 % taker fee, which
//! leaves 10 000 of equity and no cash.
//!
//! Every order is addressed by the id its placing verb returned (decision 0313): the n-th order the strategy
//! places is id n, a rebalance takes one and each of its children (and each leg its law denies) the next when the
//! law sends it. A label is words for people, compared nowhere.

use std::sync::Arc;

use vike_execution::rebalance::{DEFAULT_CASH_BUFFER, RebalanceBook, RebalanceBookLeg};
use vike_marketdata::{Bar, Symbol};
use vike_model::InBarRules;
use vike_model::{
    Fill, Grid, MarginMode, OrderBroker, OrderEvent, OrderPlacement, OrderStrategyId, RebalanceLeg,
    RebalanceOptions, RebalanceRequest, Strategy, SymbolId, SymbolProperties, TradingStatus,
    TradingStatusCause,
};
use vike_simulator::{Inputs, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

pub(crate) const BTC: &str = "BTC";
pub(crate) const ETH: &str = "ETH";
pub(crate) const SOL: &str = "SOL";
/// The run's venue: the key the properties source is asked under.
const VENUE: &str = "TEST";
/// Bar `i`'s time.
pub(crate) fn ts(i: usize) -> i64 {
    60_000 * (i as i64 + 1)
}

/// The id the run's door answers for `symbol`, one of every scenario's universe.
fn symbol_id(ctx: &OrderBrokerSimulator, symbol: &str) -> SymbolId {
    OrderBroker::symbol(ctx, symbol).expect("a symbol of the run")
}

/// The id `n`.
pub(crate) fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is never zero")
}

/// One symbol of a scenario: its lot and its bars.
pub(crate) struct RebalanceScenarioSymbol {
    pub(crate) name: &'static str,
    pub(crate) lot: f64,
    pub(crate) bars: Vec<Bar>,
}

/// One order of the strategy's own, sent at its bar's close before that bar's rebalances.
#[derive(Clone)]
pub(crate) struct RebalanceScenarioOrder {
    pub(crate) bar: usize,
    pub(crate) symbol: &'static str,
    /// Words for people, read by nothing.
    pub(crate) label: &'static str,
    pub(crate) side: i32,
    pub(crate) qty: f64,
    pub(crate) placement: OrderPlacement,
    pub(crate) reduce_only: bool,
}

/// A modify the strategy sends ONCE, in the hook of the first fill it hears of the order `after_fill_of`: the
/// order `order` resized to `qty`. Both are ids as the run mints them (the module doc).
#[derive(Clone)]
pub(crate) struct RebalanceScenarioModify {
    pub(crate) after_fill_of: OrderStrategyId,
    pub(crate) order: OrderStrategyId,
    pub(crate) qty: f64,
}

/// One scenario: the universe, the run's terms, the strategy's orders and its rebalances.
pub(crate) struct RebalanceScenario {
    pub(crate) name: &'static str,
    pub(crate) symbols: Vec<RebalanceScenarioSymbol>,
    pub(crate) cash: f64,
    /// The taker fee (and the maker one), a fraction of notional.
    pub(crate) taker_commission: f64,
    /// Every symbol on a spot (cash) account; else every one on margin.
    pub(crate) spot: bool,
    /// `InBarRules::fill_at_close`.
    pub(crate) fill_at_close: bool,
    pub(crate) volume_limit: Option<f64>,
    /// The stale-price wait (`StrategyEngineConfig::max_price_staleness_ms`): a bar with no volume is no print.
    pub(crate) max_price_staleness_ms: Option<i64>,
    /// The account is stopped from this time (`TradingStatusCause::AccountStopped`): it sends nothing.
    pub(crate) stopped_from: Option<i64>,
    pub(crate) orders: Vec<RebalanceScenarioOrder>,
    /// Each rebalance at its bar's close, in the order it is sent.
    pub(crate) rebalances: Vec<(usize, RebalanceRequest)>,
    /// The strategy's modifies, each in a fill's hook.
    pub(crate) modifies: Vec<RebalanceScenarioModify>,
}

impl RebalanceScenario {
    /// The bars, one series a symbol.
    pub(crate) fn series(&self) -> Vec<(String, Vec<Bar>)> {
        self.symbols.iter().map(|s| (s.name.to_string(), s.bars.clone())).collect()
    }

    /// The run's terms, on the shared-cash lane with `cash_gate`. The run states its bar length (one minute, as the
    /// harness states it on every bar run), so a fill at a close is stamped at the bar's end, the paper book's and
    /// live's stamp (the owner's ruling of 2026-11-30, S8).
    pub(crate) fn config(&self, cash_gate: bool) -> StrategyEngineConfig {
        let lots: Vec<(String, f64)> =
            self.symbols.iter().map(|s| (s.name.to_string(), s.lot)).collect();
        let properties = move |_venue: &str, symbol: &str, _t: i64| {
            let (_, lot) = lots.iter().find(|(name, _)| name == symbol)?;
            Some(SymbolProperties { step_size: *lot, ..SymbolProperties::default() })
        };
        let names = || self.symbols.iter().map(|s| s.name.to_string()).collect();
        // a stopped account sends nothing, a covered reduce neither
        let stopped = |at: i64| TradingStatus::caused(None, TradingStatusCause::AccountStopped, at);
        StrategyEngineConfig {
            cash: self.cash,
            commission_rate: self.taker_commission,
            taker_commission: Some(self.taker_commission),
            maker_commission: Some(self.taker_commission),
            cash_symbols: if self.spot { names() } else { Vec::new() },
            default_venue: Some(VENUE.to_string()),
            properties: Some(Arc::new(properties)),
            cash_gate,
            in_bar: InBarRules { fill_at_close: self.fill_at_close, ..InBarRules::default() },
            volume_limit: self.volume_limit,
            max_price_staleness_ms: self.max_price_staleness_ms,
            trading_status: self.stopped_from.into_iter().map(stopped).collect(),
            inputs: Inputs { bar_ms: ts(1) - ts(0), series: Vec::new() },
            ..StrategyEngineConfig::default()
        }
    }

    /// The strategy that sends the scenario's orders and rebalances and records what it hears.
    pub(crate) fn strategy(&self) -> RebalanceScenarioStrategy {
        RebalanceScenarioStrategy {
            symbols: self.symbols.iter().map(|s| s.name).collect(),
            spot: self.spot,
            taker_commission: self.taker_commission,
            orders: self.orders.clone(),
            rebalances: self.rebalances.clone(),
            modifies: self.modifies.clone(),
            acted: None,
            heard: RebalanceScenarioHeard::default(),
        }
    }

    /// The scenario run to its end on the per-symbol lane, or the shared-cash one with `cash_gate`.
    pub(crate) fn run(&self, cash_gate: bool) -> StrategyEngine<RebalanceScenarioStrategy> {
        let mut engine =
            StrategyEngine::new(self.series(), self.strategy(), self.config(cash_gate));
        engine.run();
        engine
    }
}

/// A fill as the strategy heard it, with the broker's equity and positions (in symbol order) after it.
#[derive(Debug, Clone)]
pub(crate) struct RebalanceScenarioFill {
    pub(crate) fill: Fill,
    pub(crate) equity: f64,
    pub(crate) positions: Vec<f64>,
}

/// What a scenario's strategy heard and read.
#[derive(Debug, Default)]
pub(crate) struct RebalanceScenarioHeard {
    pub(crate) fills: Vec<RebalanceScenarioFill>,
    pub(crate) events: Vec<OrderEvent>,
    /// The bar index each of `events` was heard at.
    pub(crate) event_bars: Vec<usize>,
    /// What each step's first `on_bar` read: its bar index and the positions in symbol order, so a hook on a release
    /// bar is held to the book it reads in both engines.
    pub(crate) bar_positions: Vec<(usize, Vec<f64>)>,
    /// Each rebalance's book, read off the broker the moment before it was sent.
    pub(crate) plan_books: Vec<RebalanceBook>,
    /// The id each rebalance's send returned, in the order sent.
    pub(crate) rebalances: Vec<OrderStrategyId>,
    /// The id each of the scenario's own orders took: `(its place in RebalanceScenario::orders, id)`.
    pub(crate) placed: Vec<(usize, OrderStrategyId)>,
    /// The orders an id names resting right after each rebalance was sent (`OrderBrokerSimulator::seam_orders_of`):
    /// `(id, symbol, side, size)`. None of its children: the boundary after the hook places them.
    pub(crate) resting_after: Vec<Vec<(OrderStrategyId, &'static str, i32, f64)>>,
}

impl RebalanceScenarioHeard {
    /// The id the scenario's order at `at` of `RebalanceScenario::orders` took.
    pub(crate) fn order_id(&self, at: usize) -> OrderStrategyId {
        let sent = self.placed.iter().find(|(i, _)| *i == at);
        sent.map(|(_, id)| *id).expect("the order was sent")
    }
}

/// The strategy every scenario runs: its orders, then its rebalances, once a step, recording what it heard.
pub(crate) struct RebalanceScenarioStrategy {
    symbols: Vec<&'static str>,
    spot: bool,
    taker_commission: f64,
    orders: Vec<RebalanceScenarioOrder>,
    rebalances: Vec<(usize, RebalanceRequest)>,
    /// The modifies not sent yet.
    modifies: Vec<RebalanceScenarioModify>,
    acted: Option<usize>,
    pub(crate) heard: RebalanceScenarioHeard,
}

impl RebalanceScenarioStrategy {
    /// The book of `request` as the broker reads it now, every leg at its last price (the plan's).
    fn book(&self, ctx: &OrderBrokerSimulator, request: &RebalanceRequest) -> RebalanceBook {
        let none = Grid { tick_size: None, lot_size: None, min_notional: None, min_qty: None };
        // a leg the run does not hold has no row (the engine refuses such a request whole)
        let legs = request
            .legs
            .iter()
            .filter(|want| self.symbols.contains(&want.leg.as_str()))
            .map(|want| {
                let symbol = symbol_id(ctx, want.leg.as_str());
                RebalanceBookLeg {
                    leg: want.leg,
                    account: Symbol::new(VENUE),
                    weight: want.weight,
                    position: OrderBroker::position(ctx, symbol),
                    price: OrderBroker::price(ctx, symbol),
                    value: OrderBroker::contract_value(ctx, symbol).expect("a symbol of the run"),
                    rate: 1.0,
                    grid: OrderBroker::instrument_grid(ctx, symbol).unwrap_or(none),
                    margin_mode: if self.spot { MarginMode::Cash } else { MarginMode::Cross },
                    margin_rate: 1.0,
                }
            })
            .collect();
        RebalanceBook {
            equity: OrderBroker::equity(ctx),
            // the plan reads no free cash; the fit's book is the engine's (`rebalance_law` rebuilds it)
            free_cash: ctx.cash,
            commission_rate: self.taker_commission,
            buffer: request.options.buffer.unwrap_or(DEFAULT_CASH_BUFFER),
            min_order: request.options.min_order,
            legs,
            ..RebalanceBook::default()
        }
    }
}

impl Strategy<OrderBrokerSimulator> for RebalanceScenarioStrategy {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        // once a step: the fan-out hands every symbol's bar
        if self.acted == Some(ctx.index) {
            return;
        }
        self.acted = Some(ctx.index);
        let index = ctx.index;
        let positions =
            self.symbols.iter().map(|s| OrderBroker::position(ctx, symbol_id(ctx, s))).collect();
        self.heard.bar_positions.push((index, positions));
        for (at, o) in self.orders.iter().enumerate().filter(|(_, o)| o.bar == index) {
            let id = OrderBroker::place(
                ctx,
                symbol_id(ctx, o.symbol),
                o.label,
                o.side,
                o.qty,
                o.placement,
                o.reduce_only,
            );
            self.heard.placed.push((at, id));
        }
        let due: Vec<RebalanceRequest> = self
            .rebalances
            .iter()
            .filter(|(bar, _)| *bar == ctx.index)
            .map(|(_, request)| request.clone())
            .collect();
        for request in due {
            let book = self.book(ctx, &request);
            self.heard.plan_books.push(book);
            let id = ctx.rebalance(request);
            self.heard.rebalances.push(id);
            let broker: &OrderBrokerSimulator = ctx;
            let mut resting = Vec::new();
            for &s in &self.symbols {
                let rows = broker.seam_orders_of(s).into_iter();
                resting.extend(rows.map(|(id, o)| (id, s, o.side, o.size)));
            }
            self.heard.resting_after.push(resting);
        }
    }

    fn on_fill(&mut self, ctx: &mut OrderBrokerSimulator, fill: &Fill) {
        let positions =
            self.symbols.iter().map(|s| OrderBroker::position(ctx, symbol_id(ctx, s))).collect();
        self.heard.fills.push(RebalanceScenarioFill {
            fill: fill.clone(),
            equity: OrderBroker::equity(ctx),
            positions,
        });
        let due =
            self.modifies.iter().position(|m| fill.order_strategy_id == Some(m.after_fill_of));
        if let Some(at) = due {
            let m = self.modifies.remove(at);
            OrderBroker::modify(ctx, m.order, Some(m.qty), None, None);
        }
    }

    fn on_order_event(&mut self, ctx: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.heard.events.push(*event);
        self.heard.event_bars.push(ctx.index);
    }
}

/// A rebalance labelled `label` to `legs`' weights, the law's default terms (the broker stamps its id).
pub(crate) fn request(label: &str, legs: &[(&str, f64)]) -> RebalanceRequest {
    RebalanceRequest {
        label: label.to_string(),
        id: None,
        legs: legs
            .iter()
            .map(|&(leg, weight)| RebalanceLeg { leg: Symbol::new(leg), weight })
            .collect(),
        options: RebalanceOptions::default(),
    }
}

/// `n` flat bars at `px`, each trading `volume` but where `volumes` names another for that bar.
pub(crate) fn flat(n: usize, px: f64, volume: f64, volumes: &[(usize, f64)]) -> Vec<Bar> {
    (0..n)
        .map(|i| {
            let volume = volumes.iter().find(|(at, _)| *at == i).map_or(volume, |(_, v)| *v);
            vike_simulator::test_support::bar(ts(i), px, px, px, px, volume)
        })
        .collect()
}

/// The three symbols over `n` bars, BTC trading `btc_volumes` where it names a bar.
pub(crate) fn universe(n: usize, btc_volumes: &[(usize, f64)]) -> Vec<RebalanceScenarioSymbol> {
    vec![
        RebalanceScenarioSymbol {
            name: BTC,
            lot: 0.0001,
            bars: flat(n, 60_000.0, 1_000.0, btc_volumes),
        },
        RebalanceScenarioSymbol { name: ETH, lot: 0.0001, bars: flat(n, 4_000.0, 1_000.0, &[]) },
        RebalanceScenarioSymbol { name: SOL, lot: 0.01, bars: flat(n, 200.0, 1_000.0, &[]) },
    ]
}

/// The owner's starting book (§2.3), bought at bar 0 with no label: 0.1 BTC and 1 ETH (ids 1 and 2).
pub(crate) fn seed() -> Vec<RebalanceScenarioOrder> {
    let buy = |symbol, qty| RebalanceScenarioOrder {
        bar: 0,
        symbol,
        label: "",
        side: 1,
        qty,
        placement: OrderPlacement::Market,
        reduce_only: false,
    };
    vec![buy(BTC, 0.1), buy(ETH, 1.0)]
}

/// The owner's example's run (§2.3): 10 010 of cash at a 0.1 % taker fee, on a spot account.
pub(crate) fn owners_book(name: &'static str) -> RebalanceScenario {
    RebalanceScenario {
        name,
        symbols: universe(4, &[]),
        cash: 10_010.0,
        taker_commission: 0.001,
        spot: true,
        fill_at_close: false,
        volume_limit: None,
        max_price_staleness_ms: None,
        stopped_from: None,
        orders: seed(),
        rebalances: Vec::new(),
        modifies: Vec::new(),
    }
}

/// S1 to S8 (§6.2) and S9, each with its one rebalance that ends the run (S7 sends two).
pub(crate) fn scenarios() -> Vec<RebalanceScenario> {
    let example = [(BTC, 0.4), (ETH, 0.4), (SOL, 0.2)];
    vec![
        // S1: the owner's example, spot, 0.1 % fee, the default 0.25 % buffer
        RebalanceScenario { rebalances: vec![(1, request("S1", &example))], ..owners_book("S1") },
        // S2: the weights ask for more than the cash pays (0.5 / 0.5 / 0.3 on a spot account)
        RebalanceScenario {
            rebalances: vec![(1, request("S2", &[(BTC, 0.5), (ETH, 0.5), (SOL, 0.3)]))],
            ..owners_book("S2")
        },
        // S3: the reduction filled in part: bar 2 trades 0.02 BTC under a half-the-bar volume cap
        RebalanceScenario {
            symbols: universe(4, &[(2, 0.02)]),
            volume_limit: Some(0.5),
            rebalances: vec![(1, request("S3", &example))],
            ..owners_book("S3")
        },
        // S4: the reductions refused: the account is stopped at bar 2, before the rebalance is sent at its close
        RebalanceScenario {
            symbols: universe(5, &[]),
            stopped_from: Some(ts(2)),
            rebalances: vec![(2, request("S4", &example))],
            ..owners_book("S4")
        },
        // S5: a flip on a margin account: BTC from long 0.1 to short 0.4 of the equity
        RebalanceScenario {
            spot: false,
            rebalances: vec![(1, request("S5", &[(BTC, -0.4), (ETH, 0.4), (SOL, 0.2)]))],
            ..owners_book("S5")
        },
        // S6: a working limit and a reduce-only stop on the legs (margin: the stop holds no spot base)
        RebalanceScenario {
            spot: false,
            orders: [
                seed(),
                vec![
                    RebalanceScenarioOrder {
                        bar: 1,
                        symbol: SOL,
                        label: "sol-dip",
                        side: 1,
                        qty: 5.0,
                        placement: OrderPlacement::Limit { price: 100.0 },
                        reduce_only: false,
                    },
                    RebalanceScenarioOrder {
                        bar: 1,
                        symbol: ETH,
                        label: "eth-stop",
                        side: -1,
                        qty: 1.0,
                        placement: OrderPlacement::Stop { trigger: 3_000.0 },
                        reduce_only: true,
                    },
                ],
            ]
            .concat(),
            rebalances: vec![(1, request("S6", &[(BTC, 0.4), (ETH, 0.0), (SOL, 0.2)]))],
            ..owners_book("S6")
        },
        // S7: a rebalance replaced in flight by the next one, in the same hook
        RebalanceScenario {
            rebalances: vec![
                (1, request("S7a", &[(BTC, 0.5), (ETH, 0.5)])),
                (1, request("S7", &example)),
            ],
            ..owners_book("S7")
        },
        // S8: fills at the close (`InBarRules::fill_at_close`)
        RebalanceScenario {
            fill_at_close: true,
            rebalances: vec![(1, request("S8", &example))],
            ..owners_book("S8")
        },
        // S9: two reductions, and in the first one's fill the strategy resizes the other child (the owner's ruling of
        // 2026-11-30): the modify is refused, the child keeps its terms. The seed is ids 1 and 2, the rebalance 3, and
        // its law sends its reductions in leg order: BTC's is 4, ETH's 5
        RebalanceScenario {
            rebalances: vec![(1, request("S9", &[(BTC, 0.2), (ETH, 0.2), (SOL, 0.6)]))],
            modifies: vec![RebalanceScenarioModify {
                after_fill_of: id(4),
                order: id(5),
                qty: 0.1,
            }],
            ..owners_book("S9")
        },
    ]
}
