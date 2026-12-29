//! A deposit needs no hand: `CoreThread::adopt_a_pure_balance_increase` (decision 0179).

use super::*;
use vike_order_sessions::OrderSessions;

// -------------------------------------------------------------------------------------------
// A DEPOSIT NEEDS NO HAND - `CoreThread::adopt_a_pure_balance_increase` (decision record 0179,
// Option B; owner ruling 2026-10-31). Under `quarantine` the pass itself folds a venue cash figure
// ABOVE the expected local one beyond tolerance, once, when nothing else is held for the account,
// the account's book is FLAT (no open position, no live order) and the PREVIOUS pass held the very
// same figure (the amendment of 2026-10-31); a decrease and every other policy are held as they
// always were.
// -------------------------------------------------------------------------------------------

/// A funding payment on `VENUE`/`SYMBOL`: `Account::apply_funding` is a bare `balance += amount`,
/// folded from a 60 s poller on bybit, okx and hyperliquid, so it can land AFTER the pass whose
/// cash already carried it.
fn funding(amount: f64) -> vike_model::events::Event {
    vike_model::events::Event::Funding(vike_model::events::FundingEvent {
        venue: VENUE,
        symbol: SYMBOL.into(),
        position_side: vike_model::events::PositionSide::Both,
        funding_rate: 0.0001,
        amount,
        mark_price: None,
        timestamp: 1,
        route_key: None,
        currency: None,
    })
}

/// THE RULING: a deposit beyond the tolerance is adopted by the pass, no confirm, announced ONCE at
/// WARN and once in the ring (the ABSORBED wording a folding policy writes, with the amount). The
/// first pass that sees it holds nothing (one pass is no proof), the second only HOLDS it (a `BalanceDrift`
/// row, the debounce's memory); the next pass, on the same figure and a flat book, adopts it and the row
/// goes with it.
#[traced_test]
#[test]
fn a_deposit_beyond_tolerance_is_adopted_by_the_second_pass_that_sees_it_once() {
    let mut c = synced_core("quarantine");
    // +251, band about 1.03. Its first sighting holds nothing (two passes in a row: decision 0043 as amended 2026-11-21).
    tick(&mut c, 1_000 + PASS_MS / 2, balance_pass("quarantine", 10_250.0));
    assert!(c.cold.reconcile_alerts.is_empty(), "one pass is no proof: {:?}", held_kinds(&c));
    tick(&mut c, 1_000 + PASS_MS, balance_pass("quarantine", 10_250.0));
    assert_eq!(c.engine(0).account.balance, 9_999.0, "seen once: held, not adopted");
    assert_eq!(held_kinds(&c), vec![ReconcileDivergenceKind::BalanceDrift]);
    assert!(absorbed_notes(&c).is_empty());

    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("quarantine", 10_250.0)); // the same figure again
    assert_eq!(
        c.engine(0).account.balance,
        10_250.0,
        "seen twice: the pass adopted it; no confirm"
    );
    assert!(
        c.cold.reconcile_alerts.is_empty(),
        "nothing is left for an operator: {:?}",
        held_kinds(&c)
    );

    tick(&mut c, 1_000 + 3 * PASS_MS, balance_pass("quarantine", 10_250.0)); // the venue agrees now
    assert_eq!(c.engine(0).account.balance, 10_250.0);
    assert!(c.cold.reconcile_alerts.is_empty());

    let notes = absorbed_notes(&c);
    assert_eq!(notes.len(), 1, "announced ONCE in the ring: {notes:?}");
    let deposit =
        crate::runtime::test_support::word_id(NoteCoreReconId::BalanceAbsorbedDeposit.word());
    assert_eq!(notes[0].id, deposit, "the reason is in the note: {notes:?}");
    let figures = ["unexplained", "venue_balance", "expected"].map(|name| figure(&notes[0], name));
    assert_eq!(figures, [Some(251.0), Some(10_250.0), Some(9_999.0)], "the amount: {notes:?}");
    assert_eq!(reconcile_notes(&c), 1, "the one raise of the first sighting, and no other");
    logs_assert(|lines: &[&str]| {
        let warned = count_at(lines, "WARN", ABSORBED_LINE);
        match (count(lines, ABSORBED_LINE), warned, count(lines, HELD_LINE)) {
            (1, 1, 1) => Ok(()),
            got => Err(format!(
                "wanted one ABSORBED line at WARN and the first sighting's one HELD line; got \
                 (lines, warns, held) = {got:?}"
            )),
        }
    });
}

/// THE DEBOUNCE: a figure that MOVES between two passes is never adopted. The second pass holds the
/// new figure (the row is refreshed), and only the pass after it, on that same figure, adopts.
#[test]
fn a_figure_that_moves_between_two_passes_is_not_adopted() {
    let mut c = synced_core("quarantine");
    tick(&mut c, 1_000 + PASS_MS, balance_pass("quarantine", 10_250.0));
    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("quarantine", 10_300.0)); // moved by 50
    assert_eq!(c.engine(0).account.balance, 9_999.0, "a moving figure is not a deposit");
    assert_eq!(held_kinds(&c), vec![ReconcileDivergenceKind::BalanceDrift]);
    assert!(absorbed_notes(&c).is_empty());

    tick(&mut c, 1_000 + 3 * PASS_MS, balance_pass("quarantine", 10_300.0)); // settled
    assert_eq!(
        c.engine(0).account.balance,
        10_300.0,
        "the settled figure is adopted, not the first"
    );
    assert!(c.cold.reconcile_alerts.is_empty());
}

/// A pass that reported NO balance between two sightings is not the "previous pass" that saw the
/// figure: the row it left standing is older than the latest pass, so the count starts again.
#[test]
fn a_pass_without_a_balance_between_two_sightings_restarts_the_count() {
    let mut c = synced_core("quarantine");
    tick(&mut c, 1_000 + PASS_MS, balance_pass("quarantine", 10_250.0)); // seen once
    let silent = ReconcileReports { balance: None, ..balance_pass("quarantine", 0.0) };
    tick(&mut c, 1_000 + 2 * PASS_MS, silent); // the venue answered no balance
    tick(&mut c, 1_000 + 3 * PASS_MS, balance_pass("quarantine", 10_250.0));
    assert_eq!(c.engine(0).account.balance, 9_999.0, "the previous pass saw nothing: held");
    assert_eq!(held_kinds(&c), vec![ReconcileDivergenceKind::BalanceDrift]);

    tick(&mut c, 1_000 + 4 * PASS_MS, balance_pass("quarantine", 10_250.0));
    assert_eq!(c.engine(0).account.balance, 10_250.0, "two consecutive sightings adopt");
}

/// THE LATE FUNDING PAYMENT (review finding 1): the venue credited +14 before this pass fetched its
/// wallet, and the funding poller folds the same +14 into the book a moment after. Adopting the
/// first sighting books it twice (10_027) and leaves a false opposite-sign drift; holding it one
/// pass lets the payment land, after which the venue and the book agree and nothing was adopted.
#[test]
fn a_late_funding_payment_is_not_booked_twice() {
    let mut c = synced_core("quarantine");
    tick(&mut c, 1_000 + PASS_MS, balance_pass("quarantine", 10_013.0)); // +14, the wallet has it
    assert_eq!(c.engine(0).account.balance, 9_999.0, "seen once: held");
    c.publish_to(0, funding(14.0)); // the poller's event arrives
    assert_eq!(
        c.engine(0).account.balance,
        10_013.0,
        "PREMISE: the book booked the payment itself"
    );

    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("quarantine", 10_013.0));
    assert_eq!(c.engine(0).account.balance, 10_013.0, "booked once, not adopted on top");
    assert!(c.cold.reconcile_alerts.is_empty(), "no drift of either sign: {:?}", held_kinds(&c));
    assert!(absorbed_notes(&c).is_empty(), "nothing was adopted");
}

/// Inside the tolerance nothing is raised, so nothing is adopted: the pass rolls the local figure
/// forward and leaves the venue's number alone (`diff_balance`'s three verdicts).
#[traced_test]
#[test]
fn a_move_inside_the_tolerance_is_neither_adopted_nor_held() {
    let mut c = synced_core("quarantine");
    tick(&mut c, 1_000 + PASS_MS, balance_pass("quarantine", 9_999.5)); // +0.5 against a band of 1.0
    assert_eq!(c.engine(0).account.balance, 9_999.0, "not adopted: the tolerance is not widened");
    assert!(c.cold.reconcile_alerts.is_empty());
    assert!(absorbed_notes(&c).is_empty());
    logs_assert(|lines: &[&str]| match count(lines, ABSORBED_LINE) {
        0 => Ok(()),
        n => Err(format!("an in-tolerance move must not be announced; got {n} ABSORBED lines")),
    });

    // ...and just past the band the very same kind of deposit IS adopted (held on its second sighting
    // in a row, adopted on the third): the band is the only gate on the SIZE.
    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("quarantine", 10_000.5)); // +1.5, band 1.00005
    tick(&mut c, 1_000 + 3 * PASS_MS, balance_pass("quarantine", 10_000.5));
    tick(&mut c, 1_000 + 4 * PASS_MS, balance_pass("quarantine", 10_000.5));
    assert_eq!(c.engine(0).account.balance, 10_000.5);
}

/// A DECREASE (a withdrawal, a liquidation) is exactly the surprise decision 0043 holds: it stays a
/// held row, announced as ever, and only the operator's confirm adopts it.
#[traced_test]
#[test]
fn a_decrease_beyond_tolerance_stays_held_for_the_operator() {
    let mut c = synced_core("quarantine");
    tick_held(&mut c, 1_000 + PASS_MS, balance_pass("quarantine", 9_000.0)); // -999
    assert_eq!(c.engine(0).account.balance, 9_999.0, "not adopted");
    assert_eq!(held_kinds(&c), vec![ReconcileDivergenceKind::BalanceDrift]);
    assert_eq!(c.cold.reconcile_alerts.first().expect("held").1.proposed_events.len(), 1);
    assert!(absorbed_notes(&c).is_empty());
    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("quarantine", 9_000.0));
    assert_eq!(c.cold.reconcile_alerts.len(), 1, "one row across passes");
    assert_eq!(c.engine(0).account.balance, 9_999.0, "still not adopted");
    logs_assert(|lines: &[&str]| {
        let held_drift = lines
            .iter()
            .filter(|l| l.contains(HELD_LINE) && l.contains("kind=BalanceDrift"))
            .count();
        match (count(lines, ABSORBED_LINE), held_drift) {
            (0, 1) => Ok(()),
            got => Err(format!("wanted no ABSORBED and one HELD BalanceDrift; got {got:?}")),
        }
    });

    let (&id, _) = c.cold.reconcile_alerts.first().expect("held");
    c.confirm_reconcile(id);
    assert_eq!(c.engine(0).account.balance, 9_000.0, "the operator's confirm adopts it");
}

/// `hybrid` and `external-quarantine` behave as they did: a deposit is held for the operator, on the
/// first sighting and on every one after it.
#[test]
fn hybrid_and_external_quarantine_still_hold_a_deposit() {
    for word in ["hybrid", "external-quarantine"] {
        let mut c = synced_core(word);
        tick(&mut c, 1_000 + PASS_MS, balance_pass(word, 10_250.0));
        tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass(word, 10_250.0));
        assert_eq!(c.engine(0).account.balance, 9_999.0, "{word}: not adopted");
        assert_eq!(held_kinds(&c), vec![ReconcileDivergenceKind::BalanceDrift], "{word}");
        assert!(absorbed_notes(&c).is_empty(), "{word}");
    }
}

/// THE DOUBLE COUNT: the venue closed a position EXTERNALLY at a profit. Its cash rose by the profit
/// while the book still holds the phantom, so adopting the cash would count the profit twice once
/// the phantom is dropped. The pass holds the deposit beside the `PositionDrift` pass after pass,
/// and adopts it on the first pass where no position divergence stands.
#[test]
fn an_external_close_with_a_profit_is_not_adopted_while_the_phantom_position_stands() {
    let mut c = synced_core("quarantine");
    // The book comes to hold 0.5 BTC @ 100 (the venue reported it, the operator confirmed it).
    tick_held(&mut c, 2_000, cash_pass("quarantine", 9_999.0, vec![position(SYMBOL, 0.5, 2_000)]));
    let open =
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).expect("PREMISE: held");
    c.confirm_reconcile(open);
    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "PREMISE: the book holds it");
    let before = c.engine(0).account.balance;

    // The venue closed it with a profit: cash +251, a FLAT row at the entry price.
    let deposit = before + 251.0;
    let flat = |ts: i64| vike_model::PositionStatusReport {
        average_price: 100.0,
        ..position(SYMBOL, 0.0, ts)
    };
    tick(&mut c, 3_000, cash_pass("quarantine", deposit, vec![flat(3_000)]));
    tick(&mut c, 4_000, cash_pass("quarantine", deposit, vec![flat(4_000)]));
    assert_eq!(c.engine(0).account.balance, before, "NOT adopted while the phantom stands");
    assert_eq!(
        held_kinds(&c),
        vec![ReconcileDivergenceKind::PositionDrift, ReconcileDivergenceKind::BalanceDrift],
        "both stay held for the operator"
    );
    assert!(absorbed_notes(&c).is_empty());

    // The operator drops the phantom; the next pass has no position divergence and adopts the cash.
    c.confirm_reconcile(held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("held"));
    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "PREMISE: the phantom is gone");
    tick(&mut c, 5_000, cash_pass("quarantine", deposit, vec![flat(5_000)]));
    assert_eq!(c.engine(0).account.balance, deposit, "adopted on the first clean pass");
    assert!(c.cold.reconcile_alerts.is_empty(), "the stale BalanceDrift row went with it");
    assert_eq!(absorbed_notes(&c).len(), 1);
}

/// A held `MissingFill` could carry the same money (an unbooked fill owes the book its realized PnL),
/// and it is NEVER cleared by absence: the deposit stays held on later passes that no longer report
/// the fill, until the operator confirms the fill. Then the next pass adopts.
#[test]
fn a_held_missing_fill_blocks_the_adoption_until_it_is_confirmed() {
    let mut c = synced_core("quarantine");
    let fill = vike_model::FillReport {
        venue: VENUE,
        symbol: SYMBOL.into(),
        trade_id: "t1".into(),
        venue_order_id: "v9".into(),
        order_client_id: None,
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Taker,
        timestamp: 5,
    };
    tick_held(
        &mut c,
        2_000,
        ReconcileReports { fills: vec![fill], ..cash_pass("quarantine", 10_250.0, Vec::new()) },
    );
    assert_eq!(c.engine(0).account.balance, 9_999.0, "held with the fill in the pass");
    assert_eq!(
        held_kinds(&c),
        vec![ReconcileDivergenceKind::MissingFill, ReconcileDivergenceKind::BalanceDrift]
    );

    // The fill ages out of the lookback; its row stays, and so does the hold on the deposit.
    tick(&mut c, 3_000, cash_pass("quarantine", 10_250.0, Vec::new()));
    assert_eq!(c.engine(0).account.balance, 9_999.0, "the standing MissingFill row still blocks");
    assert_eq!(
        held_kinds(&c),
        vec![ReconcileDivergenceKind::MissingFill, ReconcileDivergenceKind::BalanceDrift]
    );

    c.confirm_reconcile(held_id_of(&c, ReconcileDivergenceKind::MissingFill).expect("held"));
    // The confirmed fill opened a position (a buy of 1 @ 100): nothing else is HELD now, but the
    // book is not flat, so the deposit still waits.
    assert_eq!(held_quantity(&c, SYMBOL), 1.0, "PREMISE: the confirmed fill is in the book");
    // The venue reports the position the fill opened (an empty report would hold it as an orphan).
    tick(&mut c, 4_000, cash_pass("quarantine", 10_250.0, vec![position(SYMBOL, 1.0, 4_000)]));
    assert_eq!(c.engine(0).account.balance, 9_999.0, "no row blocks it, the open position does");
    assert_eq!(held_kinds(&c), vec![ReconcileDivergenceKind::BalanceDrift]);

    c.publish_to(0, bare_fill("close-1", -1, 1.0, 100.0)); // flat again, zero PnL
    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "PREMISE: the book is flat");
    tick(&mut c, 5_000, cash_pass("quarantine", 10_250.0, Vec::new()));
    assert_eq!(c.engine(0).account.balance, 10_250.0, "adopted once nothing else is held");
    assert!(c.cold.reconcile_alerts.is_empty());
}

/// A held `OrphanLocalPosition` the book has since closed blocks no deposit. The book holds 0.5 (an external
/// position confirmed); the venue then reports none, and two empty passes hold the orphan; the book closes it by a
/// fill of its own. Every later report is empty: the orphan, which `diff` judges on every pass, is no longer raised
/// and goes, and the deposit seen after it is adopted. It stood, because a pass with no position row cleared no
/// position row, and held the deposit for good.
#[test]
fn an_orphan_the_book_has_since_closed_blocks_no_deposit() {
    let mut c = synced_core("quarantine");
    tick_held(&mut c, 2_000, cash_pass("quarantine", 9_999.0, vec![position(SYMBOL, 0.5, 2_000)]));
    c.confirm_reconcile(
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).expect("PREMISE: held"),
    );
    let before = c.engine(0).account.balance;
    tick_held(&mut c, 3_000, cash_pass("quarantine", before, Vec::new()));
    assert_eq!(
        held_kinds(&c),
        vec![ReconcileDivergenceKind::OrphanLocalPosition],
        "PREMISE: the venue reports none, the book holds 0.5"
    );
    c.publish_to(0, bare_fill("close-1", -1, 0.5, 100.0)); // flat again, zero PnL
    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "PREMISE: the book is flat");

    let deposit = before + 251.0;
    for at in [4_000, 5_000, 6_000] {
        tick(&mut c, at, cash_pass("quarantine", deposit, Vec::new()));
    }
    assert!(
        c.engine(0).account.balance == deposit && c.cold.reconcile_alerts.is_empty(),
        "a flat book, empty reports and a deposit seen on two passes: balance {} (correct {deposit}), held {:?} \
         (correct: nothing)",
        c.engine(0).account.balance,
        held_kinds(&c)
    );
}

/// An `UnknownOrder` of the account (an order the book never placed, which may have executed)
/// blocks while the venue keeps reporting it; the first pass without it adopts.
#[test]
fn an_unknown_order_blocks_the_adoption_while_the_venue_reports_it() {
    let mut c = synced_core("quarantine");
    let order = vike_model::OrderStatusReport {
        venue: VENUE,
        symbol: SYMBOL.into(),
        venue_order_id: "v7".into(),
        order_client_id: None,
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: vike_model::OrderStatus::Accepted,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    let with_order = || ReconcileReports {
        orders: vec![order.clone()],
        ..cash_pass("quarantine", 10_250.0, Vec::new())
    };
    tick(&mut c, 2_000, with_order());
    tick(&mut c, 3_000, with_order());
    assert_eq!(c.engine(0).account.balance, 9_999.0, "held while the venue reports the order");
    assert_eq!(
        held_kinds(&c),
        vec![ReconcileDivergenceKind::UnknownOrder, ReconcileDivergenceKind::BalanceDrift]
    );

    tick(&mut c, 4_000, cash_pass("quarantine", 10_250.0, Vec::new())); // the order is gone
    assert_eq!(c.engine(0).account.balance, 10_250.0, "adopted on the first pass without it");
    assert!(
        c.cold.reconcile_alerts.is_empty(),
        "the UnknownOrder row was pruned, the drift adopted"
    );
}

/// THE FLAT-BOOK GUARD, positions (review finding 2): cash that an OPEN POSITION causes (an IBKR
/// short's proceeds, a perp wallet figure that carries unrealized PnL) is not a deposit, and the
/// pass cannot tell the two apart, so the increase stays HELD for as long as the account holds a
/// position, however many passes carry the same figure. It is adopted by the first pass that finds
/// the book flat.
#[test]
fn cash_beside_an_open_position_is_held_until_the_book_is_flat() {
    let mut c = synced_core("quarantine");
    // The book comes to hold 0.5 BTC @ 100 (the venue reports it; the operator confirmed it).
    tick_held(&mut c, 2_000, cash_pass("quarantine", 9_999.0, vec![position(SYMBOL, 0.5, 2_000)]));
    c.confirm_reconcile(
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).expect("PREMISE: held"),
    );
    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "PREMISE: the book holds it");
    let before = c.engine(0).account.balance;

    // The venue's cash is 20_000 higher while the position, which MATCHES on both sides, is open.
    let proceeds = before + 20_000.0;
    for at in [3_000, 4_000, 5_000] {
        tick(&mut c, at, cash_pass("quarantine", proceeds, vec![position(SYMBOL, 0.5, at)]));
    }
    assert_eq!(c.engine(0).account.balance, before, "NOT adopted while the position is open");
    assert_eq!(
        held_kinds(&c),
        vec![ReconcileDivergenceKind::BalanceDrift],
        "held, and nothing else"
    );
    assert!(absorbed_notes(&c).is_empty());

    // The position closes (zero PnL here); the next pass finds the book flat, on the same figure.
    c.publish_to(0, bare_fill("close-1", -1, 0.5, 100.0));
    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "PREMISE: the book is flat");
    tick(&mut c, 6_000, cash_pass("quarantine", proceeds, Vec::new()));
    assert_eq!(c.engine(0).account.balance, proceeds, "adopted by the first pass with a flat book");
    assert!(c.cold.reconcile_alerts.is_empty());
    assert_eq!(absorbed_notes(&c).len(), 1);
}

/// THE FLAT-BOOK GUARD, orders: a LIVE order (here a resting limit the venue reports too, so no
/// divergence is raised) may already have filled at the venue, its cash carried by the wallet before
/// its fill reaches the book. The increase stays held while it lives and is adopted once it ends.
#[test]
fn a_live_order_holds_the_adoption_until_it_ends() {
    let mut c = synced_core("quarantine");
    let order = vike_model::OrderStatusReport {
        venue: VENUE,
        symbol: SYMBOL.into(),
        venue_order_id: "v1".into(),
        order_client_id: Some(key("c1")),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: vike_model::OrderStatus::Accepted,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    assert_eq!(c.engine_mut(0).reregister_orders(std::slice::from_ref(&order)), 1);
    let with_order = || ReconcileReports {
        orders: vec![order.clone()],
        ..cash_pass("quarantine", 10_250.0, Vec::new())
    };
    tick(&mut c, 2_000, with_order());
    tick(&mut c, 3_000, with_order());
    tick(&mut c, 4_000, with_order());
    assert_eq!(c.engine(0).account.balance, 9_999.0, "NOT adopted while the order lives");
    assert_eq!(
        held_kinds(&c),
        vec![ReconcileDivergenceKind::BalanceDrift],
        "held, and nothing else"
    );

    c.engine_mut(0).registry.get_mut(&key("c1")).expect("registered above").status =
        vike_model::OrderStatus::Canceled;
    tick(&mut c, 5_000, cash_pass("quarantine", 10_250.0, Vec::new()));
    assert_eq!(c.engine(0).account.balance, 10_250.0, "adopted once the order has ended");
    assert!(c.cold.reconcile_alerts.is_empty());
}

/// Another ACCOUNT's held rows never block this account's deposit: the guard reads the store by the
/// pass's own account, and a pass diffs one account's book.
#[test]
fn another_accounts_held_rows_do_not_block_this_accounts_deposit() {
    let engine = |route_key: &str| {
        let mut e = Engine::new(
            Account::new(1_000.0, VENUE, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            RecordingClient::<OrderSessions>::default(),
            VENUE,
            SYMBOL,
        );
        e.share_sessions(vike_order_sessions::test_support::table());
        e.route_key = vike_execution::testing::account_key(route_key);
        e
    };
    let mut c =
        core_of(engine(VENUE.word()), vec![(0.0, engine("bybit#SUB2"))], CoreConfig::default());
    let for_a = |r: ReconcileReports| ReconcileReports {
        route_key: Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
        ..r
    };
    let for_b = |r: ReconcileReports| ReconcileReports {
        route_key: Some(vike_execution::testing::account_key("bybit#SUB2")),
        ..r
    };

    tick(&mut c, 1_000, for_a(balance_pass("quarantine", 9_999.0))); // account A syncs
    tick_held(&mut c, 2_000, for_b(pass(vec![position(SYMBOL, 0.5, 2_000)]))); // account B holds a row
    let b_row = |c: &CoreThread<RecordingClient<OrderSessions>>| {
        c.cold.reconcile_alerts.values().any(|h| {
            h.route_key == vike_execution::testing::account_key("bybit#SUB2")
                && h.kind == ReconcileDivergenceKind::PositionOnlyExternal
        })
    };
    assert!(b_row(&c), "PREMISE: account B holds a position divergence");

    tick(&mut c, 2_500, for_a(balance_pass("quarantine", 10_250.0))); // account A's deposit, pending
    tick(&mut c, 3_000, for_a(balance_pass("quarantine", 10_250.0))); // ...held
    tick(&mut c, 4_000, for_a(balance_pass("quarantine", 10_250.0))); // ...and seen again
    assert_eq!(c.engine(0).account.balance, 10_250.0, "A's deposit was adopted beside B's row");
    assert!(b_row(&c), "...and B's row is untouched");
    assert!(
        !c.cold.reconcile_alerts.values().any(|h| h.kind == ReconcileDivergenceKind::BalanceDrift),
        "no BalanceDrift row for A"
    );
}

/// The book that counts is the ACCOUNT's own (`book_is_flat(index)`): an open position on account A
/// neither lets nor stops account B's deposit, and holds A's own.
#[test]
fn only_the_accounts_own_open_position_holds_its_deposit() {
    let engine = |route_key: &str| {
        let mut e = Engine::new(
            Account::new(1_000.0, VENUE, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            RecordingClient::<OrderSessions>::default(),
            VENUE,
            SYMBOL,
        );
        e.share_sessions(vike_order_sessions::test_support::table());
        e.route_key = vike_execution::testing::account_key(route_key);
        e
    };
    let mut c =
        core_of(engine(VENUE.word()), vec![(0.0, engine("bybit#SUB2"))], CoreConfig::default());
    let for_a = |r: ReconcileReports| ReconcileReports {
        route_key: Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
        ..r
    };
    let for_b = |r: ReconcileReports| ReconcileReports {
        route_key: Some(vike_execution::testing::account_key("bybit#SUB2")),
        ..r
    };

    tick(&mut c, 1_000, for_a(balance_pass("quarantine", 9_999.0)));
    tick(&mut c, 1_000, for_b(balance_pass("quarantine", 9_999.0)));
    c.publish_to(0, bare_fill("a-open", 1, 0.5, 100.0)); // A (index 0) opens a position
    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "PREMISE: account A holds it");

    for at in [2_000, 3_000, 4_000] {
        tick(&mut c, at, for_a(balance_pass("quarantine", 10_250.0)));
        tick(&mut c, at, for_b(balance_pass("quarantine", 10_250.0)));
    }
    assert_eq!(c.engine(1).account.balance, 10_250.0, "B is flat: its deposit is adopted");
    assert_eq!(c.engine(0).account.balance, 9_999.0, "A holds a position: its deposit waits");
}

/// RESTART: a fresh process restores the account with NO cash baseline, so its first pass is a first
/// sync that takes the venue's figure whole - the same figure the adoption took. The deposit is not
/// announced a second time, and nothing is held.
#[traced_test]
#[test]
fn a_restart_after_an_adoption_re_derives_the_figure_harmlessly() {
    let mut c = synced_core("quarantine");
    tick(&mut c, 1_000 + PASS_MS / 2, balance_pass("quarantine", 10_250.0));
    tick(&mut c, 1_000 + PASS_MS, balance_pass("quarantine", 10_250.0));
    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("quarantine", 10_250.0));
    assert_eq!(c.engine(0).account.balance, 10_250.0, "PREMISE: adopted");

    let restored =
        Account::restore(&c.engine(0).account.snapshot()).expect("the snapshot restores");
    assert_eq!(
        restored.realized_pnl_at_balance_sync, None,
        "PREMISE: the baseline does not survive"
    );
    let mut engine = Engine::new(
        restored,
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let mut after = core_of(engine, Vec::new(), CoreConfig::default());
    tick(&mut after, 5_000, balance_pass("quarantine", 10_250.0));
    tick(&mut after, 5_000 + PASS_MS, balance_pass("quarantine", 10_250.0));

    assert_eq!(after.engine(0).account.balance, 10_250.0);
    assert!(after.cold.reconcile_alerts.is_empty());
    assert!(absorbed_notes(&after).is_empty(), "the first sync is not a crossing");
    let adopted = said_recon(&after, &[NoteCoreReconId::BalanceAdopted]);
    assert_eq!(
        adopted.iter().filter(|note| figure(note, "balance") == Some(10_250.0)).count(),
        1,
        "the first sync says so once: {adopted:?}"
    );
    logs_assert(|lines: &[&str]| match count(lines, ABSORBED_LINE) {
        1 => Ok(()), // the original adoption, before the restart: never repeated
        n => {
            Err(format!("the restart must not announce the deposit again; got {n} ABSORBED lines"))
        }
    });
}

/// A missed `ETH` fill the venue lists, which the book never folded.
fn missed_eth_fill() -> vike_model::FillReport {
    vike_model::FillReport { symbol: ETH.into(), ..missed_fill("t-eth") }
}

/// **A missed fill seen once on a symbol the pass did not read holds a deposit.** A pass told ETH lists an ETH fill the
/// book never folded (a `MissingFill`, pending), then three passes NOT told ETH see a deposit of 251. bybit reads fills
/// per symbol, so those passes never asked for ETH's fills: the sighting stays pending and the deposit waits. It was
/// adopted: the first pass not told ETH forgot the sighting.
#[test]
fn a_missed_fill_seen_once_on_a_symbol_the_pass_did_not_read_holds_a_deposit() {
    let mut c = synced_core("quarantine");
    admit_eth(&mut c);
    let told = told_eth(true, balance_pass("quarantine", 9_999.0));
    tick(&mut c, 1_000 + PASS_MS, ReconcileReports { fills: vec![missed_eth_fill()], ..told });
    assert!(c.cold.reconcile_alerts.is_empty(), "PREMISE: pending only: {:?}", held_kinds(&c));

    for n in 2..5 {
        tick(&mut c, 1_000 + n * PASS_MS, told_eth(false, balance_pass("quarantine", 10_250.0)));
    }
    let balance = c.engine(0).account.balance;
    assert!(
        balance == 9_999.0,
        "a missed ETH fill seen once, then a deposit to 10 250 on three passes not told ETH: the balance {balance}; \
         correct: 9 999"
    );
}

/// **An account-wide fill read judges its missed fill as before.** A pass NOT told ETH still lists an ETH fill the book
/// never folded (the read spans the account, as hyperliquid's `userFills` does): a pending `MissingFill`. The stream
/// folds it, and the next pass not told ETH lists it again: that row proves the pass read ETH's fills, so the sighting
/// it no longer raises goes, as it did before a pass's unread symbols were judged.
#[test]
fn an_account_wide_fill_read_judges_a_missed_fill_on_a_symbol_it_was_not_told() {
    let mut c = synced_core("quarantine");
    admit_eth(&mut c);
    let unread = || ReconcileReports {
        fills: vec![missed_eth_fill()],
        ..told_eth(false, balance_pass("quarantine", 9_999.0))
    };
    let missed = |k: ReconcileDivergenceKind| k == ReconcileDivergenceKind::MissingFill;
    let account = vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE);
    tick(&mut c, 1_000 + PASS_MS, unread());
    assert!(c.cold.reconcile_pass[&account].streak.pending(missed), "PREMISE: pending");

    let mut folded = bare_fill("t-eth", 1, 1.0, 100.0);
    if let vike_model::events::Event::Fill(f) = &mut folded {
        f.symbol = ETH.into();
    }
    c.publish_to(0, folded);
    tick(&mut c, 1_000 + 2 * PASS_MS, unread());
    let pending = c.cold.reconcile_pass[&account].streak.pending(missed);
    assert!(
        !pending,
        "a missed ETH fill listed by a pass not told ETH, folded, then listed again: still pending {pending}; \
         correct: gone"
    );
}

/// **A held `UnknownOrder` on a symbol the pass did not read stands, and holds a deposit.** A pass told ETH lists a
/// resting ETH order the book never placed (held on its second pass), then three passes NOT told ETH see a deposit of
/// 251. bybit reads orders per symbol, so those passes never asked about ETH's orders, and the order may fill while it
/// rests. The first pass not told ETH pruned the row as not raised, and the deposit was adopted beside it.
#[test]
fn a_held_unknown_order_on_a_symbol_the_pass_did_not_read_stands_and_holds_a_deposit() {
    let mut c = synced_core("quarantine");
    admit_eth(&mut c);
    let order = vike_model::OrderStatusReport {
        venue: VENUE,
        symbol: ETH.into(),
        venue_order_id: "v8".into(),
        order_client_id: None,
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: vike_model::OrderStatus::Accepted,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    let told = told_eth(true, balance_pass("quarantine", 9_999.0));
    tick_held(&mut c, 1_000 + PASS_MS, ReconcileReports { orders: vec![order], ..told });
    let unknown = ReconcileDivergenceKind::UnknownOrder;
    assert_eq!(held_kinds(&c), vec![unknown], "PREMISE: the ETH order is held");

    for n in 2..5 {
        tick(&mut c, 1_000 + n * PASS_MS, told_eth(false, balance_pass("quarantine", 10_250.0)));
    }
    let (balance, held) = (c.engine(0).account.balance, held_kinds(&c));
    assert!(
        balance == 9_999.0 && held.contains(&unknown),
        "a held ETH order, then a deposit to 10 250 on three passes not told ETH: the balance {balance}, held \
         {held:?}; correct: 9 999, the order still held"
    );
}
