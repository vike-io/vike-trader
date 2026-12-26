//! A session's construction, the row it follows and the checks an order meets before its venue.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{AccountTier, ArmingBlock};
use vike_utility::mutex::lock;

use super::{
    AccountSession, AccountSessionsShared, Inner, RowFollow, RowNow, link, mint_epoch, row_now,
    subject,
};
use crate::trade::once::OnceMemory;
use crate::trade::order_symbol_facts::{OrderBudget, OrderSymbolFacts};
use crate::trade::ring::EventRing;

impl AccountSession {
    pub(super) fn new(
        shared: Arc<AccountSessionsShared>,
        tier: AccountTier,
        route_key: AccountRef,
    ) -> Arc<Self> {
        let ring = EventRing::new(mint_epoch(), shared.config.ring_events);
        // The Submit dedup set's horizon: an order client id cannot come back as a new order sooner than it is forgotten here.
        let once = OnceMemory::new(shared.config.dedup_order_client_ids);
        let order_symbols = Mutex::new(OrderSymbolFacts::new(route_key.venue.word()));
        Arc::new(Self {
            shared,
            account: route_key,
            open_lock: Mutex::new(()),
            adapter_lock: Mutex::new(()),
            retired: AtomicBool::new(false),
            inner: Mutex::new(Inner {
                tier,
                ring,
                once,
                route_key,
                watermarks: HashMap::new(),
                lease: None,
                adapter: None,
                live_lock: None,
                detached_since: None,
                pending_reconcile: None,
                commands: 0,
                foreign_ingest_warned: false,
                link: link::VenueLinkSupervisorState::Up,
                parked: None,
                supervised: None,
                resting: link::VenueLinkSupervisorResting::default(),
                held: None,
                held_order_client_ids: Vec::new(),
                held_overflowed: false,
                carry: false,
                had_adapter: false,
            }),
            row: Mutex::new(RowFollow::default()),
            order_symbols,
        })
    }

    /// The account as the lane is asked for it: the session's label, or, while the operator has the account
    /// renamed ([`RowFollow::renamed`]), the label its row carries now, so a start reads that row's keys.
    pub(super) fn lane_account(&self) -> AccountRef {
        let renamed = lock(&self.row).renamed;
        AccountRef { venue: self.account.venue, label: renamed.unwrap_or(self.account.label) }
    }

    /// The row this session recorded ([`RowFollow::id`]).
    pub(super) fn recorded_row(&self) -> Option<i64> {
        lock(&self.row).id
    }

    /// Record what an open found: judged by a row (`follows`: the account is renamed, its lane calls go by the row's
    /// label now), or by the session's own label, with the row the caller named (`given`) when it named one.
    pub(super) fn note_row(&self, given: Option<i64>, follows: Option<&RowNow>) {
        match follows {
            Some(now) => self.remember(now),
            None => {
                let mut row = lock(&self.row);
                if given.is_some() {
                    row.id = given;
                }
                row.renamed = None;
            }
        }
    }

    /// Remember that the account is row `now.row`, which carries `now.label` now; said at `warn` when that changes
    /// what the lane is asked for.
    fn remember(&self, now: &RowNow) {
        let renamed = (now.label != self.account.label).then_some(now.label);
        let changed = {
            let mut row = lock(&self.row);
            row.id = Some(now.row);
            let changed = row.renamed != renamed;
            row.renamed = renamed;
            changed
        };
        if changed {
            tracing::warn!(
                row = now.row,
                "TRADE-OPEN: {} names no account row any more; row {} it runs on is now {} ({}): the same \
                 account, served on that row's keys",
                subject(self.account),
                now.row,
                subject(AccountRef { venue: self.account.venue, label: now.label }),
                now.answer.map_or_else(ArmingBlock::as_str, AccountTier::as_str)
            );
        }
    }

    /// **What the row this session recorded answers NOW**, under the label it carries now, for a supervised venue
    /// link whose label names no row any more (`link::VenueLinkSupervisor::verdict`): `None` when no row was recorded or the
    /// row is gone. Remembered, so the rebuild that follows starts on that row's keys.
    pub(crate) fn follow_row(&self) -> Option<Result<AccountTier, ArmingBlock>> {
        let now = row_now(&*self.shared.lane, self.account.venue, self.recorded_row()?)?;
        self.remember(&now);
        Some(now.answer)
    }

    /// A RENAMED session (only) re-reads its row ([`Self::follow_row`]), so its lane calls go by the label the row
    /// carries now (renamed back: the session's own). A session never renamed is not touched.
    pub(crate) fn refresh_renamed(&self) {
        if lock(&self.row).renamed.is_some() {
            let _ = self.follow_row();
        }
    }

    pub(crate) fn hub_stopping(&self) -> bool {
        self.shared.stopping.load(Ordering::SeqCst)
    }

    pub(crate) fn lease_is_current(&self, id: u64) -> bool {
        lock(&self.inner).lease.as_ref().is_some_and(|l| l.id == id)
    }

    /// Whether `order` names another venue or account than this session's. `Some(reason)` = refuse it.
    /// Only a CONFLICT refuses: an order naming no account is the core's ordinary shape (the lease IS the
    /// routing), so it passes.
    pub(crate) fn identity_conflict(
        &self,
        order: &vike_model::OrderRequest,
    ) -> Option<RefusalGatewayhubTrade> {
        let wrong_venue = order.venue != self.account.venue;
        let wrong_account = order.account.is_some_and(|a| a != self.account.label);
        (wrong_venue || wrong_account).then(|| RefusalGatewayhubTrade::OrderIdentityConflict {
            subject: subject(self.account),
        })
    }

    /// **Why this lease refuses a NEW order before the venue**: [`Self::identity_conflict`], else a symbol the control
    /// door writes another way on this lease's venue (`vike_catalog::respelled_symbol`, the C-D4 follow-up). An order
    /// already at the venue (a modify, a cancel, a restored order) is never refused for its name.
    pub(crate) fn submit_refusal(
        &self,
        order: &vike_model::OrderRequest,
    ) -> Option<RefusalGatewayhubTrade> {
        self.identity_conflict(order).or_else(|| {
            lock(&self.order_symbols)
                .respelled(order.symbol)
                .map(|why| RefusalGatewayhubTrade::SymbolRespelled { why })
        })
    }

    /// Where an order of `symbol` is counted ([`OrderSymbolFacts::budget`]): the dispatch thread's `spend`.
    pub(crate) fn order_budget(&self, symbol: vike_marketdata::Symbol) -> OrderBudget {
        lock(&self.order_symbols).budget(symbol)
    }

    /// Whether this account is an ARMED LIVE route key (the lane's table says it runs at `live`).
    pub(super) fn armed_live(&self, tier: AccountTier) -> bool {
        if tier != AccountTier::Live {
            return false;
        }
        let table = self.shared.lane.arming_table();
        // The account as the lane knows it: a renamed one by the label its row carries now (`Self::lane_account`).
        let account = self.lane_account();
        table.rows.iter().any(|r| {
            r.venue == account.venue
                && r.label == account.label
                && r.tier == Some(AccountTier::Live)
                && r.effective == Some(AccountTier::Live)
                && r.block_word.block().runs()
        })
    }
}
