//! A runtime mount's legs and inputs: what both doors refuse by name, and the slots' symbol universes.

use super::*;
use vike_order_sessions::OrderSessions;

/// A strategy that reads a series by name (decision 0271): a core handed no input opener reads none.
struct ReadsAnInput;

impl Strategy<LiveBroker<'_>> for ReadsAnInput {
    fn inputs(&self) -> Vec<String> {
        vec!["user-coinbase:binance:USDT-USD:1d".to_string()]
    }
}

/// **A mount of a strategy that reads an input, on a core that reads none, is refused by name at both
/// doors**, never run reading `None` (decision 0271): at spawn the slot is tombstoned beside a healthy mount
/// that keeps running, and a runtime mount creates no slot. Each note names the mount and the input. (A core
/// handed an opener reads them: `crate::runtime::inputs_tests`.)
#[test]
fn a_mount_of_a_strategy_reading_an_input_is_refused_by_name() {
    let mount = |strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, id: &str| Mount {
        order_client_id_code: None,
        account: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: strategy.into(),
        symbols: Vec::new(),
        underlying_symbol: None,
        controller_id: Some(id.to_string()),
    };
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let healthy = RtQuoter {
        label: "OK",
        step: Arc::clone(&step),
        fills: Arc::clone(&fills),
        state_out: None,
        loaded: Arc::clone(&loaded),
    };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(ReadsAnInput), "reads")),
        extra_mounts: vec![mount(Box::new(healthy), "healthy")],
        strategy_factory: Some(Box::new(|_spec: &MountSpec| {
            Ok((Box::new(ReadsAnInput) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, None))
        })),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts[0].is_none(), "the spawn door tombstones it");
    assert!(core.hot.mounts[1].is_some(), "the mount beside it keeps running");
    let no_opener = RefusalCoreMount::NoInputOpener {
        names: vike_errors::List::of([crate::NoteCoreItem::Named {
            name: "user-coinbase:binance:USDT-USD:1d".into(),
        }]),
    };
    assert_eq!(
        mount_refusals(&core, "reads"),
        [no_opener.error_code()],
        "recent: {:?}",
        core.hot.recent
    );

    core.dispatch(mount_command(spec("rt-reads")));
    assert_eq!(core.hot.mounts.len(), 2, "the runtime door creates no slot");
    assert_eq!(
        mount_refusals(&core, "rt_reads"),
        [no_opener.error_code()],
        "recent: {:?}",
        core.hot.recent
    );
}

/// Trades `ETHUSDT` beside its own symbol (`Strategy::symbols`, with the own symbol and a blank the
/// rule declares nothing for): one limit on it per feed-status dispatch.
struct LegTrader;

impl Strategy<LiveBroker<'_>> for LegTrader {
    fn symbols(&self) -> Vec<String> {
        vec!["ETHUSDT".into(), "BTCUSDT".into(), " ".into()]
    }

    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        // undeclared, ETHUSDT gets its own id outside the universe, which the drain refuses by name
        let eth = vike_model::OrderBroker::symbol(broker, "ETHUSDT")
            .expect("a mount's broker has a universe");
        vike_model::OrderBroker::place(broker, eth, "", 1, 1.0, limit, false);
    }
}

/// **A runtime mount declares its strategy's legs, as a profile mount does** (step 12 of the one broker
/// plan left it out): `Command::MountStrategy` declares what `Strategy::symbols` names through the rule the
/// daemon's `resolve_mounts` uses, so an order naming the leg is routed there; it was refused as
/// undeclared. Only a leg the mount's engine TRADES is declared: one it does not would be booked on another
/// symbol's single-symbol book, so it stays undeclared, its order is refused, and the note says why.
#[test]
fn a_runtime_mount_declares_the_legs_its_engine_trades() {
    let factory = || -> StrategyFactory {
        Box::new(|_: &MountSpec| {
            Ok((Box::new(LegTrader) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, None))
        })
    };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(factory()),
        ..CoreConfig::default()
    });
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    core.dispatch(mount_command(spec("rt-legs")));
    assert_eq!(
        core.hot.mount_symbols[0],
        [MountLeg::same_venue("ETHUSDT")],
        "{:?}",
        core.hot.recent
    );
    let published = core.mount_views()[0].legs.clone();
    let leg = ("sim".to_string(), "ETHUSDT".to_string());
    assert_eq!(published.as_deref(), Some(&[leg][..]), "the published row names the leg");
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let sent: Vec<&str> =
        core.hot.engine.client.submissions.iter().map(|r| r.symbol.as_str()).collect();
    assert_eq!(sent, ["ETHUSDT"], "the leg's order reached the client: {:?}", core.hot.recent);

    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(factory()),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-untraded")));
    assert!(core.hot.mount_symbols[0].is_empty(), "the engine does not trade ETHUSDT: no leg");
    assert_eq!(core.mount_views()[0].legs, None, "a mount with no leg publishes none");
    let untraded = said_note(&core, NoteCoreMountId::LegsUntraded.word());
    assert_eq!(untraded.len(), 1, "recent: {:?}", core.hot.recent);
    assert_eq!(
        (param(&untraded[0], "legs"), param(&untraded[0], "venue")),
        ("ETHUSDT".into(), "sim".into())
    );
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    assert!(core.hot.engine.client.submissions.is_empty(), "refused by name, never sent elsewhere");
}

/// **A mount on TRADE-COUNT bars that trades another symbol, or reads an input, is refused by name at both doors**
/// (decision 0315; the backtest refuses a portfolio and `[inputs]` on count bars): count series close at no common
/// instant. At spawn each slot is tombstoned and the core keeps running; a runtime mount makes no slot.
#[test]
fn a_count_mount_with_a_leg_or_an_input_is_refused_by_name_at_both_doors() {
    let count_mount =
        |strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, id: &str| Mount {
            order_client_id_code: None,
            account: None,
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: "60t".into(),
            strategy: strategy.into(),
            symbols: Vec::new(),
            underlying_symbol: None,
            controller_id: Some(id.to_string()),
        };
    let leg = vec![MountLeg::same_venue("ETHUSDT")];
    let trader = Mount { symbols: leg, ..count_mount(Box::new(LegTrader), "legs") };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(trader),
        extra_mounts: vec![count_mount(Box::new(ReadsAnInput), "reads")],
        strategy_factory: Some(Box::new(|spec: &MountSpec| {
            let strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send> =
                if spec.controller_id.as_deref() == Some("rt-legs") {
                    Box::new(LegTrader)
                } else {
                    Box::new(ReadsAnInput)
                };
            Ok((strategy, None))
        })),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts.iter().all(Option::is_none), "the spawn door tombstones both");
    let leg = RefusalCoreMount::CountBars {
        refusal: RefusalCoreCountBarMount::Leg {
            leg: "ETHUSDT".into(),
            symbol: "BTCUSDT".into(),
            interval: "60t".into(),
        },
    };
    let input = RefusalCoreMount::CountBars {
        refusal: RefusalCoreCountBarMount::Inputs {
            names: vike_errors::List::of([crate::NoteCoreItem::Named {
                name: "user-coinbase:binance:USDT-USD:1d".into(),
            }]),
            interval: "60t".into(),
        },
    };
    for (mid, why) in [("legs", &leg), ("reads", &input)] {
        assert_eq!(mount_refusals(&core, mid), [why.error_code()], "{mid}: {:?}", core.hot.recent);
    }

    for id in ["rt-legs", "rt-reads"] {
        core.dispatch(mount_command(MountSpec {
            interval: vike_marketdata::test_support::bar_interval("60t"),
            ..spec(id)
        }));
    }
    assert_eq!(core.hot.mounts.len(), 2, "the runtime door makes no slot");
    for (mid, why) in [("rt_legs", &leg), ("rt_reads", &input)] {
        assert_eq!(mount_refusals(&core, mid), [why.error_code()], "{mid}: {:?}", core.hot.recent);
    }
}

/// **A runtime mount hears the drain's refusal on a book that collects nothing for it** (decision 0305, the
/// step-3 review's S2): its quote into a halted account is refused before the mint, and the `Denied` is queued
/// for the mount whatever the engine's capture says, as a runtime mount's leg on a foreign venue's other book
/// would need (the book its arming did not arm), so the strategy is never left with no answer.
#[test]
fn a_runtime_mounts_drain_refusal_is_queued_on_a_book_that_collects_nothing() {
    let step = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-halted")));
    assert!(core.hot.mounts[0].is_some(), "mounted: {:?}", core.hot.recent);
    core.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Halted)));
    core.hot.engine.collect_applied_fills = false; // the book no arming armed
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    assert!(core.hot.engine.client.submissions.is_empty(), "refused before the mint");
    let denied: Vec<(vike_model::OrderClientId, Option<vike_model::OrderStrategyId>)> = core
        .hot
        .engine
        .order_events
        .iter()
        .filter(|e| matches!(e.event.kind, vike_model::OrderEventKind::Denied { .. }))
        .map(|e| {
            (vike_order_sessions::test_support::name(e.order_client_id), e.event.order_strategy_id)
        })
        .collect();
    let [(id, order)] = denied.as_slice() else { panic!("one Denied queued: {denied:?}") };
    assert_eq!(*order, vike_model::OrderStrategyId::new(1), "under the id its place returned");
    assert_eq!(core.mount_of_name(id), Some(0), "for the mount that asked");
}

/// Declares `ethusdt.p` beside its own symbol: its kept row's user name is `ETHUSDT.P` on bybit (decision 0290).
struct RespelledLeg;

impl Strategy<LiveBroker<'_>> for RespelledLeg {
    fn symbols(&self) -> Vec<String> {
        vec!["ethusdt.p".into()]
    }
}

/// **A runtime mount refuses a leg the control door writes another way, as a profile mount does** (the
/// C-D4 follow-up, at the one rule both declare through): the strategy's orders would name the leg as
/// written and miss its book, so the mount is refused by name and no slot is made.
#[test]
fn a_runtime_mount_refuses_a_leg_the_door_spells_another_way() {
    let perpetual = vike_model::Contract::Perp(vike_model::ContractPerp {
        margining: vike_model::Margining::Linear,
        settle: vike_model::Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    vike_catalog::hold_kept_list(
        "bybit",
        vec![vike_model::Instrument::new(Venue::Bybit, "ETHUSDT.P", "ETH", "USDT", perpetual)],
    );
    let mut core = crate::runtime::test_support::core_of(
        vike_execution::testing::engine_on(
            Venue::Bybit,
            "BTCUSDT",
            RecordingClient::<OrderSessions>::default(),
        ),
        Vec::new(),
        CoreConfig {
            seed_cash: 10_000.0,
            strategy_factory: Some(Box::new(|_: &MountSpec| {
                Ok((
                    Box::new(RespelledLeg) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
                    None,
                ))
            })),
            ..CoreConfig::default()
        },
    );
    core.dispatch(mount_command(MountSpec {
        venue: vike_model::Venue::Bybit,
        ..spec("rt-respelled")
    }));
    assert!(core.hot.mounts.is_empty(), "the runtime door creates no slot: {:?}", core.hot.recent);
    let why = mount_refusals(&core, "rt_respelled");
    assert_eq!(
        why.iter().map(|c| c.id).collect::<Vec<_>>(),
        [reason(RefusalCoreMountId::LegRespelled)]
    );
    let words = param(&why[0], "why");
    assert!(words.starts_with("`ethusdt.p`"), "{words}");
    assert!(words.contains("is written `ETHUSDT.P` on bybit"), "{words}");
}

/// **A runtime mount keeps the other slots' symbol universes**: a slot's (its own symbol first) is built when it
/// mounts, and a later mount's rebuild keeps an unchanged slot's, copying none of its names again.
#[test]
fn a_runtime_mount_keeps_the_other_slots_symbol_universes() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-a")));
    let first = core.cold.mount_universes[0].clone().expect("a mounted slot has a universe");
    assert_eq!(first.names, ["BTCUSDT"]);
    core.dispatch(mount_command(spec("rt-b")));
    assert_eq!(core.cold.mount_universes.len(), 2, "the new slot has its own");
    let kept = core.cold.mount_universes[0].as_ref().expect("the first slot keeps one");
    assert!(Arc::ptr_eq(&first, kept), "an unchanged slot's universe is kept, not built again");
}
