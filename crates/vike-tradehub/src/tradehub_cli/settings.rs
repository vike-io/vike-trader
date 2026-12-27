//! The one settings load, the credential-store cells and the control-limit resolution.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::server;

use super::{PROCESS_ENV, process_env};

/// The deployment's per-order notional CEILING — `policy.order_value_max` — resolved
/// exactly once by [`resolve_settings`] at the top of [`main`].
///
/// A process-wide `OnceLock` rather than a threaded parameter because it is a property of the
/// MACHINE, not of a server or a channel, and both control surfaces must see the identical value.
/// It replaces an `env::var` that was re-read on every call to [`resolve_control_limits`], so this
/// is less global state than before, not more.
static POLICY_MAX_NOTIONAL: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();

/// **`<project>/settings/state` as the ONE boot walk resolved it** — `vike_boot::Booted::state_dir`,
/// stored by [`resolve_settings`] so [`state_dir`] never has to walk for it again.
///
/// It is a `OnceLock` for the same reason [`POLICY_MAX_NOTIONAL`] is: the state root is a property
/// of the PROCESS, and its consumers ([`log_dir`], [`alerts_path`] and — through them — everything
/// they write) sit in unrelated places, none of which is reachable from `main`'s locals.
///
/// ⚠ **`None` inside the cell is a legitimate answer** (no project above the working directory);
/// an UNSET cell means [`resolve_settings`] has not run, which cannot happen after `main`'s first
/// statement and which [`state_dir`] treats as "no state root" rather than silently walking — a
/// fallback walk is the exact defect this static removes.
pub(crate) static SETTINGS_STATE_DIR: std::sync::OnceLock<Option<PathBuf>> =
    std::sync::OnceLock::new();

/// **The `config` section as [`resolve_settings`] resolved it** — stored for the readers that sit
/// far from `run`'s locals: [`resolve_control_limits`] and `daemon_reconcile_settings`, which read the
/// rows `config.tradehub_control_rate` and the `config.reconcile_*` family.
///
/// A `OnceLock` for [`POLICY_MAX_NOTIONAL`]'s reason. An UNSET cell (a test that never booted)
/// reads as `vike_config::Config::default()` — every row absent.
static BOOT_CONFIG: std::sync::OnceLock<vike_config::Config> = std::sync::OnceLock::new();

/// [`BOOT_CONFIG`], or the default when nothing has booted. A clone: it is read a handful of times,
/// at startup.
pub(super) fn boot_config() -> vike_config::Config {
    BOOT_CONFIG.get().cloned().unwrap_or_default()
}

/// The credential store, read ONCE per process — **the map AND the verdict about the store it came
/// from**, as the one [`vike_secrets::CredentialRead`] the boot's whole-map read answered. See
/// [`workspace_credentials`] for why once, and [`workspace_credentials_checked`] for why both.
pub(super) static CREDENTIALS: std::sync::OnceLock<vike_secrets::CredentialRead> =
    std::sync::OnceLock::new();

/// **The credential store HANDLE this daemon booted with** — `vike_boot::Booted::store`, stored by
/// [`resolve_settings`] so the readers that sit far from `run`'s locals (the `account` table the
/// live mount reads, the hub-key store the node server reads) read the SAME store, under the SAME
/// `VIKE_NO_LIVE_KEYS` scope, the boot resolved — never a second walk or a second parse.
static CREDENTIAL_STORE: std::sync::OnceLock<vike_secrets::CredentialStore> =
    std::sync::OnceLock::new();

/// [`CREDENTIAL_STORE`], or — in a process that has not booted (a test) — a handle over the store
/// `vike_secrets::open_credential_store` locates from the ONE sweep [`process_env`] owns, **narrowed
/// to `CredentialScope::NoVenueKeys` like the boot's own**: this daemon reads no venue credential
/// value, booted or not.
///
/// ⚠ A `VIKE_NO_LIVE_KEYS` that is neither `true` nor `false` REFUSES the boot, so after
/// [`resolve_settings`] that arm cannot be reached; before it, such a value opens a handle over NO
/// store (every read empty: the live gate), never a guess at which scope was meant.
pub(crate) fn credential_store() -> &'static vike_secrets::CredentialStore {
    CREDENTIAL_STORE.get_or_init(|| {
        let location = vike_secrets::open_credential_store(process_env())
            .ok()
            .and_then(|located| located.location().cloned());
        vike_secrets::CredentialStore::open(location, vike_secrets::CredentialScope::NoVenueKeys)
    })
}

/// The settings directory the BOOT resolved (`vike_boot::Booted::settings_dir`, the credential store's location), set
/// by [`resolve_settings`] alone. Not [`credential_store`]'s cell: a test that never booted initializes that one by a
/// walk of its own.
static BOOTED_SETTINGS_DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// [`BOOTED_SETTINGS_DIR`]: where the strategy codes are kept (decision 0270). `None` in a process that has not booted
/// (a test) or that resolved no project: such a mount's ids carry `0000`, and nothing walks for a store of its own.
pub(crate) fn booted_settings_dir() -> Option<&'static std::path::Path> {
    BOOTED_SETTINGS_DIR.get()?.as_deref()
}

/// **The kept rows this node judges a market's closed time by** (`vike_catalog::read_session_rows`):
/// the datahub's lists in the booted project's `instruments/` folder (`vike_paths::state_path::instruments_dir_beside`
/// over [`booted_settings_dir`]), read at each use so a list fetched after the start counts at once. None in a process
/// that has not booted (a test) or resolved no project: every symbol's class is then unknown
/// (`vike_catalog::session_class_of`), and so is its calendar.
pub(crate) fn session_rows() -> Vec<vike_model::Instrument> {
    let dir = vike_paths::state_path::instruments_dir_beside(booted_settings_dir());
    vike_catalog::read_session_rows(dir.as_deref())
}

/// The kept row of `symbol` on `venue` among [`session_rows`] (`vike_catalog::kept_row`), read only for a venue whose
/// row can name a session class (`vike_catalog::session_venue`): `None` for every other venue, and for a symbol the
/// list does not carry.
pub(crate) fn session_row(venue: &str, symbol: &str) -> Option<vike_model::Instrument> {
    if !vike_catalog::session_venue(venue) {
        return None;
    }
    vike_catalog::kept_row(&session_rows(), venue, symbol).cloned()
}

/// **The credential store: the settings database.**
///
/// The one place this daemon asks "what credentials do I have" — the live mount, the node server's
/// auth keys and the alert webhooks all come through here.
///
/// An unreadable store returns an EMPTY map (`vike_secrets::CredentialRead::unreadable`, which `run`
/// reports at `error!` once its subscriber is up) — no account is running and the daemon fails
/// loudly at the venue, instead of signing orders with whichever credentials happened to load.
/// `crates/vike-secrets/tests/reads/credential_chain_roots.rs` gates it.
///
/// ⚠ **The read is memoized, and that is a correctness property, not a micro-optimization.** Four
/// call sites reach this function and up to four of them run on one start; each used to perform a
/// COMPLETE, independent load of the store holding live venue API secrets. Two consequences, both
/// observed on a clean install:
///
/// 1. The store's PERMISSION finding was emitted by the old whole-map loader on every invocation
///    (deliberately: "no caller of either wrapper can forget to surface it"). So a 0644
///    store logged the identical `WARN … readable beyond its owner …` line TWICE per start —
///    measured, on a paper daemon with a node address and the alert mount up. A warning that
///    repeats reads as two findings, and the operator goes looking for the second file.
/// 2. Every extra call re-read the secrets off disk and materialised a second copy of every venue
///    key in the process. Reading a credential file once is simply the smaller surface.
///
/// The two static `OnceLock`s answer different questions and neither subsumes the other:
/// [`PROCESS_ENV`] caches the `std::env::vars()` SWEEP (which is what names `VIKE_SETTINGS_DIR`, so
/// it must be the real process env), while this one caches the resulting STORE READ. Only the first
/// existed; that is why the sweep happened once and the file read happened four times.
///
/// The clone is per call and deliberate: the alert mount takes this function as a thunk, so an owned
/// map is the shape its caller wants. What is saved is the I/O and the log line, not the allocation.
pub(super) fn workspace_credentials() -> HashMap<String, String> {
    workspace_credentials_checked().secrets.clone().into_map()
}

/// [`workspace_credentials`], plus **whether the store it came from could be OPENED** — the one
/// fact the infallible loader deliberately swallows.
///
/// ⚠ **ONE read, two answers**, never two reads: the map and the verdict describe the same open of
/// the same store, and both are memoized together in [`CREDENTIALS`] so every later caller sees the
/// pair that actually happened.
///
/// # Why this daemon needs the verdict at all
///
/// The whole-map read degrades INFALLIBLY (`vike_secrets::CredentialRead::unreadable`), and the empty map
/// it carries for an unreadable store is byte-identical to the map an UNCONFIGURED box produces.
/// Downstream, an empty credential map is not an error — it IS the live gate, so every venue drops
/// to paper and nothing fails. On a daemon that is the whole defect: `Restart=on-failure` never fires, `OnFailure=` never
/// pages, and the ready banner reads `LIVE (venue=none)`, which
/// `deploy/vike-tradehub.service` documents as a legitimate answer ("gate on, nothing
/// armed"). A box that cannot read its keys and a box that has none become the same line of output.
/// The root `CLAUDE.md` forbids exactly that by name: *"those two must never look the same to an
/// operator, because a permissions bug wearing the 'not configured' answer looks exactly like a
/// correct fresh install while every venue drops to paper for a different reason."*
///
/// `vike-desktop`'s own `workspace_credentials_checked` is the precedent, for the same reason in a
/// different surface: a UI folding the empty map into `0 set` states a measured number it never
/// measured. This daemon's count is the BANNER — see [`ready_mode_line`].
///
/// ⚠ The verdict is NOT a refusal, and [`credential_store_health`]'s doc argues why against
/// `docs/decisions/0013-degrade-vs-refuse.md`.
fn workspace_credentials_checked() -> &'static vike_secrets::CredentialRead {
    // After `resolve_settings` this is the boot's own read (`Credentials::ReadNoVenueKeys`). The
    // init below runs only in a process that has not booted (a test; `run` always boots first) and
    // reads NOTHING: the question it answers is "what did the boot read", and a process that did
    // not boot read nothing, which is the empty map of a box with no store — the live gate. A
    // second whole-map read here would be a venue-value door of this daemon's own that the boot
    // arm does not cover (`hub_key_store_gate`'s `VALUE_DOORS` refuses the spelling).
    CREDENTIALS.get_or_init(|| vike_secrets::CredentialRead {
        secrets: vike_secrets::CredentialMap::default(),
        source: vike_secrets::CredentialSource::None,
        warning: None,
        scope: credential_store().scope(),
        withheld: 0,
        health: vike_secrets::credentials::StoreHealth::Readable,
    })
}

/// **Whether the credential store this daemon read could be OPENED at all**, from the ONE read
/// [`workspace_credentials_checked`] memoized.
///
/// # The disposition, argued against `docs/decisions/0013-degrade-vs-refuse.md`
///
/// An unreadable store **does not stop this daemon**, and the record's own four questions are why:
///
/// 1. *Protection or capability?* 0013 names "a set of credentials" a CAPABILITY in as many words,
///    and its table already files this exact case — *credential store unreadable → `error!`, empty
///    map, all paper* — as a CONFORMING degrade.
/// 2. *Did the operator ask for it?* Nothing is set-but-unhonoured. A dead writer's rollback
///    journal is an accident of a crash, not a configuration anybody wrote.
/// 3. *Does the degrade reduce authority, or redirect it?* It reduces it to the floor: with no
///    credentials, `vike_tradehub_core::make_engine` builds a paper client for every venue, opens no socket
///    and signs nothing. This is the strongest possible reduction, not a redirection.
/// 4. *Would the failure be visible where the operator already looks?* ⚠ **THIS is the question
///    that was failing, and it is the only thing fixed here.** The operator's stated authority on
///    paper-vs-live is the ready banner (`docs/ops/tradehub-the CI box.md` and
///    `deploy/vike-tradehub.service` both say so), and it said `LIVE (venue=none)`.
///
/// So the defect was never the degrade — it was a FAULT wearing the capability's clothes. The cure
/// is to take the clothes off, not to convert the degrade into a refusal.
///
/// ⚠ **Refusing was considered and is WORSE, and 0013's own *What would reopen this* names the
/// shape:** *"an unattended-daemon deployment where a startup refusal is worse than the
/// misconfiguration it prevents — a node that will not start cannot flatten a position either."*
/// This is that deployment. A refusal here is not a one-off stop but a RESTART LOOP: the daemon
/// opens the store read-only, and a read-only open may not replay a journal, so **nothing inside
/// the unit can replay it** — every restart meets the identical state.
/// `Restart=on-failure` would then cycle the process for as long as the operator is asleep, and
/// each cycle tears down a daemon that may be holding resting orders and positions, re-running the
/// teardown's cancel sweep with NO credentials to cancel them WITH. An all-paper daemon that
/// announces itself as broken keeps its control surface reachable; a crash-looping one answers
/// nothing and can neither report nor flatten.
pub(super) fn credential_store_health() -> &'static vike_secrets::credentials::StoreHealth {
    &workspace_credentials_checked().health
}

/// Startup step 0 — before the LOG SUBSCRIBER, the profile, or any mount: refuse a stale
/// environment, then load the whole of `<project>/settings/`.
///
/// 1. **Refuse.** `VIKE_TRADEHUB_MAX_ORDER_NOTIONAL` is no longer read (Phase 5 of the
///    settings-unification design — `docs/superpowers/specs/2026-08-04-settings-unification-design.md`).
///    An operator who set it in a unit file believes a ceiling is armed on this node; a build that
///    quietly ignored it would accept remote orders of ANY size while they believed otherwise.
///    That is strictly worse than either keeping the variable or refusing to boot, so the daemon
///    refuses, and `vike_config::refuse_removed_env` names the file and key that replace it.
/// 2. **Resolve.** Load the settings directory. A missing file is NOT an error — it is the
///    permissive default, byte-identical to a pre-Phase-5 daemon with nothing set. A file that
///    exists and is broken IS an error: a deployment that wrote a ceiling and typo'd the key must
///    not silently run without one.
///
/// The BINARY owns the environment read, per the settings-registry rule; `vike_config` never
/// touches `std::env` itself. The environment the boot reads names only the settings directory,
/// the credential scope and the logger's bootstrap knobs: every settings key is a row (decision
/// 0111), and a retired variable of one refuses startup at step 1.
///
/// **RETURNS the whole [`vike_config::Settings`], not just the policy**, and that is the shape the
/// wiring needed: this daemon reads `config.log_dir`, `config.tradehub_addr`,
/// `config.datahub_advertise_addr`,
/// `preferences.log_level`, `preferences.log_file_level` and five `flags.*` fields out of it, on top
/// of the policy the live mount projects onto `vike_tradehub_core::AdapterPolicy`. **Exactly one load DECIDES
/// what this daemon does**, and every consumer above reads that one value.
///
/// ⚠ It is no longer the only `vike_config::load` in the process, and the distinction is the whole
/// point of the sentence. `vike_config::boot_lines` re-loads through `vike_config::provenance`,
/// because a row's ORIGIN cannot be recovered from a merged `Settings` — that read is a DISCLOSURE
/// and its result reaches nothing but the log. What must never appear is a second load whose value
/// is CONSUMED: two answers to "what is the ceiling" is the class of bug the ceilings are
/// file-only to avoid. The disclosure read is safe because it is given this function's own
/// `settings_dir` and store, so it can only differ by re-reading
/// the same rows microseconds later — and a row edited inside that window is the one case where
/// the log showing the NEWER value is the useful answer.
///
/// **…and the settings DIRECTORY is returned beside the settings**, for that reason: the startup
/// disclosure in [`main`] describes the directory that was actually loaded from rather than walking
/// for one of its own. Two walks that could answer with two different projects is precisely the
/// failure the disclosure exists to surface (the CI box: an unrelated directory, no policy, no
/// credentials, every venue silently paper), so the disclosure must not be able to reproduce it.
///
/// ⚠ **It logs NOTHING, on purpose.** It runs before `vike_log::init` (the log destination and both
/// levels are among the settings it resolves), so a `tracing` call here would go to no subscriber at
/// all. Everything it would have said is emitted by [`main`] the moment the subscriber exists —
/// `settings_warning_lines` for the loader's own resolutions, and `vike_config::boot_lines` for what
/// was resolved and from where.
pub(super) fn resolve_settings(
    env: &HashMap<String, String>,
    cwd: Option<&Path>,
    check_only: bool,
) -> Result<vike_boot::Booted, String> {
    let vars: HashMap<String, String> = env.clone();
    // The SAME sweep serves the credential chain (see [`PROCESS_ENV`] / [`workspace_credentials`]),
    // so the settings directory is resolved once, here, at the root — before anything mounts a
    // venue. It is `set` BEFORE the boot below so a reader that runs before the boot (a test)
    // answers from the same sweep.
    // (`OnceLock::set` Err = already set: once per process, the first boot's value stands — likewise
    // the `set`s in the `inspect` below.)
    let _ = PROCESS_ENV.set(vars.clone());

    // ⚠ THE ORDER BELOW IS `vike-boot`'s, not this file's, and four other composition roots run the
    // same one. It used to be written out here — refuse, arm-check, walk, load — and in four other
    // `main`s besides, which is what made the CI box's failure expensive: the walk happening in five
    // places is five places to fix and five chances for two of them to disagree.
    let mut spec = boot_spec(&vars, cwd);
    if check_only {
        // `--check-profile` reads, judges and exits: a one-shot check opens no log and runs no daemon, so it closes no
        // fence (row 1.3) and makes none of the folders a fence would.
        spec.fence = vike_boot::Fence::None("`--check-profile`: a one-shot check, run and gone");
    }
    vike_boot::boot(&spec).inspect(|booted| {
        let _ = POLICY_MAX_NOTIONAL.set(booted.settings.policy.order_value_max);
        // The state root, taken from the boot rather than walked for again — see [`state_dir`].
        // Set here, inside the one function that runs before anything reads it.
        let _ = SETTINGS_STATE_DIR.set(booted.state_dir.clone());
        let _ = BOOTED_SETTINGS_DIR.set(booted.settings_dir.clone());
        // The datahub's KEPT instrument lists, which the node's account rows read a stated bybit name against
        // (`vike_catalog::kept_list`, through `vike_tradehub_core`'s stated engine symbol).
        if let Some(dir) =
            vike_paths::state_path::instruments_dir_beside(booted.settings_dir.as_deref())
        {
            vike_catalog::use_kept_lists(dir);
        }
        let _ = BOOT_CONFIG.set(booted.settings.config.clone());
        // The credential store handle and its ONE whole-map read — see [`workspace_credentials`].
        let _ = CREDENTIAL_STORE.set(booted.store.clone());
        if let Some(credentials) = &booted.credentials {
            let _ = CREDENTIALS.set(credentials.clone());
        }
        // Its own device key as the fence's boot read it (row 1.3): the builder's client signs with it, `keys.db`
        // being closed to the process from here on.
        if let Some(read) = &booted.device_key {
            crate::config::hold_device_key(read.as_ref().cloned().map_err(|e| e.to_string()));
        }
        // Thread pinning's settings row, installed HERE because this runs before any thread this
        // daemon pins is spawned (the core, the venue feeds, the exec actors); the row is the only
        // source `vike_utility::affinity` has. Only this daemon installs it: the database is shared
        // by every process on the box.
        vike_utility::affinity::install_pin_spec(booted.settings.config.pin_cores.clone());
    })
}

/// **This daemon's `BootSpec`** — the one declaration [`resolve_settings`] boots with, a function so a
/// test boots the REAL spec (`the_tradehub_boot_map_holds_no_venue_value`) without the process-wide
/// cells [`resolve_settings`] fills.
pub(super) fn boot_spec<'a>(
    env: &'a HashMap<String, String>,
    cwd: Option<&'a Path>,
) -> vike_boot::BootSpec<'a> {
    vike_boot::BootSpec {
        env,
        cwd,
        identity: vike_boot::Identity { name: env!("CARGO_PKG_NAME") },
        removed_env: vike_boot::RemovedEnv::Refuse,
        // ⚠ **REFUSE on an unsound SEAL.** This root mounts venues and signs orders, so it is the
        // one disposition that reverses `docs/decisions/0013` for that state — the argument is at
        // `vike_boot::SettingsLoad::LoadAndRefuseUnsoundSeal`, and the short form is that what
        // degrades here is the CEILING rather than a capability: an adopted box with unsound rows
        // resolves `order_value_max` to `None`, which is no size cap at all. It refuses
        // including on a box it believes is paper, because `flags.tradehub_live` is itself in the
        // layer that failed, so *am I live?* is not a question it may answer from that layer's own
        // faults.
        //
        // ⚠ **This comment READ "REFUSE on an unreadable settings store" while the arm was
        // `SettingsLoad::Load`, which refuses nothing** — an unreadable store is a MARK
        // (`Settings::store_refusal`) and this root started anyway. That half is still a
        // degrade-and-announce, deliberately, and it arms no `demo` or `live` account: the settings
        // and the account rows (and the gatewayhub's credentials) are SEPARATE reads, so one can fail
        // while the others work, and [`live_switch`] believes `flags.tradehub_live` only from settings
        // that read (decision 0069's 2026-11-23 addendum); a `paper` account still runs. The SEAL is
        // different because the store opened FINE and said something illegal, so the process does
        // not start at all. Two marks, two dispositions, and the difference is in the code rather
        // than only in a sentence.
        settings: vike_boot::SettingsLoad::LoadAndRefuseUnsoundSeal,
        // The credentials load at boot, before the settings and a long way before every mount. No
        // credential row arms anything here: an account trades at its own tier while it is active
        // (decision 0119), and no flag is read from the map: every flag reaches its reader typed, from
        // its settings row.
        //
        // The boot READS the whole map through its own store handle (`Booted::store`) and logs
        // nothing; the `inspect` below memoizes that ONE read as [`CREDENTIALS`] and the handle as
        // [`CREDENTIAL_STORE`], and `run` reports the read's findings once its subscriber is up.
        //
        // ⚠ **The handle is opened under `CredentialScope::NoVenueKeys`, whatever
        // `VIKE_NO_LIVE_KEYS` says** (decision 0146's second reopener, taken by wave 2 of the
        // gatewayhub): the gatewayhub owns every venue connection, so no account's or venue's
        // credential VALUE has a reason to enter this process, and the SQL never selects one. The
        // map therefore holds the DEPLOYMENT rows only — the alert webhooks (and the Telegram
        // channel's rows, read by no consumer here) — and every consumer of it names a
        // non-venue key. The alert webhooks' values live in `keys.db`, which this handle never
        // opens after the boot (the fence closes it), so the boot reads `WEBHOOK_KEYS` there ONCE
        // and holds them before the map read: the map carries them, and a value `keys.db` holds
        // that this daemon did not name reads absent.
        // `the_tradehub_boot_declares_the_no_venue_keys_arm` (`hub_key_store_gate`) holds this line,
        // and `the_tradehub_boot_map_holds_no_venue_value` holds what it does.
        credentials: vike_boot::Credentials::ReadNoVenueKeys(&[&vike_alerting::WEBHOOK_KEYS]),
        log_home: vike_boot::LogHome::Elsewhere(
            "this daemon's log home is `<settings>/state/logs` — see [`state_dir`] and \
             [`log_dir`] — and it is `Booted::state_dir` (this boot's OWN walk) that supplies it \
             — see [`SETTINGS_STATE_DIR`].",
        ),
        disclosure: vike_boot::Disclosure::Render,
        // Row 1.3: the boot's last step fences this daemon (`vike_boot::fence`'s `Tradehub` row), after reading its
        // two client hub keys ONCE from `keys.db` (`crate::hub_server`'s `daemon_hub_key`, the scope of its
        // `resolve_daemon_hub_key_store`; every later read of the store handle answers from that read) and its own
        // device key, `server/tradehub` (row 7.1), which it signs its builds with (`crate::config::booted_device_key`).
        // Persons reach it by the access list, and its links to the other hubs sign with those hub keys.
        fence: vike_boot::Fence::Daemon(vike_boot::FenceSpec {
            daemon: vike_boot::fence::FenceDaemon::Tradehub,
            keys: vike_boot::OwnKeys {
                device: vike_boot::DeviceKeyRead::Named {
                    person: vike_hub_protocol::access::TRADEHUB_DEVICE.person,
                    device: vike_hub_protocol::access::TRADEHUB_DEVICE.device,
                },
                hub: vike_boot::HubKeyRead::Family(crate::hub_server::daemon_hub_key),
            },
            extras: vike_boot::fence::FenceExtras::default(),
        }),
    }
}

/// Every non-fatal resolution the loader made, formatted for the daemon's log — the PURE half of
/// [`resolve_settings`]'s surfacing step.
///
/// It exists as a function rather than an inline `for` loop for one reason: "the binary that loaded
/// the settings LOGS the warnings, never swallows them" is a real property with a real failure mode
/// (a clamped preference silently taking effect while the operator believes their number is in
/// force), and a property worth stating is worth gating. `vike_config` deliberately returns these as
/// DATA — it depends on serde + toml + vike-model and NOT on `tracing`, because a library that
/// writes to stderr on its own initiative cannot be used by a binary whose stdout is a protocol,
/// which this daemon's is. So the obligation to emit them is the binary's, and
/// `a_clamp_warning_is_surfaced_not_swallowed` below is what holds it.
pub(super) fn settings_warning_lines(settings: &vike_config::Settings) -> Vec<String> {
    settings.warnings.iter().map(|w| format!("settings: {w}")).collect()
}

/// **The live master gate as this node takes it: `flags.tradehub_live`, believed only from settings
/// that READ** (decision 0069's 2026-11-23 addendum, the owner's yes to the error-handling plan's
/// Q4). Settings that did not read ([`vike_config::Settings::store_refusal`]) stand at their
/// compiled-in defaults, every ceiling off and `policy.order_value_max` no cap at all, while
/// the account rows and the gatewayhub's credentials are separate reads that may well work: so no
/// `demo` or `live` account arms on them (`vike_model::ArmingBlock::LiveSwitchOff`, the cause said
/// in words at the start), and a `paper` account still runs.
pub(super) fn live_switch(settings: &vike_config::Settings) -> bool {
    settings.flags.tradehub_live && settings.store_refusal.is_none()
}

/// The server-edge control limits (PR-12 defense-in-depth), resolved ONCE at startup and fixed for
/// the process lifetime. Deliberate behavior change from the old in-library per-connection re-read:
/// limits no longer hot-reload per accepted connection (never a documented feature); a changed
/// limit lands on daemon restart.
///
/// The two halves come from DIFFERENT authorities, which is the Phase-5 point:
/// - the NOTIONAL ceiling from [`POLICY_MAX_NOTIONAL`] (the policy file — no env layer at all;
///   `VIKE_TRADEHUB_MAX_ORDER_NOTIONAL` was removed because a ceiling a stale unit file can raise
///   is not a ceiling), and
/// - the command RATE from the `config.tradehub_control_rate` row — a throughput knob, not a risk
///   ceiling: raising it cannot place a larger order. No variable reaches it: the retired
///   `VIKE_TRADEHUB_CONTROL_RATE` refuses startup naming that row (decision 0111).
///
/// The resolution itself stays the pure, unit-tested
/// [`server::control::ControlLimitsConfig::from_policy`].
///
/// ONE config, every control SURFACE: the TCP server ([`crate::hub_server::start_observe_server`])
/// builds each connection's token bucket from this resolved value, and every remote surface (the CLI,
/// the MCP server, the Telegram channel) is one such connection.
pub(crate) fn resolve_control_limits() -> server::control::ControlLimitsConfig {
    let row = boot_config().tradehub_control_rate;
    server::control::ControlLimitsConfig::from_policy(
        POLICY_MAX_NOTIONAL.get().copied().flatten(),
        control_rate_input(row).as_deref(),
    )
}

/// The raw rate [`resolve_control_limits`] hands the resolver: the row rendered in the resolver's
/// text grammar, else nothing. Pure, so the rendering is a test.
pub(super) fn control_rate_input(row: Option<f64>) -> Option<String> {
    row.map(|r| r.to_string())
}
