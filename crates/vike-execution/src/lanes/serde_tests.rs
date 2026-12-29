use super::*;
use vike_marketdata::L2BookLevel;
use vike_marketdata::test_support::bar_interval;

/// The account key a test names by its word.
fn key(word: &str) -> AccountRef {
    AccountRef::from_word(word).expect("an account key")
}

/// The journal serializes Ingest verbatim; every journaled Ingest variant AND every
/// journaled Command variant (Command rides inside `Ingest::Command`) must round-trip
/// byte-for-byte through JSON. The loop below constructs one instance of every `Ingest`
/// variant and every `Command` variant — including a non-empty `L2Book` (≥1 bid, ≥1 ask) inside
/// `Book`, so the compiler-forced integer-keyed `BTreeMap` wire form is actually exercised.
#[test]
fn ingest_round_trips_through_json() {
    vike_order_sessions::test_support::in_table(|| {
        let req: vike_model::OrderRequest = serde_json::from_value(serde_json::json!({
            "order_client_id": "j1", "venue": "sim", "symbol": "BTCUSDT",
            "side": 1, "qty": 1.0, "order_type": "limit", "price": 100.0
        }))
        .unwrap();

        // Non-empty L2Book (>=1 bid, >=1 ask) — the empty book would trivially round-trip
        // even if the integer-keyed BTreeMap wire form were broken.
        let mut book = L2Book::new(0.5);
        book.apply_snapshot(1, &[L2BookLevel::new(100.0, 1.5)], &[L2BookLevel::new(100.5, 2.0)]);
        let book = Arc::new(book);

        for msg in [
            Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(req.clone())))),
            Ingest::Command(Command::Order(OrderIntent::Cancel(
                vike_order_sessions::test_support::key("j1"),
            ))),
            Ingest::Command(Command::Order(OrderIntent::Modify {
                order_client_id: vike_order_sessions::test_support::key("j1"),
                new_qty: Some(2.0),
                new_price: Some(101.0),
                new_trigger_price: None,
            })),
            Ingest::Command(Command::Order(OrderIntent::SubmitBatch(vec![req.clone()]))),
            Ingest::Command(Command::Order(OrderIntent::CancelBatch(vec![
                vike_order_sessions::test_support::key("j1"),
            ]))),
            Ingest::Command(Command::Order(OrderIntent::Confirm(
                vike_order_sessions::test_support::key("j1"),
            ))),
            Ingest::Command(Command::UpdateParams(Box::new(ParamsUpdate {
                venue: Venue::Binance,
                symbol: "BTCUSDT".into(),
                interval: bar_interval("1m"),
                mount_id: Some("maker-a".into()),
                params: StrategyParams::SpreadMaker(vike_model::SpreadMakerParams {
                    qty: 1.0,
                    half_spread: 0.5,
                    target_inventory: 0.0,
                    max_inventory: 1.0,
                    skew: 0.25,
                    fill_window_ms: 1_000,
                    net_fill_threshold: 2.5,
                    suppress_cooldown_ms: 5_000,
                    style: vike_model::QuoteStyle::Join,
                    depth_levels: 2,
                    tick_size: 0.5,
                    filter_own: true,
                    avellaneda_stoikov: None,
                    refresh_tolerance: None,
                    ladder: None,
                    reward: None,
                    toxicity: None,
                }),
            }))),
            Ingest::Command(Command::Order(OrderIntent::MassCancel {
                venue: None,
                symbol: None,
                account: None,
            })),
            Ingest::Command(Command::SetTradingState(TradingState::Active)),
            Ingest::Command(Command::SetAccountTradingState {
                route_key: key("binance#ALT"),
                state: TradingState::Reducing,
            }),
            Ingest::Command(Command::HoldAccount { route_key: key("binance#PERP"), hold: true }),
            Ingest::Command(Command::ResumeVenue { venue: Venue::Binance, force: true }),
            Ingest::Command(Command::SetMargin(Box::new(MarginUpdate {
                venue: Venue::Binance,
                symbol: "BTCUSDT".into(),
                initial_margin_requirement: 0.1,
            }))),
            Ingest::Command(Command::AdmitSymbol(Box::new(SymbolAdmission {
                route_key: key("binance"),
                symbol: "ETHUSDT".into(),
                grid: vike_model::SymbolGrid {
                    tick_size: Some(0.01),
                    lot_size: Some(0.0001),
                    min_notional: Some(5.0),
                    min_qty: None,
                    on_demand: false,
                    tick_bands: None,
                },
                contract_value: Some(vike_model::ContractValue::linear(10.0)),
                initial_mark: None,
                initial_mark_ms: None,
                quote_currency: None,
                quote_rate: None,
                rate_as_of_ms: None,
                initial_margin_requirement: None,
                release: false,
                margin_mode: None,
            }))),
            // ...and the same command for a symbol quoted in another currency: the rate rides it.
            Ingest::Command(Command::AdmitSymbol(Box::new(SymbolAdmission {
                route_key: key("oanda"),
                symbol: "USD_JPY".into(),
                grid: vike_model::SymbolGrid {
                    tick_size: Some(0.001),
                    lot_size: Some(1.0),
                    ..vike_model::SymbolGrid::default()
                },
                contract_value: None,
                initial_mark: Some(150.0),
                initial_mark_ms: None,
                quote_currency: vike_model::Asset::from_word("JPY"),
                quote_rate: Some(1.0 / 150.0),
                rate_as_of_ms: Some(1_000),
                initial_margin_requirement: Some(0.25),
                release: false,
                margin_mode: None,
            }))),
            // ReconcileReports with a NON-empty `hybrid` policy so the enum-keyed
            // `BTreeMap<ReconcileDivergenceKind, ReconcileMode>` (JSON string keys) actually round-trips.
            Ingest::Command(Command::ReconcileReports(Box::new(crate::ReconcileReports {
                venue: Venue::Binance,
                since: 42,
                orders: Vec::new(),
                fills: vec![vike_model::FillReport {
                    venue: Venue::Binance,
                    symbol: "BTCUSDT".into(),
                    trade_id: "t1".into(),
                    venue_order_id: "v9".into(),
                    order_client_id: None,
                    side: 1,
                    last_qty: 1.0,
                    last_price: 100.0,
                    commission: 0.0,
                    commission_asset: vike_model::Asset::from_word("USDT"),
                    liquidity_side: vike_model::events::LiquiditySide::Taker,
                    timestamp: 5,
                }],
                positions: Vec::new(),
                policy: crate::recon::ReconcilePolicy::hybrid(),
                balance: Some(9999.0),
                generate_missing_orders: false,
                reconcile_balance: false,
                balance_tol: crate::recon::ReconcileBalanceTolerance::default(),
                // Spelled `Some` HERE only so the field is exercised on the wire; every producer
                // in this tree sends `None`. The pre-field-journal shape is gated separately by
                // `a_pre_route_key_journal_replays_routing_to_its_venue`.
                route_key: Some(key("binance#SUB2")),
                admitted_symbols: Some(vec!["ETHUSDT.P".into()]),
                lists_trigger_orders: false,
                fetch_started_ms: None,
                balance_read_ms: None,
                balance_failed: false,
            }))),
            Ingest::Command(Command::ConfirmReconcile(7)),
            Ingest::Command(Command::CancelReconcileOrder(7)),
            // a rebalance's step: a law's saved state, and an end with its cause and error
            // (one written before the ids, two carrying them)
            Ingest::Command(Command::Rebalance(Box::new(crate::RebalanceStep {
                mount_id: "sim__BTCUSDT__1m".into(),
                label: "rb".into(),
                id: None,
                verb: crate::RebalanceVerb::State(
                    serde_json::json!({"phase": "Reducing", "qty": 0.5}),
                ),
            }))),
            Ingest::Command(Command::Rebalance(Box::new(crate::RebalanceStep {
                mount_id: "sim__BTCUSDT__1m".into(),
                label: "rb".into(),
                id: vike_model::OrderStrategyId::new(7),
                verb: crate::RebalanceVerb::End(RebalanceEnd::by_node(
                    &crate::rebalance::RebalanceEnded::Short {
                        name: "rebalance 7 (rb)".into(),
                        notes: "BTC: 0.02 of 0.0333".into(),
                    },
                )),
            }))),
            Ingest::Command(Command::Rebalance(Box::new(crate::RebalanceStep {
                mount_id: "sim__BTCUSDT__1m".into(),
                label: "rb".into(),
                id: vike_model::OrderStrategyId::new(7),
                verb: crate::RebalanceVerb::End(RebalanceEnd::Canceled {
                    cause: CancelCause::User,
                    error: None,
                }),
            }))),
            Ingest::Command(Command::Rebalance(Box::new(crate::RebalanceStep {
                mount_id: "sim__BTCUSDT__1m".into(),
                label: "rb".into(),
                id: vike_model::OrderStrategyId::new(7),
                verb: crate::RebalanceVerb::Children(vec![crate::RebalanceChildRef {
                    label: "BTCUSDT/rb".into(),
                    reduce_only: true,
                    order_client_id: vike_order_sessions::test_support::key("rb-child-1"),
                    id: vike_model::OrderStrategyId::new(8),
                }]),
            }))),
            Ingest::Command(Command::UnlatchMount { mount_id: "sim__BTCUSDT__1m".into() }),
            Ingest::Command(Command::ResumeMount { mount_id: "sim__BTCUSDT__1m".into() }),
            Ingest::Command(Command::Shutdown),
            Ingest::Event(vike_model::events::Event::OrderSubmitted(
                vike_model::events::OrderSubmitted {
                    order_client_id: vike_order_sessions::test_support::key("j1"),
                    timestamp: 7,
                },
            )),
            Ingest::GatewayEvent(Box::new(GatewayEvent {
                event: vike_model::events::Event::OrderSubmitted(
                    vike_model::events::OrderSubmitted {
                        order_client_id: vike_order_sessions::test_support::key("j1"),
                        timestamp: 7,
                    },
                ),
                route_key: key("binance#ALT"),
                cursor: EventRingCursor {
                    gateway_epoch: 0xDEAD_BEEF_0000_0001,
                    sequence: 42,
                    timestamp_ms: 7,
                },
            })),
            Ingest::Watchdog,
            Ingest::Market,
            Ingest::BarSeed(Box::new(BarSeed {
                venue: Venue::Binance,
                symbol: "BTCUSDT".into(),
                interval: bar_interval("1m"),
                bars: vec![Bar {
                    timestamp: 1,
                    open: 100.0,
                    high: 101.0,
                    low: 99.0,
                    close: 100.5,
                    volume: 10.0,
                    symbol: Some("BTCUSDT".into()),
                }],
            })),
            Ingest::BarClose(BarUpdate {
                venue: Venue::Binance,
                symbol: "BTCUSDT".into(),
                interval: bar_interval("1m"),
                bar: Bar {
                    timestamp: 2,
                    open: 100.5,
                    high: 101.5,
                    low: 100.0,
                    close: 101.0,
                    volume: 5.0,
                    symbol: None,
                },
                sides: None,
                lane: SeriesLaneNo::NONE,
            }),
            Ingest::Quote(QuoteUpdate {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                quote: TickQuote {
                    timestamp: 3,
                    local_timestamp: 0,
                    bid: 100.4,
                    ask: 100.6,
                    bid_size: 1.0,
                    ask_size: 1.2,
                    symbol: "BTCUSDT".into(),
                },
                lane: TickLaneNo::NONE,
            }),
            Ingest::Trade(TradeUpdate {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                trade: TickTrade {
                    timestamp: 4,
                    local_timestamp: 0,
                    price: 100.5,
                    size: 0.25,
                    is_buyer_maker: true,
                    symbol: "BTCUSDT".into(),
                },
                lane: TickLaneNo::NONE,
            }),
            Ingest::Book(Box::new(BookUpdate {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                book,
                lane: TickLaneNo::NONE,
            })),
            Ingest::StreamStatus(Box::new(StreamStatusUpdate {
                venue: Venue::Binance,
                symbol: "BTCUSDT".into(),
                stream: StreamWord::Lane(vike_model::StreamLabel::Quotes),
                status: FeedStatus::Disconnected,
            })),
            Ingest::Flow(Box::new(FlowUpdate {
                venue: Venue::Polymarket,
                symbol: "TOK".into(),
                flow: FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 9 },
            })),
            Ingest::TradeLink(Box::new(TradeLinkUpdate {
                route_key: key("binance"),
                venue: Venue::Binance,
                up: false,
                at_timestamp_ms: 12,
            })),
            Ingest::DataDelay(Box::new(DataDelayUpdate {
                venue: Venue::Ibkr,
                symbol: "AAPL.SMART.USD".into(),
                stream: StreamWord::Lane(vike_model::StreamLabel::Quotes),
                delay: StreamDelay::DELAYED,
            })),
            // a trade-count bar, its close beside it (decision 0315)
            Ingest::CountBarClose {
                update: Box::new(BarUpdate {
                    venue: Venue::Binance,
                    symbol: "BTCUSDT".into(),
                    interval: bar_interval("60t"),
                    bar: Bar::ohlcv(5, 100.0, 101.0, 99.0, 100.5, 3.0),
                    sides: None,
                    lane: SeriesLaneNo::NONE,
                }),
                close_ms: 2_484,
            },
            // …and a trade-count seed, its closes beside its bars
            Ingest::CountBarSeed {
                seed: Box::new(BarSeed {
                    venue: Venue::Binance,
                    symbol: "BTCUSDT".into(),
                    interval: bar_interval("60t"),
                    bars: vec![Bar::ohlcv(5, 100.0, 101.0, 99.0, 100.5, 3.0)],
                }),
                closes: vec![2_484],
            },
            // …and a perp's re-read perp metrics (decision 0328)
            Ingest::PerpMetricSeed(Box::new(PerpMetricSeed {
                venue: Venue::Bybit,
                symbol: "BTCUSDT.P".into(),
                rows: vec![vike_marketdata::PerpMetric {
                    ts: 7,
                    funding_rate: Some(0.0001),
                    open_interest: Some(42.0),
                    ..vike_marketdata::PerpMetric::default()
                }],
            })),
            // …and a bars fill (decision 0344)
            Ingest::BarFill(Box::new(BarSeed {
                venue: Venue::Bybit,
                symbol: "BTCUSDT".into(),
                interval: bar_interval("1m"),
                bars: vec![Bar::ohlcv(60_000, 100.0, 101.0, 99.0, 100.5, 3.0)],
            })),
        ] {
            let json = serde_json::to_string(&msg).unwrap();
            let back: Ingest = serde_json::from_str(&json).unwrap();
            assert_eq!(format!("{msg:?}"), format!("{back:?}"), "lossy round-trip");
        }
    })
}

/// PIN: a bar message's TYPED names (a `Venue`, an interned name and a `BarInterval`) write the three words their
/// `String`s wrote, byte for byte, and read them back; a venue word this build does not know is
/// refused by the decode in words naming the known ones, never read as a stand-in. A series key is never a map key on a
/// wire, so these two fields' forms are all its serde is.
#[test]
fn a_bar_messages_typed_names_write_the_words_their_strings_wrote() {
    #[derive(serde::Serialize)]
    struct Text<'a> {
        venue: &'a str,
        symbol: &'a str,
        interval: &'a str,
        bar: &'a Bar,
    }
    let bar = Bar::ohlcv(60_000, 1.0, 2.0, 0.5, 1.5, 3.0);
    // a numbered bar (its lane's second series): the number writes nothing and reads back as none
    let (lane, _market, _rx) = market_data_channel(1);
    lane.series_no(SeriesKey::from_words("binance", "ETHUSDT", "1m").expect("a roster venue"));
    let typed = BarUpdate {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        interval: bar_interval("1m"),
        bar: bar.clone(),
        sides: None,
        lane: lane.series_no(SeriesKey::from_words("binance", "BTCUSDT", "1m").unwrap()),
    };
    assert_eq!(typed.lane.index(), 1);
    let text = Text { venue: "binance", symbol: "BTCUSDT", interval: "1m", bar: &bar };
    let json = serde_json::to_string(&typed).unwrap();
    assert_eq!(json, serde_json::to_string(&text).unwrap(), "JSON bytes");
    let back: BarUpdate = serde_json::from_str(&json).unwrap();
    assert_eq!(
        (back.venue, back.symbol, back.interval, back.lane),
        (typed.venue, typed.symbol, typed.interval, SeriesLaneNo::NONE)
    );

    let seed = BarSeed {
        venue: Venue::Sim,
        symbol: "ETHUSDT".into(),
        interval: bar_interval("1h"),
        bars: vec![bar.clone()],
    };
    let seed_json = serde_json::to_string(&seed).unwrap();
    assert_eq!(
        seed_json,
        format!(
            r#"{{"venue":"sim","symbol":"ETHUSDT","interval":"1h","bars":[{}]}}"#,
            serde_json::to_string(&bar).unwrap()
        )
    );

    let unknown = json.replacen(r#""binance""#, r#""paper""#, 1);
    let refused =
        serde_json::from_str::<BarUpdate>(&unknown).expect_err("no venue is called `paper`");
    assert!(
        refused.to_string().contains("paper") && refused.to_string().contains("binance"),
        "{refused}"
    );
}

/// PIN (data-seam T14b): the data-plane updates' TYPED names (a `Venue`, an interned name, a `StreamWord`) write the
/// words their `String`s wrote, byte for byte (each is a `serialize_str` of the word, as the `String` was, so every
/// format writes what it wrote), and read back; a word no venue or stream reads is refused by the decode, never read
/// as a stand-in.
#[test]
fn the_lane_updates_typed_names_write_the_words_their_strings_wrote() {
    /// One update: the bytes the text fields wrote, and those bytes read back to it.
    fn same<T: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug>(
        typed: &T,
        text: &str,
    ) {
        let json = serde_json::to_string(typed).unwrap();
        assert_eq!(json, text, "JSON bytes");
        let back: T = serde_json::from_str(&json).unwrap();
        assert_eq!(format!("{back:?}"), format!("{typed:?}"));
    }
    let link = TradeLinkUpdate {
        route_key: key("bybit#X"),
        venue: Venue::Bybit,
        up: false,
        at_timestamp_ms: 8,
    };
    same(&link, r#"{"route_key":"bybit#X","venue":"bybit","up":false,"at_timestamp_ms":8}"#);
    let status = StreamStatusUpdate {
        venue: Venue::Hyperliquid,
        symbol: "BTC".into(),
        stream: StreamWord::TradeLink,
        status: FeedStatus::Disconnected,
    };
    let status_json = format!(
        r#"{{"venue":"hyperliquid","symbol":"BTC","stream":"gateway-trade","status":{}}}"#,
        serde_json::to_string(&FeedStatus::Disconnected).unwrap()
    );
    same(&status, &status_json);
    let delay = DataDelayUpdate {
        venue: Venue::Ibkr,
        symbol: "AAPL.SMART.USD".into(),
        stream: StreamWord::Bars(bar_interval("1m")),
        delay: StreamDelay::Frozen,
    };
    same(
        &delay,
        &format!(
            r#"{{"venue":"ibkr","symbol":"AAPL.SMART.USD","stream":"1m","delay":{}}}"#,
            serde_json::to_string(&StreamDelay::Frozen).unwrap()
        ),
    );
    let flow = FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 9 };
    same(
        &FlowUpdate { venue: Venue::Polymarket, symbol: "TOK".into(), flow },
        &format!(
            r#"{{"venue":"polymarket","symbol":"TOK","flow":{}}}"#,
            serde_json::to_string(&flow).unwrap()
        ),
    );
    let funding = FundingRate {
        timestamp: 1,
        symbol: "BTC-USDT-SWAP.OKX".into(),
        rate: 0.0001,
        interval_ms: Some(28_800_000),
        next_timestamp: Some(2),
        predicted: None,
        price: None,
    };
    same(
        &FundingRateUpdate {
            venue: Venue::Okx,
            symbol: "BTC-USDT-SWAP".into(),
            funding: funding.clone(),
        },
        &format!(
            r#"{{"venue":"okx","symbol":"BTC-USDT-SWAP","funding":{}}}"#,
            serde_json::to_string(&funding).unwrap()
        ),
    );

    for (from, to) in [(r#""hyperliquid""#, r#""paper""#), (r#""gateway-trade""#, r#""gateway""#)] {
        let off = status_json.replacen(from, to, 1);
        serde_json::from_str::<StreamStatusUpdate>(&off).expect_err(&off);
    }
    let link_json = serde_json::to_string(&link).unwrap();
    serde_json::from_str::<TradeLinkUpdate>(&link_json.replacen(r#""bybit""#, r#""paper""#, 1))
        .expect_err("no venue is called `paper`");
}

/// PIN: `BookUpdate.book` behind an `Arc` must NOT change one wire byte. The
/// `#[serde(serialize_with/deserialize_with)]` pair forwards to `L2Book`'s own impls, so the
/// field is written exactly as the bare book. This compares the real `BookUpdate` JSON against a
/// hand-built object carrying the SAME book serialized directly, and asserts string equality
/// (a round-trip alone would also pass a differently-shaped but self-consistent encoding).
#[test]
fn arc_book_field_serializes_exactly_like_a_bare_book() {
    let mut book = L2Book::new(0.5);
    book.apply_snapshot(
        7,
        &[L2BookLevel::new(100.0, 1.5), L2BookLevel::new(99.5, 2.0)],
        &[L2BookLevel::new(100.5, 2.0)],
    );

    let with_arc = serde_json::to_string(&BookUpdate {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        book: Arc::new(book.clone()),
        lane: TickLaneNo::NONE,
    })
    .unwrap();
    // The pre-Arc encoding, reconstructed independently: the same three fields in declaration
    // order, the book serialized straight off `L2Book`'s derive.
    let bare = format!(
        r#"{{"venue":"binance","symbol":"BTCUSDT","book":{}}}"#,
        serde_json::to_string(&book).unwrap()
    );
    assert_eq!(with_arc, bare, "Arc<L2Book> must be wire-transparent");

    // …and back, into a FRESH Arc (identity is not preserved; value is).
    let back: BookUpdate = serde_json::from_str(&with_arc).unwrap();
    assert_eq!(format!("{:?}", *back.book), format!("{book:?}"));
}

/// **The venue of the payloads that carry one as their own field writes the bytes its `String` wrote**, in the JSON
/// the `vike_tradehub_core::mount_topology` sidecar, the stdin control lane and a journal of formats 31..=33 hold: each read
/// from that JSON and written back, its `venue` the word, where the `String` wrote it. Pinned while the fields were
/// text, unchanged since they are `Venue`. The journal's rows: `crates/vike-journal/src/codec_tests/text_pins.rs`'s
/// `a_journaled_venue_writes_the_bytes_its_word_wrote`.
#[test]
fn a_payloads_venue_writes_the_word_its_string_wrote() {
    fn written<T: serde::Serialize + serde::de::DeserializeOwned>(json: &str) -> String {
        let value: T = serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"));
        let back = serde_json::to_string(&value).expect("serializes");
        let again: T = serde_json::from_str(&back).expect("reads back");
        assert_eq!(serde_json::to_string(&again).expect("serializes"), back, "stable");
        back
    }
    vike_order_sessions::test_support::in_table(|| {
        let mount = r#"{"venue":"binance","symbol":"BTCUSDT","interval":"1m","params":{}}"#;
        assert_eq!(written::<MountSpec>(mount), mount);
        let margin = r#"{"venue":"hyperliquid","symbol":"BTC","initial_margin_requirement":0.1}"#;
        assert_eq!(written::<MarginUpdate>(margin), margin);
        let params = written::<ParamsUpdate>(
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","interval":"5m","params":{"Params":{}}}"#,
        );
        assert_eq!(
            params,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","interval":"5m","params":{"Params":{}}}"#
        );
        let reports = written::<crate::ReconcileReports>(concat!(
            r#"{"venue":"bybit","since":42,"orders":[],"fills":[],"positions":[],"#,
            r#""policy":{"default":"Synthesize","per_kind":{}},"balance":null}"#
        ));
        assert!(reports.starts_with(r#"{"venue":"bybit","since":42,"orders":[],"#), "{reports}");
    });
}

mod journal_compat;
