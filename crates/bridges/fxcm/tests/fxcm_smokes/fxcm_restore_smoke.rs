//! LIVE FXCM demo smoke of the RESTORE of a previous session's resting orders (RISK-3: the proof
//! `crates/vike-venues/src/venue_restore.rs`'s fxcm row waits for). An order a PREVIOUS PROCESS left resting is listed by a
//! fresh reconcile client with NO order client id (ForexConnect echoes none), named by the OrderID the ownership line holds
//! (`vike_execution::recon::name_by_venue_order_id`, which `vike_bridge_core::smoke::plan_pass` runs as vike-core's pass
//! does), planned as ADOPT, put into a FRESH `Engine` with `reregister_orders` (no `UnknownOrder` in the diff) and
//! cancelled THROUGH that engine by an exec client that never placed it, taught only as vike-core's pass teaches it
//! (`adopt_restored` with `vike_execution::RestoredOrder::of_report` of the plan's rows; the cancel is rebuilt by
//! `crates/bridges/fxcm/src/execution/restore.rs`'s `adopt_taught`). Then it is gone at the venue and folds `Canceled`.
//! Two cases, one test each:
//!
//! - (a) a resting ENTRY limit (`LE`): its cancel is rebuilt from the login's account id and the symbol's Offers row
//!   (`restored_entry`);
//! - (b) a reduce-only take-profit (`L`) bound to a one-lot trade the test opens itself: its cancel is rebuilt from the
//!   exits read (`ExitGroup::restored`); the test then closes EXACTLY that trade, by its id.
//!
//! ⚠ **The previous session runs in a PROCESS OF ITS OWN** (`previous_session`: this binary run again with an argument no
//! test is named, so alone it does nothing). The exec thread binds every OrderID it routes in a PROCESS-WIDE table the
//! reconcile listing reads (`crates/bridges/fxcm/src/execution/registry.rs`) and a dropped client leaves it there, so a
//! session dropped in this process would leave the row named and the join unproven. A new process is the restart of both
//! daemons, the case the boot restore is for.
//!
//! On a the CI box lane, the SDK staged by
//! `docs/ops/fxcm-forexconnect.md`'s "Step 1 — copy the SDK onto the CI box, then verify it":
//!
//! ```text
//! SDK=/var/lib/vike/vendor/fcsdk/linux
//! just the CI box <branch> env FCSDK_DIR=$SDK LD_LIBRARY_PATH=$SDK/lib VIKE_SETTINGS_DIR=/var/lib/vike/settings \
//!   VIKE_NO_LIVE_KEYS=true cargo test -p vike-fxcm --features fxcm --test fxcm_smokes \
//!   -- --ignored --nocapture --test-threads=1 fxcm_restore_smoke::
//! ```
//!
//! **PLACES REAL ORDERS on the demo account**, EUR/USD, one lot (1000 units) each: (a) a BUY entry limit with no price,
//! which the bridge rests 50 pips under the market (`RESTING_PIPS`, the resting limit `fxcm_live_smoke` cancels); (b) a
//! market BUY that opens one trade, a reduce-only SELL take-profit 100 pips above its fill, and the reduce-only market
//! SELL that closes that trade. Neither resting order can fill in the minutes a run takes. Every failure path cancels the
//! order and closes the trade (`Cleanup`: a fresh exec client taught the order, then a reduce-only market SELL); a run
//! killed from outside leaves them resting and open: the parent prints the previous session's output, so cancel that
//! `vtrestore...` OrderID and close that trade id on the demo account by hand (FXCM's own platform).
//!
//! Preconditions: FX OPEN (Sun 22:00 to Fri 22:00 UTC: a closed market's order permission reads Disabled, and the demo
//! refuses even a resting entry); for (b) a demo account holding NO EUR/USD trade (it refuses to start otherwise: the exit
//! binds, and the close closes, the oldest trade facing it); and the daemon's own FXCM account DEACTIVATED for the run
//! (`vike-trader account deactivate --id <N>`, reactivate after): the run opens up to three sessions of the demo login,
//! FXCM keeps one per login, and `common::demo_config` answers from THE one inactive demo row. Triple-gated like the other
//! `*_smoke.rs`: `#[ignore]`, a skip with no fxcm demo account in the store, a skip on a box whose shim did not load (a
//! skip is NOT a pass: look for `LOGIN OK`).

use std::process::Command;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::error::TryRecvError;
use vike_bridge_core::exec_actor::ExecutionClientActor;
use vike_bridge_core::smoke::{adopts, lifecycle_word, plan_pass, restored_limit, wait_until_gone};
use vike_execution::recon::{ReconcileDivergence, RestoredOrderRef, diff};
use vike_execution::{
    Account, BalanceMode, Engine, EventBusOutbox, EventHandler, ExecutionClient, Ingest,
    RestoredOrder, event_channel,
};
use vike_fxcm::{FxcmConfig, recon_client};
use vike_model::events::Event;
use vike_model::{
    OrderCancelIntent, OrderRequest, OrderStatus, OrderType, RiskLimits, Venue, now_ms,
};
use vike_order_sessions::test_support::{key, table};
use vike_risk::RiskGate;

use crate::common;

const SYMBOL: &str = "EURUSD";
/// ONE lot of EUR/USD on the demo is its base unit size, 1000 (measured).
const LOT: f64 = 1000.0;
/// How far above the opening fill case (b)'s take-profit rests: 100 pips.
const FAR: f64 = 0.0100;
/// How long a wait for the venue's answer runs: it may hold a fresh client's login and a first order's subscription.
const WAIT_SECS: u64 = 90;
/// The mark of each line the previous session prints for what it left at the venue, which the parent reads back.
const LEFT: &str = "PREVIOUS SESSION LEFT";
/// [`previous_session`] by its full name, as a run of this binary asks for it.
const PREVIOUS_SESSION: &str = "fxcm_restore_smoke::previous_session";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    /// (a) a resting entry limit.
    Entry,
    /// (b) a reduce-only take-profit on a trade the test opens.
    Exit,
}

impl Case {
    /// The argument that makes a run of [`previous_session`] place this case: a test-name filter no test has.
    fn argument(self) -> &'static str {
        match self {
            Case::Entry => "fxcm_restore_previous_session_rests_an_entry",
            Case::Exit => "fxcm_restore_previous_session_rests_an_exit",
        }
    }

    /// The resting order's side: a BUY entry, a SELL take-profit on the long.
    fn side(self) -> i32 {
        match self {
            Case::Entry => 1,
            Case::Exit => -1,
        }
    }

    /// What the bridge rebuilds the cancel from.
    fn rebuilt_from(self) -> &'static str {
        match self {
            Case::Entry => "the account and the Offers row",
            Case::Exit => "the exits read",
        }
    }
}

/// A price on EUR/USD's five-decimal grid.
fn grid(px: f64) -> f64 {
    (px * 1e5).round() / 1e5
}

fn order(
    order_client_id: &str,
    side: i32,
    order_type: OrderType,
    price: Option<f64>,
    reduce_only: bool,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::Fxcm,
        symbol: SYMBOL.into(),
        side,
        qty: LOT,
        order_type,
        price,
        reduce_only,
        timestamp: now_ms(),
        ..Default::default()
    }
}

/// Whether `e` is `order_client_id`'s lifecycle event named one of `words` (`lifecycle_word`'s).
fn answers(e: &Event, order_client_id: &str, words: &[&str]) -> bool {
    lifecycle_word(e).is_some_and(|(k, w)| k == key(order_client_id) && words.contains(&w))
}

/// The first event `pick` takes off the lane within `secs`, dropping the others; `None` on the deadline or a closed lane.
/// Never panics, unlike `common::next_event`: [`Cleanup`] waits with it inside `drop`, where a panic aborts the run.
fn wait_for(rx: &mut Receiver<Ingest>, secs: u64, pick: impl Fn(&Event) -> bool) -> Option<Event> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        match rx.try_recv() {
            Ok(Ingest::Event(event)) if pick(&event) => return Some(event),
            Ok(_) => {}
            Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => return None,
        }
    }
    None
}

/// Close `trade` by a reduce-only market SELL of its one lot through `client`: a close BY TRADE ID on this hedging account,
/// of the oldest long facing it (the account held no other trade of the symbol at the start), proven by the closing
/// fill's own id, `<trade>-close-<order>`. `Err` in words when it did not.
fn close_trade(
    client: &mut ExecutionClientActor,
    rx: &mut Receiver<Ingest>,
    trade: &str,
) -> Result<(), String> {
    let order_client_id = format!("vtrestoreclose{}", now_ms() % 100_000_000);
    client
        .submit(&order(&order_client_id, -1, OrderType::Market, None, true), &table())
        .map_err(str::to_string)?;
    let ended = |e: &Event| answers(e, &order_client_id, &["Filled", "Rejected", "Canceled"]);
    match wait_for(rx, WAIT_SECS, ended) {
        Some(Event::OrderFilled(f))
            if f.fill.trade_id.to_string().starts_with(&format!("{trade}-close-")) =>
        {
            Ok(())
        }
        other => Err(format!("the reduce-only SELL did not close trade {trade}: {other:?}")),
    }
}

/// What the previous session left at the venue, cancelled and closed when dropped unless the run got there itself: the
/// resting order through a fresh exec client taught it, then the trade, by [`close_trade`]. A cancel of an order already
/// gone is the good case and only logged.
struct Cleanup {
    config: FxcmConfig,
    /// `(order client id, OrderID)` of the resting order.
    order: Option<(String, String)>,
    /// The id of the trade case (b) opened.
    trade: Option<String>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.order.is_none() && self.trade.is_none() {
            return;
        }
        let (events, mut rx) = event_channel(64);
        let mut client = common::spawn_client(self.config.clone(), events);
        if let Some((order_client_id, order_id)) = self.order.take() {
            let taught = RestoredOrder {
                order_client_id: key(&order_client_id),
                symbol: SYMBOL.into(),
                venue_order_id: Some(order_id.as_str().into()),
            };
            client.adopt_restored(&[taught], &table());
            let answer = client
                .cancel(key(&order_client_id), &table(), OrderCancelIntent::Unspecified)
                .ok()
                .and_then(|()| {
                    wait_for(&mut rx, WAIT_SECS, |e| {
                        answers(e, &order_client_id, &["Canceled", "CancelRejected"])
                    })
                });
            match answer {
                Some(Event::OrderCanceled(_)) => tracing::info!(%order_id, "cleanup: cancelled"),
                other => tracing::error!(
                    %order_id, answer = ?other,
                    "CLEANUP: the cancel was not confirmed (an order already gone says so too): cancel the demo order by hand if it rests"
                ),
            }
        }
        if let Some(trade) = self.trade.take() {
            match close_trade(&mut client, &mut rx, &trade) {
                Ok(()) => tracing::info!(%trade, "cleanup: closed"),
                Err(why) => {
                    tracing::error!(%trade, %why, "CLEANUP FAILED: close the demo trade by hand")
                }
            }
        }
        client.detach();
    }
}

/// Run [`previous_session`] for `case` in a process of its own and read back what it left at the venue into `cleanup`
/// (armed before its outcome is judged, so a session that failed half way is still cleaned). Prints its output.
fn previous_session_in_a_process_of_its_own(case: Case, cleanup: &mut Cleanup) -> bool {
    let out = Command::new(std::env::current_exe().expect("this test binary"))
        .args(["--ignored", "--exact", "--nocapture", PREVIOUS_SESSION, case.argument()])
        .output()
        .expect("the previous session's process starts");
    let stdout = String::from_utf8_lossy(&out.stdout);
    println!(
        "--- the previous session ---\n{stdout}{}--- its end ---",
        String::from_utf8_lossy(&out.stderr)
    );
    for line in stdout.lines().filter_map(|l| l.split_once(LEFT).map(|(_, rest)| rest)) {
        let field = |name: &str| {
            line.split_whitespace().find_map(|w| w.strip_prefix(name)).map(str::to_string)
        };
        if let Some(trade) = field("trade_id=") {
            cleanup.trade = Some(trade);
        }
        if let (Some(c), Some(o)) = (field("order_client_id="), field("order_id=")) {
            cleanup.order = Some((c, o));
        }
    }
    out.status.success()
}

/// The PREVIOUS SESSION: places `case`'s order (and, for (b), first the trade it protects), prints what it left at the
/// venue and ends without cancelling anything. Run by [`restore_round_trip`] in a process of its own; alone, without
/// that test's argument, it does nothing.
#[test]
#[ignore = "the previous session of this module's restore smokes, which run it in a process of its own; alone it does nothing"]
fn previous_session() {
    let args: Vec<String> = std::env::args().collect();
    let Some(case) =
        [Case::Entry, Case::Exit].into_iter().find(|c| args.iter().any(|a| a == c.argument()))
    else {
        println!("nothing to do: only this module's restore smokes run the previous session");
        return;
    };
    vike_log::test_init();
    let config = common::demo_config().expect("the parent found the demo login");
    let (events, mut rx) = event_channel(64);
    let mut client = common::spawn_client(config, events);
    let mut rate = None;
    if case == Case::Exit {
        let buy = format!("vtrestoreopen{}", now_ms() % 100_000_000);
        client
            .submit(&order(&buy, 1, OrderType::Market, None, false), &table())
            .expect("a key the table gave");
        match wait_for(&mut rx, WAIT_SECS, |e| {
            answers(e, &buy, &["Filled", "Rejected", "Canceled"])
        }) {
            Some(Event::OrderFilled(f)) => {
                println!("{LEFT} trade_id={}", f.fill.trade_id);
                rate = Some(grid(f.fill.last_price + FAR));
            }
            other => panic!("the demo did not open the one-lot trade (FX open?): {other:?}"),
        }
    }
    let order_client_id = format!("vtrestore{}", now_ms() % 100_000_000);
    let resting = order(&order_client_id, case.side(), OrderType::Limit, rate, case == Case::Exit);
    client.submit(&resting, &table()).expect("a key the table gave");
    match wait_for(&mut rx, WAIT_SECS, |e| answers(e, &order_client_id, &["Accepted", "Rejected"]))
    {
        Some(Event::OrderAccepted(a)) => println!(
            "{LEFT} order_client_id={order_client_id} order_id={}",
            a.venue_order_id.as_ref().map_or("", |v| v.as_str())
        ),
        other => panic!("the demo did not accept the resting {case:?} (FX open?): {other:?}"),
    }
    client.detach();
}

/// The whole proof for `case`: the previous session in a process of its own, then the fresh reconcile client, the join,
/// the planner, a fresh engine over a fresh exec client, the engine's cancel, gone at the venue, folded.
fn restore_round_trip(case: Case) {
    vike_log::test_init();
    let Some(config) = common::demo_config() else {
        eprintln!("skip: no fxcm demo account credentials");
        return;
    };
    if !vike_fxcm::sdk_available() {
        eprintln!("skip: no ForexConnect shim on this box (NOT a pass)");
        return;
    }
    let recon = recon_client(&config, SYMBOL, &table()).expect(
        "the reconcile login failed (re-run with --nocapture: the session thread logs FXCM's words)",
    );
    println!("LOGIN OK (reconcile session)");
    if case == Case::Exit {
        let held = recon.fetch_fill_reports(0).expect("trades");
        assert!(held.is_empty(), "the demo account holds {SYMBOL} trades already: {held:?}");
    }

    // --- 1. the previous session, and then its process is gone (the restart) ------------------------
    let mut cleanup = Cleanup { config: config.clone(), order: None, trade: None };
    let ok = previous_session_in_a_process_of_its_own(case, &mut cleanup);
    assert!(ok, "the previous session failed (its output is above)");
    let (order_client_id, order_id) =
        cleanup.order.clone().expect("the previous session names the order it left");
    assert!(!order_id.is_empty(), "the accept carried no OrderID");
    let ghost = format!("vtrestoreghost{}", now_ms() % 100_000_000);

    // --- 2. the fresh listing names no order client id; the join and the planner adopt it -----------
    let raw = recon.fetch_order_status_reports(0).expect("the reconcile read of the orders");
    let row = raw
        .iter()
        .find(|o| o.venue_order_id.as_str() == order_id)
        .unwrap_or_else(|| panic!("the venue does not list {order_id} to a fresh client: {raw:?}"));
    assert_eq!(row.order_client_id, None, "nothing in this process names {order_id}: {row:?}");
    assert_eq!(row.price, None, "the report states no terms: {row:?}");
    println!("listed with no order client id and no price: {row:?}");
    let restored = [
        RestoredOrderRef {
            venue_order_id: Some(order_id.as_str().into()),
            reduce_only: case == Case::Exit,
            ..restored_limit(&order_client_id, "fxcm", SYMBOL)
        },
        restored_limit(&ghost, "fxcm", SYMBOL),
    ];
    let (plan, orders) = plan_pass(&*recon, "fxcm", SYMBOL, &restored);
    assert!(adopts(&plan, &order_client_id), "named by its OrderID and ADOPTED: {plan:?}");
    assert_eq!(plan.adopt.len(), 1, "only the real order is adopted: {plan:?}");
    assert!(plan.filled_while_down.is_empty(), "nothing filled: {plan:?}");

    // --- 3. a FRESH engine over a client that never placed it, taught as vike-core's pass teaches ---
    let (events, mut rx) = event_channel(64);
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Fxcm, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        common::spawn_client(config, events),
        Venue::Fxcm,
        SYMBOL,
    );
    engine.share_sessions(table()); // the one table the client was spawned on
    let taught: Vec<RestoredOrder> =
        plan.adopt.iter().filter_map(RestoredOrder::of_report).collect();
    let expected = RestoredOrder {
        order_client_id: key(&order_client_id),
        symbol: SYMBOL.into(),
        venue_order_id: Some(order_id.as_str().into()),
    };
    assert_eq!(taught, [expected], "the client is taught the order WITH its OrderID");
    engine.client.adopt_restored(&taught, &table());
    assert_eq!(engine.reregister_orders(&plan.adopt), 1, "one order re-registered");
    let adopted = &engine.registry[&key(&order_client_id)];
    assert!(adopted.status.is_live(), "restored live: {:?}", adopted.status);
    assert_eq!(adopted.venue_order_id.as_ref().map(|v| v.as_str()), Some(order_id.as_str()));
    assert_eq!(
        (adopted.request.side, adopted.request.qty),
        (case.side(), LOT),
        "the venue's terms"
    );
    let local = engine.local_view();
    let held: Vec<_> = diff(&orders, &[], &[], &local.as_view(), None)
        .into_iter()
        .filter(|d| {
            matches!(d, ReconcileDivergence::UnknownOrder(o) if o.order_client_id == Some(key(&order_client_id)))
        })
        .collect();
    assert!(held.is_empty(), "an adopted order raises no UnknownOrder: {held:?}");

    // --- 4. the engine's own cancel, the venue's answer folded, and gone at the venue ---------------
    assert!(
        engine.cancel_order(engine.registry.sessions().parse(order_client_id.as_str())),
        "the registry holds it, so the engine sends the cancel"
    );
    let canceled = wait_for(&mut rx, WAIT_SECS, |e| {
        answers(e, &order_client_id, &["Canceled", "CancelRejected"])
    })
    .expect("no answer to the engine's cancel in time");
    engine.on_event(&canceled, &mut EventBusOutbox::default());
    assert_eq!(
        engine.registry[&key(&order_client_id)].status,
        OrderStatus::Canceled,
        "the cancel rebuilt from {} must reach the venue: {canceled:?}",
        case.rebuilt_from()
    );
    wait_until_gone(&*recon, "fxcm", SYMBOL, &restored, &order_client_id);
    cleanup.order = None;

    // --- 5. (b) close exactly the trade it opened ---------------------------------------------------
    if let Some(trade) = cleanup.trade.clone() {
        close_trade(&mut engine.client, &mut rx, &trade).unwrap_or_else(|why| panic!("{why}"));
        let open = recon.fetch_fill_reports(0).expect("trades");
        assert!(!open.iter().any(|f| f.trade_id == trade), "{trade} open: {open:?}");
        cleanup.trade = None;
    }

    engine.client.detach();
    tracing::info!(
        target: "vike_fxcm::smoke",
        "restore smoke green ({case:?}): placed by another process -> listed with no order client id -> named by OrderID \
         -> adopted -> re-registered -> engine cancel rebuilt from {} -> gone at venue -> folded Canceled",
        case.rebuilt_from()
    );
}

#[test]
#[ignore = "live demo; PLACES A REAL ORDER on the demo account (a resting EUR/USD entry limit, cancelled); FX open; the daemon's FXCM account deactivated"]
fn fxcm_restore_adopts_a_resting_order_and_the_engine_cancels_it() {
    restore_round_trip(Case::Entry);
}

#[test]
#[ignore = "live demo; PLACES REAL ORDERS on the demo account (a one-lot EUR/USD trade and its take-profit, cancelled and closed); FX open; no EUR/USD trade; the daemon's FXCM account deactivated"]
fn fxcm_restore_adopts_a_resting_exit_and_the_engine_cancels_it() {
    restore_round_trip(Case::Exit);
}
