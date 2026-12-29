//! **A declared leg is judged on its OWN grid, the door's** (decision 0337, `TradeLaneBridge`'s start): a lent venue's
//! leg gets the grid `TradeLane::symbol_facts` states of it (the datahub's kept row, on every network: a demo account
//! reads live's rows), which replaces any row the bridge read itself; a leg the datahub holds no row of, on a venue that
//! does not answer, refuses the start in words. A refusal that may pass on a later try blocks the account
//! `VenueUnreachable` (the tradehub's backoff asks again), a final one `NoGrid`. Offline: the kept rows are the test's
//! (`GridCells::kept_from`) and the venue's lists are the test's.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use vike_gatewayhub_client::proto::AdapterStart;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{Contract, Instrument, SymbolProperties, Venue};

use super::*;
use crate::trade::adapters::bridge_trade::TradeLaneBridge;
use crate::trade::adapters::grid_cells::GridCells;
use crate::trade::adapters::grid_watch::door_grids;
use crate::trade::adapters::symbol_facts::{
    FAILED_TTL, InstrumentList, LISTING_TTL, SymbolPropertiesCache,
};
use crate::trade::adapters::testutil::BridgeBackend;
use crate::trade::lane::TradeLane;

/// DOGE's grid: a whole coin a lot.
fn doge() -> SymbolProperties {
    SymbolProperties { tick_size: 0.000_01, step_size: 1.0, min_qty: 1.0, ..Default::default() }
}

/// BTC's grid as the datahub keeps it: a lot far finer than DOGE's.
fn btc() -> SymbolProperties {
    SymbolProperties {
        tick_size: 0.01,
        step_size: 0.000_01,
        min_qty: 0.000_01,
        ..Default::default()
    }
}

/// A grid of `tick` and `step`, floored at one step.
fn grid_of(tick: f64, step: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: step, min_qty: step, ..Default::default() }
}

fn row(raw: &str, grid: SymbolProperties) -> Instrument {
    Instrument::new(Venue::Binance, raw, "BASE", "USDT", Contract::CryptoSpot).with_properties(grid)
}

/// A binance arm that grids no leg itself unless `bridge_leg` (a wrong BTCUSDT row, the bridge's own read the door's
/// replaces): armed at `tier`, started on DOGE's grid, its starts counted.
struct DogeMount {
    tier: AccountTier,
    bridge_leg: Option<f64>,
    starts: AtomicUsize,
}

impl VenueAdapter for DogeMount {
    fn venue(&self) -> Venue {
        Venue::Binance
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration {
            addresses_accounts: true,
            grid_source: GridSource::PerSymbolFetch,
            ..PLANTED_DECLARATION
        }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: self.tier, held_below_live: None }
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        self.starts.fetch_add(1, Ordering::SeqCst);
        AdapterOutcome {
            exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                client: Box::new(NoopClient),
                bound_tier: self.tier,
                grid: Some(doge()),
                contract_value: None,
                margin_mode: None,
                leg_grids: self
                    .bridge_leg
                    .map(|tick| ("BTCUSDT".to_string(), grid_of(tick, 1.0)))
                    .into_iter()
                    .collect(),
            }),
            reconcile: None,
            identity: None,
        }
    }
}

static GRIDDED: DogeMount =
    DogeMount { tier: AccountTier::Live, bridge_leg: Some(0.5), starts: AtomicUsize::new(0) };
static GRIDDED_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&GRIDDED)];
static SILENT: DogeMount =
    DogeMount { tier: AccountTier::Live, bridge_leg: None, starts: AtomicUsize::new(0) };
static SILENT_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&SILENT)];
static DEMO: DogeMount =
    DogeMount { tier: AccountTier::Demo, bridge_leg: None, starts: AtomicUsize::new(0) };
static DEMO_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&DEMO)];
static RETRIED: DogeMount =
    DogeMount { tier: AccountTier::Live, bridge_leg: None, starts: AtomicUsize::new(0) };
static RETRIED_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&RETRIED)];
static UNLISTED: DogeMount =
    DogeMount { tier: AccountTier::Live, bridge_leg: None, starts: AtomicUsize::new(0) };
static UNLISTED_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&UNLISTED)];

/// A lane over `registry` for binance's DEFAULT account at `tier`, whose datahub holds `kept` and whose venue answers
/// each list key of `lists` with its rows (any other key: no answer). The facts answer a mainnet row on the door's
/// grids, as the composition root wires them (`gatewayhub_cli/wire.rs`).
fn lane(
    registry: &'static [VenueAdapterRow],
    tier: AccountTier,
    kept: Vec<Instrument>,
    lists: Vec<(&'static str, Vec<Instrument>)>,
) -> TradeLaneBridge {
    let list: InstrumentList = Arc::new(move |key: &str| {
        lists
            .iter()
            .find(|(listed, _)| *listed == key)
            .map(|(_, rows)| rows.clone())
            .ok_or_else(|| format!("{key}: the venue does not answer"))
    });
    lane_on(registry, tier, kept, list, FAILED_TTL)
}

/// [`lane`] over the venue's list `list`, a failed read of it remembered for `failed_ttl`.
fn lane_on(
    registry: &'static [VenueAdapterRow],
    tier: AccountTier,
    kept: Vec<Instrument>,
    list: InstrumentList,
    failed_ttl: Duration,
) -> TradeLaneBridge {
    let cells = Arc::new(GridCells::default());
    cells.kept_from(Arc::new(move |_: Venue, symbol: &str, _: Option<&str>| {
        kept.iter().find(|row| row.raw_symbol == symbol).cloned()
    }));
    let facts = SymbolPropertiesCache::with_ttls(list, LISTING_TTL, failed_ttl)
        .with_datahub_grids(door_grids(&cells));
    TradeLaneBridge::with_snapshot(registry, HashMap::new(), snapshot_of(&policy("binance", tier)))
        .with_grid_cells(cells)
        .with_symbol_facts(Arc::new(facts))
}

/// A start of binance's DEFAULT account on DOGEUSDT, declaring the BTCUSDT leg.
fn doge_start() -> (AccountRef, AdapterStart) {
    let account = AccountRef { venue: Venue::Binance, label: AccountLabel::Default };
    let start = AdapterStart {
        symbol: "DOGEUSDT".into(),
        declared_legs: vec!["BTCUSDT".into()],
        route_key: vike_execution::testing::account_key("binance"),
        ..crate::testkit::trade_rig::start_args()
    };
    (account, start)
}

/// The engine a DOGE mount trading a BTCUSDT leg starts with over `lane`, at `tier`, on `adapter`.
fn doge_mount_with_btc_leg(
    lane: TradeLaneBridge,
    tier: AccountTier,
    adapter: &DogeMount,
) -> vike_model::RiskLimits {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let (armed, risk) = (policy("binance", tier), budget());
    let rig = vike_tradehub_core::test_support::rig::Rig::over(BridgeBackend::over(lane));
    let mut env = rig.env(&tx, &mut live);
    env.risk_profile = Some(&risk);
    env.policy = Some(&armed);
    let legs = vec!["BTCUSDT".to_string()];
    let (engine, _) =
        vike_tradehub_core::make_engine_with_legs(&mut env, "binance", "DOGEUSDT", &legs)
            .unwrap_or_else(|e| panic!("a mount whose leg the datahub holds starts: {e}"));
    assert_eq!(adapter.starts.load(Ordering::SeqCst), 1, "the adapter started once");
    assert_eq!(engine.gate.limits.lot_size, Some(1.0), "the mounted symbol keeps DOGE's lot");
    let mut limits = vike_model::RiskLimits::from_properties(&doge());
    limits.symbol_rows = engine.gate.limits.symbol_rows.clone();
    limits
}

/// What the gate lets out of a BTCUSDT buy of `qty` (a limit at `price`, else a market order) on `limits`.
fn sent(limits: &vike_model::RiskLimits, qty: f64, price: Option<f64>) -> vike_model::OrderRequest {
    let order = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("leg"),
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty,
        price,
        order_type: if price.is_some() {
            vike_model::OrderType::Limit
        } else {
            vike_model::OrderType::Market
        },
        ..Default::default()
    };
    let verdict =
        vike_risk::RiskGate::new(limits.clone()).check(&order, &vike_risk::RiskContext::default());
    verdict.request.unwrap_or_else(|| panic!("the leg's own grid admits it: {:?}", verdict.refusal))
}

fn near(got: f64, want: f64) -> bool {
    (got - want).abs() < 1e-9
}

/// **A DOGE mount (a whole coin a lot) rounds a BTCUSDT leg on the DATAHUB's BTC grid**: not DOGE's, not the venue
/// list's (tick 0.1, step 0.001) and not the bridge's own leg row (tick 0.5): 0.123456 BTC goes as 0.12346 and a limit
/// at 50 000.034 as 50 000.03. The same order on DOGE's scalars alone (the defect) is denied.
#[test]
fn a_binance_leg_is_rounded_on_the_datahubs_grid_never_the_mounts_or_the_bridges() {
    let lane = lane(
        &GRIDDED_REG,
        AccountTier::Live,
        vec![row("DOGEUSDT", doge()), row("BTCUSDT", btc())],
        vec![("binance", vec![row("DOGEUSDT", doge()), row("BTCUSDT", grid_of(0.1, 0.001))])],
    );
    let limits = doge_mount_with_btc_leg(lane, AccountTier::Live, &GRIDDED);
    let market = sent(&limits, 0.123_456, None);
    assert!(near(market.qty, 0.123_46), "BTC's step 0.00001: qty {}", market.qty);
    let limit = sent(&limits, 0.123_456, Some(50_000.034));
    assert!(near(limit.price.unwrap_or_default(), 50_000.03), "BTC's tick 0.01: {:?}", limit.price);

    let mut on_doge = limits;
    on_doge.symbol_rows.clear_grids();
    let order = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("leg"),
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 0.5,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    let verdict =
        vike_risk::RiskGate::new(on_doge).check(&order, &vike_risk::RiskContext::default());
    assert_eq!(
        verdict.to_string(),
        "non-positive-size",
        "control: DOGE's lot rounds it to nothing"
    );
}

/// **A demo account's leg reads live's row** (decision 0337's item 1: one list serves every network): the demo list
/// `binance@demo` says the venue lists BTCUSDT, and its grid is the datahub's, never the demo list's (tick 0.1, step
/// 0.001): 0.123456 BTC goes as 0.12346 and a limit at 50 000.034 as 50 000.03.
#[test]
fn a_demo_leg_is_rounded_on_the_datahubs_row_like_a_live_one() {
    let lane = lane(
        &DEMO_REG,
        AccountTier::Demo,
        vec![row("DOGEUSDT", doge()), row("BTCUSDT", btc())],
        vec![(
            vike_binance::symbol_properties::BINANCE_DEMO_LIST,
            vec![row("DOGEUSDT", doge()), row("BTCUSDT", grid_of(0.1, 0.001))],
        )],
    );
    let limits = doge_mount_with_btc_leg(lane, AccountTier::Demo, &DEMO);
    let market = sent(&limits, 0.123_456, None);
    assert!(near(market.qty, 0.123_46), "the datahub's step 0.00001: qty {}", market.qty);
    let limit = sent(&limits, 0.123_456, Some(50_000.034));
    assert!(
        near(limit.price.unwrap_or_default(), 50_000.03),
        "the datahub's tick 0.01: {:?}",
        limit.price
    );
}

/// **A leg the datahub holds no row of, on a venue that does not answer, refuses the start in words** naming the leg,
/// why and the refresh, under its id (the list could not be read: not now), before the adapter is asked: it is never
/// rounded on the mounted symbol's grid. Not now may pass on a later try, so the block is the tradehub's backoff's.
#[test]
fn a_leg_with_no_row_and_no_answer_refuses_the_start_in_words() {
    let lane = lane(&SILENT_REG, AccountTier::Live, vec![row("DOGEUSDT", doge())], Vec::new());
    let (account, start) = doge_start();
    let (events, _rx) = vike_execution::event_channel(8);
    let refusal = lane
        .start_adapter(account, AccountTier::Live, &start, events, None)
        .expect_err("a leg with no grid does not start");
    assert_eq!(refusal.block, ArmingBlock::VenueUnreachable, "asked again on the backoff");
    let words = &refusal.refusal_text;
    assert!(words.starts_with("error [gatewayhub.grid_start.venue_not_now]: "), "{words}");
    assert!(
        words.contains("declared leg BTCUSDT") && words.contains("the venue does not answer"),
        "{words}"
    );
    assert!(words.contains("vike-trader data catalog refresh --venue binance"), "{words}");
    assert_eq!(SILENT.starts.load(Ordering::SeqCst), 0, "the adapter is never asked to start");
}

/// **A leg's facts that could not be had now block the start `VenueUnreachable`, and the next try starts** (the
/// tradehub's backoff, no timer of this daemon's): the datahub holds both rows, the venue's list fails once and then
/// answers; the first start refuses in the transient words, the second starts the adapter, and nothing was handed to
/// the datahub either time.
#[test]
fn a_leg_whose_facts_fail_once_starts_on_the_next_try_with_nothing_handed_over() {
    let failed = Arc::new(AtomicBool::new(false));
    let rows = vec![row("DOGEUSDT", doge()), row("BTCUSDT", btc())];
    let list: InstrumentList = Arc::new(move |_: &str| {
        if failed.swap(true, Ordering::SeqCst) {
            Ok(rows.clone())
        } else {
            Err("connection reset".to_string())
        }
    });
    let kept = vec![row("DOGEUSDT", doge()), row("BTCUSDT", btc())];
    let lane = lane_on(&RETRIED_REG, AccountTier::Live, kept, list, Duration::ZERO);
    let (account, start) = doge_start();
    let (events, _rx) = vike_execution::event_channel(8);
    let refusal = lane
        .start_adapter(account, AccountTier::Live, &start, events, None)
        .expect_err("the leg's facts are not had now");
    assert_eq!(refusal.block, ArmingBlock::VenueUnreachable, "asked again on the backoff");
    let words = &refusal.refusal_text;
    assert!(words.starts_with("error [gatewayhub.grid_start.leg_facts_not_now]: "), "{words}");
    assert_eq!(RETRIED.starts.load(Ordering::SeqCst), 0, "the adapter is not asked yet");

    let (events, _rx) = vike_execution::event_channel(8);
    lane.start_adapter(account, AccountTier::Live, &start, events, None)
        .unwrap_or_else(|refusal| panic!("the next try starts: {}", refusal.refusal_text));
    assert_eq!(RETRIED.starts.load(Ordering::SeqCst), 1, "started on the next try");
    let cells = lane.grid_cells_lent().expect("a lane with facts");
    assert!(cells.unrecorded(0).is_empty(), "no list write: both rows were the datahub's");
}

/// **A leg the venue does not list is a final refusal**: the datahub holds its row, the venue's list does not name
/// it, so the start is refused `NoGrid` under the leg's facts' id, and the adapter is never asked.
#[test]
fn a_leg_the_venue_does_not_list_is_a_final_refusal() {
    let lane = lane(
        &UNLISTED_REG,
        AccountTier::Live,
        vec![row("DOGEUSDT", doge()), row("BTCUSDT", btc())],
        vec![("binance", vec![row("DOGEUSDT", doge())])],
    );
    let (account, start) = doge_start();
    let (events, _rx) = vike_execution::event_channel(8);
    let refusal = lane
        .start_adapter(account, AccountTier::Live, &start, events, None)
        .expect_err("a leg the venue does not list");
    assert_eq!(refusal.block, ArmingBlock::NoGrid, "asking again gets the same answer");
    let words = &refusal.refusal_text;
    assert!(words.starts_with("error [gatewayhub.grid_start.leg_facts]: "), "{words}");
    assert_eq!(UNLISTED.starts.load(Ordering::SeqCst), 0, "the adapter is never asked to start");
}
