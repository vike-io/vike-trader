use super::test_support::*;
use super::*;
use vike_execution::CoreSnapshot;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::test_support::flat_bar_unit_volume;
use vike_orderflow::tickvol::BarKind;

/// A series whose key is not in `spawned` (never subscribed GUI-side) or is in `hidden`
/// (Data-manager delete) is skipped, even though the chart slot exists.
#[test]
fn unspawned_and_hidden_series_are_skipped() {
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.sequence = 1;
    for symbol in ["BTCUSDT", "ETHUSDT", "SOLUSDT"] {
        snapshot.bars.insert(
            series_key("binance", symbol, "1m"),
            series(&[flat_bar_unit_volume(1_000, 10.0)]),
        );
    }
    let mut st = State::default();
    for symbol in ["BTCUSDT", "ETHUSDT", "SOLUSDT"] {
        st.charts.insert(format!("binance:{symbol}@1m"), state::ChartState::default());
    }
    let spawned = keys(&["binance:BTCUSDT@1m", "binance:ETHUSDT@1m"]); // SOLUSDT never subscribed
    let hidden = keys(&["binance:ETHUSDT@1m"]); // ETHUSDT deleted GUI-side
    let trades = TickStore::default();
    let fs = Mutex::default();

    sync(&mut st, &snapshot, &spawned, &hidden, &trades, &fs);

    assert_eq!(st.charts["binance:BTCUSDT@1m"].bars.len(), 1, "spawned + not hidden folds");
    assert_eq!(st.charts["binance:ETHUSDT@1m"].bars.len(), 0, "hidden is skipped");
    assert_eq!(st.charts["binance:SOLUSDT@1m"].bars.len(), 0, "unspawned is skipped");
    assert_eq!(st.last_sequence, 1, "the seq is still recorded as folded");
}

/// "One drain, N consumers": a tick/volume aggregator and an orderflow aggregator on the
/// SAME `(venue, symbol)` both see the same batch — the tape is drained once per pair, not
/// once per consumer (which would give the second consumer nothing).
#[test]
fn one_drain_feeds_both_the_tickvol_and_the_orderflow_aggregator_on_a_pair() {
    let snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let mut st = State::default();
    st.charts.insert("binance:BTCUSDT@2t".to_string(), state::ChartState::default());
    st.charts.insert("binance:BTCUSDT@1m".to_string(), chart_with_ots(&[1_000]));
    st.tick_volume_aggregators.insert(
        "binance:BTCUSDT@2t".to_string(),
        (
            "binance".to_string(),
            "BTCUSDT".to_string(),
            TickVolAgg::new(&BarKind::Bars(BarInterval::Trades(2)))
                .expect("2t is an aggregator kind"),
        ),
    );
    st.orderflow_aggregators.insert(
        "binance:BTCUSDT@1m".to_string(),
        ("binance".to_string(), "BTCUSDT".to_string(), OrderflowAgg::new(0.5)),
    );

    let trades = TickStore::default();
    trades.push("binance", &trade("BTCUSDT", 2_000, 10.0, 2.0));
    trades.push("binance", &trade("BTCUSDT", 2_001, 10.0, 2.0));
    let fs = Mutex::default();

    sync(
        &mut st,
        &snapshot,
        &keys(&["binance:BTCUSDT@2t", "binance:BTCUSDT@1m"]),
        &HashSet::new(),
        &trades,
        &fs,
    );

    assert_eq!(
        st.tick_volume_aggregators["binance:BTCUSDT@2t"].2.closed.len(),
        1,
        "tick/vol saw both trades"
    );
    assert_eq!(
        of_total(&st.orderflow_aggregators["binance:BTCUSDT@1m"].2),
        4.0,
        "orderflow saw the SAME two trades"
    );
}

/// A core fault outranks the feed-status line, as an `Error`; with no fault the status mirrors the
/// feed's, state and words.
#[test]
fn status_shows_the_core_fault_when_set_and_the_feed_status_otherwise() {
    use vike_model::feed_status::DataClientConnectionState::{Connected, Error};
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let mut st = State::default();
    let trades = TickStore::default();
    let fs = Mutex::new(DataClientStatus::new(Connected, "binance: connected"));

    sync(&mut st, &snapshot, &HashSet::new(), &HashSet::new(), &trades, &fs);
    assert_eq!(st.status, DataClientStatus::new(Connected, "binance: connected"));

    snapshot.fault = Some("handler panicked".to_string());
    sync(&mut st, &snapshot, &HashSet::new(), &HashSet::new(), &trades, &fs);
    assert_eq!(st.status, DataClientStatus::new(Error, "CORE FAULT: handler panicked"));
}

/// ⚠ **C-1 of the node-bracket Task 3 review: the status LINE cannot carry a refusal; the control
/// segment's latch can.** `vike-desktop`'s `App::ui` runs this fold first, which ENDS with the
/// unconditional status write above (outside the `seq` gate), then paints the strip, then runs the
/// command dispatch. A refusal the dispatch wrote into the status line was therefore rewritten at
/// the start of the next frame, before any strip painted it: it showed for zero frames, and a
/// TP/SL click against a node that predates `bracket` still left nothing on screen.
///
/// **What this test pins, and what it does not.** It drives that frame order with the REAL fold
/// and pins three things: `send_to_backend` hands a client-side refusal to its `latch` closure
/// rather than dropping it; the status line CANNOT carry it (the second fold rewrites it, which is
/// the trap round 0 fell into); and the control segment's REAL renderer (`access_line`)
/// shows the latched line whole. ⚠ Its "survives" half asserts on a LOCAL `Option` the fold has no
/// way to reach, so it cannot fail for the reason its name gives — it proves the renderer, not the
/// survival. Two other pins carry the rest:
/// * that the SHELL actually latches on the handle — `CommandDispatch::send` passing
///   `|line| ctrl.latch_client_refusal(line)`, and the shell never writing a refusal into
///   `app.status` — is a text needle over the CI-excluded `vike-desktop` shell
///   (`crates/vike-desktop/tests/app_local_core_gate.rs`'s
///   `the_shell_latches_a_client_refusal_on_the_handle_and_never_into_the_status_line`);
/// * that the HANDLE keeps a latched line until it is dismissed is
///   `crates/vike-tradehub-client/tests/strategy_verbs.rs`'s
///   `a_client_side_refusal_latches_until_dismissed_and_a_node_refusal_replaces_it`.
#[test]
fn a_client_side_refusal_survives_the_next_frames_status_rewrite() {
    use crate::backend::tradehub_control::{BackendAccess, access_line, send_to_backend};
    use vike_tradehub_client::ControlRejected;

    let snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let mut st = State::default();
    let trades = TickStore::default();
    let fs = Mutex::new(DataClientStatus::new(
        vike_model::feed_status::DataClientConnectionState::Connected,
        "binance: connected",
    ));
    let bracket = vike_execution::Command::Order(vike_model::OrderIntent::Bracket(Box::new(
        vike_model::OrderBracket {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT.P".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        },
    )));

    // Frame N: the fold, the strip, then the dispatch, refused client-side (no `bracket` word).
    sync(&mut st, &snapshot, &HashSet::new(), &HashSet::new(), &trades, &fs);
    let mut latched: Option<String> = None;
    send_to_backend(
        &bracket,
        &vike_order_sessions::test_support::table(),
        &snapshot,
        true,
        |_wire| Err::<(), _>(ControlRejected::UnsupportedByHub),
        |line| latched = Some(line),
    );
    let line = latched.clone().expect("the client's refusal is latched, never dropped");
    // The channel Task 3's first round used: the dispatch painted the line into the status line…
    st.status.text = line.clone();

    // Frame N+1, on the SAME seq: the fold rewrites the status line before the strip paints it.
    sync(&mut st, &snapshot, &HashSet::new(), &HashSet::new(), &trades, &fs);
    assert_eq!(st.status.text, "binance: connected", "a refusal in the status line is never seen");

    // …while the control segment the strip paints from the latch carries it, whole. (`latched` is
    // this test's stand-in for the handle's latch; that the handle keeps it is pinned elsewhere —
    // see this test's doc.)
    let segment = access_line(BackendAccess::Control, None, true, latched.as_deref(), false);
    assert!(segment.contains(&line) && segment.contains("upgrade the node"), "{segment}");
}

/// The whole fold over empty state is a genuine no-op — the property the "drain every frame"
/// fix (bug 3) rests on: an empty `tick_volume_aggregators`/`orderflow_aggregators` costs nothing, so running it unconditionally
/// is free.
#[test]
fn an_empty_frame_is_a_no_op() {
    let snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let mut st = State::default();
    let trades = TickStore::default();
    let fs = Mutex::default();
    sync(&mut st, &snapshot, &HashSet::new(), &HashSet::new(), &trades, &fs);
    assert!(
        st.charts.is_empty()
            && st.tick_volume_aggregators.is_empty()
            && st.orderflow_aggregators.is_empty()
    );
    assert_eq!(st.last_sequence, 0, "seq 0 == last_sequence 0 leaves the gate closed");
}

/// **THE DOUBLE-FOLD GUARD (split-plane B2)** — a series present in BOTH `snapshot.bars` and the
/// local tick path renders from exactly ONE source, decided by
/// `split_plane::series_render_source`. A tick-interval key (`"…@100t"`) is tape-rendered:
/// its chart folds from the `TickVolAgg` drain and the snapshot fold must SKIP a bar series a
/// (remote) snapshot publishes under that key — while a kline key in the same snapshot still
/// folds normally. Without the guard the same `ChartState` would be `sync`ed from two sources
/// in one frame, which is the exact bug class `clear_session_state`'s clear-list exists for.
#[test]
fn a_snapshot_bar_series_under_a_tick_interval_never_repaints_a_tape_rendered_chart() {
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.sequence = 1;
    snapshot.bars.insert(
        series_key("binance", "BTCUSDT", "100t"),
        series(&[flat_bar_unit_volume(1_000, 10.0), flat_bar_unit_volume(2_000, 11.0)]),
    );
    snapshot.bars.insert(
        series_key("binance", "BTCUSDT", "1m"),
        series(&[flat_bar_unit_volume(1_000, 10.0)]),
    );

    let mut st = State::default();
    st.charts.insert("binance:BTCUSDT@100t".to_string(), state::ChartState::default());
    st.charts.insert("binance:BTCUSDT@1m".to_string(), state::ChartState::default());
    st.tick_volume_aggregators.insert(
        "binance:BTCUSDT@100t".to_string(),
        (
            "binance".to_string(),
            "BTCUSDT".to_string(),
            vike_orderflow::tickvol::TickVolAgg::new(&BarKind::Bars(BarInterval::Trades(100)))
                .expect("tick agg"),
        ),
    );
    let spawned = keys(&["binance:BTCUSDT@100t", "binance:BTCUSDT@1m"]);
    let trades = TickStore::default();
    let fs = Mutex::default();

    sync(&mut st, &snapshot, &spawned, &HashSet::new(), &trades, &fs);

    assert_eq!(
        st.charts["binance:BTCUSDT@100t"].bars.len(),
        0,
        "the tick-interval chart is TAPE-rendered — snapshot bars under its key are skipped"
    );
    assert_eq!(
        st.charts["binance:BTCUSDT@1m"].bars.len(),
        1,
        "the kline series in the same snapshot still folds — the guard is per series"
    );
}
