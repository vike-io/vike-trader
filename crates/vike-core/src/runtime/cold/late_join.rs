//! **An account that joins LATE gets the book the boot would have restored for it** (decision 0283, item 7). A box whose
//! account did not start at the boot (its venue not connected, an IB Gateway that was down; or a cause of its own, a
//! missing key, an inactive row: decision 0305's ruling 3) starts without that account's engine
//! (`spawn_core_without_accounts` when it was the only one; a mount on it is bound to its placeholder,
//! `spawn.rs`'s `not_running_placeholder`, whose empty book is never journaled), and the account joins later through
//! `AccountChange::AddEngine`. What the boot restore would have put back on its engine is kept until then:
//!
//! * its journaled ENGINE (positions, PnL, commissions, balances, fill dedup, admitted symbols, the trading state): held in
//!   [`AwaitingRestore::engines`], written into every `Snapshot` (`Snapshot.awaiting_engines`, beside `engines` and never
//!   in it: the refold builds its replay core from `engines`, where an account that does not run must route no record),
//!   and put on the account's engine when it joins by the boot's own steps: the composition root's
//!   ([`open_restored_engine_steps`], the tradehub's two snapshot steps), then `boot_restore.rs`'s `restore_onto`;
//! * its ARMED CONDITIONALS (an operator's core-held reduce-only stop included): held OUT of the books (a fire would reach
//!   no engine of the account), written into every `Snapshot`'s `order_emulation_arms`, and re-armed when it joins by the
//!   boot's own steps (`restore_conditional_books_into`, `restore_arm_routes`: a core-held stop is HELD until the
//!   account's first reconcile pass); the mount that armed one is bound to it at the re-arm when it is mounted, else
//!   when that mount mounts ([`CoreThread::bind_awaiting_arm_owners`]: a mount whose strategy arrives later);
//! * its CAPITAL for the drawdown latch (decision 0305's amendment of 2026-12-12): each held engine is valued once at the
//!   assembly into a [`HeldCurve`] ([`AwaitingRestore::curves`]), which the latch counts in its currency group as the
//!   account's tombstone would have counted had the node kept running (`cold/risk.rs`'s `gather_curve_members`), so a
//!   restart moves no verdict; the join takes it out as the restored engine goes in (`account_change.rs`'s
//!   `add_engine_hot`). The account's placeholder is still no book: an account that never ran holds none and stays out.
//!
//! The rest of the boot restore needs nothing here: the restored ORDERS wait for the account's own reconcile pass
//! (`restore.rs`: an entry of another account stays for a later pass), a mount's ledger is its own (bound at the boot
//! to the mount on the placeholder, or held in `pending_owners` for a mount that mounts later; a join that refused its
//! book for its tier drops the ledger and closed trades instead, as the boot does: `account_change.rs`'s
//! `add_engine_hot` for a mount it rebinds, [`CoreThread::forget_tier_refused_join_ledger`] for a later one), and the
//! contingency book, the held releases and the emulated parents ride every `Snapshot` as they are.
//!
//! Only an account the core is told does not run with an ARMING BLOCK (a `CoreConfig::not_running` row whose `block` is
//! set: the root's word that the account exists and did not start) is held; a journaled engine of a key no such row
//! names is skipped, loudly. A replay core is told no such row, so it holds nothing. Cold: the assembly, a `Snapshot`
//! and an account's join.

use super::*;

use super::boot_restore::{
    RestoreSavedBooks, RestoredOnto, restore_onto, say_skipped, skip_snapshot,
};
use super::core_thread::RestoreSteps;
use vike_execution::EngineSnapshot;
use vike_journal::JournalSnapshotOrderEmulationArm;

/// The books of the accounts that wait for their venue (module doc).
#[derive(Default)]
pub(crate) struct AwaitingRestore {
    /// Their journaled engines, one per account.
    pub(crate) engines: Vec<EngineSnapshot>,
    /// Their armed conditionals, held out of the books.
    pub(crate) arms: Vec<JournalSnapshotOrderEmulationArm>,
    /// `(arm id, mount id)` of every held arm a mount armed, kept until that mount mounts.
    pub(crate) arm_owners: Vec<(OrderIdKey, MountId)>,
    /// The engine indices whose late join REFUSED its book for its tier: the mounts that come up on one take
    /// none of the other tier's ledger ([`CoreThread::forget_tier_refused_join_ledger`]).
    pub(crate) tier_refused_engines: Vec<usize>,
    /// `(order client id's key, account route key)` of every restored order whose account did not start: the engine
    /// row it is owed (`OrderFacts::row`), set to the account's engine when it joins
    /// ([`CoreThread::restore_awaiting_rows`]), so its held release, its fills and its lifecycle reach the account's
    /// book and never its placeholder. The key its ownership line was keyed to where it came in.
    pub(crate) rows: Vec<(OrderIdKey, AccountRef)>,
    /// What the drawdown latch counts of each held engine, at most one per account: written at the assembly
    /// ([`CoreThread::count_held_books`]), one taken out at its account's join.
    pub(crate) curves: Vec<HeldCurve>,
}

/// **A held book as the drawdown latch counts it** (decision 0305's amendment of 2026-12-12: a placeholder whose account
/// holds its journaled book counts as that account's capital): the terms the account's tombstone would have kept in its
/// currency group's curve had the node not restarted. Constant while it waits: nothing folds into a held book, and its
/// price board is the marks it was journaled with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeldCurve {
    /// The account the book is ([`engine_key`]): its join takes this entry out.
    pub(crate) account: AccountRef,
    /// The tier it states (`EngineSnapshot::tier`): a `paper` one is out of a group that holds a demo or live engine or
    /// book (`vike_risk::drawdown::in_curve`, `CoreThread::counts_in_curve`'s rule), an unstated one counts as real.
    pub(crate) tier: Option<vike_model::AccountTier>,
    /// Its currency group (`Engine::ledger_currency_key` of the journaled engine).
    pub(crate) currency: vike_execution::Interned,
    /// Its capital base: the seed it ran on (`EngineSnapshot::equity_seed`, its configured seed), or in a non-dollar
    /// group the positive wallet it holds, which a restarted running engine adopts at its first sweep
    /// (`vike_risk::drawdown::adoptable_wallet`, `CoreThread::adopt_wallet_bases`'s rule).
    pub(crate) seed: f64,
    /// Its own PnL, the terms `Engine::resolved_own_pnl` folds, valued as the latch values a stopped engine
    /// (`CoreThread::last_known_config`): a position at the last price the journaled marks hold, and at ZERO
    /// unrealized when they hold none (an FX book's quotes are not journaled).
    pub(crate) pnl: f64,
    /// Its price feed dials another network than it trades on (`vike_risk::basis::network_differs`): out of the
    /// curve, as such an engine is. Judged at the assembly and again when a feed moves ([`judge_held_networks`]).
    pub(crate) off_network: bool,
}

impl HeldCurve {
    /// The book as the latch's rules read a member of a curve (`vike_risk::drawdown::Member`), by the rules an engine's
    /// tombstone would be read by: its group, its seed and PnL, the tier it states, its network. A book on another
    /// network is out of the curve (unpriced) and makes no group real; it is never a placeholder.
    /// How often: once per held book each time the drawdown latch gathers its curve's members (a risk pass, a group's
    /// check, a join); never on a node whose restart held no book.
    pub(crate) fn member(&self) -> vike_risk::drawdown::Member {
        vike_risk::drawdown::Member {
            currency: self.currency.into(),
            seed: self.seed,
            pnl: self.pnl,
            priced: !self.off_network,
            stated_paper: self.tier == Some(vike_model::AccountTier::Paper),
            off_network: self.off_network,
            placeholder: false,
        }
    }
}

/// **Value the journaled engine `snap` as the latch counts it** ([`HeldCurve`]), at `config` (the latch's price cfg of
/// a stopped engine). `None` for a book this build cannot read back (a row naming a venue it does not know): it stays
/// out of the curve, as its join cannot restore it either.
/// `S` is the core's table type (`C::Sessions`): the valuation reads no key, and the engine it builds holds a table of
/// that type all the same.
/// How often: once per book the restart held, at assembly; never on the fold.
pub(in crate::runtime) fn held_curve<S: vike_model::orders::client_id::OrderSessionsNew>(
    snap: &EngineSnapshot,
    config: &PriceBoardConfig,
    price_only: Option<&PriceOnlyConfig>,
) -> Option<HeldCurve> {
    let account = engine_key(snap);
    let client = crate::replay::ExecutionClientJournalReplay::<S>::default();
    let book = Engine::from_snapshot_books(snap, client).ok()?;
    let currency = book.ledger_currency_key();
    let wallet = vike_risk::drawdown::adoptable_wallet(
        currency.into(),
        book.account.balance_mode == BalanceMode::Authoritative,
        // the cash and what it paid for, as `gather_wallets` reads a running engine's
        book.account.balance + book.account.paid_at_balance_sync,
    );
    let mut held = HeldCurve {
        account,
        tier: snap.tier,
        currency,
        seed: wallet.unwrap_or(snap.equity_seed),
        pnl: book.resolved_own_pnl(config),
        off_network: false,
    };
    judge_held_networks(std::slice::from_mut(&mut held), price_only);
    Some(held)
}

/// **Judge each held book's network against the price-only feeds** ([`HeldCurve::off_network`]). The tier is the
/// engine's (`paper` when unstated).
/// How often: once per held book at assembly and once per price-source change (`AccountChange::PriceSource`); never per
/// sweep.
pub(in crate::runtime) fn judge_held_networks(
    curves: &mut [HeldCurve],
    price_only: Option<&PriceOnlyConfig>,
) {
    for held in curves {
        let tier = held.tier.unwrap_or(vike_model::AccountTier::Paper);
        held.off_network = vike_risk::basis::network_differs(
            tier,
            super::risk::feed_tier(price_only, held.account.venue),
        );
    }
}

/// The account a journaled engine is (`EngineSnapshot::account`, read once where the record was read).
/// How often: once per journaled engine the boot or a join matches to a waiting account; never on the fold.
fn engine_key(snap: &EngineSnapshot) -> AccountRef {
    snap.account().0
}

/// Whether a journaled arm is an account's of `waiting`: its route key names one, or it names none (a core with one
/// engine per venue writes none) and its venue is a waiting account's while no engine of that venue runs.
/// How often: once per journaled arm, at assembly, while an account waits; never on the fold.
fn arm_waits(
    arm: &JournalSnapshotOrderEmulationArm,
    waiting: &[AccountRef],
    engine_venues: &[vike_model::Venue],
) -> bool {
    match arm.route_key {
        Some(key) => waiting.contains(&key),
        None => {
            !engine_venues.contains(&arm.terms.venue)
                && waiting.iter().any(|w| w.venue == arm.terms.venue)
        }
    }
}

/// Whether a journaled arm belongs to the account that joins as `route_key` on `venue` (the same rule as [`arm_waits`]).
/// How often: once per held arm per waiting account at assembly, and once per held arm per account that joins late;
/// never on the fold.
fn arm_of(
    arm: &JournalSnapshotOrderEmulationArm,
    route_key: AccountRef,
    venue: vike_model::Venue,
) -> bool {
    match arm.route_key {
        Some(key) => key == route_key,
        None => arm.terms.venue == venue,
    }
}

/// **Open the composition root's steps over journaled engines** (`CoreConfig::restored_engine_steps`) as a function
/// over this core's engines: by `spawn_core_multi`, the one place `C: 'static` is known (as the engine door is). It
/// runs them over the boot's books before the assembly, and the core keeps them for a late join
/// ([`CoreThread::restore_joining_engine`]): ONE function at both. A function over another client type is refused
/// with a note, and the books are restored without it.
/// How often: once per core, at its spawn; never on the fold.
pub(crate) fn open_restored_engine_steps<C: ExecutionClient + 'static>(
    steps: Option<Box<dyn std::any::Any + Send>>,
    notes: &mut Vec<PendingNote>,
) -> Option<RestoreSteps<C>> {
    let opened = steps?.downcast_ref::<RestoreSteps<C>>().copied();
    if opened.is_none() {
        let note = NoteCoreRestore::StepsRefused;
        tracing::error!(target: "vike_core::core", "{note}");
        notes.push(note.into());
    }
    opened
}

/// **Take the books of the accounts that wait for their start out of the boot restore's inputs** (`assemble_core`, before
/// it restores engines and books): the route keys of `config.not_running` that name an arming block and that no engine
/// of `engine_keys` carries (the keys of the ACCOUNTS' engines: a placeholder is a stand-in and is not listed), their
/// journaled engines out of `config.restored_engines`, their arms out of `config.order_emulation_arms` (with their owners
/// copied from `config.conditional_owners`). One note per held book.
/// How often: once per core, at assembly; never on the fold.
pub(in crate::runtime) fn take_awaiting(
    config: &mut CoreConfig,
    engine_keys: &[AccountRef],
    engine_venues: &[vike_model::Venue],
    notes: &mut Vec<PendingNote>,
) -> AwaitingRestore {
    let waiting: Vec<AccountRef> = config
        .not_running
        .iter()
        .filter(|nr| nr.block.is_some())
        .filter_map(vike_execution::ArmingNotRunningView::account_key)
        .filter(|key| !engine_keys.contains(key))
        .collect();
    if waiting.is_empty() {
        return AwaitingRestore::default();
    }
    let (engines, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut config.restored_engines)
        .into_iter()
        .partition(|s| waiting.contains(&engine_key(s)));
    config.restored_engines = kept;
    let (arms, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut config.order_emulation_arms)
        .into_iter()
        .partition(|a| arm_waits(a, &waiting, engine_venues));
    config.order_emulation_arms = kept;
    let arm_owners: Vec<(OrderIdKey, MountId)> = config
        .conditional_owners
        .iter()
        .filter(|(arm, _)| arms.iter().any(|a| a.arm_id == *arm))
        .copied()
        .collect();
    for snap in &engines {
        let key = engine_key(snap);
        let note = NoteCoreRestore::EngineAwaitsAccount {
            key,
            positions: snap.account.positions.len(),
            balance: snap.account.balance,
            realized_pnl: snap.account.realized_pnl,
            arms: arms.iter().filter(|a| arm_of(a, key, snap.venue)).count(),
        };
        tracing::warn!(target: "vike_core::core", "{note}");
        notes.push(note.into());
    }
    AwaitingRestore {
        engines,
        arms,
        arm_owners,
        tier_refused_engines: Vec::new(),
        rows: Vec::new(),
        curves: Vec::new(),
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **Put the book the boot held for this account on its engine as it joins** (before the engine is appended): the
    /// boot's own rule (`restore_onto`). Returns whether the book was another tier's (refused, as the boot would have,
    /// saving it beside the journal), so the account's held arms are refused too ([`Self::rearm_joining`]), and the
    /// ended modify-chain records the book carried (`CoreCold::restored_chain_ends`, filed once the engine has its index).
    /// How often: once per account that joins a running core (decision 0283); never on the fold.
    pub(in crate::runtime) fn restore_joining_engine(
        &mut self,
        engine: &mut Engine<C>,
    ) -> (bool, Vec<(OrderIdKey, vike_model::OrderRecord)>) {
        let Some(at) =
            self.cold.awaiting.engines.iter().position(|s| engine_key(s) == engine.route_key)
        else {
            return (false, Vec::new());
        };
        let mut snap = self.cold.awaiting.engines.remove(at);
        // the words the notes name: text at the boundary they are
        let key = engine.route_key.to_string();
        let mut notes: Vec<PendingNote> = Vec::new();
        // The steps the boot runs over a booted engine's book, here over this one (one function).
        if let Some(run) = self.cold.restore_steps {
            run(std::slice::from_mut(&mut snap), &[&*engine]);
        }
        let saved = RestoreSavedBooks {
            state_dir: self.hot.config.state_dir.as_deref(),
            snap_sequence: self.hot.config.restored_snap_sequence,
        };
        let (mut tier_refused, mut chain_ends) = (false, Vec::new());
        match restore_onto(
            engine,
            &snap,
            &key,
            &saved,
            !self.hot.config.restore_orders_off,
            &mut notes,
        ) {
            RestoredOnto::Applied(ends) => {
                chain_ends = ends;
                let note = NoteCoreRestore::RestoredOnJoin {
                    key: engine.route_key,
                    positions: snap.account.positions.len(),
                    balance: snap.account.balance,
                    realized_pnl: snap.account.realized_pnl,
                };
                tracing::warn!(target: "vike_core::core", "{note}");
                notes.push(note.into());
            }
            RestoredOnto::TierRefused => tier_refused = true,
            RestoredOnto::Skipped(why) => {
                let mut skipped = Vec::new();
                skip_snapshot(&mut skipped, &key, &snap, Some(&mut *engine), why, &mut notes);
                say_skipped(skipped, &mut notes);
            }
        }
        for n in notes {
            self.ring(n);
        }
        (tier_refused, chain_ends)
    }

    /// **Write the rows the restored orders of the account that just joined at `index` (`route_key`) are owed**
    /// ([`AwaitingRestore::rows`]): from now on their held release, their fills and their lifecycle route to it.
    /// As the belt, every row and every arm route that names the account's placeholder moves to `index`: a
    /// placeholder is no account's book, so nothing may stay routed to it once its account runs. The orders the
    /// placeholder REFUSED (`submit_resolved`'s terminal reject) live in its registry and keep their row there.
    /// How often: once per account that joins a running core (decision 0283); never on the fold.
    pub(in crate::runtime) fn restore_awaiting_rows(
        &mut self,
        index: usize,
        route_key: AccountRef,
    ) {
        if let Some(placeholder) = self.placeholder_of(route_key) {
            let refused = if placeholder == 0 {
                &self.hot.engine.registry
            } else {
                &self.hot.extra_engines[placeholder - 1].1.registry
            };
            // every numbered order's row and sent-to engine (order-insensitive: each moves alone)
            for order in self.hot.orders.ids() {
                let Some(f) = self.hot.orders.get(order) else { continue };
                // cold (an account joins once): the placeholder's registry asked by the order's filed key
                let on_placeholder = f.row == Some(placeholder) || f.engine == Some(placeholder);
                if !on_placeholder
                    || self.hot.orders.key(order).is_some_and(|k| refused.contains_key(&k))
                {
                    continue;
                }
                let Some(f) = self.hot.orders.get_mut(order) else { continue };
                if f.row == Some(placeholder) {
                    f.row = Some(index);
                }
                if f.engine == Some(placeholder) {
                    f.engine = Some(index);
                }
            }
            self.cold.emulated.with(&mut self.rare, |e| {
                for route in e.cond_engine.values_mut() {
                    if route.engine == placeholder {
                        route.engine = index;
                    }
                }
            });
        }
        if self.cold.awaiting.rows.is_empty() {
            return;
        }
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cold.awaiting.rows)
            .into_iter()
            .partition(|(_, key)| *key == route_key);
        self.cold.awaiting.rows = rest;
        // their restored orders wait for this account's first pass now
        if self.rare & RARE_RESTORED_ORDERS != 0 {
            self.cold.restored_orders.with(&mut self.rare, |store| {
                for &(key, _) in &mine {
                    if let Some((_, stage @ OrderStageRestore::AwaitsAccount)) = store.get_mut(key)
                    {
                        *stage = OrderStageRestore::Restored;
                    }
                }
            });
        }
        if self.order_client_id_row_needed(index) {
            for (key, _) in mine {
                // a row already written is the placeholder's refusal of it, kept above
                if self.hot.orders.of_key(key).and_then(|f| f.row).is_none() {
                    self.set_row_of_key(key, index);
                }
            }
        }
    }

    /// **Re-arm the conditionals the boot held for the account that just joined at `index`** (`route_key` on `venue`):
    /// into the books by the boot's own steps, each routed to that engine by its key. A book refused for its tier
    /// (`tier_refused`) refuses its arms too, as the boot does.
    /// How often: once per account that joins a running core (decision 0283); never on the fold.
    pub(in crate::runtime) fn rearm_joining(
        &mut self,
        index: usize,
        route_key: AccountRef,
        venue: vike_model::Venue,
        tier_refused: bool,
    ) {
        if tier_refused {
            self.cold.awaiting.tier_refused_engines.push(index);
        }
        let (mut arms, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cold.awaiting.arms)
            .into_iter()
            .partition(|a| arm_of(a, route_key, venue));
        self.cold.awaiting.arms = kept;
        if arms.is_empty() {
            return;
        }
        let mut routes = self.cold.emulated.with(&mut self.rare, |e| {
            super::assemble::restore_conditional_books_into(
                &mut e.order_emulation_arms,
                &mut arms,
                &mut self.hot.config.restored_crossed_arms,
                self.hot.engine.registry.sessions(),
                self.hot.config.conditionals_on_ticks,
            )
        });
        // The account is known here: an arm that named none fires onto the engine that just joined.
        for route in &mut routes {
            route.route_key.get_or_insert(route_key);
        }
        let owners = self.cold.awaiting.arm_owners.clone();
        let joined = [index];
        let refused: &[usize] = if tier_refused { &joined } else { &[] };
        self.restore_arm_routes(routes, owners, refused);
    }

    /// **A mount on an engine whose late join refused its book for its tier takes none of that book back**
    /// (the boot's rule, `assemble_core`'s tier-refused block, `forget_refused_mount_ledgers`): the ledger and the
    /// closed trades the restart held for mount id `mid` were slices of the other tier's book, and beside the
    /// joined engine's empty one they would make the mount hold a position the account does not. Called by
    /// `install_mount` for the slot it just grew, before it binds what the restart held for `mid`.
    /// How often: once per mount added at run time; its work only on an engine whose late join refused its book for its
    /// tier.
    pub(crate) fn forget_tier_refused_join_ledger(
        &mut self,
        mid: MountId,
        slot: usize,
        engine: usize,
    ) {
        if !self.cold.awaiting.tier_refused_engines.contains(&engine) {
            return;
        }
        self.cold.pending_closed.remove(mid);
        let Some(ledger) = (self.cold.pending_owners)
            .with(&mut self.rare, |t| t.get_mut(mid).and_then(|p| p.ledger.take()))
        else {
            return;
        };
        self.hot.mount_attribution[slot] = ledger;
        let mut notes = Vec::new();
        let now = self.hot.engine.now_ms;
        forget_refused_mount_ledgers(
            &[slot],
            &self.hot.mount_ids,
            &mut self.hot.mount_attribution,
            self.cold.order_owners.get_mut(),
            now,
            &mut notes,
        );
        for n in notes {
            self.ring(n);
        }
    }

    /// **Bind the arms the account re-armed at its join to the mount that armed them**, once that mount mounts at `slot`
    /// (a deactivated mount comes right behind its account): what the boot does for a mount that was mounted.
    /// How often: once per mount added at run time; its work only for arms an account re-armed at its late join.
    pub(crate) fn bind_awaiting_arm_owners(&mut self, mount_id: MountId, slot: usize) {
        if self.cold.awaiting.arm_owners.is_empty() {
            return;
        }
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cold.awaiting.arm_owners)
            .into_iter()
            .partition(|&(_, mid)| mid == mount_id);
        self.cold.awaiting.arm_owners = rest;
        for (arm, _) in mine {
            match self.cold.emulated.route_mut(arm) {
                Some(route) if route.mount.is_none() => route.mount = Some(slot),
                // Not re-armed yet (its account still waits): keep it for that mount.
                None => self.cold.awaiting.arm_owners.push((arm, mount_id)),
                Some(_) => {}
            }
        }
    }
}
