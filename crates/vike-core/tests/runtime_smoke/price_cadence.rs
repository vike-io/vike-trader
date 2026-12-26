//! **Prices alone publish on the cadence, anything else at once** (owner «do», 2026-12-16;
//! `crates/vike-core/src/runtime/cold/run_loop.rs`'s `wait_for_due`): a burst of quotes on a pair whose price
//! moves a published figure publishes at most once per `snapshot_interval` and its last price within one interval of
//! its end with no further message, while a fill inside such a burst publishes at once. And a figure that flips on the
//! clock alone (`crates/vike-core/src/runtime/cold/publish.rs`'s `clock_flags_due_in`: an ended order's hour, a conversion
//! rate's staleness, a pending modify price) is published within one interval of falling due on a core that hears
//! nothing else.

use std::time::{Duration, Instant};

use super::*;
use crate::kit::handle::wait_for_within;

/// A spawned core on [`sim_engine`] holding one `BTCUSDT` long at 100 (so a quote of it moves the equity), each
/// publish's instant recorded by its `repaint` hook, on the price cadence `interval`.
fn held_core(interval: Duration) -> (vike_core::CoreHandle, Arc<Mutex<Vec<Instant>>>) {
    let mut engine = sim_engine();
    engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    let published = Arc::new(Mutex::new(Vec::new()));
    let at = Arc::clone(&published);
    let config = CoreConfig {
        snapshot_interval: interval,
        repaint: Some(Box::new(move || at.lock().unwrap().push(Instant::now()))),
        ..CoreConfig::default()
    };
    (spawn_core(engine, config), published)
}

/// One quote of `BTCUSDT` at `bid` (and ask), as a feed sends it.
fn send_quote(ticks: &vike_execution::TickSender, lane: vike_execution::TickLaneNo, bid: f64) {
    let quote = TickQuote {
        timestamp: 0,
        local_timestamp: 0,
        bid,
        ask: bid,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    ticks
        .quote(QuoteUpdate { venue: Venue::Sim, symbol: "BTCUSDT".into(), quote, lane })
        .expect("the core is up");
}

/// The held long's unrealized PnL in `snap` (one unit, opened at 100).
fn unrealized(snap: &vike_execution::CoreSnapshot) -> f64 {
    snap.positions.first().map_or(f64::NAN, |p| p.unrealized)
}

/// **A burst of prices publishes at most once a cadence, and its last price within one cadence of its end** with no
/// message after it: every two price publishes are at least `snapshot_interval` apart (a price publish waits for the
/// interval since the last publish ended), the burst publishes on the way (not only at its end), and the publish that
/// carries the burst's last price lands one interval after it at most (the bound below adds a loaded box's wake-up).
#[test]
fn a_price_burst_publishes_once_a_cadence_and_its_last_price_within_one() {
    let interval = CoreConfig::default().snapshot_interval;
    let (handle, published) = held_core(interval);
    let ticks = handle.tick_sender();
    let lane = ticks.pair_no(vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"));
    send_quote(&ticks, lane, 100.0);
    wait_for_within(&handle, Duration::from_secs(10), "the first quote's publish", |s| {
        unrealized(s) == 0.0
    });
    let before = published.lock().unwrap().len();

    const QUOTES: usize = 800;
    let burst = Instant::now();
    let last = |i: usize| 100.0 + i as f64 * 0.01;
    for i in 1..=QUOTES {
        send_quote(&ticks, lane, last(i));
        std::thread::sleep(Duration::from_micros(250));
    }
    let ended = Instant::now();
    let want = last(QUOTES) - 100.0;
    wait_for_within(&handle, Duration::from_secs(10), "the burst's last price", |s| {
        (unrealized(s) - want).abs() < 1e-9
    });
    let times = published.lock().unwrap().clone();
    handle.shutdown_and_join();

    let in_burst: Vec<Instant> = times[before..].iter().copied().filter(|&t| t <= ended).collect();
    let carried = *times[before..].iter().rfind(|&&t| t >= ended).unwrap_or(&ended);
    for pair in times[before.saturating_sub(1)..].windows(2) {
        assert!(pair[1] - pair[0] >= interval, "two price publishes {:?} apart", pair[1] - pair[0]);
    }
    let lasted = ended - burst;
    let most = (lasted.as_nanos() / interval.as_nanos()) as usize + 2;
    assert!(
        in_burst.len() <= most,
        "{} publishes in a {lasted:?} burst: at most one per {interval:?}",
        in_burst.len()
    );
    assert!(
        in_burst.len() >= 2,
        "the burst publishes on the way: {} in {lasted:?}",
        in_burst.len()
    );
    let late = carried.saturating_duration_since(ended);
    println!(
        "price cadence: {} publishes in {lasted:?}, last price out {late:?} after the burst",
        in_burst.len()
    );
    assert!(late <= interval + Duration::from_millis(250), "the last price waited {late:?}");
}

/// **A fill inside a price burst publishes at once**, the burst's prices with it: on a cadence of five seconds the
/// burst publishes nothing after its first quote, and the fill's publish lands long before the cadence would.
#[test]
fn a_fill_inside_a_price_burst_publishes_at_once() {
    let (handle, published) = held_core(Duration::from_secs(5));
    let ticks = handle.tick_sender();
    let lane = ticks.pair_no(vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"));
    send_quote(&ticks, lane, 100.0);
    wait_for_within(&handle, Duration::from_secs(10), "the first quote's publish", |s| {
        unrealized(s) == 0.0
    });
    let before = published.lock().unwrap().len();
    for i in 1..=100 {
        send_quote(&ticks, lane, 100.0 + f64::from(i));
        std::thread::sleep(Duration::from_micros(250));
    }
    assert_eq!(
        published.lock().unwrap().len(),
        before,
        "PREMISE: prices alone wait for the cadence"
    );

    let sent = Instant::now();
    handle.event_sender().blocking_send(Event::Fill(fill("mid-burst", 1.0, 200.0))).unwrap();
    let snap = wait_for_within(&handle, Duration::from_secs(4), "the fill's publish", |s| {
        s.positions.first().is_some_and(|p| p.size == 2.0)
    });
    let took = sent.elapsed();
    handle.shutdown_and_join();
    assert!(took < Duration::from_secs(1), "the fill waited {took:?}");
    // two units at an average of 150, valued at the burst's last price, 200
    assert!(
        (unrealized(&snap) - 100.0).abs() < 1e-9,
        "the burst's last price rides with it: {snap:?}"
    );
}

// ---- a figure that flips on the clock alone is published when it falls due ---------------------------------------

/// The epoch the flag tests' clock starts at.
const CLOCK_T0: i64 = 1_800_000_000_000;

/// How late past its due time a clock flag may be published: one cadence, and a loaded box's wake-up.
const FLAG_SLACK_MS: i64 = 250;

/// A core clock that runs with the wall from [`CLOCK_T0`], moved ahead by [`Self::jump`] (what the core reads as its
/// clock and what the test reads the flag's due time against: one clock).
#[derive(Clone)]
struct JumpingClock {
    started: Instant,
    jump: Arc<std::sync::atomic::AtomicI64>,
}

impl JumpingClock {
    fn new() -> Self {
        JumpingClock { started: Instant::now(), jump: Arc::default() }
    }

    fn now(&self) -> i64 {
        CLOCK_T0 + self.jump.load(Ordering::Relaxed) + self.started.elapsed().as_millis() as i64
    }

    /// Move the clock ahead by `ms`.
    fn jump(&self, ms: i64) {
        self.jump.fetch_add(ms, Ordering::Relaxed);
    }

    fn config(&self) -> CoreConfig {
        let clock = self.clone();
        CoreConfig { clock: Box::new(move || clock.now()), ..CoreConfig::default() }
    }
}

/// One bare fill of `BTCUSDT`, `n`-th: something that marks the core dirty, so it publishes (and judges its clock flags)
/// at once.
fn poke(handle: &vike_core::CoreHandle, n: u32) {
    handle
        .event_sender()
        .blocking_send(Event::Fill(fill(&format!("poke-{n}"), 1.0, 100.0)))
        .unwrap();
    let held = f64::from(n);
    crate::kit::handle::wait_for(handle, "the poke's publish", |s| {
        s.positions.iter().any(|p| p.symbol == "BTCUSDT" && p.size == held)
    });
}

/// With NOTHING sent, wait until `flipped` holds on the published snapshot, and how far past `due` (on `clock`) it
/// was first seen.
fn late_past(
    handle: &vike_core::CoreHandle,
    clock: &JumpingClock,
    due: i64,
    what: &str,
    flipped: impl Fn(&vike_execution::CoreSnapshot) -> bool,
) -> i64 {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !flipped(&handle.snapshot()) {
        assert!(Instant::now() < deadline, "{what} never published on a core that hears nothing");
        std::thread::sleep(Duration::from_millis(1));
    }
    let late = clock.now() - due;
    println!("clock flag `{what}`: published {late} ms past its due time");
    late
}

/// **An ended order leaves the published list when its hour runs out, on a core that hears nothing after**
/// (`OrderWindows::sweep_due`). The clock jumps to 300 ms short of the sweep, one poke publishes, then nothing comes:
/// the sweep is published within one cadence of falling due.
#[test]
fn an_ended_orders_hour_is_published_when_it_runs_out_on_a_quiet_core() {
    let clock = JumpingClock::new();
    let mut engine = sim_engine();
    let request = OrderRequest {
        order_client_id: key("ended-1"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    let mut order = vike_model::OrderRecord::new(request);
    order.status = OrderStatus::Filled;
    engine.registry.insert(key("ended-1"), order);
    let handle = spawn_core(engine, clock.config());
    poke(&handle, 1);
    let ended_at = clock.now();
    let listed = |s: &vike_execution::CoreSnapshot| {
        s.orders.iter().any(|o| o.order_client_id == key("ended-1"))
    };
    assert!(listed(&handle.snapshot()), "PREMISE: the ended order is published within its hour");
    // the hour and the sweep's minute (`order_window.rs`' `ENDED_ORDER_SWEEP_MS`, crate-private)
    let sweep = vike_core::snapshot::ENDED_ORDER_PUBLISH_MS + 60_000;
    clock.jump(sweep - 300);
    poke(&handle, 2);
    assert!(listed(&handle.snapshot()), "PREMISE: 300 ms short of the sweep it is still published");
    let late =
        late_past(&handle, &clock, ended_at + sweep, "the ended order's sweep", |s| !listed(s));
    handle.shutdown_and_join();
    let interval = CoreConfig::default().snapshot_interval.as_millis() as i64;
    assert!(late <= interval + FLAG_SLACK_MS, "the sweep was published {late} ms late");
}

/// **A conversion rate's staleness is published when it falls due, on a core that hears nothing after**
/// (`Account::quote_rate_flips_after`). A rate fresh for 500 ms more, one poke publishes it fresh, then nothing comes:
/// the stale verdict is published within one cadence of the window running out.
#[test]
fn a_conversion_rates_staleness_is_published_when_it_falls_due_on_a_quiet_core() {
    let clock = JumpingClock::new();
    let mut engine = sim_engine();
    engine.quote_asset = vike_model::Asset::USD;
    engine.now_ms = clock.now();
    let as_of = clock.now() - vike_execution::DEFAULT_QUOTE_RATE_TTL_MS + 500;
    let admission: vike_execution::SymbolAdmission = serde_json::from_value(serde_json::json!({
        "route_key": engine.route_key,
        "symbol": "FXQ0",
        "grid": {"tick_size": 0.01, "lot_size": 0.0001},
        "initial_mark": 100.0,
        "quote_currency": "JPY",
        "quote_rate": 1.0 / 150.0,
        "rate_as_of_ms": as_of,
    }))
    .expect("a SymbolAdmission");
    assert_eq!(engine.admit_symbol(&admission), vike_execution::AdmitOutcome::Admitted);
    let handle = spawn_core(engine, clock.config());
    poke(&handle, 1);
    let stale = |s: &vike_execution::CoreSnapshot| {
        s.portfolio.venues.first().and_then(|v| v.quote_rates.first()).is_some_and(|r| r.stale)
    };
    assert!(!stale(&handle.snapshot()), "PREMISE: the rate is published fresh");
    let due = as_of + vike_execution::DEFAULT_QUOTE_RATE_TTL_MS + 1;
    let late = late_past(&handle, &clock, due, "the rate's staleness", stale);
    handle.shutdown_and_join();
    let interval = CoreConfig::default().snapshot_interval.as_millis() as i64;
    assert!(late <= interval + FLAG_SLACK_MS, "the staleness was published {late} ms late");
}

/// **A clock that stands short of a flag publishes nothing at the flag's deadline**
/// (`crates/vike-core/src/runtime/cold/publish.rs`'s `clock_flag_flipped`): the deadline reads the clock, and a reading short
/// of the flag's instant is no publish. So a test that steps its clock, sends one message and takes the next `sequence`
/// as that message's publish (`crates/vike-core/tests/wiring/quote_rates.rs`'s `advance`) never gets one the deadline
/// built on the clock before the step. A rate goes stale 2 ms after the poke's publish on a clock that never moves;
/// every publish records how many clock reads came before it.
#[test]
fn a_standing_clock_short_of_a_flag_publishes_nothing_at_its_deadline() {
    use std::sync::atomic::AtomicU64;
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let mut engine = sim_engine();
    engine.quote_asset = vike_model::Asset::USD;
    engine.now_ms = CLOCK_T0;
    let admission: vike_execution::SymbolAdmission = serde_json::from_value(serde_json::json!({
        "route_key": engine.route_key,
        "symbol": "FXQ0",
        "grid": {"tick_size": 0.01, "lot_size": 0.0001},
        "initial_mark": 100.0,
        "quote_currency": "JPY",
        "quote_rate": 1.0 / 150.0,
        "rate_as_of_ms": CLOCK_T0 - vike_execution::DEFAULT_QUOTE_RATE_TTL_MS + 1,
    }))
    .expect("a SymbolAdmission");
    assert_eq!(engine.admit_symbol(&admission), vike_execution::AdmitOutcome::Admitted);
    let reads = Arc::new(AtomicU64::new(0));
    // the clock reads before each publish, in publish order (`sequence` n is entry n - 1)
    let published = Arc::new(Mutex::new(Vec::<u64>::new()));
    let (counted, at) = (Arc::clone(&reads), Arc::clone(&reads));
    let record = Arc::clone(&published);
    let config = CoreConfig {
        clock: Box::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
            CLOCK_T0
        }),
        repaint: Some(Box::new(move || record.lock().unwrap().push(at.load(Ordering::Relaxed)))),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    poke(&handle, 1);
    let poked = handle.snapshot().sequence;
    until("the poke's publish never ran its hook", &|| {
        published.lock().unwrap().len() as u64 >= poked
    });
    let read = published.lock().unwrap()[poked as usize - 1];
    // the flag's deadline, 2 ms after that publish, reads the clock
    until("the flag's deadline never read the clock", &|| reads.load(Ordering::Relaxed) > read);
    poke(&handle, 2);
    let snap = handle.snapshot();
    handle.shutdown_and_join();
    assert_eq!(
        snap.sequence,
        poked + 1,
        "the second poke's publish is the only one after the first's"
    );
    let stale = snap.portfolio.venues.first().and_then(|v| v.quote_rates.first()).map(|r| r.stale);
    assert_eq!(stale, Some(false), "the clock never reached the flag");
}

/// **A pending modify price is dropped when it expires, on a core that hears nothing after**
/// (`Engine::pending_modify_expires_after`). A modify sent and never answered; the clock jumps to 300 ms short of its
/// expiry, one poke publishes it still pending, then nothing comes: its expiry is published within one cadence.
#[test]
fn a_pending_modify_price_is_dropped_when_it_expires_on_a_quiet_core() {
    use vike_execution::EventHandler;
    use vike_model::events::{OrderAccepted, OrderSubmitted};
    let clock = JumpingClock::new();
    let mut engine = sim_engine();
    let sent = clock.now();
    engine.now_ms = sent;
    let mut outbox = vike_execution::EventBusOutbox::default();
    let request = OrderRequest {
        order_client_id: key("c-1"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        ..Default::default()
    };
    engine.submit_order(&request, sent, &mut outbox);
    let submitted = OrderSubmitted { order_client_id: key("c-1"), timestamp: sent };
    engine.on_event(&Event::OrderSubmitted(submitted), &mut outbox);
    let accepted = OrderAccepted {
        order_client_id: key("c-1"),
        venue_order_id: Some("v".into()),
        timestamp: sent,
    };
    engine.on_event(&Event::OrderAccepted(accepted), &mut outbox);
    engine.modify_order_with_trigger(key("c-1"), None, Some(95.0), None, sent, &mut outbox);
    let handle = spawn_core(engine, clock.config());
    poke(&handle, 1);
    let pending = |s: &vike_execution::CoreSnapshot| {
        s.orders.iter().find(|o| o.order_client_id == key("c-1")).and_then(|o| o.pending_price)
    };
    assert_eq!(
        pending(&handle.snapshot()),
        Some(95.0),
        "PREMISE: the modify is published in flight"
    );
    let ttl = 30_000; // `vike_execution`'s `PENDING_MODIFY_TTL_MS`, crate-private
    clock.jump(ttl - 300);
    poke(&handle, 2);
    assert_eq!(pending(&handle.snapshot()), Some(95.0), "PREMISE: 300 ms short of its expiry");
    let late =
        late_past(&handle, &clock, sent + ttl + 1, "the modify's expiry", |s| pending(s).is_none());
    handle.shutdown_and_join();
    let interval = CoreConfig::default().snapshot_interval.as_millis() as i64;
    assert!(late <= interval + FLAG_SLACK_MS, "the expiry was published {late} ms late");
}
