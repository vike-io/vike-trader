//! The lazy steps 43..=49 (each stamps the base since format 50) and 51, the v42 read and resume, and the floor's
//! refusal.

use super::super::*;
use super::{raised, stamp};
use crate::record::JournalSnapshotParts;
use crate::segment::segment_path;
use crate::testutil::*;
use crate::{Journal, JournalRecord};
use std::assert_matches;
use vike_order_sessions::test_support::{key, table};

/// A venue's `OrderRejected` whose error is `error`, as the core journals one.
fn rejected(error: vike_errors::ErrorCode) -> vike_execution::Ingest {
    vike_execution::Ingest::Event(vike_model::events::Event::OrderRejected(
        vike_model::events::OrderRejected {
            order_client_id: vike_order_sessions::test_support::key("c1"),
            timestamp: 1,
            cause: None,
            error: Some(vike_errors::NestedError::new(error)),
        },
    ))
}

/// An error of format 42's kinds alone: a text.
fn unlisted_error() -> vike_errors::ErrorCode {
    vike_errors::ErrorCode::of(vike_errors::ErrorId(1), [vike_errors::ParamValue::text("no")])
}

/// An error that holds a list in a sub-note: a list param at depth 2 of the record.
fn listed_error() -> vike_errors::ErrorCode {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    let items = [ParamValue::Uint(7), ParamValue::text("c-2")];
    let note = ErrorCode::of(ErrorId(2), [ParamValue::list(&items, true).expect("a list")]);
    ErrorCode::of(ErrorId(1), [ParamValue::error(note)])
}

/// **A journal a build of format 42 wrote reads and resumes unchanged** (format 43 is a LAZY step): a v42 segment
/// holding a refusal's error reads back record for record, the boot's read takes it, and `Journal::open` resumes it,
/// raising its stamp in place to the base (format 50, `COMMISSION_NAMES_VERSION`): the `Snapshot`s this build appends
/// record their hash in its words, so the build it replaced refuses the segment from then on (the rollback moves it
/// aside).
#[test]
fn a_v42_journal_reads_and_resumes_unchanged() {
    let dir = tmp_dir("version-42-resume");
    let records: Vec<JournalRecord> = (0..3)
        .map(|i| JournalRecord::Command {
            sequence: i,
            now_ms: 1_000 + i as i64,
            message: if i == 1 { rejected(unlisted_error()) } else { ingest(i) },
        })
        .collect();
    let mut bytes = crate::typed_segment_bytes(0, &records, 64 * 1024, &table());
    bytes[4..8].copy_from_slice(&NO_TEXT_VERSION.to_le_bytes());
    let seg = segment_path(&dir, 0);
    std::fs::write(&seg, &bytes).unwrap();
    assert_eq!(stamp(&seg), NO_TEXT_VERSION, "a v42 segment");
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 3, "record for record");
    assert_matches!(
        &back[1],
        JournalRecord::Command {
            message: vike_execution::Ingest::Event(vike_model::events::Event::OrderRejected(r)),
            ..
        } if r.error.map(vike_errors::NestedError::written).as_ref() == Some(&unlisted_error())
    );
    let (located, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((located.len(), halt.is_none()), (3, true), "the boot's read takes it");
    let mut j = Journal::open(&dir, small_config()).expect("a v42 segment resumes");
    j.share_order_sessions(table());
    j.append_command(4, &rejected(unlisted_error())).unwrap();
    drop(j);
    assert_eq!(
        stamp(&seg),
        BASE_VERSION,
        "resumed at the base, a record without a list raising nothing more"
    );
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 4);
}

/// **A list param raises the segment to 43, lazily** (`LIST_VERSION`): an error without one keeps the base (42); the
/// first record holding one at any depth raises the stamp before its frame (a held submit framed first); the records
/// read back whole, at boot too, and the segment resumes; a build of format 42 refuses it in `check_version`'s words.
#[test]
fn a_list_param_raises_the_segment_to_43_lazily() {
    let dir = tmp_dir("list-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_command(1, &rejected(unlisted_error())).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "an error without a list keeps the base");
    j.defer_submits();
    let cancel = vike_model::OrderIntent::Cancel(vike_order_sessions::test_support::key("c9"));
    j.append_strategy_submit(2, "m".into(), &cancel, None).unwrap();
    j.append_command(3, &rejected(listed_error())).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(LIST_VERSION), "the first list raises it before its frame");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 3, "the held submit, framed before the list's record");
    assert_matches!(&back[1], JournalRecord::StrategySubmit { .. });
    assert_matches!(
        &back[2],
        JournalRecord::Command {
            message: vike_execution::Ingest::Event(vike_model::events::Event::OrderRejected(r)),
            ..
        } if r.error.map(vike_errors::NestedError::written).as_ref() == Some(&listed_error())
    );
    let (located, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((located.len(), halt.is_none()), (3, true), "the boot's read takes it");
    let mut j = Journal::open(&dir, small_config()).expect("a v43 segment resumes");
    j.share_order_sessions(table());
    j.append_command(4, &ingest(4)).unwrap();
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 4);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(raised(LIST_VERSION)));
    let v42 = check_between(LIST_VERSION, MIN_READABLE_VERSION, NO_TEXT_VERSION);
    assert_eq!(
        v42.unwrap_err().to_string(),
        "journal format version mismatch: got 43, this build reads 42..=42",
        "what a build of format 42 answers it, the words its deploy's pre-flight reads"
    );
}

/// An error of format 45's typed kinds: a symbol and an enum value, beside a venue (code 3, no step of its own).
fn typed_error() -> vike_errors::ErrorCode {
    use vike_errors::{EnumCode, ErrorCode, ErrorId, ParamValue};
    let venue = ParamValue::Venue(vike_model::Venue::Binance.code());
    ErrorCode::of(
        ErrorId(1),
        [venue, ParamValue::symbol("BTCUSDT"), ParamValue::Enum(EnumCode(1, 1))],
    )
}

/// **A typed param raises the segment to 45, lazily** (`TYPED_PARAM_VERSION`): an error of format 42's kinds and one
/// holding only a venue (code 3, whose bytes a roster venue's word wrote already) keep the base (42); the first record
/// holding a typed kind raises the stamp before its frame (a held submit framed first); the records read back whole,
/// at boot too, and the segment resumes; a build of format 44 refuses it in `check_version`'s words.
#[test]
fn a_typed_param_raises_the_segment_to_45_lazily() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    let dir = tmp_dir("typed-param-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_command(1, &rejected(unlisted_error())).unwrap();
    let venue = ParamValue::Venue(vike_model::Venue::Bybit.code());
    j.append_command(2, &rejected(ErrorCode::of(ErrorId(3), [venue]))).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "an error without a typed kind keeps the base");
    j.defer_submits();
    let cancel = vike_model::OrderIntent::Cancel(vike_order_sessions::test_support::key("c9"));
    j.append_strategy_submit(3, "m".into(), &cancel, None).unwrap();
    j.append_command(4, &rejected(typed_error())).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(
        stamp(&seg),
        raised(TYPED_PARAM_VERSION),
        "the first typed kind raises it before its frame"
    );
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 4, "the held submit, framed before the typed record");
    assert_matches!(
        &back[1],
        JournalRecord::Command {
            message: vike_execution::Ingest::Event(vike_model::events::Event::OrderRejected(r)),
            ..
        } if r.error.map(vike_errors::NestedError::written).as_ref() == Some(&ErrorCode::of(ErrorId(3), [venue]))
    );
    assert_matches!(&back[2], JournalRecord::StrategySubmit { .. });
    assert_matches!(
        &back[3],
        JournalRecord::Command {
            message: vike_execution::Ingest::Event(vike_model::events::Event::OrderRejected(r)),
            ..
        } if r.error.map(vike_errors::NestedError::written).as_ref() == Some(&typed_error())
    );
    let (located, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((located.len(), halt.is_none()), (4, true), "the boot's read takes it");
    let mut j = Journal::open(&dir, small_config()).expect("a v45 segment resumes");
    j.share_order_sessions(table());
    j.append_command(5, &ingest(5)).unwrap();
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 5);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(raised(TYPED_PARAM_VERSION)));
    let v44 = check_between(TYPED_PARAM_VERSION, MIN_READABLE_VERSION, LAW_ROW_VERSION);
    assert_eq!(
        v44.unwrap_err().to_string(),
        "journal format version mismatch: got 45, this build reads 42..=44",
        "what a build of format 44 answers it, the words its deploy's pre-flight reads"
    );
}

/// **A law's saved document holding a typed param stamps a `Snapshot` 45** (`snap_version_needed`, which reads the
/// document since the write thread encodes it), and one holding none stays at 44: a one-key object of a typed kind's
/// name at any depth, as `vike_errors::ParamValue` writes one.
#[test]
fn a_law_holding_a_typed_param_stamps_its_snapshot_45() {
    let with = serde_json::json!({"stop": {"SliceRejected": {"error": {"id": 1, "params": [{"symbol": "BTCUSDT"}]}}}});
    let without = serde_json::json!({"stop": {"SliceRejected": {"error": {"id": 1, "params": [{"venue": 1}]}}}});
    assert!(super::law_holds_a_typed_param(&with));
    assert!(super::law_holds_a_typed_param(&serde_json::json!([{"enum": [1, 3]}])));
    assert!(!super::law_holds_a_typed_param(&without));
    assert!(!super::law_holds_a_typed_param(&serde_json::Value::Null));
}

/// **A `Snapshot` whose iceberg stopped on an error holding a list is above 43** (`snap_version_needed`): a law's state
/// raises the segment to 44 whatever it holds (format 44), so a build that cannot read the list refuses it, as it
/// refuses one whose stop holds none.
#[test]
fn a_snapshot_whose_iceberg_stop_holds_a_list_raises_the_segment_past_43() {
    let dir = tmp_dir("list-stamp-snapshot");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let stopped = |error: vike_errors::ErrorCode| {
        vec![crate::JournalSnapshotOrderEmulation {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(
                vike_model::Venue::Sim,
            ),
            mount_id: Some("m".into()),
            request: vike_model::OrderRequest::default(),
            child: None,
            child_id: None,
            children: Vec::new(),
            filled: 0.0,
            average_price: 0.0,
            child_qty: 0.0,
            child_filled: 0.0,
            law: serde_json::json!({"stopped": {"slice_rejected": {"error": vike_errors::code_serde::Bare(&error)}}}),
        }]
    };
    let unlisted = stopped(unlisted_error());
    let books = JournalSnapshotParts { emulated: &unlisted, ..JournalSnapshotParts::default() };
    j.append_snap(1, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(LAW_ROW_VERSION), "a stop without a list: a law's state");
    let listed = stopped(listed_error());
    let books = JournalSnapshotParts { emulated: &listed, ..JournalSnapshotParts::default() };
    j.append_snap(2, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(LAW_ROW_VERSION), "a stop holding a list: above 43");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[1], JournalRecord::Snapshot { emulated: e, .. } if *e == listed);
}

/// **A `Snapshot` holding a chaser that stopped is stamped 46** (`snap_version_needed`, `CHASE_STOP_VERSION`): its row
/// writes the typed stop at a new position and its words position absent, which a v45 build reads as a chaser at work,
/// so such a build refuses the journal instead; a working chaser stays at 44, and the record reads back whole.
#[test]
fn a_snapshot_holding_a_stopped_chaser_raises_the_segment_to_46() {
    use vike_execution::emulated::chase::{OrderEmulationChaseState, OrderEmulationChaseStop};
    let dir = tmp_dir("chase-stop-snapshot");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let chaser = |ended: Option<OrderEmulationChaseStop>| {
        let state = OrderEmulationChaseState { ended, ..OrderEmulationChaseState::default() };
        let law = vike_model::StrategyState::of(&state).unwrap().to_json_value().unwrap();
        vec![crate::JournalSnapshotOrderEmulation {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(
                vike_model::Venue::Sim,
            ),
            mount_id: Some("m".into()),
            request: vike_model::OrderRequest {
                order_type: vike_model::OrderType::Pegged,
                ..vike_model::OrderRequest::default()
            },
            child: None,
            child_id: None,
            children: Vec::new(),
            filled: 0.0,
            average_price: 0.0,
            child_qty: 0.0,
            child_filled: 0.0,
            law,
        }]
    };
    let working = chaser(None);
    let books = JournalSnapshotParts { emulated: &working, ..JournalSnapshotParts::default() };
    j.append_snap(1, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(LAW_ROW_VERSION), "a chaser at work: a law's state");
    let stopped = chaser(Some(OrderEmulationChaseStop::Done { filled: 2.0, qty: 2.0 }));
    let books = JournalSnapshotParts { emulated: &stopped, ..JournalSnapshotParts::default() };
    j.append_snap(2, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(CHASE_STOP_VERSION), "a stopped chaser: its typed stop");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[1], JournalRecord::Snapshot { emulated: e, .. } if *e == stopped);
    let v45 = check_between(CHASE_STOP_VERSION, MIN_READABLE_VERSION, TYPED_PARAM_VERSION);
    assert_eq!(
        v45.unwrap_err().to_string(),
        "journal format version mismatch: got 46, this build reads 42..=45",
        "what a build of format 45 answers it"
    );
}

/// A venue's cancel of `c1` stating `filled_qty`, as the core journals one: bare, or off a gateway's trade link.
fn canceled(filled_qty: Option<f64>, linked: bool) -> vike_execution::Ingest {
    let event = vike_model::events::Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key("c1"),
        timestamp: 1,
        error: None,
        cause: vike_model::events::CancelCause::Acked,
        filled_qty,
    });
    if !linked {
        return vike_execution::Ingest::Event(event);
    }
    vike_execution::Ingest::GatewayEvent(Box::new(vike_execution::GatewayEvent {
        event,
        route_key: vike_execution::testing::account_key("binance"),
        cursor: vike_model::EventRingCursor { gateway_epoch: 3, sequence: 1, timestamp_ms: 0 },
    }))
}

/// **A cancel stating the venue's final filled quantity raises the segment to 47, lazily** (`CANCEL_FILLED_VERSION`):
/// a cancel stating none keeps the base (42); the first one stating a count, off a gateway's trade link here, raises
/// the stamp before its frame; the records read back whole (the count and its absence), at boot too, and the segment
/// resumes; a build of format 46 refuses it in `check_version`'s words. A bare event stating one is stamped the same.
#[test]
fn a_cancel_stating_its_filled_quantity_raises_the_segment_to_47_lazily() {
    let dir = tmp_dir("cancel-filled-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_command(1, &canceled(None, true)).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "a cancel stating no count keeps the base");
    j.append_command(2, &canceled(Some(5.0), true)).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(
        stamp(&seg),
        raised(CANCEL_FILLED_VERSION),
        "the first stated count raises it before its frame"
    );
    drop(j);
    let counts: Vec<Option<f64>> = Journal::read_all(&dir, &table())
        .unwrap()
        .into_iter()
        .map(|r| match r {
            JournalRecord::Command { message: vike_execution::Ingest::GatewayEvent(g), .. } => {
                match g.event {
                    vike_model::events::Event::OrderCanceled(c) => c.filled_qty,
                    other => panic!("a cancel: {other:?}"),
                }
            }
            other => panic!("a gateway event: {other:?}"),
        })
        .collect();
    assert_eq!(counts, [None, Some(5.0)], "each reads back as it was written");
    let (located, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((located.len(), halt.is_none()), (2, true), "the boot's read takes it");
    let mut j = Journal::open(&dir, small_config()).expect("a v47 segment resumes");
    j.share_order_sessions(table());
    j.append_command(3, &ingest(3)).unwrap();
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 3);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(raised(CANCEL_FILLED_VERSION)));
    let v46 = check_between(CANCEL_FILLED_VERSION, MIN_READABLE_VERSION, CHASE_STOP_VERSION);
    assert_eq!(
        v46.unwrap_err().to_string(),
        format!(
            "journal format version mismatch: got {CANCEL_FILLED_VERSION}, this build reads \
             {MIN_READABLE_VERSION}..={CHASE_STOP_VERSION}"
        ),
        "what a build of format 46 answers it"
    );
    assert_eq!(super::version_needed(&canceled(Some(0.0), false)), CANCEL_FILLED_VERSION);
    assert_eq!(super::version_needed(&canceled(None, false)), BASE_VERSION);
}

/// **A flatten's take raises the segment to 48 and nothing else does** (`CLOSES_TAKEN_VERSION`): a `OrderTakeClose` record,
/// and a `Snapshot` holding one, are what a v47 build cannot read, so it refuses the journal at boot instead; a
/// `Snapshot` with no take stays where it was, and both read back whole.
#[test]
fn a_flattens_take_raises_the_segment_to_48() {
    let dir = tmp_dir("closes-taken");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_snap(1, &snap_engines(), "sess", 0, 0, JournalSnapshotParts::default(), 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "a Snapshot with no take: the base");
    let key = vike_order_sessions::test_support::key;
    let take = crate::JournalOrderTakeClose {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Sim,
        ),
        order: Some(key("c7")),
        after: 0.0,
        kept: 0.5,
        venue_orders: vec![key("c3")],
        cuts: vec![(key("c4"), 0.5)],
        parked: vec![key("c5")],
        arms: Vec::new(),
        ended: vec![key("c6")],
        owner: Some(vike_model::MountId::new("sim__BTCUSDT__1m")),
        kept_stops: 0.25,
        watched: vec![(key("c8"), key("c8")), (key("c9"), key("c10"))],
    };
    j.append_takes(2, &take).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(CLOSES_TAKEN_VERSION), "a take: its record");
    let books = JournalSnapshotParts {
        takes: std::slice::from_ref(&take),
        ..JournalSnapshotParts::default()
    };
    j.append_snap(3, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[1], JournalRecord::OrderTakeClose { take: t, .. } if *t == take);
    assert_matches!(&back[2], JournalRecord::Snapshot { takes: t, .. } if t == std::slice::from_ref(&take));
    let v47 = check_between(CLOSES_TAKEN_VERSION, MIN_READABLE_VERSION, CANCEL_FILLED_VERSION);
    assert_eq!(
        v47.unwrap_err().to_string(),
        "journal format version mismatch: got 48, this build reads 42..=47",
        "what a build of format 47 answers it"
    );
}

/// **A `Snapshot` holding a modify chain's fresh-mint member is stamped 49** (`snap_version_needed`,
/// `CHAIN_MEMBERS_VERSION`): its engine's row writes the members at a new position, which an older build skips, so such a
/// build refuses the journal instead of restoring an engine a cancel by such a member cannot reach the chain through;
/// an engine with none keeps the base, and the record reads back whole.
#[test]
fn a_snapshot_holding_a_chain_member_raises_the_segment_to_49() {
    let dir = tmp_dir("chain-members-snapshot");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_snap(1, &snap_engines(), "sess", 0, 0, JournalSnapshotParts::default(), 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "no chain member: the base");
    let mut engines = snap_engines();
    engines[0].chain_members = vec![(key("fresh-1"), key("root"))];
    j.append_snap(2, &engines, "sess", 0, 0, JournalSnapshotParts::default(), 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(CHAIN_MEMBERS_VERSION), "a chain member: its rows");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    let JournalRecord::Snapshot { engines: e, .. } = &back[1] else { panic!("a Snapshot") };
    assert_eq!(e[0].chain_members, engines[0].chain_members);
    let older = check_between(CHAIN_MEMBERS_VERSION, MIN_READABLE_VERSION, CLOSES_TAKEN_VERSION);
    assert_eq!(
        older.unwrap_err().to_string(),
        format!(
            "journal format version mismatch: got {CHAIN_MEMBERS_VERSION}, this build reads \
             {MIN_READABLE_VERSION}..={CLOSES_TAKEN_VERSION}"
        ),
        "what an older build answers it"
    );
}

/// **…and so is one whose only member sits on the book of an account WAITING for its venue** (`Snapshot.awaiting_engines`,
/// which a late join restores with its rows): an older build would read that book and drop its rows in silence.
#[test]
fn a_snapshot_whose_waiting_book_holds_a_chain_member_raises_the_segment_to_49() {
    let dir = tmp_dir("chain-members-awaiting");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let mut waiting = snap_engines();
    waiting[0].chain_members = vec![(key("fresh-1"), key("root"))];
    let parts = JournalSnapshotParts { awaiting_engines: &waiting[..1], ..Default::default() };
    j.append_snap(1, &snap_engines(), "sess", 0, 0, parts, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(
        stamp(&seg),
        raised(CHAIN_MEMBERS_VERSION),
        "a waiting book's chain member: its rows"
    );
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    let JournalRecord::Snapshot { awaiting_engines, .. } = &back[0] else { panic!("a Snapshot") };
    assert_eq!(awaiting_engines[0].chain_members, waiting[0].chain_members);
}

/// A mount's strategy file (2b's J30) rides the stored-words step: every segment is stamped
/// `STORED_WORDS_VERSION` from its first byte (it is the base), a `Snapshot` whose mount row names no file writes no
/// key of it, and the record reads back whole.
#[test]
fn a_strategy_file_mount_rides_the_stored_words_step_and_a_row_without_one_writes_no_key() {
    let dir = tmp_dir("stored-words-mount");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let rows = vec![crate::JournalSnapshotMountAttribution {
        mount_id: "m".into(),
        size: 1.0,
        ..Default::default()
    }];
    let books =
        JournalSnapshotParts { mount_attribution: &rows, ..JournalSnapshotParts::default() };
    j.append_snap(1, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::BINARY_VERSION, "every named segment is 34 from its first byte");
    let written = String::from_utf8_lossy(&std::fs::read(&seg).unwrap()).into_owned();
    assert!(!written.contains("strategy_file"), "a row naming no file writes no key");

    let file =
        crate::JournalStrategyFile { path: "grid.rhai".into(), sha256: "ab".repeat(32), sdk: None };
    let seq = j.append_strategy_file_mounted(2, "m".into(), &file).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(
        stamp(&seg),
        super::BINARY_VERSION,
        "the stored-words record needs no raise: the base is above it"
    );
    assert_eq!(super::STORED_WORDS_VERSION, 30, "the stored-words step is history, below the base");
    drop(j);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(34));
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(
        &back[1],
        JournalRecord::StrategyFileMounted { sequence: s, now_ms: 2, mount_id, strategy_file }
            if *s == seq && mount_id.name() == "m" && *strategy_file == file
    );
}

/// The floor is still a hard wall in the other direction: a version BELOW
/// `MIN_READ_ONLY_VERSION` is a shape this build cannot parse, so it must fail loudly rather
/// than drop records as a torn tail.
#[test]
fn a_version_below_the_supported_floor_is_still_an_explicit_error() {
    let dir = tmp_dir("version-below-floor");
    let config = small_config();
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &ingest(0)).unwrap();
    j.write_fence().wait().unwrap();
    drop(j);
    let seg = segment_files(&dir).remove(0);
    let mut bytes = std::fs::read(&seg).unwrap();
    bytes[4..8].copy_from_slice(&(super::MIN_READ_ONLY_VERSION - 1).to_le_bytes());
    std::fs::write(&seg, bytes).unwrap();
    assert_eq!(
        Journal::read_all(&dir, &table()).unwrap_err().kind(),
        io::ErrorKind::InvalidData,
        "a pre-floor segment is an explicit InvalidData error, not a silent mis-parse"
    );
}

/// A rebalance's law state as the core journals it (`serde_json` of its `vike_execution::rebalance::RebalanceLaw`).
fn rebalance_state() -> serde_json::Value {
    serde_json::to_value(vike_execution::rebalance::RebalanceLaw {
        request: vike_model::RebalanceRequest {
            label: "basket".into(),
            id: vike_model::OrderStrategyId::new(7),
            legs: vec![vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.4 }],
            options: vike_model::RebalanceOptions::default(),
        },
        phase: vike_execution::rebalance::RebalancePhase::Reducing,
        waiting: Vec::new(),
        children: Vec::new(),
        wanted: Vec::new(),
        at_plan: vec![("BTCUSDT".into(), 1.0)],
        at_release: Vec::new(),
        notes: Vec::new(),
        restarted: false,
    })
    .expect("a document")
}

/// A rebalance's step doing `verb`.
fn rebalance_step(verb: vike_execution::RebalanceVerb) -> vike_execution::Ingest {
    vike_execution::Ingest::Command(vike_execution::Command::Rebalance(Box::new(
        vike_execution::RebalanceStep {
            mount_id: "m".into(),
            label: "basket".into(),
            id: vike_model::OrderStrategyId::new(7),
            verb,
        },
    )))
}

/// **A law's state raises the segment to 44, lazily** (`LAW_ROW_VERSION`): a rebalance's end and a `Snapshot` holding
/// no law keep the base (42); the first step holding a law's state raises the stamp before its frame, and it reads
/// back as the document it was, at boot too; the segment resumes; a build of format 43 refuses it in `check_version`'s
/// words, the ones its deploy's pre-flight reads.
#[test]
fn a_law_state_raises_the_segment_to_44_lazily() {
    let dir = tmp_dir("law-row-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let filled =
        vike_execution::RebalanceVerb::End(vike_execution::rebalance::RebalanceEnd::Filled);
    j.append_command(1, &rebalance_step(filled)).unwrap();
    j.append_snap(2, &snap_engines(), "sess", 0, 0, JournalSnapshotParts::default(), 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "no law's state: the base");
    let state = rebalance_state();
    j.append_command(3, &rebalance_step(vike_execution::RebalanceVerb::State(state.clone())))
        .unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(
        stamp(&seg),
        raised(LAW_ROW_VERSION),
        "the first law's state raises it before its frame"
    );
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 3);
    assert_matches!(
        &back[2],
        JournalRecord::Command {
            message: vike_execution::Ingest::Command(vike_execution::Command::Rebalance(r)),
            ..
        } if matches!(&r.verb, vike_execution::RebalanceVerb::State(s) if *s == state)
    );
    let (located, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((located.len(), halt.is_none()), (3, true), "the boot's read takes it");
    let mut j = Journal::open(&dir, small_config()).expect("a v44 segment resumes");
    j.share_order_sessions(table());
    j.append_command(4, &ingest(4)).unwrap();
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 4);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(raised(LAW_ROW_VERSION)));
    let v43 = check_between(LAW_ROW_VERSION, MIN_READABLE_VERSION, LIST_VERSION);
    assert_eq!(
        v43.unwrap_err().to_string(),
        "journal format version mismatch: got 44, this build reads 42..=43",
        "what a build of format 43 answers it, the words its deploy's pre-flight reads"
    );
}

/// **A reason and an unknown account written as causes raise nothing** (format 44's other half): a build before it
/// reads the reason as empty and the account as unknown, never flat, so both keep the base (42) and read back whole.
#[test]
fn a_cause_coded_reason_and_unknown_account_keep_the_base() {
    let dir = tmp_dir("cause-no-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let causes = [crate::JournalReportsUnverifiedCause::WatchdogTicks { count: 2 }.error_code()];
    j.append_execution_reports_unverified(1, "j-1", (0, 3), (Some(1), Some(3)), &[], &causes)
        .unwrap();
    let accounts = vec![crate::JournalPositionSnapshotAccount {
        venue: vike_model::Venue::Bybit,
        account: vike_model::accounts::account_keys::AccountLabel::Default,
        positions: Vec::new(),
        unknown: Some(crate::JournalPositionUnknownCause::MovedAside.error_code()),
    }];
    j.append_position_snapshot(2, &accounts).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "no stamp: the rollback stays open");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[0], JournalRecord::ExecutionReportsUnverified { causes: c, .. } if *c == causes);
    assert_matches!(&back[1], JournalRecord::PositionSnapshot { accounts: a, .. } if *a == accounts);
}

/// **A bracket naming a TYPED stem raises the segment to 51, lazily** (`BRACKET_STEM_TYPED_VERSION`, the compile
/// fence's P7): a bracket naming no stem, or a text that is no stem (its text, as format 25 wrote it), keeps the base
/// (50); the first naming a stem the door typed (its parts) raises the stamp before its frame; each reads back as it
/// was written, at boot too, and the segment resumes; a build of format 50 refuses it in `check_version`'s words.
#[test]
fn a_bracket_naming_a_typed_stem_raises_the_segment_to_51_lazily() {
    use vike_order_sessions::test_support::{key, stem_key};
    let dir = tmp_dir("bracket-stem-typed-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let bracket = |stem| vike_model::OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 90.0,
        take_profit: 110.0,
        account: None,
        order_client_id: stem,
    };
    let specs = [
        bracket(None),
        bracket(Some(key("notastem"))),
        bracket(Some(stem_key("C000007k3x9q2m7d1p4"))),
    ];
    let submit =
        |spec: &vike_model::OrderBracket| vike_model::OrderIntent::Bracket(Box::new(spec.clone()));
    for (i, spec) in specs[..2].iter().enumerate() {
        j.append_strategy_submit(i as i64, "m".into(), &submit(spec), None).unwrap();
    }
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "no stem, or a text that is none: the base");
    j.append_strategy_submit(2, "m".into(), &submit(&specs[2]), None).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), 51, "the first typed stem raises it before its frame");
    drop(j);
    let read = |records: Vec<JournalRecord>| -> Vec<vike_model::OrderBracket> {
        records
            .into_iter()
            .map(|r| match r {
                JournalRecord::StrategySubmit {
                    intent: vike_model::OrderIntent::Bracket(spec),
                    ..
                } => *spec,
                other => panic!("a bracket's submit: {other:?}"),
            })
            .collect()
    };
    assert_eq!(read(Journal::read_all(&dir, &table()).unwrap()), specs, "each as it was written");
    let (located, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((located.len(), halt.is_none()), (3, true), "the boot's read takes it");
    let mut j = Journal::open(&dir, small_config()).expect("a v51 segment resumes");
    j.share_order_sessions(table());
    j.append_command(3, &ingest(3)).unwrap();
    drop(j);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(51));
    assert_eq!(
        check_between(51, MIN_READABLE_VERSION, 50).unwrap_err().to_string(),
        "journal format version mismatch: got 51, this build reads 42..=50",
        "what a build of format 50 answers it, the words its deploy's pre-flight reads"
    );
}
