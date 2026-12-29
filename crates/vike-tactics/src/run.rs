//! [`RuleRun`], the ONE wrapper that makes a [`Rule`] a `vike_model::Strategy<B>` for every broker that
//! implements the portable order seam (`vike_model::OrderBroker`): the simulator's `OrderBrokerSimulator` in a
//! backtest, the live core's `LiveBroker` on paper and live. It feeds the language's book from the
//! three doors the seam has (a bar, a fill naming its order's id, an order's end) and runs the rule.
//!
//! A run trades its own symbol and those it declares ([`RuleRun::trades`]), one book each: a fill goes
//! to its symbol's book, an order's end to the book its id is filed in.

use vike_marketdata::Bar;
use vike_model::{
    Fill, FillMode, OrderBroker, OrderEvent, OrderEventKind, OrderStrategyId, RefusalOrderDenial,
    Strategy, SymbolId,
};

use crate::book::Books;
use crate::header::RuleDefaults;
use crate::rule::Rule;
use crate::tactics::{Setup, Tactics};

/// A rule mounted on its own symbol (and those it declares, [`RuleRun::trades`]), with a book for
/// each. Built with [`RuleRun::new`] and the builder options below; each switch is OFF by default.
pub struct RuleRun<R> {
    rule: R,
    setup: Setup,
    books: Books,
}

/// The four switches of [`RuleRun`] as one value a table can carry (a strategy gallery row's), each the
/// [`RuleRun`] option of its name; [`RuleRunOptions::OFF`] is a run's defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleRunOptions {
    /// [`RuleRun::bound_exits`].
    pub bound_exits: bool,
    /// [`RuleRun::stacked_closes`].
    pub stacked_closes: bool,
    /// [`RuleRun::fills_a_day`], `None` for no cap.
    pub fills_a_day: Option<usize>,
    /// [`RuleRun::touch_at_market`].
    pub touch_at_market: bool,
}

impl RuleRunOptions {
    /// Every switch off, as [`RuleRun::new`] builds a run.
    pub const OFF: RuleRunOptions = RuleRunOptions {
        bound_exits: false,
        stacked_closes: false,
        fills_a_day: None,
        touch_at_market: false,
    };
}

impl<R: Rule> RuleRun<R> {
    /// `rule` trading `symbol`, with the rule's own header. The rule's inputs ([`Rule::inputs`]) are read here,
    /// once: [`crate::Tactics::input`] reads an input by its place among them.
    pub fn new(rule: R, symbol: vike_marketdata::Symbol) -> Self {
        let setup = Setup {
            header: rule.defaults(),
            size: vike_model::TRADE_SIZE_DEFAULT,
            stacked_closes: false,
            fills_a_day: None,
            touch_at_market: false,
            slippage: 0.0,
            qty_step: None,
            tick: None,
            window: None,
        };
        let mut books = Books::new(symbol.as_str());
        books.inputs = rule.inputs().into_iter().map(String::into_boxed_str).collect();
        RuleRun { rule, setup, books }
    }
}

impl<R> RuleRun<R> {
    /// The symbols it trades beside its own, which a rule reaches through [`crate::Tactics::on`]:
    /// each keeps a book of its own. The run's own symbol, or one named twice, is one book.
    pub fn trades<S: AsRef<str>>(mut self, symbols: &[S]) -> Self {
        for symbol in symbols {
            self.books.declare(symbol.as_ref());
        }
        self
    }

    /// The header the run's verbs take instead of the rule's (a run's own override).
    pub fn defaults(mut self, header: RuleDefaults) -> Self {
        self.setup.header = header;
        self
    }

    /// The size an entry or a free order stating none takes: the strategy's `size` setting as its host resolved
    /// it (`vike_model::TradeSize::resolve`: the run's, else the file header's `[params.size] default`). Without
    /// it, `vike_model::TRADE_SIZE_DEFAULT`, 10% of equity.
    pub fn trade_size(mut self, size: vike_model::TradeSize) -> Self {
        self.setup.size = size;
        self
    }

    /// The tick levels on the run's own symbol snap to and a trail counts in. Without it, the
    /// broker's grid for the symbol (`vike_model::OrderBroker::instrument_grid`), which is also what
    /// every other symbol takes ([`RuleRun::trades`]); with neither, levels are sent as stated and a
    /// trail is zero.
    pub fn tick(mut self, tick: f64) -> Self {
        self.setup.tick = Some(tick);
        self
    }

    /// The verbs act on bars from `from_ms` up to, NOT including, `to_ms`: the window's last bar,
    /// on which only what a fill inside it makes the rule issue acts (its own walk is still to come).
    /// Without it they act on every bar.
    pub fn trading(mut self, from_ms: i64, to_ms: i64) -> Self {
        self.setup.window = Some((from_ms, to_ms));
        self
    }

    /// An exit belongs to the entry it was issued for: it sizes from, and dies with, what is still
    /// bound to the entries of its lots' name ([`crate::TacticsBookBinding`]), not what first-in first-out has
    /// left of their lots; one issued for an entry still to come waits for that entry's fill; a
    /// close of a name closes what is bound to it; the `entries_max` limit counts the entries still
    /// bound; and the exits of one entry share its quantity in the order they were issued, one that
    /// finds nothing left getting no order and one with no level holding its share all the same.
    /// Every fill still closes the oldest lots first.
    pub fn bound_exits(mut self, on: bool) -> Self {
        self.books.all.iter_mut().for_each(|book| book.bound_exits = on);
        self
    }

    /// Each close is an order of its own, so two closes of one name issued in one pass both fill.
    /// Without it the later replaces the earlier.
    pub fn stacked_closes(mut self, on: bool) -> Self {
        self.setup.stacked_closes = on;
        self
    }

    /// The most fills in one UTC day, counted per symbol: the fill that reaches it cancels every
    /// order of its symbol and closes what is held of it, and no verb acts on that symbol again
    /// until the day ends.
    pub fn fills_a_day(mut self, cap: usize) -> Self {
        self.setup.fills_a_day = Some(cap);
        self
    }

    /// A trail with no offset rests as a market once its level is touched, not as a limit there.
    pub fn touch_at_market(mut self, on: bool) -> Self {
        self.setup.touch_at_market = on;
        self
    }

    /// The four switches at once, as `options` states them (a cap of `None` lifts one set before).
    pub fn with(mut self, options: RuleRunOptions) -> Self {
        let RuleRunOptions { bound_exits, stacked_closes, fills_a_day, touch_at_market } = options;
        self.books.all.iter_mut().for_each(|book| book.bound_exits = bound_exits);
        self.setup.stacked_closes = stacked_closes;
        self.setup.fills_a_day = fills_a_day;
        self.setup.touch_at_market = touch_at_market;
        self
    }

    /// The four switches this run holds.
    pub fn options(&self) -> RuleRunOptions {
        RuleRunOptions {
            bound_exits: self.books.all[0].bound_exits,
            stacked_closes: self.setup.stacked_closes,
            fills_a_day: self.setup.fills_a_day,
            touch_at_market: self.setup.touch_at_market,
        }
    }

    /// What a market or stop fill on the run's own symbol is expected to pay over its price, in the
    /// quote, which [`crate::TacticsSizing::slipped`] adds against the trader. A read for a size only: the
    /// broker charges what it charges. Without it, none, as on every other symbol.
    pub fn slippage(mut self, amount: f64) -> Self {
        self.setup.slippage = amount;
        self
    }

    /// The quantity step a size on the run's own symbol worked out from money floors to
    /// ([`crate::TacticsSizing`]). Without it, the lot size of the broker's grid for the symbol
    /// (`vike_model::OrderBroker::instrument_grid`), which is also what every other symbol takes; with
    /// neither, sizes are not floored. A step that is not a positive number floors nothing,
    /// whatever the grid states.
    pub fn qty_step(mut self, step: f64) -> Self {
        self.setup.qty_step = Some(step);
        self
    }

    /// The rule.
    pub fn rule(&self) -> &R {
        &self.rule
    }

    /// The rule, to change what it holds between hooks.
    pub fn rule_mut(&mut self) -> &mut R {
        &mut self.rule
    }

    /// The label of the lots the order behind `fill` opens or closes, as a close of them shows them:
    /// the label their entry was sent with (`TacticsEntry::label`, else its name's), `""` for a fill no
    /// order of this run made. Display only. Read BEFORE the fill reaches the run, which may forget the
    /// order.
    pub fn lot_name(&self, fill: &Fill) -> String {
        let id = fill.order_strategy_id;
        let mut books = self.books.all.iter();
        let shown = books.find_map(|book| {
            let n = &book.named[book.filed(id)?];
            let own = book.opened[n.lots_id].2.as_deref();
            Some(own.map_or_else(|| n.lots.label().into_owned(), str::to_string))
        });
        shown.unwrap_or_default()
    }

    /// The label the order `id` names was sent with (`Long`, `Long 2`, `drop Short`, or its own
    /// `.label(text)`), `None` for an id no book of this run holds. Read BEFORE the order's fill or end
    /// reaches the run, which may forget the order.
    pub fn order_name(&self, id: OrderStrategyId) -> Option<String> {
        let mut books = self.books.all.iter();
        books.find_map(|book| book.filed(Some(id)).map(|at| book.named[at].label().into_owned()))
    }

    /// One pass of the verbs OUTSIDE a bar, at `ts`: `hook` reads and issues through [`Tactics`] as
    /// [`Rule::on_bar`] does, and what it issued is lowered when it returns. For a front end whose
    /// own hooks the seam reaches between bars (a Rhai script's `on_tick` and `on_stop`). Nothing
    /// settles here: an order that ended is still forgotten at the next bar.
    pub fn pass<B: OrderBroker>(
        &mut self,
        broker: &mut B,
        ts: i64,
        hook: impl FnOnce(&mut R, &mut Tactics<'_>),
    ) {
        let broker: &mut dyn OrderBroker = broker;
        self.books.resolve(&*broker);
        let mut strategy = Tactics::new(broker, &mut self.books, &self.setup, 0, None, ts);
        hook(&mut self.rule, &mut strategy);
        strategy.finish();
    }
}

impl<R: Rule> RuleRun<R> {
    /// `Strategy::on_fill` with the bar under way stated: `bar` is what [`Rule::after_fill`] reads.
    /// While a bar's fills are delivered the seam shows only the bars closed before it
    /// (`vike_model::OrderBroker::bars`), so `Strategy::on_fill` hands the rule the last of those; a
    /// runner that holds the bar being walked passes it here instead. A fill is INSIDE the bar under
    /// way, and [`Rule::after_fill`] runs, when a bar has closed and the fill is not at a close: decided by
    /// its MODE (`vike_model::Fill::mode`), never its stamp, because a fill at a bar's close is stamped at
    /// that bar's end, the next bar's open on a market that never closes (the owner's ruling of 2026-11-30).
    /// A fill at a close is judged by the trading window of the bar it closed (the last closed one), not by
    /// its stamp; every other fill by its stamp.
    /// The lots match by SYMBOL, as the closed-trade ledger's do: a fill goes to its symbol's book,
    /// and one of a symbol the run does not trade is not this rule's (an empty symbol on either side
    /// is a single-symbol mount's "mine"). [`Rule::after_fill`] starts on the run's own symbol, as
    /// every hook does.
    pub fn on_fill_within<B: OrderBroker>(&mut self, broker: &mut B, fill: &Fill, bar: &Bar) {
        fill_pass(&mut self.books, &self.setup, &mut self.rule, broker, fill, Some(bar));
    }
}

/// A fill's pass, compiled once here for every broker and rule: `bar` is the bar under way
/// ([`RuleRun::on_fill_within`]), else (`Strategy::on_fill`) the last bar closed, read from the broker.
/// Generic, the broker's reads were devirtualized in the crate that names the broker and inlined as its
/// split decided (the simulator's `bars_at` and `position_at`: 3 instructions a bar in or out). The book's
/// reads go by its index where the broker has one (`TacticsBook::read`).
fn fill_pass(
    books: &mut Books,
    setup: &Setup,
    rule: &mut dyn Rule,
    broker: &mut dyn OrderBroker,
    fill: &Fill,
    bar: Option<&Bar>,
) {
    books.resolve(&*broker);
    let Some(at) = books.of_fill(&*broker, fill.symbol) else { return };
    let book = &mut books.all[at];
    let last_closed;
    // the last closed bar's stamp, when this pass read the bars already: a fill's verbs close no bar, so one read
    // answers both (a strategy file pays a crossing a read)
    let mut closed_read = None;
    let bar = match bar {
        Some(bar) => bar,
        None => {
            let bars = broker.bars(book.symbol);
            closed_read = Some(bars.last().map(|b| b.timestamp));
            // with no bar closed yet nothing is inside one, so the rule does not run on this stand-in
            last_closed = bars.last().cloned().unwrap_or(Bar {
                timestamp: fill.timestamp,
                open: fill.price,
                high: fill.price,
                low: fill.price,
                close: fill.price,
                volume: 0.0,
                symbol: None,
            });
            &last_closed
        }
    };
    // the tick prices a trail that waited for this fill and the fills-a-day cap's close, nothing else: a book with
    // no trail waiting, on a run with no cap, asks the grid nothing (as a bar's pass that states no level)
    let priced = !book.waiting.is_empty() || setup.fills_a_day.is_some();
    let grid = || broker.instrument_grid(book.symbol);
    let tick = if priced { setup.tick_of(grid, at == 0) } else { None };
    let held = broker.position(book.symbol);
    // a fill no order of the book made (the engine's margin call) only closes lots
    let filed = book.filed(fill.order_strategy_id);
    let opened = book.on_fill(broker, setup, fill, filed, held, tick);
    // from here every return leaves the books' lists as the next bar tests them (`Books::quiet`)
    if filed.is_none() {
        books.quiet = books.quiet_now();
        return;
    }
    let closed =
        closed_read.unwrap_or_else(|| broker.bars(book.symbol).last().map(|b| b.timestamp));
    let at_close = fill.mode == FillMode::Close;
    let inside = !at_close && closed.is_some();
    let waited = opened.filter(|&lots| book.waiting_guards.iter().any(|w| w.lots == lots));
    if !inside && waited.is_none() {
        books.quiet = books.quiet_now();
        return;
    }
    // a fill at a close belongs to the bar it closed, the last closed one (its stamp is that bar's end, which
    // the window's `to` may be): its waiting exits act where that bar's verbs act; any other fill by its stamp,
    // the window's last bar acting on what a fill inside it makes the rule issue
    let window_ts = if at_close { closed.unwrap_or(fill.timestamp) } else { fill.timestamp };
    let last = setup.window.is_some_and(|(_, to)| fill.timestamp == to);
    let open = setup.open_at(window_ts) || (inside && last);
    let mut strategy = Tactics::new(broker, books, setup, at, Some(open), fill.timestamp);
    if let Some(lots) = waited {
        strategy.arm_waiting(lots, fill.price);
    }
    if inside {
        // every hook starts on the run's own symbol. A fill of its book is there already: `on` would lower nothing,
        // refuse nothing and move nowhere, at ~110 instructions a fill (callgrind 2026-12-25, core_stepper's `core`
        // row). A fill of another book moves to it.
        let own = if at == 0 {
            debug_assert!(strategy.symbol() == SymbolId::OWN, "the first book is the own symbol's");
            &mut strategy
        } else {
            strategy.on(SymbolId::OWN)
        };
        rule.after_fill(own, bar);
    }
    // as a bar's pass: only a verb leaves the pass's end an order to lower, refuse or send (an exit armed above was
    // sent at once), and with nothing recorded left the drop (an unwind's, `Tactics`' `Drop`) has nothing to empty,
    // so the pass is forgotten
    let acted = strategy.acted;
    if acted {
        strategy.finish();
    }
    std::mem::forget(strategy);
    debug_assert!(
        acted
            || (books.awaiting_stop.is_empty()
                && books.all.iter().all(|b| b.named.iter().all(|n| n.id.is_some() || !n.rests()))),
        "a pass in which no verb ran leaves nothing to refuse or send"
    );
    books.quiet = books.quiet_now();
}

/// A modify our gate refused ([`RuleRun`]'s `Strategy::on_order_event`): one refused as naming no order
/// ([`RefusalOrderDenial::NoSuchOrder`]) ends that order on its book, as its end would; any other leaves the order
/// working at its old terms. Cold: a refusal, heard with the ends (`vike_model::StrategyHears::ORDER_ENDS`).
#[cold]
#[inline(never)]
fn modify_refused(books: &mut Books, broker: &mut dyn OrderBroker, event: &OrderEvent) {
    let gone = matches!(
        event.kind,
        OrderEventKind::ModifyDenied { denial: RefusalOrderDenial::NoSuchOrder, .. }
    );
    if let Some(id) = event.order_strategy_id.filter(|_| gone) {
        books.rare(broker, Some(id));
    }
}

impl<B: OrderBroker, R: Rule> Strategy<B> for RuleRun<R> {
    /// The rule's own ([`Rule::inputs`]): a wrapper that drops them leaves the rule reading nothing.
    fn inputs(&self) -> Vec<String> {
        self.rule.inputs()
    }

    /// The symbols [`RuleRun::trades`] declared beside the own: a live mount declares each as a leg.
    fn symbols(&self) -> Vec<String> {
        self.books.declared.iter().map(|name| name.to_string()).collect()
    }

    /// The run's header commission ([`vike_model::Commission::schedule`]): a backtest charges it when
    /// its profile states none.
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        self.setup.header.commission.schedule()
    }

    /// The run's header slippage ([`vike_model::Slippage::table`]): a backtest charges it when
    /// the run states none.
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        self.setup.header.slippage.table()
    }

    /// What its hooks hear: its bars, its fills and its orders' ENDS ([`Self::on_order_event`] takes an ended order off
    /// its book and returns at once for anything else), with which a modify our gate refused comes too
    /// (`vike_model::StrategyHears::ORDER_ENDS`): one refused as naming no order is how a restored order that ended
    /// after the save ends (`crate::saved`). No tick, mark, reference quote, flow or order update: it implements none
    /// of those hooks, so an engine leaves it out of a market's tick table and builds it no `Accepted`.
    fn hears(&self) -> vike_model::StrategyHears {
        use vike_model::StrategyHears as H;
        H::ALL.without(
            H::TICKS.with(H::MARKS).with(H::REFERENCE_QUOTES).with(H::FLOW).with(H::ORDER_UPDATES),
        )
    }

    /// Out of line, as a strategy file reaches it through its vtable anyway: inlined into a wrapper (a codegen-unit
    /// split decides it) its 6-register prologue and 1 KB frame run before the wrapper's own early return
    /// (`crates/vike-bench/benches/core_stepper.rs`'s idle `Probe`: 3 instructions a bar out of line, 16 inlined).
    ///
    /// A plain bar (no order or exit on a book, the own symbol's index known, no verb) is field reads and writes around
    /// the rule's call: what a bar settles and the first index ask are `Books::rare`'s, what a verb recorded is
    /// `Tactics::finish`'s, each behind one test of fields and out of this line. Generic, this is compiled in the
    /// crate that names the broker, so anything else it held moved with that crate's split (117 to 127 instructions a
    /// bar in the core's bench, with no line of it changed).
    #[inline(never)]
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        let broker: &mut dyn OrderBroker = broker;
        // no order and no exit on any book: settling them does nothing (`TacticsBook::settle`). Kept by every door that
        // changes a book's lists (`Books::quiet`), never re-derived here
        debug_assert!(
            !self.books.quiet || self.books.quiet_now(),
            "a book's list changed outside the doors that keep `Books::quiet`"
        );
        if !self.books.quiet {
            self.books.rare(broker, None);
        }
        // the window and the fills-a-day cap are asked by the first verb that needs them, the recorder is the run's
        // (`Books::pending`): a bar with no verb builds neither
        let mut strategy =
            Tactics::new(broker, &mut self.books, &self.setup, 0, None, bar.timestamp);
        self.rule.on_bar(&mut strategy, bar);
        if strategy.acted {
            strategy.finish();
        }
        // nothing recorded is left (`finish` lowered it, and a pass with no verb recorded nothing), so the drop, which
        // empties the recorder an unwind left (`Tactics`' `Drop`), is skipped and leaves this line
        std::mem::forget(strategy);
    }

    // out of line for `on_bar`'s reason: inlined, its frame cost a caller +7 instructions a fill (F0, callgrind)
    #[inline(never)]
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        fill_pass(&mut self.books, &self.setup, &mut self.rule, broker, fill, None);
    }

    /// The end of one of the run's orders (cancelled, refused, expired, or filled whole) takes it
    /// off the book, and an exit waiting for an entry that ended with it dies too: `Books::rare`'s, out
    /// of this line, which tests the event's fields alone. A modify refused as naming no order
    /// (`vike_model::RefusalOrderDenial::NoSuchOrder`) is that order's end: a restored order whose end
    /// the old process heard after its last save is heard of no other way (`crate::saved`); its test is
    /// out of this line too (`modify_refused`), and an end pays nothing for it.
    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        let Some(id) = event.order_strategy_id.filter(|_| event.kind.is_terminal()) else {
            if matches!(event.kind, OrderEventKind::ModifyDenied { .. }) {
                modify_refused(&mut self.books, broker, event);
            }
            return;
        };
        self.books.rare(broker, Some(id));
    }

    /// The books a restart keeps (`crate::saved`): its orders by their ids, its lots, its exits, its fills-a-day
    /// cap. Always `Some`, so the state on disk is never an older book's.
    #[cold]
    #[inline(never)]
    fn save_state(&self) -> Option<vike_model::StrategyState> {
        crate::saved::save(&self.books)
    }

    /// Restores the books [`Self::save_state`] saved, or refuses in words a state of another version or of a symbol
    /// the run no longer trades, having loaded none of it (`crate::saved`).
    #[cold]
    #[inline(never)]
    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        crate::saved::load(&mut self.books, state)
    }
}
