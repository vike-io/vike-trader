use super::*;

fn row(ts: i64) -> PerpMetric {
    PerpMetric { ts, ..PerpMetric::default() }
}

/// **Two producers' rows at one `ts` read as one row**, each field from the row that set it; the first
/// row that sets a field wins over a later one, and a `ts` of one row passes unchanged.
#[test]
fn rows_of_one_ts_merge_field_by_field() {
    let rows = [
        PerpMetric { premium: Some(-0.0002), ..row(1_000) },
        PerpMetric { funding_rate: Some(0.0001), mark: Some(60_000.0), ..row(1_000) },
        PerpMetric { open_interest: Some(4_200.0), premium: Some(0.9), ..row(1_000) },
        PerpMetric { open_interest: Some(4_300.0), ..row(2_000) },
    ];
    assert_eq!(
        merged_by_ts(&rows),
        vec![
            PerpMetric {
                ts: 1_000,
                funding_rate: Some(0.0001),
                mark: Some(60_000.0),
                premium: Some(-0.0002),
                open_interest: Some(4_200.0),
            },
            PerpMetric { open_interest: Some(4_300.0), ..row(2_000) },
        ]
    );
}

/// **The funding settlements are the merged rows carrying a rate**: an open-interest-only or a
/// premium-only `ts` is no settlement, and a settlement keeps the premium another row holds.
#[test]
fn funding_rows_are_the_merged_rows_with_a_rate() {
    let rows = [
        PerpMetric { open_interest: Some(1.0), ..row(1_000) },
        PerpMetric { premium: Some(0.0), ..row(2_000) },
        PerpMetric { funding_rate: Some(-0.0003), ..row(2_000) },
        PerpMetric { premium: Some(0.0004), ..row(3_000) },
    ];
    assert_eq!(
        funding_rows(&rows),
        vec![PerpMetric { funding_rate: Some(-0.0003), premium: Some(0.0), ..row(2_000) }]
    );
}

/// **A row written before the funding columns existed still decodes from its JSON**, the wire's
/// older shape: the absent fields are `None`.
#[test]
fn an_older_rows_json_decodes_with_the_new_fields_absent() {
    let old: PerpMetric =
        serde_json::from_str(r#"{"ts":5,"premium":-0.0001,"open_interest":null}"#).unwrap();
    assert_eq!(old, PerpMetric { premium: Some(-0.0001), ..row(5) });
}
