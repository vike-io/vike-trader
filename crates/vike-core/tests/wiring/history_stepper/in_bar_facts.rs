//! `CoreConfig::rests_reduce_only_while_flat`: what a history core's brokers answer
//! `vike_model::OrderBroker::rests_reduce_only_while_flat`, as configured, and a live core refuses `true`.

use super::*;

/// Records on every bar what its broker answers `OrderBroker::rests_reduce_only_while_flat`.
struct ReadsRests(Arc<std::sync::Mutex<Vec<bool>>>);

impl Strategy<LiveBroker<'_>> for ReadsRests {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        let rests = vike_model::OrderBroker::rests_reduce_only_while_flat(broker);
        self.0.lock().unwrap().push(rests);
    }
}

/// What a history core configured `rests` answers its mount on each of two bars.
fn answers(rests: bool) -> Vec<bool> {
    let read = Arc::new(std::sync::Mutex::new(Vec::new()));
    let strategy = Box::new(ReadsRests(Arc::clone(&read)));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", strategy)),
        rests_reduce_only_while_flat: rests,
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, START);
    for k in 0..2 {
        stepper.send(bar_close(k));
    }
    read.lock().map(|r| r.clone()).expect("the mount's reads")
}

#[test]
fn the_history_broker_answers_the_configured_rests_reduce_only_while_flat() {
    assert!(!CoreConfig::default().rests_reduce_only_while_flat, "off by default");
    for rests in [true, false] {
        let read = answers(rests);
        assert!(!read.is_empty(), "the mount heard its bars");
        assert!(read.iter().all(|&r| r == rests), "configured {rests}, read {read:?}");
    }
}

#[test]
#[should_panic(expected = "is a backtest rule")]
fn a_live_core_refuses_rests_reduce_only_while_flat() {
    let config = CoreConfig { rests_reduce_only_while_flat: true, ..CoreConfig::default() };
    let _handle = vike_core::spawn_core(sim_engine(), config);
}
