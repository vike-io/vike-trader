//! The operator verb's fold half: what `trade recon confirm <id>` makes each held kind do.

use super::*;
use vike_order_sessions::OrderSessions;

// -------------------------------------------------------------------------------------------
// THE OPERATOR VERB'S FOLD HALF — what `trade recon confirm <id>` makes each held kind do.
// -------------------------------------------------------------------------------------------
//
// `PositionOnlyExternal` and `PositionDrift` are pinned by
// `one_confirm_resolves_a_divergence_that_previously_needed_one_per_pass` above and by
// `tests/recon/reconcile_quarantine.rs`; the tests below pin the two kinds the verb had no way to
// resolve before it existed: the PHANTOM local position (`OrphanLocalPosition`) and the held cash
// drift, plus the evidence the pre-trade gate reads.

/// The the CI box shape (bybit#DEMO, 2026-10-17): the book holds a position the venue closed
/// externally. Confirming the `OrphanLocalPosition` row drops it, books a closing fill at the
/// position's OWN average price, and so moves no PnL, no cash and no commission; the divergence is gone
/// for good (the next pass finds nothing local to sweep).
#[test]
fn confirming_an_orphan_local_position_drops_it_and_books_nothing() {
    let mut c = core();
    // A local 0.5 BTC @ 100: the confirm of an external position the venue really reported.
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(id);
    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "PREMISE: local holds it");
    let account = &c.engine(0).account;
    let (balance, realized, commissions, trades) = (
        account.balance,
        account.realized_pnl,
        account.commissions_paid,
        account.closed_pnls.len(),
    );

    // The venue closed it: its report names a DIFFERENT symbol only.
    hold(&mut c, pass(vec![position("ETHUSDT", 3.0, 1_000 + PASS_MS)]));
    let (&orphan, row) = c
        .cold
        .reconcile_alerts
        .iter()
        .find(|(_, h)| h.kind == ReconcileDivergenceKind::OrphanLocalPosition)
        .expect("PREMISE: the local BTC position is orphaned");
    assert!(row.orphan_position.is_some(), "the row names the local position a confirm drops");

    c.confirm_reconcile(orphan);

    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "the phantom is gone");
    let account = &c.engine(0).account;
    assert_eq!(
        (account.balance, account.realized_pnl, account.commissions_paid),
        (balance, realized, commissions),
        "closing at the position's own average price moves no cash, no PnL, no commission"
    );
    assert_eq!(account.closed_pnls.len(), trades + 1, "the one residue: a flat 0.0 closed trade");
    assert_eq!(account.closed_pnls.last().copied(), Some(0.0));
    assert!(
        confirm_said(&c, crate::runtime::NoteCoreReconOutcomeId::Dropped, SYMBOL),
        "the confirm note says what was booked: {:?}",
        c.hot.recent
    );

    // …and it does not come back: nothing local is left for the sweep to find.
    c.reconcile_reports(pass(vec![position("ETHUSDT", 3.0, 1_000 + 2 * PASS_MS)]));
    assert!(
        !c.cold
            .reconcile_alerts
            .values()
            .any(|h| h.kind == ReconcileDivergenceKind::OrphanLocalPosition),
        "the dropped position must not be re-raised"
    );
}

/// The drop refuses to sweep away a book it has not seen: if the qty moved after the pass (a
/// strategy fill) the confirm drops NOTHING and says so, and the next pass re-raises the
/// divergence against the real number.
#[test]
fn a_confirm_after_the_book_moved_drops_nothing_and_says_so() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(id);
    hold(&mut c, pass(vec![position("ETHUSDT", 3.0, 1_000 + PASS_MS)]));
    let (&orphan, _) = c
        .cold
        .reconcile_alerts
        .iter()
        .find(|(_, h)| h.kind == ReconcileDivergenceKind::OrphanLocalPosition)
        .expect("PREMISE: orphaned");

    set_local_quantity(&mut c, SYMBOL, 0.7);
    c.confirm_reconcile(orphan);

    assert_eq!(held_quantity(&c, SYMBOL), 0.7, "untouched");
    let refused = crate::runtime::test_support::word_id(
        crate::runtime::NoteCoreReconOutcomeId::DropRefused.word(),
    );
    assert!(
        confirm_outcomes(&c).iter().any(|o| o.id == refused),
        "the refusal is visible to the operator: {:?}",
        c.hot.recent
    );
}

/// The the CI box shape (bybit#DEMO ETHUSDT): the venue reports the symbol FLAT with no average price,
/// so the drift's own legs would close at `0.0`. The confirm closes at the LOCAL average price
/// instead, like the orphan drop: no cash, PnL or commission moves beyond the one flat closed trade.
#[test]
fn confirming_a_drift_on_a_flat_unpriced_venue_row_closes_at_the_local_average() {
    let mut c = core();
    let before = seed_half_btc(&mut c);

    let flat =
        vike_model::PositionStatusReport { average_price: 0.0, ..position(SYMBOL, 0.0, 61_000) };
    hold(&mut c, pass(vec![flat]));
    let (&id, row) = c.cold.reconcile_alerts.first().expect("PREMISE: the drift is held");
    assert_eq!(row.kind, ReconcileDivergenceKind::PositionDrift);
    assert!(row.proposed_events.is_empty(), "PREMISE: no fill at the venue's 0.0");
    assert!(row.orphan_position.is_some(), "PREMISE: the row names the local drop");

    c.confirm_reconcile(id);

    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "the local remainder is closed");
    let a = &c.engine(0).account;
    assert_eq!(
        (a.balance, a.realized_pnl, a.commissions_paid, a.closed_pnls.len()),
        (before.0, before.1, before.2, before.3 + 1),
        "closing at the position's own average price moves no cash, no PnL, no commission"
    );
    assert_eq!(a.closed_pnls.last().copied(), Some(0.0));
    let dropped = crate::runtime::NoteCoreReconOutcomeId::Dropped;
    assert!(confirm_said(&c, dropped, SYMBOL), "{:?}", c.hot.recent);
}

/// The spot rule (owner 2026-11-11): a spot WALLET holding less than the book (coins sold or withdrawn by
/// hand) is held, and the confirm SHRINKS the book to the wallet's figure at the position's own average
/// price: no cash, PnL or commission moves beyond one flat closed trade.
#[test]
fn confirming_a_spot_wallet_below_the_book_shrinks_it_at_the_local_average() {
    let mut c = core();
    let before = seed_half_btc(&mut c);

    let wallet = vike_model::PositionStatusReport::spot_holding(VENUE, SYMBOL, 0.2, 0.001, 61_000);
    hold(&mut c, pass(vec![wallet]));
    let (&id, row) = c.cold.reconcile_alerts.first().expect("PREMISE: the drift is held");
    assert_eq!(row.kind, ReconcileDivergenceKind::PositionDrift);
    assert!(row.proposed_events.is_empty(), "PREMISE: no fill at the wallet's 0.0");

    c.confirm_reconcile(id);

    assert!((held_quantity(&c, SYMBOL) - 0.2).abs() < 1e-12, "shrunk to the wallet's 0.2");
    let a = &c.engine(0).account;
    assert_eq!(
        (a.balance, a.realized_pnl, a.commissions_paid, a.closed_pnls.len()),
        (before.0, before.1, before.2, before.3 + 1),
        "closing at the position's own average price moves no cash, no PnL, no commission"
    );
    assert_eq!(a.closed_pnls.last().copied(), Some(0.0));
    let shrank = crate::runtime::NoteCoreReconOutcomeId::Shrank;
    assert!(confirm_said(&c, shrank, SYMBOL), "{:?}", c.hot.recent);
}

/// A flat venue row that DOES carry a real price keeps the old behaviour: the close books at the
/// venue's average price, realizing a loss against the 100 basis.
#[test]
fn confirming_a_drift_on_a_priced_venue_row_still_books_at_the_venue_price() {
    let mut c = core();
    let before = seed_half_btc(&mut c);

    let flat =
        vike_model::PositionStatusReport { average_price: 90.0, ..position(SYMBOL, 0.0, 61_000) };
    hold(&mut c, pass(vec![flat]));
    let (&id, row) = c.cold.reconcile_alerts.first().expect("PREMISE: the drift is held");
    assert_eq!(row.kind, ReconcileDivergenceKind::PositionDrift);
    assert_eq!(row.proposed_events.len(), 1);
    assert!(row.orphan_position.is_none());

    c.confirm_reconcile(id);

    assert_eq!(held_quantity(&c, SYMBOL), 0.0);
    // Not `-5.0`: the test engine's contract multiplier scales it. A loss at all is the point.
    assert!(
        c.engine(0).account.realized_pnl < before.1,
        "closed at the VENUE's 90, below the 100 basis"
    );
}

/// The flat-unpriced drop refuses a book it has not seen, exactly as the orphan drop does.
#[test]
fn a_flat_unpriced_drift_confirm_after_the_book_moved_drops_nothing() {
    let mut c = core();
    seed_half_btc(&mut c);
    let flat =
        vike_model::PositionStatusReport { average_price: 0.0, ..position(SYMBOL, 0.0, 61_000) };
    hold(&mut c, pass(vec![flat]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("PREMISE: the drift is held");

    set_local_quantity(&mut c, SYMBOL, 0.7);
    c.confirm_reconcile(id);

    assert_eq!(held_quantity(&c, SYMBOL), 0.7, "untouched");
    let refused = crate::runtime::test_support::word_id(
        crate::runtime::NoteCoreReconOutcomeId::DropRefused.word(),
    );
    assert!(confirm_outcomes(&c).iter().any(|o| o.id == refused), "{:?}", c.hot.recent);
}

/// ⚠ The flat-unpriced drift is HELD under the policies that fold a drift with no operator in front
/// of it (`hybrid`, `synthesize`): the pass folds nothing at the venue's `0.0`, raises the same row
/// `quarantine` raises, and its confirm closes at the LOCAL average price. A priced flat row keeps
/// folding under both (`confirming_a_drift_on_a_priced_venue_row_still_books_at_the_venue_price` is
/// its held counterpart; `vike-execution`'s `a_priced_drift_still_folds_under_the_folding_policies`
/// the policy half).
#[test]
fn a_flat_unpriced_drift_is_held_under_hybrid_and_synthesize() {
    for policy in [
        vike_execution::recon::ReconcilePolicy::hybrid(),
        vike_execution::recon::ReconcilePolicy::default(),
    ] {
        let mut c = core();
        let before = seed_half_btc(&mut c);

        let flat = vike_model::PositionStatusReport {
            average_price: 0.0,
            ..position(SYMBOL, 0.0, 61_000)
        };
        hold(&mut c, ReconcileReports { policy, ..pass(vec![flat]) });

        assert_eq!(held_quantity(&c, SYMBOL), 0.5, "nothing folded at the venue's 0.0");
        let a = &c.engine(0).account;
        assert_eq!(
            (a.balance, a.realized_pnl, a.commissions_paid, a.closed_pnls.len()),
            before,
            "no cash, PnL or commission moved"
        );
        let (&id, row) = c.cold.reconcile_alerts.first().expect("the drift is held, not folded");
        assert_eq!(row.kind, ReconcileDivergenceKind::PositionDrift);
        assert!(row.proposed_events.is_empty() && row.orphan_position.is_some());

        c.confirm_reconcile(id);
        assert_eq!(held_quantity(&c, SYMBOL), 0.0, "the confirm closes the local remainder");
        let a = &c.engine(0).account;
        assert_eq!(
            (a.realized_pnl, a.commissions_paid),
            (before.1, before.2),
            "at the LOCAL average price"
        );
        assert_eq!(a.closed_pnls.last().copied(), Some(0.0));
    }
}

/// A held `BalanceDrift` is adopted by the confirm: the venue's figure becomes the book's cash.
/// (The withdrawal/external-close cases of the CI box all end here; a pure INCREASE under `quarantine`
/// needs no confirm, `a_deposit_beyond_tolerance_is_adopted_by_the_pass_itself_once` below.)
#[test]
fn confirming_a_held_balance_drift_adopts_the_venues_figure() {
    let mut c = core();
    tick(&mut c, 1_000, balance_pass("quarantine", 9_999.0)); // the first sync adopts
    hold(&mut c, balance_pass("quarantine", 9_000.0)); // a decrease: held
    let (&id, row) = c.cold.reconcile_alerts.first().expect("PREMISE: the drift is held");
    assert_eq!(row.kind, ReconcileDivergenceKind::BalanceDrift);
    assert_eq!(c.engine(0).account.balance, 9_999.0, "PREMISE: held, not adopted");

    c.confirm_reconcile(id);

    assert_eq!(c.engine(0).account.balance, 9_000.0, "the confirm adopts the venue's figure");
    assert!(c.cold.reconcile_alerts.is_empty());
}

/// Every pass REPLACES the venue-position evidence the pre-trade gate reads
/// (`Engine::cover_position_size`): a symbol the venue stops reporting drops out, so no
/// stale evidence outlives the pass that contradicted it.
#[test]
fn every_pass_replaces_the_venue_position_evidence_the_gate_reads() {
    let mut c = core();
    c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let evidence = |c: &CoreThread<RecordingClient<OrderSessions>>, symbol: &str| {
        c.engine(0).venue_reported_positions.get(&vike_marketdata::Symbol::new(symbol)).copied()
    };
    assert_eq!(evidence(&c, SYMBOL), Some(0.5));

    c.reconcile_reports(pass(vec![position("ETHUSDT", 3.0, 1_000 + PASS_MS)]));
    assert_eq!(evidence(&c, SYMBOL), None, "BTC dropped out");
    assert_eq!(evidence(&c, "ETHUSDT"), Some(3.0));
}

// ---- the operator confirm's VERDICT is findable in the log file -------------------------------
//
// The hub's audit line (`vike_tradehub::audit::record_reconcile_confirm`) says only that the confirm
// reached the core's queue. What the core DID with it (applied, refused, with the reason) is a
// `reconcile confirm …` line, and its `applied` half is INFO, which a `warn` file level drops. The
// lines now ride `CONFIRM_VERDICT_TARGET`, a target `vike-tradehub` pins onto the file at `info`
// (`vike_tradehub::audit::CONFIRM_VERDICT_PIN`); these hold the core's half of that pairing.

/// Whether some captured line carries `needle` AND was emitted on the pinned target.
fn verdict_logged(lines: &[&str], needle: &str) -> bool {
    lines.iter().any(|l| l.contains(crate::CONFIRM_VERDICT_TARGET) && l.contains(needle))
}

/// An applied confirm and a repeat of the same id (now unknown) are both logged on the pinned target.
#[traced_test]
#[test]
fn an_applied_confirm_and_an_unknown_id_are_logged_on_the_pinned_target() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");

    c.confirm_reconcile(id);
    c.confirm_reconcile(id);

    logs_assert(|lines: &[&str]| {
        if !verdict_logged(lines, "reconcile confirm applied") {
            return Err("the applied verdict is not on the pinned target".to_string());
        }
        if !verdict_logged(lines, "reconcile confirm REFUSED: unknown id") {
            return Err("the unknown-id refusal is not on the pinned target".to_string());
        }
        Ok(())
    });
}

/// A confirm `resolve` marked unconfirmable (a non-flat venue row with no price) books nothing; it
/// used to leave only a ring note, which rolls out. Its refusal is a log line on the pinned target.
#[traced_test]
#[test]
fn a_refused_unpriced_confirm_leaves_a_log_line_not_only_a_ring_note() {
    let mut c = core();
    seed_half_btc(&mut c);
    let row =
        vike_model::PositionStatusReport { average_price: 0.0, ..position(SYMBOL, 0.3, 61_000) };
    hold(&mut c, pass(vec![row]));
    let (&id, held) = c.cold.reconcile_alerts.first().expect("the drift is held");
    assert!(held.confirm_refused, "PREMISE: the row is marked unconfirmable");

    c.confirm_reconcile(id);

    logs_assert(|lines: &[&str]| {
        if verdict_logged(lines, "reconcile confirm REFUSED") {
            Ok(())
        } else {
            Err("a refused unpriced confirm left no verdict line".to_string())
        }
    });
}

/// Measured on the CI box 2026-11-10: four polymarket wallet tokens held as `PositionOnlyExternal`, each confirm
/// logged "applied … folded what the row proposed", the engine (mounted on another token) dropped every leg at
/// its symbol filter, and `position ls` stayed empty. A row whose fill the engine cannot fold now REFUSES, in
/// words naming the symbol; a row on the mounted symbol still folds.
#[traced_test]
#[test]
fn a_confirm_of_a_symbol_the_engine_does_not_trade_refuses_in_words() {
    let mut c = core();
    hold(&mut c, pass(vec![position("ETHUSDT", 3.0, 1_000)]));
    let (&id, held) = c.cold.reconcile_alerts.first().expect("the external position is held");
    assert_eq!(held.kind, ReconcileDivergenceKind::PositionOnlyExternal);
    assert!(
        !c.engine(0).accepts_symbol_key("ETHUSDT".into()),
        "PREMISE: the engine trades only {SYMBOL}"
    );

    c.confirm_reconcile(id);

    assert_eq!(held_quantity(&c, "ETHUSDT"), 0.0, "nothing booked");
    let why = crate::runtime::NoteCoreReconWhy::FillWouldDrop {
        symbol: vike_marketdata::Symbol::new("ETHUSDT"),
        reason: vike_execution::FillDrop::UntradedSymbol,
    };
    assert_eq!(
        refused_why(&c, id),
        Some(why.error_code()),
        "the ring says why: {:?}",
        c.hot.recent
    );
    logs_assert(|lines: &[&str]| {
        if verdict_logged(lines, "reconcile confirm REFUSED") {
            Ok(())
        } else {
            Err("the refusal is not on the pinned target".to_string())
        }
    });

    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 61_000)]));
    let (&id, _) = c
        .cold
        .reconcile_alerts
        .iter()
        .find(|(_, h)| h.kind == ReconcileDivergenceKind::PositionOnlyExternal)
        .expect("the mounted symbol's external position is held");
    c.confirm_reconcile(id);
    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "a row on the mounted symbol still folds");
}

/// **A DECLARED leg's position report reaches the diff and folds** (one broker plan, step 12, item 6):
/// the node admits a mount's leg into its account engine's `extra_symbols` (`make_engine_with_legs`), so
/// the engine trades it (`Engine::accepts_symbol_key`), the account's own pass diffs the venue's row
/// for it, and a confirm books it, where a symbol the engine does not trade is refused (the test above).
#[test]
fn a_declared_legs_position_reaches_the_diff_and_folds() {
    let mut c = core();
    c.engine_mut(0).set_extra_symbols(vec!["ETHUSDT".into()]);
    assert!(c.engine(0).accepts_symbol_key("ETHUSDT".into()), "PREMISE: the leg is the engine's");
    hold(&mut c, pass(vec![position("ETHUSDT", 3.0, 1_000)]));
    let (&id, held) = c.cold.reconcile_alerts.first().expect("the leg's external position is held");
    assert_eq!(held.kind, ReconcileDivergenceKind::PositionOnlyExternal);

    c.confirm_reconcile(id);

    assert_eq!(held_quantity(&c, "ETHUSDT"), 3.0, "the leg's row folds into the account's book");
}

// ---- a position row resizes the book it was compared with to the venue's figure ----------------

/// A missed SELL of 0.005 on `SYMBOL` that names no order (so it is held, never booked by the pass).
fn missed_sell(trade: &str) -> vike_model::FillReport {
    vike_model::FillReport {
        venue: VENUE,
        symbol: SYMBOL.into(),
        trade_id: vike_model::events::TradeId::new(trade).expect("a non-empty trade id"),
        venue_order_id: format!("v-{trade}").into(),
        order_client_id: None,
        side: -1,
        last_qty: 0.005,
        last_price: 48_600.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Taker,
        timestamp: 5,
    }
}

/// The venue's one-way (`Both`) position of `qty` at 48_579.
fn venue_short(qty: f64) -> vike_model::PositionStatusReport {
    vike_model::PositionStatusReport { average_price: 48_579.0, ..position(SYMBOL, qty, 1_000) }
}

/// A round trip that leaves the book a FLAT row on `SYMBOL`, so a pass raises a `PositionDrift` with `local_qty=0`.
fn flat_row(c: &mut CoreThread<RecordingClient<OrderSessions>>) {
    c.publish_to(0, bare_fill("t-sell", -1, 0.001, 48_600.0));
    c.publish_to(0, bare_fill("t-buy", 1, 0.001, 48_600.0));
}

/// THE PROD2 CASE (bybit#DEMO BTCUSDT.P, one-way `Both`, 2026-12-13 07:57:54): after a journal move the book is
/// flat, the venue SHORT 0.005, and the pass holds missed fills netting -0.010 beside the position row. The row's
/// legs netted those HELD fills (`-0.005 - -0.010` = +0.005), so the confirm BOUGHT 0.005 and turned the book long
/// while the venue stayed short. Now a held position row resizes the book it was compared with to the venue's
/// figure, whatever is held beside it: the `PositionDrift` (a flat local row) and its `PositionOnlyExternal` twin (no
/// local row) both land on -0.005, and the missed fills that figure holds go with the row (superseded: below).
#[test]
fn a_position_confirm_beside_held_missed_fills_lands_on_the_venues_short() {
    for kind in
        [ReconcileDivergenceKind::PositionDrift, ReconcileDivergenceKind::PositionOnlyExternal]
    {
        let mut c = core();
        if kind == ReconcileDivergenceKind::PositionDrift {
            flat_row(&mut c);
        }
        let reports = ReconcileReports {
            fills: vec![missed_sell("t-m1"), missed_sell("t-m2")],
            ..pass(vec![venue_short(-0.005)])
        };
        hold(&mut c, reports);
        assert_eq!(held_quantity(&c, SYMBOL), 0.0, "PREMISE: the book is flat");
        let id = held_id_of(&c, kind).expect("PREMISE: the position row is held");

        c.confirm_reconcile(id);

        let size = held_quantity(&c, SYMBOL);
        assert!((size + 0.005).abs() < 1e-12, "{kind:?}: the venue's short -0.005, not {size}");
        assert!(held_missed_trades(&c).is_empty(), "{kind:?}: the missed fills are superseded");
    }
}

/// The confirm's half of the same morning: the book was -0.001 at the confirm where its row said 0 (a strategy fill
/// since the pass). The row's legs (sell 0.005) onto the moved book, or a resize to the row's venue figure, would each
/// be right only if the venue did or did not see that fill, so the confirm REFUSES and books nothing. The venue saw it
/// (-0.006): the next pass raises the same gap against the moved book, and that confirm lands on the venue.
#[test]
fn a_position_confirm_after_the_book_moved_books_nothing_and_says_so() {
    let mut c = core();
    flat_row(&mut c);
    hold(&mut c, pass(vec![venue_short(-0.005)]));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("PREMISE: held");

    c.publish_to(0, bare_fill("t-since", -1, 0.001, 48_600.0));
    c.confirm_reconcile(id);

    let size = held_quantity(&c, SYMBOL);
    assert!((size + 0.001).abs() < 1e-12, "untouched: {size}");
    let why = refused_why(&c, id).unwrap_or_else(|| panic!("no refusal: {:?}", c.hot.recent));
    let resized = crate::runtime::NoteCoreReconWhy::ResizeMoved {
        symbol: vike_marketdata::Symbol::new("BTCUSDT.P"),
        side: vike_model::events::PositionSide::Both,
        now: -0.001,
        saw: figure(&why, "saw").expect("the size the pass saw"),
    };
    assert_eq!(why, resized.error_code(), "the refusal says why");

    hold(&mut c, pass(vec![venue_short(-0.006)]));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("raised again");
    c.confirm_reconcile(id);
    let size = held_quantity(&c, SYMBOL);
    assert!((size + 0.006).abs() < 1e-12, "the venue's figure: {size}");
}

/// **The netted twin acknowledges.** The book holds 0.5, a pass reports 1 at no price beside a missed buy of 1 (a held
/// `PositionDrift` netted against it, beside the held `MissingFill`). The operator confirms the missed fill first, as
/// the row says, and the book moves to 1.5; the drift's confirm then folds nothing and says it was confirmed. It said
/// REFUSED (`ResizeMoved`): the moved-book check refused a row that has no legs to land off the figure.
#[test]
fn a_netted_rows_confirm_after_the_book_moved_acknowledges_it() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&open, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(open);
    let unpriced = vike_model::PositionStatusReport {
        average_price: 0.0,
        ..position(SYMBOL, 1.0, 1_000 + PASS_MS)
    };
    hold(&mut c, ReconcileReports { fills: vec![missed_fill("t-net")], ..pass(vec![unpriced]) });
    let drift = held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("PREMISE: held");
    let detail = &c.cold.reconcile_alerts[&drift].detail;
    assert!(detail.contains("nets into it"), "PREMISE: netted: {detail}");
    let missed = held_id_of(&c, ReconcileDivergenceKind::MissingFill).expect("PREMISE: held");
    c.confirm_reconcile(missed);
    assert_eq!(held_quantity(&c, SYMBOL), 1.5, "PREMISE: the missed fill's confirm moved the book");

    c.confirm_reconcile(drift);

    let (refused, book) = (refused_why(&c, drift), held_quantity(&c, SYMBOL));
    let acknowledged = said_on_row(&c, NoteCoreReconId::ConfirmApplied, drift);
    assert!(
        refused.is_none() && acknowledged && book == 1.5,
        "a netted drift confirmed after the book moved to 1.5: refused {refused:?}, acknowledged {acknowledged}, \
         the book {book}; correct: None, true, 1.5 ({:?})",
        c.hot.recent
    );
}

/// The `hybrid` twin folds the same pass with no operator: the drift's legs net the missed fills that fold BESIDE
/// them in that pass (the older residual first), so the book lands on the venue's short too.
#[test]
fn hybrid_folds_the_drift_and_the_missed_fills_onto_the_venues_short() {
    let mut c = core();
    flat_row(&mut c);
    let reports = ReconcileReports {
        fills: vec![missed_sell("t-m1"), missed_sell("t-m2")],
        policy: vike_execution::recon::ReconcilePolicy::hybrid(),
        ..pass(vec![venue_short(-0.005)])
    };

    hold(&mut c, reports);

    let size = held_quantity(&c, SYMBOL);
    assert!((size + 0.005).abs() < 1e-12, "the venue's short -0.005, not {size}");
    assert!(c.cold.reconcile_alerts.is_empty(), "nothing held: {:?}", held_kinds(&c));
}

// ---- a position confirm supersedes the held missed fills its figure holds -----------------------

/// The trade ids of the held `MissingFill` rows, in store order.
fn held_missed_trades(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<String> {
    c.cold
        .reconcile_alerts
        .values()
        .filter(|h| h.kind == ReconcileDivergenceKind::MissingFill)
        .flat_map(|h| &h.proposed_events)
        .filter_map(|e| match e {
            vike_model::events::Event::Fill(f) => Some(f.trade_id.to_string()),
            _ => None,
        })
        .collect()
}

/// THE DOUBLE COUNT the position confirm left open (bybit#DEMO BTCUSDT.P, 2026-12-13: 117 held missed fills beside
/// the drift row): the venue's figure the confirm booked already holds the fills its pass listed, so confirming one
/// of them after it moved the book off the venue (two sells of 0.005 more: -0.015 against the venue's -0.005), and,
/// never cleared by absence, each blocked the account's deposit for good. The position confirm SUPERSEDES them: a
/// later confirm of one is refused in words and books nothing, the money ledger and the `Snapshot` the confirm writes
/// hold their trade ids, and the next two passes, still listing the fills and the venue's figure, hold and pend
/// nothing.
#[test]
fn a_missed_fill_confirmed_after_the_position_confirm_books_nothing_twice() {
    let mut c = core();
    flat_row(&mut c);
    let reports = ReconcileReports {
        fills: vec![missed_sell("t-m1"), missed_sell("t-m2")],
        ..pass(vec![venue_short(-0.005)])
    };
    hold(&mut c, reports.clone());
    let drift = held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("PREMISE: held");
    let missed: Vec<u64> = c
        .cold
        .reconcile_alerts
        .iter()
        .filter(|(_, h)| h.kind == ReconcileDivergenceKind::MissingFill)
        .map(|(&id, _)| id)
        .collect();
    assert_eq!(missed.len(), 2, "PREMISE: two missed fills held beside the drift");

    c.confirm_reconcile(drift);
    for &id in &missed {
        c.confirm_reconcile(id);
    }

    let size = held_quantity(&c, SYMBOL);
    assert!((size + 0.005).abs() < 1e-12, "still the venue's short -0.005, not {size}");
    let superseded = crate::runtime::NoteCoreReconWhy::Superseded { by: drift }.error_code();
    for id in missed {
        assert_eq!(refused_why(&c, id), Some(superseded), "#{id}: {:?}", c.hot.recent);
        let kinds: Vec<_> = said_recon(&c, &[NoteCoreReconId::ConfirmRefused])
            .iter()
            .filter(|note| uint_at(note, 0) == Some(id))
            .map(|note| crate::runtime::test_support::text_at(note, 1))
            .collect();
        assert_eq!(kinds, [Some("MissingFill".to_string())], "#{id}: {:?}", c.hot.recent);
    }
    let snapshot = c.engine(0).journal_snapshot();
    for trade in ["t-m1", "t-m2"] {
        assert!(
            snapshot.seen_trade_ids.iter().any(|t| t == trade),
            "the Snapshot's ledger holds {trade}"
        );
    }

    hold(&mut c, reports);
    assert!(c.cold.reconcile_alerts.is_empty(), "nothing raised again: {:?}", held_kinds(&c));
    let account = vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE);
    assert!(c.cold.reconcile_pass[&account].streak.is_empty(), "nothing pending either");
    let size = held_quantity(&c, SYMBOL);
    assert!((size + 0.005).abs() < 1e-12, "the venue's short -0.005, not {size}");
}

/// What the position row's figure may not hold stays held: a missed fill first listed by a pass AFTER the row's own
/// (two passes with no position row; the older fills aged out of the read-back) may have landed after the venue's
/// figure was read. The book is long 0.010, the venue FLAT (a priced zero row) with the two missed sells that made it
/// so: a drift to 0, which a pass with no row still says (the venue holds none), so it stands, where a drift to a
/// figure the venue no longer holds goes (`CoreThread::prune_gone_position_rows`). The confirm supersedes the two
/// fills its pass listed and keeps the newer one, whose own confirm then books it.
#[test]
fn a_missed_fill_listed_after_the_position_rows_pass_stays_held() {
    let mut c = core();
    c.publish_to(0, bare_fill("t-open", 1, 0.010, 48_600.0));
    hold(
        &mut c,
        ReconcileReports {
            fills: vec![missed_sell("t-m1"), missed_sell("t-m2")],
            ..pass(vec![venue_short(0.0)])
        },
    );
    hold(&mut c, ReconcileReports { fills: vec![missed_sell("t-m3")], ..pass(Vec::new()) });
    let drift = held_id_of(&c, ReconcileDivergenceKind::PositionDrift)
        .expect("PREMISE: a pass with no position row leaves the drift to a flat figure standing");
    assert_eq!(held_missed_trades(&c), vec!["t-m1", "t-m2", "t-m3"], "PREMISE");

    c.confirm_reconcile(drift);

    let size = held_quantity(&c, SYMBOL);
    assert!(size.abs() < 1e-12, "the venue's flat figure, not {size}");
    assert_eq!(held_missed_trades(&c), vec!["t-m3"], "the newer fill stays held");
    let newer = held_id_of(&c, ReconcileDivergenceKind::MissingFill).expect("held");
    c.confirm_reconcile(newer);
    let size = held_quantity(&c, SYMBOL);
    assert!((size + 0.005).abs() < 1e-12, "the newer sell books: {size}");
}
