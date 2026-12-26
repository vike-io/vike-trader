//! `vike-backend` — the multi-call dispatcher's pure core: the tool table, the context every tool is
//! handed, and the argv routing.
//!
//! ⚠ The crate lives at `crates/vike-backend/` and is PACKAGED as `vike-backend`, so the lib is
//! `vike_backend` and the shipped executable is `vike-backend`. Until 2026-11-18 the directory
//! kept its pre-rename name, bare `vike`, so that its move never shared a commit with a package,
//! artifact and verb rename; it moved alone. `crates/vike-ops/tests/container_deploy/multicall_gate.rs`
//! keys on the PATH (`crates/vike-backend/src`, `crates/vike-backend/Cargo.toml`) and so does the
//! root manifest's `[workspace].members` entry.
//!
//! # Why this crate exists
//!
//! MEASURED on the CI box, 2026-09-01, release profile: `vike-tradehub` 128 MB, `backtest` 106 MB,
//! `vike-datahub` 107 MB — while `vike-trader` is 9.6 MB and `tearsheet` 1.9 MB. The gap is one static
//! copy of DataFusion/arrow/parquet **per binary**, and the container image published by
//! `docs/decisions/0035-the-image-ships-every-feature-and-may-be-the-primary-install.md` carries
//! all of them. Folding the tools into ONE executable links that closure once.
//!
//! # The shape, and the one rule that makes it safe
//!
//! ⚠ **ONE TOOL PER PROCESS.** Every tool in this workspace owns process-global state that assumes
//! it is alone: `vike_log::init` (a `try_init` where only the first `LogConfig` wins),
//! `vike_boot::stop::install_handlers`, `vike_rhai`'s `INSTALLED` one-shot, and a dozen
//! `OnceLock`s besides. A `vike-backend a && vike-backend b` that ran both in one process would
//! silently give the second tool the first one's logging configuration and signal handlers. There
//! is no safe version of that, so [`dispatch`] refuses a second call rather than
//! documenting the hazard, and `crates/vike-ops/tests/container_deploy/multicall_gate.rs` holds the refusal.
//!
//! # ⚠ The dispatcher itself does NOTHING
//!
//! No boot, no logging, no signal handler, no project resolution. That restraint is load-bearing
//! rather than tidy: every tool calls `vike_boot::boot` for itself, and a dispatcher that also
//! resolved the project would make one process perform the settings walk TWICE — where the second
//! walk is `$VIKE_SETTINGS_DIR`-blind and answers from whatever directory the process happens to
//! sit above. That is the defect that put a the CI box daemon on no policy, no config and no
//! credentials, every venue silently on paper.
//!
//! ⚠ **`crates/vike-boot/tests/one_owner.rs` cannot see that failure.** Its
//! `a_crate_that_boots_may_not_walk_again` derives its roster from the crate DIRECTORIES containing
//! a `vike_boot::boot(` call, so a dispatcher that boots while a tool also boots is invisible to
//! it — both are "one crate booting once". `multicall_gate` is the only thing standing in front of
//! it, which is why that gate reads this crate's source rather than trusting this comment.
//!
//! # The context is a PARAMETER, and that is the point
//!
//! [`ToolContext`] carries the ONE `std::env::vars()` sweep and the ONE `current_dir()` for the whole
//! process. `crates/vike-ops/tests/settings_secrets/settings_registry.rs` asks exactly this of every library —
//! *"libraries take configuration as parameters; only binaries read the process environment"* — so
//! threading the sweep through here moves reads from `Layer::Binary` to `Layer::Injected`, the
//! registry's declared target state, rather than fighting the ratchet that guards it.
//!
//! # No tool BODY lives here
//!
//! Every tool's body is in its own crate. The last one here, `tearsheet_cli` (the `report` tool),
//! moved to `vike-trader` on 2026-11-17 (owner ruling) and was RETIRED on 2026-11-18: the multicall's
//! `report` row now prints `vike_trader::cmd::report::JOURNAL_DOORS_RETIRED` and exits 2, which
//! `tests/report_verb_dispatches.rs` spawns end to end.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

/// What every tool is handed instead of reading the process itself.
///
/// Borrowed rather than owned so the dispatcher's single sweep is not cloned per tool, and so a
/// tool cannot mutate what a later reader would see.
#[derive(Debug, Clone, Copy)]
pub struct ToolContext<'a> {
    /// The whole environment, swept ONCE by the dispatcher's `main`.
    pub env: &'a HashMap<String, String>,
    /// The working directory, resolved ONCE. `None` when it could not be read — the same shape
    /// `std::env::current_dir().ok()` produces, kept rather than defaulted so a tool can tell
    /// "no directory" from "the root".
    pub cwd: Option<&'a Path>,
    /// The name this tool was invoked as, for usage strings. Under `argv[0]` dispatch this is the
    /// link's basename; under verb dispatch it is the verb. ⚠ Never `current_exe()`: under a
    /// symlink Linux resolves that to the dispatcher, so every tool would print `vike-backend`.
    pub invoked_as: &'a str,
}

/// One tool's entry point. Takes the context and the arguments AFTER its own name.
pub(crate) type ToolMain = fn(&ToolContext<'_>, &[String]) -> ExitCode;

/// A row in the tool table.
pub struct Tool {
    /// The name this tool answers to, as a verb and as an `argv[0]` basename.
    ///
    /// ⚠ **This string IS the deployed interface, in both shapes at once**: it is what follows
    /// `vike-backend` on a command line, and it is the BASENAME of any link installed for this
    /// tool (`scripts/release_container_image.sh` stages one per row into the image's
    /// `/opt/vike/bin`). So renaming a row renames its link, and the two must move in one commit.
    ///
    /// ⚠ This used to read *"must equal the binary name it replaces"*, and that contract is
    /// RETIRED: the verbs deliberately dropped the redundant `vike-` prefix the dispatcher already
    /// carries (`vike-backend tradehub`, not `vike-backend vike-tradehub`), so four of these names
    /// no longer equal the per-tool binary they descend from. What replaces it is the sentence
    /// above — the name is a fact about DEPLOYMENT, not about a legacy filename.
    ///
    /// ⚠ The failure of getting it wrong is QUIET, not a link error. [`resolve`] matches by exact
    /// string with no aliases and no fallback, so a link or a unit naming a string this table does
    /// not carry falls through to `ToolRoute::Usage(2)`: exit 2 with a tool list on stderr, from a
    /// process that started and did nothing. Anything treating "the process ran" as success reads
    /// that as fine.
    pub name: &'static str,
    pub main: ToolMain,
    /// One line for `--help`.
    pub summary: &'static str,
}

/// What [`resolve`] decided.
#[derive(Debug, PartialEq, Eq)]
pub enum ToolRoute<'a> {
    /// Run this tool's index in the table, with these arguments.
    Tool { index: usize, args: &'a [String] },
    /// Print the tool list and exit with this code — 0 when asked for, 2 when the argv made no
    /// sense.
    Usage(u8),
    /// Print the dispatcher's own version and exit 0. Every tool behind the table answers
    /// `--version` for itself (through its own parser), so the bare `vike-backend --version`
    /// answering a usage ERROR was the one inconsistency — and the image smoke runs `--version`
    /// through every link, the dispatcher's included.
    Version,
}

/// The basename of an `argv[0]`, with a Windows `.exe` suffix removed.
///
/// ⚠ Both halves matter. Without the basename, an absolute `ExecStart=/srv/vike/bin/tradehub`
/// never matches a table row; without the suffix strip, the same install on Windows never matches.
#[must_use]
pub(crate) fn program_name(argv0: &str) -> &str {
    let base = argv0.rsplit(['/', '\\']).next().unwrap_or(argv0);
    base.strip_suffix(".exe").unwrap_or(base)
}

/// Decide what to run. PURE — no environment, no filesystem, no process state, so the whole
/// grammar is unit-tested below.
///
/// Two shapes and deliberately no others:
///
/// 1. **`argv[0]` names a tool** — the installed-symlink shape. Arguments are `argv[1..]`, so a tool
///    reached this way sees exactly what it saw as its own binary.
/// 2. **`argv[0]` is anything else** — the `vike-backend <verb>` shape. `argv[1]` selects, arguments
///    are `argv[2..]`.
///
/// ⚠ Shape 1 is tried FIRST, and it has to be: the dispatcher will be installed under every tool's
/// name, so `tradehub --config x` must route by `argv[0]` rather than trying to read `--config`
/// as a verb.
#[must_use]
pub fn resolve<'a>(tools: &[Tool], argv: &'a [String]) -> ToolRoute<'a> {
    let Some(argv0) = argv.first() else {
        // No argv at all is not reachable from a real exec, but returning a usage code keeps this
        // function total rather than panicking somewhere a test cannot reach.
        return ToolRoute::Usage(2);
    };
    let invoked = program_name(argv0);
    if let Some(index) = tools.iter().position(|t| t.name == invoked) {
        return ToolRoute::Tool { index, args: &argv[1..] };
    }
    match argv.get(1).map(String::as_str) {
        None => ToolRoute::Usage(2),
        Some("-h" | "--help" | "help") => ToolRoute::Usage(0),
        Some("-V" | "--version") => ToolRoute::Version,
        Some(verb) => match tools.iter().position(|t| t.name == verb) {
            Some(index) => ToolRoute::Tool { index, args: &argv[2..] },
            None => ToolRoute::Usage(2),
        },
    }
}

/// Guards the one-tool-per-process rule.
///
/// A free function over a `static` rather than a value the caller holds, because the hazard is
/// process-global and a caller who could construct a second `Router` would defeat it.
static DISPATCHED: AtomicBool = AtomicBool::new(false);

/// Run one tool, once.
///
/// # Panics
///
/// On a SECOND call in the same process. That is deliberate and is not a defensive assertion: the
/// tools share `OnceLock`-shaped global state, so a second dispatch would run with the first
/// tool's logging configuration and signal handlers — wrong quietly, in a process that may be
/// signing orders. A panic is the only outcome that cannot be mistaken for working.
pub fn dispatch(tool: &Tool, context: &ToolContext<'_>, args: &[String]) -> ExitCode {
    assert!(
        !DISPATCHED.swap(true, Ordering::SeqCst),
        "vike-backend: a second tool was dispatched in one process. Every tool here owns \
         process-global state that assumes it is alone (vike_log::init keeps only the first \
         LogConfig, stop::install_handlers registers once, vike_rhai's INSTALLED is a \
         one-shot), so the second would silently inherit the first's. Run one tool per process."
    );
    (tool.main)(context, args)
}

/// Render the tool list for `--help`. Separate from printing so it is testable.
#[must_use]
pub fn usage(tools: &[Tool]) -> String {
    let mut out = String::from(
        "vike-backend — one executable, every headless vike tool.\n\n\
         usage: vike-backend <tool> [args...]\n\
        \x20      ...or invoke it under a tool's own name (installed as a link).\n\n\
         tools:\n",
    );
    for t in tools {
        out.push_str(&format!("  {:<16}{}\n", t.name, t.summary));
    }
    out
}

/// The commit a run manifest may record, out of the build identity: `None` for each word
/// `vike-buildinfo` writes into its `GIT_SHA` that is NOT a commit.
///
/// `vike_runs::BuildStamp`'s doc is the rule — a field a reader takes for a commit must
/// never hold such a word — and there are two of them:
///   * [`vike_buildinfo::UNKNOWN`] — the probe failed (no git, a source tarball, a shallow clone);
///   * [`vike_buildinfo::FROZEN`] — a DEBUG build under CI's and the verification lanes' freeze
///     switch, which never asks git (`crates/vike-buildinfo/build.rs`'s module doc). A release
///     build ignores that switch, so no shipped binary reaches this arm; a backend built and run in
///     a lane would otherwise have written `git_sha: "frozen"`.
///
/// Here rather than inline at the one call site in `main.rs` so that it can be TESTED: that call
/// site is behind the `backtesthub` feature, and the constants are compile-time facts of whichever
/// build happened to run.
#[must_use]
pub fn manifest_git_sha(sha: &'static str) -> Option<&'static str> {
    (sha != vike_buildinfo::UNKNOWN && sha != vike_buildinfo::FROZEN).then_some(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neither non-commit word reaches a run manifest's `git_sha`, and a real sha does. Planted
    /// rather than read off this build: `vike_buildinfo::GIT_SHA` is one of the three by accident of
    /// how the test binary was built, so it could only ever exercise one arm.
    #[test]
    fn a_frozen_or_unknown_identity_stamps_no_sha() {
        assert_eq!(manifest_git_sha(vike_buildinfo::FROZEN), None, "a frozen build is no commit");
        assert_eq!(manifest_git_sha(vike_buildinfo::UNKNOWN), None, "a failed probe is no commit");
        assert_eq!(manifest_git_sha("45134aeb8"), Some("45134aeb8"));
    }

    /// ...and the dispatcher's `BuildStamp` takes its sha THROUGH that function — the test above
    /// proves nothing about a call site that filters inline again. Text-only, comments excluded:
    /// every code mention of `GIT_SHA` in `main.rs` must be the argument of this one call.
    #[test]
    fn the_dispatchers_build_stamp_takes_its_sha_through_the_filter() {
        let main: String = include_str!("main.rs")
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let call = "manifest_git_sha(vike_buildinfo::GIT_SHA)";
        assert_eq!(main.matches(call).count(), 1, "main.rs no longer stamps through `{call}`");
        assert_eq!(
            main.matches("GIT_SHA").count(),
            1,
            "main.rs reads `GIT_SHA` outside `{call}` — a second, unfiltered path into the stamp"
        );
    }

    fn t(_context: &ToolContext<'_>, _args: &[String]) -> ExitCode {
        ExitCode::SUCCESS
    }

    fn table() -> Vec<Tool> {
        vec![
            Tool { name: "backtesthub", main: t, summary: "run a backtest" },
            Tool { name: "tradehub", main: t, summary: "the live daemon" },
        ]
    }

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_basename_is_taken_from_a_full_path_on_both_separators() {
        assert_eq!(program_name("/srv/vike/bin/tradehub"), "tradehub");
        assert_eq!(program_name(r"C:\opt\vike\bin\backtesthub.exe"), "backtesthub");
        assert_eq!(program_name("backtesthub"), "backtesthub");
    }

    /// The installed-symlink shape: an absolute path under a tool's name routes to that tool and
    /// its arguments are untouched.
    #[test]
    fn argv0_names_the_tool_and_keeps_every_argument() {
        let tools = table();
        let a = argv(["/srv/vike/bin/tradehub", "--config", "x.toml"].as_slice());
        let (name, args) = routed_tool(&tools, &a);
        assert_eq!(name, "tradehub");
        assert_eq!(args, &a[1..]);
    }

    /// The tool `a` routes to (its table name) and the arguments it is handed; any other route
    /// panics with it.
    fn routed_tool<'a>(tools: &[Tool], a: &'a [String]) -> (&'static str, &'a [String]) {
        match resolve(tools, a) {
            ToolRoute::Tool { index, args } => (tools[index].name, args),
            other => panic!("{other:?}"),
        }
    }

    /// ⚠ argv[0] must win over the verb shape, or `tradehub --config x` would try to read
    /// `--config` as a tool name and print usage instead of starting the daemon.
    #[test]
    fn argv0_wins_over_the_verb_shape() {
        let tools = table();
        let a = argv(["backtesthub", "tradehub"].as_slice());
        let (name, args) = routed_tool(&tools, &a);
        assert_eq!(name, "backtesthub", "argv[0] must decide");
        assert_eq!(args.len(), 1, "the verb-looking argument stays an argument");
    }

    /// The verb shape drops BOTH the program name and the verb — a leftover verb would be an
    /// unexpected positional to a tool read by `clap` (and was inert to the exact-token scanners it
    /// replaced, so the bug hid there). Strip once, here.
    #[test]
    fn the_verb_shape_drops_the_program_name_and_the_verb() {
        let tools = table();
        // ⚠ The program name must stay a string that matches NO row, or this stops testing the
        // verb shape and quietly becomes an argv[0] test.
        let a = argv(["vike-backend", "backtesthub", "--from", "2026-01-01"].as_slice());
        let (name, args) = routed_tool(&tools, &a);
        assert_eq!(name, "backtesthub");
        assert_eq!(args, &a[2..]);
        assert!(!args.contains(&"backtesthub".to_string()), "the verb must not survive");
    }

    #[test]
    fn help_exits_zero_and_an_unknown_verb_exits_two() {
        let tools = table();
        // ⚠ The multicall level is NOT clap's (decision 0155): the first token selects the tool, and
        // these routes are pinned as they were — every spelling of help is `Usage(0)`, a missing or
        // unknown verb is `Usage(2)`, and each tool's OWN arguments are its own `clap` struct.
        for help in ["--help", "-h", "help"] {
            assert_eq!(
                resolve(&tools, &argv(["vike-backend", help].as_slice())),
                ToolRoute::Usage(0)
            );
        }
        assert_eq!(
            resolve(&tools, &argv(["vike-backend", "nope"].as_slice())),
            ToolRoute::Usage(2)
        );
        assert_eq!(resolve(&tools, &argv(["vike-backend"].as_slice())), ToolRoute::Usage(2));
        assert_eq!(resolve(&tools, &[]), ToolRoute::Usage(2));
    }

    /// The dispatcher answers `--version` like every tool behind it does — the image smoke runs
    /// `--version` through EVERY link including the bare `vike-backend`, so a usage-error answer
    /// here would fail a correctly built image. Under a TOOL's name the flag stays the tool's to
    /// answer: `tradehub --version` must reach tradehub's parser, not this arm.
    #[test]
    fn the_dispatcher_answers_version_and_a_tool_link_keeps_the_flag() {
        let tools = table();
        assert_eq!(
            resolve(&tools, &argv(["vike-backend", "--version"].as_slice())),
            ToolRoute::Version
        );
        assert_eq!(resolve(&tools, &argv(["vike-backend", "-V"].as_slice())), ToolRoute::Version);
        match resolve(&tools, &argv(["/opt/vike/bin/tradehub", "--version"].as_slice())) {
            ToolRoute::Tool { args, .. } => assert_eq!(args, ["--version".to_string()].as_slice()),
            other => panic!("a tool link must keep --version for the tool: {other:?}"),
        }
    }

    #[test]
    fn usage_names_every_tool() {
        let tools = table();
        let text = usage(&tools);
        for t in &tools {
            assert!(text.contains(t.name), "usage omits {}", t.name);
        }
    }
}

#[cfg(test)]
mod arg_passing_tests {
    use super::*;

    /// ⚠ The tail a tool receives is EXACTLY what it would have seen as its own binary — no more,
    /// no less.
    ///
    /// This exists because the first `vike-trader` row got it wrong in a way nothing else would have
    /// caught. It wrote `args.iter().skip(1)`, copying the standalone shim where argv[0] is still
    /// attached — but [`resolve`] has already stripped it. The extra skip eats the first REAL
    /// argument, so `vike-trader config check` becomes `vike-trader check`: a different verb, which
    /// parses, runs and reports success. No type catches it and no gate reads it.
    #[test]
    fn a_tool_receives_its_own_argv_tail_and_nothing_is_eaten() {
        fn probe(_c: &ToolContext<'_>, _a: &[String]) -> std::process::ExitCode {
            std::process::ExitCode::SUCCESS
        }
        let tools = [Tool { name: "vike-trader", main: probe, summary: "" }];
        let want: Vec<String> = ["config", "check"].iter().map(|s| (*s).to_string()).collect();

        // argv[0] shape — the installed link. The tail is everything after the program name.
        let via_link: Vec<String> = ["/opt/vike/bin/vike-trader", "config", "check"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        match resolve(&tools, &via_link) {
            ToolRoute::Tool { args, .. } => {
                assert_eq!(args, &want[..], "argv[0] shape ate an argument")
            }
            other => panic!("{other:?}"),
        }

        // verb shape — the tail is everything after the program name AND the verb, and it must be
        // the SAME tail, or one invocation of a tool differs from the other.
        // ⚠ `vike-trader` keeps its prefix as a verb AND as a link name — it is a separately shipped
        // binary named on six `ExecStartPre=` lines, so it was deliberately left out of the
        // prefix drop. Only the PROGRAM name moved.
        let via_verb: Vec<String> = ["vike-backend", "vike-trader", "config", "check"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        match resolve(&tools, &via_verb) {
            ToolRoute::Tool { args, .. } => {
                assert_eq!(args, &want[..], "verb shape ate an argument")
            }
            other => panic!("{other:?}"),
        }
    }
}
