//! Restore-into-registry DEMO smoke (the proof `vike_venues::venue_restore`'s dukascopy row waits for, RISK-3): an order a
//! PREVIOUS sidecar session left resting is named by a FRESH sidecar's `recon` answer by the label the bridge wrote (our
//! order client id decoded, `LABEL_RESTORE_VENUES`), planned ADOPT by `vike_execution::recon::plan_restore`, taught to a
//! FRESH `Engine` over the fresh exec client as vike-core's pass teaches it and cancelled THROUGH that engine; the venue
//! lists it on every read for the whole quiet span; and a take-profit the fresh report cannot list is HELD, never gone.
//! A child of `dukascopy_live_smoke.rs` so it drives that file's probes as they are (`TriggerProbe`, `StopProbe`: the
//! account by NUMBER, the sidecar tools, the drop guards).
//!
//! ```text
//! env -u JAVA_HOME -u JFOREX_BRIDGE_JAR VIKE_SETTINGS_DIR=/var/lib/vike/settings VIKE_NO_LIVE_KEYS=true \
//!   DUKASCOPY_SMOKE_ACCOUNT_ID=8 DUKASCOPY_STOP_PROBE=open-and-stop-one-usdjpy-1000-on-the-dukascopy-demo-account \
//!   cargo test -p vike-dukascopy --test integration -- --ignored --nocapture --test-threads=1 dukascopy_restore_smoke::
//! ```
//!
//! **Demo account #8 ONLY, never #7** (the owner's word: #7 stays off): `DUKASCOPY_SMOKE_ACCOUNT_ID=8` is the store row
//! `super::live_config_by_id` reads, whatever its `active` flag. ⚠ ONE JForex login per account: run it only while no
//! gatewayhub holds #8's sidecar (`vike-trader account deactivate --id 8` first, `account activate --id 8` after), one
//! test at a time (`--test-threads=1`), in the FX window (Sunday 22:00 to Friday 22:00 UTC: every case reads a live quote
//! first and places nothing without one). The jar and the JVM are release assets, resolved by `super::live_tools` under
//! the project `VIKE_SETTINGS_DIR` names: `/var/lib/vike/bin/jforex/jforex-bridge.jar` and
//! `/var/lib/vike/bin/jre/` (a set `JAVA_HOME` or `JFOREX_BRIDGE_JAR` would win, hence `env -u`). The jar
//! must announce `recon` and `adopt`, and `take-profit` for the third case. Orders go to the exec client directly and the
//! engine only cancels, so no conversion rate is judged here (#8's CHF ledger matters to the node's opening orders, not
//! to these).
//!
//! The three cases (spec section 4's dukascopy row), each its own test:
//! 1. `dukascopy_restore_adopts_a_resting_order_and_the_engine_cancels_it`: ONE buy limit of 1000 EURUSD at 80% of the
//!    bid (it cannot fill) through sidecar session 1; session 1 ends (the "restart"); a fresh sidecar's `recon` answer
//!    names it, the planner adopts it and not a ghost, the engine over the fresh client re-registers it, the diff raises
//!    nothing, the engine's cancel ends it, folded `Canceled`, gone at the venue.
//! 2. `dukascopy_restore_lists_a_resting_order_on_every_read_for_the_quiet_span`: the same far limit, read through the
//!    fresh client's order report every `READ_EVERY` for at least `vike_execution::recon::RESTORE_MIN_QUIET_SPAN_MS` (ten
//!    minutes, the shortest span silence may become proof over): listed on EVERY read, never absent (the row's open fact,
//!    `engine.getOrders()` completeness); then cancelled. It takes over ten minutes.
//! 3. `dukascopy_restore_holds_a_take_profit_the_fresh_report_cannot_list`: TRADES. Gated by `DUKASCOPY_STOP_PROBE` (the
//!    stop probes' token: it opens the same 1000 USDJPY). It first asks the venue that USDJPY is flat
//!    (`StopProbe::assert_flat`, so the take-profit and the close can land on no order but ours), buys 1000 USDJPY at
//!    market (it FILLS) and puts a reduce-only take-profit SELL limit at 120% of the bid on it. After the restart the
//!    fresh client's report does not list the take-profit (a fresh client knows no protection), and the planner given its
//!    ref with `reduce_only` and `RESTORE_QUIET_PASSES` quiet passes HOLDS it (`unproven`, never `gone`) while the same
//!    ref without `reduce_only` is gone. Then the take-profit is taken over at its price and cancelled, the long is closed
//!    by a market SELL of 1000, and the venue is asked again that USDJPY is flat.
//!
//! Every path cancels what it placed and closes what it opened: session 1's guard until the restart, session 2's from its
//! login on (`TriggerProbe`'s and `StopProbe`'s `Drop`, and `RestoreProbe` for the engine case). ⚠ A run killed from
//! outside, or a second login that fails, leaves it at the venue: in the Dukascopy platform cancel the far EURUSD buy
//! limit whose label starts `vrst`, and close the 1000 USDJPY long whose label starts `vrstb` (its take-profit goes with
//! it).

use std::time::{Duration, Instant};

use vike_bridge_core::smoke::{adopts, is_gone, plan_pass, restored_limit, wait_until_gone};
use vike_dukascopy::ExecutionClientDukascopy;
use vike_execution::recon::{
    RESTORE_MIN_QUIET_SPAN_MS, RESTORE_QUIET_PASSES, ReconcileClient, ReconcileDivergence,
    RestoredOrderRef, diff,
};
use vike_execution::{
    Account, BalanceMode, Engine, EventBusOutbox, EventHandler, ExecutionClient, RestoredOrder,
};
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderStatus, RiskLimits, Venue, now_ms};
use vike_order_sessions::test_support::{key, table};
use vike_risk::RiskGate;

use super::{
    TriggerProbe, eurusd_grid, order, stop_probe_say, stop_probe_start, trigger_probe_start,
    usdjpy_order,
};

/// The far limit's symbol (`super::order`'s).
const SYMBOL: &str = "EURUSD";
/// The third case's position.
const POSITION_SYMBOL: &str = "USDJPY";
/// How often the listing case reads the venue.
const READ_EVERY: Duration = Duration::from_secs(5);

/// A reduce-only SELL limit of 1000 USDJPY at `price`: the native take-profit of the long it faces.
fn usdjpy_take_profit(order_client_id: &str, price: f64) -> OrderRequest {
    let mut req = usdjpy_order(order_client_id, -1, "limit");
    req.price = Some(price);
    req.reduce_only = true;
    req
}

/// Session 1 rests ONE buy limit of 1000 EURUSD at 80% of the bid (it cannot fill) and ends, the venue keeping it (the
/// "restart"); a FRESH sidecar logs in, and its guard owns the order from then on. Returns session 2's probe, the order
/// client id and the venue order id the accept carried; `None` (skip) without the account number or its credentials.
fn restore_probe_rest_and_restart() -> Option<(TriggerProbe, String, String)> {
    let (mut first, bus) = trigger_probe_start()?;
    let tick = bus
        .fresh_tick(SYMBOL, Duration::from_secs(30))
        .unwrap_or_else(|why| panic!("RESTORE: no live EURUSD quote (is the market open?): {why}"));
    let order_client_id = format!("rst{}", now_ms());
    let price = eurusd_grid(tick.bid * 0.8);
    let venue_order_id = first
        .place(&order(&order_client_id, 1, "limit", Some(price)))
        .unwrap_or_else(|why| panic!("RESTORE: the far limit was refused: {why:?}"));
    tracing::info!(target: "vike_dukascopy", %order_client_id, %venue_order_id, price, bid = tick.bid, "RESTORE: session 1 rests the far limit");
    let resting = std::mem::take(&mut first.resting); // the venue keeps it: session 1's guard must not cancel it
    drop(first);
    let (mut again, _bus) = trigger_probe_start().expect("the second session (same environment)");
    again.resting = resting; // from here session 2's guard cancels it
    Some((again, order_client_id, venue_order_id))
}

/// **Session 2 as the restore drives it**: the FRESH engine over the fresh client (the account's one login) and the probe
/// that keeps the client's ingest lane and the order that may still rest. On drop the client goes back to the probe, whose
/// own guard cancels what may still rest and detaches.
struct RestoreProbe {
    engine: Option<Engine<ExecutionClientDukascopy>>,
    probe: TriggerProbe,
}

impl Drop for RestoreProbe {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.take() {
            self.probe.client = Some(engine.client);
        }
    }
}

#[test]
#[ignore = "network + demo creds + the jar + DUKASCOPY_SMOKE_ACCOUNT_ID; PLACES ONE REAL DEMO ORDER (see module doc)"]
fn dukascopy_restore_adopts_a_resting_order_and_the_engine_cancels_it() {
    let Some((mut probe, order_client_id, venue_order_id)) = restore_probe_rest_and_restart()
    else {
        return;
    };
    let client = probe.client.take().expect("session 2's client");
    let recon = client.recon_client();
    let mut session = RestoreProbe {
        engine: Some(Engine::new(
            Account::new(1.0, Venue::Dukascopy, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            client,
            Venue::Dukascopy,
            SYMBOL,
        )),
        probe,
    };
    let engine = session.engine.as_mut().expect("the engine lives until the guard drops");
    engine.share_sessions(table()); // the one table the client keys its orders and reports in

    // --- the fresh sidecar's answer, the planner ---------------------------------------------------
    let ghost = format!("rstghost{}", now_ms());
    let restored = [
        restored_limit(&order_client_id, "dukascopy", SYMBOL),
        restored_limit(&ghost, "dukascopy", SYMBOL),
    ];
    let (plan, orders) = plan_pass(&recon, "dukascopy", SYMBOL, &restored);
    let named =
        orders.iter().find(|o| o.order_client_id == Some(key(&order_client_id))).unwrap_or_else(
            || panic!("the fresh sidecar must name {order_client_id} by its label: {orders:?}"),
        );
    assert_eq!(named.venue_order_id.as_str(), venue_order_id, "the accept's venue order id");
    assert!(adopts(&plan, &order_client_id), "the resting order must be ADOPTED: {plan:?}");
    assert_eq!(plan.adopt.len(), 1, "only the real order is adopted: {plan:?}");
    assert!(is_gone(&plan, &ghost), "an order the venue never had is not kept alive: {plan:?}");
    assert!(plan.filled_while_down.is_empty(), "nothing filled: {plan:?}");

    // --- the FRESH engine, taught as vike-core's pass teaches it ------------------------------------
    let announced: Vec<_> = plan.adopt.iter().filter_map(RestoredOrder::of_report).collect();
    engine.client.adopt_restored(&announced, &table());
    assert_eq!(engine.reregister_orders(&plan.adopt), 1, "one order re-registered");
    let adopted = &engine.registry[&key(&order_client_id)];
    assert!(adopted.status.is_live(), "restored live: {:?}", adopted.status);
    assert!(adopted.venue_order_id.is_some(), "the venue order id came across");
    assert_eq!((adopted.request.side, adopted.request.qty), (1, 1000.0), "the venue's terms");
    let local = engine.local_view();
    let held: Vec<_> = diff(&orders, &[], &[], &local.as_view(), None)
        .into_iter()
        .filter(|d| {
            matches!(d, ReconcileDivergence::UnknownOrder(o) if o.order_client_id == Some(key(&order_client_id)))
        })
        .collect();
    assert!(held.is_empty(), "an adopted order raises no UnknownOrder: {held:?}");

    // --- the engine's own cancel through the fresh client, folded, and gone at the venue ------------
    assert!(
        engine.cancel_order(engine.registry.sessions().parse(order_client_id.as_str())),
        "the registry holds it, so the engine sends the cancel"
    );
    let until = Instant::now() + Duration::from_secs(60);
    let canceled = loop {
        assert!(Instant::now() < until, "no answer to the engine's cancel within 60 s");
        let Some(event) = session.probe.next(5) else { continue };
        if matches!(&event, Event::OrderCanceled(c) if c.order_client_id == key(&order_client_id))
            || matches!(&event, Event::OrderCancelRejected(r) if r.order_client_id == key(&order_client_id))
        {
            break event;
        }
    };
    engine.on_event(&canceled, &mut EventBusOutbox::default());
    assert_eq!(
        engine.registry[&key(&order_client_id)].status,
        OrderStatus::Canceled,
        "the engine's cancel of an adopted order must reach the venue: {canceled:?}"
    );
    wait_until_gone(&recon, "dukascopy", SYMBOL, &restored, &order_client_id);
    session.probe.resting.retain(|o| o.as_str() != order_client_id);
    tracing::info!(target: "vike_dukascopy", "restore smoke green: placed -> named by its label after a sidecar restart -> adopted -> re-registered -> engine cancel -> gone at venue -> folded Canceled");
}

#[test]
#[ignore = "network + demo creds + the jar + DUKASCOPY_SMOKE_ACCOUNT_ID; PLACES ONE REAL DEMO ORDER; over ten minutes (see module doc)"]
fn dukascopy_restore_lists_a_resting_order_on_every_read_for_the_quiet_span() {
    let Some((mut probe, order_client_id, _)) = restore_probe_rest_and_restart() else {
        return;
    };
    let recon = probe.client().recon_client();
    let span = Duration::from_millis(RESTORE_MIN_QUIET_SPAN_MS.unsigned_abs());
    let started = Instant::now();
    let mut reads = 0u32;
    loop {
        let orders = recon
            .fetch_order_status_reports(0)
            .unwrap_or_else(|why| panic!("RESTORE: read {} failed: {why}", reads + 1));
        reads += 1;
        assert!(
            orders
                .iter()
                .any(|o| o.order_client_id == Some(key(&order_client_id)) && o.status.is_live()),
            "LISTING INCOMPLETE: read {reads}, {} s after the restart, does not list the resting {order_client_id}: {orders:?}",
            started.elapsed().as_secs()
        );
        if started.elapsed() >= span {
            break;
        }
        std::thread::sleep(READ_EVERY);
    }
    probe.cancel_all();
    let restored = [restored_limit(&order_client_id, "dukascopy", SYMBOL)];
    wait_until_gone(&recon, "dukascopy", SYMBOL, &restored, &order_client_id);
    tracing::info!(target: "vike_dukascopy", reads, secs = started.elapsed().as_secs(), "restore listing green: the fresh sidecar listed the resting order on every read for the whole quiet span, never absent -> cancelled -> gone");
}

#[test]
#[ignore = "network + demo creds + a jar announcing take-profit + DUKASCOPY_STOP_PROBE + DUKASCOPY_SMOKE_ACCOUNT_ID; PLACES REAL DEMO ORDERS (opens and closes 1000 USDJPY)"]
fn dukascopy_restore_holds_a_take_profit_the_fresh_report_cannot_list() {
    let Some((mut first, bus)) = stop_probe_start() else { return };
    first.assert_flat(); // the take-profit and the close land on the oldest facing USDJPY orders: ours alone
    let entry = format!("rstb{}", now_ms());
    first.client().submit(&usdjpy_order(&entry, 1, "market"), &table()).unwrap();
    let entry_price = first.await_filled(&entry, 90).unwrap_or_else(|why| {
        panic!("RESTORE: the entry did not fill ({why}): is the market open?")
    });
    first.long_open = true;
    let tick = bus
        .fresh_tick(POSITION_SYMBOL, Duration::from_secs(30))
        .unwrap_or_else(|why| panic!("RESTORE: no live USDJPY quote: {why}"));
    let price = ((tick.bid * 1.2) * 1000.0).round() / 1000.0; // a tenth of a pip
    let tp = format!("rstt{}", now_ms());
    first.stop_order_client_id = Some(tp.clone()); // from the submit on, the venue may hold the take-profit
    if let Err(why) = first.submit_and_await_accept(&usdjpy_take_profit(&tp, price), 60) {
        first.stop_order_client_id = None;
        panic!("RESTORE: the take-profit was REFUSED, in the venue's words: {why}");
    }
    stop_probe_say(&format!("long 1000 USDJPY at {entry_price}, take-profit {tp} at {price}"));
    let reported = first
        .client()
        .recon_client()
        .fetch_order_status_reports(0)
        .expect("session 1's recon read");
    assert!(
        reported.iter().any(|o| o.order_client_id == Some(key(&tp))),
        "the client that sent it reports the take-profit: {reported:?}"
    );

    // --- the restart: the venue keeps the long and its take-profit, session 1's guard touches neither
    first.stop_order_client_id = None;
    first.long_open = false;
    first.client.take().expect("the client").detach();
    drop(first);
    let (mut again, _bus) = stop_probe_start().expect("the second session (same environment)");
    again.long_open = true; // from here session 2's guard closes the long, and its take-profit with it
    again.stop_order_client_id = Some(tp.clone());

    // --- the fresh client cannot list it, and the planner holds it ----------------------------------
    let recon = again.client().recon_client();
    let held = RestoredOrderRef {
        reduce_only: true,
        quiet_passes: RESTORE_QUIET_PASSES,
        ..restored_limit(&tp, "dukascopy", POSITION_SYMBOL)
    };
    let twin = format!("rstw{}", now_ms());
    let unheld = RestoredOrderRef {
        order_client_id: twin.as_str().into(),
        reduce_only: false,
        ..held.clone()
    };
    let (plan, orders) = plan_pass(&recon, "dukascopy", POSITION_SYMBOL, &[held, unheld]);
    assert!(
        orders.iter().all(|o| o.order_client_id != Some(key(&tp))),
        "a fresh client knows no protection: the take-profit is ABSENT from its report: {orders:?}"
    );
    assert!(
        plan.unproven.iter().any(|r| r.order_client_id == tp.as_str()),
        "the absent take-profit is HELD: {plan:?}"
    );
    assert!(
        !plan.gone.iter().any(|r| r.order_client_id == tp.as_str()) && !adopts(&plan, &tp),
        "never gone by silence: {plan:?}"
    );
    assert!(
        plan.gone.iter().any(|r| r.order_client_id == twin.as_str()),
        "the same absent ref without reduce_only IS gone after the quiet passes: {plan:?}"
    );

    // --- the take-profit taken over at its price and cancelled, the long closed ---------------------
    let taken = format!("rstk{}", now_ms());
    again.stop_order_client_id = Some(taken.clone());
    if let Err(why) = again.submit_and_await_accept(&usdjpy_take_profit(&taken, price), 60) {
        again.stop_order_client_id = None;
        stop_probe_say(&format!(
            "the take-over was refused ({why}): the close takes the take-profit with its order"
        ));
    }
    again.unwind(); // cancels the taken-over take-profit, then closes the long
    again.assert_flat();
    tracing::info!(target: "vike_dukascopy", "restore take-profit green: reported by its own client -> absent after a sidecar restart -> HELD by the planner (its plain twin gone) -> taken over, cancelled, closed, flat");
}
