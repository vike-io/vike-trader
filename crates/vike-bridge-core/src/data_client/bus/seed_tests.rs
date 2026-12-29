//! The seed budget's arithmetic at 300 books (the spec's §4.3: binance USDⓈ-M, the worst case: REST seeds of weight
//! 20 against a 2,400-per-minute cap), and the timed re-seed's schedule.

use std::time::Duration;

use vike_venues::venue_rate_limits::VenueRateLimitsMarket;

use super::*;

/// Binance USDⓈ-M's depth snapshot weight (`limit=1000`).
const WEIGHT: u32 = 20;
const ROW: Duration = Duration::from_secs(300);

/// The seeds of every book together get a quarter of the per-IP pool: 600 of USDⓈ-M's 2,400 a minute, 1,500 of spot's
/// 6,000; a pool whose row meters no weight gets no gate.
#[test]
fn the_seed_gate_is_a_quarter_of_the_pool() {
    assert_eq!(seed_budget_per_min("binance", VenueRateLimitsMarket::Perp, 25), Some(600));
    assert_eq!(seed_budget_per_min("binance", VenueRateLimitsMarket::Spot, 25), Some(1500));
    assert_eq!(seed_budget_per_min("aster", VenueRateLimitsMarket::Perp, 25), Some(600));
    assert_eq!(seed_budget_per_min("bybit", VenueRateLimitsMarket::Perp, 25), None);
}

/// **300 books hold under the cap.** The interval stretches from the row's 300 s to 600 s, so the average seed weight
/// is the gate's 600 a minute, a quarter of the 2,400 cap (today's code: 1,200 a minute, half the cap, in bursts of
/// 6,000 at a restart). The phases spread one restart's books over the interval: at most three seeds in a second and
/// 44 (880 weight) in any minute for these names, under the cap before the gate, which trims any minute to its 600.
#[test]
fn three_hundred_books_hold_under_the_binance_weight_cap() {
    let budget = seed_budget_per_min("binance", VenueRateLimitsMarket::Perp, 25);
    let interval = reseed_interval_ms(ROW, 300, WEIGHT, budget);
    assert_eq!(interval, 600_000, "the interval grows instead of the weight");
    let per_min = 300 * i64::from(WEIGHT) * 60_000 / interval;
    assert!(per_min <= 600, "{per_min} weight a minute");
    assert!(per_min * 4 <= 2400, "a quarter of the cap at most");

    // Every book started by one restart: each fires on its own phase, not together.
    let start = 1_800_000_000_000_i64;
    let mut dues: Vec<i64> = (0..300)
        .map(|i| {
            let symbol = format!("SYM{i}USDT.P");
            let due =
                next_reseed_ms(start, reseed_phase_ms("binance", &symbol, interval, 0), interval);
            assert!(due > start && due <= start + interval, "{symbol}: {due}");
            due
        })
        .collect();
    dues.sort_unstable();
    let mut per_second = std::collections::HashMap::<i64, u32>::new();
    for due in &dues {
        *per_second.entry(due / 1000).or_default() += 1;
    }
    let burst = per_second.values().copied().max().unwrap_or(0);
    assert!(burst <= 3, "{burst} seeds in one second");
    let minute = (0..dues.len())
        .map(|i| dues[i..].iter().take_while(|d| **d < dues[i] + 60_000).count())
        .max()
        .unwrap_or(0);
    assert!(minute * WEIGHT as usize <= 2400, "{minute} seeds in one minute: under the cap");

    // The gate itself: a minute's 600 is 30 seeds of 20, and the 31st waits.
    let gate = RateGate::new(600, Duration::from_secs(60));
    for _ in 0..30 {
        assert!(gate.try_proceed_cost(WEIGHT as usize));
    }
    assert!(!gate.try_proceed_cost(WEIGHT as usize), "the 31st seed of the minute waits");
    // At three books the row's interval stands.
    assert_eq!(reseed_interval_ms(ROW, 3, WEIGHT, budget), 300_000);
    // No weight pool: the row's interval.
    assert_eq!(reseed_interval_ms(ROW, 300, WEIGHT, None), 300_000);
}

/// The phase is a stable hash: pinned, so a book re-seeds at the same instant on every build.
#[test]
fn a_books_phase_is_pinned() {
    assert_eq!(reseed_phase_ms("binance", "BTCUSDT.P", 300_000, 0), 299_724);
    assert_eq!(reseed_phase_ms("binance", "BTCUSDT.P", 600_000, 0), 599_724);
    assert_ne!(
        reseed_phase_ms("binance", "ETHUSDT.P", 300_000, 0),
        reseed_phase_ms("binance", "BTCUSDT.P", 300_000, 0)
    );
    // A row's window floors the phase to its multiple: the books of one window re-seed together.
    assert_eq!(reseed_phase_ms("binance", "BTCUSDT.P", 300_000, 20_000), 280_000);
}

/// **300 books on one okx connection spend under its 480 subscribe operations an hour** (the spec's §4.2): each book's
/// phase floored to the 20 s window, the books of one window batched 100 instIds a message, an unsubscribe and a
/// subscribe each, every 300 s. At most 15 windows, so at most `2 × (15 + 300 / 100)` = 36 operations an interval,
/// 432 an hour, however the hash spreads the books (20 a message would not hold it: a window the hash fills past 20
/// costs two pairs); the hashed spread of these names is counted too.
#[test]
fn windowed_phases_batch_three_hundred_re_seeds_inside_okxs_operation_budget() {
    let (interval, window, args_per_op, books) = (300_000_i64, 20_000_i64, 100_usize, 300_usize);
    let mut per_window = std::collections::HashMap::<i64, usize>::new();
    for i in 0..books {
        let phase = reseed_phase_ms("okx", &format!("COIN{i}-USDT-SWAP"), interval, window);
        assert_eq!(phase % window, 0, "on a window's start");
        *per_window.entry(phase).or_default() += 1;
    }
    let windows = usize::try_from(interval / window).expect("windows");
    assert!(per_window.len() <= windows, "{} windows in 300 s", per_window.len());
    let bound = 2 * (windows + books.div_ceil(args_per_op)) * 12;
    assert!(bound <= 480, "the worst spread: {bound} operations an hour");
    let ops: usize = per_window.values().map(|b| 2 * b.div_ceil(args_per_op)).sum();
    assert!(ops * 12 <= bound, "{} operations an hour on one connection", ops * 12);
}

/// The next re-seed is the next instant on the book's grid, never now and never past one interval.
#[test]
fn the_next_reseed_is_the_next_point_of_the_grid() {
    assert_eq!(next_reseed_ms(1_000, 300, 1_000), 1_300);
    assert_eq!(next_reseed_ms(1_300, 300, 1_000), 2_300, "on the point itself: the next one");
    assert_eq!(next_reseed_ms(1_301, 300, 1_000), 2_300);
    for now in [0, 7, 999, 1_000, 123_456] {
        let due = next_reseed_ms(now, 250, 1_000);
        assert!(due > now && due <= now + 1_000);
        assert_eq!((due - 250).rem_euclid(1_000), 0);
    }
}
