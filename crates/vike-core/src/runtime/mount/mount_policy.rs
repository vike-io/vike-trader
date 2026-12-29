//! The root page of a mount's not-active policy: its contract, below. The code is two files:
//! `crates/vike-core/src/runtime/hot/mount_policy.rs` (the one-read tests every hook lane pays:
//! `ensure_mount_started`, `mount_unstarted_or_told`, `mount_is_stopped`) and
//! `crates/vike-core/src/runtime/cold/mount_policy.rs` (the policy carried out, a mount's start, its stop, the
//! operator's resume, and the types `MountPolicySlot` and `ParkedMount`).
//!
//! **A mount's NOT-ACTIVE POLICY, executed by the live core** (decision 0305, verdict 8; the simulator runs the same
//! decision in `vike-simulator`): when a mount's folded trading status changes (`CoreThread::refresh_status` notes
//! the change in [`CoreCold::mount_policy_due`], `trading_status.rs`), the ONE pure decision,
//! `vike_risk::not_active_policy_actions`, says what the mount's policy asks, and the drain-loop boundary
//! carries it out ([`CoreThread::run_mount_policies`], once per drained batch, never per message):
//!
//! - **`pause`** (the default, `CoreConfig::mount_not_active_policies` naming no key): the mount's own OPENING orders
//!   are cancelled once, through the path the budget latch cancels by (`CancelBatch` of the mount's attributed order
//!   client ids, so a sibling mount is untouched; a held, released or emulated one is dropped off the core's books by
//!   the same batch and told `Canceled`). An order is opening when it states no `reduce_only`
//!   (`vike_risk::PolicyActions::cancels`): the mount's reduce-only stops and a bracket's held exits stay.
//!   Its opening conditional arms are disarmed (an arm states no `reduce_only`: one is opening when it is no covered
//!   reduce of the mount's position, the drain's rule for an arm, `CoreThread::opens_on_mount`), its protective ones stay.
//! - **`stop`**: as `pause`, then the mount is STOPPED and its strategy hears `on_stop`: no hook reaches it any more
//!   (`hooks.rs`'s `step_mount_hook` and the bar, order-event and fill lanes ask [`CoreThread::mount_is_stopped`]), and
//!   whatever it sends (its `on_stop`'s orders, a sandboxed mount's late answer) meets the drain, which refuses its
//!   OPENING orders by name and lets a covered reduce through (`broker_drain.rs`'s `OpeningHold`). Only the hook is
//!   cut: its series still moves marks, fills paper, fires conditionals and feeds every input, so its book, its ledger
//!   and its slot stay true. Only the operator's `Command::ResumeMount` ([`CoreThread::resume_mount`]) runs it again,
//!   with `on_start` first (start ... stop, start ... stop); the status coming back to `Active` does not.
//! - **`keep_running`**, a link cause, a wait that lifts by itself, a return to `Active`: nothing
//!   (`vike_risk::not_active_policy_actions`).
//!
//! **The cancels are durable**: a core-held order (an emulated parent, an order held for its release, a held OTO leg)
//! ends with no venue event, so the boundary writes a `Snapshot` after the policy (or a mount's budget latch,
//! `cold/risk.rs`'s `latch_mount`) cancelled one (`RARE_MOUNT_SNAP_DUE`): a crash after it cannot
//! restore what the strategy was told was cancelled. A disarm journals itself.
//!
//! **The stop is durable too**: it rides every `Snapshot` (`vike_journal::JournalSnapshotMountAttribution::stopped`,
//! as the budget latch does), a stop and a resume each ask for one at the boundary, and `assemble_core` puts it back,
//! so a restart (a deploy) never runs a stopped mount again; only the operator's resume does. A mount that is NOT
//! live keeps its stop and its latch too ([`ParkedMount`]): one whose file a boot refused, a profile mount coming back
//! as a runtime one, a slot a hook's panic left empty. Each `Snapshot` carries its flags forward in a row of their own
//! ([`CoreThread::carried_mount_rows`]), until the mount returns, which takes them back
//! ([`CoreThread::take_carried_flags`]), or the operator removes it from the profile: a stop is kept while the mount's
//! policy is still `stop`, a latch while its budget is active, the latch's own rule, at a boot and at a return alike.
//! A boot also keeps a latch only for a mount the profile still names (`CoreConfig::profile_mount_ids`) or the
//! runtime-mount record brings back, and writes a `Snapshot` when it drops one, so a mount removed and later added
//! again under its id starts unlatched, a restore included. An unmount drops its stop; its latch and its loss base
//! wait with its parked share (decision 0113's verdict 5), and a boot keeps them for an id the ownership file marks
//! parked.
//!
//! **The OPERATOR's stop is durable as well** (decision 0113's verdict 5 as amended 2026-12-28): his unmount, either
//! form, marks its id ([`ParkedMount`]'s `unmounted`, a stop-and-close at its begin), asks the boundary for a
//! `Snapshot` and rides each one (`vike_journal::JournalSnapshotMountAttribution::unmounted`), apart from the policy's
//! stop, whose policy may since have changed. The profile mounts every strategy it names again at each start;
//! `assemble_core` mounts this one STOPPED, its share with it, whatever its policy, and its row stays marked until his
//! resume. His own mount of the id at run time takes the mark ([`CoreThread::take_carried_flags`]) and runs; a boot
//! keeps the mark of a mount it does not run by the latch's owners rule, so a mount removed from the profile is not
//! mounted again, and added again later it starts running. His stop is wider than the policy's: it cancels EVERY order
//! of the mount and disarms EVERY arm it armed, the protective ones too, through the policy's own selection and disarm
//! (`CoreThread::arms_of_mount`, `CoreThread::disarm_mount_arms`; door spec §2c), journaled as a disarm is.
//!
//! **The lifecycle** is the backtest's, start ... stop, start ... stop: a mount hears `on_start` before its first
//! hook (`CoreThread::ensure_mount_started`, at each hook lane), at the boot or at a runtime mount alike, as a
//! backtest's strategy hears it before its first bar; a resume hands it `on_start` again. A stopped mount hears none.
//! A mount whose first hook would be a BAR starts at that moment's OPEN, before its fills at the open and before the
//! bar joins its series ([`CoreThread::start_moment_hearers`], ruling В6 «а» of 2026-12-01): its `on_start`
//! reads no bar of the moment and its orders fill at that bar's open, as the backtest's start before its first step.
//! One started by an earlier hook (a quote, a fill) keeps that start.
//!
//! The policy only NARROWS: nothing here sets a `TradingState` or admits an order, and nothing closes a position. A
//! replay core runs no policy and no hook (its tables come from the `Snapshot` above).
