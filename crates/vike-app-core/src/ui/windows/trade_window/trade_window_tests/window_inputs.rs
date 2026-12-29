//! I14: the window's inputs, built by one pure function.

use super::*;

// ---- I14: the window's inputs, built by one pure function ---------------------------------

/// Spec §7's wiring list: the account picker is built from a two-account snapshot, the default
/// account first; an account the database holds but the server does not run is greyed with
/// its reason and never as "switched off"; a venue with no account is listed to connect.
#[test]
fn the_account_picker_lists_both_accounts_default_first_and_greys_one_not_running() {
    let snapshot = two_accounts();
    let dir = two_accounts_directory();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, Some(&dir), &cat, ("binance", None, "BTCUSDT")));
    let rows: Vec<_> = p
        .accounts
        .iter()
        .map(|r| (r.venue_label, r.account, r.name, r.symbol, r.mode, r.why_not))
        .collect();
    assert_eq!(
        rows,
        [
            ("Binance", None, "main", "BTCUSDT", Some(AccountTier::Live), None),
            ("Binance", Some("SUB"), "SUB", "BTCUSDT", Some(AccountTier::Demo), None),
            ("OKX", None, "main", "BTC-USDT", Some(AccountTier::Demo), Some(NOT_RUNNING_WHY)),
        ]
    );
    let unconnected: Vec<&str> = p.unconnected.iter().map(|u| u.venue_label).collect();
    assert_eq!(unconnected, ["bybit"], "a venue with no account, by its key while untitled");
}

/// Against a node that predates the `Directory` request the list is the snapshot's running
/// accounts, named by their keys.
#[test]
fn an_older_node_lists_the_running_accounts_by_their_keys() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p =
        trade_window_parts(&sources(&snapshot, None, &cat, ("binance", Some("SUB"), "BTCUSDT")));
    let rows: Vec<_> =
        p.accounts.iter().map(|r| (r.venue_label, r.account, r.name, r.why_not)).collect();
    assert_eq!(rows, [("binance", None, "main", None), ("binance", Some("SUB"), "SUB", None)]);
    assert!(p.unconnected.is_empty());
}

/// The mode chip reads the published mode, and a block that publishes none reads as unknown —
/// never as PAPER.
#[test]
fn the_mode_chip_reads_the_published_mode_and_unknown_when_none_is_published() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let at = |account| {
        trade_window_parts(&sources(&snapshot, None, &cat, ("binance", account, "BTCUSDT")))
    };
    assert_eq!(at(None).mode, Some(AccountTier::Live));
    assert_eq!(at(Some("SUB")).mode, Some(AccountTier::Demo));

    let older = snapshot_with(vec![block("binance", None, "", None)]);
    let p = trade_window_parts(&sources(&older, None, &cat, ("binance", None, "BTCUSDT")));
    assert_eq!(p.mode, None);
}

/// The buying-power sizes read the window account's own `free_buying_power`; an account the server does
/// not run has none.
#[test]
fn buying_power_is_the_window_accounts_free_buying_power() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let buying_power = |venue, account| {
        trade_window_parts(&sources(&snapshot, None, &cat, (venue, account, "BTCUSDT")))
            .buying_power
    };
    assert_eq!(buying_power("binance", None), Some(1500.0));
    assert_eq!(buying_power("binance", Some("SUB")), Some(250.0));
    assert_eq!(buying_power("bybit", None), None);
}

/// The ticket's contract value is the window ACCOUNT's own, read as the dispatcher's preview reads
/// it (`vike_order_entry::dispatch::contract_value_at`): two accounts of one venue can mount different contracts,
/// so the SUB account's 50-a-point unit is not the default account's, and the widget is lent it.
#[test]
fn the_tickets_contract_value_is_the_window_accounts() {
    use vike_model::ContractValue;
    let mut snapshot = two_accounts();
    let es = ContractValue::linear(50.0);
    let sub =
        snapshot.portfolio.venues.iter_mut().find(|b| !b.route_key.is_default()).expect("SUB");
    sub.contract_values = std::sync::Arc::new([("BTCUSDT".to_string(), es)].into_iter().collect());
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let value = |account| {
        let p =
            trade_window_parts(&sources(&snapshot, None, &cat, ("binance", account, "BTCUSDT")));
        assert_eq!(p.inputs().value, p.value, "the widget is lent the window's value");
        p.value
    };
    assert_eq!(value(Some("SUB")), es);
    assert_eq!(value(None), ContractValue::default(), "the default account mounts the plain unit");
}

/// The window's markers are `vike_order_entry::dispatch::window_orders`' — live orders only, of its own
/// account — so what is marked is what Cancel all pulls. A marker carries the unfilled size.
#[test]
fn the_markers_are_the_dispatchers_window_orders() {
    let mut snapshot = two_accounts();
    let mut partial = order("a1", None, OrderStatus::PartiallyFilled);
    partial.filled_qty = 0.25;
    snapshot.orders = vec![
        std::sync::Arc::new(partial),
        std::sync::Arc::new(order("a2", None, OrderStatus::Filled)),
        std::sync::Arc::new(order("s1", Some("SUB"), OrderStatus::Accepted)),
    ];
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    for account in [None, Some("SUB")] {
        let p =
            trade_window_parts(&sources(&snapshot, None, &cat, ("binance", account, "BTCUSDT")));
        let address = TradeWindowAddress::parse("binance", account, "BTCUSDT").expect("an address");
        // the shared rule's rows, each key said through the snapshot's table as the markers say it
        let shared: Vec<String> = window_orders(&snapshot, &address)
            .map(|o| snapshot.order_sessions.render(o.order_client_id).as_str().to_owned())
            .collect();
        let marked: Vec<&str> = p.orders.iter().map(|o| o.order_client_id.as_str()).collect();
        assert_eq!(marked, shared, "{account:?}: one rule for the markers and the cancels");
        assert_eq!(p.orders_why, None);
    }
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    assert_eq!(p.orders[0].quantity, 0.75, "a marker is the unfilled size");
}

/// A node running a binance demo account that states a margin leverage: the default engine on spot
/// `BTCUSDT` and its lane twin `binance#PERP` on `BTCUSDT.P`, which holds a 0.5 long and one resting order;
/// and the directory behind it, which lists the ONE database account (the twin is derived in memory).
fn twin_node() -> (CoreSnapshot, AccountDirectoryWire) {
    let main = block("binance", None, "BTCUSDT", Some(AccountTier::Demo));
    let mut perp = block("binance", Some("PERP"), "BTCUSDT.P", Some(AccountTier::Demo));
    perp.positions = vec![vike_execution::PositionView {
        venue: "binance".into(),
        symbol: "BTCUSDT.P".into(),
        position_side: vike_model::events::PositionSide::Both,
        size: 0.5,
        average_price: 100.0,
        unrealized: 0.0,
        mark_source: None,
        leverage: 1.0,
        liquidation_price: 0.0,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        shares: Vec::new(),
        lot: None,
    }];
    let mut snapshot = snapshot_with(vec![main, perp]);
    let mut resting = order("p1", Some("PERP"), OrderStatus::Accepted);
    resting.symbol = "BTCUSDT.P".into();
    snapshot.orders = vec![std::sync::Arc::new(resting)];
    let dir = AccountDirectoryWire {
        venues: vec![venue("binance", Some("Binance"))],
        accounts: vec![account(3, "binance", None, "demo")],
    };
    (snapshot, dir)
}

/// **The window trades and sees the lane twin.** A perpetual at the default account is addressed to
/// `binance#PERP` (`route_lane`, once per frame, without rewriting the trader's pick), and the window then
/// reads the TWIN's block: it takes orders, shows the twin's position and resting order as markers and
/// sizes, the account button and the menu name the twin as the current account, and moving to a spot
/// symbol returns the window to the default account by itself. A trader who picks the twin's menu row has
/// the same address. A spot-only node, and one whose twin is not up, change nothing.
#[test]
fn a_perpetual_is_addressed_to_the_lane_twin_and_the_window_reads_its_book() {
    let (snapshot, dir) = twin_node();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT.P", "");
    let mut tv = WindowView::default();
    route_lane(&mut tv, &snapshot, "binance", "BTCUSDT.P", Some(&dir));
    assert_eq!(tv.trade_lane.as_deref(), Some("PERP"));
    assert_eq!(tv.trade_account, None, "the trader's pick is not rewritten");
    assert_eq!(tv.trade_account_in_force(), Some("PERP"));

    // The window's inputs at the address the view has in force (a macro: the parts borrow the view).
    macro_rules! at {
        ($tv:expr, $cat:expr, $symbol:expr) => {
            trade_window_parts(&sources(
                &snapshot,
                Some(&dir),
                &$cat,
                ("binance", $tv.trade_account_in_force(), $symbol),
            ))
        };
    }
    let p = at!(tv, cat, "BTCUSDT.P");
    assert!(p.tradable, "{:?}", p.why);
    assert_eq!(p.account, Some("PERP"), "the widget draws the twin as the window's account");
    assert_eq!(p.mode, Some(AccountTier::Demo));
    assert_eq!(p.position.as_ref().map(|x| x.size), Some(0.5), "the twin's own position");
    assert_eq!(p.orders.len(), 1, "the twin's own resting order is marked");
    assert_eq!(
        p.bracket_why, None,
        "a bracket names its account, so the twin's perpetual engine takes one"
    );
    let rows: Vec<_> = p.accounts.iter().map(|r| (r.account, r.name, r.why_not)).collect();
    assert_eq!(
        rows,
        [(None, "main", None), (Some("PERP"), "PERP (perp lane)", None)],
        "the twin is a row of the menu, named for what it is"
    );
    let inputs = p.inputs();
    assert!(matches!(inputs.tradable, TradeWindowTradable::Yes));
    assert_eq!(inputs.account, Some("PERP"));

    // Moving to a spot symbol returns the window to the default account: nothing was rewritten.
    let spot = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    route_lane(&mut tv, &snapshot, "binance", "BTCUSDT", Some(&dir));
    assert_eq!(tv.trade_lane, None);
    let p = at!(tv, spot, "BTCUSDT");
    assert!(p.tradable, "{:?}", p.why);
    assert_eq!(p.account, None);
    assert!(p.position.is_none() && p.orders.is_empty(), "the default book holds neither");

    // The twin's own menu row is the same address, with or without the routing.
    tv.trade_account = Some("PERP".into());
    route_lane(&mut tv, &snapshot, "binance", "BTCUSDT.P", Some(&dir));
    assert_eq!((tv.trade_lane.as_deref(), tv.trade_account_in_force()), (None, Some("PERP")));
    let p = at!(tv, cat, "BTCUSDT.P");
    assert!(p.tradable && p.account == Some("PERP"), "{:?}", p.why);
}

/// **A spot-only user, and a node whose twin is not up, see no change.** The window stays on the account
/// the trader picked for every symbol, perpetual included (the node then answers a perpetual at a spot
/// engine with its own lane refusal on the strip, as it always did), and no menu row is a twin.
#[test]
fn without_a_running_twin_the_window_stays_on_the_picked_account() {
    let (twin, dir) = twin_node();
    let mut spot_only =
        snapshot_with(vec![block("binance", None, "BTCUSDT", Some(AccountTier::Demo))]);
    spot_only.orders = vec![std::sync::Arc::new(order("d1", None, OrderStatus::Accepted))];
    // The twin's block is gone (its leverage un-stated): the default engine alone.
    let mut gone = twin.clone();
    gone.portfolio.venues.truncate(1);
    // …and a block under the twin's label that is not mounted on the twin's lane (a spot symbol) is not the twin.
    let mut elsewhere = twin;
    elsewhere.portfolio.venues[1].symbol = "ETHUSDT".into();

    for (name, snapshot) in
        [("spot only", spot_only), ("twin gone", gone), ("elsewhere", elsewhere)]
    {
        let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT.P", "");
        let mut tv = WindowView::default();
        for symbol in ["BTCUSDT.P", "BTCUSDT"] {
            route_lane(&mut tv, &snapshot, "binance", symbol, Some(&dir));
            assert_eq!(tv.trade_lane, None, "{name} {symbol}");
            assert_eq!(tv.trade_account_in_force(), None, "{name} {symbol}");
            let p = trade_window_parts(&sources(
                &snapshot,
                Some(&dir),
                &cat,
                ("binance", None, symbol),
            ));
            assert_eq!(p.account, None, "{name} {symbol}");
            assert!(
                p.accounts.iter().all(|r| !r.name.contains("perp lane")),
                "{name} {symbol}: no twin row"
            );
        }
    }
}

/// **F2 of the twin review, now the net under the routing.** A window handed the DEFAULT account's address
/// for a perpetual while the lane account runs the perpetual lane takes no order and names the account
/// that does (`trade_window_parts` is called with the account as the trader picked it here; the shell hands it
/// the one `route_lane` chose, so for the twin this never fires; it still does for an operator's own
/// account on the perpetual lane). The account menu lists that account (a block no database row claims),
/// and at ITS address the window shows the lane's position and orders and takes orders. A spot symbol at
/// the default account is untouched.
#[test]
fn a_perpetual_at_the_default_account_names_the_account_that_runs_the_perp_lane() {
    let (snapshot, dir) = twin_node();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT.P", "");

    let p =
        trade_window_parts(&sources(&snapshot, Some(&dir), &cat, ("binance", None, "BTCUSDT.P")));
    assert!(!p.tradable, "no order at the default account for the lane account's symbol");
    let why = p.why.as_deref().expect("a stated cause");
    assert!(why.contains("PERP") && why.contains("account menu"), "{why}");
    assert_eq!(p.status.as_ref().map(|(_, t)| &**t), Some(why), "the strip says it too");
    assert!(p.position.is_none() && p.orders.is_empty(), "the default book holds neither");
    let rows: Vec<(Option<&str>, &str)> =
        p.accounts.iter().map(|r| (r.account, r.symbol)).collect();
    assert!(
        rows.contains(&(Some("PERP"), "BTCUSDT.P")),
        "the lane account is a row of the menu, opening this symbol: {rows:?}"
    );

    let p = trade_window_parts(&sources(
        &snapshot,
        Some(&dir),
        &cat,
        ("binance", Some("PERP"), "BTCUSDT.P"),
    ));
    assert!(p.tradable, "{:?}", p.why);
    assert_eq!(p.position.as_ref().map(|x| x.size), Some(0.5), "the lane's own position");
    assert_eq!(p.orders.len(), 1, "the lane's own resting order is marked");

    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, Some(&dir), &cat, ("binance", None, "BTCUSDT")));
    assert!(p.tradable, "a spot symbol at the default account is as it was: {:?}", p.why);
}

/// Ruling R9: on an older node whose two blocks publish no mode, no order names its account, so
/// the window shows no own-order markers and says why.
#[test]
fn an_older_two_block_node_shows_no_markers_and_says_why() {
    let mut snapshot = snapshot_with(vec![
        block("binance", None, "", None),
        block("binance", Some("SUB"), "", None),
    ]);
    snapshot.orders = vec![std::sync::Arc::new(order("a1", None, OrderStatus::Accepted))];
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    assert!(p.orders.is_empty());
    assert_eq!(p.orders_why, Some(ORDERS_UNATTRIBUTED_WHY));
    assert_eq!(
        p.status,
        Some((TradeWindowStatusLineKind::Info, Cow::Borrowed(ORDERS_UNATTRIBUTED_WHY))),
        "the strip says it too while nothing else is on it"
    );
}

/// A TP/SL bracket names its account, so the window judges it by the engine its address names and by
/// nothing else about the venue: a second account on the venue is no reason (it used to be the ACCOUNT
/// reason), a spot engine is the LANE reason, and a labelled account on the perp lane takes one.
#[test]
fn brackets_are_judged_by_the_engine_their_address_names() {
    let mut snapshot = two_accounts();
    snapshot.portfolio.venues.push(block("okx", None, "BTC-USDT", Some(AccountTier::Demo)));
    snapshot.portfolio.venues.push(block(
        "binance",
        Some("ALT"),
        "BTCUSDT.P",
        Some(AccountTier::Demo),
    ));
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let why = |venue, account, symbol| {
        trade_window_parts(&sources(&snapshot, None, &cat, (venue, account, symbol))).bracket_why
    };
    assert_eq!(why("okx", None, "BTC-USDT"), None, "the one default book of okx");
    let lane = Some(TAKE_PROFIT_STOP_LOSS_LANE_WHY);
    assert_eq!(why("binance", None, "BTCUSDT"), lane, "binance's default engine is on spot");
    assert_eq!(why("binance", Some("SUB"), "BTCUSDT"), lane, "a labelled account on spot");
    assert_eq!(why("binance", Some("ALT"), "BTCUSDT.P"), None, "a labelled perp engine");
}

/// I-1 of the final review (slice B), step 3: the glue STATES why TP/SL is off, once, before
/// the click. The shipped daemon's shape — ONE default binance engine mounted on spot `BTCUSDT`
/// — gets the LANE reason (never the account one, which would be false there); a perp engine
/// (`BTCUSDT.P`) offers TP/SL; a second account on the venue is the ACCOUNT reason, which
/// outranks the lane. An engine that does not say what it trades is not judged.
#[test]
fn the_glue_says_why_take_profit_stop_loss_is_off_before_the_click() {
    let at = |snapshot: &CoreSnapshot, symbol: &str| {
        let cat = synced(&btc_catalog(), snapshot, "binance", symbol, "");
        trade_window_parts(&sources(snapshot, None, &cat, ("binance", None, symbol))).bracket_why
    };
    let spot = snapshot_with(vec![block("binance", None, "BTCUSDT", Some(AccountTier::Live))]);
    assert_eq!(
        at(&spot, "BTCUSDT"),
        Some(TAKE_PROFIT_STOP_LOSS_LANE_WHY),
        "the shipped daemon's spot engine"
    );
    let perp = snapshot_with(vec![block("binance", None, "BTCUSDT.P", Some(AccountTier::Live))]);
    assert_eq!(at(&perp, "BTCUSDT.P"), None, "a perp engine takes a bracket");
    assert_eq!(
        at(&two_accounts(), "BTCUSDT"),
        Some(TAKE_PROFIT_STOP_LOSS_LANE_WHY),
        "a second account is no reason of its own: the default engine is spot"
    );
    let older = snapshot_with(vec![block("binance", None, "", None)]);
    assert_eq!(at(&older, "BTCUSDT"), None, "an engine that does not say is not judged");
}

/// The shipped daemon's shape drawn through the REAL widget: the TP/SL toggle is disabled
/// BEFORE any click and its hover says the lane reason the glue stated (I-1, step 3, end to
/// end), and the account picker of a window whose node did not answer the directory says
/// "Account list unavailable." (the owner's decision of 10-03, item 5). CONTROL: a perp engine's
/// toggle can be turned on.
#[test]
fn the_shipped_daemon_shape_reaches_the_widget_with_its_reasons() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    let frame = |symbol: &'static str| {
        move |ui: &mut egui::Ui, state: &mut vike_order_entry::trade_window::TradeWindowState| {
            if !vike_ui_theme::harness::type_ready(ui.ctx()) {
                return;
            }
            ui.ctx().all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
            let snapshot =
                snapshot_with(vec![block("binance", None, symbol, Some(AccountTier::Demo))]);
            let cat = synced(&btc_catalog(), &snapshot, "binance", symbol, "");
            let src = TradeWindowSources {
                directory_unavailable: true,
                bracket_wire: true,
                ..sources(&snapshot, None, &cat, ("binance", None, symbol))
            };
            let parts = trade_window_parts(&src);
            let _ = vike_order_entry::trade_window::draw(ui, state, &parts.inputs());
        }
    };
    let size = vike_ui_theme::value::trade::BESIDE_SIZE;
    let mut h = Harness::builder().with_size(size).build_ui_state(
        frame("BTCUSDT"),
        vike_order_entry::trade_window::TradeWindowState::default(),
    );
    h.run();
    let toggle = h.get_by_label("TP/SL").accesskit_node();
    assert!(toggle.is_disabled(), "TP/SL is off before the click on a spot engine");
    h.hover_at(egui::pos2(1.0, 1.0));
    h.run();
    let before = h.query_all_by_label(TAKE_PROFIT_STOP_LOSS_LANE_WHY).count();
    h.get_by_label("TP/SL").hover();
    h.run();
    assert!(
        h.query_all_by_label(TAKE_PROFIT_STOP_LOSS_LANE_WHY).count() > before,
        "the hover says the lane"
    );

    // The strip says it too (nothing more important is on it), so count the picker's line.
    let before = h.query_all_by_label(ACCOUNT_LIST_UNAVAILABLE).count();
    h.get_by_label_contains("binance Spot · main").click();
    h.run();
    assert!(
        h.query_all_by_label(ACCOUNT_LIST_UNAVAILABLE).count() > before,
        "the account picker says the list is unavailable"
    );

    let mut h = Harness::builder().with_size(size).build_ui_state(
        frame("BTCUSDT.P"),
        vike_order_entry::trade_window::TradeWindowState::default(),
    );
    h.run();
    assert!(!h.get_by_label("TP/SL").accesskit_node().is_disabled(), "a perp engine offers it");
}

/// The owner's decision of 10-03, item 5: a failed directory fetch is SAID in the window. The
/// account picker carries "Account list unavailable." (the widget draws it at the top of the
/// list), and the strip says it too where nothing more important is on it; the window stays
/// usable — venues by their keys, the accounts the snapshot runs.
#[test]
fn a_window_whose_node_did_not_answer_the_directory_says_the_list_is_unavailable() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let src = TradeWindowSources {
        directory_unavailable: true,
        ..sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT"))
    };
    let p = trade_window_parts(&src);
    assert_eq!(p.accounts_why, Some(ACCOUNT_LIST_UNAVAILABLE));
    assert!(p.tradable, "the window stays usable");
    assert_eq!(p.accounts.len(), 2, "the accounts the snapshot runs are listed");
    let strip = p.status.as_ref().map(|(k, t)| (*k, &**t));
    assert_eq!(
        strip,
        Some((TradeWindowStatusLineKind::Info, ACCOUNT_LIST_UNAVAILABLE)),
        "the strip says it"
    );

    // Anything more important on the strip keeps it: here the window's own account is not run.
    let src = TradeWindowSources {
        directory_unavailable: true,
        ..sources(&snapshot, None, &cat, ("bybit", None, "BTCUSDT"))
    };
    let p = trade_window_parts(&src);
    assert_eq!(p.accounts_why, Some(ACCOUNT_LIST_UNAVAILABLE), "the picker still says it");
    assert_eq!(p.status.as_ref().map(|(_, t)| &**t), Some(NOT_RUNNING_WHY));

    // CONTROL: a node that answered (or one not asked yet) says nothing of the kind.
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    assert_eq!(p.accounts_why, None);
    assert_eq!(p.status, None);
}

/// The owner's decision of 10-03, item 11: a desktop that cannot send — READ-ONLY (no control
/// channel) or with its control link LOST — is a STATED cause up front, in the strip and in
/// `TradeWindowTradable::No::why`, so every order control says it before the click. Every symbol match is
/// view only there. Their place among the other causes: Error causes before Info ones (an Error
/// outranks the window's own last line on the strip), the widest scope first within each — the
/// server, then this desktop's link, then the window's address, then the account; and among the
/// Info causes this desktop's read-only setting before a node that has said nothing and an
/// account it does not run.
#[test]
fn a_desktop_that_cannot_send_says_so_up_front() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "BTC");
    let at = |snapshot: &CoreSnapshot, link, account| {
        let src = TradeWindowSources {
            control_link: link,
            ..sources(snapshot, None, &cat, ("binance", account, "BTCUSDT"))
        };
        let p = trade_window_parts(&src);
        let why = match p.inputs().tradable {
            TradeWindowTradable::No { why, .. } => why.map(str::to_string),
            TradeWindowTradable::Yes => None,
        };
        let strip = p.status.as_ref().map(|(k, t)| (*k, t.to_string()));
        (p.tradable, why, strip)
    };
    let read_only = at(&snapshot, BackendControlLink::ReadOnly, None);
    assert_eq!(
        read_only,
        (
            false,
            Some(READ_ONLY_WHY.to_string()),
            Some((TradeWindowStatusLineKind::Info, READ_ONLY_WHY.to_string())),
        )
    );
    let lost = at(&snapshot, BackendControlLink::Lost, None);
    assert_eq!(
        lost,
        (
            false,
            Some(NO_CONTROL_LINK_WHY.to_string()),
            Some((TradeWindowStatusLineKind::Error, NO_CONTROL_LINK_WHY.to_string())),
        )
    );
    assert!(
        at(&snapshot, BackendControlLink::Open, None).0,
        "CONTROL: a desktop that sends trades"
    );

    // The order among the causes.
    let mut faulted = two_accounts();
    faulted.fault = Some("handler panicked".into());
    let mut halted = two_accounts();
    halted.portfolio.venues[1].trading_state = vike_model::TradingState::Halted;
    let why = |snapshot: &CoreSnapshot, link, account| at(snapshot, link, account).1;
    let stopped = stopped_why("handler panicked");
    assert_eq!(
        why(&faulted, BackendControlLink::Lost, None),
        Some(stopped.clone()),
        "server first"
    );
    assert_eq!(why(&faulted, BackendControlLink::ReadOnly, None), Some(stopped));
    assert_eq!(
        why(&snapshot, BackendControlLink::Lost, Some("sub")),
        Some(NO_CONTROL_LINK_WHY.to_string()),
        "the link before the window's address"
    );
    assert_eq!(
        why(&halted, BackendControlLink::Lost, Some("SUB")),
        Some(NO_CONTROL_LINK_WHY.to_string()),
        "the link before the account"
    );
    assert_eq!(
        why(&halted, BackendControlLink::ReadOnly, Some("SUB")),
        Some(HALTED_WHY.to_string()),
        "an Error cause before the read-only setting"
    );
    assert_eq!(
        why(&snapshot, BackendControlLink::ReadOnly, Some("sub")),
        Some(UNADDRESSABLE_WHY.to_string()),
        "an Error cause before the read-only setting"
    );
    let waiting = CoreSnapshot::empty("", "", vike_order_sessions::test_support::table());
    assert_eq!(
        why(&waiting, BackendControlLink::ReadOnly, None),
        Some(READ_ONLY_WHY.to_string()),
        "read-only before a node that has said nothing"
    );
    let elsewhere = TradeWindowSources {
        control_link: BackendControlLink::ReadOnly,
        ..sources(&snapshot, None, &cat, ("bybit", None, "BTCUSDT"))
    };
    assert_matches!(
        trade_window_parts(&elsewhere).inputs().tradable,
        TradeWindowTradable::No { why: Some(READ_ONLY_WHY), .. },
        "read-only before an account the server does not run"
    );
}

/// The shell's one value: a desktop with no control handle is read-only, one whose handle has
/// lost its link cannot send either, and only a connected handle sends.
#[test]
fn the_control_link_is_read_off_the_handle() {
    assert_eq!(BackendControlLink::of(None), BackendControlLink::ReadOnly);
    assert_eq!(BackendControlLink::of(Some(false)), BackendControlLink::Lost);
    assert_eq!(BackendControlLink::of(Some(true)), BackendControlLink::Open);
}

/// Orders follow the PICKED symbol: a demo or live account of a following venue trades any symbol
/// its venue's catalog lists, not only the one its engine was started on — the spot twin and the
/// perpetual alike, told apart by the catalog's own spelling (`BTCUSDT` / `BTCUSDT.P`).
#[test]
fn a_catalog_symbol_the_engine_was_not_started_on_is_tradable() {
    let snapshot = two_accounts();
    for (symbol, product) in [("BTCUSDC", "Spot"), ("BTCUSDT.P", "Perp")] {
        let cat = synced(&btc_catalog(), &snapshot, "binance", symbol, "");
        let p =
            trade_window_parts(&sources(&snapshot, None, &cat, ("binance", Some("SUB"), symbol)));
        assert!(p.tradable, "{symbol}");
        assert_eq!(p.inputs().tradable, TradeWindowTradable::Yes, "{symbol}");
        assert_eq!(p.product, product, "{symbol}: the catalog's kind");
        assert_eq!(p.status, None, "{symbol}: nothing to say");
        assert_eq!(p.trades, ["BTCUSDT"], "what the engine was started on is still what it says");
    }
}

/// A symbol the venue's catalog does not list is refused with the catalog as the cause, on the
/// strip and in the widget's cause alike; and before the catalog has loaded it says that instead.
#[test]
fn a_symbol_the_catalog_does_not_list_is_refused_with_that_cause() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "ETHUSDT", "");
    let p =
        trade_window_parts(&sources(&snapshot, None, &cat, ("binance", Some("SUB"), "ETHUSDT")));
    assert!(!p.tradable);
    let want = "ETHUSDT is not in binance's instrument catalog, so this account cannot trade it. \
                Refresh the catalog in Data Manager → Instruments.";
    assert_eq!(p.status, Some((TradeWindowStatusLineKind::Info, Cow::Borrowed(want))));
    assert_matches!(p.inputs().tradable, TradeWindowTradable::No { why: Some(w), .. } if w == want);

    let empty = Arc::new(Catalog::from_instruments(Vec::new()));
    let cat = synced(&empty, &snapshot, "binance", "ETHUSDT", "");
    let p =
        trade_window_parts(&sources(&snapshot, None, &cat, ("binance", Some("SUB"), "ETHUSDT")));
    assert!(!p.tradable);
    assert_matches!(
        p.status,
        Some((TradeWindowStatusLineKind::Info, ref w)) if w.starts_with("The instrument catalog has not loaded yet")
    );
}

/// The accounts that keep to one symbol say what they do trade and why — the table's reasons
/// (`symbol_follow`): a paper account, and a demo or live account whose block does not offer the
/// capability (every venue's door admits any symbol, so deribit and oanda word it as binance does) —
/// and send nothing on another symbol, listed or not.
#[test]
fn an_account_that_keeps_one_symbol_says_what_it_trades_and_why() {
    use vike_order_entry::trade_window::symbol_follow::TradeWindowOneSymbolReason;
    let cases = [
        (
            block("binance", None, "BTCUSDT", Some(AccountTier::Paper)),
            TradeWindowOneSymbolReason::Paper,
        ),
        (
            block("deribit", None, "BTC-PERPETUAL", Some(AccountTier::Live)),
            TradeWindowOneSymbolReason::NodeDoesNotOffer,
        ),
        (
            block("oanda", None, "EURUSD", Some(AccountTier::Demo)),
            TradeWindowOneSymbolReason::NodeDoesNotOffer,
        ),
        // An OLDER node publishes tier and symbols but not the capability: it would sign a foreign
        // symbol on the mounted one behind a plain Ack, so the window says why it sends nothing.
        (
            VenueBlock {
                admits_symbols: false,
                ..block("binance", None, "BTCUSDT", Some(AccountTier::Live))
            },
            TradeWindowOneSymbolReason::NodeDoesNotOffer,
        ),
    ];
    for (engine, why) in cases {
        let (venue, mounted) = (engine.venue.word(), engine.symbol.clone());
        let snapshot = snapshot_with(vec![engine]);
        let cat = synced(&btc_catalog(), &snapshot, venue, "BTCUSDC", "");
        let p = trade_window_parts(&sources(&snapshot, None, &cat, (venue, None, "BTCUSDC")));
        assert!(!p.tradable, "{venue}");
        let want =
            format!("This account does not trade BTCUSDC. It trades {mounted}. {}", why.why());
        assert_eq!(
            p.status,
            Some((TradeWindowStatusLineKind::Info, Cow::Owned(want.clone()))),
            "{venue}"
        );
        assert_matches!(p.inputs().tradable, TradeWindowTradable::No { why: Some(w), .. } if w == want);
    }
}

/// The F wave's reason slot: every cause the glue can STATE for a window that takes no order
/// reaches the widget as `TradeWindowTradable::No::why` in the very words its status strip says — ONE
/// text, computed once, so the ticket's line, the ladder's hint and the disabled buttons can
/// never word it differently from the strip, and the widget never has to read the strip to
/// guess it. A stopped core (with blocks, and the empty snapshot a fault while publishing
/// leaves), an account text that names no account, a halted account, an account the server
/// does not run, a node that has said nothing yet. With no window status the strip shows the
/// cause itself, an ERROR for the first four kinds and an Info line for the last two.
#[test]
fn each_stated_cause_reaches_the_widget_in_the_strips_own_words() {
    let mut faulted = two_accounts();
    faulted.fault = Some("handler panicked".into());
    let mut faulted_empty =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    faulted_empty.fault = Some("panic during snapshot publish".into());
    let mut halted = two_accounts();
    halted.portfolio.venues[1].trading_state = vike_model::TradingState::Halted;
    let (running, waiting) =
        (two_accounts(), CoreSnapshot::empty("", "", vike_order_sessions::test_support::table()));
    let mut faulted_and_halted = halted.clone();
    faulted_and_halted.fault = Some("handler panicked".into());
    let error = TradeWindowStatusLineKind::Error;
    let cases = [
        ("a stopped core", &faulted, ("binance", None), error, stopped_why("handler panicked")),
        (
            "a stopped core, empty snapshot",
            &faulted_empty,
            ("binance", None),
            error,
            stopped_why("panic during snapshot publish"),
        ),
        ("no label", &running, ("binance", Some("sub")), error, UNADDRESSABLE_WHY.to_string()),
        ("a halted account", &halted, ("binance", Some("SUB")), error, HALTED_WHY.to_string()),
        (
            "not running",
            &running,
            ("bybit", None),
            TradeWindowStatusLineKind::Info,
            NOT_RUNNING_WHY.to_string(),
        ),
        (
            "waiting",
            &waiting,
            ("binance", None),
            TradeWindowStatusLineKind::Info,
            WAITING_FOR_NODE.to_string(),
        ),
        // F2 m5: a core in its safe state with a HALTED account — the two together, as the
        // core leaves them — says the fault's words, never the halt's.
        (
            "a stopped core over a halted account",
            &faulted_and_halted,
            ("binance", Some("SUB")),
            error,
            stopped_why("handler panicked"),
        ),
    ];
    for (what, snapshot, (venue, account), kind, words) in cases {
        let cat = synced(&btc_catalog(), snapshot, venue, "BTCUSDT", "");
        let p = trade_window_parts(&sources(snapshot, None, &cat, (venue, account, "BTCUSDT")));
        assert!(!p.tradable, "{what}");
        match p.inputs().tradable {
            TradeWindowTradable::No { why, .. } => {
                assert_eq!(why, Some(words.as_str()), "{what}: the widget is told the cause");
            }
            TradeWindowTradable::Yes => panic!("{what}: the window takes orders"),
        }
        let strip = p.status.as_ref().map(|(k, t)| (*k, &**t));
        assert_eq!(strip, Some((kind, words.as_str())), "{what}: the strip says the same");
    }
}

/// The reason slot under the strip's precedence: the window's own last order, note or refusal
/// outranks an Info cause ON THE STRIP (not running, waiting) and the stated cause still reaches
/// the widget — the strip's line is not the widget's cause. An ERROR cause (a stopped core)
/// outranks the window's own line on the strip too. A REDUCING account and an instrument with
/// no lot size are not causes: the window still takes orders (the ticket refuses a size it
/// cannot send in its own words).
#[test]
fn the_stated_cause_is_the_widgets_whatever_the_strip_shows() {
    let rejected: (TradeWindowStatusLineKind, String) =
        (TradeWindowStatusLineKind::Error, "Rejected by the venue: insufficient margin.".into());
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "bybit", "BTCUSDT", "");
    let src = TradeWindowSources {
        status: Some(&rejected),
        ..sources(&snapshot, None, &cat, ("bybit", None, "BTCUSDT"))
    };
    let p = trade_window_parts(&src);
    let strip = p.status.as_ref().map(|(k, t)| (*k, &**t));
    assert_eq!(
        strip,
        Some((TradeWindowStatusLineKind::Error, rejected.1.as_str())),
        "the window's own line"
    );
    assert_matches!(
        p.inputs().tradable,
        TradeWindowTradable::No { why: Some(NOT_RUNNING_WHY), .. },
        "{:?}",
        p.inputs().tradable
    );

    let mut faulted = two_accounts();
    faulted.fault = Some("handler panicked".into());
    let cat = synced(&btc_catalog(), &faulted, "binance", "BTCUSDT", "");
    let src = TradeWindowSources {
        status: Some(&rejected),
        ..sources(&faulted, None, &cat, ("binance", None, "BTCUSDT"))
    };
    let p = trade_window_parts(&src);
    let stopped = stopped_why("handler panicked");
    let strip = p.status.as_ref().map(|(k, t)| (*k, &**t));
    assert_eq!(
        strip,
        Some((TradeWindowStatusLineKind::Error, stopped.as_str())),
        "the fault outranks it"
    );
    assert_matches!(p.inputs().tradable, TradeWindowTradable::No { why: Some(w), .. } if w == stopped);

    let mut reducing = two_accounts();
    reducing.portfolio.venues[1].trading_state = vike_model::TradingState::Reducing;
    let cat = synced(&btc_catalog(), &reducing, "binance", "BTCUSDT", "");
    let p =
        trade_window_parts(&sources(&reducing, None, &cat, ("binance", Some("SUB"), "BTCUSDT")));
    assert_eq!(p.inputs().tradable, TradeWindowTradable::Yes, "a reducing account still trades");

    let unlisted = snapshot_with(vec![block("binance", None, "ETHUSDT", Some(AccountTier::Live))]);
    let cat = synced(&btc_catalog(), &unlisted, "binance", "ETHUSDT", "");
    let p = trade_window_parts(&sources(&unlisted, None, &cat, ("binance", None, "ETHUSDT")));
    assert_eq!(
        p.inputs().tradable,
        TradeWindowTradable::Yes,
        "no lot size is the ticket's to refuse"
    );
}

/// C3: a row on another venue opens THAT venue's spelling of the instrument — the same class
/// and quote where it lists one — never the window's own symbol.
#[test]
fn an_account_row_on_another_venue_opens_that_venues_own_symbol() {
    let snapshot = snapshot_with(vec![
        block("okx", None, "BTC-USDT-SWAP", Some(AccountTier::Demo)),
        block("binance", None, "BTCUSDT", Some(AccountTier::Live)),
        block("bybit", None, "BTCUSDT", Some(AccountTier::Paper)),
    ]);
    let cat = synced(&btc_catalog(), &snapshot, "okx", "BTC-USDT-SWAP", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("okx", None, "BTC-USDT-SWAP")));
    let opens: Vec<(&str, &str)> = p.accounts.iter().map(|r| (r.venue, r.symbol)).collect();
    assert_eq!(
        opens,
        [("okx", "BTC-USDT-SWAP"), ("binance", "BTCUSDT.P"), ("bybit", "BTCUSDT")],
        "the swap window opens binance's perp, and bybit's only BTC/USDT pair"
    );

    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    let okx = p.accounts.iter().find(|r| r.venue == "okx").expect("an okx row");
    assert_eq!(okx.symbol, "BTC-USDT", "the spot window opens okx's spot pair");
}

/// C3: a recent pick is an address only with its venue.
#[test]
fn recent_picks_carry_their_venue() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let recent = [("okx".to_string(), "BTC-USDT-SWAP".to_string())];
    let src = TradeWindowSources {
        recent: &recent,
        ..sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT"))
    };
    assert_eq!(trade_window_parts(&src).recent, [("okx", "BTC-USDT-SWAP")]);
}

/// A1's money-path carry: an account text that is not a label never becomes the DEFAULT
/// account. The window refuses — it trades nothing, offers no bracket, and says why.
#[test]
fn an_account_text_that_is_not_a_label_refuses_the_window() {
    let mut snapshot = two_accounts();
    snapshot.orders = vec![std::sync::Arc::new(order("a1", None, OrderStatus::Accepted))];
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    assert_eq!(TradeWindowAddress::parse("binance", Some("sub"), "BTCUSDT"), None);
    let p =
        trade_window_parts(&sources(&snapshot, None, &cat, ("binance", Some("sub"), "BTCUSDT")));
    assert_eq!(p.account, Some("sub"), "the bar shows what the window holds");
    assert!(!p.tradable && p.bracket_why.is_some());
    assert!(p.orders.is_empty(), "the default account's orders are not this window's");
    assert_eq!(p.mode, None);
    assert_eq!(
        p.status,
        Some((TradeWindowStatusLineKind::Error, Cow::Borrowed(UNADDRESSABLE_WHY)))
    );
    // Fix round 1, M-7: the cancel row is worded with the same reason, beyond the carry's
    // `orders_why` formula (which covers Ruling R9 alone).
    assert_eq!(p.orders_why, Some(UNADDRESSABLE_WHY));
}

/// TP/SL is offered only on the symbol the engine was started on: the node judges the lane from the
/// engine's symbol, so on a picked one the window says so before the click.
#[test]
fn take_profit_stop_loss_is_offered_only_on_the_symbol_the_engine_was_started_on() {
    let snapshot =
        snapshot_with(vec![block("binance", None, "BTCUSDT.P", Some(AccountTier::Live))]);
    for (symbol, why) in [("BTCUSDT.P", None), ("BTCUSDT", Some(TAKE_PROFIT_STOP_LOSS_SYMBOL_WHY))]
    {
        let cat = synced(&btc_catalog(), &snapshot, "binance", symbol, "");
        let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, symbol)));
        assert_eq!(p.bracket_why, why, "{symbol}");
    }
}

/// **A STOPPED engine keeps its published block, and the window says the node's reason instead of offering
/// trading until the click** (v0.1.80 review b, finding 4). The twin's row went (its leverage un-stated) and
/// the flat twin was stopped: its block stays in the snapshot (decision 0169 item 5: the position stays
/// shown) and the node lists it as not running. The window takes no order there and carries the node's
/// words; the default account's window and a running twin are untouched. The route key alone decides
/// (`CoreSnapshotWire::stopped_row`'s rule): a tier change lists the account under its NEW tier beside the block's OLD
/// one, so an entry of another tier than the block's is this engine's too.
#[test]
fn a_stopped_twin_whose_block_is_still_published_takes_no_order_and_says_why() {
    let (mut snapshot, dir) = twin_node();
    let why =
        "the perp lane is not running: state a leverage on the binance demo account to start it";
    let listed = |tier| vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "binance",
            AccountLabel::parse("PERP").unwrap(),
        ),
        tier,
        reason: why.into(),
        block: None,
        refusal_id: None,
    };
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT.P", "");
    let at_twin = |snapshot: &CoreSnapshot| {
        let rows = not_running_rows(snapshot);
        let p = trade_window_parts(&TradeWindowSources {
            not_running: &rows,
            ..sources(snapshot, Some(&dir), &cat, ("binance", Some("PERP"), "BTCUSDT.P"))
        });
        (p.tradable, p.why.map(Cow::into_owned), p.status.map(|(kind, _)| kind))
    };

    let (tradable, said, _) = at_twin(&snapshot);
    assert!(tradable && said.is_none(), "the running twin trades");

    snapshot.not_running = vec![listed(None)];
    let (tradable, said, kind) = at_twin(&snapshot);
    assert!(!tradable, "a stopped twin takes no order");
    assert_eq!(
        said,
        Some(not_running_words(&listed(None)).2),
        "…and the window says the node's reason"
    );
    assert_eq!(said, Some(format!("Not running on the server: {why}.")), "no block: its words");
    assert_eq!(kind, Some(TradeWindowStatusLineKind::Info));

    // An entry that states a tier is the block's whatever the tier: the key alone decides.
    snapshot.not_running = vec![listed(Some(AccountTier::Demo))];
    assert!(!at_twin(&snapshot).0, "the block's own tier");
    snapshot.not_running = vec![listed(Some(AccountTier::Live))];
    assert!(
        !at_twin(&snapshot).0,
        "a tier change: the entry's new tier beside the block's old one"
    );

    // The default account's window never reads the twin's entry.
    snapshot.not_running = vec![listed(None)];
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let rows = not_running_rows(&snapshot);
    let p = trade_window_parts(&TradeWindowSources {
        not_running: &rows,
        ..sources(&snapshot, Some(&dir), &cat, ("binance", None, "BTCUSDT"))
    });
    assert!(p.tradable, "{:?}", p.why);
}

/// **Post only reaches the widget as two facts, the node's and the venue's, and the widget's one
/// question reads both.** The glue hands the node's answer through (`post_only_wire`) and the
/// venue's declared row (`capabilities`, never a venue name spelled here); the ticket's `post_only_block` then
/// says nothing against it where both offer it on a Limit order, and the true reason where one
/// does not: the venue's (no update cures it) before the node's. Venues with and without a
/// post-only order are both driven, so the test cannot pass on a glue that offers it everywhere.
#[test]
fn post_only_reaches_the_widget_as_the_nodes_fact_and_the_venues_row() {
    use vike_order_entry::trade_window::ticket::{POST_NODE_WHY, post_only_block, post_venue_why};
    let snapshot = snapshot_with(vec![block("binance", None, "BTCUSDT", Some(AccountTier::Demo))]);
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    // (venue, the node carries it, what the ticket says against it on a Limit order)
    let cases = [
        ("binance", true, None),
        ("okx", true, None),
        ("binance", false, Some(POST_NODE_WHY.to_string())),
        ("oanda", true, Some(post_venue_why("oanda"))),
        ("ibkr", false, Some(post_venue_why("ibkr"))),
    ];
    for (venue, node, against) in cases {
        let src = TradeWindowSources {
            post_only_wire: node,
            ..sources(&snapshot, None, &cat, (venue, None, "BTCUSDT"))
        };
        let parts = trade_window_parts(&src);
        let inputs = parts.inputs();
        assert_eq!(inputs.post_only_wire, node, "{venue}: the node's fact, as the glue was told");
        assert_eq!(
            inputs.capabilities.supports_post_only,
            vike_venues::capabilities_for(vike_model::Venue::from_word(venue).unwrap())
                .supports_post_only,
            "{venue}: the venue's declared row"
        );
        assert_eq!(
            post_only_block(&inputs, vike_order_entry::trade_window::TradeWindowTicketKind::Limit),
            against,
            "{venue}, node: {node}"
        );
    }
}

/// The ladder's working orders carry their ids' friendly words (decision 0270) for the marker's
/// hover, named from the frame; a v1 id carries none, and its marker reads as it always did.
#[test]
fn a_working_orders_marker_carries_its_ids_words() {
    let mut main = block("binance", None, "BTCUSDT", Some(AccountTier::Live));
    main.account_code = Some(vike_model::orders::client_id::OrderClientIdAccountCode::of_id(4));
    let mut snapshot = snapshot_with(vec![main]);
    snapshot.orders = vec![
        std::sync::Arc::new(order("G000004k3x9q2m7d1p4OL", None, OrderStatus::Accepted)),
        std::sync::Arc::new(order("deadbeef17", None, OrderStatus::Accepted)),
    ];
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let p = trade_window_parts(&sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT")));
    let words: Vec<_> = p.orders.iter().map(|o| o.words.as_deref()).collect();
    assert_eq!(
        words,
        [Some("GUI (by hand) · no strategy · account #4 (no label) · opens or adds long"), None]
    );
}
