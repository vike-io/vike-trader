use super::*;
use vike_model::Venue;

/// The venue the tests' one-venue boards price on.
const V: Venue = Venue::Sim;

/// `venue`'s `symbol`, typed once here.
fn k(venue: Venue, symbol: &str) -> InstrumentKey {
    InstrumentKey::new(venue, symbol)
}

#[test]
fn setters_fill_the_matching_slot() {
    let mut b = PriceBoard::default();
    b.set_mark(k(Venue::Bybit, "BTCUSDT"), 50_000.0, 1_000);
    b.set_quote(k(Venue::Bybit, "BTCUSDT"), 49_999.0, 50_001.0, 1_001);
    b.set_last_trade(k(Venue::Bybit, "BTCUSDT"), 50_000.5, 1_002);
    b.set_bar_close(k(Venue::Bybit, "BTCUSDT"), 49_990.0, 1_003);
    let c = b.cell(k(Venue::Bybit, "BTCUSDT")).expect("cell exists");
    assert_eq!(c.mark, Some((50_000.0, 1_000)));
    assert_eq!(c.bid, Some((49_999.0, 1_001)));
    assert_eq!(c.ask, Some((50_001.0, 1_001)));
    assert_eq!(c.last_trade, Some((50_000.5, 1_002)));
    assert_eq!(c.bar_close, Some((49_990.0, 1_003)));
}

#[test]
fn later_write_overwrites_same_slot_only() {
    let mut b = PriceBoard::default();
    b.set_mark(k(Venue::Okx, "ETHUSDT"), 3_000.0, 1);
    b.set_mark(k(Venue::Okx, "ETHUSDT"), 3_001.0, 2);
    let c = b.cell(k(Venue::Okx, "ETHUSDT")).unwrap();
    assert_eq!(c.mark, Some((3_001.0, 2)));
    assert_eq!(c.bid, None);
}

#[test]
fn non_positive_and_nan_prices_are_ignored() {
    let mut b = PriceBoard::default();
    b.set_mark(k(Venue::Bybit, "X"), 0.0, 1);
    b.set_mark(k(Venue::Bybit, "X"), -1.0, 2);
    b.set_mark(k(Venue::Bybit, "X"), f64::NAN, 3);
    b.set_last_trade(k(Venue::Bybit, "X"), 0.0, 4);
    b.set_bar_close(k(Venue::Bybit, "X"), -5.0, 5);
    assert!(b.cell(k(Venue::Bybit, "X")).is_none(), "no slot may be created by dead prices");
    // a quote with ONE dead side stores only the live side
    b.set_quote(k(Venue::Bybit, "X"), 0.0, 101.0, 6);
    let c = b.cell(k(Venue::Bybit, "X")).unwrap();
    assert_eq!(c.bid, None);
    assert_eq!(c.ask, Some((101.0, 6)));
}

#[test]
fn cells_are_venue_scoped() {
    let mut b = PriceBoard::default();
    b.set_mark(k(Venue::Bybit, "BTCUSDT"), 1.0, 1);
    b.set_mark(k(Venue::Okx, "BTCUSDT"), 2.0, 1);
    assert_eq!(b.cell(k(Venue::Bybit, "BTCUSDT")).unwrap().mark, Some((1.0, 1)));
    assert_eq!(b.cell(k(Venue::Okx, "BTCUSDT")).unwrap().mark, Some((2.0, 1)));
}

fn full_cell() -> PriceBoard {
    let mut b = PriceBoard::default();
    b.set_mark(k(V, "S"), 100.0, 1_000);
    b.set_quote(k(V, "S"), 99.0, 101.0, 2_000);
    b.set_last_trade(k(V, "S"), 100.5, 3_000);
    b.set_bar_close(k(V, "S"), 98.0, 4_000);
    b
}

#[test]
fn chain_prefers_fresh_mark_then_side_quote_then_trade_then_bar() {
    let b = full_cell();
    let config = PriceBoardConfig::default();
    // 1. mark wins when enabled
    assert_eq!(
        b.resolve(k(V, "S"), true, 5_000, &config),
        PriceBoardResolution::Priced { price: 100.0, source: PriceSource::Mark, timestamp: 1_000 }
    );
    // 2. mark disabled -> side-appropriate quote: Bid for long, Ask for short
    let config_nm = PriceBoardConfig { use_mark: false, ..PriceBoardConfig::default() };
    assert_eq!(
        b.resolve(k(V, "S"), true, 5_000, &config_nm),
        PriceBoardResolution::Priced { price: 99.0, source: PriceSource::Bid, timestamp: 2_000 }
    );
    assert_eq!(
        b.resolve(k(V, "S"), false, 5_000, &config_nm),
        PriceBoardResolution::Priced { price: 101.0, source: PriceSource::Ask, timestamp: 2_000 }
    );
}

#[test]
fn stale_sources_fall_through_the_chain() {
    let b = full_cell();
    // everything but bar_close aged out at now=10_000
    let config = PriceBoardConfig {
        use_mark: true,
        mark_max_age_ms: Some(1_000), // mark ts 1_000, age 9_000 -> stale
        quote_max_age_ms: Some(1_000), // quote ts 2_000, age 8_000 -> stale
        trade_max_age_ms: Some(1_000), // trade ts 3_000, age 7_000 -> stale
        bar_max_age_ms: None,         // no limit -> fresh
        stale_fallback: false,        // bar is fresh here; fallback irrelevant (default off)
        last_known_by_recency: false,
    };
    assert_eq!(
        b.resolve(k(V, "S"), true, 10_000, &config),
        PriceBoardResolution::Priced {
            price: 98.0,
            source: PriceSource::BarClose,
            timestamp: 4_000
        }
    );
}

/// A cell holding ONLY a bar close (`classify_cell`'s short path) is answered as the walk answers it: fresh for
/// either side within its window, the last-known floor past it (priced only under `stale_fallback`), and a side
/// quote written beside it takes the walk again, where the quote outranks it.
#[test]
fn a_bar_close_only_cell_is_answered_by_its_rung() {
    let mut b = PriceBoard::default();
    b.set_bar_close(k(V, "S"), 98.0, 4_000);
    let open = PriceBoardConfig::default();
    let fresh = MarkStatus::Fresh { price: 98.0, source: PriceSource::BarClose, timestamp: 4_000 };
    assert_eq!(b.classify(k(V, "S"), true, 10_000, &open), fresh);
    assert_eq!(b.classify(k(V, "S"), false, 10_000, &open), fresh);
    let windowed = PriceBoardConfig { bar_max_age_ms: Some(1_000), ..open };
    assert_eq!(
        b.classify(k(V, "S"), true, 10_000, &windowed),
        MarkStatus::Stale {
            price: 98.0,
            source: PriceSource::BarClose,
            timestamp: 4_000,
            age_ms: 6_000
        }
    );
    assert_eq!(b.resolve(k(V, "S"), true, 10_000, &windowed), PriceBoardResolution::Missing);
    let floor = PriceBoardConfig { stale_fallback: true, ..windowed };
    assert_eq!(
        b.resolve(k(V, "S"), true, 10_000, &floor),
        PriceBoardResolution::Stale {
            price: 98.0,
            source: PriceSource::BarClose,
            timestamp: 4_000
        }
    );
    b.set_quote(k(V, "S"), 97.0, 99.0, 5_000);
    assert_eq!(
        b.classify(k(V, "S"), true, 10_000, &open),
        MarkStatus::Fresh { price: 97.0, source: PriceSource::Bid, timestamp: 5_000 }
    );
}

/// **`classify_closed_bar` ages a bar close from when it became the price**: a closed bar from its close, a forming
/// one and one heard late from their hearing at the latest, and the stamp (the open) when the cell's last price is
/// not that close or the width is 0. Under a 60 s window, a 1m bar opened at 0 and written at 60.5 s.
#[test]
fn a_bar_close_is_aged_from_the_instant_it_became_the_price() {
    const MIN: i64 = 60_000;
    let window = PriceBoardConfig { bar_max_age_ms: Some(MIN), ..PriceBoardConfig::default() };
    let close = |at: i64| {
        let mut b = PriceBoard::default();
        b.set_bar_close_slot(&mut None, k(V, "S"), 95.0, 0, at);
        b
    };
    let stale = |timestamp: i64, age_ms: i64| MarkStatus::Stale {
        price: 95.0,
        source: PriceSource::BarClose,
        timestamp,
        age_ms,
    };
    let b = close(60_500);
    assert_eq!(
        b.classify(k(V, "S"), true, 61_000, &window),
        stale(0, 61_000),
        "the stamp is the open"
    );
    assert_eq!(
        b.classify_closed_bar(k(V, "S"), true, 61_000, &window, MIN),
        MarkStatus::Fresh { price: 95.0, source: PriceSource::BarClose, timestamp: MIN }
    );
    assert_eq!(b.classify_closed_bar(k(V, "S"), true, 61_000, &window, 0), stale(0, 61_000));
    assert_eq!(b.classify_closed_bar(k(V, "S"), true, 121_000, &window, MIN), stale(MIN, 61_000));
    // a forming bar's close, written mid-bar: the price of its writing
    assert_eq!(
        close(30_000).classify_closed_bar(k(V, "S"), true, 95_000, &window, MIN),
        stale(30_000, 65_000)
    );
    // a bar heard an hour late is as old as its close
    assert_eq!(
        close(3_600_000).classify_closed_bar(k(V, "S"), true, 3_600_500, &window, MIN),
        stale(MIN, 3_540_500)
    );
    // a later tick's price is the cell's last price: the rung reads its stamp again
    let mut b = close(60_500);
    b.set_last(k(V, "S"), 96.0, crate::MarkSource::TradeTick, 60_700);
    assert_eq!(b.classify_closed_bar(k(V, "S"), true, 61_000, &window, MIN), stale(0, 61_000));
    assert_eq!(
        PriceBoard::default().classify_closed_bar(k(V, "S"), true, 0, &window, MIN),
        MarkStatus::Missing
    );
}

#[test]
fn freshness_boundary_is_inclusive_at_exactly_max_age() {
    let mut b = PriceBoard::default();
    b.set_mark(k(V, "S"), 100.0, 1_000);
    let config = PriceBoardConfig {
        use_mark: true,
        mark_max_age_ms: Some(500),
        ..PriceBoardConfig::default()
    };
    // age == max_age (500) -> still FRESH (the impl's `fresh` uses strict `>`)
    assert_eq!(
        b.resolve(k(V, "S"), true, 1_500, &config),
        PriceBoardResolution::Priced { price: 100.0, source: PriceSource::Mark, timestamp: 1_000 }
    );
    // age == max_age + 1 (501) -> stale; only mark is set, so falls through to Missing
    assert_eq!(b.resolve(k(V, "S"), true, 1_501, &config), PriceBoardResolution::Missing);
}

/// A venue mark nothing refreshes any more (a fill's, a mark lane that stopped) yields to a live quote stamped more
/// than the streamed-mark window after it, under the default cfg (no freshness window): the price no longer freezes
/// at the mark (the CI box's flat `deribit` engine, 2026-11-09, valued at about 73,701.7 for over an hour). At the
/// window's edge the mark still wins.
#[test]
fn a_stale_mark_yields_to_a_fresher_quote() {
    let w = crate::DEFAULT_MARK_STALENESS_MS;
    let config = PriceBoardConfig::default();
    let mut b = PriceBoard::default();
    b.set_mark(k(Venue::Deribit, "BTC-PERPETUAL"), 73_701.7, 1_000);
    b.set_quote(k(Venue::Deribit, "BTC-PERPETUAL"), 80_000.0, 80_001.0, 1_000 + w);
    assert_eq!(
        b.resolve(k(Venue::Deribit, "BTC-PERPETUAL"), true, 1_000 + w, &config),
        PriceBoardResolution::Priced {
            price: 73_701.7,
            source: PriceSource::Mark,
            timestamp: 1_000
        },
        "a quote at the window's edge: the mark still wins"
    );
    let at = 1_001 + w;
    b.set_quote(k(Venue::Deribit, "BTC-PERPETUAL"), 80_000.0, 80_001.0, at);
    assert_eq!(
        b.resolve(k(Venue::Deribit, "BTC-PERPETUAL"), true, at, &config),
        PriceBoardResolution::Priced { price: 80_000.0, source: PriceSource::Bid, timestamp: at },
        "past it, a long is valued at the bid"
    );
    assert_eq!(
        b.resolve(k(Venue::Deribit, "BTC-PERPETUAL"), false, at, &config),
        PriceBoardResolution::Priced { price: 80_001.0, source: PriceSource::Ask, timestamp: at },
        "and a short at the ask"
    );
}

/// The other half, today's behaviour: a mark stamped after the quote wins, and so does one a faster quote feed
/// overtakes by less than the window (a live 1s mark stream beside a quote stream).
#[test]
fn a_fresh_mark_beats_an_older_quote() {
    let config = PriceBoardConfig::default();
    let mut b = PriceBoard::default();
    b.set_quote(k(Venue::Bybit, "BTCUSDT"), 49_999.0, 50_001.0, 1_000);
    b.set_mark(k(Venue::Bybit, "BTCUSDT"), 50_000.0, 60_000);
    let mark = PriceBoardResolution::Priced {
        price: 50_000.0,
        source: PriceSource::Mark,
        timestamp: 60_000,
    };
    assert_eq!(
        b.resolve(k(Venue::Bybit, "BTCUSDT"), true, 60_000, &config),
        mark,
        "an older quote"
    );
    b.set_quote(k(Venue::Bybit, "BTCUSDT"), 49_998.0, 50_002.0, 60_900);
    assert_eq!(
        b.resolve(k(Venue::Bybit, "BTCUSDT"), true, 60_900, &config),
        mark,
        "a quote 900 ms later"
    );
}

#[test]
fn one_sided_quote_falls_to_next_source_for_the_missing_side() {
    let mut b = PriceBoard::default();
    b.set_quote(k(V, "S"), 99.0, 0.0, 1_000); // bid only
    b.set_last_trade(k(V, "S"), 100.5, 2_000);
    let config = PriceBoardConfig { use_mark: false, ..PriceBoardConfig::default() };
    // long -> bid exists
    assert_eq!(
        b.resolve(k(V, "S"), true, 3_000, &config),
        PriceBoardResolution::Priced { price: 99.0, source: PriceSource::Bid, timestamp: 1_000 }
    );
    // short -> no ask -> falls to last trade
    assert_eq!(
        b.resolve(k(V, "S"), false, 3_000, &config),
        PriceBoardResolution::Priced {
            price: 100.5,
            source: PriceSource::LastTrade,
            timestamp: 2_000
        }
    );
}

#[test]
fn unknown_symbol_and_empty_cell_resolve_missing() {
    let b = PriceBoard::default();
    assert_eq!(
        b.resolve(k(V, "NOPE"), true, 1, &PriceBoardConfig::default()),
        PriceBoardResolution::Missing
    );
}

#[test]
fn note_tracks_missing_and_rearms_on_recovery() {
    let mut b = PriceBoard::default();
    let miss = PriceBoardResolution::Missing;
    b.note(k(V, "S"), &miss);
    b.note(k(V, "S"), &miss); // second miss of the same episode: still tracked once
    assert_eq!(b.missing_price_instruments(V), vec![vike_marketdata::Symbol::from("S")]);
    // recovery clears the set (and re-arms the warn for a future episode)
    let ok = PriceBoardResolution::Priced { price: 1.0, source: PriceSource::Mark, timestamp: 1 };
    b.note(k(V, "S"), &ok);
    assert!(b.missing_price_instruments(V).is_empty());
    // a new episode is tracked again
    b.note(k(V, "S"), &miss);
    assert_eq!(b.missing_price_instruments(V), vec![vike_marketdata::Symbol::from("S")]);
}

// --- last-known floor (rung 5) + classify (Ext 1) -----------------------------------------

/// Aged-out windows on every rung (all `Some(1)`), so at a late `now` the fresh chain finds
/// nothing and the last-known floor is what's under test.
fn all_aged() -> PriceBoardConfig {
    PriceBoardConfig {
        mark_max_age_ms: Some(1),
        quote_max_age_ms: Some(1),
        trade_max_age_ms: Some(1),
        bar_max_age_ms: Some(1),
        ..PriceBoardConfig::default()
    }
}

/// THE inert guarantee: a FRESH venue mark early-returns `Priced { Mark }` no matter how
/// `stale_fallback` is set — the common case is byte-identical, the floor only ever helps a
/// stale-everywhere cell.
#[test]
fn fresh_mark_is_byte_identical_regardless_of_stale_fallback() {
    let b = full_cell();
    let want =
        PriceBoardResolution::Priced { price: 100.0, source: PriceSource::Mark, timestamp: 1_000 };
    assert_eq!(b.resolve(k(V, "S"), true, 5_000, &PriceBoardConfig::default()), want);
    assert_eq!(
        b.resolve(
            k(V, "S"),
            true,
            5_000,
            &PriceBoardConfig { stale_fallback: true, ..Default::default() }
        ),
        want
    );
}

/// `classify` reports Fresh / Stale / Missing independent of `stale_fallback`.
#[test]
fn classify_buckets_fresh_stale_and_missing() {
    let b = full_cell();
    assert_eq!(
        b.classify(k(V, "S"), true, 5_000, &PriceBoardConfig::default()),
        MarkStatus::Fresh { price: 100.0, source: PriceSource::Mark, timestamp: 1_000 }
    );
    // every window aged out -> Stale, highest-priority present slot = mark
    assert_eq!(
        b.classify(k(V, "S"), true, 100_000, &all_aged()),
        MarkStatus::Stale {
            price: 100.0,
            source: PriceSource::Mark,
            timestamp: 1_000,
            age_ms: 99_000
        }
    );
    // unknown symbol -> Missing (classify is stale_fallback-independent)
    assert_eq!(b.classify(k(V, "NOPE"), true, 1, &all_aged()), MarkStatus::Missing);
}

/// The behavior switch: the SAME aged-out cell resolves `Missing` with the floor OFF (today's
/// behavior) and `Stale` with it ON — carrying the highest-priority surviving slot.
#[test]
fn stale_fallback_flips_missing_to_last_known() {
    let b = full_cell();
    assert_eq!(b.resolve(k(V, "S"), true, 100_000, &all_aged()), PriceBoardResolution::Missing);
    assert_eq!(
        b.resolve(
            k(V, "S"),
            true,
            100_000,
            &PriceBoardConfig { stale_fallback: true, ..all_aged() }
        ),
        PriceBoardResolution::Stale { price: 100.0, source: PriceSource::Mark, timestamp: 1_000 }
    );
}

/// Last-known picks by CHAIN PRIORITY, not recency: with the mark rung disabled the floor
/// falls to the side quote (Bid for a long) even though last-trade / bar-close are NEWER.
#[test]
fn last_known_follows_chain_priority_not_recency() {
    let b = full_cell();
    let on = PriceBoardConfig {
        use_mark: false,
        mark_max_age_ms: Some(1),
        quote_max_age_ms: Some(1),
        trade_max_age_ms: Some(1),
        bar_max_age_ms: Some(1),
        stale_fallback: true,
        last_known_by_recency: false,
    };
    assert_eq!(
        b.resolve(k(V, "S"), true, 100_000, &on),
        PriceBoardResolution::Stale { price: 99.0, source: PriceSource::Bid, timestamp: 2_000 }
    );
}

/// The OPT-IN twin of the test above: with `last_known_by_recency` the floor is the NEWEST slot, whatever its
/// rung. `full_cell` stamps the mark at 1_000, the quote at 2_000, the trade at 3_000 and the bar close at 4_000,
/// so the same aged-out cell that answered the bid by priority answers the bar close by recency; a tie goes to the
/// higher rung; the default (false) is the priority answer, and the fresh path never reads the flag.
#[test]
fn last_known_by_recency_takes_the_newest_slot_and_a_tie_keeps_the_higher_rung() {
    let b = full_cell();
    let aged = PriceBoardConfig {
        use_mark: false,
        mark_max_age_ms: Some(1),
        quote_max_age_ms: Some(1),
        trade_max_age_ms: Some(1),
        bar_max_age_ms: Some(1),
        stale_fallback: true,
        last_known_by_recency: true,
    };
    assert_eq!(
        b.classify(k(V, "S"), true, 100_000, &aged),
        MarkStatus::Stale {
            price: 98.0,
            source: PriceSource::BarClose,
            timestamp: 4_000,
            age_ms: 96_000
        },
        "the newest slot, not the highest-priority one"
    );
    assert_eq!(
        b.resolve(k(V, "S"), true, 100_000, &aged),
        PriceBoardResolution::Stale {
            price: 98.0,
            source: PriceSource::BarClose,
            timestamp: 4_000
        }
    );
    let by_priority = PriceBoardConfig { last_known_by_recency: false, ..aged };
    assert_eq!(
        b.resolve(k(V, "S"), true, 100_000, &by_priority),
        PriceBoardResolution::Stale { price: 99.0, source: PriceSource::Bid, timestamp: 2_000 },
        "off, the answer is the priority one as before"
    );

    let mut tie = PriceBoard::default();
    tie.set_last_trade(k(V, "S"), 50.0, 7_000);
    tie.set_bar_close(k(V, "S"), 51.0, 7_000);
    assert_eq!(
        tie.classify(k(V, "S"), true, 100_000, &aged),
        MarkStatus::Stale {
            price: 50.0,
            source: PriceSource::LastTrade,
            timestamp: 7_000,
            age_ms: 93_000
        },
        "equal timestamps: the higher rung"
    );

    // a fresh rung wins over any recency: the flag is read by the relaxed walk only
    let fresh = PriceBoardConfig { bar_max_age_ms: None, ..aged };
    assert_eq!(
        b.classify(k(V, "S"), true, 100_000, &fresh),
        MarkStatus::Fresh { price: 98.0, source: PriceSource::BarClose, timestamp: 4_000 }
    );
}

/// The floor cannot invent a price: a cell that never held any value is Missing even ON.
#[test]
fn stale_fallback_never_prices_an_empty_cell() {
    let b = PriceBoard::default();
    let on = PriceBoardConfig { stale_fallback: true, ..PriceBoardConfig::default() };
    assert_eq!(b.resolve(k(V, "GHOST"), true, 1, &on), PriceBoardResolution::Missing);
    assert_eq!(b.classify(k(V, "GHOST"), true, 1, &on), MarkStatus::Missing);
}

/// `note` treats a Stale resolution as a price (clears the missing set), like Priced.
#[test]
fn note_clears_missing_on_a_stale_resolution() {
    let mut b = PriceBoard::default();
    b.note(k(V, "S"), &PriceBoardResolution::Missing);
    assert_eq!(b.missing_price_instruments(V), vec![vike_marketdata::Symbol::from("S")]);
    b.note(
        k(V, "S"),
        &PriceBoardResolution::Stale { price: 1.0, source: PriceSource::BarClose, timestamp: 1 },
    );
    assert!(b.missing_price_instruments(V).is_empty());
}

/// `cell` scans a small board and hashes a large one; both must answer the cell the plain scan
/// would, for a hit and for every kind of miss (the same symbol on another venue, a prefix of a
/// stored symbol, the venue's own word as a symbol).
#[test]
fn a_hashed_lookup_answers_what_the_scan_answers() {
    for count in [1, LINEAR_SCAN_CELLS, LINEAR_SCAN_CELLS + 1, 40] {
        let mut b = PriceBoard::default();
        let venue_of = |i: usize| if i.is_multiple_of(2) { Venue::Sim } else { Venue::Okx };
        for i in 0..count {
            b.set_mark(k(venue_of(i), &format!("SYM{i}USDT")), 100.0 + i as f64, i as i64);
        }
        let scan = |key: InstrumentKey| b.cells.iter().find(|(k, _)| **k == key).map(|(_, c)| c);
        for i in 0..count {
            let venue = venue_of(i);
            let symbol = format!("SYM{i}USDT");
            let hit = b.cell(k(venue, &symbol)).expect("a stored cell is found");
            assert_eq!(hit.mark, Some((100.0 + i as f64, i as i64)), "{count} cells, {symbol}");
            // The other venue never holds this symbol.
            let other = if venue == Venue::Sim { Venue::Okx } else { Venue::Sim };
            assert!(b.cell(k(other, &symbol)).is_none(), "{count} cells: {other}/{symbol}");
            assert!(b.cell(k(venue, venue.word())).is_none(), "{count} cells: the venue's word");
            assert!(b.cell(k(venue, &symbol[..symbol.len() - 1])).is_none(), "prefix of {symbol}");
        }
        for key in [
            k(Venue::Sim, "SYM0"),
            k(Venue::Sim, ""),
            k(Venue::User, "SYM0USDT"),
            k(Venue::Sim, "SYM0USDTx"),
        ] {
            assert_eq!(b.cell(key), scan(key), "{count} cells: {key:?}");
        }
    }
}

/// A bar close written through a kept cell index (`set_bar_close_slot`, the closed-bar lane's) lands in the cell
/// a write by key lands in, its rung and its last price: at the kept index while it is the series' cell, found again
/// once a `forget` moved it (the kept index then names ANOTHER symbol's cell, which it must not write), and made when
/// there is none.
#[test]
fn a_bar_close_through_a_kept_index_lands_where_a_write_by_key_lands() {
    let (a, b, c) = (k(V, "A"), k(V, "B"), k(V, "C"));
    let mut by_slot = PriceBoard::default();
    let mut by_key = PriceBoard::default();
    let mut kept = None;
    // Step 2 forgets A, then writes it again: it lands LAST, at the index C's kept slot names.
    let steps = [(None, 1.0), (None, 2.0), (Some(a), 3.0), (None, 4.0)];
    for (step, (forget, px)) in steps.into_iter().enumerate() {
        for board in [&mut by_slot, &mut by_key] {
            if let Some(gone) = forget {
                board.forget(gone);
            }
            board.set_bar_close(a, px, 0);
            board.set_bar_close(b, px, 0);
        }
        by_slot.set_bar_close_slot(&mut kept, c, px * 10.0, step as i64, step as i64);
        by_key.set_bar_close(c, px * 10.0, step as i64);
        by_key.set_last(c, px * 10.0, crate::MarkSource::BarClose, step as i64);
        let got: Vec<_> = by_slot.cells.iter().map(|(k, cell)| (*k, *cell)).collect();
        let want: Vec<_> = by_key.cells.iter().map(|(k, cell)| (*k, *cell)).collect();
        assert_eq!(got, want, "step {step}");
        let at = kept.map(|(_, at)| at);
        assert_eq!(at, by_slot.cell_index(c), "step {step}: the index to keep");
    }
    // An index kept from ANOTHER board (an engine replaced at the same index) carries its generation, which this board
    // never shows: it is a hint here, checked by key, and C's close lands in its own cell, not over X, Y or Z.
    let mut other = PriceBoard::default();
    for (s, px) in [("X", 1.0), ("Y", 2.0), ("Z", 3.0)] {
        other.set_bar_close(k(V, s), px, 0);
    }
    let mut at = kept;
    other.set_bar_close_slot(&mut at, c, 9.0, 7, 7);
    assert_ne!(at.map(|(g, _)| g), kept.map(|(g, _)| g), "another board's generation");
    let closes: Vec<_> = other
        .cells
        .iter()
        .map(|(k, cell)| (k.symbol.as_str().to_string(), cell.bar_close))
        .collect();
    let want = [("X", 1.0, 0), ("Y", 2.0, 0), ("Z", 3.0, 0), ("C", 9.0, 7)]
        .map(|(s, px, ts)| (s.to_string(), Some((px, ts))));
    assert_eq!(closes, want, "another board's kept index writes nothing of its own");
}

/// One board write, as data, so the same sequence can be fed to the board and to the oracle.
struct Op {
    kind: u8,
    venue: Venue,
    symbol: String,
    a: f64,
    b: f64,
    timestamp: i64,
}

/// The write path as it was before `cell_mut` borrowed its key: `entry((venue.to_string(),
/// symbol.to_string())).or_default()`, two `String`s per call. Kept as the oracle the board is
/// held to.
fn old_write(cells: &mut IndexMap<(String, String), PriceBoardCell>, op: &Op) {
    fn cell<'a>(
        cells: &'a mut IndexMap<(String, String), PriceBoardCell>,
        op: &Op,
    ) -> &'a mut PriceBoardCell {
        cells.entry((op.venue.word().to_string(), op.symbol.clone())).or_default()
    }
    let live = |px: f64| px > 0.0;
    match op.kind {
        0 if live(op.a) => cell(cells, op).mark = Some((op.a, op.timestamp)),
        1 if live(op.a) || live(op.b) => {
            let c = cell(cells, op);
            if live(op.a) {
                c.bid = Some((op.a, op.timestamp));
            }
            if live(op.b) {
                c.ask = Some((op.b, op.timestamp));
            }
        }
        2 if live(op.a) => cell(cells, op).last_trade = Some((op.a, op.timestamp)),
        3 if live(op.a) => cell(cells, op).bar_close = Some((op.a, op.timestamp)),
        _ => {}
    }
}

fn new_write(b: &mut PriceBoard, op: &Op) {
    let key = k(op.venue, &op.symbol);
    match op.kind {
        0 => b.set_mark(key, op.a, op.timestamp),
        1 => b.set_quote(key, op.a, op.b, op.timestamp),
        2 => b.set_last_trade(key, op.a, op.timestamp),
        _ => b.set_bar_close(key, op.a, op.timestamp),
    };
}

/// The board after a mixed sequence of marks, quotes, trades and closes equals the old
/// implementation's: same keys in the same INSERTION ORDER (it is part of determinism: the
/// snapshot walks it) and the same slots, for a board that scans (<= `LINEAR_SCAN_CELLS`) and one
/// that hashes, through the first-sight insertion, repeats, a symbol shared by two venues and
/// dead prices that must create no cell.
#[test]
fn the_borrowed_write_path_builds_the_board_the_old_one_built() {
    for count in [1, 3, LINEAR_SCAN_CELLS, LINEAR_SCAN_CELLS + 1, 40] {
        let mut ops = Vec::new();
        // A deterministic shuffle of cell indices, so first sight is not in index order.
        let mut state = 0x9E37_79B9_u64;
        for step in 0..400_i64 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let i = (state >> 33) as usize % count;
            let venue = if i.is_multiple_of(3) { Venue::Binance } else { Venue::Okx };
            let kind = ((state >> 20) % 4) as u8;
            // Every seventh write carries a dead side, to prove it creates no cell.
            let (a, b) = match step % 7 {
                0 => (0.0, 0.0),
                3 => (f64::NAN, 100.0 + step as f64),
                5 => (-1.0, f64::NAN),
                _ => (100.0 + step as f64, 101.0 + step as f64),
            };
            ops.push(Op { kind, venue, symbol: format!("SYM{i}USDT"), a, b, timestamp: step });
        }
        // The same symbol on the other venue is a different cell.
        for (venue, a, ts) in [(Venue::Okx, 7.0, 9_000), (Venue::Binance, 8.0, 9_001)] {
            ops.push(Op { kind: 0, venue, symbol: "SYM0USDT".into(), a, b: 0.0, timestamp: ts });
        }

        let mut board = PriceBoard::default();
        let mut oracle: IndexMap<(String, String), PriceBoardCell> = IndexMap::new();
        for op in &ops {
            new_write(&mut board, op);
            old_write(&mut oracle, op);
            assert_eq!(board.cells.len(), oracle.len(), "{count} cells: a dead write made a cell");
        }
        let got: Vec<_> = board
            .cells
            .iter()
            .map(|(k, c)| ((k.venue.word().to_string(), k.symbol.to_string()), *c))
            .collect();
        let want: Vec<_> = oracle.iter().map(|(key, c)| (key.clone(), *c)).collect();
        assert_eq!(got, want, "{count} cells: keys, order and slots");
    }
}

/// First sight lands at the END and a repeat never moves a cell: the insertion order is the order
/// the cells were first written, whichever lookup path (scan or hash) found the repeat.
#[test]
fn a_repeat_write_keeps_the_cell_where_first_sight_put_it() {
    let mut b = PriceBoard::default();
    let names: Vec<String> = (0..20).map(|i| format!("S{i}")).collect();
    for n in &names {
        b.set_last_trade(k(V, n), 1.0, 1);
    }
    // Rewrite in reverse and through a different setter, across the scan/hash boundary.
    for n in names.iter().rev() {
        b.set_quote(k(V, n), 2.0, 3.0, 2);
    }
    let order: Vec<&str> = b.cells.keys().map(|k| k.symbol.as_str()).collect();
    assert_eq!(order, names.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(b.cells.values().all(|c| c.last_trade == Some((1.0, 1)) && c.bid == Some((2.0, 2))));
}

/// Every source's word reads back as that source, no two share a word, and a word no source says reads
/// as none (the observe frame's reading of a newer node's word).
#[test]
fn every_price_source_word_reads_back_and_an_unknown_word_reads_as_none() {
    for source in PriceSource::ALL {
        assert_eq!(PriceSource::from_word(source.as_str()), Some(source), "{source:?}");
    }
    let mut words: Vec<&str> = PriceSource::ALL.iter().map(|s| s.as_str()).collect();
    words.sort_unstable();
    words.dedup();
    assert_eq!(words.len(), PriceSource::ALL.len(), "two sources share a word");
    for word in ["", "Mark", "LastTrade", "index"] {
        assert_eq!(PriceSource::from_word(word), None, "{word:?}");
    }
}
