//! A paper mount's costs (decision 0327): its strategy's cost params pass the file's header check, and the mounts of
//! one paper account must state the same (`profile::paper_account_terms`).

use super::*;

/// A `buy_hold.rhai` mount on bybit's default account stating `params` beside its `size`, resolved through the
/// daemon's real profile path, its costs read by the backtest's grammar as the start reads them.
fn mount_stating(params: &str) -> MountResolved {
    let toml = format!(
        "venue = \"bybit\"\nsymbol = \"BTCUSDT\"\ninterval = \"1m\"\n\n[strategy]\nfile = \"buy_hold.rhai\"\n\n\
         [strategy.params]\nsize = {{ order_units = 1.0 }}\n{params}"
    );
    let row = crate::config::ProfileDaemon::from_toml_str(&toml)
        .unwrap_or_else(|e| panic!("the profile parses and validates: {e:?}\n{toml}"));
    let mut spec = row.to_mount_spec().expect("a venue word");
    let files = crate::test_strategy_files::standard();
    // a cost param is no key the file's header declares, and the resolve takes it (the backtest's door does too)
    let mounted =
        row.resolve_mount(files.path(), false).expect("buy_hold.rhai resolves with cost params");
    let stated = row.strategy.as_ref().map(|s| s.params.clone()).unwrap_or_default();
    spec.costs =
        Some(vike_fills::costs::costs_of(&stated, None, None).expect("the grammar reads them"));
    let strategy_params = mounted.effective_params().to_string();
    MountResolved {
        row,
        spec,
        strategy: mounted.into_strategy(),
        strategy_params,
        remote: None,
        building: None,
        refused: None,
    }
}

/// **Mounts on one PAPER account state the same costs, or the start is refused naming the account**; equal costs
/// give the account its one set, and a `demo`/`live` account's mounts may differ (its fills are its venue's).
#[test]
fn the_mounts_of_one_paper_account_must_state_the_same_costs() {
    let cheap = mount_stating("commission = { percent = 0.05 }\n");
    let dear = mount_stating("commission = { percent = 0.1 }\nslippage = { percent = 0.02 }\n");
    let costs = profile::paper_account_terms(
        &[cheap, mount_stating("commission = { percent = 0.05 }\n")],
        |_| true,
        false,
    )
    .expect("equal costs agree");
    assert_eq!(costs.0.len(), 1, "one account, one set of costs: {costs:?}");
    assert!(costs.1.is_empty(), "buy_hold declares no optimistic quotes: {costs:?}");

    let both = [mount_stating("commission = { percent = 0.05 }\n"), dear];
    let refused = profile::paper_account_terms(&both, |_| true, false)
        .expect_err("different costs are refused");
    assert!(refused.contains("state different costs") && refused.contains("bybit"), "{refused}");
    profile::paper_account_terms(&both, |_| false, false)
        .expect("a live account's mounts may differ");
}

/// **Mounts on one PAPER account declare the same maker law in their files, unless the run part states it**: the
/// account's book fills a tagged limit by one law; a stated `[exchange.quotes]` is every mount's, and an account whose
/// files declare it is in the set the book reads.
#[test]
fn the_mounts_of_one_paper_account_declare_one_maker_law_unless_the_run_part_states_it() {
    let mut maker = mount_stating("");
    maker.spec.quotes_maker = true;
    let both = [maker, mount_stating("")];
    let refused = profile::paper_account_terms(&both, |_| true, false).expect_err("two laws");
    assert!(refused.contains("quotes_maker") && refused.contains("bybit"), "{refused}");
    profile::paper_account_terms(&both, |_| true, true).expect("a stated law is every mount's");
    let mut alone = mount_stating("");
    alone.spec.quotes_maker = true;
    let (_, optimistic) = profile::paper_account_terms(&[alone], |_| true, false)
        .expect("one mount agrees with itself");
    assert_eq!(optimistic.len(), 1, "its account fills tagged limits by the maker law");
}
