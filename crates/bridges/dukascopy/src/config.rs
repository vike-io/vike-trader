//! Dukascopy JForex login config, read from ONE account's credentials, **plus the three runtime
//! facts the sidecar is spawned with** ([`DukascopyTools`]): the JVM, the jar, and the `user.home`
//! that JVM is given.
//!
//! Dukascopy has no HMAC/token REST auth — its trading API is JForex (login/password/server). The
//! login is the started account's `LOGIN` / `PASSWORD` FIELDS (decision 0156 item 6: a credential
//! belongs to its account and is read by field, never by a composed name — the fields are
//! `crates/vike-venues/src/credential_schema.rs`'s dukascopy row); WHICH account is its `account`
//! row's, `crate::account::pick`'s business. The owner's two demo accounts are two rows at tier `demo`
//! with two labels. Absent login/password → `None` (the live gate). The password never reaches
//! Debug/Display.
//!
//! # Why the TOOL paths live here rather than in `execution/mod.rs`
//!
//! Everything in this module is a PURE parser over a map the caller supplies — the shape
//! `crates/vike-ops/tests/settings_secrets/settings_registry.rs` calls `Layer::Injected` and names as the target
//! state ("libraries take configuration as parameters; only binaries read the process
//! environment"). [`resolve_dukascopy_tools`] is that shape applied to the jar and the JVM, and it
//! is the whole of the fix for the defect `execution/mod.rs`'s module doc used to describe: those two paths
//! were resolved by the library itself, through `concat!(env!("CARGO_MANIFEST_DIR"), …)` — the tree
//! the binary was COMPILED in, which a deployed binary does not have. Both were
//! `Layer::Library` rows in `vike_config::settings::SETTINGS`; they are `Layer::Injected` rows now,
//! and the `LIBRARY_PIN` ratchet shrank by two.
//!
//! The caller supplies the environment map AND the two already-resolved project directories —
//! `<project>/bin` ([`vike_paths::state_path::project_bin_dir_from`]) and
//! `<project>/settings/state` ([`vike_paths::state_path::project_state_dir_from`]). This module
//! performs no walk, reads no environment and probes the filesystem only where it must (an
//! existence test is the difference between a `JAVA_HOME` that names a JVM and one that names a
//! stale directory).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use vike_model::secret::Secret;
use vike_paths::state_path::PROJECT_BIN_DIR;
use vike_secrets::account_credentials::AccountCredentials;
use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType};

/// The account's JForex login field — required.
const LOGIN: &str = "LOGIN";

/// The account's JForex password field — required, and never printed.
const PASSWORD: &str = "PASSWORD";

/// JForex session parameters for one account. The password is a [`Secret`]: `Debug` prints it
/// redacted, and is written by hand because [`DukascopyConfig::fx_clock`] is a clock with none.
#[derive(Clone)]
pub struct DukascopyConfig {
    pub login: String,
    pub password: Secret<String>,
    /// The JNLP the sidecar logs in through (`DUKASCOPY_JNLP`): the `dukascopy demo login rest jnlp`
    /// address row ([`load_dukascopy_config_from`]).
    pub server: String,
    /// The symbol the engine is MOUNTED on, which decides whether the sidecar's `ready` balance is sent to
    /// the engine as a wallet frame (`crate::account::ready_balance`: only when the mount is quoted in USD and the
    /// sidecar states USD). Not a credential and not read from the store: `crate::adapter`'s `start_with`
    /// sets it from the start's symbol, and `None` (a tool, a test, a smoke) sends no frame.
    pub ledger_mount: Option<String>,
    /// **The FX login gate's clock** (owner ruling 2026-11-13): a sidecar restart (a JForex login) that would fall
    /// while the FX market is closed at its time waits ONCE for the open. `crate::adapter`'s `start_with` sets it
    /// (`AdapterInputs::fx_clock`); `None` (a tool, a test, a smoke) is no gate.
    pub fx_clock: Option<std::sync::Arc<dyn vike_model::Clock + Send + Sync>>,
    /// **The account's order-key table** (plan D's N5″-4): the one the gatewayhub keys this account's orders under
    /// (`AdapterInputs::order_sessions`), which the client keys its own books by and renders each id from where a line
    /// goes to the sidecar. `crate::adapter`'s `start_with` sets it; `None` (a tool, a test, a smoke) is a table of the
    /// client's own.
    pub order_sessions: Option<std::sync::Arc<vike_model::orders::client_id::OrderSessions>>,
    /// **The gatewayhub's lender of the grids this account's orders sign on** (`AdapterRequest::grids`, decision 0337
    /// item 4): the client puts each order's price, trigger and size on its symbol's lent grid before the sidecar is sent
    /// it. `crate::adapter`'s `start_with` sets it; `None` (a tool, a test, a smoke handed none) REFUSES every order.
    pub grids: Option<vike_bridge_core::grid_cell::GridLender>,
}

impl std::fmt::Debug for DukascopyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DukascopyConfig")
            .field("login", &self.login)
            .field("password", &self.password)
            .field("server", &self.server)
            .field("ledger_mount", &self.ledger_mount)
            .field("fx_clock", &self.fx_clock.is_some())
            .field("order_sessions", &self.order_sessions.is_some())
            .field("grids", &self.grids.is_some())
            .finish()
    }
}

/// Read Dukascopy config from ONE account's credentials and the venue's addresses. `None` when the
/// account's `LOGIN` or `PASSWORD` field is unset/blank (the live gate). The JNLP is not a
/// credential: it is the `dukascopy demo login rest jnlp` row of the `venue_url` table
/// (`settings.urls()`) — every dukascopy account this arm starts is a demo account and all share
/// the one row. The arm is demo-only, so the `live` JNLP row is read by nothing.
///
/// `Some(Err(reason))`: the login is whole and the JNLP is not usable — no row (the lookup's
/// refusal, which names the row), or a row that does not end in `.jnlp`. The sidecar would hand
/// such a value (commonly the web-platform LOGIN page) to `IClient.connect` and HANG there, so the
/// start refuses it by name instead. The arming probe reads only the `Some`: the login decides it.
pub fn load_dukascopy_config_from(
    credentials: &AccountCredentials<'_>,
    settings: &vike_secrets::venue_setting::VenueSettings,
) -> Option<Result<DukascopyConfig, String>> {
    let login = credentials.get(LOGIN)?.to_string();
    let password = Secret::new(credentials.get(PASSWORD)?.to_string());
    let jnlp = settings
        .urls()
        .url(UrlType::Demo, UrlChannel::Login, UrlProtocol::Rest, "jnlp")
        .map_err(|refusal| refusal.to_string())
        .and_then(|url| {
            if url.ends_with(".jnlp") {
                Ok(url.to_string())
            } else {
                Err(crate::refusals::RefusalDukascopyStart::JnlpNotAJnlp { url: url.to_string() }
                    .to_string())
            }
        });
    Some(jnlp.map(|server| DukascopyConfig {
        login,
        password,
        server,
        ledger_mount: None,
        fx_clock: None,
        order_sessions: None,
        grids: None,
    }))
}

/// The variable that names the sidecar jar OUTRIGHT, skipping the project rung: `JFOREX_BRIDGE_JAR`.
pub const JFOREX_BRIDGE_JAR_ENV: &str = "JFOREX_BRIDGE_JAR";

/// The variable that names the JVM's home directory: `JAVA_HOME`. Third-party/OS-owned, and
/// honoured before the project's own JRE for exactly that reason — an operator who set it means it.
pub const JAVA_HOME_ENV: &str = "JAVA_HOME";

/// `jforex` — the sidecar's directory under `<project>/bin`, holding [`BRIDGE_JAR_FILE`].
///
/// A directory rather than a loose jar, per [`PROJECT_BIN_DIR`]'s rule: every tool under `bin/`
/// owns a subdirectory, because a tool is a directory's worth of files even when only one of them
/// is executable.
pub const JFOREX_TOOL_DIR: &str = "jforex";

/// `jre` — the RUNTIME JVM's directory under `<project>/bin`, holding one unpacked Temurin image
/// (`bin/jre/jdk-<v>-jre/bin/java`).
///
/// ⚠ **A JRE, and deliberately not the JDK.** The split is by WHEN the image is needed, which is
/// the same rule that put this whole directory beside `settings/` instead of in `vendor/`: a JRE
/// merely RUNS the sidecar jar, so it is a RUNTIME artifact and must live where a deployed binary
/// can find it; the JDK exists for `javac` on a `--rebuild`, so it is BUILD-TIME and stays in the
/// checkout's `vendor/tools/`. `crates/bridges/dukascopy/scripts/provision-jforex.sh` writes each
/// image to its own root, and `crates/bridges/dukascopy/tests/jdk_pin_gate.rs`'s
/// `the_runtime_jre_and_the_buildtime_jdk_never_share_a_directory` holds them apart.
pub const JRE_TOOL_DIR: &str = "jre";

/// The sidecar jar's file name inside [`JFOREX_TOOL_DIR`].
pub const BRIDGE_JAR_FILE: &str = "jforex-bridge.jar";

/// `jforex` — the JVM `user.home` the sidecar is spawned with, under `<project>/settings/state`.
///
/// ⚠ **The same spelling as [`JFOREX_TOOL_DIR`] and deliberately NOT the same constant**: that one
/// is `<project>/bin/jforex`, the READ-ONLY tool directory the jar is installed into, and this one
/// is `<project>/settings/state/jforex`, a directory the JVM WRITES. They sit under different roots
/// with different write grants — `deploy/vike-tradehub.service`'s `ReadWritePaths=` names
/// `<project>/settings/state` and deliberately does not name the tool directory or the binary
/// beside it — so unifying them on the argument that the strings match would move a writable
/// directory into a read-only tree.
///
/// ⚠ **What lands here is `user.home`, NOT the JForex folder itself.** The SDK builds its own
/// folder BENEATH the home it is given (`com/dukascopy/login/utils/NetworkUtil`'s
/// `defaultJForexFolderPath`, whose constant pool holds `user.home` and
/// `"Cannot create the JForex directory."`), so the platform cache and `Strategies/` land in
/// `<project>/settings/state/jforex/JForex/`. The extra level is the price of the only lever the
/// bundled SDK offers — the `IClient` has a cache-directory setter and `Bridge.java` calls none.
pub const JFOREX_HOME_SUBDIR: &str = "jforex";

/// Platform java executable name.
const JAVA_EXE: &str = if cfg!(windows) { "java.exe" } else { "java" };

/// The three runtime facts `ExecutionClientDukascopy::spawn` needs, RESOLVED — never a rule the
/// exec client re-runs for itself.
///
/// Produced by [`resolve_dukascopy_tools`] and passed down as a parameter, so the only code that
/// decides where a jar, a JVM or the JVM's home lives is the composition root that already swept
/// the environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DukascopyTools {
    /// The program to spawn — an absolute path to a `java` executable, or the bare name `java`
    /// when the last rung (PATH lookup) is all that is left.
    pub java: String,
    /// The sidecar jar to run. Its existence is the caller's check, not this module's: a missing
    /// jar is the live gate (the account does not run), and the path is wanted in the log either way.
    pub bridge_jar: PathBuf,
    /// **The `user.home` the JVM is started with** — `<project>/settings/state/jforex`, spelled
    /// into `-Duser.home=` by `ExecutionClientDukascopy::spawn`. `None` means *do not override it*,
    /// which is the JVM's ordinary behaviour and is what a box with no project above its working
    /// directory gets; see [`resolve_dukascopy_tools`]' table for why that rung differs in KIND
    /// from the other two columns' last rungs.
    ///
    /// # Why this field exists at all
    ///
    /// The bundled JForex SDK writes its working directory (`.cache`, `Strategies`) to
    /// `$HOME/JForex` and nothing in `Bridge.java` says otherwise. MEASURED on the production box:
    /// `/home/<user>/JForex`, outside the project folder entirely. That is a latent defect in two
    /// deployments this venue is meant to run in:
    ///
    /// * `deploy/vike-tradehub.service` sets `ProtectHome=yes`, which makes `/home` INACCESSIBLE
    ///   inside the daemon's namespace rather than merely read-only — so the first armed Dukascopy
    ///   start under the daemon cannot create its working directory at all. It has not bitten
    ///   because that box's `account` table arms no dukascopy row and the venue does not run;
    /// * in a container `$HOME` may be `/` or unset, and the writable layer vanishes on the next
    ///   `docker run` — so the platform cache, whose first fetch is measured at over a minute
    ///   (`crates/bridges/dukascopy/src/execution/mod.rs`'s `READY_TIMEOUT` is sized for it), would be
    ///   re-downloaded on every start.
    ///
    /// `<project>/settings/state` is already inside that unit's `ReadWritePaths=`, so pointing the
    /// home there costs no sandbox widening whatsoever.
    ///
    /// ⚠ **It does NOT retire the one-sidecar-per-process refusal.**
    /// `crates/bridges/dukascopy/src/adapter.rs` declares the sidecar process-exclusive, and
    /// `crates/vike-gatewayhub/src/trade/adapters/exclusive.rs`'s `pick_holder` rations it, because two JVMs of one
    /// user share one platform cache; moving that cache moves it for both sidecars of one process,
    /// so they would still share it. What retires the refusal is the `IClient` cache setter,
    /// unchanged.
    pub jforex_home: Option<PathBuf>,
}

/// Resolve all three runtime facts from a caller-supplied environment map, an already-resolved
/// `<project>/bin` directory and an already-resolved `<project>/settings/state` directory.
///
/// PURE with respect to configuration: `env` is the caller's `std::env::vars()` sweep,
/// `project_bin` is [`vike_paths::state_path::project_bin_dir_from`]'s answer and `project_state`
/// is [`vike_paths::state_path::project_state_dir_from`]'s. Nothing here reads the process
/// environment or performs the project walk — that is the binary's job, and it is what makes a
/// deployed binary resolve the PROJECT's tools rather than the build tree's.
///
/// ⚠ **`project_state` is a SEPARATE parameter and must not be derived from `project_bin`.** The
/// two directories are siblings today, so `project_bin.parent().join("settings/state")` would
/// compute the right answer on an ordinary box and the WRONG one on any box setting
/// `$VIKE_SETTINGS_DIR` — that variable moves `settings/` (and the state under it) without moving
/// `bin/`, which is precisely the split `project_bin_dir_from` and `project_state_dir_from` exist
/// to keep honest. Two resolvers, two parameters, one walk each.
///
/// # The three ladders
///
/// | | jar | JVM | JForex home |
/// |---|---|---|---|
/// | 1 | [`JFOREX_BRIDGE_JAR_ENV`] | [`JAVA_HOME_ENV`]`/bin/java`, when that file EXISTS | — no variable; see below |
/// | 2 | `<project>/bin/jforex/jforex-bridge.jar`, when it EXISTS | highest-sorting `<project>/bin/jre/*/bin/java` | `<project>/settings/state/jforex` |
/// | 2b | `<root>/jforex/jforex-bridge.jar`, when it EXISTS | highest-sorting `<root>/jforex/jre/*/bin/java` | — |
/// | 3 | rung 2's path (CWD-relative when no project was found) | `java`, from `PATH` | `None` — the JVM keeps its own `user.home` |
///
/// Rung 2b is the INSTALL ROOT the running executable sits in (`<root>/bin/<exe>`, `install_root` below): the image
/// carries the jar and its unpacked JRE at `/opt/vike/jforex` and they are read there, in place, with no copy into the
/// project (the owner's ruling of 2026-12-27). It comes AFTER the project, so a box whose project holds its own tools
/// (the CI box, every deployed box) resolves exactly what it did before; it is derived from the executable as
/// `crates/bridges/fxcm/src/transport/loader.rs`'s ladder derives its `lib/`, never a spelled `/opt/vike`.
///
/// Rung 2 is what replaced the compile-time `vendor/` fallbacks, and rung 3 is a genuine last
/// resort rather than a tidy default — with no project above the working directory there is no
/// better answer, and rung 1 names the artifact outright for anyone in that position. (Same shape,
/// and the same argument, as `crates/vike-research/src/bin/research.rs`'s `default_lightgbm` —
/// a DELETED binary, gone with the research crate, so the citation is the evidence for the shape
/// rather than a file to go and read; it is filed in `crates/vike-ops/tests/docs/citation_gate/dead_paths.rs`'s
/// `DEAD_PATH_EXCEPTIONS`.)
///
/// ⚠ **The home column's rung 3 is a DIFFERENT KIND of answer from the other two, and that is the
/// point.** A jar path and a program name are REQUIRED — there is no spawning without them, so the
/// last rung has to produce something even when it is a guess. The home is an OVERRIDE of a
/// default the JVM already has, and on a box with no project above the working directory the
/// pre-existing `$HOME/JForex` is not broken: that box is a developer's, not the sandboxed daemon
/// or the container this override exists for. So the honest last rung is to decide nothing and
/// leave `user.home` alone, which is what `None` means and what
/// `crates/bridges/dukascopy/src/execution/mod.rs`'s `jvm_args` implements by emitting no flag at all.
///
/// ⚠ **The home column has NO environment rung either**, and adding one would need an argument
/// [`vike_paths::state_path::PROJECT_BIN_DIR`]'s own doc already makes for the directory above it:
/// a variable is warranted when the artifact has no other override, and this one moves with
/// `$VIKE_SETTINGS_DIR` like every other path under `settings/`. A second way to say one thing
/// would then need a documented precedence between the two.
///
/// ⚠ **Nothing here CREATES the home**, exactly as nothing here creates the jar or the JRE — this
/// module resolves and probes, and existence is the caller's live gate. The SDK's own
/// `"Cannot create the JForex directory."` path is what makes the directory on a real run.
///
/// ⚠ **A blank value is IGNORED rather than honoured**, the rule every `_from` resolver in
/// [`vike_paths::state_path`] follows: an empty `Environment=JFOREX_BRIDGE_JAR=` line would
/// otherwise resolve the jar to `""`, and the venue would degrade to paper reporting a path that
/// names nothing. `JAVA_HOME` already had this guard; the jar did not.
///
/// ⚠ **`JAVA_HOME` must actually CONTAIN a JVM to win.** A set-but-stale value falls through to
/// the project's own JRE instead of failing the spawn — preserved verbatim from the resolution
/// this replaced, because a leftover `JAVA_HOME` on a dev box is common and is not a decision.
pub fn resolve_dukascopy_tools(
    env: &HashMap<String, String>,
    project_bin: Option<&Path>,
    project_state: Option<&Path>,
) -> DukascopyTools {
    let root = install_root();
    DukascopyTools {
        java: resolve_java(env, project_bin, root.as_deref()),
        bridge_jar: resolve_bridge_jar(env, project_bin, root.as_deref()),
        jforex_home: resolve_jforex_home(project_state),
    }
}

/// `<root>` of the running executable `<root>/bin/<exe>`: rung 2b of [`resolve_dukascopy_tools`]' table.
fn install_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.parent()?.parent().map(Path::to_path_buf)
}

/// [`resolve_dukascopy_tools`]' JForex-home ladder — see its table.
///
/// One rung and a refusal, which is why it reads as a `map`: the answer is under the STATE
/// directory or there is no answer to give. It performs no filesystem probe because there is
/// nothing to choose between — unlike the JVM ladder, where an existence test is the difference
/// between a `JAVA_HOME` naming a JVM and one naming a stale directory.
fn resolve_jforex_home(project_state: Option<&Path>) -> Option<PathBuf> {
    project_state.map(|state| state.join(JFOREX_HOME_SUBDIR))
}

/// [`resolve_dukascopy_tools`]' jar ladder — see its table. `install_root` is rung 2b's [`install_root`].
fn resolve_bridge_jar(
    env: &HashMap<String, String>,
    project_bin: Option<&Path>,
    install_root: Option<&Path>,
) -> PathBuf {
    if let Some(named) = non_blank(env.get(JFOREX_BRIDGE_JAR_ENV)) {
        return PathBuf::from(named);
    }
    let bin = project_bin.map_or_else(|| PathBuf::from(PROJECT_BIN_DIR), Path::to_path_buf);
    let project = bin.join(JFOREX_TOOL_DIR).join(BRIDGE_JAR_FILE);
    if project.is_file() {
        return project;
    }
    install_root
        .map(|root| root.join(JFOREX_TOOL_DIR).join(BRIDGE_JAR_FILE))
        .filter(|image| image.is_file())
        .unwrap_or(project)
}

/// [`resolve_dukascopy_tools`]' JVM ladder — see its table. `install_root` is rung 2b's [`install_root`].
fn resolve_java(
    env: &HashMap<String, String>,
    project_bin: Option<&Path>,
    install_root: Option<&Path>,
) -> String {
    if let Some(home) = non_blank(env.get(JAVA_HOME_ENV)) {
        let exe = PathBuf::from(home).join("bin").join(JAVA_EXE);
        if exe.is_file() {
            return exe.display().to_string();
        }
    }
    if let Some(jre) = project_bin.and_then(|bin| java_under(&bin.join(JRE_TOOL_DIR))) {
        return jre;
    }
    if let Some(jre) =
        install_root.and_then(|root| java_under(&root.join(JFOREX_TOOL_DIR).join(JRE_TOOL_DIR)))
    {
        return jre;
    }
    // The bare name, NOT `JAVA_EXE`: `std::process::Command` appends the platform suffix itself,
    // and this rung is a PATH lookup rather than a path.
    "java".to_string()
}

/// A map value, trimmed, or `None` when unset, empty or whitespace-only.
///
/// Takes the ALREADY-LOOKED-UP value rather than the map and a key, deliberately: that keeps each
/// `.get(CONST)` at the call site, where `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s
/// `find_lookup_sites` can resolve the constant and PROVE the read is a map lookup. A key handed to
/// a helper has no call syntax to anchor on and lands in that gate's measured blind spot instead —
/// a spelling choice worth two lines, since these two rows are exactly the ones that just left the
/// `LIBRARY_PIN` work-list and the claim is that they are now injected.
fn non_blank(value: Option<&String>) -> Option<&str> {
    value.map(|v| v.trim()).filter(|v| !v.is_empty())
}

/// Highest-sorting `<dir>/*/bin/java` (e.g. `bin/jre/jdk-17.0.19+10-jre/bin/java`).
///
/// One level of nesting, because Temurin unpacks into a versioned directory. Highest-sorting so a
/// second image left by a version bump is preferred over the one it replaced.
///
/// ⚠ The image-mixing incident this workspace paid for once (`provision-jforex.sh`'s `find_java`)
/// cannot recur HERE: a JDK sorts before its own `-jre` sibling, but only JREs are ever written
/// under [`JRE_TOOL_DIR`] — the JDK lives in the checkout's `vendor/tools/`, which this sweep
/// cannot see at all.
fn java_under(dir: &Path) -> Option<String> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path().join("bin").join(JAVA_EXE))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop().map(|p| p.display().to_string())
}

#[path = "config_tests.rs"]
#[cfg(test)]
mod config_tests;
