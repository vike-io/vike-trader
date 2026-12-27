//! dukascopy: a pair in the engine's money on its own grid, its spellings, and the sidecar's floor.

use super::*;

/// A dukascopy order of the sidecar's smallest size (1000 units), priced, so the grid check passes.
fn dukascopy_order(symbol: &str) -> CommandWire {
    let CommandWire::Submit(mut req) = submit("dukascopy", symbol, None) else { unreachable!() };
    req.qty = 1000.0;
    CommandWire::Submit(req)
}

/// **dukascopy takes a currency or metal pair by its user name, in any case, in the engine's own
/// money** (an engine mounted on a pair or on a metal): the admission carries the table's grid for THAT pair, one
/// lookup, on its user name.
#[test]
fn dukascopy_admits_a_pair_in_the_engines_money_on_its_own_grid() {
    for (mounted, typed, canonical, tick) in [
        ("EURUSD", "gbpusd", "GBPUSD", 0.00001),
        ("EURUSD", " xauusd ", "XAUUSD", 0.001),
        ("XAUUSD", "GBPUSD", "GBPUSD", 0.00001),
    ] {
        let facts = Table::eth();
        let (symbol, admit) = placed(plan_submit_symbol(
            &dukascopy_order(typed),
            &[engine("dukascopy", mounted)],
            Some(&facts),
            true,
        ));
        assert_eq!(symbol, canonical, "{typed}");
        let admit = admit.expect("admitted first");
        assert_eq!((admit.grid.tick_size, admit.grid.lot_size), (Some(tick), Some(1000.0)));
        assert_eq!(admit.contract_value, None, "linear: a unit of quantity is a unit of the base");
        assert_eq!(facts.asked(), vec![format!("dukascopy/{canonical}")], "asked once, bare");
    }
}

/// A name with a character no symbol has is refused BY NAME before any lookup (it reaches the sidecar's JSON
/// line), and so is a name no kept row carries (the SDK's own `EUR/USD` or `COPPER.CMD/USD`); a kept instrument that
/// is not a pair (the share CFD `AAPL.CFD`) is passed to the gatewayhub's table by its user name, which refuses a CFD
/// and an unknown name in its own words.
#[test]
fn dukascopy_refuses_what_is_not_an_instrument_name_and_leaves_the_rest_to_the_table() {
    let facts = Table::eth();
    let roster = [engine("dukascopy", "EURUSD")];
    let long = "A".repeat(33);
    for (bad, word) in [
        ("", "is not a symbol"),
        ("  ", "is not a symbol"),
        ("EUR USD", "is not a symbol"),
        ("EURUSD&x=1", "is not a symbol"),
        ("EUR\"USD", "is not a symbol"),
        ("EUR_USD", "carries no row"),
        ("EUR/USD", "carries no row"),
        ("copper.cmd/usd", "carries no row"),
        (long.as_str(), "carries no row"),
    ] {
        let why = refused(plan_submit_symbol(&dukascopy_order(bad), &roster, Some(&facts), true));
        assert!(why.contains(word), "{bad:?}: {why}");
        assert!(why.contains("REFUSED"), "{bad:?}: {why}");
    }
    assert!(facts.asked().is_empty(), "a refused spelling never looks anything up");
    let why =
        refused(plan_submit_symbol(&dukascopy_order("aapl.cfd"), &roster, Some(&facts), true));
    assert!(why.contains("cannot admit `AAPL.CFD`"), "{why}");
    assert_eq!(facts.asked(), ["dukascopy/AAPL.CFD"], "the table is asked, by the user name");
}

/// **The ledger is one currency** for an account that does not convert: a pair is admitted only into an engine
/// whose own pair is quoted in the same money, and an engine whose symbol is not a pair is admitted nothing.
/// (An account that converts a quote currency, decision 0183, is `dukascopy_money_door.rs`'s: this fence is
/// what it relaxes, only for a `demo` account with an account-wide ceiling armed, and only with the facts'
/// currency and rate; the table here is `uncapped`, which is the other half of that rule.)
#[test]
fn dukascopy_admits_a_pair_only_in_the_engines_own_money() {
    let facts = Table::eth().uncapped();
    for (mounted, typed, cause) in [
        ("EURGBP", "gbpusd", "counts its money in GBP"),
        ("EURUSD", "eurgbp", "quoted in GBP"),
        ("AAPLUSUSD", "gbpusd", "an unknown currency"),
    ] {
        let why = refused(plan_submit_symbol(
            &dukascopy_order(typed),
            &[engine("dukascopy", mounted)],
            Some(&facts),
            true,
        ));
        assert!(why.contains("nothing converts") && why.contains(cause), "{mounted}: {why}");
    }
    assert!(facts.asked().is_empty(), "refused before any lookup, no slot spent");
}

/// **The engine's own pair in another case stays the engine's own, on every tier** (decision 0290: one user name
/// in any case), so the order is placed on the engine's spelling with no lookup and no second symbol, paper
/// included. An admitted leg is the same.
#[test]
fn dukascopy_own_pair_in_another_spelling_is_the_engines_own_on_every_tier() {
    let facts = Table::eth();
    for tier in [AccountTier::Paper, AccountTier::Demo, AccountTier::Live] {
        for (mounted, typed, want) in
            [("EURUSD", "eurusd", "EURUSD"), ("EURUSD", " EurUsd ", "EURUSD")]
        {
            let block =
                vike_execution::VenueBlock { tier: Some(tier), ..engine("dukascopy", mounted) };
            assert_eq!(
                plan_submit_symbol(&dukascopy_order(typed), &[block], Some(&facts), true),
                SymbolPlan::Place { symbol: want.into(), admit: None, wait: None },
                "{tier:?}: {mounted} <- {typed}"
            );
        }
    }
    let leg = vike_execution::VenueBlock {
        extra_symbols: vec!["GBPUSD".into()].into(),
        ..engine("dukascopy", "EURUSD")
    };
    assert_eq!(
        plan_submit_symbol(&dukascopy_order("gbpusd"), &[leg], Some(&facts), true),
        SymbolPlan::Place { symbol: "GBPUSD".into(), admit: None, wait: None },
        "an admitted leg is placed as the engine spells it"
    );
    assert!(facts.asked().is_empty());
}

/// **A pair is its user name on both pair venues** (decision 0290): the venue's slashed name is its bridge's wire, so
/// `EUR/USD` names no row at the door, and an admitted leg typed in another case is that leg, no second symbol.
#[test]
fn a_pair_is_its_user_name_and_its_slashed_wire_name_names_no_row() {
    let rows = crate::testutil::door_rows();
    for venue in ["dukascopy", "fxcm"] {
        assert_eq!(door_user_symbol(venue, " eurusd ", &rows).as_deref(), Ok("EURUSD"), "{venue}");
        let why = door_user_symbol(venue, "EUR/USD", &rows).expect_err("the wire name");
        assert!(why.contains("carries no row"), "{venue}: {why}");
    }
    let facts = Table::eth();
    let leg = vike_execution::VenueBlock {
        extra_symbols: vec!["GBPUSD".into()].into(),
        ..engine("fxcm", "EURUSD")
    };
    let CommandWire::Submit(mut req) = submit("fxcm", "gbpusd", None) else { unreachable!() };
    req.qty = 1000.0;
    assert_eq!(
        plan_submit_symbol(&CommandWire::Submit(req), &[leg], Some(&facts), true),
        SymbolPlan::Place { symbol: "GBPUSD".into(), admit: None, wait: None },
        "an admitted leg typed in another case is that leg, no second symbol"
    );
    assert!(facts.asked().is_empty());
}

/// **Without a price nothing opens**: while the door has no dukascopy price (the datahub advertises no dukascopy
/// lane, no armed `demo` sidecar holds the ticks, or its jar predates the tick stream; the tradehub otherwise
/// prices a new pair from the sidecar's ticks), an opening order on a new pair is refused naming the feed with
/// the slot unspent, a reduce-only order for holding nothing, and a paper engine is one book.
#[test]
fn dukascopy_without_a_price_feed_opens_nothing_and_a_paper_account_admits_nothing() {
    let mut facts = Table::eth();
    facts.price = Price::Failing;
    let roster = [engine("dukascopy", "EURUSD")];
    let why = refused(plan_submit_symbol(&dukascopy_order("gbpusd"), &roster, Some(&facts), true));
    assert!(why.contains("no price feed for `GBPUSD`"), "{why}");
    let CommandWire::Submit(mut close) = dukascopy_order("gbpusd") else { unreachable!() };
    close.reduce_only = true;
    let why = refused(plan_submit_symbol(&CommandWire::Submit(close), &roster, Some(&facts), true));
    assert!(why.contains("reduce-only"), "{why}");
    let paper = vike_execution::VenueBlock {
        tier: Some(AccountTier::Paper),
        ..engine("dukascopy", "EURUSD")
    };
    let why = refused(plan_submit_symbol(&dukascopy_order("gbpusd"), &[paper], Some(&facts), true));
    assert!(why.contains("paper account trades only the symbol it was started on"), "{why}");
}

/// A quantity that rounds to nothing on the sidecar's 1000-unit lot is refused from the facts' grid with no slot spent
/// (999 goes out as 1000, as the gate rounds it).
#[test]
fn dukascopy_refuses_a_quantity_under_the_sidecars_floor_before_a_slot_is_spent() {
    let facts = Table::eth();
    let CommandWire::Submit(mut small) = dukascopy_order("gbpusd") else { unreachable!() };
    small.qty = 400.0;
    let why = refused(plan_submit_symbol(
        &CommandWire::Submit(small),
        &[engine("dukascopy", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert!(why.contains("below one lot (1000)") && why.contains("no symbol slot"), "{why}");
}
