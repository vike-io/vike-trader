use super::*;

fn units(
    name: &str,
    id: &str,
    units: u64,
    period: QuotaPeriod,
    at_once: u32,
    cap: u64,
) -> TariffEntry {
    TariffEntry::Units(Tariff { name: name.into(), id: id.into(), units, period, at_once, cap })
}

/// The table reads back entry by entry, in the order written; the empty string is no table. The owner's two rows of
/// 2026-12-15 are the example.
#[test]
fn a_table_reads_back_in_order() {
    assert_eq!(parse_tariff_limits(""), Ok(Vec::new()));
    let table =
        parse_tariff_limits("basic:50/day:at_once=1:cap=60,plus:3000/month:at_once=2:cap=600")
            .expect("a legal table");
    assert_eq!(
        table,
        [
            units("basic", "basic", 50, QuotaPeriod::Day, 1, 60),
            units("plus", "plus", 3000, QuotaPeriod::Month, 2, 600),
        ]
    );
    let any_order =
        parse_tariff_limits("plus-2:3/month:cap=5:at_once=1").expect("keys in any order");
    assert_eq!(any_order, [units("plus-2", "plus-2", 3, QuotaPeriod::Month, 1, 5)]);
}

/// A tariff's id is its `id=` part, its name when left out: a renamed `basic` that keeps `basic` as its id beside a
/// tariff of its own.
#[test]
fn an_id_left_out_is_the_name() {
    let table =
        parse_tariff_limits("starter:50/day:at_once=1:cap=60:id=basic,plus:3/day:at_once=1:cap=3")
            .expect("a legal table");
    let ids: Vec<(&str, &str)> = table
        .iter()
        .map(|entry| match entry {
            TariffEntry::Units(t) => (t.name.as_str(), t.id.as_str()),
            TariffEntry::RunsForm { .. } => unreachable!("units"),
        })
        .collect();
    assert_eq!(ids, [("starter", "basic"), ("plus", "plus")]);
}

/// **Every row of the RUNS form still LOADS** (the units spec's 5.1: a stored row the load refuses would stop the
/// tradehub at the deploy): three parts, four with an id (a digits id included), each read as `RunsForm`, beside a
/// units entry; its own rules still refuse it, and its names and ids are still the table's once.
#[test]
fn every_runs_form_row_loads_as_runs_form() {
    for (row, names) in [
        ("plus:300/month:2", vec!["plus"]),
        ("basic:5/day:1,plus:300/month:2", vec!["basic", "plus"]),
        ("starter:5/day:1:basic", vec!["starter"]),
        ("starter:5/day:0:2024", vec!["starter"]),
        ("basic:5/day:1,plus:3000/month:at_once=2:cap=600", vec!["basic", "plus"]),
    ] {
        let table = parse_tariff_limits(row).unwrap_or_else(|e| panic!("{row}: {e}"));
        let read: Vec<&str> = table.iter().map(TariffEntry::name).collect();
        assert_eq!(read, names, "{row}");
    }
    let mixed = parse_tariff_limits("basic:5/day:1,plus:3000/month:at_once=2:cap=600").unwrap();
    assert_eq!(mixed[0], TariffEntry::RunsForm { name: "basic".into() });
    assert!(matches!(mixed[1], TariffEntry::Units(_)));
    for (row, id) in [
        ("basic:0/day:1", "config.tariff_limits.zero"),
        ("basic:5/week:1", "config.tariff_limits.period"),
        ("basic:5/day:1,basic:3/day:at_once=1:cap=1", "config.tariff_limits.twice"),
        ("old:5/day:1:basic,basic:3/day:at_once=1:cap=1", "config.tariff_limits.twice"),
    ] {
        let refusal = parse_tariff_limits(row).expect_err(row);
        assert_eq!(refusal.id().word(), id, "{row}: {refusal}");
    }
}

/// Every rule is a refusal naming what broke, never a repair.
#[test]
fn every_broken_rule_is_refused_by_its_id() {
    let longest = "a".repeat(MAX_TARIFF_NAME);
    assert!(
        parse_tariff_limits(&format!("{longest}:5/day:at_once=1:cap=1")).is_ok(),
        "the longest name"
    );
    let too_long = format!("{longest}b:5/day:at_once=1:cap=1");
    for (value, id) in [
        ("basic:5/day:at_once=1:cap=1, plus:3/day:at_once=1:cap=1", "config.tariff_limits.shape"),
        ("basic:5/day:at_once=1:cap=1,", "config.tariff_limits.shape"),
        ("basic:5/day:at_once=1", "config.tariff_limits.shape"),
        ("basic:5/day:cap=1", "config.tariff_limits.shape"),
        ("basic:5:day:at_once=1:cap=1", "config.tariff_limits.shape"),
        ("basic:5/day:at_once=1:cap=1:at_once=2", "config.tariff_limits.shape"),
        ("basic:5/day:at_once=1:cap=1:paper=2", "config.tariff_limits.shape"),
        ("basic:5/day:at_once=1:cap=1:2", "config.tariff_limits.shape"),
        ("basic:5/day:at_once=1:cap=", "config.tariff_limits.shape"),
        ("basic:5/day:at_once=1:cap=1:id=Old", "config.tariff_limits.name"),
        (
            "starter:5/day:at_once=1:cap=1:id=basic,basic:6/month:at_once=1:cap=1",
            "config.tariff_limits.twice",
        ),
        ("Basic:5/day:at_once=1:cap=1", "config.tariff_limits.name"),
        ("-basic:5/day:at_once=1:cap=1", "config.tariff_limits.name"),
        (too_long.as_str(), "config.tariff_limits.name"),
        ("basic:0/day:at_once=1:cap=1", "config.tariff_limits.zero"),
        ("basic:5/day:at_once=0:cap=1", "config.tariff_limits.zero"),
        ("basic:5/day:at_once=1:cap=0", "config.tariff_limits.zero"),
        ("basic:-5/day:at_once=1:cap=1", "config.tariff_limits.count"),
        ("basic:99999999999999999999/day:at_once=1:cap=1", "config.tariff_limits.count"),
        ("basic:5/day:at_once=99999999999:cap=1", "config.tariff_limits.count"),
        ("basic:5/week:at_once=1:cap=1", "config.tariff_limits.period"),
        ("basic:5/day:at_once=1:cap=1,basic:6/month:at_once=1:cap=1", "config.tariff_limits.twice"),
        // The runs form's own rules.
        ("basic:5/day", "config.tariff_limits.shape"),
        ("basic:5/day:1:old:2", "config.tariff_limits.shape"),
        ("basic:5/day:1:", "config.tariff_limits.shape"),
        ("basic:5/day:1:Old", "config.tariff_limits.name"),
        ("basic:5/day:99999999999", "config.tariff_limits.count"),
    ] {
        let refusal = parse_tariff_limits(value).expect_err(value);
        assert_eq!(refusal.id().word(), id, "{value:?}: {refusal}");
    }
}
