use crate::test_support::explained_data_plan;

use super::*;

/// **The `data.explain` document is the plan's, marked and judged**: the plan's fields and folded totals, `explained`,
/// the armed gate's verdict, and the plan's own lines with the gate's under its heading; a rule the profile did not arm
/// adds no key and no heading. The typed answer crosses msgpack and JSON and words the same document.
#[test]
fn the_explained_plan_words_its_document() {
    let explained = explained_data_plan();
    let doc = explained.document();
    assert_eq!(doc["explained"], serde_json::json!(true));
    let totals = (doc["rows"].as_u64(), doc["held"].as_u64(), doc["planned"].as_u64());
    assert_eq!(totals, (Some(1_440), Some(1), Some(1)));
    assert_eq!(doc["missing_ms"], serde_json::json!(86_400_000));
    assert_eq!(doc["coverage"]["findings"][0]["absent"], serde_json::json!(false));
    assert!(doc.get("universe").is_none(), "{doc}");
    let lines = explained.lines();
    assert!(lines[0].starts_with("store: datahub"), "{lines:?}");
    assert!(lines.contains(&"note: [walkforward] slices this window".to_string()), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("    MISSING leading")), "{lines:?}");
    let heading = lines.iter().position(|l| l == "-- data.require_coverage would report --");
    assert_eq!(heading.map(|at| lines[at + 1].starts_with("the store does not cover")), Some(true));
    assert_eq!(doc["explain"], serde_json::json!(lines));

    let text = serde_json::to_string(&doc).unwrap();
    let json: ExplainedDataPlan =
        serde_json::from_str(&serde_json::to_string(&explained).unwrap()).unwrap();
    let msgpack: ExplainedDataPlan =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&explained).unwrap()).unwrap();
    for read in [json, msgpack] {
        assert_eq!(serde_json::to_string(&read.document()).unwrap(), text, "the same document");
    }

    let bare = ExplainedDataPlan { coverage: None, coverage_lines: None, ..explained };
    let doc = bare.document();
    assert!(doc.get("coverage").is_none(), "{doc}");
    assert!(!bare.lines().iter().any(|l| l.starts_with("-- ")), "no heading for a rule not armed");
}

#[test]
fn an_unbounded_bound_renders_as_infinity_rather_than_a_calendar_year() {
    assert_eq!(render_window(None, None), "-inf .. +inf");
    assert_eq!(render_window(Some(i64::MIN), Some(i64::MAX)), "-inf .. +inf");
}

#[test]
fn durations_render_as_the_largest_whole_unit() {
    assert_eq!(human_ms(0), "0ms");
    assert_eq!(human_ms(999), "999ms");
    assert_eq!(human_ms(1_000), "1s");
    assert_eq!(human_ms(60_000), "1m");
    assert_eq!(human_ms(3_600_000), "1h");
    assert_eq!(human_ms(86_400_000), "1d");
    assert_eq!(human_ms(4 * 86_400_000), "4d");
}

#[test]
fn an_empty_and_a_missing_series_render_as_different_sentences() {
    let held = explained_data_plan().plan.series.remove(0);
    let empty = DataPlanSeries { coverage: Some(SeriesCoverage::default()), ..held.clone() };
    let absent = DataPlanSeries { coverage: None, ..held };
    assert!(render_series_line(&empty).contains("PRESENT AND EMPTY"));
    assert!(render_series_line(&absent).contains("NOT HELD"));
}
