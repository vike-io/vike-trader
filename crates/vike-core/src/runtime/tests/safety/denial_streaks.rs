//! **Repeated gate denials of one strategy order are COUNTED in the journal, not written three records each**
//! (`crates/vike-core/src/runtime/journaling/denial_streaks.rs`, journal format 35). White-box: a mounted strategy on an
//! engine keeps sending a buy the gate refuses (the engine is halted by a journaled command), as the production maker re-sent a
//! quote over its exposure ceiling. Pinned: ten thousand denials journal a handful of records while the live core
//! still mints, lists and delivers each one; a crash before the counts are written restores a session that never
//! mints a counted denial's id again; and a session of counted denials restores and replays to exactly the live state,
//! as the same session journaled whole (the journal before format 35, still 34) does. And their WARN, read through
//! the capture door: a key's first denial logged in full, its repeats counted into one summary a window, said by the
//! risk clock when the flood stops, two keys apart, a strategy's modify alike and the door's still per order; a
//! modify the spot cash rule refuses alike; the count said at a `Snapshot` on a core with no risk clock and at the
//! stop; no marker or engine slot left by a panic; the door's and a batch's submits still said per order; and the
//! drain's trading-status refusals said through the same log.

use std::collections::HashSet;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::*;
use crate::replay::{RestoreOutcome, replay_offline, restore_for_boot};
use crate::runtime::denial_streaks::{DENIAL_RANGE, DENIAL_WINDOW_MS};
use crate::runtime::test_support::core_of;
use crate::scratch::Scratch;
use vike_execution::EngineSnapshot;
use vike_execution::execution_engine::ModifyDenialSlot;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_journal::{Journal, JournalFileConfig, JournalRecord};
use vike_log::capture::{CapturedEvent, captured};
use vike_model::events::{FillEvent, OrderAccepted, OrderSubmitted, PositionSide, TradeId};
use vike_model::orders::client_id::OrderClientIdGenerator;

const VENUE: Venue = Venue::Bybit;
const SYMBOL: &str = "BTCUSDT.P";

fn journal(dir: &Scratch) -> JournalConfig {
    JournalConfig {
        dir: dir.to_path_buf(),
        file: JournalFileConfig { segment_bytes: 4 << 20, flush_every: 64 },
        // no cadence `Snapshot` inside a session: the counts are written by the test's own
        snapshot_every: u64::MAX,
    }
}

/// A strategy that does nothing on its own: the test lowers its intents.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

fn config(dir: &Scratch, session: Option<&str>) -> CoreConfig {
    CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(|| 5_000_i64),
        order_client_id_session: session.map(|s| (s.to_string(), 0)),
        strategy: Some(crate::testkit::mount_of(VENUE, SYMBOL, "1m", Box::new(Idle))),
        journal_fence_waits_out_stalls: true,
        journal: Some(journal(dir)),
        ..CoreConfig::default()
    }
}

fn core(config: CoreConfig) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core_of(
        engine_on(VENUE, SYMBOL, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    c.hot.engine.collect_applied_fills = true;
    c
}

/// A fresh v2 order client id session, the shape a live node mints under.
fn v2_session() -> String {
    OrderClientIdGenerator::new_v2(None).state().0
}

fn bid(price: f64) -> OrderIntent {
    OrderIntent::Submit(Box::new(vike_model::OrderRequest {
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        ..Default::default()
    }))
}

/// Halt or resume trading through the journaled door, so a refold sees it too.
fn trading(c: &mut CoreThread<RecordingClient<OrderSessions>>, state: TradingState) {
    c.dispatch(Ingest::Command(Command::SetTradingState(state)));
}

/// The strategy's `n` bids the halted engine refuses, at `now..`: the ids it was handed.
fn denied(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    n: i64,
    now: i64,
) -> Vec<OrderClientId> {
    (0..n).map(|t| c.apply_strategy_intent(bid(100.0), now + t, 0).remove(0)).collect()
}

/// `(StrategySubmit, MintedSubmit, ExecutionReport of one of `ids`, DeniedRepeat records, their counts summed)`.
fn kinds(dir: &Scratch, ids: &HashSet<OrderClientId>) -> (usize, usize, usize, usize, u64) {
    let mut out = (0, 0, 0, 0, 0);
    for r in Journal::read_all(dir, &vike_order_sessions::test_support::table()).unwrap() {
        match r {
            JournalRecord::StrategySubmit { .. } => out.0 += 1,
            JournalRecord::MintedSubmit { .. } => out.1 += 1,
            JournalRecord::ExecutionReport { report, .. }
                if ids
                    .contains(&vike_order_sessions::test_support::name(report.order_client_id)) =>
            {
                out.2 += 1;
            }
            JournalRecord::DeniedRepeat { repeat, .. } => {
                out.3 += 1;
                out.4 += repeat.count;
            }
            _ => {}
        }
    }
    out
}

/// **Ten thousand identical denials journal a handful of records, not thirty thousand**: the first is journaled
/// whole (its `StrategySubmit`, `MintedSubmit` and `Denied` report), the rest are counted in two `DeniedRepeat`s
/// (the range's reservation and the count the `Snapshot` writes). Live, nothing changed: each one got an id of its
/// own, was listed for the alert and reached its strategy, and none reached the venue.
#[test]
fn ten_thousand_identical_denials_journal_a_handful_of_records() {
    let dir = Scratch::reserved("vco-denials-count");
    let mut c = core(config(&dir, Some(&v2_session())));
    c.write_snap(1);
    trading(&mut c, TradingState::Halted);
    let n = 10_000;
    let ids: HashSet<OrderClientId> = denied(&mut c, n, 10).into_iter().collect();

    assert_eq!(ids.len(), n as usize, "every denial has an id of its own");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reached the venue");
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    assert_eq!(listed.last().map(|d| d.sequence), Some(n as u64), "each one listed for the alert");
    let heard = c
        .hot
        .engine
        .order_events
        .iter()
        .filter(|e| matches!(e.event.kind, vike_model::OrderEventKind::Denied { .. }))
        .count();
    assert_eq!(heard, n as usize, "each one heard by its strategy");
    c.write_snap(20_000);
    drop(c);

    let (strategy, minted, reports, repeats, counted) = kinds(&dir, &ids);
    assert_eq!((strategy, minted, reports), (1, 1, 1), "the first denial journaled whole");
    assert_eq!(counted, n as u64 - 1, "every other one counted");
    assert_eq!(repeats, 2, "in the range's reservation and the count before the Snapshot");
    assert!(
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().len() < 10,
        "a handful of records"
    );
    assert_eq!(
        Journal::latest_segment_version(&dir).unwrap(),
        Some(50),
        "a typed segment: the format-35 door raises nothing"
    );
}

/// **A crash before the counts are written never mints a counted denial's id again**: the range the counted ids came
/// from was journaled before the first of them, so the boot restore resumes the session past it, and the restarted
/// core's orders, admitted or denied, all get new ids.
#[test]
fn a_restart_after_a_crash_never_mints_a_counted_denials_id_again() {
    let dir = Scratch::reserved("vco-denials-crash");
    let session = v2_session();
    let mut c = core(config(&dir, Some(&session)));
    c.write_snap(1);
    trading(&mut c, TradingState::Halted);
    let mut handed: HashSet<OrderClientId> = denied(&mut c, 50, 10).into_iter().collect();
    drop(c); // a crash: no exit `Snapshot`, the count of the last 49 never written

    let tmp = Scratch::created("vco-denials-crash-tmp");
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal(&dir)), &tmp, 5_000, &[]).unwrap();
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let mut booted = config(&dir, None);
    restore.apply_to(&mut booted);
    let mut c = core(booted);
    assert_eq!(c.hot.order_client_id_gen.state().0, session, "premise: the session was resumed");
    assert!(
        c.hot.order_client_id_gen.sequence() > DENIAL_RANGE,
        "past the range: {}",
        c.hot.order_client_id_gen.sequence()
    );

    trading(&mut c, TradingState::Halted);
    let again = denied(&mut c, 50, 1_000);
    trading(&mut c, TradingState::Active);
    let admitted: Vec<OrderClientId> =
        (0..5).map(|t| c.apply_strategy_intent(bid(99.0), 2_000 + t, 0).remove(0)).collect();
    assert_eq!(c.hot.engine.client.submissions.len(), 5, "premise: the bids were sent");
    for id in again.into_iter().chain(admitted) {
        assert!(handed.insert(id.clone()), "{id} was handed out before the crash");
    }
}

/// **A counted denial's id is its range's next number, minted on the one generator set aside there**: under a fixed
/// session the denied ids run on from the first, one sequence number each (the ids the generator swapped in for the
/// range minted, pinned), and the session's sequence is past the range, where the reservation put it.
#[test]
fn counted_denials_mint_their_ranges_ids_in_order() {
    let dir = Scratch::reserved("vco-denials-ids");
    let mut c = core(config(&dir, Some("W00000000abcd")));
    c.write_snap(1);
    trading(&mut c, TradingState::Halted);
    let ids = denied(&mut c, 5, 10);
    assert_eq!(
        ids,
        [
            "S00000000000000abcdOL",
            "S00000000000000abceOL",
            "S00000000000000abcfOL",
            "S00000000000000abcgOL",
            "S00000000000000abchOL",
        ]
    );
    assert_eq!(c.hot.order_client_id_gen.sequence(), 1 + DENIAL_RANGE);
}

/// What a test compares of an engine: the digest, the positions and the orders (id, status, price, filled).
#[derive(Debug, PartialEq)]
struct State {
    digest: u64,
    positions: serde_json::Value,
    orders: Vec<(OrderClientId, String, Option<f64>, f64)>,
}

fn state(e: &EngineSnapshot) -> State {
    State {
        digest: vike_order_sessions::test_support::in_table(|| {
            vike_execution::state_hash(std::slice::from_ref(e))
        }),
        positions: serde_json::to_value(&e.account.positions).unwrap(),
        orders: e
            .registry
            .iter()
            .map(|(id, o)| (id.clone(), format!("{:?}", o.status), o.request.price, o.filled_qty))
            .collect(),
    }
}

const ROUNDS: u32 = 6;
const DENIED_PER_ROUND: i64 = 25;

/// The session: per round, the halted engine refuses 25 bids, trading resumes, one bid is admitted and filled. `whole`
/// journals every denial whole, as before format 35. Returns the core, before any exit `Snapshot`.
fn session(dir: &Scratch, whole: bool) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core(config(dir, Some("cafef00d")));
    c.cold.journal_every_denial = whole;
    c.write_snap(1); // the restore's base
    let mut t = 10;
    for round in 0..ROUNDS {
        trading(&mut c, TradingState::Halted);
        denied(&mut c, DENIED_PER_ROUND, t);
        t += DENIED_PER_ROUND;
        trading(&mut c, TradingState::Active);
        let id = c.apply_strategy_intent(bid(99.0), t, 0).remove(0);
        c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            timestamp: t + 1,
        })));
        c.dispatch(Ingest::Event(Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            venue_order_id: Some(format!("v{round}").into()),
            timestamp: t + 2,
        })));
        c.dispatch(Ingest::Event(Event::Fill(FillEvent {
            trade_id: TradeId::prefixed("t-", &id),
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            venue: VENUE,
            symbol: SYMBOL.into(),
            side: 1,
            last_qty: 1.0,
            last_price: 99.0,
            commission: 0.01,
            commission_asset: vike_model::Asset::from_word("USDT"),
            liquidity_side: "maker".to_string().into(),
            timestamp: t + 3,
            mark_price: None,
            position_side: PositionSide::Both,
        })));
        c.dispatch_applied_fills();
        t += 10;
    }
    c
}

/// **A crash restore of the counted journal rebuilds the live state, as one of the whole journal does**: the same
/// positions, and, past every range a counted denial took its id from, the same orders under the ids the live core
/// minted. Both are typed and stamped the base (42), which no lazy step raises.
#[test]
fn the_counted_journal_restores_the_state_the_whole_one_does() {
    let (whole_dir, counted_dir) =
        (Scratch::reserved("vco-denials-whole"), Scratch::reserved("vco-denials-counted"));
    let (whole, counted) = (session(&whole_dir, true), session(&counted_dir, false));
    let (whole_live, counted_live) =
        (whole.hot.engine.snapshot_state(), counted.hot.engine.snapshot_state());
    assert_eq!(
        state(&whole_live).positions,
        state(&counted_live).positions,
        "the live runs hold the same book"
    );
    assert!(counted_live.account.positions.iter().any(|(_, p)| p.size > 0.0), "premise: fills");
    drop((whole, counted)); // a crash: no exit `Snapshot`

    assert_eq!(Journal::latest_segment_version(&whole_dir).unwrap(), Some(50));
    assert_eq!(Journal::latest_segment_version(&counted_dir).unwrap(), Some(50));
    let records = |dir: &Scratch| {
        Journal::read_all(dir, &vike_order_sessions::test_support::table()).unwrap().len()
    };
    assert!(records(&counted_dir) * 4 < records(&whole_dir), "the counted journal is the smaller");

    for (dir, live) in [(&whole_dir, &whole_live), (&counted_dir, &counted_live)] {
        let tmp = Scratch::created("vco-denials-restore-tmp");
        let restore =
            restore_for_boot::<OrderSessions>(Some(&journal(dir)), &tmp, 5_000, &[]).unwrap();
        assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
        assert_eq!(state(&restore.restored_engines()[0]), state(live), "the live state rebuilt");
    }
}

/// Places one bid by an inherent verb (no id) each time its feed status is heard, through the drain.
struct Bidder;

impl Strategy<LiveBroker<'_>> for Bidder {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        broker.submit_limit_time_in_force(
            vike_model::SymbolId::OWN,
            1,
            1.0,
            100.0,
            vike_model::TimeInForce::Gtc,
            None,
        );
    }
}

/// **A journal without the drain's refusals replays to the live digest** (decision 0305): a strategy bidding
/// into a halted account is refused at the drain, before the mint, so the journal holds no record of those
/// bids (no `StrategySubmit`, `MintedSubmit` or count), their refusal ids leave no hole in the order-id
/// sequence, and the fenced offline replay of the session reproduces the live state.
#[test]
fn a_journal_without_the_drains_refusals_replays_to_the_live_digest() {
    let dir = Scratch::reserved("vco-drain-refusals-replay");
    let bidder = crate::testkit::mount_of(VENUE, SYMBOL, "1m", Box::new(Bidder));
    let mut c = core(CoreConfig { strategy: Some(bidder), ..config(&dir, Some("cafef00d")) });
    c.write_snap(1);
    trading(&mut c, TradingState::Halted);
    for _ in 0..20 {
        c.drive_strategy_feed_status(VENUE, SYMBOL.into(), FeedStatus::Disconnected);
    }
    trading(&mut c, TradingState::Active);
    for _ in 0..3 {
        c.drive_strategy_feed_status(VENUE, SYMBOL.into(), FeedStatus::Disconnected);
    }
    assert_eq!(c.hot.engine.client.submissions.len(), 3, "the bids after the resume were sent");
    assert_eq!(c.hot.order_client_id_gen.sequence(), 3, "the twenty refusals minted no order id");
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    assert_eq!(listed.len(), 20, "each refusal listed for the alert");
    let live = c.hot.engine.snapshot_state();
    c.write_snap(9_000);
    drop(c);

    let (strategy, minted, _, repeats, _) = kinds(&dir, &HashSet::new());
    assert_eq!((strategy, minted, repeats), (3, 3, 0), "only the admitted bids are journaled");
    let out = replay_offline::<OrderSessions>(&dir).unwrap_or_else(|e| panic!("the fence: {e}"));
    assert_eq!(
        out.final_hash,
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(
            std::slice::from_ref(&live)
        ))
    );
}

/// **The drain's refusals are said through the same log, under their own judge** (decision 0305's status gate):
/// twenty bids refused at the drain log ONE line in full, in the drain's words under the first refusal's id, and
/// two bids the gate denies for the same typed denial log their own; the risk clock past the window says one
/// summary for each judge, the drain's nineteen and the gate's one, never mixed; no line per order, none unsaid.
#[test]
fn the_drains_refusals_are_logged_once_and_counted_into_one_summary() {
    let dir = Scratch::reserved("vco-drain-refusals-log");
    let bidder = crate::testkit::mount_of(VENUE, SYMBOL, "1m", Box::new(Bidder));
    let mut c = core(CoreConfig { strategy: Some(bidder), ..config(&dir, Some(&v2_session())) });
    trading(&mut c, TradingState::Halted);
    let (gated, lines) = risk_lines(|| {
        for _ in 0..20 {
            c.drive_strategy_feed_status(VENUE, SYMBOL.into(), FeedStatus::Disconnected);
        }
        // the same mount's bids lowered past the drain: the gate's denial of the same `Halted`
        denied(&mut c, 2, 5_000)
    });
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default().to_vec();
    assert_eq!(listed.len(), 22, "each refusal still published");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reached the venue");
    let said: Vec<_> = lines.iter().map(|l| l.message.as_str()).collect();
    assert_eq!(said, [DRAIN_FULL, FULL], "one line a judge, each in its own words");
    assert_eq!(
        lines[0].field("order_client_id"),
        Some(vike_order_sessions::test_support::name(listed[0].event.order_client_id).as_str())
    );
    assert_eq!(lines[0].field("refusal_id"), listed[0].event.denial.map(|d| d.id().word()));
    assert_eq!(lines[1].field("order_client_id"), Some(gated[0].as_str()));

    // the core's clock stands at 5 000: both windows opened there
    let ((), due) = risk_lines(|| c.sweep_risk_clock(5_000 + DENIAL_WINDOW_MS));
    let summed: Vec<_> = due.iter().map(|l| (l.message.as_str(), l.field("count"))).collect();
    assert_eq!(summed, [(DRAIN_SUMMARY, Some("19")), (SUMMARY, Some("1"))], "{due:?}");
    let drain = &due[0];
    assert_eq!(drain.field("refusal_id"), listed[19].event.denial.map(|d| d.id().word()));
    assert_eq!(
        drain.field("last_order_client_id"),
        Some(vike_order_sessions::test_support::name(listed[19].event.order_client_id).as_str())
    );
    assert_eq!(drain.field("mount"), Some(c.hot.mount_ids.slot_name(0)));
    assert_eq!(due[1].field("last_order_client_id"), Some(gated[1].as_str()));
}

/// Places one OCO pair of buy limits (at 95 and 90) by an inherent verb (no ids) each time its feed status is heard,
/// through the drain.
struct Lister;

impl Strategy<LiveBroker<'_>> for Lister {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let leg = |price: f64, other: usize| vike_model::OrderListLeg {
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(price),
            trigger_price: None,
            trail: None,
            reduce_only: false,
            time_in_force: vike_model::TimeInForce::Gtc,
            parent: None,
            contingency: Some(vike_model::ContingencyType::Oco),
            linked: vec![other],
            order_client_id: None,
        };
        broker.submit_group(vec![leg(95.0, 1), leg(90.0, 0)]);
    }
}

/// **A journal without the drain's refused LISTS and the LATCH's refusals replays to the live digest** (decision
/// 0305): a strategy's order lists into a halted account, and then from its budget-latched mount, are refused
/// whole before the mint, so the journal holds no record of them (no `StrategySubmit`, no leg's `MintedSubmit`, no
/// count), the order-id sequence has no hole, and the fenced offline replay of the session reproduces the live
/// state, as for single orders.
#[test]
fn a_journal_without_the_drains_refused_lists_and_latched_orders_replays_to_the_live_digest() {
    let dir = Scratch::reserved("vco-drain-refused-lists-replay");
    let lister = crate::testkit::mount_of(VENUE, SYMBOL, "1m", Box::new(Lister));
    let mut c = core(CoreConfig { strategy: Some(lister), ..config(&dir, Some("cafef00d")) });
    c.write_snap(1);
    let drive = |c: &mut CoreThread<RecordingClient<OrderSessions>>, n: usize| {
        for _ in 0..n {
            c.drive_strategy_feed_status(VENUE, SYMBOL.into(), FeedStatus::Disconnected);
        }
    };
    trading(&mut c, TradingState::Halted);
    drive(&mut c, 5);
    trading(&mut c, TradingState::Active);
    // the mount's budget latch, set as the sweep sets it, then its cache refreshed as every writer does
    c.hot.mount_latched[0] = true;
    c.refresh_status();
    drive(&mut c, 5);
    c.hot.mount_latched[0] = false;
    c.refresh_status();
    drive(&mut c, 2);
    assert_eq!(
        c.hot.order_client_id_gen.sequence(),
        4,
        "two admitted lists, two legs each, no hole"
    );
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let refused_as = |d: vike_model::RefusalOrderDenial| {
        listed.iter().filter(|v| v.event.denial.map(|e| e.id()) == Some(d.id())).count()
    };
    let (halted, latched) =
        (vike_model::RefusalOrderDenial::Halted, vike_model::RefusalOrderDenial::MountBudgetLatch);
    assert_eq!((refused_as(halted), refused_as(latched)), (5, 5), "each list listed once, one id");
    let live = c.hot.engine.snapshot_state();
    c.write_snap(9_000);
    drop(c);

    let (strategy, minted, _, repeats, _) = kinds(&dir, &HashSet::new());
    assert_eq!((strategy, minted, repeats), (2, 4, 0), "only the admitted lists are journaled");
    let out = replay_offline::<OrderSessions>(&dir).unwrap_or_else(|e| panic!("the fence: {e}"));
    assert_eq!(
        out.final_hash,
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(
            std::slice::from_ref(&live)
        ))
    );
}

/// **The fenced offline replay of the counted journal reproduces the live digest**, each journal's own exit
/// `Snapshot` its fence: the replay core skips each reserved range where the live core jumped it, so it mints the
/// admitted bids' ids byte for byte.
#[test]
fn the_counted_journal_replays_to_the_live_digest() {
    for whole in [true, false] {
        let dir = Scratch::reserved("vco-denials-replay");
        let mut c = session(&dir, whole);
        let live = c.hot.engine.snapshot_state();
        c.write_snap(9_000);
        drop(c);
        let out = replay_offline::<OrderSessions>(&dir)
            .unwrap_or_else(|e| panic!("whole={whole}: the fence: {e}"));
        assert_eq!(
            out.final_hash,
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(
                std::slice::from_ref(&live)
            ))
        );
    }
}

/// What `f` did, and the `vike_execution::risk` lines it logged.
fn risk_lines<R>(f: impl FnOnce() -> R) -> (R, Vec<CapturedEvent>) {
    let (out, events) = captured(f);
    (out, events.into_iter().filter(|e| e.target == "vike_execution::risk").collect())
}

const FULL: &str = "order denied by RiskGate";
const SUMMARY: &str = "order denied by RiskGate: repeats counted, not logged one by one";
const DRAIN_FULL: &str = "order refused at the drain, before the mint";
const DRAIN_SUMMARY: &str =
    "order refused at the drain, before the mint: repeats counted, not logged one by one";

/// A halted core whose strategy may be denied, journaled as on a live node.
fn halted(dir: &Scratch) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core(config(dir, Some(&v2_session())));
    trading(&mut c, TradingState::Halted);
    c
}

/// **A key's first denial is logged in full, as every denial was, and its repeats are counted into ONE summary a
/// window**: five denials log one line; the first one past the window says the four it counted (their event times,
/// the last one's id and words, the denial's catalog id, the mount) and is counted itself. Each is still published.
#[test]
fn a_keys_first_denial_is_logged_in_full_and_its_repeats_counted_into_one_summary_a_window() {
    let dir = Scratch::reserved("vco-denials-log");
    let mut c = halted(&dir);
    let (ids, lines) = risk_lines(|| denied(&mut c, 5, 10));
    assert_eq!(lines.len(), 1, "the first denial alone is logged: {lines:?}");
    assert_eq!(lines[0].message, FULL);
    assert_eq!(lines[0].field("order_client_id"), Some(ids[0].as_str()));
    assert_eq!(lines[0].field("reason"), Some("halted"));

    let (_, lines) = risk_lines(|| denied(&mut c, 1, 10 + DENIAL_WINDOW_MS));
    assert_eq!(lines.len(), 1, "one summary, the late denial counted: {lines:?}");
    let s = &lines[0];
    assert_eq!(s.message, SUMMARY);
    assert_eq!(s.field("count"), Some("4"));
    assert_eq!((s.field("first_ms"), s.field("last_ms")), (Some("11"), Some("14")));
    assert_eq!(s.field("last_order_client_id"), Some(ids[4].as_str()));
    // the last one's error, kept as a `Copy` (no words stored, SPEC_NO_TEXT §5.2)
    let halted = Some(vike_model::RefusalOrderDenial::Halted.error_code());
    assert_eq!(s.field("last_error"), Some(format!("{halted:?}").as_str()));
    assert_eq!(s.field("refusal_id"), Some(vike_model::RefusalOrderDenial::Halted.id().word()));
    assert_eq!(s.field("mount"), Some(c.hot.mount_ids.slot_name(0)));
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    assert_eq!(listed.last().map(|d| d.sequence), Some(6), "each one still published");
}

/// **The risk clock says the last count of a flood that stopped**, once its window ends and not before; a window
/// that then counts nothing forgets the key, so the next denial is logged in full again.
#[test]
fn the_risk_clock_says_the_last_count_of_a_flood_that_stopped_and_then_forgets_the_key() {
    let dir = Scratch::reserved("vco-denials-log-clock");
    let mut c = halted(&dir);
    let ids = denied(&mut c, 3, 10);
    let ((), early) = risk_lines(|| c.sweep_risk_clock(10 + DENIAL_WINDOW_MS - 1));
    assert!(early.is_empty(), "inside the window: {early:?}");
    let ((), due) = risk_lines(|| c.sweep_risk_clock(10 + DENIAL_WINDOW_MS));
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].message, SUMMARY);
    assert_eq!(due[0].field("count"), Some("2"));
    assert_eq!(due[0].field("last_order_client_id"), Some(ids[2].as_str()));
    let ((), idle) = risk_lines(|| c.sweep_risk_clock(10 + 2 * DENIAL_WINDOW_MS));
    assert!(idle.is_empty(), "nothing counted, nothing said: {idle:?}");
    assert!(c.cold.denial_logs.is_empty(), "the key is forgotten");
    let (again, lines) = risk_lines(|| denied(&mut c, 1, 10 + 3 * DENIAL_WINDOW_MS));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        (lines[0].message.as_str(), lines[0].field("order_client_id")),
        (FULL, Some(again[0].as_str()))
    );
}

/// **Two keys are logged apart**: the halted denials and the reducing ones (another typed denial) each log their
/// first in full and count their own repeats, and the clock says one summary for each.
#[test]
fn two_keys_are_logged_and_counted_apart() {
    let dir = Scratch::reserved("vco-denials-log-keys");
    let mut c = halted(&dir);
    let ((), lines) = risk_lines(|| {
        denied(&mut c, 3, 10);
        trading(&mut c, TradingState::Reducing);
        denied(&mut c, 3, 20);
        trading(&mut c, TradingState::Halted);
        denied(&mut c, 1, 30);
    });
    let reasons: Vec<_> = lines.iter().map(|l| (l.message.as_str(), l.field("reason"))).collect();
    assert_eq!(reasons, [(FULL, Some("halted")), (FULL, Some("reduce-only"))]);
    let ((), due) = risk_lines(|| c.sweep_risk_clock(30 + DENIAL_WINDOW_MS));
    let mut counts: Vec<_> =
        due.iter().map(|l| (l.field("refusal_id"), l.field("count"))).collect();
    counts.sort_unstable();
    let word = |d: vike_model::RefusalOrderDenial| Some(d.id().word());
    let mut want = [
        (word(vike_model::RefusalOrderDenial::Halted), Some("3")),
        (word(vike_model::RefusalOrderDenial::ReduceOnly), Some("2")),
    ];
    want.sort_unstable();
    assert_eq!(counts, want);
}

/// A halted core resting the strategy's bid at 99, accepted by the venue: the order a modify is judged on, and its id.
fn resting_bid_halted(dir: &Scratch) -> (CoreThread<RecordingClient<OrderSessions>>, String) {
    let mut c = core(config(dir, Some(&v2_session())));
    let id = c.apply_strategy_intent(bid(99.0), 10, 0).remove(0);
    c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        timestamp: 11,
    })));
    c.dispatch(Ingest::Event(Event::OrderAccepted(OrderAccepted {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        venue_order_id: Some("v1".into()),
        timestamp: 12,
    })));
    trading(&mut c, TradingState::Halted);
    (c, String::from(id))
}

/// A re-price of `id` to 98, which the halted gate denies.
fn reprice(id: &str) -> OrderIntent {
    OrderIntent::Modify {
        order_client_id: key(id),
        new_qty: None,
        new_price: Some(98.0),
        new_trigger_price: None,
    }
}

/// The door's two re-prices of `id`: the messages of the `vike_execution::risk` lines they logged.
fn door_reprices(c: &mut CoreThread<RecordingClient<OrderSessions>>, id: &str) -> Vec<String> {
    let ((), door) = risk_lines(|| {
        for _ in 0..2 {
            c.dispatch(Ingest::Command(Command::Order(reprice(id))));
        }
    });
    door.into_iter().map(|l| l.message).collect()
}

/// **A strategy's repeated MODIFY denial is logged once and counted the same way, and the door's is still logged per
/// order**: a resting bid the halted gate will not let the strategy re-price.
#[test]
fn a_strategys_repeated_modify_denial_is_logged_once_and_the_doors_per_order() {
    let dir = Scratch::reserved("vco-denials-log-modify");
    let (mut c, id) = resting_bid_halted(&dir);
    let ((), lines) = risk_lines(|| {
        for t in 0..4 {
            c.apply_strategy_intent(reprice(&id), 20 + t, 0);
        }
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].message, "modify denied by RiskGate");
    assert_eq!(lines[0].field("order_client_id"), Some(id.as_str()));
    assert_eq!(lines[0].field("reason"), Some("halted"));
    let ((), due) = risk_lines(|| c.sweep_risk_clock(20 + DENIAL_WINDOW_MS));
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].message, "modify denied by RiskGate: repeats counted, not logged one by one");
    assert_eq!(due[0].field("count"), Some("3"));
    assert_eq!(due[0].field("last_order_client_id"), Some(id.as_str()));

    assert_eq!(
        door_reprices(&mut c, &id),
        ["modify denied by RiskGate"; 2],
        "the door's, per order"
    );
}

/// **A panic inside a strategy's judged modify leaves nothing set**: the gate left its denial for the core, the panic
/// skipped the core's take, and the drop guard still cleared the engine's flag on the unwind (and the mount's marker
/// was taken first), so the engine says the door's next modify denials per order again instead of keeping them.
#[test]
fn a_panic_inside_a_strategys_modify_leaves_the_engine_saying_the_doors_modify_denials() {
    let dir = Scratch::reserved("vco-denials-log-panic");
    let (mut c, id) = resting_bid_halted(&dir);
    c.cold.denial_modify_mount = Some(0); // a strategy's `Modify` being lowered (`begin_denial_candidate`)
    let key = vike_order_sessions::test_support::key(oid(&id).as_str());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        c.judged_modify(0, key, 20, |engine| {
            engine.modify_order(key, None, Some(98.0), 20, &mut EventBusOutbox::default());
            if matches!(engine.modify_denial_for_caller, ModifyDenialSlot::Denied(..)) {
                panic!("a fault after the gate left its denial for the core");
            }
        });
    }));
    assert!(panicked.is_err(), "premise: the gate denied and the call panicked past it");
    assert!(
        matches!(c.hot.engine.modify_denial_for_caller, ModifyDenialSlot::Unarmed),
        "the guard cleared the slot on the unwind"
    );
    assert!(c.cold.denial_modify_mount.is_none(), "the mount's marker was taken");
    assert_eq!(
        door_reprices(&mut c, &id),
        ["modify denied by RiskGate"; 2],
        "the door's, per order"
    );
}

/// **A panic in a strategy intent's lowering BEFORE its modify is judged leaves no marker either**: the lowering's
/// `DenialMarks` clears what `begin_denial_candidate` set on the unwind, so the door's next modify denials are the
/// engine's to say, per order, and are not taken for the strategy's.
#[test]
fn a_panic_before_a_strategys_modify_is_judged_leaves_no_marker_for_the_doors_modify() {
    use crate::runtime::denial_streaks::DenialMarks;
    let dir = Scratch::reserved("vco-denials-log-marks");
    let (mut c, id) = resting_bid_halted(&dir);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut marks = DenialMarks(&mut c);
        marks.begin_denial_candidate(0, &reprice(&id));
        if marks.cold.denial_modify_mount == Some(0) {
            panic!("a fault in the lowering, before the modify is judged");
        }
    }));
    assert!(panicked.is_err(), "premise: the marker was set and the lowering panicked");
    assert_eq!((c.cold.denial_modify_mount, c.cold.denial_candidate.is_none()), (None, true));
    assert_eq!(
        door_reprices(&mut c, &id),
        ["modify denied by RiskGate"; 2],
        "the door's, per order"
    );
    assert!(c.cold.denial_logs.is_empty(), "nothing counted under the strategy's key");
}

/// **A strategy's modify the spot CASH rule refuses is logged once and counted like the gate's**: a paper spot maker
/// short of free cash re-sizes its resting bid up and up; the first refusal is logged in full, the rest counted under
/// `cash-overbuy`, and the door's refusal is still logged per order.
#[test]
fn a_strategys_repeated_cash_refused_modify_is_logged_once_and_the_doors_per_order() {
    let dir = Scratch::reserved("vco-denials-log-cash");
    let mut c = core(config(&dir, Some(&v2_session())));
    c.hot.engine.set_tier(vike_model::AccountTier::Paper);
    c.hot.engine.account.admit_margin_mode(SYMBOL, Some(vike_model::MarginMode::Cash));
    c.hot.engine.equity_seed = 10_000.0;
    c.hot.engine.price_board.set_mark(vike_model::InstrumentKey::new(VENUE, SYMBOL), 100.0, 0);
    let id = c.apply_strategy_intent(bid(99.0), 10, 0).remove(0);
    c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        timestamp: 11,
    })));
    c.dispatch(Ingest::Event(Event::OrderAccepted(OrderAccepted {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        venue_order_id: Some("v1".into()),
        timestamp: 12,
    })));
    // far past the paper book's free cash (its seed is 10 000)
    let resize = || OrderIntent::Modify {
        order_client_id: key(id.as_str()),
        new_qty: Some(1_000.0),
        new_price: None,
        new_trigger_price: None,
    };
    let ((), lines) = risk_lines(|| {
        for t in 0..4 {
            c.apply_strategy_intent(resize(), 20 + t, 0);
        }
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].message, "modify denied by RiskGate");
    let words = vike_model::RefusalOrderDenial::CashOverbuy.template();
    assert!(lines[0].field("reason").is_some_and(|r| r.starts_with(words)), "{lines:?}");
    let ((), due) = risk_lines(|| c.sweep_risk_clock(20 + DENIAL_WINDOW_MS));
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].field("count"), Some("3"));
    assert_eq!(
        due[0].field("refusal_id"),
        Some(vike_model::RefusalOrderDenial::CashOverbuy.id().word())
    );
    let ((), door) = risk_lines(|| {
        for _ in 0..2 {
            c.dispatch(Ingest::Command(Command::Order(resize())));
        }
    });
    let said: Vec<_> = door.iter().map(|l| l.message.as_str()).collect();
    assert_eq!(said, ["modify denied by RiskGate"; 2], "the door's, per order");
}

/// **On a core the risk clock does not sweep (no `price_only`: the paper and multi cores) a flood that stops still
/// says its count**, at the next journal `Snapshot` past the window, and not before.
#[test]
fn a_flood_that_stops_says_its_count_at_the_next_snapshot_on_a_core_with_no_risk_clock() {
    let dir = Scratch::reserved("vco-denials-log-snap");
    let mut c = halted(&dir);
    assert!(c.hot.config.price_only.is_none(), "premise: no risk clock is armed");
    let ids = denied(&mut c, 3, 10);
    let ((), early) = risk_lines(|| c.write_snap(10 + DENIAL_WINDOW_MS - 1));
    assert!(early.is_empty(), "inside the window: {early:?}");
    let ((), due) = risk_lines(|| c.write_snap(10 + DENIAL_WINDOW_MS));
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].message, SUMMARY);
    assert_eq!(due[0].field("count"), Some("2"));
    assert_eq!(due[0].field("last_order_client_id"), Some(ids[2].as_str()));
}

/// **The core's stop says every count not said yet, whatever its window**: three denials, then the core's run loop
/// ends (its senders dropped) a moment later, and its teardown says the two it counted.
#[test]
fn the_stop_says_every_pending_count_whatever_its_window() {
    let dir = Scratch::reserved("vco-denials-log-stop");
    let mut c = halted(&dir);
    let ids = denied(&mut c, 3, 10);
    let (tx, rx) = mpsc::channel(1);
    drop(tx);
    let ((), lines) = risk_lines(|| c.run(rx));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].message, SUMMARY);
    assert_eq!(lines[0].field("count"), Some("2"));
    assert_eq!(lines[0].field("last_order_client_id"), Some(ids[2].as_str()));
}

/// The door's buy `id`, under that explicit order client id.
fn door_buy(id: &str) -> vike_model::OrderRequest {
    let OrderIntent::Submit(req) = bid(100.0) else { unreachable!("a bid is a submit") };
    vike_model::OrderRequest { order_client_id: key(id), ..*req }
}

/// **The door's submits and a batch's are still said per order by the engine** (`Engine::submit_order` and the
/// batch's `gate_and_register`): only a strategy's single submit is logged once and counted.
#[test]
fn the_doors_and_a_batchs_submit_denials_are_still_logged_per_order() {
    let dir = Scratch::reserved("vco-denials-log-door");
    let mut c = halted(&dir);
    let ((), lines) = risk_lines(|| {
        for id in ["door-1", "door-2"] {
            let submit = OrderIntent::Submit(Box::new(door_buy(id)));
            c.dispatch(Ingest::Command(Command::Order(submit)));
        }
        let batch = OrderIntent::SubmitBatch(vec![door_buy("batch-1"), door_buy("batch-2")]);
        c.dispatch(Ingest::Command(Command::Order(batch)));
    });
    let said: Vec<_> = lines.iter().map(|l| l.message.as_str()).collect();
    assert_eq!(said, [FULL; 4], "two door submits and a batch of two, each said: {lines:?}");
    let ids: Vec<_> = lines.iter().take(2).map(|l| l.field("order_client_id")).collect();
    assert_eq!(ids, [Some("door-1"), Some("door-2")]);
    assert!(c.cold.denial_logs.is_empty(), "none of them is a strategy's");
}
