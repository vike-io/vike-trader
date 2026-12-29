use super::*;
use vike_model::{ConditionalIntent, OrderRequest, Venue};
use vike_order_sessions::test_support::key;

#[test]
fn order_intent_serde_roundtrips_each_variant() {
    vike_order_sessions::test_support::in_table(|| {
        let req = || {
            Box::new(OrderRequest {
                order_client_id: key("c"),
                venue: vike_model::Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: 1,
                qty: 1.0,
                order_type: vike_model::OrderType::Market,
                ..Default::default()
            })
        };
        let variants = vec![
            OrderIntent::Submit(req()),
            OrderIntent::Cancel(key("c")),
            OrderIntent::Modify {
                order_client_id: key("c"),
                new_qty: Some(2.0),
                new_price: None,
                new_trigger_price: None,
            },
            OrderIntent::Modify {
                order_client_id: key("c"),
                new_qty: None,
                new_price: Some(99.0),
                new_trigger_price: Some(100.0),
            },
            OrderIntent::Confirm(key("c")),
            OrderIntent::MassCancel { venue: None, symbol: None, account: None },
            OrderIntent::Flatten { venue: Venue::Sim, symbol: "BTCUSDT".into(), account: None },
            // The three reducing verbs NAMING an account — a label, and the DEFAULT account,
            // whose representation is the one `AccountLabel`'s own `Serialize` refuses.
            OrderIntent::MassCancel {
                venue: Some(Venue::Sim),
                symbol: None,
                account: Some(vike_model::accounts::account_keys::AccountLabel::Named(
                    "ALT".into(),
                )),
            },
            OrderIntent::Flatten {
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
            },
            OrderIntent::MarketExit { venue: None, account: None },
            OrderIntent::MarketExit {
                venue: Some(Venue::Sim),
                account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
            },
            OrderIntent::ArmConditional(ConditionalIntent {
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: -1,
                qty: 1.0,
                price: Some(90.0),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            }),
            OrderIntent::DisarmConditional { arm_id: key("cafef00da0") },
            OrderIntent::SubmitBatch(vec![*req()]),
            OrderIntent::CancelBatch(vec![key("c"), key("d")]),
            OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
                venue: vike_model::Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: 1,
                qty: 2.0,
                entry_price: Some(100.0),
                stop_loss: 95.0,
                take_profit: 110.0,
                account: None,
                order_client_id: None,
            })),
            OrderIntent::Combo(Box::new(vike_model::OrderCombo {
                venue: vike_model::Venue::Deribit,
                side: 1,
                qty: 2.0,
                legs: vec![
                    vike_model::OrderComboLeg {
                        symbol: "BTC-27MAR26-100000-C".into(),
                        ratio: 1,
                        limit: None,
                    },
                    vike_model::OrderComboLeg {
                        symbol: "BTC-27MAR26-120000-C".into(),
                        ratio: -1,
                        limit: None,
                    },
                ],
                // a CREDIT combo: the signed net limit is NEGATIVE and must survive the trip
                net_limit: Some(-0.0125),
                time_in_force: vike_model::TimeInForce::Gtc,
                account: None,
                order_client_id: None,
            })),
            // a combo priced by its legs, on a named account, under the id its sender minted
            OrderIntent::Combo(Box::new(vike_model::OrderCombo {
                venue: vike_model::Venue::Deribit,
                side: -1,
                qty: 1.0,
                legs: vec![
                    vike_model::OrderComboLeg { symbol: "A".into(), ratio: 1, limit: Some(0.03) },
                    vike_model::OrderComboLeg { symbol: "B".into(), ratio: -1, limit: Some(0.01) },
                ],
                net_limit: None,
                time_in_force: vike_model::TimeInForce::Gtc,
                account: Some(vike_model::accounts::account_keys::AccountLabel::Named(
                    "ALT".into(),
                )),
                order_client_id: Some(key("c1combo")),
            })),
            OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
                venue: vike_model::Venue::Ibkr,
                symbol: "AAPL 20261218C200".into(),
                qty: 1.0,
                account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
            })),
            OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
                label: "basket".into(),
                id: vike_model::OrderStrategyId::new(3),
                legs: vec![
                    vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.4 },
                    vike_model::RebalanceLeg { leg: "ETHUSDT".into(), weight: -0.1 },
                ],
                options: vike_model::RebalanceOptions { buffer: Some(0.005), min_order: 0.001 },
            })),
            OrderIntent::OrderList(Box::new(
                vike_model::build_ladder(&vike_model::LadderSpec {
                    venue: vike_model::Venue::Sim,
                    symbol: "BTCUSDT".into(),
                    side: 1,
                    qty: 2.0,
                    entry_price: Some(100.0),
                    stop_loss: 95.0,
                    targets: vec![
                        vike_model::LadderTarget { price: 105.0, qty: 1.0 },
                        vike_model::LadderTarget { price: 110.0, qty: 1.0 },
                    ],
                    account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
                })
                .unwrap(),
            )),
        ];
        for v in variants {
            let js = serde_json::to_string(&v).unwrap();
            let back: OrderIntent = serde_json::from_str(&js).unwrap();
            assert_eq!(format!("{v:?}"), format!("{back:?}"));
        }
    })
}

/// ⚠ **An account-LESS reducing intent serialises to EXACTLY the bytes it had before the field
/// existed, and those bytes still read back.** This intent is journaled inside every
/// `Ingest::Command` write-ahead record, so the two directions are two different promises: a
/// journal a NEW binary writes must not move (the bit-parity fixtures and every golden suite
/// hash it), and one an OLD binary wrote must still replay. The literals below are the
/// pre-field spelling, written out rather than derived, because deriving them from today's
/// type would compare the serializer with itself.
#[test]
fn an_account_less_reducing_intent_is_byte_identical_to_the_pre_field_journal() {
    let pinned = [
        (
            OrderIntent::MassCancel { venue: None, symbol: None, account: None },
            r#"{"MassCancel":{"venue":null,"symbol":null}}"#,
        ),
        (
            OrderIntent::Flatten { venue: Venue::Sim, symbol: "BTCUSDT".into(), account: None },
            r#"{"Flatten":{"venue":"sim","symbol":"BTCUSDT"}}"#,
        ),
        (
            OrderIntent::MarketExit { venue: Some(Venue::Sim), account: None },
            r#"{"MarketExit":{"venue":"sim"}}"#,
        ),
    ];
    for (intent, bytes) in pinned {
        assert_eq!(serde_json::to_string(&intent).unwrap(), bytes, "a new journal moved");
        let old: OrderIntent = serde_json::from_str(bytes).unwrap();
        assert_eq!(format!("{old:?}"), format!("{intent:?}"), "an old journal misreads");
    }
}

/// A venue word this build does not know is a DECODE REFUSAL, in every intent that names one: never
/// read as some other venue, never as no venue (which, on a mass cancel or an exit, is the widest reach).
#[test]
fn an_unknown_venue_word_is_a_decode_refusal() {
    for bytes in [
        r#"{"MassCancel":{"venue":"other","symbol":null}}"#,
        r#"{"Flatten":{"venue":"Binance","symbol":"BTCUSDT"}}"#,
        r#"{"MarketExit":{"venue":"other"}}"#,
        r#"{"ArmConditional":{"venue":"other","symbol":"BTCUSDT","side":-1,"qty":1.0,"price":90.0,"trail":null}}"#,
    ] {
        let err = serde_json::from_str::<OrderIntent>(bytes).expect_err(bytes).to_string();
        assert!(err.contains("unknown variant"), "{bytes}: {err}");
    }
}

/// The trigger-modify pin, the same two promises: a modify that moves no trigger journals EXACTLY the
/// pre-field bytes (written out), an old record replays with no trigger, and a trigger modify
/// carries the key last.
#[test]
fn a_modify_with_no_trigger_price_is_byte_identical_to_the_pre_field_journal() {
    vike_order_sessions::test_support::in_table(|| {
        let plain = OrderIntent::Modify {
            order_client_id: key("c"),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        };
        let bytes = r#"{"Modify":{"order_client_id":"c","new_qty":2.0,"new_price":null}}"#;
        assert_eq!(serde_json::to_string(&plain).unwrap(), bytes, "a new journal moved");
        let old: OrderIntent = serde_json::from_str(bytes).unwrap();
        assert_eq!(format!("{old:?}"), format!("{plain:?}"), "an old journal misreads");

        let trigger = OrderIntent::Modify {
            order_client_id: key("c"),
            new_qty: None,
            new_price: None,
            new_trigger_price: Some(95.5),
        };
        assert_eq!(
            serde_json::to_string(&trigger).unwrap(),
            r#"{"Modify":{"order_client_id":"c","new_qty":null,"new_price":null,"new_trigger_price":95.5}}"#
        );
    })
}

/// **Every id an intent names by key is written as the text it was before it was a key**: a
/// cancel's, a batch's, a confirm's, a disarm's arm, a bracket's stem, a list leg's and a combo's, each pinned as
/// the literal its `OrderClientId` / `String` wrote, and each read back to the same key in the same table.
#[test]
fn an_id_named_by_key_writes_the_text_it_wrote_as_text() {
    vike_order_sessions::test_support::in_table(|| {
        let pinned = [
            (OrderIntent::Cancel(key("c")), r#"{"Cancel":"c"}"#),
            (
                OrderIntent::CancelBatch(vec![key("c"), key("EXT-9")]),
                r#"{"CancelBatch":["c","EXT-9"]}"#,
            ),
            (OrderIntent::Confirm(key("c")), r#"{"Confirm":"c"}"#),
            (
                OrderIntent::DisarmConditional { arm_id: key("cafef00da0") },
                r#"{"DisarmConditional":{"arm_id":"cafef00da0"}}"#,
            ),
        ];
        for (intent, bytes) in pinned {
            assert_eq!(serde_json::to_string(&intent).unwrap(), bytes, "a new journal moved");
            let back: OrderIntent = serde_json::from_str(bytes).unwrap();
            assert_eq!(format!("{back:?}"), format!("{intent:?}"), "an old journal misreads");
        }
        // the group ids, each the last field its struct writes
        let bracket = OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: Some(key("bracket-stem")),
        }));
        let mut list = vike_model::build_ladder(&vike_model::LadderSpec {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            targets: vec![vike_model::LadderTarget { price: 105.0, qty: 2.0 }],
            account: None,
        })
        .unwrap();
        for (i, leg) in list.legs.iter_mut().enumerate() {
            leg.order_client_id = Some(key(&format!("leg-{i}")));
        }
        let combo = OrderIntent::Combo(Box::new(vike_model::OrderCombo {
            venue: vike_model::Venue::Deribit,
            side: 1,
            qty: 1.0,
            legs: vec![
                vike_model::OrderComboLeg { symbol: "A".into(), ratio: 1, limit: None },
                vike_model::OrderComboLeg { symbol: "B".into(), ratio: -1, limit: None },
            ],
            net_limit: Some(0.01),
            time_in_force: vike_model::TimeInForce::Gtc,
            account: None,
            order_client_id: Some(key("c1combo")),
        }));
        for (intent, said) in [
            (bracket, vec![r#""order_client_id":"bracket-stem"}"#]),
            (
                OrderIntent::OrderList(Box::new(list)),
                vec![r#""order_client_id":"leg-0"}"#, r#""order_client_id":"leg-1"}"#],
            ),
            (combo, vec![r#""order_client_id":"c1combo"}"#]),
        ] {
            let js = serde_json::to_string(&intent).unwrap();
            for text in said {
                assert!(js.contains(text), "{text} in {js}");
            }
            let back: OrderIntent = serde_json::from_str(&js).unwrap();
            assert_eq!(format!("{back:?}"), format!("{intent:?}"));
        }
    })
}

/// …and a NAMED account is carried in the representation `vike_model::OrderRequest::account`
/// uses, `DEFAULT` included — the value `AccountLabel`'s own `Serialize` REFUSES (which would
/// panic the fold thread's journal writer; `wire_account_option`'s module doc), so it is asserted
/// as the literal string rather than trusted to the round-trip above.
#[test]
fn a_reducing_intent_naming_the_default_account_journals_as_the_wire_spelling() {
    let intent = OrderIntent::MarketExit {
        venue: Some(Venue::Binance),
        account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
    };
    let js = serde_json::to_string(&intent).expect("DEFAULT must be representable");
    assert_eq!(js, r#"{"MarketExit":{"venue":"binance","account":"DEFAULT"}}"#);
    let back: OrderIntent = serde_json::from_str(&js).unwrap();
    assert_eq!(format!("{back:?}"), format!("{intent:?}"));
}

#[test]
fn command_order_wraps_intent() {
    vike_order_sessions::test_support::in_table(|| {
        let c = Command::Order(OrderIntent::Cancel(key("c")));
        let js = serde_json::to_string(&c).unwrap();
        assert!(js.contains("Order"), "externally-tagged: {js}");
        let back: Command = serde_json::from_str(&js).unwrap();
        assert_eq!(format!("{c:?}"), format!("{back:?}"));
    })
}
