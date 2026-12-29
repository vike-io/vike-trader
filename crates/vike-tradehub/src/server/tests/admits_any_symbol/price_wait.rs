//! An opening order's price: held for its symbol's first price, and sized at the price the door holds.

use super::*;

/// **A price named on a market order is not its value at the symbol's minimum notional**: a limit at 1 is worth 1
/// and is refused under a floor of 5; a market order that names the same 1 is judged as one that names none, on
/// its quantity (the engine judges its value at the mark).
#[test]
fn a_market_order_is_not_held_to_the_minimum_notional_at_the_price_it_names() {
    let facts = Table { min_notional: Some(5.0), ..Table::eth() };
    let roster = [engine("bybit", "BTCUSDT")];
    let at_one = submit("bybit", "ETHUSDT", None);
    match plan_submit_symbol(&at_one, &roster, Some(&facts), true) {
        SymbolPlan::Refuse(why) => assert!(why.text.contains("minimum notional"), "{why}"),
        other => panic!("a limit worth 1 is under the floor: {other:?}"),
    }
    let CommandWire::Submit(mut req) = at_one else { unreachable!() };
    req.order_type = "market".into();
    placed(plan_submit_symbol(&CommandWire::Submit(req), &roster, Some(&facts), true));
}

/// A ceiling of `max` with no rate limit in the way.
fn ceiling_of(max: f64) -> ControlLimits {
    ControlLimits::new(ControlLimitsConfig { max_notional: Some(max), rate_per_sec: 1e9 })
}

/// A MARKET BUY of `qty` as a wire client writes it, naming `price` or none.
fn market_of(
    order_client_id: &str,
    venue: &str,
    symbol: &str,
    qty: f64,
    price: Option<f64>,
) -> CommandWire {
    let CommandWire::Submit(mut req) = market(venue, symbol, false) else { unreachable!() };
    (req.order_client_id, req.qty, req.price) = (order_client_id.into(), qty, price);
    CommandWire::Submit(req)
}

/// **`policy.order_value_max` binds a MARKET order on every engine, at the price the door holds** (it bound
/// one only on a LIVE lane twin: a market order reached every other engine's core unsized, and the row reaches no
/// `RiskLimits`). Whatever number the order names: 0.1 BTC "at 1" is worth 7,430. A close is never sized.
#[test]
fn the_ceiling_binds_a_market_order_at_the_price_the_door_holds() {
    for tier in [AccountTier::Demo, AccountTier::Live] {
        let mut node = Node::start("bybit", "BTCUSDT", tier);
        node.limits = ceiling_of(500.0);
        let facts = FirstTick::new(false);
        facts.tick(74_300.0);

        for (order_client_id, named) in [("plain", None), ("at-one", Some(1.0))] {
            let why = node
                .send(market_of(order_client_id, "bybit", "BTCUSDT", 0.1, named), Some(&facts))
                .expect_err("7,430 over a 500 ceiling");
            assert!(
                why.contains("order_value_max") && why.contains("7430"),
                "{tier:?} {order_client_id}: {why}"
            );
        }
        assert!(node.submitted.lock().unwrap().is_empty(), "nothing was sent");

        node.send(market_of("small", "bybit", "BTCUSDT", 0.005, Some(1e9)), Some(&facts))
            .expect("371.5 at the market, whatever it names");
        node.venue_saw("small");

        let CommandWire::Submit(mut close) = market_of("close", "bybit", "BTCUSDT", 0.1, None)
        else {
            unreachable!()
        };
        (close.side, close.reduce_only) = (-1, true);
        node.send(CommandWire::Submit(close), Some(&facts)).expect("a close is never sized");
        node.venue_saw("close");
        node.core.shutdown_and_join();
    }
}

/// **A market order with a `trigger_price` is judged at the higher of the trigger and the price the door holds**,
/// so neither number can size it under the ceiling on its own: a far trigger can't hide behind a low mark, and a
/// trigger of 1 can't hide a position worth the mark.
#[test]
fn a_market_order_with_a_trigger_is_judged_at_the_higher_of_the_trigger_and_the_node_price() {
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    node.limits = ceiling_of(500.0);
    let facts = FirstTick::new(false);
    facts.tick(74_300.0);
    let triggered = |order_client_id: &str, qty: f64, trigger: f64| {
        let CommandWire::Submit(mut req) =
            market_of(order_client_id, "bybit", "BTCUSDT", qty, None)
        else {
            unreachable!()
        };
        req.trigger_price = Some(trigger);
        CommandWire::Submit(req)
    };

    // 371.5 at the mark, 1,000 at the trigger: the trigger binds.
    let why = node
        .send(triggered("over-trigger", 0.005, 200_000.0), Some(&facts))
        .expect_err("1,000 at the trigger, over a 500 ceiling");
    assert!(why.contains("order_value_max") && why.contains("1000"), "{why}");
    // 0.1 at the trigger, 7,430 at the mark: the mark binds.
    let why = node
        .send(triggered("over-mark", 0.1, 1.0), Some(&facts))
        .expect_err("7,430 at the mark, over a 500 ceiling");
    assert!(why.contains("order_value_max") && why.contains("7430"), "{why}");
    assert!(node.submitted.lock().unwrap().is_empty(), "nothing was sent");
    node.core.shutdown_and_join();
}

/// **No trading without a price** (the owner's ruling of 2026-10-30, "we cant trade until we get price"): an OPENING
/// market order on the engine's own symbol of a real account with no strategy mounted there used to go out at notional
/// zero, every cap passing, because no quote had reached the tap or the engine. This test pinned that as "the door
/// invents no price" (a market order must not be stopped for want of a number at the door, and the number it names must
/// not size it looser): it was protecting the plain pass of decision 0197, whose `no-reference-price` and floors it
/// took for a floor they are not on a grid with no `min_notional` (ctrader). Now the order is held for the first price,
/// sized and marked at it (`lane_twin_pricing`'s labelled-engine test has the mark: this venue's fill moves it), and
/// refused by name if none comes; a surface with no source has nothing to ask, so there the number it names is still
/// all that can bind it, no more loosely than when the door sized at that number.
#[test]
fn no_trading_without_a_price() {
    let mut node = Node::start("ctrader", "EURUSD", AccountTier::Demo);
    node.limits = ceiling_of(5_000.0);
    let facts = FirstTick::new(false);

    let why = node
        .send(market_of("early", "ctrader", "EURUSD", 0.1, None), Some(&facts))
        .expect_err("no price yet");
    for want in ["`EURUSD`", "no price", "REFUSED"] {
        assert!(why.contains(want), "{want:?} missing: {why}");
    }
    assert!(node.submitted.lock().unwrap().is_empty(), "nothing was sent");

    facts.tick(1.25);
    node.send(market_of("priced", "ctrader", "EURUSD", 100.0, None), Some(&facts))
        .expect("125 under the ceiling, at the first price");
    node.venue_saw("priced");
    let why = node
        .send(market_of("over", "ctrader", "EURUSD", 10_000.0, Some(1.0)), Some(&facts))
        .expect_err("12,500 at the first price, whatever it names");
    assert!(why.contains("order_value_max") && why.contains("12500"), "{why}");

    // No source to ask: the number it names is all that binds it.
    node.send(market_of("no-source", "ctrader", "EURUSD", 0.1, None), None)
        .expect("a surface with no price source");
    node.venue_saw("no-source");
    let why = node
        .send(market_of("named", "ctrader", "EURUSD", 10_000.0, Some(1.0)), None)
        .expect_err("10,000 at the number it names, over a 5,000 ceiling");
    assert!(why.contains("order_value_max") && why.contains("10000"), "{why}");
    node.core.shutdown_and_join();
}

/// **A source that may wait holds the order for the first tick.** A surface that may not is refused at once, and the
/// ask has opened the lane (`no_trading_without_a_price` above).
#[test]
fn an_opening_market_order_is_held_for_the_first_tick_of_its_own_symbol() {
    let mut node = Node::start("ctrader", "EURUSD", AccountTier::Demo);
    let facts = Arc::new(FirstTick::new(true));
    let later = Arc::clone(&facts);
    let ticks = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        later.tick(1.25);
    });
    node.send(market_of("held", "ctrader", "EURUSD", 100.0, None), Some(&*facts))
        .expect("the first tick released it");
    assert_eq!(
        facts.price(vike_execution::testing::account_key("ctrader"), "EURUSD", false),
        Ok(Some(1.25)),
        "the send came back only once the tick had landed"
    );
    ticks.join().expect("the tick");
    node.venue_saw("held");
    node.core.shutdown_and_join();
}

/// **A strategy mount of this boot prices its own symbol, on a lane the tap may never see** (a mount that runs on candle
/// closes alone): the order goes on as it always did.
#[test]
fn a_symbol_a_strategy_mount_prices_owes_no_wait() {
    struct MountFed;
    impl SymbolAdmitter for MountFed {
        fn admission(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
        ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
            panic!("a mounted symbol asks no facts")
        }
        fn price(
            &self,
            _: vike_model::accounts::account_keys::AccountRef,
            _: &str,
            _: bool,
        ) -> Result<Option<f64>, String> {
            panic!("a mounted symbol asks no quote")
        }
        fn priced_by_mount(&self, venue: vike_model::Venue, symbol: &str) -> bool {
            let venue = venue.word();
            (venue, symbol) == ("oanda", "EURUSD")
        }
    }

    impl AccountReadiness for MountFed {
        fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
            0
        }
    }
    let order = market("oanda", "EURUSD", false);
    let roster = [engine("oanda", "EURUSD")];
    assert_eq!(plan_submit_symbol(&order, &roster, Some(&MountFed), true), SymbolPlan::Pass);
}

/// **A close is never held**, flagged or not, and neither is an order with a price of its own or a `paper` engine's. A
/// feed that cannot be had refuses an open at the Preview as at the send (a Preview reads and subscribes nothing).
#[test]
fn a_close_a_priced_order_and_a_paper_engine_owe_no_wait() {
    let venue = "bybit";
    let mounted = "BTCUSDT";
    let pending = Table::eth().with_price(Price::Pending);
    let own = engine(venue, mounted);
    let long = vike_execution::VenueBlock {
        positions: vec![vike_execution::PositionView {
            venue: venue.into(),
            symbol: mounted.into(),
            position_side: vike_model::events::PositionSide::Both,
            size: 1.0,
            average_price: 100.0,
            unrealized: 0.0,
            mark_source: None,
            leverage: 0.0,
            liquidation_price: 0.0,
            margin_mode: vike_model::MarginMode::Cross,
            isolated_margin: None,
            shares: Vec::new(),
            lot: None,
        }],
        ..own.clone()
    };
    let plain_sell = |qty: f64| {
        let CommandWire::Submit(mut req) = market(venue, mounted, false) else { unreachable!() };
        (req.side, req.qty) = (-1, qty);
        CommandWire::Submit(req)
    };
    let plan = |cmd: &CommandWire, block: &vike_execution::VenueBlock, commit| {
        plan_submit_symbol(cmd, std::slice::from_ref(block), Some(&pending), commit)
    };
    assert_eq!(plan(&market(venue, mounted, true), &own, true), SymbolPlan::Pass, "flagged");
    assert_eq!(plan(&plain_sell(1.0), &long, true), SymbolPlan::Pass, "implicit");
    assert!(
        matches!(plan(&plain_sell(2.0), &long, true), SymbolPlan::Place { wait: Some(_), .. }),
        "past the position, an open: the core judges all of it"
    );
    assert_eq!(plan(&submit(venue, mounted, None), &own, true), SymbolPlan::Pass, "priced");
    // A paper engine waits for its own symbol's CURRENT price as a demo one does (the owner, 2026-11-16).
    let paper = vike_execution::VenueBlock { tier: Some(AccountTier::Paper), ..own.clone() };
    assert!(
        matches!(
            plan(&market(venue, mounted, false), &paper, true),
            SymbolPlan::Place { wait: Some(_), .. }
        ),
        "paper"
    );
    assert_eq!(plan(&market(venue, mounted, false), &own, false), SymbolPlan::Pass, "a Preview");

    let failing = Table::eth().with_price(Price::Failing);
    let why = refused(plan_submit_symbol(
        &market(venue, mounted, false),
        std::slice::from_ref(&own),
        Some(&failing),
        false,
    ));
    assert!(why.contains("no price feed for `BTCUSDT`"), "{why}");
}

/// **A symbol the engine does not trade yet is valued by its own facts**, not at the engine's default: an IG epic
/// is 10,000 units, so 0.1 of one at 1.25 is worth 1,250, where the default value would read 0.125.
#[test]
fn a_market_order_on_a_new_symbol_is_judged_with_the_value_of_its_facts() {
    let mut node = Node::start("ig", "EURUSD", AccountTier::Demo);
    node.limits = ceiling_of(500.0);
    let facts = FirstTick::new(false);
    facts.tick(1.25);
    let why = node
        .send(market_of("epic", "ig", "GBPUSD", 0.1, None), Some(&facts))
        .expect_err("1,250 over a 500 ceiling");
    assert!(why.contains("order_value_max") && why.contains("1250"), "{why}");
    assert!(node.submitted.lock().unwrap().is_empty(), "nothing was sent");
    node.core.shutdown_and_join();
}

/// **A `Modify` of a resting MARKET order is sized as the core sizes it**: at the market, never at the number it
/// names (the core's `gate_modify` judges the projected order, and a market order's price is no price). With no
/// price at the door the number it names still binds, as it did. A limit order is sized at the price named.
#[test]
fn a_modify_of_a_resting_market_order_is_sized_as_the_core_sizes_it() {
    use vike_model::OrderType;
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    node.limits = ceiling_of(500.0);
    let facts = FirstTick::new(false);
    facts.tick(74_300.0);
    let no_price = FirstTick::new(false);
    let modify = |qty: f64, price: Option<f64>| CommandWire::Modify {
        order_client_id: "m".into(),
        new_qty: Some(qty),
        new_price: price,
        new_trigger_price: None,
    };
    let market_order = [published("m", OrderType::Market, None)];

    let why = node
        .send_rostered_reading(modify(0.1, Some(1.0)), Some(&facts), &market_order)
        .expect_err("7,430 at the market, over a 500 ceiling");
    assert!(why.contains("order_value_max") && why.contains("7430"), "{why}");
    node.send_rostered_reading(modify(0.005, Some(1e9)), Some(&facts), &market_order)
        .expect("371.5 at the market, whatever it names");

    let why = node
        .send_rostered_reading(modify(0.1, Some(74_300.0)), Some(&no_price), &market_order)
        .expect_err("7,430 at the number it names, the door holds no other");
    assert!(why.contains("7430"), "{why}");
    node.send_rostered_reading(modify(0.1, Some(1.0)), Some(&no_price), &market_order)
        .expect("0.1 at the number it names");

    // A number left on the resting order is no standing price either: the words of a market order with none.
    let stale = [published("m", OrderType::Market, Some(1.0))];
    let why = node
        .send_rostered_reading(modify(0.1, None), Some(&facts), &stale)
        .expect_err("no standing price to size it at");
    assert!(why.contains("no standing price"), "{why}");

    let limit_order = [published("m", OrderType::Limit, Some(1.0))];
    node.send_rostered_reading(modify(0.1, Some(1.0)), Some(&facts), &limit_order)
        .expect("a limit order is worth the price it names");
    node.send_rostered_reading(modify(0.1, Some(74_300.0)), Some(&facts), &limit_order)
        .expect_err("7,430 at the price it names");
    node.core.shutdown_and_join();
}

/// An opening order on an admitted symbol needs a PRICE (the collar, the caps and the margin are
/// judged at the mark): a price already here is a plain placement; none yet is a placement that
/// WAITS for one (market orders included: once priced they are ordinary); a feed that cannot be
/// had is a refusal naming it; a reduce-only order is never held up; the mounted symbol is not
/// asked at all.
#[test]
fn an_opening_order_on_an_admitted_symbol_waits_for_its_price() {
    let roster = [engine("bybit", "BTCUSDT")];
    let plan =
        |facts: &Table, cmd: CommandWire| plan_submit_symbol(&cmd, &roster, Some(facts), true);

    let ready = Table::eth();
    assert!(matches!(
        plan(&ready, market("bybit", "ETHUSDT", false)),
        SymbolPlan::Place { wait: None, admit: Some(_), .. }
    ));

    let pending = Table::eth().with_price(Price::Pending);
    match plan(&pending, submit("bybit", "ETHUSDT", None)) {
        SymbolPlan::Place { wait: Some(w), .. } => {
            assert_eq!(w.route_key.word(), "bybit");
        }
        other => panic!("expected a held placement, got {other:?}"),
    }
    let why = refused(plan(&pending, market("bybit", "ETHUSDT", true)));
    assert!(why.contains("reduce-only") && why.contains("holds none"), "{why}");

    let failing = Table::eth().with_price(Price::Failing);
    let why = refused(plan(&failing, submit("bybit", "ETHUSDT", None)));
    assert!(why.contains("no price feed for `ETHUSDT`") && why.contains("REFUSED"), "{why}");

    assert_eq!(
        plan(&failing, submit("bybit", "BTCUSDT", None)),
        SymbolPlan::Pass,
        "a priced order on the mounted symbol is not this gate's"
    );
}

/// The wait itself: it returns as soon as a price shows, and refuses with a cause when none does.
#[test]
fn the_door_holds_an_order_for_its_first_price_and_then_refuses() {
    use crate::server::symbol_admission::price_wait::await_price;
    let wait = PriceWait { route_key: vike_execution::testing::account_key("bybit") };
    await_price(&Table::eth(), &wait, "ETHUSDT").expect("a price is here");
    let started = Instant::now();
    let err = await_price(&Table::eth().with_price(Price::Pending), &wait, "ETHUSDT")
        .expect_err("no price ever arrives")
        .text;
    assert!(err.contains("no price on this node yet") && err.contains("REFUSED"), "{err}");
    assert!(started.elapsed() >= Duration::from_secs(3), "it waited: {:?}", started.elapsed());
    let err = await_price(&Table::eth().with_price(Price::Failing), &wait, "ETHUSDT")
        .expect_err("the feed is gone")
        .text;
    assert!(err.contains("no price feed"), "{err}");
}

/// **A refusal after the hold carries the lane's own verdict instead of "retry in a moment"** (A54): when the price
/// lane's venue stream is in a gap (IG's `REQERR` for the item, a refused login, a dropped socket) a retry cannot
/// help, and the old words said it could. The words stay byte for byte when the lane has nothing to add (no gap),
/// for a source that does not wait too, and the verdict is the same one a non-waiting source gives at once.
#[test]
fn a_refusal_after_the_hold_carries_the_lanes_verdict_not_retry() {
    use crate::server::symbol_admission::price_wait::await_price;
    let wait = PriceWait { route_key: vike_execution::testing::account_key("ig") };

    let down = Table::eth().with_price(Price::Down);
    let started = Instant::now();
    let err =
        await_price(&down, &wait, "CS.D.GBPUSD.MINI.IP").expect_err("the stream is down").text;
    assert!(
        started.elapsed() >= Duration::from_secs(3),
        "the hold ran first: {:?}",
        started.elapsed()
    );
    assert!(
        err.contains("has no price on this node after 4 s: its price stream is DOWN (ig's stream is in a gap)"),
        "{err}"
    );
    assert!(err.contains("REFUSED") && err.contains("a retry cannot help"), "{err}");
    assert_eq!(
        err,
        "submit: `CS.D.GBPUSD.MINI.IP` has no price on this node after 4 s: its price stream \
         is DOWN (ig's stream is in a gap). The order was REFUSED: a retry cannot help until \
         that stream is back",
        "the lane's verdict, never the old \"retry in a moment\" words"
    );

    // A source that does not wait says it at once, without the hold's seconds.
    let mut instant = Table::eth().with_price(Price::Down);
    instant.waits = false;
    let err = await_price(&instant, &wait, "CS.D.GBPUSD.MINI.IP").expect_err("no hold").text;
    assert!(err.contains("has no price on this node: its price stream is DOWN"), "{err}");

    // No verdict: the old words, unchanged.
    let mut slow = Table::eth().with_price(Price::Pending);
    slow.waits = false;
    let err = await_price(&slow, &wait, "CS.D.GBPUSD.MINI.IP").expect_err("no quote yet").text;
    assert!(
        err.contains("no price on this node yet") && err.contains("retry in a moment"),
        "{err}"
    );
}
