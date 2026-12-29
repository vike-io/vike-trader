use super::*;
use ParamValue::{Float, Int};

/// A range reads as its values: whole numbers stay whole, `high` is in when a step lands on it, a
/// fractional step is rounded to its own decimals, and a range that names nothing is `Some` of nothing
/// (so the row reads as no value) while a list is no range at all.
#[test]
fn a_range_reads_as_its_values() {
    let ints = |v: &[i64]| v.iter().map(|&i| Int(i)).collect::<Vec<_>>();
    assert_eq!(range_values("5..30 step 5"), Some(ints(&[5, 10, 15, 20, 25, 30])));
    assert_eq!(range_values(" 1..3 "), Some(ints(&[1, 2, 3])), "no step: steps by 1");
    assert_eq!(
        range_values("5..28 step 5"),
        Some(ints(&[5, 10, 15, 20, 25])),
        "28 is not landed on"
    );
    assert_eq!(range_values("-2..2 STEP 2"), Some(ints(&[-2, 0, 2])));
    assert_eq!(range_values("0.1..0.3 step 0.1"), Some(vec![Float(0.1), Float(0.2), Float(0.3)]));
    assert_eq!(range_values("0.1..0.7 step 0.1").map(|v| v.len()), Some(7));
    assert_eq!(range_values("1..2 step 0.5"), Some(vec![Float(1.0), Float(1.5), Float(2.0)]));
    // Past 22 decimals no power of ten is exact (`vike_math::powers::power_of_ten`): left as written.
    let tiny = format!("0.{}1", "0".repeat(22));
    assert_eq!(range_values(&format!("{tiny}..{tiny}")), Some(vec![Float(1e-23)]));
    for nothing in ["5..1", "1..10 step 0", "1..10 step -1", "a..b", "1..", "0..1e9 step 1"] {
        assert_eq!(range_values(nothing), Some(Vec::new()), "{nothing}");
    }
    assert_eq!(range_values("5, 10, 20"), None, "a list is not a range");
    assert_eq!(
        axis_values("5, 10, 20", None),
        ints(&[5, 10, 20]),
        "a list reads as parse_axis reads it"
    );
    assert_eq!(
        axis_values("1..3", Some(&Float(1.0))),
        vec![Float(1.0), Float(2.0), Float(3.0)],
        "a range is typed by the base knob as a list is"
    );
}

/// The scan's size: the product of the scanned rows' value counts, in words.
#[test]
fn the_scan_size_is_the_product_of_the_rows_in_words() {
    assert_eq!(scan_size_line(&[6, 5]), "6 × 5 = 30 runs");
    assert_eq!(scan_size_line(&[6, 5, 2]), "6 × 5 × 2 = 60 runs");
    assert_eq!(scan_size_line(&[6]), "6 runs");
    assert_eq!(scan_size_line(&[1]), "1 run");
    assert_eq!(scan_size_line(&[]), "");
    assert_eq!(scan_total(&[usize::MAX, 2]), usize::MAX, "saturates, never wraps");
}

/// The shipped default script's numbers are `const`s, which a scan cannot vary; turned into `param()`s of the
/// same names and numbers, whole numbers stay whole. That the server then reads them with the same defaults is
/// `crates/vike-studio/src/studio/tests/tabs_and_qa.rs`'s `make_them_parameters_turns_the_defaults_constants_into_rows`.
#[test]
fn constants_become_params_a_scan_can_vary() {
    let src = crate::panes::editor::StudioEditorPane::default().source().to_string();
    assert_eq!(fixed_constants(&src), ["FAST", "SLOW", "EQUITY_PERCENT"]);
    let rewritten = constants_as_params(&src);
    assert!(rewritten.contains("const FAST = param(\"FAST\", 5).to_int();"), "{rewritten}");
    let percent = "const EQUITY_PERCENT = param(\"EQUITY_PERCENT\", 50.0);";
    assert!(rewritten.contains(percent), "{rewritten}");
    assert!(fixed_constants(&rewritten).is_empty());
    let found = [("FAST".to_string(), 5.0), ("SLOW".into(), 20.0), ("EQUITY_PERCENT".into(), 50.0)];
    let want = [("FAST", "5"), ("SLOW", "20"), ("EQUITY_PERCENT", "50")];
    assert_eq!(rhai_rows(&found), want.map(|(n, d)| (n.to_string(), d.to_string())));
    let indented = "fn on_bar() {\n    const X = 3;\n}\n";
    assert!(fixed_constants(indented).is_empty(), "a hook's const is not top level");
}

/// A column-0 `const NAME = 5;` line inside a string literal is text: a backtick string spans lines, a
/// `"` one does past a trailing `\`; a quote in a comment or a character opens no string.
#[test]
fn a_const_line_inside_a_string_is_left_alone() {
    let src = "const A = 1;\nlet doc = `\nconst B = 2;\n`;\nlet s = \"x \\\nconst C = 3;\";\n\
               // don't ` open\nlet q = '`';\nconst D = 4;\n";
    assert_eq!(fixed_constants(src), ["A", "D"]);
    let rewritten = constants_as_params(src);
    assert!(rewritten.contains("\nconst B = 2;\n"), "{rewritten}");
    assert!(rewritten.contains("\nconst C = 3;\""), "{rewritten}");
    assert!(rewritten.contains("const D = param(\"D\", 4).to_int();"), "{rewritten}");
    assert!(rewritten.starts_with("const A = param(\"A\", 1).to_int();\n"), "{rewritten}");
}

/// A strategy file's header names its parameters; only the numeric ones are offered, each with its
/// default, else its range's low end.
#[test]
fn a_header_offers_its_numeric_params() {
    let src = "//! ```toml\n//! [strategy]\n//! [params.fast]\n//! type = \"integer\"\n//! default = 5\n\
               //! [params.qty]\n//! type = \"number\"\n//! range = [0.5, 3.0]\n\
               //! [params.symbol]\n//! type = \"text\"\n//! ```\npub fn x() {}\n";
    let found = header_params(src).expect("the header parses");
    assert_eq!(found, vec![("fast".to_string(), "5".to_string()), ("qty".into(), "0.5".into())]);
    assert_eq!(header_params("let fast = param(\"fast\", 5.0);"), None, "a script has no header");
}

/// Re-cutting the rows to what the strategy declares keeps what the user set by name.
#[test]
fn rows_follow_the_declared_params_and_keep_what_was_set() {
    let kept = StudioParamRow { value: "7".into(), ..StudioParamRow::scanned("fast", "5..9") };
    let gone = StudioParamRow::scanned("old", "1, 2");
    let declared = vec![("slow".into(), "20".into()), ("fast".into(), "5".into())];
    let rows = rows_for(declared, &[kept, gone], &mut Vec::new());
    assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["slow", "fast"]);
    assert_eq!((rows[1].value.as_str(), rows[1].scan, rows[1].range.as_str()), ("7", true, "5..9"));
    assert_eq!(rows[1].default, "5");
}

/// A name edited mid-word (`fast`, `fas`, `fast`: each keystroke compiles) gets its value, tick and range
/// back; once a re-cut declares the names the rows already have, a dropped row is gone for good.
#[test]
fn a_name_edited_mid_word_gets_its_row_back_until_the_names_settle() {
    let set = StudioParamRow { value: "7".into(), ..StudioParamRow::scanned("fast", "5..9") };
    let declare = |name: &str| vec![(name.to_string(), "5".to_string())];
    let mut dropped = Vec::new();
    let rows = rows_for(declare("fas"), std::slice::from_ref(&set), &mut dropped);
    assert_eq!((rows[0].name.as_str(), rows[0].value.as_str()), ("fas", ""));
    let rows = rows_for(declare("fast"), &rows, &mut dropped);
    assert_eq!(rows, [StudioParamRow { default: "5".into(), ..set }], "the row comes back whole");
    let rows = rows_for(declare("fast"), &rows, &mut dropped);
    assert!(dropped.is_empty(), "the names settled");
    let rows = rows_for(declare("slow"), &rows, &mut dropped);
    let rows = rows_for(declare("slow"), &rows, &mut dropped);
    let rows = rows_for(declare("fast"), &rows, &mut dropped);
    assert_eq!(rows[0].value, "", "a name gone past a settled re-cut starts afresh");
}

/// A point of [`scan`], its values under its axes `fast`, `slow` and `qty`.
fn point(fast: i64, slow: i64, sharpe: f64) -> ParamscanPointWire {
    ParamscanPointWire {
        values: vec![Int(fast), Int(slow), Int(1)],
        sharpe: Some(sharpe),
        total_return: Some(sharpe / 10.0),
        final_equity: 100.0 + sharpe,
        n_trades: fast as usize,
        max_drawdown: None,
        invalid: None,
    }
}

fn scan() -> ParamscanSummaryWire {
    ParamscanSummaryWire {
        run: "a-1".into(),
        profile: String::new(),
        axes: vec!["fast".into(), "slow".into(), "qty".into()],
        // Ranked best first, as the server answers.
        points: vec![point(10, 20, 2.0), point(5, 20, 1.0), point(10, 30, 0.5), point(5, 30, -1.0)],
        best: None,
        dsr: None,
        pbo: None,
        best_index: 0,
        cost_model: None,
        answered_from_saved_run: String::new(),
        engine: Default::default(),
    }
}

/// The heatmap spans the two parameters that vary (one held at a value is not offered), each in
/// ascending order, every cell the best point with its pair of values.
#[test]
fn the_heatmap_spans_the_varying_params_and_each_cell_is_its_best_point() {
    let sweep = scan();
    let mut model = ScanModel::of(&sweep);
    assert_eq!(model.names, ["fast", "slow"]);
    let cells = model.heatmap(0, 1).to_vec();
    assert_eq!(cells, vec![vec![Some(1), Some(0)], vec![Some(3), Some(2)]]);
    assert_eq!(
        (&model.values[0], &model.values[1]),
        (&vec![Int(5), Int(10)], &vec![Int(20), Int(30)])
    );
    assert_eq!(point_label(&sweep.axes, &sweep.points[0]), "fast=10, slow=20, qty=1");
}

/// GOLDEN (moved with the scan table from the results pane): a point's label prints a `Float` as an
/// `f64` prints and an `Int` as itself, so a whole float and an integer knob both read `5`, and a
/// fractional value keeps its fraction.
#[test]
fn a_point_label_prints_each_override_as_the_f64_label_did() {
    let axes: Vec<String> = ["fast", "rungs", "size", "tiny", "neg"].map(String::from).into();
    let point = ParamscanPointWire {
        values: vec![Float(5.0), Int(6), Float(2.5), Float(1e-7), Int(-3)],
        sharpe: None,
        total_return: None,
        final_equity: 0.0,
        n_trades: 0,
        max_drawdown: None,
        invalid: None,
    };
    assert_eq!(point_label(&axes, &point), "fast=5, rungs=6, size=2.5, tiny=0.0000001, neg=-3");
}

/// The table is in the scan's ranked order until a column sorts it; a parameter column sorts by value.
#[test]
fn the_table_sorts_by_any_column() {
    let sweep = scan();
    let mut model = ScanModel::of(&sweep);
    assert_eq!(model.order(&sweep, None), [0, 1, 2, 3]);
    assert_eq!(model.order(&sweep, Some((2, false))), [3, 2, 1, 0], "Sharpe rising");
    assert_eq!(model.order(&sweep, Some((0, false))), [1, 3, 0, 2], "fast rising, stable");
    assert_eq!(model.order(&sweep, Some((6, true))), [0, 2, 1, 3], "trades falling");
    assert_eq!(took_text(Duration::from_millis(12_400)), "12.4 seconds");
    assert_eq!(took_text(Duration::from_secs(125)), "2 minutes 5 seconds");
}

/// The maximum drawdown is a column of its own (2026-11-20), sortable, its first click the SHALLOWEST on top; a
/// point from an older server, which sends none, sorts last and reads `—`, and an INVALID point reads INVALID.
#[test]
fn the_table_has_a_drawdown_column_shallowest_first() {
    let mut sweep = scan();
    for (point, dd) in sweep.points.iter_mut().zip([Some(0.30), Some(0.05), None, Some(0.12)]) {
        point.max_drawdown = dd;
    }
    let mut model = ScanModel::of(&sweep);
    let names = model.names.clone();
    let drawdown = names.len() + 2;
    assert!(!falls_first(&names, drawdown), "the shallowest drawdown is the best");
    assert!(falls_first(&names, names.len()) && !falls_first(&names, 0));
    assert_eq!(model.order(&sweep, Some((drawdown, false))), [1, 3, 0, 2]);
    assert_eq!(drawdown_cell(&sweep.points[0]), "30.00%");
    assert_eq!(drawdown_cell(&sweep.points[2]), "—", "an older server's point");
    sweep.points[0].invalid = Some("equity reached 0".into());
    assert_eq!(drawdown_cell(&sweep.points[0]), INVALID_LABEL);
}

/// The heatmap outlines the point open in the results pane (its heat fill hides the selected look), and
/// only that one.
#[test]
fn the_heatmap_outlines_the_open_point() {
    let outlined = |shown: Option<usize>| {
        let context = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(340.0, 600.0),
            )),
            ..Default::default()
        };
        let mut out = context.run_ui(raw, |ui| {
            scan_results_ui(ui, &scan(), shown);
        });
        out.textures_delta.clear();
        let edge = vike_ui_theme::metrics::stroke::EDGE;
        out.shapes
            .iter()
            .filter(|c| matches!(&c.shape, egui::Shape::Rect(r) if r.stroke.width == edge))
            .count()
    };
    assert_eq!(outlined(Some(2)), 1, "the open point's cell");
    assert_eq!(outlined(None), 0, "no point open, no outline");
}

/// **The table keeps a height of its own at the foot of the panel** (the owner's pass of 2026-11-21: a
/// row and a half showed there, the room left on screen): with only the screen's last 60 points left, a
/// scan of twenty points still takes eight rows' height, and scrolls the rest.
#[test]
fn the_table_keeps_eight_rows_at_the_foot_of_the_panel() {
    let mut sweep = scan();
    // `fast` alone varies: no heatmap above the table.
    sweep.points = (0..20).map(|i| point(i, 20, i as f64)).collect();
    let context = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 600.0))),
        ..Default::default()
    };
    let mut used = 0.0;
    let mut out = context.run_ui(raw, |ui| {
        ui.allocate_space(egui::vec2(1.0, 540.0));
        let top = ui.min_rect().bottom();
        scan_results_ui(ui, &sweep, None);
        used = ui.min_rect().bottom() - top;
    });
    out.textures_delta.clear();
    let row = context.global_style().spacing.interact_size.y;
    assert!(used >= 8.0 * row, "the table took {used} points, under eight rows of {row}");
}

/// The results paint and ask for nothing until a point is clicked.
#[test]
fn the_results_ask_nothing_without_a_click() {
    let context = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(340.0, 600.0),
        )),
        ..Default::default()
    };
    let mut asked = Vec::new();
    let mut out = context.run_ui(raw, |ui| asked.push(scan_results_ui(ui, &scan(), Some(0))));
    out.textures_delta.clear();
    vike_ui_theme::frame_sanity::assert_frame_sane(&out);
    assert!(asked.iter().all(Option::is_none), "no click, no point: {asked:?}");
}

/// The pane's per-frame code before [`ScanModel`] (2026-12-14): the oracle the model is held to, and the
/// "before" of `scan_frame_cost_before_and_after`.
mod per_frame {
    use super::super::*;

    /// A point's value of parameter `name`, searched by name: its scan's axes, then its values by position.
    fn override_of<'a>(
        sweep: &ParamscanSummaryWire,
        point: &'a ParamscanPointWire,
        name: &str,
    ) -> Option<&'a ParamValue> {
        sweep.axes.iter().position(|axis| axis == name).and_then(|at| point.values.get(at))
    }

    pub(super) fn scanned_names(sweep: &ParamscanSummaryWire) -> Vec<String> {
        let Some(first) = sweep.points.first() else { return Vec::new() };
        sweep
            .axes
            .iter()
            .zip(&first.values)
            .filter(|(name, value)| {
                sweep
                    .points
                    .iter()
                    .any(|p| override_of(sweep, p, name).is_some_and(|v| v != *value))
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn values_of(sweep: &ParamscanSummaryWire, name: &str) -> Vec<ParamValue> {
        let mut values: Vec<ParamValue> = Vec::new();
        for v in sweep.points.iter().filter_map(|p| override_of(sweep, p, name)) {
            if !values.contains(v) {
                values.push(v.clone());
            }
        }
        values.sort_by(compare_values);
        values
    }

    pub(super) fn heatmap_cells(
        sweep: &ParamscanSummaryWire,
        x: &str,
        y: &str,
    ) -> (Vec<ParamValue>, Vec<ParamValue>, HeatCells) {
        let (xs, ys) = (values_of(sweep, x), values_of(sweep, y));
        let cells = ys
            .iter()
            .map(|yv| {
                xs.iter()
                    .map(|xv| {
                        sweep.points.iter().position(|p| {
                            override_of(sweep, p, x) == Some(xv)
                                && override_of(sweep, p, y) == Some(yv)
                        })
                    })
                    .collect()
            })
            .collect();
        (xs, ys, cells)
    }

    fn sort_key(
        sweep: &ParamscanSummaryWire,
        point: &ParamscanPointWire,
        names: &[String],
        column: usize,
    ) -> Option<f64> {
        match column.checked_sub(names.len()) {
            None => override_of(sweep, point, &names[column]).and_then(ParamValue::as_f64),
            Some(0) => ranked_sharpe(point),
            Some(1) => point.total_return.filter(|_| point.invalid.is_none()),
            Some(2) => point.max_drawdown.filter(|_| point.invalid.is_none()),
            Some(3) => Some(point.final_equity),
            Some(_) => Some(point.n_trades as f64),
        }
    }

    pub(super) fn sorted_rows(
        sweep: &ParamscanSummaryWire,
        names: &[String],
        sort: Option<(usize, bool)>,
    ) -> Vec<usize> {
        let mut rows: Vec<usize> = (0..sweep.points.len()).collect();
        if let Some((column, falling)) = sort {
            rows.sort_by(|&a, &b| {
                let key = |i: usize| sort_key(sweep, &sweep.points[i], names, column);
                match (key(a), key(b)) {
                    (Some(x), Some(y)) if falling => y.total_cmp(&x),
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            });
        }
        rows
    }

    /// One table row's cells as `table_ui` made them every frame.
    pub(super) fn row(
        sweep: &ParamscanSummaryWire,
        point: &ParamscanPointWire,
        names: &[String],
    ) -> Vec<String> {
        let [sharpe, _, equity] = crate::panes::results::scan_cells(point);
        let total_return = match (point.invalid.is_some(), point.total_return) {
            (true, _) => INVALID_LABEL.to_string(),
            (false, Some(r)) => crate::panes::results::percent(r),
            (false, None) => "—".to_string(),
        };
        let mut cells: Vec<String> = names
            .iter()
            .map(|n| override_of(sweep, point, n).map(value_text).unwrap_or_default())
            .collect();
        cells.extend([
            sharpe,
            total_return,
            drawdown_cell(point),
            equity,
            point.n_trades.to_string(),
        ]);
        cells
    }
}

/// A made-up Sharpe for point `i`: spread, repeating, some below zero.
fn made_up_sharpe(i: usize) -> f64 {
    (i * 7919 % 101) as f64 / 10.0 - 5.0
}

/// A scan of `overrides`, ranked best first by a made-up Sharpe, as the server answers: the first point's names its
/// axes, every point's values by position.
fn ranked(overrides: Vec<Vec<(String, ParamValue)>>) -> ParamscanSummaryWire {
    let axes = overrides.first().map_or(Vec::new(), |o| o.iter().map(|(n, _)| n.clone()).collect());
    let mut points: Vec<ParamscanPointWire> = overrides
        .into_iter()
        .enumerate()
        .map(|(i, overrides)| ParamscanPointWire {
            values: overrides.into_iter().map(|(_, v)| v).collect(),
            sharpe: Some(made_up_sharpe(i)),
            total_return: (i % 7 != 3).then(|| made_up_sharpe(i) / 50.0),
            final_equity: 1000.0 + i as f64,
            n_trades: i % 13,
            max_drawdown: (i % 5 != 1).then_some((i % 37) as f64 / 100.0),
            invalid: None,
        })
        .collect();
    points.sort_by(|a, b| b.sharpe.unwrap_or(f64::NAN).total_cmp(&a.sharpe.unwrap_or(f64::NAN)));
    ParamscanSummaryWire { axes, points, best_index: 0, ..scan() }
}

/// Every combination of `axes`' values, as overrides.
fn combinations(axes: &[(&str, Vec<ParamValue>)]) -> Vec<Vec<(String, ParamValue)>> {
    axes.iter().fold(vec![Vec::new()], |done, (name, values)| {
        done.iter()
            .flat_map(|o| {
                values.iter().map(move |v| {
                    let mut o = o.clone();
                    o.push((name.to_string(), v.clone()));
                    o
                })
            })
            .collect()
    })
}

fn ints(range: std::ops::Range<i64>) -> Vec<ParamValue> {
    range.map(Int).collect()
}

/// **The model draws what the per-frame code drew**: the same scanned parameters, every heatmap's values and
/// cells over every pair of them, the same row order under every sort, and the same row text, for full and
/// gapped grids, three varying parameters, one, none, a point missing a parameter, a repeated point, an Int
/// and a Float of the same number, text values, an INVALID point and a Sharpe that is not a number.
#[test]
fn the_scan_model_draws_what_the_per_frame_code_drew() {
    let fixed = ("qty", vec![Int(1)]);
    let full = combinations(&[("fast", ints(0..4)), ("slow", ints(10..13)), fixed.clone()]);
    let gapped: Vec<_> =
        full.iter().enumerate().filter(|(i, _)| i % 3 != 1).map(|(_, o)| o.clone()).collect();
    let three = combinations(&[
        ("a", ints(0..3)),
        ("b", vec![Float(0.5), Float(0.25), Float(1.0)]),
        ("c", vec![ParamValue::Str("x".into()), ParamValue::Str("w".into())]),
    ]);
    let one = combinations(&[("fast", ints(0..6)), fixed.clone()]);
    let none = combinations(std::slice::from_ref(&fixed));
    let mut odd = combinations(&[("fast", vec![Int(5), Float(5.0), Int(2)]), ("slow", ints(0..3))]);
    odd.push(odd[0].clone());
    odd.push(vec![("fast".into(), Int(2))]);
    // A point naming other parameters cannot reach the pane: a page names its rows' parameters once (protocol 10's
    // axes), and the backtesthub refuses a page whose rows do not share them (`backtest.read.scan_axes_mixed`).
    let mut sweeps: Vec<ParamscanSummaryWire> =
        [full, gapped, three, one, none, odd].into_iter().map(ranked).collect();
    let last = sweeps.len() - 1;
    sweeps[last].points[2].invalid = Some("equity reached 0".into());
    sweeps[last].points[4].sharpe = Some(f64::NAN);
    sweeps.push(ParamscanSummaryWire { points: Vec::new(), ..scan() });
    for (case, sweep) in sweeps.iter().enumerate() {
        let mut model = ScanModel::of(sweep);
        let names = per_frame::scanned_names(sweep);
        assert_eq!(model.names, names, "case {case}");
        for x in 0..names.len() {
            for y in (0..names.len()).filter(|&y| y != x) {
                let (xs, ys, cells) = per_frame::heatmap_cells(sweep, &names[x], &names[y]);
                assert_eq!(model.heatmap(x, y), cells.as_slice(), "case {case} ({x}, {y})");
                assert_eq!((&model.values[x], &model.values[y]), (&xs, &ys), "case {case}");
            }
        }
        let sorts = (0..names.len() + METRIC_COLUMNS.len())
            .flat_map(|c| [Some((c, false)), Some((c, true))])
            .chain([None]);
        for sort in sorts {
            let order = per_frame::sorted_rows(sweep, &names, sort);
            assert_eq!(model.order(sweep, sort), order.as_slice(), "case {case} {sort:?}");
        }
        for (i, point) in sweep.points.iter().enumerate() {
            let row = per_frame::row(sweep, point, &names);
            assert_eq!(model.row(sweep, i), row, "case {case} row {i}");
        }
        assert!(model.is_of(sweep) && !model.is_of(&scan()), "case {case}");
    }
}

/// **What a frame of the Param scan pane's results costs, before and after [`ScanModel`]**, at a 50 × 50 scan
/// and at 50 000 points (`PARAMSCAN_POINTS_MAX`). Before: the per-frame code (the heatmap's cells searched point
/// by point, every table row formatted and sorted). After: the model, made once per answer, then read. A
/// measure, not a gate: `cargo test -p vike-studio --release --lib -- --ignored --nocapture scan_frame_cost`.
#[test]
#[ignore = "a measure: run it by hand in a lane, release build"]
fn scan_frame_cost_before_and_after() {
    use std::time::Instant;
    let ms = |run: &mut dyn FnMut(), times: usize| {
        let mut took: Vec<f64> = (0..times)
            .map(|_| {
                let at = Instant::now();
                run();
                at.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        took.sort_by(f64::total_cmp);
        took[took.len() / 2]
    };
    for (nx, ny) in [(50, 50), (250, 200)] {
        let sweep = ranked(combinations(&[
            ("fast", ints(0..nx)),
            ("slow", ints(0..ny)),
            ("qty", vec![Int(1)]),
        ]));
        let points = sweep.points.len();
        let times = if points > 10_000 { 1 } else { 5 };
        let names = per_frame::scanned_names(&sweep);
        let heat_before = ms(
            &mut || {
                std::hint::black_box(per_frame::scanned_names(&sweep));
                std::hint::black_box(per_frame::heatmap_cells(&sweep, "fast", "slow"));
            },
            times,
        );
        let table_before = ms(
            &mut || {
                let rows = per_frame::sorted_rows(&sweep, &names, Some((names.len(), true)));
                for i in rows {
                    std::hint::black_box(per_frame::row(&sweep, &sweep.points[i], &names));
                }
            },
            times,
        );
        let mut model = ScanModel::default();
        let build = ms(&mut || model = ScanModel::of(&sweep), times);
        let sort = Some((names.len(), true));
        let first = ms(
            &mut || {
                let mut fresh = ScanModel::of(&sweep);
                std::hint::black_box(fresh.heatmap(0, 1));
                let top: Vec<usize> = fresh.order(&sweep, sort).iter().take(30).copied().collect();
                for i in top {
                    std::hint::black_box(fresh.row(&sweep, i));
                }
            },
            times,
        );
        // A frame once the answer is read: the check that the model is this answer's, the heatmap, the order and
        // the thirty rows on screen.
        let frame = ms(
            &mut || {
                assert!(model.is_of(&sweep));
                std::hint::black_box(model.heatmap(0, 1));
                let top: Vec<usize> = model.order(&sweep, sort).iter().take(30).copied().collect();
                for i in top {
                    std::hint::black_box(model.row(&sweep, i));
                }
            },
            101,
        );
        println!(
            "scan {nx}x{ny} ({points} points): BEFORE per frame: heatmap {heat_before:.3} ms, table {table_before:.3} ms | \
             AFTER: model made once {build:.3} ms, first frame (model + heatmap + sort + 30 rows) {first:.3} ms, \
             every later frame {frame:.4} ms"
        );
    }
}
