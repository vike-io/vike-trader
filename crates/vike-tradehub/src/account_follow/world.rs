//! The `AccountFollowWorld` seam: what the watcher touches, and what the gatewayhub says about the keys.

use super::*;

/// What one dial of the gatewayhub said about the keys. Route keys and counters: this process reads no value.
#[derive(Debug, Default)]
pub(crate) struct AccountFollowKeyAnswer {
    /// The accounts that run on a key set the database no longer holds.
    pub(crate) changed: BTreeSet<AccountRef>,
    /// Route key -> how far what a start of that account reads has moved (`ArmingTable::start_inputs`).
    pub(crate) start_inputs: BTreeMap<AccountRef, u64>,
}

/// What the watcher touches. The production one is [`AccountFollowWorldLive`].
pub(crate) trait AccountFollowWorld {
    /// Whether another connection committed to the settings database since the last call. `Err` is a
    /// store that exists and cannot be read (said at `error`; what runs does not change).
    fn rows_changed(&mut self) -> Result<bool, String>;
    /// The account rows now.
    fn accounts(&mut self) -> AccountDirectory;
    /// Tell the door what the rows configure ([`configured_accounts`]), or why they could not be read.
    fn publish_configured_accounts(
        &mut self,
        _: Result<HashMap<vike_model::Venue, Vec<AccountRef>>, String>,
    ) {
    }
    /// Try to start ONE account. Blocking.
    fn start(
        &mut self,
        accounts: &AccountDirectory,
        venue: &str,
        label: &AccountLabel,
    ) -> HotAccountStart;
    /// The accounts that do not run, as they stand: the wire's list.
    fn publish_not_running(&mut self, list: &[ArmingNotRunningView]);
    /// The entry `route_key` is listed with once stopped for `stop` ([`AccountStop::entry_words`]) and the positions it
    /// holds (said at `error` when there are any). Reads only; stops nothing.
    fn stopping(
        &mut self,
        venue: &str,
        label: &AccountLabel,
        route_key: AccountRef,
        tier: Option<AccountTier>,
        stop: AccountStop<'_>,
    ) -> ArmingNotRunningView;
    /// Stop ONE account, phase one: its reconcile leg is retired and the core cancels its orders and refuses
    /// new ones. Non-blocking; the session is closed by [`Self::settle`].
    fn stop(&mut self, entry: &ArmingNotRunningView) -> HotAccountStop;
    /// Phase two for every account `stop` answered `Stopped` in one pass: wait ONCE, bounded, for the venue
    /// to answer their cancels, then close all their sessions.
    fn settle(&mut self, stopped: &[ArmingNotRunningView]);
    /// The clock the retry backoff is read on.
    fn now(&mut self) -> Instant;
    /// **The wall clock, epoch ms**: when the FX week opens for an account its close refused ([`fx_retry_due`]), and
    /// the reason that names that open. DEFAULT the process's.
    fn wall_ms(&mut self) -> i64 {
        vike_model::now_ms()
    }
    /// **When `venue`'s kept instrument list was last written** (the file `<project>/instruments/<venue>.msgpack`, or
    /// its JSON words with none, or the differences the datahub wrote beside it, the newer: `vike_catalog::kept_file_stamp`'s
    /// `written`), `None` when there is none or no project: what tells the watcher the list moved
    /// ([`AccountFollowWatcher::ask_again_when_a_list_moved`]). DEFAULT the booted project's file.
    fn kept_list_written(&mut self, venue: &str) -> Option<std::time::SystemTime> {
        let dir = vike_paths::state_path::instruments_dir_beside(
            crate::tradehub_cli::settings::booted_settings_dir(),
        )?;
        vike_catalog::kept_file_stamp(&dir, venue)?.written()
    }
    /// **Whether the engine of `route_key` still HOLDS something at the venue**: an open position, or an
    /// order that is live (resting at the venue, or held by the core as an exit or a conditional), as the
    /// published snapshot says. A read, never the fold. ⚠ `true` when nothing can be read (no observe
    /// address, so no snapshot): an answer nobody can give is not "flat", and a stop that would cancel a
    /// protective order and leave a position unwatched must not rest on it. A lane twin whose row is gone is
    /// then KEPT UP (said at ERROR) until a restart, or until a snapshot can say it is flat.
    fn has_exposure(&mut self, route_key: AccountRef) -> bool;
    /// **The watcher's word on the lane twins, for the control door** ([`AccountFollowWatcher::publish_twin_flags`]):
    /// `real` are the route keys of the operator's own accounts that spell a twin's label (no twin is derived
    /// for them), `closing` the twins kept up only to be closed. Called when either changed. DEFAULT nothing.
    fn publish_lane_twin_flags(&mut self, real: &[AccountRef], closing: &[AccountRef]) {
        let _ = (real, closing);
    }
    /// **The route keys of the lane twins the rows DERIVED and that RUN**, for the control door
    /// ([`AccountFollowWatcher::publish_derived_twins`]): the positive evidence a `live` engine needs before the door treats it
    /// as the twin (`AccountReadiness::derived_lane_twin`). Called when the set changed. DEFAULT nothing.
    fn publish_derived_lane_twins(&mut self, derived: &[AccountRef]) {
        let _ = derived;
    }
    /// **What the process that holds the venue keys (the gatewayhub; this tradehub reads no key value) says
    /// about them now.** `None` = it could not say (no gatewayhub to ask, no answer): what was said before
    /// stands. DEFAULT `None`.
    fn key_changed(&mut self, accounts: &AccountDirectory) -> Option<AccountFollowKeyAnswer> {
        let _ = accounts;
        None
    }
    /// The route keys of the RUNNING accounts to warn about, as they stand: the wire's list. DEFAULT nothing.
    fn publish_key_changed(&mut self, list: &[AccountRef]) {
        let _ = list;
    }
    /// **HOLD ONE account's engine closing-only, or release it** (`Command::HoldAccount`): a lane twin kept up
    /// only to be closed is held, so a strategy MOUNTED on it cannot open exposure (the control door's
    /// closing-only rule judges the operator's orders, not a mount's). The hold lives IN THE CORE as a floor a
    /// node-wide `trade halt` / `trade resume` cannot loosen, and only raises: the core remembers what the
    /// engine held before and a release lifts exactly that, so the watcher never has to know. A release of an
    /// engine that has no hold (it was restarted meanwhile: a NEW engine) does nothing. `false` = the core is
    /// gone. DEFAULT delivered (a world with no core).
    fn hold_account(&mut self, route_key: AccountRef, hold: bool) -> bool {
        let _ = (route_key, hold);
        true
    }
    /// **Whether the lease worker of `route_key` asked for its account to be started again** (the venue stated
    /// the currency after the engine was started without it, `venue_backend::gateway::late_currency`), taking the
    /// request. DEFAULT no.
    fn take_remount(&mut self, route_key: AccountRef) -> bool {
        let _ = route_key;
        false
    }
    /// **Why an account that runs must NOT be stopped to be started again**, or `None`: the start that follows
    /// the stop would be refused with a restart (a price feed not wired at the boot, a mount that cannot
    /// follow the rows), so the engine would not come back. DEFAULT none.
    fn remount_refusal(
        &mut self,
        accounts: &AccountDirectory,
        venue: &str,
        label: &AccountLabel,
    ) -> Option<String> {
        let _ = (accounts, venue, label);
        None
    }
    /// **The operator's restarts handed over since the last call** ([`ask_restart`]), taken. DEFAULT none.
    fn take_restarts(&mut self) -> Vec<AccountRestartAsk> {
        Vec::new()
    }
    /// **Restart the venue SESSION of the running account `route_key`** (decision 0314): asked over its own lease
    /// (`TradeUp::Reconnect`), so the gatewayhub tears its adapter down with nothing cancelled, ends the lease and
    /// begins a new epoch, and the lease's re-teaching starts it again and reconciles at once. Returns once the
    /// gatewayhub has begun it. DEFAULT refused: a world with no lease registry has no session to restart.
    fn restart_session(
        &mut self,
        route_key: AccountRef,
    ) -> Result<(), RefusalTradehubAccountRestart> {
        Err(RefusalTradehubAccountRestart::NoLease { route_key })
    }
    /// **Whether a session restart of `route_key` would strand a resting order**: an account of a venue whose
    /// re-teaching rebuilds nothing of the order map ([`SESSION_RESTART_STRANDS_ORDERS`]) that holds a live order (or
    /// shows no snapshot to say it holds none). DEFAULT no.
    fn session_restart_strands_orders(&mut self, route_key: AccountRef) -> bool {
        let _ = route_key;
        false
    }
}
