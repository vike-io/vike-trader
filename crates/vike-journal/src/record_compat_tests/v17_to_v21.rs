//! v17 .. v21: Snapshot route keys, gateway cursors and mount rows, admit symbol, quote currency, account trading state.

use super::*;
use vike_order_sessions::OrderSessions;

// ---------------------------------------------------------------------------------------
// v17: `EngineSnapshot::route_key` and `JournalSnapshotOrderEmulationArm::route_key` — WHICH ACCOUNT a Snapshot's
// engine and armed conditional belong to, so a boot restore can put them back on the right book
// ---------------------------------------------------------------------------------------

/// A v16 directory (no `route_key` on any engine or arm) still READS under this v17 build, and
/// every absent key reads back `None` — the additive-step contract `MIN_READABLE_VERSION` rests
/// on (decision 0117: no migration; the old journal is simply read).
#[test]
fn a_v16_snap_without_route_keys_reads_back_with_none() {
    let dir = tmp_dir("snap-v16-route-keys");
    let books = vec![JournalSnapshotOrderEmulationArm {
        arm_id: key("cafef00da0"),
        terms: OrderEmulationRecord {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            extreme: None,
            trigger_by: None,
            reduce_only: false,
            kind_terms: None,
            order_client_id: None,
        },
        route_key: None,
        mount_id: None,
    }];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(
        1_000,
        &snap_engines(),
        "sess",
        7,
        9,
        JournalSnapshotParts { order_emulation_arms: &books, ..JournalSnapshotParts::default() },
        0xABCD,
    )
    .unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(
        !written[0].contains("route_key"),
        "a single-account engine and an arm with no account write NO key: {written:?}"
    );
    // Restamp the header to 16: these are byte-for-byte the frames a v16 writer produced.
    let seg = segment_files(&dir).remove(0);
    let mut bytes = std::fs::read(&seg).unwrap();
    bytes[4..8].copy_from_slice(&crate::format::BINARY_VERSION.to_le_bytes());
    std::fs::write(&seg, bytes).unwrap();

    let recs = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(recs.len(), 1);
    match &recs[0] {
        JournalRecord::Snapshot {
            engines,
            order_emulation_arms: conditionals,
            order_client_id_sequence,
            ..
        } => {
            assert_eq!(engines[0].route_key, None, "an absent engine key reads back None");
            assert_eq!(conditionals[0].route_key, None, "an absent arm key reads back None");
            assert_eq!(*order_client_id_sequence, 7, "the rest of the record is untouched");
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// A LABELLED engine (route key `sim#ALT`, not its venue) writes its route key into the `Snapshot`
/// and reads it back: the fact a two-account boot restore matches a snapshot to its engine by.
#[test]
fn a_v17_snap_carries_a_labelled_engines_route_key() {
    use vike_execution::testing::RecordingClient;
    use vike_execution::{Account, BalanceMode, Engine};
    use vike_risk::RiskGate;
    let mut labelled = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(vike_model::RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    labelled.route_key = vike_execution::testing::account_key("sim#ALT");
    let mut engines = snap_engines();
    engines.push(labelled.snapshot_state());

    let dir = tmp_dir("snap-v17-route-keys");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &engines, "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD).unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { engines, .. } => {
            assert_eq!(engines[0].route_key, None, "the default account writes none");
            assert_eq!(engines[1].route_key, Some(labelled.route_key), "the labelled one does");
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// **Format 40: a named `Snapshot` a build before it wrote holds each stand-in's account as its WORD** (the account's
/// word and `vike_execution::RETIRED_ROUTE_KEY_SUFFIX`, `no-account#stopped` for the no-account placeholder) and no
/// `stand_in` key. This build reads each word into the account and the flag, once, where the record is read, and the
/// hash the record carries still fences the engines read back (`state_hash` hashes a stand-in's key as that word).
#[test]
fn a_named_snapshot_from_before_format_40_reads_its_stand_ins_words_into_the_pair() {
    use vike_model::accounts::account_keys::AccountRef;
    let alt = vike_execution::testing::account_key("sim#ALT");
    let placeholder = AccountRef::sole_account_of(Venue::User);
    let mut engines = snap_engines();
    engines.push(engines[0].clone());
    (engines[1].route_key, engines[1].stand_in) = (Some(alt), true);
    engines.push(engines[0].clone());
    (engines[2].venue, engines[2].route_key, engines[2].stand_in) =
        (Venue::User, Some(placeholder), true);
    let hash = vike_execution::state_hash(&engines);

    let dir = tmp_dir("snap-v40-stand-in-words");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &engines, "sess", 7, 9, JournalSnapshotParts::default(), hash).unwrap();
    drop(j);
    // the payload as a build before format 40 wrote it: no `stand_in`, the suffix on the word
    let seg = segment_files(&dir).remove(0);
    let bytes = std::fs::read(&seg).unwrap();
    let len = u32::from_le_bytes(bytes[HEADER..HEADER + 4].try_into().unwrap()) as usize;
    let mut v = crate::payload_as_value(&bytes[HEADER + 8..HEADER + 8 + len]);
    let written = v["Snapshot"]["engines"].as_array_mut().unwrap();
    for (e, word) in
        written.iter_mut().zip([None, Some("sim#ALT#stopped"), Some("no-account#stopped")])
    {
        let e = e.as_object_mut().unwrap();
        assert_eq!(e.remove("stand_in").is_some(), word.is_some(), "this build writes the flag");
        if let Some(word) = word {
            e.insert("route_key".into(), word.into());
        }
    }
    let older = crate::payload_of_value(&v);
    let mut out = bytes[..HEADER].to_vec();
    out.extend_from_slice(&(older.len() as u32).to_le_bytes());
    out.extend_from_slice(&fnv1a32(&older).to_le_bytes());
    out.extend_from_slice(&older);
    out.resize(bytes.len(), 0);
    std::fs::write(&seg, out).unwrap();

    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { engines: read, hash: recorded, .. } => {
            let accounts: Vec<_> =
                read.iter().map(vike_execution::EngineSnapshot::account).collect();
            let default = AccountRef::sole_account_of(Venue::Sim);
            assert_eq!(accounts, [(default, false), (alt, true), (placeholder, true)]);
            let json = |e: &[vike_execution::EngineSnapshot]| serde_json::to_string(e).unwrap();
            assert_eq!(
                json(&read),
                json(&engines),
                "the older words read into what this build wrote"
            );
            assert_eq!(recorded, hash);
            assert_eq!(
                vike_execution::state_hash(&read),
                recorded,
                "the recorded hash fences them"
            );
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------------------
// v18: `Ingest::GatewayEvent` and `Snapshot::gateway_cursors` — a venue event with the ring position
// it held at a gateway daemon, and where each ring stood at checkpoint time
// ---------------------------------------------------------------------------------------

fn cursor(gateway_epoch: u64, seq: u64) -> vike_model::EventRingCursor {
    vike_model::EventRingCursor { gateway_epoch, sequence: seq, timestamp_ms: seq as i64 * 10 }
}

/// A v17 `Snapshot` (no `gateway_cursors` key) still READS under this v18 build, as EMPTY: the
/// additive-step contract `MIN_READABLE_VERSION` rests on. And a `Snapshot` written with NO cursors
/// carries no key either, so a run that never receives a gateway event writes the `Snapshot` bytes it
/// wrote before v18 (only the header version moves).
#[test]
fn a_v17_snap_without_gateway_cursors_reads_back_empty_and_an_empty_one_writes_no_key() {
    let dir = tmp_dir("snap-v17-gateway-cursors");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD)
        .unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(
        !written[0].contains("gateway_cursors"),
        "no cursors, no key: the Snapshot bytes are the pre-v18 bytes: {written:?}"
    );
    // Restamp the header to 17: byte-for-byte the frame a v17 writer produced.
    let seg = segment_files(&dir).remove(0);
    let mut bytes = std::fs::read(&seg).unwrap();
    bytes[4..8].copy_from_slice(&crate::format::BINARY_VERSION.to_le_bytes());
    std::fs::write(&seg, bytes).unwrap();
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { gateway_cursors, order_client_id_sequence, .. } => {
            assert!(gateway_cursors.is_empty(), "an absent field reads back EMPTY, never an error");
            assert_eq!(order_client_id_sequence, 7, "the rest of the record is untouched");
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// The cursors a `Snapshot` is given come back verbatim and in order, one pair per account.
#[test]
fn a_v18_snap_carries_the_gateway_cursors_it_was_given() {
    let dir = tmp_dir("snap-v18-gateway-cursors");
    // typed since format 41's step: each key as a producer writes it, an account's (its label upper-case)
    let key = |word: &str| {
        vike_model::accounts::account_keys::AccountRef::from_word(word).expect("an account key")
    };
    let held = vec![(key("binance"), cursor(7, 12)), (key("binance#ALT"), cursor(7, 3))];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books = JournalSnapshotParts { gateway_cursors: &held, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { gateway_cursors, .. } => assert_eq!(gateway_cursors, held),
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// `Snapshot.held_releases` (the orders the live core holds until their release) is ADDITIVE and NOT a
/// format step: a `Snapshot` holding none writes no key (the bytes it always wrote) and one written before
/// the key reads back empty; a held order comes back whole (its route key, its order client id, its release with
/// the price condition); and a build from before the key reads this build's `Snapshot`, the key ignored.
/// What that build then does not do (send the held orders) is the rollback runbook's line: cancel them
/// first.
#[test]
fn a_snap_carries_its_held_releases_and_a_build_from_before_the_key_reads_it_without_them() {
    let dir = tmp_dir("snap-held-releases-none");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD)
        .unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(!written[0].contains("held_releases"), "none held, no key: {written:?}");
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { held_releases, .. } => assert!(held_releases.is_empty()),
        other => panic!("expected Snapshot, got {other:?}"),
    }

    let held = vec![OrderHeldRelease {
        route_key: vike_execution::testing::account_key("binance#ALT"),
        request: vike_model::OrderRequest {
            order_client_id: key("s-7"),
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 0.5,
            order_type: vike_model::OrderType::Limit,
            price: Some(99.0),
            release: Some(vike_model::OrderRelease {
                at: 5_000,
                price: Some(vike_model::OrderReleasePrice {
                    symbol: "BTCUSDT".into(),
                    level: 100.0,
                    side: vike_model::OrderReleasePriceSide::Below,
                    venue: None,
                }),
            }),
            ..Default::default()
        },
    }];
    let dir = tmp_dir("snap-held-releases-one");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books = JournalSnapshotParts { held_releases: &held, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { held_releases, .. } => assert_eq!(held_releases, held),
        other => panic!("expected Snapshot, got {other:?}"),
    }

    /// `JournalRecord` as the build before the key declared its `Snapshot` (the fields it needs to restore;
    /// serde ignores the rest, `held_releases` with them, exactly as that build's own struct variant did).
    #[derive(Debug, serde::Deserialize)]
    enum BeforeHeldReleases {
        Snapshot { order_client_id_sequence: u64, hash: u64 },
    }
    let payload = framed_payloads(&dir).remove(0);
    assert!(payload.contains("\"held_releases\":[{\"route_key\":\"binance#ALT\""), "{payload}");
    match serde_json::from_str::<BeforeHeldReleases>(&payload).unwrap() {
        BeforeHeldReleases::Snapshot { order_client_id_sequence, hash } => {
            assert_eq!((order_client_id_sequence, hash), (7, 0xABCD))
        }
    }
}

/// A mount row's `latched` flag (the per-mount budget latch) is ADDITIVE and NOT a format step: an
/// unlatched row writes no key (the bytes a build from before the flag wrote, which also read back
/// unlatched), and a latched one comes back latched, beside the unlatched row it was written with.
#[test]
fn a_snap_mount_row_carries_its_latch_and_an_unlatched_one_writes_no_key() {
    let dir = tmp_dir("snap-mount-latched");
    let rows = vec![
        JournalSnapshotMountAttribution {
            mount_id: "free".into(),
            size: 1.0,
            ..JournalSnapshotMountAttribution::default()
        },
        JournalSnapshotMountAttribution {
            mount_id: "spent".into(),
            size: -2.0,
            latched: true,
            ..JournalSnapshotMountAttribution::default()
        },
    ];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books =
        JournalSnapshotParts { mount_attribution: &rows, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert_eq!(written[0].matches("\"latched\":true").count(), 1, "one latched row: {written:?}");
    assert_eq!(written[0].matches("latched").count(), 1, "the free row writes no key: {written:?}");
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { mount_attribution: mount_attribute, .. } => {
            assert_eq!(mount_attribute, rows)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// A mount row's `stopped` flag (decision 0305: the not-active policy `stop` stopped it) is ADDITIVE and NOT a format
/// step, the `latched` precedent: a running mount's row writes no key (the bytes a build from before the flag wrote,
/// which also read back running), and a stopped one comes back stopped.
#[test]
fn a_snap_mount_row_carries_its_stop_and_a_running_one_writes_no_key() {
    let dir = tmp_dir("snap-mount-stopped");
    let rows = vec![
        JournalSnapshotMountAttribution {
            mount_id: "free".into(),
            ..JournalSnapshotMountAttribution::default()
        },
        JournalSnapshotMountAttribution {
            mount_id: "held".into(),
            stopped: true,
            ..JournalSnapshotMountAttribution::default()
        },
    ];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books =
        JournalSnapshotParts { mount_attribution: &rows, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert_eq!(written[0].matches("\"stopped\":true").count(), 1, "one stopped row: {written:?}");
    assert_eq!(
        written[0].matches("\"stopped\"").count(),
        1,
        "the running row writes no key: {written:?}"
    );
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { mount_attribution, .. } => assert_eq!(mount_attribution, rows),
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// An arm row's `mount_id` (decision 0304) is ADDITIVE and NOT a format step: an operator's arm writes no key (the
/// bytes a build from before the key wrote), a mount's comes back with its mount, and the order client id fold, starting
/// at that `Snapshot`, knows who armed it (`crate::order_client_id_mounts`'s `fold_record`).
#[test]
fn a_snap_arm_row_names_its_mount_and_an_operators_writes_no_key() {
    let dir = tmp_dir("snap-arm-mount");
    let arm = |arm_id: &str, mount_id: Option<&str>| JournalSnapshotOrderEmulationArm {
        arm_id: key(arm_id),
        terms: OrderEmulationRecord {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            extreme: None,
            trigger_by: None,
            reduce_only: false,
            kind_terms: None,
            order_client_id: None,
        },
        route_key: None,
        mount_id: mount_id.map(MountId::new),
    };
    let books = vec![arm("a0", None), arm("a1", Some("maker-a"))];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let parts =
        JournalSnapshotParts { order_emulation_arms: &books, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, parts, 0xABCD).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert_eq!(
        written[0].matches("mount_id").count(),
        1,
        "only the mount's arm writes it: {written:?}"
    );
    let records = Journal::read_all(&dir, &table()).unwrap();
    match &records[0] {
        JournalRecord::Snapshot { order_emulation_arms, .. } => {
            assert_eq!(order_emulation_arms, &books)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
    let mut fold = crate::JournalOrderClientIdMountFold::default();
    fold.fold_record(&records[0]);
    assert_eq!(
        fold.into_arm_owners(),
        std::collections::BTreeMap::from([(key("a1"), MountId::new("maker-a"))])
    );
}

/// `Snapshot.order_client_id_mounts` and `order_client_id_past_sessions` (decision 0304) are ADDITIVE and NOT a format
/// step: a `Snapshot` that holds neither writes neither key (the bytes a build from before them wrote), and one that
/// holds them reads them back.
#[test]
fn a_snap_carries_its_order_owners_and_past_sessions_and_an_empty_one_writes_no_key() {
    let dir = tmp_dir("snap-owners-sessions");
    let owners = [(key("W1"), MountId::new("maker-a"))];
    let sessions = [("Wpast".to_string(), 9_u64)];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 1)
        .unwrap();
    let parts = JournalSnapshotParts {
        order_client_id_mounts: &owners,
        order_client_id_past_sessions: &sessions,
        ..JournalSnapshotParts::default()
    };
    j.append_snap(2_000, &snap_engines(), "sess", 8, 9, parts, 1).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(!written[0].contains("order_client_id_mounts"), "{}", written[0]);
    assert!(!written[0].contains("order_client_id_past_sessions"), "{}", written[0]);
    let records = Journal::read_all(&dir, &table()).unwrap();
    match &records[1] {
        JournalRecord::Snapshot {
            order_client_id_mounts, order_client_id_past_sessions, ..
        } => {
            assert_eq!(order_client_id_mounts.as_slice(), &owners);
            assert_eq!(order_client_id_past_sessions.as_slice(), &sessions);
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// A mount row's `loss_base` (the loss budget's base after an operator's un-latch, decision 0239) is ADDITIVE and
/// NOT a format step, the `latched` flag's twin: a row that was never un-latched writes no key (the bytes a build
/// from before the key wrote), one that was comes back with its base beside the row it was written with, a row
/// written BEFORE the key reads back `0.0`, and a build from before the key (the v0.1.97 row, copied) ignores it.
#[test]
fn a_snap_mount_row_carries_its_loss_base_and_a_never_unlatched_one_writes_no_key() {
    let dir = tmp_dir("snap-mount-loss-base");
    let rows = vec![
        JournalSnapshotMountAttribution {
            mount_id: "free".into(),
            size: 1.0,
            ..JournalSnapshotMountAttribution::default()
        },
        JournalSnapshotMountAttribution {
            mount_id: "unlatched".into(),
            realized_pnl: -62.5,
            commissions_paid: 1.5,
            loss_base: -64.0,
            ..JournalSnapshotMountAttribution::default()
        },
    ];
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let books =
        JournalSnapshotParts { mount_attribution: &rows, ..JournalSnapshotParts::default() };
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, books, 0xABCD).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert_eq!(written[0].matches("loss_base").count(), 1, "only the un-latched row: {written:?}");
    assert!(written[0].contains("\"loss_base\":-64.0"), "{written:?}");
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { mount_attribution: mount_attribute, .. } => {
            assert_eq!(mount_attribute, rows)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }

    // A row written before the key has none: it reads back as the base every mount always had.
    let old: JournalSnapshotMountAttribution = serde_json::from_str(
        r#"{"mount_id":"m","size":1.0,"average_price":100.0,"realized_pnl":-3.0,"commissions_paid":0.5}"#,
    )
    .unwrap();
    assert_eq!(old.loss_base, 0.0);
    assert!(!old.latched);

    // …and a build from before the key reads what this one writes, with the key ignored.
    /// `JournalSnapshotMountAttribution` exactly as v0.1.97 declared it (the row had `latched` and not `loss_base`).
    #[derive(Debug, serde::Deserialize)]
    struct V0197SnapMountAttribute {
        mount_id: String,
        #[serde(default)]
        realized_pnl: f64,
        #[serde(default)]
        commissions_paid: f64,
        #[serde(default)]
        latched: bool,
    }
    let bytes = serde_json::to_string(&rows[1]).unwrap();
    let back: V0197SnapMountAttribute = serde_json::from_str(&bytes).unwrap();
    assert_eq!(
        (back.mount_id.as_str(), back.realized_pnl, back.commissions_paid),
        ("unlatched", -62.5, 1.5)
    );
    assert!(
        !back.latched,
        "the older build judges the cumulative loss and latches it again if it is past"
    );
}

/// A mount row's `venue` and `symbol` (the row of a leg, not of the mount's own symbol) are ADDITIVE and NOT a format
/// step, `loss_base`'s twins: the own row writes no key, so a mount with no legs writes the bytes a build from before
/// the key wrote; a row written before the key reads back as the own row; and that build reads what this one writes,
/// with the keys ignored (the v0.1.97 row, copied).
#[test]
fn a_leg_row_carries_its_key_and_a_mounts_own_row_writes_none() {
    let dir = tmp_dir("snap-mount-leg");
    let own = JournalSnapshotMountAttribution {
        mount_id: "m".into(),
        size: 1.0,
        ..JournalSnapshotMountAttribution::default()
    };
    let leg = JournalSnapshotMountAttribution {
        mount_id: "m".into(),
        size: -15.0,
        average_price: 3_000.0,
        venue: Some(Venue::Okx),
        symbol: Some("ETHUSDT".into()),
        ..JournalSnapshotMountAttribution::default()
    };
    let rows = vec![leg.clone(), own.clone()];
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

    let old = r#"{"mount_id":"m","size":1.0,"average_price":0.0,"realized_pnl":0.0,"commissions_paid":0.0}"#;
    assert_eq!(serde_json::to_string(&own).unwrap(), old, "the own row's bytes do not move");
    assert_eq!(
        serde_json::from_str::<JournalSnapshotMountAttribution>(old).unwrap(),
        own,
        "an old row is the own"
    );

    /// `JournalSnapshotMountAttribution` exactly as v0.1.97 declared it.
    #[derive(Debug, serde::Deserialize)]
    struct V0197SnapMountAttribute {
        mount_id: String,
        #[serde(default)]
        size: f64,
    }
    let back: V0197SnapMountAttribute =
        serde_json::from_str(&serde_json::to_string(&leg).unwrap()).unwrap();
    assert_eq!((back.mount_id.as_str(), back.size), ("m", -15.0));
}

/// A `GatewayEvent` is ONE record: the event and its cursor read back together, and the record is
/// a `Command` like every other ingest (so `read_since`, the prune and the execution stream see it).
#[test]
fn a_gateway_event_round_trips_as_one_command_record() {
    let dir = tmp_dir("gateway-event-cmd");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let msg = Ingest::GatewayEvent(Box::new(vike_execution::GatewayEvent {
        event: vike_model::events::Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key("c1"),
            timestamp: 5,
        }),
        route_key: vike_execution::testing::account_key("binance"),
        cursor: cursor(9, 41),
    }));
    j.append_command(1_000, &msg).unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Command { message: Ingest::GatewayEvent(g), now_ms: 1_000, .. } => {
            assert_eq!(g.cursor, cursor(9, 41));
            assert_eq!(g.route_key, vike_execution::testing::account_key("binance"));
            assert!(matches!(g.event, vike_model::events::Event::OrderSubmitted(_)));
        }
        other => panic!("expected a GatewayEvent Command, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------------------
// v19: `Command::AdmitSymbol` — an account's engine takes a second symbol on demand, with the
// symbol's own grid in the command, so a replay needs no venue (decision 0173)
// ---------------------------------------------------------------------------------------

/// An `AdmitSymbol` is a `Command` like every other ingest: it round-trips as ONE record with its grid
/// and contract value intact, and `check_version` accepts the v19 header it is written under.
/// Purely additive (a new variant of the externally-tagged `Command`), so the floor does not move.
#[test]
fn an_admit_symbol_round_trips_as_one_command_record() {
    let dir = tmp_dir("admit-symbol-cmd");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let admission = vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key("binance#ALT"),
        symbol: "ETHUSDT".into(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.01),
            lot_size: Some(0.0001),
            ..vike_model::SymbolGrid::default()
        },
        contract_value: Some(vike_model::ContractValue::linear(10.0)),
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    };
    let msg = Ingest::Command(vike_execution::Command::AdmitSymbol(Box::new(admission.clone())));
    j.append_command(1_000, &msg).unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Command {
            message: Ingest::Command(vike_execution::Command::AdmitSymbol(a)),
            ..
        } => {
            assert_eq!(*a, admission, "the facts the replay needs came back verbatim");
        }
        other => panic!("expected an AdmitSymbol Command, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------------------
// v20: the quote currency and the rate on `Command::AdmitSymbol` — a foreign-quoted symbol's money
// is the account's through a journaled rate, so a replay needs no venue
// ---------------------------------------------------------------------------------------

/// The three new fields round-trip verbatim, and an admission that names none writes NONE of the
/// keys (so every journal that never trades a foreign-quoted symbol keeps its bytes, which is what
/// lets the header stay at 19 for it).
#[test]
fn a_quoted_admission_round_trips_and_an_unquoted_one_writes_no_new_key() {
    let dir = tmp_dir("admit-symbol-quoted");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let grid = vike_model::SymbolGrid {
        tick_size: Some(0.001),
        lot_size: Some(1.0),
        ..vike_model::SymbolGrid::default()
    };
    let plain = vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key("oanda"),
        symbol: "EUR_USD".into(),
        grid: grid.clone(),
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    };
    let quoted = vike_execution::SymbolAdmission {
        symbol: "USD_JPY".into(),
        quote_currency: vike_model::Asset::from_word("JPY"),
        quote_rate: Some(1.0 / 150.0),
        rate_as_of_ms: Some(1_000),
        ..plain.clone()
    };
    for a in [&plain, &quoted] {
        let msg = Ingest::Command(vike_execution::Command::AdmitSymbol(Box::new(a.clone())));
        j.append_command(1_000, &msg).unwrap();
    }
    drop(j);
    let text = serde_json::to_string(&plain).unwrap();
    assert!(
        !text.contains("quote_") && !text.contains("rate_as_of"),
        "an unquoted admission keeps its pre-change bytes: {text}"
    );
    let back = Journal::read_all(&dir, &table()).unwrap();
    for (rec, want) in back.into_iter().zip([plain, quoted]) {
        match rec {
            JournalRecord::Command {
                message: Ingest::Command(vike_execution::Command::AdmitSymbol(a)),
                ..
            } => assert_eq!(*a, want, "the rate the replay needs came back verbatim"),
            other => panic!("expected an AdmitSymbol Command, got {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------------------
// v21: `Command::SetAccountTradingState` — ONE account's engine halted, reduced or resumed on its own
// ---------------------------------------------------------------------------------------

/// The record is a `Command` like every other command: it round-trips as ONE record, route key and state
/// verbatim, and a node-wide `SetTradingState` keeps its bytes (so a journal that never uses the new
/// variant is unchanged, which is what keeps its header below 21).
#[test]
fn a_set_account_trading_state_round_trips_as_one_command_record() {
    let dir = tmp_dir("set-account-trading-state-cmd");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let want =
        (vike_execution::testing::account_key("binance#ALT"), vike_model::TradingState::Halted);
    let msg = Ingest::Command(vike_execution::Command::SetAccountTradingState {
        route_key: want.0,
        state: want.1,
    });
    j.append_command(1_000, &msg).unwrap();
    drop(j);
    let mut back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 1);
    match back.remove(0) {
        JournalRecord::Command {
            message:
                Ingest::Command(vike_execution::Command::SetAccountTradingState { route_key, state }),
            ..
        } => assert_eq!((route_key, state), want, "the record came back verbatim"),
        other => panic!("expected a SetAccountTradingState Command, got {other:?}"),
    }
    // The bytes of the records that existed before v21 are EXACTLY what they were (an exact compare: the
    // old `!contains("Account")` could not fail for a changed representation), and the two new variants
    // have the shape a v21 reader parses.
    let bytes = |c: vike_execution::Command| serde_json::to_string(&Ingest::Command(c)).unwrap();
    assert_eq!(
        bytes(vike_execution::Command::SetTradingState(vike_model::TradingState::Active)),
        r#"{"Command":{"SetTradingState":"Active"}}"#,
        "a node-wide state keeps its bytes"
    );
    assert_eq!(
        bytes(vike_execution::Command::SetAccountTradingState {
            route_key: vike_execution::testing::account_key("binance#ALT"),
            state: vike_model::TradingState::Halted,
        }),
        r#"{"Command":{"SetAccountTradingState":{"route_key":"binance#ALT","state":"Halted"}}}"#
    );
    assert_eq!(
        bytes(vike_execution::Command::HoldAccount {
            route_key: vike_execution::testing::account_key("binance#PERP"),
            hold: true
        }),
        r#"{"Command":{"HoldAccount":{"route_key":"binance#PERP","hold":true}}}"#
    );
}
