use vike_analytics::metric_catalog::MetricId;

use super::*;
use crate::refusals::RefusalBacktesthubLegacy;

/// A plain number prints six decimals or its non-finite token, and every value [`ReportValueWire::number`] records
/// crosses JSON (which carries no NaN or ±inf) and msgpack and prints the same.
#[test]
fn a_number_prints_six_decimals_or_its_non_finite_token() {
    let cases =
        [(1.5, "1.500000"), (f64::NAN, "NaN"), (f64::INFINITY, "inf"), (f64::NEG_INFINITY, "-inf")];
    for (v, text) in cases {
        let value = ReportValueWire::number(v);
        assert_eq!(value.text(&|_| None), text);
        assert_eq!(number_text(v), text);
        let json: ReportValueWire =
            serde_json::from_str(&serde_json::to_string(&value).unwrap()).unwrap();
        let msgpack: ReportValueWire =
            rmp_serde::from_slice(&rmp_serde::to_vec_named(&value).unwrap()).unwrap();
        assert_eq!((json.text(&|_| None), msgpack.text(&|_| None)), (text.into(), text.into()));
    }
    assert_eq!(
        ReportValueWire::in_unit(MetricUnit::Percent, f64::NAN),
        ReportValueWire::number(f64::NAN)
    );
    for tag in ["NaN", "inf", "-inf"] {
        assert_eq!(NonFiniteWire::of_tag(tag).map(NonFiniteWire::tag), Some(tag));
    }
}

/// **The ONE renderer**: each typed value reads as the metric catalog, the screens' table, a param's TOML or the
/// RFC-3339 clock words it, and a catalog metric's plain number reads exactly as a run result's row of that metric.
#[test]
fn every_value_kind_reads_through_the_one_renderer() {
    let words = |note: &KeptError| RefusalBacktesthubLegacy::words_of(note).map(str::to_string);
    let cases = [
        (ReportValueWire::Percent(0.031), "3.1000%"),
        (ReportValueWire::Money(1010.256), "1010.26"),
        (ReportValueWire::Ratio(1.23456), "1.2346"),
        (ReportValueWire::Count(3.0), "3"),
        (ReportValueWire::Id(RefusalBacktesthubLegacy::carry("a note")), "a note"),
        (ReportValueWire::Param(ParamValue::Int(5)), "5"),
        (ReportValueWire::Timestamp(1_733_011_200_000), "2024-12-01T00:00:00.000Z"),
    ];
    for (value, text) in cases {
        assert_eq!(value.text(&words), text, "{value:?}");
    }
    let drawdown = ReportNodeWire {
        label: ReportLabelWire::Metric(MetricWord::Known(MetricId::MaxDrawdown)),
        value: Some(ReportValueWire::Number(0.031)),
        children: Vec::new(),
    };
    let row = spec_for(MetricId::MaxDrawdown).unit.render(0.031);
    assert_eq!(drawdown.value_text(&words).as_deref(), Some(row.as_str()));
    assert_eq!(drawdown.label.text(&words), MetricId::MaxDrawdown.word());
}

/// A study's report is its emitted metrics, in their order, each under its author's label; nothing else is filled,
/// so its JSON names its kind and its tree alone. A nested tree reads depth first, a child under its parents' labels.
#[test]
fn a_studys_report_is_its_tree_and_a_nested_tree_reads_depth_first() {
    let report =
        ReportWire::study(&[("sharpe".to_string(), f64::NAN), ("hit_rate".to_string(), 0.5)]);
    let rows: Vec<(String, Option<String>)> = report
        .tree_rows(&|_| None)
        .into_iter()
        .map(|(label, node)| (label, node.value_text(&|_| None)))
        .collect();
    assert_eq!(
        rows,
        [
            ("sharpe".to_string(), Some("NaN".to_string())),
            ("hit_rate".into(), Some("0.500000".into()))
        ]
    );
    assert_eq!(
        serde_json::to_string(&report).unwrap(),
        r#"{"kind":"Study","tree":[{"label":{"Author":"sharpe"},"value":{"NonFinite":"NaN"}},{"label":{"Author":"hit_rate"},"value":{"Number":0.5}}]}"#
    );
    let leaf = |name: &str, v: f64| ReportNodeWire {
        label: ReportLabelWire::Author(name.to_string()),
        value: Some(ReportValueWire::number(v)),
        children: Vec::new(),
    };
    let nested = ReportWire {
        tree: vec![ReportNodeWire {
            label: ReportLabelWire::Author("fold 0".to_string()),
            value: None,
            children: vec![leaf("score", 1.0), leaf("trades", 2.0)],
        }],
        ..ReportWire::default()
    };
    let labels: Vec<String> =
        nested.tree_rows(&|_| None).into_iter().map(|(label, _)| label).collect();
    assert_eq!(labels, ["fold 0 / score", "fold 0 / trades"]);
}
