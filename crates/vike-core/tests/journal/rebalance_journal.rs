//! A strategy's REBALANCE across a restart (spec §3.2-§3.3, ruling 2; `crates/vike-core/src/runtime/cold/rebalance.rs`):
//! its book rides each `Snapshot` (`Snapshot.rebalances`) and its journaled `Command::Rebalance` steps move it; the
//! boot restore hands back that book (the same pure fold whether or not the refold ran), and a new core tells each
//! law it was restarted at its first boundary with its strategy mounted: before the plan it ends at once, between
//! the waves it ends with no increase sent once no reduction works, while the increases work it ends as usual, and
//! a saved state that does not read ends, nothing placed: each the node's end, its words its error's (format 41,
//! `vike_execution::rebalance::RebalanceEnded`), its strategy hearing its cause. The book is keyed by its mount and the rebalance's
//! id (decision 0313), a record written before the ids (format 37, no id) by its mount alone, and the end is heard
//! under the rebalance's id. A core that never rebalances writes no book and keeps its stamp, so the replay
//! determinism fence over a run that never rebalances is the one it always was.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_order_sessions::OrderSessions;

use crate::scratch::Scratch;
use vike_model::{OrderEvent, OrderStrategyId, Strategy, TradingState, Venue};

use vike_core::replay::restore_for_boot;
use vike_core::{CoreConfig, JournalConfig, LiveBroker, Mount, spawn_core};
use vike_execution::rebalance::{
    RebalanceChild, RebalanceEnd, RebalanceEnded, RebalanceLaw, RebalancePhase,
};
use vike_execution::testing::{RecordingClient, engine_on};
use vike_execution::{Command, Ingest, RebalanceStep, RebalanceVerb};
use vike_journal::{
    Journal, JournalFileConfig, JournalRecord, JournalSnapshotParts, JournalSnapshotRebalance,
};

use crate::kit::handle::CoreJoinGuard;

const BTC: &str = "BTCUSDT";

/// Hears every order event of its mount.
struct Hears(Arc<Mutex<Vec<OrderEvent>>>);

impl Strategy<LiveBroker<'_>> for Hears {
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.0.lock().unwrap().push(*event);
    }
}

/// The id the book's rebalance `rb` was stamped with (its broker's mint; any id names it).
const RB: u64 = 7;

fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

/// A rebalance labelled `rb` of mount `rb` with id `rebalance` (`None`: a format-37 one) in `phase`, its children
/// `children`, as a law's saved state.
fn law_of(
    rebalance: Option<OrderStrategyId>,
    phase: RebalancePhase,
    children: Vec<RebalanceChild>,
) -> serde_json::Value {
    let law = RebalanceLaw {
        request: vike_model::RebalanceRequest {
            label: "rb".into(),
            legs: vec![vike_model::RebalanceLeg { leg: BTC.into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: rebalance,
        },
        phase,
        waiting: Vec::new(),
        children,
        wanted: Vec::new(),
        at_plan: vec![(BTC.into(), 0.0)],
        at_release: vec![(BTC.into(), 0.0)],
        notes: Vec::new(),
        restarted: false,
    };
    serde_json::to_value(&law).unwrap()
}

/// [`law_of`] for the rebalance [`RB`].
fn law(phase: RebalancePhase, children: Vec<RebalanceChild>) -> serde_json::Value {
    law_of(Some(id(RB)), phase, children)
}

/// One child of `rb` on BTC: a reduce-only sale (wave 1) or a buy (wave 2), named by the id its place returned.
fn child(reduce_only: bool) -> RebalanceChild {
    let side = if reduce_only { -1 } else { 1 };
    RebalanceChild {
        leg: BTC.into(),
        label: "BTCUSDT/rb".into(),
        side,
        qty: 1.0,
        reduce_only,
        id: Some(id(RB + 1)),
    }
}

/// The book's row of mount `mount_id`: the rebalance [`RB`].
fn row(mount_id: &str, law: serde_json::Value) -> JournalSnapshotRebalance {
    row_of(mount_id, Some(id(RB)), law)
}

/// The book's row of mount `mount_id`: the rebalance `rebalance` (`None`: a format-37 row).
fn row_of(
    mount_id: &str,
    rebalance: Option<OrderStrategyId>,
    law: serde_json::Value,
) -> JournalSnapshotRebalance {
    JournalSnapshotRebalance {
        mount_id: mount_id.into(),
        label: "rb".into(),
        id: rebalance,
        law,
        children: Vec::new(),
    }
}

/// A journal of one `Snapshot` holding `book`, then `steps`.
fn journal_of(dir: &Scratch, book: &[JournalSnapshotRebalance], steps: Vec<RebalanceStep>) {
    let engine = engine_on(Venue::Sim, BTC, RecordingClient::<OrderSessions>::default());
    let engines = vec![engine.snapshot_state()];
    let mut j = Journal::open(dir, JournalFileConfig::default()).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    let parts = JournalSnapshotParts { rebalances: book, ..JournalSnapshotParts::default() };
    j.append_snap(
        1_000,
        &engines,
        "rb",
        1,
        0,
        parts,
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&engines)),
    )
    .unwrap();
    for (n, step) in steps.into_iter().enumerate() {
        let at = 2_000 + n as i64;
        j.append_command(at, &Ingest::Command(Command::Rebalance(Box::new(step)))).unwrap();
    }
    vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
}

fn step(mount_id: &str, verb: RebalanceVerb) -> RebalanceStep {
    step_of(mount_id, Some(id(RB)), verb)
}

/// A step of the rebalance `rebalance` (`None`: a format-37 step, which names its mount's one rebalance).
fn step_of(
    mount_id: &str,
    rebalance: Option<OrderStrategyId>,
    verb: RebalanceVerb,
) -> RebalanceStep {
    RebalanceStep { mount_id: mount_id.into(), label: "rb".into(), verb, id: rebalance }
}

/// **The restore hands back the `Snapshot`'s book moved by its tail's steps**: a state replaces its mount's law of its
/// id, a new mount's state files it, an end takes it out; a format-37 row and step (no id) name their mount's one
/// rebalance.
#[test]
fn the_restore_hands_back_the_snapshot_book_moved_by_its_tail_steps() {
    let dir = Scratch::reserved("rebalance-restore-fold");
    let tmp = Scratch::created("rebalance-restore-fold-tmp");
    let clearing = law(RebalancePhase::Clearing, Vec::new());
    let reducing = law(RebalancePhase::Reducing, vec![child(true)]);
    let book = [
        row("a", clearing.clone()),
        row("b", clearing.clone()),
        row_of("d", None, law_of(None, RebalancePhase::Clearing, Vec::new())),
    ];
    journal_of(
        &dir,
        &book,
        vec![
            step("a", RebalanceVerb::State(reducing.clone())),
            step("b", RebalanceVerb::End(by_user())),
            step("c", RebalanceVerb::State(clearing.clone())),
            step_of("d", None, RebalanceVerb::End(by_user())),
        ],
    );
    let restore = restore_for_boot::<OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        9_000,
        &[],
    )
    .expect("readable");
    let mut config = CoreConfig::default();
    restore.apply_to(&mut config);
    assert_eq!(config.rebalances, vec![row("a", reducing), row("c", clearing)]);
}

/// An end its user asked for: `Canceled` with `CancelCause::User`, no error.
fn by_user() -> RebalanceEnd {
    RebalanceEnd::Canceled { cause: vike_model::events::CancelCause::User, error: None }
}

/// The node's end of the rebalance `name` for `why` (`RebalanceEnded::Stopped`).
fn stopped(name: &str, why: &str) -> RebalanceEnd {
    RebalanceEnd::by_node(&RebalanceEnded::Stopped { name: name.into(), why: why.into() })
}

/// **A restart ends each rebalance by ruling 2**, heard by its strategy under its id, its end journaled and nothing
/// placed: before the plan at once; between the waves once no reduction works, with no increase sent; while the
/// increases work as usual, short of what fell short; a saved state that does not read. Each is the node's end, its
/// words its error's. A format-37 row (no id) is heard under an id minted for its mount then, its first (no order was
/// placed).
#[test]
fn a_restart_ends_each_rebalance_by_ruling_2_and_places_nothing() {
    let name = "rebalance 7 (rb)";
    let notes = "BTCUSDT: 0 of 1".to_string();
    let short = RebalanceEnd::by_node(&RebalanceEnded::Short { name: name.into(), notes });
    let cases = [
        (
            row("rb", law(RebalancePhase::Clearing, Vec::new())),
            stopped(name, "restart before planning: nothing was sent"),
            id(RB),
        ),
        (
            row("rb", law(RebalancePhase::Reducing, vec![child(true)])),
            stopped(name, "restart: increases not sent"),
            id(RB),
        ),
        (row("rb", law(RebalancePhase::Increasing, vec![child(false)])), short, id(RB)),
        (
            row("rb", serde_json::json!({"phase": "Sideways"})),
            stopped(name, "restored state unreadable: nothing more is sent"),
            id(RB),
        ),
        (
            row_of("rb", None, law_of(None, RebalancePhase::Clearing, Vec::new())),
            stopped("rebalance rb", "restart before planning: nothing was sent"),
            id(1),
        ),
    ];
    for (n, (saved, end, heard)) in cases.into_iter().enumerate() {
        restart_ends_in(&format!("case {n}"), vec![saved], &end, heard);
    }
}

/// **A rebalance asked but not yet accepted when the node went down ENDS at the restart** (spec §3.3's first row):
/// its write-ahead `StrategySubmit` with no step after it is filed in its first phase by the boot restore, and the
/// restarted core ends it at its first boundary by the node (`restart before planning`), nothing sent. One its boundary
/// did take (a step under its id follows it), or refused and ended there, is not filed again.
#[test]
fn a_rebalance_asked_but_not_accepted_before_a_crash_ends_at_the_restart() {
    let dir = Scratch::reserved("rebalance-asked-crash");
    let tmp = Scratch::created("rebalance-asked-crash-tmp");
    // as the broker stamps each request: the mount's next id
    let asked = |label: &str, n: u64| {
        vike_model::OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: label.into(),
            legs: vec![vike_model::RebalanceLeg { leg: BTC.into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: Some(id(n)),
        }))
    };
    {
        let engine = engine_on(Venue::Sim, BTC, RecordingClient::<OrderSessions>::default());
        let engines = vec![engine.snapshot_state()];
        let mut j = Journal::open(&dir, JournalFileConfig::default()).unwrap();
        j.share_order_sessions(vike_order_sessions::test_support::table());
        let hash =
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&engines));
        j.append_snap(
            1_000,
            &engines,
            "W00000000abcd",
            1,
            0,
            JournalSnapshotParts::default(),
            hash,
        )
        .unwrap();
        // one its boundary took and ended, then one asked when the node went down
        j.append_strategy_submit(1_500, "rb".into(), &asked("rb0", 1), None).unwrap();
        let ended = RebalanceStep {
            mount_id: "rb".into(),
            label: "rb0".into(),
            verb: RebalanceVerb::End(RebalanceEnd::Filled),
            id: Some(id(1)),
        };
        j.append_command(1_600, &Ingest::Command(Command::Rebalance(Box::new(ended)))).unwrap();
        // ...one its boundary refused (the book moved after the drain passed it): ended there in the journal
        j.append_strategy_submit(1_700, "rb".into(), &asked("rb1", 2), None).unwrap();
        let refused = RebalanceStep {
            mount_id: "rb".into(),
            label: "rb1".into(),
            verb: RebalanceVerb::End(stopped(
                "rebalance 2 (rb1)",
                "refused at its accept: the equity is not a positive number",
            )),
            id: Some(id(2)),
        };
        j.append_command(1_800, &Ingest::Command(Command::Rebalance(Box::new(refused)))).unwrap();
        j.append_strategy_submit(2_000, "rb".into(), &asked("rb", 3), None).unwrap();
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }
    let restore = restore_for_boot::<OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        9_000,
        &[],
    )
    .expect("readable");
    let mut config = CoreConfig::default();
    restore.apply_to(&mut config);
    let [filed] = config.rebalances.as_slice() else {
        panic!("the one request no step followed is filed: {:?}", config.rebalances)
    };
    assert_eq!((filed.mount_id.name(), filed.label.as_str(), filed.id), ("rb", "rb", Some(id(3))));
    restart_ends_in(
        "asked",
        config.rebalances.clone(),
        &stopped("rebalance 3 (rb)", "restart before planning: nothing was sent"),
        id(3),
    );
}

/// A core whose mount `rb` is restored with `book` ends its rebalance at its first boundary as `end`, heard under
/// `rebalance` (its cause's word): the end journaled whole, its error with it, nothing placed, the exit `Snapshot`
/// holding none.
fn restart_ends_in(
    what: &str,
    book: Vec<JournalSnapshotRebalance>,
    end: &RebalanceEnd,
    rebalance: OrderStrategyId,
) {
    let dir = Scratch::reserved(&format!("rebalance-restart-{}", what.replace(' ', "-")));
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("rb".into()),
        underlying_symbol: None,
        venue: Venue::Sim,
        symbol: BTC.into(),
        interval: "1m".into(),
        strategy: Box::new(Hears(Arc::clone(&heard))).into(),
    };
    let config = CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        strategy: Some(mount),
        rebalances: book,
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    };
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Sim, BTC, RecordingClient::<OrderSessions>::default()),
        config,
    ));
    // any command wakes the drain loop, whose boundary drives the restored law
    handle.send_command(Command::SetTradingState(TradingState::Active));
    let ended = Instant::now() + Duration::from_secs(10);
    let told = loop {
        let last = heard
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|e| e.order_strategy_id == Some(rebalance))
            .cloned();
        if let Some(e) = last {
            break e.kind;
        }
        assert!(Instant::now() < ended, "{what}: the restored rebalance never ended");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(told, end.heard(), "{what}");
    handle.shutdown_and_join();
    let records = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    assert!(
        records.iter().any(|r| matches!(r, JournalRecord::Command {
            message: Ingest::Command(Command::Rebalance(s)), ..
        } if matches!(&s.verb, RebalanceVerb::End(journaled) if journaled == end))),
        "{what}: the end is journaled"
    );
    assert!(
        !records.iter().any(|r| matches!(r, JournalRecord::MintedSubmit { .. })),
        "{what}: nothing was placed"
    );
    let last_book = records.iter().rev().find_map(|r| match r {
        JournalRecord::Snapshot { rebalances, .. } => Some(rebalances.clone()),
        _ => None,
    });
    assert_eq!(last_book, Some(Vec::new()), "{what}: the exit Snapshot holds none");
}

/// **A core that never rebalances writes no book and keeps its stamp**: its `Snapshot`s carry no `rebalances` key, so
/// they are the bytes they always were and `state_hash` (over the engines alone) never sees one; the segment stays
/// at the base, 42 (typed), which no lazy step raises.
#[test]
fn a_core_that_never_rebalances_writes_no_book_and_keeps_its_stamp() {
    let dir = Scratch::reserved("rebalance-never");
    let config = CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    };
    let handle = CoreJoinGuard::new(spawn_core(
        engine_on(Venue::Sim, BTC, RecordingClient::<OrderSessions>::default()),
        config,
    ));
    handle.send_command(Command::SetTradingState(TradingState::Active));
    handle.shutdown_and_join();
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(50));
    let records = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    assert!(
        records.iter().any(|r| matches!(r, JournalRecord::Snapshot { .. })),
        "PREMISE: the exit Snapshot was written"
    );
    assert!(records.iter().all(|r| match r {
        JournalRecord::Snapshot { rebalances, .. } => rebalances.is_empty(),
        _ => true,
    }));
    for entry in std::fs::read_dir(&*dir).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let bytes = std::fs::read(entry.path()).unwrap();
        assert!(
            !bytes.windows(b"rebalances".len()).any(|w| w == b"rebalances"),
            "an empty book writes no key"
        );
    }
}
