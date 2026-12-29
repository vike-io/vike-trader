//! The Param scan & Validate pane's own parts: the parameter rows it keeps per strategy
//! ([`StudioParamRow`]), the reading of a row's range (`5..30 step 5`) and of the scan's size, the
//! discovery of a strategy's own parameters (a strategy file header's `[params]`, a Rhai script's
//! `param()`s, and the numeric `const`s a script would have to turn into `param()`s to be scanned), and
//! the last scan's results drawn in the pane: a heatmap over two scanned parameters and a sortable table.
//! A frame reads them off the answer's [`ScanModel`], made once per answer; it searches no point by name.
//!
//! A row's VALUE is what a Run uses and a TICKED row is scanned over its RANGE. The results are the
//! scan's own summary numbers (`vike_backtesthub_client::summary::ParamscanPointWire`, no drawdown among
//! them); a clicked point opens as the results pane opens one (`StudioResultsAction::OpenScanPoint`).

use std::time::Duration;

use serde::{Deserialize, Serialize};
use vike_analytics::INVALID_LABEL;
use vike_backtesthub_client::summary::{
    PARAMSCAN_ROWS_PAGE_SIZE_MAX, ParamscanPointWire, ParamscanSummaryWire,
};
use vike_config::params_text::{parse_axis, typed_by_base};
use vike_model::params::ParamValue;
use vike_ui_theme::components::ThemeTokens;
use vike_ui_theme::icons;
use vike_ui_theme::value::studio;

/// One parameter of the strategy as the pane keeps it, persisted per strategy in the workspace.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StudioParamRow {
    /// The parameter's name, as the strategy declares it.
    pub name: String,
    /// The value a Run uses; empty: the strategy's own.
    pub value: String,
    /// Whether the scan varies it over [`Self::range`].
    pub scan: bool,
    /// `5..30 step 5` or a comma list (`5, 10, 20`).
    pub range: String,
    /// The strategy's own default as text: the value field's hint. Rediscovered, never persisted.
    #[serde(skip)]
    pub default: String,
}

impl StudioParamRow {
    /// A row ticked to scan `range`.
    pub fn scanned(name: &str, range: &str) -> Self {
        Self { name: name.to_string(), scan: true, range: range.to_string(), ..Self::default() }
    }
}

/// **The test conditions**: the market a strategy is tested in, set once and used by a Run, a scan and a
/// walk-forward alike, persisted in the workspace (not per strategy).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct StudioTestConditions {
    /// The starting capital as typed; empty: the engine's default.
    pub(crate) capital: String,
    /// One row per cost param (`crate::studio`'s `STUDIO_COST_ROWS`: `commission`, `slippage`): its value
    /// every run uses (empty: the strategy's own) and, under "Advanced: also vary costs", a range a scan
    /// may vary it over.
    pub(crate) costs: Vec<StudioParamRow>,
    /// "Include funding": charge a perpetual's stored funding to every run. OFF unless ticked (the owner's ruling
    /// of 2026-11-20: a backtest runs without funding unless he asks). Absent from an older workspace: off.
    #[serde(default)]
    pub(crate) funding: bool,
}

impl StudioTestConditions {
    /// The starting capital, when the text is a number above zero.
    pub(crate) fn capital(&self) -> Option<f64> {
        self.capital.trim().parse::<f64>().ok().filter(|c| c.is_finite() && *c > 0.0)
    }
}

/// A row's text as a RANGE, `low..high step s` (`low..high` steps by 1): `low`, `low + s`, … up to
/// `high`, included when a step lands on it. Whole numbers when all three are written whole, else
/// numbers rounded to the decimals `low` and `s` were written with, so `0.1..0.3 step 0.1` ends at
/// `0.3`. `None` when the text is not a range (it has no `..`); `Some` of nothing when it is one that
/// names no value: a bound that is not a number, a step at or below zero, `high` below `low`, or more
/// than [`PARAMSCAN_ROWS_PAGE_SIZE_MAX`] values (a typo such as `0..1e9` must not expand on the paint
/// thread).
pub(crate) fn range_values(text: &str) -> Option<Vec<ParamValue>> {
    let text = text.trim().to_ascii_lowercase();
    let (low, rest) = text.split_once("..")?;
    let (high, step) = rest.split_once("step").unwrap_or((rest, "1"));
    let number = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let (Some(lo), Some(hi), Some(st)) = (number(low), number(high), number(step)) else {
        return Some(Vec::new());
    };
    let steps = ((hi - lo) / st + 1e-9).floor();
    if st <= 0.0 || hi < lo || steps >= PARAMSCAN_ROWS_PAGE_SIZE_MAX as f64 {
        return Some(Vec::new());
    }
    let whole = [low, high, step].iter().all(|s| s.trim().parse::<i64>().is_ok());
    // An exponent (`1e-3`) has no decimals to count, so it is left unrounded, and so is a number written
    // with more decimals than a power of ten holds exactly (past 22, `power_of_ten` has no answer).
    let decimals =
        [low, step].iter().map(|s| s.trim()).try_fold(0, |most, s| match s.contains('e') {
            true => None,
            false => Some(s.split_once('.').map_or(0, |(_, f)| f.len()).max(most)),
        });
    let scale =
        decimals.and_then(|d| i32::try_from(d).ok()).and_then(vike_math::powers::power_of_ten);
    Some(
        (0..=steps as usize)
            .map(|i| {
                let v = lo + i as f64 * st;
                match (whole, scale) {
                    (true, _) => ParamValue::Int(v.round() as i64),
                    (false, Some(scale)) => ParamValue::Float((v * scale).round() / scale),
                    (false, None) => ParamValue::Float(v),
                }
            })
            .collect(),
    )
}

/// One row's text → its values: a range ([`range_values`]) typed by `base` as a list's values are, else
/// the comma list or TOML array `vike_config::params_text::parse_axis` reads (the CLI's
/// `--set paramscan.<k>=…` reads no range).
pub(crate) fn axis_values(text: &str, base: Option<&ParamValue>) -> Vec<ParamValue> {
    match range_values(text) {
        Some(values) => values.into_iter().map(|v| typed_by_base(v, base)).collect(),
        None => parse_axis(text, base),
    }
}

/// How many runs a scan of axes of these sizes is: their product, saturating rather than wrapping.
pub(crate) fn scan_total(counts: &[usize]) -> usize {
    counts.iter().fold(1usize, |total, &n| total.saturating_mul(n))
}

/// The scan's size in words: `6 × 5 = 30 runs`, `6 runs` for one scanned row, empty for none.
pub(crate) fn scan_size_line(counts: &[usize]) -> String {
    let total = scan_total(counts);
    let runs = if total == 1 { "1 run".to_string() } else { format!("{total} runs") };
    match counts {
        [] => String::new(),
        [_] => runs,
        _ => {
            let factors: Vec<String> = counts.iter().map(ToString::to_string).collect();
            format!("{} = {runs}", factors.join(" × "))
        }
    }
}

/// `line` as a top-level `const NAME = <number>;` declaration: its name, its number as written and what
/// follows the `;`. Only a line starting in the first column counts (a hook body's lines are indented).
fn numeric_constant(line: &str) -> Option<(&str, &str, &str)> {
    let rest = line.strip_prefix("const ")?;
    let (name, rest) = rest.split_once('=')?;
    let name = name.trim();
    let first = name.chars().next()?;
    let word = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !(first.is_ascii_alphabetic() || first == '_') || !word {
        return None;
    }
    let (value, tail) = rest.split_once(';')?;
    let value = value.trim();
    value.parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some((name, value, tail))
}

/// Each line of `src` (its `\n` kept), with whether it is code: a line that STARTS inside a string literal
/// is not. A backtick string spans lines, and a `"` one does past a `\` at its line's end; a `'x'`
/// character and a `//` comment open none.
// shortcut: a `/* */` comment is not read (a quote inside one opens a string); read it if one bites.
fn code_lines(src: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut open: Option<char> = None;
    src.split_inclusive('\n').map(move |line| {
        let code = open.is_none();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match (open, c) {
                // Only a `"` string escapes; a backtick string is literal.
                (Some('"'), '\\') => {
                    chars.next();
                }
                (Some(quote), c) if c == quote => open = None,
                (Some(_), _) => {}
                (None, '"' | '`') => open = Some(c),
                (None, '/') if chars.as_str().starts_with('/') => break,
                (None, '\'') => {
                    let mut escaped = false;
                    for c in chars.by_ref() {
                        match (escaped, c) {
                            (false, '\\') => escaped = true,
                            (false, '\'') => break,
                            _ => escaped = false,
                        }
                    }
                }
                (None, _) => {}
            }
        }
        (line, code)
    })
}

/// The names of `src`'s top-level numeric `const`s: numbers a scan cannot vary, since a scan varies only
/// what `param()` reads. A line inside a string literal is text, not a `const` ([`code_lines`]).
pub(crate) fn fixed_constants(src: &str) -> Vec<String> {
    let code = code_lines(src).filter(|(_, code)| *code).map(|(line, _)| line);
    code.filter_map(numeric_constant).map(|(name, _, _)| name.to_string()).collect()
}

/// `src` with each of [`fixed_constants`] reading a `param()` of its own name and number
/// (`const FAST = param("FAST", 5).to_int();`, the `.to_int()` keeping a whole number whole): the idiom
/// `crates/vike-tradehub/src/config/mount.rs`'s `resolve_script` documents. Every other line is untouched,
/// a line inside a string literal among them.
pub(crate) fn constants_as_params(src: &str) -> String {
    code_lines(src)
        .map(|(line, code)| match numeric_constant(line).filter(|_| code) {
            Some((name, value, tail)) => {
                let to_int = if value.parse::<i64>().is_ok() { ".to_int()" } else { "" };
                format!("const {name} = param(\"{name}\", {value}){to_int};{tail}")
            }
            None => line.to_string(),
        })
        .collect()
}

/// A parameter value as the pane prints it: a `Float` as an `f64` prints (`5`, `2.5`), anything else
/// its TOML text.
pub(crate) fn value_text(v: &ParamValue) -> String {
    match v {
        ParamValue::Float(x) => format!("{x}"),
        other => format!("{other}"),
    }
}

/// A strategy file header's own parameters as `(name, default as text)`, in declaration order: its `number` and
/// `integer` keys (`vike_strategy::file::StrategyFileHeader`; the default, else the range's low end, else empty).
/// `None` when the text carries no header that reads: the caller keeps the rows it has. A Rhai script's
/// parameters are the backtest server's to read ([`rhai_rows`]).
pub(crate) fn header_params(text: &str) -> Option<Vec<(String, String)>> {
    use vike_strategy::file::{ParamType, StrategyFileHeader};
    let header = StrategyFileHeader::parse(text).ok()?;
    let numeric = |p: &&(String, vike_strategy::file::StrategyFileHeaderParam)| {
        matches!(p.1.r#type, ParamType::Number | ParamType::Integer)
    };
    let default = |p: &vike_strategy::file::StrategyFileHeaderParam| match (&p.default, p.range) {
        (Some(v), _) => value_text(v),
        (None, Some([low, _])) => format!("{low}"),
        (None, None) => String::new(),
    };
    Some(header.params.iter().filter(numeric).map(|(n, p)| (n.clone(), default(p))).collect())
}

/// A Rhai script's `param(name, default)` knobs, as the backtest server read them off its text, as rows'
/// `(name, default as text)`.
pub(crate) fn rhai_rows(found: &[(String, f64)]) -> Vec<(String, String)> {
    found.iter().map(|(name, default)| (name.clone(), format!("{default}"))).collect()
}

/// `rows` re-cut to `declared`: one row per declared name in its order, keeping what the user set on a
/// row of that name (in `rows`, else in `dropped`), each carrying its default. A row the strategy no
/// longer declares moves to `dropped`, so a name edited mid-word (`fast`, `fas`, `fast`: each keystroke
/// compiles) gets its value, tick and range back; `dropped` empties at the first re-cut that declares
/// exactly the names `rows` had, once the edit has settled.
pub(crate) fn rows_for(
    declared: Vec<(String, String)>,
    rows: &[StudioParamRow],
    dropped: &mut Vec<StudioParamRow>,
) -> Vec<StudioParamRow> {
    if declared.iter().map(|(name, _)| name).eq(rows.iter().map(|r| &r.name)) {
        dropped.clear();
    }
    let cut: Vec<StudioParamRow> = declared
        .into_iter()
        .map(|(name, default)| {
            let kept = rows.iter().chain(dropped.iter()).find(|r| r.name == name).cloned();
            let row = kept.unwrap_or_else(|| StudioParamRow { name, ..StudioParamRow::default() });
            StudioParamRow { default, ..row }
        })
        .collect();
    for row in rows.iter().filter(|r| !cut.iter().any(|c| c.name == r.name)) {
        dropped.retain(|d| d.name != row.name);
        dropped.push(row.clone());
    }
    cut
}

/// How long a scan took, in words: `12.4 seconds`, `2 minutes 5 seconds`.
pub(crate) fn took_text(took: Duration) -> String {
    let seconds = took.as_secs_f64();
    if seconds < 60.0 {
        format!("{seconds:.1} seconds")
    } else {
        format!("{} minutes {} seconds", took.as_secs() / 60, took.as_secs() % 60)
    }
}

/// `name=value, …` of one point's overrides, `axes` its scan's names (its values are by position).
pub(crate) fn point_label(axes: &[String], point: &ParamscanPointWire) -> String {
    let pairs: Vec<String> =
        axes.iter().zip(&point.values).map(|(k, v)| format!("{k}={}", value_text(v))).collect();
    pairs.join(", ")
}

fn compare_values(a: &ParamValue, b: &ParamValue) -> std::cmp::Ordering {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        _ => value_text(a).cmp(&value_text(b)),
    }
}

/// A point's Sharpe when it ran and is valid, else `None`: what colours a cell and sorts a column.
fn ranked_sharpe(point: &ParamscanPointWire) -> Option<f64> {
    point.sharpe.filter(|s| s.is_finite() && point.invalid.is_none())
}

/// The table's columns after the parameters: the ranking metric first. The maximum drawdown (third) is the one
/// whose best is its LOWEST. A study's points use them too (`crate::panes::research`'s known part).
pub(crate) const METRIC_COLUMNS: [&str; 5] =
    ["Sharpe", "Total return", "Maximum drawdown", "Final equity", "Trades"];

/// Whether a click on `column` (of a table whose first columns are `names`) sorts it falling first: a metric's
/// best on top, which for the maximum drawdown is its lowest; a parameter rises first.
fn falls_first(names: &[String], column: usize) -> bool {
    !matches!(column.checked_sub(names.len()), None | Some(2))
}

/// A point's maximum drawdown cell: a percent of the peak, INVALID for a point whose equity reached zero, `—`
/// from an older server, which sends none.
pub(crate) fn drawdown_cell(point: &ParamscanPointWire) -> String {
    match (point.invalid.is_some(), point.max_drawdown) {
        (true, _) => INVALID_LABEL.to_string(),
        (false, Some(dd)) => crate::panes::results::percent(dd),
        (false, None) => "—".to_string(),
    }
}

/// A point's [`METRIC_COLUMNS`] cells: Sharpe, total return (two decimals), maximum drawdown, final equity and
/// trades, an INVALID point's ratios reading INVALID. The scan table's and a study's points' one rendering.
pub(crate) fn point_cells(p: &ParamscanPointWire) -> [String; 5] {
    let [sharpe, _, equity] = crate::panes::results::scan_cells(p);
    let total_return = match (p.invalid.is_some(), p.total_return) {
        (true, _) => INVALID_LABEL.to_string(),
        (false, Some(r)) => crate::panes::results::percent(r),
        (false, None) => "—".to_string(),
    };
    [sharpe, total_return, drawdown_cell(p), equity, p.n_trades.to_string()]
}

/// A heatmap's cells: for each value of the axis down and each of the axis across, the best point there.
type HeatCells = Vec<Vec<Option<usize>>>;

/// A table order: the sort it was asked for (a column and whether it falls; none: the scan's own ranking), and
/// the points in that order.
type TableOrder = (Option<(usize, bool)>, Vec<usize>);

/// **What the pane reads off ONE scan answer**, built the first frame the answer is drawn and kept in egui's
/// memory until another answer comes (`scan_results_ui`). A frame reads it and searches no point by parameter
/// name: the heatmap did, for every cell over every point, which was seconds a frame at
/// `vike_backtesthub_client::summary::PARAMSCAN_POINTS_MAX` points. The heatmap's cells, the table's order and a
/// table row's text are each made once, the first time they are asked for, and kept.
#[derive(Clone, Default)]
pub(crate) struct ScanModel {
    /// The answer it was read off: its points' buffer, their count, the best index and the first and last
    /// points' Sharpe bits, with `run`. Another answer is another buffer while the last is held
    /// (`StudioState::sweep_last` is replaced, never edited); the rest guards a freed buffer reused by an
    /// answer that landed while the pane was not drawn.
    answer: (usize, usize, usize, u64, u64),
    run: String,
    /// The scan's parameters that vary from point to point, in the first point's order: the heatmap's axes
    /// and the table's parameter columns. A parameter held at one value is not one of them.
    pub(crate) names: Vec<String>,
    /// Per name, its distinct values over the points in ascending order.
    values: Vec<Vec<ParamValue>>,
    /// Point `p`'s value of name `n` as an index into `values[n]`, at `p * names.len() + n`; `None` where the
    /// point carries none.
    at: Vec<Option<u32>>,
    /// The Sharpe range the heatmap's colours span, seeded by a real Sharpe: none when no point ranks, and
    /// then no cell is filled.
    sharpe_range: Option<(f64, f64)>,
    /// Per point, the words of its heatmap cell (empty when there is no heatmap).
    heat_words: Vec<String>,
    /// The last heatmap asked for: its axes (indices into `names`) and its cells.
    heat: Option<((usize, usize), HeatCells)>,
    /// The last table order asked for: its sort and its rows.
    order: Option<TableOrder>,
    /// Per point, its table row's cells once drawn.
    rows: Vec<Option<Vec<String>>>,
}

/// A point's heatmap words: its Sharpe at two decimals, INVALID, or `—` when it has none.
fn heat_word(point: &ParamscanPointWire) -> String {
    match (ranked_sharpe(point), &point.invalid) {
        (_, Some(_)) => INVALID_LABEL.to_string(),
        (Some(s), None) => format!("{s:.2}"),
        (None, None) => "—".to_string(),
    }
}

impl ScanModel {
    /// The model of `sweep`: one pass over the points per parameter of the scan (`axes`, each a position in a
    /// point's values).
    pub(crate) fn of(sweep: &ParamscanSummaryWire) -> Self {
        let points = &sweep.points;
        let (mut names, mut values, mut columns) = (Vec::new(), Vec::new(), Vec::new());
        let firsts = points.first().map_or(&[][..], |p| p.values.as_slice());
        for (axis, (name, first)) in sweep.axes.iter().zip(firsts).enumerate() {
            if !points.iter().any(|p| p.values.get(axis).is_some_and(|v| v != first)) {
                continue;
            }
            // The values in the order met, each point's as an index among them.
            let mut seen: std::collections::HashMap<&ParamValue, u32> = Default::default();
            let mut met: Vec<&ParamValue> = Vec::new();
            let column: Vec<Option<u32>> = points
                .iter()
                .map(|p| {
                    let v = p.values.get(axis)?;
                    Some(*seen.entry(v).or_insert_with(|| {
                        met.push(v);
                        (met.len() - 1) as u32
                    }))
                })
                .collect();
            // Ascending; equals keep the order met (a stable sort).
            let mut ascending: Vec<usize> = (0..met.len()).collect();
            ascending.sort_by(|&a, &b| compare_values(met[a], met[b]));
            let mut rank = vec![0u32; met.len()];
            for (r, &m) in ascending.iter().enumerate() {
                rank[m] = r as u32;
            }
            values.push(ascending.iter().map(|&m| met[m].clone()).collect::<Vec<_>>());
            columns
                .push(column.into_iter().map(|c| c.map(|m| rank[m as usize])).collect::<Vec<_>>());
            names.push(name.clone());
        }
        let at = (0..points.len()).flat_map(|p| columns.iter().map(move |c| c[p])).collect();
        let sharpe_range = points.iter().filter_map(ranked_sharpe).fold(None, |range, s| {
            Some(range.map_or((s, s), |(low, high): (f64, f64)| (low.min(s), high.max(s))))
        });
        let heat_words = match names.len() {
            0 | 1 => Vec::new(),
            _ => points.iter().map(heat_word).collect(),
        };
        Self {
            answer: Self::answer_of(sweep),
            run: sweep.run.clone(),
            names,
            values,
            at,
            sharpe_range,
            heat_words,
            heat: None,
            order: None,
            rows: vec![None; points.len()],
        }
    }

    fn answer_of(sweep: &ParamscanSummaryWire) -> (usize, usize, usize, u64, u64) {
        let sharpe =
            |p: Option<&ParamscanPointWire>| p.and_then(|p| p.sharpe).map_or(0, f64::to_bits);
        let points = &sweep.points;
        let ends = (sharpe(points.first()), sharpe(points.last()));
        (points.as_ptr() as usize, points.len(), sweep.best_index, ends.0, ends.1)
    }

    /// Whether this is the model of `sweep`.
    fn is_of(&self, sweep: &ParamscanSummaryWire) -> bool {
        self.answer == Self::answer_of(sweep) && self.run == sweep.run
    }

    /// Point `point`'s value of the `name`-th scanned parameter.
    fn value(&self, point: usize, name: usize) -> Option<&ParamValue> {
        let at = self.at[point * self.names.len() + name]?;
        self.values[name].get(at as usize)
    }

    /// The heatmap over the `x`-th scanned parameter (across) and the `y`-th (down): for each of `y`'s values
    /// and each of `x`'s, in ascending order, the index of the best point there, `None` where the scan has
    /// none. The points are ranked best first, so the first one met is the best; with more than two scanned
    /// parameters a cell is the best over the others. One pass over the points, kept until the axes change.
    pub(crate) fn heatmap(&mut self, x: usize, y: usize) -> &[Vec<Option<usize>>] {
        if !matches!(&self.heat, Some((axes, _)) if *axes == (x, y)) {
            let mut cells = vec![vec![None; self.values[x].len()]; self.values[y].len()];
            let n = self.names.len();
            for point in 0..self.rows.len() {
                if let (Some(xi), Some(yi)) = (self.at[point * n + x], self.at[point * n + y]) {
                    cells[yi as usize][xi as usize].get_or_insert(point);
                }
            }
            self.heat = Some(((x, y), cells));
        }
        self.heat.as_ref().map_or(&[], |(_, cells)| cells.as_slice())
    }

    /// One point's value in column `column` of the table, for sorting.
    fn sort_key(&self, sweep: &ParamscanSummaryWire, point: usize, column: usize) -> Option<f64> {
        let p = &sweep.points[point];
        match column.checked_sub(self.names.len()) {
            None => self.value(point, column).and_then(ParamValue::as_f64),
            Some(0) => ranked_sharpe(p),
            Some(1) => p.total_return.filter(|_| p.invalid.is_none()),
            Some(2) => p.max_drawdown.filter(|_| p.invalid.is_none()),
            Some(3) => Some(p.final_equity),
            Some(_) => Some(p.n_trades as f64),
        }
    }

    /// The table's rows in order: ranked (the scan's own order) when `sort` is `None`, else by that column,
    /// falling when its flag says so; a point with no number there sorts last either way. Kept until the sort
    /// changes.
    pub(crate) fn order(
        &mut self,
        sweep: &ParamscanSummaryWire,
        sort: Option<(usize, bool)>,
    ) -> &[usize] {
        if !matches!(&self.order, Some((kept, _)) if *kept == sort) {
            let mut rows: Vec<usize> = (0..self.rows.len()).collect();
            if let Some((column, falling)) = sort {
                let keys: Vec<Option<f64>> =
                    rows.iter().map(|&i| self.sort_key(sweep, i, column)).collect();
                rows.sort_by(|&a, &b| match (keys[a], keys[b]) {
                    (Some(x), Some(y)) if falling => y.total_cmp(&x),
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                });
            }
            self.order = Some((sort, rows));
        }
        self.order.as_ref().map_or(&[], |(_, rows)| rows.as_slice())
    }

    /// Point `point`'s table cells: its scanned parameters, then Sharpe, total return (two decimals), maximum
    /// drawdown, final equity and trades. Made the first time the row is drawn, then kept.
    pub(crate) fn row(&mut self, sweep: &ParamscanSummaryWire, point: usize) -> &[String] {
        if self.rows[point].is_none() {
            let mut cells: Vec<String> = (0..self.names.len())
                .map(|n| self.value(point, n).map(value_text).unwrap_or_default())
                .collect();
            cells.extend(point_cells(&sweep.points[point]));
            self.rows[point] = Some(cells);
        }
        self.rows[point].as_deref().unwrap_or_default()
    }
}

/// What the pane keeps between frames about the results on screen: the two parameters the heatmap
/// spans (indices into [`ScanModel::names`]) and the table's sort. Egui's memory: a view choice, not
/// state the Studio persists.
#[derive(Clone, Copy, Default)]
struct ScanView {
    x: usize,
    y: usize,
    sort: Option<(usize, bool)>,
}

/// **The last scan's results, drawn in the pane**: a heatmap of the Sharpe over two scanned parameters
/// (chosen when the scan varies more than two), the best point marked with the trophy, then the table of
/// every point, sortable by any column. `shown` is the point on screen in the results pane. Returns the
/// point clicked, for the caller to open. What it reads off the answer is its [`ScanModel`], made once.
pub(crate) fn scan_results_ui(
    ui: &mut egui::Ui,
    sweep: &ParamscanSummaryWire,
    shown: Option<usize>,
) -> Option<usize> {
    let id = egui::Id::unique("studio-param-scan-view");
    let model_id = egui::Id::unique("studio-param-scan-model");
    let mut view: ScanView = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let kept = ui.data_mut(|d| d.remove_temp::<ScanModel>(model_id));
    let mut model = kept.filter(|m| m.is_of(sweep)).unwrap_or_else(|| ScanModel::of(sweep));
    if let Some((words, engine)) = crate::panes::results::engine_cell(sweep.engine) {
        ui.label(egui::RichText::new(format!("{words}: {engine}")).strong());
    }
    // Solid bars on the heatmap's and the table's scrolls: egui's floating ones show only under a hovering
    // pointer, so the table's last columns read as cut off at the panel's edge.
    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
    let names = model.names.len();
    let mut open = None;
    if names >= 2 {
        view.x = view.x.min(names - 1);
        view.y = view.y.min(names - 1);
        if view.x == view.y {
            (view.x, view.y) = (0, 1);
        }
        if names > 2 {
            ui.horizontal(|ui| {
                axis_picker(ui, "Across", "studio-param-scan-x", &model.names, &mut view.x);
                axis_picker(ui, "Down", "studio-param-scan-y", &model.names, &mut view.y);
            });
        }
        open = heatmap_ui(ui, sweep, &mut model, (view.x, view.y), shown);
        ui.add_space(vike_ui_theme::metrics::space::MD);
    }
    open = table_ui(ui, sweep, &mut model, shown, &mut view.sort).or(open);
    ui.data_mut(|d| {
        d.insert_temp(id, view);
        d.insert_temp(model_id, model);
    });
    open
}

fn axis_picker(ui: &mut egui::Ui, words: &str, salt: &str, names: &[String], at: &mut usize) {
    let label = ui.label(egui::RichText::new(words).weak()).id;
    egui::ComboBox::from_id_salt(salt)
        .selected_text(names[*at].as_str())
        .show_index(ui, at, names.len(), |i| names[i].clone())
        .labelled_by(label);
}

/// The heatmap over the scanned parameters `axes` (across, down): one cell per pair of values, its colour the
/// cell's Sharpe from the lowest to the highest (`vike_ui_theme::heat::ramp`), its text that Sharpe, the trophy
/// on the best point; a cell's point is described only while it is hovered.
fn heatmap_ui(
    ui: &mut egui::Ui,
    sweep: &ParamscanSummaryWire,
    model: &mut ScanModel,
    (x, y): (usize, usize),
    shown: Option<usize>,
) -> Option<usize> {
    let tk = ThemeTokens::of(ui.ctx());
    let cell = egui::vec2(tk.metrics.control_height * 2.0, tk.metrics.control_height);
    let mut open = None;
    let title = format!("Sharpe by {} (across) and {} (down)", model.names[x], model.names[y]);
    ui.label(egui::RichText::new(title).weak());
    model.heatmap(x, y);
    let Some((_, cells)) = &model.heat else { return None };
    let (xs, ys) = (&model.values[x], &model.values[y]);
    egui::ScrollArea::horizontal().id_salt("studio-param-scan-heatmap").show(ui, |ui| {
        egui::Grid::new("studio-param-scan-heatmap-grid").show(ui, |ui| {
            ui.label("");
            for xv in xs {
                ui.label(egui::RichText::new(value_text(xv)).weak());
            }
            ui.end_row();
            for (yv, row) in ys.iter().zip(cells) {
                ui.label(egui::RichText::new(value_text(yv)).weak());
                for &at in row {
                    let Some(i) = at else {
                        ui.label("");
                        continue;
                    };
                    let point = &sweep.points[i];
                    let words = model.heat_words[i].as_str();
                    let text: egui::WidgetText = if i == sweep.best_index {
                        icons::BEST.before(ui.style(), egui::RichText::new(words)).into()
                    } else {
                        words.into()
                    };
                    let mut button =
                        egui::Button::selectable(shown == Some(i), text).min_size(cell);
                    if let (Some(s), Some((low, high))) = (ranked_sharpe(point), model.sharpe_range)
                    {
                        let t = if high > low { (s - low) / (high - low) } else { 0.5 };
                        button = button.fill(vike_ui_theme::heat::ramp(t as f32));
                    }
                    // The heat fill covers the selected look, so the open point is outlined.
                    if shown == Some(i) {
                        let edge = vike_ui_theme::metrics::stroke::EDGE;
                        button = button.stroke(egui::Stroke::new(edge, tk.theme.text));
                    }
                    let hover = |ui: &mut egui::Ui| {
                        let why = point.invalid.as_deref().unwrap_or_default();
                        ui.label(
                            format!("{}\n{}", point_label(&sweep.axes, point), why).trim_end(),
                        );
                    };
                    if ui.add(button).on_hover_ui(hover).clicked() {
                        open = Some(i);
                    }
                }
                ui.end_row();
            }
        });
    });
    open
}

/// The table of every point: its scanned parameters, then Sharpe, total return (two decimals), final
/// equity and trades. A header sorts by its column (again to reverse); any cell opens its point. Only the
/// rows on screen are laid out (`egui::ScrollArea::show_rows`; the header is row 0).
fn table_ui(
    ui: &mut egui::Ui,
    sweep: &ParamscanSummaryWire,
    model: &mut ScanModel,
    shown: Option<usize>,
    sort: &mut Option<(usize, bool)>,
) -> Option<usize> {
    let mut open = None;
    let row_height = ui.spacing().interact_size.y;
    // Its own height even at the foot of the panel's scroll: sized by the room left on screen, it showed
    // a row and a half there (egui's 64 px floor).
    egui::ScrollArea::both()
        .id_salt("studio-param-scan-table")
        .max_height(studio::COMPARE_SCROLL_MAX_HEIGHT)
        .min_scrolled_height(studio::COMPARE_SCROLL_MAX_HEIGHT)
        .show_rows(ui, row_height, sweep.points.len() + 1, |ui, visible| {
            let grid = egui::Grid::new("studio-param-scan-table-grid").striped(true);
            grid.start_row(visible.start).show(ui, |ui| {
                for row in visible {
                    let Some(at) = row.checked_sub(1) else {
                        header_row(ui, &model.names, sort);
                        continue;
                    };
                    let i = model.order(sweep, *sort)[at];
                    let invalid = sweep.points[i].invalid.as_deref();
                    for (column, words) in model.row(sweep, i).iter().enumerate() {
                        let text: egui::WidgetText = if column == 0 && i == sweep.best_index {
                            icons::BEST.before(ui.style(), egui::RichText::new(words)).into()
                        } else {
                            words.as_str().into()
                        };
                        let cell = ui.selectable_label(shown == Some(i), text);
                        let cell = match invalid {
                            Some(why) => cell.on_hover_text(why),
                            None => cell,
                        };
                        if cell.clicked() {
                            open = Some(i);
                        }
                    }
                    ui.end_row();
                }
            });
        });
    open
}

/// The table's header: a click sorts by its column, again to reverse.
fn header_row(ui: &mut egui::Ui, names: &[String], sort: &mut Option<(usize, bool)>) {
    let headers = names.iter().map(String::as_str).chain(METRIC_COLUMNS.iter().copied());
    for (column, header) in headers.enumerate() {
        let (on, falling) = match *sort {
            Some((c, falling)) if c == column => (true, falling),
            _ => (false, false),
        };
        let text: egui::WidgetText = match (on, falling) {
            (true, true) => icons::SORT_DESCENDING.before(ui.style(), header).into(),
            (true, false) => icons::SORT_ASCENDING.before(ui.style(), header).into(),
            (false, _) => egui::RichText::new(header).strong().into(),
        };
        let clicked = ui
            .selectable_label(on, text)
            .on_hover_text("Sort by this column; again to reverse")
            .clicked();
        if clicked {
            let first = falls_first(names, column);
            *sort = Some((column, if on { !falling } else { first }));
        }
    }
    ui.end_row();
}

#[cfg(test)]
mod tests;
