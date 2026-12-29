//! A journal STALL's halt lifts by itself (decision 0279's amendment of 2026-11-25, `journal_stall.rs`), driven on the
//! test thread: a real write thread held as a stalled filesystem holds its `pwrite` (`Journal::hold_writes`), so an
//! order's fence gives up at its bound and the node halts; the writer resumes, the quiet passes on the core's clock as
//! the boundary hands it in (time is an input: no wall clock decides here), a re-anchor `Snapshot` lands, and the node
//! trades again in the state it held. A crash during the halt refolds halted; one after the lift refolds to the live
//! state. A real write ERROR stays halted, and a writer that keeps stalling stops lifting.

use std::time::Duration;
use vike_order_sessions::OrderSessions;

use super::journal_stall::{STALL_QUIET, STALL_SAMPLE};
use super::*;
use vike_execution::testing::RecordingClient;
use vike_journal::{JournalFileConfig, JournalRecord};
use vike_model::OrderType;
use vike_model::TradingState::{Active, Halted};
use vike_order_sessions::test_support::key;

use crate::runtime::test_support::core_with;
use crate::scratch::Scratch;

/// A one-engine core journaling into `dir` in segments of `segment_bytes`.
fn journaled(
    dir: &std::path::Path,
    segment_bytes: u64,
) -> CoreThread<RecordingClient<OrderSessions>> {
    core_with(CoreConfig {
        journal: Some(crate::runtime::JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes, flush_every: 8 },
            snapshot_every: 1_000_000,
        }),
        ..Default::default()
    })
}

/// An operator's limit BUY of 1 at 90 (it opens risk), under `id`.
fn submit(c: &mut CoreThread<RecordingClient<OrderSessions>>, id: &str) {
    let req = OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(90.0),
        order_client_id: key(id),
        ..Default::default()
    };
    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(req)))));
}

fn sent(c: &CoreThread<RecordingClient<OrderSessions>>, id: &str) -> bool {
    c.hot
        .engine
        .client
        .submissions
        .iter()
        .any(|r| r.order_client_id == vike_order_sessions::test_support::key(id))
}

/// Wait (up to about 10 s of 1 ms naps) until the write thread has written everything the core has staged.
fn caught_up(c: &CoreThread<RecordingClient<OrderSessions>>) {
    let journal = c.cold.journal.as_ref().expect("journal");
    for _ in 0..10_000 {
        let h = journal.write_health();
        if h.written >= h.staged_end {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the write thread never caught up: {:?}", journal.write_health());
}

/// `d` on the core's clock (epoch-ms), as the boundary hands its time in.
fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).expect("a test duration")
}

/// Where a test's boundary clock starts (epoch-ms; any value: time is an input).
const T0: i64 = 1_764_000_000_000;

/// A STALL halts the node: the write thread is held, an order that opens risk (`id`) waits its fence's bound and is
/// refused NOT SENT, and the drain boundary halts; then the writer resumes and catches up.
fn stall_and_halt(c: &mut CoreThread<RecordingClient<OrderSessions>>, id: &str) {
    c.cold.journal.as_ref().expect("journal").hold_writes(true);
    submit(c, id);
    assert!(!sent(c, id), "{id}: NOT SENT");
    assert!(c.hot.journal_refused.load(std::sync::atomic::Ordering::Relaxed), "the fence gave up");
    c.halt_for_unwritable_journal();
    assert_eq!(c.hot.engine.trading_state, Halted);
    c.cold.journal.as_ref().expect("journal").hold_writes(false);
    caught_up(c);
}

/// The boundary's ticks from `t` on the core's clock (epoch-ms), as the run loop hands them in: the first sample, the
/// quiet over (the re-anchor), its framing (the idle point's settle), its end read, written past it. Returns the last
/// tick's time. The node is still halted until the last one.
fn drive_the_lift(c: &mut CoreThread<RecordingClient<OrderSessions>>, mut t: i64) -> i64 {
    let ticks = [Duration::ZERO, STALL_QUIET, STALL_SAMPLE, STALL_SAMPLE];
    for (i, after) in ticks.into_iter().enumerate() {
        assert_eq!(c.hot.engine.trading_state, Halted, "halted until the last tick ({i})");
        t += ms(after);
        caught_up(c);
        c.tick_journal_stall(t);
        if i == 1 {
            c.cold.journal.get_mut().expect("journal").flush().expect("flush"); // the re-anchor framed
        }
    }
    t
}

/// Every regular file of the journal at `from`, copied into `to` (a crash image once the files hold what it needs).
fn crash_image(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    from: &std::path::Path,
    tag: &str,
) -> Scratch {
    c.cold.journal.get_mut().expect("journal").flush().expect("flush");
    let to = Scratch::reserved(tag);
    std::fs::create_dir_all(&*to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.file_type().unwrap().is_file() && name.starts_with("journal-") {
            std::fs::copy(entry.path(), to.join(name)).unwrap();
        }
    }
    to
}

/// **The headline: stall → halt → the writer resumes → re-anchor `Snapshot` → `Active`, and a refold reaches the live
/// state.** The order the fence refused is in the journal all the same (nothing was dropped); one the halt denied is
/// not sent; a crash during the halt refolds halted; after the lift an opening order leaves, and a crash then refolds
/// from the lift's `Snapshot` to the digest of the live core's exit `Snapshot`.
#[test]
fn a_stall_halts_then_lifts_itself_once_the_writer_caught_up_and_a_refold_reaches_the_live_state() {
    let dir = Scratch::reserved("journal-stall-lift");
    let mut c = journaled(&dir, 1 << 20);
    submit(&mut c, "before");
    assert!(sent(&c, "before"), "PREMISE: the journal writes");

    stall_and_halt(&mut c, "stalled");
    let words = c.fault_words().expect("the halt's fault");
    assert!(
        words.contains("LIFTS BY ITSELF") && words.contains("halted by a journal stall at"),
        "{words}"
    );
    submit(&mut c, "during");
    assert!(!sent(&c, "during"), "the halt denies an opening order");

    // A crash during the halt comes back halted.
    let during = crash_image(&mut c, &dir, "journal-stall-lift-during");
    let restored =
        crate::replay::restore_from_journal(&during, &vike_order_sessions::test_support::table())
            .expect("readable")
            .expect("a Snapshot");
    assert_eq!(restored.engines[0].trading_state, Halted, "a crash during the halt");
    // The refused order's write-ahead record reached the file once the writer caught up: the journal has no gap.
    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("readable");
    assert!(
        records.iter().any(|r| matches!(r, JournalRecord::Command {
            message: Ingest::Command(Command::Order(OrderIntent::Submit(req))), ..
        } if req.order_client_id == key("stalled"))),
        "the stalled order's record is in the journal"
    );

    drive_the_lift(&mut c, T0);
    assert!(c.cold.journal_fence_halt.is_none(), "lifted");
    assert_eq!((c.hot.engine.trading_state, c.cold.node_floor), (Active, Active));
    assert!(c.cold.fault.is_none(), "{:?}", *c.cold.fault);
    let lifted = c.cold.journal_stall_lifted.clone().expect("the lift's words");
    assert!(
        lifted.contains("lifted at") && lifted.contains("after the writer caught up"),
        "{lifted}"
    );
    c.publish_guarded();
    let published = c.cold.snapshot.load();
    assert!(!published.journal_fence_halt, "the alert's typed fact: no halt");
    assert_eq!(published.journal_fence_lifted.as_deref(), Some(&*lifted), "…and the lift it tells");

    submit(&mut c, "after");
    assert!(sent(&c, "after"), "the lifted node opens risk again");

    // A crash after the lift refolds from the lift's `Snapshot` to the live state.
    let after = crash_image(&mut c, &dir, "journal-stall-lift-after");
    c.write_exit_snap(c.hot.engine.now_ms);
    c.cold.journal.get_mut().expect("journal").flush().expect("flush");
    let live = vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
        .expect("readable")
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { hash, .. } => Some(*hash),
            _ => None,
        })
        .expect("the exit Snapshot");
    let restored =
        crate::replay::restore_from_journal(&after, &vike_order_sessions::test_support::table())
            .expect("readable")
            .expect("a Snapshot");
    assert_eq!(restored.engines[0].trading_state, Active);
    assert_eq!(
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(
            &restored.engines
        )),
        live,
        "the refold reaches the live digest"
    );
}

/// **A real write ERROR stays halted**: the journal's next segment cannot be made (a directory holds its name), so
/// the write thread's hand-offs FAIL; the halt holds until the restart, in those words, even once the disk comes back
/// and the writer has caught up for longer than the quiet.
#[test]
fn a_journal_write_that_fails_holds_the_halt_until_the_restart() {
    let dir = Scratch::reserved("journal-stall-failure");
    let mut c = journaled(&dir, 16 * 1024);
    let blocker = dir.join("journal-00000001.vjl");
    std::fs::create_dir(&blocker).unwrap();
    // Orders until the core's stage rolls into the blocked segment and an order's fence gives up.
    let mut n = 0;
    while !c.hot.journal_refused.load(std::sync::atomic::Ordering::Relaxed) {
        assert!(n < 2_000, "the journal never rolled into the blocked segment");
        submit(&mut c, &format!("pad{n}"));
        n += 1;
    }
    c.halt_for_unwritable_journal();
    assert_eq!(c.hot.engine.trading_state, Halted);
    std::fs::remove_dir(&blocker).unwrap(); // the disk comes back
    let fault = c.fault_words().expect("the halt's fault");
    assert!(fault.contains("held until the restart: a journal write FAILED"), "{fault}");
    drive_the_lift(&mut c, T0);
    assert!(c.cold.journal_fence_halt.is_some(), "still halted");
    assert_eq!(c.hot.engine.trading_state, Halted);
    assert_eq!(c.fault_words().as_deref(), Some(&*fault));
    assert!(c.cold.journal_stall_lifted.is_none(), "never lifted");
}

/// **A writer that keeps stalling stops lifting**: three stalls in an hour lift, the fourth holds the halt until the
/// restart, in those words, however long the writer then keeps up.
#[test]
fn a_fourth_stall_within_the_hour_holds_until_the_restart() {
    let dir = Scratch::reserved("journal-stall-flapping");
    let mut c = journaled(&dir, 1 << 20);
    let mut t = T0;
    for k in 0..3 {
        stall_and_halt(&mut c, &format!("stalled{k}"));
        t = drive_the_lift(&mut c, t);
        assert_eq!(c.hot.engine.trading_state, Active, "lift {k}");
        assert!(
            c.cold
                .journal_stall_lifted
                .as_deref()
                .is_some_and(|w| w.contains(&format!("lift {}", k + 1)))
        );
    }
    stall_and_halt(&mut c, "stalled3");
    // The halt's first sample counts the hour's lifts on the core's clock: three, so this one holds.
    t += ms(STALL_SAMPLE);
    c.tick_journal_stall(t);
    let fault = c.fault_words().expect("the halt's fault");
    assert!(
        fault.contains("held until the restart: the journal stalled again after 3 lifts"),
        "{fault}"
    );
    drive_the_lift(&mut c, t);
    assert_eq!(c.hot.engine.trading_state, Halted, "the fourth does not lift");
    assert_eq!(c.fault_words().as_deref(), Some(&*fault));
}

/// **The hour is the core's clock's**: three lifts, then a stall more than an hour later on that clock lifts again, as
/// the first of a new hour.
#[test]
fn a_stall_an_hour_after_three_lifts_lifts_again() {
    let dir = Scratch::reserved("journal-stall-next-hour");
    let mut c = journaled(&dir, 1 << 20);
    let mut t = T0;
    for k in 0..3 {
        stall_and_halt(&mut c, &format!("stalled{k}"));
        t = drive_the_lift(&mut c, t);
    }
    stall_and_halt(&mut c, "an-hour-later");
    drive_the_lift(&mut c, t + ms(Duration::from_secs(3600)));
    assert_eq!(c.hot.engine.trading_state, Active, "a new hour");
    assert!(c.cold.journal_stall_lifted.as_deref().is_some_and(|w| w.contains("(lift 1 of")));
}
