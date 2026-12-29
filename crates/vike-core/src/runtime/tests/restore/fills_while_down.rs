//! The pass books OUR OWN order's fill that landed while the node was down.

use super::*;
use vike_order_sessions::OrderSessions;

#[path = "fills_while_down/waiting_mounts.rs"]
#[cfg(test)]
mod waiting_mounts;

/// Whether the ring says a pass booked ONE fill of our own order (a `RECON booked` note whose `fills` is 1).
fn booked_one<C: vike_execution::ExecutionClient>(core: &CoreThread<C>) -> bool {
    let booked = crate::runtime::test_support::booked_own_fills(core);
    booked.iter().any(|note| crate::runtime::test_support::uint_at(note, 0) == Some(1))
}

// ---- The pass books OUR OWN order's fill that landed while the node was down (decisions 0043 and 0120, amended
// 2026-11-20; `crates/vike-core/src/runtime/cold/reconcile.rs`'s `book_own_fills_filled_while_down`) ----

/// [`restart`] at `NOW` on a boot whose restore folded a journal ending at `end` (`CoreConfig::restored_downtime_ms`;
/// `None`: no journal, or a fresh one after a deploy's journal move) and holding the book `restored`.
fn restart_after_journal(
    dir: &Scratch,
    nb: &NextQuote,
    events: &Events,
    end: Option<i64>,
    restored: Vec<vike_execution::EngineSnapshot>,
) -> Core {
    let mut config = open(config_on(dir, vec![spy_mount(nb, events)]));
    config.restored_downtime_ms = end.map(|end| (end, NOW));
    config.restored_engines = restored;
    assembled(config)
}

/// 29 — **Our own order that rested through the stop and filled while the node was down is booked ONCE, at the
/// first pass, under `quarantine`**: the book takes the venue's fill (size, price, commission), the mount that placed it
/// hears it, and nothing is held for it. A second pass books nothing more, and neither does a restart from the
/// book that pass left (its ledger holds the trade, even with the same journal end).
#[test]
fn our_order_that_filled_while_down_is_booked_once_at_the_first_pass() {
    let dir = Scratch::reserved("vco-restore-book-own");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
    let fill = FillReport { commission: 0.05, ..fill_of(&order_client_id) };
    let booked = |core: &Core, when: &str| {
        assert_eq!(open_position(core), (1.0, 100.0), "{when}: the venue's buy of 1 at 100");
        assert!(
            (core.hot.engine.account.commissions_paid - 0.05).abs() < 1e-12,
            "{when}: its commission, once: {}",
            core.hot.engine.account.commissions_paid
        );
        assert!(held_fills(core).is_empty(), "{when}: nothing held: {:?}", alert_kinds(core));
    };

    run(&mut core, Vec::new(), vec![fill.clone()]);
    booked(&core, "the first pass");
    assert_eq!(core.hot.mount_attribution[0].size, 1.0, "its mount heard the fill");
    assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1);
    assert!(booked_one(&core), "recent: {:?}", core.hot.recent);

    run(&mut core, Vec::new(), vec![fill.clone()]);
    booked(&core, "a second pass");

    let book = core.hot.engine.journal_snapshot();
    drop(core);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), vec![book]);
    assert!(core.restored_has(&order_client_id), "the file still owns the order");
    run(&mut core, Vec::new(), vec![fill]);
    booked(&core, "the pass after a restart");
}

/// 30 — **Everything else stays HELD.** A foreign order's missing fill (an order client id the ownership file does
/// not know) is held beside our booked one. Our own fill is held, and nothing booked, when it is stamped before the
/// restored journal's last record (the previous process may have folded it, or missed it while it ran), and when the
/// boot stated no journal end: no journal, or a fresh one after a deploy's journal move, whose empty ledger reads
/// every older fill as missing.
#[test]
fn a_foreign_fill_and_ours_before_the_journal_end_or_after_a_journal_move_stay_held() {
    let dir = Scratch::reserved("vco-restore-book-own-foreign");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
    // Ours is booked at the first pass (the restore proves it); the stranger's is held on its second.
    run_held(&mut core, Vec::new(), vec![fill_of(&order_client_id), fill_of(&oid("stranger"))]);
    assert_eq!(open_position(&core), (1.0, 100.0), "ours is booked, the stranger's is not");
    assert_eq!(held_fills(&core), vec!["stranger".to_string()]);

    for (n, end) in [(1, Some(fill_of(&oid("any")).timestamp + 5)), (2, None)] {
        let dir = Scratch::reserved(&format!("vco-restore-book-own-held-{n}"));
        let (order_client_id, nb, events) = rest_one(&dir);
        let mut core = restart_after_journal(&dir, &nb, &events, end, Vec::new());
        run(&mut core, Vec::new(), vec![fill_of(&order_client_id)]);
        assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1, "end {end:?}");
        assert_eq!(open_position(&core), (0.0, 0.0), "end {end:?}: nothing booked");
        assert_eq!(held_fills(&core), vec![order_client_id], "end {end:?}: held for the operator");
    }
}

/// 31 — **An order of a mount not mounted yet is booked by the pass after its mount binds**, so the mount hears the
/// fill: the first pass holds it, as before, and the pass after the runtime mount of that id lands books it and
/// drops the row the first one held (the 2026-11-19 bybit maker mounted 18 s after the first pass).
#[test]
fn a_pending_mounts_fill_is_booked_by_the_pass_after_its_mount_binds() {
    let dir = Scratch::reserved("vco-restore-book-own-pending");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut config = open(config_on(&dir, Vec::new()));
    config.strategy_factory = Some(spy_factory(&next, &events));
    config.restored_downtime_ms = DOWNTIME;
    let mut core = assembled(config);
    let fill = fill_of(&order_client_id);

    // No mount yet, so the restore does not spend it: an ordinary missed fill, held on its second pass.
    run_held(&mut core, Vec::new(), vec![fill.clone()]);
    assert_eq!(held_fills(&core), vec![order_client_id.clone()], "no mount yet: held");
    assert_eq!(open_position(&core), (0.0, 0.0));

    core.dispatch(mount_command(spec("rt-b")));
    run(&mut core, Vec::new(), vec![fill]);
    assert_eq!(open_position(&core), (1.0, 100.0), "booked");
    assert!(held_fills(&core).is_empty(), "the first pass's row went: {:?}", alert_kinds(&core));
    assert!(core.hot.mount_attribution.iter().any(|m| m.size == 1.0), "its mount heard the fill");
}

/// A venue fill row of `order_client_id` under trade id `trade`: `side` `qty` at `price`, stamped `at`.
fn fill_row(
    order_client_id: &OrderClientId,
    trade: &str,
    side: i32,
    qty: f64,
    price: f64,
    at: i64,
) -> FillReport {
    FillReport {
        trade_id: TradeId::new(trade).expect("a non-empty trade id"),
        side,
        last_qty: qty,
        last_price: price,
        timestamp: at,
        ..fill_of(order_client_id)
    }
}

/// 32 — **The pass books oldest first, as the stream would have**: bybit's `execution/list` lists newest first.
/// Three fills of two restored orders (buy 0.5 at 100, sell 0.5 at 110, buy 0.5 at 120) handed newest first leave
/// the book the live fold leaves, +5 and long 0.5 at 120, not -5 and long 0.5 at 100. The two orders are two
/// mounts' (`maker-b` buys, `maker-c` sells).
#[test]
fn fills_booked_from_a_newest_first_history_fold_oldest_first() {
    let dir = Scratch::reserved("vco-restore-book-own-order");
    let (nb, nc, events) = (cell(), cell(), Events::default());
    let mounts = || {
        let seller =
            Mount { controller_id: Some("maker-c".to_string()), ..spy_mount(&nc, &events) };
        vec![spy_mount(&nb, &events), seller]
    };
    let mut first = assembled(config_on(&dir, mounts()));
    let buy = quote(&mut first, &nb, 1);
    let sell = quote(&mut first, &nc, -1);
    drop(first);
    assert_ne!(buy, sell, "two orders rest");
    let mut config = open(config_on(&dir, mounts()));
    config.restored_downtime_ms = DOWNTIME;
    let mut core = assembled(config);

    let newest_first = vec![
        fill_row(&buy, "t-3", 1, 0.5, 120.0, 7),
        fill_row(&sell, "t-2", -1, 0.5, 110.0, 6),
        fill_row(&buy, "t-1", 1, 0.5, 100.0, 5),
    ];
    run(&mut core, Vec::new(), newest_first);

    assert!(held_fills(&core).is_empty(), "all three booked: {:?}", alert_kinds(&core));
    assert_eq!(open_position(&core), (0.5, 120.0));
    let realized = core.hot.engine.account.realized_pnl;
    assert!((realized - 5.0).abs() < 1e-9, "the live fold's PnL: {realized}");
}

/// A bare fill on `sim`/`BTCUSDT` naming no order: the long a restored sell then closes.
fn local_long(qty: f64, price: f64) -> Event {
    Event::Fill(vike_model::events::FillEvent {
        trade_id: TradeId::new("local-long").expect("a non-empty trade id"),
        order_client_id: Default::default(),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: price,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 1,
        mark_price: Some(price),
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// 33 — **The venue's whole cash figure lands ON TOP of the fills the pass folds, never under them**: it already
/// holds their commission and PnL. A restored sell closes a long 1 at 100 at 110 with a commission of 0.05, and the venue says
/// 10 009.95. With `reconcile_balance` off (the seed every pass writes) and on (the first sync), the book's cash is
/// that figure and its equity too (no commission or PnL counted twice), and the next pass raises no `BalanceDrift`. A
/// `hybrid` pass that folds the same fill itself takes the same order.
#[test]
fn the_venues_cash_lands_on_top_of_the_fills_the_pass_folds() {
    const VENUE_CASH: f64 = 10_009.95;
    for (n, mode, reconcile_balance, end) in [
        (1, ReconcileMode::Quarantine, false, Some(JOURNAL_END)),
        (2, ReconcileMode::Quarantine, true, Some(JOURNAL_END)),
        (3, ReconcileMode::Hybrid, false, None),
    ] {
        let dir = Scratch::reserved(&format!("vco-restore-book-own-cash-{n}"));
        let (nb, events) = (cell(), Events::default());
        let mut first = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
        let sell = quote(&mut first, &nb, -1);
        drop(first);
        let mut core = restart_after_journal(&dir, &nb, &events, end, Vec::new());
        core.publish_to(0, local_long(1.0, 100.0));
        let pass = || ReconcileReports {
            balance: Some(VENUE_CASH),
            reconcile_balance,
            policy: ReconcilePolicy { default: mode, ..Default::default() },
            ..pass_for(
                "sim",
                None,
                Vec::new(),
                vec![FillReport {
                    commission: 0.05,
                    ..fill_row(&sell, "t-close", -1, 1.0, 110.0, 5)
                }],
            )
        };

        core.reconcile_reports(pass());
        core.dispatch_applied_fills();
        let account = &core.hot.engine.account;
        assert_eq!(open_position(&core), (0.0, 0.0), "case {n}: the sell closed the long");
        assert!((account.realized_pnl - 10.0).abs() < 1e-9, "case {n}: {}", account.realized_pnl);
        assert!((account.balance - VENUE_CASH).abs() < 1e-9, "case {n}: cash {}", account.balance);
        let equity = account.equity_all(0.0);
        assert!((equity - VENUE_CASH).abs() < 1e-9, "case {n}: equity {equity}");

        core.reconcile_reports(pass());
        core.dispatch_applied_fills();
        let kinds = alert_kinds(&core);
        assert!(!kinds.contains(&ReconcileDivergenceKind::BalanceDrift), "case {n}: {kinds:?}");
        let equity = core.hot.engine.account.equity_all(0.0);
        assert!(
            (equity - VENUE_CASH).abs() < 1e-9,
            "case {n}: equity after the next pass {equity}"
        );
    }
}

/// 34 — **A row stamped when it was READ is never booked by the pass, and the operator's confirm books it as it always
/// did.** IBKR's socket client stamps every fill row with the time of the read, which is after this boot, so the
/// stamp says nothing about whether the fill landed while the node was down. The pass holds the fill of our restored
/// order, and `recon confirm` of that row books it, also once the ledger's fill window holds a floor (a day back).
#[test]
fn a_fill_stamped_when_read_is_held_and_the_operators_confirm_books_it() {
    for (n, floor) in [(1, None), (2, Some(NOW - 86_400_000))] {
        let dir = Scratch::reserved(&format!("vco-restore-book-own-read-{n}"));
        let (order_client_id, nb, events) = rest_one(&dir);
        let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
        core.hot.engine.account.adopt_fill_floor(floor);
        let read_ms = NOW + 1_000; // the pass read the row a second after the boot
        let row = FillReport { timestamp: read_ms, ..fill_of(&order_client_id) };

        run(&mut core, Vec::new(), vec![row]);

        assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1, "case {n}");
        assert_eq!(open_position(&core), (0.0, 0.0), "case {n}: the pass booked nothing");
        assert_eq!(held_fills(&core), vec![order_client_id.clone()], "case {n}: held");
        let id = core
            .cold
            .reconcile_alerts
            .iter()
            .find(|(_, a)| a.kind == ReconcileDivergenceKind::MissingFill)
            .map(|(id, _)| *id)
            .expect("the held row");
        core.confirm_reconcile(id);
        core.dispatch_applied_fills();
        assert_eq!(
            open_position(&core),
            (1.0, 100.0),
            "case {n}: the operator's confirm booked it"
        );
        assert!(held_fills(&core).is_empty(), "case {n}: {:?}", alert_kinds(&core));
    }
}

/// 35 — **The production sequence of the 2026-11-20 the CI box deploy**: the profile mount is PARKED while its file builds
/// (`CoreConfig::mounts_awaiting_strategy`), the first pass holds its order's fill, the strategy arrives through
/// `AccountChange::AddMounts` (`add_mounts_hot`, the door production uses, not a runtime mount) and the next pass books
/// a fill stamped inside the window. the CI box's sell of `S000204gbqnkk7c0568OS` was stamped 5.6 s after the boot restore
/// read the clock and 11.7 s before the account's bybit adapter was up ([`PROD2_LINK_START`]): with that link start
/// known it is booked (case 3); with none known the window ends at the boot and it stays held at both passes, its order
/// spent all the same (case 2), as it was on 2026-11-20.
#[test]
fn a_parked_mounts_fill_is_booked_after_its_strategy_arrives_only_inside_the_window() {
    let parked = vike_model::mount_id_with(Some("maker-b"), "sim", "BTCUSDT", "1m");
    for (n, at, link, booked) in [
        (1, fill_of(&oid("any")).timestamp, None, true),
        (2, PROD2_FILL, None, false),
        (3, PROD2_FILL, Some(PROD2_LINK_START), true),
    ] {
        let dir = Scratch::reserved(&format!("vco-restore-book-own-parked-{n}"));
        let (order_client_id, nb, events) = rest_one(&dir);
        let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
        config.mounts_awaiting_strategy = vec![vike_model::MountId::new(&parked)];
        config.restored_downtime_ms = DOWNTIME;
        let mut core = assembled(config);
        core.hot.engine.venue_link_started_ms = link;
        assert!(core.hot.mount_ids.position_of(&parked).is_none(), "case {n}: the mount is parked");
        let fill = FillReport { timestamp: at, ..fill_of(&order_client_id) };

        run_held(&mut core, Vec::new(), vec![fill.clone()]);
        assert_eq!(held_fills(&core), vec![order_client_id.clone()], "case {n}: parked: held");

        let mounts = Box::new(vec![spy_mount(&nb, &events)]);
        core.apply_account_change(vike_execution::AccountChange::AddMounts { mounts }, NOW);
        assert!(
            core.hot.mount_ids.position_of(&parked).is_some(),
            "case {n}: the strategy arrived"
        );
        run(&mut core, Vec::new(), vec![fill]);

        assert_eq!(
            core.cold.restore_counters.restored_orders_filled_while_down, 1,
            "case {n}: spent once"
        );
        if booked {
            assert_eq!(open_position(&core), (1.0, 100.0), "case {n}: booked");
            assert!(held_fills(&core).is_empty(), "case {n}: {:?}", alert_kinds(&core));
            assert!(core.hot.mount_attribution.iter().any(|m| m.size == 1.0), "its mount heard it");
        } else {
            assert_eq!(open_position(&core), (0.0, 0.0), "case {n}: after the boot: not booked");
            assert_eq!(held_fills(&core), vec![order_client_id], "case {n}: held");
        }
    }
}

/// the CI box's sell of 2026-11-20 (09:28:36.138 UTC), on the clock of these cores: 5.567 s after the boot restore's
/// (09:28:30.571).
const PROD2_FILL: i64 = NOW + 5_567;

/// When the 2026-11-20 boot started bybit DEMO's venue link (09:28:47.8, the first `TRADE-OPEN` line), on the same
/// clock: 17.229 s after the boot, 11.662 s after [`PROD2_FILL`].
const PROD2_LINK_START: i64 = NOW + 17_229;

/// 36 — **The window ends at the account's venue link start, not at the boot** (the owner's second ruling of
/// 2026-11-20): our own order's fill stamped after the boot and before the account's link to its venue was started
/// is booked by the first pass, its mount hears it and nothing is held.
#[test]
fn a_fill_after_the_boot_before_the_accounts_link_start_is_booked() {
    let dir = Scratch::reserved("vco-restore-book-own-link");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
    core.hot.engine.venue_link_started_ms = Some(PROD2_LINK_START);

    run(
        &mut core,
        Vec::new(),
        vec![FillReport { timestamp: PROD2_FILL, ..fill_of(&order_client_id) }],
    );

    assert_eq!(open_position(&core), (1.0, 100.0), "booked");
    assert!(held_fills(&core).is_empty(), "nothing held: {:?}", alert_kinds(&core));
    assert_eq!(core.hot.mount_attribution[0].size, 1.0, "its mount heard the fill");
}

/// 37 — **A fill stamped at or after the account's link start is HELD**: it may have come over that link and been
/// missed while the node ran, which is no fill that landed while the node was down. Three partial fills of one
/// restored order, a millisecond before, at and after the start: only the first is booked.
#[test]
fn a_fill_at_or_after_the_accounts_link_start_is_held() {
    let dir = Scratch::reserved("vco-restore-book-own-link-edge");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
    let start = PROD2_LINK_START;
    core.hot.engine.venue_link_started_ms = Some(start);

    run(
        &mut core,
        Vec::new(),
        vec![
            fill_row(&order_client_id, "t-before", 1, 0.5, 100.0, start - 1),
            fill_row(&order_client_id, "t-at", 1, 0.25, 100.0, start),
            fill_row(&order_client_id, "t-after", 1, 0.25, 100.0, start + 1),
        ],
    );

    assert_eq!(open_position(&core), (0.5, 100.0), "only the fill before the link start");
    assert_eq!(held_fills(&core), vec![order_client_id.clone(), order_client_id], "two held");
}

/// 38 — **A row stamped when it was READ stays held under the link-start bound too.** IBKR's socket client stamps a
/// fill row with `vike_model::now_ms()` at the pass's fetch, and a pass reads only once the account's engine exists,
/// so after the instant its venue link was started, on one clock (`vike_tradehub_core`'s `make_engine_for_account`
/// takes it before it asks for the adapter; `crates/vike-tradehub-core/src/backend_tests.rs`'s
/// `the_venue_link_start_is_taken_before_the_adapter_start_is_asked` pins that order). Read at the start itself or a
/// minute later, it is held for the operator. A gatewayhub on another host whose clock runs behind is the declared
/// residual (`book_own_fills_filled_while_down`'s doc).
#[test]
fn a_fill_stamped_when_read_after_the_link_start_is_held() {
    for (n, read_ms) in [(1, PROD2_LINK_START), (2, PROD2_LINK_START + 60_000)] {
        let dir = Scratch::reserved(&format!("vco-restore-book-own-link-read-{n}"));
        let (order_client_id, nb, events) = rest_one(&dir);
        let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
        core.hot.engine.venue_link_started_ms = Some(PROD2_LINK_START);

        run(
            &mut core,
            Vec::new(),
            vec![FillReport { timestamp: read_ms, ..fill_of(&order_client_id) }],
        );

        assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1, "case {n}");
        assert_eq!(open_position(&core), (0.0, 0.0), "case {n}: the pass booked nothing");
        assert_eq!(held_fills(&core), vec![order_client_id], "case {n}: held");
    }
}

/// the CI box's fill of `S000204gbqnkk7d2ec0FL` on bybit#DEMO (18:04:24.154), on the clock of these cores: 1.654 s after the
/// account's link start, so the first pass holds it (37).
const PROD2_HELD_FILL: i64 = PROD2_LINK_START + 1_654;

/// The stream's delivery of a [`fill_of`] row for `order_client_id`: the same execution, as the live fill lane folds it.
fn stream_fill(order_client_id: &OrderClientId) -> Event {
    Event::Fill(vike_model::events::FillEvent {
        trade_id: fill_of(order_client_id).trade_id,
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: PROD2_HELD_FILL,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// 38a — **A held fill of an order the restore found filled while down is cleared once the stream folds it**
/// (bybit#DEMO, 2026-11-25: the first pass held `S000204gbqnkk7d2ec0FL`'s fill, and the history replay delivered the
/// same trade 61 s later). The restore spent the order, so no registry holds it, and the clear matched our own order
/// only by the venue order id a registry holds: the row stood though the book held that very fill. The next pass that
/// lists the trade, which the book now holds with the row's own fingerprint, leaves no `MissingFill` row.
#[test]
fn a_held_fill_of_an_order_filled_while_down_is_cleared_once_the_stream_folds_it() {
    let dir = Scratch::reserved("vco-restore-held-then-streamed");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
    core.hot.engine.venue_link_started_ms = Some(PROD2_LINK_START);
    let row = FillReport { timestamp: PROD2_HELD_FILL, ..fill_of(&order_client_id) };

    run(&mut core, Vec::new(), vec![row.clone()]);
    assert_eq!(held_fills(&core), vec![order_client_id.clone()], "PREMISE: held");
    assert!(
        !core
            .hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str())),
        "PREMISE: in no registry"
    );

    core.publish_to(0, stream_fill(&order_client_id));
    core.dispatch_applied_fills();
    assert_eq!(open_position(&core), (1.0, 100.0), "PREMISE: the stream's fill folded");

    run(&mut core, Vec::new(), vec![row]);
    assert!(held_fills(&core).is_empty(), "no MissingFill stands: {:?}", alert_kinds(&core));
    assert_eq!(open_position(&core), (1.0, 100.0), "and nothing is booked twice");
}

/// 38b — **The mount of a restored order that filled while down hears `Filled` ONCE, under its id** (decision 0303;
/// bybit#DEMO, 2026-11-25: the maker heard the fill and never the order's end, kept the quote as resting and sent a
/// cancel for it 102 s later). No registry holds a spent order, so its fill completed nothing. Now the first fill of it
/// the book folds ends it for its mount: the pass's booking (stamped inside the down window) and the stream's (stamped
/// after the link start, held, then delivered twice) alike. The id is retired with it, so a cancel or a modify of it
/// names no dead order, and a later pass tells the mount nothing more.
#[test]
fn the_mount_of_an_order_filled_while_down_hears_filled_once() {
    for (n, streamed) in [(1, false), (2, true)] {
        let dir = Scratch::reserved(&format!("vco-restore-filled-told-{n}"));
        let (order_client_id, nb, events) = rest_one(&dir);
        let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
        assert_eq!(
            core.id_named(0, q_id()).as_deref(),
            Some(order_client_id.as_str()),
            "PREMISE: case {n}"
        );
        let mut row = fill_of(&order_client_id);
        if streamed {
            core.hot.engine.venue_link_started_ms = Some(PROD2_LINK_START);
            row.timestamp = PROD2_HELD_FILL;
        }

        run(&mut core, Vec::new(), vec![row.clone()]);
        if streamed {
            assert!(heard(&events).is_empty(), "case {n}: held, nothing folded yet");
            for _ in 0..2 {
                core.publish_to(0, stream_fill(&order_client_id));
                core.dispatch_applied_fills();
            }
        }
        run(&mut core, Vec::new(), vec![row]);

        assert_eq!(open_position(&core), (1.0, 100.0), "case {n}: folded once");
        assert_eq!(heard(&events), vec![("Filled".to_string(), Some(q_id()))], "case {n}");
        assert_ne!(core.rare & RARE_RESTORE_FILLED, 0, "case {n}: told past the spent set's bit");
        assert_eq!(core.hot.mount_attribution[0].size, 1.0, "case {n}: its ledger holds the fill");
        assert!(core.id_named(0, q_id()).is_none(), "case {n}: the id is retired");
    }
}

/// A [`QuoteSpy`]'s ears with a fill's too: each lifecycle event and each fill (`fill <size>`) it hears, with the
/// strategy's id it carries, in one list, in the order heard.
struct FillSpy {
    events: Events,
}

impl Strategy<LiveBroker<'_>> for FillSpy {
    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &Fill) {
        self.events.lock().unwrap().push((format!("fill {}", fill.size), fill.order_strategy_id));
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.events.lock().unwrap().push((format!("{:?}", event.kind), event.order_strategy_id));
    }
}

/// Boot 2 of [`rest_one`]'s order over a journal that ended at [`JOURNAL_END`], handed the journal's resting orders
/// `journal`, its mount (the same id) a [`FillSpy`] writing into `events`.
fn restart_hearing_fills(
    dir: &Scratch,
    events: &Events,
    journal: Vec<crate::replay::OrderOwnerCandidate>,
) -> Core {
    let strategy = Box::new(FillSpy { events: Arc::clone(events) });
    let mut config = open(config_on(
        dir,
        vec![Mount { strategy: strategy.into(), ..spy_mount(&cell(), events) }],
    ));
    config.restored_downtime_ms = DOWNTIME;
    config.journal_orders = journal;
    assembled(config)
}

/// The stream's delivery of a buy of 0.5 at 100 of `order_client_id` under the trade id `trade`.
pub(super) fn half_fill(order_client_id: &OrderClientId, trade: &str) -> Event {
    Event::Fill(vike_model::events::FillEvent {
        trade_id: TradeId::new(trade).expect("a non-empty trade id"),
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 0.5,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 6,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// 38c — **A restored order filled while down in TWO partial fills ends at the second, and its mount hears both under
/// its id** (the `shortcut:` this replaces: the first fill ended it, and the second reached the mount after its end).
/// The ownership line says what the order was (`OrderOwnerEntry::remaining`, the quote's 1): the pass books the first
/// half, the stream delivers the second. The mount hears `fill 0.5`, then `fill 0.5` and `Filled`, never an end
/// between them, and the id is retired only with the last.
#[test]
fn a_restored_order_filled_in_two_partial_fills_ends_at_the_second() {
    let dir = Scratch::reserved("vco-restore-filled-two-partials");
    let (order_client_id, _nb, events) = rest_one(&dir);
    let mut core = restart_hearing_fills(&dir, &events, Vec::new());
    let id = Some(q_id());

    run(&mut core, Vec::new(), vec![fill_row(&order_client_id, "t-1", 1, 0.5, 100.0, 5)]);
    assert_eq!(heard(&events), vec![("fill 0.5".to_string(), id)], "half of it: no end");
    assert!(core.id_named(0, q_id()).is_some(), "its id still names it");

    core.publish_to(0, half_fill(&order_client_id, "t-2"));
    core.dispatch_applied_fills();
    let fill = ("fill 0.5".to_string(), id);
    assert_eq!(heard(&events), vec![fill.clone(), fill, ("Filled".to_string(), id)]);
    assert_eq!(open_position(&core), (1.0, 100.0), "both halves folded");
    assert_eq!(core.hot.mount_attribution[0].size, 1.0, "and its ledger holds both");
    assert!(core.id_named(0, q_id()).is_none(), "the id is retired with the last");
}

/// `stage_filled_while_down` — **`OrderStageRestore::FilledWhileDown`: a pass that reports a mounted order filled while
/// down moves it out of the orders not judged yet** (bit 14 clear, bit 2 set), with what its fills must still take: the
/// line's whole 1 less the half the pass booked. The stream's last half ends it for its mount, `Filled` once; its
/// order's terminal prune then takes the entry, and bit 2 clears.
#[test]
fn stage_filled_while_down() {
    let dir = Scratch::reserved("vco-restore-stage-filled-while-down");
    let (order_client_id, _nb, events) = rest_one(&dir);
    let mut core = restart_hearing_fills(&dir, &events, Vec::new());
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let stage = |core: &Core| core.cold.restored_orders.get(key).map(|(_, s)| *s);
    let remaining = core.restored_named(&order_client_id).and_then(|e| e.remaining);
    assert_eq!(remaining, Some(1.0), "PREMISE: the line knows the quote's 1");

    run(&mut core, Vec::new(), vec![fill_row(&order_client_id, "t-1", 1, 0.5, 100.0, 5)]);
    let left = OrderStageRestore::FilledWhileDown { left: Some(0.5), told: false };
    assert_eq!(stage(&core), Some(left), "the booked half taken");
    let bits = core.rare & (RARE_RESTORED_ORDERS | RARE_RESTORE_FILLED);
    assert_eq!(bits, RARE_RESTORE_FILLED, "bit 2 set, bit 14 clear");

    core.publish_to(0, half_fill(&order_client_id, "t-2"));
    core.dispatch_applied_fills();
    let (id, fill) = (Some(q_id()), ("fill 0.5".to_string(), Some(q_id())));
    assert_eq!(heard(&events), vec![fill.clone(), fill, ("Filled".to_string(), id)], "Filled once");
    assert!(matches!(stage(&core), Some(OrderStageRestore::FilledWhileDown { told: true, .. })));

    core.hot.engine.now_ms += ORDER_CLIENT_ID_PRUNE_LINGER_MS;
    core.dispatch_applied_fills();
    assert_eq!(stage(&core), None, "its order's terminal prune takes the entry");
    assert_eq!(core.rare & RARE_RESTORE_FILLED, 0, "bit 2 clears");
}

/// **A VENUE order a boot pass adopted while its mount was not mounted, filled after the mount binds and before the next
/// pass, ends ONCE for its mount**: the bind tells it nothing (the paper law on, as production runs it: a venue's book
/// is no paper book's), the mount then hears its fill (whole) or fills (two halves) and `Filled` once, nothing else,
/// and the next pass, the one judge of a venue's restored order, spends the entry, whether the venue's read lists the
/// order filled or lists only its fills. Its order's terminal prune then forgets it in the file.
#[test]
fn a_venue_order_adopted_before_its_mount_binds_and_filled_after_ends_once_and_is_spent_at_the_next_pass()
 {
    for (n, parts, listed) in [
        (1, &[1.0][..], false),
        (2, &[0.5, 0.5][..], false),
        (3, &[1.0][..], true),
        (4, &[0.5, 0.5][..], true),
    ] {
        let dir = Scratch::reserved(&format!("vco-restore-adopted-waiting-fills-{n}"));
        let (next, events) = (cell(), Events::default());
        let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
        let mut config = open(config_on(&dir, Vec::new()));
        let ears = Arc::clone(&events);
        let factory: StrategyFactory =
            Box::new(move |_spec| Ok((Box::new(FillSpy { events: Arc::clone(&ears) }), None)));
        config.strategy_factory = Some(factory);
        // as production runs it: the paper law on, and the book a venue's from the boot on
        config.restored_paper_orders_gone = true;
        let mut venue = crate::runtime::test_support::sim_engine_with(RecordingClient::<
            OrderSessions,
        >::default());
        venue.set_tier(vike_model::AccountTier::Demo);
        let mut core = core_of(venue, Vec::new(), config);
        core.hot.engine.collect_applied_fills = true;
        let key = vike_order_sessions::test_support::key(order_client_id.as_str());

        run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
        let adopted = Some(OrderStageRestore::AwaitsMount { adopted: true });
        let stage = core.cold.restored_orders.get(key).map(|(_, s)| *s);
        assert_eq!(stage, adopted, "case {n}: PREMISE: adopted while its mount waits");
        core.dispatch(mount_command(spec("rt-b")));
        core.dispatch_applied_fills();
        assert!(heard(&events).is_empty(), "case {n}: the bind tells a venue's order nothing");

        // the venue's stream, as an adapter emits it for an order the registry holds: the fill, then its order's step
        let trades: Vec<String> = (1..=parts.len()).map(|i| format!("t-{i}")).collect();
        for (at, (trade, &qty)) in trades.iter().zip(parts).enumerate() {
            let Event::Fill(f) = half_fill(&order_client_id, trade) else { unreachable!() };
            let fill = vike_model::events::FillEvent { last_qty: qty, ..f };
            let (order_client_id, timestamp) = (fill.order_client_id, fill.timestamp);
            let step = match at + 1 == parts.len() {
                true => Event::OrderFilled(vike_model::events::OrderFilled {
                    order_client_id,
                    fill: fill.clone(),
                    timestamp,
                }),
                false => Event::OrderPartiallyFilled(vike_model::events::OrderPartiallyFilled {
                    order_client_id,
                    fill: fill.clone(),
                    timestamp,
                }),
            };
            core.publish_to(0, Event::Fill(fill));
            core.publish_to(0, step);
            core.dispatch_applied_fills();
        }
        let filled = OrderStatusReport {
            filled_qty: 1.0,
            average_price: 100.0,
            ..report(&order_client_id, OrderStatus::Filled)
        };
        let orders = if listed { vec![filled] } else { Vec::new() };
        let rows = (trades.iter().zip(parts))
            .map(|(trade, &qty)| fill_row(&order_client_id, trade, 1, qty, 100.0, 6))
            .collect();
        run(&mut core, orders, rows);

        let id = Some(q_id());
        let mut ends: Vec<_> = parts.iter().map(|qty| (format!("fill {qty}"), id)).collect();
        ends.push(("Filled".to_string(), id));
        let told = heard(&events);
        assert_eq!(told, ends, "case {n}: its fills, then Filled once, nothing else");
        assert!(!core.restored_has(&order_client_id), "case {n}: the next pass spends it");

        core.hot.engine.now_ms += ORDER_CLIENT_ID_PRUNE_LINGER_MS;
        core.dispatch_applied_fills();
        assert_eq!(heard(&events), told, "case {n}: no word for it after its end");
        let owned = file_owns(core, &dir);
        assert!(!owned.contains(&order_client_id), "case {n}: the file forgets it at its end");
    }
}

/// 38d — **What its fills must take is what the restore knows is LEFT of the order**: the journal's quantity less what
/// it filled before the stop (`OrderOwnerCandidate::remaining`, which wins over the line's whole quantity), less what a
/// TERMINAL venue row says never filled (half of it filled, then canceled while down). Either way the one fill of the
/// last half ends it for its mount.
#[test]
fn what_its_fills_must_take_is_what_is_left_of_the_order() {
    for (n, journal_left, canceled) in [(1, Some(0.5), false), (2, None, true)] {
        let dir = Scratch::reserved(&format!("vco-restore-filled-left-{n}"));
        let (order_client_id, _nb, events) = rest_one(&dir);
        let journal = journal_left.map(|left| crate::replay::OrderOwnerCandidate {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            mount_id: "maker_b".into(),
            remaining: Some(left),
            ..Default::default()
        });
        let mut core = restart_hearing_fills(&dir, &events, journal.into_iter().collect());
        let orders = if canceled {
            vec![OrderStatusReport {
                filled_qty: 0.5,
                ..report(&order_client_id, OrderStatus::Canceled)
            }]
        } else {
            Vec::new()
        };

        run(&mut core, orders, vec![fill_row(&order_client_id, "t-2", 1, 0.5, 100.0, 5)]);

        let id = Some(q_id());
        let ended = vec![("fill 0.5".to_string(), id), ("Filled".to_string(), id)];
        assert_eq!(heard(&events), ended, "case {n}");
        assert!(core.id_named(0, q_id()).is_none(), "case {n}: the id is retired");
    }
}

/// 38e — **An `own` line written before its `qty` key restores exactly as before**: the entry knows no quantity
/// (`OrderOwnerEntry::remaining` `None`), so the first fill of the order ends it for its mount, half of it or not, as
/// every build before the key did; and the boot's compaction writes the line back without the key.
#[test]
fn an_own_line_without_its_quantity_ends_the_order_at_its_first_fill_as_before() {
    let dir = Scratch::reserved("vco-restore-filled-old-line");
    let (order_client_id, _nb, events) = rest_one(&dir);
    // the file as a build from before the key wrote it: every line without `qty`
    let path = dir.join(ORDER_OWNERS_FILE);
    let mut old = String::new();
    for line in std::fs::read_to_string(&path).unwrap().lines() {
        let mut v: serde_json::Value = serde_json::from_str(line).expect("a line of the file");
        v.as_object_mut().expect("a record").remove("qty");
        old.push_str(&format!("{v}\n"));
    }
    std::fs::write(&path, old).unwrap();
    let mut core = restart_hearing_fills(&dir, &events, Vec::new());
    let entry = core.restored_named(&order_client_id).expect("restored from the old line");
    assert_eq!(entry.remaining, None, "an old line knows no quantity");

    run(&mut core, Vec::new(), vec![fill_row(&order_client_id, "t-1", 1, 0.5, 100.0, 5)]);

    let id = Some(q_id());
    assert_eq!(heard(&events), vec![("fill 0.5".to_string(), id), ("Filled".to_string(), id)]);
    assert!(core.id_named(0, q_id()).is_none(), "the id is retired with it");
    drop(core);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("\"qty\""), "no quantity is made up: {text}");
}

/// One `binance` pass of the account `route_key` reporting `order_client_id`'s fill, stamped at boot + `at_s`.
fn binance_fill_pass(core: &mut Core, route_key: &str, order_client_id: &OrderClientId, at_s: i64) {
    let row = FillReport {
        venue: vike_model::Venue::Binance,
        timestamp: NOW + at_s * 1_000,
        ..fill_of(order_client_id)
    };
    core.reconcile_reports(pass_for("binance", Some(route_key), Vec::new(), vec![row]));
    core.dispatch_applied_fills();
}

/// 39 — **Each account ends its window at ITS OWN link start.** Two accounts of `binance` on two books, the default
/// started at boot + 10 s and `ALT` at boot + 30 s, each with a restored order that filled at boot + 20 s: `ALT`'s
/// fill is booked on `ALT`'s engine, the default's is held (it came after that account's link start).
#[test]
fn two_accounts_each_end_the_window_at_their_own_link_start() {
    let dir = Scratch::reserved("vco-restore-book-own-two-links");
    let ((default_order_client_id, alt_order_client_id), mut core) =
        two_linked_accounts(&dir, (10, Some("book-default")), (30, Some("book-alt")));

    binance_fill_pass(&mut core, "binance", &default_order_client_id, 20);
    binance_fill_pass(&mut core, "binance#ALT", &alt_order_client_id, 20);

    assert_eq!(open_position(&core), (0.0, 0.0), "the default account booked nothing");
    assert_eq!(held_fills(&core), vec![default_order_client_id], "the default's fill is held");
    let alt = core.hot.extra_engines[0].1.account.positions.values().find(|p| p.size != 0.0);
    assert_eq!(alt.map(|p| (p.size, p.average_price)), Some((1.0, 100.0)), "ALT booked its own");
    assert!(core.hot.mount_attribution.iter().any(|m| m.size == 1.0), "ALT's mount heard the fill");
}

/// 40 — **A SHARED BOOK ends the window at the earliest link start on that book, so a fill is never booked twice.**
/// Two labels on ONE venue account (the shared-book warning's case, which starts both): the default `A` linked at
/// boot + 10 s, `ALT` (`B`) inactive at the boot and started three hours later. `B`'s restored order fills an hour
/// after the boot; `A`'s link carried it and `A`'s engine folded it, so `B`'s first pass finds it missing from `B`'s
/// own ledger. That pass holds it while the two books are the same or either cannot be told (a venue whose
/// credentials name no account, with no recorded book), and books it only when the books are known to differ.
#[test]
fn a_shared_books_window_ends_at_the_earliest_link_start_on_that_book() {
    for (n, default_book, alt_book, booked) in [
        (1, Some("one-wallet"), Some("one-wallet"), false),
        (2, Some("one-wallet"), None, false),
        (3, None, Some("one-wallet"), false),
        (4, Some("one-wallet"), Some("another-wallet"), true),
    ] {
        let dir = Scratch::reserved(&format!("vco-restore-book-own-shared-{n}"));
        let ((_, alt_order_client_id), mut core) =
            two_linked_accounts(&dir, (10, default_book), (3 * 3_600, alt_book));

        binance_fill_pass(&mut core, "binance#ALT", &alt_order_client_id, 3_600);

        let alt = core.hot.extra_engines[0].1.account.positions.values().find(|p| p.size != 0.0);
        if booked {
            assert_eq!(alt.map(|p| p.size), Some(1.0), "case {n}: another book: booked");
            assert!(held_fills(&core).is_empty(), "case {n}: {:?}", alert_kinds(&core));
        } else {
            assert!(alt.is_none(), "case {n}: B booked nothing");
            assert_eq!(held_fills(&core), vec![alt_order_client_id], "case {n}: held");
        }
    }
}

/// 41 — **The FIRST link start of the account in this process bounds the window; a later one never moves it.** A
/// stopped engine of the same account (its link started at boot + 10 s) beside the running one (started again at
/// boot + 30 s): a fill at boot + 20 s is held, as the first start says.
#[test]
fn a_later_link_start_of_the_same_account_does_not_move_the_window() {
    let dir = Scratch::reserved("vco-restore-book-own-first-link");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
    core.hot.engine.venue_link_started_ms = Some(NOW + 30_000);
    let mut stopped = Engine::new(
        Account::new(10_000.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    stopped.share_sessions(vike_order_sessions::test_support::table());
    stopped.venue_link_started_ms = Some(NOW + 10_000);
    core.hot.extra_engines.push((10_000.0, stopped));
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1));

    core.reconcile_reports(pass_for(
        "sim",
        Some("sim"),
        Vec::new(),
        vec![FillReport { timestamp: NOW + 20_000, ..fill_of(&order_client_id) }],
    ));
    core.dispatch_applied_fills();

    assert_eq!(
        core.cold.restore_counters.restored_orders_filled_while_down, 1,
        "the running engine's pass"
    );
    assert_eq!(open_position(&core), (0.0, 0.0), "after the first link start: not booked");
    assert_eq!(held_fills(&core), vec![order_client_id], "held");
}

/// 42 — **The pass that books our fill judges the position AFTER the booking** (bybit#DEMO, 2026-11-22 02:34:39: the
/// pass that booked one fill of 0.001 also held a `PositionDrift` of `venue_qty=0.249 local_qty=0.248`, measured
/// before the booking, and the next pass healed it). The book holds `0.1 + 0.2` (its float residue,
/// `0.30000000000000004`), the venue `0.4`: the first pass after the restart reads the position with our fill in it but
/// no fill row yet, so the drift is pending; the second books the fill the restore found filled while down and raises
/// the drift a second time. Nothing is held, and a third pass holds and books nothing.
#[test]
fn a_restart_pass_that_books_our_fill_holds_no_drift_of_its_size() {
    let dir = Scratch::reserved("vco-restore-book-own-drift");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_after_journal(&dir, &nb, &events, Some(JOURNAL_END), Vec::new());
    for (trade, qty) in [("t-open-1", 0.1), ("t-open-2", 0.2)] {
        core.publish_to(
            0,
            Event::Fill(vike_model::events::FillEvent {
                trade_id: TradeId::new(trade).expect("a non-empty trade id"),
                order_client_id: Default::default(),
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: 1,
                last_qty: qty,
                last_price: 100.0,
                commission: 0.0,
                commission_asset: None,
                liquidity_side: LiquiditySide::Taker,
                timestamp: 1,
                mark_price: None,
                position_side: vike_model::events::PositionSide::Both,
            }),
        );
    }
    assert_eq!(open_position(&core).0, 0.1 + 0.2, "PREMISE: the book's own residue");
    let venue = vike_model::PositionStatusReport {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty: 0.4,
        average_price: 100.0,
        timestamp: 5,
        margin_mode: Default::default(),
        isolated_margin: None,
        delta: None,
        collateral_rate: None,
    };
    let fill = fill_row(&order_client_id, "t-missed", 1, 0.1, 100.0, 5);
    let pass = |core: &mut Core, fills: Vec<FillReport>| {
        core.reconcile_reports(ReconcileReports {
            positions: vec![venue.clone()],
            ..pass_for("sim", None, Vec::new(), fills)
        });
        core.dispatch_applied_fills();
    };

    pass(&mut core, Vec::new());
    assert!(alert_kinds(&core).is_empty(), "one pass is no proof: {:?}", alert_kinds(&core));

    pass(&mut core, vec![fill.clone()]);
    assert!(booked_one(&core), "recent: {:?}", core.hot.recent);
    assert!((open_position(&core).0 - 0.4).abs() < 1e-12, "booked: {:?}", open_position(&core));
    assert!(alert_kinds(&core).is_empty(), "no drift of the booked size: {:?}", alert_kinds(&core));

    pass(&mut core, vec![fill]);
    assert!(alert_kinds(&core).is_empty(), "{:?}", alert_kinds(&core));
    let booked = crate::runtime::test_support::booked_own_fills(&core);
    assert_eq!(booked.len(), 1, "booked once: {booked:?}");
}
