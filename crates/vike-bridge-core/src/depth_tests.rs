use super::*;

#[test]
fn infer_tick_takes_the_min_adjacent_gap() {
    // dense levels one tick (0.01) apart on each side → inferred tick 0.01
    let bids = vec![
        L2BookLevel::new(100.00, 1.0),
        L2BookLevel::new(99.99, 2.0),
        L2BookLevel::new(99.98, 3.0),
    ];
    let asks = vec![L2BookLevel::new(100.02, 1.0), L2BookLevel::new(100.03, 1.0)];
    assert!((infer_tick_size(&bids, &asks) - 0.01).abs() < 1e-9);
}

#[test]
fn infer_tick_uses_both_sides_and_orders_them() {
    // unsorted, cross-side: the smallest gap (0.5, between the ask 101.0 and bid 100.5) wins
    let bids = vec![L2BookLevel::new(100.5, 1.0), L2BookLevel::new(100.0, 1.0)];
    let asks = vec![L2BookLevel::new(102.0, 1.0), L2BookLevel::new(101.0, 1.0)];
    assert!((infer_tick_size(&bids, &asks) - 0.5).abs() < 1e-9);
}

/// The gap is the f64 subtraction of two decimals (`3000.05 - 3000.0` is `0.0500000000001819`);
/// the inferred tick is the decimal it stands for, so a book on it reads 3000.05 as 3000.05, not
/// 3000.050000010914. An exact gap stays as it is.
#[test]
fn an_inferred_tick_is_the_decimal_its_gap_stands_for() {
    let bids = vec![L2BookLevel::new(3000.05, 1.0), L2BookLevel::new(3000.0, 2.0)];
    let asks = vec![L2BookLevel::new(3000.1, 1.0)];
    assert_ne!(3000.05 - 3000.0, 0.05, "the raw gap carries the subtraction's rounding");
    let tick = infer_tick_size(&bids, &asks);
    assert_eq!(tick, 0.05);
    let mut book = L2Book::new(tick);
    book.apply_snapshot(1, &bids, &asks);
    assert_eq!(book.best_bid(), Some(L2BookLevel::new(3000.05, 1.0)));
    assert_eq!(book.best_ask(), Some(L2BookLevel::new(3000.1, 1.0)));
    let level = |p: f64| L2BookLevel::new(p, 1.0);
    assert_eq!(infer_tick_size(&[level(99.99), level(99.98)], &[level(100.0)]), 0.01);
    assert_eq!(infer_tick_size(&[level(85_217.4)], &[level(85_217.5)]), 0.1);
    assert_eq!(infer_tick_size(&[level(0.01)], &[level(0.0105)]), 0.0005);
    assert_eq!(infer_tick_size(&[level(100_000.0)], &[level(100_000.5)]), 0.5, "exact: kept");
}

#[test]
fn infer_tick_falls_back_without_two_levels() {
    assert_eq!(infer_tick_size(&[], &[]), 0.01);
    assert_eq!(infer_tick_size(&[L2BookLevel::new(100.0, 1.0)], &[]), 0.01);
    assert_eq!(infer_tick_size_ordered(&[], &[]), 0.01);
    assert_eq!(infer_tick_size_ordered(&[L2BookLevel::new(100.0, 1.0)], &[]), 0.01);
}

proptest::proptest! {
    /// **The one-pass read is [`infer_tick_size`], bit for bit, on every book**: ladders in venue order on
    /// decimal grids (the pass's own case), and the same ladders shuffled, crossed, or holding a NaN, an
    /// infinity or a negative zero (its fallback).
    #[test]
    fn the_ordered_read_is_the_sorted_one(
        best in 1u32..2_000_000,
        scale in 0i32..6,
        steps in proptest::collection::vec(1u32..4, 0..45),
        split in 0usize..45,
        spoil in 0u8..8,
        at in 0usize..45,
    ) {
        let unit = 10f64.powi(-scale);
        let mut ladder = vec![f64::from(best) * unit];
        for gap in &steps {
            ladder.push(ladder[ladder.len() - 1] + f64::from(*gap) * unit);
        }
        let (i, last) = (at % ladder.len(), ladder.len() - 1);
        match spoil {
            1 => ladder[i] = f64::NAN,
            2 => ladder[i] = f64::INFINITY,
            3 => ladder[i] = -0.0,
            4 => ladder.swap(i, last - i), // out of order
            _ => {}
        }
        let split = split.min(ladder.len());
        let level = |p: &f64| L2BookLevel::new(*p, 1.0);
        let bids: Vec<L2BookLevel> = ladder[..split].iter().rev().map(level).collect();
        let asks: Vec<L2BookLevel> = ladder[split..].iter().map(level).collect();
        proptest::prop_assert_eq!(
            infer_tick_size_ordered(&bids, &asks).to_bits(),
            infer_tick_size(&bids, &asks).to_bits()
        );
    }
}

/// A tiny test book for the tick pump to push; its content is irrelevant.
fn a_book() -> L2Book {
    let mut b = L2Book::new(1.0);
    b.apply_snapshot(1, &[L2BookLevel::new(100.0, 1.0)], &[L2BookLevel::new(101.0, 1.0)]);
    b
}

/// `parse_levels` is the string-priced book-side decode bybit, okx and the binance family share: a
/// `[px, qty]` pair of decimal STRINGS becomes a level, and anything else — a JSON number, a short
/// pair, a non-array row, an absent or non-array side — is skipped rather than guessed at.
#[test]
fn parse_levels_reads_string_pairs_and_skips_anything_else() {
    let side =
        serde_json::json!([["100.5", "2"], ["99", "0"], ["bad", "1"], [101.0, "1"], ["102"], "x"]);
    assert_eq!(
        parse_levels(Some(&side)),
        vec![L2BookLevel { price: 100.5, qty: 2.0 }, L2BookLevel { price: 99.0, qty: 0.0 }]
    );
    assert!(parse_levels(None).is_empty(), "an absent side is an empty side");
    assert!(parse_levels(Some(&serde_json::json!({ "a": 1 }))).is_empty(), "so is a non-array");
}

/// The link disclosure the binance family's, bybit's and okx's tick pumps each carried a copy of:
/// one `StreamStatusUpdate` on the tick lane, the venue and symbol as given, the `"ticks"` label,
/// the status through `StreamStatus::feed_status`.
#[test]
fn disclose_link_puts_the_venues_transport_state_on_the_tick_lane_under_ticks() {
    let (events, mut rx) = vike_execution::event_channel(8);
    let ticks = TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    for (venue, symbol) in [
        ("binance", "BTCUSDT"),
        ("aster", "ETHUSDT"),
        ("bybit", "SOLUSDT"),
        ("okx", "BTC-USDT-SWAP"),
    ] {
        let typed = vike_model::Venue::from_word(venue).expect("a venue's word");
        disclose_link(&ticks, typed, symbol.into(), StreamStatus::GapStart { at_timestamp_ms: 5 });
        disclose_link(
            &ticks,
            typed,
            symbol.into(),
            StreamStatus::Live { gap_started_timestamp_ms: Some(5) },
        );
        for want in [vike_model::FeedStatus::Disconnected, vike_model::FeedStatus::Live] {
            let Ok(vike_execution::Ingest::StreamStatus(u)) = rx.try_recv() else {
                panic!("a StreamStatusUpdate must be on the lane")
            };
            assert_eq!(
                (u.venue.word(), u.symbol.as_str(), u.stream.to_string().as_str(), u.status),
                (venue, symbol, "ticks", want)
            );
        }
    }
}

/// The quote stamp those pumps each carried: the machine receive time lands in `local_timestamp`, nothing
/// else of the quote moves, and the venue and symbol are the ones given.
#[test]
fn send_quote_stamps_the_receive_time_and_keeps_the_rest_of_the_quote() {
    let (events, mut rx) = vike_execution::event_channel(4);
    let ticks = TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    let quote = TickQuote {
        timestamp: 77,
        local_timestamp: 0,
        bid: 1.5,
        ask: 2.5,
        bid_size: 3.0,
        ask_size: 4.0,
        symbol: "BTC-USDT-SWAP".into(),
    };
    let before = vike_model::now_ms();
    send_quote(&ticks, vike_model::Venue::Okx, "BTC-USDT-SWAP".into(), quote.clone())
        .expect("the channel is open");
    let after = vike_model::now_ms();
    let Ok(vike_execution::Ingest::Quote(u)) = rx.try_recv() else {
        panic!("a QuoteUpdate must be on the lane")
    };
    assert_eq!((u.venue.word(), u.symbol.as_str()), ("okx", "BTC-USDT-SWAP"));
    assert!(
        (before..=after).contains(&u.quote.local_timestamp),
        "local_timestamp {}",
        u.quote.local_timestamp
    );
    assert_eq!(
        TickQuote { local_timestamp: 0, ..u.quote.clone() },
        quote,
        "only local_timestamp moved"
    );
}

/// The one rule for a quote with no venue time (`ts <= 0`): it leaves with its receive time, so the
/// core's price board never reads it as a price from 1970. A stated time is never touched (above).
#[test]
fn send_quote_gives_a_quote_with_no_venue_time_its_receive_time() {
    let (events, mut rx) = vike_execution::event_channel(4);
    let ticks = TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    for ts in [0, -1] {
        let quote = TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 1.5,
            ask: 2.5,
            bid_size: 3.0,
            ask_size: 4.0,
            symbol: "BTCUSDT".into(),
        };
        send_quote(&ticks, vike_model::Venue::Bybit, "BTCUSDT".into(), quote)
            .expect("the channel is open");
        let Ok(vike_execution::Ingest::Quote(u)) = rx.try_recv() else {
            panic!("a QuoteUpdate must be on the lane")
        };
        assert!(u.quote.local_timestamp > 0, "stamped");
        assert_eq!(
            u.quote.timestamp, u.quote.local_timestamp,
            "ts {ts}: the receive time, not a 1970 price"
        );
    }
}

/// Every push of a [`FeedTickSender`] carries its venue and symbol, and the book goes as a refcount bump;
/// a push that finds the core gone answers `CoreGone`, which is how its holder learns to end its hold.
#[test]
fn a_tick_pump_labels_its_pushes_and_a_gone_core_answers_core_gone() {
    let (events, mut rx) = vike_execution::event_channel(8);
    let ticks = TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    let pump = FeedTickSender::new(vike_model::Venue::Bybit, "BTCUSDT", ticks);
    let book = Arc::new(a_book());
    pump.book(&book).expect("the core is there");
    let print = TickTrade {
        timestamp: 1,
        local_timestamp: 0,
        price: 1.0,
        size: 2.0,
        is_buyer_maker: false,
        symbol: "BTCUSDT".into(),
    };
    pump.trade(print).expect("the core is there");
    let Ok(vike_execution::Ingest::Book(b)) = rx.try_recv() else {
        panic!("the book is on the lane")
    };
    assert!(Arc::ptr_eq(&b.book, &book), "a refcount bump, not a copy");
    assert_eq!((b.venue.word(), b.symbol.as_str()), ("bybit", "BTCUSDT"));
    let Ok(vike_execution::Ingest::Trade(t)) = rx.try_recv() else {
        panic!("the print is on the lane")
    };
    assert_eq!((t.venue.word(), t.symbol.as_str()), ("bybit", "BTCUSDT"));
    drop(rx); // the core is gone
    assert_eq!(pump.book(&book), Err(vike_execution::CoreGone), "a push into a gone core says so");
}
