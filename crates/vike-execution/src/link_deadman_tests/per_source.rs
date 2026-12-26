//! One window per SOURCE (the venue, the trade link, the strat link): each opens, closes and trips on its own.

use super::*;
use vike_model::StreamWord;

// ───────────────────────────── one window per SOURCE (the trade link and the strat link) ──────────

const KEY: (Venue, &str) = (Venue::Binance, "BTCUSDT");

fn key() -> (String, String) {
    (KEY.0.to_string(), KEY.1.to_string())
}

/// (s1) Sources do not erase each other, in BOTH directions. A strat-link `Live` after a VENUE
/// `Disconnected` leaves the venue window open and it still trips; a trade-link `Live` leaves the
/// strat window open and that one still trips.
#[test]
fn a_live_from_another_source_closes_nothing() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, 0);
    assert_eq!(
        dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Live, 100),
        DeadManLinkObservation::Quiet
    );
    assert_eq!(
        dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::TradeLink, FeedStatus::Live, 200),
        DeadManLinkObservation::Quiet
    );
    assert!(
        dm.is_down(KEY.0, KEY.1, DeadManLinkSource::Venue),
        "a foreign Live must not close the venue window"
    );
    assert_eq!(
        keys(&mut dm, 1001),
        vec![key()],
        "the venue outage still trips after two foreign Lives"
    );

    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Disconnected, 0);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::TradeLink, FeedStatus::Live, 100);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Live, 200);
    assert!(dm.is_down(KEY.0, KEY.1, DeadManLinkSource::StrategyLink));
    assert_eq!(
        keys(&mut dm, 1001),
        vec![key()],
        "the strat outage trips: no foreign Live erased it"
    );
}

/// (s2) The trade link is a source in its own right: its `Disconnected` alone trips, and a `Live` on
/// the SAME reserved word closes it inside the grace.
#[test]
fn the_trade_link_trips_on_its_own_and_its_own_live_closes_it() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::TradeLink, FeedStatus::Disconnected, 0);
    assert_eq!(keys(&mut dm, 1001), vec![key()]);
    assert!(dm.is_tripped(KEY.0, KEY.1));

    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::TradeLink, FeedStatus::Disconnected, 0);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::TradeLink, FeedStatus::Live, 500);
    assert!(keys(&mut dm, 5000).is_empty(), "the trade link came back inside the grace");
}

/// (s3) ANY one source's expiry trips.
#[test]
fn any_one_sources_window_past_the_grace_trips() {
    for word in [
        StreamWord::Lane(vike_model::StreamLabel::Book),
        StreamWord::TradeLink,
        StreamWord::StrategyLink,
    ] {
        let mut dm = latch(1000, &["binance"]);
        dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::of(word), FeedStatus::Disconnected, 0);
        assert!(keys(&mut dm, 1000).is_empty(), "{word}: lag == grace is still inside it");
        assert_eq!(keys(&mut dm, 1001), vec![key()], "{word}: one source is enough");
    }
}

/// (s4) ⚠ **EACH source's window acts ONCE for its OWN outage; no other source's trip suppresses it.**
/// The first version deduped across sources ("the set already acted") and that was the defect the
/// review traced: a held trip of one source silenced every later outage of another. Here the second
/// source expiring in a LATER sweep, while the first still holds its trip, IS reported; neither is
/// reported twice for the same outage; each source's own `Live` re-arms only itself, and the
/// recovery says whether the key as a whole is clear.
#[test]
fn each_source_of_one_key_is_reported_once_for_its_own_outage() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, 0);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Disconnected, 600);
    assert_eq!(
        trips(&mut dm, 1001),
        vec![(KEY.0.to_string(), KEY.1.to_string(), DeadManLinkSource::Venue)],
        "the venue window expires first and is reported"
    );
    let second = dm.check(1700, &none());
    assert_eq!(second.len(), 1, "the strat window expires later and is reported too");
    assert_eq!(second[0].source, DeadManLinkSource::StrategyLink);
    assert_eq!(
        second[0].also_tripped,
        vec![DeadManLinkSource::Venue],
        "...and the trip says a venue trip is still held"
    );
    for t in [1701, 5000, 99_999] {
        assert!(keys(&mut dm, t).is_empty(), "no window is reported twice for one outage (t={t})");
    }
    assert!(dm.is_tripped(KEY.0, KEY.1));

    // each source recovers on its OWN word; only the LAST one clears the key
    assert_eq!(
        dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Live, 2000),
        DeadManLinkObservation::RecoveredWhileAnotherSourceStaysTripped,
        "the strat trip is still outstanding, so the key is NOT clear"
    );
    assert!(dm.is_tripped(KEY.0, KEY.1));
    assert_eq!(
        dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Live, 2100),
        DeadManLinkObservation::Recovered
    );
    assert!(!dm.is_tripped(KEY.0, KEY.1));
    // the venue window re-armed at its own Live, so a NEW venue outage acts again
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::TradeLink, FeedStatus::Disconnected, 3000);
    assert_eq!(keys(&mut dm, 4001), vec![key()], "a fresh outage acts afresh");
}

/// (s4a) Two sources of one key expiring in the SAME sweep are two trips (the sweep folds them into one
/// cancel pass per venue), in key order, each naming its source and the one tripped before it.
#[test]
fn two_sources_expiring_in_one_check_are_two_trips() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, 0);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::TradeLink, FeedStatus::Disconnected, 0);
    let got = dm.check(1001, &none());
    assert_eq!(got.len(), 2, "one trip per window");
    assert_eq!(
        (got[0].source, got[1].source),
        (DeadManLinkSource::Venue, DeadManLinkSource::TradeLink)
    );
    assert!(got[0].also_tripped.is_empty(), "the first has no sibling tripped yet");
    assert_eq!(got[1].also_tripped, vec![DeadManLinkSource::Venue]);
    assert!(keys(&mut dm, 9999).is_empty(), "no re-fire while both stay down");
}

/// (s4c) ⚠ **THE REVIEW'S TRACE 3.** A source that never reports `Live` holds its trip for the life of
/// the process; it must not shadow another source's outage, its recovery, or the next one.
#[test]
fn a_source_that_never_reports_live_shadows_nobody() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Disconnected, 0);
    assert_eq!(keys(&mut dm, 1001), vec![key()]);
    // ... the strat link never reports Live again. The venue socket dies, comes back, dies again:
    for (down, up) in [(2000, 2500), (4000, 4500)] {
        dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, down);
        assert_eq!(
            trips(&mut dm, down + 1001),
            vec![(KEY.0.to_string(), KEY.1.to_string(), DeadManLinkSource::Venue)],
            "venue outage at t={down} trips although the strat trip is still held"
        );
        assert_eq!(
            dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Live, up + 1500),
            DeadManLinkObservation::RecoveredWhileAnotherSourceStaysTripped
        );
    }
}

/// (s4d) A down, B down, A up, B up — in BOTH orders of the two sources, and with the expiry before or
/// after the first recovery: every window is reported exactly once, whichever source went first.
#[test]
fn down_down_up_up_reports_each_source_once_in_either_order() {
    for (first, second) in [
        (DeadManLinkSource::Venue, DeadManLinkSource::StrategyLink),
        (DeadManLinkSource::StrategyLink, DeadManLinkSource::Venue),
        (DeadManLinkSource::TradeLink, DeadManLinkSource::StrategyLink),
    ] {
        // both expire, then both recover
        let mut dm = latch(1000, &["binance"]);
        dm.observe(KEY.0, KEY.1.into(), first, FeedStatus::Disconnected, 0);
        dm.observe(KEY.0, KEY.1.into(), second, FeedStatus::Disconnected, 100);
        assert_eq!(trips(&mut dm, 1050).len(), 1, "{first:?} expires first");
        assert_eq!(trips(&mut dm, 1150).len(), 1, "{second:?} expires next");
        assert!(keys(&mut dm, 9000).is_empty());
        assert_eq!(
            dm.observe(KEY.0, KEY.1.into(), first, FeedStatus::Live, 9100),
            DeadManLinkObservation::RecoveredWhileAnotherSourceStaysTripped
        );
        assert_eq!(
            dm.observe(KEY.0, KEY.1.into(), second, FeedStatus::Live, 9200),
            DeadManLinkObservation::Recovered
        );
        assert!(!dm.is_tripped(KEY.0, KEY.1));

        // the first recovers BEFORE the second expires: the second still acts for its own outage
        // (the review's trace 4: the result no longer depends on which arrived first)
        let mut dm = latch(1000, &["binance"]);
        dm.observe(KEY.0, KEY.1.into(), first, FeedStatus::Disconnected, 0);
        dm.observe(KEY.0, KEY.1.into(), second, FeedStatus::Disconnected, 100);
        assert_eq!(trips(&mut dm, 1050).len(), 1);
        assert_eq!(
            dm.observe(KEY.0, KEY.1.into(), first, FeedStatus::Live, 1100),
            DeadManLinkObservation::Recovered
        );
        assert_eq!(trips(&mut dm, 1150).len(), 1, "{second:?} acts for its own outage");
        assert_eq!(
            dm.observe(KEY.0, KEY.1.into(), second, FeedStatus::Live, 1200),
            DeadManLinkObservation::Recovered
        );
    }
}

/// (s4e) A tripped source that is re-disclosed `Disconnected` (a producer repeating itself mid-outage)
/// is NOT re-opened and does not act again: only its own `Live` re-arms it.
#[test]
fn a_redisclosed_gap_after_the_trip_does_not_act_again() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, 0);
    assert_eq!(keys(&mut dm, 1001), vec![key()]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, 2000);
    assert!(keys(&mut dm, 9000).is_empty(), "still the same outage");
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Live, 9100);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, 9200);
    assert_eq!(keys(&mut dm, 10_201), vec![key()], "a new outage after its own Live acts afresh");
}

/// (s4b) Different symbols are different windows: the latch is keyed per `(venue, symbol, source)`, never per venue.
#[test]
fn the_window_is_per_key_not_per_venue() {
    let mut dm = latch(1000, &["binance"]);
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
    assert_eq!(
        keys(&mut dm, 1001),
        vec![
            ("binance".to_string(), "BTCUSDT".to_string()),
            ("binance".to_string(), "ETHUSDT".to_string())
        ]
    );
}

/// (s5) The gap-closure invariant as the latch sees it: a `Disconnected` disclosed for a key by a
/// source is closed by a `Live` from the SAME source, which is what a producer owes on an
/// unsubscribe during an outage. With the closing `Live` the window is gone and nothing trips
/// later; the debt is per source, so a `Live` from another source does not discharge it.
#[test]
fn a_gap_closed_by_its_own_source_after_an_unsubscribe_cannot_trip() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Disconnected, 0);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Live, 400);
    assert!(!dm.is_down(KEY.0, KEY.1, DeadManLinkSource::StrategyLink));
    assert!(keys(&mut dm, 1_000_000).is_empty());

    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Disconnected, 0);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::Venue, FeedStatus::Live, 400);
    assert_eq!(keys(&mut dm, 1001), vec![key()], "an unclosed strat gap still trips");
}

/// (s5b) ⚠ **PINS A KNOWN LIMIT (review F5), not a wanted behaviour.** The latch has no idea which keys the
/// core still mounts: a window opened for a key that is then unsubscribed or exited WITHOUT a closing
/// same-source `Live` stays open and trips after the grace, cancelling the venue's book (and halting)
/// for a key nobody watches any more. The gap-closure invariant is the producers' to keep (the
/// docs name it); nothing here enforces it. When the latch learns to drop windows for dropped keys
/// this test is the one that changes.
#[test]
fn a_window_nobody_closes_trips_even_for_a_key_that_is_gone() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::StrategyLink, FeedStatus::Disconnected, 0);
    // ... the key is unsubscribed here; the producer sends no `Live` ...
    assert_eq!(keys(&mut dm, 1_000_000), vec![key()], "a false trip after the grace");
}

/// (s6) `Stale` stays inert for every source, and an unarmed venue tracks nothing for any source.
#[test]
fn stale_is_inert_on_every_source_and_an_unarmed_venue_tracks_nothing() {
    let mut dm = latch(1000, &["binance"]);
    for word in [
        StreamWord::Lane(vike_model::StreamLabel::Book),
        StreamWord::TradeLink,
        StreamWord::StrategyLink,
    ] {
        assert_eq!(
            dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::of(word), FeedStatus::Stale, 0),
            DeadManLinkObservation::Quiet
        );
    }
    assert!(dm.links.is_empty(), "Stale opens no window for any source");
    assert!(keys(&mut dm, 10_000_000).is_empty());

    for word in [
        StreamWord::Lane(vike_model::StreamLabel::Book),
        StreamWord::TradeLink,
        StreamWord::StrategyLink,
    ] {
        dm.observe(
            Venue::Oanda,
            "EUR_USD".into(),
            DeadManLinkSource::of(word),
            FeedStatus::Disconnected,
            0,
        );
        dm.observe(
            Venue::Oanda,
            "EUR_USD".into(),
            DeadManLinkSource::of(word),
            FeedStatus::Live,
            1,
        );
    }
    assert!(dm.links.is_empty(), "an unarmed venue is dropped before any state is built");
}

/// (s7) A `Live` for a source that never went down allocates nothing, whichever source it names.
#[test]
fn a_live_on_a_source_that_never_dropped_costs_no_state() {
    let mut dm = latch(1000, &["binance"]);
    for word in [
        StreamWord::Lane(vike_model::StreamLabel::Book),
        StreamWord::TradeLink,
        StreamWord::StrategyLink,
    ] {
        assert_eq!(
            dm.observe(KEY.0, KEY.1.into(), DeadManLinkSource::of(word), FeedStatus::Live, 0),
            DeadManLinkObservation::Quiet
        );
    }
    assert!(dm.links.is_empty());
}
