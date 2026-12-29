use serde_json::json;
use vike_model::TradingState;
use vike_model::{AccountTier, ContractValue, Named};
use vike_tradehub_client::wire::{
    ArmingNotRunningViewWire, CommandWire, ContractValueWire, CoreSnapshotWire, OrderRequestWire,
    OrderViewWire, VenueBlockWire, account_label,
};

use super::{contract_value_of, guardrail_of, tier_of};
use crate::verbs::GuardrailCapabilities;

/// A published block under `route_key`, its venue and label read back off the key.
fn block(route_key: &str, tier: Option<&str>, symbols: &[&str]) -> VenueBlockWire {
    let (venue, account) =
        route_key.split_once('#').map_or((route_key, None), |(v, a)| (v, Some(a)));
    serde_json::from_value(json!({
        "venue": venue, "balance": 0.0, "realized_pnl": 0.0, "commissions_paid": 0.0, "funding_paid": 0.0,
        "equity": 0.0, "unrealized": 0.0, "missing_prices": 0, "margin_used": 0.0, "free_buying_power": 0.0,
        "trading_state": "Active", "positions": [], "account": account, "route_key": route_key, "tier": tier,
        "symbols": symbols,
    }))
    .expect("a block")
}

fn row(symbol: &str, kind: &str, per_unit: f64) -> ContractValueWire {
    ContractValueWire { symbol: symbol.into(), kind: kind.into(), per_unit }
}

/// A node shaped like a real one: the rows are what each venue's own facts state (decision 0170 for
/// deribit and ibkr, decision 0183 for a converted pair).
fn node() -> CoreSnapshotWire {
    let mut deribit = block("deribit", Some("demo"), &["BTC-PERPETUAL", "ETH-PERPETUAL"]);
    deribit.contract_values =
        vec![row("BTC-PERPETUAL", "inverse", 1.0), row("ETH-PERPETUAL", "inverse", 1.0)];
    let mut ibkr = block("ibkr", Some("demo"), &["ESZ6"]);
    ibkr.contract_values = vec![row("ESZ6", "linear", 50.0)];
    let mut ig = block("ig", Some("demo"), &["CS.D.EURUSD.MINI.IP"]);
    ig.contract_values = vec![row("CS.D.EURUSD.MINI.IP", "linear", 10_000.0)];
    let mut oanda = block("oanda", Some("demo"), &["EURUSD", "USDJPY"]);
    // A rate of 1/128, exact in binary so the row below can compare the product.
    oanda.contract_values = vec![row("USDJPY", "linear", 0.0078125)];
    let mut frame = CoreSnapshotWire::empty();
    frame.sequence = 1;
    frame.venues = vec![
        deribit,
        ibkr,
        ig,
        oanda,
        block("okx", Some("demo"), &["BTC-USDT-SWAP"]),
        block("hyperliquid", Some("demo"), &["BTC"]),
        block("hyperliquid#LIVE", Some("live"), &["BTC"]),
        block("bybit#DEMO", Some("demo"), &["BTCUSDT"]),
        block("bybit#LIVE", Some("live"), &["BTCUSDT"]),
        block("polymarket", Some("live"), &[]),
        block("binance", Some("demo"), &["BTCUSDT"]),
        block("binance#PERP", Some("live"), &["BTCUSDT.P", "ETHUSDT.P"]),
    ];
    frame
}

fn order(
    venue: &str,
    account: Option<&str>,
    symbol: &str,
    qty: f64,
    price: Option<f64>,
) -> CommandWire {
    CommandWire::Submit(OrderRequestWire {
        order_client_id: "c-1".into(),
        venue: venue.into(),
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: if price.is_some() { "limit".into() } else { "market".into() },
        price,
        trigger_price: None,
        reduce_only: false,
        account: account.map(str::to_string),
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
}

/// **Both directions, venue by venue, against a ceiling of 100,000.** What `qty x price` read each
/// one as is in the row's comment; the deribit, bybit, okx, hyperliquid and polymarket answers of that
/// formula are the ones measured against the CI box's node on 2026-11-07. `UNDER` is the dangerous way
/// round: it read within a ceiling the node refuses the order under.
#[test]
fn the_guardrail_values_each_venues_contract_as_the_node_does() {
    let frame = node();
    let capabilities = GuardrailCapabilities { max_qty: None, max_notional: Some(100_000.0) };
    let cases: [(&str, CommandWire, Option<f64>, Option<bool>); 12] = [
        // OVER: was 381,235 and OVER LIMIT, for a true $10 the node accepts.
        (
            "deribit $10",
            order("deribit", None, "BTC-PERPETUAL", 10.0, Some(38_123.5)),
            Some(10.0),
            Some(true),
        ),
        // UNDER: was 20,000 and within limits; the node refuses 200,000.
        (
            "deribit low price",
            order("deribit", None, "BTC-PERPETUAL", 200_000.0, Some(0.1)),
            Some(200_000.0),
            Some(false),
        ),
        // UNDER: was no notional and within limits; the node refuses 200,000.
        (
            "deribit market",
            order("deribit", None, "BTC-PERPETUAL", 200_000.0, None),
            Some(200_000.0),
            Some(false),
        ),
        // UNDER: was 15,000 and within limits; an E-mini's multiplier is 50.
        (
            "ibkr future",
            order("ibkr", None, "ESZ6", 3.0, Some(5_000.0)),
            Some(750_000.0),
            Some(false),
        ),
        // UNDER: was 15 and within limits, by the epic's 10,000 per unit.
        (
            "ig epic",
            order("ig", None, "CS.D.EURUSD.MINI.IP", 10.0, Some(1.5)),
            Some(150_000.0),
            Some(false),
        ),
        // OVER: was 128,000 and OVER LIMIT; the yen quote converts into the account's dollars.
        (
            "oanda cross",
            order("oanda", None, "USDJPY", 1_000.0, Some(128.0)),
            Some(1_000.0),
            Some(true),
        ),
        // The linear ones were right, and are.
        (
            "okx swap",
            order("okx", None, "BTC-USDT-SWAP", 1.0, Some(50_000.0)),
            Some(50_000.0),
            Some(true),
        ),
        (
            "hyperliquid",
            order("hyperliquid", Some("DEFAULT"), "BTC", 3.0, Some(50_000.0)),
            Some(150_000.0),
            Some(false),
        ),
        // NOT PRICED, never within limits: a coin-margined bybit symbol the engine does not trade
        // (the door refuses it), a symbol whose facts the frame lacks, the account-wide polymarket
        // engine, and a market order on a linear contract (was no notional and within limits).
        (
            "bybit coin-margined",
            order("bybit", Some("DEMO"), "BTCUSD", 10.0, Some(100_000.0)),
            None,
            None,
        ),
        ("okx foreign", order("okx", None, "SOL-USDT-SWAP", 1.0, Some(150.0)), None, None),
        ("polymarket", order("polymarket", None, "81360344", 1_000.0, Some(0.5)), None, None),
        ("okx market", order("okx", None, "BTC-USDT-SWAP", 1.0, None), None, None),
    ];
    for (name, cmd, notional, within) in cases {
        let guard = guardrail_of(&cmd, capabilities, Ok(&frame)).to_json();
        assert_eq!(guard["notional"], json!(notional), "{name}: {guard}");
        assert_eq!(guard["within_limits"], json!(within), "{name}: {guard}");
        assert_eq!(guard["unpriced"].is_string(), notional.is_none(), "{name}: {guard}");
    }
}

/// **A tier change lists the account under its NEW tier while the stopped engine's block keeps the OLD one**
/// (`crates/vike-tradehub/src/account_follow/stops.rs`'s `stop_what_the_rows_stopped`, and it stays that way when the new
/// tier's start is refused). A match on key and tier reads that frame as an engine that runs: the door would pass an
/// order to a tombstone, and `trade health` would say RUNNING. So the route key alone says who is stopped.
#[test]
fn an_account_restarting_at_another_tier_is_stopped_whatever_tier_its_old_block_says() {
    let mut frame = node();
    frame.venues.push(block("okx#ALT", Some("demo"), &["BTC-USDT-SWAP"]));
    frame.not_running.push(ArmingNotRunningViewWire {
        venue: "okx".into(),
        account: Some(account_label(Some("ALT"))),
        route_key: "okx#ALT".into(),
        tier: Some("live".into()),
        detail_error: None,
        block_word: None,
        error: None,
    });
    let cmd = order("okx", Some("ALT"), "BTC-USDT-SWAP", 1.0, Some(1.0));
    let why = tier_of(&cmd, Ok(&frame)).expect("it names one account").unwrap_err();
    assert!(why.contains("NOT RUNNING"), "{why}");
    let old_block = frame.venues.last().expect("the block just pushed");
    assert!(
        !frame.not_running.iter().any(|n| {
            old_block.route_key.as_ref() == Some(&n.route_key)
                && n.tier.as_ref().is_none_or(|tier| old_block.tier.as_ref() == Some(tier))
        }),
        "the key-and-tier rule reads this stopped engine as running: that is why it is not the rule here"
    );
}

#[test]
fn a_modify_is_sized_by_the_order_it_names_and_is_not_priced_when_the_frame_lacks_it() {
    let mut frame = node();
    let resting: serde_json::Value = json!({
        "order_client_id": "c-9", "venue": "deribit", "symbol": "BTC-PERPETUAL", "side": 1, "qty": 10.0,
        "order_type": "limit", "price": 50_000.0, "trigger_price": null, "status": "ACCEPTED",
        "venue_order_id": null, "filled_qty": 0.0, "average_fill_price": 0.0,
    });
    frame.orders = vec![serde_json::from_value(resting).expect("an order")];
    let capabilities = GuardrailCapabilities { max_qty: None, max_notional: Some(100_000.0) };
    let modify = |order_client_id: &str, new_price| CommandWire::Modify {
        order_client_id: order_client_id.into(),
        new_qty: Some(200_000.0),
        new_price,
        new_trigger_price: None,
    };
    // An inverse contract needs no price: the door refuses this at 200,000.
    let g = guardrail_of(&modify("c-9", None), capabilities, Ok(&frame));
    assert_eq!(g.to_json()["within_limits"], json!(false), "{}", g.to_json());
    let unknown = modify("nosuch", Some(1.0));
    let g = guardrail_of(&unknown, capabilities, Ok(&frame)).to_json();
    assert_eq!(g["within_limits"], json!(null), "{g}");
    assert!(g["unpriced"].as_str().is_some_and(|why| why.contains("nosuch")), "{g}");
}

/// **A modify of an OLDER node's `Accepted` order is judged against the position, as the door judges it**: the
/// status word reads through the wire's one reader (`vike_model::Named<OrderStatus>`), so a sell that covers the long
/// is a CLOSE the door never sizes, whichever spelling the node sent. Before the shared reading the Debug word was
/// unknown, the order was no live one, and the modify was sized against the cap. A word no spelling reads is NOT
/// terminal (the observe typed-wire spec's §4.4: it rests, and the door judges the rest); a FILLED one is no live order
/// (the CONTROL).
#[test]
fn a_modify_of_an_older_nodes_accepted_order_is_judged_as_the_close_it_is() {
    let mut frame = node();
    let okx =
        frame.venues.iter_mut().find(|b| b.route_key == Some("okx".into())).expect("the okx block");
    okx.positions = vec![vike_tradehub_client::wire::PositionViewWire {
        venue: "okx".into(),
        symbol: "BTC-USDT-SWAP".into(),
        position_side: "BOTH".into(),
        size: 5.0,
        average_price: 100.0,
        unrealized: 0.0,
        leverage: 1.0,
        liquidation_price: 0.0,
        mark_source: None,
        shares: Vec::new(),
        lot: None,
    }];
    let resting = |status: &str| -> vike_tradehub_client::wire::OrderViewWire {
        serde_json::from_value(json!({
            "order_client_id": "c-9", "venue": "okx", "symbol": "BTC-USDT-SWAP", "side": -1, "qty": 1.0,
            "order_type": "limit", "price": 100.0, "trigger_price": null, "status": status,
            "venue_order_id": null, "filled_qty": 0.0, "average_fill_price": 0.0,
        }))
        .expect("an order")
    };
    let modify = CommandWire::Modify {
        order_client_id: "c-9".into(),
        new_qty: Some(2.0),
        new_price: Some(100.0),
        new_trigger_price: None,
    };
    let capabilities = GuardrailCapabilities { max_qty: None, max_notional: Some(1.0) };
    for word in ["Accepted", "ACCEPTED", "SOMETHING_NEW"] {
        frame.orders = vec![resting(word)];
        let g = guardrail_of(&modify, capabilities, Ok(&frame)).to_json();
        assert_eq!(g["within_limits"], json!(true), "{word}: a close is not sized: {g}");
        assert!(g["note"].is_string(), "{word}: {g}");
    }
    frame.orders = vec![resting("FILLED")];
    let g = guardrail_of(&modify, capabilities, Ok(&frame)).to_json();
    assert_eq!(g["within_limits"], json!(false), "a filled order is no live order: sized, {g}");
}

#[test]
fn the_tier_is_the_one_of_the_engine_the_door_addresses() {
    let frame = node();
    for (name, cmd, want) in [
        (
            "two accounts: the named one",
            order("hyperliquid", Some("LIVE"), "BTC", 1.0, None),
            AccountTier::Live,
        ),
        (
            "two accounts: DEFAULT",
            order("hyperliquid", Some("DEFAULT"), "BTC", 1.0, None),
            AccountTier::Demo,
        ),
        ("a label", order("bybit", Some("DEMO"), "BTCUSDT", 1.0, None), AccountTier::Demo),
        // The lane twin is `live` here and its default `demo`, so the two cannot be mistaken.
        (
            "a perpetual naming no account",
            order("binance", None, "BTCUSDT.P", 1.0, None),
            AccountTier::Live,
        ),
        (
            "a perpetual naming DEFAULT",
            order("binance", Some("DEFAULT"), "ethusdt.p", 1.0, None),
            AccountTier::Live,
        ),
        ("spot on a twin's venue", order("binance", None, "BTCUSDT", 1.0, None), AccountTier::Demo),
    ] {
        assert_eq!(tier_of(&cmd, Ok(&frame)), Some(Ok(want)), "{name}");
    }
    // A label the twin table does not name is that account's own, `.P` or not.
    let mut alt = node();
    alt.venues.push(block("binance#ALT", Some("demo"), &["BTCUSDT.P"]));
    let cmd = order("binance", Some("ALT"), "BTCUSDT.P", 1.0, None);
    assert_eq!(tier_of(&cmd, Ok(&alt)), Some(Ok(AccountTier::Demo)));
    // A block under the twin's label off the twin's lane (a spot symbol) is not the twin: the default keeps the order.
    let mut no_twin = node();
    no_twin.venues.retain(|b| b.route_key != Some("binance#PERP".into()));
    no_twin.venues.push(block("binance#PERP", Some("live"), &["ETHUSDT"]));
    let cmd = order("binance", None, "BTCUSDT.P", 1.0, None);
    assert_eq!(tier_of(&cmd, Ok(&no_twin)), Some(Ok(AccountTier::Demo)));
    // …while on ANOTHER symbol of the twin's lane it is the twin (its symbol is its parent row's own, owner
    // 2026-11-13: the table names the lane, never a symbol).
    let mut other_lane_symbol = node();
    other_lane_symbol.venues.retain(|b| b.route_key != Some("binance#PERP".into()));
    other_lane_symbol.venues.push(block("binance#PERP", Some("live"), &["ETHUSDT.P"]));
    assert_eq!(tier_of(&cmd, Ok(&other_lane_symbol)), Some(Ok(AccountTier::Live)));
}

/// **A bare venue reads as the door reads it**, so the preview and the send cannot disagree: the one account of the
/// venue whatever its label, and no tier at all where it has several, a stopped one among them.
#[test]
fn a_bare_venue_is_the_tier_of_the_one_account_and_of_none_where_it_has_several() {
    let mut frame = CoreSnapshotWire::empty();
    frame.sequence = 1;
    frame.venues = vec![
        block("okx#DEMO", Some("demo"), &["BTC-USDT-SWAP"]),
        block("bybit#LIVE", Some("live"), &["BTCUSDT"]),
    ];
    frame.not_running = vec![ArmingNotRunningViewWire {
        venue: "bybit".into(),
        account: Some(account_label(Some("DEMO"))),
        route_key: "bybit#DEMO".into(),
        tier: Some("demo".into()),
        detail_error: None,
        block_word: None,
        error: None,
    }];
    let okx = order("okx", None, "BTC-USDT-SWAP", 1.0, Some(1.0));
    assert_eq!(tier_of(&okx, Ok(&frame)), Some(Ok(AccountTier::Demo)));

    let bybit = order("bybit", None, "BTCUSDT", 1.0, Some(1.0));
    let why = tier_of(&bybit, Ok(&frame)).expect("an order names one account").unwrap_err();
    assert!(why.contains("bybit/DEMO") && why.contains("bybit/LIVE"), "{why}");
    let why = contract_value_of(&bybit, Ok(&frame)).unwrap_err();
    assert!(why.contains("bybit/DEMO") && why.contains("bybit/LIVE"), "{why}");
}

#[test]
fn an_order_named_by_id_is_the_tier_of_the_account_it_rests_in() {
    let mut frame = node();
    let resting = |order_client_id: &str, account: Option<&str>| {
        serde_json::from_value(json!({
            "order_client_id": order_client_id, "venue": "hyperliquid", "account": account, "symbol": "BTC",
            "side": 1, "qty": 1.0, "order_type": "limit", "price": 1.0, "trigger_price": null,
            "status": "ACCEPTED", "venue_order_id": null, "filled_qty": 0.0, "average_fill_price": 0.0,
        }))
        .expect("an order")
    };
    frame.orders = vec![resting("c-live", Some("LIVE")), resting("c-demo", None)];
    let cancel = |order_client_id: &str| CommandWire::Cancel(order_client_id.into());
    assert_eq!(tier_of(&cancel("c-live"), Ok(&frame)), Some(Ok(AccountTier::Live)));
    assert_eq!(tier_of(&cancel("c-demo"), Ok(&frame)), Some(Ok(AccountTier::Demo)));
    let unknown = tier_of(&cancel("nosuch"), Ok(&frame)).expect("a cancel names one account");
    assert!(unknown.is_err_and(|why| why.contains("nosuch")));
}

/// A verb that names no one account has no tier to state, and says so by carrying no answer at all,
/// whether or not a frame could be read: `Err` would claim there was a tier the node did not name.
#[test]
fn a_verb_that_names_no_one_account_has_no_tier_to_state() {
    let frame = node();
    for cmd in [
        CommandWire::SetTradingState(TradingState::Halted),
        CommandWire::MarketExit { venue: None, account: None },
        CommandWire::MassCancel { venue: None, symbol: None, account: None },
        CommandWire::UnmountStrategy {
            controller_id: "m".into(),
            position: vike_model::UnmountPosition::Keep,
        },
        CommandWire::SetSetting {
            file: "policy".into(),
            key: "policy.x".into(),
            value: "1".into(),
            confirm: None,
        },
    ] {
        assert_eq!(tier_of(&cmd, Ok(&frame)), None, "{cmd:?}");
        assert_eq!(tier_of(&cmd, Err("no node")), None, "{cmd:?}");
    }
}

/// Every way of not knowing is an `Err` that says which, never a tier or a default value: the
/// preview's "absent verdict never reads as an approving one".
#[test]
fn what_the_frame_cannot_say_is_said_never_guessed() {
    let cmd = order("okx", None, "BTC-USDT-SWAP", 1.0, Some(1.0));
    let said = |frame: Result<&CoreSnapshotWire, &str>, needle: &str| {
        let tier = tier_of(&cmd, frame).expect("an order names one account").unwrap_err();
        assert!(tier.contains(needle), "{tier}");
        let value = contract_value_of(&cmd, frame).unwrap_err();
        assert!(value.contains(needle), "{value}");
    };
    said(Err("could not be asked"), "could not be asked");
    said(Ok(&CoreSnapshotWire::empty()), "has not folded");
    let mut stopped = node();
    stopped.not_running = vec![ArmingNotRunningViewWire {
        venue: "okx".into(),
        account: None,
        route_key: "okx".into(),
        tier: Some("demo".into()),
        detail_error: None,
        block_word: None,
        error: None,
    }];
    said(Ok(&stopped), "NOT RUNNING");
    let mut other = node();
    other.venues.retain(|b| b.venue != Named::from("okx"));
    said(Ok(&other), "no engine under `okx`");
    // Bare `bybit`: its two accounts are both labelled, and the door refuses that.
    let bare = order("bybit", None, "BTCUSDT", 1.0, Some(1.0));
    assert!(tier_of(&bare, Ok(&node())).expect("an account").is_err());
    let bad = order("okx", Some("not a label!"), "BTC-USDT-SWAP", 1.0, Some(1.0));
    assert!(tier_of(&bad, Ok(&node())).expect("an account").is_err());

    // The tier alone: unnamed by an older node, or a word no parser takes.
    for (word, needle) in [(None, "does not name"), (Some("quantum"), "no tier")] {
        let mut frame = node();
        frame.venues.iter_mut().find(|b| b.venue == Named::from("okx")).expect("okx").tier =
            word.map(Into::into);
        let why = tier_of(&cmd, Ok(&frame)).expect("an account").unwrap_err();
        assert!(why.contains(needle), "{why}");
    }

    // The value alone: a row a client cannot read is no value.
    for bad in
        [row("ESZ6", "quanto", 1.0), row("ESZ6", "linear", 0.0), row("ESZ6", "linear", f64::NAN)]
    {
        let mut frame = node();
        frame
            .venues
            .iter_mut()
            .find(|b| b.venue == Named::from("ibkr"))
            .expect("ibkr")
            .contract_values = vec![bad];
        let cmd = order("ibkr", None, "ESZ6", 1.0, Some(1.0));
        assert!(contract_value_of(&cmd, Ok(&frame)).is_err());
    }
}

/// A symbol with no row is the default only because the engine says it trades it.
#[test]
fn no_row_reads_as_the_default_only_for_a_symbol_the_engine_trades() {
    let frame = node();
    let traded = order("okx", None, "BTC-USDT-SWAP", 1.0, None);
    assert_eq!(contract_value_of(&traded, Ok(&frame)), Ok(ContractValue::default()));
    let inverse = order("deribit", None, "BTC-PERPETUAL", 1.0, None);
    assert_eq!(contract_value_of(&inverse, Ok(&frame)), Ok(ContractValue::inverse(1.0)));
}

/// **K-1, the route-key pair: the command's key against the frame's, typed on both sides.** An older node's block
/// carries no route key, and its key is read off its venue and label (`vike_tradehub_client::wire::account_named`);
/// the command's words are read once (`AccountNamed::of`), so the two meet as one key, and a NOT RUNNING row of the
/// same key stops it.
#[test]
fn the_route_key_pair_meets_an_older_nodes_block_and_its_not_running_row_typed() {
    let mut frame = node();
    let mut older = block("okx#ALT", Some("live"), &["BTC-USDT-SWAP"]);
    older.route_key = None;
    frame.venues.push(older);
    let cmd = order("okx", Some("ALT"), "BTC-USDT-SWAP", 1.0, Some(1.0));
    assert_eq!(tier_of(&cmd, Ok(&frame)), Some(Ok(AccountTier::Live)));
    frame.not_running.push(ArmingNotRunningViewWire {
        venue: "okx".into(),
        account: Some(account_label(Some("ALT"))),
        route_key: "okx#ALT".into(),
        tier: None,
        detail_error: None,
        block_word: None,
        error: None,
    });
    let why = tier_of(&cmd, Ok(&frame)).expect("it names one account").unwrap_err();
    assert!(why.contains("`okx#ALT` NOT RUNNING"), "{why}");
}

/// **§4.4: a contract kind this build does not read REFUSES to size that symbol, and says why**: the row is kept (the
/// wire's `Named::Unknown`), and the preview never reads it as the default `Linear` 1.0, which could under-value the
/// order and read as within a ceiling the node refuses.
#[test]
fn a_contract_kind_this_build_does_not_read_refuses_to_size_the_symbol_naming_it() {
    let mut frame = node();
    frame
        .venues
        .iter_mut()
        .find(|b| b.venue == Named::from("ibkr"))
        .expect("ibkr")
        .contract_values = vec![row("ESZ6", "quanto", 50.0)];
    let cmd = order("ibkr", None, "ESZ6", 1.0, Some(1.0));
    let why = contract_value_of(&cmd, Ok(&frame)).unwrap_err();
    assert!(why.contains("`quanto`") && why.contains("does not size `ESZ6`"), "{why}");
    let capabilities = GuardrailCapabilities { max_qty: None, max_notional: Some(100_000.0) };
    let guard = guardrail_of(&cmd, capabilities, Ok(&frame)).to_json();
    assert_eq!(
        (&guard["notional"], &guard["within_limits"]),
        (&json!(null), &json!(null)),
        "{guard}"
    );
}

/// **W-1, the position side: a side this build does not read decides no close.** The covered sell of the BOTH leg is a
/// close the door never sizes; the same leg on a side word no reader takes has no sign to cover with, so the modify is
/// sized against the cap rather than guessed a close.
#[test]
fn a_position_side_this_build_does_not_read_decides_no_close() {
    let modify = CommandWire::Modify {
        order_client_id: "c-9".into(),
        new_qty: Some(2.0),
        new_price: Some(100.0),
        new_trigger_price: None,
    };
    let capabilities = GuardrailCapabilities { max_qty: None, max_notional: Some(1.0) };
    for (side, close) in [("BOTH", true), ("SIDEWAYS", false)] {
        let mut frame = node();
        let okx = frame
            .venues
            .iter_mut()
            .find(|b| b.route_key == Some("okx".into()))
            .expect("the okx block");
        okx.positions = vec![serde_json::from_value(json!({
            "venue": "okx", "symbol": "BTC-USDT-SWAP", "position_side": side, "size": 5.0, "average_price": 100.0,
            "unrealized": 0.0, "leverage": 1.0, "liquidation_price": 0.0,
        }))
        .expect("a position")];
        frame.orders = vec![serde_json::from_value(json!({
            "order_client_id": "c-9", "venue": "okx", "symbol": "BTC-USDT-SWAP", "side": -1, "qty": 1.0,
            "order_type": "limit", "price": 100.0, "trigger_price": null, "status": "ACCEPTED",
            "venue_order_id": null, "filled_qty": 0.0, "average_fill_price": 0.0,
        }))
        .expect("an order")];
        let g = guardrail_of(&modify, capabilities, Ok(&frame)).to_json();
        assert_eq!(g["within_limits"], json!(close), "{side}: {g}");
    }
}

/// One book of `venue` trading `BTCUSDT` at `size` (long positive; `0.0` flat), the order `c-9` (a sell 1 at 100)
/// resting on it, and a resting close of the whole position beside it when `resting_close`.
fn book(venue: &str, size: f64, resting_close: bool) -> CoreSnapshotWire {
    let mut engine = block(venue, Some("demo"), &["BTCUSDT"]);
    if size != 0.0 {
        engine.positions = vec![
            serde_json::from_value(json!({
                "venue": venue, "symbol": "BTCUSDT", "position_side": "BOTH", "size": size, "average_price": 100.0,
                "unrealized": 0.0, "leverage": 1.0, "liquidation_price": 0.0,
            }))
            .expect("a position"),
        ];
    }
    let resting = |id: &str, side: i32, qty: f64| -> OrderViewWire {
        serde_json::from_value(json!({
            "order_client_id": id, "venue": venue, "symbol": "BTCUSDT", "side": side, "qty": qty,
            "order_type": "limit", "price": 100.0, "trigger_price": null, "status": "ACCEPTED",
            "venue_order_id": null, "filled_qty": 0.0, "average_fill_price": 0.0,
        }))
        .expect("an order")
    };
    let mut frame = CoreSnapshotWire::empty();
    frame.sequence = 1;
    frame.venues = vec![engine];
    frame.orders = vec![resting("c-9", -1, 1.0)];
    if resting_close && size != 0.0 {
        frame.orders.push(resting("c-8", -size.signum() as i32, size.abs()));
    }
    frame
}

/// **The guardrail sizes exactly what the closing LAW does not take for a close, verb by verb** (door spec §10): a
/// submit is `vike_model::order_closes_position`, an order list `vike_risk::closing_only::list_closes`, a modify
/// `vike_model::is_covered_reduce` of the size it names, and a cancel, a flatten and a close-all state no size. Each row
/// is `(name, venue, book, verb, the law's answer: a close)`, on bybit (which clips the flag at the net) or ibkr (which
/// does not), long 5, short 5 or flat, and every row is asked twice, with a close of the whole position resting and
/// without: the ceiling's question counts no resting order (the core's per-owner law does,
/// `vike_risk::closing_only::closing_only_admits`). Against a cap of 1 a sized order is over it, so `within_limits`
/// says which way the law went.
#[test]
fn the_guardrail_sizes_exactly_what_the_closing_law_does_not_take_for_a_close() {
    let submit = |venue: &str, side: i32, qty: f64, reduce_only: bool| {
        let CommandWire::Submit(mut o) = order(venue, None, "BTCUSDT", qty, Some(100.0)) else {
            unreachable!()
        };
        o.side = side;
        o.reduce_only = reduce_only;
        CommandWire::Submit(o)
    };
    let oco = |venue: &str, side: i32, qty: f64, reduce_only: bool| {
        let head = crate::verbs::OrderListHead {
            venue: venue.into(),
            account: None,
            symbol: "BTCUSDT".into(),
            side,
            qty,
        };
        let (limit, stop) = if side < 0 { (110.0, 90.0) } else { (90.0, 110.0) };
        CommandWire::OrderList(
            crate::verbs::oco_list(head, limit, Some(stop), None, None, reduce_only)
                .expect("an oco"),
        )
    };
    let modify = |qty: f64| CommandWire::Modify {
        order_client_id: "c-9".into(),
        new_qty: Some(qty),
        new_price: Some(100.0),
        new_trigger_price: None,
    };
    let flatten =
        CommandWire::Flatten { venue: "bybit".into(), symbol: "BTCUSDT".into(), account: None };
    let market_exit = CommandWire::MarketExit { venue: Some("bybit".into()), account: None };
    let (long, short, flat) = (5.0, -5.0, 0.0);
    let rows: Vec<(&str, &str, f64, CommandWire, bool)> = vec![
        ("a covered sell", "bybit", long, submit("bybit", -1, 5.0, false), true),
        ("a sell past the long", "bybit", long, submit("bybit", -1, 6.0, false), false),
        ("a buy on the long", "bybit", long, submit("bybit", 1, 1.0, false), false),
        ("a covered buy", "bybit", short, submit("bybit", 1, 5.0, false), true),
        ("a sell on the short", "bybit", short, submit("bybit", -1, 1.0, false), false),
        ("a sell on a flat book", "bybit", flat, submit("bybit", -1, 5.0, false), false),
        ("the flag where it clips, flat", "bybit", flat, submit("bybit", -1, 5.0, true), true),
        ("the flag where it does not, flat", "ibkr", flat, submit("ibkr", -1, 5.0, true), false),
        ("the flag where it clips, past", "bybit", long, submit("bybit", -1, 6.0, true), true),
        ("the flag where it does not, past", "ibkr", long, submit("ibkr", -1, 6.0, true), false),
        ("a covered flagged sell, no clip", "ibkr", long, submit("ibkr", -1, 5.0, true), true),
        ("an exit oco", "bybit", long, oco("bybit", -1, 5.0, true), true),
        ("an exit oco, no clip", "ibkr", long, oco("ibkr", -1, 5.0, true), true),
        ("an unflagged oco", "bybit", long, oco("bybit", -1, 5.0, false), false),
        ("an exit oco past the long", "bybit", long, oco("bybit", -1, 6.0, true), false),
        ("an exit oco on a flat book", "bybit", flat, oco("bybit", -1, 5.0, true), false),
        ("a short's exit oco", "bybit", short, oco("bybit", 1, 5.0, true), true),
        ("a modify that stays a close", "bybit", long, modify(5.0), true),
        ("a modify past the long", "bybit", long, modify(6.0), false),
        ("a modify of a sell on the short", "bybit", short, modify(1.0), false),
        ("a modify on a flat book", "bybit", flat, modify(1.0), false),
        ("a cancel", "bybit", long, CommandWire::Cancel("c-9".into()), true),
        ("a flatten", "bybit", long, flatten.clone(), true),
        ("a flatten, flat", "bybit", flat, flatten, true),
        ("a close-all", "bybit", short, market_exit, true),
    ];
    let capabilities = GuardrailCapabilities { max_qty: None, max_notional: Some(1.0) };
    let mut differ = Vec::new();
    for (name, venue, size, cmd, closes) in &rows {
        for resting_close in [false, true] {
            let frame = book(venue, *size, resting_close);
            let g = guardrail_of(cmd, capabilities, Ok(&frame)).to_json();
            if g["within_limits"] != json!(closes) {
                differ.push(format!("{name} (a close resting: {resting_close}): {g}"));
            }
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {} rows differ:\n{}",
        differ.len(),
        2 * rows.len(),
        differ.join("\n")
    );
}
