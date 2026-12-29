//! `render_html` — the self-contained HTML tearsheet: ONE document string (no external assets,
//! no scripts, no new deps) a browser renders directly. Its sibling `render_comparison_html` renders a
//! [`TradingResultsComparison`] in the same stylesheet.
//!
//! Moved here out of `vike-report` on 2026-09-28 with the document it renders
//! ([`crate::results_table`] carries the argument), so a consumer that renders a report it already
//! holds links no journal reader.
//!
//! Composition, not computation: the metrics table is [`TradingResultsTable::rendered_rows`] — the SAME
//! `(id, text)` pairs the text tearsheet prints, in `vike_analytics::metric_catalog::METRICS`
//! declaration order — and the monthly-returns table reuses
//! `vike_analytics::periods::monthly_return_matrix` (the existing calendar-bucketing oracle) over
//! the SAME equity curve/timestamps the sheet was built from. The only math done here is
//! presentational: mapping series points onto hand-rolled inline-SVG path coordinates (equity curve
//! + underwater drawdown), plus the running-peak drawdown series those pixels plot.
//!
//! ⚠ **This file used to keep its OWN row vector, and that was one of the three hand copies
//! `vike_analytics::metric_catalog`'s module doc names.** Twenty-five `(label, format!(…))` pairs:
//! a shorter roster than the catalog, prose labels that named the same numbers by different words
//! than `--metrics` does, and four hand-applied `* 100.0`s — of which `total fees` and
//! `expected payoff` were MONEY rows printed at four decimals, the precision defect
//! `vike_analytics::metric_catalog::MetricUnit::render`'s doc records. The table is a fold over the
//! sheet's rows now, so this renderer can no longer disagree with the text one about which metrics
//! exist, what they are called, or how they read.
//!
//! ⚠ **That said FIVE `* 100.0`s until somebody counted them, and the wrong number was this
//! paragraph's own point wearing a miscount.** COUNTED over the deleted vector — the pre-branch
//! file at `a79aac51`, its `let metrics: Vec<(&str, String)> = vec![` block — 25 rows carrying
//! exactly four: `total return`, `win rate`, `max drawdown`, `cagr`. Five is the number of
//! `MetricUnit::Percent` specs in `crates/vike-analytics/src/metric_catalog.rs`'s `METRICS`, read
//! onto the vector instead; the one of those five the vector had no row for is `long_ratio` — so
//! the absent fifth `* 100.0` was absent for exactly the reason the sentence above gives, "a
//! shorter roster than the catalog". The three `* 100.0`s still in this file were never row
//! renderings and are untouched by the fold: `drawdown_percent`'s underwater SERIES, and the two percent
//! cells in `monthly_table`.
//!
//! ⚠ **One hand-precision site REMAINS, and the tree's two period-return renderers disagree
//! about it.** `monthly_table` writes its month cells as `{:+.2}%`, while
//! `vike_analytics::periods::periodic_returns_text` renders the SAME ROWS through
//! `MetricUnit::Percent`, i.e. `{:.4}%`. The same rows literally, not merely the same quantity:
//! `monthly_return_matrix` opens with `periodic_returns(equity_curve, timestamps, "monthly")`,
//! which is exactly what that text renderer is handed. (The `year Σ` cell is a different animal —
//! `monthly_return_matrix`'s own compounded product, with no text twin.) The catalog is the
//! convention for a percent METRIC; `{:+.2}%` is a HEATMAP convention — explicit sign, two digits,
//! thirteen percent cells a row that have to stay narrow enough to read as a grid — and it is
//! argued nowhere. So the disagreement is RECORDED here rather than repaired: both sides are
//! pinned by a test (`monthly_table_renders_calendar_buckets` asserts `+5.00%` here,
//! `crates/vike-analytics/src/periods_tests.rs`'s
//! `periodic_returns_text_renders_a_row_per_bucket_with_percent_scaling` asserts `2.0000%` there),
//! and this side renders PUBLISHED HTML — so choosing one convention is a decision with an output
//! change in it, not a doc sweep.
//!
//! Styling is a minimal embedded stylesheet, dark-friendly via `color-scheme` +
//! `prefers-color-scheme` (no theme toggle, no fonts, no JS). Sections degrade gracefully: an
//! empty/short equity curve renders a "(no equity samples)" note instead of an SVG, and the
//! monthly table appears only when timestamps align 1:1 with the curve (calendar bucketing needs
//! a ts per sample).
//!
//! NON-FINITE INPUTS are a first-class degradation case, not an assumed-impossible one: a stored
//! `kind=equity` sample read through `--store` is data from another process, and a single
//! `NaN`/`inf` would otherwise reach the SVG `points`/`d` attribute as a literal `NaN`/`inf`
//! token — invalid SVG that browsers handle by silently truncating the chart (a blank/partial
//! plot, no error). Every charted series is therefore gated on `chartable` (finite AND >= 2
//! points), and a non-finite monthly-return cell renders as the empty marker rather than
//! `+NaN%`.

use std::fmt::Write as _;

use vike_trade_ledger::TradeClosedMetrics;

use crate::mtm::MarkToMarketRuntimeStatistics;
use crate::periods::{monthly_return_matrix, period_key};
use crate::results_comparison::{TradingResultsComparison, side_label};
use crate::results_table::{INVALID_LABEL, TradingResultsTable};

/// Chart geometry: one fixed viewBox, responsive via CSS (`width:100%`).
const SVG_W: f64 = 860.0;
const SVG_H: f64 = 220.0;
const PAD: f64 = 12.0;

/// Minimal HTML escaping for text nodes/attribute values (name labels are free-form).
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Map series index -> x pixel.
fn x_at(i: usize, n: usize) -> f64 {
    if n <= 1 { SVG_W / 2.0 } else { PAD + i as f64 * (SVG_W - 2.0 * PAD) / (n - 1) as f64 }
}

/// Map value -> y pixel for a `[min, max]` range (a flat series centers on the mid-line).
fn y_at(v: f64, min: f64, max: f64) -> f64 {
    if max > min { PAD + (max - v) / (max - min) * (SVG_H - 2.0 * PAD) } else { SVG_H / 2.0 }
}

/// Can this series be drawn? A chart needs at least two points AND every sample finite.
///
/// The finiteness half is the load-bearing one: [`y_at`] would map a `NaN`/`inf` sample straight
/// into the SVG `points`/`d` attribute as a literal `NaN`/`inf` token. That is invalid SVG, and
/// browsers do not report it — they truncate the shape at the bad token, silently rendering a
/// partial or blank chart. Non-finite samples ARE reachable here (a `kind=equity` series read
/// through `--store` is data some other process wrote), so a whole-series gate, degrading to a
/// note, is the honest handling: better an explicit "not chartable" than a plausible-looking
/// plot that quietly stops early.
fn chartable(values: &[f64]) -> bool {
    values.len() >= 2 && values.iter().all(|v| v.is_finite())
}

/// The note that replaces a chart that cannot be drawn — distinguishes "there is nothing to plot"
/// from "there are samples, but they are not plottable", so a corrupt series is visible in the
/// document instead of looking like an empty run.
fn chart_note(values: &[f64]) -> &'static str {
    if values.len() < 2 {
        "(no equity samples)"
    } else {
        "(equity samples are not finite — chart omitted)"
    }
}

/// `points="x1,y1 x2,y2 ..."` for an SVG polyline over the series.
fn polyline_points(values: &[f64], min: f64, max: f64) -> String {
    let n = values.len();
    let mut pts = String::new();
    for (i, &v) in values.iter().enumerate() {
        if i > 0 {
            pts.push(' ');
        }
        let _ = write!(pts, "{:.1},{:.1}", x_at(i, n), y_at(v, min, max));
    }
    pts
}

/// Running-peak underwater series: the drawdown fraction from the running peak, negated (`<= 0`).
/// Presentational only — the scalar `max_drawdown` metric stays `metrics::max_drawdown`.
fn underwater(equity: &[f64]) -> Vec<f64> {
    let mut peak = f64::NEG_INFINITY;
    equity
        .iter()
        .map(|&v| {
            peak = peak.max(v);
            // `0.0 - d`, not `-d`: at a peak `-d` is `-0.0`, which the caption prints as `-0.00%`.
            vike_math::time_series::drawdown_fraction(peak, v).map_or(0.0, |d| 0.0 - d)
        })
        .collect()
}

/// One `<svg>` line chart (class-styled polyline). `filled` additionally closes the shape down
/// to the `baseline` value (used by the underwater chart to shade the drawdown area).
fn svg_chart(values: &[f64], class: &str, filled: bool, baseline: f64) -> String {
    let min = values.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let mut s = String::new();
    let _ = write!(
        s,
        "<svg viewBox=\"0 0 {SVG_W:.0} {SVG_H:.0}\" preserveAspectRatio=\"none\" \
         role=\"img\" class=\"chart\">"
    );
    if filled {
        // Polygon: baseline -> series -> baseline, closed. Shades the area under the line.
        let n = values.len();
        let y0 = y_at(baseline.min(max).max(min), min, max);
        let mut d = String::new();
        let _ = write!(d, "M {:.1},{:.1}", x_at(0, n), y0);
        for (i, &v) in values.iter().enumerate() {
            let _ = write!(d, " L {:.1},{:.1}", x_at(i, n), y_at(v, min, max));
        }
        let _ = write!(d, " L {:.1},{:.1} Z", x_at(n - 1, n), y0);
        let _ = write!(s, "<path class=\"{class}-fill\" d=\"{d}\" />");
    }
    let _ = write!(
        s,
        "<polyline class=\"{class}\" points=\"{}\" />",
        polyline_points(values, min, max)
    );
    s.push_str("</svg>");
    s
}

/// The `min`/`max` value captions under a chart.
fn range_caption(label: &str, min: f64, max: f64, unit: &str) -> String {
    format!("<p class=\"caption\">{label} range: {min:.2}{unit} … {max:.2}{unit}</p>")
}

/// The monthly-returns year x month table, or `None` when the inputs cannot be calendar-bucketed
/// (no timestamps, or a length mismatch with the curve).
///
/// ⚠ The `{:+.2}%` cells below are this tree's SECOND percent convention, not
/// `vike_analytics::metric_catalog::MetricUnit::Percent`'s, and the rows are literally the same
/// rows the text renderer prints at `{:.4}%`. Do not "align" them here — the argument, and the two
/// tests that pin both sides, are in this file's module doc; this one renders published HTML.
fn monthly_table(equity: &[f64], ts: &[i64]) -> Option<String> {
    if equity.len() < 2 || equity.len() != ts.len() {
        return None;
    }
    let m = monthly_return_matrix(equity, ts);
    if m.years.is_empty() {
        return None;
    }

    let mut s = String::new();
    s.push_str("<table class=\"monthly\"><thead><tr><th>year</th>");
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    for name in MONTHS {
        let _ = write!(s, "<th>{name}</th>");
    }
    s.push_str("<th>year Σ</th></tr></thead><tbody>");
    for year in &m.years {
        let _ = write!(s, "<tr><th>{year}</th>");
        let months = &m.matrix[year];
        for month in 1..=12u32 {
            // A non-finite bucket renders as the EMPTY marker, not as a signed number: the naive
            // `r < 0.0` sign test is false for `NaN`, so it would class one `pos` and print a
            // confidently green "+NaN%".
            match months.get(&month).copied().flatten() {
                Some(r) if r.is_finite() => {
                    let class = if r < 0.0 { "neg" } else { "pos" };
                    let _ = write!(s, "<td class=\"{class}\">{:+.2}%</td>", r * 100.0);
                }
                _ => s.push_str("<td class=\"empty\">·</td>"),
            }
        }
        let annual = m.annual[year];
        if annual.is_finite() {
            let class = if annual < 0.0 { "neg" } else { "pos" };
            let _ = write!(s, "<td class=\"{class} annual\">{:+.2}%</td>", annual * 100.0);
        } else {
            s.push_str("<td class=\"empty annual\">·</td>");
        }
        s.push_str("</tr>");
    }
    s.push_str("</tbody></table>");
    Some(s)
}

/// Render the whole tearsheet as ONE self-contained HTML document string.
///
/// `equity_curve`/`equity_timestamp` are the SAME series the sheet was assembled from
/// (`TradingResultsTable::from_result_parts`'s inputs) — passed back in because the flat sheet does not
/// retain them. `equity_timestamp` may be empty (or mismatched) — the monthly table and date captions
/// are then omitted; the metrics table and charts render regardless (charts need >= 2 points).
///
/// `captions` are lines printed under the heading, each its own caption: first the results' SOURCE LABEL
/// (`crate::results::TradingResults::source_label`: the source and the period in the one wording every view
/// uses), then what the sheet left out or could not convert (`trading_results_table_other_asset_commission_label`).
/// None prints none. The caller hands them in because the flat sheet carries no source of its own.
///
/// This is the DEFAULT render. To additionally render the [`MarkToMarketRuntimeStatistics`] block, call
/// [`render_html_with_stats`].
pub fn render_html(
    sheet: &TradingResultsTable,
    captions: &[&str],
    equity_curve: &[f64],
    equity_timestamp: &[i64],
) -> String {
    render_html_inner(sheet, captions, equity_curve, equity_timestamp, None, None)
}

/// [`render_html`] for a backtest that armed closed-trade accounting (its report's `closed_trades`):
/// buy and hold drawn dashed on the equity chart (when the curve has timestamps to place it by), and
/// two sections after the monthly table: the trades analysis in all, long and short columns, and the
/// list of trades. Every other part is [`render_html`]'s.
pub fn render_html_with_closed_trades(
    sheet: &TradingResultsTable,
    captions: &[&str],
    equity_curve: &[f64],
    equity_timestamp: &[i64],
    closed: &TradeClosedMetrics,
) -> String {
    render_html_inner(sheet, captions, equity_curve, equity_timestamp, None, Some(closed))
}

/// [`render_html`] plus an appended "Runtime exposure" section rendering `runtime` (turnover,
/// peak gross/net exposure, peak margin). The section is APPENDED to the default body, so
/// everything up to it is byte-identical to [`render_html`]'s output.
pub fn render_html_with_stats(
    sheet: &TradingResultsTable,
    captions: &[&str],
    equity_curve: &[f64],
    equity_timestamp: &[i64],
    runtime: &MarkToMarketRuntimeStatistics,
) -> String {
    render_html_inner(sheet, captions, equity_curve, equity_timestamp, Some(runtime), None)
}

/// The shared body. `runtime.is_none()` reproduces the pre-runtime-stats document byte-for-byte
/// (the section is only emitted, and only ever appended just before `</main>`, when `Some`).
fn render_html_inner(
    sheet: &TradingResultsTable,
    captions: &[&str],
    equity_curve: &[f64],
    equity_timestamp: &[i64],
    runtime: Option<&MarkToMarketRuntimeStatistics>,
    closed: Option<&TradeClosedMetrics>,
) -> String {
    let name = esc(sheet.name.as_deref().unwrap_or("(unnamed)"));

    // Metrics rows: the sheet's OWN rendering, which is `MetricUnit::render` over the catalog in
    // declaration order — see this module's doc for what the hand-written vector that used to be
    // here cost. The row LABEL is the catalog id, deliberately: it is the same string an operator
    // types at `--metrics` and the same key this document's JSON carries, so a row in the browser
    // and a `jq` filter name one thing.
    let metrics = sheet.rendered_rows();

    let mut out = String::with_capacity(16 * 1024);
    open_document(&mut out, &format!("Trading results — {name}"));

    let _ = write!(out, "<h1>Trading results <span class=\"name\">{name}</span></h1>");
    // The source and period, in the words every view labels results with, then the sheet's own notes.
    for line in captions {
        let _ = write!(out, "<p class=\"caption\">{}</p>", esc(line));
    }
    // Date range caption (calendar labels reuse the periods.rs formatter — no date dep here).
    // Gated on >= 2 samples, matching the charts below: a no-trades journal yields the seed-only
    // `equity = [seed]` / `ts = [0]` pair, which a mere non-empty test would caption
    // "1970-01-01 … 1970-01-01 UTC · 1 equity samples" directly above two "(no equity samples)"
    // notes — an internally contradictory document.
    if equity_curve.len() >= 2 && equity_timestamp.len() == equity_curve.len() {
        let first = period_key(equity_timestamp[0], "daily");
        let last = period_key(equity_timestamp[equity_timestamp.len() - 1], "daily");
        let _ = write!(
            out,
            "<p class=\"caption\">{first} … {last} UTC · {} equity samples</p>",
            equity_curve.len()
        );
    }

    // --- metrics table ---
    out.push_str("<h2>Metrics</h2><table class=\"metrics\"><tbody>");
    for (label, value) in &metrics {
        let _ = write!(out, "<tr><th>{}</th><td>{}</td></tr>", esc(label), esc(value));
    }
    out.push_str("</tbody></table>");

    // --- equity curve ---
    out.push_str("<h2>Equity curve</h2>");
    let buy_hold = closed
        .map(|c| c.buy_hold_curve.as_slice())
        .filter(|c| !c.is_empty() && equity_timestamp.len() == equity_curve.len())
        .filter(|c| c.iter().all(|(_, v)| v.is_finite()));
    if chartable(equity_curve)
        && let Some(line) = buy_hold
    {
        out.push_str(&equity_with_buy_hold(equity_curve, equity_timestamp, line));
    } else if chartable(equity_curve) {
        out.push_str(&svg_chart(equity_curve, "equity", false, 0.0));
        let min = equity_curve.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = equity_curve.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        out.push_str(&range_caption("equity", min, max, ""));
    } else {
        let _ = write!(out, "<p class=\"caption\">{}</p>", chart_note(equity_curve));
    }

    // An INVALID run (its equity reached zero) ends here: its drawdowns, monthly returns and trades
    // analysis are percentages and ratios of an account that no longer existed.
    if sheet.invalid.is_some() {
        out.push_str("</main></body></html>\n");
        return out;
    }

    // --- underwater drawdown ---
    // Gated on the DERIVED series, not the source: `underwater`'s running-peak division is what
    // would introduce a non-finite value even from a finite curve (a non-positive peak is already
    // special-cased to 0.0, but the gate is cheap and keeps the invariant local to what is drawn).
    out.push_str("<h2>Underwater drawdown</h2>");
    let drawdown_percent: Vec<f64> = underwater(equity_curve).iter().map(|d| d * 100.0).collect();
    if chartable(&drawdown_percent) {
        out.push_str(&svg_chart(&drawdown_percent, "dd", true, 0.0));
        let worst = drawdown_percent.iter().cloned().fold(f64::INFINITY, f64::min);
        out.push_str(&range_caption("drawdown", worst, 0.0, "%"));
    } else {
        let _ = write!(out, "<p class=\"caption\">{}</p>", chart_note(&drawdown_percent));
    }

    // --- monthly returns (only when the data supports calendar bucketing) ---
    if let Some(table) = monthly_table(equity_curve, equity_timestamp) {
        out.push_str("<h2>Monthly returns</h2>");
        out.push_str(&table);
    }
    if let Some(c) = closed {
        out.push_str(&closed_trade_sections(c));
    }

    // --- runtime exposure (ONLY when provided) — appended last, so the None path above is
    // byte-identical to the pre-runtime-stats document. ---
    if let Some(rs) = runtime {
        out.push_str(&runtime_section(rs));
    }

    out.push_str("</main></body></html>\n");
    out
}

/// Every document's opening, up to `<main>`: the doctype, the two metas, the `title` (already escaped) and
/// the stylesheet.
fn open_document(out: &mut String, title: &str) {
    out.push_str("<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    let _ = write!(out, "<title>{title}</title>");
    out.push_str(STYLE);
    out.push_str("</head><body><main>");
}

/// Render a [`TradingResultsComparison`] as ONE self-contained HTML document: the two sides' headers, an
/// INVALID side's words, and one table holding both sides' metrics beside the `b − a` column. The cells are
/// [`TradingResultsComparison::rendered_rows`], the text table's own. `captions` are lines printed after the
/// sides' own, each its own caption (what a side left out or could not convert); none prints none.
pub fn render_comparison_html(comparison: &TradingResultsComparison, captions: &[&str]) -> String {
    let (a, b) = (esc(&side_label(&comparison.a)), esc(&side_label(&comparison.b)));
    let mut out = String::with_capacity(8 * 1024);
    open_document(&mut out, &format!("Comparison — {a} vs {b}"));
    let _ = write!(out, "<h1>Comparison <span class=\"name\">{a} vs {b}</span></h1>");
    let _ = write!(out, "<p class=\"caption\">a: {a}</p><p class=\"caption\">b: {b}</p>");
    for (side, results) in [("a", &comparison.a), ("b", &comparison.b)] {
        if let Some(why) = &results.invalid {
            let _ = write!(out, "<p class=\"caption\">{side} {INVALID_LABEL}: {}</p>", esc(why));
        }
    }
    for line in captions {
        let _ = write!(out, "<p class=\"caption\">{}</p>", esc(line));
    }
    out.push_str("<h2>Metrics</h2><table class=\"metrics\"><thead><tr><th></th>");
    out.push_str("<th>a</th><th>b</th><th>b − a</th></tr></thead><tbody>");
    for (id, cells) in comparison.rendered_rows() {
        let _ = write!(out, "<tr><th>{}</th>", esc(id));
        for cell in &cells {
            let _ = write!(out, "<td>{}</td>", esc(cell));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table></main></body></html>\n");
    out
}

/// The equity chart with buy and hold beside it: one scale for both, the line dashed and styled on
/// itself so the stylesheet every other document carries does not move. A point of the line sits
/// over the first equity sample at or after its time.
fn equity_with_buy_hold(equity: &[f64], ts: &[i64], line: &[(i64, f64)]) -> String {
    let all = equity.iter().copied().chain(line.iter().map(|(_, v)| *v));
    let min = all.clone().fold(f64::INFINITY, f64::min);
    let max = all.fold(f64::NEG_INFINITY, f64::max);
    let n = equity.len();
    let mut pts = String::new();
    for (k, &(t, v)) in line.iter().enumerate() {
        let i = ts.partition_point(|x| *x < t).min(n - 1);
        let _ = write!(
            pts,
            "{}{:.1},{:.1}",
            if k > 0 { " " } else { "" },
            x_at(i, n),
            y_at(v, min, max)
        );
    }
    let mut s = String::new();
    let _ = write!(
        s,
        "<svg viewBox=\"0 0 {SVG_W:.0} {SVG_H:.0}\" preserveAspectRatio=\"none\" role=\"img\" class=\"chart\">\
         <polyline class=\"equity\" points=\"{}\" />\
         <polyline points=\"{pts}\" style=\"fill:none;stroke:var(--muted);stroke-width:1.2;stroke-dasharray:4 3\" />\
         </svg>",
        polyline_points(equity, min, max)
    );
    s.push_str(&range_caption("equity", min, max, ""));
    s.push_str("<p class=\"caption\">dashed: buy and hold, the initial capital held from the first entry</p>");
    s
}

/// The most trades the list prints.
// shortcut: a run with more trades lists the first ones; page or download them if one ever needs all.
const TRADE_LIST_ROWS: usize = 2000;

/// The closed-trade sections: the trades analysis in all, long and short columns (the catalog's own
/// rows and renderings), then the list of trades.
fn closed_trade_sections(c: &TradeClosedMetrics) -> String {
    use crate::metric_catalog::{METRICS, MetricHome, MetricUnit};
    let mut s = String::new();
    s.push_str("<h2>Closed-trade accounting</h2><table class=\"metrics\"><thead><tr><th></th>");
    s.push_str("<th>all</th><th>long</th><th>short</th></tr></thead><tbody>");
    for m in METRICS.iter().filter(|m| m.home == MetricHome::ClosedTrades) {
        let cells: Vec<String> = [&c.all, &c.long, &c.short]
            .iter()
            .filter_map(|col| {
                crate::results::closed_column_value(col, m.id).map(|v| m.unit.render(v))
            })
            .collect();
        if cells.len() == 3 {
            let _ = write!(s, "<tr><th>{}</th>", esc(m.id.word()));
            for cell in cells {
                let _ = write!(s, "<td>{}</td>", esc(&cell));
            }
            s.push_str("</tr>");
        }
    }
    s.push_str("</tbody></table>");
    let _ = write!(s, "<h2>List of trades</h2>");
    if !c.list_kept() {
        let (n, key) = (c.trades_of.unwrap_or_default(), vike_trade_ledger::TRADE_LIST_KEY);
        let _ = write!(
            s,
            "<p class=\"caption\">the run kept no list of its {n} trades: {} keeps it</p>",
            esc(key)
        );
        return s;
    }
    if c.trades.len() > TRADE_LIST_ROWS {
        let _ =
            write!(s, "<p class=\"caption\">the first {TRADE_LIST_ROWS} of {}</p>", c.trades.len());
    }
    s.push_str(
        "<table class=\"monthly\"><thead><tr><th>#</th><th>signal</th><th>side</th><th>entry</th>",
    );
    s.push_str("<th>exit</th><th>entry price</th><th>exit price</th><th>qty</th><th>net</th><th>net %</th>");
    s.push_str(
        "<th>run-up</th><th>drawdown</th><th>cumulative</th><th>bars</th></tr></thead><tbody>",
    );
    let when = |ts: i64| {
        chrono::DateTime::from_timestamp_millis(ts)
            .map_or_else(|| ts.to_string(), |d| d.format("%Y-%m-%d %H:%M").to_string())
    };
    let money = |v: f64| MetricUnit::Money.render(v);
    for (k, t) in c.trades.iter().take(TRADE_LIST_ROWS).enumerate() {
        let class = if t.net < 0.0 { "neg" } else { "pos" };
        let _ = write!(
            s,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td class=\"{class}\">{}</td><td class=\"{class}\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            k + 1,
            esc(&t.tag),
            if t.side > 0 { "long" } else { "short" },
            when(t.entry_timestamp),
            when(t.exit_timestamp),
            t.entry_price,
            t.exit_price,
            t.qty,
            money(t.net),
            MetricUnit::Percent.render(t.net_percent),
            money(t.runup),
            money(t.drawdown),
            money(t.cum_net),
            t.bars,
        );
    }
    s.push_str("</tbody></table>");
    s
}

/// The "Runtime exposure" metrics sub-table (reuses the `.metrics` styling — no new CSS). Ratios
/// render with a `×` leverage suffix; notional/margin as bare currency amounts.
fn runtime_section(rs: &MarkToMarketRuntimeStatistics) -> String {
    let rows: [(&str, String); 5] = [
        ("turnover", format!("{:.4}×", rs.turnover)),
        ("traded notional", format!("{:.2}", rs.traded_notional)),
        ("peak gross exposure", format!("{:.4}×", rs.peak_gross_exposure)),
        ("peak net exposure", format!("{:.4}×", rs.peak_net_exposure)),
        ("peak margin used", format!("{:.2}", rs.peak_margin_used)),
    ];
    let mut s = String::new();
    s.push_str("<h2>Runtime exposure</h2><table class=\"metrics\"><tbody>");
    for (label, value) in &rows {
        let _ = write!(s, "<tr><th>{}</th><td>{}</td></tr>", esc(label), esc(value));
    }
    s.push_str("</tbody></table>");
    s
}

/// The embedded stylesheet: minimal, dark-friendly (`color-scheme` + `prefers-color-scheme`),
/// no external fonts/assets. NB: deliberately free of `<`/`>` characters (no child selectors),
/// so the document's tag structure stays trivially parseable/verifiable.
const STYLE: &str = "<style>\
:root{color-scheme:light dark;--bg:#ffffff;--fg:#191c22;--muted:#68707f;--line:#e2e5ea;\
--accent:#2f6fed;--pos:#1a7a4b;--neg:#b42318;--fill:#b4231826;}\
@media (prefers-color-scheme:dark){:root{--bg:#111318;--fg:#e5e8ef;--muted:#98a1b3;\
--line:#2b3040;--accent:#6ea0ff;--pos:#4cc38a;--neg:#ff8272;--fill:#ff827233;}}\
body{margin:0;background:var(--bg);color:var(--fg);\
font:14px/1.5 system-ui,-apple-system,sans-serif;}\
main{max-width:920px;margin:0 auto;padding:24px 16px 64px;}\
h1{font-size:1.4rem;margin:0 0 4px;}h1 .name{color:var(--muted);font-weight:normal;}\
h2{font-size:1.05rem;margin:28px 0 8px;}\
.caption{color:var(--muted);font-size:0.85rem;margin:4px 0 0;}\
table{border-collapse:collapse;width:100%;}\
th,td{padding:3px 10px;text-align:right;font-variant-numeric:tabular-nums;}\
tr{border-bottom:1px solid var(--line);}\
.metrics th{text-align:left;font-weight:normal;color:var(--muted);width:40%;}\
.monthly{font-size:0.85rem;}.monthly th{color:var(--muted);font-weight:normal;}\
.monthly .annual{font-weight:bold;}\
.pos{color:var(--pos);}.neg{color:var(--neg);}.empty{color:var(--muted);}\
.chart{display:block;width:100%;height:220px;margin-top:4px;\
border:1px solid var(--line);border-radius:6px;}\
.equity{fill:none;stroke:var(--accent);stroke-width:1.6;}\
.dd{fill:none;stroke:var(--neg);stroke-width:1.4;}\
.dd-fill{fill:var(--fill);stroke:none;}\
</style>";

#[path = "html_tests.rs"]
#[cfg(test)]
mod html_tests;
