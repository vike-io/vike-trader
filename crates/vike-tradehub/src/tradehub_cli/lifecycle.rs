//! The periodic summary thread, the dead-core watch, the teardown report and the signal-handler outcome log.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::alerts::AlertMount;
use crate::hot_reload;
use crate::journal_watch::JournalWatch;
use vike_boot::shutdown::ShutdownOutcome;
use vike_boot::stop;
use vike_core::CoreHandle;
use vike_tradehub_core::MountPlacement;

/// **Startup phase — the periodic snapshot SUMMARY thread** (also the alerting engine's one input
/// tick, and where the hot-apply queue is drained). Returns the thread's own stop flag and its
/// handle: [`run`] raises the flag at the top of the teardown and joins the handle as a BOUNDED
/// task — see the comment there for why that join must not be inline.
///
/// `alerts` is `mut` here, not at [`run`]'s binding: this is where the engine MOVES onto the tick
/// thread and is mutated (off-fold) on each tick. So does `journal`, the journal's size and growth
/// watch (`crate::journal_watch`; `None` without a journal), whose crossing the engine tells.
pub(super) fn spawn_summary_thread(
    handle: &CoreHandle,
    config: &MountPlacement,
    profile: &crate::config::ProfileDaemon,
    log_reload: vike_log::LogReloadHandles,
    booted: &vike_boot::Booted,
    hot_ticker: hot_reload::HotReloadApplyTicker,
    mut alerts: Option<AlertMount>,
    observe: Option<crate::publish::PublisherHandle>,
    mut journal: Option<JournalWatch>,
    mount_builds: crate::config::MountBuilds,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let summary_stop = Arc::new(AtomicBool::new(false));
    let summary_handle = {
        let cell = handle.snapshot_cell();
        let token = config.symbol.clone();
        let interval = profile.summary_interval();
        let stop = Arc::clone(&summary_stop);
        // The tick side of the hot-apply seam (REQ-7 v2): the applier holds the log-filter
        // reload handles plus the SAME boot fact the `SettingsShowSource` holds (the directory), so
        // a hot apply re-resolves exactly the rows a restart would.
        let hot_applier = hot_reload::HotReloadLogLevelApplier {
            handles: log_reload,
            settings_dir: booted.settings_dir.clone(),
        };
        std::thread::Builder::new()
            .name("th-summary".into())
            .spawn(move || {
                let step = interval.min(Duration::from_millis(100)).max(Duration::from_millis(1));
                let mut waited = Duration::ZERO;
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(step);
                    // Hot applies drain on EVERY wake (≤100 ms), not only on summary prints: the
                    // server thread is holding a `SetSetting` peer against HOT_APPLY_DEADLINE,
                    // and a 5 s summary cadence must not be what times an apply out. Same
                    // thread, same tick loop — still never the fold, never the wire thread.
                    hot_ticker.drain(|key| hot_applier.apply(key));
                    waited += step;
                    if waited < interval {
                        continue;
                    }
                    waited = Duration::ZERO;
                    let snap = cell.load_full();
                    let stopped = observe
                        .as_ref()
                        .map(crate::publish::PublisherHandle::not_running)
                        .unwrap_or_default();
                    println!("{}", crate::summary::summary_line(&snap, &token, &stopped));
                    // Best-effort flush of a status line: a closed stdout has no reader to inform.
                    let _ = std::io::stdout().flush();
                    // Alerting rides the SAME tick, strictly AFTER the protocol line so stdout
                    // ordering is untouched. Absent a mount this `if let` is skipped entirely.
                    // The pure alert evaluator owns no clock by design, so the wall clock is read
                    // HERE and handed to it. The journal watch measures at most once a minute, and
                    // says a crossing itself whether or not alerting is mounted.
                    let now = vike_model::now_ms();
                    let journal_over = journal.as_mut().and_then(|watch| watch.tick(now));
                    if let Some(m) = alerts.as_mut() {
                        m.on_snapshot_stopped(&snap, &stopped, now);
                        // The model drift watch's readings, measured on its own thread (book W9).
                        m.on_drift_readings(now);
                        if let Some(reading) = &journal_over {
                            m.on_journal_growth(reading, now);
                        }
                        // Each sandboxed mount's process, read off its supervisor (decision 0281).
                        m.on_sandboxes(&mount_builds.sandboxes(), now);
                    }
                }
                // The webhook targets' delivery threads, bounded: this thread's join is a teardown task.
                if let Some(m) = alerts {
                    m.stop_delivery(crate::alerts::DELIVERY_STOP_BUDGET);
                }
            })
            .expect("spawn th-summary thread")
    };
    (summary_stop, summary_handle)
}

/// How often the dead-core watch looks at the core.
pub(super) const CORE_WATCH_SLICE: Duration = Duration::from_millis(250);

/// **The dead-core watch** (thread `th-core-watch`): when the core thread is gone (`alive` answers false) while
/// no stop was asked for, it says so at ERROR, raises the process's one stop flag, so the ordinary bounded
/// teardown runs, and returns `true` from the flag it hands back, for [`run`] to exit
/// `vike_utility::cli::CORE_DIED_EXIT` and the supervisor to restart the process: the journal then restores
/// the core. The core catches a panic of its own work (`vike-core`'s panic policy), so this is for what still
/// ends its thread; without it the process stayed up with every protection gone, every command refused "core
/// gone", and a snapshot frozen at its last healthy value. A stop that was already up wins
/// (`crate::late_arm::claim_stop`): an operator's stop ends the core too, and must not read as a death.
/// `alive` is [`vike_core::CommandSink::is_alive`] in production. Never joined: it ends within one
/// [`CORE_WATCH_SLICE`] of the stop; a thread that cannot be spawned is logged and watches nothing.
pub(super) fn spawn_core_watch(
    alive: impl Fn() -> bool + Send + 'static,
    stop: Arc<AtomicBool>,
) -> Arc<AtomicBool> {
    let died = Arc::new(AtomicBool::new(false));
    let thread_died = Arc::clone(&died);
    let spawned = std::thread::Builder::new().name("th-core-watch".into()).spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            if !alive() {
                if crate::late_arm::claim_stop(&stop, &thread_died) {
                    tracing::error!(
                        "THE CORE DIED: the `th-core` thread ended while no stop was asked for (its panic, if \
                         any, is logged above under target `panic`). Nothing halts, cancels or protects any \
                         more, so this tradehub stops and exits {} for its supervisor to restart it; the \
                         journal restores the core at the next start",
                        vike_utility::cli::CORE_DIED_EXIT
                    );
                }
                return;
            }
            std::thread::sleep(CORE_WATCH_SLICE);
        }
    });
    if let Err(e) = spawned {
        tracing::error!(error = %e, "the dead-core watch could not be spawned: a dead core is not noticed");
    }
    died
}

/// How long a stop waits PAST its capped teardown for a journal whose write thread still drains its tail
/// ([`wait_for_stopping_journals`]): the unit's 60 s window (`deploy/vike-tradehub.service`'s `TimeoutStopSec=`, the
/// owner's number of 2026-12-15) less the CI box's 10 s `daemon.shutdown_deadline_ms`, the 10 s the unit gives the steps
/// outside the cap and its margin, and 5 s more, so the process ends before the unit's SIGKILL.
pub(super) const JOURNAL_STOP_GRACE: Duration = Duration::from_secs(35);

/// **A capped teardown waits for a journal still draining** (journal fix C's second PR): while a journal of this
/// process is inside its stop with its write thread putting the tail in the working files (a stalled filesystem holds
/// it, `vike_journal::journals_stopping`), the process waits up to `grace` more instead of exiting at the cap, so a
/// whole-unit stop does not kill the stage holder while it is the tail's only copy: orders that rode the held stage
/// during the stall keep their records. One WARN when it waits, one ERROR if the tail is still not written.
pub(super) fn wait_for_stopping_journals(grace: Duration) {
    if vike_journal::journals_stopping() == 0 {
        return;
    }
    tracing::warn!(
        "the teardown's cap passed while the journal's write thread still puts its tail in the working files (a \
         stalled filesystem): waiting up to {grace:?} more, so the stage holder does not die with the unit while it \
         holds the tail's only copy"
    );
    let until = std::time::Instant::now() + grace;
    while vike_journal::journals_stopping() > 0 {
        if std::time::Instant::now() >= until {
            tracing::error!(
                "the journal's write thread has still not put its tail in the working files {grace:?} past the \
                 teardown's cap: exiting; the stage holder keeps the tail for the next boot, unless the whole unit \
                 stops now, which loses it (reconcile finds at the venue the orders it recorded)"
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// **Shutdown phase — say how the bounded teardown ended**, and return the exit code: 0 on every
/// outcome (an operator stop is not a crash, so a systemd `Restart=on-failure` unit must not read
/// it as one), with the wording keyed to which outcome it was.
pub(super) fn report_teardown(
    outcome: ShutdownOutcome,
    teardown_took: Duration,
    deadline: Duration,
) -> ExitCode {
    match outcome {
        ShutdownOutcome::Graceful => {
            tracing::info!(
                elapsed_ms = teardown_took.as_millis() as u64,
                "vike-tradehub shut down gracefully"
            );
            ExitCode::SUCCESS
        }
        // The orchestration thread died without signalling — a panic in the teardown itself. It
        // returns at once rather than at the deadline, so it must NOT be reported as a hard cap:
        // that wording named a budget nothing had spent. Still exit 0 (an operator stop is not a
        // crash), but say plainly that the teardown did not complete.
        ShutdownOutcome::Aborted { stage } => {
            tracing::error!(
                elapsed_ms = teardown_took.as_millis() as u64,
                stage = ?stage,
                "vike-tradehub teardown ABORTED after {teardown_took:?} — the shutdown \
                 orchestration panicked while {}; flushes past that point did NOT run",
                stage.describe()
            );
            ExitCode::SUCCESS
        }
        ShutdownOutcome::HardCapped { still_running, stage } => {
            // A deliberate stop that outran its deadline — surface it, but still exit 0 so a systemd
            // `Restart=on-failure` unit does not treat an operator stop as a crash.
            //
            // ⚠ The message names the STAGE and the ELAPSED time, not just a count and the budget.
            // It used to read "hard-capped at the 10s deadline; 0 task(s) still in flight", which is
            // self-contradictory: `still_running` counts only the PARALLEL tasks, so it is 0 for the
            // whole of the tail. A live stop printed exactly that and sent an operator hunting a
            // straggler that did not exist, while the real holder was the tail's core join
            // (the alpaca+ctrader live rehearsal (PR #1407), Finding C). Printing `{deadline:?}`
            // was the other half: it echoed the CONFIGURED budget and so could not even show that
            // the time had been spent.
            tracing::warn!(
                elapsed_ms = teardown_took.as_millis() as u64,
                deadline_ms = deadline.as_millis() as u64,
                still_running,
                stage = ?stage,
                "vike-tradehub shutdown hard-capped after {teardown_took:?} (deadline {deadline:?}): {} \
                 — {still_running} parallel task(s) still in flight",
                stage.describe()
            );
            ExitCode::SUCCESS
        }
    }
}

/// Say what [`vike_boot::stop::install_handlers`] did, through the subscriber this binary owns.
///
/// It is a separate step from the install because the install happens FIRST — at the very top of
/// [`main`], before the settings load that decides where logs go — and a library that wrote to a
/// caller's stderr on its own initiative could not be used by a binary whose stdout is a protocol.
/// So the outcome travels as DATA and is reported here, exactly like `settings_warning_lines`.
pub(super) fn log_handler_outcome(outcome: &stop::HandlerOutcome) {
    match outcome {
        // ⚠ The line names what THIS platform actually installed. `deploy/vike-tradehub.service`
        // tells an operator to grep the log for the unix wording as proof the build is new enough,
        // so the two must not be one string that is half true on each platform — and B10 gave
        // Windows a real arm while leaving this message claiming a signal that does not exist there.
        #[cfg(not(windows))]
        stop::HandlerOutcome::Installed => tracing::info!(
            "SIGTERM/SIGINT will stop this daemon gracefully — the teardown runs, so \
             `cancel_orders_on_shutdown` is honoured on a `systemctl stop` as well as on an \
             interactive one"
        ),
        // Windows: console control events, which reach only a daemon that HAS a console. A detached
        // background run is stopped through the stop file armed in `main` instead — this line says
        // which of the two you have, because the answer decides how an operator stops the box.
        #[cfg(windows)]
        stop::HandlerOutcome::Installed => tracing::info!(
            "Ctrl-C / Ctrl-Break / console close will stop this daemon gracefully — the teardown \
             runs, so `cancel_orders_on_shutdown` is honoured. A DETACHED run has no console to \
             deliver those: it stops through the stop file (docs/ops/tradehub-windows.md)"
        ),
        // Neither POSIX signals nor a Windows console. The truth about the platform, not a
        // degradation — said out loud so nobody believes a service-manager stop is graceful.
        stop::HandlerOutcome::Unsupported => tracing::info!(
            "no signal or console stop on this platform — stop with the stdio `shutdown` word"
        ),
        // The one case an operator MUST see: the daemon trades, but a stop is back to abandoning
        // the resting book at the venue and nothing else would say so.
        stop::HandlerOutcome::Failed(e) => tracing::error!(
            error = %e,
            "could NOT install the signal handler — a SIGTERM will run NO teardown, so resting \
             orders stay live at the venue; close the book yourself before stopping \
             (docs/ops/kill-switches.md section C)"
        ),
    }
}
