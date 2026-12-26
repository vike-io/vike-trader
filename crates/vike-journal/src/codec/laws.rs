//! A LAW's saved state as POSITIONAL ROWS (journal format 44, the strings audit's J22): an emulated parent's
//! (`Snapshot.emulated`'s `law`, an iceberg's or a chaser's) and a rebalance's (`Snapshot.rebalances`' `law` and a
//! `vike_execution::Command::Rebalance` step's `State`). Until format 44 each was its JSON document written as msgpack
//! WITH its field names ([`super::fields::Blob`]); now it is its law's typed state written as rows, the field names gone.
//!
//! **The in-memory record keeps the JSON document** (`serde_json::Value`, which the core saves and restores a law
//! through), so the bridge is here and the core changes nothing: a document is written as a row only when it reads as
//! its law's state AND that state reads back as the same document, by the core's own two paths (an emulated law's
//! `vike_model::StrategyState`, a rebalance's `serde_json`). Any other document (`null`, a state no law reads, one
//! saved before a field) is written as it was, in the Blob position, so every record reads back exactly as written.
//!
//! **Positions**: a `Snapshot` row keeps its Blob position (written absent beside a row) and takes the row at a new
//! LAST position; a rebalance step's `State` takes the new code 3 (code 0, the Blob, is read and written for a document).
//! A build before format 44 skips the new position and reads the law as `null`, which restores a FRESH law (the whole
//! size worked again beside the live child), and refuses code 3 as an unknown code (the segment ends there). So a
//! record that holds a law's state stamps the segment 44 first (`crate::format`'s `LAW_ROW_VERSION`): such a build
//! refuses the journal at boot instead.

use serde_json::Value;
use vike_execution::emulated::OrderEmulationChildSlot;
use vike_execution::emulated::OrderEmulationUnderMinimum;
use vike_execution::emulated::chase::{OrderEmulationChaseState, OrderEmulationChaseStop};
use vike_execution::emulated::iceberg::{
    OrderEmulationIcebergState, OrderEmulationIcebergStop, OrderEmulationSliceError,
};
use vike_execution::rebalance::{RebalanceLaw, RebalancePhase};
use vike_model::{OrderType, StrategyState};

use super::fields::{B, Blob, F, I, JournalCodec, List, M, O, Opt, R, Txt, Ty, U};
use super::wire::{CodecError, CodecResult, Dec, Enc, get_row, put_row};
use crate::record::{JournalSnapshotOrderEmulation, JournalSnapshotRebalance};

/// An emulated parent's law state, typed for its row: its law's code, then the state's row. 0 an iceberg's
/// ([`OrderEmulationIcebergState`]), 1 a chaser's ([`OrderEmulationChaseState`]). Append-only, never reused.
pub(crate) enum EmulatedLawState {
    Iceberg(OrderEmulationIcebergState),
    Chase(OrderEmulationChaseState),
}

impl EmulatedLawState {
    /// `doc`, the saved document of a parent whose request is `pegged` or not (a pegged parent is chased, any other
    /// an iceberg: `vike_core`'s emulator restores it by the same rule), typed for its row; `None` when it is no state
    /// of that law, or does not read back as itself (it is then written as the document).
    fn of(pegged: bool, doc: &Value) -> Option<Self> {
        if doc.is_null() {
            return None;
        }
        let saved = StrategyState::from_json_value(doc);
        let state = if pegged {
            EmulatedLawState::Chase(saved.read().ok()?)
        } else {
            EmulatedLawState::Iceberg(saved.read().ok()?)
        };
        (state.document().ok()? == *doc).then_some(state)
    }

    /// The document the law saves for this state (`vike_execution::emulated::OrderEmulationLaw::saved`'s path).
    fn document(&self) -> Result<Value, String> {
        match self {
            EmulatedLawState::Iceberg(state) => StrategyState::of(state)?.to_json_value(),
            EmulatedLawState::Chase(state) => StrategyState::of(state)?.to_json_value(),
        }
    }
}

impl JournalCodec for EmulatedLawState {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            EmulatedLawState::Iceberg(state) => {
                w.u(0);
                state.put_coded(w)
            }
            EmulatedLawState::Chase(state) => {
                w.u(1);
                state.put_coded(w)
            }
        }
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => EmulatedLawState::Iceberg(JournalCodec::get_coded(r)?),
            1 => EmulatedLawState::Chase(JournalCodec::get_coded(r)?),
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// `doc`, a rebalance's saved document, typed for its row; `None` when it is no [`RebalanceLaw`] or does not read
/// back as itself (it is then written as the document). The core's own path: [`RebalanceLaw::from_document`] and
/// [`RebalanceLaw::to_document`] (a law that does not encode is `Null` there, never equal to a non-null `doc`).
pub(crate) fn rebalance_row(doc: &Value) -> Option<RebalanceLaw> {
    if doc.is_null() {
        return None;
    }
    let law = RebalanceLaw::from_document(doc)?;
    (law.to_document() == *doc).then_some(law)
}

/// The document a rebalance's row reads back as; a law that does not encode is [`CodecError::BadText`]
/// ([`RebalanceLaw::to_document`]'s `Null`: a law, a struct, encodes as an object or not at all).
pub(crate) fn rebalance_document(law: &RebalanceLaw) -> CodecResult<Value> {
    let doc = law.to_document();
    if doc.is_null() { Err(CodecError::BadText) } else { Ok(doc) }
}

/// [`OrderEmulationChildSlot`]'s saved half: `[0 live, 1 price, 2 qty, 3 filled, 4 child]` (the rest of the slot is
/// this run's own and is never saved).
impl JournalCodec for OrderEmulationChildSlot {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        put_row!(w;
            B => &self.live, Opt<F> => &self.price, Opt<F> => &self.qty, F => &self.filled,
            Opt<U> => &self.child(),
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (live, price, qty, filled, child) = get_row!(r; B, Opt<F>, Opt<F>, F, Opt<U>);
        Ok(OrderEmulationChildSlot::saved(live, price, qty, filled, child))
    }
}

/// An iceberg's stop, its variant's code then its row: 0 `Cancelled`, 1 `Done` `[total]`, 2 `LeftUnderMinimum`
/// `[under]`, 3 `SliceRejected` `[error]`, 4 `SliceDenied` `[error]`, 5 `ChildPulled`, 6 `StateUnread` `[why]`,
/// 7 `SavedInWords`. Append-only, never reused.
impl JournalCodec for OrderEmulationIcebergStop {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        use OrderEmulationIcebergStop as Stop;
        match self {
            Stop::Cancelled => w.u(0),
            Stop::Done { total } => {
                w.u(1);
                put_row!(w; F => total);
            }
            Stop::LeftUnderMinimum { under } => {
                w.u(2);
                put_row!(w; Ty => under);
            }
            Stop::SliceRejected { error } => {
                w.u(3);
                put_row!(w; Ty => &error.0);
            }
            Stop::SliceDenied { error } => {
                w.u(4);
                put_row!(w; Ty => &error.0);
            }
            Stop::ChildPulled => w.u(5),
            Stop::StateUnread { why } => {
                w.u(6);
                put_row!(w; Txt => why);
            }
            Stop::SavedInWords => w.u(7),
        }
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        use OrderEmulationIcebergStop as Stop;
        Ok(match r.u()? {
            0 => Stop::Cancelled,
            1 => {
                let (total,) = get_row!(r; F);
                Stop::Done { total }
            }
            2 => {
                let (under,) = get_row!(r; Ty);
                Stop::LeftUnderMinimum { under }
            }
            3 => {
                let (error,) = get_row!(r; Ty);
                Stop::SliceRejected { error: OrderEmulationSliceError(error) }
            }
            4 => {
                let (error,) = get_row!(r; Ty);
                Stop::SliceDenied { error: OrderEmulationSliceError(error) }
            }
            5 => Stop::ChildPulled,
            6 => {
                let (why,) = get_row!(r; Txt);
                Stop::StateUnread { why }
            }
            7 => Stop::SavedInWords,
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// [`OrderEmulationChaseState`]'s row: `[0 slot, 1 heard, 2 start_position, 3 first_price, 4 started_ms, 5 ended in
/// words, 6 ended]`. Position 5 is RETIRED since format 46 (`crate::format`'s `CHASE_STOP_VERSION`): written absent for
/// ever, and words a build before wrote there read as [`OrderEmulationChaseStop::SavedInWords`] (the owner's Q1 of
/// 2026-12-12: it stays stopped, its words dropped). Position 6 is the typed stop.
impl JournalCodec for OrderEmulationChaseState {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let OrderEmulationChaseState {
            slot,
            heard,
            start_position,
            first_price,
            started_ms,
            ended,
        } = self;
        put_row!(w;
            Ty => slot, F => heard, Opt<F> => start_position, Opt<F> => first_price, Opt<I> => started_ms,
            Opt<Txt> => &RETIRED_ENDED_WORDS, Opt<Ty> => ended,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (slot, heard, start_position, first_price, started_ms, words, ended): (
            _,
            _,
            _,
            _,
            _,
            Option<String>,
            Option<OrderEmulationChaseStop>,
        ) = get_row!(r; Ty, F, Opt<F>, Opt<F>, Opt<I>, Opt<Txt>, Opt<Ty>);
        let ended = ended.or(words.map(|_| OrderEmulationChaseStop::SavedInWords));
        Ok(OrderEmulationChaseState { slot, heard, start_position, first_price, started_ms, ended })
    }
}

/// The chaser's retired words position (5), written absent.
const RETIRED_ENDED_WORDS: Option<String> = None;

/// A chaser's stop, its variant's code then its row: 0 `Done` `[filled, qty]`, 1 `TimedOut` `[limit_ms, filled, qty]`,
/// 2 `PastMaxChase` `[max, price, against, first, filled, qty]`, 3 `LeftUnderMinimum` `[under, filled, qty]`,
/// 4 `ChildRejected` `[error, filled, qty]`, 5 `ChildDenied` `[error, filled, qty]`, 6 `ChildPulled` `[filled, qty]`,
/// 7 `StateUnread` `[why]`, 8 `SavedInWords`. Append-only, never reused.
impl JournalCodec for OrderEmulationChaseStop {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        use OrderEmulationChaseStop as Stop;
        match self {
            Stop::Done { filled, qty } => {
                w.u(0);
                put_row!(w; F => filled, F => qty);
            }
            Stop::TimedOut { limit_ms, filled, qty } => {
                w.u(1);
                put_row!(w; I => limit_ms, F => filled, F => qty);
            }
            Stop::PastMaxChase { max, price, against, first, filled, qty } => {
                w.u(2);
                put_row!(w; F => max, F => price, F => against, F => first, F => filled, F => qty);
            }
            Stop::LeftUnderMinimum { under, filled, qty } => {
                w.u(3);
                put_row!(w; Ty => under, F => filled, F => qty);
            }
            Stop::ChildRejected { error, filled, qty } => {
                w.u(4);
                put_row!(w; Ty => &error.0, F => filled, F => qty);
            }
            Stop::ChildDenied { error, filled, qty } => {
                w.u(5);
                put_row!(w; Ty => &error.0, F => filled, F => qty);
            }
            Stop::ChildPulled { filled, qty } => {
                w.u(6);
                put_row!(w; F => filled, F => qty);
            }
            Stop::StateUnread { why } => {
                w.u(7);
                put_row!(w; Txt => why);
            }
            Stop::SavedInWords => w.u(8),
        }
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        use OrderEmulationChaseStop as Stop;
        Ok(match r.u()? {
            0 => {
                let (filled, qty) = get_row!(r; F, F);
                Stop::Done { filled, qty }
            }
            1 => {
                let (limit_ms, filled, qty) = get_row!(r; I, F, F);
                Stop::TimedOut { limit_ms, filled, qty }
            }
            2 => {
                let (max, price, against, first, filled, qty) = get_row!(r; F, F, F, F, F, F);
                Stop::PastMaxChase { max, price, against, first, filled, qty }
            }
            3 => {
                let (under, filled, qty) = get_row!(r; Ty, F, F);
                Stop::LeftUnderMinimum { under, filled, qty }
            }
            4 => {
                let (error, filled, qty) = get_row!(r; Ty, F, F);
                Stop::ChildRejected { error: OrderEmulationSliceError(error), filled, qty }
            }
            5 => {
                let (error, filled, qty) = get_row!(r; Ty, F, F);
                Stop::ChildDenied { error: OrderEmulationSliceError(error), filled, qty }
            }
            6 => {
                let (filled, qty) = get_row!(r; F, F);
                Stop::ChildPulled { filled, qty }
            }
            7 => {
                let (why,) = get_row!(r; Txt);
                Stop::StateUnread { why }
            }
            8 => Stop::SavedInWords,
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// Why an iceberg's remainder cannot go out: 0 `Size` `[qty, min_qty]`, 1 `Notional` `[qty, price, notional,
/// min_notional]`.
impl JournalCodec for OrderEmulationUnderMinimum {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        match self {
            OrderEmulationUnderMinimum::Size { qty, min_qty } => {
                w.u(0);
                put_row!(w; F => qty, F => min_qty);
            }
            OrderEmulationUnderMinimum::Notional { qty, price, notional, min_notional } => {
                w.u(1);
                put_row!(w; F => qty, F => price, F => notional, F => min_notional);
            }
        }
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => {
                let (qty, min_qty) = get_row!(r; F, F);
                OrderEmulationUnderMinimum::Size { qty, min_qty }
            }
            1 => {
                let (qty, price, notional, min_notional) = get_row!(r; F, F, F, F);
                OrderEmulationUnderMinimum::Notional { qty, price, notional, min_notional }
            }
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// Where a rebalance stands: 0 `Clearing`, 1 `Reducing`, 2 `Increasing`.
impl JournalCodec for RebalancePhase {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        w.u(match self {
            RebalancePhase::Clearing => 0,
            RebalancePhase::Reducing => 1,
            RebalancePhase::Increasing => 2,
        });
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        Ok(match r.u()? {
            0 => RebalancePhase::Clearing,
            1 => RebalancePhase::Reducing,
            2 => RebalancePhase::Increasing,
            _ => return Err(CodecError::UnknownCode),
        })
    }
}

/// [`JournalSnapshotOrderEmulation`]'s row: `[0 route_key, 1 mount_id, 2 request, 3 child, 4 child_id, 5 children,
/// 6 filled, 7 average_price, 8 child_qty, 9 child_filled, 10 law as its document, 11 law as its row]`: 10 is written
/// only for a document no law's row states, 11 since format 44 for every other ([`EmulatedLawState`]).
impl JournalCodec for JournalSnapshotOrderEmulation {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let JournalSnapshotOrderEmulation {
            route_key,
            mount_id,
            request,
            child,
            child_id,
            children,
            filled,
            average_price,
            child_qty,
            child_filled,
            law,
        } = self;
        let row = EmulatedLawState::of(request.order_type == OrderType::Pegged, law);
        let null = Value::Null;
        let doc = if row.is_some() { &null } else { law };
        put_row!(w;
            R => route_key, Opt<M> => mount_id, Ty => request, Opt<O> => child, Opt<U> => child_id,
            List<O> => children, F => filled, F => average_price, F => child_qty, F => child_filled, Blob => doc,
            Opt<Ty> => &row,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (
            route_key,
            mount_id,
            request,
            child,
            child_id,
            children,
            filled,
            average_price,
            child_qty,
            child_filled,
            doc,
            row,
        ): (_, _, _, _, _, _, _, _, _, _, Value, Option<EmulatedLawState>) = get_row!(r;
            R, Opt<M>, Ty, Opt<O>, Opt<U>, List<O>, F, F, F, F, Blob, Opt<Ty>,
        );
        let law = match row {
            Some(state) => state.document().map_err(|_| CodecError::BadText)?,
            None => doc,
        };
        Ok(JournalSnapshotOrderEmulation {
            route_key,
            mount_id,
            request,
            child,
            child_id,
            children,
            filled,
            average_price,
            child_qty,
            child_filled,
            law,
        })
    }
}

/// [`JournalSnapshotRebalance`]'s row: `[0 mount_id, 1 label, 2 id, 3 law as its document, 4 children, 5 law as its
/// row]`: 3 is written only for a document that is no [`RebalanceLaw`]'s row, 5 since format 44 for every other.
impl JournalCodec for JournalSnapshotRebalance {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        let JournalSnapshotRebalance { mount_id, label, id, law, children } = self;
        let row = rebalance_row(law);
        let null = Value::Null;
        let doc = if row.is_some() { &null } else { law };
        put_row!(w;
            M => mount_id, Txt => label, Opt<U> => id, Blob => doc, List<Ty> => children, Opt<Ty> => &row,
        );
        Ok(())
    }
    fn get_coded(r: &mut Dec<'_>) -> CodecResult<Self> {
        let (mount_id, label, id, doc, children, row): (_, _, _, Value, _, Option<RebalanceLaw>) =
            get_row!(r; M, Txt, Opt<U>, Blob, List<Ty>, Opt<Ty>);
        let law = match row {
            Some(law) => rebalance_document(&law)?,
            None => doc,
        };
        Ok(JournalSnapshotRebalance { mount_id, label, id, law, children })
    }
}
