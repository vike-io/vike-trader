//! The book encoder: `diff_side` and `FeedTickBookEncoder`'s anchors and deltas.

use super::*;

// ---- diff_side ---------------------------------------------------------------------------------------

#[test]
fn a_diff_reports_changed_added_and_removed_levels_in_both_orders() {
    let old = [make_level(10.0, 1.0), make_level(9.0, 2.0), make_level(8.0, 3.0)];
    let new = [make_level(11.0, 1.0), make_level(10.0, 1.0), make_level(9.0, 5.0)];
    // Bids (descending): 11 is new, 10 is unchanged, 9 changed, 8 gone.
    assert_eq!(
        diff_side(&old, &new, true),
        vec![make_level(11.0, 1.0), make_level(9.0, 5.0), make_level(8.0, 0.0)]
    );
    // The same numbers read as asks (ascending): the ORDER decides which side of the walk a level is on.
    let old = [make_level(8.0, 3.0), make_level(9.0, 2.0), make_level(10.0, 1.0)];
    let new = [make_level(9.0, 5.0), make_level(10.0, 1.0), make_level(11.0, 1.0)];
    assert_eq!(
        diff_side(&old, &new, false),
        vec![make_level(8.0, 0.0), make_level(9.0, 5.0), make_level(11.0, 1.0)]
    );
    assert!(diff_side(&old, &old, false).is_empty());
    assert_eq!(diff_side(&[], &new, false), new.to_vec());
    assert_eq!(
        diff_side(&old, &[], false),
        old.iter().map(|l| make_level(l.price, 0.0)).collect::<Vec<_>>()
    );
}

// ---- FeedTickBookEncoder ----------------------------------------------------------------------------------------

/// The first book of a feed is an anchor carrying the whole top of the book, and a book that did not
/// change what the subscriber can see sends nothing at all.
#[test]
fn the_first_book_is_an_anchor_and_an_unchanged_book_sends_nothing() {
    let mut feed = FeedTickBookEncoder::new();
    let b = book(0.5, 10, &[(100.0, 1.0), (99.5, 2.0)], &[(100.5, 1.5)]);
    let first = feed.next(&b, t0(), 7, "BTCUSDT".into()).expect("an anchor");
    assert_eq!(first.kind, L2BookUpdateKind::Snapshot);
    assert_eq!((first.sequence, first.tick_size, first.timestamp), (10, 0.5, 7));
    assert_eq!(first.symbol, "BTCUSDT");
    assert_eq!(first.bids, vec![make_level(100.0, 1.0), make_level(99.5, 2.0)]);
    assert_eq!(first.asks, vec![make_level(100.5, 1.5)]);
    // The pump sends the same standing book again (a bookTicker tick that moved nothing in the ladder).
    assert!(feed.next(&b, t0(), 8, "BTCUSDT".into()).is_none());
}

#[test]
fn a_changed_book_is_a_delta_carrying_only_the_changed_levels() {
    let mut feed = FeedTickBookEncoder::new();
    let now = t0();
    feed.next(&book(0.5, 10, &[(100.0, 1.0), (99.5, 2.0)], &[(100.5, 1.5)]), now, 1, "S".into());
    let next = book(0.5, 11, &[(100.0, 4.0), (99.5, 2.0)], &[(100.5, 1.5), (101.0, 3.0)]);
    let delta = feed.next(&next, now, 2, "S".into()).expect("a delta");
    assert_eq!(delta.kind, L2BookUpdateKind::Delta);
    assert_eq!(delta.sequence, 11);
    assert_eq!(delta.bids, vec![make_level(100.0, 4.0)]);
    assert_eq!(delta.asks, vec![make_level(101.0, 3.0)]);
    // A level that left the book is a qty-0 level.
    let gone = book(0.5, 12, &[(100.0, 4.0)], &[(100.5, 1.5), (101.0, 3.0)]);
    let delta = feed.next(&gone, now, 3, "S".into()).expect("a delta");
    assert_eq!(delta.bids, vec![make_level(99.5, 0.0)]);
    assert!(delta.asks.is_empty());
}

/// **The subscriber's rebuild equals the pump's book, step by step**: anchor with `apply_snapshot`, every
/// delta with `apply_delta`, over a random walk that adds, moves and removes levels on both sides and
/// crosses the periodic anchor many times.
#[test]
fn a_delta_stream_rebuilds_the_pumps_book_through_apply_snapshot_and_apply_delta() {
    let mut rng = Lcg(7);
    let mut pump_book = L2Book::new(0.5);
    let mut seq = 100_u64;
    pump_book.apply_snapshot(
        seq,
        &(0..40).map(|i| make_level(1000.0 - i as f64 * 0.5, 1.0 + i as f64)).collect::<Vec<_>>(),
        &(0..40).map(|i| make_level(1000.5 + i as f64 * 0.5, 2.0 + i as f64)).collect::<Vec<_>>(),
    );
    let mut feed = FeedTickBookEncoder::new();
    let mut mine: Option<L2Book> = None;
    let (mut anchors, mut deltas) = (0, 0);
    let mut now = t0();
    for step in 0..600 {
        seq += 1 + rng.below(3);
        let mut bids = Vec::new();
        let mut asks = Vec::new();
        for _ in 0..(1 + rng.below(5)) {
            let off = rng.below(60) as f64 * 0.5;
            let qty = if rng.below(3) == 0 { 0.0 } else { 0.5 + rng.below(9) as f64 };
            if rng.below(2) == 0 {
                bids.push(make_level(1000.0 - off, qty));
            } else {
                asks.push(make_level(1000.5 + off, qty));
            }
        }
        assert!(pump_book.apply_delta(seq, &bids, &asks));
        // Time moves too, so the anchor timer is crossed as well as the delta counter.
        now += Duration::from_millis(37);
        let Some(update) = feed.next(&pump_book, now, step, "S".into()) else { continue };
        match update.kind {
            L2BookUpdateKind::Snapshot => {
                anchors += 1;
                let mut b = L2Book::new(update.tick_size);
                b.apply_snapshot(update.sequence, &update.bids, &update.asks);
                mine = Some(b);
            }
            L2BookUpdateKind::Delta => {
                deltas += 1;
                let b = mine.as_mut().expect("a delta never comes before an anchor");
                assert!(b.apply_delta(update.sequence, &update.bids, &update.asks), "step {step}");
            }
            other => panic!("a pump book is an anchor or a delta, got {other:?}"),
        }
        let want = pump_book.top_n(PUMP_BOOK_LEVELS);
        let got = mine.as_ref().expect("anchored").top_n(PUMP_BOOK_LEVELS);
        assert_eq!(got, want, "the rebuilt book differs at step {step}");
    }
    assert!(anchors > 5 && deltas > 100, "anchors {anchors}, deltas {deltas}");
}

#[test]
fn a_fresh_anchor_follows_every_n_deltas_and_after_the_anchor_period() {
    let mut feed = FeedTickBookEncoder::new();
    let now = t0();
    let mut seq = 1_u64;
    let mut b = book(1.0, seq, &[(100.0, 1.0)], &[(101.0, 1.0)]);
    assert_eq!(feed.next(&b, now, 0, "S".into()).expect("anchor").kind, L2BookUpdateKind::Snapshot);
    for i in 0..ANCHOR_EVERY_UPDATES {
        seq += 1;
        assert!(b.apply_delta(seq, &[make_level(100.0, 2.0 + f64::from(i))], &[]));
        let kinds = feed.next(&b, now, 0, "S".into()).expect("update").kind;
        assert_eq!(kinds, L2BookUpdateKind::Delta, "delta number {i}");
    }
    seq += 1;
    assert!(b.apply_delta(seq, &[make_level(100.0, 500.0)], &[]));
    assert_eq!(
        feed.next(&b, now, 0, "S".into()).expect("update").kind,
        L2BookUpdateKind::Snapshot,
        "the {ANCHOR_EVERY_UPDATES}-delta period ends in an anchor"
    );
    // And by the clock: one change after the period is an anchor even with few deltas behind it.
    seq += 1;
    assert!(b.apply_delta(seq, &[make_level(100.0, 600.0)], &[]));
    let later = now + ANCHOR_EVERY + Duration::from_millis(1);
    assert_eq!(
        feed.next(&b, later, 0, "S".into()).expect("update").kind,
        L2BookUpdateKind::Snapshot
    );
}

#[test]
fn a_sequence_that_goes_backwards_or_a_new_grid_is_an_anchor_and_a_zero_sequence_is_not() {
    let now = t0();
    let mut feed = FeedTickBookEncoder::new();
    feed.next(&book(1.0, 50, &[(100.0, 1.0)], &[(101.0, 1.0)]), now, 0, "S".into());
    // The same content change under an OLDER sequence cannot be a delta the subscriber would accept.
    let back = book(1.0, 40, &[(100.0, 2.0)], &[(101.0, 1.0)]);
    assert_eq!(
        feed.next(&back, now, 0, "S".into()).expect("update").kind,
        L2BookUpdateKind::Snapshot
    );
    // A different price grid is a different book.
    let regrid = book(0.5, 41, &[(100.0, 2.0)], &[(101.0, 1.0)]);
    assert_eq!(
        feed.next(&regrid, now, 0, "S".into()).expect("update").kind,
        L2BookUpdateKind::Snapshot
    );
    // `seq == 0` is "the venue gave none": `apply_delta` always takes it, and so does the feed.
    let none = book(0.5, 0, &[(100.0, 3.0)], &[(101.0, 1.0)]);
    assert_eq!(feed.next(&none, now, 0, "S".into()).expect("update").kind, L2BookUpdateKind::Delta);
}

#[test]
fn a_reset_makes_the_next_book_an_anchor() {
    let now = t0();
    let mut feed = FeedTickBookEncoder::new();
    feed.next(&book(1.0, 5, &[(100.0, 1.0)], &[(101.0, 1.0)]), now, 0, "S".into());
    feed.reset();
    let again = feed.next(&book(1.0, 5, &[(100.0, 1.0)], &[(101.0, 1.0)]), now, 0, "S".into());
    assert_eq!(again.expect("an anchor even for the same book").kind, L2BookUpdateKind::Snapshot);
}

#[test]
fn an_anchor_is_bounded_to_the_top_levels_a_side() {
    let bids: Vec<_> = (0..1500).map(|i| (100_000.0 - f64::from(i), 1.0)).collect();
    let asks: Vec<_> = (0..1500).map(|i| (100_001.0 + f64::from(i), 1.0)).collect();
    let big = book(1.0, 9, &bids, &asks);
    let update = FeedTickBookEncoder::new().next(&big, t0(), 0, "S".into()).expect("anchor");
    assert_eq!((update.bids.len(), update.asks.len()), (PUMP_BOOK_LEVELS, PUMP_BOOK_LEVELS));
    assert_eq!(update.bids[0], make_level(100_000.0, 1.0), "best bid first");
    assert_eq!(update.asks[0], make_level(100_001.0, 1.0), "best ask first");
}
