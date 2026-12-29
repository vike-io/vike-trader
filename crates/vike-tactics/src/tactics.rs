//! [`Tactics`], what a rule sees on a bar (by convention its parameter is named `strategy`): reads of
//! the account and of the language's own book, and the order verbs. A verb returns a builder that
//! records the order; the order is LOWERED when the next verb starts or the hook returns, in call
//! order, onto `vike_model::OrderBroker` alone:
//!
//! - an entry is a market, stop, stop-limit or limit order, or with `.chase()` a pegged one
//!   and with `.iceberg(visible)` a limit showing `visible` of its size, sized by the book's rules
//!   (an opposite position adds itself, the `entries_max` limit refuses, 0 units only close); a
//!   market entry with `.here()` is `OrderBroker::place_at_close`;
//! - an entry's or a free order's size is a `vike_model::TradeSize`, its own (`.size(..)`) or the run's
//!   (`crate::RuleRun::trade_size`, the strategy's `size` setting). Units are sent as stated; every other kind is
//!   worked out by the order layer's law (`vike_model::TradeSize::units`) when the order is lowered, at the price it
//!   enters at (the last price for a market order, its level for a stop or a limit), floored to the lot step. A
//!   `percent_risk` entry waits in its pass for the first exit issued for its lots, whose protective stop sizes it;
//!   a `percent_risk_atr` one reads Wilder's ATR over its symbol's own bars (`Books::atr`, fed only when asked).
//!   One that has no size (under a lot, no stop or a stop on the wrong side, no ATR yet) is refused by name
//!   (`crate::refusals::RefusalTacticsOrder`'s `size_*` ids), never sent as 0;
//! - a close is a reduce-only market order (`OrderBroker::place_at_close` with `.here()`);
//! - an exit's stop, target and trailing leg are reduce-only legs of one exit
//!   (`OrderBroker::place_exit_leg`, which names the exit by its first leg's id), which the language
//!   links itself: a leg's fill cancels the others by id, and a fired exit stays spent while its lots
//!   live;
//! - naming an order again MODIFIES it in place when the seam can (same kind, side and flag; never a
//!   pegged order or an iceberg), else cancels it and places a new one. The book keeps each order by
//!   the id its placing verb returned (decision 0313), and the rule's [`crate::Name`] beside it,
//!   compared by its id alone; its label (the name's, or `.label(text)`) is text for people that no
//!   broker reads. A verb takes a name, never text: `Long` and `Short` are names and the side an
//!   entry takes, `Long.part(2)` is more of a side, and `names!(Guard)` declares one of the rule's own;
//! - terms no kind states (`.chase()` with a level, `.iceberg(visible)` without a limit or not above
//!   zero, `.here()` on an entry that is not a plain market one) are refused by name: `OrderBroker::deny` ends the order `Denied` with the language's typed refusal
//!   (`crate::refusals::RefusalTacticsOrder`),
//!   never dropped.
//!
//! Reads change only on fills, so a read between two verbs is the same whether the first was sent.
//!
//! **Several symbols.** Every verb and read acts on the CURRENT symbol, which each hook starts on
//! the run's own. [`Tactics::on`] makes another current (the run's book of it, `crate::RuleRun::trades`)
//! until the next `on` or the hook's end; [`Tactics::position_of`] and [`Tactics::price_of`] read
//! any symbol without moving. An id names one order of the mount whatever its symbol.

use std::borrow::Cow;
use std::cell::OnceCell;

use vike_marketdata::{Bar, PerpMetric};
use vike_model::{
    ContingencyType, InputId, LOT_DUST, OrderBroker, OrderListLeg, OrderPeg, OrderPegAnchor,
    OrderPlacement, OrderType, SymbolId, SymbolIds, TimeInForce, TradeClosedRow, TradeSize,
    TradeSizeShort, closing_side, snap_limit, snap_stop, stop_loss_price, take_profit_price,
    trailing_activation_reached,
};

use crate::book::{
    Books, TacticsBook, TacticsBookAtr, TacticsBookDormantExit, TacticsBookLeg,
    TacticsBookSentOrder, TacticsBookTicket, TacticsBookWaitingGuard, TacticsBookWaitingTrail,
    activation, touch_level, touch_ticket,
};
use crate::header::RuleDefaults;
use crate::input::TacticsInput;
use crate::lots::{TacticsBookBinding, TacticsBookLot};
use crate::name::Name;
use crate::refusals::{RefusalTacticsName, RefusalTacticsOrder};
use crate::sizing::TacticsSizing;
use crate::verbs::{Level, TacticsClose, TacticsEntry, TacticsExit, TacticsOrder, TacticsTrail};
use vike_model::OrderSide;

/// What a resting order is to the rule, as `Tactics::place` files it: its name, which lots it is for,
/// its group and the label it is shown by when not its name's.
#[derive(Clone, Copy)]
struct Naming<'l> {
    name: Name,
    lots: Name,
    group: Option<Name>,
    label: Option<&'l str>,
}

/// What a run states once, read by every hook.
pub(crate) struct Setup {
    pub(crate) header: RuleDefaults,
    /// The size an entry or a free order stating none takes (`crate::RuleRun::trade_size`).
    pub(crate) size: TradeSize,
    pub(crate) stacked_closes: bool,
    pub(crate) fills_a_day: Option<usize>,
    pub(crate) touch_at_market: bool,
    /// What a market or stop fill on the own symbol is expected to pay over its price
    /// (`crate::RuleRun::slippage`).
    pub(crate) slippage: f64,
    /// The quantity step a size on the own symbol is floored to (`crate::RuleRun::qty_step`).
    pub(crate) qty_step: Option<f64>,
    /// The tick of the own symbol (`crate::RuleRun::tick`).
    pub(crate) tick: Option<f64>,
    /// The bars the verbs act on (`crate::RuleRun::trading`), `None` for every bar.
    pub(crate) window: Option<(i64, i64)>,
}

impl Setup {
    /// The tick a level on a symbol snaps to and a trail counts in: the run's on its `own` symbol
    /// (`crate::RuleRun::tick`), else the symbol's grid (`grid`, the broker's, asked only then).
    pub(crate) fn tick_of(
        &self,
        grid: impl FnOnce() -> Option<vike_model::Grid>,
        own: bool,
    ) -> Option<f64> {
        let run = self.tick.filter(|_| own);
        run.or_else(|| grid()?.tick_size)
    }

    /// Whether `ts` is inside the run's trading window (`crate::RuleRun::trading`).
    pub(crate) fn open_at(&self, ts: i64) -> bool {
        self.window.is_none_or(|(from, to)| ts >= from && ts < to)
    }
}

/// The order a builder is recording, at most one at a time. Kept on the run (`Books::pending`), not the pass, so a bar
/// builds none of it: every pass leaves it empty (`Tactics::finish`), and `Tactics`' `Drop` empties it after an unwind.
#[derive(Default)]
pub(crate) struct Pending {
    entry: Option<TacticsEntry>,
    order: Option<TacticsOrder>,
    close: Option<TacticsClose>,
    exit: Option<TacticsExit>,
    /// The refusal of the recorded order: its verb named a second label under an id the run knows
    /// (`Books::register`).
    clash: Option<RefusalTacticsName>,
}

/// What a rule sees on a bar: reads of the account, and the order verbs (the module doc).
pub struct Tactics<'a> {
    broker: &'a mut dyn OrderBroker,
    /// Every symbol's book; as a `Book` it is the current symbol's.
    book: &'a mut Books,
    setup: &'a Setup,
    /// The current symbol's tick (`Setup::tick_of`), looked up by the first level or read that needs
    /// it: a pass that states none asks the broker's grid nothing.
    grid_tick: OnceCell<Option<f64>>,
    /// `(open, live)`: the pass is inside the run's window; `live` adds the current symbol's fills-a-day cap at `ts`.
    /// A bar's pass works them out at the first verb that reads them (`Tactics::open_live`), so a bar with no verb asks
    /// neither; a fill's pass states them at its start.
    open_live: OnceCell<(bool, bool)>,
    timestamp: i64,
    /// A verb ran in this pass (each starts with `Tactics::flush`): only then has the pass's end
    /// (`Tactics::finish`) an order to lower or send, so `crate::RuleRun`'s bar calls it only then.
    pub(crate) acted: bool,
}

impl<'a> Tactics<'a> {
    /// A pass at `ts` starting on the book `at`: field writes, no call. `open` is whether it is inside the run's
    /// window, `None` for the window's own answer at `ts` (`Setup::open_at`), worked out with the fills-a-day cap by
    /// the first verb that needs them (`Tactics::open_live`). `#[inline]`: a strategy builds one per bar and per fill,
    /// and the compiler once called it out of line from the simulator's fill hook
    /// (+0.03% on the 100-mount simulator, callgrind, PR 7).
    /// How often: per bar (`open` `None`) and per fill (`Some`).
    #[inline]
    pub(crate) fn new(
        broker: &'a mut dyn OrderBroker,
        book: &'a mut Books,
        setup: &'a Setup,
        at: usize,
        open: Option<bool>,
        ts: i64,
    ) -> Self {
        book.at = at;
        let open_live = match open {
            Some(open) => OnceCell::from((open, open && book.all[at].uncapped(ts))),
            None => OnceCell::new(),
        };
        Tactics {
            broker,
            book,
            setup,
            grid_tick: OnceCell::new(),
            open_live,
            timestamp: ts,
            acted: false,
        }
    }

    /// `(open, live)` (`Tactics::open_live`'s field doc): a bar's pass asks the window and the current symbol's cap on
    /// the first call. Nothing moves either during a pass (the cap is counted by a fill, before its pass starts), so
    /// the answer is the one the pass's start would have read.
    /// How often: per verb's lowering (its first call a pass, per acting bar).
    fn open_live(&self) -> (bool, bool) {
        *self.open_live.get_or_init(|| {
            let open = self.setup.open_at(self.timestamp);
            (open, open && self.book.uncapped(self.timestamp))
        })
    }

    /// The verbs act: inside the run's window, and the current symbol's fills-a-day cap leaves them acting.
    /// How often: per verb's lowering.
    fn live(&self) -> bool {
        self.open_live().1
    }

    /// The run's recorder (`Books::pending`), boxed by its first verb.
    /// How often: per verb (its allocation once a run).
    fn pending(&mut self) -> &mut Pending {
        self.book.pending.get_or_insert_with(Box::default)
    }

    /// The broker refuses a reduce-only order while flat (`OrderBroker::rests_reduce_only_while_flat`
    /// is `false`, every live broker): an exit issued with its entry goes as that entry's OTO child.
    /// Asked by the verb that needs it, never at a pass's start.
    fn oto(&self) -> bool {
        !self.broker.rests_reduce_only_while_flat()
    }

    /// Makes the book `at` current, with its symbol's fills-a-day cap (its tick is looked up when
    /// needed).
    fn switch(&mut self, at: usize) {
        let open = self.open_live().0;
        self.book.at = at;
        self.grid_tick = OnceCell::new();
        self.open_live = OnceCell::from((open, open && self.book.uncapped(self.timestamp)));
    }
}

/// Reached only by an unwind out of a rule (a strategy file's catches a panic and runs on, `vike-rust-strategy`'s
/// host) and by [`crate::RuleRun::pass`]'s end: the order a builder was recording goes, as it went with the pass when
/// the recorder was the pass's own. The slots are emptied in place: the recorder stays made, so a front end's pass
/// that acts every tick allocates it once a run. A bar's and a fill's pass are forgotten once their rule returned, so
/// their normal path runs none of it. How often: per front-end pass between bars (a Rhai `on_tick`, per tick) and
/// per unwind; never on a bar's or a fill's normal path.
impl Drop for Tactics<'_> {
    #[cold]
    #[inline(never)]
    fn drop(&mut self) {
        if let Some(pending) = &mut self.book.pending {
            **pending = Pending::default();
        }
    }
}

/// `ticket` as a leg of an order list: an OTO child of the leg `parent`, cancelling `linked` (OCO).
/// Never a trailing order today: the language sends a trailing leg alone, priced from its entry's fill,
/// and links it to its exit's other legs itself.
fn list_leg(ticket: &TacticsBookTicket, parent: Option<usize>, linked: Vec<usize>) -> OrderListLeg {
    let (order_type, price, trigger_price) = match ticket.kind {
        OrderPlacement::Market => (OrderType::Market, None, None),
        OrderPlacement::Limit { price } => (OrderType::Limit, Some(price), None),
        OrderPlacement::Stop { trigger } => (OrderType::Stop, None, Some(trigger)),
        OrderPlacement::StopLimit { trigger, limit } => {
            (OrderType::StopLimit, Some(limit), Some(trigger))
        }
        OrderPlacement::TakeProfit { trigger, limit } => {
            (OrderType::TakeProfit, limit, Some(trigger))
        }
        OrderPlacement::Trailing { activation, .. } => (OrderType::Trailing, None, activation),
        OrderPlacement::Pegged { .. } | OrderPlacement::Iceberg { .. } => {
            unreachable!("a standalone order is never held for a list (`Tactics::send_entry`)")
        }
    };
    OrderListLeg {
        side: ticket.side,
        qty: ticket.size,
        order_type,
        price,
        trigger_price,
        trail: match ticket.kind {
            OrderPlacement::Trailing { trail, .. } => Some(trail),
            _ => None,
        },
        reduce_only: ticket.reduce_only,
        time_in_force: TimeInForce::Gtc,
        parent,
        contingency: (!linked.is_empty()).then_some(ContingencyType::Oco),
        linked,
        order_client_id: None,
    }
}

impl Tactics<'_> {
    /// The symbol the verbs and reads act on: the run's own ([`SymbolId::OWN`]), or the one [`Tactics::on`]
    /// made current.
    pub fn symbol(&self) -> SymbolId {
        self.book.symbol
    }

    /// The id of the symbol named `name` (`vike_model::OrderBroker::symbol`, the one door from text; `""` the
    /// run's own): what [`Tactics::on`], [`Tactics::position_of`] and [`Tactics::price_of`] take. It searches
    /// by name: ask it once and keep the id. `None` for a symbol the broker does not trade.
    pub fn symbol_of(&self, name: &str) -> Option<SymbolId> {
        self.broker.symbol(name)
    }

    /// Trades `symbol` from here on: the order a builder is recording is lowered first, and every
    /// verb and read after it (`position`, `price`, `sizing`, `tick`, `lots`, ...) is `symbol`'s
    /// until the next `on` or the hook's end (each hook starts on the run's own, [`SymbolId::OWN`]). A
    /// declared symbol (`crate::RuleRun::trades`) is its declared book; another gets its book on first use,
    /// and the broker answers for it as for any id: an id past its universe is refused. ⚠ Live, a mount
    /// trades the symbols its run declared (`crate::RuleRun::trades`, which the daemon declares as the mount's
    /// legs) and REFUSES every order on another symbol.
    pub fn on(&mut self, symbol: SymbolId) -> &mut Self {
        self.flush();
        self.refuse_awaiting();
        self.book.resolve(&*self.broker);
        let at = self.book.add(symbol);
        if at != self.book.at {
            self.switch(at);
        }
        self
    }

    /// The position on `symbol`, whichever symbol is current: positive long, negative short.
    pub fn position_of(&self, symbol: SymbolId) -> f64 {
        self.broker.position(symbol)
    }

    /// The last mark of `symbol`, whichever symbol is current (`vike_model::OrderBroker::price`).
    pub fn price_of(&self, symbol: SymbolId) -> f64 {
        self.broker.price(symbol)
    }

    /// The run's symbol universe, its ids in the run's order (`vike_model::OrderBroker::symbols`): an iterator of
    /// ids, so a read allocates nothing; none on a broker with no universe.
    pub fn symbols(&self) -> SymbolIds {
        self.broker.symbols()
    }

    /// The text of `symbol` (`vike_model::OrderBroker::symbol_name`), for a log line or a display, never a decision;
    /// `""` for an id past the universe.
    pub fn symbol_name(&self, symbol: SymbolId) -> &str {
        self.broker.symbol_name(symbol)
    }

    /// What one unit of `symbol`'s quantity is worth (`vike_model::OrderBroker::contract_value`), `None` where the
    /// broker cannot answer for it.
    pub fn contract_value(&self, symbol: SymbolId) -> Option<vike_model::ContractValue> {
        self.broker.contract_value(symbol)
    }

    /// The engine's step index now (`vike_model::OrderBroker::index`): bars processed so far minus one.
    pub fn index(&self) -> usize {
        self.broker.index()
    }

    /// The engine's time now, epoch ms (`vike_model::OrderBroker::now`): on a bar, the bar's CLOSE; in a fill's hook,
    /// the fill's.
    pub fn now(&self) -> i64 {
        self.broker.now()
    }

    /// Every row of the perp-metrics input at `input` among the run's declared inputs seen by now, oldest first
    /// (`vike_model::OrderBroker::perp_metrics`); empty before its first row and for a place naming no perp input.
    pub fn perp_metrics(&self, input: InputId) -> &[PerpMetric] {
        self.broker.perp_metrics(input)
    }

    /// The volume-weighted price `qty` units on `side` would pay against `symbol`'s resting book now
    /// (`vike_model::OrderBroker::quote_vwap`); `None` where the broker has no book or its depth does not cover `qty`:
    /// do not trade that size.
    pub fn quote_vwap(&self, symbol: SymbolId, side: OrderSide, qty: f64) -> Option<f64> {
        self.broker.quote_vwap(symbol, i32::from(side), qty)
    }

    /// The size displayed on `side` of `symbol`'s book at `limit_px` or better
    /// (`vike_model::OrderBroker::depth_within_price`); `0.0`, nothing available, where the broker has no book.
    pub fn depth_within_price(&self, symbol: SymbolId, side: OrderSide, limit_px: f64) -> f64 {
        self.broker.depth_within_price(symbol, i32::from(side), limit_px)
    }

    /// The position: positive long, negative short.
    #[inline]
    pub fn position(&self) -> f64 {
        self.broker.position(self.book.symbol)
    }

    /// The average entry price of the open lots, first in first out, NaN when none is open: one lot's
    /// own price, several averaged by the contract's value (`vike_model::ContractValue::add_quantity_price`,
    /// the symbol's `vike_model::OrderBroker::contract_value`). Not the engine's position average
    /// (`vike_model::OrderBroker::average_price`), which keeps its price through a partial close where
    /// first in, first out drops the oldest lot's.
    pub fn avg_entry_price(&self) -> f64 {
        match self.book.lots.as_slice() {
            [] => f64::NAN,
            [one] => one.price,
            many => {
                let value = self.value();
                let (held, quantity_price) =
                    many.iter().fold((0.0, 0.0), |(held, quantity_price), l| {
                        (
                            held + l.qty,
                            value.add_quantity_price(held, quantity_price, l.qty, l.price),
                        )
                    });
                quantity_price / held
            }
        }
    }

    /// Account equity now (`vike_model::OrderBroker::equity`).
    pub fn equity(&self) -> f64 {
        self.broker.equity()
    }

    /// The current symbol's trading status now (`vike_model::OrderBroker::trading_status`, decision 0305): the
    /// account's right to trade on the route that symbol trades on.
    pub fn trading_status(&self) -> vike_model::TradingStatus {
        self.broker.trading_status(Some(self.book.symbol))
    }

    /// What a size is worked out from, now: the equity, the symbol's value
    /// (`vike_model::OrderBroker::contract_value`, linear 1 when the broker states none), the header's
    /// commission, and the run's slippage and quantity step (else the lot size of the broker's grid);
    /// on a symbol not the run's own, no slippage and the grid's lot size.
    pub fn sizing(&self) -> TacticsSizing {
        let own = self.book.at == 0;
        let (equity, value) = (self.broker.equity(), self.value());
        let lot = self.grid().and_then(|g| g.lot_size);
        TacticsSizing {
            equity,
            value,
            commission: self.setup.header.commission,
            slippage: if own { self.setup.slippage } else { 0.0 },
            qty_step: self.setup.qty_step.filter(|_| own).or(lot),
            lot,
        }
    }

    /// The size an entry or a free order stating none takes in this run: the strategy's `size` setting as its host
    /// resolved it (`crate::RuleRun::trade_size`: the run's, else the header's default), else 10% of equity. An opaque
    /// value for an order sized at a price of its own: `strategy.sizing().order_units_for(strategy.size(), level)`.
    pub fn size(&self) -> TradeSize {
        self.setup.size
    }

    /// The last mark of the symbol (`vike_model::OrderBroker::price`).
    pub fn price(&self) -> f64 {
        self.broker.price(self.book.symbol)
    }

    /// The current symbol's contract value (`vike_model::OrderBroker::contract_value`), linear 1 when the
    /// broker states none.
    fn value(&self) -> vike_model::ContractValue {
        self.broker.contract_value(self.book.symbol).unwrap_or_default()
    }

    /// The current symbol's grid (`vike_model::OrderBroker::instrument_grid`).
    fn grid(&self) -> Option<vike_model::Grid> {
        self.broker.instrument_grid(self.book.symbol)
    }

    /// The run's trading window as `crate::RuleRun::trading` states it, `(from_ms, to_ms)` with `to_ms` the
    /// window's last bar; `None` when the run states none (a paper or live mount, which has no end).
    /// What a rule that reads its run's clock reads, never a date of its own.
    pub fn window(&self) -> Option<(i64, i64)> {
        self.setup.window
    }

    /// The input `name` as of now ([`crate::TacticsInput`]): its bars that have closed, oldest first, what the
    /// broker answers (`vike_model::OrderBroker::input_bars`). `name` is one the rule declares
    /// ([`crate::Rule::inputs`]); any other reads nothing, as an input before its first bar closes does.
    pub fn input(&self, name: &'static str) -> TacticsInput<'_> {
        self.input_at(self.input_place(name))
    }

    /// The input at `place` among the run's declared inputs (`vike_model::Strategy::inputs`), as [`Tactics::input`]
    /// reads it: the door of a rule that holds its inputs' places itself (a Rhai script's `input(name)`, its
    /// names placed once at compile). A place past the declared inputs reads nothing.
    pub fn input_at(&self, place: InputId) -> TacticsInput<'_> {
        let broker: &dyn OrderBroker = &*self.broker;
        TacticsInput::read(broker.input_bars(place), broker)
    }

    /// The place of the input `name` among the rule's declared inputs (`Books::inputs`), found by its text on
    /// the literal's first read of a run and by its address and length after (`Books::input_places`). A name
    /// the rule does not declare is the place past the declared ones, which reads nothing.
    fn input_place(&self, name: &'static str) -> InputId {
        let mut known = self.book.input_places.borrow_mut();
        if let Some(&(_, place)) = known.iter().find(|(known, _)| std::ptr::eq(*known, name)) {
            return place;
        }
        let declared = &self.book.inputs;
        let place =
            InputId::nth(declared.iter().position(|d| **d == *name).unwrap_or(declared.len()));
        known.push((name, place));
        place
    }

    /// The input `name`'s WHOLE series, the bars still to come included, oldest first: the one read that
    /// looks into the future (`vike_model::OrderBroker::input_whole`, decision 0271's amendment of
    /// 2026-11-14), what a frame read with lookahead on is built from (`crate::higher::HigherTimeframeSourceAhead`).
    /// `None` where none is served: paper, live, and the backtest of a file whose header does not say
    /// `runs_on = "backtest"`. A rule that reads it belongs in a file marked so, its `why` starting "looks
    /// into the future". Copied across a strategy file's boundary on every call: read it once.
    pub fn input_whole(&self, name: &'static str) -> Option<&[Bar]> {
        self.broker.input_whole(self.input_place(name))
    }

    /// The run's closed trades so far, in the order the fills closed them: the broker's closed-trade
    /// ledger (`vike_model::OrderBroker::closed_trades`, one row per part of an entry a fill closed, each
    /// net of its share of both commissions), the one the run's report counts, never a second booking.
    /// In a backtest of one strategy they are the rule's own. A fill's rows are in it before the rule
    /// hears that fill, so an [`crate::Rule::after_fill`] reads the row its fill closed.
    ///
    /// `None` where the broker keeps no ledger, which is NOT "nothing closed yet": the simulator and a
    /// paper or live mount always keep one, empty before the first close.
    pub fn closed_trades(&self) -> Option<&[TradeClosedRow]> {
        self.broker.closed_trades()
    }

    /// The net of [`Tactics::closed_trades`], each row's added in closing order from `0.0`; `None`
    /// where the broker keeps no ledger. Where the broker's history only grows
    /// (`vike_model::OrderBroker::history_only_grows`, the simulator's) the rows an earlier call added
    /// are not added again, so a rule reading it every bar pays its new rows: the same sum, in the same
    /// order.
    pub fn closed_net(&self) -> Option<f64> {
        let rows = self.closed_trades()?;
        let (seen, net) = self.book.closed_net.get();
        let kept = seen <= rows.len() && self.broker.history_only_grows();
        let (from, net) = if kept { (seen, net) } else { (0, 0.0) };
        let net = rows[from..].iter().fold(net, |net, row| net + row.net);
        self.book.closed_net.set((rows.len(), net));
        Some(net)
    }

    /// The lots still open, oldest first, each named by the entry it is.
    pub fn open_trades(&self) -> &[TacticsBookLot] {
        &self.book.lots
    }

    /// The entries still bound, oldest first (`crate::RuleRun::bound_exits`).
    pub fn bindings(&self) -> &[TacticsBookBinding] {
        &self.book.bindings
    }

    /// Where a stop for `side` at `price` lands on the tick grid: a buy stop up, a sell stop down
    /// (`vike_model::snap_stop`). The price itself when no tick is known.
    pub fn snap_stop(&self, side: OrderSide, price: f64) -> f64 {
        snap_stop(i32::from(side), price, self.tick())
    }

    /// Where a limit for `side` at `price` lands: a buy limit down, a sell limit up
    /// (`vike_model::snap_limit`).
    pub fn snap_limit(&self, side: OrderSide, price: f64) -> f64 {
        snap_limit(i32::from(side), price, self.tick())
    }

    /// The tick the two snaps above and a trail use (`crate::RuleRun::tick`, else the broker's grid),
    /// `None` when neither is known: what a front end that snaps outside this object reads
    /// (`vike-rhai`'s `strategy.snap_stop`). The grid is asked once a pass, on the first read; nothing
    /// moves it during a pass, so the answer is the one the pass's start would have read.
    pub fn tick(&self) -> Option<f64> {
        *self.grid_tick.get_or_init(|| self.setup.tick_of(|| self.grid(), self.book.at == 0))
    }

    /// An entry under `name`, on the name's side: `entry(Long)` buys, `entry(Short)` sells,
    /// `entry(Long.part(2))` is a second entry of the long side, `entry(side)` takes a variable side.
    /// A market order unless it states a level. Naming one again replaces it. Does nothing outside
    /// the trading window. A declared name (`names!(Guard)`) states no side: an entry under one is
    /// refused by name.
    pub fn entry(&mut self, name: impl Into<Name>) -> &mut TacticsEntry {
        self.flush();
        let entry = TacticsEntry::new(self.named(name), self.setup.size);
        self.pending().entry.insert(entry)
    }

    /// A free order under `name`, on the name's side, neither an entry nor a close.
    pub fn order(&mut self, name: impl Into<Name>) -> &mut TacticsOrder {
        self.flush();
        let entry = TacticsEntry::new(self.named(name), self.setup.size);
        self.pending().order.insert(TacticsOrder { entry })
    }

    /// A close of the lots of `name` (what is bound to them under `crate::RuleRun::bound_exits`). A
    /// close of a name not held does nothing.
    pub fn close(&mut self, name: impl Into<Name>) -> &mut TacticsClose {
        self.flush();
        let lots = Some(self.named(name));
        self.pending().close.insert(TacticsClose { lots, size: None, here: false })
    }

    /// `name`, filed on the run's first sight of it (`Books::register`); a second label under its id
    /// is kept as the refusal of the order this verb records (`Pending::clash`).
    fn named(&mut self, name: impl Into<Name>) -> Name {
        let name = name.into();
        if let Err(why) = self.book.register(name) {
            self.pending().clash = Some(why);
        }
        name
    }

    /// The refusal of the recorded order: its verb's clash, else the first name its options name
    /// (a group, the lots an exit protects) that clashes as it is filed.
    fn clash(&mut self, options: impl IntoIterator<Item = Name>) -> Option<RefusalTacticsName> {
        let clash = self.pending().clash.take();
        clash.or_else(|| options.into_iter().find_map(|n| self.book.register(n).err()))
    }

    /// Refuses with `why` an order whose names clash (`Books::register`): nothing is sent or cancelled,
    /// and the broker ends it `Denied` under an id of its own (`OrderBroker::deny`, the refusal typed), as
    /// terms no kind states are refused. Outside the trading window nothing happens, as for any verb.
    fn refuse_clash(&mut self, label: &str, size: f64, why: &RefusalTacticsName) {
        if self.live() {
            self.broker.deny(self.book.symbol, label, size, why.error_code());
        }
    }

    /// A close of the whole position.
    pub fn close_all(&mut self) -> &mut TacticsClose {
        self.flush();
        self.pending().close.insert(TacticsClose { lots: None, size: None, here: false })
    }

    /// An exit named `name` protecting the lots of `name` (another's with [`TacticsExit::from`]), or an
    /// entry of that name still to come. Issuing it again moves its legs in place; one that has
    /// fired stays spent while its lots live.
    pub fn exit(&mut self, name: impl Into<Name>) -> &mut TacticsExit {
        self.flush();
        let name = self.named(name);
        self.pending().exit.insert(TacticsExit {
            name,
            lots: name,
            size: None,
            take: None,
            stop: None,
            trail: None,
            group: None,
            label: None,
        })
    }

    /// Cancels every order under `name` (on the current symbol), all legs of an exit included, and
    /// what it waits for or holds.
    pub fn cancel(&mut self, name: impl Into<Name>) {
        self.flush();
        let name = self.named(name);
        if let Some(why) = self.pending().clash.take() {
            return self.refuse_clash(&name.label(), 0.0, &why);
        }
        self.book.awaiting_stop.retain(|e| e.name != name);
        self.book.waiting.retain(|w| w.name != name);
        self.book.waiting_guards.retain(|w| w.name != name);
        self.book.dormant.retain(|d| d.name != name);
        self.book.pull_where(self.broker, |n| n.name == name);
    }

    /// Cancels every order on the current symbol.
    pub fn cancel_all(&mut self) {
        self.flush();
        self.book.awaiting_stop.clear();
        self.book.waiting.clear();
        self.book.waiting_guards.clear();
        self.book.dormant.clear();
        self.book.pull_where(self.broker, |_| true);
    }

    /// Publishes `forecast` for the current symbol (book W35, `vike_model::OrderBroker::publish_forecast`):
    /// nothing is sent and no order moves; the broker records it at its time. Inside the run's window
    /// only, as an order is placed: a pass before the window publishes nothing.
    pub fn forecast(&mut self, forecast: vike_model::Forecast) {
        self.flush();
        if self.open_live().0 {
            self.broker.publish_forecast(self.book.symbol, forecast);
        }
    }

    /// The end of a hook: the last builder's order, then what the pass held back on each symbol,
    /// the run's own first. It leaves nothing recorded (`flush` takes every slot), which the next
    /// pass counts on: the recorder is the run's (`Books::pending`).
    pub(crate) fn finish(&mut self) {
        // the last order is lowered here: an entry goes at once when the pass held nothing before it and no entry
        // waits for a stop (`Books::last`), the one order the walk below would send, alone; a pass that held nothing
        // skips the walk (`Books::held`). How often: per acting pass (per order)
        self.book.lowering_last = !self.book.held && self.book.awaiting_stop.is_empty();
        self.flush();
        self.book.lowering_last = false;
        self.refuse_awaiting();
        if self.book.held {
            for at in 0..self.book.all.len() {
                self.book.at = at;
                self.send_held();
            }
            self.book.held = false;
        }

        // the books' lists as the next bar tests them (`Books::quiet`). How often: per acting pass (per order)
        self.book.quiet = self.book.quiet_now();
    }

    /// Lowers the order a builder recorded, if any (`Tactics::flush_now`). Every verb starts with it and every pass
    /// ends with it, mostly with nothing recorded (a pass's first verb, a fill's pass), so it tests the four
    /// recorder slots alone: called out of line, the lowering's frame and its takes of the empty slots cost ~59
    /// instructions a call, 3 calls an order (callgrind 2026-12-25, core_stepper's `core` row). Its pattern names
    /// every field of `Pending`: a new slot does not compile until it is tested here.
    #[inline]
    fn flush(&mut self) {
        self.acted = true;
        // no recorder yet: the run's first verb records nothing before this test
        let Some(pending) = &self.book.pending else { return };
        // `clash` is the recorded order's refusal, set only with one of the four (`Tactics::named`)
        let Pending { entry, order, close, exit, clash: _ } = &**pending;
        if entry.is_some() || order.is_some() || close.is_some() || exit.is_some() {
            self.flush_now();
        }
    }

    /// Lowers the order a builder recorded, filing first the names its options named (a group, the lots an exit
    /// protects), as its verb filed its own; one whose names clash is refused. It takes every recorder slot: its
    /// pattern, as `Tactics::flush`'s, names every field of `Pending`, so a new slot compiles in neither until each
    /// has said what it does with it.
    #[inline(never)]
    fn flush_now(&mut self) {
        // binds nothing (the recorder exists: only a recorded order gets here): the takes below stand between calls on
        // `self`, so no pattern can hold them
        let Pending { entry: _, order: _, close: _, exit: _, clash: _ } = self.pending();
        if let Some(e) = self.pending().entry.take() {
            match self.clash(e.group) {
                Some(why) => {
                    let label = Self::shown(e.name, e.label.as_deref());
                    self.refuse_clash(&label, e.size.stated_units().unwrap_or(0.0), &why)
                }
                None if e.size.needs_stop() => {
                    // a second entry of the name in the pass replaces the first, as naming it again does
                    self.book.awaiting_stop.retain(|w| w.name != e.name);
                    self.book.awaiting_stop.push(e);
                }
                None => self.send_entry(e, None),
            }
        }
        if let Some(o) = self.pending().order.take() {
            let e = o.entry;
            match self.clash(e.group) {
                Some(why) => {
                    let label = Self::shown(e.name, e.label.as_deref());
                    self.refuse_clash(&label, e.size.stated_units().unwrap_or(0.0), &why)
                }
                None => self.send_free(e),
            }
        }
        if let Some(c) = self.pending().close.take() {
            match self.clash(None) {
                Some(why) => {
                    let lots = c.lots.unwrap_or(Name::NONE);
                    self.refuse_clash(&format!("drop {lots}"), c.size.unwrap_or(0.0), &why);
                }
                None => self.send_close(c),
            }
        }
        if let Some(x) = self.pending().exit.take() {
            match self.clash(x.group.into_iter().chain([x.lots])) {
                Some(why) => {
                    let label = Self::shown(x.name, x.label.as_deref());
                    self.refuse_clash(&label, x.size.unwrap_or(0.0), &why);
                }
                None => {
                    if !self.book.awaiting_stop.is_empty() {
                        self.send_awaiting(x.lots, x.stop);
                    }
                    self.send_exit(x)
                }
            }
        }
    }

    /// Sends the entry of `lots` waiting for its protective stop (`Books::awaiting_stop`), sized by `stop`, the
    /// stop of the first exit issued for those lots in its pass; with none, it is refused by name. Out of line, as
    /// only a `percent_risk` entry fills that list.
    #[cold]
    #[inline(never)]
    fn send_awaiting(&mut self, lots: Name, stop: Option<Level>) {
        if let Some(at) = self.book.awaiting_stop.iter().position(|e| e.name == lots) {
            let e = self.book.awaiting_stop.remove(at);
            self.send_awaited(e, stop);
        }
    }

    /// Refuses every entry still waiting for its protective stop: its pass, or its symbol's part of it, issued no
    /// exit for its lots. The list is empty again after it, as every pass leaves it. Every pass's end and `on` test
    /// its length alone: called out of line, the empty list's take and drop cost ~39 instructions a call, 3 calls an
    /// order (F0 and callgrind 2026-12-19, core_stepper's `core` row).
    #[inline]
    fn refuse_awaiting(&mut self) {
        if !self.book.awaiting_stop.is_empty() {
            self.refuse_awaiting_now();
        }
    }

    #[cold]
    #[inline(never)]
    fn refuse_awaiting_now(&mut self) {
        for e in std::mem::take(&mut self.book.awaiting_stop) {
            self.send_awaited(e, None);
        }
    }

    /// The awaiting list's one door to `Tactics::send_entry`, so that body has two copies: `flush`'s and this one.
    #[cold]
    #[inline(never)]
    fn send_awaited(&mut self, e: TacticsEntry, stop: Option<Level>) {
        self.send_entry(e, stop);
    }

    /// What an order is shown as: its own label, else its name's.
    fn shown<'l>(name: Name, label: Option<&'l str>) -> Cow<'l, str> {
        label.map_or_else(|| name.label(), Cow::Borrowed)
    }

    fn stop_at(&self, side: i32, price: f64) -> f64 {
        snap_stop(side, price, self.tick())
    }

    fn limit_at(&self, side: i32, price: f64) -> f64 {
        snap_limit(side, price, self.tick())
    }

    /// The kind an entry or a free order states: a market, a stop, a limit, or with both a
    /// stop-limit, whose trigger snaps as a limit does; chased, a pegged order at its own side of the
    /// touch; a limit with a visible size, an iceberg. `Err`, a refusal naming the verb, for terms no
    /// kind states: a chase with a level or a visible size, a visible size with no limit or with a
    /// stop, or one not above zero (a hidden order).
    fn kind_of(&self, side: i32, e: &TacticsEntry) -> Result<OrderPlacement, RefusalTacticsOrder> {
        let kind = match (e.stop, e.limit) {
            (None, None) => OrderPlacement::Market,
            (Some(level), None) => OrderPlacement::Stop { trigger: self.stop_at(side, level) },
            (None, Some(level)) => OrderPlacement::Limit { price: self.limit_at(side, level) },
            (Some(level), Some(limit)) => OrderPlacement::StopLimit {
                trigger: self.limit_at(side, level),
                limit: self.limit_at(side, limit),
            },
        };
        // the refusal names the order as it is shown: its own label, else its name's
        let name = || Self::shown(e.name, e.label.as_deref()).into_owned();
        if e.here && (kind != OrderPlacement::Market || e.chase || e.display.is_some()) {
            return Err(RefusalTacticsOrder::HereNotMarket { name: name() });
        }
        match (e.chase, e.display, kind) {
            (false, None, kind) => Ok(kind),
            (true, None, OrderPlacement::Market) => Ok(OrderPlacement::Pegged {
                peg: OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 },
            }),
            (true, ..) => Err(RefusalTacticsOrder::ChaseWithTerms { name: name() }),
            (false, Some(display), OrderPlacement::Limit { price }) if display > 0.0 => {
                Ok(OrderPlacement::Iceberg { price, display })
            }
            (false, Some(display), OrderPlacement::Limit { .. }) => {
                Err(RefusalTacticsOrder::IcebergNoSlice { name: name(), display })
            }
            (false, Some(display), _) => {
                Err(RefusalTacticsOrder::IcebergNotLimit { name: name(), display })
            }
        }
    }

    /// Refuses with `why` the order the rule stated under `name` (`leg`, shown as `label`): nothing
    /// is sent, and the broker ends it `Denied` under an id of its own (`OrderBroker::deny`, the refusal
    /// typed), the path an order the broker refuses at its intake takes. As a re-issue the seam cannot
    /// modify (`Tactics::place`), it cancels the order resting under that name and leg, and says so.
    fn refuse(
        &mut self,
        name: Name,
        label: &str,
        leg: TacticsBookLeg,
        size: f64,
        why: RefusalTacticsOrder,
    ) {
        let resting = self.book.named.iter().any(|n| n.rests() && n.name == name && n.leg == leg);
        self.book.pull_where(self.broker, |n| n.name == name && n.leg == leg);
        let why = if resting {
            RefusalTacticsOrder::RestingCancelled {
                refusal: Box::new(why),
                label: label.to_string(),
            }
        } else {
            why
        };
        self.broker.deny(self.book.symbol, label, size, why.error_code());
    }

    /// The side an entry or a free order takes, its name's; `Err` for a declared name, which states none.
    fn side_of(e: &TacticsEntry) -> Result<i32, RefusalTacticsOrder> {
        e.name.side().map(i32::from).ok_or_else(|| RefusalTacticsOrder::NameStatesNoSide {
            name: Self::shown(e.name, e.label.as_deref()).into_owned(),
        })
    }

    /// Sends the entry `e`, its size worked out at its price (`Tactics::units_of`), a `percent_risk` one's from
    /// `stop`, the protective stop its exit stated in the pass (`Tactics::send_awaiting`).
    /// `inline(always)`: into `flush`, as it was with one caller (its other, `Tactics::send_awaited`, is cold), F0 core
    /// 1M full: out of line it cost ~51 instr an order (callgrind 2026-12-19, the #4495 rise of +10.74M a run).
    #[inline(always)]
    fn send_entry(&mut self, e: TacticsEntry, stop: Option<Level>) {
        // outside the trading window a verb does nothing
        if !self.live() {
            return;
        }
        let sized = Self::side_of(&e).and_then(|side| {
            let kind = self.kind_of(side, &e)?;
            Ok((side, kind, self.units_of(&e, side, kind, stop)?))
        });
        let (side, kind, units) = match sized {
            Ok(sized) => sized,
            Err(why) => {
                let label = e.label.as_deref().map_or_else(|| e.name.label(), Cow::Borrowed);
                let size = e.size.stated_units().unwrap_or(0.0);
                return self.refuse(e.name, &label, TacticsBookLeg::Lot, size, why);
            }
        };
        if let Some(full) = self.entry_size(e.name, side, units) {
            let ticket = TacticsBookTicket::new(kind, side, full);
            // a standalone entry goes alone, so an exit issued with it waits for its fill; the pass's last order with
            // nothing held before it goes at once (`Books::last`)
            let hold = !self.book.lowering_last && self.oto() && !ticket.standalone() && !e.here;
            let naming =
                Naming { name: e.name, lots: e.name, group: e.group, label: e.label.as_deref() };
            let at = self.place(naming, TacticsBookLeg::Lot, ticket, e.here, hold);
            self.book.named[at].sizes = Some((units, full));
            // the pass's end sends it (`Books::held`)
            self.book.held |= hold;
        }
    }

    /// The units the entry or free order `e` (a `side` order of `kind`) takes: an `order_units` size as stated;
    /// any other kind worked out by the order layer's law (`vike_model::TradeSize::units`) at the price it enters at
    /// (a limit's or an iceberg's price, a stop's trigger, a stop-limit's limit, else the last price), from the
    /// current symbol's `Tactics::sizing`, the protective `stop` (snapped as its leg is) and the ATR over the
    /// symbol's own bars (`Tactics::atr_of`). `Err` names why it has none: under a lot, no stop, a stop on the
    /// wrong side, no ATR yet. The stated units are read in line; the rest is `Tactics::units_worked_out`'s.
    #[inline]
    fn units_of(
        &mut self,
        e: &TacticsEntry,
        side: i32,
        kind: OrderPlacement,
        stop: Option<Level>,
    ) -> Result<f64, RefusalTacticsOrder> {
        match e.size.stated_units() {
            Some(units) => Ok(units),
            None => self.units_worked_out(e, side, kind, stop),
        }
    }

    /// `Tactics::units_of` of any kind but `order_units`.
    #[inline(never)]
    fn units_worked_out(
        &mut self,
        e: &TacticsEntry,
        side: i32,
        kind: OrderPlacement,
        stop: Option<Level>,
    ) -> Result<f64, RefusalTacticsOrder> {
        let price = match kind {
            OrderPlacement::Limit { price } | OrderPlacement::Iceberg { price, .. } => price,
            OrderPlacement::Stop { trigger } => trigger,
            OrderPlacement::StopLimit { limit, .. } => limit,
            _ => self.price(),
        };
        let mut at = self.sizing().at(price, side);
        at.stop = stop.map(|level| self.stop_at(-side, Self::level_of(level, price, -side, false)));
        if let Some(length) = e.size.atr() {
            at.atr = self.atr_of(length);
        }
        e.size.units(&at).map_err(|short| {
            let (name, size) =
                (Self::shown(e.name, e.label.as_deref()).into_owned(), e.size.to_string());
            match short {
                TradeSizeShort::BelowLot => RefusalTacticsOrder::SizeBelowLot { name, size, price },
                TradeSizeShort::NeedsStop => RefusalTacticsOrder::SizeNeedsStop { name, size },
                TradeSizeShort::StopWrongSide => {
                    let stop = at.stop.unwrap_or(f64::NAN);
                    RefusalTacticsOrder::SizeStopWrongSide { name, size, stop, price }
                }
                TradeSizeShort::NeedsAtr => RefusalTacticsOrder::SizeNeedsAtr { name, size },
            }
        })
    }

    /// The ATR over `length` of the current symbol's own bars as the broker holds them
    /// (`vike_model::OrderBroker::bars`), Wilder's (`vike_indicators::indicators::Atr`, the ATR's one copy): fed the
    /// bars it has not taken (by place; a re-closed or replaced history taken again, `TacticsBookAtr::feed`), on the
    /// first entry that asks for it and on each after, never per bar. `NaN` before it has `length` bars.
    fn atr_of(&mut self, length: u32) -> f64 {
        let symbol = self.book.symbol;
        let bars = self.broker.bars(symbol);
        let atrs = &mut self.book.atr;
        let at = match atrs.iter().position(|a| a.symbol == symbol && a.length == length) {
            Some(at) => at,
            None => {
                atrs.push(TacticsBookAtr::new(symbol, length));
                atrs.len() - 1
            }
        };
        atrs[at].feed(bars)
    }

    fn send_free(&mut self, e: TacticsEntry) {
        if !self.live() || e.size.stated_units().is_some_and(|units| units.is_nan() || units <= 0.0)
        {
            return;
        }
        let side_kind = Self::side_of(&e).and_then(|side| Ok((side, self.kind_of(side, &e)?)));
        match side_kind
            .and_then(|(side, kind)| Ok((side, kind, self.units_of(&e, side, kind, None)?)))
        {
            Ok((side, kind, units)) => {
                let ticket = TacticsBookTicket::new(kind, side, units);
                let naming = Naming {
                    name: e.name,
                    lots: e.name,
                    group: e.group,
                    label: e.label.as_deref(),
                };
                self.place(naming, TacticsBookLeg::Free, ticket, false, false);
            }
            Err(why) => {
                let label = e.label.as_deref().map_or_else(|| e.name.label(), Cow::Borrowed);
                let size = e.size.stated_units().unwrap_or(0.0);
                self.refuse(e.name, &label, TacticsBookLeg::Free, size, why);
            }
        }
    }

    /// A close of `c.lots` (of the whole position for none) is a reduce-only market order named for
    /// those lots (`Name::dropping`), labelled `drop <lots>`; with `crate::RuleRun::stacked_closes`
    /// each is numbered, `drop <lots> <n>`, so no two share a name.
    fn send_close(&mut self, c: TacticsClose) {
        let (lots, whole) = match c.lots {
            Some(name) => (name, self.book.held_in(name)),
            None => (Name::NONE, self.position().abs()),
        };
        let size = c.size.map_or(whole, |s| s.min(whole));
        if self.live() && size > 0.0 {
            let ticket = TacticsBookTicket::exit(
                OrderPlacement::Market,
                closing_side(self.position()),
                size,
            );
            let (name, label) = if self.setup.stacked_closes {
                self.book.drops += 1;
                let n = self.book.drops;
                (lots.dropping().part(n), self.book.drop_label(lots, Some(n)))
            } else {
                (lots.dropping(), self.book.drop_label(lots, None))
            };
            if let Err(why) = self.book.register(name) {
                return self.refuse_clash(&label, size, &why);
            }
            let naming = Naming { name, lots, group: None, label: Some(&label) };
            self.place(naming, TacticsBookLeg::Drop, ticket, c.here, false);
        }
    }

    /// The size the entry `name` takes (`Tactics::lot_size`). An entry of size 0 with nothing to
    /// close cancels the one resting under its name, and so does an entry the `entries_max` limit
    /// refuses.
    /// `inline(always)`: its one caller, `Tactics::send_entry`, has two copies, and the one in `flush` called it out of
    /// line, F0 core 1M full: ~23 instr an order (callgrind 2026-12-19).
    #[inline(always)]
    fn entry_size(&mut self, name: Name, side: i32, size: f64) -> Option<f64> {
        let full = self.lot_size(side, size);
        // only an entry that got no size is asked whether it is at its limit: one that got a size reads no position
        // here (a second read of it cost ~70 instructions an order: callgrind 2026-12-25, core_stepper's `core` row)
        if full.is_some() || !self.live() {
            return full;
        }
        let held = self.position();
        let at_cap = size > 0.0
            && held != 0.0
            && (held > 0.0) == (side > 0)
            && self.book.entries_held() >= self.setup.header.entries_max;
        if size == 0.0 || at_cap {
            self.book.pull_where(self.broker, |n| n.name == name && n.leg == TacticsBookLeg::Lot);
        }
        full
    }

    /// The size an entry takes, fixed while it rests: an opposite position adds its own size, less
    /// any market close of it already sent this pass. A market entry the other way already sent this
    /// pass fills first, so this one meets the position that leaves: that entry's asked size, on top
    /// of the position held when it was on that entry's side. `None` when the side holds its
    /// `entries_max` limit. An entry of size 0 only closes: `None` when there is nothing to close.
    /// How often: per entry lowered.
    #[inline]
    fn lot_size(&self, side: i32, size: f64) -> Option<f64> {
        // the current book once (`Tactics::place`'s note)
        let book: &TacticsBook = self.book;
        let market = |leg: TacticsBookLeg, on: i32| {
            book.named.iter().filter(move |n| {
                n.rests()
                    && n.leg == leg
                    && n.ticket.side == on
                    && n.ticket.kind == OrderPlacement::Market
            })
        };
        let closes = || -> f64 { market(TacticsBookLeg::Drop, side).map(|n| n.ticket.size).sum() };
        let ahead: f64 = market(TacticsBookLeg::Lot, -side)
            .filter_map(|n| n.sizes)
            .map(|(asked, _)| asked)
            .sum();
        let held = self.position();
        let full = if !self.live() || size.is_nan() || size < 0.0 {
            None
        } else if ahead > 0.0 {
            let kept =
                if held != 0.0 && (held > 0.0) == (side < 0) { held.abs() - closes() } else { 0.0 };
            Some(size + kept.max(0.0) + ahead)
        } else if held == 0.0 {
            Some(size)
        } else if (held > 0.0) == (side > 0) {
            (book.entries_held() < self.setup.header.entries_max).then_some(size)
        } else {
            Some(size + (held.abs() - closes()).max(0.0))
        };
        full.filter(|&full| full > 0.0)
    }

    /// Sends an order under a name, or moves the one already resting under that name and leg in
    /// place: a modify, which keeps its place in the engine's queue. One the seam cannot modify
    /// (another kind, side or trail, or a close at this bar's close) is cancelled and placed anew.
    /// With `here` it fills at this bar's close (`OrderBroker::place_at_close`); an exit's leg is a
    /// leg of the exit its name is (`OrderBroker::place_exit_leg`, joining the exit the name's legs on
    /// the book joined). Its label is its own, else its name's, built only when it is sent. The index
    /// of its record.
    /// How often: per order lowered.
    fn place(
        &mut self,
        what: Naming<'_>,
        leg: TacticsBookLeg,
        ticket: TacticsBookTicket,
        here: bool,
        hold: bool,
    ) -> usize {
        let Naming { name, lots, group, label } = what;
        // the current book once: each `self.book` re-indexes `Books::all` with a bounds check (`Books`' `Deref`)
        let book: &mut TacticsBook = self.book;
        let lots_id = book.lots_id(lots);
        let epoch = book.opened[lots_id].1;
        if let Some(label) =
            label.filter(|_| matches!(leg, TacticsBookLeg::Lot | TacticsBookLeg::Free))
        {
            book.opened[lots_id].2 = Some(label.into());
        }
        let found = book.named.iter().position(|n| n.rests() && n.name == name && n.leg == leg);
        let mut kept_group = None;
        if let Some(i) = found {
            let n = &mut book.named[i];
            if !here && ticket.modifies(&n.ticket) {
                if let Some(id) = n.id
                    && !ticket.standalone()
                {
                    let (price, trigger) = ticket.modify_prices(&n.ticket);
                    self.broker.modify(id, Some(ticket.size), price, trigger);
                }
                n.ticket = ticket;
                n.epoch = epoch;
                if group.is_some() {
                    n.group = group;
                }
                if let Some(label) = label {
                    n.label = Some(label.into());
                }
                return i;
            }
            if let Some(id) = n.id {
                self.broker.cancel(id);
            }
            n.cancelled = true;
            kept_group = n.group;
        }
        let TacticsBookTicket { kind, side, size, reduce_only } = ticket;
        let (id, exit) = if hold {
            // sent at the end of the pass (`Tactics::send_held`)
            (None, None)
        } else {
            let symbol = book.symbol;
            let shown = label.map_or_else(|| name.label(), Cow::Borrowed);
            if here {
                (Some(self.broker.place_at_close(symbol, &shown, side, size, reduce_only)), None)
            } else if leg.is_guard() {
                let joins = book.joins(name);
                let id = self.broker.place_exit_leg(symbol, joins, &shown, side, size, kind);
                (Some(id), Some(joins.unwrap_or(id)))
            } else {
                (Some(self.broker.place(symbol, &shown, side, size, kind, reduce_only)), None)
            }
        };
        book.named.push(TacticsBookSentOrder {
            id,
            exit,
            name,
            leg,
            lots,
            lots_id,
            group: group.or(kept_group),
            label: label.map(Into::into),
            sizes: None,
            epoch,
            ticket,
            cancelled: false,
        });
        book.named.len() - 1
    }

    /// Sends the entries this pass held back (`OrderBroker::rests_reduce_only_while_flat` is
    /// `false`): each alone, or with the exit legs issued for it in the same pass as ONE order list,
    /// the entry the parent and its legs OTO children cancelling one another (OCO). A held leg whose
    /// entry was cancelled in the pass is dropped with it, never sent. Each takes the id its verb
    /// returned: `OrderBroker::place_group` answers one per leg, in leg order.
    ///
    /// The held entries are found in place, not collected first: sending one sets the ids of it and its guard legs
    /// alone, never another entry's, so each later entry is found as a list taken before would hold it. Collected,
    /// the list was one `malloc` and `free` an order (callgrind, `core 1000000`: 0.052 a bar).
    /// How often: per acting pass, per book (in a usual run, per order).
    fn send_held(&mut self) {
        // the current book once (`Tactics::place`'s note)
        let book: &mut TacticsBook = self.book;
        for i in 0..book.named.len() {
            let n = &book.named[i];
            if !(n.id.is_none() && n.rests() && n.leg == TacticsBookLeg::Lot) {
                continue;
            }
            let lots = n.lots;
            let kids: Vec<usize> = (0..book.named.len())
                .filter(|&k| {
                    let n = &book.named[k];
                    n.id.is_none() && n.rests() && n.leg.is_guard() && n.lots == lots
                })
                .collect();
            let entry = &book.named[i];
            if kids.is_empty() {
                let t = entry.ticket;
                let symbol = book.symbol;
                let label = entry.label();
                let id = self.broker.place(symbol, &label, t.side, t.size, t.kind, t.reduce_only);
                book.named[i].id = Some(id);
            } else {
                let mut legs =
                    vec![(entry.label().into_owned(), list_leg(&entry.ticket, None, Vec::new()))];
                for (at, &k) in kids.iter().enumerate() {
                    let others = (1..=kids.len()).filter(|&j| j != at + 1).collect();
                    let n = &book.named[k];
                    legs.push((n.label().into_owned(), list_leg(&n.ticket, Some(0), others)));
                }
                let ids = self.broker.place_group(book.symbol, legs);
                for (k, id) in std::iter::once(i).chain(kids).zip(ids) {
                    book.named[k].id = Some(id);
                }
            }
        }
        for n in book.named.iter_mut().filter(|n| n.id.is_none()) {
            n.cancelled = true;
        }
    }

    /// A level of an exit for a position `side` closes, entered at `entry`.
    fn level_of(level: Level, entry: f64, side: i32, take: bool) -> f64 {
        match level {
            Level::At(price) => price,
            Level::Percent(pct) if take => take_profit_price(entry, -side, entry * pct / 100.0),
            Level::Percent(pct) => stop_loss_price(entry, -side, entry * pct / 100.0),
        }
    }

    /// Protects the lots of `x.lots`, or an entry of that name still to come, from the next fill on.
    fn send_exit(&mut self, x: TacticsExit) {
        if !self.live() || self.spent(x.name) {
            return;
        }
        let what = Naming { name: x.name, lots: x.lots, group: x.group, label: x.label.as_deref() };
        let Naming { name, lots, group, .. } = what;
        let held = self.book.held_in(lots);
        let (side, whole, fresh) = if held > 0.0 {
            (closing_side(self.position()), held, false)
        } else {
            let coming = self
                .book
                .named
                .iter()
                .find(|n| n.rests() && n.leg == TacticsBookLeg::Lot && n.lots == lots);
            let Some(coming) = coming else { return };
            (-coming.ticket.side, coming.ticket.size, coming.id.is_none())
        };
        let want = x.size.map_or(whole, |s| s.min(whole));
        let size = self.claimed(name, lots, want, whole, group);
        self.book.dormant.retain(|d| d.name != name);
        let bound = self.book.bound_exits;
        if bound && size <= LOT_DUST {
            // The entry's other exits hold all of it: this one gets no order.
            self.pull_guard(name);
            return;
        }
        // Live (`oto`), an exit for an entry still to come never rests reduce-only while flat: sent
        // in this pass with its entry, its legs go as that entry's OTO children (`Tactics::send_held`);
        // once its entry was sent alone, it waits for the entry's fill here unless its legs already
        // rest as children.
        let children = held <= 0.0 && self.oto();
        let has_legs =
            self.book.named.iter().any(|n| n.rests() && n.name == name && n.leg.is_guard());
        if held <= 0.0 && (bound || x.relative() || (children && !fresh && !has_legs)) {
            self.wait_for_entry(what, side, size, &x);
            return;
        }
        let hold = children && fresh;
        let entry = self.book.entry_price(lots).unwrap_or(f64::NAN);
        let take = x.take.map(|l| Self::level_of(l, entry, side, true));
        let cut = x.stop.map(|l| Self::level_of(l, entry, side, false));
        if bound && take.is_none() && cut.is_none() && x.trail.is_none() {
            self.book.dormant.push(TacticsBookDormantExit { name, lots, size, group });
        }
        // A trail with no offset is an if-touched order, and is placed ahead of the target.
        let touch = x.trail.filter(|c| c.by_ticks == 0.0);
        if let Some(trail) = touch {
            self.rest_trail(what, side, size, trail);
        }
        self.rest_levels(what, (side, size), (take, cut), hold);
        match x.trail {
            Some(_) if touch.is_some() => {}
            Some(trail) => self.rest_trail(what, side, size, trail),
            None => self.pull_leg(name, TacticsBookLeg::Trail),
        }
    }

    /// Whether the exit `name` has fired for the lots it covers. Under `bound_exits` it is live again
    /// once another entry has filled under those lots' name since (an exit is spent per entry fill).
    fn spent(&self, name: Name) -> bool {
        let book = &*self.book;
        let fresh = |lots: usize, opened: usize| !book.bound_exits || book.opened[lots].1 == opened;
        book.spent.iter().any(|&(exit, lots, opened)| exit == name && fresh(lots, opened))
    }

    /// What the exit `name` takes of `lots`, which hold `whole`: `want`, less what the entry's other
    /// exits hold (`bound_exits`), each in the order they were issued.
    fn claimed(&self, name: Name, lots: Name, want: f64, whole: f64, group: Option<Name>) -> f64 {
        if !self.book.bound_exits {
            return want;
        }
        want.min(whole - self.book.reserved(name, lots, group)).max(0.0)
    }

    /// Takes the legs of the exit `name` off the book, and what it waits for or holds.
    fn pull_guard(&mut self, name: Name) {
        self.book.waiting.retain(|w| w.name != name);
        self.book.waiting_guards.retain(|w| w.name != name);
        self.book.dormant.retain(|d| d.name != name);
        self.book.pull_where(self.broker, |n| n.name == name && n.leg.is_guard());
    }

    /// An exit's stop and target, `(side, size)` each, the stop placed first; with `hold`, as OTO
    /// children of the entry this pass holds back.
    fn rest_levels(
        &mut self,
        what: Naming<'_>,
        (side, size): (i32, f64),
        (take, cut): (Option<f64>, Option<f64>),
        hold: bool,
    ) {
        let take = take.map(|p| {
            TacticsBookTicket::exit(
                OrderPlacement::Limit { price: self.limit_at(side, p) },
                side,
                size,
            )
        });
        let cut = cut.map(|p| {
            TacticsBookTicket::exit(
                OrderPlacement::Stop { trigger: self.stop_at(side, p) },
                side,
                size,
            )
        });
        for (leg, ticket) in [(TacticsBookLeg::Cut, cut), (TacticsBookLeg::Take, take)] {
            match ticket {
                Some(ticket) => {
                    self.place(what, leg, ticket, false, hold);
                }
                None => self.pull_leg(what.name, leg),
            }
        }
    }

    fn pull_leg(&mut self, name: Name, leg: TacticsBookLeg) {
        self.book.pull_where(self.broker, |n| n.name == name && n.leg == leg);
    }

    /// An exit for an entry still to come rests no stop and no target: they are sent when that entry
    /// fills (`Tactics::arm_waiting`), sized from what it opened. Its trailing leg waits for the fill
    /// as every trailing leg issued with its entry does.
    fn wait_for_entry(&mut self, what: Naming<'_>, side: i32, size: f64, x: &TacticsExit) {
        let Naming { name, lots, group, label } = what;
        self.book.pull_where(self.broker, |n| n.name == name && n.leg.is_guard());
        self.book.waiting_guards.retain(|w| w.name != name);
        self.book.waiting_guards.push(TacticsBookWaitingGuard {
            name,
            lots,
            size: x.size,
            claim: size,
            take: x.take,
            cut: x.stop,
            group,
            label: label.map(Into::into),
        });
        match x.trail {
            Some(trail) => self.rest_trail(what, side, size, trail),
            None => self.book.waiting.retain(|w| w.name != name),
        }
    }

    /// The stops and targets that waited for the entry of `lots`, sent now that it has filled at
    /// `price`. A leg the price is already past is sent alone, so the engine fills it where the walk
    /// goes on and its other leg does not fill as well.
    pub(crate) fn arm_waiting(&mut self, lots: Name, price: f64) {
        // One at a time, oldest first: those still waiting hold their claims while each is sized.
        while let Some(i) = self.book.waiting_guards.iter().position(|w| w.lots == lots) {
            let w = self.book.waiting_guards.remove(i);
            let held = self.book.held_in(w.lots);
            if !self.live() || held <= 0.0 || self.spent(w.name) {
                continue;
            }
            let want = w.size.map_or(held, |s| s.min(held));
            let size = self.claimed(w.name, w.lots, want, held, w.group);
            if size <= LOT_DUST {
                self.pull_guard(w.name);
                continue;
            }
            let side = closing_side(self.position());
            let take = w.take.map(|l| Self::level_of(l, price, side, true));
            let cut = w.cut.map(|l| Self::level_of(l, price, side, false));
            let up = f64::from(side);
            let cut_past = cut.is_some_and(|p| up * (price - self.stop_at(side, p)) >= 0.0);
            let take_past = take.is_some_and(|p| up * (self.limit_at(side, p) - price) >= 0.0);
            let (take, cut) = match (cut_past, take_past) {
                (true, _) => (None, cut),
                (false, true) => (take, None),
                (false, false) => (take, cut),
            };
            let what =
                Naming { name: w.name, lots: w.lots, group: w.group, label: w.label.as_deref() };
            self.rest_levels(what, (side, size), (take, cut), false);
            // With no level and no trailing leg, the exit keeps holding its share of the entry.
            let trailed = self
                .book
                .named
                .iter()
                .any(|n| n.rests() && n.name == w.name && n.leg == TacticsBookLeg::Trail);
            if w.take.is_none() && w.cut.is_none() && !trailed {
                let (name, lots, group) = (w.name, w.lots, w.group);
                self.book.dormant.push(TacticsBookDormantExit { name, lots, size, group });
            }
        }
    }

    /// An exit's trailing leg. With no entry held yet it waits for the entry's fill. One with no
    /// offset whose level the mark has already reached leaves with the next market fill.
    fn rest_trail(&mut self, what: Naming<'_>, side: i32, size: f64, trail: TacticsTrail) {
        let Naming { name, lots, group, label } = what;
        let Some(entry) = self.book.entry_price(lots) else {
            self.book.waiting.retain(|w| w.name != name);
            let lots_id = self.book.lots_id(lots);
            self.book.waiting.push(TacticsBookWaitingTrail {
                name,
                lots,
                lots_id,
                side,
                size,
                trail,
                group,
                label: label.map(Into::into),
            });
            return;
        };
        let tick = self.tick();
        if let Some(level) = touch_level(trail, entry, side, tick) {
            let mark = self.price();
            let reached = mark > 0.0 && trailing_activation_reached(side, mark, level);
            let ticket = if reached {
                TacticsBookTicket::exit(OrderPlacement::Market, side, size)
            } else {
                touch_ticket(level, side, size, self.setup.touch_at_market)
            };
            self.place(what, TacticsBookLeg::Trail, ticket, false, false);
            return;
        }
        let activation = Some(activation(trail, entry, side, tick));
        let distance = trail.by_ticks * tick.unwrap_or(0.0);
        let same = OrderPlacement::Trailing { trail: distance, activation };
        let resting = self
            .book
            .named
            .iter()
            .position(|n| n.rests() && n.name == name && n.leg == TacticsBookLeg::Trail);
        if let Some(i) = resting {
            if self.book.named[i].ticket.kind == same {
                let n = &mut self.book.named[i];
                if let Some(id) = n.id {
                    self.broker.modify(id, Some(size), None, None);
                }
                n.ticket.size = size;
                return;
            }
            // Issued again with other values, it is a new trail: what the old one has seen goes.
            self.pull_leg(name, TacticsBookLeg::Trail);
        }
        let joins = self.book.joins(name);
        let shown = label.map_or_else(|| name.label(), Cow::Borrowed);
        let id = self.broker.place_exit_leg(self.book.symbol, joins, &shown, side, size, same);
        let lots_id = self.book.lots_id(lots);
        let epoch = self.book.opened[lots_id].1;
        self.book.named.push(TacticsBookSentOrder {
            id: Some(id),
            exit: Some(joins.unwrap_or(id)),
            name,
            leg: TacticsBookLeg::Trail,
            lots,
            lots_id,
            group,
            label: label.map(Into::into),
            sizes: None,
            epoch,
            ticket: TacticsBookTicket::exit(same, side, size),
            cancelled: false,
        });
    }
}
