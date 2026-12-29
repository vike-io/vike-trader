//! `journal show`: the same record prints the same line from a named segment and a typed one, its filters, and a
//! read that changes no file.

use std::path::Path;
use vike_order_sessions::OrderSessions;

use vike_journal::{Journal, JournalSnapshotParts};

use super::*;

/// A named journal a real writer wrote (`Journal::open_named`, the msgpack of the builds before format 39): fills naming
/// symbols, order ids and an account, cancels, a `Snapshot`.
fn write_named(dir: &Path) {
    let config = vike_journal::JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
    let mut j = Journal::open_named(dir, config).expect("opens");
    j.share_order_sessions(vike_order_sessions::test_support::table());
    for n in 0..300u64 {
        let order = vike_order_sessions::test_support::key(&format!("deadbeef{n}"));
        let fill = vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::paper(order, 1),
            order_client_id: order,
            venue: vike_model::Venue::Bybit,
            symbol: if n.is_multiple_of(2) { "BTCUSDT.P" } else { "ETHUSDT.P" }.into(),
            side: if n.is_multiple_of(3) { 1 } else { -1 },
            last_qty: 0.01,
            last_price: 95_000.0,
            commission: 0.1,
            commission_asset: vike_model::Asset::from_word("USDT"),
            liquidity_side: vike_model::events::LiquiditySide::Maker,
            timestamp: 1_764_633_600_000 + n as i64,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        };
        let event = vike_execution::Ingest::Event(vike_model::events::Event::Fill(fill));
        j.append_command(1_764_633_600_000 + n as i64, &event).expect("appends");
        let cancel = vike_execution::Ingest::Command(vike_execution::Command::Order(
            vike_model::OrderIntent::Cancel(vike_order_sessions::test_support::key(&format!(
                "deadbeef{n}"
            ))),
        ));
        j.append_command(1_764_633_600_000 + n as i64, &cancel).expect("appends");
        if n == 200 {
            j.append_snap(
                1_764_633_600_200,
                &[],
                "deadbeef",
                201,
                0,
                JournalSnapshotParts::default(),
                9,
            )
            .expect("snaps");
        }
    }
    j.flush().expect("flushes");
}

fn args(from: Option<u64>, kind: Option<&str>, limit: Option<usize>) -> ShowArgs {
    ShowArgs { path: PathBuf::new(), from, kind: kind.map(str::to_owned), limit }
}

fn lines_of(dir: &Path, a: &ShowArgs) -> String {
    let mut out = Vec::new();
    show(&Journal::segment_paths(dir).expect("a directory"), a, &mut out, &mut Vec::new())
        .expect("reads");
    String::from_utf8(out).expect("UTF-8")
}

/// Every file of `dir` and its bytes.
fn files(dir: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("lists")
        .map(|e| {
            let e = e.expect("an entry");
            (e.file_name(), std::fs::read(e.path()).unwrap_or_default())
        })
        .collect();
    files.sort();
    files
}

/// THE OWNER'S PROOF: a typed segment (format 39) and the named one it was made from print the same lines.
#[test]
fn a_named_and_a_typed_segment_print_the_same_lines() {
    let named = tempfile::tempdir().expect("a scratch dir");
    let typed = tempfile::tempdir().expect("a scratch dir");
    write_named(named.path());
    let segments = Journal::segment_paths(named.path()).expect("segments");
    assert!(segments.len() > 1, "the journal spans segments");
    for path in &segments {
        let copy = typed.path().join(path.file_name().expect("a name"));
        std::fs::copy(path, &copy).expect("copies");
        vike_journal::retype_segment::<OrderSessions>(&copy).expect("retypes");
    }
    assert_ne!(files(named.path()), files(typed.path()), "the typed segments are other bytes");
    let all = args(None, None, None);
    let lines = lines_of(named.path(), &all);
    assert_eq!(lines, lines_of(typed.path(), &all), "the same record, the same line");
    assert_eq!(lines.lines().count(), 601, "every record, one line each");
    let first = lines.lines().next().expect("a line");
    assert!(first.starts_with("{\"seq\":0,\"kind\":\"Command\","), "{first}");
    for word in [
        "\"symbol\":\"BTCUSDT.P\"",
        "\"venue\":\"bybit\"",
        "\"order_client_id\":\"deadbeef0\"",
        "\"commission_asset\":\"USDT\"",
    ] {
        assert!(first.contains(word), "{word} in {first}");
    }
    assert!(lines.contains("\"kind\":\"Snapshot\""), "the Snapshot prints too");
}

#[test]
fn from_kind_and_limit_narrow_the_lines() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    write_named(dir.path());
    let from = lines_of(dir.path(), &args(Some(598), None, None));
    assert_eq!(from.lines().count(), 3, "seq 598, 599 and 600");
    assert!(from.starts_with("{\"seq\":598,"));
    let snapshots = lines_of(dir.path(), &args(None, Some("Snapshot"), None));
    assert_eq!(snapshots.lines().count(), 1);
    assert!(snapshots.starts_with("{\"seq\":402,\"kind\":\"Snapshot\","), "{snapshots}");
    assert_eq!(lines_of(dir.path(), &args(Some(10), Some("Command"), Some(4))).lines().count(), 4);
    assert_eq!(lines_of(dir.path(), &args(None, Some("NoSuchKind"), None)), "");
}

/// It only reads: no file of the directory changes, none is added (no lock), none moves.
#[test]
fn show_changes_no_file() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    write_named(dir.path());
    let before = files(dir.path());
    lines_of(dir.path(), &args(None, None, None));
    assert_eq!(files(dir.path()), before);
}

/// **A segment of more refusals than the text table holds prints every one's words**: a refusal's error params are
/// handles into this process's bounded text table, so a line printed after the rest of its segment was decoded
/// (`TEXT_SLOTS` + 1 distinct texts, the table emptied of them first) would say `<evicted>`; each is printed as it is
/// decoded.
#[test]
fn a_segment_of_more_refusals_than_the_text_table_holds_prints_every_ones_words() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue, TEXT_SLOTS, TextId};
    let dir = tempfile::tempdir().expect("a scratch dir");
    let config = vike_journal::JournalFileConfig { segment_bytes: 16 << 20, flush_every: 256 };
    let mut j = Journal::open(dir.path(), config).expect("opens");
    j.share_order_sessions(vike_order_sessions::test_support::table());
    let total = TEXT_SLOTS + 1;
    for n in 0..total {
        let words = format!("the venue said no {n}");
        let refusal = vike_model::events::OrderRejected {
            order_client_id: vike_order_sessions::test_support::key(&format!("deadbeef{n}")),
            timestamp: n as i64,
            cause: None,
            error: Some(vike_errors::NestedError::new(ErrorCode::of(
                ErrorId(1),
                [ParamValue::text(&words)],
            ))),
        };
        let event =
            vike_execution::Ingest::Event(vike_model::events::Event::OrderRejected(refusal));
        j.append_command(n as i64, &event).expect("appends");
    }
    j.flush().expect("flushes");
    drop(j);
    for n in 0..TEXT_SLOTS * 2 + 1 {
        let _ = TextId::new(&format!("a newer text {n}"));
    }
    assert_eq!(Journal::segment_paths(dir.path()).expect("segments").len(), 1, "one segment");
    let lines = lines_of(dir.path(), &args(None, None, None));
    assert!(!lines.contains("<evicted>"), "no refusal lost its words");
    assert_eq!(lines.lines().count(), total, "every record, one line each");
    for (n, line) in lines.lines().enumerate() {
        assert!(line.contains(&format!("\"the venue said no {n}\"")), "{line}");
    }
}

/// A damaged frame stops that segment's lines and is said on stderr; the lines before it stand.
#[test]
fn a_damaged_frame_is_said_and_the_lines_before_it_stand() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    write_named(dir.path());
    let first = Journal::segment_paths(dir.path()).expect("segments").remove(0);
    let mut bytes = std::fs::read(&first).expect("reads");
    bytes[16 + 8] ^= 0xff; // the first frame's payload: its check no longer holds
    std::fs::write(&first, &bytes).expect("writes");
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    show(std::slice::from_ref(&first), &args(None, None, None), &mut out, &mut notes)
        .expect("reads");
    assert!(out.is_empty());
    let notes = String::from_utf8(notes).expect("UTF-8");
    assert!(notes.contains("check_mismatch") && notes.contains("0 record(s)"), "{notes}");
}
