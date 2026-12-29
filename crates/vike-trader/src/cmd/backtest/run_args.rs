//! The `run` grammar: the sugar table, the `params` refusals and the parser.
//!
//! ⚠ A `--set` key's FIRST segment is checked against the model's
//! `vike_model::run_request::profile::PROFILE_TOP_LEVEL_KEYS` less its last key, `inputs` (its keys
//! are series names like `7203.T`, which `--set` would split on `.`), cut where it is read
//! (`RunCommand::into_args`'s `--set` arm and `crate::surface`'s `profile_top_level_keys` row), so
//! this crate keeps no copy of the profile's keys. The top level is `deny_unknown_fields` and moves
//! roughly never, so that refusal is never a false one and catches the commonest typo class
//! (`--set egnine.fee_rate=…`) before any dial; everything below it is serde's to refuse.
//! `crates/vike-trader/src/cmd/backtest/tests/preset_and_set.rs`'s
//! `the_set_tables_are_todays_fourteen_in_todays_order` pins both cuts.

use std::sync::LazyLock;

use vike_client::refusals::RefusalClientBacktestCall;
use vike_model::run_request::decide::DecideMode;
use vike_model::run_request::flag_vocab;
use vike_model::run_request::profile::{DEFAULT_RUN_CASH, PROFILE_TOP_LEVEL_KEYS};
use vike_model::run_request::replay::ReplayKind;
use vike_model::{CommissionUnit, SlippageUnit};

use crate::exit::CliError;

#[cfg(doc)]
use super::profile::set_profile_key;
use super::profile::{axis_knob, looks_like_a_search_axis, parse_scalar};
use super::{Args, Origin, Override};
use crate::refusals::RefusalCliFlag;

/// How a sugar flag's raw text becomes a `toml::Value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Through [`parse_scalar`], keeping the value's TOML type. Byte-identical to the `--set`
    /// spelling by construction — which is what spec §15.2's gate asserts.
    Scalar,
    /// As a `toml::Value::String`, verbatim.
    ///
    /// ⚠ REQUIRED, not a preference. `ProfileData::from` and `ProfileData::to` are declared `String`, so a
    /// bare epoch-ms (`--from 0`) typed by [`parse_scalar`] would land as an INTEGER and be a
    /// serde type error. The residual is stated rather than implied: `--from 0` works while
    /// `--set data.from=0` does not, so these flags are not pure sugar for their `--set` spelling
    /// on a value that is itself a TOML scalar. That divergence is an argument FOR the flag.
    Str,
    /// Comma-split into an array of strings. `data.symbols` is `Vec<String>`.
    StrList,
}

/// One named sugar flag and the profile key it resolves to.
#[derive(Debug, Clone, Copy)]
pub struct Sugar {
    pub flag: &'static str,
    pub key: &'static str,
    pub shape: Shape,
}

/// Spec §5.2's selection surface — *"the minimum that must work with no file"* — as a table rather
/// than ten hand-written parse arms.
///
/// ⚠ **They are sugar, not a second path** (§5.2): each resolves to the same key its `--set`
/// spelling would, and reaches the same [`set_profile_key`] call, so the two cannot disagree about
/// WHERE a value lands. They can disagree about its TYPE — see [`Shape::Str`].
///
/// ⚠ `--align` from §5.2 is deliberately ABSENT. `ProfileData` declares no `align` field and no
/// alignment code exists: stage 0 shipped `strict` as `refuse_ragged_series` returning a named
/// `HarnessError::Data`, and `ffill`/`intersect` would be new engine-lane work in
/// `crates/vike-backtest/src/run/dispatch.rs`'s `load_profile_bars`, not a flag. §9.2 is half
/// closed; this surface does not pretend the other half is a command-line problem.
///
/// ⚠ `--kind` is ABSENT from §5.2's table and present here, because `ProfileData::kind` is the one
/// `[data]` field with no serde default: a profile built from §5.2's flags alone cannot parse.
///
/// Every row is gated against the real loader by
/// `crates/vike-trader/tests/cli_verbs/backtest_flags_schema.rs`'s
/// `every_sugar_key_is_accepted_by_the_profile_loader_at_the_shape_it_writes`, which iterates THIS
/// array — so a flag added outside it would be ungated. Widen the length; do not add a sibling
/// const.
///
/// ⚠ **`--decide` is the eleventh row and the first that is not a §5.2 SELECTION knob.** It writes
/// `run.decide`, the cross-section mode `vike_model::run_request::decide::DecideMode` names, and
/// it is here rather than as a bespoke arm for the reason this table exists: the flag and its `--set
/// run.decide=…` spelling then reach the same key through the same applier, and the schema gate
/// above covers it by construction. Its VALUE is spelling-checked against `DecideMode::WORDS` in
/// the `Shape::Str` arm of `parse_run_args` (ASCII case folded, as the engine folds it) and then
/// forwarded verbatim.
pub const SUGAR: [Sugar; 10] = [
    Sugar { flag: "--venue", key: "data.venue", shape: Shape::Str },
    Sugar { flag: "--symbol", key: "data.symbols", shape: Shape::StrList },
    Sugar { flag: "--interval", key: "data.interval", shape: Shape::Str },
    Sugar { flag: "--from", key: "data.from", shape: Shape::Str },
    Sugar { flag: "--to", key: "data.to", shape: Shape::Str },
    Sugar { flag: "--kind", key: "data.kind", shape: Shape::Str },
    Sugar { flag: "--strategy", key: "strategy.file", shape: Shape::Str },
    // The SDK the `.rs` file is built against for this run (decision 0296), an integer.
    Sugar { flag: "--sdk", key: "strategy.sdk", shape: Shape::Scalar },
    Sugar { flag: "--cash", key: "account.initial_capital", shape: Shape::Scalar },
    // ⚠ `Shape::Str`, and REQUIRED to be: `ProfileBacktestRun::decide` is declared `Option<String>`, so a
    // value typed through `parse_scalar` would land as whatever TOML type it looked like. The two
    // spellings are lowercase words, so nothing here would change today — which is exactly the
    // reason to declare the shape from the SCHEMA rather than from the values.
    Sugar { flag: "--decide", key: "run.decide", shape: Shape::Str },
];

/// The value THIS side supplies because the schema declares no default and the flag surface has
/// no other way to say it. Applied LAST and only where nothing else set the key
/// ([`Origin::Implied`]).
///
/// * **`data.kind = "bar"`** — `ProfileData::kind` has no `#[serde(default)]`, and spec §5.2's flag
///   table has no `--kind` at all, so following it literally produces a profile that cannot parse.
///   `bar` is what a no-file run means in every shipped profile but the tick ones. ⚠ The cost is
///   that forgetting `--kind tick` silently produces a bar run — mitigated because every tick-only
///   knob is a NAMED far-side refusal (`run.feed_latency is tick-mode only: …`), so the mistake
///   is loud exactly where it changes an answer.
///
/// * **`account.initial_capital =` [`DEFAULT_RUN_CASH`]** — `ProfileAccount::initial_capital` has no `#[serde(default)]` and
///   `[account]` itself is required, so a flags-only run without `--cash` built a profile the far side
///   refused (`missing field account`; with any `--set account.*`, `missing field initial_capital`). The simulator's
///   own engine default reads the same model constant, so a flags-only run and an engine left at its
///   default start from one cash, and `--show-effective` prints the row with this reason.
fn implied_defaults() -> Vec<Override> {
    vec![
        Override {
            key: "data.kind".to_string(),
            value: toml::Value::String(ReplayKind::Bar.word().to_string()),
            origin: Origin::Implied("no --kind and no profile said otherwise"),
        },
        Override {
            key: "account.initial_capital".to_string(),
            value: toml::Value::Float(DEFAULT_RUN_CASH),
            origin: Origin::Implied("no --cash and no profile said otherwise"),
        },
    ]
}

/// What `backtest run --fee` is told: a run's commission is a strategy parameter (the owner's ruling
/// of 2026-11-18), set as any other, and the flag maps onto nothing. The unit words are the model's
/// (`CommissionUnit::WORDS`), joined when first read: stable Rust has no `const` string joining.
pub(super) static FEE_RETIRED: LazyLock<RefusalCliFlag> = LazyLock::new(|| {
    let units: Vec<&str> = CommissionUnit::WORDS.iter().map(|(word, _)| *word).collect();
    RefusalCliFlag::FeeRetired { units: units.join("|") }
});

/// What `backtest run --slippage` is told, for the same reason as [`FEE_RETIRED`], its unit words the
/// model's (`SlippageUnit::WORDS`).
pub(super) static SLIPPAGE_RETIRED: LazyLock<RefusalCliFlag> = LazyLock::new(|| {
    let units: Vec<&str> = SlippageUnit::WORDS.iter().map(|(word, _)| *word).collect();
    RefusalCliFlag::SlippageRetired { units: units.join("|") }
});

/// The flags `backtest params` REFUSES BY NAME rather than silently drops.
///
/// That sub-verb prints the knobs a Rhai script or a strategy file declares, as the backtesthub
/// reads them: no store, no engine, and no profile to build either. A flag it accepted would have
/// configured nothing, and the operator would believe otherwise.
///
/// ⚠ They are refused BY NAME rather than falling into the unknown-argument arm, and that is not
/// decoration: every one of these EXISTS on this sub-verb's sibling `run`, so "unknown argument"
/// would tell an operator the flag does not exist — which is false, and sends them looking in the
/// wrong place. `crate::cmd::data`'s `refuse_foreign_flags` argues the same rule one shape over.
///
/// ⚠ It is a CONST rather than a literal inside the loop because the refusal and its test used to
/// be two separate literal arrays, and stage 2 added fourteen flags to the surface. Two lists that
/// must grow together fourteen times is how one of them ends up short. `parse_read` drives its
/// refusal from this through [`refuse_a_run_flag_on_params`], and
/// `params_refuses_every_flag_on_the_roster` iterates the same const.
///
/// ⚠ **`--profile` and `--preset` JOINED this roster in stage 3 and were deliberately absent
/// before it.** Under `--list-params` they were excused because a run and a discovery over the
/// SAME command line had to stay spellable. Under a sub-verb that argument is gone — the two are
/// no longer the same command line — so refusing them is the correct tightening.
///
/// ⚠ **Three rows LEFT it when stages 3 and 4 were merged, and each left because the surviving
/// `params` accepts the flag.** Stage 3 and stage 4 built this sub-verb in parallel and disagreed
/// about its surface: stage 3's took `--script` alone, stage 4's took `--script | --strategy` and
/// rendered a `--json` document (`crate::cmd::backtest::params`, whose module doc argues the two sources).
/// Stage 4's is the one that shipped — it is the richer verb and it carried the fix (to the
/// since-deleted `SCRIPT_ONLY` roster) a review round found — so `--strategy` and `--json` are now
/// VALID here and cannot be refused.
/// `--addr` left for a different reason: it is still refused on `params`, by
/// `refuse_foreign_read_flags`'s `strategies_only` roster, whose message names the one reading
/// verb that dials a daemon. A flag refused twice with two messages is a flag whose two refusals
/// can disagree.
pub(crate) const PARAMS_REFUSED: &[&str] = &[
    "--profile",
    "--preset",
    "--local",
    "--set",
    "--engine",
    "--rank-by",
    "--optimizer",
    "--euler-depth",
    "--trials",
    "--seed",
    // The §5.2 selection flags: a discovery builds no profile at all, so a selection it accepted
    // would have described a run that never happened. ⚠ `--strategy` is NOT among them any more —
    // on this sub-verb it names the ROSTER ENTRY whose knobs are being listed, not a run's
    // strategy.
    "--venue",
    "--symbol",
    "--interval",
    "--from",
    "--to",
    "--kind",
    "--cash",
    "--fee",
    "--slippage",
    // ⚠ Not a §5.2 selection flag but refused for the identical reason: it writes `run.decide`
    // into a profile, and `params` builds no profile at all.
    "--decide",
    "--param",
    "--write-profile",
    "--show-effective",
    "--explain-data",
    "--require-coverage",
    "--max-gap",
    "--on-gap",
    "--universe",
];

/// The refusal `parse_read` hands back for a run-only flag typed on `params`.
///
/// ⚠ It is a FUNCTION rather than an arm written inline because stage 3 shipped it inside a
/// `parse_params_args` that no longer exists — that sub-verb's parser is `parse_read` now, one
/// loop shared with the other seven reading verbs — and the sentence is the part worth keeping:
/// every flag on [`PARAMS_REFUSED`] EXISTS on this sub-verb's sibling `run`, so "unknown option"
/// would tell an operator the flag does not exist, which is false and sends them looking in the
/// wrong place.
pub(crate) fn refuse_a_run_flag_on_params(flag: &str) -> RefusalCliFlag {
    RefusalCliFlag::RunFlagOnParams { flag: flag.to_string() }
}

/// `backtest run`'s arguments, as `clap` reads them: every profile-building flag, raw.
///
/// ⚠ **The sugar flags are declared here once more than [`SUGAR`] declares them**, because a
/// `#[derive]` names its fields; `the_run_command_declares_every_sugar_flag` holds the two equal in
/// both directions, so a row added to the table without a field (or the reverse) fails a test
/// instead of a reader. What each flag MEANS is still the table's (`Shape`, the key it lands on).
///
/// ⚠ A flag that is given twice is refused by `clap` — it used to overwrite silently, so
/// `--venue a --venue b` ran `b` and nobody saw `a` go. The repeatable ones are `--set`, `--param`
/// and `--symbol`.
// (`//` rather than `///` below the first paragraph: `clap` would print a doc comment as help.)
#[derive(clap::Args, Debug)]
#[command(
    about = "Compute a backtest: ship a profile to the backtesthub, or run the engine here",
    long_about = None
)]
pub(super) struct RunCommand {
    #[arg(
        long,
        value_name = "PATH",
        help = "a profile .toml: the BASE that every other flag then overrides. Optional — flags \
                BUILD a profile"
    )]
    profile: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "a preset .toml, merged into the shipped profile's [strategy.params]"
    )]
    preset: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "no longer supported on `run`: refused, put the strategy in a file under strategies/",
        hide = true
    )]
    script: Option<String>,
    #[arg(
        long,
        value_name = "HOST:PORT",
        help = "the backtesthub to dial (`vike-backend backtesthub --addr`, not the datahub); \
                unwritten, it falls through config.backtest_addr to 127.0.0.1:7880"
    )]
    addr: Option<String>,
    #[arg(
        long,
        help = "run the standalone engine on THIS machine instead of shipping the profile to a \
                daemon (the history still comes from a datahub)"
    )]
    local: bool,
    #[arg(
        long,
        value_name = "PATH",
        help = "with --local: name the standalone engine outright instead of searching for it"
    )]
    engine: Option<String>,
    #[arg(
        long,
        help = "print the report JSON verbatim, as the server emitted it, instead of rendering it"
    )]
    json: bool,
    #[arg(
        long,
        help = "answer a single backtest's or a parameter search's WHOLE report (the forecasts, and \
                every closed trade when the profile writes [report] closed_trades_list = true) instead \
                of its summary (every metric and the equity curve thinned; a search's points as their \
                overrides and metric tables; the trades and the whole curve stay on the backtesthub). \
                The default changed on 2026-11-18, a search's on 2026-11-19: a script that reads trades \
                (`closed_trades.trades`) from this command's output must pass --whole, and since \
                2026-12-28 its profile must keep the list"
    )]
    whole: bool,
    #[arg(
        long,
        help = "run the backtest even when the backtesthub saved an IDENTICAL run it could answer from \
                (same profile, strategy text and build, its data unchanged): a measurement, or a strategy \
                you know answers otherwise each time. The run is saved as any other. --local always runs"
    )]
    fresh: bool,
    // ⚠ Refused BY NAME since 2026-09-25, on BOTH arms and before `--local` is consulted, with its
    // replacement named: every history read goes through a datahub (decision 0084), so the
    // directory this flag used to name is served by a datahub started beside the run. Never
    // "unknown argument" — somebody who typed it believes a directory will be read.
    #[arg(long, hide = true, num_args = 0..=1)]
    store: Option<Option<String>>,
    // `--set dotted.key=value`, REPEATABLE — the universal channel (spec decision 6: ~90 engine
    // knobs would otherwise want ~90 flags).
    //
    // ⚠ Only the FIRST segment is checked (see this module's doc). A full-key schema check
    // is impossible from this crate and the far side's `deny_unknown_fields` names the valid set
    // better than a local roster could — at the cost of one round trip and exit rung 1 rather
    // than 2.
    //
    // ⚠ `strategy.params.*` and `paramscan.*` accept ANY key at PARSE: their serde types are the
    // free-form bags `Params` and `Option<Params>`, MEASURED by
    // `crates/vike-trader/tests/cli_verbs/backtest_flags_schema.rs`'s `the_untyped_subtrees_accept_any_key`.
    // A `strategy.params` key the strategy file's header does not declare is refused later, when the
    // file is read (`profile.strategy.params.refused`, `crates/vike-backtest/src/run/profile.rs`'s
    // `accept_text`).
    #[arg(
        long,
        value_name = "KEY=VALUE",
        action = clap::ArgAction::Append,
        help = "any profile key, as <table>.<key>=<value>; repeatable"
    )]
    set: Vec<String>,
    // The §5.2 selection sugar, one field per row of [`SUGAR`].
    #[arg(long, value_name = "NAME", help = "sugar for data.venue")]
    venue: Option<String>,
    // `--symbol` is repeatable AND comma-splitting, and folds into ONE `data.symbols` override.
    #[arg(
        long,
        value_name = "SYM[,SYM]",
        action = clap::ArgAction::Append,
        help = "sugar for data.symbols; repeatable and comma-splitting"
    )]
    symbol: Vec<String>,
    #[arg(
        long,
        value_name = "INTERVAL",
        help = "sugar for data.interval (30s, 5m, 1h, 1d; 60t: a bar of every 60 trades)"
    )]
    interval: Option<String>,
    #[arg(long, value_name = "WHEN", help = "sugar for data.from")]
    from: Option<String>,
    #[arg(long, value_name = "WHEN", help = "sugar for data.to")]
    to: Option<String>,
    #[arg(long, value_name = "bar|tick", help = "sugar for data.kind")]
    kind: Option<String>,
    #[arg(
        long,
        value_name = "FILE",
        help = "sugar for strategy.file: the strategy file's path under the backtesthub's \
                strategies/ folder"
    )]
    strategy: Option<String>,
    #[arg(
        long,
        value_name = "N",
        help = "sugar for strategy.sdk: build the .rs strategy file against SDK N for this run, \
                over the file's own `[strategy] sdk` pin"
    )]
    sdk: Option<String>,
    #[arg(long, value_name = "N", help = "sugar for account.initial_capital")]
    cash: Option<String>,
    // Answered with their replacements rather than called unknown: a run's commission and slippage
    // are strategy params now (`FEE_RETIRED`, `SLIPPAGE_RETIRED`).
    #[arg(
        long,
        value_name = "RATE",
        help = "retired: commission is a strategy param, --set strategy.params.commission.percent=<amount>"
    )]
    fee: Option<String>,
    #[arg(
        long,
        value_name = "RATE",
        help = "retired: slippage is a strategy param, --set strategy.params.slippage.percent=<amount>"
    )]
    slippage: Option<String>,
    #[arg(long, value_name = "sequential|simultaneous", help = "sugar for run.decide")]
    decide: Option<String>,
    // `--param k=v`, REPEATABLE — sugar for `--set strategy.params.<k>=<v>`, reaching the same key
    // through the same applier.
    //
    // ⚠ NOT validated HERE: `ProfileStrategy::params` is a free-form `Params` bag. The side that reads
    // the strategy file refuses a key its header does not declare (`profile.strategy.params.refused`,
    // `crates/vike-backtest/src/run/profile.rs`'s `accept_text`), so `--param typo=1` is refused there.
    //
    // ⚠ The RANGE forms of §5.4 (`k=lo:hi:step`, `k=[a,b]`) are REFUSED rather than taken as
    // strings. A range declares a search AXIS, and `declares_a_paramscan_grid` runs on the
    // REWRITTEN text — so a `--param` that wrote a `[sweep]` table would silently reroute the
    // request from `RunBacktest` to `RunParamscanProfile` and change the response DOCUMENT, with
    // nothing in the output saying so.
    #[arg(
        long,
        value_name = "K=V",
        action = clap::ArgAction::Append,
        help = "sugar for --set strategy.params.<k>=<v>; repeatable"
    )]
    param: Vec<String>,
    // The five SEARCH flags, absorbed from the deleted `vike-trader sweep` (ruling 13). The two
    // SELECTORS are spelling-checked after the parse through the shared vocabulary; the three
    // method KNOBS are forwarded verbatim and judged by the engine.
    #[arg(long, value_name = "METRIC", help = "which metric orders a parameter search's rows")]
    rank_by: Option<String>,
    #[arg(
        long,
        value_name = "METHOD",
        help = "the parameter-search method: grid|euler|tpe|genetic"
    )]
    optimizer: Option<String>,
    #[arg(long, value_name = "N", help = "euler search depth (forwarded; the engine judges it)")]
    euler_depth: Option<String>,
    #[arg(long, value_name = "N", help = "search trials (forwarded; the engine judges it)")]
    trials: Option<String>,
    #[arg(long, value_name = "N", help = "search seed (forwarded; the engine judges it)")]
    seed: Option<String>,
    // ⚠ Answered with its replacement rather than called unknown. It was a MODE FLAG on this verb
    // for months.
    #[arg(long, hide = true)]
    list_params: bool,
    #[arg(
        long,
        value_name = "PATH",
        help = "write the profile these flags built to PATH (refusing an existing one), then run"
    )]
    write_profile: Option<String>,
    #[arg(
        long,
        help = "print the resolved profile with each override's origin, then stop (exit 0, no dial)"
    )]
    show_effective: bool,
    // ── the data plane's five, every one of them sugar for a `[data]` key ────────────────────────
    //
    // Each pushes an `Override` built by the data module rather than assembled here, and the reason
    // is not tidiness: the VALUE GRAMMAR of `--on-gap` and `--universe` is the roster the profile
    // loader itself checks, so the check and the key it writes belong in one place.
    #[arg(long, help = "resolve the data slice, report what the store holds for it, then stop")]
    explain_data: bool,
    #[arg(long, help = "refuse a run whose window the store does not cover")]
    require_coverage: bool,
    #[arg(
        long,
        value_name = "SPAN",
        help = "how much of the window an armed gate tolerates missing in one span"
    )]
    max_gap: Option<String>,
    #[arg(
        long,
        value_name = "refuse|warn|run",
        help = "what an armed coverage gate DOES about a finding"
    )]
    on_gap: Option<String>,
    #[arg(
        long,
        value_name = "declared|covered|strict",
        help = "point-in-time membership: the survivorship defence"
    )]
    universe: Option<String>,
}

impl RunCommand {
    /// The raw value of the sugar flag spelled `flag` (a row of [`SUGAR`]), other than `--symbol`.
    fn sugar_value(&self, flag: &str) -> Option<&str> {
        match flag {
            "--venue" => self.venue.as_deref(),
            "--interval" => self.interval.as_deref(),
            "--from" => self.from.as_deref(),
            "--to" => self.to.as_deref(),
            "--kind" => self.kind.as_deref(),
            "--strategy" => self.strategy.as_deref(),
            "--sdk" => self.sdk.as_deref(),
            "--cash" => self.cash.as_deref(),
            "--decide" => self.decide.as_deref(),
            _ => None,
        }
    }

    /// Everything `run` decides about its own command line AFTER the parse. ⚠ It parses the tail
    /// AFTER the `run` word has been taken, so the first thing it sees is a flag.
    ///
    /// ⚠ A `--script` is refused LAST, on the REFUSAL rung: no inline source rides a profile any more
    /// (`vike_client::refusals::RefusalClientBacktestCall`; it used to ride as `[strategy.params].src`, which
    /// the run dropped unread). Every rule above it stays a usage error, so a malformed command line is
    /// still answered as one first, and nothing is read or dialled either way.
    pub(super) fn into_args(self) -> Result<Args, CliError> {
        let script = self.script.is_some();
        let args = self.read_args().map_err(CliError::usage)?;
        if script {
            let refusal = RefusalClientBacktestCall::ScriptUnsupported { argument: "--script" };
            return Err(CliError::refused(refusal.rendered()));
        }
        Ok(args)
    }

    /// [`RunCommand::into_args`]'s usage rules: every one a usage error.
    fn read_args(self) -> Result<Args, String> {
        // Answered with their replacements, before anything else is judged.
        if self.list_params {
            return Err(RefusalCliFlag::ListParamsRetired.rendered());
        }
        if self.store.is_some() {
            return Err(flag_vocab::store_flag_removed("backtest run"));
        }
        if self.fee.is_some() {
            return Err(FEE_RETIRED.rendered());
        }
        if self.slippage.is_some() {
            return Err(SLIPPAGE_RETIRED.rendered());
        }
        let mut overrides: Vec<Override> = Vec::new();
        let mut symbols: Vec<String> = Vec::new();

        for pair in &self.set {
            let (key, raw) = pair.split_once('=').ok_or_else(|| {
                RefusalCliFlag::SetNotKeyValue { pair: pair.to_string() }.rendered()
            })?;
            let head = key.split('.').next().unwrap_or("");
            // Every top-level key but the model's last, `inputs` (series names `--set` splits on `.`).
            let (tables, _inputs) =
                PROFILE_TOP_LEVEL_KEYS.split_at(PROFILE_TOP_LEVEL_KEYS.len() - 1);
            if !tables.contains(&head) {
                return Err(RefusalCliFlag::SetUnknownTable {
                    key: key.to_string(),
                    head: head.to_string(),
                    tables: tables.join(", "),
                }
                .rendered());
            }
            // A search AXIS (`paramscan.<k>` / `sweep.<k>`) reads through the ONE axis reader the
            // Studio's Sweep grid uses, so `5, 10` and `[5, 10]` both sweep two values;
            // `build_profile_toml` types it against the knob it sweeps once the profile is in hand.
            let value = match axis_knob(key) {
                Some(_) => toml::Value::try_from(vike_config::params_text::parse_axis(raw, None))
                    .map_err(|e| {
                    format!("--set {key}: the axis does not render as TOML: {e}")
                })?,
                None => parse_scalar(raw),
            };
            overrides.push(Override { key: key.to_string(), value, origin: Origin::Set });
        }

        // The §5.2 selection sugar, driven from `SUGAR` so a flag cannot exist without a key.
        //
        // ⚠ `--symbol` is the one row that does NOT push here: it is repeatable and
        // comma-splitting, and accumulates into `symbols` for a SINGLE override pushed after the
        // loop.
        for s in SUGAR.iter() {
            if s.flag == "--symbol" {
                for raw in &self.symbol {
                    for part in raw.split(',') {
                        let t = part.trim();
                        if t.is_empty() {
                            return Err(RefusalCliFlag::SymbolEmptyElement {
                                raw: raw.to_string(),
                            }
                            .rendered());
                        }
                        symbols.push(t.to_string());
                    }
                }
                continue;
            }
            let Some(raw) = self.sugar_value(s.flag) else { continue };
            match s.shape {
                Shape::StrList => {}
                Shape::Scalar => overrides.push(Override {
                    key: s.key.to_string(),
                    value: parse_scalar(raw),
                    origin: Origin::Sugar(s.flag),
                }),
                Shape::Str => {
                    let v = raw.trim().to_string();
                    // The three rosters this side CAN check, and nothing more.
                    // A bar width, or a trade-count word (`60t`, decision 0315).
                    if s.flag == "--interval"
                        && vike_marketdata::interval::interval_ms(&v).is_none()
                        && vike_marketdata::interval::count_of(&v).is_none()
                    {
                        return Err(RefusalCliFlag::IntervalInvalid { v }.rendered());
                    }
                    if s.flag == "--kind" {
                        one_of(s.flag, &v, &ReplayKind::WORDS)?;
                    }
                    // `--decide` against the model's ONE roster, `DecideMode`, in the engine's own
                    // match rule (`decide_mode` folds ASCII case), so a typo is a local usage error
                    // rather than a spawn or a round trip. The value still travels VERBATIM: the
                    // engine resolves it, this side only spells it.
                    if s.flag == "--decide" && DecideMode::parse(&v).is_none() {
                        return Err(RefusalCliFlag::ValueNotInRoster {
                            flag: s.flag,
                            roster: DecideMode::WORDS.join("|"),
                            value: v,
                        }
                        .rendered());
                    }
                    overrides.push(Override {
                        key: s.key.to_string(),
                        value: toml::Value::String(v),
                        origin: Origin::Sugar(s.flag),
                    });
                }
            }
        }

        for pair in &self.param {
            let (key, raw) = pair.split_once('=').ok_or_else(|| {
                RefusalCliFlag::ParamNotKeyValue { pair: pair.to_string() }.rendered()
            })?;
            // ⚠ The EMPTY key is refused HERE rather than left to `set_profile_key`, and the reason
            // is the message. `--param =1` builds the dotted key `strategy.params.`, whose
            // trailing empty segment that function refuses — in the `--set` GRAMMAR's own words,
            // naming a flag the operator never typed.
            if key.trim().is_empty() {
                return Err(RefusalCliFlag::ParamEmptyKey { pair: pair.to_string() }.rendered());
            }
            if key.contains('.') {
                return Err(RefusalCliFlag::ParamNestedKey { key: key.to_string() }.rendered());
            }
            if looks_like_a_search_axis(raw) {
                return Err(RefusalCliFlag::ParamRange {
                    key: key.to_string(),
                    raw: raw.to_string(),
                }
                .rendered());
            }
            overrides.push(Override {
                key: format!("strategy.params.{key}"),
                value: parse_scalar(raw),
                origin: Origin::Sugar("--param"),
            });
        }

        // The two SELECTORS are spelling-checked through the shared vocabulary, which owns the
        // roster AND the match rule and returns the CANONICAL member — what both fields forward.
        // `--rank-by` also takes any metric id of the catalog: `rank_by_word` owns that set.
        let rank_by = self
            .rank_by
            .as_deref()
            .map(|v| vike_analytics::paramscan::rank_by_word(v).map(str::to_string))
            .transpose()?;
        let optimizer = self
            .optimizer
            .as_deref()
            .map(|v| flag_vocab::accept_value("--optimizer", v))
            .transpose()?;

        // ── the data plane's five ─────────────────────────────────────────────────────────────
        if self.explain_data {
            overrides.push(crate::cmd::data::explain_data_override());
        }
        if self.require_coverage {
            overrides.push(crate::cmd::data::require_coverage_override());
        }
        if let Some(v) = &self.max_gap {
            overrides.push(crate::cmd::data::max_gap_override(v)?);
        }
        if let Some(v) = &self.on_gap {
            overrides.push(crate::cmd::data::on_gap_override(v)?);
        }
        if let Some(v) = &self.universe {
            overrides.push(crate::cmd::data::universe_override(v)?);
        }

        // ⚠ `--symbol` is REPEATABLE and comma-splitting, so every occurrence folds into ONE
        // `data.symbols` override here rather than one per occurrence — `data.symbols` is a list,
        // and a per-occurrence override would leave only the last.
        if !symbols.is_empty() {
            overrides.push(Override {
                key: "data.symbols".to_string(),
                value: toml::Value::Array(symbols.into_iter().map(toml::Value::String).collect()),
                origin: Origin::Sugar("--symbol"),
            });
        }
        overrides.extend(implied_defaults());

        // A `--script` alone is a run asked for too, so it reaches its own refusal (`into_args`).
        if self.profile.is_none()
            && !overrides.iter().any(|o| !matches!(o.origin, Origin::Implied(_)))
            && self.preset.is_none()
            && self.script.is_none()
        {
            // ⚠ THE INVERSION'S ONE REMAINING REQUIREMENT (spec §5.3). `--profile` is optional:
            // flags build a profile. What cannot be run is a command line carrying neither a file
            // nor anything to build one FROM — it would ship an empty document and fail on the far
            // side after a dial, which is a worse answer than this one.
            //
            // ⚠ The predicate skips `Origin::Implied` entries: `implied_defaults` populates
            // `overrides` unconditionally, so `overrides.is_empty()` is never true and would make
            // this check dead. The question is whether the operator asked for anything, not
            // whether the vector has rows in it.
            //
            // ⚠ This list is the profile-BUILDING inputs and nothing else. `--json`, `--addr`,
            // `--local` and the search knobs configure a run; they do not describe one.
            return Err(RefusalCliFlag::NothingToRun.rendered());
        }

        // ⚠ The two RUN MODES are exclusive, and each refuses the other's exclusive flags rather
        // than ignoring them. An `--engine` that reached a remote run would name a binary on the
        // wrong machine; an `--addr` typed beside `--local` says the operator believes they are
        // talking to a server. Silently dropping either is how somebody comes to believe a run
        // used a store, or a host, that it never touched.
        if self.local {
            if self.addr.is_some() {
                return Err(RefusalCliFlag::AddrBesideLocal.rendered());
            }
        } else if self.engine.is_some() {
            // `--store` sat beside it in a two-row loop until 2026-09-25; it is refused on BOTH
            // arms now, so this is the one flag left that only the local arm accepts.
            return Err(RefusalCliFlag::EngineWithoutLocal.rendered());
        }
        // ⚠ **The search knobs used to be refused on the remote arm above, and stage 7 deleted that
        // refusal.** `Request::RunParamscanProfile` carries a `search` selector now, so
        // `--optimizer`, `--euler-depth`, `--trials`, `--seed` and `--rank-by multi` are not usage
        // errors on the remote route any more. A daemon too old to honour one is refused BY NAME,
        // without sending, by `BacktesthubClient::run_paramscan_profile` against
        // `vike_backtesthub_client::proto::FEATURE_SEARCH_METHOD`.

        Ok(Args {
            profile_path: self.profile,
            preset_path: self.preset,
            addr: self.addr,
            json: self.json,
            whole: self.whole,
            fresh: self.fresh,
            local: self.local,
            engine: self.engine,
            rank_by,
            optimizer,
            euler_depth: self.euler_depth,
            trials: self.trials,
            seed: self.seed,
            overrides,
            write_profile: self.write_profile,
            show_effective: self.show_effective,
        })
    }
}

/// Read `backtest run`'s argv tail (the arguments after `backtest run`) through the plane's own
/// parser, so a test meets the grammar an operator does.
#[cfg(test)]
pub(super) fn parse_run_args(
    argv: impl Iterator<Item = String>,
) -> Result<Args, crate::cmd::args::Stop> {
    let argv = std::iter::once("run".to_string()).chain(argv);
    match super::parse(argv)? {
        super::Sub::Run(cmd) => {
            cmd.into_args().map_err(|e| crate::cmd::args::Stop::message(super::BIN, e.message))
        }
        other => unreachable!("`run` parsed as {other:?}"),
    }
}

/// Validate one flag's value against a roster, returning it owned.
///
/// A SPELLING check, never a second implementation: what a value MEANS is computed by
/// `vike_backtest`, on whichever side runs. Catching a typo here is what makes it a local
/// usage error instead of a wasted round trip or a wasted spawn.
///
/// ⚠ **It serves `--kind` and nothing else now, and the narrowing is deliberate.** It used to
/// carry `--rank-by` and `--optimizer` too, against two local arrays; `--optimizer` goes through
/// `vike_model::run_request::flag_vocab`'s `accept_value` instead and `--rank-by` through
/// `vike_analytics::paramscan`'s `rank_by_word`, which own their roster AND their match rule and
/// accept every case the engine accepts. This helper's comparison stays EXACT, and
/// that is the correct rule for the one flag left: `--kind`'s value is written verbatim into the
/// profile TOML, so a `--kind BAR` accepted here would reach `ReplayKind`'s deserializer as a far
/// side refusal instead of a local one. A match rule is a per-flag fact — see
/// [`crate::surface::RosterRow`]'s `match_rule`, which exists because two rosters in this tree hold
/// the same spellings and disagree about what matches them.
fn one_of(flag: &'static str, value: &str, roster: &[&str]) -> Result<String, String> {
    if roster.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(RefusalCliFlag::ValueNotInRoster {
            flag,
            roster: roster.join("|"),
            value: value.to_string(),
        }
        .rendered())
    }
}
