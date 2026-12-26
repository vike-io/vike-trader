//! The mount leverage cap's one judge, [`judge_mount_leverage`] (rule v3, round 4, and the resting orders of
//! decision 0249's amendment of 2026-12-19): each verb judged on the mount's own rows WITH its resting orders on
//! them (none: alone, as before), netted on its row in QUANTITY, a covered reduce passing, an order list judged as
//! one (linked legs as alternatives, children where their parents filled), each row at the worse side of what rests
//! on it, each outcome valued at the worse of the mark and the prices that reach it, a combo as one unit, an
//! unpriced row valued at its entry and an order of unknown value refused; a modify, judged as its whole unit at
//! its new terms ([`mount_leverage_modify_unit`]); and a resting order's one leg ([`mount_leverage_resting_leg`]).

use super::*;

const UNIT: vike_model::ContractValue = vike_model::ContractValue::linear(1.0);

/// The row `key` of a mount's book holding `size`, entered at 100 and marked at `price`, nothing resting on it.
fn row(key: &'static str, size: f64, price: Option<f64>) -> MountLeverageRow<&'static str> {
    MountLeverageRow { key, size, average_price: 100.0, price, value: UNIT, resting: Vec::new() }
}

/// [`row`] with `resting` resting on it.
fn resting_on(
    key: &'static str,
    size: f64,
    price: Option<f64>,
    resting: Vec<MountLeverageLeg>,
) -> MountLeverageRow<&'static str> {
    MountLeverageRow { resting, ..row(key, size, price) }
}

/// A leg of `side` · `quantity` at its own `price` (`None`: a market order), armed by leg `parent`'s fill.
fn leg(side: i32, quantity: f64, price: Option<f64>, parent: Option<usize>) -> MountLeverageLeg {
    MountLeverageLeg { side, quantity, price, parent, linked: Vec::new() }
}

/// The same leg linked (OCO or OUO) to the legs `linked`.
fn linked(leg: MountLeverageLeg, linked: &[usize]) -> MountLeverageLeg {
    MountLeverageLeg { linked: linked.to_vec(), ..leg }
}

/// Cap 2 on an equity of 10 000 (the mount may hold 20 000): whether `legs` on `key` pass over `rows`.
fn passes(
    rows: &[MountLeverageRow<&'static str>],
    key: &'static str,
    legs: &[MountLeverageLeg],
) -> bool {
    judge_mount_leverage(Some(2.0), 10_000.0, rows, &[(&key, UNIT, legs)]).is_none()
}

/// NETTED on the order's row: long 100, sell 200 is 100 short after it (10 000), not 300 (30 000); a
/// reversal whose new side is past the cap is refused, in the one word; the other rows count beside it.
#[test]
fn an_order_is_netted_on_its_own_row() {
    let long = [row("BTC", 100.0, Some(100.0))];
    assert!(passes(&long, "BTC", &[leg(-1, 200.0, None, None)]));
    let sell = [leg(-1, 400.0, None, None)];
    let why = judge_mount_leverage(Some(2.0), 10_000.0, &long, &[(&"BTC", UNIT, &sell[..])]);
    assert!(
        why.is_some_and(|w| w.denial() == RefusalOrderDenial::OverMountLeverage),
        "300 short is 30 000"
    );
    let beside = [row("BTC", 100.0, Some(100.0)), row("ETH", -110.0, Some(100.0))];
    assert!(!passes(&beside, "BTC", &[leg(-1, 200.0, None, None)]), "10 000 + 11 000");
}

/// The mount's OWN row decides what opens: a mount closes what it holds, and a flat mount's sell OPENS,
/// reduce-only or not; a first trade on an instrument it holds no row of counts beside its other rows.
#[test]
fn the_mounts_own_row_decides_what_opens() {
    assert!(passes(&[row("BTC", 150.0, Some(100.0))], "BTC", &[leg(-1, 150.0, None, None)]));
    assert!(!passes(&[row("BTC", 0.0, Some(100.0))], "BTC", &[leg(-1, 250.0, None, None)]));
    assert!(!passes(&[row("ETH", 150.0, Some(100.0))], "BTC", &[leg(1, 60.0, Some(100.0), None)]));
}

/// With NOTHING resting each order is judged alone: the same book judges two orders the same whichever comes
/// first, and two that each fit pass though their sum would not (the simulator hands no resting order; the live
/// core hands the first as resting when it judges the second).
#[test]
fn each_order_is_judged_alone() {
    let rows = [row("BTC", 100.0, Some(100.0))];
    let (a, b) = ([leg(1, 90.0, None, None)], [leg(1, 80.0, None, None)]);
    assert!(passes(&rows, "BTC", &a) && passes(&rows, "BTC", &b), "19 000 and 18 000, each alone");
    let after_a = [resting_on("BTC", 100.0, Some(100.0), a.to_vec())];
    assert!(!passes(&after_a, "BTC", &b), "with the first resting: 27 000");
}

/// Cap 2 on an equity of 10 000: the refusal `legs` on `key` meet over `rows`, figures and all.
fn verdict(
    rows: &[MountLeverageRow<&'static str>],
    key: &'static str,
    legs: &[MountLeverageLeg],
) -> Option<RefusalExecutionRisk> {
    judge_mount_leverage(Some(2.0), 10_000.0, rows, &[(&key, UNIT, legs)])
}

/// The cap-2 refusal at a gross of `gross` on 10 000.
fn over(gross_notional_after: f64) -> Option<RefusalExecutionRisk> {
    let (cap, sizing_equity) = (2.0, 10_000.0);
    Some(RefusalExecutionRisk::MountLeverageOver { gross_notional_after, cap, sizing_equity })
}

/// **An EMPTY resting set judges as the rule did before it**, bit for bit, figures and all: the tables above
/// hand none, and these verdicts are the ones the judge gave before the resting orders were counted.
#[test]
fn an_empty_resting_set_judges_as_before() {
    let long = [row("BTC", 100.0, Some(100.0))];
    assert_eq!(verdict(&long, "BTC", &[leg(-1, 400.0, None, None)]), over(30_000.0), "a reversal");
    assert_eq!(verdict(&long, "BTC", &[leg(-1, 200.0, None, None)]), None);
    let beside = [row("BTC", 100.0, Some(100.0)), row("ETH", -110.0, Some(100.0))];
    assert_eq!(verdict(&beside, "BTC", &[leg(-1, 200.0, None, None)]), over(21_000.0));
    let flat = [row("BTC", 0.0, Some(100.0))];
    assert_eq!(verdict(&flat, "BTC", &[leg(1, 170.0, Some(120.0), None)]), over(20_400.0));
    let unpriced = [row("ETH", 150.0, None)];
    assert_eq!(verdict(&unpriced, "BTC", &[leg(1, 60.0, Some(100.0), None)]), over(21_000.0));
    let oto = [leg(1, 1.0, None, None), leg(1, 150.0, Some(140.0), Some(0))];
    assert_eq!(verdict(&flat, "BTC", &oto), over(21_140.0), "a list's child at its own price");
    let stale = [row("ETH", 0.0, None)];
    let unknown = Some(RefusalExecutionRisk::MountLeverageUnpriced);
    assert_eq!(verdict(&stale, "ETH", &[leg(1, 1.0, None, None)]), unknown);
}

/// The mount's resting orders on the VERB's row add to what it reaches: a buy of 150 rests on a flat row, so a buy
/// of 60 more reaches 210 (21 000, refused) and one of 50 reaches 200 (at the cap, passes).
#[test]
fn resting_orders_on_the_verbs_row_add_to_its_reach() {
    let rows = [resting_on("BTC", 0.0, Some(100.0), vec![leg(1, 150.0, Some(100.0), None)])];
    assert_eq!(verdict(&rows, "BTC", &[leg(1, 60.0, None, None)]), over(21_000.0));
    assert_eq!(verdict(&rows, "BTC", &[leg(1, 50.0, None, None)]), None);
}

/// A resting order on a row the verb does not trade, where the mount holds nothing, counts beside it.
#[test]
fn resting_orders_on_another_row_count() {
    let rows = [
        row("BTC", 0.0, Some(100.0)),
        resting_on("ETH", 0.0, Some(100.0), vec![leg(1, 150.0, Some(100.0), None)]),
    ];
    assert_eq!(verdict(&rows, "BTC", &[leg(1, 60.0, None, None)]), over(21_000.0));
    assert_eq!(verdict(&rows, "BTC", &[leg(1, 50.0, None, None)]), None);
}

/// A two-sided QUOTE counts its WORSE side, never the sum: a buy of 100 at 99 and a sell of 100 at 101 on a flat
/// row count the sell (10 100 at its price above the mark), so a buy of 95 elsewhere fits (19 600) where their sum
/// (20 100 alone) would refuse anything; a buy of 100 there does not (20 100).
#[test]
fn a_two_sided_quote_counts_its_worse_side_never_the_sum() {
    let quote = vec![leg(1, 100.0, Some(99.0), None), leg(-1, 100.0, Some(101.0), None)];
    let rows = [resting_on("BTC", 0.0, Some(100.0), quote), row("ETH", 0.0, Some(100.0))];
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 95.0, None, None)]), None);
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 100.0, None, None)]), over(20_100.0));
}

/// An EXIT resting inside the mount's row adds nothing: long 100 with a sell of 100 at 110 resting counts the long
/// alone, so a buy of 100 more reaches 20 000 (passes) and one of 101 is refused.
#[test]
fn a_resting_exit_inside_the_mounts_row_adds_nothing() {
    let rows = [resting_on("BTC", 100.0, Some(100.0), vec![leg(-1, 100.0, Some(110.0), None)])];
    assert_eq!(verdict(&rows, "BTC", &[leg(1, 100.0, None, None)]), None);
    assert_eq!(verdict(&rows, "BTC", &[leg(1, 101.0, None, None)]), over(20_100.0));
}

/// Two UNLINKED exits of one long are not alternatives: long 100 with a sell of 100 at 110 and a stop of 100 at 90
/// reaches 100 short past flat (11 000 at the higher exit's price), so a buy of 91 elsewhere is refused (20 100)
/// where the same exits linked (OCO) count the long alone (10 000) and let it through.
#[test]
fn two_unlinked_exits_count_what_passes_flat() {
    let exits = vec![leg(-1, 100.0, Some(110.0), None), leg(-1, 100.0, Some(90.0), None)];
    let rows = |exits| [resting_on("BTC", 100.0, Some(100.0), exits), row("ETH", 0.0, Some(100.0))];
    let unlinked = rows(exits.clone());
    assert_eq!(verdict(&unlinked, "ETH", &[leg(1, 90.0, None, None)]), None);
    assert_eq!(verdict(&unlinked, "ETH", &[leg(1, 91.0, None, None)]), over(20_100.0));
    let oco = rows(vec![linked(exits[0].clone(), &[1]), linked(exits[1].clone(), &[0])]);
    assert_eq!(verdict(&oco, "ETH", &[leg(1, 91.0, None, None)]), None, "19 100");
}

/// Resting LINKED legs are alternatives: an OCO pair of two buys of 150 counts one (15 000), so a buy of 50
/// elsewhere fits (20 000) and one of 51 does not.
#[test]
fn linked_resting_legs_are_alternatives() {
    let pair = vec![
        linked(leg(1, 150.0, Some(95.0), None), &[1]),
        linked(leg(1, 150.0, Some(90.0), None), &[0]),
    ];
    let rows = [resting_on("BTC", 0.0, Some(100.0), pair), row("ETH", 0.0, Some(100.0))];
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 50.0, None, None)]), None);
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 51.0, None, None)]), over(20_100.0));
}

/// A held CHILD counts only where its resting parent filled: an entry of 100 resting with its OCO exits held under
/// it reaches 0 to 100, never past it (a buy of 100 elsewhere fits); a buy of 50 held under the entry reaches 150.
#[test]
fn a_held_child_counts_where_its_resting_parent_filled() {
    let bracket = vec![
        leg(1, 100.0, Some(100.0), None),
        linked(leg(-1, 100.0, Some(90.0), Some(0)), &[2]),
        linked(leg(-1, 100.0, Some(110.0), Some(0)), &[1]),
    ];
    let rows = [resting_on("BTC", 0.0, Some(100.0), bracket), row("ETH", 0.0, Some(100.0))];
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 100.0, None, None)]), None);
    let add = vec![leg(1, 100.0, Some(100.0), None), leg(1, 50.0, Some(100.0), Some(0))];
    let rows = [resting_on("BTC", 0.0, Some(100.0), add), row("ETH", 0.0, Some(100.0))];
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 50.0, None, None)]), None);
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 51.0, None, None)]), over(20_100.0));
}

/// A COVERED REDUCE passes whatever rests: long 100 with a buy of 500 resting (60 000, far past the cap) sells 50
/// of its long, while any opening order is refused.
#[test]
fn a_covered_reduce_passes_whatever_rests() {
    let rows = [resting_on("BTC", 100.0, Some(100.0), vec![leg(1, 500.0, None, None)])];
    assert_eq!(verdict(&rows, "BTC", &[leg(-1, 50.0, None, None)]), None);
    assert!(verdict(&rows, "BTC", &[leg(-1, 150.0, None, None)]).is_some(), "past flat opens");
}

/// A resting leg of UNKNOWN value (a market order on a row nothing marks) refuses an opening verb, fail closed; a
/// covered reduce still passes.
#[test]
fn a_resting_leg_of_unknown_value_refuses_an_opening_verb() {
    let rows = [
        row("BTC", 10.0, Some(100.0)),
        resting_on("ETH", 0.0, None, vec![leg(1, 1.0, None, None)]),
    ];
    let unknown = Some(RefusalExecutionRisk::MountLeverageUnpriced);
    assert_eq!(verdict(&rows, "BTC", &[leg(1, 1.0, None, None)]), unknown);
    assert_eq!(verdict(&rows, "BTC", &[leg(-1, 5.0, None, None)]), None, "a covered reduce");
}

/// A resting BUY above the mark counts at its limit: 150 at 130 is 19 500, so a buy of 5 elsewhere fits (20 000)
/// and one of 6 does not (20 100).
#[test]
fn a_resting_buy_above_the_mark_counts_at_its_limit() {
    let rows = [
        resting_on("BTC", 0.0, Some(100.0), vec![leg(1, 150.0, Some(130.0), None)]),
        row("ETH", 0.0, Some(100.0)),
    ];
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 5.0, None, None)]), None);
    assert_eq!(verdict(&rows, "ETH", &[leg(1, 6.0, None, None)]), over(20_100.0));
}

/// [`mount_leverage_modify_unit`] on its own copy of `unit`: the unit at its new terms when it is judged.
fn unit_judged(
    order: &MountLeverageModified,
    terms: (Option<f64>, Option<f64>, Option<f64>),
    held_row: f64,
    mut unit: Vec<MountLeverageLeg>,
    at: usize,
) -> Option<Vec<MountLeverageLeg>> {
    mount_leverage_modify_unit(order, terms, held_row, &mut unit, at).then_some(unit)
}

/// **The live core's modify rule** ([`mount_leverage_modify_unit`]): the WHOLE unit at its new terms, never the
/// growth alone. A buy with 40 left of it, 60 filled, grown to rest 180 is 180 (60 + 180 = 24 000, refused); an exit
/// of 100 over a long of 100 grown to 190 is all 190 (judged: 90 short past flat); a size-only decrease and a
/// repriced exit the row covers pass unjudged; a leg of a list carries the whole list, its new terms on it.
#[test]
fn a_modify_unit_is_judged_whole_at_its_new_terms() {
    let live = modified(1, 40.0, 100.0);
    let unit = vec![leg(1, 40.0, Some(100.0), None)];
    let grown = unit_judged(&live, (Some(180.0), None, None), 60.0, unit.clone(), 0);
    let grown = grown.expect("a grow is judged");
    assert_eq!(grown[0].quantity, 180.0, "its whole new rest");
    let long = [row("BTC", 60.0, Some(100.0))];
    assert_eq!(verdict(&long, "BTC", &grown), over(24_000.0));
    let to_140 = unit_judged(&live, (Some(140.0), None, None), 60.0, unit.clone(), 0);
    assert_eq!(verdict(&long, "BTC", &to_140.expect("judged")), None, "20 000");
    let decrease = unit_judged(&live, (Some(20.0), None, None), 60.0, unit, 0);
    assert!(decrease.is_none(), "a size-only decrease");

    let exit = MountLeverageModified { reduce_only: true, ..modified(-1, 100.0, 110.0) };
    let unit = vec![leg(-1, 100.0, Some(110.0), None)];
    let held = [row("BTC", 100.0, Some(100.0))];
    let grown = unit_judged(&exit, (Some(190.0), None, None), 100.0, unit.clone(), 0);
    let grown = grown.expect("an exit grown past the row is judged");
    assert_eq!(grown[0].quantity, 190.0);
    assert_eq!(verdict(&held, "BTC", &grown), None, "90 short: 9 900");
    let past = unit_judged(&exit, (Some(370.0), None, None), 100.0, unit.clone(), 0);
    assert_eq!(verdict(&held, "BTC", &past.expect("judged")), over(29_700.0), "270 short at 110");
    let repriced = unit_judged(&exit, (None, Some(105.0), None), 100.0, unit, 0);
    assert!(repriced.is_none(), "a repriced exit the row covers");

    // a bracket's entry grown: the whole list, its held exits under it, the entry at its new size
    let entry = modified(1, 100.0, 100.0);
    let list = vec![
        leg(1, 100.0, Some(100.0), None),
        linked(leg(-1, 100.0, Some(90.0), Some(0)), &[2]),
        linked(leg(-1, 100.0, Some(110.0), Some(0)), &[1]),
    ];
    let legs = unit_judged(&entry, (Some(210.0), None, None), 0.0, list.clone(), 0);
    let legs = legs.expect("the list is judged");
    assert_eq!(legs.iter().map(|l| l.quantity).collect::<Vec<_>>(), [210.0, 100.0, 100.0]);
    let flat = [row("BTC", 0.0, Some(100.0))];
    assert_eq!(verdict(&flat, "BTC", &legs), over(21_000.0));
    // a held exit of the list repriced: covered by the position its entry puts on
    let stop = MountLeverageModified {
        kind: Some(vike_model::OrderType::Stop),
        limit: None,
        trigger: Some(90.0),
        reduce_only: true,
        ..modified(-1, 100.0, 0.0)
    };
    assert!(unit_judged(&stop, (None, Some(85.0), None), 0.0, list, 1).is_none());
}

/// OCO siblings are ALTERNATIVES (review #2): an OCO exit pair over the mount's long is a covered reduce,
/// and an OCO pair of two buys of 150 counts one (15 750 at the worse price, 105), never their sum.
#[test]
fn linked_legs_are_alternatives_never_a_sum() {
    let long = [row("BTC", 190.0, Some(100.0))];
    let exits = [
        linked(leg(-1, 190.0, Some(110.0), None), &[1]),
        linked(leg(-1, 190.0, Some(90.0), None), &[0]),
    ];
    assert!(passes(&long, "BTC", &exits), "an exit pair over the long");
    let entries = [
        linked(leg(1, 150.0, Some(95.0), None), &[1]),
        linked(leg(1, 150.0, Some(105.0), None), &[0]),
    ];
    assert!(passes(&[], "BTC", &entries), "one of the two fills");
}

/// An order list's legs count at their OWN prices (review #4), a child where its parent filled: a market
/// buy of 1 arming a breakout buy of 150 at 140 reaches 151 at the worse of the mark and 140 (21 140),
/// refused, where valuing the child at the first leg's price (15 100) would pass; a depth-2 chain adds up.
#[test]
fn a_lists_legs_are_valued_at_their_own_prices() {
    let flat = [row("BTC", 0.0, Some(100.0))];
    let oto = [leg(1, 1.0, None, None), leg(1, 150.0, Some(140.0), Some(0))];
    assert!(!passes(&flat, "BTC", &oto));
    let chain =
        [leg(1, 50.0, None, None), leg(1, 50.0, None, Some(0)), leg(1, 110.0, None, Some(1))];
    assert!(!passes(&flat, "BTC", &chain), "5 000 + 5 000 + 11 000");
    assert!(passes(&flat, "BTC", &chain[..2]), "10 000");
}

/// A BRACKET is its entry: its reduce-only exits, OCO under the entry, net the row in QUANTITY back toward
/// flat, so an entry that fits passes whatever its exits' prices (review round 4 #4: netting in notional
/// counted a take-profit at 300 as 57 000 of profit against the entry's 19 000, and refused it).
#[test]
fn a_bracket_is_its_entry() {
    let flat = [row("BTC", 0.0, Some(100.0))];
    let bracket = |take_profit: f64| {
        [
            leg(1, 190.0, None, None),
            linked(leg(-1, 190.0, Some(90.0), Some(0)), &[2]),
            linked(leg(-1, 190.0, Some(take_profit), Some(0)), &[1]),
        ]
    };
    assert!(passes(&flat, "BTC", &bracket(110.0)), "19 000");
    assert!(passes(&flat, "BTC", &bracket(300.0)), "a far take-profit is no exposure");
    let ladder = [
        leg(1, 190.0, None, None),
        linked(leg(-1, 190.0, Some(90.0), Some(0)), &[2, 3]),
        linked(leg(-1, 95.0, Some(110.0), Some(0)), &[1, 3]),
        linked(leg(-1, 95.0, Some(120.0), Some(0)), &[1, 2]),
    ];
    assert!(passes(&flat, "BTC", &ladder), "a ladder is its entry too");
}

/// An order whose value cannot be known is REFUSED, fail closed (review #5): a market order on an
/// instrument nothing marks (a never-quoted leg, a flat stale row); a priced order there passes, and a
/// covered reduce passes whatever.
#[test]
fn an_order_of_unknown_value_is_refused() {
    let stale = [row("ETH", 0.0, None)];
    assert!(!passes(&stale, "ETH", &[leg(1, 1.0, None, None)]), "no price, no mark");
    assert!(!passes(&[], "ETH", &[leg(1, 1.0, None, None)]), "no row at all");
    assert!(passes(&stale, "ETH", &[leg(1, 1.0, Some(50.0), None)]), "its own price");
    let held = [row("ETH", 5.0, None)];
    assert!(passes(&held, "ETH", &[leg(-1, 5.0, None, None)]), "a reduce is not held up");
    assert!(!passes(&[], "ETH", &[leg(1, f64::NAN, Some(50.0), None)]), "a NaN size");
}

/// A held row nothing prices is valued at its own average entry (round 2 #3 stays): it cannot block the
/// mount for ever, and still counts.
#[test]
fn an_unpriced_row_is_valued_at_its_entry() {
    let small = [row("ETH", 5.0, None)];
    assert!(passes(&small, "BTC", &[leg(1, 1.0, Some(100.0), None)]), "500 + 100");
    let large = [row("ETH", 150.0, Some(f64::NAN))];
    assert!(!passes(&large, "BTC", &[leg(1, 60.0, Some(100.0), None)]), "15 000 + 6 000");
    let inverse = MountLeverageRow {
        value: vike_model::ContractValue::inverse(10.0),
        ..row("ETH", 5.0, None)
    };
    assert!(passes(&[inverse], "BTC", &[leg(1, 1.0, Some(100.0), None)]), "50 + 100");
    let refused = [leg(1, 60.0, Some(100.0), None)];
    let off = judge_mount_leverage(None, 10_000.0, &large, &[(&"BTC", UNIT, &refused[..])]);
    assert_eq!(off, None, "no cap");
}

/// An OPENING order is valued at the WORSE of its own price and the mark (review round 4 #1): a sell limit
/// of 300 at 1 fills near the mark 100 (30 000, refused; valued at its own price it was 300), a buy stop of
/// 250 at 50 triggers at once (25 000, refused; it was 12 500), while a resting buy of 150 at 120, above the
/// mark, counts its own price (18 000) and passes. An inverse contract's notional is its contract value,
/// whatever the price.
#[test]
fn an_opening_order_is_valued_at_the_worse_of_its_price_and_the_mark() {
    let flat = [row("BTC", 0.0, Some(100.0))];
    assert!(!passes(&flat, "BTC", &[leg(-1, 300.0, Some(1.0), None)]), "a sell through the market");
    assert!(!passes(&flat, "BTC", &[leg(1, 250.0, Some(50.0), None)]), "a stop that fires at once");
    assert!(passes(&flat, "BTC", &[leg(1, 150.0, Some(120.0), None)]), "18 000");
    assert!(!passes(&flat, "BTC", &[leg(1, 170.0, Some(120.0), None)]), "20 400");
    let inverse = vike_model::ContractValue::inverse(10.0);
    let book = [MountLeverageRow { value: inverse, ..row("BTC", 0.0, Some(100.0)) }];
    for price in [1.0, 1_000.0] {
        let legs = [leg(1, 1_999.0, Some(price), None)];
        let order = [(&"BTC", inverse, &legs[..])];
        let why = judge_mount_leverage(Some(2.0), 10_000.0, &book, &order);
        assert_eq!(why, None, "19 990 at {price}");
    }
}

/// Cap 2 on 10 000: why a COMBO trading `a` on `A` and `b` on `B` is refused over `rows`.
fn combo(
    rows: &[MountLeverageRow<&'static str>],
    (a, b): (MountLeverageLeg, MountLeverageLeg),
) -> Option<RefusalExecutionRisk> {
    let (a, b) = ([a], [b]);
    judge_mount_leverage(Some(2.0), 10_000.0, rows, &[(&"A", UNIT, &a[..]), (&"B", UNIT, &b[..])])
}

/// A COMBO is ONE unit (review round 4 #3), all its legs or none: a roll of the mount's long 150 on `A` into
/// 150 on `B` holds 15 000 before and after (judged leg by leg, `B` alone counted 30 000 beside `A`, refused),
/// and buys of 110 on two flat rows reach 22 000 together (each alone was 11 000), refused.
#[test]
fn a_combo_is_judged_as_one_unit() {
    let rows = [row("A", 150.0, Some(100.0)), row("B", 0.0, Some(100.0))];
    let roll = combo(&rows, (leg(-1, 150.0, None, None), leg(1, 150.0, None, None)));
    assert_eq!(roll, None, "a roll moves its exposure, it adds none");
    let flat = [row("A", 0.0, Some(100.0)), row("B", 0.0, Some(100.0))];
    let both = combo(&flat, (leg(1, 110.0, None, None), leg(1, 110.0, None, None)));
    assert!(both.is_some_and(|w| w.denial() == RefusalOrderDenial::OverMountLeverage), "22 000");
}

/// A limit order of `side`, `left` to fill, at `limit`, as a modify names it.
fn modified(side: i32, left: f64, limit: f64) -> MountLeverageModified {
    MountLeverageModified {
        side,
        left,
        kind: Some(vike_model::OrderType::Limit),
        limit: Some(limit),
        trigger: None,
        discretion: None,
        reduce_only: false,
    }
}

/// A STOP-LIMIT keeps its LIMIT as its price when a modify names only a trigger (review round 5 #6); a plain
/// stop's one price is its trigger.
#[test]
fn a_stop_limits_modify_keeps_its_limit_as_its_price() {
    let stop_limit = MountLeverageModified {
        kind: Some(vike_model::OrderType::StopLimit),
        trigger: Some(120.0),
        ..modified(1, 140.0, 135.0)
    };
    let unit = vec![leg(1, 140.0, Some(135.0), None)];
    let legs = unit_judged(&stop_limit, (Some(160.0), None, Some(101.0)), 0.0, unit.clone(), 0);
    assert_eq!(legs.map(|l| l[0].price), Some(Some(135.0)));
    let stop = MountLeverageModified {
        limit: None,
        kind: Some(vike_model::OrderType::Stop),
        ..stop_limit
    };
    let legs = unit_judged(&stop, (None, Some(101.0), None), 0.0, unit, 0);
    assert_eq!(legs.map(|l| l[0].price), Some(Some(101.0)));
}

/// [`mount_leverage_resting_leg`], the one valuation of a resting order: a limit at its limit, a stop at its
/// trigger, a stop-limit at its limit, a discretionary limit at its WORST (a buy's limit plus the amount, a sell's
/// less it), a market order at no price of its own (the mark), what is left to fill its quantity, no links.
#[test]
fn a_resting_order_is_one_leg_at_its_own_price() {
    let price =
        |side, terms, discretion| mount_leverage_resting_leg(side, 7.0, terms, discretion).price;
    assert_eq!(price(1, (Some(100.0), None), None), Some(100.0), "a limit");
    assert_eq!(price(-1, (None, Some(90.0)), None), Some(90.0), "a stop");
    assert_eq!(price(1, (Some(105.0), Some(101.0)), None), Some(105.0), "a stop-limit");
    assert_eq!(price(1, (Some(100.0), None), Some(2.0)), Some(102.0), "a discretionary buy");
    assert_eq!(price(-1, (Some(100.0), None), Some(2.0)), Some(98.0), "a discretionary sell");
    assert_eq!(price(1, (None, None), None), None, "a market order");
    let leg = mount_leverage_resting_leg(-1, 7.0, (Some(100.0), None), None);
    assert_eq!((leg.side, leg.quantity, leg.parent, leg.linked.len()), (-1, 7.0, None, 0));
}

/// The judge's working memory is REUSED ([`judge_mount_leverage_in`], the live core's no-allocation path): two verbs
/// of one shape judged with one scratch leave its capacity where the first left it, at the verdicts
/// [`judge_mount_leverage`] gives (a buy of 60 beside a resting buy of 150 refused, one of 50 at the cap).
#[test]
fn the_judges_scratch_is_reused() {
    let resting = vec![leg(1, 150.0, Some(100.0), None), leg(-1, 50.0, Some(110.0), None)];
    let rows = [resting_on("BTC", 0.0, Some(100.0), resting)];
    let mut scratch = MountLeverageScratch::default();
    let judge = |qty: f64, scratch: &mut MountLeverageScratch| {
        let legs = [leg(1, qty, None, None)];
        let order = [(&"BTC", UNIT, &legs[..])];
        let both = judge_mount_leverage(Some(2.0), 10_000.0, &rows, &order);
        let reused =
            judge_mount_leverage_in(Some(2.0), 10_000.0, &rows, (1, &|i| order[i]), scratch);
        assert_eq!(reused, both, "one verdict either way");
        reused
    };
    assert_eq!(judge(60.0, &mut scratch), over(21_000.0));
    let warm = scratch.capacity();
    assert!(warm > 0, "it holds the verb's room");
    assert_eq!(judge(50.0, &mut scratch), None);
    assert_eq!(scratch.capacity(), warm, "no buffer grew");
}
