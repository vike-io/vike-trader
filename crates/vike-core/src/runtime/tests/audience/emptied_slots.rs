//! A slot a hook panic leaves empty is skipped on both lanes; the bar table equals the rule.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- a slot a hook panic leaves empty -------------------------------------------------------------

/// Records its slot on every quote tick and every closed bar it hears; when `panic_next` is set, the next one panics.
struct Hearer {
    slot: usize,
    heard: Arc<Mutex<Vec<usize>>>,
    panic_next: bool,
}

impl Hearer {
    fn hear(&mut self) {
        self.heard.lock().unwrap().push(self.slot);
        if std::mem::take(&mut self.panic_next) {
            panic!("a strategy hook panicked");
        }
    }
}

impl Strategy<LiveBroker<'_>> for Hearer {
    fn on_tick_quote(&mut self, _broker: &mut LiveBroker, _q: &TickQuote) {
        self.hear();
    }

    fn on_bar(&mut self, _broker: &mut LiveBroker, _bar: &vike_marketdata::Bar) {
        self.hear();
    }
}

/// A [`Hearer`] mount on `(sim, BTCUSDT, 1m)` under its own `controller_id`.
fn hearer_mount(
    controller_id: &str,
    slot: usize,
    panic_next: bool,
    heard: &Arc<Mutex<Vec<usize>>>,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some(controller_id.to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(Hearer { slot, heard: Arc::clone(heard), panic_next }).into(),
    }
}

/// Two [`Hearer`] mounts on one pair, slot 0 first: the table lists `[0, 1]`.
fn hearer_core(
    panic_first: bool,
    heard: &Arc<Mutex<Vec<usize>>>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(hearer_mount("first", 0, panic_first, heard)),
        extra_mounts: vec![hearer_mount("second", 1, false, heard)],
        ..CoreConfig::default()
    })
}

/// One quote on `(sim, BTCUSDT)` through the real `Ingest::Quote` arm.
fn quote(core: &mut CoreThread<RecordingClient<OrderSessions>>, ts: i64) {
    core.dispatch(Ingest::Quote(QuoteUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 99.0,
            ask: 101.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }));
}

/// [`quote`] under the panic policy of `run_loop.rs`'s `handle`: a panic is caught, counted in
/// `panics`, and the core enters safe-state and carries on.
fn guarded_quote(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    ts: i64,
    panics: &mut usize,
) {
    if let Err(payload) =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| quote(&mut *core, ts)))
    {
        *panics += 1;
        core.enter_safe_state(vike_utility::panic::payload_text(&*payload).to_owned());
    }
}

/// **A hook panic leaves its slot `None` with no table rebuild, and the tick lane steps past it.**
/// A strategy that panics inside its tick hook unwinds between the `take` and the restore of its
/// slot; the guard enters safe-state and the core keeps dispatching with that slot empty while the
/// table still lists it. Without the lane's `is_some()` re-check the next quote would panic at the
/// `expect` in `step_mount_on_tick`, and slot 1 would never hear it (safe-state re-entered per
/// tick).
///
/// REAL-PANIC variant: `Hearer`'s `on_tick_quote` really panics, through `core.dispatch`, under a
/// test-local `catch_unwind` that mirrors `handle`'s policy (`handle` is private to `run_loop.rs`,
/// so it cannot be called white-box; the unwind through `step_mount_on_tick` is the real one). The
/// panicking quote itself never reaches slot 1 (the unwind aborts the loop first), so slot 1 is
/// asserted on the quotes AFTER it; `an_emptied_slot_the_table_still_lists_is_skipped` pins the
/// both-quotes shape directly.
#[test]
fn the_tick_lane_skips_a_slot_left_empty_by_a_hook_panic() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut core = hearer_core(true, &heard);
    assert_eq!(table(&core, "sim", "BTCUSDT"), [0, 1]);
    let mut panics = 0;

    guarded_quote(&mut core, 1, &mut panics);
    assert_eq!(panics, 1, "the first quote panics inside slot 0's hook");
    assert!(core.hot.mounts[0].is_none(), "the unwind left slot 0 empty");
    assert_eq!(table(&core, "sim", "BTCUSDT"), [0, 1], "...and nothing rebuilt the table");
    assert!(core.cold.fault.is_some(), "the guard entered safe-state");
    let fault = core.cold.fault.clone();
    assert_eq!(*heard.lock().unwrap(), [0], "slot 0 ran; the unwind cut the loop before slot 1");

    guarded_quote(&mut core, 2, &mut panics);
    guarded_quote(&mut core, 3, &mut panics);
    assert_eq!(panics, 1, "safe-state was entered exactly once: later quotes do not panic");
    assert_eq!(*core.cold.fault, fault, "the fault is the first panic's, unchanged");
    assert_eq!(*heard.lock().unwrap(), [0, 1, 1], "slot 1 heard both later quotes, slot 0 none");
    assert!(core.hot.mounts[0].is_none() && core.hot.mounts[1].is_some());
}

/// One closed 1m bar on `(sim, BTCUSDT)` opened at `open`, through the real `Ingest::BarClose` arm, under
/// [`guarded_quote`]'s panic policy (`run_loop.rs`'s `handle`).
fn guarded_bar(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    open: i64,
    panics: &mut usize,
) {
    let bar = vike_marketdata::Bar::ohlcv(open, 100.0, 100.0, 100.0, 100.0, 1.0);
    let update = vike_execution::BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        bar,
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    };
    if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        core.dispatch(Ingest::BarClose(update))
    })) {
        *panics += 1;
        core.enter_safe_state(vike_utility::panic::payload_text(&*payload).to_owned());
    }
}

/// **A bar step whose strategy panics empties its slot, and the bar lane steps past it** (decision 0302). The step
/// leaves the mount and its broker IN their slots and borrows them (`SlotHold`, `step_mount_on_bar_over`); an unwind
/// out of `on_bar` must still leave the slot empty, its step broker gone with it, as taking the mount out of its slot
/// for the call did, so the mount is never stepped again. The guard enters safe-state once; slot 1 hears every bar
/// after the panic and slot 0 none.
#[test]
fn a_bar_step_that_panics_empties_its_slot_and_the_bar_lane_steps_past_it() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut core = hearer_core(true, &heard);
    let mut panics = 0;

    guarded_bar(&mut core, 60_000, &mut panics);
    assert_eq!(panics, 1, "the first bar panics inside slot 0's on_bar");
    assert!(core.hot.mounts[0].is_none(), "the unwind left slot 0 empty");
    assert!(
        core.hot.mount_brokers.first().is_none_or(Option::is_none),
        "...and took its step broker with it"
    );
    assert!(core.cold.fault.is_some(), "the guard entered safe-state");
    let fault = core.cold.fault.clone();
    assert_eq!(*heard.lock().unwrap(), [0], "slot 0 ran; the unwind cut the loop before slot 1");

    guarded_bar(&mut core, 120_000, &mut panics);
    guarded_bar(&mut core, 180_000, &mut panics);
    assert_eq!(panics, 1, "safe-state was entered exactly once: later bars do not panic");
    assert_eq!(*core.cold.fault, fault, "the fault is the first panic's, unchanged");
    assert_eq!(*heard.lock().unwrap(), [0, 1, 1], "slot 1 heard both later bars, slot 0 none");
    assert!(core.hot.mounts[0].is_none() && core.hot.mounts[1].is_some());
    assert!(
        core.hot.mount_brokers.get(1).is_some_and(Option::is_some),
        "slot 1's step broker stays in its slot between steps"
    );
}

/// The same state without the panic: slot 0 is emptied DIRECTLY, no rebuild, so the table still
/// lists it. Slot 1 steps on BOTH quotes and nothing panics.
#[test]
fn an_emptied_slot_the_table_still_lists_is_skipped() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut core = hearer_core(false, &heard);
    core.hot.mounts[0] = None;
    assert_eq!(table(&core, "sim", "BTCUSDT"), [0, 1], "the table was not rebuilt");
    quote(&mut core, 1);
    quote(&mut core, 2);
    assert_eq!(*heard.lock().unwrap(), [1, 1], "slot 1 stepped on both quotes, slot 0 on none");
    assert!(core.cold.fault.is_none(), "nothing panicked");
}

/// Every slot `bar_hearer` lists for series `id`, in its order.
fn bar_table(core: &mut CoreThread<RecordingClient<OrderSessions>>, id: usize) -> Vec<usize> {
    (0..).map_while(|k| core.bar_hearer(id, k)).collect()
}

/// **The bar table equals the rule**, and each mount's own series id is its names': on a fresh core, for series
/// filed before and after the mounts' own, and again after a runtime unmount (whose recompute clears the table) and
/// runtime mounts. The bar lane reads the table by series id instead of asking the rule per slot per bar.
#[test]
fn the_bar_table_is_the_rule_and_a_mounts_series_id_its_names() {
    let mut core = table_core();
    let keys: Vec<vike_model::SeriesKey> = [
        ("sim", "BTCUSDT", "1m"),
        ("sim", "ETHUSDT", "1m"),
        ("sim", "BTCUSDT", "5m"),
        ("sim", "XRPUSDT", "1m"),
        ("sim", "SOLUSDT", "1m"),
        ("okx", "BTC-USDT-SWAP", "1m"),
        ("sim", "ETHUSDT", "5m"),
    ]
    .into_iter()
    .map(|(v, s, i)| vike_model::SeriesKey::from_words(v, s, i).expect("roster venues"))
    .collect();
    let check = |core: &mut CoreThread<RecordingClient<OrderSessions>>, when: &str| {
        for key in &keys {
            let id = core.series_id(*key);
            let rule = hearers_of(core, key.instrument, Audience::Bar { interval: key.interval });
            assert_eq!(bar_table(core, id), rule, "{when}: {key:?}");
        }
        for slot in 0..core.hot.mounts.len() {
            let named = core.hot.mounts[slot].as_ref().and_then(|m| {
                let key = vike_model::SeriesKey::from_words(m.venue.word(), &m.symbol, &m.interval);
                core.hot.bars.get_index_of(&key.ok()?)
            });
            assert_eq!(core.mount_series_id(slot), named, "{when}: slot {slot}'s series");
            if let Some(m) = core.hot.mounts[slot].as_ref() {
                let ms = vike_marketdata::interval::interval_ms(&m.interval).unwrap_or(0);
                assert_eq!(core.mount_bar_ms(slot), ms, "{when}: slot {slot}'s bar length");
            }
        }
    };
    check(&mut core, "fresh");
    check(&mut core, "every series filed");
    core.unmount_strategy_runtime("legs", vike_model::UnmountPosition::Keep);
    assert!(core.hot.mounts[LEGS].is_none(), "the unmount left slot {LEGS} a tombstone");
    check(&mut core, "after an unmount");
    core.mount_strategy_runtime(sim_spec("late-btc", "BTCUSDT"));
    core.mount_strategy_runtime(sim_spec("late-xrp", "XRPUSDT"));
    assert_eq!(core.hot.mounts.len(), 7, "two fresh slots appended: {:?}", core.hot.recent);
    check(&mut core, "after runtime mounts");
    let btc_1m = core.series_id(keys[0]);
    assert_eq!(
        bar_table(&mut core, btc_1m),
        [0, 5],
        "the 1m BTCUSDT bar reaches its two live mounts"
    );
}

/// What mount `slot`'s words name, asked of the map one name at a time as a filing asked it before it compared typed
/// keys: its own series' id (`None` for an empty slot or a series not filed) and its declared row (its own, then each
/// leg's at the leg's venue or the mount's; empty for a slot that declared nothing or holds no mount).
fn named_by_words(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    slot: usize,
) -> (Option<usize>, Vec<Option<usize>>) {
    let Some(m) = core.hot.mounts[slot].as_ref() else { return (None, Vec::new()) };
    let id = |venue: Venue, symbol: &str| {
        let key = vike_model::SeriesKey::from_words(venue.word(), symbol, &m.interval).ok()?;
        core.hot.bars.get_index_of(&key)
    };
    let own = id(m.venue, &m.symbol);
    let legs = &core.hot.mount_symbols[slot];
    let row = if legs.is_empty() {
        Vec::new()
    } else {
        let rows = legs.iter().map(|leg| id(leg.venue.unwrap_or(m.venue), &leg.symbol));
        std::iter::once(own).chain(rows).collect()
    };
    (own, row)
}

/// **A filing finds the slots that wait for it by typed key** (`runtime/cold/series.rs`'s `resolve_unfiled_mount_series`):
/// 100 mounts on 100 symbols at two intervals, three of them declaring legs (one on another venue), their series filed
/// one by one in a scrambled order, two runtime mounts added and a declared one removed halfway. After every filing the
/// slot table (`mount_series`, read raw, not through `mount_series_id`'s by-name answer for an empty entry) and every
/// declared row are what each slot's words name in the map.
#[test]
fn a_filing_resolves_every_waiting_slot_its_words_name() {
    let interval = |i: usize| if i.is_multiple_of(4) { "5m" } else { "1m" };
    let legs = |i: usize| match i {
        7 => vec![MountLeg::same_venue("S8"), MountLeg::at("S9", vike_model::Venue::Okx)],
        12 => vec![MountLeg::same_venue("S13")],
        50 => vec![MountLeg::same_venue("S51"), MountLeg::same_venue("S52")],
        _ => Vec::new(),
    };
    let mut mounts =
        (0..100).map(|i| mount(&format!("m{i}"), &format!("S{i}"), interval(i), legs(i), None));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: mounts.next(),
        extra_mounts: mounts.collect(),
        strategy_factory: Some(mute_factory()),
        ..CoreConfig::default()
    });
    let check = |core: &CoreThread<RecordingClient<OrderSessions>>, when: &str| {
        assert_eq!(core.hot.mount_series.len(), core.hot.mounts.len(), "{when}: one entry a slot");
        for slot in 0..core.hot.mounts.len() {
            let (own, row) = named_by_words(core, slot);
            assert_eq!(core.hot.mount_series[slot], own, "{when}: slot {slot}'s series id");
            assert_eq!(
                core.cold.mount_view_series[slot], row,
                "{when}: slot {slot}'s declared row"
            );
        }
    };
    // every symbol at both intervals, the okx leg's and a symbol only a runtime mount names, in a scrambled order
    let key = |venue: &str, symbol: &str, interval: &str| {
        vike_model::SeriesKey::from_words(venue, symbol, interval).expect("roster venues")
    };
    let mut keys: Vec<vike_model::SeriesKey> = (0..100)
        .map(|i| (i * 37) % 100)
        .flat_map(|i| [key("sim", &format!("S{i}"), "1m"), key("sim", &format!("S{i}"), "5m")])
        .collect();
    keys.insert(31, key("okx", "S9", "1m"));
    keys.insert(77, key("sim", "LATE", "1m"));
    check(&core, "fresh");
    for (n, k) in keys.iter().enumerate() {
        if n == 100 {
            core.mount_strategy_runtime(sim_spec("late-s3", "S3"));
            core.mount_strategy_runtime(sim_spec("late", "LATE"));
            core.unmount_strategy_runtime("m50", vike_model::UnmountPosition::Keep);
            assert!(core.hot.mounts[50].is_none(), "the unmount left slot 50 a tombstone");
            assert_eq!(
                core.hot.mounts.len(),
                102,
                "two fresh slots appended: {:?}",
                core.hot.recent
            );
            check(&core, "after the runtime mounts and the unmount");
        }
        core.series_id(*k);
        check(&core, &format!("after filing {k:?}"));
    }
    // and not vacuous: every live slot found its series, and slot 7's row every leg's, the okx one's too
    let live = (0..core.hot.mounts.len()).filter(|&s| core.hot.mounts[s].is_some());
    assert!(live.clone().all(|s| core.hot.mount_series[s].is_some()), "every live slot's series");
    assert_eq!(live.count(), 101, "100 mounts, two runtime ones, one removed");
    assert!(core.cold.mount_view_series[7].iter().all(Option::is_some), "slot 7's row");
}
