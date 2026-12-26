//! A run's WHOLE typed answer as a summarized profile verb holds it, stamped with what the profile charged
//! ([`to_wire_cost_model`]): a single run's ([`whole_answer`]) and a walk-forward's ([`walkforward_answer`]); and
//! the server's `RunStudy` entry ([`run_study_local`]).
//!
//! ⚠ **The Studio verbs' entries stood here** (`run_slice_local`, `run_paramscan_local`, `run_walkforward_local`,
//! decoding the Studio's DTOs into a slice's profile beside the store). They went with the verbs (the research-cloud
//! plan's row 5.4): a Studio writes that profile itself (`vike_studio_core::studio_profile`) and sends it through the
//! profile verbs, so "a Studio run" and "a profile run" are one request, not two kept equal by a parity test.

use std::sync::Arc;

use vike_analytics::walkforward::WalkforwardResults;
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::run::tick_replay::ProfileDataSeries;
use vike_backtesthub_client::refusals::{RefusalBacktesthubLegacy, RefusalBacktesthubStudy};
use vike_backtesthub_client::wire_studio::{
    CostModelStampWire, TradingRecordWire, WalkforwardResultsWire,
};
use vike_data::HistoryStore;
use vike_hub_protocol::refusal::HubRefusal;
use vike_model::CommissionSchedule;
use vike_studio_core::cost_model::{FillMix, NOT_MODELLED, NoteStudioCostModel};
use vike_studio_core::wire_run::to_wire_walkforward_result;

/// **The profile that ran + the REALISED mix + the ranking (when anything was ranked) → the wire
/// stamp** (`docs/decisions/0063-the-studio-optimizer-derives-its-cost-model-and-declares-what-it-cannot.md`).
///
/// The ONE builder, so a single run and a walk cannot describe their cost models differently, and
/// every field is read off what the run used: the strategy's commission, resolved by the same
/// `vike_backtest::run::costs::run_costs` the harness charged with, and where the run states none each
/// symbol's venue table by its kept row, read by the same `vike_backtest::run::KeptRows::commissions` (the
/// owner's law of 2026-12-25).
///
/// - `"override"`: a `commission` param the run set (a params panel row), or a sweep `axes` over a
///   commission param, whose points each paid their own: `variant` then reads `varies by point` and
///   [`CostModelStampWire::reason`] names the axis;
/// - `"strategy"`: none set, and the strategy states one (`vike_model::Strategy::commission_stated`), which is
///   what it charged;
/// - `"derived"`: neither, and the venue's table charged at least one symbol by its kept row: `variant` and the
///   rates are the one schedule every symbol paid, else `varies by symbol` and zero rates (a symbol the table
///   charged nothing too, as the realism stamp's words name it), and [`CostModelStampWire::reason`] says each
///   symbol's in words and names each that had no row;
/// - `"none"`: nothing charged, so every fill paid no commission, said in [`CostModelStampWire::reason`]
///   with why (no kept list served, an option's row the table charges on its underlying, which a backtest does not
///   apply yet, or no symbol with a row the table charges).
///
/// [`NOT_MODELLED`] rides along unconditionally: a stamp that said only what IS modelled would
/// invite the reader to infer that nothing else exists.
pub fn to_wire_cost_model<'a>(
    profile: &ProfileBacktest,
    axes: impl IntoIterator<Item = &'a str>,
    mix: FillMix,
    rank_metric: Option<&str>,
) -> CostModelStampWire {
    let (swept, _) = vike_backtest::run::costs::swept_cost_params(axes);
    let costs = vike_backtest::run::costs::run_costs(profile).ok();
    let series = profile.data.resolved_series();
    let table = costs.as_ref().map(|c| profile.kept.commissions(c, &series)).unwrap_or_default();
    // The table's one schedule when every symbol paid it, else none (`varies by symbol`), as the realism stamp's words.
    let one_table = table
        .first()
        .map(|(_, s)| *s)
        .filter(|s| table.len() == series.len() && table.iter().all(|(_, t)| t == s));
    let schedule = match costs.as_ref() {
        Some(_) if !table.is_empty() => one_table,
        Some(c) => c.commission.engine_commission().1,
        None => None,
    };
    let (source, reason) = match &costs {
        _ if !swept.is_empty() => (
            "override",
            Some(format!(
                "the commission {}: each point paid its own, summed in commissions_paid",
                vike_backtest::run::costs::varies_by_point(&swept)
            )),
        ),
        Some(c) if c.commission_set => ("override", None),
        // The table answers only a run that states nothing (`KeptRows::commissions`).
        Some(_) if !table.is_empty() => ("derived", Some(derived_reason(profile, &table, &series))),
        Some(_) if schedule.is_some() => ("strategy", None),
        _ => ("none", Some(none_reason(profile, &series))),
    };
    // A swept commission has no one schedule: the base's rates would describe none of the points.
    let schedule = schedule.filter(|_| swept.is_empty());
    let variant = if !swept.is_empty() {
        "varies by point"
    } else if !table.is_empty() && schedule.is_none() {
        "varies by symbol"
    } else {
        variant_name(schedule)
    };
    let (maker_rate, taker_rate) = schedule.map_or((0.0, 0.0), |s| s.maker_taker_rates());
    CostModelStampWire {
        source: source.to_string(),
        lane: None,
        variant: variant.to_string(),
        maker_rate,
        taker_rate,
        reason,
        maker_fills: mix.maker_fills,
        taker_fills: mix.taker_fills,
        commissions_paid: mix.commissions_paid,
        rank_metric: rank_metric.map(str::to_string),
        not_modelled: NOT_MODELLED.iter().map(RefusalBacktesthubLegacy::kept).collect(),
    }
}

/// `"derived"`'s [`CostModelStampWire::reason`]: what the venue's table charged (`table`, over `series`) in words, and
/// each series that had no kept row, which paid none.
fn derived_reason(
    profile: &ProfileBacktest,
    table: &[(String, CommissionSchedule)],
    series: &[ProfileDataSeries],
) -> String {
    let words =
        vike_backtest::run::report::table_commission_words(table, series).unwrap_or_default();
    let missing = rowless(profile, series);
    let tail = if missing.is_empty() {
        String::new()
    } else {
        format!("; no kept instrument row for {missing}, so those fills paid none")
    };
    format!(
        "no commission param was set and the strategy states none, so each fill paid the venue's commission \
         table by its symbol's kept row: {words}{tail}"
    )
}

/// `"none"`'s [`CostModelStampWire::reason`]: why nothing was charged, naming a missing list or each series with no
/// kept row.
fn none_reason(profile: &ProfileBacktest, series: &[ProfileDataSeries]) -> String {
    let why = if profile.kept.lists.is_none() {
        "the run's store serves no kept instrument list, so no venue's commission table was read"
            .to_string()
    } else {
        // An option's row charges on its underlying, which a backtest does not apply yet (`KeptRows::commissions`).
        let options: Vec<String> = series
            .iter()
            .filter(|s| {
                let row = profile.kept.row(&s.venue, &s.symbol);
                let table = row.map(vike_venues::commission_schedule_for_row);
                matches!(table, Some(CommissionSchedule::PercentOfUnderlying { .. }))
            })
            .map(|s| format!("{} on {}", s.symbol, s.venue))
            .collect();
        let charges = if options.is_empty() {
            "the venue's commission table charges none of its symbols by their kept rows"
                .to_string()
        } else {
            format!(
                "the venue's commission table charges {} on the underlying, which a backtest does not apply \
                 yet",
                options.join(", ")
            )
        };
        match rowless(profile, series) {
            missing if missing.is_empty() => charges,
            missing => format!("{charges} (no kept instrument row for {missing})"),
        }
    };
    format!(
        "no commission param was set and the strategy states none, and {why}: every fill paid no commission"
    )
}

/// Each of `series` no kept row of `profile` names, as `<symbol> on <venue>`, joined by `, `.
fn rowless(profile: &ProfileBacktest, series: &[ProfileDataSeries]) -> String {
    let missing: Vec<String> = series
        .iter()
        .filter(|s| profile.kept.row(&s.venue, &s.symbol).is_none())
        .map(|s| format!("{} on {}", s.symbol, s.venue))
        .collect();
    missing.join(", ")
}

/// A schedule's VARIANT name, `"none"` for no schedule.
///
/// ⚠ **Load-bearing, not a decoration.** Several lanes resolve to shapes that report a ZERO pair
/// through `maker_taker_rates` (the per-share-with-floor equities shape and the prediction-market
/// curve), so without the variant "maker 0, taker 0" reads as free trading. An exhaustive match on
/// purpose: a variant added to `CommissionSchedule` reddens this line rather than falling through to a
/// label that would lie.
fn variant_name(schedule: Option<CommissionSchedule>) -> &'static str {
    match schedule {
        None => "none",
        Some(CommissionSchedule::PercentMakerTaker { .. }) => "PercentMakerTaker",
        Some(CommissionSchedule::PerShareWithFloor { .. }) => "PerShareWithFloor",
        Some(CommissionSchedule::PercentOfUnderlying { .. }) => "PercentOfUnderlying",
        Some(CommissionSchedule::BpsWithFloor { .. }) => "BpsWithFloor",
        Some(CommissionSchedule::ProbabilityScaled { .. }) => "ProbabilityScaled",
        Some(CommissionSchedule::Free) => "Free",
    }
}

/// **A single run's WHOLE answer**: `result` (the run of `profile`) on the wire, stamped with the strategy file it
/// ran and what it was costed under: what a summarized `RunBacktest` summarizes (`crate::backtesthub_server::verbs`'s
/// `run_backtest_whole`), the CLI's, the MCP's and a Studio Run's one summary of one shape.
pub(crate) fn whole_answer(
    profile: &ProfileBacktest,
    result: &vike_analytics::TradingRecord,
) -> TradingRecordWire {
    // A copy: the caller keeps the record for its summary and its saved run.
    let mut wire = vike_backtesthub_client::wire_record::to_wire_record(result.clone());
    // The file the run ran and its hash (a portfolio's over its mounts), on the top-level answer as the
    // stamp is.
    (wire.strategy_file, wire.strategy_sha256, _) = profile.strategy_identity();
    wire.trade_size = profile.strategy.as_ref().and_then(|s| s.trade_size().ok());
    // No ranking happened — a single run chose nothing, so the metric field stays empty rather
    // than naming a default nobody applied.
    wire.cost_model = Some(to_wire_cost_model(profile, [], FillMix::of(result), None));
    wire
}

/// **A walk's whole typed answer**: `report` mirrored onto the wire, every sample's time with it, stamped with what
/// `profile` charged: what a summarized profile walk summarizes (`crate::backtesthub_server::verbs`'s
/// `run_walkforward_profile_whole`) into the `WalkforwardSummaryWire` the Studio's walk pane draws.
pub(crate) fn walkforward_answer(
    profile: &ProfileBacktest,
    report: &WalkforwardResults,
) -> WalkforwardResultsWire {
    // The metric and the grid's axes are named on the stamp ONLY when a search actually ranked something — naming a
    // default that chose nothing, or a profile's inert `[paramscan]`, would be the report claiming a provenance it
    // does not have.
    let searching = profile
        .walkforward
        .as_ref()
        .filter(|config| config.window_search().is_ok_and(|s| s.searches()));
    let ranked_by = searching.map(|config| config.rank_metric().unwrap_or_default().name());
    let grid = profile.paramscan.as_ref().filter(|_| searching.is_some());
    let axes = grid.into_iter().flat_map(|grid| grid.keys()).map(String::as_str);
    let mut wire = to_wire_walkforward_result(report);
    // The profile walk counts no fills per window, so the mix is not measured here and says so.
    let mut stamp = to_wire_cost_model(profile, axes, FillMix::default(), ranked_by);
    stamp
        .not_modelled
        .push(RefusalBacktesthubLegacy::kept(&NoteStudioCostModel::WalkforwardFillMix));
    wire.cost_model = Some(stamp);
    wire
}

/// The STUDY runner the backtesthub serves `RunStudy` with, called DIRECTLY by `crate::backtesthub_server`: its typed
/// report (`crate::study_files::study_report`).
///
/// `runs_root`, `learner_bin`, `neural_trainer_bin`, `strategies` (where a strategy file the study's one backtest names is
/// read) and `studies_root` (where the study is listed) are the DAEMON's configuration (`vike_backtesthub`'s `StudyDirs`,
/// the connection's user's),
/// resolved by the rung that already walks for that daemon's settings. ⚠ NOT by the multicall
/// dispatcher: `crates/vike-ops/tests/container_deploy/multicall_gate.rs`'s
/// `the_dispatcher_starts_nothing` forbids it a `state_path::` call. They are deliberately not wire
/// fields — both name paths on the backend's box, and `crates/vike-trader/src/cmd/research/study.rs`'s `parse`
/// refuses `--store`/`--lightgbm` BY NAME for exactly that reason.
///
/// ⚠ **No `HistoryStoreDataFusion`.** The daemon hands in an already-open `Arc<dyn HistoryStore + Send + Sync>`; this crate's normal
/// tree holds no store (`ci.yml`'s `datahub-all` guard (K)). The window grammar and the `[learner]`
/// reader are `vike_study_runner::study_dispatch`'s, shared with `crate::study_cli`, so the two doors
/// cannot answer differently about what `--from 1785906000` means.
///
/// ⚠ **Every tier runs here since 2026-11-19** (studies run only on the server, the owner's ruling of
/// that day): the study is the one THIS server's listing finds in the request's tier
/// (`crate::study_files::listed_study`; no tier is the Rust tier, as before), and either tier runs in the
/// jailed study child (`crate::study_sandbox`): a Rust study FILE built first, a Rhai study compiled there
/// under the study limits (`vike_rhai::sandboxed_engine`: no `import`, no file, an operation cap and size caps)
/// since decision 0284's amendment of 2026-12-10. The recipe is the request's TEXT, or a recipe FILE of the study's folder named by
/// `recipe`; an empty `from`/`to` is unbounded on that side.
pub fn run_study_local(
    w: &vike_backtesthub_client::proto::StudyRunRequestWire,
    store: Arc<dyn HistoryStore + Send + Sync>,
    runs_root: &std::path::Path,
    learner_bin: Option<&std::path::Path>,
    neural_trainer_bin: Option<&std::path::Path>,
    strategies: &vike_strategy::file::scan::StrategyRoots,
    // The study folder of the user the connection works for (`StudyDirs::studies_root`).
    studies_root: &std::path::Path,
) -> Result<vike_backtesthub_client::study::WireStudyReport, HubRefusal> {
    // What the study runner, its recipe reader and its learners refuse in their own words.
    let failed = |why: String| HubRefusal::from(RefusalBacktesthubStudy::Failed { why });
    // The cheap refusals first, before a folder is read: the recipe TEXT (when no file is named) and
    // the window.
    let text = match &w.recipe {
        None => Some(crate::study_files::recipe_text(&w.recipe_toml)?),
        Some(_) => None,
    };
    let window = crate::study_files::study_window(&w.from, &w.to)?;
    let study = crate::study_files::listed_study(studies_root, &w.study, w.tier)?;
    let (params, config) = match (text, &w.recipe) {
        // ⚠ No PATH: the recipe arrived as TEXT and this daemon never saw a file. `name` is the
        // study, which is the most a run on the far side of a wire can honestly record about
        // where its configuration came from.
        (Some(params), _) => {
            (params, vike_runs::RunConfig { path: None, name: Some(w.study.clone()) })
        }
        (None, file) => {
            let file = file.as_deref().unwrap_or_default();
            crate::study_files::recipe_file(&study, file, &w.recipe_toml)?
        }
    };

    let scratch = vike_study_runner::study_dispatch::default_study_scratch(runs_root);

    // Absent is a WORKING state: the study refuses BY NAME (`StudyError::NoLearner`) and a run
    // made with no learner is a different experiment rather than a failed one.
    // A recipe whose `[learner]` says `kind = "neural"` fits NETWORKS: the trainer process runs here,
    // outside the study's jail, and the study meets it only through the learner seam (decision 0292).
    let neural = vike_study_runner::study_dispatch::neural_spec(&params).map_err(failed)?;
    let learner: Option<Arc<dyn vike_user_research::StudyLearner>> = match (neural, learner_bin) {
        (Some(spec), _) => match neural_trainer_bin {
            None => None,
            Some(bin) => {
                let learner = vike_ml_training::NeuralLearner::new(bin, &scratch, &spec);
                Some(Arc::new(learner.map_err(failed)?))
            }
        },
        (None, None) => None,
        (None, Some(bin)) => {
            let (base, _from_recipe) =
                vike_study_runner::study_dispatch::learner_params(&params).map_err(failed)?;
            Some(Arc::new(
                vike_ml_training::GbdtLearner::new(bin, &scratch, base)
                    .map_err(|e| failed(e.to_string()))?,
            ))
        }
    };

    let plan = vike_study_runner::study_dispatch::StudyRunPlan {
        name: study.name,
        dir: study.dir,
        tier: study.tier,
        params,
        config,
        store,
        window,
        scratch,
        runs_root: runs_root.to_path_buf(),
        produced_by: "vike-backend backtesthub".to_string(),
        git_sha: None,
        learner,
        // The daemon is a host that CAN run one backtest for a study: the harness is in this
        // closure, so a study asking `ctx.sim()` gets it here (it gets none in the desktop). It runs in
        // this daemon, the route every backtest takes (a strategy FILE in its own sandboxed child), over
        // the store the study hands it (`crate::study_sandbox`'s module doc).
        sim: Some(Arc::new(crate::harness_sim::HarnessSim::new(strategies.clone()))),
        // A study is a FILE (owner's rule, 2026-11-15): a Rust one built by the strategy builder, and either
        // tier run in the jailed study process, never in this daemon (decision 0284's amendment of 2026-12-10).
        file_runner: Some(crate::study_sandbox::runner()),
        // The study's job's whole cost: its child, its trainers, its backtest, this daemon's threads, its build.
        cost: crate::backtesthub_server::jobs::running_cost,
    };

    let ran = vike_study_runner::study_dispatch::run_study_plan(plan, &vike_model::ClockLive);
    crate::study_files::study_report(w, ran)
}

#[path = "wire_tests.rs"]
#[cfg(test)]
mod wire_tests;
