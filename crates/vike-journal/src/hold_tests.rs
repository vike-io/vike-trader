//! The held stage and its ride (journal fix C), with REAL processes: the holder is this test binary re-run as
//! `holder_child`, and a crash is a writer child (`crash_child`, `both_killed_child`) SIGKILLed by its parent. A child
//! learns its journal folder from its working directory or its last argument, never an environment variable (each
//! read needs a settings row, `crates/vike-journal/src/hold.rs`'s callers read none), and does nothing outside a
//! scratch root named `vjl-hold-` (a stray `--ignored` run touches nothing).

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_model::test_support::{key, table};

use super::holder::peer_allowed;
use super::link::{Link, STAGE_SOCK};
use super::*;
use crate::format::{BASE_VERSION, LIST_VERSION, NO_TEXT_VERSION};
use crate::segment::segment_path;
use crate::stage::{CTRL, CTRL_LAYOUT, StageCtrl, StageMemory, ctrl_bytes};
use crate::sync::JournalSyncShared;
use crate::testutil::{Scratch, frame_starts, ingest, small_config};
use crate::{Journal, JournalRecord};

/// The scratch roots a child acts in.
const ROOT_PREFIX: &str = "vjl-hold-";
/// The file a writer child writes, once its stages are held: its holder's pid.
const READY: &str = "ready";
/// While this file is in a journal folder, a holder started for it exits at once (a holder that cannot come back).
const NO_HOLDER: &str = "no-holder";

fn wait_until(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + within;
    while !done() {
        assert!(Instant::now() < until, "not within {within:?}: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// This test binary, re-run as the holder ([`holder_child`]); the journal appends the folder.
fn test_holder() -> StageHolder {
    StageHolder {
        program: std::env::current_exe().expect("this test binary's path"),
        args: ["--ignored", "--exact", "hold::hold_tests::holder_child", "--nocapture"]
            .map(Into::into)
            .to_vec(),
    }
}

/// Whether process `pid` runs (a zombie does not).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')))
}

fn kill(pid: u32) {
    let status = Command::new("kill").args(["-9", &pid.to_string()]).status().expect("kill runs");
    assert!(status.success(), "kill -9 {pid}");
}

fn in_scratch(dir: &Path) -> bool {
    dir.ancestors()
        .any(|a| a.file_name().is_some_and(|n| n.to_string_lossy().starts_with(ROOT_PREFIX)))
}

/// THE HOLDER CHILD: `run_stage_holder` on the folder its last argument names.
#[test]
#[ignore = "spawned as the stage holder by this file's tests"]
fn holder_child() {
    let dir = PathBuf::from(std::env::args().next_back().expect("an argument"));
    if !in_scratch(&dir) {
        eprintln!("not a spawned holder ({}): holding nothing", dir.display());
        return;
    }
    if dir.join(NO_HOLDER).exists() {
        std::process::exit(1);
    }
    // the holder's own exit status, not the harness's
    std::process::exit(i32::from(super::holder::serve(&dir)));
}

/// A writer child's journal folder: its working directory, when inside a scratch root.
fn spawned_dir() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    in_scratch(&cwd).then_some(cwd)
}

/// A writer child has held its stages: it says so with its holder's pid, and waits to be killed.
fn ready_and_wait(dir: &Path, j: &Journal) -> ! {
    wait_held(j);
    std::fs::write(dir.join("ready.part"), j.stage_holder_pid().to_string()).unwrap();
    std::fs::rename(dir.join("ready.part"), dir.join(READY)).unwrap();
    std::thread::sleep(Duration::from_secs(60));
    panic!("the parent never killed this writer child");
}

fn wait_held(j: &Journal) {
    wait_until("every stage held", Duration::from_secs(10), || {
        let (held, ordinal) = j.stages_held_below();
        held > ordinal && j.stage_holder_pid() != 0
    });
}

/// Run writer child `name` in `dir`, wait for it to hold its stages, SIGKILL it; its holder's pid.
fn crash_child_in(dir: &Path, name: &str) -> u32 {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", name, "--nocapture"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .spawn()
        .expect("re-run this test binary");
    let until = Instant::now() + Duration::from_secs(60);
    while !dir.join(READY).exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("writer child {name} ended before its stages were held: {status}");
        }
        assert!(Instant::now() < until, "writer child {name} never held its stages");
        std::thread::sleep(Duration::from_millis(10));
    }
    let pid = std::fs::read_to_string(dir.join(READY)).unwrap().trim().parse().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::remove_file(dir.join(READY)).unwrap();
    pid
}

/// One execution report: a lazy frame whose words the segment's dictionary defines first.
fn report(n: u64) -> vike_model::orders::ExecutionReport {
    vike_model::orders::ExecutionReport {
        caused_by_sequence: n,
        at_ms: 1_000,
        ownership: vike_model::orders::ExecutionOwnership::Ours,
        account: Some(vike_model::accounts::account_keys::AccountLabel::Default),
        venue: Some(vike_model::Venue::Binance),
        symbol: "BTCUSDT".into(),
        order_client_id: key(&format!("op{n}")),
        venue_order_id: None,
        mount_id: None,
        strategy_code: None,
        order: None,
        fill: None,
        commission_correction: None,
        error: None,
        cancel_cause: None,
    }
}

/// The records a crash scenario appends: 20 written and flushed; then, the write thread held when `stall` (a stalled
/// filesystem), an order command, a lazy report naming new words, and enough records to roll a 64 KiB segment.
fn crash_records(j: &mut Journal, stall: bool) {
    j.share_order_sessions(table());
    for n in 0..20 {
        j.append_command(1_000 + n as i64, &ingest(n)).unwrap();
    }
    j.flush().unwrap();
    if stall {
        j.hold_writes(true);
    }
    let command = j.append_command(2_000, &ingest(100)).unwrap();
    j.append_execution_report(2_001, &report(command)).unwrap();
    for n in 0..1_000 {
        j.append_command(3_000 + n as i64, &ingest(200 + n)).unwrap();
    }
    assert!(j.segment_index >= 1, "the scenario rolls a segment");
}

/// THE CRASH CHILD: [`crash_records`] with the write thread held, then killed by its parent.
#[test]
#[ignore = "spawned by a_crash_between_the_frame_and_the_pwrite_loses_nothing_it_framed"]
fn crash_child() {
    let Some(dir) = spawned_dir() else { return };
    let mut j = Journal::open_held(&dir, small_config(), Some(test_holder())).unwrap();
    crash_records(&mut j, true);
    ready_and_wait(&dir, &j);
}

/// **A crash between the frame and the `pwrite` loses nothing the core framed** (tests 3 and 8 of the spec): the
/// writer child is SIGKILLed with an order command, a lazy report, a dictionary frame and a whole rolled segment in
/// its held stages only; `Journal::open` finds every record, contiguous, and segment files byte-identical to an
/// uncrashed run's, the second made from its stage. The holder, a process from that crashed run, exits once drained.
#[test]
fn a_crash_between_the_frame_and_the_pwrite_loses_nothing_it_framed() {
    let dir = Scratch::created("hold-crash");
    let holder = crash_child_in(&dir, "hold::hold_tests::crash_child");
    assert!(alive(holder), "the holder outlives its writer");
    assert!(!segment_path(&dir, 1).exists(), "the held write thread never made the rolled file");

    let reference = Scratch::created("hold-crash-ref");
    crash_records(&mut Journal::open(&reference, small_config()).unwrap(), false);

    drop(Journal::open(&dir, small_config()).unwrap());
    let (got, want) = (
        Journal::read_all(&dir, &table()).unwrap(),
        Journal::read_all(&reference, &table()).unwrap(),
    );
    assert_eq!(got.len(), want.len(), "every record the crashed core framed");
    let seqs: Vec<u64> = got.iter().map(crate::record_sequence).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "contiguous: {seqs:?}");
    assert!(got.iter().any(|r| matches!(r, JournalRecord::ExecutionReport { .. })));
    for index in [0, 1] {
        assert_eq!(
            std::fs::read(segment_path(&dir, index)).unwrap(),
            std::fs::read(segment_path(&reference, index)).unwrap(),
            "segment {index}: the bytes an uncrashed run wrote"
        );
    }
    wait_until("the drained holder exits", Duration::from_secs(5), || !alive(holder));
    assert!(!dir.join(STAGE_SOCK).exists(), "an exiting holder leaves no socket behind");
}

/// THE BOTH-KILLED CHILD: 20 records in the file, 30 more framed with the write thread held.
#[test]
#[ignore = "spawned by the_tradehub_and_the_holder_killed_together_lose_only_the_unwritten_tail"]
fn both_killed_child() {
    let Some(dir) = spawned_dir() else { return };
    let mut j = Journal::open_held(&dir, small_config(), Some(test_holder())).unwrap();
    j.share_order_sessions(table());
    for n in 0..20 {
        j.append_command(1_000, &ingest(n)).unwrap();
    }
    j.flush().unwrap();
    j.hold_writes(true);
    for n in 20..50 {
        j.append_command(1_000, &ingest(n)).unwrap();
    }
    ready_and_wait(&dir, &j);
}

/// **Both killed: what the page cache held survives, the unwritten tail does not** (test 6, the cost C keeps): the
/// writer child first (no one respawns the holder then), then the holder.
#[test]
fn the_tradehub_and_the_holder_killed_together_lose_only_the_unwritten_tail() {
    let dir = Scratch::created("hold-both");
    let holder = crash_child_in(&dir, "hold::hold_tests::both_killed_child");
    kill(holder);
    wait_until("the holder dies", Duration::from_secs(5), || !alive(holder));
    drop(Journal::open(&dir, small_config()).unwrap());
    assert_eq!(
        Journal::read_all(&dir, &table()).unwrap().len(),
        20,
        "the 30 held only in memory are gone"
    );
}

/// **The holder killed while the journal lives** (test 5): `vjl-hold` sees it, a new holder takes every stage, orders
/// ride the stages it holds as they rode the first one's, and a clean stop releases everything, so the new holder
/// exits. (While no holder holds them, the fence waits as before: `a_dead_holder_closes_the_ride`.)
#[test]
fn a_killed_holder_is_replaced_and_its_stages_are_ridden_again() {
    let dir = Scratch::created("hold-killed");
    let mut j = Journal::open_held(&dir, small_config(), Some(test_holder())).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &ingest(0)).unwrap();
    wait_held(&j);
    let first = j.stage_holder_pid();
    kill(first);
    wait_until("a new holder holds the stages", Duration::from_secs(10), || {
        let (held, ordinal) = j.stages_held_below();
        let pid = j.stage_holder_pid();
        pid != 0 && pid != first && held > ordinal
    });
    let second = j.stage_holder_pid();

    j.hold_writes(true);
    j.append_command(1_001, &ingest(1)).unwrap();
    wait_until("the ride opens on the new holder", Duration::from_secs(10), || j.rides());
    assert_eq!(j.write_fence().wait(), Ok(()), "the record rides the stage the new holder holds");
    j.hold_writes(false);
    caught_up(&j);
    j.flush().unwrap();
    drop(j);
    wait_until("the released holder exits", Duration::from_secs(5), || !alive(second));
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 2);
}

/// **A dead socket file is no holder** (a stale holder of another run, killed): the drain finds nothing and the
/// journal's own holder unlinks it and binds.
#[test]
fn a_dead_socket_from_another_run_is_replaced() {
    let dir = Scratch::created("hold-stale");
    drop(std::os::unix::net::UnixListener::bind(dir.join(STAGE_SOCK)).unwrap());
    assert!(dir.join(STAGE_SOCK).exists(), "the dead socket stays behind its listener");
    let j = Journal::open_held(&dir, small_config(), Some(test_holder())).unwrap();
    wait_held(&j);
}

/// **A clean stop releases every stage and the holder exits; a stop that left frames out keeps them held** (test 12,
/// the second half on `vjl-hold` itself: a write thread that gives up takes a failing disk to make).
#[test]
fn a_clean_stop_releases_and_a_stop_with_frames_left_out_keeps_them() {
    let dir = Scratch::created("hold-stop");
    let j = Journal::open_held(&dir, small_config(), Some(test_holder())).unwrap();
    wait_held(&j);
    let pid = j.stage_holder_pid();
    drop(j);
    wait_until("the released holder exits", Duration::from_secs(5), || !alive(pid));

    for drained in [false, true] {
        let shared = Arc::new(JournalSyncShared::default());
        let hold = HoldThread::spawn(&dir, test_holder(), Arc::clone(&shared), 1 << 20).unwrap();
        hold.hold(0, StageMemory::new(4096).unwrap().fd.unwrap());
        wait_until("held", Duration::from_secs(10), || {
            shared.held_limit.load(std::sync::atomic::Ordering::Acquire) == 1
        });
        hold.stop(drained);
        if drained {
            wait_until("the released holder is gone", Duration::from_secs(5), || {
                !dir.join(STAGE_SOCK).exists()
            });
        } else {
            let link = Link::connect(&dir.join(STAGE_SOCK), Duration::from_secs(5)).unwrap();
            let kept = link.list().unwrap();
            assert_eq!(kept.len(), 1, "kept for the next boot");
            link.release(kept[0].0).unwrap();
        }
    }
}

/// **A `cp -a` of a live held folder** (the deploy probe's copy, test 11): the copy's `stage.sock` is a socket nobody
/// listens on, so its journal finds nothing held and starts its own holder; the live holder keeps its stages.
#[test]
fn a_copy_of_a_live_held_folder_starts_its_own_holder() {
    let root = Scratch::created("hold-copy");
    let (live_dir, copy_dir) = (root.join("j"), root.join("copy"));
    let live = Journal::open_held(&live_dir, small_config(), Some(test_holder())).unwrap();
    wait_held(&live);
    let live_pid = live.stage_holder_pid();
    let cp = Command::new("cp").arg("-a").arg(&live_dir).arg(&copy_dir).status().unwrap();
    assert!(cp.success(), "cp -a copies a folder holding a socket");
    let copy = Journal::open_held(&copy_dir, small_config(), Some(test_holder())).unwrap();
    wait_held(&copy);
    assert_ne!(copy.stage_holder_pid(), live_pid, "its own holder");
    assert_eq!(live.stage_holder_pid(), live_pid, "the live holder untouched");
    let (held, ordinal) = live.stages_held_below();
    assert!(held > ordinal, "the live stages still held");
}

// ================================================================================================================
// The ride (journal fix C's second PR, test 13 of the spec): an order's fence answers at once while its stage is held
// and the write thread stalls, and each bound closes the ride into today's bounded wait.
// ================================================================================================================

/// Wait until the write thread has written everything the core staged.
fn caught_up(j: &Journal) {
    wait_until("the write thread catches up", Duration::from_secs(10), || {
        let h = j.write_health();
        h.written >= h.staged_end
    });
}

/// A held journal of `config` in a new scratch folder `hold-<tag>` (a holder serves only under [`ROOT_PREFIX`]), one
/// record in its files and its ride open.
fn riding(tag: &str, config: crate::JournalFileConfig) -> (Scratch, Journal) {
    let dir = Scratch::created(&format!("hold-{tag}"));
    let mut j = Journal::open_held(&dir, config, Some(test_holder())).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &ingest(0)).unwrap();
    j.flush().unwrap();
    wait_until("the ride opens", Duration::from_secs(10), || j.rides());
    (dir, j)
}

/// The fence's answer once the ride is closed: today's bounded wait, `JournalCannotWrite` at `FENCE_BOUND` or at once
/// after one that ran out.
fn waits_and_gives_up(j: &Journal, what: &str) {
    assert!(!j.rides(), "{what}: the ride is closed");
    assert_eq!(j.write_fence().wait(), Err(vike_execution::JournalCannotWrite), "{what}");
}

/// **An order rides a held stage at once while the write thread stalls, until the ride's bound** (test 13, the bound
/// a test's own): the record is in the held stage only, a `flush` ("in the files now") still waits and gives up, and
/// once the write thread has been silent past the bound the fence waits for the page cache again and gives up; caught
/// up, the ride opens again.
#[test]
fn an_order_rides_a_held_stage_while_the_write_thread_stalls_until_the_ride_bound() {
    let (dir, mut j) = riding("ride-bound", small_config());
    j.sync_shared().ride_bound_ms.store(400, std::sync::atomic::Ordering::Relaxed);
    j.hold_writes(true);
    j.append_command(1_001, &ingest(1)).unwrap();
    let started = Instant::now();
    assert_eq!(j.write_fence().wait(), Ok(()), "the order rides its held stage");
    assert!(started.elapsed() < Duration::from_millis(100), "at once: {:?}", started.elapsed());
    let h = j.write_health();
    assert!(h.written < h.staged_end, "PREMISE: the record is not in the file: {h:?}");
    assert!(j.flush().is_err(), "a flush never rides: it gives up at the fence's bound");

    wait_until("the ride bound closes the ride", Duration::from_secs(10), || !j.rides());
    waits_and_gives_up(&j, "past the ride bound");
    j.hold_writes(false);
    caught_up(&j);
    wait_until("caught up, the ride opens again", Duration::from_secs(10), || j.rides());
    j.flush().unwrap();
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 2, "nothing dropped");
}

/// **A failing hand-off closes the ride at once** (a full, read-only or failing disk is a failure, never a stall): the
/// next segment's name is a directory, so the roll fails; the fence does not ride, waits and gives up.
#[test]
fn a_failing_hand_off_closes_the_ride() {
    let config = crate::JournalFileConfig { segment_bytes: 16 * 1024, flush_every: 1 };
    let (dir, mut j) = riding("ride-failing", config);
    let blocker = segment_path(&dir, 1);
    std::fs::create_dir(&blocker).unwrap();
    let mut n = 1;
    while j.segment_index == 0 {
        j.append_command(1_000, &ingest(n)).unwrap();
        n += 1;
    }
    wait_until("the roll fails", Duration::from_secs(10), || j.write_health().failing);
    waits_and_gives_up(&j, "a failing hand-off");
    std::fs::remove_dir(&blocker).unwrap();
    wait_until("the hand-offs recover", Duration::from_secs(10), || !j.write_health().failing);
    caught_up(&j);
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len() as u64, n, "nothing dropped");
}

/// **A backlog over one segment closes the ride**: the write thread held while the core frames two segments' worth.
#[test]
fn a_backlog_over_one_segment_closes_the_ride() {
    let (dir, mut j) = riding("ride-backlog", small_config());
    j.hold_writes(true);
    j.append_command(1_000, &ingest(1)).unwrap();
    assert_eq!(j.write_fence().wait(), Ok(()), "PREMISE: a short backlog rides");
    let mut n = 2;
    while j.segment_index < 2 {
        j.append_command(1_000, &ingest(n)).unwrap();
        n += 1;
    }
    wait_until("the backlog closes the ride", Duration::from_secs(10), || !j.rides());
    waits_and_gives_up(&j, "a backlog over one segment");
    j.hold_writes(false);
    caught_up(&j);
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len() as u64, n, "nothing dropped");
}

/// **A dead holder closes the ride**: one that cannot come back (its folder refuses a new holder), so `vjl-hold` holds
/// nothing and the fence waits for the page cache and gives up, as before journal fix C.
#[test]
fn a_dead_holder_closes_the_ride() {
    let (dir, mut j) = riding("ride-holder", small_config());
    let holder = j.stage_holder_pid();
    std::fs::write(dir.join(NO_HOLDER), b"").unwrap();
    j.hold_writes(true);
    j.append_command(1_001, &ingest(1)).unwrap();
    assert_eq!(j.write_fence().wait(), Ok(()), "PREMISE: it rides while held");
    kill(holder);
    wait_until("vjl-hold sees the holder gone", Duration::from_secs(10), || !j.rides());
    waits_and_gives_up(&j, "no holder");
    j.hold_writes(false);
    caught_up(&j);
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 2, "nothing dropped");
}

/// The judge's backlog: a segment's worth for each segment between the write thread and the stage's end.
#[test]
fn the_backlog_counts_a_segment_for_each_segment_between() {
    use super::ride::behind_bytes;
    use crate::handoff::pos;
    assert_eq!(behind_bytes(pos(0, 100), pos(0, 100), 1_000), 0);
    assert_eq!(behind_bytes(pos(0, 100), pos(0, 400), 1_000), 300);
    assert_eq!(behind_bytes(pos(0, 900), pos(1, 50), 1_000), 150);
    assert_eq!(behind_bytes(pos(0, 900), pos(2, 50), 1_000), 1_150);
}

// ================================================================================================================
// Hand-made stages: the drain's rules on bytes a holder keeps.
// ================================================================================================================

/// A segment of `n` records written by a journal that never crashed: its bytes are a stage's image.
fn image_of(n: u64) -> (Scratch, Vec<u8>) {
    let dir = Scratch::created("hold-image");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    for i in 0..n {
        j.append_command(1_000, &ingest(i)).unwrap();
    }
    drop(j);
    let bytes = std::fs::read(segment_path(&dir, 0)).unwrap();
    (dir, bytes)
}

/// Working segment 0 of `dir`: `image` with every byte from offset `keep` on zeroed.
fn plant_working(dir: &Path, image: &[u8], keep: usize) -> Vec<u8> {
    let mut work = image.to_vec();
    work[keep..].fill(0);
    std::fs::write(segment_path(dir, 0), &work).unwrap();
    work
}

/// A holder for `dir`, started by hand, and a link to it.
fn holder_for(dir: &Path) -> (Child, Link) {
    let holder = test_holder();
    let child = Command::new(&holder.program)
        .args(&holder.args)
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut link = None;
    wait_until("the holder listens", Duration::from_secs(10), || {
        link = Link::connect(&dir.join(STAGE_SOCK), Duration::from_secs(5)).ok();
        link.is_some()
    });
    (child, link.unwrap())
}

/// Hold a stage of control page `ctrl` and image `image` in `dir`'s holder, written through the memfd (nothing
/// mapped), and close the link so the holder keeps it for the next client.
fn hold_crafted(dir: &Path, ctrl: &[u8], image: &[u8]) -> Child {
    let stage = StageMemory::new(image.len()).unwrap();
    let fd: File = stage.fd.expect("a memfd on Linux");
    fd.write_all_at(ctrl, 0).unwrap();
    fd.write_all_at(image, CTRL as u64).unwrap();
    let (child, link) = holder_for(dir);
    link.hold(&fd).unwrap();
    child
}

/// The memfd is SEALED: nobody holding it can shrink it under the core (a SIGBUS) or grow it.
#[test]
fn a_stage_is_a_sealed_memfd() {
    let stage = StageMemory::new(64 * 1024).unwrap();
    let seals = rustix::fs::fcntl_get_seals(stage.fd.as_ref().unwrap()).unwrap();
    use rustix::fs::SealFlags;
    assert!(seals.contains(SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL), "{seals:?}");
    assert_eq!(stage.fd.unwrap().metadata().unwrap().len(), (CTRL + 64 * 1024) as u64);
}

/// **The control page** (the stage's format-version header): what `ctrl_bytes` writes parses back, and a page of
/// another magic or layout does not.
#[test]
fn the_control_page_round_trips_and_refuses_another_layout() {
    let b = ctrl_bytes(7, 1_234, LIST_VERSION);
    assert_eq!(
        StageCtrl::parse(&b),
        Some(StageCtrl { index: 7, first_sequence: 1_234, version: LIST_VERSION })
    );
    let mut other = b;
    other[4..8].copy_from_slice(&(CTRL_LAYOUT + 1).to_le_bytes());
    assert_eq!(StageCtrl::parse(&other), None);
    let mut magic = b;
    magic[0] = b'X';
    assert_eq!(StageCtrl::parse(&magic), None);
}

/// **The holder's protocol** (test 2): HOLD, LIST (each descriptor its stage), RELEASE; a second holder for the same
/// folder loses the lock and exits 0; once its client goes and it holds nothing, the holder exits.
#[test]
fn the_holder_holds_lists_and_releases_and_is_alone_in_its_folder() {
    let dir = Scratch::created("hold-protocol");
    let (mut first, link) = holder_for(&dir);
    let stages: Vec<StageMemory> = (0..2u8)
        .map(|i| {
            let s = StageMemory::new(4096).unwrap();
            s.fd.as_ref().unwrap().write_all_at(&[i + 1], 0).unwrap();
            s
        })
        .collect();
    let ids: Vec<u64> = stages.iter().map(|s| link.hold(s.fd.as_ref().unwrap()).unwrap()).collect();
    assert_ne!(ids[0], ids[1]);
    let listed = link.list().unwrap();
    assert_eq!(listed.iter().map(|(id, _)| *id).collect::<Vec<_>>(), ids);
    for (i, (_, fd)) in listed.iter().enumerate() {
        let mut b = [0u8; 1];
        fd.read_exact_at(&mut b, 0).unwrap();
        assert_eq!(b[0], i as u8 + 1, "each listed descriptor is its stage");
    }

    let second = Command::new(&test_holder().program)
        .args(&test_holder().args)
        .arg(&*dir)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(second.success(), "a second holder of the folder exits 0");
    assert_eq!(link.list().unwrap().len(), 2, "the first one still serves");

    link.release(ids[0]).unwrap();
    assert_eq!(link.list().unwrap().len(), 1);
    link.release(ids[1]).unwrap();
    assert!(link.list().unwrap().is_empty());
    drop(link);
    assert!(first.wait().unwrap().success(), "empty and without a client, it exits");
    assert!(!dir.join(STAGE_SOCK).exists());
}

/// **A holder with stages and no client exits once its socket's path is no longer its socket** (the folder moved by
/// hand), failing, rather than holding them for ever.
#[test]
fn a_holder_exits_when_its_socket_is_moved() {
    let dir = Scratch::created("hold-moved");
    let (mut child, link) = holder_for(&dir);
    link.hold(StageMemory::new(4096).unwrap().fd.as_ref().unwrap()).unwrap();
    drop(link);
    std::fs::rename(dir.join(STAGE_SOCK), dir.join("moved.sock")).unwrap();
    let until = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < until, "the holder outlived its socket");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!status.success(), "it says it dropped what it held");
}

/// Only the holder's own user may talk to it (`SO_PEERCRED`).
#[test]
fn only_its_own_user_may_talk_to_a_holder() {
    let own = rustix::process::getuid();
    assert!(peer_allowed(own, own));
    let other = rustix::process::Uid::from_raw_unchecked(own.as_raw().wrapping_add(1));
    assert!(!peer_allowed(other, own));
}

/// The control page a whole-image stage of segment 0 carries, taken from `image`'s header.
fn ctrl_of(image: &[u8]) -> [u8; crate::stage::CTRL_USED] {
    let first = u64::from_le_bytes(image[8..16].try_into().unwrap());
    let version = u32::from_le_bytes(image[4..8].try_into().unwrap());
    ctrl_bytes(0, first, version)
}

/// **The drain copies a held stage's whole frames past the working file's end** (the memfd image is laid out offset
/// for offset like its segment, test 1), and a kill mid-frame (its length unwritten, check and payload there) ends it
/// at the last whole frame: `open` resumes in place (test 4).
#[test]
fn the_drain_takes_whole_frames_and_stops_before_a_frame_cut_mid_way() {
    let (written, mut image) = image_of(40);
    let starts = frame_starts(&segment_path(&written, 0));
    let last = *starts.last().unwrap();
    image[last..last + 4].fill(0); // the length is written last: a kill mid-frame left it unwritten
    let dir = Scratch::created("hold-midframe");
    plant_working(&dir, &image, starts[10]);
    let mut holder = hold_crafted(&dir, &ctrl_of(&image), &image);
    let j = Journal::open(&dir, small_config()).unwrap();
    assert_eq!(
        (j.segment_index, j.cursor),
        (0, last),
        "resumed in place after the last whole frame"
    );
    drop(j);
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 39);
    assert!(holder.wait().unwrap().success(), "released, the holder exits");
}

/// **A drain killed after its sync and before its release is repeated by the next, which changes nothing** (test 7):
/// the stage is still held, its frames are in the file already (dedup by offset), and it is released now.
#[test]
fn a_second_drain_changes_no_byte_and_releases() {
    let (written, image) = image_of(30);
    let starts = frame_starts(&segment_path(&written, 0));
    let dir = Scratch::created("hold-again");
    plant_working(&dir, &image, starts[5]);
    let mut holder = hold_crafted(&dir, &ctrl_of(&image), &image);
    // the first drain, killed before its release: the repair it runs, and no release
    {
        let link = Link::connect(&dir.join(STAGE_SOCK), Duration::from_secs(5)).unwrap();
        let (_, fd) = link.list().unwrap().pop().unwrap();
        let mut bytes = vec![0u8; fd.metadata().unwrap().len() as usize];
        fd.read_exact_at(&mut bytes, 0).unwrap();
        let ctrl = StageCtrl::parse(&bytes).unwrap();
        let source = crate::durable::RepairSource::Stage {
            image: &bytes[CTRL..],
            first_sequence: ctrl.first_sequence,
            version: ctrl.version,
        };
        assert!(matches!(
            crate::durable::repair_one(&dir, 0, source).unwrap(),
            crate::durable::Repaired::Changed(_)
        ));
    }
    let once = std::fs::read(segment_path(&dir, 0)).unwrap();
    assert_eq!(
        drain_held_stages(&dir).unwrap(),
        Vec::<String>::new(),
        "nothing changes the second time"
    );
    assert_eq!(std::fs::read(segment_path(&dir, 0)).unwrap(), once);
    assert!(holder.wait().unwrap().success(), "released, the holder exits");
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 30);
}

/// **A version raised while the write thread was behind reaches the file** (test 9): the control page's version,
/// written before the frame that needed it, is the drained file's header.
#[test]
fn a_raised_version_in_the_control_page_reaches_the_drained_file() {
    let (written, mut image) = image_of(10);
    assert_eq!(u32::from_le_bytes(image[4..8].try_into().unwrap()), BASE_VERSION);
    // a segment a v42 build began (every lazy step is below this build's base, format 50): its list raises it to 43
    image[4..8].copy_from_slice(&NO_TEXT_VERSION.to_le_bytes());
    let starts = frame_starts(&segment_path(&written, 0));
    let dir = Scratch::created("hold-version");
    plant_working(&dir, &image, starts[3]);
    let mut holder = hold_crafted(&dir, &ctrl_bytes(0, 0, LIST_VERSION), &image);
    let notes = drain_held_stages(&dir).unwrap();
    assert!(
        notes.iter().any(|n| n.contains(&format!("version {NO_TEXT_VERSION} -> {LIST_VERSION}"))),
        "{notes:?}"
    );
    let work = std::fs::read(segment_path(&dir, 0)).unwrap();
    assert_eq!(u32::from_le_bytes(work[4..8].try_into().unwrap()), LIST_VERSION);
    assert!(holder.wait().unwrap().success());
}

/// **A stage that fails its checks keeps its bytes under `torn/`, is released, and leaves the file untouched**
/// (test 10): another layout, a foreign first sequence, a sequence gap.
#[test]
fn a_stage_that_fails_its_checks_is_kept_under_torn_and_released() {
    let (written, image) = image_of(30);
    let starts = frame_starts(&segment_path(&written, 0));
    let mut other_layout = ctrl_of(&image);
    other_layout[4..8].copy_from_slice(&(CTRL_LAYOUT + 1).to_le_bytes());
    let foreign_first = ctrl_bytes(0, 999, BASE_VERSION);
    // frame 5 cut out: the frame at the working file's end carries sequence 6 where 5 follows
    let gap: Vec<u8> = [&image[..starts[5]], &image[starts[6]..]].concat();
    for (what, ctrl, stage) in [
        ("another layout", other_layout, image.clone()),
        ("a foreign first sequence", foreign_first, image.clone()),
        ("a sequence gap", ctrl_of(&image), gap),
    ] {
        let dir = Scratch::created("hold-refused");
        let work = plant_working(&dir, &image, starts[5]);
        let mut holder = hold_crafted(&dir, &ctrl, &stage);
        let notes = drain_held_stages(&dir).unwrap();
        assert!(notes.iter().any(|n| n.contains("refused")), "{what}: {notes:?}");
        assert_eq!(
            std::fs::read(segment_path(&dir, 0)).unwrap(),
            work,
            "{what}: the file untouched"
        );
        let kept: Vec<_> = std::fs::read_dir(dir.join(crate::TORN_DIR)).unwrap().collect();
        assert_eq!(kept.len(), 1, "{what}");
        let bytes = std::fs::read(kept[0].as_ref().unwrap().path()).unwrap();
        assert_eq!(&bytes[..ctrl.len()], &ctrl[..], "{what}: the control page kept");
        assert_eq!(&bytes[CTRL..CTRL + stage.len()], &stage[..], "{what}: the image kept");
        assert!(holder.wait().unwrap().success(), "{what}: released, the holder exits");
        assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 5, "{what}: the boot goes on");
    }
}
