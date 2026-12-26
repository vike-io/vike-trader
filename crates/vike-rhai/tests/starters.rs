//! The library's STARTERS on this crate's engine: the `.rhai` files of the checkout's `strategies/` whose header
//! says `starter = true` (`vike_strategy::file::scan::starters`, the one list every template surface reads). Each
//! compiles, declares its knobs and sizes by a share of the equity; whether each TRADES through a run is
//! `crates/vike-backtesthub/tests/templates_execute.rs`, and on the simulator `strategy_object.rs`'s
//! `every_starter_trades_on_the_simulator`.
//!
//! ⚠ **The two SMA crosses are LONG-ONLY since 2026-11-12** (owner ruling: a shipped starter trades on spot out of
//! the box), and **every starter sizes an entry as a SHARE OF THE EQUITY since 2026-11-16** (owner ruling): the
//! strategy's size, `[params.size]` `{ percent_of_equity = 10 }` in its header since sdk-17, never a fixed coin quantity.

use std::path::Path;

use vike_model::strategy::OrderBrokerMock;
use vike_rhai::{RhaiStrategy, discover_params};

/// The starters of this checkout's library, `(path under the library, text)`; never none.
pub(crate) fn checkout_starters() -> Vec<(String, String)> {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let found = vike_strategy::file::scan::starters(&library);
    assert!(!found.is_empty(), "{} holds no file marked `starter = true`", library.display());
    found
}

/// Each starter compiles and declares tunable knobs. ⚠ The WEAK half of the contract: compiling proves nothing about
/// whether a starter trades, because rhai resolves a registered name when its line RUNS and every call a starter
/// makes sits inside `fn on_bar(strategy)`, which the compile path's one top-level pass never enters.
#[test]
fn every_starter_compiles_and_is_parameterized() {
    for (name, src) in checkout_starters() {
        assert!(RhaiStrategy::compile(&src).is_ok(), "starter {name} must compile");
        assert!(!discover_params(&src).unwrap().is_empty(), "starter {name} must expose param()s");
    }
}

/// Every starter's header declares exactly the knobs its script reads (`param()` at the top level), in that order:
/// a key the header does not declare is refused at load, and one it declares but the script never reads is a knob
/// that does nothing. The lab's param gates drive Rust files only, so this is the starters' half. The trade size,
/// `[params.size]`, is no `param()` knob (the host hands it to every entry that states none), and every starter
/// declares it.
#[test]
fn every_starter_declares_exactly_the_knobs_it_reads() {
    for (name, src) in checkout_starters() {
        let header = vike_strategy::file::StrategyFileHeader::parse(&src)
            .unwrap_or_else(|e| panic!("{name}'s header: {e}"));
        assert!(header.param("size").is_some(), "{name} declares no `[params.size]`");
        let declared: Vec<&str> =
            header.params.iter().map(|(key, _)| key.as_str()).filter(|k| *k != "size").collect();
        let read: Vec<String> = discover_params(&src).unwrap().into_iter().map(|p| p.0).collect();
        assert_eq!(declared, read, "{name}'s header and its param() calls disagree");
    }
}

/// Every starter sizes what it opens as its size (10% of the equity by default) at the bar's close, never a
/// fixed quantity: on a flat inert book of 10,000 every order it places, every leg of a group and every modified
/// quantity over a rising then falling wave is 1,000 worth at that close.
#[test]
fn every_starter_sizes_by_a_share_of_the_equity() {
    use vike_marketdata::Bar;
    use vike_model::Strategy;
    for (name, src) in checkout_starters() {
        let mut strat = RhaiStrategy::compile(&src).unwrap();
        let mut broker = OrderBrokerMock { equity: 10_000.0, ..OrderBrokerMock::default() };
        let mut sized = 0;
        for i in 0..80_i64 {
            let k = i % 40;
            let close = 100.0 + (if k < 20 { k } else { 40 - k }) as f64;
            let bar = Bar::ohlcv(60_000 * (i + 1), close, close + 1.0, close - 1.0, close, 1.0);
            broker.price = close;
            let seen = (broker.placed.len(), broker.groups.len(), broker.modified.len());
            strat.on_bar(&mut broker, &bar);
            // 10% of the equity at this close (the order layer's law, `vike_model::share_quantity`)
            let want = 10_000.0 * 10.0 / 100.0 / close;
            let placed = broker.placed[seen.0..].iter().map(|p| p.3);
            let legs = broker.groups[seen.1..].iter().flatten().map(|(_, leg)| leg.qty);
            let modified = broker.modified[seen.2..].iter().filter_map(|m| m.1);
            for qty in placed.chain(legs).chain(modified) {
                assert!(
                    (qty - want).abs() <= 1e-12 * want,
                    "{name} sized {qty} at {close}, not 10% of the equity ({want})"
                );
                sized += 1;
            }
        }
        assert!(sized > 0, "{name} placed nothing over the wave");
    }
}
