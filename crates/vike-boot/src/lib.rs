//! **The startup sequence, owned once.** Every composition root runs the same ordered steps
//! through [`boot`] — refuse a REMOVED environment variable, resolve `<project>/settings`, load
//! the credentials, load the settings, derive the state and log paths, render the disclosure —
//! and its [`BootSpec`] literal declares how it departs.
//!
//! The crate is the process LIFECYCLE: start ([`boot`]), stop ([`stop`]: one stop flag, many
//! triggers; [`shutdown`]: the bounded teardown it ends in) and the one-live-process-per-account
//! lock ([`live_lock`]). The last three left `vike-ops` in wave 5; each module's own doc is its
//! contract.
//!
//! # The incident this order is made of
//!
//! On the CI box the project-root walk answered with an unrelated directory. The daemon loaded no
//! policy, no config and NO CREDENTIALS, so every venue silently dropped to paper — with no error,
//! because "there are no settings here" and "the settings here say nothing" are indistinguishable
//! downstream. `crates/vike-config/src/boot.rs` carries that incident and renders the disclosure
//! that answers it; `crates/vike-paths/src/state_path/project_root.rs`'s
//! `project_settings_dir` carries the walk's own precedence rule and the hijacks it closed.
//!
//! The walk used to happen in five places. Here **ONE walk DECIDES**, and every project-relative
//! path a root uses derives from its answer — the settings load, the state root
//! ([`Booted::state_dir`]: the log home, `alerts.json`, the telegram ledger, the strategy-state
//! sidecars) and the disclosure. A second walk is the defect: the `_from`-less resolvers are
//! `$VIKE_SETTINGS_DIR`-blind, so under the override the second answer names another project
//! (the desktop's log file once hung off one while its disclosure named the other).
//!
//! ⚠ **"One walk decides" is not "one `is_dir` probe runs".** One resolution remains beside it,
//! and it cannot DISAGREE with this one:
//!
//! * **The credential store is NOT one of them any more.** The boot OPENS it ([`Booted::store`]) over
//!   the directory step 2 answered, so the store and the settings cannot name two projects; a root
//!   that runs no boot opens it through `vike_secrets::open_credential_store`, over the same
//!   resolver.
//! * **`vike_boot::halt`'s sentinel.** `halt_path_from_env` memoizes one resolution deep
//!   inside a library, so the project reaches it as a PARAMETER: a root calls
//!   `vike_boot::halt::declare_project_state_dir` with [`Booted::state_dir`]. ⚠ A root
//!   that builds an `ExecutionClient` without booting still walks for the sentinel, blind to
//!   `$VIKE_SETTINGS_DIR`, and nothing GATES it: the last two such roots,
//!   `crates/vike-run/src/bin/ibkr_mount.rs` and
//!   `crates/vike-run/src/bin/polymarket_maker_paper.rs`, were deleted rather than fixed.
//!   `vike_boot::halt::HaltProject::WalkFrom` carries the detail.
//!
//! # The order, and why each step is where it is
//!
//! 0. **[`descriptors::mark_inherited_close_on_exec`]** — FIRST, before anything starts a thread or a child:
//!    every descriptor above stderr this process inherited is marked close-on-exec, so none reaches a
//!    strategy process (which refuses one) or any other child. It marks, never closes; the count comes
//!    back as [`Booted::inherited_descriptors_marked`] (the owner, 2026-11-14; the crate's one audited
//!    unsafe site).
//! 1. **[`vike_config::refuse_removed_env`]** — before a window, a feed, a core or a venue mount.
//!    An operator who set `VIKE_MAX_ORDER_NOTIONAL` believes a ceiling is armed; a build that
//!    quietly ignored it would trade UNCAPPED while they believed otherwise.
//! 2. **The settings DIRECTORY**, resolved once (see above).
//! 3. **The CREDENTIAL STORE**, opened ONCE over step 2's directory under the scope
//!    `VIKE_NO_LIVE_KEYS` names ([`Booted::store`]; a value but `true`/`false` REFUSES the boot) —
//!    or, for a root whose [`Credentials`] arm is a `NoVenueKeys` one, under
//!    `vike_secrets::CredentialScope::NoVenueKeys`, which no environment word selects — and
//!    under [`Credentials::Read`] its whole map read through it, handed back as
//!    [`Booted::credentials`] with its findings as data. A `NoVenueKeys` root's deployment names
//!    (the slice its arm carries) are read from `keys.db` first, ONCE, and held in [`Booted::store`]
//!    (`vike_secrets::CredentialStore::hold_deployment_keys`): that handle never opens `keys.db`
//!    again, and step 7's fence may close it. Fenced or not, so the fence's switch never changes
//!    which value a daemon uses. Nothing here judges the findings: the
//!    credential-row arming refusal that used to run at this step was deleted on 2026-10-10,
//!    because no row it refused is read by anything
//!    (`crates/vike-config/src/arming.rs`'s module doc carries why).
//! 4. **[`vike_config::load_with_source`]** over the settings DATABASE, read once, read-only, from
//!    step 2's directory. The ARM it read (`vike_config::StoreLayer`) is handed in rather than an
//!    `Option`, so WHICH store state answered survives into the resolved settings. A store that
//!    will not open is a MARK on [`vike_config::Settings::store_refusal`] and a warning, never a
//!    refusal here (`vike-trader config check` fails that state at a deploy pre-flight); a row that
//!    is INVALID is a refusal naming the key, and so is a split store that LOST its `settings.db`
//!    (`vike_secrets::StoreErrorKind::SettingsDbMissing`), or both its files (`SplitStoreLost`): no default
//!    stands in for its rows.
//!
//! 5. **The project-relative paths** — [`Booted::state_dir`] and [`Booted::log_home`], joined
//!    onto step 2's answer — and then **the log subscriber**, built by the BINARY from those and
//!    [`Booted::settings`].
//! 6. **The disclosure** — [`Booted::identity_line`] then [`Booted::boot_lines`], emitted by the
//!    binary once a subscriber exists. It is rendered from step 2's DIRECTORY and step 4's STORE
//!    ARM, never from a second resolution of either.
//! 7. **The FENCE** (row 1.3), last, under a [`Fence::Daemon`] root only: first the keys it signs with, read ONCE
//!    from `keys.db` (its own device key into [`Booted::device_key`], its hub keys into [`Booted::store`]; its
//!    deployment names were held at step 3), then
//!    [`fence::rules`]'s row for it closed over the whole process while it still runs one thread (the root starts
//!    its first thread, the log writer or a list watcher, only after this returns). Last because every step above
//!    reads files the fence may close; a fence that cannot be closed is [`fence::FenceState::Absent`], or a refusal
//!    under the box's `flags.fence_required` row.
//!
//! ⚠ **Steps 1-4 precede step 5.** The log DIRECTORY (`config.log_dir`) and both log LEVELS are
//! themselves settings, so a subscriber built first could only honour its defaults. Which is
//! why **this crate logs NOTHING**: everything it would say comes back as DATA
//! ([`Booted::boot_lines`], [`vike_config::Settings::warnings`]) and the binary emits it, which
//! also lets a binary whose STDOUT IS A PROTOCOL (`vike-tradehub`, `vike-datahub`, `vike-mcp`)
//! choose the stream.
//!
//! # What this crate deliberately does NOT do
//!
//! * **It does not call `vike_log::init`, nor depend on `vike-log`**: that one edge adds dozens
//!   of packages to `vike-trader` (`crates/vike-boot/Cargo.toml` carries the measurement). The root
//!   builds its own `vike_log::LogConfig` from [`Booted::log_home`] and holds its own guards; the
//!   order is still enforced by a data dependency, since a root cannot name a level or a log home
//!   it has not booted for.
//! * **It reads no environment.** [`BootSpec::env`] is the single `std::env::vars()` sweep the
//!   composition root owns. Anything under `crates/vike-boot/src/` scores `Layer::Library` in
//!   `crates/vike-ops/tests/settings_secrets/settings_registry.rs`, whose `LIBRARY_PIN` ratchet
//!   refuses a library reading global state its caller can neither see nor override.
//! * **It OPENS the credential store, and reads it only when asked.** [`Booted::store`] is a handle
//!   (no I/O at construction); [`Credentials::Read`] reads the whole map through it and
//!   [`Credentials::Deferred`] does not, so `vike-trader` still defers the read to its order-write
//!   surfaces. This reversed a rule that read "never opens the credential store itself": its reason
//!   was that the loaders sat in `vike-bridge-core` with a transport stack, and decision 0135 moved
//!   them into `vike-secrets`, which this crate already depends on — so the edge costs nothing
//!   (`crates/vike-boot/tests/dependency_floor.rs` is the gate).
//! * **It does not stamp the change journal's process identity.** The store's writers take a
//!   `vike_change_journal::ChangeProcess`, which reads `current_exe`; a root builds it
//!   (`ChangeProcess::current(vike_buildinfo::VERSION)`) because this crate touches no process state.
//!
//! # The roots are NOT identical, and the differences are declared
//!
//! Every way a root departs from the full sequence is an enum arm CARRYING ITS REASON
//! ([`RemovedEnv::Ignore`], [`SettingsLoad::Skip`], [`Credentials::Deferred`],
//! [`LogHome::Elsewhere`], [`Disclosure::Skip`]), so a [`BootSpec`] literal reads as that root's
//! declaration of what it does at startup: `vike-mcp` builds no subscriber, `vike-trader` defers the
//! credential read to its order-write surfaces; `vike-backend catalog` loads no settings at all.
//!
//! # The BOOT ANCHOR — [`journal_boot_settings`], and why it is not part of [`boot`]
//!
//! A root that ENFORCES the ceilings also writes one durable line per start saying what they
//! effectively were, into `vike_change_journal`. It is a SEPARATE call rather than a
//! seventh step, for two reasons: [`boot`] runs before `vike_log::init`, so a write failure would
//! have nowhere to be reported; and the record belongs in the root's own state tree, which is NOT
//! always [`Booted::state_dir`] (`vike-tradehub`'s `$VIKE_STATE_ROOT` relocates it), so the state
//! directory arrives as a PARAMETER.

#![warn(clippy::undocumented_unsafe_blocks)]
#![warn(clippy::allow_attributes)]

// The other two lifecycle halves, each reached by its module path (`vike_boot::stop::StopSignal`),
// never re-exported at the root: `live_lock` (one live process per venue account), `shutdown` (the
// bounded teardown) and `stop` (one stop flag, many triggers). `halt` is the HALT sentinel's FILE
// half (the path ladder, the report, the declared project): it came in from `vike-tradehub-core`
// so that BOTH daemons (the tradehub and the gatewayhub) declare the one project from their boot.
// `disk_floor` is the free-space floor every daemon's OPTIONAL writers ask before they write, and the one
// statvfs site.
pub mod descriptors;
pub mod disk_floor;
pub mod fence;
pub mod halt;
pub mod live_lock;
pub mod shutdown;
pub mod stop;

mod boot_anchor;
mod refusals;
mod spec;

pub use boot_anchor::{boot_ceilings, journal_boot_settings};
pub use spec::{
    BootSpec, Booted, Credentials, DeviceKeyRead, Disclosure, Fence, FenceSpec, HubKeyRead,
    Identity, LogHome, OwnKeys, RemovedEnv, SettingsLoad,
};

use std::collections::HashMap;

use refusals::seal_gate;
use vike_config::Settings;

/// `$VIKE_SETTINGS_DIR`, spelled as a LITERAL rather than through `vike_secrets::SETTINGS_DIR_ENV`.
///
/// `vike_model::scan`'s map-lookup sweep resolves constants CRATE-wide, so an IMPORTED one would make
/// this read invisible to the settings registry — and a declared read is the point.
fn settings_dir_override(env: &HashMap<String, String>) -> Option<String> {
    env.get("VIKE_SETTINGS_DIR").map(|s| s.trim()).filter(|s| !s.is_empty()).map(str::to_string)
}

/// `$VIKE_LOG_DIR`, spelled as a LITERAL for [`settings_dir_override`]'s reason: the logger's own bootstrap directory,
/// which `vike_log::init` honours above every other rung, so a daemon's fence must grant it (row 1.3). Read for the
/// fence alone; the logger reads its own.
fn log_dir_override(env: &HashMap<String, String>) -> Option<std::path::PathBuf> {
    env.get("VIKE_LOG_DIR")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
}

/// `$VIKE_NO_LIVE_KEYS`, read ONCE, spelled as a LITERAL for the reason [`settings_dir_override`]
/// gives (the settings registry sees a read only through its literal). It is
/// `vike_secrets::NO_LIVE_KEYS_ENV`; `the_scope_variable_is_spelled_as_the_store_spells_it` pins
/// the two equal. The value is handed to `vike_secrets::CredentialScope::parse` UNTRIMMED: the
/// parse is strict, and a padded word is refused rather than guessed at.
fn no_live_keys(env: &HashMap<String, String>) -> Option<&str> {
    env.get("VIKE_NO_LIVE_KEYS").map(String::as_str)
}

/// **Run the startup sequence.** Returns the value the binary holds, or the one message it prints
/// to stderr before exiting.
///
/// The error strings are the roots' own, verbatim: `refuse_removed_env`'s operator-facing block,
/// `vike_secrets::CredentialScopeError`'s sentence for a `VIKE_NO_LIVE_KEYS` that is neither `true` nor
/// `false`, and `"settings could not be loaded: {e}"` for a settings store that holds an invalid row. A
/// caller prefixes its own binary name.
///
/// Logs nothing, prints nothing, and touches no global state — see this module's doc.
pub fn boot(spec: &BootSpec<'_>) -> Result<Booted, String> {
    // 0. No descriptor this process INHERITED reaches a child it starts: each one above stderr is marked
    //    close-on-exec (`descriptors`' doc; the owner, 2026-11-14), first, before anything starts a thread.
    let inherited_descriptors_marked = descriptors::mark_inherited_close_on_exec();

    // 1. A stale RISK CEILING stops the process before it does anything at all.
    if let RemovedEnv::Refuse = spec.removed_env {
        vike_config::refuse_removed_env(spec.env)?;
    }

    // 2. THE settings directory, resolved ONCE for this whole process: `$VIKE_SETTINGS_DIR` names
    //    it outright and wins, otherwise the walk answers; `None` means NEITHER rung answered, a
    //    legitimate answer the disclosure states. ⚠ `_for`, not `_from`: the working directory is
    //    an `Option` all the way in, because only the WALK needs somewhere to start, so a process
    //    with no readable working directory still honours a NAMED directory. That law is spelled
    //    once, in `vike_secrets::project_settings_dir_for`, which the credential store's resolver
    //    shares, so the settings directory and the store inside it cannot answer differently.
    let override_dir = settings_dir_override(spec.env);
    let settings_dir = vike_secrets::project_settings_dir_for(override_dir.as_deref(), spec.cwd);

    // 3. THE credential store, opened ONCE over step 2's directory, under the scope the process
    //    declared. A scope word outside `true`/`false` REFUSES the boot: a process told to hold no
    //    live key that misread the switch as unset would hold every one. The handle performs no
    //    I/O; `Credentials::Read` reads the whole map through it (logging nothing — the findings
    //    ride on the answer), and an unreadable store degrades to the empty answer that says so.
    //    The `NoVenueKeys` scope is NOT parsed from anything: it is the root's own `Credentials`
    //    arm (`Credentials::ReadNoVenueKeys`, `::DeferredNoVenueKeys`), chosen in code, so no
    //    environment word can select it or lift it (decision 0111). The strict `VIKE_NO_LIVE_KEYS`
    //    parse above still runs for such a root, so a malformed word refuses its boot as it
    //    refuses every other; the stricter scope then simply wins.
    let parsed =
        vike_secrets::CredentialScope::parse(no_live_keys(spec.env)).map_err(|e| e.to_string())?;
    let scope = if spec.credentials.no_venue_keys() {
        vike_secrets::CredentialScope::NoVenueKeys
    } else {
        parsed
    };
    let mut store = vike_secrets::CredentialStore::open(
        settings_dir.clone().map(vike_secrets::StoreLocation::new),
        scope,
    );
    // A `NoVenueKeys` root's deployment names, read from `keys.db` ONCE and held, BEFORE the map read (so the
    // tradehub's boot map carries its pager) and before any fence, fenced or not, so the `config.daemon_fence` row
    // never changes which value a daemon uses. A failed read is held too: every later read of those names says it.
    let deployment_keys = vike_secrets::CredentialKeyScope::of(
        spec.credentials.deployment_keys().iter().flat_map(|names| names.iter().copied()),
    );
    if !deployment_keys.is_empty() {
        let read = store.deployment_keys(&deployment_keys);
        store.hold_deployment_keys(&deployment_keys, read);
    }
    let credentials = spec.credentials.reads_map().then(|| {
        store.read_all().unwrap_or_else(|e| vike_secrets::CredentialRead::unreadable(scope, &e))
    });

    // 4. ONE settings directory, ONE loader. The settings DATABASE is read here, once and
    //    read-only (`vike_secrets::read_settings_in` opens by flag and never creates), over step
    //    2's directory; `vike_config::StoreLayer::of` is the ONE mapping from that read to the arm
    //    both `load_with_source` and step 6 are handed. Two dispositions, deliberately split: a
    //    store that will not OPEN is a mark on `Settings::store_refusal` plus a warning, never a
    //    refusal here; a store that opens and holds an INVALID row is a hard refusal NAMING THE
    //    KEY, because a store that says something illegal is one somebody edited and believes in.
    //    The read sits behind the same `match spec.settings` as the load, so `SettingsLoad::Skip`
    //    probes no store.
    let store_read = match spec.settings {
        SettingsLoad::Load | SettingsLoad::LoadAndRefuseUnsoundSeal => {
            settings_dir.as_deref().map(vike_secrets::read_settings_in)
        }
        SettingsLoad::Skip(_) => None,
    };
    // ⚠ ONE store state is a refusal here, not a mark: a split store that LOST its `settings.db`
    // (`vike_secrets::StoreErrorKind::SettingsDbMissing`), or both its files (`SplitStoreLost`). Every row this root
    // would run on (settings, accounts, `policy.*`) is gone from the disk, and its defaults standing in would run an
    // account set nobody wrote.
    if let Some(Err(missing)) = &store_read
        && matches!(
            missing.kind,
            vike_secrets::StoreErrorKind::SettingsDbMissing
                | vike_secrets::StoreErrorKind::SplitStoreLost { .. }
        )
    {
        return Err(missing.to_string());
    }
    let mut store_refusal = String::new();
    let source = vike_config::StoreLayer::of(store_read.as_ref(), &mut store_refusal);

    let settings = match spec.settings {
        SettingsLoad::Load | SettingsLoad::LoadAndRefuseUnsoundSeal => {
            let settings = vike_config::load_with_source(
                settings_dir.as_deref(),
                source,
                &vike_config::CliOverrides::default(),
            )
            .map_err(|e| format!("settings could not be loaded: {e}"))?;
            // ⚠ The refusal is HERE and not inside `load_with_source`, deliberately: the loader is
            // shared by every root including the repair verbs, which must keep running. The LOADER
            // marks; the ROOT decides. See `SettingsLoad::LoadAndRefuseUnsoundSeal` for why exactly
            // one disposition refuses.
            seal_gate(
                matches!(spec.settings, SettingsLoad::LoadAndRefuseUnsoundSeal),
                settings.seal_refusal.as_deref(),
            )?;
            settings
        }
        SettingsLoad::Skip(_) => Settings::default(),
    };

    // 5. The PROGRAM-WRITTEN paths, all derived from the directory resolved at step 2 rather than
    //    from a second walk, which would not honour the same override.
    let state_dir = settings_dir.as_ref().map(|dir| dir.join(vike_paths::state_path::STATE_SUBDIR));
    let log_home = match spec.log_home {
        LogHome::UnderSettings => {
            state_dir.as_ref().map(|dir| dir.join(vike_paths::state_path::LOGS_SUBDIR))
        }
        LogHome::Elsewhere(_) => None,
    };

    // 6. The disclosure, as LINES. Never printed here: a binary whose stdout is a protocol decides
    //    where they go, and there is no subscriber yet in any case.
    let boot_lines = match spec.disclosure {
        // Given step 2's OWN answer and step 4's OWN store arm, never a fresh walk and never a
        // second read — the disclosure must not be able to describe a directory this process did
        // not load from, nor a SOURCE it did not resolve from.
        Disclosure::Render => vike_config::boot_lines(settings_dir.as_deref(), source),
        Disclosure::Skip(_) => Vec::new(),
    };

    // 7. THE FENCE, last (row 1.3): the keys this daemon signs with are read from `keys.db` ONCE, here, then the
    //    fence closes over the whole process, which runs one thread until this returns. Every step above has read
    //    what it reads; nothing below this line opens a file.
    let (store, device_key, fence) = match &spec.fence {
        Fence::None(why) => (store, None, fence::FenceState::NotDeclared(why)),
        // The rollout switch (`config.daemon_fence`): a daemon the box's row does not name reads nothing and closes
        // nothing, as before the fence existed; its root logs the rules it would apply.
        Fence::Daemon(own) if !fence::enabled(own.daemon, &settings) => {
            let mut extras = own.extras.clone();
            extras.write.extend(log_dir_override(spec.env));
            let would = fence::would_apply(own.daemon, settings_dir.as_deref(), &settings, &extras);
            (store, None, fence::FenceState::Off(would))
        }
        Fence::Daemon(own) => {
            let device_key = read_device_key(own.keys.device, settings_dir.as_deref());
            let mut store = store;
            // A store that will not answer keeps the plain handle. A whole-store fault fails a device-key read above
            // too, which the root says (`crates/vike-client/src/resolved.rs`'s `own_device_key`); a root that reads
            // its hub keys itself says its own read's fault. Quiet: a fault of the `hub_key` table alone in a root
            // that dials through `vike_client`'s keyrings, whose probe after this boot opens no database.
            if let HubKeyRead::Family(family) = own.keys.hub
                && let Ok(read) = store.hub_keys(family)
            {
                store.hold_hub_keys(read);
            }
            let mut extras = own.extras.clone();
            extras.write.extend(log_dir_override(spec.env));
            let state = fence::close(own.daemon, settings_dir.as_deref(), &settings, &extras)
                .map_err(|refused| refused.to_string())?;
            (store, device_key, state)
        }
    };

    Ok(Booted {
        settings,
        settings_dir,
        settings_dir_override: override_dir,
        state_dir,
        store,
        credentials,
        log_home,
        identity_line: vike_buildinfo::version_line(spec.identity.name),
        boot_lines,
        inherited_descriptors_marked,
        device_key,
        fence,
    })
}

/// Step 4a's device-key half: the row `read` names, `None` when it names none. No settings directory is no row.
fn read_device_key(
    read: DeviceKeyRead,
    settings_dir: Option<&std::path::Path>,
) -> Option<Result<Option<vike_secrets::access::DeviceKeyRow>, vike_secrets::StoreError>> {
    use vike_secrets::access::{device_key_load, device_key_named};
    let Some(dir) = settings_dir else {
        return (!matches!(read, DeviceKeyRead::None(_))).then_some(Ok(None));
    };
    match read {
        DeviceKeyRead::None(_) => None,
        DeviceKeyRead::BoxOwn => Some(device_key_load(dir)),
        DeviceKeyRead::Named { person, device } => Some(device_key_named(dir, person, device)),
        DeviceKeyRead::NamedElseBoxOwn { person, device } => {
            Some(device_key_named(dir, person, device).and_then(|named| match named {
                Some(row) => Ok(Some(row)),
                None => device_key_load(dir),
            }))
        }
    }
}

#[cfg(test)]
mod lib_tests;
