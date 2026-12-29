#![cfg(feature = "trade")]
//! **R9 - event fidelity: all 21 `Event` variants cross the trade hop BIT-EXACT, in order, once.**
//!
//! `TradeDown::Event` carries one venue event with its ring cursor. This suite generates every variant
//! of `vike_model::events::Event` with the float classes that bite (`-0.0`, subnormals, the largest
//! normals), pushes them through the REAL client against the fake peer, and compares what reached the
//! core's lane with what the daemon sent. A float is compared by its serialized text, which for a finite
//! `f64` is injective (shortest round trip) - `-0.0` and `0.0` differ, so a `==` that forgives them
//! cannot hide a flipped sign - and by `PartialEq` besides. The cursor and the route key ride along. The
//! frame codec is checked in both session codecs (JSON and msgpack), and the whole hop runs msgpack: the fake
//! peer is a current daemon, it advertises `wire_msgpack` and answers the lease in the codec its open came in.
//!
//! A non-finite float serializes to `null` and cannot cross; the daemon drops such a row rather than
//! send it (the `proto` module doc), so the strategies generate finite floats only.
//!
//! If a counterexample appears, commit proptest's failure-persistence seed BESIDE this file as
//! crates/vike-gatewayhub-client/tests/trade_event_roundtrip.proptest-regressions (written without
//! backticks: the file does not exist until a counterexample does) - not under a `proptest-regressions/`
//! directory, which proptest never creates for an integration test.

use std::time::Duration;

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestCaseError;
use vike_execution::Ingest;
use vike_gatewayhub_client::proto::{LeaseKeysIn, LeaseKeysOut, TradeDown, decode_trade_down};
use vike_hub_protocol::frame::{BodyCodec, read_frame_raw, write_frame_as};
use vike_model::events::{
    AccountState, CancelCause, CommissionCorrectionEvent, Event, FillEvent, FundingEvent,
    LiquiditySide, OrderAccepted, OrderCancelRejected, OrderCanceled, OrderDenied, OrderExpired,
    OrderFilled, OrderLiquidated, OrderModified, OrderModifyRejected, OrderPartiallyFilled,
    OrderRejected, OrderResized, OrderSubmitted, OrderTriggered, PositionChanged, PositionClosed,
    PositionLiquidated, PositionOpened, PositionSide, TradeId,
};

use vike_gatewayhub_client::test_support::fake_trade_peer;
use vike_gatewayhub_client::test_support::property_tests::finite;
use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::test_support::{key, table};

use fake_trade_peer::{TradePeer, TradePeerConfig, open};

fn opt_f64() -> impl Strategy<Value = Option<f64>> {
    proptest::option::of(finite())
}

/// An account key: a roster venue's default account or one of its labelled ones.
fn account() -> impl Strategy<Value = vike_model::accounts::account_keys::AccountRef> {
    (proptest::sample::select(vike_model::VENUES), proptest::option::of("[A-Z0-9]{1,24}"))
        .prop_filter_map("a label the grammar reads", |(venue, label)| {
            vike_model::accounts::account_keys::AccountRef::from_word(
                &label.map_or_else(|| venue.to_string(), |l| format!("{venue}#{l}")),
            )
            .ok()
        })
}

fn text() -> impl Strategy<Value = String> {
    "[A-Za-z0-9_-]{1,12}"
}

/// An event's venue: one of the roster's (an event names its venue typed).
fn venue() -> impl Strategy<Value = vike_model::Venue> {
    proptest::sample::select(vike_model::Venue::ALL.to_vec())
}

/// A lifecycle event's two fields: the order client id and the stamp.
fn lifecycle() -> impl Strategy<Value = (String, i64)> {
    (text(), any::<i64>())
}

fn side() -> impl Strategy<Value = PositionSide> {
    prop_oneof![Just(PositionSide::Both), Just(PositionSide::Long), Just(PositionSide::Short)]
}

fn liquidity() -> impl Strategy<Value = LiquiditySide> {
    prop_oneof![
        Just(LiquiditySide::Maker),
        Just(LiquiditySide::Taker),
        Just(LiquiditySide::Unknown)
    ]
}

fn fill() -> impl Strategy<Value = FillEvent> {
    (
        (text(), text(), venue(), text()),
        (any::<i32>(), finite(), finite(), finite()),
        (text(), liquidity(), any::<i64>(), opt_f64(), side()),
    )
        .prop_map(
            |(
                (trade_id, order_client_id, venue, symbol),
                (side_i, last_qty, last_price_value, commission),
                (asset, liquidity_side, ts, mark_price, position_side),
            )| FillEvent {
                trade_id: TradeId::new(&trade_id).expect("the regex generates a non-empty id"),
                order_client_id: key(&order_client_id),
                venue,
                symbol: symbol.as_str().into(),
                side: side_i,
                last_qty,
                last_price: last_price_value,
                commission,
                commission_asset: vike_model::Asset::from_word(&asset),
                liquidity_side,
                timestamp: ts,
                mark_price,
                position_side,
            },
        )
}

/// One of every `Event` variant (the `match` in `every_variant_is_generated` fails to COMPILE when a
/// variant is added and not listed).
fn event() -> impl Strategy<Value = Event> {
    prop_oneof![
        fill().prop_map(Event::Fill),
        lifecycle().prop_map(|(c, ts)| Event::OrderSubmitted(OrderSubmitted {
            order_client_id: key(&c),
            timestamp: ts
        })),
        (text(), proptest::option::of(text()), any::<i64>()).prop_map(|(c, v, ts)| {
            Event::OrderAccepted(OrderAccepted {
                order_client_id: key(&c),
                venue_order_id: v.map(|v| v.as_str().into()),
                timestamp: ts,
            })
        }),
        lifecycle().prop_map(|(c, ts)| Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key(&c),
            timestamp: ts,
            error: None,
        })),
        lifecycle().prop_map(|(c, ts)| Event::OrderDenied(OrderDenied {
            order_client_id: key(&c),
            timestamp: ts,
            denial: None,
            error: None,
        })),
        lifecycle().prop_map(|(c, ts)| Event::OrderTriggered(OrderTriggered {
            order_client_id: key(&c),
            timestamp: ts
        })),
        (text(), fill(), any::<i64>()).prop_map(|(c, f, ts)| {
            Event::OrderPartiallyFilled(OrderPartiallyFilled {
                order_client_id: key(&c),
                fill: f,
                timestamp: ts,
            })
        }),
        (text(), fill(), any::<i64>()).prop_map(|(c, f, ts)| {
            Event::OrderFilled(OrderFilled { order_client_id: key(&c), fill: f, timestamp: ts })
        }),
        (text(), any::<bool>(), any::<i64>()).prop_map(|(c, unmapped, ts)| {
            Event::OrderCanceled(OrderCanceled {
                order_client_id: key(&c),
                timestamp: ts,
                error: None,
                // a cause no bridge maps, or the venue's plain cancel
                cause: if unmapped { CancelCause::VenueUnknown } else { CancelCause::Venue },
                filled_qty: None,
            })
        }),
        lifecycle().prop_map(|(c, ts)| Event::OrderExpired(OrderExpired {
            order_client_id: key(&c),
            timestamp: ts
        })),
        (text(), finite(), any::<i64>()).prop_map(|(c, liq_price, ts)| {
            Event::OrderLiquidated(OrderLiquidated {
                order_client_id: key(&c),
                liquidation_price: liq_price,
                timestamp: ts,
            })
        }),
        (text(), proptest::option::of(text()), opt_f64(), opt_f64(), opt_f64(), any::<i64>())
            .prop_map(|(c, v, new_qty, new_price, new_trigger_price, ts)| {
                Event::OrderModified(OrderModified {
                    order_client_id: key(&c),
                    venue_order_id: v.map(|v| v.as_str().into()),
                    new_qty,
                    new_price,
                    new_trigger_price,
                    timestamp: ts,
                })
            }),
        (venue(), text(), side(), finite(), finite(), any::<i64>(), opt_f64()).prop_map(
            |(venue, symbol, position_side, qty, avg_px, ts, mark_price)| {
                Event::PositionOpened(PositionOpened {
                    venue,
                    symbol: symbol.as_str().into(),
                    position_side,
                    qty,
                    average_price: avg_px,
                    timestamp: ts,
                    mark_price,
                })
            }
        ),
        (venue(), text(), side(), (finite(), finite(), finite()), any::<i64>(), opt_f64())
            .prop_map(
                |(venue, symbol, position_side, (qty, avg_px, realized_pnl), ts, mark_price)| {
                    Event::PositionChanged(PositionChanged {
                        venue,
                        symbol: symbol.as_str().into(),
                        position_side,
                        qty,
                        average_price: avg_px,
                        realized_pnl,
                        timestamp: ts,
                        mark_price,
                    })
                }
            ),
        (venue(), text(), side(), finite(), any::<i64>()).prop_map(
            |(venue, symbol, position_side, realized_pnl, ts)| {
                Event::PositionClosed(PositionClosed {
                    venue,
                    symbol: symbol.as_str().into(),
                    position_side,
                    realized_pnl,
                    timestamp: ts,
                })
            }
        ),
        (
            venue(),
            proptest::collection::vec((text(), finite()), 0..4),
            any::<i64>(),
            proptest::option::of(account())
        )
            .prop_map(|(venue, balances, ts, route_key)| {
                // A balance is held under an asset the table can hold; any other drawn word is no row.
                let balances = balances
                    .into_iter()
                    .filter_map(|(asset, amount)| {
                        vike_model::Asset::from_word(&asset).map(|asset| (asset, amount))
                    })
                    .collect();
                Event::AccountState(AccountState { venue, balances, timestamp: ts, route_key })
            }),
        (
            venue(),
            text(),
            side(),
            (finite(), finite()),
            opt_f64(),
            any::<i64>(),
            proptest::option::of(account())
        )
            .prop_map(
                |(
                    venue,
                    symbol,
                    position_side,
                    (funding_rate, amount),
                    mark_price,
                    ts,
                    route_key,
                )| {
                    Event::Funding(FundingEvent {
                        venue,
                        symbol: symbol.as_str().into(),
                        position_side,
                        funding_rate,
                        amount,
                        mark_price,
                        timestamp: ts,
                        route_key,
                        currency: None,
                    })
                }
            ),
        (
            venue(),
            text(),
            side(),
            (finite(), finite(), finite()),
            any::<i64>(),
            text(),
            proptest::option::of(account())
        )
            .prop_map(
                |(
                    venue,
                    symbol,
                    position_side,
                    (qty, liq_price, commission),
                    ts,
                    trade_id,
                    route_key,
                )| {
                    Event::PositionLiquidated(PositionLiquidated {
                        venue,
                        symbol: symbol.as_str().into(),
                        position_side,
                        qty,
                        liquidation_price: liq_price,
                        fee: commission,
                        timestamp: ts,
                        // an empty draw is the id-less frame: left out of the JSON, read back `None`
                        trade_id: TradeId::new(&trade_id).ok(),
                        route_key,
                        fee_currency: None,
                    })
                }
            ),
        lifecycle().prop_map(|(c, ts)| {
            Event::OrderCancelRejected(OrderCancelRejected {
                order_client_id: key(&c),
                timestamp: ts,
                error: None,
            })
        }),
        lifecycle().prop_map(|(c, ts)| {
            Event::OrderModifyRejected(OrderModifyRejected {
                order_client_id: key(&c),
                timestamp: ts,
                denial: None,
                error: None,
            })
        }),
        ((text(), text(), venue(), text()), (finite(), finite()), (text(), any::<i64>()),)
            .prop_map(
                |(
                    (trade_id, order_client_id, venue, symbol),
                    (last_price_value, extra_commission),
                    (asset, ts),
                )| {
                    Event::CommissionCorrection(CommissionCorrectionEvent {
                        trade_id: TradeId::new(&trade_id)
                            .expect("the regex generates a non-empty id"),
                        order_client_id: key(&order_client_id),
                        venue,
                        symbol: symbol.as_str().into(),
                        last_price: last_price_value,
                        extra_commission,
                        commission_asset: vike_model::Asset::from_word(&asset),
                        timestamp: ts,
                    })
                }
            ),
        (lifecycle(), (finite(), finite())).prop_map(|((c, ts), (asked, sent))| {
            Event::OrderResized(OrderResized {
                order_client_id: key(&c),
                asked,
                sent,
                timestamp: ts,
            })
        }),
    ]
}

/// The generator names every variant: the day `Event` grows one, this stops compiling until the
/// strategy above is taught it.
#[test]
fn every_variant_is_generated() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..4_000 {
        let e = event().new_tree(&mut runner).expect("a value").current();
        let tag = match e {
            Event::Fill(_) => "Fill",
            Event::OrderSubmitted(_) => "OrderSubmitted",
            Event::OrderAccepted(_) => "OrderAccepted",
            Event::OrderRejected(_) => "OrderRejected",
            Event::OrderDenied(_) => "OrderDenied",
            Event::OrderTriggered(_) => "OrderTriggered",
            Event::OrderPartiallyFilled(_) => "OrderPartiallyFilled",
            Event::OrderFilled(_) => "OrderFilled",
            Event::OrderCanceled(_) => "OrderCanceled",
            Event::OrderExpired(_) => "OrderExpired",
            Event::OrderLiquidated(_) => "OrderLiquidated",
            Event::OrderModified(_) => "OrderModified",
            Event::PositionOpened(_) => "PositionOpened",
            Event::PositionChanged(_) => "PositionChanged",
            Event::PositionClosed(_) => "PositionClosed",
            Event::AccountState(_) => "AccountState",
            Event::Funding(_) => "Funding",
            Event::PositionLiquidated(_) => "PositionLiquidated",
            Event::OrderCancelRejected(_) => "OrderCancelRejected",
            Event::OrderModifyRejected(_) => "OrderModifyRejected",
            Event::CommissionCorrection(_) => "CommissionCorrection",
            Event::OrderResized(_) => "OrderResized",
        };
        seen.insert(tag);
    }
    assert_eq!(seen.len(), Event::TABLE.len(), "a variant the strategy never produces: {seen:?}");
    assert_eq!(seen.len(), 22);
}

/// What the CORE'S lane does to an account-wide payload on the way in: the mount's sender stamps `route_key` on the
/// three payloads that carry no order client id (`AccountState`, `FundingEvent`, `PositionLiquidated`) only for a
/// LABELLED account (`EventSender::routed`); this lease's lane is binance's default account, whose key stamps nothing,
/// so the core receives the event as the daemon sent it. Written out so the comparison below states what the core
/// must receive, not merely what the daemon sent.
fn as_the_core_receives_it(sent: Event) -> Event {
    sent
}

/// `sent` and `got` the same value, and the same text (their orders' through the test table, which the peer,
/// the client and `key` all name orders in).
/// `frame` across a lease in `codec`: written as a lease writes it (`LeaseKeysOut::write_frame`, the declarations its
/// keys need ahead of it) and read back as a lease reads it (`LeaseKeysIn`, through `decode_trade_down`).
fn across_a_lease(frame: &TradeDown, codec: BodyCodec) -> TradeDown {
    let (out, keys) = (LeaseKeysOut::default(), LeaseKeysIn::default());
    let mut wire = Vec::new();
    out.write_frame(
        &mut wire,
        &table(),
        |wire| write_frame_as(wire, codec, frame),
        |wire, due| write_frame_as(wire, codec, &TradeDown::OrderSessions(due)),
    )
    .expect("encodes");
    let mut wire = std::io::Cursor::new(wire);
    loop {
        let body = read_frame_raw(&mut wire).expect("a frame reads back");
        match decode_trade_down(&body, None, &table(), &keys).expect("decodes") {
            TradeDown::OrderSessions(declared) => {
                keys.take(declared, &table()).expect("a declaration reads");
            }
            frame => return frame,
        }
    }
}

fn check_same(sent: &Event, got: &Event) -> Result<(), TestCaseError> {
    let json =
        |e: &Event| with_order_table(&table(), || serde_json::to_string(e)).expect("encodes");
    let (a, b) = (json(sent), json(got));
    prop_assert_eq!(&a, &b, "the serialized text moved across the hop");
    prop_assert_eq!(sent, got);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// The frame codec alone, as a lease crosses it: an event in a `TradeDown::Event` frame decodes to the same bits.
    #[test]
    fn an_event_frame_decodes_to_the_same_bits(sent in event(), seq in any::<u64>(), epoch in any::<u64>(), ts in any::<i64>()) {
        let frame = TradeDown::Event {
            account: vike_model::accounts::account_keys::AccountRef::from_word("binance").expect("a key"),
            gateway_epoch: epoch,
            sequence: seq,
            timestamp_ms: ts,
            replayed: false,
            event: sent.clone(),
        };
        let TradeDown::Event { gateway_epoch, sequence: got_seq, timestamp_ms: ts_ms, event: got, .. } =
            across_a_lease(&frame, BodyCodec::Json)
        else { panic!("an Event frame decodes to an Event") };
        prop_assert_eq!((gateway_epoch, got_seq, ts_ms), (epoch, seq, ts));
        check_same(&sent, &got)?;
    }

    /// The same frame in msgpack (`vike_hub_protocol::frame::BodyCodec::Msgpack`, what a lease to a daemon that
    /// advertises `wire_msgpack` speaks) decodes to the same bits through the one reader.
    #[test]
    fn an_event_frame_through_msgpack_decodes_to_the_same_bits(sent in event(), seq in any::<u64>(), epoch in any::<u64>(), ts in any::<i64>()) {
        let frame = TradeDown::Event {
            account: vike_model::accounts::account_keys::AccountRef::from_word("binance").expect("a key"),
            gateway_epoch: epoch,
            sequence: seq,
            timestamp_ms: ts,
            replayed: false,
            event: sent.clone(),
        };
        let TradeDown::Event { gateway_epoch, sequence: got_seq, timestamp_ms: ts_ms, event: got, .. } =
            across_a_lease(&frame, BodyCodec::Msgpack)
        else { panic!("an Event frame decodes to an Event") };
        prop_assert_eq!((gateway_epoch, got_seq, ts_ms), (epoch, seq, ts));
        check_same(&sent, &got)?;
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// The whole hop: events pushed through the daemon's ring reach the core's lane equal, in order,
    /// once, each with the position the daemon assigned and the account's route key.
    #[test]
    fn a_burst_through_the_ring_reaches_the_core_bit_exact_and_in_order(
        events in proptest::collection::vec(event(), 1..8)
    ) {
        let peer = TradePeer::start(TradePeerConfig::new());
        let (_session, mut lane) = open(&peer, "tradehub-1");
        for e in &events {
            peer.push_event(e.clone());
        }
        let got = lane.collect_until(Duration::from_secs(5), events.len(), |i| {
            matches!(i, Ingest::GatewayEvent(_))
        });
        prop_assert_eq!(got.len(), events.len());
        for (i, (sent, ingest)) in events.iter().zip(&got).enumerate() {
            let Ingest::GatewayEvent(g) = ingest else { panic!("only ring events were collected") };
            prop_assert_eq!(g.cursor.sequence, i as u64 + 1);
            prop_assert_eq!(g.cursor.gateway_epoch, peer.epoch());
            prop_assert_eq!(g.route_key.word(), "binance");
            check_same(&as_the_core_receives_it(sent.clone()), &g.event)?;
        }
    }
}
