//! The lane twin: one account row, two engines; each order is addressed to its lane's engine and priced there.

use super::*;

/// **A perpetual order of the default account goes to the lane twin, every other order to the default
/// engine, and the address is written out.** Written out because the core refuses an order that names no
/// account on a venue it runs two engines of: a client that has always left the default account unnamed
/// (the CLI, the Trade window) would otherwise have every binance order refused after its `Ack` the
/// moment a twin starts.
#[test]
fn a_perp_order_of_the_default_account_goes_to_the_lane_twin_and_the_rest_to_the_default_engine() {
    let roster = two_lanes();
    let to = |symbol: &str, account: Option<&str>| {
        account_of(&lane_addressed(submit("binance", symbol, account), &roster, None))
            .map(str::to_string)
    };
    for account in [None, Some("DEFAULT")] {
        assert_eq!(to("ETHUSDT.P", account).as_deref(), Some("PERP"), "{account:?}");
        assert_eq!(to("ethusdt.p", account).as_deref(), Some("PERP"), "{account:?}: lower case");
        // decision 0290: a dated USDⓈ-M contract carries no `.P` and is the futures lane's all the same
        assert_eq!(to("BTCUSDT_261225", account).as_deref(), Some("PERP"), "{account:?}: dated");
        assert_eq!(to("ETHUSDT", account).as_deref(), Some("DEFAULT"), "{account:?}");
    }
    // A twin MOUNTED on a dated contract is the twin too (`vike_secrets`' lane), and takes the lane's orders.
    let dated_twin = [engine("binance", "BTCUSDT"), engine("binance#PERP", "BTCUSDT_261225")];
    for symbol in ["ETHUSDT.P", "BTCUSDT_261225"] {
        let cmd = lane_addressed(submit("binance", symbol, None), &dated_twin, None);
        assert_eq!(account_of(&cmd), Some("PERP"), "{symbol}");
    }
    // Not the door's to move: another account's order, an address that already names the twin (a spot
    // symbol sent there is the PLAN's refusal), and another venue's order.
    assert_eq!(to("ETHUSDT.P", Some("ALT")).as_deref(), Some("ALT"));
    assert_eq!(to("ETHUSDT.P", Some("PERP")).as_deref(), Some("PERP"));
    assert_eq!(to("ETHUSDT", Some("PERP")).as_deref(), Some("PERP"));
    assert_eq!(account_of(&lane_addressed(submit("bybit", "ETHUSDT", None), &roster, None)), None);
    assert_eq!(
        account_of(&lane_addressed(submit("aster", "ETHUSDT.P", None), &roster, None)),
        None
    );
    // Only a Submit is addressed.
    let cancel = CommandWire::Cancel("c-1".into());
    assert_eq!(lane_addressed(cancel.clone(), &roster, None), cancel);

    // The plan then admits each symbol into the engine of ITS lane, spelled the venue's way.
    let facts = Table::eth();
    let lands = |symbol: &str| {
        let cmd = lane_addressed(submit("binance", symbol, None), &roster, None);
        let (symbol, admit) = placed(plan_submit_symbol(&cmd, &roster, Some(&facts), true));
        (symbol, admit.expect("admitted first").route_key)
    };
    assert_eq!(
        lands("ethusdt.p"),
        ("ETHUSDT.P".to_string(), vike_execution::testing::account_key("binance#PERP"))
    );
    assert_eq!(
        lands("ethusdt"),
        ("ETHUSDT".to_string(), vike_execution::testing::account_key("binance"))
    );
}

/// **A BRACKET is addressed as a plain order is**: a `.P` bracket of the default account goes to the lane
/// twin (the only engine of the venue that can hold its stop-loss), every other symbol's names the
/// default engine, and the core is never handed an account-less bracket on a venue it runs two engines of.
/// A bracket that names an account, a venue without a twin and a twin that is not up are left as they came.
#[test]
fn a_bracket_is_addressed_to_the_lane_twin_like_a_plain_order() {
    let bracket = |venue: &str, symbol: &str, account: Option<&str>| {
        CommandWire::Bracket(vike_tradehub_client::wire::OrderBracketWire {
            order_client_id: None,
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 90.0,
            take_profit: 110.0,
            account: account.map(str::to_string),
        })
    };
    let account_of = |cmd: CommandWire| match cmd {
        CommandWire::Bracket(b) => b.account,
        other => panic!("not a bracket: {other:?}"),
    };
    let up = two_lanes();
    for account in [None, Some("DEFAULT")] {
        let to = |symbol: &str| {
            account_of(lane_addressed(bracket("binance", symbol, account), &up, None))
        };
        assert_eq!(to("BTCUSDT.P").as_deref(), Some("PERP"), "{account:?}");
        assert_eq!(to("btcusdt.p").as_deref(), Some("PERP"), "{account:?}: lower case");
        assert_eq!(to("BTCUSDT").as_deref(), Some("DEFAULT"), "{account:?}");
    }
    for named in ["ALT", "PERP"] {
        let cmd = lane_addressed(bracket("binance", "BTCUSDT.P", Some(named)), &up, None);
        assert_eq!(account_of(cmd).as_deref(), Some(named), "an account already named is left");
    }
    assert_eq!(account_of(lane_addressed(bracket("bybit", "BTCUSDT", None), &up, None)), None);
    let spot_only = [engine("binance", "BTCUSDT")];
    assert_eq!(
        account_of(lane_addressed(bracket("binance", "BTCUSDT.P", None), &spot_only, None)),
        None
    );
    let look_alike = [engine("binance", "BTCUSDT"), engine("binance#PERP", "ETHUSDT")];
    assert_eq!(
        account_of(lane_addressed(bracket("binance", "BTCUSDT.P", None), &look_alike, None)),
        None
    );
}

/// **F4 of the twin review: a strategy mount that names no account names the DEFAULT where a twin is up.**
/// The core refuses an account-less mount on a venue it runs two engines of, so without this the run-time
/// `MountStrategy` of every shipped strategy would be refused the moment a leverage is stated. A mount that
/// names an account, a venue without a twin and a look-alike engine are as they were.
#[test]
fn a_strategy_mount_that_names_no_account_names_the_default_where_a_lane_twin_is_up() {
    let mount = |venue: &str, account: Option<&str>| CommandWire::MountStrategy {
        venue: venue.to_string(),
        account: account.map(str::to_string),
        symbol: "BTCUSDT".to_string(),
        interval: "1m".to_string(),
        controller_id: None,
        file: Some("market_making/spread_maker.rs".to_string()),
        name: None,
        rhai: None,
        params: serde_json::json!({}),
    };
    let account_of = |cmd: CommandWire| match cmd {
        CommandWire::MountStrategy { account, .. } => account,
        other => panic!("not a mount: {other:?}"),
    };
    let up = two_lanes();
    assert_eq!(
        account_of(lane_addressed(mount("binance", None), &up, None)).as_deref(),
        Some("DEFAULT"),
        "the mount reaches the same spot engine it reached before the twin"
    );
    for named in ["DEFAULT", "ALT", "PERP"] {
        assert_eq!(
            account_of(lane_addressed(mount("binance", Some(named)), &up, None)).as_deref(),
            Some(named)
        );
    }
    let spot_only = [engine("binance", "BTCUSDT")];
    assert_eq!(account_of(lane_addressed(mount("binance", None), &spot_only, None)), None);
    assert_eq!(account_of(lane_addressed(mount("bybit", None), &up, None)), None);
    let look_alike = [engine("binance", "BTCUSDT"), engine("binance#PERP", "ETHUSDT")];
    assert_eq!(account_of(lane_addressed(mount("binance", None), &look_alike, None)), None);
}

/// **Without a twin nothing moves, and the refusal says how to get one.** A spot-only account (no stated
/// leverage, so no twin) sees its orders byte-identical to before, and a perpetual symbol is refused in
/// the door's words with the way out: the one existing setting that runs the lane.
#[test]
fn without_a_lane_twin_nothing_moves_and_the_refusal_says_how_to_get_one() {
    let roster = [engine("binance", "BTCUSDT")];
    for symbol in ["ETHUSDT", "ETHUSDT.P", "ethusdt.p"] {
        let cmd = lane_addressed(submit("binance", symbol, None), &roster, None);
        assert_eq!(account_of(&cmd), None, "{symbol}: no twin is up, so the order is as it came");
    }
    let facts = Table::eth();
    let cmd = submit("binance", "ETHUSDT.P", None);
    let why = refused(plan_submit_symbol(&cmd, &roster, Some(&facts), true));
    for want in ["perp symbol", "spot lane", "set-leverage", "binance#PERP", "no restart"] {
        assert!(why.contains(want), "{want:?} missing: {why}");
    }
    assert!(facts.asked().is_empty(), "the lane is refused before any lookup spends a round trip");
    // A twin that is NOT UP (a block the table does not recognise) is no twin either.
    let roster = [engine("binance", "BTCUSDT"), engine("binance#PERP", "ETHUSDT")];
    assert_eq!(
        account_of(&lane_addressed(submit("binance", "SOLUSDT.P", None), &roster, None)),
        None
    );
}

/// **The twin's own symbol asks its price lane.** Nothing wires a boot feed for it (it is mounted on no
/// strategy), so it is treated like an admitted symbol that is already trading: asked once, an opening
/// order held for the first price, a Preview reading and subscribing nothing. Every other engine's own
/// symbol still passes untouched.
#[test]
fn the_lane_twins_own_symbol_asks_its_price_lane() {
    let roster = two_lanes();
    for typed in ["BTCUSDT.P", "btcusdt.p"] {
        let cmd = submit("binance", typed, Some("PERP"));
        let ready = Table::eth();
        match plan_submit_symbol(&cmd, &roster, Some(&ready), true) {
            SymbolPlan::Place { symbol, admit: None, wait: None } => {
                assert_eq!(symbol, "BTCUSDT.P", "{typed}");
            }
            other => panic!("{typed}: {other:?}"),
        }
        assert_eq!(ready.events(), ["price:BTCUSDT.P:subscribe"], "{typed}: the lane is asked");
        assert!(ready.asked().is_empty(), "{typed}: its grid is the mount's, no lookup");

        let pending = Table::eth().with_price(Price::Pending);
        match plan_submit_symbol(&cmd, &roster, Some(&pending), true) {
            SymbolPlan::Place { wait: Some(wait), .. } => {
                assert_eq!(wait.route_key.word(), "binance#PERP");
            }
            other => panic!("{typed}: an opening order waits for the first price: {other:?}"),
        }
        let peek = Table::eth().with_price(Price::Pending);
        assert!(matches!(
            plan_submit_symbol(&cmd, &roster, Some(&peek), false),
            SymbolPlan::Place { wait: None, admit: None, .. }
        ));
        assert!(peek.events().is_empty(), "{typed}: a Preview subscribes nothing");
    }
    let untouched = Table::eth();
    let own = submit("binance", "BTCUSDT", Some("DEFAULT"));
    assert_eq!(plan_submit_symbol(&own, &roster, Some(&untouched), true), SymbolPlan::Pass);
    assert!(untouched.events().is_empty(), "the default engine's own symbol is as before");
}

/// **A MAINNET lane twin is addressed, priced and capped by the door as a demo one is** (the owner opened
/// binance's `live` tier for it, 2026-10-19). A perpetual of the default account goes to the twin and the
/// rest to the spot engine; the twin's own symbol asks its price lane and an opening order is held for the
/// first price; a NEW symbol admitted into it needs the account-wide exposure ceiling armed (a live
/// account's rule), is refused without one before any lookup, and with one is admitted into the twin's own
/// engine. The refusal that sends a spot-only account to the twin names the tiers the table opens.
#[test]
fn a_live_lane_twin_is_addressed_priced_and_capped_like_a_demo_one() {
    let roster = [live(engine("binance", "BTCUSDT")), live(engine("binance#PERP", "BTCUSDT.P"))];
    // A live engine is the twin only on the watcher's positive word (review r2, finding 7).
    let derived = Table::eth().deriving(&["binance#PERP"]);
    let to = |symbol: &str, account: Option<&str>| {
        account_of(&lane_addressed(submit("binance", symbol, account), &roster, Some(&derived)))
            .map(str::to_string)
    };
    for account in [None, Some("DEFAULT")] {
        assert_eq!(to("ETHUSDT.P", account).as_deref(), Some("PERP"), "{account:?}");
        assert_eq!(to("ETHUSDT", account).as_deref(), Some("DEFAULT"), "{account:?}");
    }

    // The twin's own symbol asks its price lane; an opening order waits for the first price.
    let cmd = submit("binance", "BTCUSDT.P", Some("PERP"));
    let ready = Table::eth();
    match plan_submit_symbol(&cmd, &roster, Some(&ready), true) {
        SymbolPlan::Place { symbol, admit: None, wait: None } => assert_eq!(symbol, "BTCUSDT.P"),
        other => panic!("{other:?}"),
    }
    assert_eq!(ready.events(), ["price:BTCUSDT.P:subscribe"], "the lane is asked");
    let pending = Table::eth().with_price(Price::Pending);
    match plan_submit_symbol(&cmd, &roster, Some(&pending), true) {
        SymbolPlan::Place { wait: Some(wait), .. } => {
            assert_eq!(wait.route_key.word(), "binance#PERP");
        }
        other => panic!("an opening order waits for the first price: {other:?}"),
    }

    // A new symbol into the live twin: the account-wide ceiling first (refused before any lookup)…
    let new_symbol = lane_addressed(submit("binance", "ethusdt.p", None), &roster, Some(&derived));
    let uncapped = Table::eth().uncapped();
    let why = refused(plan_submit_symbol(&new_symbol, &roster, Some(&uncapped), true));
    for want in ["`binance#PERP`", "LIVE account", "account-wide exposure ceiling"] {
        assert!(why.contains(want), "{want:?} missing: {why}");
    }
    assert!(uncapped.asked().is_empty(), "refused before any lookup spends a round trip");
    // …and with one armed, admitted into the twin's own engine.
    let capped = Table::eth();
    let (symbol, admit) = placed(plan_submit_symbol(&new_symbol, &roster, Some(&capped), true));
    assert_eq!(symbol, "ETHUSDT.P");
    assert_eq!(
        admit.expect("admitted first").route_key,
        vike_execution::testing::account_key("binance#PERP")
    );

    // A live spot-only account is sent to the twin by words that name the tiers the table opens.
    let spot_only = [live(engine("binance", "BTCUSDT"))];
    let why = refused(plan_submit_symbol(
        &submit("binance", "ETHUSDT.P", None),
        &spot_only,
        Some(&Table::eth()),
        true,
    ));
    for want in ["perp symbol", "set-leverage", "binance#PERP", "demo or live accounts only"] {
        assert!(why.contains(want), "{want:?} missing: {why}");
    }
}

/// **A bracket's ENTRY obeys the same price rule as a plain opening order on the twin's own symbol**: the
/// price lane is asked once, and with no price yet the bracket WAITS for the first one (a market entry
/// judged with no mark would vacate the exposure caps, the very reason the plain order waits). A Preview
/// reads and subscribes nothing, and the default engine's own symbol is as it was.
#[test]
fn a_brackets_entry_on_the_lane_twins_own_symbol_waits_for_its_price_like_a_plain_order() {
    let roster = two_lanes();
    let bracket = |venue: &str, account: &str, entry_price: Option<f64>| {
        CommandWire::Bracket(vike_tradehub_client::wire::OrderBracketWire {
            order_client_id: None,
            venue: venue.to_string(),
            symbol: if account == "PERP" { "BTCUSDT.P" } else { "BTCUSDT" }.to_string(),
            side: 1,
            qty: 1.0,
            entry_price,
            stop_loss: 90.0,
            take_profit: 110.0,
            account: Some(account.to_string()),
        })
    };
    for entry_price in [Some(100.0), None] {
        let cmd = bracket("binance", "PERP", entry_price);
        let ready = Table::eth();
        assert!(
            matches!(
                plan_submit_symbol(&cmd, &roster, Some(&ready), true),
                SymbolPlan::Place { wait: None, .. }
            ),
            "{entry_price:?}: a price is here, so it is placed"
        );
        assert_eq!(
            ready.events(),
            ["price:BTCUSDT.P:subscribe"],
            "{entry_price:?}: the lane is asked"
        );

        let pending = Table::eth().with_price(Price::Pending);
        match plan_submit_symbol(&cmd, &roster, Some(&pending), true) {
            SymbolPlan::Place { wait: Some(wait), .. } => {
                assert_eq!(wait.route_key.word(), "binance#PERP", "{entry_price:?}");
            }
            other => panic!("{entry_price:?}: the entry waits for the first price: {other:?}"),
        }
        let peek = Table::eth().with_price(Price::Pending);
        assert!(matches!(
            plan_submit_symbol(&cmd, &roster, Some(&peek), false),
            SymbolPlan::Place { wait: None, admit: None, .. }
        ));
        assert!(peek.events().is_empty(), "{entry_price:?}: a Preview subscribes nothing");
    }
    let untouched = Table::eth();
    let own = bracket("binance", "DEFAULT", Some(100.0));
    assert_eq!(plan_submit_symbol(&own, &roster, Some(&untouched), true), SymbolPlan::Pass);
    assert!(untouched.events().is_empty(), "the default engine's own symbol is as before");
}

/// **An account an operator labelled `PERP` and mounted elsewhere is not the twin**: its own symbol still
/// passes untouched, and it is not handed the default account's perpetual orders.
#[test]
fn an_account_an_operator_labelled_perp_is_not_mistaken_for_the_lane_twin() {
    let roster = [engine("binance", "BTCUSDT"), engine("binance#PERP", "ETHUSDT")];
    let facts = Table::eth();
    let own = submit("binance", "ETHUSDT", Some("PERP"));
    assert_eq!(plan_submit_symbol(&own, &roster, Some(&facts), true), SymbolPlan::Pass);
    assert!(facts.events().is_empty());
}

/// A spot symbol sent to the twin is refused in words that send it to the account's own spot engine.
#[test]
fn a_spot_symbol_sent_to_the_lane_twin_is_sent_back_to_the_spot_engine() {
    let facts = Table::eth();
    let cmd = submit("binance", "ETHUSDT", Some("PERP"));
    let why = refused(plan_submit_symbol(&cmd, &two_lanes(), Some(&facts), true));
    for want in ["spot symbol", "perp lane", "own spot engine", "binance#PERP"] {
        assert!(why.contains(want), "{want:?} missing: {why}");
    }
}

/// **A source that does not wait (`SymbolAdmitter::waits`) is answered at once**, in the door's words, for a
/// twin whose pump has not ticked; nothing reaches the venue; and the order is taken the moment the first
/// tick is in. The sentence is the one a held order ends in.
#[test]
fn a_lane_twin_order_with_no_price_yet_is_refused_at_once_and_taken_after_the_first_tick() {
    let facts = FirstTick::new(false);
    let mut node = Node::start_lane_twin();
    let order = || limit("twin-1", "binance", "BTCUSDT.P", 0.002, 74_288.4);

    let started = Instant::now();
    let why = node.send(order(), Some(&facts)).expect_err("no price yet: the hold refuses");
    assert!(started.elapsed() < Duration::from_secs(2), "no wait: {:?}", started.elapsed());
    for want in ["`BTCUSDT.P`", "no price on this node yet", "REFUSED", "retry in a moment"] {
        assert!(why.contains(want), "{want:?} missing: {why}");
    }
    assert!(node.submitted.lock().unwrap().is_empty(), "a refusal sends the venue nothing");

    // The first frame: into the core's tick lane FIRST, then into the tap, as `DataClientSinkPriceTap` orders them.
    node.tick("BTCUSDT.P", 74_299.9, 74_300.1);
    facts.tick(74_300.0);
    let order_client_id =
        node.send(order(), Some(&facts)).expect("the first tick released the order");
    assert_eq!(order_client_id, "twin-1");
    let seen = node.venue_saw("twin-1");
    assert_eq!(seen.symbol, "BTCUSDT.P");
    assert_eq!(
        seen.account.as_ref().map(ToString::to_string).as_deref(),
        Some("PERP"),
        "the order is the twin's, not the spot engine's"
    );
    node.core.shutdown_and_join();
}

/// **The TCP door holds an opening order for the first price, but only for a bound, and ends in a sentence**
/// (the drill's order was held past the CLI's 2 s, so the CLI printed "NOT yet known" while the door was
/// still counting). A tick that lands mid-hold releases the order at once, well inside the bound.
///
/// ⚠ Takes the whole `PRICE_WAIT` once, like `the_door_holds_an_order_for_its_first_price_and_then_refuses`.
#[test]
fn a_lane_twin_order_is_held_for_a_bounded_time_and_a_tick_mid_hold_releases_it() {
    use crate::server::symbol_admission::price_wait::PRICE_WAIT;
    let facts = FirstTick::new(true);
    let mut node = Node::start_lane_twin();

    let started = Instant::now();
    let (sent, lines) = vike_log::capture::captured(|| {
        node.send(limit("twin-2", "binance", "BTCUSDT.P", 0.002, 74_288.4), Some(&facts))
    });
    let why = sent.expect_err("the pump never ticked: the hold runs out");
    let held = started.elapsed();
    assert!(held >= PRICE_WAIT - Duration::from_secs(1), "it held for the first price: {held:?}");
    assert!(held < PRICE_WAIT + Duration::from_secs(3), "and it is bounded: {held:?}");
    for want in ["`BTCUSDT.P`", "nothing has arrived in 4 s", "REFUSED", "retry in a moment"] {
        assert!(why.contains(want), "{want:?} missing: {why}");
    }
    assert!(node.submitted.lock().unwrap().is_empty(), "a refusal sends the venue nothing");
    // The v0.1.81 IG drill: the CLI's 2 s wait ended inside this 4 s hold, so the sentence above went to a
    // socket nobody read, and a refusal is audited nowhere: the order left no row, no audit line, no log
    // line. The node's own log is the one place a hung-up client's refusal can still be read.
    let warned = lines
        .iter()
        .find(|e| e.level == tracing::Level::WARN && e.field("order_client_id") == Some("twin-2"))
        .unwrap_or_else(|| {
            panic!("a held-then-refused order leaves a WARN naming its order client id: {lines:?}")
        });
    assert_eq!(warned.field("symbol"), Some("BTCUSDT.P"));
    assert_eq!(warned.field("venue"), Some("binance"));
    let held_ms: u64 = warned.field("held_ms").and_then(|ms| ms.parse().ok()).expect("held_ms");
    assert!(held_ms >= 3_000, "the line says how long it held: {warned:?}");
    assert!(warned.message.contains("REFUSED") && warned.message.contains(&why), "{warned:?}");

    node.tick("BTCUSDT.P", 74_299.9, 74_300.1);
    let started = Instant::now();
    let order_client_id = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            facts.tick(74_300.0);
        });
        node.send(limit("twin-3", "binance", "BTCUSDT.P", 0.002, 74_288.4), Some(&facts))
    })
    .expect("a tick mid-hold releases the order");
    assert_eq!(order_client_id, "twin-3");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "released by the tick: {:?}",
        started.elapsed()
    );
    assert_eq!(node.venue_saw("twin-3").symbol, "BTCUSDT.P");
    node.core.shutdown_and_join();
}
