//! The min floors, the HALTED/reduce-only ladder, and notional with the contract multiplier.

use super::*;

#[test]
fn check_rejects_below_min_quantity() {
    let mut gate = RiskGate::new(RiskLimits { min_qty: Some(1.0), ..RiskLimits::new() });
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };

    let verdict = gate.check(&market_order(1, 0.5), &ctx);
    assert!(!verdict.ok && verdict.to_string() == "below-min-qty", "got {:?}", verdict);

    let verdict_ok = gate.check(&market_order(1, 1.0), &ctx);
    assert!(verdict_ok.ok || verdict_ok.to_string() != "below-min-qty", "got {:?}", verdict_ok);
}

/// A covered reduce/close below `min_qty` is EXEMPT, as `OrderBrokerSimulator::apply_fill` fills it in
/// backtest ("a closing fill must ALWAYS execute so a position is never stranded below-min").
/// A NON-reducing below-min order still denies.
#[test]
fn pure_reduce_dust_flatten_passes_min_quantity_gate() {
    let lim = || RiskLimits { min_qty: Some(0.01), ..RiskLimits::new() };
    // long 0.005 — dust below the 0.01 floor — flattened with a sell of 0.005
    let long_dust =
        RiskContext { mark_price: 100.0, position_size: 0.005, ..RiskContext::default() };
    let mut req = market_order(-1, 0.005);
    req.reduce_only = true;
    let v = RiskGate::new(lim()).check(&req, &long_dust);
    assert!(v.ok, "an explicit reduce_only dust flatten must pass the min-qty floor: {v:?}");
    // the implicit form (opposite a position that fully covers it) too
    let v = RiskGate::new(lim()).check(&market_order(-1, 0.005), &long_dust);
    assert!(v.ok, "an implicit dust close must pass the min-qty floor: {v:?}");
    // the SAME order with no reduce intent (flat account) still denies exactly as today
    let flat = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let v = RiskGate::new(lim()).check(&market_order(-1, 0.005), &flat);
    assert!(!v.ok && v.to_string() == "below-min-qty", "opening dust must still deny: {v:?}");
    // and a REVERSAL (qty > |position|) is NOT a pure reduce — it opens the far side
    let v = RiskGate::new(lim()).check(&market_order(-1, 0.008), &long_dust);
    assert!(!v.ok && v.to_string() == "below-min-qty", "a below-min reversal must deny: {v:?}");
    // the reduce_only FLAG alone buys nothing at the floor: with a FLAT book it is an
    // OPENING order (OrderBrokerSimulator derives closing-ness from the position, never a flag) —
    // a buggy strategy tagging entries reduce_only must not put sub-floor orders on the wire
    let mut flagged_open = market_order(-1, 0.005);
    flagged_open.reduce_only = true;
    let v = RiskGate::new(lim()).check(&flagged_open, &flat);
    assert!(
        !v.ok && v.to_string() == "below-min-qty",
        "flat-book reduce_only must stay floor-gated: {v:?}"
    );
}

/// The min-notional twin: same anti-stranding exemption, same non-reduce pin.
#[test]
fn pure_reduce_dust_flatten_passes_min_notional_gate() {
    let lim = || RiskLimits { min_notional: Some(5.0), ..RiskLimits::new() };
    // 0.02 @ mark 100 = 2.0 notional, under the 5.0 floor
    let long_dust =
        RiskContext { mark_price: 100.0, position_size: 0.02, ..RiskContext::default() };
    let mut req = market_order(-1, 0.02);
    req.reduce_only = true;
    let v = RiskGate::new(lim()).check(&req, &long_dust);
    assert!(v.ok, "a reduce_only dust flatten must pass the min-notional floor: {v:?}");
    let v = RiskGate::new(lim()).check(&market_order(-1, 0.02), &long_dust);
    assert!(v.ok, "an implicit dust close must pass the min-notional floor: {v:?}");
    // no reduce intent ⇒ denies exactly as today
    let flat = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let v = RiskGate::new(lim()).check(&market_order(-1, 0.02), &flat);
    assert!(!v.ok && v.to_string() == "below-min-notional", "opening dust must still deny: {v:?}");
    // a reversal (0.03 > the 0.02 position) is not a pure reduce ⇒ still denied
    let v = RiskGate::new(lim()).check(&market_order(-1, 0.03), &long_dust);
    assert!(!v.ok && v.to_string() == "below-min-notional", "reversal must deny: {v:?}");
}

/// The `max_total_exposure` lane folds `ctx.multiplier` into its projected exposure, like its
/// `min_notional`/per-order-cap and `initial_margin` siblings; a multiplier of 10 proves the fold
/// is present (multiplier 1 is bit-identical).
#[test]
fn max_total_exposure_includes_the_contract_multiplier() {
    // flat book, BUY 2 @ mark 100 with a x10 multiplier ⇒ projected exposure = 2 * 100 * 10 =
    // 2_000 (200 without the multiplier).
    let ctx = RiskContext {
        mark_price: 100.0,
        contract_value: vike_model::ContractValue::linear(10.0),
        ..RiskContext::default()
    };
    // cap 1_000 sits BETWEEN the two: 200 would PASS, 2_000 DENIES.
    let v = RiskGate::new(RiskLimits { max_total_exposure: Some(1_000.0), ..RiskLimits::new() })
        .check(&market_order(1, 2.0), &ctx);
    assert!(
        !v.ok && v.to_string() == "over-max-exposure",
        "the multiplier must enter projected exposure (2*100*10 = 2_000 > 1_000): {v:?}"
    );
    // a cap above the true multiplied exposure still passes (2_000 <= 2_500).
    let v = RiskGate::new(RiskLimits { max_total_exposure: Some(2_500.0), ..RiskLimits::new() })
        .check(&market_order(1, 2.0), &ctx);
    assert!(v.ok, "a cap above the true multiplied exposure must pass: {v:?}");
    // multiplier 1 (the default) is unchanged: 2 * 100 * 1 = 200 <= 1_000 ⇒ passes.
    let context1 = RiskContext {
        mark_price: 100.0,
        contract_value: vike_model::ContractValue::default(),
        ..RiskContext::default()
    };
    let v = RiskGate::new(RiskLimits { max_total_exposure: Some(1_000.0), ..RiskLimits::new() })
        .check(&market_order(1, 2.0), &context1);
    assert!(v.ok, "multiplier-1 exposure is bit-identical and must still pass: {v:?}");
}

// ── HALTED admits a position-covered reduce, and NOTHING else ────────────────────────────
//
// The law: a halt stops OPENING risk and must never TRAP the operator in a position
// (`docs/ops/kill-switches.md`).

/// The shape `OrderIntent::Flatten` mints — a `reduce_only` MARKET for exactly
/// `|position|`, opposite the position — must pass the kill switch.
#[test]
fn halted_admits_the_flatten_shape_that_market_exit_mints() {
    let long = RiskContext {
        mark_price: 100.0,
        position_size: 2.0,
        trading_state: TradingState::Halted,
        ..RiskContext::default()
    };
    // exactly what `Flatten` builds: closing_side(pos) = -1, qty = |pos|, reduce_only.
    let mut flat_leg = market_order(-1, 2.0);
    flat_leg.reduce_only = true;
    let v = RiskGate::new(RiskLimits::new()).check(&flat_leg, &long);
    assert!(v.ok, "a halt must not trap the operator in a position: {v:?}");

    // the SHORT twin (short 2, BUY 2 to close)
    let short = RiskContext { position_size: -2.0, ..long };
    let mut flat_short = market_order(1, 2.0);
    flat_short.reduce_only = true;
    assert!(RiskGate::new(RiskLimits::new()).check(&flat_short, &short).ok);

    // a PARTIAL exit is covered too — it shrinks abs(position) without crossing zero.
    assert!(RiskGate::new(RiskLimits::new()).check(&market_order(-1, 1.0), &long).ok);

    // ...and the IMPLICIT form: a genuine exit is admitted whether or not the caller
    // remembered the flag, because the predicate reads the POSITION, not the flag.
    assert!(RiskGate::new(RiskLimits::new()).check(&market_order(-1, 2.0), &long).ok);
}

/// THE MUTATION SENTINEL, and the reason the predicate is `is_covered_reduce` rather than
/// `request.reduce_only`. A gate that trusted the caller-asserted flag would pass the test
/// above AND admit both of these — each of which OPENS risk under a halt.
#[test]
fn halted_refuses_a_reduce_only_flag_that_does_not_actually_reduce() {
    let halted = |pos: f64| RiskContext {
        mark_price: 100.0,
        position_size: pos,
        trading_state: TradingState::Halted,
        ..RiskContext::default()
    };

    // (1) FLAT BOOK: there is no position to reduce, so a `reduce_only` tag is an OPENING
    // order — and no venue catches it server-side either, since there is nothing to cap it
    // against. This is the shape a strategy bug that tags its entries `reduce_only` produces.
    let mut flagged_open = market_order(-1, 2.0);
    flagged_open.reduce_only = true;
    let v = RiskGate::new(RiskLimits::new()).check(&flagged_open, &halted(0.0));
    assert!(
        !v.ok && v.to_string() == "halted",
        "a flat-book reduce_only order is an OPENING order and the halt must refuse it: {v:?}"
    );

    // (2) REVERSAL: long 2, `reduce_only` SELL 5 flips to SHORT 3 of brand-new exposure.
    let mut overshoot = market_order(-1, 5.0);
    overshoot.reduce_only = true;
    let v = RiskGate::new(RiskLimits::new()).check(&overshoot, &halted(2.0));
    assert!(
        !v.ok && v.to_string() == "halted",
        "a reduce_only order that FLIPS the position opens risk under a halt: {v:?}"
    );

    // (3) SAME-DIRECTION ADD tagged reduce_only (long 5, BUY 2): magnitude-covered but
    // exposure-INCREASING. `is_covered_reduce`'s direction arm is what refuses it.
    let mut add = market_order(1, 2.0);
    add.reduce_only = true;
    let v = RiskGate::new(RiskLimits::new()).check(&add, &halted(5.0));
    assert!(!v.ok && v.to_string() == "halted", "a reduce_only ADD must not pass a halt: {v:?}");

    // (4) and the ordinary opening order, which is what a halt is FOR.
    let v = RiskGate::new(RiskLimits::new()).check(&market_order(1, 2.0), &halted(0.0));
    assert!(!v.ok && v.to_string() == "halted", "an opening order must still be halted: {v:?}");
}

/// The LOT-ROUNDING edge the post-normalization re-check exists for. The kill-switch arm at
/// the top of `check_inner` judges the RAW qty (it runs before the grid is resolved), and
/// rounding is half-to-EVEN, so it can round a qty UP across the coverage boundary: 1.6 on a
/// 1.0 lot becomes 2.0, which against a 1.8 long FLIPS the position short 0.2.
///
/// ⚠ MUTATION-CHECK THIS ONE by deleting the re-check next to `covered_reduce` — the raw-qty
/// arm admits it (1.8 >= 1.6) and this test is the only thing that catches it.
#[test]
fn halted_refuses_a_reduce_whose_lot_rounding_would_flip_the_position() {
    let long = RiskContext {
        mark_price: 100.0,
        position_size: 1.8,
        trading_state: TradingState::Halted,
        ..RiskContext::default()
    };
    let lim = || RiskLimits { lot_size: Some(1.0), ..RiskLimits::new() };
    let mut req = market_order(-1, 1.6); // covered RAW (1.8 >= 1.6); rounds to 2.0 on the wire
    req.reduce_only = true;
    let v = RiskGate::new(lim()).check(&req, &long);
    assert!(
        !v.ok && v.to_string() == "halted",
        "the halt verdict must be re-taken against the size actually sent: {v:?}"
    );
    // the same order on a grid that does NOT round it up is still admitted.
    let mut fine = market_order(-1, 1.6);
    fine.reduce_only = true;
    let v =
        RiskGate::new(RiskLimits { lot_size: Some(0.1), ..RiskLimits::new() }).check(&fine, &long);
    assert!(v.ok, "a genuinely covered reduce must still get out: {v:?}");
}

/// The three states are a strict LADDER — `Halted` ⊂ `Reducing` ⊂ `Active` — and the halt
/// exemption must never widen `Halted` past `Reducing`. `Reducing` keeps the looser, flag-trusting
/// rule (`trading_status_admits`) on purpose: it is the state you are meant to be able to trade out
/// of, whereas `Halted` is the kill switch.
#[test]
fn halted_admits_strictly_less_than_reducing_which_admits_less_than_active() {
    let at = |state, pos: f64| RiskContext {
        mark_price: 100.0,
        position_size: pos,
        trading_state: state,
        ..RiskContext::default()
    };
    let mut flagged_open = market_order(-1, 2.0);
    flagged_open.reduce_only = true;

    // the flag-only order (flat book): Active yes, Reducing yes (it trusts the flag), Halted NO.
    assert!(
        RiskGate::new(RiskLimits::new()).check(&flagged_open, &at(TradingState::Active, 0.0)).ok
    );
    assert!(
        RiskGate::new(RiskLimits::new()).check(&flagged_open, &at(TradingState::Reducing, 0.0)).ok
    );
    assert!(
        !RiskGate::new(RiskLimits::new()).check(&flagged_open, &at(TradingState::Halted, 0.0)).ok
    );

    // a genuine covered exit: admitted by all three.
    let exit = market_order(-1, 2.0);
    for st in [TradingState::Active, TradingState::Reducing, TradingState::Halted] {
        assert!(
            RiskGate::new(RiskLimits::new()).check(&exit, &at(st, 2.0)).ok,
            "a covered exit must be admitted in every state, including {st:?}"
        );
    }

    // a plain opening order: Active only.
    let open = market_order(1, 2.0);
    assert!(RiskGate::new(RiskLimits::new()).check(&open, &at(TradingState::Active, 0.0)).ok);
    assert!(!RiskGate::new(RiskLimits::new()).check(&open, &at(TradingState::Reducing, 0.0)).ok);
    assert!(!RiskGate::new(RiskLimits::new()).check(&open, &at(TradingState::Halted, 0.0)).ok);
}

/// A COMBO stays denied wholesale under `Halted` — `check_combo`'s own kill-switch arm returns
/// before any leg is examined, so the single-order exemption above cannot leak into it. This is
/// a decision, not an oversight: `market_exit_flatten_legs` mints per-symbol `Flatten` intents
/// (single orders), never a combo, so nothing on the exit path needs this; and a combo is ONE
/// new multi-leg venue order whose legs derive their `reduce_only` from a PROJECTED book rather
/// than a settled one. Widening it would need each leg proven covered against real state.
#[test]
fn halted_still_denies_a_combo_wholesale() {
    let halted = RiskContext {
        trading_state: TradingState::Halted,
        position_size: 2.0,
        ..RiskContext::default()
    };
    let v = RiskGate::new(RiskLimits::new()).check_combo(
        &combo_limit(-1, 1.0, 20.0),
        &halted,
        leg_marks,
    );
    assert!(!v.ok && v.to_string() == "halted", "a combo is refused as one unit under halt: {v:?}");
}

/// A `reduce_only`-tagged SAME-DIRECTION ADD (long 5, BUY 2: magnitude-covered but
/// exposure-INCREASING) is NOT a covered reduce, so every bypass that reads `is_covered_reduce`
/// — the min floors, buying power, the impact veto — treats it as the OPENING order it is,
/// matching `OrderBrokerSimulator::apply_fill`'s direction-only split and the venues (binance/bybit) that
/// reject such a reduce_only order.
#[test]
fn reduce_only_same_direction_add_is_not_a_covered_reduce() {
    // FLOOR lane: long 5, BUY 2 tagged reduce_only, below a 10.0 min_qty floor ⇒ DENY.
    let long = RiskContext { mark_price: 100.0, position_size: 5.0, ..RiskContext::default() };
    let mut add = market_order(1, 2.0);
    add.reduce_only = true;
    let v =
        RiskGate::new(RiskLimits { min_qty: Some(10.0), ..RiskLimits::new() }).check(&add, &long);
    assert!(
        !v.ok && v.to_string() == "below-min-qty",
        "a reduce_only same-direction ADD must face the min floor: {v:?}"
    );
    // the short twin (short 5, SELL 2 tagged reduce_only)
    let short = RiskContext { mark_price: 100.0, position_size: -5.0, ..RiskContext::default() };
    let mut add_s = market_order(-1, 2.0);
    add_s.reduce_only = true;
    let v = RiskGate::new(RiskLimits { min_qty: Some(10.0), ..RiskLimits::new() })
        .check(&add_s, &short);
    assert!(!v.ok && v.to_string() == "below-min-qty", "short-side add must face the floor: {v:?}");

    // MARGIN lane: the add opens real exposure, so it must face buying power. initial margin 0.1,
    // order margin = 2 * 100 * 0.1 = 20; equity 10 ⇒ DENY.
    let poor = RiskContext {
        mark_price: 100.0,
        position_size: 5.0,
        equity: 10.0,
        contract_value: vike_model::ContractValue::default(),
        ..RiskContext::default()
    };
    let v =
        RiskGate::new(RiskLimits { initial_margin_requirement: Some(0.1), ..RiskLimits::new() })
            .check(&add, &poor);
    assert!(
        !v.ok && v.to_string() == "insufficient-margin",
        "a reduce_only same-direction ADD must face buying power: {v:?}"
    );

    // GENUINE covered reduce is untouched: SELL 2 into the long 5, below the same floor, still
    // bypasses (anti-stranding preserved).
    let mut reduce = market_order(-1, 2.0);
    reduce.reduce_only = true;
    let v = RiskGate::new(RiskLimits { min_qty: Some(10.0), ..RiskLimits::new() })
        .check(&reduce, &long);
    assert!(v.ok, "a genuine covered reduce must still bypass the floor: {v:?}");
}

/// The gate's notional includes the contract multiplier, as `OrderBrokerSimulator` gates fills on
/// `rounded × price × multiplier` and the gate's own margin calc does, so `min_notional` gates
/// identically live and backtest for multiplier != 1 instruments.
#[test]
fn notional_includes_the_contract_multiplier() {
    let lim = || RiskLimits {
        min_notional: Some(5.0),
        max_notional_per_order: Some(100.0),
        ..RiskLimits::new()
    };
    let m10 = RiskContext {
        mark_price: 1.0,
        contract_value: vike_model::ContractValue::linear(10.0),
        ..RiskContext::default()
    };
    // qty×price = 2 (under the 5.0 floor) but ×10 multiplier = 20 ⇒ passes now
    let v = RiskGate::new(lim()).check(&market_order(1, 2.0), &m10);
    assert!(v.ok, "multiplier-inclusive notional must clear the floor: {v:?}");
    // vice versa: qty×price = 20 (inside the 100 cap) but ×10 = 200 ⇒ over-max-notional now
    let v = RiskGate::new(lim()).check(&market_order(1, 20.0), &m10);
    assert!(!v.ok && v.to_string() == "over-max-notional", "cap must see the multiplier: {v:?}");
    // still under the floor even WITH the multiplier: 0.2 × 1 × 10 = 2 < 5
    let v = RiskGate::new(lim()).check(&market_order(1, 0.2), &m10);
    assert!(!v.ok && v.to_string() == "below-min-notional", "{v:?}");
    // COMPAT PIN: multiplier 1.0 (the default) reproduces the multiplier-free verdicts (the
    // boundary cases of `ordinary_positive_price_verdicts_are_unchanged_by_the_abs`).
    let m1 = RiskContext {
        mark_price: 100.0,
        contract_value: vike_model::ContractValue::default(),
        ..RiskContext::default()
    };
    assert!(RiskGate::new(lim()).check(&market_order(1, 0.5), &m1).ok);
    assert_eq!(
        RiskGate::new(lim()).check(&market_order(1, 0.01), &m1).to_string(),
        "below-min-notional"
    );
    assert_eq!(
        RiskGate::new(lim()).check(&market_order(-1, 2.0), &m1).to_string(),
        "over-max-notional"
    );
}

/// The combo path routes every leg through the SAME `check_inner` (it has no notional line of
/// its own), so the multiplier-inclusive notional flows through `leg_context`'s per-symbol
/// `multiplier` automatically — pinned here so a future combo-side notional never forks.
#[test]
fn combo_leg_notional_uses_the_leg_multiplier() {
    // 0.1 units: leg A 0.1×50 = 5.0 (at the floor), leg B 0.1×30 = 3.0 — denied at ×1
    // (the `one_failing_leg…` case), but as a ×10 contract 3.0×10 = 30 ⇒ passes.
    let lim = || RiskLimits { min_notional: Some(5.0), ..RiskLimits::new() };
    let ctx = RiskContext::default();
    let v = RiskGate::new(lim()).check_combo(&combo_limit(1, 0.1, 20.0), &ctx, leg_marks);
    assert_eq!(v.to_string(), format!("leg {LEG_B}: below-min-notional"));
    let with_multiplier = |symbol: Symbol| {
        let mut c = leg_marks(symbol);
        if symbol == LEG_B {
            c.contract_value = vike_model::ContractValue::linear(10.0);
        }
        c
    };
    let v = RiskGate::new(lim()).check_combo(&combo_limit(1, 0.1, 20.0), &ctx, with_multiplier);
    assert!(v.ok, "the leg multiplier must enter the leg's notional: {v:?}");
}

#[test]
fn notional_is_a_magnitude_so_credit_combos_gate_like_debit_ones() {
    // A SIGNED notional goes NEGATIVE for a credit combo: `notional < min_notional` would deny
    // EVERY credit combo and `notional > cap` could never trip.
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let limits = || RiskLimits {
        min_notional: Some(5.0),
        max_notional_per_order: Some(100.0),
        ..RiskLimits::new()
    };

    // DEBIT (+20 net, 2 units => |notional| 40): inside both bounds, passes. Unchanged.
    let mut gate = RiskGate::new(limits());
    let v = gate.check(&combo_limit(1, 2.0, 20.0), &ctx);
    assert!(v.ok, "debit combo should pass: {v:?}");

    // CREDIT (-20 net, same magnitude): must gate IDENTICALLY to the debit twin.
    let mut gate = RiskGate::new(limits());
    let v = gate.check(&combo_limit(-1, 2.0, -20.0), &ctx);
    assert!(v.ok, "credit combo must NOT be denied below-min-notional: {v:?}");

    // ...and the per-order cap must still bite on the credit side (|−60| * 2 = 120 > 100).
    let mut gate = RiskGate::new(limits());
    let v = gate.check(&combo_limit(-1, 2.0, -60.0), &ctx);
    assert!(!v.ok && v.to_string() == "over-max-notional", "credit cap must bite: {v:?}");
    // symmetric with the debit twin
    let mut gate = RiskGate::new(limits());
    let v = gate.check(&combo_limit(1, 2.0, 60.0), &ctx);
    assert!(!v.ok && v.to_string() == "over-max-notional", "{v:?}");

    // a genuinely tiny credit is still below-min-notional (the check is not disabled)
    let mut gate = RiskGate::new(limits());
    let v = gate.check(&combo_limit(-1, 1.0, -1.0), &ctx);
    assert!(!v.ok && v.to_string() == "below-min-notional", "{v:?}");
}

#[test]
fn ordinary_positive_price_verdicts_are_unchanged_by_the_abs() {
    // The abs() must be a NO-OP for every ordinary (non-negative price) order — the
    // byte-identical-when-off guarantee.
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let lim = || RiskLimits {
        min_notional: Some(5.0),
        max_notional_per_order: Some(100.0),
        ..RiskLimits::new()
    };
    let mut gate = RiskGate::new(lim());
    // market order, priced off the mark: 0.5 * 100 = 50 => ok
    assert!(gate.check(&market_order(1, 0.5), &ctx).ok);
    // 0.01 * 100 = 1 < 5 => below-min-notional
    let mut gate = RiskGate::new(lim());
    assert_eq!(gate.check(&market_order(1, 0.01), &ctx).to_string(), "below-min-notional");
    // 2 * 100 = 200 > 100 => over-max-notional
    let mut gate = RiskGate::new(lim());
    assert_eq!(gate.check(&market_order(-1, 2.0), &ctx).to_string(), "over-max-notional");
}

/// A priceless order the gate cannot value (no price of its own, no usable mark) is worth ZERO, which is no
/// verdict on its SIZE: it is refused for what is missing, `no-reference-price`, and not `below-min-notional`
/// (the CI box, 2026-10-25: the first market order of a labelled live engine, judged 1.6 s before its price lane
/// delivered a mark, read 0.00013 BTC as worth nothing). The refusal is the one it always was; only its name is
/// true now. A priced order, a marked engine, a covered reduce, an engine with no floor and a contract whose
/// notional does not read the price are judged exactly as before.
#[test]
fn a_priceless_order_with_no_mark_is_refused_for_the_missing_price_not_for_its_size() {
    let lim = || RiskLimits { min_notional: Some(10.0), ..RiskLimits::new() };
    let none = RiskContext::default();

    // No usable mark: absent, or a number that is no price.
    for mark in [0.0, -1.0] {
        let ctx = RiskContext { mark_price: mark, ..RiskContext::default() };
        let v = RiskGate::new(lim()).check(&market_order(1, 0.00013), &ctx);
        assert!(!v.ok && v.to_string() == "no-reference-price", "mark {mark}: {v:?}");
    }
    // A `reduce_only` flag on a flat book covers nothing: an opening order, the same word.
    let mut flagged = market_order(-1, 0.00013);
    flagged.reduce_only = true;
    let v = RiskGate::new(lim()).check(&flagged, &none);
    assert!(
        !v.ok && v.to_string() == "no-reference-price",
        "a flat-book flag is an opening order: {v:?}"
    );

    // An order with a price of its own has a reference: the floor is a real SIZE verdict, as ever.
    let v = RiskGate::new(lim()).check(&limit(1, 0.0001, 50_000.0), &none);
    assert!(!v.ok && v.to_string() == "below-min-notional", "a 5 USD limit order: {v:?}");
    let stop = OrderRequest {
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(50_000.0),
        ..market_order(1, 0.0001)
    };
    let v = RiskGate::new(lim()).check(&stop, &none);
    assert!(
        !v.ok && v.to_string() == "below-min-notional",
        "a stop's trigger is its reference: {v:?}"
    );
    let v = RiskGate::new(lim()).check(&limit(1, 0.00014, 81_300.0), &none);
    assert!(v.ok, "an 11.38 USD limit order clears the floor with no mark: {v:?}");

    // A marked engine judges a market order at the mark: the size verdict, as ever.
    let marked = |px: f64| RiskContext { mark_price: px, ..RiskContext::default() };
    let v = RiskGate::new(lim()).check(&market_order(1, 0.00013), &marked(50_000.0));
    assert!(!v.ok && v.to_string() == "below-min-notional", "6.50 USD at the mark: {v:?}");
    let v = RiskGate::new(lim()).check(&market_order(1, 0.00013), &marked(81_000.0));
    assert!(v.ok, "10.53 USD at the mark clears the floor: {v:?}");

    // A covered reduce is never held up by a missing price, dust included.
    let long = RiskContext { position_size: 0.00013, ..RiskContext::default() };
    let v = RiskGate::new(lim()).check(&market_order(-1, 0.00005), &long);
    assert!(v.ok, "a covered close needs no price: {v:?}");

    // No floor, no verdict: the unmarked priceless order is judged as it always was.
    let v = RiskGate::new(RiskLimits::new()).check(&market_order(1, 0.00013), &none);
    assert!(v.ok, "{v:?}");

    // An INVERSE contract's notional never reads the price, so 5 USD under a 10 USD floor is a size verdict.
    let inverse = RiskContext {
        contract_value: vike_model::ContractValue::inverse(1.0),
        ..RiskContext::default()
    };
    let v = RiskGate::new(lim()).check(&market_order(1, 5.0), &inverse);
    assert!(!v.ok && v.to_string() == "below-min-notional", "an inverse 5 USD order: {v:?}");
    assert!(RiskGate::new(lim()).check(&market_order(1, 15.0), &inverse).ok);
}

/// **A price named on a MARKET order sizes nothing**: the venue fills it at the market, so 10 BTC "at 1" is
/// 740,000 of notional and margin, never 10. Each row is the verdict of the same order with no price, and a
/// limit at that number is still judged at its own price.
#[test]
fn a_price_named_on_a_market_order_sizes_nothing() {
    let named = |qty: f64, px: f64| OrderRequest { price: Some(px), ..market_order(1, qty) };
    let marked = RiskContext { mark_price: 74_000.0, ..RiskContext::default() };

    let cap = || RiskLimits { max_notional_per_order: Some(100_000.0), ..RiskLimits::new() };
    let v = RiskGate::new(cap()).check(&named(10.0, 1.0), &marked);
    assert_eq!(v.to_string(), "over-max-notional", "{v:?}");
    assert!(RiskGate::new(cap()).check(&named(1.0, 1e9), &marked).ok, "74,000 whatever it names");
    assert!(RiskGate::new(cap()).check(&limit(1, 10.0, 1.0), &marked).ok, "a limit at 1 is 10");

    let margined = || RiskLimits { initial_margin_requirement: Some(1.0), ..RiskLimits::new() };
    let funded = RiskContext { equity: 1_000.0, ..marked };
    let v = RiskGate::new(margined()).check(&named(10.0, 1.0), &funded);
    assert_eq!(v.to_string(), "insufficient-margin", "{v:?}");

    // No reference price: the refusal of a market order that names none, not a verdict at the number it names.
    let floored = || RiskLimits { min_notional: Some(5.0), ..RiskLimits::new() };
    let unmarked = RiskContext::default();
    assert_eq!(
        RiskGate::new(floored()).check(&named(10.0, 1.0), &unmarked).to_string(),
        RiskGate::new(floored()).check(&market_order(1, 10.0), &unmarked).to_string(),
    );
    let v = RiskGate::new(floored()).check(&named(10.0, 1.0), &unmarked);
    assert_eq!(v.to_string(), "no-reference-price", "{v:?}");
}

/// **Every verdict says whether it read data a journal does not hold** (package 2's C.1b, so a replay that lacks the
/// live mark never regenerates an accept or a deny that may be wrong): a market order is priced at the mark, a limit
/// order at its own price; the exposure ceiling always values at the mark; a covered reduce skips the lanes that
/// would; a combo prices every leg at its own mark.
#[test]
fn a_verdict_says_whether_it_read_the_mark() {
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let mut capped =
        RiskGate::new(RiskLimits { max_notional_per_order: Some(1_000.0), ..RiskLimits::new() });
    capped.check(&market_order(1, 5.0), &ctx);
    assert!(capped.last_verdict_read_market_data(), "a market order's notional is the mark's");
    capped.check(&limit(1, 5.0, 100.0), &ctx);
    assert!(!capped.last_verdict_read_market_data(), "a limit order's is its own");
    let long = RiskContext { position_size: 10.0, ..ctx };
    capped.check(&market_order(-1, 5.0), &long);
    assert!(!capped.last_verdict_read_market_data(), "a covered reduce skips the notional cap");

    let mut exposure =
        RiskGate::new(RiskLimits { max_total_exposure: Some(1e9), ..RiskLimits::new() });
    exposure.check(&limit(1, 5.0, 100.0), &ctx);
    assert!(exposure.last_verdict_read_market_data(), "the exposure ceiling values at the mark");

    let mut plain = RiskGate::new(RiskLimits::new());
    plain.check(&market_order(1, 5.0), &ctx);
    assert!(!plain.last_verdict_read_market_data(), "no lane read it");
    plain.check_combo(&combo_limit(1, 1.0, 20.0), &ctx, leg_marks);
    assert!(plain.last_verdict_read_market_data(), "every leg is priced at its own mark");
}

/// One dust guard (decision 0346): a cap its own float product passes by rounding dust still admits (three lots of
/// 0.1 are `0.30000000000000004` against a cap of 0.3), and a fourth lot is refused in the lane's own word.
#[test]
fn a_cap_passed_by_float_dust_still_admits() {
    let ctx = RiskContext { mark_price: 0.1, equity: 0.3, ..RiskContext::default() };
    let rows = [
        (
            RiskLimits { max_notional_per_order: Some(0.3), ..RiskLimits::new() },
            "over-max-notional",
        ),
        (RiskLimits { max_total_exposure: Some(0.3), ..RiskLimits::new() }, "over-max-exposure"),
        (
            RiskLimits { max_account_exposure: Some(0.3), ..RiskLimits::new() },
            "over-account-exposure",
        ),
        (
            RiskLimits { initial_margin_requirement: Some(1.0), ..RiskLimits::new() },
            "insufficient-margin",
        ),
    ];
    for (limits, word) in rows {
        let v = RiskGate::new(limits.clone()).check(&market_order(1, 3.0), &ctx);
        assert!(v.ok, "{word}: three lots of 0.1 are the cap of 0.3: {v:?}");
        let v = RiskGate::new(limits).check(&market_order(1, 4.0), &ctx);
        assert!(!v.ok && v.to_string().starts_with(word), "{word}: {v:?}");
    }
}

/// One dust guard (decision 0346): a floor admits an order its own float product left dust under it, 0.29 at 100 being
/// `28.999999999999996` against a minimum notional of 29, on a 0.01 lot and with none; a real shortfall is refused.
#[test]
fn a_floor_a_float_product_left_dust_short_still_admits() {
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    for lot in [Some(0.01), None] {
        let limits = RiskLimits { lot_size: lot, min_notional: Some(29.0), ..RiskLimits::new() };
        let v = RiskGate::new(limits.clone()).check(&market_order(1, 0.29), &ctx);
        assert!(v.ok, "{lot:?}: 0.29 at 100 is the floor of 29: {v:?}");
        let v = RiskGate::new(limits).check(&market_order(1, 0.28), &ctx);
        assert!(!v.ok && v.to_string() == "below-min-notional", "{lot:?}: {v:?}");
    }
}
