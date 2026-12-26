//! **The boot restore of a large journal stays linear in it** (journal retention, point 4): `restore_for_boot`, end to
//! end, on a journal eight times larger costs at most [`MAX_RATIO`] times as much time on a CPU, and the larger one
//! stays under [`CEILING`] of wall time. A linear restore costs at most 8 times as much (less with a fixed part) and a
//! quadratic one up to 64 times, so the ratio catches an O(n²) on a shared box where an absolute bound alone would
//! not: `crates/vike-core/src/replay/owed.rs`'s `mounts_by_code` compared every strategy order of the WHOLE journal
//! with every other (#3266), and the CI box's boot on a 2.1 GB journal (4 M records, 833,260 orders of one mount) spun in
//! it for about an hour before #3491.
//!
//! **Time on a CPU, not wall time**: the restore runs on the calling thread, and the kernel's count of its time on a
//! CPU ([`on_cpu`]) leaves out what a busy box adds, a wait for a CPU and a slow disk (about half of a restore's wall
//! time on a lane, alone). Wall time against a bound of 12 went red once at 12.38 (2026-12-10, a `just ci` on a
//! loaded the CI box, on code that measured 4 to 6 before and after), and with #3491's fix reverted it still passed, at
//! 6 to 7.3: the check was both flaky and blind.
//!
//! Why eight and not four, and why orders the venue rejects: in a debug build the quadratic term outweighs the linear
//! one only past some thousands of orders. A journal of acknowledged, cancelled orders alone (11 records an order) with
//! a step of 4 let the check through (measured 2026-11-24, #3491's fix reverted: 5.0, under a bound of 6). The orders
//! `mounts_by_code` pairs are the ones a restore reads: those the newest `Snapshot`'s registries hold, which keep every
//! order a venue answered (decision 0207), and those its tail mints. An order the gate refuses never enters a
//! registry, so it counts only while it sits in the tail, and it cost half the time of writing the journals: an order
//! of [`REJECTED`], which the venue rejects at once, is a registry's order for four records. Measured 2026-12-10 on a
//! the CI box lane, alone at load averages of 11 to 16 and beside 48 threads of this binary's other tests at 26 to 62, seven
//! runs each (2,244 orders held by the smaller journal's last `Snapshot`): 3.4 to 4.2 with the fix (about 0.2 s and
//! 0.8 s on a CPU, alone) and 11.2 to 20.9 with it reverted (3.9 to 8.9 s); at twice the size, 4.8 and 29.4.
//!
//! The journal is a real core's, through the real journal writer: three mounts re-quote on every quote tick on two
//! accounts of one venue (`sim`, `sim#ALT`), a cancel and a new order three ticks in four and a re-price on the
//! fourth, plus [`REJECTED`] orders, under a v2 order client id session, against a venue that rejects those and
//! acknowledges, re-prices, cancels and fills every [`FILL_EVERY`]-th of the others, each fold with its execution
//! reports. Cadence `Snapshot`s fall at the same fractions of both journals, so their tails and the registries their
//! `Snapshot`s carry scale with them too (what a restore that reads only the latest `Snapshot` and its tail still
//! reads), and the run ends in a crash: the exit `Snapshot` is cut, so the restore refolds a tail and reads what the
//! execution stream is owed. Each journal is restored [`ROUNDS`] times from a fresh copy (a full restore prunes the
//! segments its base supersedes), the two sizes interleaved and the fastest of each kept, so a busy moment of the box
//! does not land on one size only.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};
use vike_model::Venue;

use vike_core::replay::{RestoreOutcome, restore_for_boot};
use vike_core::{CoreConfig, LiveBroker, Mount, spawn_core_multi};
use vike_execution::testing::{accept_submit, canceled};
use vike_execution::{Account, BalanceMode, Engine, ExecutionClient, MarkSource};
use vike_journal::{Journal, JournalRecord};
use vike_marketdata::TickQuote;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{Event, FillEvent, OrderModified, OrderRejected, PositionSide, TradeId};
use vike_model::orders::client_id::OrderClientIdStrategyCode;
use vike_model::{MS_PER_DAY, OrderRequest, RiskLimits, Strategy};
use vike_model::{OrderBroker, OrderPlacement, OrderStrategyId};
use vike_risk::RiskGate;

use crate::kit::events::sim_quote;
use crate::kit::journal::{copy_journal_files, journal_at};
use crate::scratch::Scratch;
use vike_model::SymbolId;

/// Quote ticks of the smaller journal; the larger one has [`SIZE_STEP`] times as many ([`STEP_MS`] says how far that
/// may grow).
const TICKS: u64 = 280;
const SIZE_STEP: u64 = 8;
/// The venue fills every this-many-th order it accepts.
const FILL_EVERY: u64 = 5;
/// The orders a mount sends on every tick that the venue rejects at once, at [`REJECTED_QTY`] units each: four records
/// an order (`StrategySubmit`, `MintedSubmit`, the venue's rejection and its `ExecutionReport`) and one fence wait,
/// fewer of both than a resting order's, and its engine's registry keeps it, so it makes the orders a restore pairs
/// many for a size a test affords.
const REJECTED: u64 = 2;
/// The size of an order the venue rejects.
const REJECTED_QTY: f64 = 2.0;
/// A cadence `Snapshot` every this many records per quote tick. A tick journals about 56 records (three mounts' orders,
/// the venue's answers and their reports), so each journal takes nine and a tail of about 3%. The tail is kept short
/// because its refold is the dearest linear work of a restore.
const CADENCE_PER_TICK: u64 = 6;
/// The core's clock moves this much on every read (about one a tick). Past some size of the larger journal the
/// restore's work stopped growing with it and the ratio measured nothing (2026-12-10, #3491's fix reverted, with about
/// two orders a tick reaching the venue: between 6,000 and 9,000 ticks at a second a read, between 9,000 and 12,000 at
/// this step); the larger journal here is [`SIZE_STEP`] times [`TICKS`] ticks, well below either.
const STEP_MS: i64 = 250;
/// A `Snapshot` must fit a segment, and the late-retry memory it carries (every id that ended within a day, up to
/// 65,536) outgrows the 1 MiB the small suites take.
const SEGMENT_BYTES: u64 = 8 << 20;
/// Day 20,000 of the epoch: the first record.
const T0: i64 = 20_000 * MS_PER_DAY;
const SESSION: &str = "W00000000abcd";
const ALT: &str = "sim#ALT";
const ROUNDS: usize = 3;
/// A linear restore, `F + a·n` with any fixed part `F`, costs at most [`SIZE_STEP`] times as much on a CPU; a
/// quadratic one up to its square.
const MAX_RATIO: f64 = SIZE_STEP as f64;
/// About ten times the larger restore's wall time on a busy lane.
const CEILING: Duration = Duration::from_secs(60);

/// The venue of the session: it rejects every order of [`REJECTED_QTY`] units at once, and acknowledges every other,
/// re-prices one in place, cancels one at once, and fills every [`FILL_EVERY`]-th one it accepts, whole, at its limit.
#[derive(Default)]
struct QuotingVenue {
    events: VecDeque<Event>,
    sent: u64,
}

impl ExecutionClient for QuotingVenue {
    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &std::sync::Arc<vike_model::orders::client_id::OrderSessions>,
    ) -> Result<(), &'static str> {
        if request.qty == REJECTED_QTY {
            self.events.push_back(Event::OrderRejected(OrderRejected {
                order_client_id: request.order_client_id,
                timestamp: request.timestamp,
                cause: None,
                error: None,
            }));
            return Ok(());
        }
        accept_submit(&mut self.events, request);
        self.sent += 1;
        if self.sent.is_multiple_of(FILL_EVERY) {
            self.events.push_back(Event::Fill(FillEvent {
                trade_id: TradeId::new(format!(
                    "{}-fill",
                    vike_model::test_support::name(request.order_client_id)
                ))
                .expect("non-empty"),
                order_client_id: request.order_client_id,
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: request.side,
                last_qty: request.qty,
                last_price: request.price.unwrap_or(100.0),
                commission: 0.01,
                commission_asset: vike_model::Asset::from_word("USDT"),
                liquidity_side: "maker".into(),
                timestamp: request.timestamp,
                mark_price: None,
                position_side: PositionSide::Both,
            }));
        }
        Ok(())
    }
    fn cancel(
        &mut self,
        key: vike_model::orders::client_id::OrderIdKey,
        sessions: &std::sync::Arc<vike_model::orders::client_id::OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        let order_client_id = &sessions.render(key);
        self.events.push_back(canceled(order_client_id.as_str(), 0));
        Ok(())
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        _sessions: &std::sync::Arc<vike_model::orders::client_id::OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        self.events.push_back(Event::OrderModified(OrderModified {
            order_client_id: order.order_client_id,
            venue_order_id: None,
            new_qty,
            new_price,
            new_trigger_price: None,
            timestamp: 0,
        }));
        Ok(())
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
}

/// A market maker's quote loop: on every quote tick it cancels the order it rests and rests a new one on the other
/// side, and every fourth tick it re-prices the one it rests instead. On every tick it also sends [`REJECTED`] orders,
/// which the venue rejects.
#[derive(Default)]
struct Requoter {
    ticks: u64,
    resting_b: bool,
    /// The id of the order it rests (decision 0313: what its place returned).
    resting: Option<OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for Requoter {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, quote: &TickQuote) {
        self.ticks += 1;
        let limit = OrderPlacement::Limit { price: quote.bid };
        for _ in 0..REJECTED {
            broker.place(SymbolId::OWN, "rejected", 1, REJECTED_QTY, limit, false);
        }
        if self.ticks.is_multiple_of(4) {
            if let Some(resting) = self.resting {
                broker.modify(resting, None, Some(quote.bid - 0.5), None);
            }
            return;
        }
        if let Some(resting) = self.resting {
            broker.cancel(resting);
        }
        self.resting_b = !self.resting_b;
        let (label, side) = if self.resting_b { ("b", 1) } else { ("a", -1) };
        self.resting = Some(broker.place(SymbolId::OWN, label, side, 1.0, limit, false));
    }
}

/// A sim/BTCUSDT engine on the default account or `route_key`'s, holding a mark of 100.
fn engine(route_key: Option<&str>) -> Engine<QuotingVenue> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        QuotingVenue::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_model::test_support::table());
    engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    if let Some(key) = route_key {
        engine.route_key = vike_execution::testing::account_key(key);
    }
    engine
}

/// A [`Requoter`] mounted on sim/BTCUSDT's `account`, minting under strategy code `code`.
fn maker(code: &str, account: AccountLabel, id: &str) -> Mount {
    Mount {
        order_client_id_code: OrderClientIdStrategyCode::parse(code),
        account: Some(account),
        symbols: Vec::new(),
        controller_id: Some(id.into()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(Requoter::default()).into(),
    }
}

/// The session of `ticks` quote ticks, journaled at `dir` and stopped cleanly. Returns the core's clock at the end.
fn write_session(dir: &Path, ticks: u64) -> i64 {
    let now = Arc::new(AtomicI64::new(T0));
    let clock = Arc::clone(&now);
    let alt = AccountLabel::parse("ALT").expect("a label");
    let config = CoreConfig {
        order_client_id_session: Some((SESSION.into(), 0)),
        strategy: Some(maker("0001", AccountLabel::Default, "maker-a")),
        extra_mounts: vec![
            maker("0002", AccountLabel::Default, "maker-b"),
            maker("0003", alt, "maker-c"),
        ],
        clock: Box::new(move || clock.fetch_add(STEP_MS, Ordering::Relaxed)),
        seed_cash: 1_000_000.0,
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(dir, SEGMENT_BYTES, ticks * CADENCE_PER_TICK)),
        ..CoreConfig::default()
    };
    let handle = spawn_core_multi(engine(None), vec![(1_000_000.0, engine(Some(ALT)))], config);
    let quotes = handle.tick_sender();
    for i in 0..ticks {
        let px = 100.0 + (i % 5) as f64 * 0.1;
        quotes.quote(sim_quote(px, now.load(Ordering::Relaxed))).expect("the core runs");
    }
    handle.shutdown_and_join();
    now.load(Ordering::Relaxed)
}

/// The journal at `src` as a crash just before its exit `Snapshot` leaves it, at `dst`: the segments copied (not
/// their durable copies, which would mend the cut) and the last frame of the last one, the exit `Snapshot`, zeroed. A
/// kill mid-frame leaves no length, so the read ends clean there.
fn crash_copy(src: &Path, dst: &Path) {
    copy_journal_files(src, dst);
    let mut segments: Vec<PathBuf> = std::fs::read_dir(dst)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "vjl"))
        .collect();
    segments.sort();
    let last = segments.pop().expect("a segment");
    let mut bytes = std::fs::read(&last).unwrap();
    // `[length][check][payload]` frames after the 16-byte header, until a zero length
    let (mut at, mut start) = (16usize, 16usize);
    while let Some(len) = bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        && len > 0
    {
        start = at;
        at += 8 + len as usize;
    }
    bytes[start..at].fill(0);
    std::fs::write(&last, bytes).unwrap();
}

/// The counts the test says and the shape it checks before it believes a timing: the crash copy at `dir` ends in a
/// tail (the exit `Snapshot` is gone) after at least two cadence `Snapshot`s, and that tail holds a fiftieth of the
/// journal and every kind of record the session writes.
fn shape(dir: &Path) -> String {
    let records =
        Journal::read_all(dir, &vike_model::test_support::table()).expect("the crash copy reads");
    let is_snapshot = |r: &JournalRecord| matches!(r, JournalRecord::Snapshot { .. });
    let snapshots = records.iter().filter(|r| is_snapshot(r)).count();
    let base = records.iter().rposition(is_snapshot).expect("a cadence Snapshot");
    let tail = &records[base + 1..];
    let has = |pick: fn(&JournalRecord) -> bool| tail.iter().any(pick);
    let event = |pick: fn(&Event) -> bool| {
        tail.iter().any(|r| {
            matches!(r, JournalRecord::Command { message, .. } if message.venue_event().is_some_and(pick))
        })
    };
    let minted = records.iter().filter(|r| matches!(r, JournalRecord::MintedSubmit { .. })).count();
    let held = match &records[base] {
        JournalRecord::Snapshot { order_client_id_mounts, .. } => order_client_id_mounts.len(),
        _ => 0,
    };
    let said = format!(
        "{} records, {snapshots} Snapshots, a tail of {}, {minted} orders minted, {held} held by the last Snapshot",
        records.len(),
        tail.len()
    );
    assert!(has(|r| matches!(r, JournalRecord::StrategySubmit { .. })), "no submit: {said}");
    assert!(has(|r| matches!(r, JournalRecord::MintedSubmit { .. })), "no mint: {said}");
    assert!(has(|r| matches!(r, JournalRecord::ExecutionReport { .. })), "no report: {said}");
    assert!(event(|e| matches!(e, Event::Fill(_))), "the tail fills: {said}");
    assert!(event(|e| matches!(e, Event::OrderModified(_))), "the tail re-prices: {said}");
    assert!(event(|e| matches!(e, Event::OrderCanceled(_))), "the tail cancels: {said}");
    assert!(snapshots >= 2, "two cadence Snapshots: {said}");
    assert!(tail.len() * 50 >= records.len(), "a fiftieth in the tail: {said}");
    // what the ratio catches an O(n²) in: the orders the last `Snapshot`'s registries hold and the tail mints, about
    // eight a tick, most of them rejected
    assert!(minted as u64 >= 5 * TICKS, "the orders mint: {said}");
    assert!(held as u64 >= 6 * TICKS, "the registries hold them: {said}");
    said
}

/// The calling thread's time on a CPU so far, `/proc/thread-self/schedstat`'s first field (Linux, in ns): a wait for a
/// CPU on a busy box is not in it. `None` where the kernel keeps no such file.
fn on_cpu() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    stat.split_whitespace().next()?.parse().ok().map(Duration::from_nanos)
}

/// What `restore_for_boot` costs on a crash copy of the journal at `src`, the restart's clock at `now_ms`: its time on
/// a CPU (its wall time where the kernel tells none; the restore runs on the calling thread), then its wall time.
fn timed_restore(src: &Path, now_ms: i64) -> (Duration, Duration) {
    let dir = Scratch::reserved("restore-budget-copy");
    crash_copy(src, &dir);
    let scratch = Scratch::created("restore-budget-scratch");
    let journal = journal_at(&dir, SEGMENT_BYTES, 1_000);
    let (cpu_before, started) = (on_cpu(), Instant::now());
    let restored =
        restore_for_boot(Some(&journal), &scratch, now_ms, &[]).expect("the journal reads");
    let wall = started.elapsed();
    let cpu = cpu_before.zip(on_cpu()).map_or(wall, |(before, after)| after - before);
    assert_eq!(restored.outcome(), &RestoreOutcome::Full, "{:?}", restored.notes());
    (cpu, wall)
}

#[test]
fn the_boot_restore_of_an_eight_times_larger_journal_costs_at_most_eight_times_as_much() {
    let small = Scratch::reserved("restore-budget-small");
    let large = Scratch::reserved("restore-budget-large");
    let started = Instant::now();
    let small_end = write_session(&small, TICKS);
    let large_end = write_session(&large, SIZE_STEP * TICKS);
    let written = started.elapsed();
    // the larger journal is the same session for longer, at the same cadence: one read is enough
    let shape_dir = Scratch::reserved("restore-budget-shape");
    crash_copy(&small, &shape_dir);
    let small_shape = shape(&shape_dir);
    let fastest = |a: (Duration, Duration), b: (Duration, Duration)| (a.0.min(b.0), a.1.min(b.1));
    let (mut small_best, mut large_best) =
        ((Duration::MAX, Duration::MAX), (Duration::MAX, Duration::MAX));
    for _ in 0..ROUNDS {
        small_best = fastest(small_best, timed_restore(&small, small_end + 60_000));
        large_best = fastest(large_best, timed_restore(&large, large_end + 60_000));
    }
    let ((small_cpu, small_wall), (large_cpu, large_wall)) = (small_best, large_best);
    let ratio = large_cpu.as_secs_f64() / small_cpu.as_secs_f64();
    let wall_ratio = large_wall.as_secs_f64() / small_wall.as_secs_f64();
    let said = format!(
        "small: {small_shape}, restored in {small_cpu:?} on a CPU ({small_wall:?} wall); large: {SIZE_STEP} times the \
         ticks, restored in {large_cpu:?} on a CPU ({large_wall:?} wall); ratio {ratio:.2} ({wall_ratio:.2} wall); \
         both written in {written:?}"
    );
    eprintln!("{said}");
    assert!(large_wall < CEILING, "over the {CEILING:?} ceiling: {said}");
    assert!(ratio <= MAX_RATIO, "superlinear (linear is 8, quadratic 64): {said}");
}
