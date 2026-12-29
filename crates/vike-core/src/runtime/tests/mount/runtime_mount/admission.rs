//! A mount at run time on a symbol its account does not trade is refused before its strategy starts (decision 0173):
//! the run-time doors ask the order path's own law (`vike_execution::Engine::symbol_denial`) of the mount's symbol.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_order_sessions::OrderSessions;

/// An engine of a venue that FAILS CLOSED on symbols (`RiskLimits::deny_unadmitted_symbols`, set by the node for a
/// demo or live account), trading its own `BTCUSDT` and nothing admitted.
fn failing_closed(factory: StrategyFactory) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(factory),
        ..CoreConfig::default()
    });
    core.hot.engine.gate.limits.deny_unadmitted_symbols = true;
    core
}

/// A quoting factory ([`quoter_factory`]) that counts the strategies it makes.
fn counted_factory(made: &Arc<AtomicUsize>) -> StrategyFactory {
    let step = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut quoter = quoter_factory("RT", &step, &fills, None, &loaded);
    let made = Arc::clone(made);
    Box::new(move |spec: &MountSpec| {
        made.fetch_add(1, Ordering::Relaxed);
        quoter(spec)
    })
}

fn on(symbol: &str, id: &str) -> MountSpec {
    MountSpec { symbol: symbol.into(), ..spec(id) }
}

/// **A runtime mount on a symbol its account does not trade is refused in words, and nothing starts**: on an engine
/// that fails closed, `ETHUSDT` (neither its own symbol nor admitted) would have every order denied
/// `symbol-not-admitted`, so the mount makes no strategy, takes no slot and publishes no row, and the note names the
/// symbol and the account. A re-mount after an unmount is the same verb and meets the same refusal; the same mount on an
/// engine that does not fail closed (a paper book) lands, as before: the law decides, not the door.
#[test]
fn a_runtime_mount_on_a_symbol_its_account_does_not_trade_is_refused_before_it_starts() {
    let made = Arc::new(AtomicUsize::new(0));
    let mut core = failing_closed(counted_factory(&made));
    core.dispatch(mount_command(on("ETHUSDT", "rt-eth")));

    assert!(core.hot.mounts.is_empty(), "nothing mounted: {:?}", core.hot.recent);
    assert!(core.hot.mount_engine.is_empty() && core.mount_views().is_empty(), "no slot, no row");
    assert_eq!(made.load(Ordering::Relaxed), 0, "the strategy was never made, so never started");
    let refused = RefusalCoreMount::SymbolNotAdmitted {
        symbol: "ETHUSDT".into(),
        account: core.hot.engine.route_key,
    };
    // the code compares the id and both typed params: the symbol and the account are named
    assert_eq!(mount_refusals(&core, "rt_eth"), [refused.error_code()], "{:?}", core.hot.recent);

    // the own symbol mounts on the same engine, and after its unmount the refused one is refused again
    core.dispatch(mount_command(on("BTCUSDT", "rt-own")));
    core.dispatch(unmount_command("rt-own"));
    core.dispatch(mount_command(on("ETHUSDT", "rt-eth")));
    assert_eq!(mount_refusals(&core, "rt_eth").len(), 2, "{:?}", core.hot.recent);
    assert_eq!(made.load(Ordering::Relaxed), 1, "only the own symbol's strategy was made");

    let mut paper = failing_closed(counted_factory(&made));
    paper.hot.engine.gate.limits.deny_unadmitted_symbols = false;
    paper.dispatch(mount_command(on("ETHUSDT", "rt-eth")));
    assert_eq!(
        paper.hot.mounts.len(),
        1,
        "an engine that does not fail closed mounts it: {:?}",
        paper.hot.recent
    );
}

/// **A mount the start deactivated meets the same refusal when its parcel lands** (`AccountChange::AddMounts`): the
/// strategy exists already, and it is not mounted on a symbol its engine would deny every order of.
#[test]
fn a_parcel_mount_on_a_symbol_its_account_does_not_trade_is_refused() {
    let made = Arc::new(AtomicUsize::new(0));
    let mut core = failing_closed(counted_factory(&made));
    let step = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let quoter = RtQuoter { label: "P", step, fills, state_out: None, loaded };
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        venue: vike_model::Venue::Sim,
        symbol: "ETHUSDT".into(),
        interval: "1m".into(),
        strategy: (Box::new(quoter) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>).into(),
        symbols: Vec::new(),
        underlying_symbol: None,
        controller_id: Some("parcel-eth".to_string()),
    };
    core.add_mounts_hot(Box::new(vec![mount]));

    assert!(core.hot.mounts.is_empty(), "nothing mounted: {:?}", core.hot.recent);
    let refused = RefusalCoreMount::SymbolNotAdmitted {
        symbol: "ETHUSDT".into(),
        account: core.hot.engine.route_key,
    };
    assert_eq!(
        mount_refusals(&core, "parcel_eth"),
        [refused.error_code()],
        "{:?}",
        core.hot.recent
    );
}

/// **A symbol the account trades still mounts and trades** on an engine that fails closed: its own symbol, and one
/// admitted into it (`extra_symbols`, what an `AdmitSymbol` writes), each mount's order reaching the client on its own
/// symbol.
#[test]
fn an_admitted_symbol_still_mounts_and_trades() {
    let made = Arc::new(AtomicUsize::new(0));
    let mut core = failing_closed(counted_factory(&made));
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    core.dispatch(mount_command(on("ETHUSDT", "rt-eth")));
    core.dispatch(mount_command(on("BTCUSDT", "rt-own")));
    assert_eq!(core.hot.mounts.len(), 2, "both mounted: {:?}", core.hot.recent);
    assert!(
        mount_refusals(&core, "rt_eth").is_empty() && mount_refusals(&core, "rt_own").is_empty()
    );

    for symbol in ["ETHUSDT", "BTCUSDT"] {
        core.drive_strategy_feed_status(vike_model::Venue::Sim, symbol.into(), FeedStatus::Live);
    }
    let sent: Vec<&str> =
        core.hot.engine.client.submissions.iter().map(|r| r.symbol.as_str()).collect();
    assert_eq!(
        sent,
        ["ETHUSDT", "BTCUSDT"],
        "each order reached the client: {:?}",
        core.hot.recent
    );
}
