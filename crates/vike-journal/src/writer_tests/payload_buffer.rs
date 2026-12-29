//! The one kept payload buffer, and the `Snapshot` that takes its `state_hash` in the pass.

use super::super::*;
use super::sequences_of;
use crate::record::{JournalRecord, JournalRecordRef};
use crate::testutil::*;
use vike_order_sessions::test_support::key;
use vike_order_sessions::test_support::table;

/// Two engines with every field `state_hash` leaves out set: the hashing door must write them in the
/// record and keep them out of its hash.
fn engines_with_unhashed_fields() -> Vec<vike_execution::EngineSnapshot> {
    let mut e = snap_engines().remove(0);
    let mut order = vike_model::OrderRecord::new(vike_execution::testing::resting_limit(
        vike_order_sessions::test_support::key("s1"),
    ));
    order.request.data_delay = Some(vike_model::StreamDelay::DELAYED);
    // the user's cancel, as it reads back: a cause that says it all journals no words (SPEC_NO_TEXT §3, G5)
    order
        .deferred_events
        .push(vike_execution::testing::canceled(vike_order_sessions::test_support::key("s1"), 1));
    order.replaces = Some(key("s0"));
    order.lifetime_unknown = true;
    e.registry.push(("s1".into(), order));
    e.now_ms = 1_234;
    e.account.marks.push(((vike_model::Venue::Sim, "BTCUSDT".into()), 101.5));
    e.tier = Some(vike_model::AccountTier::Demo);
    e.seen_trade_ids = vec!["t1".into()];
    e.seen_trade_days = vec![20_000];
    e.fill_floor_ms = Some(900);
    e.ended_orders_left_out = 2;
    let mut labelled = e.clone();
    labelled.route_key = Some(vike_execution::testing::account_key("sim#ALT"));
    // a stand-in: its key hashed as its older word, and the segment stamped 40 by either door
    let mut stand_in = labelled.clone();
    stand_in.stand_in = true;
    vec![e, labelled, stand_in]
}

/// The `Snapshot` the write thread hashes and encodes (`append_snap_deferred`) writes, byte for byte, the
/// segment the given-hash door writes with `state_hash` (whose equality with its clone-and-clear spec is
/// vike-execution's `the_streaming_state_hash_equals_its_clone_and_clear_spec`), the fields the hash leaves
/// out riding the record.
#[test]
fn a_snapshot_hashed_off_the_core_writes_the_bytes_of_one_given_its_state_hash() {
    let engines = engines_with_unhashed_fields();
    let books =
        crate::JournalSnapshotParts { awaiting_engines: &engines[..1], ..Default::default() };
    let hash = vike_model::orders::client_id::with_order_table(&table(), || {
        vike_execution::state_hash(&engines)
    });
    let (given, hashed) = (tmp_dir("snap-given"), tmp_dir("snap-hashed"));
    let mut a = Journal::open(&given, small_config()).unwrap();
    a.share_order_sessions(table());
    let mut b = Journal::open(&hashed, small_config()).unwrap();
    b.share_order_sessions(table());
    a.append_snap(1_000, &engines, "sess", 7, 9, books, hash).unwrap();
    let owned = crate::JournalSnapshotBooks {
        awaiting_engines: engines[..1].to_vec(),
        ..Default::default()
    };
    b.append_snap_deferred(1_000, engines.clone(), "sess".into(), (7, 9), owned).unwrap();
    drop((a, b));
    let bytes = |dir: &Path| std::fs::read(&segment_files(dir)[0]).unwrap();
    assert!(bytes(&hashed) == bytes(&given), "the two doors write one segment");
    match &Journal::read_all(&hashed, &table()).unwrap()[..] {
        [JournalRecord::Snapshot { hash: read, engines: back, .. }] => {
            assert_eq!(*read, hash);
            assert_eq!(*back, engines, "the unhashed fields ride the record");
        }
        other => panic!("one Snapshot: {other:?}"),
    }
}

/// **A `Snapshot`'s trade-id lists go over from the core typed and in no order, and the write thread sorts them by
/// TEXT** (`EngineSnapshot::sort_trade_ids`), so the record writes the bytes the text lists wrote: ids of two order
/// sessions the table took in the order opposite to their texts' (by key the later text comes first), beside venue
/// ids, handed over scrambled, write the segment of the lists sorted by text with each day beside its id, under the
/// `state_hash` of those texts; and a list of the ids encodes as the old `Vec<String>` of their texts did.
#[test]
fn a_snapshots_trade_ids_of_two_sessions_write_the_bytes_of_their_texts_sorted() {
    use crate::codec::dictionary::SegmentDictionary;
    use crate::codec::fields::{List, Put, T};
    use crate::codec::wire::Enc;
    use vike_model::events::TradeId;
    use vike_model::orders::client_id::with_order_table;
    use vike_order_sessions::OrderSessions;

    let sessions = std::sync::Arc::new(OrderSessions::new());
    let (first, second) = (sessions.parse("deadbeef7"), sessions.parse("0badc0de7"));
    assert!(
        first < second && sessions.render(first).as_str() > sessions.render(second).as_str(),
        "the premise: the keys' order is not the texts'"
    );
    let ids = [
        TradeId::paper(first, 2),
        TradeId::new("venue4").unwrap(),
        TradeId::paper(second, 11),
        TradeId::new("T-8812-x").unwrap(),
        TradeId::paper(second, 3),
    ];
    let days: Vec<u32> = (20_000..).take(ids.len()).collect();
    let pairs = |ids: &[TradeId], days: &[u32]| -> Vec<(String, u32)> {
        ids.iter().map(|id| id.text_in(&sessions).to_string()).zip(days.iter().copied()).collect()
    };
    // the form the core wrote before: each id's text, sorted
    let mut old = pairs(&ids, &days);
    old.sort();
    let old_texts: Vec<String> = old.iter().map(|(text, _)| text.clone()).collect();
    assert_eq!(
        old_texts,
        ["T-8812-x", "paper-0badc0de7-11", "paper-0badc0de7-3", "paper-deadbeef7-2", "venue4"],
        "by text: neither the keys' order nor the counts'"
    );

    let mut scrambled = snap_engines().remove(0);
    scrambled.seen_trade_ids = ids.to_vec();
    scrambled.seen_trade_days = days.clone();
    scrambled.fsm_only_trade_ids = ids.iter().rev().cloned().collect();
    scrambled.fsm_only_trade_days = days.iter().rev().copied().collect();
    scrambled.account_only_trade_ids = ids[..3].to_vec();
    scrambled.seen_liquidation_ids = ids[2..].to_vec();
    let mut sorted = scrambled.clone();
    with_order_table(&sessions, || sorted.sort_trade_ids());
    assert_eq!(
        pairs(&sorted.seen_trade_ids, &sorted.seen_trade_days),
        old,
        "each day beside its id"
    );
    assert_eq!(pairs(&sorted.fsm_only_trade_ids, &sorted.fsm_only_trade_days), old);

    let hash =
        with_order_table(&sessions, || vike_execution::state_hash(std::slice::from_ref(&sorted)));
    let (given, hashed) = (tmp_dir("snap-ids-given"), tmp_dir("snap-ids-hashed"));
    let mut a = Journal::open(&given, small_config()).unwrap();
    a.share_order_sessions(sessions.clone());
    let mut b = Journal::open(&hashed, small_config()).unwrap();
    b.share_order_sessions(sessions.clone());
    let parts = crate::JournalSnapshotParts::default();
    a.append_snap(1_000, std::slice::from_ref(&sorted), "sess", 7, 9, parts, hash).unwrap();
    b.append_snap_deferred(1_000, vec![scrambled], "sess".into(), (7, 9), Default::default())
        .unwrap();
    drop((a, b));
    let bytes = |dir: &Path| std::fs::read(&segment_files(dir)[0]).unwrap();
    assert!(bytes(&hashed) == bytes(&given), "the write thread sorts what the core handed over");
    match &Journal::read_all(&hashed, &sessions).unwrap()[..] {
        [JournalRecord::Snapshot { hash: read, engines: back, .. }] => {
            assert_eq!(*read, hash);
            assert_eq!(*back, [sorted.clone()], "read back sorted");
        }
        other => panic!("one Snapshot: {other:?}"),
    }

    // A list of the ids writes the bytes of the old list of their texts, and hashes as it (the hash reads the serde).
    fn listed<X>(list: &Vec<X>, sessions: &OrderSessions) -> Vec<u8>
    where
        List<T>: Put<Vec<X>>,
    {
        let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
        let mut w = Enc { out: &mut out, dict: &mut dict, sessions: Some(sessions) };
        <List<T> as Put<Vec<X>>>::put(list, &mut w).expect("the list encodes");
        out
    }
    assert_eq!(listed(&sorted.seen_trade_ids, &sessions), listed(&old_texts, &sessions));
    let json = with_order_table(&sessions, || serde_json::to_string(&sorted.seen_trade_ids));
    assert_eq!(json.unwrap(), serde_json::to_string(&old_texts).unwrap());
}

/// Every record is encoded into ONE kept buffer: a short record after a longer one (a fat command, a
/// `Snapshot`) frames its own bytes and nothing of the record before it.
#[test]
fn a_short_record_after_a_long_one_frames_only_its_own_bytes() {
    let dir = tmp_dir("one-buffer");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let (long, short) = (fat_ingest(0), ingest(1));
    j.append_command(1, &long).unwrap();
    j.append_command(2, &short).unwrap();
    j.append_snap_deferred(
        3,
        engines_with_unhashed_fields(),
        "sess".into(),
        (0, 0),
        Default::default(),
    )
    .unwrap();
    j.append_command(4, &short).unwrap();
    drop(j);
    let seg = &segment_files(&dir)[0];
    let bytes = std::fs::read(seg).unwrap();
    let payload = |at: usize| {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        &bytes[at + 8..at + 8 + len]
    };
    let starts = frame_starts(seg);
    assert_eq!(starts.len(), 4);
    for (frame, (sequence, now_ms, message)) in
        [(0, (0, 1, &long)), (1, (1, 2, &short)), (3, (3, 4, &short))]
    {
        // typed (format 39); a cancel of a foreign id names no dictionary word, so no dictionary frame sits between
        let mut want = Vec::new();
        crate::codec::records::encode_record(
            &mut want,
            &JournalRecordRef::Command { sequence, now_ms, message },
            &mut SegmentDictionary::default(),
            Some(&table()),
        )
        .unwrap();
        assert_eq!(payload(starts[frame]), want.as_slice(), "frame {frame}");
    }
    assert_eq!(sequences_of(&Journal::read_all(&dir, &table()).unwrap()), [0, 1, 2, 3]);
}

/// MEASUREMENT, not a gate (format 34's evidence): the bytes and the encode and decode time of the records
/// the CI box's journal held most of, as JSON (formats 31..=33) and as msgpack (34). One `PAYLOAD` line per record:
/// sizes, then the median ns of an encode into a kept buffer and of a decode, over `REPS` runs each.
#[test]
#[ignore = "measurement, not a gate"]
fn measure_payload_codecs() {
    const REPS: usize = 20_001;
    let median = |mut ns: Vec<u64>| {
        ns.sort_unstable();
        ns[ns.len() / 2]
    };
    let modify = vike_model::OrderIntent::Modify {
        order_client_id: key("S00A300k3x9q2m7d1p4OL"),
        new_qty: Some(0.002),
        new_price: Some(91_234.5),
        new_trigger_price: None,
    };
    let fill = vike_execution::Ingest::Event(vike_model::events::Event::Fill(
        vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::new("2100000000123456789").unwrap(),
            order_client_id: key("S00A300k3x9q2m7d1p4OL"),
            venue: vike_model::Venue::Bybit,
            symbol: "BTCUSDT.P".into(),
            side: 1,
            last_qty: 0.002,
            last_price: 91_234.5,
            commission: 0.036_493_8,
            commission_asset: vike_model::Asset::from_word("USDT"),
            liquidity_side: "maker".to_string().into(),
            timestamp: 1_763_560_000_123,
            mark_price: Some(91_230.1),
            position_side: vike_model::events::PositionSide::Both,
        },
    ));
    let mut engines = snap_engines();
    for i in 0..100 {
        let id = format!("S00A300k3x9q2m7d1p{i:03}OL");
        let mut order = vike_model::OrderRecord::new(vike_execution::testing::resting_limit(
            vike_order_sessions::test_support::key(&id),
        ));
        order.request.price = Some(91_000.0 + f64::from(i) * 0.5);
        engines[0].registry.push((id.into(), order));
    }
    let records: [(&str, JournalRecordRef<'_>); 3] = [
        (
            "strategy-modify",
            JournalRecordRef::StrategySubmit {
                sequence: 1_234_567,
                now_ms: 1_763_560_000_000,
                mount_id: "bybit__BTCUSDT_P__1m".into(),
                intent: &modify,
                route_key: None,
            },
        ),
        (
            "venue-fill",
            JournalRecordRef::Command {
                sequence: 1_234_568,
                now_ms: 1_763_560_000_124,
                message: &fill,
            },
        ),
        (
            "snapshot-100-orders",
            JournalRecordRef::Snapshot {
                sequence: 1_234_569,
                now_ms: 1_763_560_000_125,
                engines: &engines,
                order_client_id_session: "Wk3x9q2m7d1p4",
                order_client_id_sequence: 400,
                arm_sequence: 0,
                order_emulation_arms: &[],
                contingencies: &[],
                mount_attribution: &[],
                gateway_cursors: &[],
                held_releases: &[],
                recent_order_client_ids: &[],
                emulated: &[],
                closed_trades: &[],
                awaiting_engines: &[],
                order_client_id_mounts: &[],
                order_client_id_past_sessions: &[],
                rebalances: &[],
                mount_pnl_peaks: &[],
                takes: &[],
                modifies: &[],
                hash: 0x1234_5678_9abc_def0,
            },
        ),
    ];
    // a record's order keys serialize as their texts through the test table
    vike_model::orders::client_id::with_order_table(&table(), || {
        for (what, record) in &records {
            let json = serde_json::to_vec(record).unwrap();
            let mut binary = Vec::new();
            crate::frame::encode_into(&mut binary, record);
            let mut buffer = Vec::with_capacity(json.len());
            let time = |f: &mut dyn FnMut()| {
                median(
                    (0..REPS)
                        .map(|_| {
                            let t0 = std::time::Instant::now();
                            f();
                            t0.elapsed().as_nanos() as u64
                        })
                        .collect(),
                )
            };
            let json_encode = time(&mut || {
                buffer.clear();
                serde_json::to_writer(&mut buffer, record).unwrap();
            });
            let binary_encode = time(&mut || {
                buffer.clear();
                crate::frame::encode_into(&mut buffer, record);
            });
            let json_decode = time(&mut || {
                assert!(crate::frame::decode(&json, Some(&crate::testutil::reader())).is_some())
            });
            let binary_decode = time(&mut || {
                assert!(crate::frame::decode(&binary, Some(&crate::testutil::reader())).is_some())
            });
            eprintln!(
                "PAYLOAD {what} json_bytes={} msgpack_bytes={} json_encode_ns={json_encode} \
             msgpack_encode_ns={binary_encode} json_decode_ns={json_decode} \
             msgpack_decode_ns={binary_decode}",
                json.len(),
                binary.len()
            );
        }
    });
}

/// **A held strategy submit is framed in order before anything else, or dropped without a trace** (`append.rs`'s
/// `defer_submits`): held, the pair takes the sequences it will be framed under and frames nothing; the next other
/// record frames it first, so the journal reads exactly as if it had never been held; dropped, it leaves no record
/// and no gap in the sequences; and the stop frames a pair still held.
#[test]
fn a_held_strategy_submit_is_framed_before_the_next_record_or_dropped_without_a_gap() {
    let dir = tmp_dir("held-submit");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let intent = vike_model::OrderIntent::Cancel(key("c"));
    let request = vike_model::OrderRequest { order_client_id: key("o1"), ..Default::default() };

    j.defer_submits();
    assert_eq!(j.append_strategy_submit(1, "m".into(), &intent, None).unwrap(), 0);
    assert_eq!(j.append_minted_submit(1, &request, None).unwrap(), 1);
    assert_eq!((j.deferred_submits(), j.next_sequence()), (Some(2), 2));
    assert_eq!(
        j.append_command(2, &ingest(0)).unwrap(),
        2,
        "the next record frames the pair first"
    );
    assert_eq!(j.deferred_submits(), None);

    j.defer_submits();
    j.append_strategy_submit(3, "m".into(), &intent, None).unwrap();
    j.append_minted_submit(3, &request, None).unwrap();
    assert_eq!(j.drop_deferred_submits(), 2);
    assert_eq!(j.append_command(4, &ingest(1)).unwrap(), 3, "a dropped pair leaves no gap");

    j.defer_submits();
    j.append_strategy_submit(5, "m".into(), &intent, None).unwrap();
    drop(j);

    let kinds: Vec<(u64, &str)> = Journal::read_all(&dir, &table())
        .unwrap()
        .iter()
        .map(|r| {
            let kind = match r {
                JournalRecord::StrategySubmit { .. } => "strategy",
                JournalRecord::MintedSubmit { .. } => "minted",
                JournalRecord::Command { .. } => "command",
                _ => "other",
            };
            (crate::record_sequence(r), kind)
        })
        .collect();
    assert_eq!(
        kinds,
        [(0, "strategy"), (1, "minted"), (2, "command"), (3, "command"), (4, "strategy")],
        "the stop frames a pair still held"
    );
}
