//! A symbol quoted in another currency than the account's (decision 0183, phase 1) across a restart.

use super::*;
use vike_order_sessions::OrderSessions;

/// `symbol` quoted in GBP, `rate` account units per pound, asked at `as_of_ms` on the engine's clock.
fn priced(symbol: &str, rate: f64, as_of_ms: i64) -> SymbolAdmission {
    SymbolAdmission {
        quote_currency: vike_model::Asset::from_word("GBP"),
        quote_rate: Some(rate),
        rate_as_of_ms: Some(as_of_ms),
        ..admission(vike_execution::testing::account_key("bybit"), symbol)
    }
}

fn bare_engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    // The node tells an account that converts its currency at assembly; a foreign-quoted admission is
    // refused `account-currency-unset` until then.
    engine.set_account_currency("USD").expect("a currency code");
    engine
}

/// A source that prices every symbol it is asked for in GBP at `rate`, asked at `as_of_ms`.
struct Pricing {
    rate: f64,
    as_of_ms: i64,
}

impl SymbolAdmitter for Pricing {
    fn admission(
        &self,
        rk: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        Ok(SymbolAdmission { route_key: rk, ..priced(symbol, self.rate, self.as_of_ms) })
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(0.85))
    }
}

impl AccountReadiness for Pricing {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

/// **A restart keeps the rate row, and the boot renews it.** The journal restores a foreign-quoted symbol with
/// its currency and the rate it was last priced at (the engine's own restore); the symbol is a re-admission
/// target like any admitted one; the boot's pass re-reads the rate and the rebuilt engine takes the fresh one.
/// A boot that cannot reach the rate source leaves the old row, which the engine calls stale at 120 s: an
/// opening order is then denied (`quote-rate-stale`) and a reduce never is.
#[test]
fn a_restart_keeps_a_foreign_symbols_rate_row_and_the_boot_renews_it() {
    let mut live = bare_engine();
    live.now_ms = 1_000;
    assert!(!matches!(
        live.admit_symbol(&priced("EURGBP", 1.35, 1_000)),
        vike_execution::AdmitOutcome::Refused(_)
    ));
    let snap = live.snapshot_state();

    let mut rebuilt = bare_engine();
    rebuilt.restore_runtime_state(&snap);
    assert!(rebuilt.accepts_symbol_key("EURGBP".into()), "the restore put the admission back");
    assert_eq!(
        rebuilt.account.quote_currency_of("EURGBP".into()),
        vike_model::Asset::from_word("GBP"),
        "the currency survived"
    );
    assert_eq!(rebuilt.account.quote_rate_of("EURGBP".into()), 1.35, "and so did the rate row");

    // No rate source reachable: the old row stands, and goes stale after the engine's window.
    let window = vike_execution::DEFAULT_QUOTE_RATE_TTL_MS;
    assert_eq!(rebuilt.account.quote_leg("EURGBP".into(), 1_000 + window), (1.35, false));
    assert_eq!(rebuilt.account.quote_leg("EURGBP".into(), 1_000 + window + 1), (1.35, true));

    // The boot's pass: the symbol is a target and the re-admission carries a fresh rate.
    let wanted = targets(std::slice::from_ref(&snap));
    assert_eq!(wanted, vec![ReadmitTarget { flat: true, ..target("bybit", "EURGBP") }]);
    let mut sent = Vec::new();
    let done = readmit(
        &wanted,
        &Pricing { rate: 1.36, as_of_ms: 500_000 },
        &ReadmitPace::default(),
        |c| {
            sent.push(c);
        },
    );
    assert_eq!(done.sent, 1);
    rebuilt.now_ms = 500_000;
    for command in sent {
        let Command::AdmitSymbol(a) = command else { unreachable!() };
        assert!(
            !matches!(rebuilt.admit_symbol(&a), vike_execution::AdmitOutcome::Refused(_)),
            "{a:?}"
        );
    }
    assert_eq!(rebuilt.account.quote_rate_of("EURGBP".into()), 1.36);
    assert_eq!(rebuilt.account.quote_leg("EURGBP".into(), 500_000), (1.36, false), "fresh again");
}

/// **The same restart on a ctrader engine and a YEN pair**: the rate row is a FRACTION of a dollar (`1/150`,
/// never 150) and survives the journal restore bit for bit, so 100,000 units at 150 are still 100,000 dollars of
/// notional after the restart (not 15,000,000), and the boot's re-admission renews the row at the fresh
/// `1/150.10` the cTrader rate source states (`crate::quote_rate`'s orientation).
#[test]
fn a_ctrader_yen_pair_keeps_its_fractional_rate_row_across_a_restart() {
    let engine_at = || {
        let mut engine = Engine::new(
            Account::new(1.0, Venue::Ctrader, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            RecordingClient::<OrderSessions>::default(),
            Venue::Ctrader,
            "EURUSD",
        );
        engine.set_account_currency("USD").expect("a currency code");
        engine
    };
    let yen = |rate: f64, as_of_ms: i64| SymbolAdmission {
        quote_currency: vike_model::Asset::from_word("JPY"),
        quote_rate: Some(rate),
        rate_as_of_ms: Some(as_of_ms),
        ..admission(vike_execution::testing::account_key("ctrader"), "USDJPY")
    };
    let mut live = engine_at();
    live.now_ms = 1_000;
    assert!(!matches!(
        live.admit_symbol(&yen(1.0 / 150.0, 1_000)),
        vike_execution::AdmitOutcome::Refused(_)
    ));
    let snap = live.snapshot_state();

    let mut rebuilt = engine_at();
    rebuilt.restore_runtime_state(&snap);
    assert_eq!(
        rebuilt.account.quote_currency_of("USDJPY".into()),
        vike_model::Asset::from_word("JPY")
    );
    assert_eq!(
        rebuilt.account.quote_rate_of("USDJPY".into()).to_bits(),
        (1.0_f64 / 150.0).to_bits()
    );
    let notional =
        rebuilt.account.contract_value_of_key("USDJPY".into()).order_notional(100_000.0, 150.0);
    assert!((notional - 100_000.0).abs() < 1e-6, "{notional}: dollars, not 15,000,000 yen");

    let wanted = targets(std::slice::from_ref(&snap));
    assert_eq!(
        wanted,
        vec![ReadmitTarget {
            route_key: vike_execution::testing::account_key("ctrader"),
            symbol: "USDJPY".into(),
            flat: true,
        }]
    );
    struct Yen;
    impl SymbolAdmitter for Yen {
        fn admission(
            &self,
            rk: vike_model::accounts::account_keys::AccountRef,
            symbol: &str,
        ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
            Ok(SymbolAdmission {
                route_key: rk,
                quote_currency: vike_model::Asset::from_word("JPY"),
                quote_rate: Some(1.0 / 150.10),
                rate_as_of_ms: Some(500_000),
                ..admission(rk, symbol)
            })
        }
        fn price(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
            _: bool,
        ) -> Result<Option<f64>, String> {
            Ok(Some(150.1))
        }
    }

    impl AccountReadiness for Yen {
        fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
            0
        }
    }
    let mut sent = Vec::new();
    let done = readmit(&wanted, &Yen, &ReadmitPace::default(), |c| sent.push(c));
    assert_eq!(done.sent, 1);
    rebuilt.now_ms = 500_000;
    for command in sent {
        let Command::AdmitSymbol(a) = command else { unreachable!() };
        assert!(
            !matches!(rebuilt.admit_symbol(&a), vike_execution::AdmitOutcome::Refused(_)),
            "{a:?}"
        );
    }
    assert_eq!(
        rebuilt.account.quote_rate_of("USDJPY".into()).to_bits(),
        (1.0_f64 / 150.10).to_bits()
    );
    assert_eq!(
        rebuilt.account.quote_leg("USDJPY".into(), 500_000),
        (1.0 / 150.10, false),
        "fresh again"
    );
}
