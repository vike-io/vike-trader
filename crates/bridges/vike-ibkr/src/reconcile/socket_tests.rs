//! The socket reconcile offline: the withheld cash figure, the stream reads' endings, and the refusals made before dialling.

use super::*;
use std::collections::VecDeque;

type Item = Option<Result<SubscriptionItem<u32>, ibapi::Error>>;

/// A scripted subscription: each call pops the next answer; an exhausted script is a close.
fn script(items: Vec<Item>) -> impl FnMut(Duration) -> Item {
    let mut q: VecDeque<Item> = items.into();
    move |_| q.pop_front().flatten()
}

fn data(v: u32) -> Item {
    Some(Ok(SubscriptionItem::Data(v)))
}

/// **The client withholds its own cash figure once the engine holds a stock in another currency** (the core is
/// venue-free and adopts a venue's balance for a foreign-quoted ledger; ibkr's figure is ONE currency's
/// `CashBalance` row of the mounted contract, and a foreign stock settles in its own currency's cash): off the
/// user names the engine admitted, a stock whose kept row is quoted in another currency than the mount's money
/// withholds; the mount's own money and the empty list do not; a name no kept row reads withholds (what it moves
/// is not known).
#[test]
fn a_stock_in_another_currency_withholds_the_cash_figure() {
    crate::testing::hold_operator_rows();
    let names = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert!(!holds_foreign_stock(&[], "USD"));
    assert!(!holds_foreign_stock(&names(&["AAPL", "MSFT", "BRK.B"]), "USD"));
    assert!(holds_foreign_stock(&names(&["AAPL", "SAP"]), "USD"));
    assert!(
        holds_foreign_stock(&names(&["AAPL"]), "EUR"),
        "the cash row is the MOUNT's money, whatever the account's base"
    );
    assert!(!holds_foreign_stock(&names(&["SAP"]), "eur"), "case does not matter");
    for unread in ["IBM", "AAPL.SMART.USD", ""] {
        assert!(holds_foreign_stock(&names(&[unread]), "USD"), "{unread:?} has no kept row");
    }
}

/// **A forex pair or a future withholds the cash figure too, in the mount's own money** (decision 0234): the
/// captured paper account's USD row fell by the whole notional of a EUR.USD buy while the account's `BASE` total
/// did not, so the one-currency figure would be a false `BalanceDrift` for as long as the pair is held. A pair
/// quoted in the mount's money (`EURUSD` on a USD mount) is the case a currency alone cannot see.
#[test]
fn a_forex_pair_or_a_future_withholds_the_cash_figure_in_the_mounts_own_money() {
    crate::testing::hold_operator_rows();
    let names = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    for held in ["EURUSD", "USDJPY", "ES_261218", "MES_261218"] {
        assert!(holds_foreign_stock(&names(&["AAPL", held]), "USD"), "{held}");
    }
}

/// **`fetch_balance`'s gate, driven** (review 2, MEDIUM-4: the test above touched only the helpers, so deleting the
/// `if` left every test green): with a stock in another currency admitted the figure is not reported AND the read
/// is never made; with an empty list, or only the mount's own money, the read is the answer; a failed read
/// stays a failure. The gate trusts the list it is handed, which is why the node does not ask a client for the
/// balance while it owes that client symbols (see the gatewayhub client's `told_symbols` tests). A withheld pass
/// runs `withheld` (the kept subscription keeps folding) and a served one never does.
#[test]
fn the_balance_gate_reads_nothing_once_a_foreign_stock_is_admitted() {
    crate::testing::hold_operator_rows();
    let names = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let reads = std::cell::Cell::new(0_u32);
    let withholds = std::cell::Cell::new(0_u32);
    let read = || {
        reads.set(reads.get() + 1);
        Ok(Some(25_000.0))
    };
    let withheld = || withholds.set(withholds.get() + 1);
    assert_eq!(
        balance_unless_foreign_stock(&names(&["AAPL", "SAP"]), "USD", read, withheld),
        Ok(None),
        "a foreign stock withholds the figure"
    );
    assert_eq!(reads.get(), 0, "...and nothing is read for it");
    assert_eq!(withholds.get(), 1, "...and the withhold hook ran");
    assert_eq!(balance_unless_foreign_stock(&[], "USD", read, withheld), Ok(Some(25_000.0)));
    assert_eq!(
        balance_unless_foreign_stock(&names(&["MSFT"]), "USD", read, withheld),
        Ok(Some(25_000.0)),
        "the mount's own money withholds nothing"
    );
    assert_eq!(reads.get(), 2);
    assert_eq!(withholds.get(), 1, "a served pass runs no withhold hook");
    assert_eq!(
        balance_unless_foreign_stock(
            &[],
            "USD",
            || Err("ibkr account summary: down".into()),
            withheld
        ),
        Err("ibkr account summary: down".to_string())
    );
    assert_eq!(withholds.get(), 1, "a failed read runs no withhold hook");
}

/// A close-ended stream (open orders, executions) that closes in time answers what it sent.
#[test]
fn a_close_ended_stream_that_closes_answers_its_rows() {
    let got = drain(script(vec![data(1), data(2)]), READ_DEADLINE, "t", EndsBy::Close, |_| false);
    assert_eq!(got, Ok(vec![1, 2]));
}

/// A marker-ended stream (positions, summary) stops AT its marker and drops it; a close before
/// the marker is a fault, not a short list.
#[test]
fn a_marker_ended_stream_needs_its_marker() {
    let got =
        drain(script(vec![data(1), data(0), data(9)]), READ_DEADLINE, "t", EndsBy::Marker, |v| {
            *v == 0
        });
    assert_eq!(got, Ok(vec![1]));
    let cut = drain(script(vec![data(1)]), READ_DEADLINE, "t", EndsBy::Marker, |v| *v == 0);
    assert_eq!(cut, Err(RefusalIbkrRead::CutBeforeMarker { what: "t".into() }));
}

/// An error mid-stream is the read's error; the rows before it are not reported.
#[test]
fn an_error_mid_stream_fails_the_read() {
    let got = drain(
        script(vec![data(1), Some(Err(ibapi::Error::InvalidArgument("scripted".into())))]),
        READ_DEADLINE,
        "t",
        EndsBy::Close,
        |_| false,
    );
    assert!(got.is_err());
}

/// A stream that never ends within the deadline is a timeout `Err`, for both end kinds: the
/// fake waits out the time it is given and answers nothing, exactly as `next_timeout` does.
#[test]
fn a_stream_that_never_ends_times_out() {
    for ends_by in [EndsBy::Close, EndsBy::Marker] {
        let got = drain(
            |t: Duration| -> Item {
                std::thread::sleep(t);
                None
            },
            Duration::from_millis(20),
            "t",
            ends_by,
            |_| false,
        );
        let err = got.unwrap_err();
        assert!(
            matches!(err, RefusalIbkrRead::NoEnd { .. } | RefusalIbkrRead::CutBeforeMarker { .. }),
            "{ends_by:?}: {err}"
        );
    }
}

/// A gateway that takes the connection and never answers: the reconcile connect returns a typed
/// `Connect` error within the bound (the factory then leaves reconcile unwired; the open goes on).
#[test]
fn the_reconcile_connect_gives_up_on_a_silent_gateway() {
    use crate::transport::socket::socket_tests::{QUICK, TEST_BOUND, silent_gateway};
    crate::testing::hold_operator_rows();
    let (_gateway, config) = silent_gateway();
    let began = Instant::now();
    let got = ReconcileClientIbkrSocket::connect_within(
        &config,
        "AAPL",
        TEST_BOUND,
        vike_order_sessions::test_support::table(),
    );
    assert!(matches!(got, Err(IbkrError::Connect(_))), "a silent gateway must not connect");
    assert!(began.elapsed() < QUICK, "waited {:?}", began.elapsed());
}

/// A cpapi config is refused before any socket is opened, and so is a recon client id equal to
/// the exec's (the port is dead, so a test that got past the guards would fail to connect).
#[test]
fn the_guards_refuse_before_dialling() {
    crate::testing::hold_operator_rows();
    let mut config = IbkrConfig {
        tier: vike_model::AccountTier::Demo,
        backend: IbkrBackend::Cpapi,
        host: "127.0.0.1".into(),
        port: 1,
        client_id: 1,
        account: "TEST".into(),
        cpapi_url: "https://127.0.0.1:1".into(),
        market_data_type: crate::config::MarketDataType::default(),
        data_client_id: 2,
        reconcile_client_id: 3,
        extended_hours: false,
    };
    let refused = |config: &IbkrConfig| match ReconcileClientIbkrSocket::connect(
        config,
        "AAPL",
        vike_order_sessions::test_support::table(),
    ) {
        Err(IbkrError::Unsupported(msg)) => msg,
        Err(e) => panic!("refused for the wrong reason: {e}"),
        Ok(_) => panic!("connected past a guard"),
    };
    assert!(refused(&config).contains("cpapi"));
    config.backend = IbkrBackend::Socket;
    config.reconcile_client_id = config.client_id;
    assert!(refused(&config).contains("the exec's"));
    config.reconcile_client_id = config.data_client_id;
    assert!(refused(&config).contains("the data connection's"));
}

/// The account check: a login managing the configured account passes; one that does not (a
/// wrong `ACCOUNT`, or a login holding another account) is refused, and the refusal names no
/// account number.
#[test]
fn the_configured_account_must_be_managed_by_the_login() {
    let managed = vec!["DU1111111".to_string(), " DU2222222 ".to_string()];
    assert!(require_managed_account(&managed, "DU2222222").is_ok(), "trimmed");
    let err = require_managed_account(&managed, "DU9999999").unwrap_err();
    assert_eq!(
        err,
        "the IB Gateway login does not manage the configured IBKR account (2 managed \
         account(s)); reconcile stays unwired rather than report another account's book",
        "a count, never an account number"
    );
    assert!(require_managed_account(&[], "DU1111111").is_err());
}

/// **A login that manages several accounts says so ONCE, in plain words, and a one-account login says nothing**:
/// the first is the only sign an operator gets that the IBKR balance is not adopted (the pass answers "not
/// reported" with no error). The line names how many accounts the login holds, never their numbers.
#[test]
fn a_multi_account_login_journals_one_plain_line() {
    use tracing::Level;
    use vike_log::capture::captured;

    let two = vec!["DU1111111".to_string(), "DU2222222".to_string()];
    let (under, events) = captured(|| ledger_account_for(&two, "DU1111111"));
    assert_eq!(under, "DU1111111");
    let said: Vec<_> = events.iter().filter(|e| e.level == Level::WARN).collect();
    assert_eq!(said.len(), 1, "{events:?}");
    let words = &said[0].message;
    assert!(words.contains("manages 2 accounts") && words.contains("NOT adopted"), "{words}");
    assert!(!words.contains("DU1111111") && !words.contains("DU2222222"), "{words}");

    let one = vec!["DU1111111".to_string()];
    let (under, events) = captured(|| ledger_account_for(&one, "DU1111111"));
    assert_eq!(under, "All");
    assert!(events.is_empty(), "{events:?}");
}

/// **`All` only when the one entry IS the account** (`ledger_account_for` is public and `require_managed_account` is
/// not its caller's only guard): a single other account is not `All`, and neither is an empty list; blanks around
/// the entry do not matter.
#[test]
fn all_is_the_stamp_only_when_the_one_managed_account_is_the_configured_one() {
    let held = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert_eq!(ledger_account_for(&held(&["DU9999999"]), "DU1111111"), "DU1111111");
    assert_eq!(ledger_account_for(&held(&[]), "DU1111111"), "DU1111111");
    assert_eq!(ledger_account_for(&held(&[" DU1111111 ", ""]), "DU1111111"), "All");
}

/// **The re-dial of the reconcile connection is paced** (A33): free before the first dial, a minute after one that
/// worked, and 1, 2, then 5 minutes (`crate::feed::price::redial::backoff`, the gateway's one table) after each failure in a row,
/// the schedule starting again from the first step once a dial works. Driven with a clock, no gateway.
#[test]
fn the_redial_waits_a_minute_after_a_good_one_and_backs_off_after_failures() {
    let t0 = Instant::now();
    let mut pace = Pace::default();
    assert_eq!(pace.due(t0), Ok(()), "never dialled: due now");

    pace.dialled(t0, true);
    assert_eq!(pace.due(t0 + REDIAL_GAP - Duration::from_secs(1)), Err(Duration::from_secs(1)));
    assert_eq!(pace.due(t0 + REDIAL_GAP), Ok(()), "a minute after a dial that worked");

    for (failures, wait) in [(1, 60), (2, 120), (3, 300), (4, 300), (5, 300)] {
        pace.dialled(t0, false);
        assert_eq!(pace.failures, failures);
        let wait = Duration::from_secs(wait);
        assert_eq!(pace.due(t0), Err(wait), "failure {failures}: not before {wait:?}");
        assert_eq!(pace.due(t0 + wait), Ok(()), "failure {failures}: due after {wait:?}");
    }

    pace.dialled(t0, true);
    assert_eq!(pace.failures, 0, "a dial that works clears the failures");
    pace.dialled(t0, false);
    assert_eq!(pace.due(t0), Err(Duration::from_secs(60)), "and the schedule starts over");
}

/// **The connect-time pair** (`connect_within` builds `LedgerBalance` from it): a login that does not manage the
/// account is an `Err` that names no number, a one-account login is `All`, a several-account one is the account's
/// own number.
#[test]
fn the_login_decides_the_ledger_stamp_or_refuses_the_account() {
    let held = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let err = login_ledger_account(&held(&["DU2222222"]), "DU1111111").unwrap_err();
    assert_eq!(
        err,
        "the IB Gateway login does not manage the configured IBKR account (1 managed \
         account(s)); reconcile stays unwired rather than report another account's book",
        "a count, never an account number"
    );
    assert!(login_ledger_account(&[], "DU1111111").is_err());
    assert_eq!(login_ledger_account(&held(&["DU1111111"]), "DU1111111"), Ok("All".to_string()));
    assert_eq!(
        login_ledger_account(&held(&["DU1111111", "DU2222222"]), "DU1111111"),
        Ok("DU1111111".to_string())
    );
}
