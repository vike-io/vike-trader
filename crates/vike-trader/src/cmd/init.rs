//! `vike-trader init` — scaffold `<project>/user_data`, the user-content directory.
//!
//! ```text
//! vike-trader init [--dir PATH] [--reset] [--dry-run]
//! ```
//!
//! Creates the profile / result / notebook / log tree described by [`content::MAP`] and the
//! indicator samples in the user's home (`users/local/indicators`), fills every folder with runnable
//! examples, and PRINTS the map — so the
//! answer to "what is all this?" arrives before the user opens a file manager, not after they go
//! looking for a README.
//!
//! # Safe by default; `--reset` is the loaded gun, and it is still narrow
//!
//! Re-running is the ordinary case (a new version ships new examples), so the DEFAULT writes only
//! what is ABSENT. An edited file is never touched, never diffed and never backed up, because the
//! command has no business having an opinion about it.
//!
//! `--reset` restores the SHIPPED samples — the Freqtrade `create-userdir --reset` behaviour — and
//! is deliberately not a wipe: it overwrites the files in [`files`] and nothing else. A strategy the
//! user WROTE is not in that table, so no combination of flags here can delete it. What `--reset`
//! can destroy is edits to a shipped example, which is exactly what it is for.
//!
//! `--dry-run` prints the same report with nothing written, because a command that can overwrite
//! should be able to answer "what would you do?" first.
//!
//! # Why the examples ship instead of being created on demand
//!
//! A feature nobody can see is a feature nobody uses: an empty `strategies/` reads as setup
//! somebody abandoned, and there is no way to discover that a folder would accept a script by
//! looking at it. So every folder arrives populated — see [`content`]'s module doc for the three
//! deliberate exceptions (`logs/`, `profiles/`, `backtest_results/`: README only, because a sample
//! log, run profile or result would be fiction).
//!
//! # No strategy file is written or copied
//!
//! The starter strategies are files of the LIBRARY (`<project>/vendor/vike-strategies`, a source
//! checkout's `strategies/`), read in place by a backtest; nothing copies the library into the user's
//! folder any more (decision 0281's amendment of 2026-12-10). A user's own folder,
//! `<project>/users/local/strategies`, holds only what the user wrote, saved or armed.
//!
//! # This command writes ONLY under `user_data/` and the user's home
//!
//! It creates no file in `settings/`, and it reads no credential: the one read there is the active daemon
//! profile's mount rows, which name the files the seed must not replace. The directories are siblings
//! precisely so that a tool inviting people to drop files somewhere never operates in the directory
//! holding live venue keys — `crates/vike-paths/src/state_path.rs`'s `PROJECT_USER_DATA_DIR` argues
//! the split.

pub mod content;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vike_model::run_request::profile::DEFAULT_RUN_CASH;

use crate::cmd::args::{self, Stop};

/// The program name this verb is read under.
const BIN: &str = "vike-trader init";

/// The parsed `init` command line.
#[derive(clap::Parser, Debug, PartialEq, Eq)]
#[command(
    about = "Create <project>/user_data — presets, notebooks, and folders for your run profiles \
             and results — plus the indicator samples in <project>/users/local, and print the map",
    after_help = "re-running is safe: without --reset, a file that already exists is left exactly \
                  as it is.\n$VIKE_USER_DATA_DIR names the directory outright and skips the \
                  project walk."
)]
struct Args {
    /// `--dir`: scaffold here instead of the resolved project directory.
    #[arg(
        long,
        value_name = "PATH",
        help = "scaffold here instead of the resolved <project>/user_data"
    )]
    dir: Option<PathBuf>,
    #[arg(
        long,
        help = "restore the SHIPPED examples that are missing or edited (never touches a file you \
                added — only the samples this command ships)"
    )]
    reset: bool,
    #[arg(long, help = "print what would change, write nothing")]
    dry_run: bool,
    /// `--json`: the same report as ONE machine-readable object instead of the map + the change
    /// list + the next-step prose. See [`report_json`].
    #[arg(
        long,
        help = "the same report as one JSON object — the directory, every shipped file and what \
                happened (or would happen) to it — instead of the map and the next-step notes"
    )]
    json: bool,
}

/// This verb as a `clap` command, for the published reference (`crate::surface`).
pub(crate) fn command() -> clap::Command {
    args::command::<Args>(BIN)
}

/// Read `init`'s own argv tail. PURE — no I/O, so the whole grammar is unit-tested below.
fn parse(argv: impl Iterator<Item = String>) -> Result<Args, Stop> {
    args::parse(BIN, argv)
}

/// What happened to one shipped file. Reported per file so the output is a record of what the
/// command DID, never a claim about what it intended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// Was absent; written.
    Created,
    /// Existed with different content and `--reset` was given; overwritten with the shipped copy.
    Restored,
    /// Left exactly as it was — either identical to the shipped copy, or edited and protected.
    Kept,
}

impl Action {
    /// The name a MACHINE reads, in [`report_json`]. Deliberately not the human column label:
    /// `print_report` prints imperatives (`create`, `restore`) beside a `would be` when nothing was
    /// written, and a caller parsing JSON reads the `dry_run` field for that instead of a tense.
    fn name(self) -> &'static str {
        match self {
            Action::Created => "created",
            Action::Restored => "restored",
            Action::Kept => "kept",
        }
    }
}

/// Every file this command ships, as `(path relative to user_data/, content)`.
///
/// The ONE table `--reset` compares against, so it is also the exhaustive list of what `--reset`
/// can possibly overwrite. Built at call time rather than as a `const` because `README.md` is
/// COMPOSED: it embeds [`content::MAP`] so the printed map and the written one cannot drift.
fn files() -> Vec<(&'static str, String)> {
    vec![
        ("README.md", content::readme()),
        // presets/ — param tables for three of the library's starters (files marked `starter = true`).
        ("presets/sma_cross/fast.toml", content::PRESET_SMA_FAST.to_string()),
        ("presets/sma_cross/slow.toml", content::PRESET_SMA_SLOW.to_string()),
        ("presets/rsi_reversion/default.toml", content::PRESET_RSI_DEFAULT.to_string()),
        ("presets/ema_trend/default.toml", content::PRESET_EMA_DEFAULT.to_string()),
        // profiles/, backtest_results/ and logs/ ship a README and NOTHING else — no run profile,
        // no result, no log (content's module doc; the owner's rulings of 2026-11-13).
        ("profiles/README.md", content::PROFILES_README.to_string()),
        ("backtest_results/README.md", content::RESULTS_README.to_string()),
        ("notebooks/README.md", content::NOTEBOOKS_README.to_string()),
        ("notebooks/backtest_report.ipynb", content::NOTEBOOK_IPYNB.to_string()),
        ("logs/README.md", content::LOGS_README.to_string()),
    ]
}

/// The directories created even when they hold no file of their own.
///
/// Every path in [`files`] gets its parents created on write, so this list exists for the folders
/// whose EMPTINESS is the normal state. It is spelled out rather than derived because a folder that
/// silently stops being created is exactly the kind of regression a derived list hides.
const DIRS: &[&str] = &["presets", "profiles", "backtest_results", "notebooks", "logs"];

/// The files this command ships into the user's HOME (`<project>/users/local`, or `--dir`), as
/// `(path relative to the home, content)`: the indicator samples, which `--reset` restores like any
/// other sample.
fn home_files() -> Vec<(&'static str, String)> {
    vec![
        ("indicators/README.md", content::INDICATORS_README.to_string()),
        ("indicators/donchian_high.rhai", content::DONCHIAN_HIGH_RHAI.to_string()),
        ("indicators/streak.rhai", content::STREAK_RHAI.to_string()),
    ]
}

/// The home's folders created even when they hold no file of their own ([`DIRS`]'s twin).
const HOME_DIRS: &[&str] = &["indicators"];

/// Join a `/`-separated table path onto `root`, one component at a time.
///
/// The table is written with `/` because it is also documentation; this is what keeps it a correct
/// path on Windows, where a literal `"a/b"` component would become a file named `a/b`.
fn resolve(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, c| p.join(c))
}

/// Create the tree under `root` and report what each shipped file did.
///
/// `reset` overwrites a shipped file whose content DIFFERS from the shipped copy; without it an
/// existing file is left alone whatever it contains. `dry_run` performs every comparison and writes
/// nothing, so its report is the report the real run would produce.
///
/// An unreadable existing file is treated as DIFFERENT rather than as a failure: the question being
/// asked is "does this match the sample?", and a file that cannot be read is not the sample. Under
/// `--reset` that restores it; without `--reset` it is kept, which is what happens to every other
/// existing file.
///
/// `table` is [`files`] (under user_data, with [`DIRS`]) or [`home_files`] (under the user's home,
/// with [`HOME_DIRS`]).
fn scaffold(
    root: &Path,
    table: Vec<(&'static str, String)>,
    dirs: &[&str],
    reset: bool,
    dry_run: bool,
) -> Result<Vec<(&'static str, Action)>, String> {
    if !dry_run {
        for dir in dirs {
            let path = resolve(root, dir);
            std::fs::create_dir_all(&path)
                .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        }
    }
    let mut report = Vec::new();
    for (rel, body) in table {
        let path = resolve(root, rel);
        let action = if !path.exists() {
            Action::Created
        } else if reset && std::fs::read_to_string(&path).map(|s| s != body).unwrap_or(true) {
            Action::Restored
        } else {
            Action::Kept
        };
        if !dry_run && action != Action::Kept {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            std::fs::write(&path, &body)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        }
        report.push((rel, action));
    }
    Ok(report)
}

/// The directory this invocation scaffolds: `--dir` if given, else the one the DISPATCHER resolved
/// (`$VIKE_USER_DATA_DIR`, else the project walk).
///
/// PURE — no I/O, so the whole override grammar is unit-tested. `None` from both is an ERROR rather
/// than a fallback to the working directory: scattering a `user_data/` tree into whatever directory
/// somebody happened to be standing in is not a recoverable mistake, and `--dir` says what they
/// meant in one word.
fn target(args: &Args, user_data_dir: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(dir) = &args.dir {
        return Ok(dir.clone());
    }
    user_data_dir.map(Path::to_path_buf).ok_or_else(|| {
        "no project found above the working directory, so there is nowhere to put user_data.\n\
         Run this inside your project, or name the directory: `vike-trader init --dir PATH` \
         (or set $VIKE_USER_DATA_DIR)."
            .to_string()
    })
}

/// Run the subcommand. `user_data_dir` is `<project>/user_data` and `user_home` the user's home
/// (`<project>/users/local`), both resolved once by the dispatcher — see [`target`]. `--dir` names
/// the one folder both scaffolds go to.
pub fn run(
    argv: impl Iterator<Item = String>,
    user_data_dir: Option<&Path>,
    user_home: Option<&Path>,
) -> ExitCode {
    let args = match parse(argv) {
        Ok(a) => a,
        Err(stop) => return args::finish(&stop),
    };
    let root = match target(&args, user_data_dir) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("vike-trader init: {msg}");
            return ExitCode::FAILURE;
        }
    };
    let home = match (&args.dir, user_home) {
        (None, Some(home)) => home.to_path_buf(),
        _ => root.clone(),
    };
    let outcome = scaffold(&root, files(), DIRS, args.reset, args.dry_run).and_then(|report| {
        Ok((report, scaffold(&home, home_files(), HOME_DIRS, args.reset, args.dry_run)?))
    });
    let (report, home_report) = match outcome {
        Ok(done) => done,
        Err(msg) => {
            eprintln!("vike-trader init: {msg}");
            return ExitCode::FAILURE;
        }
    };
    // Same report, two renderings — and under `--json` the JSON is the WHOLE of stdout. The map,
    // the change list and the next-step lines are prose for a person; emitting them alongside the
    // document would leave a caller parsing a stream that is not JSON.
    if args.json {
        println!("{}", report_json(&root, &report, (&home, &home_report), &args));
        return ExitCode::SUCCESS;
    }
    print_report(&root, &report, (&home, &home_report), &args);
    ExitCode::SUCCESS
}

/// The `--json` report: the directory, whether anything was actually written, and one row per
/// shipped file with what happened to it.
///
/// ⚠ **Every file is a row, `kept` included** — which is exactly where this differs from the human
/// rendering, and deliberately. [`print_report`] COUNTS the unchanged ones because a wall of `kept`
/// lines buries the one line a person needs; a machine has the opposite problem, because "the file
/// is not in the list" and "the file is not shipped at all" are indistinguishable from a filtered
/// array. The `dry_run` field is what a caller reads to know whether the actions describe what
/// happened or what would have.
///
/// `home` is the user's home scaffold: the folder and one row per file, RELATIVE to it.
fn report_json(
    root: &Path,
    report: &[(&str, Action)],
    home: (&Path, &[(&str, Action)]),
    args: &Args,
) -> String {
    let rows = |report: &[(&str, Action)]| -> Vec<serde_json::Value> {
        report
            .iter()
            .map(|(rel, action)| serde_json::json!({ "path": rel, "action": action.name() }))
            .collect()
    };
    let doc = serde_json::json!({
        "home": { "dir": home.0.display().to_string(), "files": rows(home.1) },
        "user_data": root.display().to_string(),
        // The two flags are echoed because they change what every `action` below MEANS: under
        // `--dry-run` nothing was written, and without `--reset` an edited sample reads `kept`
        // because it was protected rather than because it matched.
        "dry_run": args.dry_run,
        "reset": args.reset,
        // RELATIVE to `user_data`, the same string the shipped-file table is keyed on, so a caller
        // can join it onto `user_data` itself rather than parsing a rendered path.
        "files": rows(report),
    });
    serde_json::to_string_pretty(&doc).expect("a tree of strings and bools; serialization is total")
}

/// Print the location, the MAP, and what changed.
///
/// The map is printed on EVERY run, including one that changed nothing: this command is also how a
/// user asks "what is in here again?", and an answer that only appears the first time is an answer
/// nobody sees twice. Unchanged files are counted rather than listed — a wall of `kept` lines
/// buries the one line that matters on the run where something DID change.
fn print_report(
    root: &Path,
    report: &[(&str, Action)],
    home: (&Path, &[(&str, Action)]),
    args: &Args,
) {
    let verb = if args.dry_run { "would be" } else { "" };
    println!("user_data: {}", root.display());
    println!();
    print!("{}", content::MAP);
    println!();
    print_changes(report, verb);
    println!();
    println!("your home (indicators, research, runs, marks, strategies): {}", home.0.display());
    print_changes(home.1, verb);
    println!();
    if args.dry_run {
        println!("--dry-run: nothing was written");
    } else if !args.reset {
        println!(
            "re-run any time; your edits are never overwritten (--reset restores the samples)"
        );
    }
    println!("next: read {}", resolve(root, "README.md").display());
    for step in next_steps() {
        println!();
        println!("{}", step.say);
        for hint in &step.run {
            println!("{}", hint.render());
        }
    }
}

/// One table's change list: every file created or restored, the unchanged ones counted.
fn print_changes(report: &[(&str, Action)], verb: &str) {
    let changed: Vec<_> = report.iter().filter(|(_, a)| *a != Action::Kept).collect();
    let kept = report.len() - changed.len();
    for (rel, action) in &changed {
        let label = match action {
            Action::Created => "create",
            Action::Restored => "restore",
            Action::Kept => unreachable!("filtered out above"),
        };
        println!("  {label:<8}{verb:<7} {rel}");
    }
    if changed.is_empty() {
        println!("  nothing to do — all {kept} example files are already in place");
    } else if kept > 0 {
        println!("  ({kept} already in place, left untouched)");
    }
}

/// One block of what `init` prints after the map: a sentence, then the command lines it introduces.
struct Step {
    say: String,
    run: Vec<Hint>,
}

/// One command line `init` prints — held as the TOKENS a user types, so the line that is printed
/// and the line the tests drive through the real parser are one value.
///
/// ⚠ **Why this is data and not a run of `println!`s.** These lines were hand-typed strings that no
/// parser ever saw, and their spelling moved three times: `backtest --seed-demo` (ruling 12 retired
/// the engine's data flags, #1754), `vike-trader backtest --profile …` (decision 11 made `backtest` a
/// plane that always takes a sub-verb, #1783), and `vike-trader data seed-demo` / `data fetch-starter`
/// / `data fetch` (the group split moved every `data` verb under `history` and the `--source` axis
/// absorbed the two seeders, #2072/#2074). The first two were swept by the PR that moved them; the
/// third was not, and from 2026-09-21 every new user was told three commands the binary refuses.
/// `every_printed_command_is_one_the_real_parser_accepts` holds these tokens to
/// [`crate::cmd::accepts`], which is the same parser a typed line meets, so the next move reddens
/// here instead of depending on somebody remembering this file.
struct Hint {
    /// The program, then its arguments — exactly what a user types, one token each.
    argv: Vec<String>,
    /// Print a `\` continuation before this token, so a long line wraps where a shell accepts it.
    wrap_at: Option<usize>,
    /// The `# …` note printed after the command, or empty for none.
    note: &'static str,
}

impl Hint {
    fn new(argv: &[&str], note: &'static str) -> Self {
        Hint { argv: argv.iter().map(|s| s.to_string()).collect(), wrap_at: None, note }
    }

    fn render(&self) -> String {
        let (head, tail) = self.argv.split_at(self.wrap_at.unwrap_or(self.argv.len()));
        let mut line = format!("  {}", head.join(" "));
        if !tail.is_empty() {
            line = format!("{line} \\\n      {}", tail.join(" "));
        }
        if self.note.is_empty() { line } else { format!("{line:<46} # {}", self.note) }
    }
}

/// The command lines printed after the map, in the order a new user runs them. Each is an EXAMPLE:
/// `<VENUE>`, `<SYMBOL>`, `<INTERVAL>`, `<FROM>`, `<TO>`, `<CASH>`, `<FILE>`, `<FORMAT>` and `<DATASET>`
/// are placeholders the user fills, never a compiled ticker (the owner's ruling of 2026-11-13, "no
/// hardcoded symbols"). `--from` and `--to` are printed because a run cannot go without them:
/// `ProfileData::from`/`to` have no default, and the engine refuses a profile built without them
/// ("missing field `from`", measured on a lane 2026-11-13). `--cash` is printed so the balance is
/// visible, though a flags-only run left without it starts with
/// `vike_model::run_request::profile::DEFAULT_RUN_CASH`
/// (`crates/vike-trader/src/cmd/backtest/run_args.rs`'s `implied_defaults`, the simulator's default too).
///
/// ⚠ **No data ships, so the first thing said is that the store is EMPTY.** `init` writes strategies,
/// presets and READMEs; it writes NO market data and no run profile (the owner's rulings of
/// 2026-11-13: "no demo or fake data", and no example profiles — a profile is the user's own recipe).
/// A run over a slice the store does not hold completes with no trades and no explanation, so the
/// way to load REAL data comes before the run: the released `vike-trader data history import` of an
/// archive the user downloaded, a venue fetch through a datahub, or the published starter dataset.
///
/// ⚠ **The DATAHUB step comes first.** Since the owner closed the local read door on 2026-09-25
/// (decision 0084's amendment) every history READ goes through a datahub — a `--local` run moves the
/// ENGINE here, never the read — and `import` and a venue fetch ask one too. `vike-backend datahub`
/// with no environment resolves this project's `<project>/market_data/hist` (both sides through
/// `vike_paths::store_path`'s `resolve_store_root_from`) and binds loopback.
///
/// ⚠ **…and the DEVICE step comes before it.** Every hub ALWAYS authenticates against the project's
/// access list (decision 0288 item 8), and an empty list refuses every read as "no device
/// registered". On a server the install runs `backend mint-missing` at every start, before the
/// daemons; a box that starts its datahub by hand is its own supervisor, so the user runs the two
/// verbs that start does: `secrets init` (the settings database, empty) and `backend mint-missing`
/// (this box's device key, granted on its own list). Measured on a the latency box lane 2026-11-21: without
/// them a fresh project's first read was refused.
///
/// ⚠ **…and the venue's LIST before a run.** A run and a fetch name an instrument by the venue's kept
/// list (decision 0290 item 5), which `data catalog refresh` writes through the gatewayhub; a run over
/// a venue with none is refused naming that verb, the published dataset's run included (measured on
/// the same lane). So the gatewayhub starts beside the datahub, on the keys `backend mint-missing`
/// minted, and the refresh comes before the bars.
fn next_steps() -> Vec<Step> {
    let mut run = Hint::new(
        &[
            "vike-trader",
            "backtest",
            "run",
            "--local",
            "--strategy",
            "<FILE>",
            "--venue",
            "<VENUE>",
            "--symbol",
            "<SYMBOL>",
            "--interval",
            "<INTERVAL>",
            "--from",
            "<FROM>",
            "--to",
            "<TO>",
            "--cash",
            "<CASH>",
        ],
        "",
    );
    run.wrap_at = Some(6);
    vec![
        Step {
            say: "no market data ships: the store holds NOTHING until you load real bars. Every hub \
                  admits only a device on\nthis project's access list, so give this box its device \
                  key, then start this project's datahub and gatewayhub\n(loopback only; leave each \
                  running in a terminal of its own):"
                .into(),
            run: vec![
                Hint::new(&["vike-trader", "secrets", "init"], "the settings database, empty"),
                Hint::new(
                    &["vike-trader", "backend", "mint-missing"],
                    "this box's device key, on its own access list",
                ),
                Hint::new(&["vike-backend", "datahub"], "serves this project's store"),
                Hint::new(&["vike-backend", "gatewayhub"], "the one daemon that reaches a venue"),
            ],
        },
        Step {
            say: "a run and a fetch name an instrument by the venue's own list, kept in this project: \
                  fetch it once per venue\n(a public read, no venue account):"
                .into(),
            run: vec![Hint::new(
                &["vike-trader", "data", "catalog", "refresh", "--venue", "<VENUE>"],
                "",
            )],
        },
        Step {
            say: "then load real bars: import an archive you downloaded onto this box, or fetch a \
                  venue's history:"
                .into(),
            run: vec![
                Hint::new(
                    &["vike-trader", "data", "history", "import", "<FORMAT>", "<DATASET>"],
                    "a vendor archive, read on the datahub's box",
                ),
                Hint::new(
                    &[
                        "vike-trader",
                        "data",
                        "history",
                        "fetch",
                        "<VENUE>:<SYMBOL>:<INTERVAL>",
                        "--days",
                        "180",
                    ],
                    "asks the datahub (--addr names another)",
                ),
            ],
        },
        Step {
            say: "...or the published dataset, with no venue account (`vike-trader data history ls` then \
                  names its venue, whose list\nthe refresh above must have kept):"
                .into(),
            run: vec![Hint::new(
                &["vike-trader", "data", "history", "fetch", "--source", "starter"],
                "real bars, over plain HTTPS",
            )],
        },
        Step {
            say: format!(
                "then run a strategy FILE over the bars you loaded — no profile needed (a profile is \
                 your own recipe: the Studio saves one, or --write-profile keeps what flags built);\n\
                 <FROM> and <TO> are UTC hours (YYYY-MM-DDTHH) inside those bars, <CASH> the \
                 starting balance ({DEFAULT_RUN_CASH} when --cash is left out):"
            ),
            run: vec![run],
        },
    ]
}

#[cfg(test)]
mod init_tests;
