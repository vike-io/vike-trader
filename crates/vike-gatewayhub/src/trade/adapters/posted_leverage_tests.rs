//! The lane's half of an account's leverage on a venue that POSTS one (decision 0182), over scripted
//! READERS and a fake clock: no venue network, and no write method exists on the reader to script.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`only_a_start_that_asks_and_whose_row_agrees_reaches_a_venue`] | a venue read for a start that asked nothing, a `live` row, a withheld start, a cleared row or a figure above the row |
//! | [`the_bridges_mode_switch_runs_before_the_probe_reads_the_mode`] | a hedge or isolated account refused its figure at the start that then fixed the mode, or an unasked account touched |
//! | [`the_profile_carries_the_figure_and_keeps_everything_else`] | the figure replacing more than the leverage the bridge's one write reads |
//! | [`the_venue_is_seen_holding_the_figure_or_the_answer_is_an_error`] | a figure applied that the venue never held |
//! | [`a_closed_row_makes_no_reader_call_at_all`] | the demo-only fence leaking a read to a bybit or okx live row, aster or deribit |
//! | [`a_live_twin_whose_figure_cannot_be_handed_over_is_refused_before_the_bridge_exists`] | a mainnet lane twin started "as it always was" after a refused probe or with no ask, whose bridge then writes the default to the real account |
//! | [`only_a_mainnet_lane_twin_is_held_to_the_strict_rule`] | the strict rule leaking to a demo twin, a labelled live account, the default spot engine or a withheld start |
//! | [`the_lanes_strict_predicate_names_a_derived_live_binance_twin_and_nothing_else`] | the strict rule matching a real `PERP` account, bybit or okx at live, or a row that states nothing |
//! | [`a_live_binance_row_with_no_figure_asks_nothing_and_builds_no_reader`] | the opening of `live` reaching a venue for an account that never stated a figure |
//! | [`a_leverage_changed_on_the_venue_under_a_running_engine_is_seen_at_the_next_ask`] | a stale confirmation replayed to a restarted tradehub |
//! | [`the_bridge_is_handed_the_figure_only_when_the_probe_says_yes`] | an account that was refused still written, or one that asked nothing disturbed |
//! | [`a_figure_an_earlier_run_left_on_the_venue_confirms_nothing_the_start_did_not_write`] | a venue that merely holds the figure from an earlier run read back as confirmed while the start wrote something else |
//! | [`default_accounts_of_three_venues_keep_their_own_figures_across_a_tradehub_only_restart`] | one record for every venue's default account: the last start's figure answers all three re-asks, a start of a venue that posts nothing wipes them |
//! | [`a_venue_that_posts_nothing_starting_does_not_wipe_another_venues_record`] | the same wipe, minimal: a default account of a non-posting venue erasing bybit's hand-over |
//! | [`two_default_accounts_starting_at_once_do_not_overwrite_each_other`] | two venues' starts racing between forgetting and recording, the later record replacing the earlier one's |
//! | [`a_symbol_admitted_on_demand_is_written_once_and_seen_holding_the_figure`] | a symbol admitted later keeping the venue's old leverage, a repeated admission writing again, a figure applied that the venue was never read holding |
//! | [`a_leverage_changed_on_the_venue_is_converged_and_a_position_is_never_moved`] | a venue-side change under the account's figure left in place, or a leverage moved under an open position |
//! | [`every_refusal_is_a_reason_and_a_venue_left_as_it_was`] | a hedge, isolated, above-maximum, unreadable, non-perpetual or unwritable symbol half applied, a write that never landed assumed to have, a bridge with no verb read as success |
//! | [`a_write_whose_answer_was_lost_is_read_back_and_not_called_refused`] | a POST that timed out but landed reported as refused (and healed only by a later commit), or a lost one worded as a refusal |
//! | [`nothing_is_asked_of_a_venue_unless_the_whole_gate_opens`] | a venue call for a start that asked nothing, a closed tier, a withheld start, a cleared row, the mounted symbol, a spot symbol or a venue with another mechanism |
//! | [`two_accounts_and_two_venues_admitting_at_once_each_get_their_own_figure`] | one account's figure, symbol or write landing on another account or venue |

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use vike_execution::testing::account_key;

use vike_bridge_core::leverage_read::{HeldLeverage, LeverageWriteError};
use vike_bridge_core::venue_adapter::{
    AdapterInputs, AdapterOutcome, AdapterRequest, ArmingResolution, VenueAdapter,
    VenueAdapterDeclaration, VenueAdapterExecutionOutcome, VenueAdapterExecutionRunning,
};
use vike_bridge_core::venue_adapter_fixture::PLANTED_DECLARATION;
use vike_gatewayhub_client::proto::AdapterRisk;
use vike_model::Withhold;
use vike_model::accounts::account_keys::AccountLabel;

use super::*;
use crate::trade::adapters::bridge_trade::TradeLaneBridge;
use crate::trade::adapters::registry::VenueAdapterRow;
use crate::trade::adapters::testutil::snapshot_of;
use crate::trade::lane::TradeLane;
use vike_tradehub_core::test_support::doubles::NoopClient;

// ---- the doubles -----------------------------------------------------------------------------------

/// What a scripted venue answers, and what was asked of it.
#[derive(Clone)]
struct Script {
    account: Result<(), String>,
    max: Option<f64>,
    /// `held` reads in order; the last one repeats.
    reads: Arc<Mutex<VecDeque<HeldLeverage>>>,
    built: Arc<AtomicUsize>,
    probed_reads: Arc<AtomicUsize>,
    /// How many of the next `check_account` calls fail with a transient error (a timeout).
    flaky_checks: Arc<AtomicUsize>,
}

impl Script {
    fn holding(held: f64) -> Self {
        Script {
            account: Ok(()),
            max: Some(100.0),
            reads: Arc::new(Mutex::new(VecDeque::from([HeldLeverage {
                held,
                position_open: false,
            }]))),
            built: Arc::new(AtomicUsize::new(0)),
            probed_reads: Arc::new(AtomicUsize::new(0)),
            flaky_checks: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// The next `n` account-mode reads time out.
    fn timing_out_first(self, n: usize) -> Self {
        self.flaky_checks.store(n, Ordering::SeqCst);
        self
    }

    fn then_holding(self, held: f64) -> Self {
        self.reads.lock().expect("script").push_back(HeldLeverage { held, position_open: false });
        self
    }

    fn now_holding(&self, held: f64) {
        *self.reads.lock().expect("script") =
            VecDeque::from([HeldLeverage { held, position_open: false }]);
    }
}

struct ScriptedReader(Script);

impl LeverageReader for ScriptedReader {
    fn check_account(&self) -> Result<(), String> {
        if self.0.flaky_checks.load(Ordering::SeqCst) > 0 {
            self.0.flaky_checks.fetch_sub(1, Ordering::SeqCst);
            return Err("account/info could not be read: timed out".to_string());
        }
        self.0.account.clone()
    }
    fn venue_max(&self) -> Result<Option<f64>, String> {
        Ok(self.0.max)
    }
    fn held(&self) -> Result<HeldLeverage, String> {
        self.0.probed_reads.fetch_add(1, Ordering::SeqCst);
        let mut reads = self.0.reads.lock().expect("script");
        Ok(if reads.len() > 1 { reads.pop_front().expect("one") } else { reads[0] })
    }
}

/// The lane's reads over `script` and a fake clock that records every wait.
fn reads_over(script: &Script) -> (PostedReads, Arc<Mutex<Vec<Duration>>>) {
    let script = script.clone();
    let factory: ReaderFactory = Arc::new(
        move |_venue: &str,
              _urls: &vike_venues::venue_urls::VenueUrls,
              _credentials: &AccountCredentials<'_>,
              _tier: AccountTier,
              _symbol: &str|
              -> Result<Box<dyn LeverageReader>, String> {
            script.built.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(ScriptedReader(script.clone())))
        },
    );
    let waits = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&waits);
    let pause = Arc::new(move |d: Duration| recorded.lock().expect("waits").push(d));
    (PostedReads::scripted(factory, pause), waits)
}

/// A bridge that records the leverage its profile carried and comes up live.
struct Capture {
    venue: vike_model::Venue,
    seen: Mutex<Vec<Option<f64>>>,
}

impl VenueAdapter for Capture {
    fn venue(&self) -> vike_model::Venue {
        self.venue
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { addresses_accounts: true, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None }
    }
    fn start(&self, req: AdapterRequest<'_>) -> AdapterOutcome {
        self.seen.lock().expect("seen").push(req.risk_profile.and_then(|p| p.leverage_max));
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
}

static CAPTURE: Capture = Capture { venue: vike_model::Venue::Bybit, seen: Mutex::new(Vec::new()) };
static CAPTURE_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&CAPTURE)];
/// A second bridge for the test that starts accounts beside `the_bridge_is_handed_…` (the tests of one
/// binary run on threads, and a shared record would interleave).
static CAPTURE_B: Capture =
    Capture { venue: vike_model::Venue::Bybit, seen: Mutex::new(Vec::new()) };
static CAPTURE_B_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&CAPTURE_B)];
/// One lane, four venues: the three that post a leverage and one that posts nothing (`oanda`), for the
/// tests of the hand-over record, which is shared by every venue of the lane.
static MULTI_BYBIT: Capture =
    Capture { venue: vike_model::Venue::Bybit, seen: Mutex::new(Vec::new()) };
static MULTI_OKX: Capture = Capture { venue: vike_model::Venue::Okx, seen: Mutex::new(Vec::new()) };
static MULTI_BINANCE: Capture =
    Capture { venue: vike_model::Venue::Binance, seen: Mutex::new(Vec::new()) };
static MULTI_OANDA: Capture =
    Capture { venue: vike_model::Venue::Oanda, seen: Mutex::new(Vec::new()) };
static MULTI_REG: [VenueAdapterRow; 4] = [
    VenueAdapterRow::Adapter(&MULTI_BYBIT),
    VenueAdapterRow::Adapter(&MULTI_OKX),
    VenueAdapterRow::Adapter(&MULTI_BINANCE),
    VenueAdapterRow::Adapter(&MULTI_OANDA),
];

// ---- fixtures --------------------------------------------------------------------------------------

fn alt() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}

/// An ACTIVE row of `venue` at `tier` stating `leverage`.
fn row(
    id: i64,
    venue: &str,
    tier: AccountTier,
    label: &AccountLabel,
    leverage: Option<f64>,
) -> vike_secrets::AccountRow {
    vike_secrets::AccountRow {
        id,
        venue: venue.to_string(),
        tier,
        label: label.text().map(str::to_string),
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: leverage.and_then(vike_secrets::AccountLeverage::new),
        symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    }
}

fn accounts_of(rows: &[vike_secrets::AccountRow]) -> AccountDirectory {
    let mut policy = vike_tradehub_core::AdapterPolicy::default();
    for r in rows {
        policy = policy.with_account_row(r.clone());
    }
    policy.accounts.clone()
}

fn start(venue_ask: Option<f64>, risk: Option<f64>) -> AdapterStart {
    AdapterStart {
        rid: 1,
        symbol: "BTCUSDT.P".to_string(),
        declared_legs: Vec::new(),
        reconcile_enabled: false,
        takes_trigger: false,
        risk: risk.map(|max_leverage| AdapterRisk { max_leverage: Some(max_leverage) }),
        market_slippage: None,
        halt_admit: vike_model::HaltAdmit::Admit,
        withhold: None,
        account_leverage: venue_ask,
        read_account_currency: false,
        route_key: vike_execution::testing::account_key("bybit"),
    }
}

fn lane_over(
    registry: &'static [VenueAdapterRow],
    rows: &[vike_secrets::AccountRow],
    reads: PostedReads,
) -> TradeLaneBridge {
    // The bybit perpetuals these tests admit are USER names (`ETHUSDT.P`, decision 0290), read off this held list.
    crate::testkit::fixtures::hold_bybit_kept_rows();
    let mut policy = vike_tradehub_core::AdapterPolicy::default();
    for r in rows {
        policy = policy.with_account_row(r.clone());
    }
    TradeLaneBridge::with_snapshot(registry, HashMap::new(), snapshot_of(&policy))
        .with_posted_reads(reads)
}

fn lane(rows: &[vike_secrets::AccountRow], reads: PostedReads) -> TradeLaneBridge {
    lane_over(&CAPTURE_REG, rows, reads)
}

/// [`lane`] after a start that handed the bridge `figure` (bybit's default account's hand-over, recorded
/// directly so the scripted venue's reads are left for the read-back under test).
fn lane_handed(
    rows: &[vike_secrets::AccountRow],
    reads: PostedReads,
    figure: f64,
) -> TradeLaneBridge {
    let lane = lane(rows, reads);
    lane.handed_over_for_test(account_key("bybit"), Ok(figure));
    lane
}

#[cfg(test)]
#[path = "posted_leverage_tests/default_accounts.rs"]
mod default_accounts;
#[cfg(test)]
#[path = "posted_leverage_tests/gate.rs"]
mod gate;
#[cfg(test)]
#[path = "posted_leverage_tests/mainnet_twin.rs"]
mod mainnet_twin;
#[cfg(test)]
#[path = "posted_leverage_tests/mode_switch.rs"]
mod mode_switch;
#[cfg(test)]
#[path = "posted_leverage_tests/on_demand.rs"]
mod on_demand;
