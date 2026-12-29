//! Restore-into-registry LIVE sandbox smoke (the proof `vike_venues::venue_restore`'s alpaca row waits for): an order a
//! PREVIOUS session left resting on the Broker SANDBOX account is listed under our `client_order_id` by a FRESH
//! `ReconcileClientAlpaca`, planned as ADOPT by `vike_execution::recon::plan_restore` (a made-up ghost id beside it is
//! not), taught to a FRESH exec client exactly as vike-core's pass teaches one
//! (`crates/vike-core/src/runtime/cold/restore.rs`'s `restore_adopt`: `RestoredOrder::of_report` into
//! `ExecutionClient::adopt_restored`, whose hook here fills `submitted_symbols`,
//! `crates/bridges/alpaca/src/execution/mod.rs`'s `with_submitted_symbols`), put into a FRESH `Engine` with
//! `reregister_orders`, raises nothing in the diff, and is then cancelled THROUGH that engine by a client that never saw
//! it (the bridge looks the venue id up by our id, `crates/bridges/alpaca/src/execution/mod.rs`'s `VenueRestAlpaca`).
//! The stream's `canceled` folds the registry entry to `Canceled`, and GONE is the terminal row: the order read is
//! `status=all` (`crates/bridges/alpaca/src/reconcile/mod.rs`'s `read_order_pages`), so a `canceled` row is the proof.
//!
//!     env VIKE_SETTINGS_DIR=<settings dir> VIKE_NO_LIVE_KEYS=true cargo test -p vike-alpaca --test alpaca_restore_smoke \
//!         -- --ignored --nocapture alpaca_restore_adopts_a_resting_order_and_the_engine_cancels_it
//!
//! ORDER-PLACING (sandbox): one GTC LIMIT BUY of 1 whole share of `AAPL` at $1.00, nowhere near any price, so it cannot
//! fill (the `partial_fill` semantics are not live-proven, `crates/bridges/alpaca/CLAUDE.md`). Absent credentials skip it.
//! A panic or a failed assertion still cancels it (`Cleanup`, by our id at the venue); a run killed from outside leaves
//! it resting: cancel the `vtrestore…` order on the sandbox account by hand (the Broker dashboard, or
//! `DELETE /v1/trading/accounts/{account}/orders/{id}`).
//!
//! THE ACCOUNT: the store's alpaca demo row, which the node keeps INACTIVE (alpaca is switched off), and
//! `credentials_for` reads active rows only (`crates/vike-secrets/src/account_directory.rs`'s `account_row`), so asking
//! only that would always skip. [`demo_config`] takes the active default demo row when there is one, else THE one
//! unlabelled alpaca demo row, active or not, and skips when there are several (a smoke that trades never guesses an
//! account). It never activates the row: nothing else trades or reconciles it while it is off.
//!
//! PRECONDITIONS: a funded sandbox account (the order needs $1 of buying power) and the kept row `AAPL` (held in-process,
//! `common::kept_rows`). Market hours do NOT matter: outside them Alpaca takes a GTC order and queues it (`accepted` /
//! `pending_new`, `new` only at the open); the POST's 2xx answer is this bridge's `OrderAccepted` whatever that status
//! (`crates/bridges/alpaca/src/execution/event_mapper.rs`'s `map_order_response`), and the reconcile read counts all
//! three live (`crates/bridges/alpaca/src/reconcile/mod.rs`'s `ORDER_STATUS`), so the proof runs on a weekend unchanged.

mod common;
use common::kept_rows;

use std::sync::Arc;
use std::time::Duration;

use vike_alpaca::{AlpacaConfig, AlpacaTransport, TokenSource, load_alpaca_config_from};
use vike_bridge_core::smoke::{adopts, is_gone, plan_pass, restored_limit, wait_until_gone};
use vike_execution::recon::{ReconcileDivergence, diff};
use vike_execution::{
    Account, BalanceMode, Engine, EventBusOutbox, EventHandler, ExecutionClient, Ingest,
    RestoredOrder, event_channel,
};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::{AccountTier, OrderRequest, OrderStatus, RiskLimits, TimeInForce, Venue, now_ms};
use vike_order_sessions::test_support::{key, table};
use vike_risk::RiskGate;

const SYMBOL: &str = "AAPL";

/// The sandbox account's config (the module doc's THE ACCOUNT): the active default demo row, else the one unlabelled
/// alpaca demo row, active or not; `None` (the smoke skips) when there is no such row or several.
fn demo_config() -> Option<AlpacaConfig> {
    // Orders and reads name the user name's kept-row spelling; this process reads no project folder.
    kept_rows::hold_kept_rows();
    let dir = vike_secrets::smoke_directory();
    let urls = vike_venues::venue_urls::VenueUrls::seed("alpaca");
    let active = dir.credentials_for("alpaca", &AccountLabel::Default, AccountTier::Demo);
    let config = match load_alpaca_config_from(AccountTier::Demo, &active, &urls) {
        Some(config) => config,
        None => {
            let id = {
                let rows = dir.rows()?.ok()?.known()?;
                let mut demo = rows.iter().filter(|r| {
                    r.venue == "alpaca" && r.tier == AccountTier::Demo && r.label.is_none()
                });
                let first = demo.next()?.id;
                demo.next().is_none().then_some(first)?
            };
            let book = dir.credentials()?.ok()?;
            load_alpaca_config_from(AccountTier::Demo, &book.view("alpaca", Some(id)), &urls)?
        }
    };
    Some(config.expect("the seed's sandbox rows"))
}

/// Cancels the order client id AT THE VENUE when dropped (looked up by our id, as the bridge's cancel does), so no
/// failure path leaves it resting. An order already gone (`404` on the lookup, `422` on the cancel) is the good case,
/// only logged. It never sends a cancel without an order id: the bare orders path cancels the whole account.
struct Cleanup<'a> {
    config: &'a AlpacaConfig,
    order_client_id: &'a str,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let c = self.config;
        let rest = AlpacaTransport::new(Arc::new(TokenSource::new(
            c.client_id.expose().clone(),
            c.client_secret.expose().clone(),
            c.hosts.authx.to_string(),
        )));
        let orders = format!("/v1/trading/accounts/{}/orders", c.account_id);
        let lookup = format!("client_order_id={}", self.order_client_id);
        let id = match rest.get(&c.hosts.broker, &format!("{orders}:by_client_order_id"), &lookup) {
            Ok(order) => order.get("id").and_then(|i| i.as_str()).map(str::to_string),
            Err(e) if e.status == 404 => {
                tracing::info!(target: "vike_alpaca::smoke", order_client_id = self.order_client_id, error = %e, "cleanup: nothing to cancel");
                return;
            }
            Err(e) => {
                tracing::error!(target: "vike_alpaca::smoke", order_client_id = self.order_client_id, error = %e, "CLEANUP FAILED: cancel the demo order by hand");
                return;
            }
        };
        let Some(id) = id.filter(|id| !id.is_empty()) else {
            tracing::error!(target: "vike_alpaca::smoke", order_client_id = self.order_client_id, "CLEANUP FAILED: the lookup named no order id; cancel the demo order by hand");
            return;
        };
        match rest.delete(&c.hosts.broker, &format!("{orders}/{id}")) {
            Ok(_) => {
                tracing::info!(target: "vike_alpaca::smoke", order_client_id = self.order_client_id, "cleanup: cancel sent")
            }
            Err(e) if e.status == 422 => {
                tracing::info!(target: "vike_alpaca::smoke", order_client_id = self.order_client_id, error = %e, "cleanup: already ended")
            }
            Err(e) => {
                tracing::error!(target: "vike_alpaca::smoke", order_client_id = self.order_client_id, error = %e, "CLEANUP FAILED: cancel the demo order by hand")
            }
        }
    }
}

/// The first venue event on `rx` that `pred` matches within 30 s; panics with what it waited for otherwise.
fn wait_for(
    rx: &mut tokio::sync::mpsc::Receiver<Ingest>,
    mut pred: impl FnMut(&Event) -> bool,
) -> Event {
    let mut seen = None;
    vike_log::poll::wait_until(Duration::from_secs(30), || {
        while let Ok(ingest) = rx.try_recv() {
            if let Some(event) = ingest.into_venue_event()
                && pred(&event)
            {
                seen = Some(event);
                return true;
            }
        }
        false
    });
    seen.expect("the sandbox answered within 30 s")
}

/// Whether `event` is an answer the smoke waits for (`OrderAccepted`, `OrderRejected`, `OrderCanceled`,
/// `OrderCancelRejected`) naming `order_client_id`.
fn names(event: &Event, order_client_id: &str) -> bool {
    let id = key(order_client_id);
    match event {
        Event::OrderAccepted(e) => e.order_client_id == id,
        Event::OrderRejected(e) => e.order_client_id == id,
        Event::OrderCanceled(e) => e.order_client_id == id,
        Event::OrderCancelRejected(e) => e.order_client_id == id,
        _ => false,
    }
}

#[test]
#[ignore = "live sandbox; a demo alpaca account's credentials: places and cancels a non-filling order (see module doc)"]
fn alpaca_restore_adopts_a_resting_order_and_the_engine_cancels_it() {
    vike_log::test_init();
    let Some(config) = demo_config() else {
        tracing::warn!(target: "vike_alpaca::smoke", "SKIP: alpaca demo (sandbox) account credentials absent");
        return;
    };
    // The smoke states its price on whole cents itself: the lent grid steps nothing.
    let grids = || Some(vike_bridge_core::grid_cell::lender_of(Default::default()));

    // --- 1. the "previous session": a far resting LIMIT BUY, and then the process is gone ----------
    let order_client_id = format!("vtrestore{}", now_ms() % 100_000_000);
    let ghost = format!("vtrestoreghost{}", now_ms() % 100_000_000);
    let (events, mut rx) = event_channel(64);
    let mut previous = vike_alpaca::execution::spawn(config.clone(), events, table(), grids());
    previous
        .submit(
            &OrderRequest {
                order_client_id: key(&order_client_id),
                venue: Venue::Alpaca,
                symbol: SYMBOL.into(),
                side: 1,
                qty: 1.0,
                order_type: vike_model::OrderType::Limit,
                price: Some(1.00),
                time_in_force: TimeInForce::Gtc,
                timestamp: now_ms(),
                ..Default::default()
            },
            &table(),
        )
        .expect("a key the table gave");
    // From here on the order may be resting (an answer lost after the POST included): the guard cancels it on every exit.
    let _cleanup = Cleanup { config: &config, order_client_id: &order_client_id };
    let answer = wait_for(&mut rx, |event| names(event, &order_client_id));
    let Event::OrderAccepted(accepted) = &answer else {
        panic!("the sandbox refused the order: {answer:?}")
    };
    let venue_order_id =
        accepted.venue_order_id.clone().expect("the accept carries Alpaca's order id");
    drop(previous);

    // --- 2. the restart: a fresh exec client (up before the first pass, as a node's is, so its event stream is open
    // when the engine cancels), the real recon client, the planner ----------------------------------
    let (events, mut rx) = event_channel(64);
    let fresh = vike_alpaca::execution::spawn(config.clone(), events, table(), grids());
    let recon =
        vike_alpaca::recon_client(&config, SYMBOL, &table()).expect("recon_client is always Some");
    let restored = [
        restored_limit(&order_client_id, "alpaca", SYMBOL),
        restored_limit(&ghost, "alpaca", SYMBOL),
    ];
    let (plan, orders) = plan_pass(&*recon, "alpaca", SYMBOL, &restored);
    assert!(
        adopts(&plan, &order_client_id),
        "the resting order client id must be ADOPTED: {plan:?}"
    );
    assert_eq!(plan.adopt.len(), 1, "only the real order client id is adopted: {plan:?}");
    let report = &plan.adopt[0];
    assert!(report.status.is_live(), "an adopted report is live: {report:?}");
    assert_eq!(report.venue_order_id, venue_order_id, "the row is the order the accept named");
    assert!(
        is_gone(&plan, &ghost),
        "an order client id the venue never had is not adopted: {plan:?}"
    );
    assert!(plan.filled_while_down.is_empty(), "nothing filled: {plan:?}");

    // --- 3. a FRESH engine over the client that has never seen the order, taught as the core's pass teaches -------
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Alpaca, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        fresh,
        Venue::Alpaca,
        SYMBOL,
    );
    engine.share_sessions(table()); // the one table the client was spawned on
    let taught: Vec<_> = plan.adopt.iter().filter_map(RestoredOrder::of_report).collect();
    assert_eq!(taught.len(), 1, "the adopted row names our order client id: {taught:?}");
    engine.client.adopt_restored(&taught, &table());
    assert_eq!(engine.reregister_orders(&plan.adopt), 1, "one order re-registered");
    let adopted = &engine.registry[&key(&order_client_id)];
    assert!(adopted.status.is_live(), "restored live: {:?}", adopted.status);
    assert_eq!(adopted.venue_order_id, Some(venue_order_id), "the venue order id came across");
    assert_eq!((adopted.request.side, adopted.request.qty), (1, 1.0), "the venue's terms");
    let local = engine.local_view();
    let held: Vec<_> = diff(&orders, &[], &[], &local.as_view(), None)
        .into_iter()
        .filter(|d| {
            matches!(d, ReconcileDivergence::UnknownOrder(o) if o.order_client_id == Some(key(&order_client_id)))
        })
        .collect();
    assert!(held.is_empty(), "an adopted order raises no UnknownOrder: {held:?}");

    // --- 4. the engine's own cancel, the venue's answer folded, and gone at the venue --------------
    assert!(
        engine.cancel_order(engine.registry.sessions().parse(order_client_id.as_str())),
        "the registry holds it, so the engine sends the cancel"
    );
    let canceled = wait_for(&mut rx, |event| {
        matches!(event, Event::OrderCanceled(_) | Event::OrderCancelRejected(_))
            && names(event, &order_client_id)
    });
    engine.on_event(&canceled, &mut EventBusOutbox::default());
    assert_eq!(
        engine.registry[&key(&order_client_id)].status,
        OrderStatus::Canceled,
        "the engine's cancel of an adopted order must reach the venue: {canceled:?}"
    );
    wait_until_gone(&*recon, "alpaca", SYMBOL, &restored, &order_client_id);

    engine.client.detach();
    tracing::info!(target: "vike_alpaca::smoke", "restore smoke green: placed -> adopted by client_order_id -> re-registered -> engine cancel (venue id looked up by our id) -> gone at venue (terminal row) -> folded Canceled");
}
