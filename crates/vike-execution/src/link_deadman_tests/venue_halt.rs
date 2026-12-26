//! The venue halt: the overlay a trip records, its release when no link of the venue is down, a node-wide resume.

use super::*;

/// (s9e) `take_halt` hands back ONE venue's overlay (the engines and their priors) and leaves every
/// other venue's in place; a venue the latch did not halt answers `None`.
#[test]
fn take_halt_removes_one_venues_overlay_only() {
    let mut dm = latch(1000, &["binance", "okx"]);
    dm.record_halt(Venue::Binance, 0, TradingState::Reducing);
    dm.record_halt(Venue::Okx, 1, TradingState::Active);

    let taken = dm.take_halt(Venue::Binance).expect("binance was halted");
    assert_eq!(taken.get(&0), Some(&TradingState::Reducing));
    assert!(!dm.is_venue_halted(Venue::Binance) && dm.is_venue_halted(Venue::Okx));
    assert!(dm.take_halt(Venue::Binance).is_none() && dm.take_halt(Venue::Bybit).is_none());
}

/// (s10) The venue-scoped halt overlay (decision 0180): a halted venue is released only when NONE of
/// its windows is down, in any source or symbol; a sibling venue's outage holds nothing of it; the
/// FIRST prior wins; and `clear_halts` forgets everything.
#[test]
fn a_halted_venue_is_released_only_when_none_of_its_links_is_down() {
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
        Venue::Okx,
        "ETH-USDT-SWAP".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    assert_eq!(dm.check(2_000, &none()).len(), 3);
    dm.record_halt(Venue::Binance, 0, TradingState::Reducing);
    dm.record_halt(Venue::Binance, 0, TradingState::Halted); // a second trip keeps the FIRST prior
    assert!(dm.is_venue_halted(Venue::Binance) && !dm.is_venue_halted(Venue::Okx));
    assert_eq!(dm.prior_of(0), Some(TradingState::Reducing));
    assert_eq!(dm.prior_of(1), None);

    // One of binance's two windows closes, the other (a different symbol and source) stays down.
    dm.observe(Venue::Binance, "BTCUSDT".into(), DeadManLinkSource::Venue, FeedStatus::Live, 2_100);
    assert!(dm.take_recovered().is_empty(), "a link of the venue is still down");
    // okx coming back changes nothing for binance.
    dm.observe(
        Venue::Okx,
        "ETH-USDT-SWAP".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Live,
        2_150,
    );
    assert!(dm.take_recovered().is_empty());

    dm.observe(
        Venue::Binance,
        "ETHUSDT".into(),
        DeadManLinkSource::StrategyLink,
        FeedStatus::Live,
        2_200,
    );
    let back = dm.take_recovered();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].0, Venue::Binance);
    assert_eq!(back[0].1.get(&0), Some(&TradingState::Reducing));
    assert!(!dm.is_venue_halted(Venue::Binance), "released once");
    assert!(dm.take_recovered().is_empty());
}

/// (s11) A window that is FORGOTTEN (the account was stopped on purpose) or DISCARDED (an idle price-only
/// venue) frees the venue too: no `Live` will ever come for either.
#[test]
fn a_forgotten_or_discarded_window_releases_the_venue() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::TradeLink,
        FeedStatus::Disconnected,
        0,
    );
    assert_eq!(dm.check(2_000, &none()).len(), 1);
    dm.record_halt(Venue::Binance, 0, TradingState::Active);
    dm.forget_trade_link(Venue::Binance, "BTCUSDT".into());
    assert_eq!(dm.take_recovered().len(), 1, "forgotten");

    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        3_000,
    );
    assert_eq!(dm.check(5_000, &none()).len(), 1);
    dm.record_halt(Venue::Binance, 0, TradingState::Active);
    let idle = [Venue::Binance];
    let _ = dm.check(6_000, &idle);
    assert_eq!(dm.take_recovered().len(), 1, "discarded");
}

/// (s12) A node-wide RAISE lifts the recorded priors (never lowers one), and `clear_halts` forgets all.
#[test]
fn raise_priors_only_raises_and_clear_halts_forgets() {
    let mut dm = latch(1000, &["binance"]);
    dm.record_halt(Venue::Binance, 0, TradingState::Active);
    dm.record_halt(Venue::Binance, 1, TradingState::Halted);
    dm.raise_priors(TradingState::Reducing);
    assert_eq!(dm.prior_of(0), Some(TradingState::Reducing));
    assert_eq!(dm.prior_of(1), Some(TradingState::Halted), "never lowered");
    dm.clear_halts();
    assert!(!dm.is_venue_halted(Venue::Binance));
    assert_eq!(dm.prior_of(0), None);
}

/// (s13) A node-wide resume forgets the halt of a venue none of whose windows is open, and KEEPS the
/// halt of one with a window still open, the priors replaced by the operator's state. A link only
/// remembered down across idleness keeps nothing (the sweep releases that venue anyway).
#[test]
fn a_node_wide_resume_keeps_only_the_halt_of_a_venue_whose_link_is_down() {
    let mut dm = latch(1000, &["binance", "okx"]);
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::TradeLink,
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
    dm.record_halt(Venue::Binance, 0, TradingState::Reducing);
    dm.record_halt(Venue::Okx, 1, TradingState::Active);
    dm.observe(
        Venue::Okx,
        "ETH-USDT-SWAP".into(),
        DeadManLinkSource::Venue,
        FeedStatus::Live,
        2_100,
    );

    let kept = dm.resume_halts(TradingState::Active);

    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].0, Venue::Binance);
    assert_eq!(kept[0].1.len(), 1, "the down link is named: {:?}", kept[0].1);
    assert!(dm.is_venue_halted(Venue::Binance) && !dm.is_venue_halted(Venue::Okx));
    assert_eq!(
        dm.prior_of(0),
        Some(TradingState::Active),
        "the operator's state, not the old prior"
    );

    // A link only REMEMBERED down while its venue is idle is no hold: `take_recovered` releases such a
    // venue at the next sweep (decision 0180: "discarded as idle is a release"), so the node-wide resume
    // does not keep it either (it would log "left halted" for a halt that ends within a sweep).
    dm.remember_down(Venue::Okx, "ETH-USDT-SWAP".into(), DeadManLinkSource::Venue);
    dm.record_halt(Venue::Okx, 1, TradingState::Active);
    let kept = dm.resume_halts(TradingState::Active);
    assert_eq!(kept.len(), 1, "only binance's OPEN window keeps a halt: {kept:?}");
    assert_eq!(kept[0].0, Venue::Binance);
    assert!(!dm.is_venue_halted(Venue::Okx), "the parked-link venue is released by the resume");
    assert!(dm.take_recovered().is_empty(), "binance's window is still open");
    assert_eq!(
        dm.down_links(Venue::Okx).len(),
        1,
        "...and the parked link is still remembered down"
    );
}

/// (o1) ⚠ **The trip, cancel and release ORDER is the words' order**, as it was when the latch was keyed by
/// the words: `Venue` has no `Ord`, and its declaration order and its stable codes both differ from its words'
/// (`aster` sorts first and landed 13th). Every venue armed and disclosed down in the DECLARATION order trips
/// in the words' order, symbol by symbol, and their halts come back in it too; the sweep cancels one pass per
/// venue in its trips' order (`sweep_link_deadman`).
#[test]
fn the_trip_and_release_order_is_the_words_order() {
    let mut dm = DeadManLink::new(&DeadManLinkConfig {
        grace: Duration::from_millis(1000),
        action: DeadManAction::CancelAllAndHalt,
        venues: Venue::ALL.into_iter().collect(),
        clock: None,
    });
    for venue in Venue::ALL {
        for symbol in ["ETHUSDT", "BTCUSDT"] {
            dm.observe(venue, symbol.into(), DeadManLinkSource::Venue, FeedStatus::Disconnected, 0);
        }
    }
    let mut words: Vec<&str> = Venue::WORDS.to_vec();
    words.sort_unstable();
    let want: Vec<(String, String)> = words
        .iter()
        .flat_map(|w| {
            [(w.to_string(), "BTCUSDT".to_string()), (w.to_string(), "ETHUSDT".to_string())]
        })
        .collect();
    assert_eq!(keys(&mut dm, 1001), want, "trips in the words' order, never the declaration's");

    for (index, venue) in Venue::ALL.into_iter().enumerate() {
        dm.record_halt(venue, index, TradingState::Active);
    }
    for venue in Venue::ALL {
        for symbol in ["ETHUSDT", "BTCUSDT"] {
            dm.observe(venue, symbol.into(), DeadManLinkSource::Venue, FeedStatus::Live, 2000);
        }
    }
    let released: Vec<&str> = dm.take_recovered().into_iter().map(|(v, _)| v.word()).collect();
    assert_eq!(released, words, "the halts come back in the words' order too");
}

/// (s14) A venue-level halt with no engine behind it is a halt: `is_venue_halted` answers it, it
/// holds no engine prior, and the venue's re-arm releases it like any other.
#[test]
fn a_venue_halt_without_an_engine_is_held_and_released_with_the_venue() {
    let mut dm = latch(1000, &["binance"]);
    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::TradeLink,
        FeedStatus::Disconnected,
        0,
    );
    assert_eq!(dm.check(2_000, &none()).len(), 1);
    dm.record_venue_halt(Venue::Binance);
    assert!(dm.is_venue_halted(Venue::Binance));
    assert_eq!(dm.prior_of(0), None);
    assert!(dm.take_recovered().is_empty(), "the link is still down");

    dm.observe(
        Venue::Binance,
        "BTCUSDT".into(),
        DeadManLinkSource::TradeLink,
        FeedStatus::Live,
        2_100,
    );
    let back = dm.take_recovered();
    assert_eq!(back.len(), 1);
    assert!(back[0].1.is_empty(), "no engine to restore");
    assert!(!dm.is_venue_halted(Venue::Binance));
}
