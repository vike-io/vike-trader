//! **The `.rs` mounts the start deactivated for their BUILD** (the owner's ruling of 2026-11-14: the tradehub
//! does not wait for a build). The start judged each file without building it
//! (`crate::config::ProfileDaemon::resolve_mount_awaiting_build`) and the core PARKED its mount
//! (`vike_core::CoreConfig::mounts_awaiting_strategy`); here, once the core runs, each file is built and opened
//! in its sandboxed process on a thread of its own, and the mount is handed to the core
//! (`vike_execution::AccountChange::AddMounts`), which mounts it on
//! the fields the start built for it and journals its strategy file then.
//!
//! - While it builds, the mount is NOT RUNNING with the reason `building <file>`: its row and the identity
//!   block's params line say so (`crate::config::MountBuilds`, read by the publisher, which reads the build's
//!   answer there once it runs), and the core holds no slot for it, so it places no order.
//! - A build the compiler refuses (or a file that refuses itself, or no sandbox here) leaves it deactivated with
//!   that reason, said at ERROR; the node runs on.
//! - A builder that did not answer (not up yet after a restart, a version skew, a refused key), or answered
//!   "not now" (its disk, its toolchain, its cargo home: [`OpenRefusal::BuilderUnanswered`]), is asked again,
//!   [`FIRST_PAUSE`] doubling to [`LONGEST_PAUSE`], its row saying why meanwhile.
//! - Nothing waits for these threads: the ready line, a restart's shutdown and the teardown never do. A stop
//!   ends a pause at once; a build in flight is abandoned with the process.
//! - **Once built, it meets what a start that did not wait would have met at its assembly** ([`LateStart`]): its
//!   strategy's LEGS are declared by the start's rule (`MountPlacement::declare_strategy_legs`) and each one its engine
//!   does not trade yet is ADMITTED into that engine on the core's lane ahead of the mount ([`LegAdmitter`]), so the
//!   core declares every leg and the keepers feed their bars and ticks; and the profile's `[inputs]` rows the start
//!   could not judge are judged by the start's rule once the last such mount opens ([`InputsAwaited`]). What the start
//!   would have refused leaves the mount deactivated with the start's words; the node runs on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_utility::errors::{CarriedRefusal, Declared};

use crate::MountResolved;
use crate::config::{MountBuilds, OpenRefusal, SandboxBuild, SandboxOpen, SandboxOpened};
use crate::readmit::{ReadmitMiss, ReadmitTarget};
use crate::server::symbol_admission::SymbolAdmitter;

/// The first pause before a builder that did not answer is asked again; doubled at each miss.
const FIRST_PAUSE: Duration = Duration::from_secs(2);
/// The longest pause between two asks of a builder that does not answer.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// How often a pause looks at the stop flag.
const SLICE: Duration = Duration::from_millis(100);

/// The pauses before a builder that did not answer is asked again: [`FIRST_PAUSE`] doubling to [`LONGEST_PAUSE`], the
/// one ladder (`vike_venues::reconnect::ReconnectBackoff`).
pub(super) fn builder_ladder() -> vike_venues::reconnect::ReconnectBackoff {
    vike_venues::reconnect::ReconnectBackoff::new(FIRST_PAUSE, LONGEST_PAUSE)
}

/// How a mount waiting for its build is built and opened: `crate::config::open_built` in the daemon.
pub(super) type Opener =
    Arc<dyn Fn(&SandboxOpen<'_>) -> Result<SandboxOpened, OpenRefusal> + Send + Sync>;

/// One `.rs` mount the start did not build: the build, the mount's spec (what the core mounts) and how its row
/// is written.
pub(super) struct AwaitedMount {
    build: SandboxBuild,
    spec: vike_tradehub_core::MountPlacement,
    /// A `[[mounts]]` profile writes each row self-addressed (`super::mount_rows::mounts_wire_params`).
    multi: bool,
}

impl AwaitedMount {
    /// The mounts of `resolved` that wait for their build, in mount order.
    pub(super) fn of_resolved(resolved: &[MountResolved], multi: bool) -> Vec<AwaitedMount> {
        resolved
            .iter()
            .filter_map(|m| {
                Some(AwaitedMount { build: m.building.clone()?, spec: m.spec.clone(), multi })
            })
            .collect()
    }

    /// The row's params text for `strategy_params`, as the boot wrote the row's.
    fn row(&self, strategy_params: &str) -> String {
        if self.multi {
            super::mount_rows::mount_row_params(&self.spec, strategy_params)
        } else {
            strategy_params.to_string()
        }
    }

    /// [`Self::row`] for a mount that does not run for `why`, its id kept (the row's `refusal_id`).
    fn refused_row(&self, why: &CarriedRefusal) -> CarriedRefusal {
        CarriedRefusal::new(why.declared_id().map(str::to_owned), self.row(&why.to_string()))
    }

    fn said(&self) -> String {
        format!("{}/{} @ {}", self.spec.venue, self.spec.symbol, self.spec.interval)
    }
}

/// The ids the core parks: every mount of `resolved` that waits for its build, and every mount whose file the start
/// refused (`MountResolved::refused`), which nothing unparks before the next start. Each id is interned once, here:
/// the core parks and unparks them by the id, never by its text.
pub(super) fn awaiting_ids(resolved: &[MountResolved]) -> Vec<vike_model::MountId> {
    resolved
        .iter()
        .filter_map(|m| match (&m.building, &m.refused) {
            (Some(build), _) => Some(build.mount_id()),
            (None, Some(_)) => Some(crate::config::mount_id_of(&m.spec)),
            (None, None) => None,
        })
        .map(|id| vike_model::MountId::new(&id))
        .collect()
}

/// Say, on its row, why each mount whose file the start refused does not run (`MountResolved::refused`): the row
/// reads NOT RUNNING with the reason, as a `.rs` mount's failed build does; the node runs on.
pub(super) fn say_refused(resolved: &[MountResolved], multi: bool, builds: &MountBuilds) {
    for m in resolved {
        let Some(why) = &m.refused else { continue };
        let row =
            if multi { super::mount_rows::mount_row_params(&m.spec, why) } else { why.clone() };
        builds.set(&crate::config::mount_id_of(&m.spec), Err(row.into()));
    }
}

/// **What a mount whose build answered meets before the core takes it**: what a start that did not wait for a build
/// does at its assembly, done when the build answers (the module doc's last item).
#[derive(Clone, Default)]
pub(super) struct LateStart {
    /// How its legs get into their engines; `None` on a node with no lease to ask (the paper arm), where the core
    /// declares only the legs its engines trade already and names the rest.
    pub(super) legs: Option<LegAdmitter>,
    /// The profile's `[inputs]` rows the start could not judge.
    pub(super) inputs: InputsAwaited,
}

/// **The legs of a late mount, admitted as the start declares a boot mount's** (`make_engine_accounts`' declared legs):
/// each leg its engine does not trade yet is admitted through the door's source, by the boot's retry round
/// (`crate::readmit::retry_round_quiet`: the facts, the `AdmitSymbol` on the core's lane, the gatewayhub told), BEFORE
/// the mount is handed over on the same lane, so the core's runtime rule finds the engine trading every leg.
#[derive(Clone)]
pub(super) struct LegAdmitter {
    /// The door's source: the facts of a symbol and its admission (the trade leases).
    facts: Arc<dyn SymbolAdmitter>,
    /// The core's command lane: one FIFO with the hand-over of the mount that follows.
    commands: vike_core::CommandSink,
    /// The core's published snapshot: what its engines trade already (their own symbol, a declared leg, an admission).
    /// No admission is sent for such a leg (a declared leg stays declared).
    published: Arc<arc_swap::ArcSwap<vike_execution::CoreSnapshot>>,
}

impl LegAdmitter {
    /// The admitter over `facts` for the core behind `core`: its command lane, and its published snapshot.
    pub(super) fn new(facts: Arc<dyn SymbolAdmitter>, core: &vike_core::CoreHandle) -> Self {
        Self { facts, commands: core.command_sink(), published: core.snapshot_cell() }
    }

    /// Whether the newest engine under `route_key` trades `symbol` already.
    fn trades(&self, route_key: AccountRef, symbol: &str) -> bool {
        let snapshot = self.published.load();
        let block = snapshot.portfolio.venues.iter().rev().find(|b| b.route_key == route_key);
        block.is_some_and(|b| b.trades(symbol))
    }

    /// Admit every leg of `spec` its engine does not trade yet. Returns the legs left out, with the first reason (the
    /// core then names them untraded, as before).
    fn admit(&self, spec: &vike_tradehub_core::MountPlacement) -> (Vec<String>, Option<String>) {
        let misses: Vec<ReadmitMiss> = spec
            .legs
            .iter()
            .map(|leg| (leg_account(spec, leg), leg.symbol.as_str()))
            .filter(|&(route_key, symbol)| !self.trades(route_key, symbol))
            .map(|(route_key, symbol)| ReadmitMiss {
                target: ReadmitTarget { route_key, symbol: symbol.to_string(), flat: false },
                told: false,
                generation: self.facts.generation(route_key),
            })
            .collect();
        if misses.is_empty() {
            return (Vec::new(), None);
        }
        let (left, why) = crate::readmit::retry_round_quiet(&misses, &*self.facts, |c| {
            let _ = self.commands.send_blocking(c);
        });
        // One whose admission went out but whose price or commit did not answer is in the engine: only the untold
        // were left out.
        let out: Vec<String> =
            left.into_iter().filter(|m| !m.told).map(|m| m.target.symbol).collect();
        (out, why)
    }
}

/// The account whose engine books `leg` of a mount on `spec`, by the core's rule (`vike_core`'s
/// `mount_legs_resolution`): the one it names, else the mount's own on the mount's venue, else the default one of
/// the leg's venue.
fn leg_account(spec: &vike_tradehub_core::MountPlacement, leg: &vike_core::MountLeg) -> AccountRef {
    let venue = leg.venue.unwrap_or(spec.venue);
    let label = if leg.names_an_account() {
        leg.account.unwrap_or(AccountLabel::Default)
    } else if venue == spec.venue {
        spec.account.unwrap_or(AccountLabel::Default)
    } else {
        AccountLabel::Default
    };
    AccountRef { venue, label }
}

/// **The `[inputs]` rows a start with a `.rs` mount still building could not judge** (decision 0271): the start refuses
/// a row no mounted strategy reads (`super::profile::unread_inputs_row`), and a mount that has not opened cannot say
/// what it reads. The rows and what the opened mounts read are held here, and judged by the same rule when the last
/// awaited mount opens; a row it fails refuses that mount with the start's words. Nothing is judged once a mount's
/// file was refused (what it would read is unknown), as at the start.
#[derive(Clone, Default)]
pub(super) struct InputsAwaited(Arc<Mutex<InputsState>>);

#[derive(Default)]
struct InputsState {
    rows: std::collections::BTreeMap<String, String>,
    read: Vec<String>,
    /// Awaited mounts that have not opened yet.
    building: usize,
    /// A mount's file was refused, at the start or at its build.
    unknown: bool,
}

impl InputsAwaited {
    /// The rows of `inputs` and what the mounts of `resolved` that run read now; empty when no mount waits for its
    /// build (the start judged the rows itself).
    pub(super) fn of_resolved(
        inputs: &std::collections::BTreeMap<String, String>,
        resolved: &[MountResolved],
    ) -> Self {
        let building = resolved.iter().filter(|m| m.building.is_some()).count();
        if building == 0 {
            return Self::default();
        }
        let read = resolved
            .iter()
            .filter(|m| m.building.is_none() && m.refused.is_none())
            .flat_map(|m| super::profile::strategy_inputs(&*m.strategy))
            .collect();
        let unknown = resolved.iter().any(|m| m.refused.is_some());
        Self(Arc::new(Mutex::new(InputsState { rows: inputs.clone(), read, building, unknown })))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, InputsState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An awaited mount opened, reading `inputs`: the start's words refusing a row, once the last one opened.
    pub(super) fn opened(&self, inputs: Vec<String>) -> Option<String> {
        let mut state = self.state();
        state.read.extend(inputs);
        state.building = state.building.saturating_sub(1);
        if state.building > 0 || state.unknown {
            return None;
        }
        super::profile::unread_inputs_row(&state.rows, &state.read)
    }

    /// An awaited mount will not open (its build or its legs were refused): what it reads stays unknown.
    fn refused(&self) {
        let mut state = self.state();
        state.building = state.building.saturating_sub(1);
        state.unknown = true;
    }
}

/// Build and start every mount of `awaited`, each on a thread of its own, into the core behind `core`; `builds`
/// is what their rows say, `stop` the process's stop flag, `late` what each meets once built. Returns at once.
pub(super) fn start(
    awaited: Vec<AwaitedMount>,
    core: &vike_execution::EventSender,
    builds: &MountBuilds,
    stop: &Arc<AtomicBool>,
    late: &LateStart,
) {
    let open: Opener = Arc::new(crate::config::open_built);
    let _ = start_with(awaited, core, builds, stop, &open, late);
}

/// [`start`] with the opener named (a test's stand-in builds nothing). Returns the threads, for a test to join.
pub(super) fn start_with(
    awaited: Vec<AwaitedMount>,
    core: &vike_execution::EventSender,
    builds: &MountBuilds,
    stop: &Arc<AtomicBool>,
    open: &Opener,
    late: &LateStart,
) -> Vec<std::thread::JoinHandle<()>> {
    let mut threads = Vec::with_capacity(awaited.len());
    for mount in awaited {
        let file = mount.build.file().to_string();
        builds.set(
            &mount.build.mount_id(),
            Err(mount.row(&crate::config::building_words(&file)).into()),
        );
        tracing::warn!(
            file = %file,
            "ARMING: the strategy mount on {} is DEACTIVATED: building {file}. The node runs without it, \
             every other mount runs, and it starts by itself when its build answers",
            mount.said()
        );
        let (core, builds, stop, open, late) =
            (core.clone(), builds.clone(), Arc::clone(stop), Arc::clone(open), late.clone());
        match std::thread::Builder::new()
            .name("strategy-build".to_string())
            .spawn(move || build_and_mount(&mount, &core, &builds, &stop, &*open, &late))
        {
            Ok(thread) => threads.push(thread),
            Err(e) => tracing::error!(
                file = %file,
                "the strategy mount's build thread could not be started ({e}): it stays DEACTIVATED until \
                 the next start"
            ),
        }
    }
    threads
}

/// One mount's whole wait: build and open it (asking a builder that did not answer again), then hand it to the
/// core; or leave it deactivated with the reason.
fn build_and_mount(
    mount: &AwaitedMount,
    core: &vike_execution::EventSender,
    builds: &MountBuilds,
    stop: &AtomicBool,
    open: &dyn Fn(&SandboxOpen<'_>) -> Result<SandboxOpened, OpenRefusal>,
    late: &LateStart,
) {
    let id = mount.build.mount_id();
    let mut ladder = builder_ladder();
    let mut last: Option<CarriedRefusal> = None;
    while !stop.load(Ordering::Relaxed) {
        match mount.build.open(open) {
            Ok(opened) => return mount_opened(mount, opened, core, builds, stop, late),
            Err(OpenRefusal::Refused(why)) => {
                late.inputs.refused();
                stays_deactivated(mount, builds, &why);
                return;
            }
            Err(OpenRefusal::BuilderUnanswered(why)) => {
                if last.as_ref() != Some(&why) {
                    tracing::warn!(
                        file = mount.build.file(),
                        "the strategy mount on {} waits: {why}. The builder is asked again, every {} s at \
                         the longest",
                        mount.said(),
                        LONGEST_PAUSE.as_secs()
                    );
                    builds.set(&id, Err(mount.refused_row(&why)));
                    last = Some(why);
                }
                let mut left = ladder.failed();
                while !left.is_zero() && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(SLICE.min(left));
                    left = left.saturating_sub(SLICE);
                }
            }
        }
    }
}

/// The mount does not run for `why`, said at ERROR and on its row; the node runs on.
fn stays_deactivated(mount: &AwaitedMount, builds: &MountBuilds, why: &CarriedRefusal) {
    tracing::error!(
        file = mount.build.file(),
        "the strategy mount on {} stays DEACTIVATED: {why}. The node runs on without it; fix the \
         file (or the profile row it names) and restart the tradehub",
        mount.said()
    );
    builds.set(&mount.build.mount_id(), Err(mount.refused_row(why)));
}

/// The file is built and open: judge what the start judges at its assembly (its legs by the start's rule, the
/// `[inputs]` rows), re-arm it at its account's commission rate when the start resolved one (as the assembly re-arms a mount
/// that opened there), give it the core's lane, admit its legs into their engines, and hand the mount to the core.
fn mount_opened(
    mount: &AwaitedMount,
    opened: SandboxOpened,
    core: &vike_execution::EventSender,
    builds: &MountBuilds,
    stop: &AtomicBool,
    late: &LateStart,
) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let SandboxOpened { strategy, echo, remote, sdk } = opened;
    // Its legs (the symbols it trades beside its own) and what it reads, as the start resolves a built file's
    // (`super::profile::resolve_mounts`), each call guarded the same way.
    let mut spec = mount.spec.clone();
    let symbols = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| strategy.symbols()))
        .unwrap_or_else(|_| {
            tracing::error!(
                "the mounted strategy's symbol declaration panicked: it trades its own symbol alone"
            );
            Vec::new()
        });
    let judged = match spec.declare_strategy_legs(symbols) {
        Ok(()) => {
            late.inputs.opened(super::profile::strategy_inputs(&*strategy)).map_or(Ok(()), Err)
        }
        Err(why) => {
            late.inputs.refused();
            Err(why)
        }
    };
    if let Err(why) = judged {
        stays_deactivated(mount, builds, &CarriedRefusal::new(None, why));
        return;
    }
    if let Some(remote) = &remote {
        // Its process is read on its row and by the alert mount from now on (decision 0281).
        builds.set_sandbox(remote.mount_id(), crate::config::sandbox_reading(remote.clone()));
        if let Some(schedule) = mount.build.account_commission() {
            // A sandboxed re-arm rebuilds in a fresh child and hands back no strategy (`RemoteHandle::commission_rearm`).
            let _ = (remote.commission_rearm())(schedule);
        }
        remote.attach(core.clone());
    }
    // The start resolved this file before its build answered, so its spec names no SDK; the core journals the
    // spec's file as the mount opens, so it carries the SDK the build answered (decision 0296, verdict 3).
    if let Some(file) = spec.strategy_file.as_mut() {
        file.sdk = sdk;
    }
    // Its legs into their engines, ahead of the mount on the same lane (a start declares them at its assembly).
    if let Some(legs) = &late.legs {
        let (left, why) = legs.admit(&spec);
        if !left.is_empty() {
            tracing::warn!(
                file = mount.build.file(),
                legs = ?left,
                "the strategy mount on {} runs without these legs: they could not be admitted into their \
                 engines ({}). The core names them untraded and refuses its orders on them by name",
                mount.said(),
                why.as_deref().unwrap_or("no reason given")
            );
        }
    }
    // a sandboxed proxy with its own gate (`StrategyHosted::into_build`)
    let parcel = strategy.into_build(spec).into_mount();
    if core.add_account_mounts(Box::new(vec![parcel])).is_err() {
        tracing::warn!(
            file = mount.build.file(),
            "the strategy mount on {} was built, and the core had stopped: it is not mounted",
            mount.said()
        );
        return;
    }
    let params = crate::config::echo_params_line(mount.build.file(), &echo);
    tracing::info!(
        file = mount.build.file(),
        "the strategy mount on {} is BUILT and handed to the core, which mounts it now (its strategy file is \
         journaled as it opens): {params}",
        mount.said()
    );
    builds.set(&mount.build.mount_id(), Ok(mount.row(&params)));
}
