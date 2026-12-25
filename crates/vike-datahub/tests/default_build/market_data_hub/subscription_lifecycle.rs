//! T1, T2 and the failed-subscribe case: one venue subscription per key, release/linger/reap, the panic path, and no phantom subscription.

use super::*;
use vike_datahub::market_data::MARKET_DATA_LINGER;
use vike_model::InstrumentKey;
use vike_model::StreamLabel;
use vike_model::Venue;

// ------------------------------------------------------------------------------------------------
// T1 — one venue subscription per key, however many subscribers
// ------------------------------------------------------------------------------------------------

/// **The ruling-2 property.** Two sessions on one key are ONE `subscribe_depth`.
///
/// ⚠ Non-vacuity: `calls.len() == 1` ALONE passes against a hub where session B's acquire silently
/// FAILED, and against one that subscribed the wrong symbol. So the assertions are exact call
/// CONTENTS, **and** session B's acquire returning `Ok`, **and** the venue count staying one after a
/// second reconcile. The acceptance assertion is not redundant with the call-count one: it is the
/// only thing separating "correctly shared" from "silently refused".
///
/// Mutation: make `reconcile` subscribe unconditionally instead of only when `sub_id` is `None` →
/// 1 becomes 2, red.
#[test]
fn a_second_subscriber_does_not_resubscribe_the_venue() {
    let log = Log::default();
    let h = hub(&log);
    let s = spec("binance", "BTCUSDT.P", StreamLabel::Depth);

    let mut a = h.open_session().unwrap();
    h.acquire(a.id(), &s).expect("session A accepted");
    h.reconcile(now());

    let mut b = h.open_session().unwrap();
    h.acquire(b.id(), &s).expect("session B must be ACCEPTED, not silently refused");
    h.reconcile(now());

    let depth: Vec<Call> = log.all().into_iter().filter(|c| matches!(c, Call::Depth(..))).collect();
    assert_eq!(
        depth,
        vec![Call::Depth("binance".into(), "BTCUSDT.P".into())],
        "exactly ONE venue subscription, for exactly that symbol: {depth:?}"
    );
    assert_eq!(log.count(|c| matches!(c, Call::Client(_))), 1, "and ONE venue client");

    // The third leg: one SESSION acquiring the key twice (two Trade windows on one symbol) is still
    // one subscription, and one release does not take the other's ladder away.
    h.acquire(a.id(), &s).expect("re-acquire in the same session");
    h.reconcile(now());
    assert_eq!(log.count(|c| matches!(c, Call::Depth(..))), 1);
    a.release_at(now());
    h.reconcile(now());
    assert_eq!(
        log.count(|c| matches!(c, Call::Unsubscribe(..))),
        0,
        "session B still holds the key — nothing may be unsubscribed"
    );
    b.release_at(now());
}

// ------------------------------------------------------------------------------------------------
// T2 — release, linger, reap; and the panic path
// ------------------------------------------------------------------------------------------------

/// **T2a — a PANICKING writer releases**, because the release is a `Drop` and not a statement.
///
/// ⚠ This leg asserts an ABSENCE (nothing was unsubscribed yet) and would pass against a hub that
/// does nothing at all. `a_reap_past_the_linger_unsubscribes_per_key` is what rescues it: the same
/// key, the same harness, one `reconcile` later, the unsubscribe MUST appear. Neither leg is worth
/// writing without the other.
///
/// ⚠ It also depends on the hub's poison-recovery discipline: the panic below poisons nothing here,
/// but a hub using `.expect("poisoned")` anywhere would make a real writer panic turn every later
/// assertion into a panic, and the failure would read as a broken test rather than a broken
/// teardown.
#[test]
fn a_panicking_writer_releases_every_key_through_drop() {
    let log = Log::default();
    let h = hub(&log);
    let k1 = spec("binance", "BTCUSDT.P", StreamLabel::Depth);
    let k2 = spec("binance", "BTCUSDT.P", StreamLabel::Trades);
    let at = now();

    let hub2 = Arc::clone(&h);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let g = hub2.open_session().unwrap();
        hub2.acquire(g.id(), &k1).unwrap();
        hub2.acquire(g.id(), &k2).unwrap();
        hub2.reconcile(at);
        panic!("writer fault");
    }));
    assert!(unwound.is_err(), "the guard: the closure must actually unwind");

    assert_eq!(log.count(|c| matches!(c, Call::Depth(..) | Call::Trades(..))), 2);
    // Both keys are at zero, and NOTHING is torn down — they are in LINGER, not reaped.
    h.reconcile(at + 1);
    assert_eq!(
        log.count(|c| matches!(c, Call::Unsubscribe(..) | Call::BeginShutdown(_))),
        0,
        "a released key lingers; it is not torn down at once: {:?}",
        log.all()
    );
}

/// **T2b — the reap, and the §0 TEARDOWN HAZARD as an assertion.**
///
/// A reap that touches SOME of a venue's keys must call `unsubscribe` per key and **never**
/// `begin_shutdown`: `crates/vike-data/src/live.rs`'s `DataClientRegistry::raise_stops` — which is what
/// every venue's `begin_shutdown` IS — raises the stop flag of EVERY subscription that client owns.
/// A partial reap using it would stop the OTHER keys' threads while the registry still held their
/// ids, so the hub would report itself subscribed and deliver nothing. §5.3 specifies exactly that
/// two-phase teardown for a multi-key reap, and this test is why it is not implemented literally.
#[test]
fn a_partial_reap_unsubscribes_per_key_and_never_raises_every_stop() {
    let log = Log::default();
    let h = hub(&log);
    let keep = spec("binance", "ETHUSDT.P", StreamLabel::Depth);
    let go = spec("binance", "BTCUSDT.P", StreamLabel::Depth);
    let at = now();

    let mut keeper = h.open_session().unwrap();
    h.acquire(keeper.id(), &keep).unwrap();
    let mut leaver = h.open_session().unwrap();
    h.acquire(leaver.id(), &go).unwrap();
    h.reconcile(at);
    assert_eq!(log.count(|c| matches!(c, Call::Depth(..))), 2);

    leaver.release_at(at);
    let r = h.reconcile(at + MARKET_DATA_LINGER.as_millis() as i64 + 1);
    assert_eq!(r.stopped, 1, "exactly the reaped key: {r:?}");
    assert_eq!(r.clients_dropped, 0, "the venue client stays — another key is still live");
    assert_eq!(log.count(|c| matches!(c, Call::Unsubscribe(..))), 1);
    assert_eq!(
        log.count(|c| matches!(c, Call::BeginShutdown(_) | Call::Shutdown(_))),
        0,
        "⚠ a PARTIAL reap must never raise every stop flag this client owns: {:?}",
        log.all()
    );
    keeper.release_at(at);
}

/// ...and the OTHER half: when the reap set IS the client's whole live set, the two-phase idiom is
/// legitimate and is used — `begin_shutdown` BEFORE `shutdown`, asserted on ORDER, because that is
/// the only place the raise-all-then-join win is available and the only place it is safe.
#[test]
fn a_whole_venue_reap_raises_stops_before_it_joins_and_drops_the_client() {
    let log = Log::default();
    let h = hub(&log);
    let a = spec("binance", "BTCUSDT.P", StreamLabel::Depth);
    let b = spec("binance", "BTCUSDT.P", StreamLabel::Trades);
    let at = now();

    let mut g = h.open_session().unwrap();
    h.acquire(g.id(), &a).unwrap();
    h.acquire(g.id(), &b).unwrap();
    h.reconcile(at);
    g.release_at(at);
    let r = h.reconcile(at + MARKET_DATA_LINGER.as_millis() as i64 + 1);

    assert_eq!(r.stopped, 2);
    assert_eq!(r.clients_dropped, 1, "the venue client itself is dropped: {r:?}");
    let teardown: Vec<Call> = log
        .all()
        .into_iter()
        .filter(|c| matches!(c, Call::BeginShutdown(_) | Call::Shutdown(_)))
        .collect();
    assert_eq!(
        teardown,
        vec![Call::BeginShutdown("binance".into()), Call::Shutdown("binance".into())],
        "phase one raises every flag, THEN phase two joins: {teardown:?}"
    );
    assert_eq!(
        log.count(|c| matches!(c, Call::Unsubscribe(..))),
        0,
        "a whole-client reap does not also pay a per-key timeout"
    );
}

/// **T2c — re-acquiring inside the linger CLEARS the deadline.**
///
/// Catches a `reap` that stores an ABSOLUTE deadline at release and forgets to clear it on
/// re-acquire: a Trade window toggled off and on then loses its book 60 s later, in the exact series
/// somebody just asked for.
#[test]
fn a_key_reacquired_inside_the_linger_is_never_reaped() {
    let log = Log::default();
    let h = hub(&log);
    let s = spec("binance", "BTCUSDT.P", StreamLabel::Depth);
    let at = now();

    let mut g = h.open_session().unwrap();
    h.acquire(g.id(), &s).unwrap();
    h.reconcile(at);
    g.release_at(at);

    // Halfway through the linger: nothing yet.
    h.reconcile(at + MARKET_DATA_LINGER.as_millis() as i64 / 2);
    assert_eq!(log.count(|c| matches!(c, Call::Unsubscribe(..))), 0);

    // Re-acquire, then walk PAST the original deadline. Still nothing.
    let mut g2 = h.open_session().unwrap();
    h.acquire(g2.id(), &s).unwrap();
    h.reconcile(at + MARKET_DATA_LINGER.as_millis() as i64 + 5_000);
    assert_eq!(
        log.count(|c| matches!(c, Call::Unsubscribe(..) | Call::Shutdown(_))),
        0,
        "the re-acquire must clear the absolute deadline: {:?}",
        log.all()
    );
    // ...and the key was never re-subscribed either: the survivor was left strictly alone.
    assert_eq!(log.count(|c| matches!(c, Call::Depth(..))), 1);
    g2.release_at(at);
}

// ------------------------------------------------------------------------------------------------
// A failed venue subscribe leaves no phantom
// ------------------------------------------------------------------------------------------------

/// A `subscribe_*` that FAILS must leave the key WANTED with no subscription id, so the next pass
/// retries it — never a key the hub believes is live. That is §6.1's "connects, reports healthy,
/// delivers nothing" failure, produced by bookkeeping rather than by a socket.
#[test]
fn a_failed_venue_subscribe_leaves_no_phantom_subscription() {
    let log = Log::default();
    let h = MarketDataHub::new(builder(log.clone(), true), vec!["binance".into()]);
    let mut g = h.open_session().unwrap();
    h.acquire(g.id(), &spec("binance", "BTCUSDT.P", StreamLabel::Depth)).unwrap();

    let r = h.reconcile(now());
    assert_eq!(r.started, 0, "nothing started: {r:?}");
    assert_eq!(r.failed.len(), 1, "and the failure is REPORTED, not swallowed: {r:?}");

    // The next pass RETRIES: the key is still wanted, so the attempt count grows.
    let r2 = h.reconcile(now());
    assert_eq!(r2.failed.len(), 1, "still wanted, still retried: {r2:?}");
    assert_eq!(log.count(|c| matches!(c, Call::Depth(..))), 2, "two attempts, no phantom");
    g.release_at(now());
}

// ------------------------------------------------------------------------------------------------
// The per-lane counts and the typed key
// ------------------------------------------------------------------------------------------------

/// **A frame of a lane no key holds costs a feed thread one atomic, and a key of the lane still gets its
/// frames** (`crates/vike-datahub/src/market_data/sink.rs`'s module doc). A lane's count rises with its own
/// keys and no other lane's, a trade and a depth snapshot of the held keys are published while a book of the
/// same symbol (a lane nobody holds) is not, and every count is back at zero once the keys are reaped.
///
/// Mutation: skip `MarketDataLaneKeys::added` in `acquire` -> the held keys' frames are dropped at the count and
/// the counts read zero, red.
#[test]
fn each_lanes_count_follows_its_keys_and_a_held_key_still_gets_its_frames() {
    let log = Log::default();
    let h = hub(&log);
    let mut g = h.open_session().unwrap();
    let held = [StreamLabel::Trades, StreamLabel::Depth];
    for lane in held {
        h.acquire(g.id(), &spec("binance", "BTCUSDT.P", lane)).unwrap();
    }
    h.reconcile(now());
    for lane in StreamLabel::ALL {
        assert_eq!(h.keys_on(lane), u32::from(held.contains(&lane)), "{lane:?}");
    }

    let sink = h.sink();
    sink.trade(
        InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
        vike_marketdata::test_support::trade(1, 1.0, 1.0, false),
    );
    let level = |px| vec![L2BookLevel::new(px, 1.0)];
    sink.l2_snapshot("binance", "BTCUSDT.P", 0.1, level(1.0), level(1.1), 7);
    sink.book(
        InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
        Arc::new(vike_marketdata::L2Book::new(0.1)),
    );
    let tick = h.publish_tick();
    assert_eq!(tick.frames_produced, 2, "the trade and the snapshot, no book: {tick:?}");
    let frames = drain_market_data(g.mailbox());
    let trades = frames.iter().filter(|f| matches!(f, MarketDataFrame::Trades { .. })).count();
    let depth = frames.iter().filter(|f| matches!(f, MarketDataFrame::Depth(_))).count();
    assert_eq!((frames.len(), trades, depth), (2, 1, 1), "{frames:?}");

    let at = now();
    g.release_at(at);
    h.reconcile(at + MARKET_DATA_LINGER.as_millis() as i64 + 1);
    for lane in StreamLabel::ALL {
        assert_eq!(h.keys_on(lane), 0, "{lane:?} reaped");
    }
}

/// **A key's symbol is interned only once the hub admitted it** (`MarketDataKey`'s doc: an interned text is
/// never freed). A spec the per-venue cap refuses and a `remove` naming a key the session never held leave their
/// symbols uninterned, while an admitted spec's is interned (the positive control).
#[test]
fn only_an_admitted_key_interns_its_symbol() {
    use vike_datahub::market_data::MARKET_DATA_MAX_KEYS_PER_VENUE;
    use vike_datahub_client::market::MarketDataRefusal;
    use vike_marketdata::Symbol;

    let log = Log::default();
    let h = hub(&log);
    let mut g = h.open_session().unwrap();
    for n in 0..MARKET_DATA_MAX_KEYS_PER_VENUE {
        let symbol = format!("md-key-admitted-{n}");
        h.acquire(g.id(), &spec("bybit", &symbol, StreamLabel::Depth)).unwrap();
        assert!(Symbol::is_interned(&symbol), "an admitted key's symbol is interned");
    }
    let refused = "md-key-refused-by-the-venue-cap";
    let answer = h.acquire(g.id(), &spec("bybit", refused, StreamLabel::Depth));
    assert!(matches!(answer, Err(MarketDataRefusal::KeyCapVenue { .. })), "{answer:?}");
    assert!(!Symbol::is_interned(refused), "a refused spec interned its symbol");

    let never_held = "md-key-removed-but-never-held";
    let (_, _, released) =
        h.update(g.id(), &[], &[spec("bybit", never_held, StreamLabel::Depth)], now());
    assert!(released.is_empty());
    assert!(!Symbol::is_interned(never_held), "a remove of an unheld key interned its symbol");
    g.release_at(now());
}

/// **Keys are ordered by their WORDS** (venue, symbol, then the lane), the order the text key had, and never by a
/// venue's declaration order: `okx` is declared before `deribit` and sorts after it.
#[test]
fn keys_are_ordered_by_their_words() {
    use vike_datahub::market_data::MarketDataKey;

    let mut keys: Vec<MarketDataKey> = [
        ("okx", "A", StreamLabel::Depth),
        ("deribit", "B", StreamLabel::Depth),
        ("deribit", "A", StreamLabel::Trades),
        ("deribit", "A", StreamLabel::Quotes),
    ]
    .iter()
    .map(|(venue, symbol, lane)| MarketDataKey::of(&spec(venue, symbol, *lane)).expect("a venue"))
    .collect();
    keys.sort();
    let words: Vec<(&str, &str, StreamLabel)> =
        keys.iter().map(|k| (k.venue(), k.symbol(), k.lane)).collect();
    assert_eq!(
        words,
        [
            ("deribit", "A", StreamLabel::Quotes),
            ("deribit", "A", StreamLabel::Trades),
            ("deribit", "B", StreamLabel::Depth),
            ("okx", "A", StreamLabel::Depth),
        ]
    );
}
