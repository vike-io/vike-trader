//! The version-compat tests: the stamped version, the readable range and both refusal edges.

use super::*;
use crate::record::JournalSnapshotParts;
use crate::segment::segment_path;
use crate::testutil::*;
use crate::{Journal, JournalRecord};
use std::assert_matches;
use vike_model::test_support::table;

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
fn version_is_50() {
    assert_eq!(super::VERSION, 50);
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
        child: Some(vike_model::test_support::key("c1")),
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
            parent: vike_model::test_support::key("p1"),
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
/// compatibility contract"): what this build RESUMES and restores from (42..=50: the no-text step is a floor step, as
/// the binary step was, the list, law-row, typed-param, chase-stop, cancel-filled, closes-taken and chain-member steps are lazy,
/// and the commission-names step is the base) and what it only READS (31..=41: a JSON
/// journal the binary step moved aside, and every journal the no-text step moved aside, their words dropped). This
/// test is the tripwire that forces either to move by a deliberate, reviewed edit rather than a silent widening.
#[test]
fn the_resumable_range_is_42_to_50_and_the_readable_one_31_to_50() {
    assert_eq!(super::MIN_READABLE_VERSION, 42);
    assert_eq!(super::MIN_READ_ONLY_VERSION, 31);
    assert_eq!(super::VERSION, 50);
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
        assert!(check(51).is_err(), "a FORWARD version is a loud error");
    }
    // The words `deploy/docker/vikectl`'s pre-flight reads to move a journal aside.
    let words = super::check_version(41).unwrap_err().to_string();
    assert_eq!(words, "journal format version mismatch: got 41, this build reads 42..=50");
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
        order_client_id: vike_model::test_support::key("c1"),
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
        child: Some(vike_model::test_support::key("c1")),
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
    assert!(refused.to_string().contains("got 33, this build reads 42..=50"), "{refused}");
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
        "journal format version mismatch: got 41, this build reads 42..=50"
    );
    match Journal::open(&dir, small_config()) {
        Ok(_) => panic!("a v41 segment must not be resumed"),
        Err(e) => assert!(e.to_string().contains("got 41, this build reads 42..=50"), "{e}"),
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

/// A venue's `OrderRejected` whose error is `error`, as the core journals one.
fn rejected(error: vike_errors::ErrorCode) -> vike_execution::Ingest {
    vike_execution::Ingest::Event(vike_model::events::Event::OrderRejected(
        vike_model::events::OrderRejected {
            order_client_id: vike_model::test_support::key("c1"),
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
    let cancel = vike_model::OrderIntent::Cancel(vike_model::test_support::key("c9"));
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
    let cancel = vike_model::OrderIntent::Cancel(vike_model::test_support::key("c9"));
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
            law: serde_json::json!({"stopped": {"slice_rejected": {"error": error}}}),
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
        order_client_id: vike_model::test_support::key("c1"),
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
    let key = vike_model::test_support::key;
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
    engines[0].chain_members = vec![("fresh-1".into(), "root".into())];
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
    waiting[0].chain_members = vec![("fresh-1".into(), "root".into())];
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

/// Whether a segment's msgpack frames hold the map key `key` (a fixstr: every key here is under 32 bytes).
fn holds_key(seg: &std::path::Path, key: &str) -> bool {
    let mut needle = vec![0xa0 | key.len() as u8];
    needle.extend_from_slice(key.as_bytes());
    std::fs::read(seg).unwrap().windows(needle.len()).any(|w| w == needle)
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
