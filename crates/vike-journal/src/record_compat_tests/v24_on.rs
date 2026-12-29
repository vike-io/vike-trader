//! From the order client id v2 on: bracket stems, trailing legs, reports, position snapshots, rebalance ids and the rest.

use super::*;

// ---------------------------------------------------------------------------------------
// The order client id v2 (decision 0270): the bracket's group stem is a FORMAT STEP, stamped lazily
// (`format_tests.rs`'s `the_header_rises_to_25_only_for_a_bracket_that_names_its_stem`); the late-retry
// memory and a mount row's strategy code are additive keys and NOT steps.
// ---------------------------------------------------------------------------------------

/// A bracket naming no stem writes the pre-key bytes, and those read back `None`; one naming its stem
/// writes it, and a build from before the key (its `OrderBracket`, copied verbatim: no
/// `deny_unknown_fields`) reads that bracket back WITHOUT it, so its refold mints three leg ids of its
/// own: the misfold format 25's stamp exists to refuse. The stem is TYPED (the compile fence's P7: its row and `U`,
/// as the tradehub's door keys it) and written as its text, and that text reads back typed.
#[test]
fn a_build_from_before_the_key_reads_a_bracket_stem_as_no_stem() {
    /// `OrderBracket` exactly as the v24 build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct V24BracketSpec {
        venue: String,
        symbol: String,
        side: i32,
        qty: f64,
        entry_price: Option<f64>,
        stop_loss: f64,
        take_profit: f64,
        #[serde(default)]
        account: Option<String>,
    }
    let spec = |stem: Option<&str>| vike_model::OrderBracket {
        venue: vike_model::Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 90.0,
        take_profit: 110.0,
        account: None,
        order_client_id: stem.map(vike_order_sessions::test_support::stem_key),
    };
    let v24_bytes = concat!(
        r#"{"venue":"bybit","symbol":"BTCUSDT","side":1,"qty":1.0,"entry_price":null,"#,
        r#""stop_loss":90.0,"take_profit":110.0}"#
    );
    assert_eq!(serde_json::to_string(&spec(None)).unwrap(), v24_bytes, "no stem, no key");
    assert_eq!(serde_json::from_str::<vike_model::OrderBracket>(v24_bytes).unwrap(), spec(None));

    let stem = "C000007k3x9q2m7d1p4";
    let with = with_order_table(&table(), || serde_json::to_string(&spec(Some(stem)))).unwrap();
    assert!(with.ends_with(r#","order_client_id":"C000007k3x9q2m7d1p4"}"#), "{with}");
    let read =
        with_order_table(&table(), || serde_json::from_str::<vike_model::OrderBracket>(&with));
    let typed = read.unwrap();
    assert!(typed.order_client_id.is_some_and(|stem| stem.is_ours()), "the stem reads back typed");
    assert_eq!(typed, spec(Some(stem)));
    let old: V24BracketSpec = serde_json::from_str(&with).expect("the old reader must not refuse");
    assert_eq!(
        old,
        V24BracketSpec {
            venue: "bybit".into(),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            entry_price: None,
            stop_loss: 90.0,
            take_profit: 110.0,
            account: None,
        }
    );
}

/// `Snapshot.recent_order_client_ids` (the late-retry memory) is ADDITIVE and NOT a format step: a `Snapshot` holding none
/// writes no key (the bytes it always wrote) and one written before the key reads back empty; the memory
/// comes back whole and in order; and a build from before the key reads this build's `Snapshot`, the key
/// ignored (it restores with no memory, as every restart did before).
#[test]
fn a_snap_carries_its_recent_order_client_ids_and_a_build_from_before_the_key_reads_it_without_them()
 {
    let dir = tmp_dir("snap-recent-order-client-ids-none");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD)
        .unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(!written[0].contains("recent_order_client_ids"), "no memory, no key: {written:?}");
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { recent_order_client_ids, .. } => {
            assert!(recent_order_client_ids.is_empty())
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }

    let recent: Vec<(OrderIdKey, i64)> =
        vec![(key("sess1"), 900), (key("C00000Bq7w2e9r4t1y6FLSL"), 950)];
    let dir = tmp_dir("snap-recent-order-client-ids-two");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books = JournalSnapshotParts {
        recent_order_client_ids: &recent,
        ..JournalSnapshotParts::default()
    };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    let seg = std::fs::read(segment_files(&dir).remove(0)).unwrap();
    let stamp = u32::from_le_bytes(seg[4..8].try_into().unwrap());
    assert_eq!(stamp, crate::format::BINARY_VERSION, "not a step");
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { recent_order_client_ids, .. } => {
            assert_eq!(recent_order_client_ids, recent)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }

    /// `JournalRecord` as the build before the key declared its `Snapshot` (the fields it needs to restore;
    /// serde ignores the rest, `recent_order_client_ids` with them).
    #[derive(Debug, serde::Deserialize)]
    enum BeforeRecentOrderClientIds {
        Snapshot { order_client_id_sequence: u64, hash: u64 },
    }
    let payload = framed_payloads(&dir).remove(0);
    assert!(payload.contains(r#""recent_order_client_ids":[["sess1",900],["#), "{payload}");
    match serde_json::from_str::<BeforeRecentOrderClientIds>(&payload).unwrap() {
        BeforeRecentOrderClientIds::Snapshot { order_client_id_sequence, hash } => {
            assert_eq!((order_client_id_sequence, hash), (7, 0xABCD))
        }
    }
}

/// A mount row's `order_client_id_code` (its strategy code) is ADDITIVE and NOT a format step, `loss_base`'s twin: a
/// row with no code writes no key (the bytes a build from before the key wrote), one with a code comes
/// back with it, and a build from before the key (the v0.1.97 row, copied) reads it with the key ignored.
#[test]
fn a_snap_mount_row_carries_its_order_client_id_code_and_a_codeless_one_writes_no_key() {
    let code = vike_model::orders::client_id::OrderClientIdStrategyCode::new(363).unwrap();
    assert_eq!(code.as_str(), "00A3");
    let own = JournalSnapshotMountAttribution {
        mount_id: "m".into(),
        size: 1.0,
        ..JournalSnapshotMountAttribution::default()
    };
    let coded = JournalSnapshotMountAttribution { order_client_id_code: Some(code), ..own.clone() };
    let old = r#"{"mount_id":"m","size":1.0,"average_price":0.0,"realized_pnl":0.0,"commissions_paid":0.0}"#;
    assert_eq!(serde_json::to_string(&own).unwrap(), old, "a codeless row's bytes do not move");
    assert_eq!(
        serde_json::from_str::<JournalSnapshotMountAttribution>(old).unwrap(),
        own,
        "an old row has no code"
    );
    let bytes = serde_json::to_string(&coded).unwrap();
    assert!(bytes.ends_with(r#","order_client_id_code":"00A3"}"#), "{bytes}");
    assert_eq!(serde_json::from_str::<JournalSnapshotMountAttribution>(&bytes).unwrap(), coded);

    let dir = tmp_dir("snap-mount-order-client-id-code");
    let rows = vec![coded.clone()];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books =
        JournalSnapshotParts { mount_attribution: &rows, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { mount_attribution: mount_attribute, .. } => {
            assert_eq!(mount_attribute, rows)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }

    /// `JournalSnapshotMountAttribution` exactly as v0.1.97 declared it.
    #[derive(Debug, serde::Deserialize)]
    struct V0197SnapMountAttribute {
        mount_id: String,
        #[serde(default)]
        size: f64,
    }
    let back: V0197SnapMountAttribute = serde_json::from_str(&bytes).unwrap();
    assert_eq!((back.mount_id.as_str(), back.size), ("m", 1.0));
}

/// A mount row's `strategy_file` (2b's J30: the file the mount runs and the sha256 of its bytes) rides the
/// `Snapshot` and comes back whole, and a row naming no file writes no key: its bytes are the ones it always had.
#[test]
fn a_snap_mount_row_carries_its_strategy_file_and_a_fileless_one_writes_no_key() {
    let own = JournalSnapshotMountAttribution {
        mount_id: "m".into(),
        size: 1.0,
        ..JournalSnapshotMountAttribution::default()
    };
    let file = JournalStrategyFile {
        path: "momentum/ema.rhai".into(),
        sha256: "0f".repeat(32),
        sdk: None,
    };
    let filed = JournalSnapshotMountAttribution { strategy_file: Some(file), ..own.clone() };
    let fileless = serde_json::to_string(&own).unwrap();
    assert!(!fileless.contains("strategy_file"), "a fileless row writes no key: {fileless}");
    let bytes = serde_json::to_string(&filed).unwrap();
    let key = format!(
        r#","strategy_file":{{"path":"momentum/ema.rhai","sha256":"{}"}}}}"#,
        "0f".repeat(32)
    );
    assert!(bytes.ends_with(&key), "{bytes}");

    let dir = tmp_dir("snap-mount-strategy-file");
    let rows = vec![filed, own];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books =
        JournalSnapshotParts { mount_attribution: &rows, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { mount_attribution: mount_attribute, .. } => {
            assert_eq!(mount_attribute, rows)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// A strategy file's SDK (decision 0296, verdict 3) rides `StrategyFileMounted` and comes back whole, with
/// no format step: the segment keeps the base stamp, a file with no SDK writes the bytes it always did, and
/// a build from before the key reads what this one writes, the key ignored.
#[test]
fn a_strategy_file_records_its_sdk_and_one_without_writes_no_key() {
    let pinned =
        JournalStrategyFile { path: "trend/ema.rs".into(), sha256: "1e".repeat(32), sdk: Some(3) };
    let rhai = JournalStrategyFile { path: "grid.rhai".into(), sha256: "ab".repeat(32), sdk: None };
    let bytes = serde_json::to_string(&pinned).unwrap();
    assert!(bytes.ends_with(r#","sdk":3}"#), "{bytes}");
    let none = serde_json::to_string(&rhai).unwrap();
    assert_eq!(none, format!(r#"{{"path":"grid.rhai","sha256":"{}"}}"#, "ab".repeat(32)));
    let before: JournalStrategyFile = serde_json::from_str(&none).unwrap();
    assert_eq!(before.sdk, None, "a record from before the key reads back with no SDK");

    let dir = tmp_dir("strategy-file-sdk");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_strategy_file_mounted(1, "m".into(), &pinned).unwrap();
    j.append_strategy_file_mounted(2, "r".into(), &rhai).unwrap();
    drop(j);
    let seg = std::fs::read(segment_files(&dir).remove(0)).unwrap();
    let stamp = u32::from_le_bytes(seg[4..8].try_into().unwrap());
    assert_eq!(stamp, crate::format::BINARY_VERSION, "not a step");
    let files: Vec<JournalStrategyFile> = Journal::read_all(&dir, &table())
        .unwrap()
        .into_iter()
        .filter_map(|record| match record {
            JournalRecord::StrategyFileMounted { strategy_file, .. } => Some(strategy_file),
            _ => None,
        })
        .collect();
    assert_eq!(files, vec![pinned.clone(), rhai]);

    /// `JournalStrategyFile` as the build before the key declared it.
    #[derive(Debug, serde::Deserialize)]
    struct PreSdkStrategyFile {
        path: String,
        sha256: String,
    }
    let back: PreSdkStrategyFile = serde_json::from_str(&bytes).unwrap();
    assert_eq!((back.path.as_str(), back.sha256), ("trend/ema.rs", "1e".repeat(32)));
}

// ---------------------------------------------------------------------------------------
// An order list's trailing leg (decision 0269's W3c): a FORMAT STEP, stamped lazily
// (`format_tests.rs`'s `the_header_rises_to_26_only_for_an_order_list_with_a_trailing_leg`).
// ---------------------------------------------------------------------------------------

/// A leg with no trail writes the pre-key bytes, and those read back `None`; a trailing leg writes its
/// trail, and a build from before the key (its `OrderListLeg`, copied verbatim: no
/// `deny_unknown_fields`) reads that leg back WITHOUT it, so its refold lowers a trailing leg with no
/// distance: the misfold format 26's stamp exists to refuse.
#[test]
fn a_build_from_before_the_key_reads_a_trailing_leg_as_no_trail() {
    /// `OrderListLeg` exactly as the v25 build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct V25OrderListLeg {
        side: i32,
        qty: f64,
        order_type: vike_model::OrderType,
        #[serde(default)]
        price: Option<f64>,
        #[serde(default)]
        trigger_price: Option<f64>,
        #[serde(default)]
        reduce_only: bool,
        #[serde(default)]
        time_in_force: vike_model::TimeInForce,
        #[serde(default)]
        parent: Option<usize>,
        #[serde(default)]
        contingency: Option<vike_model::ContingencyType>,
        #[serde(default)]
        linked: Vec<usize>,
        #[serde(default)]
        order_client_id: Option<String>,
    }
    let leg = |trail| vike_model::OrderListLeg {
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Trailing,
        price: None,
        trigger_price: Some(105.0),
        trail,
        reduce_only: true,
        time_in_force: vike_model::TimeInForce::Gtc,
        parent: Some(0),
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    };
    let bare = serde_json::to_string(&leg(None)).unwrap();
    assert!(!bare.contains(r#""trail":"#), "no trail, no key: {bare}");
    assert_eq!(serde_json::from_str::<vike_model::OrderListLeg>(&bare).unwrap(), leg(None));

    let with = serde_json::to_string(&leg(Some(2.0))).unwrap();
    assert!(with.contains(r#""trigger_price":105.0,"trail":2.0,"#), "{with}");
    assert_eq!(serde_json::from_str::<vike_model::OrderListLeg>(&with).unwrap(), leg(Some(2.0)));
    let old: V25OrderListLeg = serde_json::from_str(&with).expect("the old reader must not refuse");
    assert_eq!(
        old,
        V25OrderListLeg {
            side: -1,
            qty: 1.0,
            order_type: vike_model::OrderType::Trailing,
            price: None,
            trigger_price: Some(105.0),
            reduce_only: true,
            time_in_force: vike_model::TimeInForce::Gtc,
            parent: Some(0),
            contingency: None,
            linked: Vec::new(),
            order_client_id: None,
        },
        "the leg, its trail gone"
    );
}

/// Format 33: the first execution report raised the header from the base to 33, and both new records read
/// back field for field. Since the binary step (34) the base is above 33, so the stamp stays the base either way.
#[test]
fn an_execution_report_raises_the_header_to_33_and_reads_back() {
    use vike_model::orders::{
        ExecutionOwnership, ExecutionReport, ExecutionReportCommissionCorrection,
        ExecutionReportOrder,
    };
    let stamp = |dir: &std::path::Path| {
        let seg = std::fs::read(segment_files(dir).remove(0)).unwrap();
        u32::from_le_bytes(seg[4..8].try_into().unwrap())
    };
    let dir = tmp_dir("execution-report-none");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD)
        .unwrap();
    drop(j);
    assert_eq!(stamp(&dir), crate::format::BINARY_VERSION, "no report, no step");

    let report = ExecutionReport {
        caused_by_sequence: 4,
        at_ms: 1_000,
        ownership: ExecutionOwnership::Ours,
        account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
        venue: Some(vike_model::Venue::Binance),
        symbol: "BTCUSDT".into(),
        order_client_id: key("S0001k3x9q2m7d1p4OL"),
        venue_order_id: Some("v1".into()),
        mount_id: Some("m".into()),
        strategy_code: vike_model::orders::client_id::OrderClientIdStrategyCode::parse("0001"),
        order: Some(ExecutionReportOrder {
            side: 1,
            qty: 2.0,
            order_type: vike_model::orders::order::OrderType::Limit,
            status: vike_model::orders::record::OrderStatus::Accepted,
            price: Some(10.0),
            trigger_price: None,
            filled_qty: 0.0,
            average_fill_price: 0.0,
        }),
        fill: None,
        commission_correction: Some(ExecutionReportCommissionCorrection {
            corrects_trade_id: "t1".into(),
            commission: 0.5,
            commission_asset: vike_model::Asset::from_word("USDT"),
            price: 10.0,
        }),
        error: None,
        cancel_cause: None,
    };
    let dir = tmp_dir("execution-report-one");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let first = j.append_execution_report(1_000, &report).unwrap();
    let ids = keys(&["S0001k3x9q2m7d1p4OL"]);
    let refolded =
        crate::JournalReportsUnverifiedCause::RefoldedNothing { why: "the refold failed".into() };
    j.append_execution_reports_unverified(
        1_001,
        "ab",
        (3, 9),
        (Some(10), Some(20)),
        &ids,
        &[refolded.error_code()],
    )
    .unwrap();
    drop(j);
    assert_eq!(stamp(&dir), crate::format::BINARY_VERSION, "33 is below the base since 34");
    let mut read = Journal::read_all(&dir, &table()).unwrap();
    match read.remove(0) {
        JournalRecord::ExecutionReport { sequence, now_ms, report: back } => {
            assert_eq!((sequence, now_ms), (first, 1_000));
            assert_eq!(back, report);
        }
        other => panic!("expected ExecutionReport, got {other:?}"),
    }
    match read.remove(0) {
        JournalRecord::ExecutionReportsUnverified {
            journal_id,
            after_sequence,
            through_sequence,
            from_ms,
            to_ms,
            order_client_ids,
            causes,
            ..
        } => {
            assert_eq!((journal_id.as_str(), after_sequence, through_sequence), ("ab", 3, 9));
            assert_eq!((from_ms, to_ms), (Some(10), Some(20)));
            assert_eq!((order_client_ids, causes), (ids, vec![refolded.error_code()]));
        }
        other => panic!("expected ExecutionReportsUnverified, got {other:?}"),
    }
}

/// Format 33's third record: a boot's position snapshot raises the header to 33 like a report, and reads back
/// field for field, a flat account and an unknown one included (their empty halves write no key). Its venues, labels
/// and symbols are typed since format 41's step and write the words their `String`s wrote (`DEFAULT` for the
/// unlabelled account), so a named record of 33..=38 reads back typed.
#[test]
fn a_position_snapshot_rides_step_33_and_reads_back() {
    use crate::JournalPositionSnapshotAccount;
    use vike_model::AccountVenuePosition;
    use vike_model::accounts::account_keys::AccountLabel;
    use vike_model::events::PositionSide;
    let accounts = vec![
        JournalPositionSnapshotAccount {
            venue: Venue::Binance,
            account: AccountLabel::parse("MAIN").expect("a label"),
            positions: vec![AccountVenuePosition {
                venue: Venue::Binance,
                symbol: "BTCUSDT".into(),
                position_side: PositionSide::Both,
                size: -0.5,
                average_price: 101.25,
            }],
            unknown: None,
        },
        JournalPositionSnapshotAccount {
            venue: Venue::Binance,
            account: AccountLabel::Default,
            positions: Vec::new(),
            unknown: None,
        },
        JournalPositionSnapshotAccount {
            venue: Venue::Bybit,
            account: AccountLabel::Default,
            positions: Vec::new(),
            unknown: Some(
                crate::JournalPositionUnknownCause::NoEarlierBook { why: "a fresh journal".into() }
                    .error_code(),
            ),
        },
    ];
    let named = serde_json::to_value(&accounts).expect("serializes");
    assert_eq!(
        (
            &named[0]["venue"],
            &named[0]["account"],
            &named[1]["account"],
            &named[0]["positions"][0]["venue"]
        ),
        (
            &serde_json::json!("binance"),
            &serde_json::json!("MAIN"),
            &serde_json::json!("DEFAULT"),
            &serde_json::json!("binance")
        ),
        "the words the `String`s wrote"
    );
    let dir = tmp_dir("position-snapshot");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let sequence = j.append_position_snapshot(2_000, &accounts).unwrap();
    drop(j);
    let seg = std::fs::read(segment_files(&dir).remove(0)).unwrap();
    let stamp = u32::from_le_bytes(seg[4..8].try_into().unwrap());
    assert_eq!(stamp, crate::format::BINARY_VERSION, "33 is below the base since 34");
    let record = Journal::read_all(&dir, &table()).unwrap().remove(0);
    assert_eq!(crate::record_now_ms(&record), 2_000);
    match record {
        JournalRecord::PositionSnapshot { sequence: back, now_ms, accounts: read } => {
            assert_eq!((back, now_ms), (sequence, 2_000));
            assert_eq!(read, accounts);
        }
        other => panic!("expected PositionSnapshot, got {other:?}"),
    }
}

/// Format 41's law ends (SPEC_NO_TEXT §3.4) in a NAMED record (34..=38): an end written in WORDS before its cause (an
/// emulated parent's `{"Canceled":"…"}`, a rebalance's `{"End":"…"}`) reads canceled with the cause a record from
/// before the field states and no error (the owner's Q1 of 2026-12-12: the words are dropped), and a `Filled` end
/// reads as it did.
#[test]
fn a_named_law_end_written_in_words_reads_canceled_with_no_cause_and_no_error() {
    use vike_execution::rebalance::RebalanceEnd;
    use vike_execution::{
        Command, EmulatedEnd, EmulatedStep, EmulatedVerb, Ingest, RebalanceStep, RebalanceVerb,
    };
    let command = |command| JournalRecord::Command {
        sequence: 3,
        now_ms: 1,
        message: Ingest::Command(command),
    };
    let emulated = command(Command::Emulated(Box::new(EmulatedStep {
        parent: key("p1"),
        mount_id: None,
        verb: EmulatedVerb::End(EmulatedEnd::Filled),
    })));
    let rebalance = command(Command::Rebalance(Box::new(RebalanceStep {
        mount_id: "m".into(),
        label: "rb".into(),
        id: None,
        verb: RebalanceVerb::End(RebalanceEnd::Filled),
    })));
    let read = |value: &serde_json::Value| {
        crate::frame::decode(&crate::payload_of_value(value), Some(&crate::testutil::reader()))
            .expect("a named record")
    };
    let end = |record: &JournalRecord| match record {
        JournalRecord::Command { message: Ingest::Command(Command::Emulated(step)), .. } => {
            format!("{:?}", step.verb)
        }
        JournalRecord::Command { message: Ingest::Command(Command::Rebalance(step)), .. } => {
            format!("{:?}", step.verb)
        }
        other => panic!("{other:?}"),
    };
    let before = || vike_model::events::CancelCause::of_code(0);

    // the step's parent is a key: its serde is its text, through the table in scope
    let mut value =
        with_order_table(&table(), || serde_json::to_value(&emulated)).expect("serializes");
    let at = ["Command", "message", "Command", "Emulated", "verb", "End"];
    let words = serde_json::json!({"Canceled": "canceled by its owner"});
    let canceled = EmulatedVerb::End(EmulatedEnd::Canceled { cause: before(), error: None });
    assert_eq!(*verb_at(&mut value, &at), serde_json::json!("Filled"), "a 34..=38 build's shape");
    assert_eq!(end(&read(&value)), end(&emulated), "a filled end reads as it did");
    *verb_at(&mut value, &at) = words;
    assert_eq!(end(&read(&value)), format!("{canceled:?}"));

    let mut value = serde_json::to_value(&rebalance).expect("serializes");
    let at = ["Command", "message", "Command", "Rebalance", "verb", "End"];
    let words = serde_json::json!("rebalance rb: cancelled by the strategy");
    let canceled = RebalanceVerb::End(RebalanceEnd::Canceled { cause: before(), error: None });
    assert_eq!(*verb_at(&mut value, &at), serde_json::Value::Null, "a 34..=38 build's shape");
    assert_eq!(end(&read(&value)), end(&rebalance), "a filled end reads as it did");
    *verb_at(&mut value, &at) = words;
    assert_eq!(end(&read(&value)), format!("{canceled:?}"));
}

/// The value at `path` (object keys) inside `value`.
fn verb_at<'v>(value: &'v mut serde_json::Value, path: &[&str]) -> &'v mut serde_json::Value {
    path.iter().fold(value, |inner, key| &mut inner[*key])
}

// ---------------------------------------------------------------------------------------
// A rebalance's ids (decision 0313): a FORMAT STEP, stamped lazily
// (`format_tests.rs`'s `the_header_rises_to_38_only_with_a_rebalance_id`).
// ---------------------------------------------------------------------------------------

/// A rebalance's records without ids write the bytes a v37 build wrote (the label under its old key `tag`, no `id`
/// key), and a v37 record reads back with every id `None`. A v37 build's shapes read a record carrying the ids with
/// the ids DROPPED (no `deny_unknown_fields`): it would key the book by the label, which is why the ids are a step.
#[test]
fn a_rebalance_without_ids_writes_the_v37_bytes_and_a_v37_record_reads_back_with_none() {
    // a child's order key is its text through the table in scope, as the journal's writer and reader scope it
    use vike_order_sessions::test_support::in_table;
    let child = vike_execution::RebalanceChildRef {
        label: "BTCUSDT/rb".into(),
        reduce_only: true,
        order_client_id: key("c1"),
        id: None,
    };
    let v37_child = r#"{"tag":"BTCUSDT/rb","reduce_only":true,"order_client_id":"c1"}"#;
    assert_eq!(in_table(|| serde_json::to_string(&child)).unwrap(), v37_child);
    let row = JournalSnapshotRebalance {
        mount_id: "m".into(),
        label: "rb".into(),
        id: None,
        law: serde_json::Value::Null,
        children: vec![child.clone()],
    };
    let v37 = in_table(|| serde_json::to_string(&row)).unwrap();
    assert_eq!(
        v37,
        format!(r#"{{"mount_id":"m","tag":"rb","law":null,"children":[{v37_child}]}}"#)
    );
    let back: JournalSnapshotRebalance = in_table(|| serde_json::from_str(&v37)).unwrap();
    assert_eq!(back, row, "a v37 row reads back with no ids");
    let step = vike_execution::RebalanceStep {
        mount_id: "m".into(),
        label: "rb".into(),
        id: None,
        verb: vike_execution::RebalanceVerb::End(vike_execution::rebalance::RebalanceEnd::Filled),
    };
    let v37_step = r#"{"mount_id":"m","tag":"rb","verb":{"End":null}}"#;
    assert_eq!(serde_json::to_string(&step).unwrap(), v37_step);
    let back: vike_execution::RebalanceStep = serde_json::from_str(v37_step).unwrap();
    assert_eq!((back.label.as_str(), back.id), ("rb", None));

    // the ids, as a v37 build's shapes read them: dropped
    let named = JournalSnapshotRebalance {
        id: vike_model::OrderStrategyId::new(7),
        children: vec![vike_execution::RebalanceChildRef {
            id: vike_model::OrderStrategyId::new(8),
            ..child
        }],
        ..row
    };
    let bytes = in_table(|| serde_json::to_string(&named)).unwrap();
    assert!(bytes.contains(r#""id":7"#) && bytes.contains(r#""id":8"#), "{bytes}");
    assert_eq!(
        in_table(|| serde_json::from_str::<JournalSnapshotRebalance>(&bytes)).unwrap(),
        named
    );
    /// `JournalSnapshotRebalance` and `RebalanceChildRef` as the v37 build declared them (the law left out).
    #[derive(Debug, serde::Deserialize)]
    struct V37Row {
        mount_id: String,
        tag: String,
        children: Vec<V37Child>,
    }
    #[derive(Debug, serde::Deserialize)]
    struct V37Child {
        tag: String,
        order_client_id: String,
    }
    let old: V37Row = serde_json::from_str(&bytes).unwrap();
    let first = &old.children[0];
    assert_eq!(
        (
            old.mount_id.as_str(),
            old.tag.as_str(),
            first.tag.as_str(),
            first.order_client_id.as_str()
        ),
        ("m", "rb", "BTCUSDT/rb", "c1"),
        "a v37 build reads the ids away"
    );
}

/// **B8's serde form** (the journal dump, a named segment): a v36..=38 `MomentTimeout`, whose one list `missing` held
/// the series' words and the inputs' names, reads into `series` and `inputs` (an input with the empty mount); this
/// build writes each series as its word and each input as `[mount, name]`, never `missing`, and reads that back.
#[test]
fn a_named_moment_timeout_reads_its_words_and_writes_series_and_inputs() {
    let old = serde_json::json!({ "MomentTimeout": {
        "sequence": 9, "now_ms": 5, "venue": "sim", "close_ms": 3_600_000,
        "missing": ["sim:ETHUSDT:1h", "vix"], "cause": "deadline"
    }});
    let record = serde_json::from_value::<JournalRecord>(old).expect("a v36 record reads");
    let JournalRecord::MomentTimeout { venue, series, inputs, cause, .. } = &record else {
        panic!("a moment timeout: {record:?}")
    };
    assert_eq!((*venue, *cause), (Venue::Sim, MomentTimeoutCause::Deadline));
    let eth = vike_model::SeriesKey::from_words("sim", "ETHUSDT", "1h").expect("a series");
    assert_eq!(*series, [eth]);
    let vix = compact_str::CompactString::from("vix");
    assert_eq!(*inputs, [(vike_model::MountId::default(), vix)]);

    let mut record = record;
    if let JournalRecord::MomentTimeout { inputs, .. } = &mut record {
        inputs[0].0 = vike_model::MountId::new("reads");
    }
    let new = serde_json::to_value(&record).expect("serializes");
    let want = serde_json::json!({ "MomentTimeout": {
        "sequence": 9, "now_ms": 5, "venue": "sim", "close_ms": 3_600_000,
        "series": ["sim:ETHUSDT:1h"], "inputs": [["reads", "vix"]], "cause": "deadline"
    }});
    assert_eq!(new, want, "the new form, no `missing`");
    let back = serde_json::from_value::<JournalRecord>(new).expect("the new form reads");
    assert_eq!(serde_json::to_value(&back).expect("serializes"), want);
}

/// **An additive key, no format step**: `EngineSnapshotAccount::paid_at_balance_sync`,
/// what a venue balance paid for, is written only when it is not zero, and a record from before the key reads `0.0`. A
/// build before it drops the key (the typed row's trailing position 18 is skipped to its `len`, as this JSON key is
/// ignored by its shape), so it values the holding at its PnL until its first venue write: no format step. The rollback
/// line: a spot coin's or a share's cost is short again there, the margin clock can sell it and `order_target_percent`
/// can re-buy it; a `replay_offline` of a journal written before the key, holding such a holding at a venue write,
/// reports `HashMismatch` (the build derives a paid cost its source never wrote: a law change, not a format one).
#[test]
fn an_account_writes_its_paid_cost_only_when_it_paid_and_an_older_record_reads_zero() {
    let mut account = snap_engines().remove(0).account;
    account.paid_at_balance_sync = 0.0;
    let unpaid = serde_json::to_value(&account).expect("serializes");
    assert!(
        unpaid.get("paid_at_balance_sync").is_none(),
        "no key while nothing was paid: {unpaid}"
    );
    account.paid_at_balance_sync = 9_250.5;
    let mut paid = serde_json::to_value(&account).expect("serializes");
    assert_eq!(paid["paid_at_balance_sync"], 9_250.5);
    paid.as_object_mut().expect("an object").remove("paid_at_balance_sync");
    let before: vike_execution::EngineSnapshotAccount =
        serde_json::from_value(paid).expect("a record from before the key reads");
    assert_eq!(before.paid_at_balance_sync.to_bits(), 0.0_f64.to_bits());
}

/// **An additive key, no format step**: `EngineSnapshotAccount::paid_shortfall`, what
/// the venue holds less of a paid long than the book, is written only when one was found, and a record from before the
/// key reads none. A build before it drops the key (the typed row's trailing position 19 is skipped to its `len`): no
/// format step. The rollback line: an older build counts a withdrawn or hand-sold coin's cost as paid again after a
/// restart, until the operator's confirm drops it; a `replay_offline` of a journal written before the key, holding a
/// frame or a pass that found such a coin gone, reports `HashMismatch`.
#[test]
fn an_account_writes_its_paid_shortfall_only_when_one_is_found_and_an_older_record_reads_none() {
    let mut account = snap_engines().remove(0).account;
    account.paid_shortfall = Vec::new();
    let none = serde_json::to_value(&account).expect("serializes");
    assert!(none.get("paid_shortfall").is_none(), "no key while nothing is missing: {none}");
    account.paid_shortfall = vec![(vike_marketdata::Symbol::new("BTCUSDT"), 0.1)];
    let mut found = serde_json::to_value(&account).expect("serializes");
    assert_eq!(found["paid_shortfall"], serde_json::json!([["BTCUSDT", 0.1]]));
    found.as_object_mut().expect("an object").remove("paid_shortfall");
    let before: vike_execution::EngineSnapshotAccount =
        serde_json::from_value(found).expect("a record from before the key reads");
    assert!(before.paid_shortfall.is_empty());
}

/// **An additive key, no format step**: `EngineSnapshotAccount::collateral_rates`, the collateral rate the venue last
/// stated per held coin, is written only when one was stated (0 included), and a record from before the key reads none.
/// A build before it drops the key (the typed row's trailing position 20 is skipped to its `len`): no format step. The
/// rollback line: an older build counts every coin in the cross pool again (the margin clock late where the venue does
/// not pledge the coin), and a `replay_offline` of a journal holding a pass that stated a rate reports `HashMismatch`.
#[test]
fn an_account_writes_its_collateral_rates_only_when_one_is_stated_and_an_older_record_reads_none() {
    let mut account = snap_engines().remove(0).account;
    account.collateral_rates = Vec::new();
    let none = serde_json::to_value(&account).expect("serializes");
    assert!(none.get("collateral_rates").is_none(), "no key while no rate is stated: {none}");
    account.collateral_rates = vec![(vike_marketdata::Symbol::new("BTCUSDT"), 0.98)];
    let mut stated = serde_json::to_value(&account).expect("serializes");
    assert_eq!(stated["collateral_rates"], serde_json::json!([["BTCUSDT", 0.98]]));
    stated.as_object_mut().expect("an object").remove("collateral_rates");
    let before: vike_execution::EngineSnapshotAccount =
        serde_json::from_value(stated).expect("a record from before the key reads");
    assert!(before.collateral_rates.is_empty());
}

/// **An additive key, no format step**: `vike_model::PositionStatusReport::collateral_rate`, the share of a `Cash`
/// holding the venue takes as collateral, is written only when a pass states one, and a row from before the key reads
/// `None`. A build before it drops the key (the typed row's trailing position 9 is skipped to its `len`): no format
/// step. The rollback line: an older build reads every journaled pass as stating no rate.
#[test]
fn a_position_row_writes_its_collateral_rate_only_when_stated_and_an_older_row_reads_none() {
    let mut row =
        vike_model::PositionStatusReport::spot_holding(Venue::Okx, "BTC-USDT", 0.5, 1e-8, 7);
    let unstated = serde_json::to_value(&row).expect("serializes");
    assert!(
        unstated.get("collateral_rate").is_none(),
        "no key while no pass states one: {unstated}"
    );
    row.collateral_rate = Some(0.98);
    let mut stated = serde_json::to_value(&row).expect("serializes");
    assert_eq!(stated["collateral_rate"], 0.98);
    stated.as_object_mut().expect("an object").remove("collateral_rate");
    let before: vike_model::PositionStatusReport =
        serde_json::from_value(stated).expect("a row from before the key reads");
    assert_eq!(before.collateral_rate, None);
}
