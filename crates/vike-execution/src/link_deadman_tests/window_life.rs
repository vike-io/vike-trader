//! A window's life: a stopped account's link forgotten, an idle venue's windows parked, remembered links, restarts.

use super::*;

/// (s8) Decision 0169, slice S2: the account whose trade link was down when it was STOPPED discloses no
/// `Live` ever again. Forgetting that one window keeps the grace from expiring into a trip, and
/// leaves the venue's own socket window (shared by every account) and another symbol alone.
#[test]
fn forgetting_a_stopped_accounts_trade_link_closes_only_that_window() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::TradeLink,
        FeedStatus::Disconnected,
        0,
    );
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    dm.observe(
        Venue::Binance,
        "ETHUSDT".into(),
        DeadManLinkSource::TradeLink,
        FeedStatus::Disconnected,
        0,
    );

    dm.forget_trade_link(Venue::Binance, "BTCUSDT".into());

    assert!(
        !dm.is_down(Venue::Binance, "BTCUSDT", DeadManLinkSource::TradeLink),
        "that window is gone"
    );
    assert!(
        dm.is_down(Venue::Binance, "BTCUSDT", DeadManLinkSource::Venue),
        "the shared socket's is not"
    );
    assert!(
        dm.is_down(Venue::Binance, "ETHUSDT", DeadManLinkSource::TradeLink),
        "nor another symbol's"
    );
    let tripped = trips(&mut dm, 5_000);
    assert!(
        !tripped.contains(&(
            "binance".to_string(),
            "BTCUSDT".to_string(),
            DeadManLinkSource::TradeLink
        )),
        "the forgotten window cannot trip: {tripped:?}"
    );
    assert_eq!(tripped.len(), 2, "the two windows that stay down still trip");
    // Forgetting a window that was never opened is a no-op.
    dm.forget_trade_link(Venue::Bybit, "BTCUSDT".into());
}

/// (s9) A price-only venue that holds nothing (`idle`) is not armed: its windows are PARKED at the
/// sweep, so it neither trips nor carries an old outage's CLOCK into the day something is admitted,
/// while a sibling venue's window beside it trips as ever. The link is still down, so it is remembered
/// (`dormant`), and the sweep that finds the venue holding something again opens a FRESH window from
/// that sweep: the grace runs from the moment there is something to protect.
#[test]
fn an_idle_venues_windows_are_parked_and_reopen_fresh_when_the_venue_holds_something() {
    let mut dm = latch(1000, &["binance", "okx"]);
    dm.observe(
        Venue::Okx,
        "ETH-USDT-SWAP".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    let idle = [Venue::Okx];

    let got = dm.check(5_000, &idle);
    assert_eq!(
        got.iter().map(|t| t.venue.word()).collect::<Vec<_>>(),
        vec!["binance"],
        "only the venue that holds something trips"
    );
    assert!(
        !dm.is_down(Venue::Okx, "ETH-USDT-SWAP", DeadManLinkSource::Venue),
        "the idle window is gone"
    );
    assert!(
        dm.is_dormant(Venue::Okx, "ETH-USDT-SWAP", DeadManLinkSource::Venue),
        "...the link is remembered"
    );
    assert!(dm.check(6_000, &idle).is_empty(), "idle for as long as it likes: nothing trips");

    // The venue holds something at 9_000: a fresh window opens THERE, so the old clock does not trip it…
    assert!(dm.check(9_000, &none()).is_empty(), "the grace starts now, not at the disclosure");
    assert!(dm.is_down(Venue::Okx, "ETH-USDT-SWAP", DeadManLinkSource::Venue));
    assert!(!dm.is_dormant(Venue::Okx, "ETH-USDT-SWAP", DeadManLinkSource::Venue));
    assert!(dm.check(9_500, &none()).is_empty(), "inside the grace of the held window");
    // …and the link, still down, trips once the grace has run from there.
    assert_eq!(dm.check(10_001, &none()).len(), 1, "past the grace, while held");
}

/// (s9b) The ledger of links known down while their venue was idle: a `Live` from the SAME source
/// ends an entry (another source's does not), a stopped account's trade link forgets its entry, an
/// unarmed venue is never remembered, and an entry never trips by itself.
#[test]
fn a_remembered_down_link_ends_on_its_own_live_and_never_trips_by_itself() {
    let mut dm = latch(1000, &["okx"]);
    dm.remember_down(Venue::Okx, "ETH-USDT-SWAP".into(), DeadManLinkSource::Venue);
    dm.remember_down(Venue::Okx, "ETH-USDT-SWAP".into(), DeadManLinkSource::TradeLink);
    dm.remember_down(Venue::Bybit, "BTCUSDT".into(), DeadManLinkSource::Venue);
    assert!(
        !dm.is_dormant(Venue::Bybit, "BTCUSDT", DeadManLinkSource::Venue),
        "an unarmed venue is dropped"
    );

    let idle = [Venue::Okx];
    assert!(dm.check(1_000_000, &idle).is_empty(), "idle: remembered, never a window");

    dm.observe(
        Venue::Okx,
        "ETH-USDT-SWAP".into(),
        DeadManLinkSource::StrategyLink,
        FeedStatus::Live,
        1,
    );
    assert!(
        dm.is_dormant(Venue::Okx, "ETH-USDT-SWAP", DeadManLinkSource::Venue),
        "another source's Live"
    );
    dm.observe(Venue::Okx, "ETH-USDT-SWAP".into(), DeadManLinkSource::Venue, FeedStatus::Live, 2);
    assert!(
        !dm.is_dormant(Venue::Okx, "ETH-USDT-SWAP", DeadManLinkSource::Venue),
        "its own Live ends it"
    );

    dm.forget_trade_link(Venue::Okx, "ETH-USDT-SWAP".into());
    assert!(
        !dm.is_dormant(Venue::Okx, "ETH-USDT-SWAP", DeadManLinkSource::TradeLink),
        "a stopped account's"
    );
    assert!(dm.down_links(Venue::Okx).is_empty());
}

/// (s9c) `down_links` is what the operator's `resume-venue` refuses on: an open window (tripped or
/// not) and a link remembered down both count, another venue's do not, and a closed one does not.
#[test]
fn down_links_lists_open_windows_and_remembered_links_of_one_venue() {
    let mut dm = latch(1000, &["binance", "okx"]);
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    dm.observe(
        Venue::Binance,
        "ETHUSDT".into(),
        DeadManLinkSource::StrategyLink,
        FeedStatus::Disconnected,
        0,
    );
    dm.observe(
        Venue::Binance,
        "ETHUSDT".into(),
        DeadManLinkSource::StrategyLink,
        FeedStatus::Live,
        10,
    );
    dm.remember_down(Venue::Binance, "SOLUSDT".into(), DeadManLinkSource::TradeLink);
    dm.observe(
        Venue::Okx,
        "ETH-USDT-SWAP".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );

    let down = dm.down_links(Venue::Binance);
    assert_eq!(down.len(), 2, "{down:?}");
    assert!(down.iter().any(|d| d.contains("BTCUSDT") && d.contains("Venue")), "{down:?}");
    assert!(
        down.iter().any(|d| d.contains("SOLUSDT") && d.contains("down while idle")),
        "{down:?}"
    );
    assert!(dm.down_links(Venue::Bybit).is_empty());
}

/// (s9d) A forced resume starts every open window of the venue over: one that had already TRIPPED may
/// trip again after another grace, and a window of another venue is left alone.
#[test]
fn restarting_a_venues_windows_lets_a_tripped_one_trip_again() {
    let mut dm = latch(1000, &["binance", "okx"]);
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    dm.observe(
        Venue::Okx,
        "ETH-USDT-SWAP".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    assert_eq!(dm.check(2_000, &none()).len(), 2);
    assert!(dm.check(3_000, &none()).is_empty(), "each window acts once");

    dm.restart_windows(Venue::Binance, 3_500);
    assert!(dm.check(4_000, &none()).is_empty(), "500 into the restarted window");
    let again = dm.check(4_600, &none());
    assert_eq!(again.len(), 1, "1100 in: the restarted window trips again");
    assert_eq!(again[0].venue, Venue::Binance, "...and okx's tripped window did not restart");
}
