//! Restore-into-registry DEMO smoke (the proof `vike_venues::venue_restore`'s ig row waits for): a working order a
//! PREVIOUS session left resting on the IG demo account is listed by a FRESH `ReconcileClientIg` with no id of ours
//! (`order_client_id: None`, IG's `dealId` only), named by the `dealId` its ref learned at the accept
//! (`vike_execution::recon::name_by_venue_order_id`, the join vike-core's pass runs, inside
//! `vike_bridge_core::smoke::plan_pass`), planned as ADOPT, put into a FRESH `Engine` with `reregister_orders`,
//! raises nothing in the diff, and is then cancelled THROUGH that engine by a client that never placed it, taught
//! the `dealId` exactly as the core teaches it (`vike_execution::RestoredOrder::of_report` handed to
//! `adopt_restored`, the bridge's `teach_deal_ids` / `teach_deal_refs`).
//!
//!     cargo test -p vike-ig --test ig_smokes -- --ignored --nocapture ig_restore_smoke::
//!
//! ⚠ **This PLACES A REAL ORDER on the IG DEMO account** (the credential store's default demo ig account,
//! `common::config`): ONE BUY LIMIT of the epic's minimum size on `EURUSD` (the FX Mini, `common::EPIC`),
//! `ig_order_kinds_smoke.rs`'s `AWAY` (5%) below the bid on the market's own grid, GOOD_TILL_CANCELLED (every IG
//! working order is), so it cannot fill. A panic or a failed assertion after the accept still deletes it by its
//! `dealId` (`Cleanup`); a run killed from outside, or a submit IG never answers, leaves it resting: delete the
//! working order in the IG demo platform.
//!
//! Preconditions: no demo account credentials, a failed demo login, or a market that is not TRADEABLE (FX is shut
//! from Friday 22:00 to Sunday 22:00 UTC) is a `SKIP:` line, never a red, and proves nothing. It opens five sessions
//! of the key over its run (this file's, two per exec client, the reconcile client's): run it alone, one probe at a
//! time. Its order carries no origin tag, so a node reconcile pass on the same account that lands while it rests
//! holds it as an `UnknownOrder` under `quarantine`.

use crate::common::{self, SYMBOL, config};
use crate::ig_order_kinds_smoke::{AWAY, market, on_grid, until};

use std::time::{Duration, Instant};

use vike_bridge_core::smoke::{adopts, is_gone, plan_pass, restored_limit, wait_until_gone};
use vike_execution::recon::{ReconcileDivergence, RestoredOrderRef, diff};
use vike_execution::{
    Account, BalanceMode, Engine, EventBusOutbox, EventHandler, ExecutionClient, event_channel,
};
use vike_ig::{IgSession, spawn_execution_client};
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderStatus, OrderType, OrderVenueId, RiskLimits, Venue};
use vike_order_sessions::test_support::{key, table};
use vike_risk::RiskGate;

/// Deletes the working order at IG by its `dealId` when dropped, so no failure path leaves it resting.
struct Cleanup<'a> {
    session: &'a IgSession,
    deal_id: String,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        match self.session.delete(&format!("/workingorders/otc/{}", self.deal_id), "2") {
            Ok(reply) => {
                tracing::info!(deal_id = %self.deal_id, %reply, "cleanup: working order deleted")
            }
            Err(e) => tracing::error!(
                deal_id = %self.deal_id, status = e.status, error = %e.message,
                "CLEANUP: IG refused the DELETE (an order already gone answers so too); if the demo account still \
                 lists this working order, cancel the demo order by hand"
            ),
        }
    }
}

#[test]
#[ignore = "live DEMO; PLACES A REAL ORDER (one far working order, cancelled through a fresh engine) - needs a demo \
            ig account's credentials and an open FX market (see module doc)"]
fn ig_restore_adopts_a_resting_order_and_the_engine_cancels_it() {
    vike_log::test_init();
    let Some(c) = config() else {
        tracing::warn!("SKIP: ig demo account credentials absent");
        return;
    };
    let Ok(session) = IgSession::login(&c) else {
        tracing::warn!("SKIP: IG demo login failed (rotated password?) - not a red");
        return;
    };
    let m = match market(&session) {
        Ok(m) => m,
        Err(why) => {
            tracing::warn!("SKIP: {why} - not a red");
            return;
        }
    };
    common::hold_kept_list();
    // The smoke states its level and size on IG's grid itself: the lent grid steps nothing.
    let lent = || vike_bridge_core::grid_cell::lender_of(vike_model::SymbolProperties::default());

    // --- 1. the "previous session": a far resting BUY LIMIT, its dealId, and then the client is gone ---------
    let run = vike_model::now_ms();
    let order_client_id = format!("igrestore-{run}");
    let ghost = format!("igrestore-ghost-{run}");
    let level = on_grid(m.bid * (1.0 - AWAY), m.decimals);
    let (events, mut rx) = event_channel(256);
    let mut previous = spawn_execution_client(c.clone(), events, None, table(), Some(lent()));
    previous
        .submit(
            &OrderRequest {
                order_client_id: key(&order_client_id),
                venue: Venue::Ig,
                // the USER name; the exec client writes the epic of its kept row (decision 0290)
                symbol: SYMBOL.into(),
                side: 1,
                qty: m.min_size,
                order_type: OrderType::Limit,
                price: Some(level),
                timestamp: run,
                ..Default::default()
            },
            &table(),
        )
        .expect("a key the table gave");
    let answer = until(&mut || rx.try_recv().ok(), |e| match e {
        Event::OrderAccepted(a) => a.order_client_id == key(&order_client_id),
        Event::OrderRejected(r) => r.order_client_id == key(&order_client_id),
        _ => false,
    });
    let deal_id = match answer {
        Some(Event::OrderAccepted(a)) => a
            .venue_order_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| panic!("{order_client_id}: accepted with no dealId")),
        other => panic!("IG did not accept the BUY LIMIT {} @ {level}: {other:?}", m.min_size),
    };
    let cleanup = Cleanup { session: &session, deal_id: deal_id.clone() };
    drop(previous);

    // --- 2. the restart: a FRESH reconcile client, IG's raw row, the join and the planner ---------------------
    let recon = vike_ig::recon_client(&c, SYMBOL).expect("the reconcile client logs in");
    // a list read lags the confirm by a moment
    let deadline = Instant::now() + Duration::from_secs(10);
    let raw = loop {
        let raw = recon.fetch_order_status_reports(0).expect("fetch_order_status_reports");
        if raw.iter().any(|o| o.venue_order_id.as_str() == deal_id) || Instant::now() >= deadline {
            break raw;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let row = raw
        .iter()
        .find(|o| o.venue_order_id.as_str() == deal_id)
        .unwrap_or_else(|| panic!("IG does not list {deal_id}: {raw:?}"));
    assert_eq!(row.order_client_id, None, "IG's row carries no id of ours: {row:?}");
    assert_eq!(row.symbol, SYMBOL, "the row is on the engine's user name: {row:?}");
    let restored = [
        RestoredOrderRef {
            venue_order_id: Some(deal_id.as_str().into()),
            ..restored_limit(&order_client_id, "ig", SYMBOL)
        },
        restored_limit(&ghost, "ig", SYMBOL),
    ];
    let (plan, orders) = plan_pass(&*recon, "ig", SYMBOL, &restored);
    assert!(adopts(&plan, &order_client_id), "named by its dealId and ADOPTED: {plan:?}");
    assert_eq!(plan.adopt.len(), 1, "only the real order client id is adopted: {plan:?}");
    assert_eq!(plan.adopt[0].venue_order_id.as_str(), deal_id, "adopted with its dealId: {plan:?}");
    assert!(!adopts(&plan, &ghost) && is_gone(&plan, &ghost), "the ghost is not adopted: {plan:?}");
    assert!(plan.filled_while_down.is_empty(), "nothing filled: {plan:?}");

    // --- 3. a FRESH engine over a client that never placed the order, taught as the core teaches it ----------
    let (events, mut rx) = event_channel(256);
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Ig, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        spawn_execution_client(c.clone(), events, None, table(), Some(lent())),
        Venue::Ig,
        SYMBOL,
    );
    engine.share_sessions(table()); // the one table the client was spawned on
    let announced: Vec<vike_execution::RestoredOrder> =
        plan.adopt.iter().filter_map(vike_execution::RestoredOrder::of_report).collect();
    assert_eq!(announced.len(), 1, "one order announced: {announced:?}");
    assert_eq!(
        announced[0].venue_order_id.as_ref().map(OrderVenueId::as_str),
        Some(deal_id.as_str()),
        "taught its dealId"
    );
    engine.client.adopt_restored(&announced, &table());
    assert_eq!(engine.reregister_orders(&plan.adopt), 1, "one order re-registered");
    let adopted = &engine.registry[&key(&order_client_id)];
    assert!(adopted.status.is_live(), "restored live: {:?}", adopted.status);
    assert_eq!(
        adopted.venue_order_id.as_ref().map(OrderVenueId::as_str),
        Some(deal_id.as_str()),
        "the dealId came across"
    );
    assert_eq!((adopted.request.side, adopted.request.qty), (1, m.min_size), "the venue's terms");
    let local = engine.local_view();
    let held: Vec<_> = diff(&orders, &[], &[], &local.as_view(), None)
        .into_iter()
        .filter(|d| {
            matches!(d, ReconcileDivergence::UnknownOrder(o) if o.order_client_id == Some(key(&order_client_id)))
        })
        .collect();
    assert!(held.is_empty(), "an adopted order raises no UnknownOrder: {held:?}");

    // --- 4. the engine's own cancel, IG's answer folded, and gone at IG ---------------------------------------
    assert!(
        engine.cancel_order(engine.registry.sessions().parse(order_client_id.as_str())),
        "the registry holds it, so the engine sends the cancel"
    );
    let canceled = until(&mut || rx.try_recv().ok(), |e| match e {
        Event::OrderCanceled(x) => x.order_client_id == key(&order_client_id),
        Event::OrderCancelRejected(x) => x.order_client_id == key(&order_client_id),
        _ => false,
    })
    .expect("IG answered the engine's cancel");
    engine.on_event(&canceled, &mut EventBusOutbox::default());
    assert_eq!(
        engine.registry[&key(&order_client_id)].status,
        OrderStatus::Canceled,
        "the engine's cancel of an adopted order must reach IG by its dealId: {canceled:?}"
    );
    let after = wait_until_gone(&*recon, "ig", SYMBOL, &restored, &order_client_id);
    assert!(
        !after.iter().any(|o| o.venue_order_id.as_str() == deal_id),
        "IG still lists it: {after:?}"
    );

    engine.client.detach();
    std::mem::forget(cleanup); // gone at IG, proven above: nothing left to delete
    tracing::info!(
        "restore smoke green: placed -> listed with no id of ours -> named by dealId -> adopted -> re-registered -> \
         engine cancel -> gone at venue -> folded Canceled"
    );
}
