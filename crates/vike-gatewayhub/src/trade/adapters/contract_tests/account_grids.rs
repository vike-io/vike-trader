//! **An account-read venue's mount is judged on the DATAHUB's rows, each symbol on its OWN** (the owner's rule of
//! 2026-12-22, `TradeLaneBridge`'s start): a declared leg gets its kept row's grid, never the mounted symbol's, and a
//! mounted symbol whose bridge states no grid (oanda, ig, fxcm, dukascopy) gets its kept row's; a leg's row that states
//! no floor takes none of the mount's; a leg the account's facts refuse leaves the adapter unstarted; a polymarket start
//! installs no reader. Offline: the kept rows are the test's (`GridCells::kept_from`), and no venue is read.

use std::sync::{Arc, Mutex};

use vike_model::{
    Contract, Instrument, OrderRequest, OrderType, RiskLimits, SymbolProperties, Venue,
};

use super::*;
use crate::trade::adapters::bridge_trade::TradeLaneBridge;
use crate::trade::adapters::grid_cells::GridCells;
use crate::trade::adapters::grid_watch::door_grids;
use crate::trade::adapters::symbol_facts::SymbolPropertiesCache;
use crate::trade::adapters::testutil::{BridgeBackend, Kept, datahub};
use crate::trade::lane::TradeLane;

/// A grid of `tick` and `lot`, floored at one lot.
fn grid_of(tick: f64, lot: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: lot, min_qty: lot, ..Default::default() }
}

/// An account-read venue's arm, armed at the tier it is asked for: it states the mounted symbol's grid (`tick`, `lot`)
/// or none, and no leg's.
struct AccountMount {
    venue: Venue,
    grid: Option<(f64, f64)>,
    starts: AtomicUsize,
}

impl VenueAdapter for AccountMount {
    fn venue(&self) -> Venue {
        self.venue
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        let grid_source =
            if self.grid.is_some() { GridSource::PerSymbolFetch } else { GridSource::NoGrid };
        VenueAdapterDeclaration { addresses_accounts: true, grid_source, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: inputs.tier, held_below_live: None }
    }
    fn start(&self, req: AdapterRequest<'_>) -> AdapterOutcome {
        self.starts.fetch_add(1, Ordering::SeqCst);
        AdapterOutcome {
            exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                client: Box::new(NoopClient),
                bound_tier: req.inputs.tier,
                grid: self.grid.map(|(tick, lot)| grid_of(tick, lot)),
                contract_value: None,
                margin_mode: None,
                leg_grids: Vec::new(),
            }),
            reconcile: None,
            identity: None,
        }
    }
}

static IBKR: AccountMount =
    AccountMount { venue: Venue::Ibkr, grid: Some((0.01, 1.0)), starts: AtomicUsize::new(0) };
static IBKR_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&IBKR)];
static OANDA: AccountMount =
    AccountMount { venue: Venue::Oanda, grid: None, starts: AtomicUsize::new(0) };
static OANDA_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&OANDA)];
static IBKR_PAIR: AccountMount =
    AccountMount { venue: Venue::Ibkr, grid: Some((0.000_05, 1.0)), starts: AtomicUsize::new(0) };
static IBKR_PAIR_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&IBKR_PAIR)];
static FXCM: AccountMount =
    AccountMount { venue: Venue::Fxcm, grid: None, starts: AtomicUsize::new(0) };
static FXCM_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&FXCM)];
/// An ibkr arm whose start states a grid of its own unlike the datahub's (the 0.05 / 10 a pre-fetch once read).
static IBKR_PREFETCH: AccountMount =
    AccountMount { venue: Venue::Ibkr, grid: Some((0.05, 10.0)), starts: AtomicUsize::new(0) };
static IBKR_PREFETCH_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&IBKR_PREFETCH)];
static DUKASCOPY: AccountMount =
    AccountMount { venue: Venue::Dukascopy, grid: None, starts: AtomicUsize::new(0) };
static DUKASCOPY_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&DUKASCOPY)];
static DUKASCOPY_METAL_LEG: AccountMount =
    AccountMount { venue: Venue::Dukascopy, grid: None, starts: AtomicUsize::new(0) };
static DUKASCOPY_METAL_LEG_REG: [VenueAdapterRow; 1] =
    [VenueAdapterRow::Adapter(&DUKASCOPY_METAL_LEG)];
static POLYMARKET: AccountMount =
    AccountMount { venue: Venue::Polymarket, grid: Some((0.01, 1.0)), starts: AtomicUsize::new(0) };
static POLYMARKET_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&POLYMARKET)];

/// A lane over `registry` for `venue`'s DEFAULT account, armed live, whose datahub keeps `kept` and whose venue list
/// is `list` (the facts' public read).
fn lane_of(
    registry: &'static [VenueAdapterRow],
    venue: Venue,
    kept: Vec<Instrument>,
    list: crate::trade::adapters::symbol_facts::InstrumentList,
) -> (TradeLaneBridge, Arc<GridCells>) {
    lane_over(registry, venue, AccountTier::Live, &Arc::new(Mutex::new(kept)), list)
}

/// [`lane_of`] armed at `tier`, over the rows `kept` a test's datahub writes ([`datahub`]).
fn lane_over(
    registry: &'static [VenueAdapterRow],
    venue: Venue,
    tier: AccountTier,
    kept: &Kept,
    list: crate::trade::adapters::symbol_facts::InstrumentList,
) -> (TradeLaneBridge, Arc<GridCells>) {
    let cells = Arc::new(GridCells::default());
    let kept = Arc::clone(kept);
    cells.kept_from(Arc::new(move |v: Venue, symbol: &str, _: Option<&str>| {
        let rows = kept.lock().expect("rows");
        rows.iter().find(|row| row.venue == v && row.raw_symbol == symbol).cloned()
    }));
    let facts = SymbolPropertiesCache::new(list).with_datahub_grids(door_grids(&cells));
    let armed = policy(venue.word(), tier);
    let lane = TradeLaneBridge::with_snapshot(registry, HashMap::new(), snapshot_of(&armed))
        .with_grid_cells(Arc::clone(&cells))
        .with_symbol_facts(Arc::new(facts));
    (lane, cells)
}

/// A start of `venue`'s DEFAULT account on `symbol`, declaring `legs`.
fn start_of(
    venue: Venue,
    symbol: &str,
    legs: &[&str],
) -> (vike_model::accounts::account_keys::AccountRef, vike_gatewayhub_client::proto::AdapterStart) {
    let account =
        vike_model::accounts::account_keys::AccountRef { venue, label: AccountLabel::Default };
    let start = vike_gatewayhub_client::proto::AdapterStart {
        symbol: symbol.into(),
        declared_legs: legs.iter().map(|leg| (*leg).into()).collect(),
        route_key: vike_execution::testing::account_key(venue.word()),
        ..crate::testkit::trade_rig::start_args()
    };
    (account, start)
}

/// The engine's limits of a mount of `symbol` with `legs` on `adapter`'s venue, whose datahub keeps `kept`: the
/// mounted symbol's scalars and every leg's row.
fn mount(
    registry: &'static [VenueAdapterRow],
    adapter: &AccountMount,
    symbol: &str,
    legs: &[&str],
    kept: Vec<Instrument>,
) -> RiskLimits {
    let venue = adapter.venue;
    let no_list = |key: &str| Err::<Vec<Instrument>, String>(format!("{key}: no list is read"));
    let (lane, _) = lane_of(registry, venue, kept, Arc::new(no_list));
    let armed = policy(venue.word(), AccountTier::Live);
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let risk = budget();
    let rig = vike_tradehub_core::test_support::rig::Rig::over(BridgeBackend::over(lane));
    let mut env = rig.env(&tx, &mut live);
    env.risk_profile = Some(&risk);
    env.policy = Some(&armed);
    let legs: Vec<String> = legs.iter().map(|leg| (*leg).to_string()).collect();
    let (engine, _) =
        vike_tradehub_core::make_engine_with_legs(&mut env, venue.word(), symbol, &legs)
            .unwrap_or_else(|e| panic!("a mount the datahub holds every grid of starts: {e}"));
    assert_eq!(adapter.starts.load(Ordering::SeqCst), 1, "the adapter started once");
    engine.gate.limits.clone()
}

/// What the gate lets out of a buy limit of `qty` at `price` of `symbol` on `venue`, judged on `grid`'s scalars and
/// `limits`' rows.
fn sent(
    venue: Venue,
    grid: SymbolProperties,
    limits: &RiskLimits,
    symbol: &str,
    qty: f64,
    price: f64,
) -> OrderRequest {
    let mut judged = RiskLimits::from_properties(&grid);
    judged.symbol_rows = limits.symbol_rows.clone();
    let order = OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("acct"),
        venue,
        symbol: symbol.into(),
        side: 1,
        qty,
        price: Some(price),
        order_type: OrderType::Limit,
        ..Default::default()
    };
    let verdict =
        vike_risk::RiskGate::new(judged).check(&order, &vike_risk::RiskContext::default());
    verdict.request.unwrap_or_else(|| panic!("its own grid admits it: {:?}", verdict.refusal))
}

fn near(got: f64, want: f64) -> bool {
    (got - want).abs() < 1e-9
}

fn row(venue: Venue, symbol: &str, grid: SymbolProperties) -> Instrument {
    Instrument::new(venue, symbol, "BASE", "QUOTE", Contract::CryptoSpot).with_properties(grid)
}

/// **The old defect as a regression row: an ibkr EUR.USD leg on a stock mount (tick 0.01) keeps its OWN 0.00005
/// step**, the datahub's row of it: a buy limit at 1.08521 goes as 1.0852, never 1.09 or 1.08 on the share's tick. The
/// share keeps its own 0.01.
#[test]
fn an_ibkr_fx_leg_on_a_stock_mount_keeps_its_own_step() {
    let (share, pair) = (grid_of(0.01, 1.0), grid_of(0.000_05, 1.0));
    let kept = vec![row(Venue::Ibkr, "AAPL", share), row(Venue::Ibkr, "EUR.USD", pair)];
    let limits = mount(&IBKR_REG, &IBKR, "AAPL", &["EUR.USD"], kept);
    assert_eq!(limits.tick_size, Some(0.01), "the mounted share on its own tick");
    let leg = sent(Venue::Ibkr, share, &limits, "EUR.USD", 20_000.0, 1.085_21);
    assert!(near(leg.price.unwrap_or_default(), 1.0852), "the pair's own 0.00005: {:?}", leg.price);
    let on_share = sent(Venue::Ibkr, share, &limits, "AAPL", 10.0, 190.123);
    assert!(near(on_share.price.unwrap_or_default(), 190.12), "{:?}", on_share.price);
}

/// **An oanda mount, whose bridge states no grid of its mounted symbol, rounds it on its OWN row**, the datahub's:
/// tick 0.00001, a buy limit at 1.085213 going as 1.08521.
#[test]
fn an_oanda_mount_with_no_bridge_grid_rounds_on_its_own_row() {
    let pair = grid_of(0.000_01, 1.0);
    let limits =
        mount(&OANDA_REG, &OANDA, "EUR_USD", &[], vec![row(Venue::Oanda, "EUR_USD", pair)]);
    assert_eq!(
        (limits.tick_size, limits.lot_size),
        (Some(0.000_01), Some(1.0)),
        "the datahub's row"
    );
    let order = sent(Venue::Oanda, pair, &limits, "EUR_USD", 1_000.0, 1.085_213);
    assert!(near(order.price.unwrap_or_default(), 1.085_21), "{:?}", order.price);
}

/// **The datahub's row wins over any grid the ibkr start states** (decision 0337, round 6 item 1): the start's
/// pre-fetch is kept for the contract's multiplier alone, and a grid a start still hands is replaced by the kept row's.
#[test]
fn the_datahub_rows_grid_wins_over_whatever_the_ibkr_start_read() {
    let kept = vec![row(Venue::Ibkr, "AAPL", grid_of(0.01, 1.0))];
    let limits = mount(&IBKR_PREFETCH_REG, &IBKR_PREFETCH, "AAPL", &[], kept);
    assert_eq!(
        (limits.tick_size, limits.lot_size, limits.min_qty),
        (Some(0.01), Some(1.0), Some(1.0)),
        "the datahub's row, never the start's 0.05 / 10"
    );
}

/// **A leg's row that states no floor takes none of the mount's** (decision 0337, `RiskLimits::grid_over`): an ibkr
/// EUR.USD mount, floored at 20 000 by the datahub's row, with an AAPL leg whose row states no minimum: a 10-share buy
/// goes, never refused at the pair's floor.
#[test]
fn a_stock_leg_on_a_pair_mount_is_not_refused_at_the_pairs_floor() {
    let pair = SymbolProperties { min_qty: 20_000.0, ..grid_of(0.000_05, 1.0) };
    let share = SymbolProperties { min_qty: 0.0, ..grid_of(0.01, 1.0) };
    let kept = vec![row(Venue::Ibkr, "EUR.USD", pair), row(Venue::Ibkr, "AAPL", share)];
    let limits = mount(&IBKR_PAIR_REG, &IBKR_PAIR, "EUR.USD", &["AAPL"], kept);
    assert_eq!(limits.min_qty, Some(20_000.0), "the mounted pair keeps its own floor");
    let leg = sent(Venue::Ibkr, pair, &limits, "AAPL", 10.0, 190.123);
    assert!(near(leg.qty, 10.0), "ten shares go: {}", leg.qty);
    assert!(near(leg.price.unwrap_or_default(), 190.12), "the share's own tick: {:?}", leg.price);
}

/// **An account venue's leg its facts refuse leaves the adapter unstarted** (the full start): fxcm answers only a demo
/// account, so a live one's leg with no grid in the datahub's row is refused, the leg's, final (`NoGrid`), before the
/// adapter is asked.
#[test]
fn an_account_venues_refused_leg_leaves_the_adapter_unstarted() {
    let kept = vec![
        row(Venue::Fxcm, "EUR/USD", grid_of(0.000_01, 1_000.0)),
        row(Venue::Fxcm, "USD/JPY", SymbolProperties::default()),
    ];
    let no_list = |key: &str| Err::<Vec<Instrument>, String>(format!("{key}: no list is read"));
    let (lane, _) = lane_of(&FXCM_REG, Venue::Fxcm, kept, Arc::new(no_list));
    let (account, start) = start_of(Venue::Fxcm, "EUR/USD", &["USD/JPY"]);
    let (events, _rx) = vike_execution::event_channel(8);
    let refusal = lane
        .start_adapter(account, AccountTier::Live, &start, events, None)
        .expect_err("a leg with no grid does not start");
    assert_eq!(refusal.block, ArmingBlock::NoGrid, "the venue refused: final");
    let words = &refusal.refusal_text;
    assert!(words.contains("the declared leg USD/JPY: "), "{words}");
    assert!(words.contains("vike-trader data catalog refresh --venue fxcm"), "{words}");
    assert_eq!(FXCM.starts.load(Ordering::SeqCst), 0, "the adapter is never asked to start");
}

/// **A polymarket start installs no grid reader and reads no facts** (its path is its bridge's own, the owner's
/// standing rule): the start goes, the table reads no polymarket grid, and the venue's list is never asked.
#[test]
fn a_polymarket_start_installs_no_reader_and_reads_no_facts() {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let list = move |key: &str| {
        counted.fetch_add(1, Ordering::SeqCst);
        Err::<Vec<Instrument>, String>(format!("{key}: no list is read"))
    };
    let (lane, cells) = lane_of(&POLYMARKET_REG, Venue::Polymarket, Vec::new(), Arc::new(list));
    let (account, start) = start_of(Venue::Polymarket, "12345", &[]);
    let (events, _rx) = vike_execution::event_channel(8);
    lane.start_adapter(account, AccountTier::Live, &start, events, None)
        .unwrap_or_else(|e| panic!("polymarket starts on its bridge's read: {e:?}"));
    assert_eq!(POLYMARKET.starts.load(Ordering::SeqCst), 1, "the adapter started");
    assert!(!cells.reads(Venue::Polymarket), "no grid reader of polymarket");
    assert_eq!(asked.load(Ordering::SeqCst), 0, "no facts read");
}

/// A dukascopy kept row as the datahub keeps a login's list (`vike_dukascopy::test_support::kept_list_for_tests`, the
/// bridge's own catalog over its fixture): the venue's tick and no sizes.
fn dukascopy_row(symbol: &str) -> Instrument {
    let rows = vike_dukascopy::test_support::kept_list_for_tests();
    rows.into_iter()
        .find(|row| row.raw_symbol == symbol)
        .unwrap_or_else(|| panic!("{symbol} is listed"))
}

/// The list a dukascopy start never reads: no public list is the venue's.
fn no_list() -> crate::trade::adapters::symbol_facts::InstrumentList {
    Arc::new(|key: &str| Err::<Vec<Instrument>, String>(format!("{key}: no list is read")))
}

/// **A DEMO dukascopy start whose process holds no JForex list yet STARTS on its pair's own grid** (the CI box 2026-12-23:
/// the start read its mount through the account's facts, which wait for the sidecar's list, which only the start's login
/// states): the kept EURUSD row states the tick an earlier login stated and no lot, the account's facts answer the pair
/// from that row on the bridge's one law (`kept_pair_facts`: the tick and `SIDECAR_MIN_UNITS`), the lot is handed to
/// the datahub and recorded, and the engine is told the datahub's row: tick 0.00001, step and floor 1000.
#[test]
fn a_demo_dukascopy_start_with_no_list_starts_on_its_kept_pairs_tick_and_the_sidecars_lot() {
    let kept: Kept = Arc::new(Mutex::new(vec![dukascopy_row("EURUSD")]));
    let (lane, cells) =
        lane_over(&DUKASCOPY_REG, Venue::Dukascopy, AccountTier::Demo, &kept, no_list());
    let datahub = datahub(&cells, &kept, 1);
    let (account, start) = start_of(Venue::Dukascopy, "EURUSD", &[]);
    let (events, _rx) = vike_execution::event_channel(8);
    let started = lane
        .start_adapter(account, AccountTier::Demo, &start, events, None)
        .unwrap_or_else(|e| panic!("a pair with a kept tick starts before any login: {e:?}"));
    assert_eq!(datahub.join().expect("the datahub"), 1, "the pair's lot, handed over once");
    assert_eq!(DUKASCOPY.starts.load(Ordering::SeqCst), 1, "the adapter started");
    let grid = started.grid.expect("the engine is told the mount's grid");
    assert_eq!((grid.tick_size, grid.step_size, grid.min_qty), (0.000_01, 1000.0, 1000.0));
    let row = kept.lock().expect("rows")[0].properties;
    assert_eq!((row.tick_size, row.step_size), (0.000_01, 1000.0), "the datahub keeps the lot");
}

/// **A metal with no list is still refused, in words, and never takes the pair's grid**: a DEMO dukascopy mount of
/// EURUSD declaring XAUUSD, before any login. The pair is answered from its kept row and its lot handed over; the
/// metal's sizes are the venue's `terms` line, which no kept row states, so the leg is refused "not now" (the known
/// limit: before a first login that start is asked again without end), the refusal is the LEG's, and the adapter is
/// never started.
#[test]
fn a_metal_leg_with_no_list_is_refused_and_never_takes_the_pairs_grid() {
    let kept: Kept = Arc::new(Mutex::new(vec![dukascopy_row("EURUSD"), dukascopy_row("XAUUSD")]));
    let (lane, cells) =
        lane_over(&DUKASCOPY_METAL_LEG_REG, Venue::Dukascopy, AccountTier::Demo, &kept, no_list());
    let (account, start) = start_of(Venue::Dukascopy, "EURUSD", &["XAUUSD"]);
    let (events, _rx) = vike_execution::event_channel(8);
    let refusal = lane
        .start_adapter(account, AccountTier::Demo, &start, events, None)
        .expect_err("a metal leg with no terms does not start");
    let words = &refusal.refusal_text;
    assert!(words.contains("the declared leg XAUUSD: "), "the leg's refusal: {words}");
    assert_eq!(DUKASCOPY_METAL_LEG.starts.load(Ordering::SeqCst), 0, "never started");
    let handed: Vec<String> =
        cells.unrecorded(0).into_iter().map(|(_, change)| change.symbol).collect();
    assert_eq!(handed, ["EURUSD"], "the pair's lot is handed over, nothing of the metal");
}
