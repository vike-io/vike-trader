use super::*;
use crate::abi::{
    GridOptionAbi, LentBarAbi, LentPerpMetricAbi, LentTradeClosedRowAbi, OptionAbi,
    OrderPlacementAbi, StrAbi, TradingStatusAbi,
};
use std::cell::{Cell, RefCell};
use vike_marketdata::Bar;
use vike_model::{InputId, OrderPlacement, OrderStrategyId, SymbolId, TradeClosedRow};

thread_local! {
    static PLACES: RefCell<Vec<Placed>> = const { RefCell::new(Vec::new()) };
    /// The id [`rec_place`] and [`stub_place_group`] answer (`ABI_VERSION` 18): 0 is a host whose broker failed.
    static HOST_ID: Cell<u64> = const { Cell::new(7) };
    static BARS_CALLS: RefCell<usize> = const { RefCell::new(0) };
    static SYMBOL_AT_CALLS: RefCell<usize> = const { RefCell::new(0) };
    /// `(label, reason)` of every order [`stub_deny`] refused.
    static DENIED: RefCell<Vec<(String, vike_errors::ErrorCode)>> = const { RefCell::new(Vec::new()) };
    /// Whether [`stub_trading_status`] answers a state code no build knows.
    static STATUS_GARBLED: RefCell<bool> = const { RefCell::new(false) };
    /// Whether [`stub_trading_status`] answers a not-running account under an arming block word no build knows yet.
    static STATUS_FUTURE_BLOCK: RefCell<bool> = const { RefCell::new(false) };
    /// The bars [`stub_bars`] lends, as a host keeps its own.
    static STUB_BARS: Vec<Bar> = (0..STUB_BAR_COUNT)
        .map(|i| vike_marketdata::test_support::flat_bar_zero_volume(i as i64, 1.0))
        .collect();
}

/// `(symbol's id, label, side, qty, order, reduce_only)`, as recorded by `rec_place` — named to keep the
/// `thread_local!` declaration under clippy's `type_complexity` threshold.
type Placed = (u32, String, i32, f64, Option<OrderPlacement>, bool);

const STUB_BAR_COUNT: usize = 4;

/// The universe [`stub_symbol_count`], [`stub_symbol_by_name`], [`stub_symbol_id`] and [`stub_symbol_at`] answer.
const STUB_UNIVERSE: [&str; 2] = ["BTCUSDT", "ETHUSDT"];

fn read_symbol(s: *const u8, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    // SAFETY: the test's own stubs are called only through the vtable this test builds, with
    // `(s, n)` always the `(ptr, len)` of a live `&str` for the duration of this call — the
    // same contract `abi.rs`'s module doc states for every string crossing the boundary.
    let bytes = unsafe { std::slice::from_raw_parts(s, n) };
    std::str::from_utf8(bytes).expect("test harness only ever sends valid UTF-8").to_string()
}

/// One inert host slot past the erased context every slot opens with: its remaining parameter
/// types (each slot's own — that difference is the ABI) and the constant it answers.
macro_rules! host_stub {
    ($name:ident($($ty:ty),* $(,)?)) => {
        extern "C" fn $name(_c: *mut core::ffi::c_void, $(_: $ty),*) {}
    };
    ($name:ident($($ty:ty),*) -> $ret:ty => $answer:expr) => {
        extern "C" fn $name(_c: *mut core::ffi::c_void, $(_: $ty),*) -> $ret {
            $answer
        }
    };
}

/// `ABI_VERSION` 20: a read answers `1000 + id`, so a test sees which id crossed.
extern "C" fn stub_position(_c: *mut core::ffi::c_void, id: u32) -> f64 {
    1000.0 + f64::from(id)
}
host_stub!(stub_price(u32) -> f64 => 101.25);
host_stub!(stub_equity() -> f64 => 10_000.0);
host_stub!(stub_index() -> usize => 7);
host_stub!(stub_now() -> i64 => 1_700_000_000_000);
host_stub!(stub_quote_vwap(u32, i32, f64) -> crate::abi::OptionAbi<f64> => Some(42.0).into());
host_stub!(stub_depth_within_price(u32, i32, f64) -> f64 => 99.0);
host_stub!(stub_contract_value(u32) -> crate::abi::ContractValueOptionAbi =>
    Some(vike_model::ContractValue::inverse(100.0)).into());
extern "C" fn stub_bars(_c: *mut core::ffi::c_void, _s: u32) -> SliceAbi<LentBarAbi> {
    BARS_CALLS.with(|v| *v.borrow_mut() += 1);
    STUB_BARS.with(|bars| LentBarAbi::lend_all(bars))
}

// ---- OrderBroker slots: `place` records what crossed; the rest are inert here, their round
// trip over the real host vtable is
// `host_tests.rs`'s `every_order_verb_crosses_from_the_guest_to_the_host_as_itself` ----

/// Records what crossed, and answers [`HOST_ID`]'s id (`ABI_VERSION` 18).
extern "C" fn rec_place(
    _c: *mut core::ffi::c_void,
    symbol: u32,
    ts: *const u8,
    tn: usize,
    side: i32,
    qty: f64,
    order: OrderPlacementAbi,
    reduce_only: bool,
) -> u64 {
    let row = (symbol, read_symbol(ts, tn), side, qty, order.to_tagged_order(), reduce_only);
    PLACES.with(|v| v.borrow_mut().push(row));
    HOST_ID.with(Cell::get)
}
/// `OrderBroker::place_group`: answers [`HOST_ID`]'s id, the first leg's.
extern "C" fn stub_place_group(
    _c: *mut core::ffi::c_void,
    _s: u32,
    _legs: SliceAbi<crate::abi::OrderListLegAbi>,
) -> u64 {
    HOST_ID.with(Cell::get)
}
host_stub!(stub_instrument_grid(u32) -> GridOptionAbi => None.into());
host_stub!(
    stub_place_exit_leg(u32, u64, *const u8, usize, i32, f64, OrderPlacementAbi) -> u64 => 1
);
host_stub!(stub_place_at_close(u32, *const u8, usize, i32, f64, bool) -> u64 => 1);
host_stub!(stub_place_close_from_fill(u32, *const u8, usize, i32, f64, f64) -> u64 => 1);
host_stub!(stub_rests_reduce_only_while_flat() -> bool => false);
host_stub!(stub_history_only_grows() -> bool => false);
host_stub!(stub_modify(u64, OptionAbi<f64>, OptionAbi<f64>, OptionAbi<f64>));
host_stub!(stub_cancel(u64));
host_stub!(stub_avg_price(u32) -> f64 => 0.0);
/// `OrderBroker::deny`: records the label and the error the file lent (`ABI_VERSION` 21), and answers ids in a row
/// from 1.
extern "C" fn stub_deny(
    _c: *mut core::ffi::c_void,
    _s: u32,
    label: *const u8,
    label_len: usize,
    _qty: f64,
    error: SliceAbi<crate::abi::ErrorAbi>,
) -> u64 {
    let error = crate::abi::read_lent_error(error).expect("deny lends its error");
    let row = (read_symbol(label, label_len), error);
    DENIED.with(|d| {
        d.borrow_mut().push(row);
        d.borrow().len() as u64
    })
}
host_stub!(stub_publish_forecast(u32, f64, i64, OptionAbi<f64>));
extern "C" fn stub_symbol_at(_c: *mut core::ffi::c_void, i: usize) -> OptionAbi<StrAbi> {
    SYMBOL_AT_CALLS.with(|v| *v.borrow_mut() += 1);
    OptionAbi::<StrAbi>::of(STUB_UNIVERSE.get(i).copied())
}
// `ABI_VERSION` 20: the universe's count, its ids `0..`.
host_stub!(stub_symbol_count() -> u32 => STUB_UNIVERSE.len() as u32);
/// The id of a universe's name, `""` the own one.
fn stub_id_of(s: *const u8, n: usize) -> OptionAbi<u32> {
    let name = read_symbol(s, n);
    let at = if name.is_empty() { Some(0) } else { STUB_UNIVERSE.iter().position(|u| *u == name) };
    OptionAbi::new(at.map(|i| i as u32), 0)
}
/// `ABI_VERSION` 20: the door from text.
extern "C" fn stub_symbol_by_name(
    _c: *mut core::ffi::c_void,
    s: *const u8,
    n: usize,
) -> OptionAbi<u32> {
    stub_id_of(s, n)
}
/// `ABI_VERSION` 20: a row's symbol, lent as its handle (21).
extern "C" fn stub_symbol_id(
    _c: *mut core::ffi::c_void,
    s: *const vike_marketdata::Symbol,
) -> OptionAbi<u32> {
    let symbol = crate::abi::read_borrowed_slice(s, 1, "a symbol's handle")[0];
    stub_id_of(symbol.as_ptr(), symbol.len())
}
// ---- ABI_VERSION 6 stubs: the input [`STUB_INPUT`] holds [`STUB_INPUT_BARS`] bars and every other
// input none (since 21 an input crosses as its place: [`UNSERVED`] then [`INPUT`]); the ledger is what [`LEDGER`] says. Their round trip over the real host vtable is
// `host_tests.rs`'s `the_guest_reads_the_hosts_own_memory`.

const STUB_INPUT: &str = "bybit:ETHUSDT:1m";
/// The stub's declared inputs, by place (`ABI_VERSION` 21): [`STUB_UNSERVED`] then [`STUB_INPUT`].
const STUB_INPUTS: [&str; 2] = [STUB_UNSERVED, STUB_INPUT];
/// [`STUB_INPUT`]'s place.
const INPUT: InputId = InputId::from_u32(1);
/// [`STUB_UNSERVED`]'s place.
const UNSERVED: InputId = InputId::from_u32(0);
/// A place past the stub's inputs.
const PAST: InputId = InputId::from_u32(2);
const STUB_INPUT_BARS: usize = 3;
/// `ABI_VERSION` 10: the input [`STUB_INPUT`]'s whole series holds [`STUB_WHOLE_BARS`] bars (more than
/// have closed), [`STUB_UNSERVED`] is served none, and every other name an empty series.
const STUB_WHOLE_BARS: usize = 5;
const STUB_UNSERVED: &str = "bybit:XRPUSDT:1m";

thread_local! {
    /// The input's whole series; its first [`STUB_INPUT_BARS`] have closed.
    static STUB_WHOLE: Vec<Bar> = (0..STUB_WHOLE_BARS)
        .map(|i| vike_marketdata::test_support::flat_bar_zero_volume(i as i64, 10.0 + i as f64))
        .collect();
    /// The rows [`stub_closed_trades`] lends the first [`LEDGER`] of.
    static STUB_ROWS: Vec<TradeClosedRow> = (0..2)
        .map(|i| TradeClosedRow {
            symbol: "BTCUSDT".into(),
            tag: Default::default(),
            side: 1,
            entry_timestamp: 0,
            entry_bar: 0,
            entry_price: 0.0,
            exit_timestamp: 0,
            exit_bar: 0,
            exit_price: 0.0,
            qty: 0.0,
            pnl: 0.0,
            commission: 0.0,
            net: f64::from(i),
        })
        .collect();
    /// The perp-metrics rows [`stub_perp_metrics`] lends at [`INPUT`] (`ABI_VERSION` 22).
    static STUB_PERP_METRICS: Vec<vike_marketdata::PerpMetric> = (0..2)
        .map(|i| vike_marketdata::PerpMetric {
            ts: i,
            funding_rate: Some(0.0001 * i as f64),
            open_interest: (i == 1).then_some(42.0),
            ..vike_marketdata::PerpMetric::default()
        })
        .collect();
    /// What `stub_closed_trades` answers: `None` (no ledger) or a row count.
    static LEDGER: RefCell<Option<usize>> = const { RefCell::new(None) };
}

/// The input at `place` of [`STUB_INPUTS`]; `None` past them.
fn input_at(place: u32) -> Option<&'static str> {
    STUB_INPUTS.get(place as usize).copied()
}
extern "C" fn stub_input_bars(_c: *mut core::ffi::c_void, place: u32) -> SliceAbi<LentBarAbi> {
    let closed = if input_at(place) == Some(STUB_INPUT) { STUB_INPUT_BARS } else { 0 };
    STUB_WHOLE.with(|whole| LentBarAbi::lend_all(&whole[..closed]))
}
extern "C" fn stub_input_whole(
    _c: *mut core::ffi::c_void,
    place: u32,
) -> OptionAbi<SliceAbi<LentBarAbi>> {
    let name = input_at(place);
    let len = if name == Some(STUB_INPUT) { STUB_WHOLE_BARS } else { 0 };
    let whole = STUB_WHOLE.with(|whole| LentBarAbi::lend_all(&whole[..len]));
    OptionAbi::new((name != Some(STUB_UNSERVED)).then_some(whole), SliceAbi::empty())
}
extern "C" fn stub_perp_metrics(
    _c: *mut core::ffi::c_void,
    place: u32,
) -> SliceAbi<LentPerpMetricAbi> {
    let n = if input_at(place) == Some(STUB_INPUT) { 2 } else { 0 };
    STUB_PERP_METRICS.with(|rows| LentPerpMetricAbi::lend_all(&rows[..n]))
}
/// `ABI_VERSION` 23: the universe's id 1 holds the stub's two rows, the own symbol one, every other id none.
extern "C" fn stub_perp_metrics_of(
    _c: *mut core::ffi::c_void,
    symbol: u32,
) -> SliceAbi<LentPerpMetricAbi> {
    let n = match symbol {
        0 => 1,
        1 => 2,
        _ => 0,
    };
    STUB_PERP_METRICS.with(|rows| LentPerpMetricAbi::lend_all(&rows[..n]))
}
extern "C" fn stub_closed_trades(
    _c: *mut core::ffi::c_void,
) -> OptionAbi<SliceAbi<LentTradeClosedRowAbi>> {
    let lend = |n: usize| STUB_ROWS.with(|r| LentTradeClosedRowAbi::lend_all(&r[..n]));
    let rows = LEDGER.with(|l| *l.borrow()).map(lend);
    OptionAbi::new(rows, SliceAbi::empty())
}

/// `OrderBroker::trading_status`: `Halted` by the operator for every symbol, on route `bybit`.
extern "C" fn stub_trading_status(
    _: *mut core::ffi::c_void,
    _: OptionAbi<u32>,
) -> TradingStatusAbi {
    let abi = TradingStatusAbi::of(&halted_status());
    if STATUS_FUTURE_BLOCK.with(|g| *g.borrow()) {
        let block = vike_model::ArmingBlock::NoCredentials;
        let cause = vike_model::TradingStatusCause::of_arming(block)
            .expect("a block it does not run under");
        let down = TradingStatusAbi::of(&vike_model::TradingStatus::caused(bybit(), cause, 7));
        return TradingStatusAbi { block: StrAbi::of("from_the_future"), ..down };
    }
    if STATUS_GARBLED.with(|g| *g.borrow()) { TradingStatusAbi { state: 99, ..abi } } else { abi }
}

/// `OrderBroker::leverage_ceiling`: a mount cap of 3 and no account figure.
extern "C" fn stub_leverage_ceiling(_: *mut core::ffi::c_void) -> crate::abi::LeverageCeilingAbi {
    vike_model::LeverageCeiling { mount: Some(3.0), account: None }.into()
}

/// The route `bybit`, its default account.
fn bybit() -> Option<vike_model::accounts::account_keys::AccountRef> {
    Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(vike_model::Venue::Bybit))
}

fn halted_status() -> vike_model::TradingStatus {
    vike_model::TradingStatus::new(
        bybit(),
        vike_model::TradingState::Halted,
        vike_model::TradingStatusCause::Operator,
        7,
    )
    .expect("a cause at its step")
}

/// The host side every test here drives: the recording and stub slots above. A `static` because
/// [`HostBroker::new`] holds the vtable for `'static`, as a loaded strategy file's is.
static TEST_VTABLE: BrokerVTableAbi = BrokerVTableAbi {
    position: stub_position,
    price: stub_price,
    equity: stub_equity,
    index: stub_index,
    now: stub_now,
    bars: stub_bars,
    quote_vwap: stub_quote_vwap,
    depth_within_price: stub_depth_within_price,
    contract_value: stub_contract_value,
    instrument_grid: stub_instrument_grid,
    input_bars: stub_input_bars,
    closed_trades: stub_closed_trades,
    input_whole: stub_input_whole,
    perp_metrics: stub_perp_metrics,
    history_only_grows: stub_history_only_grows,
    place: rec_place,
    place_exit_leg: stub_place_exit_leg,
    place_at_close: stub_place_at_close,
    place_close_from_fill: stub_place_close_from_fill,
    rests_reduce_only_while_flat: stub_rests_reduce_only_while_flat,
    place_group: stub_place_group,
    modify: stub_modify,
    cancel: stub_cancel,
    deny: stub_deny,
    publish_forecast: stub_publish_forecast,
    average_price: stub_avg_price,
    symbol_at: stub_symbol_at,
    trading_status: stub_trading_status,
    leverage_ceiling: stub_leverage_ceiling,
    rebalance: stub_rebalance,
    symbol_count: stub_symbol_count,
    symbol_by_name: stub_symbol_by_name,
    symbol_id: stub_symbol_id,
    market_day: stub_market_day,
    perp_metrics_of: stub_perp_metrics_of,
};

/// `OrderBroker::market_day`: the FX week's day for the own symbol, a code no kind holds for id 1, the UTC day past it.
extern "C" fn stub_market_day(_: *mut core::ffi::c_void, symbol: u32) -> u8 {
    match symbol {
        0 => vike_model::MarketDayKind::FxWeek.code(),
        1 => 200,
        _ => 0,
    }
}

/// `OrderBroker::rebalance`: nothing recorded (the host side's round trip is `host_tests`'), the id 1 answered.
extern "C" fn stub_rebalance(_: *mut core::ffi::c_void, _: crate::abi::RebalanceRequestAbi) -> u64 {
    1
}

/// A guest-side broker over [`TEST_VTABLE`], with no host context behind it.
fn broker() -> HostBroker {
    HostBroker::new(BrokerRef { ctx: std::ptr::null_mut(), vtable: &TEST_VTABLE })
}

/// `ABI_VERSION` 18: a placing verb answers the host's id as the strategy's `OrderStrategyId`, and an order list
/// one id per leg counted from the first the host answered; an empty list reads no id. The host's 0 (its broker
/// failed the call) is never read as an id of the mount: the verb answers `OrderStrategyId::NEVER_MINTED`, so the
/// strategy cannot hold, modify or cancel an id that names another of its orders.
#[test]
fn the_hosts_id_is_read_and_its_zero_is_never_an_id() {
    use vike_model::{OrderListLeg, OrderType, TimeInForce};
    let leg = OrderListLeg {
        side: 1,
        qty: 1.0,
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
    let id = |n| OrderStrategyId::new(n).expect("not 0");
    let mut b = broker();
    HOST_ID.with(|h| h.set(7));
    let own = SymbolId::OWN;
    assert_eq!(b.place(own, "entry", 1, 1.0, OrderPlacement::Market, false), id(7));
    let legs = vec![("a".to_string(), leg.clone()), ("b".to_string(), leg.clone())];
    assert_eq!(b.place_group(own, legs), [id(7), id(8)], "leg k is the first's nth(k)");
    HOST_ID.with(|h| h.set(0));
    assert!(b.place_group(own, Vec::new()).is_empty(), "no legs, no id read");
    let never = OrderStrategyId::NEVER_MINTED;
    let placed = b.place(own, "entry", 1, 1.0, OrderPlacement::Market, false);
    assert_eq!(placed, never, "the host's 0 must never be read as an id of the mount");
    let group = b.place_group(own, vec![("a".to_string(), leg.clone()), ("b".to_string(), leg)]);
    assert_eq!(group, [never, never], "nor counted from");
    HOST_ID.with(|h| h.set(7));
}

/// `ABI_VERSION` 21: no order kind's word crosses, so a list with a leg of a kind the platform does not know is
/// refused at the verb, whole: each leg denied with one typed refusal naming the kind, an id each, and no list
/// crosses.
#[test]
fn a_list_with_a_leg_of_an_unknown_kind_is_denied_before_it_crosses() {
    use vike_model::{OrderListLeg, OrderType, TimeInForce};
    let leg = |order_type| OrderListLeg {
        side: 1,
        qty: 1.0,
        order_type,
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
    DENIED.with(|d| d.borrow_mut().clear());
    HOST_ID.with(|h| h.set(99));
    let mut b = broker();
    let legs = vec![
        ("entry".to_string(), leg(OrderType::Market)),
        ("odd".to_string(), leg(OrderType::Unrecognized("iceberg".into()))),
    ];
    let ids = b.place_group(SymbolId::OWN, legs);
    let id = |n| OrderStrategyId::new(n).expect("not 0");
    assert_eq!(ids, [id(1), id(2)], "each leg denied, its own id; the list's slot never answered");
    let denied = DENIED.with(|d| d.borrow().clone());
    assert_eq!(denied.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(), ["entry", "odd"]);
    let rule = "a leg of the order kind \"iceberg\", which this platform does not know".to_string();
    let want = vike_model::RefusalOrderGroup::BrokenList { rule }.error_code();
    assert!(denied.iter().all(|(_, error)| *error == want), "{denied:?}");
    HOST_ID.with(|h| h.set(7));
}

#[test]
fn position_reads_through_the_vtable() {
    let b = broker();
    assert_eq!(b.position(SymbolId::OWN), 1000.0);
}

/// `ABI_VERSION` 20: a per-symbol read crosses its symbol's id, never a text, and the door from text is the
/// host's; `ABI_VERSION` 21: an input crosses as its place in the declared inputs, never its name.
#[test]
fn a_read_crosses_the_id_and_an_input_its_place() {
    let b = broker();
    let eth = SymbolId::from_index(1);
    assert_eq!((b.position(eth), b.position(SymbolId::OWN)), (1001.0, 1000.0));
    assert_eq!(b.symbol("ETHUSDT"), Some(eth), "the host's universe");
    assert_eq!(b.symbol("BTCUSDT"), Some(SymbolId::OWN));
    assert_eq!(b.symbol("SOLUSDT"), None, "a name outside the universe has no id");
    assert_eq!(b.symbol_id(vike_marketdata::Symbol::new("ETHUSDT")), Some(eth), "a row's symbol");
    assert_eq!(b.input_bars(INPUT).len(), STUB_INPUT_BARS, "the input by its place");
    assert_eq!(b.input_whole(UNSERVED), None, "the unserved input by its place");
    assert_eq!(b.input_whole(INPUT).map(<[Bar]>::len), Some(STUB_WHOLE_BARS));
}

/// A place past the declared inputs (one that saturated, `InputId::nth(usize::MAX)`, included) reads as an input
/// with no bars, never another input's and never a panic.
#[test]
fn a_place_past_the_inputs_reads_no_bars() {
    let b = broker();
    assert!(b.input_bars(InputId::nth(usize::MAX)).is_empty());
    assert!(b.input_bars(PAST).is_empty());
    assert_eq!(b.input_bars(INPUT).len(), STUB_INPUT_BARS, "an ordinary place still reads");
}

#[test]
fn price_equity_index_now_and_the_defaulted_reads_cross_the_vtable() {
    let b = broker();
    assert_eq!(b.price(SymbolId::OWN), 101.25);
    assert_eq!(b.equity(), 10_000.0);
    assert_eq!(b.index(), 7);
    assert_eq!(b.now(), 1_700_000_000_000);
    assert_eq!(b.quote_vwap(SymbolId::OWN, 1, 1.0), Some(42.0));
    assert_eq!(b.depth_within_price(SymbolId::OWN, 1, 100.0), 99.0);
    assert_eq!(
        b.contract_value(SymbolId::OWN),
        Some(vike_model::ContractValue::inverse(100.0)),
        "the kind crosses with the unit, so an inverse contract is not read as linear"
    );
}

/// `ABI_VERSION` 14: every history read is the host's own slice, asked again on every call (one vtable
/// call each, nothing kept), so a host whose rows moved between two reads is read where they are now.
#[test]
fn every_read_is_the_hosts_slice_one_call_each() {
    BARS_CALLS.with(|v| *v.borrow_mut() = 0);
    let b = broker();
    let host = STUB_BARS.with(|bars| bars.as_ptr());
    let eth = SymbolId::from_index(1);
    assert_eq!(b.bars(SymbolId::OWN).as_ptr(), host, "the host's bars, not a copy");
    assert_eq!(b.bars(SymbolId::OWN).len(), STUB_BAR_COUNT);
    assert_eq!(b.bars(eth).as_ptr(), host);
    assert_eq!(BARS_CALLS.with(|v| *v.borrow()), 3, "one call a read");
    let whole = STUB_WHOLE.with(|whole| whole.as_ptr());
    assert_eq!(b.input_bars(INPUT).as_ptr(), whole);
    assert_eq!(b.input_whole(INPUT).map(<[Bar]>::as_ptr), Some(whole));
    LEDGER.with(|l| *l.borrow_mut() = Some(2));
    let rows = STUB_ROWS.with(|rows| rows.as_ptr());
    assert_eq!(b.closed_trades().map(<[TradeClosedRow]>::as_ptr), Some(rows));
}

/// A lent slice with rows at a null or misaligned pointer is a contract violation, refused loudly (the
/// template's `catch_unwind` reports it), never read; no rows is `&[]` whatever the pointer.
#[test]
fn a_null_or_misaligned_lent_slice_is_a_contract_violation() {
    let b = broker();
    let null = SliceAbi::<Bar> { ptr: std::ptr::null(), len: 2 };
    let misaligned = SliceAbi::<Bar> { ptr: std::ptr::without_provenance(1), len: 1 };
    for refused in [null, misaligned] {
        let read =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lent(&b, refused).len()));
        assert!(read.is_err(), "a slice at {:p} must be refused", refused.ptr);
    }
    assert!(lent(&b, SliceAbi::<Bar> { ptr: std::ptr::null(), len: 0 }).is_empty());
}

/// `OrderBroker::symbols` is the host's universe, never the trait's empty default: since `ABI_VERSION` 20 its
/// count (`symbol_count`), each id's text borrowed through `symbol_at` (`OrderBroker::symbol_name`), one
/// crossing a read and nothing copied; `""` past the universe. (The copy read once per `HostBroker`,
/// `ABI_VERSION` 8 to 19, is removed behaviour: no text is kept.)
#[test]
fn the_universe_crosses_by_its_count_and_each_name_through_symbol_at() {
    SYMBOL_AT_CALLS.with(|v| *v.borrow_mut() = 0);
    let b = broker();
    let names: Vec<&str> = b.symbols().map(|id| b.symbol_name(id)).collect();
    assert_eq!(names, STUB_UNIVERSE);
    let crossed = SYMBOL_AT_CALLS.with(|v| *v.borrow());
    assert_eq!(crossed, STUB_UNIVERSE.len(), "one crossing for each id's text");
    assert_eq!(b.symbol_name(SymbolId::from_index(STUB_UNIVERSE.len())), "", "past the universe");
}

// ---- ABI_VERSION 6: the input history and the closed trades, each a vtable read, never the
// trait's default (no bars, and `None`) ----

/// The declared input's bars cross; `OrderBroker::input` is their last; a place past the inputs reads nothing.
#[test]
fn input_bars_cross_the_vtable_and_input_is_their_last() {
    let b = broker();
    let bars = b.input_bars(INPUT);
    assert_eq!(bars.iter().map(|x| x.timestamp).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(b.input(INPUT).map(|x| x.close), Some(12.0));
    assert!(b.input_bars(PAST).is_empty());
    assert_eq!(b.input(PAST), None);
}

/// `ABI_VERSION` 22: an input's perp-metrics rows cross the vtable, read in place, and `perp_metric` is their last; a
/// place past the inputs and a bar input read none.
#[test]
fn perp_metrics_cross_the_vtable_and_perp_metric_is_their_last() {
    let b = broker();
    let rows = b.perp_metrics(INPUT);
    assert_eq!(rows.iter().map(|r| r.ts).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(rows.as_ptr(), STUB_PERP_METRICS.with(|r| r.as_ptr()), "the host's own rows");
    assert_eq!(b.perp_metric(INPUT).and_then(|r| r.open_interest), Some(42.0));
    assert!(b.perp_metrics(PAST).is_empty() && b.perp_metrics(UNSERVED).is_empty());
    assert_eq!(b.perp_metric(PAST), None);
}

/// `ABI_VERSION` 23: a symbol's own perp-metrics rows cross the vtable by its id, read in place, never the trait's empty
/// default, and `perp_metric_of` is their last; an id past the universe reads none.
#[test]
fn perp_metrics_of_cross_the_vtable_by_the_symbols_id() {
    let b = broker();
    let (own, leg, past) =
        (SymbolId::from_index(0), SymbolId::from_index(1), SymbolId::from_index(2));
    let rows = b.perp_metrics_of(leg);
    assert_eq!(rows.iter().map(|r| r.ts).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(rows.as_ptr(), STUB_PERP_METRICS.with(|r| r.as_ptr()), "the host's own rows");
    assert_eq!(b.perp_metric_of(leg).and_then(|r| r.open_interest), Some(42.0));
    assert_eq!(b.perp_metrics_of(own).len(), 1);
    assert!(b.perp_metrics_of(past).is_empty());
    assert_eq!(b.perp_metric_of(past), None);
}

/// `ABI_VERSION` 10: an input's whole series crosses the vtable, bars still to come included; `None` (no
/// whole series served) and an empty series cross as two answers, never the trait's `None` for both.
#[test]
fn the_whole_series_crosses_the_vtable_and_none_is_not_empty() {
    let b = broker();
    let whole = b.input_whole(INPUT).expect("served");
    assert_eq!(whole.iter().map(|x| x.timestamp).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
    assert_eq!(b.input_bars(INPUT).len(), STUB_INPUT_BARS, "the as-of read is unchanged");
    assert_eq!(b.input_whole(INPUT).map(<[Bar]>::len), Some(STUB_WHOLE_BARS));
    assert_eq!(b.input_whole(PAST).map(<[Bar]>::len), Some(0), "served, empty");
    assert_eq!(b.input_whole(UNSERVED), None, "not served");
}

/// `None` (the broker keeps no ledger) and an empty ledger cross as two answers, and rows cross.
#[test]
fn no_ledger_is_none_and_an_empty_ledger_is_some_empty() {
    for (answer, want) in [(None, None), (Some(0), Some(vec![])), (Some(2), Some(vec![0.0, 1.0]))] {
        LEDGER.with(|l| *l.borrow_mut() = answer);
        let b = broker();
        let nets = b.closed_trades().map(|rows| rows.iter().map(|r| r.net).collect::<Vec<_>>());
        assert_eq!(nets, want, "the host answered {answer:?}");
        assert!(b.closed_trades().into_iter().flatten().all(|r| r.symbol == "BTCUSDT"));
    }
}

/// The JSON the `ABI_VERSION` 8 exports lend and take round-trips: a params bag with its `None`s,
/// a state document (a `Value::Null` one included, which is not "saves nothing"), and text that is
/// not JSON is no state.
#[test]
fn the_lent_json_round_trips() {
    let bag =
        vike_model::StrategyParams::PositionController(vike_model::PositionControllerParams::new(
            5_000,
            1.5,
            vike_model::TripleBarrier::default(),
            0.75,
        ));
    assert_eq!(strategy_params_from_json(&params_json(&bag)), Some(bag));
    // `ABI_VERSION` 15: a state crosses as its msgpack bytes, read back as they are; bytes that are not
    // one msgpack value are no state.
    for state in [serde_json::json!({"fills": 3, "pct_scale": 0.97}), serde_json::Value::Null] {
        let state = vike_model::StrategyState::from_json_value(&state);
        assert_eq!(state_from_bytes(SliceAbi::of(state.bytes())), Some(state));
    }
    assert_eq!(state_from_bytes(SliceAbi::of(b"not msgpack \xc1")), None);
    let names = vec!["ETHUSDT".to_string(), "a \"b\"".to_string()];
    assert_eq!(serde_json::from_str::<Vec<String>>(&names_json(&names)).ok(), Some(names));
}

/// One forwarded event: its level code, its target and its text.
type Forwarded = (u32, String, String);

thread_local! {
    static FORWARDED: RefCell<Vec<Forwarded>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn capture_log(level: u32, target: StrAbi, message: StrAbi) {
    FORWARDED.with(|f| f.borrow_mut().push((level, target.read(), message.read())));
}

/// A file's `tracing` event reaches the log slot as its level, its target and ONE line of text (the
/// message, then each field as `name=value`, a text field unquoted); an event above the host's
/// level is not formatted or sent at all.
#[test]
fn a_files_tracing_event_reaches_the_log_slot_as_one_line() {
    vike_log::capture::scoped(TracingForward::new(capture_log, 2), || {
        tracing::warn!(rungs = 4, side = "bid", "quote pulled");
        tracing::info!("below the host's level");
    });
    let forwarded = FORWARDED.with(|f| f.borrow().clone());
    assert_eq!(
        forwarded,
        vec![(2, module_path!().to_string(), "quote pulled rungs=4 side=bid".to_string())]
    );
    assert_eq!(
        crate::abi::log_level_filter(crate::abi::log_filter_code(
            tracing::level_filters::LevelFilter::WARN
        )),
        tracing::level_filters::LevelFilter::WARN
    );
    assert_eq!(crate::abi::log_filter_code(tracing::level_filters::LevelFilter::OFF), 0);
}

/// The read crosses to the host (`ABI_VERSION` 16), never the trait's `Active` default: a strategy file
/// must read the status a built-in reads.
#[test]
fn trading_status_reads_through_the_vtable() {
    assert_eq!(broker().trading_status(Some(SymbolId::OWN)), halted_status());
    assert_eq!(broker().trading_status(None), halted_status(), "the mount-wide read crosses too");
}

/// The read crosses to the host (`ABI_VERSION` 22), never the trait's UTC default; a code the file's SDK holds no
/// kind of reads as the UTC day, never a panic.
#[test]
fn market_day_reads_through_the_vtable() {
    assert_eq!(broker().market_day(SymbolId::OWN), vike_model::MarketDayKind::FxWeek);
    assert_eq!(broker().market_day(SymbolId::from_index(1)), vike_model::MarketDayKind::Utc);
    assert_eq!(broker().market_day(SymbolId::from_index(2)), vike_model::MarketDayKind::Utc);
}

/// The read crosses to the host (`ABI_VERSION` 17), never the trait's no-figure default.
#[test]
fn leverage_ceiling_reads_through_the_vtable() {
    let read = broker().leverage_ceiling();
    assert_eq!(read, vike_model::LeverageCeiling { mount: Some(3.0), account: None });
}

/// A newer host's arming block word (the list is not in the boundary hash) reads as a not-running account with
/// `NotRunningReason::Unknown` at `Halted`: never dropped, never `Active`, no panic (B1).
#[test]
fn an_arming_block_word_from_the_future_reads_not_running_at_halted() {
    STATUS_FUTURE_BLOCK.with(|g| *g.borrow_mut() = true);
    let read = broker().trading_status(Some(SymbolId::OWN));
    STATUS_FUTURE_BLOCK.with(|g| *g.borrow_mut() = false);
    assert_eq!(read.state(), vike_model::TradingState::Halted);
    let unknown =
        vike_model::TradingStatusCause::AccountNotRunning(vike_model::NotRunningReason::Unknown);
    assert_eq!(read.cause(), Some(unknown));
}

/// A status the file cannot read is read as `TradingStatusCause::Unknown` at `Halted`: never a guessed `Active`, no
/// panic.
#[test]
fn an_unreadable_trading_status_reads_as_unknown_at_halted() {
    STATUS_GARBLED.with(|g| *g.borrow_mut() = true);
    let read = broker().trading_status(Some(SymbolId::OWN));
    STATUS_GARBLED.with(|g| *g.borrow_mut() = false);
    assert_eq!(read.state(), vike_model::TradingState::Halted);
    assert_eq!(read.cause(), Some(vike_model::TradingStatusCause::Unknown));
}
