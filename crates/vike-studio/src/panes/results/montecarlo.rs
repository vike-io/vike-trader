//! The Monte Carlo tab: the run's closed trades drawn again in a random order, a thousand times, to show how
//! much of the result was the order the trades happened to come in.
//!
//! **Worked out in this window** from the list of trades the server already returned
//! (`docs/decisions/0335-the-studio-has-one-structure-on-the-site-and-in-the-desktop.md`: an analysis of
//! finished data is the window's): no strategy runs, no server is asked, no unit is spent. [`shuffled`] is a
//! pure function of the trades, the starting equity and a seed, so the same three give the same picture
//! (the site's rule: its generator, its seed and its pick are these).
//!
//! Each path draws as many trades as the run closed, WITH replacement, from every trade's result after commissions,
//! and adds them to the starting equity one by one. The fan is the 5th, 50th and 95th percentile of the
//! paths at each of [`CHECKPOINTS`] points, over a few sample paths.
//!
//! **Shuffled on a worker.** A picture walks every trade [`PATHS`] times, which over hundreds of thousands
//! of trades is seconds: the tab asks a worker once a seed ([`StudioMonteCarloState`]), says so while it
//! works, and a frame only draws the answer.

use std::sync::mpsc::Receiver;

use egui_plot::{FilledArea, Line, Plot, PlotPoints};
use vike_analytics::metric_catalog::MetricUnit;
use vike_ui_theme::color::faded;
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card};
use vike_ui_theme::metrics::{alpha, space, stroke};
use vike_ui_theme::value::studio;

use super::percent;
use crate::panes::home::quiet;

/// How many shuffled paths one picture is made of.
pub(crate) const PATHS: usize = 1_000;

/// How many of the paths are drawn as lines of their own.
const SAMPLE_PATHS: usize = 40;

/// How many points of a path are kept and drawn.
const CHECKPOINTS: usize = 60;

/// Under this many trades the picture is a rough guess, and says so.
const ROUGH_UNDER: usize = 30;

/// What the tab says for a run with fewer than two closed trades.
pub(crate) const NOTHING_TO_SHUFFLE: &str =
    "This needs at least 2 closed trades: there is nothing to shuffle.";

/// What the tab says while a worker shuffles.
pub(crate) const SHUFFLING: &str = "Shuffling…";

/// How soon the tab looks again for a worker's answer.
const ANSWER_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// What the tab says under the picture.
pub(crate) const WORKED_OUT_HERE: &str = "Worked out in this window from the list of trades. It uses no units \
     and runs no strategy: the same trades are drawn again in a random order.";

/// One picture: [`PATHS`] shuffled paths, kept at their checkpoints.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StudioMonteCarlo {
    /// How many trades a path has taken at each checkpoint, from 0 to all of them.
    pub(crate) taken: Vec<f64>,
    /// The 5th, 50th and 95th percentile of the paths' equity at each checkpoint.
    pub(crate) low: Vec<f64>,
    pub(crate) middle: Vec<f64>,
    pub(crate) high: Vec<f64>,
    /// [`SAMPLE_PATHS`] of the paths, each at the checkpoints.
    pub(crate) samples: Vec<Vec<f64>>,
    /// The 5th and 95th percentile of the paths' final result (final equity minus the start).
    pub(crate) final_low: f64,
    pub(crate) final_high: f64,
    /// The 95th percentile of the paths' deepest fall below their own peak, a share of that peak.
    pub(crate) drawdown95: f64,
    /// Every path's lowest equity.
    lowest: Vec<f64>,
}

impl StudioMonteCarlo {
    /// The share of paths whose equity fell at some point more than `share` under `start`.
    pub(crate) fn large_loss_share(&self, start: f64, share: f64) -> f64 {
        let floor = start * (1.0 - share);
        let under = self.lowest.iter().filter(|&&lowest| lowest < floor).count();
        under as f64 / self.lowest.len().max(1) as f64
    }
}

/// The value `share` of the way through `sorted` (ascending, not empty).
fn percentile(sorted: &[f64], share: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * share).round() as usize]
}

/// The picture of `results` (each closed trade's result after commissions) from `start`, for `seed`; `None` under
/// two trades. Deterministic: a 32-bit linear congruential generator seeded from `seed`, as the site's.
pub(crate) fn shuffled(results: &[f64], start: f64, seed: u32) -> Option<StudioMonteCarlo> {
    let n = results.len();
    if n < 2 {
        return None;
    }
    // The trade counts the checkpoints stand at: 0, then evenly to n, each once.
    let mut marks: Vec<usize> = (0..=CHECKPOINTS).map(|i| i * n / CHECKPOINTS).collect();
    marks.dedup();
    let mut state = seed.wrapping_mul(2_654_435_761);
    let mut columns: Vec<Vec<f64>> = vec![Vec::with_capacity(PATHS); marks.len()];
    let mut samples = Vec::with_capacity(SAMPLE_PATHS);
    let (mut finals, mut falls, mut lowest) = (Vec::new(), Vec::new(), Vec::new());
    for path in 0..PATHS {
        let (mut equity, mut peak, mut fall, mut low) = (start, start, 0.0_f64, start);
        let mut kept = Vec::with_capacity(marks.len());
        let mut mark = 0;
        for taken in 0..=n {
            if taken > 0 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let pick = (f64::from(state) / 4_294_967_296.0 * n as f64) as usize;
                equity += results[pick.min(n - 1)];
                peak = peak.max(equity);
                low = low.min(equity);
                if peak > 0.0 {
                    fall = fall.max((peak - equity) / peak);
                }
            }
            if marks.get(mark) == Some(&taken) {
                columns[mark].push(equity);
                kept.push(equity);
                mark += 1;
            }
        }
        if path < SAMPLE_PATHS {
            samples.push(kept);
        }
        finals.push(equity - start);
        falls.push(fall);
        lowest.push(low);
    }
    for column in &mut columns {
        column.sort_by(f64::total_cmp);
    }
    finals.sort_by(f64::total_cmp);
    falls.sort_by(f64::total_cmp);
    let at = |share: f64| columns.iter().map(|column| percentile(column, share)).collect();
    Some(StudioMonteCarlo {
        taken: marks.iter().map(|&taken| taken as f64).collect(),
        low: at(0.05),
        middle: at(0.5),
        high: at(0.95),
        samples,
        final_low: percentile(&finals, 0.05),
        final_high: percentile(&finals, 0.95),
        drawdown95: percentile(&falls, 0.95),
        lowest,
    })
}

/// The deepest fall below the peak so far of the trades in the order they closed, a share of that peak.
pub(crate) fn real_drawdown(results: &[f64], start: f64) -> f64 {
    let (mut equity, mut peak, mut fall) = (start, start, 0.0_f64);
    for result in results {
        equity += result;
        peak = peak.max(equity);
        if peak > 0.0 {
            fall = fall.max((peak - equity) / peak);
        }
    }
    fall
}

/// What a worker answers for one seed: the picture and, beside it, the trades' [`real_drawdown`] (both walk
/// every trade); `None` under two trades.
type StudioMonteCarloAnswer = Option<(StudioMonteCarlo, f64)>;

/// The Monte Carlo tab's own state, of ONE run (its owner starts it again for another run, which drops a
/// worker's answer for the run before): which picture is on screen and the loss the third card asks about.
#[derive(Debug)]
pub(crate) struct StudioMonteCarloState {
    /// The seed of the picture on screen; "Shuffle again" takes the next.
    pub(crate) seed: u32,
    /// The last answer kept and its seed: the picture on screen once that seed is [`Self::seed`].
    made: Option<(u32, StudioMonteCarloAnswer)>,
    /// The seed a worker is shuffling for, and where its answer arrives.
    working: Option<(u32, Receiver<StudioMonteCarloAnswer>)>,
    /// The loss the third card counts, in percent of the starting equity.
    pub(crate) large_loss_percent: f64,
    /// How many times a worker was asked.
    #[cfg(test)]
    pub(crate) asked: usize,
}

impl Default for StudioMonteCarloState {
    fn default() -> Self {
        Self {
            seed: 1,
            made: None,
            working: None,
            large_loss_percent: 20.0,
            #[cfg(test)]
            asked: 0,
        }
    }
}

impl StudioMonteCarloState {
    /// Keep a worker's `answer` for `seed`, unless another seed is on screen by now: a stale answer is
    /// dropped.
    fn keep(&mut self, seed: u32, answer: StudioMonteCarloAnswer) {
        if seed == self.seed {
            self.made = Some((seed, answer));
        }
    }

    /// Take the worker's answer if it has come, and ask a worker for the picture of [`Self::seed`] once:
    /// when neither the kept answer nor the worker at work is that seed's.
    fn tick(&mut self, results: &[f64], start: f64) {
        if let Some((seed, rx)) = &self.working {
            // A worker that ended without an answer stays in the slot, so the tab keeps saying it is at
            // work and asks no second one for this seed every frame.
            if let Ok(answer) = rx.try_recv() {
                let seed = *seed;
                self.working = None;
                self.keep(seed, answer);
            }
        }
        let made = self.made.as_ref().is_some_and(|(seed, _)| *seed == self.seed);
        let working = self.working.as_ref().is_some_and(|(seed, _)| *seed == self.seed);
        if made || working {
            return;
        }
        if results.len() < 2 {
            self.made = Some((self.seed, None));
            return;
        }
        let (results, seed) = (results.to_vec(), self.seed);
        let shuffle = move || {
            shuffled(&results, start, seed).map(|picture| (picture, real_drawdown(&results, start)))
        };
        // The receiver of a worker still at an older seed is dropped here, and its answer with it.
        self.working = Some((seed, vike_studio_core::spawn_outcome(shuffle)));
        #[cfg(test)]
        {
            self.asked += 1;
        }
    }

    /// Wait for the worker at work and take its answer as [`Self::tick`] does.
    #[cfg(test)]
    pub(crate) fn wait(&mut self) {
        if let Some((seed, rx)) = self.working.take() {
            self.keep(seed, rx.recv().expect("the worker answers"));
        }
    }
}

/// The tab over `results` (each closed trade's result after commissions, in close order) from the starting equity
/// `start`; `truncated`: the run closed more trades than were read.
pub(crate) fn montecarlo_tab(
    ui: &mut egui::Ui,
    state: &mut StudioMonteCarloState,
    results: &[f64],
    start: f64,
    truncated: bool,
) {
    state.tick(results, start);
    let answer = match &state.made {
        Some((seed, answer)) if *seed == state.seed => answer,
        _ => {
            quiet(ui, SHUFFLING);
            ui.ctx().request_repaint_after(ANSWER_POLL);
            return;
        }
    };
    let Some((picture, real)) = answer else {
        quiet(ui, NOTHING_TO_SHUFFLE);
        return;
    };
    let tk = ThemeTokens::of(ui.ctx());
    let money = |v: f64| MetricUnit::Money.render(v);
    if results.len() < ROUGH_UNDER {
        let words = format!(
            "Only {} trades: with so few, read this as a rough guess, not as a forecast.",
            results.len()
        );
        ui.label(egui::RichText::new(words).color(ThemeStatus::Warning.color()));
    }
    if truncated {
        quiet(
            ui,
            &format!("The first {} trades of the run are shuffled; it closed more.", results.len()),
        );
    }
    card::card(ui, |ui| {
        quiet(
            ui,
            "The middle path, the band 5% to 95% of the paths stay in, and 40 of the 1,000 paths.",
        );
        let middle: PlotPoints =
            picture.taken.iter().zip(&picture.middle).map(|(&x, &y)| [x, y]).collect();
        let accent = ThemeStatus::Info.color();
        Plot::new("montecarlo-fan")
            .height(studio::WALKFORWARD_PLOT_HEIGHT * 1.5)
            .allow_zoom(false)
            .allow_drag(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .x_axis_label("Trades taken")
            .show(ui, |p| {
                for (i, sample) in picture.samples.iter().enumerate() {
                    let points: PlotPoints =
                        picture.taken.iter().zip(sample).map(|(&x, &y)| [x, y]).collect();
                    p.line(
                        Line::new(format!("path {}", i + 1), points)
                            .color(tk.theme.border)
                            .width(stroke::HAIRLINE),
                    );
                }
                p.add(
                    FilledArea::new(
                        "5% to 95% of paths",
                        &picture.taken,
                        &picture.low,
                        &picture.high,
                    )
                    .fill_color(faded(accent, alpha::WASH)),
                );
                p.line(Line::new("middle path", middle).color(accent).width(stroke::LINE));
            });
    });
    ui.add_space(space::SM);
    let chance = picture.large_loss_share(start, state.large_loss_percent / 100.0);
    ui.columns(3, |columns| {
        card::stat(
            &mut columns[0],
            &format!("{} to {}", money(picture.final_low), money(picture.final_high)),
            "Final result",
            "9 of 10 paths end between these two.",
        );
        card::stat(
            &mut columns[1],
            &percent(picture.drawdown95),
            "Worst drawdown",
            &format!(
                "In 1 of 20 cases the deepest fall is deeper than this. In the order the trades really \
                 came it was {}.",
                percent(*real)
            ),
        );
        card::stat(
            &mut columns[2],
            &percent(chance),
            "Chance of a large loss",
            &format!(
                "The share of paths that at some point stood more than {:.0}% under the start.",
                state.large_loss_percent
            ),
        );
    });
    ui.horizontal(|ui| {
        let label = ui.label("A large loss is, in percent of the start").id;
        ui.add(egui::DragValue::new(&mut state.large_loss_percent).range(1.0..=99.0).suffix("%"))
            .labelled_by(label);
        let again = ThemeButtonAction::secondary("Shuffle again");
        if ui.add(again).on_hover_text("Draw the trades in another random order").clicked() {
            state.seed = state.seed.wrapping_add(1);
        }
    });
    quiet(ui, WORKED_OUT_HERE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trades() -> Vec<f64> {
        (0..40).map(|i| if i % 3 == 0 { -120.0 } else { 90.0 + f64::from(i) }).collect()
    }

    /// The same trades, start and seed give the same picture, and another seed another one: the function
    /// reads nothing but its arguments.
    #[test]
    fn a_seed_gives_the_same_picture_every_time_and_another_seed_another() {
        let first = shuffled(&trades(), 10_000.0, 1).expect("forty trades");
        assert_eq!(Some(&first), shuffled(&trades(), 10_000.0, 1).as_ref());
        assert_ne!(Some(&first), shuffled(&trades(), 10_000.0, 2).as_ref());
    }

    /// The band holds the middle, every path starts at the start, and a sample is a path at every checkpoint.
    #[test]
    fn the_band_holds_the_middle_and_every_path_starts_at_the_start() {
        let picture = shuffled(&trades(), 10_000.0, 7).expect("forty trades");
        assert_eq!(picture.samples.len(), SAMPLE_PATHS);
        assert_eq!(picture.taken.first(), Some(&0.0));
        assert_eq!(picture.taken.last(), Some(&40.0));
        for (i, middle) in picture.middle.iter().enumerate() {
            assert!(picture.low[i] <= *middle && *middle <= picture.high[i], "checkpoint {i}");
        }
        assert_eq!((picture.low[0], picture.high[0]), (10_000.0, 10_000.0));
        assert!(picture.samples.iter().all(|sample| sample.len() == picture.taken.len()));
        assert!(picture.final_low <= picture.final_high);
        assert!((0.0..=1.0).contains(&picture.drawdown95));
    }

    /// A loss no path reaches has no chance, one every path passes has every chance; under two trades
    /// there is no picture.
    #[test]
    fn the_chance_of_a_large_loss_counts_paths_and_one_trade_is_no_picture() {
        let picture = shuffled(&[-100.0, -100.0, -100.0], 1_000.0, 1).expect("three trades");
        assert_eq!(picture.large_loss_share(1_000.0, 0.2), 1.0);
        assert_eq!(picture.large_loss_share(1_000.0, 0.9), 0.0);
        assert_eq!(shuffled(&[5.0], 1_000.0, 1), None);
        assert_eq!(real_drawdown(&[100.0, -220.0, 50.0], 1_000.0), 0.2);
    }
}
