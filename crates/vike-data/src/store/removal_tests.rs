use super::*;
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;
use vike_model::Venue;

fn bar(venue: &str, symbol: &str, interval: &str) -> SeriesId {
    SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::from_word(venue).unwrap(),
        symbol,
        Some(BarInterval::from_word(interval).unwrap()),
    )
}

fn grouped(kind: StoreKindId, venue: &str, group: &str) -> SeriesId {
    SeriesId::grouped(kind, SeriesOrigin::from_word(venue).unwrap(), group)
}

fn all() -> Vec<SeriesId> {
    vec![
        bar("hyperliquid", "BTC", "1h"),
        bar("hyperliquid", "BTC", "1m"),
        bar("hyperliquid", "ETH", "1h"),
        bar("binance", "BTCUSDT", "1h"),
        grouped(StoreKindId::Book, "polymarket", "btc-5m"),
        SeriesId::per_symbol(
            StoreKindId::Book,
            SeriesOrigin::venue(Venue::Polymarket),
            "0x1234",
            None,
        ),
    ]
}

/// The headline: a `kind`+`venue` selector sweeps the subtree and NOTHING outside it.
#[test]
fn a_selector_intersects_the_stores_own_enumeration() {
    let selector = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Hyperliquid));
    let got = select_series(&all(), &selector);
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(got.iter().all(|id| id.venue.word() == "hyperliquid"));
}

/// **A lane is reached only by naming it**: no other dimension, named or wildcarded, selects one, and a
/// selector that names one selects nothing else. On the wire `None` is absent, so a sourceless selector is the
/// frame an older peer knows, and that peer's frame decodes as sourceless.
#[test]
fn a_lane_is_reached_only_by_naming_it() {
    let archive = SeriesId::per_symbol(
        StoreKindId::Quote,
        SeriesOrigin::venue(Venue::Dukascopy),
        "EURUSD",
        None,
    );
    let lane = archive.clone().with_source("recorder");
    let all = [archive.clone(), lane.clone()];

    let mut selector =
        SeriesSelector::new(StoreKindId::Quote, SeriesOrigin::venue(Venue::Dukascopy));
    assert_eq!(select_series(&all, &selector), vec![archive.clone()], "a sweep");
    let frame = serde_json::to_string(&selector).unwrap();
    assert!(!frame.contains("source"), "{frame}");
    assert_eq!(serde_json::from_str::<SeriesSelector>(&frame).unwrap(), selector);

    selector.symbol = Some("EURUSD".to_string());
    assert_eq!(select_series(&all, &selector), vec![archive.clone()], "a named series");
    selector.source = Some("recorder".to_string());
    assert_eq!(select_series(&all, &selector), vec![lane.clone()]);
    assert!(selector.describe().contains("source=recorder"), "{}", selector.describe());
    selector.source = Some("nobody".to_string());
    assert!(select_series(&all, &selector).is_empty(), "a typo matches nothing");

    assert_eq!(describe_id(&lane), "quote/dukascopy/source=recorder/symbol=EURUSD");
    assert_eq!(describe_id(&archive), "quote/dukascopy/symbol=EURUSD");
}

/// A typo matches NOTHING. It never matches something adjacent, because the match is over ids
/// the store produced rather than over a path this code built. A venue typo is no origin, so it is
/// refused where the word is read, before any selector exists.
#[test]
fn a_typo_matches_nothing_rather_than_something_adjacent() {
    let typo = SeriesSelector::parse_venue(StoreKindId::Bar, "hyperliquld").unwrap_err();
    assert!(typo.contains("data.series.unaddressable") && typo.contains("hyperliquld"), "{typo}");
    let mut selector =
        SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Hyperliquid));
    selector.symbol = Some("BTCUSDT".to_string()); // binance's symbol, hyperliquid's venue
    assert!(select_series(&all(), &selector).is_empty());
}

/// `--symbol` and `--group` select DISJOINT layouts, and naming neither spans both — the
/// alternative `SeriesId` actually encodes.
#[test]
fn symbol_and_group_select_disjoint_layouts_and_neither_spans_both() {
    let mut selector =
        SeriesSelector::new(StoreKindId::Book, SeriesOrigin::venue(Venue::Polymarket));
    assert_eq!(select_series(&all(), &selector).len(), 2, "both layouts");

    selector.group = Some("btc-5m".to_string());
    let g = select_series(&all(), &selector);
    assert_eq!(g.len(), 1);
    assert!(g[0].group.is_some());

    selector.group = None;
    selector.symbol = Some("0x1234".to_string());
    let s = select_series(&all(), &selector);
    assert_eq!(s.len(), 1);
    assert!(s[0].group.is_none(), "a named --symbol must not select the grouped twin");
}

/// An omitted `--interval` is a wildcard, and a named one is exact.
#[test]
fn interval_is_a_wildcard_when_omitted() {
    let mut selector =
        SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Hyperliquid));
    selector.symbol = Some("BTC".to_string());
    assert_eq!(select_series(&all(), &selector).len(), 2, "both intervals");
    selector.interval = Some("1h".to_string());
    assert_eq!(select_series(&all(), &selector).len(), 1);
}

/// A fully-pinned selector is not a sweep; ANY wildcarded dimension is.
#[test]
fn a_sweep_is_any_wildcarded_dimension() {
    let mut selector = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance));
    assert!(selector.is_sweep());
    selector.symbol = Some("BTCUSDT".to_string());
    assert!(selector.is_sweep(), "interval still wildcarded");
    selector.interval = Some("1h".to_string());
    assert!(!selector.is_sweep());

    // A grouped series is fully named by kind/venue/group — it HAS no interval dimension.
    let mut g = SeriesSelector::new(StoreKindId::Book, SeriesOrigin::venue(Venue::Polymarket));
    g.group = Some("btc-5m".to_string());
    assert!(!g.is_sweep());

    // ...and so is a per-symbol TICK series, whose leaf carries no `interval=` segment. This is
    // the case a flag COUNT gets wrong, and getting it wrong would demand more of the CLI than
    // the GUI's own Delete asks for the identical act.
    let mut t = SeriesSelector::new(StoreKindId::Trade, SeriesOrigin::venue(Venue::Binance));
    t.symbol = Some("BTCUSDT".to_string());
    assert!(!t.is_sweep());
}

#[test]
fn the_shape_rules_refuse_what_an_operator_types_wrong() {
    for blank in ["", "  "] {
        let refused = SeriesSelector::parse_venue(StoreKindId::Bar, blank).unwrap_err();
        assert_eq!(refused, RefusalDataSelector::VenueRequired.rendered());
    }
    assert_eq!(
        SeriesSelector::parse_venue(StoreKindId::Bar, "binance"),
        Ok(SeriesOrigin::venue(Venue::Binance))
    );

    let mut selector = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance));
    selector.symbol = Some("BTC".into());
    selector.group = Some("g".into());
    assert_eq!(selector.validate_shape(), Err(RefusalDataSelector::SymbolAndGroup));

    selector = SeriesSelector::new(StoreKindId::Book, SeriesOrigin::venue(Venue::Polymarket));
    selector.group = Some("g".into());
    selector.interval = Some("1h".into());
    assert_eq!(selector.validate_shape(), Err(RefusalDataSelector::IntervalOnGroup));

    selector = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance));
    selector.symbol = Some("BTC*".into());
    let glob = selector.validate_shape().unwrap_err();
    assert_eq!(glob.id(), RefusalDataSelectorId::Glob);
    assert!(
        glob.rendered().starts_with("error [data.delete.glob]: `symbol=` value \"BTC*\""),
        "{glob}"
    );

    // A lane is named by its segment, which both of its flags (`--lane`, the store tool's `--source`) name.
    selector = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance));
    selector.source = Some("rec?".into());
    assert!(selector.validate_shape().unwrap_err().to_string().starts_with("`source=` value"));

    selector = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance));
    selector.symbol = Some("  ".into());
    assert_eq!(
        selector.validate_shape(),
        Err(RefusalDataSelector::EmptyValue { segment: "symbol" })
    );
}

/// A `produced_by` spelling: a glob is refused on every route, a producer PATH only through a datahub, which may
/// be one too old to resolve it; a literal prefix passes both.
#[test]
fn a_produced_by_glob_is_refused_everywhere_and_a_path_only_through_a_datahub() {
    for through_a_datahub in [false, true] {
        let glob = produced_by_refusal("panel*", through_a_datahub).expect("a glob");
        assert_eq!(glob.id(), RefusalDataSelectorId::ProducedByGlob);
        assert_eq!(produced_by_refusal("panel_bars:", through_a_datahub), None);
    }
    assert_eq!(produced_by_refusal("crates/vike-data/src/demo.rs", false), None);
    let path = produced_by_refusal("crates/vike-data/src/demo.rs", true).expect("a path");
    assert_eq!(path.id(), RefusalDataSelectorId::ProducedByPath);
    assert!(path.to_string().contains("PRODUCER PATH"), "{path}");
}

/// The store-side rules read `STORE_KINDS`, never a roster copied into a client.
#[test]
fn the_layout_rules_come_from_the_kind_table() {
    // An unknown `--kind` never becomes a selector: the string is refused where it is parsed, with
    // a message naming the whole declared set.
    let err = "nope".parse::<StoreKindId>().unwrap_err().to_string();
    assert!(err.contains("unknown kind"), "{err}");
    assert!(err.contains("bar"), "the message names the whole set: {err}");

    let mut iv = SeriesSelector::new(StoreKindId::Trade, SeriesOrigin::venue(Venue::Binance));
    iv.interval = Some("1h".into());
    assert!(iv.validate_against_kinds().unwrap_err().contains("only `bar`"));

    // `bar` declares no grouped form, so `--group` on it selects nothing and says so.
    let mut g = SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance));
    g.group = Some("x".into());
    assert!(g.validate_against_kinds().unwrap_err().contains("no GROUPED form"));

    SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance))
        .validate_against_kinds()
        .unwrap();
}

fn plan(commits: Vec<&str>, produced_by: Option<&str>) -> RemovalPlan {
    RemovalPlan {
        selector: SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Hyperliquid)),
        produced_by: produced_by.map(str::to_string),
        series: vec![RemovalPlanSeries::new(
            bar("hyperliquid", "BTC", "1h"),
            SeriesCoverage { rows: 10, bytes: 99, parts: 1, dates: 1, ..Default::default() },
            commits.into_iter().map(str::to_string).collect(),
            produced_by,
        )],
    }
}

/// **The MIXED-SERIES case, which is why this is an assertion.** A filter would have skipped
/// this series and deleted the rest; the assertion refuses the whole run and names the key.
#[test]
fn one_foreign_key_refuses_the_whole_run_and_names_it() {
    let p = plan(vec!["panel_bars:hl:BTC:1", "binance:BTCUSDT:1h:0-1"], Some("panel_bars:"));
    let refusals = p.verdict().unwrap_err();
    assert_eq!(refusals.len(), 1);
    assert!(refusals[0].contains("binance:BTCUSDT:1h:0-1"), "{}", refusals[0]);
    assert!(p.lines().iter().any(|l| l.contains("REFUSED")), "{:?}", p.lines());
}

/// **The verdict every door refuses on is ONE typed refusal** (V19 of the one-order-gate spec): the CLI's remote rm
/// prints it before its confirm, and the MCP's `delete_series` issues no token on it. A plan that passes has none.
#[test]
fn a_refused_provenance_plan_is_one_typed_refusal() {
    let p = plan(vec!["panel_bars:hl:BTC:1", "binance:BTCUSDT:1h:0-1"], Some("panel_bars:"));
    let refusal = p.refusal().expect("a foreign key refuses");
    assert_eq!(refusal.id(), RefusalDataRemovalId::ProvenanceRefused);
    assert_eq!(
        refusal.rendered(),
        "error [data.delete.provenance_refused]: provenance REFUSED: 1 series do not carry produced_by \
         \"panel_bars:\"; nothing was deleted"
    );
    assert_eq!(plan(vec!["panel_bars:hl:BTC:1"], Some("panel_bars:")).refusal(), None);
    assert_eq!(plan(vec![], None).refusal(), None, "no assertion, no refusal");
}

/// A series recording no keys cannot satisfy an assertion — and IS deletable without one.
#[test]
fn an_empty_commit_log_refuses_under_an_assertion_and_passes_without_one() {
    assert!(plan(vec![], Some("panel_bars:")).verdict().is_err());
    plan(vec![], None).verdict().expect("no assertion, no refusal");
    assert!(
        plan(vec![], None).lines().iter().any(|l| l.contains("none recorded")),
        "the absence is DISCLOSED even when it is not a refusal"
    );
}

/// A REMOVED producer's key classifies as unknown and is reported in those words — the case
/// that motivated the literal-prefix spelling, and a place a refusal would be wrong.
#[test]
fn a_removed_producers_key_is_reported_not_refused() {
    let p = plan(vec!["panel_bars:hl:BTC:1", "panel_bars:hl:BTC:2"], Some("panel_bars:"));
    p.verdict().expect("every key carries the prefix");
    let lines = p.lines();
    assert!(lines.iter().any(|l| l.contains(NO_DECLARED_PRODUCER)), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("×2")), "keys fold to one counted group: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("SATISFIED")), "{lines:?}");
}

/// A key a declared producer DOES build resolves to that producer's path.
#[test]
fn a_declared_producers_key_names_the_file_that_builds_it() {
    let p = plan(vec!["demo-tape:v1:BTCUSDT:1h"], None);
    assert_eq!(p.series[0].key_groups[0].prefix, "demo-tape:v");
    assert_eq!(p.series[0].key_groups[0].producers, vec!["crates/vike-data/src/demo.rs"]);
}

/// A day-chunked venue series — the OANDA S5 lane commits one key per UTC day,
/// `oanda:EUR_USD:5s:{from}-{to}`, thousands per series — folds into ONE counted group that names
/// the klines producer. Without the shape rule every key was its own group, each line marked
/// [`NO_DECLARED_PRODUCER`], and the origin check warned on a producer that IS declared.
#[test]
fn a_day_chunked_venue_series_folds_to_one_group_naming_the_klines_producer() {
    let day = 86_400_000_i64;
    let t0 = 1_441_756_800_000_i64;
    let keys: Vec<String> = (0..5)
        .map(|i| format!("oanda:EUR_USD:5s:{}-{}", t0 + i * day, t0 + (i + 1) * day - 1))
        .collect();
    let p = plan(keys.iter().map(String::as_str).collect(), None);
    let groups = &p.series[0].key_groups;
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(groups[0].prefix, "oanda:EUR_USD:5s:");
    assert_eq!(groups[0].count, 5);
    assert_eq!(groups[0].producers, vec!["crates/vike-backfill/src/klines.rs"]);
    assert!(
        !p.lines().iter().any(|l| l.contains(NO_DECLARED_PRODUCER)),
        "a declared producer must not render as undeclared: {:?}",
        p.lines()
    );
    // Two series' keys stay two groups: the group is per (venue, symbol, interval), not per venue.
    let two = plan(vec!["oanda:EUR_USD:5s:0-1", "oanda:USD_JPY:5s:0-1"], None);
    assert_eq!(two.series[0].key_groups.len(), 2);
}

/// **A day-chunked series' EMPTY MARKERS fold into its one group, and pass `--produced-by`.** The
/// marker is the day's key plus `:empty` (a SUFFIX — a prefix such as `empty:{…}` would fail every
/// `--produced-by oanda:` assertion, the `dukascopy-provisional:` trap again), so `data history rm`
/// over an OANDA series that holds both kinds of key renders ONE group naming the klines producer,
/// and the provenance assertion over the venue's literal prefix is satisfied by every key.
#[test]
fn markers_group_with_their_series_and_pass_produced_by() {
    let keys = vec![
        "oanda:EUR_USD:5s:0-86399999",
        "oanda:EUR_USD:5s:86400000-172799999:empty",
        "oanda:EUR_USD:5s:172800000-259199999",
    ];
    let p = plan(keys.clone(), None);
    let groups = &p.series[0].key_groups;
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(groups[0].prefix, "oanda:EUR_USD:5s:");
    assert_eq!(groups[0].count, 3, "the marker is counted in its series' group");
    assert_eq!(groups[0].producers, vec!["crates/vike-backfill/src/klines.rs"]);
    assert!(!p.lines().iter().any(|l| l.contains(NO_DECLARED_PRODUCER)), "{:?}", p.lines());

    let asserted = plan(keys, Some("oanda:"));
    asserted.verdict().expect("every key, the marker included, carries `oanda:`");
    assert!(asserted.series[0].foreign_keys("oanda:").is_empty());
}

/// ⚠ Without `--produced-by`, an unrecognised key IS its own group — which is honest and, for
/// the case this feature exists for, unreadable: a months-long backfill's per-window keys would
/// render one plan line each. The operator's own prefix is what folds them.
#[test]
fn the_asserted_prefix_folds_the_keys_no_declared_producer_claims() {
    let unasserted = plan(vec!["panel_bars:hl:BTC:1", "panel_bars:hl:BTC:2"], None);
    assert_eq!(unasserted.series[0].key_groups.len(), 2, "each unknown key is its own group");

    let asserted = plan(vec!["panel_bars:hl:BTC:1", "panel_bars:hl:BTC:2"], Some("panel_bars:"));
    assert_eq!(asserted.series[0].key_groups.len(), 1);
    assert_eq!(asserted.series[0].key_groups[0].count, 2);
    assert!(
        asserted.series[0].key_groups[0].producers.is_empty(),
        "folding under the operator's prefix must not INVENT a producer for it"
    );
}

/// Zero matches is a plan that says so, with the totals absent rather than zeroed into a table.
#[test]
fn nothing_matched_renders_as_nothing_to_delete() {
    let p = RemovalPlan {
        selector: SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance)),
        produced_by: None,
        series: Vec::new(),
    };
    assert_eq!(p.matched(), 0);
    assert!(p.verdict().is_ok(), "an empty set satisfies every assertion");
    assert!(p.lines().iter().any(|l| l.contains("matched 0 series")), "{:?}", p.lines());
}

/// The id rendering resolves the grouped/per-symbol alternative rather than printing an empty
/// `symbol=` for half the store.
#[test]
fn an_id_renders_its_scope_rather_than_a_blank_symbol() {
    assert_eq!(describe_id(&bar("hyperliquid", "BTC", "1h")), "bar/hyperliquid/symbol=BTC/1h");
    assert_eq!(
        describe_id(&grouped(StoreKindId::Book, "polymarket", "btc-5m")),
        "book/polymarket/group=btc-5m"
    );
}

/// The `--kind` argument is parsed where it is typed, and both refusals keep their words.
#[test]
fn a_kind_argument_is_parsed_where_it_is_typed() {
    assert_eq!(SeriesSelector::parse_kind(Some("bar")), Ok(StoreKindId::Bar));
    for missing in [None, Some(""), Some("  ")] {
        assert!(SeriesSelector::parse_kind(missing).unwrap_err().contains("--kind is required"));
    }
    let err = SeriesSelector::parse_kind(Some("nope")).unwrap_err();
    assert!(err.contains("unknown kind \"nope\""), "{err}");
}

/// Every ACCOUNT kind is refused by name (decision 0080 verdict 3), `equity` included, and every
/// MARKET kind is not: the plane is the one answer (`StoreKindId::plane`), never a list here.
#[test]
fn an_account_kind_is_refused_and_a_market_kind_is_not() {
    for kind in StoreKindId::ALL {
        match kind.plane() {
            StorePlane::Account => {
                let why = account_data_refusal(kind).unwrap_or_else(|| panic!("{kind}: account"));
                assert_eq!(why.id(), RefusalDataSelectorId::AccountData);
                assert!(why.to_string().contains(&format!("`{kind}` is ACCOUNT data")), "{why}");
            }
            StorePlane::Market => assert_eq!(account_data_refusal(kind), None, "{kind}"),
        }
    }
    let funding = account_data_refusal(StoreKindId::ExecFunding).expect("account data");
    assert!(funding.to_string().contains("UNEXPRESSIBLE"), "{funding}");
}

/// The refusal sits on the REMOVAL path that every delete door takes: `plan_removal` refuses an
/// account kind before enumerating anything, `execute_removal` refuses a plan for one, and a market
/// kind still plans. `validate_against_kinds` (which `store repair` runs too) still passes both.
#[cfg(feature = "test-support")]
#[test]
fn the_removal_path_refuses_account_data_and_plans_market_data() {
    let store = crate::test_support::HistoryStoreMemory::new();
    for kind in [StoreKindId::ExecFill, StoreKindId::Equity] {
        let mut selector = SeriesSelector::new(kind, SeriesOrigin::venue(Venue::Binance));
        selector.symbol = Some("BTCUSDT".into());
        selector.validate_against_kinds().expect("a repair may still name an account series");
        let err = plan_removal(&store, &selector, None).unwrap_err().to_string();
        assert!(err.contains("is ACCOUNT data"), "{kind}: {err}");
        let plan = RemovalPlan { selector, produced_by: None, series: Vec::new() };
        let err = execute_removal(&store, &plan).unwrap_err().to_string();
        assert!(err.contains("is ACCOUNT data"), "{kind}: {err}");
    }
    let mut market = SeriesSelector::new(StoreKindId::Trade, SeriesOrigin::venue(Venue::Binance));
    market.symbol = Some("BTCUSDT".into());
    let plan = plan_removal(&store, &market, None).expect("a market kind still plans");
    assert_eq!(plan.matched(), 0);
}
