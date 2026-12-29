//! The typed journal's CODE TABLES (journal format 39, decision 0316): every enum a record carries, each variant's
//! code written out in a match arm, never a discriminant cast. A code is append-only and never reused: a new variant
//! takes the next one, a retired one keeps its number unused. `crate::codec::codec_tests`' golden tables pin every
//! code, so a reordered declaration cannot move one.
//!
//! A unit enum is its code alone ([`codes!`]); an enum with data is its code, then the variant's payload: a row for a
//! struct variant, the inner encoding for a newtype one, nothing for a unit one.

use vike_execution::BalanceMode;
use vike_execution::recon::ReconcileMode;
use vike_model::events::{CancelCause, LiquiditySide, PositionSide, RejectCause};
use vike_model::orders::ExecutionOwnership;
use vike_model::{
    AccountTier, ContingencyType, MarginMode, NotionalKind, OrderPegAnchor, OrderReleasePriceSide,
    OrderStatus, OrderStopAdjustTo, OrderType, ReconcileDivergenceKind, RefusalOrderDenial,
    StreamDelay, TimeInForce, TradingState, TriggerBy,
};

use super::fields::{F, Get, JournalCodec, N, Opt, Put, U};
use super::wire::{CodecError, CodecResult, Dec, Enc, get_row, put_row};
use crate::MomentTimeoutCause;

/// A unit enum's codes: `Type { Variant = code, .. }`. The write's match is exhaustive, so a new variant does not
/// compile until it has a code.
macro_rules! codes {
    ($($ty:ident { $($variant:ident = $code:literal),* $(,)? })*) => {$(
        impl JournalCodec for $ty {
            fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
                w.u(match self { $($ty::$variant => $code,)* });
                Ok(())
            }
            fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
                match r.u()? {
                    $($code => Ok($ty::$variant),)*
                    _ => Err(CodecError::UnknownCode),
                }
            }
        }
    )*};
}

codes! {
    MomentTimeoutCause { Deadline = 0, Superseded = 1, Shutdown = 2 }
    TimeInForce { Gtc = 0, Ioc = 1, Fok = 2, Gtd = 3, Day = 4, PostOnly = 5, AtOpen = 6, AtClose = 7 }
    OrderStatus {
        Initialized = 0, Submitted = 1, Accepted = 2, Triggered = 3, PartiallyFilled = 4, Filled = 5, Canceled = 6,
        Rejected = 7, Denied = 8, Expired = 9, PendingCancel = 10, Liquidated = 11, Emulated = 12, Released = 13,
    }
    ContingencyType { Oto = 0, Oco = 1, Ouo = 2 }
    TriggerBy { Last = 0, Mark = 1, Index = 2 }
    MarginMode { Cash = 0, Cross = 1, Isolated = 2 }
    LiquiditySide { Maker = 0, Taker = 1, Unknown = 2 }
    PositionSide { Both = 0, Long = 1, Short = 2 }
    NotionalKind { Linear = 0, Inverse = 1 }
    AccountTier { Paper = 0, Demo = 1, Live = 2 }
    BalanceMode { Delta = 0, Authoritative = 1 }
    TradingState { Active = 0, Reducing = 1, Halted = 2 }
    OrderPegAnchor { Best = 0, Mid = 1, Market = 2, Primary = 3 }
    OrderReleasePriceSide { Above = 0, Below = 1 }
    RejectCause { NothingToReduce = 0, PostOnlyWouldCross = 1 }
    ExecutionOwnership { Ours = 0, Foreign = 1 }
    ReconcileMode { Synthesize = 0, Quarantine = 1, Hybrid = 2 }
    ReconcileDivergenceKind {
        MissingFill = 0, MissingTerminal = 1, OrphanLocalOrder = 2, UnknownOrder = 3, PositionDrift = 4,
        PositionOnlyExternal = 5, OrphanLocalPosition = 6, BalanceDrift = 7, JournalDivergence = 8,
        OrderTermsDrift = 9,
    }
    RefusalOrderDenial {
        InvalidSide = 0, Halted = 1, HaltFile = 2, ReduceOnly = 3, ReduceOnlyOvershoot = 4, NonPositiveSize = 5,
        QuoteRateStale = 6, NoMarkForMountedSymbol = 7, PriceCollar = 8, BelowMinQty = 9, NoReferencePrice = 10,
        BelowMinNotional = 11, OverMaxNotional = 12, OverMaxExposure = 13, AccountExposureUnpriced = 14,
        OverAccountExposure = 15, InsufficientMargin = 16, ImpactOverSlippageBudget = 17, ImpactNotFillable = 18,
        RateLimited = 19, NotACombo = 20, RepeatedLegSymbol = 21, LegZeroRatio = 22, LegNoMark = 23,
        LegOffGridQty = 24, SymbolNotAdmitted = 25, CashOversell = 26, CashOverbuy = 27, OverMountLeverage = 28,
        AccountNotRunning = 29, OrdersHeld = 30, AccountStopped = 31, GatewayLinkDown = 32, VenueLinkDown = 33,
        MountBudgetLatch = 34, AwaitingFirstBalance = 35, AwaitingReconcile = 36, StrategyRefused = 37,
        TagBusy = 38, BrokenTerms = 39, InputHold = 40, MountStopped = 41, RestoredTag = 42,
        UndeclaredSymbol = 43, BrokenList = 44, BrokenCombo = 45, BrokenRebalance = 46, RebalanceChild = 47,
        NoSuchOrder = 48, Unstated = 49, VolumeCap = 50, LatencyReject = 51, OpenRiskFull = 52,
        MountHoldsShare = 53, MountUnmounting = 54, OverOpenPositions = 55, OverOpenLong = 56, OverOpenShort = 57,
        WarmingUp = 58,
    }
}

/// The order type: its code, or 255 and the word for a kind this build does not know (`OrderType::Unrecognized`).
impl JournalCodec for OrderType {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let code = match self {
            OrderType::Market => 0,
            OrderType::Limit => 1,
            OrderType::Stop => 2,
            OrderType::StopLimit => 3,
            OrderType::TakeProfit => 4,
            OrderType::MarketToLimit => 5,
            OrderType::Trailing => 6,
            OrderType::TrailingLimit => 7,
            OrderType::Pegged => 8,
            OrderType::TrailingTakeProfit => 9,
            OrderType::Unrecognized(word) => {
                w.u(255);
                return <N as Put<String>>::put(word, w);
            }
        };
        w.u(code);
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => OrderType::Market,
            1 => OrderType::Limit,
            2 => OrderType::Stop,
            3 => OrderType::StopLimit,
            4 => OrderType::TakeProfit,
            5 => OrderType::MarketToLimit,
            6 => OrderType::Trailing,
            7 => OrderType::TrailingLimit,
            8 => OrderType::Pegged,
            9 => OrderType::TrailingTakeProfit,
            255 => OrderType::Unrecognized(<N as Get<String>>::get(r)?),
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// 0 RealTime, 1 Delayed (`row(?lag_ms u)`), 2 Frozen.
impl JournalCodec for StreamDelay {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            StreamDelay::RealTime => w.u(0),
            StreamDelay::Delayed { lag_ms } => {
                w.u(1);
                put_row!(w; Opt<U> => lag_ms);
            }
            StreamDelay::Frozen => w.u(2),
        }
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => StreamDelay::RealTime,
            1 => {
                let (lag_ms,) = get_row!(r; Opt<U>);
                StreamDelay::Delayed { lag_ms }
            }
            2 => StreamDelay::Frozen,
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// 0 Stop `row(stop)`, 1 StopLimit `row(stop, limit)`, 2 Trailing `row(stop, ?trail, ?trail_percent)`.
impl JournalCodec for OrderStopAdjustTo {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            OrderStopAdjustTo::Stop { stop } => {
                w.u(0);
                put_row!(w; F => stop);
            }
            OrderStopAdjustTo::StopLimit { stop, limit } => {
                w.u(1);
                put_row!(w; F => stop, F => limit);
            }
            OrderStopAdjustTo::Trailing { stop, trail, trail_percent } => {
                w.u(2);
                put_row!(w; F => stop, Opt<F> => trail, Opt<F> => trail_percent);
            }
        }
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => {
                let (stop,) = get_row!(r; F);
                OrderStopAdjustTo::Stop { stop }
            }
            1 => {
                let (stop, limit) = get_row!(r; F, F);
                OrderStopAdjustTo::StopLimit { stop, limit }
            }
            2 => {
                let (stop, trail, trail_percent) = get_row!(r; F, Opt<F>, Opt<F>);
                OrderStopAdjustTo::Trailing { stop, trail, trail_percent }
            }
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// An `Option` of a code a newer build may add (a rejection's cause, a denial): a code this build does not know reads
/// as `None`, as the serde word did (`vike_model::events`' `cause_or_none` and `denial_or_none`). Only for a unit
/// enum: the unknown code is the whole value, so the read stands right after it.
pub(crate) struct Lenient<C>(std::marker::PhantomData<C>);

impl<X: JournalCodec> Put<Option<X>> for Lenient<X> {
    fn is_empty(v: &Option<X>) -> bool {
        v.is_none()
    }
    fn put(v: &Option<X>, w: &mut Enc<'_>) -> CodecResult<()> {
        v.as_ref().ok_or(CodecError::Refused)?.put_coded(w)
    }
}
impl<X: JournalCodec> Get<Option<X>> for Lenient<X> {
    fn empty() -> Option<Option<X>> {
        Some(None)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<Option<X>> {
        match X::get_coded(r) {
            Ok(v) => Ok(Some(v)),
            Err(CodecError::UnknownCode) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// A cancel's [`CancelCause`]: its code ([`CancelCause::code`], the one table), written ABSENT while `Unstated` (no
/// producer writes it), and a code this build does not know reads as `Unstated`, as [`Lenient`]'s `None`: the code is
/// the whole value.
pub(crate) struct Cause;

impl Put<CancelCause> for Cause {
    fn is_empty(v: &CancelCause) -> bool {
        v.is_unstated()
    }
    fn put(v: &CancelCause, w: &mut Enc<'_>) -> CodecResult<()> {
        w.u(u64::from(v.code()));
        Ok(())
    }
}
impl Get<CancelCause> for Cause {
    fn empty() -> Option<CancelCause> {
        Some(CancelCause::Unstated)
    }
    fn get(r: &mut Dec<'_>) -> CodecResult<CancelCause> {
        Ok(CancelCause::of_code(r.u()?))
    }
}
