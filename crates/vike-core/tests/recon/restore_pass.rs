//! **Order restore through a real spawned core, two boots over one state directory.**
//!
//! Boot 1 mounts a strategy that rests ONE limit order labelled `q` (its id 1, the mount's first) and shuts
//! down WITHOUT cancelling it (`CoreConfig::cancel_orders_on_shutdown` is off by default), so the order is
//! "still on the venue" and the ownership file (`order_owners.jsonl`, decision 0113) remembers who owns it and
//! under which id (decision 0313). Boot 2 is a new core over the same directory with the same mount; the venue's
//! side of the story is a `Command::ReconcileReports` through the core's own command lane, exactly
//! what the reconcile manager sends after a SUCCESSFUL fetch. What the mount heard is read off a
//! shared recorder AFTER the core is joined: `shutdown_and_join` folds every message queued ahead
//! of it and runs the teardown delivery, so it is the barrier, and no test sleeps or polls for an
//! event that must NOT arrive.
//!
//! The venue gate is opened by hand (`CoreConfig::restore_venue_gate`): every row of
//! `vike_venues::venue_restore` is off until its demo smoke lands, so without it the hook is
//! inert by design. The white-box suite of the same hook is
//! `crates/vike-core/src/runtime/tests/restore.rs`.

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_model::test_support::key;

use vike_core::order_owners::OrderOwnerLog;
use vike_core::{CoreConfig, CoreHandle, LiveBroker, spawn_core};
use vike_execution::recon::{
    RESTORE_QUIET_PASSES, ReconcileBalanceTolerance, ReconcileMode, ReconcilePolicy,
};
use vike_execution::testing::RecordingClient;
use vike_execution::{Command, ReconcileReports};
use vike_marketdata::Bar;
use vike_model::events::{CancelCause, Event, OrderCanceled};
use vike_model::{
    OrderBroker, OrderEvent, OrderPlacement, OrderStatusReport, OrderStrategyId, Strategy,
};

use crate::kit::doubles::ModifiableClient;
use crate::kit::events::{binance_quote, ohlc_bar};
use crate::kit::handle::close_binance_bar;
use crate::scratch::Scratch;
use vike_core::testkit::mount_of;
use vike_execution::testing::engine_on;
use vike_execution::testing::said_notes_in;
use vike_model::SymbolId;

/// The core clock of both boots: ownership records are stamped with it and the boot's time-to-live
/// is measured back from it, so nothing ages out between the two boots.
const NOW: i64 = 1_700_000_000_000;

/// How a restored order the venue no longer holds ends, as the [`Quoter`] writes its kind (`Debug`): a `Canceled`
/// gone at the restart (`CancelCause::GoneAtRestart`).
const RESTORE_GONE: &str = "Canceled { cause: GoneAtRestart, error: None }";

/// What the mount heard through `on_order_event`: `(Debug of the kind, the order's id)`.
type Heard = Arc<Mutex<Vec<(String, Option<OrderStrategyId>)>>>;

/// The id of the one order boot 1 rests: the mount's first.
fn q_id() -> Option<OrderStrategyId> {
    OrderStrategyId::new(1)
}

/// Rests one buy labelled `q` on its first closed bar and records every lifecycle event it hears.
struct Quoter {
    placed: bool,
    heard: Heard,
}

impl Strategy<LiveBroker<'_>> for Quoter {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !self.placed {
            self.placed = true;
            broker.place(SymbolId::OWN, "q", 1, 1.0, OrderPlacement::Limit { price: 100.0 }, false);
        }
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        let id = event.order_strategy_id;
        self.heard.lock().unwrap().push((format!("{:?}", event.kind), id));
    }
}

/// One boot: a binance/BTCUSDT core with the [`Quoter`] mounted and the ownership file in `dir`.
fn boot(dir: &Scratch, heard: &Heard) -> CoreHandle {
    let strategy = Box::new(Quoter { placed: false, heard: Arc::clone(heard) });
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(|| NOW),
        strategy: Some(mount_of(vike_model::Venue::Binance, "BTCUSDT", "1m", strategy)),
        order_owners: Some(OrderOwnerLog::in_state_dir(dir)),
        restore_venue_gate: |_| true,
        ..CoreConfig::default()
    };
    spawn_core(engine_on(Venue::Binance, "BTCUSDT", RecordingClient::default()), config)
}

/// Boot 1: rest the order, shut down without cancelling it, and return its order client id.
fn rest_one_order(dir: &Scratch) -> String {
    let handle = boot(dir, &Heard::default());
    let cell = handle.snapshot_cell();
    close_binance_bar(&handle, "BTCUSDT", ohlc_bar(60_000, 100.0, 101.0, 99.0, 100.0));
    handle.shutdown_and_join();
    let snap = cell.load_full();
    assert_eq!(snap.orders.len(), 1, "boot 1 rested exactly one order");
    snap.order_sessions.render(snap.orders[0].order_client_id).as_str().to_owned()
}

/// The venue's open-order row for `order_client_id`.
fn report(order_client_id: &str, status: vike_model::OrderStatus) -> OrderStatusReport {
    OrderStatusReport {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        venue_order_id: "v-1".into(),
        order_client_id: Some(key(order_client_id)),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

/// One successful pass over the venue's `orders`, as the reconcile manager builds it for a venue's
/// sole account (`route_key: None`).
fn pass(orders: Vec<OrderStatusReport>) -> Command {
    pass_told(None, orders)
}

/// [`pass`] from a client that says it was told `admitted` (`None`: it keeps no list).
fn pass_told(admitted: Option<&[&str]>, orders: Vec<OrderStatusReport>) -> Command {
    Command::ReconcileReports(Box::new(ReconcileReports {
        admitted_symbols: admitted.map(|l| l.iter().map(ToString::to_string).collect()),
        lists_trigger_orders: false,
        venue: vike_model::Venue::Binance,
        since: 0,
        orders,
        fills: Vec::new(),
        positions: Vec::new(),
        policy: ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: ReconcileBalanceTolerance::default(),
        route_key: None,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }))
}

fn accepted_q() -> (String, Option<OrderStrategyId>) {
    ("Accepted".to_string(), q_id())
}

/// Send the silent passes that turn a restored order's SILENCE into a proof: the first finds it
/// absent and holds it UNPROVEN (the venue not listing an order proves nothing on its own), each of
/// the next [`RESTORE_QUIET_PASSES`] is a quiet pass (`since: 0` is an unbounded window, which always
/// counts), and the last declares it gone.
fn silence_until_proof(handle: &CoreHandle, admitted: Option<&[&str]>) {
    for _ in 0..=RESTORE_QUIET_PASSES {
        handle.send_command(pass_told(admitted, Vec::new()));
    }
}

/// **The headline.** The venue still has the order: after the pass the registry holds it live, the
/// mount heard `Accepted` under its id, a second pass changes nothing, and a REAL venue cancel that
/// arrives afterwards reaches the mount's `on_order_event` UNDER the id its place returned (the ownership
/// line's `oid`).
#[test]
fn a_resting_order_is_adopted_and_its_real_cancel_reaches_the_mount_under_its_id() {
    let dir = Scratch::reserved("vcr-restore-adopt");
    let order_client_id = rest_one_order(&dir);

    let heard = Heard::default();
    let handle = boot(&dir, &heard);
    let cell = handle.snapshot_cell();
    handle.send_command(pass(vec![report(&order_client_id, vike_model::OrderStatus::Accepted)]));
    handle.send_command(pass(vec![report(&order_client_id, vike_model::OrderStatus::Accepted)])); // a second pass: no-op
    handle
        .event_sender()
        .blocking_send(Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_model::test_support::key(order_client_id.as_str()),
            timestamp: 9,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }))
        .unwrap();
    handle.shutdown_and_join();

    let got = heard.lock().unwrap().clone();
    assert_eq!(got.len(), 2, "one Accepted and one Canceled, nothing twice: {got:?}");
    assert_eq!(got[0], accepted_q(), "the liveness confirmation, under its id: {got:?}");
    assert!(got[1].0.starts_with("Canceled"), "{got:?}");
    assert_eq!(got[1].1, q_id(), "the REAL cancel carries the restored id: {got:?}");

    let snap = cell.load_full();
    let adopted = snap.orders.iter().find(|o| o.order_client_id == key(&order_client_id));
    assert!(adopted.is_none_or(|o| !o.status.is_live()), "the cancel folded: {:?}", snap.orders);
    // the pass's notes: the restore ids whose line began `RESTORE {venue}`
    let pass: Vec<&str> = vike_core::NoteCoreRestoreId::ALL
        .into_iter()
        .filter(|id| id.template().starts_with("RESTORE {venue}"))
        .map(vike_core::NoteCoreRestoreId::word)
        .collect();
    let of_binance = |code: &&vike_errors::ErrorCode| {
        vike_execution::testing::param_text(code, "venue").as_deref() == Some("binance")
    };
    let notes = said_notes_in(&snap, &pass).iter().filter(of_binance).count();
    assert_eq!(notes, 1, "one note for the one pass that did something");
}

/// **Absent at the venue.** The order is not reported (it was cancelled or filled-and-gone while the
/// process was down; a venue-side cancel that RACED the restart is exactly this): the mount hears a
/// synthetic `Canceled` carrying the restore reason under its id, the registry never holds the
/// order, and the next boot has nothing to restore.
#[test]
fn an_order_absent_at_the_venue_is_canceled_to_its_mount_and_forgotten() {
    let dir = Scratch::reserved("vcr-restore-gone");
    let order_client_id = rest_one_order(&dir);

    let heard = Heard::default();
    let handle = boot(&dir, &heard);
    let cell = handle.snapshot_cell();
    handle.send_command(pass(Vec::new()));
    handle.shutdown_and_join();
    assert!(heard.lock().unwrap().is_empty(), "ONE silent pass proves nothing: it is held");

    // Boot 3 over the same file: the silence now spans the quiet passes, so the order is gone.
    let heard = Heard::default();
    let handle = boot(&dir, &heard);
    silence_until_proof(&handle, None);
    handle.shutdown_and_join();

    let got = heard.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.starts_with("Canceled"), "{got:?}");
    assert!(got[0].0.contains(RESTORE_GONE), "the cause rides the event: {got:?}");
    assert_eq!(got[0].1, q_id(), "stamped with the restored id: {got:?}");
    assert!(cell.load_full().orders.is_empty(), "a gone order is never adopted");

    // Boot 4: the file forgot the order, so nothing is told to anybody.
    let again = Heard::default();
    let handle = boot(&dir, &again);
    silence_until_proof(&handle, None);
    handle.shutdown_and_join();
    assert!(
        again.lock().unwrap().is_empty(),
        "{order_client_id} was forgotten: {:?}",
        again.lock().unwrap()
    );
}

/// **The venue reports the order closed** (its history row says `CANCELED`): a terminal report is
/// proof, so the mount hears the same synthetic `Canceled` and the order is not adopted.
#[test]
fn an_order_the_venue_reports_closed_is_canceled_to_its_mount() {
    let dir = Scratch::reserved("vcr-restore-closed");
    let order_client_id = rest_one_order(&dir);

    let heard = Heard::default();
    let handle = boot(&dir, &heard);
    let cell = handle.snapshot_cell();
    handle.send_command(pass(vec![report(&order_client_id, vike_model::OrderStatus::Canceled)]));
    handle.shutdown_and_join();

    let got = heard.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.contains(RESTORE_GONE) && got[0].1 == q_id(), "{got:?}");
    assert!(cell.load_full().orders.is_empty(), "not adopted");
}

/// One boot of a `SpreadMaker` mount over `dir`'s ownership file, on a venue client that accepts and
/// re-prices every order. No `state_dir` is set, so NO maker state is saved at teardown or loaded at
/// boot: a restarted maker comes up with `placed == false` on both sides, which is exactly the
/// state of a maker that placed its quote AFTER its last periodic state save and then crashed.
fn maker_boot(dir: &Scratch) -> CoreHandle {
    let config = CoreConfig {
        seed_cash: 1.0,
        clock: Box::new(|| NOW),
        strategy: Some(mount_of(
            vike_model::Venue::Binance,
            "BTCUSDT",
            "1m",
            Box::new(vike_strategy_lab::makers::spread_maker::SpreadMaker::new(1.0, 0.5)),
        )),
        order_owners: Some(OrderOwnerLog::in_state_dir(dir)),
        restore_venue_gate: |_| true,
        ..CoreConfig::default()
    };
    spawn_core(engine_on(Venue::Binance, "BTCUSDT", ModifiableClient::default()), config)
}

/// `binance_quote` moved to a 110.0 / 110.2 touch, so a re-price is visible in the order prices.
fn moved_quote(ts: i64) -> vike_execution::QuoteUpdate {
    let mut q = binance_quote(ts);
    q.quote.bid = 110.0;
    q.quote.ask = 110.2;
    q
}

/// **A maker that saved nothing quotes beside its restored quotes, and the core refuses neither**
/// (decision 0313, the owner's В1 (a): a strategy that must not double its orders keeps its ids in its
/// saved state). Boot 1's maker rests a bid and an ask and dies without a state save, so boot 2's maker
/// comes up unplaced and knows no id. Its first quote tick lands BEFORE the first reconcile pass and
/// places a NEW pair: an id names one order, so no place takes another order's address and nothing is
/// refused for it. The pass adopts the restored pair under its old ids (the ownership lines' `oid`), which
/// the maker ignores (it hears an order by an id it holds, and holds none of them); its next tick
/// re-prices its own pair. Four orders rest: the adopted pair untouched, the new pair at the moved touch.
#[test]
fn an_unplaced_maker_quotes_beside_its_restored_quotes_and_nothing_is_refused() {
    let dir = Scratch::reserved("vcr-restore-maker-adopts");
    let handle = maker_boot(&dir);
    let cell = handle.snapshot_cell();
    handle.tick_sender().quote(binance_quote(1)).unwrap();
    handle.shutdown_and_join();
    let first = cell.load_full();
    assert_eq!(first.orders.len(), 2, "boot 1 rested a bid and an ask: {:?}", first.orders);
    let text = |o: &vike_execution::OrderView| -> String {
        first.order_sessions.render(o.order_client_id).as_str().to_owned()
    };
    let mut originals: Vec<String> = first.orders.iter().map(|o| text(o)).collect();
    originals.sort();

    let handle = maker_boot(&dir);
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();
    ticks.quote(binance_quote(2)).unwrap(); // BEFORE the pass: a new pair, refused for nothing
    // The venue's rows carry each order's real side, as the engine's own record of boot 1 has it.
    let reports: Vec<_> = first
        .orders
        .iter()
        .map(|o| OrderStatusReport {
            side: o.side,
            ..report(&text(o), vike_model::OrderStatus::Accepted)
        })
        .collect();
    handle.send_command(pass(reports));
    ticks.quote(moved_quote(3)).unwrap(); // AFTER the pass: the maker re-prices its own pair
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(snap.fault.is_none(), "no fault: {:?}", snap.fault);
    let live: Vec<_> = snap.orders.iter().filter(|o| o.status.is_live()).collect();
    for original in &originals {
        assert!(
            live.iter().any(|o| o.order_client_id == key(original)),
            "the restored {original} is adopted, untouched: {:?}",
            snap.orders
        );
    }
    let fresh: Vec<_> = live.iter().filter(|o| !originals.contains(&text(o))).collect();
    assert_eq!(fresh.len(), 2, "the maker's own new pair beside it: {:?}", snap.orders);
    let mid = 0.5 * (110.0_f64 + 110.2);
    let bid = fresh.iter().find(|o| o.side == 1).expect("the new bid");
    let ask = fresh.iter().find(|o| o.side == -1).expect("the new ask");
    assert_eq!(bid.price.unwrap().to_bits(), (mid - 0.5).to_bits(), "its own bid was re-priced");
    assert_eq!(ask.price.unwrap().to_bits(), (mid + 0.5).to_bits(), "its own ask was re-priced");
}

// ---- an order on an ADMITTED symbol: the scope of a pass is what the client reads -------------------

/// The symbol boot 2 admits on demand (decision 0173) and boot 1's order is rewritten onto.
const ETH: &str = "ETHUSDT";

/// Boot 1 rests its order on `BTCUSDT`; this moves the ownership file's record of it onto [`ETH`], the
/// symbol a restart would find the order on had the previous run placed it on an admitted symbol (the
/// file is the only memory of WHAT an order was: `venue`, `symbol`, `account`, `oid`, its label).
fn move_the_record_onto_eth(dir: &Scratch) {
    let path = dir.join(vike_core::order_owners::ORDER_OWNERS_FILE);
    let text = std::fs::read_to_string(&path).expect("boot 1 wrote the ownership file");
    assert!(text.contains("\"symbol\":\"BTCUSDT\""), "precondition: {text}");
    std::fs::write(&path, text.replace("\"symbol\":\"BTCUSDT\"", "\"symbol\":\"ETHUSDT\""))
        .expect("rewrite");
}

/// A boot of the mount whose engine has admitted [`ETH`] (what the engine's own restore does from a
/// journal; this suite keeps none).
fn boot_with_eth_admitted(dir: &Scratch, heard: &Heard) -> CoreHandle {
    let handle = boot(dir, heard);
    handle.send_command(Command::AdmitSymbol(Box::new(vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key("binance"),
        symbol: ETH.into(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.01),
            lot_size: Some(0.001),
            ..Default::default()
        },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    })));
    handle
}

/// The venue's open-order row for `order_client_id` on [`ETH`].
fn eth_report(order_client_id: &str) -> OrderStatusReport {
    OrderStatusReport {
        symbol: ETH.into(),
        ..report(order_client_id, vike_model::OrderStatus::Accepted)
    }
}

/// **A process restart with the client not told: the order is NOT declared gone, and a later boot
/// whose client was told adopts it.** Before the fix the first pass read the venue's silence about
/// a symbol its client never fetched as "gone": the mount was told `Canceled`, the file forgot the
/// order, and it kept resting on the venue.
#[test]
fn an_order_on_an_admitted_symbol_the_client_was_not_told_about_survives_the_pass() {
    let dir = Scratch::reserved("vcr-restore-admitted-held");
    let order_client_id = rest_one_order(&dir);
    move_the_record_onto_eth(&dir);

    let heard = Heard::default();
    let handle = boot_with_eth_admitted(&dir, &heard);
    handle.send_command(pass_told(Some(&[]), Vec::new()));
    handle.shutdown_and_join();
    assert!(heard.lock().unwrap().is_empty(), "no phantom Canceled: {:?}", heard.lock().unwrap());

    // The next boot's client IS told, and lists the order: adopted, because the file still owns it.
    let heard = Heard::default();
    let handle = boot_with_eth_admitted(&dir, &heard);
    let cell = handle.snapshot_cell();
    handle.send_command(pass_told(Some(&[ETH]), vec![eth_report(&order_client_id)]));
    handle.shutdown_and_join();
    let got = heard.lock().unwrap().clone();
    assert_eq!(got, vec![accepted_q()], "adopted and confirmed to its mount: {got:?}");
    let snap = cell.load_full();
    assert!(
        snap.orders
            .iter()
            .any(|o| o.order_client_id == key(&order_client_id) && o.status.is_live()),
        "{:?}",
        snap.orders
    );
}

/// The same restart with the client told and the venue silent: gone, and the file forgets it.
#[test]
fn an_order_on_a_told_admitted_symbol_the_venue_does_not_list_is_still_gone() {
    let dir = Scratch::reserved("vcr-restore-admitted-gone");
    let _order_client_id = rest_one_order(&dir);
    move_the_record_onto_eth(&dir);

    let heard = Heard::default();
    let handle = boot_with_eth_admitted(&dir, &heard);
    silence_until_proof(&handle, Some(&[ETH]));
    handle.shutdown_and_join();
    let got = heard.lock().unwrap().clone();
    assert!(got.len() == 1 && got[0].0.contains(RESTORE_GONE), "{got:?}");

    let again = Heard::default();
    let handle = boot_with_eth_admitted(&dir, &again);
    silence_until_proof(&handle, Some(&[ETH]));
    handle.shutdown_and_join();
    assert!(again.lock().unwrap().is_empty(), "forgotten: {:?}", again.lock().unwrap());
}
