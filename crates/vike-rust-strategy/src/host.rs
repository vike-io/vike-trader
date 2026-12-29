//! The HOST side: wraps a loaded strategy file handle as an ordinary [`vike_model::Strategy`], so
//! `vike-studio-core`/`vike-backend` drive it exactly like any built-in strategy.
//!
//! ⚠ **Layering forces this to be GENERIC over `OrderBroker`, not hard-wired to `OrderBrokerSimulator`.** The
//! design names this crate's job as producing "`Strategy<OrderBrokerSimulator>`", but `OrderBrokerSimulator` lived in
//! `vike-backtest` when this was written, declared `layer = 50` — ABOVE this crate's then
//! `layer = 41` (`crates/vike-ops/tests/architecture/layer_gate.rs`: every normal dependency must be STRICTLY
//! lower). So `vike-rust-strategy` could not name `OrderBrokerSimulator` at all without inverting the
//! dependency graph. ⚠ That reason briefly EXPIRED on 2026-09-27, when `OrderBrokerSimulator`
//! (`crates/vike-simulator/src/engine/sim_broker.rs`) moved to `vike-simulator` at layer 30 (docs/decisions/0087),
//! and came back the same day: this crate dropped to `layer = 15`, so the simulator is ABOVE it again
//! and naming `OrderBrokerSimulator` is illegal by rank once more. The generic shape was never only a rank
//! workaround anyway — it is the NARROWER one: this crate needs only `OrderBroker`, and a normal edge
//! on the simulator would put it into every consumer's graph for nothing.
//! Every thunk is instead generic over any `B: vike_model::OrderBroker`, and [`StrategyFileHost`] is a
//! `Strategy<B>` for every such `B`: a HIGHER-layer crate boxes it as the `Box<dyn Strategy<OrderBrokerSimulator>>`
//! the simulator runs, the `Box<dyn Strategy<ViewBroker>>` a sandboxed live child serves, or (the history core) a
//! strategy on `LiveBroker<'a>` for every `'a`, never this one.
//!
//! ⚠ **No `'static` bound, and the host names no broker** (sdk-19). The bound served only the `TypeId` key of a
//! vtable registry, and `LiveBroker<'a>` is not `'static`, so a file could not be hosted on the core's own broker:
//! the history core copied its read side into a view broker each hook instead. The vtable is now an associated
//! constant per broker type ([`broker_vtable`]), chosen per dispatch by the call's own `B`, and the host carries no
//! type parameter, so it is `Strategy<LiveBroker<'a>>` for every `'a` at once (a host typed by its broker could be
//! one for ONE `'a` only). Nothing that crosses moved: the thunks, `BrokerVTableAbi` and `BrokerRef` are as they were.
//!
//! ⚠ **`OrderBroker` alone since `ABI_VERSION` 8 (the one broker interface).** A user's entry bounds
//! `B: vike_model::OrderBroker + 'static`, and every thunk here bounds `OrderBroker`; `OrderBrokerSimulator` and the
//! live core's `LiveBroker` implement it (the one broker plan's step 9 moved the reads of the deleted `Broker` trait
//! into it). Until 8 they also bound `HftBroker`, whose symbol-less `position` made every call to either `position` a
//! UFCS call; nothing here names it any more.
//!
//! ⚠ **Review Critical 1: every `t_*` thunk below wraps its body in `catch_unwind`.** These are
//! `extern "C"` frames CALLED BY STRATEGY FILE CODE — the OTHER direction from the ones the design's
//! global constraint named ("every extern "C" entry point in the strategy file wraps catch_unwind"),
//! which is why that rule alone did not cover them. A panic in a host-side `OrderBroker` impl (a
//! `OrderBrokerSimulator` unwrap, an out-of-range index, an allocation failure) or in `read_str` (this file,
//! deliberately panicking rather than lossy on a contract violation) would otherwise unwind out
//! of a C-ABI frame and hit rustc's abort shim — "it destroys the backtest server", the exact
//! outcome the design exists to prevent. See [`guarded`].

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use vike_marketdata::Bar;
use vike_model::{OrderBroker, Strategy, StrategyFailures};

use crate::abi::{
    BarStepAbi, BookRef, BrokerRef, BrokerVTableAbi, FillAbi, FlowToxicityAbi, LentBarAbi,
    LentError, LentTickMarkAbi, LentTickQuoteAbi, LentTickTradeAbi, LoadStateAbi, OptionAbi,
    OrderEventAbi, StrAbi, StrategyFileStatusAbi, TradingStatusAbi, order_event_error,
};

use book::{BOOK_VTABLE, BookCursor};
use thunks::{
    t_avg_price, t_bars, t_cancel, t_closed_trades, t_contract_value, t_deny, t_depth_within_price,
    t_equity, t_history_only_grows, t_index, t_input_bars, t_input_whole, t_instrument_grid,
    t_leverage_ceiling, t_market_day, t_modify, t_now, t_perp_metrics, t_perp_metrics_of, t_place,
    t_place_at_close, t_place_close_from_fill, t_place_exit_leg, t_place_group, t_position,
    t_price, t_publish_forecast, t_quote_vwap, t_rebalance, t_rests_reduce_only_while_flat,
    t_symbol_at, t_symbol_by_name, t_symbol_count, t_symbol_id, t_trading_status,
};

mod book;
mod thunks;

thread_local! {
    /// Set by [`guarded`] when a host-side thunk panics during the CURRENT dispatch, to the name of
    /// the call that panicked (`OrderBroker::place`), so the re-raise names it.
    /// `StrategyFileHost::on_bar` resets it before dispatching into the strategy file and reads it after —
    /// see `guarded`'s own doc for why swallowing the panic without this would be worse than not
    /// catching it at all.
    static POISONED: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Run `f`, catching any panic and returning `neutral` instead, so a panic inside a `t_*` thunk
/// (below) — an `extern "C"` frame CALLED BY STRATEGY FILE CODE — never unwinds across that C-ABI frame.
/// See this module's header (Critical 1) for why the design's own "the strategy file wraps catch_unwind"
/// rule does not already cover this direction.
///
/// `AssertUnwindSafe`: `&mut B` is not `UnwindSafe` by default (a panic mid-mutation could leave
/// the referent inconsistent), and this crate accepts that deliberately — a panicking `OrderBroker`
/// impl is a HOST-SIDE BUG, and the alternative (an uncaught unwind aborting the whole backtest
/// server) is strictly worse than a broker left in a possibly-inconsistent state whose CALLER is
/// about to be told, loudly, to stop trusting this dispatch (see [`POISONED`] below).
///
/// Latches [`POISONED`] rather than merely swallowing the panic: a thunk quietly returning `0.0`
/// for `equity` after a panic would read as a plausible, WRONG NUMBER with no signal anything was
/// skipped — silently wrong is worse than loudly failed. `StrategyFileHost::on_bar` reads the flag
/// once the strategy file's call returns and re-raises as a genuine Rust panic, which is safe to do
/// there: that frame is back on the host's own stack, no C-ABI boundary in the way.
///
/// ⚠ **Known limit of the poison design, recorded rather than fixed (round-2 review): the
/// re-panic in `on_bar` stops the CALLER trusting the REST of this dispatch, but it does not undo
/// side effects a strategy file already took on an EARLIER neutral value.** A strategy file whose `on_bar` reads
/// `equity()` (returns `0.0`, poisoned), sizes an order off that `0.0`, submits it, and THEN calls
/// `position()` (which also panics) will have already placed that order by the time `on_bar`
/// re-panics — the poison flag makes the DISPATCH untrustworthy in hindsight, it does not roll
/// back what the strategy file already did with the bad number. Track A's scope is "does not abort the
/// process"; "does not act on a bad number" would need the host to refuse `submit_*` calls once
/// poisoned, which is follow-up work, not built here.
///
/// ⚠ **The recovery path itself must not be able to escape this frame.** `eprintln!` panics if
/// stderr is closed — reporting the ORIGINAL panic must never itself become a SECOND, uncaught one
/// unwinding across the very `extern "C"` frame this function exists to protect. [`POISONED`] is
/// therefore set FIRST, unconditionally, and the message formatting + `eprintln!` run inside their
/// OWN nested `catch_unwind` — best-effort reporting, never load-bearing.
///
/// `call` names the seam verb the thunk forwards to (`OrderBroker::place`, `OrderBroker::equity`), so
/// both diagnostics say which call failed.
fn guarded<F: FnOnce() -> R, R>(call: &'static str, neutral: R, f: F) -> R {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(payload) => {
            POISONED.with(|p| p.set(Some(call)));
            // Best-effort: if even reporting the panic panics (a closed stderr), swallow that
            // too rather than let it unwind across this extern "C" frame in its place.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let msg = vike_utility::panic::payload_text(&*payload);
                eprintln!(
                    "vike-rust-strategy: the host-side `{call}` call panicked while a strategy file \
                     was calling back into the host: {msg}. Returning a neutral placeholder for \
                     this one call; the dispatch that triggered it is poisoned — see \
                     StrategyFileHost::on_bar."
                );
            }));
            neutral
        }
    }
}

/// The re-raise of a host-side panic a thunk caught while the file's `hook` was dispatching ([`POISONED`] named
/// the call, `failed`): cold and out of line, so a dispatch that comes back clean pays none of its words.
#[cold]
#[inline(never)]
fn poisoned(failed: &str, hook: &str) -> ! {
    panic!(
        "vike-rust-strategy: the host-side `{failed}` call panicked while this strategy file's {hook} was \
         dispatching (see the panic message printed above for the real cause)."
    );
}

/// The `BrokerVTableAbi` a strategy file calls back into for broker `B`: every thunk monomorphized for `B`, a
/// constant of the program ([`BrokerThunks::VTABLE`]), so asking for it costs nothing and nothing is cached, locked or
/// leaked. One per broker TYPE: lifetimes are erased before code is made, so `LiveBroker<'a>` has one for every `'a`.
///
/// An associated constant, never a `static` inside this function: a `static` in a generic function whose type does not
/// mention the parameter is ONE instance shared by every monomorphization (`BrokerVTableAbi`'s fields are type-erased
/// `extern "C" fn(*mut c_void, ..)` pointers, so its type never mentions `B`), and would hand every `B` the first
/// caller's thunks. An associated constant is evaluated per `B`; `broker_vtable_is_correct_per_distinct_broker_type`
/// holds it.
pub fn broker_vtable<B: OrderBroker>() -> &'static BrokerVTableAbi {
    <B as BrokerThunks>::VTABLE
}

/// [`broker_vtable`]'s constant, for every broker.
trait BrokerThunks {
    /// `'static`: a reference in a constant's value lives as long as the program.
    const VTABLE: &'static BrokerVTableAbi;
}

impl<B: OrderBroker> BrokerThunks for B {
    const VTABLE: &'static BrokerVTableAbi = &BrokerVTableAbi {
        position: t_position::<B>,
        price: t_price::<B>,
        equity: t_equity::<B>,
        index: t_index::<B>,
        now: t_now::<B>,
        bars: t_bars::<B>,
        quote_vwap: t_quote_vwap::<B>,
        depth_within_price: t_depth_within_price::<B>,
        contract_value: t_contract_value::<B>,
        instrument_grid: t_instrument_grid::<B>,
        input_bars: t_input_bars::<B>,
        closed_trades: t_closed_trades::<B>,
        input_whole: t_input_whole::<B>,
        perp_metrics: t_perp_metrics::<B>,
        history_only_grows: t_history_only_grows::<B>,
        place: t_place::<B>,
        place_exit_leg: t_place_exit_leg::<B>,
        place_at_close: t_place_at_close::<B>,
        place_close_from_fill: t_place_close_from_fill::<B>,
        rests_reduce_only_while_flat: t_rests_reduce_only_while_flat::<B>,
        place_group: t_place_group::<B>,
        modify: t_modify::<B>,
        cancel: t_cancel::<B>,
        deny: t_deny::<B>,
        publish_forecast: t_publish_forecast::<B>,
        average_price: t_avg_price::<B>,
        symbol_at: t_symbol_at::<B>,
        trading_status: t_trading_status::<B>,
        leverage_ceiling: t_leverage_ceiling::<B>,
        rebalance: t_rebalance::<B>,
        symbol_count: t_symbol_count::<B>,
        symbol_by_name: t_symbol_by_name::<B>,
        symbol_id: t_symbol_id::<B>,
        market_day: t_market_day::<B>,
        perp_metrics_of: t_perp_metrics_of::<B>,
    };
}

/// A loaded strategy file's exported dispatch symbols this file gives meaning to. `loader.rs` (Task 4)
/// is what NAMES and RESOLVES these via `dlsym`; this struct is defined here because
/// [`StrategyFileHost`] is what the pointers mean, and the loader only produces one.
///
/// ⚠ **It used to be deliberately NARROW — `create`/`destroy` plus `warmup`/`on_bar` — and it is
/// not any more.** At `ABI_VERSION` 3 it carries the WHOLE `vike_model::Strategy` seam except the
/// members named in [`UNWIRED_HOOKS`], so a strategy file receives what a compiled-in strategy
/// receives. The narrow version was safe only because of the build-time refusal that reads
/// [`UNWIRED_HOOKS`]; every hook moved from that list to [`WIRED_HOOKS`] is a refusal lifted. At
/// `ABI_VERSION` 8 the last four moved, so it carries the whole seam.
///
/// Field order mirrors the declaration order of `vike_model::Strategy`'s own methods, so a reader
/// comparing the two reads them in one pass.
#[derive(Clone, Copy, Debug)]
pub struct StrategyVTableAbi {
    /// The params as a borrowed TOML document, then the mount facts as a borrowed JSON document
    /// (`vike_model::params::MountFacts`, `ABI_VERSION` 9). Null when either does not parse, the
    /// entry panicked, or an order-language file was handed no symbol.
    pub create: extern "C" fn(*const u8, usize, *const u8, usize) -> *mut c_void,
    pub destroy: extern "C" fn(*mut c_void),
    pub warmup: extern "C" fn(*mut c_void) -> usize,
    /// `Strategy::inputs` (`ABI_VERSION` 6): the names as the JSON array text
    /// `guest::names_json` writes, lent by the strategy file until its next call or `destroy`;
    /// `None` when its own `catch_unwind` caught a panic, never read as "declares none".
    pub inputs: extern "C" fn(*mut c_void) -> OptionAbi<StrAbi>,
    /// `Strategy::symbols` (`ABI_VERSION` 8), lent as `inputs` is: the symbols the strategy file
    /// trades beside its own.
    pub symbols: extern "C" fn(*mut c_void) -> OptionAbi<StrAbi>,
    /// `Strategy::commission_stated` (`ABI_VERSION` 13), answered as `params` is: the inner `None` is the
    /// strategy stating none, the text the JSON of its `vike_model::CommissionSchedule` (`guest::commission_json`).
    pub commission_stated: extern "C" fn(*mut c_void) -> OptionAbi<OptionAbi<StrAbi>>,
    /// `Strategy::stated_slippage` (`ABI_VERSION` 13), answered as `commission_stated` is, the text the JSON of
    /// its `vike_model::ProfileEngineSlippage` (`guest::slippage_json`).
    pub stated_slippage: extern "C" fn(*mut c_void) -> OptionAbi<OptionAbi<StrAbi>>,
    /// `Strategy::hears_bar_steps` (`ABI_VERSION` 17), by value; `None` a caught panic, never read as "hears none".
    pub hears_bar_steps: extern "C" fn(*mut c_void) -> OptionAbi<bool>,
    /// `Strategy::hears_order_events` (`ABI_VERSION` 18, decision 0313), by value as `hears_bar_steps` is; `None` a
    /// caught panic, which the host reads as `true` (`StrategyFileHost`'s `hears_order_events` says why).
    pub hears_order_events: extern "C" fn(*mut c_void) -> OptionAbi<bool>,
    /// `Strategy::hears` (`ABI_VERSION` 23), the bits of its `vike_model::StrategyHears` by value; `None` a caught
    /// panic, which the host reads as every kind (`StrategyFileHost`'s `hears` says why).
    pub hears: extern "C" fn(*mut c_void) -> OptionAbi<u32>,
    pub on_start: extern "C" fn(*mut c_void, BrokerRef) -> StrategyFileStatusAbi,
    /// The host's own bar, lent for the call as the boundary's row (`ABI_VERSION` 14: `Bar` is `repr(C)`,
    /// laid out as `abi::LentBarAbi` under `abi::layout`).
    pub on_bar: extern "C" fn(*mut c_void, BrokerRef, *const LentBarAbi) -> StrategyFileStatusAbi,
    /// `Strategy::on_bar_step` (`ABI_VERSION` 17): the step lent for the call (`abi::BarStepAbi`, its bars the
    /// host's own, in place).
    pub on_bar_step:
        extern "C" fn(*mut c_void, BrokerRef, *const BarStepAbi) -> StrategyFileStatusAbi,
    /// The host's own quote, lent for the call as `on_bar`'s bar is (`ABI_VERSION` 15: `TickQuote` is
    /// `repr(C)` under `abi::layout`).
    pub on_tick_quote:
        extern "C" fn(*mut c_void, BrokerRef, *const LentTickQuoteAbi) -> StrategyFileStatusAbi,
    /// The host's own trade, lent for the call (`ABI_VERSION` 15, as `on_tick_quote`).
    pub on_tick_trade:
        extern "C" fn(*mut c_void, BrokerRef, *const LentTickTradeAbi) -> StrategyFileStatusAbi,
    pub on_l2_book: extern "C" fn(*mut c_void, BrokerRef, BookRef) -> StrategyFileStatusAbi,
    pub on_fill: extern "C" fn(*mut c_void, BrokerRef, *const FillAbi) -> StrategyFileStatusAbi,
    /// One of `abi`'s `FEED_STATUS_*` codes — see `abi::feed_status_code`.
    pub on_feed_status: extern "C" fn(*mut c_void, BrokerRef, u32) -> StrategyFileStatusAbi,
    /// `Strategy::on_trading_status` (`ABI_VERSION` 16): the status lent for the call as codes
    /// (`abi::TradingStatusAbi`); a code the file does not know answers `BadParams`.
    pub on_trading_status:
        extern "C" fn(*mut c_void, BrokerRef, *const TradingStatusAbi) -> StrategyFileStatusAbi,
    /// The host's own mark, lent for the call as `on_bar`'s bar is (`ABI_VERSION` 21: `TickMark` is `repr(C)`
    /// under `abi::layout`).
    pub on_tick_mark:
        extern "C" fn(*mut c_void, BrokerRef, *const LentTickMarkAbi) -> StrategyFileStatusAbi,
    /// `venue` is its `vike_model::Venue::code` (`ABI_VERSION` 21; its word's `(ptr, len)` before), carried as an
    /// ARGUMENT because no tick type carries a venue — `vike_model::Strategy::on_tick_quote_reference`'s own doc
    /// argues why; a code the file does not know answers `BadParams`. The quote is the host's own, lent as
    /// `on_tick_quote`'s is.
    pub on_tick_quote_reference:
        extern "C" fn(*mut c_void, BrokerRef, u8, *const LentTickQuoteAbi) -> StrategyFileStatusAbi,
    pub on_flow_toxicity:
        extern "C" fn(*mut c_void, BrokerRef, *const FlowToxicityAbi) -> StrategyFileStatusAbi,
    pub on_order_event:
        extern "C" fn(*mut c_void, BrokerRef, *const OrderEventAbi) -> StrategyFileStatusAbi,
    /// `Strategy::on_order_resized` (sdk-17, `ABI_VERSION` 23 unchanged): the order's id as its number, the size asked
    /// and the size sent, by value. Bound when exported (`crate::loader`'s `hears_no_resize`).
    pub on_order_resized:
        extern "C" fn(*mut c_void, BrokerRef, u64, f64, f64) -> StrategyFileStatusAbi,
    /// The params bag as a JSON document, borrowed `(ptr, len)` — `guest::strategy_params_from_json`
    /// carries the argument for JSON over TOML and over a flat mirror.
    pub on_strategy_params:
        extern "C" fn(*mut c_void, BrokerRef, *const u8, usize) -> StrategyFileStatusAbi,
    /// `Strategy::params` (`ABI_VERSION` 8): the outer `None` is a caught panic, the inner one the
    /// strategy publishing none, and the text the JSON of its `StrategyParams`, lent as `inputs` is.
    pub params: extern "C" fn(*mut c_void) -> OptionAbi<OptionAbi<StrAbi>>,
    pub on_stop: extern "C" fn(*mut c_void, BrokerRef) -> StrategyFileStatusAbi,
    /// `Strategy::save_state` (`ABI_VERSION` 8), answered as `params` is: the inner `None` is the
    /// strategy saving nothing, the bytes the state it saves (`vike_model::StrategyState`, msgpack with
    /// field names since `ABI_VERSION` 15), lent from the handle until its next call.
    pub save_state: extern "C" fn(*mut c_void) -> OptionAbi<OptionAbi<crate::abi::SliceAbi<u8>>>,
    /// `Strategy::load_state` (`ABI_VERSION` 8): the state's borrowed bytes (msgpack since 15); bytes that
    /// are not one msgpack value answer `BadParams` and restore nothing. Since 17 the answer carries the
    /// strategy's own refusal beside the status ([`LoadStateAbi`]), its text lent from the handle.
    pub load_state: extern "C" fn(*mut c_void, *const u8, usize) -> LoadStateAbi,
    /// The file's optional `refuse` export over a borrowed params document (`ABI_VERSION` 9), asked
    /// with no strategy created: the inner `None` is no refusal (or no `refuse` export), the text the
    /// refusal itself, lent from the file's per-thread buffer; the outer `None` a caught panic or a
    /// document that does not parse.
    pub refuse: extern "C" fn(*const u8, usize) -> OptionAbi<OptionAbi<StrAbi>>,
    /// The file's optional `echo` export over the params it was created with (`ABI_VERSION` 9): the
    /// inner `None` is a file with no `echo` export, the text the JSON `guest::echo_json` writes.
    pub echo: extern "C" fn(*mut c_void) -> OptionAbi<OptionAbi<StrAbi>>,
    /// The file's optional `vector` export over the host's bars and a borrowed params document (sdk-24,
    /// `ABI_VERSION` 23 unchanged), asked with no strategy created ([`vector`] is the call): `abi::VectorFn`'s
    /// answer. Bound when exported (`crate::loader`'s `no_vector`).
    pub vector: crate::abi::VectorFn,
}

/// A strategy file instance wearing [`Strategy<B>`] for EVERY broker `B` (this module's header): the broker a
/// dispatch is handed and the thunks it routes that broker's `ctx` through come from the SAME `B` of the SAME call
/// ([`broker_vtable`], a constant), so no host can route one broker's `ctx` through another's thunks. It was generic
/// over its broker until sdk-19, to resolve a registry's vtable once per host; a constant needs no resolving, and a
/// host typed by its broker could not be a strategy on `LiveBroker<'a>` for every `'a`.
///
/// RAII over the strategy file's own lifecycle: [`StrategyFileHost::new`] calls `create` once, [`Drop`]
/// calls `destroy` once — the caller never needs an explicit teardown call.
pub struct StrategyFileHost {
    vt: StrategyVTableAbi,
    handle: *mut c_void,
    /// Every dispatch that came back other than `Ok` (`StrategyFileHost::report`), the answer of
    /// `Strategy::failures`: counted HERE because the status is all that crosses (the file's own panic
    /// text goes to its stderr).
    failed: RefCell<StrategyFailures>,
    /// The file's answer to `Strategy::hears` (`ABI_VERSION` 23), asked once, at its first need: what
    /// [`StrategyFileHost::hears`] answers, and which hooks this host hands the file at all (a kind it left out is
    /// not dispatched, its book not flattened).
    hears: std::cell::Cell<Option<vike_model::StrategyHears>>,
}

impl StrategyFileHost {
    /// The file's `Strategy::hears`, asked once: a caught panic hears every kind (reported and counted as a failed
    /// dispatch), for hearing is the side on which nothing is lost, as with `hears_order_events`; a null handle hears
    /// every kind too (no hook of it runs anyway).
    fn heard(&self) -> vike_model::StrategyHears {
        if let Some(hears) = self.hears.get() {
            return hears;
        }
        let hears = if self.handle.is_null() {
            vike_model::StrategyHears::ALL
        } else {
            let answer = (self.vt.hears)(self.handle).get();
            if answer.is_none() {
                self.report("hears", StrategyFileStatusAbi::Panicked, || None);
            }
            answer.map_or(vike_model::StrategyHears::ALL, vike_model::StrategyHears::from_bits)
        };
        self.hears.set(Some(hears));
        hears
    }

    /// Whether the file hears `kind` ([`Self::heard`]): a hook of a kind it left out is not dispatched.
    fn hears_kind(&self, kind: vike_model::StrategyHears) -> bool {
        self.heard().any(kind)
    }

    /// `params_toml` crosses as `(ptr, len)` TOML text, never a `vike_model::params::Params` — no
    /// Rust type crosses this ABI by value (this module's header). The strategy file parses it back into
    /// `Params` on its own side.
    ///
    /// Does NOT refuse a null `create` result with a `Result` return: `create`/`destroy` are the
    /// ONE lifecycle pair this ABI gives no separate status channel for (unlike `on_bar`, which
    /// returns a real [`StrategyFileStatusAbi`]) — null is the only signal a failed creation has, and a
    /// fallible constructor a caller can `.unwrap()` without reading is no safer than what this
    /// does instead: carry the null handle, and have EVERY dispatch method check it before
    /// calling into the strategy file at all (`warmup`/`on_bar` below), reporting
    /// `StrategyFileStatusAbi::BadHandle` — the enum variant this ABI already declares for exactly this.
    ///
    /// `facts_json` is the mount's [`vike_model::params::MountFacts`] as JSON text (`ABI_VERSION` 9),
    /// crossed the same way; `"{}"` states none.
    pub fn new(vt: StrategyVTableAbi, params_toml: &str, facts_json: &str) -> Self {
        let handle = (vt.create)(
            params_toml.as_ptr(),
            params_toml.len(),
            facts_json.as_ptr(),
            facts_json.len(),
        );
        Self { vt, handle, failed: RefCell::default(), hears: std::cell::Cell::new(None) }
    }

    /// Whether `create` handed back a strategy: `false` when the params or the facts did not
    /// parse, the entry panicked, or an order-language file was handed no symbol. Every hook of such a host
    /// is a reported no-op, so a caller that can refuse a mount asks this first.
    pub fn created(&self) -> bool {
        !self.handle.is_null()
    }

    /// The file's effective-params line (its optional `echo` export, `ABI_VERSION` 9), as
    /// `(key, value)` pairs in the file's order; `None` for a file with no `echo` export.
    pub fn echo(&self) -> Option<Vec<(String, String)>> {
        let text = self.lent("echo", self.vt.echo)?.get()?.read();
        Some(serde_json::from_str(&text).unwrap_or_else(|e| {
            panic!(
                "strategy file ABI contract violated: the strategy file's `echo` is not a JSON \
                 list of [key, value] pairs: {e}"
            )
        }))
    }

    /// The ONE body every dispatch method below shares: refuse a null handle, arm the poison
    /// latch, hand the strategy file a `BrokerRef` built on THIS call's `&mut B`, then judge what came
    /// back.
    ///
    /// ⚠ **It is a shared helper because it was a shared BODY, and the widening from two hooks to
    /// fifteen is what made that matter.** Each of the four acts below is easy to leave out of one
    /// hook and impossible to notice afterwards: a missing `POISONED` reset makes a LATER hook
    /// inherit an earlier one's panic, a missing poison READ lets a neutral placeholder pass for
    /// an answer, and a missing status check drops a `Panicked` dispatch in silence. Fifteen
    /// hand-written copies would have been fifteen chances to omit one, and the omission reads as
    /// working code.
    ///
    /// `hook` is named in both diagnostics so a failure says WHICH seam method failed — with two
    /// hooks the message could hard-code `on_bar`; with fifteen a generic message would send a
    /// reader hunting.
    ///
    /// Sound for a broker that is not `'static` (`LiveBroker<'a>`): `ctx` is built from THIS call's `&mut B` and the
    /// file is called synchronously, so the thunks' `&mut B` (`broker_mut!`) is used only inside the call and no
    /// reference outlives it; the vtable is a constant.
    fn dispatch<B: OrderBroker>(
        &self,
        hook: &'static str,
        broker: &mut B,
        call: impl FnOnce(*mut c_void, BrokerRef) -> StrategyFileStatusAbi,
    ) {
        let status = if self.handle.is_null() {
            // Produce the REAL enum value rather than merely naming it in a message: a null
            // handle is exactly what `StrategyFileStatusAbi::BadHandle` models, so it is reported through
            // the same `status != StrategyFileStatusAbi::Ok` path below instead of a parallel one.
            StrategyFileStatusAbi::BadHandle
        } else {
            POISONED.with(|p| p.set(None));
            let r = BrokerRef { ctx: (broker as *mut B).cast(), vtable: broker_vtable::<B>() };
            let s = call(self.handle, r);
            // Read on EVERY call, an `Ok` one too: a thunk's caught panic answers the file a neutral value and
            // the file still answers `Ok`, so only the latch tells a clean dispatch from a poisoned one.
            if let Some(failed) = POISONED.with(Cell::get) {
                // Safe to raise a genuine panic HERE: this frame is back on the host's own stack,
                // with no C-ABI boundary between it and the panic site — unlike the thunks
                // `guarded` protects, propagating here does not abort the process. Correct to
                // raise one: continuing would let the CALLER (this method's own caller) believe
                // whatever neutral placeholder the panicking thunk returned was a real answer.
                poisoned(failed, hook);
            }
            s
        };
        // A clean answer costs this compare alone: the report, its words and its clock are out of the line.
        if status != StrategyFileStatusAbi::Ok {
            self.report(hook, status, || Some(broker.now()));
        }
    }

    /// Report a dispatch whose status is not `Ok`, and count it (`Strategy::failures`) at the
    /// strategy clock `at` answers (read only on a failure). Every `Strategy` hook but `load_state` returns
    /// `()` — there is no Result to propagate through the trait, so a non-Ok status is reported rather than
    /// silently dropped (`load_state` reports it too, and also answers it as a refusal).
    /// `eprintln!`, not `tracing` (which this crate takes only to carry a file's own events,
    /// [`host_log`]): a dispatch failure must reach an operator's eyes even in a root that installs
    /// no subscriber, and stderr is what the composition roots wrapping this call already capture.
    /// Cold and out of line: a hook's dispatch calls it only on a status that is not `Ok`.
    #[cold]
    #[inline(never)]
    fn report(&self, hook: &str, status: StrategyFileStatusAbi, at: impl FnOnce() -> Option<i64>) {
        let Some(why) = status_words(status) else { return };
        eprintln!(
            "vike-rust-strategy: strategy file {hook} returned {status:?} — this dispatch was \
             SKIPPED, so the strategy did not see the event. A Panicked status means the \
             strategy file's own catch_unwind caught a panic in user strategy code (\"a panic across \
             a C-ABI boundary is UB\" — the design doc); BadHandle means create() returned a \
             null handle; BadParams means the payload carried a code or a document this \
             strategy file could not decode."
        );
        self.failed.borrow_mut().record(at(), &format!("{hook} {why}"));
    }

    /// What a LENDING export answered (`inputs`, `symbols`, `params`, `save_state`): the strategy
    /// file keeps its text only until its next call, so the caller copies it at once. `None` for a
    /// null handle, which is never asked.
    ///
    /// ⚠ A caught panic PANICS here, on the host's own stack, and never reads as an empty answer:
    /// a run that loaded nothing for a strategy that reads an input, mounted none of the legs it
    /// trades or restarted with no state it saved would trade differently from the same source
    /// compiled in, with no signal, and a compiled-in hook that panics stops its run too.
    fn lent<T: Copy>(
        &self,
        hook: &str,
        export: extern "C" fn(*mut c_void) -> OptionAbi<T>,
    ) -> Option<T> {
        if self.handle.is_null() {
            eprintln!(
                "vike-rust-strategy: the strategy file's handle is null (StrategyFileStatusAbi::BadHandle \
                 — create() failed) — `{hook}` answers none rather than calling into it"
            );
            return None;
        }
        let Some(answer) = export(self.handle).get() else {
            panic!(
                "vike-rust-strategy: the strategy file's `{hook}` panicked (its own catch_unwind \
                 caught it), so what it answers is unknown and this run cannot go on without it"
            );
        };
        Some(answer)
    }
}

/// The host's log slot (`abi::LogFn`, `ABI_VERSION` 9): a strategy file's own `tracing` event,
/// re-emitted through THIS process's `tracing` under the target `strategy_file`, its module path in
/// the file as the `file` field. The loader hands it to every file it loads
/// (`loader::load`'s `vike_strategy_set_log`). Never unwinds into the file: a bad string is dropped.
pub extern "C" fn host_log(level: u32, target: StrAbi, message: StrAbi) {
    let _ = std::panic::catch_unwind(|| {
        let (file, message) = (target.read(), message.read());
        match level {
            1 => tracing::error!(target: "strategy_file", file = %file, "{message}"),
            2 => tracing::warn!(target: "strategy_file", file = %file, "{message}"),
            3 => tracing::info!(target: "strategy_file", file = %file, "{message}"),
            4 => tracing::debug!(target: "strategy_file", file = %file, "{message}"),
            _ => tracing::trace!(target: "strategy_file", file = %file, "{message}"),
        }
    });
}

/// The file's own refusal of `params_toml` (its optional `refuse` export, `ABI_VERSION` 9), asked
/// before any strategy is created: `None` when it has no `refuse` or refuses nothing. A caught panic,
/// or a document the file cannot parse, PANICS here, never reads as "no refusal" (a mount must not
/// open on params nobody checked).
pub fn refusal(vt: &StrategyVTableAbi, params_toml: &str) -> Option<String> {
    let Some(answer) = (vt.refuse)(params_toml.as_ptr(), params_toml.len()).get() else {
        panic!(
            "vike-rust-strategy: the strategy file's `refuse` panicked or could not parse the params \
             document, so whether it refuses them is unknown"
        );
    };
    answer.get().map(|text| text.read())
}

/// Why a file's `vector` export gave the host no signals ([`vector`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorError {
    /// The file's `vector` panicked, or the file could not parse the params document.
    Failed,
    /// The file's `vector` answered `given` signals for `bars` bars.
    Length {
        /// How many signals it answered.
        given: usize,
        /// How many bars it was lent.
        bars: usize,
    },
}

impl std::fmt::Display for VectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VectorError::Failed => f.write_str(
                "the strategy file's `vector` panicked (its own message is on stderr) or could not parse the \
                 params document, so it gave no signals",
            ),
            VectorError::Length { given, bars } => write!(
                f,
                "the strategy file's `vector` answered {given} signals for {bars} bars: it answers exactly one \
                 a bar, in the bars' order"
            ),
        }
    }
}

impl std::error::Error for VectorError {}

/// The file's signal for every one of `bars` at once under `params_toml` (its optional `vector` export, sdk-24),
/// asked with no strategy created: one `vike_tactics::signal::Signal::byte` a bar, in the bars' order, which the
/// caller reads back with `Signal::from_byte` (this crate names no signal). `Ok(None)` is a file with no `vector`:
/// one that states none, or one built from a template older than the export, which runs on the events as it did.
/// A caught panic, a params document the file cannot parse, and an answer that is not one signal a bar are each
/// refused in [`VectorError`]'s words, never read as signals.
pub fn vector(
    vt: &StrategyVTableAbi,
    bars: &[Bar],
    params_toml: &str,
) -> Result<Option<Vec<u8>>, VectorError> {
    let lent = LentBarAbi::lend_all(bars);
    let answer = (vt.vector)(lent, params_toml.as_ptr(), params_toml.len());
    let Some(signals) = answer.get().ok_or(VectorError::Failed)?.get() else {
        return Ok(None);
    };
    let signals = crate::abi::lent_bytes(signals).to_vec();
    if signals.len() != bars.len() {
        return Err(VectorError::Length { given: signals.len(), bars: bars.len() });
    }
    Ok(Some(signals))
}

/// Why a dispatch that answered `status` did not run the hook, in words; `None` for `Ok`.
fn status_words(status: StrategyFileStatusAbi) -> Option<&'static str> {
    match status {
        StrategyFileStatusAbi::Ok => None,
        StrategyFileStatusAbi::Panicked => Some("panicked (the file's own message is on stderr)"),
        StrategyFileStatusAbi::BadHandle => {
            Some("was not run: the file's create() made no strategy")
        }
        StrategyFileStatusAbi::BadParams => {
            Some("was not run: the file could not decode its input")
        }
    }
}

/// A lent JSON list of names (`inputs`, `symbols`), decoded; a null handle's is empty.
fn names_of(hook: &str, lent: Option<StrAbi>) -> Vec<String> {
    lent_list(hook, "a JSON list of names", lent, |text| serde_json::from_str(text).ok())
}

/// A lent JSON list (`inputs`, `symbols`), decoded by `decode`; a null handle's is empty. Text that
/// does not decode PANICS here, never reads as an empty list (a contract violation of the file's).
fn lent_list<T>(
    hook: &str,
    what: &str,
    lent: Option<StrAbi>,
    decode: impl FnOnce(&str) -> Option<Vec<T>>,
) -> Vec<T> {
    lent.map(|text| {
        let text = text.read();
        decode(&text).unwrap_or_else(|| {
            panic!(
                "strategy file ABI contract violated: the strategy file's `{hook}` are not {what}: {text}"
            )
        })
    })
    .unwrap_or_default()
}

impl Drop for StrategyFileHost {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            (self.vt.destroy)(self.handle);
        }
    }
}

// `StrategyFileHost` holds a raw `*mut c_void` a single strategy file instance owns exclusively; it is
// neither `Send` nor `Sync` by default (a raw pointer field opts both out), which is correct for
// Track A's backtest-only scope — nothing here claims the strategy file's own code is thread-safe.

impl<B: OrderBroker> Strategy<B> for StrategyFileHost {
    fn warmup(&self) -> usize {
        if self.handle.is_null() {
            eprintln!(
                "vike-rust-strategy: strategy file handle is null (StrategyFileStatusAbi::BadHandle — create() \
                 failed) — warmup defaults to 0 rather than calling into the strategy file"
            );
            return 0;
        }
        (self.vt.warmup)(self.handle)
    }

    /// Read once, before the run (the backtest loads only these). A failure panics (`StrategyFileHost::lent`).
    fn inputs(&self) -> Vec<String> {
        names_of("inputs", self.lent("inputs", self.vt.inputs))
    }

    /// Read once, before a live mount (it declares each as a leg). A failure panics
    /// (`StrategyFileHost::lent`).
    fn symbols(&self) -> Vec<String> {
        names_of("symbols", self.lent("symbols", self.vt.symbols))
    }

    /// Read once, before a backtest (charged where its profile states no commission), as `params` is read: a
    /// failure panics, and so does a document that is not a `CommissionSchedule`, never read as "states none".
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        let text = self.lent("commission_stated", self.vt.commission_stated)?.get()?.read();
        Some(serde_json::from_str(&text).unwrap_or_else(|e| {
            panic!(
                "strategy file ABI contract violated: the strategy file's `commission_stated` is not a \
                 CommissionSchedule document: {e}: {text}"
            )
        }))
    }

    /// Read once, before a backtest (charged where the run states no slippage), as `commission_stated` is.
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        let text = self.lent("stated_slippage", self.vt.stated_slippage)?.get()?.read();
        Some(serde_json::from_str(&text).unwrap_or_else(|e| {
            panic!(
                "strategy file ABI contract violated: the strategy file's `stated_slippage` is not a \
                 slippage table: {e}: {text}"
            )
        }))
    }

    /// Read once, before the run or the mount. A failure panics (`StrategyFileHost::lent`); a null handle hears none.
    fn hears_bar_steps(&self) -> bool {
        self.lent("hears_bar_steps", self.vt.hears_bar_steps).unwrap_or(false)
    }

    /// Read once, before the run or the mount (`ABI_VERSION` 18). ⚠ Unlike the other declarations, a caught panic
    /// does NOT stop the run: it reads `true`, the trait's default, reported and counted as a failed dispatch
    /// (`Strategy::failures`). Hearing is the side on which nothing is lost: a strategy that hears an event it
    /// did not ask for runs its `on_order_event` once more, one that misses a `Denied` or a `Canceled` would keep
    /// counting a dead order as working, live. A null handle hears too (no hook of it runs anyway).
    fn hears_order_events(&self) -> bool {
        if self.handle.is_null() {
            return true;
        }
        let answer = (self.vt.hears_order_events)(self.handle).get();
        if answer.is_none() {
            // A declaration runs before any event: there is no strategy clock to read.
            self.report("hears_order_events", StrategyFileStatusAbi::Panicked, || None);
        }
        answer.unwrap_or(true)
    }

    /// Read once (`ABI_VERSION` 23, [`Self::heard`]): a caught panic hears every kind, as `hears_order_events` reads one.
    /// This host also hands the file no hook of a kind it left out, so every engine honours the answer for a file.
    fn hears(&self) -> vike_model::StrategyHears {
        self.heard()
    }

    fn on_start(&mut self, broker: &mut B) {
        self.dispatch("on_start", broker, |h, r| (self.vt.on_start)(h, r));
    }

    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        self.dispatch("on_bar", broker, |h, r| (self.vt.on_bar)(h, r, LentBarAbi::lend(bar)));
    }

    /// The step lent for the call (`ABI_VERSION` 17): its bars the host's own, nothing copied.
    fn on_bar_step(&mut self, broker: &mut B, step: &vike_model::BarStep<'_>) {
        let c = BarStepAbi::lend(step);
        self.dispatch("on_bar_step", broker, |h, r| {
            (self.vt.on_bar_step)(h, r, &c as *const BarStepAbi)
        });
    }

    /// The host's own quote, lent for the call (`ABI_VERSION` 15): nothing is copied, as for `on_bar`.
    fn on_tick_quote(&mut self, broker: &mut B, q: &vike_marketdata::TickQuote) {
        if !self.hears_kind(vike_model::StrategyHears::QUOTES) {
            return;
        }
        self.dispatch("on_tick_quote", broker, |h, r| {
            (self.vt.on_tick_quote)(h, r, LentTickQuoteAbi::lend(q))
        });
    }

    /// The host's own trade, lent for the call (`ABI_VERSION` 15).
    fn on_tick_trade(&mut self, broker: &mut B, t: &vike_marketdata::TickTrade) {
        if !self.hears_kind(vike_model::StrategyHears::TRADES) {
            return;
        }
        self.dispatch("on_tick_trade", broker, |h, r| {
            (self.vt.on_tick_trade)(h, r, LentTickTradeAbi::lend(t))
        });
    }

    fn on_l2_book(&mut self, broker: &mut B, book: &vike_marketdata::L2Book) {
        // a file deaf to books is handed none, and its book is not flattened for it
        if !self.hears_kind(vike_model::StrategyHears::BOOKS) {
            return;
        }
        // Flattened ONCE per dispatch, here, and lent to the strategy file for exactly this call — see
        // `BookCursor`'s own doc for why the cursor's `ctx` is this and not the `&L2Book`.
        let cursor = BookCursor::of(book);
        let book_ref =
            BookRef { ctx: (&raw const cursor).cast::<c_void>().cast_mut(), vtable: &BOOK_VTABLE };
        self.dispatch("on_l2_book", broker, |h, r| (self.vt.on_l2_book)(h, r, book_ref));
    }

    fn on_fill(&mut self, broker: &mut B, fill: &vike_model::Fill) {
        if !self.hears_kind(vike_model::StrategyHears::FILLS) {
            return;
        }
        let c = FillAbi::of(fill);
        self.dispatch("on_fill", broker, |h, r| (self.vt.on_fill)(h, r, &c as *const FillAbi));
    }

    fn on_feed_status(&mut self, broker: &mut B, status: vike_model::FeedStatus) {
        let code = crate::abi::feed_status_code(status);
        self.dispatch("on_feed_status", broker, |h, r| (self.vt.on_feed_status)(h, r, code));
    }

    fn on_trading_status(&mut self, broker: &mut B, status: &vike_model::TradingStatus) {
        let c = TradingStatusAbi::of(status);
        self.dispatch("on_trading_status", broker, |h, r| {
            (self.vt.on_trading_status)(h, r, &c as *const TradingStatusAbi)
        });
    }

    /// The host's own mark, lent for the call (`ABI_VERSION` 21).
    fn on_tick_mark(&mut self, broker: &mut B, mark: &vike_model::TickMark) {
        if !self.hears_kind(vike_model::StrategyHears::MARKS) {
            return;
        }
        self.dispatch("on_tick_mark", broker, |h, r| {
            (self.vt.on_tick_mark)(h, r, LentTickMarkAbi::lend(mark))
        });
    }

    fn on_tick_quote_reference(
        &mut self,
        broker: &mut B,
        venue: vike_model::Venue,
        q: &vike_marketdata::TickQuote,
    ) {
        if !self.hears_kind(vike_model::StrategyHears::REFERENCE_QUOTES) {
            return;
        }
        self.dispatch("on_tick_quote_reference", broker, |h, r| {
            (self.vt.on_tick_quote_reference)(h, r, venue.code(), LentTickQuoteAbi::lend(q))
        });
    }

    fn on_flow_toxicity(&mut self, broker: &mut B, flow: vike_model::FlowToxicity) {
        if !self.hears_kind(vike_model::StrategyHears::FLOW) {
            return;
        }
        let c = FlowToxicityAbi::of(flow);
        self.dispatch("on_flow_toxicity", broker, |h, r| {
            (self.vt.on_flow_toxicity)(h, r, &c as *const FlowToxicityAbi)
        });
    }

    fn on_order_event(&mut self, broker: &mut B, event: &vike_model::OrderEvent) {
        use vike_model::StrategyHears as H;
        let kind = if event.kind.is_terminal() {
            H::ORDER_ENDS
        } else if event.kind.is_heard_with_ends() {
            // a modify our gate refused: heard with the ends too (`StrategyHears::ORDER_ENDS`), as the core hands it
            H::ORDER_ENDS.with(H::ORDER_UPDATES)
        } else {
            H::ORDER_UPDATES
        };
        if !self.hears_kind(kind) {
            return;
        }
        let error = order_event_error(&event.kind);
        // The error's rows live in `lent` until the dispatch returns (`ABI_VERSION` 21); none for most events.
        let lent = LentError::of(error.as_ref());
        let c = OrderEventAbi::of(event, &lent);
        self.dispatch("on_order_event", broker, |h, r| {
            (self.vt.on_order_event)(h, r, &c as *const OrderEventAbi)
        });
    }

    fn on_order_resized(
        &mut self,
        broker: &mut B,
        order: vike_model::OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.dispatch("on_order_resized", broker, |h, r| {
            (self.vt.on_order_resized)(h, r, order.get(), asked, sent)
        });
    }

    fn on_strategy_params(&mut self, broker: &mut B, params: &vike_model::StrategyParams) {
        // ⚠ A serialisation failure must NOT be silently skipped — that is exactly the
        // hook-arrived-empty shape this whole widening exists to end. `serde_json` cannot fail on
        // these types (no map with non-string keys, no NaN outside `f64`'s own allowance), but
        // "cannot fail" is a claim about today's `StrategyParams`, so the impossible branch
        // reports itself rather than returning.
        let json = match serde_json::to_string(params) {
            Ok(j) => j,
            Err(e) => {
                eprintln!(
                    "vike-rust-strategy: could not serialise StrategyParams for this strategy file's \
                     on_strategy_params: {e}. The update was NOT delivered — the strategy is still \
                     running its previous tunables. This is a defect in the params type, not in \
                     the operator's input."
                );
                return;
            }
        };
        self.dispatch("on_strategy_params", broker, |h, r| {
            (self.vt.on_strategy_params)(h, r, json.as_ptr(), json.len())
        });
    }

    /// The strategy's live params, read off the cold path. A failure panics (`StrategyFileHost::lent`),
    /// and so does a document that is not a `StrategyParams`, never read as "publishes none".
    fn params(&self) -> Option<vike_model::StrategyParams> {
        let text = self.lent("params", self.vt.params)?.get()?.read();
        Some(crate::guest::strategy_params_from_json(&text).unwrap_or_else(|| {
            panic!(
                "strategy file ABI contract violated: the strategy file's `params` are not a \
                 StrategyParams document: {text}"
            )
        }))
    }

    fn on_stop(&mut self, broker: &mut B) {
        self.dispatch("on_stop", broker, |h, r| (self.vt.on_stop)(h, r));
    }

    /// The state the strategy saves, as `params` is read (a failure panics, never "saves nothing"): the
    /// bytes the strategy file encoded (`ABI_VERSION` 15), copied once and never decoded here, so a
    /// sandboxed live mount sends its tradehub, and the sidecar keeps, exactly what the strategy wrote.
    fn save_state(&self) -> Option<vike_model::StrategyState> {
        let lent = self.lent("save_state", self.vt.save_state)?.get()?;
        Some(vike_model::StrategyState::from_bytes(crate::abi::lent_bytes(lent).to_vec()))
    }

    /// The state crosses as its bytes, and the file's answer comes back (`ABI_VERSION` 17): `Ok`, or the
    /// strategy's own refusal in its words (lent by the file, copied at once). A null handle or a status
    /// other than `Ok` is reported and counted as a skipped dispatch is, and answered as a refusal in those
    /// words, never as the strategy's. Either way the strategy runs from the state it was built with.
    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        let answer = if self.handle.is_null() {
            LoadStateAbi::status(StrategyFileStatusAbi::BadHandle)
        } else {
            let bytes = state.bytes();
            (self.vt.load_state)(self.handle, bytes.as_ptr(), bytes.len())
        };
        // A restore runs before any event: there is no strategy clock to read.
        self.report("load_state", answer.status, || None);
        let refused = match (status_words(answer.status), answer.refusal.get()) {
            (Some(why), _) => format!("the strategy file's load_state {why}"),
            (None, Some(text)) => text.read(),
            (None, None) => return Ok(()),
        };
        Err(vike_model::StrategyStateRefusal::new(refused))
    }

    /// Counted on this side of the boundary, never asked of the file ([`UNWIRED_HOOKS`]): every
    /// dispatch that came back other than `Ok`.
    fn failures(&self) -> StrategyFailures {
        self.failed.borrow().clone()
    }
}

/// The `Strategy` seam methods [`StrategyVTableAbi`] actually carries, so a strategy file genuinely receives
/// them.
///
/// ⚠ **Adding a field to [`StrategyVTableAbi`] means adding its name here.** Forgetting leaves
/// `build_strategy_file` refusing a hook that now works — loud and immediate, which is the correct
/// direction for this list to rot in.
pub const WIRED_HOOKS: &[&str] = &[
    "warmup",
    "inputs",
    "symbols",
    "commission_stated",
    "stated_slippage",
    "hears_bar_steps",
    "hears_order_events",
    "hears",
    "on_start",
    "on_bar",
    "on_bar_step",
    "on_tick_quote",
    "on_tick_trade",
    "on_l2_book",
    "on_fill",
    "on_feed_status",
    "on_trading_status",
    "on_tick_mark",
    "on_tick_quote_reference",
    "on_flow_toxicity",
    "on_order_event",
    "on_order_resized",
    "on_strategy_params",
    "params",
    "on_stop",
    "save_state",
    "load_state",
];

/// Every OTHER `vike_model::Strategy` method: declared by the trait, overridable by a user
/// strategy, and NOT carried by [`StrategyVTableAbi`] — so an override of one is dead code under the
/// strategy file mechanism and live code when the file is compiled in-process.
///
/// `vike_strategy_builder::render::build_strategy_file` refuses a source that overrides one of these,
/// which is the only signal that exists.
///
/// ⚠ **Held complete against the real trait** by
/// `crates/vike-rust-strategy/tests/hook_roster.rs`, which reads
/// `crates/vike-model/src/strategy/mod.rs` and fails if the trait grows a method neither list
/// names — otherwise a new hook would join the silent set the day it was declared, which is the
/// failure this whole pair exists to end.
///
/// ⚠ **`failures` alone, and on purpose: it is the HOST's answer, never the file's.** The list was
/// sixteen, went to three at 3 (`params`, `save_state`, `load_state`: two RETURN owned data, which
/// seemed to need an ownership contract for text freed across the `.so` boundary, and the third is
/// their pair), gained `inputs` at decision 0271 and lost it at 6, and gained `symbols` with live
/// multi-symbol mounts (step 12), refused while the order slots could not name a leg. At 8 all four
/// were wired the way `inputs` was at 6, and the list stood empty, kept as the place a FUTURE hook
/// goes until its export exists. `failures` (what a strategy's hooks failed with, a backtest
/// report's) is counted by [`StrategyFileHost`] itself over the statuses its dispatches return, so no
/// export carries it and a file's own override would only lie: the builder refuses one.
pub const UNWIRED_HOOKS: &[&str] = &["failures"];

#[path = "host_tests.rs"]
#[cfg(test)]
mod host_tests;
