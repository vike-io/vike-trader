//! **A Studio run's PROFILE** (the research-cloud plan's row 5.4, with its u28; the owner's "yes" of 2026-12-09: one
//! run request, the profile). The picked slice, the test conditions and a strategy FILE, written as the profile TEXT
//! every client sends: one backtest (`Request::RunBacktest`), a parameter search (`Request::RunParamscanProfile`) or a
//! walk-forward (`Request::RunWalkforwardProfile`). So a Studio run is the run `vike-trader backtest run` sends, judged by
//! the server's one parser (`ProfileBacktest::from_toml_str`), and the Studio's three verbs are gone.
//!
//! ⚠ **The ONE writer of a Studio profile.** It was the server's (`ProfileBacktest::slice_text`, which wrote this
//! text out of the retired `RunSlice` DTOs beside the store) and moved here with the verbs, so neither side keeps a
//! second spelling. It writes the keys a Studio sets and no other, each a key the profile's parser judges (an older
//! server refuses a key it does not know, never drops one, so no feature string guards them):
//!
//! - `[data]`: the slice (`venue`, `symbols`, `from`/`to` as epoch ms or empty for an open end, `kind`, a bar slice's
//!   `interval`);
//! - `[account]`: the starting `initial_capital` (the run default, `vike_model::run_request::profile::DEFAULT_RUN_CASH`, when none is
//!   set), and `[run] attach_funding = true` when the run charges funding (absent is OFF, as a profile reads it);
//! - `[report] closed_trades_list = true`, always: the Studio's Trades tab and chart marks read the run's trades, and a
//!   run keeps its trade list only on that key (decision 0078's amendment of 2026-12-28);
//! - `[strategy]`: the `file`, its `sdk` pin and its `params` (a run's commission and slippage among them: costs are
//!   strategy params);
//! - a search's `[paramscan]` grid, each axis an array of its values as typed; a walk's `[walkforward]` table, its
//!   `n_splits` and, when its windows search, `search = "paramscan"` beside the grid they search.
//!
//! Every other key is the profile's default. An unsaved Rhai editor buffer runs as a DRAFT file
//! (`vike_strategy::file::draft`): the Studio saves it first and names it here like any file.

use vike_model::params::{ParamValue, Params};
use vike_model::run_request::profile::DEFAULT_RUN_CASH;
use vike_model::run_request::replay::ReplayKind;

use crate::DataSlice;

/// The strategy a Studio profile runs: a FILE of the server's `strategies/` folder (a draft included), the SDK a `.rs`
/// file builds against over its own pin (`None`: as the file says), and its params.
#[derive(Debug, Clone, Copy)]
pub struct StudioProfileStrategy<'a> {
    /// The path under the server's `strategies/` folder (`trend/momentum.rs`, `drafts/<hex>.rhai`).
    pub file: &'a str,
    /// The SDK pin, written as `[strategy] sdk` (decision 0296).
    pub sdk: Option<u32>,
    /// The `[strategy.params]` table; empty writes none.
    pub params: &'a Params,
}

/// What a Studio profile runs over its slice: the three run kinds, each the verb the profile is sent to.
#[derive(Debug, Clone, Copy)]
pub enum StudioProfileRun<'a> {
    /// One backtest (`RunBacktest`).
    Single,
    /// A parameter search over the grid (`RunParamscanProfile`): each `(name, values)` axis is a `[paramscan]` key.
    Paramscan(&'a [(String, Vec<ParamValue>)]),
    /// An anchored walk-forward over `n_splits` windows (`RunWalkforwardProfile`), each window searching `grid` on its
    /// training half when it is not empty, else the FIXED walk.
    Walkforward {
        /// The out-of-sample window count.
        n_splits: usize,
        /// The grid each window searches; empty for the fixed walk.
        grid: &'a [(String, Vec<ParamValue>)],
    },
    /// A permutation test, the Studio's luck test (`RunBacktest`, which the profile's `[permutation]` table turns
    /// into the test): the strategy on `permutations` shuffled histories beside the real one.
    Permutation {
        /// How many shuffled histories it runs.
        permutations: usize,
    },
}

/// **The profile text of a Studio run**: `strategy` over `slice` at `cash` (`None`: the run default) with funding
/// charged when `attach_funding`, run as `run` (this module's doc lists every key). `Err` is a params value TOML cannot
/// write, in its words.
pub fn slice_profile_text(
    slice: &DataSlice,
    cash: Option<f64>,
    attach_funding: bool,
    strategy: StudioProfileStrategy<'_>,
    run: StudioProfileRun<'_>,
) -> Result<String, String> {
    let bound = |b: Option<i64>| b.map_or_else(String::new, |ms| ms.to_string());
    let mut data = toml::Table::new();
    data.insert("venue".into(), slice.venue.as_str().into());
    data.insert("symbols".into(), slice.symbols.clone().into());
    data.insert("from".into(), bound(slice.range.start).into());
    data.insert("to".into(), bound(slice.range.end).into());
    data.insert("kind".into(), slice.kind.word().into());
    if slice.kind == ReplayKind::Bar {
        data.insert("interval".into(), slice.interval.as_str().into());
    }
    let mut account = toml::Table::new();
    account.insert("initial_capital".into(), cash.unwrap_or(DEFAULT_RUN_CASH).into());
    let mut table = toml::Table::new();
    table.insert("file".into(), strategy.file.into());
    if let Some(sdk) = strategy.sdk {
        table.insert("sdk".into(), i64::from(sdk).into());
    }
    if !strategy.params.is_empty() {
        table.insert("params".into(), to_value(strategy.params)?);
    }
    let mut doc = toml::Table::new();
    doc.insert("data".into(), data.into());
    doc.insert("account".into(), account.into());
    if attach_funding {
        let mut run_table = toml::Table::new();
        run_table.insert("attach_funding".into(), true.into());
        doc.insert("run".into(), run_table.into());
    }
    // The Studio's Trades tab and chart marks read the run's trades, which a run keeps only on this key.
    let mut report = toml::Table::new();
    report.insert("closed_trades_list".into(), true.into());
    doc.insert("report".into(), report.into());
    doc.insert("strategy".into(), table.into());
    match run {
        StudioProfileRun::Single => {}
        StudioProfileRun::Paramscan(grid) => {
            doc.insert("paramscan".into(), grid_table(grid)?);
        }
        StudioProfileRun::Walkforward { n_splits, grid } => {
            let mut walk = toml::Table::new();
            walk.insert("n_splits".into(), to_value(&n_splits)?);
            if !grid.is_empty() {
                // The profile walk's token for a per-window grid search (`WalkforwardWindowSearch`).
                walk.insert("search".into(), "paramscan".into());
                doc.insert("paramscan".into(), grid_table(grid)?);
            }
            doc.insert("walkforward".into(), walk.into());
        }
        StudioProfileRun::Permutation { permutations } => {
            let mut table = toml::Table::new();
            table.insert("permutations".into(), to_value(&permutations)?);
            doc.insert("permutation".into(), table.into());
        }
    }
    toml::to_string(&doc).map_err(|e| e.to_string())
}

/// **One point of a search, as its own profile**: `search_profile` (a [`slice_profile_text`] of a
/// [`StudioProfileRun::Paramscan`]) without its grid, `overrides` written over its `[strategy.params]`. What the Studio
/// runs to show a point's whole summary, the best one's included (`Request::RunBacktest`, summarized): the point the
/// search ran, since the search runs each point at its profile's params with that point's overrides on top.
pub fn point_profile(
    search_profile: &str,
    overrides: &[(String, ParamValue)],
) -> Result<String, String> {
    let mut doc: toml::Table =
        search_profile.parse().map_err(|e: toml::de::Error| e.to_string())?;
    doc.remove("paramscan");
    let Some(toml::Value::Table(strategy)) = doc.get_mut("strategy") else {
        return Err(NO_PARAMS_TABLE.to_string());
    };
    let toml::Value::Table(params) =
        strategy.entry("params").or_insert_with(|| toml::Table::new().into())
    else {
        return Err(NO_PARAMS_TABLE.to_string());
    };
    // Each override as a search writes it (`vike_model::set_axis`): a dotted name is an axis of one entry of a table
    // param (`commission.percent`), so the point is the point the search ran.
    let mut written: Params = toml::Value::Table(std::mem::take(params))
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;
    for (name, value) in overrides {
        vike_model::set_axis(&mut written, name, value.clone());
    }
    let toml::Value::Table(table) = to_value(&written)? else {
        return Err(NO_PARAMS_TABLE.to_string());
    };
    *params = table;
    toml::to_string(&doc).map_err(|e| e.to_string())
}

/// [`point_profile`]'s refusal of a text no [`slice_profile_text`] wrote.
const NO_PARAMS_TABLE: &str = "the search's profile has no [strategy] table with a params table to write a point's overrides into";

/// The `[paramscan]` table of a grid: each axis an array of its values, each value its own kind.
fn grid_table(grid: &[(String, Vec<ParamValue>)]) -> Result<toml::Value, String> {
    let mut table = Params::new();
    for (name, values) in grid {
        table.insert(name.clone(), ParamValue::List(values.clone()));
    }
    to_value(&table)
}

/// `value` as TOML, or TOML's words for why not.
fn to_value(value: &impl serde::Serialize) -> Result<toml::Value, String> {
    toml::Value::try_from(value).map_err(|e| e.to_string())
}

#[path = "studio_profile_tests.rs"]
#[cfg(test)]
mod studio_profile_tests;
