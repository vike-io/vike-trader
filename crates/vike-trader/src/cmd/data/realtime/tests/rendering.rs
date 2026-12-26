//! Every frame rendered under both forms, and the row each kind of frame becomes.

use super::*;

// ── rendering ────────────────────────────────────────────────────────────────────────────

/// EVERY frame renders under BOTH forms, every jsonl row is one JSON object carrying a `type`,
/// and no two frame classes share a type token — which is what a consumer filters on.
#[test]
fn every_frame_renders_under_both_forms_with_a_type_of_its_own() {
    let frames = [
        MarketDataFrame::Depth(snapshot()),
        MarketDataFrame::Book(snapshot()),
        MarketDataFrame::Trades {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            ticks: vec![TickTrade {
                timestamp: 1_700_000_000_000,
                local_timestamp: 1_700_000_000_005,
                price: 100.25,
                size: 0.5,
                is_buyer_maker: true,
                symbol: Default::default(),
            }],
            sequence: 9,
        },
        MarketDataFrame::Status {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            lane: StreamLabel::Depth,
            status: StreamStatus::Live { gap_started_timestamp_ms: None },
        },
        MarketDataFrame::TapeGap {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            dropped: 12,
            from_sequence: 4,
            to_sequence: 9,
        },
        MarketDataFrame::Quote(vike_datahub_client::market::MarketDataFrameQuote {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            bid: 1.0,
            ask: 2.0,
            bid_size: 0.0,
            ask_size: 0.0,
            venue_timestamp: 1,
            age_ms: 0,
            delay: None,
            sequence: 1,
        }),
        MarketDataFrame::Heartbeat,
        MarketDataFrame::Bye(MarketDataBye::ServerStopping),
    ];
    let mut types = std::collections::BTreeSet::new();
    for frame in &frames {
        // The compile-time completeness guard, no `_` arm: a new `MarketDataFrame` variant must be given
        // a rendering rather than inheriting one.
        match frame {
            MarketDataFrame::Depth(_)
            | MarketDataFrame::Book(_)
            | MarketDataFrame::Quote(_)
            | MarketDataFrame::Trades { .. }
            | MarketDataFrame::Status { .. }
            | MarketDataFrame::TapeGap { .. }
            | MarketDataFrame::Heartbeat
            | MarketDataFrame::Bye(_) => {}
        }
        let doc = row(frame);
        let kind = doc["type"].as_str().unwrap_or_default().to_string();
        assert!(!kind.is_empty(), "every row carries a type: {doc}");
        assert!(types.insert(kind.clone()), "two frame classes share `{kind}`");
        assert!(!table_line(frame).is_empty(), "every frame has a human line too: {frame:?}");
        assert!(!table_line(frame).contains('\n'), "a table frame is ONE line: {frame:?}");
    }
    // The two BOOK lanes are DISTINCT on the wire even though the payload is identical — that
    // separation is the whole disclosure, so it must survive rendering.
    assert_eq!(types.len(), frames.len(), "each frame class renders as its own type: {types:?}");
}

/// ⚠ **A trade row is stamped from the ENVELOPE.** Every tick on this wire carries an EMPTY
/// `symbol` by design, so a row built by serializing `TickTrade` would publish `"symbol": ""` on
/// every print — and anything grouping by it folds every venue's tape into one bucket.
#[test]
fn a_trade_row_is_stamped_from_the_envelope_and_never_from_the_tick() {
    let frame = MarketDataFrame::Trades {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        ticks: vec![TickTrade {
            timestamp: 1_700_000_000_000,
            local_timestamp: 0,
            price: 100.25,
            size: 0.5,
            // The buyer was RESTING, so the aggressor was the seller.
            is_buyer_maker: true,
            // ...as the hub leaves it: blanked on the way in, to keep the tape's memory budget.
            symbol: Default::default(),
        }],
        sequence: 9,
    };
    let doc = row(&frame);
    assert_eq!(doc["symbol"], "BTCUSDT", "the envelope is authoritative: {doc}");
    assert_eq!(doc["prints"][0]["price"], 100.25);
    assert_eq!(doc["prints"][0]["is_buyer_maker"], true, "the model's own flag, raw: {doc}");
    assert!(
        doc["prints"][0].get("symbol").is_none(),
        "an empty per-tick symbol may not ride as though it were an answer: {doc}"
    );
    // The human line reads the aggressor rather than the flag, and derives it at one site.
    assert!(table_line(&frame).contains("sell"), "a buyer-maker print was SELL-aggressed");
    let print = |is_buyer_maker| TickTrade {
        timestamp: 0,
        local_timestamp: 0,
        price: 1.0,
        size: 1.0,
        is_buyer_maker,
        symbol: Default::default(),
    };
    assert_eq!(aggressor(&print(true)), "sell");
    assert_eq!(aggressor(&print(false)), "buy");
}

/// A book row carries EVERY level in the model's own two-element shape, and best-first survives
/// the rendering — bids descend, asks ascend, nothing re-sorts.
#[test]
fn a_book_row_keeps_every_level_and_its_best_first_order() {
    let doc = row(&MarketDataFrame::Depth(snapshot()));
    assert_eq!(doc["type"], "depth");
    assert_eq!(doc["bids"].as_array().expect("bids").len(), 2);
    // `L2BookLevel` serializes as `[price, qty]` through its own `#[serde(into)]` — the shape the
    // journal has always written, not one invented here.
    assert_eq!(doc["bids"][0][0], 100.2, "best bid FIRST: {doc}");
    assert_eq!(doc["bids"][1][0], 100.1, "...and the next one is lower: {doc}");
    assert_eq!(doc["asks"][0][0], 100.3);
    assert_eq!(doc["sequence"], 7, "the WIRE sequence, which is what a contiguity check reads");
    assert_eq!(doc["venue_sequence"], 42, "...beside the venue's own, which is diagnostic only");
    // The human line summarises instead, and says how deep the frame actually was.
    let line = table_line(&MarketDataFrame::Depth(snapshot()));
    assert!(line.contains("2x1 levels"), "the depth of the FRAME is part of the line: {line}");
}

/// The three stream-status states render as distinct machine tokens and carry the numbers each
/// verdict rests on — flattened, because the wire's mirror enum is externally tagged and hostile
/// to `jq`.
#[test]
fn every_stream_status_flattens_to_its_own_token_and_keeps_its_numbers() {
    let of = |status| {
        row(&MarketDataFrame::Status {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            lane: StreamLabel::Depth,
            status,
        })
    };
    let gap = of(StreamStatus::GapStart { at_timestamp_ms: 7 });
    assert_eq!(gap["state"], "gap_start");
    assert_eq!(gap["episode_ts"], 7);
    let live = of(StreamStatus::Live { gap_started_timestamp_ms: Some(7) });
    assert_eq!(live["state"], "live");
    assert_eq!(live["episode_ts"], 7, "a recovery echoes the episode it closes");
    assert!(of(StreamStatus::Live { gap_started_timestamp_ms: None })["episode_ts"].is_null());
    let stale = of(StreamStatus::Stale { newest_data_timestamp_ms: 5, now_ms: 9 });
    assert_eq!(stale["state"], "stale");
    assert_eq!(stale["newest_data_ts"], 5);
    assert_eq!(stale["judged_at_ts"], 9);
    // ...and the human sentence keeps the two apart, since they are opposite diagnoses.
    assert!(
        status_sentence(&StreamStatus::Stale { newest_data_timestamp_ms: 5, now_ms: 9 })
            .contains("STALE")
    );
    assert!(
        !status_sentence(&StreamStatus::Live { gap_started_timestamp_ms: None }).contains("STALE")
    );
}

/// A tape gap is LOUD in both forms, and `dropped` is authoritative for how much was lost.
#[test]
fn a_tape_gap_is_loud_and_carries_the_count_that_is_authoritative() {
    let frame = MarketDataFrame::TapeGap {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        dropped: 12,
        from_sequence: 4,
        to_sequence: 9,
    };
    let doc = row(&frame);
    assert_eq!(doc["type"], "tape_gap");
    assert_eq!(doc["dropped"], 12);
    let line = table_line(&frame);
    assert!(line.contains("TAPE GAP"), "{line}");
    assert!(line.contains("LOST"), "a dropped print is a LOSS and the line says so: {line}");
}

/// Every goodbye has its own token and its own sentence. ⚠ `too_slow` and `session_idle` are
/// OPPOSITE diagnoses — too much to read versus nothing asked for — and the wire's own doc
/// records what sending the wrong one cost, so this holds them apart.
#[test]
fn every_goodbye_has_its_own_token_and_sentence() {
    let all = [
        MarketDataBye::TooSlow { lapses: 3 },
        MarketDataBye::ServerStopping,
        MarketDataBye::SessionIdle,
        MarketDataBye::ControlLaneOverflow,
    ];
    let mut tokens = std::collections::BTreeSet::new();
    for why in all {
        match why {
            MarketDataBye::TooSlow { .. }
            | MarketDataBye::ServerStopping
            | MarketDataBye::SessionIdle
            | MarketDataBye::ControlLaneOverflow => {}
        }
        assert!(tokens.insert(bye_token(why)), "two goodbyes share `{}`", bye_token(why));
        assert!(!bye_sentence(why).is_empty());
    }
    assert_eq!(tokens.len(), 4);
    assert!(bye_sentence(MarketDataBye::TooSlow { lapses: 3 }).contains("keep up"));
    assert!(bye_sentence(MarketDataBye::SessionIdle).contains("no subscriptions"));
    // The lapse count rides the row, because it is the only number a slow reader can act on.
    assert_eq!(row(&MarketDataFrame::Bye(MarketDataBye::TooSlow { lapses: 3 }))["lapses"], 3);
    assert!(row(&MarketDataFrame::Bye(MarketDataBye::ServerStopping)).get("lapses").is_none());
}
