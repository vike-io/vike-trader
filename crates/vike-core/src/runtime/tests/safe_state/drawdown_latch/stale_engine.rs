//! A STALE engine no longer blinds the drawdown latch: it is valued at its last known price.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- a STALE engine no longer blinds the latch: it is valued at its LAST KNOWN price (owner ruling 2026-10-25) ----
//
// A price-only engine holding a position whose price was older than the bound used to make the whole node's
// latch evaluation "unmeasurable", so the latch acted for NO account while one pump was quiet: over an FX
// weekend (the book closes Friday 22:00 UTC, OANDA's EURUSD stays Friday's) and in an open market with a dead
// pump (Dukascopy's USDJPY, no tick for two minutes, 2026-10-25 21:22 UTC: «price-only risk sweeps SKIP the
// dukascopy engine ... the margin call and the drawdown latch do not act on it»). The latch now values such an
// engine at the last price it had, says so ONCE per episode with the age, and keeps measuring; the MARGIN CALL
// still skips it (it must not liquidate on a stale price), and an engine on another network than its feed
// stays out of the curve.

/// How many price-only skip notes the core said of `venue`'s engine.
pub(super) fn skip_notes_of(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    venue: Venue,
) -> usize {
    skips_of(core, &PRICE_ONLY_SKIPS, venue).len()
}

/// ⚠ **THE FX WEEKEND.** Equity 100 000: OANDA (seed 20 000) is long 100 000 EURUSD at 1.0 on Friday's
/// 22:00 quote, Bybit (seed 80 000) is long 1 BTC at 80 000. On Saturday BTC is 56 000, 24 000 down, 24% of the
/// equity against a 20% latch, while OANDA's only price is a day old. The old rule called the whole curve
/// unmeasurable because of EURUSD and the latch stayed Active; now EURUSD is valued at Friday's price (flat)
/// and the latch trips on the Bybit loss. OANDA's margin call is still skipped, and said once.
#[test]
fn the_latch_trips_on_the_bybit_loss_while_oandas_price_is_fridays() {
    const FRIDAY_CLOSE: i64 = 1_000;
    const SATURDAY: i64 = 100_000_000;
    let mut core = two_leg_core(("oanda", "EURUSD"), ("bybit", "BTCUSDT"), (20_000.0, 80_000.0));
    set_position(&mut core.hot.engine, "oanda", "EURUSD", 100_000.0, 1.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Oanda, "EURUSD"),
        1.0,
        1.0001,
        FRIDAY_CLOSE,
    );
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "BTCUSDT", 1.0, 80_000.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "BTCUSDT"),
        56_000.0,
        56_001.0,
        SATURDAY - 5_000,
    );
    core.arm_boundary_timers(0);

    core.drive_due_timers(SATURDAY);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);
    assert_eq!(core.hot.extra_engines[0].1.trading_state, TradingState::Reducing, "…account-wide");
    let latch = latch_trip(&core);
    assert!(
        cents(&latch, "base") == "100000.00" && cents(&latch, "drawdown_percent") == "24.00",
        "{latch:?}"
    );
    assert_eq!(
        skip_notes_of(&core, Venue::Oanda),
        1,
        "the margin call's skip, said once: {:?}",
        core.hot.recent
    );
    assert!(core.hot.engine.client.submissions.is_empty(), "nothing liquidated off Friday's price");
    assert!(core.hot.extra_engines[0].1.client.submissions.is_empty());
}

/// ⚠ **THE DEAD PUMP IN AN OPEN MARKET.** Bybit (seed 99 900) is fresh and 30% down on 10 BTC-like units; okx
/// (seed 100) holds a position whose last price is ten minutes old and WOULD be a margin call at that price
/// (equity -900 against a maintenance of 450). The latch trips on the fresh loss (and counts okx at its last
/// known price too); the margin call skips okx, so nothing is liquidated off the stale number, and the skip
/// line carries the age.
#[test]
fn a_fresh_engines_loss_trips_the_latch_while_another_engines_price_is_ten_minutes_old() {
    const NOW: i64 = 700_000;
    let mut core = two_leg_core(("bybit", "BTCUSDT"), ("okx", "ETHUSDT"), (99_900.0, 100.0));
    set_position(&mut core.hot.engine, "bybit", "BTCUSDT", 10.0, 10_000.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "BTCUSDT"),
        7_000.0,
        7_001.0,
        NOW - 5_000,
    );
    set_position(&mut core.hot.extra_engines[0].1, "okx", "ETHUSDT", 100.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Okx, "ETHUSDT"),
        90.0,
        90.5,
        NOW - 600_000,
    );
    core.arm_boundary_timers(0);

    core.drive_due_timers(NOW);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);
    assert_eq!(core.hot.extra_engines[0].1.trading_state, TradingState::Reducing, "…account-wide");
    assert!(
        core.hot.extra_engines[0].1.client.submissions.is_empty(),
        "the margin call does not liquidate okx off a ten-minute-old price"
    );
    assert!(core.hot.engine.client.submissions.is_empty(), "bybit is healthy");
    // the latch clause IS the id (`SkipStaleLatch`), and the age is its own figure
    let okx = core.hot.extra_engines[0].1.route_key;
    let want = NoteCoreRisk::SkipStaleLatch {
        venue: Venue::Okx,
        route: okx,
        symbol: "ETHUSDT".into(),
        age_s: 600,
    };
    assert!(
        said_note(&core, NoteCoreRiskId::SkipStaleLatch.word()).contains(&want.error_code()),
        "the skip says what the latch does and how old the price is: {:?}",
        core.hot.recent
    );
}

/// **ONE WARN PER EPISODE, not per sweep.** A quiet engine across ten sweeps is one line in the ring and one
/// WARN in the log, naming the engine, the age and that the latch uses the last known value; a fresh quote ends
/// the episode and the next outage is a new one.
#[test]
#[tracing_test::traced_test]
fn a_stale_engine_is_said_once_per_episode_with_its_age() {
    let mut core = two_leg_core(("bybit", "BTCUSDT"), ("okx", "ETHUSDT"), (1_000.0, 1_000.0));
    set_position(&mut core.hot.extra_engines[0].1, "okx", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Okx, "ETHUSDT"),
        100.0,
        100.5,
        1,
    );
    core.arm_boundary_timers(0);
    let warns = |wanted: usize| {
        move |lines: &[&str]| {
            let got = lines.iter().filter(|l| l.contains("last known price")).count();
            if got == wanted { Ok(()) } else { Err(format!("{got} WARNs, wanted {wanted}")) }
        }
    };
    let mut now = 70_000;
    for _ in 0..6 {
        core.drive_due_timers(now);
        now += 30_100;
    }
    assert_eq!(skip_notes_of(&core, Venue::Okx), 1, "six sweeps, one line: {:?}", core.hot.recent);
    logs_assert(warns(1));
    let line = skips_of(&core, &PRICE_ONLY_SKIPS, Venue::Okx)[0];
    let (okx, age_s) = (core.hot.extra_engines[0].1.route_key, skip_age(&line));
    let symbol = "ETHUSDT".into();
    let want = NoteCoreRisk::SkipStaleLatch { venue: Venue::Okx, route: okx, symbol, age_s };
    assert_eq!(line, want.error_code(), "the age, ETHUSDT and the latch's last known price");

    // the pump comes back and STAYS up for the hold-down (an episode ends only after the engine has stayed
    // fresh for three clock intervals: a feed that gaps at the age bound is one episode, see
    // `risk_clock_polish.rs`), then goes quiet again: a NEW episode
    for _ in 0..5 {
        core.hot.extra_engines[0].1.price_board.set_quote(
            vike_model::InstrumentKey::new(vike_model::Venue::Okx, "ETHUSDT"),
            100.0,
            100.5,
            now - 1_000,
        );
        core.drive_due_timers(now);
        now += 30_100;
    }
    assert_eq!(
        skip_notes_of(&core, Venue::Okx),
        1,
        "fresh, still the one episode: {:?}",
        core.hot.recent
    );
    for _ in 0..4 {
        core.drive_due_timers(now);
        now += 30_100;
    }
    assert_eq!(skip_notes_of(&core, Venue::Okx), 2, "{:?}", core.hot.recent);
    logs_assert(warns(2));
}

/// **THE WARN SAYS ONLY WHAT IS TRUE** (third review, 5). The log line used to claim, whatever the config, that "the
/// drawdown latch values it at its last known price": with no `max_drawdown` there is no latch to value anything,
/// and an operator reading it would believe a loss limit was running. The ring line was already built from the
/// config; the WARN now is too. A configured latch is said (the test above pins its words), an absent one is not.
#[test]
#[tracing_test::traced_test]
fn the_stale_warn_claims_the_latch_only_when_a_latch_is_configured() {
    let mut core = two_leg_core(("bybit", "BTCUSDT"), ("okx", "ETHUSDT"), (1_000.0, 1_000.0));
    core.hot.config.max_drawdown = None;
    set_position(&mut core.hot.extra_engines[0].1, "okx", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Okx, "ETHUSDT"),
        100.0,
        100.5,
        1,
    );
    core.arm_boundary_timers(0);
    core.drive_due_timers(70_000);

    // said, and only as the plain id: the latch clause is `SkipStaleLatch`'s, the network's `SkipNetwork`'s
    let ring = skips_of(&core, &PRICE_ONLY_SKIPS, Venue::Okx);
    let plain = skips_of(&core, &[NoteCoreRiskId::SkipStale], Venue::Okx);
    assert!(!ring.is_empty() && plain == ring, "no latch is configured: {:?}", core.hot.recent);
    logs_assert(|lines: &[&str]| {
        let warns: Vec<&&str> =
            lines.iter().filter(|l| l.contains("holds a position whose price")).collect();
        match warns.as_slice() {
            [w] if w.contains("drawdown latch") || w.contains("last known price") => {
                Err(format!("the WARN claims a latch that is not configured: {w}"))
            }
            [_] => Ok(()),
            other => Err(format!("{} WARNs, wanted 1", other.len())),
        }
    });
}

/// **`PriceOnlySkip::Network` STAYS OUT OF THE CURVE.** An engine that trades a real network other than the one its feed
/// dials is phantom basis; it is excluded (its seed and its PnL) whether its price is fresh or stale. Here okx
/// is `demo` against a `live` feed and holds a 90% loss at a stale price: the latch stays Active. The control,
/// the same book on a paper account (no network), is valued at its last known price and trips.
#[test]
fn an_engine_on_another_network_stays_out_of_the_curve_even_when_it_is_stale() {
    use vike_model::AccountTier::{Demo, Live, Paper};
    let run = |tier| {
        let mut core = two_leg_core(("bybit", "BTCUSDT"), ("okx", "ETHUSDT"), (1_000.0, 1_000.0));
        core.hot.config.price_only.as_mut().expect("clock").price_source =
            [(vike_model::Venue::Okx, Live)].into_iter().collect();
        core.hot.extra_engines[0].1.tier = tier;
        set_position(&mut core.hot.extra_engines[0].1, "okx", "ETHUSDT", 10.0, 100.0);
        core.hot.extra_engines[0].1.price_board.set_quote(
            vike_model::InstrumentKey::new(vike_model::Venue::Okx, "ETHUSDT"),
            10.0,
            10.5,
            1,
        );
        core.arm_boundary_timers(0);
        core.drive_due_timers(70_000);
        core
    };
    let crossed = run(Demo);
    assert_eq!(crossed.hot.engine.trading_state, TradingState::Active, "{:?}", crossed.hot.recent);
    let okx = crossed.hot.extra_engines[0].1.route_key;
    let network = NoteCoreRisk::SkipNetwork { venue: Venue::Okx, route: okx };
    assert!(
        said_note(&crossed, NoteCoreRiskId::SkipNetwork.word()).contains(&network.error_code()),
        "{:?}",
        crossed.hot.recent
    );
    let paper = run(Paper);
    assert_eq!(paper.hot.engine.trading_state, TradingState::Reducing, "{:?}", paper.hot.recent);
}

/// **A STOPPED engine's frozen board does not blind the latch, and is not a "dead pump".** A stopped
/// account keeps its position (the operator's to close) and its board never moves again, so it always reads
/// stale. It is valued at its last known price (a loss is never forgiven by stopping the account) and is not
/// said as a skip: the stop was said when it happened. A stopped engine of a MOUNTED venue was already so;
/// a stopped PRICE-ONLY one made the whole evaluation unmeasurable for ever.
#[test]
fn a_stopped_price_only_engines_last_known_loss_counts_and_blinds_nothing() {
    let mut core = two_leg_core(("bybit", "BTCUSDT"), ("okx", "ETHUSDT"), (1_000.0, 1_000.0));
    core.hot.config.max_drawdown = Some(0.1);
    set_position(&mut core.hot.extra_engines[0].1, "okx", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Okx, "ETHUSDT"),
        70.0,
        70.5,
        1,
    ); // frozen at t=1
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1));
    core.arm_boundary_timers(0);
    core.drive_due_timers(70_000);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);
    assert_eq!(cents(&latch_trip(&core), "pnl"), "-300.00", "{:?}", core.hot.recent);
    assert_eq!(
        skip_notes_of(&core, Venue::Okx),
        0,
        "a stop is no dead pump: {:?}",
        core.hot.recent
    );
}
