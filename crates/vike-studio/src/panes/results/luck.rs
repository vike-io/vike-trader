//! The luck test's page: how the real history scored beside the shuffled ones, as a histogram of the
//! shuffled scores with the real one marked, over the sentence that says how often a shuffled history did as
//! well. Every number is the server's report's (`crate::backend::backtesthub::StudioLuck`); the bars are
//! counted here from the scores it lists.

use egui_plot::{Bar, BarChart, Plot, VLine};
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card};
use vike_ui_theme::metrics::{space, stroke};
use vike_ui_theme::value::studio;

use super::percent;
use crate::backend::backtesthub::StudioLuck;
use crate::panes::home::{heading, quiet};

/// How many bars the shuffled scores are cut into.
const SCORE_BINS: usize = 30;

/// A luck test's answer in a sentence.
pub(crate) fn luck_words(luck: &StudioLuck) -> String {
    format!(
        "Luck test over {} shuffled histories: {} did as well as the real one (p = {:.3}). A small share \
         means the result is unlikely to be luck.",
        luck.permutations,
        percent(luck.p_value),
        luck.p_value
    )
}

/// The shuffled scores' histogram: `(low edge, bar width, count a bar)` over the scores and the real one
/// together, so the real one's mark is inside the plot. `None` with no score, or when all are one number.
pub(crate) fn score_bins(luck: &StudioLuck) -> Option<(f64, f64, Vec<usize>)> {
    let real = Some(luck.real_score).filter(|score| score.is_finite());
    let all = || luck.scores.iter().copied().chain(real);
    let low = all().reduce(f64::min)?;
    let high = all().reduce(f64::max)?;
    let width = (high - low) / SCORE_BINS as f64;
    if luck.scores.is_empty() || !width.is_normal() {
        return None;
    }
    let mut counts = vec![0; SCORE_BINS];
    for score in &luck.scores {
        counts[(((score - low) / width) as usize).min(SCORE_BINS - 1)] += 1;
    }
    Some((low, width, counts))
}

/// The page's body for one luck test.
pub(crate) fn luck_ui(ui: &mut egui::Ui, luck: &StudioLuck) {
    let tk = ThemeTokens::of(ui.ctx());
    ui.columns(3, |columns| {
        card::stat(
            &mut columns[0],
            &percent(luck.p_value),
            "Shuffled histories that did as well",
            "A small share means the result is unlikely to be luck.",
        );
        let real = match luck.real_score.is_finite() {
            true => format!("{:.2}", luck.real_score),
            false => "–".to_string(),
        };
        card::stat(
            &mut columns[1],
            &real,
            "The real history's score",
            "The Sharpe, unless the test ranked by another metric.",
        );
        card::stat(
            &mut columns[2],
            &luck.permutations.to_string(),
            "Shuffled histories",
            "Each is the same bars in a random order.",
        );
    });
    ui.add_space(space::LG);
    card::card(ui, |ui| {
        heading(ui, "Where the real result stands");
        quiet(ui, &luck_words(luck));
        let Some((low, width, counts)) = score_bins(luck) else {
            quiet(ui, "The report lists no shuffled scores to draw.");
            return;
        };
        let bars: Vec<Bar> = counts
            .iter()
            .enumerate()
            .map(|(i, &n)| Bar::new(low + (i as f64 + 0.5) * width, n as f64).width(width * 0.9))
            .collect();
        Plot::new("luck-scores")
            .height(studio::WALKFORWARD_PLOT_HEIGHT * 1.5)
            .allow_zoom(false)
            .allow_drag(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .x_axis_label("Score")
            .show(ui, |p| {
                p.bar_chart(
                    BarChart::new("shuffled histories", bars).color(tk.theme.text_tertiary),
                );
                if luck.real_score.is_finite() {
                    let real = VLine::new("the real history", luck.real_score)
                        .color(ThemeStatus::Info.color())
                        .width(stroke::LINE);
                    p.vline(real);
                }
            });
        quiet(
            ui,
            "Grey bars: how many shuffled histories reached each score. The line: the real history.",
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_luck_test_is_said_as_a_share_and_its_p_value() {
        let words =
            luck_words(&StudioLuck { p_value: 0.04, permutations: 200, ..StudioLuck::default() });
        assert!(words.contains("200 shuffled histories"), "{words}");
        assert!(words.contains("4.00%") && words.contains("p = 0.040"), "{words}");
    }

    /// Every shuffled score is in a bar, and the real one widens the range so its mark is inside.
    #[test]
    fn every_shuffled_score_is_counted_and_the_real_one_is_inside_the_range() {
        let luck = StudioLuck {
            p_value: 0.0,
            permutations: 4,
            real_score: 3.0,
            scores: vec![-1.0, 0.0, 0.5, 1.0],
        };
        let (low, width, counts) = score_bins(&luck).expect("four scores");
        assert_eq!(counts.iter().sum::<usize>(), 4);
        assert_eq!(low, -1.0);
        assert!((low + width * SCORE_BINS as f64 - 3.0).abs() < 1e-9);
        assert_eq!(score_bins(&StudioLuck::default()), None);
    }
}
