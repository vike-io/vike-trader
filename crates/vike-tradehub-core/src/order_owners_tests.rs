//! The order-owner log's unit tests: the fold, the compaction, the writer thread and the ledger rows. Moved whole
//! with the file's code from vike-core (2026-12-28); the typed records' lines are `a_typed_record_writes_the_line_its_words_wrote`'s.

use super::*;
use vike_order_sessions::test_support::{face, key};

/// A scratch directory owned by the test that made it, removed when it drops (vike-core's `Scratch`, whose two doors
/// these tests used there).
struct Scratch {
    _root: tempfile::TempDir,
    path: PathBuf,
}

impl Scratch {
    /// A path inside a fresh temporary root that does NOT exist yet.
    fn reserved(tag: &str) -> Self {
        let root = Self::root(tag);
        let path = root.path().join("j");
        Scratch { _root: root, path }
    }

    /// A directory that already exists.
    fn created(tag: &str) -> Self {
        let root = Self::root(tag);
        let path = root.path().to_path_buf();
        Scratch { _root: root, path }
    }

    fn root(tag: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("vthc-{tag}-")).tempdir().expect("a scratch root")
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

/// An `own` line with no facts, the shape every line had before the four optional fields.
fn own(order_client_id: &str, mount_id: &str, ts: i64) -> OrderOwnerLine {
    OrderOwnerLine::Own {
        order_client_id: order_client_id.into(),
        mount_id: mount_id.into(),
        ts,
        venue: None,
        symbol: None,
        account: None,
        tag: None,
        order_type: None,
        price: None,
        trigger_price: None,
        reduce_only: false,
        time_in_force: None,
        gtd_expiry: None,
        qty: None,
        venue_id: None,
        oid: None,
    }
}

/// An `own` line carrying everything the core records at a labelled mint.
fn own_tagged(
    order_client_id: &str,
    mount_id: &str,
    ts: i64,
    account: Option<&str>,
) -> OrderOwnerLine {
    OrderOwnerLine::Own {
        order_client_id: order_client_id.into(),
        mount_id: mount_id.into(),
        ts,
        venue: Some("binance".into()),
        symbol: Some("BTCUSDT".into()),
        account: account.map(str::to_string),
        tag: Some("bid".into()),
        order_type: None,
        price: None,
        trigger_price: None,
        reduce_only: false,
        time_in_force: None,
        gtd_expiry: None,
        qty: None,
        venue_id: None,
        oid: None,
    }
}

/// `(order client id, mount_id)` of every loaded order, the pre-facts shape of [`OrderOwnerLoad::order_client_ids`].
fn pairs(l: &OrderOwnerLoad) -> Vec<(String, String)> {
    l.order_client_ids
        .iter()
        .map(|(_, o)| (o.order_client_id.as_str().to_string(), o.mount_id.name().to_string()))
        .collect()
}

fn ledger(
    mount_id: &str,
    size: f64,
    avg_px: f64,
    realized: f64,
    commissions: f64,
) -> OrderOwnerLine {
    OrderOwnerLine::Ledger {
        mount_id: mount_id.into(),
        size,
        avg_px,
        realized_pnl: realized,
        commissions_paid: commissions,
        ts: 1_000,
        venue: None,
        symbol: None,
        account: None,
        own_venue: None,
        own_account: None,
        own_symbol: None,
        parked: false,
    }
}

fn lines_of(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path).unwrap().lines().map(str::to_string).collect()
}

/// Every temporary file a compaction could have left beside `path` (`write_atomic` names them
/// `<file name>.<pid>.<n>.tmp`).
fn temporary_files_beside(path: &Path) -> Vec<String> {
    std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect()
}

/// Write `records` through a started log, then drop it (drain, flush, join).
fn write_through(path: &Path, records: Vec<OrderOwnerLine>) {
    let mut log = OrderOwnerLog::open(path);
    log.start(1_000, &face());
    assert!(log.tx.is_some(), "a fresh file persists");
    for r in records {
        log.record_line(r);
    }
}

fn reload(path: &Path, now_ms: i64) -> OrderOwnerLoad {
    OrderOwnerLog::open(path).start(now_ms, &face())
}

/// Awkward floats come back BIT-identical: `-0.0` (whose sign a decimal printer can lose),
/// `1e-300` (a subnormal-adjacent exponent) and `0.1 + 0.2` (the shortest-repr classic).
#[test]
fn ledgers_round_trip_bit_exact() {
    let dir = Scratch::reserved("vco-owners-f64");
    let path = dir.join(ORDER_OWNERS_FILE);
    write_through(
        &path,
        vec![own("c1", "m_a", 1_000), ledger("m_a", -0.0, 1e-300, 0.1 + 0.2, -1.5e10)],
    );
    let loaded = reload(&path, 1_000);
    assert_eq!(pairs(&loaded), vec![("c1".to_string(), "m_a".to_string())]);
    let (id, a) = &loaded.ledgers[0];
    assert_eq!(id.name(), "m_a");
    assert_eq!(a.size.to_bits(), (-0.0_f64).to_bits(), "the sign of zero survives");
    assert_eq!(a.average_price.to_bits(), 1e-300_f64.to_bits());
    assert_eq!(a.realized_pnl.to_bits(), (0.1_f64 + 0.2).to_bits());
    assert_eq!(a.commissions_paid.to_bits(), (-1.5e10_f64).to_bits());
}

/// A `ledger` line a build from before the rename of 2026-12-23 wrote spells its commission `fees_paid`: a restart
/// keeps the mount's whole row, the commission included (the next compaction writes it in today's key).
#[test]
fn a_ledger_line_from_before_the_commission_rename_keeps_its_row() {
    let dir = Scratch::created("vco-owners-old-key");
    let path = dir.join(ORDER_OWNERS_FILE);
    std::fs::write(
        &path,
        "{\"kind\":\"ledger\",\"mount_id\":\"m_a\",\"size\":2.0,\"avg_px\":100.0,\"realized_pnl\":-1.5,\
         \"fees_paid\":0.25,\"ts\":1000}\n",
    )
    .unwrap();
    let loaded = reload(&path, 1_000);
    let (id, a) = &loaded.ledgers[0];
    assert_eq!((id.name(), a.size, a.average_price), ("m_a", 2.0, 100.0));
    assert_eq!((a.realized_pnl, a.commissions_paid), (-1.5, 0.25));
    assert_eq!(loaded, reload(&path, 1_000), "a second boot reads the same row");
}

/// The fold: a later `own` re-points, `forget` removes, `unmount` removes the mount's order client ids
/// AND its ledger, and the last ledger of a mount wins.
#[test]
fn records_fold_in_file_order() {
    let dir = Scratch::reserved("vco-owners-fold");
    let path = dir.join(ORDER_OWNERS_FILE);
    write_through(
        &path,
        vec![
            own("c1", "m_a", 1),
            own("c2", "m_a", 2),
            own("c3", "m_b", 3),
            ledger("m_a", 1.0, 100.0, 0.0, 0.0),
            ledger("m_a", 2.0, 101.0, 0.0, 0.0),
            ledger("m_b", 5.0, 9.0, 0.0, 0.0),
            OrderOwnerLine::Forget { order_client_id: "c1".into() },
            OrderOwnerLine::Unmount { mount_id: "m_b".into() },
        ],
    );
    let loaded = reload(&path, 1_000);
    assert_eq!(pairs(&loaded), vec![("c2".to_string(), "m_a".to_string())]);
    assert_eq!(loaded.ledgers.len(), 1, "the unmounted ledger is gone");
    assert_eq!(loaded.ledgers[0].0.name(), "m_a");
    assert_eq!(loaded.ledgers[0].1.size, 2.0, "the last ledger wins");
}

/// A mount with legs: a keyed line is ONE row and leaves the others, a keyless one is the own row and
/// leaves the legs, in either order, through a compaction too. The own row's line is the line it always
/// was, byte for byte; a line of a build from before the key reads as the own row.
#[test]
fn a_keyed_ledger_line_is_one_row_and_the_own_row_writes_the_old_bytes() {
    let dir = Scratch::reserved("vco-owners-rows");
    let path = dir.join(ORDER_OWNERS_FILE);
    let leg = |size: f64, venue: &str, symbol: &str| OrderOwnerLine::Ledger {
        mount_id: "m_a".into(),
        size,
        avg_px: 3_000.0,
        realized_pnl: -7.0,
        commissions_paid: 0.5,
        ts: 1_000,
        venue: Some(venue.into()),
        symbol: Some(symbol.into()),
        account: None,
        own_venue: None,
        own_account: None,
        own_symbol: None,
        parked: false,
    };
    write_through(
        &path,
        vec![
            ledger("m_a", 1.0, 60_000.0, 0.0, 0.0),
            leg(-15.0, "sim", "ETHUSDT"),
            ledger("m_a", 2.0, 60_000.0, 0.0, 0.0),
            leg(-14.0, "sim", "ETHUSDT"),
            leg(3.0, "okx", "ETHUSDT"),
        ],
    );
    let expect = |l: &OrderOwnerLoad| {
        let (id, a) = &l.ledgers[0];
        assert_eq!((id.name(), a.size, a.legs.len()), ("m_a", 2.0, 2), "{l:?}");
        assert_eq!(
            a.legs[0].key,
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT")
        );
        assert_eq!(a.legs[0].attr.size, -14.0, "the last line of the row wins");
        assert_eq!(a.legs[0].attr.realized_pnl, -7.0);
        assert_eq!((a.legs[1].key.venue.word(), a.legs[1].attr.size), ("okx", 3.0));
        assert_eq!(a.realized_net(), -7.0 - 0.5 - 7.0 - 0.5, "money adds over the rows");
    };
    let loaded = reload(&path, 1_000);
    expect(&loaded);

    // A compaction (a garbage line forces one) writes one line per row, and the same ledger back.
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    expect(&reload(&path, 1_000));
    let lines = lines_of(&path);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(!lines[2].contains("venue"), "the own row is last and carries no key: {lines:?}");

    let old = r#"{"kind":"ledger","mount_id":"m_b","size":1.0,"avg_px":2.0,"realized_pnl":3.0,"commissions_paid":4.0,"ts":1000}"#;
    let own = ledger("m_b", 1.0, 2.0, 3.0, 4.0);
    let mut bytes = Vec::new();
    encode(&mut bytes, &own);
    assert_eq!(String::from_utf8(bytes).unwrap().trim_end(), old, "the own row's bytes");
    assert_eq!(serde_json::from_str::<OrderOwnerLine>(old).unwrap(), own, "an old line is the own");
}

/// Two ACCOUNTS of one venue on one symbol are two rows (decision 0293): a row keyed by another account
/// reads back under that account, apart from the venue's row of the same symbol, through a compaction too.
#[test]
fn two_accounts_of_one_venue_on_one_symbol_are_two_ledger_rows() {
    let dir = Scratch::reserved("vco-owners-accounts");
    let path = dir.join(ORDER_OWNERS_FILE);
    let leg = |size: f64, account: Option<&str>| OrderOwnerLine::Ledger {
        mount_id: "m_a".into(),
        size,
        avg_px: 100.0,
        realized_pnl: 0.0,
        commissions_paid: 0.0,
        ts: 1_000,
        venue: Some("bybit".into()),
        symbol: Some("ETHUSDT.P".into()),
        account: account.map(Into::into),
        own_venue: None,
        own_account: None,
        own_symbol: None,
        parked: false,
    };
    write_through(
        &path,
        vec![leg(2.0, None), leg(-5.0, Some("LIVE")), ledger("m_a", 1.0, 60_000.0, 0.0, 0.0)],
    );
    let expect = |l: &OrderOwnerLoad| {
        let (_, a) = &l.ledgers[0];
        let rows: Vec<(Option<String>, f64)> = a
            .legs
            .iter()
            .map(|r| (r.account.as_ref().map(ToString::to_string), r.attr.size))
            .collect();
        assert_eq!(rows, [(None, 2.0), (Some("LIVE".to_string()), -5.0)], "{l:?}");
    };
    expect(&reload(&path, 1_000));
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    expect(&reload(&path, 1_000));
    assert!(
        lines_of(&path).iter().any(|l| l.contains("\"account\":\"LIVE\"")),
        "the compaction writes the account"
    );
}

/// A crash mid-write leaves a torn last line. It is skipped, the file is compacted (so the
/// torn bytes are gone), and the next record starts on a line of its own.
#[test]
fn a_torn_last_line_is_skipped_and_the_next_record_is_whole() {
    let dir = Scratch::created("vco-owners-torn");
    let path = dir.join(ORDER_OWNERS_FILE);
    std::fs::write(
        &path,
        "{\"kind\":\"own\",\"order_client_id\":\"c1\",\"mount_id\":\"m_a\",\"ts\":1}\n\
             {\"kind\":\"own\",\"order_client_id\":\"c2\",\"mount_id\":\"m_a\",\"ts\":2}\n\
             {\"kind\":\"own\",\"order_client_id\":\"c3\",\"mo",
    )
    .unwrap();
    let mut log = OrderOwnerLog::open(&path);
    let loaded = log.start(1_000, &face());
    assert_eq!(
        loaded.order_client_ids.len(),
        2,
        "the two whole lines load, the torn one is skipped"
    );
    assert!(log.tx.is_some());
    log.record_line(own("c4", "m_b", 4));
    drop(log);
    for l in lines_of(&path) {
        serde_json::from_str::<OrderOwnerLine>(&l).expect("every line on disk parses");
    }
    assert_eq!(reload(&path, 1_000).order_client_ids.len(), 3);
}

/// A non-empty file in which NOTHING parses is not ours: no persistence, the bytes untouched
/// (before and after a record and a drop), and the caller carries on with an empty load.
#[test]
fn a_garbage_only_file_is_left_byte_identical_and_persistence_is_off() {
    let dir = Scratch::created("vco-owners-garbage");
    let path = dir.join(ORDER_OWNERS_FILE);
    let garbage = b"PK\x03\x04 not a jsonl file\nsecond line\n".to_vec();
    std::fs::write(&path, &garbage).unwrap();
    let mut log = OrderOwnerLog::open(&path);
    assert_eq!(log.start(1_000, &face()), OrderOwnerLoad::default());
    assert!(log.tx.is_none(), "persistence is off");
    log.record_line(own("c1", "m_a", 1));
    assert_eq!(log.unpersisted, 1, "the record is a counted no-op");
    drop(log);
    assert_eq!(std::fs::read(&path).unwrap(), garbage, "bytes UNCHANGED");
    assert_eq!(temporary_files_beside(&path), Vec::<String>::new(), "no compaction was attempted");
}

/// A path that exists and cannot be read (a DIRECTORY here) is an ERROR, logged, and the core
/// runs without persistence; nothing at the path is touched.
#[test]
fn an_unreadable_path_is_an_error_and_persistence_is_off() {
    let dir = Scratch::created("vco-owners-unreadable");
    let path = dir.join(ORDER_OWNERS_FILE);
    std::fs::create_dir_all(&path).unwrap();
    let mut log = OrderOwnerLog::open(&path);
    let (loaded, events) = vike_log::capture::captured(|| log.start(1_000, &face()));
    assert_eq!(loaded, OrderOwnerLoad::default());
    assert!(log.tx.is_none(), "persistence is off");
    log.record_line(own("c1", "m_a", 1));
    assert_eq!(log.unpersisted, 1);
    drop(log);
    assert!(path.is_dir(), "the directory is still there, untouched");
    assert!(
        events.iter().any(|e| e.level == tracing::Level::ERROR
            && e.target == "vike_core::order_owners"
            && e.message.contains("cannot be read")),
        "the refusal is logged as an error, under the target it always had: {events:?}"
    );
}

/// Ownership older than 30 days is dropped at load; past the cap the OLDEST go first; a ledger
/// has no time-to-live.
#[test]
fn time_to_live_and_cap() {
    let dir = Scratch::reserved("vco-owners-ttl");
    let path = dir.join(ORDER_OWNERS_FILE);
    let now = 100 * TTL_MS;
    let mut recs = vec![
        own("old", "m_a", now - TTL_MS - 1),
        own("edge", "m_a", now - TTL_MS),
        OrderOwnerLine::Ledger {
            mount_id: "m_a".into(),
            size: 1.0,
            avg_px: 100.0,
            realized_pnl: 0.0,
            commissions_paid: 0.0,
            ts: 0,
            venue: None,
            symbol: None,
            account: None,
            own_venue: None,
            own_account: None,
            own_symbol: None,
            parked: false,
        },
    ];
    for i in 0..OWNER_CAP as i64 {
        recs.push(own(&format!("n{i}"), "m_a", now - 1_000 + i));
    }
    write_through(&path, recs);
    let loaded = reload(&path, now);
    assert_eq!(loaded.order_client_ids.len(), OWNER_CAP, "the cap holds");
    let kept: std::collections::HashSet<&str> =
        loaded.order_client_ids.iter().map(|(_, o)| o.order_client_id.as_str()).collect();
    assert!(!kept.contains("old"), "older than the time-to-live: dropped");
    assert!(!kept.contains("edge"), "the oldest past the cap is evicted first");
    assert!(kept.contains("n0") && kept.contains(&*format!("n{}", OWNER_CAP - 1)));
    assert_eq!(loaded.ledgers.len(), 1, "a month-old ledger is still a position");
}

/// A file far longer than its live state is compacted at load: the folded state survives
/// exactly, the file is never missing, and no temporary file is left behind.
#[test]
fn compaction_at_load_keeps_the_folded_state() {
    let dir = Scratch::reserved("vco-owners-compact");
    let path = dir.join(ORDER_OWNERS_FILE);
    let mut recs = Vec::new();
    for i in 0..COMPACT_MIN_LINES {
        recs.push(own(&format!("gone{i}"), "m_a", i as i64));
        recs.push(OrderOwnerLine::Forget { order_client_id: format!("gone{i}").into() });
    }
    recs.push(own("live", "m_b", 7));
    recs.push(ledger("m_b", 3.0, 50.0, 1.0, 0.25));
    // Through the WRITER: crossing the threshold compacts there too.
    write_through(&path, recs.clone());
    assert!(lines_of(&path).len() <= COMPACT_MIN_LINES, "the writer compacted");
    // Now the same history laid down raw, compacted by the boot.
    let mut raw = Vec::new();
    for r in &recs {
        encode(&mut raw, r);
    }
    std::fs::write(&path, &raw).unwrap();
    let before = reload(&path, 1_000);
    assert_eq!(lines_of(&path).len(), 2, "rewritten to the two live entries");
    assert_eq!(before, reload(&path, 1_000), "the folded state is unchanged by compaction");
    assert_eq!(pairs(&before), vec![("live".to_string(), "m_b".to_string())]);
    assert_eq!(
        temporary_files_beside(&path),
        Vec::<String>::new(),
        "the temporary file was renamed away"
    );
}

/// A missing file (and a missing directory) is the first boot: both are created.
#[test]
fn a_missing_file_is_created() {
    let dir = Scratch::reserved("vco-owners-missing");
    let path = dir.join("strategy-state").join(ORDER_OWNERS_FILE);
    let mut log = OrderOwnerLog::open(&path);
    assert_eq!(log.start(1_000, &face()), OrderOwnerLoad::default());
    assert!(log.tx.is_some());
    assert!(path.is_file(), "created at start");
}

/// A line written before the four optional fields existed still parses: it loads as an owner
/// with every fact `None` (ownership restores, nothing else), and a record with no facts is
/// written back without them, byte for byte the old shape.
#[test]
fn an_old_own_line_parses_with_no_facts_and_is_written_back_without_them() {
    let old = r#"{"kind":"own","order_client_id":"c1","mount_id":"m_a","ts":5}"#;
    let rec: OrderOwnerLine = serde_json::from_str(old).expect("an old line parses");
    assert_eq!(rec, own("c1", "m_a", 5));
    let mut buffer = Vec::new();
    encode(&mut buffer, &rec);
    assert_eq!(String::from_utf8(buffer).unwrap().trim_end(), old, "no `null` fields appear");

    let dir = Scratch::created("vco-owners-old-line");
    let path = dir.join(ORDER_OWNERS_FILE);
    std::fs::write(&path, format!("{old}\n")).unwrap();
    let loaded = reload(&path, 1_000);
    assert_eq!(
        loaded.order_client_ids,
        vec![(
            key("c1"),
            OrderOwnerEntry {
                order_client_id: "c1".into(),
                mount_id: MountId::new("m_a"),
                ..OrderOwnerEntry::default()
            }
        )]
    );
}

/// The four facts survive the file (write, drop, load) and BOTH compactions (the writer's,
/// crossing the threshold, and the boot's over a raw history), for a labelled and an
/// unlabelled order alike.
#[test]
fn the_facts_round_trip_through_the_file_and_both_compactions() {
    let dir = Scratch::reserved("vco-owners-facts");
    let path = dir.join(ORDER_OWNERS_FILE);
    let mut recs = Vec::new();
    for i in 0..COMPACT_MIN_LINES {
        recs.push(own(&format!("gone{i}"), "m_a", i as i64));
        recs.push(OrderOwnerLine::Forget { order_client_id: format!("gone{i}").into() });
    }
    recs.push(own_tagged("lab", "m_b", 7, Some("ALT")));
    recs.push(own_tagged("dflt", "m_b", 8, None));
    let expect = |l: &OrderOwnerLoad| {
        assert_eq!(l.order_client_ids.len(), 2, "{l:?}");
        assert_eq!(l.order_client_ids[0].1.order_client_id, "lab");
        assert_eq!(l.order_client_ids[0].1.venue, Some(Venue::Binance));
        assert_eq!(l.order_client_ids[0].1.symbol, Some(Symbol::new("BTCUSDT")));
        assert_eq!(l.order_client_ids[0].1.account.and_then(|a| a.text()), Some("ALT"));
        assert_eq!(l.order_client_ids[0].1.tag.as_deref(), Some("bid"));
        assert_eq!(l.order_client_ids[1].1.order_client_id, "dflt");
        assert_eq!(l.order_client_ids[1].1.account, None, "an unlabelled order stays unlabelled");
        assert_eq!(l.order_client_ids[1].1.tag.as_deref(), Some("bid"));
    };
    // Through the WRITER (it compacts on crossing the threshold) and a drop.
    write_through(&path, recs.clone());
    assert!(lines_of(&path).len() <= COMPACT_MIN_LINES, "the writer compacted");
    expect(&reload(&path, 1_000));
    // The same history laid down raw, compacted by the boot, and what it wrote reloads equal.
    let mut raw = Vec::new();
    for r in &recs {
        encode(&mut raw, r);
    }
    std::fs::write(&path, &raw).unwrap();
    let first = reload(&path, 1_000);
    expect(&first);
    assert_eq!(lines_of(&path).len(), 2, "rewritten to the two live entries");
    assert_eq!(first, reload(&path, 1_000), "compaction changed nothing");
}

/// **The terms a venue report lacks ride the `own` line** (the audit's G6 interim): the kind, the
/// limit and trigger prices, the reduce-only flag and the quantity survive write, drop, load and the boot
/// compaction; a line written before them parses with the defaults; and a default is not
/// written, so a plain limit costs no extra bytes. An early shape's `held` key (nothing ever
/// read it) still loads, is ignored, and a compaction drops it.
#[test]
fn the_terms_of_a_stop_round_trip_through_the_file_and_a_default_writes_nothing() {
    let stop = OrderOwnerLine::Own {
        order_client_id: "stop-1".into(),
        mount_id: "m_a".into(),
        ts: 5,
        venue: Some("binance".into()),
        symbol: Some("BTCUSDT".into()),
        account: None,
        tag: None,
        order_type: Some(vike_model::OrderType::StopLimit),
        price: Some(89.5),
        trigger_price: Some(90.25),
        reduce_only: true,
        time_in_force: None,
        gtd_expiry: None,
        qty: Some(0.75),
        venue_id: None,
        oid: None,
    };
    let dir = Scratch::reserved("vco-owners-terms");
    let path = dir.join(ORDER_OWNERS_FILE);
    write_through(&path, vec![stop.clone(), own("plain", "m_a", 6)]);
    let line = lines_of(&path).remove(0);
    assert!(
        line.contains(r#""order_type":"stop_limit""#)
            && line.contains(r#""trigger_price":90.25"#)
            && line.contains(r#""reduce_only":true"#)
            && line.contains(r#""qty":0.75"#)
            && !line.contains("held"),
        "the terms are on the line: {line}"
    );
    assert_eq!(
        lines_of(&path)[1],
        r#"{"kind":"own","order_client_id":"plain","mount_id":"m_a","ts":6}"#
    );

    let loaded = reload(&path, 1_000);
    let (_, o) = &loaded.order_client_ids[0];
    assert_eq!(o.order_type, Some(vike_model::OrderType::StopLimit));
    assert_eq!((o.price, o.trigger_price), (Some(89.5), Some(90.25)));
    assert!(o.reduce_only);
    assert_eq!(o.remaining, Some(0.75), "what is left of it");
    // a compaction (a skipped garbage line forces one) writes the terms back out
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    assert_eq!(reload(&path, 1_000), loaded, "the boot compaction keeps the terms");
    assert_eq!(reload(&path, 1_000), loaded, "and so does the file it wrote");

    // an old line that still carries the dropped `held` key loads, and the compaction drops it
    let old = r#"{"kind":"own","order_client_id":"old-line","mount_id":"m_a","ts":7,"reduce_only":true,"held":true}"#;
    std::fs::write(&path, format!("{old}\n")).unwrap();
    let loaded = reload(&path, 1_000);
    assert_eq!(loaded.order_client_ids.len(), 1, "the line with the retired key still loads");
    assert!(loaded.order_client_ids[0].1.reduce_only, "and keeps what it does carry");
    std::fs::write(&path, format!("{old}\n{{not json\n")).unwrap();
    let _ = reload(&path, 1_000); // the skipped garbage line forces the compaction
    assert!(!lines_of(&path)[0].contains("held"), "the compaction dropped the retired key");
}

/// **An order's id rides its line, and a mount's ids never go back** (decision 0313): `oid` survives write, load
/// and the boot compaction, an absent one is not written, and a line without it (or with the retired `untagged`
/// key) loads `None`. The mount's floor is the highest id any of its lines named, a FORGOTTEN line's included, and
/// a compaction writes it as a `floor` line, so the next boot still resumes above it.
#[test]
fn an_orders_id_rides_its_line_and_a_compaction_keeps_the_mounts_floor() {
    let id = |n| vike_model::OrderStrategyId::new(n).expect("an id is above zero");
    let with_oid = |order_client_id: &str, n| {
        let mut placed = own(order_client_id, "m_a", 5);
        if let OrderOwnerLine::Own { oid, .. } = &mut placed {
            *oid = Some(id(n));
        }
        placed
    };
    let dir = Scratch::reserved("vco-owners-oid");
    let path = dir.join(ORDER_OWNERS_FILE);
    write_through(
        &path,
        vec![
            with_oid("o-41", 41),
            with_oid("o-7", 7),
            own("plain", "m_a", 6),
            OrderOwnerLine::Forget { order_client_id: "o-41".into() },
        ],
    );
    assert!(lines_of(&path)[0].contains(r#""oid":41"#), "{:?}", lines_of(&path));
    assert!(!lines_of(&path)[2].contains("oid"), "{:?}", lines_of(&path));
    let loaded = reload(&path, 1_000);
    let oids: Vec<_> = loaded.order_client_ids.iter().map(|(_, o)| o.oid).collect();
    assert_eq!(oids, [Some(id(7)), None], "the forgotten line is gone");
    assert_eq!(loaded.floors, [(MountId::new("m_a"), id(41))], "its id is not");
    // a compaction (a skipped garbage line forces one) writes the floor as its own line
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    assert_eq!(reload(&path, 1_000), loaded, "the boot compaction keeps the ids and the floor");
    assert_eq!(lines_of(&path)[0], r#"{"kind":"floor","mount_id":"m_a","oid":41}"#);
    assert_eq!(reload(&path, 1_000), loaded, "and so does the file it wrote");
    // a line written with the retired `untagged` key still loads, with no id
    let old =
        r#"{"kind":"own","order_client_id":"old-line","mount_id":"m_b","ts":7,"untagged":true}"#;
    std::fs::write(&path, format!("{old}\n")).unwrap();
    let loaded = reload(&path, 1_000);
    assert_eq!(loaded.order_client_ids.len(), 1, "the line with the retired key still loads");
    assert_eq!(loaded.order_client_ids[0].1.oid, None);
}

/// **The acknowledged venue id rides the line** (the audit's G2): the `venue_id` record adds it
/// to a live entry, a compaction folds it into the entry's own `own` line, and a record for a
/// order client id the file does not hold (never minted, or already forgotten) is ignored and never
/// resurrects an owner.
#[test]
fn a_venue_id_record_joins_its_live_entry_and_survives_compaction() {
    let dir = Scratch::reserved("vco-owners-venue-id");
    let path = dir.join(ORDER_OWNERS_FILE);
    let venue_id = |order_client_id: &str, id: &str| OrderOwnerLine::VenueId {
        order_client_id: order_client_id.into(),
        venue_id: id.into(),
    };
    write_through(
        &path,
        vec![
            own("c1", "m_a", 5),
            own("c2", "m_a", 6),
            venue_id("c1", "7001"),
            venue_id("never-minted", "9999"),
            OrderOwnerLine::Forget { order_client_id: "c2".into() },
            venue_id("c2", "7002"),
        ],
    );
    let loaded = reload(&path, 1_000);
    assert_eq!(pairs(&loaded), vec![("c1".to_string(), "m_a".to_string())]);
    assert_eq!(loaded.order_client_ids[0].1.venue_order_id, Some("7001".into()));

    // the boot compaction (a garbage line forces one) writes ONE line per live entry, the id on it
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    assert_eq!(reload(&path, 1_000), loaded);
    let lines = lines_of(&path);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(r#""venue_id":"7001""#), "{}", lines[0]);
    assert_eq!(reload(&path, 1_000), loaded, "and the compacted file reads the same");
}

/// [`a_typed_venue_id_writes_the_owner_line_its_text_wrote`]'s lines, as the build whose venue id was TEXT wrote them.
const VENUE_ID_LINES: &[(&str, &str)] = &[
    (
        "own",
        r#"{"kind":"own","order_client_id":"c1","mount_id":"m_a","ts":5,"venue_id":"2100000000123456789"}"#,
    ),
    (
        "own, long id",
        r#"{"kind":"own","order_client_id":"c1","mount_id":"m_a","ts":5,"venue_id":"8f14e45f-ceea-467f-a9d8-1c2b3a4d5e6f"}"#,
    ),
    ("venue_id", r#"{"kind":"venue_id","order_client_id":"c1","venue_id":"2100000000123456789"}"#),
    (
        "venue_id, long id",
        r#"{"kind":"venue_id","order_client_id":"c1","venue_id":"8f14e45f-ceea-467f-a9d8-1c2b3a4d5e6f"}"#,
    ),
];

/// **A typed venue id writes the owner line its text wrote** (ORD-9 step 2): an `own` line carrying its venue id and
/// a `venue_id` line, an id short enough to sit inline and one past 24 bytes, write the bytes the file held when the
/// field was a `String`, and each line reads back as the record that wrote it.
#[test]
fn a_typed_venue_id_writes_the_owner_line_its_text_wrote() {
    let (short, long) = ("2100000000123456789", "8f14e45f-ceea-467f-a9d8-1c2b3a4d5e6f");
    let own_with = |id: &str| {
        let mut line = own("c1", "m_a", 5);
        if let OrderOwnerLine::Own { venue_id, .. } = &mut line {
            *venue_id = Some(id.into());
        }
        line
    };
    let venue_id =
        |id: &str| OrderOwnerLine::VenueId { order_client_id: "c1".into(), venue_id: id.into() };
    let now: Vec<String> = [
        ("own", own_with(short)),
        ("own, long id", own_with(long)),
        ("venue_id", venue_id(short)),
        ("venue_id, long id", venue_id(long)),
    ]
    .iter()
    .map(|(label, record)| {
        let mut bytes = Vec::new();
        encode(&mut bytes, record);
        let line = String::from_utf8(bytes).expect("JSON").trim_end().to_string();
        let read: OrderOwnerLine = serde_json::from_str(&line).expect("reads back");
        assert_eq!(&read, record, "{label}: {line}");
        format!("    ({label:?}, {line:?}),")
    })
    .collect();
    let pinned: Vec<String> =
        VENUE_ID_LINES.iter().map(|(label, line)| format!("    ({label:?}, {line:?}),")).collect();
    assert!(
        now == pinned,
        "an owner line's venue id bytes moved; they are now:\n{}",
        now.join("\n")
    );
}

/// **A compaction writes the floors and the ledgers in their mount ids' TEXT order**, the order the file has
/// always written them in, whatever order the ids were interned in: `z` is interned first here, so the ids' numbers
/// run against their names, and the lines still come out `a` before `z`.
#[test]
fn a_compaction_writes_floors_and_ledgers_by_the_mount_ids_text() {
    let (z, a) = (MountId::new("order-pin-z"), MountId::new("order-pin-a"));
    assert!(z < a, "premise: the ids' numbers run against their names");
    let id = |n| vike_model::OrderStrategyId::new(n).expect("an id is above zero");
    let placed = |order_client_id: &str, mount_id: &str, n| {
        let mut line = own(order_client_id, mount_id, 5);
        if let OrderOwnerLine::Own { oid, .. } = &mut line {
            *oid = Some(id(n));
        }
        line
    };
    let dir = Scratch::reserved("vco-owners-text-order");
    let path = dir.join(ORDER_OWNERS_FILE);
    write_through(
        &path,
        vec![
            placed("z-1", "order-pin-z", 3),
            placed("a-1", "order-pin-a", 4),
            ledger("order-pin-z", 1.0, 10.0, 0.0, 0.0),
            ledger("order-pin-a", 2.0, 20.0, 0.0, 0.0),
        ],
    );
    let loaded = reload(&path, 1_000);
    let floors: Vec<&str> = loaded.floors.iter().map(|(m, _)| m.name()).collect();
    let ledgers: Vec<&str> = loaded.ledgers.iter().map(|(m, _)| m.name()).collect();
    assert_eq!(
        (floors, ledgers),
        (vec!["order-pin-a", "order-pin-z"], vec!["order-pin-a", "order-pin-z"])
    );
    // a compaction (a skipped garbage line forces one)
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    assert_eq!(reload(&path, 1_000), loaded);
    let written: Vec<(String, String)> = lines_of(&path)
        .iter()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            (v["kind"].as_str().unwrap().to_string(), v["mount_id"].as_str().unwrap().to_string())
        })
        .collect();
    let expected: Vec<(String, String)> = [
        ("floor", "order-pin-a"),
        ("floor", "order-pin-z"),
        ("own", "order-pin-a"),
        ("own", "order-pin-z"),
        ("ledger", "order-pin-a"),
        ("ledger", "order-pin-z"),
    ]
    .iter()
    .map(|(k, m)| (k.to_string(), m.to_string()))
    .collect();
    assert_eq!(written, expected);
}

/// **A line this build reads only in part is compacted back byte for byte**, while its entry holds what could be
/// read. A venue off the roster and a label that is no label name NO venue and no account (never the off-roster
/// `user`) and keep their words; a venue field holding a labelled account's key word names that account. That no
/// pass judges an unread line, and how the boot counts it: `runtime/tests/restore/gates_and_accounts.rs`'s
/// `a_line_this_build_cannot_read_is_judged_by_no_pass_and_noted_under_its_own_word`.
#[test]
fn a_line_read_only_in_part_is_compacted_back_byte_for_byte() {
    let lines = [
        r#"{"kind":"own","order_client_id":"v1","mount_id":"m_a","ts":5,"venue":"no-such-venue","symbol":"BTCUSDT"}"#,
        r#"{"kind":"own","order_client_id":"v2","mount_id":"m_a","ts":6,"venue":"binance","symbol":"BTCUSDT","account":"not a label"}"#,
        r#"{"kind":"own","order_client_id":"v3","mount_id":"m_a","ts":7,"venue":"binance#ALT","symbol":"BTCUSDT"}"#,
    ];
    let dir = Scratch::created("vco-owners-verbatim");
    let path = dir.join(ORDER_OWNERS_FILE);
    std::fs::write(&path, format!("{}\n{{not json\n", lines.join("\n"))).unwrap();
    let loaded = reload(&path, 1_000);
    let read: Vec<(Option<Venue>, Option<&str>, Option<UnreadWords>)> = loaded
        .order_client_ids
        .iter()
        .map(|(_, o)| (o.venue, o.account.and_then(|a| a.text()), o.unread.as_deref().cloned()))
        .collect();
    let unread = |venue: &str, account: Option<&str>| {
        Some(UnreadWords { venue: Some(venue.into()), account: account.map(Into::into) })
    };
    assert_eq!(
        read,
        [
            (None, None, unread("no-such-venue", None)),
            (None, None, unread("binance", Some("not a label"))),
            (Some(Venue::Binance), Some("ALT"), None),
        ]
    );
    let words: Vec<(Option<String>, Option<String>)> =
        loaded.order_client_ids.iter().map(|(_, o)| o.venue_account_words()).collect();
    assert_eq!(words[0], (Some("no-such-venue".into()), None), "the planner gets its own words");
    assert_eq!(words[1], (Some("binance".into()), Some("not a label".into())));
    assert_eq!(lines_of(&path), lines, "the compaction wrote every line back as it was read");
    assert_eq!(reload(&path, 1_000), loaded, "and the file it wrote reads the same");
}

/// Run a `Writer` over `file` (the handle it starts with) until `records` are drained and the
/// stop is done: what the thread `OrderOwnerLog::start` spawns does.
fn run_writer(path: &Path, file: Option<std::fs::File>, records: Vec<OrderOwnerLine>) {
    let writer =
        Writer { path: path.to_path_buf(), file, folded: Folded::default(), file_lines: 0 };
    let (tx, rx) = mpsc::channel();
    for r in records {
        tx.send(Sent::Line(r)).unwrap();
    }
    drop(tx);
    writer.run(rx);
}

/// **A batch that does not land is KEPT and written at a later poll** (it used to be dropped,
/// its orders unattributed at the next restart): a write that fails (here a handle that cannot
/// write) closes the file and the next poll reopens it and writes the batch; a writer left with
/// no file (a reopen after a compaction failed) reopens it at its next batch.
#[test]
fn a_batch_that_does_not_land_is_kept_and_written_at_a_later_poll() {
    let dir = Scratch::created("vco-owners-retry");
    let path = dir.join(ORDER_OWNERS_FILE);
    std::fs::write(&path, b"").unwrap();
    let cannot_write = std::fs::File::open(&path).unwrap();
    run_writer(&path, Some(cannot_write), vec![own("c1", "m_a", 5)]);
    run_writer(&path, None, vec![own("c2", "m_a", 6)]);
    assert_eq!(
        pairs(&reload(&path, 1_000)),
        vec![("c1".to_string(), "m_a".to_string()), ("c2".to_string(), "m_a".to_string())]
    );
}

/// **The stop's retries are bounded**: a file that never takes a write (its directory does not
/// exist) ends the writer once [`WRITE_ATTEMPTS`] polls have failed, rather than holding the
/// stop for ever.
#[test]
fn a_stop_gives_up_on_a_file_that_never_takes_a_write_within_its_bound() {
    let dir = Scratch::reserved("vco-owners-bound");
    let started = std::time::Instant::now();
    run_writer(&dir.join(ORDER_OWNERS_FILE), None, vec![own("c1", "m_a", 5)]);
    let took = started.elapsed();
    assert!(took >= POLL * WRITE_ATTEMPTS, "it retried for the bound: {took:?}");
    assert!(took < POLL * WRITE_ATTEMPTS * 10, "and gave up after it: {took:?}");
    assert!(!dir.exists(), "nothing was made");
}

/// B1 15 — **A parked own line states its instrument and its mark, and a compaction keeps them** (decision 0113's
/// verdict 5): the keys round-trip, the load names the parked id with its typed instrument and account, a compaction
/// writes them back on the own row, a line without them reads as before (no park), a later running line of the id
/// takes the mark away and keeps the instrument (path c), a compaction writes that back unmarked, and a line of a
/// build from before the keys parses.
#[test]
fn a_parked_own_line_states_its_instrument_and_mark_and_compaction_keeps_them() {
    let dir = Scratch::reserved("vco-owners-parked");
    let path = dir.join(ORDER_OWNERS_FILE);
    let row = MountAttribution {
        size: 3.0,
        average_price: 100.0,
        realized_pnl: 2.0,
        commissions_paid: 0.5,
        legs: Vec::new(),
    };
    let parked = OrderOwnerLine::ledger_row(
        "m_a",
        &row,
        None,
        Some(("sim", Some("ALT"), "BTCUSDT")),
        true,
        1_000,
    );
    let mut bytes = Vec::new();
    encode(&mut bytes, &parked);
    let line = String::from_utf8(bytes).unwrap();
    assert!(
        line.contains(
            r#""own_venue":"sim","own_account":"ALT","own_symbol":"BTCUSDT","parked":true"#
        ),
        "{line}"
    );
    assert_eq!(serde_json::from_str::<OrderOwnerLine>(line.trim_end()).unwrap(), parked);

    write_through(&path, vec![parked, ledger("m_b", 1.0, 2.0, 0.0, 0.0)]);
    let expect = |l: &OrderOwnerLoad| {
        assert_eq!(l.own.len(), 1, "only m_a names its instrument: {l:?}");
        let (id, own, parked) = &l.own[0];
        assert_eq!(id.name(), "m_a");
        assert!(*parked, "and it is parked");
        let (key, account) = own.expect("a line this build reads");
        assert_eq!(key, vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"));
        assert_eq!(account.and_then(|a| a.text().map(str::to_string)).as_deref(), Some("ALT"));
        let size = l.ledgers.iter().find(|(m, _)| m.name() == "m_a").map(|(_, a)| a.size);
        assert_eq!(size, Some(3.0), "the park is the id's ledger");
    };
    expect(&reload(&path, 1_000));
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    expect(&reload(&path, 1_000));
    let lines = lines_of(&path);
    assert!(
        lines.iter().any(|l| l.contains("\"m_a\"") && l.contains("\"parked\":true")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .filter(|l| l.contains("\"m_b\""))
            .all(|l| !l.contains("own_") && !l.contains("parked")),
        "a running line's bytes: {lines:?}"
    );

    // the id running again: its own row's line names its instrument with no mark, and the park is gone (path c)
    let running = OrderOwnerLine::ledger_row(
        "m_a",
        &row,
        None,
        Some(("sim", Some("ALT"), "BTCUSDT")),
        false,
        1_000,
    );
    write_through(&path, vec![running]);
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{not json\n");
    std::fs::write(&path, text).unwrap();
    let l = reload(&path, 1_000);
    assert_eq!(l.own.len(), 1, "{l:?}");
    assert!(!l.own[0].2 && l.own[0].1.is_some(), "the park ends, the instrument stays: {l:?}");
    let lines = lines_of(&path);
    assert!(
        lines.iter().any(|t| t.contains("\"m_a\"") && t.ends_with(r#""own_symbol":"BTCUSDT"}"#))
            && lines.iter().all(|t| !t.contains("parked")),
        "a compaction writes a running line back with its instrument and no mark: {lines:?}"
    );
    // …and a line from before the keys names none
    write_through(&path, vec![ledger("m_a", 3.0, 100.0, 2.0, 0.5)]);
    assert!(reload(&path, 1_000).own.is_empty(), "a line from before the keys names no instrument");

    let old = r#"{"kind":"ledger","mount_id":"m_c","size":1.0,"avg_px":2.0,"realized_pnl":3.0,"commissions_paid":4.0,"ts":1000}"#;
    assert_eq!(
        serde_json::from_str::<OrderOwnerLine>(old).unwrap(),
        ledger("m_c", 1.0, 2.0, 3.0, 4.0)
    );
}

/// A KNOWN FILE loads into a known set of entries (pinned before the file's code left the core, 2026-12-28): a line
/// past the time-to-live is dropped, a forgotten order and an unmounted mount's order and ledger are gone, a floor and
/// an unmounted mount's floor stay, a `venue_id` joins its entry, a leg's line is one row of its mount, and the own
/// row's line names its instrument and its park mark. The cap is `time_to_live_and_cap`'s.
#[test]
fn a_known_file_loads_into_these_entries() {
    let dir = Scratch::created("vco-owners-known");
    let path = dir.join(ORDER_OWNERS_FILE);
    let file = concat!(
        r#"{"kind":"own","order_client_id":"S000204gbqnkk7c055vOS","mount_id":"bybit__BTCUSDT_P__1m","ts":1795166486132,"venue":"bybit","symbol":"BTCUSDT.P","account":"DEMO","tag":"ask","order_type":"limit","price":61861.2,"time_in_force":"GTC"}"#,
        "\n",
        r#"{"kind":"venue_id","order_client_id":"S000204gbqnkk7c055vOS","venue_id":"v-1"}"#,
        "\n",
        r#"{"kind":"own","order_client_id":"old","mount_id":"m_a","ts":1}"#,
        "\n",
        r#"{"kind":"own","order_client_id":"gone","mount_id":"m_a","ts":1795166486000}"#,
        "\n",
        r#"{"kind":"forget","order_client_id":"gone"}"#,
        "\n",
        r#"{"kind":"own","order_client_id":"m2o","mount_id":"m2","ts":1795166486001,"oid":7}"#,
        "\n",
        r#"{"kind":"ledger","mount_id":"m2","size":1.0,"avg_px":2.0,"realized_pnl":0.0,"commissions_paid":0.0,"ts":1795166486001}"#,
        "\n",
        r#"{"kind":"unmount","mount_id":"m2"}"#,
        "\n",
        r#"{"kind":"floor","mount_id":"m_a","oid":3}"#,
        "\n",
        r#"{"kind":"ledger","mount_id":"m_a","size":2.0,"avg_px":100.0,"realized_pnl":0.5,"commissions_paid":0.25,"ts":1795166486100,"venue":"binance","symbol":"ETHUSDT"}"#,
        "\n",
        r#"{"kind":"ledger","mount_id":"m_a","size":1.0,"avg_px":50.0,"realized_pnl":0.0,"commissions_paid":0.1,"ts":1795166486100,"own_venue":"bybit","own_account":"DEMO","own_symbol":"BTCUSDT.P","parked":true}"#,
        "\n",
    );
    std::fs::write(&path, file).unwrap();
    let demo = AccountLabel::parse("DEMO").unwrap();
    let l = reload(&path, 1_795_166_486_132 + 1_000);
    let order = OrderOwnerEntry {
        order_client_id: OrderClientId::new("S000204gbqnkk7c055vOS"),
        mount_id: MountId::new("bybit__BTCUSDT_P__1m"),
        venue: Some(Venue::Bybit),
        symbol: Some(Symbol::new("BTCUSDT.P")),
        account: Some(demo),
        tag: Some("ask".into()),
        price: Some(61861.2),
        time_in_force: Some(vike_model::TimeInForce::Gtc),
        order_type: Some(vike_model::OrderType::Limit),
        venue_order_id: Some(OrderVenueId::new("v-1")),
        ..OrderOwnerEntry::default()
    };
    assert_eq!(
        l.order_client_ids,
        vec![(key("S000204gbqnkk7c055vOS"), order)],
        "past the time-to-live, forgotten and unmounted: gone"
    );
    let oid = |n| vike_model::OrderStrategyId::new(n).unwrap();
    assert_eq!(
        l.floors,
        vec![(MountId::new("m2"), oid(7)), (MountId::new("m_a"), oid(3))],
        "a floor never goes, an unmount's included"
    );
    assert_eq!(l.ledgers.len(), 1, "the unmounted mount's ledger is gone: {:?}", l.ledgers);
    let (id, ledger) = &l.ledgers[0];
    assert_eq!(*id, MountId::new("m_a"));
    assert_eq!(
        (ledger.size, ledger.average_price, ledger.realized_pnl, ledger.commissions_paid),
        (1.0, 50.0, 0.0, 0.1)
    );
    assert_eq!(ledger.legs.len(), 1, "{ledger:?}");
    let leg = &ledger.legs[0];
    assert_eq!(
        (leg.key, leg.account, leg.attr.size, leg.attr.average_price, leg.attr.realized_pnl),
        (vike_model::InstrumentKey::new(Venue::Binance, "ETHUSDT"), None, 2.0, 100.0, 0.5)
    );
    assert_eq!(leg.attr.commissions_paid, 0.25);
    assert_eq!(
        l.own,
        vec![(
            MountId::new("m_a"),
            Some((vike_model::InstrumentKey::new(Venue::Bybit, "BTCUSDT.P"), Some(demo))),
            true
        )]
    );
}

/// **A typed record writes the line its words wrote** (the file's code left vike-core, 2026-12-28): each kind the core
/// sends, spelled on the writer's thread, is byte for byte the line the core spelled from its own words before: a leg's
/// account in its wire spelling (`DEFAULT` for the unlabelled one), the own row's label as its text (none for a
/// venue's default account), an `own` line's facts, and an unread line's words as read.
#[test]
fn a_typed_record_writes_the_line_its_words_wrote() {
    let alt = AccountLabel::parse("ALT").unwrap();
    let btc = vike_model::InstrumentKey::new(Venue::Binance, "BTCUSDT");
    let eth = vike_model::InstrumentKey::new(Venue::Sim, "ETHUSDT");
    let row = MountAttribution {
        size: 1.5,
        average_price: 100.25,
        realized_pnl: -0.5,
        commissions_paid: 0.125,
        legs: Vec::new(),
    };
    let m = MountId::new("m_a");
    let oid = vike_model::OrderStrategyId::new(4);
    let entry = OrderOwnerEntry {
        order_client_id: OrderClientId::new("c1"),
        mount_id: m,
        venue: Some(Venue::Binance),
        symbol: Some(Symbol::new("BTCUSDT")),
        account: Some(alt),
        tag: Some("bid".into()),
        oid,
        price: Some(99.5),
        reduce_only: true,
        trigger_price: Some(98.0),
        time_in_force: Some(vike_model::TimeInForce::Gtc),
        gtd_expiry: Some(1_000),
        remaining: Some(2.0),
        order_type: Some(vike_model::OrderType::StopLimit),
        venue_order_id: Some(OrderVenueId::new("v-9")),
        unread: None,
    };
    let unread = OrderOwnerEntry {
        order_client_id: OrderClientId::new("c2"),
        mount_id: m,
        unread: Some(Box::new(UnreadWords {
            venue: Some("no-such-venue".into()),
            account: Some("not a label".into()),
        })),
        ..OrderOwnerEntry::default()
    };
    let ledger = |leg, own, parked| OrderOwnerRecord::ledger_row(m, &row, leg, own, parked, 9);
    let words = |key, own, parked| OrderOwnerLine::ledger_row("m_a", &row, key, own, parked, 9);
    let cases: Vec<(OrderOwnerRecord, OrderOwnerLine)> = vec![
        (
            OrderOwnerRecord::Own { entry: Box::new(entry), ts: 7 },
            OrderOwnerLine::Own {
                order_client_id: OrderClientId::new("c1"),
                mount_id: "m_a".into(),
                ts: 7,
                venue: Some("binance".into()),
                symbol: Some("BTCUSDT".into()),
                account: Some("ALT".into()),
                tag: Some("bid".into()),
                order_type: Some(vike_model::OrderType::StopLimit),
                price: Some(99.5),
                trigger_price: Some(98.0),
                reduce_only: true,
                time_in_force: Some(vike_model::TimeInForce::Gtc),
                gtd_expiry: Some(1_000),
                qty: Some(2.0),
                venue_id: Some(OrderVenueId::new("v-9")),
                oid,
            },
        ),
        (OrderOwnerRecord::Own { entry: Box::new(unread), ts: 8 }, {
            let mut line = own("c2", "m_a", 8);
            if let OrderOwnerLine::Own { venue, account, .. } = &mut line {
                (*venue, *account) = (Some("no-such-venue".into()), Some("not a label".into()));
            }
            line
        }),
        (
            OrderOwnerRecord::VenueId {
                order_client_id: OrderClientId::new("c1"),
                venue_id: OrderVenueId::new("v-9"),
            },
            OrderOwnerLine::VenueId {
                order_client_id: OrderClientId::new("c1"),
                venue_id: OrderVenueId::new("v-9"),
            },
        ),
        (
            OrderOwnerRecord::Forget { order_client_id: OrderClientId::new("c1") },
            OrderOwnerLine::Forget { order_client_id: OrderClientId::new("c1") },
        ),
        (
            ledger(Some((btc, Some(alt))), None, false),
            words(Some(("binance", Some(&alt), "BTCUSDT")), None, false),
        ),
        (
            ledger(Some((btc, Some(AccountLabel::Default))), None, false),
            words(Some(("binance", Some(&AccountLabel::Default), "BTCUSDT")), None, false),
        ),
        (
            ledger(Some((btc, None)), None, false),
            words(Some(("binance", None, "BTCUSDT")), None, false),
        ),
        (
            ledger(None, Some((eth, Some(alt))), true),
            words(None, Some(("sim", Some("ALT"), "ETHUSDT")), true),
        ),
        (
            ledger(None, Some((eth, Some(AccountLabel::Default))), false),
            words(None, Some(("sim", None, "ETHUSDT")), false),
        ),
        (
            ledger(None, Some((eth, None)), false),
            words(None, Some(("sim", None, "ETHUSDT")), false),
        ),
        (ledger(None, None, false), words(None, None, false)),
        (
            OrderOwnerRecord::Unmount { mount_id: m },
            OrderOwnerLine::Unmount { mount_id: "m_a".into() },
        ),
    ];
    for (rec, line) in cases {
        let (mut typed, mut spelled) = (Vec::new(), Vec::new());
        encode(&mut typed, &OrderOwnerLine::of(rec.clone()));
        encode(&mut spelled, &line);
        assert_eq!(
            String::from_utf8(typed).unwrap(),
            String::from_utf8(spelled).unwrap(),
            "{rec:?}"
        );
    }
}

/// **A boot load hands each line's id KEYED, in the table it is lent** (decision 0317's amendment of 2026-12-28; the
/// compile fence's P5): the start keys every kept owner's id ONCE, where the file is read, so the core reads no line's
/// text into a key. Under a fresh table (not the test table) each key renders back to its line's text and is the
/// table's own key of it, an id of ours and a foreign one alike, and the file's lines do not move.
#[test]
fn a_boot_load_keys_each_line_once_in_the_table_it_is_lent_and_the_lines_do_not_move() {
    let dir = Scratch::created("vco-owners-keyed");
    let path = dir.join(ORDER_OWNERS_FILE);
    let lines = concat!(
        r#"{"kind":"own","order_client_id":"S000204gbqnkk7c055vOS","mount_id":"m_a","ts":5}"#,
        "\n",
        r#"{"kind":"own","order_client_id":"an operator's id","mount_id":"m_b","ts":6}"#,
        "\n",
    );
    std::fs::write(&path, lines).unwrap();
    let sessions = std::sync::Arc::new(vike_order_sessions::OrderSessions::new());
    let lent: std::sync::Arc<dyn vike_model::orders::client_id::OrderSessionsRender> =
        sessions.clone();
    #[cfg(debug_assertions)]
    let before = vike_order_sessions::parses_on_this_thread();
    let mut log = OrderOwnerLog::open(&path);
    let loaded = log.start(1_000, &lent);
    #[cfg(debug_assertions)]
    assert_eq!(vike_order_sessions::parses_on_this_thread() - before, 2, "one parse a line");
    let texts: Vec<&str> =
        loaded.order_client_ids.iter().map(|(_, o)| o.order_client_id.as_str()).collect();
    assert_eq!(texts, ["S000204gbqnkk7c055vOS", "an operator's id"]);
    for (key, o) in &loaded.order_client_ids {
        assert_eq!(sessions.render(*key), o.order_client_id, "the key renders to its line's text");
        assert_eq!(sessions.lookup(o.order_client_id.as_str()), Some(*key), "the table's own key");
    }
    drop(log);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), lines, "a load writes no byte of a line");
}
