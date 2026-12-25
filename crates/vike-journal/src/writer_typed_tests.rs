//! The TYPED WRITER (journal format 39, decision 0316): every segment it begins is typed, a record's first words go
//! in one dictionary frame right before it, in the same segment, and a table never crosses a segment. The same appends
//! written typed and named (`Journal::open_named`, the builds before it) read back as the same records, and every
//! `Snapshot`'s hash is the `state_hash` of what it holds either way; a roll between a dictionary frame and its record,
//! a crash between the two and a resumed segment never leave a record naming an id its segment does not define.

use std::collections::BTreeMap;
use std::path::Path;
use vike_model::test_support::table;

use vike_execution::Ingest;
use vike_model::orders::client_id::OrderClientIdStrategyCode;
use vike_model::orders::{
    ExecutionOwnership, ExecutionReport, ExecutionReportFill, ExecutionReportOrder,
};
use vike_model::test_support::file::plant;
use vike_model::test_support::key;
use vike_model::{OrderIntent, OrderRequest, OrderStatus, OrderType};

use super::*;
use crate::codec::records::{encode_dictionary_frame, encode_record, is_dictionary_frame};
use crate::format::BASE_VERSION;
use crate::record::{JournalRecord, JournalRecordRef, JournalSnapshotBooks, JournalSnapshotParts};
use crate::testutil::*;

type Open = fn(&Path, JournalFileConfig) -> io::Result<Journal>;

const MOUNT: &str = "bybit__BTCUSDT_P__1m";

fn config(segment_bytes: u64) -> JournalFileConfig {
    JournalFileConfig { segment_bytes, flush_every: 64 }
}

/// A venue fill of our v1 order `deadbeef<n>` (its session a dictionary word) on `symbol`, paid in USDT.
fn fill(n: u64, symbol: &str) -> Ingest {
    let order = key(&format!("deadbeef{n}"));
    Ingest::Event(vike_model::events::Event::Fill(vike_model::events::FillEvent {
        trade_id: vike_model::events::TradeId::paper(order, 1),
        order_client_id: order,
        venue: vike_model::Venue::Bybit,
        symbol: symbol.into(),
        side: if n.is_multiple_of(2) { 1 } else { -1 },
        last_qty: 0.002,
        last_price: 91_234.5 + n as f64,
        commission: 0.036_493_8,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Maker,
        timestamp: 1_763_560_000_123 + n as i64,
        mark_price: Some(91_230.1),
        position_side: vike_model::events::PositionSide::Both,
    }))
}

/// The OMS's report of `message` (a fill), as the core journals one after its fold.
fn report(caused_by_sequence: u64, message: &Ingest) -> ExecutionReport {
    let Ingest::Event(vike_model::events::Event::Fill(f)) = message else { panic!("a fill") };
    ExecutionReport {
        caused_by_sequence,
        at_ms: f.timestamp,
        ownership: ExecutionOwnership::Ours,
        account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
        venue: Some(vike_model::Venue::Bybit),
        symbol: f.symbol,
        order_client_id: f.order_client_id,
        venue_order_id: Some("2100000000123456789".into()),
        mount_id: Some(MOUNT.into()),
        strategy_code: OrderClientIdStrategyCode::parse("0001"),
        order: Some(ExecutionReportOrder {
            side: f.side,
            qty: 0.004,
            order_type: OrderType::Limit,
            status: OrderStatus::PartiallyFilled,
            price: Some(f.last_price),
            trigger_price: None,
            filled_qty: f.last_qty,
            average_fill_price: f.last_price,
        }),
        fill: Some(ExecutionReportFill::of_fill(f)),
        commission_correction: None,
        error: None,
        cancel_cause: None,
    }
}

/// A strategy's limit order `deadbeef<n>` on `symbol`.
fn request(n: u64, symbol: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(&format!("deadbeef{n}")),
        venue: vike_model::Venue::Bybit,
        symbol: symbol.into(),
        side: 1,
        qty: 0.004,
        order_type: OrderType::Limit,
        price: Some(91_200.0),
        timestamp: 1_763_560_000_000,
        ..Default::default()
    }
}

/// A cancel of a foreign id `chars` long: a record that names no dictionary word.
fn cancel(chars: usize) -> Ingest {
    Ingest::Command(vike_execution::Command::Order(OrderIntent::Cancel(key(&"k".repeat(chars)))))
}

/// A real-shaped run: strategy submits and their mints, venue fills and their reports over three symbols, a held
/// submit pair, cadence `Snapshot`s handed to the write thread and a last one written at once.
fn write_run(j: &mut Journal) {
    let engines = snap_engines();
    for n in 0..240u64 {
        let symbol = ["BTCUSDT.P", "ETHUSDT.P", "SOLUSDT.P"][(n % 3) as usize];
        let at = 1_763_560_000_000 + n as i64 * 250;
        if n.is_multiple_of(4) {
            if n == 100 {
                j.defer_submits();
            }
            let order = request(n, symbol);
            let intent = OrderIntent::Submit(Box::new(order.clone()));
            j.append_strategy_submit(at, MOUNT.into(), &intent, None).unwrap();
            j.append_minted_submit(at, &order, None).unwrap();
            j.end_deferred_submits().unwrap();
        }
        let message = fill(n, symbol);
        let sequence = j.append_command(at, &message).unwrap();
        j.append_execution_report(at, &report(sequence, &message)).unwrap();
        if n % 60 == 59 {
            let books = JournalSnapshotBooks::default();
            j.append_snap_deferred(at, engines.clone(), "deadbeef".into(), (n, 0), books).unwrap();
        }
    }
    let hash = vike_execution::state_hash(&engines);
    let parts = JournalSnapshotParts::default();
    j.append_snap(1_763_570_000_000, &engines, "deadbeef", 240, 0, parts, hash).unwrap();
}

/// A record's named msgpack: two records are the same value when these are equal.
fn named(record: &JournalRecord) -> Vec<u8> {
    let mut buffer = Vec::new();
    vike_model::orders::client_id::with_order_table(&table(), || {
        crate::frame::encode_into(&mut buffer, record);
    });
    buffer
}

fn kind(record: &JournalRecord) -> &'static str {
    match record {
        JournalRecord::Command { message: Ingest::Event(_), .. } => "fill",
        JournalRecord::Command { .. } => "command",
        JournalRecord::ExecutionReport { .. } => "report",
        JournalRecord::StrategySubmit { .. } => "strategy-submit",
        JournalRecord::MintedSubmit { .. } => "minted-submit",
        JournalRecord::Snapshot { .. } => "snapshot",
        _ => "other",
    }
}

/// Every frame of `dir`'s segments, in order: `(is a dictionary frame, its bytes with its length and check)`.
fn frames(dir: &Path) -> Vec<(bool, usize)> {
    let mut paths = segment_files(dir);
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let bytes = std::fs::read(&path).unwrap();
        for at in frame_starts(&path) {
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            out.push((is_dictionary_frame(&bytes[at + 8..at + 8 + len]), 8 + len));
        }
    }
    out
}

/// **The same appends, written typed and written named, read back as the same records** (the writer's half of the
/// replay fence: a restore reads the values, and `state_hash` hashes the decoded engines, so a typed journal restores
/// to the state the same history written named restores to). Every `Snapshot`'s hash is the `state_hash` of the
/// engines it holds, read from either. Prints the bytes per record kind of each (`TYPED-SIZE`).
#[test]
fn the_same_appends_written_typed_and_named_read_back_the_same_records() {
    let (typed, named_dir) = (tmp_dir("both-ways-typed"), tmp_dir("both-ways-named"));
    for (dir, open) in [(&typed, Journal::open as Open), (&named_dir, Journal::open_named)] {
        let mut j = open(dir, config(16 * 1024)).unwrap();
        j.share_order_sessions(table());
        write_run(&mut j);
    }
    let (a, b) = (
        Journal::read_all(&typed, &table()).unwrap(),
        Journal::read_all(&named_dir, &table()).unwrap(),
    );
    assert_eq!(a.len(), 605, "240 fills and their reports, 60 submit pairs, 5 Snapshots");
    assert_eq!(a.len(), b.len(), "as many records");
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(named(x), named(y), "the same record: {x:?}");
    }
    let mut snapshots = 0;
    for record in &a {
        if let JournalRecord::Snapshot { engines, hash, .. } = record {
            assert_eq!(*hash, vike_execution::state_hash(engines), "the fence's hash");
            snapshots += 1;
        }
    }
    assert_eq!(snapshots, 5, "four cadence Snapshots and the last one");
    assert!(segment_files(&typed).len() >= 2, "the typed run rolls");
    for path in segment_files(&typed) {
        let header = std::fs::read(&path).unwrap()[4..8].try_into().unwrap();
        assert_eq!(u32::from_le_bytes(header), BASE_VERSION, "every segment typed, at the base");
    }

    // the bytes, per record kind: the typed record frames in order are the records read back, its dictionary frames
    // counted apart
    let typed_frames = frames(&typed);
    let words: usize = typed_frames.iter().filter(|f| f.0).map(|f| f.1).sum();
    let records: Vec<usize> = typed_frames.iter().filter(|f| !f.0).map(|f| f.1).collect();
    let named_frames: Vec<usize> = frames(&named_dir).iter().map(|f| f.1).collect();
    assert_eq!((records.len(), named_frames.len()), (a.len(), a.len()));
    let mut by_kind: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
    for ((record, t), n) in a.iter().zip(&records).zip(&named_frames) {
        let row = by_kind.entry(kind(record)).or_default();
        *row = (row.0 + 1, row.1 + t, row.2 + n);
    }
    for (kind, (count, t, n)) in &by_kind {
        eprintln!(
            "TYPED-SIZE kind={kind} records={count} typed_avg={} named_avg={} saved={:.1}%",
            t / count,
            n / count,
            100.0 * (1.0 - *t as f64 / *n as f64)
        );
    }
    let (t, n) = (records.iter().sum::<usize>() + words, named_frames.iter().sum::<usize>());
    eprintln!(
        "TYPED-SIZE total records={} typed={t} (dictionary frames {words}) named={n} saved={:.1}%",
        a.len(),
        100.0 * (1.0 - t as f64 / n as f64)
    );
    assert!(t < n, "typed {t} < named {n}");
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A small segment the writer wrote: its header (39), the dictionary frame a fill's first words need, the fill, its
/// report (a lazy frame, behind the dictionary frame of its mount id), a cancel that names no word. ⚠ A change here is
/// a FORMAT change.
const GOLDEN_SEGMENT: &str = concat!(
    // the header: `VJL1`, 50 (the base since the commission-names step), first sequence 0
    "564a4c31",
    "32000000",
    "0000000000000000",
    // the fill's words: `deadbeef` (a name, our ids' session), `BTCUSDT.P` (a symbol), `USDT` (an asset)
    "21000000d43e620bc1ff030501086465616462656566010209425443555344542e5002030455534454",
    // the fill
    "46000000c0134e1ac10000d00f40010100003b0dff1f000101000700010101000700020201fca9f1d24d62603f000000009846f640ad7603bb50afa23f030084aaf0c5d3669a999999e145f64000",
    // the report's word: its mount id
    "1a000000ae695933c1ff0104041462796269745f5f425443555344545f505f5f316d",
    // the report (its row's `n` 16 since K1's trailing `cancel_cause`, absent here; 15 after decision 0319's
    // trailing `error`, CRC `b1e0a1ea`; 14 before, CRC `8c15c6a4`)
    "8b0000001efe3c26c10f01d20f84010101800110fe0f84aaf0c5d366000002020101000700133231303030303030303031323334353637383904303030312508df01fca9f1d24d62703f0104000000009846f640fca9f1d24d62603f000000009846f6402e09ff010001010007000101fca9f1d24d62603f000000009846f640ad7603bb50afa23f03009a999999e145f64000",
    // the cancel
    "0f000000b41ddea4c10002d40f09010104000202026b6b",
);

/// **A small typed segment, pinned byte for byte**: what the writer puts in a file, dictionary frames included.
#[test]
fn a_small_typed_segment_is_pinned_byte_for_byte() {
    let dir = tmp_dir("typed-golden");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let message = fill(7, "BTCUSDT.P");
    let sequence = j.append_command(1_000, &message).unwrap();
    j.append_execution_report(1_001, &report(sequence, &message)).unwrap();
    j.append_command(1_002, &cancel(2)).unwrap();
    drop(j);
    let seg = segment_files(&dir).remove(0);
    let bytes = std::fs::read(&seg).unwrap();
    let written = hex(&bytes[..crate::end_of_frames(&seg)]);
    assert_eq!(written, GOLDEN_SEGMENT, "the typed segment moved; it is now:\n{written}");
}

/// What appending `message` under `sequence` would add to the live segment: its dictionary frame's bytes (`0`: none)
/// and its record frame's.
fn frames_of(j: &Journal, sequence: u64, message: &Ingest) -> (usize, usize) {
    let mut dict = j.codec.dict.clone();
    let mut payload = Vec::new();
    let record = JournalRecordRef::Command { sequence, now_ms: 2, message };
    encode_record(&mut payload, &record, &mut dict, Some(&table())).unwrap();
    let mut words = Vec::new();
    let dictionary =
        if encode_dictionary_frame(&mut words, &mut dict) { 8 + words.len() } else { 0 };
    (dictionary, 8 + payload.len())
}

fn room(j: &Journal) -> usize {
    j.stage.len() - j.cursor
}

/// The record `path` holds, read ALONE: copied into a directory of its own as its only segment.
fn read_alone(path: &Path, tag: &str) -> Vec<JournalRecord> {
    let alone = tmp_dir(tag);
    std::fs::copy(path, segment_path(&alone, 0)).unwrap();
    Journal::read_all(&alone, &table()).unwrap()
}

/// **A roll between a dictionary frame and its record**: when the record would fit and the two would not, both go to
/// the next segment, whose new table defines EVERY word of the record again (the ones the old segment defined too),
/// so the new segment reads alone, and the old one ends on its last record, no dictionary frame left without one.
#[test]
fn a_roll_between_a_dictionary_frame_and_its_record_defines_every_word_again() {
    let dir = tmp_dir("typed-roll-words");
    let mut j = Journal::open(&dir, config(16 * 1024)).unwrap();
    j.share_order_sessions(table());
    let known = fill(0, "BTCUSDT.P");
    let fresh = fill(1, "ETHUSDT.P");
    j.append_command(1, &known).unwrap();
    let (words, record) = frames_of(&j, j.sequence, &fresh);
    assert!(words > 0, "the fresh symbol is a word the segment has not defined");
    let mut appended = 1;
    while room(&j) > words + record + 400 {
        j.append_command(1, &known).unwrap();
        appended += 1;
    }
    // a filler that names no word, sized so that the record alone fits and the two do not (the fresh record takes the
    // sequence after the filler's)
    let (words, record) = frames_of(&j, j.sequence + 1, &fresh);
    let window = record..words + record;
    let filler = (0..1_000)
        .map(cancel)
        .find(|m| {
            let (w, f) = frames_of(&j, j.sequence, m);
            w == 0 && room(&j) >= f && window.contains(&(room(&j) - f))
        })
        .expect("a filler of that size");
    j.append_command(1, &filler).unwrap();
    assert!(window.contains(&room(&j)), "the record fits, the two do not: {}", room(&j));
    let segment = j.segment_index;
    j.append_command(2, &fresh).unwrap();
    assert_eq!(j.segment_index, segment + 1, "the pair rolled");
    drop(j);

    let old = segment_path(&dir, segment);
    let old_bytes = std::fs::read(&old).unwrap();
    let last = *frame_starts(&old).last().unwrap();
    assert!(!is_dictionary_frame(&old_bytes[last + 8..]), "the old segment ends on a record");
    let new = segment_path(&dir, segment + 1);
    let new_bytes = std::fs::read(&new).unwrap();
    let starts = frame_starts(&new);
    assert_eq!(starts.len(), 2, "one dictionary frame and the record");
    assert!(is_dictionary_frame(&new_bytes[starts[0] + 8..]));
    let alone = read_alone(&new, "typed-roll-alone");
    let want = JournalRecord::Command { sequence: appended + 1, now_ms: 2, message: fresh };
    assert_eq!(alone.iter().map(named).collect::<Vec<_>>(), [named(&want)], "it reads alone");
    let all = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(all.len() as u64, appended + 2, "every record, in order");
    assert_eq!(named(all.last().unwrap()), named(&want));
}

/// **A crash after a dictionary frame and before its record**: the frame is in the file and the record is not. The
/// open resumes the clean tail in place with the frame's words in its table, so the record appended again names them
/// and no second frame binds them (which a reader would refuse).
#[test]
fn a_crash_after_a_dictionary_frame_and_before_its_record_resumes_with_its_words() {
    let dir = tmp_dir("typed-crash-words");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(1, &fill(0, "BTCUSDT.P")).unwrap();
    j.append_command(2, &fill(1, "ETHUSDT.P")).unwrap();
    drop(j);
    let seg = segment_path(&dir, 0);
    let starts = frame_starts(&seg);
    assert_eq!(starts.len(), 4, "words, a fill, the second fill's word, the second fill");
    let end = crate::end_of_frames(&seg);
    plant(&seg, starts[3], &vec![0u8; end - starts[3]]);
    assert_eq!(
        Journal::read_all(&dir, &table()).unwrap().len(),
        1,
        "the record never reached the file"
    );

    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    assert_eq!(j.next_sequence(), 1);
    j.append_command(3, &fill(1, "ETHUSDT.P")).unwrap();
    drop(j);
    assert_eq!(segment_files(&dir).len(), 1, "a clean tail resumes in place");
    assert_eq!(frame_starts(&seg).len(), 4, "the record names the words its segment holds");
    let all = Journal::read_all(&dir, &table()).unwrap();
    let want = JournalRecord::Command { sequence: 1, now_ms: 3, message: fill(1, "ETHUSDT.P") };
    assert_eq!(all.len(), 2);
    assert_eq!(named(&all[1]), named(&want));
}

/// **A resumed typed segment appends without rebinding an id**: each open seeds its table from the segment's
/// dictionary frames, so the words of the first session are named by their ids in every later one (a second binding
/// would halt every read as `ParseFailed`).
#[test]
fn a_resumed_typed_segment_appends_without_rebinding_an_id() {
    let dir = tmp_dir("typed-resume");
    for round in 0..3u64 {
        let mut j = Journal::open(&dir, small_config()).unwrap();
        j.share_order_sessions(table());
        for n in 0..6 {
            let symbol = ["BTCUSDT.P", "ETHUSDT.P"][(n % 2) as usize];
            j.append_command(1_000, &fill(round * 6 + n, symbol)).unwrap();
        }
    }
    assert_eq!(segment_files(&dir).len(), 1, "one segment, resumed twice");
    let (records, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((records.len(), halt), (18, None));
    let dictionary_frames = frames(&dir).iter().filter(|f| f.0).count();
    assert_eq!(dictionary_frames, 2, "the words are defined by the first session alone");
}

/// **A named segment an older build left is refused and never appended to** (format 42's floor step): the typed writer
/// stops at it in `check_version`'s words, before it writes a byte or begins a segment after it; an empty one too.
#[test]
fn open_refuses_a_named_segment() {
    let dir = tmp_dir("typed-after-named");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(1, &fill(0, "BTCUSDT.P")).unwrap();
    drop(j);
    let named_bytes = std::fs::read(segment_path(&dir, 0)).unwrap();
    let refused = Journal::open(&dir, small_config()).err().expect("a named segment is refused");
    assert!(refused.to_string().contains("this build reads 42..=50"), "{refused}");
    assert_eq!(std::fs::read(segment_path(&dir, 0)).unwrap(), named_bytes, "never written");
    assert!(!segment_path(&dir, 1).exists(), "and no segment begun after it");

    let empty = tmp_dir("typed-after-empty-named");
    drop(Journal::open_named(&empty, small_config()).unwrap());
    assert!(Journal::open(&empty, small_config()).is_err(), "an empty named segment too");
}

/// **A held strategy submit framed after a roll defines its words in the new segment** (`append.rs`'s
/// `DeferredSubmit`): the segment it was held in defined them, a `Snapshot` handed before the hold rolled when it was
/// framed, and the pair, kept owned, is encoded against the new segment's table, which therefore reads alone.
#[test]
fn a_held_submit_framed_after_a_roll_defines_its_words_in_the_new_segment() {
    let dir = tmp_dir("typed-held-roll");
    let mut j = Journal::open(&dir, config(16 * 1024)).unwrap();
    j.share_order_sessions(table());
    j.append_command(1, &fill(0, "BTCUSDT.P")).unwrap();
    let ids = (0..2_000).map(|n| (format!("order-client-id-{n:08}").into(), n)).collect();
    let books = JournalSnapshotBooks { recent_order_client_ids: ids, ..Default::default() };
    j.append_snap_deferred(2, snap_engines(), "deadbeef".into(), (0, 0), books).unwrap();
    let order = request(9, "BTCUSDT.P");
    j.defer_submits();
    j.append_strategy_submit(3, MOUNT.into(), &OrderIntent::Submit(Box::new(order.clone())), None)
        .unwrap();
    j.append_minted_submit(3, &order, None).unwrap();
    let held_in = j.segment_index;
    j.end_deferred_submits().unwrap();
    assert!(j.segment_index > held_in, "framing the Snapshot rolled");
    drop(j);
    let all = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(
        all.iter().map(kind).collect::<Vec<_>>(),
        ["fill", "snapshot", "strategy-submit", "minted-submit"]
    );
    let mut paths = segment_files(&dir);
    paths.sort();
    let alone = read_alone(paths.last().unwrap(), "typed-held-alone");
    assert_eq!(alone.iter().map(named).collect::<Vec<_>>(), [named(&all[2]), named(&all[3])]);
}
