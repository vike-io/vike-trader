//! A live mount's CLOSED TRADES (`crate::runtime::closed_trades`), white-box over the REAL `dispatch` path:
//! every fill delivered to the mount is booked by the simulator's ledger BEFORE its strategy hears it, the rows
//! are that ledger's over the same fills (an entry, an add, a close across two lots, a flip), a fill's bar index
//! is the bar it falls in (the bar in progress taking the next index), an unmounted slot drops its ledger, and a
//! restart holds the restored position as a lot.

use super::*;
use std::sync::Mutex as TestMutex;
use vike_execution::testing::RecordingClient;
use vike_model::events::{FillEvent, TradeId};
use vike_model::{OrderBroker, OrderPlacement, TradeClosedRow};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_trade_ledger::TradeClosedLedger;

use crate::runtime::cold::closed_trades::clock_bar;
use crate::runtime::hot::closed_trades::bar_of;
use crate::runtime::runtime_mount_tests::unmount_command;
use crate::runtime::test_support::core_with;
use vike_model::SymbolId;

#[path = "closed_trades/crash_tail.rs"]
#[cfg(test)]
mod crash_tail;

const H: i64 = 3_600_000;
/// Every fill's commission, in the account's money.
const COMMISSION: f64 = 0.5;

/// What one hook was lent: the hook, its instant, the closed rows.
type Read = (&'static str, i64, Vec<TradeClosedRow>);

/// Records `closed_trades()` at every bar, every fill and every order end by fills (`"filled"`, at no instant: an order
/// event states none), and submits at market every `(side, qty)` queued.
struct Ledgered {
    reads: Arc<TestMutex<Vec<Read>>>,
    orders: Arc<TestMutex<Vec<(i32, f64)>>>,
}

impl Ledgered {
    fn read(&self, hook: &'static str, ts: i64, b: &LiveBroker) {
        let rows = b.closed_trades().expect("a live mount always keeps a ledger").to_vec();
        self.reads.lock().unwrap().push((hook, ts, rows));
    }
}

impl Strategy<LiveBroker<'_>> for Ledgered {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        self.read("bar", bar.timestamp, b);
        for (side, qty) in self.orders.lock().unwrap().drain(..) {
            b.place(SymbolId::OWN, "", side, qty, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, b: &mut LiveBroker, fill: &Fill) {
        self.read("fill", fill.timestamp, b);
    }
    fn on_order_event(&mut self, b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if matches!(event.kind, vike_model::OrderEventKind::Filled) {
            self.read("filled", 0, b);
        }
    }
}

struct Rig {
    core: CoreThread<RecordingClient<OrderSessions>>,
    reads: Arc<TestMutex<Vec<Read>>>,
    orders: Arc<TestMutex<Vec<(i32, f64)>>>,
}

fn rig(restored: Vec<vike_journal::JournalSnapshotMountAttribution>) -> Rig {
    rig_with(restored, Vec::new(), Vec::new())
}

/// [`rig`] handed the journal's closed-trade ledgers and the tail to book on them, as a boot restore hands them.
fn rig_with(
    restored: Vec<vike_journal::JournalSnapshotMountAttribution>,
    closed_trades: Vec<vike_journal::JournalSnapshotClosedTrades>,
    closed_tail: Vec<vike_journal::fold::TradeClosedTail>,
) -> Rig {
    rig_on("1h", restored, closed_trades, closed_tail)
}

/// [`rig_with`] on `interval`'s bars.
fn rig_on(
    interval: &str,
    restored: Vec<vike_journal::JournalSnapshotMountAttribution>,
    closed_trades: Vec<vike_journal::JournalSnapshotClosedTrades>,
    closed_tail: Vec<vike_journal::fold::TradeClosedTail>,
) -> Rig {
    let (reads, orders) = (Arc::default(), Arc::default());
    let strategy = Ledgered { reads: Arc::clone(&reads), orders: Arc::clone(&orders) };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: interval.into(),
            strategy: Box::new(strategy).into(),
            symbols: Vec::new(),
            underlying_symbol: None,
            controller_id: Some("ledger".to_string()),
        }),
        mount_attribution: restored,
        closed_trades,
        closed_tail,
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    // What `spawn_core` arms for a core with a mount, so a fill reaches its strategy.
    core.hot.engine.collect_applied_fills = true;
    Rig { core, reads, orders }
}

/// Close the mount's own bar opened at `ts`, after queueing `order` for its decision.
fn decide(rig: &mut Rig, ts: i64, close: f64, order: Option<(i32, f64)>) {
    rig.orders.lock().unwrap().extend(order);
    let bar = Bar::ohlcv(ts, close, close, close, close, 1.0);
    let (venue, symbol, interval) = (
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        vike_marketdata::test_support::bar_interval("1h"),
    );
    rig.core.dispatch(Ingest::BarClose(BarUpdate {
        venue,
        symbol,
        interval,
        bar,
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
}

/// `req`, an order no mount minted, lowered as the core lowers its own forced close (`apply_intent`, past the
/// operator's door): sent through `handle` it would be refused `stop-strategy-first`, the mount holding the share it
/// closes (`cold/closing_only.rs`), which these tests are not about.
fn unminted(rig: &mut Rig, req: vike_model::OrderRequest) {
    let now = rig.core.core_clock();
    rig.core.apply_intent(OrderIntent::Submit(Box::new(req)), now);
}

/// The venue fills the `n`th order sent, whole, at `px` at `ts`.
fn fill(rig: &mut Rig, n: usize, px: f64, ts: i64) {
    fill_charged(rig, n, px, ts, (COMMISSION, None));
}

/// [`fill`], charged `commission` stated in `currency` (`None`: in none, as [`fill`]'s is).
fn fill_charged(
    rig: &mut Rig,
    n: usize,
    px: f64,
    ts: i64,
    (commission, currency): (f64, Option<&str>),
) {
    let sent = &rig.core.hot.engine.client.submissions[n];
    let order_client_id = sent.order_client_id;
    let event = FillEvent {
        trade_id: TradeId::prefixed(
            "t-",
            format_args!("{}-{ts}", vike_order_sessions::test_support::name(order_client_id)),
        ),
        order_client_id,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: sent.side,
        last_qty: sent.qty,
        last_price: px,
        commission,
        commission_asset: currency.and_then(vike_model::Asset::from_word),
        liquidity_side: "taker".to_string().into(),
        timestamp: ts,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    rig.core.hot.bus.publish(Event::Fill(event), &mut rig.core.hot.engine);
    rig.core.dispatch_applied_fills();
}

/// The simulator's booking of one fill (`crates/vike-simulator/src/engine/sim_broker/fills.rs`'s `fold_fill`).
fn book(ledger: &mut TradeClosedLedger, (side, size, price, ts): (i32, f64, f64, i64), bar: usize) {
    let fill = Fill {
        side,
        size,
        price,
        commission: COMMISSION,
        timestamp: ts,
        is_maker: false,
        symbol: "BTCUSDT".into(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: None,
        rebalance_strategy_id: None,
    };
    ledger.apply(&fill, "", bar, vike_model::ContractValue::default(), 1.0);
}

/// **A fill's rows are in the ledger before its strategy hears it, and they are the simulator's**: an entry, an
/// add, a sell across both lots and a flip, each filled at the next bar's open (in the bar in progress, so at the
/// index that bar takes), read at every bar and every fill, equal row for row to the simulator's ledger over the
/// same fills at the same indices.
#[test]
fn a_mounts_closed_trades_are_the_simulators_booked_before_the_fill_is_heard() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    decide(&mut rig, H, 101.0, Some((1, 1.0)));
    fill(&mut rig, 1, 102.0, 2 * H);
    decide(&mut rig, 2 * H, 103.0, Some((-1, 2.5)));
    fill(&mut rig, 2, 104.0, 3 * H);
    decide(&mut rig, 3 * H, 105.0, Some((-1, 1.5)));
    fill(&mut rig, 3, 103.0, 4 * H);
    decide(&mut rig, 4 * H, 106.0, None);

    let mut sim = TradeClosedLedger::default();
    let fills = [
        (1, 2.0, 100.0, H),
        (1, 1.0, 102.0, 2 * H),
        (-1, 2.5, 104.0, 3 * H),
        (-1, 1.5, 103.0, 4 * H),
    ];
    let mut after: Vec<Vec<TradeClosedRow>> = Vec::new();
    for (k, f) in fills.into_iter().enumerate() {
        book(&mut sim, f, k + 1);
        after.push(sim.rows().to_vec());
    }
    let none = Vec::new();
    assert_eq!(
        *rig.reads.lock().unwrap(),
        vec![
            ("bar", 0, none.clone()),
            ("fill", H, after[0].clone()),
            ("bar", H, after[0].clone()),
            ("fill", 2 * H, after[1].clone()),
            ("bar", 2 * H, after[1].clone()),
            ("fill", 3 * H, after[2].clone()),
            ("bar", 3 * H, after[2].clone()),
            ("fill", 4 * H, after[3].clone()),
            ("bar", 4 * H, after[3].clone()),
        ]
    );
    // The sell of 2.5 closed the first lot whole and half the second, the flip the second's rest.
    let rows = sim.rows();
    assert_eq!(rows.len(), 3);
    assert_eq!((rows[0].entry_bar, rows[0].exit_bar, rows[0].qty, rows[0].pnl), (1, 3, 2.0, 8.0));
    assert_eq!((rows[1].entry_price, rows[1].qty), (102.0, 0.5));
    assert_eq!((rows[2].exit_bar, rows[2].exit_price, rows[2].qty), (4, 103.0, 0.5));
    let lots = sim.lots();
    assert_eq!(
        (lots.len(), lots[0].side, lots[0].qty),
        (1, -1, 1.0),
        "the flip opened a short of 1"
    );
}

/// **A live mount's ledger keeps nothing waiting for a bar mark, which the core never gives**: 64 round trips through
/// the real dispatch path leave the mount's ledger equal, field for field, to the simulator's ledger made without
/// marks over the same fills at the same bars, which keeps no row waiting for one
/// (`crates/vike-trade-ledger/src/lib_tests.rs`'s `a_ledger_without_marks_keeps_no_row_waiting_and_answers_the_same`);
/// a ledger that takes marks would hold all 64 for the mount's life.
#[test]
fn a_live_mounts_ledger_keeps_no_row_waiting_for_a_mark() {
    let mut rig = rig(Vec::new());
    let mut twin = TradeClosedLedger::default().without_marks();
    for k in 0..128_usize {
        let side = if k % 2 == 0 { 1 } else { -1 };
        let (ts, px) = (k as i64 * H, 100.0 + (k % 5) as f64);
        decide(&mut rig, ts, px, Some((side, 1.0)));
        fill(&mut rig, k, px + 1.0, ts + H);
        book(&mut twin, (side, 1.0, px + 1.0, ts + H), k + 1);
    }
    let ledger = rig.core.hot.mount_closed[0].as_deref().expect("a ledger");
    assert_eq!(ledger.rows().len(), 64, "a row a round trip");
    assert_eq!(*ledger, twin, "a ledger made without marks: no row waits for one");
}

/// **The bar index is the bar the fill falls in**: inside a closed bar its index, after the last close the
/// next one, over an empty series 0, and with no bar length the last closed bar's.
#[test]
fn a_fills_bar_is_the_one_it_falls_in() {
    let closed: Vec<Bar> = [0, H, 2 * H].map(|ts| Bar::ohlcv(ts, 1.0, 1.0, 1.0, 1.0, 1.0)).to_vec();
    assert_eq!(bar_of(&closed, H, 0), 0);
    assert_eq!(bar_of(&closed, H, H - 1), 0);
    assert_eq!(bar_of(&closed, H, H), 1);
    assert_eq!(bar_of(&closed, H, 2 * H + 5), 2, "the last closed bar, before its close");
    assert_eq!(bar_of(&closed, H, 3 * H), 3, "the bar in progress takes the next index");
    assert_eq!(bar_of(&closed, H, 9 * H), 3);
    assert_eq!(bar_of(&[], H, 5), 0);
    assert_eq!(bar_of(&closed, 0, 9 * H), 2, "no bar length: no bar in progress");
    // a trade-count bar's fill at its open (`fold_count_bar`): that bar has opened, in the last one's millisecond too
    assert_eq!(bar_of(&closed, -1, 2 * H), 3, "a count bar opening in the last one's millisecond");
}

// ---- a live mount on TRADE-COUNT bars (`60t`, decision 0315): the `Ingest::CountBarClose` arm ----

/// A rig whose mount trades `sim`/`BTCUSDT` on `60t` bars.
fn count_rig() -> Rig {
    rig_on("60t", Vec::new(), Vec::new(), Vec::new())
}

/// Close the `60t` bar opened at `open` at `close`, through the live count arm, after queueing `order`.
fn decide_count(rig: &mut Rig, (open, close): (i64, i64), px: f64, order: Option<(i32, f64)>) {
    rig.orders.lock().unwrap().extend(order);
    let bar = Bar::ohlcv(open, px, px, px, px, 1.0);
    let (venue, symbol, interval) = (
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        vike_marketdata::test_support::bar_interval("60t"),
    );
    let update = Box::new(BarUpdate {
        venue,
        symbol,
        interval,
        bar,
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    });
    rig.core.dispatch(Ingest::CountBarClose { update, close_ms: close });
}

/// The opens of the bars the mount heard.
fn heard(rig: &Rig) -> Vec<i64> {
    rig.reads.lock().unwrap().iter().filter(|r| r.0 == "bar").map(|r| r.1).collect()
}

/// **A live count bar folds at its own close, a stale one folds nothing, a burst appends, and a fill after a count
/// bar's close books in the bar that opened since** (the plan's row 13): between two count bars the slot holds the
/// last bar's own width, so `bar_of` reads the series' last close by the time law, and a bar whose trades share one
/// millisecond (no width) holds "the next bar has opened". The entry filled after bar 0's close books in bar 1, the
/// exit filled at bar 1's close (its next trade's millisecond) in bar 2; a replay of bar 0 after bar 1 is dropped,
/// and bars 2 and 3, one open and one close in that millisecond, each step.
#[test]
fn a_live_count_bar_folds_at_its_close_and_a_fill_after_it_books_in_the_next_bar() {
    let mut rig = count_rig();
    decide_count(&mut rig, (0, 2_479), 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, 2_500);
    assert_eq!(rig.core.mount_bar_ms(0), 2_479, "between bars: the last bar's width");
    decide_count(&mut rig, (2_530, 4_900), 101.0, Some((-1, 2.0)));
    decide_count(&mut rig, (0, 2_479), 100.0, None);
    fill(&mut rig, 1, 102.0, 4_900);
    decide_count(&mut rig, (4_900, 4_900), 103.0, None);
    decide_count(&mut rig, (4_900, 4_900), 104.0, None);
    assert_eq!(rig.core.mount_bar_ms(0), -1, "a bar of no width: the next bar has opened");
    assert_eq!(heard(&rig), [0, 2_530, 4_900, 4_900], "the replay dropped, the burst appended");
    let rows = rig.reads.lock().unwrap().last().map(|r| r.2.clone()).unwrap_or_default();
    assert_eq!(rows.len(), 1, "one round trip: {rows:?}");
    assert_eq!((rows[0].entry_bar, rows[0].exit_bar), (1, 2), "{rows:?}");
}

/// **A count seed states its last bar's close**: its width is the slot's, a live bar opening before the seed's last
/// bar is a stale replay, a mount change (the table written anew from the intervals, which name no count width) keeps
/// the width in the slot, and a position restored after the seed is held in the bar that opened since its last close.
#[test]
fn a_count_seed_states_the_series_close() {
    let mut rig = count_rig();
    let bars =
        vec![Bar::ohlcv(0, 1.0, 1.0, 1.0, 1.0, 1.0), Bar::ohlcv(2_530, 1.0, 1.0, 1.0, 1.0, 1.0)];
    let (venue, symbol, interval) = (
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        vike_marketdata::test_support::bar_interval("60t"),
    );
    let seed = Box::new(vike_execution::BarSeed { venue, symbol, interval, bars });
    rig.core.dispatch(Ingest::CountBarSeed { seed, closes: vec![2_479, 4_900] });
    assert_eq!(rig.core.mount_bar_ms(0), 2_370, "the seed's last bar's width");
    decide_count(&mut rig, (2_000, 4_000), 100.0, None);
    assert!(heard(&rig).is_empty(), "a bar opening before the seed's last folds nothing");
    rig.core.rebuild_mount_numbers();
    assert_eq!(rig.core.mount_bar_ms(0), 2_370, "a mount change keeps the count width");
    rig.core.hot.mount_attribution[0].size = 2.0;
    rig.core.hot.mount_attribution[0].average_price = 100.0;
    rig.core.restore_closed_trades(0, 5_000);
    let lots =
        rig.core.hot.mount_closed[0].as_deref().map(|l| l.lots().to_vec()).unwrap_or_default();
    assert_eq!(lots.iter().map(|l| l.entry_bar).collect::<Vec<_>>(), [2], "after the last close");
    decide_count(&mut rig, (4_950, 7_000), 101.0, None);
    assert_eq!(heard(&rig), [4_950]);
}

/// **A count width reaches every slot of its series** (`CoreThread::count_width`): a lone slot the table names is
/// answered, and the fold writes its later widths to it straight; with a second mount on the series nothing is
/// answered, every write scans, and both slots hold each width.
#[test]
fn a_count_width_reaches_every_slot_of_its_series() {
    let mut lone = count_rig();
    decide_count(&mut lone, (0, 2_479), 100.0, None);
    let id = lone.core.mount_series_id(0).expect("the count series is filed");
    assert_eq!(lone.core.count_width(id, 7), Some(0), "a lone slot the table names");
    let mount = |controller_id: &str| Mount {
        order_client_id_code: None,
        account: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "60t".into(),
        strategy: Box::new(Ledgered { reads: Arc::default(), orders: Arc::default() }).into(),
        symbols: Vec::new(),
        underlying_symbol: None,
        controller_id: Some(controller_id.to_string()),
    };
    let core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount("a")),
        extra_mounts: vec![mount("b")],
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    let mut pair = Rig { core, reads: Arc::default(), orders: Arc::default() };
    decide_count(&mut pair, (0, 2_479), 100.0, None);
    let widths = |core: &CoreThread<RecordingClient<OrderSessions>>| {
        (core.mount_bar_ms(0), core.mount_bar_ms(1))
    };
    assert_eq!(widths(&pair.core), (2_479, 2_479), "both slots hold the bar's width");
    let id = pair.core.mount_series_id(0).expect("the count series is filed");
    assert_eq!(pair.core.count_width(id, 7), None, "two slots: the fold scans");
    assert_eq!(widths(&pair.core), (7, 7));
}

/// **A mount added on a count series another mount already follows holds the series' width at once** (gap 2 left by
/// PR 4b, #3799): before the series' next bar its slot holds the last bar's width as its sibling's does, so a position
/// it brings, and a fill of it, after that bar's close books in the bar that opened since, not the last closed one.
#[test]
fn a_mount_added_on_a_followed_count_series_holds_its_width_at_once() {
    let mut rig = count_rig();
    decide_count(&mut rig, (0, 2_479), 100.0, None);
    let late = Mount {
        order_client_id_code: None,
        account: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "60t".into(),
        strategy: Box::new(Ledgered { reads: Arc::default(), orders: Arc::default() }).into(),
        symbols: Vec::new(),
        underlying_symbol: None,
        controller_id: Some("late".to_string()),
    };
    let mounts = Box::new(vec![late]);
    rig.core.apply_account_change(vike_execution::AccountChange::AddMounts { mounts }, 3_000);
    assert!(
        rig.core.hot.mounts.get(1).is_some_and(Option::is_some),
        "mounted: {:?}",
        rig.core.hot.recent
    );
    assert_eq!(rig.core.mount_bar_ms(1), 2_479, "the series' width, before its next bar");
    rig.core.hot.mount_attribution[1].size = 2.0;
    rig.core.hot.mount_attribution[1].average_price = 100.0;
    rig.core.restore_closed_trades(1, 3_000);
    let lots =
        rig.core.hot.mount_closed[1].as_deref().map(|l| l.lots().to_vec()).unwrap_or_default();
    assert_eq!(lots.iter().map(|l| l.entry_bar).collect::<Vec<_>>(), [1], "after bar 0's close");
}

/// **A count mount restored from a `Snapshot` and a journal TAIL books the tail's fill in the bar that opened after
/// the `Snapshot`, not bar 0** (journal format 39's `bar_clock` position 3, the owner's «да» of 2026-12-02): the
/// `Snapshot`'s clock carries the slot's last bar width, a tail fill after that bar's close counts the bar since, one
/// before it the clock's own bar, and the mount comes up with the width in its slot again.
#[test]
fn a_count_mounts_tail_fill_books_in_the_bar_that_opened_after_the_snapshot() {
    let mut live = count_rig();
    decide_count(&mut live, (0, 2_479), 100.0, Some((1, 2.0)));
    fill(&mut live, 0, 100.0, 2_500);
    decide_count(&mut live, (2_530, 4_900), 101.0, None);
    let snap = live.core.closed_trades_for_snap();
    let clock = snap[0].bar_clock.expect("the mount's clock");
    assert_eq!(
        (clock.timestamp, clock.index, clock.bar_ms, clock.last_bar_width_ms),
        (2_530, 1, 0, Some(2_370)),
        "a count clock: no length, the last bar's own width"
    );
    let after = |order: &str, ts| vike_journal::fold::TradeClosedTail::Fill {
        fill: tail_fill(order, (1, 1.0, 102.0, ts)),
        owner: Some("ledger".into()),
        margin_close: false,
        booked: None,
    };
    let rig = rig_on("60t", Vec::new(), snap, vec![after("inside", 4_000), after("after", 5_000)]);
    let bars: Vec<usize> = rig.core.hot.mount_closed[0]
        .as_deref()
        .map(|l| l.lots().iter().map(|l| l.entry_bar).collect())
        .unwrap_or_default();
    assert_eq!(bars, [1, 1, 2], "before bar 1's close in bar 1, after it in bar 2, never bar 0");
    assert_eq!(rig.core.mount_bar_ms(0), 2_370, "the slot holds the width again");
    // a count clock written before the width books as it always did
    let unwidthed = vike_journal::JournalSnapshotBarClock { last_bar_width_ms: None, ..clock };
    assert_eq!(clock_bar(Some(unwidthed), None, 5_000), 0);
}

/// **A stop keeps its closed trades** (decision 0113's verdict 5, B1's A3): the stopped mount's ledger is parked under
/// its id with its share, the `Snapshot` carries it, and a fill of its order arriving after books into it.
#[test]
fn a_stop_keep_keeps_the_closed_trades_and_a_straggler_books_into_them() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    assert!(rig.core.hot.mount_closed[0].is_some());
    decide(&mut rig, H, 101.0, Some((-1, 1.0)));
    rig.core.dispatch(unmount_command("ledger"));
    assert!(rig.core.hot.mounts[0].is_none(), "unmounted: {:?}", rig.core.hot.recent);
    fill(&mut rig, 1, 103.0, 2 * H);
    let snaps = rig.core.closed_trades_for_snap();
    let parked = snaps.iter().find(|s| s.mount_id.name() == "ledger");
    let parked = parked.expect("the parked ledger rides the Snapshot");
    let rows: Vec<(f64, f64)> = parked.rows.iter().map(|r| (r.qty, r.exit_price)).collect();
    assert_eq!(rows, [(1.0, 103.0)], "the straggler closed 1 of the lot");
    let lots: Vec<(i32, f64, f64)> = parked.lots.iter().map(|l| (l.side, l.qty, l.price)).collect();
    assert_eq!(lots, [(1, 1.0, 100.0)], "the rest stays open");
}

/// **A restart holds the restored position as a lot**: no row from before the restart, and a close after it
/// closes the lot the restored ledger holds (at its average price, with no commission, opened at the boot instant)
/// instead of opening the opposite side.
#[test]
fn a_restart_holds_the_restored_position_as_a_lot() {
    let restored = vike_journal::JournalSnapshotMountAttribution {
        mount_id: "ledger".into(),
        size: 2.0,
        average_price: 100.0,
        ..Default::default()
    };
    let mut rig = rig(vec![restored]);
    let lots =
        rig.core.hot.mount_closed[0].as_deref().map(|l| l.lots().to_vec()).unwrap_or_default();
    assert_eq!(lots.len(), 1, "the restored position is one lot");
    assert_eq!(
        (lots[0].side, lots[0].qty, lots[0].price, lots[0].entry_commission_left()),
        (1, 2.0, 100.0, 0.0)
    );

    decide(&mut rig, 0, 104.0, Some((-1, 2.0)));
    fill(&mut rig, 0, 105.0, H);
    let reads = rig.reads.lock().unwrap();
    assert!(reads[0].2.is_empty(), "no row from before the restart");
    let rows = &reads[1].2;
    assert_eq!(rows.len(), 1, "the close closed the restored lot: {rows:?}");
    assert_eq!((rows[0].side, rows[0].entry_price, rows[0].exit_price), (1, 100.0, 105.0));
    assert_eq!(
        (rows[0].pnl, rows[0].commission),
        (10.0, COMMISSION),
        "the entry commission was charged before"
    );
    assert!(rig.core.hot.mount_closed[0].as_deref().is_some_and(|l| l.lots().is_empty()), "flat");
}

/// The mount's ledger's open lots as `(side, qty, price)`.
fn lots_of(rig: &Rig) -> Vec<(i32, f64, f64)> {
    let lots =
        rig.core.hot.mount_closed[0].as_deref().map(|l| l.lots().to_vec()).unwrap_or_default();
    lots.iter().map(|l| (l.side, l.qty, l.price)).collect()
}

/// The mount's ledger's closed rows.
fn rows_of(rig: &Rig) -> Vec<TradeClosedRow> {
    rig.core.hot.mount_closed[0].as_deref().map(|l| l.rows().to_vec()).unwrap_or_default()
}

/// A venue fill of the order `order_client_id`, as the journal's tail holds it.
fn tail_fill(order_client_id: &str, (side, qty, px, ts): (i32, f64, f64, i64)) -> FillEvent {
    FillEvent {
        trade_id: TradeId::prefixed("t-", format_args!("{order_client_id}")),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: COMMISSION,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: ts,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// **A restart resumes the `Snapshot`'s ledger and books the journal's TAIL on it** (the module doc's "A restart"):
/// the `Snapshot` held one lot and a closed row; a fill of the mount's order after it (journaled as a fill, nothing
/// else) is booked at assembly at the bar its clock counts, so the mount comes up with the row and BOTH lots, where
/// its restored position alone would be one lot at the average. The next close books against them as a run with
/// no restart does: the same rows as the simulator's ledger over every fill.
#[test]
fn a_restart_resumes_the_snaps_ledger_and_books_the_tail_on_it() {
    // The run before the restart, on the simulator's ledger: buy 2 at 100 (bar 1), sell 1 at 101 (bar 2), buy 1
    // at 102 (bar 3, after the Snapshot).
    let mut before = TradeClosedLedger::default();
    book(&mut before, (1, 2.0, 100.0, H), 1);
    book(&mut before, (-1, 1.0, 101.0, 2 * H), 2);
    let snap = vike_journal::JournalSnapshotClosedTrades {
        mount_id: "ledger".into(),
        archived: 0,
        rows: before.rows().to_vec(),
        lots: before.lots().iter().map(vike_trade_ledger::OpenLot::state).collect(),
        bar_clock: Some(vike_journal::JournalSnapshotBarClock {
            timestamp: 2 * H,
            index: 2,
            bar_ms: H,
            last_bar_width_ms: None,
        }),
    };
    let tail = vec![vike_journal::fold::TradeClosedTail::Fill {
        fill: tail_fill("after-snap", (1, 1.0, 102.0, 3 * H)),
        owner: Some("ledger".into()),
        margin_close: false,
        booked: None,
    }];
    book(&mut before, (1, 1.0, 102.0, 3 * H), 3);
    let attr = vike_journal::JournalSnapshotMountAttribution {
        mount_id: "ledger".into(),
        size: 2.0,
        average_price: 101.0,
        ..Default::default()
    };
    let mut rig = rig_with(vec![attr], vec![snap], tail);
    assert_eq!(
        lots_of(&rig),
        vec![(1, 1.0, 100.0), (1, 1.0, 102.0)],
        "both lots, not their average"
    );
    assert_eq!(rows_of(&rig), before.rows().to_vec(), "the Snapshot's row");
    assert!(rig.core.cold.pending_closed.is_empty(), "the mount took its ledger");
    let lot = &rig.core.hot.mount_closed[0].as_deref().expect("a ledger").lots()[1];
    assert_eq!(
        (lot.entry_bar, lot.entry_commission_left()),
        (3, COMMISSION),
        "the tail's bar and commission, as booked live"
    );

    decide(&mut rig, 3 * H, 103.0, Some((-1, 2.0)));
    fill(&mut rig, 0, 104.0, 4 * H);
    book(&mut before, (-1, 2.0, 104.0, 4 * H), 1);
    assert_eq!(
        rows_of(&rig),
        before.rows().to_vec(),
        "the close books as a run with no restart does"
    );
    assert_eq!(rows_of(&rig).len(), 3, "one row per lot it reached");
    let snapped = rig.core.closed_trades_for_snap();
    assert_eq!(
        (snapped.len(), snapped[0].rows.len(), snapped[0].lots.len()),
        (1, 3, 0),
        "the next Snapshot"
    );
}

/// The rig's sole engine liquidated at `px`: the venue's own `PositionLiquidated` of the whole one-way position.
fn liquidate(rig: &mut Rig, px: f64, commission: f64, ts: i64) {
    liquidate_of(rig, 0.0, px, commission, ts);
}

/// [`liquidate`] of the `qty` the venue's frame states (`0.0`: the whole position).
fn liquidate_of(rig: &mut Rig, qty: f64, px: f64, commission: f64, ts: i64) {
    let event = vike_model::events::PositionLiquidated {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty,
        liquidation_price: px,
        fee: commission,
        timestamp: ts,
        trade_id: Some("liq-1".into()),
        route_key: None,
        fee_currency: None,
    };
    rig.core.dispatch(Ingest::Event(Event::PositionLiquidated(event)));
}

/// **A LIQUIDATION of the mount's position enters its ledger** (the module doc's "What is booked"): the venue's
/// own, which reaches no strategy as a fill, closes the lots at the liquidation price with its commission, as the
/// simulator's ledger books its own liquidation, so the ledger and the account's position agree.
#[test]
fn a_venue_liquidation_closes_the_mounts_lots() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    liquidate(&mut rig, 90.0, 1.0, 2 * H);
    assert!(lots_of(&rig).is_empty(), "the liquidated position holds no lot");
    let rows = rows_of(&rig);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (rows[0].side, rows[0].entry_price, rows[0].exit_price, rows[0].qty),
        (1, 100.0, 90.0, 2.0)
    );
    assert_eq!(
        (rows[0].pnl, rows[0].commission),
        (-20.0, COMMISSION + 1.0),
        "the commission is its exit commission"
    );
}

/// **A venue LIQUIDATION moves the mount's share too** (the module doc's "What is booked"): the part its closed trades
/// book folds into its ledger row at the liquidation price, with its share of the liquidation's commission, so the
/// share is flat where the account is.
#[test]
fn a_venue_liquidation_folds_the_shares() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    liquidate(&mut rig, 90.0, 1.0, 2 * H);
    let share = &rig.core.hot.mount_attribution[0];
    assert_eq!(share.size, 0.0, "the liquidated share is flat");
    assert_eq!(share.realized_pnl, -20.0, "(90 − 100) × 2");
    assert_eq!(share.commissions_paid, COMMISSION + 1.0, "the entry's and the liquidation's");
}

#[path = "closed_trades/liquidation_shares.rs"]
#[cfg(test)]
mod liquidation_shares;

/// **A close of the account-wide margin call is a liquidation too, and an operator's ticket is not**: a fill of
/// an order no mount minted books into the mount's lots only when the margin call released it.
#[test]
fn a_margin_call_close_enters_the_ledger_and_an_operator_fill_does_not() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    // Two reduce-only market sells no mount minted: the operator's, then the margin call's.
    for _ in 0..2 {
        let req = vike_model::OrderRequest {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            reduce_only: true,
            ..Default::default()
        };
        unminted(&mut rig, req);
    }
    let order_client_id = rig.core.hot.engine.client.submissions[2].order_client_id;
    let close = rig
        .core
        .number_named(vike_order_sessions::test_support::name(order_client_id))
        .expect("the core numbered its submit");
    rig.core.cold.liquidation_order_client_ids.with(&mut rig.core.rare, |s| s.insert(close));
    fill(&mut rig, 1, 95.0, 2 * H);
    assert_eq!(
        lots_of(&rig),
        vec![(1, 2.0, 100.0)],
        "the operator's fill is not the mount's trade"
    );
    assert_eq!(rig.core.hot.mount_attribution[0].size, 2.0, "nor its share");
    // (the rig's mount hears its orders' events: the gate bit beside it is no container's)
    assert_eq!(
        rig.core.rare & !HEARS_ORDER_UPDATES,
        RARE_LIQUIDATION,
        "the close's bit takes its fill to the booking"
    );
    fill(&mut rig, 2, 94.0, 3 * H);
    assert_eq!(lots_of(&rig), vec![(1, 1.0, 100.0)], "the margin call's close is");
    assert_eq!(rig.core.hot.mount_attribution[0].size, 1.0, "and it moved the share");
    let rows = rows_of(&rig);
    assert_eq!((rows.len(), rows[0].exit_price, rows[0].qty), (1, 94.0, 1.0));
}

/// **A margin call's close of the whole position moves the share flat**: its fill, an order no mount minted, folds
/// into the mount's ledger row by the fill lane's value and commission, as its closed trades book it.
#[test]
fn a_margin_call_close_folds_the_shares_flat() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 2.0,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    };
    unminted(&mut rig, req);
    let order_client_id = rig.core.hot.engine.client.submissions[1].order_client_id;
    let close = rig
        .core
        .number_named(vike_order_sessions::test_support::name(order_client_id))
        .expect("the core numbered its submit");
    rig.core.cold.liquidation_order_client_ids.with(&mut rig.core.rare, |s| s.insert(close));
    fill(&mut rig, 1, 95.0, 2 * H);
    let share = &rig.core.hot.mount_attribution[0];
    assert_eq!(share.size, 0.0, "the share is flat");
    assert_eq!(share.realized_pnl, -10.0, "(95 − 100) × 2");
    assert_eq!(share.commissions_paid, 2.0 * COMMISSION, "the entry's and the close's");
    assert!(lots_of(&rig).is_empty(), "no lot left");
    assert_eq!(rows_of(&rig).len(), 1, "one closed row");
}

/// **An account FLATTEN is a forced close too**: its leg, an order no mount minted, closes the mount's lots and moves
/// its share flat, as the margin call's close does.
#[test]
fn an_account_flatten_folds_the_shares_flat() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    let flatten = OrderIntent::Flatten {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    };
    let _ = rig.core.handle(Ingest::Command(Command::Order(flatten)));
    assert_eq!(rig.core.hot.engine.client.submissions.len(), 2, "one flatten leg");
    fill(&mut rig, 1, 95.0, 2 * H);
    assert_eq!(rig.core.hot.mount_attribution[0].size, 0.0, "the share is flat");
    assert!(lots_of(&rig).is_empty(), "no lot left");
    let exits: Vec<_> = rows_of(&rig).iter().map(|r| (r.exit_price, r.qty)).collect();
    assert_eq!(exits, vec![(95.0, 2.0)], "one closed row, at the leg's fill");
}

/// **The PANIC BUTTON is a forced close too**: `MarketExit` expands to a flatten leg per held position, and that leg's
/// fill closes the mount's lots and moves its share flat.
#[test]
fn the_panic_button_folds_the_shares_flat() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    let exit = OrderIntent::MarketExit { venue: Some(vike_model::Venue::Sim), account: None };
    let _ = rig.core.handle(Ingest::Command(Command::Order(exit)));
    assert_eq!(rig.core.hot.engine.client.submissions.len(), 2, "one flatten leg");
    fill(&mut rig, 1, 95.0, 2 * H);
    assert_eq!(rig.core.hot.mount_attribution[0].size, 0.0, "the share is flat");
    assert!(lots_of(&rig).is_empty(), "no lot left");
    let exits: Vec<_> = rows_of(&rig).iter().map(|r| (r.exit_price, r.qty)).collect();
    assert_eq!(exits, vec![(95.0, 2.0)], "one closed row, at the leg's fill");
}

/// **A margin-call close the book caps is booked, and forgotten at its end** (B9): its part fill and its `Canceled`
/// in `CancelCause::VolumeCap`, folded in one pump, book the part into the mount's lots, and the close is forgotten at
/// that end though no fill of it ended it (`crates/vike-core/src/runtime/cold/closed_trades.rs`'s
/// `book_margin_call_fill` reads the close's end from its registry).
#[test]
fn a_capped_margin_call_close_is_booked_and_forgotten_at_its_end() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    };
    unminted(&mut rig, req);
    let order_client_id = rig.core.hot.engine.client.submissions[1].order_client_id;
    let close = rig
        .core
        .number_named(vike_order_sessions::test_support::name(order_client_id))
        .expect("the core numbered its submit");
    rig.core.cold.liquidation_order_client_ids.with(&mut rig.core.rare, |s| s.insert(close));
    // the venue takes the close (a cancel of an order still `Initialized` waits for its ack, W19g)
    let submitted = vike_model::events::OrderSubmitted { order_client_id, timestamp: 2 * H };
    rig.core.dispatch(Ingest::Event(Event::OrderSubmitted(submitted)));
    let accepted = vike_model::events::OrderAccepted {
        order_client_id,
        venue_order_id: Some("v-close".to_string().into()),
        timestamp: 2 * H,
    };
    rig.core.dispatch(Ingest::Event(Event::OrderAccepted(accepted)));
    let part = FillEvent {
        trade_id: TradeId::prefixed("t-", "capped"),
        order_client_id,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        last_qty: 0.5,
        last_price: 95.0,
        commission: COMMISSION,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 2 * H,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    let capped = vike_model::events::OrderCanceled {
        order_client_id,
        timestamp: 2 * H,
        error: None,
        cause: vike_model::events::CancelCause::VolumeCap,
        filled_qty: Some(0.5),
    };
    // one pump: both folded, then dispatched
    rig.core.hot.bus.publish(Event::Fill(part), &mut rig.core.hot.engine);
    rig.core.hot.bus.publish(Event::OrderCanceled(capped), &mut rig.core.hot.engine);
    rig.core.dispatch_applied_fills();
    assert_eq!(lots_of(&rig), vec![(1, 1.5, 100.0)], "the capped close's part is booked");
    assert!(!rig.core.cold.liquidation_order_client_ids.contains(close), "the close is forgotten");
    assert_eq!(rig.core.rare & RARE_LIQUIDATION, 0, "and its bit with it");
}

/// **A margin-call close filled 1 + 1 in one pump books BOTH fills, and is forgotten after the last** (B9-2): the
/// registry reads the close ended after the whole pump, so its first fill forgot it and the second was never booked
/// (`crates/vike-core/src/runtime/cold/closed_trades.rs`'s `book_margin_call_fill`).
#[test]
fn a_margin_call_close_filled_in_two_fills_of_one_pump_books_both() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    fill(&mut rig, 0, 100.0, H);
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    };
    unminted(&mut rig, req);
    let order_client_id = rig.core.hot.engine.client.submissions[1].order_client_id;
    let close = rig
        .core
        .number_named(vike_order_sessions::test_support::name(order_client_id))
        .expect("the core numbered its submit");
    rig.core.cold.liquidation_order_client_ids.with(&mut rig.core.rare, |s| s.insert(close));
    let submitted = vike_model::events::OrderSubmitted { order_client_id, timestamp: 2 * H };
    rig.core.dispatch(Ingest::Event(Event::OrderSubmitted(submitted)));
    let accepted = vike_model::events::OrderAccepted {
        order_client_id,
        venue_order_id: Some("v-close".to_string().into()),
        timestamp: 2 * H,
    };
    rig.core.dispatch(Ingest::Event(Event::OrderAccepted(accepted)));
    let half = |trade: &str, px: f64| FillEvent {
        trade_id: TradeId::prefixed("t-", trade),
        order_client_id,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        last_qty: 0.5,
        last_price: px,
        commission: COMMISSION,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 2 * H,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    let (first, last) = (half("a", 95.0), half("b", 94.0));
    let timestamp = 2 * H;
    // one pump: both fills and their lifecycle steps folded, then dispatched
    let partly = vike_model::events::OrderPartiallyFilled {
        order_client_id,
        fill: first.clone(),
        timestamp,
    };
    let filled = vike_model::events::OrderFilled { order_client_id, fill: last.clone(), timestamp };
    let engine = &mut rig.core.hot.engine;
    rig.core.hot.bus.publish(Event::Fill(first), engine);
    rig.core.hot.bus.publish(Event::OrderPartiallyFilled(partly), engine);
    rig.core.hot.bus.publish(Event::Fill(last), engine);
    rig.core.hot.bus.publish(Event::OrderFilled(filled), engine);
    rig.core.dispatch_applied_fills();
    assert_eq!(lots_of(&rig), vec![(1, 1.0, 100.0)], "both fills of the close are booked");
    let exits: Vec<_> = rows_of(&rig).iter().map(|r| (r.exit_price, r.qty)).collect();
    assert_eq!(exits, vec![(95.0, 0.5), (94.0, 0.5)], "each at its own price");
    assert!(!rig.core.cold.liquidation_order_client_ids.contains(close), "the close is forgotten");
    assert_eq!(rig.core.rare & RARE_LIQUIDATION, 0, "and its bit with it");
}

/// The venue takes `order_client_id` (submitted, accepted) and fills it in `parts` of `(qty, price)` on `side` at `ts`,
/// each part its own message, then ends it in one more: an `OrderFilled` of the parts' whole size under the LAST part's
/// trade id. Each message goes through `handle`, the run loop's door: its fold, then the deliveries it owes.
fn filled_in_messages(
    rig: &mut Rig,
    order_client_id: vike_model::orders::client_id::OrderIdKey,
    side: i32,
    parts: &[(f64, f64)],
    ts: i64,
) {
    let submitted = vike_model::events::OrderSubmitted { order_client_id, timestamp: ts };
    let _ = rig.core.handle(Ingest::Event(Event::OrderSubmitted(submitted)));
    let accepted = vike_model::events::OrderAccepted {
        order_client_id,
        venue_order_id: Some("v-parts".to_string().into()),
        timestamp: ts,
    };
    let _ = rig.core.handle(Ingest::Event(Event::OrderAccepted(accepted)));
    let part = |n: usize, (qty, px): (f64, f64)| FillEvent {
        trade_id: TradeId::prefixed("t-", format_args!("{ts}-{n}")),
        order_client_id,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: COMMISSION,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: ts,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    let mut last = None;
    for (n, &qty_px) in parts.iter().enumerate() {
        let fill = part(n, qty_px);
        let _ = rig.core.handle(Ingest::Event(Event::Fill(fill.clone())));
        last = Some(fill);
    }
    let size: f64 = parts.iter().map(|(qty, _)| qty).sum();
    let fill = FillEvent { last_qty: size, commission: 0.0, ..last.expect("a part") };
    let end = vike_model::events::OrderFilled { order_client_id, fill, timestamp: ts };
    let _ = rig.core.handle(Ingest::Event(Event::OrderFilled(end)));
}

/// **Two bare fills, each its own message, then the order's end under the LAST fill's trade id: the mount hears both
/// fills and then ONE `Filled`, and a margin-call close of that shape books both its fills** (a pin of what the core
/// already does). It is the shape a venue whose fills and order ends come from different streams hands the core once
/// it holds each end for its fills (`crates/bridges/hyperliquid/src/execution/registry.rs`'s
/// `OrderClientIdVenueRegistry`): each fill reads its order still open, so none ends it, and the end is told by the
/// engine's capture of a wrap whose trade id is a fill it folded (`crates/vike-execution/src/execution_engine/fold.rs`).
#[test]
fn two_fills_each_its_own_message_then_the_end_under_the_last_ones_id_end_the_order_once() {
    let mut rig = rig(Vec::new());
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    let own = rig.core.hot.engine.client.submissions[0].order_client_id;
    filled_in_messages(&mut rig, own, 1, &[(1.0, 100.0), (1.0, 100.0)], H);
    let heard: Vec<&str> =
        rig.reads.lock().unwrap().iter().map(|r| r.0).filter(|h| *h != "bar").collect();
    assert_eq!(heard, ["fill", "fill", "filled"], "both fills, then the order's one end");
    assert_eq!(lots_of(&rig).iter().map(|l| l.1).sum::<f64>(), 2.0, "both fills are the mount's");

    // the margin call's close of 1, filled 0.5 + 0.5 the same way
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    };
    unminted(&mut rig, req);
    let order_client_id = rig.core.hot.engine.client.submissions[1].order_client_id;
    let close = rig
        .core
        .number_named(vike_order_sessions::test_support::name(order_client_id))
        .expect("the core numbered its submit");
    rig.core.cold.liquidation_order_client_ids.with(&mut rig.core.rare, |s| s.insert(close));
    filled_in_messages(&mut rig, order_client_id, -1, &[(0.5, 95.0), (0.5, 94.0)], 2 * H);
    assert_eq!(lots_of(&rig).iter().map(|l| l.1).sum::<f64>(), 1.0, "both fills of the close");
    let exits: Vec<_> = rows_of(&rig).iter().map(|r| (r.exit_price, r.qty)).collect();
    assert_eq!(exits, vec![(95.0, 0.5), (94.0, 0.5)], "each at its own price");
}
