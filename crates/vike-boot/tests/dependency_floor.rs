//! **This crate may not acquire a tree.** The whole point of hoisting the startup sequence is that
//! the composition roots share one order; the whole risk is that they thereby share one another's
//! dependencies.
//!
//! # The two failures this gate is made of, both real
//!
//! 1. ONE normal dependency edge from `vike-tradehub` (the headless daemon on the box that signs
//!    real orders) to `vike-app-core` dragged the ENTIRE egui widget stack into that daemon, for
//!    THREE pure modules. `crates/vike-ops/Cargo.toml` exists because of it, and
//!    `crates/vike-ops/tests/architecture/layer_gate.rs` is the gate that came out of it. That gate checks
//!    DIRECTION; it cannot check WEIGHT — rank 25 permits an edge to rank 20 no matter what rank 20
//!    links.
//! 2. `vike-trader` is deliberately DataFusion-free AND transport-free and rides the FAST CI lane. The
//!    credential loaders the roots called lived in the crate that OWNS the ureq/tungstenite/rustls
//!    stack, and the obvious way to write `vike-boot` put that one edge between `vike-trader` and all of
//!    it. `crates/vike-secrets` exists (nothing above rank 10 but the change journal at 12, and one
//!    external crate) precisely so the store can be reached without it — which is why, since
//!    decision 0135 moved the loaders down into it, `vike-boot` OPENS the store itself
//!    (`Booted::store`, `vike_secrets::CredentialStore`) and the closure below gained nothing for it.
//!
//!    ⚠ That parenthesis states a RANK rather than an edge list, because an edge list expired twice
//!    (`rusqlite`, see [`FLOOR_EXCEPTIONS`]; `vike-model`, already in [`VIKE_CLOSURE`]) and the rank
//!    is machine-checked by `crates/vike-ops/tests/architecture/layer_gate/tiers.rs`'s
//!    `every_tier_15_crate_names_nothing_above_the_vocabulary`; what holds through both is that the
//!    crate carries no transport, no TLS stack and no query engine. The edges above rank 10, to
//!    `vike-change-journal` and `vike-venues` (both 12, in [`VIKE_CLOSURE`] too), are that gate's one declared
//!    `TIER_15_EXCEPTIONS` row; its floor edges are `vike-model`, `vike-utility` and `vike-paths`.
//!
//! A third, measured rather than argued: a `vike-log` edge would add dozens of packages to
//! `vike-trader` (`crates/vike-boot/Cargo.toml` carries the measurement). That is why this crate
//! returns a log HOME and the binary calls `vike_log::init`.
//!
//! # The mechanism
//!
//! Text-only over the real `Cargo.toml` files — the same shape as
//! `crates/vike-ops/tests/architecture/layer_gate.rs`, `crates/vike-buildinfo/tests/identity_adoption.rs` and
//! `crates/vike-ops/tests/settings_secrets/settings_registry.rs`, and the only kind of gate that has held in this
//! repo. No cargo invocation, no new dependency.
//!
//! Two assertions, and they are different questions:
//!
//! * [`the_vike_closure_is_exactly_the_pinned_set`] — the transitive `vike-*` NORMAL closure of this
//!   crate is EXACTLY [`VIKE_CLOSURE`]. An addition is the layering question; a removal is a win
//!   that has to be recorded so the pin keeps meaning what it says.
//! * [`no_crate_in_the_closure_declares_a_heavy_dependency`] — no crate in that closure declares an
//!   external dependency outside [`EXTERNAL_FLOOR`] (or its one declared [`FLOOR_EXCEPTIONS`] row).
//!   This is what makes the first assertion worth anything: a closure of light crates is only light
//!   while every one of them stays light, and the way a transport stack actually arrives is
//!   `vike-config` growing a `ureq`.
//!
//! …and one more, guarding the second assertion's escape hatch:
//!
//! * [`every_floor_exception_is_still_declared`] — every [`FLOOR_EXCEPTIONS`] row still names a
//!   real edge. The exception table is how ONE named crate carries ONE named dependency that fails
//!   [`EXTERNAL_FLOOR`]'s admission criterion, WITHOUT that criterion being rewritten to fit it —
//!   because rewriting it is what turns a floor into a ban list. An unused row fails like every
//!   other pin in this tree: it is a standing permission nobody argued for.
//!
//! # The declared limitation
//!
//! It sees DECLARED dependencies, not the resolved graph: `serde` pulls `serde_core`, and this gate
//! will never know. That is fine for what it is for — every crate this exists to keep out
//! (`ureq`, `tungstenite`, `rustls`, `tracing-subscriber`, `datafusion`, `eframe`) has to be
//! DECLARED by somebody in the closure to arrive at all. The resolved-tree question is
//! `cargo tree -p vike-trader -e normal`, which `scripts/ci_feature_suite.sh`'s `light-consumers` arm
//! runs as a CI-lane check and which is deliberately not re-implemented here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The transitive `vike-*` NORMAL dependency closure of `vike-boot`, this crate included. Each
/// other member is in it for one reason:
///
/// * `vike-buildinfo` — the identity line; it declares no dependency at all.
/// * `vike-change-journal` — the `boot_settings` anchor this crate writes
///   (`crates/vike-boot/src/boot_anchor.rs`), and the journal `vike-secrets`' writers record into.
///   It was `vike-secrets`' own module until it moved out whole; it declares `vike-model`,
///   `vike-utility`, `serde` and `serde_json`, all already in this closure, so the move added no
///   external crate here.
/// * `vike-config` — the settings model and the refusals this crate sequences.
/// * `vike-marketdata` — never named here: it arrives beneath `vike-model`
///   (`docs/decisions/0067-the-market-data-vocabulary-leaves-the-model.md`), and `vike-config` names it for the bar
///   intervals of its `config.datahub_renew` grammar; it declares only `serde` (and `schemars`, behind its
///   off-by-default `ws-schema`).
/// * `vike-model` — the domain vocabulary `vike-config` and `vike-secrets` name, and this crate for the
///   account key the live lock takes (`vike_model::accounts::account_keys::AccountRef`).
/// * `vike-paths` — the `state/logs` sub-directory names (`vike_paths::state_path`), std-only and
///   declaring nothing; it was `vike-model`'s `paths/` until the split, and `vike-model`,
///   `vike-config` and `vike-secrets` name it too.
/// * `vike-secrets` — the project walk, the settings-database read and the credential store this
///   crate opens (`Booted::store`, a `vike_secrets::CredentialStore`): `vike-model`
///   (`docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md`) plus the helper
///   floor `vike-utility`, the project layout `vike-paths` and the change journal
///   `vike-change-journal` and the per-venue tables `vike-venues` (decision 0162; the credential key names and
///   `venue_fields`; both in its one tier-15 exception row), and one external crate ([`FLOOR_EXCEPTIONS`]).
/// * `vike-venues` — the per-venue tables, named by `vike-secrets` (above) and by `vike-config`; it declares
///   `vike-model` and `serde`, both already in this closure and in [`EXTERNAL_FLOOR`].
/// * `vike-errors` — never named here: the error kit every catalog crate links (`vike-utility`, `vike-model`,
///   `vike-config`; decision 0319); it declares no `vike-*` crate and only `serde` (and `schemars`, behind its
///   off-by-default `ws-schema`), both already in [`EXTERNAL_FLOOR`].
/// * `vike-math` — never named here: it arrives beneath `vike-model` (decision 0294's formula floor,
///   `layer = 2`) and declares only `libm`, already in [`EXTERNAL_FLOOR`].
/// * `vike-utility` — never named here: it arrives beneath `vike-model` (decision 0141's helper floor,
///   `layer = 3`) and declares only OPTIONAL dependencies, each behind an off-by-default feature:
///   `clap` (`cli`), `serde`, `flate2` (`zip`), `core_affinity` with `tracing` (`affinity`; the
///   first is its one [`FLOOR_EXCEPTIONS`] row) and `schemars` (`ws-schema`).
const VIKE_CLOSURE: &[&str] = &[
    "vike-boot",
    "vike-buildinfo",
    "vike-change-journal",
    "vike-config",
    "vike-errors",
    "vike-marketdata",
    "vike-math",
    "vike-model",
    "vike-paths",
    "vike-sandbox",
    "vike-secrets",
    "vike-utility",
    "vike-venues",
];

/// Every EXTERNAL crate any member of [`VIKE_CLOSURE`] is allowed to declare as a normal
/// dependency.
///
/// Deliberately a floor rather than a ban list. A ban list only stops the crates somebody thought
/// of; this stops the one nobody thought of, which is the shape the failure actually takes — the
/// egui stack arrived through a dependency nobody was looking at either.
///
/// Every entry is a pure-Rust, no-native-code, no-I/O crate. Adding one costs a line here and an
/// argument in the PR; adding `ureq`, `tungstenite`, `rustls`, `tracing-subscriber`, `datafusion`
/// or `eframe` is what this refuses.
const EXTERNAL_FLOOR: &[&str] = &[
    "arrayvec", // vike-model: `OrderClientId`'s inline 32-byte form; pure Rust, no native code, no I/O, no dependencies of its own
    "clap", // vike-utility: the command-line reader behind its OFF-by-default `cli` feature (decision 0155); pure Rust, no native code, no I/O of its own as configured (no `env`, no `color`), and it reaches every composition root on purpose: every program reads its argv through it
    "compact_str", // vike-model: the small-string Event ids
    "flate2", // vike-utility: the deflate codec and CRC-32 of `vike_utility::zip`, behind its OFF-by-default `zip` feature (decision 0306, verdict 3); pure Rust through the workspace pin's miniz_oxide backend, no native code, no I/O of its own (it codes byte slices and `std::io` streams the caller hands it)
    "indexmap", // vike-model: insertion-ordered maps (f64 sum order is load-bearing)
    "libm",   // vike-math and vike-model: erf/exp, no libc dependency
    "rmp-serde", // vike-model: `StrategyState`, a strategy's state as named msgpack across ABI 15 (decision 0281); pure Rust, no native code, no I/O (it encodes into and decodes from byte slices)
    "schemars", // vike-model: the `JsonSchema` derive on `ReplayKind`, behind its OFF-by-default `profile-schema` feature, which only `vike-backtest`'s schema export turns on (owner ruling 8, 2026-11-11); and vike-model, vike-marketdata, vike-errors and vike-utility: the derives on the research hubs' wire types, behind their OFF-by-default `ws-schema` feature, which only the two hub clients' own `ws-schema` turns on (the research-cloud plan's row 10.6); pure Rust, no native code, no I/O, and no shipped build enables it
    "serde",    // the data and row models
    "serde_json", // vike-model, and vike-change-journal (the change journal's JSON line)
    "toml",     // vike-config: the row value model, and a run profile's `[risk]` table
    "tracing", // vike-secrets, and vike-boot's `halt` report: the logging facade (macros only, no subscriber, no I/O of its own)
];

/// The DECLARED exceptions to [`EXTERNAL_FLOOR`], as `(krate, dependency, reason)` — a dependency ONE
/// named closure member may declare, which every other member still cannot.
///
/// # Why this exists rather than one more `EXTERNAL_FLOOR` row
///
/// [`EXTERNAL_FLOOR`]'s doc states the ADMISSION CRITERION — *"Every entry is a pure-Rust,
/// no-native-code, no-I/O crate"* — and that sentence is the whole of its value: it is what makes
/// the list a FLOOR rather than a ban list, and a floor *"stops the one nobody thought of, which is
/// the shape the failure actually takes"*. `rusqlite` with `features = ["bundled"]` fails the
/// criterion on BOTH clauses: it compiles the SQLite amalgamation (C) in a build script, and I/O is
/// its entire purpose. Putting it in the floor would mean rewriting the criterion to admit it, and a
/// criterion rewritten to fit one crate stops refusing the next `-sys` crate for every other member
/// — `vike-config` growing a native dependency is exactly the arrival this file exists to catch.
///
/// So the hole is LOCALISED instead: one crate, one dependency, one written reason, and every other
/// (member, dep) pair still measured against the criterion unchanged. This is the shape
/// `docs/decisions/0054-settings-move-into-one-database.md`'s constraint 3 names as the one to
/// argue against — *"carry `rusqlite` as a DECLARED exception with the criterion intact"* — and the
/// shape this repo uses elsewhere for a hole it cannot close.
///
/// # Gated BOTH ways
///
/// [`no_crate_in_the_closure_declares_a_heavy_dependency`] consults it, and
/// [`every_floor_exception_is_still_declared`] fails on a row nothing uses — a row whose dependency
/// was removed is a WIN that has to be recorded by deleting the line, the same ratchet direction
/// `VIKE_CLOSURE`'s `lost` arm and `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `LIBRARY_PIN`
/// carry. An exception that outlives its edge is a standing permission nobody argued for.
const FLOOR_EXCEPTIONS: &[(&str, &str, &str)] = &[
    (
        "vike-sandbox",
        "landlock",
        "The daemon FENCE (row 1.3, `crates/vike-boot/src/fence.rs`): every daemon of a box runs as one Linux user, so \
         only a Landlock ruleset the process lays over itself keeps the research side out of `keys.db` and another \
         daemon's files; `vike_sandbox::daemon_fence` applies it and the boot's last step calls it. Linux only \
         (`cfg(target_os = \"linux\")`), a safe interface over three syscalls, no transport, no TLS, no subscriber, \
         no engine. WHY NOT `EXTERNAL_FLOOR`: it changes the process's kernel state. WHY THIS MEMBER: the jail is \
         stated once, in the sandbox crate the build jail and the strategy process already use, so the lockfile \
         gains no package. MEASURED on a the CI box lane, 2026-12-10: `cargo tree -p vike-trader -e normal --target \
         x86_64-unknown-linux-gnu` 169 -> 174 packages (vike-sandbox, landlock, seccompiler, enumflags2, \
         enumflags2_derive; base 0df2b1ed5d against the branch), `Cargo.lock` unchanged in packages (only \
         vike-boot's own edge to vike-sandbox is new); the windows tree gains none (the crates are Linux-only).",
    ),
    (
        "vike-sandbox",
        "seccompiler",
        "The daemon fence's socket filter (row 1.3): Landlock ABI 4 does not govern a UNIX socket's connect, so a \
         research daemon's `socket(AF_UNIX)` is refused by a seccomp filter `vike_sandbox::daemon_fence` installs. \
         Linux only, pure Rust (BPF built in memory, applied by one syscall), already in the lockfile for the build \
         jail. WHY NOT `EXTERNAL_FLOOR` and WHY THIS MEMBER: the `landlock` row's. MEASURED with the `landlock` row: the five packages it lists are the whole delta of `cargo tree -p vike-trader -e normal`.",
    ),
    (
        "vike-sandbox",
        "libc",
        "The syscall NUMBERS and errno constants the fence's and the jail's seccomp filters name (`SYS_socket`, \
         `AF_UNIX`, `EACCES`); no libc function is called through it. Linux only, already in every closure through \
         std's own platform layer and the lockfile. WHY NOT `EXTERNAL_FLOOR`: it is the platform's FFI surface, \
         admitted here for its constants alone. MEASURED with the `landlock` row: the five packages it lists are the whole delta of `cargo tree -p vike-trader -e normal`.",
    ),
    (
        "vike-sandbox",
        "rustix",
        "The sandbox crate's safe process calls (the strategy process's parent-death signal and rlimits, \
         `widen_pipe`), the same crate and pin the `vike-boot` row below admits for step 0. Linux only. The fence \
         itself does not call it; the row exists because the boot now links the sandbox crate whole (row 1.3). MEASURED with the `landlock` row: the five packages it lists are the whole delta of `cargo tree -p vike-trader -e normal`.",
    ),
    (
        "vike-sandbox",
        "nix",
        "ONE safe call rustix 1 does not wrap: `getrusage(RUSAGE_CHILDREN)` around the reap of a build's cargo tree in \
         `vike_sandbox::bounded` (the CPU a strategy build took, the research-cloud units spec's 2.3; the build jail \
         grants no `/proc`). Linux only, `resource` feature alone, no transport, no TLS, no subscriber, no engine. WHY \
         NOT `EXTERNAL_FLOOR`: it is the platform's FFI surface, admitted for this one read. WHY NOT `libc::getrusage`: \
         that needs `unsafe` and an `UNSAFE_EXEMPT` carve-out. MEASURED on prod lanes, 2026-12-15: `cargo tree -p \
         vike-trader -e normal --target x86_64-unknown-linux-gnu` 174 -> 174 packages at nix 0.31 (the version \
         `rustyline` already brings into it; 0.32 made it 175), windows 167 -> 167, `Cargo.lock` unchanged in packages.",
    ),
    (
        "vike-boot",
        "signal-hook",
        "The unix half of the ONE signal surface, `vike_boot::stop::install_handlers`, which points \
         SIGTERM/SIGINT at the stop flag both headless daemons share (`docs/ops/graceful-stop.md`). \
         It arrived here when `stop.rs` moved from `vike-ops` to this crate in wave 5, together with \
         the module that is its ONLY user. NOT A PARAMETER, NOT DATA: a handler is a process-global \
         registration the daemon needs before it parses its argv, so the registering code has to \
         sit in a crate the daemon links; there is nowhere lower to move it. WHY THIS MEMBER: it is \
         the crate that is the process lifecycle, and `signal-hook` is a flag-store handler, not a \
         transport, a TLS stack, a logging subscriber or a query engine. WHY NOT `EXTERNAL_FLOOR`: it \
         is not an I/O-free crate (it installs OS signal dispositions). MEASURED on a the latency box lane, \
         2026-10-12: `cargo tree -p vike-trader -e normal` is the SAME package set on origin/main and on \
         this branch (140 lines, `diff` empty but the lane banner), because every consumer already \
         linked the crate through `vike-ops`, which declared it until this move; `cargo deny \
         --all-features check bans licenses` -> bans ok, licenses ok.",
    ),
    (
        "vike-boot",
        "ctrlc",
        "The windows half of the same surface (`cfg(windows)`, absent from every unix build): the \
         console-control-event bridge that raises the stop flag, the twin of `signal-hook` above and \
         moved with it from `vike-ops` in wave 5. NOT A PARAMETER, NOT DATA, WHY THIS MEMBER and WHY \
         NOT `EXTERNAL_FLOOR`: exactly the arguments of the `signal-hook` row — it registers a \
         process-global handler with the OS and is neither a transport, a TLS stack, a logging \
         subscriber nor a query engine. MEASURED on a the latency box lane, 2026-10-12: `cargo tree -p \
         vike-trader -e normal` is identical before and after on linux (the crate is a windows-only \
         edge, so the unix tree cannot show it); the windows package set is unchanged by the move \
         because `vike-ops` declared the same `[target.'cfg(windows)'.dependencies]` entry until \
         then, and `vike-trader` links both crates; `cargo deny --all-features check bans licenses` \
         -> bans ok, licenses ok.",
    ),
    (
        "vike-boot",
        "rustix",
        "The boot's step 0 (`crates/vike-boot/src/descriptors.rs`, the owner's word of 2026-11-14): every \
         descriptor the process INHERITED is marked close-on-exec through rustix's SAFE `io::fcntl_getfd`/\
         `fcntl_setfd`, so none reaches a strategy process (decision 0281's addendum); and the \
         workspace's one free-space read, `crates/vike-boot/src/disk_floor.rs`'s SAFE `statvfs` (the \
         optional writers' floor, REVIEW-LIVE-MONEY H1, and the tradehub's startup preflight, whose \
         `vike-tradehub-core` edge to rustix it replaced). `cfg(unix)` only, with the workspace pin's \
         features (`fs`, `std`: no transport, no TLS, no \
         subscriber, no engine). WHY NOT `EXTERNAL_FLOOR`: it is a syscall layer, not an I/O-free crate. \
         WHY THIS MEMBER: the step belongs to the one startup sequence every root runs, and \
         `libc::fcntl` would be a second unsafe call where this is a safe one. MEASURED on a the CI box lane, \
         2026-11-14: `cargo tree -p vike-trader -e normal --target x86_64-unknown-linux-gnu` 128 -> 130 \
         packages (rustix and linux-raw-sys, both already in `Cargo.lock`, which is unchanged in \
         packages); the windows tree 127 -> 127; `cargo deny --all-features check bans licenses` -> \
         bans ok, licenses ok.",
    ),
    (
        "vike-secrets",
        "rusqlite",
        "The settings/credentials DATABASE engine — docs/decisions/0054-settings-move-into-one-database.md \
     puts settings, credentials and hub keys in one SQLite database and rules the credential half \
     NOT severable. `vike-secrets` owns the store, so the engine lands in `vike-secrets` or the \
     decision does not land at all; constraint 3 of that record makes this row the thing the whole \
     credential half stands on. WHY THIS MEMBER AND NOT THE OTHERS: the two founding failures above \
     are about a TRANSPORT stack, a TLS stack, a logging subscriber and a query engine reaching every \
     composition root. `rusqlite` is none of them — it opens a file on the local disk, and it IS the \
     credential store rather than a capability added beside it. MEASURED on a the CI box lane, \
     2026-09-13, with `default-features = false` (the defaults drag the wasm-bindgen family in for \
     nothing): `cargo tree -p vike-trader -e normal` 101 -> 105 packages (+rusqlite, libsqlite3-sys, \
     fallible-iterator, fallible-streaming-iterator); with build edges over every target 131 -> 140 \
     (+cc, find-msvc-tools, shlex, pkg-config, vcpkg), the first C compilation in that crate's \
     graph. `cargo tree -p vike-secrets -e normal,build --target all --all-features --prefix none` \
     is 11 external packages, down from 33 with rusqlite's defaults on. `cargo deny --all-features \
     check bans licenses` -> bans ok, licenses ok; `cargo check --target x86_64-pc-windows-gnu -p \
     vike-secrets` exit 0. WHAT THIS ROW DOES NOT BUY: this dependency in any other closure member. \
     (The runs database is `vike-runs`' own edge, outside this closure, argued at the root pin.)",
    ),
    (
        "vike-utility",
        "core_affinity",
        "Opt-in thread-to-core pinning, `crates/vike-utility/src/affinity.rs` (`pin_current_thread`, \
         `install_pin_spec`), behind vike-utility's OFF-by-default `affinity` feature: it moved down out \
         of `vike-execution` on 2026-12-10 (decision 0141's amendment of that day) so a feed that pins a \
         thread need not link the execution crate. NOT A PARAMETER, NOT DATA: the spec already IS a \
         parameter (the `config.pin_cores` row the tradehub installs); what is left is the syscall, and \
         a thread can only pin ITSELF, so the call has to sit in code the pinned thread runs. WHY THIS \
         MEMBER: the helper floor is below every pinning caller (the core, vike-bridge-core, three \
         bridges, the tradehub), each of which already names it; and the feature is off unless a \
         caller asks, so no other closure member and no root that does not pin compiles it. It is not \
         a transport, a TLS stack, a logging subscriber or a query engine. WHY NOT `EXTERNAL_FLOOR`: \
         it is a syscall layer (`sched_setaffinity`, `SetThreadAffinityMask`), not an I/O-free crate. \
         MEASURED on a the CI box lane, 2026-12-10: `cargo tree -p vike-trader -e normal --prefix none` is \
         the SAME on origin/main b2733ebf18 and on this branch, 167 unique packages for \
         x86_64-unknown-linux-gnu and 164 for x86_64-pc-windows-gnu, `core_affinity` in neither \
         (the package moved edges, it did not arrive: `vike-tradehub`'s tree carries it on both); \
         `cargo deny --all-features check bans licenses` -> bans ok, licenses ok.",
    ),
];

// Same spelling as `crates/vike-ops/tests/common/repo.rs`'s `workspace_root` (keeps the `..`); the
// `parent()` twins, e.g. `crates/vike-ops/tests/architecture/parity_fold_gate.rs`'s `repo_root`, do not.
/// Workspace root, resolved from `CARGO_MANIFEST_DIR` (never CWD) — the same idiom
/// `crates/vike-ops/tests/architecture/layer_gate.rs` and `crates/vike-buildinfo/tests/identity_adoption.rs`
/// use.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn read(rel: &str) -> String {
    let p = repo_root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// Every `[workspace].members` path, verbatim from the root manifest.
fn member_dirs() -> Vec<String> {
    let manifest = read("Cargo.toml");
    let block = manifest
        .split_once("members = [")
        .and_then(|(_, r)| r.split_once("\n]"))
        .expect("root Cargo.toml must have a members = [ ... ] block")
        .0;
    block
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.starts_with('#') {
                return None;
            }
            let start = l.find('"')? + 1;
            let end = l[start..].find('"')? + start;
            Some(l[start..end].to_string())
        })
        .collect()
}

/// What a `[section]` header is, as far as normal dependencies are concerned.
///
/// ⚠ **The SUB-TABLE arm is the whole reason this is an enum and not a `bool`.** A classifier that
/// reads `[dependencies.ureq]` as the section `"ureq"` SKIPS the sub-table, and both assertions in
/// this file once stayed green with `[dependencies.ureq]` and with `[dependencies.vike-log]` appended
/// to `crates/vike-boot/Cargo.toml` — a gate blind to the two things it exists to refuse. TOML treats
/// `[dependencies] \n ureq = "2"` and `[dependencies.ureq] \n version = "2"` as the same document, so
/// a parser that reads only one of them is not reading manifests.
#[derive(Debug, PartialEq, Eq)]
enum Section {
    /// `[dependencies]`, `[build-dependencies]`, `[target.'cfg(unix)'.dependencies]` — a
    /// platform-gated edge is a normal edge like any other, and a build-dependency is a real
    /// build-graph edge. Every column-0 key INSIDE is a dependency name.
    DependencyTable,
    /// `[dependencies.ureq]`, `[target.'cfg(windows)'.build-dependencies.cc]` — the dependency's
    /// name is in the HEADER and the lines inside are its fields (`version`, `path`, `features`),
    /// which are emphatically not dependencies.
    DependencyEntry(String),
    /// Anything else, `[dev-dependencies]` and `[dev-dependencies.tempfile]` included: a dev edge is
    /// deliberately NOT a normal edge (this crate's own `tempfile` is one, and the closure must stay
    /// blind to it).
    Other,
}

/// Classify a `[...]` header. The marker is matched as a whole dotted COMPONENT, so
/// `[target.'cfg(unix)'.dependencies]` and `[dependencies]` land in the same arm and a package
/// literally named `dependencies-foo` cannot masquerade as one.
fn classify(header: &str) -> Section {
    let Some(body) = header.trim().strip_prefix('[').and_then(|h| h.strip_suffix(']')) else {
        return Section::Other;
    };
    let parts: Vec<&str> = body.split('.').map(str::trim).collect();
    // The LAST marker component wins: `[target.'cfg(unix)'.dependencies.foo]` names `foo`.
    let Some(at) = parts.iter().rposition(|p| matches!(*p, "dependencies" | "build-dependencies"))
    else {
        return Section::Other;
    };
    match parts.get(at + 1) {
        None => Section::DependencyTable,
        Some(name) => Section::DependencyEntry(name.trim_matches(['"', '\'']).to_string()),
    }
}

struct Manifest {
    name: String,
    /// Normal dependency keys, `vike-*` and external alike.
    normal: BTreeSet<String>,
}

fn parse(dir: &str) -> Manifest {
    let text = read(&format!("{dir}/Cargo.toml"));
    let (name, normal) = parse_text(&text);
    let name = name.unwrap_or_else(|| panic!("no package name in {dir}/Cargo.toml"));
    Manifest { name, normal }
}

/// [`parse`]'s whole body, over TEXT — so the two spelling tests below drive the real parser rather
/// than a copy of it that could drift into agreeing with itself.
fn parse_text(text: &str) -> (Option<String>, BTreeSet<String>) {
    let mut name = None;
    let mut normal = BTreeSet::new();
    let mut section = Section::Other;
    let mut in_package = false;
    for raw in text.lines() {
        // A trailing `# comment` on a header must not defeat the `]` suffix test below.
        let line = match raw.find(" #") {
            Some(i) => &raw[..i],
            None => raw,
        };
        if line.trim_start().starts_with('#') {
            continue;
        }
        // A HEADER is a line that starts at column 0 with `[` and ENDS with `]`. The suffix test
        // matters: a multi-line inline table closes with `] }` at column 0, and treating that as a
        // header would silently end the dependency section and hide every dependency after it.
        if line.starts_with('[') && line.trim_end().ends_with(']') {
            in_package = line.trim() == "[package]";
            section = classify(line);
            // `[dependencies.ureq]` DECLARES `ureq` — the name is the header, not a line inside.
            if let Section::DependencyEntry(dependency) = &section {
                normal.insert(dependency.clone());
            }
            continue;
        }
        let Some((key, _)) = line.split_once('=') else { continue };
        let key = key.trim();
        // Dependency keys sit at column 0; an indented `key =` continues an inline table or a
        // multi-line array and is never a dependency of its own.
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        if in_package && key == "name" {
            name = Some(line.split('"').nth(1).expect("name = \"...\"").to_string());
        } else if section == Section::DependencyTable {
            normal.insert(key.to_string());
        }
    }
    (name, normal)
}

fn manifests() -> BTreeMap<String, Manifest> {
    member_dirs().into_iter().map(|d| parse(&d)).map(|m| (m.name.clone(), m)).collect()
}

/// The transitive `vike-*` normal closure of `vike-boot`, computed from the manifests.
fn vike_closure(all: &BTreeMap<String, Manifest>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec!["vike-boot".to_string()];
    while let Some(name) = stack.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(m) = all.get(&name) else { continue };
        for dependency in m.normal.iter().filter(|d| d.starts_with("vike-")) {
            // A crate that dev-depends on itself is filtered by construction (dev tables are not
            // read); a normal self-edge cannot exist.
            stack.push(dependency.clone());
        }
    }
    seen
}

#[test]
fn the_vike_closure_is_exactly_the_pinned_set() {
    let all = manifests();
    let measured = vike_closure(&all);
    let pinned: BTreeSet<String> = VIKE_CLOSURE.iter().map(|s| (*s).to_string()).collect();
    let gained: Vec<&String> = measured.difference(&pinned).collect();
    let lost: Vec<&String> = pinned.difference(&measured).collect();
    assert!(
        gained.is_empty() && lost.is_empty(),
        "vike-boot's transitive vike-* normal closure changed.\n  \
         gained (a NEW crate every consumer of vike-boot now links — including vike-trader, which is \
         DataFusion-free and transport-free by design): {gained:?}\n  \
         lost (a WIN — record it by deleting the line): {lost:?}\n\n\
         Before widening VIKE_CLOSURE, check the three answers that are usually better:\n  \
         1. take the thing as a PARAMETER (that is what `BootSpec::env` is — the root's own \
         environment sweep, so this crate reads no process state of its own);\n  \
         2. return DATA the caller acts on (that is what `Booted::log_home` is — so this crate \
         never links vike-log, measured at +43 packages on vike-trader);\n  \
         3. move the shared code DOWN into a crate that is already in the closure.\n\
         measured: {measured:?}"
    );
}

#[test]
fn no_crate_in_the_closure_declares_a_heavy_dependency() {
    let all = manifests();
    let floor: BTreeSet<&str> = EXTERNAL_FLOOR.iter().copied().collect();
    let excepted: BTreeSet<(&str, &str)> =
        FLOOR_EXCEPTIONS.iter().map(|(k, d, _)| (*k, *d)).collect();
    let mut bad: Vec<String> = Vec::new();
    for name in vike_closure(&all) {
        let Some(m) = all.get(&name) else { continue };
        for dependency in &m.normal {
            if dependency.starts_with("vike-") || floor.contains(dependency.as_str()) {
                continue;
            }
            // A DECLARED exception is narrow by construction: it excuses this ONE (crate, dep)
            // pair and leaves the criterion above untouched for every other pair, this crate's
            // other dependencies included.
            if excepted.contains(&(name.as_str(), dependency.as_str())) {
                continue;
            }
            bad.push(format!("  {name} -> {dependency}"));
        }
    }
    assert!(
        bad.is_empty(),
        "a crate in vike-boot's closure declares an external dependency outside the floor:\n{}\n\n\
         Every composition root — the DataFusion-free CLI included — links this closure at \
         startup, so a crate that arrives here arrives in every one of them. If the \
         dependency is genuinely pure and light, add it to EXTERNAL_FLOOR with the reason; if it is \
         a transport, a TLS stack, a logging subscriber or a query engine, it does not belong \
         below a composition root at all.\n\n\
         There is a THIRD answer and it is deliberately expensive: FLOOR_EXCEPTIONS, a \
         (krate, dep, reason) row that excuses ONE crate's ONE dependency and leaves EXTERNAL_FLOOR's \
         admission criterion — pure-Rust, no-native-code, no-I/O — intact for everything else. Do \
         NOT reach for it to avoid an argument. A row has to carry, in the PR and in the reason \
         string: (1) why the dependency cannot be taken as a PARAMETER or returned as DATA the \
         caller acts on, the two answers that removed the last two of these; (2) why THIS closure \
         member may carry it when the others may not — naming what it is NOT (a transport, a \
         TLS stack, a logging subscriber, a query engine reaching every root); (3) a MEASURED \
         `cargo tree -p vike-trader -e normal` package delta, because vike-trader is the crate this whole \
         file is a proxy for; and (4) a `cargo deny --all-features check bans licenses` result, \
         since the closure is linked into the binary that signs real orders. An exception without \
         all four is a floor quietly turning into a ban list.",
        bad.join("\n")
    );
}

/// The exception table is gated in BOTH directions — an UNUSED row fails, like every other pin in
/// this tree.
///
/// A row is a standing permission. Left behind after its edge is removed it excuses a dependency
/// nobody argued for, and the next author to add that dependency back finds the gate already
/// holding the door open for them. The fix is a one-line deletion and never a blocker, which is
/// exactly the shape of `VIKE_CLOSURE`'s `lost` arm.
#[test]
fn every_floor_exception_is_still_declared() {
    let all = manifests();
    let closure = vike_closure(&all);
    let floor: BTreeSet<&str> = EXTERNAL_FLOOR.iter().copied().collect();
    let mut stale: Vec<String> = Vec::new();
    for (krate, dependency, _) in FLOOR_EXCEPTIONS {
        if !closure.contains(*krate) {
            stale.push(format!(
                "  {krate} -> {dependency}: `{krate}` is no longer in vike-boot's closure at all"
            ));
            continue;
        }
        if floor.contains(dependency) {
            stale.push(format!(
                "  {krate} -> {dependency}: `{dependency}` is ALSO in EXTERNAL_FLOOR — one of the two is wrong, \
                 and a dependency that genuinely meets the floor's criterion does not need an \
                 exception"
            ));
            continue;
        }
        let declared = all.get(*krate).is_some_and(|m| m.normal.contains(*dependency));
        if !declared {
            stale.push(format!(
                "  {krate} -> {dependency}: `{krate}`'s manifest declares no such normal dependency"
            ));
        }
    }
    assert!(
        stale.is_empty(),
        "FLOOR_EXCEPTIONS carries a row nothing uses:\n{}\n\n\
         Delete the line. A row that outlives its dependency is a standing permission for a crate \
         that fails EXTERNAL_FLOOR's admission criterion, granted to whoever adds it next without \
         the argument the original row had to make. Removing the edge is a WIN and this is how it \
         gets recorded — the same direction as VIKE_CLOSURE's `lost` arm.",
        stale.join("\n")
    );
}

/// A reason is the whole point of the row, so an empty or placeholder one is refused here rather
/// than in review.
///
/// `EXTERNAL_FLOOR` gets away with a trailing `//` comment because its entries are one-word
/// crates that meet a stated criterion; an exception entry is the opposite — it is admitted
/// DESPITE the criterion, so the reason IS the admission and a row without one admits nothing.
#[test]
fn every_floor_exception_carries_a_real_reason() {
    for (krate, dependency, reason) in FLOOR_EXCEPTIONS {
        assert!(
            reason.len() >= 200,
            "FLOOR_EXCEPTIONS row {krate} -> {dependency} carries a {}-char reason. This row exists \
             BECAUSE the dependency fails EXTERNAL_FLOOR's admission criterion, so the reason is \
             the admission: why not a parameter, why this member and not the other four, the \
             measured `cargo tree -p vike-trader -e normal` delta, and the `cargo deny` result.",
            reason.len()
        );
        assert!(
            reason.contains("MEASURED") || reason.contains("measured"),
            "FLOOR_EXCEPTIONS row {krate} -> {dependency} states no MEASUREMENT. The cost of an exception \
             is a number (`cargo tree -p vike-trader -e normal`, before -> after), not an adjective."
        );
    }
}

/// A floor, not a count: this gate is textual, so a parser that quietly stopped matching anything
/// would pass both assertions above by seeing an empty tree.
#[test]
fn the_gate_actually_sees_the_manifests() {
    let all = manifests();
    assert!(all.len() >= 40, "only {} workspace members parsed — the parser is broken", all.len());
    let boot = all.get("vike-boot").expect("vike-boot must parse as a workspace member");
    assert!(
        boot.normal.contains("vike-config"),
        "vike-boot must parse as depending on vike-config — the dependency parser is broken"
    );
    let model = all.get("vike-model").expect("vike-model must parse");
    assert!(
        model.normal.contains("serde"),
        "vike-model must parse as depending on serde — the EXTERNAL half of the parser is broken"
    );
}

/// **The sub-table form is READ, and this is pinned directly rather than left to the manifests.**
///
/// No manifest in the closure uses `[dependencies.x]` today, so the floor above cannot notice a
/// parser that stops handling it ([`Section`]'s doc names the bypass). TOML says the two spellings
/// are one document; a gate that reads only the flat one is bypassed by writing the other.
#[test]
fn the_section_classifier_reads_both_spellings_of_a_dependency() {
    assert_eq!(classify("[dependencies]"), Section::DependencyTable);
    assert_eq!(classify("[build-dependencies]"), Section::DependencyTable);
    assert_eq!(classify("[target.'cfg(unix)'.dependencies]"), Section::DependencyTable);
    // The bypass, both ways it was demonstrated.
    assert_eq!(classify("[dependencies.ureq]"), Section::DependencyEntry("ureq".to_string()));
    assert_eq!(
        classify("[dependencies.vike-log]"),
        Section::DependencyEntry("vike-log".to_string())
    );
    assert_eq!(
        classify("[target.'cfg(windows)'.build-dependencies.cc]"),
        Section::DependencyEntry("cc".to_string())
    );
    // A DEV edge stays invisible in both spellings — this crate's own `tempfile` is one.
    assert_eq!(classify("[dev-dependencies]"), Section::Other);
    assert_eq!(classify("[dev-dependencies.tempfile]"), Section::Other);
    // …and neither a package whose NAME merely contains the marker nor a closing `] }` is a header.
    assert_eq!(classify("[package]"), Section::Other);
    assert_eq!(classify("] }"), Section::Other);
}

/// The parser must reach the same answer for a manifest written either way — a property no real
/// manifest in this workspace exercises, and the one the bypass rode.
#[test]
fn a_sub_table_dependency_parses_as_the_same_edge_as_a_flat_one() {
    let flat = "[package]\nname = \"x\"\n\n[dependencies]\nureq = \"2\"\n";
    let nested = "[package]\nname = \"x\"\n\n[dependencies.ureq]\nversion = \"2\"\n";
    assert_eq!(dependencies_of(flat), dependencies_of(nested));
    assert!(dependencies_of(nested).contains("ureq"));

    // …and a multi-line inline table must not end the section: everything after `] }` at column 0
    // is still inside `[dependencies]`.
    let wrapped = "[package]\nname = \"x\"\n\n[dependencies]\nserde = { version = \"1\", features = [\n    \"derive\",\n] }\nureq = \"2\"\n";
    assert!(
        dependencies_of(wrapped).contains("ureq"),
        "a wrapped inline table hid every later dependency"
    );
}

/// The REAL parser over a literal manifest — never a second copy of it.
fn dependencies_of(manifest: &str) -> BTreeSet<String> {
    parse_text(manifest).1
}
