//! **What the restore says** (the boot restore's engines, owners, arms and paper books, a reconcile pass's restored
//! orders, a late join's book): [`NoteCoreRestore`], each line a runtime note (`CoreThread::say`), its ring line the
//! catalog id's word and its twin the id and typed params; a screen puts the words back
//! (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`). A phrase several lines share, or one that would put a
//! line past `vike_errors::MAX_PARAMS`, is a sub-note of its own, held as one field (`error_enum!`'s "A sentence of
//! more than MAX_PARAMS holes nests a sub-note"). Every template is the line's old words, byte for byte, pinned per
//! variant by `crates/vike-core/src/runtime/tests/notes/notes_render_back.rs`.
//!
//! A boot note is said once the core exists: until then it waits in a list as a [`PendingNote`]
//! (`assemble_core`'s boot notes, a late join's, `CoreConfig::restore_notes`). The ring and its twins are in no
//! journal record, `Snapshot` or state hash (`crates/vike-journal/src/format.rs`).

use super::*;
use vike_errors::List;
use vike_marketdata::Symbol;
use vike_model::{AccountTier, Asset, Venue};

vike_errors::error_enum! {
    /// **The ids a restore note lists**: the first `NOTE_SAMPLE` (`boot_restore.rs`), then how many more.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRestoreSample with ids NoteCoreRestoreSampleId {
        /// Every id.
        Listed { names: List } => "core.restore.sample.listed": "{names}",
        /// The first ids, and `more` left out.
        ListedMore { names: List, more: usize } => "core.restore.sample.more": "{names} ({more} more)",
    }
}

vike_errors::error_enum! {
    /// What a book refused for its tier held besides its positions ([`NoteCoreRestore::TierSkipped`]).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRestoreBook with ids NoteCoreRestoreBookId {
        /// Its resting orders, money and fill ids.
        Book { resting: usize, balance: f64, realized_pnl: f64, fees: f64, fill_ids: usize } => "core.restore.book":
            "{resting} resting order(s), balance {balance}, realized PnL {realized_pnl}, commissions {fees}, {fill_ids} fill \
             id(s)",
    }
}

vike_errors::error_enum! {
    /// The journal `Snapshot` a refused book came from.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRestoreSeq with ids NoteCoreRestoreSeqId {
        /// Its sequence.
        Seq { seq: u64 } => "core.restore.snap_seq": "{seq}",
        /// The restore named no `Snapshot`.
        Unknown => "core.restore.snap_seq_unknown": "unknown",
    }
}

vike_errors::error_enum! {
    /// Where a book refused for its tier was saved (`crates/vike-journal/src/refused_book.rs`'s `save_refused_book`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRestoreKept with ids NoteCoreRestoreKeptId {
        /// Saved to `path`.
        Saved { path: String } => "core.restore.kept.saved": " The refused book is saved to {path}.",
        /// Not saved, for `why` (the filesystem's own words).
        NotSaved { why: String } => "core.restore.kept.not_saved": " The refused book could NOT be saved ({why}).",
    }
}

vike_errors::error_enum! {
    /// **Why a journaled engine `key` is not restored** (`boot_restore.rs`'s `RestoredOnto::Skipped`, `skip_snapshot`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRestoreSkip with ids NoteCoreRestoreSkipId {
        /// The engine that carries its key trades another venue.
        OtherVenue { key: String, venue: Venue } => "core.restore.skip.other_venue":
            "{key}: the journaled engine is venue `{venue}`",
        /// It has no route key and another market than the engine's.
        OtherMarket { key: String, symbol: Symbol, quote: Asset, engine_symbol: Symbol, engine_quote: Asset }
            => "core.restore.skip.other_market":
            "{key}: the journaled engine has no route key and its market {symbol}/{quote} is not this engine's \
             {engine_symbol}/{engine_quote}",
        /// `carriers` journaled engines carry its key.
        SharedKey { key: String, carriers: usize } => "core.restore.skip.shared_key":
            "{key}: {carriers} journaled engines carry that route key (a journal written before v17 records no \
             account), so none of them is applied",
        /// No engine of this core has its key.
        NoEngine { key: String } => "core.restore.skip.no_engine": "{key}: this core runs no engine with that route key",
    }
}

vike_errors::error_enum! {
    /// What a SKIPPED journaled engine's book held that was not restored (`boot_restore.rs`'s `dropped_book`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRestoreDropped with ids NoteCoreRestoreDroppedId {
        /// Its `positions` open positions (`listed`), resting orders and money.
        Dropped {
            positions: usize,
            listed: NoteCoreRestoreSample,
            resting: usize,
            balance: f64,
            realized_pnl: f64,
            fees: f64,
        } => "core.restore.dropped":
            "; its journaled book was NOT restored and held {positions} open position(s) [{listed}] and {resting} \
             resting order(s) (balance {balance}, realized PnL {realized_pnl}, commissions {fees}): check the venue for them",
    }
}

vike_errors::error_enum! {
    /// The restore's notes, each with its catalog id (the module doc). `key` is a journaled engine's route word (the
    /// journal's text, `EngineSnapshot::route_word`); a state is its variant's name, as the journal writes it.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRestore with ids NoteCoreRestoreId {
        /// Restored orders that rest again in their paper book.
        PaperBookKept { count: usize, orders: NoteCoreRestoreSample } => "core.restore.paper_book.kept":
            "RESTORE PAPER BOOK: {count} restored order(s) rest again in their paper book: {orders}",
        /// Restored orders of a paper book no journal held: gone at boot.
        PaperBookGone { count: usize, orders: NoteCoreRestoreSample } => "core.restore.paper_book.gone":
            "RESTORE PAPER BOOK: {count} restored order(s) were on a paper book and no journal held them — reported \
             gone at boot: {orders}",
        /// Operator's orders that wait for the first reconcile pass.
        OperatorOrdersWait { count: usize, orders: NoteCoreRestoreSample } => "core.restore.operator_orders.wait":
            "RESTORE OPERATOR ORDERS: {count} resting order(s) no mount minted (protective stops, limits) wait for \
             the first reconcile pass to adopt them: {orders}",
        /// Restored orders of mount `mount`, which is not mounted.
        OwnersHeld { mount: MountId, count: usize } => "core.restore.owners.held":
            "ORDER OWNERS HELD: mount `{mount}` is not mounted — {count} resting order(s) wait for a mount of that id; \
             until one lands their fills reach no mount's ledger",
        /// [`Self::OwnersHeld`], its ledger waiting too.
        OwnersHeldLedger { mount: MountId, count: usize } => "core.restore.owners.held_ledger":
            "ORDER OWNERS HELD: mount `{mount}` is not mounted — {count} resting order(s) and its ledger wait for a \
             mount of that id; until one lands their fills reach no mount's ledger",
        /// A move of `old` a restart cut, which waited for its account to run, is dropped: `mount` was unmounted.
        ModifyDropped { mount: MountId, old: OrderClientId } => "core.restore.modify.dropped":
            "RESTORE MODIFY DROPPED: the move of {old} a restart cut waited for its account, and mount `{mount}` was \
             unmounted: nothing is placed; check the open orders: if {old} still rests it is unchanged",
        /// The ownership file and the journal name different mounts: the file's owner is kept.
        OwnerConflict { count: usize, conflicts: NoteCoreRestoreSample } => "core.restore.owners.conflict":
            "RESTORE OWNER CONFLICT: the ownership file and the journal name different mounts for {count} order(s); \
             the FILE's owner is kept: {conflicts}",
        /// Operator's orders the journal names that no book here adopts.
        OperatorOrdersDeclined { count: usize, orders: NoteCoreRestoreSample }
            => "core.restore.operator_orders.declined":
            "RESTORE OPERATOR ORDERS NOT ADOPTED: {count} resting order(s) no mount minted stay unknown to the engine \
             (an operator's order is adopted on a demo or live book of a venue whose order restore is open, and \
             nowhere else): {orders}",
        /// Owners the ownership file did not know, from the journal.
        OwnersFromJournal { count: usize, orders: NoteCoreRestoreSample } => "core.restore.owners.from_journal":
            "RESTORE OWNERS FROM THE JOURNAL: the ownership file did not know {count} resting order(s): {orders}",
        /// The ownership file is unreadable: owners from the journal only.
        OwnersFileUnreadable { count: usize, orders: NoteCoreRestoreSample }
            => "core.restore.owners.file_unreadable":
            "ORDER OWNERS UNREADABLE — ownership comes from the journal only, for {count} resting order(s): {orders}",
        /// No ownership file is configured: owners from the journal.
        OwnersNoFile { count: usize, orders: NoteCoreRestoreSample } => "core.restore.owners.no_file":
            "RESTORE OWNERS FROM THE JOURNAL: no ownership file is configured, for {count} resting order(s): {orders}",
        /// A FLAT book of another tier is not restored.
        TierSkipped {
            key: String,
            journaled: AccountTier,
            running: AccountTier,
            book: NoteCoreRestoreBook,
            seq: NoteCoreRestoreSeq,
        } => "core.restore.tier.skipped":
            "RESTORE ENGINE SKIPPED {key}: the journaled engine ran at tier `{journaled}` and this engine runs at tier \
             `{running}`, so its state was NOT restored; it held no open position ({book}; journal snap seq {seq}).",
        /// [`Self::TierSkipped`] of a book that held resting orders: saved or not (`kept`).
        TierSkippedKept {
            key: String,
            journaled: AccountTier,
            running: AccountTier,
            book: NoteCoreRestoreBook,
            seq: NoteCoreRestoreSeq,
            kept: NoteCoreRestoreKept,
        } => "core.restore.tier.skipped_kept":
            "RESTORE ENGINE SKIPPED {key}: the journaled engine ran at tier `{journaled}` and this engine runs at tier \
             `{running}`, so its state was NOT restored; it held no open position ({book}; journal snap seq \
             {seq}).{kept}",
        /// A book of another tier that held `positions` open positions (`listed`): not restored, saved or not, and
        /// the engine comes up HALTED.
        TierRefused {
            key: String,
            journaled: AccountTier,
            running: AccountTier,
            positions: usize,
            listed: NoteCoreRestoreSample,
            book: NoteCoreRestoreBook,
            seq: NoteCoreRestoreSeq,
            kept: NoteCoreRestoreKept,
        } => "core.restore.tier.refused":
            "RESTORE ENGINE SKIPPED {key}: TIER MISMATCH. The journaled engine ran at tier `{journaled}` and this \
             engine runs at tier `{running}`, so none of its state was restored: {positions} open position(s) \
             [{listed}], {book}; journal snap seq {seq}. Those positions belong to the `{journaled}` account, not to \
             this one.{kept} This engine starts with an EMPTY book and is HALTED until an operator resumes it \
             (SetTradingState; `vike-trader trade account resume <book>` resumes this one engine and no other, unless \
             every engine of the node came up halted, which reads as a node-wide halt that only `trade resume` \
             lifts)",
        /// The journaled trading state `restored` is stricter than the boot's `booted`, so it is kept.
        TradingStateCarried { key: String, restored: &'static str, booted: &'static str }
            => "core.restore.trading_state_carried":
            "RESTORE TRADING STATE {key}: {restored} restored from the journal (this boot said {booted}); only a \
             SetTradingState command loosens it",
        /// A journaled engine not restored, for `why`.
        EngineSkipped { why: NoteCoreRestoreSkip } => "core.restore.engine.skipped": "RESTORE ENGINE SKIPPED {why}",
        /// [`Self::EngineSkipped`], its book holding what is `dropped`.
        EngineSkippedHeld { why: NoteCoreRestoreSkip, dropped: NoteCoreRestoreDropped }
            => "core.restore.engine.skipped_held":
            "RESTORE ENGINE SKIPPED {why}{dropped}",
        /// The ledgers of mounts that trade a tier-refused engine are not restored.
        MountLedgerDropped { count: usize, mounts: NoteCoreRestoreSample } => "core.restore.mount_ledger_dropped":
            "RESTORE MOUNT LEDGER DROPPED: {count} mount(s) trade an engine whose journaled state was refused for its \
             tier, so their journaled position, PnL and commission ledgers are not restored either: {mounts}",
        /// The account state of `applied` of `engines` journaled engines is back.
        EnginesRestored { applied: usize, engines: usize } => "core.restore.engines_restored":
            "journal restore: account state (positions, PnL, commissions, balances, fill dedup) put back on {applied} of \
             {engines} journaled engine(s)",
        /// Core-held reduce-only stops re-armed, held until their account's first pass.
        StopsRearmed { count: usize } => "core.restore.arms.stops_rearmed":
            "RESTORE: {count} core-held reduce-only stop(s) re-armed from the journal. They protect ONLY while this \
             node runs, and each is HELD until its account's first reconcile pass has landed (or the hold lapses): a \
             price that crosses one while it is held fires it the moment the hold ends, at whatever the price is \
             then.",
        /// Core-held stops no account here can judge: not re-armed.
        StopsUnplaced { count: usize, arms: NoteCoreRestoreSample } => "core.restore.arms.stops_unplaced":
            "RESTORE ARMS DROPPED: {count} core-held reduce-only stop(s) name no account this core can judge a \
             position against, so they are NOT re-armed (re-arm them): {arms}",
        /// Arms of an account this core runs no engine for: their fire takes the payload route.
        ArmsUnrouted { count: usize, arms: NoteCoreRestoreSample } => "core.restore.arms.unrouted":
            "RESTORE ARMS UNROUTED: {count} restored arm(s) name an account this core runs no engine for; their fire \
             takes the payload route: {arms}",
        /// Arms on a tier-refused engine: not re-armed.
        ArmsOtherTier { count: usize, arms: NoteCoreRestoreSample } => "core.restore.arms.other_tier":
            "RESTORE ARMS DROPPED: {count} armed conditional(s) of the journal sit on an engine whose snapshot was \
             another tier's book, so they are NOT re-armed (a fire would place an order on an account they were \
             never armed on): {arms}",
        /// `venue`'s order restore is off: its restored orders stay unconfirmed. `venue` is the entry's word (a line
        /// this build cannot read names one no `Venue` holds).
        OrderRestoreOff { venue: String, count: usize } => "core.restore.order_restore_off":
            "ORDER RESTORE OFF for {venue}: {count} restored order(s) stay unconfirmed — no pass will adopt or retire \
             them: this venue's order restore is off in the restore table, or the operator refused reconcile",
        /// A pass could not prove these restored orders gone.
        Unproven { venue: Venue, account: AccountRef, count: usize, quiet: u32, orders: NoteCoreRestoreSample }
            => "core.restore.pass.unproven":
            "RESTORE {venue} [account {account}]: UNPROVEN {count} order(s) the venue's report does not list, and \
             silence alone proves nothing: not adopted, not declared gone, no mount told, kept in the ownership file \
             until the venue reports them closed, a fill of them appears (by order client id or venue order id), or \
             they stay absent for {quiet} quiet passes (a trigger order only where the client lists trigger orders): \
             {orders}",
        /// Operator's orders the venue reports ended: forgotten.
        OperatorOrdersEnded { venue: Venue, count: usize, orders: NoteCoreRestoreSample }
            => "core.restore.pass.operator_orders_ended":
            "RESTORE {venue}: {count} operator order(s) the venue reports ended, forgotten: {orders}",
        /// Operator's orders of a paper engine: not adopted.
        OperatorOrdersOnPaper { venue: Venue, count: usize, orders: NoteCoreRestoreSample }
            => "core.restore.pass.operator_orders_on_paper":
            "RESTORE {venue}: {count} operator order(s) NOT adopted (an operator's order is adopted on a demo or live \
             engine only): {orders}",
        /// Operator's stops of a client that lists no trigger orders: not adopted.
        OperatorOrdersUnlisted { venue: Venue, count: usize, orders: NoteCoreRestoreSample }
            => "core.restore.pass.operator_orders_unlisted":
            "RESTORE {venue}: {count} operator order(s) NOT adopted (this venue's client does not list trigger \
             orders): {orders}",
        /// Restored orders on admitted symbols the reconcile client was not told about: held.
        HeldUnread {
            venue: Venue,
            account: AccountRef,
            count: usize,
            symbols: List,
            orders: NoteCoreRestoreSample,
        } => "core.restore.pass.held_unread":
            "RESTORE {venue} [account {account}]: HELD {count} order(s) on admitted symbol(s) {symbols} the reconcile \
             client was not told about: not adopted, not declared gone, judged by the first pass whose client has \
             been told: {orders}",
        /// What a pass did with the restored orders.
        PassApplied {
            venue: Venue,
            account: AccountRef,
            adopted: u64,
            told: u64,
            gone: u64,
            gone_unmounted: u64,
            filled: u64,
            orders: NoteCoreRestoreSample,
        } => "core.restore.pass.applied":
            "RESTORE {venue} [account {account}]: adopted {adopted} (mounts told {told}), gone {gone} \
             ({gone_unmounted} of unmounted mounts, no mount told), filled while down {filled}: {orders}",
        /// The composition root's restore steps are over another client type: the books are restored without them.
        StepsRefused => "core.restore.steps_refused":
            "RESTORE STEPS REFUSED: the composition root's restore steps are not a function over this core's \
             engines, so the journaled books are restored without them",
        /// The book of account `key`, which does not run, is held for its start.
        EngineAwaitsAccount { key: AccountRef, positions: usize, balance: f64, realized_pnl: f64, arms: usize }
            => "core.restore.join.awaits_account":
            "RESTORE ENGINE AWAITS ITS ACCOUNT {key}: the account does not run, so its journaled book ({positions} \
             position(s), balance {balance}, realized PnL {realized_pnl}) and {arms} armed conditional(s) are kept \
             and restored when it starts",
        /// The book held for account `key` is put back on its engine as it joins.
        RestoredOnJoin { key: AccountRef, positions: usize, balance: f64, realized_pnl: f64 }
            => "core.restore.join.restored":
            "RESTORE ON JOIN {key}: the journaled book the boot held for this account is put back on its engine \
             ({positions} position(s), balance {balance}, realized PnL {realized_pnl}), as the boot would have",
    }
}

impl From<NoteCoreRestore> for PendingNote {
    fn from(note: NoteCoreRestore) -> Self {
        PendingNote::Said { word: note.id().word(), code: note.error_code() }
    }
}

/// A trading state as a restore note names it: its variant's name, as the journal and the snapshot write it.
pub(crate) fn state_name(state: TradingState) -> &'static str {
    match state {
        TradingState::Active => "Active",
        TradingState::Reducing => "Reducing",
        TradingState::Halted => "Halted",
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Say one [`NoteCoreRestore`] (`CoreThread::say`).
    #[cold]
    #[inline(never)]
    pub(crate) fn say_restore(&mut self, note: NoteCoreRestore) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }
}
