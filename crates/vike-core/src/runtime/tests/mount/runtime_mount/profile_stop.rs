//! **The operator's stop of a PROFILE mount survives a restart** (decision 0113's verdict 5 as amended 2026-12-28, the
//! owner's «1-6 - agree», question 6): the profile mounts every strategy it names again at each start, so his stop
//! (`Command::UnmountStrategy`, either form) rides the `Snapshot`, and the boot brings the mount back STOPPED, its share
//! with it, until his `Command::ResumeMount`. A profile mount he did not stop starts as before, one he removed from the
//! profile is not mounted again, and his own mount of the id at run time runs it. Each restart here is the journal's:
//! the `Snapshot` the boundary writes after the stop (`RARE_MOUNT_SNAP_DUE`), read back and handed to the next boot as
//! `RestoreReport::apply_to` hands it.

use super::*;
use crate::runtime::core_thread::RARE_MOUNT_SNAP_DUE;
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_execution::MountStopCause;
use vike_journal::JournalSnapshotMountAttribution;
use vike_order_sessions::OrderSessions;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// The profile mount the operator stops (slot 0 while the profile names it).
const STOPPED: &str = "pf-a";
/// …and its sibling he leaves running.
const RUNNING: &str = "pf-b";

/// Counts the `on_feed_status` hooks it hears.
struct Counted(Arc<AtomicUsize>);

impl Strategy<LiveBroker<'_>> for Counted {
    fn on_feed_status(&mut self, _broker: &mut LiveBroker, _status: FeedStatus) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// What a boot's profile mounts hear: [`STOPPED`] runs a [`Sharer`] over `orders`, every other a [`Counted`] over
/// `heard`. `owners`: the state dir of the ownership file every boot writes and restores from, the venue's restore
/// gate open (none by default).
struct Profile {
    orders: ShareOrders,
    heard: Arc<AtomicUsize>,
    owners: Option<std::path::PathBuf>,
}

impl Profile {
    fn new() -> Self {
        Profile { orders: share_orders(), heard: Arc::new(AtomicUsize::new(0)), owners: None }
    }

    /// A boot journaling into `dir` whose profile names `ids` (in order, on `sim`/`BTCUSDT`/`1m`, each by its
    /// controller id) and whose last `Snapshot` held `rows`: what the tradehub's live arm hands the core
    /// (`profile_mount_ids`), a factory for a mount at run time beside it.
    fn boot(
        &self,
        dir: &Scratch,
        ids: &[&str],
        rows: Vec<JournalSnapshotMountAttribution>,
    ) -> Core {
        let mut mounts = ids.iter().map(|&id| {
            let strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send> = if id == STOPPED {
                Box::new(Sharer { orders: Arc::clone(&self.orders) })
            } else {
                Box::new(Counted(Arc::clone(&self.heard)))
            };
            Mount {
                controller_id: Some(id.to_string()),
                ..crate::testkit::mount_of(Venue::Sim, "BTCUSDT", "1m", strategy)
            }
        });
        let profile = ids.iter().map(|id| vike_model::mount_id_with(Some(id), "", "", ""));
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: mounts.next(),
            extra_mounts: mounts.collect(),
            strategy_factory: Some(sharer_factory(&self.orders)),
            mount_attribution: rows,
            profile_mount_ids: Some(profile.map(|id| vike_model::MountId::new(&id)).collect()),
            order_owners: self.owners.as_deref().map(|dir| {
                Box::new(vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(dir)) as _
            }),
            journal_fence_waits_out_stalls: true,
            journal: Some(crate::JournalConfig::at(dir.to_path_buf())),
            ..CoreConfig::default()
        };
        let config = match self.owners {
            Some(_) => crate::runtime::restore_tests::open(config),
            None => config,
        };
        let mut core = core_with(config);
        // a core with mounts captures its fills, as `spawn_core_multi` arms it (`order_owners.rs`'s `assembled`)
        core.hot.engine.collect_applied_fills = true;
        core
    }
}

/// The live slot of profile mount `id` (its controller id).
fn slot(core: &Core, id: &str) -> Option<usize> {
    core.hot
        .mount_ids
        .live_slot_of(&vike_model::mount_id_with(Some(id), "", "", ""), &core.hot.mounts)
}

/// Why the operator reads mount `id` as stopped on its published row (`None`: it runs).
fn listed(core: &mut Core, id: &str) -> Option<MountStopCause> {
    let want = vike_model::mount_id_with(Some(id), "", "", "");
    let rows = core.published_mount_rows();
    rows.iter().find(|r| r.mount_id.name() == want).expect("the mount is listed").stopped
}

/// [`STOPPED`] holds `size` long at 100: its own row and the account's book (white-box, as `unmount_close.rs`'s
/// `opposite_core` writes a share).
fn long(core: &mut Core, size: f64) {
    let at = slot(core, STOPPED).expect("mounted");
    core.hot.mount_attribution[at].size = size;
    core.hot.mount_attribution[at].average_price = 100.0;
    let key = (
        vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"),
        vike_model::events::PositionSide::Both,
    );
    let entry = vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() };
    core.hot.engine.account.positions.insert(key, entry);
}

/// The operator's stop of `id`, keeping (`Keep`) or closing (`Close`) its position.
fn stop(core: &mut Core, id: &str, position: vike_model::UnmountPosition) {
    core.dispatch(Ingest::Command(Command::UnmountStrategy {
        controller_id: id.to_string(),
        position,
    }));
}

/// The node stops: the boundary writes the `Snapshot` a stop asks for (`boundary_with`'s `RARE_MOUNT_SNAP_DUE` arm),
/// the journal is flushed, the core goes, and the newest `Snapshot`'s rows are what the next boot is handed.
fn restart_rows(mut core: Core, dir: &Scratch) -> Vec<JournalSnapshotMountAttribution> {
    let now = core.hot.engine.now_ms;
    core.write_snap_after_delivery(now);
    crate::testkit::waiting_out_stalls(|| {
        core.cold.journal.get_mut().expect("journaling is on").flush()
    })
    .expect("flush");
    drop(core);
    let records = vike_journal::Journal::read_all(dir, &vike_order_sessions::test_support::table())
        .expect("the journal reads back");
    let rows = records.iter().rev().find_map(|r| match r {
        vike_journal::JournalRecord::Snapshot { mount_attribution, .. } => {
            Some(mount_attribution.clone())
        }
        _ => None,
    });
    rows.expect("a Snapshot")
}

/// The profile's mounts hear a hook (a feed status): how many orders [`STOPPED`] sent from it, and whether its
/// sibling heard it.
fn hook(core: &mut Core, profile: &Profile) -> (usize, bool) {
    let (sent, heard) =
        (core.hot.engine.client.submissions.len(), profile.heard.load(Ordering::Relaxed));
    profile.orders.lock().unwrap().push((1, 1.0));
    core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let sent = core.hot.engine.client.submissions.len() - sent;
    profile.orders.lock().unwrap().clear();
    (sent, profile.heard.load(Ordering::Relaxed) > heard)
}

/// **A stop that keeps the position**: long 3, stopped by the operator, the node restarts. The profile mounts it again
/// STOPPED (its row says so), long 3 still, and no hook reaches it, while its sibling runs as before; the operator's
/// resume runs it, and the next restart leaves it running. The stop asks the boundary for a `Snapshot` at once, so a
/// crash after it keeps it too.
#[test]
fn a_profile_mount_the_operator_stopped_comes_back_stopped_with_its_share_until_resumed() {
    let profile = Profile::new();
    let first = Scratch::reserved("vrt-profile-stop-keep");
    let mut core = profile.boot(&first, &[STOPPED, RUNNING], Vec::new());
    long(&mut core, 3.0);
    stop(&mut core, STOPPED, vike_model::UnmountPosition::Keep);
    assert!(slot(&core, STOPPED).is_none(), "PREMISE: stopped, its slot tombstoned");
    let snap_asked = core.rare & RARE_MOUNT_SNAP_DUE != 0;
    let rows = restart_rows(core, &first);

    let second = Scratch::reserved("vrt-profile-stop-keep-2");
    let mut core = profile.boot(&second, &[STOPPED, RUNNING], rows);
    let at = slot(&core, STOPPED).expect("the profile mounts it again");
    assert!(core.mount_is_stopped(at), "it comes back STOPPED: {:?}", core.hot.recent);
    assert_eq!(
        listed(&mut core, STOPPED),
        Some(MountStopCause::Operator),
        "and the operator reads it stopped by HIM, not by its not-active policy"
    );
    assert_eq!(core.hot.mount_attribution[at].size, 3.0, "its share comes back with it");
    let running = slot(&core, RUNNING).expect("its sibling is mounted");
    assert!(!core.mount_is_stopped(running), "the sibling he did not stop starts as before");
    assert_eq!(hook(&mut core, &profile), (0, true), "no hook reaches it; its sibling hears one");

    core.dispatch(Ingest::Command(Command::ResumeMount { mount_id: STOPPED.into() }));
    assert!(!core.mount_is_stopped(at), "the operator's resume runs it: {:?}", core.hot.recent);
    assert_eq!(listed(&mut core, STOPPED), None);
    assert_eq!(hook(&mut core, &profile), (1, true), "resumed, it trades again");
    let rows = restart_rows(core, &second);

    let third = Scratch::reserved("vrt-profile-stop-keep-3");
    let core = profile.boot(&third, &[STOPPED, RUNNING], rows);
    let at = slot(&core, STOPPED).expect("mounted");
    assert!(!core.mount_is_stopped(at), "resumed before the restart: it starts running");
    assert!(snap_asked, "the stop asked the boundary for its Snapshot: a crash after it keeps it");
}

/// **A stop-and-close the restart cut**: long 3, the operator's stop-and-close sends the close, and the node restarts
/// before it fills. The profile mounts it again STOPPED with what it holds, never running.
#[test]
fn a_profile_mount_restarted_mid_close_comes_back_stopped_with_its_share() {
    let profile = Profile::new();
    let first = Scratch::reserved("vrt-profile-stop-closing");
    let mut core = profile.boot(&first, &[STOPPED, RUNNING], Vec::new());
    long(&mut core, 3.0);
    stop(&mut core, STOPPED, vike_model::UnmountPosition::Close);
    let last = core.hot.engine.client.submissions.last().expect("an order was sent");
    assert_eq!(
        (last.side, last.qty, last.reduce_only),
        (-1, 3.0, true),
        "PREMISE: the close is out: {:?}",
        core.hot.recent
    );
    assert!(slot(&core, STOPPED).is_some(), "PREMISE: closing, in its slot");
    assert_eq!(listed(&mut core, STOPPED), Some(MountStopCause::Closing), "listed as closing");
    let rows = restart_rows(core, &first);

    let second = Scratch::reserved("vrt-profile-stop-closing-2");
    let mut core = profile.boot(&second, &[STOPPED, RUNNING], rows);
    let at = slot(&core, STOPPED).expect("the profile mounts it again");
    assert!(core.mount_is_stopped(at), "it comes back STOPPED, not running: {:?}", core.hot.recent);
    assert_eq!(
        listed(&mut core, STOPPED),
        Some(MountStopCause::Operator),
        "his stop: the core closes it no more after the restart"
    );
    assert_eq!(core.hot.mount_attribution[at].size, 3.0, "with what it held");
    assert!(!core.mount_is_stopped(slot(&core, RUNNING).expect("mounted")));
}

/// **An order still working at the crash binds to the stopped profile mount** (decision 0113's verdict 3: the boot binds
/// an order to the mount of its id): long 2 with a buy of 1 resting, the operator's stop sends its cancel, and the
/// process dies before it lands. The profile mounts the id again STOPPED, so the order is that mount's, not a parked
/// share's (no parked line waits under the id: the stop-keep law's cancel, `share_stopped`, is not asked). Its fill
/// books into the stopped mount's share, and the mount sends nothing new: no cancel, no order, no hook.
#[test]
fn an_order_working_at_the_crash_binds_to_the_stopped_profile_mount_and_its_fill_books_there() {
    let owners = Scratch::reserved("vrt-profile-stop-working-owners");
    let profile = Profile { owners: Some(owners.to_path_buf()), ..Profile::new() };
    let first = Scratch::reserved("vrt-profile-stop-working");
    let mut core = profile.boot(&first, &[STOPPED, RUNNING], Vec::new());
    trade(&mut core, &profile.orders, 1, 2.0, 100.0);
    let resting = place(&mut core, &profile.orders, 1, 1.0);
    stop(&mut core, STOPPED, vike_model::UnmountPosition::Keep);
    let cancels = &core.hot.engine.client.cancels;
    assert!(cancels.contains(&resting.to_string()), "PREMISE: its cancel is out: {cancels:?}");
    let rows = restart_rows(core, &first);

    let second = Scratch::reserved("vrt-profile-stop-working-2");
    let mut core = profile.boot(&second, &[STOPPED, RUNNING], rows);
    let at = slot(&core, STOPPED).expect("the profile mounts it again");
    assert!(core.mount_is_stopped(at), "PREMISE: stopped: {:?}", core.hot.recent);
    assert_eq!(core.hot.mount_attribution[at].size, 2.0, "PREMISE: its share");
    let report = crate::runtime::restore_tests::report(&resting, vike_model::OrderStatus::Accepted);
    crate::runtime::restore_tests::run(&mut core, vec![report], Vec::new());
    assert_eq!(
        core.mount_of_name(&resting),
        Some(at),
        "bound to the stopped mount: {:?}",
        core.hot.recent
    );
    let cancels = &core.hot.engine.client.cancels;
    assert!(cancels.is_empty(), "the boot's pass cancels nothing: {cancels:?}");

    let sent = core.hot.engine.client.submissions.len();
    fill_at(&mut core, resting.as_str(), 1, 1.0, 101.0);
    assert_eq!(
        core.hot.mount_attribution[at].size, 3.0,
        "its fill books into the stopped mount's share"
    );
    assert_eq!(hook(&mut core, &profile), (0, true), "no hook reaches it; its sibling hears one");
    assert_eq!(core.hot.engine.client.submissions.len(), sent, "it sends nothing new");
    assert!(core.hot.engine.client.cancels.is_empty(), "and cancels nothing");
}

/// **A stop-and-close that reached flat**: a flat mount's stop-and-close unmounts it at once; after the restart the
/// profile mounts it again STOPPED and flat, until the operator's resume.
#[test]
fn a_profile_mount_stopped_and_closed_to_flat_comes_back_stopped() {
    let profile = Profile::new();
    let first = Scratch::reserved("vrt-profile-stop-flat");
    let mut core = profile.boot(&first, &[STOPPED, RUNNING], Vec::new());
    stop(&mut core, STOPPED, vike_model::UnmountPosition::Close);
    assert!(slot(&core, STOPPED).is_none(), "PREMISE: flat, so unmounted at once");
    let rows = restart_rows(core, &first);

    let second = Scratch::reserved("vrt-profile-stop-flat-2");
    let mut core = profile.boot(&second, &[STOPPED, RUNNING], rows);
    let at = slot(&core, STOPPED).expect("the profile mounts it again");
    assert!(core.mount_is_stopped(at), "it comes back STOPPED: {:?}", core.hot.recent);
    assert_eq!(core.hot.mount_attribution[at].size, 0.0);
    assert_eq!(hook(&mut core, &profile), (0, true));
    core.dispatch(Ingest::Command(Command::ResumeMount { mount_id: STOPPED.into() }));
    assert_eq!(hook(&mut core, &profile), (1, true), "resumed, it trades");
}

/// **A mount the operator removed from the PROFILE is not mounted again**: stopped, then left out of the profile, the
/// restart mounts only its sibling, and a resume of its id finds no mount. Its stop goes with the removal: added to the
/// profile again, it runs.
#[test]
fn a_profile_mount_removed_from_the_profile_is_not_mounted_again() {
    let profile = Profile::new();
    let first = Scratch::reserved("vrt-profile-stop-removed");
    let mut core = profile.boot(&first, &[STOPPED, RUNNING], Vec::new());
    stop(&mut core, STOPPED, vike_model::UnmountPosition::Keep);
    let rows = restart_rows(core, &first);

    let second = Scratch::reserved("vrt-profile-stop-removed-2");
    let mut core = profile.boot(&second, &[RUNNING], rows);
    assert!(slot(&core, STOPPED).is_none(), "not in the profile: not mounted");
    assert!(!core.mount_is_stopped(slot(&core, RUNNING).expect("mounted")));
    core.dispatch(Ingest::Command(Command::ResumeMount { mount_id: STOPPED.into() }));
    let refused = said_note(&core, NoteCoreMountId::ResumeRefusedNoMount.word());
    assert_eq!(refused.len(), 1, "a resume finds no mount: {:?}", core.hot.recent);
    assert!(slot(&core, STOPPED).is_none(), "and mounts none");
    let rows = restart_rows(core, &second);

    let third = Scratch::reserved("vrt-profile-stop-removed-3");
    let core = profile.boot(&third, &[STOPPED, RUNNING], rows);
    let at = slot(&core, STOPPED).expect("added to the profile again: mounted");
    assert!(!core.mount_is_stopped(at), "the stop went with its removal: it runs");
}

/// **The operator's own mount of a stopped profile mount's id runs it** (his word, as a remount always was): stopped,
/// then mounted again at run time, it trades, and the next restart's profile mount of the id runs too.
#[test]
fn a_runtime_mount_of_a_stopped_profile_mounts_id_runs_it() {
    let profile = Profile::new();
    let first = Scratch::reserved("vrt-profile-stop-remount");
    let mut core = profile.boot(&first, &[STOPPED, RUNNING], Vec::new());
    stop(&mut core, STOPPED, vike_model::UnmountPosition::Keep);
    core.dispatch(mount_command(spec(STOPPED)));
    let at = slot(&core, STOPPED).expect("mounted at run time");
    assert!(!core.mount_is_stopped(at), "his mount runs it: {:?}", core.hot.recent);
    assert_eq!(hook(&mut core, &profile).0, 1, "and it trades");
    let rows = restart_rows(core, &first);

    let second = Scratch::reserved("vrt-profile-stop-remount-2");
    let core = profile.boot(&second, &[STOPPED, RUNNING], rows);
    assert!(!core.mount_is_stopped(slot(&core, STOPPED).expect("mounted")), "it starts running");
}
