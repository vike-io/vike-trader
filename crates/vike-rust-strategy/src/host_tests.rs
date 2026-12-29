use super::*;
use vike_model::{InputId, SymbolId, SymbolIds};
use vike_model::{OrderBroker, OrderPlacement, OrderStrategyId, OrderStrategyIds};

/// The fakes' universe by id: `BTCUSDT` the own symbol, `ETHUSDT` the next (where a fake lists a universe, in
/// that order).
const BTC: SymbolId = SymbolId::OWN;
const ETH: SymbolId = SymbolId::from_u32(1);

/// The `OrderBroker` reads no test in this module observes, answered with a neutral constant. Each
/// of the three stubs below (`FakeBroker`, `PanickingBroker`, `OtherBroker`) spells only the
/// methods it exists to differ on — `place` and `position` — and takes the rest from here.
macro_rules! inert_broker_reads {
    () => {
        fn price(&self, _symbol: SymbolId) -> f64 {
            0.0
        }
        fn equity(&self) -> f64 {
            0.0
        }
        fn bars(&self, _symbol: SymbolId) -> &[Bar] {
            &[]
        }
        fn index(&self) -> usize {
            0
        }
        fn now(&self) -> i64 {
            0
        }
    };
}

/// The `OrderBroker` verbs but `place` (`broker_vtable` binds the trait), inert in the stubs that
/// exist for something else. The two that mint an id are never called on them, and say so.
macro_rules! inert_order_verbs {
    () => {
        fn place_group(
            &mut self,
            _: SymbolId,
            _legs: Vec<(String, vike_model::OrderListLeg)>,
        ) -> Vec<OrderStrategyId> {
            unreachable!("no test places an order list on this broker")
        }
        fn modify(&mut self, _: OrderStrategyId, _: Option<f64>, _: Option<f64>, _: Option<f64>) {}
        fn cancel(&mut self, _order: OrderStrategyId) {}
        fn deny(
            &mut self,
            _: SymbolId,
            _label: &str,
            _quantity: f64,
            _error: vike_errors::ErrorCode,
        ) -> OrderStrategyId {
            unreachable!("no test refuses an order on this broker")
        }
        fn average_price(&self, _: SymbolId) -> f64 {
            0.0
        }
    };
}

#[derive(Default)]
struct FakeBroker {
    pos: f64,
    /// Every market order, as `(symbol, side, qty)`.
    submits: Vec<(SymbolId, i32, f64)>,
    /// Every `OrderBroker` verb the host received, spelled `verb(args)` with `{:?}` floats, in order, a placing
    /// verb's row ending ` = <the id it minted>`.
    orders: Vec<String>,
    /// The mount's counter every placing verb mints from (decision 0313).
    ids: OrderStrategyIds,
    /// The closed bars of the input [`FAKE_INPUT`]; every other place has none.
    input: Vec<Bar>,
    /// The whole series of [`FAKE_INPUT`] (`OrderBroker::input_whole`), every other place an empty one;
    /// `None`: no whole series served.
    whole: Option<Vec<Bar>>,
    /// What `OrderBroker::closed_trades` answers.
    ledger: Option<Vec<vike_model::TradeClosedRow>>,
    /// The run's universe: `OrderBroker::symbols` answers its ids, `OrderBroker::symbol_name` their text.
    universe: Vec<String>,
    /// What `OrderBroker::trading_status` answers for `ETHUSDT`; every other symbol `Active`.
    status: vike_model::TradingStatus,
    /// What `OrderBroker::leverage_ceiling` answers.
    leverage: vike_model::LeverageCeiling,
}

/// The one input [`FakeBroker`] answers for, by its declared place (`ABI_VERSION` 21).
const FAKE_INPUT: InputId = InputId::from_u32(0);
/// A place past the declared inputs: it reads nothing.
const UNDECLARED: InputId = InputId::from_u32(1);

impl FakeBroker {
    /// Record `row` as a placing verb's, with the id it mints.
    fn minted(&mut self, row: String) -> OrderStrategyId {
        let id = self.ids.mint();
        self.orders.push(format!("{row} = {id}"));
        id
    }
}

/// Records every verb, the four with a trait default included: a guest that fell back to the
/// default would arrive here as `place`, never as its own name. The symbol is recorded as received
/// (`{:?}`, its id since `ABI_VERSION` 20), so a guest's symbol is seen to cross as itself (8), and every placing verb
/// mints from the one counter, so the ids a guest reads back are seen to be the host's (18).
impl vike_model::OrderBroker for FakeBroker {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        o: vike_model::OrderPlacement,
        ro: bool,
    ) -> OrderStrategyId {
        if o == OrderPlacement::Market {
            self.submits.push((symbol, side, qty));
        }
        self.minted(format!("place({symbol:?}, {label}, {side}, {qty:?}, {o:?}, {ro})"))
    }
    fn place_exit_leg(
        &mut self,
        symbol: SymbolId,
        joins: Option<OrderStrategyId>,
        label: &str,
        side: i32,
        qty: f64,
        o: vike_model::OrderPlacement,
    ) -> OrderStrategyId {
        self.minted(format!(
            "place_exit_leg({symbol:?}, {joins:?}, {label}, {side}, {qty:?}, {o:?})"
        ))
    }
    fn place_at_close(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        ro: bool,
    ) -> OrderStrategyId {
        self.minted(format!("place_at_close({symbol:?}, {label}, {side}, {qty:?}, {ro})"))
    }
    fn place_close_from_fill(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        level: f64,
    ) -> OrderStrategyId {
        self.minted(format!(
            "place_close_from_fill({symbol:?}, {label}, {side}, {qty:?}, {level:?})"
        ))
    }
    fn rests_reduce_only_while_flat(&self) -> bool {
        true
    }
    /// One id per leg, in a row: the first is recorded, as the slot answers it (no legs, no id).
    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, vike_model::OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        let (n, row) = (legs.len(), format!("place_group({symbol:?}, {legs:?})"));
        if n == 0 {
            self.orders.push(row);
            return Vec::new();
        }
        let first = self.minted(row);
        std::iter::once(first).chain((1..n).map(|_| self.ids.mint())).collect()
    }
    fn modify(&mut self, order: OrderStrategyId, q: Option<f64>, p: Option<f64>, t: Option<f64>) {
        self.orders.push(format!("modify({order}, {q:?}, {p:?}, {t:?})"));
    }
    fn cancel(&mut self, order: OrderStrategyId) {
        self.orders.push(format!("cancel({order})"));
    }
    fn deny(
        &mut self,
        symbol: SymbolId,
        label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        self.minted(format!("deny({symbol:?}, {label}, {qty:?}, {error:?})"))
    }
    fn rebalance(
        &mut self,
        label: &str,
        legs: &[(SymbolId, f64)],
        options: vike_model::RebalanceOptions,
    ) -> OrderStrategyId {
        let legs: Vec<_> = legs.iter().map(|(leg, weight)| (*leg, weight.to_bits())).collect();
        let options = (options.buffer.map(f64::to_bits), options.min_order.to_bits());
        self.minted(format!("rebalance({label}, {legs:?}, {options:?})"))
    }
    fn publish_forecast(&mut self, symbol: SymbolId, f: vike_model::Forecast) {
        let (v, h, c) = (f.value(), f.horizon_ms(), f.confidence());
        self.orders.push(format!("publish_forecast({symbol:?}, {v:?}, {h}, {c:?})"));
    }
    /// The symbol's own figure, so the symbol is seen to cross.
    fn average_price(&self, symbol: SymbolId) -> f64 {
        if symbol == ETH { 2_501.5 } else { 101.5 }
    }
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.universe.len())
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.universe.get(id.index()).map_or("", String::as_str)
    }
    fn trading_status(&self, symbol: Option<SymbolId>) -> vike_model::TradingStatus {
        if symbol == Some(ETH) { self.status } else { vike_model::TradingStatus::default() }
    }
    fn leverage_ceiling(&self) -> vike_model::LeverageCeiling {
        self.leverage
    }
    fn position(&self, _symbol: SymbolId) -> f64 {
        self.pos
    }
    /// A grid for `BTCUSDT` alone, so both `Some` and `None` cross.
    fn instrument_grid(&self, symbol: SymbolId) -> Option<vike_model::Grid> {
        (symbol == BTC).then_some(FAKE_GRID)
    }
    fn input_bars(&self, input: InputId) -> &[Bar] {
        if input == FAKE_INPUT { &self.input } else { &[] }
    }
    fn input_whole(&self, input: InputId) -> Option<&[Bar]> {
        let whole = self.whole.as_deref()?;
        Some(if input == FAKE_INPUT { whole } else { &[] })
    }
    fn closed_trades(&self) -> Option<&[vike_model::TradeClosedRow]> {
        self.ledger.as_deref()
    }
    inert_broker_reads!();
}

const FAKE_GRID: vike_model::Grid = vike_model::Grid {
    tick_size: Some(0.05),
    lot_size: None,
    min_notional: Some(5.0),
    min_qty: Some(0.001),
};

/// A non-null, never-dereferenced sentinel handle for fakes that carry no real state — using
/// a genuine null here (as an earlier version of this test module did) would now trip the
/// `StrategyFileStatusAbi::BadHandle` guard `StrategyFileHost` checks before every dispatch, since that
/// guard cannot distinguish "no state needed" from "creation failed" any more than the real
/// ABI can (see `StrategyFileHost::new`'s doc).
fn dummy_handle() -> *mut c_void {
    std::ptr::without_provenance_mut(1)
}

// A hand-built fake strategy file: no `.so`, no dlopen. `fake_on_bar` wraps its received `BrokerRef`
// as a `guest::HostBroker` and submits a market order sized off the bar's close — proving
// guest.rs and host.rs interoperate correctly with each other, not just in isolation.
extern "C" fn fake_create(
    _params_ptr: *const u8,
    _params_len: usize,
    _facts_ptr: *const u8,
    _facts_len: usize,
) -> *mut c_void {
    dummy_handle()
}
extern "C" fn fake_destroy(_handle: *mut c_void) {}
extern "C" fn fake_warmup(_handle: *mut c_void) -> usize {
    2
}
extern "C" fn fake_on_bar(
    _handle: *mut c_void,
    r: BrokerRef,
    bar: *const LentBarAbi,
) -> StrategyFileStatusAbi {
    // SAFETY: `bar` is the host's live, aligned `*const LentBarAbi` `StrategyFileHost::on_bar` lent for
    // exactly this call.
    let close = unsafe { (*bar).close };
    let mut broker = crate::guest::HostBroker::new(r);
    OrderBroker::place(&mut broker, BTC, "", 1, close, OrderPlacement::Market, false);
    StrategyFileStatusAbi::Ok
}
/// One `extern "C"` dispatch slot past the `(handle, BrokerRef)` pair every slot opens with: its
/// remaining parameter types (each slot's own — that difference is the ABI) and what it answers.
macro_rules! slot {
    ($name:ident($($ty:ty),*) => $answer:expr) => {
        extern "C" fn $name(_h: *mut c_void, _r: BrokerRef, $(_: $ty),*) -> StrategyFileStatusAbi {
            $answer
        }
    };
}

slot!(fake_on_bar_panicking(*const LentBarAbi) => StrategyFileStatusAbi::Panicked);

/// A strategy file declaring no input: the empty JSON list, lent from a static. It serves `symbols` too.
extern "C" fn stub_inputs(_h: *mut c_void) -> OptionAbi<StrAbi> {
    OptionAbi::new(Some(StrAbi::of("[]")), StrAbi::empty())
}

/// The inner `None` a strategy publishing no params, or saving no state, answers.
fn answered_none() -> OptionAbi<OptionAbi<StrAbi>> {
    OptionAbi::new(
        Some(OptionAbi::new(None, StrAbi::empty())),
        OptionAbi::new(None, StrAbi::empty()),
    )
}
extern "C" fn stub_answer(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
    answered_none()
}
/// A strategy saving no state (`ABI_VERSION` 15: a state is lent as its bytes).
extern "C" fn stub_no_state(_h: *mut c_void) -> OptionAbi<OptionAbi<crate::abi::SliceAbi<u8>>> {
    let none = OptionAbi::new(None, crate::abi::SliceAbi::empty());
    OptionAbi::new(Some(none), OptionAbi::new(None, crate::abi::SliceAbi::empty()))
}
/// A file with no `refuse` export: answered, and no refusal.
extern "C" fn stub_refuse(_p: *const u8, _n: usize) -> OptionAbi<OptionAbi<StrAbi>> {
    answered_none()
}
/// A file with no `vector` export: answered, and none (sdk-24).
extern "C" fn stub_vector(
    _bars: crate::abi::SliceAbi<LentBarAbi>,
    _p: *const u8,
    _n: usize,
) -> OptionAbi<OptionAbi<crate::abi::SliceAbi<u8>>> {
    let none = OptionAbi::new(None, crate::abi::SliceAbi::empty());
    OptionAbi::new(Some(none), none)
}
extern "C" fn stub_load_state(_h: *mut c_void, _p: *const u8, _n: usize) -> LoadStateAbi {
    LoadStateAbi::status(StrategyFileStatusAbi::Ok)
}
/// A strategy hearing no step (`ABI_VERSION` 17).
extern "C" fn stub_hears_bar_steps(_h: *mut c_void) -> OptionAbi<bool> {
    OptionAbi::new(Some(false), false)
}
/// A strategy hearing its order events, the trait's default (`ABI_VERSION` 18).
extern "C" fn stub_hears_order_events(_h: *mut c_void) -> OptionAbi<bool> {
    OptionAbi::new(Some(true), true)
}
/// A strategy hearing every kind, the trait's default (`ABI_VERSION` 23).
extern "C" fn stub_hears(_h: *mut c_void) -> OptionAbi<u32> {
    OptionAbi::new(Some(u32::MAX), u32::MAX)
}

// ---- the thirteen ABI_VERSION 3 dispatch slots, as inert stubs -----------------------------
//
// Only the slots a given test drives are overridden on the returned vtable; everything else
// answers `Ok` and does nothing. A stub per slot rather than one shared function because the
// signatures genuinely differ — that difference is the ABI.

slot!(stub_on_start() => StrategyFileStatusAbi::Ok);
slot!(stub_on_stop() => StrategyFileStatusAbi::Ok);
slot!(stub_on_tick_quote(*const LentTickQuoteAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_tick_trade(*const LentTickTradeAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_l2_book(BookRef) => StrategyFileStatusAbi::Ok);
// The `(bytes, len)` hook of the vtable: `on_strategy_params` (its JSON).
slot!(stub_on_bytes(*const u8, usize) => StrategyFileStatusAbi::Ok);
slot!(stub_on_fill(*const FillAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_feed_status(u32) => StrategyFileStatusAbi::Ok);
slot!(stub_on_trading_status(*const crate::abi::TradingStatusAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_tick_mark(*const LentTickMarkAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_tick_quote_reference(u8, *const LentTickQuoteAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_flow_toxicity(*const FlowToxicityAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_order_event(*const OrderEventAbi) => StrategyFileStatusAbi::Ok);
slot!(stub_on_order_resized(u64, f64, f64) => StrategyFileStatusAbi::Ok);
slot!(stub_on_bar_step(*const crate::abi::BarStepAbi) => StrategyFileStatusAbi::Ok);

fn fake_vtable() -> StrategyVTableAbi {
    StrategyVTableAbi {
        create: fake_create,
        destroy: fake_destroy,
        warmup: fake_warmup,
        inputs: stub_inputs,
        symbols: stub_inputs,
        commission_stated: stub_answer,
        stated_slippage: stub_answer,
        hears_bar_steps: stub_hears_bar_steps,
        hears_order_events: stub_hears_order_events,
        hears: stub_hears,
        on_start: stub_on_start,
        on_bar: fake_on_bar,
        on_bar_step: stub_on_bar_step,
        on_tick_quote: stub_on_tick_quote,
        on_tick_trade: stub_on_tick_trade,
        on_l2_book: stub_on_l2_book,
        on_fill: stub_on_fill,
        on_feed_status: stub_on_feed_status,
        on_trading_status: stub_on_trading_status,
        on_tick_mark: stub_on_tick_mark,
        on_tick_quote_reference: stub_on_tick_quote_reference,
        on_flow_toxicity: stub_on_flow_toxicity,
        on_order_event: stub_on_order_event,
        on_order_resized: stub_on_order_resized,
        on_strategy_params: stub_on_bytes,
        params: stub_answer,
        on_stop: stub_on_stop,
        save_state: stub_no_state,
        load_state: stub_load_state,
        refuse: stub_refuse,
        echo: stub_answer,
        vector: stub_vector,
    }
}

fn bar(close: f64) -> Bar {
    vike_marketdata::test_support::flat_bar_zero_volume(1, close)
}

/// `ABI_VERSION` 14: `on_bar`'s payload is the HOST's bar itself, lent behind a pointer for the call
/// (`Bar` is `repr(C)` under `abi::layout`), so the file reads every field, the optionals and the
/// symbol included, where the host holds them: nothing is copied.
#[test]
fn the_on_bar_payload_is_the_hosts_bar() {
    thread_local! {
        static SEEN: std::cell::Cell<*const LentBarAbi> = const { std::cell::Cell::new(std::ptr::null()) };
    }
    extern "C" fn records(
        _h: *mut c_void,
        _r: BrokerRef,
        bar: *const LentBarAbi,
    ) -> StrategyFileStatusAbi {
        SEEN.with(|seen| seen.set(bar));
        StrategyFileStatusAbi::Ok
    }
    let mut vt = fake_vtable();
    vt.on_bar = records;
    let mut strategy: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let b = Bar { symbol: Some("BTCUSDT".into()), ..bar(1.5) };
    strategy.on_bar(&mut FakeBroker::default(), &b);
    assert_eq!(SEEN.with(std::cell::Cell::get), LentBarAbi::lend(&b), "the host's bar, not a copy");
}

#[test]
fn warmup_crosses_the_vtable() {
    let strategy: Box<dyn Strategy<FakeBroker>> =
        Box::new(StrategyFileHost::new(fake_vtable(), "", "{}"));
    assert_eq!(strategy.warmup(), 2);
}

#[test]
fn on_bar_reaches_the_real_broker_through_both_wrappers() {
    let mut strategy: Box<dyn Strategy<FakeBroker>> =
        Box::new(StrategyFileHost::new(fake_vtable(), "", "{}"));
    let mut broker = FakeBroker::default();
    strategy.on_bar(&mut broker, &bar(42.0));
    assert_eq!(broker.submits, vec![(BTC, 1, 42.0)]);
}

/// A strategy file that reports `Panicked` must not abort the process or unwind out of `on_bar` — it
/// is a reported, contained failure. `tests/load_refusals.rs` (Task 4) proves the stronger
/// claim (a REAL panic inside a compiled `.so`, caught by ITS OWN catch_unwind); this proves
/// the host's side of the contract: receiving `Panicked` never panics the caller.
#[test]
fn a_panicked_status_is_reported_and_does_not_panic_the_caller() {
    let mut vt = fake_vtable();
    vt.on_bar = fake_on_bar_panicking;
    let mut strategy: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut broker = FakeBroker::default();
    strategy.on_bar(&mut broker, &bar(1.0));
    assert!(broker.submits.is_empty(), "a panicked dispatch must not have reached the broker");
}

/// What the host counted is the strategy's `failures`, read through the `Box<dyn Strategy>` a run holds:
/// every dispatch that came back `Panicked`, the broker's clock at the first, and one message for one
/// hook and status. A file whose hooks answer `Ok` answers none.
#[test]
fn a_panicking_on_bar_is_counted_as_the_strategys_failures() {
    let mut vt = fake_vtable();
    vt.on_bar = fake_on_bar_panicking;
    let mut strategy: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut broker = FakeBroker::default();
    for close in [1.0, 2.0, 3.0] {
        strategy.on_bar(&mut broker, &bar(close));
    }
    let expected = StrategyFailures {
        count: 3,
        first_at: Some(0),
        messages: vec!["on_bar panicked (the file's own message is on stderr)".to_string()],
        disabled: false,
    };
    assert_eq!(strategy.failures(), expected);

    let mut clean: Box<dyn Strategy<FakeBroker>> =
        Box::new(StrategyFileHost::new(fake_vtable(), "", "{}"));
    clean.on_bar(&mut broker, &bar(1.0));
    assert!(clean.failures().is_empty(), "{:?}", clean.failures());
}

/// Important-4: a null `create()` handle must be reported as `StrategyFileStatusAbi::BadHandle` and
/// must NEVER be handed to `warmup`/`on_bar` — both strategy file functions below panic if called at
/// all, so this test fails LOUDLY if the guard regresses. ⚠ Not "a real panic, not a swallowed
/// one" (an earlier version of this comment said that, and a round-2 review caught it): both
/// vtable slots are `extern "C" fn` pointers, and the abort-on-unwind-across-`extern "C"`
/// behavior is baked into a function's OWN compiled body by its declared ABI, regardless of
/// whether the call crosses a real `dlopen` boundary or stays in-process — so a regression
/// here would ABORT the test process at the `must_not_be_called_*` call site, not raise a
/// catchable Rust panic `#[test]`'s own harness could report as a normal failure. Either way
/// the guard's absence is unmistakable; it just would not look like an ordinary red test.
#[test]
fn a_null_handle_is_never_handed_to_the_strategy_file() {
    extern "C" fn create_returns_null(
        _p: *const u8,
        _n: usize,
        _f: *const u8,
        _m: usize,
    ) -> *mut c_void {
        std::ptr::null_mut()
    }
    extern "C" fn must_not_be_called_warmup(_h: *mut c_void) -> usize {
        panic!("warmup must never be called with a null handle");
    }
    slot!(must_not_be_called_on_bar(*const LentBarAbi) => {
        panic!("on_bar must never be called with a null handle")
    });
    let mut vt = fake_vtable();
    vt.create = create_returns_null;
    vt.warmup = must_not_be_called_warmup;
    vt.on_bar = must_not_be_called_on_bar;
    let mut strategy: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut broker = FakeBroker::default();

    assert_eq!(strategy.warmup(), 0, "a null handle must default warmup to 0");
    strategy.on_bar(&mut broker, &bar(1.0)); // must not panic and must not reach the broker
    assert!(broker.submits.is_empty());
    // ⚠ This test proves the `warmup`/`on_bar` guards, and ONLY those — `Drop`'s OWN
    // null-handle skip (`if !self.handle.is_null() { (self.vt.destroy)(self.handle); }`) is
    // NOT exercised here: `fake_destroy` is a no-op, so this test would pass identically
    // whether or not that skip existed. Proving it would need the same `must_not_be_called_*`
    // trap on `destroy`, which this test does not set up.
}

/// Critical-1: a panic inside the HOST's own `OrderBroker` impl — reached from a `t_*` thunk the
/// STRATEGY FILE calls into during its `on_bar` — must not abort the process, and must surface as a
/// genuine (catchable, on THIS side) panic from `StrategyFileHost::on_bar` rather than silently
/// producing a wrong number. `catch_unwind` here is what proves "did not abort": an escaped
/// unwind across the `extern "C"` thunk beneath this call would already have aborted the
/// process before this line could ever run.
#[test]
fn a_host_side_panic_inside_a_thunk_poisons_the_dispatch_and_is_re_raised() {
    struct PanickingBroker;
    impl vike_model::OrderBroker for PanickingBroker {
        fn place(
            &mut self,
            _: SymbolId,
            _: &str,
            _: i32,
            _: f64,
            _: OrderPlacement,
            _: bool,
        ) -> OrderStrategyId {
            unreachable!("this test places no order")
        }
        inert_order_verbs!();
        fn position(&self, _s: SymbolId) -> f64 {
            panic!("deliberate host-side panic for the Critical-1 mutation proof")
        }
        inert_broker_reads!();
    }

    // A fake strategy file whose on_bar calls the ONE thing that panics: OrderBroker::position via the
    // guest's own HostBroker wrapper (crossing the same real BrokerVTableAbi path production
    // code uses, not calling the thunk directly).
    extern "C" fn on_bar_calls_position(
        _h: *mut c_void,
        r: BrokerRef,
        _bar: *const LentBarAbi,
    ) -> StrategyFileStatusAbi {
        let broker = crate::guest::HostBroker::new(r);
        let _ = OrderBroker::position(&broker, BTC); // reaches PanickingBroker::position
        StrategyFileStatusAbi::Ok
    }
    let mut vt = fake_vtable();
    vt.on_bar = on_bar_calls_position;
    let mut strategy: Box<dyn Strategy<PanickingBroker>> =
        Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut broker = PanickingBroker;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        strategy.on_bar(&mut broker, &bar(1.0));
    }));
    assert!(result.is_err(), "the host-side panic must be re-raised from on_bar, not swallowed");
}

/// Two different concrete brokers used in the SAME process must each get thunks that
/// downcast `ctx` to THEIR OWN type — pinning the exact hazard `broker_vtable`'s doc warns
/// about (a naive function-local `static` would hand every `B` the first caller's thunks).
#[test]
fn broker_vtable_is_correct_per_distinct_broker_type() {
    #[derive(Default)]
    struct OtherBroker {
        submits: Vec<(SymbolId, i32, f64)>,
        ids: OrderStrategyIds,
    }
    impl vike_model::OrderBroker for OtherBroker {
        fn place(
            &mut self,
            symbol: SymbolId,
            _: &str,
            side: i32,
            qty: f64,
            _: OrderPlacement,
            _: bool,
        ) -> OrderStrategyId {
            self.submits.push((symbol, side, qty));
            self.ids.mint()
        }
        inert_order_verbs!();
        fn position(&self, _s: SymbolId) -> f64 {
            0.0
        }
        inert_broker_reads!();
    }

    // Force both instantiations to exist in the same binary, in either order.
    let vt_fake = broker_vtable::<FakeBroker>();
    let vt_other = broker_vtable::<OtherBroker>();
    let market = crate::abi::OrderPlacementAbi::of(OrderPlacement::Market);

    let mut a = FakeBroker::default();
    let ctx = (&mut a as *mut FakeBroker).cast();
    let id = (vt_fake.place)(ctx, 7, b"".as_ptr(), 0, 1, 1.0, market, false);
    assert_eq!((a.submits, id), (vec![(SymbolId::from_u32(7), 1, 1.0)], 1));

    let mut o = OtherBroker::default();
    let ctx = (&mut o as *mut OtherBroker).cast();
    let id = (vt_other.place)(ctx, 9, b"".as_ptr(), 0, -1, 2.0, market, false);
    assert_eq!((o.submits, id), (vec![(SymbolId::from_u32(9), -1, 2.0)], 1));
}

/// sdk-19: the host is a strategy on a broker that is NOT `'static`, for every lifetime at once (the history core's
/// `LiveBroker<'a>` is one): boxed as `dyn for<'a> Strategy<Borrowed<'a>>`, each `on_bar` places on the broker that
/// call borrows, through that broker type's own thunks.
#[test]
fn a_host_is_a_strategy_on_a_borrowed_broker_for_every_lifetime() {
    struct Borrowed<'a>(&'a mut FakeBroker);
    impl vike_model::OrderBroker for Borrowed<'_> {
        fn place(
            &mut self,
            symbol: SymbolId,
            label: &str,
            side: i32,
            qty: f64,
            o: OrderPlacement,
            ro: bool,
        ) -> OrderStrategyId {
            self.0.place(symbol, label, side, qty, o, ro)
        }
        inert_order_verbs!();
        fn position(&self, _s: SymbolId) -> f64 {
            0.0
        }
        inert_broker_reads!();
    }
    let mut strategy: Box<dyn for<'a> Strategy<Borrowed<'a>>> =
        Box::new(StrategyFileHost::new(fake_vtable(), "", "{}"));
    let mut fake = FakeBroker::default();
    for close in [1.5, 2.5] {
        strategy.on_bar(&mut Borrowed(&mut fake), &bar(close));
    }
    assert_eq!(
        fake.submits,
        [(BTC, 1, 1.5), (BTC, 1, 2.5)],
        "each bar's order, on the broker it borrowed"
    );
}

// ---- ABI_VERSION 3: every wired hook actually reaches the strategy file --------------------------

thread_local! {
    /// Which vtable slot each recording stub below was entered through, in order.
    static REACHED: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn note(hook: &'static str) -> StrategyFileStatusAbi {
    REACHED.with(|v| v.borrow_mut().push(hook));
    StrategyFileStatusAbi::Ok
}

/// **The structural witness for this whole widening.** `StrategyFileHost` implements
/// `Strategy<B>`, and every hook it does NOT override falls through to the trait's own no-op
/// default — which compiles, runs, and silently delivers nothing. That is exactly the failure
/// the unwired-hook refusal was invented for, and adding a `StrategyVTableAbi` FIELD does not
/// prevent it: a field can be declared, bound by the loader, exported by the template, and
/// still never called, because the one line that calls it lives in the trait impl.
///
/// So this drives every one through the `Strategy` trait — the surface the backtest engine
/// uses — and asserts each one arrived at its own slot, by name. Deleting any single
/// `fn on_*` from the impl above makes it fail naming that hook.
#[test]
fn every_wired_hook_reaches_the_strategy_file_through_the_strategy_trait() {
    slot!(r_on_start() => note("on_start"));
    slot!(r_on_stop() => note("on_stop"));
    slot!(r_on_bar(*const LentBarAbi) => note("on_bar"));
    slot!(r_on_tick_quote(*const LentTickQuoteAbi) => note("on_tick_quote"));
    slot!(r_on_tick_trade(*const LentTickTradeAbi) => note("on_tick_trade"));
    slot!(r_on_l2_book(BookRef) => note("on_l2_book"));
    slot!(r_on_fill(*const FillAbi) => note("on_fill"));
    slot!(r_on_feed_status(u32) => note("on_feed_status"));
    slot!(r_on_trading_status(*const crate::abi::TradingStatusAbi) => note("on_trading_status"));
    slot!(r_on_tick_mark(*const LentTickMarkAbi) => note("on_tick_mark"));
    slot!(r_on_tick_quote_reference(u8, *const LentTickQuoteAbi) => note("on_tick_quote_reference"));
    slot!(r_on_flow_toxicity(*const FlowToxicityAbi) => note("on_flow_toxicity"));
    slot!(r_on_order_event(*const OrderEventAbi) => note("on_order_event"));
    slot!(r_on_order_resized(u64, f64, f64) => note("on_order_resized"));
    slot!(r_on_strategy_params(*const u8, usize) => note("on_strategy_params"));
    slot!(r_on_bar_step(*const crate::abi::BarStepAbi) => note("on_bar_step"));
    extern "C" fn r_hears_bar_steps(_h: *mut c_void) -> OptionAbi<bool> {
        REACHED.with(|v| v.borrow_mut().push("hears_bar_steps"));
        OptionAbi::new(Some(true), false)
    }
    // `false`, the answer that is not the trait's default, so the host is seen to ask
    extern "C" fn r_hears_order_events(_h: *mut c_void) -> OptionAbi<bool> {
        REACHED.with(|v| v.borrow_mut().push("hears_order_events"));
        OptionAbi::new(Some(false), true)
    }
    // every kind a version names, the one bit no version names left out: not the trait's default, so the host is
    // seen to ask (once), and every hook below still crosses
    extern "C" fn r_hears(_h: *mut c_void) -> OptionAbi<u32> {
        REACHED.with(|v| v.borrow_mut().push("hears"));
        OptionAbi::new(Some(u32::MAX >> 1), u32::MAX)
    }
    extern "C" fn r_warmup(_h: *mut c_void) -> usize {
        REACHED.with(|v| v.borrow_mut().push("warmup"));
        7
    }
    extern "C" fn r_inputs(_h: *mut c_void) -> OptionAbi<StrAbi> {
        REACHED.with(|v| v.borrow_mut().push("inputs"));
        OptionAbi::new(Some(StrAbi::of(r#"["1d"]"#)), StrAbi::empty())
    }
    extern "C" fn r_symbols(_h: *mut c_void) -> OptionAbi<StrAbi> {
        REACHED.with(|v| v.borrow_mut().push("symbols"));
        OptionAbi::new(Some(StrAbi::of(r#"["ETHUSDT"]"#)), StrAbi::empty())
    }
    extern "C" fn r_commission_stated(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
        REACHED.with(|v| v.borrow_mut().push("commission_stated"));
        let commission = r#"{"PerShareWithFloor":{"per_share":0.05,"min":0.0,"max_percent":0.0}}"#;
        let stated = OptionAbi::new(Some(StrAbi::of(commission)), StrAbi::empty());
        OptionAbi::new(Some(stated), OptionAbi::new(None, StrAbi::empty()))
    }
    extern "C" fn r_stated_slippage(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
        REACHED.with(|v| v.borrow_mut().push("stated_slippage"));
        let table = r#"{"model":"ticks","ticks":2.0,"tick":0.25}"#;
        let stated = OptionAbi::new(Some(StrAbi::of(table)), StrAbi::empty());
        OptionAbi::new(Some(stated), OptionAbi::new(None, StrAbi::empty()))
    }
    extern "C" fn r_params(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
        REACHED.with(|v| v.borrow_mut().push("params"));
        answered_none()
    }
    extern "C" fn r_save_state(h: *mut c_void) -> OptionAbi<OptionAbi<crate::abi::SliceAbi<u8>>> {
        REACHED.with(|v| v.borrow_mut().push("save_state"));
        stub_no_state(h)
    }
    extern "C" fn r_load_state(_h: *mut c_void, _p: *const u8, _n: usize) -> LoadStateAbi {
        LoadStateAbi::status(note("load_state"))
    }

    REACHED.with(|v| v.borrow_mut().clear());
    let vt = StrategyVTableAbi {
        create: fake_create,
        destroy: fake_destroy,
        warmup: r_warmup,
        inputs: r_inputs,
        symbols: r_symbols,
        commission_stated: r_commission_stated,
        stated_slippage: r_stated_slippage,
        hears_bar_steps: r_hears_bar_steps,
        hears_order_events: r_hears_order_events,
        hears: r_hears,
        params: r_params,
        save_state: r_save_state,
        load_state: r_load_state,
        on_start: r_on_start,
        on_bar: r_on_bar,
        on_bar_step: r_on_bar_step,
        on_tick_quote: r_on_tick_quote,
        on_tick_trade: r_on_tick_trade,
        on_l2_book: r_on_l2_book,
        on_fill: r_on_fill,
        on_feed_status: r_on_feed_status,
        on_trading_status: r_on_trading_status,
        on_tick_mark: r_on_tick_mark,
        on_tick_quote_reference: r_on_tick_quote_reference,
        on_flow_toxicity: r_on_flow_toxicity,
        on_order_event: r_on_order_event,
        on_order_resized: r_on_order_resized,
        on_strategy_params: r_on_strategy_params,
        on_stop: r_on_stop,
        refuse: stub_refuse,
        echo: stub_answer,
        vector: stub_vector,
    };
    let mut s: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut b = FakeBroker::default();

    assert_eq!(s.warmup(), 7);
    assert_eq!(s.inputs(), ["1d"]);
    assert_eq!(s.symbols(), ["ETHUSDT"]);
    let per_contract = vike_model::CommissionSchedule::PerShareWithFloor {
        per_share: 0.05,
        min: 0.0,
        max_percent: 0.0,
    };
    assert_eq!(
        s.commission_stated(),
        Some(per_contract),
        "the stated commission crosses as its JSON"
    );
    let slippage = s.stated_slippage().expect("the stated slippage crosses as its JSON");
    assert_eq!(
        (slippage.model, slippage.ticks, slippage.tick),
        (vike_model::SlippageModel::Ticks, Some(2.0), Some(0.25))
    );
    assert_eq!(s.params(), None);
    assert_eq!(s.save_state(), None);
    s.load_state(&vike_model::StrategyState::from_json_value(&serde_json::json!({"fills": 1})))
        .expect("the file accepts it");
    assert!(s.hears_bar_steps());
    assert!(!s.hears_order_events(), "the file's own answer, not the trait's `true`");
    assert_eq!(s.hears().bits(), u32::MAX >> 1, "the file's own answer, asked once");
    assert_eq!(s.hears().bits(), u32::MAX >> 1, "and kept");
    s.on_start(&mut b);
    s.on_bar(&mut b, &bar(1.0));
    let one = bar(2.0);
    let bars = [Some(&one), None];
    s.on_bar_step(
        &mut b,
        &vike_model::BarStep { timestamp: 1, bars: &bars, joined: &[], left: &[] },
    );
    s.on_tick_quote(&mut b, &quote_tick());
    s.on_tick_trade(&mut b, &trade_tick());
    s.on_l2_book(&mut b, &seeded_book());
    s.on_fill(&mut b, &a_fill());
    s.on_feed_status(&mut b, vike_model::FeedStatus::Stale);
    s.on_trading_status(&mut b, &vike_model::TradingStatus::default());
    s.on_tick_mark(&mut b, &a_mark());
    s.on_tick_quote_reference(&mut b, vike_model::Venue::Binance, &quote_tick());
    s.on_flow_toxicity(&mut b, vike_model::FlowToxicity { bid: 0.1, ask: 0.9, timestamp: 5 });
    s.on_order_event(&mut b, &a_lifecycle());
    let order = vike_model::OrderStrategyId::new(5).expect("an id");
    s.on_order_resized(&mut b, order, 10.0, 6.0);
    s.on_strategy_params(&mut b, &some_params());
    s.on_stop(&mut b);

    let reached = REACHED.with(|v| v.borrow().clone());
    let mut missing: Vec<&&str> =
        WIRED_HOOKS.iter().filter(|h| !reached.contains(&(**h))).collect();
    missing.sort_unstable();
    assert!(
        missing.is_empty(),
        "these WIRED hooks never reached the strategy file — `StrategyFileHost`'s `Strategy` impl is \
             still falling through to the trait's own no-op default for them, which is the silent \
             divergence the whole vtable exists to end: {missing:?}\nreached: {reached:?}"
    );
    assert_eq!(
        reached.len(),
        WIRED_HOOKS.len(),
        "one dispatch must reach exactly one slot: {reached:?}"
    );
}

// ---- shared payloads for the two tests above/below ----

fn quote_tick() -> vike_marketdata::TickQuote {
    vike_marketdata::TickQuote {
        timestamp: 10,
        local_timestamp: 11,
        bid: 99.0,
        ask: 101.0,
        bid_size: 1.5,
        ask_size: 2.5,
        symbol: "BTCUSDT".into(),
    }
}
fn trade_tick() -> vike_marketdata::TickTrade {
    vike_marketdata::TickTrade {
        timestamp: 12,
        local_timestamp: 13,
        price: 100.0,
        size: 0.25,
        is_buyer_maker: false,
        symbol: "BTCUSDT".into(),
    }
}
fn a_fill() -> vike_model::Fill {
    vike_model::Fill {
        side: 1,
        size: 2.0,
        price: 100.5,
        commission: 0.01,
        timestamp: 14,
        is_maker: false,
        symbol: "BTCUSDT".into(),
        mode: vike_model::FillMode::Close,
        order_strategy_id: OrderStrategyId::new(3),
        rebalance_strategy_id: None,
    }
}
fn a_mark() -> vike_model::TickMark {
    vike_model::TickMark {
        symbol: vike_marketdata::Symbol::new("btcusdt"),
        price: 64_000.0,
        timestamp: 15,
    }
}
fn a_lifecycle() -> vike_model::OrderEvent {
    vike_model::OrderEvent {
        order_strategy_id: OrderStrategyId::new(1),
        rebalance_strategy_id: None,
        kind: vike_model::OrderEventKind::Rejected {
            error: vike_errors::NestedError::new(
                vike_model::RefusalOrderDenial::Halted.error_code(),
            ),
            cause: Some(vike_model::events::RejectCause::PostOnlyWouldCross),
        },
    }
}
fn some_params() -> vike_model::StrategyParams {
    // The CONTROLLER variant, chosen because its `TripleBarrier` carries four `Option`
    // fields left at `None` — the exact shape a TOML hop could not serialise at all. A test
    // that used a fully-populated bag would pass under either encoding and prove nothing
    // about the choice `guest::strategy_params_from_json` argues for.
    vike_model::StrategyParams::PositionController(vike_model::PositionControllerParams::new(
        5_000,
        1.5,
        // Every leg left UNARMED — four `None`s, which is `TripleBarrier`'s documented
        // default and the ordinary state of a controller nobody has set a stop on.
        vike_model::TripleBarrier::default(),
        0.75,
    ))
}
fn seeded_book() -> vike_marketdata::L2Book {
    let mut book = vike_marketdata::L2Book::new(0.5);
    book.apply_snapshot(
        42,
        &[
            vike_marketdata::L2BookLevel::new(99.5, 3.0),
            vike_marketdata::L2BookLevel::new(99.0, 5.0),
            vike_marketdata::L2BookLevel::new(98.5, 7.0),
        ],
        &[
            vike_marketdata::L2BookLevel::new(100.0, 2.0),
            vike_marketdata::L2BookLevel::new(100.5, 4.0),
        ],
    );
    book
}

/// The book CURSOR, end to end through both wrappers: the host flattens its real `L2Book`, the
/// strategy file rebuilds one from the cursor, and every public read must agree.
///
/// ⚠ It compares the READS rather than the struct, and that is the stronger claim available:
/// `L2Book` has no `PartialEq` and its level maps are private, so what a user strategy can
/// actually observe IS this list of accessors. A reconstruction that happened to hold the same
/// bytes but answered `best_bid` differently would be useless; one that answers every accessor
/// identically is indistinguishable from the original to any strategy.
#[test]
fn the_book_cursor_rebuilds_a_book_the_strategy_file_cannot_tell_from_the_original() {
    thread_local! {
        static SEEN: std::cell::RefCell<Option<Vec<(String, String)>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Every public read of an `L2Book`, as `(name, debug-formatted value)` — a string so one
    /// vector can hold `Option<L2BookLevel>`, `Option<f64>`, `usize` and `u64` together, and so
    /// a failure prints what differed rather than a bare `false`.
    fn probe(b: &vike_marketdata::L2Book) -> Vec<(String, String)> {
        let mut out = vec![
            ("tick_size".to_string(), format!("{:?}", b.tick_size)),
            ("last_sequence".to_string(), format!("{:?}", b.last_sequence)),
            ("bid_levels".to_string(), format!("{:?}", b.bid_levels())),
            ("ask_levels".to_string(), format!("{:?}", b.ask_levels())),
            ("best_bid".to_string(), format!("{:?}", b.best_bid())),
            ("best_ask".to_string(), format!("{:?}", b.best_ask())),
            ("mid".to_string(), format!("{:?}", b.mid())),
            ("spread".to_string(), format!("{:?}", b.spread())),
            ("imbalance".to_string(), format!("{:?}", b.imbalance())),
            ("top_n(8)".to_string(), format!("{:?}", b.top_n(8))),
            ("vwap_buy_6".to_string(), format!("{:?}", b.average_price_for_quantity(1, 6.0))),
            ("vwap_sell_6".to_string(), format!("{:?}", b.average_price_for_quantity(-1, 6.0))),
            ("depth_buy_100.5".to_string(), format!("{:?}", b.quantity_for_price(1, 100.5))),
            ("depth_sell_99.0".to_string(), format!("{:?}", b.quantity_for_price(-1, 99.0))),
            ("sim_buy_3".to_string(), format!("{:?}", b.simulate_fill(1, 3.0))),
        ];
        for px in [98.5, 99.0, 99.5, 100.0, 100.5] {
            out.push((format!("bid_qty_at({px})"), format!("{:?}", b.bid_quantity_at(px))));
            out.push((format!("ask_qty_at({px})"), format!("{:?}", b.ask_quantity_at(px))));
        }
        out
    }

    extern "C" fn rebuild_and_record(
        _h: *mut c_void,
        _r: BrokerRef,
        b: BookRef,
    ) -> StrategyFileStatusAbi {
        let rebuilt = crate::guest::book_from_ref(b);
        SEEN.with(|s| *s.borrow_mut() = Some(probe(&rebuilt)));
        StrategyFileStatusAbi::Ok
    }

    SEEN.with(|s| *s.borrow_mut() = None);
    let mut vt = fake_vtable();
    vt.on_l2_book = rebuild_and_record;
    let mut strategy: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut broker = FakeBroker::default();

    let original = seeded_book();
    strategy.on_l2_book(&mut broker, &original);

    let rebuilt = SEEN
        .with(|s| s.borrow().clone())
        .expect("the strategy file's on_l2_book must have been reached");
    let expected = probe(&original);
    let diffs: Vec<String> = expected
        .iter()
        .zip(&rebuilt)
        .filter(|((_, a), (_, b))| a != b)
        .map(|((name, a), (_, b))| format!("{name}: host {a} vs strategy file {b}"))
        .collect();
    assert!(
        diffs.is_empty(),
        "the rebuilt book answers differently from the host's own:\n  {}",
        diffs.join("\n  ")
    );
    assert_eq!(expected.len(), rebuilt.len(), "the probe lists must be the same shape");
}

/// An EMPTY book must cross as an empty book rather than as a panic or a fabricated level —
/// the boundary case `side_len == 0` on both sides, which is what a `GapStart` leaves behind
/// and therefore an ordinary state rather than an exotic one.
#[test]
fn an_empty_book_crosses_as_an_empty_book() {
    thread_local! {
        static LEVELS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((9, 9)) };
    }
    extern "C" fn count(_h: *mut c_void, _r: BrokerRef, b: BookRef) -> StrategyFileStatusAbi {
        let rebuilt = crate::guest::book_from_ref(b);
        LEVELS.with(|c| c.set((rebuilt.bid_levels(), rebuilt.ask_levels())));
        StrategyFileStatusAbi::Ok
    }
    let mut vt = fake_vtable();
    vt.on_l2_book = count;
    let mut strategy: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut broker = FakeBroker::default();
    strategy.on_l2_book(&mut broker, &vike_marketdata::L2Book::new(0.5));
    assert_eq!(LEVELS.with(std::cell::Cell::get), (0, 0));
}

/// The params bag must arrive DECODED, with its `None`s intact — the property that decides
/// JSON over TOML (`guest::strategy_params_from_json`'s own doc carries the measurement).
#[test]
fn a_params_bag_crosses_as_json_and_decodes_to_the_same_value() {
    thread_local! {
        static DECODED: std::cell::RefCell<Option<vike_model::StrategyParams>> =
            const { std::cell::RefCell::new(None) };
    }
    extern "C" fn decode(
        _h: *mut c_void,
        _r: BrokerRef,
        p: *const u8,
        n: usize,
    ) -> StrategyFileStatusAbi {
        // Read back through `StrAbi`, which is exactly what the cdylib template does — so
        // this stub exercises the production decode path rather than a second spelling of
        // it, and adds no `unsafe` site of its own (the one that matters lives in `abi.rs`,
        // once, for every borrowed string in this ABI).
        let text = crate::abi::StrAbi { ptr: p, len: n }.read();
        match crate::guest::strategy_params_from_json(&text) {
            Some(v) => {
                DECODED.with(|d| *d.borrow_mut() = Some(v));
                StrategyFileStatusAbi::Ok
            }
            None => StrategyFileStatusAbi::BadParams,
        }
    }
    let mut vt = fake_vtable();
    vt.on_strategy_params = decode;
    let mut strategy: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut broker = FakeBroker::default();
    let sent = some_params();
    strategy.on_strategy_params(&mut broker, &sent);
    assert_eq!(
        DECODED.with(|d| d.borrow().clone()),
        Some(sent),
        "the params bag must arrive byte-equal after the JSON hop, `None` fields included"
    );
}

// ---- ABI_VERSION 5: the order seam, guest to host ----------------------------------------------

/// Every `OrderBroker` verb and `OrderBroker::instrument_grid`, called on the GUEST's `HostBroker` over
/// the HOST's real [`broker_vtable`], reaches the host's broker as the SAME verb with the same
/// values: every `OrderPlacement` kind, each `Option` both ways, an order list through its lent rows, and
/// the four verbs with a trait default under their own names (a guest left on the default would
/// arrive here as `place`, and a strategy file backtest would fill differently from native).
#[test]
fn every_order_verb_crosses_from_the_guest_to_the_host_as_itself() {
    use vike_model::{
        ContingencyType, OrderBroker, OrderListLeg, OrderPlacement as T, OrderType, TimeInForce,
    };
    let kinds = [
        T::Market,
        T::Limit { price: 100.25 },
        T::Stop { trigger: 99.5 },
        T::StopLimit { trigger: 99.5, limit: 99.25 },
        T::TakeProfit { trigger: 101.0, limit: None },
        T::TakeProfit { trigger: 101.0, limit: Some(101.5) },
        T::Trailing { trail: 0.5, activation: None },
        T::Trailing { trail: 0.5, activation: Some(102.0) },
        T::Pegged {
            peg: vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 },
        },
        T::Iceberg { price: 100.25, display: 0.5 },
    ];
    let leg = |side, order_type, price, parent: Option<usize>, linked: Vec<usize>| OrderListLeg {
        side,
        qty: 2.5,
        order_type,
        price,
        trigger_price: None,
        trail: None,
        reduce_only: parent.is_some(),
        time_in_force: TimeInForce::Gtc,
        parent,
        contingency: (!linked.is_empty()).then_some(ContingencyType::Oco),
        linked,
        order_client_id: None,
    };
    let legs = vec![
        ("long#1".to_string(), leg(1, OrderType::Market, None, None, vec![])),
        ("long#2".to_string(), leg(-1, OrderType::Limit, Some(103.125), Some(0), vec![2])),
        ("long#3".to_string(), leg(-1, OrderType::Stop, None, Some(0), vec![1])),
        // a trailing leg (W3c's `OrderListLeg::trail`) crosses in the same rows
        (
            "long#4".to_string(),
            OrderListLeg {
                trigger_price: Some(104.0),
                trail: Some(0.75),
                ..leg(-1, OrderType::Trailing, None, Some(0), vec![])
            },
        ),
    ];

    let mut fake = FakeBroker {
        universe: vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()],
        ..FakeBroker::default()
    };
    let r = BrokerRef {
        ctx: (&mut fake as *mut FakeBroker).cast(),
        vtable: broker_vtable::<FakeBroker>(),
    };
    let mut g = crate::guest::HostBroker::new(r);
    let mut want = Vec::new();
    // every id the guest read back, in order: the host's mints, 1 to the last
    let mut got: Vec<OrderStrategyId> = Vec::new();
    // the guest names a symbol, and the host hears that symbol (`ABI_VERSION` 8; by its id since 20)
    let symbol = BTC;
    for (i, k) in kinds.into_iter().enumerate() {
        let (label, side, ro) = (format!("t#{i}"), if i % 2 == 0 { 1 } else { -1 }, i % 3 == 0);
        let id = g.place(symbol, &label, side, 1.5, k, ro);
        want.push(format!("place({symbol:?}, {label}, {side}, 1.5, {k:?}, {ro}) = {id}"));
        got.push(id);
    }
    // an exit's first leg joins none, its next joins the first by its id (`ABI_VERSION` 18)
    let (guard, take) = (T::Stop { trigger: 98.0 }, T::Limit { price: 103.0 });
    let first = g.place_exit_leg(symbol, None, "guard#1", -1, 2.0, guard);
    want.push(format!("place_exit_leg({symbol:?}, None, guard#1, -1, 2.0, {guard:?}) = {first}"));
    let joined = g.place_exit_leg(symbol, Some(first), "take#1", -1, 2.0, take);
    want.push(format!(
        "place_exit_leg({symbol:?}, Some({first:?}), take#1, -1, 2.0, {take:?}) = {joined}"
    ));
    got.extend([first, joined]);
    let id = g.place_at_close(symbol, "drop#1", -1, 2.0, true);
    want.push(format!("place_at_close({symbol:?}, drop#1, -1, 2.0, true) = {id}"));
    got.push(id);
    let id = g.place_close_from_fill(symbol, "cap#1", 1, 3.0, 97.75);
    want.push(format!("place_close_from_fill({symbol:?}, cap#1, 1, 3.0, 97.75) = {id}"));
    got.push(id);
    // the host answers the first leg's id, and the guest counts the rest from it
    let ids = g.place_group(symbol, legs.clone());
    assert_eq!(ids.len(), legs.len(), "one id per leg");
    want.push(format!("place_group({symbol:?}, {legs:?}) = {}", ids[0]));
    got.extend(&ids);
    // a NaN or an infinity crosses as itself, never as `None`
    let odd = vec![(
        "odd#1".to_string(),
        OrderListLeg {
            qty: f64::NAN,
            price: Some(f64::NAN),
            trigger_price: Some(f64::INFINITY),
            trail: Some(f64::NEG_INFINITY),
            ..leg(1, OrderType::Trailing, None, None, vec![])
        },
    )];
    let ids = g.place_group(symbol, odd.clone());
    want.push(format!("place_group({symbol:?}, {odd:?}) = {}", ids[0]));
    got.extend(&ids);
    // no legs: no id minted, and none read
    assert!(g.place_group(symbol, Vec::new()).is_empty());
    want.push(format!("place_group({symbol:?}, [])"));
    // an order is named by the id its verb answered, as a number
    g.modify(got[1], Some(2.0), None, Some(99.0));
    want.push(format!("modify({}, Some(2.0), None, Some(99.0))", got[1]));
    g.modify(got[2], None, Some(100.5), None);
    want.push(format!("modify({}, None, Some(100.5), None)", got[2]));
    g.cancel(got[3]);
    want.push(format!("cancel({})", got[3]));
    // a denial crosses its error typed, a carried one and a text included (ABI 21), rebuilt in the host's tables
    let carried = vike_model::RefusalOrderDenial::Halted.error_code();
    let error = vike_errors::ErrorCode::new(
        vike_errors::ErrorId(11),
        &[vike_errors::ParamValue::text("no limit"), vike_errors::ParamValue::error(carried)],
    )
    .expect("two params");
    let id = g.deny(symbol, "bad#9", 2.5, error);
    want.push(format!("deny({symbol:?}, bad#9, 2.5, {error:?}) = {id}"));
    got.push(id);
    // a forecast crosses with its symbol and its three terms, with or without a confidence (ABI 11)
    g.publish_forecast(symbol, vike_model::Forecast::new(-0.0025, 3_600_000, Some(0.8)).unwrap());
    want.push(format!("publish_forecast({symbol:?}, -0.0025, 3600000, Some(0.8))"));
    g.publish_forecast(SymbolId::OWN, vike_model::Forecast::new(1.5, 60_000, None).unwrap());
    want.push(format!("publish_forecast({:?}, 1.5, 60000, None)", SymbolId::OWN));
    assert!(g.rests_reduce_only_while_flat(), "the host's answer, not the trait's `false`");
    assert_eq!(g.average_price(symbol), 101.5);
    assert_eq!(g.average_price(ETH), 2_501.5, "the symbol crosses to the host's read");
    let universe: Vec<&str> = g.symbols().map(|id| g.symbol_name(id)).collect();
    assert_eq!(universe, ["BTCUSDT", "ETHUSDT"], "the host's universe, not the trait's none");
    assert_eq!(OrderBroker::instrument_grid(&g, BTC), Some(FAKE_GRID));
    assert_eq!(OrderBroker::instrument_grid(&g, ETH), None);
    assert_eq!(fake.orders, want);
    let minted: Vec<OrderStrategyId> =
        (1..=got.len() as u64).map(|n| OrderStrategyId::new(n).expect("from 1")).collect();
    assert_eq!(got, minted, "every id the guest read is the host's mint, in its order");
    assert_eq!(fake.ids.last(), got.last().copied(), "and the host minted no other");
}

/// An order the order language sends on ANOTHER symbol than its run's (`Tactics::on`) reaches the host's
/// broker on THAT symbol, each leg of its order list too
/// (`ABI_VERSION` 8): the host places it there or refuses an undeclared symbol in its own words, as
/// for the same source compiled in. Until 8 the guest refused it, because the slots carried no
/// symbol and sent it would have traded the mount's own.
#[test]
fn an_order_on_another_symbol_reaches_the_host_on_that_symbol() {
    use vike_model::{OrderBroker, OrderListLeg, OrderPlacement as T, OrderType, TimeInForce};
    let leg = |side| OrderListLeg {
        side,
        qty: 2.0,
        order_type: OrderType::Market,
        price: None,
        trigger_price: None,
        trail: None,
        reduce_only: false,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    };
    let mut fake = FakeBroker::default();
    let r = BrokerRef {
        ctx: (&mut fake as *mut FakeBroker).cast(),
        vtable: broker_vtable::<FakeBroker>(),
    };
    let mut g = crate::guest::HostBroker::new(r);
    g.place(BTC, "L", 1, 1.0, T::Market, false);
    let entry = g.place(ETH, "L", 1, 1.0, T::Market, false);
    let stop = T::Stop { trigger: 90.0 };
    g.place_exit_leg(ETH, Some(entry), "L stop", -1, 1.0, stop);
    g.place_at_close(ETH, "drop L", -1, 1.0, true);
    g.place_close_from_fill(ETH, "cap close", -1, 1.0, 95.0);
    let legs = vec![("E".to_string(), leg(1)), ("E".to_string(), leg(-1))];
    g.place_group(ETH, legs.clone());
    let id2 = format!("{entry:?}");
    assert_eq!(
        fake.orders,
        [
            format!("place({BTC:?}, L, 1, 1.0, {:?}, false) = 1", T::Market),
            format!("place({ETH:?}, L, 1, 1.0, {:?}, false) = 2", T::Market),
            format!("place_exit_leg({ETH:?}, Some({id2}), L stop, -1, 1.0, {stop:?}) = 3"),
            format!("place_at_close({ETH:?}, drop L, -1, 1.0, true) = 4"),
            format!("place_close_from_fill({ETH:?}, cap close, -1, 1.0, 95.0) = 5"),
            format!("place_group({ETH:?}, {legs:?}) = 6"),
        ],
        "each on its own symbol; one label on many orders is just text, each order its own id"
    );
}

/// An order the host cannot decode is REFUSED loudly, never guessed: an unknown kind code, a
/// stop-limit with no limit and an order list leg with a lifetime code this host does not know each
/// panic inside `guarded`, which latches [`POISONED`] (the dispatch re-raises it), and the broker
/// receives nothing.
#[test]
fn an_order_the_host_cannot_decode_poisons_the_dispatch_and_reaches_no_broker() {
    use crate::abi::{OrderListLegAbi, OrderPlacementAbi, SliceAbi};
    use vike_model::OrderPlacement;
    let leg = vike_model::OrderListLeg {
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        price: None,
        trigger_price: None,
        trail: None,
        reduce_only: false,
        time_in_force: vike_model::TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    };
    let known = OrderListLegAbi::of("g#1", &leg).expect("a known kind");
    let bad_legs = [OrderListLegAbi { time_in_force: 99, ..known }];
    let vt = broker_vtable::<FakeBroker>();
    let mut fake = FakeBroker::default();
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let s = BTC.get();
    let (t, n) = ("t#1".as_ptr(), 3);
    let mut unknown = OrderPlacementAbi::of(OrderPlacement::Market);
    unknown.kind = 99;
    let mut no_limit =
        OrderPlacementAbi::of(OrderPlacement::StopLimit { trigger: 99.0, limit: 98.5 });
    no_limit.limit = None.into();
    // each poisons the dispatch under the seam verb's own name, which both diagnostics print, and answers the
    // id 0, which names no order (`ABI_VERSION` 18)
    let calls: [(&dyn Fn() -> u64, &str); 3] = [
        (&|| (vt.place)(ctx, s, t, n, 1, 1.0, unknown, false), "OrderBroker::place"),
        (&|| (vt.place_exit_leg)(ctx, s, 0, t, n, 1, 1.0, no_limit), "OrderBroker::place_exit_leg"),
        (&|| (vt.place_group)(ctx, s, SliceAbi::of(&bad_legs)), "OrderBroker::place_group"),
    ];
    for (call, verb) in calls {
        POISONED.with(|p| p.set(None));
        assert_eq!(call(), 0, "{verb}: a failed slot answers no id");
        assert_eq!(POISONED.with(Cell::get), Some(verb), "the call must poison the dispatch");
    }
    POISONED.with(|p| p.set(None));
    assert!(fake.orders.is_empty(), "nothing may reach the broker: {:?}", fake.orders);
    // an order named by 0, which no guest sends: read as the never-minted id, which names no order, never as some
    // order of the mount
    let none = OptionAbi::<f64>::from(None);
    (vt.modify)(ctx, 0, none, none, none);
    (vt.cancel)(ctx, 0);
    assert_eq!(POISONED.with(Cell::get), None, "a name of no order is no broker failure");
    let never = OrderStrategyId::NEVER_MINTED;
    assert_eq!(
        fake.orders,
        [format!("modify({never}, None, None, None)"), format!("cancel({never})")]
    );
}

/// `ABI_VERSION` 18: a placing slot whose host broker PANICS answers 0 (`guarded`'s neutral answer, the dispatch
/// poisoned), and the guest reads 0 as `OrderStrategyId::NEVER_MINTED`, so the strategy never holds an id that could
/// name another of its orders. A host broker that answers an order list other than one id per leg in a row is refused
/// the same way, so the ids the guest counts from the first are the host's.
#[test]
fn a_failed_placing_slot_hands_the_guest_no_id() {
    #[derive(Default)]
    struct Failing {
        ids: OrderStrategyIds,
    }
    impl vike_model::OrderBroker for Failing {
        fn place(
            &mut self,
            _: SymbolId,
            _: &str,
            _: i32,
            _: f64,
            _: OrderPlacement,
            _: bool,
        ) -> OrderStrategyId {
            panic!("deliberate host-side panic: the broker failed the place")
        }
        /// One id per leg, but every other one: not in a row (2, 4, ...).
        fn place_group(
            &mut self,
            _: SymbolId,
            legs: Vec<(String, vike_model::OrderListLeg)>,
        ) -> Vec<OrderStrategyId> {
            legs.iter()
                .map(|_| {
                    self.ids.mint();
                    self.ids.mint()
                })
                .collect()
        }
        fn modify(&mut self, _: OrderStrategyId, _: Option<f64>, _: Option<f64>, _: Option<f64>) {}
        fn cancel(&mut self, _: OrderStrategyId) {}
        fn deny(
            &mut self,
            _: SymbolId,
            _: &str,
            _: f64,
            _: vike_errors::ErrorCode,
        ) -> OrderStrategyId {
            unreachable!("this test refuses no order")
        }
        fn average_price(&self, _: SymbolId) -> f64 {
            0.0
        }
        fn position(&self, _: SymbolId) -> f64 {
            0.0
        }
        inert_broker_reads!();
    }
    let leg = vike_model::OrderListLeg {
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        price: None,
        trigger_price: None,
        trail: None,
        reduce_only: false,
        time_in_force: vike_model::TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    };
    let mut fake = Failing::default();
    let ctx: *mut c_void = (&mut fake as *mut Failing).cast();
    let mut g =
        crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<Failing>() });
    let never = OrderStrategyId::NEVER_MINTED;
    POISONED.with(|p| p.set(None));
    let placed = g.place(BTC, "entry", 1, 1.0, OrderPlacement::Market, false);
    assert_eq!(placed, never, "a failed place must hand the guest no id of the mount");
    assert_eq!(
        POISONED.with(Cell::get),
        Some("OrderBroker::place"),
        "and the dispatch is poisoned"
    );
    POISONED.with(|p| p.set(None));
    let legs = vec![("a".to_string(), leg.clone()), ("b".to_string(), leg)];
    let group = g.place_group(BTC, legs);
    assert_eq!(group, [never, never], "ids not in a row must never reach the guest");
    assert_eq!(POISONED.with(Cell::get), Some("OrderBroker::place_group"));
    POISONED.with(|p| p.set(None));
}

// ---- ABI_VERSION 6: the inputs and the closed trades ---------------------------------------------

/// The names a strategy file declares arrive as themselves, through the JSON text `guest::names_json`
/// writes: a name with a quote, a colon and a non-ASCII letter included. `symbols` (`ABI_VERSION` 8)
/// crosses the same way.
#[test]
fn inputs_cross_from_the_strategy_file_as_the_names_it_declares() {
    fn names() -> Vec<String> {
        ["bybit:ETHUSDT:1m", "user-my \"csv\":OANDA:EUR_USD:1h", "1d", "ü"]
            .into_iter()
            .map(String::from)
            .collect()
    }
    extern "C" fn declares(_h: *mut c_void) -> OptionAbi<StrAbi> {
        static JSON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let json = JSON.get_or_init(|| crate::guest::names_json(&names()));
        OptionAbi::new(Some(StrAbi::of(json)), StrAbi::empty())
    }
    let mut vt = fake_vtable();
    vt.inputs = declares;
    vt.symbols = declares;
    let s = StrategyFileHost::new(vt, "", "{}");
    assert_eq!(Strategy::<FakeBroker>::inputs(&s), names());
    assert_eq!(Strategy::<FakeBroker>::symbols(&s), names());
}

/// `params` and `save_state` (`ABI_VERSION` 8) arrive as the strategy file answered: a bag with its
/// `None`s, a state's bytes (`ABI_VERSION` 15: msgpack, an empty one included, which is not "saves
/// nothing"), or `None`. A panicked answer (the outer `None`) stops the run rather than reading as
/// `None`, a null handle is never asked, and a `load_state` state crosses as its bytes, whole.
#[test]
fn params_and_the_state_cross_as_the_strategy_file_answers() {
    use crate::abi::SliceAbi;
    thread_local! {
        static LOADED: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
    }
    fn lend(text: &'static std::sync::OnceLock<String>) -> OptionAbi<OptionAbi<StrAbi>> {
        let inner =
            OptionAbi::new(Some(StrAbi::of(text.get().expect("set first"))), StrAbi::empty());
        OptionAbi::new(Some(inner), OptionAbi::new(None, StrAbi::empty()))
    }
    static PARAMS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    /// A NaN, so the bytes are seen to cross untouched (no JSON could carry it).
    static STATE: std::sync::OnceLock<vike_model::StrategyState> = std::sync::OnceLock::new();
    extern "C" fn params(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
        lend(&PARAMS)
    }
    extern "C" fn state(_h: *mut c_void) -> OptionAbi<OptionAbi<SliceAbi<u8>>> {
        let bytes = SliceAbi::of(STATE.get().expect("set first").bytes());
        let inner = OptionAbi::new(Some(bytes), SliceAbi::empty());
        OptionAbi::new(Some(inner), OptionAbi::new(None, SliceAbi::empty()))
    }
    extern "C" fn panicked(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
        OptionAbi::new(None, OptionAbi::new(None, StrAbi::empty()))
    }
    extern "C" fn no_state(_h: *mut c_void) -> OptionAbi<OptionAbi<SliceAbi<u8>>> {
        OptionAbi::new(None, OptionAbi::new(None, SliceAbi::empty()))
    }
    extern "C" fn load(_h: *mut c_void, p: *const u8, n: usize) -> LoadStateAbi {
        let bytes = crate::abi::read_borrowed_bytes(p, n).to_vec();
        LOADED.with(|l| *l.borrow_mut() = Some(bytes));
        LoadStateAbi::status(StrategyFileStatusAbi::Ok)
    }
    let bag = some_params();
    PARAMS.get_or_init(|| crate::guest::params_json(&bag));
    let saved = STATE.get_or_init(|| {
        vike_model::StrategyState::of(&(f64::NAN, -0.0_f64, "kept")).expect("encodes")
    });

    let mut vt = fake_vtable();
    let s = StrategyFileHost::new(vt, "", "{}");
    assert_eq!(
        (Strategy::<FakeBroker>::params(&s), Strategy::<FakeBroker>::save_state(&s)),
        (None, None)
    );

    (vt.params, vt.save_state, vt.load_state) = (params, state, load);
    let mut s = StrategyFileHost::new(vt, "", "{}");
    assert_eq!(Strategy::<FakeBroker>::params(&s), Some(bag));
    assert_eq!(Strategy::<FakeBroker>::save_state(&s).as_ref(), Some(saved), "its very bytes");
    let doc =
        vike_model::StrategyState::from_json_value(&serde_json::json!({"fills": 3, "pct": 0.97}));
    Strategy::<FakeBroker>::load_state(&mut s, &doc).expect("the file accepts it");
    assert_eq!(LOADED.with(|l| l.borrow().clone()), Some(doc.into_bytes()));

    (vt.params, vt.save_state) = (panicked, no_state);
    let s = StrategyFileHost::new(vt, "", "{}");
    for read in [
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Strategy::<FakeBroker>::params(&s).is_none()
        })),
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Strategy::<FakeBroker>::save_state(&s).is_none()
        })),
    ] {
        assert!(read.is_err(), "a panicked answer must never read as `None`");
    }
}

/// `refuse` and `echo` (`ABI_VERSION` 9) arrive as the strategy file answered: no export (the inner
/// `None`) reads `None`, a refusal its own words (asked over the params document, with no strategy
/// created), an echo its `(key, value)` pairs in order; a panicked answer stops the run rather than
/// reading as "no refusal", and a null handle (a `create` that refused) reads `created() == false`
/// and is never asked for its echo.
#[test]
fn the_refusal_and_the_echo_cross_as_the_strategy_file_answers() {
    static REFUSAL: &str = "rungs must be at least 1";
    static ECHO: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    thread_local! {
        static ASKED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }
    fn lent(text: &'static str) -> OptionAbi<OptionAbi<StrAbi>> {
        let inner = OptionAbi::new(Some(StrAbi::of(text)), StrAbi::empty());
        OptionAbi::new(Some(inner), OptionAbi::new(None, StrAbi::empty()))
    }
    extern "C" fn refuses(p: *const u8, n: usize) -> OptionAbi<OptionAbi<StrAbi>> {
        ASKED.with(|a| *a.borrow_mut() = Some(crate::abi::StrAbi { ptr: p, len: n }.read()));
        lent(REFUSAL)
    }
    extern "C" fn echoes(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
        lent(ECHO.get_or_init(|| {
            crate::guest::echo_json(&[("rungs", "4".to_string()), ("anchor", "first".to_string())])
        }))
    }
    extern "C" fn refuse_panicked(_p: *const u8, _n: usize) -> OptionAbi<OptionAbi<StrAbi>> {
        OptionAbi::new(None, OptionAbi::new(None, StrAbi::empty()))
    }
    extern "C" fn echo_panicked(_h: *mut c_void) -> OptionAbi<OptionAbi<StrAbi>> {
        OptionAbi::new(None, OptionAbi::new(None, StrAbi::empty()))
    }
    extern "C" fn create_returns_null(
        _p: *const u8,
        _n: usize,
        _f: *const u8,
        _m: usize,
    ) -> *mut c_void {
        std::ptr::null_mut()
    }

    let vt = fake_vtable();
    assert_eq!(refusal(&vt, "rungs = 0\n"), None, "no refuse export refuses nothing");
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(s.created());
    assert_eq!(s.echo(), None, "no echo export answers none");

    let mut vt = fake_vtable();
    (vt.refuse, vt.echo) = (refuses, echoes);
    assert_eq!(refusal(&vt, "rungs = 0\n").as_deref(), Some(REFUSAL));
    assert_eq!(ASKED.with(|a| a.borrow().clone()).as_deref(), Some("rungs = 0\n"));
    let s = StrategyFileHost::new(vt, "", "{}");
    assert_eq!(
        s.echo(),
        Some(vec![("rungs".into(), "4".into()), ("anchor".into(), "first".into())])
    );

    (vt.refuse, vt.echo) = (refuse_panicked, echo_panicked);
    assert!(std::panic::catch_unwind(|| refusal(&vt, "")).is_err());
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.echo())).is_err());

    vt.create = create_returns_null;
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(!s.created());
    assert_eq!(s.echo(), None, "a null handle is never asked");
}

/// The file's `vector` export as the host reads it (sdk-24): the host's own bars are lent in place with the params
/// document, the bytes it lends back are the answer when there is one a bar, a file with no `vector` answers none,
/// and a caught panic or another number of signals than bars is refused in words, never read as signals.
#[test]
fn the_vector_export_answers_one_byte_a_bar_or_is_refused_in_words() {
    thread_local! {
        static ASKED: RefCell<Option<(*const LentBarAbi, usize, String)>> = const { RefCell::new(None) };
        static ANSWER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    /// Answers the bytes of `ANSWER`, lent from it, and records what it was asked over.
    extern "C" fn answers(
        bars: crate::abi::SliceAbi<LentBarAbi>,
        p: *const u8,
        n: usize,
    ) -> OptionAbi<OptionAbi<crate::abi::SliceAbi<u8>>> {
        let params = StrAbi { ptr: p, len: n }.read();
        ASKED.with(|a| *a.borrow_mut() = Some((bars.ptr, bars.len, params)));
        let lent = ANSWER.with(|a| crate::abi::SliceAbi::of(a.borrow().as_slice()));
        let none = OptionAbi::new(None, crate::abi::SliceAbi::empty());
        OptionAbi::new(Some(OptionAbi::new(Some(lent), crate::abi::SliceAbi::empty())), none)
    }
    extern "C" fn panicked(
        _bars: crate::abi::SliceAbi<LentBarAbi>,
        _p: *const u8,
        _n: usize,
    ) -> OptionAbi<OptionAbi<crate::abi::SliceAbi<u8>>> {
        OptionAbi::new(None, OptionAbi::new(None, crate::abi::SliceAbi::empty()))
    }

    let bars = [bar(1.0), bar(2.0), bar(3.0)];
    let mut vt = fake_vtable();
    assert_eq!(vector(&vt, &bars, "fast = 3\n"), Ok(None), "no vector export answers none");

    vt.vector = answers;
    ANSWER.with(|a| *a.borrow_mut() = vec![1, 0, 3]);
    assert_eq!(vector(&vt, &bars, "fast = 3\n"), Ok(Some(vec![1, 0, 3])));
    assert_eq!(
        ASKED.with(|a| a.borrow().clone()),
        Some((LentBarAbi::lend(&bars[0]), 3, "fast = 3\n".to_string())),
        "the host's own bars, lent in place, and the params document"
    );
    assert_eq!(vector(&vt, &[], ""), Err(VectorError::Length { given: 3, bars: 0 }));
    ANSWER.with(|a| a.borrow_mut().clear());
    assert_eq!(vector(&vt, &[], ""), Ok(Some(Vec::new())), "no bars, no signals");

    ANSWER.with(|a| *a.borrow_mut() = vec![2, 2]);
    let refused = vector(&vt, &bars, "").expect_err("two signals for three bars");
    assert_eq!(refused, VectorError::Length { given: 2, bars: 3 });
    let words = refused.to_string();
    assert!(words.contains("2 signals for 3 bars") && words.contains("one a bar"), "{words}");

    vt.vector = panicked;
    let refused = vector(&vt, &bars, "").expect_err("a caught panic gives no signals");
    assert_eq!(refused, VectorError::Failed);
    assert!(refused.to_string().contains("`vector` panicked"), "{refused}");
}

/// A strategy file whose `inputs` panicked (`None`) stops the run on the host's own stack rather than
/// declaring none; a null handle is never asked and declares none, as `warmup` answers 0.
#[test]
fn a_panicked_inputs_stops_the_run_and_a_null_handle_declares_none() {
    extern "C" fn panicked(_h: *mut c_void) -> OptionAbi<StrAbi> {
        OptionAbi::new(None, StrAbi::empty())
    }
    extern "C" fn create_returns_null(
        _p: *const u8,
        _n: usize,
        _f: *const u8,
        _m: usize,
    ) -> *mut c_void {
        std::ptr::null_mut()
    }
    extern "C" fn must_not_be_called(_h: *mut c_void) -> OptionAbi<StrAbi> {
        panic!("inputs must never be called with a null handle");
    }
    let mut vt = fake_vtable();
    vt.inputs = panicked;
    let s = StrategyFileHost::new(vt, "", "{}");
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Strategy::<FakeBroker>::inputs(&s)
    }));
    assert!(read.is_err(), "a panicked `inputs` must never read as \"declares none\"");

    let mut vt = fake_vtable();
    vt.create = create_returns_null;
    vt.inputs = must_not_be_called;
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(Strategy::<FakeBroker>::inputs(&s).is_empty());
}

/// An input's bars and the closed-trade ledger, read on the GUEST's `HostBroker` over the HOST's
/// real [`broker_vtable`], are the host's own memory (`ABI_VERSION` 14: the same pointers), so every
/// field reads as the host's broker holds it, bit for bit (the `{:?}` of an `f64` is its shortest
/// round-tripping text, so `-0.0` and `0.0` differ): an undeclared name reads nothing,
/// `OrderBroker::input` is the last bar, and `None` (no ledger) stays apart from an empty ledger.
#[test]
fn the_guest_reads_the_hosts_own_memory() {
    let bar = |ts: i64, close: f64, extras: bool| Bar {
        timestamp: ts,
        open: 100.25,
        high: 101.0 + f64::EPSILON * 64.0,
        low: -0.0,
        close,
        volume: 1e-300,
        symbol: extras.then(|| "ETHUSDT".into()),
    };
    let row = |tag: &str, side: i32, net: f64| vike_model::TradeClosedRow {
        symbol: "BTCUSDT".into(),
        tag: tag.into(),
        side,
        entry_timestamp: 1_700_000_000_000,
        entry_bar: 3,
        entry_price: 100.1 + f64::EPSILON * 128.0,
        exit_timestamp: 1_700_000_060_000,
        exit_bar: usize::MAX,
        exit_price: 0.1 + 0.2,
        qty: f64::MIN_POSITIVE,
        pnl: -0.0,
        commission: 1e-12,
        net,
    };
    let mut fake = FakeBroker {
        input: vec![bar(0, 10.5, true), bar(60_000, 11.0 / 3.0, false)],
        // an inline tag, none, and one past the 24 bytes a `CompactString` holds inline (read through its pointer)
        ledger: Some(vec![
            row("long#1", 1, 2.5),
            row("", -1, -1.0 / 3.0),
            row("a tag held on the heap, past 24 bytes", 1, 0.5),
        ]),
        ..FakeBroker::default()
    };
    let (want_bars, want_rows) = (format!("{:?}", fake.input), format!("{:?}", fake.ledger));
    let at = (fake.input.as_ptr(), fake.ledger.as_deref().map(<[_]>::as_ptr));
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let g = crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
    assert_eq!((g.input_bars(FAKE_INPUT).as_ptr(), g.closed_trades().map(<[_]>::as_ptr)), at);
    assert_eq!(format!("{:?}", g.input_bars(FAKE_INPUT)), want_bars);
    assert_eq!(
        format!("{:?}", g.input(FAKE_INPUT)),
        format!("{:?}", g.input_bars(FAKE_INPUT).last())
    );
    assert!(g.input_bars(UNDECLARED).is_empty(), "a place past the inputs reads nothing");
    assert_eq!(g.input(UNDECLARED), None);
    assert_eq!(format!("{:?}", g.closed_trades().map(<[_]>::to_vec)), want_rows);

    for (ledger, want) in [(Some(Vec::new()), Some(0)), (None, None)] {
        fake.ledger = ledger;
        let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
        let g =
            crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
        assert_eq!(g.closed_trades().map(<[_]>::len), want, "no ledger is not an empty one");
    }
}

/// `ABI_VERSION` 20: a read by ID on the guest's `HostBroker`, over the host's real [`broker_vtable`], answers
/// what the host's broker answers for that id, for every symbol of the host's universe, and the door from text
/// answers each name's id (15 to 19: a read by index answered as the name at that index); an input reads by its
/// declared place (21).
#[test]
fn a_read_by_id_answers_as_the_hosts_broker_reads_that_id() {
    let fake = || FakeBroker {
        universe: vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()],
        pos: -2.5,
        input: vec![bar(1.0)],
        ..FakeBroker::default()
    };
    let (mut fake, direct) = (fake(), fake());
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let g = crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
    for (index, name) in ["BTCUSDT", "ETHUSDT"].into_iter().enumerate() {
        let id = SymbolId::from_index(index);
        assert_eq!((g.symbol(name), g.symbol_name(id)), (Some(id), name));
        assert_eq!(g.position(id).to_bits(), direct.position(id).to_bits());
        assert_eq!(g.average_price(id).to_bits(), direct.average_price(id).to_bits());
        assert_eq!(g.instrument_grid(id), direct.instrument_grid(id), "{name}");
        assert_eq!(g.contract_value(id), direct.contract_value(id), "{name}");
    }
    assert_ne!(g.average_price(BTC), g.average_price(ETH), "each id reads its own symbol");
    assert_eq!(g.input_bars(FAKE_INPUT).len(), 1);
}

/// `ABI_VERSION` 10: an input's whole series crosses from the host bit for bit (the bars still to come
/// and every extra field), a place past the inputs as an empty series, and `None` (no whole series served)
/// as itself, never as an empty one.
#[test]
fn an_inputs_whole_series_crosses_from_the_host_bit_for_bit() {
    let bar = |ts: i64, close: f64| Bar {
        timestamp: ts,
        open: 100.25,
        high: 101.0 + f64::EPSILON * 64.0,
        low: -0.0,
        close,
        volume: 1e-300,
        symbol: Some("ETHUSDT".into()),
    };
    let whole = vec![bar(0, 10.5), bar(60_000, 11.0 / 3.0), bar(120_000, -0.0)];
    let mut fake =
        FakeBroker { input: whole[..1].to_vec(), whole: Some(whole), ..FakeBroker::default() };
    let (want, at) =
        (format!("{:?}", fake.whole.as_deref()), fake.whole.as_deref().map(<[_]>::as_ptr));
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let g = crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
    assert_eq!(g.input_whole(FAKE_INPUT).map(<[_]>::as_ptr), at, "the host's own series");
    assert_eq!(format!("{:?}", g.input_whole(FAKE_INPUT)), want);
    assert_eq!(g.input_bars(FAKE_INPUT).len(), 1, "the as-of read stays its own");
    assert_eq!(g.input_whole(UNDECLARED).map(<[Bar]>::len), Some(0));

    fake.whole = None;
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let g = crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
    assert_eq!(g.input_whole(FAKE_INPUT), None, "none served is not an empty series");
}

/// A host whose history changes between dispatches: its own bars, which are also its input
/// [`FAKE_INPUT`], the bars of [`OTHER`], and its closed rows. Every read of them is counted.
#[derive(Default)]
struct GrowingBroker {
    bars: Vec<Bar>,
    /// The bars of [`OTHER`], a second symbol.
    other: Vec<Bar>,
    rows: Vec<vike_model::TradeClosedRow>,
    reads: std::cell::Cell<usize>,
}

/// The second symbol [`GrowingBroker`] answers bars for, by its id.
const OTHER: SymbolId = ETH;

/// A flat bar `i` minutes in, at `close`.
fn minute_bar(i: usize, close: f64) -> Bar {
    vike_marketdata::test_support::flat_bar_zero_volume(i as i64 * 60_000, close)
}

/// A closed row of one contract booked at minute `i`, closed at `close`.
fn closed_row(i: usize, close: f64) -> vike_model::TradeClosedRow {
    vike_model::TradeClosedRow {
        symbol: "BTCUSDT".into(),
        tag: compact_str::format_compact!("long#{i}"),
        side: 1,
        entry_timestamp: i as i64 * 60_000,
        entry_bar: i,
        entry_price: close,
        exit_timestamp: i as i64 * 60_000,
        exit_bar: i,
        exit_price: close + 0.25,
        qty: 1.0,
        pnl: 0.25,
        commission: 0.1,
        net: 0.15,
    }
}

/// What one dispatch over `fake` reads: where its own bars are, then its own bars, [`OTHER`]'s, its
/// input and its closed rows.
type SeenHistory = (*const Bar, Vec<Bar>, Vec<Bar>, Vec<Bar>, Vec<vike_model::TradeClosedRow>);

fn dispatch_reading(fake: &mut GrowingBroker) -> SeenHistory {
    let ctx: *mut c_void = (fake as *mut GrowingBroker).cast();
    let g =
        crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<GrowingBroker>() });
    let own = g.bars(SymbolId::OWN);
    let rows = g.closed_trades().expect("the host keeps a ledger").to_vec();
    (own.as_ptr(), own.to_vec(), g.bars(OTHER).to_vec(), g.input_bars(FAKE_INPUT).to_vec(), rows)
}

impl GrowingBroker {
    fn read<'a>(&self, history: &'a [Bar]) -> &'a [Bar] {
        self.reads.set(self.reads.get() + 1);
        history
    }
}

impl vike_model::OrderBroker for GrowingBroker {
    fn place(
        &mut self,
        _: SymbolId,
        _: &str,
        _: i32,
        _: f64,
        _: OrderPlacement,
        _: bool,
    ) -> OrderStrategyId {
        unreachable!("no test places an order on this broker")
    }
    inert_order_verbs!();
    fn position(&self, _symbol: SymbolId) -> f64 {
        0.0
    }
    fn price(&self, _symbol: SymbolId) -> f64 {
        0.0
    }
    fn equity(&self) -> f64 {
        0.0
    }
    fn now(&self) -> i64 {
        0
    }
    fn index(&self) -> usize {
        self.bars.len().saturating_sub(1)
    }
    fn bars(&self, symbol: SymbolId) -> &[Bar] {
        self.read(if symbol == OTHER { &self.other } else { &self.bars })
    }
    fn input_bars(&self, input: InputId) -> &[Bar] {
        self.read(if input == FAKE_INPUT { &self.bars } else { &[] })
    }
    fn closed_trades(&self) -> Option<&[vike_model::TradeClosedRow]> {
        self.reads.set(self.reads.get() + 1);
        Some(&self.rows)
    }
}

/// `ABI_VERSION` 14: every dispatch reads the host's history as it is NOW, grown (its `Vec` moving as it
/// does), on two symbols, or rewritten in place (paper, live): each read is ONE call to the host that
/// lends its own rows, and nothing is kept from one dispatch to the next, so a run's history costs no
/// copy at all (13 copied each bar once where it only grew, and the whole history on every dispatch where
/// it did not).
#[test]
fn every_dispatch_reads_the_hosts_history_as_it_is_now() {
    let mut fake = GrowingBroker::default();
    for i in 0..50 {
        fake.bars.push(minute_bar(i, 10.0 + i as f64));
        fake.other.push(minute_bar(i, 500.0 - i as f64));
        if i % 7 == 0 {
            fake.rows.push(closed_row(i, 10.0 + i as f64));
        }
        fake.reads.set(0);
        let (at, own, other, input, rows) = dispatch_reading(&mut fake);
        assert_eq!(at, fake.bars.as_ptr(), "dispatch {i}: the host's bars, where they are now");
        let host = (fake.bars.clone(), fake.other.clone(), fake.bars.clone(), fake.rows.clone());
        assert_eq!((own, other, input, rows), host, "dispatch {i}");
        assert_eq!(fake.reads.get(), 4, "dispatch {i}: one call a read, nothing kept");
    }
    fake.bars[1].close = 12.5;
    fake.other[0].close = 21.0;
    fake.rows[0].net = -3.0;
    let (_, own, other, _, rows) = dispatch_reading(&mut fake);
    let host = (fake.bars.clone(), fake.other.clone(), fake.rows.clone());
    assert_eq!((own, other, rows), host, "the rewritten history");
}

/// `ABI_VERSION` 16: the trading-status read crosses the host's real thunk by the symbol's id (20; by name and
/// by index before), each symbol answering its own route's status, never the trait's `Active` default; `None`
/// is the mount-wide read.
#[test]
fn the_trading_status_read_crosses_by_id() {
    let halted = vike_model::TradingStatus::new(
        vike_model::accounts::account_keys::AccountRef::from_word("bybit#HEDGE").ok(),
        vike_model::TradingState::Halted,
        vike_model::TradingStatusCause::of_arming(vike_model::ArmingBlock::NoCredentials)
            .expect("a block it does not run under"),
        9,
    )
    .expect("a cause at its step");
    let mut fake = FakeBroker {
        universe: vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()],
        status: halted,
        ..FakeBroker::default()
    };
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let g = crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
    assert_eq!(g.trading_status(Some(ETH)), halted);
    assert_eq!(g.trading_status(Some(BTC)), vike_model::TradingStatus::default());
    assert_eq!(g.trading_status(None), vike_model::TradingStatus::default(), "the mount-wide read");
    let by_id = (broker_vtable::<FakeBroker>().trading_status)(ctx, OptionAbi::new(Some(1), 0));
    assert_eq!(by_id.to_status(), Some(halted));
}

/// `ABI_VERSION` 21: a labelled route's label crosses as the HOST's handle, kept as it is, on the read and on the
/// hook alike: the file parses, interns and copies nothing (its text is in no table of this process). The default
/// account and no route read as they did.
#[test]
fn a_status_route_crosses_as_the_hosts_label_handle() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    use vike_model::{TradingStatus, Venue};
    thread_local! {
        static HEARD: Cell<Option<TradingStatus>> = const { Cell::new(None) };
    }
    extern "C" fn hears(
        _h: *mut c_void,
        _r: BrokerRef,
        status: *const crate::abi::TradingStatusAbi,
    ) -> StrategyFileStatusAbi {
        let lent = crate::abi::read_borrowed_slice(status, 1, "the lent status")[0];
        HEARD.with(|h| h.set(lent.to_status()));
        StrategyFileStatusAbi::Ok
    }
    // a label no table of this process holds: a file that interned it would put it there
    const LABEL: &str = "HANDLE21";
    let host_label = vike_marketdata::Symbol::interned_apart(LABEL);
    let labelled = AccountRef { venue: Venue::Bybit, label: AccountLabel::Named(host_label) };
    let mut vt = fake_vtable();
    vt.on_trading_status = hears;
    let mut s = StrategyFileHost::new(vt, "", "{}");
    for route in [Some(labelled), Some(AccountRef::sole_account_of(Venue::Bybit)), None] {
        let status = TradingStatus::active(route, 21);
        let mut fake = FakeBroker { status, ..FakeBroker::default() };
        let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
        let g =
            crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
        let read = g.trading_status(Some(ETH));
        HEARD.with(|h| h.set(None));
        Strategy::<FakeBroker>::on_trading_status(&mut s, &mut fake, &status);
        let heard = HEARD.with(Cell::get);
        assert_eq!((read, heard), (status, Some(status)), "{route:?}");
        if route == Some(labelled) {
            for got in [read, heard.expect("heard")] {
                let text = got.route().and_then(|r| r.label.text());
                let host = host_label.as_str();
                assert!(text.is_some_and(|t| std::ptr::eq(t, host)), "the host's handle: {text:?}");
            }
        }
    }
    assert!(!vike_marketdata::Symbol::is_interned(LABEL), "the file interned nothing");
}

/// `ABI_VERSION` 21: `symbol_id` lends the file's handle, which the host's broker reads as it is (`Symbol`'s
/// equality): a host handle and a handle of the same text interned apart (a file's own) both answer the symbol's
/// id, the host interning nothing; a name outside the universe answers `None`.
#[test]
fn symbol_id_crosses_as_the_files_handle() {
    // a name no table of this process holds before the host's handle is made below
    const LEG: &str = "HANDLE21USDT";
    let universe = vec!["BTCUSDT".to_string(), LEG.to_string()];
    let mut fake = FakeBroker { universe, ..FakeBroker::default() };
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let g = crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
    let apart = vike_marketdata::Symbol::interned_apart(LEG);
    assert_eq!(g.symbol_id(apart), Some(ETH), "a handle the file interned itself");
    assert!(!vike_marketdata::Symbol::is_interned(LEG), "the host interned nothing");
    assert_eq!(g.symbol_id(vike_marketdata::Symbol::new(LEG)), Some(ETH), "the host's handle");
    assert_eq!(g.symbol_id(vike_marketdata::Symbol::new("SOLUSDT")), None, "outside the universe");
}

/// `ABI_VERSION` 21: a host broker that panics in `trading_status` answers the constant `Unknown` at `Halted` with
/// no route (never `Active`), and the dispatch is poisoned.
#[test]
fn a_panicking_status_read_answers_the_strict_constant_and_poisons_the_dispatch() {
    struct Panicking;
    impl vike_model::OrderBroker for Panicking {
        fn place(
            &mut self,
            _: SymbolId,
            _: &str,
            _: i32,
            _: f64,
            _: OrderPlacement,
            _: bool,
        ) -> OrderStrategyId {
            unreachable!("this test places no order")
        }
        inert_order_verbs!();
        fn position(&self, _: SymbolId) -> f64 {
            0.0
        }
        fn trading_status(&self, _: Option<SymbolId>) -> vike_model::TradingStatus {
            panic!("deliberate host-side panic: the broker failed the status read")
        }
        inert_broker_reads!();
    }
    let mut broker = Panicking;
    let ctx: *mut c_void = (&mut broker as *mut Panicking).cast();
    let vt = broker_vtable::<Panicking>();
    POISONED.with(|p| p.set(None));
    let answered = (vt.trading_status)(ctx, OptionAbi::new(None, 0));
    let codes =
        (answered.route_venue, answered.route_label.as_str(), answered.state, answered.cause);
    assert_eq!(codes, (0, "", crate::abi::TRADING_STATE_HALTED, crate::abi::TRADING_CAUSE_UNKNOWN));
    assert_eq!(POISONED.with(Cell::get), Some("OrderBroker::trading_status"), "poisoned");
    POISONED.with(|p| p.set(None));
    let g = crate::guest::HostBroker::new(BrokerRef { ctx, vtable: vt });
    let strict =
        vike_model::TradingStatus::caused(None, vike_model::TradingStatusCause::Unknown, 0);
    assert_eq!(g.trading_status(None), strict, "the guest reads it as `Unknown` at `Halted`");
    POISONED.with(|p| p.set(None));
}

/// `ABI_VERSION` 17: `load_state` answers what the file answered. The strategy's own refusal crosses back in its
/// words (lent by the file, copied at once) and is no failure of the dispatch; a dispatch that did not run the
/// strategy (bytes it could not decode, a panic, a null handle) is a refusal in the host's words, never the
/// strategy's, and is counted as a skipped dispatch is.
#[test]
fn a_load_state_refusal_crosses_back_in_the_strategys_words() {
    const WORDS: &str = "my state is version 2, this build reads 1";
    type LoadFn = extern "C" fn(*mut c_void, *const u8, usize) -> LoadStateAbi;
    extern "C" fn refuses(_h: *mut c_void, _p: *const u8, _n: usize) -> LoadStateAbi {
        let refusal = OptionAbi::new(Some(StrAbi::of(WORDS)), StrAbi::empty());
        LoadStateAbi { status: StrategyFileStatusAbi::Ok, refusal }
    }
    extern "C" fn undecodable(_h: *mut c_void, _p: *const u8, _n: usize) -> LoadStateAbi {
        LoadStateAbi::status(StrategyFileStatusAbi::BadParams)
    }
    extern "C" fn panicked(_h: *mut c_void, _p: *const u8, _n: usize) -> LoadStateAbi {
        LoadStateAbi::status(StrategyFileStatusAbi::Panicked)
    }
    extern "C" fn no_strategy(_: *const u8, _: usize, _: *const u8, _: usize) -> *mut c_void {
        std::ptr::null_mut()
    }
    let state = vike_model::StrategyState::of(&2_u32).expect("encodes");

    let mut vt = fake_vtable();
    vt.load_state = refuses;
    let mut s = StrategyFileHost::new(vt, "", "{}");
    let refused = Strategy::<FakeBroker>::load_state(&mut s, &state).expect_err("refused");
    assert_eq!(refused.reason(), WORDS, "the strategy's own words");
    assert!(Strategy::<FakeBroker>::failures(&s).is_empty(), "a refusal is an answer, no failure");

    for (export, words) in [
        (undecodable as LoadFn, "was not run: the file could not decode its input"),
        (panicked as LoadFn, "panicked"),
    ] {
        vt.load_state = export;
        let mut s = StrategyFileHost::new(vt, "", "{}");
        let refused = Strategy::<FakeBroker>::load_state(&mut s, &state).expect_err("not run");
        assert!(refused.reason().starts_with(&format!("the strategy file's load_state {words}")));
        assert!(!Strategy::<FakeBroker>::failures(&s).is_empty(), "counted: {refused}");
    }

    let mut vt = fake_vtable();
    (vt.create, vt.load_state) = (no_strategy, refuses);
    let mut s = StrategyFileHost::new(vt, "", "{}");
    let refused = Strategy::<FakeBroker>::load_state(&mut s, &state).expect_err("no strategy");
    assert!(refused.reason().contains("create() made no strategy"), "never asked: {refused}");
}

/// `ABI_VERSION` 17 (decision 0312): a strategy file's rebalance crosses the host's real thunk whole: its label, every
/// leg in its order with its weight bit for bit (a NaN included, for the engine's law to refuse in its words), both
/// options (an unset buffer stays unset), and an empty request too, which the engine refuses whole. Since 18 the
/// host's broker answers its id, which the guest reads back; since 20 each leg crosses as its symbol's id (one
/// past the universe included, for the engine's law to refuse) and the verb carries no id of the strategy's
/// at all (18 and 19 proved one set did not cross).
#[test]
fn a_rebalance_crosses_the_broker_slot_whole() {
    let options = vike_model::RebalanceOptions { buffer: Some(0.01), min_order: 0.001 };
    let legs = [(BTC, 0.4), (ETH, -0.25), (SymbolId::from_u32(2), f64::NAN)];
    let asked: (&str, &[(SymbolId, f64)], _) = ("rb", &legs, options);
    let empty: (&str, &[(SymbolId, f64)], _) = ("", &[], vike_model::RebalanceOptions::default());
    let mut fake = FakeBroker::default();
    let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
    let mut g =
        crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
    let (mut direct, mut got) = (FakeBroker::default(), Vec::new());
    for (label, legs, options) in [asked, empty, asked] {
        got.push((direct.rebalance(label, legs, options), g.rebalance(label, legs, options)));
    }
    assert_eq!(fake.orders, direct.orders, "the host's broker heard the file's requests as asked");
    assert!(got.iter().all(|(want, read)| want == read), "the guest reads the host's ids: {got:?}");
}

/// `ABI_VERSION` 18: `hears_order_events` is asked of the file once, by value, its answer the host's; a caught panic
/// (the export's `None`) reads `true`, the side on which no order outcome is lost, and is counted as a failure,
/// never read as "hears none"; a null handle is never asked.
#[test]
fn hears_order_events_crosses_and_a_panic_reads_hearing() {
    extern "C" fn declines(_h: *mut c_void) -> OptionAbi<bool> {
        OptionAbi::new(Some(false), true)
    }
    extern "C" fn panicked(_h: *mut c_void) -> OptionAbi<bool> {
        OptionAbi::new(None, true)
    }
    extern "C" fn must_not_be_called(_h: *mut c_void) -> OptionAbi<bool> {
        panic!("hears_order_events must never be called with a null handle");
    }
    extern "C" fn no_strategy(_: *const u8, _: usize, _: *const u8, _: usize) -> *mut c_void {
        std::ptr::null_mut()
    }
    let mut vt = fake_vtable();
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(Strategy::<FakeBroker>::hears_order_events(&s));

    vt.hears_order_events = declines;
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(!Strategy::<FakeBroker>::hears_order_events(&s), "the file's own answer");
    assert!(Strategy::<FakeBroker>::failures(&s).is_empty());

    vt.hears_order_events = panicked;
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(Strategy::<FakeBroker>::hears_order_events(&s), "a panic hears, never 'hears none'");
    let failed = Strategy::<FakeBroker>::failures(&s);
    assert_eq!(failed.count, 1, "and is counted: {failed:?}");

    (vt.create, vt.hears_order_events) = (no_strategy, must_not_be_called);
    let s = StrategyFileHost::new(vt, "", "{}");
    assert!(Strategy::<FakeBroker>::hears_order_events(&s), "a null handle is never asked");
}

/// `ABI_VERSION` 23: `hears` is asked of the file once, its answer the host's, a caught panic hearing every kind; and the
/// host hands the file no hook of a kind it left out: no quote, no book (none flattened), no order update, while an
/// order's end, a modify our gate refused (heard with the ends) and a fill still cross.
#[test]
fn hears_crosses_once_and_a_kind_left_out_is_not_dispatched() {
    use vike_model::StrategyHears as H;
    thread_local! {
        static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static HANDED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }
    extern "C" fn bar_only(_h: *mut c_void) -> OptionAbi<u32> {
        ASKED.with(|n| n.set(n.get() + 1));
        let hears = H::ALL.without(H::TICKS.with(H::ORDER_UPDATES));
        OptionAbi::new(Some(hears.bits()), u32::MAX)
    }
    extern "C" fn panicked(_h: *mut c_void) -> OptionAbi<u32> {
        OptionAbi::new(None, u32::MAX)
    }
    extern "C" fn quote(
        _h: *mut c_void,
        _b: BrokerRef,
        _q: *const LentTickQuoteAbi,
    ) -> StrategyFileStatusAbi {
        HANDED.with(|v| v.borrow_mut().push("quote"));
        StrategyFileStatusAbi::Ok
    }
    extern "C" fn book(_h: *mut c_void, _b: BrokerRef, _book: BookRef) -> StrategyFileStatusAbi {
        HANDED.with(|v| v.borrow_mut().push("book"));
        StrategyFileStatusAbi::Ok
    }
    extern "C" fn event(
        _h: *mut c_void,
        _b: BrokerRef,
        _e: *const OrderEventAbi,
    ) -> StrategyFileStatusAbi {
        HANDED.with(|v| v.borrow_mut().push("event"));
        StrategyFileStatusAbi::Ok
    }
    extern "C" fn fill(
        _h: *mut c_void,
        _b: BrokerRef,
        _f: *const FillAbi,
    ) -> StrategyFileStatusAbi {
        HANDED.with(|v| v.borrow_mut().push("fill"));
        StrategyFileStatusAbi::Ok
    }
    let mut vt = fake_vtable();
    let s = StrategyFileHost::new(vt, "", "{}");
    assert_eq!(Strategy::<FakeBroker>::hears(&s), H::ALL, "the trait's default, answered");

    (vt.hears, vt.on_tick_quote, vt.on_l2_book, vt.on_order_event, vt.on_fill) =
        (bar_only, quote, book, event, fill);
    let mut s: Box<dyn Strategy<FakeBroker>> = Box::new(StrategyFileHost::new(vt, "", "{}"));
    let mut b = FakeBroker::default();
    s.on_tick_quote(&mut b, &quote_tick());
    s.on_l2_book(&mut b, &seeded_book());
    let accepted = vike_model::OrderEvent {
        order_strategy_id: OrderStrategyId::new(1),
        rebalance_strategy_id: None,
        kind: vike_model::OrderEventKind::Accepted,
    };
    s.on_order_event(&mut b, &accepted);
    s.on_order_event(
        &mut b,
        &vike_model::OrderEvent { kind: vike_model::OrderEventKind::Filled, ..accepted },
    );
    let gone = vike_model::RefusalOrderDenial::NoSuchOrder;
    let refused = vike_model::OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(gone.error_code()),
        denial: gone,
    };
    s.on_order_event(&mut b, &vike_model::OrderEvent { kind: refused, ..accepted });
    s.on_fill(&mut b, &a_fill());
    assert_eq!(
        HANDED.with(|v| v.borrow().clone()),
        ["event", "event", "fill"],
        "an end, a modify our gate refused (heard with the ends) and a fill alone"
    );
    assert!(!s.hears().any(H::TICKS) && !s.hears().any(H::ORDER_UPDATES));
    assert_eq!(ASKED.with(std::cell::Cell::get), 1, "asked once");

    vt.hears = panicked;
    let s = StrategyFileHost::new(vt, "", "{}");
    assert_eq!(Strategy::<FakeBroker>::hears(&s), H::ALL, "a panic hears every kind");
    assert_eq!(Strategy::<FakeBroker>::failures(&s).count, 1, "and is counted");
}

/// `ABI_VERSION` 17: the leverage-ceiling read crosses the host's real thunk by value, both halves and each
/// `None` kept: the guest's `HostBroker` answers exactly what the host's broker holds, never the trait's
/// no-figure default.
#[test]
fn the_leverage_ceiling_read_crosses_as_the_host_holds_it() {
    for leverage in [
        vike_model::LeverageCeiling { mount: Some(3.0), account: Some(20.0) },
        vike_model::LeverageCeiling { mount: None, account: Some(1.0) },
        vike_model::LeverageCeiling::default(),
    ] {
        let mut fake = FakeBroker { leverage, ..FakeBroker::default() };
        let ctx: *mut c_void = (&mut fake as *mut FakeBroker).cast();
        let g =
            crate::guest::HostBroker::new(BrokerRef { ctx, vtable: broker_vtable::<FakeBroker>() });
        assert_eq!(g.leverage_ceiling(), leverage, "the guest's is the host's");
    }
}
