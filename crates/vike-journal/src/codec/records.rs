//! A typed FRAME PAYLOAD (journal format 39, decision 0316): a record, or a dictionary frame.
//!
//! | payload | bytes |
//! |---|---|
//! | record | `0xC1, code, sequence:u, now_ms:i, body:row` |
//! | `Snapshot` | `0xC1, 1, sequence:u, now_ms:i, count:u, entries…, body:row`: its OWN dictionary, numbered from 1 |
//! | dictionary frame | `0xC1, 0xFF, count:u, (kind:u8, id:u, len:u, UTF-8) × count`: no sequence, no record |
//!
//! `0xC1` is msgpack's never-used byte and never `{`, so no payload of an older format starts with it; the segment's
//! header version decides the codec and this byte is the belt. `sequence` and `now_ms` lead every record, so a reader
//! that needs only them ([`record_head`]: the prune, the execution stream's hold, the writer's resume) reads no body
//! and no dictionary.
//!
//! A record's words resolve through its segment's dictionary as it stands where the record is; a `Snapshot`'s through
//! its own entries ONLY, so the boot, which reads the newest `Snapshot` first, needs nothing before it.

use vike_model::orders::client_id::OrderSessions;

use super::dictionary::SegmentDictionary;
use super::fields::{F, H8, Hex16, I, List, M, N, O, Opt, OptRef, Pair, R, S, Tup3, Txt, Ty, U, V};
use super::wire::{CodecError, CodecResult, Dec, Enc, get_row, put_row};
use crate::record::{JournalRecord, JournalRecordRef};

/// The first byte of every typed payload.
pub(crate) const TYPED_MARK: u8 = 0xC1;
/// The second byte of a dictionary frame (a record's is its code, 0..=19).
pub(crate) const DICTIONARY_FRAME: u8 = 0xFF;
/// `JournalRecord::Snapshot`'s code.
pub(crate) const SNAPSHOT_CODE: u8 = 1;

/// The record codes, `JournalRecord`'s variants in declaration order. `SharedCloseTimeout` keeps 11 and is never
/// written: no build has journaled one since format 36, so no typed segment holds one.
fn code_of(record: &JournalRecordRef<'_>) -> CodecResult<u8> {
    Ok(match record {
        JournalRecordRef::Command { .. } => 0,
        JournalRecordRef::Snapshot { .. } => SNAPSHOT_CODE,
        JournalRecordRef::StrategySubmit { .. } => 2,
        JournalRecordRef::MintedSubmit { .. } => 3,
        JournalRecordRef::PortfolioSnapshot { .. } => 4,
        JournalRecordRef::OrderEmulationArmed { .. } => 5,
        JournalRecordRef::OrderEmulationFire { .. } => 6,
        JournalRecordRef::OrderEmulationDisarmed { .. } => 7,
        JournalRecordRef::MarginCallLiquidate { .. } => 8,
        JournalRecordRef::GtdExpire { .. } => 9,
        #[cfg(any(test, feature = "test-support"))]
        JournalRecordRef::ScheduleFire { .. } => 10,
        #[cfg(any(test, feature = "test-support"))]
        JournalRecordRef::SharedCloseTimeout { .. } => return Err(CodecError::Refused),
        JournalRecordRef::MomentTimeout { .. } => 12,
        JournalRecordRef::StrategyFileMounted { .. } => 13,
        JournalRecordRef::Forecast { .. } => 14,
        JournalRecordRef::ExecutionReport { .. } => 15,
        JournalRecordRef::ExecutionReportsUnverified { .. } => 16,
        JournalRecordRef::PositionSnapshot { .. } => 17,
        JournalRecordRef::DeniedRepeat { .. } => 18,
        JournalRecordRef::OrderTakeClose { .. } => 19,
    })
}

fn sequence_and_now(record: &JournalRecordRef<'_>) -> (u64, i64) {
    match record {
        JournalRecordRef::Command { sequence, now_ms, .. }
        | JournalRecordRef::Snapshot { sequence, now_ms, .. }
        | JournalRecordRef::StrategySubmit { sequence, now_ms, .. }
        | JournalRecordRef::MintedSubmit { sequence, now_ms, .. }
        | JournalRecordRef::PortfolioSnapshot { sequence, now_ms, .. }
        | JournalRecordRef::OrderEmulationArmed { sequence, now_ms, .. }
        | JournalRecordRef::OrderEmulationFire { sequence, now_ms, .. }
        | JournalRecordRef::OrderEmulationDisarmed { sequence, now_ms, .. }
        | JournalRecordRef::MarginCallLiquidate { sequence, now_ms, .. }
        | JournalRecordRef::GtdExpire { sequence, now_ms, .. }
        | JournalRecordRef::MomentTimeout { sequence, now_ms, .. }
        | JournalRecordRef::StrategyFileMounted { sequence, now_ms, .. }
        | JournalRecordRef::Forecast { sequence, now_ms, .. }
        | JournalRecordRef::ExecutionReport { sequence, now_ms, .. }
        | JournalRecordRef::ExecutionReportsUnverified { sequence, now_ms, .. }
        | JournalRecordRef::PositionSnapshot { sequence, now_ms, .. }
        | JournalRecordRef::DeniedRepeat { sequence, now_ms, .. }
        | JournalRecordRef::OrderTakeClose { sequence, now_ms, .. } => (*sequence, *now_ms),
        #[cfg(any(test, feature = "test-support"))]
        JournalRecordRef::ScheduleFire { sequence, now_ms, .. }
        | JournalRecordRef::SharedCloseTimeout { sequence, now_ms, .. } => (*sequence, *now_ms),
    }
}

/// Appends `record`'s typed payload to `out`. Its words resolve through `dict`, the segment's table; a word it names
/// first is defined there and stays pending for [`encode_dictionary_frame`], which the writer puts BEFORE this record.
/// A `Snapshot` defines nothing in `dict`: it carries its own entries. On an error nothing is appended and nothing
/// defined. Its order keys render through `sessions` (the writer's core's table): with none, a record that names an
/// order is refused. Whether it wrote a list param is `crate::codec::enums`' `wrote_a_list` after it.
pub(crate) fn encode_record(
    out: &mut Vec<u8>,
    record: &JournalRecordRef<'_>,
    dict: &mut SegmentDictionary,
    sessions: Option<&OrderSessions>,
) -> CodecResult<()> {
    super::enums::clear_list_mark();
    let (out_len, dict_len) = (out.len(), dict.len());
    let result = encode_into(out, record, dict, sessions);
    if result.is_err() {
        out.truncate(out_len);
        dict.truncate(dict_len);
    }
    result
}

fn encode_into(
    out: &mut Vec<u8>,
    record: &JournalRecordRef<'_>,
    dict: &mut SegmentDictionary,
    sessions: Option<&OrderSessions>,
) -> CodecResult<()> {
    let code = code_of(record)?;
    let (sequence, now_ms) = sequence_and_now(record);
    out.push(TYPED_MARK);
    out.push(code);
    if let JournalRecordRef::Snapshot { .. } = record {
        // the body first, into its own table, then the table's entries ahead of it
        let mut local = SegmentDictionary::default();
        let mut body = Vec::new();
        put_body(&mut Enc { out: &mut body, dict: &mut local, sessions }, record)?;
        let w = &mut Enc { out, dict: &mut local, sessions };
        w.u(sequence);
        w.i(now_ms);
        local_entries(w);
        w.raw(&body);
        return Ok(());
    }
    let w = &mut Enc { out, dict, sessions };
    w.u(sequence);
    w.i(now_ms);
    put_body(w, record)
}

/// Writes the `Snapshot`'s own table (its `dict`) as `count:u` + entries.
fn local_entries(w: &mut Enc<'_>) {
    let mut entries = Vec::new();
    w.dict.take_new(&mut Enc {
        out: &mut entries,
        dict: &mut SegmentDictionary::default(),
        sessions: None,
    });
    w.raw(&entries);
}

fn put_body(w: &mut Enc<'_>, record: &JournalRecordRef<'_>) -> CodecResult<()> {
    match record {
        JournalRecordRef::Command { message, .. } => put_row!(w; Ty => *message),
        JournalRecordRef::Snapshot {
            engines,
            order_client_id_session,
            order_client_id_sequence,
            arm_sequence,
            order_emulation_arms,
            contingencies,
            mount_attribution,
            gateway_cursors,
            held_releases,
            recent_order_client_ids,
            emulated,
            closed_trades,
            awaiting_engines,
            order_client_id_mounts,
            order_client_id_past_sessions,
            rebalances,
            mount_pnl_peaks,
            takes,
            modifies,
            hash,
            ..
        } => put_row!(w;
            List<Ty> => *engines,
            N => *order_client_id_session,
            U => order_client_id_sequence,
            Opt<U> => &Some(*arm_sequence),
            List<Ty> => *order_emulation_arms,
            List<Ty> => *contingencies,
            List<Ty> => *mount_attribution,
            List<Pair<R, Ty>> => *gateway_cursors,
            List<Ty> => *held_releases,
            List<Pair<O, I>> => *recent_order_client_ids,
            List<Ty> => *emulated,
            List<Ty> => *closed_trades,
            List<Ty> => *awaiting_engines,
            List<Pair<O, M>> => *order_client_id_mounts,
            List<Pair<N, U>> => *order_client_id_past_sessions,
            List<Ty> => *rebalances,
            H8 => hash,
            // position 17 (the account rules' peaks, `JournalRecord::Snapshot`'s `mount_pnl_peaks`): absent while empty
            List<Pair<M, F>> => *mount_pnl_peaks,
            // position 18 (format 48, `JournalRecord::Snapshot`'s `takes`): absent while empty
            List<Ty> => *takes,
            // position 19 (a cancel-first modify waiting for its old order's end): absent while empty
            List<Ty> => *modifies,
        ),
        JournalRecordRef::StrategySubmit { mount_id, intent, route_key, .. } => {
            put_row!(w; M => mount_id, Ty => *intent, Opt<R> => route_key)
        }
        JournalRecordRef::MintedSubmit { request, route_key, replaces, .. } => {
            put_row!(w; Ty => *request, Opt<R> => route_key, OptRef<O> => replaces)
        }
        JournalRecordRef::PortfolioSnapshot { sample, .. } => put_row!(w; Ty => *sample),
        JournalRecordRef::OrderEmulationArmed { arm_id, resolved, .. } => {
            put_row!(w; O => *arm_id, Ty => *resolved)
        }
        JournalRecordRef::OrderEmulationFire {
            arm_id, trigger_price, request, route_key, ..
        } => {
            put_row!(w; O => *arm_id, F => trigger_price, Ty => *request, Opt<R> => route_key)
        }
        JournalRecordRef::OrderEmulationDisarmed { arm_id, .. } => put_row!(w; O => *arm_id),
        JournalRecordRef::MarginCallLiquidate { request, mount_id, route_key, .. } => {
            put_row!(w; Ty => *request, Opt<M> => mount_id, Opt<R> => route_key)
        }
        JournalRecordRef::GtdExpire { order_client_id, engine, .. } => {
            put_row!(w; O => *order_client_id, U => engine)
        }
        #[cfg(any(test, feature = "test-support"))]
        JournalRecordRef::ScheduleFire { mount_id, tag, .. } => {
            put_row!(w; M => mount_id, Txt => *tag)
        }
        #[cfg(any(test, feature = "test-support"))]
        JournalRecordRef::SharedCloseTimeout { .. } => return Err(CodecError::Refused),
        JournalRecordRef::MomentTimeout { venue, close_ms, series, inputs, cause, .. } => {
            // position 2, the words a build before B8 wrote, is written absent
            put_row!(w;
                V => venue,
                I => close_ms,
                List<N> => &[] as &[String],
                Ty => cause,
                List<Tup3<V, S, N>> => *series,
                List<Pair<M, N>> => *inputs,
            )
        }
        JournalRecordRef::StrategyFileMounted { mount_id, strategy_file, .. } => {
            put_row!(w; M => mount_id, Ty => *strategy_file)
        }
        JournalRecordRef::Forecast { mount_id, venue, symbol, forecast, .. } => {
            put_row!(w; M => mount_id, V => venue, S => symbol, Ty => forecast)
        }
        JournalRecordRef::ExecutionReport { report, .. } => put_row!(w; Ty => *report),
        JournalRecordRef::ExecutionReportsUnverified {
            journal_id,
            after_sequence,
            through_sequence,
            from_ms,
            to_ms,
            order_client_ids,
            causes,
            ..
        } => put_row!(w;
            Hex16 => *journal_id,
            U => after_sequence,
            U => through_sequence,
            Opt<I> => from_ms,
            Opt<I> => to_ms,
            List<O> => *order_client_ids,
            // position 6, the words a record before format 44 said why in: retired, written absent
            Txt => "",
            List<Ty> => *causes,
        ),
        JournalRecordRef::PositionSnapshot { accounts, .. } => put_row!(w; List<Ty> => *accounts),
        JournalRecordRef::DeniedRepeat { repeat, .. } => put_row!(w; Ty => *repeat),
        JournalRecordRef::OrderTakeClose { take, .. } => put_row!(w; Ty => *take),
    }
    Ok(())
}

/// Appends a dictionary frame holding every word `dict` defined since its last one; `false`, and nothing appended,
/// when there is none.
pub(crate) fn encode_dictionary_frame(out: &mut Vec<u8>, dict: &mut SegmentDictionary) -> bool {
    if !dict.has_new() {
        return false;
    }
    out.push(TYPED_MARK);
    out.push(DICTIONARY_FRAME);
    let mut entries = Vec::new();
    dict.take_new(&mut Enc {
        out: &mut entries,
        dict: &mut SegmentDictionary::default(),
        sessions: None,
    });
    out.extend_from_slice(&entries);
    true
}

/// Whether `payload` is a typed dictionary frame.
pub(crate) fn is_dictionary_frame(payload: &[u8]) -> bool {
    payload.starts_with(&[TYPED_MARK, DICTIONARY_FRAME])
}

/// Whether `payload` is a typed `Snapshot`.
pub(crate) fn is_snapshot(payload: &[u8]) -> bool {
    payload.starts_with(&[TYPED_MARK, SNAPSHOT_CODE])
}

/// A record's `(sequence, now_ms)`, read off its head with no body and no dictionary; `None` for a dictionary frame.
pub(crate) fn record_head(payload: &[u8]) -> CodecResult<Option<(u64, i64)>> {
    if is_dictionary_frame(payload) {
        return Ok(None);
    }
    if payload.first() != Some(&TYPED_MARK) || payload.len() < 2 {
        return Err(CodecError::NotTyped);
    }
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&payload[2..], &empty);
    Ok(Some((r.u()?, r.i()?)))
}

/// Applies a dictionary frame to `dict` (its entries must continue its ids densely); a record payload changes nothing.
/// What a walk that does not decode records (a cold resume, the durable repair) calls on every frame it passes.
pub(crate) fn apply_dictionary_frame(
    payload: &[u8],
    dict: &mut SegmentDictionary,
) -> CodecResult<()> {
    if !is_dictionary_frame(payload) {
        return Ok(());
    }
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&payload[2..], &empty);
    dict.read_entries(&mut r)?;
    if r.remaining() != 0 {
        return Err(CodecError::NotTyped);
    }
    Ok(())
}

/// One typed payload: a dictionary frame is applied to `dict` and reads as `None`; a record is decoded through
/// `dict` (a `Snapshot` through its own entries alone), its order keys parsed into `sessions` (the reader's table).
pub(crate) fn decode_frame(
    payload: &[u8],
    dict: &mut SegmentDictionary,
    sessions: &OrderSessions,
) -> CodecResult<Option<JournalRecord>> {
    if is_dictionary_frame(payload) {
        apply_dictionary_frame(payload, dict)?;
        return Ok(None);
    }
    decode_record(payload, dict, Some(sessions)).map(Some)
}

/// A record payload decoded through `dict` (a `Snapshot` through its own entries alone), its order keys parsed into
/// `sessions` (with none, a record naming an order is refused). It must hold nothing past the record.
pub(crate) fn decode_record(
    payload: &[u8],
    dict: &SegmentDictionary,
    sessions: Option<&OrderSessions>,
) -> CodecResult<JournalRecord> {
    if payload.first() != Some(&TYPED_MARK) || payload.len() < 2 {
        return Err(CodecError::NotTyped);
    }
    let code = payload[1];
    let body = &payload[2..];
    let (record, read) = if code == SNAPSHOT_CODE {
        let empty = SegmentDictionary::default();
        let mut head = Dec::new(body, &empty);
        let sequence = head.u()?;
        let now_ms = head.i()?;
        let mut local = SegmentDictionary::default();
        local.read_entries(&mut head)?;
        let at = head.at;
        let mut r = Dec { buf: body, at, dict: &local, sessions, error_depth: 0 };
        let record = get_snapshot(&mut r, sequence, now_ms)?;
        (record, r.at)
    } else {
        let mut r = Dec { sessions, ..Dec::new(body, dict) };
        let sequence = r.u()?;
        let now_ms = r.i()?;
        let record = get_body(&mut r, code, sequence, now_ms)?;
        (record, r.at)
    };
    if read != body.len() {
        return Err(CodecError::NotTyped);
    }
    Ok(record)
}

fn get_snapshot(r: &mut Dec<'_>, sequence: u64, now_ms: i64) -> CodecResult<JournalRecord> {
    let (
        engines,
        order_client_id_session,
        order_client_id_sequence,
        arm_sequence,
        order_emulation_arms,
        contingencies,
        mount_attribution,
        gateway_cursors,
        held_releases,
        recent_order_client_ids,
        emulated,
        closed_trades,
        awaiting_engines,
        order_client_id_mounts,
        order_client_id_past_sessions,
        rebalances,
        hash,
        mount_pnl_peaks,
        takes,
        modifies,
    ) = get_row!(r;
        List<Ty>, N, U, Opt<U>, List<Ty>, List<Ty>, List<Ty>, List<Pair<R, Ty>>, List<Ty>, List<Pair<O, I>>,
        List<Ty>, List<Ty>, List<Ty>, List<Pair<O, M>>, List<Pair<N, U>>, List<Ty>, H8,
        // position 17, after the hash: a row written before it has 17 positions, and reads no peak
        List<Pair<M, F>>,
        // position 18 (format 48): a row written before it reads no take
        List<Ty>,
        // position 19: a row written before it reads no modify
        List<Ty>,
    );
    Ok(JournalRecord::Snapshot {
        sequence,
        now_ms,
        engines,
        order_client_id_session,
        order_client_id_sequence,
        arm_sequence,
        order_emulation_arms,
        contingencies,
        mount_attribution,
        gateway_cursors,
        held_releases,
        recent_order_client_ids,
        emulated,
        closed_trades,
        awaiting_engines,
        order_client_id_mounts,
        order_client_id_past_sessions,
        rebalances,
        mount_pnl_peaks,
        takes,
        modifies,
        hash,
    })
}

fn get_body(r: &mut Dec<'_>, code: u8, sequence: u64, now_ms: i64) -> CodecResult<JournalRecord> {
    Ok(match code {
        0 => {
            let (message,) = get_row!(r; Ty);
            JournalRecord::Command { sequence, now_ms, message }
        }
        2 => {
            let (mount_id, intent, route_key) = get_row!(r; M, Ty, Opt<R>);
            JournalRecord::StrategySubmit { sequence, now_ms, mount_id, intent, route_key }
        }
        3 => {
            let (request, route_key, replaces) = get_row!(r; Ty, Opt<R>, Opt<O>);
            JournalRecord::MintedSubmit { sequence, now_ms, request, route_key, replaces }
        }
        4 => {
            let (sample,) = get_row!(r; Ty);
            JournalRecord::PortfolioSnapshot { sequence, now_ms, sample }
        }
        5 => {
            let (arm_id, resolved) = get_row!(r; O, Ty);
            JournalRecord::OrderEmulationArmed { sequence, now_ms, arm_id, resolved }
        }
        6 => {
            let (arm_id, trigger_price, request, route_key) = get_row!(r; O, F, Ty, Opt<R>);
            JournalRecord::OrderEmulationFire {
                sequence,
                now_ms,
                arm_id,
                trigger_price,
                request,
                route_key,
            }
        }
        7 => {
            let (arm_id,) = get_row!(r; O);
            JournalRecord::OrderEmulationDisarmed { sequence, now_ms, arm_id }
        }
        8 => {
            let (request, mount_id, route_key) = get_row!(r; Ty, Opt<M>, Opt<R>);
            JournalRecord::MarginCallLiquidate { sequence, now_ms, request, mount_id, route_key }
        }
        9 => {
            let (order_client_id, engine) = get_row!(r; O, U);
            JournalRecord::GtdExpire { sequence, now_ms, order_client_id, engine }
        }
        10 => {
            let (mount_id, tag) = get_row!(r; M, Txt);
            JournalRecord::ScheduleFire { sequence, now_ms, mount_id, tag }
        }
        12 => {
            let (venue, close_ms, missing, cause, mut series, mut inputs) =
                get_row!(r; V, I, List<N>, Ty, List<Tup3<V, S, N>>, List<Pair<M, N>>);
            crate::record::moment_missing_words(missing, &mut series, &mut inputs);
            JournalRecord::MomentTimeout {
                sequence,
                now_ms,
                venue,
                close_ms,
                series,
                inputs,
                cause,
            }
        }
        13 => {
            let (mount_id, strategy_file) = get_row!(r; M, Ty);
            JournalRecord::StrategyFileMounted { sequence, now_ms, mount_id, strategy_file }
        }
        14 => {
            let (mount_id, venue, symbol, forecast) = get_row!(r; M, V, S, Ty);
            JournalRecord::Forecast { sequence, now_ms, mount_id, venue, symbol, forecast }
        }
        15 => {
            let (report,) = get_row!(r; Ty);
            JournalRecord::ExecutionReport { sequence, now_ms, report }
        }
        16 => {
            let (
                journal_id,
                after_sequence,
                through_sequence,
                from_ms,
                to_ms,
                order_client_ids,
                words,
                causes,
            ): (_, _, _, _, _, _, String, Vec<_>) =
                get_row!(r; Hex16, U, U, Opt<I>, Opt<I>, List<O>, Txt, List<Ty>);
            // a record before format 44 said why in words: their one cause (`crate::causes`)
            let causes = if causes.is_empty() && !words.is_empty() {
                vec![crate::causes::reports_unverified_words(&words)]
            } else {
                causes
            };
            JournalRecord::ExecutionReportsUnverified {
                sequence,
                now_ms,
                journal_id,
                after_sequence,
                through_sequence,
                from_ms,
                to_ms,
                order_client_ids,
                causes,
            }
        }
        17 => {
            let (accounts,) = get_row!(r; List<Ty>);
            JournalRecord::PositionSnapshot { sequence, now_ms, accounts }
        }
        18 => {
            let (repeat,) = get_row!(r; Ty);
            JournalRecord::DeniedRepeat { sequence, now_ms, repeat }
        }
        19 => {
            let (take,) = get_row!(r; Ty);
            JournalRecord::OrderTakeClose { sequence, now_ms, take }
        }
        // 1 is the `Snapshot` (read above), 11 the retired `SharedCloseTimeout`
        _ => return Err(CodecError::UnknownCode),
    })
}
