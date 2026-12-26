//! [`coin_seed_capped_equity`], the coin ledger's sizing cap (decision 0258): an adopted wallet sizes from the seed
//! plus the engine's own PnL, and a delta balance keeps its equity without its wallet figure being asked. An engine
//! with no rate (no coin ledger) never reaches the rule: `Engine::cap_at_coin_seed` returns its equity first.

use super::*;

/// The owner's 11-15 example at 64 000 USD a coin (1000 USD is 0.015625 BTC, exact): a 100 BTC wallet with a 1000 USD
/// seed sizes from 1000, before and after the seed is held in coin, and its own PnL adds to that.
#[test]
fn an_adopted_coin_wallet_sizes_from_its_seed_plus_its_own_pnl() {
    let wallet = 100.0 * 64_000.0;
    let rows = [
        ((wallet, None, 100.0), 1_000.0_f64), // the seed not converted yet
        ((wallet, Some(0.015_625), 100.0), 1_000.0), // the seed held in coin
        ((100.5 * 64_000.0, None, 100.0), 33_000.0), // 0.5 BTC of its own realized on top
    ];
    for ((equity, coin_seed, beyond), capped) in rows {
        let got = coin_seed_capped_equity(equity, 64_000.0, true, 1_000.0, coin_seed, || beyond);
        assert_eq!(got.to_bits(), capped.to_bits(), "{equity} {coin_seed:?} {beyond}: {got}");
    }
}

/// A delta balance keeps the equity verbatim and asks no wallet figure; an adopted wallet below the seed plus own PnL
/// keeps it too.
#[test]
fn a_delta_balance_and_a_wallet_under_the_cap_keep_their_equity() {
    let unasked = || -> f64 { panic!("the wallet figure is asked only of an adopted coin wallet") };
    assert_eq!(
        coin_seed_capped_equity(6.4e6, 64_000.0, false, 1_000.0, None, unasked).to_bits(),
        6.4e6_f64.to_bits(),
        "a delta balance"
    );
    assert_eq!(
        coin_seed_capped_equity(640.0, 64_000.0, true, 1_000.0, None, || 0.01).to_bits(),
        640.0_f64.to_bits(),
        "a wallet under the cap"
    );
}
