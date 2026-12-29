//! The symbol's own margin rate (decision 0182's per-symbol twin): the leverage the daemon's commit
//! confirmed is restated as a SECOND admission, and only a confirmed figure sends one.

use super::*;

/// A source whose commit confirmed `figure` for every symbol, and which stamps nothing itself (its facts
/// were looked up before the commit, as the production source's first look is).
struct Confirming {
    figure: Option<f64>,
    /// The `admission` asks, so a test can say a source that confirmed nothing was not asked more.
    asks: AtomicUsize,
}

impl Confirming {
    fn new(figure: Option<f64>) -> Self {
        Confirming { figure, asks: AtomicUsize::new(0) }
    }
}

impl SymbolAdmitter for Confirming {
    fn admission(
        &self,
        rk: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        self.asks.fetch_add(1, SeqCst);
        Ok(admission(rk, symbol))
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(100.0))
    }
    fn confirmed_leverage(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Option<f64> {
        self.figure
    }
}

impl AccountReadiness for Confirming {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

fn admitted_rates(sent: &[Command]) -> Vec<(String, Option<f64>)> {
    sent.iter()
        .map(|c| match c {
            Command::AdmitSymbol(a) => (a.symbol.clone(), a.initial_margin_requirement),
            other => panic!("only admissions are sent here, got {other:?}"),
        })
        .collect()
}

/// **The boot restates a confirmed leverage**: the re-admission goes out as it always did, and a figure
/// the commit confirmed follows it as a second admission carrying `1 / figure`, which the rebuilt engine
/// writes to the symbol's own margin row (the engine-wide rate is untouched).
#[test]
fn the_boot_restates_the_leverage_the_commit_confirmed() {
    let mut sent = Vec::new();
    let done = readmit(
        &[target("bybit", "ETHUSDT")],
        &Confirming::new(Some(10.0)),
        &ReadmitPace::default(),
        |c| sent.push(c),
    );
    assert_eq!(done.sent, 1, "one re-admission, the second is a restatement of it");
    assert_eq!(
        admitted_rates(&sent),
        [("ETHUSDT".to_string(), None), ("ETHUSDT".to_string(), Some(0.1))],
        "the admission, then the same symbol at 1 / 10"
    );
    let mut rebuilt = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits { initial_margin_requirement: Some(1.0), ..RiskLimits::new() }),
        RecordingClient::<vike_order_sessions::OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    for command in sent {
        let Command::AdmitSymbol(a) = command else { unreachable!() };
        assert!(!matches!(rebuilt.admit_symbol(&a), vike_execution::AdmitOutcome::Refused(_)));
    }
    assert_eq!(
        rebuilt.gate.limits.initial_margin_for("ETHUSDT".into()),
        Some(0.1),
        "the symbol's own rate"
    );
    assert_eq!(
        rebuilt.gate.limits.initial_margin_for("BTCUSDT".into()),
        Some(1.0),
        "the mounted symbol keeps the engine's"
    );
}

/// **A source that confirmed nothing sends nothing more**: one admission per symbol, exactly the pass
/// that existed before the field, and a figure that is no leverage (below 1x, not a number) is no figure.
#[test]
fn nothing_confirmed_sends_one_admission_and_a_bad_figure_is_nothing() {
    for figure in [None, Some(0.5), Some(0.0), Some(-3.0), Some(f64::NAN), Some(f64::INFINITY)] {
        let mut sent = Vec::new();
        readmit(
            &[target("bybit", "ETHUSDT")],
            &Confirming::new(figure),
            &ReadmitPace::default(),
            |c| sent.push(c),
        );
        assert_eq!(admitted_rates(&sent), [("ETHUSDT".to_string(), None)], "figure {figure:?}");
    }
}

/// **A figure the admission already carries is not sent twice** (the facts source stamps the last
/// commit's figure on every answer, so a restated rate rides the first admission and the second would be
/// the same bytes), and a figure that DIFFERS is restated.
#[test]
fn a_figure_the_admission_already_states_is_not_restated_and_a_different_one_is() {
    struct Stamping(f64);
    impl SymbolAdmitter for Stamping {
        fn admission(
            &self,
            rk: vike_model::accounts::account_keys::AccountRef,
            symbol: &str,
        ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
            Ok(SymbolAdmission {
                initial_margin_requirement: Some(1.0 / 10.0),
                ..admission(rk, symbol)
            })
        }
        fn price(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
            _: bool,
        ) -> Result<Option<f64>, String> {
            Ok(Some(100.0))
        }
        fn confirmed_leverage(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
        ) -> Option<f64> {
            Some(self.0)
        }
    }

    impl AccountReadiness for Stamping {
        fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
            0
        }
    }
    let mut same = Vec::new();
    readmit(&[target("bybit", "ETHUSDT")], &Stamping(10.0), &ReadmitPace::default(), |c| {
        same.push(c)
    });
    assert_eq!(admitted_rates(&same), [("ETHUSDT".to_string(), Some(0.1))]);
    let mut changed = Vec::new();
    readmit(&[target("bybit", "ETHUSDT")], &Stamping(5.0), &ReadmitPace::default(), |c| {
        changed.push(c)
    });
    assert_eq!(
        admitted_rates(&changed),
        [("ETHUSDT".to_string(), Some(0.1)), ("ETHUSDT".to_string(), Some(0.2))],
        "the commit now confirms 5x: the engine's row is replaced"
    );
}

/// **The retry restates too**: a symbol the boot missed is admitted by the retry and then restated once
/// (the commit that followed its admission and the retry's own re-commit confirm the same figure), and a
/// symbol whose admission already went out (only its price missing) is restated against the facts the
/// source holds. A source that confirmed nothing is asked nothing extra.
#[test]
fn the_retry_restates_a_confirmed_leverage_once_and_asks_nothing_when_none_was_confirmed() {
    let mut sent = Vec::new();
    let facts = Confirming::new(Some(4.0));
    let left = retry_round(&[missed("ETHUSDT", false, 0)], &facts, |c| sent.push(c));
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(
        admitted_rates(&sent),
        [("ETHUSDT".to_string(), None), ("ETHUSDT".to_string(), Some(0.25))],
        "the admission, then the restatement: not one more for the re-commit"
    );

    let mut told_sent = Vec::new();
    let facts = Confirming::new(Some(4.0));
    retry_round(&[missed("ETHUSDT", true, 0)], &facts, |c| told_sent.push(c));
    assert_eq!(
        admitted_rates(&told_sent),
        [("ETHUSDT".to_string(), Some(0.25))],
        "a told symbol sends no admission of its own; the re-commit's figure is restated"
    );

    let quiet = Confirming::new(None);
    let mut quiet_sent = Vec::new();
    retry_round(&[missed("ETHUSDT", true, 0)], &quiet, |c| quiet_sent.push(c));
    assert!(quiet_sent.is_empty());
    assert_eq!(
        quiet.asks.load(SeqCst),
        0,
        "nothing confirmed, so the source is not asked for facts"
    );
}
