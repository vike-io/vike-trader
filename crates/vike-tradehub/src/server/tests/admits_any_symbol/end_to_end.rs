//! End to end: `accept_command` into a REAL core over a scripted venue client.

use super::*;

/// **The client's default ack wait outlasts the door's price hold, so a refusal after the hold is read.**
/// The two sides sit in crates that cannot see each other (`vike-trader` waits `config.node_ack_wait_ms`,
/// `vike-config`'s `DEFAULT_NODE_ACK_WAIT_MS`; the door holds `PRICE_WAIT`), and this crate sees both. The
/// v0.1.81 IG drill had 2 s against 4 s: the CLI hung up inside the hold and never read the refusal. At least
/// a second over the hold is the least a tunnelled round trip and the pre-hold facts look-up can need.
#[test]
fn the_default_ack_wait_outlasts_the_doors_price_hold() {
    use crate::server::symbol_admission::price_wait::PRICE_WAIT;
    let ack = Duration::from_millis(u64::from(vike_config::config::DEFAULT_NODE_ACK_WAIT_MS));
    assert!(
        ack >= PRICE_WAIT + Duration::from_secs(1),
        "a client waiting {ack:?} hangs up before the door's {PRICE_WAIT:?} hold ends and never reads its refusal"
    );
}

/// **The whole path**, on each finished venue: an order for a symbol the account was not started on
/// is Acked, reaches the venue client on THAT symbol (the venue's spelling), snapped on THAT
/// symbol's grid (not the mounted symbol's coarse 0.1/0.001), the published block says the account
/// trades it now, and the venue's fill lands in THAT symbol's position, never the mounted one's.
#[test]
fn a_foreign_symbol_is_placed_on_its_own_grid_and_folds_into_its_own_position() {
    for (venue, mounted, typed, canonical, tick, lot) in [
        ("bybit", "BTCUSDT", "ethusdt", "ETHUSDT", 0.01, 0.01),
        ("binance", "BTCUSDT", "ethusdt", "ETHUSDT", 0.01, 0.0001),
        ("aster", "BTCUSDT.P", "ETHUSDT.P", "ETHUSDT.P", 0.01, 0.001),
        ("okx", "BTCUSDT.P", "ethusdt.p", "ETHUSDT.P", 0.01, 0.001),
        ("hyperliquid", "BTCUSDC.P", "kPEPEUSDC.P", "KPEPEUSDC.P", 0.001, 0.01),
        ("alpaca", "AAPL", "btcusd", "BTCUSD", 1.0, 0.000000001),
    ] {
        let facts = Table::eth();
        let mut node = Node::start(venue, mounted, AccountTier::Demo);
        let order_client_id = format!("e2e-{venue}");
        // 3000.456 @ 0.12346: off both grids, so the snap is visible.
        let acked = node
            .send(limit(&order_client_id, venue, typed, 0.12346, 3000.456), Some(&facts))
            .unwrap_or_else(|e| panic!("{venue}: the order must be accepted, got: {e}"));
        assert_eq!(acked, order_client_id);

        let seen = node.venue_saw(&order_client_id);
        assert_eq!(seen.symbol, canonical, "{venue}: signed on the symbol the operator named");
        // a buy limit goes down onto the tick, in the trader's favour (the owner's F1)
        let snapped_price = vike_model::snap_limit(1, 3000.456, Some(tick));
        let snapped_quantity = (0.12346_f64 / lot).round() * lot;
        assert!(
            (seen.price.unwrap() - snapped_price).abs() < 1e-6,
            "{venue}: tick {tick}: {seen:?}"
        );
        assert!((seen.qty - snapped_quantity).abs() < 1e-9, "{venue}: lot {lot}: {seen:?}");

        let cell = node.core.snapshot_cell();
        wait_until("the foreign position", || {
            cell.load().positions.iter().any(|p| p.symbol == canonical)
        });
        let snap = cell.load_full();
        assert!(snap.portfolio.venues[0].trades(canonical), "{venue}: published as tradable");
        let sizes: Vec<(&str, bool)> =
            snap.positions.iter().map(|p| (p.symbol.as_str(), p.size > 0.0)).collect();
        assert_eq!(sizes, vec![(canonical, true)], "{venue}: the fill is ETH's, not BTC's");
        node.core.shutdown_and_join();
    }
}

/// **oanda, end to end**: a pair the account was not started on (typed in any case) is
/// admitted, reaches the venue client as its user name `GBPUSD` snapped on the pair's grid
/// (five decimals, whole units: the mounted symbol's 0.1 / 0.001 grid is not used), its fill folds into
/// its own position, and the engine FAILS CLOSED for oanda now (an order on a symbol it was never told is
/// denied, where it used to be signed on the mounted grid).
#[test]
fn oanda_places_a_foreign_pair_on_its_own_grid_and_folds_into_its_own_position() {
    let facts = Table::eth();
    let mut node = Node::start("oanda", "EURUSD", AccountTier::Demo);
    // 100.4 units @ 3000.4567891: off both grids, so the snap is visible (the table's price is the mark).
    let acked = node
        .send(limit("e2e-oanda", "oanda", "gbpusd", 100.4, 3_000.456_789_1), Some(&facts))
        .unwrap_or_else(|e| panic!("oanda: the order must be accepted, got: {e}"));
    assert_eq!(acked, "e2e-oanda");

    let seen = node.venue_saw("e2e-oanda");
    assert_eq!(seen.symbol, "GBPUSD", "signed on the engine's own spelling of the pair");
    // five decimals, a buy going down (the owner's F1)
    assert!((seen.price.unwrap() - 3000.45678).abs() < 1e-6, "five decimals: {seen:?}");
    assert!((seen.qty - 100.0).abs() < 1e-9, "whole units: {seen:?}");

    let cell = node.core.snapshot_cell();
    wait_until("the foreign position", || {
        cell.load().positions.iter().any(|p| p.symbol == "GBPUSD")
    });
    let snap = cell.load_full();
    assert!(snap.portfolio.venues[0].trades("GBPUSD"), "published as tradable");
    assert!(snap.portfolio.venues[0].admits_symbols, "advertised: the desktop may send a symbol");
    let sizes: Vec<(&str, bool)> =
        snap.positions.iter().map(|p| (p.symbol.as_str(), p.size > 0.0)).collect();
    assert_eq!(sizes, vec![("GBPUSD", true)], "the fill is GBPUSD's, not EURUSD's");
    node.core.shutdown_and_join();
}

/// A second order on the now-admitted symbol needs no lookup: the plan passes it straight through.
#[test]
fn a_second_order_on_an_admitted_symbol_asks_for_nothing() {
    let facts = Table::eth();
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    node.send(limit("one", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("first");
    let cell = node.core.snapshot_cell();
    wait_until("the admission to publish", || {
        cell.load().portfolio.venues.first().is_some_and(|b| b.trades("ETHUSDT"))
    });
    node.send(limit("two", "bybit", "ETHUSDT", 1.0, 3001.0), Some(&facts)).expect("second");
    node.venue_saw("two");
    assert_eq!(facts.asked().len(), 1, "one lookup for two orders: {:?}", facts.asked());
    node.core.shutdown_and_join();
}

/// **The policy ceiling sizes a foreign symbol with ITS OWN contract value.** The door judges the
/// ceiling before the symbol is admitted, when the engine's grid has no row for it: an INVERSE contract
/// (an amount of US dollars) used to read as `qty · price` there, so 10 dollars of `BTCUSD_260327` at 4000
/// was "40000", refused by a ceiling of 100, and the symbol was never admitted. Refused when over, accepted
/// when the real notional is under the ceiling; a LINEAR one is `qty · price` as ever; and the Preview agrees
/// with the send. (The inverse instrument is the engine's own coin's: another coin's is refused first.)
#[test]
fn the_ceiling_sizes_a_foreign_symbol_with_its_own_contract_value() {
    use crate::server::symbol_admission::sizing::foreign_contract_value;
    let ceiling =
        || ControlLimits::new(ControlLimitsConfig { max_notional: Some(100.0), rate_per_sec: 1e9 });

    // INVERSE: an amount of dollars, the price never enters.
    let facts = Table::eth();
    let mut node = Node::start_inverse(Venue::Deribit, "BTCUSD.P");
    node.limits = ceiling();
    let over = node
        .send(limit("inv-over", "deribit", "BTCUSD_260327", 150.0, 150.0), Some(&facts))
        .expect_err("150 dollars is over a ceiling of 100");
    assert!(over.contains("order notional 150.00 exceeds"), "{over}");
    assert!(
        !facts.events().iter().any(|e| e == "admitted:BTCUSD_260327"),
        "a refused order admits nothing: {:?}",
        facts.events()
    );
    let blocks = node.blocks();
    let inverse_under = limit("inv-ok", "deribit", "BTCUSD_260327", 10.0, 4000.0);
    assert_eq!(
        foreign_contract_value(&inverse_under, &blocks, Some(&facts)),
        Ok(Some(vike_model::ContractValue::inverse(1.0)))
    );
    assert!(
        node.limits.preview_vet(&inverse_under, &blocks, &[]).is_some(),
        "the plain preview, which knows no facts, still sizes it as linear"
    );
    assert_eq!(
        node.limits.preview_vet_foreign(
            &inverse_under,
            &blocks,
            &[],
            foreign_contract_value(&inverse_under, &blocks, Some(&facts)).unwrap()
        ),
        None,
        "the preview with the facts' value agrees with the send"
    );
    node.send(inverse_under, Some(&facts)).expect("10 dollars is under a ceiling of 100");
    node.venue_saw("inv-ok");
    node.core.shutdown_and_join();

    // LINEAR: `qty · price`.
    let facts = Table::eth();
    let mut node = Node::start("deribit", "BTCUSDC.P", AccountTier::Demo);
    node.limits = ceiling();
    node.send(limit("lin-ok", "deribit", "ETHUSDC.P", 0.01, 4000.0), Some(&facts))
        .expect("40 is under a ceiling of 100");
    node.venue_saw("lin-ok");
    let over = node
        .send(limit("lin-over", "deribit", "ETHUSDC.P", 0.05, 4000.0), Some(&facts))
        .expect_err("200 is over a ceiling of 100");
    assert!(over.contains("order notional 200.00 exceeds"), "{over}");
    node.core.shutdown_and_join();
}

/// **The engine's OWN symbol typed in another spelling is sized from the engine's grid row** (A54): `btc-perpetual`
/// is the mounted `BTC-PERPETUAL`, an INVERSE contract (an amount of US dollars, the price never enters). The
/// plan places it on the engine's spelling, and the ceiling used to look the TYPED name up in the grid, find no
/// row and size 10 dollars at 4000 as `qty · price`: 40 000, refused by a ceiling of 100 it is far under.
#[test]
fn the_engines_own_symbol_in_another_spelling_is_sized_from_its_grid_row() {
    use crate::server::symbol_admission::sizing::foreign_contract_value;
    let facts = Table::eth();
    let mut node = Node::start_inverse(Venue::Deribit, "BTC-PERPETUAL");
    node.limits =
        ControlLimits::new(ControlLimitsConfig { max_notional: Some(100.0), rate_per_sec: 1e9 });
    let blocks = node.blocks();
    let lower = limit("own-lower", "deribit", "btc-perpetual", 10.0, 4000.0);
    assert_eq!(
        foreign_contract_value(&lower, &blocks, Some(&facts)),
        Ok(Some(vike_model::ContractValue::inverse(1.0))),
        "the grid's row under the engine's own name, not the default"
    );
    node.send(lower, Some(&facts)).expect("10 dollars is under a ceiling of 100");
    assert_eq!(
        node.venue_saw("own-lower").symbol,
        "BTC-PERPETUAL",
        "placed on the engine's spelling"
    );
    assert!(
        facts.asked().is_empty(),
        "the engine's own symbol asks the facts nothing: {:?}",
        facts.asked()
    );
    let over = node
        .send(limit("own-over", "deribit", "btc-perpetual", 150.0, 4000.0), Some(&facts))
        .expect_err("150 dollars is over a ceiling of 100");
    assert!(over.contains("order notional 150.00 exceeds"), "{over}");
    node.core.shutdown_and_join();
}

/// **Refusals leave the node as it was**: an unknown symbol is an error naming the cause, nothing
/// reaches the venue, and the engine admitted nothing. A mounted-symbol order is unchanged.
#[test]
fn an_unknown_symbol_is_refused_with_its_cause_and_reaches_no_venue() {
    let facts = Table::eth();
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    let err = node
        .send(limit("nope", "bybit", "NOSUCHUSDT", 1.0, 5.0), Some(&facts))
        .expect_err("an unlisted symbol is refused");
    assert!(
        err.contains("NOSUCHUSDT") && err.contains("no user name of a bybit instrument"),
        "{err}"
    );
    node.send(limit("own", "bybit", "BTCUSDT", 1.0, 60_000.04), Some(&facts)).expect("mounted");
    let own = node.venue_saw("own");
    assert_eq!(own.symbol, "BTCUSDT");
    assert!((own.price.unwrap() - 60_000.0).abs() < 1e-6, "still the mounted 0.1 tick: {own:?}");
    assert!(
        node.submitted.lock().unwrap().iter().all(|o| o.order_client_id != key("nope")),
        "the refused order never reached the venue"
    );
    assert!(!node.blocks()[0].trades("NOSUCHUSDT"));
    node.core.shutdown_and_join();
}

/// A paper engine and a surface with no source each refuse at the door, through `accept_command`,
/// before anything is lowered.
#[test]
fn paper_and_a_surface_without_a_source_refuse_through_the_door() {
    let facts = Table::eth();
    let mut paper = Node::start("bybit", "BTCUSDT", AccountTier::Paper);
    let err = paper.send(limit("p", "bybit", "ETHUSDT", 1.0, 5.0), Some(&facts)).unwrap_err();
    assert!(err.contains("paper account"), "{err}");
    paper.core.shutdown_and_join();

    let mut bare = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    let err = bare.send(limit("b", "bybit", "ETHUSDT", 1.0, 5.0), None).unwrap_err();
    assert!(err.contains("cannot look up a symbol's facts"), "{err}");
    assert!(bare.submitted.lock().unwrap().is_empty());
    bare.core.shutdown_and_join();
}

/// The table the door admits by and the list the mount fails closed by are the same venues:
/// a venue the door admits but the engine does not fail closed on would sign an unadmitted order on
/// the mounted grid after a lost admission; one the engine fails closed on but the door does not
/// admit could never place a foreign order.
#[test]
fn the_venues_the_door_admits_are_the_ones_the_engine_fails_closed_on() {
    let mut admits: Vec<&str> = SYMBOL_RULES
        .iter()
        .filter(|(_, r)| matches!(r, VenueSymbolRule::Admits(_)))
        .map(|(v, _)| *v)
        .collect();
    admits.sort_unstable();
    let mut closed: Vec<String> = crate::server::symbol_admission::admitting_venues();
    closed.sort_unstable();
    assert_eq!(admits, closed);
}

/// **A lost admission stops the order**: sent straight to the core with no `AdmitSymbol` (as a
/// refused or dropped one would leave it), an order on a symbol the engine was never told about is
/// DENIED by the fail-closed engine, not rounded onto the mounted grid and signed.
#[test]
fn an_order_with_no_admission_is_denied_by_the_engine_not_signed_on_the_mounted_grid() {
    for (venue, mounted, foreign) in [
        ("bybit", "BTCUSDT", "ETHUSDT"),
        ("okx", "BTC-USDT-SWAP", "ETH-USDT-SWAP"),
        ("hyperliquid", "BTC", "kPEPE"),
    ] {
        let mut node = Node::start(venue, mounted, AccountTier::Demo);
        let order = vike_model::OrderRequest {
            order_client_id: key("lost"),
            venue: vike_model::Venue::from_word(venue).expect("a venue word"),
            symbol: foreign.into(),
            side: 1,
            qty: 0.12346,
            order_type: vike_model::OrderType::Limit,
            price: Some(3000.456),
            ..Default::default()
        };
        node.core.send_command(vike_execution::Command::Order(vike_model::OrderIntent::Submit(
            Box::new(order),
        )));
        node.send(limit("after", venue, mounted, 1.0, 60_000.0), None).expect("mounted");
        node.venue_saw("after");
        assert!(
            node.submitted.lock().unwrap().iter().all(|o| o.order_client_id != key("lost")),
            "{venue}: the unadmitted order never reached the venue client"
        );
        node.core.shutdown_and_join();
    }
}

// ---------------------------------------------------------------------------------------------
// Review round 2: labelled accounts, previews, refresh, release
// ---------------------------------------------------------------------------------------------

/// A LABELLED account is admitted a new symbol like the default one, under its OWN route key: the
/// core fans the venue's quotes out to every engine admitted the symbol, so it is priced. Its own
/// symbol passes untouched, and the default account of the same venue is admitted separately.
#[test]
fn a_labelled_account_is_admitted_a_symbol_under_its_own_route_key() {
    let facts = Table::eth();
    let roster = [engine("binance", "BTCUSDT"), engine("binance#ALT", "BTCUSDT")];
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("binance", "ETHUSDT", Some("ALT")),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "ETHUSDT");
    let admit = admit.expect("ALT is admitted ETH");
    assert_eq!(
        admit.route_key,
        vike_execution::testing::account_key("binance#ALT"),
        "ALT's engine, not the default's"
    );
    assert_eq!(facts.asked(), vec!["binance#ALT/ETHUSDT".to_string()]);
    // The default account of the same venue is admitted under the bare venue key.
    let (_, admit) = placed(plan_submit_symbol(
        &submit("binance", "ETHUSDT", None),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(admit.expect("admitted").route_key, vike_execution::testing::account_key("binance"));
    // The labelled account's OWN symbol passes untouched.
    assert_eq!(
        plan_submit_symbol(&submit("binance", "BTCUSDT", Some("ALT")), &roster, Some(&facts), true),
        SymbolPlan::Pass
    );
}

/// **The labelled account's whole path through the door and a REAL two-account core**: a MARKET order
/// (no price of its own) on a symbol `bybit#ALT` was never started on is admitted into ALT's engine
/// with the door's price as its first mark and placed on ALT's client, not the default account's. (That later quotes keep ALT's book priced is
/// `vike-core`'s `admitted_fanout`, pinned in its own suite.)
#[test]
fn a_labelled_account_places_a_market_order_on_a_new_symbol() {
    let mut node = Node::start_with(Venue::Bybit, "BTCUSDT", AccountTier::Demo, &["ALT"]);
    let facts = Table::eth();
    let mut cmd = market("bybit", "ETHUSDT", false);
    if let CommandWire::Submit(req) = &mut cmd {
        req.order_client_id = "alt-mkt".into();
        req.account = Some("ALT".into());
    }
    let acked = node.send(cmd, Some(&facts)).expect("accepted");
    assert_eq!(acked, "alt-mkt");
    let seen = node.venue_saw("alt-mkt");
    assert_eq!((seen.symbol.as_str(), seen.order_client_id), ("ETHUSDT", key("alt-mkt")));
    let blocks = node.blocks_once_trading("bybit#ALT", "ETHUSDT");
    let alt = blocks
        .iter()
        .find(|b| b.route_key == vike_execution::testing::account_key("bybit#ALT"))
        .expect("ALT's block");
    let default = blocks
        .iter()
        .find(|b| b.route_key == vike_execution::testing::account_key("bybit"))
        .expect("the default block");
    assert!(alt.trades("ETHUSDT"), "ALT was admitted ETH");
    assert!(!default.trades("ETHUSDT"), "the default account was not");
    node.core.shutdown_and_join();
}

/// What the publishing side says of a labelled account must agree with the door: a labelled engine of
/// an admitting venue fails closed for an unadmitted symbol (the flag the mount sets), exactly as the
/// default one does, and `VenueBlock::admits_symbols` (and its wire twin) advertises it for BOTH; the
/// door admits both.
#[test]
fn the_engine_flag_the_door_and_the_labelled_account_agree() {
    let node = Node::start_with(Venue::Bybit, "BTCUSDT", AccountTier::Demo, &["ALT"]);
    let blocks = node.blocks();
    let roster: Vec<_> = blocks.iter().map(|b| b.route_key.word()).collect();
    assert_eq!(roster, ["bybit", "bybit#ALT"]);
    assert!(
        blocks.iter().all(|b| b.admits_symbols),
        "the default and the labelled engine both advertise it: {:?}",
        blocks.iter().map(|b| (&b.route_key, b.admits_symbols)).collect::<Vec<_>>()
    );
    let wire = {
        let cell = node.core.snapshot_cell();
        let snap = cell.load();
        crate::publish::project(&snap, None, &[])
    };
    assert!(wire.venues.iter().all(|v| v.admits_symbols), "and so does the wire frame");
    for key in roster {
        let facts = Table::eth();
        let label = vike_execution::testing::account_key(&key).label;
        let plan = plan_submit_symbol(
            &submit("bybit", "ETHUSDT", label.text()),
            &blocks,
            Some(&facts),
            true,
        );
        let (_, admit) = placed(plan);
        assert_eq!(admit.expect("admitted").route_key.word(), key, "the door admits {key}");
    }
    node.core.shutdown_and_join();
}

/// A PREVIEW reads: it asks for no subscription (a control peer must not be able to open price pumps
/// by previewing), refreshes nothing and never waits; a COMMAND subscribes.
#[test]
fn a_preview_never_subscribes_a_price_feed_and_a_command_does() {
    let roster = [engine("bybit", "BTCUSDT")];
    let preview = Table::eth().with_price(Price::Pending);
    assert_eq!(
        submit_symbol_refusal(&submit("bybit", "ETHUSDT", None), &roster, Some(&preview)),
        None,
        "a pending price is not a refusal in a preview"
    );
    assert_eq!(preview.events(), ["price:ETHUSDT:peek"], "a read, not a subscription");

    let command = Table::eth().with_price(Price::Pending);
    let plan = plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&command), true);
    assert!(matches!(plan, SymbolPlan::Place { wait: Some(_), .. }), "{plan:?}");
    assert_eq!(command.events(), ["price:ETHUSDT:subscribe"]);

    // A preview whose feed cannot exist is refused with the cause, like the command.
    let failing = Table::eth().with_price(Price::Failing);
    assert!(
        submit_symbol_refusal(&submit("bybit", "ETHUSDT", None), &roster, Some(&failing))
            .is_some_and(|why| why.text.contains("no price feed"))
    );
}

/// A symbol the engine already trades is refreshed when the source has fresher facts, as an ordinary
/// `AdmitSymbol` ahead of the order; a preview does not.
#[test]
fn a_stale_admission_is_refreshed_ahead_of_the_next_order() {
    let roster = [vike_execution::VenueBlock {
        extra_symbols: vec!["ETHUSDT".into()].into(),
        ..engine("bybit", "BTCUSDT")
    }];
    let facts = Table::eth();
    let fresh = SymbolAdmission {
        route_key: vike_execution::testing::account_key("bybit"),
        symbol: "ETHUSDT".into(),
        grid: SymbolGrid { tick_size: Some(0.05), lot_size: Some(0.1), ..SymbolGrid::default() },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    };
    *facts.refresh.lock().unwrap() = Some(fresh.clone());
    assert!(
        matches!(
            plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&facts), false),
            SymbolPlan::Place { admit: None, .. }
        ),
        "a preview refreshes nothing"
    );
    let (_, admit) =
        placed(plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&facts), true));
    assert_eq!(admit.as_deref(), Some(&fresh), "the fresh grid goes ahead of the order");
    let (_, again) =
        placed(plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&facts), true));
    assert!(again.is_none(), "and only once");
}

/// **A symbol the engine already trades still asks the price lane** (v0.1.66 on the CI box: a symbol restored
/// from the journal trades but has no mark, and no ask ever subscribed its price, so every order was denied
/// `no-reference-price`). An opening order with no price yet is held for one; a close is not; a Preview, a
/// paper engine and a failing lane change nothing (the engine's own `no-reference-price` stays the answer).
#[test]
fn a_symbol_the_engine_already_trades_asks_the_price_lane() {
    let trading = |tier| vike_execution::VenueBlock {
        extra_symbols: vec!["ETHUSDT".into()].into(),
        tier: Some(tier),
        ..engine("bybit", "BTCUSDT")
    };
    let roster = [trading(AccountTier::Demo)];
    let wait = Some(PriceWait { route_key: vike_execution::testing::account_key("bybit") });
    let place = |wait| SymbolPlan::Place { symbol: "ETHUSDT".into(), admit: None, wait };

    let pending = Table::eth().with_price(Price::Pending);
    assert_eq!(
        plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&pending), true),
        place(wait),
        "no price yet: held for the first one"
    );
    assert_eq!(pending.events(), ["price:ETHUSDT:subscribe"], "the lane was asked, and opened");

    let close = Table::eth().with_price(Price::Pending);
    assert_eq!(
        plan_submit_symbol(&market("bybit", "ETHUSDT", true), &roster, Some(&close), true),
        place(None),
        "a close is never held up"
    );
    assert!(close.events().is_empty(), "and asks nothing of a gatewayhub: {:?}", close.events());

    let ready = Table::eth();
    assert_eq!(
        plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&ready), true),
        place(None),
        "a price is already here"
    );

    let preview = Table::eth().with_price(Price::Pending);
    assert_eq!(
        plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&preview), false),
        place(None)
    );
    assert!(preview.events().is_empty(), "a Preview asks nothing: {:?}", preview.events());

    let paper = Table::eth().with_price(Price::Pending);
    assert_eq!(
        plan_submit_symbol(
            &submit("bybit", "ETHUSDT", None),
            &[trading(AccountTier::Paper)],
            Some(&paper),
            true
        ),
        place(None)
    );
    assert!(paper.events().is_empty(), "a paper engine is priced by its own feed");

    let failing = Table::eth().with_price(Price::Failing);
    assert_eq!(
        plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&failing), true),
        place(None),
        "the engine's own no-reference-price is the fail-closed answer"
    );
}

/// An order held for a price that never comes releases the feed it opened, and nothing is sent.
#[test]
fn a_timed_out_price_wait_releases_the_feed_and_sends_nothing() {
    let facts = Table::eth().with_price(Price::Pending);
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    let err = node
        .send(limit("slow", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts))
        .expect_err("no price within the wait");
    assert!(err.contains("no price on this node yet"), "{err}");
    let events = facts.events();
    assert_eq!(events.last().map(String::as_str), Some("release:ETHUSDT"), "{events:?}");
    assert!(!events.iter().any(|e| e.starts_with("admitted")), "{events:?}");
    assert!(node.submitted.lock().unwrap().is_empty());
    assert!(!node.blocks()[0].trades("ETHUSDT"), "never admitted");
    node.core.shutdown_and_join();
}

/// A sent admission is announced to the source (it keeps the feed and may refresh later).
#[test]
fn a_sent_admission_is_announced_to_the_source() {
    let facts = Table::eth();
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    node.send(limit("one", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("accepted");
    assert!(facts.events().contains(&"admitted:ETHUSDT".to_string()), "{:?}", facts.events());
    node.core.shutdown_and_join();
}

/// An empty symbol is refused on an admitting venue (it was refused by the interim gate too; the
/// adapters would read it as the mounted symbol).
#[test]
fn an_empty_symbol_is_refused_on_an_admitting_venue() {
    let facts = Table::eth();
    let roster = [engine("bybit", "BTCUSDT")];
    let why = refused(plan_submit_symbol(&submit("bybit", "", None), &roster, Some(&facts), true));
    assert!(why.contains("is not a symbol"), "{why}");
}

/// **The capability a node PUBLISHES is the door's admit set, row for row (one table).** Every roster
/// venue gets a real engine built the way the mount builds it (the fail-closed flag from
/// `admitting_venues`, as `Node::start` does), a real core publishes its block, and the wire projection
/// a desktop reads says `admits_symbols` for exactly the venues whose `SYMBOL_RULES` row is `Admits`:
/// the venue the door would admit a foreign symbol for is the venue the desktop is told it may send one
/// to, and a `MountedOnly` or `PerOrder` venue is never advertised. The key is written only when true,
/// so an unadvertised venue's frame is the one an older node writes.
#[test]
fn the_published_capability_is_the_doors_admit_set() {
    let mut advertised: Vec<&str> = Vec::new();
    for venue in vike_model::VENUES.iter().copied() {
        let node = Node::start(venue, "BTCUSDT", AccountTier::Demo);
        let wire = {
            let cell = node.core.snapshot_cell();
            let snap = cell.load();
            crate::publish::project(&snap, None, &[])
        };
        node.core.shutdown_and_join();
        let [block] = wire.venues.as_slice() else { panic!("{venue}: one engine, one block") };
        let json = serde_json::to_string(block).expect("serializes");
        assert_eq!(json.contains("admits_symbols"), block.admits_symbols, "{venue}: {json}");
        if block.admits_symbols {
            advertised.push(venue);
        }
    }
    advertised.sort_unstable();
    let mut door: Vec<&str> = SYMBOL_RULES
        .iter()
        .filter(|(_, rule)| matches!(rule, VenueSymbolRule::Admits(_)))
        .map(|(venue, _)| *venue)
        .collect();
    door.sort_unstable();
    assert_eq!(advertised, door);
    let mut admits = ADMITS.to_vec();
    admits.sort_unstable();
    assert_eq!(
        advertised, admits,
        "bybit, binance, aster, okx, hyperliquid, deribit, alpaca, ctrader, oanda, ig, ibkr, dukascopy, fxcm and polymarket, and nothing else"
    );
}

// ---------------------------------------------------------------------------------------------
// Review round 3: the first mark, subscriptions that cannot leak, slots that cannot be burned,
// a live account's ceiling
// ---------------------------------------------------------------------------------------------

/// The price the door saw rides the admission as the engine's first mark for the symbol.
#[test]
fn the_price_the_door_saw_is_seeded_into_the_admission() {
    let roster = [engine("bybit", "BTCUSDT")];
    let (_, admit) = placed(plan_submit_symbol(
        &submit("bybit", "ETHUSDT", None),
        &roster,
        Some(&Table::eth()),
        true,
    ));
    let admit = admit.expect("admitted");
    assert_eq!((admit.initial_mark, admit.initial_mark_ms), (Some(3000.0), None), "no time known");
    // ...with the time it was MADE when the source knows it, so the engine's first mark keeps it.
    let dated = Table { made: Some(1_762_000_000_000), ..Table::eth() };
    let (_, admit) =
        placed(plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&dated), true));
    let admit = admit.expect("admitted");
    assert_eq!(
        (admit.initial_mark, admit.initial_mark_ms),
        (Some(3000.0), Some(1_762_000_000_000))
    );
}

/// End to end: after the first order admits the symbol with the door's price as its first mark, a
/// MARKET order on it reaches the venue (the gate had a reference price); with no seed the engine
/// would deny it `no-reference-price` until a quote arrived.
#[test]
fn the_seeded_mark_lets_a_market_order_through_right_after_the_admission() {
    let facts = Table::eth();
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    node.send(limit("first", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).expect("accepted");
    node.venue_saw("first");
    let CommandWire::Submit(mut req) = limit("mkt", "bybit", "ETHUSDT", 1.0, 3000.0) else {
        unreachable!()
    };
    req.order_type = "market".into();
    req.price = None;
    node.send(CommandWire::Submit(req), Some(&facts)).expect("accepted");
    node.venue_saw("mkt");
    node.core.shutdown_and_join();
}

/// A LIVE account takes a new symbol only with an account-wide exposure ceiling armed; a demo account
/// does not need one. The refusal names the setting.
#[test]
fn a_live_account_without_an_account_wide_ceiling_is_refused_a_new_symbol() {
    let facts = Table::eth().uncapped();
    let live =
        vike_execution::VenueBlock { tier: Some(AccountTier::Live), ..engine("bybit", "BTCUSDT") };
    let why = refused(plan_submit_symbol(
        &submit("bybit", "ETHUSDT", None),
        std::slice::from_ref(&live),
        Some(&facts),
        true,
    ));
    assert!(why.contains("account_positions_value_max") && why.contains("LIVE"), "{why}");
    assert!(facts.asked().is_empty(), "refused before any lookup");
    placed(plan_submit_symbol(
        &submit("bybit", "ETHUSDT", None),
        std::slice::from_ref(&live),
        Some(&Table::eth()),
        true,
    ));
    placed(plan_submit_symbol(
        &submit("bybit", "ETHUSDT", None),
        &[engine("bybit", "BTCUSDT")],
        Some(&facts),
        true,
    ));
}

/// An order that cannot be lowered (an empty order client id) spends nothing: no lookup, no price
/// subscription, nothing to give back.
#[test]
fn an_order_that_cannot_be_lowered_opens_nothing() {
    let facts = Table::eth();
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    let err = node.send(limit("", "bybit", "ETHUSDT", 1.0, 3000.0), Some(&facts)).unwrap_err();
    assert!(err.contains("order_client_id"), "{err}");
    assert!(facts.events().is_empty() && facts.asked().is_empty(), "{:?}", facts.events());
    node.core.shutdown_and_join();
}

/// A reduce-only order cannot burn a symbol slot; nor can an order the venue's own grid rejects.
#[test]
fn an_order_the_venue_would_reject_cannot_spend_a_symbol_slot() {
    let facts = Table::eth();
    let roster = [engine("bybit", "BTCUSDT")];
    let why =
        refused(plan_submit_symbol(&market("bybit", "ETHUSDT", true), &roster, Some(&facts), true));
    assert!(why.contains("reduce-only"), "{why}");
    // bybit ETHUSDT: lot 0.01
    let mut tiny = limit("tiny", "bybit", "ETHUSDT", 0.001, 3000.0);
    let why = refused(plan_submit_symbol(&tiny, &roster, Some(&facts), true));
    assert!(why.contains("below one lot") && why.contains("no symbol slot was spent"), "{why}");
    let CommandWire::Submit(req) = &mut tiny else { unreachable!() };
    req.qty = 1.0;
    placed(plan_submit_symbol(&tiny, &roster, Some(&facts), true));
    assert!(
        !facts.events().iter().any(|e| e.starts_with("admitted")),
        "planning never announces an admission"
    );
}

/// What a Preview of a foreign symbol costs the source is a lookup, and only for such a symbol.
#[test]
fn a_preview_takes_a_rate_token_only_when_it_would_cost_a_lookup() {
    use crate::server::symbol_admission::sizing::needs_lookup;
    // Every venue has a block, so each verdict below is the RULE's and not an absent roster row.
    let roster = [
        engine("bybit", "BTCUSDT"),
        engine("okx", "BTC-USDT-SWAP"),
        engine("deribit", "BTC-PERPETUAL"),
    ];
    assert!(needs_lookup(&submit("bybit", "ETHUSDT", None), &roster));
    assert!(needs_lookup(&submit("okx", "ETH-USDT-SWAP", None), &roster), "okx admits");
    assert!(!needs_lookup(&submit("bybit", "BTCUSDT", None), &roster), "the engine's own symbol");
    assert!(needs_lookup(&submit("deribit", "ETH-PERPETUAL", None), &roster), "deribit admits");
    assert!(
        !needs_lookup(&submit("deribit", "BTC-PERPETUAL", None), &roster),
        "the engine's own symbol"
    );
    assert!(!needs_lookup(&CommandWire::Cancel("c".into()), &roster), "not a submit");
    let declared = vike_execution::VenueBlock {
        extra_symbols: vec!["ETHUSDT".into()].into(),
        ..engine("bybit", "BTCUSDT")
    };
    assert!(!needs_lookup(&submit("bybit", "ETHUSDT", None), &[declared]), "already traded");
}
