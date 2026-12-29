use super::*;
use crate::test_support::assert_round_trips_in_every_form;
use vike_model::OrderStopAdjustTo;
use vike_order_sessions::test_support::{key, table};

/// A label as the wire's reader reads one this build's grammar takes.
fn label(text: &str) -> Option<AccountLabel> {
    Some(AccountLabel::parse(text).expect("a legal label"))
}

/// A twin carrying `words` as its one `Text` param under the made-up catalog id `id` (a reader of this build renders
/// it as `note #<id>`): what every phrase of the frame crosses as since protocol 6.
fn said(id: u64, words: &str) -> vike_errors::KeptError {
    vike_errors::ErrorCode::of(vike_errors::ErrorId(id), [vike_errors::ParamValue::text(words)])
        .into()
}

fn full_snapshot() -> CoreSnapshotWire {
    CoreSnapshotWire {
        sequence: 42,
        accounts_epoch: 0,
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        trading_state: TradingState::Reducing,
        balance: 10_000.0,
        equity_total: 12_345.67,
        venues: vec![VenueBlockWire {
            account_code: None,
            order_client_id_shape: None,
            trading_status: None,
            venue: "binance".into(),
            balance: 10_000.0,
            realized_pnl: 250.5,
            commissions_paid: 3.25,
            funding_paid: -1.5,
            equity: 12_345.67,
            unrealized: 2_345.67,
            missing_prices: 1,
            margin_used: 500.0,
            free_buying_power: 11_845.67,
            trading_state: TradingState::Reducing,
            account: None,
            route_key: Some("binance".into()),
            symbols: Vec::new(),
            tier: None,
            contract_values: Vec::new(),
            admits_symbols: false,
            quote_rates: Vec::new(),
            quote_rates_in: None,
            ledger_currency: None,
            currency_assumed: false,
            balance_is_own_book: false,
            positions: vec![PositionViewWire {
                venue: "binance".into(),
                symbol: "BTCUSDT".into(),
                position_side: "BOTH".into(),
                size: 0.5,
                average_price: 60_000.0,
                unrealized: 2_345.67,
                leverage: 5.0,
                liquidation_price: 48_000.0,
                mark_source: None,
                shares: Vec::new(),
                lot: None,
            }],
        }],
        orders: vec![OrderViewWire {
            data_delay: None,
            order_client_id: key("c-1"),
            venue: "binance".into(),
            account: None,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 0.5,
            order_type: vike_model::OrderType::Limit,
            price: Some(59_000.0),
            trigger_price: None,
            status: "ACCEPTED".into(),
            venue_order_id: Some("v-9".into()),
            filled_qty: 0.0,
            average_fill_price: 0.0,
            age_ms: Some(61_000),
            trail: None,
            limit_offset: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
            release: None,
            display_quantity: None,
            error: None,
            reduce_only: false,
            mount: None,
        }],
        positions: vec![PositionViewWire {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            position_side: "BOTH".into(),
            size: 0.5,
            average_price: 60_000.0,
            unrealized: 2_345.67,
            leverage: 5.0,
            liquidation_price: 48_000.0,
            mark_source: None,
            shares: Vec::new(),
            lot: None,
        }],
        held_exits: vec![OrderHeldViewWire {
            order_client_id: key("c-2"),
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 0.5,
            order_type: vike_model::OrderType::Stop,
            price: None,
            trigger_price: Some(55_000.0),
            parent_order_id: Some(key("c-1")),
            account: None,
            release: None,
            waiting_says: None,
            release_venue: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
            display_quantity: None,
            reduce_only: false,
            mount: None,
        }],
        error: None,
        bars: vec![BarSeriesWire {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            closed: vec![
                BarWire {
                    timestamp: 1_000,
                    o: 60_000.0,
                    h: 60_100.0,
                    l: 59_900.0,
                    c: 60_050.0,
                    v: 12.5,
                },
                BarWire {
                    timestamp: 61_000,
                    o: 60_050.0,
                    h: 60_200.0,
                    l: 60_000.0,
                    c: 60_150.0,
                    v: 8.0,
                },
            ],
            forming: Some(BarWire {
                timestamp: 121_000,
                o: 60_150.0,
                h: 60_180.0,
                l: 60_120.0,
                c: 60_170.0,
                v: 3.2,
            }),
        }],
        identity: None,
        not_running: Vec::new(),
        key_changed: vec!["bybit#ALT".into()],
        balance_withheld: vec![BalanceWithheldWire {
            route_key: "oanda".into(),
            says: Some(said(11, "assumed USD")),
        }],
        venue_link_down: vec![VenueLinkDownWire {
            route_key: "dukascopy".into(),
            failed_restarts: 2,
            retry_in_ms: 20_000,
            no_adapter: false,
            why_says: Some(said(12, "JForex session disconnected")),
            effect_says: None,
        }],
        venue_path_up: vec!["binance".into()],
        trade_link_down: vec![TradeLinkDownWire {
            route_key: "binance".into(),
            down_ms: 1_500,
            closed: false,
            why_says: Some(said(13, "the gatewayhub is stopping")),
        }],
        price_link_down: vec![PriceLinkDownWire {
            venue: "bybit".into(),
            down_ms: 2_500,
            of: 2,
            why_says: Some(said(14, "connection refused")),
        }],
        price_dials_up: Some(2),
        core_held_stops: vec![OrderEmulationStopViewWire {
            arm_id: key("s0a1"),
            venue: "polymarket".into(),
            symbol: "TOKEN".into(),
            account: "polymarket".into(),
            side: -1,
            qty: 5.0,
            trigger_price: 0.4,
            held: true,
            rearms: 1,
            order_client_id: None,
        }],
        emulated_orders: vec![emulated_chase()],
        reconcile: vec![ReconcileAlertViewWire {
            id: 9,
            account: "bybit".into(),
            kind: "OrphanLocalPosition".into(),
            detail_says: Some(said(
                15,
                "local bybit ETHUSDT BOTH position 8.34 has NO venue position row",
            )),
            proposed_event_count: 0,
        }],
        uptime_ms: Some(86_400_000),
        halt_sentinel: Some(true),
        primary_currency: None,
        published_ms: 0,
        counters: Some(crate::test_support::observe_frame::distinct_counters()),
        log_lines: Some(vec![
            LogLinesWire {
                target: "panic".into(),
                errors: 1,
                warnings: 0,
                latest_error_ms: 1_700_000_000_000,
            },
            LogLinesWire {
                target: "vike_tradehub::publish".into(),
                errors: 0,
                warnings: 7,
                latest_error_ms: 0,
            },
        ]),
        alert_deliveries_failed: Some(2),
        journal: Some(JournalWire {
            total_bytes: 2_214_592_512,
            segments: 33,
            bytes_per_hour: Some(402_653_184),
            over: true,
        }),
        group_notes: Some(vec![crate::test_support::observe_frame::group_note()]),
        recent_notes: Some(vec![crate::test_support::observe_frame::recent_note()]),
    }
}

/// A fully-populated snapshot (every `Some` arm, every list non-empty) round-trips, through every session form.
#[test]
fn wire_snapshot_round_trips_fully_populated() {
    assert_round_trips_in_every_form(&full_snapshot());
}

/// Every `CommandWire` variant round-trips through every session form.
#[test]
fn wire_command_round_trips_each_variant() {
    let commands = vec![
        CommandWire::Submit(OrderRequestWire {
            order_client_id: String::new(),
            venue: "sim".into(),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: "market".into(),
            price: None,
            trigger_price: None,
            reduce_only: false,
            account: None,
            time_in_force: None,
            gtd_expiry: None,
            display_quantity: None,
            release: None,
            trail: None,
            limit_offset: None,
            peg: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
        }),
        CommandWire::Cancel("c-1".into()),
        CommandWire::Modify {
            order_client_id: "c-1".into(),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        CommandWire::MassCancel { venue: None, symbol: None, account: None },
        CommandWire::Flatten { venue: "sim".into(), symbol: "BTCUSDT".into(), account: None },
        CommandWire::MarketExit { venue: Some("binance".into()), account: None },
        CommandWire::SetTradingState(TradingState::Halted),
        // The params payload is the core's own StrategyParams JSON, carried opaquely.
        CommandWire::UpdateParams {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            mount_id: None,
            params: serde_json::json!({"SpreadMaker": {"qty": 2.0, "half_spread": 1.0}}),
        },
        // The strategy FILE mount, then the two retired source arms (registry name / rhai path),
        // which still round-trip for the node to refuse with the fix, then the unmount.
        CommandWire::MountStrategy {
            venue: "binance".into(),
            account: None,
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            controller_id: Some("momentum-a".into()),
            file: Some("trend/momentum.rs".into()),
            name: None,
            rhai: None,
            params: serde_json::json!({"size": 2.0}),
        },
        CommandWire::MountStrategy {
            venue: "binance".into(),
            account: Some("ALT".into()),
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            controller_id: Some("grid-a".into()),
            file: None,
            name: Some("grid".into()),
            rhai: None,
            params: serde_json::json!({"qty": 1.0}),
        },
        CommandWire::MountStrategy {
            venue: "binance".into(),
            account: None,
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            controller_id: None,
            file: None,
            name: None,
            rhai: Some("strategies/breaker.rhai".into()),
            params: serde_json::json!({}),
        },
        CommandWire::UnmountStrategy {
            controller_id: "grid-a".into(),
            position: vike_model::UnmountPosition::Keep,
        },
        CommandWire::ReconcileConfirm { id: 9 },
        CommandWire::ReconcileCancel { id: 9 },
        CommandWire::ResumeVenue { venue: "bybit".into(), force: false },
        CommandWire::ResumeVenue { venue: "bybit".into(), force: true },
        CommandWire::SetAccountTradingState {
            venue: "binance".into(),
            account: Some("ALT".into()),
            state: TradingState::Reducing,
        },
        CommandWire::UnadmitSymbol {
            venue: "binance".into(),
            account: Some("DEFAULT".into()),
            symbol: "ETHUSDT.P".into(),
        },
        CommandWire::UnlatchMount { mount_id: "binance__BTCUSDT__1m".into() },
        CommandWire::ResumeMount { mount_id: "binance__BTCUSDT__1m".into() },
        // A confirm-less edit, and an OLDER client's shape (a file NAME and a typed confirm, both
        // ignored since `docs/decisions/0086`): both round-trip until the fields are deleted.
        CommandWire::SetSetting {
            file: "config.toml".into(),
            key: "config.tradehub_addr".into(),
            value: "127.0.0.1:17879".into(),
            confirm: None,
        },
        CommandWire::SetSetting {
            file: "policy.toml".into(),
            key: "policy.order_value_max".into(),
            value: "250".into(),
            confirm: Some("policy.order_value_max".into()),
        },
        // The TP/SL bracket: `vike_model::OrderBracket` field for field, a MARKET entry here.
        CommandWire::Bracket(OrderBracketWire {
            order_client_id: None,
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 0.5,
            entry_price: None,
            stop_loss: 61_000.0,
            take_profit: 58_000.0,
            account: None,
        }),
    ];
    for c in &commands {
        assert_round_trips_in_every_form(c);
    }
}

/// **An unmount with no `position` key is stop-and-KEEP** (decision 0113's verdict 5): the bytes every client from
/// before the field sends decode to `Keep`, a `Keep` writes those same bytes (no key), and only a close writes the key.
#[test]
fn an_unmount_command_without_a_position_field_is_keep() {
    use vike_model::UnmountPosition::{Close, Keep};
    let old = r#"{"UnmountStrategy":{"controller_id":"grid-a"}}"#;
    let keep = CommandWire::UnmountStrategy { controller_id: "grid-a".into(), position: Keep };
    let decoded: CommandWire = serde_json::from_str(old).expect("the old bytes decode");
    assert_eq!(decoded, keep, "no key is keep");
    assert_eq!(serde_json::to_string(&keep).unwrap(), old, "a keep writes the old bytes");

    let close = CommandWire::UnmountStrategy { controller_id: "grid-a".into(), position: Close };
    assert_eq!(
        serde_json::to_string(&close).unwrap(),
        r#"{"UnmountStrategy":{"controller_id":"grid-a","position":1}}"#
    );
    // the codes are for good: 0 keep, 1 close; an unknown code is refused, never read as keep
    assert_eq!((Keep.code(), Close.code()), (0, 1));
    let unknown = r#"{"UnmountStrategy":{"controller_id":"grid-a","position":2}}"#;
    assert!(serde_json::from_str::<CommandWire>(unknown).is_err(), "an unknown code is no keep");
    assert_round_trips_in_every_form(&keep);
    assert_round_trips_in_every_form(&close);
}

/// **A settings write with NO `file` and NO `confirm` decodes**: the node names a row by its KEY
/// alone (`docs/decisions/0086` points 6 and 7).
///
/// ⚠ The second half is the compatibility pin: the released v0.1.35 daemon still REQUIRES `file`
/// on decode, so a client keeps SENDING one; reader tolerance changes nothing about the writer.
#[test]
fn a_settings_write_with_no_file_and_no_confirm_decodes() {
    let bare = serde_json::json!({
        "SetSetting": { "key": "policy.order_value_max", "value": "250" }
    });
    let cmd: CommandWire = serde_json::from_value(bare)
        .expect("a SetSetting naming only its key and value must decode");
    let CommandWire::SetSetting { file, key, value, confirm } = cmd else {
        panic!("decoded as a different variant")
    };
    assert_eq!((key.as_str(), value.as_str()), ("policy.order_value_max", "250"));
    assert!(file.is_empty(), "an absent file decodes to nothing: {file:?}");
    assert_eq!(confirm, None, "an absent confirm decodes to none");

    let sent = serde_json::to_value(CommandWire::SetSetting {
        file: "policy".into(),
        key: "policy.order_value_max".into(),
        value: "250".into(),
        confirm: None,
    })
    .unwrap();
    assert_eq!(
        sent["SetSetting"]["file"],
        serde_json::json!("policy"),
        "a client still SENDS `file` — the released daemon requires it: {sent}"
    );
}

/// The status payload round-trips fully populated, and with an EMPTY mounts `Vec`, through every session form.
#[test]
fn wire_strategy_status_round_trips() {
    let full = StrategyStatusWire {
        identity: HubIdentityWire {
            name: "the build runner".into(),
            strategy: "spread_maker".into(),
            params: "qty=1 half_spread=0.5".into(),
            live: true,
            build: "vike 0.1.0 (abc1234)".into(),
            advertise_addr: "203.0.113.7:7879".into(),
            priced_venues: None,
        },
        effective_params: "qty=1 half_spread=0.5".into(),
        mounts: vec![MountViewWire {
            order_client_id_code: None,
            strategy: "spread_maker".into(),
            params: "qty=1 half_spread=0.5".into(),
            live: true,
            venue: Some("binance".into()),
            symbol: Some("BTCUSDT".into()),
            interval: Some("1m".into()),
            mount_id: Some(vike_model::MountId::new("maker_a")),
            // A REAL `vike_model::StrategyParams` shape, not a toy object: the contract is that
            // the core's own bytes round-trip unexamined.
            typed_params: Some(serde_json::json!({
                "SpreadMaker": { "qty": 1.0, "half_spread": 0.5, "avellaneda_stoikov": null }
            })),
            asset_class: Some("CryptoPerp".into()),
            latched: false,
            stopped: false,
            stop_cause: None,
            route_key: Some("binance#ALT".into()),
            tier: Some("demo".into()),
            not_running: true,
            refused: false,
            building: false,
            sandbox: None,
            error: None,
        }],
    };
    for status in [full.clone(), StrategyStatusWire { mounts: Vec::new(), ..full }] {
        assert_round_trips_in_every_form(&status);
    }
}

/// The additive-field contract: a `MountViewWire` from a node that predates
/// [`crate::proto::FEATURE_STRATEGY_PARAMS`] parses with an EMPTY addressing key and `None` params.
/// ⚠ That is indistinguishable from a new node's "no typed params", which is why the capability
/// exists; [`crate::tradehub_handle::strategy_params`] checks it.
#[test]
fn a_mount_row_without_the_params_fields_parses_as_empty() {
    let js = r#"{"strategy":"spread_maker","params":"qty=1 half_spread=0.5","live":true}"#;
    let row: MountViewWire = serde_json::from_str(js).expect("an old node's row still parses");
    assert_eq!(row.strategy, "spread_maker");
    assert!(row.live, "the pre-existing fields are untouched");
    assert_eq!((row.venue, row.symbol, row.interval), (None, None, None));
    assert_eq!(row.typed_params, None);
    assert_eq!((row.route_key, row.tier, row.not_running), (None, None, false));
}

/// A minimal `OrderRequestWire` (required fields only) deserializes.
#[test]
fn wire_order_request_accepts_minimal_json() {
    let js = r#"{"venue":"sim","symbol":"BTCUSDT","side":1,"qty":1.0,"order_type":"market"}"#;
    let req: OrderRequestWire = serde_json::from_str(js).unwrap();
    assert_eq!(req.order_client_id, "");
    assert_eq!(req.price, None);
    assert!(!req.reduce_only);
}

/// The identity block round-trips when present; paper-vs-live survives exactly.
#[test]
fn identity_roundtrips_when_present() {
    let mut s = full_snapshot();
    s.identity = Some(HubIdentityWire {
        name: "the build runner".into(),
        strategy: "spread_maker".into(),
        params: "qty=1 half_spread=0.5".into(),
        live: true,
        build: "vike 0.1.0 (abc1234)".into(),
        advertise_addr: "203.0.113.7:7879".into(),
        priced_venues: None,
    });
    let json = serde_json::to_string(&s).unwrap();
    let back: CoreSnapshotWire = serde_json::from_str(&json).unwrap();
    assert_eq!(back.identity.as_ref().unwrap().name, "the build runner");
    assert!(back.identity.as_ref().unwrap().live);
}

/// The additive-field contract: a frame from a node that predates `identity` parses as `None`.
#[test]
fn a_frame_without_identity_parses_as_none() {
    let mut s = full_snapshot();
    s.identity = None;
    let mut v: serde_json::Value = serde_json::to_value(&s).unwrap();
    v.as_object_mut().unwrap().remove("identity");
    let back: CoreSnapshotWire = serde_json::from_value(v).unwrap();
    assert!(back.identity.is_none());
}

/// The same contract for the ACCOUNT-SET digest: absent parses as `0`. That `0` is the stamp an
/// MCP preview takes against an older node (`crates/vike-mcp/src/venue_gate.rs`'s
/// `Server::node_accounts_epoch`), and two zeroes compare EQUAL at confirm, which keeps the
/// account-set refusal off every older node.
#[test]
fn a_frame_without_accounts_epoch_parses_as_zero() {
    let mut s = full_snapshot();
    // Non-zero, so the `0` read back below is the DEFAULT rather than a value that survived.
    s.accounts_epoch = 0xDEAD_BEEF;
    let mut v: serde_json::Value = serde_json::to_value(&s).unwrap();
    assert!(
        v.as_object_mut().unwrap().remove("accounts_epoch").is_some(),
        "the serialised frame carried the field this test drops"
    );
    let back: CoreSnapshotWire =
        serde_json::from_value(v).expect("a frame from a node predating the field still parses");
    assert_eq!(back.accounts_epoch, 0, "an absent epoch reads as 0, the pre-field answer");
}

/// The same contract one struct down: an identity block without
/// [`HubIdentityWire::advertise_addr`] parses with it EMPTY — not an error (which would drop the
/// whole frame) and not a fact about the daemon ("reported no address").
#[test]
fn an_identity_without_the_advertise_field_parses_as_empty() {
    let js = r#"{"name":"the build runner","strategy":"spread_maker","params":"{}","live":true,
                     "build":"vike 0.1.0 (abc1234)"}"#;
    let id: HubIdentityWire =
        serde_json::from_str(js).expect("an old node's identity block still parses");
    assert_eq!(id.name, "the build runner", "the pre-existing fields are untouched");
    assert!(id.live);
    assert_eq!(id.advertise_addr, "", "absent is EMPTY, never an error and never a default IP");
}

// -----------------------------------------------------------------------------------------
// The ADDRESS a command carries
// -----------------------------------------------------------------------------------------

fn order(venue: &str) -> OrderRequestWire {
    OrderRequestWire {
        order_client_id: "c-1".into(),
        venue: venue.into(),
        symbol: "SYM".into(),
        side: 1,
        qty: 1.0,
        order_type: "limit".into(),
        price: Some(1.0),
        trigger_price: None,
        reduce_only: false,
        account: None,
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    }
}

/// Every venue-carrying variant answers with ITS OWN venue field: the node routes on exactly this
/// string, so a mis-wired arm is a mis-routed order.
#[test]
fn every_venue_carrying_variant_answers_with_its_own_venue() {
    assert_eq!(CommandWire::Submit(order("binance")).addressed_venue(), Some("binance"));
    assert_eq!(
        CommandWire::Flatten { venue: "okx".into(), symbol: "SYM".into(), account: None }
            .addressed_venue(),
        Some("okx")
    );
    assert_eq!(
        CommandWire::MassCancel { venue: Some("bybit".into()), symbol: None, account: None }
            .addressed_venue(),
        Some("bybit")
    );
    assert_eq!(
        CommandWire::MarketExit { venue: Some("deribit".into()), account: None }.addressed_venue(),
        Some("deribit")
    );
    assert_eq!(
        CommandWire::UpdateParams {
            venue: "aster".into(),
            symbol: "SYM".into(),
            interval: "1m".into(),
            mount_id: None,
            params: serde_json::json!({}),
        }
        .addressed_venue(),
        Some("aster")
    );
    assert_eq!(
        CommandWire::MountStrategy {
            venue: "hyperliquid".into(),
            account: None,
            symbol: "SYM".into(),
            interval: "1m".into(),
            controller_id: None,
            file: None,
            name: Some("buy_hold".into()),
            rhai: None,
            params: serde_json::json!({}),
        }
        .addressed_venue(),
        Some("hyperliquid")
    );
    assert_eq!(
        CommandWire::Bracket(OrderBracketWire {
            order_client_id: None,
            venue: "bybit".into(),
            symbol: "SYM".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(1.0),
            stop_loss: 0.9,
            take_profit: 1.1,
            account: None,
        })
        .addressed_venue(),
        Some("bybit")
    );
}

/// The per-venue resume names the exchange whose halt it releases, so a node with no engine for it
/// refuses before the `Ack` (`venue_refusal`) and `force` changes nothing about the address.
#[test]
fn a_resume_venue_addresses_its_venue() {
    for force in [false, true] {
        assert_eq!(
            CommandWire::ResumeVenue { venue: "bybit".into(), force }.addressed_venue(),
            Some("bybit")
        );
    }
}

/// A frame without `force` decodes as `false` (the field defaults), and the key is written either way.
#[test]
fn a_resume_venue_frame_defaults_force_to_false() {
    let back: CommandWire = serde_json::from_str(r#"{"ResumeVenue":{"venue":"bybit"}}"#).unwrap();
    assert_eq!(back, CommandWire::ResumeVenue { venue: "bybit".into(), force: false });
    let js = serde_json::to_string(&back).unwrap();
    assert!(js.contains("\"force\":false"), "{js}");
}

/// The account-scoped state names the exchange of its account, so a node with no engine for it refuses
/// before the `Ack`; the state and the account ride the frame, and a frame an OLDER peer would send (no
/// such variant) is exactly the pre-existing vocabulary: every older frame still parses.
#[test]
fn an_account_trading_state_addresses_its_venue_and_old_frames_still_parse() {
    let cmd = CommandWire::SetAccountTradingState {
        venue: "binance".into(),
        account: Some("ALT".into()),
        state: TradingState::Halted,
    };
    assert_eq!(cmd.addressed_venue(), Some("binance"));
    let js = serde_json::to_string(&cmd).unwrap();
    assert_eq!(
        js,
        r#"{"SetAccountTradingState":{"venue":"binance","account":"ALT","state":"Halted"}}"#
    );
    assert_eq!(serde_json::from_str::<CommandWire>(&js).unwrap(), cmd);
    // The frames an old gatewayhub / node pair already exchanges, untouched by the new variant.
    let node_wide: CommandWire = serde_json::from_str(r#"{"SetTradingState":"Halted"}"#).unwrap();
    assert_eq!(node_wide, CommandWire::SetTradingState(TradingState::Halted));
    let resume: CommandWire = serde_json::from_str(r#"{"ResumeVenue":{"venue":"bybit"}}"#).unwrap();
    assert_eq!(resume, CommandWire::ResumeVenue { venue: "bybit".into(), force: false });
    // ...and a NEW variant is what an old node cannot decode, which is why the client refuses locally.
    assert!(serde_json::from_str::<CommandWire>(r#"{"NoSuchVerb":{"venue":"x"}}"#).is_err());
}

/// The give-back of an admitted symbol (decision 0205) names the exchange of its account, carries the book and the
/// symbol, and is a frame an older node cannot decode (the client owes `unadmit-symbol` before it sends one).
#[test]
fn an_unadmit_addresses_its_venue_and_has_a_pinned_shape() {
    let cmd = CommandWire::UnadmitSymbol {
        venue: "binance".into(),
        account: Some("ALT".into()),
        symbol: "ETHUSDT.P".into(),
    };
    assert_eq!(cmd.addressed_venue(), Some("binance"));
    let js = serde_json::to_string(&cmd).unwrap();
    assert_eq!(js, r#"{"UnadmitSymbol":{"venue":"binance","account":"ALT","symbol":"ETHUSDT.P"}}"#);
    assert_eq!(serde_json::from_str::<CommandWire>(&js).unwrap(), cmd);
}

/// A resume names a mount, not a venue, has a pinned shape and is the variant a pre-policy node cannot decode, and
/// the mount row's `stopped` flag is ADDITIVE: absent from the bytes while false (the row an older node sends and
/// receives), present when the `stop` policy holds the mount (decision 0305).
#[test]
fn a_resume_names_a_mount_not_a_venue_and_the_row_flag_is_additive() {
    let cmd = CommandWire::ResumeMount { mount_id: "binance__BTCUSDT__1m".into() };
    assert_eq!((cmd.addressed_venue(), cmd.names_no_account()), (None, None));
    let js = serde_json::to_string(&cmd).unwrap();
    assert_eq!(js, r#"{"ResumeMount":{"mount_id":"binance__BTCUSDT__1m"}}"#);
    assert_eq!(serde_json::from_str::<CommandWire>(&js).unwrap(), cmd);

    let row = |stopped| MountViewWire {
        order_client_id_code: None,
        strategy: "grid".into(),
        params: String::new(),
        live: true,
        venue: Some("binance".into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: Some(vike_model::MountId::new("binance__BTCUSDT__1m")),
        typed_params: None,
        asset_class: None,
        latched: false,
        stopped,
        stop_cause: None,
        route_key: None,
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let running = serde_json::to_string(&row(false)).unwrap();
    assert!(!running.contains("stopped"), "a running row writes no key: {running}");
    assert!(serde_json::to_string(&row(true)).unwrap().contains(r#""stopped":true"#));
    // A row from a node that predates the flag decodes as not stopped.
    let old: MountViewWire = serde_json::from_str(&running).unwrap();
    assert_eq!(old, row(false));
}

/// The un-latch of a mount's budget (decision 0239) names its mount by id and no venue, has a pinned shape, and
/// the mount row's `latched` flag is ADDITIVE: absent from the bytes while false (the row an older node sends and
/// receives), present when the latch is spent.
#[test]
fn an_unlatch_names_a_mount_not_a_venue_and_the_row_flag_is_additive() {
    let cmd = CommandWire::UnlatchMount { mount_id: "binance__BTCUSDT__1m".into() };
    assert_eq!(cmd.addressed_venue(), None);
    let js = serde_json::to_string(&cmd).unwrap();
    assert_eq!(js, r#"{"UnlatchMount":{"mount_id":"binance__BTCUSDT__1m"}}"#);
    assert_eq!(serde_json::from_str::<CommandWire>(&js).unwrap(), cmd);

    let row = |latched| MountViewWire {
        order_client_id_code: None,
        strategy: "grid".into(),
        params: String::new(),
        live: true,
        venue: Some("binance".into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: Some(vike_model::MountId::new("binance__BTCUSDT__1m")),
        typed_params: None,
        asset_class: None,
        latched,
        stopped: false,
        stop_cause: None,
        route_key: None,
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let free = serde_json::to_string(&row(false)).unwrap();
    assert!(!free.contains("latched"), "an unlatched row writes no key: {free}");
    for added in ["route_key", "tier", "not_running"] {
        assert!(!free.contains(added), "a row that says nothing writes no `{added}`: {free}");
    }
    assert!(serde_json::to_string(&row(true)).unwrap().contains(r#""latched":true"#));
    // A row from a node that predates the flag decodes as not latched.
    let old: MountViewWire = serde_json::from_str(&free).unwrap();
    assert!(!old.latched);
    assert_eq!(old, row(false));
}

/// The three ADDRESS-LESS classes answer `None`. The UNSCOPED panic button is here deliberately:
/// a routing gate that could refuse it would be a kill switch with a prerequisite.
#[test]
fn the_address_less_variants_answer_none() {
    for cmd in [
        CommandWire::Cancel("c-1".into()),
        CommandWire::Modify {
            order_client_id: "c-1".into(),
            new_qty: None,
            new_price: None,
            new_trigger_price: None,
        },
        CommandWire::SetTradingState(TradingState::Halted),
        CommandWire::MassCancel { venue: None, symbol: None, account: None },
        CommandWire::MarketExit { venue: None, account: None },
        CommandWire::UnmountStrategy {
            controller_id: "m-1".into(),
            position: vike_model::UnmountPosition::Keep,
        },
        CommandWire::ReconcileConfirm { id: 9 },
        CommandWire::ReconcileCancel { id: 9 },
        CommandWire::UnlatchMount { mount_id: "m-1".into() },
        CommandWire::ResumeMount { mount_id: "m-1".into() },
        CommandWire::SetSetting {
            file: "policy.toml".into(),
            key: "policy.order_value_max".into(),
            value: "250".into(),
            confirm: Some("policy.order_value_max".into()),
        },
    ] {
        assert_eq!(cmd.addressed_venue(), None, "{cmd:?} addresses no venue");
    }
}

/// The venue is REQUIRED and always was: a `Submit` body without it does not decode, so the
/// node-side routing gate checks an existing field (no [`crate::proto::NODE_PROTO_VERSION`] bump).
#[test]
fn a_submit_body_without_a_venue_key_does_not_decode() {
    let js = r#"{"Submit":{"order_client_id":"c-1","symbol":"SYM","side":1,"qty":1.0,
                     "order_type":"limit","price":1.0}}"#;
    assert!(
        serde_json::from_str::<CommandWire>(js).is_err(),
        "the venue is a plain String with no serde default — absent is an ERROR, never empty"
    );
}

// -----------------------------------------------------------------------------------------
// What an account's engine trades, its account's tier, which account an order rests in, and the
// accounts that do not run: all additive fields.
// -----------------------------------------------------------------------------------------

/// A block from a node that predates `symbols` and `tier` decodes as "not said".
#[test]
fn a_venue_block_without_symbols_or_tier_still_decodes() {
    let json = r#"{"venue":"binance","balance":0.0,"realized_pnl":0.0,"commissions_paid":0.0,
        "funding_paid":0.0,"equity":0.0,"unrealized":0.0,"missing_prices":0,"margin_used":0.0,
        "free_buying_power":0.0,"trading_state":"Active","positions":[]}"#;
    let v: VenueBlockWire = serde_json::from_str(json).expect("an older node's block decodes");
    assert!(v.symbols.is_empty());
    assert_eq!(v.tier, None);
}

/// The tier rides as its WORD (decision 0156: no tier enum on this wire, decision 0091 §3), under
/// the key `tier`, and round-trips unchanged.
#[test]
fn symbols_and_tier_round_trip() {
    let mut v = full_snapshot().venues.remove(0);
    v.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
    v.tier = Some("live".into());
    let json = serde_json::to_string(&v).expect("serializes");
    assert!(json.contains("\"tier\":\"live\""), "the word on the wire: {json}");
    assert!(!json.contains("\"mode\""), "no second key for one fact: {json}");
    let back: VenueBlockWire = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, v);
}

/// **A tier value that is not a string is "not said", never a decode failure** (the observe loop
/// ends the link on an undecodable frame). Every such shape a newer node could send reads as
/// `None` with the REST of the block untouched; a STRING is carried as given (the reader's one
/// tier parser judges the word, so `quantum` arrives as `quantum` and is refused there).
#[test]
fn a_tier_value_that_is_not_a_word_reads_as_not_said_and_the_rest_of_the_block_survives() {
    let mut block = full_snapshot().venues.remove(0);
    block.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
    block.account = label("SUB");
    block.tier = Some("live".into());
    let mut expected = block.clone();
    expected.tier = None;
    let mut frame = serde_json::to_value(&block).expect("serializes");
    for unknown in [
        serde_json::json!(7),
        serde_json::json!(true),
        serde_json::json!(["live"]),
        serde_json::json!({"tier": "live"}),
        serde_json::Value::Null,
    ] {
        frame["tier"] = unknown.clone();
        let back: VenueBlockWire = serde_json::from_value(frame.clone())
            .unwrap_or_else(|e| panic!("`\"tier\": {unknown}` must decode as not said: {e}"));
        assert_eq!(
            back, expected,
            "`\"tier\": {unknown}` reads as not said and moves nothing else"
        );
    }
    frame.as_object_mut().expect("a block is an object").remove("tier");
    let back: VenueBlockWire = serde_json::from_value(frame.clone()).expect("decodes");
    assert_eq!(back, expected, "an absent key");
    for word in ["paper", "demo", "live", "quantum"] {
        frame["tier"] = serde_json::json!(word);
        let back: VenueBlockWire = serde_json::from_value(frame.clone()).expect("decodes");
        let read = back.tier.expect("a word is said");
        assert_eq!(read.to_string(), word, "a word is carried as given");
        assert_eq!(
            read.is_known(),
            word != "quantum",
            "a word this build does not read is kept as itself"
        );
    }
}

/// …and through the frame the observe loop decodes: an odd value beside a word; the frame decodes,
/// the word is kept, the odd value is "not said".
#[test]
fn a_snapshot_frame_with_one_odd_tier_still_decodes_and_keeps_the_word() {
    use crate::proto::Response;

    let mut snap = full_snapshot();
    let mut second = snap.venues[0].clone();
    second.venue = "okx".into();
    second.route_key = Some("okx".into());
    snap.venues[0].tier = Some("demo".into());
    second.tier = Some("live".into());
    snap.venues.push(second);

    let mut frame =
        serde_json::to_value(Response::SnapshotFrame(Box::new(snap.clone()))).expect("serializes");
    // A value that is no word number (a number no declaration names is a violation: the reader refuses it).
    frame["SnapshotFrame"]["frame"]["venues"][0]["tier"] = serde_json::json!(true);

    let Response::SnapshotFrame(back) = serde_json::from_value::<Response>(frame)
        .expect("an odd tier value must not fail the frame")
    else {
        panic!("a snapshot frame decodes as a snapshot frame");
    };
    assert_eq!(back.venues[0].tier, None, "the value this reader cannot take is not said");
    assert_eq!(
        back.venues[1].tier,
        Some(Named::Known(vike_model::AccountTier::Live)),
        "the word is kept"
    );
    // Nothing else in the frame moved.
    snap.venues[0].tier = None;
    assert_eq!(*back, snap);
}

/// A block that says nothing about its engine puts NEITHER key on the wire. Asserted on the TEXT:
/// a round trip would pass with `"symbols":[]` and `"tier":null`, keys an older client never saw.
#[test]
fn a_venue_block_that_says_nothing_about_its_engine_serialises_without_either_key() {
    let mut v = full_snapshot().venues.remove(0);
    // Set outright rather than left to the fixture: the fixture's values are incidental.
    v.symbols = Vec::new();
    v.tier = None;
    let json = serde_json::to_string(&v).expect("serializes");
    assert!(!json.contains("\"symbols\""), "{json}");
    assert!(!json.contains("\"tier\""), "{json}");
}

/// **The accounts that do NOT run ride the frame with their reasons** (decision 0156): the default
/// account's key is the bare venue and carries no `account`; a labelled one carries its label; a
/// tier no row states is ABSENT, never a guessed word; the reason is the block's key, its badge said from it.
#[test]
fn the_accounts_that_do_not_run_round_trip_with_their_reasons() {
    let mut snap = full_snapshot();
    snap.not_running = vec![
        ArmingNotRunningViewWire {
            venue: "bybit".into(),
            account: None,
            route_key: "bybit".into(),
            tier: Some("live".into()),
            detail_error: None,
            block_word: Some(ArmingBlock::LiveCredentialsAbsent),
            error: None,
        },
        ArmingNotRunningViewWire {
            venue: "okx".into(),
            account: label("ALT"),
            route_key: "okx#ALT".into(),
            tier: None,
            detail_error: None,
            block_word: None,
            error: None,
        },
    ];
    let json = serde_json::to_string(&snap).expect("serializes");
    assert!(json.contains("\"block_word\":\"live_credentials_absent\""), "{json}");
    assert_eq!(snap.not_running[0].say(vike_errors::HubKey::LOCAL), "no live credentials");
    let not_running = &serde_json::to_value(&snap).expect("serializes")["not_running"];
    assert!(not_running[0].get("account").is_none(), "the default account names no label");
    assert!(not_running[1].get("tier").is_none(), "no row states a tier: the key is absent");
    let back: CoreSnapshotWire = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, snap);
}

/// A frame from a node that predates `not_running` decodes with none, and a frame in which every
/// account runs puts no `not_running` key on the wire at all.
#[test]
fn a_frame_without_not_running_decodes_and_an_empty_list_is_not_written() {
    let snap = full_snapshot();
    assert!(snap.not_running.is_empty(), "precondition");
    let json = serde_json::to_string(&snap).expect("serializes");
    assert!(!json.contains("\"not_running\""), "{json}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&json).expect("an older node's frame decodes");
    assert!(back.not_running.is_empty());
}

/// `key_changed` is route keys and nothing else on the wire; an empty list writes no key (a frame is
/// byte-identical to an older node's), and a frame without it decodes as "none changed".
#[test]
fn key_changed_is_route_keys_only_and_an_empty_list_is_not_written() {
    let mut snap = full_snapshot();
    assert_eq!(
        KEY_CHANGED_WARNING,
        "key changed in the database - the old key is still in use until a restart"
    );
    assert_eq!(serde_json::to_value(&snap).expect("serializes")["key_changed"][0], "bybit#ALT");
    snap.key_changed.clear();
    let json = serde_json::to_string(&snap).expect("serializes");
    assert!(!json.contains("key_changed"), "{json}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&json).expect("an older node's frame decodes");
    assert!(back.key_changed.is_empty());
}

/// **A held balance is a route key and its reason's twin on the wire, and an empty list is not written**: a frame
/// with nothing held is byte-identical to an older node's, a frame without the key decodes as "nothing held", and an
/// OLDER observer (this struct before the field) ignores the key because no feature string guards it (decision 0112
/// verdict 3).
#[test]
fn balance_held_is_a_twin_only_and_an_empty_list_is_not_written() {
    let mut snap = full_snapshot();
    let value = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(
        value["balance_withheld"],
        serde_json::json!([{ "route_key": "oanda", "says": {"id": 11, "params": [{"text": "assumed USD"}]} }])
    );
    snap.balance_withheld.clear();
    let json = serde_json::to_string(&snap).expect("serializes");
    assert!(!json.contains("balance_withheld"), "{json}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&json).expect("an older node's frame decodes");
    assert!(back.balance_withheld.is_empty());
}

/// **A venue path that is down is a route key, a twin and two counters on the wire, an empty list is not written, and
/// every old/new pairing reads** (decision 0112 verdict 3, a pure addition to a reply): a frame with every path up is
/// byte-identical to an older node's (no key), a frame without the key decodes as "none down" (an older node: the
/// engine reads as it always did), an OLDER observer (this struct without the field) ignores the key, and a frame
/// that names the outage decodes whole under this one. No journal is involved: the field is stamped on the frame
/// by the publisher, never folded or stored.
#[test]
fn venue_link_down_is_additive_and_old_and_new_observers_read_each_other() {
    let mut snap = full_snapshot();
    let value = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(
        value["venue_link_down"],
        serde_json::json!([{
            "route_key": "dukascopy",
            "failed_restarts": 2,
            "retry_in_ms": 20_000,
            "why_says": {"id": 12, "params": [{"text": "JForex session disconnected"}]}
        }])
    );
    let with = serde_json::to_string(&snap).expect("serializes");
    let back: CoreSnapshotWire = serde_json::from_str(&with).expect("a new node's frame decodes");
    assert_eq!(back.venue_link_down, snap.venue_link_down);

    // An older OBSERVER: the snapshot as v0.1.91 declared it knows no such key, and serde ignores it (no
    // `deny_unknown_fields` on the frame). A reader of exactly the old keys it needs stands in for it.
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
        venues: Vec<VenueBlockWire>,
        #[serde(default)]
        balance_withheld: Vec<BalanceWithheldWire>,
    }
    let old: Before = serde_json::from_str(&with).expect("an older observer reads a newer frame");
    assert_eq!((old.sequence, old.venues.len(), old.balance_withheld.len()), (42, 1, 1));

    // A NEWER observer against an OLDER node: the frame has no key and reads as nothing down.
    snap.venue_link_down.clear();
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("venue_link_down"), "an empty list is not written: {without}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&without).expect("an older node's frame decodes");
    assert!(back.venue_link_down.is_empty());
}

/// **`VenueBlockWire::trading_status` is additive both ways, and a status this build cannot read is not said**
/// (decision 0305): the status round-trips as the model type, an older observer ignores the key, an older node's
/// frame reads `None`, and a cause a newer node adds, or a shape the model's validated deserialization refuses (a
/// cause off its step, a block the account runs under), reads `None` without failing the frame.
#[test]
fn the_trading_status_is_additive_and_a_cause_this_build_cannot_name_keeps_its_state() {
    let mut snap = full_snapshot();
    let not_running =
        vike_model::TradingStatusCause::of_arming(vike_model::ArmingBlock::NoCredentials)
            .expect("no credentials is a reason an account does not run");
    let status = vike_model::TradingStatus::caused(
        vike_model::accounts::account_keys::AccountRef::from_word("binance").ok(),
        not_running,
        1_700_000_000_000,
    );
    snap.venues[0].trading_status = Some(status);
    let with = serde_json::to_string(&snap).expect("serializes");
    let back: CoreSnapshotWire = serde_json::from_str(&with).expect("a new node's frame decodes");
    assert_eq!(back.venues[0].trading_status, Some(status));

    // An older OBSERVER reads the block's old keys and ignores this one (no `deny_unknown_fields`).
    #[derive(serde::Deserialize)]
    struct Before {
        venue: String,
        trading_state: TradingState,
    }
    let value = serde_json::to_value(&snap).expect("serializes");
    let old: Before =
        serde_json::from_value(value["venues"][0].clone()).expect("an older observer");
    assert_eq!((old.venue.as_str(), old.trading_state), ("binance", snap.venues[0].trading_state));

    // A NEWER node's cause, without and with a payload, and a block under which the account RUNS named as why it does
    // not: the STATE is kept, its cause `Unknown` to this build. (A newer block WORD inside `AccountNotRunning` reads as
    // `ArmingBlock::AdapterFailed`, the model's rule.) A cause off its step (`Active` with a cause, the reconcile wait
    // at `Halted`) is not said, never a guess.
    let with_cause = |state: &str, cause: serde_json::Value| {
        let mut value = serde_json::to_value(&snap).expect("serializes");
        value["venues"][0]["trading_status"]["state"] = serde_json::json!(state);
        value["venues"][0]["trading_status"]["cause"] = cause;
        let back: CoreSnapshotWire =
            serde_json::from_value(value).expect("the frame still decodes");
        assert_eq!(back.venues[0].trading_state, snap.venues[0].trading_state);
        back.venues[0].trading_status
    };
    let newer = [
        ("Halted", TradingState::Halted, serde_json::json!("ACauseFromTheFuture")),
        ("Reducing", TradingState::Reducing, serde_json::json!({"Unheard": 1})),
        (
            "Halted",
            TradingState::Halted,
            serde_json::json!({"AccountNotRunning": {"Arming": "orders_held"}}),
        ),
    ];
    for (word, state, cause) in newer {
        let said = with_cause(word, cause).expect("the state is said");
        assert_eq!(
            (said.state(), said.cause()),
            (state, Some(vike_model::TradingStatusCause::Unknown))
        );
    }
    for (state, cause) in [
        ("Active", serde_json::json!("HaltFile")),
        ("Halted", serde_json::json!("AwaitingReconcile")),
    ] {
        assert_eq!(with_cause(state, cause), None, "not said, never a guess");
    }
    // ...and the frame's own form of the cause is the model's (the block as its wire word).
    let value = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(
        value["venues"][0]["trading_status"]["cause"],
        serde_json::json!({"AccountNotRunning": {"Arming": "no_credentials"}})
    );

    // An OLDER node writes no key, and the frame reads as not said.
    snap.venues[0].trading_status = None;
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("trading_status"), "an absent status is not written: {without}");
    let back: CoreSnapshotWire = serde_json::from_str(&without).expect("an older node's frame");
    assert_eq!(back.venues[0].trading_status, None);
}

/// **The readings of a session are additive both ways**: `no_adapter` is written only when true, an older node's frame
/// reads as not known (an empty `venue_path_up`, no `price_dials_up`, which is never zero), and `say` does not call a
/// missing adapter a path.
#[test]
fn the_session_readings_are_additive_and_a_missing_adapter_says_so() {
    let mut snap = full_snapshot();
    let with = serde_json::to_string(&snap).expect("serializes");
    let back: CoreSnapshotWire = serde_json::from_str(&with).expect("a new node's frame decodes");
    assert_eq!(back.venue_path_up, [AccountNamed::from_word("binance")]);
    assert_eq!(back.price_dials_up, Some(2));
    assert!(!back.venue_link_down[0].no_adapter);

    snap.venue_path_up.clear();
    snap.price_dials_up = None;
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("venue_path_up") && !without.contains("price_dials_up"), "{without}");
    let older: CoreSnapshotWire =
        serde_json::from_str(&without).expect("an older node's frame decodes");
    assert_eq!((older.venue_path_up.len(), older.price_dials_up), (0, None));

    let gone = VenueLinkDownWire {
        route_key: "ctrader".into(),
        failed_restarts: 0,
        retry_in_ms: 0,
        no_adapter: true,
        why_says: Some(link_said("the bridge panicked")),
        effect_says: Some(link_said("every order is refused")),
    };
    assert_eq!(
        gone.say(vike_errors::HubKey::LOCAL),
        "the gatewayhub has NO LIVE ADAPTER for this account (the bridge panicked): every order is refused"
    );
    let value = serde_json::to_value(&gone).expect("serializes");
    assert_eq!(value["no_adapter"], true);
    assert!(
        serde_json::to_value(VenueLinkDownWire { no_adapter: false, ..gone })
            .expect("serializes")
            .get("no_adapter")
            .is_none(),
        "absent when false"
    );
}

/// **The two hub links and a NOT RUNNING row's cause are additive both ways**: a frame with every link up carries no
/// key, so it is byte-identical to an older node's; `closed` and `detail_error` are written only when they say
/// something; a frame from an older node decodes as nothing listed; and an older observer ignores the keys.
#[test]
fn the_hub_links_and_the_cause_of_a_refused_start_are_additive_both_ways() {
    let mut snap = full_snapshot();
    let value = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(
        value["trade_link_down"],
        serde_json::json!([{
            "route_key": "binance",
            "down_ms": 1_500,
            "why_says": {"id": 13, "params": [{"text": "the gatewayhub is stopping"}]}
        }]),
        "a link that redials writes no `closed`"
    );
    assert_eq!(
        value["price_link_down"],
        serde_json::json!([{
            "venue": "bybit",
            "down_ms": 2_500,
            "of": 2,
            "why_says": {"id": 14, "params": [{"text": "connection refused"}]}
        }])
    );
    let with = serde_json::to_string(&snap).expect("serializes");
    let back: CoreSnapshotWire = serde_json::from_str(&with).expect("a new node's frame decodes");
    assert_eq!(back.trade_link_down, snap.trade_link_down);
    assert_eq!(back.price_link_down, snap.price_link_down);

    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
    }
    let old: Before = serde_json::from_str(&with).expect("an older observer reads a newer frame");
    assert_eq!(old.sequence, 42);

    snap.trade_link_down[0].closed = true;
    let closed = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(closed["trade_link_down"][0]["closed"], true);

    snap.trade_link_down.clear();
    snap.price_link_down.clear();
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("trade_link_down"), "no list, no key: {without}");
    assert!(!without.contains("price_link_down"), "no list, no key: {without}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&without).expect("an older node's frame decodes");
    assert!(back.trade_link_down.is_empty() && back.price_link_down.is_empty());

    let row = ArmingNotRunningViewWire {
        venue: "ibkr".into(),
        account: None,
        route_key: "ibkr".into(),
        tier: None,
        detail_error: None,
        block_word: None,
        error: None,
    };
    let text = serde_json::to_string(&row).expect("serializes");
    assert!(!text.contains("detail"), "no cause, no key: {text}");
    let row =
        ArmingNotRunningViewWire { detail_error: Some(said(16, "held by another client")), ..row };
    let text = serde_json::to_string(&row).expect("serializes");
    assert!(
        text.contains(r#""detail_error":{"id":16,"params":[{"text":"held by another client"}]}"#),
        "{text}"
    );
    let back: ArmingNotRunningViewWire = serde_json::from_str(&text).expect("decodes");
    assert_eq!(back, row);
}

/// **A refused start's cause is said from its twin, and only from it** (row S; protocol 6 dropped the text beside it):
/// with the node's own sentence's code (`detail_error`, `vike-tradehub`'s `RefusalTradehubAdapterStart`) a reader says
/// the twin's words after the block's badge; with none the row says its badge alone; an id this build's table does not
/// know reads as `note #<id>`. The row round-trips in both session codecs.
#[test]
fn a_refused_starts_detail_is_said_from_its_twin() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    let unservable = vike_errors::ErrorCode::of(
        vike_errors_table::entry_of_word("tradehub.adapter_start.lease_unservable")
            .expect("the table knows it")
            .id,
        [vike_errors::ParamValue::text("the key is refused")],
    );
    let row = ArmingNotRunningViewWire {
        venue: "ibkr".into(),
        account: None,
        route_key: "ibkr".into(),
        tier: None,
        detail_error: Some(unservable.into()),
        block_word: Some(ArmingBlock::AdapterFailed),
        error: None,
    };
    let words = "the gatewayhub cannot serve this account's trade lease and retrying will not change that (a \
                 deploy version skew, or a key it refuses): the key is refused";
    assert_eq!(
        row.detail_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some(words),
        "the twin's words"
    );
    assert_eq!(row.say(vike_errors::HubKey::LOCAL), format!("adapter failed: {words}"));
    let none = ArmingNotRunningViewWire { detail_error: None, ..row.clone() };
    assert_eq!(none.say(vike_errors::HubKey::LOCAL), "adapter failed", "no twin: the badge alone");
    let unknown = vike_errors::ErrorCode::of(vike_errors::ErrorId(7), []);
    let newer_id = ArmingNotRunningViewWire { detail_error: Some(unknown.into()), ..row.clone() };
    assert_eq!(
        newer_id.detail_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some("error [#0000000000000007]"),
        "an unknown id, raw"
    );
    // The bytes: the id is FNV-1a 64 of `tradehub.adapter_start.lease_unservable`; no twin, no key.
    assert_eq!(
        serde_json::to_string(&row).expect("serialises"),
        r#"{"venue":"ibkr","route_key":"ibkr","block_word":"adapter_failed","detail_error":{"id":96953052154447300,"params":[{"text":"the key is refused"}]}}"#
    );
    assert_eq!(
        serde_json::to_string(&none).expect("serialises"),
        r#"{"venue":"ibkr","route_key":"ibkr","block_word":"adapter_failed"}"#
    );
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &row).expect("encodes");
        let now: ArmingNotRunningViewWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(now, row, "{codec:?}");
    }
}

/// **A NOT RUNNING row's block KEY is additive both ways**: a row no block stopped is byte-identical to an older
/// node's (no key), an older node's row decodes with none, and an older observer ignores the key it does not know.
#[test]
fn the_block_word_of_a_not_running_row_is_additive_both_ways() {
    let row = ArmingNotRunningViewWire {
        venue: "okx".into(),
        account: None,
        route_key: "okx".into(),
        tier: Some("demo".into()),
        block_word: Some(ArmingBlock::AccountInactive),
        detail_error: None,
        error: None,
    };
    let text = serde_json::to_string(&row).expect("serializes");
    assert!(text.contains("\"block_word\":\"account_inactive\""), "{text}");
    let back: ArmingNotRunningViewWire =
        serde_json::from_str(&text).expect("a new node's row decodes");
    assert_eq!(back, row);

    #[derive(serde::Deserialize)]
    struct Before {
        route_key: String,
    }
    let old: Before = serde_json::from_str(&text).expect("an older observer reads a newer row");
    assert_eq!(old.route_key, "okx");

    let unstated = ArmingNotRunningViewWire { block_word: None, ..row };
    let text = serde_json::to_string(&unstated).expect("serializes");
    assert!(!text.contains("block_word"), "no block, no key: {text}");
    let back: ArmingNotRunningViewWire =
        serde_json::from_str(&text).expect("an older node's row decodes");
    assert_eq!(back, unstated);
}

/// **A NOT RUNNING row's error is shown once, under its id** (decision 0112): a row without one writes no key and says
/// its block's badge; a row with the node's own sentence (`tradehub.not_running.*`) says it under its id, then what
/// lies behind it ([`ArmingNotRunningViewWire::detail_error`]), never the id inside the cause; the row round-trips in
/// every session form and the desktop's words are the same.
#[test]
fn a_not_running_error_is_shown_once_under_its_id() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    let of_word = |word: &str, text: &str| -> vike_errors::KeptError {
        let id = vike_errors_table::entry_of_word(word).expect("the table knows it").id;
        if text.is_empty() {
            vike_errors::ErrorCode::of(id, []).into()
        } else {
            vike_errors::ErrorCode::of(id, [vike_errors::ParamValue::text(text)]).into()
        }
    };
    let row = ArmingNotRunningViewWire {
        venue: "okx".into(),
        account: None,
        route_key: "okx".into(),
        tier: Some("demo".into()),
        block_word: Some(ArmingBlock::AccountInactive),
        detail_error: None,
        error: None,
    };
    assert_eq!(
        serde_json::to_string(&row).expect("serializes"),
        r#"{"venue":"okx","route_key":"okx","tier":"demo","block_word":"account_inactive"}"#,
        "no error: no key"
    );
    assert_eq!(
        row.say(vike_errors::HubKey::LOCAL),
        ArmingBlock::AccountInactive.as_str(),
        "no error: the badge"
    );

    let with_id = ArmingNotRunningViewWire {
        block_word: None,
        error: Some(of_word("tradehub.not_running.restart_required", "")),
        detail_error: Some(of_word(
            "tradehub.adapter_start.request_failed",
            "the venue did not answer",
        )),
        ..row
    };
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &with_id).expect("encodes");
        let now: ArmingNotRunningViewWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(now, with_id, "{codec:?}");
    }
    assert_eq!(
        with_id.say(vike_errors::HubKey::LOCAL),
        "error [tradehub.not_running.restart_required]: restart required to start: the venue did not answer"
    );
    assert_eq!(
        crate::observe_decode::map_not_running(vike_errors::HubKey::LOCAL, &with_id).reason,
        with_id.say(vike_errors::HubKey::LOCAL),
        "the desktop's words"
    );
}

/// **A NOT RUNNING row's words at the edges are the pre-6 row's** (the spec's §4.5): an FX-closed row (a block, the
/// login's words its plain sentence) and a row in the node's own sentence (no block, its id beside its words). The edge
/// document (`CoreSnapshotWire::put_words`) carries the `reason`, `block_word` and `refusal_id` a node before protocol 6
/// wrote, value for value and key for key; the one wording shows the id for the node's sentence alone, as before.
#[test]
fn a_not_running_rows_words_at_the_edges_are_the_pre_6_rows() {
    let of_word = |word: &str, params: &[vike_errors::ParamValue]| -> vike_errors::KeptError {
        let id = vike_errors_table::entry_of_word(word).expect("the table knows it").id;
        vike_errors::ErrorCode::new(id, params).expect("few params").into()
    };
    let login = "FX market closed: login at 2026-11-15T21:00:00Z";
    let fx = ArmingNotRunningViewWire {
        venue: "oanda".into(),
        account: None,
        route_key: "oanda".into(),
        tier: Some("demo".into()),
        block_word: Some(ArmingBlock::FxMarketClosed),
        detail_error: None,
        error: Some(of_word(
            "venues.order.fx_login_closed",
            &[vike_errors::ParamValue::text("2026-11-15T21:00:00Z")],
        )),
    };
    let restart = ArmingNotRunningViewWire {
        venue: "okx".into(),
        account: None,
        route_key: "okx".into(),
        tier: Some("live".into()),
        block_word: None,
        detail_error: None,
        error: Some(of_word("tradehub.not_running.restart_required", &[])),
    };
    let frame = CoreSnapshotWire {
        not_running: vec![fx.clone(), restart.clone()],
        ..CoreSnapshotWire::empty()
    };
    let mut doc = serde_json::to_value(&frame).expect("serializes");
    frame.put_words(vike_errors::HubKey::LOCAL, &mut doc, &table());
    // The two rows as a node before protocol 6 wrote them.
    let pre_6 = serde_json::json!([
        {"venue": "oanda", "route_key": "oanda", "tier": "demo", "reason": login, "block_word": "fx_market_closed"},
        {"venue": "okx", "route_key": "okx", "tier": "live", "reason": "restart required to start",
         "refusal_id": "tradehub.not_running.restart_required"},
    ]);
    let rows = doc["not_running"].as_array().expect("the rows");
    for (row, old) in rows.iter().zip(pre_6.as_array().expect("the rows")) {
        for (key, value) in old.as_object().expect("a row") {
            assert_eq!(&row[key], value, "{key}: {row}");
        }
        for key in ["reason", "refusal_id", "detail", "block_word"] {
            assert_eq!(row.get(key).is_some(), old.get(key).is_some(), "{key}: {row}");
        }
    }
    assert_eq!(fx.say(vike_errors::HubKey::LOCAL), login, "a block's words: no id");
    assert_eq!(
        restart.say(vike_errors::HubKey::LOCAL),
        "error [tradehub.not_running.restart_required]: restart required to start"
    );
    assert_eq!(
        crate::observe_decode::map_not_running(vike_errors::HubKey::LOCAL, &fx).reason,
        login,
        "the desktop's words"
    );
}

/// **The typed block crosses in the bytes the string did**: for EVERY `ArmingBlock`, the row writes exactly what a
/// row carrying `ArmingBlock::word` as a plain string wrote (the field's form before it was typed), byte for byte,
/// and reads back as that block. A word this build does not know reads as `AdapterFailed` and a value that is not a
/// word as not said: neither fails the frame.
#[test]
fn the_block_word_crosses_as_the_blocks_key_byte_for_byte() {
    #[derive(serde::Serialize)]
    struct AsString<'a> {
        venue: &'a str,
        route_key: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        block_word: Option<&'a str>,
    }
    let row = |block_word| ArmingNotRunningViewWire {
        venue: "okx".into(),
        account: None,
        route_key: "okx".into(),
        tier: None,
        block_word,
        detail_error: None,
        error: None,
    };
    for block in ArmingBlock::ALL {
        let text = serde_json::to_string(&row(Some(block))).expect("serializes");
        let as_string = AsString { venue: "okx", route_key: "okx", block_word: Some(block.word()) };
        assert_eq!(text, serde_json::to_string(&as_string).expect("serializes"), "{block:?}");
        let back: ArmingNotRunningViewWire = serde_json::from_str(&text).expect("decodes");
        assert_eq!(back.block_word, Some(block), "{text}");
    }
    assert_eq!(
        serde_json::to_string(&row(Some(ArmingBlock::NoCredentials))).expect("serializes"),
        r#"{"venue":"okx","route_key":"okx","block_word":"no_credentials"}"#,
    );

    let read = |block_word: &str| {
        let text = format!(r#"{{"venue":"okx","route_key":"okx","block_word":{block_word}}}"#);
        serde_json::from_str::<ArmingNotRunningViewWire>(&text)
            .expect("never fails the frame")
            .block_word
    };
    assert_eq!(
        read(r#""a_newer_block""#),
        Some(ArmingBlock::AdapterFailed),
        "unknown: a cause it cannot name"
    );
    assert_eq!(read("7"), None, "not a word: not said");
    assert_eq!(read("null"), None);
}

/// **`core_held_stops` is a READING of the node, additive both ways** (decision 0112 verdict 3): a frame with none
/// armed is byte-identical to an older node's (no key), a frame without the key decodes as an empty list, an older
/// observer ignores the key, a `false` flag and a zero count are never written, and every surface words a stop
/// through [`OrderEmulationStopViewWire::say`].
#[test]
fn core_held_stops_are_additive_and_old_and_new_observers_read_each_other() {
    let mut snap = full_snapshot();
    let value = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(
        value["core_held_stops"],
        serde_json::json!([{
            "arm_id": "s0a1", "venue": "polymarket", "symbol": "TOKEN", "account": "polymarket",
            "side": -1, "qty": 5.0, "trigger_price": 0.4, "held": true, "rearms": 1
        }])
    );
    let with = serde_json::to_string(&snap).expect("serializes");
    let back: CoreSnapshotWire = serde_json::from_str(&with).expect("a new node's frame decodes");
    assert_eq!(back.core_held_stops, snap.core_held_stops);

    // An older OBSERVER ignores the key (no `deny_unknown_fields` on the frame).
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
        venues: Vec<VenueBlockWire>,
    }
    let old: Before = serde_json::from_str(&with).expect("an older observer reads a newer frame");
    assert_eq!((old.sequence, old.venues.len()), (42, 1));

    // A plain stop writes neither flag, and an older node's frame (no key) reads as none armed.
    snap.core_held_stops[0].held = false;
    snap.core_held_stops[0].rearms = 0;
    let plain = serde_json::to_value(&snap).expect("serializes");
    let row = plain["core_held_stops"][0].as_object().expect("a row");
    assert!(!row.contains_key("held") && !row.contains_key("rearms"), "{row:?}");
    // The operator's own id beside the arm id is written only when the stop has one, and read back.
    assert!(!row.contains_key("order_client_id"), "{row:?}");
    snap.core_held_stops[0].order_client_id = Some(key("op1"));
    let tied = serde_json::to_string(&snap).expect("serializes");
    assert!(tied.contains("\"order_client_id\":\"op1\""), "{tied}");
    let back: CoreSnapshotWire = serde_json::from_str(&tied).expect("decodes");
    assert_eq!(back.core_held_stops[0].order_client_id, Some(key("op1")));
    snap.core_held_stops.clear();
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("core_held_stops"), "an empty list is not written: {without}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&without).expect("an older node's frame decodes");
    assert!(back.core_held_stops.is_empty());
}

/// A working emulated order: a chase with a live child, part filled.
fn emulated_chase() -> OrderEmulationViewWire {
    OrderEmulationViewWire {
        id: key("c-77"),
        venue: "bybit".into(),
        account: label("ALT"),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        kind: "chase".into(),
        reduce_only: false,
        trigger: None,
        price: None,
        trail: None,
        peg: Some(OrderPegViewWire { anchor: "mid".into(), offset: 0.5 }),
        display_quantity: None,
        filled: 0.4,
        average_price: 60_010.0,
        child: Some(key("c-77-3")),
        waiting_says: None,
        rearms: 0,
        held: false,
        order_client_id: None,
        mount: None,
    }
}

/// Only a reduce-only TRIGGER row is a core-held stop: a working row (no trigger) and a trigger row that may open
/// are not, and a labelled account reads as its route key.
#[test]
fn only_a_reduce_only_trigger_row_is_a_core_held_stop() {
    assert_eq!(emulated_chase().as_core_held_stop(), None, "a working row");
    let stop = OrderEmulationViewWire {
        kind: "stop".into(),
        trigger: Some(95.0),
        child: None,
        ..emulated_chase()
    };
    assert_eq!(stop.as_core_held_stop(), None, "a trigger row that may open");
    // HELD is the core's own word, never read off the waiting words, which may grow.
    let waits = OrderEmulationViewWire { reduce_only: true, ..stop.clone() };
    assert!(!waits.as_core_held_stop().expect("a stop").held, "a waiting word is not the hold");
    let marked = OrderEmulationViewWire { reduce_only: true, held: true, ..stop.clone() };
    assert!(marked.as_core_held_stop().expect("a stop").held, "the core's word is");
    let held = OrderEmulationViewWire { reduce_only: true, ..stop.clone() }
        .as_core_held_stop()
        .expect("a stop");
    assert_eq!((held.account.word().as_str(), held.held, held.rearms), ("bybit#ALT", false, 0));
    // The operator's own id the stop was armed under is carried to the listed stop, and worded beside the arm id.
    let named =
        OrderEmulationViewWire { reduce_only: true, order_client_id: Some(key("opstop1")), ..stop }
            .as_core_held_stop()
            .expect("a stop");
    assert_eq!(named.order_client_id, Some(key("opstop1")));
    let said = named.say(&table());
    assert!(said.starts_with("c-77 (order client id opstop1) BUY"), "{said}");
    assert!(!held.say(&table()).contains("order client id"), "{}", held.say(&table()));
}

/// The emulated list is a READING (decision 0112): a row writes only the terms its kind states, an empty list
/// writes no key (an older node's frame reads as none), and an older observer ignores the key.
#[test]
fn emulated_orders_are_additive_and_old_and_new_observers_read_each_other() {
    let mut snap = full_snapshot();
    let value = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(
        value["emulated_orders"],
        serde_json::json!([{
            "id": "c-77", "venue": "bybit", "account": "ALT", "symbol": "BTCUSDT", "side": 1, "qty": 1.0,
            "kind": "chase", "peg": {"anchor": "mid", "offset": 0.5}, "filled": 0.4, "average_price": 60_010.0,
            "child": "c-77-3"
        }])
    );
    let with = serde_json::to_string(&snap).expect("serializes");
    let back: CoreSnapshotWire = serde_json::from_str(&with).expect("a new node's frame decodes");
    assert_eq!(back.emulated_orders, snap.emulated_orders);
    // The peg is a READING in its LENIENT view (the observe typed-wire spec's §4.3): a member a newer node adds inside
    // it is ignored and the peg is still read; an older observer, whose strict `OrderPegWire` refuses the member, reads
    // it as not said (`or_not_said`). Neither fails the frame.
    let peg = r#""peg":{"anchor":"mid","offset":0.5}"#;
    assert!(with.contains(peg), "{with}");
    let newer = with.replace(peg, r#""peg":{"anchor":"mid","offset":0.5,"a_later_member":1}"#);
    let read: CoreSnapshotWire = serde_json::from_str(&newer).expect("the frame still decodes");
    assert_eq!(
        read.emulated_orders[0].peg, snap.emulated_orders[0].peg,
        "the lenient view reads it"
    );
    #[derive(serde::Deserialize)]
    struct BeforeRow {
        #[serde(default, deserialize_with = "or_not_said")]
        peg: Option<OrderPegWire>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeRows {
        emulated_orders: Vec<BeforeRow>,
    }
    let old: BeforeRows = serde_json::from_str(&newer).expect("an older observer's frame decodes");
    assert!(old.emulated_orders[0].peg.is_none(), "an older observer's strict peg is not said");
    assert_eq!(read.emulated_orders[0].child, Some(key("c-77-3")), "the rest of the row reads");

    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
    }
    let old: Before = serde_json::from_str(&with).expect("an older observer reads a newer frame");
    assert_eq!(old.sequence, 42);

    // A trigger kind: the default account, a reduce-only stop with its trigger, nothing filled.
    snap.emulated_orders = vec![OrderEmulationViewWire {
        id: key("s0a1"),
        account: None,
        kind: "stop".into(),
        reduce_only: true,
        trigger: Some(95.0),
        peg: None,
        filled: 0.0,
        average_price: 0.0,
        child: None,
        waiting_says: None,
        held: true,
        ..emulated_chase()
    }];
    let row = serde_json::to_value(&snap).expect("serializes")["emulated_orders"][0].clone();
    let keys: Vec<&str> = row.as_object().expect("a row").keys().map(String::as_str).collect();
    for absent in ["account", "price", "trail", "peg", "display_quantity", "child", "rearms"] {
        assert!(!keys.contains(&absent), "{absent} in {row}");
    }
    assert_eq!((row["reduce_only"].as_bool(), row["trigger"].as_f64()), (Some(true), Some(95.0)));
    // ...and that row IS the core-held stop the operator surfaces list, once: held as the core states it.
    snap.emulated_orders[0].rearms = 2;
    assert_eq!(
        snap.core_held_stops_listed(),
        vec![OrderEmulationStopViewWire {
            arm_id: key("s0a1"),
            venue: "bybit".into(),
            symbol: "BTCUSDT".into(),
            account: "bybit".into(),
            side: 1,
            qty: 1.0,
            trigger_price: 95.0,
            held: true,
            rearms: 2,
            order_client_id: None,
        }]
    );
    let back: CoreSnapshotWire =
        serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
    assert_eq!(back.emulated_orders[0].rearms, 2, "a re-armed row says so on the wire");

    snap.emulated_orders.clear();
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("emulated_orders"), "an empty list is not written: {without}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&without).expect("an older node's frame decodes");
    assert!(back.emulated_orders.is_empty());
}

#[test]
fn a_core_held_stop_is_worded_with_its_id_side_trigger_account_and_what_marks_it_out() {
    let stop = OrderEmulationStopViewWire {
        arm_id: key("s0a1"),
        venue: "ig".into(),
        symbol: "CS.D.EURUSD.CFD.IP".into(),
        account: "ig#ALT".into(),
        side: -1,
        qty: 2.0,
        trigger_price: 1.05,
        held: false,
        rearms: 0,
        order_client_id: None,
    };
    let said = stop.say(&table());
    for part in ["s0a1", "SELL 2", "CS.D.EURUSD.CFD.IP", "crosses 1.05", "ig#ALT"] {
        assert!(said.contains(part), "{part:?} missing from {said}");
    }
    assert!(!said.contains("HELD") && !said.contains("re-armed"), "{said}");
    let marked =
        OrderEmulationStopViewWire { held: true, rearms: 2, side: 1, ..stop }.say(&table());
    assert!(
        marked.contains("BUY 2") && marked.contains("HELD") && marked.contains("re-armed 2"),
        "{marked}"
    );
}

/// Every operator surface words an outage through [`VenueLinkDownWire::say`]: the reason, what failed, what to expect.
#[test]
fn a_venue_path_outage_says_the_reason_the_failures_and_what_to_expect() {
    let down = VenueLinkDownWire {
        route_key: "dukascopy".into(),
        failed_restarts: 2,
        retry_in_ms: 20_000,
        no_adapter: false,
        why_says: Some(link_said("JForex session disconnected")),
        effect_says: None,
    };
    let own_words =
        VenueLinkDownWire { effect_says: Some(link_said("orders still go out")), ..down.clone() };
    assert!(
        own_words.say(vike_errors::HubKey::LOCAL).ends_with("; orders still go out"),
        "{}",
        own_words.say(vike_errors::HubKey::LOCAL)
    );
    assert!(
        !own_words.say(vike_errors::HubKey::LOCAL).contains("refused"),
        "a stream's loss refuses no order"
    );
    let said = down.say(vike_errors::HubKey::LOCAL);
    for part in [
        "the venue path is DOWN: JForex session disconnected",
        "2 failure(s) so far",
        "the next try in about 20 s",
        "orders are refused until its bridge has it back",
    ] {
        assert!(said.contains(part), "{part:?} missing from {said}");
    }
    let nameless = VenueLinkDownWire { why_says: None, retry_in_ms: 1, ..down };
    assert!(
        nameless.say(vike_errors::HubKey::LOCAL).contains("no reason given")
            && nameless.say(vike_errors::HubKey::LOCAL).contains("about 1 s")
    );
}

/// The node's own link note carrying `words` as its `Text` param (`vike_tradehub::link_notes::NoteTradehubLink::Said`):
/// what a link row's phrase crosses as when the bridge gave words and no catalog id.
fn link_said(words: &str) -> vike_errors::KeptError {
    link_twin("tradehub.link.said", &[vike_errors::ParamValue::text(words)])
}

/// A link phrase's twin by its catalog id word (the generated table's number for it) and its params.
fn link_twin(word: &str, params: &[vike_errors::ParamValue]) -> vike_errors::KeptError {
    let id = vike_errors_table::entry_of_word(word)
        .unwrap_or_else(|| panic!("{word} is in the table"))
        .id;
    vike_errors::KeptError::from(vike_errors::ErrorCode::new(id, params).expect("few params"))
}

/// **The three link rows carry their phrases as typed twins only, and a reader renders from them** (decision 0319;
/// the observe spec's §3 rows L, T and D; protocol 6 dropped the words beside them): each row is pinned here byte for
/// byte; `why_words`, `effect_words` and `say` render the twin; a row without one says nothing (the effect: the one
/// default sentence), and a twin this build cannot read is not said and does not fail the row.
#[test]
fn the_link_rows_carry_typed_twins_and_readers_render_from_them() {
    use vike_errors::ParamValue;
    let why = link_twin("bridge.link.stream.silent", &[ParamValue::Uint(30)]);
    let effect = link_twin("bridge.link.stream.reopening", &[]);
    let path = VenueLinkDownWire {
        route_key: "binance".into(),
        failed_restarts: 1,
        retry_in_ms: 1_000,
        no_adapter: false,
        why_says: Some(why.clone()),
        effect_says: Some(effect.clone()),
    };
    let (why_id, effect_id) = (why.code().id.0, effect.code().id.0);
    assert_eq!(
        serde_json::to_string(&path).unwrap(),
        format!(
            r#"{{"route_key":"binance","failed_restarts":1,"retry_in_ms":1000,"why_says":{{"id":{why_id},"params":[{{"uint":30}}]}},"effect_says":{{"id":{effect_id}}}}}"#
        ),
        "the twins, and no words"
    );
    let reopening = "orders still go out on their own path; fills and venue-side cancels arrive when the stream \
                     reopens, which the bridge keeps trying by itself, and what the gap holds is read back";
    assert_eq!(path.why_words(vike_errors::HubKey::LOCAL), "no frame from the venue for 30 s");
    assert_eq!(path.effect_words(vike_errors::HubKey::LOCAL), reopening, "the twin's words");
    assert_eq!(
        path.say(vike_errors::HubKey::LOCAL),
        format!(
            "the venue path is DOWN: no frame from the venue for 30 s (1 failure(s) so far, the next try in about \
             1 s); {reopening}"
        )
    );
    let bare = VenueLinkDownWire { why_says: None, effect_says: None, ..path.clone() };
    assert_eq!(
        (bare.why_words(vike_errors::HubKey::LOCAL), bare.effect_words(vike_errors::HubKey::LOCAL)),
        (String::new(), "orders are refused until its bridge has it back".to_string()),
        "no twin: nothing said, and the default effect"
    );
    let unreadable: VenueLinkDownWire = serde_json::from_str(
        r#"{"route_key":"x","why_says":{"id":"a newer kind"},"effect_says":7}"#,
    )
    .expect("an unreadable twin does not fail the row");
    assert_eq!(unreadable.why_words(vike_errors::HubKey::LOCAL), "");
    assert_eq!((unreadable.why_says, unreadable.effect_says), (None, None));

    let lost = link_said("connection reset");
    let trade = TradeLinkDownWire {
        route_key: "bybit".into(),
        down_ms: 1,
        closed: false,
        why_says: Some(lost.clone()),
    };
    let lost_id = lost.code().id.0;
    assert_eq!(
        serde_json::to_string(&trade).unwrap(),
        format!(
            r#"{{"route_key":"bybit","down_ms":1,"why_says":{{"id":{lost_id},"params":[{{"text":"connection reset"}}]}}}}"#
        )
    );
    assert_eq!(trade.why_words(vike_errors::HubKey::LOCAL), "connection reset");
    let dial = link_twin("tradehub.price_link.lost", &[ParamValue::text("connection refused")]);
    let price =
        PriceLinkDownWire { venue: "okx".into(), down_ms: 2, of: 3, why_says: Some(dial.clone()) };
    let dial_id = dial.code().id.0;
    assert_eq!(
        serde_json::to_string(&price).unwrap(),
        format!(
            r#"{{"venue":"okx","down_ms":2,"of":3,"why_says":{{"id":{dial_id},"params":[{{"text":"connection refused"}}]}}}}"#
        )
    );
    assert_eq!(price.why_words(vike_errors::HubKey::LOCAL), "connection refused");
    let frame = CoreSnapshotWire {
        venue_link_down: vec![path],
        trade_link_down: vec![trade],
        price_link_down: vec![price],
        ..full_snapshot()
    };
    let back: CoreSnapshotWire = serde_json::from_str(&serde_json::to_string(&frame).unwrap())
        .expect("the frame reads back");
    assert_eq!(
        (back.venue_link_down, back.trade_link_down, back.price_link_down),
        (frame.venue_link_down, frame.trade_link_down, frame.price_link_down),
        "the twins read back whole"
    );
}

/// **The outage promises no try the bridge did not state**: a lane that has ended states failures and no wait (OANDA's
/// give-up), a cTrader session being opened states neither. A wait with no failure yet is a real number, and a Dukascopy
/// frame reads byte for byte as it always did. Reddens on "the next try in about 0 s" coming back, on the count going
/// with the clause when it has something to say, and on any change to the frame with numbers.
#[test]
fn a_venue_path_outage_promises_no_try_nobody_stated() {
    let frame = |failed_restarts, retry_in_ms, effect: &str| VenueLinkDownWire {
        route_key: "x".into(),
        failed_restarts,
        retry_in_ms,
        no_adapter: false,
        why_says: Some(link_said("why")),
        effect_says: (!effect.is_empty()).then(|| link_said(effect)),
    };
    let eff = "orders still go out";
    let cases = [
        (
            frame(4, 0, eff),
            "the venue path is DOWN: why (4 failure(s) so far); orders still go out",
        ),
        (frame(0, 0, eff), "the venue path is DOWN: why; orders still go out"),
        (
            frame(0, 5_000, ""),
            "the venue path is DOWN: why (0 failure(s) so far, the next try in about 5 s); \
             orders are refused until its bridge has it back",
        ),
        (
            frame(2, 20_000, ""),
            "the venue path is DOWN: why (2 failure(s) so far, the next try in about 20 s); \
             orders are refused until its bridge has it back",
        ),
    ];
    for (down, said) in cases {
        assert_eq!(down.say(vike_errors::HubKey::LOCAL), said);
    }
}

/// Every operator surface words the hold through [`BalanceWithheldWire::line`]: the account, the exact reason words the
/// node's gate states, and what the hold means for the account's equity.
#[test]
fn a_held_balance_line_names_the_account_the_reason_and_the_consequence() {
    let assumed = vike_errors::ErrorCode::of(
        vike_errors_table::entry_of_word("tradehub.balance_hold.assumed_usd")
            .expect("the table knows it")
            .id,
        [],
    );
    let held = BalanceWithheldWire { route_key: "oanda#ALT".into(), says: Some(assumed.into()) };
    let line = held.line(vike_errors::HubKey::LOCAL);
    assert!(line.starts_with("oanda#ALT: balance held: assumed USD"), "{line}");
    assert!(line.contains("not adopted") && line.contains("seed + PnL"), "{line}");
    assert_eq!(
        held.line(vike_errors::HubKey::LOCAL),
        format!("oanda#ALT: {}", held.say(vike_errors::HubKey::LOCAL))
    );
    assert_eq!(
        held.say(vike_errors::HubKey::LOCAL),
        format!("balance held: assumed USD - {BALANCE_HELD_MEANING}")
    );
}

/// **A held balance's reason is said from its twin, and only from it** ([`BalanceWithheldWire::reason_words`]; protocol
/// 6 dropped the text beside it): the twin's words (`vike_errors_table::words_of`); a hold the catalog cannot say crosses
/// as the node's `tradehub.balance_hold.said`, the gate's words its one param; an id this build's table does not know
/// reads `note #<id>`. The twin is the key `says`, `{"id", "params"}`, and the row round-trips whole.
#[test]
fn a_held_balances_reason_is_said_from_its_twin() {
    let of_word = |word: &str, text: &str| -> vike_errors::KeptError {
        let id = vike_errors_table::entry_of_word(word).expect("the table knows it").id;
        vike_errors::ErrorCode::of(id, [vike_errors::ParamValue::text(text)]).into()
    };
    let held = BalanceWithheldWire {
        route_key: "oanda".into(),
        says: Some(of_word("tradehub.balance_hold.stated_not_anchored", "EUR")),
    };
    assert_eq!(
        held.reason_words(vike_errors::HubKey::LOCAL),
        "stated EUR not anchored",
        "the twin's words"
    );
    assert_eq!(
        held.line(vike_errors::HubKey::LOCAL),
        format!("oanda: balance held: stated EUR not anchored - {BALANCE_HELD_MEANING}")
    );
    // A hold the catalog cannot say (a currency word past the longest an `Asset` holds): the gate's words alone.
    let unheld = format!("stated {} not anchored", "Q".repeat(257));
    let words_alone = BalanceWithheldWire {
        says: Some(of_word("tradehub.balance_hold.said", &unheld)),
        ..held.clone()
    };
    assert_eq!(
        words_alone.reason_words(vike_errors::HubKey::LOCAL),
        unheld,
        "the gate's words, under the node's note"
    );
    assert_eq!(
        words_alone.line(vike_errors::HubKey::LOCAL),
        format!("oanda: balance held: {unheld} - {BALANCE_HELD_MEANING}")
    );
    let unknown = vike_errors::ErrorCode::of(vike_errors::ErrorId(7), []);
    let newer_id = BalanceWithheldWire { says: Some(unknown.into()), ..held.clone() };
    assert_eq!(
        newer_id.reason_words(vike_errors::HubKey::LOCAL),
        "error [#0000000000000007]",
        "an unknown id, raw"
    );

    let value = serde_json::to_value(&held).expect("serializes");
    assert_eq!(value["says"]["params"], serde_json::json!([{ "text": "EUR" }]), "{value}");
    assert!(value.get("reason").is_none(), "no words beside the twin: {value}");
    let back: BalanceWithheldWire = serde_json::from_value(value).expect("the row decodes");
    assert_eq!(back, held);
}

/// An order from a node that predates `OrderViewWire::account` decodes as "named no account".
#[test]
fn an_order_without_an_account_key_still_decodes() {
    let json = r#"{"order_client_id":"c-1","venue":"binance","symbol":"BTCUSDT","side":1,
        "qty":0.5,"order_type":"limit","price":59000.0,"trigger_price":null,"status":"Accepted",
        "venue_order_id":null,"filled_qty":0.0,"average_fill_price":0.0}"#;
    let o: OrderViewWire = serde_json::from_str(json).expect("an older node's order decodes");
    assert_eq!(o.account, None);
}

/// A default-account order puts no `account` key on the wire; a labelled one carries its label.
#[test]
fn an_order_names_its_account_only_when_it_has_one() {
    let mut o = full_snapshot().orders.remove(0);
    o.account = None;
    let json = serde_json::to_string(&o).expect("serializes");
    assert!(!json.contains("\"account\""), "{json}");
    o.account = label("SUB");
    let json = serde_json::to_string(&o).expect("serializes");
    assert!(json.contains("\"account\":\"SUB\""), "{json}");
    let back: OrderViewWire = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, o);
}

/// ⚠ **A bracket frame carrying a key this build does not know does not decode**
/// (`deny_unknown_fields`): never a decode that drops the key and puts the bracket on the default
/// book. This is what keeps `account` safe against a node from BEFORE the field, which sees exactly
/// this shape (an unknown key) when a new client names an account without the capability check.
#[test]
fn a_bracket_frame_with_an_unknown_key_does_not_decode() {
    let js = r#"{"Bracket":{"venue":"binance","symbol":"BTCUSDT","side":1,"qty":1.0,
                 "entry_price":null,"stop_loss":95.0,"take_profit":110.0,"leverage":3}}"#;
    assert!(
        serde_json::from_str::<CommandWire>(js).is_err(),
        "an unknown key on a bracket is an error, never silently dropped"
    );
    // POSITIVE CONTROL: the same frame minus the key decodes (explicit `null` = MARKET entry).
    let js = r#"{"Bracket":{"venue":"binance","symbol":"BTCUSDT","side":1,"qty":1.0,
                 "entry_price":null,"stop_loss":95.0,"take_profit":110.0}}"#;
    match serde_json::from_str::<CommandWire>(js).expect("the account-less frame decodes") {
        CommandWire::Bracket(b) => assert_eq!(b.entry_price, None, "an explicit null is market"),
        other => panic!("expected a Bracket, got {other:?}"),
    }
}

/// **A bracket names its account on the wire, and an OLD peer's frame still parses.** The key is
/// written only when set (so an account-less bracket is byte-identical to the pre-field frame and a
/// node from before the field still decodes it), a frame without the key reads `None`, and a named
/// one round-trips whatever the spelling (`DEFAULT` included, which is a name, not an absence).
#[test]
fn a_bracket_names_its_account_only_when_it_has_one() {
    let spec = |account: Option<&str>| OrderBracketWire {
        order_client_id: None,
        venue: "binance".into(),
        symbol: "BTCUSDT.P".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: account.map(str::to_string),
    };
    // Without: no key, and the old frame (written by a pre-field client) reads back as `None`.
    let bare = serde_json::to_string(&CommandWire::Bracket(spec(None))).expect("serializes");
    assert!(!bare.contains("account"), "an account-less bracket writes no key: {bare}");
    let old = r#"{"Bracket":{"venue":"binance","symbol":"BTCUSDT.P","side":1,"qty":1.0,
                  "entry_price":100.0,"stop_loss":95.0,"take_profit":110.0}}"#;
    assert_eq!(
        serde_json::from_str::<CommandWire>(old).expect("an old-peer frame decodes"),
        CommandWire::Bracket(spec(None)),
        "…as the account-less bracket"
    );
    // With: the key is written and survives the round trip, `DEFAULT` and a label alike.
    for named in ["PERP", "DEFAULT"] {
        let sent = CommandWire::Bracket(spec(Some(named)));
        let json = serde_json::to_string(&sent).expect("serializes");
        assert!(json.contains(&format!("\"account\":\"{named}\"")), "{json}");
        assert_eq!(serde_json::from_str::<CommandWire>(&json).expect("decodes"), sent);
    }
}

/// ⚠ **DECLARED, pinned: a NON-FINITE entry price round-trips to a MARKET entry** (`serde_json`
/// writes NaN/inf as `null`); the guard is the SENDER's (`OrderBracketWire::entry_price`'s doc).
#[test]
fn a_non_finite_entry_price_round_trips_to_a_market_entry() {
    for px in [f64::NAN, f64::INFINITY] {
        let sent = CommandWire::Bracket(OrderBracketWire {
            order_client_id: None,
            venue: "binance".into(),
            symbol: "BTCUSDT.P".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(px),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
        });
        let bytes = serde_json::to_vec(&sent).expect("serializes");
        match serde_json::from_slice::<CommandWire>(&bytes).expect("decodes") {
            CommandWire::Bracket(b) => assert_eq!(b.entry_price, None, "{px} arrives as market"),
            other => panic!("expected a Bracket, got {other:?}"),
        }
    }
}

/// ⚠ **The `entry_price` KEY is required; only its value may be `null`**: a forgotten key must not
/// turn a meant limit into a MARKET entry (`vike_model::build_bracket` reads `is_some()`).
#[test]
fn a_bracket_body_without_an_entry_price_key_does_not_decode() {
    let js = r#"{"Bracket":{"venue":"binance","symbol":"BTCUSDT","side":1,"qty":1.0,
                 "stop_loss":95.0,"take_profit":110.0}}"#;
    assert!(
        serde_json::from_str::<CommandWire>(js).is_err(),
        "a missing entry_price key must not decode as a market entry"
    );
}

/// The venue is REQUIRED, as on a `Submit`: the node routes by it and nothing else.
#[test]
fn a_bracket_body_without_a_venue_key_does_not_decode() {
    let js = r#"{"Bracket":{"symbol":"BTCUSDT","side":1,"qty":1.0,
                 "entry_price":null,"stop_loss":95.0,"take_profit":110.0}}"#;
    assert!(serde_json::from_str::<CommandWire>(js).is_err());
}

/// A MARKET entry is written as an explicit `"entry_price": null`, never a missing key.
#[test]
fn a_market_entry_bracket_writes_its_entry_price_as_null() {
    let v = serde_json::to_value(CommandWire::Bracket(OrderBracketWire {
        order_client_id: None,
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
    }))
    .unwrap();
    let body = v["Bracket"].as_object().expect("an externally tagged object");
    assert_eq!(body.get("entry_price"), Some(&serde_json::Value::Null), "{v}");
    assert!(!body.contains_key("account"), "a bracket carries no account: {v}");
}

/// `mount_id` is additive on both shapes: an OLD client's `UpdateParams` decodes as unaddressed and
/// re-encodes byte-identically, and an OLD node's status row decodes with an empty id.
#[test]
fn mount_id_is_additive_on_the_update_and_on_the_status_row() {
    let old_frame = serde_json::json!({ "UpdateParams": {
        "venue": "binance", "symbol": "BTCUSDT", "interval": "1m",
        "params": { "SpreadMaker": { "qty": 1.0 } }
    } });
    let decoded: CommandWire = serde_json::from_value(old_frame.clone()).unwrap();
    let CommandWire::UpdateParams { mount_id, .. } = &decoded else {
        panic!("decodes as UpdateParams");
    };
    assert_eq!(*mount_id, None, "a key-less frame is the unaddressed shape");
    assert_eq!(
        serde_json::to_value(&decoded).unwrap(),
        old_frame,
        "…and re-encodes to the same bytes"
    );

    let addressed = CommandWire::UpdateParams {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        mount_id: Some("maker_b".into()),
        params: serde_json::json!({}),
    };
    let wire = serde_json::to_value(&addressed).unwrap();
    assert_eq!(wire["UpdateParams"]["mount_id"], "maker_b");
    assert_eq!(serde_json::from_value::<CommandWire>(wire).unwrap(), addressed);

    let old_row = serde_json::json!({
        "strategy": "spread_maker", "params": "qty=1", "live": false,
        "venue": "binance", "symbol": "BTCUSDT", "interval": "1m"
    });
    let row: MountViewWire = serde_json::from_value(old_row).unwrap();
    assert_eq!(row.mount_id, None, "a row from a node before the capability reads no id");
}

/// The wire's `order_type` stays a STRING, carried verbatim both ways: the node, not this mirror,
/// judges the word (`vike_tradehub`'s `lower_command` reads it through `vike_model::OrderType`'s
/// input door and refuses an unknown one, naming the accepted words). So every frame a client
/// ever sent — any casing, any word — still decodes, and re-encodes to the very same bytes.
#[test]
fn wire_order_request_carries_order_type_verbatim_and_byte_identically() {
    for word in ["market", "limit", "LIMIT", "stop_market", ""] {
        let js = format!(
            r#"{{"order_client_id":"c-1","venue":"sim","symbol":"BTCUSDT","side":1,"qty":1.0,"order_type":"{word}","price":2.0,"trigger_price":null,"reduce_only":false}}"#
        );
        let req: OrderRequestWire = serde_json::from_str(&js).unwrap();
        assert_eq!(req.order_type, word);
        assert_eq!(serde_json::to_string(&req).unwrap(), js, "{word:?}: bytes unchanged");
    }
}

/// The two credential verbs of decision 0144's wire half: the retire carries the typed confirm the
/// node refuses without (equal to the key), the presence read carries none, and neither prints
/// anything but key NAMES in a `Debug`.
#[test]
fn the_retire_and_presence_verbs_state_their_ceremony_and_print_names_only() {
    let retire = AccountVerbWire::RetireCredential { key: "SOME_KEY".into() };
    assert_eq!(retire.word(), "retire-credential");
    assert_eq!(retire.required_confirm().as_deref(), Some("SOME_KEY"));
    let held = AccountVerbWire::HeldCredentials { names: vec!["A".into(), "B".into()] };
    assert_eq!(held.word(), "held-credentials");
    assert_eq!(held.required_confirm(), None, "a read owes no ceremony");

    let req = AccountRequestWire { verb: retire, confirm: Some("SOME_KEY".into()) };
    assert_eq!(
        format!("{req:?}"),
        "AccountRequestWire(retire-credential key=SOME_KEY confirm=typed)"
    );
    let req = AccountRequestWire { verb: held, confirm: None };
    assert_eq!(format!("{req:?}"), "AccountRequestWire(held-credentials names=A,B confirm=absent)");
}

/// Both new verbs survive the wire's round trip, in every session form, and a frame WITHOUT the `confirm` key still
/// decodes (`#[serde(default)]`), so the presence read needs no field.
#[test]
fn the_retire_and_presence_requests_round_trip() {
    for req in [
        AccountRequestWire {
            verb: AccountVerbWire::RetireCredential { key: "SOME_KEY".into() },
            confirm: Some("SOME_KEY".into()),
        },
        AccountRequestWire {
            verb: AccountVerbWire::HeldCredentials { names: vec!["A".into()] },
            confirm: None,
        },
    ] {
        assert_round_trips_in_every_form(&req);
    }
    let bare: AccountRequestWire =
        serde_json::from_str(r#"{"verb":{"HeldCredentials":{"names":["A"]}}}"#).unwrap();
    assert_eq!(bare.confirm, None);
}

/// An older node's refused order, its words and id beside it (`reason`, `refusal_id`: keys this build no longer has),
/// decodes with the keys ignored (`OrderViewWire` has no `deny_unknown_fields`), and this build writes neither key.
#[test]
fn an_older_nodes_refusal_words_are_ignored_on_the_wire() {
    let old = r#"{"order_client_id":"c-1","venue":"binance","symbol":"BTCUSDT","side":1,
        "qty":0.5,"order_type":"limit","price":59000.0,"trigger_price":null,"status":"REJECTED",
        "venue_order_id":null,"filled_qty":0.0,"average_fill_price":0.0,"reason":"too small",
        "refusal_id":"order.venue.rejected"}"#;
    let o: OrderViewWire = serde_json::from_str(old).expect("an older node's order decodes");
    assert_eq!((o.order_client_id, &o.error), (key("c-1"), &None));
    let json = serde_json::to_string(&o).expect("serializes");
    assert!(!json.contains("reason") && !json.contains("refusal_id"), "{json}");
}

/// `OrderViewWire::age_ms` is ADDITIVE the same way: an order from a node that predates it decodes
/// as "no age" (never `0`: that would call every order new), an order with none puts no key on the
/// wire, and a reading round-trips, a zero included (an order the node saw a moment ago).
#[test]
fn an_order_age_is_additive_on_the_wire() {
    let old = r#"{"order_client_id":"c-1","venue":"binance","symbol":"BTCUSDT","side":1,
        "qty":0.5,"order_type":"limit","price":59000.0,"trigger_price":null,"status":"ACCEPTED",
        "venue_order_id":null,"filled_qty":0.0,"average_fill_price":0.0}"#;
    let o: OrderViewWire = serde_json::from_str(old).expect("an older node's order decodes");
    assert_eq!(o.age_ms, None);

    let mut o = full_snapshot().orders.remove(0);
    assert_eq!(o.age_ms, Some(61_000), "precondition: the fixture carries an age");
    o.age_ms = None;
    let json = serde_json::to_string(&o).expect("serializes");
    assert!(!json.contains("age_ms"), "{json}");

    for age in [0, 61_000, u64::MAX] {
        o.age_ms = Some(age);
        let json = serde_json::to_string(&o).expect("serializes");
        assert!(json.contains(&format!("\"age_ms\":{age}")), "{json}");
        let back: OrderViewWire = serde_json::from_str(&json).expect("decodes");
        assert_eq!(back, o);
    }
}

/// The node's own readings of itself ride the FRAME and are ADDITIVE (decision 0112 verdict 3: a
/// pure addition to a reply needs no feature string). The pair is tri-state on purpose: a node that
/// predates them decodes as "not said" - never `0` ms of uptime and never "no sentinel" - and a node
/// that says nothing writes no key, so its frame is byte-identical to an older node's.
#[test]
fn the_uptime_and_the_halt_sentinel_are_additive_and_unsaid_is_neither_zero_nor_false() {
    let mut snap = full_snapshot();
    let said = (snap.uptime_ms, snap.halt_sentinel);
    assert_eq!(said, (Some(86_400_000), Some(true)), "precondition: the fixture carries both");
    let json = serde_json::to_string(&snap).expect("serializes");
    assert!(json.contains("\"uptime_ms\":86400000"), "{json}");
    assert!(json.contains("\"halt_sentinel\":true"), "{json}");
    let back: CoreSnapshotWire = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, snap);

    // `Some(false)` is a reading too, and it is WRITTEN: it is the node saying the switch is clear.
    snap.halt_sentinel = Some(false);
    let json = serde_json::to_string(&snap).expect("serializes");
    assert!(json.contains("\"halt_sentinel\":false"), "{json}");

    // A node with nothing to say writes neither key, and a frame without them decodes as unsaid.
    snap.uptime_ms = None;
    snap.halt_sentinel = None;
    let json = serde_json::to_string(&snap).expect("serializes");
    assert!(!json.contains("uptime_ms") && !json.contains("halt_sentinel"), "{json}");
    let back: CoreSnapshotWire =
        serde_json::from_str(&json).expect("an older node's frame decodes");
    assert_eq!((back.uptime_ms, back.halt_sentinel), (None, None));
}

/// Decision 0170: the engine's non-default contract values ride the venue block as text and a
/// number, round-trip unchanged, are ABSENT from the frame when empty, and a block from a node that
/// predates the field decodes with none (the default for every symbol).
#[test]
fn contract_values_round_trip_and_an_older_block_decodes_without_them() {
    let mut v = full_snapshot().venues.remove(0);
    let empty = serde_json::to_string(&v).expect("serializes");
    assert!(!empty.contains("contract_values"), "an empty grid writes no key: {empty}");
    v.contract_values = vec![ContractValueWire {
        symbol: "BTC-PERPETUAL".into(),
        kind: "inverse".into(),
        per_unit: 1.0,
    }];
    let json = serde_json::to_string(&v).expect("serializes");
    assert!(
        json.contains(
            r#""contract_values":[{"symbol":"BTC-PERPETUAL","kind":"inverse","per_unit":1.0}]"#
        ),
        "{json}"
    );
    let back: VenueBlockWire = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, v);

    let older = r#"{"venue":"binance","balance":0.0,"realized_pnl":0.0,"commissions_paid":0.0,
        "funding_paid":0.0,"equity":0.0,"unrealized":0.0,"missing_prices":0,"margin_used":0.0,
        "free_buying_power":0.0,"trading_state":"Active","positions":[]}"#;
    let v: VenueBlockWire = serde_json::from_str(older).expect("an older node's block decodes");
    assert!(v.contract_values.is_empty());
}

/// The "trade any symbol" capability rides the venue block as one bool: ABSENT from the frame when
/// false (a venue that does not offer it publishes the frame it always did), written when true, and
/// an older node's block, which has never heard of it, decodes to false: one symbol only.
#[test]
fn admits_symbols_round_trips_is_absent_when_false_and_an_older_block_reads_false() {
    let mut v = full_snapshot().venues.remove(0);
    let off = serde_json::to_string(&v).expect("serializes");
    assert!(!off.contains("admits_symbols"), "false writes no key: {off}");
    v.admits_symbols = true;
    let on = serde_json::to_string(&v).expect("serializes");
    assert!(on.contains(r#""admits_symbols":true"#), "{on}");
    let back: VenueBlockWire = serde_json::from_str(&on).expect("decodes");
    assert!(back.admits_symbols);

    let older = r#"{"venue":"binance","balance":0.0,"realized_pnl":0.0,"commissions_paid":0.0,
        "funding_paid":0.0,"equity":0.0,"unrealized":0.0,"missing_prices":0,"margin_used":0.0,
        "free_buying_power":0.0,"trading_state":"Active","positions":[],"tier":"live"}"#;
    let v: VenueBlockWire = serde_json::from_str(older).expect("an older node's block decodes");
    assert!(!v.admits_symbols, "an older node offers nothing");

    // The OLD-client half: a reader that predates a key ignores it (no `deny_unknown_fields`), which
    // is how a desktop built before this field reads a current node's block.
    let newer = older.replacen('{', r#"{"admits_symbols":true,"a_key_nobody_reads_yet":1,"#, 1);
    assert!(serde_json::from_str::<VenueBlockWire>(&newer).is_ok());
}

/// The ONE wording of a conversion rate: the figure, then STALE when the node judged it so, then what it
/// means when a position is open in the currency; a rate with no usable figure says so.
#[test]
fn a_conversion_rate_reads_alike_on_every_surface() {
    assert_eq!(quote_rate_phrase("JPY", 1.0 / 150.0, false, false, "USD"), "1 JPY = 0.006667 USD");
    assert_eq!(quote_rate_phrase("JPY", 0.0066, true, false, "USD"), "1 JPY = 0.006600 USD STALE");
    assert_eq!(
        quote_rate_phrase("USD", 0.862_069, true, true, "EUR"),
        "1 USD = 0.862069 EUR STALE (an open position is valued at it)"
    );
    // `held` is only ever said of a stale rate
    assert_eq!(quote_rate_phrase("USD", 0.862_069, false, true, "EUR"), "1 USD = 0.862069 EUR");
    assert_eq!(quote_rate_phrase("CAD", f64::NAN, true, false, ""), "1 CAD = no usable rate STALE");
    let row = QuoteRateViewWire {
        currency: vike_model::Asset::from_word("GBP").expect("an asset"),
        rate: 1.35,
        as_of_ms: 1,
        stale: false,
        held: false,
    };
    assert_eq!(row.say("USD"), "1 GBP = 1.350000 USD");
}

/// **The conversion-rate table rides the venue block** (decision 0183, phase 1): ABSENT while empty (an
/// account with no symbol quoted in another currency publishes the frame it always did), written when it has
/// rows, round-tripped with the currency the rates are expressed in, decoded to empty from an older node's
/// block, and ignored by a reader that predates it.
#[test]
fn quote_rates_round_trip_are_absent_when_empty_and_an_older_block_reads_none() {
    let mut v = full_snapshot().venues.remove(0);
    let off = serde_json::to_string(&v).expect("serializes");
    assert!(!off.contains("quote_rates"), "an empty table writes no key: {off}");
    v.quote_rates = vec![
        QuoteRateViewWire {
            currency: vike_model::Asset::from_word("GBP").expect("an asset"),
            rate: 1.35,
            as_of_ms: 1_700_000_000_000,
            stale: false,
            held: false,
        },
        QuoteRateViewWire {
            currency: vike_model::Asset::from_word("JPY").expect("an asset"),
            rate: 1.0 / 150.0,
            as_of_ms: 1_699_999_000_000,
            stale: true,
            held: true,
        },
    ];
    v.quote_rates_in = vike_model::Asset::from_word("USD");
    let on = serde_json::to_string(&v).expect("serializes");
    assert!(on.contains(r#""quote_rates_in":"USD""#) && on.contains(r#""currency":"GBP""#), "{on}");
    // `held` is written only when true (a row that holds nothing is the row an older node writes), and
    // an older node's row, which has no key, reads false
    assert_eq!(on.matches(r#""held":true"#).count(), 1, "{on}");
    assert!(!on.contains(r#""held":false"#), "{on}");
    let no_key: QuoteRateViewWire =
        serde_json::from_str(r#"{"currency":"JPY","rate":0.0066,"as_of_ms":1,"stale":true}"#)
            .expect("an older node's row decodes");
    assert!(no_key.stale && !no_key.held);
    let back: VenueBlockWire = serde_json::from_str(&on).expect("decodes");
    assert_eq!(back, v);

    let older = r#"{"venue":"binance","balance":0.0,"realized_pnl":0.0,"commissions_paid":0.0,
        "funding_paid":0.0,"equity":0.0,"unrealized":0.0,"missing_prices":0,"margin_used":0.0,
        "free_buying_power":0.0,"trading_state":"Active","positions":[],"tier":"live"}"#;
    let old: VenueBlockWire = serde_json::from_str(older).expect("an older node's block decodes");
    assert!(old.quote_rates.is_empty() && old.quote_rates_in.is_none());

    // The OLD-client half: a reader without the field ignores the key (no `deny_unknown_fields`).
    #[derive(serde::Deserialize)]
    struct BeforeTheField {
        venue: String,
    }
    let before: BeforeTheField = serde_json::from_str(&on).expect("an old reader ignores the key");
    assert_eq!(before.venue, "binance");
}

/// **The currency group rides the venue block** (decision 0183, item 13) under decision 0112 verdict 3,
/// with no feature string: ABSENT for the dollar group (a node of today writes the block it always did),
/// written for another currency, round-tripped, read as the dollar group from an older node's block, and
/// ignored by a reader that predates it.
#[test]
fn ledger_currency_is_absent_for_the_dollar_group_and_an_older_block_reads_it_empty() {
    let mut v = full_snapshot().venues.remove(0);
    let off = serde_json::to_string(&v).expect("serializes");
    assert!(!off.contains("ledger_currency"), "the dollar group writes no key: {off}");
    v.ledger_currency = vike_model::Asset::from_word("EUR");
    let on = serde_json::to_string(&v).expect("serializes");
    assert!(on.contains(r#""ledger_currency":"EUR""#), "{on}");
    let back: VenueBlockWire = serde_json::from_str(&on).expect("decodes");
    assert_eq!(back, v);

    let older = r#"{"venue":"binance","balance":0.0,"realized_pnl":0.0,"commissions_paid":0.0,
        "funding_paid":0.0,"equity":0.0,"unrealized":0.0,"missing_prices":0,"margin_used":0.0,
        "free_buying_power":0.0,"trading_state":"Active","positions":[],"tier":"live"}"#;
    let old: VenueBlockWire = serde_json::from_str(older).expect("an older node's block decodes");
    assert!(old.ledger_currency.is_none(), "no key reads as the dollar group");

    // The OLD-client half: a reader without the field ignores the key (no `deny_unknown_fields`).
    #[derive(serde::Deserialize)]
    struct BeforeTheField {
        venue: String,
    }
    let before: BeforeTheField = serde_json::from_str(&on).expect("an old reader ignores the key");
    assert_eq!(before.venue, "binance");
}

/// **That the ledger currency is only an assumed USD rides the venue block** (decision 0189, A52) under decision
/// 0112 verdict 3, with no feature string: ABSENT when false (a block that assumes nothing is the block an older
/// node writes, byte for byte), written when true and round-tripped, read as `false` from an older node's block,
/// and ignored by a reader that predates it.
#[test]
fn currency_assumed_is_absent_when_false_and_an_older_block_reads_it_false() {
    let mut v = full_snapshot().venues.remove(0);
    let off = serde_json::to_string(&v).expect("serializes");
    assert!(!off.contains("currency_assumed"), "false writes no key: {off}");
    v.currency_assumed = true;
    let on = serde_json::to_string(&v).expect("serializes");
    assert!(on.contains(r#""currency_assumed":true"#), "{on}");
    assert_eq!(serde_json::from_str::<VenueBlockWire>(&on).expect("decodes"), v);
    let older = on.replace(r#","currency_assumed":true"#, "");
    assert!(
        !serde_json::from_str::<VenueBlockWire>(&older).expect("an older block").currency_assumed,
        "no key reads as stated (or not anchored at all)"
    );

    #[derive(serde::Deserialize)]
    struct BeforeTheField {
        venue: String,
    }
    let before: BeforeTheField = serde_json::from_str(&on).expect("an old reader ignores the key");
    assert_eq!(before.venue, "binance");
}

/// ⚠ A HELD row whose release reads another venue's price decodes in a client from BEFORE the attributes wave: the
/// venue rides the row as `release_venue`, beside the nested release, so the older `OrderReleaseWire` (which refuses an
/// unknown key) never meets it. The older shapes are copied here.
#[test]
fn an_older_client_decodes_a_held_row_whose_release_reads_another_venue() {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[expect(dead_code, reason = "the older shape is decoded, not read")]
    struct OldRelease {
        at: i64,
        #[serde(default)]
        price: Option<OrderReleasePriceWire>,
        #[serde(default)]
        symbol: Option<String>,
    }
    #[derive(Deserialize)]
    #[expect(dead_code, reason = "the older shape is decoded, not read")]
    struct OldHeld {
        order_client_id: String,
        #[serde(default)]
        release: Option<OldRelease>,
    }
    let held = OrderHeldViewWire {
        order_client_id: key("c-x"),
        venue: "ibkr".into(),
        symbol: "AAPL".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        trigger_price: None,
        parent_order_id: None,
        account: None,
        release: Some(OrderReleaseViewWire {
            at: 4_097_217_600_000,
            price: Some(OrderReleasePriceWire::Above(100_000.0)),
            symbol: Some("BTCUSDT".into()),
        }),
        waiting_says: None,
        release_venue: Some("binance".into()),
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    };
    let json = serde_json::to_string(&held).expect("serialises");
    assert!(json.contains(r#""release_venue":"binance""#), "{json}");
    let old: OldHeld = serde_json::from_str(&json).expect("an older client decodes the row");
    assert_eq!(old.release.map(|r| r.at), Some(4_097_217_600_000));
    let back: OrderHeldViewWire = serde_json::from_str(&json).expect("round trip");
    assert_eq!(back, held);
}

/// A resting order's attributes-wave READINGS ride the order row, and a member a NEWER node adds inside one reads as
/// "not said" instead of failing the frame (`or_not_said`).
#[test]
fn an_order_rows_attribute_readings_never_fail_the_frame() {
    let mut row = full_snapshot().orders.remove(0);
    row.attributes = Some(OrderAttributes { all_or_none: true, ..Default::default() });
    row.trail_percent = Some(1.5);
    row.adjust = Some(OrderStopAdjust { at: 120.0, to: OrderStopAdjustTo::Stop { stop: 110.0 } });
    row.release = Some(OrderReleaseViewWire { at: 1, price: None, symbol: None });
    let json = serde_json::to_string(&row).expect("serialises");
    assert_eq!(serde_json::from_str::<OrderViewWire>(&json).expect("round trip"), row);
    let newer = json.replace(r#""all_or_none":true"#, r#""all_or_none":true,"a_later_member":1"#);
    let read: OrderViewWire = serde_json::from_str(&newer).expect("the frame still decodes");
    assert_eq!(read.attributes, None, "an attribute set it cannot read is not said");
    assert_eq!(read.trail_percent, Some(1.5));
}

/// A resting order's DISPLAY is a READING: absent when `None` (the frame from before), round-tripped at zero (a
/// HIDDEN order), read as `None` from an older node's row, and ignored by a reader that predates it.
#[test]
fn an_order_rows_display_is_a_reading_an_older_reader_ignores() {
    let mut row = full_snapshot().orders.remove(0);
    let off = serde_json::to_string(&row).expect("serialises");
    assert!(!off.contains("display_quantity"), "no display, no key: {off}");
    row.display_quantity = Some(0.0);
    let on = serde_json::to_string(&row).expect("serialises");
    assert!(on.contains(r#""display_quantity":0.0"#), "{on}");
    assert_eq!(serde_json::from_str::<OrderViewWire>(&on).expect("round trip"), row);
    let older: OrderViewWire = serde_json::from_str(&off).expect("an older node's row decodes");
    assert_eq!(older.display_quantity, None);

    #[derive(Deserialize)]
    struct BeforeTheField {
        order_client_id: String,
    }
    let before: BeforeTheField = serde_json::from_str(&on).expect("an old reader ignores the key");
    assert_eq!(before.order_client_id, "c-1");
}

/// A HELD row's terms (its attributes, percent trail, adjustment and display) are READINGS as a resting order's: each
/// absent when `None` (a held row without them is the frame from before), round-tripped, ignored by a reader that
/// predates them, and a member a NEWER node adds inside its attributes reads as "not said", never a failed frame.
#[test]
fn a_held_rows_terms_are_readings_that_never_fail_the_frame() {
    let mut held = full_snapshot().held_exits.remove(0);
    let off = serde_json::to_string(&held).expect("serialises");
    for key in ["attributes", "trail_percent", "adjust", "display_quantity"] {
        assert!(!off.contains(key), "a held row without its terms writes no `{key}`: {off}");
    }
    held.attributes = Some(OrderAttributes { all_or_none: true, ..Default::default() });
    held.trail_percent = Some(1.5);
    held.adjust = Some(OrderStopAdjust { at: 120.0, to: OrderStopAdjustTo::Stop { stop: 110.0 } });
    held.display_quantity = Some(0.0);
    let json = serde_json::to_string(&held).expect("serialises");
    assert_eq!(serde_json::from_str::<OrderHeldViewWire>(&json).expect("round trip"), held);
    let older: OrderHeldViewWire = serde_json::from_str(&off).expect("an older row decodes");
    assert_eq!((older.attributes, older.adjust), (None, None));

    #[derive(Deserialize)]
    struct BeforeTheTerms {
        order_client_id: String,
    }
    let before: BeforeTheTerms = serde_json::from_str(&json).expect("an old reader decodes");
    assert_eq!(before.order_client_id, "c-2");

    let newer = json.replace(r#""all_or_none":true"#, r#""all_or_none":true,"a_later_member":1"#);
    let read: OrderHeldViewWire = serde_json::from_str(&newer).expect("the frame still decodes");
    assert_eq!(read.attributes, None, "an attribute set it cannot read is not said");
    assert_eq!((read.trail_percent, read.display_quantity), (Some(1.5), Some(0.0)));
    assert_eq!(read.adjust, held.adjust);
}

/// **A mount row's error is additive both ways and shown once, under its id** (decision 0112): a row without one is
/// an older node's, byte for byte, and its params show as given; a row that carries one round-trips in every session
/// form, an older observer reads it, and its params show the refusal under its one id.
#[test]
fn a_mount_error_is_additive_both_ways_and_shown_once() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    let of_word = |word: &str, params: &[vike_errors::ParamValue]| -> vike_errors::KeptError {
        let id = vike_errors_table::entry_of_word(word).expect("the table knows it").id;
        vike_errors::ErrorCode::new(id, params).expect("few params").into()
    };

    /// The row as an observer that predates the field declares it, reduced to the keys this test reads.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Before {
        strategy: String,
    }
    let old = concat!(
        r#"{"strategy":"grid","params":"every = 5","live":false,"venue":"","symbol":"","#,
        r#""interval":"","mount_id":"","typed_params":null,"asset_class":null}"#
    );
    let row: MountViewWire = serde_json::from_str(old).expect("an older node's row");
    assert_eq!(row.error, None);
    assert_eq!(serde_json::to_string(&row).expect("serialises"), old, "no error: no key");
    assert_eq!(row.shown_params(vike_errors::HubKey::LOCAL), "every = 5", "no error: as given");

    let refused = MountViewWire {
        params: String::new(),
        error: Some(of_word(
            "strategy.build.compile_failed",
            &[vike_errors::ParamValue::text("error[E0425]")],
        )),
        ..row
    };
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &refused).expect("encodes");
        let before: Before = decode_body(&frame[4..]).expect("an older observer reads it");
        assert_eq!(before, Before { strategy: "grid".into() }, "{codec:?}");
        let now: MountViewWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(now, refused, "{codec:?}");
    }
    assert_eq!(
        refused.shown_params(vike_errors::HubKey::LOCAL),
        "error [strategy.build.compile_failed]: compile failed:\nerror[E0425]"
    );
}

/// **A mount row's `sandbox` is additive both ways** (decision 0112, decision 0281's open item closed 2026-11-26): a
/// row without one is an older node's, byte for byte, and reads as not said; a row that carries one round-trips in
/// every session form and an older observer reads it; a state word this build does not know is not said, never a
/// failed frame; and the one wording says each state.
#[test]
fn a_mount_sandbox_is_additive_both_ways_and_said_in_one_wording() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Before {
        strategy: String,
    }
    let old = r#"{"strategy":"maker","params":"","live":false}"#;
    let row: MountViewWire = serde_json::from_str(old).expect("an older node's row");
    assert_eq!(row.sandbox, None, "an older node says nothing of a sandbox");
    assert!(!serde_json::to_string(&row).expect("serialises").contains("sandbox"));

    // The supervisor's own note for a death the catalog names no closer (`NoteTradehubCoreSandbox::Said`).
    let sandbox = |state: &str, crashes: u32, reason: &str| MountSandboxWire {
        state: state.into(),
        crashes,
        says: (!reason.is_empty()).then(|| {
            let id = vike_errors_table::entry_of_word("tradehub_core.sandbox.said")
                .expect("the table knows it")
                .id;
            vike_errors::ErrorCode::of(id, [vike_errors::ParamValue::text(reason)]).into()
        }),
    };
    let restarting = MountViewWire { sandbox: Some(sandbox("restarting", 3, "exit 101")), ..row };
    let json = serde_json::to_string(&restarting).expect("serialises");
    assert!(
        json.contains(r#","sandbox":{"state":"restarting","crashes":3,"says":{"id":"#),
        "{json}"
    );
    assert!(!json.contains("reason"), "no words beside the twin: {json}");
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &restarting).expect("encodes");
        let before: Before = decode_body(&frame[4..]).expect("an older observer reads it");
        assert_eq!(before, Before { strategy: "maker".into() }, "{codec:?}");
        let now: MountViewWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(now, restarting, "{codec:?}");
    }
    let running = serde_json::to_string(&sandbox("running", 0, "")).expect("serialises");
    assert_eq!(running, r#"{"state":"running"}"#, "nothing to say: no keys");

    assert_eq!(sandbox("running", 0, "").say(vike_errors::HubKey::LOCAL), "sandbox running");
    assert_eq!(
        sandbox("running", 2, "exit 101").say(vike_errors::HubKey::LOCAL),
        "sandbox running, restarted after 2 crash(es): exit 101"
    );
    assert_eq!(
        sandbox("restarting", 3, "exit 101").say(vike_errors::HubKey::LOCAL),
        "sandbox restarting (3): exit 101"
    );
    assert_eq!(
        sandbox("stopped", 5, "crash loop: x").say(vike_errors::HubKey::LOCAL),
        "sandbox stopped: crash loop: x"
    );
    let newer: MountSandboxWire =
        serde_json::from_str(r#"{"state":"paused"}"#).expect("a newer word reads");
    assert_eq!(
        (newer.state_of(), newer.say(vike_errors::HubKey::LOCAL)),
        (None, "sandbox paused".to_string())
    );
    assert_eq!(sandbox("stopped", 5, "").state_of(), Some(MountSandboxState::Stopped));
}

/// **A mount row's `stop_cause` is additive both ways** (a READING, no feature word): an older node's stopped row
/// states no cause and writes none; a cause crosses as its word outside a numbered scope and as its word's number
/// inside one, and reads back from both; a word this build does not know is kept, and not said
/// ([`MountViewWire::stop_cause_of`]).
#[test]
fn a_mount_stop_cause_is_additive_both_ways_and_numbered_in_scope() {
    use vike_execution::MountStopCause;
    let old = r#"{"strategy":"maker","params":"","live":false,"stopped":true}"#;
    let row: MountViewWire = serde_json::from_str(old).expect("an older node's row");
    assert_eq!((row.stopped, row.stop_cause_of()), (true, None), "an older node states no cause");
    assert!(!serde_json::to_string(&row).expect("serialises").contains("stop_cause"));

    let closing = MountViewWire {
        stop_cause: Some(vike_model::Named::Known(MountStopCause::Closing)),
        ..row
    };
    let json = serde_json::to_string(&closing).expect("serialises");
    assert!(json.contains(r#""stopped":true,"stop_cause":"closing""#), "{json}");
    let back: MountViewWire = serde_json::from_str(&json).expect("reads");
    assert_eq!(back.stop_cause_of(), Some(MountStopCause::Closing));

    let (tree, names) = numbered_tree(&closing);
    let number = tree["stop_cause"].as_u64().expect("a number in a numbered scope");
    assert!(
        names.words.iter().any(|(n, w)| u64::from(*n) == number && w == "closing"),
        "{tree} {names:?}"
    );
    let read: MountViewWire = read_numbered(&tree, names);
    assert_eq!(read.stop_cause_of(), Some(MountStopCause::Closing));

    let newer: MountViewWire = serde_json::from_str(
        r#"{"strategy":"maker","params":"","live":false,"stopped":true,"stop_cause":"paused"}"#,
    )
    .expect("a newer word reads");
    assert_eq!(newer.stop_cause_of(), None, "not said");
    assert_eq!(newer.stop_cause.map(|c| c.to_string()), Some("paused".into()), "kept");
}

/// **`MountViewWire::refused` and `MountViewWire::building` are additive both ways** (decision 0112's reply rule): an
/// older node's row reads both `false`, a `false` field is not written (so an older frame stays byte-identical), and
/// `true` round-trips in every form.
#[test]
fn a_mount_refused_flag_is_additive_both_ways() {
    let old = concat!(
        r#"{"strategy":"grid","params":"every = 5","live":false,"venue":"","symbol":"","#,
        r#""interval":"","mount_id":"","typed_params":null,"asset_class":null,"not_running":true}"#
    );
    let row: MountViewWire = serde_json::from_str(old).expect("an older node's row");
    assert!(row.not_running && !row.refused && !row.building, "an older node says neither");
    assert_eq!(serde_json::to_string(&row).expect("serialises"), old, "false: no key");

    let refused = MountViewWire { refused: true, ..row.clone() };
    let json = serde_json::to_string(&refused).expect("serialises");
    assert!(json.contains(r#""refused":true"#), "{json}");
    assert_round_trips_in_every_form(&refused);

    let building = MountViewWire { building: true, ..row };
    let json = serde_json::to_string(&building).expect("serialises");
    assert!(json.contains(r#""building":true"#), "{json}");
    assert_round_trips_in_every_form(&building);
}

/// **A sandbox's reason is said from its twin, and only from it** ([`MountSandboxWire::reason_words`]; protocol 6
/// dropped the text beside it): the twin's words (`vike_errors_table::words_of`); without one the row says its state
/// alone; an id this build's table does not know reads `note #<id>`. The twin is the key `says`, pinned byte for byte,
/// and the row round-trips in both session codecs.
#[test]
fn a_sandboxs_reason_is_said_from_its_twin() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    let exited = vike_errors::ErrorCode::of(
        vike_errors_table::entry_of_word("tradehub_core.sandbox.exited_said")
            .expect("the table knows it")
            .id,
        [vike_errors::ParamValue::Int(101), vike_errors::ParamValue::text("panicked at 'boom'")],
    );
    let sandbox =
        MountSandboxWire { state: "restarting".into(), crashes: 3, says: Some(exited.into()) };
    let words = "the strategy process ended (exit code 101, last words: panicked at 'boom')";
    assert_eq!(sandbox.reason_words(vike_errors::HubKey::LOCAL), words, "the twin's words");
    assert_eq!(sandbox.say(vike_errors::HubKey::LOCAL), format!("sandbox restarting (3): {words}"));
    let none = MountSandboxWire { says: None, ..sandbox.clone() };
    assert_eq!(
        none.say(vike_errors::HubKey::LOCAL),
        "sandbox restarting (3)",
        "no twin: the state alone"
    );
    let unknown = vike_errors::ErrorCode::of(vike_errors::ErrorId(7), []);
    let newer_id = MountSandboxWire { says: Some(unknown.into()), ..sandbox.clone() };
    assert_eq!(
        newer_id.reason_words(vike_errors::HubKey::LOCAL),
        "error [#0000000000000007]",
        "an unknown id, raw"
    );
    // The bytes: the id is FNV-1a 64 of `tradehub_core.sandbox.exited_said`; no twin, no key.
    assert_eq!(
        serde_json::to_string(&sandbox).expect("serialises"),
        r#"{"state":"restarting","crashes":3,"says":{"id":8546632682716541346,"params":[{"int":101},{"text":"panicked at 'boom'"}]}}"#
    );
    assert_eq!(
        serde_json::to_string(&none).expect("serialises"),
        r#"{"state":"restarting","crashes":3}"#
    );
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &sandbox).expect("encodes");
        let now: MountSandboxWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(now, sandbox, "{codec:?}");
    }
}

/// **The order client id v2 fields are additive both ways** (decision 0270). A block's account code and shape and a
/// mount row's strategy code are READINGS: absent when `None` (the frame from before, byte for byte), round-tripped,
/// and read as "not said" from an older node; the shape is the model's serde words, field for field. A bracket's stem
/// is a FIELD: absent when `None` (the pre-field frame, which an older node decodes), round-tripped, and a key an
/// older node's `deny_unknown_fields` refuses, which is why it owes `bracket-stem`.
#[test]
fn the_order_client_id_fields_are_additive_and_old_and_new_peers_read_each_other() {
    let mut block = full_snapshot().venues.remove(0);
    let off = serde_json::to_string(&block).expect("serialises");
    assert!(!off.contains("account_code") && !off.contains("order_client_id_shape"), "{off}");
    block.account_code = vike_model::orders::client_id::OrderClientIdAccountCode::parse("07");
    block.order_client_id_shape =
        Some(OrderClientIdShape { account: false, u_width: 11, max_gen: 0, tag: false });
    let on = serde_json::to_string(&block).expect("serialises");
    let tail = r#","account_code":"07","order_client_id_shape":{"account":false,"u_width":11,"max_gen":0,"tag":false}}"#;
    assert!(on.ends_with(tail), "{on}");
    assert_eq!(serde_json::from_str::<VenueBlockWire>(&on).expect("round trip"), block);
    let older: VenueBlockWire = serde_json::from_str(&off).expect("an older node's block decodes");
    assert_eq!((older.account_code, older.order_client_id_shape), (None, None));

    let row: MountViewWire =
        serde_json::from_str(r#"{"strategy":"grid","params":"","live":false}"#).expect("old row");
    assert_eq!(row.order_client_id_code, None, "an older node's row says no code");
    assert!(!serde_json::to_string(&row).expect("serialises").contains("order_client_id_code"));
    let coded = MountViewWire {
        order_client_id_code: vike_model::orders::client_id::OrderClientIdStrategyCode::parse(
            "00A3",
        ),
        ..row
    };
    let json = serde_json::to_string(&coded).expect("serialises");
    assert!(json.ends_with(r#","order_client_id_code":"00A3"}"#), "{json}");
    assert_eq!(serde_json::from_str::<MountViewWire>(&json).expect("round trip"), coded);

    let bracket = OrderBracketWire {
        venue: "bybit".into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 90.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let plain = serde_json::to_string(&bracket).expect("serialises");
    let pre_field = concat!(
        r#"{"venue":"bybit","symbol":"BTCUSDT","side":1,"qty":1.0,"entry_price":null,"#,
        r#""stop_loss":90.0,"take_profit":110.0}"#
    );
    assert_eq!(plain, pre_field, "a bracket with no stem is the pre-field frame");
    let stemmed =
        OrderBracketWire { order_client_id: Some("C000007k3x9q2m7d1p4".into()), ..bracket.clone() };
    let json = serde_json::to_string(&stemmed).expect("serialises");
    assert_eq!(serde_json::from_str::<OrderBracketWire>(&json).expect("round trip"), stemmed);

    /// `OrderBracketWire` as the node before the field declared it (`deny_unknown_fields` kept).
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct BeforeTheStem {
        venue: String,
        symbol: String,
        side: i32,
        qty: f64,
        entry_price: Option<f64>,
        stop_loss: f64,
        take_profit: f64,
        #[serde(default)]
        account: Option<String>,
    }
    let read: BeforeTheStem = serde_json::from_str(&plain).expect("an older node reads it");
    let want = BeforeTheStem {
        venue: bracket.venue,
        symbol: bracket.symbol,
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 90.0,
        take_profit: 110.0,
        account: None,
    };
    assert_eq!(read, want);
    let err = serde_json::from_str::<BeforeTheStem>(&json).expect_err("and refuses the stem");
    assert!(err.to_string().contains("unknown field `order_client_id`"), "{err}");
}

/// A route key reads as the book an operator types through the model's `#` rule: the bare venue is `DEFAULT`, a
/// label is itself (a lane twin's too), and a key that names no account of the venue is printed as it came.
#[test]
fn a_route_key_reads_as_its_book_by_the_models_rule() {
    assert_eq!(book_of_route_key("binance", "binance"), "binance/DEFAULT");
    assert_eq!(book_of_route_key("binance", "binance#ALT"), "binance/ALT");
    assert_eq!(book_of_route_key("binance", "binance#PERP"), "binance/PERP");
    assert_eq!(book_of_route_key("binance", "bybit#ALT"), "bybit#ALT", "not re-split");
    let refusal = names_no_account_refusal("this command", "bybit", &["bybit#LIVE", "bybit#DEMO"]);
    assert!(refusal.ends_with("Name one of these books: bybit/DEMO, bybit/LIVE"), "{refusal}");
}

/// **The counters block is additive both ways, in the form a node sends** (msgpack with field names, and JSON): an older
/// observer decodes a frame that carries it (serde ignores the key it does not know), and a newer one decodes an older
/// node's frame, which has no key, as `None` (not said), never as all zero.
#[test]
fn the_counters_block_is_additive_and_old_and_new_observers_read_each_other() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    /// The frame as a desktop that predates the block declares it, reduced to the keys this test reads.
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
        venues: Vec<VenueBlockWire>,
    }
    let mut snap = full_snapshot();
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let with = encode_frame(codec, &snap).expect("encodes");
        let old: Before = decode_body(&with[4..]).expect("an older observer reads a newer frame");
        assert_eq!((old.sequence, old.venues.len()), (42, 1), "{codec:?}");
        let new: CoreSnapshotWire = decode_body(&with[4..]).expect("a new node's frame decodes");
        assert_eq!(new.counters, snap.counters, "{codec:?}");
    }

    snap.counters = None;
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("\"counters\""), "an unsaid block is not written: {without}");
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &snap).expect("encodes");
        let back: CoreSnapshotWire =
            decode_body(&frame[4..]).expect("an older node's frame decodes");
        assert_eq!(back.counters, None, "{codec:?}: not said, never zero");
    }

    // A block from a node that names a counter this build does not know, and lacks one this build knows.
    let block: CoreCountersWire = serde_json::from_str(
        r#"{"events_dropped_number_not_finite":2,"a_counter_from_a_newer_node":7}"#,
    )
    .expect("a grown block decodes");
    assert_eq!(
        block,
        CoreCountersWire { events_dropped_number_not_finite: 2, ..Default::default() }
    );
}

/// **The log lines are additive both ways, in the form a node sends** (msgpack with field names, and JSON): an older
/// observer decodes a frame that carries them, and a newer one decodes an older node's frame, which has no key, as `None`
/// (not said), never as "no line logged"; an empty list (counted, nothing logged) stays told apart from it.
#[test]
fn the_log_lines_are_additive_and_old_and_new_observers_read_each_other() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    /// The frame as a node that predates the field declares it, reduced to the keys this test reads.
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
        counters: Option<CoreCountersWire>,
    }
    let mut snap = full_snapshot();
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let with = encode_frame(codec, &snap).expect("encodes");
        let old: Before = decode_body(&with[4..]).expect("an older observer reads a newer frame");
        assert_eq!((old.sequence, old.counters), (42, snap.counters), "{codec:?}");
        let new: CoreSnapshotWire = decode_body(&with[4..]).expect("a new node's frame decodes");
        assert_eq!(new.log_lines, snap.log_lines, "{codec:?}");
    }

    snap.log_lines = None;
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("\"log_lines\""), "an unsaid count is not written: {without}");
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &snap).expect("encodes");
        let back: CoreSnapshotWire =
            decode_body(&frame[4..]).expect("an older node's frame decodes");
        assert_eq!(back.log_lines, None, "{codec:?}: not said, never 'nothing logged'");
    }

    snap.log_lines = Some(Vec::new());
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &snap).expect("encodes");
        let back: CoreSnapshotWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(back.log_lines, Some(Vec::new()), "{codec:?}: counted, nothing logged");
    }

    // A row with no ERROR line writes no time; one from a node that adds a key this build does not know, and lacks
    // keys this build knows, decodes with those at 0.
    let quiet =
        serde_json::to_string(&full_snapshot().log_lines.expect("rows")[1]).expect("encodes");
    assert!(!quiet.contains("latest_error_ms"), "{quiet}");
    let row: LogLinesWire =
        serde_json::from_str(r#"{"target":"panic","errors":1,"a_key_from_a_newer_node":7}"#)
            .expect("a grown row decodes");
    let expected = LogLinesWire { target: "panic".into(), errors: 1, ..Default::default() };
    assert_eq!(row, expected);
}

/// **The failed alert deliveries are additive both ways, in the form a node sends**: an older observer decodes a frame
/// that carries the count, and a newer one reads an older node's frame, which has no key, as `None` (not said), never as
/// "none failed"; `Some(0)` stays told apart from it.
#[test]
fn the_alert_delivery_count_is_additive_and_old_and_new_observers_read_each_other() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    /// The frame as a node that predates the field declares it, reduced to the keys this test reads.
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
        log_lines: Option<Vec<LogLinesWire>>,
    }
    let mut snap = full_snapshot();
    for count in [None, Some(0), Some(2)] {
        snap.alert_deliveries_failed = count;
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let frame = encode_frame(codec, &snap).expect("encodes");
            let old: Before = decode_body(&frame[4..]).expect("an older observer reads it");
            assert_eq!((old.sequence, old.log_lines), (42, snap.log_lines.clone()), "{codec:?}");
            let new: CoreSnapshotWire = decode_body(&frame[4..]).expect("a node's frame decodes");
            assert_eq!(new.alert_deliveries_failed, count, "{codec:?}");
        }
    }
    snap.alert_deliveries_failed = None;
    let without = serde_json::to_string(&snap).expect("serializes");
    assert!(!without.contains("alert_deliveries_failed"), "an unsaid count is not written");
}

/// **The journal reading is additive both ways, in the form a node sends**: an older observer decodes a frame that
/// carries it, a newer one reads an older node's frame (no key) as `None`, never as an empty journal; a frame with no
/// reading is the frame an older node writes, key for key; and the block itself can grow.
#[test]
fn the_journal_reading_is_additive_and_old_and_new_observers_read_each_other() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    /// The frame as a node that predates the field declares it, reduced to the keys this test reads.
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
        alert_deliveries_failed: Option<u64>,
    }
    let young =
        JournalWire { total_bytes: 67_108_864, segments: 1, bytes_per_hour: None, over: false };
    let mut snap = full_snapshot();
    let over = snap.journal;
    for reading in [None, Some(young), over] {
        snap.journal = reading;
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let frame = encode_frame(codec, &snap).expect("encodes");
            let old: Before = decode_body(&frame[4..]).expect("an older observer reads it");
            assert_eq!((old.sequence, old.alert_deliveries_failed), (42, Some(2)), "{codec:?}");
            let new: CoreSnapshotWire = decode_body(&frame[4..]).expect("a node's frame decodes");
            assert_eq!(new.journal, reading, "{codec:?}");
        }
    }

    // The block's keys, as a node writes them: no rate yet is no key.
    let tree = |reading: JournalWire| serde_json::to_value(reading).expect("serializes");
    let expected = serde_json::json!({
        "total_bytes": 2_214_592_512_u64, "segments": 33, "bytes_per_hour": 402_653_184, "over": true,
    });
    assert_eq!(tree(over.expect("full_snapshot says it")), expected);
    assert_eq!(
        tree(young),
        serde_json::json!({"total_bytes": 67_108_864, "segments": 1, "over": false})
    );

    // No reading: the older node's frame, every other key unchanged.
    let mut with = serde_json::to_value(full_snapshot()).expect("serializes");
    snap.journal = None;
    let without = serde_json::to_value(&snap).expect("serializes");
    assert_eq!(with.as_object_mut().expect("an object").remove("journal"), Some(expected));
    assert_eq!(with, without, "a frame with no reading carries no key of it");

    let grown: JournalWire =
        serde_json::from_str(r#"{"total_bytes":5,"a_key_from_a_newer_node":7}"#)
            .expect("a grown block decodes");
    assert_eq!(grown, JournalWire { total_bytes: 5, ..Default::default() });
}

/// **The group notes are additive both ways, in the form a node sends**: an older observer decodes a frame that carries
/// them, a newer one reads an older node's frame (no key) as `None`, never as "none yet", and `Some` and empty stays told
/// apart from it; a note keeps its bytes; and a note this build cannot read leaves the frame and its other notes whole.
#[test]
fn the_group_notes_are_additive_and_old_and_new_observers_read_each_other() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    /// The frame as a node that predates the field declares it, reduced to the keys this test reads.
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
        alert_deliveries_failed: Option<u64>,
    }
    let note = crate::test_support::observe_frame::group_note();
    let mut snap = full_snapshot();
    for notes in [None, Some(Vec::new()), Some(vec![note.clone()])] {
        snap.group_notes = notes.clone();
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let frame = encode_frame(codec, &snap).expect("encodes");
            let old: Before = decode_body(&frame[4..]).expect("an older observer reads it");
            assert_eq!((old.sequence, old.alert_deliveries_failed), (42, Some(2)), "{codec:?}");
            let new: CoreSnapshotWire = decode_body(&frame[4..]).expect("a node's frame decodes");
            assert_eq!(new.group_notes, notes, "{codec:?}");
        }
    }

    // A note's bytes: the plain derive of `vike_model::OrderGroupNote`, its refusal by variant with typed params and
    // no sentence beside it.
    let refused = serde_json::json!({
        "sequence": 3,
        "group": "Bracket",
        "verdict": {"RefusedWhole": {"refusal": {"LegRefused": {
            "leg": 1,
            "reason": "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig",
        }}}},
        "venue": "ig",
        "legs": ["e1", "s1", "t1"],
    });
    assert_eq!(serde_json::to_value(&note).expect("serializes"), refused);
    let held = vike_model::OrderGroupNote {
        verdict: vike_model::OrderGroupVerdict::LegHeld,
        group: vike_model::OrderGroupKind::OrderList,
        ..note.clone()
    };
    let tree = serde_json::to_value(&held).expect("serializes");
    assert_eq!(
        (&tree["group"], &tree["verdict"]),
        (&serde_json::json!("OrderList"), &serde_json::json!("LegHeld"))
    );

    // A newer node's note this build cannot read is left out; the frame and the note beside it are read.
    let mut frame = serde_json::to_value(&snap).expect("serializes");
    let mut newer = refused.clone();
    newer["verdict"] = serde_json::json!("SomeVerdictFromANewerNode");
    let mut elsewhere = refused.clone();
    elsewhere["venue"] = serde_json::json!("a-venue-from-a-newer-node");
    frame["group_notes"] = serde_json::json!([newer, refused, elsewhere]);
    let read: CoreSnapshotWire = serde_json::from_value(frame).expect("the frame decodes");
    assert_eq!(read.group_notes, Some(vec![note]));
}

/// **The recent-events twins are additive both ways, as the group notes are**: an older observer decodes a frame that
/// carries them, a newer one reads an older node's frame (no key) as `None` and `Some` and empty stays told apart; a
/// twin's bytes are its kind's wire tag, the order's text and the error's id and params, no sentence; a runtime note's
/// twin is its id and params alone, which an observer that predates it (an order twin's `kind` and `order_client_id`
/// required) leaves out while it reads the order twins beside it; and a twin of a kind this build does not know leaves
/// the frame and the twins beside it whole.
#[test]
fn the_recent_notes_are_additive_and_old_and_new_observers_read_each_other() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    /// The frame as a node that predates the field declares it, reduced to the keys this test reads.
    #[derive(serde::Deserialize)]
    struct Before {
        sequence: u64,
    }
    /// A twin as an observer that predates runtime notes declares it: an order's, its kind and order required.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct BeforeTwin {
        sequence: u64,
        kind: vike_model::events::EventKind,
        order_client_id: vike_model::OrderClientId,
    }
    /// The frame as that observer reads its twins.
    #[derive(serde::Deserialize)]
    struct BeforeTwins {
        #[serde(default, deserialize_with = "notes_or_not_said")]
        recent_notes: Option<Vec<BeforeTwin>>,
    }
    let note = crate::test_support::observe_frame::recent_note();
    let runtime = crate::test_support::observe_frame::runtime_note();
    let mut snap = full_snapshot();
    for notes in [
        None,
        Some(Vec::new()),
        Some(vec![note.clone()]),
        Some(vec![note.clone(), runtime.clone()]),
    ] {
        snap.recent_notes = notes.clone();
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let frame = encode_frame(codec, &snap).expect("encodes");
            let old: Before = decode_body(&frame[4..]).expect("an older observer reads it");
            assert_eq!(old.sequence, 42, "{codec:?}");
            let new: CoreSnapshotWire = decode_body(&frame[4..]).expect("a node's frame decodes");
            assert_eq!(new.recent_notes, notes, "{codec:?}");
            let twins: BeforeTwins = decode_body(&frame[4..]).expect("an older observer's twins");
            let orders =
                notes.as_ref().map(|notes| notes.iter().filter(|n| n.says.is_none()).count());
            assert_eq!(twins.recent_notes.as_ref().map(Vec::len), orders, "{codec:?}");
        }
    }
    let old_twins: BeforeTwins = serde_json::from_value(serde_json::json!({
        "recent_notes": [serde_json::to_value(&note).expect("serializes"),
                         serde_json::to_value(&runtime).expect("serializes")],
    }))
    .expect("an older observer reads a newer node's twins");
    assert_eq!(
        old_twins.recent_notes,
        Some(vec![BeforeTwin {
            sequence: 5,
            kind: vike_model::events::EventKind::OrderRejected,
            order_client_id: "c-2".into(),
        }]),
        "the runtime twin is left out, the order twin read"
    );
    assert_eq!(
        serde_json::to_value(&runtime).expect("serializes"),
        serde_json::json!({
            "sequence": 6,
            "says": {"id": 9, "params": [{"float": 12000.0}, {"float": 20.4}]},
        }),
        "a runtime twin is its id and params, no kind, no order, no words"
    );

    let bytes = serde_json::json!({
        "sequence": 5,
        "kind": "OrderRejected",
        "order_client_id": "c-2",
        "error": {"id": 7, "params": [{"uint": 3}]},
    });
    assert_eq!(serde_json::to_value(&note).expect("serializes"), bytes);
    let unrefused = crate::wire::RecentNoteWire {
        kind: Some(vike_model::events::EventKind::OrderAccepted.into()),
        error: None,
        ..note.clone()
    };
    let tree = serde_json::to_value(&unrefused).expect("serializes");
    assert!(tree.get("error").is_none(), "no error, no key: {tree}");
    assert!(tree.get("says").is_none(), "an order's twin says nothing: {tree}");

    let mut frame = serde_json::to_value(&snap).expect("serializes");
    let mut newer = bytes.clone();
    newer["kind"] = serde_json::json!("SomeEventFromANewerNode");
    frame["recent_notes"] = serde_json::json!([newer, bytes]);
    let read: CoreSnapshotWire = serde_json::from_value(frame).expect("the frame decodes");
    let kept = crate::wire::RecentNoteWire {
        kind: Some(vike_model::Named::from_word("SomeEventFromANewerNode")),
        ..note.clone()
    };
    assert_eq!(
        read.recent_notes,
        Some(vec![kept, note]),
        "a kind this build does not know is kept as its word, never a dropped twin"
    );
}

/// The twin of each event shape, as a node of this build projects it ([`the_event_twins_figures_are_additive_keys`]).
fn event_twins() -> Vec<crate::wire::RecentNoteWire> {
    use vike_model::events::EventKind;
    let twin = |sequence: u64, kind: EventKind| crate::wire::RecentNoteWire {
        sequence,
        kind: Some(kind.into()),
        ..crate::wire::RecentNoteWire::default()
    };
    let fill = crate::wire::RecentNoteWire {
        order_client_id: Some(key("c-1")),
        qty: Some(0.5),
        price: Some(101.25),
        ..twin(7, EventKind::Fill)
    };
    vec![
        fill.clone(),
        crate::wire::RecentNoteWire {
            order_client_id: Some(key("c-1")),
            qty: Some(2.0),
            ..twin(8, EventKind::OrderModified)
        },
        crate::wire::RecentNoteWire {
            symbol: Some("BTCUSDT".into()),
            ..twin(9, EventKind::PositionChanged)
        },
        crate::wire::RecentNoteWire {
            venue: Some(vike_model::Venue::Binance.into()),
            ..twin(10, EventKind::AccountState)
        },
        crate::wire::RecentNoteWire {
            symbol: Some("BTCUSDT".into()),
            number: Some(-1.25),
            ..twin(11, EventKind::Funding)
        },
        crate::wire::RecentNoteWire { sequence: 12, kind: None, lost: fill.kind, ..fill },
    ]
}

/// **A twin's figures are additive keys, and every older observer reads around them** (the ring-twins spec's §4): a
/// fill's `qty` and `price`, a modify's one figure, a position's `symbol`, an account's `venue`, an amount's `symbol`
/// and `number`, a salvaged event's kind on `lost` (never on `kind`), each in the bytes pinned here in both codecs. An
/// observer that predates the runtime twins (`kind` and `order_client_id` required) reads the fill and the modify and
/// leaves the rest out; one from before the figures (a strict `kind`) reads every twin and ignores the keys; this build
/// reads back each twin whole, and renders each line from it in the very words the core writes.
#[test]
fn the_event_twins_figures_are_additive_keys() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    use vike_model::events::EventKind;

    /// A twin as an observer that predates runtime notes declares it: its kind and order required.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct BeforeRuntime {
        sequence: u64,
        kind: EventKind,
        order_client_id: vike_model::OrderClientId,
    }
    /// The frame as that observer reads its twins.
    #[derive(serde::Deserialize)]
    struct RuntimeEra {
        #[serde(default, deserialize_with = "notes_or_not_said")]
        recent_notes: Option<Vec<BeforeRuntime>>,
    }
    /// A twin as an observer from before the figures declares it: a strict kind, every key optional.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct BeforeFigures {
        sequence: u64,
        #[serde(default)]
        kind: Option<EventKind>,
        #[serde(default)]
        order_client_id: Option<vike_model::OrderClientId>,
    }
    /// The frame as that observer reads its twins.
    #[derive(serde::Deserialize)]
    struct FiguresEra {
        #[serde(default, deserialize_with = "notes_or_not_said")]
        recent_notes: Option<Vec<BeforeFigures>>,
    }

    let twins = event_twins();
    let json: Vec<serde_json::Value> =
        twins.iter().map(|t| serde_json::to_value(t).expect("serializes")).collect();
    assert_eq!(
        json,
        [
            serde_json::json!({"sequence": 7, "kind": "FillEvent", "order_client_id": "c-1", "qty": 0.5,
                               "price": 101.25}),
            serde_json::json!({"sequence": 8, "kind": "OrderModified", "order_client_id": "c-1", "qty": 2.0}),
            serde_json::json!({"sequence": 9, "kind": "PositionChanged", "symbol": "BTCUSDT"}),
            serde_json::json!({"sequence": 10, "kind": "AccountState", "venue": "binance"}),
            serde_json::json!({"sequence": 11, "kind": "FundingEvent", "symbol": "BTCUSDT", "number": -1.25}),
            serde_json::json!({"sequence": 12, "order_client_id": "c-1", "qty": 0.5, "price": 101.25,
                               "lost": "FillEvent"}),
        ]
    );
    // each twin's msgpack body, past the frame's length and its magic
    let packed: Vec<String> = twins
        .iter()
        .map(|t| {
            let frame = encode_frame(BodyCodec::Msgpack, t).expect("packs");
            frame[8..].iter().map(|b| format!("{b:02x}")).collect()
        })
        .collect();
    assert_eq!(packed, MSGPACK_EVENT_TWINS, "the msgpack bytes of each shape");

    let mut snap = full_snapshot();
    snap.recent_notes = Some(twins.clone());
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &snap).expect("encodes");
        let new: CoreSnapshotWire = decode_body(&frame[4..]).expect("a node's frame decodes");
        assert_eq!(new.recent_notes.as_ref(), Some(&twins), "{codec:?}");
        let runtime_era: RuntimeEra = decode_body(&frame[4..]).expect("decodes");
        let order =
            |sequence, kind| BeforeRuntime { sequence, kind, order_client_id: "c-1".into() };
        assert_eq!(
            runtime_era.recent_notes,
            Some(vec![order(7, EventKind::Fill), order(8, EventKind::OrderModified)]),
            "{codec:?}: the fill and the modify read, the rest left out"
        );
        let figures_era: FiguresEra = decode_body(&frame[4..]).expect("decodes");
        let twin = |sequence, kind, order: bool| BeforeFigures {
            sequence,
            kind,
            order_client_id: order.then(|| "c-1".into()),
        };
        assert_eq!(
            figures_era.recent_notes,
            Some(vec![
                twin(7, Some(EventKind::Fill), true),
                twin(8, Some(EventKind::OrderModified), true),
                twin(9, Some(EventKind::PositionChanged), false),
                twin(10, Some(EventKind::AccountState), false),
                twin(11, Some(EventKind::Funding), false),
                twin(12, None, true),
            ]),
            "{codec:?}: every twin read, its new keys ignored, a lost one with no kind"
        );
    }
    let lines: Vec<Option<String>> =
        twins.iter().map(|t| t.line(vike_errors::HubKey::LOCAL, &table())).collect();
    assert_eq!(
        lines,
        [
            "FillEvent c-1 0.5@101.25",
            "OrderModified c-1 qty=Some(2.0) px=None",
            "PositionChanged BTCUSDT",
            "AccountState binance",
            "FundingEvent BTCUSDT -1.25",
            "LOST(panic mid-fold) FillEvent c-1 0.5@101.25",
        ]
        .map(|l| Some(l.to_string()))
    );
    assert_eq!(twins[5].event_kind(), None, "a salvaged fill decides nothing");
}

/// [`the_event_twins_figures_are_additive_keys`]'s msgpack bytes, one twin each (a frame body past its magic:
/// `rmp_serde`'s named encoding).
const MSGPACK_EVENT_TWINS: [&str; 6] = [
    "85a873657175656e636507a46b696e64a946696c6c4576656e74af6f726465725f636c69656e745f6964a3632d31a3717479cb3fe0000000000000a57072696365cb4059500000000000",
    "84a873657175656e636508a46b696e64ad4f726465724d6f646966696564af6f726465725f636c69656e745f6964a3632d31a3717479cb4000000000000000",
    "83a873657175656e636509a46b696e64af506f736974696f6e4368616e676564a673796d626f6ca742544355534454",
    "83a873657175656e63650aa46b696e64ac4163636f756e745374617465a576656e7565a762696e616e6365",
    "84a873657175656e63650ba46b696e64ac46756e64696e674576656e74a673796d626f6ca742544355534454a66e756d626572cbbff4000000000000",
    "85a873657175656e63650caf6f726465725f636c69656e745f6964a3632d31a3717479cb3fe0000000000000a57072696365cb4059500000000000a46c6f7374a946696c6c4576656e74",
];

/// **A twin from an older node, or one whose figure JSON cannot carry, is never said as a wrong line**: a fill twin
/// with no figures renders no line (its `qty@px` is never guessed) and is left out of what a screen shows, and a
/// modify's renders `None`s; a non-finite modify figure travels as `null` in JSON and is read back as absent in both
/// codecs (a twin is read through the frame's lenient list), so its line says `None` and never a wrong figure.
#[test]
fn a_twin_without_its_figures_never_says_a_wrong_line() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    use vike_model::events::EventKind;
    let older_fill = crate::wire::RecentNoteWire {
        sequence: 1,
        kind: Some(EventKind::Fill.into()),
        order_client_id: Some(key("f1")),
        ..crate::wire::RecentNoteWire::default()
    };
    assert_eq!(older_fill.line(vike_errors::HubKey::LOCAL, &table()), None, "no figures, no line");
    let older_modify = crate::wire::RecentNoteWire {
        kind: Some(EventKind::OrderModified.into()),
        ..older_fill.clone()
    };
    let unsaid = "OrderModified f1 qty=None px=None";
    assert_eq!(older_modify.line(vike_errors::HubKey::LOCAL, &table()).as_deref(), Some(unsaid));
    let frame = CoreSnapshotWire {
        recent_notes: Some(vec![
            older_fill,
            crate::wire::RecentNoteWire { sequence: 2, ..older_modify },
        ]),
        ..CoreSnapshotWire::empty()
    };
    assert_eq!(
        frame.recent_said(vike_errors::HubKey::LOCAL, &table()),
        [unsaid],
        "the fill without figures is left out"
    );

    let nan = crate::wire::RecentNoteWire {
        sequence: 3,
        kind: Some(EventKind::OrderModified.into()),
        order_client_id: Some(key("f1")),
        qty: Some(f64::NAN),
        ..crate::wire::RecentNoteWire::default()
    };
    let snap = CoreSnapshotWire { recent_notes: Some(vec![nan]), ..CoreSnapshotWire::empty() };
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &snap).expect("encodes");
        let back: CoreSnapshotWire = decode_body(&frame[4..]).expect("decodes");
        let twin = &back.recent_notes.as_ref().expect("said")[0];
        assert_eq!(twin.qty, None, "{codec:?}: a NaN figure reads as absent");
        assert_eq!(
            back.recent_said(vike_errors::HubKey::LOCAL, &table()),
            [unsaid],
            "{codec:?}: no wrong figure"
        );
    }
}

/// **A runtime twin whose note holds a list travels in both codecs and is said in its old sentence** (the list kind,
/// `vike_errors::ParamValue::List`): its `says` reads back equal from JSON and msgpack, and `recent_said` writes the
/// items with `, ` between them, the sentence the text-list stop-gap wrote for them.
#[test]
fn a_runtime_twin_holding_a_list_travels_and_is_said_in_its_old_sentence() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
    // a stand-in note: any id the table knows with one plain hole, a list in it
    const LIQUIDATING: &str = "core.risk.margin_call.liquidating";
    let id = vike_errors_table::entry_of_word(LIQUIDATING).expect("the table knows it").id;
    let symbols = vike_errors::List::texts(["BTCUSDT", "ETHUSDT"]);
    let says = vike_errors::ErrorCode::of(id, [vike_errors::AsParam::as_param(&symbols)]);
    let snap = CoreSnapshotWire {
        recent_notes: Some(vec![crate::wire::RecentNoteWire {
            sequence: 1,
            says: Some(says.into()),
            ..crate::wire::RecentNoteWire::default()
        }]),
        ..CoreSnapshotWire::empty()
    };
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &snap).expect("encodes");
        let back: CoreSnapshotWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(back.recent_notes, snap.recent_notes, "{codec:?}");
        assert_eq!(
            back.recent_said(vike_errors::HubKey::LOCAL, &table()),
            ["MARGIN CALL: liquidating BTCUSDT, ETHUSDT position(s)"],
            "{codec:?}"
        );
    }
}

/// **A screen shows each recent event from its twin alone** (`recent_said`; protocol 6 dropped the lines beside the
/// twins): an error renders under its own id (`error #<n>` when this build does not know it), a rejection whose twin
/// carries no error takes its order row's error, a twin that renders with no refusal (a fill's, with its figures; an
/// acceptance) is shown in those very words, a runtime note is its twin's words, never bracketed as an error, and a
/// note or a kind this build does not know is said by its placeholder (version skew), never left out. A frame without
/// twins shows none.
#[test]
fn the_recent_events_are_said_from_their_twins_alone() {
    use vike_model::events::EventKind;
    let twin = |sequence, kind: EventKind, id: &str, error| crate::wire::RecentNoteWire {
        sequence,
        kind: Some(kind.into()),
        order_client_id: Some(key(id)),
        error,
        ..crate::wire::RecentNoteWire::default()
    };
    // a stand-in note: any id the table knows, with its figures (the channel reads no family)
    let exposure = |projected: f64, cap: f64| crate::wire::RecentNoteWire {
        says: Some(
            vike_errors::ErrorCode::of(
                vike_errors_table::entry_of_word(EXPOSURE).expect("the table knows it").id,
                [vike_errors::ParamValue::float(projected), vike_errors::ParamValue::float(cap)],
            )
            .into(),
        ),
        ..crate::wire::RecentNoteWire::default()
    };
    const EXPOSURE: &str = "execution.risk.over_account_exposure";
    let notes = CoreSnapshotWire {
        recent_notes: Some(vec![
            crate::wire::RecentNoteWire { sequence: 1, ..exposure(12.5, 10.0) },
            crate::wire::RecentNoteWire {
                sequence: 2,
                says: crate::test_support::observe_frame::runtime_note().says,
                ..exposure(0.0, 0.0)
            },
            crate::wire::RecentNoteWire { sequence: 3, ..exposure(30.25, 20.0) },
        ]),
        ..CoreSnapshotWire::empty()
    };
    assert_eq!(
        notes.recent_said(vike_errors::HubKey::LOCAL, &table()),
        [
            "over-account-exposure (projected 12.50 > max_account_exposure 10.00)",
            "error [#0000000000000009] p0=12000, p1=20.4",
            "over-account-exposure (projected 30.25 > max_account_exposure 20.00)",
        ],
        "each note in its words; one this build's table does not know raw, never left out"
    );
    // A kind a newer node added: its word and its order, never left out.
    let newer = CoreSnapshotWire {
        recent_notes: Some(vec![crate::wire::RecentNoteWire {
            sequence: 1,
            kind: Some(vike_model::Named::from_word("OrderParked")),
            order_client_id: Some(key("p1")),
            ..crate::wire::RecentNoteWire::default()
        }]),
        ..CoreSnapshotWire::empty()
    };
    assert_eq!(newer.recent_said(vike_errors::HubKey::LOCAL, &table()), ["OrderParked p1"]);

    let unknown = crate::test_support::observe_frame::recent_note().error;
    let row = OrderViewWire {
        order_client_id: key("r1"),
        error: Some(vike_model::RefusalOrderDenial::MountStopped.error_code().into()),
        ..full_snapshot().orders[0].clone()
    };
    let frame = CoreSnapshotWire {
        recent_notes: Some(vec![
            twin(
                1,
                EventKind::OrderDenied,
                "d1",
                Some(vike_model::RefusalOrderDenial::MountStopped.error_code().into()),
            ),
            crate::wire::RecentNoteWire {
                qty: Some(1.0),
                price: Some(2.0),
                ..twin(2, EventKind::Fill, "f1", None)
            },
            twin(3, EventKind::OrderRejected, "r1", None),
            twin(4, EventKind::OrderDenied, "d1", unknown),
            twin(5, EventKind::OrderAccepted, "a1", None),
        ]),
        orders: vec![row],
        ..CoreSnapshotWire::empty()
    };
    assert_eq!(
        frame.recent_said(vike_errors::HubKey::LOCAL, &table()),
        [
            "OrderDenied d1 (error [order.risk.mount_stopped]: mount-stopped)",
            "FillEvent f1 1@2",
            "OrderRejected r1 (error [order.risk.mount_stopped]: mount-stopped)",
            "OrderDenied d1 (error [#0000000000000007] p0=3)",
            "OrderAccepted a1",
        ]
    );
    let no_twins = CoreSnapshotWire { recent_notes: None, ..frame };
    assert!(
        no_twins.recent_said(vike_errors::HubKey::LOCAL, &table()).is_empty(),
        "no twin, nothing said"
    );
}

/// **Every key of the counters block is a published name, holding that counter's value**: the frame and
/// `vike_execution::COUNTER_NAMES` cannot drift apart, and the decode cannot swap two counters.
#[test]
fn the_counter_keys_are_the_published_names() {
    let block = crate::test_support::observe_frame::distinct_counters();
    let tree = serde_json::to_value(block).expect("serializes");
    let keys: std::collections::BTreeSet<&str> =
        tree.as_object().expect("an object").keys().map(String::as_str).collect();
    // The core's names, and the one key the NODE stamps (`CoreCountersWire::long_asset_words_held`).
    let names: std::collections::BTreeSet<&str> =
        vike_execution::COUNTER_NAMES.into_iter().chain(["long_asset_words_held"]).collect();
    assert_eq!(keys, names);
    for (name, value) in crate::observe_decode::map_counters(&block).named() {
        assert_eq!(tree[name], value, "{name}");
    }
    assert_eq!(tree["long_asset_words_held"], block.long_asset_words_held);
    // Absent while zero: a node that met no long word frames the counters block it did.
    let quiet = serde_json::to_value(CoreCountersWire { long_asset_words_held: 0, ..block })
        .expect("serializes");
    assert!(quiet.get("long_asset_words_held").is_none(), "{quiet}");
}

/// **An order row's `error` is additive both ways** (decision 0319): a row without one writes no key, a row that
/// carries one round-trips in every session form and an older observer reads it, and an error this build cannot read
/// leaves the row read, `None`.
#[test]
fn an_order_rows_error_is_additive_both_ways() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    /// The row as an observer that predates the field declares it, reduced to the keys this test reads.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Before {
        order_client_id: String,
    }
    let row = full_snapshot().orders.remove(0);
    let text = serde_json::to_string(&row).expect("serializes");
    assert!(!text.contains("\"error\""), "no error, no key: {text}");

    let code =
        vike_errors::ErrorCode::of(vike_errors::ErrorId(7), [vike_errors::ParamValue::text("x")]);
    let with = OrderViewWire { error: Some(code.into()), ..row.clone() };
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &with).expect("encodes");
        let before: Before = decode_body(&frame[4..]).expect("an older observer reads it");
        assert_eq!(before, Before { order_client_id: "c-1".into() });
        let now: OrderViewWire = decode_body(&frame[4..]).expect("decodes");
        assert_eq!(now, with, "{codec:?}");
    }

    let later = text.replacen('{', r#"{"error":{"id":7,"params":[{"date":1}]},"#, 1);
    let back: OrderViewWire = serde_json::from_str(&later).expect("a later node's row reads");
    assert_eq!(back, row);
}

/// [`a_typed_venue_id_writes_the_order_row_its_text_wrote`]'s rows, as the build whose venue order id was TEXT wrote
/// them: `(row, codec, bytes)`, the JSON as written and the msgpack body past the frame's length and its magic, in hex.
const ORDER_ROW_VENUE_ID_BYTES: &[(&str, &str, &str)] = &[
    (
        "id",
        "Json",
        r#"{"order_client_id":"c-1","venue":"binance","symbol":"BTCUSDT","side":1,"qty":0.5,"order_type":"limit","price":59000.0,"trigger_price":null,"status":"ACCEPTED","venue_order_id":"v-9","filled_qty":0.0,"average_fill_price":0.0,"age_ms":61000}"#,
    ),
    (
        "id",
        "Msgpack",
        "8daf6f726465725f636c69656e745f6964a3632d31a576656e7565a762696e616e6365a673796d626f6ca742544355534454a47369646501a3717479cb3fe0000000000000aa6f726465725f74797065a56c696d6974a57072696365cb40eccf0000000000ad747269676765725f7072696365c0a6737461747573a84143434550544544ae76656e75655f6f726465725f6964a3762d39aa66696c6c65645f717479cb0000000000000000b2617665726167655f66696c6c5f7072696365cb0000000000000000a66167655f6d73cdee48",
    ),
    (
        "long id",
        "Json",
        r#"{"order_client_id":"c-1","venue":"binance","symbol":"BTCUSDT","side":1,"qty":0.5,"order_type":"limit","price":59000.0,"trigger_price":null,"status":"ACCEPTED","venue_order_id":"8f14e45f-ceea-467f-a9d8-1c2b3a4d5e6f","filled_qty":0.0,"average_fill_price":0.0,"age_ms":61000}"#,
    ),
    (
        "long id",
        "Msgpack",
        "8daf6f726465725f636c69656e745f6964a3632d31a576656e7565a762696e616e6365a673796d626f6ca742544355534454a47369646501a3717479cb3fe0000000000000aa6f726465725f74797065a56c696d6974a57072696365cb40eccf0000000000ad747269676765725f7072696365c0a6737461747573a84143434550544544ae76656e75655f6f726465725f6964d92438663134653435662d636565612d343637662d613964382d316332623361346435653666aa66696c6c65645f717479cb0000000000000000b2617665726167655f66696c6c5f7072696365cb0000000000000000a66167655f6d73cdee48",
    ),
    (
        "no id",
        "Json",
        r#"{"order_client_id":"c-1","venue":"binance","symbol":"BTCUSDT","side":1,"qty":0.5,"order_type":"limit","price":59000.0,"trigger_price":null,"status":"ACCEPTED","venue_order_id":null,"filled_qty":0.0,"average_fill_price":0.0,"age_ms":61000}"#,
    ),
    (
        "no id",
        "Msgpack",
        "8daf6f726465725f636c69656e745f6964a3632d31a576656e7565a762696e616e6365a673796d626f6ca742544355534454a47369646501a3717479cb3fe0000000000000aa6f726465725f74797065a56c696d6974a57072696365cb40eccf0000000000ad747269676765725f7072696365c0a6737461747573a84143434550544544ae76656e75655f6f726465725f6964c0aa66696c6c65645f717479cb0000000000000000b2617665726167655f66696c6c5f7072696365cb0000000000000000a66167655f6d73cdee48",
    ),
];

/// **A typed venue order id writes the order row its text wrote** (ORD-9 step 2): an `OrderViewWire` with an id short
/// enough to sit inline, with one past 24 bytes and with none writes, in JSON and in msgpack, the bytes it wrote when
/// the field was a `String`, and each reads back as the row that wrote it.
#[test]
fn a_typed_venue_id_writes_the_order_row_its_text_wrote() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    let row = |id: Option<&str>| OrderViewWire {
        venue_order_id: id.map(Into::into),
        ..full_snapshot().orders.remove(0)
    };
    let mut now = Vec::new();
    for (label, row) in [
        ("id", row(Some("v-9"))),
        ("long id", row(Some("8f14e45f-ceea-467f-a9d8-1c2b3a4d5e6f"))),
        ("no id", row(None)),
    ] {
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let frame = encode_frame(codec, &row).expect("encodes");
            let read: OrderViewWire = decode_body(&frame[4..]).expect("decodes");
            assert_eq!(read, row, "{label} {codec:?}");
            let bytes = match codec {
                BodyCodec::Json => String::from_utf8(frame[4..].to_vec()).expect("JSON"),
                _ => frame[8..].iter().map(|b| format!("{b:02x}")).collect(),
            };
            now.push(format!("    ({label:?}, \"{codec:?}\", {bytes:?}),"));
        }
    }
    let pinned: Vec<String> = ORDER_ROW_VENUE_ID_BYTES
        .iter()
        .map(|(label, codec, bytes)| format!("    ({label:?}, {codec:?}, {bytes:?}),"))
        .collect();
    assert!(
        now == pinned,
        "an order row's venue order id bytes moved; they are now:\n{}",
        now.join("\n")
    );
}

/// **An order row's refusal reads its `error` ALONE** (SPEC_NO_TEXT §5): the words a producer set it from, byte for
/// byte, under the error's id; `error #<n>` for an id this build's table does not know; a row without an `error`
/// reads none.
#[test]
fn an_order_rows_refusal_reads_its_error_alone() {
    let old = vike_model::RefusalOrderDenialId::MountStopped.template();
    let row = OrderViewWire {
        status: "REJECTED".into(),
        error: Some(vike_model::RefusalOrderDenial::MountStopped.error_code().into()),
        ..full_snapshot().orders.remove(0)
    };
    assert_eq!(
        row.refusal_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some(format!("error [order.risk.mount_stopped]: {old}").as_str())
    );
    let unknown = vike_errors::ErrorCode::of(vike_errors::ErrorId(7), []);
    let newer = OrderViewWire { error: Some(unknown.into()), ..row.clone() };
    assert_eq!(
        newer.refusal_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some("error [#0000000000000007]")
    );
    let worded = OrderViewWire { error: None, ..row };
    assert_eq!(worded.refusal_words(vike_errors::HubKey::LOCAL), None);
}

/// **A not-running row's and a mount row's `error` keep their words** (`vike_errors::KeptError`): no producer sets
/// either today, and a row that carries one writes the `ErrorCode`'s bytes, still in its words after `TEXT_SLOTS` × 2
/// newer texts dropped them from this process's table, so a later producer cannot send `<evicted>` from a held row.
#[test]
fn a_not_running_rows_and_a_mount_rows_error_keep_their_words() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue, TEXT_SLOTS, TextId};
    const WORDS: &str = "the venue did not answer the login";
    let code = ErrorCode::of(ErrorId(7), [ParamValue::text(WORDS), ParamValue::Uint(3)]);
    let bytes = serde_json::to_string(&vike_errors::code_serde::Bare(&code)).expect("writes");
    let arming: ArmingNotRunningViewWire =
        serde_json::from_str(r#"{"venue":"okx","route_key":"okx","tier":"demo"}"#).expect("a row");
    let arming = ArmingNotRunningViewWire { error: Some(code.into()), ..arming };
    let mount: MountViewWire = serde_json::from_str(concat!(
        r#"{"strategy":"grid","params":"NOT RUNNING: the build failed","live":false,"venue":"","symbol":"","#,
        r#""interval":"","mount_id":"","typed_params":null,"asset_class":null}"#
    ))
    .expect("a row");
    let mount = MountViewWire { error: Some(code.into()), ..mount };
    for n in 0..TEXT_SLOTS * 2 + 1 {
        let _ = TextId::new(&format!("a newer text {n}"));
    }
    let gone = serde_json::to_string(&vike_errors::code_serde::Bare(&code)).expect("writes");
    assert!(gone.contains("<evicted>"), "the code's own text is gone: {gone}");
    for row in [serde_json::to_value(&arming), serde_json::to_value(&mount)] {
        assert_eq!(
            row.expect("writes")["error"].to_string(),
            bytes,
            "the words, as the code wrote them"
        );
    }
}

/// A frame with EVERY field the observe typed-wire spec's PR 2 typed said (§1's Rust column), each with a word this
/// build reads, plus rows that carry words it does not (a newer node's venue, tier and label).
fn typed_frame() -> CoreSnapshotWire {
    let asset = |word| vike_model::Asset::from_word(word).expect("an asset word");
    let mut w = full_snapshot();
    let block = &mut w.venues[0];
    block.account = label("SUB");
    block.route_key = Some("binance#SUB".into());
    block.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
    block.tier = Some("demo".into());
    block.contract_values = vec![ContractValueWire {
        symbol: "BTCUSD".into(),
        kind: "inverse".into(),
        per_unit: 100.0,
    }];
    block.quote_rates = vec![QuoteRateViewWire {
        currency: asset("JPY"),
        rate: 0.0066,
        as_of_ms: 1,
        stale: false,
        held: false,
    }];
    block.quote_rates_in = Some(asset("USD"));
    block.ledger_currency = Some(asset("EUR"));
    block.account_code = vike_model::orders::client_id::OrderClientIdAccountCode::parse("07");
    block.positions[0].mark_source = Some("last_trade".into());
    w.primary_currency = Some(asset("EUR"));
    w.orders[0].account = label("SUB");
    // The FSM word a node of this build writes (an older node's Debug spelling reads as the same status, and a
    // reader of this build writes the FSM word back: no node writes the Debug spelling any more).
    w.orders[0].status = "ACCEPTED".into();
    w.orders[0].data_delay = Some("delayed".into());
    w.orders[0].release = Some(OrderReleaseViewWire {
        at: 4_097_217_600_000,
        price: Some(OrderReleasePriceWire::Above(3_500.0)),
        symbol: Some("ETHUSDT".into()),
    });
    w.held_exits[0].account = label("SUB");
    w.held_exits[0].release = w.orders[0].release;
    w.held_exits[0].release_venue = Some("bybit".into());
    w.not_running = vec![ArmingNotRunningViewWire {
        venue: "kalshi".into(),
        account: Some(AccountLabel::Named(vike_marketdata::Symbol::new("main"))),
        route_key: "kalshi#main".into(),
        tier: Some("staging".into()),
        detail_error: None,
        block_word: None,
        error: None,
    }];
    w.identity = Some(HubIdentityWire {
        name: "tradehub".into(),
        strategy: "spread_maker".into(),
        params: "qty=1".into(),
        live: false,
        build: "vike 0.1.103 (abc1234)".into(),
        advertise_addr: String::new(),
        priced_venues: Some(vec!["binance".into(), "kalshi".into()]),
    });
    w
}

/// **An older client reads the typed frame as TODAY'S WORDS, in both codecs** (the observe typed-wire spec's §6 row 2:
/// "a `Before*` reader per changed type decodes the new node's names frame to today's values in both codecs"). Each
/// `Before*` is the row as a client from v0.1.102 declares it, its typed fields `String`s, and the strict request
/// types (`OrderReleaseWire`, `OrderPegWire`) where it reads a release or a peg: no key, no form moved.
#[test]
fn an_older_client_reads_every_typed_field_as_todays_words_in_both_codecs() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    #[derive(serde::Deserialize)]
    struct BeforeFrame {
        venue: String,
        symbol: String,
        venues: Vec<BeforeBlock>,
        orders: Vec<BeforeOrder>,
        held_exits: Vec<BeforeHeld>,
        bars: Vec<BeforeSeries>,
        identity: Option<BeforeIdentity>,
        not_running: Vec<BeforeNotRunning>,
        key_changed: Vec<String>,
        venue_path_up: Vec<String>,
        #[serde(default)]
        primary_currency: String,
        balance_withheld: Vec<BeforeRouteKey>,
        venue_link_down: Vec<BeforeRouteKey>,
        trade_link_down: Vec<BeforeRouteKey>,
        price_link_down: Vec<BeforeVenue>,
        core_held_stops: Vec<BeforeStop>,
        emulated_orders: Vec<BeforeEmulated>,
        reconcile: Vec<BeforeReconcile>,
        log_lines: Option<Vec<BeforeLogLines>>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeBlock {
        venue: String,
        account: Option<String>,
        route_key: String,
        symbols: Vec<String>,
        tier: Option<String>,
        contract_values: Vec<BeforeContractValue>,
        quote_rates: Vec<BeforeQuoteRate>,
        quote_rates_in: String,
        ledger_currency: String,
        account_code: Option<String>,
        positions: Vec<BeforePosition>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeContractValue {
        symbol: String,
        kind: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforeQuoteRate {
        currency: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforePosition {
        venue: String,
        symbol: String,
        position_side: String,
        mark_source: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeOrder {
        venue: String,
        account: Option<String>,
        symbol: String,
        order_type: String,
        status: String,
        data_delay: Option<String>,
        release: Option<OrderReleaseWire>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeHeld {
        venue: String,
        symbol: String,
        order_type: String,
        account: Option<String>,
        // An older client reads a held row's release WITHOUT a lenient reader: its strict type must decode it.
        release: Option<OrderReleaseWire>,
        release_venue: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeSeries {
        venue: String,
        symbol: String,
        interval: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforeIdentity {
        strategy: String,
        build: String,
        priced_venues: Option<Vec<String>>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeNotRunning {
        venue: String,
        account: Option<String>,
        route_key: String,
        tier: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeRouteKey {
        route_key: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforeVenue {
        venue: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforeStop {
        venue: String,
        symbol: String,
        account: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforeEmulated {
        venue: String,
        account: Option<String>,
        symbol: String,
        kind: String,
        peg: Option<OrderPegWire>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeReconcile {
        account: String,
        kind: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforeLogLines {
        target: String,
    }

    let frame = typed_frame();
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let body = encode_frame(codec, &frame).expect("encodes");
        let old: BeforeFrame = decode_body(&body[4..])
            .unwrap_or_else(|e| panic!("{codec:?}: a v0.1.102 client reads the frame: {e}"));
        assert_eq!((old.venue.as_str(), old.symbol.as_str()), ("binance", "BTCUSDT"), "{codec:?}");
        assert_eq!(old.primary_currency, "EUR", "{codec:?}");
        assert_eq!(old.key_changed, ["bybit#ALT"], "{codec:?}");
        assert_eq!(old.venue_path_up, ["binance"], "{codec:?}");

        let block = &old.venues[0];
        assert_eq!(
            (block.venue.as_str(), block.account.as_deref(), block.route_key.as_str()),
            ("binance", Some("SUB"), "binance#SUB"),
            "{codec:?}"
        );
        assert_eq!(block.symbols, ["BTCUSDT", "ETHUSDT"], "{codec:?}");
        assert_eq!(block.tier.as_deref(), Some("demo"), "{codec:?}");
        let value = &block.contract_values[0];
        assert_eq!(
            (value.symbol.as_str(), value.kind.as_str()),
            ("BTCUSD", "inverse"),
            "{codec:?}"
        );
        assert_eq!(block.quote_rates[0].currency, "JPY", "{codec:?}");
        assert_eq!(
            (block.quote_rates_in.as_str(), block.ledger_currency.as_str()),
            ("USD", "EUR"),
            "{codec:?}"
        );
        assert_eq!(block.account_code.as_deref(), Some("07"), "{codec:?}");
        let position = &block.positions[0];
        assert_eq!(
            (position.venue.as_str(), position.symbol.as_str(), position.position_side.as_str()),
            ("binance", "BTCUSDT", "BOTH"),
            "{codec:?}"
        );
        assert_eq!(position.mark_source.as_deref(), Some("last_trade"), "{codec:?}");

        let order = &old.orders[0];
        assert_eq!(
            (order.venue.as_str(), order.account.as_deref(), order.symbol.as_str()),
            ("binance", Some("SUB"), "BTCUSDT"),
            "{codec:?}"
        );
        assert_eq!(
            (order.order_type.as_str(), order.status.as_str(), order.data_delay.as_deref()),
            ("limit", "ACCEPTED", Some("delayed")),
            "{codec:?}"
        );
        let release = order.release.as_ref().expect("the release, by the strict request type");
        assert_eq!((release.symbol.as_deref(), release.venue.as_deref()), (Some("ETHUSDT"), None));
        let held = &old.held_exits[0];
        assert_eq!(
            (held.venue.as_str(), held.symbol.as_str(), held.order_type.as_str()),
            ("binance", "BTCUSDT", "stop"),
            "{codec:?}"
        );
        assert_eq!(held.account.as_deref(), Some("SUB"), "{codec:?}");
        assert_eq!(held.release.as_ref().map(|r| r.at), Some(4_097_217_600_000), "{codec:?}");
        assert_eq!(held.release_venue.as_deref(), Some("bybit"), "{codec:?}");

        let series = &old.bars[0];
        assert_eq!(
            (series.venue.as_str(), series.symbol.as_str(), series.interval.as_str()),
            ("binance", "BTCUSDT", "1m"),
            "{codec:?}"
        );
        let identity = old.identity.as_ref().expect("identity");
        assert_eq!(
            (identity.strategy.as_str(), identity.build.as_str()),
            ("spread_maker", "vike 0.1.103 (abc1234)"),
            "{codec:?}"
        );
        assert_eq!(
            identity.priced_venues.as_deref(),
            Some(&["binance".to_string(), "kalshi".to_string()][..]),
            "{codec:?}: a venue this build does not read is carried as given"
        );
        let stopped = &old.not_running[0];
        assert_eq!(
            (stopped.venue.as_str(), stopped.account.as_deref(), stopped.route_key.as_str()),
            ("kalshi", Some("main"), "kalshi#main"),
            "{codec:?}: a label this build's grammar refuses is carried as given"
        );
        assert_eq!(stopped.tier.as_deref(), Some("staging"), "{codec:?}");
        assert_eq!(old.balance_withheld[0].route_key, "oanda", "{codec:?}");
        assert_eq!(old.venue_link_down[0].route_key, "dukascopy", "{codec:?}");
        assert_eq!(old.trade_link_down[0].route_key, "binance", "{codec:?}");
        assert_eq!(old.price_link_down[0].venue, "bybit", "{codec:?}");
        let stop = &old.core_held_stops[0];
        assert_eq!(
            (stop.venue.as_str(), stop.symbol.as_str(), stop.account.as_str()),
            ("polymarket", "TOKEN", "polymarket"),
            "{codec:?}"
        );
        let emulated = &old.emulated_orders[0];
        assert_eq!(
            (emulated.venue.as_str(), emulated.account.as_deref(), emulated.symbol.as_str()),
            ("bybit", Some("ALT"), "BTCUSDT"),
            "{codec:?}"
        );
        assert_eq!(emulated.kind, "chase", "{codec:?}");
        assert_eq!(
            emulated.peg.as_ref().map(|p| p.anchor.as_str()),
            Some("mid"),
            "{codec:?}: the peg, by the strict request type"
        );
        let held_alert = &old.reconcile[0];
        assert_eq!(
            (held_alert.account.as_str(), held_alert.kind.as_str()),
            ("bybit", "OrphanLocalPosition"),
            "{codec:?}"
        );
        let targets: Vec<&str> =
            old.log_lines.iter().flatten().map(|row| row.target.as_str()).collect();
        assert!(targets.contains(&"panic"), "{codec:?}: {targets:?}");
    }
}

/// **The mount rows and the strategy status read as today's words too** ([`MountViewWire`], [`MountSandboxWire`],
/// [`crate::proto::SeriesKeyWire`]), in both codecs; an older node's row (no addressing key) reads as not said.
#[test]
fn an_older_client_reads_a_typed_mount_row_and_series_key_as_todays_words() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};

    #[derive(serde::Deserialize)]
    struct BeforeMount {
        strategy: String,
        venue: String,
        symbol: String,
        interval: String,
        mount_id: String,
        asset_class: Option<String>,
        #[serde(default)]
        route_key: String,
        tier: Option<String>,
        order_client_id_code: Option<String>,
        sandbox: Option<BeforeSandbox>,
    }
    #[derive(serde::Deserialize)]
    struct BeforeSandbox {
        state: String,
    }
    #[derive(serde::Deserialize)]
    struct BeforeKey {
        venue: String,
        symbol: String,
        interval: String,
    }
    let row = MountViewWire {
        order_client_id_code: vike_model::orders::client_id::OrderClientIdStrategyCode::parse(
            "00A3",
        ),
        strategy: "spread_maker".into(),
        params: "qty=1".into(),
        live: true,
        venue: Some("binance".into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: Some(vike_model::MountId::new("maker_a")),
        typed_params: None,
        asset_class: Some("CryptoPerp".into()),
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: Some("binance#ALT".into()),
        tier: Some("demo".into()),
        not_running: false,
        refused: false,
        building: false,
        sandbox: Some(MountSandboxWire { state: "restarting".into(), crashes: 2, says: None }),
        error: None,
    };
    let key = crate::proto::SeriesKeyWire {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        interval: "60t".into(),
    };
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let old: BeforeMount =
            decode_body(&encode_frame(codec, &row).expect("encodes")[4..]).expect("reads");
        assert_eq!(
            (old.strategy.as_str(), old.venue.as_str(), old.symbol.as_str(), old.interval.as_str()),
            ("spread_maker", "binance", "BTCUSDT", "1m"),
            "{codec:?}"
        );
        assert_eq!(
            (old.mount_id.as_str(), old.asset_class.as_deref(), old.route_key.as_str()),
            ("maker_a", Some("CryptoPerp"), "binance#ALT"),
            "{codec:?}"
        );
        assert_eq!(
            (old.tier.as_deref(), old.order_client_id_code.as_deref()),
            (Some("demo"), Some("00A3")),
            "{codec:?}"
        );
        assert_eq!(old.sandbox.map(|s| s.state).as_deref(), Some("restarting"), "{codec:?}");
        let old_key: BeforeKey =
            decode_body(&encode_frame(codec, &key).expect("encodes")[4..]).expect("reads");
        assert_eq!(
            (old_key.venue.as_str(), old_key.symbol.as_str(), old_key.interval.as_str()),
            ("binance", "BTCUSDT", "60t"),
            "{codec:?}"
        );
    }
    // A row from a node that predates the addressing key: the `""` it writes is not said, and re-encodes as `""`.
    let older: MountViewWire = serde_json::from_str(
        r#"{"strategy":"grid","params":"","live":false,"venue":"","symbol":"","interval":"","mount_id":""}"#,
    )
    .expect("an older node's row");
    assert_eq!(
        (older.venue, older.symbol, older.interval, older.mount_id),
        (None, None, None, None)
    );
    let json = serde_json::to_string(&older).expect("serialises");
    assert!(json.contains(r#""venue":"","symbol":"","interval":"","mount_id":"""#), "{json}");
}

/// **A newer node's words are KEPT, never read as another value, and re-encode byte for byte** (the observe typed-wire
/// spec's §4.4): a status, a tier, a price source, a position side, a contract kind, an emulation kind, a peg anchor, a
/// reconcile kind, an asset class, an interval, a sandbox state, a venue and a label this build does not read each
/// decode as `Named::Unknown` (or a label kept as itself), the frame never fails, and the bytes come back as they came.
#[test]
fn a_newer_nodes_words_are_kept_as_themselves_and_reencode_byte_for_byte() {
    fn same_bytes<T>(text: &str) -> T
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let read: T = serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(serde_json::to_string(&read).expect("serialises"), text, "the bytes it came in");
        read
    }
    let unknown = |word: &str| vike_marketdata::Symbol::new(word);

    let mut order = full_snapshot().orders.remove(0);
    order.venue = "kalshi".into();
    order.account = Some(AccountLabel::Named(unknown("sub-1")));
    order.order_type = vike_model::OrderType::from_stored("iceberg_plus");
    order.status = "SIDEWAYS".into();
    order.data_delay = Some("slow".into());
    let text = serde_json::to_string(&order).expect("serialises");
    for fragment in [
        r#""venue":"kalshi""#,
        r#""account":"sub-1""#,
        r#""order_type":"iceberg_plus""#,
        r#""status":"SIDEWAYS""#,
        r#""data_delay":"slow""#,
    ] {
        assert!(text.contains(fragment), "{fragment} in {text}");
    }
    let read: OrderViewWire = same_bytes(&text);
    assert_eq!(read.venue, Named::Unknown(unknown("kalshi")));
    assert_eq!(read.status, Named::Unknown(unknown("SIDEWAYS")), "never a terminal stand-in");
    assert_eq!(read.data_delay, Some(Named::Unknown(unknown("slow"))));
    assert!(label_unreadable(read.account.as_ref().expect("kept")), "never the default account");
    assert_eq!(read.order_type, vike_model::OrderType::Unrecognized("iceberg_plus".into()));

    let mut position = full_snapshot().positions.remove(0);
    position.position_side = "SHORTISH".into();
    position.mark_source = Some("oracle".into());
    let read: PositionViewWire = same_bytes(&serde_json::to_string(&position).expect("serialises"));
    assert_eq!(read.position_side, Named::Unknown(unknown("SHORTISH")), "never folded into BOTH");
    assert_eq!(
        read.mark_source,
        Some(Named::Unknown(unknown("oracle"))),
        "priced, by a source unnamed"
    );

    let mut block = full_snapshot().venues.remove(0);
    block.venue = "kalshi".into();
    block.route_key = Some("kalshi#main".into());
    block.tier = Some("staging".into());
    block.contract_values =
        vec![ContractValueWire { symbol: "X".into(), kind: "quadratic".into(), per_unit: 2.0 }];
    let read: VenueBlockWire = same_bytes(&serde_json::to_string(&block).expect("serialises"));
    assert_eq!(read.tier, Some(Named::Unknown(unknown("staging"))), "the tell is presence, kept");
    assert_eq!(
        read.contract_values[0].kind,
        Named::Unknown(unknown("quadratic")),
        "the row is kept"
    );
    assert!(matches!(read.route_key, Some(AccountNamed::Unknown { .. })), "kept, routing nothing");

    let mut emulated = emulated_chase();
    emulated.kind = "twap".into();
    emulated.peg = Some(OrderPegViewWire { anchor: "vwap".into(), offset: 0.5 });
    let read: OrderEmulationViewWire =
        same_bytes(&serde_json::to_string(&emulated).expect("serialises"));
    assert_eq!(read.kind, Named::Unknown(unknown("twap")), "shown as it came");
    assert_eq!(read.peg.map(|p| p.anchor), Some(Named::Unknown(unknown("vwap"))));

    let mut alert = full_snapshot().reconcile.remove(0);
    alert.kind = "NewDrift".into();
    let read: ReconcileAlertViewWire =
        same_bytes(&serde_json::to_string(&alert).expect("serialises"));
    assert_eq!(read.kind, Named::Unknown(unknown("NewDrift")));

    let read: MountViewWire = same_bytes(
        r#"{"strategy":"grid","params":"","live":false,"venue":"kalshi","symbol":"X","interval":"7q","mount_id":"m","typed_params":null,"asset_class":"Quantum","tier":"staging","sandbox":{"state":"paused"}}"#,
    );
    assert_eq!(read.interval, Some(Named::Unknown(unknown("7q"))));
    assert_eq!(read.asset_class, Some(Named::Unknown(unknown("Quantum"))));
    assert_eq!(read.tier, Some(Named::Unknown(unknown("staging"))));
    assert_eq!(read.sandbox.map(|s| s.state), Some(Named::Unknown(unknown("paused"))));
}

/// **K-1, the route-key family: every field naming an account names ONE typed key** (the observe typed-wire spec's §5):
/// an older node's block (no route key, its venue and label) answers to the same `AccountNamed` its NOT RUNNING row,
/// its link rows, `key_changed`, `venue_path_up`, a mount row, a reconcile alert and a core-held stop name it by, and a
/// key of another account never matches.
#[test]
fn k1_every_route_key_field_names_one_typed_key() {
    let mut w = full_snapshot();
    let block = &mut w.venues[0];
    block.route_key = None;
    block.account = label("SUB");
    let key = block_key(&w.venues[0]);
    assert_eq!(key, AccountNamed::from_word("binance#SUB"));
    assert_eq!(account_named(&"binance".into(), label("SUB").as_ref()), key);
    w.not_running = vec![ArmingNotRunningViewWire {
        venue: "binance".into(),
        account: label("SUB"),
        route_key: "binance#SUB".into(),
        tier: None,
        detail_error: None,
        block_word: None,
        error: None,
    }];
    assert!(w.stopped_row(&key).is_some(), "the block meets its NOT RUNNING row");
    assert!(
        w.stopped_row(&AccountNamed::from_word("binance")).is_none(),
        "another account does not"
    );
    w.trade_link_down[0].route_key = "binance#SUB".into();
    w.key_changed = vec!["binance#SUB".into()];
    w.venue_path_up = vec!["binance#SUB".into()];
    assert_eq!(w.trade_link_down[0].route_key, key);
    assert!(w.key_changed.contains(&key) && w.venue_path_up.contains(&key));
    let mount_key: Option<AccountNamed> = Some("binance#SUB".into());
    assert_eq!(mount_key.as_ref(), Some(&key), "a mount row's key");
    let alert = ReconcileAlertViewWire { account: "binance#SUB".into(), ..w.reconcile[0].clone() };
    assert_eq!(alert.account, key, "a reconcile alert's account");
    let stop = OrderEmulationViewWire {
        venue: "binance".into(),
        account: label("SUB"),
        kind: "stop".into(),
        trigger: Some(95.0),
        reduce_only: true,
        ..emulated_chase()
    }
    .as_core_held_stop()
    .expect("a core-held stop");
    assert_eq!(stop.account, key, "a core-held stop's account");
}

/// [`full_snapshot`] with every row and every `Some` a frame can carry, each identity and word of ours in it: what
/// [`every_string_on_the_observe_wire_is_user_or_venue_text`] walks.
fn every_row_frame() -> CoreSnapshotWire {
    use vike_model::{AccountTier, Asset};
    let mut w = full_snapshot();
    let block = &mut w.venues[0];
    block.account = label("ALT");
    block.route_key = Some("binance#ALT".into());
    block.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
    block.tier = Some(Named::Known(AccountTier::Demo));
    block.contract_values = vec![ContractValueWire {
        symbol: "BTCUSD.P".into(),
        kind: Named::Known(vike_model::NotionalKind::Inverse),
        per_unit: 10.0,
    }];
    block.quote_rates = vec![QuoteRateViewWire {
        currency: Asset::from_word("JPY").expect("an asset"),
        rate: 0.0066,
        as_of_ms: 1_700_000_000_000,
        stale: true,
        held: true,
    }];
    block.quote_rates_in = Asset::from_word("USD");
    block.ledger_currency = Asset::from_word("EUR");
    block.account_code = OrderClientIdAccountCode::parse("0A");
    block.order_client_id_shape =
        Some(OrderClientIdShape { account: true, u_width: 11, max_gen: 99, tag: true });
    // Every number a status can carry: a labelled route, a cause, why the account does not run, an arming's block.
    block.trading_status = Some(vike_model::TradingStatus::caused(
        Some(vike_model::accounts::account_keys::AccountRef {
            venue: Venue::Binance,
            label: AccountLabel::parse("ALT").expect("a label"),
        }),
        vike_model::TradingStatusCause::of_arming(ArmingBlock::NoCredentials)
            .expect("a block the account does not run under"),
        1_700_000_000_000,
    ));
    block.positions[0].mark_source = Some(Named::Known(vike_execution::PriceSource::Mark));
    // A leg of OURS beside the note's foreign ones: it crosses as its key (its text would be a stray).
    assert!(key("deadbeef17").is_ours(), "a session row of the table");
    w.group_notes.get_or_insert_default()[0].legs.push("deadbeef17".into());
    let release = OrderReleaseViewWire {
        at: 4_097_217_600_000,
        price: Some(OrderReleasePriceWire::Above(100_000.0)),
        symbol: Some("ETHUSDT".into()),
    };
    let order = &mut w.orders[0];
    order.account = label("ALT");
    order.data_delay = Some(Named::Known(vike_model::StreamDelay::RealTime));
    order.error = Some(said(16, "the venue said: no"));
    order.release = Some(release);
    let held = &mut w.held_exits[0];
    held.account = label("ALT");
    held.release = Some(release);
    held.waiting_says = Some(said(17, "no fresh price of ETHUSDT"));
    held.release_venue = Some(Named::Known(Venue::Bybit));
    w.identity = Some(HubIdentityWire {
        name: "the build runner".into(),
        strategy: "spread_maker".into(),
        params: "qty=1".into(),
        live: true,
        build: "v0.1.200 (abc1234)".into(),
        advertise_addr: "box-a:7879".into(),
        priced_venues: Some(vec![Named::Known(Venue::Binance)]),
    });
    w.not_running = vec![
        ArmingNotRunningViewWire {
            venue: "oanda".into(),
            account: label("FX"),
            route_key: "oanda#FX".into(),
            tier: Some(Named::Known(AccountTier::Live)),
            block_word: Some(ArmingBlock::FxMarketClosed),
            detail_error: Some(noted(
                "tradehub.adapter_start.request_failed",
                "the gatewayhub said: later",
            )),
            error: Some(said(19, "FX market closed: login at Sunday 22:00")),
        },
        ArmingNotRunningViewWire {
            venue: "okx".into(),
            account: None,
            route_key: "okx".into(),
            tier: None,
            block_word: None,
            detail_error: None,
            error: Some(wrapped(
                "tradehub.not_running.position_open",
                "account inactive",
                "BTCUSDT 0.5",
            )),
        },
        ArmingNotRunningViewWire {
            venue: "bybit".into(),
            account: None,
            route_key: "bybit".into(),
            tier: None,
            block_word: None,
            detail_error: None,
            error: Some(wrapped(
                "tradehub.not_running.restored_unmanaged",
                "restart required to start",
                "ETH 2",
            )),
        },
    ];
    w.balance_withheld[0].says =
        Some(noted("tradehub.balance_hold.said", "stated QQQQ not anchored"));
    w.trade_link_down[0].why_says = Some(noted("tradehub.link.said", "the gatewayhub is stopping"));
    w.price_link_down[0].why_says = Some(noted("tradehub.price_link.lost", "connection refused"));
    w.emulated_orders[0].child = Some(key("c-78"));
    w.emulated_orders[0].waiting_says = Some(said(20, "the account is down"));
    w.emulated_orders[0].order_client_id = Some(key("op-1"));
    w.core_held_stops[0].order_client_id = Some(key("op-2"));
    w.primary_currency = Asset::from_word("EUR");
    w.recent_notes = Some(vec![
        crate::test_support::observe_frame::recent_note(),
        crate::test_support::observe_frame::runtime_note(),
        RecentNoteWire {
            sequence: 7,
            kind: Some(vike_model::events::EventKind::AccountState.into()),
            venue: Some(Named::Known(Venue::Bybit)),
            ..RecentNoteWire::default()
        },
        RecentNoteWire {
            sequence: 8,
            lost: Some(vike_model::events::EventKind::PositionOpened.into()),
            symbol: Some("ETHUSDT".into()),
            ..RecentNoteWire::default()
        },
    ]);
    w.error = Some(crate::test_support::observe_frame::fault());
    w
}

/// A strategy status with every field a mount row can carry: a running mount and a refused one whose sandbox died.
fn every_row_status() -> StrategyStatusWire {
    let running = MountViewWire {
        order_client_id_code: OrderClientIdStrategyCode::parse("A1B2"),
        strategy: "spread_maker".into(),
        params: "qty=1".into(),
        live: true,
        venue: Some(Named::Known(Venue::Binance)),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: Some("binance__BTCUSDT__1m".into()),
        typed_params: Some(serde_json::json!({"SpreadMaker": {"qty": 1.0, "side": "both"}})),
        asset_class: Some("CryptoPerp".into()),
        latched: true,
        stopped: true,
        stop_cause: None,
        route_key: Some("binance#ALT".into()),
        tier: Some(Named::Known(vike_model::AccountTier::Demo)),
        not_running: false,
        refused: false,
        building: false,
        sandbox: Some(MountSandboxWire {
            state: Named::Known(MountSandboxState::Restarting),
            crashes: 2,
            says: Some(noted("tradehub_core.sandbox.said", "panicked at strategy.rs:10")),
        }),
        error: None,
    };
    let refused = MountViewWire {
        params: String::new(),
        error: Some(said(22, "the build failed: expected `;`")),
        not_running: true,
        refused: true,
        ..running.clone()
    };
    StrategyStatusWire {
        identity: full_status_identity(),
        effective_params: "qty=1 side=both".into(),
        mounts: vec![running, refused],
    }
}

/// A note of the catalog id `word` carrying `words` as its one `Text` param: a phrase whose producer kept words.
fn noted(word: &str, words: &str) -> vike_errors::KeptError {
    let id = vike_errors_table::entry_of_word(word).expect("the table knows it").id;
    vike_errors::ErrorCode::of(id, [vike_errors::ParamValue::text(words)]).into()
}

/// A NOT RUNNING row of `word` wrapping the words `reason` and the holdings `held` (two `Text` params).
fn wrapped(word: &str, reason: &str, held: &str) -> vike_errors::KeptError {
    let id = vike_errors_table::entry_of_word(word).expect("the table knows it").id;
    let params = [vike_errors::ParamValue::text(reason), vike_errors::ParamValue::text(held)];
    vike_errors::ErrorCode::of(id, params).into()
}

fn full_status_identity() -> HubIdentityWire {
    every_row_frame().identity.expect("the frame names its node")
}

/// **Protocol 6: every string on the observe wire is user or venue text** (the observe typed-wire spec's §6.1, its
/// first proof). A frame and a strategy status with every row and field they can carry ([`every_row_frame`],
/// [`every_row_status`]) are put on the wire as a node of this build sends them: the two self-contained replies
/// (`Response::SnapshotFrame`, `Response::StrategyStatus`) and a subscription's whole frame (`NamesOut`'s scope, as the
/// node's writer frames it). Every string value of each tree is walked, and each must be one of the allow-list's:
/// - §1's V row 7: an order's `venue_order_id`, the venue's own id;
/// - the U rows 79, 81, 83, 86 and 98: the identity's `name`, `params` and `advertise_addr`, a mount's `params`, the
///   status's `effective_params`;
/// - the declarations' own words (the reply's or the patch's `names`, by its exact path: the venue codes', the word
///   numbers', the order rows');
/// - `KeptError` text params (`params[].text`, `params[].venue`, inside a carried error and a list too): a symbol, an
///   order id, a venue's or the user's words in a twin;
/// - a mount's `typed_params` (the user's values);
/// - a FOREIGN order id's text on an order key (an operator's own id such as `op-1`, or a venue's): user or venue text,
///   which crosses inline where the spec's §2.3 declared it (PR 4's codec, `wire::codecs::order_key`); one of OUR ids
///   is its numbers (a group note's leg too, protocol 9);
/// - an empty string, an absent value as the `or_empty` codecs write it (no text).
///
/// And the DEBT rows ([`OBSERVE_TEXT_DEBT`]): text of OURS that still crosses, each named with its reason, each met by
/// the fixtures (a row nothing meets fails, so a paid debt leaves the list).
#[test]
fn every_string_on_the_observe_wire_is_user_or_venue_text() {
    use crate::observe_names::{NamesOut, process};
    use crate::proto::{Response, SnapshotPatchWire};

    let frame = every_row_frame();
    let sessions = table();
    let (tree, names) = NamesOut::new(process(), std::sync::Arc::default())
        .write(&sessions, || crate::observe_patch::whole(&frame));
    let whole = Response::SnapshotPatch(Box::new(SnapshotPatchWire {
        frame: 1,
        base: None,
        patch: tree.expect("the frame's tree"),
        names: names.map(Box::new),
    }));
    let on_the_wire = [
        ("snapshot reply", Response::SnapshotFrame(Box::new(frame))),
        ("status reply", Response::StrategyStatus(Box::new(every_row_status()))),
        ("subscription's whole frame", whole),
    ];

    const EXACT: [&str; 6] = [
        ".orders[].venue_order_id",
        ".identity.name",
        ".identity.params",
        ".identity.advertise_addr",
        ".mounts[].params",
        ".effective_params",
    ];
    const NAMES: [&str; 3] =
        [".SnapshotFrame.names.", ".StrategyStatus.names.", ".SnapshotPatch.names."];
    const ORDER_KEYS: [&str; 6] = [
        ".order_client_id",
        ".parent_order_id",
        ".arm_id",
        ".emulated_orders[].id",
        ".child",
        ".group_notes[].legs[]",
    ];
    // What a string is, by its path and the catalog word of the twin it sits in (`None` outside one).
    let judge = |path: &str, twin: Option<&str>, text: &str| -> Result<Option<&'static str>, ()> {
        if let Some((key, _)) = OBSERVE_TEXT_DEBT.iter().find(|(key, _)| {
            if key.starts_with('.') { path.contains(key) } else { twin == Some(*key) }
        }) {
            return Ok(Some(key));
        }
        let allowed = text.is_empty()
            || EXACT.iter().any(|suffix| path.ends_with(suffix))
            || NAMES.iter().any(|prefix| path.starts_with(prefix))
            || path.contains(".typed_params")
            || (path.contains(".params[]")
                && (path.ends_with(".text") || path.ends_with(".venue")))
            // msgpack's form of a param, `[kind code, value]` (`vike_errors`' `param_wire`): a text kind's value
            || path.ends_with(".params[][]")
            || (ORDER_KEYS.iter().any(|suffix| path.ends_with(suffix))
                && !sessions.parse(text).is_ours());
        if allowed { Ok(None) } else { Err(()) }
    };
    type Judge<'a> = dyn Fn(&str, Option<&str>, &str) -> Result<Option<&'static str>, ()> + 'a;
    fn walk(
        value: &serde_json::Value,
        path: String,
        twin: Option<&str>,
        judge: &Judge<'_>,
        strays: &mut Vec<String>,
        debts: &mut std::collections::BTreeSet<&'static str>,
    ) {
        match value {
            serde_json::Value::String(text) => match judge(&path, twin, text) {
                Ok(debt) => debts.extend(debt),
                Err(()) => strays.push(format!("{path} = {text:?}")),
            },
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item, format!("{path}[]"), twin, judge, strays, debts);
                }
            }
            serde_json::Value::Object(fields) => {
                // A twin (`{id, params}`): its strings are judged by its catalog word.
                let word = fields
                    .get("id")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|_| fields.contains_key("params"))
                    .and_then(|id| {
                        vike_errors_table::entry_of(
                            vike_errors::HubKey::LOCAL,
                            vike_errors::ErrorId(id),
                        )
                    })
                    .map(|entry| entry.word);
                for (key, item) in fields {
                    walk(item, format!("{path}.{key}"), word.or(twin), judge, strays, debts);
                }
            }
            _ => {}
        }
    }
    let mut met = std::collections::BTreeSet::new();
    for (what, response) in on_the_wire {
        // The bytes a node sends, in both session forms, read back as the tree a reader walks.
        for codec in [
            vike_hub_protocol::frame::BodyCodec::Json,
            vike_hub_protocol::frame::BodyCodec::Msgpack,
        ] {
            let body = vike_hub_protocol::frame::encode_frame(codec, &response).expect("encodes")
                [4..]
                .to_vec();
            let tree: serde_json::Value =
                vike_hub_protocol::frame::decode_body(&body).expect("a tree in either form");
            let mut strays = Vec::new();
            walk(&tree, String::new(), None, &judge, &mut strays, &mut met);
            assert!(
                strays.is_empty(),
                "{what} ({codec:?}) carries text that is no user's or venue's: {strays:#?}"
            );
        }
    }
    let listed: std::collections::BTreeSet<&str> =
        OBSERVE_TEXT_DEBT.iter().map(|(key, _)| *key).collect();
    assert_eq!(met, listed, "a DEBT row the fixtures no longer meet is paid: take it off the list");
}

/// **The text of OURS the observe wire still carries** (protocol 6's DEBT list, the way the other wires' guards list
/// theirs: `vike_hub_protocol`'s `wire_text`): a path (`.`-led) or the catalog word of the twin whose `Text` params
/// carry it, and why it is still text. [`every_string_on_the_observe_wire_is_user_or_venue_text`] allows exactly these
/// beside the user's and the venue's text, and fails on a row nothing meets.
const OBSERVE_TEXT_DEBT: [(&str, &str); 8] = [
    (
        ".group_notes[].refusal",
        "a whole refusal's params are `vike_model::RefusalOrderGroup`'s own serde (the note's group, verdict, venue \
         and legs are numbers since protocol 9): the account or the id the sender wrote, and the reason or the rule \
         another crate words (the venue capability row's, the list builder's), text until those rules have catalog \
         ids of their own",
    ),
    (
        "tradehub.link.said",
        "a link's words that carry no catalog id of their own (the lease's closed reason, the gatewayhub's words): a \
         typed note per producer is owed",
    ),
    (
        "tradehub.price_link.lost",
        "the dial's words (`vike_market_stream`'s `StreamLinkReading::Lost`) carry no ids: owed with the stream's notes",
    ),
    (
        "tradehub.balance_hold.said",
        "a held balance the gate's catalog cannot say (a currency word past an `Asset`'s length): the gate's words",
    ),
    (
        "tradehub_core.sandbox.said",
        "a sandbox death the supervisor's catalog names no closer: its words",
    ),
    (
        "tradehub.adapter_start.request_failed",
        "the gatewayhub's or a bridge's words for a refused start: the lease frames carry no code yet",
    ),
    (
        "tradehub.not_running.position_open",
        "the row it wraps rides as its words (`NotRunningWrapped`), not as a nested note",
    ),
    (
        "tradehub.not_running.restored_unmanaged",
        "the row it wraps rides as its words (`NotRunningWrapped`), not as a nested note",
    ),
];

/// One trading status through its field codec, alone in a tree: what the numbered form's byte pins write and read.
#[derive(serde::Serialize, serde::Deserialize)]
struct StatusAlone {
    #[serde(default, with = "codecs::status_numbered")]
    status: Option<vike_model::TradingStatus>,
}

/// The group notes through their field codec, alone in a tree.
#[derive(serde::Serialize, serde::Deserialize)]
struct NotesAlone {
    #[serde(default, with = "codecs::notes_numbered")]
    notes: Option<Vec<vike_model::OrderGroupNote>>,
}

/// `value`'s tree as a numbered writer over a FRESH word table makes it (its words numbered from 1 in the order it
/// names them, its order keys the test table's), and what it declared.
fn numbered_tree<T: serde::Serialize>(
    value: &T,
) -> (serde_json::Value, crate::proto::ObserveNamesWire) {
    let (tree, names) = crate::observe_names::NamesOut::new(7, std::sync::Arc::default())
        .write(&table(), || serde_json::to_value(value));
    (tree.expect("a tree"), names.expect("a fresh writer's declaration is due"))
}

/// `tree` as a fresh numbered reader told `names` reads it.
fn read_numbered<T: serde::de::DeserializeOwned>(
    tree: &serde_json::Value,
    names: crate::proto::ObserveNamesWire,
) -> T {
    let mut reader = crate::observe_names::NamesIn::default();
    reader.take(names).expect("the declaration is taken");
    reader.read(|| T::deserialize(tree)).expect("no violation").expect("the tree decodes")
}

/// **Protocol 9: a trading status crosses as numbers, byte for byte these, and reads back as its words read.** The
/// route is an account's pair, the state its word's number, the cause its place with the not-running reason's place and
/// the arming block's number beside it: nothing of it is a word but in the declaration. A number this build does not
/// declare is read as the word it does not know was (the words form's cases, one for one:
/// `the_trading_status_is_additive_and_a_cause_this_build_cannot_name_keeps_its_state`): the state kept and the cause
/// `Unknown`, or not said for a cause off its step, never a failed frame.
#[test]
fn a_trading_status_crosses_as_numbers() {
    use vike_model::accounts::account_keys::AccountRef;
    use vike_model::{TradingStatus, TradingStatusCause};

    let not_running = TradingStatusCause::of_arming(ArmingBlock::NoCredentials)
        .expect("a block the account does not run under");
    let status = TradingStatus::caused(
        AccountRef::from_word("binance#ALT").ok(),
        not_running,
        1_700_000_000_000,
    );
    let (tree, names) = numbered_tree(&StatusAlone { status: Some(status) });
    assert_eq!(
        tree.to_string(),
        r#"{"status":{"block":3,"cause":12,"not_running":0,"route":[1,1],"since_ms":1700000000000,"state":2}}"#
    );
    assert_eq!(names.venues, [(1, "binance".to_string())]);
    assert_eq!(
        names.words,
        [(1, "ALT".to_string()), (2, "halted".to_string()), (3, "no_credentials".to_string())]
    );
    assert_eq!(read_numbered::<StatusAlone>(&tree, names).status, Some(status));

    let active = TradingStatus::active(None, 5);
    let (tree, names) = numbered_tree(&StatusAlone { status: Some(active) });
    assert_eq!(tree.to_string(), r#"{"status":{"since_ms":5,"state":1}}"#);
    assert_eq!(names.words, [(1, "active".to_string())]);
    assert_eq!(read_numbered::<StatusAlone>(&tree, names).status, Some(active));

    let told = || crate::proto::ObserveNamesWire {
        process: Some(7),
        venues: vec![(200, "a-venue-from-a-newer-node".to_string())],
        words: vec![
            (1, "halted".to_string()),
            (2, "reducing".to_string()),
            (3, "active".to_string()),
            (4, "orders_held".to_string()),
            (5, "a_block_from_a_newer_node".to_string()),
        ],
        orders: Default::default(),
    };
    let read = |status: serde_json::Value| {
        read_numbered::<StatusAlone>(&serde_json::json!({ "status": status }), told()).status
    };
    let said = |status: serde_json::Value| read(status).map(|said| (said.state(), said.cause()));
    let unknown = |state| Some((state, Some(TradingStatusCause::Unknown)));
    // A NEWER node's cause, without and with a reason beside it, a newer reason, a block under which the account RUNS
    // named as why it does not, and a not-running cause that names no reason: the STATE is kept, its cause `Unknown`.
    for (status, state) in [
        (serde_json::json!({"state": 1, "cause": 99, "since_ms": 1}), TradingState::Halted),
        (
            serde_json::json!({"state": 2, "cause": 99, "not_running": 7, "since_ms": 1}),
            TradingState::Reducing,
        ),
        (
            serde_json::json!({"state": 1, "cause": 12, "not_running": 99, "since_ms": 1}),
            TradingState::Halted,
        ),
        (
            serde_json::json!({"state": 1, "cause": 12, "not_running": 0, "block": 4, "since_ms": 1}),
            TradingState::Halted,
        ),
        (serde_json::json!({"state": 1, "cause": 12, "since_ms": 1}), TradingState::Halted),
    ] {
        assert_eq!(said(status.clone()), unknown(state), "{status}");
    }
    // A newer block WORD reads as `ArmingBlock::AdapterFailed`, the model's rule.
    assert_eq!(
        said(
            serde_json::json!({"state": 1, "cause": 12, "not_running": 0, "block": 5, "since_ms": 1})
        ),
        Some((TradingState::Halted, TradingStatusCause::of_arming(ArmingBlock::AdapterFailed)))
    );
    // A cause off its step (`Active` with a cause, the reconcile wait at `Halted`), no cause at a step that is not
    // `Active`, and a shape this build does not know: not said, never a guess.
    for status in [
        serde_json::json!({"state": 3, "cause": 9, "since_ms": 1}),
        serde_json::json!({"state": 1, "cause": 17, "since_ms": 1}),
        serde_json::json!({"state": 1, "since_ms": 1}),
        serde_json::json!({"since_ms": 1}),
        serde_json::json!(7),
    ] {
        assert_eq!(read(status.clone()), None, "{status}");
    }
    // A route on a venue this build cannot name is no route, and the status is still said.
    assert_eq!(
        read(serde_json::json!({"route": [200, 0], "state": 3, "since_ms": 1})),
        Some(TradingStatus::active(None, 1))
    );
}

/// **Every place a trading status says is pinned** (`wire::codecs`' `Place`: a place is the variant's index in its
/// declaration and is for good). The cause's is the sandbox pipe's index and the strategy ABI's code less one
/// (`crates/vike-tradehub-core/src/remote_strategy/protocol/codes.rs`'s `TradingStatusCause` form,
/// `crates/vike-rust-strategy/src/abi.rs`'s `TRADING_CAUSE_UNKNOWN`), the not-running reason's likewise
/// (`crates/vike-rust-strategy/src/abi.rs`'s `TRADING_NOT_RUNNING_UNKNOWN`). ⚠ A variant the model gains is APPENDED:
/// one inserted or reordered moves a number every observer of an older build reads as another cause.
#[test]
fn every_place_of_a_trading_status_is_pinned() {
    use vike_model::NotRunningReason as R;
    use vike_model::TradingStatusCause as C;

    // No `_` arm: a variant added to the model does not compile here until it is given the NEXT place.
    fn cause_place(cause: C) -> u64 {
        match cause {
            C::Operator => 0,
            C::OperatorAccount => 1,
            C::AccountHold => 2,
            C::Restored => 3,
            C::SilenceDeadman => 4,
            C::LinkDeadman => 5,
            C::Fault => 6,
            C::JournalFence => 7,
            C::DrawdownLatch => 8,
            C::HaltFile => 9,
            C::GatewayLinkDown => 10,
            C::VenueLinkDown => 11,
            C::AccountNotRunning(_) => 12,
            C::OrdersHeld => 13,
            C::AccountStopped => 14,
            C::MountBudgetLatch => 15,
            C::AwaitingFirstBalance => 16,
            C::AwaitingReconcile => 17,
            C::Unknown => 18,
        }
    }
    fn reason_place(reason: R) -> u64 {
        match reason {
            R::Arming(_) => 0,
            R::RestartRequired => 1,
            R::Restarting => 2,
            R::LaneTwinGone => 3,
            R::RestoredWithoutAccount => 4,
            R::Unknown => 5,
        }
    }
    let reasons = [
        R::Arming(vike_model::NotRunningBlock::ACCOUNT_INACTIVE),
        R::RestartRequired,
        R::Restarting,
        R::LaneTwinGone,
        R::RestoredWithoutAccount,
        R::Unknown,
    ];
    let causes = [
        C::Operator,
        C::OperatorAccount,
        C::AccountHold,
        C::Restored,
        C::SilenceDeadman,
        C::LinkDeadman,
        C::Fault,
        C::JournalFence,
        C::DrawdownLatch,
        C::HaltFile,
        C::GatewayLinkDown,
        C::VenueLinkDown,
        C::OrdersHeld,
        C::AccountStopped,
        C::MountBudgetLatch,
        C::AwaitingFirstBalance,
        C::AwaitingReconcile,
        C::Unknown,
    ];
    let mut cause_places = std::collections::BTreeSet::new();
    let mut reason_places = std::collections::BTreeSet::new();
    for cause in causes.into_iter().chain(reasons.map(C::AccountNotRunning)) {
        let status = vike_model::TradingStatus::caused(None, cause, 0);
        let (tree, names) = numbered_tree(&StatusAlone { status: Some(status) });
        let said = &tree["status"];
        assert_eq!(said["cause"], cause_place(cause), "{cause:?}: {said}");
        cause_places.insert(cause_place(cause));
        match cause {
            C::AccountNotRunning(reason) => {
                assert_eq!(said["not_running"], reason_place(reason), "{reason:?}: {said}");
                assert_eq!(
                    said.get("block").is_some(),
                    matches!(reason, R::Arming(_)),
                    "only an arming names its block: {said}"
                );
                reason_places.insert(reason_place(reason));
            }
            _ => assert!(
                said.get("not_running").is_none() && said.get("block").is_none(),
                "{cause:?}: {said}"
            ),
        }
        assert_eq!(
            read_numbered::<StatusAlone>(&tree, names).status,
            Some(status),
            "{cause:?} reads back"
        );
    }
    assert!(cause_places.into_iter().eq(0..=18), "every cause, each at its own place");
    assert!(reason_places.into_iter().eq(0..=5), "every reason, each at its own place");
}

/// **Protocol 9: a group note crosses as numbers, byte for byte these, and reads back as its words read.** Its group
/// and its verdict are their places, a whole refusal's cause `[place, params]`, its venue its code, a leg of OURS its
/// key and a foreign one its text; the refusal's params stay text (`OBSERVE_TEXT_DEBT`'s row). A note this build
/// cannot read is left out, the frame and the notes beside it read, as in the words form
/// (`the_group_notes_are_additive_and_old_and_new_observers_read_each_other`).
#[test]
fn a_group_note_crosses_as_numbers() {
    let note = crate::test_support::observe_frame::group_note();
    let (tree, names) = numbered_tree(&NotesAlone { notes: Some(vec![note.clone()]) });
    assert_eq!(
        tree.to_string(),
        r#"{"notes":[{"group":0,"legs":["e1","s1","t1"],"refusal":[6,{"leg":1,"reason":"REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig"}],"sequence":3,"venue":6,"verdict":0}]}"#
    );
    assert_eq!(names.venues, [(6, "ig".to_string())]);
    assert!(names.words.is_empty(), "no word of ours crosses: {names:?}");
    assert_eq!(read_numbered::<NotesAlone>(&tree, names.clone()).notes, Some(vec![note.clone()]));

    // A held leg of OURS: its key (the lease's five numbers, its session row declared), never its text.
    assert!(key("deadbeef17").is_ours(), "a session row of the table");
    let held = vike_model::OrderGroupNote {
        sequence: 4,
        group: vike_model::OrderGroupKind::OrderList,
        verdict: vike_model::OrderGroupVerdict::LegHeld,
        venue: Venue::Binance,
        legs: vec!["deadbeef17".into()],
    };
    let (held_tree, held_names) = numbered_tree(&NotesAlone { notes: Some(vec![held.clone()]) });
    let said = &held_tree["notes"][0];
    assert_eq!(said["group"], 1, "an order list: {said}");
    assert_eq!(said["verdict"], 1, "a held leg: {said}");
    assert_eq!(said["venue"], 1, "binance is its code: {said}");
    assert!(said.get("refusal").is_none(), "a held leg names no refusal: {said}");
    assert_eq!(
        said["legs"][0].as_array().map(Vec::len),
        Some(5),
        "a leg of ours is its key: {said}"
    );
    assert!(!held_names.orders.rows.is_empty(), "its session row is declared: {held_names:?}");
    assert_eq!(read_numbered::<NotesAlone>(&held_tree, held_names).notes, Some(vec![held]));

    // A newer node's verdict, a refusal of a newer node, a venue this build cannot name and a verdict at a place that
    // is not its own: each is left out, and the note among them is read.
    let good = tree["notes"][0].clone();
    let with = |key: &str, value: serde_json::Value| {
        let mut changed = good.clone();
        changed[key] = value;
        changed
    };
    let frame = serde_json::json!({"notes": [
        with("verdict", 9.into()),
        with("refusal", serde_json::json!([99, {}])),
        good.clone(),
        with("venue", 200.into()),
        with("verdict", 1.into()),
    ]});
    let mut told = names;
    told.venues.push((200, "a-venue-from-a-newer-node".to_string()));
    assert_eq!(read_numbered::<NotesAlone>(&frame, told).notes, Some(vec![note]));
}

/// **Every place a group note says is pinned** (`wire::codecs`' `Place`): the group's, the verdict's and a whole
/// refusal's, each variant read back whole with its params. ⚠ A variant the model gains is APPENDED.
#[test]
fn every_place_of_a_group_note_is_pinned() {
    use vike_model::OrderGroupKind as G;
    use vike_model::OrderGroupVerdict as V;
    use vike_model::RefusalOrderGroup as F;

    // No `_` arm in any of the three: a variant added to the model does not compile here until it is given the NEXT
    // place.
    fn group_place(group: G) -> u64 {
        match group {
            G::Bracket => 0,
            G::OrderList => 1,
        }
    }
    fn verdict_place(verdict: &V) -> u64 {
        match verdict {
            V::RefusedWhole { .. } => 0,
            V::LegHeld => 1,
        }
    }
    fn refusal_place(refusal: &F) -> u64 {
        match refusal {
            F::AccountNotHeld { .. } => 0,
            F::AccountNotRunning { .. } => 1,
            F::AccountAmbiguous { .. } => 2,
            F::BrokenList { .. } => 3,
            F::NotAStem { .. } => 4,
            F::OrderIdInUse { .. } => 5,
            F::LegRefused { .. } => 6,
            F::ListRefused { .. } => 7,
        }
    }
    let note = |group, verdict| vike_model::OrderGroupNote {
        sequence: 1,
        group,
        verdict,
        venue: Venue::Binance,
        legs: Vec::new(),
    };
    let mut notes: Vec<vike_model::OrderGroupNote> = [
        F::AccountNotHeld { account: "ALT".into() },
        F::AccountNotRunning { account: "ALT".into(), reason: "account inactive".into() },
        F::AccountAmbiguous { accounts: vec!["bybit".into(), "bybit#ALT".into()] },
        F::BrokenList { rule: "an OCO needs two legs".into() },
        F::NotAStem { order_client_id: "op-1".into() },
        F::OrderIdInUse { order_client_id: "op-2".into() },
        F::LegRefused { leg: 1, reason: "REDUCE_ONLY_UNSUPPORTED".into() },
        F::ListRefused { reason: "OCO_UNSUPPORTED".into() },
    ]
    .into_iter()
    .map(|refusal| note(G::Bracket, V::RefusedWhole { refusal }))
    .collect();
    notes.push(note(G::OrderList, V::LegHeld));
    let (tree, names) = numbered_tree(&NotesAlone { notes: Some(notes.clone()) });
    let said = tree["notes"].as_array().expect("a list");
    assert_eq!(said.len(), notes.len());
    let mut refusal_places = std::collections::BTreeSet::new();
    for (said, note) in said.iter().zip(&notes) {
        assert_eq!(said["group"], group_place(note.group), "{note:?}: {said}");
        assert_eq!(said["verdict"], verdict_place(&note.verdict), "{note:?}: {said}");
        match &note.verdict {
            V::RefusedWhole { refusal } => {
                assert_eq!(said["refusal"][0], refusal_place(refusal), "{note:?}: {said}");
                refusal_places.insert(refusal_place(refusal));
            }
            V::LegHeld => assert!(said.get("refusal").is_none(), "{said}"),
        }
    }
    assert!(refusal_places.into_iter().eq(0..=7), "every refusal, each at its own place");
    assert_eq!(
        read_numbered::<NotesAlone>(&tree, names).notes,
        Some(notes),
        "each reads back whole"
    );
}
