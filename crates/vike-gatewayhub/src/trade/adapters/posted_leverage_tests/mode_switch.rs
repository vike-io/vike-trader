//! The bridge's mode switch runs BEFORE the lane's probe.

use super::*;

// ---- the bridge's mode switch runs BEFORE the lane's probe -------------------------------------------------

/// A bridge that logs its mode heal, its start and (through the reader factory of the test) the lane's probe in
/// ONE sequence, so the order is what is asserted. `refuses`: the heal answers a blocker in words.
struct Healer {
    log: Mutex<Vec<String>>,
    refuses: AtomicBool,
}

impl VenueAdapter for Healer {
    fn venue(&self) -> vike_model::Venue {
        vike_model::Venue::Bybit
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { addresses_accounts: true, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None }
    }
    fn start(&self, req: AdapterRequest<'_>) -> AdapterOutcome {
        self.log
            .lock()
            .expect("log")
            .push(format!("start {:?}", req.risk_profile.and_then(|p| p.leverage_max)));
        AdapterOutcome {
            exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                client: Box::new(NoopClient),
                bound_tier: AccountTier::Demo,
                grid: None,
                contract_value: None,
                margin_mode: None,
                leg_grids: Vec::new(),
            }),
            reconcile: None,
            identity: None,
        }
    }
    fn heal_modes(&self, _inputs: &AdapterInputs<'_>, symbol: &str) -> Result<(), String> {
        self.log.lock().expect("log").push(format!("heal {symbol}"));
        if self.refuses.load(Ordering::SeqCst) {
            Err("bybit: BTCUSDT.P is in HEDGE position mode and holds an open position".to_string())
        } else {
            Ok(())
        }
    }
    fn set_symbol_leverage(
        &self,
        _inputs: &AdapterInputs<'_>,
        _symbol: &str,
        _leverage: f64,
    ) -> Result<(), LeverageWriteError> {
        self.log.lock().expect("log").push("write".to_string());
        Ok(())
    }
}

static HEALER: Healer = Healer { log: Mutex::new(Vec::new()), refuses: AtomicBool::new(false) };
static HEALER_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&HEALER)];

/// Reads that log each reader they build as `probe` into the healer's sequence.
fn logging_reads(script: &Script) -> PostedReads {
    let script = script.clone();
    let factory: ReaderFactory = Arc::new(
        move |_venue: &str,
              _urls: &vike_venues::venue_urls::VenueUrls,
              _credentials: &AccountCredentials<'_>,
              _tier: AccountTier,
              symbol: &str|
              -> Result<Box<dyn LeverageReader>, String> {
            HEALER.log.lock().expect("log").push(format!("probe {symbol}"));
            Ok(Box::new(ScriptedReader(script.clone())))
        },
    );
    PostedReads::scripted(factory, Arc::new(|_: Duration| {}))
}

/// **A hedge or isolated account that states a leverage is healed by the bridge's own switch BEFORE the probe
/// reads its mode** (the start used to probe first, see the old mode, refuse the figure, and only then switch):
/// the heal runs first at the start and at a symbol's commit, only where the probe itself would run, a blocker
/// it reports is a warning and never stops the probe or the start, and an account that asks nothing is not
/// touched at all.
#[test]
fn the_bridges_mode_switch_runs_before_the_probe_reads_the_mode() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let t = account_key("bybit");
    let take = || std::mem::take(&mut *HEALER.log.lock().expect("log"));
    let begin = |lane: &TradeLaneBridge, s: &AdapterStart| {
        let (tx, _rx) = vike_execution::event_channel(8);
        drop(
            lane.start_adapter(t, AccountTier::Demo, s, tx, None)
                .expect("the planted bridge comes up"),
        );
        take()
    };
    take();

    // The start: heal the mounted symbol, probe it, then the bridge starts with the figure.
    let lane = lane_over(&HEALER_REG, &rows, logging_reads(&Script::holding(2.0)));
    assert_eq!(
        begin(&lane, &start(Some(10.0), None)),
        ["heal BTCUSDT.P", "probe BTCUSDT.P", "start Some(10.0)"]
    );

    // A blocker the bridge reports does not stop the probe or the start.
    HEALER.refuses.store(true, Ordering::SeqCst);
    assert_eq!(
        begin(&lane, &start(Some(10.0), None)),
        ["heal BTCUSDT.P", "probe BTCUSDT.P", "start Some(10.0)"]
    );
    HEALER.refuses.store(false, Ordering::SeqCst);

    // Where the probe does not run, nothing is healed: no ask, a cleared row.
    assert_eq!(begin(&lane, &start(None, Some(3.0))), ["start Some(3.0)"]);
    let cleared = [row(1, "bybit", AccountTier::Demo, &default, None)];
    let lane_cleared = lane_over(&HEALER_REG, &cleared, logging_reads(&Script::holding(2.0)));
    assert_eq!(begin(&lane_cleared, &start(Some(10.0), None)), ["start None"]);

    // A symbol admitted on demand: healed, then read (the venue already holds the figure: no write).
    let lane = lane_over(&HEALER_REG, &rows, logging_reads(&Script::holding(10.0)));
    assert_eq!(
        lane.symbol_leverage(t, AccountTier::Demo, &start(Some(10.0), None), "ETHUSDT.P"),
        Some(Ok(10.0))
    );
    assert_eq!(take(), ["heal ETHUSDT.P", "probe ETHUSDT.P"]);
    // …and the mounted symbol and an unasked account are never healed.
    assert_eq!(
        lane.symbol_leverage(t, AccountTier::Demo, &start(Some(10.0), None), "BTCUSDT.P"),
        None
    );
    assert_eq!(lane.symbol_leverage(t, AccountTier::Demo, &start(None, None), "ETHUSDT.P"), None);
    assert_eq!(take(), Vec::<String>::new());
}
