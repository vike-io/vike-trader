//! Freshness: a row a later pass contradicts is not confirmable (`reconcile_pass`).

use super::*;
use vike_order_sessions::OrderSessions;

// -------------------------------------------------------------------------------------------
// FRESHNESS - a row a later pass contradicts is not confirmable (`reconcile_pass`).
// -------------------------------------------------------------------------------------------

/// Stage a held `OrphanLocalPosition` on BTC: the book holds 0.5 (an external position confirmed),
/// then a pass reports ETH only. Returns the orphan's id.
fn stage_orphan(c: &mut CoreThread<RecordingClient<OrderSessions>>) -> u64 {
    hold(c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(id);
    hold(c, pass(vec![position("ETHUSDT", 3.0, 1_000 + PASS_MS)]));
    held_id_of(c, ReconcileDivergenceKind::OrphanLocalPosition).expect("PREMISE: BTC is orphaned")
}

/// THE DEFECT: pass N omitted BTC (an orphan was held), pass N+1 reports it correctly. The orphan is
/// gone from the store, and a confirm of its id closes NOTHING while the venue still holds it.
#[test]
fn a_completed_pass_that_no_longer_raises_an_orphan_clears_its_row() {
    let mut c = core();
    let orphan = stage_orphan(&mut c);

    let ts = 1_000 + 2 * PASS_MS;
    c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, ts), position("ETHUSDT", 3.0, ts)]));
    assert!(
        !c.cold.reconcile_alerts.contains_key(&orphan),
        "the pass that saw BTC again cleared the row"
    );
    assert!(!said_recon(&c, &CLEARED).is_empty(), "{:?}", c.hot.recent);

    c.confirm_reconcile(orphan);
    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "the stale confirm closed nothing");
    assert!(said_on_row(&c, NoteCoreReconId::ConfirmUnknownId, orphan), "{:?}", c.hot.recent);
}

/// An EMPTY position report is a flat account for each symbol it read (`vike_execution::recon::venue_holds_none`): it
/// raises BTC's orphan again, and the ETH row it no longer raises is gone with ETH. (A FAILED pass never reaches the
/// fold at all - `ReconcileManager` sends nothing - so there is no call to make for it.) The ETH row stood.
#[test]
fn an_empty_report_holds_the_orphan_and_clears_the_external_row_it_read_gone() {
    let mut c = core();
    let orphan = stage_orphan(&mut c);

    c.reconcile_reports(pass(Vec::new()));
    let (btc, eth) = (
        c.cold.reconcile_alerts.contains_key(&orphan),
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).is_some(),
    );
    assert!(
        btc && !eth,
        "an empty report after BTC's orphan and ETH's external row: (BTC held, ETH held) {:?}; correct: (true, false)",
        (btc, eth)
    );
}

/// **A held external position the venue no longer reports books nothing.** The venue reports 0.5 BTC the book does
/// not hold (a held `PositionOnlyExternal`), then an empty report: the venue holds none, so the row is gone and its
/// confirm books nothing. It stood, and its confirm booked the 0.5 the venue no longer holds.
#[test]
fn an_external_row_the_venue_no_longer_reports_books_nothing() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let external =
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).expect("PREMISE: held");

    c.reconcile_reports(pass(Vec::new()));
    let stood = c.cold.reconcile_alerts.contains_key(&external);
    c.confirm_reconcile(external);
    let booked = held_quantity(&c, SYMBOL);
    assert!(
        !stood && booked == 0.0,
        "a held external 0.5 BTC, then an empty report, then its confirm: the row stood {stood}, the book {booked}; \
         correct: gone, 0"
    );
}

/// **A held drift to a figure the venue no longer holds books nothing.** The book holds 0.5 BTC (an external
/// position confirmed), the venue reports 0.8 (a held `PositionDrift`), then an empty report: the venue holds none, so
/// the drift row is gone and its confirm leaves the book at 0.5 (the orphan the empty report raises is the venue's
/// answer now). It stood, and its confirm resized the book to the 0.8 the venue no longer holds.
#[test]
fn a_drift_row_the_venue_no_longer_reports_books_nothing() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&open, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(open);
    hold(&mut c, pass(vec![position(SYMBOL, 0.8, 1_000 + PASS_MS)]));
    let drift = held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("PREMISE: held");

    c.reconcile_reports(pass(Vec::new()));
    let stood = c.cold.reconcile_alerts.contains_key(&drift);
    c.confirm_reconcile(drift);
    let book = held_quantity(&c, SYMBOL);
    assert!(
        !stood && book == 0.5,
        "a book of 0.5 BTC, a held drift to 0.8, then an empty report, then its confirm: the row stood {stood}, the \
         book {book}; correct: gone, 0.5"
    );
}

/// **A held unpriced position the venue no longer reports goes too.** The venue reports 0.5 BTC with no price (a held
/// `PositionOnlyExternal` whose confirm is refused), then an empty report: the venue holds none, so the row is gone. It
/// stood through every empty pass, and held, it kept the account's deposits from being adopted.
#[test]
fn an_unpriced_external_row_the_venue_no_longer_reports_goes() {
    let mut c = core();
    let row =
        vike_model::PositionStatusReport { average_price: 0.0, ..position(SYMBOL, 0.5, 1_000) };
    hold(&mut c, pass(vec![row]));
    let external =
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).expect("PREMISE: held");

    c.reconcile_reports(pass(Vec::new()));
    let stood = c.cold.reconcile_alerts.contains_key(&external);
    assert!(
        !stood,
        "a held unpriced external 0.5 BTC, then an empty report: the row stood {stood}; correct: gone"
    );
}

/// A pass whose client was told [`ETH`] (`true`) or not (`false`).
fn eth_pass(told: bool, positions: Vec<vike_model::PositionStatusReport>) -> ReconcileReports {
    told_eth(told, pass(positions))
}

/// **A held external position on a symbol the pass did not read keeps its row.** A pass told ETH reports 3 ETH the
/// book does not hold (a held `PositionOnlyExternal`), then an empty pass NOT told ETH: it never asked the venue, so
/// its silence says nothing of ETH (`vike_execution::recon::venue_holds_none` reads `unread`).
#[test]
fn an_external_row_on_a_symbol_the_pass_did_not_read_keeps_its_row() {
    let mut c = core();
    admit_eth(&mut c);
    hold(&mut c, eth_pass(true, vec![position(ETH, 3.0, 1_000)]));
    let external =
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).expect("PREMISE: held");

    c.reconcile_reports(eth_pass(false, Vec::new()));
    let stood = c.cold.reconcile_alerts.contains_key(&external);
    assert!(
        stood,
        "a held external 3 ETH, then an empty pass not told ETH: the row stood {stood}; correct: it stands"
    );
}

/// **An orphan on a symbol the pass did not read keeps its row.** The book holds 3 ETH, a pass told ETH reports
/// nothing (a held `OrphanLocalPosition`), then an empty pass NOT told ETH: it never asked the venue, so its silence
/// is no answer, the row stands and its confirm still drops ETH. It was pruned: every pass judges an orphan, and the
/// pass mark knew nothing of what the pass read.
#[test]
fn an_orphan_on_a_symbol_the_pass_did_not_read_keeps_its_row() {
    let mut c = core();
    admit_eth(&mut c);
    hold(&mut c, eth_pass(true, vec![position(ETH, 3.0, 1_000)]));
    let (&open, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(open);
    assert_eq!(held_quantity(&c, ETH), 3.0, "PREMISE: the book holds ETH");
    hold(&mut c, eth_pass(true, Vec::new()));
    let orphan = held_id_of(&c, ReconcileDivergenceKind::OrphanLocalPosition)
        .expect("PREMISE: ETH is orphaned");

    c.reconcile_reports(eth_pass(false, Vec::new()));
    let stood = c.cold.reconcile_alerts.contains_key(&orphan);
    c.confirm_reconcile(orphan);
    let book = held_quantity(&c, ETH);
    assert!(
        stood && book == 0.0,
        "a held ETH orphan, then an empty pass not told ETH, then its confirm: the row stood {stood}, the book \
         {book}; correct: it stands, 0"
    );
}

/// The row a pass NOT told ETH sends of another symbol: it judges position rows, on the symbols it read.
fn btc_row_unread_eth(ts: i64) -> ReconcileReports {
    eth_pass(false, vec![position(SYMBOL, 0.3, ts)])
}

/// **A held drift on a symbol a pass did not read keeps its row beside another symbol's row.** The book holds 0.5 ETH,
/// a pass told ETH reports 1 (a held `PositionDrift`), then a pass NOT told ETH carries a BTC row: it never asked the
/// venue about ETH, so the drift stands and its confirm resizes the book to 1. It was pruned (the pass covered the
/// kind), and its confirm moved nothing.
#[test]
fn a_drift_row_on_a_symbol_a_pass_did_not_read_keeps_its_row_beside_another_symbols_row() {
    let mut c = core();
    admit_eth(&mut c);
    hold(&mut c, eth_pass(true, vec![position(ETH, 0.5, 1_000)]));
    let (&open, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(open);
    hold(&mut c, eth_pass(true, vec![position(ETH, 1.0, 1_000 + PASS_MS)]));
    let drift = held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("PREMISE: held");

    c.reconcile_reports(btc_row_unread_eth(1_000 + 2 * PASS_MS));
    let stood = c.cold.reconcile_alerts.contains_key(&drift);
    c.confirm_reconcile(drift);
    let book = held_quantity(&c, ETH);
    assert!(
        stood && book == 1.0,
        "a book of 0.5 ETH, a held drift to 1, then a pass not told ETH with a BTC row, then its confirm: the row \
         stood {stood}, the book {book}; correct: it stands, 1"
    );
}

/// **The external twin:** a held 3 ETH the book does not hold, then a pass NOT told ETH carrying a BTC row: the row
/// stands and its confirm books the 3. It was pruned, and its confirm booked nothing.
#[test]
fn an_external_row_on_a_symbol_a_pass_did_not_read_keeps_its_row_beside_another_symbols_row() {
    let mut c = core();
    admit_eth(&mut c);
    hold(&mut c, eth_pass(true, vec![position(ETH, 3.0, 1_000)]));
    let external =
        held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal).expect("PREMISE: held");

    c.reconcile_reports(btc_row_unread_eth(1_000 + PASS_MS));
    let stood = c.cold.reconcile_alerts.contains_key(&external);
    c.confirm_reconcile(external);
    let book = held_quantity(&c, ETH);
    assert!(
        stood && book == 3.0,
        "a held external 3 ETH, then a pass not told ETH with a BTC row, then its confirm: the row stood {stood}, \
         the book {book}; correct: it stands, 3"
    );
}

/// **The netted twin:** a book of 0.5 ETH, a pass told ETH reports 1 at no price beside a missed fill of ETH (a held
/// `PositionDrift` netted against it), then a pass NOT told ETH carries a BTC row: the row stands. It was pruned: it
/// named no position, so the pass's cover judged it alone.
#[test]
fn a_netted_drift_row_on_a_symbol_a_pass_did_not_read_keeps_its_row_beside_another_symbols_row() {
    let mut c = core();
    admit_eth(&mut c);
    hold(&mut c, eth_pass(true, vec![position(ETH, 0.5, 1_000)]));
    let (&open, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(open);
    let unpriced = vike_model::PositionStatusReport {
        average_price: 0.0,
        ..position(ETH, 1.0, 1_000 + PASS_MS)
    };
    let fill = vike_model::FillReport { symbol: ETH.into(), ..missed_fill("t-eth") };
    hold(&mut c, ReconcileReports { fills: vec![fill], ..eth_pass(true, vec![unpriced]) });
    let drift = held_id_of(&c, ReconcileDivergenceKind::PositionDrift).expect("PREMISE: held");
    let detail = &c.cold.reconcile_alerts[&drift].detail;
    assert!(detail.contains("nets into it"), "PREMISE: netted: {detail}");

    c.reconcile_reports(btc_row_unread_eth(1_000 + 2 * PASS_MS));
    let stood = c.cold.reconcile_alerts.contains_key(&drift);
    assert!(
        stood,
        "a held netted drift on ETH, then a pass not told ETH with a BTC row: the row stood {stood}; correct: it \
         stands"
    );
}

/// Cash is judged only by a pass that reported a figure under `reconcile_balance`: a pass with no
/// figure keeps a held `BalanceDrift`, a pass that reports an agreeing one clears it.
#[test]
fn a_balance_drift_clears_only_on_a_pass_that_reported_an_agreeing_figure() {
    let mut c = core();
    tick(&mut c, 1_000, balance_pass("quarantine", 9_999.0)); // the first sync adopts
    hold(&mut c, balance_pass("quarantine", 9_000.0)); // a decrease: held
    let drift = held_id_of(&c, ReconcileDivergenceKind::BalanceDrift).expect("PREMISE: held");

    let none = ReconcileReports { balance: None, ..balance_pass("quarantine", 0.0) };
    tick(&mut c, 1_000 + 2 * PASS_MS, none);
    assert!(
        c.cold.reconcile_alerts.contains_key(&drift),
        "a pass that reported no cash says nothing"
    );

    tick(&mut c, 1_000 + 3 * PASS_MS, balance_pass("quarantine", 9_999.0));
    assert!(
        !c.cold.reconcile_alerts.contains_key(&drift),
        "the venue agrees again: the row is cleared"
    );
}

/// A missed fill is a historical venue fact: it ages out of the lookback while it stays true, so the
/// venue ceasing to report it must NOT clear its row (the fill ledger makes the confirm idempotent).
#[test]
fn a_missed_fill_the_venue_stops_reporting_keeps_its_row() {
    let mut c = core();
    let eth = vec![position("ETHUSDT", 3.0, 1_000)];
    hold(&mut c, ReconcileReports { fills: vec![missed_fill("t1")], ..pass(eth.clone()) });
    let missed =
        held_id_of(&c, ReconcileDivergenceKind::MissingFill).expect("PREMISE: the fill is held");

    c.reconcile_reports(pass(eth)); // position rows present, the fill aged out of the window
    assert!(
        c.cold.reconcile_alerts.contains_key(&missed),
        "the operator's route to book it survives"
    );
}

/// The confirm door re-validates for itself: a row whose account has moved on to a pass that covered
/// its kind and did not raise it is refused, and folds nothing.
#[test]
fn a_confirm_of_a_row_the_latest_pass_contradicts_is_refused() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    // The contradiction the prune would have removed already: the account's latest pass is newer
    // than the one that raised this row, and covers its kind.
    c.cold
        .reconcile_pass
        .get_mut(&vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE))
        .expect("a pass was delivered")
        .sequence += 1;

    c.confirm_reconcile(id);

    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "nothing folded");
    assert!(c.cold.reconcile_alerts.is_empty(), "the stale row is gone");
    assert!(said_on_row(&c, NoteCoreReconId::ConfirmRefusedStale, id), "{:?}", c.hot.recent);
}

/// THE RESTART: ids used to be a counter that began at 1 with the process, so a retried
/// `confirm <id>` hit whichever divergence the new run held under that number. The id is the
/// identity's digest now: the same divergence has the same id in a fresh core, and an id the fresh
/// core does not hold names nothing.
#[test]
fn a_confirm_id_names_the_same_divergence_after_a_restart() {
    let row_of = |c: &CoreThread<RecordingClient<OrderSessions>>, symbol: &str| {
        c.cold.reconcile_alerts.iter().find(|(_, h)| h.detail.contains(symbol)).map(|(&id, _)| id)
    };
    let (btc, eth) = (position(SYMBOL, 0.5, 1_000), position("ETHUSDT", 3.0, 1_000));

    let mut before = core();
    hold(&mut before, pass(vec![btc.clone(), eth.clone()]));
    let seen = row_of(&before, SYMBOL).expect("BTC held");

    // The restarted run meets ETH first: under the old counter ETH took the number BTC had.
    let mut after = core();
    after.reconcile_reports(pass(vec![eth.clone()]));
    assert_eq!(row_of(&after, SYMBOL), None, "PREMISE: BTC is not held yet");
    after.confirm_reconcile(seen);
    assert_eq!(
        held_quantity(&after, "ETHUSDT"),
        0.0,
        "a retried id the new run lacks folds nothing"
    );

    hold(&mut after, pass(vec![eth, btc]));
    assert_eq!(row_of(&after, SYMBOL), Some(seen), "…and it names BTC once BTC is held again");
    after.confirm_reconcile(seen);
    assert_eq!((held_quantity(&after, SYMBOL), held_quantity(&after, "ETHUSDT")), (0.5, 0.0));
}

/// ⚠ A venue row that is NOT flat and carries no usable price (local `0.5`, venue `0.3` at `0.0`):
/// every policy holds it with no event and no drop, and the CONFIRM books nothing, says it refused,
/// and the next pass raises the row again. The reduce leg would have sold 0.2 at `0.0`.
#[test]
fn a_non_flat_unpriced_drift_is_held_under_every_policy_and_its_confirm_books_nothing() {
    use vike_execution::recon::ReconcilePolicy;
    for policy in [
        ReconcilePolicy::hybrid(),
        ReconcilePolicy::default(),
        ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Quarantine,
            ..Default::default()
        },
    ] {
        let mut c = core();
        let before = seed_half_btc(&mut c);

        let row = vike_model::PositionStatusReport {
            average_price: 0.0,
            ..position(SYMBOL, 0.3, 61_000)
        };
        hold(&mut c, ReconcileReports { policy: policy.clone(), ..pass(vec![row.clone()]) });
        assert_eq!(held_quantity(&c, SYMBOL), 0.5, "nothing folded at the venue's 0.0: {policy:?}");
        let (&id, held) = c.cold.reconcile_alerts.first().expect("the drift is held, not folded");
        assert_eq!(held.kind, ReconcileDivergenceKind::PositionDrift);
        assert!(held.proposed_events.is_empty() && held.orphan_position.is_none());
        assert!(held.confirm_refused, "PREMISE: the row is marked unconfirmable");

        c.confirm_reconcile(id);
        assert_eq!(held_quantity(&c, SYMBOL), 0.5, "the confirm booked nothing: {policy:?}");
        let a = &c.engine(0).account;
        assert_eq!(
            (a.balance, a.realized_pnl, a.commissions_paid, a.closed_pnls.len()),
            before,
            "no cash, PnL, commission or closed trade moved"
        );
        assert!(c.cold.reconcile_alerts.is_empty(), "the refused row is gone");
        assert!(said_on_row(&c, NoteCoreReconId::ConfirmRefusedUnpriced, id), "{:?}", c.hot.recent);

        // ...and while the venue keeps the row unpriced the next pass raises it again.
        c.reconcile_reports(ReconcileReports { policy, ..pass(vec![row]) });
        assert_eq!(c.cold.reconcile_alerts.len(), 1, "re-raised");
        assert_eq!(held_quantity(&c, SYMBOL), 0.5);
    }
}

/// The external twin: a position the venue reports with no price is never adopted at cost basis `0`.
#[test]
fn an_unpriced_external_position_is_held_and_its_confirm_adopts_nothing() {
    for policy in [
        vike_execution::recon::ReconcilePolicy::default(),
        vike_execution::recon::ReconcilePolicy::hybrid(),
    ] {
        let mut c = core();
        let row =
            vike_model::PositionStatusReport { average_price: 0.0, ..position(SYMBOL, 0.4, 1_000) };
        hold(&mut c, ReconcileReports { policy, ..pass(vec![row]) });
        assert_eq!(held_quantity(&c, SYMBOL), 0.0, "not adopted at cost basis 0");
        let (&id, held) = c.cold.reconcile_alerts.first().expect("held");
        assert_eq!(held.kind, ReconcileDivergenceKind::PositionOnlyExternal);
        assert!(held.confirm_refused && held.proposed_events.is_empty());

        c.confirm_reconcile(id);
        assert_eq!(held_quantity(&c, SYMBOL), 0.0);
        assert!(said_on_row(&c, NoteCoreReconId::ConfirmRefusedUnpriced, id), "{:?}", c.hot.recent);
    }
}
