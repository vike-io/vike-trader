//! **A placeholder mount's journaled record refolds as it acted live** (decision 0305's ruling 3). A mount on an
//! account that did not start runs on its placeholder; a cancel by id (decision 0313) of its own RESTORED held exit
//! ends that exit live (the exit is core-held, so no venue is asked) and is journaled under the account's key. The
//! refold mounts the record's mount on that account's placeholder too (`crates/vike-core/src/replay/refold.rs`'s
//! `replay_mounts` and `run_replay_core`), so a crash restart does not bring the cancelled exit back: before that the
//! record found no engine on a base holding several accounts of the venue and was refused.

use crate::scratch::Scratch;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::replay::{RestoreOutcome, restore_for_boot};
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker, spawn_core_multi};
use vike_execution::Engine;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_journal::{JournalRecord, JournalSnapshotContingency};
use vike_marketdata::TickQuote;
use vike_model::OrderIntent;
use vike_model::accounts::account_keys::{AccountLabel, AccountNamed};
use vike_model::{OrderBroker, OrderListLeg, OrderType, Strategy, TimeInForce};
use vike_tradehub_core::order_owners::OrderOwnerLog;

use crate::kit::engines::sim_engine;
use crate::kit::events::sim_quote;
use crate::kit::handle::wait_for;
use crate::kit::journal::{copy_journal_files_once, counter_clock, journal_at, records};
use vike_model::SymbolId;

/// What the ALT mount does on a quote tick.
#[derive(Clone, Copy)]
enum Act {
    /// Rest an entry (`entry`) with a reduce-only exit (`exit`) as its OTO child, which the core HOLDS until the
    /// entry fills.
    Protect,
    /// Nothing (its account is down).
    Idle,
    /// Cancel its exit by its id (decision 0313: the group's second leg, id 2, which its ownership line keeps and the
    /// restore files the order client id under).
    CancelExit,
}

/// The exit's id: `Act::Protect`'s group mints the entry 1 and the exit 2 (the mount's first orders).
const EXIT: u64 = 2;

struct AltMount(Act);

/// A limit leg of `side` at `price`, held for leg `parent`'s fill when given.
fn leg(side: i32, price: f64, reduce_only: bool, parent: Option<usize>) -> OrderListLeg {
    OrderListLeg {
        side,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(price),
        trigger_price: None,
        trail: None,
        reduce_only,
        time_in_force: TimeInForce::Gtc,
        parent,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

impl Strategy<LiveBroker<'_>> for AltMount {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        match self.0 {
            Act::Protect => {
                let legs = vec![
                    ("entry".to_string(), leg(1, 90.0, false, None)),
                    ("exit".to_string(), leg(-1, 120.0, true, Some(0))),
                ];
                broker.place_group(SymbolId::OWN, legs);
            }
            Act::Idle => {}
            Act::CancelExit => {
                let exit = vike_model::OrderStrategyId::new(EXIT).expect("an id is above zero");
                broker.cancel(exit);
            }
        }
    }
}

fn labelled(key: &str) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    e.route_key = vike_execution::testing::account_key(key);
    e
}

/// The held exits (`held_request`) of a `Snapshot`'s contingency book, by order client id key.
fn held_ids(book: &[JournalSnapshotContingency]) -> Vec<vike_model::orders::client_id::OrderIdKey> {
    let mut ids: Vec<vike_model::orders::client_id::OrderIdKey> =
        book.iter().filter(|c| c.held_request.is_some()).map(|c| c.order_client_id).collect();
    ids.sort();
    ids
}

/// The last `Snapshot` of `recs`: its contingency book and the hash it states.
fn last_snapshot(recs: &[JournalRecord]) -> (Vec<JournalSnapshotContingency>, u64) {
    recs.iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { contingencies, hash, .. } => {
                Some((contingencies.clone(), *hash))
            }
            _ => None,
        })
        .expect("the run wrote a Snapshot")
}

/// **Weekend boot, then a cancel by id, then a crash.** Run 1: the default, HEDGE and ALT accounts of `sim` run, and
/// the ALT mount rests an entry with its held exit. Run 2: ALT did not start (no credentials), so the journal's latest
/// `Snapshot` holds no ALT engine (its book waits in `awaiting_engines`) and still holds the exit. Run 3: still down,
/// the ALT mount cancels its exit by its id; the journal is copied as a crash leaves it. Live the exit is gone, and
/// the crash copy's refold restores the same book with the same engine digest, the exit still gone.
#[test]
fn a_placeholder_mounts_cancel_of_its_restored_held_exit_refolds_as_live() {
    let dir = Scratch::reserved("placeholder-mount-replay");
    let crash = Scratch::reserved("placeholder-mount-replay-crash");
    let state = Scratch::created("placeholder-mount-replay-state");
    let tmp = Scratch::created("placeholder-mount-replay-tmp");
    let alt = || AccountLabel::parse("ALT").unwrap();
    let config = |act: Act, restore: Option<vike_core::replay::RestoreReport>, down: bool| {
        let mut mount = mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(AltMount(act)));
        mount.account = Some(alt());
        mount.controller_id = Some("alt-exit".into());
        let mut cfg = CoreConfig {
            seed_cash: 1_000.0,
            clock: counter_clock(),
            order_client_id_session: Some(("cafef00d".into(), 0)),
            order_client_id_switch: true,
            journal_fence_waits_out_stalls: true,
            journal: Some(journal_at(&dir, 1 << 20, 1_000)),
            order_owners: Some(Box::new(OrderOwnerLog::in_state_dir(&state))),
            restore_venue_gate: |_| true,
            strategy: Some(mount),
            ..CoreConfig::default()
        };
        if let Some(restore) = restore {
            restore.apply_to(&mut cfg);
        }
        if down {
            cfg.not_running = vec![vike_execution::ArmingNotRunningView {
                account: AccountNamed::of("sim", alt()),
                tier: None,
                reason: "no credentials".to_string(),
                block: Some(vike_model::ArmingBlock::NoCredentials),
                refusal_id: None,
            }];
        }
        cfg
    };
    let down_engines = || {
        let placeholder = vike_core::not_running_placeholder(
            RecordingClient::<OrderSessions>::default(),
            vike_execution::testing::account_key("sim#ALT"),
            "BTCUSDT",
        );
        vec![(1_000.0, labelled("sim#HEDGE")), (0.0, placeholder)]
    };
    let restored = |now_ms: i64| {
        restore_for_boot::<OrderSessions>(
            Some(&journal_at(&dir, 1 << 20, 1_000)),
            &tmp,
            now_ms,
            &[],
        )
        .expect("readable")
    };

    // ---- run 1: every account runs; the ALT mount rests its entry and holds its exit.
    let extras = vec![(1_000.0, labelled("sim#HEDGE")), (1_000.0, labelled("sim#ALT"))];
    let handle = spawn_core_multi(sim_engine(), extras, config(Act::Protect, None, false));
    handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap();
    wait_for(&handle, "the ALT mount's held exit", |s| s.held_exits.len() == 1);
    handle.shutdown_and_join();
    let exit = held_ids(&last_snapshot(&records(&dir)).0);
    assert_eq!(exit.len(), 1, "one held exit: {exit:?}");

    // ---- run 2: ALT does not start; its exit is held again, and the boot's Snapshot holds no ALT engine.
    let handle =
        spawn_core_multi(sim_engine(), down_engines(), config(Act::Idle, Some(restored(42)), true));
    handle.shutdown_and_join();
    let recs = records(&dir);
    let base_engines = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { engines, .. } => Some(engines.clone()),
            _ => None,
        })
        .expect("run 2 wrote a Snapshot");
    let keys: Vec<Option<String>> = base_engines.iter().map(|e| e.route_word()).collect();
    assert!(!keys.contains(&Some("sim#ALT".to_string())), "no ALT engine in the base: {keys:?}");
    assert_eq!(held_ids(&last_snapshot(&recs).0), exit, "the exit is still held");

    // ---- run 3: still down; the ALT mount cancels its exit by id, and the process crashes.
    let handle = spawn_core_multi(
        sim_engine(),
        down_engines(),
        config(Act::CancelExit, Some(restored(43)), true),
    );
    handle.tick_sender().quote(sim_quote(100.0, 3)).unwrap();
    let cancelled = |recs: &[JournalRecord]| {
        recs.iter().any(|r| {
            matches!(r, JournalRecord::StrategySubmit { intent: OrderIntent::Cancel(id), .. } if *id == exit[0])
        })
    };
    copy_journal_files_once(&dir, &crash, "the ALT mount's cancel of its exit", cancelled);
    handle.shutdown_and_join();
    let (live_book, live_hash) = last_snapshot(&records(&dir));
    assert!(held_ids(&live_book).is_empty(), "live: the exit is gone: {live_book:?}");

    // ---- the crash restart: the refold of run 3's tail does what live did.
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&crash, 1 << 20, 1_000)), &tmp, 44, &[])
            .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    assert_eq!(held_ids(restore.contingencies()), held_ids(&live_book), "the exit stays gone");
    assert_eq!(
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(
            restore.restored_engines()
        )),
        live_hash,
        "the refold's engines are live's"
    );
}
