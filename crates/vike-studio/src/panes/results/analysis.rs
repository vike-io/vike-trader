//! The Analysis tab: the closed trades by the month they closed, how many trades ended at each result, the
//! worst drawdowns of the equity curve, and the server's own histogram of per-bar returns.
//!
//! **Worked out in this window** from what the server already returned
//! (`docs/decisions/0335-the-studio-has-one-structure-on-the-site-and-in-the-desktop.md`): the months and
//! the trade histogram from the list of trades ([`monthly`], [`trade_bins`]), the drawdowns from the
//! summary's thinned curve ([`worst_drawdowns`], which keeps the true deepest fall: `super::equity`'s module
//! doc). No strategy runs and no server is asked.
//!
//! **A frame walks no list of trades.** A run may close hundreds of thousands, so everything the tabs read
//! from them is worked out once, when they land ([`StudioTradeAnalysis`]), and a frame draws that.

use egui_plot::{Bar, BarChart, Plot};
use vike_analytics::metric_catalog::MetricUnit;
use vike_backtesthub_client::summary::RunSummaryWire;
use vike_model::time::epoch_ms_to_utc_date;
use vike_ui_theme::components::{ThemeTokens, card};
use vike_ui_theme::metrics::space;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::studio;

use super::{duration_words, percent, utc_minute};
use crate::backend::backtesthub::saved_run::StudioTradeResults;
use crate::panes::home::{heading, money_ink, quiet};

/// How many drawdowns the table lists, deepest first.
const WORST_SHOWN: usize = 5;

/// How many bars the trade histogram is cut into at most.
const TRADE_BINS: usize = 24;

const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The closed trades' results summed by the UTC month they closed, a row a year, oldest first: `closed` is
/// each trade's `(close time in epoch ms, result after fees)`. A trade with no close time (`0`) is in no
/// month.
pub(crate) fn monthly(closed: &[(i64, f64)]) -> Vec<(i32, [Option<f64>; 12])> {
    let mut years: std::collections::BTreeMap<i32, [Option<f64>; 12]> = Default::default();
    for &(at, result) in closed.iter().filter(|(at, _)| *at != 0) {
        let date = epoch_ms_to_utc_date(at);
        let mut parts = date.split('-');
        let (Some(Ok(year)), Some(Ok(month))) =
            (parts.next().map(str::parse::<i32>), parts.next().map(str::parse::<usize>))
        else {
            continue;
        };
        let Some(month) = month.checked_sub(1).filter(|month| *month < MONTHS.len()) else {
            continue;
        };
        let cell = &mut years.entry(year).or_default()[month];
        *cell = Some(cell.unwrap_or(0.0) + result);
    }
    years.into_iter().collect()
}

/// The trade histogram of `results`: `(low edge, bar width, count a bar)`, with zero on an edge so no bar
/// mixes losses and gains. `None` with no trade, or when every trade ended at the same result.
pub(crate) fn trade_bins(results: &[f64]) -> Option<(f64, f64, Vec<usize>)> {
    let low = results.iter().copied().reduce(f64::min)?;
    let high = results.iter().copied().reduce(f64::max)?;
    let width = (high - low) / TRADE_BINS as f64;
    if !width.is_normal() {
        return None;
    }
    let first = (low / width).floor();
    let bars = ((high / width).floor() - first) as usize + 1;
    let mut counts = vec![0; bars];
    for result in results {
        let bar = ((result / width).floor() - first) as usize;
        counts[bar.min(bars - 1)] += 1;
    }
    Some((first * width, width, counts))
}

/// What the Analysis and Monte Carlo tabs read from a run's closed trades, worked out ONCE when the trades
/// land ([`From`]): the tabs are handed this and never the list, so no frame can walk it again.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct StudioTradeAnalysis {
    /// Each closed trade's result after commissions, in close order: what the Monte Carlo tab shuffles.
    pub(crate) results: Vec<f64>,
    /// The run closed more trades than were read: these are its first.
    pub(crate) truncated: bool,
    /// [`monthly`] of the trades, and how many of its months with trades lost money, of how many.
    years: Vec<(i32, [Option<f64>; 12])>,
    months_lost: usize,
    months: usize,
    /// [`trade_bins`] of the results, how many trades lost and gained, and the lowest and highest result.
    bins: Option<(f64, f64, Vec<usize>)>,
    lost: usize,
    gained: usize,
    low: f64,
    high: f64,
}

impl From<StudioTradeResults> for StudioTradeAnalysis {
    fn from(read: StudioTradeResults) -> Self {
        let years = monthly(&read.closed);
        let with_trades = years.iter().flat_map(|(_, months)| months.iter().flatten());
        let (months_lost, months) =
            with_trades.fold((0, 0), |(lost, all), &v| (lost + usize::from(v < 0.0), all + 1));
        let results: Vec<f64> = read.closed.iter().map(|&(_, result)| result).collect();
        Self {
            truncated: read.truncated,
            years,
            months_lost,
            months,
            bins: trade_bins(&results),
            lost: results.iter().filter(|&&r| r < 0.0).count(),
            gained: results.iter().filter(|&&r| r > 0.0).count(),
            low: results.iter().copied().reduce(f64::min).unwrap_or_default(),
            high: results.iter().copied().reduce(f64::max).unwrap_or_default(),
            results,
        }
    }
}

/// One fall of the equity below a peak, on the summary's thinned curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StudioDrawdown {
    /// The fall at its deepest, in money and as a share of the peak.
    pub(crate) depth: f64,
    pub(crate) share: f64,
    /// The curve points (indices into the thinned curve) of the peak, the lowest point, and the first
    /// point back at the peak; `None`: not by the end.
    pub(crate) peak: usize,
    pub(crate) lowest: usize,
    pub(crate) back: Option<usize>,
}

/// The `n` deepest falls of `curve` (the summary's `(step, equity)` points) below a peak, deepest first by
/// share of the peak.
pub(crate) fn worst_drawdowns(curve: &[(usize, f64)], n: usize) -> Vec<StudioDrawdown> {
    let mut falls: Vec<StudioDrawdown> = Vec::new();
    let mut open: Option<StudioDrawdown> = None;
    let mut peak = 0;
    for (i, &(_, equity)) in curve.iter().enumerate() {
        let top = curve[peak].1;
        if equity >= top {
            if let Some(mut fall) = open.take() {
                fall.back = Some(i);
                falls.push(fall);
            }
            peak = i;
            continue;
        }
        let depth = top - equity;
        let share = if top > 0.0 { (depth / top).min(1.0) } else { 0.0 };
        if open.is_none_or(|fall| depth > fall.depth) {
            open = Some(StudioDrawdown { depth, share, peak, lowest: i, back: None });
        }
    }
    falls.extend(open);
    falls.sort_by(|a, b| b.share.total_cmp(&a.share));
    falls.truncate(n);
    falls
}

/// What the two cards worked out from the trades say when the list was cut at `read` trades: their sums
/// and counts are of a part of the run.
pub(crate) fn cut_words(read: usize) -> String {
    format!("The first {read} trades of the run; it closed more.")
}

/// The tab. `closed` is what the closed trades came to once they were read, or why they were not; `None`
/// while they are on their way.
pub(crate) fn analysis_tab(
    ui: &mut egui::Ui,
    key: vike_errors::HubKey,
    summary: &RunSummaryWire,
    closed: Option<Result<&StudioTradeAnalysis, &str>>,
) {
    let cut = |ui: &mut egui::Ui, closed: &StudioTradeAnalysis| {
        if closed.truncated {
            quiet(ui, &cut_words(closed.results.len()));
        }
    };
    card::card(ui, |ui| {
        heading(ui, "Closed trades by month");
        match closed {
            None => quiet(ui, "Reading the trades…"),
            Some(Err(why)) => quiet(ui, &format!("The trades were not read: {why}")),
            Some(Ok(closed)) => {
                cut(ui, closed);
                months_ui(ui, closed);
            }
        }
    });
    ui.add_space(space::LG);
    card::card(ui, |ui| {
        heading(ui, "Distribution of trades");
        quiet(
            ui,
            "How many trades ended at each result, after commission. Losses stand left of zero, gains right.",
        );
        if let Some(Ok(closed)) = closed {
            cut(ui, closed);
            trade_histogram_ui(ui, closed);
        }
    });
    ui.add_space(space::LG);
    card::card(ui, |ui| drawdowns_ui(ui, summary));
    ui.add_space(space::LG);
    card::card(ui, |ui| {
        heading(ui, "Distribution of returns per bar");
        quiet(ui, "The server's histogram of the equity's change from one bar to the next.");
        let size = egui::vec2(ui.available_width(), studio::WALKFORWARD_PLOT_HEIGHT);
        ui.allocate_ui(size, |ui| super::distribution_tab(ui, key, summary));
    });
}

/// The months' table: a row a year, a column a month, the year's sum last.
fn months_ui(ui: &mut egui::Ui, closed: &StudioTradeAnalysis) {
    let tk = ThemeTokens::of(ui.ctx());
    let years = &closed.years;
    if years.is_empty() {
        quiet(ui, "No closed trade carries a close time, so there is no month to put it in.");
        return;
    }
    let money = |ui: &mut egui::Ui, value: Option<f64>| match value {
        Some(v) => {
            let text = egui::RichText::new(MetricUnit::Money.render(v))
                .font(tk.mono(ThemeTextRole::Body))
                .color(money_ink(&tk, v));
            ui.label(text);
        }
        None => {
            ui.label(egui::RichText::new("–").weak());
        }
    };
    egui::ScrollArea::horizontal().id_salt("analysis-months-scroll").show(ui, |ui| {
        egui::Grid::new("analysis-months").striped(true).show(ui, |ui| {
            for title in std::iter::once("Year").chain(MONTHS).chain(["Year total"]) {
                ui.label(
                    egui::RichText::new(title)
                        .font(tk.font(ThemeTextRole::Caption))
                        .color(tk.theme.text_tertiary),
                );
            }
            ui.end_row();
            for (year, months) in years {
                ui.label(egui::RichText::new(year.to_string()).font(tk.mono(ThemeTextRole::Body)));
                for month in months {
                    money(ui, *month);
                }
                money(ui, Some(months.iter().flatten().sum()));
                ui.end_row();
            }
        });
    });
    let (lost, all) = (closed.months_lost, closed.months);
    let months = if all == 1 { "month" } else { "months" };
    quiet(
        ui,
        &format!(
            "Closed trades after commission, by the month they closed (UTC). {lost} of {all} {months} \
             with trades lost money."
        ),
    );
}

/// The trade histogram: losses in the market set's down colour, gains in its up colour.
fn trade_histogram_ui(ui: &mut egui::Ui, closed: &StudioTradeAnalysis) {
    let tk = ThemeTokens::of(ui.ctx());
    let Some((low, width, counts)) = &closed.bins else {
        quiet(ui, "Too few different results to draw.");
        return;
    };
    let (low, width) = (*low, *width);
    let bar =
        |i: usize| Bar::new(low + (i as f64 + 0.5) * width, counts[i] as f64).width(width * 0.9);
    let side = |gain: bool| -> Vec<Bar> {
        (0..counts.len())
            .filter(|&i| (low + (i as f64 + 0.5) * width > 0.0) == gain)
            .map(bar)
            .collect()
    };
    Plot::new("analysis-trades")
        .height(studio::WALKFORWARD_PLOT_HEIGHT)
        .allow_zoom(false)
        .allow_drag(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .show(ui, |p| {
            p.bar_chart(BarChart::new("losses", side(false)).color(tk.market.down_text));
            p.bar_chart(BarChart::new("gains", side(true)).color(tk.market.up_text));
        });
    let (lost, gained) = (closed.lost, closed.gained);
    let trades = if lost == 1 { "trade" } else { "trades" };
    let money = |v: f64| MetricUnit::Money.render(v);
    quiet(
        ui,
        &format!(
            "{lost} {trades} lost and {gained} gained, from {} to {}.",
            money(closed.low),
            money(closed.high)
        ),
    );
}

/// The worst drawdowns' table, read from the summary's curve.
fn drawdowns_ui(ui: &mut egui::Ui, summary: &RunSummaryWire) {
    let tk = ThemeTokens::of(ui.ctx());
    heading(ui, "Worst drawdowns");
    let falls = worst_drawdowns(&summary.curve, WORST_SHOWN);
    if falls.is_empty() {
        quiet(ui, "The equity never stood under an earlier peak.");
        return;
    }
    let dated = summary.curve_timestamp.len() == summary.curve.len();
    let when = |point: usize| match dated {
        true => utc_minute(summary.curve_timestamp[point]),
        false => format!("step {}", summary.curve[point].0),
    };
    let down = tk.market.down_text;
    egui::ScrollArea::horizontal().id_salt("analysis-falls-scroll").show(ui, |ui| {
        egui::Grid::new("analysis-falls").striped(true).show(ui, |ui| {
            for title in
                ["#", "Depth", "Of the peak", "Peak", "Lowest", "Back at the peak", "Length"]
            {
                ui.label(
                    egui::RichText::new(title)
                        .font(tk.font(ThemeTextRole::Caption))
                        .color(tk.theme.text_tertiary),
                );
            }
            ui.end_row();
            for (i, fall) in falls.iter().enumerate() {
                let mono =
                    |text: String| egui::RichText::new(text).font(tk.mono(ThemeTextRole::Body));
                ui.label(mono((i + 1).to_string()));
                ui.label(mono(MetricUnit::Money.render(-fall.depth)).color(down));
                ui.label(mono(percent(-fall.share)).color(down));
                ui.label(mono(when(fall.peak)));
                ui.label(mono(when(fall.lowest)));
                match fall.back {
                    Some(back) => ui.label(mono(when(back))),
                    None => ui.label("Not by the end"),
                };
                let last = fall.back.unwrap_or(summary.curve.len() - 1);
                let length = match dated {
                    true => duration_words(
                        summary.curve_timestamp[last] - summary.curve_timestamp[fall.peak],
                    ),
                    false => {
                        format!("{} steps", summary.curve[last].0 - summary.curve[fall.peak].0)
                    }
                };
                ui.label(mono(length));
                ui.end_row();
            }
        });
    });
    quiet(ui, "Read from the equity curve, so open positions count too. Times are UTC.");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-01-15 and 2026-03-01, UTC.
    const JANUARY: i64 = 1_768_435_200_000;
    const MARCH: i64 = 1_772_323_200_000;

    /// A trade lands in the month it closed, months sum, and a trade with no close time is in none.
    #[test]
    fn trades_sum_by_the_month_they_closed() {
        let years = monthly(&[(JANUARY, 10.0), (JANUARY, -4.0), (MARCH, 7.0), (0, 99.0)]);
        assert_eq!(years.len(), 1);
        let (year, months) = years[0];
        assert_eq!(year, 2026);
        assert_eq!((months[0], months[1], months[2]), (Some(6.0), None, Some(7.0)));
    }

    /// Zero is an edge: no bar holds a loss and a gain; every trade is in a bar.
    #[test]
    fn no_bar_of_the_trade_histogram_mixes_losses_and_gains() {
        let results = [-30.0, -12.0, -1.0, 2.0, 18.0, 45.0];
        let (low, width, counts) = trade_bins(&results).expect("six different results");
        assert_eq!(counts.iter().sum::<usize>(), results.len());
        let edge = -low / width;
        assert!((edge - edge.round()).abs() < 1e-9, "zero stands at bar edge {edge}");
        assert_eq!(trade_bins(&[5.0, 5.0]), None);
        assert_eq!(trade_bins(&[]), None);
    }

    /// The deepest fall comes first; one the curve climbed out of names where; the last one may never.
    #[test]
    fn drawdowns_are_ranked_by_depth_and_say_whether_the_curve_came_back() {
        let curve: Vec<(usize, f64)> =
            [100.0, 90.0, 95.0, 100.0, 120.0, 60.0, 80.0].into_iter().enumerate().collect();
        let falls = worst_drawdowns(&curve, 5);
        assert_eq!(falls.len(), 2);
        assert_eq!((falls[0].peak, falls[0].lowest, falls[0].back), (4, 5, None));
        assert_eq!((falls[0].depth, falls[0].share), (60.0, 0.5));
        assert_eq!((falls[1].peak, falls[1].lowest, falls[1].back), (0, 1, Some(3)));
        assert_eq!(worst_drawdowns(&curve, 1).len(), 1);
        assert!(worst_drawdowns(&[(0, 1.0), (1, 2.0)], 5).is_empty());
    }
}
