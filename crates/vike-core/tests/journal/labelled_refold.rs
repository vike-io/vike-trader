//! **A base whose engines an order's venue cannot tell apart is REFOLDED, not read from its latest `Snapshot`
//! alone** (decision 0127's reopener, fired): a labelled account (`sim#ALT`) or two engines of one venue.
//!
//! The crash tail of such a base used to be unreplayable: a strategy's `StrategySubmit`, a conditional's
//! `OrderEmulationFire` and a margin call's release replayed as `Command::Order`, which lowers by the
//! payload's VENUE, while the live core lowered them onto the engine they belonged to. Each now carries the
//! route key of that engine and replays as `Command::OrderOn`; a gateway event replays with its ring, which
//! names the account of a fill no order client id can. These tests gate what only a journal on disk shows:
//!
//! * each submit lands on the engine its record names (`sim#ALT`, and the default account beside it, which
//!   the payload route would have refused as ambiguous);
//! * a record with no key is read as the venue's default account only where the base has exactly that
//!   engine, and otherwise the whole refold is declined (the journal predates the key): snap-only, as before;
//! * a fill with no order client id follows its gateway ring on a symbol both accounts trade;
//! * an order the base already holds keeps its engine for the tail's lifecycle events;
//! * and the live writer and the refold agree, end to end.

use crate::scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::replay::{RestoreOutcome, RestoreReport, restore_for_boot};
use vike_core::{CoreConfig, spawn_core_multi};
use vike_execution::{GatewayEvent, Ingest};
use vike_journal::{Journal, JournalFileConfig, JournalRecord, JournalSnapshotParts};
use vike_model::EventRingCursor;
use vike_model::OrderIntent;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{Event, OrderAccepted, OrderSubmitted};
use vike_model::{Clock, OrderClientId, OrderRequest, OrderStatus};

use crate::kit::doubles::RestOnce;
use crate::kit::engines::sim_engine;
use crate::kit::events::{sim_bare_fill, sim_quote};
use crate::kit::journal::journal_at;
use crate::kit::requests::sim_limit;
use vike_execution::testing::engine_on;

const ALT: &str = "sim#ALT";

fn open(dir: &Path) -> Journal {
    let mut journal =
        Journal::open(dir, JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 }).unwrap();
    journal.share_order_sessions(vike_order_sessions::test_support::table());
    journal
}

/// The default account `sim` and the labelled account `sim#ALT`, both mounted on BTCUSDT: the spread shape,
/// two accounts on one instrument.
fn two_accounts() -> Vec<vike_execution::EngineSnapshot> {
    let default = sim_engine().snapshot_state();
    let mut alt = sim_engine().snapshot_state();
    alt.route_key = Some(vike_execution::testing::account_key(ALT));
    vec![default, alt]
}

fn write_base(j: &mut Journal, engines: &[vike_execution::EngineSnapshot]) {
    let hash = vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(engines));
    j.append_snap(10, engines, "cafef00d", 0, 0, JournalSnapshotParts::default(), hash).unwrap();
}

fn restore(dir: &Path, tmp: &Path) -> RestoreReport {
    restore_for_boot::<OrderSessions>(Some(&journal_at(dir, 1 << 20, 1_000)), tmp, 42, &[])
        .expect("readable")
}

fn position(e: &vike_execution::EngineSnapshot) -> f64 {
    e.account.positions.iter().map(|(_, p)| p.size).sum()
}

fn ring_fill(tid: &str, qty: f64, ring: &str, seq: u64) -> Ingest {
    Ingest::GatewayEvent(Box::new(GatewayEvent {
        event: sim_bare_fill(tid, qty, 100.0),
        route_key: vike_execution::testing::account_key(ring),
        cursor: EventRingCursor { gateway_epoch: 7, sequence: seq, timestamp_ms: seq as i64 },
    }))
}

/// **EACH SUBMIT LANDS ON THE ENGINE ITS RECORD NAMES.** Two mounts' submits sit in the tail: one on the
/// labelled `sim#ALT`, one on the default account `sim`. The payload route reaches the default account
/// or is refused as ambiguous, so before the key the base could not be refolded at all (a labelled
/// engine in it was the refusal itself).
#[test]
fn each_submit_lands_on_the_engine_its_record_names() {
    let dir = Scratch::reserved("labelled-refold-submits");
    let tmp = Scratch::created("labelled-refold-submits-tmp");
    {
        let mut j = open(&dir);
        write_base(&mut j, &two_accounts());
        for (i, key) in [ALT, "sim"].into_iter().enumerate() {
            let t = 11 + i as i64;
            let intent = OrderIntent::Submit(Box::new(sim_limit("", 1, 1.0, 100.0)));
            j.append_strategy_submit(
                t,
                "mount".into(),
                &intent,
                Some(vike_execution::testing::account_key(key)),
            )
            .unwrap();
            // `MintedSubmit` names the default account by ABSENCE (`CoreThread::journal_route_key`).
            let minted = sim_limit(&format!("cafef00d{i}"), 1, 1.0, 100.0);
            j.append_minted_submit(
                t,
                &minted,
                (key != "sim").then_some(vike_execution::testing::account_key(key)),
            )
            .unwrap();
        }
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    let restore = restore(&dir, &tmp);
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let engines = restore.restored_engines();
    assert_eq!(engines.len(), 2);
    assert_eq!(engines[0].route_key, None, "the default account is first, as in the base");
    assert_eq!(engines[0].registry.len(), 1, "the default account's own submit");
    assert_eq!(engines[1].route_key, Some(vike_execution::testing::account_key(ALT)));
    assert_eq!(engines[1].registry.len(), 1, "the labelled account's own submit");
    assert_eq!(restore.order_client_id_session().map(|s| s.1), Some(2), "both mints are counted");
}

/// **A RECORD WITH NO KEY IS READ AS THE DEFAULT ACCOUNT ONLY WHERE THE BASE HAS EXACTLY THAT ENGINE.** A
/// journal written before the key holds `StrategySubmit`s that name no engine, and on a venue with two
/// accounts the venue cannot say which: the refold is declined (the restore reads the latest `Snapshot` alone,
/// as it did for every such base), and the order client id counter still covers the mint the tail made.
#[test]
fn a_record_with_no_key_on_a_venue_of_two_accounts_declines_the_refold() {
    let dir = Scratch::reserved("labelled-refold-legacy");
    let tmp = Scratch::created("labelled-refold-legacy-tmp");
    {
        let mut j = open(&dir);
        write_base(&mut j, &two_accounts());
        let intent = OrderIntent::Submit(Box::new(sim_limit("", 1, 1.0, 100.0)));
        j.append_strategy_submit(11, "mount".into(), &intent, None).unwrap();
        j.append_minted_submit(11, &sim_limit("cafef00d0", 1, 1.0, 100.0), None).unwrap();
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    let restore = restore(&dir, &tmp);
    let RestoreOutcome::SnapOnly { why } = restore.outcome() else {
        panic!("a record that names no engine cannot be placed, got {:?}", restore.outcome());
    };
    assert!(why.contains("carries no route key") && why.contains("`sim`"), "{why}");
    assert_eq!(
        restore.order_client_id_session().map(|s| s.1),
        Some(1),
        "the tail's mint is not re-minted"
    );
}

/// …whereas a venue the labelled account does not share keeps the payload route: `other` has ONE engine,
/// its default account, which the venue names exactly. This is the shape of a node with a labelled account
/// on one venue and ordinary single-account venues beside it, whose tail used to be snap-only too.
#[test]
fn a_record_with_no_key_on_a_venue_of_one_default_account_still_lands() {
    let dir = Scratch::reserved("labelled-refold-solo");
    let tmp = Scratch::created("labelled-refold-solo-tmp");
    let other = engine_on(
        Venue::User,
        "XYZ",
        vike_execution::testing::RecordingClient::<OrderSessions>::default(),
    );
    let mut labelled = sim_engine().snapshot_state();
    labelled.route_key = Some(vike_execution::testing::account_key(ALT));
    {
        let mut j = open(&dir);
        write_base(&mut j, &[labelled, other.snapshot_state()]);
        let req = OrderRequest {
            venue: vike_model::Venue::User,
            symbol: "XYZ".into(),
            ..sim_limit("", 1, 1.0, 100.0)
        };
        j.append_strategy_submit(
            11,
            "mount".into(),
            &OrderIntent::Submit(Box::new(req.clone())),
            None,
        )
        .unwrap();
        let minted = OrderRequest { order_client_id: key("cafef00d0"), ..req };
        j.append_minted_submit(11, &minted, None).unwrap();
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    let restore = restore(&dir, &tmp);
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let engines = restore.restored_engines();
    assert_eq!(engines[0].registry.len(), 0, "the labelled account was not touched");
    assert_eq!(engines[1].registry.len(), 1, "`other`'s own submit");
}

/// **A FILL WITH NO ORDER CLIENT ID FOLLOWS ITS GATEWAY RING** on a symbol both accounts trade: the one handle that
/// remains (`route_event_via`), and the reason the refold now replays a gateway event as itself on such a
/// base. Un-ringed it would be dropped as a foreign fill (two accounts, one symbol, no order client id).
#[test]
fn a_fill_with_no_order_client_id_follows_its_gateway_ring() {
    let dir = Scratch::reserved("labelled-refold-ring");
    let tmp = Scratch::created("labelled-refold-ring-tmp");
    {
        let mut j = open(&dir);
        write_base(&mut j, &two_accounts());
        j.append_command(11, &ring_fill("g1", 1.0, "sim", 1)).unwrap();
        j.append_command(12, &ring_fill("g2", 2.0, ALT, 1)).unwrap();
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    let restore = restore(&dir, &tmp);
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let engines = restore.restored_engines();
    assert_eq!(position(&engines[0]), 1.0, "the default account's ring");
    assert_eq!(position(&engines[1]), 2.0, "the labelled account's ring");
    assert_eq!(restore.gateway_cursors().len(), 2, "both rings advanced with their fold");
}

/// **ONE EXPLICIT ID ON TWO ACCOUNTS REFOLDS INTO TWO BOOKS** (decision 0207's amendment of 2026-11-28): both
/// accounts rest an order under the same id at the `Snapshot`, and each account's answer and fill of it, in its own
/// gateway ring, folds into its own account. The core's name index files each under its engine; before, the one
/// number's row sent both into the account that numbered the name last.
#[test]
fn one_explicit_id_on_two_accounts_refolds_each_fill_into_its_own_book() {
    let dir = Scratch::reserved("labelled-refold-shared-id");
    let tmp = Scratch::created("labelled-refold-shared-id-tmp");
    let resting = |route_key: Option<&str>| {
        let mut e = sim_engine();
        if let Some(key) = route_key {
            e.route_key = vike_execution::testing::account_key(key);
        }
        let mut outbox = vike_execution::EventBusOutbox::default();
        e.submit_order(&sim_limit("shared-1", 1, 1.0, 100.0), 1, &mut outbox);
        let mut snap = e.snapshot_state();
        snap.route_key = route_key.map(vike_execution::testing::account_key);
        snap
    };
    let in_ring = |ring: &str, sequence: u64, event: Event| {
        Ingest::GatewayEvent(Box::new(GatewayEvent {
            event,
            route_key: vike_execution::testing::account_key(ring),
            cursor: EventRingCursor { gateway_epoch: 7, sequence, timestamp_ms: sequence as i64 },
        }))
    };
    {
        let mut j = open(&dir);
        write_base(&mut j, &[resting(None), resting(Some(ALT))]);
        for (ring, qty) in [("sim", 1.0), (ALT, 2.0)] {
            let submitted = Event::OrderSubmitted(OrderSubmitted {
                order_client_id: vike_order_sessions::test_support::key("shared-1"),
                timestamp: 11,
            });
            let accepted = Event::OrderAccepted(OrderAccepted {
                order_client_id: vike_order_sessions::test_support::key("shared-1"),
                venue_order_id: Some(format!("v-{ring}").into()),
                timestamp: 11,
            });
            j.append_command(11, &in_ring(ring, 1, submitted)).unwrap();
            j.append_command(11, &in_ring(ring, 2, accepted)).unwrap();
            let Event::Fill(fill) = sim_bare_fill(&format!("t-{ring}"), qty, 100.0) else {
                panic!("a fill");
            };
            let fill = vike_model::events::FillEvent {
                order_client_id: vike_order_sessions::test_support::key("shared-1"),
                ..fill
            };
            j.append_command(12, &in_ring(ring, 3, Event::Fill(fill))).unwrap();
        }
        j.flush().unwrap();
    }

    let restore = restore(&dir, &tmp);
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let engines = restore.restored_engines();
    assert_eq!(
        (position(&engines[0]), position(&engines[1])),
        (1.0, 2.0),
        "each account's fill, in its own ring, in its own book"
    );
}

/// **AN ORDER THE BASE ALREADY HOLDS KEEPS ITS ENGINE.** The labelled account rests `pre-1` at the `Snapshot`;
/// the tail's lifecycle events name only the order client id, and the replay core never saw the submit. Its row comes
/// from the base's registry (`CoreConfig::order_client_id_routes`); without it the event routes to engine 0 and the
/// labelled account's order stays `Initialized`.
#[test]
fn an_order_the_base_already_holds_keeps_its_engine() {
    let dir = Scratch::reserved("labelled-refold-pre-base");
    let tmp = Scratch::created("labelled-refold-pre-base-tmp");
    let mut alt = sim_engine();
    alt.route_key = vike_execution::testing::account_key(ALT);
    let mut outbox = vike_execution::EventBusOutbox::default();
    alt.submit_order(&sim_limit("pre-1", 1, 1.0, 100.0), 1, &mut outbox);
    let mut alt_snap = alt.snapshot_state();
    alt_snap.route_key = Some(vike_execution::testing::account_key(ALT));
    {
        let mut j = open(&dir);
        write_base(&mut j, &[sim_engine().snapshot_state(), alt_snap]);
        for event in [
            Event::OrderSubmitted(OrderSubmitted { order_client_id: key("pre-1"), timestamp: 11 }),
            Event::OrderAccepted(OrderAccepted {
                order_client_id: key("pre-1"),
                venue_order_id: Some("v-1".into()),
                timestamp: 12,
            }),
        ] {
            j.append_command(11, &Ingest::Event(event)).unwrap();
        }
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    let restore = restore(&dir, &tmp);
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let status = restore.restored_engines()[1]
        .registry
        .iter()
        .find(|(order_client_id, _)| order_client_id == "pre-1")
        .map(|(_, o)| o.status);
    assert_eq!(
        status,
        Some(OrderStatus::Accepted),
        "the venue's answers reached the labelled account"
    );
}

/// **THE LIVE WRITER AND THE REFOLD AGREE, END TO END.** A real core runs the two accounts with a mount on
/// the LABELLED one: it rests a bid, and a ringed fill books into `sim#ALT`. Its journal's write-ahead
/// records name that engine; and when the exit `Snapshot` is taken away (a crash leaves the same shape) and
/// replaced by the base the core started from, the restore refolds the tail into exactly the book the
/// live core ended with: the same resting order under the same re-minted order client id, the same position, and
/// nothing on the default account.
#[test]
fn the_live_writer_names_the_engine_and_the_refold_reproduces_the_book() {
    let dir = Scratch::reserved("labelled-refold-e2e");
    let crashed = Scratch::reserved("labelled-refold-e2e-crashed");
    let tmp = Scratch::created("labelled-refold-e2e-tmp");
    let t = Arc::new(AtomicI64::new(0));
    let clock: Box<dyn Clock + Send> = Box::new(move || t.fetch_add(1, Ordering::Relaxed));
    let engines = || {
        let mut alt = sim_engine();
        alt.route_key = vike_execution::testing::account_key(ALT);
        (sim_engine(), vec![(500.0, alt)])
    };
    let config = CoreConfig {
        seed_cash: 1_000.0,
        clock,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        strategy: Some(vike_core::Mount {
            order_client_id_code: None,
            account: Some(AccountLabel::parse("ALT").unwrap()),
            symbols: Vec::new(),
            controller_id: Some("alt-bidder".into()),
            underlying_symbol: None,
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            strategy: Box::new(RestOnce { done: Arc::default() }).into(),
        }),
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(&dir, 1 << 20, 1_000)),
        ..CoreConfig::default()
    };
    let (primary, extras) = engines();
    let handle = spawn_core_multi(primary, extras, config);
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while handle.snapshot().orders.len() != 1 {
        assert!(Instant::now() < deadline, "the mount's bid never rested");
        std::thread::sleep(Duration::from_millis(5));
    }
    let Ingest::GatewayEvent(fill) = ring_fill("g1", 1.0, ALT, 1) else { unreachable!() };
    handle.event_sender().blocking_send_gateway(*fill).unwrap();
    handle.shutdown_and_join();

    // The write-ahead records name the labelled engine.
    let records = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let submit_keys: Vec<Option<vike_model::accounts::account_keys::AccountRef>> = records
        .iter()
        .filter_map(|r| match r {
            JournalRecord::StrategySubmit { route_key, .. } => Some(*route_key),
            _ => None,
        })
        .collect();
    assert_eq!(
        submit_keys,
        [Some(vike_execution::testing::account_key(ALT))],
        "the mount's submit names the engine it lowers onto"
    );

    // The live core's own end state (the exit `Snapshot`), and the crash: that journal minus its exit `Snapshot`,
    // behind the base the core started from.
    let live = records
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { engines, .. } => Some(engines.clone()),
            _ => None,
        })
        .expect("a clean stop writes an exit Snapshot");
    assert_eq!(position(&live[1]), 1.0, "precondition: the ringed fill booked into `sim#ALT`");
    {
        let mut j = open(&crashed);
        write_base(&mut j, &two_accounts());
        for r in records {
            match r {
                JournalRecord::Command { now_ms, message: msg, .. } => {
                    j.append_command(now_ms, &msg).unwrap();
                }
                JournalRecord::StrategySubmit { now_ms, mount_id, intent, route_key, .. } => {
                    j.append_strategy_submit(now_ms, mount_id, &intent, route_key).unwrap();
                }
                JournalRecord::MintedSubmit { now_ms, request: req, route_key, .. } => {
                    j.append_minted_submit(now_ms, &req, route_key).unwrap();
                }
                JournalRecord::Snapshot { .. } => {}
                // what the OMS stated after a fold: an observation, kept as written
                JournalRecord::ExecutionReport { now_ms, report, .. } => {
                    j.append_execution_report(now_ms, &report).unwrap();
                }
                other => panic!("this scenario writes no {other:?}"),
            }
        }
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    let restore = restore(&crashed, &tmp);
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let refolded = restore.restored_engines();
    assert_eq!(position(&refolded[1]), position(&live[1]));
    assert_eq!(position(&refolded[0]), 0.0, "nothing reached the default account");
    let order_client_ids = |e: &vike_execution::EngineSnapshot| -> Vec<OrderClientId> {
        e.registry.iter().map(|(order_client_id, _)| order_client_id.clone()).collect()
    };
    assert_eq!(
        order_client_ids(&refolded[1]),
        order_client_ids(&live[1]),
        "the same bid under the same re-minted order client id"
    );
    assert_eq!(order_client_ids(&refolded[1]).len(), 1);
    assert!(order_client_ids(&refolded[0]).is_empty());
    assert_eq!(restore.order_client_id_session().map(|s| s.1), Some(1));
}
