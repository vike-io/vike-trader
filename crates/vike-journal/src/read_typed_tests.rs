//! Every reader over TYPED segments (journal format 39, decision 0316): a NAMED journal a real `Journal` wrote
//! (`Journal::open_named`), its segments rewritten typed (`crate::retype_segment`), reads record for record as the
//! named one through every reader; a resumed read, the boot's read from its newest `Snapshot` and the durable repair
//! collect the segment's dictionary from its header; a table never crosses a segment; a torn dictionary frame halts
//! like a torn record; and a named writer never appends a named frame to a typed segment. The typed WRITER's own
//! suite is `writer_typed_tests.rs`.

use std::path::Path;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::table;

use super::*;
use crate::codec::dictionary::SegmentDictionary;
use crate::format::{BASE_VERSION, HEADER, REBALANCE_ID_VERSION};
use crate::frame::JournalCorruptCause;
use crate::segment::segment_path;
use crate::testutil::*;
use crate::{Journal, JournalSnapshotParts, retype_segment, typed_segment_bytes};

fn same(a: &[JournalRecord], b: &[JournalRecord]) {
    assert_eq!(a.len(), b.len(), "as many records");
    for (x, y) in a.iter().zip(b) {
        assert_eq!(named(x), named(y), "the same record: {x:?}");
    }
}

/// A fill naming symbol `n % 7` (so a new word is first named deep inside a segment, and its dictionary frame with it),
/// our v1 order id `n` and its paper trade id.
fn fill(n: u64) -> vike_execution::Ingest {
    let order = vike_order_sessions::test_support::key(&format!("deadbeef{n}"));
    vike_execution::Ingest::Event(vike_model::events::Event::Fill(vike_model::events::FillEvent {
        trade_id: vike_model::events::TradeId::paper(order, 1),
        order_client_id: order,
        venue: if n.is_multiple_of(2) { vike_model::Venue::Bybit } else { vike_model::Venue::Sim },
        symbol: format!("SYM{}USDT.P", n % 7).as_str().into(),
        side: 1,
        last_qty: 1.0 + n as f64,
        last_price: 100.0,
        commission: 0.01,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Taker,
        timestamp: 1_000 + n as i64,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }))
}

/// A named journal a real writer wrote into `dir`: fills and cancels across several segments, a `Snapshot` in the
/// middle and one near the end, the writer closed. Returns the last sequence.
///
/// Closed, not flushed: a flush's fence gives up once the write thread is silent for the order path's bound,
/// `crates/vike-journal/src/handoff.rs`'s `FENCE_BOUND` (1 s), which a loaded CI runner's filesystem outlasted on this
/// burst (2026-12-27); the stop drains every frame into the files however long the write thread is held.
fn write_named(dir: &Path) -> u64 {
    let mut j = Journal::open_named(dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let mut last = 0;
    for n in 0..400u64 {
        j.append_command(1_000 + n as i64, &fill(n)).unwrap();
        last = j.append_command(1_000 + n as i64, &ingest(n)).unwrap();
        if n == 150 || n == 390 {
            last = j
                .append_snap(
                    1_000 + n as i64,
                    &snap_engines(),
                    "deadbeef",
                    n,
                    n,
                    JournalSnapshotParts::default(),
                    7,
                )
                .unwrap();
        }
    }
    drop(j);
    last
}

/// A copy of `from`'s segments in `to`, every one rewritten typed. Returns how many segments.
fn typed_copy(from: &Path, to: &Path) -> usize {
    let mut n = 0;
    for path in segment_files(from) {
        let target = to.join(path.file_name().unwrap());
        std::fs::copy(&path, &target).unwrap();
        retype_segment::<OrderSessions>(&target).unwrap();
        n += 1;
    }
    n
}

fn version_of(path: &Path) -> u32 {
    let bytes = std::fs::read(path).unwrap();
    u32::from_le_bytes(bytes[4..8].try_into().unwrap())
}

#[test]
fn every_reader_reads_a_typed_journal_as_the_named_one() {
    let (named_dir, typed_dir) = (tmp_dir("typed-named"), tmp_dir("typed-typed"));
    let last = write_named(&named_dir);
    let segments = typed_copy(&named_dir, &typed_dir);
    assert!(segments >= 3, "the journal spans several segments ({segments})");
    for path in segment_files(&typed_dir) {
        assert_eq!(version_of(&path), BASE_VERSION);
    }
    let all = Journal::read_all(&named_dir, &table()).unwrap();
    assert_eq!(crate::record_sequence(all.last().unwrap()), last);
    same(&Journal::read_all(&typed_dir, &table()).unwrap(), &all);
    // the boot's reads: the whole journal, and from the newest `Snapshot` on
    let (located, halt) = Journal::read_all_located(&typed_dir, &table()).unwrap();
    assert!(halt.is_none());
    same(&located, &all);
    // a named journal is below the floor (format 42): the boot refuses it
    assert!(Journal::read_from_latest_snap_located(&named_dir, &table()).is_err());
    assert!(Journal::read_all_located(&named_dir, &table()).is_err());
    let (from_snap, halt) = Journal::read_from_latest_snap_located(&typed_dir, &table()).unwrap();
    assert!(halt.is_none());
    let newest = all.iter().rposition(|r| matches!(r, JournalRecord::Snapshot { .. })).unwrap();
    same(&from_snap, &all[newest..]);
    // the tail readers: a poll, the execution stream's paged drain (each page resumes mid-segment)
    for after in [0, 100, 401, last - 3] {
        same(
            &read_since(&typed_dir, after, &table()).unwrap(),
            &read_since(&named_dir, after, &table()).unwrap(),
        );
    }
    let mut paged = Vec::new();
    let mut after = None;
    loop {
        let (page, halt) = read_closed_since(&typed_dir, after, 37, &table()).unwrap();
        assert!(halt.is_none());
        let Some(tail) = page.last() else { break };
        after = Some(crate::record_sequence(tail));
        paged.extend(page);
    }
    same(&paged, &all);
    // the tearsheet's read
    assert_eq!(
        format!("{:?}", crate::fills_from_journal::<OrderSessions>(&typed_dir).unwrap()),
        format!("{:?}", crate::fills_from_journal::<OrderSessions>(&named_dir).unwrap())
    );
    assert_eq!(Journal::latest_segment_version(&typed_dir).unwrap(), Some(BASE_VERSION));
}

#[test]
fn the_prune_moves_the_same_segments_of_a_typed_journal() {
    let (named_dir, typed_dir) = (tmp_dir("typed-prune-named"), tmp_dir("typed-prune-typed"));
    write_named(&named_dir);
    typed_copy(&named_dir, &typed_dir);
    let names = |pass: crate::JournalArchivePass| {
        let mut moved = pass.moved;
        moved.sort_unstable();
        moved
    };
    let named = names(prune_closed(&named_dir).unwrap());
    assert!(!named.is_empty(), "the named journal has superseded segments");
    assert_eq!(names(prune_closed(&typed_dir).unwrap()), named);
    same(
        &Journal::read_all(&typed_dir, &table()).unwrap(),
        &Journal::read_all(&named_dir, &table()).unwrap(),
    );
}

/// A typed segment whose words are first named deep inside it, so its dictionary frames sit between records.
fn deep_words(first_sequence: u64, n: u64) -> Vec<JournalRecord> {
    (0..n)
        .map(|k| JournalRecord::Command {
            sequence: first_sequence + k,
            now_ms: 5_000 + k as i64,
            message: fill(k),
        })
        .collect()
}

#[test]
fn a_paged_read_that_stops_mid_segment_resumes_with_the_words_before_it() {
    let dir = tmp_dir("typed-paged");
    let records = deep_words(0, 120);
    std::fs::write(segment_path(&dir, 0), typed_segment_bytes(0, &records, 64 * 1024, &table()))
        .unwrap();
    for step in [1, 7, 4096] {
        for page in [1, 2, 5, 13] {
            let mut memo = SegmentMemo::default();
            let mut read = Vec::new();
            let mut after = None;
            let whole = JournalDurableMark { segment_index: u64::MAX, offset: usize::MAX };
            loop {
                let out =
                    read_window(&dir, after, Some(whole), page, &mut memo, step, &table()).unwrap();
                let Some(tail) = out.last() else { break };
                after = Some(crate::record_sequence(tail));
                read.extend(out);
            }
            same(&read, &records);
        }
    }
}

#[test]
fn the_durable_repair_carries_the_words_from_the_working_files_header() {
    let dir = tmp_dir("typed-repair");
    let records = deep_words(0, 90);
    let bytes = typed_segment_bytes(0, &records, 64 * 1024, &table());
    let starts = frame_starts_of(&bytes);
    // the working file kept the first 30 frames (a power cut lost the rest); the copy holds the session from the
    // resume point at frame 10 on (a hole below it), so every word of the frames it carries back was defined before it
    let (resume, cut) = (starts[10], starts[30]);
    let mut work = bytes[..cut].to_vec();
    work.resize(bytes.len(), 0);
    std::fs::write(segment_path(&dir, 0), &work).unwrap();
    let mut copy = vec![0u8; bytes.len()];
    copy[..HEADER].copy_from_slice(&bytes[..HEADER]);
    copy[resume..].copy_from_slice(&bytes[resume..]);
    std::fs::write(crate::durable::durable_path(&dir, 0), &copy).unwrap();
    let notes = crate::repair_from_durable_copies(&dir).unwrap();
    assert_eq!(notes.len(), 1, "the segment was repaired: {notes:?}");
    same(&Journal::read_all(&dir, &table()).unwrap(), &records);
    assert!(!crate::durable::durable_path(&dir, 0).exists());
}

/// Every frame's start offset in a segment's bytes.
fn frame_starts_of(bytes: &[u8]) -> Vec<usize> {
    let mut at = HEADER;
    let mut starts = Vec::new();
    while at + 8 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        if len == 0 {
            break;
        }
        starts.push(at);
        at += 8 + len;
    }
    starts
}

/// One fill `Command` naming `symbol`.
fn fill_of(sequence: u64, symbol: &str) -> JournalRecord {
    let mut message = fill(sequence);
    if let vike_execution::Ingest::Event(vike_model::events::Event::Fill(f)) = &mut message {
        f.symbol = symbol.into();
    }
    JournalRecord::Command { sequence, now_ms: 9_000, message }
}

fn symbol_of(record: &JournalRecord) -> String {
    match record {
        JournalRecord::Command {
            message: vike_execution::Ingest::Event(vike_model::events::Event::Fill(f)),
            ..
        } => f.symbol.to_string(),
        other => panic!("a fill: {other:?}"),
    }
}

/// THE CROSS-SEGMENT CASE: id 1 names `BTCUSDT.P` in segment N and `ETHUSDT.P` in segment N+1. A record of N+1
/// resolves ETH; a record of N+1 that names an id only N defined halts the read as `ParseFailed`, never resolves.
#[test]
fn an_id_never_resolves_through_another_segments_table() {
    let dir = tmp_dir("typed-cross");
    std::fs::write(
        segment_path(&dir, 0),
        typed_segment_bytes(0, &[fill_of(0, "BTCUSDT.P")], 4096, &table()),
    )
    .unwrap();
    let next = [fill_of(1, "ETHUSDT.P")];
    std::fs::write(segment_path(&dir, 1), typed_segment_bytes(1, &next, 4096, &table())).unwrap();
    let all = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(all.iter().map(symbol_of).collect::<Vec<_>>(), ["BTCUSDT.P", "ETHUSDT.P"]);
    // a record of segment 1 written against segment 0's table, where it defined a second word, id 2
    let mut dict = SegmentDictionary::default();
    let mut payload = Vec::new();
    for record in [fill_of(0, "BTCUSDT.P"), fill_of(2, "SOLUSDT.P")] {
        payload.clear();
        let record = record.as_record_ref();
        crate::codec::records::encode_record(&mut payload, &record, &mut dict, Some(&table()))
            .unwrap();
    }
    let mut bytes = std::fs::read(segment_path(&dir, 1)).unwrap();
    let at = frame_starts_of(&bytes)
        .last()
        .map(|&s| s + 8 + u32::from_le_bytes(bytes[s..s + 4].try_into().unwrap()) as usize)
        .unwrap();
    bytes[at..at + 4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes[at + 4..at + 8].copy_from_slice(&crate::fnv1a32(&payload).to_le_bytes());
    bytes[at + 8..at + 8 + payload.len()].copy_from_slice(&payload);
    std::fs::write(segment_path(&dir, 1), &bytes).unwrap();
    let (records, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!(records.len(), 2, "every record before the stale reference reads");
    let halt = halt.expect("the stale reference halts the read");
    assert_eq!(
        (halt.cause, halt.segment_index, halt.offset),
        (JournalCorruptCause::ParseFailed, 1, at)
    );
}

#[test]
fn a_torn_dictionary_frame_halts_like_a_torn_record() {
    let dir = tmp_dir("typed-torn-words");
    let records = deep_words(0, 20);
    let mut bytes = typed_segment_bytes(0, &records, 8192, &table());
    // the third frame of the segment is a dictionary frame (the second record names a new symbol)
    let starts = frame_starts_of(&bytes);
    let dictionary =
        *starts.iter().skip(1).find(|&&s| bytes[s + 8..s + 10] == [0xc1, 0xff]).unwrap();
    bytes[dictionary + 12] ^= 0x55;
    std::fs::write(segment_path(&dir, 0), &bytes).unwrap();
    let (read, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    let halt = halt.expect("a torn dictionary frame halts");
    assert_eq!((halt.cause, halt.offset), (JournalCorruptCause::CheckMismatch, dictionary));
    same(&read, &records[..read.len()]);
    assert!(read.len() < records.len());
}

/// A NAMED writer (a test's `Journal::open_named`, the builds before the typed writer) never appends a named frame to a
/// typed segment: it goes on in a new segment stamped the last named format.
#[test]
fn open_never_appends_a_named_frame_to_a_typed_segment() {
    let dir = tmp_dir("typed-open");
    let records = deep_words(0, 10);
    let typed = typed_segment_bytes(0, &records, small_config().segment_bytes as usize, &table());
    std::fs::write(segment_path(&dir, 0), &typed).unwrap();
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let seq = j.append_command(9_999, &ingest(99)).unwrap();
    assert_eq!(seq, 10, "the sequence goes on from the typed segment's last record");
    j.flush().unwrap();
    drop(j);
    assert_eq!(
        std::fs::read(segment_path(&dir, 0)).unwrap(),
        typed,
        "the typed segment is never written"
    );
    assert_eq!(
        version_of(&segment_path(&dir, 1)),
        REBALANCE_ID_VERSION,
        "the new segment is the last named format"
    );
    let all = Journal::read_all(&dir, &table()).unwrap();
    same(&all[..10], &records);
    assert_eq!(crate::record_sequence(&all[10]), 10);
}

/// A segment stamped past what this build reads is refused in `check_version`'s words, which the deploy's pre-flight
/// reads.
#[test]
fn a_version_past_this_builds_is_refused_in_its_words() {
    let dir = tmp_dir("typed-future");
    let mut bytes = typed_segment_bytes(0, &deep_words(0, 2), 4096, &table());
    bytes[4..8].copy_from_slice(&(crate::format::VERSION + 1).to_le_bytes());
    std::fs::write(segment_path(&dir, 0), &bytes).unwrap();
    let err = Journal::read_all_located(&dir, &table()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "journal format version mismatch: got 52, this build reads 42..=51"
    );
}
