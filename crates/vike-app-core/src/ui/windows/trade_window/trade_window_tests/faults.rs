//! Fix round 1: a stopped core, a halted account, an account the server does not run.

use super::*;

// ---- fix round 1: a stopped core, a halted account, an account the server does not run ----

/// I-2: a core that faulted while publishing leaves a snapshot with NO blocks and its fault.
/// The window says the server stopped, never "Waiting for the node.", and trades nothing.
#[test]
fn a_faulted_empty_snapshot_says_the_server_stopped() {
    let mut snapshot =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snapshot.fault = Some("panic during snapshot publish".into());
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    assert!(!p.tradable);
    let (kind, text) = p.status.expect("the fault is on the strip");
    assert_eq!(kind, TradeWindowStatusLineKind::Error);
    assert!(text.contains("panic during snapshot publish"), "{text}");
    assert_ne!(text, WAITING_FOR_NODE);
}

/// I-2: a core in safe state keeps publishing its blocks. Every window on it trades nothing and
/// says why, ahead of any order status, and its matches are all view only.
#[test]
fn a_faulted_core_with_blocks_trades_nothing_and_says_why() {
    let mut snapshot = two_accounts();
    snapshot.fault = Some("handler panicked".into());
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "BTC");
    let filled = (TradeWindowStatusLineKind::Ok, "Buy 1 limit · FILLED".to_string());
    let src = TradeWindowSources {
        status: Some(&filled),
        ..sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT"))
    };
    let p = trade_window_parts(&src);
    assert!(!p.tradable, "the core halts every order");
    let (kind, text) = p.status.expect("the fault is on the strip");
    assert_eq!(kind, TradeWindowStatusLineKind::Error);
    assert!(text.contains("handler panicked"), "{text}");
}

/// I-2: an account whose engine is HALTED trades nothing from its window and says so; the
/// other account of the same venue is unaffected. A REDUCING one still trades, and says it takes
/// only orders that reduce its position.
#[test]
fn a_halted_account_trades_nothing_and_a_reducing_one_says_so() {
    let mut snapshot = two_accounts();
    snapshot.portfolio.venues[1].trading_state = vike_model::TradingState::Halted;
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let at = |account| {
        trade_window_parts(&sources(&snapshot, None, &cat, ("binance", account, "BTCUSDT")))
    };
    let sub = at(Some("SUB"));
    assert!(!sub.tradable);
    let (kind, text) = sub.status.expect("the halt is on the strip");
    assert_eq!(kind, TradeWindowStatusLineKind::Error);
    assert!(text.contains("halted"), "{text}");
    assert!(at(None).tradable, "the default account still trades");

    snapshot.portfolio.venues[1].trading_state = vike_model::TradingState::Reducing;
    let sub =
        trade_window_parts(&sources(&snapshot, None, &cat, ("binance", Some("SUB"), "BTCUSDT")));
    assert!(sub.tradable, "a reducing account still closes and reduces");
    let (kind, text) = sub.status.expect("the strip says what it takes");
    assert_eq!(kind, TradeWindowStatusLineKind::Info);
    assert!(text.contains("reduce"), "{text}");
}

/// ⚠ **The window gates and words on the node's FOLDED status** (decision 0305, step G): a venue link
/// down halts the account although its engine's own state is `Active`, the strip says the typed cause
/// and since when, then what the window does at that same state (never "reduce" beside "Halted"); a
/// folded `Reducing` still trades and says its cause; a node that sends no status keeps today's line.
#[test]
fn the_window_gates_and_words_on_the_folded_status_and_an_older_node_on_the_state_alone() {
    use vike_model::{TradingStatus, TradingStatusCause as C};
    // 2026-11-25 10:03 UTC.
    let at = 1_795_600_980_000;
    let mut snapshot = two_accounts();
    // Whether the SUB window trades, and its strip's line, owned (the parts borrow the catalog).
    let sub = |snapshot: &CoreSnapshot| {
        let cat = synced(&btc_catalog(), snapshot, "binance", "BTCUSDT", "");
        let p =
            trade_window_parts(&sources(snapshot, None, &cat, ("binance", Some("SUB"), "BTCUSDT")));
        (p.tradable, p.status.map(|(kind, text)| (kind, text.into_owned())))
    };
    let status = |state, cause| {
        TradingStatus::new(
            vike_model::accounts::account_keys::AccountRef::from_word("binance#SUB").ok(),
            state,
            cause,
            at,
        )
    };
    for own in [TradingState::Active, TradingState::Reducing] {
        snapshot.portfolio.venues[1].trading_state = own;
        snapshot.portfolio.venues[1].trading_status =
            status(TradingState::Halted, C::VenueLinkDown);
        let (tradable, line) = sub(&snapshot);
        assert!(!tradable, "{own:?}: a folded Halted takes no order");
        assert_eq!(
            line,
            Some((
                TradeWindowStatusLineKind::Error,
                "Halted: venue link down since 2026-11-25 10:03. It lifts by itself. This window \
                 sends nothing."
                    .to_string()
            )),
            "{own:?}"
        );
    }
    snapshot.portfolio.venues[1].trading_state = TradingState::Active;
    snapshot.portfolio.venues[1].trading_status =
        status(TradingState::Reducing, C::AwaitingReconcile);
    let (tradable, line) = sub(&snapshot);
    assert!(tradable, "a folded Reducing still closes and reduces");
    assert_eq!(
        line,
        Some((
            TradeWindowStatusLineKind::Info,
            format!(
                "Reducing: awaiting reconcile since 2026-11-25 10:03. It lifts by itself. \
                 {REDUCING_WHY}"
            )
        ))
    );
    // An older node: no status, the engine's own state and today's words.
    snapshot.portfolio.venues[1].trading_status = None;
    snapshot.portfolio.venues[1].trading_state = TradingState::Halted;
    assert_eq!(sub(&snapshot).1.map(|(_, t)| t), Some(HALTED_WHY.to_string()));
    snapshot.portfolio.venues[1].trading_state = TradingState::Reducing;
    assert_eq!(sub(&snapshot).1.map(|(_, t)| t), Some(REDUCING_WHY.to_string()));
}

/// M-1: no primary block, no seed — the window waits rather than folding "unknown" into the
/// default account.
#[test]
fn a_snapshot_with_no_primary_block_seeds_nothing() {
    assert_eq!(
        seed(
            &CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table()),
            None
        ),
        None
    );
}

/// M-1: a window left on an account the server does not run says so on the strip.
#[test]
fn a_window_on_an_account_the_server_does_not_run_says_so() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "bybit", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("bybit", None, "BTCUSDT")));
    assert!(!p.tradable);
    assert_eq!(p.status, Some((TradeWindowStatusLineKind::Info, Cow::Borrowed(NOT_RUNNING_WHY))));
}

/// M-2: a row's account is a ROUTING answer (picking it addresses orders), so it is read from
/// the block's route key. A block whose label did not survive the wire offers no row: as
/// "main" it would route to the default account.
#[test]
fn a_block_with_a_malformed_label_offers_no_row() {
    let mut snapshot = two_accounts();
    snapshot.portfolio.venues.push(VenueBlock {
        venue: vike_model::Venue::Binance,
        account: None,
        route_key: vike_execution::testing::account_key("binance#SUB1"),
        symbol: "BTCUSDT".into(),
        tier: Some(AccountTier::Live),
        ..Default::default()
    });
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let dir = two_accounts_directory();
    for dir in [None, Some(&dir)] {
        let p = trade_window_parts(&sources(&snapshot, dir, &cat, ("binance", None, "BTCUSDT")));
        let binance: Vec<_> = p
            .accounts
            .iter()
            .filter(|r| r.venue == "binance")
            .map(|r| (r.account, r.name))
            .collect();
        assert_eq!(binance, [(None, "main"), (Some("SUB"), "SUB")], "directory: {}", dir.is_some());
    }
}

/// M-3(b): a picker row never reads PAPER for a mode nobody reported: a running block that
/// publishes none, and a database tier word this build does not know, are both unknown.
#[test]
fn a_row_with_no_known_mode_reads_unknown() {
    let snapshot = snapshot_with(vec![block("binance", None, "BTCUSDT", None)]);
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    assert_eq!(p.accounts[0].mode, None);

    let dir = AccountDirectoryWire {
        venues: vec![venue("binance", None)],
        accounts: vec![
            account(1, "binance", None, "live"),
            account(2, "binance", Some("X"), "staging"),
        ],
    };
    let p = trade_window_parts(&sources(&snapshot, Some(&dir), &cat, ("binance", None, "BTCUSDT")));
    let x = p.accounts.iter().find(|r| r.account == Some("X")).expect("the X row");
    assert_eq!((x.mode, x.why_not), (None, Some(NOT_RUNNING_WHY)));
}

/// Decision 0156: an account the node names as NOT RUNNING shows its row's tier and the node's
/// reason — on its picker row (greyed, the reason on hover) and, on a window opened on it, in the
/// strip and as the window's cause. It is never drawn as PAPER, and the window sends nothing.
#[test]
fn a_not_running_account_shows_its_tier_and_the_nodes_reason() {
    let mut snapshot =
        snapshot_with(vec![block("binance", None, "BTCUSDT", Some(AccountTier::Live))]);
    let sub = AccountLabel::parse("SUB").expect("a test label");
    snapshot.not_running.push(vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of("binance", sub),
        tier: Some(AccountTier::Demo),
        reason: "no credentials".into(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    });
    let rows = not_running_rows(&snapshot);
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let dir = AccountDirectoryWire {
        venues: vec![venue("binance", None)],
        accounts: vec![
            account(1, "binance", None, "live"),
            account(2, "binance", Some("SUB"), "demo"),
        ],
    };
    let why = "Not running on the server: no credentials. Only the operator lifts it: a command, a \
               setting, or a different build or configuration.";
    let src = TradeWindowSources {
        not_running: &rows,
        ..sources(&snapshot, Some(&dir), &cat, ("binance", Some("SUB"), "BTCUSDT"))
    };
    let p = trade_window_parts(&src);
    let row = p.accounts.iter().find(|r| r.account == Some("SUB")).expect("the SUB row");
    assert_eq!((row.mode, row.why_not), (Some(AccountTier::Demo), Some(why)));
    assert_eq!(p.mode, Some(AccountTier::Demo), "the window's chip is the row's tier");
    assert!(!p.tradable, "a window on it sends nothing");
    assert_eq!(p.status.as_ref().map(|(_, t)| &**t), Some(why));
    // CONTROL: the default account runs, and its row says nothing against it.
    let main = p.accounts.iter().find(|r| r.account.is_none()).expect("the main row");
    assert_eq!((main.mode, main.why_not), (Some(AccountTier::Live), None));
}

/// M-3(c, d): two unlabelled accounts of one venue are told apart by the broker's number (the
/// one without a number stays "main"), the engine goes to the one its mode names, and the
/// labelled rows keep the database's order after the default ones.
#[test]
fn two_unlabelled_accounts_of_one_venue_are_told_apart_and_labelled_rows_keep_their_order() {
    let snapshot = snapshot_with(vec![block("dukascopy", None, "EURUSD", Some(AccountTier::Demo))]);
    let cat = synced(&btc_catalog(), &snapshot, "dukascopy", "EURUSD", "");
    let mut demo = account(7, "dukascopy", None, "demo");
    demo.venue_account_id = Some("DEMO-111".into());
    let dir = AccountDirectoryWire {
        venues: vec![venue("dukascopy", Some("Dukascopy"))],
        accounts: vec![
            account(5, "dukascopy", Some("ZED"), "demo"),
            demo,
            account(6, "dukascopy", Some("ALPHA"), "demo"),
            account(8, "dukascopy", None, "live"),
        ],
    };
    let p =
        trade_window_parts(&sources(&snapshot, Some(&dir), &cat, ("dukascopy", None, "EURUSD")));
    let rows: Vec<_> = p.accounts.iter().map(|r| (r.account, r.name, r.why_not)).collect();
    assert_eq!(
        rows,
        [
            (None, "DEMO-111", None),
            (None, "main", Some(NOT_RUNNING_WHY)),
            (Some("ZED"), "ZED", Some(NOT_RUNNING_WHY)),
            (Some("ALPHA"), "ALPHA", Some(NOT_RUNNING_WHY)),
        ]
    );
}

/// I18: a symbol the catalog does not list gets no lot size — none is invented — and the
/// window says what is missing instead of a size refusal with a `(0)` in it.
#[test]
fn a_symbol_the_catalog_does_not_list_says_so_and_invents_no_lot() {
    let snapshot = snapshot_with(vec![block("binance", None, "ETHUSDT", Some(AccountTier::Live))]);
    let cat = synced(&btc_catalog(), &snapshot, "binance", "ETHUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "ETHUSDT")));
    assert_eq!((p.grid.lot_size, p.grid.min_qty), (None, None));
    let (kind, text) = p.status.expect("the window says why it cannot size an order");
    assert_eq!(kind, TradeWindowStatusLineKind::Info);
    assert!(text.contains("the instrument catalog does not list it"), "{text}");
    assert!(!text.contains("(0)"), "{text}");

    let empty = synced(
        &Arc::new(Catalog::from_instruments(Vec::new())),
        &snapshot,
        "binance",
        "ETHUSDT",
        "",
    );
    let p = trade_window_parts(&sources(&snapshot, None, &empty, ("binance", None, "ETHUSDT")));
    let (_, text) = p.status.expect("a reason");
    assert!(text.contains("has not loaded"), "{text}");
}

/// Minor 27: before the node's first snapshot the window says it is waiting.
#[test]
fn a_window_on_a_node_that_has_said_nothing_says_it_is_waiting() {
    let snapshot = CoreSnapshot::empty("", "", vike_order_sessions::test_support::table());
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    assert_eq!(p.status, Some((TradeWindowStatusLineKind::Info, Cow::Borrowed(WAITING_FOR_NODE))));
}
