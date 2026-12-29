//! What the publisher stamps onto a frame off the node itself: uptime, line counts, alerts, journal, HALT sentinel, order ages.

use super::*;
use crate::publish::projection::project_log_lines;

// -----------------------------------------------------------------------------------------
// What the publisher stamps onto a frame (`NodeReadings`): uptime, the HALT sentinel, order ages.
// -----------------------------------------------------------------------------------------

/// The uptime is counted from the PROCESS's start (`process_started`), as of the instant the frame
/// is built: 90 s after it reads 90 000 ms, not a figure measured from the publisher's spawn.
#[test]
fn a_frame_carries_the_uptime_counted_from_the_process_start() {
    let snap = CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    let mut wire = project(&snap, None, &[]);
    assert_eq!(wire.uptime_ms, None, "`project` is pure: the stamp is the publisher's");
    NodeReadings::default().stamp(&mut wire, &snap, process_started() + Duration::from_secs(90));
    assert_eq!(wire.uptime_ms, Some(90_000));
}

/// **The frame carries the process's ERROR and WARN lines, one row per target**, and says nothing where nothing counts
/// them: no `vike_log::init` ran in this test binary, so the stamp leaves the field `None`, never an empty "no line".
#[test]
fn a_frame_carries_the_line_counts_per_target_and_none_where_nothing_counts() {
    let snap = CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    let mut wire = project(&snap, None, &[]);
    NodeReadings::default().stamp(&mut wire, &snap, Instant::now());
    assert_eq!(wire.log_lines, None, "this process counts nothing");

    let counts = vike_log::line_counts::counted(|| {
        tracing::error!(target: "vike_tradehub::publish", "one");
        tracing::warn!(target: "vike_tradehub::publish", "two");
        tracing::error!(target: "panic", "three");
    });
    let rows = project_log_lines(&counts);
    let read: Vec<(&str, u64, u64, bool)> = rows
        .iter()
        .map(|r| (r.target.as_str(), r.errors, r.warnings, r.latest_error_ms > 0))
        .collect();
    assert_eq!(
        read,
        [("panic", 1, 0, true), ("vike_tradehub::publish", 1, 1, true)],
        "one row per target, in target order, each ERROR row with its time"
    );
}

/// **The frame carries the alert mount's failed deliveries as they stand at the stamp**: `0` from a publisher never
/// handed the count (no alerting mounted, nothing failed), then the shared count, read again at every stamp.
#[test]
fn a_frame_carries_the_failed_alert_deliveries_and_zero_with_no_mount() {
    let snap = CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    let readings = NodeReadings::default();
    let mut wire = project(&snap, None, &[]);
    assert_eq!(
        wire.alert_deliveries_failed, None,
        "`project` is pure: the stamp is the publisher's"
    );
    readings.stamp(&mut wire, &snap, Instant::now());
    assert_eq!(wire.alert_deliveries_failed, Some(0));

    let failed = Arc::new(AtomicU64::new(2));
    readings.alert_deliveries_failed.set(Arc::clone(&failed)).expect("the first count");
    readings.stamp(&mut wire, &snap, Instant::now());
    assert_eq!(wire.alert_deliveries_failed, Some(2));
    failed.fetch_add(1, Ordering::Relaxed);
    readings.stamp(&mut wire, &snap, Instant::now());
    assert_eq!(wire.alert_deliveries_failed, Some(3));
}

/// **The frame carries the journal watch's last measure as it stands at the stamp**: nothing from a publisher never
/// handed the cell (no journal watched), nothing while the watch has not measured, then each measure.
#[test]
fn a_frame_carries_the_journal_watchs_last_measure_and_nothing_without_one() {
    let snap = CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    let readings = NodeReadings::default();
    let mut wire = project(&snap, None, &[]);
    readings.stamp(&mut wire, &snap, Instant::now());
    assert_eq!(wire.journal, None, "no journal watched");

    let cell = Arc::new(Mutex::new(None));
    readings.journal.set(Arc::clone(&cell)).expect("the first cell");
    readings.stamp(&mut wire, &snap, Instant::now());
    assert_eq!(wire.journal, None, "not measured yet");
    let measured = JournalWire { total_bytes: 3, segments: 1, bytes_per_hour: Some(2), over: true };
    *cell.lock().unwrap() = Some(measured);
    readings.stamp(&mut wire, &snap, Instant::now());
    assert_eq!(wire.journal, Some(measured));
}

/// **A same-commit `trade health` reads a current node's journal on its FIRST frame, never `unknown (node too old)`**:
/// the cell the daemon hands the publisher (`crates/vike-tradehub/src/tradehub_cli.rs`'s `show_journal`) comes from a
/// watch that has not ticked, framed in this build's msgpack and judged by `vike_client::health::judge`, the verb's own
/// code. Before the birth measure (`crate::journal_watch::JournalWatch::new`) the field waited for the first summary
/// tick, one `daemon.summary_ms` after ready, and the CI box's post-deploy `trade health` at `4674cbee66` read UNKNOWN.
#[test]
fn a_same_commit_trade_health_reads_the_journal_on_a_fresh_nodes_first_frame() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::File::create(dir.path().join("journal-00000000.vjl"))
        .and_then(|segment| segment.set_len(64 * 1024 * 1024))
        .expect("one sparse 64 MiB segment");
    let watch = crate::journal_watch::JournalWatch::new(dir.path().to_path_buf(), None, None);
    let readings = NodeReadings::default();
    readings.journal.set(watch.reading()).expect("the first cell");
    let mut snap =
        CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.sequence = 1;
    let bytes = crate::publish::projection::frame_snapshot(
        &snap,
        None,
        &[],
        &[],
        &readings,
        BodyCodec::Msgpack,
    );
    let Response::SnapshotFrame(frame) =
        read_frame::<_, Response>(&mut bytes.as_slice()).expect("decode the frame")
    else {
        panic!("not a snapshot frame");
    };
    let reads = vike_client::health::Reads {
        snap: Ok(*frame),
        features: None,
        directory: None,
        mounts: None,
        hubs: None,
    };
    let checks = vike_client::health::judge("node", &reads);
    let row = checks.iter().find(|c| c.name == "journal-size").expect("a journal-size row");
    assert_eq!(row.status, vike_client::health::Status::Pass, "{}", row.detail);
    assert!(row.detail.starts_with("64.0 MiB in 1 segment(s)"), "{}", row.detail);
}

/// The sentinel is `None` ("the node did not say") until a path is handed over, then follows the
/// file in both directions: `touch` shows on the next frame and `rm` clears it, nothing latches.
#[test]
fn the_halt_sentinel_is_unsaid_without_a_path_and_follows_the_file_with_one() {
    let snap = CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    let stamped = |facts: &NodeReadings| {
        let mut wire = project(&snap, None, &[]);
        facts.stamp(&mut wire, &snap, Instant::now());
        wire.halt_sentinel
    };
    assert_eq!(stamped(&NodeReadings::default()), None, "no path handed: silence, never `false`");

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("HALT");
    let facts = NodeReadings::default();
    facts.halt_path.set(path.clone()).expect("the first path is taken");
    assert_eq!(stamped(&facts), Some(false));
    std::fs::write(&path, b"").expect("touch the sentinel");
    assert_eq!(stamped(&facts), Some(true));
    std::fs::remove_file(&path).expect("rm the sentinel");
    assert_eq!(stamped(&facts), Some(false));
}

/// An order's age counts from the instant the node FIRST saw it, grows with later frames, belongs
/// only to an order that is not terminal, and its bookkeeping goes when the order does.
#[test]
fn an_orders_age_counts_from_the_first_sight_and_ends_with_the_order() {
    use vike_model::OrderStatus;
    let order = |order_client_id: &str, status: OrderStatus| vike_execution::OrderView {
        data_delay: None,
        order_client_id: key(order_client_id),
        venue: Venue::Binance.into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    };
    let facts = NodeReadings::default();
    let ages = |snap: &CoreSnapshot, at: Instant| -> Vec<Option<u64>> {
        let mut wire = project(snap, None, &[]);
        facts.stamp(&mut wire, snap, at);
        wire.orders.iter().map(|o| o.age_ms).collect()
    };
    let t0 = Instant::now();
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.orders = vec![
        std::sync::Arc::new(order("c-1", OrderStatus::Accepted)),
        std::sync::Arc::new(order("c-2", OrderStatus::Filled)),
    ];

    // First sight: the resting order is new, the terminal one carries no age at all.
    assert_eq!(ages(&snap, t0), vec![Some(0), None]);
    // A later frame counts from the FIRST sight, not from itself.
    let hour = t0 + Duration::from_secs(3600);
    assert_eq!(ages(&snap, hour), vec![Some(3_600_000), None]);
    // A second order that appears now starts at zero while the first keeps growing.
    snap.orders.push(std::sync::Arc::new(order("c-3", OrderStatus::PartiallyFilled)));
    assert_eq!(ages(&snap, hour), vec![Some(3_600_000), None, Some(0)]);
    assert_eq!(
        ages(&snap, hour + Duration::from_secs(60)),
        vec![Some(3_660_000), None, Some(60_000)]
    );
    // An order that ends loses its age and its entry (the registry itself is never pruned).
    std::sync::Arc::make_mut(&mut snap.orders[0]).status = OrderStatus::Filled;
    assert_eq!(ages(&snap, hour + Duration::from_secs(61)), vec![None, None, Some(61_000)]);
    let kept: Vec<OrderIdKey> = facts.first_seen.lock().unwrap().keys().copied().collect();
    assert_eq!(kept, vec![key("c-3")]);
}

/// Through a REAL publisher: a handle handed a sentinel path answers every `Request::Snapshot` with
/// the file's state at that moment, and one never handed a path says nothing.
#[test]
fn a_publisher_frames_the_sentinel_it_was_handed_and_stays_silent_otherwise() {
    let framed = |handle: &PublisherHandle| match read_frame::<_, Response>(
        &mut std::io::Cursor::new(handle.snapshot_frame_now(BodyCodec::Json).as_slice().to_vec()),
    )
    .expect("decode frame")
    {
        Response::SnapshotFrame(w) => *w,
        other => panic!("expected SnapshotFrame, got {other:?}"),
    };
    let cell = || {
        Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
            "sim",
            "BTCUSDT",
            vike_order_sessions::test_support::table(),
        )))
    };

    let silent = spawn(cell(), None);
    let frame = framed(&silent);
    assert_eq!((frame.halt_sentinel, frame.uptime_ms.is_some()), (None, true));
    silent.shutdown();

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("HALT");
    let watching = spawn(cell(), None).with_halt_sentinel_path(path.clone());
    assert_eq!(framed(&watching).halt_sentinel, Some(false));
    std::fs::write(&path, b"").expect("touch the sentinel");
    assert_eq!(framed(&watching).halt_sentinel, Some(true));
    watching.shutdown();
}
