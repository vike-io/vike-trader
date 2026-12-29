//! What `project` writes for each row: orders, held and emulated orders, core-held stops, positions, divergences, identity.

use super::*;

/// The identity block is threaded through the projection verbatim (split-plane B3), and its
/// absence stays absent — an identity-less node publishes exactly the old shape.
#[test]
fn project_threads_the_identity_through() {
    let snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let id = HubIdentityWire {
        name: "n".into(),
        strategy: "s".into(),
        params: "p".into(),
        live: false,
        build: "b".into(),
        advertise_addr: String::new(),
        priced_venues: None,
    };
    let wire = project(&snap, Some(&id), &[]);
    assert_eq!(wire.identity.as_ref().unwrap().strategy, "s");
    assert!(project(&snap, None, &[]).identity.is_none());
}

/// The armed core-held stops cross the projection whole (the row's `route_key` is the wire's `account`), and a
/// node that holds none writes no key at all: its frame is byte-identical to one from before the field.
#[test]
fn project_lists_the_armed_core_held_stops_and_writes_no_key_for_none() {
    let mut snap =
        CoreSnapshot::empty("polymarket", "TOK", vike_order_sessions::test_support::table());
    let none = serde_json::to_string(&project(&snap, None, &[])).expect("serializes");
    assert!(!none.contains("core_held_stops"), "{none}");

    snap.core_held_stops = vec![vike_execution::OrderEmulationStopView {
        arm_id: key("s0a3"),
        venue: Venue::Polymarket,
        symbol: "TOK".into(),
        route_key: vike_execution::testing::account_key("polymarket#ALT"),
        side: -1,
        qty: 4.0,
        trigger_price: 0.35,
        held: true,
        rearms: 0,
        order_client_id: Some(key("op1")),
    }];
    let wire = project(&snap, None, &[]);
    assert_eq!(
        wire.core_held_stops,
        vec![OrderEmulationStopViewWire {
            arm_id: key("s0a3"),
            venue: "polymarket".into(),
            symbol: "TOK".into(),
            account: "polymarket#ALT".into(),
            side: -1,
            qty: 4.0,
            trigger_price: 0.35,
            held: true,
            rearms: 0,
            order_client_id: Some(key("op1")),
        }]
    );
    let json = serde_json::to_string(&wire).expect("serializes");
    assert!(json.contains("\"held\":true") && !json.contains("rearms"), "{json}");
    assert!(
        json.contains("\"order_client_id\":\"op1\""),
        "the operator's id rides beside the arm id: {json}"
    );
}

/// Every emulated order crosses the projection field for field (decision 0275): the account through its label,
/// the peg as its anchor's word; a node that emulates none writes no key.
#[test]
fn project_lists_the_emulated_orders_and_writes_no_key_for_none() {
    use vike_model::accounts::account_keys::AccountLabel;
    let mut snap =
        CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
    let none = serde_json::to_string(&project(&snap, None, &[])).expect("serializes");
    assert!(!none.contains("emulated_orders"), "{none}");

    snap.emulated_orders = vec![vike_execution::OrderEmulationView {
        id: key("c-9"),
        venue: Venue::Bybit.into(),
        account: Some(AccountLabel::parse("ALT").expect("a label")),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        kind: Some(vike_execution::OrderEmulationViewKind::Chase),
        reduce_only: false,
        trigger: None,
        price: None,
        trail: None,
        peg: Some(vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Mid, offset: -0.5 }),
        display_quantity: None,
        filled: 0.25,
        average_price: 60_000.0,
        child: Some(key("c-9-2")),
        waiting_says: None,
        rearms: 2,
        held: false,
        order_client_id: Some(key("op9")),
        mount: None,
    }];
    assert_eq!(
        project(&snap, None, &[]).emulated_orders,
        vec![OrderEmulationViewWire {
            id: key("c-9"),
            venue: vike_model::Named::Known(Venue::Bybit),
            account: Some(AccountLabel::parse("ALT").expect("a label")),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            kind: vike_model::Named::Known(vike_execution::OrderEmulationViewKind::Chase),
            reduce_only: false,
            trigger: None,
            price: None,
            trail: None,
            peg: Some(vike_tradehub_client::wire::OrderPegViewWire {
                anchor: vike_model::Named::Known(vike_model::OrderPegAnchor::Mid),
                offset: -0.5
            }),
            display_quantity: None,
            filled: 0.25,
            average_price: 60_000.0,
            child: Some(key("c-9-2")),
            waiting_says: None,
            rearms: 2,
            held: false,
            order_client_id: Some(key("op9")),
            mount: None,
        }]
    );
}

/// The projection carries the rendered fields the GUI needs: seq, venue/symbol, trading state,
/// equity, and each order (with its status rendered to a string).
#[test]
fn project_maps_the_rendered_fields() {
    let mut snap =
        CoreSnapshot::empty("polymarket", "TOK", vike_order_sessions::test_support::table());
    snap.sequence = 7;
    snap.trading_state = TradingState::Reducing;
    snap.portfolio.equity_total = 1234.5;
    snap.orders.push(std::sync::Arc::new(OrderView {
        data_delay: None,
        order_client_id: key("c-1"),
        venue: Venue::Polymarket.into(),
        account: None,
        symbol: "TOK".into(),
        side: 1,
        qty: 20.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(0.4),
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
        venue_order_id: Some("v-9".into()),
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
    }));

    let wire = project(&snap, None, &[]);
    assert_eq!(wire.sequence, 7);
    assert_eq!(wire.venue, vike_model::Named::Known(Venue::Polymarket));
    assert_eq!(wire.symbol, "TOK");
    assert_eq!(wire.trading_state, TradingState::Reducing);
    assert_eq!(wire.equity_total.to_bits(), 1234.5_f64.to_bits());
    assert_eq!(wire.orders.len(), 1);
    assert_eq!(wire.orders[0].order_client_id, key("c-1"));
    assert_eq!(
        wire.orders[0].status,
        vike_model::Named::Known(vike_model::OrderStatus::Accepted),
        "status is copied, written as its FSM word (`as_str`)"
    );
    // A refusal crosses as its error (`project_carries_a_refused_orders_error`).
    assert_eq!(wire.orders[0].error, None);
}

/// **A held divergence crosses the observe wire with its kind as the variant name, byte for byte** (B1.03:
/// the view holds the typed `ReconcileDivergenceKind`, the wire row its word, the text the row carried when the
/// view held `format!("{:?}")`).
#[test]
fn a_held_divergence_projects_its_kind_word_byte_for_byte() {
    let row = ReconcileAlertView {
        id: 7,
        kind: vike_model::ReconcileDivergenceKind::PositionDrift,
        detail: "long 2".to_string(),
        detail_says: None,
        proposed_event_count: 1,
        account: vike_execution::testing::account_key("bybit#DEMO"),
        fill_symbol: None,
        fill_qty: 0.0,
    };
    assert_eq!(
        serde_json::to_string(&project_reconcile_alert(&row)).expect("the row encodes"),
        r#"{"id":7,"account":"bybit#DEMO","kind":"PositionDrift","proposed_event_count":1}"#
    );
}

/// **Row R of the typed observe wire**: a held divergence's detail crosses as its twin alone (`detail_says`; protocol 6
/// dropped the words beside it), which says the very words back through the generated table (what a screen runs);
/// pinned at its bytes: a held divergence's id carrying what it is as a nested error.
#[test]
fn a_held_divergence_detail_rides_with_a_twin_that_says_it_back() {
    use vike_execution::recon::{NoteExecutionRecon, NoteExecutionReconWhat};
    let what = NoteExecutionReconWhat::OrphanLocalOrder { order: "c-1".into() };
    let note = NoteExecutionRecon::Held { what };
    let row = ReconcileAlertView {
        id: 7,
        kind: vike_model::ReconcileDivergenceKind::OrphanLocalOrder,
        detail: note.to_string(),
        detail_says: Some(note.kept()),
        proposed_event_count: 0,
        account: vike_execution::testing::account_key("bybit#DEMO"),
        fill_symbol: None,
        fill_qty: 0.0,
    };
    let wire = project_reconcile_alert(&row);
    let back = wire
        .detail_says
        .as_ref()
        .map(|k| vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &k.code()));
    assert_eq!(back.as_deref(), Some("order_client_id=c-1"), "the twin says the words back");
    let json = serde_json::to_string(&wire).expect("the row encodes");
    assert_eq!(
        json,
        r#"{"id":7,"account":"bybit#DEMO","kind":"OrphanLocalOrder","detail_says":{"id":5975058278523057825,"params":[{"error":{"id":15933938992346141299,"params":[{"order":"c-1"}]}}]},"proposed_event_count":0}"#
    );
    let read: ReconcileAlertViewWire = serde_json::from_str(&json).expect("round trip");
    assert_eq!(read, wire);
}

/// An order on a labelled account publishes its label, and a default-account order publishes no
/// key at all (its bytes are what they always were).
#[test]
fn a_published_order_names_its_account_only_when_labelled() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let order = |account| vike_execution::OrderView {
        data_delay: None,
        order_client_id: key("c-1"),
        venue: Venue::Binance.into(),
        account,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(99.0),
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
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
    snap.orders = vec![std::sync::Arc::new(order(
        vike_model::accounts::account_keys::AccountLabel::parse("SUB").ok(),
    ))];
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("serializes");
    assert!(json.contains("\"account\":\"SUB\""), "{json}");
    snap.orders = vec![std::sync::Arc::new(order(None))];
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("serializes");
    assert!(!json.contains("\"account\""), "{json}");
}

/// Decision 0140: an order's recorded delay label rides the wire as its WORD, and an unlabelled
/// order publishes no key at all (an old reader's bytes, and the golden below, are unchanged).
#[test]
fn a_published_order_carries_its_delay_label_as_a_word_and_an_unlabelled_one_no_key() {
    let mut snap =
        CoreSnapshot::empty("ibkr", "AAPL.SMART.USD", vike_order_sessions::test_support::table());
    let order = |data_delay| vike_execution::OrderView {
        data_delay,
        order_client_id: key("c-1"),
        venue: Venue::Ibkr.into(),
        account: None,
        symbol: "AAPL.SMART.USD".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(190.0),
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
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
    for (label, word) in [
        (vike_model::StreamDelay::DELAYED, "delayed"),
        (vike_model::StreamDelay::Frozen, "frozen"),
        (vike_model::StreamDelay::RealTime, "real-time"),
    ] {
        snap.orders = vec![std::sync::Arc::new(order(Some(label)))];
        let wire = project(&snap, None, &[]);
        assert_eq!(wire.orders[0].data_delay, Some(vike_model::Named::Known(label)));
        let json = serde_json::to_string(&wire).expect("serializes");
        assert!(json.contains(&format!("\"data_delay\":\"{word}\"")), "{json}");
    }
    snap.orders = vec![std::sync::Arc::new(order(None))];
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("serializes");
    assert!(!json.contains("data_delay"), "{json}");
}

/// A resting trailing order publishes its trail and limit offset (its activation is its trigger price); any other
/// kind publishes neither key, a `trail` it carries for a backtest included, so its bytes are the frame from before.
#[test]
fn a_published_trailing_order_carries_its_trail_and_offset_and_no_other_kind_does() {
    let mut snap =
        CoreSnapshot::empty("okx", "BTC-USDT-SWAP", vike_order_sessions::test_support::table());
    let order = |order_type| vike_execution::OrderView {
        data_delay: None,
        order_client_id: key("c-1"),
        venue: Venue::Okx.into(),
        account: None,
        symbol: "BTC-USDT-SWAP".into(),
        side: -1,
        qty: 1.0,
        order_type,
        price: None,
        trigger_price: Some(70_000.0),
        status: vike_model::OrderStatus::Accepted,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: Some(50.0),
        limit_offset: Some(5.0),
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    };
    snap.orders = vec![std::sync::Arc::new(order(vike_model::OrderType::TrailingLimit))];
    let wire = project(&snap, None, &[]);
    let o = &wire.orders[0];
    assert_eq!((o.trail, o.limit_offset, o.trigger_price), (Some(50.0), Some(5.0), Some(70_000.0)));
    snap.orders = vec![std::sync::Arc::new(order(vike_model::OrderType::Stop))];
    let json = serde_json::to_string(&project(&snap, None, &[])).expect("serializes");
    assert!(!json.contains("\"trail\"") && !json.contains("\"limit_offset\""), "{json}");
}

/// A refused order's `error` crosses the wire (`OrderViewWire::error`), and an order without one puts nothing there.
#[test]
fn project_carries_a_refused_orders_error() {
    let mut snap =
        CoreSnapshot::empty("ctrader", "EURUSD", vike_order_sessions::test_support::table());
    let order = |order_client_id: &str, error: Option<vike_errors::KeptError>| OrderView {
        data_delay: None,
        order_client_id: key(order_client_id),
        venue: Venue::Ctrader.into(),
        account: None,
        symbol: "EURUSD".into(),
        side: 1,
        qty: 1000.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.1),
        trigger_price: None,
        status: vike_model::OrderStatus::Rejected,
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
        error,
        reduce_only: false,
        mount: None,
    };
    let code =
        vike_errors::KeptError::from(vike_model::RefusalOrderDenial::MountStopped.error_code());
    snap.orders.push(std::sync::Arc::new(order("c-1", Some(code.clone()))));
    snap.orders.push(std::sync::Arc::new(order("c-2", None)));

    let wire = project(&snap, None, &[]);
    assert_eq!((&wire.orders[0].error, &wire.orders[1].error), (&Some(code), &None));
    let json = serde_json::to_string(&wire.orders[1]).expect("serializes");
    assert!(!json.contains("\"error\""), "{json}");
}

/// An order the core HOLDS until its release reaches the wire with its account and its release, the price
/// condition as a side and a level (the wire's condition reads the order's own symbol); a held bracket exit
/// keeps the bytes it always had (no `account`, no `release` key).
#[test]
fn a_time_held_order_projects_its_account_and_release() {
    use vike_model::accounts::account_keys::AccountLabel;
    use vike_model::{OrderRelease, OrderReleasePrice, OrderReleasePriceSide};
    use vike_tradehub_client::wire::{OrderReleasePriceWire, OrderReleaseViewWire};
    let mut held = OrderHeldView {
        order_client_id: key("h-1"),
        venue: Venue::Binance.into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        trigger_price: None,
        parent_order_id: None,
        account: AccountLabel::parse("ALT").ok(),
        release: Some(OrderRelease {
            at: 4_097_217_600_000,
            price: Some(OrderReleasePrice {
                symbol: "BTCUSDT".into(),
                level: 85.0,
                side: OrderReleasePriceSide::Below,
                venue: None,
            }),
        }),
        waiting_says: Some(std::sync::Arc::new(
            vike_core::NoteCoreHeldWait::PriceMissing {
                symbol: "BTCUSDT".into(),
                venue: Venue::Binance,
            }
            .error_code()
            .into(),
        )),
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    };
    let wire = project_held(&held);
    assert_eq!(wire.account.map(|a| a.to_string()).as_deref(), Some("ALT"));
    assert_eq!(
        wire.waiting_words(vike_errors::HubKey::LOCAL).as_deref(),
        Some("no price of BTCUSDT on binance on this node yet"),
        "why it still waits rides beside the release, as its twin"
    );
    assert_eq!(
        wire.release,
        Some(OrderReleaseViewWire {
            at: 4_097_217_600_000,
            price: Some(OrderReleasePriceWire::Below(85.0)),
            symbol: None,
        })
    );
    assert_eq!(wire.release_venue, None, "a condition on the order's own venue names none");
    // A strategy's order held on ANOTHER symbol's price names that symbol on the wire.
    let mut on_eth = held.clone();
    on_eth.release = on_eth.release.map(|mut r| {
        r.price = r.price.map(|mut c| {
            c.symbol = "ETHUSDT".into();
            c
        });
        r
    });
    assert_eq!(project_held(&on_eth).release.and_then(|r| r.symbol).as_deref(), Some("ETHUSDT"));
    held.account = None;
    held.release = None;
    held.waiting_says = None;
    let exit = serde_json::to_string(&project_held(&held)).expect("serialises");
    assert!(
        !exit.contains("account") && !exit.contains("release") && !exit.contains("waiting"),
        "{exit}"
    );
}

/// A held order whose release reads ANOTHER venue's price (decision 0267's 2.13) names that venue as the row's
/// READING `release_venue`, and NEVER inside its `OrderReleaseWire` (an older client's `deny_unknown_fields` there would
/// fail its whole frame); its condition's symbol is named, being another than the order's own.
#[test]
fn a_held_order_read_on_another_venue_names_the_venue_beside_its_release() {
    use vike_model::{OrderRelease, OrderReleasePrice, OrderReleasePriceSide};
    let held = OrderHeldView {
        order_client_id: key("h-x"),
        venue: Venue::Ibkr.into(),
        symbol: "AAPL.SMART.USD".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(190.0),
        trigger_price: None,
        parent_order_id: None,
        account: None,
        release: Some(OrderRelease {
            at: 4_097_217_600_000,
            price: Some(OrderReleasePrice {
                symbol: "BTCUSDT".into(),
                level: 100_000.0,
                side: OrderReleasePriceSide::Above,
                venue: Some(vike_model::Venue::Binance),
            }),
        }),
        waiting_says: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    };
    let wire = project_held(&held);
    assert_eq!(wire.release_venue, Some(vike_model::Named::Known(Venue::Binance)));
    let release = wire.release.expect("the release");
    assert_eq!(release.symbol.map(|s| s.as_str()), Some("BTCUSDT"));
    let json = serde_json::to_value(&wire).expect("serialises");
    assert_eq!(json["release_venue"], "binance");
    assert!(json["release"].get("venue").is_none(), "{json}");
}

/// A resting order carries the attributes wave's readings (its attributes, its percent trail, its adjustment and the
/// release it rests at its venue with), each as its wire mirror; an order with none of them publishes none of the
/// keys, so its bytes are the frame from before.
#[test]
fn a_published_order_carries_its_attributes_percent_trail_adjustment_and_release() {
    use vike_model::{OrderAttributes, OrderRelease, OrderStopAdjust, OrderStopAdjustTo};
    use vike_tradehub_client::wire::OrderReleaseViewWire;
    let mut snap =
        CoreSnapshot::empty("ibkr", "AAPL.SMART.USD", vike_order_sessions::test_support::table());
    let order = |order_type| vike_execution::OrderView {
        data_delay: None,
        order_client_id: key("c-1"),
        venue: Venue::Ibkr.into(),
        account: None,
        symbol: "AAPL.SMART.USD".into(),
        side: -1,
        qty: 1.0,
        order_type,
        price: Some(190.0),
        trigger_price: Some(180.0),
        status: vike_model::OrderStatus::Accepted,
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
    let attributes = OrderAttributes {
        all_or_none: true,
        sweep_to_fill: false,
        discretionary_amount: Some(0.05),
    };
    let adjust = OrderStopAdjust {
        at: 200.0,
        to: OrderStopAdjustTo::StopLimit { stop: 185.0, limit: 184.0 },
    };
    snap.orders = vec![
        std::sync::Arc::new(vike_execution::OrderView {
            attributes: Some(attributes),
            release: Some(OrderRelease { at: 4_097_217_600_000, price: None }),
            ..order(vike_model::OrderType::Limit)
        }),
        std::sync::Arc::new(vike_execution::OrderView {
            trail_percent: Some(1.5),
            ..order(vike_model::OrderType::Trailing)
        }),
        std::sync::Arc::new(vike_execution::OrderView {
            adjust: Some(adjust),
            ..order(vike_model::OrderType::Stop)
        }),
    ];
    let wire = project(&snap, None, &[]);
    assert_eq!(
        wire.orders[0].attributes,
        Some(OrderAttributes {
            all_or_none: true,
            sweep_to_fill: false,
            discretionary_amount: Some(0.05)
        })
    );
    assert_eq!(
        wire.orders[0].release,
        Some(OrderReleaseViewWire { at: 4_097_217_600_000, price: None, symbol: None })
    );
    assert_eq!(wire.orders[1].trail_percent, Some(1.5));
    assert_eq!(
        wire.orders[2].adjust,
        Some(OrderStopAdjust {
            at: 200.0,
            to: OrderStopAdjustTo::StopLimit { stop: 185.0, limit: 184.0 }
        })
    );
    snap.orders = vec![std::sync::Arc::new(order(vike_model::OrderType::Limit))];
    let plain = serde_json::to_value(&project(&snap, None, &[]).orders[0]).expect("serialises");
    for key in ["attributes", "trail_percent", "adjust", "release"] {
        assert!(plain.get(key).is_none(), "{key}: {plain}");
    }
}

/// A HELD order carries its terms as a resting order does (its attributes, its percent trail, its adjustment and its
/// display), and a resting order its display (zero: a HIDDEN order); a row without them publishes none of the keys.
#[test]
fn a_held_order_projects_its_terms_and_a_resting_order_its_display() {
    use vike_model::{OrderAttributes, OrderStopAdjust, OrderStopAdjustTo};
    let attributes = OrderAttributes { all_or_none: true, ..Default::default() };
    let held = OrderHeldView {
        order_client_id: key("h-1"),
        venue: Venue::Ibkr.into(),
        symbol: "AAPL.SMART.USD".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Trailing,
        price: None,
        trigger_price: Some(180.0),
        parent_order_id: None,
        account: None,
        release: Some(vike_model::OrderRelease { at: 4_097_217_600_000, price: None }),
        waiting_says: None,
        attributes: Some(attributes),
        trail_percent: Some(1.5),
        adjust: Some(OrderStopAdjust { at: 200.0, to: OrderStopAdjustTo::Stop { stop: 195.0 } }),
        display_quantity: Some(0.0),
        reduce_only: false,
        mount: None,
    };
    let wire = project_held(&held);
    let shown = OrderAttributes { all_or_none: true, ..Default::default() };
    assert_eq!(wire.attributes, Some(shown));
    assert_eq!(wire.trail_percent, Some(1.5));
    assert_eq!(
        wire.adjust,
        Some(OrderStopAdjust { at: 200.0, to: OrderStopAdjustTo::Stop { stop: 195.0 } })
    );
    assert_eq!(wire.display_quantity, Some(0.0));
    let plain = OrderHeldView {
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        ..held
    };
    let json = serde_json::to_value(project_held(&plain)).expect("serialises");
    for key in ["attributes", "trail_percent", "adjust", "display_quantity"] {
        assert!(json.get(key).is_none(), "{key}: {json}");
    }

    let order = |display_qty| OrderView {
        data_delay: None,
        order_client_id: key("c-1"),
        venue: Venue::Ibkr.into(),
        account: None,
        symbol: "AAPL.SMART.USD".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(190.0),
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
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
        display_quantity: display_qty,
        error: None,
        reduce_only: false,
        mount: None,
    };
    let shown = |o: &OrderView| project_order(o);
    assert_eq!(shown(&order(Some(0.0))).display_quantity, Some(0.0));
    assert_eq!(shown(&order(Some(2.0))).display_quantity, Some(2.0), "an iceberg's slice");
    let bare = serde_json::to_value(shown(&order(None))).expect("serialises");
    assert!(bare.get("display_quantity").is_none(), "{bare}");
}

/// **The node says which source priced each position, and nothing for one it could not price** (top layers wave 3):
/// the core's `PositionView::mark_source` crosses as its word, so a client tells an unpriced position's 0.0 P/L
/// from a flat one, and an unpriced position writes no key at all.
#[test]
fn a_position_crosses_with_the_source_that_priced_it() {
    let priced = vike_execution::PositionView {
        mark_source: Some(vike_execution::PriceSource::LastTrade),
        ..vike_execution::testing::position_view("bybit", "BTCUSDT", 0.5)
    };
    let unpriced = vike_execution::PositionView {
        mark_source: None,
        ..vike_execution::testing::position_view("bybit", "WIFUSDT", 3.0)
    };
    assert_eq!(
        project_position(&priced).mark_source.map(|s| s.to_string()).as_deref(),
        Some("last_trade")
    );
    assert_eq!(project_position(&unpriced).mark_source, None);
    let bytes = serde_json::to_string(&project_position(&unpriced)).expect("encodes");
    assert!(!bytes.contains("mark_source"), "{bytes}");
}

/// **Rows H and E of the typed observe wire**: a held or an emulated row's wait crosses as its twin alone
/// (`waiting_says`; protocol 6 dropped the words beside it), which says the very words back through the generated
/// table (what a screen runs) for every wait at edge values; the twin is pinned at its bytes, and a row that does not
/// wait writes no key.
#[test]
fn the_waiting_words_ride_with_a_twin_that_says_them_back() {
    use std::sync::Arc;
    use vike_core::{NoteCoreEmulatedWait, NoteCoreHeldWait};
    use vike_model::accounts::account_keys::AccountRef;
    use vike_model::{MountId, OrderClientId};
    let says_back = |words: String, says: &Option<vike_errors::KeptError>| {
        let back = says
            .as_ref()
            .map(|k| vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &k.code()));
        assert_eq!(back, Some(words), "the twin says the words back");
    };
    let twin = |code: vike_errors::ErrorCode| Some(Arc::new(vike_errors::KeptError::from(code)));
    let symbols = [vike_marketdata::Symbol::EMPTY, "BTCUSDT".into(), "ЖЁЛТЫЙ-PERP".into()];
    let routes = [
        AccountRef::sole_account_of(Venue::Okx),
        AccountRef::from_word("bybit#ALT").expect("a key"),
    ];
    let mut held_waits = Vec::new();
    let mut emulated_waits = vec![NoteCoreEmulatedWait::HeldForFirstPass];
    for symbol in symbols {
        for venue in [Venue::Binance, Venue::Okx] {
            for (age_s, max_s) in [(0, 0), (-1, 60), (i64::MAX, u64::MAX), (i64::MIN, 1)] {
                held_waits.push(NoteCoreHeldWait::PriceStale { venue, symbol, age_s, max_s });
            }
            held_waits.push(NoteCoreHeldWait::PriceMissing { symbol, venue });
            held_waits.push(NoteCoreHeldWait::NoVenueAccount { venue, symbol });
            emulated_waits.push(NoteCoreEmulatedWait::NoFreshTouch { symbol, venue });
        }
        for account in routes {
            held_waits.push(NoteCoreHeldWait::NoEngine { account, symbol });
        }
    }
    for account in routes {
        emulated_waits.push(NoteCoreEmulatedWait::AccountDown { account });
    }
    for mount in ["maker_a", "ЖЁЛТЫЙ_mount"] {
        emulated_waits.push(NoteCoreEmulatedWait::NotMounted { mount: MountId::new(mount) });
    }
    for child in ["", "vk-1-abc", "ЖЁЛТЫЙ-7"] {
        let child = OrderClientId::new(child);
        emulated_waits.push(NoteCoreEmulatedWait::ChildUnconfirmed { child });
    }
    let held = OrderHeldView {
        order_client_id: key("h-w"),
        venue: Venue::Binance.into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        trigger_price: None,
        parent_order_id: None,
        account: None,
        release: None,
        waiting_says: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    };
    for wait in &held_waits {
        let view = OrderHeldView { waiting_says: twin(wait.error_code()), ..held.clone() };
        let wire = project_held(&view);
        says_back(wait.to_string(), &wire.waiting_says);
    }
    let mut snap =
        CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
    let emulated = vike_execution::OrderEmulationView {
        id: key("e-w"),
        venue: Venue::Bybit.into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        kind: Some(vike_execution::OrderEmulationViewKind::Stop),
        reduce_only: true,
        trigger: Some(95.0),
        price: None,
        trail: None,
        peg: None,
        display_quantity: None,
        filled: 0.0,
        average_price: 0.0,
        child: None,
        waiting_says: None,
        rearms: 0,
        held: false,
        order_client_id: None,
        mount: None,
    };
    snap.emulated_orders = emulated_waits
        .iter()
        .map(|wait| vike_execution::OrderEmulationView {
            waiting_says: twin(wait.error_code()),
            ..emulated.clone()
        })
        .collect();
    let rows = project(&snap, None, &[]).emulated_orders;
    assert_eq!(rows.len(), emulated_waits.len());
    for (row, wait) in rows.iter().zip(&emulated_waits) {
        says_back(wait.to_string(), &row.waiting_says);
    }

    // The bytes: the twin, its id the word's number and its params the note's, in order.
    let missing =
        NoteCoreHeldWait::PriceMissing { symbol: "BTCUSDT".into(), venue: Venue::Binance };
    let view = OrderHeldView { waiting_says: twin(missing.error_code()), ..held.clone() };
    let json = serde_json::to_string(&project_held(&view)).expect("serialises");
    assert!(
        json.contains(
            r#""waiting_says":{"id":109862240945458256,"params":[{"symbol":"BTCUSDT"},{"venue":1}]}"#
        ),
        "{json}"
    );
    assert!(!json.contains("\"waiting\""), "no words beside the twin: {json}");
    let back: OrderHeldViewWire = serde_json::from_str(&json).expect("round trip");
    assert_eq!(back, project_held(&view));
    let first = serde_json::to_value(&rows[0]).expect("serialises");
    assert!(first.get("waiting").is_none(), "{first}");
    assert_eq!(first["waiting_says"], serde_json::json!({ "id": 9_608_843_375_924_865_838_u64 }));
    // No wait, no twin: the row is the frame from before.
    let quiet = serde_json::to_string(&project_held(&held)).expect("serialises");
    assert!(!quiet.contains("waiting"), "{quiet}");
}
