//! The ENUMS WITH DATA a typed record carries (journal format 39, decision 0316): `vike_execution::Ingest`, its
//! `Command`, the venue `Event`, the `OrderIntent` and the step verbs. Each is its code, then the variant's payload: a
//! row for a struct variant, the inner encoding for a newtype one, nothing for a unit one. Codes are written out per
//! arm, append-only, never reused.
//!
//! ⚠ What the core never journals (`crates/vike-core/src/runtime/hot/dispatch.rs`'s `journaled` match: the market lanes,
//! the transport and status facts, the account changes, a mount's reply, and the `Command`s
//! `vike_execution::Command::journaled_never` names) is REFUSED by the encoder, and its code stays reserved. The
//! `Command` arm keeps no list of its own: it refuses every command it gives no code (a debug build asserts the law
//! says so), and `codec_tests::edges`' `the_codec_refuses_what_the_core_never_journals` draws every `Command` variant
//! and holds the codec to that law.

use vike_execution::rebalance::RebalanceEnd;
use vike_execution::{Command, EmulatedEnd, EmulatedVerb, Ingest, RebalanceVerb};
use vike_model::OrderIntent;
use vike_model::events::{CancelCause, Event};

use super::fields::{
    A, B, Blob, Bx, F, Get, I, JournalCodec, List, M, O, Opt, Put, R, S, Txt, Ty, U, V,
};
use super::tables::Cause;
use super::wire::{CodecError, CodecResult, Dec, Enc, get_row, put_row};

thread_local! {
    /// Whether the record this thread is encoding wrote a list param (code 6): cleared by `encode_record` before it
    /// encodes, set by the list's arm, read by the writer to stamp the segment `crate::format`'s `LIST_VERSION`
    /// before the frame. A thread's flag, not an `Enc` field, so no encoder of a value that holds no error changes.
    static WROTE_A_LIST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether it wrote a typed param of format 45 (codes 7..=11, `crate::format`'s `TYPED_PARAM_VERSION`): cleared,
    /// set and read as [`WROTE_A_LIST`] is.
    static WROTE_A_TYPED_PARAM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Clears this thread's list mark ([`wrote_a_list`]) and its typed param mark ([`wrote_a_typed_param`]):
/// `crate::codec::records`' `encode_record` does, first.
pub(crate) fn clear_list_mark() {
    WROTE_A_LIST.set(false);
    WROTE_A_TYPED_PARAM.set(false);
}

/// Whether a typed param of format 45 (codes 7..=11) was written on this thread since [`clear_list_mark`]: what the
/// writer reads after `encode_record` to raise the segment to `crate::format`'s `TYPED_PARAM_VERSION`
/// (`crate::writer::append`'s `frame_typed`).
pub(crate) fn wrote_a_typed_param() -> bool {
    WROTE_A_TYPED_PARAM.get()
}

/// Whether a list param (code 6) was written on this thread since [`clear_list_mark`]: what the writer reads after
/// `encode_record` to raise the segment to `crate::format`'s `LIST_VERSION` (`crate::writer::append`'s
/// `frame_typed`).
pub(crate) fn wrote_a_list() -> bool {
    WROTE_A_LIST.get()
}

/// A list's item as the reader takes it: any param kind but a list (one level only), whose code 6 is refused BEFORE
/// it is read, so a corrupt payload of lists inside lists cannot recurse. Its bytes are the param's.
struct ListedParam(vike_errors::ParamValue);

impl JournalCodec for ListedParam {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        self.0.put_coded(w)
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let at = r.at;
        let code = r.u()?;
        r.at = at;
        if code == LIST_CODE {
            return Err(CodecError::Refused);
        }
        vike_errors::ParamValue::get_coded(r).map(ListedParam)
    }
}

/// The list kind's code ([`vike_errors::ParamValue::List`]), `crate::format`'s `LIST_VERSION`.
const LIST_CODE: u64 = 6;

/// The typed kinds' codes (`crate::format`'s `TYPED_PARAM_VERSION`): a symbol, an account, a mount, an order and an
/// enum value.
const SYMBOL_CODE: u64 = 7;
const ACCOUNT_CODE: u64 = 8;
const MOUNT_CODE: u64 = 9;
const ORDER_CODE: u64 = 10;
const ENUM_CODE: u64 = 11;

/// A typed kind's code, its mark set first (`crate::format`'s `TYPED_PARAM_VERSION`).
fn typed(w: &mut Enc<'_>, code: u64) {
    WROTE_A_TYPED_PARAM.set(true);
    w.u(code);
}

/// One param of decision 0319's error: its kind's code, then its value. Codes 0..5 are format 39's (pinned in
/// `codec_tests`' goldens), code 6, a list, is format 43's (`crate::format`'s `LIST_VERSION`, LAZY: the writer
/// stamps it by the first record that writes one): the row `[0 items List<Ty>, 1 more B]`, each item a param of
/// any other code; and codes 7..=11 are format 45's typed kinds (`crate::format`'s `TYPED_PARAM_VERSION`, LAZY the
/// same way): 7 a symbol `S`, 8 an account `R`, 9 a mount `M`, 10 an order `O`, 11 an enum value, its vocabulary's
/// number then its code `[U, U]`. Code 3, a venue, is its code `V` as format 39 wrote a roster venue's word (0 and a
/// Name, an off-roster word an older build wrote, reads as its text). The reader refuses a list item and more than
/// [`vike_errors::MAX_LIST_ITEMS`] items. A kind past these is a FORMAT STEP, since a build that knows these refuses
/// a code it does not.
impl JournalCodec for vike_errors::ParamValue {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        // the `List` variant is named in full: `List` here is the field codec's marker
        use vike_errors::ParamValue::{Account, Enum, Error, Float, Int, Mount, Order, Symbol};
        use vike_errors::ParamValue::{Text, Uint, Venue};
        match self {
            Int(n) => {
                w.u(0);
                <I as Put<i64>>::put(n, w)
            }
            Uint(n) => {
                w.u(1);
                <U as Put<u64>>::put(n, w)
            }
            Float(n) => {
                w.u(2);
                <F as Put<f64>>::put(n, w)
            }
            Venue(code) => {
                w.u(3);
                w.u(u64::from(*code));
                Ok(())
            }
            Text(text) => {
                w.u(4);
                <Txt as Put<str>>::put(&text.written(), w)
            }
            Error(code) => {
                w.u(5);
                code.written().put_coded(w)
            }
            vike_errors::ParamValue::List(list) => {
                WROTE_A_LIST.set(true);
                w.u(LIST_CODE);
                let (items, more) = list.written();
                super::wire::put_row!(w; List<Ty> => &items[..], B => &more);
                Ok(())
            }
            Symbol(name) => {
                typed(w, SYMBOL_CODE);
                <S as Put<str>>::put(&name.written(), w)
            }
            Account(word) => {
                typed(w, ACCOUNT_CODE);
                <R as Put<str>>::put(&word.written(), w)
            }
            Mount(name) => {
                typed(w, MOUNT_CODE);
                <M as Put<str>>::put(&name.written(), w)
            }
            Order(id) => {
                typed(w, ORDER_CODE);
                <O as Put<str>>::put(&id.written(), w)
            }
            Enum(vike_errors::EnumCode(ty, code)) => {
                typed(w, ENUM_CODE);
                w.u(u64::from(*ty));
                w.u(u64::from(*code));
                Ok(())
            }
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        use vike_errors::ParamValue::{self, Float, Int, Uint};
        fn list(r: &mut Dec<'_>) -> CodecResult<(Vec<ListedParam>, bool)> {
            Ok(super::wire::get_row!(r; List<Ty>, B))
        }
        let small = |n: u64| u16::try_from(n).map_err(|_| CodecError::UnknownCode);
        Ok(match r.u()? {
            0 => Int(<I as Get<i64>>::get(r)?),
            1 => Uint(<U as Get<u64>>::get(r)?),
            2 => Float(<F as Get<f64>>::get(r)?),
            // a venue's code; 0 and a Name is a word off the roster an older build wrote, kept as its text
            3 => match r.u()? {
                0 => ParamValue::text(&<super::fields::N as Get<String>>::get(r)?),
                code => ParamValue::Venue(u8::try_from(code).map_err(|_| CodecError::UnknownCode)?),
            },
            4 => ParamValue::text(&<Txt as Get<String>>::get(r)?),
            5 => ParamValue::error(vike_errors::ErrorCode::get_coded(r)?),
            LIST_CODE => {
                let (items, more) = list(r)?;
                let items: Vec<ParamValue> = items.into_iter().map(|item| item.0).collect();
                ParamValue::list(&items, more).ok_or(CodecError::Refused)?
            }
            SYMBOL_CODE => ParamValue::symbol(&<S as Get<String>>::get(r)?),
            ACCOUNT_CODE => ParamValue::account(&<R as Get<String>>::get(r)?),
            MOUNT_CODE => ParamValue::mount(&<M as Get<String>>::get(r)?),
            ORDER_CODE => {
                ParamValue::order(<O as Get<vike_model::OrderClientId>>::get(r)?.as_str())
            }
            ENUM_CODE => {
                let ty = small(r.u()?)?;
                ParamValue::Enum(vike_errors::EnumCode(ty, small(r.u()?)?))
            }
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

impl JournalCodec for Ingest {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            Ingest::Event(event) => {
                w.u(0);
                event.put_coded(w)
            }
            Ingest::GatewayEvent(gateway) => {
                w.u(1);
                gateway.put_coded(w)
            }
            Ingest::Command(command) => {
                w.u(4);
                command.put_coded(w)
            }
            Ingest::Watchdog => {
                w.u(11);
                Ok(())
            }
            Ingest::TradeLink(_)
            | Ingest::TradingStatusFact(_)
            | Ingest::Market
            | Ingest::BarSeed(_)
            | Ingest::BarClose(_)
            | Ingest::CountBarClose { .. }
            | Ingest::CountBarSeed { .. }
            | Ingest::Quote(_)
            | Ingest::Trade(_)
            | Ingest::Book(_)
            | Ingest::StreamStatus(_)
            | Ingest::Flow(_)
            | Ingest::DataDelay(_)
            | Ingest::FundingRate(_)
            | Ingest::Accounts(_)
            | Ingest::MountReply(_)
            | Ingest::PerpMetricSeed(_)
            | Ingest::BarFill(_) => Err(CodecError::Refused),
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => Ingest::Event(Event::get_coded(r)?),
            1 => Ingest::GatewayEvent(Box::new(JournalCodec::get_coded(r)?)),
            4 => Ingest::Command(Command::get_coded(r)?),
            11 => Ingest::Watchdog,
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

impl JournalCodec for Command {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            Command::Order(intent) => {
                w.u(0);
                intent.put_coded(w)
            }
            Command::OrderOn(routed) => {
                w.u(1);
                routed.put_coded(w)
            }
            Command::Emulated(step) => {
                w.u(2);
                step.put_coded(w)
            }
            Command::Rebalance(step) => {
                w.u(3);
                step.put_coded(w)
            }
            Command::UpdateParams(update) => {
                w.u(4);
                update.put_coded(w)
            }
            Command::SetTradingState(state) => {
                w.u(5);
                state.put_coded(w)
            }
            Command::SetAccountTradingState { route_key, state } => {
                w.u(6);
                put_row!(w; R => route_key, Ty => state);
                Ok(())
            }
            Command::HoldAccount { route_key, hold } => {
                w.u(7);
                put_row!(w; R => route_key, B => hold);
                Ok(())
            }
            Command::SetMargin(update) => {
                w.u(9);
                update.put_coded(w)
            }
            Command::AdmitSymbol(admission) => {
                w.u(10);
                admission.put_coded(w)
            }
            Command::ReconcileReports(reports) => {
                w.u(11);
                reports.put_coded(w)
            }
            Command::ConfirmReconcile(id) => {
                w.u(12);
                w.u(*id);
                Ok(())
            }
            Command::Shutdown => {
                w.u(18);
                Ok(())
            }
            // what no build journals (`Command::journaled_never`, the one list; the core asks it too)
            never => {
                debug_assert!(never.journaled_never(), "a command the core journals has no code");
                Err(CodecError::Refused)
            }
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => Command::Order(OrderIntent::get_coded(r)?),
            1 => Command::OrderOn(Box::new(JournalCodec::get_coded(r)?)),
            2 => Command::Emulated(Box::new(JournalCodec::get_coded(r)?)),
            3 => Command::Rebalance(Box::new(JournalCodec::get_coded(r)?)),
            4 => Command::UpdateParams(Box::new(JournalCodec::get_coded(r)?)),
            5 => Command::SetTradingState(JournalCodec::get_coded(r)?),
            6 => {
                let (route_key, state) = get_row!(r; R, Ty);
                Command::SetAccountTradingState { route_key, state }
            }
            7 => {
                let (route_key, hold) = get_row!(r; R, B);
                Command::HoldAccount { route_key, hold }
            }
            9 => Command::SetMargin(Box::new(JournalCodec::get_coded(r)?)),
            10 => Command::AdmitSymbol(Box::new(JournalCodec::get_coded(r)?)),
            11 => Command::ReconcileReports(Box::new(JournalCodec::get_coded(r)?)),
            12 => Command::ConfirmReconcile(r.u()?),
            18 => Command::Shutdown,
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// `Event::TABLE` order: the payload's row after the code.
macro_rules! event_codes {
    ($($variant:ident = $code:literal),* $(,)?) => {
        impl JournalCodec for Event {
            fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
                match self {
                    $(Event::$variant(payload) => {
                        w.u($code);
                        payload.put_coded(w)
                    })*
                }
            }
            fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
                Ok(match r.u()? {
                    $($code => Event::$variant(JournalCodec::get_coded(r)?),)*
                    _ => return Err(CodecError::UnknownCode),
                })
            }
        }
    };
}

event_codes! {
    Fill = 0, OrderSubmitted = 1, OrderAccepted = 2, OrderRejected = 3, OrderDenied = 4, OrderTriggered = 5,
    OrderPartiallyFilled = 6, OrderFilled = 7, OrderCanceled = 8, OrderExpired = 9, OrderLiquidated = 10,
    OrderModified = 11, PositionOpened = 12, PositionChanged = 13, PositionClosed = 14, AccountState = 15,
    Funding = 16, PositionLiquidated = 17, OrderCancelRejected = 18, OrderModifyRejected = 19, CommissionCorrection = 20,
    OrderResized = 21,
}

impl JournalCodec for OrderIntent {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            OrderIntent::Submit(request) => {
                w.u(0);
                request.put_coded(w)
            }
            OrderIntent::SubmitBatch(requests) => {
                w.u(1);
                <List<Ty> as Put<Vec<_>>>::put(requests, w)
            }
            OrderIntent::Cancel(id) => {
                w.u(2);
                <O as Put<_>>::put(id, w)
            }
            OrderIntent::CancelBatch(ids) => {
                w.u(3);
                <List<O> as Put<Vec<_>>>::put(ids, w)
            }
            OrderIntent::Modify { order_client_id, new_qty, new_price, new_trigger_price } => {
                w.u(4);
                put_row!(w; O => order_client_id, Opt<F> => new_qty, Opt<F> => new_price, Opt<F> => new_trigger_price);
                Ok(())
            }
            OrderIntent::Confirm(id) => {
                w.u(5);
                <O as Put<_>>::put(id, w)
            }
            OrderIntent::MassCancel { venue, symbol, account } => {
                w.u(6);
                put_row!(w; Opt<V> => venue, Opt<S> => symbol, Opt<A> => account);
                Ok(())
            }
            OrderIntent::Flatten { venue, symbol, account } => {
                w.u(7);
                put_row!(w; V => venue, S => symbol, Opt<A> => account);
                Ok(())
            }
            OrderIntent::MarketExit { venue, account } => {
                w.u(8);
                put_row!(w; Opt<V> => venue, Opt<A> => account);
                Ok(())
            }
            OrderIntent::Bracket(spec) => {
                w.u(9);
                spec.put_coded(w)
            }
            OrderIntent::ArmConditional(spec) => {
                w.u(10);
                spec.put_coded(w)
            }
            OrderIntent::DisarmConditional { arm_id } => {
                w.u(11);
                put_row!(w; O => arm_id);
                Ok(())
            }
            OrderIntent::Combo(spec) => {
                w.u(12);
                spec.put_coded(w)
            }
            OrderIntent::OrderList(spec) => {
                w.u(13);
                spec.put_coded(w)
            }
            OrderIntent::Exercise(spec) => {
                w.u(14);
                spec.put_coded(w)
            }
            OrderIntent::Rebalance(request) => {
                w.u(15);
                request.put_coded(w)
            }
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => OrderIntent::Submit(<Bx<Ty> as Get<_>>::get(r)?),
            1 => OrderIntent::SubmitBatch(<List<Ty> as Get<_>>::get(r)?),
            2 => OrderIntent::Cancel(<O as Get<_>>::get(r)?),
            3 => OrderIntent::CancelBatch(<List<O> as Get<_>>::get(r)?),
            4 => {
                let (order_client_id, new_qty, new_price, new_trigger_price) =
                    get_row!(r; O, Opt<F>, Opt<F>, Opt<F>);
                OrderIntent::Modify { order_client_id, new_qty, new_price, new_trigger_price }
            }
            5 => OrderIntent::Confirm(<O as Get<_>>::get(r)?),
            6 => {
                let (venue, symbol, account) = get_row!(r; Opt<V>, Opt<S>, Opt<A>);
                OrderIntent::MassCancel { venue, symbol, account }
            }
            7 => {
                let (venue, symbol, account) = get_row!(r; V, S, Opt<A>);
                OrderIntent::Flatten { venue, symbol, account }
            }
            8 => {
                let (venue, account) = get_row!(r; Opt<V>, Opt<A>);
                OrderIntent::MarketExit { venue, account }
            }
            9 => OrderIntent::Bracket(Box::new(JournalCodec::get_coded(r)?)),
            10 => OrderIntent::ArmConditional(JournalCodec::get_coded(r)?),
            11 => {
                let (arm_id,) = get_row!(r; O);
                OrderIntent::DisarmConditional { arm_id }
            }
            12 => OrderIntent::Combo(Box::new(JournalCodec::get_coded(r)?)),
            13 => OrderIntent::OrderList(Box::new(JournalCodec::get_coded(r)?)),
            14 => OrderIntent::Exercise(Box::new(JournalCodec::get_coded(r)?)),
            15 => OrderIntent::Rebalance(Box::new(JournalCodec::get_coded(r)?)),
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// 0 Child (the intent), 1 End.
impl JournalCodec for EmulatedVerb {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            EmulatedVerb::Child(intent) => {
                w.u(0);
                intent.put_coded(w)
            }
            EmulatedVerb::End(end) => {
                w.u(1);
                end.put_coded(w)
            }
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => EmulatedVerb::Child(JournalCodec::get_coded(r)?),
            1 => EmulatedVerb::End(JournalCodec::get_coded(r)?),
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// The cause a law end written in WORDS before its cause reads as: code 0, the reader's own (no producer states it),
/// its words dropped (the owner's Q1 of 2026-12-12: no field keeps an old record's words).
fn cause_before_the_field() -> CancelCause {
    CancelCause::of_code(0)
}

/// 0 Filled; 1 Canceled in WORDS (format 39's, READ only: [`cause_before_the_field`], no error); 2 Canceled (format 41,
/// SPEC_NO_TEXT §3.4): `row(cause, ?error)`, the cause absent while `Unstated` ([`Cause`]). A v40 build refuses code
/// 2 (`UnknownCode`), so the record is stamped 41 (`crate::format`'s `LAW_END_VERSION`).
impl JournalCodec for EmulatedEnd {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            EmulatedEnd::Filled => {
                w.u(0);
                Ok(())
            }
            EmulatedEnd::Canceled { cause, error } => {
                w.u(2);
                put_row!(w; Cause => cause, Opt<Ty> => error);
                Ok(())
            }
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => EmulatedEnd::Filled,
            1 => {
                let _words: String = <Txt as Get<String>>::get(r)?;
                EmulatedEnd::Canceled { cause: cause_before_the_field(), error: None }
            }
            2 => {
                let (cause, error) = get_row!(r; Cause, Opt<Ty>);
                EmulatedEnd::Canceled { cause, error }
            }
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// 0 State (the law's document, a Blob), 1 Children, 2 End: `row(?why, ?cause, ?error)`, 3 State as its law's row
/// (format 44, `crate::codec::laws`: written for every state a `RebalanceLaw` row states, code 0 for any other
/// document; a v43 build refuses code 3, so the step is stamped 44, `crate::format`'s `LAW_ROW_VERSION`). `Filled` writes the one-position row it
/// always did (`why` absent); `Canceled` (format 41, SPEC_NO_TEXT §3.4) writes the cause's code PRESENT at position 1
/// (an `Unstated` one too, so no `Canceled` reads back `Filled`) and its error at 2, never `why`, which a record from
/// before the cause held its words in and reads as [`cause_before_the_field`] with no error. A v40 build skips
/// positions 1 and 2 and reads such an end as `Filled`, so it is stamped 41 (`crate::format`'s `LAW_END_VERSION`).
impl JournalCodec for RebalanceVerb {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            RebalanceVerb::State(state) => match super::laws::rebalance_row(state) {
                Some(law) => {
                    w.u(3);
                    law.put_coded(w)
                }
                None => {
                    w.u(0);
                    <Blob as Put<serde_json::Value>>::put(state, w)
                }
            },
            RebalanceVerb::Children(children) => {
                w.u(1);
                <List<Ty> as Put<Vec<_>>>::put(children, w)
            }
            RebalanceVerb::End(RebalanceEnd::Filled) => {
                w.u(2);
                put_row!(w; Opt<Txt> => &None::<String>);
                Ok(())
            }
            RebalanceVerb::End(RebalanceEnd::Canceled { cause, error }) => {
                w.u(2);
                let code = Some(u64::from(cause.code()));
                put_row!(w; Opt<Txt> => &None::<String>, Opt<U> => &code, Opt<Ty> => error);
                Ok(())
            }
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => RebalanceVerb::State(<Blob as Get<serde_json::Value>>::get(r)?),
            3 => RebalanceVerb::State(super::laws::rebalance_document(
                &vike_execution::rebalance::RebalanceLaw::get_coded(r)?,
            )?),
            1 => RebalanceVerb::Children(<List<Ty> as Get<_>>::get(r)?),
            2 => {
                let (why, code, error) = get_row!(r; Opt<Txt>, Opt<U>, Opt<Ty>);
                let (why, code): (Option<String>, Option<u64>) = (why, code);
                RebalanceVerb::End(match (code, why) {
                    (Some(code), _) => {
                        RebalanceEnd::Canceled { cause: CancelCause::of_code(code), error }
                    }
                    (None, Some(_words)) => {
                        RebalanceEnd::Canceled { cause: cause_before_the_field(), error: None }
                    }
                    (None, None) => RebalanceEnd::Filled,
                })
            }
            _ => return Err(CodecError::UnknownCode),
        })
    }
}
