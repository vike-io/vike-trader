//! What every non-bar lane hands its mount, pinned per lane on one core.

use super::*;

/// What every non-bar lane hands its mount (`crates/vike-core/src/runtime/strategy_drive/hooks.rs`'s
/// `step_mount_hook`), pinned per lane on ONE core. Each lane held a hand copy of that body until they
/// shared one, so this is the witness that none of them moved: the lane's own price, else the MOUNT
/// symbol's standing mark (never the underlying's, never the foreign venue's), the mount symbol's
/// position, the sizing equity and lot of the mount's engine, the closed bars of the mount's own series,
/// the lane's own clock, the warmup gate on the tick lane alone, and the drain on the mount's own
/// `(venue, symbol)`.
mod non_bar_lanes {
    use std::sync::{Arc, Mutex};

    use super::*;
    use vike_marketdata::TickQuote;

    use crate::runtime::test_support::core_with;

    /// One hook delivery: the lane, the mount, and the broker's scalars as the hook saw them.
    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Seen {
        lane: &'static str,
        mount: &'static str,
        price: f64,
        position: f64,
        equity: f64,
        lot_size: f64,
        /// `OrderBroker::instrument_grid` for the mount's own symbol: the gate's whole grid.
        grid: Option<vike_model::Grid>,
        bars: usize,
        index: usize,
        now: i64,
    }

    struct Probe {
        mount: &'static str,
        warmup: usize,
        seen: Arc<Mutex<Vec<Seen>>>,
    }

    impl Probe {
        /// Record what `lane` handed this mount, then rest one buy labelled with the lane for the lane's
        /// drain to place (each place its own id).
        fn record(&self, lane: &'static str, b: &mut LiveBroker) {
            self.seen.lock().unwrap().push(Seen {
                lane,
                mount: self.mount,
                price: b.price,
                position: b.position_now().0,
                equity: vike_model::OrderBroker::equity(b),
                lot_size: b.limits_now()[0],
                grid: vike_model::OrderBroker::instrument_grid(b, SymbolId::OWN),
                bars: b.history().len(),
                index: b.index,
                now: b.now,
            });
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            vike_model::OrderBroker::place(b, SymbolId::OWN, lane, 1, 1.0, limit, false);
        }
    }

    impl Strategy<LiveBroker<'_>> for Probe {
        fn warmup(&self) -> usize {
            self.warmup
        }
        fn on_tick_quote(&mut self, b: &mut LiveBroker, _q: &TickQuote) {
            self.record("tick", b);
        }
        fn on_feed_status(&mut self, b: &mut LiveBroker, _status: FeedStatus) {
            self.record("feed_status", b);
        }
        fn on_tick_mark(&mut self, b: &mut LiveBroker, _mark: &TickMark) {
            self.record("mark", b);
        }
        fn on_tick_quote_reference(&mut self, b: &mut LiveBroker, _venue: Venue, _q: &TickQuote) {
            self.record("reference", b);
        }
        fn on_flow_toxicity(&mut self, b: &mut LiveBroker, _flow: FlowToxicity) {
            self.record("flow", b);
        }
        fn on_strategy_params(&mut self, b: &mut LiveBroker, _params: &vike_model::StrategyParams) {
            self.record("params", b);
        }
    }

    /// A mount on `(sim, BTCUSDT, 1m)` under its own controller id.
    fn probe_mount(
        id: &'static str,
        warmup: usize,
        symbols: Vec<MountLeg>,
        underlying: Option<&str>,
        seen: &Arc<Mutex<Vec<Seen>>>,
    ) -> Mount {
        Mount {
            order_client_id_code: None,
            account: None,
            symbols,
            controller_id: Some(id.to_string()),
            underlying_symbol: underlying.map(str::to_string),
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            strategy: Box::new(Probe { mount: id, warmup, seen: Arc::clone(seen) }).into(),
        }
    }

    #[test]
    fn every_non_bar_lane_hands_its_mount_the_same_broker_and_drains_on_its_own_series() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut core = core_with(CoreConfig {
            seed_cash: 10_000.0,
            // hears every lane: watches SPOT (the mark lane), declares a leg on okx (the reference lane)
            strategy: Some(probe_mount(
                "probe",
                0,
                vec![MountLeg::at("BTC-USDT-SWAP", vike_model::Venue::Okx)],
                Some("SPOT"),
                &seen,
            )),
            // shares the pair, so it hears the own-pair lanes and the tick, and never reaches warmup
            extra_mounts: vec![probe_mount("late", 99, Vec::new(), None, &seen)],
            ..CoreConfig::default()
        });
        let id = core.series_id(
            vike_model::SeriesKey::from_words(vike_model::Venue::Sim.word(), "BTCUSDT", "1m")
                .expect("a series key"),
        );
        // three closed bars, all closed by the lanes' clocks below (as live: a hook is lent bars it has seen close), so
        // the core clock's floor at the newest close (`seen_clock`) moves no lane's drain
        core.hot.bars[id].seed((-3..0).map(|k| flat_bar_unit_volume(k * 60_000, 100.0)).collect());
        core.hot.engine.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
                vike_model::events::PositionSide::Both,
            ),
            vike_execution::PositionEntry { size: 3.0, average_price: 100.0, ..Default::default() },
        );
        // each mount's own share of the account's 3 (`StepReads::ledgers`): every lane reads its mount's own, never the
        // account's
        for (slot, size) in [(0, 2.0), (1, 1.0)] {
            let share = &mut core.hot.mount_attribution[slot];
            (share.size, share.average_price) = (size, 100.0);
        }
        core.hot.engine.account.set_mark_from(
            vike_model::Venue::Sim,
            "BTCUSDT",
            123.0,
            MarkSource::VenueMark,
            0,
        );
        // the underlying's own mark: a lane that read it in place of the mount symbol's says 7.0
        core.hot.engine.account.set_mark_from(
            vike_model::Venue::Sim,
            "SPOT",
            7.0,
            MarkSource::VenueMark,
            0,
        );
        core.hot.engine.gate.limits.lot_size = Some(0.5);
        core.hot.engine.gate.limits.tick_size = Some(0.25);
        core.hot.engine.gate.limits.min_qty = Some(0.5);
        core.hot.engine.gate.limits.min_notional = Some(10.0);
        core.hot.engine.now_ms = 5_000;
        let equity = core.engine(0).sizing_equity(core.seed_of(0), &core.hot.config.price_config);

        core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
        core.drive_strategy_flow(
            vike_model::Venue::Sim,
            "BTCUSDT".into(),
            FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 1 },
        );
        core.drive_strategy_params(&ParamsUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval("1m"),
            mount_id: Some("probe".into()),
            params: vike_model::StrategyParams::Xemm(vike_model::XemmParams::default()),
        });
        core.drive_strategy_mark(Venue::Sim, vike_marketdata::Symbol::from("SPOT"), 7.5, 6_000);
        let okx = vike_marketdata::Symbol::from("BTC-USDT-SWAP");
        let reference = core.tick_row(core.hot.tick_row_last, Venue::Okx, okx);
        core.drive_strategy_reference_quote(reference, 99.0, 101.0, 1.0, 1.0, 7_000);
        // LAST: the tick lane first marks the engine at its own price
        let q = TickQuote {
            timestamp: 8_000,
            local_timestamp: 8_000,
            bid: 129.9,
            ask: 130.1,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: "BTCUSDT".into(),
        };
        core.drive_strategy_tick_named("sim", "BTCUSDT", 130.0, 130.0, 8_000, |s, ctx| {
            s.on_tick_quote(ctx, &q)
        });
        let tick_equity =
            core.engine(0).sizing_equity(core.seed_of(0), &core.hot.config.price_config);

        let at = |lane, mount, price, equity, now| Seen {
            lane,
            mount,
            price,
            position: if mount == "late" { 1.0 } else { 2.0 },
            equity,
            lot_size: 0.5,
            grid: Some(vike_model::Grid {
                tick_size: Some(0.25),
                lot_size: Some(0.5),
                min_notional: Some(10.0),
                min_qty: Some(0.5),
            }),
            bars: 3,
            index: 2,
            now,
        };
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                at("feed_status", "probe", 123.0, equity, 5_000),
                at("feed_status", "late", 123.0, equity, 5_000),
                at("flow", "probe", 123.0, equity, 5_000),
                at("flow", "late", 123.0, equity, 5_000),
                at("params", "probe", 123.0, equity, 5_000),
                at("mark", "probe", 123.0, equity, 6_000),
                at("reference", "probe", 123.0, equity, 7_000),
                // `late` hears the tick too, below its warmup: the gate is the tick lane's alone
                at("tick", "probe", 130.0, tick_equity, 8_000),
            ]
        );
        let sent: Vec<_> = core
            .hot
            .engine
            .client
            .submissions
            .iter()
            .map(|r| (r.venue.word(), r.symbol.as_str()))
            .collect();
        assert_eq!(
            sent,
            vec![("sim", "BTCUSDT"); 8],
            "every lane drains on the mount's own series"
        );
    }
}
