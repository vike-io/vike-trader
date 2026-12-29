//! What an order row says past its price: a HELD order's release, its terms, a hidden display, the EMULATED block.

use super::*;

/// **W-1, the held row: the CLI's own `HELD` is no wire word.** A row the node holds is told by where it came from (the
/// frame's held list), never by a status spelled `HELD`: an order at a venue whose status word is `HELD` (no status this
/// build reads, kept and shown) keeps its venue's release as a term and is no held row.
#[test]
fn a_wire_status_spelled_held_is_no_held_row() {
    use vike_tradehub_client::wire::OrderReleaseViewWire;
    let mut o = order("v", "ibkr", "AAPL");
    o.status = "HELD".into();
    o.release = Some(OrderReleaseViewWire { at: 4_097_217_600_000, price: None, symbol: None });
    let row = order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![o]), None, None).remove(0);
    assert_eq!(row.status_word(), "HELD");
    assert_eq!(row.held_cell(), None);
    assert!(row.terms().is_some_and(|t| t.starts_with("releases at")), "{:?}", row.terms());
}

/// An order the node HOLDS until its release is listed after the venue's orders, in `trade order ls` (human and
/// `--json`) and in the REPL's `orders`, as `HELD` with what it waits for; a held bracket exit (no release) stays
/// out, as it always has, and a plain row's JSON gains no key.
#[test]
fn a_held_order_is_listed_as_held_with_its_release() {
    use vike_tradehub_client::wire::{
        OrderHeldViewWire, OrderReleasePriceWire, OrderReleaseViewWire, OrderReleaseWire,
    };
    let held = |order_client_id: &str, release| OrderHeldViewWire {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        order_type: vike_model::OrderType::from_stored("limit"),
        price: Some(90.0),
        trigger_price: None,
        parent_order_id: None,
        account: Some(vike_tradehub_client::wire::account_label(Some("ALT"))),
        release,
        waiting_says: None,
        release_venue: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    };
    let at = 4_097_217_600_000; // 2099-11-01T12:00:00Z
    let mut s = snap_with(vec![order("a", "binance", "BTCUSDT")]);
    s.held_exits = vec![
        held(
            "h1",
            Some(OrderReleaseViewWire {
                at,
                price: Some(OrderReleasePriceWire::Below(85.0)),
                symbol: None,
            }),
        ),
        held("exit", None),
    ];
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    assert_eq!(rows.iter().map(|r| r.order_client_id.as_str()).collect::<Vec<_>>(), ["a", "h1"]);
    assert_eq!(
        (rows[1].status_word().as_str(), rows[1].account.and_then(|l| l.text())),
        (HELD, Some("ALT"))
    );
    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    assert!(
        table.ends_with("held until 2099-11-01T12:00:00Z and the price at or below 85"),
        "{table}"
    );
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert!(v[0].get("release").is_none(), "a plain row keeps its keys: {}", v[0]);
    assert_eq!(v[1]["release"], serde_json::json!({"at": at, "price": {"below": 85.0}}));
    let repl = crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &s, None);
    assert!(repl.contains(" HELD "), "{repl}");
    assert!(
        repl.ends_with("held until 2099-11-01T12:00:00Z and the price at or below 85"),
        "{repl}"
    );
    assert!(!repl.contains("exit"), "a bracket exit stays out: {repl}");
    // A condition on ANOTHER symbol says whose price it waits for.
    let other = OrderReleaseWire {
        at,
        price: Some(OrderReleasePriceWire::Above(3500.0)),
        symbol: Some("ETHUSDT".into()),
        venue: None,
    };
    assert_eq!(
        held_words(&other),
        "held until 2099-11-01T12:00:00Z and the price of ETHUSDT at or above 3500"
    );
    assert!(v[1].get("waiting").is_none(), "nothing to say yet, no key: {}", v[1]);
    // Its time came and it has no fresh price: why it still waits follows what it waits for, in the
    // table and the REPL, and in its OWN json key (`reason` is a refusal's and stays empty).
    let why = "no price of BTCUSDT on binance on this node yet";
    let wait =
        vike_errors_table::entry_of_word("core.held_release.wait.price_missing").expect("known");
    s.held_exits[0].waiting_says = Some(
        vike_errors::ErrorCode::of(
            wait.id,
            [
                vike_errors::ParamValue::text("BTCUSDT"),
                vike_errors::ParamValue::Venue(vike_model::Venue::Binance.code()),
            ],
        )
        .into(),
    );
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let said =
        format!("held until 2099-11-01T12:00:00Z and the price at or below 85; waiting: {why}");
    assert!(table.ends_with(&said), "{table}");
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!((v[1]["waiting"].as_str(), v[1]["reason"].is_null()), (Some(why), true), "{}", v[1]);
    assert!(v[0].get("waiting").is_none(), "a plain row keeps its keys: {}", v[0]);
    let repl = crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &s, None);
    assert!(repl.ends_with(&said), "{repl}");
}

/// **A held order whose condition reads ANOTHER venue's price names that venue** (decision 0267's 2.13): the
/// HELD row's `release_venue` reading is folded back into its release, so `trade order ls` and the REPL's
/// `orders` print `releases at <t> once BTCUSDT on binance is at or above 100000`, then why it still waits; the
/// `--json` row carries the venue inside its `release`, and a row whose condition reads its own venue keeps its
/// words and its keys.
#[test]
fn a_held_order_on_another_venues_price_names_the_venue_and_why_it_waits() {
    use vike_tradehub_client::wire::{OrderHeldViewWire, OrderReleasePriceWire};
    let at = 4_097_217_600_000; // 2099-11-01T12:00:00Z
    let held = OrderHeldViewWire {
        order_client_id: vike_order_sessions::test_support::key("h1"),
        venue: "ibkr".into(),
        symbol: "AAPL".into(),
        side: 1,
        qty: 2.0,
        order_type: vike_model::OrderType::from_stored("limit"),
        price: Some(190.0),
        trigger_price: None,
        parent_order_id: None,
        account: None,
        release: Some(OrderReleaseViewWire {
            at,
            price: Some(OrderReleasePriceWire::Above(100_000.0)),
            symbol: Some("BTCUSDT".into()),
        }),
        waiting_says: Some(
            vike_errors::ErrorCode::of(
                vike_errors_table::entry_of_word("core.held_release.wait.price_missing")
                    .expect("known")
                    .id,
                [
                    vike_errors::ParamValue::text("BTCUSDT"),
                    vike_errors::ParamValue::Venue(vike_model::Venue::Binance.code()),
                ],
            )
            .into(),
        ),
        release_venue: Some("binance".into()),
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    };
    let mut s = snap_with(vec![]);
    s.held_exits = vec![held.clone()];
    let words = "releases at 2099-11-01T12:00:00Z once BTCUSDT on binance is at or above 100000; \
                 waiting: no price of BTCUSDT on binance on this node yet";
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    assert!(
        rows_table(vike_errors::HubKey::LOCAL, &rows).ends_with(words),
        "{}",
        rows_table(vike_errors::HubKey::LOCAL, &rows)
    );
    let repl = crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &s, None);
    assert!(repl.ends_with(words), "the REPL reads the same row: {repl}");
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(v[0]["release"]["venue"], "binance", "{v}");
    assert_eq!(v[0]["waiting"], "no price of BTCUSDT on binance on this node yet");
    assert!(v[0]["reason"].is_null(), "{v}");

    // Its own venue's price: no reading, the words and the keys it always had.
    s.held_exits = vec![OrderHeldViewWire { release_venue: None, waiting_says: None, ..held }];
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    assert!(
        rows_table(vike_errors::HubKey::LOCAL, &rows).ends_with(
            "held until 2099-11-01T12:00:00Z and the price of BTCUSDT at or above 100000"
        ),
        "{}",
        rows_table(vike_errors::HubKey::LOCAL, &rows)
    );
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert!(v[0]["release"].get("venue").is_none(), "{v}");
}

/// **A resting order shows the terms of this wave** (`OrderViewWire`'s readings): a percent trail, a limit
/// order's attributes, a stop's adjustment not yet made and the time release its venue holds, in the last cell
/// of `trade order ls` and the REPL's `orders`, and as their wire shapes on the `--json` row; a plain row keeps
/// its bytes.
#[test]
fn a_resting_order_shows_its_attributes_percent_trail_adjustment_and_release() {
    use vike_model::{OrderAttributes, OrderStopAdjust, OrderStopAdjustTo};
    use vike_tradehub_client::wire::OrderReleaseViewWire;
    let at = 4_097_217_600_000; // 2099-11-01T12:00:00Z
    let attributed = OrderViewWire {
        attributes: Some(OrderAttributes {
            all_or_none: true,
            sweep_to_fill: false,
            discretionary_amount: Some(0.5),
        }),
        release: Some(OrderReleaseViewWire { at, price: None, symbol: None }),
        ..order("l", "ibkr", "AAPL")
    };
    let trailing = OrderViewWire {
        order_type: vike_model::OrderType::from_stored("trailing_take_profit"),
        price: None,
        trail_percent: Some(1.5),
        limit_offset: Some(0.2),
        ..order("t", "ibkr", "AAPL")
    };
    let adjust = |to| OrderViewWire {
        order_type: vike_model::OrderType::from_stored("stop"),
        side: -1,
        price: None,
        trigger_price: Some(180.0),
        adjust: Some(OrderStopAdjust { at: 200.0, to }),
        ..order("s", "ibkr", "AAPL")
    };
    let rows = order_rows(
        vike_errors::HubKey::LOCAL,
        &snap_with(vec![
            attributed.clone(),
            trailing.clone(),
            adjust(OrderStopAdjustTo::Stop { stop: 195.0 }),
            order("p", "ibkr", "AAPL"),
        ]),
        None,
        None,
    );
    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let line = |order_client_id: &str| {
        table.lines().find(|l| l.starts_with(order_client_id)).expect(order_client_id).to_string()
    };
    assert!(
        line("l").ends_with(" all-or-none discretion=0.5 releases at 2099-11-01T12:00:00Z"),
        "{table}"
    );
    assert!(line("t").ends_with(" trail=1.5% offset=0.2"), "{table}");
    assert!(line("s").ends_with(" adjust at 200 to stop 195"), "{table}");
    assert!(line("p").ends_with(" -"), "a plain row keeps its cell: {table}");
    for (to, words) in [
        (OrderStopAdjustTo::StopLimit { stop: 195.0, limit: 194.0 }, "to stop-limit 195 limit 194"),
        (
            OrderStopAdjustTo::Trailing { stop: 195.0, trail: Some(2.0), trail_percent: None },
            "to trailing from 195 by 2",
        ),
        (
            OrderStopAdjustTo::Trailing { stop: 195.0, trail: None, trail_percent: Some(1.0) },
            "to trailing from 195 by 1%",
        ),
    ] {
        let one = rows_table(
            vike_errors::HubKey::LOCAL,
            &order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![adjust(to)]), None, None),
        );
        assert!(one.ends_with(&format!(" adjust at 200 {words}")), "{one}");
    }

    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(
        v[0]["attributes"],
        serde_json::json!({"all_or_none": true, "discretionary_amount": 0.5})
    );
    assert_eq!(v[0]["release"], serde_json::json!({"at": at}));
    assert_eq!((v[1]["trail_percent"].as_f64(), v[1]["trail"].is_null()), (Some(1.5), true));
    assert_eq!(v[2]["adjust"], serde_json::json!({"at": 200.0, "to": {"stop": {"stop": 195.0}}}));
    let plain = v[3].as_object().unwrap();
    for key in ["attributes", "trail_percent", "adjust", "release", "trail"] {
        assert!(!plain.contains_key(key), "a plain row grows no `{key}`: {}", v[3]);
    }

    let repl = crate::cmd::trade::orders_table(
        vike_errors::HubKey::LOCAL,
        &snap_with(vec![attributed, trailing]),
        None,
    );
    assert!(
        repl.contains("  all-or-none discretion=0.5 releases at 2099-11-01T12:00:00Z"),
        "{repl}"
    );
    assert!(repl.contains("  trail=1.5% offset=0.2"), "{repl}");
}

/// **A HELD order shows its terms** (the held row's readings: attributes, a percent trail, an adjustment, a display of
/// zero) after what it waits for and before why it still waits, in `trade order ls` and the REPL's `orders`, and as
/// their wire shapes on the `--json` row; a held row without them keeps its words (the held tests above).
#[test]
fn a_held_order_shows_its_terms_after_what_it_waits_for() {
    use vike_tradehub_client::wire::{OrderHeldViewWire, OrderReleasePriceWire};
    let at = 4_097_217_600_000; // 2099-11-01T12:00:00Z
    let limit = OrderHeldViewWire {
        order_client_id: vike_order_sessions::test_support::key("h1"),
        venue: "ibkr".into(),
        symbol: "AAPL".into(),
        side: 1,
        qty: 2.0,
        order_type: vike_model::OrderType::from_stored("limit"),
        price: Some(190.0),
        trigger_price: None,
        parent_order_id: None,
        account: None,
        release: Some(OrderReleaseViewWire {
            at,
            price: Some(OrderReleasePriceWire::Below(185.0)),
            symbol: None,
        }),
        waiting_says: said("no fresh price yet"),
        release_venue: None,
        attributes: Some(OrderAttributes { all_or_none: true, ..Default::default() }),
        trail_percent: None,
        adjust: None,
        display_quantity: Some(0.0),
        reduce_only: false,
        mount: None,
    };
    let trailing = OrderHeldViewWire {
        order_client_id: vike_order_sessions::test_support::key("h2"),
        order_type: vike_model::OrderType::from_stored("trailing"),
        price: None,
        trigger_price: Some(180.0),
        waiting_says: None,
        attributes: None,
        trail_percent: Some(1.5),
        display_quantity: None,
        ..limit.clone()
    };
    let stop = OrderHeldViewWire {
        order_client_id: vike_order_sessions::test_support::key("h3"),
        order_type: vike_model::OrderType::from_stored("stop"),
        trail_percent: None,
        adjust: Some(OrderStopAdjust { at: 200.0, to: OrderStopAdjustTo::Stop { stop: 195.0 } }),
        ..trailing.clone()
    };
    let mut s = snap_with(vec![]);
    s.held_exits = vec![limit, trailing, stop];
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let repl = crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &s, None);
    let until = "held until 2099-11-01T12:00:00Z and the price at or below 185";
    for (order_client_id, words) in [
        ("h1", format!("{until} all-or-none hidden; waiting: no fresh price yet")),
        ("h2", format!("{until} trail=1.5%")),
        ("h3", format!("{until} adjust at 200 to stop 195")),
    ] {
        let line = table.lines().find(|l| l.starts_with(order_client_id)).expect(order_client_id);
        assert!(line.ends_with(&words), "{table}");
        let line = repl
            .lines()
            .find(|l| l.trim_start().starts_with(order_client_id))
            .expect(order_client_id);
        assert!(line.ends_with(&words), "the REPL reads the same row: {repl}");
    }
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(v[0]["attributes"], serde_json::json!({"all_or_none": true}));
    assert_eq!(v[0]["hidden"], true, "{v}");
    assert_eq!(v[1]["trail_percent"], 1.5);
    assert_eq!(v[2]["adjust"], serde_json::json!({"at": 200.0, "to": {"stop": {"stop": 195.0}}}));
    assert!(v[1].get("hidden").is_none() && v[2].get("attributes").is_none(), "{v}");
}

/// **A resting order with a display of ZERO shows as HIDDEN** (`OrderViewWire::display_quantity`): `hidden` in the last
/// cell of `trade order ls` and the REPL's `orders`, `"hidden": true` on its `--json` row. An iceberg with a slice
/// above zero says nothing new, so its row keeps a plain row's bytes in all three, and a plain row grows no key.
#[test]
fn a_resting_display_of_zero_shows_hidden_and_an_iceberg_keeps_its_bytes() {
    let shown = |o: &OrderViewWire| {
        let snap = snap_with(vec![o.clone()]);
        let rows = order_rows(vike_errors::HubKey::LOCAL, &snap, None, None);
        (
            rows_table(vike_errors::HubKey::LOCAL, &rows),
            rows_json(vike_errors::HubKey::LOCAL, &rows, &[]),
            crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &snap, None),
        )
    };
    let hidden = OrderViewWire { display_quantity: Some(0.0), ..order("h", "ibkr", "AAPL") };
    let (table, json, repl) = shown(&hidden);
    assert!(table.ends_with(" hidden"), "{table}");
    assert!(repl.ends_with("  hidden"), "{repl}");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v[0]["hidden"], true, "{v}");

    let iceberg = OrderViewWire { display_quantity: Some(2.0), ..order("i", "ibkr", "AAPL") };
    assert_eq!(shown(&iceberg), shown(&order("i", "ibkr", "AAPL")), "an iceberg's bytes");
    let (table, json, _) = shown(&order("p", "ibkr", "AAPL"));
    assert!(table.ends_with(" -"), "a plain row keeps its cell: {table}");
    assert!(!json.contains("hidden"), "a plain row grows no key: {json}");
}

/// A working emulated order (a chase with a live child) and a trigger kind (a core-held stop), as the node lists
/// them (`CoreSnapshotWire::emulated_orders`).
fn emulated_snap() -> CoreSnapshotWire {
    use vike_tradehub_client::wire::{OrderEmulationViewWire, OrderPegViewWire};
    let mut s =
        snap_with(vec![order("c-77-3", "bybit", "BTCUSDT"), order("x", "bybit", "ETHUSDT")]);
    let chase = OrderEmulationViewWire {
        id: vike_order_sessions::test_support::key("c-77"),
        venue: "bybit".into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        kind: "chase".into(),
        reduce_only: false,
        trigger: None,
        price: None,
        trail: None,
        peg: Some(OrderPegViewWire { anchor: "mid".into(), offset: 0.5 }),
        display_quantity: None,
        filled: 0.4,
        average_price: 60_010.0,
        child: Some(vike_order_sessions::test_support::key("c-77-3")),
        waiting_says: None,
        rearms: 0,
        held: false,
        order_client_id: None,
        mount: None,
    };
    let stop = OrderEmulationViewWire {
        id: vike_order_sessions::test_support::key("s0a1"),
        venue: "ig".into(),
        account: Some(vike_tradehub_client::wire::account_label(Some("ALT"))),
        symbol: "CS.D.EURUSD.CFD.IP".into(),
        side: -1,
        qty: 2.0,
        kind: "stop".into(),
        reduce_only: true,
        trigger: Some(1.05),
        peg: None,
        filled: 0.0,
        average_price: 0.0,
        child: None,
        waiting_says: said("restored: held until its account's first reconcile pass"),
        rearms: 2,
        ..chase.clone()
    };
    s.emulated_orders = vec![chase, stop];
    s
}

/// **ONE EMULATED block lists every emulated order once** (decision 0275): its kind, id, account, terms, filled at
/// its average, child and waiting words, below the orders in `trade order ls` and the REPL's `orders`; the child
/// row of `orders` says whose child it is, and `--json` carries each emulated order as a row with its `emulated`
/// kind word and the child with `child_of`. A node that emulates nothing prints no block.
#[test]
fn the_emulated_block_lists_each_emulated_order_once_and_marks_the_child() {
    let s = emulated_snap();
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    let emulated = emulated_rows(&s, None, None);
    let table = emulated_table(vike_errors::HubKey::LOCAL, &emulated);
    let lines: Vec<&str> = table.lines().collect();
    assert!(lines[0].starts_with("EMULATED") && lines[1].starts_with("ID "), "{table}");
    assert_eq!(lines.len(), 4, "a title, a header, one row each:\n{table}");
    for part in [
        "c-77",
        "chase",
        "bybit",
        "BTCUSDT",
        "buy",
        "peg=mid+0.5",
        "0.4 @ 60010",
        "c-77-3",
        "working",
    ] {
        assert!(lines[2].contains(part), "{part:?} missing from {}", lines[2]);
    }
    for part in [
        "s0a1",
        "stop",
        "ALT",
        "sell",
        "trigger=1.05 reduce-only",
        "waiting: restored",
        "re-armed 2x",
    ] {
        assert!(lines[3].contains(part), "{part:?} missing from {}", lines[3]);
    }

    let orders = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let child = orders.lines().find(|l| l.starts_with("c-77-3")).expect("the child row");
    assert!(child.ends_with(" child of c-77"), "{orders}");
    assert!(!orders.lines().any(|l| l.starts_with("x ") && l.contains("child of")), "{orders}");
    let repl = crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &s, None);
    assert!(repl.contains("  child of c-77") && repl.contains("\n  EMULATED"), "{repl}");
    assert!(
        !crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &s, Some("ETHUSDT"))
            .contains("child")
    );

    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &emulated)).unwrap();
    let arr = v.as_array().expect("one flat array");
    assert_eq!(arr.len(), 4, "two orders, then two emulated rows: {v}");
    assert_eq!(arr[0]["child_of"], "c-77", "{v}");
    assert!(arr[1].get("child_of").is_none() && arr[1].get("emulated").is_none(), "{v}");
    assert_eq!((arr[2]["emulated"].as_str(), arr[2]["id"].as_str()), (Some("chase"), Some("c-77")));
    assert_eq!(arr[2]["peg"], serde_json::json!({"anchor": "mid", "offset": 0.5}), "{v}");
    assert_eq!(
        (arr[3]["emulated"].as_str(), arr[3]["account"].as_str()),
        (Some("stop"), Some("ALT"))
    );
    assert_eq!(arr[3]["trigger"].as_f64(), Some(1.05), "{v}");
    assert_eq!((arr[3]["rearms"].as_u64(), arr[2].get("rearms")), (Some(2), None), "{v}");

    // A venue filter narrows the block as it narrows the orders; with nothing emulated the REPL table is as before.
    let bybit = crate::cmd::trade::selector::parse("bybit").unwrap();
    let narrowed = emulated_rows(&s, Some(&bybit), None);
    assert_eq!(
        narrowed.iter().map(|e| e.id).collect::<Vec<_>>(),
        [vike_order_sessions::test_support::key("c-77")]
    );
    let mut plain = emulated_snap();
    plain.emulated_orders.clear();
    assert!(
        !crate::cmd::trade::orders_table(vike_errors::HubKey::LOCAL, &plain, None)
            .contains("EMULATED")
    );
}

/// **O-1, an emulated order's child against an order's id** (`order_row`'s `child_of`): both are keys of the frame,
/// read into the reader's one table, and compared as keys. Off a decoded frame the child marks exactly its own row,
/// and that row names its parent by the text the node wrote; a row whose id merely starts like the child's is no
/// child.
#[test]
fn o1_an_emulated_childs_key_marks_its_own_order_row_and_no_other() {
    let mut s = emulated_snap();
    s.orders.push(order("c-77-30", "bybit", "BTCUSDT"));
    let wire = serde_json::to_string(&s).expect("a frame encodes");
    let decoded: CoreSnapshotWire = serde_json::from_str(&wire).expect("and decodes");
    let child_of: Vec<_> = decoded.orders.iter().map(|o| order_row(&decoded, o).child_of).collect();
    assert_eq!(child_of, [Some("c-77".to_string()), None, None]);
}

/// A phrase as protocol 6 carries it, its twin alone: the node's own link note with `words` its one param
/// (`vike_tradehub::link_notes::NoteTradehubLink::Said`), which a reader says back as those very words.
fn said(words: &str) -> Option<vike_errors::KeptError> {
    vike_tradehub::link_notes::NoteTradehubLink::Said { words: words.into() }
        .checked_error()
        .map(Into::into)
}
