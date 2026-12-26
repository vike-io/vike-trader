//! `closed_archive`: written once off the fold, read once (the JSON file, then the typed one), a torn frame and a
//! duplicate dropped.

use std::io::Write;

use super::*;
use crate::testutil::tmp_dir;

fn row(n: u64) -> TradeClosedRow {
    TradeClosedRow {
        symbol: "BTCUSDT".into(),
        tag: Default::default(),
        side: 1,
        entry_timestamp: 1_000 * n as i64,
        entry_bar: n as usize,
        entry_price: 100.0 + n as f64,
        exit_timestamp: 1_000 * n as i64 + 500,
        exit_bar: n as usize + 1,
        exit_price: 101.0 + n as f64,
        qty: 1.0,
        pnl: 1.0,
        commission: 0.25,
        net: 0.75,
    }
}

/// **The trades a writer queued are on disk once `durable` reaches them, and read back by mount and number.**
#[test]
fn queued_trades_are_durable_and_read_back_by_mount_and_number() {
    let dir = tmp_dir("archive-write");
    let mut a = TradeClosedArchive::open(&dir).unwrap();
    let sequences: Vec<u64> = (0..3).map(|n| a.enqueue("m1".into(), n, row(n))).collect();
    assert_eq!(sequences, vec![1, 2, 3], "one sequence number per trade, in order");
    a.enqueue("m2".into(), 0, row(7));
    a.close();
    assert_eq!(a.durable(), 4, "the thread wrote and synced them");
    drop(a);

    let read = read_closed_archive(&dir).unwrap();
    assert_eq!(read.trades[&MountId::new("m1")].len(), 3);
    assert_eq!(read.trades[&MountId::new("m1")][&2], row(2));
    assert_eq!(read.trades[&MountId::new("m2")][&0], row(7));
    assert_eq!((read.torn, read.duplicates), (0, 0));
    assert!(!dir.join(ARCHIVE_FILE).exists(), "the JSON file is never written again");
    assert_eq!(
        read_closed_archive(&tmp_dir("archive-none")).unwrap(),
        TradeClosedArchiveRead::default()
    );
}

/// **The writer writes the bytes the typed file spells** (the reader's hand-built frames below), and **a reopened
/// writer defines no word twice**: the header, ONE dictionary frame ahead of the first row naming its words, and no
/// dictionary frame for a row naming no new word; reopened, the table is seeded from the file, so only the new mount
/// gets a frame, under the next id.
#[test]
fn the_writer_writes_the_spelled_bytes_and_a_reopened_one_defines_no_word_twice() {
    let dir = tmp_dir("archive-pin");
    let mut a = TradeClosedArchive::open(&dir).unwrap();
    a.enqueue("trend.rs#2".into(), 0, row(0));
    a.enqueue("trend.rs#2".into(), 300, row(1));
    drop(a);
    let mut b = TradeClosedArchive::open(&dir).unwrap();
    b.enqueue("trend.rs#2".into(), 301, row(2));
    b.enqueue("m2".into(), 0, row(3));
    drop(b);

    let want = [
        TYPED_HEADER.to_vec(),
        frame(&dictionary(&[(MOUNT, 1, "trend.rs#2"), (SYMBOL, 2, "BTCUSDT")])),
        frame(&archived(1, 0, 2, &row(0))),
        frame(&archived(1, 300, 2, &row(1))),
        frame(&archived(1, 301, 2, &row(2))),
        frame(&dictionary(&[(MOUNT, 3, "m2")])),
        frame(&archived(3, 0, 2, &row(3))),
    ]
    .concat();
    assert_eq!(std::fs::read(dir.join(TYPED_ARCHIVE_FILE)).unwrap(), want);
}

/// **A crash anywhere in a batch keeps every row written before it, and the next writer's rows read**: a dead
/// writer's batch (the frame of a new word, then two rows naming it) cut at EVERY byte, then a writer reopened over
/// it. It seeds its table from what the file holds, so it defines the word again exactly when the cut lost its frame:
/// no word is defined twice, and every row it writes reads.
#[test]
fn a_crash_anywhere_in_a_batch_loses_no_row_written_before_it() {
    let first = tmp_dir("archive-crash");
    let mut a = TradeClosedArchive::open(&first).unwrap();
    a.enqueue("m1".into(), 0, row(0));
    drop(a);
    let before = std::fs::read(first.join(TYPED_ARCHIVE_FILE)).unwrap();
    let eth = |n| TradeClosedRow { symbol: "ETHUSDT".into(), ..row(n) };
    let dead = [
        frame(&dictionary(&[(SYMBOL, 3, "ETHUSDT")])),
        frame(&archived(1, 1, 3, &eth(1))),
        frame(&archived(1, 2, 3, &eth(2))),
    ]
    .concat();
    for cut in 0..=dead.len() {
        let dir = tmp_dir("archive-crash-cut");
        std::fs::write(dir.join(TYPED_ARCHIVE_FILE), [&before[..], &dead[..cut]].concat()).unwrap();
        let mut b = TradeClosedArchive::open(&dir).unwrap();
        b.enqueue("m1".into(), 3, eth(3));
        b.enqueue("m2".into(), 0, row(4));
        b.close();
        assert_eq!(b.durable(), 2, "cut {cut}");
        drop(b);

        let read = read_closed_archive(&dir).unwrap();
        let m1 = &read.trades[&MountId::new("m1")];
        assert_eq!((&m1[&0], &m1[&3]), (&row(0), &eth(3)), "cut {cut}");
        assert_eq!(read.trades[&MountId::new("m2")][&0], row(4), "cut {cut}");
        if cut == dead.len() {
            assert_eq!((&m1[&1], &m1[&2]), (&eth(1), &eth(2)), "the whole batch reads");
        }
        let mut words = SegmentDictionary::default();
        let bytes = std::fs::read(dir.join(TYPED_ARCHIVE_FILE)).unwrap();
        assert!(read_typed(&bytes, &mut words, &mut TradeClosedArchiveRead::default()));
        assert_eq!(words.len(), 4, "cut {cut}: m1, BTCUSDT, ETHUSDT and m2, each defined once");
    }
}

/// **The writer begins a file cut inside its header again, and never appends to a header it does not write**: the
/// cut header is written over (it holds no row), and a later archive format's file is refused, its bytes untouched.
#[test]
fn the_writer_begins_a_cut_header_again_and_refuses_a_header_it_does_not_write() {
    let dir = tmp_dir("archive-open");
    std::fs::write(dir.join(TYPED_ARCHIVE_FILE), &TYPED_HEADER[..3]).unwrap();
    let mut a = TradeClosedArchive::open(&dir).unwrap();
    a.enqueue("m1".into(), 0, row(0));
    drop(a);
    let read = read_closed_archive(&dir).unwrap();
    assert_eq!(read.trades[&MountId::new("m1")][&0], row(0));
    assert_eq!(read.torn, 0, "the cut header was written over");

    let later = [&TYPED_HEADER[..4], &2u32.to_le_bytes()[..]].concat();
    std::fs::write(dir.join(TYPED_ARCHIVE_FILE), &later).unwrap();
    let refused = TradeClosedArchive::open(&dir).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
    assert_eq!(std::fs::read(dir.join(TYPED_ARCHIVE_FILE)).unwrap(), later, "untouched");
}

/// **What one closed row costs in the typed file**: `record_tests.rs`'s `a_closed_row_is_about_250_bytes` row (a busy
/// BTC row, full-precision money) as a mount's 20,000th trade, once its words are defined, against the JSON file's
/// frame of the same trade. The figure the PR states is this test's.
#[test]
fn a_typed_row_is_under_a_third_of_its_json_frame() {
    let row = crate::testutil::busy_closed_row();
    let dir = tmp_dir("archive-size");
    let mut a = TradeClosedArchive::open(&dir).unwrap();
    a.enqueue("trend.rs#2".into(), 19_999, row.clone());
    drop(a);
    let before = std::fs::metadata(dir.join(TYPED_ARCHIVE_FILE)).unwrap().len();
    let mut b = TradeClosedArchive::open(&dir).unwrap();
    b.enqueue("trend.rs#2".into(), 20_000, row.clone());
    drop(b);
    let typed = (std::fs::metadata(dir.join(TYPED_ARCHIVE_FILE)).unwrap().len() - before) as usize;
    let entry = TradeClosedArchiveEntry { mount_id: "trend.rs#2".into(), n: 20_000, row };
    let json = frame(&serde_json::to_vec(&entry).unwrap()).len();
    println!("one closed row: {typed} bytes typed, {json} bytes as JSON");
    assert_eq!(
        typed, 88,
        "8 frame bytes, then 80: the code, two row heads, ids, varints, six f64s"
    );
    assert!(typed * 3 <= json, "{typed} against {json}");
}

/// **A crash mid-append, then a restart that writes again**: the torn frame the dead writer left is dropped and the
/// frames the next writer appended after it are read; the number it wrote again stands in its LAST copy.
#[test]
fn a_torn_frame_and_a_duplicate_are_dropped_and_nothing_after_them_is_lost() {
    let dir = tmp_dir("archive-torn");
    let mut a = TradeClosedArchive::open(&dir).unwrap();
    (0..2).for_each(|n| {
        a.enqueue("m1".into(), n, row(n));
    });
    drop(a);
    // The dead writer's half frame: a length, a check and the first part of the payload.
    let whole = frame(&archived(1, 2, 2, &row(2)));
    let mut f = OpenOptions::new().append(true).open(dir.join(TYPED_ARCHIVE_FILE)).unwrap();
    f.write_all(&whole[..whole.len() / 2]).unwrap();
    drop(f);

    // The next process writes number 1 again (rebuilt from its Snapshot and tail, a bar index moved) and 2 and 3.
    let mut b = TradeClosedArchive::open(&dir).unwrap();
    let again = TradeClosedRow { exit_bar: 99, ..row(1) };
    b.enqueue("m1".into(), 1, again.clone());
    b.enqueue("m1".into(), 2, row(2));
    b.enqueue("m1".into(), 3, row(3));
    drop(b);

    let read = read_closed_archive(&dir).unwrap();
    let m1 = &read.trades[&MountId::new("m1")];
    assert_eq!(
        m1.keys().copied().collect::<Vec<_>>(),
        vec![0, 1, 2, 3],
        "nothing after the torn frame is lost"
    );
    assert_eq!(m1[&1], again, "the last copy of a number stands");
    assert_eq!((read.torn, read.duplicates), (1, 1));
}

// ---- the typed file, its bytes BY HAND (the module doc's "The typed file"; the writer must write exactly these) ----

/// `v` as an unsigned LEB128 varint.
fn varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

/// A ROW: `len:u`, `n:u`, the presence bitmap, the present positions (`None` = absent).
fn row_bytes(positions: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut body = varint(positions.len() as u64);
    let mut bitmap = vec![0u8; positions.len().div_ceil(8)];
    for (p, v) in positions.iter().enumerate() {
        if v.is_some() {
            bitmap[p / 8] |= 1 << (p % 8);
        }
    }
    body.extend(bitmap);
    positions.iter().flatten().for_each(|v| body.extend(v));
    [varint(body.len() as u64), body].concat()
}

/// `t`'s `TradeClosedRow` row (`crate::codec::rows`), its symbol the Symbol entry `symbol`; an empty value absent.
fn trade_bytes(symbol: u64, t: &TradeClosedRow) -> Vec<u8> {
    let u = |v: u64| (v != 0).then(|| varint(v));
    let i = |v: i64| (v != 0).then(|| varint(((v << 1) ^ (v >> 63)) as u64));
    let f = |v: f64| (v.to_bits() != 0).then(|| v.to_le_bytes().to_vec());
    assert!(t.tag.is_empty(), "these rows carry no tag");
    row_bytes(&[
        u(symbol),
        None,
        i(i64::from(t.side)),
        i(t.entry_timestamp),
        u(t.entry_bar as u64),
        f(t.entry_price),
        i(t.exit_timestamp),
        u(t.exit_bar as u64),
        f(t.exit_price),
        f(t.qty),
        f(t.pnl),
        f(t.commission),
        f(t.net),
    ])
}

/// A frame: `[len u32 LE][check u32 LE][payload]`.
fn frame(payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len()).unwrap();
    [&len.to_le_bytes()[..], &crate::frame::fnv1a32(payload).to_le_bytes(), payload].concat()
}

/// A dictionary frame's payload: code 0, `count:u`, then `(kind:u8, id:u, len:u, UTF-8)` each.
fn dictionary(entries: &[(u8, u64, &str)]) -> Vec<u8> {
    let mut p = vec![TYPED_DICTIONARY];
    p.extend(varint(entries.len() as u64));
    for &(kind, id, word) in entries {
        p.push(kind);
        p.extend(varint(id));
        p.extend(varint(word.len() as u64));
        p.extend(word.as_bytes());
    }
    p
}

/// A row frame's payload: code 1, then the row `[mount_id M, n U, row Ty]`.
fn archived(mount: u64, n: u64, symbol: u64, t: &TradeClosedRow) -> Vec<u8> {
    let m = (mount != 0).then(|| varint(mount));
    let n = (n != 0).then(|| varint(n));
    [vec![TYPED_ROW], row_bytes(&[m, n, Some(trade_bytes(symbol, t))])].concat()
}

const SYMBOL: u8 = 1;
const MOUNT: u8 = 4;

/// Writes `trades` (mount, number, row) as the JSON file the builds before the typed one wrote.
fn plant_json(dir: &Path, trades: &[(&str, u64, TradeClosedRow)]) {
    let bytes = trades.iter().flat_map(|(mount_id, n, row)| {
        let t = TradeClosedArchiveEntry { mount_id: (*mount_id).into(), n: *n, row: row.clone() };
        frame(&serde_json::to_vec(&t).unwrap())
    });
    std::fs::write(dir.join(ARCHIVE_FILE), bytes.collect::<Vec<u8>>()).unwrap();
}

/// The kind codes the file writes are the journal's `DictKind` codes, and the header is the one the doc spells.
#[test]
fn the_typed_file_names_the_journals_word_kinds_and_its_header() {
    use crate::codec::dictionary::DictKind;
    assert_eq!((DictKind::Symbol.code(), DictKind::Mount.code()), (SYMBOL, MOUNT));
    assert_eq!(TYPED_HEADER, [0x56, 0x4A, 0x54, 0x41, 1, 0, 0, 0]);
    assert_eq!((TYPED_DICTIONARY, TYPED_ROW), (0, 1));
}

/// **A dictionary frame, then the rows naming its words**: read back by mount and number, with no `.vja` beside it.
/// The first frame's bytes are spelled out, so the writer's encoder is pinned to them.
#[test]
fn a_dictionary_frame_then_its_rows_read_back() {
    let dir = tmp_dir("archive-typed");
    let words = dictionary(&[(MOUNT, 1, "m1"), (SYMBOL, 2, "BTCUSDT")]);
    assert_eq!(
        words,
        [&[0u8, 2, 4, 1, 2][..], b"m1", &[1u8, 2, 7][..], b"BTCUSDT"].concat(),
        "code 0, two entries: (Mount, id 1, \"m1\"), (Symbol, id 2, \"BTCUSDT\")"
    );
    let first = archived(1, 0, 2, &row(0));
    assert_eq!(
        &first[..5],
        &[TYPED_ROW, first.len() as u8 - 2, 3, 0b101, 1],
        "n absent: its bit clear, no byte"
    );
    let bytes = [
        TYPED_HEADER.to_vec(),
        frame(&words),
        frame(&first),
        frame(&archived(1, 1, 2, &row(1))),
        frame(&archived(1, 300, 2, &row(2))),
    ]
    .concat();
    std::fs::write(dir.join(TYPED_ARCHIVE_FILE), bytes).unwrap();

    let read = read_closed_archive(&dir).unwrap();
    let m1 = &read.trades[&MountId::new("m1")];
    assert_eq!(m1.keys().copied().collect::<Vec<_>>(), vec![0, 1, 300]);
    assert_eq!((m1[&0].clone(), m1[&1].clone(), m1[&300].clone()), (row(0), row(1), row(2)));
    assert_eq!((read.torn, read.duplicates), (0, 0));
}

/// **A row naming an id no EARLIER dictionary frame defined is torn**: dropped, and the walk resynchronizes to the
/// next frame. A dead writer's batch cut inside its dictionary frame is torn too, and the next writer's frames, which
/// define the same id again, read.
#[test]
fn a_row_naming_an_undefined_id_is_torn_and_the_walk_goes_on() {
    let dir = tmp_dir("archive-typed-torn");
    let dead = frame(&dictionary(&[(SYMBOL, 3, "ETHUSDT")]));
    let bytes = [
        TYPED_HEADER.to_vec(),
        frame(&dictionary(&[(MOUNT, 1, "m1"), (SYMBOL, 2, "BTCUSDT")])),
        frame(&archived(1, 0, 2, &row(0))),
        // Torn 1: symbol id 3 is not defined yet (a later frame defines it: too late for this row).
        frame(&archived(1, 1, 3, &row(1))),
        // Torn 1 goes on: mount id 9 is defined by no frame at all.
        frame(&archived(9, 2, 2, &row(2))),
        frame(&archived(1, 3, 2, &row(3))),
        // Torn 2: the dead writer's batch, cut inside its dictionary frame.
        dead[..10].to_vec(),
        // The next writer defines id 3 again, then names it.
        frame(&dictionary(&[(SYMBOL, 3, "ETHUSDT")])),
        frame(&archived(1, 5, 3, &row(5))),
        // Torn 3: an id of another kind (2 is a Symbol) as the mount.
        frame(&archived(2, 6, 2, &row(6))),
        frame(&archived(1, 7, 3, &row(7))),
    ]
    .concat();
    std::fs::write(dir.join(TYPED_ARCHIVE_FILE), bytes).unwrap();

    let read = read_closed_archive(&dir).unwrap();
    let m1 = &read.trades[&MountId::new("m1")];
    assert_eq!(
        m1.keys().copied().collect::<Vec<_>>(),
        vec![0, 3, 5, 7],
        "only the torn rows are lost"
    );
    assert_eq!(m1[&5].symbol.as_str(), "ETHUSDT");
    assert_eq!((read.torn, read.duplicates), (3, 0));
    assert_eq!(read.trades.len(), 1, "no row reads under an undefined or wrong-kind mount");
}

/// **A dictionary frame whose ids do not continue the file's is refused whole**: none of its words is defined, so a
/// row naming one is torn too.
#[test]
fn a_dictionary_frame_out_of_order_defines_nothing() {
    let dir = tmp_dir("archive-typed-dense");
    let bytes = [
        TYPED_HEADER.to_vec(),
        frame(&dictionary(&[(MOUNT, 1, "m1"), (SYMBOL, 2, "BTCUSDT")])),
        // id 3 is fine, id 5 skips 4: the frame is refused, id 3 included.
        frame(&dictionary(&[(SYMBOL, 3, "ETHUSDT"), (SYMBOL, 5, "SOLUSDT")])),
        frame(&archived(1, 0, 3, &row(0))),
        frame(&archived(1, 1, 2, &row(1))),
    ]
    .concat();
    std::fs::write(dir.join(TYPED_ARCHIVE_FILE), bytes).unwrap();

    let read = read_closed_archive(&dir).unwrap();
    assert_eq!(read.trades[&MountId::new("m1")].keys().copied().collect::<Vec<_>>(), vec![1]);
    assert_eq!(read.torn, 1);
}

/// **The `.vja`, then the `.vjt`, by (mount, number), the last copy standing**: a number the typed file holds again
/// replaces the JSON file's copy, and inside the typed file the later copy wins too.
#[test]
fn the_json_file_then_the_typed_file_the_last_copy_wins() {
    let dir = tmp_dir("archive-both");
    plant_json(&dir, &[("m1", 0, row(0)), ("m1", 1, row(1)), ("m2", 0, row(9))]);

    let again = TradeClosedRow { exit_bar: 99, ..row(1) };
    let last = TradeClosedRow { exit_bar: 77, ..row(2) };
    let bytes = [
        TYPED_HEADER.to_vec(),
        frame(&dictionary(&[(MOUNT, 1, "m1"), (SYMBOL, 2, "BTCUSDT"), (MOUNT, 3, "m3")])),
        frame(&archived(1, 1, 2, &again)),
        frame(&archived(1, 2, 2, &row(2))),
        frame(&archived(1, 2, 2, &last)),
        frame(&archived(3, 0, 2, &row(4))),
    ]
    .concat();
    std::fs::write(dir.join(TYPED_ARCHIVE_FILE), bytes).unwrap();

    let read = read_closed_archive(&dir).unwrap();
    let m1 = &read.trades[&MountId::new("m1")];
    assert_eq!(m1.keys().copied().collect::<Vec<_>>(), vec![0, 1, 2]);
    assert_eq!(m1[&0], row(0), "the JSON file's row nobody wrote again");
    assert_eq!(m1[&1], again, "the typed copy wins over the JSON one");
    assert_eq!(m1[&2], last, "the later typed copy wins");
    assert_eq!(read.trades[&MountId::new("m2")][&0], row(9));
    assert_eq!(read.trades[&MountId::new("m3")][&0], row(4));
    assert_eq!((read.torn, read.duplicates), (0, 2));
}

/// **A typed file whose header this build does not read holds no row, and costs the JSON file nothing**: another
/// magic or a later archive format is skipped whole (one torn stretch); a file cut inside its header reads no row
/// (one torn stretch); an empty file or a bare header reads clean.
#[test]
fn a_bad_header_reads_no_typed_row_and_keeps_the_json_file() {
    let frames = [
        frame(&dictionary(&[(MOUNT, 1, "m1"), (SYMBOL, 2, "BTCUSDT")])),
        frame(&archived(1, 5, 2, &row(5))),
    ]
    .concat();
    let later_format = [&TYPED_HEADER[..4], &2u32.to_le_bytes()[..]].concat();
    let cases: [(&str, Vec<u8>, usize); 6] = [
        ("another magic", [b"VJL1\x01\x00\x00\x00".to_vec(), frames.clone()].concat(), 1),
        ("a later archive format", [later_format, frames.clone()].concat(), 1),
        ("a header of zeros", [vec![0u8; 8], frames.clone()].concat(), 1),
        ("cut inside the header", TYPED_HEADER[..3].to_vec(), 1),
        ("empty", Vec::new(), 0),
        ("a bare header", TYPED_HEADER.to_vec(), 0),
    ];
    for (what, typed, torn) in cases {
        let dir = tmp_dir("archive-header");
        plant_json(&dir, &[("m1", 0, row(0))]);
        std::fs::write(dir.join(TYPED_ARCHIVE_FILE), typed).unwrap();

        let read = read_closed_archive(&dir).unwrap();
        let m1 = &read.trades[&MountId::new("m1")];
        assert_eq!(m1.keys().copied().collect::<Vec<_>>(), vec![0], "{what}: the JSON row only");
        assert_eq!((read.torn, read.duplicates), (torn, 0), "{what}");
    }
}
