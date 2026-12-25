//! `backtesthub --addr`: become the backtesthub (settings, hub keys, the bind decision, serve).

use std::process::ExitCode;

use vike_config::config::{DEFAULT_BACKTEST_BAR_CACHE_MIB, DEFAULT_BACKTEST_TICK_CACHE_MIB};
use vike_datahub_client::route::history_route;
use vike_model::run_request::flag_vocab::store_flag_removed;

use super::args::{AddressFlag, RunArgs};

/// The `--addr` value LADDER, mirroring `datahub`'s exactly: an explicit flag value, then the
/// `config.backtest_addr` row, then `vike_config::DEFAULT_BACKTEST_ADDRESS`.
///
/// No variable is a rung (decision 0111): `configured` is the row the one loader resolved, which
/// keeps this workspace's "one loader decides precedence" property intact and stops a second,
/// subtly different ladder existing inside a binary. Pure, so the ladder is unit-testable without
/// a settings directory and without an environment.
fn resolve_serve_address(flag: &AddressFlag, configured: Option<&str>) -> String {
    match flag {
        AddressFlag::Explicit(v) => v.clone(),
        _ => configured
            .map(str::to_string)
            .unwrap_or_else(|| vike_config::DEFAULT_BACKTEST_ADDRESS.to_string()),
    }
}

/// **The ONE boot of this process**, for every arm (`super::run` calls it before the log
/// subscriber): the settings directory, the settings, the credential store and the log home,
/// through `vike_boot::boot`, so `crates/vike-boot/tests/one_owner.rs` sees a declared root.
///
/// ⚠ **Owner ruling, 2026-09-23: the datahub address comes from the settings DATABASE** — *"it had
/// to get address from sqlite, no files; all settings have to live in sqlite"* — which the boot's
/// one loader reads (`docs/decisions/0054-settings-move-into-one-database.md`).
///
/// ⚠ **A settings directory is OPTIONAL** (a checkout run from anywhere has none) **but a
/// MALFORMED store is FATAL**, on the run path as on the socket: a run that silently used default
/// settings would publish a result nobody could reproduce. A retired variable refuses too (decision
/// 0111's verdict 1). The caller picks the exit code: the `--addr` daemon parks on
/// `vike_utility::cli::OPERATOR_NEEDED_EXIT` (a restart meets it again), a one-shot arm answers 2.
pub(super) fn boot_root(
    vars: &std::collections::HashMap<String, String>,
    cwd: Option<&std::path::Path>,
    fence: vike_boot::Fence,
) -> Result<vike_boot::Booted, String> {
    vike_boot::boot(&vike_boot::BootSpec {
        fence,
        env: vars,
        cwd,
        identity: vike_boot::Identity {
            name: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
        },
        removed_env: vike_boot::RemovedEnv::Refuse,
        settings: vike_boot::SettingsLoad::Load,
        credentials: vike_boot::Credentials::DeferredNoVenueKeys(
            "reads its access list and its own device key through Booted::store; no venue key",
        ),
        log_home: vike_boot::LogHome::UnderSettings,
        disclosure: vike_boot::Disclosure::Skip(
            "a one-shot run's stdout is its report; the daemon states its route on its listening line",
        ),
    })
}

/// Become the backtesthub: resolve the address, load the hub keys, classify the bind, open the
/// store and serve the seven verbs forever.
///
/// The composition order is the data daemon's, deliberately (`vike_datahub::datahub_cli`'s `run`):
/// settings, then keys, then the BIND DECISION — before the store is opened and before a listener
/// exists — then the listener, then `serve_authed`. A refused configuration must cost nothing and
/// touch nothing.
///
/// ⚠ **A refusal EXITS** rather than degrading: serving is the only thing `--addr` was asked to do,
/// so "do not bind" and "do not run" are the same decision. It exits
/// `vike_utility::cli::OPERATOR_NEEDED_EXIT` (78), the refused configuration a restart meets again,
/// which `deploy/vike-backtesthub.service`'s `RestartPreventExitStatus=` and the server install's
/// supervisor park on — not `FAILURE`, which is restarted every 5 s, because nothing was tried and
/// failed. A bad flag keeps `USAGE_EXIT` (2).
///
/// `booted` is this process's one boot ([`boot_root`], before the log subscriber existed): its
/// settings, its settings directory and its credential store are the only ones this arm reads.
pub(super) fn run_serve(
    vars: &std::collections::HashMap<String, String>,
    booted: vike_boot::Booted,
    run: &RunArgs,
    flag: AddressFlag,
    // The binary's commit (`vike_runs::BuildStamp::git_sha`), which a saved bar run's event log records.
    build: Option<&str>,
    // The jobs' cgroups, claimed before the boot (`crate::backtest_cli`'s `run`, row 4.3b), or why there are none.
    job_cgroups: Option<Result<vike_sandbox::cgroup::JobCgroups, vike_sandbox::cgroup::Unclaimed>>,
) -> ExitCode {
    use std::net::{TcpListener, ToSocketAddrs};

    use vike_datahub_client::bind::{BindDecision, ServerAuth, bind_decision};

    let vike_boot::Booted { settings, settings_dir, store: credential_store, device_key, .. } =
        booted;
    // The builds sign with the same read (row 1.3): `keys.db` is closed to a fenced daemon from here on.
    if let Some(read) = &device_key {
        crate::strategy_sandbox::hold_device_key(read.as_ref().cloned().map_err(|e| e.to_string()));
    }
    // **`preferences.sweep_threads` reaches the sweep pool from HERE**: installing is process-wide
    // and once, so it belongs where a daemon is about to serve (the run path installs it in
    // `open_store.rs`).
    // `vike_backtest::search::paramscan::install_paramscan_threads` is the process-wide handle the pool reads at
    // construction; without this call the row would be inert on this daemon. Before the listener
    // binds, so the first served sweep already has it.
    vike_backtest::search::paramscan::install_paramscan_threads(settings.preferences.sweep_threads);
    let addr = resolve_serve_address(&flag, settings.config.backtest_addr.as_deref());

    // The served keys (decision 0288 item 8): NO shared pair is read any more — a person is admitted by the
    // access list over this root's settings directory alone, the list the data daemon admits by too
    // (`crate::backtesthub_server`'s `access_list`). ALWAYS keyed (below): an empty list, or no located store,
    // admits nobody.
    //
    // ⚠ A store that EXISTS and cannot be READ is NOT "no credentials". The first is a permissions
    // bug; the second is the ordinary unconfigured state. They must never look the same to an operator —
    // and on a NON-LOOPBACK bind the difference decides whether this process starts at all, so the store
    // is still PROBED (a read admitting no name) and the two refusals below say which case they are.
    //
    // The store is the boot's (a `VIKE_NO_LIVE_KEYS` word it cannot read refused the boot, exit 78,
    // before anything binds).
    let mut store_unreadable = false;
    match credential_store.hub_keys(|_| false) {
        Ok(resolved) => {
            if let Some(w) = &resolved.warning {
                eprintln!("backtesthub --addr: {w}");
            }
        }
        Err(e) => {
            eprintln!(
                "backtesthub --addr: credential store PRESENT but UNREADABLE ({e}) — the access list \
                     cannot be read. On a LOOPBACK bind this server admits nobody; on a NON-LOOPBACK \
                     one it will REFUSE TO START. Either way the cause is that store: fix its \
                     permissions and restart"
            );
            store_unreadable = true;
        }
    }
    // This server ALWAYS authenticates (decision 0288 item 8, the owner: never cut security), as the data daemon
    // whose list it shares: an EMPTY list admits nobody and says "no device registered"; with no located store there
    // is no list to register in, so nobody is admitted. A public bind is the bind guard's own question below.
    let access = match credential_store.location() {
        Some(at) => crate::backtesthub_server::access_list(at.settings_dir().to_path_buf()),
        None => vike_hub_protocol::access::AccessList::without_store(),
    };
    let keys =
        Some(vike_hub_protocol::auth::HubKeys::new(Vec::new(), Vec::new()).with_access(access));

    // Classify the bind BEFORE the store opens or the listener binds — the same guard, from the
    // same function, the data daemon runs (`vike_datahub_client::bind`). It matters at least as
    // much here: what a key-less non-loopback bind would expose on THIS daemon is a Rhai compiler
    // running source the client supplied.
    //
    // The opt-in is the data daemon's own row, `flags.datahub_allow_public_bind`, on purpose: it
    // consents to "this box's hub protocol may be reached off-box", which is one posture decision
    // for one box, and a second row would let an operator believe they had answered it while the
    // other daemon still refused. Read exactly as the data daemon's `check_bind` reads it.
    let allow_public = settings.flags.datahub_allow_public_bind;
    let resolved_addresses: Vec<std::net::SocketAddr> =
        addr.to_socket_addrs().map(|it| it.collect()).unwrap_or_default();
    // Always keyed now, but a list that cannot be READ authenticates nobody: the guard counts it as no keys, so a
    // public bind still refuses, the arm below naming the cause.
    let auth = if store_unreadable { ServerAuth::Keyless } else { ServerAuth::of(keys.as_ref()) };
    match bind_decision(&resolved_addresses, allow_public, auth) {
        BindDecision::Proceed => {}
        BindDecision::ProceedExposed(exposed) => {
            eprintln!(
                "backtesthub --addr: binding a NON-LOOPBACK address {exposed} \
                 (flags.datahub_allow_public_bind). Hub keys ARE configured, so every connection \
                 must authenticate — but the handshake is PLAINTEXT and authenticates the \
                 CONNECTION, not each frame, so keep an SSH tunnel or a VPN in front of it"
            );
        }
        BindDecision::RefuseUnauthenticated(exposed) if store_unreadable => {
            eprintln!(
                "backtesthub --addr: {exposed} is NOT loopback and this server could not READ its \
                 credential store, so it has no hub keys to authenticate with — refusing to \
                 start. This is NOT a missing configuration: the store is present and its keys may \
                 well be correct. Fix the file's permissions (`vike-trader secrets path` prints it) \
                 and restart"
            );
            return ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT);
        }
        BindDecision::RefuseUnauthenticated(exposed) => {
            eprintln!(
                "backtesthub --addr: {exposed} is NOT loopback and this server has NO hub keys — \
                 refusing to start. flags.datahub_allow_public_bind consents to being REACHABLE; \
                 it is not consent to compile and run RHAI THE CLIENT SUPPLIES, unauthenticated, \
                 for anyone who can open a socket. Either register a device on this box's access \
                 list (`vike-trader backend mint-missing`), or put the address back on 127.0.0.1 and \
                 reach it with `ssh -L`"
            );
            return ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT);
        }
        BindDecision::Refuse(exposed) => {
            eprintln!(
                "backtesthub --addr: {exposed} is NOT loopback — refusing to start. This server is \
                 meant to be reached over an SSH tunnel (its handshake is plaintext even when node \
                 keys ARE set). If this box genuinely must listen on a trusted network, run \
                 `vike-trader config set flags.datahub_allow_public_bind true` — and set the node \
                 keys first, so what is exposed is authenticated"
            );
            return ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT);
        }
    }

    // ---- WHERE THE HISTORY COMES FROM -----------------------------------------------------------
    //
    // ⚠ **This daemon used to OPEN the store, and that was the second reader
    // `docs/decisions/0084-only-the-datahub-touches-the-store.md` forbids.** The comment that stood
    // here argued the opposite and was right at the time: "compute-to-data means the profile
    // crosses the wire and the history does not, which only holds if this process opens the same
    // root the data daemon serves". It did open the same root — on the deployed box both daemons
    // point at one directory — which is exactly the arrangement 0084 rules out: two processes with
    // the files open, one wire that is therefore optional, and a verb set that drifts because the
    // consumer who needs it can go around.
    //
    // So the DEFAULT is now the wire. The dial is loopback on the deployed box (the data daemon is
    // the same machine), so what this costs is a socket hop, and what it buys is that the datahub
    // is the only thing holding the files.
    //
    // ⚠ **The store root does not choose.** The `config.store_root` row is the DATAHUB's; this
    // daemon does not consult it to decide where history comes from — leaving it in charge would
    // keep the daemon local and prove nothing where it matters.
    //
    // ⚠ **The availability coupling is REAL and is the point, not a side effect**: a datahub outage
    // takes every compute run with it. That is what one reader means.
    //
    // ⚠ **`--store` on the line was this daemon's local escape until 2026-09-25 and is REFUSED now**,
    // by name, because the owner closed the local READ door: "the documented way to compute against
    // local files when the data daemon is down" is now to START a data daemon on those files, which
    // needs no keys and binds loopback only. VERIFIED before the cut: `deploy/vike-backtesthub.service`
    // runs `backtesthub --addr` with no `--store`, so the deployed daemon reads over the wire already
    // and starts exactly as before.
    if run.store.is_some() {
        eprintln!("{}", store_flag_removed("backtesthub --addr"));
        return ExitCode::FAILURE;
    }
    let route = history_route(settings.config.datahub_addr.as_deref());
    // The dial signs as THIS daemon's own device, `server/backtesthub` (role `reader`, minted by `backend
    // mint-missing`; decision 0288 item 8), never with the SERVED keys, which hold no pair to sign with. The bins'
    // warn-and-continue read (`crate::binutil::backtest_device_key`): the served side's stricter disposition is the
    // bind guard's above. `with_keys` when a device key resolved, `new` only when none did.
    // Read by the boot, before the fence closed (row 1.3): the device key's file is closed to this process now.
    let dial = vike_datahub_client::route::routed_hub_keys(
        device_key.unwrap_or_else(|| crate::binutil::backtest_device_key(&credential_store)),
        route.hub(),
    );
    let datahub = std::sync::Arc::new(match dial {
        Some(k) => vike_datahub_client::HistoryStoreDatahub::with_keys(route.hub(), k),
        None => vike_datahub_client::HistoryStoreDatahub::new(route.hub()),
    });
    let store: std::sync::Arc<dyn vike_data::HistoryStore + Send + Sync> = datahub.clone();
    // What an identical run is answered from a saved run WITH (decision 0078's amendment of 2026-11-20): the program
    // this daemon's sandboxed children run, hashed now, and the datahub as a FRESH dial's `Welcome` states it, asked by
    // every request that may be kept (its build; an older datahub's features), never off a pooled connection.
    let describe_datahub: std::sync::Arc<dyn Fn() -> Option<String> + Send + Sync> =
        std::sync::Arc::new(move || {
            let features = datahub.dialled_features().ok()?;
            Some(crate::backtesthub_server::answer_from_saved::datahub_identity(&features))
        });
    let answers_from_saved =
        crate::backtesthub_server::answer_from_saved::AnswersFromSaved::of_running_program(Some(
            describe_datahub,
        ));
    // The bar and tick cache (`crate::bar_cache`) in front of that one handle, so every run and the sandboxed
    // child's relay read through it; `config.backtest_bar_cache_mib` sizes its bars and
    // `config.backtest_tick_cache_mib` its ticks, 0 is none of that family.
    let bar_cache_mib =
        settings.config.backtest_bar_cache_mib.unwrap_or(DEFAULT_BACKTEST_BAR_CACHE_MIB);
    let tick_cache_mib =
        settings.config.backtest_tick_cache_mib.unwrap_or(DEFAULT_BACKTEST_TICK_CACHE_MIB);
    let store: std::sync::Arc<dyn vike_data::HistoryStore + Send + Sync> =
        if bar_cache_mib == 0 && tick_cache_mib == 0 {
            store
        } else {
            let clock = Box::new(vike_model::ClockLive);
            std::sync::Arc::new(crate::bar_cache::CachedHistoryStore::new(
                store,
                bar_cache_mib,
                tick_cache_mib,
                clock,
            ))
        };
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("backtesthub --addr: failed to bind {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    // ⚠ The route is DISCLOSED, and it names the address rather than a path on the remote arm: the
    // resolved root is the SERVER's, and a directory printed client-side would be a guess about
    // another box's filesystem. `crates/vike-trader/src/cmd/data.rs`'s remote arm withholds it for
    // the same reason.
    eprintln!(
        "backtesthub --addr: listening on {addr}, history over the wire from {}, bar cache {bar_cache_mib} MiB, \
         tick cache {tick_cache_mib} MiB",
        route.label()
    );

    // ⚠ THE STUDY'S TWO DIRECTORIES ARE RESOLVED HERE, from THIS daemon's own boot. The dispatcher named
    // nothing (`crates/vike-ops/tests/container_deploy/multicall_gate.rs`'s
    // `the_dispatcher_starts_nothing` forbids it a `state_path::` call at all), so the two paths
    // the study runner reads are derived from the settings directory the boot answered —
    // one walk, one answer. Both are the DAEMON's configuration and neither is a wire field: a
    // client may not steer a filesystem it cannot see, which is what `vike-trader research study`
    // refuses `--store` and `--lightgbm` by name for.
    //
    // ⚠ An ABSENT trainer is a WORKING state, not an error: the study refuses BY NAME
    // (`vike_user_research::StudyError::NoLearner`) and a run made with no learner is a different
    // experiment rather than a failed one. So a box with no `bin/lightgbm/` still serves
    // non-fitting studies.
    let mut study =
        serving_study(vars, settings_dir.as_deref(), &settings, build, answers_from_saved);
    study.job_cgroups = job_cgroups
        .and_then(|claimed| crate::backtesthub_server::job_cgroups_said(claimed, &study.limits));
    // The saved runs an identical request may be answered from, read into memory now so no request pays for the scan.
    let keyed = crate::backtesthub_server::answer_from_saved::warm(&study.runs_root);
    tracing::info!("backtesthub --addr: {keyed} saved run(s) may answer an identical request");

    // The idle read timeout of every connection: the `config.node_idle_read_timeout_ms` row this
    // daemon's one settings load resolved, `SERVER_IDLE_READ_TIMEOUT` when the box wrote none (the data
    // daemon reads the same row for its own connections). The loader refused a row outside its range
    // before this point, so it is handed over as it is.
    let idle_read_timeout = vike_hub_protocol::limits::server_idle_read_timeout(
        settings.config.node_idle_read_timeout_ms,
    );
    match crate::backtesthub_server::serve_authed(listener, store, study, keys, idle_read_timeout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("backtesthub --addr: serve loop ended with an error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// **The study directories and the answer-from-saved identity a serving daemon runs with**: what [`run_serve`] builds
/// once its settings are loaded, from `settings_dir` (the settings directory THIS process's boot answered), `vars`
/// (`VIKE_USER_DATA_DIR`), `build` its commit and `answers_from_saved` what it answers identical requests from its saved runs with
/// (`crate::backtesthub_server::answer_from_saved::AnswersFromSaved`). `pub(crate)`: `crate::test_support` serves
/// over the very same construction.
pub(crate) fn serving_study(
    vars: &std::collections::HashMap<String, String>,
    settings_dir: Option<&std::path::Path>,
    settings: &vike_config::Settings,
    build: Option<&str>,
    answers_from_saved: Option<crate::backtesthub_server::answer_from_saved::AnswersFromSaved>,
) -> crate::backtesthub_server::StudyDirs {
    let home = super::user_home_dir(vars, settings_dir);
    let runs_root = home
        .as_ref()
        .map(|d| {
            d.join(vike_paths::state_path::RUNS_SUBDIR).join(vike_paths::state_path::RUNS_DB_FILE)
        })
        .unwrap_or_else(|| crate::backtesthub_server::StudyDirs::working_directory().runs_root);
    // The local user's indicators, loaded once here (another user's are loaded per connection,
    // `StudyDirs::for_user`): this daemon installs no process-wide set, so no connection's run binds
    // another user's. A file that did not load is reported, never fatal.
    let (indicators, rejected) =
        home.as_deref().map(vike_rhai::UserIndicators::load).unwrap_or_default();
    for line in rejected {
        eprintln!("backtesthub: {line}");
    }
    // The byte budget of each NAMED user's home (`config.user_home_budget_mib`), OFF without the row; `local`, the box's
    // own person, is never budgeted (`StudyDirs::for_user`).
    let home_budget = home.zip(settings.config.user_home_budget_mib).map(|(home, mib)| {
        crate::backtesthub_server::user_writes::HomeBudget { home, max_bytes: u64::from(mib) << 20 }
    });
    let trainer = crate::backtesthub_server::installed_trainer(settings_dir);
    let neural_trainer = crate::backtesthub_server::installed_neural_trainer(settings_dir);
    // The strategy FILES every profile names (the user's, then the library's), beside this daemon's
    // settings; none is built in this process.
    let strategies = crate::studio_run::strategy_roots(settings_dir);
    // The project those settings sit in, under which the strategy SDKs this daemon serves the Studio
    // are read (`crate::sdk_source`): its parent, never an empty one.
    let project_root = vike_paths::state_path::project_root_beside(settings_dir);
    // ...and its ACTIVITY journal beside `settings/` (row 11.1): every accepted write of the command table.
    let activity = project_root.as_deref().map(|root| {
        let process = vike_change_journal::ChangeProcess::current(env!("CARGO_PKG_VERSION"));
        vike_change_journal::ChangeJournal::activity_in(root, process)
    });
    // The saved-run retention (`config.saved_runs_per_strategy`), OFF without the row. It reads the runs root
    // and the marks beside it, nothing under `settings/`: a drift rule's reference run is pinned by a mark.
    let run_retention =
        settings.config.saved_runs_per_strategy.map(|keep| vike_runs::RunRetention {
            keep_per_strategy: usize::try_from(keep).unwrap_or(usize::MAX),
            marks_root: crate::study_files::marks_root(&runs_root),
        });
    // The tariff table (`config.tariff_limits`), none without the row: an own install has no quota. The row was
    // refused at its write already; a table that still does not read is no table, so a tariffed connection closes.
    let tariffs = settings.config.tariff_limits.as_deref().map_or_else(Vec::new, |text| {
        vike_config::tariffs::parse_tariff_limits(text).unwrap_or_else(|refusal| {
            eprintln!(
                "backtesthub: config.tariff_limits does not read, so no tariff is served: {}",
                refusal.rendered()
            );
            Vec::new()
        })
    });
    // A tariff still written in the runs form loads (decision 0330) and meters nothing: its connections close, said
    // once here.
    for entry in &tariffs {
        if let vike_config::tariffs::TariffEntry::RunsForm { name } = entry {
            let words = crate::backtesthub_server::quota::runs_form_words(name);
            tracing::error!("backtesthub: {words}; its connections are closed until then");
        }
    }
    crate::backtesthub_server::StudyDirs {
        runs_root,
        learner_bin: trainer,
        neural_trainer_bin: neural_trainer,
        strategies: crate::studio_run::StrategyFiles::hub(strategies),
        save_backtest_runs: true,
        run_retention,
        // The optional writers' free-space floor (`config.optional_writes_min_free_mib`): no write a user causes
        // fills the disk the node's journal shares.
        disk_floor: Some(vike_boot::disk_floor::DiskFloor::of(&settings.config)),
        home_budget,
        build: build.map(str::to_string),
        answers_from_saved,
        // A named user's alone (`StudyDirs::for_user`): this is `local`'s, which shares nothing.
        library_runs: None,
        project_root,
        // After `preferences.sweep_threads` was installed (`run_serve`): the queue's width is cores over it.
        limits: crate::backtesthub_server::RunLimits::of_this_box(),
        // The `--addr` daemon's claim, said and set by `run_serve` (`job_cgroups_said`); none otherwise.
        job_cgroups: None,
        studies_root: crate::study_sandbox::studies_root(),
        indicators,
        tariffs,
        // A connection's own (`StudyDirs::with_tariff`); the daemon's own has none.
        quota: None,
        // What a `backtester` device's connection may not read (row 9.1); no row closes nothing.
        backtester_rule: settings.config.backtester_closed_data.clone().unwrap_or_default(),
        activity,
        // The daemon's one: every connection's directories share it (`StudyDirs::for_user`).
        held: std::sync::Arc::default(),
    }
}
