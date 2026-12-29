//! Format 44's typed rows (the strings audit's J20..J22, `crate::codec::laws` and `crate::causes`):
//! - a law's saved state (an iceberg's, a chaser's, a rebalance's) round-trips as its ROW, its field names gone, and a
//!   document no row states stays the document it was;
//! - the rows main wrote (format 43: a law as named msgpack, a reason and an unknown account in words) read back as
//!   the same law document and as the `SavedInWords` cause of their words, and the engines' `state_hash` does not move;
//! - a row read by a build of format 43 (its shapes, here) reads the account as unknown, never flat;
//! - the bytes are pinned.

use serde::Serialize;
use vike_errors::{ErrorCode, ErrorId, ParamValue};
use vike_execution::emulated::OrderEmulationChildSlot;
use vike_execution::emulated::OrderEmulationUnderMinimum;
use vike_execution::emulated::chase::{OrderEmulationChaseState, OrderEmulationChaseStop};
use vike_execution::emulated::iceberg::{
    OrderEmulationIcebergState, OrderEmulationIcebergStop, OrderEmulationSliceError,
};
use vike_execution::rebalance::{RebalanceChild, RebalanceLaw, RebalanceOrder, RebalancePhase};
use vike_execution::{RebalanceStep, RebalanceVerb};
use vike_model::{
    AccountVenuePosition, OrderRequest, RebalanceLeg, RebalanceOptions, RebalanceRequest,
    StrategyState,
};

use super::super::fields::{A, Blob, F, Hex16, I, List, M, Opt, R, Txt, Ty, U, V};
use super::super::wire::{get_row, put_row};
use super::values::request;
use super::*;
use crate::record::{
    JournalPositionSnapshotAccount, JournalSnapshotOrderEmulation, JournalSnapshotRebalance,
};
use crate::{JournalPositionUnknownCause, JournalReportsUnverifiedCause};

// ---- the states, drawn ------------------------------------------------------------------------------------------

fn slot(g: &mut Gen) -> OrderEmulationChildSlot {
    OrderEmulationChildSlot::saved(
        g.b(),
        g.opt(Gen::f),
        g.opt(Gen::f),
        g.f(),
        g.opt(Gen::strategy_id),
    )
}

fn under(g: &mut Gen) -> OrderEmulationUnderMinimum {
    if g.b() {
        OrderEmulationUnderMinimum::Size { qty: g.f(), min_qty: g.f() }
    } else {
        OrderEmulationUnderMinimum::Notional {
            qty: g.f(),
            price: g.f(),
            notional: g.f(),
            min_notional: g.f(),
        }
    }
}

fn slice_error(g: &mut Gen) -> OrderEmulationSliceError {
    let error =
        ErrorCode::of(ErrorId(g.u()), [ParamValue::text(&g.word()), ParamValue::Uint(g.u())]);
    OrderEmulationSliceError(error.into())
}

fn stop(g: &mut Gen) -> OrderEmulationIcebergStop {
    match g.pick(8) {
        0 => OrderEmulationIcebergStop::Cancelled,
        1 => OrderEmulationIcebergStop::Done { total: g.f() },
        2 => OrderEmulationIcebergStop::LeftUnderMinimum { under: under(g) },
        3 => OrderEmulationIcebergStop::SliceRejected { error: slice_error(g) },
        4 => OrderEmulationIcebergStop::SliceDenied { error: slice_error(g) },
        5 => OrderEmulationIcebergStop::ChildPulled,
        6 => OrderEmulationIcebergStop::StateUnread { why: g.word() },
        _ => OrderEmulationIcebergStop::SavedInWords,
    }
}

fn chase_stop(g: &mut Gen) -> OrderEmulationChaseStop {
    use OrderEmulationChaseStop as Stop;
    match g.pick(9) {
        0 => Stop::Done { filled: g.f(), qty: g.f() },
        1 => Stop::TimedOut { limit_ms: g.i(), filled: g.f(), qty: g.f() },
        2 => Stop::PastMaxChase {
            max: g.f(),
            price: g.f(),
            against: g.f(),
            first: g.f(),
            filled: g.f(),
            qty: g.f(),
        },
        3 => Stop::LeftUnderMinimum { under: under(g), filled: g.f(), qty: g.f() },
        4 => Stop::ChildRejected { error: slice_error(g), filled: g.f(), qty: g.f() },
        5 => Stop::ChildDenied { error: slice_error(g), filled: g.f(), qty: g.f() },
        6 => Stop::ChildPulled { filled: g.f(), qty: g.f() },
        7 => Stop::StateUnread { why: g.word() },
        _ => Stop::SavedInWords,
    }
}

fn iceberg_state(g: &mut Gen) -> OrderEmulationIcebergState {
    OrderEmulationIcebergState {
        slot: slot(g),
        start_position: g.opt(Gen::f),
        heard: g.f(),
        stopped: g.opt(stop),
    }
}

fn chase_state(g: &mut Gen) -> OrderEmulationChaseState {
    OrderEmulationChaseState {
        slot: slot(g),
        heard: g.f(),
        start_position: g.opt(Gen::f),
        first_price: g.opt(Gen::f),
        started_ms: g.opt(Gen::i),
        ended: g.opt(chase_stop),
    }
}

fn rebalance_law(g: &mut Gen) -> RebalanceLaw {
    RebalanceLaw {
        request: RebalanceRequest {
            label: g.word(),
            legs: g.list(|g| RebalanceLeg { leg: g.sym(), weight: g.f() }),
            options: RebalanceOptions { buffer: g.opt(Gen::f), min_order: g.f() },
            id: g.opt(Gen::strategy_id),
        },
        phase: g.of(&[
            RebalancePhase::Clearing,
            RebalancePhase::Reducing,
            RebalancePhase::Increasing,
        ]),
        waiting: g.list(Gen::strategy_id),
        children: g.list(|g| RebalanceChild {
            leg: g.sym(),
            label: g.word(),
            side: g.i32(),
            qty: g.f(),
            reduce_only: g.b(),
            id: g.opt(Gen::strategy_id),
        }),
        wanted: g.list(|g| RebalanceOrder { leg: g.sym(), side: g.i32(), quantity: g.f() }),
        at_plan: g.list(|g| (g.sym(), g.f())),
        at_release: g.list(|g| (g.sym(), g.f())),
        notes: g.list(Gen::word),
        restarted: g.b(),
    }
}

/// The document an emulated law saves for `state` (`vike_execution::emulated::OrderEmulationLaw::saved`'s path).
fn saved<T: Serialize>(state: &T) -> serde_json::Value {
    StrategyState::of(state).expect("encodes").to_json_value().expect("reads as JSON")
}

/// The document a rebalance's step and book carry (`vike_core`'s `serde_json::to_value`).
fn rebalance_doc(law: &RebalanceLaw) -> serde_json::Value {
    serde_json::to_value(law).expect("a document")
}

fn emulated(request: OrderRequest, law: serde_json::Value) -> JournalSnapshotOrderEmulation {
    JournalSnapshotOrderEmulation {
        route_key: AccountRef { venue: Venue::Binance, label: AccountLabel::Default },
        mount_id: Some(MountId::new("m1")),
        request,
        child: Some(vike_order_sessions::test_support::key("c1")),
        child_id: OrderStrategyId::new(7),
        children: vec![
            vike_order_sessions::test_support::key("c1"),
            vike_order_sessions::test_support::key("c0"),
        ],
        filled: 1.5,
        average_price: 100.0,
        child_qty: 0.5,
        child_filled: 0.25,
        law,
    }
}

fn rebalance(law: serde_json::Value) -> JournalSnapshotRebalance {
    JournalSnapshotRebalance {
        mount_id: MountId::new("m2"),
        label: "rotate".into(),
        id: OrderStrategyId::new(9),
        law,
        children: Vec::new(),
    }
}

fn rebalance_step(law: serde_json::Value) -> JournalRecord {
    JournalRecord::Command {
        sequence: 5,
        now_ms: 1_764_633_600_000,
        message: Ingest::Command(Command::Rebalance(Box::new(RebalanceStep {
            mount_id: MountId::new("m2"),
            label: "rotate".into(),
            verb: RebalanceVerb::State(law),
            id: OrderStrategyId::new(9),
        }))),
    }
}

fn pegged(mut request: OrderRequest) -> OrderRequest {
    request.order_type = OrderType::Pegged;
    request
}

fn limit(mut request: OrderRequest) -> OrderRequest {
    request.order_type = OrderType::Limit;
    request
}

/// Whether `bytes` hold `name` (a field name a named msgpack document writes): a row holds none.
fn names(bytes: &[u8], name: &str) -> bool {
    bytes.windows(name.len()).any(|w| w == name.as_bytes())
}

// ---- a law's state as its row -----------------------------------------------------------------------------------

/// Each law's state, drawn: an iceberg's under a limit request, a chaser's under a pegged one, a rebalance's book and
/// step. Each reads back as itself, and `rows` says each is written as its row (no field name in its bytes).
fn laws_read_back(g: &mut Gen, rows: bool) {
    // the law is compared, and the whole row written back byte for byte: a drawn request may hold a NaN
    let iceberg = emulated(limit(request(g)), saved(&iceberg_state(g)));
    let (bytes, back) = through::<Ty, _>(&iceberg);
    assert_eq!((&back.law, coded(&back)), (&iceberg.law, coded(&iceberg)));
    assert!(!rows || !names(&bytes, "start_position"), "an iceberg's row: {:?}", iceberg.law);

    let chase = emulated(pegged(request(g)), saved(&chase_state(g)));
    let (bytes, back) = through::<Ty, _>(&chase);
    assert_eq!((&back.law, coded(&back)), (&chase.law, coded(&chase)));
    assert!(!rows || !names(&bytes, "first_price"), "a chaser's row: {:?}", chase.law);

    let law = rebalance_doc(&rebalance_law(g));
    let book = rebalance(law.clone());
    let (bytes, back) = through::<Ty, _>(&book);
    assert_eq!(back, book);
    assert!(!rows || !names(&bytes, "at_release"), "a rebalance's row: {book:?}");

    let step = rebalance_step(law);
    round_trip(&step);
    let (_, payload) = write(&step, &mut SegmentDictionary::default());
    assert!(!rows || !names(&payload, "at_release"), "a rebalance step's row");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// **A law's state is its row, and reads back as the same document**: with finite figures every state is written
    /// as its row, and with a figure JSON cannot hold (a NaN, an infinity, which the document saves as `null`) it is
    /// written as the document it is, and still reads back equal.
    #[test]
    fn a_laws_state_round_trips_as_its_row(g in source()) {
        laws_read_back(&mut Gen { at: 0, ..g.clone() }, false);
        let mut finite = g;
        finite.nums.retain(|f| f.is_finite());
        if finite.nums.is_empty() {
            finite.nums.push(1.5);
        }
        laws_read_back(&mut finite, true);
    }
}

/// **A document no row states stays the document**: `null`, a word (the state an emulated law saves when its own does
/// not encode), a chaser's state under an iceberg's request (it reads as no iceberg state that reads back as itself),
/// and a document with a field no law has, each written in the Blob position as before and read back equal.
#[test]
fn a_document_no_row_states_is_written_as_it_was() {
    let mut g = Gen::fixed();
    let chase = saved(&chase_state(&mut g));
    let mut widened = saved(&iceberg_state(&mut g));
    widened["a_later_field"] = serde_json::json!(1);
    for law in [
        serde_json::Value::Null,
        serde_json::json!("this emulated order's state did not save"),
        chase,
        widened,
    ] {
        let row = emulated(limit(request(&mut g)), law.clone());
        let (bytes, back) = through::<Ty, _>(&row);
        assert_eq!(back, row, "{law}");
        assert!(
            law.get("a_later_field").is_none() || names(&bytes, "a_later_field"),
            "the document"
        );
        let book = rebalance(law.clone());
        assert_eq!(through::<Ty, _>(&book).1, book, "{law}");
        round_trip(&rebalance_step(law));
    }
}

// ---- what format 43 wrote ---------------------------------------------------------------------------------------

/// One value's bytes as `put` writes them, and the word table they name.
type Written = (Vec<u8>, SegmentDictionary);

fn written(put: impl FnOnce(&mut Enc<'_>) -> CodecResult<()>) -> Written {
    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let sessions = table();
    put(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*sessions) }).expect("encodes");
    (out, dict)
}

/// `value` written by its codec.
fn written_as<X: JournalCodec>(value: &X) -> Written {
    written(|w| value.put_coded(w))
}

/// [`JournalSnapshotOrderEmulation`]'s row as format 43 wrote it: eleven positions, the law named msgpack at 10.
fn emulated_row_43(e: &JournalSnapshotOrderEmulation) -> Written {
    written(|w| {
        put_row!(w;
            R => &e.route_key, Opt<M> => &e.mount_id, Ty => &e.request, Opt<O> => &e.child, Opt<U> => &e.child_id,
            List<O> => &e.children, F => &e.filled, F => &e.average_price, F => &e.child_qty,
            F => &e.child_filled, Blob => &e.law,
        );
        Ok(())
    })
}

/// [`JournalSnapshotRebalance`]'s row as format 43 wrote it: five positions, the law named msgpack at 3.
fn rebalance_row_43(r: &JournalSnapshotRebalance) -> Written {
    written(|w| {
        put_row!(w;
            M => &r.mount_id, Txt => &r.label, Opt<U> => &r.id, Blob => &r.law, List<Ty> => &r.children,
        );
        Ok(())
    })
}

/// `bytes`, one value of `X`'s codec, read back whole through the table they name.
fn read_back<X: JournalCodec>((bytes, dict): &Written) -> X {
    let keys = table();
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(bytes, dict) };
    let back = X::get_coded(&mut r).expect("decodes");
    assert_eq!(r.at, bytes.len(), "the read ends where the write did");
    back
}

/// **A law format 43 wrote as named msgpack reads back as the same document**, an iceberg's, a chaser's and a
/// rebalance's, and the same document written again is its row: so a restore from either reads the same law.
#[test]
fn a_law_format_43_wrote_reads_back_as_the_same_document() {
    let mut g = Gen::fixed();
    for e in [
        emulated(limit(request(&mut g)), saved(&iceberg_state(&mut g))),
        emulated(pegged(request(&mut g)), saved(&chase_state(&mut g))),
    ] {
        let old = emulated_row_43(&e);
        assert!(names(&old.0, "slot"), "format 43 wrote the field names");
        assert_eq!(read_back::<JournalSnapshotOrderEmulation>(&old), e);
        let (new, back) = through::<Ty, _>(&e);
        assert!(!names(&new, "slot"), "format 44 writes the row");
        assert_eq!(back, e);
    }
    let book = rebalance(rebalance_doc(&rebalance_law(&mut g)));
    let old = rebalance_row_43(&book);
    assert!(names(&old.0, "at_release"), "format 43 wrote the field names");
    assert_eq!(read_back::<JournalSnapshotRebalance>(&old), book);
}

/// **A `Snapshot` format 43 wrote restores the same engines, its law as it was**: the generated `Snapshot` (its laws
/// documents no row states, so written as format 43 wrote them but for each row's field count) reads back record for
/// record and its engines hash the same, through the row and through the bytes main wrote for its rows.
#[test]
fn a_snapshot_reads_back_with_the_state_hash_it_had() {
    let record = record_of(&mut Gen::fixed(), 1);
    let mut dict = SegmentDictionary::default();
    let (frame, payload) = write(&record, &mut dict);
    let mut reader = SegmentDictionary::default();
    if !frame.is_empty() {
        decode_frame(&frame, &mut reader, crate::codec::wire::DecKeys::Table(&*table()))
            .expect("the dictionary frame");
    }
    let back = decode_frame(&payload, &mut reader, crate::codec::wire::DecKeys::Table(&*table()))
        .expect("decodes")
        .expect("a record");
    let (
        JournalRecord::Snapshot { engines, emulated, rebalances, .. },
        JournalRecord::Snapshot {
            engines: engines_back,
            emulated: emulated_back,
            rebalances: rebalances_back,
            ..
        },
    ) = (&record, &back)
    else {
        panic!("a Snapshot")
    };
    let hash = |engines| {
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(engines))
    };
    assert_eq!(hash(engines_back), hash(engines));
    assert_eq!((emulated_back, rebalances_back), (emulated, rebalances));
    for e in emulated {
        assert_eq!(&read_back::<JournalSnapshotOrderEmulation>(&emulated_row_43(e)), e);
    }
    for r in rebalances {
        assert_eq!(&read_back::<JournalSnapshotRebalance>(&rebalance_row_43(r)), r);
    }
}

/// Main's bytes for an `ExecutionReportsUnverified` and a `PositionSnapshot` (format 43, `GOLDEN`'s `record 16` and
/// `record 17` before format 44): the reason and the unknown account in WORDS.
const RECORD_16_43: (&str, &str) = (
    "c1ff02050107453030303030300502024f4c",
    "c11003024807770120303132333435363738394142434445463031323334353637383941424344454602040e0201010cd8d1d1c9fdb6d0dd\
     2402020b646561646265656630313705616c706861",
);
const RECORD_17_43: (&str, &str) = ("", "c11103020f0101010b040bff010005616c706861");

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

/// `(frame, payload)` read as one record.
fn decoded((frame, payload): (&str, &str)) -> JournalRecord {
    let mut dict = SegmentDictionary::default();
    if !frame.is_empty() {
        decode_frame(&unhex(frame), &mut dict, crate::codec::wire::DecKeys::Table(&*table()))
            .expect("the dictionary frame");
    }
    decode_frame(&unhex(payload), &mut dict, crate::codec::wire::DecKeys::Table(&*table()))
        .expect("decodes")
        .expect("a record")
}

/// **The words format 43 wrote read as their `SavedInWords` cause**, byte for byte, the rest of the record as it was:
/// an unverified window's reason (`alpha`, its generated word) and an unknown account's (`alpha`).
#[test]
fn the_words_format_43_wrote_read_as_their_saved_in_words_cause() {
    let old = decoded(RECORD_16_43);
    let new = record_of(&mut Gen::fixed(), 16);
    let (
        JournalRecord::ExecutionReportsUnverified {
            causes,
            journal_id,
            order_client_ids,
            from_ms,
            to_ms,
            ..
        },
        JournalRecord::ExecutionReportsUnverified {
            causes: drawn,
            journal_id: id,
            order_client_ids: ids,
            from_ms: from,
            to_ms: to,
            ..
        },
    ) = (&old, &new)
    else {
        panic!("an unverified window")
    };
    let words = JournalReportsUnverifiedCause::SavedInWords { words: "alpha".into() };
    assert_eq!(causes, &[words.error_code()]);
    assert_eq!(words.checked_error(), Some(words.error_code()), "it renders back to its words");
    assert_eq!(
        (journal_id, order_client_ids, from_ms, to_ms),
        (id, ids, from, to),
        "the rest as it was"
    );
    assert_ne!(drawn, causes, "format 44 writes the cause");
    assert_eq!(crate::record_sequence(&old), crate::record_sequence(&new));

    let JournalRecord::PositionSnapshot { accounts, .. } = decoded(RECORD_17_43) else {
        panic!("a position snapshot")
    };
    let unknown: Vec<_> = accounts.iter().filter_map(|a| a.unknown).collect();
    let words = JournalPositionUnknownCause::SavedInWords { words: "alpha".into() };
    assert_eq!(unknown, [words.error_code()]);
}

/// **A build of format 43 reads a format-44 account as UNKNOWN, never flat**: its row's shapes (four positions, the
/// unknown account in words at 3) read the words position beside the cause, and a known account writes neither.
#[test]
fn a_format_43_reader_reads_an_unknown_account_as_unknown() {
    let account = |unknown| JournalPositionSnapshotAccount {
        venue: Venue::Bybit,
        account: AccountLabel::Default,
        positions: Vec::new(),
        unknown,
    };
    let not_running = JournalPositionUnknownCause::NotRunning { reason: "no credentials".into() };
    for (written, words) in [
        (
            account(Some(not_running.error_code())),
            Some(super::super::rows::UNKNOWN_FOR_AN_OLDER_BUILD),
        ),
        (account(None), None),
    ] {
        let (bytes, dict) = written_as(&written);
        let read_43 = |r: &mut Dec<'_>| -> CodecResult<(
            Venue,
            AccountLabel,
            Vec<AccountVenuePosition>,
            Option<String>,
        )> { Ok(get_row!(r; V, A, List<Ty>, Opt<Txt>)) };
        let (_, _, positions, unknown) =
            read_43(&mut Dec::new(&bytes, &dict)).expect("a format-43 row");
        assert_eq!((positions.len(), unknown.as_deref()), (0, words), "{written:?}");
        assert_eq!(read_back::<JournalPositionSnapshotAccount>(&(bytes, dict)), written);
    }
}

/// **A build of format 43 reads a format-44 unverified window's reason as EMPTY**: no fold reads it, so the record
/// needs no stamp; its window, ids and clocks read as they were.
#[test]
fn a_format_43_reader_reads_an_unverified_reason_as_empty() {
    let record = record_of(&mut Gen::fixed(), 16);
    let (frame, payload) = write(&record, &mut SegmentDictionary::default());
    let mut dict = SegmentDictionary::default();
    if !frame.is_empty() {
        decode_frame(&frame, &mut dict, crate::codec::wire::DecKeys::Table(&*table()))
            .expect("the dictionary frame");
    }
    let keys = table();
    let mut r =
        Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&payload, &dict) };
    r.at = 2;
    let (_sequence, _now_ms) = (r.u().expect("seq"), r.i().expect("now"));
    // a format-43 build's row: seven positions, the words at 6
    type Row43 = (String, u64, u64, Option<i64>, Option<i64>, Vec<OrderIdKey>, String);
    let read_43 = |r: &mut Dec<'_>| -> CodecResult<Row43> {
        Ok(get_row!(r; Hex16, U, U, Opt<I>, Opt<I>, List<O>, Txt))
    };
    let (journal_id, after, through, from_ms, to_ms, ids, reason) =
        read_43(&mut r).expect("a format-43 row");
    let JournalRecord::ExecutionReportsUnverified {
        journal_id: id,
        after_sequence,
        through_sequence,
        from_ms: from,
        to_ms: to,
        order_client_ids,
        ..
    } = &record
    else {
        panic!("an unverified window")
    };
    assert_eq!(reason, "", "the words position is written absent");
    assert_eq!(
        (&journal_id, after, through, from_ms, to_ms, &ids),
        (id, *after_sequence, *through_sequence, *from, *to, order_client_ids)
    );
}

// ---- the bytes ----------------------------------------------------------------------------------------------------

/// Format 44's rows, byte for byte: `(label, bytes)`. A change here is a format change.
const LAW_ROW_PINS: &[(&str, &str)] = &[
    (
        "iceberg state",
        "46040f1b051f00000000002059400000000000000040000000000000e03f030000000000000000000000000000e03f0216010100120203fca9f1d24d62503f7b14ae47e17a843f",
    ),
    (
        "chase state",
        "3c071f1b051f00000000002059400000000000000040000000000000e03f03000000000000e03f000000000000000000000000000059408080dfc5db66",
    ),
    (
        "rebalance law",
        "6009bf0022040f06726f74617465010b020301000000000000e03f0a02020000000000002440090101040116063f0108726f746174652e3101000000000000d03f05010c0307020200000000000000400101000000000000f03f010573686f7274",
    ),
    (
        "snapshot iceberg",
        "ad020cff0b010001af0121ffdaeff6010205616c7068610202050000000000005940010000000000005940000000000000008004020205616c7068610103007b0000000000000000594000000000000000800000000000005940000000000000008001040303020e000100000000000000f83f00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0202633107020202633102026330000000000000f83f0000000000005940000000000000e03f000000000000d03f0046040f1b051f00000000002059400000000000000040000000000000e03f030000000000000000000000000000e03f0216010100120203fca9f1d24d62503f7b14ae47e17a843f",
    ),
    (
        "snapshot rebalance",
        "6c06270106726f74617465096009bf0022040f06726f74617465010b020302000000000000e03f0a02020000000000002440090101040116063f0208726f746174652e3101000000000000d03f05010c0307030200000000000000400102000000000000f03f010573686f7274",
    ),
    (
        "rebalance step",
        "c100058080dfc5db6672010104036d040f0106726f74617465036009bf0022040f06726f74617465010b020302000000000000e03f0a02020000000000002440090101040116063f0208726f746174652e3101000000000000d03f05010c0307030200000000000000400102000000000000f03f010573686f727409",
    ),
    (
        "position unknown",
        "46051b0200366e6f74206b6e6f776e3a2061206e65776572206275696c64206a6f75726e616c656420776879206173206120636175736520636f64650a020100fae867d076b166",
    ),
];

fn law_row_samples() -> Vec<(&'static str, Vec<u8>)> {
    let slot =
        OrderEmulationChildSlot::saved(true, Some(100.5), Some(2.0), 0.5, OrderStrategyId::new(3));
    let iceberg = OrderEmulationIcebergState {
        slot: slot.clone(),
        start_position: Some(0.0),
        heard: 0.5,
        stopped: Some(OrderEmulationIcebergStop::LeftUnderMinimum {
            under: OrderEmulationUnderMinimum::Size { qty: 0.001, min_qty: 0.01 },
        }),
    };
    let chase = OrderEmulationChaseState {
        slot,
        heard: 0.5,
        start_position: Some(0.0),
        first_price: Some(100.0),
        started_ms: Some(1_764_633_600_000),
        ended: None,
    };
    let law = RebalanceLaw {
        request: RebalanceRequest {
            label: "rotate".into(),
            legs: vec![RebalanceLeg { leg: Symbol::new("BTCUSDT"), weight: 0.5 }],
            options: RebalanceOptions { buffer: None, min_order: 10.0 },
            id: OrderStrategyId::new(9),
        },
        phase: RebalancePhase::Reducing,
        waiting: vec![OrderStrategyId::new(4).expect("an id")],
        children: vec![RebalanceChild {
            leg: Symbol::new("BTCUSDT"),
            label: "rotate.1".into(),
            side: -1,
            qty: 0.25,
            reduce_only: true,
            id: OrderStrategyId::new(5),
        }],
        wanted: vec![RebalanceOrder { leg: Symbol::new("ETHUSDT"), side: 1, quantity: 2.0 }],
        at_plan: vec![(Symbol::new("BTCUSDT"), 1.0)],
        at_release: Vec::new(),
        notes: vec!["short".into()],
        restarted: false,
    };
    let mut g = Gen::fixed();
    vec![
        ("iceberg state", coded(&iceberg)),
        ("chase state", coded(&chase)),
        ("rebalance law", coded(&law)),
        ("snapshot iceberg", coded(&emulated(limit(request(&mut g)), saved(&iceberg)))),
        ("snapshot rebalance", coded(&rebalance(rebalance_doc(&law)))),
        (
            "rebalance step",
            write(&rebalance_step(rebalance_doc(&law)), &mut SegmentDictionary::default()).1,
        ),
        (
            "position unknown",
            coded(&JournalPositionSnapshotAccount {
                venue: Venue::Bybit,
                account: AccountLabel::Default,
                positions: Vec::new(),
                unknown: Some(JournalPositionUnknownCause::NoJournaledBook.error_code()),
            }),
        ),
    ]
}

/// **Format 44's bytes are pinned**: a law's rows (the slot, a typed stop, a rebalance's book), a `Snapshot`'s law
/// position, a rebalance step's code 3, and an unknown account's cause beside its words for a build before it.
#[test]
fn format_44_rows_are_pinned_byte_for_byte() {
    let mut drift = Vec::new();
    for (label, bytes) in law_row_samples() {
        let pinned = LAW_ROW_PINS.iter().find(|(l, _)| *l == label);
        if pinned.is_none_or(|(_, b)| *b != hex(&bytes)) {
            drift.push(format!("    (\"{label}\", \"{}\"),", hex(&bytes)));
        }
    }
    assert!(
        drift.is_empty(),
        "format 44's bytes moved; the table they are now:\n{}",
        drift.join("\n")
    );
}

/// **Every stop, minimum and phase reads back through its code** (append-only codes, `crate::codec::laws`).
#[test]
fn every_stop_and_minimum_reads_back_through_its_code() {
    let mut g = Gen::fixed();
    let stops = [
        OrderEmulationIcebergStop::Cancelled,
        OrderEmulationIcebergStop::Done { total: 2.5 },
        OrderEmulationIcebergStop::LeftUnderMinimum {
            under: OrderEmulationUnderMinimum::Size { qty: 0.001, min_qty: 0.01 },
        },
        OrderEmulationIcebergStop::SliceRejected { error: slice_error(&mut g) },
        OrderEmulationIcebergStop::SliceDenied { error: slice_error(&mut g) },
        OrderEmulationIcebergStop::ChildPulled,
        OrderEmulationIcebergStop::StateUnread { why: "it does not read".into() },
        OrderEmulationIcebergStop::SavedInWords,
    ];
    for (code, stop) in stops.into_iter().enumerate() {
        let bytes = written_as(&stop);
        assert_eq!(usize::from(bytes.0[0]), code, "{stop:?}'s code");
        assert_eq!(read_back::<OrderEmulationIcebergStop>(&bytes), stop);
    }
    let chase_stops = [
        OrderEmulationChaseStop::Done { filled: 2.0, qty: 2.0 },
        OrderEmulationChaseStop::TimedOut { limit_ms: 5_000, filled: 0.5, qty: 2.0 },
        OrderEmulationChaseStop::PastMaxChase {
            max: 1.0,
            price: 101.5,
            against: 1.5,
            first: 100.0,
            filled: 0.0,
            qty: 2.0,
        },
        OrderEmulationChaseStop::LeftUnderMinimum {
            under: OrderEmulationUnderMinimum::Size { qty: 0.001, min_qty: 0.01 },
            filled: 1.999,
            qty: 2.0,
        },
        OrderEmulationChaseStop::ChildRejected {
            error: slice_error(&mut g),
            filled: 0.0,
            qty: 2.0,
        },
        OrderEmulationChaseStop::ChildDenied { error: slice_error(&mut g), filled: 0.0, qty: 2.0 },
        OrderEmulationChaseStop::ChildPulled { filled: 0.5, qty: 2.0 },
        OrderEmulationChaseStop::StateUnread { why: "it does not read".into() },
        OrderEmulationChaseStop::SavedInWords,
    ];
    for (code, stop) in chase_stops.into_iter().enumerate() {
        let bytes = written_as(&stop);
        assert_eq!(usize::from(bytes.0[0]), code, "{stop:?}'s code");
        assert_eq!(read_back::<OrderEmulationChaseStop>(&bytes), stop);
    }
    let notional = OrderEmulationUnderMinimum::Notional {
        qty: 1.0,
        price: 2.0,
        notional: 2.0,
        min_notional: 5.0,
    };
    assert_eq!(coded(&notional)[0], 1);
    assert_eq!(read_back::<OrderEmulationUnderMinimum>(&written_as(&notional)), notional);
    for phase in [RebalancePhase::Clearing, RebalancePhase::Reducing, RebalancePhase::Increasing] {
        assert_eq!(read_back::<RebalancePhase>(&written_as(&phase)), phase);
    }
    check_table(&[
        (RebalancePhase::Clearing, 0),
        (RebalancePhase::Reducing, 1),
        (RebalancePhase::Increasing, 2),
    ]);
}
