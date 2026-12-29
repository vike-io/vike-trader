//! [`spawn_with_resync`]'s `Weak`/`drop` self-exit trick, stop/join semantics and history
//! floor, driven without any venue I/O (the pump body is a plain closure, no WS).
use super::*;
use std::sync::Mutex;
use vike_execution::event_channel;
use vike_order_sessions::test_support::key;

/// A pump body that bumps the reconnect hook `bumps` times (spaced so the supervisor observes
/// each), then RETURNS on its own — never touching `stop`. This is the crux: because the
/// builder dropped its `session_gen` strong ref, the hook is the ONLY strong owner, so when the
/// body returns the supervisor's `Weak` upgrade fails and it self-exits WITHOUT a shutdown.
#[test]
fn resync_self_exits_when_the_pump_body_returns() {
    let (events, _ingest) = event_channel(16);
    let fetches = Arc::new(AtomicU64::new(0));
    let fetches_f = Arc::clone(&fetches);

    let feed = spawn_with_resync(
        "test-pump-selfexit".into(),
        "test-resync-selfexit".into(),
        Duration::from_millis(1),
        Duration::from_millis(0),
        None,
        events,
        || true, // no request budget
        move || {
            fetches_f.fetch_add(1, Ordering::Relaxed);
            Vec::<Event>::new() // nothing to emit — this test cares about the lifetime, not replay content
        },
        None,
        move |_stop: Arc<AtomicBool>, mut on_reconnect: WebsocketSessionUserReconnectHook| {
            on_reconnect(); // simulate a WS re-open → gen bump
            std::thread::sleep(Duration::from_millis(30));
            on_reconnect();
            std::thread::sleep(Duration::from_millis(30));
            Ok(()) // pump ends ON ITS OWN — no stop was ever raised
        },
    );

    // The resync supervisor must finish on its own, purely because the pump's hook (the sole
    // strong `session_gen` ref) was dropped when the body returned.
    let deadline = Instant::now() + TEST_HANDSHAKE_DEADLINE;
    while !feed.resync.is_finished() {
        assert!(Instant::now() < deadline, "supervisor did not self-exit when the pump ended");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(fetches.load(Ordering::Relaxed) >= 1, "a reconnect bump must have driven a resync");
    // shutdown is still safe (idempotent) and joins both threads without hanging.
    feed.shutdown().unwrap();
}

/// Stop/join semantics: a pump body that loops until `stop` fires; `shutdown()` raises stop,
/// joins the pump (returning its `Ok`), then the supervisor — no hang.
#[test]
fn shutdown_stops_and_joins_both_threads() {
    let (events, _ingest) = event_channel(16);
    let feed = spawn_with_resync(
        "test-pump-stop".into(),
        "test-resync-stop".into(),
        Duration::from_millis(1),
        Duration::from_millis(0),
        None,
        events,
        || true, // no request budget
        Vec::<Event>::new,
        None,
        move |stop: Arc<AtomicBool>, _on_reconnect| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        },
    );
    // Not finished until we ask.
    std::thread::sleep(Duration::from_millis(20));
    assert!(!feed.pump.is_finished(), "pump must run until stop is raised");
    feed.shutdown().unwrap();
}

/// A pump body that PANICS ends its pump and nothing else: the supervisor exits with it, and `shutdown`, which runs on
/// the exec thread's teardown, joins it with no second panic there.
#[test]
fn a_pump_that_panics_is_joined_without_a_second_panic() {
    let (events, _ingest) = event_channel(16);
    let feed = spawn_with_resync(
        "test-pump-panic".into(),
        "test-resync-panic".into(),
        Duration::from_millis(1),
        Duration::from_millis(0),
        None,
        events,
        || true, // no request budget
        Vec::<Event>::new,
        None,
        move |_stop: Arc<AtomicBool>, _on_reconnect| panic!("a bug in the frame decoder"),
    );
    let deadline = Instant::now() + TEST_HANDSHAKE_DEADLINE;
    while !feed.resync.is_finished() {
        assert!(Instant::now() < deadline, "the supervisor outlived its pump");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(feed.shutdown().is_ok());
}

/// **A replay that panics (a bug in the venue's REST mapper) ends the replays and nothing else**: the pump streams on,
/// the account's link reads failed in the replay's own words (a sub-path of its own gave up), and `shutdown` joins both
/// threads with no second panic.
#[test]
fn a_replay_that_panics_reads_failed_and_the_pump_streams_on() {
    let route_key = vike_execution::testing::account_key("binance#RESYNCREPLAYPANIC");
    let (lane, _ingest) = event_channel(16);
    let feed = spawn_with_resync(
        "test-pump-replay-panic".into(),
        "test-resync-replay-panic".into(),
        Duration::from_millis(1),
        Duration::from_millis(0),
        None,
        lane.routed(route_key),
        || true, // no request budget
        || -> Vec<Event> { panic!("a bug in the replay mapper") },
        None,
        move |stop: Arc<AtomicBool>, mut on_reconnect: WebsocketSessionUserReconnectHook| {
            on_reconnect(); // a re-open, which the replay answers
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        },
    );
    let deadline = Instant::now() + TEST_HANDSHAKE_DEADLINE;
    while !feed.resync.is_finished() {
        assert!(Instant::now() < deadline, "the replay never ran");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!feed.pump.is_finished(), "the pump streams on");
    match crate::venue_link::venue_link(route_key).state() {
        crate::venue_link::VenueLinkState::Down(down) => assert_eq!(
            (down.why.as_str(), down.effect, down.failed_restarts),
            (
                crate::venue_link::NoteBridgeCoreLinkId::ReplayPanicked.template(),
                crate::venue_link::NoteBridgeCoreLinkId::ReplayPanickedEffect.template(),
                1
            )
        ),
        other => panic!("a dead replay reads failed, got {other:?}"),
    }
    assert!(feed.shutdown().is_ok());
}

/// The `on_reconcile` trigger is forwarded straight into the supervisor and fires once per
/// reconnect — covered here once for every venue on the shared builder.
#[test]
fn on_reconcile_is_forwarded_and_fires_once_per_reconnect() {
    let (events, _ingest) = event_channel(16);
    let (reconcile_tx, reconcile_rx) = mpsc::channel::<()>();
    let armed = Arc::new(AtomicBool::new(false));
    let armed_p = Arc::clone(&armed);

    let feed = spawn_with_resync(
        "test-pump-recon".into(),
        "test-resync-recon".into(),
        Duration::from_millis(1),
        Duration::from_millis(0),
        None,
        events,
        || true, // no request budget
        Vec::<Event>::new,
        Some(reconcile_tx),
        move |stop: Arc<AtomicBool>, mut on_reconnect: WebsocketSessionUserReconnectHook| {
            // Wait to be armed, then bump exactly once, then idle until shutdown.
            while !armed_p.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            on_reconnect();
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        },
    );

    // No reconnect yet → the trigger must not fire.
    std::thread::sleep(Duration::from_millis(15));
    assert!(reconcile_rx.try_recv().is_err(), "reconcile must not fire before a reconnect");

    armed.store(true, Ordering::Relaxed); // let the pump bump once
    let deadline = Instant::now() + TEST_HANDSHAKE_DEADLINE;
    loop {
        match reconcile_rx.try_recv() {
            Ok(()) => break,
            Err(mpsc::TryRecvError::Empty) => {
                assert!(Instant::now() < deadline, "reconcile trigger never fired");
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(mpsc::TryRecvError::Disconnected) => panic!("supervisor dropped the sender"),
        }
    }
    assert!(reconcile_rx.try_recv().is_err(), "reconcile must fire exactly once per reconnect");
    feed.shutdown().unwrap();
}

/// **The permanently-lost edge, end to end.** The pump is spawned BEFORE the supervisor, so a
/// pump body whose very first act is a reconnect races the supervisor's startup. A baseline
/// sampled on the supervisor's own thread loses that race by adopting the already-bumped value,
/// and its `current == last_gen` check then holds for the life of the session: the reconcile is
/// deleted, not delayed.
///
/// With the baseline sampled on the builder thread before `Builder::spawn`, this is
/// DETERMINISTIC — the supervisor cannot observe anything but 0 — so the loop below is not a
/// flaky retry but a mutation gate: sample on the supervisor thread and rounds start losing.
#[test]
fn a_reconnect_racing_the_supervisor_spawn_still_reconciles() {
    for round in 0..64 {
        // Each round's own bound: one deadline shared by 64 rounds of spawns and joins measured the box's pace.
        let deadline = Instant::now() + TEST_HANDSHAKE_DEADLINE;
        let (events, _ingest) = event_channel(16);
        let (reconcile_tx, reconcile_rx) = mpsc::channel::<()>();

        let feed = spawn_with_resync(
            format!("test-pump-startrace-{round}"),
            format!("test-resync-startrace-{round}"),
            Duration::from_millis(1),
            Duration::from_millis(0),
            None,
            events,
            || true, // no request budget
            Vec::<Event>::new,
            Some(reconcile_tx),
            move |stop: Arc<AtomicBool>, mut on_reconnect: WebsocketSessionUserReconnectHook| {
                // No arming handshake, no sleep: bump as the FIRST act, so this reconnect is
                // as early as a reconnect can possibly be relative to the supervisor's start.
                on_reconnect();
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(())
            },
        );

        loop {
            match reconcile_rx.try_recv() {
                Ok(()) => break,
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(
                        Instant::now() < deadline,
                        "round {round}: a reconnect that beat the supervisor's start was LOST \
                             — the gen baseline is being sampled on the supervisor thread again"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    panic!("supervisor dropped the sender")
                }
            }
        }
        feed.shutdown().unwrap();
    }
}

/// **The builder actually ARMS the history floor** — the half a direct
/// [`run_user_resync`] test cannot see. `spawn_ms` is a parameter with `0` meaning "no
/// floor", so every venue's real path depends on the builder sampling a live clock; a builder
/// that passed `0` (or a stale value) would leave every consumer replaying previous sessions'
/// fills while `resync_supervisor_tests` stayed green (those supply their own floor).
///
/// Drives the REAL builder — its own pump body, its own reconnect hook, its own supervisor
/// thread — with a resync that returns one fill stamped an hour ago and one stamped an hour
/// ahead, and reads the ingest the builder wired itself.
#[test]
fn the_builder_arms_the_history_floor_for_every_venue() {
    let (events, mut ingest) = event_channel(16);
    let now = vike_model::now_ms();
    let rows = Arc::new(Mutex::new(Some(vec![
        super::fill_at(key("c_prev"), "e_old", now - 3_600_000),
        super::fill_at(key("c_this"), "e_new", now + 3_600_000),
    ])));
    let rows_f = Arc::clone(&rows);

    let feed = spawn_with_resync(
        "test-pump-floor".into(),
        "test-resync-floor".into(),
        Duration::from_millis(1),
        Duration::from_millis(0),
        None,
        events,
        || true, // no request budget
        move || rows_f.lock().unwrap().take().unwrap_or_default(),
        None,
        move |stop: Arc<AtomicBool>, mut on_reconnect: WebsocketSessionUserReconnectHook| {
            on_reconnect(); // the WS re-open this lane replays on
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        },
    );

    // Wait for the post-spawn fill to arrive; the pre-spawn one would precede it in the same
    // batch, so seeing `e_new` first proves `e_old` was dropped rather than merely late.
    let deadline = Instant::now() + TEST_HANDSHAKE_DEADLINE;
    let mut seen: Vec<String> = Vec::new();
    while !seen.iter().any(|t| t == "e_new") {
        assert!(Instant::now() < deadline, "the builder's resync never delivered: {seen:?}");
        while let Ok(event) = ingest.try_recv() {
            if let vike_execution::Ingest::Event(Event::Fill(f)) = event {
                seen.push(f.trade_id.to_string());
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    feed.shutdown().unwrap();
    while let Ok(event) = ingest.try_recv() {
        if let vike_execution::Ingest::Event(Event::Fill(f)) = event {
            seen.push(f.trade_id.to_string());
        }
    }
    assert!(
        !seen.iter().any(|t| t == "e_old"),
        "`spawn_with_resync` did not arm the floor it samples — every venue's resync is \
             still replaying previous sessions' fills into `apply_fill`: {seen:?}"
    );
}
