//! The Indicators pane: browse the vike-indicators registry, configure a selection's params, and
//! preview the computed series over the currently loaded bars. Pure browse/compute helpers here
//! (`grouped_search`, `default_params`, `compute_indicator`) are unit-tested; `StudioIndicatorsPane::ui`
//! (SP2 discipline) is not — it's thin, calling only into the tested helpers below and
//! `vike_indicators`/`vike_model` types.
//!
//! # It says what a SCRIPT can call, as the BACKTEST SERVER says it
//!
//! The pane sits beside the Rhai editor, and a registry indicator the Rhai host does not bind
//! compiles in a script and raises on every bar. Which ones a strategy can call is the backtest
//! server's answer (the owner's ruling of 2026-11-25: the desktop links no strategy engine), its
//! strategy catalogue, read once per connection by the toolbar's server check ([`served_call`]). An
//! entry no spelling reaches THERE is listed but not selectable, with the server's reason, and an
//! entry whose BARE name the server refuses says the per-line spellings that do work (`bollinger`'s).
//! While there is no catalogue every entry is selectable, under one line saying why none is known.
use std::collections::HashMap;

use vike_backtesthub_client::proto::WireStrategyCatalog;
use vike_indicators::{Category, IndicatorMeta, coerce, registry};
use vike_marketdata::Bar;
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::input::{self, ThemeInputField};
use vike_ui_theme::components::segmented::{self, ThemeSegment};
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card, chip};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::{space, stroke};
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::studio;

use crate::panes::home::{heading, quiet, wrap_before_pill};
use crate::panes::library::card_columns;

/// Registry entries matching a case-insensitive substring of `name`/`pretty` (empty query
/// matches everything), grouped by [`Category`] in `Category::ALL`'s order, skipping empty
/// groups. The one list-building function the pane's search box + grouped list both read.
pub(crate) fn grouped_search(query: &str) -> Vec<(Category, Vec<&'static IndicatorMeta>)> {
    let q = query.trim().to_lowercase();
    let matches: Vec<&'static IndicatorMeta> = registry()
        .iter()
        .filter(|m| {
            q.is_empty()
                || m.name.to_lowercase().contains(&q)
                || m.pretty.to_lowercase().contains(&q)
        })
        .collect();
    Category::ALL
        .iter()
        .map(|&cat| {
            (cat, matches.iter().copied().filter(|m| m.category == cat).collect::<Vec<_>>())
        })
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

/// What the backtest server's `catalog` says a strategy can do with the registry indicator `name`: whether a
/// spelling of it is callable there, and what its row says on hover — why the server holds it back, or the
/// per-line spellings a strategy calls it by when its bare name is refused there.
pub(crate) fn served_call(catalog: &WireStrategyCatalog, name: &str) -> (bool, Option<String>) {
    if let Some((_, why)) = catalog.held_back.iter().find(|(held, _)| held == name) {
        return (false, Some(why.clone()));
    }
    let Some(row) = catalog.indicators.iter().find(|row| row["name"] == name) else {
        return (false, None);
    };
    if row["bare_call"] == true {
        return (true, None);
    }
    let calls: Vec<&str> = row["accessors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|accessor| accessor["call"].as_str())
        .collect();
    (true, Some(format!("{LINE_BY_LINE}: {}", calls.join(", "))))
}

/// [`served_call`] of every registry indicator, by name: read once when the server's catalogue lands
/// (`StudioState::poll`), so a frame looks each row up instead of walking the catalogue's rows for it.
pub(crate) fn served_calls(
    catalog: &WireStrategyCatalog,
) -> HashMap<&'static str, (bool, Option<String>)> {
    registry().iter().map(|meta| (meta.name, served_call(catalog, meta.name))).collect()
}

/// What a row whose bare name the server refuses says on hover, before its per-line spellings.
const LINE_BY_LINE: &str = "A strategy calls it line by line on the backtest server";

/// What a row no spelling reaches on the server says on hover when the server gave no reason.
const NOT_CALLABLE: &str = "A Rhai script cannot call this indicator on the backtest server.";

/// The line over the list while the server's catalogue is not to hand, before the why.
const CALLABLE_NEEDS_THE_SERVER: &str =
    "Which of these a strategy can call comes from the backtest server";

/// The sentence under the Indicators page's first line.
const INDICATORS_INTRO: &str = "The names, parameters and ranges are the registry's own. The small charts are \
     samples: each is drawn at the defaults over one made-up price series. Open an indicator to preview it \
     over your own data.";

/// What a card says in place of the call of an indicator no spelling reaches on the server.
pub(crate) const CARD_NOT_CALLABLE: &str = "A strategy cannot call it on this server";

/// The bare call of `meta` as a strategy writes it: its name and its parameters' names, `macd(fast, slow,
/// signal)`.
pub(crate) fn call_of(meta: &IndicatorMeta) -> String {
    let names: Vec<&str> = meta.params.iter().map(|param| param.name).collect();
    format!("{}({})", meta.name, names.join(", "))
}

/// What a card's call line says of `meta`, and whether a strategy can call it: its bare call, or the
/// per-line spellings where the server refuses the bare name, or [`CARD_NOT_CALLABLE`]. With no catalogue
/// (`calls` is the reason) every indicator shows its bare call, as the classic pane offers every row.
pub(crate) fn call_words(
    meta: &IndicatorMeta,
    calls: Result<&HashMap<&'static str, (bool, Option<String>)>, &str>,
) -> (String, bool) {
    let Ok(calls) = calls else { return (call_of(meta), true) };
    match calls.get(meta.name) {
        Some((true, None)) => (call_of(meta), true),
        Some((true, Some(why))) => {
            let spellings = why.strip_prefix(LINE_BY_LINE).and_then(|rest| rest.strip_prefix(": "));
            (spellings.unwrap_or(why).to_string(), true)
        }
        Some((false, _)) | None => (CARD_NOT_CALLABLE.to_string(), false),
    }
}

/// The call Insert writes for `meta` at the parameter values `params`: its name, or its first per-line
/// spelling where the server refuses the bare name, over the values coerced to the registry's ranges:
/// `sma(20)`. `None` where no spelling reaches it on the server.
pub(crate) fn insert_call(
    meta: &IndicatorMeta,
    params: &[f64],
    calls: Result<&HashMap<&'static str, (bool, Option<String>)>, &str>,
) -> Option<String> {
    let (words, callable) = call_words(meta, calls);
    if !callable {
        return None;
    }
    let per_line = matches!(calls.map(|calls| calls.get(meta.name)), Ok(Some((true, Some(_)))));
    let name = match per_line {
        true => words.split(", ").next().unwrap_or(meta.name),
        false => meta.name,
    };
    let values: Vec<String> =
        coerce(meta.params, params).iter().map(|value| value.to_string()).collect();
    Some(format!("{name}({})", values.join(", ")))
}

/// A card's parameter line: each parameter with its default and its range, `length 20 (1 to 500)`. Empty
/// for an indicator without parameters.
pub(crate) fn parameter_words(meta: &IndicatorMeta) -> String {
    let words: Vec<String> = meta
        .params
        .iter()
        .map(|p| format!("{} {} ({} to {})", p.name, p.default, p.min, p.max))
        .collect();
    words.join(", ")
}

/// The made-up price series every card's sample chart is computed over: 120 one-minute bars of two sines on
/// a slow rise, the same on every PC. No market's data, and said so on the page.
pub(crate) fn sample_bars() -> Vec<Bar> {
    let close = |i: i64| {
        let x = i as f64;
        100.0 + 8.0 * (x * 0.13).sin() + 3.0 * (x * 0.47).sin() + 0.06 * x
    };
    (0..120)
        .map(|i| {
            let (open, close) = (close(i - 1), close(i));
            Bar {
                timestamp: 60_000 * (i + 1),
                open,
                high: open.max(close) + 0.8,
                low: open.min(close) - 0.8,
                close,
                volume: 1000.0 + 400.0 * ((i as f64 * 0.31).sin() + 1.0),
                symbol: None,
            }
        })
        .collect()
}

/// Paint `series` (an indicator's output lines) as polylines on one shared scale, in a rect `height` tall
/// over the width left. Values that are not finite are left out; nothing is drawn when no line has a range.
fn sample_chart(ui: &mut egui::Ui, series: &[Vec<f64>], height: f32) {
    let size = egui::vec2(ui.available_width(), height);
    let (rect, _response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let finite = || series.iter().flatten().copied().filter(|v| v.is_finite());
    let min = finite().fold(f64::INFINITY, f64::min);
    let max = finite().fold(f64::NEG_INFINITY, f64::max);
    let range = max - min;
    if !range.is_finite() || range <= 0.0 {
        return;
    }
    for (line, values) in series.iter().enumerate() {
        let n = values.len().max(2);
        let points: Vec<egui::Pos2> = values
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_finite())
            .map(|(i, &v)| {
                let x = rect.left() + (i as f32 / (n - 1) as f32) * rect.width();
                let y = rect.bottom() - ((v - min) / range) as f32 * rect.height();
                egui::pos2(x, y)
            })
            .collect();
        // The first line in the info colour, the next in the warning one, and so on in turn.
        let colour = match line % 2 {
            0 => ThemeStatus::Info.color(),
            _ => ThemeStatus::Warning.color(),
        };
        ui.painter().add(egui::Shape::line(points, egui::Stroke::new(stroke::LINE, colour)));
    }
}

/// This indicator's default parameter values, in `make_with`'s slice order (empty for paramless
/// indicators like `vwap`/`obv`).
pub(crate) fn default_params(meta: &IndicatorMeta) -> Vec<f64> {
    meta.params.iter().map(|p| p.default).collect()
}

/// Coerce `raw_params` against `meta.params`, build a fresh instance, and batch-compute it over
/// `bars` — one output `Vec<f64>` per `meta.outputs` line. `bars` empty yields empty output
/// vecs (vector's own contract; no special-casing needed here). `coerce` is called explicitly
/// even though every registry `make_with` already coerces internally (registry.rs's own doc:
/// "external callers should call coerce(meta.params, raw) first too") — cheap and idempotent.
pub(crate) fn compute_indicator(
    meta: &IndicatorMeta,
    raw_params: &[f64],
    bars: &[Bar],
) -> Vec<Vec<f64>> {
    let params = coerce(meta.params, raw_params);
    let indicator = meta.build_with(&params);
    indicator.vector(bars)
}

/// Studio pane state: search text, the selected registry entry (by name — stable across
/// re-filtering the search box), its current param values, and the last computed preview (or a
/// human-readable error). Owns no store/picker access; `StudioState::compute_indicator_preview`
/// (`studio/`) is what loads bars and calls [`StudioIndicatorsPane::compute`].
#[derive(Default)]
pub struct StudioIndicatorsPane {
    pub search: String,
    pub(crate) selected_name: Option<&'static str>,
    pub(crate) params: Vec<f64>,
    pub(crate) preview: Option<Vec<Vec<f64>>>,
    pub(crate) error: Option<String>,
    /// The search [`Self::groups`] was made for; `None` before the pane is first drawn.
    groups_search: Option<String>,
    /// The list [`grouped_search`] made for it: made again only when the search moves.
    groups: Vec<(Category, Vec<&'static IndicatorMeta>)>,
    /// The Indicators PAGE's category choice; `None` shows every category.
    pub(crate) category: Option<Category>,
    /// Whether the page lists one line an indicator in place of its cards.
    pub(crate) compact: bool,
    /// Each indicator's outputs at its defaults over [`sample_bars`], computed the first time its card is
    /// drawn: a card's sample chart.
    samples: HashMap<&'static str, Vec<Vec<f64>>>,
    /// The height of one row of the page's grid as last drawn, with the layout it was measured under (the
    /// columns, and the cards' face): a row off the screen is skipped at this height instead of laid out.
    row_height: Option<((usize, StudioIndicatorFace), f32)>,
}

/// How a grid draws one indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StudioIndicatorFace {
    /// The Indicators page's card: the call, the parameters and the sample chart.
    Card,
    /// The page's one line: the name, the category and the call.
    Line,
    /// The strategy page's tab: the name.
    Name,
}

impl StudioIndicatorsPane {
    /// Select a registry entry by name, resetting its params to defaults and clearing any stale
    /// preview/error. No-op if `name` isn't in the registry.
    pub fn select(&mut self, name: &'static str) {
        let Some(meta) = vike_indicators::get(name) else { return };
        self.selected_name = Some(name);
        self.params = default_params(meta);
        self.preview = None;
        self.error = None;
    }

    /// Compute the selected indicator over `bars`, caching the result (or an error) for the
    /// preview. No-op if nothing is selected.
    pub(crate) fn compute(&mut self, bars: &[Bar]) {
        let Some(name) = self.selected_name else { return };
        let Some(meta) = vike_indicators::get(name) else { return };
        if bars.is_empty() {
            self.preview = None;
            self.error = Some("no bars loaded for the selected data slice".to_string());
            return;
        }
        self.preview = Some(compute_indicator(meta, &self.params, bars));
        self.error = None;
    }

    /// Render the browse list + param sliders + preview. Returns `true` the frame the user
    /// clicks "Compute" (the caller, `StudioState::ui`, then loads bars from the store and calls
    /// [`StudioIndicatorsPane::compute`] — this method never touches the store itself). `calls` is
    /// [`served_calls`] of the backtest server's strategy catalogue, or why there is none
    /// (`StudioState::strategy_catalog`).
    pub(crate) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        calls: Result<&HashMap<&'static str, (bool, Option<String>)>, &str>,
    ) -> bool {
        let tk = ThemeTokens::of(ui.ctx());
        crate::studio::pane_header(ui, icons::INDICATORS, "Indicators");
        ui.scope(|ui| {
            ui.spacing_mut().text_edit_width = ui.available_width();
            input::text(
                ui,
                &mut self.search,
                ThemeInputField { hint: "Search indicators…", ..ThemeInputField::default() },
            );
        });
        ui.add_space(space::XS);
        if let Err(why) = calls {
            let words = format!("{CALLABLE_NEEDS_THE_SERVER}: {why}");
            ui.add(egui::Label::new(egui::RichText::new(words).weak()).wrap());
        }
        if self.groups_search.as_deref() != Some(self.search.as_str()) {
            self.groups = grouped_search(&self.search);
            self.groups_search = Some(self.search.clone());
        }
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("indicator-list")
            .max_height(studio::INDICATOR_LIST_MAX_HEIGHT)
            .show(ui, |ui| {
                let groups = &self.groups;
                if groups.is_empty() {
                    ui.weak("No indicator matches that search.");
                }
                for (cat, metas) in groups {
                    // A group heading, in the kit rail's group-heading ink: the accent is a shape,
                    // never the colour of text (design system spec §2).
                    ui.label(egui::RichText::new(cat.label()).color(tk.theme.text_tertiary));
                    for meta in metas {
                        let selected = self.selected_name == Some(meta.name);
                        // A script cannot reach it by any spelling on the server: listed, not offered.
                        let (callable, why) = match calls {
                            Ok(calls) => {
                                calls.get(meta.name).map_or((false, None), |(callable, why)| {
                                    (*callable, why.as_deref())
                                })
                            }
                            Err(_) => (true, None),
                        };
                        let mut row = ui
                            .add_enabled(callable, egui::Button::selectable(selected, meta.pretty))
                            .on_disabled_hover_text(why.unwrap_or(NOT_CALLABLE));
                        if let Some(why) = why {
                            row = row.on_hover_text(why);
                        }
                        if row.clicked() && !selected {
                            picked = Some(meta.name);
                        }
                    }
                    ui.add_space(space::XS);
                }
            });
        if let Some(name) = picked {
            self.select(name);
        }
        ui.add_space(space::SM);
        ui.separator();
        ui.add_space(space::SM);
        self.detail_ui(ui)
    }

    /// **The Indicators PAGE of the pages shell**: the registry as cards (or one line each), narrowed by the
    /// search and a category, each card one click target that selects its indicator; the shell then draws
    /// [`Self::detail_ui`] in a side panel. `calls` as for [`Self::ui`].
    ///
    /// A card's small chart is a SAMPLE, computed in this window (decision 0335) at the indicator's defaults
    /// over [`sample_bars`], a made-up price series; the preview over the user's own data is the side panel's.
    pub(crate) fn page_ui(
        &mut self,
        ui: &mut egui::Ui,
        calls: Result<&HashMap<&'static str, (bool, Option<String>)>, &str>,
    ) {
        heading(ui, &format!("{} indicators your code can call by name", registry().len()));
        quiet(ui, INDICATORS_INTRO);
        if let Err(why) = calls {
            quiet(ui, &format!("{CALLABLE_NEEDS_THE_SERVER}: {why}"));
        }
        ui.add_space(space::SM);
        let shown = self.filter_ui(ui, true);
        let (columns, face) = match self.compact {
            true => (1, StudioIndicatorFace::Line),
            false => (card_columns(ui, studio::STAT_MIN_WIDTH * 1.5), StudioIndicatorFace::Card),
        };
        self.grid_ui(ui, &shown, columns, face, calls);
    }

    /// **The Indicators TAB of the strategy page**: the same search and category choice over the registry,
    /// listed by name in two columns in a short scroll of its own; a click selects, and the page draws
    /// [`Self::detail_ui`] under it.
    pub(crate) fn tab_ui(
        &mut self,
        ui: &mut egui::Ui,
        calls: Result<&HashMap<&'static str, (bool, Option<String>)>, &str>,
    ) {
        if let Err(why) = calls {
            quiet(ui, &format!("{CALLABLE_NEEDS_THE_SERVER}: {why}"));
        }
        let shown = self.filter_ui(ui, false);
        egui::ScrollArea::vertical()
            .id_salt("studio-indicators-tab-list")
            .max_height(studio::INDICATOR_LIST_MAX_HEIGHT)
            .show(ui, |ui| self.grid_ui(ui, &shown, 2, StudioIndicatorFace::Name, calls));
    }

    /// The search, the category pills and the count; `faces` adds the page's Cards or List choice beside
    /// the search. Answers the indicators they leave, in the registry's category order.
    fn filter_ui(&mut self, ui: &mut egui::Ui, faces: bool) -> Vec<&'static IndicatorMeta> {
        ui.horizontal_wrapped(|ui| {
            let name = ui.label(icons::SEARCH.before(ui.style(), "Search")).id;
            let field = ThemeInputField {
                hint: "Name, for example rsi or band",
                ..ThemeInputField::default()
            };
            input::text(ui, &mut self.search, field).labelled_by(name);
            if !faces {
                return;
            }
            segmented::segmented(
                ui,
                &mut self.compact,
                &[
                    ThemeSegment { value: false, label: "Cards", why: "A card each, with a chart" },
                    ThemeSegment { value: true, label: "List", why: "One line each" },
                ],
            );
        });
        ui.horizontal_wrapped(|ui| {
            // A pill that does not fit goes to the next row whole, never broken inside its own border.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let all = ThemeButtonAction::secondary("All").selected(self.category.is_none());
            if ui.add(all).clicked() {
                self.category = None;
            }
            for &category in Category::ALL {
                wrap_before_pill(ui, category.label());
                let on = self.category == Some(category);
                let pill = ThemeButtonAction::secondary(category.label()).selected(on);
                if ui.add(pill).clicked() {
                    self.category = (!on).then_some(category);
                }
            }
        });
        if self.groups_search.as_deref() != Some(self.search.as_str()) {
            self.groups = grouped_search(&self.search);
            self.groups_search = Some(self.search.clone());
        }
        let shown: Vec<&'static IndicatorMeta> = self
            .groups
            .iter()
            .filter(|(category, _)| self.category.is_none_or(|picked| picked == *category))
            .flat_map(|(_, metas)| metas.iter().copied())
            .collect();
        quiet(ui, &format!("{} of {} shown", shown.len(), registry().len()));
        ui.add_space(space::SM);
        if shown.is_empty() {
            ui.weak("No indicator matches that search.");
        }
        shown
    }

    /// `shown` as a grid of `columns` cards of one `face`; a click selects its indicator.
    fn grid_ui(
        &mut self,
        ui: &mut egui::Ui,
        shown: &[&'static IndicatorMeta],
        columns: usize,
        face: StudioIndicatorFace,
        calls: Result<&HashMap<&'static str, (bool, Option<String>)>, &str>,
    ) {
        let layout = (columns, face);
        let mut known = self.row_height.filter(|(of, _)| *of == layout).map(|(_, height)| height);
        let mut picked = None;
        for row in shown.chunks(columns) {
            let top = ui.cursor().top();
            if let Some(height) = known {
                // A row off the screen takes its room and draws nothing: the registry is long.
                let size = egui::vec2(ui.available_width(), height);
                if !ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, size)) {
                    ui.allocate_space(size);
                    continue;
                }
            }
            ui.columns(columns, |cells| {
                for (cell, &meta) in cells.iter_mut().zip(row) {
                    if self.card(cell, meta, face, calls) {
                        picked = Some(meta.name);
                    }
                }
            });
            known = Some(ui.cursor().top() - top - ui.spacing().item_spacing.y);
        }
        self.row_height = known.map(|height| (layout, height));
        if let Some(name) = picked {
            self.select(name);
        }
    }

    /// One indicator's card: its name and category, then (on a card, not a line) the call a strategy
    /// writes, its parameters with their ranges and its sample chart. Answers whether it was clicked.
    fn card(
        &mut self,
        ui: &mut egui::Ui,
        meta: &'static IndicatorMeta,
        face: StudioIndicatorFace,
        calls: Result<&HashMap<&'static str, (bool, Option<String>)>, &str>,
    ) -> bool {
        let tk = ThemeTokens::of(ui.ctx());
        if face == StudioIndicatorFace::Name {
            // The tab's column is narrow: the name alone, cut with an ellipsis, in the text colour when
            // it is the one selected.
            let on = self.selected_name == Some(meta.name);
            let ink = if on { tk.theme.text } else { tk.theme.text_secondary };
            return card::clickable(ui, &format!("Open the indicator {}", meta.pretty), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(meta.pretty).color(ink)).truncate());
            })
            .clicked();
        }
        let (call, callable) = call_words(meta, calls);
        let ink = if callable { ThemeStatus::Info.color() } else { ThemeStatus::Warning.color() };
        let call = egui::RichText::new(call).font(tk.mono(ThemeTextRole::Body)).color(ink);
        let compact = face == StudioIndicatorFace::Line;
        let sample = self
            .samples
            .entry(meta.name)
            .or_insert_with(|| compute_indicator(meta, &default_params(meta), &sample_bars()));
        card::clickable(ui, &format!("Open the indicator {}", meta.pretty), |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(meta.pretty).font(tk.font(ThemeTextRole::Strong)));
                chip::badge(ui, meta.category.label(), ThemeStatus::Muted);
                if compact {
                    ui.add(egui::Label::new(call.clone()).truncate());
                }
            });
            if compact {
                return;
            }
            ui.add(egui::Label::new(call).truncate());
            let params = match parameter_words(meta) {
                words if words.is_empty() => "No parameters".to_string(),
                words => words,
            };
            ui.add(
                egui::Label::new(egui::RichText::new(params).color(tk.theme.text_secondary))
                    .truncate(),
            );
            sample_chart(ui, sample, studio::SPARKLINE_SIZE.y * 2.0);
        })
        .clicked()
    }

    /// The selected indicator: its name, its parameter sliders, Compute and the preview over the picked
    /// data's bars. Returns `true` the frame Compute is clicked, as [`Self::ui`] does. The classic pane's
    /// lower half, and the whole of the Indicators page's side panel.
    pub(crate) fn detail_ui(&mut self, ui: &mut egui::Ui) -> bool {
        self.detail_with(ui, |_, _, _| {})
    }

    /// [`Self::detail_ui`] with `beside_compute` drawn after the Compute button, in its row, over the
    /// selected indicator and the sliders' values: the strategy page's Insert.
    pub(crate) fn detail_with(
        &mut self,
        ui: &mut egui::Ui,
        beside_compute: impl FnOnce(&mut egui::Ui, &'static IndicatorMeta, &[f64]),
    ) -> bool {
        let mut compute_clicked = false;
        let Some(name) = self.selected_name else {
            ui.weak("Pick an indicator above to configure and preview it.");
            return compute_clicked;
        };
        let Some(meta) = vike_indicators::get(name) else { return compute_clicked };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(meta.pretty).strong());
            ui.label(egui::RichText::new(format!("({})", meta.name)).weak());
        });
        // Fit slider + trailing param label inside the fixed tools panel: the default slider
        // width plus a long param name is exactly the kind of over-wide row the old layout let
        // push the icon rail off-screen.
        ui.spacing_mut().slider_width = (ui.available_width() - studio::INDICATOR_SLIDER_RESERVE)
            .max(studio::INDICATOR_SLIDER_MIN_WIDTH);
        for (i, spec) in meta.params.iter().enumerate() {
            if let Some(v) = self.params.get_mut(i) {
                ui.add(
                    egui::Slider::new(v, spec.min..=spec.max).step_by(spec.step).text(spec.name),
                );
            }
        }
        ui.add_space(space::SM);
        ui.horizontal(|ui| {
            if ui
                .add(ThemeButtonAction::primary("Compute"))
                .on_hover_text("Preview over the selected data slice's bars")
                .clicked()
            {
                compute_clicked = true;
            }
            beside_compute(ui, meta, &self.params);
        });
        if let Some(err) = &self.error {
            ui.colored_label(ThemeStatus::Error.color(), err);
        } else if let Some(preview) = &self.preview {
            use egui_plot::{Line, Plot, PlotPoints};
            Plot::new("indicator-preview").height(studio::INDICATOR_PREVIEW_HEIGHT).show(ui, |p| {
                for (i, series) in preview.iter().enumerate() {
                    let pts: PlotPoints = series
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| !v.is_nan())
                        .map(|(index, &v)| [index as f64, v])
                        .collect();
                    let out_name =
                        meta.outputs.get(i).map(|o| o.name).unwrap_or(meta.name).to_string();
                    p.line(Line::new(out_name, pts));
                }
            });
        } else {
            ui.weak("Press Compute to preview.");
        }
        compute_clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closes(vals: &[f64]) -> Vec<Bar> {
        vals.iter()
            .enumerate()
            .map(|(i, &c)| Bar {
                timestamp: 60_000 * (i as i64 + 1),
                open: c,
                high: c,
                low: c,
                close: c,
                volume: 0.0,
                symbol: None,
            })
            .collect()
    }

    #[test]
    fn compute_indicator_matches_a_hand_computed_sma() {
        let meta = vike_indicators::get("sma").expect("sma is in the registry");
        // closes 1..=20, explicit SMA length 5 -> at index 9 (bar #10, 1-based), the window is
        // closes[5..=9] = [6,7,8,9,10], mean = 8.0. (The registry default length is 20, which
        // would be all-NaN warm-up over only 20 bars up to index 9 — so we pass 5 explicitly.)
        let bars = closes(&(1..=20).map(|i| i as f64).collect::<Vec<_>>());
        let out = compute_indicator(meta, &[5.0], &bars);
        assert_eq!(out.len(), 1, "sma has exactly one output series");
        let sma = &out[0];
        assert_eq!(sma.len(), bars.len());
        let window: Vec<f64> = (6..=10).map(|v| v as f64).collect();
        let naive_mean = window.iter().sum::<f64>() / window.len() as f64;
        assert_eq!(sma[9], naive_mean, "sma[9] should equal the naive mean of closes[5..=9]");
        assert_eq!(naive_mean, 8.0);
    }

    #[test]
    fn compute_indicator_respects_overridden_params() {
        let meta = vike_indicators::get("sma").unwrap();
        let bars = closes(&(1..=10).map(|i| i as f64).collect::<Vec<_>>());
        // length 3 instead of the default 20 -> sma[2] = mean(closes[0..=2]) = 2.0
        let out = compute_indicator(meta, &[3.0], &bars);
        assert_eq!(out[0][2], 2.0);
    }

    #[test]
    fn compute_indicator_on_empty_bars_is_empty_not_panicking() {
        let meta = vike_indicators::get("sma").unwrap();
        let out = compute_indicator(meta, &default_params(meta), &[]);
        assert_eq!(out, vec![Vec::<f64>::new()]);
    }

    #[test]
    fn default_params_matches_registry_param_count_and_values() {
        let meta = vike_indicators::get("macd").unwrap();
        let defaults = default_params(meta);
        assert_eq!(defaults.len(), 3, "macd has fast/slow/signal");
        assert_eq!(defaults, vec![12.0, 26.0, 9.0]);
    }

    #[test]
    fn default_params_empty_for_paramless_indicator() {
        let meta = vike_indicators::get("vwap").unwrap();
        assert!(default_params(meta).is_empty());
    }

    #[test]
    fn grouped_search_empty_query_covers_the_whole_registry_exactly_once() {
        let groups = grouped_search("");
        let total: usize = groups.iter().map(|(_, v)| v.len()).sum();
        assert_eq!(total, registry().len(), "every registry entry appears in exactly one group");
        // no duplicates across groups
        let mut names: Vec<&str> =
            groups.iter().flat_map(|(_, v)| v.iter().map(|m| m.name)).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), registry().len());
    }

    #[test]
    fn grouped_search_filters_by_name_and_pretty_case_insensitively() {
        // "rsi" matches by name/pretty; the match set is identical regardless of query case.
        let lower: Vec<&str> =
            grouped_search("rsi").iter().flat_map(|(_, v)| v.iter().map(|m| m.name)).collect();
        let upper: Vec<&str> =
            grouped_search("RSI").iter().flat_map(|(_, v)| v.iter().map(|m| m.name)).collect();
        assert!(lower.contains(&"rsi"), "the rsi entry must match the query 'rsi'");
        assert_eq!(lower, upper, "search must be case-insensitive");
        // a query matching a `pretty` substring but not a `name` still hits (Connors RSI's
        // pretty is "Connors RSI" — proves pretty is searched, not just name).
        assert!(lower.contains(&"connors_rsi"));
    }

    #[test]
    fn grouped_search_no_match_returns_no_groups() {
        assert!(grouped_search("zzz_not_a_real_indicator_zzz").is_empty());
    }

    #[test]
    fn pane_select_resets_params_to_defaults_and_clears_preview() {
        let mut pane = StudioIndicatorsPane::default();
        pane.select("sma");
        assert_eq!(pane.selected_name, Some("sma"));
        assert_eq!(pane.params, default_params(vike_indicators::get("sma").unwrap()));
        assert!(pane.preview.is_none());
    }

    #[test]
    fn pane_compute_populates_preview_for_the_selected_indicator() {
        let mut pane = StudioIndicatorsPane::default();
        pane.select("sma");
        let bars = closes(&(1..=20).map(|i| i as f64).collect::<Vec<_>>());
        pane.compute(&bars);
        assert!(pane.error.is_none());
        let preview = pane.preview.as_ref().expect("compute should populate a preview");
        assert_eq!(preview.len(), 1);
        assert_eq!(preview[0].len(), bars.len());
    }

    #[test]
    fn pane_compute_with_no_bars_sets_an_error_not_a_panic() {
        let mut pane = StudioIndicatorsPane::default();
        pane.select("sma");
        pane.compute(&[]);
        assert!(pane.preview.is_none());
        assert!(pane.error.is_some());
    }

    /// What the server's catalogue says, row by row: a bare call is callable with nothing to add, a band
    /// indicator is callable by its per-line spellings, which its hover names, a held-back one is not, with the
    /// server's reason, and a name the server lists nowhere is not either.
    #[test]
    fn the_servers_catalogue_says_what_a_strategy_can_call() {
        let catalog = WireStrategyCatalog {
            indicators: vec![
                serde_json::json!({ "name": "sma", "bare_call": true, "accessors": [] }),
                serde_json::json!({ "name": "bollinger", "bare_call": false, "accessors": [
                    { "line": "upper", "call": "bollinger_upper" },
                    { "line": "lower", "call": "bollinger_lower" },
                ] }),
            ],
            held_back: vec![("zigzag".to_string(), "it repaints".to_string())],
            ..WireStrategyCatalog::default()
        };
        assert_eq!(served_call(&catalog, "sma"), (true, None));
        assert_eq!(
            served_call(&catalog, "bollinger"),
            (true, Some(format!("{LINE_BY_LINE}: bollinger_upper, bollinger_lower")))
        );
        assert_eq!(served_call(&catalog, "zigzag"), (false, Some("it repaints".to_string())));
        assert_eq!(served_call(&catalog, "ema"), (false, None));
        // Read once for the whole registry, each row is what the per-frame lookup answered.
        let calls = served_calls(&catalog);
        assert_eq!(calls.len(), registry().len());
        for meta in registry() {
            assert_eq!(calls[meta.name], served_call(&catalog, meta.name), "{}", meta.name);
        }
    }

    /// The grouped list is made once per search: the same search keeps it, another remakes it, and both are
    /// [`grouped_search`]'s answer.
    #[test]
    fn the_grouped_list_is_made_once_per_search() {
        let mut pane = StudioIndicatorsPane { search: "sma".to_string(), ..Default::default() };
        let context = egui::Context::default();
        let frame = |pane: &mut StudioIndicatorsPane| {
            let mut out = context.run_ui(egui::RawInput::default(), |ui| {
                pane.ui(ui, Err("no server"));
            });
            out.textures_delta.clear();
        };
        let names = |groups: &[(Category, Vec<&'static IndicatorMeta>)]| {
            let of = |metas: &Vec<&'static IndicatorMeta>| metas.iter().map(|m| m.name).collect();
            groups.iter().map(|(cat, metas)| (*cat, of(metas))).collect::<Vec<(_, Vec<_>)>>()
        };
        let held = |pane: &StudioIndicatorsPane| {
            let search = pane.groups_search.clone().expect("made");
            (search, names(&pane.groups), pane.groups.as_ptr())
        };
        frame(&mut pane);
        let (search, made, kept) = held(&pane);
        assert_eq!((search.as_str(), made), ("sma", names(&grouped_search("sma"))));
        frame(&mut pane);
        assert_eq!(held(&pane).2, kept, "the same search keeps the list it made");
        pane.search = "rsi".to_string();
        frame(&mut pane);
        let (search, made, _) = held(&pane);
        assert_eq!((search.as_str(), made), ("rsi", names(&grouped_search("rsi"))));
    }

    /// **Every card's sample chart can be computed**: each registry indicator, at its defaults over the
    /// made-up series, answers one line per output of the series' length, and the series itself is the same
    /// every time it is made.
    #[test]
    fn every_indicator_computes_a_sample_over_the_made_up_series() {
        let bars = sample_bars();
        assert_eq!(bars.len(), 120);
        assert!(bars.iter().all(|bar| bar.low <= bar.close && bar.close <= bar.high));
        let closes = |bars: &[Bar]| bars.iter().map(|bar| bar.close).collect::<Vec<f64>>();
        assert_eq!(closes(&bars), closes(&sample_bars()), "the same series on every call");
        for meta in registry() {
            let lines = compute_indicator(meta, &default_params(meta), &bars);
            assert_eq!(lines.len(), meta.outputs.len(), "{}", meta.name);
            assert!(lines.iter().all(|line| line.len() == bars.len()), "{}", meta.name);
        }
    }

    /// A card's call line: the bare call with its parameters' names where the server takes it (and with no
    /// catalogue at all), the per-line spellings where it refuses the bare name, and that a strategy cannot
    /// call it where no spelling reaches it.
    #[test]
    fn a_cards_call_line_is_what_a_strategy_writes() {
        let macd = vike_indicators::get("macd").unwrap();
        let bare = call_of(macd);
        for param in macd.params {
            assert!(bare.starts_with("macd(") && bare.contains(param.name), "{bare}");
        }
        assert_eq!(call_of(vike_indicators::get("vwap").unwrap()), "vwap()");
        assert_eq!(call_words(macd, Err("no server")), (bare.clone(), true));
        let lines = format!("{LINE_BY_LINE}: bollinger_upper, bollinger_lower");
        let calls = HashMap::from([
            ("macd", (true, None)),
            ("bollinger", (true, Some(lines))),
            ("zigzag", (false, Some("it repaints".to_string()))),
        ]);
        assert_eq!(call_words(macd, Ok(&calls)), (bare, true));
        let bollinger = vike_indicators::get("bollinger").unwrap();
        assert_eq!(
            call_words(bollinger, Ok(&calls)),
            ("bollinger_upper, bollinger_lower".to_string(), true)
        );
        let zigzag = vike_indicators::get("zigzag").unwrap();
        assert_eq!(call_words(zigzag, Ok(&calls)), (CARD_NOT_CALLABLE.to_string(), false));
        let sma = vike_indicators::get("sma").unwrap();
        assert!(!call_words(sma, Ok(&calls)).1, "a name the server lists nowhere is not callable");
        // Insert writes the call over the VALUES: the bare name, the first per-line spelling where the
        // bare name is refused, and nothing where no spelling reaches it.
        assert_eq!(insert_call(sma, &[20.0], Err("no server")).as_deref(), Some("sma(20)"));
        assert_eq!(insert_call(macd, &[12.0, 26.0, 9.0], Ok(&calls)).unwrap(), "macd(12, 26, 9)");
        let bands = insert_call(bollinger, &default_params(bollinger), Ok(&calls)).unwrap();
        assert!(bands.starts_with("bollinger_upper(") && !bands.contains("length"), "{bands}");
        assert_eq!(insert_call(zigzag, &default_params(zigzag), Ok(&calls)), None);
        assert_eq!(
            insert_call(vike_indicators::get("vwap").unwrap(), &[], Err("")).unwrap(),
            "vwap()"
        );
        assert!(parameter_words(vike_indicators::get("vwap").unwrap()).is_empty());
        assert!(parameter_words(macd).contains(" to "), "each parameter with its range");
    }

    #[test]
    fn pane_compute_without_a_selection_is_a_no_op() {
        let mut pane = StudioIndicatorsPane::default();
        let bars = closes(&[1.0, 2.0, 3.0]);
        pane.compute(&bars);
        assert!(pane.preview.is_none());
        assert!(pane.error.is_none());
    }
}
