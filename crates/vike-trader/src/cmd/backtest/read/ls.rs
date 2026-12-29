//! `vike-trader backtest ls [selector]` — **the registry listing, the leaderboard and the job list are
//! one question with three filters, so they are one verb** (spec §6.1).
//!
//! # One field vocabulary, three flags
//!
//! `--cols`, `--sort` and `--where` (`crate::cmd::backtest::read::where_expr`) all resolve a name through
//! [`field_of`] and nothing else. A second resolver is how `--sort sharpe` and `--where sharpe>1`
//! come to disagree about what `sharpe` means, which is a bug nobody would ever see reported.
//!
//! | name | source |
//! |---|---|
//! | `run_id` | the DIRECTORY name — `vike_runs::ScannedRun::run_id` carries why it is not the declared one |
//! | `kind` `produced_by` `started_at` `finished_at` `git_sha` | `vike_runs::RunManifest` |
//! | `config.path` `config.name` | `vike_runs::RunConfig` |
//! | `report` | `yes`/`no` — whether the file is on disk. Nothing here reads it for this |
//! | `detail.<dotted.path>` | a scalar in the kind-specific subtree |
//! | `total_return` `max_drawdown` `n_trades` `sharpe` | the server's runs-list row (`vike_runs::RunFigures`), else as below |
//! | anything else | a TOP-LEVEL key of `report.json` |
//!
//! The last row is what makes `--sort sharpe` read the way an operator expects. ⚠ Its cost, stated
//! rather than implied: a misspelled metric is not an unknown FLAG, it is a column of `-`. `--sort`
//! refuses a key NO run carries, which catches the typo; a key SOME runs carry is a heterogeneous
//! store rather than a mistake, and those rows sort last.
//!
//! # `report.json` is opened LAZILY, and never deserialized into a type
//!
//! Only a column, sort key or predicate naming a metric opens it — a bare `ls` over five hundred
//! runs reads five hundred manifests and zero reports. And it is read as `serde_json::Value`,
//! because `vike_analytics::results::TradingResults` derives `Serialize` ONLY;
//! `crate::cmd::backtest`'s `execute` already does the same and says so. Two shapes a reader must
//! tolerate: `profit_factor` is `null` when non-finite, and `zero_trade` is skipped when absent.
//! Both read as [`FieldValue::Missing`] — never as `0.0`, which would rank a broken run above a
//! good one.
//!
//! # `--json`
//!
//! `{ "root": <the tree that was scanned>, "count": N, "runs": [ {<column>: <value>}, … ] }`, keyed
//! by the SAME names the table's headers use. Emitted on SUCCESS only; a failure is a sentence on
//! stderr plus a rung, and stdout carries nothing — `crate::cmd::backtest::read`'s doc states the rule for
//! this whole family. The scan's `diagnostics` go to stderr in BOTH modes, so one unreadable run
//! directory cannot make the document unparseable.

use std::borrow::Borrow;
use std::path::Path;

use crate::cmd::backtest::read::ReadArgs;
use crate::cmd::backtest::read::{Context, selector::resolve_many, source::RunSource};
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliFlag;
use vike_runs::{REPORT_FILE, RunFigures, RunScan, ScannedRun};

/// The default column set: manifest-only, so a bare `ls` opens no report file.
/// `crates/vike-studio/src/panes/research/mod.rs`'s `run_rows` shows the same fields for the same reason.
pub(crate) const DEFAULT_COLS: [&str; 4] = ["run_id", "kind", "started_at", "report"];

/// One resolved field. `Missing` is distinct from absent-name on purpose: a `null` metric and a
/// misspelled one are different problems and only one of them is the operator's fault.
#[derive(Debug)]
pub(crate) enum FieldValue {
    Num(f64),
    Text(String),
    Missing,
}

impl FieldValue {
    pub(crate) fn render(&self) -> String {
        match self {
            FieldValue::Num(n) => render_number(*n),
            FieldValue::Text(t) => t.clone(),
            FieldValue::Missing => "-".to_string(),
        }
    }
    pub(crate) fn to_json(&self) -> serde_json::Value {
        match self {
            FieldValue::Num(n) => serde_json::json!(n),
            FieldValue::Text(t) => serde_json::json!(t),
            FieldValue::Missing => serde_json::Value::Null,
        }
    }
}

/// Six decimal places, trailing zeros trimmed — a leaderboard column, not an accounting one.
fn render_number(n: f64) -> String {
    let s = format!("{n:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" { "0".to_string() } else { s.to_string() }
}

/// How [`field_of`] reads one named field off a run.
type ResolveField = fn(&ScannedRun) -> FieldValue;

/// Every field [`field_of`] resolves BY NAME, in its order, with how; any other name falls through to
/// `detail.<path>` or a top-level key of `report.json`. `cli.json`'s `ls_field_vocabulary` roster is
/// these names (`crate::surface`'s `ROSTERS`).
pub(crate) const NAMED_FIELDS: [(&str, ResolveField); 10] = [
    ("run_id", |run| FieldValue::Text(run.run_id.clone())),
    ("kind", |run| FieldValue::Text(run.manifest.kind.clone())),
    ("produced_by", |run| FieldValue::Text(run.manifest.produced_by.clone())),
    ("started_at", |run| FieldValue::Text(run.manifest.started_at.clone())),
    ("finished_at", |run| FieldValue::Text(run.manifest.finished_at.clone())),
    ("git_sha", |run| optional_text(run.manifest.git_sha.as_deref())),
    ("config.path", |run| optional_text(run.manifest.config.path.as_deref())),
    ("config.name", |run| optional_text(run.manifest.config.name.as_deref())),
    ("report", |run| FieldValue::Text(if run.has_report { "yes" } else { "no" }.to_string())),
    // The run's ledger currency, read off its realism stamp: `USD`, `JPY`, … or `-` for a run
    // that recorded none (older than the label). A VIRTUAL column: no `report.json` key is
    // called this, because the stamp holds it under a TOML path.
    ("account_currency", |run| {
        report_doc(run)
            .and_then(|v| crate::cmd::backtest::read::jsondoc::ledger_of(&v))
            .map_or(FieldValue::Missing, FieldValue::Text)
    }),
];

fn optional_text(s: Option<&str>) -> FieldValue {
    s.map_or(FieldValue::Missing, |v| FieldValue::Text(v.to_string()))
}

/// How [`FIGURE_FIELDS`] reads one number off a runs-list row.
type ReadFigure = fn(&RunFigures) -> Option<f64>;

/// The `report.json` keys a server's runs-list row also carries (`vike_runs::RunFigures`, decision 0331): [`field_of`]
/// reads the row's number first, so a new run's is had with no report opened; a run with none (saved before the
/// listing, or read `--local`) falls back to its report.
///
/// ⚠ Not `win_rate`: the row's is the report's AFTER costs (closed-trade `percent_profitable`), the report key of that
/// name the gross one, so a column read off both would mix the two. `win_rate` stays the report's key.
const FIGURE_FIELDS: [(&str, ReadFigure); 4] = [
    ("total_return", |figures| figures.total_return),
    ("max_drawdown", |figures| figures.max_drawdown),
    ("n_trades", |figures| figures.n_trades.map(|n| n as f64)),
    ("sharpe", |figures| figures.sharpe),
];

/// THE field resolver. Every flag that names a field goes through this and nothing else.
pub(crate) fn field_of(run: &ScannedRun, name: &str) -> Option<FieldValue> {
    if let Some((_, resolve)) = NAMED_FIELDS.iter().find(|(field, _)| *field == name) {
        return Some(resolve(run));
    }
    if let Some(n) = row_figure(run, name) {
        return Some(FieldValue::Num(n));
    }
    match name.strip_prefix("detail.") {
        Some(path) => Some(from_json(&run.manifest.detail, path)),
        // The fallthrough: a bare name is a TOP-LEVEL key of `report.json`.
        None => Some(report_value(run, name)),
    }
}

/// `run`'s row number named `name` ([`FIGURE_FIELDS`]), `None` when the name is none of them or the row has none.
fn row_figure(run: &ScannedRun, name: &str) -> Option<f64> {
    let (_, figure) = FIGURE_FIELDS.iter().find(|(field, _)| *field == name)?;
    figure(&run.figures)
}

/// Whether [`field_of`] reads `run`'s report to resolve `name`: a top-level report key the row does not carry, or the
/// virtual `account_currency`.
fn reads_report(run: &ScannedRun, name: &str) -> bool {
    let named = NAMED_FIELDS.iter().any(|(field, _)| *field == name);
    name == "account_currency"
        || !(named || name.starts_with("detail.") || row_figure(run, name).is_some())
}

/// Read `report.json` ONCE per call and pull one top-level key out of it as a scalar.
///
/// ⚠ No caching, deliberately. A cache would need a `RefCell` or a `&mut` threaded through every
/// renderer, and the measured shape this serves is tens-to-hundreds of runs and one-to-three metric
/// columns — a few hundred small reads. If a store ever grows past that, the fix is to hoist the
/// parse into [`run_ls`] and pass a `&Value` down, not to add interior mutability here.
fn report_value(run: &ScannedRun, key: &str) -> FieldValue {
    report_doc(run).map_or(FieldValue::Missing, |v| from_json(&v, key))
}

/// A run's `report.json` as a document, or `None` when it has none, cannot be read or is not JSON.
fn report_doc(run: &ScannedRun) -> Option<serde_json::Value> {
    let text = run.has_report.then(|| vike_runs::read_document(&run.dir, REPORT_FILE).ok())??;
    serde_json::from_slice(&text).ok()
}

/// ⚠ **A listing that shows money beside runs booked in different currencies says which.** A
/// leaderboard sorted by `final_equity` that mixed a yen run with dollar runs would rank them by the
/// exchange rate. So when a money column is listed and any listed run is booked off the dollar, an
/// `account_currency` column is appended (unless the operator already named it). A dollar-only listing,
/// and a listing with no money column, keep exactly the columns they were asked for, and a bare
/// `ls` still opens no report file.
fn with_ledger_column(mut cols: Vec<String>, runs: &[&ScannedRun]) -> Vec<String> {
    let wants_money = cols.iter().any(|c| super::gate::is_money(c));
    let already = cols.iter().any(|c| c == "account_currency");
    if wants_money
        && !already
        && runs.iter().any(|r| match field_of(r, "account_currency") {
            Some(FieldValue::Text(currency)) => currency != vike_model::DEFAULT_CURRENCY,
            _ => false,
        })
    {
        cols.push("account_currency".to_string());
    }
    cols
}

/// The column a vector run's label is read from: its manifest's `detail.engine`, which a saved run carries only when
/// the vectorized kernel made it (`vike_analytics::ENGINE_LABEL`), so the cell is `vector` or `-`.
pub(crate) const ENGINE_COL: &str = "detail.engine";

/// ⚠ **No listing shows a vector run's row unmarked.** A vector run models less than an event run, so its numbers
/// beside an event run's are not the same claim: when any listed run is a vector run, the [`ENGINE_COL`] column is
/// appended (unless the operator already named it). A listing of event runs keeps exactly the columns it was asked
/// for, and the column is the manifest's, so a bare `ls` still opens no report file.
fn with_engine_column(mut cols: Vec<String>, runs: &[&ScannedRun]) -> Vec<String> {
    let already = cols.iter().any(|c| c == ENGINE_COL);
    if !already
        && runs.iter().any(|r| !matches!(field_of(r, ENGINE_COL), Some(FieldValue::Missing)))
    {
        cols.push(ENGINE_COL.to_string());
    }
    cols
}

/// One dotted path into a JSON document, as a SCALAR. An object or an array is `Missing`: a table
/// cell and a comparison both need one value, and rendering `{…}` into a column teaches nobody
/// anything.
fn from_json(root: &serde_json::Value, dotted: &str) -> FieldValue {
    let mut current = root;
    for seg in dotted.split('.') {
        match current.get(seg) {
            Some(next) => current = next,
            None => return FieldValue::Missing,
        }
    }
    match current {
        serde_json::Value::Number(n) => n.as_f64().map_or(FieldValue::Missing, FieldValue::Num),
        serde_json::Value::String(s) => FieldValue::Text(s.clone()),
        serde_json::Value::Bool(b) => FieldValue::Text(b.to_string()),
        // `null` — a non-finite `profit_factor`, or a `git_sha` the producer could not name.
        _ => FieldValue::Missing,
    }
}

/// `--sort`'s direction words, each with whether it ascends: `cli.json`'s `sort_directions` roster.
pub(crate) const SORT_DIRECTIONS: [(&str, bool); 2] = [("asc", true), ("desc", false)];

/// `--sort FIELD[:asc|:desc]`. Numbers descend by default (a leaderboard shows the best first);
/// text ascends by default (a name list reads alphabetically). Runs missing the key sort LAST in
/// both directions — a blank is never "best".
///
/// ⚠ **`known` is the UNFILTERED scan, and `runs` is what survived the filters.** The typo check
/// asks whether the STORE carries the field, never whether the surviving rows do — because
/// `all(Missing)` is VACUOUSLY TRUE over an empty slice, and `ls --sort sharpe` on a fresh project,
/// or after a `--where` that matched nothing, would then exit `2` accusing the operator of a typo
/// for a store that is simply empty. That contradicts the rung table this family declares (an empty
/// listing is an ANSWER on rung `0`) and it contradicts this module's own doc, which says the check
/// "refuses a key NO run carries". Pass the same slice twice to check against the survivors
/// deliberately; nothing in this tree does.
pub(crate) fn sort_rows<K: Borrow<ScannedRun>>(
    runs: &mut [&ScannedRun],
    known: &[K],
    spec: &str,
) -> Result<(), CliError> {
    let (key, explicit) = match spec.split_once(':') {
        Some((k, word)) => match SORT_DIRECTIONS.iter().find(|(direction, _)| *direction == word) {
            Some((_, ascending)) => (k, Some(*ascending)),
            None => {
                return Err(CliError::usage(
                    RefusalCliFlag::SortDirection { other: word.to_string() }.rendered(),
                ));
            }
        },
        None => (spec, None),
    };
    // The TYPO check, over the whole store. An EMPTY store carries no field and is not a typo, so it
    // is excused before the fold rather than by it.
    if !known.is_empty()
        && known.iter().all(|r| {
            matches!(field_of(r.borrow(), key).unwrap_or(FieldValue::Missing), FieldValue::Missing)
        })
    {
        return Err(CliError::usage(
            RefusalCliFlag::SortNoRunCarriesTheField { key: key.to_string() }.rendered(),
        ));
    }
    // The DIRECTION default reads the rows actually being ordered: a key that is numeric in the
    // store and absent from the survivors has nothing to order, and a survivor set whose values are
    // all text sorts as text whatever the rest of the store holds.
    let values: Vec<FieldValue> =
        runs.iter().map(|r| field_of(r, key).unwrap_or(FieldValue::Missing)).collect();
    let numeric = values.iter().any(|v| matches!(v, FieldValue::Num(_)));
    let ascending = explicit.unwrap_or(!numeric);
    runs.sort_by(|a, b| {
        let (x, y) = (
            field_of(a, key).unwrap_or(FieldValue::Missing),
            field_of(b, key).unwrap_or(FieldValue::Missing),
        );
        let ord = match (&x, &y) {
            (FieldValue::Missing, FieldValue::Missing) => std::cmp::Ordering::Equal,
            // Missing always LAST, whichever direction: returned before the reverse below.
            (FieldValue::Missing, _) => return std::cmp::Ordering::Greater,
            (_, FieldValue::Missing) => return std::cmp::Ordering::Less,
            (FieldValue::Num(p), FieldValue::Num(q)) => p.total_cmp(q),
            _ => x.render().cmp(&y.render()),
        };
        if ascending { ord } else { ord.reverse() }
    });
    Ok(())
}

/// The pure row mapper — one row per run, one cell per named column.
pub(crate) fn rows_of(runs: &[&ScannedRun], cols: &[String]) -> Vec<Vec<String>> {
    runs.iter()
        .map(|r| {
            cols.iter().map(|c| field_of(r, c).unwrap_or(FieldValue::Missing).render()).collect()
        })
        .collect()
}

/// The `--json` document, keyed by the SAME names the table's headers use.
pub(crate) fn ls_json(runs: &[&ScannedRun], cols: &[String], root: &Path) -> String {
    let rows: Vec<serde_json::Value> = runs
        .iter()
        .map(|r| {
            let mut obj = serde_json::Map::new();
            for c in cols {
                obj.insert(c.clone(), field_of(r, c).unwrap_or(FieldValue::Missing).to_json());
            }
            serde_json::Value::Object(obj)
        })
        .collect();
    let doc = serde_json::json!({
        "root": root.display().to_string(),
        "count": rows.len(),
        "runs": rows,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// A plain column-width table: header, then one line per run. No box drawing — this is piped into
/// `grep` far more often than it is read whole.
fn table(runs: &[&ScannedRun], cols: &[String]) -> String {
    let rows = rows_of(runs, cols);
    let mut widths: Vec<usize> = cols.iter().map(|c| c.chars().count()).collect();
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.chars().count());
        }
    }
    let line = |cells: &[String]| -> String {
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let pad = widths[i].saturating_sub(c.chars().count());
                if i + 1 == cells.len() { c.clone() } else { format!("{c}{}", " ".repeat(pad)) }
            })
            .collect::<Vec<_>>()
            .join("  ")
    };
    let mut out = line(cols);
    for row in &rows {
        out.push('\n');
        out.push_str(&line(row));
    }
    out
}

/// The empty-state note. An empty list is an ANSWER — rung `0` — and it names the TREE, which is
/// what an operator needs the moment `VIKE_USER_DATA_DIR` is in play. The precedent is
/// `crate::cmd::data`'s own empty note.
fn empty_note(scan: &RunScan, selector: Option<&str>) -> String {
    match selector {
        Some(s) => format!(
            "no runs matching '{s}' under {} ({} run(s) there).",
            scan.root.display(),
            scan.runs.len()
        ),
        None => format!(
            "no runs under {} — nothing has been run in this project yet.",
            scan.root.display()
        ),
    }
}

pub(crate) fn run_ls(ctx: &Context<'_>, a: &ReadArgs) -> CommandResult<()> {
    let (mut source, scan) = RunSource::open(ctx, a)?;
    // A run's report is copied only when a column, the sort key or a predicate names a key its row does not carry.
    let mut named: Vec<String> = match &a.cols {
        Some(list) => list.split(',').map(|s| s.trim().to_string()).collect(),
        None => DEFAULT_COLS.iter().map(|s| (*s).to_string()).collect(),
    };
    named.extend(a.sort.as_deref().map(|spec| spec.split(':').next().unwrap_or(spec).to_string()));
    if let Some(expr) = &a.where_expr {
        named.extend(crate::cmd::backtest::read::where_expr::fields(expr)?);
    }
    for run in &scan.runs {
        if named.iter().any(|name| reads_report(run, name)) {
            source.fetch(run, &[REPORT_FILE])?;
        }
    }
    let mut runs = resolve_many(&scan, source.marks_root(), a.selector.as_deref())?;
    if let Some(expr) = &a.where_expr {
        runs = crate::cmd::backtest::read::where_expr::filter(runs, expr)?;
    }
    if let Some(spec) = &a.sort {
        sort_rows(&mut runs, &scan.runs, spec)?;
    }
    if let Some(n) = &a.limit {
        let n: usize = n.parse().map_err(|_| {
            CliError::usage(RefusalCliFlag::LimitNotAWholeNumber { n: n.to_string() }.rendered())
        })?;
        runs.truncate(n);
    }
    let cols: Vec<String> = match &a.cols {
        Some(list) => {
            list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
        }
        None => DEFAULT_COLS.iter().map(|s| (*s).to_string()).collect(),
    };
    if cols.is_empty() {
        return Err(CliError::usage(RefusalCliFlag::ColsNoNames.rendered()));
    }
    let cols = with_engine_column(with_ledger_column(cols, &runs), &runs);

    let text = if a.json {
        ls_json(&runs, &cols, &scan.root)
    } else if runs.is_empty() {
        empty_note(&scan, a.selector.as_deref())
    } else {
        table(&runs, &cols)
    };
    match &a.out {
        Some(file) => std::fs::write(file, format!("{text}\n")).map_err(|e| {
            CliError::failed(
                RefusalCliFlag::OutCannotWrite { file: file.to_string(), io_error: e.to_string() }
                    .rendered(),
            )
        })?,
        None => println!("{text}"),
    }
    Ok(())
}

/// Give a fixture run a real `report.json` on disk, so the LAZY read has something to open.
/// Outside `mod tests` for the reason `crate::cmd::backtest::read::selector`'s `test_run_at` states: a
/// `pub(crate) mod tests {` is invisible to the gates' inline-test-module locator.
#[cfg(test)]
pub(crate) fn test_with_report(mut r: ScannedRun, json: &str, dir: &std::path::Path) -> ScannedRun {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("report.json"), json).unwrap();
    r.dir = dir.to_path_buf();
    r.has_report = true;
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::backtest::read::selector::test_run_at as run_at;
    use std::assert_matches;

    use super::test_with_report as with_report;

    #[test]
    fn the_default_columns_are_manifest_only_and_open_no_report() {
        assert_eq!(DEFAULT_COLS, ["run_id", "kind", "started_at", "report"]);
    }

    /// ⚠ The ledger is a VIRTUAL column read off the realism stamp, and a listing that shows MONEY
    /// beside a run booked off the dollar appends it: a leaderboard that sorted a yen `final_equity`
    /// among dollar ones would rank them by the exchange rate. A dollar-only listing, one with no
    /// money column and one that already names the column keep exactly the columns asked for.
    #[test]
    fn a_money_listing_beside_a_non_dollar_run_names_the_ledger() {
        let tmp = tempfile::tempdir().unwrap();
        let stamped = |currency: &str| {
            format!(
                r#"{{"final_equity":1.0,"realism":{{"schema":1,"values":{{"account.account_currency":"{currency}"}}}}}}"#
            )
        };
        let yen = with_report(run_at("a-1-0", "backtest"), &stamped("JPY"), &tmp.path().join("a"));
        let usd = with_report(run_at("b-1-0", "backtest"), &stamped("USD"), &tmp.path().join("b"));
        let bare = run_at("c-1-0", "backtest");
        assert_matches!(field_of(&yen, "account_currency"), Some(FieldValue::Text(c)) if c == "JPY");
        assert_matches!(field_of(&usd, "account_currency"), Some(FieldValue::Text(c)) if c == "USD");
        assert_matches!(field_of(&bare, "account_currency"), Some(FieldValue::Missing));

        let cols = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let asked = cols(&["run_id", "final_equity"]);
        assert_eq!(
            with_ledger_column(asked.clone(), &[&usd, &yen]),
            cols(&["run_id", "final_equity", "account_currency"])
        );
        assert_eq!(with_ledger_column(asked.clone(), &[&usd, &bare]), asked, "dollar-only");
        let no_money = cols(&["run_id", "kind"]);
        assert_eq!(with_ledger_column(no_money.clone(), &[&yen]), no_money, "no money column");
        let named = cols(&["account_currency", "final_equity"]);
        assert_eq!(with_ledger_column(named.clone(), &[&yen]), named, "already named");
    }

    /// A listing that holds a vector run marks it: the manifest's `detail.engine` column is appended, once, and a
    /// listing of event runs keeps the columns it was asked for.
    #[test]
    fn a_listing_that_holds_a_vector_run_marks_it() {
        let mut vector = run_at("a-1-0", "backtest");
        vector.manifest.detail["engine"] = serde_json::json!("vector");
        let event = run_at("b-1-0", "backtest");
        assert_matches!(field_of(&vector, ENGINE_COL), Some(FieldValue::Text(e)) if e == "vector");
        assert_matches!(field_of(&event, ENGINE_COL), Some(FieldValue::Missing));

        let asked: Vec<String> = DEFAULT_COLS.iter().map(|s| (*s).to_string()).collect();
        let marked = with_engine_column(asked.clone(), &[&event, &vector]);
        assert_eq!(marked.last().map(String::as_str), Some(ENGINE_COL));
        assert_eq!(marked.len(), asked.len() + 1);
        assert_eq!(with_engine_column(marked.clone(), &[&vector]), marked, "already named");
        assert_eq!(with_engine_column(asked.clone(), &[&event]), asked, "event runs only");
    }

    #[test]
    fn a_manifest_field_resolves_without_touching_the_report() {
        let r = run_at("1789213143-8821-00", "backtest");
        assert_matches!(field_of(&r, "kind"), Some(FieldValue::Text(k)) if k == "backtest");
        assert_matches!(
            field_of(&r, "run_id"),
            Some(FieldValue::Text(k)) if k == "1789213143-8821-00"
        );
        assert_matches!(field_of(&r, "report"), Some(FieldValue::Text(v)) if v == "no");
        // A `detail.` path reaches into the kind-specific subtree without a per-kind parser.
        assert_matches!(
            field_of(&r, "detail.strategy"),
            Some(FieldValue::Text(s)) if s == "sma_cross"
        );
        assert_matches!(field_of(&r, "detail.nope"), Some(FieldValue::Missing) | None);
    }

    #[test]
    fn a_bare_name_falls_through_to_a_top_level_report_key() {
        let tmp = tempfile::tempdir().unwrap();
        let r = with_report(
            run_at("1789213143-8821-00", "backtest"),
            r#"{"sharpe":1.25,"n_trades":7,"profit_factor":null}"#,
            &tmp.path().join("1789213143-8821-00"),
        );
        assert_matches!(
            field_of(&r, "sharpe"),
            Some(FieldValue::Num(v)) if (v - 1.25).abs() < 1e-12
        );
        assert_matches!(
            field_of(&r, "n_trades"),
            Some(FieldValue::Num(v)) if (v - 7.0).abs() < 1e-12
        );
        // ⚠ `profit_factor` is `null` when non-finite — a reader must tolerate it as MISSING rather
        // than parsing it as zero, which would rank a broken run above a good one.
        assert_matches!(field_of(&r, "profit_factor"), Some(FieldValue::Missing));
        // ...and `zero_trade` is `skip_serializing_if`, so it is usually absent outright.
        assert_matches!(field_of(&r, "zero_trade"), Some(FieldValue::Missing) | None);
    }

    #[test]
    fn rows_render_a_dash_for_a_field_a_run_does_not_have() {
        let r = run_at("1789213143-8821-00", "backtest");
        let cols = vec!["run_id".to_string(), "sharpe".to_string()];
        let rows = rows_of(&[&r], &cols);
        assert_eq!(rows[0][0], "1789213143-8821-00");
        assert_eq!(rows[0][1], "-", "a run with no report renders a dash, never an empty cell");
    }

    /// Numbers sort NUMERICALLY and text sorts lexically, and the default direction is DESCENDING
    /// for a number — a leaderboard's whole point is the best row first.
    #[test]
    fn sorting_is_numeric_for_numbers_and_descending_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        let store = vec![
            with_report(run_at("a-1-0", "backtest"), r#"{"sharpe":0.9}"#, &tmp.path().join("a")),
            with_report(run_at("b-1-0", "backtest"), r#"{"sharpe":10.0}"#, &tmp.path().join("b")),
        ];
        let mut v: Vec<&ScannedRun> = store.iter().collect();
        sort_rows(&mut v, &store, "sharpe").unwrap();
        assert_eq!(v[0].run_id, "b-1-0", "10.0 outranks 0.9 — not a string sort");
    }

    /// An explicit ascending spelling, so `--sort max_drawdown:asc` is expressible.
    #[test]
    fn a_sort_key_may_name_its_direction() {
        let tmp = tempfile::tempdir().unwrap();
        let store = vec![
            with_report(run_at("a-1-0", "backtest"), r#"{"sharpe":0.9}"#, &tmp.path().join("a")),
            with_report(run_at("b-1-0", "backtest"), r#"{"sharpe":10.0}"#, &tmp.path().join("b")),
        ];
        let mut v: Vec<&ScannedRun> = store.iter().collect();
        sort_rows(&mut v, &store, "sharpe:asc").unwrap();
        assert_eq!(v[0].run_id, "a-1-0");
    }

    /// A sort key NO run carries is a typo, and a typo must be an error rather than a no-op ordering
    /// the operator will read as meaningful.
    #[test]
    fn a_sort_key_no_run_carries_is_a_usage_refusal() {
        let store = vec![run_at("a-1-0", "backtest")];
        let mut v: Vec<&ScannedRun> = store.iter().collect();
        let e = sort_rows(&mut v, &store, "sharp").expect_err("typo");
        assert_eq!(e.exit, crate::exit::Exit::Usage);
        assert!(e.message.contains("sharp"), "{}", e.message);
    }

    /// ⚠ **An EMPTY store is not a typo.** `all(Missing)` is VACUOUSLY TRUE over an empty slice, so
    /// the check that catches a misspelled metric used to fire on a fresh project too:
    /// `ls --sort sharpe` exited `2` saying "no run carries that field" when the answer was simply
    /// that there are no runs. That contradicts the rung this family declares for an empty listing.
    #[test]
    fn an_empty_store_sorts_without_accusing_the_operator_of_a_typo() {
        let store: Vec<ScannedRun> = Vec::new();
        let mut v: Vec<&ScannedRun> = Vec::new();
        sort_rows(&mut v, &store, "sharpe").expect("an empty store is an ANSWER, not a typo");
        sort_rows(&mut v, &store, "anything-at-all").expect("…and so is any key over it");
    }

    /// ⚠ ...and the same hole one step along: a `--where` that legitimately matched NOTHING leaves
    /// an empty survivor set over a NON-empty store. The key is validated against the STORE, so a
    /// real key still sorts and a typo is still caught, whatever the filter left behind.
    #[test]
    fn a_filter_that_matched_nothing_still_sorts_on_a_key_the_store_carries() {
        let tmp = tempfile::tempdir().unwrap();
        let store = vec![with_report(
            run_at("a-1-0", "backtest"),
            r#"{"sharpe":0.9}"#,
            &tmp.path().join("a"),
        )];
        let mut survivors: Vec<&ScannedRun> = Vec::new();

        sort_rows(&mut survivors, &store, "sharpe")
            .expect("the STORE carries `sharpe`; the filter simply kept no row");
        // ...and the typo is still refused over the same empty survivor set, which is the half a
        // check against the survivors could never do.
        let e = sort_rows(&mut survivors, &store, "sharp").expect_err("still a typo");
        assert_eq!(e.exit, crate::exit::Exit::Usage);
    }

    /// The `--json` document is an ARRAY of objects keyed by the SAME field vocabulary the table
    /// uses, so a `--cols` change and a `jq` filter cannot disagree about a name.
    #[test]
    fn the_json_document_is_keyed_by_the_same_field_names_as_the_table() {
        let r = run_at("1789213143-8821-00", "backtest");
        let cols = vec!["run_id".to_string(), "kind".to_string()];
        let doc: serde_json::Value =
            serde_json::from_str(&ls_json(&[&r], &cols, Path::new("/runs"))).unwrap();
        assert_eq!(doc["root"], serde_json::json!("/runs"));
        assert_eq!(doc["runs"][0]["run_id"], serde_json::json!("1789213143-8821-00"));
        assert_eq!(doc["runs"][0]["kind"], serde_json::json!("backtest"));
        assert_eq!(doc["count"], serde_json::json!(1));
    }
}
