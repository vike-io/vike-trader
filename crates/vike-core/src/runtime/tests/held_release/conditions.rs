//! A conditional release waits for a fresh price of its venue, at the poll and after a restart.

use super::*;
use vike_order_sessions::OrderSessions;

/// A HELD row's words: its wait (`OrderHeldView::waiting_says`, typed) put into words through the generated table,
/// what a screen runs.
fn words_of(v: &vike_execution::OrderHeldView) -> Option<String> {
    v.waiting_says.as_deref().map(|k| vike_execution::testing::said(Some(&k.code()), "?"))
}

/// The first HELD row's words ([`words_of`]).
fn waiting(c: &Core) -> Option<String> {
    c.held_release_views().first().and_then(words_of)
}

/// **A conditional release waits for its price** (time AND price), read from its engine's price board at
/// the timer, never per message: not before the price meets the level, then at the next poll.
#[test]
fn a_conditional_release_waits_for_its_price_at_the_poll() {
    let mut c = core_on(Venue::Deribit, None);
    let cond = OrderReleasePrice {
        symbol: SYM.into(),
        level: 90.0,
        side: OrderReleasePriceSide::Below,
        venue: None,
    };
    let order_client_id =
        submit(&mut c, limit("deribit", Some(OrderRelease { at: 5_000, price: Some(cond) })));
    assert_eq!(
        c.held_release_views()[0].release.and_then(|r| r.price),
        Some(cond),
        "the HELD row names the price it waits for"
    );
    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        95.0,
        0,
    );
    c.drive_due_timers(5_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "the time came, the price did not");
    assert!(c.held_release_number(&order_client_id).is_some());
    assert_eq!(
        c.cold.release_poll_due,
        Some(5_000 + crate::runtime::cold::held_release::RELEASE_PRICE_POLL_MS)
    );

    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        89.5,
        0,
    );
    c.drive_due_timers(5_500);
    assert!(c.hot.engine.client.submissions.is_empty(), "not between two polls");
    c.drive_due_timers(6_000);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "released at the poll after the price met it"
    );
    assert!(c.cold.held_releases.is_empty());
}

/// The risk clock's age bound as the live root sets it (`MAX_PRICE_AGE`): what a release's price is judged by.
fn bound() -> PriceOnlyConfig {
    PriceOnlyConfig {
        venues: Default::default(),
        sweep_interval: std::time::Duration::from_secs(30),
        max_price_age: MAX_PRICE_AGE,
        price_source: Default::default(),
    }
}

/// **A core that configures no `price_only` (the paper rehearsal cores: `vike-tradehub-core`'s `run/paper.rs`,
/// `run/multi.rs` and the xemm paper core) judges a release by the SAME bound**, `MAX_PRICE_AGE`, the one constant
/// the live root sets `PriceOnlyConfig::max_price_age` from: a paper engine's mark 61 s old holds the order.
#[test]
fn a_core_without_price_only_judges_a_release_by_the_same_bound() {
    let mut c = core_on(Venue::Deribit, Some(AccountTier::Paper));
    assert!(c.hot.config.price_only.is_none(), "the paper rehearsal cores' shape");
    assert_eq!(MAX_PRICE_AGE, std::time::Duration::from_secs(60));
    submit(&mut c, conditional("deribit", OrderReleasePriceSide::Below, 90.0));
    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        89.0,
        0,
    );
    c.drive_due_timers(61_000);
    assert!(
        c.hot.engine.client.submissions.is_empty(),
        "a mark 61 s old releases nothing here either"
    );
    assert_eq!(
        waiting(&c).as_deref(),
        Some("deribit's last X price is 61 s old, and a price older than 60 s never releases")
    );
    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        89.0,
        61_500,
    );
    c.drive_due_timers(62_000);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "a fresh one releases it to the paper client"
    );
}

fn bounded(venue: Venue) -> Core {
    let config = CoreConfig { price_only: Some(bound()), ..CoreConfig::default() };
    core_of(engine_on(venue, SYM, RecordingClient::<OrderSessions>::default()), Vec::new(), config)
}

/// A limit BUY on `venue` released at 5 000 once `SYM` is on `side` of `level`.
fn conditional(venue: &str, side: OrderReleasePriceSide, level: f64) -> OrderRequest {
    let price = Some(OrderReleasePrice { symbol: SYM.into(), level, side, venue: None });
    limit(venue, Some(OrderRelease { at: 5_000, price }))
}

/// **A STALE price never releases** (owner rule: no trading without a price): a mark that meets the level
/// but is past the 60 s bound holds the order, and its HELD row and one ring line say why; the account slot
/// the core used to read meets it too and is not read. A fresh mark that does not meet it says nothing more,
/// and a fresh one that does releases it.
#[test]
fn a_stale_mark_never_releases_and_a_fresh_one_does() {
    let mut c = bounded(Venue::Deribit);
    let order_client_id =
        submit(&mut c, conditional("deribit", OrderReleasePriceSide::Below, 90.0));
    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        89.0,
        0,
    );
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Deribit,
        SYM,
        89.0,
        MarkSource::VenueMark,
        0,
    );
    c.drive_due_timers(61_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "a mark 61 s old releases nothing");
    let why = "deribit's last X price is 61 s old, and a price older than 60 s never releases";
    assert_eq!(waiting(&c).as_deref(), Some(why));
    let (venue, symbol) = (Venue::Deribit, vike_marketdata::Symbol::new(SYM));
    let wait = NoteCoreHeldWait::PriceStale { venue, symbol, age_s: 61, max_s: 60 };
    assert_eq!(
        said(&c, NoteCoreHeldRelease::StillHeld { order: order_client_id.clone(), wait }),
        1,
        "{:?}",
        c.hot.recent
    );

    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        91.0,
        61_500,
    );
    c.drive_due_timers(62_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "fresh, and above the level");
    assert_eq!(waiting(&c), None, "a fresh price leaves nothing to say");

    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        89.0,
        62_500,
    );
    c.drive_due_timers(63_000);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "a fresh mark at the level releases it");
    assert!(c.cold.held_releases.is_empty() && c.cold.release_waiting.is_empty());
}

/// **A stale price is said ONCE however many polls pass** (defect D11): its words carry the price's age,
/// which moves every poll, so the HELD row reads the age as it is now while the ring hears one line.
#[test]
fn a_stale_price_writes_one_ring_line_however_many_polls_pass() {
    let mut c = bounded(Venue::Deribit);
    let order_client_id =
        submit(&mut c, conditional("deribit", OrderReleasePriceSide::Below, 90.0));
    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        89.0,
        0,
    );
    for poll in [61_000, 62_000, 63_000, 64_000] {
        c.drive_due_timers(poll);
    }
    assert!(c.hot.engine.client.submissions.is_empty(), "a stale mark releases nothing");
    let still =
        crate::runtime::test_support::said_note(&c, NoteCoreHeldReleaseId::StillHeld.word());
    assert_eq!(still.len(), 1, "{:?}", c.hot.recent);
    let (venue, symbol) = (Venue::Deribit, vike_marketdata::Symbol::new(SYM));
    let wait = NoteCoreHeldWait::PriceStale { venue, symbol, age_s: 61, max_s: 60 };
    let first = NoteCoreHeldRelease::StillHeld { order: order_client_id.clone(), wait };
    assert_eq!(said(&c, first), 1, "the one line is the first poll's: {:?}", c.hot.recent);
    assert_eq!(
        waiting(&c).as_deref(),
        Some("deribit's last X price is 64 s old, and a price older than 60 s never releases")
    );
}

/// **A quote-only venue releases on its bid or ask** (no venue mark on an FX venue): the side that has to
/// reach the level, the bid for above and the ask for below, so the spread is never read in the order's favour.
#[test]
fn a_quote_only_venue_releases_on_the_side_that_has_to_reach_the_level() {
    let mut c = bounded(Venue::Oanda);
    let above = submit(&mut c, conditional("oanda", OrderReleasePriceSide::Above, 100.0));
    let below = submit(&mut c, conditional("oanda", OrderReleasePriceSide::Below, 100.0));
    c.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Oanda, SYM),
        100.2,
        100.4,
        5_000,
    );
    c.drive_due_timers(5_000);
    let sent = |c: &Core| -> Vec<OrderClientId> {
        c.hot
            .engine
            .client
            .submissions
            .iter()
            .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
            .collect()
    };
    assert_eq!(sent(&c), [above.as_str()], "the bid is at 100.2, the ask is not down at 100");
    c.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Oanda, SYM),
        99.4,
        99.6,
        5_500,
    );
    c.drive_due_timers(6_000);
    assert_eq!(sent(&c), [above.as_str(), below.as_str()], "the ask came down to the level");
}

/// **A MISSING price holds the order with its reason**, said once however many polls pass, and a cancel
/// ends the order and its words.
#[test]
fn a_missing_price_holds_the_order_and_its_row_says_why() {
    let mut c = bounded(Venue::Deribit);
    let order_client_id =
        submit(&mut c, conditional("deribit", OrderReleasePriceSide::Above, 100.0));
    c.drive_due_timers(5_000);
    c.drive_due_timers(6_000);
    assert!(
        c.hot.engine.client.submissions.is_empty()
            && c.held_release_number(&order_client_id).is_some()
    );
    let why = "no price of X on deribit on this node yet";
    assert_eq!(waiting(&c).as_deref(), Some(why));
    let (venue, symbol) = (Venue::Deribit, vike_marketdata::Symbol::new(SYM));
    let wait = NoteCoreHeldWait::PriceMissing { symbol, venue };
    assert_eq!(
        said(&c, NoteCoreHeldRelease::StillHeld { order: order_client_id.clone(), wait }),
        1,
        "{:?}",
        c.hot.recent
    );
    c.apply_intent(OrderIntent::Cancel(key(order_client_id.as_str())), NOW);
    assert!(c.cold.held_releases.is_empty() && c.cold.release_waiting.is_empty());
}

/// **A LIVE core fed bars alone releases a price-held order at the first poll after a close that meets it, on bars
/// of any width.** The board stamps a close at its bar's open, and the release reads it from the instant it became
/// the price, its bar's close (`crates/vike-execution/src/price_board.rs`'s `classify_closed_bar`), so the poll reads
/// the close fresh under the 60 s bound however wide the bar. Two closed `interval` bars of `SYM` on deribit, each
/// folded through the real `Ingest::BarClose` arm half a second after it closed and polled half a second later: the
/// first (95) leaves the order held with nothing to say, the second (89) meets `below 90` and releases it.
fn bars_alone_release(interval: &str, width: i64) {
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(NOW));
    let read = Arc::clone(&clock);
    let config = CoreConfig {
        price_only: Some(bound()),
        clock: Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let engine = engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default());
    let mut c = core_of(engine, Vec::new(), config);
    submit(&mut c, conditional("deribit", OrderReleasePriceSide::Below, 90.0));
    let first_open = 36_000_000; // 10:00, on every grid
    for (k, px) in [(0, 95.0), (1, 89.0)] {
        let open = first_open + k * width;
        let close_at = open + width;
        clock.store(close_at + 500, std::sync::atomic::Ordering::Relaxed);
        c.dispatch(vike_execution::Ingest::BarClose(vike_execution::BarUpdate {
            venue: Venue::Deribit,
            symbol: SYM.into(),
            interval: vike_marketdata::test_support::bar_interval(interval),
            bar: vike_marketdata::Bar::ohlcv(open, px, px, px, px, 1.0),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
        c.drive_due_timers(close_at + 1_000);
        if k == 0 {
            assert!(c.hot.engine.client.submissions.is_empty(), "95 is above the level");
            assert_eq!(waiting(&c), None, "a {interval} close read fresh at the poll after it");
        }
    }
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "the {interval} close at 89 releases it: {:?}",
        waiting(&c)
    );
    assert!(c.cold.held_releases.is_empty());
}

#[test]
fn a_live_core_fed_one_minute_bars_alone_releases_a_price_held_order() {
    bars_alone_release("1m", 60_000);
}

#[test]
fn a_live_core_fed_one_hour_bars_alone_releases_a_price_held_order() {
    bars_alone_release("1h", 3_600_000);
}

/// **Restart: a held conditional order waits for a price the restarted node reads, never one from
/// before.** Assembled from the journal's held orders (`CoreConfig::held_releases`, the restart shape)
/// with the last price before the restart, which meets the level, still on the board and the account
/// slot: it holds and says why at the first boundary; a fresh quote releases it.
#[test]
fn after_a_restart_a_conditional_order_waits_for_a_fresh_price() {
    let req = conditional("deribit", OrderReleasePriceSide::Below, 90.0);
    let req = OrderRequest { order_client_id: key("hr"), ..req };
    let config = CoreConfig {
        held_releases: vec![vike_journal::OrderHeldRelease {
            route_key: vike_execution::testing::account_key("deribit"),
            request: req,
        }],
        price_only: Some(bound()),
        ..CoreConfig::default()
    };
    let mut engine = engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default());
    engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        89.0,
        1_000,
    );
    engine.account.set_mark_from(
        vike_model::Venue::Deribit,
        SYM,
        89.0,
        MarkSource::VenueMark,
        1_000,
    );
    let mut c = core_of(engine, Vec::new(), config);
    c.drive_due_timers(121_000); // the first boundary, two minutes after that price
    assert!(c.hot.engine.client.submissions.is_empty(), "a price from before the restart");
    let why = "deribit's last X price is 120 s old, and a price older than 60 s never releases";
    assert_eq!(waiting(&c).as_deref(), Some(why));

    c.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
        88.5,
        89.0,
        121_500,
    );
    c.drive_due_timers(122_000);
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "the fresh ask at the level releases it: {sent:?}");
    assert_eq!(sent[0].order_client_id, key("hr"));
}

/// A core whose order engine is ibkr (`SYM`) and whose second engine is binance on `BTCUSDT`: the
/// price venue of decision 0267's 2.13, judged under the 60 s bound.
fn ibkr_and_binance() -> Core {
    let config = CoreConfig { price_only: Some(bound()), ..CoreConfig::default() };
    let binance = engine_on(Venue::Binance, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    core_of(
        engine_on(Venue::Ibkr, SYM, RecordingClient::<OrderSessions>::default()),
        vec![(1_000.0, binance)],
        config,
    )
}

/// A limit BUY on ibkr released at 5 000 once `BTCUSDT` on `venue` is at or above `level`.
fn on_venue(venue: &str, level: f64) -> OrderRequest {
    let price = Some(OrderReleasePrice {
        symbol: "BTCUSDT".into(),
        level,
        side: OrderReleasePriceSide::Above,
        venue: Some(Venue::from_word(venue).expect("a roster venue")),
    });
    limit("ibkr", Some(OrderRelease { at: 5_000, price }))
}

/// **A price condition that names another venue reads THAT venue's board** (decision 0267's 2.13): held on
/// ibkr, its condition on binance's `BTCUSDT`. The order's own engine's price of the symbol is never read
/// (missing on binance: it waits and says so); a fresh binance price below the level waits saying nothing;
/// one at the level releases it on ibkr, as the plain order, and its words go with it.
#[test]
fn a_condition_on_another_venue_waits_for_that_venues_fresh_price_and_releases_on_its_own() {
    let mut c = ibkr_and_binance();
    let order_client_id = submit(&mut c, on_venue("binance", 100_000.0));
    assert!(c.held_release_number(&order_client_id).is_some(), "held by the core, not refused");
    let held = NoteCoreHeldRelease::HeldOnVenuePrice {
        order: order_client_id.clone(),
        at: 5_000,
        symbol: vike_marketdata::Symbol::new("BTCUSDT"),
        venue: Venue::Binance,
        side: OrderReleasePriceSide::Above,
        level: 100_000.0,
    };
    assert_eq!(said(&c, held), 1, "{:?}", c.hot.recent);
    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Ibkr, "BTCUSDT"),
        200_000.0,
        5_000,
    );
    c.drive_due_timers(5_000);
    assert!(
        c.hot.engine.client.submissions.is_empty(),
        "the order's own venue is not the price venue"
    );
    let why = "no price of BTCUSDT on binance on this node yet";
    assert_eq!(waiting(&c).as_deref(), Some(why));

    c.hot.extra_engines[0].1.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT"),
        99_000.0,
        5_500,
    );
    c.drive_due_timers(6_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "fresh, below the level");
    assert_eq!(waiting(&c), None, "a fresh price leaves nothing to say");

    c.hot.extra_engines[0].1.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT"),
        100_500.0,
        6_500,
    );
    c.drive_due_timers(7_000);
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "released on ibkr: {sent:?}");
    assert_eq!((sent[0].venue.word(), sent[0].release), ("ibkr", None));
    assert!(
        c.hot.extra_engines[0].1.client.submissions.is_empty(),
        "the price venue is never traded"
    );
    assert!(c.cold.held_releases.is_empty() && c.cold.release_waiting.is_empty());
}

/// **A stale price on the price venue never releases, and no account of that venue says so**: binance's
/// mark meets the level but is 61 s old; a condition naming okx, which runs no engine here, waits with
/// its own words. Neither is ever sent.
#[test]
fn a_stale_or_absent_price_venue_holds_the_order_and_says_why() {
    let mut c = ibkr_and_binance();
    let stale = submit(&mut c, on_venue("binance", 100_000.0));
    let absent = submit(&mut c, on_venue("okx", 100_000.0));
    c.hot.extra_engines[0].1.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT"),
        101_000.0,
        0,
    );
    c.drive_due_timers(61_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing is released");
    let words = |order_client_id: &str| {
        c.held_release_views()
            .into_iter()
            .find(|v| v.order_client_id == key(order_client_id))
            .and_then(|v| words_of(&v))
    };
    let old =
        "binance's last BTCUSDT price is 61 s old, and a price older than 60 s never releases";
    assert_eq!(words(stale.as_str()).as_deref(), Some(old));
    let none = "no okx account runs on this node now, so its BTCUSDT price is not read";
    assert_eq!(words(absent.as_str()).as_deref(), Some(none));
    let symbol = vike_marketdata::Symbol::new("BTCUSDT");
    let wait = NoteCoreHeldWait::NoVenueAccount { venue: Venue::Okx, symbol };
    assert_eq!(
        said(&c, NoteCoreHeldRelease::StillHeld { order: absent, wait }),
        1,
        "{:?}",
        c.hot.recent
    );
}

/// **Restart: a cross-venue condition waits for a FRESH price of its venue, never one from before.** The
/// journal's held order comes back (`CoreConfig::held_releases`) beside binance's last price, which meets
/// the level but is two minutes old: it waits and says why; a fresh binance quote releases it on ibkr.
#[test]
fn after_a_restart_a_cross_venue_condition_waits_for_a_fresh_price_of_its_venue() {
    let req = OrderRequest { order_client_id: key("xv"), ..on_venue("binance", 100_000.0) };
    let config = CoreConfig {
        held_releases: vec![vike_journal::OrderHeldRelease {
            route_key: vike_execution::testing::account_key("ibkr"),
            request: req,
        }],
        price_only: Some(bound()),
        ..CoreConfig::default()
    };
    let mut binance =
        engine_on(Venue::Binance, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    binance.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT"),
        101_000.0,
        1_000,
    );
    let ibkr = engine_on(Venue::Ibkr, SYM, RecordingClient::<OrderSessions>::default());
    let mut c = core_of(ibkr, vec![(1_000.0, binance)], config);
    c.drive_due_timers(121_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "a price from before the restart");
    let why =
        "binance's last BTCUSDT price is 120 s old, and a price older than 60 s never releases";
    assert_eq!(waiting(&c).as_deref(), Some(why));

    c.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT"),
        100_100.0,
        100_200.0,
        121_500,
    );
    c.drive_due_timers(122_000);
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "the fresh bid at the level releases it: {sent:?}");
    assert_eq!(sent[0].order_client_id, key("xv"));
}
