//! Every STRUCT a typed record carries, as a ROW (journal format 39, decision 0316): its fields in declaration order
//! as of the first typed format, each through the codec the spec's table gives it (`crate::codec::fields`).
//!
//! ⚠ The order of a type's fields below IS its positions. A field added later goes at the END of its list, wherever
//! the Rust struct declares it, and a removed one keeps its place, written absent forever. Every list destructures
//! its type with no `..`, so a new field does not compile until it has a position.

use compact_str::CompactString;
use vike_errors::{ErrorCode, NestedError};
use vike_execution::emulated::iceberg::OrderEmulationIcebergState;
use vike_execution::engine_snapshot::{EngineSnapshotCoin, EngineSnapshotFx, EngineSnapshotFxRate};
use vike_execution::rebalance::{RebalanceChild, RebalanceLaw, RebalanceOrder};
use vike_execution::recon::{ReconcileBalanceTolerance, ReconcilePolicy};
use vike_execution::{
    EmulatedStep, EngineSnapshot, EngineSnapshotAccount, FundingClock, GatewayEvent, MarginUpdate,
    ParamsUpdate, PositionEntry, RebalanceChildRef, RebalanceStep, ReconcileReports, RoutedOrder,
    SymbolAdmission,
};
use vike_marketdata::Symbol;
use vike_model::RefusalOrderDenial;
use vike_model::events::{
    AccountState, CancelCause, CommissionCorrectionEvent, FillEvent, FundingEvent, OrderAccepted,
    OrderCancelRejected, OrderCanceled, OrderDenied, OrderExpired, OrderFilled, OrderLiquidated,
    OrderModified, OrderModifyRejected, OrderPartiallyFilled, OrderRejected, OrderResized,
    OrderSubmitted, OrderTriggered, PositionChanged, PositionClosed, PositionLiquidated,
    PositionOpened, RejectCause,
};
use vike_model::orders::{
    ExecutionReport, ExecutionReportCommissionCorrection, ExecutionReportFill, ExecutionReportOrder,
};
use vike_model::{
    AccountVenuePosition, ConditionalAdjust, ConditionalIntent, ConditionalKindTerms,
    ContractValue, EventRingCursor, ExerciseSpec, FillReport, OrderAttributes, OrderBracket,
    OrderComboLeg, OrderList, OrderListLeg, OrderPeg, OrderRecord, OrderRelease, OrderReleasePrice,
    OrderRequest, OrderStatusReport, OrderStopAdjust, PositionStatusReport, PriceCollar,
    RebalanceLeg, RebalanceOptions, RebalanceRequest, RiskLimits, SymbolGrid, SymbolRows,
    TradeClosedOpenLot, TradeClosedRow,
};

use super::fields::{
    A, AssetStated, B, Blob, Bx, C2, C4, F, F2, Get, H8, Hex32, I, JournalCodec, List, M, Map, N,
    O, Opt, OptRef, Pair, Put, R, S, Stem, T, Tup3, Tup4, Txt, Ty, U, V, X,
};
use super::tables::{Cause, Lenient};
use super::wire::{CodecError, CodecResult, Dec, Enc};
use crate::record::{
    JournalDeniedRepeat, JournalOrderTakeClose, JournalPositionSnapshotAccount,
    JournalSnapshotBarClock, JournalSnapshotClosedTrades, JournalSnapshotContingency,
    JournalSnapshotMountAttribution, JournalSnapshotOrderEmulationArm, JournalSnapshotOrderModify,
    JournalStrategyFile, OrderEmulationRecord, OrderHeldRelease, PortfolioSample,
    PortfolioSampleVenue,
};

/// `Type { field: Codec, .. }`: the type's row, its fields in this order.
macro_rules! rows {
    ($($ty:ident { $($field:ident: $codec:ty),* $(,)? })*) => {$(
        impl JournalCodec for $ty {
            fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
                let $ty { $($field),* } = self;
                let mut row = w.begin_row(0usize $(+ { let _ = stringify!($field); 1usize })*);
                $(row.put::<$codec, _>(w, $field)?;)*
                w.end_row(row);
                Ok(())
            }
            fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
                let mut row = r.begin_row()?;
                $(let $field = row.get::<$codec, _>(r)?;)*
                row.end(r)?;
                Ok($ty { $($field),* })
            }
        }
    )*};
}

rows! {
    OrderRequest {
        order_client_id: O, venue: V, symbol: S, side: I, qty: F, order_type: Ty, price: Opt<F>,
        trigger_price: Opt<F>, reduce_only: B, time_in_force: Ty, gtd_expiry: Opt<I>, timestamp: I,
        parent_order_id: Opt<O>, linked_order_ids: List<O>, order_list_id: Opt<O>, contingency_type: Opt<Ty>,
        weight: F, stop: Opt<F>, trail: Opt<F>, extreme: Opt<F>, on_close: B, combo_legs: List<Ty>,
        margin_mode: Opt<Ty>, trigger_by: Opt<Ty>, account: Opt<A>, data_delay: Opt<Ty>,
        display_quantity: Opt<F>, release: Opt<Ty>, limit_offset: Opt<F>, peg: Opt<Ty>, attributes: Opt<Ty>,
        trail_percent: Opt<F>, adjust: Opt<Ty>,
    }
    OrderAttributes { all_or_none: B, sweep_to_fill: B, discretionary_amount: Opt<F> }
    OrderStopAdjust { at: F, to: Ty }
    OrderPeg { anchor: Ty, offset: F }
    OrderComboLeg { symbol: S, ratio: I, limit: Opt<F> }
    OrderBracket {
        venue: V, symbol: S, side: I, qty: F, entry_price: Opt<F>, stop_loss: F, take_profit: F,
        account: Opt<A>, order_client_id: Opt<Stem>,
    }
    OrderListLeg {
        side: I, qty: F, order_type: Ty, price: Opt<F>, trigger_price: Opt<F>, trail: Opt<F>, reduce_only: B,
        time_in_force: Ty, parent: Opt<U>, contingency: Opt<Ty>, linked: List<U>, order_client_id: Opt<O>,
    }
    OrderList { venue: V, symbol: S, legs: List<Ty>, account: Opt<A> }
    ExerciseSpec { venue: V, symbol: S, qty: F, account: Opt<A> }
    OrderRelease { at: I, price: Opt<Ty> }
    OrderReleasePrice { symbol: S, level: F, side: Ty, venue: Opt<V> }
    RebalanceRequest { label: Txt, legs: List<Ty>, options: Ty, id: Opt<U> }
    RebalanceLeg { leg: S, weight: F }
    RebalanceOptions { buffer: Opt<F>, min_order: F }
    ConditionalIntent {
        venue: V, symbol: S, side: I, qty: F, price: Opt<F>, trail: Opt<F>, trigger_by: Opt<Ty>,
        kind_terms: Opt<Bx<Ty>>, account: Opt<A>,
    }
    ConditionalKindTerms {
        kind: Ty, price: Opt<F>, trail: Opt<F>, extreme: Opt<F>, limit: Opt<F>, limit_offset: Opt<F>,
        activation: Opt<F>, trail_percent: Opt<F>, adjust: Opt<Ty>,
    }
    ConditionalAdjust { price: Opt<F>, limit: Opt<F>, at: F, to: Ty }
    PriceCollar { percent: F, abs_floor: F }
    ContractValue { kind: Ty, per_unit: F }
    OrderRecord {
        request: Ty, status: Ty, venue_order_id: Opt<Txt>, filled_qty: F, average_fill_price: F,
        created_ms: Opt<I>, deferred_events: List<Ty>, replaces: Opt<O>, lifetime_unknown: B,
        combo_leg_fills: List<F2>,
    }
    ExecutionReportOrder {
        side: I, qty: F, order_type: Ty, status: Ty, price: Opt<F>, trigger_price: Opt<F>, filled_qty: F,
        average_fill_price: F,
    }
    // `ExecutionReportFill` is written out by hand below, for the booked rate it states only when stamped
    ExecutionReportCommissionCorrection { corrects_trade_id: T, commission: F, commission_asset: AssetStated, price: F }
    EventRingCursor { gateway_epoch: H8, sequence: U, timestamp_ms: I }
    AccountVenuePosition { venue: V, symbol: S, position_side: Ty, size: F, average_price: F }
    TradeClosedRow {
        symbol: S, tag: Txt, side: I, entry_timestamp: I, entry_bar: U, entry_price: F, exit_timestamp: I,
        exit_bar: U, exit_price: F, qty: F, pnl: F, commission: F, net: F,
    }
    TradeClosedOpenLot {
        symbol: S, tag: Txt, side: I, entry_timestamp: I, entry_bar: U, price: F, qty: F, commission_per_unit: F,
        value: Ty,
    }
    OrderStatusReport {
        venue: V, symbol: S, venue_order_id: Txt, order_client_id: Opt<O>, side: I, order_type: Ty, qty: F,
        filled_qty: F, average_price: F, status: Ty, timestamp: I, price: Opt<F>, trigger_price: Opt<F>,
        trail: Opt<F>, trail_percent: Opt<F>,
    }
    FillReport {
        venue: V, symbol: S, trade_id: T, venue_order_id: Txt, order_client_id: Opt<O>, side: I, last_qty: F,
        last_price: F, commission: F, commission_asset: AssetStated, liquidity_side: Ty, timestamp: I,
    }
    PositionStatusReport {
        venue: V, symbol: S, position_side: Ty, qty: F, average_price: F, timestamp: I, margin_mode: Ty,
        isolated_margin: Opt<F>, delta: Opt<F>,
        // position 9: the share of a `Cash` holding the venue takes as collateral, absent while unstated (no earlier
        // record writes it; a build before it skips the position)
        collateral_rate: Opt<F>,
    }

    // ---- the venue events (`vike_model::events`): one per order or account event ----
    FillEvent {
        trade_id: T, order_client_id: O, venue: V, symbol: S, side: I, last_qty: F, last_price: F, commission: F,
        commission_asset: AssetStated, liquidity_side: Ty, timestamp: I, mark_price: Opt<F>, position_side: Ty,
    }
    OrderSubmitted { order_client_id: O, timestamp: I }
    OrderAccepted { order_client_id: O, venue_order_id: Opt<Txt>, timestamp: I }
    // the refusal rows (`OrderRejected`, `OrderCancelRejected`, `OrderModifyRejected`, `OrderDenied`) are written out
    // by hand below, for the word positions they keep retired (SPEC_NO_TEXT §5, format 42)
    OrderTriggered { order_client_id: O, timestamp: I }
    OrderPartiallyFilled { order_client_id: O, fill: Ty, timestamp: I }
    OrderFilled { order_client_id: O, fill: Ty, timestamp: I }
    OrderExpired { order_client_id: O, timestamp: I }
    OrderLiquidated { order_client_id: O, liquidation_price: F, timestamp: I }
    OrderModified {
        order_client_id: O, venue_order_id: Opt<Txt>, new_qty: Opt<F>, new_price: Opt<F>,
        new_trigger_price: Opt<F>, timestamp: I,
    }
    PositionOpened {
        venue: V, symbol: S, position_side: Ty, qty: F, average_price: F, timestamp: I, mark_price: Opt<F>,
    }
    PositionChanged {
        venue: V, symbol: S, position_side: Ty, qty: F, average_price: F, realized_pnl: F, timestamp: I,
        mark_price: Opt<F>,
    }
    PositionClosed { venue: V, symbol: S, position_side: Ty, realized_pnl: F, timestamp: I }
    AccountState { venue: V, balances: List<Pair<X, F>>, timestamp: I, route_key: Opt<R> }
    FundingEvent {
        venue: V, symbol: S, position_side: Ty, funding_rate: F, amount: F, mark_price: Opt<F>, timestamp: I,
        route_key: Opt<R>, currency: AssetStated,
    }
    CommissionCorrectionEvent {
        trade_id: T, order_client_id: O, venue: V, symbol: S, last_price: F, extra_commission: F,
        commission_asset: AssetStated, timestamp: I,
    }
    // no producer journals one (`vike_model::events::OrderResized`'s doc): the row exists so the event codec stays total
    OrderResized { order_client_id: O, asked: F, sent: F, timestamp: I }
    PositionLiquidated {
        venue: V, symbol: S, position_side: Ty, qty: F, liquidation_price: F, fee: F, timestamp: I,
        // `None` is absent, as the empty text it replaced was: the same bytes (SPEC_B B10)
        trade_id: Opt<T>, route_key: Opt<R>, fee_currency: AssetStated,
    }

    // ---- the execution plane (`vike_execution`) ----
    RoutedOrder { route_key: R, intent: Ty }
    EmulatedStep { parent: O, mount_id: Opt<M>, verb: Ty }
    RebalanceStep { mount_id: M, label: Txt, verb: Ty, id: Opt<U> }
    RebalanceChildRef { label: Txt, reduce_only: B, order_client_id: O, id: Opt<U> }
    ParamsUpdate { venue: V, symbol: S, interval: N, mount_id: Opt<M>, params: Blob }
    MarginUpdate { venue: V, symbol: S, initial_margin_requirement: F }
    SymbolAdmission {
        route_key: R, symbol: S, grid: Ty, contract_value: Opt<Ty>, initial_mark: Opt<F>, initial_mark_ms: Opt<I>,
        quote_currency: Opt<X>, quote_rate: Opt<F>, rate_as_of_ms: Opt<I>, initial_margin_requirement: Opt<F>,
        release: B, margin_mode: Opt<Ty>,
    }
    ReconcileReports {
        venue: V, since: I, orders: List<Ty>, fills: List<Ty>, positions: List<Ty>, policy: Ty, balance: Opt<F>,
        generate_missing_orders: B, reconcile_balance: B, balance_tol: Ty, route_key: Opt<R>,
        admitted_symbols: Opt<List<S>>, lists_trigger_orders: B, fetch_started_ms: Opt<I>, balance_failed: B,
        balance_read_ms: Opt<I>,
    }
    ReconcilePolicy {
        default: Ty, per_kind: Map<Ty, Ty>, hold_external_instances: B, local_instance_origin: Opt<N>,
        adopt_balance_increase: B, order_terms: Opt<Ty>,
    }
    ReconcileBalanceTolerance { abs_floor: F, rel_frac: F }
    EngineSnapshotAccount {
        venue: V, mult: List<Pair<S, F>>, inverse: List<Pair<S, F>>, fx: Opt<Ty>,
        admitted_margin_modes: List<Pair<S, Ty>>, mult_default: F, balance_mode: Ty,
        positions: List<Pair<Tup3<V, S, Ty>, Ty>>, realized_pnl: F, closed_pnls: List<F>, balance: F,
        balances_by_asset: AssetRows, marks: List<Pair<Pair<V, S>, F>>, funding_paid: F, commissions_paid: F,
        commissions_by_asset: AssetRows, commission_corrected: List<Tup4<T, F, X, F>>, coin: Opt<Ty>,
        // position 18: what the venue balance paid for, absent while 0.0 (no earlier record writes it)
        paid_at_balance_sync: F,
        // position 19: what the venue holds less of a paid long than the book, absent while empty (likewise)
        paid_shortfall: List<Pair<S, F>>,
        // position 20: the collateral rate the venue last stated per held coin, absent while empty (likewise)
        collateral_rates: List<Pair<S, F>>,
    }
    EngineSnapshotCoin {
        symbol: S, balance_mode: Ty, balance: F, realized_pnl: F, closed_pnls: List<F>, funding_paid: F,
        commissions_paid: F, last_price: F,
    }
    EngineSnapshotFx { account_currency: X, symbols: List<Pair<S, X>>, rates: List<Ty> }
    EngineSnapshotFxRate { currency: X, rate: F, as_of_ms: I, pending: Opt<F>, pending_as_of_ms: Opt<I> }
    // `PositionEntry` is written out by hand below, for the lot the serde skips

    // ---- this crate's own rows (`crate::record`); `JournalDeniedRepeat`'s (G6), `JournalPositionSnapshotAccount`'s
    // (format 44), `JournalSnapshotOrderEmulation`'s and `JournalSnapshotRebalance`'s (`crate::codec::laws`) are
    // written out by hand ----
    JournalStrategyFile { path: Txt, sha256: Hex32, sdk: Opt<U> }
    JournalSnapshotClosedTrades { mount_id: M, archived: U, rows: List<Ty>, lots: List<Ty>, bar_clock: Opt<Ty> }
    // position 3 (the owner's «да», 2026-12-02): a trade-count mount's last bar width, absent on a time mount
    JournalSnapshotBarClock { timestamp: I, index: U, bar_ms: I, last_bar_width_ms: Opt<I> }
    JournalSnapshotOrderEmulationArm { arm_id: O, terms: Ty, route_key: Opt<R>, mount_id: Opt<M> }
    JournalSnapshotContingency {
        order_client_id: O, parent: Opt<O>, linked: List<O>, active: B, held_request: Opt<Ty>,
        contingency_type: Opt<Ty>,
    }
    OrderHeldRelease { route_key: R, request: Ty }
    JournalSnapshotOrderModify {
        route_key: R, mount_id: Opt<M>, root: O, old: O, request: Ty, since_ms: I, filled_at_plan: F,
    }
    // `unmounted`, the operator's stop of the mount, and `parked`, a stopped strategy's parked own row (trailing
    // positions, no format step: a build before them skips them)
    JournalSnapshotMountAttribution {
        mount_id: M, size: F, average_price: F, realized_pnl: F, commissions_paid: F, latched: B, loss_base: F,
        stopped: B, venue: Opt<V>, symbol: Opt<S>, account: Opt<A>, order_client_id_code: Opt<C4>,
        strategy_file: Opt<Ty>, unmounted: B, parked: B,
    }
    OrderEmulationRecord {
        venue: V, symbol: S, side: I, qty: F, price: Opt<F>, trail: Opt<F>, extreme: Opt<F>, trigger_by: Opt<Ty>,
        reduce_only: B, kind_terms: Opt<Ty>, order_client_id: Opt<O>,
    }
    PortfolioSample { timestamp: I, venues: List<Ty>, positions: List<Ty> }
    PortfolioSampleVenue { venue: V, equity: F, balance: F, realized_pnl: F }
    // format 48 (D6): a flatten's take; `owner`, the latched mount whose close it is; `kept_stops`, the stops' part of
    // `kept`; `watched`, the old orders of the moves it kept and watches, each with its replacement (a trailing
    // position, no format step: a build before it skips it)
    JournalOrderTakeClose {
        venue: V, symbol: S, side: I, route_key: R, order: Opt<O>, after: F, kept: F, venue_orders: List<O>,
        cuts: List<Pair<O, F>>, parked: List<O>, arms: List<Ty>, ended: List<O>, owner: Opt<M>, kept_stops: F,
        watched: List<Pair<O, O>>,
    }

    // ---- a law's saved state (journal format 44, `crate::codec::laws`); the slot, the enums and the chaser's state
    // (its retired words position, format 46) are written by hand there ----
    OrderEmulationIcebergState { slot: Ty, start_position: Opt<F>, heard: F, stopped: Opt<Ty> }
    RebalanceLaw {
        request: Ty, phase: Ty, waiting: List<U>, children: List<Ty>, wanted: List<Ty>, at_plan: List<Pair<S, F>>,
        at_release: List<Pair<S, F>>, notes: List<Txt>, restarted: B,
    }
    RebalanceChild { leg: S, label: Txt, side: I, qty: F, reduce_only: B, id: Opt<U> }
    RebalanceOrder { leg: S, side: I, quantity: F }
}

// ---- the words a record no longer carries (SPEC_NO_TEXT §5, the 4c step; format 42's floor) -------------------------
//
// A refusal row (`OrderDenied`, `OrderModifyRejected`, `OrderCancelRejected`, `OrderRejected`, `OrderCanceled`,
// `JournalDeniedRepeat`, `ExecutionReport`) carries its `error` (and a cancel its `cause`), never words: the events lost
// their `reason`, `refusal_id` and `post_only_would_cross`, and their positions keep their places, written ABSENT for
// ever ([`RETIRED_WORDS`], [`RETIRED_ID`], [`RETIRED_FLAG`]). A segment written before format 42 may hold words there:
// the boot refuses it (`crate::format::MIN_READABLE_VERSION`), and an offline read skips them (the owner's Q1: no
// record keeps an older one's words). No fold read either field, and an engine snapshot's deferred events are not
// hashed, so `state_hash` does not move.

/// A retired `reason` position, written absent.
const RETIRED_WORDS: &str = "";
/// A retired `refusal_id` position, written absent.
const RETIRED_ID: Option<&str> = None;
/// A retired `post_only_would_cross` position, written absent.
const RETIRED_FLAG: bool = false;

/// A denial's `error` as its row journals it (the owner's Q6, plain-denial elision): absent when it is the denial's
/// own code (`vike_execution::RefusalExecutionRisk::code`'s plain lane), which [`denial_error_read`] rebuilds.
fn denial_error_written(
    denial: &Option<RefusalOrderDenial>,
    error: &Option<NestedError>,
) -> Option<ErrorCode> {
    error.map(NestedError::written).filter(|e| denial.is_none_or(|d| *e != d.error_code()))
}

/// A denial row's `error` read back: the one written, else, for a row that states a denial, the denial's own code,
/// rebuilt with vike-model alone (what an elided plain denial's row holds; a denial written with no error reads it too).
fn denial_error_read(
    denial: &Option<RefusalOrderDenial>,
    error: Option<NestedError>,
) -> Option<NestedError> {
    error.or_else(|| denial.as_ref().map(|d| NestedError::new(d.error_code())))
}

/// [`OrderRejected`]'s row (G4): `[0 oci, 1 reason, 2 ts, 3 cause, 4 refusal_id, 5 error]`, 1 and 4 retired.
impl JournalCodec for OrderRejected {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let OrderRejected { order_client_id, timestamp, cause, error } = self;
        super::wire::put_row!(w;
            O => order_client_id, Txt => RETIRED_WORDS, I => timestamp, Lenient<RejectCause> => cause,
            OptRef<N> => &RETIRED_ID, Opt<Ty> => error,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (order_client_id, _, timestamp, cause, _, error): (
            _,
            CompactString,
            _,
            _,
            Option<CompactString>,
            _,
        ) = super::wire::get_row!(r; O, Txt, I, Lenient<RejectCause>, Opt<N>, Opt<Ty>);
        Ok(OrderRejected { order_client_id, timestamp, cause, error })
    }
}

/// [`OrderCancelRejected`]'s row (G3): `[0 oci, 1 reason, 2 ts, 3 refusal_id, 4 error]`, 1 and 3 retired.
impl JournalCodec for OrderCancelRejected {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let OrderCancelRejected { order_client_id, timestamp, error } = self;
        super::wire::put_row!(w;
            O => order_client_id, Txt => RETIRED_WORDS, I => timestamp, OptRef<N> => &RETIRED_ID,
            Opt<Ty> => error,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (order_client_id, _, timestamp, _, error): (
            _,
            CompactString,
            _,
            Option<CompactString>,
            _,
        ) = super::wire::get_row!(r; O, Txt, I, Opt<N>, Opt<Ty>);
        Ok(OrderCancelRejected { order_client_id, timestamp, error })
    }
}

/// [`OrderModifyRejected`]'s row (G2): `[0 oci, 1 reason, 2 ts, 3 refusal_id, 4 denial, 5 error]`, 1 and 3 retired,
/// and 5 absent when it is 4's own code (Q6).
impl JournalCodec for OrderModifyRejected {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let OrderModifyRejected { order_client_id, timestamp, denial, error } = self;
        super::wire::put_row!(w;
            O => order_client_id, Txt => RETIRED_WORDS, I => timestamp, OptRef<N> => &RETIRED_ID,
            Lenient<RefusalOrderDenial> => denial, Opt<Ty> => &denial_error_written(denial, error),
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (order_client_id, _, timestamp, _, denial, error): (
            _,
            CompactString,
            _,
            Option<CompactString>,
            _,
            _,
        ) = super::wire::get_row!(r; O, Txt, I, Opt<N>, Lenient<RefusalOrderDenial>, Opt<Ty>);
        let error = denial_error_read(&denial, error);
        Ok(OrderModifyRejected { order_client_id, timestamp, denial, error })
    }
}

/// [`OrderDenied`]'s row (G1): `[0 oci, 1 reason, 2 ts, 3 refusal_id, 4 denial, 5 error]`, as
/// [`OrderModifyRejected`]'s.
impl JournalCodec for OrderDenied {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let OrderDenied { order_client_id, timestamp, denial, error } = self;
        super::wire::put_row!(w;
            O => order_client_id, Txt => RETIRED_WORDS, I => timestamp, OptRef<N> => &RETIRED_ID,
            Lenient<RefusalOrderDenial> => denial, Opt<Ty> => &denial_error_written(denial, error),
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (order_client_id, _, timestamp, _, denial, error): (
            _,
            CompactString,
            _,
            Option<CompactString>,
            _,
            _,
        ) = super::wire::get_row!(r; O, Txt, I, Opt<N>, Lenient<RefusalOrderDenial>, Opt<Ty>);
        let error = denial_error_read(&denial, error);
        Ok(OrderDenied { order_client_id, timestamp, denial, error })
    }
}

/// [`JournalDeniedRepeat`]'s row (G6): `error` is position 12 (decision 0319, the owner's approval of 2026-12-10), and
/// `refusal_id` (4) and `reason` (5) are retired.
impl JournalCodec for JournalDeniedRepeat {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let JournalDeniedRepeat {
            mount_id,
            venue,
            symbol,
            side,
            count,
            first_ms,
            last_ms,
            order_client_id_session,
            reserved_from,
            reserved_to,
            error,
        } = self;
        super::wire::put_row!(w;
            M => mount_id, V => venue, S => symbol, I => side, OptRef<N> => &RETIRED_ID, Txt => RETIRED_WORDS,
            U => count, I => first_ms, I => last_ms, N => order_client_id_session, U => reserved_from,
            U => reserved_to, Opt<Ty> => error,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (
            mount_id,
            venue,
            symbol,
            side,
            _,
            _,
            count,
            first_ms,
            last_ms,
            order_client_id_session,
            reserved_from,
            reserved_to,
            error,
        ): (_, _, _, _, Option<String>, String, _, _, _, _, _, _, _) =
            super::wire::get_row!(r; M, V, S, I, Opt<N>, Txt, U, I, I, N, U, U, Opt<Ty>);
        Ok(JournalDeniedRepeat {
            mount_id,
            venue,
            symbol,
            side,
            count,
            first_ms,
            last_ms,
            order_client_id_session,
            reserved_from,
            reserved_to,
            error,
        })
    }
}

/// What position 3 of a [`JournalPositionSnapshotAccount`]'s row holds beside a cause (format 44): a build before the
/// step skips position 4 and reads these words as why the account is unknown, never the account as flat.
pub(crate) const UNKNOWN_FOR_AN_OLDER_BUILD: &str =
    "not known: a newer build journaled why as a cause code";

/// [`JournalPositionSnapshotAccount`]'s row, written out by hand: `[0 venue, 1 account, 2 positions, 3 unknown in words,
/// 4 unknown's cause]`. Since format 44 the cause is position 4 (`crate::JournalPositionUnknownCause`'s code) and
/// position 3 holds [`UNKNOWN_FOR_AN_OLDER_BUILD`] beside it, so a build before the step reads the account as unknown,
/// never flat, and nothing is stamped (a box journals one at every boot, so a stamp would cost every box its rollback).
/// A record before the step holds its words at 3 and nothing at 4: they read as the `SavedInWords` cause.
impl JournalCodec for JournalPositionSnapshotAccount {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let JournalPositionSnapshotAccount { venue, account, positions, unknown } = self;
        let words = unknown.as_ref().map(|_| UNKNOWN_FOR_AN_OLDER_BUILD);
        super::wire::put_row!(w;
            V => venue, A => account, List<Ty> => positions, OptRef<Txt> => &words, Opt<Ty> => unknown,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (venue, account, positions, words, unknown): (_, _, _, Option<String>, _) =
            super::wire::get_row!(r; V, A, List<Ty>, Opt<Txt>, Opt<Ty>);
        let unknown = unknown.or_else(|| words.map(|w| crate::causes::position_unknown_words(&w)));
        Ok(JournalPositionSnapshotAccount { venue, account, positions, unknown })
    }
}

/// [`ExecutionReport`]'s row, written out by hand: `error` is position 14 (decision 0319, the owner's approval of
/// 2026-12-10) and `cancel_cause` position 15 (SPEC_NO_TEXT §1, K1), its code alone ([`Cause`]). `reason` (13) is
/// retired.
impl JournalCodec for ExecutionReport {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let ExecutionReport {
            caused_by_sequence,
            at_ms,
            ownership,
            account,
            venue,
            symbol,
            order_client_id,
            venue_order_id,
            mount_id,
            strategy_code,
            order,
            fill,
            commission_correction,
            error,
            cancel_cause,
        } = self;
        super::wire::put_row!(w;
            U => caused_by_sequence, I => at_ms, Ty => ownership, Opt<A> => account, Opt<V> => venue, S => symbol,
            O => order_client_id, Opt<Txt> => venue_order_id, Opt<M> => mount_id, Opt<C4> => strategy_code,
            Opt<Ty> => order, Opt<Ty> => fill, Opt<Ty> => commission_correction, OptRef<Txt> => &RETIRED_ID,
            Opt<Ty> => error, Opt<Cause> => cancel_cause,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (
            caused_by_sequence,
            at_ms,
            ownership,
            account,
            venue,
            symbol,
            order_client_id,
            venue_order_id,
            mount_id,
            strategy_code,
            order,
            fill,
            commission_correction,
            _,
            error,
            cancel_cause,
        ): (_, _, _, _, _, _, _, _, _, _, _, _, _, Option<String>, _, _) = super::wire::get_row!(r;
            U, I, Ty, Opt<A>, Opt<V>, S, O, Opt<Txt>, Opt<M>, Opt<C4>, Opt<Ty>, Opt<Ty>, Opt<Ty>, Opt<Txt>,
            Opt<Ty>, Opt<Cause>,
        );
        let cancel_cause: Option<CancelCause> = cancel_cause;
        Ok(ExecutionReport {
            cancel_cause,
            caused_by_sequence,
            at_ms,
            ownership,
            account,
            venue,
            symbol,
            order_client_id,
            venue_order_id,
            mount_id,
            strategy_code,
            order,
            fill,
            commission_correction,
            error,
        })
    }
}

/// [`ExecutionReportFill`]'s row, written out by hand: positions 0..=8 as the first typed format wrote them, then the
/// booked rate (decision 0243 item 6) at positions 9 (`quote_currency`) and 10 (`account_per_quote`), declared ONLY
/// on a stamped fill. An unstamped fill writes the nine-position row byte for byte (`n` stays 9, where `rows!` would
/// write the field count, 11, on every fill), so no format steps: a reader of the nine positions skips a stamped row's
/// two to its `len` (`RowR::end`), and no fold reads the stamp (the engine books from its own rates).
impl JournalCodec for ExecutionReportFill {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let ExecutionReportFill {
            trade_id,
            side,
            qty,
            price,
            commission,
            commission_asset,
            liquidity_side,
            mark_price,
            position_side,
            quote_currency,
            account_per_quote,
        } = self;
        let stamped = quote_currency.is_some() || account_per_quote.is_some();
        let mut row = w.begin_row(if stamped { 11 } else { 9 });
        row.put::<T, _>(w, trade_id)?;
        row.put::<I, _>(w, side)?;
        row.put::<F, _>(w, qty)?;
        row.put::<F, _>(w, price)?;
        row.put::<F, _>(w, commission)?;
        row.put::<AssetStated, _>(w, commission_asset)?;
        row.put::<Ty, _>(w, liquidity_side)?;
        row.put::<Opt<F>, _>(w, mark_price)?;
        row.put::<Ty, _>(w, position_side)?;
        if stamped {
            row.put::<AssetStated, _>(w, quote_currency)?;
            row.put::<Opt<F>, _>(w, account_per_quote)?;
        }
        w.end_row(row);
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (
            trade_id,
            side,
            qty,
            price,
            commission,
            commission_asset,
            liquidity_side,
            mark_price,
            position_side,
            quote_currency,
            account_per_quote,
        ) = super::wire::get_row!(r; T, I, F, F, F, AssetStated, Ty, Opt<F>, Ty, AssetStated, Opt<F>);
        Ok(ExecutionReportFill {
            trade_id,
            side,
            qty,
            price,
            commission,
            commission_asset,
            liquidity_side,
            mark_price,
            position_side,
            quote_currency,
            account_per_quote,
        })
    }
}

/// [`OrderCanceled`]'s row, written out by hand: `error` is position 5 (decision 0319) and `cause` position 6
/// (SPEC_NO_TEXT §1, K1), its code alone, absent while `Unstated` ([`Cause`]). `reason` (1), `post_only_would_cross`
/// (3) and `refusal_id` (4) are retired: a post-only cross is its cause ([`CancelCause::PostOnly`]). The venue's final
/// filled quantity is position 7 since format 47 (`crate::format`'s `CANCEL_FILLED_VERSION`): a cancel stating none
/// writes the seven-position row of format 46, byte for byte, so a segment the lazy stamp leaves at the base format
/// holds only rows that format wrote.
impl JournalCodec for OrderCanceled {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let OrderCanceled { order_client_id, timestamp, error, cause, filled_qty } = self;
        // `put_row!`'s steps by hand: the eighth position is declared only when a count is stated
        let mut row = w.begin_row(if filled_qty.is_some() { 8 } else { 7 });
        row.put::<O, _>(w, order_client_id)?;
        row.put::<Txt, _>(w, RETIRED_WORDS)?;
        row.put::<I, _>(w, timestamp)?;
        row.put::<B, _>(w, &RETIRED_FLAG)?;
        row.put::<OptRef<N>, _>(w, &RETIRED_ID)?;
        row.put::<Opt<Ty>, _>(w, error)?;
        row.put::<Cause, _>(w, cause)?;
        if filled_qty.is_some() {
            row.put::<Opt<F>, _>(w, filled_qty)?;
        }
        w.end_row(row);
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (order_client_id, _, timestamp, _, _, error, cause, filled_qty): (
            _,
            CompactString,
            _,
            bool,
            Option<CompactString>,
            _,
            CancelCause,
            Option<f64>,
        ) = super::wire::get_row!(r; O, Txt, I, B, Opt<N>, Opt<Ty>, Cause, Opt<F>);
        Ok(OrderCanceled { cause, order_client_id, timestamp, error, filled_qty })
    }
}

/// [`EngineSnapshotAccount::commissions_by_asset`] and [`EngineSnapshotAccount::balances_by_asset`]: `(asset, amount)` rows
/// (a `List<Pair<X, F>>`'s bytes), and a row whose word no `vike_model::Asset` holds is dropped on the read, as those
/// fields' serde does.
pub(crate) struct AssetRows;
impl Put<Vec<(vike_model::Asset, f64)>> for AssetRows {
    fn is_empty(v: &Vec<(vike_model::Asset, f64)>) -> bool {
        v.is_empty()
    }
    fn put(v: &Vec<(vike_model::Asset, f64)>, w: &mut Enc<'_>) -> CodecResult<()> {
        <List<Pair<X, F>> as Put<Vec<(vike_model::Asset, f64)>>>::put(v, w)
    }
}
impl Get<Vec<(vike_model::Asset, f64)>> for AssetRows {
    fn empty() -> Option<Vec<(vike_model::Asset, f64)>> {
        Some(Vec::new())
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Vec<(vike_model::Asset, f64)>> {
        let n = r.count()?;
        let mut rows = Vec::with_capacity(n);
        for _ in 0..n {
            // `AssetStated` reads a word no `Asset` holds as `None`: that row is dropped
            let asset = <AssetStated as Get<Option<vike_model::Asset>>>::get(r)?;
            let amount = r.f()?;
            rows.extend(asset.map(|asset| (asset, amount)));
        }
        Ok(rows)
    }
}

/// A grid's row, its fields in this order: `tick_bands` is never journaled (`vike_model::SymbolGrid::tick_bands`: a
/// grid read back holds none until the datahub's row states it again).
impl JournalCodec for SymbolGrid {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let SymbolGrid { tick_size, lot_size, min_notional, min_qty, on_demand, tick_bands: _ } =
            self;
        super::wire::put_row!(w;
            Opt<F> => tick_size, Opt<F> => lot_size, Opt<F> => min_notional, Opt<F> => min_qty, B => on_demand,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (tick_size, lot_size, min_notional, min_qty, on_demand) =
            super::wire::get_row!(r; Opt<F>, Opt<F>, Opt<F>, Opt<F>, B);
        Ok(SymbolGrid { tick_size, lot_size, min_notional, min_qty, on_demand, tick_bands: None })
    }
}

/// The limits' row is their serde shape's (`vike_model::RiskLimits`' `RiskLimitsWire`): the per-symbol rows
/// ([`SymbolRows`]) at the places of the three symbol-keyed maps the limits carried, each map in its own order and as
/// `count:u` then its pairs (a `List<Pair<..>>` writes a map's bytes). Read back grids first, as the serde door does.
/// The open-position limits (RISK-10) are positions 21 (`open_positions_max`), 22 (`open_long_max`) and 23
/// (`open_short_max`), declared ONLY when one of them is stated: limits stating none write the 21-position row byte
/// for byte (`n` stays 21, where `put_row!` would write 24 on every row), so no format steps; a reader of the 21
/// positions skips a stating row's three to its `len` (`RowR::end`), and a 21-position row reads them as none.
impl JournalCodec for RiskLimits {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let RiskLimits {
            tick_size,
            lot_size,
            min_notional,
            min_qty,
            max_notional_per_order,
            max_total_exposure,
            max_account_exposure,
            max_sizing_equity,
            max_orders_per_window,
            window_ms,
            max_leverage,
            block_reduce_only_overshoot,
            initial_margin_requirement,
            symbol_rows,
            required_free_buying_power_percent,
            max_slippage_bps,
            require_fillable,
            price_collar,
            deny_unadmitted_symbols,
            open_positions_max,
            open_long_max,
            open_short_max,
            // never journaled (`vike_model::RiskLimits::tick_bands`)
            tick_bands: _,
        } = self;
        // `put_row!`'s steps by hand: the last three positions are declared only when a limit of them is stated
        let counts =
            open_positions_max.is_some() || open_long_max.is_some() || open_short_max.is_some();
        let mut row = w.begin_row(if counts { 24 } else { 21 });
        row.put::<Opt<F>, _>(w, tick_size)?;
        row.put::<Opt<F>, _>(w, lot_size)?;
        row.put::<Opt<F>, _>(w, min_notional)?;
        row.put::<Opt<F>, _>(w, min_qty)?;
        row.put::<Opt<F>, _>(w, max_notional_per_order)?;
        row.put::<Opt<F>, _>(w, max_total_exposure)?;
        row.put::<Opt<F>, _>(w, max_account_exposure)?;
        row.put::<Opt<F>, _>(w, max_sizing_equity)?;
        row.put::<Opt<U>, _>(w, max_orders_per_window)?;
        row.put::<I, _>(w, window_ms)?;
        row.put::<Opt<F>, _>(w, max_leverage)?;
        row.put::<B, _>(w, block_reduce_only_overshoot)?;
        row.put::<Opt<F>, _>(w, initial_margin_requirement)?;
        row.put::<List<Pair<S, F>>, _>(w, &symbol_rows.initial_margins())?;
        row.put::<F, _>(w, required_free_buying_power_percent)?;
        row.put::<Opt<F>, _>(w, max_slippage_bps)?;
        row.put::<B, _>(w, require_fillable)?;
        row.put::<Opt<Ty>, _>(w, price_collar)?;
        row.put::<List<Pair<S, Ty>>, _>(w, &symbol_rows.collars())?;
        row.put::<List<Pair<S, Ty>>, _>(w, &symbol_rows.grids())?;
        row.put::<B, _>(w, deny_unadmitted_symbols)?;
        if counts {
            row.put::<Opt<U>, _>(w, open_positions_max)?;
            row.put::<Opt<U>, _>(w, open_long_max)?;
            row.put::<Opt<U>, _>(w, open_short_max)?;
        }
        w.end_row(row);
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (
            tick_size,
            lot_size,
            min_notional,
            min_qty,
            max_notional_per_order,
            max_total_exposure,
            max_account_exposure,
            max_sizing_equity,
            max_orders_per_window,
            window_ms,
            max_leverage,
            block_reduce_only_overshoot,
            initial_margin_requirement,
            margins,
            required_free_buying_power_percent,
            max_slippage_bps,
            require_fillable,
            price_collar,
            collars,
            grids,
            deny_unadmitted_symbols,
            open_positions_max,
            open_long_max,
            open_short_max,
        ) = super::wire::get_row!(r;
            Opt<F>, Opt<F>, Opt<F>, Opt<F>, Opt<F>, Opt<F>, Opt<F>, Opt<F>, Opt<U>, I, Opt<F>, B, Opt<F>,
            List<Pair<S, F>>, F, Opt<F>, B, Opt<Ty>, List<Pair<S, Ty>>, List<Pair<S, Ty>>, B, Opt<U>, Opt<U>,
            Opt<U>,
        );
        let margins: Vec<(Symbol, f64)> = margins;
        let collars: Vec<(Symbol, PriceCollar)> = collars;
        let grids: Vec<(Symbol, SymbolGrid)> = grids;
        let mut symbol_rows = SymbolRows::default();
        for (symbol, row) in grids {
            symbol_rows.set_grid(symbol, row);
        }
        for (symbol, rate) in margins {
            symbol_rows.set_initial_margin(symbol, rate);
        }
        for (symbol, collar) in collars {
            symbol_rows.set_collar(symbol, collar);
        }
        Ok(RiskLimits {
            tick_size,
            lot_size,
            min_notional,
            min_qty,
            max_notional_per_order,
            max_total_exposure,
            max_account_exposure,
            max_sizing_equity,
            max_orders_per_window,
            window_ms,
            max_leverage,
            block_reduce_only_overshoot,
            initial_margin_requirement,
            symbol_rows,
            required_free_buying_power_percent,
            max_slippage_bps,
            require_fillable,
            price_collar,
            deny_unadmitted_symbols,
            open_positions_max,
            open_long_max,
            open_short_max,
            tick_bands: None,
        })
    }
}

/// [`EngineSnapshot`]'s row, its fields in order, position 30 the STAND-IN flag (journal format 40,
/// `crate::format::STAND_IN_VERSION`; absent while `false`) and position 31 the modify chains' fresh-mint members
/// (journal format 49, `crate::format::CHAIN_MEMBERS_VERSION`; absent while empty). Position 18 is the ACCOUNT (`route_key`: the venue's code
/// and the label, absent for the venue's default account's own book). A row before format 40 holds a stand-in's there
/// as its WORD (`vike_execution::RETIRED_ROUTE_KEY_SUFFIX` on the account's word re-renders as no account: `0` and a
/// Name word), so 18 is read as a route word and read ONCE into the pair
/// (`vike_execution::EngineSnapshot::read_route_word`); a word that is no account key and no stand-in's refuses the
/// row.
impl JournalCodec for EngineSnapshot {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let EngineSnapshot {
            venue,
            symbol,
            quote_asset,
            reduce_only_on_close,
            extra_symbols,
            trading_state,
            limits,
            gate_order_times,
            registry,
            account,
            seen_trade_ids,
            fsm_only_trade_ids,
            account_only_trade_ids,
            seen_liquidation_ids,
            dropped_terminal_on_live,
            equity_seed,
            collect_applied_fills,
            now_ms,
            stand_in,
            route_key,
            account_currency_set,
            tier,
            funding_clocks,
            native_time_release,
            account_code,
            broker_code_len,
            seen_trade_days,
            fsm_only_trade_days,
            fill_window_days,
            fill_floor_ms,
            ended_orders_left_out,
            chain_members,
        } = self;
        let mut row = w.begin_row(32);
        row.put::<V, _>(w, venue)?;
        row.put::<S, _>(w, symbol)?;
        row.put::<X, _>(w, quote_asset)?;
        row.put::<B, _>(w, reduce_only_on_close)?;
        row.put::<List<S>, _>(w, extra_symbols)?;
        row.put::<Ty, _>(w, trading_state)?;
        row.put::<Ty, _>(w, limits)?;
        row.put::<List<I>, _>(w, gate_order_times)?;
        row.put::<List<Pair<O, Ty>>, _>(w, registry)?;
        row.put::<Ty, _>(w, account)?;
        row.put::<List<T>, _>(w, seen_trade_ids)?;
        row.put::<List<T>, _>(w, fsm_only_trade_ids)?;
        row.put::<List<T>, _>(w, account_only_trade_ids)?;
        row.put::<List<T>, _>(w, seen_liquidation_ids)?;
        row.put::<U, _>(w, dropped_terminal_on_live)?;
        row.put::<F, _>(w, equity_seed)?;
        row.put::<B, _>(w, collect_applied_fills)?;
        row.put::<I, _>(w, now_ms)?;
        row.put::<Opt<R>, _>(w, route_key)?;
        row.put::<B, _>(w, account_currency_set)?;
        row.put::<Opt<Ty>, _>(w, tier)?;
        row.put::<List<Ty>, _>(w, funding_clocks)?;
        row.put::<B, _>(w, native_time_release)?;
        row.put::<Opt<C2>, _>(w, account_code)?;
        row.put::<Opt<U>, _>(w, broker_code_len)?;
        row.put::<List<U>, _>(w, seen_trade_days)?;
        row.put::<List<U>, _>(w, fsm_only_trade_days)?;
        row.put::<Opt<U>, _>(w, fill_window_days)?;
        row.put::<Opt<I>, _>(w, fill_floor_ms)?;
        row.put::<U, _>(w, ended_orders_left_out)?;
        row.put::<B, _>(w, stand_in)?; // position 30, format 40
        row.put::<List<Pair<O, O>>, _>(w, chain_members)?; // position 31, format 49
        w.end_row(row);
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let mut row = r.begin_row()?;
        let venue = row.get::<V, _>(r)?;
        let symbol = row.get::<S, _>(r)?;
        let quote_asset = row.get::<X, _>(r)?;
        let reduce_only_on_close = row.get::<B, _>(r)?;
        let extra_symbols = row.get::<List<S>, _>(r)?;
        let trading_state = row.get::<Ty, _>(r)?;
        let limits = row.get::<Ty, _>(r)?;
        let gate_order_times = row.get::<List<I>, _>(r)?;
        let registry = row.get::<List<Pair<O, Ty>>, _>(r)?;
        let account = row.get::<Ty, _>(r)?;
        let seen_trade_ids = row.get::<List<T>, _>(r)?;
        let fsm_only_trade_ids = row.get::<List<T>, _>(r)?;
        let account_only_trade_ids = row.get::<List<T>, _>(r)?;
        let seen_liquidation_ids = row.get::<List<T>, _>(r)?;
        let dropped_terminal_on_live = row.get::<U, _>(r)?;
        let equity_seed = row.get::<F, _>(r)?;
        let collect_applied_fills = row.get::<B, _>(r)?;
        let now_ms = row.get::<I, _>(r)?;
        let route_word: Option<String> = row.get::<Opt<R>, _>(r)?;
        let account_currency_set = row.get::<B, _>(r)?;
        let tier = row.get::<Opt<Ty>, _>(r)?;
        let funding_clocks = row.get::<List<Ty>, _>(r)?;
        let native_time_release = row.get::<B, _>(r)?;
        let account_code = row.get::<Opt<C2>, _>(r)?;
        let broker_code_len = row.get::<Opt<U>, _>(r)?;
        let seen_trade_days = row.get::<List<U>, _>(r)?;
        let fsm_only_trade_days = row.get::<List<U>, _>(r)?;
        let fill_window_days = row.get::<Opt<U>, _>(r)?;
        let fill_floor_ms = row.get::<Opt<I>, _>(r)?;
        let ended_orders_left_out = row.get::<U, _>(r)?;
        let stand_in: bool = row.get::<B, _>(r)?;
        let chain_members = row.get::<List<Pair<O, O>>, _>(r)?;
        row.end(r)?;
        let (route_key, stand_in) = match route_word {
            None => (None, stand_in),
            Some(word) => {
                let (key, older_stand_in) = EngineSnapshot::read_route_word(venue, &word)
                    .map_err(|_| CodecError::BadText)?;
                (Some(key), stand_in || older_stand_in)
            }
        };
        Ok(EngineSnapshot {
            venue,
            symbol,
            quote_asset,
            reduce_only_on_close,
            extra_symbols,
            trading_state,
            limits,
            gate_order_times,
            registry,
            account,
            seen_trade_ids,
            fsm_only_trade_ids,
            account_only_trade_ids,
            seen_liquidation_ids,
            dropped_terminal_on_live,
            equity_seed,
            collect_applied_fills,
            now_ms,
            stand_in,
            route_key,
            account_currency_set,
            tier,
            funding_clocks,
            native_time_release,
            account_code,
            broker_code_len,
            seen_trade_days,
            fsm_only_trade_days,
            fill_window_days,
            fill_floor_ms,
            ended_orders_left_out,
            chain_members,
        })
    }
}

/// decision 0319's error, `id, params`: its number as 8 bytes and its params, each its kind's code and value
/// (`crate::codec::enums`' [`vike_errors::ParamValue`]). Nested at most [`vike_errors::MAX_ERROR_DEPTH`] deep: the writer
/// refuses a deeper one, and the reader refuses one before it recurses past it, so a corrupt payload cannot exhaust
/// the stack.
impl JournalCodec for vike_errors::ErrorCode {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        if self.depth() > vike_errors::MAX_ERROR_DEPTH {
            return Err(CodecError::Refused);
        }
        super::wire::put_row!(w; H8 => &self.id.0, List<Ty> => self.params());
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        fn read(r: &mut Dec<'_>) -> CodecResult<vike_errors::ErrorCode> {
            let (id, params): (u64, Vec<vike_errors::ParamValue>) =
                super::wire::get_row!(r; H8, List<Ty>);
            vike_errors::ErrorCode::new(vike_errors::ErrorId(id), &params)
                .ok_or(CodecError::Refused)
        }
        if r.error_depth >= vike_errors::MAX_ERROR_DEPTH {
            return Err(CodecError::Refused);
        }
        r.error_depth += 1;
        let code = read(r);
        r.error_depth -= 1;
        code
    }
}

/// A [`vike_errors::NestedError`] handle is its code's row ([`vike_errors::ErrorCode`]'s, byte for byte): written as
/// [`vike_errors::NestedError::written`], read into this process's error table.
impl JournalCodec for NestedError {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        self.written().put_coded(w)
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        ErrorCode::get_coded(r).map(NestedError::new)
    }
}

/// A [`vike_errors::KeptError`] is its code's row too: written as the code its kept words make, read and kept.
impl JournalCodec for vike_errors::KeptError {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        self.code().put_coded(w)
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        ErrorCode::get_coded(r).map(vike_errors::KeptError::from)
    }
}

/// [`GatewayEvent`]'s row, `event, route_key, cursor`.
impl JournalCodec for GatewayEvent {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let GatewayEvent { event, route_key, cursor } = self;
        super::wire::put_row!(w; Ty => event, R => route_key, Ty => cursor,);
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (event, route_key, cursor) = super::wire::get_row!(r; Ty, R, Ty);
        Ok(GatewayEvent { event, route_key, cursor })
    }
}

/// A combo is built through its own check (`OrderCombo::validate`, the serde door's `try_from`): a combo the check
/// refuses is refused here too.
impl JournalCodec for vike_model::OrderCombo {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let vike_model::OrderCombo {
            venue,
            side,
            qty,
            legs,
            net_limit,
            time_in_force,
            account,
            order_client_id,
        } = self;
        super::wire::put_row!(w;
            V => venue, I => side, F => qty, List<Ty> => legs, Opt<F> => net_limit, Ty => time_in_force,
            Opt<A> => account, Opt<O> => order_client_id,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (venue, side, qty, legs, net_limit, time_in_force, account, order_client_id) =
            super::wire::get_row!(r; V, I, F, List<Ty>, Opt<F>, Ty, Opt<A>, Opt<O>);
        let combo = vike_model::OrderCombo {
            venue,
            side,
            qty,
            legs,
            net_limit,
            time_in_force,
            account,
            order_client_id,
        };
        combo.validate().map_err(|_| CodecError::BadText)?;
        Ok(combo)
    }
}

/// A forecast is built through its own check (`vike_model::Forecast::new`, the serde door's `try_from`).
impl JournalCodec for vike_model::Forecast {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        super::wire::put_row!(w; F => &self.value(), I => &self.horizon_ms(), Opt<F> => &self.confidence());
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (value, horizon_ms, confidence) = super::wire::get_row!(r; F, I, Opt<F>);
        vike_model::Forecast::new(value, horizon_ms, confidence).map_err(|_| CodecError::BadText)
    }
}

/// A position's `lot` is the engine's statement of its grid, which the serde skips (`#[serde(skip)]`): never written,
/// read as `None` (the restore states it again, `Engine::state_lot`).
impl JournalCodec for PositionEntry {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let PositionEntry { size, average_price, margin_mode, isolated_margin, lot: _ } = self;
        super::wire::put_row!(w;
            F => size, F => average_price, Ty => margin_mode, Opt<F> => isolated_margin,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (size, average_price, margin_mode, isolated_margin) =
            super::wire::get_row!(r; F, F, Ty, Opt<F>);
        Ok(PositionEntry { size, average_price, margin_mode, isolated_margin, lot: None })
    }
}

/// A funding clock's `armed` is process state the serde skips (`#[serde(skip)]`): never written, read as `false`.
impl JournalCodec for FundingClock {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let FundingClock { symbol, next_timestamp, rate, price, settled_timestamp, armed: _ } =
            self;
        super::wire::put_row!(w;
            S => symbol, I => next_timestamp, F => rate, Opt<F> => price, I => settled_timestamp,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (symbol, next_timestamp, rate, price, settled_timestamp) =
            super::wire::get_row!(r; S, I, F, Opt<F>, I);
        Ok(FundingClock { symbol, next_timestamp, rate, price, settled_timestamp, armed: false })
    }
}
