//! A `Modify` is sized with the multiplier of the open order it names.
use super::*;
use vike_model::Venue;

// ---------------------------------------------------------------------------------------------
// A `Modify` IS SIZED WITH THE MULTIPLIER OF THE ORDER IT NAMES
// ---------------------------------------------------------------------------------------------
//
// A `Modify` names an order client id and nothing else, so the edge reads which instrument that id
// rests on off the published OPEN order. This used to be a pinned residual — "a modify is sized
// unmultiplied because it names no instrument" — which let a `Submit` that passed small be
// modified UP on a multiplier engine and checked at 1.0.

/// **THE TABLE for a `Modify`.** One ceiling (1000), many snapshots: a priced modify is refused
/// exactly when `|new qty| · |new price| · multiplier` is above it, the multiplier being the one of
/// the engine that holds the OPEN order the order client id names, for that order's symbol — and an order the
/// published snapshot does not hold sizes at 1.0, which is what every row here did before the edge
/// could resolve one. The read-only dry-run says the same words the executing gate does.
///
/// ⚠ KILL PROOF 1: put the `1.0` back in the `Modify` arm of `notional_reason` (size
/// `(qty, price, 1.0)` whatever the snapshot says) and every row that expects a refusal flips to
/// accepted — `resolved, multiplier 100`, `the ALT order`, `PARTIALLY_FILLED`, `SUBMITTED`. KILL
/// PROOF 2: match the order client id on terminal orders too (drop the `is_terminal` test in
/// `order_value`) and the `FILLED` row flips to refused. KILL PROOF 3: look the block up by
/// bare venue instead of by the order's route key and the `ALT` rows swap their verdicts.
#[test]
fn a_modify_is_sized_with_the_multiplier_of_the_order_it_names() {
    use vike_model::OrderStatus;
    // (label, published roster, published orders, the order client id the modify names, qty, price, refused?)
    type Row = (
        &'static str,
        Vec<vike_execution::VenueBlock>,
        Vec<vike_execution::OrderView>,
        &'static str,
        f64,
        f64,
        bool,
    );
    let hl = |m: f64| vec![block("hyperliquid", "BTC", m)];
    let two_books =
        || vec![block("hyperliquid", "BTC", 1.0), block("hyperliquid#ALT", "BTC", 100.0)];
    let on_hl = |order_client_id: &str, status: OrderStatus| {
        vec![published_order(order_client_id, "hyperliquid", None, "BTC", status)]
    };
    let rows: Vec<Row> = vec![
        // The case this change exists for: 1 x 20 is 20 unmultiplied and 2000 on the engine the
        // order rests on.
        (
            "resolved, multiplier 100: 1 x 20 x 100 = 2000 is over (1.0 would say 20, under)",
            hl(100.0),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            1.0,
            20.0,
            true,
        ),
        (
            "resolved, multiplier 100: exactly at the cap (1 x 10 x 100)",
            hl(100.0),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            1.0,
            10.0,
            false,
        ),
        (
            "resolved, multiplier 100: a negative qty is a magnitude",
            hl(100.0),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            -1.0,
            20.0,
            true,
        ),
        // A multiplier of 1 is today's arithmetic, bit for bit.
        (
            "resolved, multiplier 1: exactly at the cap (10 x 100)",
            hl(1.0),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            10.0,
            100.0,
            false,
        ),
        (
            "resolved, multiplier 1: just over (10 x 100.01)",
            hl(1.0),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            10.0,
            100.01,
            true,
        ),
        // Every OPEN status resolves — a modify arriving before the order is accepted is sized with
        // the instrument it will rest on.
        (
            "resolved while PARTIALLY_FILLED",
            hl(100.0),
            on_hl("c1", OrderStatus::PartiallyFilled),
            "c1",
            1.0,
            20.0,
            true,
        ),
        (
            "resolved while SUBMITTED, before the venue accepted it",
            hl(100.0),
            on_hl("c1", OrderStatus::Submitted),
            "c1",
            1.0,
            20.0,
            true,
        ),
        // What the snapshot does not hold sizes at 1.0 — exactly today's behaviour.
        (
            "no published order: 1.0, the order client id may be too new for the last publish",
            hl(100.0),
            vec![],
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "a different order client id is published: this one is unknown, 1.0",
            hl(100.0),
            on_hl("other", OrderStatus::Accepted),
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "a TERMINAL order (FILLED) of that order client id lends nothing: 1.0",
            hl(100.0),
            on_hl("c1", OrderStatus::Filled),
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "a TERMINAL order (CANCELED) of that order client id lends nothing: 1.0",
            hl(100.0),
            on_hl("c1", OrderStatus::Canceled),
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "a TERMINAL order (REJECTED) lends nothing: 10 x 100 stays exactly at the cap",
            hl(100.0),
            on_hl("c1", OrderStatus::Rejected),
            "c1",
            10.0,
            100.0,
            false,
        ),
        // WHICH engine's multiplier: the one that holds the order, never a neighbour's.
        (
            "another venue's block lends nothing: the order rests on hyperliquid, deribit is 100",
            vec![block("deribit", "BTC", 100.0), block("hyperliquid", "BTC", 1.0)],
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "the order rests on deribit: deribit's multiplier 100 applies, hyperliquid's 1 does not",
            vec![block("hyperliquid", "BTC", 1.0), block("deribit", "BTC", 100.0)],
            vec![published_order("c1", "deribit", None, "BTC", OrderStatus::Accepted)],
            "c1",
            1.0,
            20.0,
            true,
        ),
        (
            "the order rests on a venue with NO block: 1.0",
            hl(100.0),
            vec![published_order("c1", "deribit", None, "BTC", OrderStatus::Accepted)],
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "the ALT order: ALT's engine, multiplier 100",
            two_books(),
            vec![published_order("c1", "hyperliquid", Some("ALT"), "BTC", OrderStatus::Accepted)],
            "c1",
            1.0,
            20.0,
            true,
        ),
        (
            "the DEFAULT-account order: the bare-venue engine, not ALT's",
            two_books(),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "an account no block carries sizes at 1",
            hl(100.0),
            vec![published_order(
                "c1",
                "hyperliquid",
                Some("NOSUCH"),
                "BTC",
                OrderStatus::Accepted,
            )],
            "c1",
            1.0,
            20.0,
            false,
        ),
        (
            "a symbol the engine's grid does not list sizes at 1",
            vec![block("hyperliquid", "ETH", 100.0)],
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            1.0,
            20.0,
            false,
        ),
        // There is no floor (decision 0170): a resolved Modify is sized exactly as a Submit is.
        (
            "resolved, unit 0.01: 10 x 100.01 x 0.01 = 10 is under (the floor said over)",
            hl(0.01),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            10.0,
            100.01,
            false,
        ),
        (
            "resolved, unit 0.01: 1000 x 101 x 0.01 = 1010 is over",
            hl(0.01),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            1000.0,
            101.0,
            true,
        ),
        (
            "resolved, unit NaN: refused, not compared",
            hl(f64::NAN),
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            10.0,
            100.0,
            true,
        ),
        (
            "resolved INVERSE, unit 1: 900 USD is under whatever the price",
            vec![inverse_block("hyperliquid", "BTC", 1.0)],
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            900.0,
            65_700.0,
            false,
        ),
        (
            "resolved INVERSE, unit 1: 1100 USD is over",
            vec![inverse_block("hyperliquid", "BTC", 1.0)],
            on_hl("c1", OrderStatus::Accepted),
            "c1",
            1100.0,
            65_700.0,
            true,
        ),
    ];
    for (label, roster, orders, order_client_id, qty, price, refused) in rows {
        let cmd = modify_to(order_client_id, qty, price);
        let mut l = limits(Some(1_000.0), 1e9);
        let vetted = l.vet(&cmd, &roster, &orders);
        assert_eq!(vetted.is_some(), refused, "{label}: `vet` answered {vetted:?}");
        let previewed = l.preview_vet(&cmd, &roster, &orders);
        assert_eq!(
            previewed, vetted,
            "{label}: the dry-run must give the executing gate's verdict, word for word"
        );
    }
}

/// A resolved `Modify`'s refusal names the multiplier in the same words a `Submit`'s does, and a
/// `Modify` that resolves to 1 reads byte-identically to the sentence before the edge could resolve
/// one.
/// **A PRICE-only modify is sized at the resting quantity** (D3 of 2026-11-24, the door's half of what the client's
/// guardrail measures): re-pricing a resting buy of 1 from 1.0 to 2,000 is a notional of 2,000, over a ceiling of
/// 1,000, refused by the executing gate and the dry run alike; within the ceiling it passes, a new trigger is the
/// price a stop is sized at, and an order the snapshot does not hold is not sized here (the core's `RiskGate` is).
///
/// ⚠ KILL PROOF: delete the price-only arm of `notional_reason` and the three refused rows pass.
#[test]
fn a_price_only_modify_is_sized_at_the_resting_quantity() {
    let mut l = limits(Some(1_000.0), 1e9);
    let resting =
        [published_order("c1", "binance", None, "BTCUSDT", vike_model::OrderStatus::Accepted)];
    let reprice = |price: Option<f64>, trigger: Option<f64>| CommandWire::Modify {
        order_client_id: "c1".into(),
        new_qty: None,
        new_price: price,
        new_trigger_price: trigger,
    };
    assert!(l.preview_vet(&reprice(Some(2_000.0), None), &[], &resting).is_some(), "the dry run");
    assert!(l.vet(&reprice(Some(2_000.0), None), &[], &resting).is_some(), "the executing gate");
    assert!(l.preview_vet(&reprice(None, Some(2_000.0)), &[], &resting).is_some(), "a trigger");
    assert!(l.vet(&reprice(Some(500.0), None), &[], &resting).is_none(), "1 x 500 is within");
    assert!(
        l.preview_vet(&reprice(Some(2_000.0), None), &[], &[]).is_none(),
        "an order the snapshot does not hold"
    );
}

#[test]
fn a_modify_refusal_names_the_multiplier_only_when_there_is_one() {
    use vike_model::OrderStatus;
    let l = limits(Some(1_000.0), 1e9);
    let open = |order_client_id: &str| {
        vec![published_order(order_client_id, "hyperliquid", None, "BTC", OrderStatus::Accepted)]
    };
    assert_eq!(
        l.preview_vet(
            &modify_to("c1", 1.0, 20.0),
            &[block("hyperliquid", "BTC", 100.0)],
            &open("c1")
        )
        .map(|r| r.text)
        .as_deref(),
        Some(
            "order notional 2000.00 exceeds the node's policy ceiling order_value_max \
             1000.00 (the notional counts this instrument's contract multiplier 100)"
        )
    );
    let plain = "order notional 2000.00 exceeds the node's policy ceiling order_value_max 1000.00";
    assert_eq!(
        l.preview_vet(
            &modify_to("c1", 5.0, 400.0),
            &[block("hyperliquid", "BTC", 1.0)],
            &open("c1")
        )
        .map(|r| r.text)
        .as_deref(),
        Some(plain),
        "a multiplier of exactly 1 adds nothing to the sentence"
    );
    assert_eq!(
        l.preview_vet(&modify_to("c1", 5.0, 400.0), &[], &[]).map(|r| r.text).as_deref(),
        Some(plain),
        "an unknown order reads exactly as a Modify always did"
    );
}

/// **A resolved `Modify` and a `Submit` of the same size on the same engine get ONE verdict** over
/// every value shape the roster can carry (above 1, exactly 1, below 1, zero, negative, NaN,
/// infinite, inverse): the door has one number for an order whichever verb carries it.
#[test]
fn a_resolved_modify_and_a_submit_get_one_verdict() {
    use vike_model::OrderStatus;
    let l = limits(Some(1_000.0), 1e9);
    let orders = [published_order("c1", "hyperliquid", None, "BTC", OrderStatus::Accepted)];
    let mut rosters: Vec<(String, Vec<vike_execution::VenueBlock>)> =
        [100.0, 2.0, 1.0, 0.5, 0.01, 0.0, -0.5, -100.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY]
            .into_iter()
            .map(|m| (format!("linear {m}"), vec![block("hyperliquid", "BTC", m)]))
            .collect();
    rosters.push(("inverse 1".into(), vec![inverse_block("hyperliquid", "BTC", 1.0)]));
    let sizes = [(1.0, 20.0), (10.0, 100.0), (10.0, 100.01), (1000.0, 99.0), (-5.0, 400.0)];
    for (label, roster) in rosters {
        for (qty, price) in sizes {
            let modify = l.preview_vet(&modify_to("c1", qty, price), &roster, &orders);
            let submit = l.preview_vet(&submit(qty, Some(price)), &roster, &[]);
            assert_eq!(
                modify.is_some(),
                submit.is_some(),
                "{label}, {qty} x {price}: the modify said {modify:?}, the submit {submit:?}"
            );
        }
    }
}

/// **A non-finite size or price is REFUSED, not compared.** `NaN > max` is false, so a NaN notional
/// used to read as "within the ceiling"; `inf · 0` is NaN too, so the check is on the FACTORS. The
/// wire cannot carry one in (JSON has no NaN), so this is the guard for a caller that builds a
/// `CommandWire` in process.
///
/// ⚠ KILL PROOF: delete the `is_finite` check in `notional_reason` and the NaN rows flip to
/// accepted (`NaN > max` is false) and the infinite ones to the old `order notional inf exceeds`
/// sentence, which this test's wording assertion also fails.
#[test]
fn a_non_finite_size_or_price_is_refused_not_compared() {
    let l = limits(Some(1_000.0), 1e9);
    let bad = [
        (f64::NAN, 50.0),
        (10.0, f64::NAN),
        (f64::NAN, f64::NAN),
        (f64::INFINITY, 0.0),
        (f64::INFINITY, 50.0),
        (10.0, f64::INFINITY),
        (f64::NEG_INFINITY, 50.0),
    ];
    for (qty, price) in bad {
        let modify = CommandWire::Modify {
            order_client_id: "c1".into(),
            new_qty: Some(qty),
            new_price: Some(price),
            new_trigger_price: None,
        };
        for cmd in [submit(qty, Some(price)), modify] {
            let label = format!("{cmd:?}");
            let msg = l
                .preview_vet(&cmd, &[], &[])
                .unwrap_or_else(|| panic!("{label} has no finite notional and must be refused"))
                .text;
            assert!(
                msg.contains("no finite notional") && msg.contains("order_value_max"),
                "{label}: the refusal must say the ceiling could not be evaluated: {msg}"
            );
        }
    }
    // Scoped to a ceiling that exists: with none there is nothing to evaluate and the core
    // `RiskGate` is the floor, exactly as `no_size_cap_without_a_policy_ceiling` says.
    let uncapped = limits(None, 1e9);
    assert!(uncapped.preview_vet(&submit(f64::NAN, Some(50.0)), &[], &[]).is_none());
    // …and a finite order is untouched.
    assert!(l.preview_vet(&submit(10.0, Some(50.0)), &[], &[]).is_none());
}

/// **The roster reaches the ceiling THROUGH `accept_command`**, which is the production call the
/// unit rows above bypass: the gate is handed the `blocks` the surface published, not an empty
/// slice. The refusal happens at step 1, before anything is lowered, so the paper core exists only
/// to supply a real `CommandSink`.
///
/// ⚠ KILL PROOF: have `accept_command` call `limits.vet(&cmd, &[], orders)` and this fails — the
/// order is accepted at multiplier 1.0 and the `expect_err` never sees a refusal.
#[test]
fn accept_command_hands_the_published_roster_to_the_ceiling() {
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        "NOTIONAL_MULTIPLIER_TOKEN",
        Some(3_000_000_000),
    );
    let sink = mount.handle.command_sink();
    let mut l = limits(Some(1_000.0), 1e9);
    let roster = [block("hyperliquid", "BTC", 100.0)];
    let cmd = submit(1.0, Some(20.0));

    let err = super::control::accept_command(
        cmd.clone(),
        None,
        &mut l,
        &sink,
        None,
        &[],
        &[],
        &[],
        &roster,
        &[],
        &[],
        &[],
        None,
        None,
        None,
    )
    .expect_err("1 x 20 x 100 = 2000 is over a 1000 ceiling");
    let msg = err.message();
    assert!(
        msg.contains("2000.00") && msg.contains("contract multiplier 100"),
        "the refusal must come from the roster's multiplier: {msg}"
    );
    assert!(!err.is_fatal(), "a ceiling refusal never closes the surface");
    // The same command with no roster is NOT refused at the edge — the roster is the difference.
    assert!(l.preview_vet(&cmd, &[], &[]).is_none());
}

/// **The order a `Modify` names reaches the ceiling THROUGH `accept_command`** — the production call
/// the table above bypasses. `submit small, modify up` on a multiplier-100 engine: the modify's
/// 1 x 20 is 20 unmultiplied and 2000 on the engine the published order rests on. The refusal
/// happens at step 1, before anything is lowered, so the paper core exists only to supply a real
/// `CommandSink` — and a refused modify must not reach it.
///
/// ⚠ KILL PROOF: have `accept_command` hand `limits.vet` an empty `orders` (or have the `Modify`
/// arm size at 1.0) and the modify is accepted at multiplier 1.0 and the `expect_err` never sees a
/// refusal. The twin assertions pin the unknown-order case: the SAME frame with no published order
/// is not refused at the edge.
#[test]
fn accept_command_hands_the_order_a_modify_names_to_the_ceiling() {
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        "NOTIONAL_MODIFY_MULTIPLIER_TOKEN",
        Some(3_000_000_000),
    );
    let sink = mount.handle.command_sink();
    let mut l = limits(Some(1_000.0), 1e9);
    let roster = [block("hyperliquid", "BTC", 100.0)];
    let orders =
        [published_order("c1", "hyperliquid", None, "BTC", vike_model::OrderStatus::Accepted)];
    let cmd = modify_to("c1", 1.0, 20.0);

    let err = super::control::accept_command(
        cmd.clone(),
        None,
        &mut l,
        &sink,
        None,
        &[],
        &[],
        &[],
        &roster,
        &orders,
        &[],
        &[],
        None,
        None,
        None,
    )
    .expect_err("1 x 20 x 100 = 2000 is over a 1000 ceiling");
    let msg = err.message();
    assert!(
        msg.contains("2000.00") && msg.contains("contract multiplier 100"),
        "the refusal must come from the named order's multiplier: {msg}"
    );
    assert!(!err.is_fatal(), "a ceiling refusal never closes the surface");
    // The same frame against a snapshot that does not hold the order is sized as it always was.
    assert!(l.preview_vet(&cmd, &roster, &[]).is_none(), "unknown order: 1.0");
    assert!(l.preview_vet(&cmd, &roster, &orders).is_some(), "known order: 100");
}
