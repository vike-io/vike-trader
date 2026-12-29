//! The runtime assembly: `assemble_runtime`, its injected-preflight twin, and the preflight it enforces.

use std::collections::HashSet;

use crate::preflight::{PreflightCheckStatus, PreflightReport};

#[cfg(doc)]
use super::RuntimeMarket;
use super::accounts::{
    AccountExtras, armed_live_venues, leg_accounts,
    name_the_default_account_where_a_lane_twin_runs, placeholder_legs, refuse_unarmed_live_venues,
    restored_engine_steps, runnable_accounts, runnable_accounts_of, unstarted_mount_accounts,
};
use super::hot::HotAccounts;
use super::mounts::{declared_legs_for, in_engine_order};
use super::{RuntimeAssembly, RuntimeConfig, RuntimeError};

/// Build the live node: one engine per [`super::wired_markets`] row ([`RuntimeMarket`]s, derived
/// from `vike_model`'s `VENUE_WIRING` per docs/decisions/0098), mounted in TABLE order and held in
/// [`RuntimeMarket::engine_rank`] order, the `reconcile_clients` list, `spawn_core_multi`, and the
/// live-event forwarder (the "dead-man" relay lane; a spawn failure is
/// `RuntimeError::ForwarderSpawn`).
///
/// STARTUP PREFLIGHT: [`crate::startup::run_startup_preflight`] runs FIRST, before any venue is
/// mounted, so every caller gets the same "before the first live order" gate from one site. No
/// network with no credentials — **nor with a full store whose accounts are all `paper`** (why
/// `config.policy` is threaded in); with armed credentials, a bounded DNS round plus one clock read and
/// one signed balance read per armed venue.
///
/// # Accounts that do not run
///
/// An account runs at the tier its active row states or not at all (decision 0156), so a wired
/// market whose accounts all fail to run contributes NO engine — never a paper one. Each such
/// account is listed in [`RuntimeAssembly::not_running`] with its reason, handed to the core
/// (`vike_core::CoreConfig::not_running`, so an order addressed to it is refused by name), and a
/// strategy mount on one STARTS HALTED (decision 0305's ruling 3, whatever the block): it is bound to the
/// account's placeholder (`vike_core::not_running_placeholder`), hears `Halted` with `AccountNotRunning` and
/// the block, every order it sends is `Denied` before the mint, every other account runs, and it trades once
/// the account starts (`HotAccounts::start_account`: the core appends the account's engine, its journaled
/// book restored, and rebinds the mount). An account no row names is listed NOT RUNNING as `NoAccountRow`
/// and its mounts wait on its placeholder too, and so does an account a mount's declared leg names. A node
/// in which NO account runs starts with no engine when a strategy is mounted or some account waits for its
/// venue (`vike_core::spawn_core_without_accounts`: every mount halted on its placeholder, each account
/// joining as it starts; owner 2026-11-15, "1.a"), serving the GUI and the CLI meanwhile, and is refused
/// ([`RuntimeError::NoAccountRuns`]) when neither holds.
///
/// # Panics
///
/// DEBUG builds only: on two rows naming one venue (default account mounted twice) or sharing an
/// [`RuntimeMarket::engine_rank`].
pub fn assemble_runtime(config: RuntimeConfig) -> Result<RuntimeAssembly, RuntimeError> {
    assemble_preflighted(config, None)
}

/// [`assemble_runtime`] whose `arm` rebuilds the strategy mounts that depend on an account's commission
/// rate once every engine has resolved its own ([`super::EngineCommissions`]), before the core is spawned:
/// what the live node's mounts and the xEMM mount are built through
/// (`crate::build_live_multi_strategy_core_armed`, `crate::build_live_xemm_core`).
pub fn assemble_runtime_armed(
    config: RuntimeConfig,
    arm: super::MountCommissionRebuild<'_>,
) -> Result<RuntimeAssembly, RuntimeError> {
    assemble_preflighted(config, Some(arm))
}

/// The preflight [`assemble_runtime`] runs, then the assembly.
fn assemble_preflighted(
    config: RuntimeConfig,
    arm: Option<super::MountCommissionRebuild<'_>>,
) -> Result<RuntimeAssembly, RuntimeError> {
    // The disk leg watches the journal dir the caller ALREADY resolved into `CoreConfig` (the
    // `config.journal_dir` row) — re-resolving would be a competing authority. No journal ⇒ no
    // disk row.
    let dirs: Vec<(String, std::path::PathBuf)> = config
        .core_config
        .journal
        .as_ref()
        .map(|j| vec![("journal".to_string(), j.dir.clone())])
        .unwrap_or_default();
    // ⚠ THE ACCOUNT TABLE reaches the preflight here — the same `config.policy` every `make_engine`
    // gets. Without it the preflight went by credential PRESENCE and authenticated against
    // accounts held at `paper` (`crate::startup`'s module doc).
    // THE ARMING TABLE, read ONCE for the whole assembly: the preflight's venue lists, the lock
    // set, the account fan-out and every mount refusal read this one snapshot.
    let table = arming_table_of(&config)?;
    let report =
        crate::startup::run_startup_preflight(&config.backend, &table, &dirs, Some(&config.policy));
    assemble_after_preflight(config, &table, &report, arm)
}

/// [`assemble_runtime`] over an ALREADY-RUN preflight report, so "a preflight failure never stops a
/// mount" is testable with a hard-failing report and no network.
///
/// The report is **ENFORCED** per venue:
/// [`PreflightReport::venue_disposition`](crate::preflight::PreflightReport::venue_disposition)
/// is `Stopped` on a hard FAIL, and [`enforce_preflight`] withholds that venue's credentials and
/// stops its `demo`/`live` accounts (`ArmingBlock::PreflightFailed`).
///
/// ⚠ **Why enforcing is safe (it was advisory):** a transient timeout must not stop a live account.
/// `vike_model::CredentialGap` splits "answered and refused" (`Fail`, stops) from "never
/// heard back" (`Warn`, never stops), bounded by `crate::startup::CREDENTIAL_PROBE_TIMEOUT`; and
/// refused keys are the same fact as ABSENT keys, which already stop an account.
///
/// ⚠ A GLOBAL fail (`go() == false` — no disk, no internet) does NOT stop the mount: a refusing
/// daemon crash-loops under `Restart=on-failure`, a worse failure. Logged at `error`; it proceeds.
///
/// # Panics
///
/// As [`assemble_runtime`]'s `# Panics`.
pub fn assemble_runtime_with_preflight(
    config: RuntimeConfig,
    preflight: &PreflightReport,
) -> Result<RuntimeAssembly, RuntimeError> {
    let table = arming_table_of(&config)?;
    assemble_after_preflight(config, &table, preflight, None)
}

/// [`assemble_runtime_armed`] over an ALREADY-RUN preflight report (the twin of
/// [`assemble_runtime_with_preflight`]).
pub fn assemble_runtime_armed_with_preflight(
    config: RuntimeConfig,
    preflight: &PreflightReport,
    arm: super::MountCommissionRebuild<'_>,
) -> Result<RuntimeAssembly, RuntimeError> {
    let table = arming_table_of(&config)?;
    assemble_after_preflight(config, &table, preflight, Some(arm))
}

/// The one arming snapshot of an assembly ([`crate::VenueBackend::arming_table`]); a backend that
/// cannot answer refuses the assembly rather than guessing which account is armed.
fn arming_table_of(config: &RuntimeConfig) -> Result<crate::ArmingTable, RuntimeError> {
    config.backend.arming_table().map_err(RuntimeError::Backend)
}

/// The body both entry points share once they hold the table and a preflight report: log it,
/// ENFORCE it onto the policy, assemble.
fn assemble_after_preflight(
    mut config: RuntimeConfig,
    table: &crate::ArmingTable,
    preflight: &PreflightReport,
    arm: Option<super::MountCommissionRebuild<'_>>,
) -> Result<RuntimeAssembly, RuntimeError> {
    log_preflight(preflight);
    enforce_preflight(preflight, &mut config.policy);
    assemble_runtime_inner(config, table, arm)
}

/// Apply the report's per-venue dispositions: one `withhold_venue_credentials` per stopped venue on
/// the account directory the arms will read, and the venue in `AdapterPolicy::preflight_failed`, so its
/// `demo`/`live` accounts do NOT RUN in the boot assembly with that reason (decision 0156 — never a paper
/// engine in their place; the running node's next start of one asks again, `HotAccounts::preflight_stops`).
/// Every stop logs at `error` with the count: a silent stop is the failure this lane exists to surface.
///
/// ⚠ ALREADY-absent credentials log `withheld == 0`: the preflight changed none and must not claim to.
fn enforce_preflight(report: &PreflightReport, policy: &mut crate::AdapterPolicy) {
    for venue in report.degraded_venues() {
        let (kept, withheld) = crate::startup::withhold_venue_credentials(&policy.accounts, &venue);
        policy.accounts = kept;
        tracing::error!(
            "startup preflight STOPPED {venue}'s demo and live accounts at the boot \
             ({withheld} credential field(s) withheld) — a per-venue FAIL is confirmed evidence (the \
             venue answered and refused, or its clock is measurably out of band), and refused \
             keys are the same fact as absent ones; fix the cause in that venue's row above (a \
             corrected key, a changed account row) and the account's next start runs the preflight \
             again with no restart, or `vike-trader config set flags.preflight_skip true` to mount \
             without any preflight at all"
        );
        policy.preflight_failed.insert(venue);
    }
}

/// Log the report: one line per check (PASS `info`, WARN `warn`, FAIL `error`), plus a summary for a
/// global no-go or a degraded venue. Returns nothing the mount branches on.
///
/// ⚠ [`PreflightCheckStatus::NotApplicable`] logs at `info`, NOT `warn`: it is a DECLARED property ("no
/// server clock, because …"); as a warning on every healthy mount it taught operators to skim past
/// the clock rows.
pub(super) fn log_preflight(report: &PreflightReport) {
    if report.skipped {
        tracing::warn!(
            "startup preflight SKIPPED by the flags.preflight_skip row — no clock, credential or \
             network check ran before this mount"
        );
        return;
    }
    for (check, line) in report.checks.iter().zip(report.lines()) {
        match check.status {
            PreflightCheckStatus::NotApplicable | PreflightCheckStatus::Pass => {
                tracing::info!("preflight: {line}")
            }
            PreflightCheckStatus::Warn => tracing::warn!("preflight: {line}"),
            PreflightCheckStatus::Fail => tracing::error!("preflight: {line}"),
        }
    }
    if !report.go() {
        tracing::error!(
            "startup preflight is a NO-GO (a process-wide check hard-failed) — mounting anyway, \
             but expect venue connections to fail"
        );
    }
    let degraded = report.degraded_venues();
    if !degraded.is_empty() {
        tracing::error!(
            "startup preflight FAILED for {degraded:?} — those venues' demo and live accounts do \
             NOT RUN until a start of theirs passes it (see the per-venue line each one logs next). \
             A FAIL is confirmed evidence: a probe that merely did not answer, or got no verdict on \
             the keys (a 5xx, a rate limit), WARNs and changes nothing"
        );
    }
}

/// The assembly: ONE body shared by [`assemble_runtime_with_preflight`] and [`assemble_runtime`].
fn assemble_runtime_inner(
    mut config: RuntimeConfig,
    table: &crate::ArmingTable,
    arm: Option<super::MountCommissionRebuild<'_>>,
) -> Result<RuntimeAssembly, RuntimeError> {
    // Live clients push fills/cancels/rejects here before the core (and its `EventSender`) exists;
    // the forwarder relays into core ingest after `spawn_core_multi`. In pure PAPER mode nothing
    // holds `live_events`, so the lane closes at the `drop` below and the forwarder exits.
    // The lane names the core's ONE order table, chosen here before any lease opens (decision 0317): a lease's
    // reader parses its events' order ids into it, and the core is spawned over it (`CoreConfig::order_sessions`;
    // a boot restore chose it already, the journal was read under it).
    let order_sessions =
        std::sync::Arc::clone(config.core_config.order_sessions.get_or_insert_with(|| {
            Box::new(std::sync::Arc::new(vike_order_sessions::OrderSessions::default()))
        }));
    let (mut live_events, live_rx) = vike_execution::event_channel(4096);
    live_events.sessions = Some(order_sessions);
    // ⚠ The forwarder runs from HERE, not from after the core is spawned: a lease that resumes from the
    // journal's cursor is replayed up to a ring of events the moment it opens, while the boot thread is
    // still assembling and waiting on the reply frames that same lease reader completes. Nothing drained
    // the 4096-slot lane before the core existed, so the reader blocked inside its delivery, the boot
    // thread's `AdapterStart` / `WireIds` replies sat unread behind it, the daemon's write timeout killed
    // the lease and the late-arm restart resumed from the same cursor: a restart loop. Until the core is
    // handed over ([`run_live_forwarder`]) the thread keeps the lane drained into a bounded backlog.
    let (core_door, core_door_rx) =
        std::sync::mpsc::channel::<(vike_execution::EventSender, vike_execution::TickSender)>();
    let forwarder_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let stop = forwarder_stop.clone();
        std::thread::Builder::new()
            .name("live-event-forward".into())
            .spawn(move || run_live_forwarder(live_rx, &core_door_rx, &stop))
            .map_err(RuntimeError::ForwarderSpawn)?;
    }
    let mut live_venues: HashSet<vike_model::accounts::account_keys::AccountRef> = HashSet::new();

    // The accounts the mounts trade, and the ones their declared legs name: each runs, or its mounts start
    // halted on its placeholder after the build ([`unstarted_mount_accounts`], decision 0305's ruling 3).
    let mounts = runnable_accounts(&config.core_config);
    let legs = leg_accounts(&config.core_config);

    // The PRE-MOUNT armed set: the [`armed_live_venues`] answer the root claimed its
    // `vike_boot::live_lock` sentinels from, recomputed from the arms' own inputs and compared at the
    // tail ([`refuse_unarmed_live_venues`]: the lock's only guarantee the probe missed no arm).
    let markets = table.wired_markets();
    let armed = armed_live_venues(table, &config.policy);

    // SECOND-AND-LATER accounts; empty (assembly byte-identical) with one account per venue.
    let mut account_extras = AccountExtras::default();

    // The reconcile-trigger channel is built HERE, before any exec client: each live venue's resync
    // supervisor spawns synchronously inside `make_engine`, long before the caller's `spawn_reconcile`.
    // A `Sender` clone goes to every mounted venue, and the mount contract passes it on only to a
    // venue whose connection row nudges reconcile (`crates/vike-gatewayhub/src/trade/adapters/contract.rs`'s
    // `contract_parts`); the pair is RETURNED in
    // `RuntimeAssembly.reconcile_trigger` and `spawn_reconcile` ADOPTS it (`vike_tradehub_core::spawn_reconcile`'s doc), so every
    // trigger reaches the one driver thread. Gated on `config.reconcile_enabled` (the caller's reconcile-gate
    // verdict); off => `None` everywhere, no channel built.
    //
    // ⚠ The trigger is NOT the global on/off, so every mount's `AdapterEnv::reconcile_enabled` ALSO
    // carries `config.reconcile_enabled`: a bridge that takes no trigger gets `None` EVEN WITH
    // RECONCILIATION ON (periodic only). Inferring the gate from `reconcile_trigger.is_some()` would
    // silently stop reconciling them (`AdapterEnv::reconcile_enabled`'s doc).
    // wake signal: one route key per account reconnect resync (backoff-limited); the driver drains the
    // whole queue per wake (`spawn_reconcile`), so a burst is one pass over the legs it names.
    let reconcile_trigger: Option<(
        std::sync::mpsc::Sender<String>,
        std::sync::mpsc::Receiver<String>,
    )> = config.reconcile_enabled.then(std::sync::mpsc::channel);
    let reconcile_trigger_tx = reconcile_trigger.as_ref().map(|(tx, _)| tx.clone());

    // Mount in TABLE order (the order `armed_live_venues` claimed locks in). Per-venue facts live on
    // `vike_model`'s `VENUE_WIRING` rows [`wired_markets`] reads: this crate names no venue.
    //
    // Debug-only: no venue or rank twice (`vike-model`'s table tests refuse both for the shipped
    // table; `in_engine_order` stays total either way). Held by
    // `crates/vike-venues/src/venue_wiring_tests.rs`'s `the_wiring_table_is_roster_complete`
    // and `the_core_holds_the_default_engines_in_rank_order`.
    debug_assert!(
        markets.iter().enumerate().all(|(i, a)| {
            markets[..i].iter().all(|b| b.venue != a.venue && b.engine_rank != a.engine_rank)
        }),
        "the mounted markets name a venue or an engine_rank twice: {:?}",
        markets
    );
    let mut mounted = Vec::with_capacity(markets.len());
    for m in &markets {
        let trigger = reconcile_trigger_tx.clone();
        // `None`: this venue's DEFAULT account does not run (decision 0156) — no engine at its
        // rank, and never a paper one in its place.
        if let Some(engine_and_reconcile) = runnable_accounts_of(
            m.venue.word(),
            &config,
            table,
            &live_events,
            &mut live_venues,
            trigger,
            &mut account_extras,
        )? {
            mounted.push((*m, engine_and_reconcile));
        }
    }
    // Reconcile handles, one per credentialed venue with a `ReconcileClient` (built in its bridge mount,
    // docs/decisions/0096), in ENGINE order; `None` (a `paper` account) dropped. The caller's
    // `reconcile_driver` consumes them after `feeds` exists (gated on `config.reconcile_enabled`).
    // ⚠ **Every leg built from `mounted` is that venue's DEFAULT account** (route key = venue id),
    // so `sole_account_of` gives `route_key: None` and the stamped payload is byte-identical to the
    // pre-accounts one. Extra accounts are appended at the end, carrying BOTH facts.
    //
    // ⚠ One string cannot be both the health-probe key and the routing key (keying extras by route
    // key alone WAS a bug): a leg carries both, `vike_tradehub_core::ReconcileLeg`'s doc argues both directions.
    let mut engines = Vec::new();
    let mut reconcile_clients: Vec<crate::ReconcileLeg> = Vec::new();
    // ...held in ENGINE order (the defaults that run), then the SECOND-AND-LATER accounts' engines
    // and handles (no-ops with one account per venue). The first is the primary.
    for (m, (engine, recon)) in in_engine_order(mounted) {
        // A `paper` account starts on the ONE paper balance, whatever the mounts state (the owner, 2026-11-16).
        engines.push((crate::engine_seed(&engine, config.seed_cash), engine));
        if let Some(r) = recon {
            reconcile_clients.push(crate::ReconcileLeg::sole_account_of(m.venue, r));
        }
    }
    engines.extend(account_extras.engines);
    reconcile_clients.extend(account_extras.reconcile);
    let mut not_running = account_extras.not_running;
    // ⚠ AFTER THE BUILD: an account a mount or a leg trades that has no engine gets a placeholder its mounts
    // start halted on, below (decision 0305's ruling 3), and one no row names is listed NOT RUNNING as
    // `NoAccountRow`; a strategy never falls through to its venue's DEFAULT account.
    let unstarted = {
        // the ACCOUNTS' engines (a placeholder is not built yet here)
        let keys: Vec<vike_model::accounts::account_keys::AccountRef> =
            engines.iter().map(|(_, e)| e.route_key).collect();
        let routes: Vec<_> = mounts.iter().chain(&legs).cloned().collect();
        unstarted_mount_accounts(&routes, &keys, &mut not_running)
    };
    // THE PRIMARY: the first engine in that order. A node in which NO account runs, no strategy is mounted and
    // none waits for its venue is refused, naming every account and why: only an operator can make one run. One
    // whose mounts wait on their accounts (decision 0305's ruling 3), or whose account waits for its venue (an IB
    // Gateway that is down; owner 2026-11-15, "1.a"), starts with no engine, below, and serves the GUI and the
    // CLI meanwhile.
    if engines.is_empty()
        && unstarted.is_empty()
        && !not_running.iter().any(|nr| nr.block.venue_not_connected())
    {
        return Err(RuntimeError::NoAccountRuns { not_running });
    }
    // What a LATER hot start needs to know about the engines this core is spawned with (decision 0169):
    // which venues hold an engine, and under which route keys.
    let engine_keys: Vec<(String, vike_model::accounts::account_keys::AccountRef)> =
        engines.iter().map(|(_, e)| (e.venue.word().to_string(), e.route_key)).collect();
    // ...and which `paper` ones declared their mount quoted in another currency (decision 0243 item 5), for the
    // root's lease registry to keep rated (`HotAccounts::with_foreign_mount_notice`).
    let boot_foreign_mounts: Vec<super::hot::ForeignMount> =
        engines.iter().filter_map(|(_, e)| super::hot::paper_foreign_mount(e)).collect();
    // EVERY market of the wiring table, not only the ones this core holds an engine for (slice S3): a
    // venue the node mounted nothing for gets its first account's engine appended later, on the symbol that
    // account's row states. The static table, not this build's `markets`: whether the venue's adapter exists
    // is the FRESH arming table's word at the start, not the boot's.
    let wired: Vec<(String, Vec<String>)> = super::wired_markets()
        .iter()
        .map(|m| {
            let default_symbol = vike_config::account_arming::account_symbol(
                Some(&config.policy.accounts),
                m.venue.word(),
                &vike_model::accounts::account_keys::AccountLabel::Default,
            );
            (
                m.venue.to_string(),
                declared_legs_for(&config.core_config, m.venue.word(), default_symbol),
            )
        })
        .collect();
    // The venues whose startup preflight ran: every venue with an account armed at a venue-client tier. A
    // hot start on any other venue runs the preflight for that venue first (`HotAccounts::start_account`).
    // Per (venue, TIER): the preflight reads that tier's credentials and clock, so a venue that booted at
    // `demo` has not had its `live` side looked at. The same rows `armed_live_venues` reads.
    let preflighted: HashSet<(String, vike_model::AccountTier)> = markets
        .iter()
        .flat_map(|m| crate::venue_account_arming(table, m.venue.word(), Some(&config.policy)))
        .filter_map(|row| {
            row.effective
                .filter(|t| *t != vike_model::AccountTier::Paper)
                .map(|t| (row.venue.to_string(), t))
        })
        .collect();
    // ⚠ …then EVERY account of a venue with several ENGINES NAMES ITSELF: `sole_account_of`'s
    // `route_key: None` is correct only for a one-engine venue. This keeps `None` unambiguous, so
    // `CoreThread::reconcile_reports` can REFUSE a `None` it cannot attribute (Class E).
    //
    // ⚠ **Hand in the ENGINES, not the legs (the 2026-09-14 correction).** The refusal counts
    // ENGINES (`CoreThread::engines_of_venue`), and [`runnable_accounts_of`] pushes
    // `AccountExtras::engines` always but `AccountExtras::recon` only on `Some`: a second armed
    // account whose recon client was `None` (failed ctrader/ibkr connect, ig/oanda/deribit handshake)
    // gave two engines and ONE leg, nothing was stamped, and the fold refused the surviving default
    // account's pass every interval for the process's life. Only here are both halves in hand.
    // No-op without an `[accounts]` table (`ReconcileLeg::name_accounts_of_shared_venues` argues it).
    //
    // ⚠ Spelled from `engines` in `spawn_core_multi`'s order: that IS the core's engine set, the one
    // `assemble_core` computes `RARE_MULTI_ACCOUNT` (vike-core's `CoreThread::rare`) from. Borrow ends first.
    let engine_venues: Vec<&str> = engines.iter().map(|(_, e)| e.venue.word()).collect();
    crate::ReconcileLeg::name_accounts_of_shared_venues(&mut reconcile_clients, &engine_venues);
    // Drop our sender: the forwarder's `recv` ends when the last live client is torn down.
    drop(live_events);

    // THE ACCOUNTS THAT DO NOT RUN reach the core with their reasons: an order addressed to one is
    // refused by name (`vike_model::accounts::account_ambiguity`'s `unheld_account_refusal`), never routed to
    // another book and never filled by a simulator nobody chose (decision 0156).
    let mut core_config = config.core_config;
    // THE MOUNTS' COMMISSION RATES: every engine has resolved its schedule (the account's reported rate,
    // else the static lane), so a mount whose bar is that rate is rebuilt from its own engine's now,
    // before the core is spawned. No I/O: the rate was read with the engine, and this order is the
    // only thing an armed assembly adds.
    if let Some(arm) = arm {
        arm(
            &super::EngineCommissions::of_engines(engines.iter().map(|(_, e)| e)),
            &mut core_config,
        );
    }
    core_config.not_running = not_running.iter().map(crate::ArmingNotRunning::view).collect();
    name_the_default_account_where_a_lane_twin_runs(
        &mut core_config,
        &engine_keys,
        &config.policy.accounts,
    );
    // The placeholders of the accounts that did not start, which their mounts are bound to (`vike_core::not_running_placeholder`):
    // after every engine, with no capital, trading what the account's engine will trade (`placeholder_legs`). The
    // core is never sent an order for one, so a no-op client serves.
    let placeholder_client = || -> Box<dyn vike_execution::ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send> {
        Box::new(vike_core::replay::ExecutionClientJournalReplay::<vike_order_sessions::OrderSessions>::default())
    };
    let placeholders: Vec<_> = unstarted
        .iter()
        .map(|(key, m)| {
            let mut placeholder =
                vike_core::not_running_placeholder(placeholder_client(), *key, &m.symbol);
            placeholder.set_extra_symbols(placeholder_legs(
                &core_config,
                &config.policy.accounts,
                &mounts,
                m,
            ));
            placeholder
        })
        .collect();
    // A journaled engine whose label was the constructor's guess is restored under the currency its engine was just
    // told, and a journaled position on a spot mount comes back `Cash` (`restored_engine_steps`): the core runs these
    // steps wherever it restores a book, at the assembly and at an account's late join, one path.
    core_config.restored_engine_steps = Some(Box::new(
        restored_engine_steps::<
            Box<
                dyn vike_execution::ExecutionClient<Sessions = vike_order_sessions::OrderSessions>
                    + Send,
            >,
        >
            as fn(
                &mut [vike_execution::EngineSnapshot],
                &[&vike_execution::Engine<
                    Box<
                        dyn vike_execution::ExecutionClient<
                                Sessions = vike_order_sessions::OrderSessions,
                            > + Send,
                    >,
                >],
            ),
    ));
    // THE FIRST PASS every leg handed to the driver owes (none with reconciliation off), in the core's config so its
    // assembly folds it before the core's first boundary (`crate::core_status`'s fact 2).
    core_config.first_pass_owed = if config.reconcile_enabled {
        reconcile_clients.iter().map(crate::ReconcileLeg::leg_key).collect()
    } else {
        Vec::new()
    };
    let mut engines = engines.into_iter();
    let core = match engines.next() {
        Some((seed, primary)) => {
            // The primary's seed rides the config (`spawn_core_multi`): its own, as every extra engine's.
            core_config.seed_cash = seed;
            let extras = engines.chain(placeholders.into_iter().map(|p| (0.0, p))).collect();
            vike_core::spawn_core_multi(primary, extras, core_config)
        }
        // NO account runs and one waits for its venue: the node starts with no engine, every mount halted on its
        // account's placeholder, and each account joins when its venue connects (`HotAccounts::start_account`).
        None => {
            tracing::warn!(
                "ARMING: NO account runs yet: the node starts with none, every strategy mount halted, and \
                 each account joins the running core when its venue connects ({} not running, each named \
                 with its reason)",
                not_running.len()
            );
            vike_core::spawn_core_without_accounts(placeholder_client(), placeholders, core_config)
        }
    };
    // Forwarder: lane → core ingest; detached, exits when the lane closes. The core is handed over
    // now (a closed door is a forwarder that has already ended: nothing to relay).
    //
    // TEARDOWN SAFETY: `core.shutdown_and_join()` stops draining ingest, THEN joins the exec threads
    // → the live pumps, which `blocking_send` into `live_rx`. A forwarder still sending into the
    // undrained ingest lets `live_rx` fill, a pump blocks, and its join hangs forever (0xC…409 on
    // exit). So the caller raises `forwarder_stop` BEFORE core shutdown (while ingest still drains):
    // the forwarder then DRAINS-and-drops, every pump's send returns. Late fills at exit are dropped.
    // THE CORE'S TRADING STATUS at the start (decision 0305, `crate::core_status`'s one place), on the core's own lane
    // before the door below relays any venue event and before the caller wires a feed: the accounts that RUN with
    // their orders held and the HALT sentinel the backend arms its clients with (the first passes owed rode the config).
    let held: Vec<vike_model::accounts::account_keys::AccountRef> = markets
        .iter()
        .flat_map(|m| crate::venue_account_arming(table, m.venue.word(), Some(&config.policy)))
        .filter(|row| row.block == vike_model::ArmingBlock::OrdersHeld)
        .map(|row| row.route_key())
        .filter(|key| engine_keys.iter().any(|(_, running)| running == key))
        .collect();
    crate::core_status::start_core_status(&core, config.backend.halt_path(), &held);
    let _ = core_door.send((core.event_sender(), core.tick_sender()));
    if !live_venues.is_empty() {
        tracing::warn!(
            "LIVE execution active (credential-gated demo) for: {live_venues:?} — real orders \
             will be placed on those venues' demo accounts"
        );
    }
    // THE LOCK BACKSTOP: a venue armed outside the locked set refuses the node. Runs on EVERY build
    // (a no-op on paper).
    refuse_unarmed_live_venues(&armed, &live_venues)?;

    let hot = HotAccounts {
        core_events: core.event_sender(),
        core_ticks: core.tick_sender(),
        forwarder_stop: forwarder_stop.clone(),
        seed_cash: config.seed_cash,
        reconcile_enabled: config.reconcile_enabled,
        reconcile_refused: false,
        reconcile_trigger: reconcile_trigger_tx,
        properties_rec: config.properties_rec.clone(),
        risk_profile: config.risk_profile.clone(),
        // The boot preflight's STOP is the boot assembly's alone: a stopped venue is not in `preflighted`, so the next
        // start of its account in the running node (a changed row, a corrected key) preflights it again, and a fixed
        // cause starts it with no restart (`HotAccounts::preflight_stops`).
        policy: {
            let mut policy = config.policy.clone();
            policy.preflight_failed.clear();
            policy
        },
        mounts,
        wired,
        engines: engine_keys,
        stopped: HashSet::new(),
        preflighted,
        reconcile_hot: None,
        hot_driver: None,
        first_balance_notice: None,
        foreign_mount_notice: None,
        boot_foreign_mounts,
        // The boot said each of these at `ARMING:` already.
        said_not_running: not_running.iter().map(|nr| (nr.account_key(), nr.block)).collect(),
    };

    Ok(RuntimeAssembly {
        handle: core,
        reconcile_clients,
        reconcile_trigger,
        live_venues,
        forwarder_stop,
        not_running,
        hot,
    })
}

/// The most events the forwarder keeps for a core that does not exist yet. Sized to the gatewayhub's
/// per-account replay ring (`GATEWAY_TRADE_RING_EVENTS`, 20 000) times a dozen accounts: a resume cannot
/// replay more than a ring per lease.
///
/// **Memory at the cap** (`tests` pin the arithmetic against the real sizes): each held event is an
/// `Ingest` inline in the `VecDeque` (`size_of::<Ingest>()`, 160 bytes by `vike_execution`'s size guard) plus,
/// for a gateway event, a `Box<GatewayEvent>` (a 152-byte `Event`, its 16-byte typed account key and a 24-byte cursor:
/// 192 bytes; since N5″-5 the event names its order by its 16-byte key, in the core's table): 250 000 x 352 bytes is
/// 88 MB, before the event's strings and the queue's last doubling. It is freed when the backlog has been relayed (the
/// queue is consumed by value).
///
/// **Beyond the cap the forwarder SHEDS, it does not stall** (W13c): it keeps draining the lane and drops
/// the venue events (`Ingest::Event`, `Ingest::GatewayEvent`) it has no room for, loudly, and an account that
/// lost one relays everything after it WITHOUT its ring cursor (a plain event), so the journal's resume
/// cursor for that account stays where the last kept event left it: a restart resumes from before the gap
/// (or is told the ring is gone and reconciles), and the startup reconcile pass that follows this boot
/// reads what the venue holds now. Stalling instead (the lane's producers blocking) parks the lease
/// reader, which is also the thread that completes the boot thread's `AdapterStart` / `WireIds` replies:
/// the boot thread times out, the lease is detached, and the late-arm restart resumes from the same
/// cursor, a restart loop. A link's own status (`ExecLink`, `StreamStatus`) is tiny and always kept.
pub(super) const PRECORE_BACKLOG_CAP: usize = 250_000;
/// How often the forwarder looks for the core while it has none (a std channel cannot be waited on
/// together with the lane; the wait is a boot, not a steady state).
const PRECORE_POLL: std::time::Duration = std::time::Duration::from_millis(2);

/// The body of the `live-event-forward` thread: drain the live exec lane from the moment it exists,
/// hold what arrives until `core_door` delivers the core's senders, then relay the backlog IN ORDER,
/// exactly once, and everything after it as it comes.
///
/// A door closed with no core (the assembly failed) ends the thread; so does a core that is gone.
/// `stop` is the caller's teardown flag: raised, the thread keeps draining and stops forwarding.
pub(super) fn run_live_forwarder(
    live_rx: tokio::sync::mpsc::Receiver<vike_execution::Ingest>,
    core_door: &std::sync::mpsc::Receiver<(
        vike_execution::EventSender,
        vike_execution::TickSender,
    )>,
    stop: &std::sync::atomic::AtomicBool,
) {
    relay_with_cap(live_rx, core_door, stop, PRECORE_BACKLOG_CAP);
}

/// [`run_live_forwarder`] with the backlog bound injected, so the cap behaviour is testable without
/// holding a quarter of a million events.
pub(super) fn relay_with_cap(
    mut live_rx: tokio::sync::mpsc::Receiver<vike_execution::Ingest>,
    core_door: &std::sync::mpsc::Receiver<(
        vike_execution::EventSender,
        vike_execution::TickSender,
    )>,
    stop: &std::sync::atomic::AtomicBool,
    cap: usize,
) {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::TryRecvError;
    use tokio::sync::mpsc::error::TryRecvError as LaneEmpty;
    use vike_execution::Ingest;

    let mut backlog = std::collections::VecDeque::new();
    // The accounts (ring route keys) that lost a venue event to the cap, and how many events were shed.
    let mut gapped: std::collections::BTreeSet<vike_model::accounts::account_keys::AccountRef> =
        std::collections::BTreeSet::new();
    let mut shed: u64 = 0;
    let mut lane_closed = false;
    let (core_events, core_ticks) = loop {
        match core_door.try_recv() {
            Ok(core) => break core,
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {}
        }
        if lane_closed {
            std::thread::sleep(PRECORE_POLL);
            continue;
        }
        match live_rx.try_recv() {
            Ok(ing) => {
                let is_venue_event = matches!(ing, Ingest::Event(_) | Ingest::GatewayEvent(_));
                if backlog.len() >= cap && is_venue_event {
                    if shed == 0 {
                        tracing::error!(
                            cap,
                            "the live exec lane has more pre-core events than the boot backlog holds: \
                             events beyond it are DROPPED (the lane stays drained so the lease reader \
                             can still answer the boot thread), their accounts relay without a resume \
                             cursor, and the startup reconcile pass reads what the venue holds"
                        );
                    }
                    shed += 1;
                    if let Ingest::GatewayEvent(g) = &ing {
                        gapped.insert(g.route_key);
                    }
                } else {
                    backlog.push_back(ing);
                }
            }
            Err(LaneEmpty::Empty) => std::thread::sleep(PRECORE_POLL),
            Err(LaneEmpty::Disconnected) => lane_closed = true,
        }
    };
    if shed > 0 {
        tracing::error!(
            shed,
            accounts = ?gapped,
            "venue events that arrived before the core were DROPPED (backlog full): those accounts \
             relay without a resume cursor from here on, and the startup reconcile pass is what \
             recovers the state they carried"
        );
    }
    if !backlog.is_empty() {
        tracing::info!(events = backlog.len(), "relaying the events that arrived before the core");
    }
    for ing in backlog {
        if stop.load(Ordering::Relaxed) {
            continue; // teardown: the backlog is dropped like any late event
        }
        if forward_ingest(ing, &core_events, &core_ticks).is_err() {
            return; // core gone — stop relaying
        }
    }
    while let Some(ing) = live_rx.blocking_recv() {
        if stop.load(Ordering::Relaxed) {
            continue; // teardown: keep draining, stop forwarding
        }
        let relayed = match ing {
            // An account that lost an event to the cap: its later events carry no cursor, so the journal's
            // resume cursor for it never jumps over the gap.
            Ingest::GatewayEvent(g) if gapped.contains(&g.route_key) => {
                core_events.blocking_send(g.event)
            }
            other => forward_ingest(other, &core_events, &core_ticks),
        };
        if relayed.is_err() {
            break; // core gone — stop relaying
        }
    }
}

/// What the `live-event-forward` thread does with ONE message off the live exec lane: the venue
/// events (and the link's own status) go to the core on the lane they belong on; nothing else
/// ever arrives here, and what does is dropped, as before.
///
/// **EXHAUSTIVE on purpose, with no `_` arm.** The thread used to read `if let Ingest::Event(e)`
/// and drop every other variant without a sound, which is exactly how a journal cursor riding an
/// [`vike_execution::Ingest::GatewayEvent`] (journal v18) would have died here: the remote execution
/// client's reader sends its events with their cursors, and the core never sees the cursor if this
/// relay unwraps only `Event`. A variant added to `Ingest` is a compile error on this match until
/// somebody decides where it goes.
pub(super) fn forward_ingest(
    ing: vike_execution::Ingest,
    core_events: &vike_execution::EventSender,
    core_ticks: &vike_execution::TickSender,
) -> Result<(), vike_execution::CoreGone> {
    use vike_execution::Ingest;
    match ing {
        Ingest::Event(e) => core_events.blocking_send(e),
        // The cursor travels WITH the event, to the core's event lane: that is the one door that
        // journals the pair as one record.
        Ingest::GatewayEvent(g) => core_events.blocking_send_gateway(*g),
        // A link's own disclosure ("the trade link is down") reaches the strategies and the link
        // dead-man on the lane every status uses.
        Ingest::StreamStatus(s) => core_ticks.stream_status(*s),
        // The account's trade link went down or came back: the stuck-order watchdog defers while it
        // is down. It rides the event lane (the account-scoped door), and the payload names its
        // account itself.
        Ingest::TradeLink(u) => core_events.execution_link(*u),
        // A trading-status fact a venue lane carries (the tradehub's path watch says its venue path on the
        // account's own lane, so it folds after the engine exists): the same event lane, unchanged.
        Ingest::TradingStatusFact(fact) => core_events.trading_status_fact(fact),
        // An execution lane carries events and link status. These are other lanes' traffic (the
        // market data, the control plane, the core's own waker) and have never been relayed here.
        Ingest::Command(_)
        | Ingest::Market
        | Ingest::BarSeed(_)
        | Ingest::BarClose(_)
        | Ingest::BarFill(_)
        | Ingest::CountBarClose { .. }
        | Ingest::CountBarSeed { .. }
        | Ingest::Quote(_)
        | Ingest::Trade(_)
        | Ingest::Book(_)
        | Ingest::Watchdog
        | Ingest::Flow(_)
        | Ingest::DataDelay(_)
        // A funding rate is market data: it reaches the core through the price path (the datahub
        // client's sink), never an execution lane.
        | Ingest::FundingRate(_)
        // A change to the core's engine set is sent by the account watcher straight to the core's own
        // lane (`HotAccounts`), never through a venue lane.
        | Ingest::Accounts(_)
        // A sandboxed strategy's reply is sent by its supervisor straight to the core's own lane.
        | Ingest::MountReply(_)
        // A perpetual's perp-metrics rows are sent by the input refresher straight to the core's own lane.
        | Ingest::PerpMetricSeed(_) => Ok(()),
    }
}
