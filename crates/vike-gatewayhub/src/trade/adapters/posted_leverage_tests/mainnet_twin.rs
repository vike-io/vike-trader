//! A MAINNET lane twin: a start that cannot hand the figure over is refused.

use super::*;

// ---- a MAINNET lane twin: a start that cannot hand the figure over is refused ---------------------------
//
// The owner opened binance's `live` tier for the lane twin `binance#PERP` (derived from the default row that
// states a leverage). The bridge's one start-time write goes to the REAL account, so where a demo start
// "goes through untouched" after a refused probe (and writes the default), a live twin's start is refused
// before the bridge exists.

/// binance's bridge as it comes up on MAINNET: records the leverage its profile carried.
struct LiveCapture {
    seen: Mutex<Vec<Option<f64>>>,
    tier: AccountTier,
}

impl VenueAdapter for LiveCapture {
    fn venue(&self) -> vike_model::Venue {
        vike_model::Venue::Binance
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { addresses_accounts: true, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: self.tier, held_below_live: None }
    }
    fn start(&self, req: AdapterRequest<'_>) -> AdapterOutcome {
        self.seen.lock().expect("seen").push(req.risk_profile.and_then(|p| p.leverage_max));
        AdapterOutcome {
            exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                client: Box::new(NoopClient),
                bound_tier: self.tier,
                grid: None,
                contract_value: None,
                margin_mode: None,
                leg_grids: Vec::new(),
            }),
            reconcile: None,
            identity: None,
        }
    }
}

static MAINNET_BINANCE: LiveCapture =
    LiveCapture { seen: Mutex::new(Vec::new()), tier: AccountTier::Live };
static MAINNET_BINANCE_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&MAINNET_BINANCE)];
static DEMO_BINANCE: LiveCapture =
    LiveCapture { seen: Mutex::new(Vec::new()), tier: AccountTier::Demo };
static DEMO_BINANCE_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&DEMO_BINANCE)];
/// A second mainnet bridge for the test that starts accounts beside `a_live_twin_whose_figure_…` (the tests
/// of one binary run on threads under `cargo test`, and a shared record would interleave).
static STRICT_MAINNET_BINANCE: LiveCapture =
    LiveCapture { seen: Mutex::new(Vec::new()), tier: AccountTier::Live };
static STRICT_MAINNET_REG: [VenueAdapterRow; 1] =
    [VenueAdapterRow::Adapter(&STRICT_MAINNET_BINANCE)];

/// A lane over `rows` read the way a root reads the store: the lane twin is DERIVED from them.
fn derived_lane(
    registry: &'static [VenueAdapterRow],
    rows: &[vike_secrets::AccountRow],
    reads: PostedReads,
) -> TradeLaneBridge {
    let policy = vike_tradehub_core::AdapterPolicy {
        accounts: AccountDirectory::read(
            Ok::<_, String>(vike_secrets::AccountRows::Known(rows.to_vec())),
            Ok::<_, String>(None),
            Ok::<_, String>(vike_secrets::account_credentials::CredentialRegistry::new()),
        ),
        ..Default::default()
    };
    TradeLaneBridge::with_snapshot(registry, HashMap::new(), snapshot_of(&policy))
        .with_posted_reads(reads)
}

/// A start of `BTCUSDT.P` asking `ask`.
fn perp_start(ask: Option<f64>) -> AdapterStart {
    AdapterStart {
        symbol: "BTCUSDT.P".to_string(),
        route_key: vike_execution::testing::account_key("binance#PERP"),
        ..start(ask, None)
    }
}

/// What a start of `t` came to: the bridge's profile figure when it came up, or the refusal's words.
fn begin_twin(
    lane: &TradeLaneBridge,
    bridge: &LiveCapture,
    t: AccountRef,
    tier: AccountTier,
    s: &AdapterStart,
) -> Result<Vec<Option<f64>>, crate::trade::lane::AdapterRefusal> {
    let (tx, _rx) = vike_execution::event_channel(8);
    bridge.seen.lock().expect("seen").clear();
    match lane.start_adapter(t, tier, s, tx, None) {
        Ok(started) => {
            drop(started);
            Ok(std::mem::take(&mut *bridge.seen.lock().expect("seen")))
        }
        Err(refusal) => {
            assert!(
                bridge.seen.lock().expect("seen").is_empty(),
                "a refused start never reached the bridge: {refusal:?}"
            );
            Err(refusal)
        }
    }
}

#[test]
fn a_live_twin_whose_figure_cannot_be_handed_over_is_refused_before_the_bridge_exists() {
    let default = AccountLabel::Default;
    let stated = [row(3, "binance", AccountTier::Live, &default, Some(5.0))];
    let twin = account_key("binance#PERP");

    // A clean venue: the bridge is handed the owner's figure as its one start-time write.
    let script = Script::holding(2.0);
    let (reads, _) = reads_over(&script);
    let lane = derived_lane(&MAINNET_BINANCE_REG, &stated, reads);
    assert_eq!(
        begin_twin(&lane, &MAINNET_BINANCE, twin, AccountTier::Live, &perp_start(Some(5.0)))
            .expect("a clean start"),
        [Some(5.0)]
    );

    // A refused probe (the account is in isolated margin, or hedge mode, or holds a position at another
    // leverage): REFUSED in words, nothing started, the venue read and never written.
    let mut isolated = Script::holding(2.0);
    isolated.account = Err("the account is in isolated margin".to_string());
    let (reads, _) = reads_over(&isolated);
    let lane = derived_lane(&MAINNET_BINANCE_REG, &stated, reads);
    let refusal =
        begin_twin(&lane, &MAINNET_BINANCE, twin, AccountTier::Live, &perp_start(Some(5.0)))
            .expect_err("the probe refused");
    assert_eq!(refusal.block, vike_model::ArmingBlock::AdapterFailed);
    for want in ["perp lane twin", "isolated margin", "Nothing was written"] {
        assert!(refusal.refusal_text.contains(want), "{want:?} missing: {}", refusal.refusal_text);
    }

    // No ask at all (an older tradehub, a figure the row no longer states): REFUSED, not "the start it
    // always was" (which would write the run profile's number or the default 2x).
    let script = Script::holding(2.0);
    let (reads, _) = reads_over(&script);
    let lane = derived_lane(&MAINNET_BINANCE_REG, &stated, reads);
    let refusal = begin_twin(&lane, &MAINNET_BINANCE, twin, AccountTier::Live, &perp_start(None))
        .expect_err("nothing was asked");
    assert_eq!(refusal.block, vike_model::ArmingBlock::AdapterFailed);
    assert!(refusal.refusal_text.contains("asks the venue for no leverage"), "{refusal:?}");
    assert_eq!(
        script.built.load(Ordering::SeqCst),
        0,
        "no reader was built for a start with no ask"
    );
}

#[test]
fn only_a_mainnet_lane_twin_is_held_to_the_strict_rule() {
    let default = AccountLabel::Default;
    let mut isolated = Script::holding(2.0);
    isolated.account = Err("the account is in isolated margin".to_string());

    // A DEMO twin keeps the demo rule: a refused probe leaves today's start (the profile untouched).
    let (reads, _) = reads_over(&isolated);
    let lane = derived_lane(
        &DEMO_BINANCE_REG,
        &[row(3, "binance", AccountTier::Demo, &default, Some(5.0))],
        reads,
    );
    let demo = account_key("binance#PERP");
    assert_eq!(
        begin_twin(&lane, &DEMO_BINANCE, demo, AccountTier::Demo, &perp_start(Some(5.0)))
            .expect("demo goes through"),
        [None]
    );

    // A labelled LIVE account that states a figure is not a twin: same demo rule at the lane.
    let alt_row = [row(5, "binance", AccountTier::Live, &alt(), Some(5.0))];
    let (reads, _) = reads_over(&isolated);
    let lane = derived_lane(&STRICT_MAINNET_REG, &alt_row, reads);
    let labelled = account_key("binance#ALT");
    assert_eq!(
        begin_twin(
            &lane,
            &STRICT_MAINNET_BINANCE,
            labelled,
            AccountTier::Live,
            &perp_start(Some(5.0))
        )
        .expect("a labelled account is not a twin"),
        [None]
    );

    // The DEFAULT live account (the spot engine, figure stripped in the derived view) asks nothing.
    let live_rows = [row(3, "binance", AccountTier::Live, &default, Some(5.0))];
    let (reads, _) = reads_over(&Script::holding(2.0));
    let lane = derived_lane(&STRICT_MAINNET_REG, &live_rows, reads);
    let spot = account_key("binance");
    let spot_start = AdapterStart { symbol: "BTCUSDT".to_string(), ..perp_start(None) };
    assert_eq!(
        begin_twin(&lane, &STRICT_MAINNET_BINANCE, spot, AccountTier::Live, &spot_start)
            .expect("the spot engine starts"),
        [None]
    );

    // A withheld (data-only) start of the twin uses no credentials and writes nothing: not refused for
    // want of a figure.
    let (reads, _) = reads_over(&Script::holding(2.0));
    let lane = derived_lane(&STRICT_MAINNET_REG, &live_rows, reads);
    let twin = account_key("binance#PERP");
    let mut withheld = perp_start(None);
    withheld.withhold = Some(Withhold::DataOnly);
    assert!(live_twin_must_hand_over(&lane_accounts(&live_rows), twin, AccountTier::Live));
    assert_eq!(
        begin_twin(&lane, &STRICT_MAINNET_BINANCE, twin, AccountTier::Live, &withheld)
            .expect("a data-only start"),
        [None]
    );
}

/// The directory a root builds from `rows` (the twin derived).
fn lane_accounts(rows: &[vike_secrets::AccountRow]) -> AccountDirectory {
    AccountDirectory::read(
        Ok::<_, String>(vike_secrets::AccountRows::Known(rows.to_vec())),
        Ok::<_, String>(None),
        Ok::<_, String>(vike_secrets::account_credentials::CredentialRegistry::new()),
    )
}

#[test]
fn the_lanes_strict_predicate_names_a_derived_live_binance_twin_and_nothing_else() {
    let default = AccountLabel::Default;
    let perp = AccountLabel::parse("PERP").expect("a label");
    let live = AccountTier::Live;
    let dir = lane_accounts(&[row(3, "binance", live, &default, Some(5.0))]);
    let must = |dir: &AccountDirectory, venue: &str, tier, label: &AccountLabel| {
        let venue = vike_model::Venue::from_word(venue).expect("a venue");
        live_twin_must_hand_over(dir, AccountRef { venue, label: *label }, tier)
    };
    assert!(must(&dir, "binance", live, &perp));
    assert!(!must(&dir, "binance", AccountTier::Demo, &perp), "not at demo");
    assert!(!must(&dir, "binance", live, &default), "not the spot engine");
    assert!(!must(&dir, "binance", live, &alt()), "not a labelled account");
    for venue in ["bybit", "okx"] {
        assert!(!must(&dir, venue, live, &perp), "{venue}: live is closed there by the table");
    }
    // A real account that spelled `PERP` (the twin stood down): not a derived twin.
    let real = lane_accounts(&[
        row(3, "binance", live, &default, Some(5.0)),
        row(9, "binance", live, &perp, Some(5.0)),
    ]);
    assert!(!must(&real, "binance", live, &perp));
    // A live row that states nothing derives nothing.
    let none = lane_accounts(&[row(3, "binance", live, &default, None)]);
    assert!(!must(&none, "binance", live, &perp));
}

/// **A live binance row with no figure reaches no venue at all** (the opening of `live` changes nothing for
/// the owner's existing account): the gate answers `None` for a start that asks nothing, and no reader is built.
#[test]
fn a_live_binance_row_with_no_figure_asks_nothing_and_builds_no_reader() {
    let default = AccountLabel::Default;
    let script = Script::holding(10.0);
    let (reads, _) = reads_over(&script);
    let lane = lane(&[row(3, "binance", AccountTier::Live, &default, None)], reads);
    let t = account_key("binance");
    assert_eq!(lane.leverage_cap(t, AccountTier::Live, &start(Some(10.0), None)), None);
    assert_eq!(lane.leverage_cap(t, AccountTier::Live, &start(None, None)), None);
    assert_eq!(script.built.load(Ordering::SeqCst), 0, "no reader was ever built");
    // …and with a figure stated, the gate now opens for the live row: the start's ask reaches the reader.
    let dir = accounts_of(&[row(3, "binance", AccountTier::Live, &default, Some(10.0))]);
    assert_eq!(asked_figure(&dir, t, AccountTier::Live, &start(Some(10.0), None)), Some(10.0));
    // bybit and okx stay closed at live.
    for venue in ["bybit", "okx"] {
        let dir = accounts_of(&[row(3, venue, AccountTier::Live, &default, Some(10.0))]);
        let t = account_key(venue);
        assert_eq!(
            asked_figure(&dir, t, AccountTier::Live, &start(Some(10.0), None)),
            None,
            "{venue}"
        );
    }
}
