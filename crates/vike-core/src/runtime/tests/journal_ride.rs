//! **Orders ride a held stall with no halt, and a crash restores every one as sent** (journal fix C's second PR,
//! decision 0279's amendment of 2026-12-16; test 14 of the spec), with REAL processes: a core CHILD (this test binary
//! re-run) journals into a folder whose stages a holder process keeps (the same binary re-run as `holder_child`), holds
//! its write thread as a stalled filesystem holds a `pwrite` (`Journal::hold_writes`), and sends orders: each one's
//! fence rides its held stage, so each leaves and nothing refuses or halts. The parent SIGKILLs the child with those
//! records in the held stage only (not in the working file, not in its durable copy), and the next
//! `restore_for_boot` drains the stage and refolds every sent order as the live core held it. A child learns its folder
//! from its working directory or its last argument, never an environment variable, and acts only under a scratch root
//! named `vjl-ride-`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use vike_order_sessions::OrderSessions;

use super::*;
use vike_execution::testing::RecordingClient;
use vike_journal::{JournalFileConfig, JournalRecord, StageHolder};
use vike_model::OrderType;
use vike_order_sessions::test_support::{key, table};

use crate::replay::{RestoreOutcome, restore_for_boot};
use crate::runtime::test_support::core_with;
use crate::scratch::Scratch;

/// The scratch roots a child acts in (`Scratch` names its root `vjl-<tag>-`).
const ROOT_PREFIX: &str = "vjl-ride-";
/// The file the core child writes once its orders left: its holder's pid, then `<order id> <status>` a line.
const SENT: &str = "sent";
/// The orders the child sends while its write thread is held.
const ORDERS: usize = 20;

/// This module's test `name`, as libtest names it (the module path without the crate's own name).
fn test_name(name: &str) -> String {
    let module = module_path!();
    format!("{}::{name}", module.split_once("::").map_or(module, |(_, inner)| inner))
}

fn in_scratch(dir: &Path) -> bool {
    dir.ancestors()
        .any(|a| a.file_name().is_some_and(|n| n.to_string_lossy().starts_with(ROOT_PREFIX)))
}

/// The journal of a scratch root: its `j` folder.
fn journal_at(root: &Path) -> crate::runtime::JournalConfig {
    crate::runtime::JournalConfig {
        dir: root.join("j"),
        file: JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 },
        snapshot_every: 1_000_000,
    }
}

/// Whether process `pid` runs (a zombie does not).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')))
}

fn wait_until(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + within;
    while !done() {
        assert!(Instant::now() < until, "not within {within:?}: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// THE HOLDER CHILD: `vike_journal::run_stage_holder` on the folder its last argument names.
#[test]
#[ignore = "spawned as the stage holder by this file's test"]
fn holder_child() {
    let dir = PathBuf::from(std::env::args().next_back().expect("an argument"));
    if !in_scratch(&dir) {
        eprintln!("not a spawned holder ({}): holding nothing", dir.display());
        return;
    }
    // it returns once it holds nothing and has no client; its exit status is nobody's input
    let _ = vike_journal::run_stage_holder(&[dir.to_string_lossy().into_owned()]);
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

/// THE CORE CHILD: a held journal, a `Snapshot` in its files, then the write thread held and [`ORDERS`] orders sent;
/// it says so in [`SENT`] and waits to be killed.
#[test]
#[ignore = "spawned by orders_ride_a_held_stall_with_no_halt_and_a_crash_restores_every_one_as_sent"]
fn core_child() {
    let Some(root) = std::env::current_dir().ok().filter(|d| in_scratch(d)) else {
        eprintln!("not a spawned core child: starting nothing");
        return;
    };
    let holder = StageHolder {
        program: std::env::current_exe().expect("this test binary's path"),
        args: ["--ignored", "--exact", &test_name("holder_child"), "--nocapture"]
            .map(Into::into)
            .to_vec(),
    };
    let mut c = core_with(CoreConfig {
        journal: Some(journal_at(&root)),
        journal_stage_holder: Some(holder),
        ..Default::default()
    });
    c.write_snap(c.hot.engine.now_ms);
    c.cold.journal.get_mut().expect("journal").flush().expect("the Snapshot in the files");
    wait_until("the ride opens", Duration::from_secs(10), || {
        c.cold.journal.as_ref().expect("journal").rides()
    });
    c.cold.journal.as_ref().expect("journal").hold_writes(true);
    let mut lines = vec![c.cold.journal.as_ref().expect("journal").stage_holder_pid().to_string()];
    for i in 0..ORDERS {
        let id = format!("ride{i}");
        submit(&mut c, &id);
        assert!(
            c.hot.engine.client.submissions.iter().any(|r| r.order_client_id == key(&id)),
            "{id}: SENT, its fence rode the held stage"
        );
        let status = c.hot.engine.registry.get(&key(&id)).map(|o| format!("{:?}", o.status));
        lines.push(format!("{id} {}", status.expect("registered")));
    }
    assert!(
        !c.hot.journal_refused.load(std::sync::atomic::Ordering::Relaxed),
        "no fence gave up, so nothing halts"
    );
    assert_eq!(c.hot.engine.trading_state, vike_model::TradingState::Active);
    let h = c.cold.journal.as_ref().expect("journal").write_health();
    assert!(
        h.written < h.staged_end,
        "PREMISE: the orders' records are in the held stage only: {h:?}"
    );
    std::fs::write(root.join("sent.part"), lines.join("\n")).unwrap();
    std::fs::rename(root.join("sent.part"), root.join(SENT)).unwrap();
    std::thread::sleep(Duration::from_secs(60));
    panic!("the parent never killed this core child");
}

/// Whether the journal's working files hold the write-ahead submit of `id`.
fn in_files(records: &[JournalRecord], id: &str) -> bool {
    records.iter().any(|r| {
        matches!(r, JournalRecord::Command {
            message: Ingest::Command(Command::Order(OrderIntent::Submit(req))), ..
        } if req.order_client_id == key(id))
    })
}

/// **The headline of journal fix C's second PR**: a stall no longer halts the node (every order left while the write
/// thread was held), and a crash inside it loses no order the node sent (the boot drains the held stage, and the
/// refold restores every one in the state the live core held it).
#[test]
fn orders_ride_a_held_stall_with_no_halt_and_a_crash_restores_every_one_as_sent() {
    let root = Scratch::created("ride");
    let mut child =
        std::process::Command::new(std::env::current_exe().expect("this test binary's path"))
            .args(["--ignored", "--exact", &test_name("core_child"), "--nocapture"])
            .current_dir(&*root)
            .stdin(Stdio::null())
            .spawn()
            .expect("re-run this test binary");
    let until = Instant::now() + Duration::from_secs(60);
    while !root.join(SENT).exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the core child ended before its orders left: {status}");
        }
        assert!(Instant::now() < until, "the core child never sent its orders");
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let text = std::fs::read_to_string(root.join(SENT)).unwrap();
    let mut lines = text.lines();
    let holder: u32 = lines.next().unwrap().parse().unwrap();
    let sent: Vec<(String, String)> = lines
        .map(|l| l.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())).unwrap())
        .collect();
    assert_eq!(sent.len(), ORDERS);
    assert!(alive(holder), "the holder outlives the crashed core");

    let jc = journal_at(&root);
    // Neither the working file nor its durable copy holds them: only the held stage does.
    vike_journal::repair_from_durable_copies(&jc.dir).unwrap();
    let before = vike_journal::Journal::read_all(&jc.dir, &table()).unwrap();
    assert!(sent.iter().all(|(id, _)| !in_files(&before, id)), "PREMISE: in the held stage only");

    let tmp = Scratch::created("ride-restore-tmp");
    let restore = restore_for_boot::<OrderSessions>(Some(&jc), &tmp, 5_000, &[]).unwrap();
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let after = vike_journal::Journal::read_all(&jc.dir, &table()).unwrap();
    let engine = &restore.restored_engines()[0];
    for (id, status) in &sent {
        assert!(in_files(&after, id), "{id}: drained into the working file");
        let restored = engine.registry.iter().find(|(k, _)| k.as_str() == id).map(|(_, o)| o);
        assert_eq!(
            restored.map(|o| format!("{:?}", o.status)).as_deref(),
            Some(status.as_str()),
            "{id}: restored as the live core held it"
        );
    }
    wait_until("the drained holder exits", Duration::from_secs(10), || !alive(holder));
}
