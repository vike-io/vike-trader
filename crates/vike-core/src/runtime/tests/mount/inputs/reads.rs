//! A mount reads its inputs as of the close of its bar, each by its declared place.

use super::*;

/// **A mount reads its inputs as of its decision's CLOSE**, from the stored history and from the bars the bar
/// lane brings after: an input bar closing exactly at the decision is seen, the one in progress never is,
/// and a lane's seed under its own key is filed like a venue's bar.
#[test]
fn a_mount_reads_its_inputs_as_of_the_close_of_its_bar() {
    let Rig { mut core, seen, asked, .. } = rig(stored_higher());
    assert!(core.hot.mounts[0].is_some(), "mounted: {:?}", core.hot.recent);
    assert_eq!(*asked.lock().unwrap(), vec![HIGHER.to_string(), LANE.to_string()]);

    // Decides at 07:00: the 4h bar opened at 4h closes at 8h, not yet; the day bar closes at 24h.
    close(&mut core, own_key(), bar(6 * H, 100.0));
    // Decides at 08:00, exactly when the 4h bar opened at 4h closes: seen.
    close(&mut core, own_key(), bar(7 * H, 101.0));
    // The next 4h bar arrives on the bar lane; the decision at 12:00 sees it, the one at 11:00 does not.
    close(&mut core, higher_key(), bar(2 * H4, 30.0));
    close(&mut core, own_key(), bar(10 * H, 102.0));
    close(&mut core, own_key(), bar(11 * H, 103.0));
    // Decides at 24:00, the day bar's close; then a seed of the lane's next day, seen at 48:00.
    close(&mut core, own_key(), bar(23 * H, 104.0));
    core.dispatch(Ingest::BarSeed(Box::new(BarSeed {
        venue: lane_key().instrument.venue,
        symbol: lane_key().instrument.symbol,
        interval: lane_key().interval,
        bars: vec![bar(0, 1.0), bar(DAY, 2.0)],
    })));
    close(&mut core, own_key(), bar(2 * DAY - 2 * H, 105.0));
    close(&mut core, own_key(), bar(2 * DAY - H, 106.0));

    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (6 * H, Some(10.0), None),
            (7 * H, Some(20.0), None),
            (10 * H, Some(20.0), None),
            (11 * H, Some(30.0), None),
            (23 * H, Some(30.0), Some(1.0)),
            (2 * DAY - 2 * H, Some(30.0), Some(1.0)),
            (2 * DAY - H, Some(30.0), Some(2.0)),
        ]
    );
}

/// How many bars each declared place answered at each decision ([`Places`]), one place past them last.
type Listed = Arc<TestMutex<Vec<Vec<usize>>>>;

/// Declares [`HIGHER`] twice and, at each decision, reads every declared place and the one past them.
struct Places {
    listed: Listed,
}

impl Strategy<LiveBroker<'_>> for Places {
    fn inputs(&self) -> Vec<String> {
        vec![HIGHER.into(), LANE.into(), HIGHER.into()]
    }
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        let counts = (0..4).map(|k| b.input_bars(InputId::nth(k)).len()).collect();
        self.listed.lock().unwrap().push(counts);
    }
}

/// **A mount answers each input by its declared PLACE** (`vike_model::InputId`, decision 0271), with no search of a
/// name: a name declared twice opened once and answers at both of its places, and a place past the declared inputs
/// answers nothing.
#[test]
fn a_mount_answers_each_input_by_its_declared_place() {
    let (listed, asked) = (Listed::default(), Arc::default());
    let mut core = core_with(CoreConfig {
        strategy: Some(mount(Box::new(Places { listed: Arc::clone(&listed) }), "places")),
        input_opener: Some(opener(&asked, stored_higher())),
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts[0].is_some(), "mounted: {:?}", core.hot.recent);
    assert_eq!(*asked.lock().unwrap(), vec![HIGHER.to_string(), LANE.to_string()]);
    // Decides at 07:00 (one 4h bar closed, no day bar), then at 24:00 after a third 4h bar came (three, and one).
    close(&mut core, own_key(), bar(6 * H, 100.0));
    close(&mut core, higher_key(), bar(2 * H4, 30.0));
    close(&mut core, own_key(), bar(23 * H, 104.0));
    assert_eq!(*listed.lock().unwrap(), vec![vec![1, 0, 1, 0], vec![3, 1, 3, 0]]);
}

/// **A bar of an input series no mount hears moves nothing else**: the 4h bar of the traded symbol reaches
/// no paper fill clock, no mark, no bar cache and no `on_bar`, because its range spans prices from before
/// the orders resting now.
#[test]
fn a_bar_of_an_input_series_no_mount_hears_moves_nothing_else() {
    let Rig { mut core, seen, .. } = rig(stored_higher());
    close(&mut core, own_key(), bar(6 * H, 100.0));
    let mark = core
        .hot
        .engine
        .account_mark(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"));
    let (heard, clocked) = (seen.lock().unwrap().len(), core.hot.engine.client.bars.len());

    close(&mut core, higher_key(), Bar::ohlcv(2 * H4, 1.0, 500.0, 1.0, 250.0, 1.0));

    assert_eq!(
        core.hot
            .engine
            .account_mark(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT")),
        mark,
        "no mark moved"
    );
    assert_eq!(core.hot.engine.client.bars.len(), clocked, "no paper fill clock ticked");
    assert_eq!(seen.lock().unwrap().len(), heard, "no strategy stepped");
    assert!(!core.hot.bars.contains_key(&higher_key()), "no bar cache holds it");
}

/// Counts the closed bars it steps on.
struct Stepped(Arc<std::sync::atomic::AtomicUsize>);

impl Strategy<LiveBroker<'_>> for Stepped {
    fn on_bar(&mut self, _b: &mut LiveBroker, _bar: &Bar) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// **A STOPPED mount's series still feeds** (decision 0305, `crate::runtime::mount_policy`): only its hooks are
/// cut. Mount `trader` trades the 4h series another mount reads as an input; its not-active policy `stop` stopped
/// it, and the next 4h bar still moves the mark and is filed (the series the mount resumes on keeps no gap), the
/// reader reads it as before, and the stopped mount steps on nothing.
#[test]
fn a_stopped_mounts_series_still_moves_its_mark_and_feeds_a_mount_that_reads_it() {
    let (seen, orders, asked) = (Seen::default(), Arc::default(), Arc::default());
    let stepped = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let trader =
        Mount { interval: "4h".into(), ..mount(Box::new(Stepped(Arc::clone(&stepped))), "trader") };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(reader(&[HIGHER], &seen, &orders)), "reads")),
        extra_mounts: vec![trader],
        input_opener: Some(opener(&asked, stored_higher())),
        mount_not_active_policies: [(
            vike_model::MountId::new("trader"),
            vike_model::NotActivePolicy::Stop,
        )]
        .into_iter()
        .collect(),
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts[1].is_some(), "mounted: {:?}", core.hot.recent);
    core.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Halted)));
    core.run_mount_policies();
    assert!(core.mount_is_stopped(1), "the trader stopped: {:?}", core.hot.recent);
    assert!(!core.mount_is_stopped(0), "the reader pauses, it does not stop");

    close(&mut core, higher_key(), bar(2 * H4, 30.0));
    // the reader's 1h bar closing with it completes the moment (decision 0307), which folds it last (its rank)
    close(&mut core, own_key(), bar(11 * H, 103.0));
    assert_eq!(
        core.hot
            .engine
            .account_mark(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT")),
        Some(30.0),
        "the mark moved"
    );
    assert!(core.hot.bars.contains_key(&higher_key()), "the stopped mount's series is filed");
    assert_eq!(
        stepped.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "the stopped mount steps nothing"
    );
    assert_eq!(
        seen.lock().unwrap().last(),
        Some(&(11 * H, Some(30.0), None)),
        "the reader reads it"
    );
}
