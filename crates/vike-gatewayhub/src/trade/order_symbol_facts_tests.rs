//! **A kept fact is the one every order worked out, and a kept list that changed is asked again.** Over aster (a
//! `.P` venue whose two markets are metered apart; no other test of this crate holds its list, which is process-wide).

use vike_model::{Asset, Contract, ContractPerp, Instrument, Margining, Venue};

use super::*;

fn perp() -> Contract {
    Contract::Perp(ContractPerp {
        margining: Margining::Linear,
        settle: Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    })
}

/// What an order asked before the facts were kept.
fn asked_per_order(symbol: &str) -> (OrderBudget, Option<String>) {
    let market = market_of("aster", symbol);
    let key = Budget::key_of("aster", market, BudgetCeilingAxis::Orders);
    (OrderBudget { market, key }, vike_catalog::respelled_symbol("aster", symbol))
}

#[test]
fn a_kept_fact_is_the_per_order_one_and_a_changed_list_is_asked_again() {
    let spot = Instrument::new(Venue::Aster, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot);
    vike_catalog::hold_kept_list("aster", vec![spot.clone()]);
    let mut facts = OrderSymbolFacts::new("aster");
    let names = ["BTCUSDT", "btcusdt", "BTCUSDT.P", "ETHUSDT.P", "ethusdt.p", ""];
    for name in names {
        for _ in 0..2 {
            assert_eq!(
                (facts.budget(name.into()), facts.respelled(name.into())),
                asked_per_order(name),
                "{name}"
            );
        }
    }
    assert_eq!(facts.respelled("ethusdt.p".into()), None, "no row names it, so nothing judges it");
    let (perp_market, _) = asked_per_order("BTCUSDT.P");
    assert_eq!(perp_market.market, VenueRateLimitsMarket::Perp);
    assert_eq!(perp_market.key.map(|k| k.host), Some("perp"), "aster meters its perps apart");

    vike_catalog::hold_kept_list(
        "aster",
        vec![spot, Instrument::new(Venue::Aster, "ETHUSDT.P", "ETH", "USDT", perp())],
    );
    assert!(facts.respelled("ethusdt.p".into()).is_some(), "the changed list is asked again");
    for name in names {
        assert_eq!(
            (facts.budget(name.into()), facts.respelled(name.into())),
            asked_per_order(name),
            "{name}"
        );
    }
}

#[test]
fn a_venue_no_roster_word_names_counts_unmetered_and_is_judged_by_nothing() {
    let mut facts = OrderSymbolFacts::new("nosuchvenue");
    assert_eq!(facts.budget("BTCUSDT".into()).key, None);
    assert_eq!(facts.respelled("btcusdt".into()), None);
}
