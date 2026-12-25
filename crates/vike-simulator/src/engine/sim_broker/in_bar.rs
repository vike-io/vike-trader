//! The simulator's IN-BAR fill rules (decision 0269, item 5), each a field of [`InBarRules`]
//! (`StrategyEngineConfig::in_bar`) and every one OFF by default, so a run that sets none is byte-identical.
//! They are SIMULATION rules: when one bar's walk meets the resting book, and in what order. The bar
//! lane reads them (`StrategyEngine::run`); the live core never does, and the paper book applies the path walk
//! alone (`vike_paper::ExecutionClientPaper::with_path_walk`, over the same `vike_fills::bar_walk`, decision 0327),
//! so `tests/r7_gate.rs` keeps backtest equal to paper under the defaults and under the walk. The fill law does not change: each rule decides where on the bar's path, and in which
//! order, an order meets a price, and `vike_model::order_fill_price` still decides whether and where
//! it fills.
//!
//! Two facts the rules read that no `OrderResting` carries come through two verbs of the portable
//! seam whose default is their live meaning, overridden here (`traits.rs`): the legs of ONE exit
//! (`vike_model::OrderBroker::place_exit_leg`: the stop, the target and the trailing leg protecting
//! one position, which [`InBarRules::price_order`] queues together and [`InBarRules::committed_stops`]
//! judges a stop against; live, a reduce-only order), and an order that fills at THIS bar's close
//! alone (`vike_model::OrderBroker::place_at_close`; live, a market order sent at the close). Both
//! file their order by its engine-local identity, and an exit is named by the id of its FIRST leg
//! (decision 0313), compared as an integer.

use vike_fills::bar_walk::stretch_of;
use vike_marketdata::Bar;
use vike_model::{
    InBarRules, OrderBroker, OrderKind, OrderPlacement, OrderResting, OrderStrategyId, SymbolId,
};

use super::state::OrderBrokerSimulator;

/// The rules' running state on one run: [`InBarRules`] and the facts its verbs file.
pub(crate) struct InBar {
    pub(crate) rules: InBarRules,
    /// `(qid, exit)`: each resting leg of an exit, by the order it is (`OrderBroker::place_exit_leg`), the exit
    /// the key of its FIRST leg's id (`OrderBrokerSimulator::key_of`), which may have ended since.
    legs: Vec<(u64, OrderStrategyId)>,
    /// The orders that meet this bar's close (`OrderBroker::place_at_close`).
    at_close: Vec<u64>,
    /// Per symbol: the walk of the step under way opens with the previous bar's close.
    close_point: Vec<bool>,
    /// The price of the fill being delivered to the strategy, while one is ([`Self::delivering`]).
    pub(crate) delivering_price: f64,
    /// Which fill is being delivered (`StrategyEngine::deliver_fill`): [`Self::NONE`] while none is, the slot of a fill
    /// `StrategyEngine::dispatch_fill` hands out (every lane's resting orders') while one of those is, else
    /// [`Self::FILL`]. Written where the delivery's `Option` flag was (`StrategyEngine::deliver_fill` [`Self::FILL`],
    /// `StrategyEngine::dispatch_fill` its slot), so the slot costs no store; `OrderBrokerSimulator::seed_trailing`
    /// tells the slot's bar-end pass (`StrategyEngine::fill_resting`'s) from the other lanes by the step it is in.
    pub(crate) delivering_from: usize,
}

impl InBar {
    /// [`Self::delivering_from`] while no fill is delivered.
    pub(crate) const NONE: usize = usize::MAX;
    /// [`Self::delivering_from`] while a fill no resting order's pass hands out is delivered (a stop's, a quote's, a
    /// margin call's, the cash-gated lane's).
    pub(crate) const FILL: usize = usize::MAX - 1;

    pub(crate) fn new(rules: InBarRules, symbols: usize) -> Self {
        InBar {
            rules,
            legs: Vec::new(),
            at_close: Vec::new(),
            close_point: vec![false; symbols],
            delivering_price: 0.0,
            delivering_from: Self::NONE,
        }
    }

    /// The price of the fill being delivered to the strategy, while one is (`StrategyEngine::deliver_fill`).
    #[inline]
    pub(crate) fn delivering(&self) -> Option<f64> {
        (self.delivering_from != Self::NONE).then_some(self.delivering_price)
    }

    /// The order `old` took the new identity `fresh` (a modify up under the opt-in queue model,
    /// `OrderBrokerSimulator::modify_queue_id`): it is the same order at the venue, so it stays a leg of its exit and
    /// still meets this bar's close.
    pub(crate) fn follow(&mut self, old: u64, fresh: u64) {
        let legs = self.legs.iter_mut().map(|(q, _)| q);
        for q in legs.chain(self.at_close.iter_mut()).filter(|q| **q == old) {
            *q = fresh;
        }
    }
}

// The bar's walk and its stretches are `vike_fills::bar_walk`'s (`walk_of`, `stretch_of`): the paper book walks a bar
// by the same definition.

/// `s` cut at every one of `levels` (sorted, distinct) that lies strictly inside it, in the order the
/// price meets them.
fn cut_at(s: &Bar, levels: &[f64]) -> Vec<Bar> {
    let (from, to) = (s.open, s.close);
    let mut inside: Vec<f64> =
        levels.iter().copied().filter(|&l| l > from.min(to) && l < from.max(to)).collect();
    if inside.is_empty() {
        return vec![s.clone()];
    }
    if to < from {
        inside.reverse();
    }
    let points: Vec<f64> = std::iter::once(from).chain(inside).chain([to]).collect();
    points.windows(2).map(|p| stretch_of(s, s.timestamp, p[0], p[1])).collect()
}

/// The level the price order ranks `o` by.
fn level(o: &OrderResting) -> f64 {
    o.price.or(o.activation).or(o.extreme).unwrap_or(0.0)
}

impl OrderBrokerSimulator {
    /// Where a new order joins `symbols[si]`'s book under [`InBarRules::queue_order`] (the end
    /// without it). The in-bar rules do not read the maker law's quotes (`OrderBrokerSimulatorSymbolState::quotes`): a
    /// quote joins at the end, and no order queues by one.
    pub(super) fn queue_at(&self, si: usize, o: &OrderResting) -> usize {
        let pending = &self.symbol[si].pending;
        if !self.in_bar.rules.queue_order || self.is_quote(si, o.qid) {
            return pending.len();
        }
        if let Some(price) = self.in_bar.delivering()
            && o.reduce_only
            && let (OrderKind::Stop | OrderKind::Limit, Some(level)) = (o.kind, o.price)
        {
            let side = f64::from(o.side);
            let past = if o.kind == OrderKind::Stop {
                side * (price - level) >= 0.0
            } else {
                side * (level - price) >= 0.0
            };
            if past {
                return 0;
            }
        }
        let market = o.kind == OrderKind::Market;
        let buy = o.side > 0;
        pending
            .iter()
            .position(|r| {
                r.kind != OrderKind::Market
                    && (market || (buy && r.side < 0))
                    && !self.is_quote(si, r.qid)
            })
            .unwrap_or(pending.len())
    }

    /// `vike_model::OrderBroker::place_exit_leg` here: a reduce-only `order` as a leg of the exit `joins` names
    /// (the exit's first leg's id; `None` starts an exit, this leg its first), placed as
    /// `vike_model::OrderBroker::place` places any order, and its id. The exit is read by [`InBarRules::price_order`]
    /// (its legs queue together) and [`InBarRules::committed_stops`] (a stop is judged against its other legs), and
    /// under [`InBarRules::queue_order`] an if-touched leg goes ahead of the exit's resting limit. It links no
    /// fills: one leg's fill pulls none of the others (an order list's OCO does).
    pub(super) fn file_exit_leg(
        &mut self,
        symbol: SymbolId,
        joins: Option<OrderStrategyId>,
        side: i32,
        qty: f64,
        order: OrderPlacement,
    ) -> OrderStrategyId {
        let id = self.place(symbol, "", side, qty, order, true);
        // a portfolio run's ids, and with them its exits, are its mount's own (`mounts.rs`)
        let exit = self.key_of(joins.unwrap_or(id));
        let Some(&(si, qid)) = self.order_ids.get(&self.key_of(id)) else { return id };
        let Some(at) = self.symbol[si].pending.iter().position(|o| o.qid == qid) else { return id };
        self.in_bar.legs.retain(|(q, _)| self.symbol[si].pending.iter().any(|o| o.qid == *q));
        self.in_bar.legs.push((qid, exit));
        if !self.in_bar.rules.queue_order
            || self.symbol[si].pending[at].kind != OrderKind::TakeProfit
        {
            return id;
        }
        let limit = self.symbol[si].pending[..at]
            .iter()
            .position(|o| o.kind == OrderKind::Limit && self.exit_of(o.qid) == Some(exit));
        if let Some(ahead) = limit {
            let leg = self.symbol[si].pending.remove(at);
            self.symbol[si].pending.insert(ahead, leg);
        }
        id
    }

    /// `vike_model::OrderBroker::place_at_close` here: a market order that fills at THIS bar's close, stamped at
    /// this bar's end ([`InBarRules::fill_at_close`]'s stamp), ahead of the next bar's walk, while every other
    /// order waits for that walk ([`InBarRules::fill_at_close`] has every market order do so), and its id. Its qid
    /// is filed straight from the place.
    pub(super) fn file_at_close(
        &mut self,
        symbol: SymbolId,
        side: i32,
        qty: f64,
        reduce_only: bool,
    ) -> OrderStrategyId {
        let id = self.mint_id();
        let key = self.key_of(id);
        let filed = self.place_keyed(key, symbol, side, qty, OrderPlacement::Market, reduce_only);
        if let Some((si, qid)) = filed
            && self.symbol[si].pending.iter().any(|o| o.qid == qid)
        {
            self.in_bar.at_close.push(qid);
        }
        id
    }

    /// The exit the order `qid` is a leg of.
    fn exit_of(&self, qid: u64) -> Option<OrderStrategyId> {
        self.in_bar.legs.iter().find(|(q, _)| *q == qid).map(|&(_, e)| e)
    }

    /// Whether `o` meets the walk's opening point on `symbols[si]` when that point is the previous
    /// bar's close (it always does otherwise).
    pub(crate) fn meets_close_point(&self, si: usize, k: usize, o: &OrderResting) -> bool {
        k > 0
            || !self.in_bar.close_point[si]
            || self.in_bar.rules.fill_at_close
            || self.in_bar.at_close.contains(&o.qid)
    }

    /// Whether point `k` of `symbols[si]`'s walk is the previous bar's close (`stage_close` put it at the walk's head):
    /// what fills there fills at a close (`vike_model::FillMode::Close`), stamped at that bar's end.
    pub(crate) fn is_close_point(&self, si: usize, k: usize) -> bool {
        k == 0 && self.in_bar.close_point[si]
    }

    /// The step's fills are done: its opening close point, where it had one, has passed.
    pub(crate) fn close_points_passed(&mut self) {
        if self.in_bar.close_point.iter().any(|c| *c) {
            self.in_bar.close_point.fill(false);
            self.in_bar.at_close.clear();
        }
    }

    /// Whether a step has in-bar work after its decision ([`Self::after_decide`]): an in-bar rule is on or an
    /// order waits for this bar's close. Only then can a close point be staged, so it is also when the step's close
    /// points can have anything to pass ([`Self::close_points_passed`]): the bar loop tests this for both.
    pub(crate) fn decides_in_bar(&self) -> bool {
        let r = &self.in_bar.rules;
        r.price_order || r.committed_stops || r.fill_at_close || !self.in_bar.at_close.is_empty()
    }

    /// After the strategy has run on step `i`: the rules that act on the book it leaves and on the
    /// next step's walk, in this order: the price order's book, the committed stops, this bar's
    /// close ahead of the next walk, the price order's cuts. No-op with every rule off. A rebalance its hooks
    /// asked is accepted first (`accept_rebalance_asks`), so the rules meet its children as they meet the hooks'
    /// own orders; with every rule off it waits for the release point.
    pub(crate) fn after_decide(&mut self, i: usize) {
        if !self.decides_in_bar() {
            return;
        }
        // a capped hook's lists and modifies first, as live's drain ends the hook before the book is read
        // (`Self::hook_verbs`)
        if self.after_step & Self::AFTER_STEP_HOOK_VERBS != 0 {
            self.drain_hook_verbs();
        }
        // ...judged at the close they were decided at; the rules are the engine's own work (`Self::engine_work`)
        self.engine_work = true;
        let r = self.in_bar.rules;
        if !self.rebalance_asks.is_empty() {
            self.accept_rebalance_asks();
        }
        let next = i + 1;
        for si in 0..self.symbols.len() {
            if r.price_order {
                self.queue_by_price(si);
            }
            if next >= self.n {
                continue;
            }
            if r.committed_stops {
                self.commit_gapped(si, next);
            }
            self.stage_close(si, i);
            if r.price_order {
                self.cut_walk(si, next);
            }
        }
        if !self.in_bar.close_point.iter().any(|c| *c) {
            self.in_bar.at_close.clear();
        }
        self.engine_work = false;
    }

    /// [`InBarRules::price_order`]'s book: market orders first as they came, then entries, then
    /// exits, each by its level from the lowest, an exit's legs together at their lowest level with
    /// its stop first (under [`InBarRules::ties_in_placement_order`] each leg at its own level, in
    /// the order it rests); the maker law's quotes, which no in-bar rule reads, last as they came. A
    /// stable sort, so equal keys keep their order.
    fn queue_by_price(&mut self, si: usize) {
        let own_level = self.in_bar.rules.ties_in_placement_order;
        let pending = &self.symbol[si].pending;
        let keys: Vec<(u8, f64, usize, u8)> = pending
            .iter()
            .enumerate()
            .map(|(i, o)| {
                if self.is_quote(si, o.qid) {
                    return (3, 0.0, i, 0);
                }
                if o.kind == OrderKind::Market {
                    return (0, 0.0, i, 0);
                }
                if !o.reduce_only {
                    return (1, level(o), i, 0);
                }
                if own_level {
                    return (2, level(o), i, 0);
                }
                let Some(exit) = self.exit_of(o.qid) else { return (2, level(o), i, 3) };
                let legs =
                    pending.iter().enumerate().filter(|(_, p)| self.exit_of(p.qid) == Some(exit));
                let (first, lowest) =
                    legs.fold((i, f64::INFINITY), |(f, l), (j, p)| (f.min(j), l.min(level(p))));
                let rank = match o.kind {
                    OrderKind::Stop => 0,
                    OrderKind::Limit => 1,
                    _ => 2,
                };
                (2, lowest, first, rank)
            })
            .collect();
        let mut order: Vec<usize> = (0..pending.len()).collect();
        // `total_cmp`, so a level a strategy left NaN sorts last instead of stopping the run.
        order.sort_by(|&a, &b| {
            let (x, y) = (keys[a], keys[b]);
            x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)).then(x.2.cmp(&y.2)).then(x.3.cmp(&y.3))
        });
        let mut taken: Vec<Option<OrderResting>> =
            std::mem::take(&mut self.symbol[si].pending).into_iter().map(Some).collect();
        self.symbol[si].pending =
            order.iter().map(|&k| taken[k].take().expect("each once")).collect();
    }

    /// [`InBarRules::committed_stops`]: each exit's lone stop that the open of step `next` gaps
    /// through stops being reduce-only. Nothing is committed with a market order in the book.
    fn commit_gapped(&mut self, si: usize, next: usize) {
        let open = self.symbol[si].sub[next].first().map_or(self.bars[si][next].open, |s| s.open);
        let pending = &self.symbol[si].pending;
        if pending.iter().any(|o| o.kind == OrderKind::Market) {
            return;
        }
        let gapped = |o: &OrderResting| match (o.kind, o.price) {
            (OrderKind::Stop, Some(level)) => (open - level) * f64::from(o.side) >= 0.0,
            (OrderKind::Limit | OrderKind::TakeProfit, Some(level)) => {
                (open - level) * f64::from(o.side) <= 0.0
            }
            _ => false,
        };
        let lone: Vec<u64> = pending
            .iter()
            .filter(|o| o.kind == OrderKind::Stop && gapped(o))
            .filter_map(|o| {
                let exit = self.exit_of(o.qid)?;
                let mates =
                    pending.iter().filter(|m| self.exit_of(m.qid) == Some(exit) && gapped(m));
                (mates.count() == 1).then_some(o.qid)
            })
            .collect();
        for o in self.symbol[si].pending.iter_mut().filter(|o| lone.contains(&o.qid)) {
            o.reduce_only = false;
        }
    }

    /// This bar's close (step `i`) ahead of the next step's walk, a point carrying this bar (its gates and grid
    /// read it; its fills are stamped at the bar's end, [`Self::is_close_point`]), when an
    /// order is to meet it: under [`InBarRules::fill_at_close`] any resting order, else one placed
    /// by `OrderBroker::place_at_close`. A next step with no walk of its own walks its bar after it.
    fn stage_close(&mut self, si: usize, i: usize) {
        let pending = &self.symbol[si].pending;
        let wanted = if self.in_bar.rules.fill_at_close {
            self.rests_beside_quotes(si)
        } else {
            pending.iter().any(|o| self.in_bar.at_close.contains(&o.qid))
        };
        if !wanted {
            return;
        }
        let bar = self.bars[si][i].clone();
        let point = stretch_of(&bar, bar.timestamp, bar.close, bar.close);
        let next = &mut self.symbol[si].sub[i + 1];
        if next.is_empty() {
            next.push(self.bars[si][i + 1].clone());
        }
        next.insert(0, point);
        self.in_bar.close_point[si] = true;
    }

    /// [`InBarRules::price_order`]'s cuts: every stretch of step `next`'s walk cut at every level
    /// resting (a trigger, an unactivated trailing order's activation, a stop-limit's limit).
    fn cut_walk(&mut self, si: usize, next: usize) {
        let mut levels: Vec<f64> = self.symbol[si]
            .pending
            .iter()
            .filter(|o| !self.is_quote(si, o.qid))
            .flat_map(|o| {
                let trigger = match o.kind {
                    OrderKind::Stop
                    | OrderKind::Limit
                    | OrderKind::StopLimit
                    | OrderKind::TakeProfit => o.price,
                    OrderKind::Trailing | OrderKind::TrailingLimit if o.extreme.is_none() => {
                        o.activation
                    }
                    _ => None,
                };
                trigger.into_iter().chain(o.limit.filter(|_| o.kind == OrderKind::StopLimit))
            })
            .collect();
        if levels.is_empty() {
            return;
        }
        levels.sort_by(f64::total_cmp);
        levels.dedup();
        let walk = std::mem::take(&mut self.symbol[si].sub[next]);
        self.symbol[si].sub[next] = walk.iter().flat_map(|s| cut_at(s, &levels)).collect();
    }
}
