//! The order `ibapi` is asked to send: the extended-hours flags, a trailing order's activation, the refusals made before any write.

use super::*;

// --- extended hours: the order `ibapi` is asked to send (`venue.ibkr.<tier>.extended_hours`) ---------------

/// A transport over the session double and the double itself, `feed` held so the pump stays up.
fn transport() -> (Arc<FakeSession>, IbkrTransportSocket, Sender<Feed>) {
    let session = Arc::new(FakeSession::new(Ok(1)));
    let (feed_tx, updates) = feed(Duration::ZERO);
    *session.updates.lock().unwrap() = Some(updates);
    let t = start(Arc::clone(&session));
    (session, t, feed_tx)
}

/// The spec the exec loop hands the transport for an order of `order_type` (`MKT`, `LMT`, `STP` or `STP LMT`).
fn spec_of(order_type: &'static str) -> IbkrOrderSpec {
    IbkrOrderSpec {
        action: IbkrSide::Buy,
        total_qty: 1.0,
        order_type,
        lmt_price: matches!(order_type, "LMT" | "STP LMT").then_some(200.0),
        aux_price: matches!(order_type, "STP" | "STP LMT").then_some(190.0),
        tif: IbkrTif::Gtc,
        order_ref: "order-client-id-ext".to_string(),
        display_size: None,
        lmt_price_offset: None,
        activation: None,
        ..Default::default()
    }
}

/// **The order as this transport always built it**, written out field by field so the "off" tests compare
/// against a literal and not against the code under test: ibapi's defaults for everything not named.
fn the_order_as_it_always_was(spec: &IbkrOrderSpec) -> Order {
    Order {
        action: match spec.action {
            IbkrSide::Buy => Action::Buy,
            IbkrSide::Sell => Action::Sell,
        },
        total_quantity: spec.total_qty,
        order_type: spec.order_type.parse().ok(),
        limit_price: spec.lmt_price,
        aux_price: spec.aux_price,
        tif: IbTif::GoodTillCanceled,
        order_ref: spec.order_ref.clone(),
        account: "DU1234567".to_string(),
        ..Order::default()
    }
}

/// **OFF is the order it always was.** The default of a transport and an explicit `false` both send, for a
/// limit, a market and a stop order, exactly the field set this transport built before the switch existed:
/// neither flag, GTC kept. (ibapi defaults both flags to `false`; this pins that nothing here sets them.)
#[test]
fn with_the_switch_off_every_order_is_the_order_it_always_was() {
    for explicit_off in [false, true] {
        for kind in ["LMT", "MKT", "STP", "STP LMT"] {
            let (session, t, _feed) = transport();
            let t = if explicit_off { t.with_extended_hours(false) } else { t };
            let spec = spec_of(kind);
            let order = placed(t, &session, &spec, "AAPL.SMART.USD");
            assert_eq!(
                order,
                the_order_as_it_always_was(&spec),
                "{kind} (explicit off: {explicit_off})"
            );
            assert!(!order.outside_rth && !order.include_overnight, "{kind}");
        }
    }
}

/// **ON flags a stock LIMIT order with both flags, sends the GTC the node always sends as DAY, and changes
/// nothing else** (the symbol, the exchange `SMART` and the quantity are the same). IBKR refuses the flagged
/// GTC: 10052 "Invalid time in force:GTC", within 3 ms, observed on the paper gateway 2026-10-25 (5 of 5), and
/// its overnight session takes DAY limit orders.
#[test]
fn with_the_switch_on_a_stock_limit_carries_both_flags_and_goes_out_as_day() {
    let (session, t, _feed) = transport();
    let spec = spec_of("LMT");
    assert_eq!(spec.tif, IbkrTif::Gtc, "what the node's `submit` sends");
    let order = placed(t.with_extended_hours(true), &session, &spec, "AAPL.SMART.USD");
    assert!(order.outside_rth, "outsideRth");
    assert!(order.include_overnight, "includeOvernight");
    let always = the_order_as_it_always_was(&spec);
    assert_eq!(
        order,
        Order { outside_rth: true, include_overnight: true, tif: IbTif::Day, ..always }
    );
}

/// **THE TABLE** (`extended_hours_flags`): the TIF decides which of the two flags IBKR takes with it. A GTC is
/// rewritten to DAY and an order that asked for DAY keeps it, both with BOTH flags; IOC and FOK keep their TIF
/// and are flagged `outsideRth` ALONE, because IBKR refuses `includeOvernight` with either (10052
/// "Invalid time in force:IOC" / ":FOK", measured on the paper gateway 2026-10-28) and accepts `outsideRth` alone.
/// Before the table they went out with both flags and were refused at once.
#[test]
fn with_the_switch_on_the_time_in_force_decides_the_flags() {
    for (asked, sent, outside_rth, include_overnight) in [
        (IbkrTif::Gtc, IbTif::Day, true, true),
        (IbkrTif::Day, IbTif::Day, true, true),
        (IbkrTif::Ioc, IbTif::ImmediateOrCancel, true, false),
        (IbkrTif::Fok, IbTif::FillOrKill, true, false),
    ] {
        let (session, t, _feed) = transport();
        let spec = IbkrOrderSpec { tif: asked, ..spec_of("LMT") };
        let order = placed(t.with_extended_hours(true), &session, &spec, "AAPL.SMART.USD");
        assert_eq!(order.tif, sent, "asked {asked:?}");
        assert_eq!(order.outside_rth, outside_rth, "asked {asked:?}: outsideRth");
        assert_eq!(order.include_overnight, include_overnight, "asked {asked:?}: includeOvernight");
    }
}

/// With the switch OFF the time in force is the order's own and neither flag is set, for every TIF the bridge
/// sends: the table is not consulted.
#[test]
fn with_the_switch_off_the_time_in_force_is_the_orders_own_for_every_lifetime() {
    for (asked, sent) in [
        (IbkrTif::Gtc, IbTif::GoodTillCanceled),
        (IbkrTif::Day, IbTif::Day),
        (IbkrTif::Ioc, IbTif::ImmediateOrCancel),
        (IbkrTif::Fok, IbTif::FillOrKill),
    ] {
        let (session, t, _feed) = transport();
        let spec = IbkrOrderSpec { tif: asked, ..spec_of("LMT") };
        let order = placed(t, &session, &spec, "AAPL.SMART.USD");
        assert_eq!(order.tif, sent, "asked {asked:?}");
        assert!(!order.outside_rth && !order.include_overnight, "asked {asked:?}");
    }
}

/// IBKR takes a LIMIT order alone outside the regular session (and refuses a market order overnight), so a
/// market, a stop and a stop-limit order are sent as before whatever the switch says.
#[test]
fn with_the_switch_on_a_market_or_a_stop_order_is_never_flagged() {
    for kind in ["MKT", "STP", "STP LMT"] {
        let (session, t, _feed) = transport();
        let spec = spec_of(kind);
        let order = placed(t.with_extended_hours(true), &session, &spec, "AAPL.SMART.USD");
        assert_eq!(order, the_order_as_it_always_was(&spec), "{kind}");
    }
}

/// The wave-2 kinds are never flagged either: an if-touched (`MIT`, `LIT`), a market-to-limit (`MTL`) and a close
/// auction order (`MOC`, `LOC`) are not a plain `LMT`, and a limit-on-open (`LMT` with TIF `OPG`) takes part in the
/// opening auction alone, so it keeps its `OPG` (the table would have sent it DAY) and carries neither flag.
#[test]
fn with_the_switch_on_an_auction_or_if_touched_order_is_never_flagged() {
    for (kind, tif, sent) in [
        ("MIT", IbkrTif::Gtc, IbTif::GoodTillCanceled),
        ("LIT", IbkrTif::Gtc, IbTif::GoodTillCanceled),
        ("MTL", IbkrTif::Gtc, IbTif::GoodTillCanceled),
        ("MOC", IbkrTif::Day, IbTif::Day),
        ("LOC", IbkrTif::Day, IbTif::Day),
        ("LMT", IbkrTif::Opg, IbTif::OnOpen),
        ("MKT", IbkrTif::Opg, IbTif::OnOpen),
    ] {
        let (session, t, _feed) = transport();
        let spec = IbkrOrderSpec { tif, ..spec_of(kind) };
        let order = placed(t.with_extended_hours(true), &session, &spec, "AAPL.SMART.USD");
        assert_eq!(
            order,
            Order { tif: sent, ..the_order_as_it_always_was(&spec) },
            "{kind} {tif:?}"
        );
    }
}

/// A trailing order's spec: `TRAIL` (or `TRAIL LIMIT` with its offset) with a trail of 2.5, sold, activated at `activation`.
fn trailing_spec(order_type: &'static str, activation: Option<f64>) -> IbkrOrderSpec {
    IbkrOrderSpec {
        action: IbkrSide::Sell,
        aux_price: Some(2.5),
        lmt_price_offset: (order_type == "TRAIL LIMIT").then_some(0.25),
        activation,
        ..spec_of(order_type)
    }
}

/// **A trailing order that trails at once is the plain order** (no condition, no lookup), the switch on or off: `TRAIL`
/// with its trail as `auxPrice`, `TRAIL LIMIT` with `lmtPriceOffset` beside it, never flagged for extended hours.
#[test]
fn a_trailing_order_with_no_activation_carries_no_condition() {
    for (kind, switch) in [("TRAIL", false), ("TRAIL LIMIT", false), ("TRAIL", true)] {
        let (session, t, _feed) = transport();
        let spec = trailing_spec(kind, None);
        let order = placed(t.with_extended_hours(switch), &session, &spec, "AAPL.SMART.USD");
        let always = the_order_as_it_always_was(&spec);
        assert_eq!(order, Order { limit_price_offset: spec.lmt_price_offset, ..always }, "{kind}");
        assert!(session.calls.lock().unwrap().contract_ids_for.is_empty(), "{kind}: nothing asked");
    }
}

/// **An activation is IB's price condition on the order's own contract**: the order is the plain trailing order plus ONE
/// condition naming the contract id, its exchange and the level, crossed UPWARD for a sell and DOWNWARD for a buy, IB's
/// default trigger method, activating the order. An unpinned name asks for its id once; a pinned one asks nothing.
#[test]
fn an_activation_is_a_price_condition_on_the_contract_crossed_toward_the_trail() {
    for (action, canonical, is_more, asked) in [
        (IbkrSide::Sell, "AAPL.SMART.USD", true, vec!["AAPL".to_string()]),
        (IbkrSide::Buy, "AAPL.SMART.USD.STK.265598", false, vec![]),
    ] {
        let (session, t, _feed) = transport();
        let spec = IbkrOrderSpec { action, ..trailing_spec("TRAIL LIMIT", Some(230.0)) };
        let order = placed(t, &session, &spec, canonical);
        let condition = OrderCondition::Price(PriceCondition {
            contract_id: 265_598,
            exchange: "SMART".to_string(),
            price: 230.0,
            trigger_method: TriggerMethod::Default,
            is_more,
            is_conjunction: true,
        });
        let always = the_order_as_it_always_was(&spec);
        assert_eq!(
            order,
            Order { limit_price_offset: Some(0.25), conditions: vec![condition], ..always },
            "{action:?}"
        );
        assert!(!order.conditions_cancel_order && !order.conditions_ignore_rth, "{action:?}");
        assert_eq!(session.calls.lock().unwrap().contract_ids_for, asked, "{action:?}");
    }
}

/// **An activation whose contract id cannot be read is REFUSED, never sent without its condition** (it would trail at
/// once): nothing reaches the session, and the transport's synchronous-refusal carrier (code 201) says why.
#[test]
fn an_activation_with_no_contract_id_is_refused_and_nothing_is_sent() {
    let (session, mut t, _feed) = transport();
    t.place_order(101, &trailing_spec("TRAIL", Some(500.0)), &contract_of("MSFT.SMART.USD"));
    assert!(session.calls.lock().unwrap().submitted.is_empty(), "nothing was written");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        assert!(Instant::now() < deadline, "no refusal reached the inbound channel");
        if let IbkrInbound::Refused { order_id: 101, why } = next(&mut t) {
            let msg = why.to_string();
            assert!(msg.contains("price condition") && msg.contains("nothing was sent"), "{msg}");
            assert_eq!(why.refusal(), vike_model::RefusalOrderId::NotSent);
            break;
        }
    }
}

/// The overnight session is US stocks and ETFs: a forex or a futures limit order is sent as before.
#[test]
fn with_the_switch_on_a_forex_or_futures_limit_is_never_flagged() {
    for canonical in ["EUR.IDEALPRO.USD", "ES.GLOBEX.USD.FUT.20251219"] {
        let (session, t, _feed) = transport();
        let spec = spec_of("LMT");
        let order = placed(t.with_extended_hours(true), &session, &spec, canonical);
        assert_eq!(order, the_order_as_it_always_was(&spec), "{canonical}");
    }
}

/// **A cancel the session could not write is NOT SENT, in words** (owner ruling F-5; decision 0303): code `0`, which the
/// exec loop answers with a non-terminal `OrderCancelRejected` (`order.not_sent`). It used to be `Ok`, so a cancel that
/// never left read as sent.
#[test]
fn a_cancel_the_session_could_not_write_is_not_sent_in_words() {
    let (session, mut t, _feed) = transport();
    assert_eq!(t.cancel_order(101), Ok(()), "a written cancel is sent");
    *session.cancel_fails.lock().unwrap() = Some("not connected".to_string());
    let refused = t.cancel_order(101).expect_err("an unwritten cancel did not take");
    assert_eq!(refused, RefusalIbkrOrder::CancelWriteFailed { words: "not connected".to_string() });
    assert_eq!(refused.to_string(), "ibkr: the cancel could not be written: not connected");
    assert_eq!(refused.refusal(), vike_model::RefusalOrderId::NotSent);
}

/// **A submit the session could not write ends its order, as NOT SENT** (owner ruling F-5; decision 0303): ibapi puts
/// no whole frame on the wire from a failed write (the module doc's "What ibapi does"), so the synthesized terminal
/// (code 201 for the order's id, in the session's own words) is right and nothing is left to read back. The write was
/// tried once and not again.
#[test]
fn a_submit_the_session_could_not_write_ends_its_order_as_not_sent() {
    let (session, mut t, _feed) = transport();
    *session.submit_fails.lock().unwrap() = Some("Broken pipe (os error 32)".to_string());
    t.place_order(101, &spec_of("LMT"), &contract_of("AAPL.SMART.USD"));
    assert_eq!(session.calls.lock().unwrap().submitted.len(), 1, "written once");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        assert!(Instant::now() < deadline, "no terminal reached the inbound channel");
        if let IbkrInbound::Refused { order_id: 101, why } = next(&mut t) {
            assert_eq!(why.to_string(), "submit_order failed: Broken pipe (os error 32)");
            assert_eq!(why.refusal(), vike_model::RefusalOrderId::NotSent);
            break;
        }
    }
}

/// A modify re-places the order under its own id, with the flags it was placed with: dropping them would
/// quietly make a working extended-hours order regular-hours only.
#[test]
fn a_modify_keeps_the_flags_of_the_order_it_re_places() {
    let (session, t, _feed) = transport();
    let mut t = t.with_extended_hours(true);
    let outcome = t.modify_order(101, &spec_of("LMT"), &contract_of("AAPL.SMART.USD"));
    assert!(matches!(outcome, ModifyOutcome::Sent));
    let calls = session.calls.lock().unwrap();
    let (id, order) = &calls.submitted[0];
    assert_eq!(*id, 101);
    assert!(order.outside_rth && order.include_overnight);
    assert_eq!(order.tif, IbTif::Day, "the re-placed order carries the DAY the first one did");
}

/// **With the switch on, a stock limit that goes out with `includeOvernight` carrying a term IB refuses there is refused,
/// nothing written** (paper, 2026-11-09: each ACCEPTED, then ended by IB with `[201] ... not supported for this combination
/// of exchange and security type`): an iceberg, all-or-none, sweep-to-fill, a discretionary amount, `goodAfterTime`. The
/// refusal is the transport's synchronous carrier (code 201) in words naming the switch; a modify of one is refused
/// (non-terminal), nothing written. A `hidden` order (accepted there), the same orders with the switch off, and an IOC
/// (flagged `outsideRth` alone) are sent as before.
#[test]
fn with_the_switch_on_an_attribute_ibkr_refuses_overnight_is_refused_and_nothing_is_sent() {
    let refused_terms: [(&str, IbkrOrderSpec); 5] = [
        // 200: on AAPL's round lot (40), so the switch-off half below sends it.
        ("displaySize", IbkrOrderSpec { display_size: Some(200), ..spec_of("LMT") }),
        ("allOrNone", IbkrOrderSpec { all_or_none: true, ..spec_of("LMT") }),
        ("sweepToFill", IbkrOrderSpec { sweep_to_fill: true, ..spec_of("LMT") }),
        ("discretionaryAmt", IbkrOrderSpec { discretionary_amt: Some(0.5), ..spec_of("LMT") }),
        (
            "goodAfterTime",
            IbkrOrderSpec { good_after_time: Some("20261109-14:30:00".into()), ..spec_of("LMT") },
        ),
    ];
    for (word, spec) in &refused_terms {
        let (session, t, _feed) = transport();
        let mut t = t.with_extended_hours(true);
        t.place_order(101, spec, &contract_of("AAPL.SMART.USD"));
        assert!(session.calls.lock().unwrap().submitted.is_empty(), "{word}: nothing was written");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "{word}: no refusal reached the inbound channel");
            if let IbkrInbound::Refused { order_id: 101, why } = next(&mut t) {
                let msg = why.to_string();
                assert!(
                    msg.contains(word)
                        && msg.contains("extended_hours")
                        && msg.contains("includeOvernight")
                        && msg.contains("nothing was sent"),
                    "{msg}"
                );
                break;
            }
        }
        let outcome = t.modify_order(101, spec, &contract_of("AAPL.SMART.USD"));
        assert!(
            matches!(&outcome, ModifyOutcome::Refused(why, refusal)
                if why.to_string().contains(word) && *refusal == vike_model::RefusalOrderId::VenueCapability),
            "{word}: the modify is refused"
        );
        assert!(session.calls.lock().unwrap().submitted.is_empty(), "{word}: no modify written");

        let (session, t, _feed) = transport();
        let order = placed(t, &session, spec, "AAPL.SMART.USD");
        assert!(!order.outside_rth && !order.include_overnight, "{word}: the switch off sends it");
    }
    for spec in [
        IbkrOrderSpec { hidden: true, ..spec_of("LMT") },
        IbkrOrderSpec { all_or_none: true, tif: IbkrTif::Ioc, ..spec_of("LMT") },
        IbkrOrderSpec { discretionary_amt: Some(0.0), ..spec_of("LMT") },
    ] {
        let (session, t, _feed) = transport();
        let order = placed(t.with_extended_hours(true), &session, &spec, "AAPL.SMART.USD");
        assert!(order.outside_rth, "{spec:?} is flagged and sent");
    }
}

/// **An iceberg whose display is not a multiple of the contract's lot is refused, nothing written** (paper, 2026-11-09:
/// an AAPL iceberg of display 1 was ACCEPTED and ended by IB with `[201] Display size should be a multiple of lot size`).
/// The lot is the contract details' `suggestedSizeIncrement`, the ROUND LOT (40 for AAPL, as IB answered then); the
/// refusal is the synchronous carrier (code 201) naming the display, the symbol and the lot. 100, the old round lot, is
/// not a multiple of 40 and is refused (as IB refused it, paper 2026-11-10, `ibkr_iceberg_lot_smoke`). A display on the lot is sent; details that
/// state no lot, or a read that fails, send the order (IB judges it); an order with no display asks nothing.
#[test]
fn an_iceberg_off_the_contracts_lot_is_refused_and_nothing_is_sent() {
    for shown in [1, 100, 150] {
        let (session, mut t, _feed) = transport();
        let spec = IbkrOrderSpec { display_size: Some(shown), ..spec_of("LMT") };
        t.place_order(101, &spec, &contract_of("AAPL.SMART.USD"));
        assert!(session.calls.lock().unwrap().submitted.is_empty(), "{shown}: nothing was written");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "{shown}: no refusal reached the inbound channel");
            if let IbkrInbound::Refused { order_id: 101, why } = next(&mut t) {
                let msg = why.to_string();
                assert!(
                    msg.contains(&format!(
                        "display size {shown} is not a multiple of AAPL's round lot 40"
                    )) && msg.contains("suggestedSizeIncrement")
                        && msg.contains("show a multiple of 40")
                        && msg.contains("nothing was sent"),
                    "{msg}"
                );
                break;
            }
        }
    }
    for (shown, canonical) in [
        (40, "AAPL.SMART.USD"),
        (200, "AAPL.SMART.USD"),
        (1, "EUR.IDEALPRO.USD"),
        (1, "MSFT.SMART.USD"),
    ] {
        let (session, t, _feed) = transport();
        let spec = IbkrOrderSpec { display_size: Some(shown), ..spec_of("LMT") };
        let order = placed(t, &session, &spec, canonical);
        assert_eq!(order.display_size, Some(shown), "{canonical} {shown}: sent as asked");
    }
    let (session, t, _feed) = transport();
    let _ = placed(t, &session, &spec_of("LMT"), "AAPL.SMART.USD");
    assert!(session.calls.lock().unwrap().lots_for.is_empty(), "no display, no read");
}

/// **The lot is the one every row of the details agrees on**: a positive `suggestedSizeIncrement`; none, a zero, a
/// non-number, or rows that disagree state no lot.
#[test]
fn the_lot_is_the_suggested_size_increment_every_row_agrees_on() {
    assert_eq!(lot_of([Some(100.0)]), Some(100.0));
    assert_eq!(lot_of([Some(100.0), Some(100.0)]), Some(100.0));
    for rows in [
        vec![],
        vec![None],
        vec![Some(0.0)],
        vec![Some(f64::NAN)],
        vec![Some(100.0), Some(1.0)],
        vec![Some(100.0), None],
    ] {
        assert_eq!(lot_of(rows.clone()), None, "{rows:?}");
    }
}
