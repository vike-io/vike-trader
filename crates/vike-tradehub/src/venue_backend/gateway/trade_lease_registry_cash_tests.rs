//! **A symbol admitted at runtime on a CASH account is `Cash`** (decision 0338): every reader of the registry's facts
//! (the door's look-up and its cached answer, the boot re-admission and the refresh timer, all through
//! `TradeLeaseRegistry::with_account_terms`) lays the ACCOUNT's mode over the venue's, margins the symbol at no less
//! than 1x, and refuses a perpetual or a dated future in words. A margin account's admission is the venue's, as before.

use super::*;
use vike_execution::testing::account_key;
use vike_model::MarginMode::Cash;

/// A registry whose keyless look-up answers every symbol of every account (as it does a `paper` account's), with
/// `cash` the boot's cash accounts.
fn registry(cash: &'static [&'static str]) -> TradeLeaseRegistry {
    let facts = TradeLeaseRegistry::default();
    facts.bind_keyless_facts(|_, _| {
        Some(Ok(vike_model::SymbolProperties {
            tick_size: 0.01,
            step_size: 1.0,
            min_qty: 1.0,
            ..Default::default()
        }))
    });
    facts.bind_cash_accounts(move |route_key| cash.iter().any(|k| account_key(k) == route_key));
    facts
}

/// The venue's answer for MSFT on `route_key`, stating `initial_margin` and no mode.
fn msft(route_key: AccountRef, initial_margin: Option<f64>) -> SymbolAdmission {
    SymbolAdmission {
        initial_margin_requirement: initial_margin,
        release: false,
        ..SymbolAdmission::releasing(route_key, "MSFT")
    }
}

/// **A second ticker on a cash alpaca account is admitted `Cash` at 1x**, at the look-up and from the cached answer
/// alike; the margin account beside it keeps the venue's answer (no mode, its rate).
#[test]
fn a_second_ticker_on_a_cash_account_is_admitted_cash_at_1x() {
    let facts = registry(&["alpaca"]);
    for asked in ["the look-up", "the cached answer"] {
        let admission =
            SymbolAdmitter::admission(&facts, account_key("alpaca"), "MSFT").expect("a stock");
        assert_eq!(admission.margin_mode, Some(Cash), "{asked}");
        let margin =
            SymbolAdmitter::admission(&facts, account_key("alpaca#ALT"), "MSFT").expect("a stock");
        assert_eq!(margin.margin_mode, None, "{asked}: a margin account's is the venue's");
    }
    let cash = facts.with_account_terms(msft(account_key("alpaca"), Some(0.25))).expect("a stock");
    assert_eq!(cash.initial_margin_requirement, Some(1.0), "a cash account borrows nothing");
    let margin =
        facts.with_account_terms(msft(account_key("alpaca#ALT"), Some(0.25))).expect("a stock");
    assert_eq!(margin.initial_margin_requirement, Some(0.25), "the venue's rate, as before");
}

/// **A perpetual or a dated future admitted at runtime on a cash account is refused in words**; the spot pair beside
/// it is admitted `Cash`, and a margin account admits the perpetual as before.
#[test]
fn a_future_or_a_perpetual_on_a_cash_account_is_not_admitted() {
    let facts = registry(&["binance"]);
    for symbol in ["BTCUSDT_261225", "BTCUSDT.P"] {
        let why = SymbolAdmitter::admission(&facts, account_key("binance"), symbol)
            .expect_err("a cash account holds no derivative");
        assert!(
            why.text().contains("[tradehub.symbol.cash_account_derivative]")
                && why.text().contains("NOT admitted"),
            "{symbol}: {}",
            why.text()
        );
        let margin = SymbolAdmitter::admission(&facts, account_key("binance#ALT"), symbol)
            .expect("a margin account trades it");
        assert_eq!(margin.margin_mode, None, "{symbol}");
    }
    let spot = SymbolAdmitter::admission(&facts, account_key("binance"), "BTCUSDT").expect("spot");
    assert_eq!(spot.margin_mode, Some(Cash));
}

/// **A hot start's rows outrank the boot's** (an account made cash, or made a margin account again, and restarted
/// in the running node): the engine that runs is judged, as the exposure ceiling is.
#[test]
fn a_hot_start_decides_whether_the_running_engine_is_a_cash_accounts() {
    let facts = registry(&["alpaca"]);
    facts.engine_cash_account(account_key("alpaca"), false);
    let admission = facts.with_account_terms(msft(account_key("alpaca"), None));
    assert_eq!(admission.expect("a stock").margin_mode, None, "restarted as a margin account");
    facts.engine_cash_account(account_key("alpaca#ALT"), true);
    let admission = facts.with_account_terms(msft(account_key("alpaca#ALT"), None));
    assert_eq!(admission.expect("a stock").margin_mode, Some(Cash), "restarted as a cash account");
}

/// **The rows say cash only through an ACTIVE row stating `Cash`**: an inactive one, a `Cross` one, none, and rows
/// that were not read say nothing.
#[test]
fn the_rows_state_a_cash_account_by_an_active_cash_row() {
    let rows = |margin_mode, active| {
        let row = vike_secrets::AccountRow {
            margin_mode,
            ..vike_secrets::account_row(1, "alpaca", vike_model::AccountTier::Live, None, active)
        };
        vike_tradehub_core::AdapterPolicy::default().with_account_row(row).accounts
    };
    let key = account_key("alpaca");
    assert!(rows_state_cash(&rows(Some(Cash), true), key));
    assert!(!rows_state_cash(&rows(Some(Cash), false), key), "inactive");
    assert!(!rows_state_cash(&rows(Some(vike_model::MarginMode::Cross), true), key));
    assert!(!rows_state_cash(&rows(None, true), key));
    assert!(!rows_state_cash(&AccountDirectory::unread(), key), "unread");
    assert!(
        !rows_state_cash(&rows(Some(Cash), true), account_key("alpaca#ALT")),
        "another account"
    );
}
