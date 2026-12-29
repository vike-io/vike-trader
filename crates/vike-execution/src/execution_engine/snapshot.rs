//! The journal `Snapshot` round trip: `journal_snapshot` captures the OMS as the `Snapshot` carries it,
//! `snapshot_state` captures all of it, `from_snapshot` rebuilds either.
//!
//! **The `Snapshot` is bounded by what is LIVE, not by history** (`journal_snapshot`). The process keeps
//! every order and every trade id it ever folded, as it always did, so nothing it reads or publishes
//! changes; the `Snapshot`, which the core rewrites WHOLE every 1024 records, keeps:
//!
//! - every order that has not ENDED, whatever its age (working, resting, pending cancel, an unknown
//!   fate: `!OrderStatus::is_terminal`), and an ended one only while it was created within
//!   [`ENDED_ORDER_KEEP_MS`] of the registry's newest order or while a member of its modify chain
//!   (`OrderRecord::replaces`, or the root a reconcile pass's adopted member reads through
//!   `super::OrderChainMembers::root_of`) has not ended. A restart puts no ended journaled order in a
//!   registry (decision 0120; only a paper book's resting ones, `vike_core`'s `rest_restored_orders`), so what an
//!   ended order still owes a restart is the crash tail's refold
//!   (a late venue word about it, an unadmit's `recently-traded`) and the late-retry memory of its
//!   id, which the core carries in the `Snapshot`'s `recent_order_client_ids` (`vike_core`'s `write_snap`). One more
//!   thing for an ended member of a chain still open: its fill and its root's size, which the core sums into an OTO
//!   child's release (`vike_core`'s `filled_over_chain`). So the core hands the ended chain records its boot read
//!   back to each `Snapshot` it writes ([`Engine::journal_snapshot_unsorted`]'s `ended`), and they ride ahead of the
//!   registry by this same rule.
//! - the trade ids of the engine's window of days of fold (its node's reconcile read-back plus a margin,
//!   [`Engine::size_fill_window`]), the FSM's as its difference from the account's, and the floor below them
//!   (`crate::account::fill_window`).
//! - the newest [`JOURNAL_CLOSED_PNLS`] closed-PnL rows: nothing reads `Account::closed_pnls` after a
//!   restart (the closed trades ride their own archive), and a reader of the journal reads the newest.
//! - one `(member, root)` row per fresh-mint member of every OPEN modify chain
//!   ([`crate::EngineSnapshot::chain_members`], `super::order_chains`'s module doc): the lineage a trimmed or
//!   unrestored record took with it, which a cancel naming a member needs to reach the chain's live order.
//!
//! Each rule is a function of folded state alone, so a replay core keeps what the live core kept and
//! `state_hash` fences the same bytes.

use crate::account::fill_window;
use vike_risk::RiskGate;

use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};

use super::{Engine, ExecutionClient};

/// How long after the NEWEST order of the registry was created an ENDED order still rides the journal
/// `Snapshot` ([`Engine::journal_snapshot`]). The engine's own figure for the time a venue's late word
/// about an order that ended in the same instant needs to arrive (`UNADMIT_QUIET_MS`, which an unadmit reads
/// off the registry too): a crash-tail refold then finds the order a late fill or cancel names, and a replayed
/// unadmit finds the order that refused it `recently-traded`, as the live run did.
pub const ENDED_ORDER_KEEP_MS: i64 = super::UNADMIT_QUIET_MS;

/// How many of the newest closed-PnL rows (`Account::closed_pnls`) the journal `Snapshot` keeps. Nothing in a
/// restarted process reads the rows (the closed trades ride their own archive); a reader of the journal itself
/// (a replay's check of what each close booked, an incident's triage) reads the newest ones. About 20 KB at most.
pub const JOURNAL_CLOSED_PNLS: usize = 1024;

/// The fold days a snapshot writes: none for the full form, and none when every id folded on the day of the
/// engine's own clock (what a restore assumes for a snapshot without them), else `days` as they are.
fn days_worth_writing(bounded: bool, days: Vec<u32>, now_ms: i64) -> Vec<u32> {
    let today = fill_window::day_of(now_ms);
    if bounded && days.iter().any(|&d| d != today) { days } else { Vec::new() }
}

/// Whether [`Engine::journal_snapshot`] keeps `order`, given [`Engine::ended_order_floor`] and
/// [`Engine::open_chains`]: an ended member of a chain still open rides whatever its age when it is the chain's root
/// (it names itself) or filled some, so a refold of the crash tail sums the chain's fills as the live core did
/// (`vike_core`'s `filled_over_chain` reads the root's size and each member's fill; a member that filled nothing
/// adds nothing). A chain re-priced N times without a fill so rides one ended record, not N.
fn journal_keeps(
    order: &vike_model::OrderRecord,
    floor: Option<i64>,
    open_chains: &[vike_model::orders::client_id::OrderIdKey],
) -> bool {
    !order.status.is_terminal()
        || order.created_ms.zip(floor).is_some_and(|(created, floor)| created >= floor)
        || order.replaces.is_some_and(|root| {
            open_chains.contains(&root)
                && (root == order.request.order_client_id || order.filled_qty > 0.0)
        })
}

/// Put each of `ended` that `registry` does not hold AHEAD of `rows`, its id as its text, where [`journal_keeps`] keeps
/// it, in `ended`'s order, and answer how many it left out: the ended chain records a boot handed back
/// ([`Engine::journal_snapshot_unsorted`]'s `ended`). A plain function, so no crate that names an engine builds it
/// again: those crates compile the fold, and a walk added to the generic snapshot moved it (F0, 2026-12-24). Cold:
/// once per `Snapshot` of a booted engine.
fn ride_ahead(
    rows: &mut Vec<(vike_model::OrderClientId, vike_model::OrderRecord)>,
    registry: &super::OrderRegistryOrders,
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    ended: &[(vike_model::orders::client_id::OrderIdKey, vike_model::OrderRecord)],
    floor: Option<i64>,
    open_chains: &[vike_model::orders::client_id::OrderIdKey],
) -> u64 {
    let (mut ahead, mut left_out) = (Vec::new(), 0);
    for (key, order) in ended.iter().filter(|(key, _)| !registry.contains_key(key)) {
        if journal_keeps(order, floor, open_chains) {
            ahead.push((sessions.render(*key), order.clone()));
        } else {
            left_out += 1;
        }
    }
    ahead.append(rows);
    *rows = ahead;
    left_out
}

impl<C: ExecutionClient> Engine<C> {
    /// The account this engine's journal `Snapshot` carries ([`crate::EngineSnapshot::route_key`]): `None` for its
    /// venue's default account's own book (the bytes a v16 snapshot had), the key for a labelled one and for a
    /// [`Self::stand_in`]. The one writer [`crate::EngineSnapshot::account`] reads back.
    fn journaled_route_key(&self) -> Option<vike_model::accounts::account_keys::AccountRef> {
        use vike_model::accounts::account_keys::AccountRef;
        (self.stand_in || self.route_key != AccountRef::sole_account_of(self.venue))
            .then_some(self.route_key)
    }

    /// Capture the full OMS state (every order and trade id, no fold days). Dedup sets are SORTED
    /// (canonical). The journal `Snapshot` writes [`Self::journal_snapshot`] instead.
    pub fn snapshot_state(&self) -> crate::engine_snapshot::EngineSnapshot {
        self.sorted(self.snapshot_with(false, &[]))
    }

    /// The OMS state as the journal `Snapshot` carries it: bounded by what is LIVE (this module's doc), its dedup sets
    /// SORTED (canonical). A snapshot of an engine rebuilt from one is the same bytes again.
    pub fn journal_snapshot(&self) -> crate::engine_snapshot::EngineSnapshot {
        self.sorted(self.snapshot_with(true, &[]))
    }

    /// [`Self::journal_snapshot`] as the core hands it to the journal (`vike_core`'s `write_snap`): its four trade-id
    /// lists typed and in NO order, so the core thread writes no id's text and sorts nothing. The journal's write
    /// thread sorts them ([`crate::EngineSnapshot::sort_trade_ids`]) before it hashes and encodes them.
    ///
    /// `ended` are ENDED records of this engine's modify chains that its registry need not hold: those a boot read
    /// off the `Snapshot` it restored (`vike_core`'s `CoreCold::restored_chain_ends`), since a boot puts no journaled
    /// order in a registry. Each one the registry does not hold is judged by the same keep rule and rides AHEAD of the
    /// registry's rows, so an engine rebuilt from this `Snapshot` (a refold's replay core) holds it first and
    /// writes the same rows again.
    pub fn journal_snapshot_unsorted(
        &self,
        ended: &[(vike_model::orders::client_id::OrderIdKey, vike_model::OrderRecord)],
    ) -> crate::engine_snapshot::EngineSnapshot {
        self.snapshot_with(true, ended)
    }

    /// `snap` in its canonical form: its trade-id lists sorted by text under this engine's table. Cold.
    fn sorted(
        &self,
        mut snap: crate::engine_snapshot::EngineSnapshot,
    ) -> crate::engine_snapshot::EngineSnapshot {
        vike_model::orders::client_id::with_order_table_render(self.registry.sessions(), || {
            snap.sort_trade_ids();
        });
        snap
    }

    /// The earliest `created_ms` an ENDED order may carry and still ride [`Self::journal_snapshot`]:
    /// [`ENDED_ORDER_KEEP_MS`] before the newest order of the registry and of `ended`
    /// ([`Self::journal_snapshot_unsorted`]'s). `None` while no order states one.
    fn ended_order_floor(
        &self,
        ended: &[(vike_model::orders::client_id::OrderIdKey, vike_model::OrderRecord)],
    ) -> Option<i64> {
        let orders = self.registry.values().map(|o| &**o).chain(ended.iter().map(|(_, o)| o));
        orders.filter_map(|o| o.created_ms).max().map(|n| n - ENDED_ORDER_KEEP_MS)
    }

    /// The modify chains an order that has not ENDED is a member of, each chain's root: its record's
    /// `OrderRecord::replaces`, else the root [`super::OrderChainMembers::root_of`] reads for it, as the chain rows are
    /// written (a reconcile pass adopts a live member after a restart with no lineage).
    fn open_chains(&self) -> Vec<vike_model::orders::client_id::OrderIdKey> {
        (self.registry.iter())
            .filter(|(_, o)| !o.status.is_terminal())
            .filter_map(|(key, o)| match o.replaces {
                Some(root) => Some(root),
                // an order never replaced, and no row to say otherwise: no chain (the common case, one compare)
                None if self.chains.is_empty() && key.first_generation() == key => None,
                None => Some(self.chains.root_of(&self.registry, key)),
            })
            .collect()
    }

    /// The ENDED orders [`Self::journal_snapshot_unsorted`] leaves out of its rows given `ended`, `(order client id,
    /// order)`, each id its key under the registry's table: the core carries their ids in the `Snapshot`'s late-retry
    /// memory. Cold: once per `Snapshot`.
    pub fn journal_left_out<'a>(
        &'a self,
        ended: &'a [(vike_model::orders::client_id::OrderIdKey, vike_model::OrderRecord)],
    ) -> impl Iterator<Item = (vike_model::orders::client_id::OrderIdKey, &'a vike_model::OrderRecord)>
    {
        let floor = self.ended_order_floor(ended);
        let open_chains = self.open_chains();
        let unheld = ended.iter().filter(move |(key, _)| !self.registry.contains_key(key));
        (unheld.map(|(key, o)| (*key, o)))
            .chain(self.registry.iter().map(|(key, o)| (key, &**o)))
            .filter(move |(_, o)| !journal_keeps(o, floor, &open_chains))
    }

    /// The keys of the orders [`Self::journal_snapshot_unsorted`] KEEPS given `ended`, in its rows' order: what a
    /// reader of those rows asks by key (`vike_core`'s `write_snap`, its ownership rows), so no row's text is read
    /// back. Cold: once per `Snapshot`.
    pub fn journal_kept_keys<'a>(
        &'a self,
        ended: &'a [(vike_model::orders::client_id::OrderIdKey, vike_model::OrderRecord)],
    ) -> impl Iterator<Item = vike_model::orders::client_id::OrderIdKey> {
        let floor = self.ended_order_floor(ended);
        let open_chains = self.open_chains();
        let unheld = ended.iter().filter(move |(key, _)| !self.registry.contains_key(key));
        (unheld.map(|(key, o)| (*key, o)))
            .chain(self.registry.iter().map(|(key, o)| (key, &**o)))
            .filter(move |(_, o)| journal_keeps(o, floor, &open_chains))
            .map(|(key, _)| key)
    }

    /// The modify-chain rows this engine was rebuilt with (`super::order_chains`'s module doc): what the core asks a
    /// chain's root and its live order of, beside the registry.
    pub fn chains(&self) -> &super::OrderChainMembers {
        &self.chains
    }

    /// Forget each chain this engine holds no unended member of and `owed` names none of, after its account's
    /// reconcile pass ([`super::OrderChainMembers::forget_unowed`]). Cold: once per pass.
    pub fn forget_unowed_chains(&mut self, owed: &[vike_model::orders::client_id::OrderIdKey]) {
        self.chains.forget_unowed(&self.registry, owed);
    }

    /// The rows of [`crate::EngineSnapshot::chain_members`]: [`super::OrderChainMembers::rows_to_write`], sorted by the
    /// member's text (the canonical form: a replay core's table numbers its keys otherwise). Cold: once per `Snapshot`.
    fn chain_rows(&self) -> Vec<(OrderIdKey, OrderIdKey)> {
        let sessions = self.registry.sessions();
        let mut rows = self.chains.rows_to_write(&self.registry);
        // one member is one row: its text orders the rows alone
        rows.sort_by_cached_key(|&(member, _)| sessions.render(member));
        rows
    }

    /// The snapshot: `bounded`, the journal `Snapshot`'s form, its rows each of `ended` the registry does not hold
    /// and then the registry's, as [`journal_keeps`] keeps them; else the full form (`ended` is empty).
    fn snapshot_with(
        &self,
        bounded: bool,
        ended: &[(vike_model::orders::client_id::OrderIdKey, vike_model::OrderRecord)],
    ) -> crate::engine_snapshot::EngineSnapshot {
        let floor = bounded.then(|| self.ended_order_floor(ended));
        let open_chains = if bounded { self.open_chains() } else { Vec::new() };
        let mut registry: Vec<(vike_model::OrderClientId, vike_model::OrderRecord)> = self
            .registry
            .iter()
            .filter(|(_, o)| floor.is_none_or(|f| journal_keeps(o, f, &open_chains)))
            // each id as its text: the bytes the snapshot always carried
            .map(|(k, v)| (self.registry.sessions().render(k), (**v).clone()))
            .collect();
        let mut left_out = (self.registry.len() - registry.len()) as u64;
        if !ended.is_empty()
            && let Some(floor) = floor
        {
            let sessions = self.registry.sessions().as_face();
            left_out +=
                ride_ahead(&mut registry, &self.registry, sessions, ended, floor, &open_chains);
        }
        // The two trade-id sets, each cut to its window, typed and in no order: no id's text is written and nothing
        // is sorted here (the journal's write thread sorts them, `EngineSnapshot::sort_trade_ids`). Each id is a
        // copy (a paper id, a text of up to 24 bytes) or a clone of a longer text.
        let window = bounded.then_some(self.fill_window_days);
        let (ledger, fill_floor_ms) = self.account.fill_window(window);
        let fsm =
            fill_window::FillWindow::of(|| self.seen_fsm_trade_ids.iter().map(|(_, &d)| d), window);
        let (mut seen_trade_ids, mut seen_trade_days) = (Vec::new(), Vec::new());
        let mut account_only_trade_ids = Vec::new();
        for (id, day) in self.account.fill_entries().filter(|&(_, day)| ledger.keeps(day)) {
            seen_trade_ids.push(id.clone());
            seen_trade_days.push(day);
            // the account's ids the FSM's window does not hold (the two ledgers key one text alike)
            if !self.seen_fsm_trade_ids.get(id).is_some_and(|&d| fsm.keeps(d)) {
                account_only_trade_ids.push(id.clone());
            }
        }
        // The FSM's entries the account's window does not hold; or holds at another day, where the days are written
        // (bounded): a form without days restores every id at one day, so a day apart could not come back.
        let (mut fsm_only_trade_ids, mut fsm_only_trade_days) = (Vec::new(), Vec::new());
        for (id, &day) in self.seen_fsm_trade_ids.iter().filter(|&(_, &day)| fsm.keeps(day)) {
            let account_day = self.account.fill_day(id).filter(|&d| ledger.keeps(d));
            if account_day.is_none_or(|d| bounded && d != day) {
                fsm_only_trade_ids.push(id.clone());
                fsm_only_trade_days.push(day);
            }
        }
        let mut account =
            self.account.snapshot_with(if bounded { JOURNAL_CLOSED_PNLS } else { usize::MAX });
        // The account MARK is what a snapshot carries: the slot's keys in its order, each priced as
        // `Self::account_mark` prices it (a bar close or a tick lives in the board cell, decision 0309 as amended).
        for (row, (_, px)) in account.marks.iter_mut().zip(self.account_marks()) {
            row.1 = px;
        }
        crate::engine_snapshot::EngineSnapshot {
            venue: self.venue,
            symbol: self.symbol,
            quote_asset: self.quote_asset,
            reduce_only_on_close: self.reduce_only_on_close,
            extra_symbols: self.extra_symbols.clone(),
            trading_state: self.trading_state,
            limits: self.gate.limits.clone(),
            gate_order_times: self.gate.throttle_times(),
            registry,
            account,
            seen_trade_ids,
            fsm_only_trade_ids,
            account_only_trade_ids,
            seen_liquidation_ids: self.seen_liquidation_ids.iter().cloned().collect(),
            dropped_terminal_on_live: self.closing_events_dropped_order_still_live,
            equity_seed: self.equity_seed,
            collect_applied_fills: self.collect_applied_fills,
            now_ms: self.now_ms,
            // `None` for the venue's sole/default account, so its bytes (and `state_hash`) are
            // a v16 snapshot's; a stand-in carries its key and the flag; see the fields.
            stand_in: self.stand_in,
            route_key: self.journaled_route_key(),
            // Only the case `quote_asset` cannot say (see the field): told "USDT", the guess's own
            // spelling. Every other engine writes nothing here and hashes as it always did.
            account_currency_set: self.account_currency_set
                && self.quote_asset == super::DEFAULT_QUOTE_ASSET,
            // WHOSE book this is. Only a STATEMENT is written: a tier that is not `Paper`, or one the
            // mount told (`set_tier`), so the seed of `new` (and of a rebuild from a tier-less
            // snapshot) says nothing and the canonical JSON of such an engine is what it always was.
            tier: self.stated_tier(),
            // A paper engine's funding clocks (empty, so absent from the bytes, on every other engine).
            funding_clocks: self.funding_clocks.clone(),
            native_time_release: self.native_time_release,
            // The id shape's inputs, written only when told (an engine nobody told writes the bytes it always did).
            account_code: (self.account_code
                != vike_model::orders::client_id::OrderClientIdAccountCode::NONE)
                .then_some(self.account_code),
            broker_code_len: (self.broker_code_len > 0).then_some(self.broker_code_len),
            // The fold days are the journal form's bookkeeping, and only when they say something: an engine
            // rebuilt from a snapshot without them holds every id at the day of that snapshot's own clock,
            // so the full form, and a ledger folded all on that day, write the bytes they always did.
            seen_trade_days: days_worth_writing(bounded, seen_trade_days, self.now_ms),
            fsm_only_trade_days: days_worth_writing(bounded, fsm_only_trade_days, self.now_ms),
            // Written only when it says something: an engine nobody sized writes the bytes it always did.
            fill_window_days: (self.fill_window_days != fill_window::WIDEST_WINDOW_DAYS)
                .then_some(self.fill_window_days),
            fill_floor_ms,
            ended_orders_left_out: self.ended_orders_left_out + left_out,
            // Written in both forms: a boot restore rebuilds no registry, so the rows are a chain's only lineage there.
            chain_members: self.chain_rows(),
        }
    }

    /// Seed the two trade-id sets and the ledger's floor from `snap`, each id at its fold day (a snapshot
    /// written without the days restores every id at the day of its own clock): the account's as written, the
    /// FSM's as the account's less [`crate::EngineSnapshot::account_only_trade_ids`], plus its own entries (one the
    /// account holds at another day takes its own).
    fn seed_fill_sets(&mut self, snap: &crate::engine_snapshot::EngineSnapshot) {
        use fill_window::{day_of, restored};
        use vike_model::events::TradeId;
        let day = day_of(snap.now_ms);
        // each id as the snapshot's reader read it (a paper id keyed in its table: the ledgers hold that form)
        let kept = |(id, day): (&TradeId, u32)| (id.clone(), day);
        let account: Vec<(TradeId, u32)> =
            restored(&snap.seen_trade_ids, &snap.seen_trade_days, day).map(&kept).collect();
        let lacks: std::collections::HashSet<&TradeId> =
            snap.account_only_trade_ids.iter().collect();
        self.seen_fsm_trade_ids = account
            .iter()
            .filter(|(id, _)| !lacks.contains(id))
            .cloned()
            .chain(restored(&snap.fsm_only_trade_ids, &snap.fsm_only_trade_days, day).map(&kept))
            .collect();
        self.account.seed_fill_ledger(account, snap.fill_floor_ms);
    }

    /// Rebuild an engine from a snapshot (restart/replay). `applied_fills` starts empty
    /// (deliveries are not replayed). The tier is the snapshot's when it carries one
    /// ([`crate::EngineSnapshot::tier`]), so a replay core re-snapshots exactly what it was given;
    /// a snapshot without one (written before the field) seeds `Paper` as [`Self::new`] does and
    /// stays UNSTATED, so it is written back without one.
    ///
    /// `sessions` is the table the snapshot was READ in (the host's), which the engine keys under from here: each
    /// order is filed under its record's own key and each chain row is the keys its reader read, so nothing here reads
    /// a text into a key (the compile fence's P8).
    ///
    /// # Errors
    /// A position or mark row of the account names a venue this build does not know (`crate::Account::restore`):
    /// no engine is built. The snapshot's own venues are typed when it is read.
    pub fn from_snapshot(
        snap: &crate::engine_snapshot::EngineSnapshot,
        client: C,
        sessions: &std::sync::Arc<C::Sessions>,
    ) -> Result<Self, String> {
        let mut e = Self::from_snapshot_books(snap, client)?;
        e.share_sessions(std::sync::Arc::clone(sessions));
        for (order_client_id, order) in &snap.registry {
            let key = order.request.order_client_id;
            debug_assert_eq!(
                sessions.render(key),
                *order_client_id,
                "a registry row is its record's id, read in the table the snapshot was read in"
            );
            e.registry.insert(key, order.clone());
        }
        // ...and the lineage of the chain members it left out (`super::order_chains`).
        e.chains = super::OrderChainMembers::from_rows(snap.chain_members.clone());
        Ok(e)
    }

    /// [`Self::from_snapshot`]'s books alone: the account, the gate, the trade-id sets and every other field, but no
    /// keyed order and no chain row (they are text the engine does not read). What a valuation of a journaled book
    /// reads (`vike_core`'s `held_curve`: its positions and its money).
    ///
    /// # Errors
    /// [`Self::from_snapshot`]'s.
    pub fn from_snapshot_books(
        snap: &crate::engine_snapshot::EngineSnapshot,
        client: C,
    ) -> Result<Self, String> {
        let venue = snap.venue;
        let mut gate = RiskGate::new(snap.limits.clone());
        gate.set_throttle_times(snap.gate_order_times.clone());
        let mut e = Engine::new(
            crate::Account::restore(&snap.account)?,
            gate,
            client,
            venue,
            snap.symbol.as_str(),
        );
        e.quote_asset = snap.quote_asset;
        e.account_currency_set = snap.account_currency_set;
        e.refresh_ledger_currency();
        if let Some(tier) = snap.tier {
            e.set_tier(tier);
        }
        e.native_time_release = snap.native_time_release;
        e.account_code = snap
            .account_code
            .unwrap_or(vike_model::orders::client_id::OrderClientIdAccountCode::NONE);
        e.broker_code_len = snap.broker_code_len.unwrap_or(0);
        e.reduce_only_on_close = snap.reduce_only_on_close;
        e.set_extra_symbols(snap.extra_symbols.clone());
        e.trading_state = snap.trading_state;
        // how many ended orders the snapshot left out of its registry, so the next one counts them too.
        e.ended_orders_left_out = snap.ended_orders_left_out;
        // ...and the window the live engine cut its trade-id sets to, so this one cuts them alike.
        e.fill_window_days = snap.fill_window_days.unwrap_or(fill_window::WIDEST_WINDOW_DAYS);
        e.seed_fill_sets(snap);
        e.seen_liquidation_ids = snap.seen_liquidation_ids.iter().cloned().collect();
        e.closing_events_dropped_order_still_live = snap.dropped_terminal_on_live;
        e.equity_seed = snap.equity_seed;
        e.collect_applied_fills = snap.collect_applied_fills;
        e.now_ms = snap.now_ms;
        e.funding_clocks = super::funding::restored_clocks(&snap.funding_clocks);
        // A stored rate stamped in the future is not believed (`Account::clamp_future_rates`).
        e.account.clamp_future_rates(snap.now_ms);
        // A labelled account's key, or a stand-in's (`None` is `new`'s default account).
        (e.route_key, e.stand_in) = snap.account();
        // Re-seed the read-side `price_board` from the restored `Account.marks`. `PriceBoard` sits
        // OUTSIDE `EngineSnapshot` (the journal hash-fence), so a bare restore leaves it EMPTY and
        // `resolved_position_price` would return `Missing` for a symbol whose restored mark is
        // present, until the next tick. Pairs the two stores as `apply_snapshot` does, stamped with
        // the restored core clock; the board's dead-price guard drops a non-positive mark. Inert to
        // the determinism fence (the board is not serialized, marks are outside `state_hash`). The restored
        // account's own keys, in its order: the snapshot's words were read into them once, by `Account::restore`.
        let now_ms = e.now_ms;
        for (key, mark) in e.account.marks_iter() {
            e.price_board.set_mark(*key, *mark, now_ms);
        }
        // its positions, contract values and cells, restored: the valuation table catches up
        e.sync_valuation_slots();
        Ok(e)
    }

    /// Put a journaled engine's FOLDED state back onto THIS engine, which its mount already built
    /// (client, gate limits, route key, mode and every config-derived field stay this engine's) —
    /// the boot-restore half of a `Snapshot` (`vike_core::replay::restore_for_boot`, applied once at
    /// the core's assembly, never on the fold).
    ///
    /// Written, all in one call so they can never disagree: the account's folded money
    /// ([`crate::Account::restore_folded`]: positions, realized PnL, closed PnLs, balances and an
    /// `Authoritative` balance mode, funding, fees), the THREE fill-dedup sets (the account's
    /// bare-fill ledger with its fold days and its floor, the FSM's and the liquidation lane's — a
    /// position restored without its dedup would book a fill the venue re-delivers on connect a second
    /// time, and a dedup restored without its position would lose it), the gate's rate-window
    /// timestamps and `closing_events_dropped_order_still_live`, and the modify chains' rows
    /// ([`crate::EngineSnapshot::chain_members`]): the venue's first pass adopts a chain's live order with no lineage,
    /// and a cancel naming a member of its chain finds it by them (`super::order_chains`).
    ///
    /// ⚠ It does not look at [`crate::EngineSnapshot::tier`]: whether the snapshot is THIS account's
    /// book is the caller's question, asked before this call (`vike_core`'s `apply_restored_engines`
    /// refuses a snapshot whose stated tier is not this engine's).
    ///
    /// NOT written: the RISK LIMITS (settings and the run profile are their authority, decisions
    /// 0086 and 0111; a journaled ceiling is not a ceiling), `trading_state` (the caller applies it
    /// only when it is stricter), the route key, the tier, the native time release, the client, `reduce_only_on_close`,
    /// the DECLARED `extra_symbols`, `quote_asset`, `equity_seed`, the trade-id window (configuration: a read-back
    /// raised since is safe, the restored floor still refuses every re-delivery), the marks (market data) and
    /// the order registry (a journaled order is a CANDIDATE the venue's first reconcile pass
    /// confirms, decision 0120; a paper book's comes back through `vike_core`'s `rest_restored_orders`, never here,
    /// and an ended member of a modify chain rides the next `Snapshot` only as the core hands it back,
    /// [`Self::journal_snapshot_unsorted`]'s `ended`).
    ///
    /// The chain rows are keys in the table the snapshot was read in, which is this engine's (the host's: the boot
    /// reads the journal under it).
    pub fn restore_runtime_state(&mut self, snap: &crate::engine_snapshot::EngineSnapshot) {
        self.account.restore_folded(&snap.account);
        self.seed_fill_sets(snap);
        self.seen_liquidation_ids = snap.seen_liquidation_ids.iter().cloned().collect();
        self.gate.set_throttle_times(snap.gate_order_times.clone());
        self.closing_events_dropped_order_still_live = snap.dropped_terminal_on_live;
        self.chains = super::OrderChainMembers::from_rows(snap.chain_members.clone());
        // A paper engine's funding clocks: a settlement the venue rolled past while the node was down
        // is booked on the restored position at the first tick, and one already booked never again.
        self.funding_clocks = super::funding::restored_clocks(&snap.funding_clocks);
        self.restore_admitted_symbols(snap);
        // The rates it brought back are as old as the snapshot says, and a stamp the snapshot's own
        // clock had not reached is not believed (`Account::clamp_future_rates`).
        self.account.clamp_future_rates(snap.now_ms);
        // its positions and contract values, restored: the valuation table catches up
        self.sync_valuation_slots();
        // ...and a client that keeps a position of its own (the paper book) is told each restored one, as the gate
        // reads it, so its reduce-only law meets the position the engine holds (decision 0237's amendment)
        let venue = self.venue;
        let mut symbols: Vec<vike_marketdata::Symbol> = Vec::new();
        for (key, _) in self.account.positions.keys() {
            if key.venue == venue && !symbols.contains(&key.symbol) {
                symbols.push(key.symbol);
            }
        }
        for &symbol in &symbols {
            let size = self.gate_position_size_of_key(symbol);
            self.client.on_position(symbol, size);
        }
        // ...and held on the lot the restored grid states, wherever a fill can land: a position's symbol, the mount's,
        // every other it accepts and every journaled order's, whose book the boot rests again
        // (`vike_core`'s `rest_restored_orders`) and may fill several times in its first bar
        let mut lots = symbols;
        let orders = snap.registry.iter().map(|(_, o)| o.request.symbol);
        for symbol in std::iter::once(self.symbol).chain(self.extra_symbols.clone()).chain(orders) {
            if !lots.contains(&symbol) {
                lots.push(symbol);
            }
        }
        // ...and, for one quoted in another currency, at the rate the restored book holds for it
        // (`Self::state_quote_rate`: nothing for any other symbol)
        for symbol in lots {
            self.state_lot(symbol);
            self.state_quote_rate(symbol);
        }
    }

    /// Put back the symbols `Command::AdmitSymbol` admitted before the restart (decision 0173): their
    /// `extra_symbols` entry, their `on_demand` grid row, their contract value, their margin rate and their
    /// margin mode. Unlike a declared
    /// leg these are RUNTIME state (an operator traded the symbol), so a restart that kept the
    /// positions and dropped the symbol would hold a position the engine does not know it trades. The
    /// node re-admits each one with fresh facts right after the boot (`vike_tradehub::readmit`); this
    /// is what keeps the engine whole until that lands, and when the lookup fails. A declared leg's
    /// row is never overwritten, the cap holds, and nothing here is journaled (it IS the journal).
    fn restore_admitted_symbols(&mut self, snap: &crate::engine_snapshot::EngineSnapshot) {
        // The MOUNTED symbol's margin row, which an admission may have written (a spot mount on a
        // perp's leverage; `admit_symbol`'s mounted arm) and which the loop below never reaches: it
        // has no `on_demand` grid row. `from_snapshot` brings it back with the whole limits; without
        // this a boot restore margined a 1x spot mount at the engine-wide perp rate until the node's
        // re-admission landed, UNDER-stating the margin it needs. A row this mount already holds is
        // the mount's and wins, as it does for the admitted symbols below.
        let mounted = self.symbol;
        if let Some(initial_margin) = snap.limits.symbol_rows.initial_margin(mounted) {
            self.gate.limits.symbol_rows.set_initial_margin_if_absent(mounted, initial_margin);
        }
        // ...and the MOUNTED symbol's conversion rate, when the mount declared it foreign
        // (`Self::declare_mount_quote_currency`: a ledger that is not in the mount's money). The loop below
        // never reaches the mount, so without this a restored position on it is valued with no rate at
        // all until the node's first admission lands. The rate is as old as the snapshot (stale by the
        // window, so opening stays denied; the node renews it right after the boot), never invented:
        // a snapshot that holds none, or lists the mount under another currency, restores none.
        if let Some(fxs) = snap.account.fx.as_ref() {
            self.account.restore_declared_rate(fxs, self.symbol);
        }
        for (key, row) in snap.limits.symbol_rows.grids() {
            let symbol = key.as_str();
            if !row.on_demand || key == mounted {
                continue;
            }
            if !self.accepts_symbol_key(key) && self.extra_symbols.len() >= crate::MAX_EXTRA_SYMBOLS
            {
                continue;
            }
            let value = snap
                .account
                .inverse
                .iter()
                .find(|(s, _)| *s == key)
                .map(|(_, v)| vike_model::ContractValue::inverse(*v))
                .or_else(|| {
                    snap.account
                        .mult
                        .iter()
                        .find(|(s, _)| *s == key)
                        .map(|(_, v)| vike_model::ContractValue::linear(*v))
                });
            // A symbol quoted in a foreign currency comes back through the fx book: the snapshot
            // holds its BASE value and its currency's rate, and the account rebuilds the effective
            // value from them (the node then re-admits it with a fresh rate; until that lands the
            // restored rate is as old as the snapshot, so an opening order is refused and a reduce
            // is not). One the snapshot holds no rate for (a hand-edited snapshot only) is NOT
            // accepted at all: its fills are dropped as an unadmitted symbol's are, because folding
            // them at the symbol's own unit is the par valuation a restore must never produce.
            let foreign = match snap.account.fx.as_ref() {
                None => false,
                Some(fxs) => {
                    let base = value.unwrap_or_else(|| self.account.contract_value_default());
                    match self.account.restore_fx_symbol(fxs, key, base) {
                        crate::account::FxRestore::NotForeign => false,
                        crate::account::FxRestore::Restored => true,
                        crate::account::FxRestore::Unusable => continue,
                    }
                }
            };
            if !self.accepts_symbol_key(key) {
                self.push_extra_symbol(key);
            }
            if self.gate.limits.symbol_rows.grid(key).is_none_or(|g| g.on_demand) {
                self.gate.limits.symbol_rows.set_grid(key, row);
                // ...and the margin rate the admission stated for it (its `initial_margin_by_symbol` row), which
                // is runtime state like the grid row and is guarded like it: a restart that dropped
                // it would margin a 1x spot symbol at the engine-wide perp rate until the node's
                // re-admission landed, and a row the mount already holds is the mount's.
                if let Some(initial_margin) = snap.limits.symbol_rows.initial_margin(key) {
                    self.gate.limits.symbol_rows.set_initial_margin_if_absent(key, initial_margin);
                }
                // ...and the margin MODE it stated (decision 0218): the next position opened from flat
                // on an isolated-only coin must be born isolated even if the re-admission fails.
                if let Some((_, mode)) =
                    snap.account.admitted_margin_modes.iter().find(|(s, _)| *s == key)
                {
                    self.account.admit_margin_mode(symbol, Some(*mode));
                }
            }
            if !foreign && let Some(value) = value {
                self.account.admit_contract_value(symbol, value);
            }
        }
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod snapshot_tests;
