//! The version-compat tests: the stamped version, the readable range and both refusal edges.

use super::*;
use crate::record::JournalSnapshotParts;
use crate::segment::segment_path;
use crate::testutil::*;
use crate::{Journal, JournalRecord};
use std::assert_matches;
use vike_order_sessions::test_support::table;

#[test]
fn version_mismatch_on_read_is_an_explicit_error() {
    let dir = tmp_dir("version");
    let config = small_config();
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    for i in 0..5 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
        j.write_fence().wait().unwrap();
    }
    drop(j);
    // Overwrite the header VERSION (bytes[4..8]) with a future version. MAGIC still matches, so
    // this is NOT a foreign file (skipped) nor a torn tail (dropped) — it is OUR journal in an
    // unknown format, which must surface LOUDLY rather than silently mis-parse.
    // `segment_files` (not the first `read_dir` entry) — the dir also holds the `LOCK` sentinel.
    let seg = segment_files(&dir).remove(0);
    let mut bytes = std::fs::read(&seg).unwrap();
    bytes[4..8].copy_from_slice(&(VERSION + 1).to_le_bytes());
    std::fs::write(&seg, bytes).unwrap();
    let err = Journal::read_all(&dir, &table()).unwrap_err();
    assert_eq!(
        err.kind(),
        io::ErrorKind::InvalidData,
        "a MAGIC-matching, VERSION-mismatching segment is an explicit InvalidData error"
    );
}

/// The WRITE-RESUME twin of `version_mismatch_on_read_is_an_explicit_error` above: that one
/// exercises the READ path (`read_all`); this one exercises the branch a live restart actually
/// hits FIRST — `Journal::open` → `map_segment`'s "resuming an EXISTING segment" arm
/// (~line 227) — which must refuse to append this build's frames into a segment stamped with an
/// UNSUPPORTED format version, rather than silently reinterpreting/overwriting it. Uses a
/// FORWARD version (`VERSION + 1`), the case that stays a hard error under the compat range;
/// the supported-older case is covered by
/// `resuming_an_older_supported_version_upgrades_the_stamp_and_appends`. Hand-write a segment
/// header (MAGIC matches, version does not) with no `Journal` in the loop, since going
/// through `open`/`append_*` would only ever stamp the CURRENT `VERSION`.
#[test]
fn open_refuses_to_resume_a_segment_with_an_unsupported_version() {
    let dir = tmp_dir("write-resume-version");
    let config = small_config();
    let seg = segment_path(&dir, 0);
    let mut header = vec![0u8; HEADER];
    header[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    header[4..8].copy_from_slice(&(VERSION + 1).to_le_bytes());
    header[8..16].copy_from_slice(&0u64.to_le_bytes());
    std::fs::write(&seg, &header).unwrap();

    // `Journal` holds an `MmapMut` (no `Debug` impl), so `unwrap_err()` isn't available
    // here the way it is on `read_all`'s `io::Result<Vec<JournalRecord>>` above — match instead.
    match Journal::open(&dir, config) {
        Ok(_) => panic!(
            "resuming a MAGIC-matching, VERSION-mismatching segment must fail loudly on open, \
                 not silently truncate/reinterpret it"
        ),
        Err(e) => assert_eq!(e.kind(), io::ErrorKind::InvalidData),
    }
}

#[test]
fn version_is_51() {
    assert_eq!(super::VERSION, 51);
    assert_eq!(super::BRACKET_STEM_TYPED_VERSION, 51, "a bracket's typed stem, a lazy step");
    assert_eq!(
        super::COMMISSION_NAMES_VERSION,
        50,
        "a trade's charge named «commission», the base"
    );
    assert_eq!(
        super::CHAIN_MEMBERS_VERSION,
        49,
        "an engine snapshot's modify-chain members, a lazy step"
    );
    assert_eq!(super::CLOSES_TAKEN_VERSION, 48, "a flatten's take, a lazy step");
    assert_eq!(
        super::CANCEL_FILLED_VERSION,
        47,
        "a cancel's venue-stated filled quantity, a lazy step"
    );
    assert_eq!(super::CHASE_STOP_VERSION, 46, "a chaser's typed stop, a lazy step");
    assert_eq!(super::TYPED_PARAM_VERSION, 45, "an error's typed param kinds, a lazy step");
    assert_eq!(super::LAW_ROW_VERSION, 44, "a law's state as its row, a lazy step");
    assert_eq!(super::LIST_VERSION, 43, "an error's list param, a lazy step");
    assert_eq!(super::NO_TEXT_VERSION, 42, "no words on a refusal record, a floor step");
    assert_eq!(super::LAW_END_VERSION, 41, "a law end canceled with its cause, a lazy step");
    assert_eq!(super::STAND_IN_VERSION, 40, "an engine snapshot's stand-in, a lazy step");
    assert_eq!(super::TYPED_VERSION, 39, "the typed payload (decision 0316)");
    assert_eq!(super::BASE_VERSION, 50, "every new segment is typed and stamped above the floor");
}

/// **A typed journal is stamped at the base (42) from its first byte, and no record of a lazy step raises it**: every
/// lazy step of 19..=41 is below the base, so the records that raised a named segment (a rebalance and its ids, a count of
/// repeated denials, a moment's timeout, a `Snapshot` holding an emulated child's id) leave the stamp where it is, and
/// read back whole.
#[test]
fn a_typed_journal_is_stamped_at_the_base_and_no_record_raises_it() {
    let dir = tmp_dir("typed-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "the base, from the first byte");
    let request = vike_model::RebalanceRequest {
        label: "basket".into(),
        id: vike_model::OrderStrategyId::new(7),
        legs: vec![vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.4 }],
        options: vike_model::RebalanceOptions::default(),
    };
    let intent = vike_model::OrderIntent::Rebalance(Box::new(request));
    j.append_strategy_submit(1, "m".into(), &intent, None).unwrap();
    let series = [vike_model::SeriesKey::from_words("sim", "ETHUSDT", "1h").expect("a series")];
    let superseded = crate::MomentTimeoutCause::Superseded;
    j.append_moment_timeout(2, vike_model::Venue::Sim, 3_600_000, &series, &[], superseded)
        .unwrap();
    let emulated = vec![crate::JournalSnapshotOrderEmulation {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Sim,
        ),
        mount_id: Some("m".into()),
        request: vike_model::OrderRequest::default(),
        child: Some(vike_order_sessions::test_support::key("c1")),
        child_id: vike_model::OrderStrategyId::new(3),
        children: Vec::new(),
        filled: 0.0,
        average_price: 0.0,
        child_qty: 0.0,
        child_filled: 0.0,
        law: serde_json::Value::Null,
    }];
    let books = JournalSnapshotParts { emulated: &emulated, ..JournalSnapshotParts::default() };
    j.append_snap(3, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "no record raises a typed segment");
    drop(j);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(BASE_VERSION));
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 3);
    assert_matches!(
        &back[0],
        JournalRecord::StrategySubmit { intent: vike_model::OrderIntent::Rebalance(r), .. }
            if r.id == vike_model::OrderStrategyId::new(7)
    );
    assert_matches!(&back[2], JournalRecord::Snapshot { emulated: e, .. } if *e == emulated);
}

/// **A stand-in (format 40's lazy step) raises nothing at the base (42)**: a `Snapshot` holding one (a stopped primary,
/// the no-account placeholder) keeps the stamp, and its engines read back with their accounts and flags.
#[test]
fn a_snapshot_holding_a_stand_in_keeps_the_base_and_reads_back() {
    use vike_model::accounts::account_keys::AccountRef;
    let dir = tmp_dir("stand-in-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let alt = AccountRef::from_word("sim#ALT").expect("a key");
    let mut engines = snap_engines();
    engines[0].route_key = Some(alt);
    j.append_snap(1, &engines, "sess", 0, 0, JournalSnapshotParts::default(), 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "no stand-in (a labelled account's book): the base");
    let placeholder = AccountRef::sole_account_of(vike_model::Venue::User);
    let mut stand_ins = engines.clone();
    stand_ins[0].stand_in = true;
    stand_ins.push(snap_engines().remove(0));
    (stand_ins[1].route_key, stand_ins[1].stand_in) = (Some(placeholder), true);
    j.append_snap(2, &stand_ins, "sess", 0, 0, JournalSnapshotParts::default(), 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), BASE_VERSION, "a Snapshot holding a stand-in raises nothing");
    drop(j);
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(BASE_VERSION));
    let back = Journal::read_all(&dir, &table()).unwrap();
    let json = |e: &[vike_execution::EngineSnapshot]| serde_json::to_string(e).unwrap();
    let JournalRecord::Snapshot { engines: e, .. } = &back[0] else { panic!("a Snapshot") };
    assert_eq!(json(e), json(&engines));
    assert_eq!(e[0].account(), (alt, false));
    let JournalRecord::Snapshot { engines: e, .. } = &back[1] else { panic!("a Snapshot") };
    assert_eq!(json(e), json(&stand_ins));
    assert_eq!((e[0].account(), e[1].account()), ((alt, true), (placeholder, true)));
}

/// **A law end canceled with its cause (format 41's lazy step, SPEC_NO_TEXT §3.4) raises nothing at the base (42)**: an
/// emulated parent's or a rebalance's end, filled or canceled, keeps the stamp, and each reads back with its cause and
/// error.
#[test]
fn a_law_end_canceled_with_its_cause_keeps_the_base_and_reads_back() {
    use vike_execution::rebalance::{RebalanceEnd, RebalanceEnded};
    use vike_execution::{
        Command, EmulatedEnd, EmulatedStep, EmulatedVerb, Ingest, RebalanceStep, RebalanceVerb,
    };
    use vike_model::events::CancelCause;
    let emulated = |end: EmulatedEnd| {
        Ingest::Command(Command::Emulated(Box::new(EmulatedStep {
            parent: vike_order_sessions::test_support::key("p1"),
            mount_id: None,
            verb: EmulatedVerb::End(end),
        })))
    };
    let rebalance = |end: RebalanceEnd| {
        Ingest::Command(Command::Rebalance(Box::new(RebalanceStep {
            mount_id: "m".into(),
            label: "basket".into(),
            id: vike_model::OrderStrategyId::new(7),
            verb: RebalanceVerb::End(end),
        })))
    };
    let node = RebalanceEnd::by_node(&RebalanceEnded::Stopped {
        name: "rebalance 7 (basket)".into(),
        why: "restart: increases not sent".into(),
    });
    let ends = [
        (
            "emulated-end-stamp",
            emulated(EmulatedEnd::Filled),
            emulated(EmulatedEnd::Canceled { cause: CancelCause::User, error: None }),
        ),
        ("rebalance-end-stamp", rebalance(RebalanceEnd::Filled), rebalance(node.clone())),
    ];
    for (name, filled, canceled) in ends {
        let dir = tmp_dir(name);
        let mut j = Journal::open(&dir, small_config()).unwrap();
        j.share_order_sessions(table());
        let seg = segment_files(&dir).remove(0);
        j.append_command(1, &filled).unwrap();
        j.write_fence().wait().unwrap();
        assert_eq!(stamp(&seg), BASE_VERSION, "{name}: a filled end keeps the base");
        j.append_command(2, &canceled).unwrap();
        j.write_fence().wait().unwrap();
        assert_eq!(stamp(&seg), BASE_VERSION, "{name}: a canceled end raises nothing");
        drop(j);
        let back = Journal::read_all(&dir, &table()).unwrap();
        let verb = |i: usize| match &back[i] {
            JournalRecord::Command { message, .. } => format!("{message:?}"),
            other => panic!("{other:?}"),
        };
        assert_eq!((verb(0), verb(1)), (format!("{filled:?}"), format!("{canceled:?}")), "{name}");
    }
}

/// **A `Snapshot` holding an iceberg's law state raises the segment to 44** (format 44's lazy step, which covers format
/// 41's typed STOP): a working iceberg's document (`stopped` null) raises it as a stopped one would, and the stopped
/// one reads back as written.
#[test]
fn a_snapshot_holding_an_icebergs_state_raises_44_and_reads_back() {
    let dir = tmp_dir("iceberg-stop-stamp");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let parent = |law: serde_json::Value| crate::JournalSnapshotOrderEmulation {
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
        law,
    };
    let working = vec![parent(serde_json::json!({ "heard": 1.0, "stopped": null }))];
    let books = JournalSnapshotParts { emulated: &working, ..JournalSnapshotParts::default() };
    j.append_snap(1, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(LAW_ROW_VERSION), "a law's state raises it");
    let stop = serde_json::json!({ "slice_rejected": { "error": { "id": 0 } } });
    let stopped = vec![parent(serde_json::json!({ "heard": 1.0, "stopped": stop }))];
    let books = JournalSnapshotParts { emulated: &stopped, ..JournalSnapshotParts::default() };
    j.append_snap(2, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), raised(LAW_ROW_VERSION), "and stays raised");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[1], JournalRecord::Snapshot { emulated: e, .. } if *e == stopped);
}

/// Pins the COMPATIBILITY RANGES, not just the write version (see the module doc's "Version
/// compatibility contract"): what this build RESUMES and restores from (42..=51: the no-text step is a floor step, as
/// the binary step was, the list, law-row, typed-param, chase-stop, cancel-filled, closes-taken and chain-member steps are lazy,
/// the commission-names step is the base, and the typed bracket stem's is lazy) and what it only READS (31..=41: a JSON
/// journal the binary step moved aside, and every journal the no-text step moved aside, their words dropped). This
/// test is the tripwire that forces either to move by a deliberate, reviewed edit rather than a silent widening.
#[test]
fn the_resumable_range_is_42_to_51_and_the_readable_one_31_to_51() {
    assert_eq!(super::MIN_READABLE_VERSION, 42);
    assert_eq!(super::MIN_READ_ONLY_VERSION, 31);
    assert_eq!(super::VERSION, 51);
    // NB: the floor <= write-version invariant is pinned by the assert_eq!s above; a
    // direct `assert!(MIN_READABLE_VERSION <= VERSION)` is const-foldable and trips
    // clippy::assertions_on_constants under -D warnings.
    assert!(super::check_version(42).is_ok(), "v42 (no words on a refusal record) is the floor");
    assert!(super::check_version(43).is_ok(), "v43 (a list param) is lazy, read and resumed");
    assert!(
        super::check_version(44).is_ok(),
        "v44 (a law's state as its row) is lazy, read and resumed"
    );
    assert!(super::check_version(45).is_ok(), "v45 (a typed param) is lazy, read and resumed");
    assert!(
        super::check_version(46).is_ok(),
        "v46 (a chaser's typed stop) is lazy, read and resumed"
    );
    assert!(
        super::check_version(47).is_ok(),
        "v47 (a cancel's venue-stated filled quantity) is lazy, read and resumed"
    );
    assert!(super::check_version(48).is_ok(), "v48 (a flatten's take) is lazy, read and resumed");
    assert!(
        super::check_version(49).is_ok(),
        "v49 (an engine snapshot's modify-chain members) is lazy, read and resumed"
    );
    assert!(
        super::check_version(50).is_ok(),
        "v50 (a trade's charge named «commission») is the base"
    );
    assert!(
        super::check_version(51).is_ok(),
        "v51 (a bracket's typed stem) is lazy, read and resumed"
    );
    for v in 31..=41 {
        assert!(super::check_version(v).is_err(), "a v{v} journal is never resumed nor restored");
        assert!(super::check_read_only_version(v).is_ok(), "a v{v} journal is read");
    }
    assert!(
        super::check_read_only_version(30).is_err(),
        "a v30 journal names instruments under the old grammar (bybit `BTCUSDT` was the perpetual): a loud error, never a silent mis-read"
    );
    assert!(super::check_read_only_version(4).is_err(), "far below the floor is a loud error too");
    for check in [super::check_version, super::check_read_only_version] {
        assert!(check(52).is_err(), "a FORWARD version is a loud error");
    }
    // The words `deploy/docker/vikectl`'s pre-flight reads to move a journal aside.
    let words = super::check_version(41).unwrap_err().to_string();
    assert_eq!(words, "journal format version mismatch: got 41, this build reads 42..=51");
}

/// **The rebalance step is LAZY**: a journal none of whose strategies rebalances keeps the base, 34, so the build before
/// it still reads it; its first frame carrying an `OrderIntent::Rebalance` (a strategy's submit, or a command naming
/// one) raises the header to 37, and the record reads back whole.
#[test]
fn the_header_rises_to_37_only_with_a_rebalance() {
    let dir = tmp_dir("rebalance-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_command(1, &ingest(0)).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), 34, "no rebalance: the base");
    let request = vike_model::RebalanceRequest {
        label: "basket".into(),
        id: None,
        legs: vec![
            vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.4 },
            vike_model::RebalanceLeg { leg: "SOLUSDT".into(), weight: 0.2 },
        ],
        options: vike_model::RebalanceOptions { buffer: Some(0.01), min_order: 0.001 },
    };
    let intent = vike_model::OrderIntent::Rebalance(Box::new(request.clone()));
    let seq = j.append_strategy_submit(5, "m".into(), &intent, None).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_VERSION);
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(
        &back[1],
        JournalRecord::StrategySubmit { sequence: s, now_ms: 5, intent: vike_model::OrderIntent::Rebalance(r), .. }
            if *s == seq && **r == request
    );
}

/// **The core's work on a rebalance rides the SAME lazy step**: a `Snapshot` with no rebalance writes no `rebalances`
/// key and keeps the base, 34; a `Snapshot` holding one raises the header to 37 on its own, and so does a journal's
/// first `Command::Rebalance` step (a v36 build parses neither); both read back whole.
#[test]
fn the_header_rises_to_37_with_a_rebalance_step_or_a_snapshot_holding_one() {
    let dir = tmp_dir("rebalance-book-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_snap(1, &snap_engines(), "sess", 0, 0, JournalSnapshotParts::default(), 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), 34, "no rebalance: the base");
    let written = String::from_utf8_lossy(&std::fs::read(&seg).unwrap()).into_owned();
    assert!(!written.contains("rebalances"), "an empty book writes no key");
    let book = vec![crate::JournalSnapshotRebalance {
        mount_id: "m".into(),
        label: "basket".into(),
        id: None,
        // a law's state stamps format 44, which a named journal does not take: the book is what this step stamps
        law: serde_json::Value::Null,
        children: Vec::new(),
    }];
    let books = JournalSnapshotParts { rebalances: &book, ..JournalSnapshotParts::default() };
    j.append_snap(2, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_VERSION, "a Snapshot holding a rebalance raises it");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[1], JournalRecord::Snapshot { rebalances, .. } if *rebalances == book);

    let dir = tmp_dir("rebalance-step-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_command(1, &ingest(0)).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), 34);
    let step = vike_execution::Ingest::Command(vike_execution::Command::Rebalance(Box::new(
        vike_execution::RebalanceStep {
            mount_id: "m".into(),
            label: "basket".into(),
            id: None,
            verb: vike_execution::RebalanceVerb::End(
                vike_execution::rebalance::RebalanceEnd::Filled,
            ),
        },
    )));
    let seq = j.append_command(2, &step).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_VERSION, "a rebalance's step raises it");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(
        &back[1],
        JournalRecord::Command {
            sequence: s,
            message: vike_execution::Ingest::Command(vike_execution::Command::Rebalance(r)),
            ..
        } if *s == seq && r.label == "basket" && r.id.is_none()
            && matches!(&r.verb, vike_execution::RebalanceVerb::End(vike_execution::rebalance::RebalanceEnd::Filled))
    );
}

/// **The rebalance-id step is LAZY** (decision 0313): a rebalance whose broker stamped no id raises the header to 37
/// only, and writes no `id` key (the bytes a v37 build wrote); the first frame carrying the id raises it to 38, and both
/// read back whole.
#[test]
fn the_header_rises_to_38_only_with_a_rebalance_id() {
    let dir = tmp_dir("rebalance-id-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let request = vike_model::RebalanceRequest {
        label: "basket".into(),
        id: None,
        legs: vec![vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.4 }],
        options: vike_model::RebalanceOptions::default(),
    };
    let unstamped = vike_model::OrderIntent::Rebalance(Box::new(request.clone()));
    j.append_strategy_submit(1, "m".into(), &unstamped, None).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_VERSION, "no id: the step before");
    assert!(!holds_key(&seg, "id"), "no id writes no key");
    let stamped =
        vike_model::RebalanceRequest { id: vike_model::OrderStrategyId::new(7), ..request };
    let intent = vike_model::OrderIntent::Rebalance(Box::new(stamped.clone()));
    let seq = j.append_strategy_submit(2, "m".into(), &intent, None).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_ID_VERSION);
    assert!(holds_key(&seg, "id"));
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(
        &back[1],
        JournalRecord::StrategySubmit { sequence: s, now_ms: 2, intent: vike_model::OrderIntent::Rebalance(r), .. }
            if *s == seq && **r == stamped
    );
}

/// **The core's work on the ids rides the SAME lazy step**: a `Snapshot` whose rebalance book names no id raises the
/// header to 37 only, one naming the rebalance's id to 38; a rebalance's step naming no id raises it to 37, one naming
/// its rebalance's id, or a `Children` step naming a child's id, to 38. Each reads back whole.
#[test]
fn the_header_rises_to_38_with_a_rebalance_steps_id_a_childs_id_or_a_snapshot_holding_one() {
    let row = |id: Option<u64>| crate::JournalSnapshotRebalance {
        mount_id: "m".into(),
        label: "basket".into(),
        id: id.and_then(vike_model::OrderStrategyId::new),
        // a law's state stamps format 44, which a named journal does not take: the book is what this step stamps
        law: serde_json::Value::Null,
        children: Vec::new(),
    };
    let dir = tmp_dir("rebalance-id-book-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let old = vec![row(None)];
    let books = JournalSnapshotParts { rebalances: &old, ..JournalSnapshotParts::default() };
    j.append_snap(1, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_VERSION, "a book naming no id: the step before");
    let book = vec![row(Some(7))];
    let books = JournalSnapshotParts { rebalances: &book, ..JournalSnapshotParts::default() };
    j.append_snap(2, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_ID_VERSION, "a book naming its id raises it");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[0], JournalRecord::Snapshot { rebalances, .. } if *rebalances == old);
    assert_matches!(&back[1], JournalRecord::Snapshot { rebalances, .. } if *rebalances == book);

    let step = |id: Option<u64>, verb: vike_execution::RebalanceVerb| {
        vike_execution::Ingest::Command(vike_execution::Command::Rebalance(Box::new(
            vike_execution::RebalanceStep {
                mount_id: "m".into(),
                label: "basket".into(),
                id: id.and_then(vike_model::OrderStrategyId::new),
                verb,
            },
        )))
    };
    let child = vike_execution::RebalanceChildRef {
        label: "BTCUSDT/basket".into(),
        reduce_only: true,
        order_client_id: vike_order_sessions::test_support::key("c1"),
        id: vike_model::OrderStrategyId::new(8),
    };
    let filled = || vike_execution::rebalance::RebalanceEnd::Filled;
    let named = [
        ("rebalance-id-step-stamp", step(Some(7), vike_execution::RebalanceVerb::End(filled()))),
        (
            "rebalance-child-id-stamp",
            step(None, vike_execution::RebalanceVerb::Children(vec![child.clone()])),
        ),
    ];
    for (name, last) in named {
        let dir = tmp_dir(name);
        let mut j = Journal::open_named(&dir, small_config()).unwrap();
        j.share_order_sessions(table());
        let seg = segment_files(&dir).remove(0);
        j.append_command(1, &step(None, vike_execution::RebalanceVerb::End(filled()))).unwrap();
        j.write_fence().wait().unwrap();
        assert_eq!(stamp(&seg), super::REBALANCE_VERSION, "{name}: no id, the step before");
        let seq = j.append_command(2, &last).unwrap();
        j.write_fence().wait().unwrap();
        assert_eq!(stamp(&seg), super::REBALANCE_ID_VERSION, "{name}");
        drop(j);
        let back = Journal::read_all(&dir, &table()).unwrap();
        assert_matches!(
            &back[1],
            JournalRecord::Command {
                sequence: s,
                message: vike_execution::Ingest::Command(vike_execution::Command::Rebalance(r)),
                ..
            } if *s == seq && r.label == "basket"
                && (r.id == vike_model::OrderStrategyId::new(7)
                    || matches!(&r.verb, vike_execution::RebalanceVerb::Children(c) if *c == vec![child.clone()]))
        );
    }
}

/// **An emulated parent's child id rides the same lazy step**: a `Snapshot` whose emulated parent names no child id
/// keeps the base and writes no `child_id` key; one naming it raises the header to 38, and both read back whole.
#[test]
fn the_header_rises_to_38_with_an_emulated_childs_id() {
    let row = |id: Option<u64>| crate::JournalSnapshotOrderEmulation {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Sim,
        ),
        mount_id: Some("m".into()),
        request: vike_model::OrderRequest::default(),
        child: Some(vike_order_sessions::test_support::key("c1")),
        child_id: id.and_then(vike_model::OrderStrategyId::new),
        children: Vec::new(),
        filled: 0.0,
        average_price: 0.0,
        child_qty: 0.0,
        child_filled: 0.0,
        law: serde_json::Value::Null,
    };
    let dir = tmp_dir("emulated-child-id-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    let old = vec![row(None)];
    let books = JournalSnapshotParts { emulated: &old, ..JournalSnapshotParts::default() };
    j.append_snap(1, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::BINARY_VERSION, "no child id: the named base");
    assert!(!holds_key(&seg, "child_id"), "no child id writes no key");
    let book = vec![row(Some(3))];
    let books = JournalSnapshotParts { emulated: &book, ..JournalSnapshotParts::default() };
    j.append_snap(2, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::REBALANCE_ID_VERSION, "a child id raises it");
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(&back[0], JournalRecord::Snapshot { emulated, .. } if *emulated == old);
    assert_matches!(&back[1], JournalRecord::Snapshot { emulated, .. } if *emulated == book);
}

/// **The denied-repeat step is LAZY**: a journal that never coalesces a denial keeps the base, 34, from its first
/// byte, so the build before it still reads it; its first `DeniedRepeat` raises the header to 35, and the record
/// reads back whole.
#[test]
fn the_header_rises_to_35_only_with_a_denied_repeat() {
    let dir = tmp_dir("denied-repeat-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_command(1, &ingest(0)).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), 34, "no denial coalesced: the base");
    let repeat = crate::JournalDeniedRepeat {
        mount_id: "m".into(),
        venue: vike_model::Venue::Bybit,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        count: 3,
        first_ms: 2,
        last_ms: 4,
        order_client_id_session: "cafef00d".into(),
        reserved_from: 7,
        reserved_to: 7 + 65_536,
        error: None,
    };
    let seq = j.append_denied_repeat(5, &repeat).unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::DENIED_REPEAT_VERSION);
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(
        &back[1],
        JournalRecord::DeniedRepeat { sequence: s, now_ms: 5, repeat: r } if *s == seq && *r == repeat
    );
}

/// **The moment step is LAZY**: a journal whose moments never time out keeps the base, 34, so the build before it still
/// reads it; its first `MomentTimeout` raises the header to 36, and the record reads back whole, its cause the word.
#[test]
fn the_header_rises_to_36_only_with_a_moment_timeout() {
    let dir = tmp_dir("moment-stamp");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seg = segment_files(&dir).remove(0);
    j.append_command(1, &ingest(0)).unwrap();
    j.write_fence().wait().unwrap();
    // the marker an older build wrote (a segment from before 36) reads on as it did
    j.append_shared_close_timeout(4, "reads", 3_600_000, "sim:BTCUSDT:4h").unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), 34, "no moment timed out: the base");
    let series = [
        vike_model::SeriesKey::from_words("sim", "ETHUSDT", "1h").expect("a series"),
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "4h").expect("a series"),
    ];
    let inputs = [(vike_model::MountId::new("reads"), compact_str::CompactString::from("vix"))];
    let cause = crate::MomentTimeoutCause::Superseded;
    let seq = j
        .append_moment_timeout(5, vike_model::Venue::Sim, 3_600_000, &series, &inputs, cause)
        .unwrap();
    j.write_fence().wait().unwrap();
    assert_eq!(stamp(&seg), super::MOMENT_VERSION);
    drop(j);
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_matches!(
        &back[1],
        JournalRecord::SharedCloseTimeout { now_ms: 4, close_ms: 3_600_000, .. }
    );
    assert_matches!(
        &back[2],
        JournalRecord::MomentTimeout { sequence: s, now_ms: 5, venue, close_ms: 3_600_000, series: got, inputs: i, cause: c }
            if *s == seq && *venue == vike_model::Venue::Sim && *got == series && *i == inputs && *c == cause
    );
    for cause in crate::MomentTimeoutCause::ALL {
        let tag = serde_json::to_value(cause).unwrap();
        assert_eq!(
            tag,
            serde_json::Value::String(cause.word().into()),
            "the serde tag is the word"
        );
    }
}

/// **A v33 journal (JSON frames, the format before the binary step) READS BACK under this build** — the readers a
/// journal moved aside meets (`read_all`, `read_since`, `read_closed_since`) — and is REFUSED by everything that
/// would resume or restore from it: `Journal::open` and the boot restore's `read_all_located`, in `check_version`'s
/// words, before either touches it.
#[test]
fn a_v33_json_journal_reads_back_and_is_never_resumed() {
    let dir = tmp_dir("version-json-read");
    let records: Vec<JournalRecord> = (0..5)
        .map(|i| JournalRecord::Command {
            sequence: i,
            now_ms: 1_000 + i as i64,
            message: ingest(i),
        })
        .collect();
    write_json_segment(&dir, 0, 33, &records, 64 * 1024);
    let seg = segment_files(&dir).remove(0);
    let before = std::fs::read(&seg).unwrap();

    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 5, "every v33 record is readable by this build");
    for (i, r) in back.iter().enumerate() {
        assert_matches!(r, JournalRecord::Command { sequence: seq, .. } if *seq == i as u64);
    }
    assert_eq!(crate::read_since(&dir, 1, &table()).unwrap().len(), 3, "the incremental read too");
    let (page, halt) = crate::read_closed_since(&dir, None, 10, &table()).unwrap();
    assert_eq!((page.len(), halt), (5, None), "and the moved-aside journal's paged read");

    let refused = Journal::read_all_located(&dir, &table()).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
    assert!(refused.to_string().contains("got 33, this build reads 42..=51"), "{refused}");
    match Journal::open(&dir, small_config()) {
        Ok(_) => {
            panic!("a v33 segment must not be resumed with typed frames behind its JSON ones")
        }
        Err(e) => assert_eq!(e.kind(), io::ErrorKind::InvalidData),
    }
    assert_eq!(std::fs::read(&seg).unwrap(), before, "neither refusal touched the segment");
}

/// **A v41 journal (typed, its refusal records maybe in words) READS BACK under this build and is REFUSED at boot**
/// (format 42's floor step, SPEC_NO_TEXT §5): `read_all` reads it, and `Journal::open` and the boot restore's
/// `read_all_located` refuse it in `check_version`'s words, which the deploy's pre-flight reads to move it aside.
#[test]
fn a_v41_journal_reads_back_and_is_refused_at_boot() {
    let dir = tmp_dir("version-41-boot");
    let records: Vec<JournalRecord> = (0..3)
        .map(|i| JournalRecord::Command {
            sequence: i,
            now_ms: 1_000 + i as i64,
            message: ingest(i),
        })
        .collect();
    let mut bytes = crate::typed_segment_bytes(0, &records, 64 * 1024, &table());
    bytes[4..8].copy_from_slice(&super::LAW_END_VERSION.to_le_bytes());
    std::fs::write(segment_path(&dir, 0), &bytes).unwrap();

    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 3, "a v41 journal reads");
    let refused = Journal::read_all_located(&dir, &table()).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        refused.to_string(),
        "journal format version mismatch: got 41, this build reads 42..=51"
    );
    match Journal::open(&dir, small_config()) {
        Ok(_) => panic!("a v41 segment must not be resumed"),
        Err(e) => assert!(e.to_string().contains("got 41, this build reads 42..=51"), "{e}"),
    }
    assert_eq!(std::fs::read(segment_path(&dir, 0)).unwrap(), bytes, "no refusal touched it");
}

/// The header version of a segment file.
fn stamp(seg: &std::path::Path) -> u32 {
    u32::from_le_bytes(std::fs::read(seg).unwrap()[4..8].try_into().unwrap())
}

/// The stamp a lazy step's record leaves on a segment this build began: its step, or the base when the base is above
/// it, as every lazy step is since format 50 ([`BASE_VERSION`], `COMMISSION_NAMES_VERSION`).
fn raised(step: u32) -> u32 {
    step.max(BASE_VERSION)
}

/// Whether a segment's msgpack frames hold the map key `key` (a fixstr: every key here is under 32 bytes).
fn holds_key(seg: &std::path::Path, key: &str) -> bool {
    let mut needle = vec![0xa0 | key.len() as u8];
    needle.extend_from_slice(key.as_bytes());
    std::fs::read(seg).unwrap().windows(needle.len()).any(|w| w == needle)
}

#[path = "format_tests/lazy_steps.rs"]
#[cfg(test)]
mod lazy_steps;
