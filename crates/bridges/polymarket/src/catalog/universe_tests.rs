use super::*;

/// Build a GammaMarket with the fields select_universe reads (others defaulted).
fn mk(cid: &str, liquidation: f64, vol: f64, toks: &[&str]) -> GammaMarket {
    GammaMarket {
        id: cid.into(),
        question: format!("q-{cid}"),
        condition_id: cid.into(),
        slug: cid.into(),
        end_date: "".into(),
        volume: vol,
        liquidity: liquidation,
        active: true,
        closed: false,
        neg_risk: false,
        tick_size: 0.01,
        outcomes: vec![],
        token_ids: toks
            .iter()
            .map(|s| vike_model::PolymarketTokenId::from_word(s).unwrap())
            .collect(),
        ..Default::default()
    }
}

#[test]
fn ranks_by_liquidity_desc_and_takes_top_n() {
    let markets = vec![
        mk("a", 100.0, 0.0, &["11"]),
        mk("b", 300.0, 0.0, &["21"]),
        mk("c", 200.0, 0.0, &["31"]),
    ];
    let policy = UniversePolicy { max_markets: 2, min_liquidity: 0.0, ..Default::default() };
    let selection = select_universe(&markets, &policy);
    assert_eq!(selection.len(), 2);
    assert_eq!(selection[0].condition_id, "b"); // 300
    assert_eq!(selection[1].condition_id, "c"); // 200
}

#[test]
fn rank_by_volume_switches_the_order() {
    let markets = vec![mk("a", 10.0, 900.0, &["11"]), mk("b", 999.0, 5.0, &["21"])];
    let policy = UniversePolicy {
        max_markets: 1,
        min_liquidity: 0.0,
        rank_by: RankBy::Volume,
        ..Default::default()
    };
    let selection = select_universe(&markets, &policy);
    assert_eq!(selection[0].condition_id, "a"); // higher volume wins under RankBy::Volume
}

#[test]
fn applies_liquidity_and_volume_floors() {
    let markets = vec![mk("keep", 5_000.0, 5_000.0, &["1"]), mk("thin", 10.0, 5_000.0, &["2"])];
    let policy = UniversePolicy {
        max_markets: 10,
        min_liquidity: 1_000.0,
        min_volume: 1_000.0,
        ..Default::default()
    };
    let selection = select_universe(&markets, &policy);
    assert_eq!(selection.len(), 1);
    assert_eq!(selection[0].condition_id, "keep");
}

#[test]
fn require_open_drops_closed_and_inactive() {
    let mut closed = mk("closed", 9_999.0, 0.0, &["3"]);
    closed.closed = true;
    let mut inactive = mk("inactive", 9_999.0, 0.0, &["4"]);
    inactive.active = false;
    let markets = vec![closed, inactive, mk("open", 2_000.0, 0.0, &["5"])];
    let policy = UniversePolicy { max_markets: 10, min_liquidity: 0.0, ..Default::default() };
    let selection = select_universe(&markets, &policy);
    assert_eq!(selection.len(), 1);
    assert_eq!(selection[0].condition_id, "open");
}

#[test]
fn markets_without_token_ids_are_dropped() {
    let markets = vec![mk("has", 5_000.0, 0.0, &["2"]), mk("none", 5_000.0, 0.0, &[])];
    let policy = UniversePolicy { max_markets: 10, min_liquidity: 0.0, ..Default::default() };
    let selection = select_universe(&markets, &policy);
    assert_eq!(selection.len(), 1);
    assert_eq!(selection[0].condition_id, "has");
}

#[test]
fn equal_rank_breaks_by_condition_id_for_stability() {
    // identical liquidity -> deterministic order by condition_id, so the diff never jitters.
    let markets = vec![
        mk("zebra", 100.0, 0.0, &["6"]),
        mk("alpha", 100.0, 0.0, &["7"]),
        mk("mid", 100.0, 0.0, &["8"]),
    ];
    let policy = UniversePolicy { max_markets: 3, min_liquidity: 0.0, ..Default::default() };
    let selection = select_universe(&markets, &policy);
    assert_eq!(
        selection.iter().map(|m| m.condition_id.as_str()).collect::<Vec<_>>(),
        vec!["alpha", "mid", "zebra"]
    );
}

#[test]
fn manager_first_refresh_adds_all_selected_tokens() {
    let mut manager = UniverseManager::new(UniversePolicy {
        max_markets: 10,
        min_liquidity: 0.0,
        ..Default::default()
    });
    let markets = vec![mk("a", 2.0, 0.0, &["11", "12"]), mk("b", 1.0, 0.0, &["21"])];
    let (selection, diff) = manager.refresh(&markets);
    assert_eq!(selection.len(), 2);
    assert_eq!(diff.to_add, vec!["11", "12", "21"]); // sorted set order
    assert!(diff.to_remove.is_empty());
    assert_eq!(manager.subscribed().collect::<Vec<_>>(), vec!["11", "12", "21"]);
}

#[test]
fn manager_rotation_adds_new_and_removes_dropped() {
    let mut manager = UniverseManager::new(UniversePolicy {
        max_markets: 1,
        min_liquidity: 0.0,
        ..Default::default()
    });
    // Round 1: "a" is most liquid -> subscribe a1.
    let r1 = vec![mk("a", 100.0, 0.0, &["11"]), mk("b", 10.0, 0.0, &["21"])];
    let (_, d1) = manager.refresh(&r1);
    assert_eq!(d1.to_add, vec!["11"]);
    // Round 2: "b" overtakes -> unsubscribe a1, subscribe b1.
    let r2 = vec![mk("a", 10.0, 0.0, &["11"]), mk("b", 100.0, 0.0, &["21"])];
    let (_, d2) = manager.refresh(&r2);
    assert_eq!(d2.to_add, vec!["21"]);
    assert_eq!(d2.to_remove, vec!["11"]);
    assert_eq!(manager.subscribed().collect::<Vec<_>>(), vec!["21"]);
}

#[test]
fn plan_union_merges_targets_and_does_not_churn() {
    let mut manager = UniverseManager::default();
    let a: BTreeSet<String> = ["a1".to_string(), "shared".to_string()].into();
    let b: BTreeSet<String> = ["b1".to_string(), "shared".to_string()].into();

    let d = manager.plan_union([&a, &b]);
    assert_eq!(d.to_add, vec!["a1", "b1", "shared"], "de-duplicated union, sorted");
    assert!(d.to_remove.is_empty());
    manager.commit(&d);
    assert!(manager.plan_union([&a, &b]).is_empty(), "stable union is a no-op");

    // dropping one source removes only that source's exclusive tokens; "shared" survives.
    let d2 = manager.plan_union([&b]);
    assert_eq!(d2.to_remove, vec!["a1"]);
    assert!(d2.to_add.is_empty());

    // an empty target list unsubscribes everything (union of nothing = nothing).
    let empty: [&BTreeSet<String>; 0] = [];
    assert_eq!(manager.plan_union(empty).to_remove, vec!["a1", "b1", "shared"]);
}

#[test]
fn manager_stable_universe_is_a_noop_diff() {
    let mut manager = UniverseManager::new(UniversePolicy {
        max_markets: 5,
        min_liquidity: 0.0,
        ..Default::default()
    });
    let markets = vec![mk("a", 100.0, 0.0, &["11"]), mk("b", 50.0, 0.0, &["21"])];
    manager.refresh(&markets);
    let (_, d2) = manager.refresh(&markets); // same input again
    assert!(d2.is_empty(), "no churn when the selection is unchanged");
}
