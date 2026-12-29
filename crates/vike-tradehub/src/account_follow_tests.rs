//! The account watcher's decisions, over a scripted [`AccountFollowWorld`] (no store, no gatewayhub, no core): what
//! it starts, what it leaves alone, what it publishes, and that a refusal is one account's.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use vike_model::AccountTier::{Demo, Live, Paper};
use vike_model::accounts::account_keys::{AccountLabel, AccountNamed};
use vike_tradehub_core::{AdapterPolicy, ArmingNotRunning};

use crate::late_arm::MAX_POLL;
use crate::server::symbol_admission::AccountReadiness;
use crate::testutil::account_three;

use super::start_door::derived_twin_symbol;
use super::start_guards::hyperliquid_feed_refusal;
use super::stop_reasons::stop_reason;
use super::*;

/// What the scripted world was asked and what it answers next.
#[derive(Default)]
struct Script {
    changes: VecDeque<Result<bool, String>>,
    accounts: AccountDirectory,
    outcomes: VecDeque<HotAccountStart>,
    started: Vec<String>,
    published: Vec<Vec<ArmingNotRunningView>>,
    /// Every stop asked for, in order, and the answer the next one gets (default: `Stopped`).
    stopped: Vec<ArmingNotRunningView>,
    stop_outcomes: VecDeque<HotAccountStop>,
    /// The size of every `settle` batch (the one bounded wait for the cancels, then the detaches).
    settled: Vec<usize>,
    /// `publish` / `stop:<key>` in the order they happened: the stop's first rule is the order.
    log: Vec<String>,
    /// The positions the scripted venue says an account holds, by route key.
    positions: Vec<(String, Vec<(String, f64)>)>,
    /// The accounts (route keys) with a live order, resting at the venue or held by the core.
    resting: Vec<String>,
    /// The scripted clock the backoff is read on: a real instant plus what the test has advanced.
    clock: Clock,
    /// What the scripted gatewayhub answers to each "which running accounts hold a changed key" (an empty
    /// queue, or `None`, is "could not say"), and every list the watcher published as the warning.
    key_answers: VecDeque<Option<BTreeSet<String>>>,
    key_published: Vec<Vec<String>>,
    /// The counters every answer carries ([`AccountFollowKeyAnswer::start_inputs`]).
    start_inputs: BTreeMap<String, u64>,
    /// Every hold (`true`) or release (`false`) the watcher sent the core for an engine, in order, and
    /// whether the core is gone (the send is then refused).
    holds: Vec<(String, bool)>,
    core_gone: bool,
    /// Every `(real, closing)` pair the watcher told the control door about the lane twins, in order.
    twin_flags: Vec<(Vec<String>, Vec<String>)>,
    /// Every set of derived lane twins the watcher told the control door, in order.
    derived_twins: Vec<Vec<String>>,
    configured: Option<Result<BTreeMap<String, Vec<String>>, String>>,
    /// The accounts whose lease worker asked to be started again (`late_currency`), not yet taken.
    remounts: Vec<String>,
    /// Why the scripted mount cannot start an account again (`None`: it can).
    remount_refusal: Option<String>,
    /// The scripted wall clock (epoch ms) at the scripted clock's `base`; it moves with `advance`. Epoch 0 (a
    /// Thursday, the FX week open) unless a test says otherwise.
    wall: i64,
    /// Venue -> when its kept instrument list was last written (the operator's refresh); absent: no list.
    lists: BTreeMap<String, std::time::SystemTime>,
    /// The operator's restarts handed to the watcher and not taken yet (decision 0314).
    restart_asks: Vec<AccountRestartAsk>,
    /// Every venue-session restart the watcher asked for (route keys), in order, and what the scripted lease answers.
    session_restarts: Vec<String>,
    session_restart_error: Option<String>,
    /// Whether a session restart would strand a resting order now (the Polymarket rule).
    strands_orders: bool,
}

/// A clock that only moves when the test says so.
struct Clock {
    base: Instant,
    advanced: Duration,
}

impl Default for Clock {
    fn default() -> Self {
        Clock { base: Instant::now(), advanced: Duration::ZERO }
    }
}

#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<Script>>);

impl Scripted {
    /// Let `by` pass on the scripted clock.
    fn advance(&self, by: Duration) {
        self.0.lock().unwrap().clock.advanced += by;
    }
    fn rows(&self, policy: &AdapterPolicy) {
        self.0.lock().unwrap().accounts = policy.accounts.clone();
    }
    fn change(&self) {
        self.0.lock().unwrap().changes.push_back(Ok(true));
    }
    fn next_start(&self, outcome: HotAccountStart) {
        self.0.lock().unwrap().outcomes.push_back(outcome);
    }
    fn started(&self) -> Vec<String> {
        self.0.lock().unwrap().started.clone()
    }
    fn last_published(&self) -> Option<Vec<ArmingNotRunningView>> {
        self.0.lock().unwrap().published.last().cloned()
    }
    fn publications(&self) -> usize {
        self.0.lock().unwrap().published.len()
    }
    fn publication(&self, n: usize) -> Vec<ArmingNotRunningView> {
        self.0.lock().unwrap().published[n].clone()
    }
    fn stops(&self) -> Vec<String> {
        self.0.lock().unwrap().stopped.iter().map(ArmingNotRunningView::route_key).collect()
    }
    fn log(&self) -> Vec<String> {
        self.0.lock().unwrap().log.clone()
    }
    /// The gatewayhub's next answer: these accounts run on a key the database no longer holds.
    fn key_says(&self, route_keys: &[&str]) {
        let set = route_keys.iter().map(|k| (*k).to_string()).collect();
        self.0.lock().unwrap().key_answers.push_back(Some(set));
    }
    /// What a start of `route_key` reads has moved, or is seen for the first time (a key replaced in place).
    fn start_inputs_move(&self, route_key: &str) {
        *self.0.lock().unwrap().start_inputs.entry(route_key.to_string()).or_default() += 1;
    }
    /// The gatewayhub's next answer: none (it could not say).
    fn key_unanswered(&self) {
        self.0.lock().unwrap().key_answers.push_back(None);
    }
    /// Every warning list the watcher published, in order.
    fn key_warnings(&self) -> Vec<Vec<String>> {
        self.0.lock().unwrap().key_published.clone()
    }
    fn holds(&self, route_key: &str, symbol: &str, size: f64) {
        self.0
            .lock()
            .unwrap()
            .positions
            .push((route_key.to_string(), vec![(symbol.to_string(), size)]));
    }
    /// The account has a live order (a resting stop-loss, say).
    fn rests(&self, route_key: &str) {
        self.0.lock().unwrap().resting.push(route_key.to_string());
    }
    /// The account is flat and has no live order: the position closed, the orders were cancelled.
    fn flat(&self, route_key: &str) {
        let mut me = self.0.lock().unwrap();
        me.positions.retain(|(key, _)| key != route_key);
        me.resting.retain(|key| key != route_key);
    }
    /// The rows are these (a directory built the way a root builds it, so a derived twin is MARKED).
    fn directory(&self, dir: AccountDirectory) {
        self.0.lock().unwrap().accounts = dir;
    }
    /// Every hold (`true`) or release (`false`) the watcher sent for an engine, as `(route key, hold)`.
    fn holds_sent(&self) -> Vec<(String, bool)> {
        self.0.lock().unwrap().holds.clone()
    }
    /// What the control door was last told about the lane twins: `(real, closing)` route keys.
    fn last_twin_flags(&self) -> (Vec<String>, Vec<String>) {
        self.0.lock().unwrap().twin_flags.last().cloned().unwrap_or_default()
    }
    fn twin_flag_publications(&self) -> usize {
        self.0.lock().unwrap().twin_flags.len()
    }
    /// The derived lane twins the control door was last told (route keys).
    fn last_derived_twins(&self) -> Vec<String> {
        self.0.lock().unwrap().derived_twins.last().cloned().unwrap_or_default()
    }
    fn derived_twin_publications(&self) -> usize {
        self.0.lock().unwrap().derived_twins.len()
    }
    /// The lease worker of `route_key` asks for its account to be started again.
    fn asks_remount(&self, route_key: &str) {
        self.0.lock().unwrap().remounts.push(route_key.to_string());
    }
    /// The requests the watcher has not taken.
    fn pending_remounts(&self) -> Vec<String> {
        self.0.lock().unwrap().remounts.clone()
    }
    /// The scripted mount cannot start an account again, for this reason.
    fn refuses_remount(&self, why: &str) {
        self.0.lock().unwrap().remount_refusal = Some(why.to_string());
    }
    /// An operator asks for `route_key` to be restarted (its engine too with `engine`): the answer comes on the channel.
    fn asks_restart(
        &self,
        route_key: &str,
        engine: bool,
    ) -> std::sync::mpsc::Receiver<AccountRestartOutcome> {
        let (answer, receiver) = std::sync::mpsc::channel();
        let key = vike_execution::testing::account_key(route_key);
        self.0.lock().unwrap().restart_asks.push(AccountRestartAsk { key, engine, answer });
        receiver
    }
    /// Every venue-session restart the watcher asked for, in order.
    fn session_restarts(&self) -> Vec<String> {
        self.0.lock().unwrap().session_restarts.clone()
    }
}

/// The one answer `asked` carries, which the watcher must have sent by now.
fn answered(asked: &std::sync::mpsc::Receiver<AccountRestartOutcome>) -> AccountRestartOutcome {
    asked.try_recv().expect("the watcher answered the restart in the tick that took it")
}

/// `policy` plus one DEACTIVATED row of `venue`/`label` at `tier`: a row nobody uses any more, which
/// is what a stop is decided on.
fn with_inactive_row(
    policy: AdapterPolicy,
    venue: &str,
    label: &AccountLabel,
    tier: vike_model::AccountTier,
) -> AdapterPolicy {
    policy.with_account_row(vike_secrets::AccountRow {
        id: 100,
        venue: venue.to_string(),
        tier,
        label: label.text().map(str::to_string),
        venue_account_id: None,
        parent_id: None,
        active: false,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    })
}

impl AccountFollowWorld for Scripted {
    fn rows_changed(&mut self) -> Result<bool, String> {
        self.0.lock().unwrap().changes.pop_front().unwrap_or(Ok(false))
    }
    fn accounts(&mut self) -> AccountDirectory {
        self.0.lock().unwrap().accounts.clone()
    }
    fn start(
        &mut self,
        _: &AccountDirectory,
        venue: &str,
        label: &AccountLabel,
    ) -> HotAccountStart {
        let mut me = self.0.lock().unwrap();
        me.started.push(
            crate::server::symbol_admission::account_of(venue, *label)
                .expect("a roster venue")
                .word(),
        );
        me.outcomes.pop_front().expect("a scripted outcome for every start")
    }
    fn publish_not_running(&mut self, list: &[ArmingNotRunningView]) {
        let mut me = self.0.lock().unwrap();
        me.log.push("publish".to_string());
        me.published.push(list.to_vec());
    }
    fn stopping(
        &mut self,
        venue: &str,
        label: &AccountLabel,
        route_key: vike_model::accounts::account_keys::AccountRef,
        tier: Option<vike_model::AccountTier>,
        stop: AccountStop<'_>,
    ) -> ArmingNotRunningView {
        let me = self.0.lock().unwrap();
        let open = me
            .positions
            .iter()
            .find(|(key, _)| *key == route_key.word())
            .map(|(_, held)| held.clone())
            .unwrap_or_default();
        let (reason, block) = stop.entry_words(&open);
        let entry = ArmingNotRunningView {
            account: AccountNamed::of(venue, *label),
            tier,
            refusal_id: reason.error(),
            reason: reason.to_string(),
            block,
        };
        assert_eq!(
            entry.route_key(),
            route_key.word(),
            "the watcher stops the key its account renders"
        );
        entry
    }
    fn stop(&mut self, entry: &ArmingNotRunningView) -> HotAccountStop {
        let mut me = self.0.lock().unwrap();
        me.log.push(format!("stop:{}", entry.route_key()));
        me.stopped.push(entry.clone());
        me.stop_outcomes.pop_front().unwrap_or(HotAccountStop::Stopped)
    }
    fn settle(&mut self, stopped: &[ArmingNotRunningView]) {
        let mut me = self.0.lock().unwrap();
        me.log.push(format!(
            "settle:{}",
            stopped.iter().map(ArmingNotRunningView::route_key).collect::<Vec<_>>().join(",")
        ));
        me.settled.push(stopped.len());
    }
    fn now(&mut self) -> Instant {
        let me = self.0.lock().unwrap();
        me.clock.base + me.clock.advanced
    }
    fn wall_ms(&mut self) -> i64 {
        let me = self.0.lock().unwrap();
        me.wall + i64::try_from(me.clock.advanced.as_millis()).expect("a test's span")
    }
    fn kept_list_written(&mut self, venue: &str) -> Option<std::time::SystemTime> {
        self.0.lock().unwrap().lists.get(venue).copied()
    }
    fn has_exposure(&mut self, route_key: vike_model::accounts::account_keys::AccountRef) -> bool {
        let me = self.0.lock().unwrap();
        let route_key = route_key.word();
        me.resting.contains(&route_key)
            || me
                .positions
                .iter()
                .any(|(key, held)| *key == route_key && held.iter().any(|(_, size)| *size != 0.0))
    }
    fn key_changed(&mut self, _: &AccountDirectory) -> Option<AccountFollowKeyAnswer> {
        let mut me = self.0.lock().unwrap();
        let changed = me.key_answers.pop_front().flatten()?;
        // The scripted gatewayhub names accounts by their key's word, as the backend's answer does.
        Some(AccountFollowKeyAnswer {
            changed: changed
                .iter()
                .map(|word| vike_execution::testing::account_key(word))
                .collect(),
            start_inputs: me
                .start_inputs
                .iter()
                .map(|(word, n)| (vike_execution::testing::account_key(word), *n))
                .collect(),
        })
    }
    fn publish_key_changed(&mut self, list: &[vike_model::accounts::account_keys::AccountRef]) {
        self.0
            .lock()
            .unwrap()
            .key_published
            .push(list.iter().map(vike_model::accounts::account_keys::AccountRef::word).collect());
    }
    fn hold_account(
        &mut self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        hold: bool,
    ) -> bool {
        let mut me = self.0.lock().unwrap();
        if me.core_gone {
            return false;
        }
        me.holds.push((route_key.to_string(), hold));
        true
    }
    fn publish_lane_twin_flags(
        &mut self,
        real: &[vike_model::accounts::account_keys::AccountRef],
        closing: &[vike_model::accounts::account_keys::AccountRef],
    ) {
        let words = |keys: &[vike_model::accounts::account_keys::AccountRef]| {
            keys.iter().map(vike_model::accounts::account_keys::AccountRef::word).collect()
        };
        self.0.lock().unwrap().twin_flags.push((words(real), words(closing)));
    }
    fn publish_derived_lane_twins(
        &mut self,
        derived: &[vike_model::accounts::account_keys::AccountRef],
    ) {
        self.0.lock().unwrap().derived_twins.push(
            derived.iter().map(vike_model::accounts::account_keys::AccountRef::word).collect(),
        );
    }
    fn publish_configured_accounts(
        &mut self,
        configured: Result<
            std::collections::HashMap<
                vike_model::Venue,
                Vec<vike_model::accounts::account_keys::AccountRef>,
            >,
            String,
        >,
    ) {
        // Kept as the keys' words, which the tests compare.
        let configured = configured.map(|by_venue| {
            by_venue
                .into_iter()
                .map(|(venue, keys)| {
                    (
                        venue.word().to_string(),
                        keys.iter()
                            .map(vike_model::accounts::account_keys::AccountRef::word)
                            .collect(),
                    )
                })
                .collect()
        });
        self.0.lock().unwrap().configured = Some(configured);
    }
    fn take_remount(&mut self, route_key: vike_model::accounts::account_keys::AccountRef) -> bool {
        let mut me = self.0.lock().unwrap();
        let before = me.remounts.len();
        me.remounts.retain(|key| *key != route_key.word());
        me.remounts.len() != before
    }
    fn remount_refusal(
        &mut self,
        _: &AccountDirectory,
        _: &str,
        _: &AccountLabel,
    ) -> Option<String> {
        self.0.lock().unwrap().remount_refusal.clone()
    }
    fn take_restarts(&mut self) -> Vec<AccountRestartAsk> {
        std::mem::take(&mut self.0.lock().unwrap().restart_asks)
    }
    fn restart_session(
        &mut self,
        route_key: vike_model::accounts::account_keys::AccountRef,
    ) -> Result<(), RefusalTradehubAccountRestart> {
        let mut me = self.0.lock().unwrap();
        me.log.push(format!("session:{route_key}"));
        me.session_restarts.push(route_key.word());
        match me.session_restart_error.clone() {
            None => Ok(()),
            Some(why) => Err(RefusalTradehubAccountRestart::SessionNotRestarted { route_key, why }),
        }
    }
    fn session_restart_strands_orders(
        &mut self,
        _: vike_model::accounts::account_keys::AccountRef,
    ) -> bool {
        self.0.lock().unwrap().strands_orders
    }
}

fn alt() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}

/// A node that runs binance's default demo account and has been told binance has a second, `ALT`.
fn node_with_a_second_demo_account() -> (Scripted, AccountFollowWatcher<Scripted>) {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    let watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        Vec::new(),
    );
    (world, watcher)
}

fn started(route_key: &str, tier: vike_model::AccountTier) -> HotAccountStart {
    HotAccountStart::Started { route_key: vike_execution::testing::account_key(route_key), tier }
}

fn not_running(block: ArmingBlock) -> HotAccountStart {
    HotAccountStart::NotRunning(ArmingNotRunning {
        venue: "binance".to_string(),
        account: alt(),
        tier: Some(Demo),
        block,
    })
}

/// Epoch ms of a UTC instant (`YYYY-MM-DDTHH:MM:SSZ`).
fn utc(stamp: &str) -> i64 {
    vike_model::time::parse_utc_timestamp_ms(stamp).expect("an instant")
}

/// The scripted world at a fixed wall clock, with fxcm's default account active at `demo`.
fn fxcm_world_at(wall: &str) -> Scripted {
    let world = Scripted::default();
    world.0.lock().unwrap().wall = utc(wall);
    world.rows(&AdapterPolicy::default().with_account("fxcm", &AccountLabel::Default, Demo));
    world
}

/// The gatewayhub's refusal of an fxcm start while the FX market is closed.
fn fx_closed() -> HotAccountStart {
    HotAccountStart::NotRunning(ArmingNotRunning {
        venue: "fxcm".to_string(),
        account: AccountLabel::Default,
        tier: Some(Demo),
        block: ArmingBlock::FxMarketClosed,
    })
}

/// How long from `from` to `to` (both UTC stamps) on the scripted clock.
fn span(from: &str, to: &str) -> Duration {
    Duration::from_millis(u64::try_from(utc(to) - utc(from)).expect("forward"))
}

/// A node that runs binance's default account and its `ALT` account, both at `Demo`.
fn node_running_two_accounts() -> (Scripted, AccountFollowWatcher<Scripted>) {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    let watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#ALT"),
        ],
        Vec::new(),
    );
    (world, watcher)
}

/// The rows after the operator deactivated `ALT`: the default account's row stays active.
fn alt_deactivated() -> AdapterPolicy {
    with_inactive_row(
        AdapterPolicy::default().with_account("binance", &AccountLabel::Default, Demo),
        "binance",
        &alt(),
        Demo,
    )
}

fn perp() -> AccountLabel {
    AccountLabel::parse("PERP").expect("a legal label")
}

/// A node that runs binance's default account and its derived lane twin, both at `Demo`.
fn node_running_a_lane_twin() -> (Scripted, AccountFollowWatcher<Scripted>) {
    let world = Scripted::default();
    world.directory(account_three(Some(5.0)));
    let watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#PERP"),
        ],
        Vec::new(),
    );
    (world, watcher)
}

/// The rows of a node whose binance default account (id 3) is at `tier`, `active` or not, stating `leverage`:
/// a `live` one derives a MAINNET twin.
fn parent_at(
    tier: vike_model::AccountTier,
    active: bool,
    leverage: Option<f64>,
) -> AccountDirectory {
    parent_rows(vec![default_row(3, tier, active, leverage)])
}

/// binance's DEFAULT (unlabelled) account row `id` at `tier`.
fn default_row(
    id: i64,
    tier: vike_model::AccountTier,
    active: bool,
    leverage: Option<f64>,
) -> vike_secrets::AccountRow {
    vike_secrets::AccountRow {
        id,
        venue: "binance".to_string(),
        tier,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active,
        last_verified_at: None,
        max_exposure: None,
        leverage: leverage.and_then(vike_secrets::AccountLeverage::new),
        symbol: Some("BTCUSDT".to_string()),
        margin_mode: None,
        facts: [("lane_twin_symbol".to_string(), "BTCUSDT.P".to_string())].into(),
    }
}

fn parent_rows(rows: Vec<vike_secrets::AccountRow>) -> AccountDirectory {
    AccountDirectory::read(
        Ok::<_, String>(vike_secrets::AccountRows::Known(rows)),
        Ok::<_, String>(None),
        Ok::<_, String>(vike_secrets::account_credentials::CredentialRegistry::new()),
    )
}

/// A node that runs binance's default account and its derived lane twin, both at `Live`.
fn node_running_a_live_lane_twin() -> (Scripted, AccountFollowWatcher<Scripted>) {
    let world = Scripted::default();
    world.directory(parent_at(Live, true, Some(5.0)));
    let watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#PERP"),
        ],
        Vec::new(),
    );
    (world, watcher)
}

#[path = "account_follow_tests/starts.rs"]
#[cfg(test)]
mod starts;

#[path = "account_follow_tests/key_changes.rs"]
#[cfg(test)]
mod key_changes;

#[path = "account_follow_tests/stops.rs"]
#[cfg(test)]
mod stops;

#[path = "account_follow_tests/retries.rs"]
#[cfg(test)]
mod retries;

#[path = "account_follow_tests/lane_twins.rs"]
#[cfg(test)]
mod lane_twins;

#[path = "account_follow_tests/live_lane_twins.rs"]
#[cfg(test)]
mod live_lane_twins;

#[path = "account_follow_tests/twin_door.rs"]
#[cfg(test)]
mod twin_door;

#[path = "account_follow_tests/late_currency.rs"]
#[cfg(test)]
mod late_currency;

#[path = "account_follow_tests/first_balance.rs"]
#[cfg(test)]
mod first_balance;

/// **A RUNNING account whose row is RENAMED is the SAME account** (the `track/label-rename-guard` finding: the rename
/// hot-started a second engine under the new label on the same row's keys while the old one kept running).
#[path = "account_follow_tests/renamed_while_running.rs"]
#[cfg(test)]
mod renamed_while_running;

#[path = "account_follow_tests/operator_restart.rs"]
#[cfg(test)]
mod operator_restart;

/// **An operator's restart through the REAL node** (decision 0314): the watcher's restarts land on the real
/// [`HotAccounts`] of an assembled core (the venue's adapter starts scripted, the core real), so what is asserted is what
/// the core runs: a NOT RUNNING account asked again joins it while the other account keeps running untouched; a running
/// account's session restart leaves both engines as they were; an engine restart is refused while the account holds
/// something and replaces the engine when it is flat. The gatewayhub's half of the session restart (one session, nothing
/// cancelled, nothing sent twice) is `crates/vike-gatewayhub/tests/trade/credentials_changed.rs`'s.
#[path = "account_follow_tests/operator_restart_through_the_real_node.rs"]
#[cfg(test)]
mod operator_restart_through_the_real_node;
