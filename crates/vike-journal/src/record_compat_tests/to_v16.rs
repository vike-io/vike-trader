//! Pre-v14 .. v16: unowned margin calls, write-ahead route keys, pre-v7/v8/v11 snaps, v15 account states, order types.

use super::*;

/// A pre-v14 `MarginCallLiquidate` frame — one with NO `mount_id` key at all — still reads back,
/// as `None`. That is the additive-step contract `MIN_READABLE_VERSION` rests on, and `None` is
/// the correct reading: every such frame predates the per-mount budget latch's ownership stamp.
#[test]
fn a_pre_v14_margin_call_liquidate_frame_reads_back_unowned() {
    let json = serde_json::json!({
        "MarginCallLiquidate": {
            "sequence": 7,
            "now_ms": 1_000,
            "request": { "order_client_id": "", "venue": "sim", "symbol": "BTCUSDT",
                     "side": -1, "qty": 3.0, "order_type": "market" }
        }
    });
    match serde_json::from_value::<JournalRecord>(json).expect("a v13 frame is a valid v14 one") {
        JournalRecord::MarginCallLiquidate { sequence: seq, mount_id, .. } => {
            assert_eq!(seq, 7);
            assert_eq!(mount_id, None, "an absent key defaults to unowned");
        }
        other => panic!("expected MarginCallLiquidate, got {other:?}"),
    }
}

/// **THE v16 ARM** (the account-routing spec's §9 item 12): both write-ahead records carry
/// WHICH ACCOUNT of `req.venue` their order was lowered onto, and both round-trip.
#[test]
fn a_write_ahead_record_carries_its_resolved_route_key() {
    let dir = tmp_dir("write-ahead-route-key");
    let mut j = Journal::open_named(&dir, JournalFileConfig::default()).unwrap();
    j.share_order_sessions(table());
    let req = vike_model::OrderRequest {
        order_client_id: key("c-1"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        timestamp: 1_000,
        ..Default::default()
    };
    let alt = vike_execution::testing::account_key("sim#ALT");
    j.append_minted_submit(1_000, &req, Some(alt)).unwrap();
    j.append_margin_call_liquidate(1_100, &req, Some("maker_a".into()), Some(alt)).unwrap();
    drop(j);

    let recs = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(recs.len(), 2);
    match &recs[0] {
        JournalRecord::MintedSubmit { route_key, .. } => {
            assert_eq!(*route_key, Some(alt), "the minted submit's account");
        }
        other => panic!("expected MintedSubmit, got {other:?}"),
    }
    match &recs[1] {
        JournalRecord::MarginCallLiquidate { mount_id, route_key, .. } => {
            assert_eq!(mount_id.map(MountId::name), Some("maker_a"), "WHOSE loss it is");
            assert_eq!(
                *route_key,
                Some(alt),
                "…and WHICH of the exchange's accounts holds it — a different question"
            );
        }
        other => panic!("expected MarginCallLiquidate, got {other:?}"),
    }
}

/// ⚠ **THE BYTE-IDENTITY HALF, and it is the one that matters for every box in production.**
/// A default account passes `None`, and the key must be OFF THE WIRE entirely rather than
/// written as `null` — `vike_execution::ReconcileReports::route_key`'s own argument: *"keeping the
/// absent field OFF the wire is what makes a single-account box's journal bytes identical to
/// the ones written before this field existed."*
///
/// Read out of the raw segment rather than through serde, because serde would answer the same
/// for a `null` and for an absent key — which is exactly the difference under test.
#[test]
fn a_default_account_box_writes_no_route_key_key_at_all() {
    let dir = tmp_dir("write-ahead-route-key-absent");
    let config = small_config();
    let mut j = Journal::open_named(&dir, config).unwrap();
    j.share_order_sessions(table());
    let req = vike_model::OrderRequest {
        order_client_id: key("c-1"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        timestamp: 1_000,
        ..Default::default()
    };
    j.append_minted_submit(1_000, &req, None).unwrap();
    j.append_margin_call_liquidate(1_100, &req, None, None).unwrap();
    drop(j);

    let bytes = std::fs::read(segment_files(&dir).remove(0)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("MintedSubmit"), "the frames really were written: {text:?}");
    assert!(text.contains("MarginCallLiquidate"));
    assert!(
        !text.contains("route_key"),
        "a single-account box's journal BYTES must not move: {text:?}"
    );
}

/// A cancel-then-new modify's mint names the order it `replaces` and round-trips; every other mint writes
/// no such key, so its frame keeps its bytes (and a frame without the key reads back as no replacement).
#[test]
fn a_minted_replacement_names_its_predecessor_and_every_other_mint_writes_no_key() {
    let dir = tmp_dir("minted-replaces");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let req = vike_model::OrderRequest {
        order_client_id: key("c-2"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        timestamp: 1_000,
        ..Default::default()
    };
    j.append_minted_submit(1_000, &req, None).unwrap();
    j.append_minted_submit_replacing(1_100, &req, None, Some(&key("c-1"))).unwrap();
    drop(j);

    let bytes = std::fs::read(segment_files(&dir).remove(0)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("replaces").count(), 1, "only the modify's mint carries it: {text:?}");
    let replaces: Vec<Option<OrderIdKey>> = Journal::read_all(&dir, &table())
        .unwrap()
        .into_iter()
        .map(|r| match r {
            JournalRecord::MintedSubmit { replaces, .. } => replaces,
            other => panic!("expected MintedSubmit, got {other:?}"),
        })
        .collect();
    assert_eq!(replaces, vec![None, Some(key("c-1"))]);
}

/// …and a pre-v16 frame — one with no `route_key` key at all — still reads back, as the
/// venue's sole account. The other direction of the same additive claim.
#[test]
fn a_pre_v16_write_ahead_frame_reads_back_as_the_sole_account() {
    let minted = serde_json::json!({
        "MintedSubmit": {
            "sequence": 3,
            "now_ms": 1_000,
            "request": { "order_client_id": "c-1", "venue": "sim", "symbol": "BTCUSDT",
                     "side": 1, "qty": 1.0, "order_type": "limit" }
        }
    });
    match vike_order_sessions::test_support::in_table(|| {
        serde_json::from_value::<JournalRecord>(minted)
    })
    .expect("a v15 frame is a valid v16 one")
    {
        JournalRecord::MintedSubmit { sequence: seq, route_key, .. } => {
            assert_eq!(seq, 3);
            assert_eq!(route_key, None, "an absent key means the venue's sole account");
        }
        other => panic!("expected MintedSubmit, got {other:?}"),
    }
    let liquidation = serde_json::json!({
        "MarginCallLiquidate": {
            "sequence": 4,
            "now_ms": 1_000,
            "request": { "order_client_id": "", "venue": "sim", "symbol": "BTCUSDT",
                     "side": -1, "qty": 3.0, "order_type": "market" },
            "mount_id": null
        }
    });
    match serde_json::from_value::<JournalRecord>(liquidation)
        .expect("a v15 frame is a valid v16 one")
    {
        JournalRecord::MarginCallLiquidate { sequence: seq, route_key, .. } => {
            assert_eq!(seq, 4);
            assert_eq!(route_key, None);
        }
        other => panic!("expected MarginCallLiquidate, got {other:?}"),
    }
}

/// The v6->v7 `Snapshot` compat seam: a pre-v7 `Snapshot` frame carries NO `arm_sequence` field, and this
/// build must read it back as `None` (ABSENT — never conflated with a genuine `Some(0)`), so
/// the restore path knows to fall back to its prune-safe bound. Hand-writes the v6 frame
/// (strip the field from a v7 payload, re-frame, restamp the header to 6) since this build's
/// writer only ever emits v7.
#[test]
fn a_pre_v7_snap_without_arm_sequence_reads_back_as_absent() {
    let dir = tmp_dir("snap-arm-seq-compat");
    let config = small_config();
    let mut j = Journal::open_named(&dir, config).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD)
        .unwrap();
    drop(j);

    // Rewrite the one frame with `arm_sequence` REMOVED from its JSON payload — byte-for-byte what
    // a v6 writer produced — and restamp the header version to 6.
    let seg = segment_files(&dir).remove(0);
    let bytes = std::fs::read(&seg).unwrap();
    let len = u32::from_le_bytes(bytes[HEADER..HEADER + 4].try_into().unwrap()) as usize;
    let payload = &bytes[HEADER + 8..HEADER + 8 + len];
    let mut v = crate::payload_as_value(payload);
    assert!(
        v["Snapshot"].as_object_mut().unwrap().remove("arm_sequence").is_some(),
        "the v7 writer stamps arm_sequence"
    );
    // a v6 frame predates `conditionals` too — strip it so the payload is byte-faithful
    assert!(
        v["Snapshot"].as_object_mut().unwrap().remove("order_emulation_arms").is_some(),
        "the v8 writer stamps conditionals"
    );
    let stripped = crate::payload_of_value(&v);
    let mut out = bytes[..HEADER].to_vec();
    out[4..8].copy_from_slice(&crate::format::BINARY_VERSION.to_le_bytes());
    out.extend_from_slice(&(stripped.len() as u32).to_le_bytes());
    out.extend_from_slice(&fnv1a32(&stripped).to_le_bytes());
    out.extend_from_slice(&stripped);
    out.resize(bytes.len(), 0);
    std::fs::write(&seg, out).unwrap();

    let recs = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(recs.len(), 1);
    match &recs[0] {
        JournalRecord::Snapshot {
            arm_sequence: arm_sequence_value,
            order_client_id_sequence,
            order_emulation_arms: conditionals,
            ..
        } => {
            assert_eq!(*arm_sequence_value, None, "absent field reads back as None, never Some(0)");
            assert!(conditionals.is_empty(), "absent books read back EMPTY, never an error");
            assert_eq!(*order_client_id_sequence, 7, "the rest of the record is untouched");
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// The v7->v8 `Snapshot` compat seam (emulator PR-3): a pre-v8 `Snapshot` frame carries NO
/// `conditionals` field, and this build must read it back as EMPTY books — a pre-existing
/// journal restores with today's (pre-PR-3) behavior, never an error. Hand-writes the v7
/// frame (strip the field from a v8 payload, re-frame, restamp the header to 7) since this
/// build's writer only ever emits v8.
#[test]
fn a_pre_v8_snap_without_conditionals_reads_back_as_empty_books() {
    let dir = tmp_dir("snap-conditionals-compat");
    let config = small_config();
    let mut j = Journal::open_named(&dir, config).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD)
        .unwrap();
    drop(j);

    let seg = segment_files(&dir).remove(0);
    let bytes = std::fs::read(&seg).unwrap();
    let len = u32::from_le_bytes(bytes[HEADER..HEADER + 4].try_into().unwrap()) as usize;
    let payload = &bytes[HEADER + 8..HEADER + 8 + len];
    let mut v = crate::payload_as_value(payload);
    assert!(
        v["Snapshot"].as_object_mut().unwrap().remove("order_emulation_arms").is_some(),
        "the v8 writer stamps conditionals"
    );
    let stripped = crate::payload_of_value(&v);
    let mut out = bytes[..HEADER].to_vec();
    out[4..8].copy_from_slice(&crate::format::BINARY_VERSION.to_le_bytes());
    out.extend_from_slice(&(stripped.len() as u32).to_le_bytes());
    out.extend_from_slice(&fnv1a32(&stripped).to_le_bytes());
    out.extend_from_slice(&stripped);
    out.resize(bytes.len(), 0);
    std::fs::write(&seg, out).unwrap();

    let recs = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(recs.len(), 1);
    match &recs[0] {
        JournalRecord::Snapshot {
            order_emulation_arms: conditionals,
            arm_sequence: arm_sequence_value,
            order_client_id_sequence,
            ..
        } => {
            assert!(conditionals.is_empty(), "absent field reads back as EMPTY books");
            assert_eq!(*arm_sequence_value, Some(9), "the v7-era field is untouched");
            assert_eq!(*order_client_id_sequence, 7, "the rest of the record is untouched");
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

/// The v10->v11 `Snapshot` compat seam (live-runtime OCO/OTO): a pre-v11 `Snapshot` frame carries NO
/// `contingencies` field, and this build must read it back as an EMPTY book — a pre-OCO/OTO
/// journal restores with today's behavior (no contingency state), never an error. Hand-writes
/// the v10 frame (strip the field from a v11 payload, re-frame, restamp the header to 10).
#[test]
fn a_pre_v11_snap_without_contingencies_reads_back_as_empty() {
    let dir = tmp_dir("snap-contingencies-compat");
    let config = small_config();
    let mut j = Journal::open_named(&dir, config).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &snap_engines(), "sess", 7, 9, JournalSnapshotParts::default(), 0xABCD)
        .unwrap();
    drop(j);

    let seg = segment_files(&dir).remove(0);
    let bytes = std::fs::read(&seg).unwrap();
    let len = u32::from_le_bytes(bytes[HEADER..HEADER + 4].try_into().unwrap()) as usize;
    let payload = &bytes[HEADER + 8..HEADER + 8 + len];
    let mut v = crate::payload_as_value(payload);
    assert!(
        v["Snapshot"].as_object_mut().unwrap().remove("contingencies").is_some(),
        "the v11 writer stamps contingencies"
    );
    let stripped = crate::payload_of_value(&v);
    let mut out = bytes[..HEADER].to_vec();
    out[4..8].copy_from_slice(&crate::format::BINARY_VERSION.to_le_bytes());
    out.extend_from_slice(&(stripped.len() as u32).to_le_bytes());
    out.extend_from_slice(&fnv1a32(&stripped).to_le_bytes());
    out.extend_from_slice(&stripped);
    out.resize(bytes.len(), 0);
    std::fs::write(&seg, out).unwrap();

    let recs = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(recs.len(), 1);
    match &recs[0] {
        JournalRecord::Snapshot {
            contingencies,
            order_emulation_arms: conditionals,
            order_client_id_sequence,
            ..
        } => {
            assert!(contingencies.is_empty(), "absent field reads back as an EMPTY book");
            assert!(conditionals.is_empty(), "the v8-era field is still empty/intact");
            assert_eq!(*order_client_id_sequence, 7, "the rest of the record is untouched");
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------------------
// v15: `AccountState.route_key` — the journal half of the multi-account balance routing fix
// ---------------------------------------------------------------------------------------

/// **THE BYTE-IDENTITY GATE: a default-account box writes the frame it always wrote.**
///
/// Spelled as a LITERAL rather than derived from the types, so a change to `AccountState`
/// cannot move both sides of the comparison together — the failure mode that has let four
/// gates in this program pass while measuring nothing. These are the exact bytes a pre-v15
/// build emitted for this record, `route_key` omitted entirely by `skip_serializing_if`.
#[test]
fn an_unstamped_account_state_frame_is_byte_identical_to_its_pre_v15_bytes() {
    let dir = tmp_dir("acct-state-bytes");
    let config = small_config();
    let mut j = Journal::open_named(&dir, config).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &account_state_ingest(None)).unwrap();
    drop(j);

    assert_eq!(
        framed_payloads(&dir),
        vec![
            concat!(
                r#"{"Command":{"sequence":0,"now_ms":1000,"message":{"Event":{"type":"AccountState","#,
                r#""venue":"binance","balances":[["USDT",1234.5]],"timestamp":7}}}}"#
            )
            .to_string()
        ],
        "no `route_key` key may appear in a default-account box's journal"
    );
}

/// …and a LABELLED account's frame does carry it, and reads back as the key the router folds
/// on. Without this the gate above would pass just as well if the field never serialized.
#[test]
fn a_stamped_account_state_frame_carries_its_route_key_through_the_journal() {
    let dir = tmp_dir("acct-state-stamped");
    let config = small_config();
    let mut j = Journal::open_named(&dir, config).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &account_state_ingest(Some("binance#ALT"))).unwrap();
    drop(j);

    assert!(
        framed_payloads(&dir)[0].contains(r#""route_key":"binance#ALT""#),
        "got {:?}",
        framed_payloads(&dir)
    );
    match &Journal::read_all(&dir, &table()).unwrap()[0] {
        JournalRecord::Command {
            message: vike_execution::Ingest::Event(vike_model::events::Event::AccountState(a)),
            ..
        } => assert_eq!(a.route_key, Some(vike_execution::testing::account_key("binance#ALT"))),
        other => panic!("expected a Command carrying an AccountState, got {other:?}"),
    }
}

/// **THE REPLAY GATE: an existing (pre-v15) segment still reads back, unchanged.**
///
/// The setup is only sound because of the test above it: the records this build writes for an
/// unstamped snapshot ARE the bytes a v14 build wrote, so restamping the header to 14 produces
/// a genuine v14 segment rather than an approximation of one.
#[test]
fn a_pre_v15_segment_of_account_states_replays_unchanged() {
    let dir = tmp_dir("acct-state-v14-replay");
    let config = small_config();
    let mut j = Journal::open_named(&dir, config).unwrap();
    j.share_order_sessions(table());
    for i in 0..3 {
        j.append_command(1_000 + i as i64, &account_state_ingest(None)).unwrap();
    }
    drop(j);
    let before = framed_payloads(&dir);

    let seg = segment_files(&dir).remove(0);
    let mut bytes = std::fs::read(&seg).unwrap();
    bytes[4..8].copy_from_slice(&crate::format::BINARY_VERSION.to_le_bytes());
    std::fs::write(&seg, bytes).unwrap();

    assert_eq!(framed_payloads(&dir), before, "restamping the header touches no frame");
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 3, "a v14 segment of balance snapshots is fully readable");
    for r in &back {
        match r {
            JournalRecord::Command {
                message: vike_execution::Ingest::Event(vike_model::events::Event::AccountState(a)),
                ..
            } => assert_eq!(
                a.route_key, None,
                "a pre-v15 frame means THE venue's sole account, and must read back as that"
            ),
            other => panic!("expected a Command carrying an AccountState, got {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------------------
// `OrderRequest.order_type` became `vike_model::OrderType`: every word ever written stays
// readable and re-writes to the very same bytes (no migration, decision 0117)
// ---------------------------------------------------------------------------------------

/// A `Snapshot` whose registry holds an order ADOPTED from a venue under the venue's own word
/// (`"stop_market"`, not one of ours): it reads back as `OrderType::Unrecognized` with the text
/// verbatim, the engines' `state_hash` is unchanged by the round trip, and writing the read-back
/// snapshot again yields the identical frame.
#[test]
fn a_snap_holding_an_adopted_venue_order_type_re_serializes_byte_identically() {
    let report = vike_model::OrderStatusReport {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        venue_order_id: "v-9".into(),
        order_client_id: Some(key("adopted-1")),
        side: -1,
        order_type: vike_model::OrderType::Unrecognized("stop_market".into()),
        qty: 2.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: vike_model::OrderStatus::Accepted,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    let adopted = vike_model::OrderRecord::from_status_report(&report).unwrap();
    let mut engines = snap_engines();
    engines[0].registry.push(("adopted-1".into(), adopted));
    let hash = with_order_table(&table(), || vike_execution::state_hash(&engines));

    let dir = tmp_dir("snap-unrecognized-order-type");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &engines, "sess", 7, 9, JournalSnapshotParts::default(), hash).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(written[0].contains(r#""order_type":"stop_market""#), "{written:?}");

    let back = match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Snapshot { engines, .. } => engines,
        other => panic!("expected Snapshot, got {other:?}"),
    };
    let order = &back[0].registry.last().unwrap().1.request.order_type;
    assert_eq!(order, &vike_model::OrderType::Unrecognized("stop_market".into()));
    assert_eq!(
        with_order_table(&table(), || vike_execution::state_hash(&back)),
        hash,
        "the determinism fence does not move"
    );

    let again = tmp_dir("snap-unrecognized-order-type-again");
    let mut j = Journal::open_named(&again, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_snap(1_000, &back, "sess", 7, 9, JournalSnapshotParts::default(), hash).unwrap();
    drop(j);
    assert_eq!(framed_payloads(&again), written, "the re-written frame is byte-identical");
}

/// A `MintedSubmit` whose request carries a word that is not EXACTLY ours (`"LIMIT"`, as a
/// stringly writer could have stored it) reads back as `Unrecognized("LIMIT")` and re-writes to
/// the identical frame — the stored door never normalises.
#[test]
fn a_minted_submit_with_an_upper_case_order_type_re_serializes_byte_identically() {
    let minted = serde_json::json!({
        "MintedSubmit": {
            "sequence": 0,
            "now_ms": 1_000,
            "request": { "order_client_id": "c-1", "venue": "sim", "symbol": "BTCUSDT",
                     "side": 1, "qty": 1.0, "order_type": "LIMIT", "price": 2.0 }
        }
    });
    let req = match vike_order_sessions::test_support::in_table(|| {
        serde_json::from_value::<JournalRecord>(minted)
    })
    .unwrap()
    {
        JournalRecord::MintedSubmit { request: req, .. } => req,
        other => panic!("expected MintedSubmit, got {other:?}"),
    };
    assert_eq!(req.order_type, vike_model::OrderType::Unrecognized("LIMIT".into()));

    let dir = tmp_dir("minted-unrecognized-order-type");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_minted_submit(1_000, &req, None).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(written[0].contains(r#""order_type":"LIMIT""#), "{written:?}");

    let back = match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::MintedSubmit { request: req, .. } => req,
        other => panic!("expected MintedSubmit, got {other:?}"),
    };
    assert_eq!(back, req);
    let again = tmp_dir("minted-unrecognized-order-type-again");
    let mut j = Journal::open_named(&again, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_minted_submit(1_000, &back, None).unwrap();
    drop(j);
    assert_eq!(framed_payloads(&again), written, "the re-written frame is byte-identical");
}
