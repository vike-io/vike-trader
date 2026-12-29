//! What the control door reads off the published cell: the engine rosters and the orders a command names.

use super::*;

/// ⚠ **THE MEASUREMENT the account gate is built on, pinned rather than argued.**
/// [`PublisherHandle::engine_venues`] answers `["binance", "binance"]` on a two-account node —
/// evidence that cannot tell two books apart, and correctly so for the question it answers —
/// while [`PublisherHandle::engine_route_keys`] answers `["binance", "binance#ALT"]` and can.
/// `crate::server::refusal::account_refusal` reads the second; `crate::server::refusal::venue_refusal` keeps
/// reading the first, because re-pointing it would change what an existing refusal MEANS.
///
/// The third assertion is the one a reader should not skip: both rosters are EMPTY on a cell
/// that has not published, and empty TOGETHER — which is what makes the account gate's
/// inherited "empty means UNKNOWN, never refuse" rule structural rather than a coincidence of
/// two separate reads.
#[test]
fn the_two_rosters_read_the_same_cell_and_differ_only_where_the_account_lives() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            account: None,
            route_key: vike_execution::testing::account_key("binance"),
            ..Default::default()
        },
        vike_execution::VenueBlock {
            venue: vike_model::Venue::Binance,
            account: vike_model::accounts::account_keys::AccountLabel::parse("ALT").ok(),
            route_key: vike_execution::testing::account_key("binance#ALT"),
            ..Default::default()
        },
    ];
    let cell = Arc::new(ArcSwap::from_pointee(snap));
    let handle = spawn(Arc::clone(&cell), None);
    assert_eq!(
        handle.engine_venues(),
        vec!["binance".to_string(), "binance".to_string()],
        "one entry per ENGINE, and the two are the SAME STRING — the defect, not a bug in this \
             accessor"
    );
    assert_eq!(
        handle.engine_route_keys(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#ALT")
        ],
        "…and the route keys tell them apart, which is the whole of what the gate needs"
    );
    // The third projection, the bracket gate's: the same blocks, in the same order, so its engine
    // is the one the route-key roster names.
    assert_eq!(
        handle.engine_blocks().iter().map(|b| b.route_key.word()).collect::<Vec<_>>(),
        vec!["binance", "binance#ALT"],
        "the engine blocks are the cell's own, one per engine"
    );

    // The pre-publish shape: a cell holding no venue block answers EMPTY on ALL THREE, which the
    // two gates read as UNKNOWN and the bracket's reads as nothing to judge.
    let bare = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        "binance",
        "BTCUSDT",
        vike_order_sessions::test_support::table(),
    )));
    let quiet = spawn(Arc::clone(&bare), None);
    assert!(quiet.engine_venues().is_empty(), "no venue roster before the first publish");
    assert!(quiet.engine_route_keys().is_empty(), "…and no route-key roster either");
    assert!(quiet.engine_blocks().is_empty(), "…and no engine block either");

    handle.shutdown();
    quiet.shutdown();
}

/// **The rows a `Modify` names: every row of its id, any status, as a `Cancel`'s** (decision 0207's amendment of
/// 2026-11-28: the several-accounts gate counts them as the core counts the engines holding the id; the owner's A6
/// of 2026-11-29). A gate that reads the order the modify CHANGES asks for its open row itself. Nothing for an
/// unknown order client id. It reads the same cell the rosters do.
///
/// ⚠ KILL PROOF: put back an `is_terminal` test in `named_orders`' `Modify` arm and the `FILLED` row answers nothing.
#[test]
fn orders_named_by_answers_every_row_a_modify_names() {
    use vike_model::OrderStatus;
    use vike_tradehub_client::wire::CommandWire;
    let order = |order_client_id: &str, status: OrderStatus| vike_execution::OrderView {
        data_delay: None,
        order_client_id: key(order_client_id),
        venue: Venue::Binance.into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    };
    let modify = |order_client_id: &str| CommandWire::Modify {
        order_client_id: order_client_id.into(),
        new_qty: Some(1.0),
        new_price: Some(1.0),
        new_trigger_price: None,
    };
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.orders = vec![
        std::sync::Arc::new(order("open", OrderStatus::Accepted)),
        std::sync::Arc::new(order("part", OrderStatus::PartiallyFilled)),
        std::sync::Arc::new(order("done", OrderStatus::Filled)),
        std::sync::Arc::new(order("quit", OrderStatus::Canceled)),
    ];
    let cell = Arc::new(ArcSwap::from_pointee(snap.clone()));
    let handle = spawn(Arc::clone(&cell), None);

    // each named row's key said through the test table the rows are keyed in
    let named = |cmd: &CommandWire| -> Vec<String> {
        let rows = handle.orders_named_by(cmd).into_iter();
        rows.map(|o| table().render(o.order_client_id).as_str().to_owned()).collect()
    };
    assert_eq!(named(&modify("open")), vec!["open".to_string()]);
    assert_eq!(named(&modify("part")), vec!["part".to_string()], "partially filled is still open");
    assert_eq!(
        named(&modify("done")),
        vec!["done".to_string()],
        "a FILLED row is named too: the several-accounts gate counts it"
    );
    assert!(
        named(&modify("never-published")).is_empty(),
        "an unknown order client id resolves to nothing"
    );
    assert_eq!(
        named(&CommandWire::Cancel("done".into())),
        vec!["done".to_string()],
        "a Cancel names every row of its id, any status: `order_on_several_accounts_refusal`'s input"
    );

    // A `Submit` is the other verb that carries an id of its own, and it is asked in ANY status:
    // a terminal order is exactly the case `order_client_id_reuse_refusal` exists for.
    let submit = |order_client_id: &str| {
        CommandWire::Submit(vike_tradehub_client::wire::OrderRequestWire {
            order_client_id: order_client_id.into(),
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: "limit".into(),
            price: Some(1.0),
            trigger_price: None,
            reduce_only: false,
            account: None,
            time_in_force: None,
            gtd_expiry: None,
            display_quantity: None,
            release: None,
            trail: None,
            limit_offset: None,
            peg: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
        })
    };
    assert_eq!(named(&submit("open")), vec!["open".to_string()]);
    assert_eq!(
        named(&submit("done")),
        vec!["done".to_string()],
        "a FILLED order still owns its id"
    );
    assert!(named(&submit("never-published")).is_empty(), "a free id names nothing");

    // The core's list lets an ended order go an hour after it ended (`vike_core::snapshot::ENDED_ORDER_PUBLISH_MS`);
    // the publisher kept its id and status when it saw it ended, so the id is still that order's at the door, refused
    // in the words of HOW it ended. ⚠ KILL PROOF: drop the ended lookup of `PublisherHandle::orders_named_by` and the
    // reuse passes the door.
    let deadline = Instant::now() + Duration::from_secs(20);
    while handle.shared.facts.ended.lock().unwrap_or_else(PoisonError::into_inner).len() < 2 {
        assert!(Instant::now() < deadline, "the publisher never saw the orders end");
        std::thread::sleep(Duration::from_millis(5));
    }
    snap.sequence += 1;
    snap.orders.retain(|o| !o.status.is_terminal());
    cell.store(Arc::new(snap));
    for (id, status, words) in
        [("done", OrderStatus::Filled, "FILLED"), ("quit", OrderStatus::Canceled, "CANCELED")]
    {
        let reused = handle.orders_named_by(&submit(id));
        assert_eq!(reused.len(), 1, "{id}: the order the list let go still owns its id");
        assert_eq!((reused[0].order_client_id, reused[0].status), (key(id), status));
        let refusal = crate::server::refusal::order_client_id_reuse_refusal(
            &submit(id),
            &reused,
            &table(),
            &Default::default(),
        )
        .expect("refused at the door")
        .text;
        assert!(
            refusal.contains(&format!(
                "order client id {id} is already used by an order that is {words}"
            )),
            "{refusal}"
        );
        assert!(named(&modify(id)).is_empty(), "{id}: a Modify of it still names nothing");
    }
    assert!(named(&submit("never-published")).is_empty(), "a free id still names nothing");

    handle.shutdown();
}

/// **The orders a give-back names**: every order in the typed symbol that has not ended (case ignored, spaces
/// trimmed), of ANY account, and nothing for an ended order, another symbol or a symbol nobody holds. Until the
/// `UnadmitSymbol` arm the door's give-back gate (`plan_unadmit`) was handed no orders by the session, so it could
/// not refuse a symbol with an order resting in it (the v0.1.97 live finding).
///
/// ⚠ KILL PROOF: drop the `UnadmitSymbol` arm of `named_orders` and the first two rows answer nothing.
#[test]
fn orders_named_by_answers_the_unended_orders_in_the_symbol_a_give_back_names() {
    use vike_model::OrderStatus;
    use vike_model::accounts::account_keys::AccountLabel;
    use vike_tradehub_client::wire::CommandWire;
    let order =
        |order_client_id: &str, symbol: &str, account: Option<&str>, status: OrderStatus| {
            vike_execution::OrderView {
                data_delay: None,
                order_client_id: key(order_client_id),
                venue: Venue::Bybit.into(),
                account: account.map(|a| AccountLabel::parse(a).expect("a legal label")),
                symbol: symbol.into(),
                side: 1,
                qty: 1.0,
                order_type: vike_model::OrderType::Limit,
                price: Some(1.0),
                trigger_price: None,
                status,
                venue_order_id: None,
                filled_qty: 0.0,
                average_fill_price: 0.0,
                pending_price: None,
                trail: None,
                limit_offset: None,
                attributes: None,
                trail_percent: None,
                adjust: None,
                release: None,
                display_quantity: None,
                error: None,
                reduce_only: false,
                mount: None,
            }
        };
    let mut snap =
        CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.orders = vec![
        std::sync::Arc::new(order("default-rests", "ETHUSDT", None, OrderStatus::Accepted)),
        std::sync::Arc::new(order(
            "labelled-rests",
            "ETHUSDT",
            Some("DEMO"),
            OrderStatus::Accepted,
        )),
        std::sync::Arc::new(order("conditional", "ethusdt", Some("DEMO"), OrderStatus::Emulated)),
        std::sync::Arc::new(order("liquidated", "ETHUSDT", None, OrderStatus::Liquidated)),
        std::sync::Arc::new(order("done", "ETHUSDT", Some("DEMO"), OrderStatus::Filled)),
        std::sync::Arc::new(order("elsewhere", "SOLUSDT", Some("DEMO"), OrderStatus::Accepted)),
    ];
    let handle = spawn(Arc::new(ArcSwap::from_pointee(snap)), None);
    let give_back = |symbol: &str| CommandWire::UnadmitSymbol {
        venue: "bybit".into(),
        account: Some("DEMO".into()),
        symbol: symbol.into(),
    };
    let named = |cmd: &CommandWire| -> Vec<String> {
        let rows = handle.orders_named_by(cmd).into_iter();
        rows.map(|o| table().render(o.order_client_id).as_str().to_owned()).collect()
    };
    assert_eq!(
        named(&give_back(" ethusdt ")),
        ["default-rests", "labelled-rests", "conditional", "liquidated"],
        "every order of the symbol that has not ended, of any account: the gate keeps the account's by route key"
    );
    assert_eq!(named(&give_back("SOLUSDT")), ["elsewhere"]);
    assert!(named(&give_back("XRPUSDT")).is_empty(), "a symbol nobody holds names nothing");
    handle.shutdown();
}

/// The door reads [`PublisherHandle::engine_blocks`], not the frame, and takes the first block of a route key: after
/// a restart that block must be the NEW engine's, with its own `extra_symbols`, not the stopped one's.
#[test]
fn engine_blocks_carry_the_newest_block_of_a_restarted_account() {
    let block = |key: &str, equity: f64, extra: &[&str]| vike_execution::VenueBlock {
        venue: vike_model::Venue::Hyperliquid,
        route_key: vike_execution::testing::account_key(key),
        equity,
        extra_symbols: extra.iter().map(|s| s.to_string()).collect::<Vec<_>>().into(),
        ..Default::default()
    };
    let mut snap =
        CoreSnapshot::empty("hyperliquid", "BTC", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![
        block("hyperliquid#LIVE", 1.0, &["SOL"]), // stopped, then started again below
        block("okx", 2.0, &[]),                   // stopped for good: still there
        block("hyperliquid#LIVE", 3.0, &[]),
    ];
    let handle = spawn(Arc::new(ArcSwap::from_pointee(snap)), None);
    let seen: Vec<_> = handle
        .engine_blocks()
        .into_iter()
        .map(|b| (b.route_key.word(), b.equity, b.extra_symbols.len()))
        .collect();
    assert_eq!(seen, vec![("okx".to_string(), 2.0, 0), ("hyperliquid#LIVE".to_string(), 3.0, 0)]);
    handle.shutdown();
}

/// **The route-key roster is one key per engine that RUNS** (v0.1.80 review b). The core's list only grows and a
/// stopped account keeps its block, but the core counts only live engines when it asks whether a venue has
/// several, so the bracket gate must not count a restarted account's old block (a duplicate key) or a stopped
/// lane twin's. A raw list refused every bracket of the venue for as long as either was published.
#[test]
fn the_route_key_roster_is_one_key_per_engine_that_runs() {
    use vike_execution::ArmingNotRunningView;
    let block = |key: &str| vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key(key),
        ..Default::default()
    };
    let bracket = vike_tradehub_client::wire::CommandWire::Bracket(
        vike_tradehub_client::wire::OrderBracketWire {
            order_client_id: None,
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(1.0),
            stop_loss: 0.9,
            take_profit: 1.1,
            account: None,
        },
    );
    // The default account was restarted (its old block is first), and the lane twin was stopped (flat, row gone).
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.portfolio.venues = vec![block("binance"), block("binance#PERP"), block("binance")];
    let stopped_twin = ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "binance",
            vike_model::accounts::account_keys::AccountLabel::parse("PERP").expect("a label"),
        ),
        tier: None,
        reason:
            "the perp lane is not running: state a leverage on the binance demo account to start it"
                .into(),
        block: None,
        refusal_id: None,
    };

    // Before the twin is listed as stopped it runs: two accounts, one key each, and the bracket is refused.
    let handle = spawn(Arc::new(ArcSwap::from_pointee(snap)), None);
    assert_eq!(
        handle.engine_route_keys(),
        vec![
            vike_execution::testing::account_key("binance#PERP"),
            vike_execution::testing::account_key("binance")
        ]
    );
    assert!(
        crate::server::refusal::account_refusal(&bracket, &handle.engine_route_keys()).is_some()
    );

    // Listed as stopped it is no account of the exchange (as the core counts), and the bracket goes to the
    // venue's one account.
    handle.set_not_running(vec![stopped_twin]);
    assert_eq!(handle.engine_route_keys(), vec![vike_execution::testing::account_key("binance")]);
    assert_eq!(
        crate::server::refusal::account_refusal(&bracket, &handle.engine_route_keys()),
        None
    );
    // The blocks themselves are untouched: a stopped account's position is still shown.
    assert_eq!(handle.engine_blocks().len(), 2);
    handle.shutdown();
}
