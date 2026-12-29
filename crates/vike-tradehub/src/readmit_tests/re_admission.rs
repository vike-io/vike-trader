//! The re-admission: every answerable target is re-sent into the engine the run had; a timed-out look admits nothing.

use super::*;
use vike_order_sessions::OrderSessions;

#[test]
fn every_answerable_target_is_re_sent_and_the_rest_are_reported() {
    let mut sent = Vec::new();
    let done = readmit(
        &[target("bybit", "ETHUSDT"), target("bybit", "DELISTEDUSDT")],
        &Facts,
        &ReadmitPace::default(),
        |c| sent.push(c),
    );
    assert_eq!(done.sent, 1);
    assert_eq!(done.failed.len(), 1);
    assert!(done.failed[0].2.contains("no instrument DELISTEDUSDT"), "{:?}", done.failed);
    assert!(matches!(&sent[..], [Command::AdmitSymbol(a)] if a.symbol == "ETHUSDT"));
}

/// The point of it: an engine rebuilt from the journal and sent the re-admission is the engine the
/// run had (same admitted symbol, same grid, so the same `state_hash`).
#[test]
fn the_re_admitted_engine_is_the_engine_the_run_had() {
    let live = restored_engine();
    let snap = live.snapshot_state();
    // The REAL boot: a freshly mounted engine (knowing nothing of ETH) takes the journal's state back.
    let mut rebuilt = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    rebuilt.restore_runtime_state(&snap);
    assert!(rebuilt.accepts_symbol_key("ETHUSDT".into()), "the restore put the admission back");
    let mut sent = Vec::new();
    readmit(&targets(&[snap]), &Facts, &ReadmitPace::default(), |c| sent.push(c));
    for command in sent {
        let Command::AdmitSymbol(a) = command else { unreachable!() };
        rebuilt.admit_symbol(&a);
    }
    // The admitted state is what must agree (the order registry is a CANDIDATE list at boot, not
    // restored, so the whole-engine hash is not comparable).
    let (got, live) = (rebuilt.snapshot_state(), live.snapshot_state());
    assert_eq!(got.extra_symbols, live.extra_symbols);
    assert_eq!(got.limits.symbol_rows.grids(), live.limits.symbol_rows.grids());
    assert_eq!((got.account.mult, got.account.inverse), (live.account.mult, live.account.inverse));
}

/// A facts source whose gatewayhub never answered within the boot bound (`TradeLeaseRegistry::begin_boot`).
struct TimedOut;

impl SymbolAdmitter for TimedOut {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        Err(SymbolPropertiesRequestError::Unavailable(format!(
            "gatewayhub: no answer within 60s for `{symbol}` of {route_key}"
        )))
    }

    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Err("never asked: a symbol that was not admitted has no price subscription".into())
    }

    fn admitted(&self, _: vike_model::accounts::account_keys::AccountRef, symbol: &str) {
        panic!("a symbol whose facts timed out is not admitted: {symbol}");
    }
}

impl AccountReadiness for TimedOut {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

/// **A timed-out look admits nothing and drops nothing.** The symbol lands in `failed` (fail closed: no
/// `AdmitSymbol`, no `admitted`, so the daemon's reconcile client is not told it and the restore planner
/// HOLDS its orders), and the engine the journal restored keeps the admission and the grid row it had
/// (what the journal restored on the symbol stays known to the engine, never silently dropped).
#[test]
fn a_timed_out_look_admits_nothing_and_the_restored_symbol_stays_as_the_journal_left_it() {
    let snap = restored();
    let mut rebuilt = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    rebuilt.restore_runtime_state(&snap);
    let mut sent = Vec::new();
    let done =
        readmit(&targets(std::slice::from_ref(&snap)), &TimedOut, &ReadmitPace::default(), |c| {
            sent.push(c)
        });
    assert!(sent.is_empty(), "no admission is sent for a symbol whose facts did not come");
    assert_eq!((done.sent, done.admitted.len()), (0, 0));
    assert_eq!(done.failed.len(), 1, "{:?}", done.failed);
    assert_eq!(
        (done.failed[0].0, done.failed[0].1.as_str()),
        (vike_execution::testing::account_key("bybit"), "ETHUSDT")
    );
    assert!(done.failed[0].2.contains("no answer within"), "{:?}", done.failed);

    let after = rebuilt.snapshot_state();
    assert!(rebuilt.accepts_symbol_key("ETHUSDT".into()), "the restored admission stays");
    assert_eq!(after.extra_symbols, snap.extra_symbols);
    assert_eq!(after.limits.symbol_rows.grids(), snap.limits.symbol_rows.grids());
}
