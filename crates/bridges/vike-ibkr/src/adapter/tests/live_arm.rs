//! The LIVE tier's arming rules: every rule holding arms it, and each refusal says which rule.

use super::*;
use vike_secrets::AccountRowsUnknown;

// ── the LIVE tier ───────────────────────────────────────────────────────────────────────────────
//
// It arms only for a `live` account whose `ACCOUNT` is stored, whose `account` table holds an
// ACTIVE ibkr/live row for the asking account, whose live gateway rows load and whose backend is
// `socket` (or `cpapi`, held). Anything else is paper with a named cause; a `demo` account never
// reaches it.

/// **THE ARMING CASE**: a `live` account, its `ACCOUNT` stored and its row active, the gateway is
/// socket → `Armed` at the LIVE tier, and NOT held below live. Its start binds `AccountTier::Live`,
/// announces the real-money warning once in the convention, connects on the LIVE tier's own gateway
/// rows, and — reconciliation ON — builds the SOCKET reconcile client on that same live config
/// (decision 0140: reconcile rides the exec's product, so the live tier gets one), never the cpapi
/// one.
#[test]
fn a_live_account_arms_the_live_tier_under_a_permitting_ceiling_with_an_active_row() {
    let mut fx =
        live_store(&AccountLabel::Default, vec![account_row(VENUE.word(), "live", None, true)]);
    fx.settings = live_gateway(&[("backend", "socket")]);
    assert_eq!(
        VenueAdapterIbkr.resolve(&fx.inputs(AccountTier::Live)),
        ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None },
        "socket live is the supported path and is not held below live"
    );
    let (tx, _rx) = vike_execution::event_channel(8);
    let properties =
        SymbolProperties { tick_size: 0.01, step_size: 1.0, min_qty: 1.0, ..Default::default() };
    let (out, events) = captured(|| {
        let mut req = fx.request(AccountTier::Live, "AAPL", &tx);
        req.reconcile_enabled = true;
        start_with(
            req,
            |config, symbol, _| {
                assert_eq!(config.tier, AccountTier::Live, "reconciles the LIVE tier's account");
                assert_eq!((config.port, config.backend), (4101, IbkrBackend::Socket));
                assert_eq!(symbol, "AAPL");
                Some(Box::new(ReconcileClientFake::default()))
            },
            |_, _, _| panic!("a socket live mount never builds a cpapi reconcile client"),
            |config, _| {
                assert_eq!(config.tier, AccountTier::Live, "connects on the LIVE tier's config");
                assert_eq!((config.port, config.backend), (4101, IbkrBackend::Socket));
                assert_eq!(config.account, SECRET, "the live account's own `ACCOUNT`");
                session(config, ExecutionClientInert)
            },
            |config, symbol| {
                assert_eq!(config.tier, AccountTier::Live);
                assert_eq!(symbol, "AAPL");
                Some(properties)
            },
        )
    });
    let VenueAdapterExecutionOutcome::Running(exec) = out.exec else {
        panic!("a connected live mount must be Live")
    };
    assert_eq!(exec.bound_tier, AccountTier::Live);
    assert_eq!(exec.grid, None, "the pre-fetch's grid feeds nothing");
    assert!(out.reconcile.is_some(), "the live tier keeps the reconcile client it built");
    assert!(out.identity.is_none());
    let announced: Vec<_> = events.iter().filter(|e| e.field("tier") == Some("live")).collect();
    assert_eq!(announced.len(), 1, "exactly one live announcement: {events:?}");
    let e = announced[0];
    assert_eq!(e.level, tracing::Level::WARN, "{e:?}");
    assert!(e.message.starts_with("⚠ REAL-MONEY: "), "the alert prefix: {}", e.message);
    assert_eq!((e.field("venue"), e.field("account")), (Some("ibkr"), Some("DEFAULT")), "{e:?}");
    assert!(
        // secret-absent: the planted `ACCOUNT` value never reaches a log line
        events.iter().all(|e| !format!("{e:?}").contains(SECRET)),
        "the live account number must not reach a line: {events:?}"
    );
    assert!(found_tier_events(&events).is_empty(), "nothing is refused or unused: {events:?}");
}

/// An account holding the gateway's login pair and NO `ACCOUNT` (the measured shape of a live ibkr row)
/// behind the given `account` rows, on the release's addresses.
fn login_only(rows: Vec<AccountRow>) -> AdapterFixture {
    let mut fx = AdapterFixture::new(&[("USERNAME", SECRET), ("PASSWORD", SECRET)]);
    fx.accounts = AccountDirectory::from_rows(AccountRows::Known(rows), None);
    fx.settings = seeded();
    fx
}

/// **The static arming check admits a socket account that holds the gateway's login and no `ACCOUNT`**,
/// at either tier: the account is learned at connect. Every other refusal stands: the Client Portal
/// backend still needs the field, and a deactivated live row is still the off switch.
#[test]
fn a_socket_account_holding_only_its_gateway_login_arms() {
    let active = || vec![account_row(VENUE.word(), "live", None, true)];
    let mut fx = login_only(active());
    assert_eq!(
        VenueAdapterIbkr.resolve(&fx.inputs(AccountTier::Live)),
        ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None },
        "the active row is the switch"
    );
    assert_eq!(
        VenueAdapterIbkr.resolve(&fx.inputs(AccountTier::Demo)),
        ArmingResolution::Armed {
            tier: AccountTier::Demo,
            held_below_live: Some(ArmingHeldBelowLive::DemoOnlyArm)
        }
    );
    fx.settings = live_gateway(&[("backend", "cpapi")]);
    assert_eq!(
        VenueAdapterIbkr.resolve(&fx.inputs(AccountTier::Live)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
        "cpapi needs the number"
    );
    let off = login_only(vec![account_row(VENUE.word(), "live", None, false)]);
    assert_eq!(
        VenueAdapterIbkr.resolve(&off.inputs(AccountTier::Live)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::LiveTierNotWired),
        "a deactivated row stays off"
    );
}

/// **The gateway names the account, and the start reports it as the venue's answer**: the connect is
/// asked with nothing stored, the grid and the reconcile client read the account the gateway's login
/// named, and the outcome's `BookConfirmed` carries it at the bound tier for the gatewayhub to park
/// (`vike-trader account confirm` folds it). No credential value reaches a line.
#[test]
fn an_account_that_stores_none_trades_and_reports_the_gateways_one() {
    const LEARNED: &str = "U1310001";
    let fx = login_only(vec![account_row(VENUE.word(), "live", None, true)]);
    let (tx, _rx) = vike_execution::event_channel(8);
    let (out, events) = captured(|| {
        let mut req = fx.request(AccountTier::Live, "AAPL", &tx);
        req.reconcile_enabled = true;
        start_with(
            req,
            |config, _, _| {
                assert_eq!(
                    config.account, LEARNED,
                    "the reconcile client reads the learned account"
                );
                Some(Box::new(ReconcileClientFake::default()))
            },
            |_, _, _| panic!("a socket live mount never builds a cpapi reconcile client"),
            |config, _| {
                assert_eq!(
                    (config.tier, config.account.as_str()),
                    (AccountTier::Live, ""),
                    "asks the gateway"
                );
                Ok((Box::new(ExecutionClientInert), LEARNED.to_string()))
            },
            |config, _| {
                assert_eq!(
                    config.account, LEARNED,
                    "the contract pre-fetch reads the learned account"
                );
                None
            },
        )
    });
    let VenueAdapterExecutionOutcome::Running(exec) = out.exec else {
        panic!("a connected live mount must be Live")
    };
    assert_eq!(exec.bound_tier, AccountTier::Live);
    assert!(out.reconcile.is_some());
    let identity = out.identity.expect("the learned account is reported");
    assert_eq!((identity.book.as_str(), identity.tier), (LEARNED, AccountTier::Live));
    assert!(identity.evidence.contains("managedAccounts"), "{}", identity.evidence);
    // secret-absent: the planted gateway login values never reach a log line
    assert!(events.iter().all(|e| !format!("{e:?}").contains(SECRET)), "{events:?}");
}

/// A LABELLED account arms from its OWN fields and its OWN `account` row, and a row of the default
/// account does not stand in for it.
#[test]
fn a_labelled_live_account_needs_its_own_active_row() {
    let who = named("LIVEALT");
    let fx = live_store(&who, vec![account_row(VENUE.word(), "live", Some("LIVEALT"), true)]);
    assert_eq!(
        VenueAdapterIbkr.resolve(&fx.inputs(AccountTier::Live)),
        ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None }
    );
    let wrong = live_store(&who, vec![account_row(VENUE.word(), "live", None, true)]);
    assert_eq!(
        VenueAdapterIbkr.resolve(&wrong.inputs(AccountTier::Live)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::LiveTierNotWired),
        "the DEFAULT account's active row is not the labelled account's"
    );
}

/// **The account's tier picks the arm, and a tier below `live` is the DEMO arm at the START too**:
/// every live rule holding — an active ibkr/live row for the label, live gateway rows that load — a
/// `demo` account's `ACCOUNT` connects on the DEMO tier's config (the demo address's port, never the
/// live row's), binds `AccountTier::Demo`, and says nothing about a live tier.
#[test]
fn a_demo_account_starts_the_demo_tier_whatever_the_live_rows_say() {
    let mut fx =
        live_store(&named("NOCEIL"), vec![account_row(VENUE.word(), "live", Some("NOCEIL"), true)]);
    fx.settings = live_gateway(&[("backend", "socket")]);
    let (tx, _rx) = vike_execution::event_channel(8);
    let (out, events) = captured(|| {
        start_with(
            fx.request(AccountTier::Demo, "AAPL", &tx),
            |_, _, _| None,
            |_, _, _| panic!("a socket mount never builds a cpapi reconcile client"),
            |config, _| {
                assert_eq!(config.tier, AccountTier::Demo, "connects on the DEMO tier's config");
                assert_eq!(config.port, 4102, "the live gateway row is another tier's");
                session(config, ExecutionClientInert)
            },
            |_, _| None,
        )
    });
    let VenueAdapterExecutionOutcome::Running(exec) = out.exec else {
        panic!("a connected demo mount")
    };
    assert_eq!(exec.bound_tier, AccountTier::Demo);
    assert!(found_tier_events(&events).is_empty(), "no live tier to speak of: {events:?}");
    assert!(
        events.iter().all(|e| e.field("tier") != Some("live")),
        "no line may claim the live tier mounted: {events:?}"
    );
}

/// A DEACTIVATED live row (`account.active` is the off switch), a table with NO such row, and a store
/// that cannot say at all (never read; no `account` table) each keep real money off — and each says
/// which, because "present and unused" is an error, not an absence.
#[test]
fn a_live_account_that_is_not_provably_active_stays_paper_and_says_why() {
    let who = named("INACTV");
    let mut unread = live_store(&who, vec![]);
    unread.accounts = AccountDirectory::unread();
    let mut no_table = live_store(&who, vec![]);
    no_table.accounts = AccountDirectory::from_rows(
        AccountRows::Unanswerable(AccountRowsUnknown::NoStore { db: "vike.db".into() }),
        None,
    );
    let cases: [(AdapterFixture, &str); 5] = [
        (
            live_store(&who, vec![account_row(VENUE.word(), "live", Some("INACTV"), false)]),
            "deactivated",
        ),
        (live_store(&who, vec![]), "no LIVE ibkr row"),
        (
            // Rows of OTHER venues, tiers and labels are not this account's.
            live_store(
                &who,
                vec![
                    account_row("binance", "live", Some("INACTV"), true),
                    account_row(VENUE.word(), "demo", Some("INACTV"), true),
                    account_row(VENUE.word(), "live", Some("OTHER"), true),
                ],
            ),
            "no LIVE ibkr row",
        ),
        (unread, "read no settings store"),
        (no_table, "no `account` table"),
    ];
    for (fx, needle) in &cases {
        assert_eq!(
            VenueAdapterIbkr.resolve(&fx.inputs(AccountTier::Live)),
            ArmingResolution::NotRunning(ArmingNotRunningCause::LiveTierNotWired),
            "{needle}"
        );
        says(&refused_start_says(fx, AccountTier::Live), needle);
    }
}
