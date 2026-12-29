//! The rebalance law's worked cases: the rows of the specification's situation table a plan decides (row numbers
//! in each test's doc), the owner's example first, then the whole-request refusals. The laws over random books are
//! `tests/integration/rebalance_property_tests.rs`.

use super::*;

const ACCOUNT: &str = "binance";

fn sym(name: &str) -> Symbol {
    Symbol::new(name)
}

fn grid(lot: f64) -> Grid {
    Grid { tick_size: None, lot_size: Some(lot), min_notional: None, min_qty: None }
}

/// A spot leg: `position` units held at `price`, aiming at `weight` of the equity, sized on `lot`.
fn spot(name: &str, weight: f64, position: f64, price: f64, lot: f64) -> RebalanceBookLeg {
    RebalanceBookLeg {
        leg: sym(name),
        account: sym(ACCOUNT),
        weight,
        position,
        price,
        value: ContractValue::linear(1.0),
        rate: 1.0,
        grid: grid(lot),
        margin_mode: MarginMode::Cash,
        margin_rate: 1.0,
    }
}

/// The same leg on a margin (cross) account, at a 10 % initial-margin rate.
fn perp(name: &str, weight: f64, position: f64, price: f64, lot: f64) -> RebalanceBookLeg {
    RebalanceBookLeg {
        margin_mode: MarginMode::Cross,
        margin_rate: 0.1,
        ..spot(name, weight, position, price, lot)
    }
}

fn book(
    equity: f64,
    free_cash: f64,
    commission_rate: f64,
    legs: Vec<RebalanceBookLeg>,
) -> RebalanceBook {
    RebalanceBook { equity, free_cash, commission_rate, legs, ..RebalanceBook::default() }
}

fn order(leg: &str, side: i32, quantity: f64) -> RebalanceOrder {
    RebalanceOrder { leg: sym(leg), side, quantity }
}

fn denied(leg: &str, denial: RefusalOrderDenial) -> RebalanceDenied {
    RebalanceDenied { leg: sym(leg), denial }
}

/// The owner's book of §2.3: 10,000 in BTC 6,000 and ETH 4,000, no cash, aiming at 40/40/20 with SOL.
fn owners_book() -> RebalanceBook {
    book(
        10_000.0,
        0.0,
        0.001,
        vec![
            spot("BTC", 0.4, 0.1, 60_000.0, 0.0001),
            spot("ETH", 0.4, 1.0, 4_000.0, 0.0001),
            spot("SOL", 0.2, 0.0, 200.0, 0.01),
        ],
    )
}

/// `at_plan` once its first leg sold `sold` units at its price, the commission paid out of the proceeds.
fn after_selling(at_plan: &RebalanceBook, sold: f64) -> RebalanceBook {
    let mut after = at_plan.clone();
    let proceeds = sold * after.legs[0].price;
    after.free_cash += proceeds - proceeds * after.commission_rate;
    after.legs[0].position -= sold;
    after.equity =
        after.free_cash + compensated_sum(after.legs.iter().map(|leg| leg.position * leg.price));
    after
}

/// Row 1 (§2.3), with the default 0.25 % buffer (ruling 4): sell 0.0333 BTC; once it filled, buy 9.84 SOL on the
/// 1,996 the sale raised, cut by s = 0.98451, leaving 26.03 in cash.
#[test]
fn the_owners_example_sells_0_0333_btc_then_buys_9_84_sol() {
    let at_plan = owners_book();
    let planned = plan(&at_plan).unwrap();
    assert_eq!(planned.reductions, vec![order("BTC", -1, 0.0333)]);
    assert_eq!(planned.increases, vec![order("SOL", 1, 10.0)]);
    assert!(planned.held.is_empty());

    let after = after_selling(&at_plan, 0.0333);
    assert!((after.free_cash - 1_996.002).abs() < 1e-9, "{}", after.free_cash);
    let fitted = fit(&after, &planned.increases).unwrap();
    assert_eq!(fitted.orders, vec![order("SOL", 1, 9.84)]);
    assert_eq!(fitted.binding, Some(RefusalOrderDenial::CashOverbuy));
    assert!((0.98451..0.98452).contains(&fitted.scale), "{}", fitted.scale);
    let left = after.free_cash - 9.84 * 200.0 * 1.001;
    assert!((left - 26.034).abs() < 1e-9, "{left}");
}

/// Ruling 4: the buffer is 0.25 % of equity unless the call states its own; with none, the same sale buys 9.97 SOL.
#[test]
fn the_cash_buffer_is_a_quarter_percent_unless_the_call_states_one() {
    assert_eq!(RebalanceBook::default().buffer, DEFAULT_CASH_BUFFER);
    assert_eq!(DEFAULT_CASH_BUFFER, 0.0025);
    let at_plan = RebalanceBook { buffer: 0.0, ..owners_book() };
    let planned = plan(&at_plan).unwrap();
    let fitted = fit(&after_selling(&at_plan, 0.0333), &planned.increases).unwrap();
    assert_eq!(fitted.orders, vec![order("SOL", 1, 9.97)]);
}

/// Row 2: the sale filled 0.02 of its 0.0333 (the rest cut by volume, then cancelled): the increases are sized on
/// what it raised, and the shortfall is not sent again.
#[test]
fn a_partly_filled_reduction_sizes_the_increases_on_what_filled() {
    let at_plan = owners_book();
    let planned = plan(&at_plan).unwrap();
    let fitted = fit(&after_selling(&at_plan, 0.02), &planned.increases).unwrap();
    assert_eq!(fitted.orders, vec![order("SOL", 1, 5.86)]);
    assert_eq!(fitted.binding, Some(RefusalOrderDenial::CashOverbuy));
}

/// Row 3: the sale was refused (a stopped account, a risk limit, the venue): no proceeds, so on a spot account
/// every increase is cut to nothing, in the cash rule's words.
#[test]
fn a_refused_reduction_raises_nothing_and_the_increases_are_cut_to_nothing() {
    let at_plan = owners_book();
    let planned = plan(&at_plan).unwrap();
    let fitted = fit(&at_plan, &planned.increases).unwrap();
    assert!(fitted.orders.is_empty());
    assert_eq!(fitted.denied, vec![denied("SOL", RefusalOrderDenial::CashOverbuy)]);
    assert_eq!(fitted.scale, 0.0);
}

/// Row 5: long to short is always two children, the reduce-only close of the whole position (wave 1) and the open
/// of the far side (wave 2); on a margin account with nothing armed the open goes whole.
#[test]
fn a_sign_flip_is_a_reduce_only_close_then_an_open() {
    let at_plan = book(10_000.0, 0.0, 0.001, vec![perp("ETH", -0.2, 1.0, 4_000.0, 0.01)]);
    let planned = plan(&at_plan).unwrap();
    assert_eq!(planned.reductions, vec![order("ETH", -1, 1.0)]);
    assert_eq!(planned.increases, vec![order("ETH", -1, 0.5)]);
    let fitted = fit(&at_plan, &planned.increases).unwrap();
    assert_eq!(fitted.orders, vec![order("ETH", -1, 0.5)]);
    assert_eq!((fitted.scale, fitted.binding), (1.0, None));
}

/// Rows 5 and 9: a flip whose open is below the venue's minimum still closes; the open is held in the gate's words.
#[test]
fn a_flip_whose_open_is_below_the_minimum_still_closes() {
    let mut leg = perp("ETH", -0.2, 1.0, 4_000.0, 0.01);
    leg.grid.min_qty = Some(1.0);
    let planned = plan(&book(10_000.0, 0.0, 0.0, vec![leg])).unwrap();
    assert_eq!(planned.reductions, vec![order("ETH", -1, 1.0)]);
    assert!(planned.increases.is_empty());
    assert_eq!(planned.held, vec![denied("ETH", RefusalOrderDenial::BelowMinQty)]);
}

/// Row 8: a leg with no usable price holds, one whose quote currency has no usable rate holds, and the rest of
/// the basket goes on.
#[test]
fn a_leg_without_a_usable_price_holds_and_the_others_go_on() {
    let unrated = RebalanceBookLeg { rate: f64::NAN, ..spot("EURUSD", 0.2, 0.0, 1.1, 1.0) };
    let at_plan = book(
        10_000.0,
        10_000.0,
        0.0,
        vec![spot("BTC", 0.3, 0.1, 0.0, 0.0001), unrated, spot("SOL", 0.2, 0.0, 200.0, 0.01)],
    );
    let planned = plan(&at_plan).unwrap();
    assert_eq!(
        planned.held,
        vec![
            denied("BTC", RefusalOrderDenial::NoReferencePrice),
            denied("EURUSD", RefusalOrderDenial::QuoteRateStale)
        ]
    );
    assert!(planned.reductions.is_empty());
    assert_eq!(planned.increases, vec![order("SOL", 1, 10.0)]);

    // the price is gone again at the release: the increase is denied, nothing is sized at zero
    let mut released = at_plan.clone();
    released.legs[2].price = f64::NAN;
    let fitted = fit(&released, &planned.increases).unwrap();
    assert_eq!(fitted.denied, vec![denied("SOL", RefusalOrderDenial::NoReferencePrice)]);
}

/// Row 9: an increase below the venue's minimum quantity or notional, or below the call's own minimum, is not sent;
/// a close to zero below every minimum is sent whole, unrounded; a reduction within one lot of its target is the
/// target on the grid and sends nothing.
#[test]
fn minimums_judge_opening_children_only() {
    let mut small = spot("SOL", 0.001, 0.0, 200.0, 0.01);
    small.grid.min_qty = Some(0.1); // wants 0.05
    let mut thin = spot("ADA", 0.0005, 0.0, 0.5, 1.0);
    thin.grid.min_notional = Some(10.0); // wants 10 units, 5.0 of notional
    let mut dust = spot("BTC", 0.0, 0.00005, 60_000.0, 0.0001);
    dust.grid.min_qty = Some(0.001);
    let near = spot("ETH", 0.4, 1.00002, 4_000.0, 0.0001); // 0.00002 over its target of 1
    let tiny = spot("DOGE", 0.0001, 0.0, 0.1, 0.01); // wants 10 units, 1.0 of notional
    let at_plan = RebalanceBook {
        min_order: 0.0002, // 2.0 of the 10,000
        ..book(10_000.0, 10_000.0, 0.0, vec![small, thin, dust, near, tiny])
    };
    let planned = plan(&at_plan).unwrap();
    assert_eq!(planned.reductions, vec![order("BTC", -1, 0.00005)]);
    assert!(planned.increases.is_empty());
    assert_eq!(
        planned.held,
        vec![
            denied("SOL", RefusalOrderDenial::BelowMinQty),
            denied("ADA", RefusalOrderDenial::BelowMinNotional),
            denied("DOGE", RefusalOrderDenial::BelowMinNotional),
        ]
    );
}

/// One dust guard (decision 0346): an opening child its own float product left dust under the venue's minimum notional
/// meets it, as at the gate: 0.29 SOL at 100 is `28.999999999999996` against a floor of 29 and is sent; 0.28 is held.
#[test]
fn a_child_its_float_product_left_dust_under_the_venues_minimum_is_sent() {
    let at = |weight| {
        let mut leg = spot("SOL", weight, 0.0, 100.0, 0.01);
        leg.grid.min_notional = Some(29.0);
        plan(&book(10_000.0, 10_000.0, 0.0, vec![leg])).unwrap()
    };
    let met = at(0.0029);
    assert_eq!(met.increases, vec![order("SOL", 1, 0.29)], "{:?}", met.held);
    let short = at(0.0028);
    assert_eq!(short.held, vec![denied("SOL", RefusalOrderDenial::BelowMinNotional)]);
}

/// One dust guard (decision 0346, row 51): the call's OWN floor is met as the venue's is. 0.29 SOL at 100 is
/// `28.999999999999996` against 0.1 % of 29,000 (29) and is sent; 0.28 is held.
#[test]
fn a_child_its_float_product_left_dust_under_the_calls_own_floor_is_sent() {
    let at = |weight| {
        let legs = vec![spot("SOL", weight, 0.0, 100.0, 0.01)];
        plan(&RebalanceBook { min_order: 0.001, ..book(29_000.0, 29_000.0, 0.0, legs) }).unwrap()
    };
    let met = at(0.001);
    assert_eq!(met.increases, vec![order("SOL", 1, 0.29)], "{:?}", met.held);
    let short = at(0.000_99);
    assert_eq!(short.held, vec![denied("SOL", RefusalOrderDenial::BelowMinNotional)]);
}

/// Row 12: the taker commission of every increase comes out of the cash budget: 2,000 of cash buys 9.99 SOL at 200 and
/// 0.1 %, not 10; with no commission it buys 10.
#[test]
fn the_taker_commission_comes_out_of_the_budget() {
    let increases = [order("SOL", 1, 10.0)];
    let legs = vec![spot("SOL", 0.2, 0.0, 200.0, 0.01)];
    let with_commission = fit(
        &RebalanceBook { buffer: 0.0, ..book(10_000.0, 2_000.0, 0.001, legs.clone()) },
        &increases,
    )
    .unwrap();
    assert_eq!(with_commission.orders, vec![order("SOL", 1, 9.99)]);
    assert_eq!(with_commission.binding, Some(RefusalOrderDenial::CashOverbuy));
    let no_commission =
        fit(&RebalanceBook { buffer: 0.0, ..book(10_000.0, 2_000.0, 0.0, legs) }, &increases)
            .unwrap();
    assert_eq!(no_commission.orders, vec![order("SOL", 1, 10.0)]);
    assert_eq!(no_commission.binding, None);
}

/// **A budget that binds at a round number still sends the lots it pays for**: a 1x cap on 0.3 leaves 0.3 of room for 5
/// lots wanted at 0.1 on a lot of 1. The share, 0.6, sizes 3 lots, which cost `0.30000000000000004` in f64: float dust
/// over the room, which the budget admits as every cap does (`vike_model::cap_on_step`, decision 0346), so 3 are sent
/// (2 while the budget read the dust as an excess and its slack cut a lot). A fourth lot is a real excess.
#[test]
fn a_budget_binding_at_a_round_number_still_sends_the_lots_it_pays_for() {
    assert_eq!(3.0 * 0.1, 0.30000000000000004, "three lots cost the room and its dust");
    let capped = RebalanceBook {
        max_leverage: Some(1.0),
        ..book(0.3, 0.0, 0.0, vec![perp("ADA", 0.0, 0.0, 0.1, 1.0)])
    };
    let fitted = fit(&capped, &[order("ADA", 1, 5.0)]).unwrap();
    assert_eq!(fitted.orders, vec![order("ADA", 1, 3.0)], "was 2: {fitted:?}");
    assert_eq!(fitted.binding, Some(RefusalOrderDenial::OverMountLeverage));
    // 0.35 of room pays for 3 lots and no fourth
    let roomier = RebalanceBook { equity: 0.35, ..capped };
    let fitted = fit(&roomier, &[order("ADA", 1, 5.0)]).unwrap();
    assert_eq!(fitted.orders, vec![order("ADA", 1, 3.0)], "{fitted:?}");
}

/// Row 13: on a margin account the cash budget binds nothing; the mount's leverage cap and the account's margin
/// bind only when armed. The cap counts every row the mount holds, a symbol no target names included (row 23),
/// and no child names that symbol.
#[test]
fn the_budgets_bind_only_where_armed() {
    let increases = [order("ETH", 1, 2.0), order("BTC", 1, 0.1)]; // 8,000 and 6,000 of notional
    let legs = vec![perp("ETH", 0.0, 0.0, 4_000.0, 0.01), perp("BTC", 0.0, 0.0, 60_000.0, 0.0001)];
    let free = book(10_000.0, 0.0, 0.001, legs);
    let whole = fit(&free, &increases).unwrap();
    assert_eq!(whole.orders, increases);
    assert_eq!((whole.scale, whole.binding), (1.0, None));

    // a 2x cap on 10,000 with 13,000 already held: 7,000 of room for 14,000 wanted
    let capped = fit(
        &RebalanceBook { max_leverage: Some(2.0), mount_gross: 13_000.0, ..free.clone() },
        &increases,
    )
    .unwrap();
    assert_eq!(capped.orders, vec![order("ETH", 1, 1.0), order("BTC", 1, 0.05)]);
    assert_eq!(capped.binding, Some(RefusalOrderDenial::OverMountLeverage));

    // 700 of buying power at a 10 % rate, no buffer: 7,000 of notional
    let margined =
        fit(&RebalanceBook { buying_power: Some(700.0), buffer: 0.0, ..free }, &increases).unwrap();
    assert_eq!(margined.orders, vec![order("ETH", 1, 1.0), order("BTC", 1, 0.05)]);
    assert_eq!(margined.binding, Some(RefusalOrderDenial::InsufficientMargin));
}

/// Row 15: weights over one on cash are cut to the cash; under one leave the rest in cash; a third three times,
/// unrounded, never spends past the cash by the rounding of its sum.
#[test]
fn weights_that_do_not_sum_to_one() {
    let over = book(
        10_000.0,
        10_000.0,
        0.0,
        vec![spot("A", 0.6, 0.0, 100.0, 1.0), spot("B", 0.6, 0.0, 100.0, 1.0)],
    );
    let over = RebalanceBook { buffer: 0.0, ..over };
    let fitted = fit(&over, &plan(&over).unwrap().increases).unwrap();
    assert_eq!(fitted.orders, vec![order("A", 1, 50.0), order("B", 1, 50.0)]);

    let mut under = over.clone();
    under.legs.iter_mut().for_each(|leg| leg.weight = 0.3);
    let fitted = fit(&under, &plan(&under).unwrap().increases).unwrap();
    assert_eq!(fitted.orders, vec![order("A", 1, 30.0), order("B", 1, 30.0)]);
    assert_eq!(fitted.binding, None);

    let third = |name: &str| RebalanceBookLeg {
        grid: Grid { lot_size: None, ..grid(1.0) },
        ..spot(name, 1.0 / 3.0, 0.0, 7.0, 1.0)
    };
    let thirds = RebalanceBook {
        buffer: 0.0,
        ..book(10_000.0, 10_000.0, 0.0, vec![third("A"), third("B"), third("C")])
    };
    let fitted = fit(&thirds, &plan(&thirds).unwrap().increases).unwrap();
    let spent = compensated_sum(fitted.orders.iter().map(|o| o.quantity * 7.0));
    assert_eq!(fitted.orders.len(), 3);
    assert!(spent <= 10_000.0 && spent > 10_000.0 - 1e-6, "{spent}");
}

/// Row 16 and ruling 1: SOL 2,000 and ADA 1,000 wanted with 2,400 to spend: EVERY increase is cut by one scale,
/// SOL 1,600 and ADA 800, whichever leg the request named first.
#[test]
fn not_enough_cash_cuts_every_increase_by_one_scale_whatever_the_order() {
    let legs = vec![spot("SOL", 0.0, 0.0, 200.0, 0.01), spot("ADA", 0.0, 0.0, 0.25, 1.0)];
    let short = RebalanceBook { buffer: 0.0, ..book(10_000.0, 2_400.0, 0.0, legs) };
    let fitted = fit(&short, &[order("SOL", 1, 10.0), order("ADA", 1, 4_000.0)]).unwrap();
    assert_eq!(fitted.orders, vec![order("SOL", 1, 8.0), order("ADA", 1, 3_200.0)]);
    let reversed = fit(&short, &[order("ADA", 1, 4_000.0), order("SOL", 1, 10.0)]).unwrap();
    assert_eq!(reversed.orders, vec![order("ADA", 1, 3_200.0), order("SOL", 1, 8.0)]);
    assert_eq!(reversed.scale, fitted.scale);
}

/// A book already at its targets plans nothing, and a leg the release book no longer has is denied, never sized.
#[test]
fn a_book_at_its_targets_plans_nothing() {
    let at_target = book(
        10_000.0,
        2_000.0,
        0.001,
        vec![
            spot("BTC", 0.4, 4_000.0 / 60_000.0, 60_000.0, 0.0001),
            spot("ETH", 0.4, 1.0, 4_000.0, 0.0001),
        ],
    );
    assert_eq!(plan(&at_target).unwrap(), RebalancePlan::default());
    let fitted = fit(&at_target, &[order("SOL", 1, 1.0)]).unwrap();
    assert_eq!(fitted.denied, vec![denied("SOL", RefusalOrderDenial::NoReferencePrice)]);
}

/// §2.2 step 1 and row 10: a request the plan cannot keep is refused whole and plans nothing.
#[test]
fn a_broken_request_is_refused_whole() {
    let good = owners_book();
    let with = |change: fn(&mut RebalanceBook)| {
        let mut book = good.clone();
        change(&mut book);
        plan(&book)
    };
    assert_eq!(with(|b| b.legs.clear()), Err(RebalanceBroken::NoLegs));
    assert_eq!(
        with(|b| b.legs[2].leg = sym("BTC")),
        Err(RebalanceBroken::DuplicateLeg { leg: sym("BTC") })
    );
    assert_eq!(
        with(|b| b.legs[1].weight = f64::NAN),
        Err(RebalanceBroken::WeightNotFinite { leg: sym("ETH") })
    );
    assert_eq!(
        with(|b| b.legs[2].weight = -0.2),
        Err(RebalanceBroken::ShortCashLeg { leg: sym("SOL") })
    );
    assert_eq!(
        with(|b| b.legs[1].account = sym("bybit")),
        Err(RebalanceBroken::TwoAccounts { leg: sym("ETH") })
    );
    assert_eq!(
        with(|b| b.legs[0].position = f64::INFINITY),
        Err(RebalanceBroken::PositionNotFinite { leg: sym("BTC") })
    );
    assert_eq!(with(|b| b.equity = 0.0), Err(RebalanceBroken::NoEquity));
    assert_eq!(with(|b| b.equity = f64::NAN), Err(RebalanceBroken::NoEquity));
    assert_eq!(with(|b| b.buffer = 1.0), Err(RebalanceBroken::BrokenBook { field: "buffer" }));
    assert_eq!(
        with(|b| b.commission_rate = -0.001),
        Err(RebalanceBroken::BrokenBook { field: "commission_rate" })
    );
    assert_eq!(
        with(|b| b.legs[0].margin_rate = f64::NAN),
        Err(RebalanceBroken::BrokenBook { field: "margin_rate" })
    );
    // a short weight is a margin leg's to have
    assert!(with(|b| b.legs[2] = perp("SOL", -0.2, 0.0, 200.0, 0.01)).is_ok());
    // the fit refuses a book it cannot size from either
    assert_eq!(fit(&RebalanceBook { equity: -1.0, ..good }, &[]), Err(RebalanceBroken::NoEquity));
}

/// **The free cash is the equity less every holding's claim, whatever order the engine lists them in**: a `Cash`
/// symbol claims its whole notional, a margin symbol its margin on its position and its committed orders, a flat
/// symbol with nothing committed claims nothing, and two orders of one list give the same bits.
#[test]
fn the_free_cash_is_the_equity_less_the_holdings_in_one_order() {
    let holding =
        |name: &str, position: f64, committed: f64, price: f64, rate: f64| RebalanceHolding {
            symbol: sym(name),
            value: ContractValue::linear(1.0),
            price,
            position,
            committed,
            rate,
        };
    let book = [
        holding("SOL", 0.0, 0.0, 200.0, 1.0),
        holding("ETH", 1.0, 0.0, 4_000.0, 1.0),
        holding("BTC", 0.0667, 0.0, 60_000.0, 1.0),
        holding("PERP", -2.0, 1.0, 100.0, 0.1),
    ];
    let mut forward = book;
    let mut backward = book;
    backward.reverse();
    let free = rebalance_free_cash(10_000.0, &mut forward);
    assert_eq!(free.to_bits(), rebalance_free_cash(10_000.0, &mut backward).to_bits());
    let want = 10_000.0 - (0.0667 * 60_000.0 + 4_000.0 + 3.0 * 100.0 * 0.1);
    assert!((free - want).abs() < 1e-9, "{free} against {want}");
    assert_eq!(rebalance_free_cash(500.0, &mut []), 500.0, "no holding: the equity whole");
}

/// A leg that sends nothing ([`RebalanceLegDenied`]), at edge values (an empty and a non-ASCII name and leg, braces),
/// renders back to its words from its id and params alone, and its words are the bytes `leg_refusal`'s `format!`
/// wrote before it was typed. Every id is built here.
#[test]
fn every_leg_refusal_renders_back_to_its_words() {
    let mut built = HashSet::new();
    for denial in [
        RefusalOrderDenial::Halted,
        RefusalOrderDenial::InputHold,
        RefusalOrderDenial::UndeclaredSymbol,
    ] {
        for name in ["", "rebalance r1", "ребаланс {x}"] {
            for leg in ["", "BTCUSDT", "ЭФИР-{1}"].map(sym) {
                let refusal =
                    RebalanceLegDenied::SendsNothing { denial, name: name.to_string(), leg };
                assert_eq!(refusal.to_string(), format!("{denial}: {name} sends nothing on {leg}"));
                assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal:?}");
                built.insert(refusal.id());
            }
        }
    }
    assert_eq!(built.len(), RebalanceLegDeniedId::ALL.len(), "every id is built here");
}
