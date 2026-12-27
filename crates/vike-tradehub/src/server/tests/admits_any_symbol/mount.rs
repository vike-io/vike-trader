//! **A runtime MOUNT on a symbol its `demo`/`live` account does not trade yet goes through the door's own law**
//! (`plan_submit_symbol`; the owner's ruling behind decision 0173: an account trades any symbol of its exchange). The
//! plan admits the symbol ahead of the mount on the core's lane, so the mount lands and its strategy's orders pass the
//! engine; what that law refuses is refused as the MOUNT, on its symbol and account, with the refusal an opening order
//! on the symbol gets carried whole as the reason, and nothing is mounted.
//! A mount on a symbol its engine trades, or on any other engine, passes the door untouched: the core judges it
//! (`vike_core`'s mount symbol refusal, the backstop).

use std::sync::atomic::AtomicUsize;

use vike_hub_protocol::refusal::HubRefusal;

use super::*;
use crate::refusals::RefusalTradehubMountVerb;

/// A runtime mount of `buy_hold.rhai` on `venue`'s `symbol`, the account left to the door (the venue's one).
fn mount(venue: &str, symbol: &str) -> CommandWire {
    CommandWire::MountStrategy {
        venue: venue.into(),
        account: None,
        symbol: symbol.into(),
        interval: "1m".into(),
        controller_id: Some(format!("door-{symbol}")),
        file: Some("buy_hold.rhai".into()),
        name: None,
        rhai: None,
        params: serde_json::json!({}),
    }
}

/// **The plan admits a mount's symbol as it admits an opening order's**: the same lookup and the same admission (the
/// symbol's own grid), though a mount carries no quantity; and each refusal is the MOUNT's, on its symbol and account,
/// carrying whole the refusal the opening order on the symbol gets.
#[test]
fn a_mount_on_a_symbol_its_account_does_not_trade_is_planned_by_the_orders_law() {
    let facts = Table::eth();
    let roster = [engine("bybit", "BTCUSDT")];
    let (symbol, admit) =
        placed(plan_submit_symbol(&mount("bybit", "ETHUSDT"), &roster, Some(&facts), true));
    assert_eq!(symbol, "ETHUSDT");
    let admit = admit.expect("the symbol is admitted ahead of the mount");
    assert_eq!(
        (admit.symbol.as_str(), admit.grid.tick_size, admit.grid.lot_size),
        ("ETHUSDT", Some(0.01), Some(0.01)),
        "the symbol's own grid, not the mounted one's"
    );

    let full = vike_execution::VenueBlock {
        extra_symbols: (0..vike_execution::MAX_EXTRA_SYMBOLS)
            .map(|i| format!("S{i}USDT"))
            .collect(),
        ..engine("bybit", "BTCUSDT")
    };
    let uncapped = Table::eth().uncapped();
    let bybit = || engine("bybit", "BTCUSDT");
    refused_as_mount("bybit", "NOSUCHUSDT", bybit(), Some(&facts), "is no user name");
    refused_as_mount("bybit", "SOLUSDT", bybit(), Some(&facts), "no instrument");
    refused_as_mount("bybit", "DOGEUSDT.P", bybit(), Some(&facts), "no lot size");
    refused_as_mount(
        "binance",
        "ETHUSDT.P",
        engine("binance", "BTCUSDT"),
        Some(&facts),
        "spot lane",
    );
    refused_as_mount("bybit", "ETHUSDT", live(bybit()), Some(&uncapped), "ceiling");
    refused_as_mount("bybit", "ETHUSDT", full, Some(&facts), "at most 16 symbols");
    refused_as_mount("bybit", "ETHUSDT", bybit(), None, "cannot look up");
}

/// The mount on `venue`'s `symbol` (its default account, routed as `venue`) is refused as a MOUNT
/// ([`RefusalTradehubMountVerb::SymbolUnadmittable`]): its words say so and name the symbol and the
/// account, and it carries whole the refusal an opening order there gets, which names `cause`.
fn refused_as_mount(
    venue: &str,
    symbol: &str,
    block: vike_execution::VenueBlock,
    source: Option<&dyn SymbolAdmitter>,
    cause: &str,
) {
    let roster = [block];
    let order = frame(plan_submit_symbol(&market(venue, symbol, false), &roster, source, true));
    let mounted = frame(plan_submit_symbol(&mount(venue, symbol), &roster, source, true));
    assert_eq!(mounted.id, "tradehub.mount.symbol_unadmittable", "{venue} {symbol}: {mounted}");
    let carried = RefusalTradehubMountVerb::SymbolUnadmittable {
        symbol: symbol.into(),
        account: venue.into(),
        why: order.clone(),
    };
    assert_eq!(
        mounted,
        HubRefusal::from(carried),
        "{venue} {symbol}: the order's refusal carried whole"
    );
    assert!(
        mounted.text.starts_with(&format!(
            "mount_strategy: the account {venue} does not trade `{symbol}` yet"
        )) && mounted.text.ends_with("Nothing was mounted"),
        "{venue} {symbol}: a mount's words: {mounted}"
    );
    assert!(order.text.contains(cause), "{venue} {symbol}: {order}");
    assert!(mounted.error.is_some(), "{venue} {symbol}: it travels as its own error");
}

/// The refusal frame of `plan`.
fn frame(plan: SymbolPlan) -> HubRefusal {
    match plan {
        SymbolPlan::Refuse(why) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// **Where the core would not deny the mount's orders, the door has nothing to do**: the engine's own symbol, a symbol it
/// admitted already, a paper account (its book is the core's, and its engine fails open) and a block naming no tier
/// pass untouched, asking the source nothing (no lookup, no price lane, no held lane).
#[test]
fn a_mount_its_engine_would_not_deny_passes_untouched() {
    let admitted = vike_execution::VenueBlock {
        extra_symbols: ["ETHUSDT".to_string()].into_iter().collect(),
        ..engine("bybit", "BTCUSDT")
    };
    let paper =
        vike_execution::VenueBlock { tier: Some(AccountTier::Paper), ..engine("bybit", "BTCUSDT") };
    let untiered = vike_execution::VenueBlock { tier: None, ..engine("bybit", "BTCUSDT") };
    for (symbol, block) in [
        ("BTCUSDT", engine("bybit", "BTCUSDT")),
        ("ETHUSDT", admitted),
        ("ETHUSDT", paper),
        ("ETHUSDT", untiered),
    ] {
        let facts = Table::eth();
        let tier = block.tier;
        assert_eq!(
            plan_submit_symbol(&mount("bybit", symbol), &[block], Some(&facts), true),
            SymbolPlan::Pass,
            "{symbol} on {tier:?}"
        );
        assert!(
            facts.asked().is_empty() && facts.events().is_empty() && facts.holds().is_empty(),
            "{symbol} on {tier:?}: asked {:?}, {:?}, {:?}",
            facts.asked(),
            facts.events(),
            facts.holds()
        );
    }
}

/// **End to end: a runtime mount on a listed symbol its `demo` account does not trade is admitted, mounts, and its
/// strategy's order on its own symbol reaches the venue** (the engine fails closed, so before the door admitted the
/// symbol every such order was denied `symbol-not-admitted`). The symbol has no price yet and the mount is not held for
/// one: it places no order now, and the first quote marks the symbol.
#[test]
fn a_runtime_mount_on_a_listed_symbol_is_admitted_and_its_strategys_order_is_not_denied() {
    let _project = declared_project();
    let facts = Table::eth().with_price(Price::Pending);
    let made = Arc::new(AtomicUsize::new(0));
    let mut node = mounting_node(&made);
    node.send(mount("bybit", "ETHUSDT"), Some(&facts))
        .expect("the mount is accepted at once, held for no price");
    assert!(
        facts.events().iter().any(|e| e == "admitted:ETHUSDT"),
        "the admission went ahead of the mount: {:?}",
        facts.events()
    );
    let cell = node.core.snapshot_cell();
    wait_until("the mount to land", || cell.load().mounts.iter().any(|m| m.symbol == "ETHUSDT"));
    assert!(node.blocks()[0].trades("ETHUSDT"), "the account trades the mount's symbol now");
    assert_eq!(made.load(Ordering::Relaxed), 1, "its strategy was made once");

    let lanes = vike_tradehub_core::CoreLaneSink::new(
        node.core.bar_sender(),
        node.core.market_sender(),
        node.core.tick_sender(),
    );
    wait_until("the strategy's order to reach the venue", || {
        quote(&lanes, "ETHUSDT");
        node.submitted.lock().unwrap().iter().any(|o| o.symbol.as_str() == "ETHUSDT")
    });
    node.core.shutdown_and_join();
}

/// **End to end: a runtime mount the door's law refuses is refused as a MOUNT, and nothing starts**: its words name the
/// symbol and the account and carry the law's reason; no admission, no command reaches the core, no strategy is made,
/// no mount is published.
#[test]
fn a_runtime_mount_the_doors_law_refuses_is_refused_as_a_mount_and_nothing_starts() {
    let _project = declared_project();
    let facts = Table::eth();
    let made = Arc::new(AtomicUsize::new(0));
    let mut node = mounting_node(&made);
    let order = frame(plan_submit_symbol(
        &market("bybit", "NOSUCHUSDT", false),
        &node.blocks(),
        Some(&facts),
        false,
    ));
    let why = node
        .send(mount("bybit", "NOSUCHUSDT"), Some(&facts))
        .expect_err("a symbol the venue does not list is refused at the door");
    let mount_refusal = RefusalTradehubMountVerb::SymbolUnadmittable {
        symbol: "NOSUCHUSDT".into(),
        account: "bybit".into(),
        why: order,
    };
    assert_eq!(why, mount_refusal.to_string(), "the mount's refusal, the law's reason inside");
    assert!(!facts.events().iter().any(|e| e.starts_with("admitted:")), "{:?}", facts.events());
    assert_eq!(made.load(Ordering::Relaxed), 0, "no strategy was made");
    assert!(node.core.snapshot_cell().load().mounts.is_empty(), "nothing is mounted");
    node.core.shutdown_and_join();
}

/// A `demo` bybit account on `BTCUSDT` (failing closed, as the mount sets it) whose run-time mounts each run an
/// [`OpensOnQuote`], counted in `made`.
fn mounting_node(made: &Arc<AtomicUsize>) -> Node {
    let made = Arc::clone(made);
    let factory: vike_core::StrategyFactory = Box::new(move |_spec: &vike_execution::MountSpec| {
        made.fetch_add(1, Ordering::Relaxed);
        Ok((Box::new(OpensOnQuote { placed: false }), None))
    });
    Node::start_valued(
        Venue::Bybit,
        "BTCUSDT",
        AccountTier::Demo,
        &[],
        false,
        None,
        None,
        None,
        Some(factory),
    )
}

/// The strategy every mount here runs: one buy limit on its OWN symbol at the first quote it hears.
struct OpensOnQuote {
    placed: bool,
}

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for OpensOnQuote {
    fn on_tick_quote(
        &mut self,
        broker: &mut vike_core::LiveBroker,
        _quote: &vike_marketdata::TickQuote,
    ) {
        if !std::mem::replace(&mut self.placed, true) {
            let limit = vike_model::OrderPlacement::Limit { price: 3000.0 };
            vike_model::OrderBroker::place(
                broker,
                vike_model::SymbolId::OWN,
                "open",
                1,
                1.0,
                limit,
                false,
            );
        }
    }
}

/// One two-sided bybit quote of `symbol` around 3000 on the core's tick lane.
fn quote(lanes: &vike_tradehub_core::CoreLaneSink, symbol: &str) {
    use vike_data::DataClientSink as _;
    lanes.quote(
        vike_model::InstrumentKey::new(Venue::Bybit, symbol),
        vike_marketdata::TickQuote {
            timestamp: 2,
            local_timestamp: 0,
            bid: 2999.0,
            ask: 3001.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: symbol.into(),
        },
    );
}

/// The project this test process declares (`vike_boot::halt::declare_project_state_dir`, one per process: nextest runs
/// each test alone in its process), holding `buy_hold.rhai` in its strategies folder, from which the door reads a wire
/// mount's file as a node's does. ⚠ Bind the guard for the whole test: dropping it removes the project.
#[must_use]
fn declared_project() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("a temp project");
    let state = root.path().join("settings").join("state");
    std::fs::create_dir_all(&state).expect("the project's state dir");
    vike_boot::halt::declare_project_state_dir(Some(state))
        .expect("this process's one declaration");
    let strategies =
        vike_paths::state_path::user_home(root.path(), vike_paths::state_path::LOCAL_USER_ID)
            .expect("a plain id")
            .join(vike_paths::state_path::PROJECT_STRATEGIES_DIR);
    crate::test_strategy_files::write_into(
        &strategies,
        &[("buy_hold.rhai", crate::test_strategy_files::BUY_HOLD)],
    );
    root
}
