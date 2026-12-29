//! hyperliquid: a case-sensitive coin, and a start with the journal off

use super::*;

/// What the journal restores after a run that traded `kPEPE` on a `BTC` hyperliquid engine.
fn restored_hyperliquid() -> vike_execution::EngineSnapshot {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Hyperliquid, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<vike_order_sessions::OrderSessions>::default(),
        Venue::Hyperliquid,
        "BTC",
    );
    engine.admit_symbol(&admission(vike_execution::testing::account_key("hyperliquid"), "kPEPE"));
    // As `restored_engine` above: an admitted symbol with no mark takes no opening order.
    engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Hyperliquid, "kPEPE"),
        100.0,
        1,
    );
    let mut order = limit("foreign", "kPEPE");
    order.venue = vike_model::Venue::Hyperliquid;
    engine.submit_order(&order, 1_000, &mut EventBusOutbox::default());
    engine.snapshot_state()
}

/// **The boot re-admission keeps a coin's case**: `kPEPE` is re-asked as `kPEPE`, never `KPEPE`, so
/// a restart finds the instrument row it admitted from.
#[test]
fn a_restored_hyperliquid_coin_is_re_admitted_in_the_case_the_venue_lists_it() {
    let got = targets(&[restored_hyperliquid()]);
    assert_eq!(
        got,
        vec![ReadmitTarget {
            route_key: vike_execution::testing::account_key("hyperliquid"),
            symbol: "kPEPE".into(),
            flat: false,
        }]
    );
    struct Venue;
    impl SymbolAdmitter for Venue {
        fn admission(
            &self,
            rk: vike_model::accounts::account_keys::AccountRef,
            symbol: &str,
        ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
            let venue = rk.venue.word();
            if symbol == "kPEPE" {
                Ok(admission(rk, symbol))
            } else {
                Err(SymbolPropertiesRequestError::Daemon(SymbolPropertiesRefusal {
                    code: SymbolPropertiesRefusalCode::NoInstrument,
                    reason: format!(
                        "{venue}: no instrument {symbol} in the venue's instrument list"
                    ),
                    refusal_id: None,
                }))
            }
        }
        fn price(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
            _: bool,
        ) -> Result<Option<f64>, String> {
            Ok(None)
        }
    }

    impl AccountReadiness for Venue {
        fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
            0
        }
    }
    let mut sent = Vec::new();
    let done = readmit(&got, &Venue, &ReadmitPace::default(), |c| sent.push(c));
    assert_eq!((done.sent, done.failed.len()), (1, 0));
    assert!(matches!(&sent[..], [Command::AdmitSymbol(a)] if a.symbol == "kPEPE"));
}

/// **With the journal off (the the CI box default) there is nothing restored, so nothing is asked and
/// nothing sent**: no engine, no target, no facts lookup. A foreign position the venue holds is the
/// reconcile pass's to report; closing it is a reduce-only order, which the door admits first.
#[test]
fn with_no_journal_nothing_is_re_admitted_and_nothing_is_asked() {
    assert!(targets(&[]).is_empty());
    struct Asked(std::sync::atomic::AtomicUsize);
    impl SymbolAdmitter for Asked {
        fn admission(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
        ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(SymbolPropertiesRequestError::Refused("asked".into()))
        }
        fn price(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
            _: bool,
        ) -> Result<Option<f64>, String> {
            Ok(None)
        }
    }

    impl AccountReadiness for Asked {
        fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
            0
        }
    }
    let asked = Asked(Default::default());
    let mut sent = 0;
    let done = readmit(&targets(&[]), &asked, &ReadmitPace::default(), |_| sent += 1);
    assert_eq!((done, sent), (ReadmitOutcome::default(), 0));
    assert_eq!(asked.0.load(std::sync::atomic::Ordering::SeqCst), 0);
}
