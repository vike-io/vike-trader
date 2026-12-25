//! LIVE: anonymous GETs of FXCM's public candle archive, ignored unless run explicitly.

use super::*;

// ── LIVE ──────────────────────────────────────────────────────────────────────────────────────

/// LIVE: one real week of `m1`, `H1` and a `D1` year through the production wire (TLS, the agent,
/// gzip, the parser). Anonymous GETs of a public CDN, a handful of them; run explicitly:
/// `cargo test -p vike-fxcm --lib history::history_tests::live -- --ignored --nocapture`
#[test]
#[ignore = "live: anonymous GETs of FXCM's public candle archive"]
fn live_one_week_of_each_interval() {
    let week = (at(2024, 3, 4, 0, 0), at(2024, 3, 8, 22, 0));
    let source = seeded();
    let m1 = source.fetch("EURUSD", "1m", week.0, week.1).expect("m1 week");
    let h1 = source.fetch("EURUSD", "1h", week.0, week.1).expect("h1 week");
    let d1 = source.fetch("EURUSD", "1d", at(2021, 3, 1, 0, 0), at(2021, 3, 31, 0, 0)).expect("d1");
    println!("m1 {} bars, h1 {} bars, d1 {} bars", m1.len(), h1.len(), d1.len());
    assert!((6000..=7300).contains(&m1.len()), "a trading week of minutes: {}", m1.len());
    assert!((100..=121).contains(&h1.len()), "a trading week of hours: {}", h1.len());
    assert!((15..=31).contains(&d1.len()), "a month of days: {}", d1.len());
    for b in m1.iter().chain(&h1).chain(&d1) {
        assert!(b.low <= b.open && b.open <= b.high && b.low <= b.close && b.close <= b.high);
        assert!((0.9..1.5).contains(&b.close), "EURUSD price: {}", b.close);
    }
}

/// LIVE: the windows `docs/ops/fxcm-history.md` prints as its `1h` and `1d` examples, through the
/// production wire. The `1d` one crosses 2019, whose files pad every price with a space
/// (`a_d1_file_that_pads_every_price_with_a_space_is_read`). Run explicitly, as above.
#[test]
#[ignore = "live: anonymous GETs of FXCM's public candle archive"]
fn live_the_runbook_windows_load() {
    let h1 = seeded().fetch("EURUSD", "1h", at(2024, 3, 3, 0, 0), at(2024, 3, 30, 0, 0));
    let h1 = h1.expect("the runbook's 1h window");
    let d1 = seeded().fetch("USDJPY", "1d", at(2012, 1, 1, 0, 0), at(2022, 1, 1, 0, 0));
    let d1 = d1.expect("the runbook's 1d window");
    println!("h1 {} bars, d1 {} bars", h1.len(), d1.len());
    assert!((400..=500).contains(&h1.len()), "four trading weeks of hours: {}", h1.len());
    assert!((2500..=2700).contains(&d1.len()), "ten years of days: {}", d1.len());
    assert!(
        d1.windows(2).all(|w| w[0].timestamp < w[1].timestamp),
        "strictly increasing across the years"
    );
    assert!(d1.iter().all(|b| (70.0..130.0).contains(&b.close)), "USDJPY price");
}

/// LIVE: the two zero-byte files the archive serves today (`H1/EURUSD/2024/51` and `/52`, 200 with
/// Content-Length 0) come back as two listed holes with the good week before them as a piece, not as a
/// gzip error. If the archive ever fills them this goes red, and `docs/ops/fxcm-history.md` is stale.
#[test]
#[ignore = "live: anonymous GETs of FXCM's public candle archive"]
fn live_the_zero_byte_weeks_of_december_2024_are_listed_as_holes() {
    let err = seeded().fetch("EURUSD", "1h", at(2024, 12, 8, 0, 0), at(2024, 12, 28, 0, 0));
    let text = err.expect_err("the weeks of 2024-12-16 and 2024-12-23 are empty files").to_string();
    println!("{text}");
    assert!(text.contains("2 NOT AVAILABLE"), "{text}");
    assert!(text.contains("Monday 2024-12-16") && text.contains("Monday 2024-12-23"), "{text}");
    assert!(text.contains("--from 2024-12-08 --to 2024-12-14"), "{text}");
    assert!(!text.contains("not a readable gzip"), "{text}");
}
