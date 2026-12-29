//! The link dead-man's MARKET CLOCK (decision 0336): a key on a `SessionBounded` venue is armed while
//! its market is open and asleep while it is closed and for five minutes after the open. Every edge on
//! real UTC instants and no real clock: the latch (`DeadManLink`) for the pure rules, the core (dispatch
//! and `sweep_link_deadman`) where a cancel, a halt, an operator verb or a log line is the claim. Sweeps
//! run at the production cadence (grace / 2 = 60 s) where a test walks a span of time.

use super::*;
use vike_execution::link_deadman::DeadManLinkClock;
use vike_order_sessions::OrderSessions;
use vike_venues::link_deadman::{DeadManLinkSource, LINK_DEADMAN_REOPEN_GRACE};
use vike_venues::session::{FX_WEEK, US_EQUITY_REGULAR};

/// The production grace (`vike_config::DEFAULT_LINK_DEADMAN_GRACE_MS`).
const GRACE_MS: i64 = 120_000;
/// The production sweep cadence, grace / 2.
const SWEEP_MS: i64 = 60_000;
const EUR: &str = "EUR_USD";
const SRC: DeadManLinkSource = DeadManLinkSource::Venue;

/// Epoch ms of a UTC instant (the workspace's one civil-calendar math).
fn utc(y: i64, mo: u32, d: u32, h: i64, mi: i64, s: i64) -> i64 {
    vike_utility::calendar::days_from_civil(y, mo, d) * 86_400_000
        + h * 3_600_000
        + mi * 60_000
        + s * 1_000
}

/// The resolver the tradehub hands in, as a stand-in over two kept rows: an alpaca share
/// (`US_EQUITY_REGULAR`) and an FX pair (`FX_WEEK`); every other symbol, a coin included, states none.
fn calendar_of(
    _venue: Venue,
    symbol: vike_marketdata::Symbol,
) -> Option<vike_venues::SessionCalendar> {
    match symbol.as_str() {
        "AAPL" => Some(US_EQUITY_REGULAR),
        "EUR_USD" => Some(FX_WEEK),
        _ => None,
    }
}

/// A link dead-man config arming `armed`, with the market clock on `on_clock`.
fn config_on_clock(armed: &[Venue], on_clock: &[Venue]) -> DeadManLinkConfig {
    DeadManLinkConfig {
        grace: std::time::Duration::from_millis(GRACE_MS as u64),
        action: DeadManAction::CancelAllAndHalt,
        venues: armed.iter().copied().collect(),
        clock: Some(DeadManLinkClock {
            venues: on_clock.iter().copied().collect(),
            reopen_grace: LINK_DEADMAN_REOPEN_GRACE,
            symbol_calendar: Arc::new(calendar_of),
        }),
    }
}

/// The latch over oanda and alpaca on the clock, binance around the clock.
fn latch() -> DeadManLink {
    DeadManLink::new(&config_on_clock(
        &[Venue::Oanda, Venue::Alpaca, Venue::Binance],
        &[Venue::Oanda, Venue::Alpaca],
    ))
}

/// The one key most edges here move: oanda's pair, its own socket.
fn oanda_eur() -> (Venue, vike_marketdata::Symbol, DeadManLinkSource) {
    (Venue::Oanda, vike_marketdata::Symbol::new(EUR), SRC)
}

fn down(dm: &mut DeadManLink, venue: Venue, symbol: &str, source: DeadManLinkSource, t: i64) {
    dm.observe(venue, symbol.into(), source, FeedStatus::Disconnected, t);
}

fn up(dm: &mut DeadManLink, venue: Venue, symbol: &str, source: DeadManLinkSource, t: i64) {
    dm.observe(venue, symbol.into(), source, FeedStatus::Live, t);
}

/// One sweep, its trips as `(venue, symbol)`.
fn trips(dm: &mut DeadManLink, t: i64) -> Vec<(Venue, String)> {
    dm.check(t, &[]).into_iter().map(|trip| (trip.venue, trip.symbol.to_string())).collect()
}

/// Sweep every [`SWEEP_MS`] from `from` to `to`: the instant of the first sweep that trips.
fn first_trip(dm: &mut DeadManLink, from: i64, to: i64) -> Option<i64> {
    let mut t = from;
    while t <= to {
        if !dm.check(t, &[]).is_empty() {
            return Some(t);
        }
        t += SWEEP_MS;
    }
    None
}

/// The FX week's open on Sunday 2026-12-20 (EST: 17:00 New York is 22:00 UTC).
fn sunday_open() -> i64 {
    utc(2026, 12, 20, 22, 0, 0)
}

// ─────────────────────────────────── the latch: the four rules ───────────────────────────────────

/// **Open market: exactly today's switch.** An oanda pair disclosed down on a Wednesday trips at the first
/// sweep past the grace.
#[test]
fn an_open_market_trips_exactly_as_today() {
    let mut dm = latch();
    let t0 = utc(2026, 12, 16, 12, 0, 0);
    down(&mut dm, Venue::Oanda, EUR, SRC, t0);
    assert!(trips(&mut dm, t0 + GRACE_MS).is_empty(), "lag == grace is still inside it");
    assert_eq!(trips(&mut dm, t0 + GRACE_MS + 1), [(Venue::Oanda, EUR.to_string())]);
}

/// **A gap open at the Friday close is PARKED: neither tripped nor forgotten.** A stream the venue ends at
/// 21:59 (the close is 22:00 UTC in December) cannot trip at 22:01 every Friday; the link is remembered all
/// weekend, and Sunday's `Live` forgets it, so nothing trips at all.
#[test]
fn a_gap_open_at_the_friday_close_is_parked_not_tripped_nor_forgotten() {
    let mut dm = latch();
    down(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 18, 21, 59, 0));
    assert!(trips(&mut dm, utc(2026, 12, 18, 21, 59, 30)).is_empty(), "inside the grace, awake");
    assert!(dm.take_market_hours().asleep.is_empty());
    assert!(trips(&mut dm, utc(2026, 12, 18, 22, 0, 30)).is_empty(), "the close parks it");
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "…remembered down");
    assert!(!dm.is_down(Venue::Oanda, EUR, SRC), "…with no window");
    assert_eq!(dm.take_market_hours().asleep, [oanda_eur()]);
    assert_eq!(
        first_trip(&mut dm, utc(2026, 12, 18, 22, 1, 30), utc(2026, 12, 20, 22, 0, 30)),
        None,
        "no trip all weekend"
    );
    up(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 20, 22, 0, 40));
    assert!(!dm.is_dormant(Venue::Oanda, EUR, SRC), "the Live forgets it");
    assert_eq!(
        first_trip(&mut dm, utc(2026, 12, 20, 22, 1, 30), utc(2026, 12, 21, 0, 0, 30)),
        None
    );
    assert!(dm.take_market_hours().woke.is_empty(), "nothing woke down");
}

/// **A gap whose grace ran out BEFORE the close trips, even on a sweep after it**: the outage lasted the
/// grace while the market was open, and the sweep's timing (60 s apart) must not decide.
#[test]
fn a_gap_whose_grace_ran_out_before_the_close_trips_after_it() {
    let mut dm = latch();
    down(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 18, 21, 57, 0));
    assert_eq!(
        trips(&mut dm, utc(2026, 12, 18, 22, 0, 30)),
        [(Venue::Oanda, EUR.to_string())],
        "the deadline (21:59:00) was awake"
    );
}

/// **The open sleeps five minutes, then watches.** A link dropped at 22:02 on Sunday (inside the reopen
/// grace) is remembered; its `Live` a minute later forgets it. Without the `Live` it gets a fresh window at
/// the first sweep from 22:05 and trips one grace later: open + 5 min + grace, plus at most one sweep.
#[test]
fn the_open_sleeps_five_minutes_and_then_watches() {
    let mut dm = latch();
    down(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 20, 22, 2, 0));
    up(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 20, 22, 3, 0));
    assert_eq!(
        first_trip(&mut dm, utc(2026, 12, 20, 22, 3, 30), utc(2026, 12, 20, 23, 0, 0)),
        None
    );

    let mut dm = latch();
    down(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 20, 22, 2, 0));
    assert!(trips(&mut dm, utc(2026, 12, 20, 22, 4, 30)).is_empty());
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "still asleep at 22:04:30");
    assert!(trips(&mut dm, utc(2026, 12, 20, 22, 5, 30)).is_empty(), "awake: a fresh window");
    assert!(dm.is_down(Venue::Oanda, EUR, SRC));
    assert_eq!(dm.take_market_hours().woke, [oanda_eur()]);
    assert!(trips(&mut dm, utc(2026, 12, 20, 22, 7, 30)).is_empty(), "lag == grace");
    assert_eq!(trips(&mut dm, utc(2026, 12, 20, 22, 7, 31)), [(Venue::Oanda, EUR.to_string())]);
}

/// **A gap from the weekend is watched from the wake, never from its Saturday disclosure**: down since
/// Saturday 03:00 and never `Live`, it trips one grace after the first sweep past open + 5 min.
#[test]
fn a_link_down_since_saturday_is_watched_from_the_wake() {
    let mut dm = latch();
    down(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 19, 3, 0, 0));
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "a Disconnected while asleep opens no window");
    let tripped = first_trip(&mut dm, utc(2026, 12, 19, 3, 0, 30), utc(2026, 12, 21, 0, 0, 30));
    assert_eq!(
        tripped,
        Some(utc(2026, 12, 20, 22, 8, 30)),
        "woken 22:05:30, tripped a grace later"
    );
    assert_eq!(dm.take_market_hours().woke, [oanda_eur()], "said once");
}

/// **A holiday its venue PUBLISHED sleeps like a weekend** (RISK-5: `vike_venues::session::SESSION_CLOSURES`). New
/// Year's Day 2027 is a Friday the weekly row reads open: oanda's pair dropped at 15:00 UTC and never back is
/// remembered, trips nothing through the holiday and the weekend, and is watched from Sunday's open + 5 min like any
/// weekend gap; ig's the same. Each row is its venue's own: on Christmas Eve oanda closes FX at 16:59 New York (21:59
/// UTC) and ig at 22:00 UK, so a drop at 21:57 is parked on oanda (its deadline, 21:59, is closed) and trips on ig.
#[test]
fn a_published_holiday_sleeps_like_a_weekend() {
    let mut dm = latch();
    let t0 = utc(2027, 1, 1, 15, 0, 0);
    down(&mut dm, Venue::Oanda, EUR, SRC, t0);
    assert!(trips(&mut dm, t0 + GRACE_MS + 1).is_empty(), "New Year's Day: oanda's FX is closed");
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "…remembered down");
    let tripped = first_trip(&mut dm, t0 + 3 * SWEEP_MS, utc(2027, 1, 4, 0, 0, 0));
    assert_eq!(tripped, Some(utc(2027, 1, 3, 22, 8, 0)), "woken 22:05, tripped a grace later");

    let mut dm = DeadManLink::new(&config_on_clock(&[Venue::Ig], &[Venue::Ig]));
    down(&mut dm, Venue::Ig, EUR, SRC, t0);
    assert!(trips(&mut dm, t0 + GRACE_MS + 1).is_empty(), "New Year's Day: all of ig is closed");
    assert!(dm.is_dormant(Venue::Ig, EUR, SRC));

    let both = [Venue::Oanda, Venue::Ig];
    let mut dm = DeadManLink::new(&config_on_clock(&both, &both));
    let eve = utc(2026, 12, 24, 21, 57, 0);
    down(&mut dm, Venue::Oanda, EUR, SRC, eve);
    down(&mut dm, Venue::Ig, EUR, SRC, eve);
    assert_eq!(
        trips(&mut dm, utc(2026, 12, 24, 21, 59, 30)),
        [(Venue::Ig, EUR.to_string())],
        "ig's FX trades until 22:00 UK on Christmas Eve, oanda's closed at 21:59 UTC"
    );
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "oanda's gap is parked at its early close");
}

/// **Past a venue's last published closure a holiday is ARMED again**, and so is every holiday of a venue that
/// published none in the table (fxcm, ctrader, dukascopy): today's switch, pinned so the table's end is never read
/// as "no more holidays". The startup line names where each venue's closures end.
#[test]
fn past_the_published_closures_a_holiday_is_armed() {
    let t0 = utc(2027, 12, 24, 15, 0, 0);
    let mut dm = latch();
    down(&mut dm, Venue::Oanda, EUR, SRC, t0);
    assert_eq!(trips(&mut dm, t0 + GRACE_MS + 1), [(Venue::Oanda, EUR.to_string())]);

    let t0 = utc(2027, 1, 1, 15, 0, 0);
    let mut dm = DeadManLink::new(&config_on_clock(&[Venue::Fxcm], &[Venue::Fxcm]));
    down(&mut dm, Venue::Fxcm, EUR, SRC, t0);
    assert_eq!(trips(&mut dm, t0 + GRACE_MS + 1), [(Venue::Fxcm, EUR.to_string())]);
}

/// **No clock, or a venue outside it: today's switch.** A Saturday disconnect trips on a latch built with
/// `clock: None`, and on binance beside a clock that names only oanda and alpaca.
#[test]
fn no_clock_or_a_venue_outside_it_trips_on_a_saturday() {
    let t0 = utc(2026, 12, 19, 12, 0, 0);
    let mut config = config_on_clock(&[Venue::Oanda], &[Venue::Oanda]);
    config.clock = None;
    let mut dm = DeadManLink::new(&config);
    down(&mut dm, Venue::Oanda, EUR, SRC, t0);
    assert_eq!(trips(&mut dm, t0 + GRACE_MS + 1), [(Venue::Oanda, EUR.to_string())]);

    let mut dm = latch();
    down(&mut dm, Venue::Binance, "BTCUSDT", SRC, t0);
    assert_eq!(trips(&mut dm, t0 + GRACE_MS + 1), [(Venue::Binance, "BTCUSDT".to_string())]);
}

/// **Per SYMBOL, not per venue**: on a Saturday alpaca's coin (no calendar of its own) trips, its share
/// (`US_EQUITY_REGULAR`) is remembered and watched from Monday's open + 5 min (14:30 UTC in December). Each
/// key's calendar is asked ONCE.
#[test]
fn alpaca_sleeps_per_symbol_a_coin_never_a_share_at_night() {
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut config = config_on_clock(&[Venue::Alpaca], &[Venue::Alpaca]);
    let n = Arc::clone(&asked);
    config.clock.as_mut().expect("a clock").symbol_calendar = Arc::new(move |venue, symbol| {
        n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        calendar_of(venue, symbol)
    });
    let mut dm = DeadManLink::new(&config);
    let t0 = utc(2026, 12, 19, 12, 0, 0);
    down(&mut dm, Venue::Alpaca, "AAPL", SRC, t0);
    down(&mut dm, Venue::Alpaca, "BTC/USD", SRC, t0);
    assert_eq!(trips(&mut dm, t0 + GRACE_MS + 1), [(Venue::Alpaca, "BTC/USD".to_string())]);
    assert!(dm.is_dormant(Venue::Alpaca, "AAPL", SRC) && !dm.is_tripped(Venue::Alpaca, "AAPL"));
    let tripped = first_trip(&mut dm, t0 + 3 * SWEEP_MS, utc(2026, 12, 21, 16, 0, 0));
    assert_eq!(tripped, Some(utc(2026, 12, 21, 14, 38, 0)), "the share woke at 14:35");
    assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 2, "once per key");
}

/// **Daylight saving, exactly** (`is_open_civil`, never the union). Sunday 2026-03-08 is already summer
/// time at the open (21:00 UTC), so a 21:30 drop is awake and trips; Sunday 2026-11-01 is already winter
/// time (open 22:00 UTC), so the same drop is asleep; Friday 2026-07-10 closes at 21:00 UTC (EDT), so a drop
/// at 21:00:30 is asleep, where the union would still read it open and trip it.
#[test]
fn the_daylight_saving_edges_are_exact() {
    let mut dm = latch();
    let t0 = utc(2026, 3, 8, 21, 30, 0);
    down(&mut dm, Venue::Oanda, EUR, SRC, t0);
    assert_eq!(trips(&mut dm, t0 + GRACE_MS + 1), [(Venue::Oanda, EUR.to_string())]);

    let mut dm = latch();
    let t0 = utc(2026, 11, 1, 21, 30, 0);
    down(&mut dm, Venue::Oanda, EUR, SRC, t0);
    assert!(trips(&mut dm, t0 + GRACE_MS + 1).is_empty());
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "before the EST open: asleep");

    let mut dm = latch();
    let t0 = utc(2026, 7, 10, 21, 0, 30);
    assert!(FX_WEEK.is_open(t0) && !FX_WEEK.is_open_civil(t0), "the union is open an hour late");
    down(&mut dm, Venue::Oanda, EUR, SRC, t0);
    assert!(trips(&mut dm, t0 + GRACE_MS + 1).is_empty());
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "after the EDT close: asleep");
}

/// **Every source of a key obeys one clock**: the trade link and the datahub link of a sleeping key are
/// remembered, not windows.
#[test]
fn the_hub_links_of_a_sleeping_key_are_remembered() {
    let mut dm = latch();
    let t0 = utc(2026, 12, 19, 12, 0, 0);
    for source in [DeadManLinkSource::TradeLink, DeadManLinkSource::StrategyLink] {
        down(&mut dm, Venue::Oanda, EUR, source, t0);
        assert!(dm.is_dormant(Venue::Oanda, EUR, source) && !dm.is_down(Venue::Oanda, EUR, source));
    }
    assert!(trips(&mut dm, t0 + 10 * GRACE_MS).is_empty());
}

/// **Idle wins, as today**: an idle price-only venue parks its TRIPPED window too and is released, with
/// the clock on (`check`'s idle list is read before the clock).
#[test]
fn an_idle_price_only_venue_still_parks_a_tripped_window_and_releases() {
    let mut dm = latch();
    down(&mut dm, Venue::Oanda, EUR, SRC, utc(2026, 12, 18, 21, 47, 30));
    assert_eq!(trips(&mut dm, utc(2026, 12, 18, 21, 50, 0)).len(), 1);
    dm.record_halt(Venue::Oanda, 0, TradingState::Active);
    assert!(dm.check(utc(2026, 12, 19, 12, 0, 0), &[Venue::Oanda]).is_empty());
    assert!(dm.is_dormant(Venue::Oanda, EUR, SRC), "parked, the fact kept");
    assert_eq!(dm.take_recovered().len(), 1, "…and the venue released");
}

/// ⚠ **SYNTHETIC — not a recording.** No OANDA weekend has been captured (decision 0336: the capture rides
/// the next deploy). These are the lines a quote stream of `crates/bridges/oanda/src/feed/mod.rs`'s `OandaBus` would
/// disclose on the 2026-12-18/20 instants if OANDA ended the pricing stream at the close and refused it
/// until the open: `Stale` behind heartbeats with no fresh price, ONE `GapStart` on the stream's error
/// (`enter_gap` dedupes the failed reopens after it), a `Live` on the first price after the open (the pair's last
/// price, which OANDA sends on an open), and `Stale` again until a fresh one prints. Replace with the recorded lines.
fn oanda_weekend_synthetic() -> Vec<(i64, FeedStatus)> {
    vec![
        (utc(2026, 12, 18, 21, 55, 0), FeedStatus::Stale),
        (utc(2026, 12, 18, 21, 59, 58), FeedStatus::Disconnected),
        (utc(2026, 12, 20, 22, 0, 4), FeedStatus::Live),
        (utc(2026, 12, 20, 22, 0, 4), FeedStatus::Stale),
        (utc(2026, 12, 20, 22, 0, 9), FeedStatus::Live),
    ]
}

/// The transcript replayed through the latch with sweeps every 60 s from Friday 21:50:30 to Monday 00:00:30:
/// the first trip's instant, if any.
fn replay(lines: &[(i64, FeedStatus)]) -> Option<i64> {
    let mut dm = latch();
    let (mut t, end) = (utc(2026, 12, 18, 21, 50, 30), utc(2026, 12, 21, 0, 0, 30));
    let mut next = lines.iter().peekable();
    while t <= end {
        while let Some(&&(at, status)) = next.peek().filter(|(at, _)| *at <= t) {
            dm.observe(Venue::Oanda, EUR.into(), SRC, status, at);
            next.next();
        }
        if !dm.check(t, &[]).is_empty() {
            return Some(t);
        }
        t += SWEEP_MS;
    }
    None
}

/// **The oanda weekend** (synthetic transcript above): no trip; with the `Live` after the open deleted, a
/// trip at open + 5 min + grace (within one sweep); with a disconnect a minute before the close and no
/// `Live`, no trip until the wake.
#[test]
fn the_oanda_weekend_transcript_trips_only_on_a_link_that_never_comes_back() {
    let weekend = oanda_weekend_synthetic();
    assert_eq!(replay(&weekend), None, "an ordinary weekend trips nothing");

    let no_live: Vec<_> =
        weekend.iter().copied().filter(|(_, status)| *status != FeedStatus::Live).collect();
    let tripped = replay(&no_live).expect("a link that never comes back trips");
    let due = sunday_open() + LINK_DEADMAN_REOPEN_GRACE.as_millis() as i64 + GRACE_MS;
    assert!(due < tripped && tripped <= due + 2 * SWEEP_MS, "{tripped} vs {due}");

    let at_close = [(utc(2026, 12, 18, 21, 59, 0), FeedStatus::Disconnected)];
    assert!(replay(&at_close).is_some_and(|t| t > sunday_open() + 5 * 60_000));
}

// ───────────────────────────── the core: cancels, halts, the operator, the lines ─────────────────────

/// A core whose primary engine is `primary` (on the clock) and whose sibling is binance (around the clock).
fn clock_core(primary: Venue) -> (CoreThread<RecordingClient<OrderSessions>>, StepClock) {
    core_with_venues(
        CoreConfig {
            link_deadman: Some(config_on_clock(&[primary, Venue::Binance], &[primary])),
            ..Default::default()
        },
        primary,
        Venue::Binance,
    )
}

/// A status of `symbol` on `venue` through the REAL dispatch arm at `now`.
fn feed_symbol(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    clock: &StepClock,
    (venue, symbol, stream): (Venue, &str, &str),
    status: FeedStatus,
    now: i64,
) {
    clock.store(now, std::sync::atomic::Ordering::Relaxed);
    c.dispatch(Ingest::StreamStatus(Box::new(StreamStatusUpdate {
        venue,
        symbol: symbol.into(),
        stream: StreamWord::from_word(stream).expect("a stream's word"),
        status,
    })));
}

/// **A trip before the close stays tripped all weekend**: oanda is halted at 21:50 on Friday and stays
/// `Halted` through the closed hours, binance trading on; Sunday's `Live` (the login at the open) releases it
/// at the next sweep. The close never releases a venue.
#[test]
fn a_trip_before_the_close_holds_the_venue_halted_until_its_link_is_back() {
    let (mut c, clock) = clock_core(Venue::Oanda);
    submit(&mut c, "oanda", "o1");
    feed_stream(
        &mut c,
        &clock,
        "oanda",
        "quotes",
        FeedStatus::Disconnected,
        utc(2026, 12, 18, 21, 47, 30),
    );
    c.sweep_link_deadman(utc(2026, 12, 18, 21, 50, 0));
    assert_eq!(c.hot.engine.client.cancels, ["o1".to_string()]);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    for t in
        [utc(2026, 12, 18, 22, 0, 30), utc(2026, 12, 19, 12, 0, 0), utc(2026, 12, 20, 21, 59, 0)]
    {
        c.sweep_link_deadman(t);
        assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "sleep never undoes a trip");
    }
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Active, "binance trades on");
    feed_stream(&mut c, &clock, "oanda", "quotes", FeedStatus::Live, utc(2026, 12, 20, 22, 0, 10));
    c.sweep_link_deadman(utc(2026, 12, 20, 22, 0, 30));
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "its own Live releases it");
}

/// **The close parks a gap with ONE line, and nothing is cancelled**: a gap at 21:59 Friday logs
/// `LINK DEAD-MAN ASLEEP with a link down` at the first sweep after the close and pulls no order.
#[traced_test]
#[test]
fn the_close_parks_a_gap_says_so_once_and_cancels_nothing() {
    let (mut c, clock) = clock_core(Venue::Oanda);
    submit(&mut c, "oanda", "o1");
    feed_stream(
        &mut c,
        &clock,
        "oanda",
        "quotes",
        FeedStatus::Disconnected,
        utc(2026, 12, 18, 21, 59, 0),
    );
    c.sweep_link_deadman(utc(2026, 12, 18, 22, 0, 30));
    c.sweep_link_deadman(utc(2026, 12, 19, 12, 0, 0));
    assert!(c.hot.engine.client.cancels.is_empty(), "no trip at the close");
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
    assert!(logs_contain(
        "LINK DEAD-MAN ASLEEP with a link down: oanda's market closed while BTCUSDT [Venue] was down"
    ));
}

/// ⚠ **A REFUSED lane never trips, a real drop beside it does** (decision 0336): on an open market (a Wednesday) a
/// pair the venue refused is disclosed as the bridges disclose a refusal now (`Stale`: ig's `refused_says`, oanda's
/// `answered_says`), which never opens a window however long it lasts, while a socket of the same venue that really
/// drops is a `GapStart` and trips at the grace, cancelling and halting the venue. A typo is not a venue halt.
#[test]
fn a_refused_lane_never_trips_and_a_real_drop_beside_it_does() {
    let (mut c, clock) = clock_core(Venue::Oanda);
    submit(&mut c, "oanda", "o1");
    let t0 = utc(2026, 12, 16, 12, 0, 0);
    let refused =
        vike_model::StreamStatus::Stale { newest_data_timestamp_ms: t0, now_ms: t0 }.feed_status();
    feed_symbol(&mut c, &clock, (Venue::Oanda, "XAU_TYPO", "quotes"), refused, t0);
    c.sweep_link_deadman(t0 + 10 * GRACE_MS);
    assert!(c.hot.engine.client.cancels.is_empty(), "a refusal is no link outage, however long");
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);

    let t1 = t0 + 11 * GRACE_MS;
    let dropped = vike_model::StreamStatus::GapStart { at_timestamp_ms: t1 }.feed_status();
    feed_symbol(&mut c, &clock, (Venue::Oanda, EUR, "quotes"), dropped, t1);
    c.sweep_link_deadman(t1 + GRACE_MS + 1);
    assert_eq!(c.hot.engine.client.cancels, ["o1".to_string()], "the real drop trips");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(ldm.is_tripped(Venue::Oanda, EUR) && !ldm.is_tripped(Venue::Oanda, "XAU_TYPO"));
}

/// **Per symbol on the core**: alpaca's coin trips on a Saturday and halts the venue, its share's
/// orders with it (one exchange fact, decision 0038), while the share's own gap is only remembered.
#[test]
fn an_alpaca_coin_trip_halts_the_venue_while_its_shares_gap_sleeps() {
    let (mut c, clock) = clock_core(Venue::Alpaca);
    submit(&mut c, "alpaca", "a1");
    let t0 = utc(2026, 12, 19, 12, 0, 0);
    feed_symbol(&mut c, &clock, (Venue::Alpaca, "AAPL", "quotes"), FeedStatus::Disconnected, t0);
    feed_symbol(&mut c, &clock, (Venue::Alpaca, "BTC/USD", "quotes"), FeedStatus::Disconnected, t0);
    c.sweep_link_deadman(t0 + GRACE_MS + 1);
    assert_eq!(c.hot.engine.client.cancels, ["a1".to_string()], "the venue's book is pulled");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "…and the venue halted");
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(ldm.is_tripped(Venue::Alpaca, "BTC/USD"));
    assert!(ldm.is_dormant(Venue::Alpaca, "AAPL", SRC) && !ldm.is_tripped(Venue::Alpaca, "AAPL"));
}

/// **The operator, while closed**: a venue tripped before the close with a second link remembered down
/// refuses `resume-venue` (both links named down); `--force` releases it, and the restarted window sleeps
/// until the wake, then trips again on a link that never came back.
#[test]
fn resume_venue_refuses_while_a_link_is_remembered_down_and_force_releases() {
    let (mut c, clock) = clock_core(Venue::Oanda);
    submit(&mut c, "oanda", "o1");
    feed_stream(
        &mut c,
        &clock,
        "oanda",
        "quotes",
        FeedStatus::Disconnected,
        utc(2026, 12, 18, 21, 47, 30),
    );
    c.sweep_link_deadman(utc(2026, 12, 18, 21, 50, 0));
    feed_stream(
        &mut c,
        &clock,
        "oanda",
        "gateway-trade",
        FeedStatus::Disconnected,
        utc(2026, 12, 18, 21, 59, 30),
    );
    c.sweep_link_deadman(utc(2026, 12, 18, 22, 0, 30));
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(
        ldm.is_dormant(Venue::Oanda, SYMBOL, DeadManLinkSource::TradeLink),
        "parked at the close"
    );
    assert_eq!(ldm.down_links(Venue::Oanda).len(), 2, "{:?}", ldm.down_links(Venue::Oanda));

    resume(&mut c, &clock, "oanda", false, utc(2026, 12, 19, 12, 0, 0));
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "refused");
    assert_eq!(refused_for(&c, RefusalCoreVenueResumeId::LinkDown).len(), 1);

    resume(&mut c, &clock, "oanda", true, utc(2026, 12, 19, 12, 1, 0));
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "forced");
    c.sweep_link_deadman(utc(2026, 12, 19, 12, 2, 0));
    c.sweep_link_deadman(utc(2026, 12, 19, 18, 0, 0));
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "the restarted window sleeps");
    c.sweep_link_deadman(utc(2026, 12, 20, 22, 5, 30));
    c.sweep_link_deadman(utc(2026, 12, 20, 22, 8, 30));
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "…and trips again after the wake");
}

/// **A core booted on a Saturday with its trade link down** (the latch keeps no journaled state): the
/// disclosure is remembered, nothing trips while closed, and the wake opens the window, says so once, and
/// trips a grace later.
#[traced_test]
#[test]
fn a_core_booted_on_a_saturday_with_a_link_down_trips_only_after_the_wake() {
    let (mut c, clock) = clock_core(Venue::Oanda);
    submit(&mut c, "oanda", "o1");
    feed_stream(
        &mut c,
        &clock,
        "oanda",
        "gateway-trade",
        FeedStatus::Disconnected,
        utc(2026, 12, 19, 8, 0, 0),
    );
    for t in [utc(2026, 12, 19, 8, 2, 1), utc(2026, 12, 20, 22, 4, 30)] {
        c.sweep_link_deadman(t);
    }
    assert!(c.hot.engine.client.cancels.is_empty(), "nothing while closed");
    c.sweep_link_deadman(utc(2026, 12, 20, 22, 5, 30));
    assert!(c.hot.engine.client.cancels.is_empty(), "the wake opens the window");
    assert!(logs_contain(
        "LINK DEAD-MAN AWAKE with a link still down: oanda's market has been open 5 min and \
         BTCUSDT [TradeLink] is still down"
    ));
    c.sweep_link_deadman(utc(2026, 12, 20, 22, 8, 30));
    assert_eq!(c.hot.engine.client.cancels, ["o1".to_string()], "a grace after the wake");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
}
