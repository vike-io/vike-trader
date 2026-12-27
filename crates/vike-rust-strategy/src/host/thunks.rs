//! The `BrokerVTableAbi` thunks: the `extern "C"` frames a strategy file calls back into the host through.

use std::ffi::c_void;

use vike_model::{InputId, OrderBroker, SymbolId};

use crate::abi::{
    ErrorAbi, GridOptionAbi, LentBarAbi, LentPerpMetricAbi, LentTradeClosedRowAbi, OptionAbi,
    OrderListLegAbi, OrderPlacementAbi, SliceAbi, StrAbi, order_list_of, read_borrowed_str,
    read_lent_error,
};

use super::guarded;

/// Recover the concrete `&mut B` a generic thunk's erased `ctx` was built from.
///
/// A macro rather than a generic helper FUNCTION deliberately: a safe fn of shape
/// `fn f<'a, B>(ctx: *mut c_void) -> &'a mut B` would let its caller pick ANY `'a` it likes
/// (lifetime laundering) — the classic unsound-helper shape. Expanding inline at each call site
/// keeps the borrow tied to that call's own stack frame, the same reason `crates/bridges/fxcm`'s
/// `bind!` macro (`src/loader.rs`) exists rather than a same-shaped function.
macro_rules! broker_mut {
    ($ctx:expr, $B:ty) => {{
        // SAFETY: every caller of a generic thunk below builds `$ctx` as `broker as *mut $B as
        // *mut c_void` in the SAME call frame that then invokes the strategy file (`StrategyFileHost`'s
        // trait methods, further down) — a live, exclusively-borrowed `&mut $B` for exactly the
        // duration of the strategy file call currently unwinding back through this thunk. The strategy file
        // ABI is synchronous, so no other reference to it can be alive concurrently.
        unsafe { &mut *($ctx as *mut $B) }
    }};
}

/// Read a borrowed `(ptr, len)` pair as the `&str` it is, for the thunk's call only (no copy: a
/// symbol is read on every thunk call), checked rather than lossy: bytes crossing this ABI are
/// supposed to be an exact copy of a Rust `&str`'s bytes, so a decode failure is a CONTRACT VIOLATION worth a loud
/// panic rather than a quietly-corrupted symbol. That panic is only safe to take because every
/// call site below runs inside [`guarded`] — never call this outside one. The unsafe read itself
/// is `abi.rs`'s `read_borrowed_str`, the crate's one spelling of it.
fn read_str<'a>(ptr: *const u8, len: usize) -> &'a str {
    read_borrowed_str(ptr, len, "symbol")
}

/// The symbol a strategy file named by its id (`ABI_VERSION` 20): any `u32` is an id, and the host's broker
/// answers one past its universe as a symbol it does not trade (a read) or refuses it (a verb), never trusts it.
fn id(raw: u32) -> SymbolId {
    SymbolId::from_u32(raw)
}

// ---- the `OrderBroker` reads, one instantiation per concrete B a caller monomorphizes ----

pub(super) extern "C" fn t_position<B: OrderBroker>(ctx: *mut c_void, s: u32) -> f64 {
    guarded("OrderBroker::position", 0.0, || broker_mut!(ctx, B).position(id(s)))
}
pub(super) extern "C" fn t_price<B: OrderBroker>(ctx: *mut c_void, s: u32) -> f64 {
    guarded("OrderBroker::price", 0.0, || broker_mut!(ctx, B).price(id(s)))
}
pub(super) extern "C" fn t_equity<B: OrderBroker>(ctx: *mut c_void) -> f64 {
    guarded("OrderBroker::equity", 0.0, || broker_mut!(ctx, B).equity())
}
pub(super) extern "C" fn t_index<B: OrderBroker>(ctx: *mut c_void) -> usize {
    guarded("OrderBroker::index", 0, || broker_mut!(ctx, B).index())
}
pub(super) extern "C" fn t_now<B: OrderBroker>(ctx: *mut c_void) -> i64 {
    guarded("OrderBroker::now", 0, || broker_mut!(ctx, B).now())
}
/// `OrderBroker::bars`, lent: the host's own bars, valid for the dispatch (`ABI_VERSION` 14).
pub(super) extern "C" fn t_bars<B: OrderBroker>(ctx: *mut c_void, s: u32) -> SliceAbi<LentBarAbi> {
    guarded("OrderBroker::bars", SliceAbi::empty(), || {
        LentBarAbi::lend_all(broker_mut!(ctx, B).bars(id(s)))
    })
}
pub(super) extern "C" fn t_quote_vwap<B: OrderBroker>(
    ctx: *mut c_void,
    s: u32,
    side: i32,
    qty: f64,
) -> OptionAbi<f64> {
    guarded("OrderBroker::quote_vwap", OptionAbi::<f64>::from(None), || {
        broker_mut!(ctx, B).quote_vwap(id(s), side, qty).into()
    })
}
pub(super) extern "C" fn t_depth_within_price<B: OrderBroker>(
    ctx: *mut c_void,
    s: u32,
    side: i32,
    limit_px: f64,
) -> f64 {
    guarded("OrderBroker::depth_within_price", 0.0, || {
        broker_mut!(ctx, B).depth_within_price(id(s), side, limit_px)
    })
}
pub(super) extern "C" fn t_contract_value<B: OrderBroker>(
    ctx: *mut c_void,
    s: u32,
) -> crate::abi::ContractValueOptionAbi {
    guarded("OrderBroker::contract_value", crate::abi::ContractValueOptionAbi::from(None), || {
        broker_mut!(ctx, B).contract_value(id(s)).into()
    })
}
/// `OrderBroker::market_day` (`ABI_VERSION` 22), the symbol by its id, answered as its kind's code. A host panic
/// answers the UTC day's `0`, never read: the dispatch is poisoned.
pub(super) extern "C" fn t_market_day<B: OrderBroker>(ctx: *mut c_void, s: u32) -> u8 {
    guarded("OrderBroker::market_day", 0, || broker_mut!(ctx, B).market_day(id(s)).code())
}
/// `OrderBroker::trading_status` (`ABI_VERSION` 16), the symbol by its id, `None` the mount-wide status
/// (`ABI_VERSION` 20). The neutral answer after a panic is never read: the dispatch is poisoned.
pub(super) extern "C" fn t_trading_status<B: OrderBroker>(
    ctx: *mut c_void,
    s: OptionAbi<u32>,
) -> crate::abi::TradingStatusAbi {
    // a host panic answers the strictest: `Unknown` at `Halted`, never `Active` (the dispatch is poisoned anyway)
    let neutral = crate::abi::TradingStatusAbi::UNKNOWN_AT_HALTED;
    guarded("OrderBroker::trading_status", neutral, || {
        crate::abi::TradingStatusAbi::of(&broker_mut!(ctx, B).trading_status(s.get().map(id)))
    })
}
/// `OrderBroker::leverage_ceiling` (`ABI_VERSION` 17), by value. The neutral answer after a panic is never read:
/// the dispatch is poisoned.
pub(super) extern "C" fn t_leverage_ceiling<B: OrderBroker>(
    ctx: *mut c_void,
) -> crate::abi::LeverageCeilingAbi {
    let neutral = vike_model::LeverageCeiling::default().into();
    guarded("OrderBroker::leverage_ceiling", neutral, || {
        broker_mut!(ctx, B).leverage_ceiling().into()
    })
}
/// Answers the rebalance's id, as a placing verb does (`ABI_VERSION` 18): the request crosses with no id, and the
/// host's broker stamps the one it mints.
pub(super) extern "C" fn t_rebalance<B: OrderBroker>(
    ctx: *mut c_void,
    request: crate::abi::RebalanceRequestAbi,
) -> u64 {
    guarded("OrderBroker::rebalance", 0, || {
        let (label, legs, options) = request.to_parts();
        broker_mut!(ctx, B).rebalance(&label, &legs, options).get()
    })
}
pub(super) extern "C" fn t_instrument_grid<B: OrderBroker>(
    ctx: *mut c_void,
    s: u32,
) -> GridOptionAbi {
    guarded("OrderBroker::instrument_grid", GridOptionAbi::from(None), || {
        broker_mut!(ctx, B).instrument_grid(id(s)).into()
    })
}

// The input history and the closed-trade ledger, lent as the bars are. A broker keeping no ledger, or
// serving no whole series, answers `None`, never an empty slice.

// An input by its place in `Strategy::inputs` (`ABI_VERSION` 21): any `u32` is one, and a place past the inputs
// reads as no bars.
pub(super) extern "C" fn t_input_bars<B: OrderBroker>(
    ctx: *mut c_void,
    input: u32,
) -> SliceAbi<LentBarAbi> {
    guarded("OrderBroker::input_bars", SliceAbi::empty(), || {
        LentBarAbi::lend_all(broker_mut!(ctx, B).input_bars(InputId::from_u32(input)))
    })
}
pub(super) extern "C" fn t_input_whole<B: OrderBroker>(
    ctx: *mut c_void,
    input: u32,
) -> OptionAbi<SliceAbi<LentBarAbi>> {
    guarded("OrderBroker::input_whole", OptionAbi::new(None, SliceAbi::empty()), || {
        let whole = broker_mut!(ctx, B).input_whole(InputId::from_u32(input));
        OptionAbi::new(whole.map(LentBarAbi::lend_all), SliceAbi::empty())
    })
}
/// A perp-metrics input by its place (`ABI_VERSION` 22, decision 0328); a place past the inputs, or a bar input's,
/// reads as no rows.
pub(super) extern "C" fn t_perp_metrics<B: OrderBroker>(
    ctx: *mut c_void,
    input: u32,
) -> SliceAbi<LentPerpMetricAbi> {
    guarded("OrderBroker::perp_metrics", SliceAbi::empty(), || {
        LentPerpMetricAbi::lend_all(broker_mut!(ctx, B).perp_metrics(InputId::from_u32(input)))
    })
}
/// A symbol's own perp metrics by its id (`ABI_VERSION` 23, the short form `perp_metrics` of a strategy of several
/// symbols); an id past the universe, or a strategy that declared no short form, reads as no rows.
pub(super) extern "C" fn t_perp_metrics_of<B: OrderBroker>(
    ctx: *mut c_void,
    s: u32,
) -> SliceAbi<LentPerpMetricAbi> {
    guarded("OrderBroker::perp_metrics_of", SliceAbi::empty(), || {
        LentPerpMetricAbi::lend_all(broker_mut!(ctx, B).perp_metrics_of(id(s)))
    })
}
/// `ABI_VERSION` 13; read by the order language (`vike_tactics::Tactics::closed_net`), whose neutral
/// answer `false` only makes it fold the closed rows from the first again.
pub(super) extern "C" fn t_history_only_grows<B: OrderBroker>(ctx: *mut c_void) -> bool {
    guarded("OrderBroker::history_only_grows", false, || broker_mut!(ctx, B).history_only_grows())
}
pub(super) extern "C" fn t_closed_trades<B: OrderBroker>(
    ctx: *mut c_void,
) -> OptionAbi<SliceAbi<LentTradeClosedRowAbi>> {
    guarded("OrderBroker::closed_trades", OptionAbi::new(None, SliceAbi::empty()), || {
        let closed = broker_mut!(ctx, B).closed_trades();
        OptionAbi::new(closed.map(LentTradeClosedRowAbi::lend_all), SliceAbi::empty())
    })
}

// ---- the `OrderBroker` verbs, bound `B: OrderBroker` ----
//
// Each order verb hands the host's broker the symbol the strategy named, by its id since `ABI_VERSION` 20
// (`SymbolId::OWN`: the mount's own), as a compiled-in strategy's call does (`ABI_VERSION` 8).
//
// ⚠ An order the host cannot decode (an unknown kind code, an order list leg with a code this host
// does not know) PANICS here, inside `guarded`, so the dispatch is poisoned and
// re-raised on the host's own stack: no order may silently vanish, and a guessed kind is an order
// the strategy never asked for.

fn order_of(o: &OrderPlacementAbi) -> vike_model::OrderPlacement {
    o.to_tagged_order().unwrap_or_else(|| {
        panic!(
            "strategy file ABI contract violated: order kind code {} is not one this host knows",
            o.kind
        )
    })
}

/// The order a strategy file names by its id (`ABI_VERSION` 18). The guest crosses only a
/// `vike_model::OrderStrategyId`, never 0; a 0 (a file that breaks the contract) reads as
/// `vike_model::OrderStrategyId::NEVER_MINTED`, which names no order, never as some order the strategy did not name:
/// a modify of it is refused `NoSuchOrder` and a cancel of it reaches nothing.
fn named_order(raw: u64) -> vike_model::OrderStrategyId {
    vike_model::OrderStrategyId::new(raw).unwrap_or(vike_model::OrderStrategyId::NEVER_MINTED)
}

// Each placing verb answers the id its host broker minted (`ABI_VERSION` 18). A host panic answers `guarded`'s
// neutral 0, which names no order and which the guest reads as the never-minted id (`crate::guest`'s `order_id`).

pub(super) extern "C" fn t_place<B: OrderBroker>(
    ctx: *mut c_void,
    symbol: u32,
    s: *const u8,
    n: usize,
    side: i32,
    qty: f64,
    order: OrderPlacementAbi,
    reduce_only: bool,
) -> u64 {
    guarded("OrderBroker::place", 0, || {
        let label = read_str(s, n);
        broker_mut!(ctx, B).place(id(symbol), label, side, qty, order_of(&order), reduce_only).get()
    })
}
pub(super) extern "C" fn t_place_exit_leg<B: OrderBroker>(
    ctx: *mut c_void,
    symbol: u32,
    joins: u64,
    s: *const u8,
    n: usize,
    side: i32,
    qty: f64,
    order: OrderPlacementAbi,
) -> u64 {
    guarded("OrderBroker::place_exit_leg", 0, || {
        let (symbol, label) = (id(symbol), read_str(s, n));
        // 0 is `None`: this leg starts its exit
        let joins = vike_model::OrderStrategyId::new(joins);
        let b = broker_mut!(ctx, B);
        b.place_exit_leg(symbol, joins, label, side, qty, order_of(&order)).get()
    })
}
pub(super) extern "C" fn t_place_at_close<B: OrderBroker>(
    ctx: *mut c_void,
    symbol: u32,
    s: *const u8,
    n: usize,
    side: i32,
    qty: f64,
    reduce_only: bool,
) -> u64 {
    guarded("OrderBroker::place_at_close", 0, || {
        let (symbol, label) = (id(symbol), read_str(s, n));
        broker_mut!(ctx, B).place_at_close(symbol, label, side, qty, reduce_only).get()
    })
}
pub(super) extern "C" fn t_place_close_from_fill<B: OrderBroker>(
    ctx: *mut c_void,
    symbol: u32,
    s: *const u8,
    n: usize,
    side: i32,
    qty: f64,
    level: f64,
) -> u64 {
    guarded("OrderBroker::place_close_from_fill", 0, || {
        let (symbol, label) = (id(symbol), read_str(s, n));
        broker_mut!(ctx, B).place_close_from_fill(symbol, label, side, qty, level).get()
    })
}
pub(super) extern "C" fn t_rests_reduce_only_while_flat<B: OrderBroker>(ctx: *mut c_void) -> bool {
    guarded("OrderBroker::rests_reduce_only_while_flat", false, || {
        broker_mut!(ctx, B).rests_reduce_only_while_flat()
    })
}
/// Answers the first leg's id, 0 for no legs. The guest builds leg `k`'s as the first's `nth(k)`, so a host broker
/// that answered other than one id per leg, in a row, would hand the strategy ids of other orders: refused here,
/// a panic inside [`guarded`].
pub(super) extern "C" fn t_place_group<B: OrderBroker>(
    ctx: *mut c_void,
    symbol: u32,
    legs: SliceAbi<OrderListLegAbi>,
) -> u64 {
    guarded("OrderBroker::place_group", 0, || {
        let symbol = id(symbol);
        let legs = order_list_of(legs).unwrap_or_else(|e| {
            panic!("strategy file ABI contract violated: the order list's {e}")
        });
        let n = legs.len();
        let ids = broker_mut!(ctx, B).place_group(symbol, legs);
        let in_a_row = ids.len() == n && ids.iter().enumerate().all(|(k, id)| *id == ids[0].nth(k));
        assert!(
            in_a_row,
            "the host's broker answered {ids:?} for {n} legs, not one id per leg in a row"
        );
        ids.first().map_or(0, |first| first.get())
    })
}
pub(super) extern "C" fn t_modify<B: OrderBroker>(
    ctx: *mut c_void,
    order: u64,
    new_qty: OptionAbi<f64>,
    new_price: OptionAbi<f64>,
    new_trigger: OptionAbi<f64>,
) {
    guarded("OrderBroker::modify", (), || {
        let order = named_order(order);
        broker_mut!(ctx, B).modify(order, new_qty.into(), new_price.into(), new_trigger.into());
    });
}
pub(super) extern "C" fn t_cancel<B: OrderBroker>(ctx: *mut c_void, order: u64) {
    guarded("OrderBroker::cancel", (), || broker_mut!(ctx, B).cancel(named_order(order)));
}
pub(super) extern "C" fn t_deny<B: OrderBroker>(
    ctx: *mut c_void,
    symbol: u32,
    s: *const u8,
    n: usize,
    qty: f64,
    error: SliceAbi<ErrorAbi>,
) -> u64 {
    guarded("OrderBroker::deny", 0, || {
        // Rebuilt into the host's own tables; a file that lends no rows stated none, which reads as id 0.
        let error = read_lent_error(error).unwrap_or(vike_errors::ErrorCode::UNSTATED);
        broker_mut!(ctx, B).deny(id(symbol), read_str(s, n), qty, error).get()
    })
}
/// The forecast is rebuilt through `vike_model::Forecast::new`, the one rule: the guest can only hold
/// one that rule accepted, so a refused term is a contract violation, a panic inside [`guarded`] as an
/// undecodable order is.
pub(super) extern "C" fn t_publish_forecast<B: OrderBroker>(
    ctx: *mut c_void,
    symbol: u32,
    value: f64,
    horizon_ms: i64,
    confidence: OptionAbi<f64>,
) {
    guarded("OrderBroker::publish_forecast", (), || {
        let symbol = id(symbol);
        let forecast = vike_model::Forecast::new(value, horizon_ms, confidence.into())
            .unwrap_or_else(|why| panic!("a forecast the rule refuses crossed the ABI: {why}"));
        broker_mut!(ctx, B).publish_forecast(symbol, forecast);
    });
}
pub(super) extern "C" fn t_avg_price<B: OrderBroker>(ctx: *mut c_void, s: u32) -> f64 {
    guarded("OrderBroker::average_price", 0.0, || broker_mut!(ctx, B).average_price(id(s)))
}
/// The text of symbol `i` of the host broker's universe (`OrderBroker::symbol_name`), borrowed from its broker:
/// the universe changes only between the strategy file's calls, never while one runs. `None` past its end.
pub(super) extern "C" fn t_symbol_at<B: OrderBroker>(
    ctx: *mut c_void,
    i: usize,
) -> OptionAbi<StrAbi> {
    guarded("OrderBroker::symbol_name", OptionAbi::new(None, StrAbi::empty()), || {
        let b = broker_mut!(ctx, B);
        let name = (i < b.symbols().len()).then(|| b.symbol_name(SymbolId::from_index(i)));
        OptionAbi::<StrAbi>::of(name)
    })
}
/// How many symbols the host broker's universe holds (`OrderBroker::symbols`, `ABI_VERSION` 20). A universe
/// is far below `u32::MAX`; a larger count saturates, as an id does.
pub(super) extern "C" fn t_symbol_count<B: OrderBroker>(ctx: *mut c_void) -> u32 {
    guarded("OrderBroker::symbols", 0, || {
        u32::try_from(broker_mut!(ctx, B).symbols().len()).unwrap_or(u32::MAX)
    })
}
/// `OrderBroker::symbol` (`ABI_VERSION` 20): the id of the symbol named by the borrowed text, `""` the mount's own.
pub(super) extern "C" fn t_symbol_by_name<B: OrderBroker>(
    ctx: *mut c_void,
    s: *const u8,
    n: usize,
) -> OptionAbi<u32> {
    guarded("OrderBroker::symbol", OptionAbi::new(None, 0), || {
        let found = broker_mut!(ctx, B).symbol(read_str(s, n));
        OptionAbi::new(found.map(SymbolId::get), 0)
    })
}
/// `OrderBroker::symbol_id` (`ABI_VERSION` 20): a row's symbol, the file's handle lent for the call (21; its
/// borrowed text before), asked of the host's broker as it is: nothing is read as text or interned here.
pub(super) extern "C" fn t_symbol_id<B: OrderBroker>(
    ctx: *mut c_void,
    s: *const vike_marketdata::Symbol,
) -> OptionAbi<u32> {
    guarded("OrderBroker::symbol_id", OptionAbi::new(None, 0), || {
        let handle = crate::abi::read_borrowed_slice(s, 1, "a symbol's handle")[0];
        OptionAbi::new(broker_mut!(ctx, B).symbol_id(handle).map(SymbolId::get), 0)
    })
}
