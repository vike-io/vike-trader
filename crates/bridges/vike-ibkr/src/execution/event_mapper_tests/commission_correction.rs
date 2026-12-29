//! The commission adjustment (decision 0238): a commission for a fill that already went out.

use super::*;

// ---- the commission adjustment (decision 0238): a commission for a fill that already went out ---------------------------

/// The `CommissionCorrection`s a mapper call produced, as `(trade id, extra commission, currency)`; any other event fails the test.
fn adjustments(evs: Vec<Event>) -> Vec<(String, f64, String)> {
    evs.into_iter()
        .map(|e| match e {
            Event::CommissionCorrection(a) => (
                a.trade_id.to_string(),
                a.extra_commission,
                vike_model::asset_word(&a.commission_asset).to_string(),
            ),
            other => panic!("expected only fee adjustments, got {other:?}"),
        })
        .collect()
}

/// A fill that joined its commission the ordinary way (the execution, then the report): 4 of 10, commission 1.00 USD.
fn mapper_with_a_joined_fill() -> EventMapper {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    let joined = real_commission(&mut m, "e1", 1.00);
    assert_matches!(joined.as_slice(), [Event::Fill(f), Event::OrderPartiallyFilled(_)] if f.commission == 1.00);
    m
}

/// **Commission AFTER the fill, revised once, by the difference to the fill's own commission.** The fill went out with 1.00; IB
/// corrects it to 1.25: the adjustment carries 0.25 MORE than the fill, in total, in the fee's currency, naming the fill's
/// own trade id, order, symbol, price and time, so the engine books it once.
#[test]
fn a_revised_commission_for_an_emitted_fill_is_a_commission_correction_by_the_difference() {
    let mut m = mapper_with_a_joined_fill();
    let out = real_commission(&mut m, "e1", 1.25);
    match out.as_slice() {
        [Event::CommissionCorrection(a)] => {
            assert!((a.extra_commission - 0.25).abs() < 1e-12, "{}", a.extra_commission);
            assert_eq!(vike_model::asset_word(&a.commission_asset), "USD");
            assert_eq!(
                (a.trade_id.text().as_str(), a.order_client_id, a.symbol.as_str(), a.venue.word()),
                ("e1", key("order-client-id-A"), "AAPL.SMART.USD", "ibkr")
            );
            assert_eq!((a.last_price, a.timestamp), (190.0, 1));
        }
        other => panic!("expected one FeeAdjustment, got {other:?}"),
    }
}

/// **Adjusted twice**: each report states the TOTAL, relative to the fill's own commission, so the second adjustment carries
/// 0.40 (not 0.15 on top of 0.25) and the engine books the change; a third back down carries 0.10.
#[test]
fn a_commission_adjusted_twice_states_the_total_each_time() {
    let mut m = mapper_with_a_joined_fill();
    let first = adjustments(real_commission(&mut m, "e1", 1.25));
    let second = adjustments(real_commission(&mut m, "e1", 1.40));
    let third = adjustments(real_commission(&mut m, "e1", 1.10));
    assert!((first[0].1 - 0.25).abs() < 1e-12);
    assert!((second[0].1 - 0.40).abs() < 1e-12, "the cumulative extra, not the step: {second:?}");
    assert!((third[0].1 - 0.10).abs() < 1e-12, "{third:?}");
    assert_eq!((first.len(), second.len(), third.len()), (1, 1, 1));
}

/// **A duplicate emits nothing**: IB re-sending the figure it sent, a `reqExecutions` replay of the pair, the same
/// revision twice. The fill's own commission (1.00) is also "already told".
#[test]
fn a_repeated_commission_emits_nothing() {
    let mut m = mapper_with_a_joined_fill();
    assert!(real_commission(&mut m, "e1", 1.00).is_empty(), "the fee the fill carried");
    assert_eq!(adjustments(real_commission(&mut m, "e1", 1.25)).len(), 1);
    assert!(real_commission(&mut m, "e1", 1.25).is_empty(), "the revision again");
    // A replayed execDetails is inert (the `emitted` index), so the replayed pair changes nothing either.
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert!(real_commission(&mut m, "e1", 1.25).is_empty());
    assert!(m.commissions.is_empty(), "nothing parked");
}

/// **Commission BEFORE the fill** (IB delivers the halves in either order): the parked commission joins the execution,
/// the fill carries it, and a LATER revision is a commission adjustment against that figure.
#[test]
fn a_commission_that_came_before_its_fill_is_the_fills_commission_and_a_later_revision_adjusts_it()
{
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(
        real_commission(&mut m, "e1", 1.00).is_empty(),
        "parked: its execution has not arrived"
    );
    let joined = execution_raw(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert_matches!(joined.as_slice(), [Event::Fill(f), Event::OrderPartiallyFilled(_)] if f.commission == 1.00);
    let out = adjustments(real_commission(&mut m, "e1", 1.50));
    assert_eq!(out.len(), 1);
    assert!((out[0].1 - 0.50).abs() < 1e-12, "{out:?}");
}

/// **A fill booked with its commission UNKNOWN is corrected by the real commission**: the cancel-held release books 0.0 with no
/// currency, and the report that comes later goes out as an adjustment carrying all of it, once, and then again as a
/// revision when IB changes it.
#[test]
fn a_fill_booked_with_an_unknown_commission_is_corrected_by_the_late_commission_and_its_revision() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let w = CANCEL_COMMISSION_WAIT_MS;
    assert!(m.release_held_cancels(0, w).is_empty());
    let released = m.release_held_cancels(w, w);
    assert_matches!(released.as_slice(), [Event::Fill(f), _, Event::OrderCanceled(_)] if f.commission == 0.0);

    let first = adjustments(real_commission(&mut m, "e1", 1.00));
    assert_eq!(first, vec![("e1".to_string(), 1.00, "USD".to_string())]);
    assert!(real_commission(&mut m, "e1", 1.00).is_empty(), "the replay of the same report");
    let second = adjustments(real_commission(&mut m, "e1", 1.04));
    assert_eq!(second, vec![("e1".to_string(), 1.04, "USD".to_string())]);
}

/// What a correction is NOT: a currency other than the one the commission was stated in, a non-finite figure, and an exactly-0.0
/// report over a commission that is already non-zero (an unset protobuf field cannot be told from a real zero and must never undo
/// a commission). Each emits nothing, and the next honest report still lands.
#[test]
fn a_report_that_cannot_be_a_correction_emits_nothing() {
    let mut m = mapper_with_a_joined_fill();
    let other_currency = m.on_commission_report(IbkrCommissionReport {
        exec_id: "e1".into(),
        commission: 1.25,
        currency: "EUR".into(),
    });
    assert!(other_currency.is_empty(), "another currency than the fee was stated in");
    assert!(real_commission(&mut m, "e1", f64::NAN).is_empty());
    assert!(real_commission(&mut m, "e1", f64::INFINITY).is_empty());
    assert!(real_commission(&mut m, "e1", 0.0).is_empty(), "an unset field is not a refund");
    // none of that moved what the engine was told: the honest revision is still 0.25 over the fill's commission.
    let out = adjustments(real_commission(&mut m, "e1", 1.25));
    assert!((out[0].1 - 0.25).abs() < 1e-12, "{out:?}");
    // ...and a rebate (negative) is a legitimate figure.
    let rebate = adjustments(real_commission(&mut m, "e1", -0.10));
    assert!((rebate[0].1 + 1.10).abs() < 1e-12, "{rebate:?}");
}

/// An order nobody taught emits no fill, so there is no commission to correct: its late commission is the no-op it always was.
#[test]
fn a_commission_for_an_untaught_fill_is_not_a_commission_correction() {
    let mut m = mapper_with_a_partly_filled_open_order("order-client-id-open");
    assert!(overnight_execution_of(&mut m, 55, "order-client-id-open", "e1", 4.0).is_empty());
    assert!(commission_raw(&mut m, "e1").is_empty(), "joined, nothing emitted");
    assert!(m.commission_book.is_empty(), "no fill went out, so no fee was told");
    assert!(real_commission(&mut m, "e1", 2.0).is_empty());
}

/// The commission book is bounded like `emitted`: past the cap the OLDEST execution's late report is a no-op again, the newest
/// stay correctable.
#[test]
fn the_commission_book_is_bounded_oldest_first() {
    let mut m = mapper_submitted("order-client-id-A", 101, (MAX_EMITTED_EXECUTION_IDS + 10) as f64);
    for i in 0..=MAX_EMITTED_EXECUTION_IDS {
        let id = format!("x{i}");
        let _ = execution_raw(&mut m, 101, "order-client-id-A", &id, 1.0);
        let _ = real_commission(&mut m, &id, 1.0);
    }
    assert_eq!(m.commission_book.len(), MAX_EMITTED_EXECUTION_IDS);
    assert!(real_commission(&mut m, "x0", 2.0).is_empty(), "the oldest was forgotten");
    let newest = format!("x{MAX_EMITTED_EXECUTION_IDS}");
    assert_eq!(adjustments(real_commission(&mut m, &newest, 2.0)).len(), 1);
}

/// `exec`, with the bare fills kept (the helper above drops them).
fn execution_raw(
    m: &mut EventMapper,
    order_id: i32,
    order_client_id: &str,
    exec_id: &str,
    shares: f64,
) -> Vec<Event> {
    m.on_execution_details(IbkrExecutionDetails {
        order_id,
        order_ref: order_client_id.into(),
        exec_id: exec_id.into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares,
        price: 190.0,
        ts: 1,
        ..Default::default()
    })
}
