//! ctrader and ig: user names read before any lookup, a symbol refusal's id, and an ig epic's contract value.

use super::*;

/// **ctrader takes a user name and nothing else** (decision 0290: the broker's own name is the kept row's wire, its
/// bridge's alone): what is not a symbol (it would reach a log line and a protobuf field) is refused by its shape,
/// and what no kept row names by the list, both BEFORE any lookup.
#[test]
fn ctrader_refuses_what_is_not_a_user_name_before_any_lookup() {
    let facts = Table::eth();
    let too_long = "A".repeat(33);
    let bad_names = [
        ("", "is not a symbol"),
        ("  ", "is not a symbol"),
        ("EUR USD", "is not a symbol"),
        ("A\"}", "is not a symbol"),
        ("EUR\nUSD", "is not a symbol"),
        ("EUR/USD", "carries no row"),
        ("EUR-USD", "carries no row"),
        ("EURUSD.x", "carries no row"),
        (too_long.as_str(), "carries no row"),
    ];
    for (bad, word) in bad_names {
        let why = refused(plan_submit_symbol(
            &submit("ctrader", bad, None),
            &[engine("ctrader", "EURUSD")],
            Some(&facts),
            true,
        ));
        assert!(why.contains(word), "{bad:?}: {why}");
        assert!(why.contains("REFUSED"), "{bad:?}: {why}");
    }
    assert!(facts.asked().is_empty(), "a refused spelling never looks anything up");
}

/// **ig takes a user name and nothing else** (decision 0290: the epic is the kept row's wire, its bridge's alone):
/// what could not stand in a URL path is refused by its shape, and a name no kept row carries (an epic of any number of
/// segments, IG-2's five-segment shape being the bridge's, a pair with a slash) by the list, both BEFORE any lookup.
#[test]
fn ig_refuses_what_is_not_a_user_name_before_any_lookup() {
    let facts = Table::eth();
    let long = format!("CS.D.{}.IP", "X".repeat(64));
    for (bad, word) in [
        ("", "is not a symbol"),
        ("  ", "is not a symbol"),
        ("CS.D.EUR USD.IP", "is not a symbol"),
        ("CS.D.EURUSD.MINI.IP?x=1", "is not a symbol"),
        ("CS.D.EUR\"}.IP", "is not a symbol"),
        (long.as_str(), "is not a symbol"),
        ("CS.D.EURUSD.MINI.IP", "carries no row"),
        ("CS.D.EURUSD", "carries no row"),
        ("CS.D.EURUSD.MINI", "carries no row"),
        ("CS.D.EURUSD.MINI.IP.X", "carries no row"),
        ("EUR/USD", "carries no row"),
        ("CS.D", "carries no row"),
        ("CS..EURUSD.IP", "carries no row"),
        (".D.EURUSD.IP", "carries no row"),
        ("CS.D.EURUSD.", "carries no row"),
        ("CS.D.EURUSD/../x", "carries no row"),
    ] {
        let why = refused(plan_submit_symbol(
            &submit("ig", bad, None),
            &[engine("ig", "EURUSD")],
            Some(&facts),
            true,
        ));
        assert!(why.contains(word), "{bad:?}: {why}");
        assert!(why.contains("REFUSED"), "{bad:?}: {why}");
    }
    assert!(facts.asked().is_empty(), "a refused spelling never looks anything up");
}

/// **A user name is one name in any case** (decision 0290): `gbpusd` is the kept row's `GBPUSD`, which the door asks
/// the facts for (the broker's own name is the row's wire), and a name no kept row carries (the broker's `Wheat_H6`)
/// is refused by the list before any lookup. The mounted symbol itself, as the engine spells it, passes untouched.
#[test]
fn ctrader_reads_a_user_name_in_any_case_and_leaves_the_refusal_to_the_list() {
    let facts = Table::eth();
    let (symbol, _) = placed(plan_submit_symbol(
        &submit("ctrader", "gbpusd", None),
        &[engine("ctrader", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "GBPUSD");
    assert_eq!(facts.asked(), ["ctrader/GBPUSD"], "asked as the row's user name");
    let why = refused(plan_submit_symbol(
        &submit("ctrader", "Wheat_H6", None),
        &[engine("ctrader", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert!(why.contains("carries no row") && why.contains("REFUSED"), "{why}");
    assert_eq!(facts.asked().len(), 1, "a name no row carries is never looked up");
    assert_eq!(
        plan_submit_symbol(
            &submit("ctrader", "EURUSD", None),
            &[engine("ctrader", "EURUSD")],
            Some(&facts),
            true
        ),
        SymbolPlan::Pass
    );
}

/// A `paper` ctrader account is one simulated book and keeps its one symbol, like every `Admits` venue.
#[test]
fn a_paper_ctrader_account_keeps_its_one_symbol() {
    let paper = vike_execution::VenueBlock {
        tier: Some(AccountTier::Paper),
        ..engine("ctrader", "EURUSD")
    };
    let why = refused(plan_submit_symbol(
        &submit("ctrader", "GBPUSD", None),
        &[paper],
        Some(&Table::eth()),
        true,
    ));
    assert!(why.contains("a paper account trades only the symbol it was started on"), "{why}");
}

/// **A symbol refusal travels under its id** (`crate::refusals::RefusalTradehubSymbol`): the plan's frame carries
/// `tradehub.symbol.paper_one_book` and the words the door always said, and a person reads `error [<id>]: <text>`.
#[test]
fn a_symbol_refusal_carries_its_id_and_renders_it() {
    use crate::refusals::RefusalTradehubSymbol;
    let paper = vike_execution::VenueBlock {
        tier: Some(AccountTier::Paper),
        ..engine("ctrader", "EURUSD")
    };
    let SymbolPlan::Refuse(frame) =
        plan_submit_symbol(&submit("ctrader", "GBPUSD", None), &[paper], Some(&Table::eth()), true)
    else {
        panic!("a paper account keeps its one symbol")
    };
    assert_eq!(frame.id, "tradehub.symbol.paper_one_book");
    let refusal = RefusalTradehubSymbol::PaperOneBook {
        engine: "this node's `ctrader` engine trades `EURUSD` only, not `GBPUSD`".into(),
    };
    assert_eq!(frame, vike_hub_protocol::refusal::HubRefusal::from(refusal.clone()));
    assert_eq!(
        refusal.rendered(),
        "error [tradehub.symbol.paper_one_book]: submit: this node's `ctrader` engine trades `EURUSD` only, not \
         `GBPUSD`: a paper account trades only the symbol it was started on. The order was REFUSED"
    );
}

/// **One instrument is one symbol in an engine** (decision 0290: one user name in any case): the engine's own pair
/// or a declared leg typed in another case is that symbol, placed on the engine's spelling with no lookup and no
/// second admission.
#[test]
fn ig_places_another_case_of_a_symbol_the_engine_trades_on_the_engines_spelling() {
    let facts = Table::eth();
    let leg = vike_execution::VenueBlock {
        extra_symbols: vec!["GBPUSD".into()].into(),
        ..engine("ig", "EURUSD")
    };
    for (block, typed, own) in
        [(engine("ig", "EURUSD"), "eurusd", "EURUSD"), (leg, " GbpUsd ", "GBPUSD")]
    {
        assert_eq!(
            plan_submit_symbol(&submit("ig", typed, None), &[block], Some(&facts), true),
            SymbolPlan::Place { symbol: own.into(), admit: None, wait: None },
            "{typed}"
        );
    }
    assert!(facts.asked().is_empty(), "no lookup, no slot spent");
}

/// **ig's admission carries the epic's CONTRACT VALUE**, which the mounted epic's start does not (the
/// plan's "no grid and no contract value even for the mounted epic"): the facts' linear 10,000 rides the
/// admission, so the engine and the policy ceiling size an order on the epic as contracts x units.
#[test]
fn ig_admission_carries_the_epics_contract_value() {
    let facts = Table::eth();
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("ig", "gbpusd", None),
        &[engine("ig", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "GBPUSD");
    let admit = admit.expect("admitted first");
    assert_eq!(admit.contract_value, Some(vike_model::ContractValue::linear(10_000.0)));
    assert_eq!((admit.grid.tick_size, admit.grid.lot_size), (Some(0.0001), Some(0.1)));
    // Kept but unlisted by the facts (a refused class, an epic the account cannot trade): refused in the facts'
    // words, no slot spent.
    let why = refused(plan_submit_symbol(
        &submit("ig", "EURJPY", None),
        &[engine("ig", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert!(why.contains("cannot admit `EURJPY`") && why.contains("no instrument"), "{why}");
}

/// **The admission door values a floor with the gate's function at the venue's unit** (decision 0170, item 8):
/// one ig GBPUSD mini contract at 1 is worth 10,000, not 1, so a floor of 5 does not refuse it; one dollar of the
/// inverse ETH perpetual at 3,000 is worth 1, not 3,000, so the same floor refuses it before a slot is spent. The
/// door read `qty · price` for both.
#[test]
fn the_admission_floor_values_the_order_at_the_venues_unit() {
    let facts = Table { min_notional: Some(5.0), ..Table::eth() };
    let (symbol, _) = placed(plan_submit_symbol(
        &submit("ig", "GBPUSD", None),
        &[engine("ig", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "GBPUSD");
    let CommandWire::Submit(mut req) = submit("deribit", "ETHUSD.P", None) else { unreachable!() };
    req.price = Some(3_000.0);
    let why = refused(plan_submit_symbol(
        &CommandWire::Submit(req),
        &[deribit_engine("ETHUSD_260327", true)],
        Some(&facts),
        true,
    ));
    assert!(why.contains("the order's value 1 is below the symbol's minimum notional 5"), "{why}");
}

/// **ig, end to end**: an epic the account was not started on is admitted, reaches the venue client as its
/// user name snapped on ITS grid (the pip, the minimum deal size: not the mounted 0.1 / 0.001), its
/// fill folds into its own position, the engine holds its contract value, and the engine now FAILS CLOSED
/// for ig (an order on an epic it was never told is denied, where it used to be signed on the mounted grid).
#[test]
fn ig_places_a_foreign_epic_on_its_own_grid_and_folds_into_its_own_position() {
    let facts = Table::eth().with_price(Price::At(1.2345));
    let mut node = Node::start("ig", "EURUSD", AccountTier::Demo);
    // 0.12346 contracts @ 1.234567: off both grids, so the snap is visible (the table's price is the mark).
    let acked = node
        .send(limit("e2e-ig", "ig", "gbpusd", 0.12346, 1.234_567), Some(&facts))
        .unwrap_or_else(|e| panic!("ig: the order must be accepted, got: {e}"));
    assert_eq!(acked, "e2e-ig");

    let seen = node.venue_saw("e2e-ig");
    assert_eq!(seen.symbol, "GBPUSD", "signed on the user name");
    // the pip grid, a buy going down (the owner's F1)
    assert!((seen.price.unwrap() - 1.2345).abs() < 1e-9, "the pip grid: {seen:?}");
    assert!((seen.qty - 0.1).abs() < 1e-9, "the minimum deal size is the step: {seen:?}");

    let cell = node.core.snapshot_cell();
    wait_until("the foreign position", || {
        cell.load().positions.iter().any(|p| p.symbol == "GBPUSD")
    });
    let snap = cell.load_full();
    let block = &snap.portfolio.venues[0];
    assert!(block.trades("GBPUSD"), "published as tradable");
    assert!(block.admits_symbols, "advertised: the desktop may send a symbol");
    assert_eq!(
        block.contract_value_of("GBPUSD"),
        vike_model::ContractValue::linear(10_000.0),
        "the engine sizes the epic as contracts x units"
    );
    let sizes: Vec<(&str, bool)> =
        snap.positions.iter().map(|p| (p.symbol.as_str(), p.size > 0.0)).collect();
    assert_eq!(sizes, vec![("GBPUSD", true)], "the fill is the new epic's");

    // Fail closed: the mount hands ig's engine the deny flag (`admitting_venues`), and an order the door
    // did not admit (no facts source) never reaches the venue client.
    assert!(crate::server::symbol_admission::admitting_venues().iter().any(|v| v == "ig"));
    let denied = node.send(limit("never", "ig", "AUDUSD", 1.0, 0.7), None);
    assert!(denied.is_err(), "no facts source, no admission: {denied:?}");
    assert!(node.submitted.lock().unwrap().iter().all(|o| o.order_client_id != key("never")));
    node.core.shutdown_and_join();
}
