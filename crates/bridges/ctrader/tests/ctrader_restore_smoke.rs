//! LIVE demo smoke: **an order a PREVIOUS session left resting on the cTrader demo account is ADOPTED by a restart and
//! cancelled through a FRESH `Engine`**, the proof `crates/vike-venues/src/venue_restore.rs`'s ctrader row waits for.
//! Each case runs the restore as vike-core's first pass does (`crates/vike-core/src/runtime/cold/restore.rs`'s
//! `restore_adopt`): the venue's report through the real reconcile client, one planner pass
//! (`vike_bridge_core::smoke::plan_pass`), the fresh client taught from the plan (`ExecutionClient::adopt_restored`),
//! `Engine::reregister_orders`, a diff that holds nothing, the engine's own cancel through a client that never placed the
//! order, its answer folded, and the order gone at the venue.
//!
//!     cargo test -p vike-ctrader --test ctrader_restore_smoke -- --ignored --nocapture
//!
//! runs both cases, one after the other (the binary's own lock); a test's name after `--nocapture` runs one. On a the CI box
//! lane (`docs/ops/live-smoke-lane.md`): `just the CI box <branch> env VIKE_SETTINGS_DIR=/var/lib/vike/settings
//! VIKE_NO_LIVE_KEYS=true cargo test -p vike-ctrader --test ctrader_restore_smoke -- --ignored --nocapture`.
//!
//! * `ctrader_restore_adopts_a_resting_order_and_the_engine_cancels_it`: a LIMIT BUY of 1000 EURUSD (the minimum) 200
//!   pips under the bid, which cannot fill. The fresh report names it by `clientOrderId`, a ghost ref is not adopted, and
//!   the cancel finds its venue `orderId` in the map the fresh connection's seed filled.
//! * `ctrader_restore_adopts_a_split_exit_and_the_engine_cancels_both_legs`: on a HEDGED account flat in EURUSD, two
//!   market BUYs of 1000 (they FILL: two positions) and ONE `reduce_only` SELL STOP of 2000 100 pips under the bid, which
//!   rests as one bound order per position, `<exit>L1` and `<exit>L2` (`crates/bridges/ctrader/CLAUDE.md`'s "An exit that
//!   spans positions rests as one bound order per position"). The exit's id is one of our v2 ids, the only spelling the
//!   connect's rebuild trusts. The fresh connection regroups the legs under the exit, the report has ONE row under it, and
//!   the engine's cancel removes BOTH legs at the venue. Then exactly the two positions it opened are closed, by id.
//!
//! Every path cancels what it placed and closes what it opened (`Cleanup`, from `Drop` on a failure). A run killed from
//! outside leaves it: cancel the `vtrestore…` limit, or the `…CLSLL1`/`…CLSLL2` stops, and close the two `vtrestorein…`
//! longs by hand in the cTrader platform. While they exist, the running node that watches this account holds transient
//! `UnknownOrder` and `PositionOnlyExternal` rows (its next pass clears them).
//!
//! DEMO ONLY: the store's default ctrader DEMO account (`vike_secrets::smoke_directory`), `#[ignore]`d, SELF-SKIPPING
//! without credentials, with the market closed (no fresh EURUSD quote: the FX weekend), and in the split case on an
//! account that cannot hedge or is not flat in EURUSD. Nothing here can rotate the account's grant: the config has no
//! rotation home and every actor socket dials a connection with no refresh token (`demo_account`), so an expired access
//! token fails the run and spends nothing. No node account is deactivated: cTrader takes this session beside the node's.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::Receiver;
use vike_bridge_core::smoke::{adopts, plan_pass, restored_limit, wait_until_gone};
use vike_ctrader::ReconcileClientCtrader;
use vike_ctrader::config::CtraderConfig;
use vike_ctrader::execution::ExecutionClientCtrader;
use vike_ctrader::feed::{connect, row_for_tests};
use vike_ctrader::instrument::symbols::SymbolMap;
use vike_ctrader::reconcile::RawPosition;
use vike_ctrader::test_support::{NoopSink, RecordingSink};
use vike_ctrader::transport::connection::{
    ConnectionCommand, ConnectionConfig, PositionsByIdShared, connect_and_auth_execution,
};
use vike_data::DataClient;
use vike_execution::recon::{
    ReconcileClient, ReconcileDivergence, RestorePlan, RestoredOrderRef, diff,
};
use vike_execution::testing::{await_event, engine_on};
use vike_execution::{
    EventBusOutbox, EventHandler, ExecutionClient, Ingest, RestoredOrder, event_channel,
};
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::orders::client_id::{OrderClientIdReading, parse_order_client_id, write_base36};
use vike_model::{
    AccountTier, OrderCancelIntent, OrderRequest, OrderStatus, OrderStatusReport, OrderType, Venue,
    now_ms,
};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "EURUSD";
/// The venue's word, as the planner's scope and the refs spell it.
const VENUE: &str = "ctrader";
/// The minimum EURUSD order, in units.
const UNITS: f64 = 1000.0;
/// How far under the bid the restored LIMIT rests: 200 pips, so it cannot fill while the smoke runs.
const FAR: f64 = 0.0200;
/// How far under the bid the split exit's STOP rests: 100 pips, so it cannot trigger while the smoke runs.
const STOP_BELOW: f64 = 0.0100;
/// How long a venue answer (an accept, a fill, a cancel, a position or an order showing) may take.
const STEP: Duration = Duration::from_secs(25);
/// How old a quote may be and still price an order (the market is open).
const QUOTE_FRESH_MS: i64 = 8_000;

/// Both cases trade ONE account and the split case reads it flat or not: one at a time, whatever the thread count.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The store's default ctrader DEMO account, the one the running node is armed for: its grant with NO rotation home
/// (`CtraderConfig::from_credentials`), which the reconcile sockets dial (they never spend the refresh token), and the
/// connection every actor socket of the run dials. `ConnectionConfig::new` carries no refresh token and no grant cell,
/// so a refused access token fails the run and spends nothing: a refresh token spent here would stay spent in the
/// store and end the running node's grant (`crates/bridges/ctrader/tests/ctrader_cfd_units_smoke.rs`'s
/// `hand_stop_left_alone_smoke`). `None`, said, without credentials.
fn demo_account() -> Option<(CtraderConfig, ConnectionConfig)> {
    let directory = vike_secrets::smoke_directory();
    let credentials =
        directory.credentials_for("ctrader", &AccountLabel::Default, AccountTier::Demo);
    let endpoints = vike_ctrader::test_support::demo_endpoints();
    let Some(config) = CtraderConfig::from_credentials(&endpoints, &credentials) else {
        tracing::warn!(target: "vike_ctrader::smoke", "SKIP: ctrader demo account credentials absent");
        return None;
    };
    let mut conn = ConnectionConfig::new(
        config.host.clone(),
        config.port,
        config.client_id.clone(),
        config.client_secret.expose().clone(),
        config.access_token.expose().clone(),
    );
    conn.account_id = config.account_id;
    conn.order_sessions = table(); // the smoke is its own host: its orders are keyed (`key`) in the process's table
    Some((config, conn))
}

/// One exec connection, started as production starts one (`connect_and_auth_execution`: the handshake, then the
/// connect seed of the venue's books), with its lane, its symbol map and its position book.
struct Start {
    client: ExecutionClientCtrader,
    rx: Receiver<Ingest>,
    symbols: Arc<SymbolMap>,
    book: PositionsByIdShared,
}

fn start(conn: &ConnectionConfig) -> Start {
    let (events, rx) = event_channel(1024);
    let handle = connect_and_auth_execution(conn.clone(), Arc::new(NoopSink), events.clone())
        .expect("the demo exec handshake");
    let (symbols, book) = (handle.symbols.clone(), handle.positions.clone());
    Start { client: ExecutionClientCtrader::new(handle, events), rx, symbols, book }
}

/// The "restart", as production starts an account (`crates/bridges/ctrader/src/adapter.rs`'s
/// `live_runtime_for_account`): a fresh exec connection, whose connect seed reads the venue's resting orders and open
/// positions (each resting order's venue `orderId` learned, a split exit's legs regrouped under the exit), then a
/// reconcile client over that connection's book (`recon_client`), which reads a resting leg as its exit.
fn restart(config: &CtraderConfig, conn: &ConnectionConfig) -> (Start, Box<dyn ReconcileClient>) {
    let fresh = start(conn);
    let recon = vike_ctrader::recon_client(config, SYMBOL, Some(fresh.book.clone()), &table())
        .expect("the fresh reconcile client");
    (fresh, recon)
}

/// A fresh EURUSD bid from a data-only socket (it can place nothing), waited for up to 45 s; `None` with the market
/// closed (the venue's first spot after a subscribe is its last price however old, so a fresh one is an open market).
fn quote(conn: &ConnectionConfig) -> Option<f64> {
    let sink = Arc::new(RecordingSink::default());
    let mut data =
        connect(conn.clone(), sink.clone(), row_for_tests()).expect("the demo data handshake");
    data.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe EURUSD quotes");
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let fresh = sink
            .quotes()
            .last()
            .filter(|(_, _, q)| now_ms() - q.local_timestamp <= QUOTE_FRESH_MS)
            .map(|(_, _, q)| q.bid);
        if fresh.is_some() || Instant::now() >= deadline {
            return fresh;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Takes the lane's events until `pick` takes one, and returns it; panics after `STEP`, naming `what`.
fn wait_for(rx: &mut Receiver<Ingest>, what: &str, mut pick: impl FnMut(&Event) -> bool) -> Event {
    await_event(rx, STEP, |event| pick(event).then(|| event.clone()))
        .unwrap_or_else(|| panic!("{what}: nothing within {STEP:?}"))
}

/// A EURUSD price on the symbol's 5-digit grid (`ctrader_bound_exit_smoke`'s rounding).
fn round5(price: f64) -> f64 {
    (price * 100_000.0).round() / 100_000.0
}

/// Submits `request` and waits for its accept (`filled`: its fill); a refusal fails the run in the venue's words.
fn place(start: &mut Start, request: &OrderRequest, filled: bool) {
    let ours = request.order_client_id;
    start.client.submit(request, &table()).expect("a key of the table");
    let answer = wait_for(&mut start.rx, "the order's answer", |event| match event {
        Event::OrderAccepted(a) => !filled && a.order_client_id == ours,
        Event::OrderFilled(f) => filled && f.order_client_id == ours,
        Event::OrderRejected(r) => r.order_client_id == ours,
        _ => false,
    });
    assert!(
        !matches!(answer, Event::OrderRejected(_)),
        "the demo account refused the order: {answer:?}"
    );
}

/// The EURUSD long an entry just opened: the one the venue lists that `known` does not, polled for `STEP`.
fn new_position(raw: &ReconcileClientCtrader, known: &[(i64, i64)]) -> (i64, i64) {
    let deadline = Instant::now() + STEP;
    loop {
        let fresh: Vec<(i64, i64)> = raw
            .open_positions()
            .expect("read the open positions")
            .into_iter()
            .filter(|p| p.side == 1 && !known.iter().any(|&(id, _)| id == p.position_id))
            .map(|p| (p.position_id, p.volume))
            .collect();
        match fresh.as_slice() {
            [opened] => return *opened,
            [] => {
                assert!(Instant::now() < deadline, "the venue does not show the entry's position")
            }
            more => {
                panic!("more than one new EURUSD long {more:?}: another session trades EURUSD here")
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// A fresh id of OUR v2 shape (a strategy's close-long stop, the shape of the connect rebuild's own tests): the connect
/// regroups `<exit>L<n>` only under a v2 `<exit>` (`crates/bridges/ctrader/src/execution/exit_legs.rs`'s module doc).
fn v2_exit_id() -> String {
    let mut digits = [0u8; 12];
    let unique = write_base36(now_ms().unsigned_abs(), 12, &mut digits);
    let exit = format!("S00A307{}CLSL", std::str::from_utf8(unique).expect("base36 is ASCII"));
    assert!(
        matches!(parse_order_client_id(&exit), Some(OrderClientIdReading::V2(_))),
        "{exit} must read as one of our v2 ids"
    );
    exit
}

/// Steps 4 and 5 of the restore, as vike-core's pass runs them: a FRESH `Engine` over the restarted client (a
/// connection that never placed the order), the client taught from the plan's adopted rows (`RestoredOrder::of_report`,
/// before the registry write), the order re-registered with the venue's `terms` (side, quantity, type), a diff that
/// holds nothing for it; then the engine's own cancel, every event of the lane folded until the cancel is answered.
fn adopt_and_cancel(
    fresh: Start,
    plan: &RestorePlan,
    orders: &[OrderStatusReport],
    order_client_id: &str,
    terms: (i32, f64, OrderType),
) {
    let Start { client, mut rx, .. } = fresh;
    let ours = key(order_client_id);
    // the default engine shape, over the one table the client was started on (`table()`)
    let mut engine = engine_on(Venue::Ctrader, SYMBOL, client);
    let announced: Vec<RestoredOrder> =
        plan.adopt.iter().filter_map(RestoredOrder::of_report).collect();
    engine.client.adopt_restored(&announced, &table());
    assert_eq!(engine.reregister_orders(&plan.adopt), 1, "one order re-registered");
    let adopted = &engine.registry[&ours];
    assert!(adopted.status.is_live(), "restored live: {:?}", adopted.status);
    assert!(adopted.venue_order_id.is_some(), "the venue order id came across");
    let request = &adopted.request;
    assert_eq!((request.side, request.qty, request.order_type.clone()), terms, "the venue's terms");
    let local = engine.local_view();
    let held: Vec<_> = diff(orders, &[], &[], &local.as_view(), None)
        .into_iter()
        .filter(|d| matches!(d, ReconcileDivergence::UnknownOrder(o) if o.order_client_id == Some(ours)))
        .collect();
    assert!(held.is_empty(), "an adopted order raises no UnknownOrder: {held:?}");

    assert!(
        engine.cancel_order(engine.registry.sessions().parse(order_client_id)),
        "the registry holds it, so the engine sends the cancel"
    );
    let mut outbox = EventBusOutbox::default();
    let answer = wait_for(&mut rx, "the engine cancel's answer", |event| {
        engine.on_event(event, &mut outbox);
        matches!(event, Event::OrderCanceled(c) if c.order_client_id == ours)
            || matches!(event, Event::OrderCancelRejected(r) if r.order_client_id == ours)
    });
    assert_eq!(
        engine.registry[&ours].status,
        OrderStatus::Canceled,
        "the engine's cancel of an adopted order must reach the venue: {answer:?}"
    );
}

/// What a run placed, taken back at the venue: its resting orders cancelled, then the positions it opened closed BY
/// ID, exactly those and never a close-all (the node trades this account). A green run calls `take_back` and asserts
/// nothing is left; any other path runs it from `Drop`, which never panics and names what it could not take back.
struct Cleanup {
    conn: ConnectionConfig,
    /// Every order client id the run may rest under (a split exit's own and its legs').
    orders: Vec<String>,
    /// The entries sent, each opening one position.
    entries: usize,
    /// The positions those entries opened, as read back: `(position id, centi-volume)`.
    positions: Vec<(i64, i64)>,
    done: bool,
}

impl Cleanup {
    fn new(conn: &ConnectionConfig) -> Self {
        Cleanup {
            conn: conn.clone(),
            orders: Vec::new(),
            entries: 0,
            positions: Vec::new(),
            done: false,
        }
    }

    /// What of the run the venue still holds: its orders' rows, named (a resting leg reads as its exit's row), and its
    /// open positions.
    fn held(
        &self,
        raw: &ReconcileClientCtrader,
    ) -> Result<(Vec<String>, Vec<RawPosition>), String> {
        let ours: Vec<_> = self.orders.iter().map(|id| key(id)).collect();
        let orders = raw
            .fetch_order_status_reports(0)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter_map(|o| {
                let k = o.order_client_id.filter(|k| ours.contains(k))?;
                Some(format!("order {} (venue order {})", table().render(k), o.venue_order_id))
            })
            .collect();
        let positions = raw
            .open_positions()?
            .into_iter()
            .filter(|p| self.positions.iter().any(|&(id, _)| id == p.position_id))
            .collect();
        Ok((orders, positions))
    }

    /// Cancels what still rests and closes what is still open through a fresh exec connection (its connect seed learns
    /// each resting order's venue id), then reads the venue until nothing of the run is left or `STEP` passes; the
    /// venue's answers to the cleanup are logged. Returns what is left, named: empty is clean.
    fn take_back(&mut self) -> Vec<String> {
        self.done = true;
        let mut left: Vec<String> = (self.positions.len()..self.entries)
            .map(|_| "a vtrestorein… long this run opened and never read back".to_string())
            .collect();
        let Some(raw) = ReconcileClientCtrader::connect(&self.conn, SYMBOL, table()) else {
            left.push("no reconcile connection to read the venue back with".to_string());
            return left;
        };
        let (orders, positions) = match self.held(&raw) {
            Ok(held) => held,
            Err(e) => {
                left.push(e);
                return left;
            }
        };
        if orders.is_empty() && positions.is_empty() {
            return left;
        }
        let (events, mut rx) = event_channel(256);
        let handle =
            match connect_and_auth_execution(self.conn.clone(), Arc::new(NoopSink), events.clone())
            {
                Ok(handle) => handle,
                Err(e) => {
                    left.push(format!("no exec connection to clean up with: {e}"));
                    return left;
                }
            };
        let tx = handle.tx.clone();
        let mut client = ExecutionClientCtrader::new(handle, events);
        if !orders.is_empty() {
            for id in &self.orders {
                let _ = client.cancel(key(id), &table(), OrderCancelIntent::Unspecified);
            }
        }
        for RawPosition { position_id, volume, .. } in positions {
            let order_client_id = key(&format!("vtrestorecl{}", position_id % 100_000_000));
            let _ =
                tx.send(ConnectionCommand::ClosePosition { position_id, volume, order_client_id });
        }
        let deadline = Instant::now() + STEP;
        loop {
            match self.held(&raw) {
                Ok((orders, positions)) if orders.is_empty() && positions.is_empty() => break,
                Ok((orders, positions)) if Instant::now() >= deadline => {
                    left.extend(orders);
                    left.extend(positions.iter().map(|p| format!("position {}", p.position_id)));
                    break;
                }
                Err(e) if Instant::now() >= deadline => {
                    left.push(e);
                    break;
                }
                _ => std::thread::sleep(Duration::from_millis(500)),
            }
        }
        while let Ok(ingest) = rx.try_recv() {
            if let Some(event @ (Event::OrderRejected(_) | Event::OrderCancelRejected(_))) =
                ingest.into_venue_event()
            {
                tracing::warn!(target: "vike_ctrader::smoke", ?event, "cleanup: the venue's answer");
            }
        }
        left
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let left = self.take_back();
        if left.is_empty() {
            tracing::info!(target: "vike_ctrader::smoke", "cleanup: nothing of the run is left at the venue");
        } else {
            tracing::error!(
                target: "vike_ctrader::smoke",
                ?left,
                "CLEANUP FAILED: cancel these orders and close these positions on the ctrader demo account by hand \
                 (the cTrader platform)"
            );
        }
    }
}

#[test]
#[ignore = "network + REAL cTrader demo endpoint + a demo account's creds: places and cancels a non-filling order (see module doc)"]
fn ctrader_restore_adopts_a_resting_order_and_the_engine_cancels_it() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    vike_log::test_init();
    let Some((config, conn)) = demo_account() else { return };

    // --- 1. the "previous session": a far resting LIMIT BUY, and then the process is gone ----------
    let mut previous = start(&conn);
    // Decision 0290: orders and quotes name a USER name, read through this account's own listing as the datahub keeps it.
    vike_ctrader::test_support::keep_the_accounts_listing(&previous.symbols);
    let Some(bid) = quote(&conn) else {
        tracing::warn!(target: "vike_ctrader::smoke", "SKIP: no fresh EURUSD quote (FX closed)");
        return;
    };
    let stamp = now_ms() % 100_000_000;
    let (order_client_id, ghost) = (format!("vtrestore{stamp}"), format!("vtrestoreghost{stamp}"));
    let mut cleanup = Cleanup::new(&conn);
    cleanup.orders.push(order_client_id.clone());
    let price = round5(bid - FAR);
    let limit = OrderRequest {
        order_client_id: key(&order_client_id),
        venue: Venue::Ctrader,
        symbol: SYMBOL.into(),
        side: 1,
        qty: UNITS,
        order_type: OrderType::Limit,
        price: Some(price),
        timestamp: now_ms(),
        ..Default::default()
    };
    place(&mut previous, &limit, false);
    tracing::info!(target: "vike_ctrader::smoke", %order_client_id, price, "a far LIMIT BUY rests");
    drop(previous);

    // --- 2. the restart: a fresh connection and its reconcile client, the planner ------------------
    let (fresh, recon) = restart(&config, &conn);
    let restored =
        [restored_limit(&order_client_id, VENUE, SYMBOL), restored_limit(&ghost, VENUE, SYMBOL)];
    let (plan, orders) = plan_pass(recon.as_ref(), VENUE, SYMBOL, &restored);
    assert!(
        adopts(&plan, &order_client_id),
        "the resting order, named by its clientOrderId, must be ADOPTED: {plan:?}"
    );
    assert_eq!(plan.adopt.len(), 1, "only the real order is adopted, never the ghost: {plan:?}");
    assert!(plan.filled_while_down.is_empty(), "nothing filled: {plan:?}");

    // --- 3. the engine over the fresh client: taught, re-registered, its own cancel, gone -----------
    adopt_and_cancel(fresh, &plan, &orders, &order_client_id, (1, UNITS, OrderType::Limit));
    wait_until_gone(recon.as_ref(), VENUE, SYMBOL, &restored, &order_client_id);

    let left = cleanup.take_back();
    assert!(left.is_empty(), "left at the venue: {left:?}");
    tracing::info!(target: "vike_ctrader::smoke", "restore smoke green: placed -> adopted -> re-registered -> engine cancel -> gone at venue -> folded Canceled");
}

#[test]
#[ignore = "network + REAL cTrader demo endpoint + a demo account's creds: places REAL demo orders that FILL (two positions, closed by id) and a stop that cannot trigger (see module doc)"]
fn ctrader_restore_adopts_a_split_exit_and_the_engine_cancels_both_legs() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    vike_log::test_init();
    let Some((config, conn)) = demo_account() else { return };

    // --- 1. the "previous session": two longs and ONE stop over both, resting as two bound legs ----
    let mut previous = start(&conn);
    vike_ctrader::test_support::keep_the_accounts_listing(&previous.symbols);
    if !previous.symbols.account_may_hold_a_hedge() {
        tracing::warn!(target: "vike_ctrader::smoke", "SKIP: the account is NETTED: no exit spans positions on it");
        return;
    }
    let Some(bid) = quote(&conn) else {
        tracing::warn!(target: "vike_ctrader::smoke", "SKIP: no fresh EURUSD quote (FX closed)");
        return;
    };
    // A raw reconcile socket (no exec book): the account's positions by id, and its resting orders.
    let raw =
        ReconcileClientCtrader::connect(&conn, SYMBOL, table()).expect("a reconcile connection");
    let positions = raw.open_positions().expect("read the open positions").len();
    let resting = raw.fetch_order_status_reports(0).expect("read the resting orders").len();
    if positions != 0 || resting != 0 {
        tracing::warn!(
            target: "vike_ctrader::smoke",
            positions, resting,
            "SKIP: the account is not flat in EURUSD; this smoke touches only what it opens"
        );
        return;
    }
    let stamp = now_ms() % 100_000_000;
    let exit = v2_exit_id();
    let (leg1, leg2) = (format!("{exit}L1"), format!("{exit}L2"));
    let mut cleanup = Cleanup::new(&conn);
    cleanup.orders.extend([exit.clone(), leg1.clone(), leg2.clone()]);
    for n in 1..=2 {
        let entry = OrderRequest {
            order_client_id: key(&format!("vtrestorein{n}{stamp}")),
            venue: Venue::Ctrader,
            symbol: SYMBOL.into(),
            side: 1,
            qty: UNITS,
            order_type: OrderType::Market,
            timestamp: now_ms(),
            ..Default::default()
        };
        cleanup.entries += 1;
        place(&mut previous, &entry, true);
        let opened = new_position(&raw, &cleanup.positions);
        cleanup.positions.push(opened);
    }
    let stop = OrderRequest {
        order_client_id: key(&exit),
        venue: Venue::Ctrader,
        symbol: SYMBOL.into(),
        side: -1,
        qty: UNITS * 2.0, // the net size of both positions: no one position's room holds it
        order_type: OrderType::Stop,
        trigger_price: Some(round5(bid - STOP_BELOW)),
        reduce_only: true,
        timestamp: now_ms(),
        ..Default::default()
    };
    place(&mut previous, &stop, false);
    // The exit's one accept is its first leg's: the process goes only once the venue rests both (they read as the exit's
    // one row, sized at both together).
    let deadline = Instant::now() + STEP;
    while !raw
        .fetch_order_status_reports(0)
        .expect("read the resting orders")
        .iter()
        .any(|o| o.order_client_id == Some(key(&exit)) && o.qty == UNITS * 2.0)
    {
        assert!(Instant::now() < deadline, "the venue does not rest both legs of {exit}");
        std::thread::sleep(Duration::from_millis(400));
    }
    tracing::info!(target: "vike_ctrader::smoke", %exit, positions = ?cleanup.positions, "one stop over two longs rests");
    drop(previous);

    // --- 2. the restart: the connect regroups the legs, and the report has ONE row under the exit ---
    let (fresh, recon) = restart(&config, &conn);
    let mut regrouped: Vec<String> = fresh
        .book
        .lock()
        .expect("the fresh connection's position book")
        .live_exit_legs(key(&exit))
        .unwrap_or_default()
        .into_iter()
        .map(|leg| table().render(leg).to_string())
        .collect();
    regrouped.sort();
    assert_eq!(
        regrouped,
        [leg1.clone(), leg2.clone()],
        "the connect regroups both resting legs under the exit (adopt_bound_exits)"
    );
    let restored = [RestoredOrderRef {
        order_type: Some(OrderType::Stop),
        reduce_only: true,
        ..restored_limit(&exit, VENUE, SYMBOL)
    }];
    let (plan, orders) = plan_pass(recon.as_ref(), VENUE, SYMBOL, &restored);
    let rows: Vec<&OrderStatusReport> =
        orders.iter().filter(|o| o.order_client_id == Some(key(&exit))).collect();
    assert!(
        matches!(rows.as_slice(), [row] if row.qty == UNITS * 2.0),
        "ONE row under the exit, sized at both legs: {orders:?}"
    );
    assert!(
        !orders
            .iter()
            .any(|o| o.order_client_id == Some(key(&leg1)) || o.order_client_id == Some(key(&leg2))),
        "no row under a leg: {orders:?}"
    );
    assert!(adopts(&plan, &exit), "the split exit must be ADOPTED: {plan:?}");
    assert_eq!(plan.adopt.len(), 1, "one order adopted: {plan:?}");
    assert!(plan.filled_while_down.is_empty(), "nothing filled: {plan:?}");

    // --- 3. the engine's cancel through the fresh client reaches BOTH legs -------------------------
    adopt_and_cancel(fresh, &plan, &orders, &exit, (-1, UNITS * 2.0, OrderType::Stop));
    // A leg that still rests reads as the exit's row, so the exit gone is both legs gone at the venue.
    wait_until_gone(recon.as_ref(), VENUE, SYMBOL, &restored, &exit);

    // --- 4. exactly the two positions it opened, closed by id --------------------------------------
    let left = cleanup.take_back();
    assert!(left.is_empty(), "left at the venue: {left:?}");
    tracing::info!(
        target: "vike_ctrader::smoke",
        "restore smoke green: two legs placed -> regrouped at connect -> ONE row adopted -> re-registered -> engine \
         cancel -> both legs gone at venue -> folded Canceled -> both positions closed by id"
    );
}
