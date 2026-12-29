use super::support::drain;
use super::*;
use crate::multi::ExecutionClientPaperMulti;
use vike_execution::ExecutionClient;
use vike_marketdata::test_support::{quote_sides, quoted_bar};
use vike_model::Venue;
use vike_model::events::FillEvent;
use vike_model::{OrderCombo, build_combo};
use vike_model::{OrderComboLeg, OrderRequest, TimeInForce};
use vike_order_sessions::test_support::{key, keys, table};

fn client() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Deribit, "COMBO", 0.0, 0.0, 0.0)
}

/// A two-leg vertical: buy `NEAR`, sell `FAR`, one unit.
fn spread(side: i32, net_limit: Option<f64>) -> OrderCombo {
    OrderCombo {
        venue: vike_model::Venue::Deribit,
        side,
        qty: 1.0,
        legs: vec![
            OrderComboLeg { symbol: "NEAR".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "FAR".into(), ratio: -1, limit: None },
        ],
        net_limit,
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    }
}

fn submit_combo(c: &mut ExecutionClientPaper, order_client_id: &str, spec: &OrderCombo) {
    c.submit(&build_combo(spec, key(order_client_id)).expect("valid combo spec"), &table())
        .unwrap();
}

fn fills_of(c: &ExecutionClientPaper) -> Vec<Fill> {
    c.fills.lock().unwrap().clone()
}

/// A DEBIT spread (net > 0): buying it fills once the achievable net reaches the limit, and
/// each leg fills at its OWN price — the net is only the trigger.
#[test]
fn buying_a_debit_spread_fills_every_leg_at_its_own_price() {
    let mut c = client();
    // buy NEAR at its ask, sell FAR at its bid => net = 100 - 94 = 6, limit 6 => crosses.
    submit_combo(&mut c, "cb", &spread(1, Some(6.0)));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    assert!(fills_of(&c).is_empty(), "one leg marked is not enough to fill anything");
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));

    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2, "both legs filled");
    assert_eq!((fills[0].side, fills[0].size, fills[0].price), (1, 1.0, 100.0), "buy NEAR at ask");
    assert_eq!((fills[1].side, fills[1].size, fills[1].price), (-1, 1.0, 94.0), "sell FAR at bid");
    // and crucially NOT one blended fill at the net
    assert!(fills.iter().all(|f| f.price != 6.0), "no synthetic fill at the net price");
}

/// The defining property: a combo fills ALL legs or NONE. One tick short of the limit leaves
/// the whole structure resting — not one leg done and one working.
#[test]
fn a_combo_short_of_its_limit_fills_no_leg_at_all() {
    let mut c = client();
    submit_combo(&mut c, "cb", &spread(1, Some(5.0))); // needs net <= 5
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0))); // net = 6 > 5
    assert!(fills_of(&c).is_empty(), "net has not crossed => zero legs fill");
    assert_eq!(c.combos.len(), 1, "the whole combo rests on");

    // FAR bid rises to 95 => net = 5, exactly at the limit. BOTH legs print at ts=2 — under
    // the default freshness bound (0 = same-ts) a lone FAR print could not trigger against
    // NEAR's ts=1 mark (see `a_leg_that_stops_printing_stops_the_combo`).
    c.on_bar_sides(&quoted_bar(2, "NEAR", 99.0, 100.0), Some(&quote_sides(2, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(2, "FAR", 95.0, 96.0), Some(&quote_sides(2, 95.0, 96.0)));
    assert_eq!(fills_of(&c).len(), 2, "all legs fill together, on the same bar");
    assert!(c.combos.is_empty(), "and the combo leaves the book");
}

/// A CREDIT spread's net is NEGATIVE. Buying one must work with a negative limit — nothing on
/// this path may clamp, abs() or sign-assume.
#[test]
fn buying_a_credit_spread_works_with_a_negative_net() {
    let mut c = client();
    // buy NEAR@10 / sell FAR@25 => net = 10 - 25 = -15 (a credit). Limit -15 => crosses.
    submit_combo(&mut c, "cr", &spread(1, Some(-15.0)));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 9.0, 10.0), Some(&quote_sides(1, 9.0, 10.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 25.0, 26.0), Some(&quote_sides(1, 25.0, 26.0)));
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2, "a negative net limit fills exactly like a positive one");
    assert_eq!(fills[0].price, 10.0);
    assert_eq!(fills[1].price, 25.0);
}

/// A credit combo that is not yet rich enough does NOT fill: proof the negative-side comparison
/// is a real ordered test, not "negative => always crosses".
#[test]
fn a_credit_combo_still_respects_its_limit() {
    let mut c = client();
    submit_combo(&mut c, "cr", &spread(1, Some(-20.0))); // wants net <= -20
    c.on_bar_sides(&quoted_bar(1, "NEAR", 9.0, 10.0), Some(&quote_sides(1, 9.0, 10.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 25.0, 26.0), Some(&quote_sides(1, 25.0, 26.0))); // net = -15, which is > -20
    assert!(fills_of(&c).is_empty(), "-15 does not cross a -20 buy limit");
}

/// SELLING a debit spread: the sell side flips every leg AND flips the crossing direction
/// (`net >= limit`), and each leg trades the opposite side of the book.
#[test]
fn selling_a_debit_spread_flips_every_leg_and_the_crossing_test() {
    let mut c = client();
    // sell the spread: sell NEAR at its BID (99), buy FAR at its ASK (95) => net = 99 - 95 = 4.
    submit_combo(&mut c, "sd", &spread(-1, Some(4.0))); // sell fills when net >= 4
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2);
    assert_eq!((fills[0].side, fills[0].price), (-1, 99.0), "the +1 leg SELLS at the bid");
    assert_eq!((fills[1].side, fills[1].price), (1, 95.0), "the -1 leg BUYS at the ask");
}

/// A combo is ONE order downstream: one order client id, exactly one terminal event, with the earlier legs
/// wrapped as partials — the `OrderRecord` FSM law.
#[test]
fn a_combo_emits_one_terminal_event_for_its_single_order_client_id() {
    let mut c = client();
    submit_combo(&mut c, "one", &spread(1, Some(6.0)));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    let evs = drain(&mut c);

    let bare: Vec<&FillEvent> = evs
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f),
            _ => None,
        })
        .collect();
    assert_eq!(bare.len(), 2, "one bare Fill per leg (Account folds these)");
    assert_eq!(bare[0].symbol.as_str(), "NEAR", "fills carry the LEG symbol");
    assert_eq!(bare[1].symbol.as_str(), "FAR");
    assert!(
        bare.iter().all(|f| f.order_client_id == key("one")),
        "all under the one combo order client id"
    );

    let partials = evs.iter().filter(|e| matches!(e, Event::OrderPartiallyFilled(_))).count();
    let terminal = evs.iter().filter(|e| matches!(e, Event::OrderFilled(_))).count();
    assert_eq!(partials, 1, "legs 0..n-1 wrap as partials");
    assert_eq!(terminal, 1, "exactly ONE terminal event for the combo");
}

/// Leg RATIOS scale each leg's quantity (`|ratio| x units`) and weight its price in the net.
#[test]
fn ratios_scale_leg_quantities_and_weight_the_net() {
    let mut c = client();
    // a 1x2 ratio spread, 3 units: buy 1xNEAR, sell 2xFAR => net = 100 - 2*94 = -88.
    let spec = OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 3.0,
        legs: vec![
            OrderComboLeg { symbol: "NEAR".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "FAR".into(), ratio: -2, limit: None },
        ],
        net_limit: Some(-88.0),
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    submit_combo(&mut c, "rr", &spec);
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2);
    assert_eq!((fills[0].size, fills[0].side), (3.0, 1), "|1| x 3 units");
    assert_eq!((fills[1].size, fills[1].side), (6.0, -1), "|-2| x 3 units");
}

/// A combo MARKET (no net limit) has no crossing trigger — it fills as soon as every leg
/// carries a FRESH mark (the freshness gate applies to market combos too; see
/// `a_filled_combos_marks_never_resurrect_for_a_later_combo` for the stale side).
#[test]
fn a_market_combo_fills_once_every_leg_is_marked() {
    let mut c = client();
    submit_combo(&mut c, "mk", &spread(1, None));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    assert!(fills_of(&c).is_empty(), "still missing a leg mark");
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    assert_eq!(fills_of(&c).len(), 2, "no crossing test — fills on the mark");
    assert!(fills_of(&c).iter().all(|f| !f.is_maker), "a market combo books taker");
}

/// Slippage is applied per leg, adversely to that LEG's own side (the buy leg pays up, the sell
/// leg receives less) — not to the net. And the net LIMIT binds PRE-slippage: the trigger
/// compares raw quotes (raw net 6 == limit 6 fills), so the EXECUTED net lands through the
/// limit by slippage × gross — the documented convention (see `fill_combos`), identical to the
/// single-symbol path (`FillModelBar` triggers on raw bar prices, `emit_fill` slips after) and
/// to LEAN's `ComboLimitFill`. This test PINS that convention: if slippage ever moves into the
/// trigger, the fill here disappears and this fails — make that change deliberately.
#[test]
fn slippage_is_adverse_per_leg_side() {
    let mut c = ExecutionClientPaper::new(Venue::Deribit, "COMBO", 0.01, 0.0, 0.0);
    submit_combo(&mut c, "sl", &spread(1, Some(6.0)));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2, "raw net 6 == limit => fills, slippage NOT in the trigger");
    assert_eq!(fills[0].price, 100.0 * 1.01, "the BUY leg slips up");
    assert_eq!(fills[1].price, 94.0 * 0.99, "the SELL leg slips down");
    // executed net = 101 - 93.06 = 7.94: through the 6 limit by slippage × gross (1.94), the
    // pre-slippage-binding law made visible.
    let executed_net = fills[0].price - fills[1].price;
    assert!((executed_net - 7.94).abs() < 1e-9, "executed net {executed_net} != 7.94");
    assert!(executed_net > 6.0, "the executed net is through the pre-slippage limit");
}

/// A resting combo cancels as ONE order — all legs at once, one cancel event.
#[test]
fn cancel_removes_the_whole_combo() {
    let mut c = client();
    submit_combo(&mut c, "cx", &spread(1, Some(6.0)));
    c.cancel(key("cx"), &table(), vike_model::OrderCancelIntent::Unspecified).unwrap();
    assert!(c.combos.is_empty(), "the whole combo left the book");
    let cancels = drain(&mut c).iter().filter(|e| matches!(e, Event::OrderCanceled(_))).count();
    assert_eq!(cancels, 1, "one order, one cancel");
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    assert!(fills_of(&c).is_empty(), "a canceled combo never fills");
}

/// OFF-PATH BYTE-IDENTITY: an ordinary (non-combo) order records NO combo state at all, so the
/// combo path cannot perturb the r7-gated single-symbol semantics.
#[test]
fn a_non_combo_order_records_no_combo_state() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    let req = OrderRequest {
        order_client_id: key("plain"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    assert!(req.combo_legs.is_empty(), "the default request is not a combo");
    c.submit(&req, &table()).unwrap();
    assert!(c.combos.is_empty(), "no combo recorded");
    c.on_bar(&Bar {
        timestamp: 1,
        open: 100.0,
        high: 101.0,
        low: 99.0,
        close: 100.0,
        volume: 0.0,
        symbol: None,
    });
    assert!(c.leg_marks.is_empty(), "no marks recorded on a combo-free run");
    assert_eq!(c.pending.len(), 0, "and the ordinary order filled as before");
    assert_eq!(fills_of(&c).len(), 1);
}

/// A bar with no explicit bid/ask falls back to its close for both sides — combos still work
/// on plain OHLC series.
#[test]
fn legs_fall_back_to_close_without_a_quote() {
    let mut c = client();
    submit_combo(&mut c, "fb", &spread(1, Some(6.0)));
    for (symbol_name, close) in [("NEAR", 100.0), ("FAR", 94.0)] {
        c.on_bar(&Bar {
            timestamp: 1,
            open: close,
            high: close,
            low: close,
            close,
            volume: 0.0,
            symbol: Some(symbol_name.into()),
        });
    }
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2, "net = 100 - 94 = 6 crosses the 6 limit off closes alone");
    assert_eq!(fills[0].price, 100.0);
    assert_eq!(fills[1].price, 94.0);
}

/// `ExecutionClientPaperMulti` has no book for a combo (empty symbol, legs across instruments),
/// so it REJECTS terminally rather than dropping or half-routing it — the dead-path rule.
#[test]
fn the_multi_router_rejects_a_combo_terminally() {
    let mut multi = ExecutionClientPaperMulti::new();
    multi.add_book(ExecutionClientPaper::new(Venue::Deribit, "NEAR", 0.0, 0.0, 0.0));
    multi.submit(&build_combo(&spread(1, Some(6.0)), key("mc")).expect("valid"), &table()).unwrap();
    let evs: Vec<Event> = std::iter::from_fn(|| multi.poll_events()).collect();
    assert!(
        evs.iter().any(|e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key("mc"))),
        "an unroutable combo terminalizes as OrderRejected, never vanishes: {evs:?}"
    );
}

// ---- leg-mark freshness discipline (adversarial-review MAJOR fix) ----

/// RESURRECTION is dead: a filled combo's marks are dropped with it, so a later combo on the
/// same legs can NEVER fill off prices recorded during the earlier combo's life — no matter
/// how many bars pass in between and regardless of which symbol's bar triggers the pass
/// (`fill_combos` runs on every bar). It fills only once EVERY leg has printed fresh.
#[test]
fn a_filled_combos_marks_never_resurrect_for_a_later_combo() {
    let mut c = client();
    submit_combo(&mut c, "a", &spread(1, Some(6.0)));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    assert_eq!(fills_of(&c).len(), 2, "combo A fills");
    assert!(c.leg_marks.is_empty(), "the book emptied => every mark dropped with it");

    // many bars pass with NO combo resting — nothing is recorded (and nothing lingers)
    for ts in [100_000, 200_000, 300_000] {
        c.on_bar_sides(&quoted_bar(ts, "NEAR", 99.0, 100.0), Some(&quote_sides(ts, 99.0, 100.0)));
        c.on_bar_sides(&quoted_bar(ts, "FAR", 94.0, 95.0), Some(&quote_sides(ts, 94.0, 95.0)));
    }
    assert!(c.leg_marks.is_empty(), "no combo resting => no marks accumulate");

    // a combo MARKET on the same legs, ~1000 bars after A's life. The next bar — ANY
    // symbol — must not fill it off A-era (or idle-era) prices.
    submit_combo(&mut c, "b", &spread(1, None));
    c.on_bar_sides(
        &quoted_bar(1_000_000, "OTHER", 1.0, 2.0),
        Some(&quote_sides(1_000_000, 1.0, 2.0)),
    );
    assert_eq!(fills_of(&c).len(), 2, "no fill off dead marks");
    c.on_bar_sides(
        &quoted_bar(1_000_000, "NEAR", 99.0, 100.0),
        Some(&quote_sides(1_000_000, 99.0, 100.0)),
    );
    assert_eq!(fills_of(&c).len(), 2, "one fresh leg is not enough — FAR has not printed");
    c.on_bar_sides(
        &quoted_bar(1_000_000, "FAR", 94.0, 95.0),
        Some(&quote_sides(1_000_000, 94.0, 95.0)),
    );
    assert_eq!(fills_of(&c).len(), 4, "fills exactly when every leg has a FRESH print");
}

/// WITHIN-LIFE SKEW is dead: a resting combo whose leg goes dark stops triggering — the other
/// leg's prints cannot cross against the dark leg's old mark, because `A(t) + B(t−N)` is a net
/// that never coexisted. Under the default bound (0 = same-ts) one stale pass is already too
/// many.
#[test]
fn a_leg_that_stops_printing_stops_the_combo() {
    let mut c = client();
    submit_combo(&mut c, "sk", &spread(1, Some(5.0))); // needs net <= 5
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0))); // net = 100 - 94 = 6 > 5 — rests
    assert!(fills_of(&c).is_empty());

    // NEAR goes dark; FAR keeps printing at a bid that WOULD cross against NEAR's ts=1 mark
    // (100 - 95 = 5 <= 5). It must never trigger.
    for ts in 2..8 {
        c.on_bar_sides(&quoted_bar(ts, "FAR", 95.0, 96.0), Some(&quote_sides(ts, 95.0, 96.0)));
        assert!(fills_of(&c).is_empty(), "no fill off a dark leg (pass ts {ts})");
    }
    assert_eq!(c.combos.len(), 1, "the whole combo just rests");

    // NEAR prints again — on the pass where both marks share the current ts, it may trigger.
    c.on_bar_sides(&quoted_bar(8, "NEAR", 99.0, 100.0), Some(&quote_sides(8, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(8, "FAR", 95.0, 96.0), Some(&quote_sides(8, 95.0, 96.0)));
    assert_eq!(fills_of(&c).len(), 2, "coexisting fresh legs => the combo fills");
}

/// `combo_mark_staleness_ms` mirrors the engine's `max_price_staleness_ms` convention: strict
/// `age > bound`, so a mark exactly at the bound is still fresh and one past it is not.
#[test]
fn a_widened_staleness_bound_admits_recent_marks_and_refuses_older_ones() {
    // bound 10: NEAR marked at ts=1, FAR triggers the pass at ts=11 — age 10 == bound, fresh.
    let mut c = client();
    c.combo_mark_staleness_ms = 10;
    submit_combo(&mut c, "w1", &spread(1, Some(6.0)));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(11, "FAR", 94.0, 95.0), Some(&quote_sides(11, 94.0, 95.0)));
    assert_eq!(fills_of(&c).len(), 2, "age == bound is fresh (strict >)");

    // same shape, FAR at ts=12 — NEAR's age 11 > 10, stale => the whole combo rests.
    let mut c = client();
    c.combo_mark_staleness_ms = 10;
    submit_combo(&mut c, "w2", &spread(1, Some(6.0)));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(12, "FAR", 94.0, 95.0), Some(&quote_sides(12, 94.0, 95.0)));
    assert!(fills_of(&c).is_empty(), "age > bound is stale — no leg fills");
    assert_eq!(c.combos.len(), 1);
}

// ---- contingency links on combos are rejected loudly (adversarial-review fix) ----

/// A combo carrying ANY contingency link (OTO parent, OCO links, or an explicit contingency
/// type) is terminally REJECTED at submit: the hold/cascade machinery enforces against the
/// single-symbol book only, and silently recording unenforced links is the failure mode this
/// guards. No `OrderAccepted`, nothing rests, nothing ever fills.
#[test]
fn a_combo_carrying_contingency_links_is_rejected_terminally() {
    type Mutator = fn(&mut OrderRequest);
    let cases: Vec<(&str, Mutator)> = vec![
        ("parent_order_id", |r| r.parent_order_id = Some(key("entry"))),
        ("linked_order_ids", |r| r.linked_order_ids = vec![key("sib")]),
        ("contingency_type", |r| r.contingency_type = Some(vike_model::ContingencyType::Oco)),
    ];
    for (field, mutate) in cases {
        let mut c = client();
        let mut req = build_combo(&spread(1, Some(6.0)), key("cl")).expect("valid");
        mutate(&mut req);
        c.submit(&req, &table()).unwrap();
        let evs = drain(&mut c);
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key("cl"))),
            "{field}: a linked combo terminalizes as OrderRejected: {evs:?}"
        );
        assert!(
            !evs.iter().any(|e| matches!(e, Event::OrderAccepted(_))),
            "{field}: never accepted"
        );
        assert!(c.combos.is_empty(), "{field}: nothing rests");
        assert!(c.contingency.is_empty(), "{field}: no unenforceable link is recorded");
        assert!(c.expiry.is_empty(), "{field}: no deadline is recorded");
        c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
        c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
        assert!(fills_of(&c).is_empty(), "{field}: a rejected combo never fills");
    }
}

/// The one contingency direction that IS enforced against the combo book: a PLAIN order
/// OCO-linked to a resting combo cancels the combo — as ONE order, all legs at once — when the
/// plain order fills. (The combo itself carries no links, so it was legitimately accepted.)
#[test]
fn a_plain_oco_fill_cancels_its_resting_combo_sibling() {
    let mut c = client();
    submit_combo(&mut c, "cb", &spread(1, Some(6.0)));
    let plain = OrderRequest {
        order_client_id: key("pl"),
        venue: vike_model::Venue::Deribit,
        symbol: "COMBO".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        linked_order_ids: keys(&["cb"]),
        ..Default::default()
    };
    c.submit(&plain, &table()).unwrap();
    // the plain market order fills on its own symbol's first bar (the single-symbol pass, which a
    // leg's bar never runs), and that OCO-cancels the combo BEFORE fill_combos runs.
    c.on_bar_sides(&quoted_bar(1, "COMBO", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    assert!(c.combos.is_empty(), "the combo sibling left the book with all its legs");
    let evs = drain(&mut c);
    assert!(
        evs.iter().any(|e| matches!(e, Event::OrderCanceled(x)
                if x.order_client_id == key("cb")
                    && x.cause == vike_model::events::CancelCause::Oco)),
        "one OrderCanceled(oco) for the combo: {evs:?}"
    );
    // and it can never fill afterwards, even once both legs print
    c.on_bar_sides(&quoted_bar(2, "NEAR", 99.0, 100.0), Some(&quote_sides(2, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(2, "FAR", 94.0, 95.0), Some(&quote_sides(2, 94.0, 95.0)));
    assert_eq!(fills_of(&c).len(), 1, "only the plain order's own fill exists");
    assert!(c.leg_marks.is_empty(), "no combo resting => marks were dropped");
}

/// An OUO link between a plain order and a combo is refused in words at the submit of whichever
/// arrives second: this book never resizes a combo, so the link would never be enforced. The first
/// rests untouched; an OCO link to a combo is still taken (above).
#[test]
fn an_ouo_link_to_a_combo_is_refused_from_either_side() {
    let ouo_leg = |order_client_id: &str, linked: &str| OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Deribit,
        symbol: "COMBO".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(200.0),
        contingency_type: Some(vike_model::ContingencyType::Ouo),
        linked_order_ids: vec![key(linked)],
        ..Default::default()
    };
    let refused = |evs: &[Event], order_client_id: &str| {
        evs.iter().any(|e| {
            matches!(e, Event::OrderRejected(r) if r.order_client_id == key(order_client_id)
                && vike_execution::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "")
                    .contains("never resizes a combo"))
        })
    };
    // the combo first, then the OUO order linking it
    let mut c = client();
    submit_combo(&mut c, "cb", &spread(1, Some(6.0)));
    c.submit(&ouo_leg("pl", "cb"), &table()).unwrap();
    let evs = drain(&mut c);
    assert!(refused(&evs, "pl"), "{evs:?}");
    assert!(c.pending.is_empty() && c.contingency.is_empty(), "the OUO order rests nowhere");
    assert_eq!(c.combos.len(), 1, "the combo rests on");
    // the OUO order first, then the combo it links
    let mut c = client();
    c.submit(&ouo_leg("pl", "cb"), &table()).unwrap();
    submit_combo(&mut c, "cb", &spread(1, Some(6.0)));
    let evs = drain(&mut c);
    assert!(refused(&evs, "cb"), "{evs:?}");
    assert!(c.combos.is_empty(), "the combo rests nowhere");
    assert_eq!(c.pending.len(), 1, "the OUO order rests on");
}

// ---- a combo priced by its legs (wave 6: `OrderComboLeg::limit`, `vike_model::combo_legs_cross`) ----

/// The spread priced by its legs: `NEAR` at `near` or better, `FAR` at `far` or better.
fn by_legs(side: i32, near: f64, far: f64) -> OrderCombo {
    let mut spec = spread(side, None);
    spec.legs[0].limit = Some(near);
    spec.legs[1].limit = Some(far);
    spec
}

/// Bought, each leg fills at the price that crossed ITS limit (the bought leg's ask at or below,
/// the sold leg's bid at or above), not at the limit; one order, one terminal event, booked maker.
#[test]
fn buying_a_combo_priced_by_its_legs_fills_every_leg_at_its_crossing_price() {
    let mut c = client();
    submit_combo(&mut c, "lg", &by_legs(1, 101.0, 93.0));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    assert!(fills_of(&c).is_empty(), "one leg marked is not enough");
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2, "both legs filled");
    assert_eq!(
        (fills[0].side, fills[0].size, fills[0].price),
        (1, 1.0, 100.0),
        "buy NEAR at its ask"
    );
    assert_eq!(
        (fills[1].side, fills[1].size, fills[1].price),
        (-1, 1.0, 94.0),
        "sell FAR at its bid"
    );
    assert!(fills.iter().all(|f| f.is_maker), "a limit combo books maker");
    assert!(c.combos.is_empty(), "the combo left the book");
    let evs = drain(&mut c);
    assert_eq!(evs.iter().filter(|e| matches!(e, Event::OrderFilled(_))).count(), 1);
    assert_eq!(evs.iter().filter(|e| matches!(e, Event::OrderPartiallyFilled(_))).count(), 1);
}

/// All or none, leg by leg: a net that would cross is not enough while one leg misses its own
/// limit, and two legs that cross on DIFFERENT passes never fill together (the fresh-mark gate).
#[test]
fn a_combo_priced_by_its_legs_fills_every_leg_or_none() {
    let mut c = client();
    submit_combo(&mut c, "an", &by_legs(1, 100.0, 95.0)); // the limits' net is 5
    // NEAR's ask 98 crosses; FAR's bid 94 misses its 95, though the net 98 - 94 = 4 is under 5
    c.on_bar_sides(&quoted_bar(1, "NEAR", 97.0, 98.0), Some(&quote_sides(1, 97.0, 98.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    assert!(fills_of(&c).is_empty(), "one leg short of its limit: no leg fills");
    // FAR now crosses alone, against NEAR's mark of an earlier pass
    c.on_bar_sides(&quoted_bar(2, "FAR", 95.0, 96.0), Some(&quote_sides(2, 95.0, 96.0)));
    assert!(fills_of(&c).is_empty(), "a leg crossed on an earlier pass does not count");
    assert_eq!(c.combos.len(), 1, "the whole combo rests on");
    // both cross on the same pass
    c.on_bar_sides(&quoted_bar(3, "NEAR", 99.0, 100.0), Some(&quote_sides(3, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(3, "FAR", 95.0, 96.0), Some(&quote_sides(3, 95.0, 96.0)));
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2, "every leg fills together");
    assert_eq!(
        (fills[0].price, fills[1].price),
        (100.0, 95.0),
        "each at the touch that met its limit"
    );
}

/// Sold, every leg flips: the +1 leg SELLS at a bid at or above its limit, the -1 leg BUYS at an
/// ask at or below its own.
#[test]
fn selling_a_combo_priced_by_its_legs_flips_every_leg() {
    let mut c = client();
    submit_combo(&mut c, "sl", &by_legs(-1, 99.0, 95.0));
    c.on_bar_sides(&quoted_bar(1, "NEAR", 99.0, 100.0), Some(&quote_sides(1, 99.0, 100.0)));
    c.on_bar_sides(&quoted_bar(1, "FAR", 94.0, 95.0), Some(&quote_sides(1, 94.0, 95.0)));
    let fills = fills_of(&c);
    assert_eq!(fills.len(), 2);
    assert_eq!((fills[0].side, fills[0].price), (-1, 99.0), "the +1 leg sells at its bid");
    assert_eq!((fills[1].side, fills[1].price), (1, 95.0), "the -1 leg buys at its ask");
}

/// A request `OrderCombo::validate` refuses never reaches the combo book, in the model's own words
/// (the simulator's too): leg limits beside a net, a leg with no limit, a leg limit that is not
/// finite, one instrument in two legs; nor does a lifetime other than GTC, by the books' rule
/// `OrderCombo::book_lifetime_refusal`. A caller driving the book directly can hand one over; it is
/// refused, never accepted, rests nowhere and never expires.
#[test]
fn a_combo_the_models_rule_refuses_is_refused_in_its_words() {
    type Mutator = fn(&mut OrderRequest);
    let cases: Vec<(&str, Mutator)> = vec![
        ("never both", |r| r.price = Some(6.0)),
        ("every leg states one or none does", |r| r.combo_legs[1].limit = None),
        ("limit must be finite", |r| r.combo_legs[1].limit = Some(f64::NAN)),
        ("NEAR twice", |r| r.combo_legs[1].symbol = "NEAR".into()),
        ("as a GTC order, not a", |r| {
            r.time_in_force = TimeInForce::Gtd;
            r.gtd_expiry = Some(1_000);
        }),
    ];
    for (words, mutate) in cases {
        let mut c = client();
        let mut req = build_combo(&by_legs(1, 101.0, 93.0), key("mx")).expect("valid");
        mutate(&mut req);
        c.submit(&req, &table()).unwrap();
        c.on_bar_sides(
            &quoted_bar(1_000, "NEAR", 99.0, 100.0),
            Some(&quote_sides(1_000, 99.0, 100.0)),
        );
        c.on_bar_sides(
            &quoted_bar(1_000, "FAR", 94.0, 95.0),
            Some(&quote_sides(1_000, 94.0, 95.0)),
        );
        let evs = drain(&mut c);
        let shown = |r: &vike_model::events::OrderRejected| {
            vike_execution::testing::said(
                r.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )
        };
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key("mx")
                && shown(r).contains(words) && shown(r).ends_with("refused, nothing rests"))),
            "{words}: {evs:?}"
        );
        let accepted_or_expired =
            |e: &Event| matches!(e, Event::OrderAccepted(_) | Event::OrderExpired(_));
        assert!(!evs.iter().any(accepted_or_expired), "{words}: never accepted, never expires");
        assert!(fills_of(&c).is_empty() && c.combos.is_empty(), "{words}: nothing rests or fills");
    }
}

/// **A leg's unit is read from the catalog once per symbol** (`leg_units`): a second combo on the same legs adds no
/// read.
#[test]
fn a_legs_unit_is_read_once_per_symbol() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "COMBO", 0.0, 0.0, 0.0);
    for (at, order) in [(1, "a"), (2, "b")] {
        submit_combo(&mut c, order, &spread(1, None));
        c.on_bar_sides(&quoted_bar(at, "NEAR", 99.0, 100.0), Some(&quote_sides(at, 99.0, 100.0)));
        c.on_bar_sides(&quoted_bar(at, "FAR", 94.0, 95.0), Some(&quote_sides(at, 94.0, 95.0)));
    }
    assert_eq!(fills_of(&c).len(), 4, "both combos filled");
    let kept: Vec<&str> = c.leg_units.iter().map(|(symbol, _)| symbol.as_str()).collect();
    assert_eq!(kept, ["NEAR", "FAR"], "each leg's unit kept once");
}

/// **A resting order of the book's own symbol is judged on that symbol's bars only, never a combo leg's**: a buy limit
/// at 90 on BTCUSDT rests through NEAR's leg bar at 50 (whose range crosses it) and fills on BTCUSDT's next bar that
/// reaches 90, with no combo and with one resting (whose leg bars a single book takes).
#[test]
fn a_resting_order_is_judged_on_its_own_symbols_bar_never_a_legs() {
    let own = |at: i64, open: f64, low: f64| Bar::ohlcv(at, open, open + 1.0, low, open, 10.0);
    let leg = Bar { symbol: Some(Symbol::new("NEAR")), ..own(1_500, 50.0, 49.0) };
    let buy = OrderRequest {
        order_client_id: key("own-limit"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        time_in_force: TimeInForce::Gtc,
        ..Default::default()
    };
    for resting_combo in [false, true] {
        let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
        if resting_combo {
            // never fills: no bar of its second leg comes
            submit_combo(&mut c, "cb", &spread(1, None));
        }
        c.on_bar(&own(1_000, 100.0, 99.0));
        c.submit(&buy, &table()).unwrap();
        c.on_bar(&leg);
        assert!(fills_of(&c).is_empty(), "combo {resting_combo}: no fill on another symbol's bar");
        c.on_bar(&own(2_000, 95.0, 89.0));
        let fills: Vec<(Symbol, f64)> = fills_of(&c).iter().map(|f| (f.symbol, f.price)).collect();
        let want = [(Symbol::new("BTCUSDT"), 90.0)];
        assert_eq!(fills, want, "combo {resting_combo}: its own bar fills it");
    }
}
