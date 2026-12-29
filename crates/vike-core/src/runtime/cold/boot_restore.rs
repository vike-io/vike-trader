//! The ASSEMBLY half of the boot restore (decision 0127): what `assemble_core` does, once, with the journal's answer
//! (`crate::replay::restore_for_boot`, put on `CoreConfig` by `RestoreReport::apply_to`), never on the fold.
//!
//! Before the struct literal:
//! - [`merge_journal_owners`], ALWAYS applied: the ownership FILE decides who owns an order; a `journal_orders`
//!   candidate only adds an order the file does not know and the facts its line lacks, and a disagreement keeps the
//!   file's owner and is noted (the precedence is that function's doc). `assemble_core` itself takes a journal
//!   `mount_attribution` ledger only for a mount the file holds none for.
//! - [`apply_restored_engines`]: each journaled engine's account state goes back onto the live engine with the SAME
//!   route key, or onto none (`Engine::restore_runtime_state`): a trading state only when stricter, never the
//!   limits. Unless `restore_orders_off`, its resting orders are handed back to its client
//!   ([`rest_restored_orders`], in [`restore_onto`]), and only a paper book rests them.
//!
//! After it:
//! - [`CoreThread::restore_arm_routes`]: a restored arm gets its engine and its owning mount back.
//! - [`CoreThread::tell_lost_held_exits`]: a held exit a broken journal lost is a terminal reject its mount hears,
//!   so it does not vanish in silence.
//! - [`CoreThread::restored_paper_orders_gone_at_boot`]: a restored order on a PAPER book that the journal handed
//!   back to it is adopted and its mount hears `Accepted`; one no journal held is gone.
//! - [`CoreThread::note_gated_restores`]: one note per venue whose restored orders will wait, because
//!   `CoreConfig::restore_venue_gate` keeps that venue's adoption off (the table, or a refused reconcile: no pass
//!   will come).
//!
//! Every step is bounded by what the restore handed in (restored orders, arms, engines). At assembly it runs before
//! the first message is folded; a late join (`late_join.rs`), an account start (`account_change.rs`) and a mount
//! added at run time (`mount/mount_runtime.rs`) reach some of it again, once per command. None of it is on the
//! latency-gated path.
//!
//! **Skips** ([`apply_restored_engines`]'s doc lists them). A journaled engine the restore cannot place is a
//! `RESTORE ENGINE SKIPPED` note: a WARN over a flat book, an ERROR naming them over an open position or a live
//! resting order (`dropped_book`). EVERY skip that has an engine to give it to carries the journaled trading state to
//! that engine when it is stricter (`skip_snapshot`, `carry_trading_state`; with duplicate carriers the engine ends
//! at the strictest), so a halted account whose label or market moved does not come up active.
//!
//! **A stopped primary's tombstone is skipped BY DESIGN**, said at INFO (the same text, still pushed to the ring).
//! `CoreThread::write_snap` journals a primary that a newer engine of the same account replaced (an `account.active`
//! off/on cycle) as a STAND-IN of its account (`vike_execution::EngineSnapshot::stand_in`, journal format 40; an
//! older record holds its route key's word plus `crates/vike-execution/src/engine_snapshot.rs`'s
//! `RETIRED_ROUTE_KEY_SUFFIX`, read into the same pair), because the restore keys engines by route key and two
//! carriers would apply neither. A replay core reads it back a stand-in (`vike_execution::Engine::stand_in`, through
//! `EngineSnapshot::account`); the notes name it by that older word (`EngineSnapshot::route_word`). `vike-tradehub`'s
//! boot re-admission (`readmit::targets`, which takes the same stand-in flag) lists no target for it, at INFO.
//!
//! **The tier refusal.** A snapshot that STATES a tier other than the engine's is not restored (`refuse_other_tier`,
//! the rule's doc; the operator's view, the saved book under `refused-books/` and what is not covered:
//! `docs/ops/reconcile-on-restart.md`'s "A journal book of another tier is refused"). Over an open position it is an
//! ERROR and the engine comes up HALTED; otherwise it is a WARN (resting orders alone: one that names where the book
//! was saved) and the snapshot's journaled trading state is still carried when it is STRICTER
//! (`carry_trading_state`). Who lifts the halt: `vike-trader trade account resume <account>`
//! (`Command::SetAccountTradingState`, `crates/vike-core/src/runtime/cold/liveness.rs`'s module doc) resumes
//! THAT engine alone; the node-wide `SetTradingState` also un-halts every other engine restored Halted or Reducing;
//! `ResumeVenue` lifts every `Halted` engine of its venue when it holds no overlay for it
//! (`crates/vike-execution/src/link_deadman.rs`'s module doc). ⚠ When EVERY engine of the node came up halted the
//! restore reads it as a node-wide halt (`crates/vike-core/src/runtime/cold/assemble.rs`'s `restored_node_floor`)
//! and the account-scoped word is clamped: only the node-wide `resume` lifts it.
//!
//! The same refusal drops that engine's mount ledgers (`forget_refused_mount_ledgers`) and disarms its restored
//! conditionals (`restore_arm_routes(.., tier_refused)`), and the LIVE core writes ONE `Snapshot` right after it
//! (`assemble_core`, after the boot notes and before its position snapshot). Residuals in code: held OTO legs
//! (`Snapshot.contingencies`) and `gateway_cursors` are not tier-filtered, and ledgers parked for a mount not mounted
//! yet (`pending_owners`) are untouched.

use super::restore_notes::state_name;
use super::*;
use crate::replay::OrderOwnerCandidate;
use vike_execution::EngineSnapshot;
use vike_execution::order_owners::{OrderOwnerEntry, OrderOwnerRecord, OrderOwnersHook};
use vike_journal::fold::tail::RestoreLostHeldExit;
use vike_model::OrderEventKind;
use vike_model::accounts::account_keys::AccountLabel;

/// One restored arm's routing facts, as `assemble_core`'s book re-seed read them off the `Snapshot`.
pub(in crate::runtime) struct RestoreArmRoute {
    /// The key its book holds it under (the journal's, read into the core's table): what the boot's owners name.
    pub(in crate::runtime) arm: OrderIdKey,
    /// The venue of the book the arm sits in.
    pub(in crate::runtime) venue: vike_model::Venue,
    /// `JournalSnapshotOrderEmulationArm::route_key` (journal v17).
    pub(in crate::runtime) route_key: Option<AccountRef>,
    /// `OrderEmulationRecord::reduce_only`: an operator's core-held reduce-only stop.
    pub(in crate::runtime) reduce_only: bool,
    /// `OrderEmulationRecord::order_client_id`: the operator's explicit id beside the arm id.
    pub(in crate::runtime) order_client_id: Option<OrderIdKey>,
}

/// How many order client ids a restore note lists (the boot notes here, the pass note in `restore.rs` and the
/// booked-own-fills note in `reconcile.rs`); the rest are counted.
pub(in crate::runtime) const NOTE_SAMPLE: usize = 8;

/// `items` listed for a note: the first [`NOTE_SAMPLE`], then how many more (its words: the first joined by `, `, then
/// `(N more)`).
/// How often: once per restore note that lists items (the boot restore, a late join, a reconcile pass's order restore);
/// never on the fold.
pub(in crate::runtime) fn sample<T: AsRef<str>>(items: &[T]) -> NoteCoreRestoreSample {
    let names = vike_errors::List::texts(items.iter().take(NOTE_SAMPLE).map(AsRef::as_ref));
    sampled(names, items.len())
}

/// [`sample`] of typed items, each a sub-note ([`NoteCoreItem`]).
/// How often: once per restore note that lists typed items (the boot restore, a late join); never on the fold.
fn sample_items(items: &[NoteCoreItem]) -> NoteCoreRestoreSample {
    let names = NoteCoreItem::list(items.iter().take(NOTE_SAMPLE).cloned().collect());
    sampled(names, items.len())
}

/// The sample that lists `names`, the first [`NOTE_SAMPLE`] of `len` items.
/// How often: once per sample a restore note lists; never on the fold.
fn sampled(names: vike_errors::List, len: usize) -> NoteCoreRestoreSample {
    match len.saturating_sub(NOTE_SAMPLE) {
        0 => NoteCoreRestoreSample::Listed { names },
        more => NoteCoreRestoreSample::ListedMore { names, more },
    }
}

/// The boot restore's ORDER half, beside `Engine::restore_runtime_state` (decision 0127's amendment of 2026-12-09):
/// `rest` (the engine's client, `vike_execution::ExecutionClient::rest_restored`) is offered each RESTING order of
/// `snap`'s registry that `registry` does not hold, with its symbol's journaled mark and the highest `n` of its
/// `paper-<order>-<n>` fill ids the snapshot's fill ledgers hold (so a paper book counting its fills from zero again
/// mints none the restored ledgers would refuse as already folded), and `registry` takes back, whole, every one it
/// rests. A venue client rests none, so its registry stays empty for its first pass to fill (decision 0120); a paper
/// book, whose book died with the process and which no pass will ever judge, rests them. Returns how many.
///
/// Plain functions here, built once in this crate: a generic method is compiled in every crate that names a core and
/// moves how it compiles the fold, and a body in `vike_execution` moved how that crate compiles its own hot code
/// (F0: `RiskGate::judged`, `crates/vike-core/CLAUDE.md`'s rule on codegen units).
/// How often: once per journaled engine restored onto its live engine (the boot restore, a late join); never on the
/// fold.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn rest_restored_orders(
    registry: &mut vike_execution::execution_engine::OrderRegistryOrders,
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    snap: &EngineSnapshot,
    rest: &mut dyn FnMut(&vike_model::OrderRecord, Option<f64>, u64) -> bool,
) -> usize {
    let mut n = 0;
    for (name, order) in &snap.registry {
        // the record's own key, read in the table the journal was read under, which the registry shares: the row's
        // text is that key's (`crates/vike-core/src/replay/refold.rs`'s `registry_rows` reads the rows alike)
        let key = order.request.order_client_id;
        debug_assert_eq!(sessions.render(key), *name, "a registry row is its record's id");
        if !order.status.is_modifiable() || registry.contains_key(&key) {
            continue;
        }
        // a paper fill id of this order (`vike_model::events::TradeId::paper`): its order's key and its count, read in
        // the table the journal was read under, which the registry shares
        let last_fill_n = (snap.seen_trade_ids.iter().chain(&snap.fsm_only_trade_ids))
            .filter_map(|id| id.paper_parts().and_then(|(order, n)| (order == key).then_some(n)))
            .max()
            .unwrap_or(0);
        let order = order.clone();
        let request = &order.request;
        let mark = snap.account.marks.iter().find_map(|((venue, symbol), px)| {
            (*symbol == request.symbol && *venue == request.venue).then_some(*px)
        });
        if rest(&order, mark, last_fill_n) {
            registry.insert(key, order);
            n += 1;
        }
    }
    n
}

/// What a restored paper order's mount hears when it is settled, by the status its book's record has (`None`: no
/// record): `Accepted` while the book rests it; the book's end of it when it ended first (`Filled`, `Expired`; a
/// liquidation's `Canceled` by its margin; any other end a `Canceled` by the venue, since a record keeps no cause);
/// `Canceled` for [`vike_model::events::CancelCause::PaperLostAtRestart`] when no journaled registry held it.
/// How often: once per restored paper order settled (at assembly, a late join, a mount added at run time); never on the
/// fold.
#[cold]
#[inline(never)]
fn paper_restore_word(status: Option<vike_model::OrderStatus>) -> OrderEventKind {
    use vike_model::OrderStatus;
    use vike_model::events::CancelCause;
    let canceled = |cause| OrderEventKind::Canceled { cause, error: None };
    match status {
        None => canceled(CancelCause::PaperLostAtRestart),
        // live, not merely not terminal: a liquidation is no terminal status yet ends the order
        Some(status) if status.is_live() => OrderEventKind::Accepted,
        Some(OrderStatus::Filled) => OrderEventKind::Filled,
        Some(OrderStatus::Expired) => OrderEventKind::Expired,
        Some(OrderStatus::Liquidated) => canceled(CancelCause::Margin),
        Some(_) => canceled(CancelCause::Venue),
    }
}

/// The boot note naming the restored orders that rest again in their paper book.
/// How often: once per settlement of restored paper orders that left some resting; never on the fold.
#[cold]
#[inline(never)]
fn paper_kept_note(kept: &[OrderClientId]) -> NoteCoreRestore {
    NoteCoreRestore::PaperBookKept { count: kept.len(), orders: sample(kept) }
}

/// Push a boot note and log it once at WARN, in its words — a restore fact an operator must see in the trace
/// as well as on the ring.
/// How often: once per boot-restore fact an operator must see; never on the fold.
fn warn_note(notes: &mut Vec<PendingNote>, note: NoteCoreRestore) {
    tracing::warn!(target: "vike_core::core", "{note}");
    notes.push(note.into());
}

/// The operator's trace of ownership that found no mount: one note per mount id, in id order. The
/// pseudo owner of an operator's order ([`MountId::PROTECTIVE_STOP`]) is no mount that will ever land, so
/// its note says what waits for what instead of promising a mount. A row's orders are the store's entries of its mount
/// not judged yet (`store`: `CoreCold::restored_orders`), in the store's order.
/// How often: once per core, at assembly; never on the fold.
pub(in crate::runtime) fn pending_owner_notes(
    pending: &MountTable<OrderOwnerPending>,
    store: &vike_execution::OrderKeyEntries<(OrderOwnerEntry, OrderStageRestore)>,
) -> Vec<NoteCoreRestore> {
    // the lines in the ids' TEXT order, the one place their order is read
    let mut held: Vec<(MountId, &OrderOwnerPending)> = pending.iter().collect();
    held.sort_unstable_by(|a, b| a.0.name().cmp(b.0.name()));
    held.into_iter()
        .map(|(id, p)| {
            let order_client_ids: Vec<OrderClientId> = (store.values())
                .filter(|(o, s)| o.mount_id == id && s.matched() == RARE_RESTORED_ORDERS)
                .map(|(o, _)| o.order_client_id.clone())
                .collect();
            if id == MountId::PROTECTIVE_STOP {
                let (count, orders) = (order_client_ids.len(), sample(&order_client_ids));
                return NoteCoreRestore::OperatorOrdersWait { count, orders };
            }
            let count = order_client_ids.len();
            if p.ledger.is_some() {
                NoteCoreRestore::OwnersHeldLedger { mount: id, count }
            } else {
                NoteCoreRestore::OwnersHeld { mount: id, count }
            }
        })
        .collect()
}

/// THE OWNERSHIP PRECEDENCE (decision 0127, amending 0113's verdict 4): the ownership file's entries (`file`, as
/// loaded) are the answer. A journal candidate SUPPLEMENTS the file's entry for its order client id with the facts
/// the file did not record (venue, symbol and account when the line carried none; the kind and flags an older line
/// lacks), and the price, the trigger price and the remaining quantity the JOURNAL knows WIN over the line's
/// mint-time ones (a modify or a fill moves the order after the line is written; the file's are the fallback). When
/// the file does not know the order client id at all, the candidate becomes an entry of its own, recorded into the
/// file (`OrderOwnerRecord::Own`) so the next boot knows it without the journal. A journal owner that DISAGREES with
/// the file's keeps the file's, and is noted `RESTORE OWNER CONFLICT`. A file that could not be used (`file_usable`
/// false, its error already logged by the hook's `start`) makes every journal candidate journal-only, and that
/// is said once.
///
/// **By KEY** (decision 0317): the file's entries come keyed by the hook's start and a candidate is its key, both in
/// the core's one table (`sessions`), so an entry and a candidate of one order meet by key, and a text is only
/// rendered here (a candidate's entry and the notes).
///
/// **An operator's order is adopted on a `demo` or `live` book only** (decision 0192 verdict 6, as amended
/// 2026-11-01). A candidate under the pseudo mount ([`MountId::PROTECTIVE_STOP`]) is a stop or a limit no mount
/// minted; adopting it puts it in an engine registry, where a registry-driven cancel (the link dead-man,
/// `enter_safe_state`, a `MarketExit`) reaches it as it reached the order before the restart. The candidate of a
/// book whose snapshot stated no tier or `paper`, or of a venue whose order restore is closed (`restore_venue_gate`:
/// an order that no pass will ever adopt must not be announced as waiting for one), is not filed at all: it stays
/// what it was, an unknown order at the venue, and one WARN note says how many.
/// How often: once per core, at assembly; never on the fold.
pub(in crate::runtime) fn merge_journal_owners(
    mut file: Vec<(OrderIdKey, OrderOwnerEntry)>,
    journal: Vec<OrderOwnerCandidate>,
    mut log: Option<&mut Box<dyn OrderOwnersHook>>,
    file_usable: bool,
    now_ms: i64,
    restore_venue_gate: fn(vike_model::Venue) -> bool,
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    notes: &mut Vec<PendingNote>,
) -> Vec<(OrderIdKey, OrderOwnerEntry)> {
    if journal.is_empty() {
        return file;
    }
    let index: std::collections::BTreeMap<OrderIdKey, usize> =
        file.iter().enumerate().map(|(i, (key, _))| (*key, i)).collect();
    let mut conflicts: Vec<NoteCoreItem> = Vec::new();
    let mut journal_only: Vec<OrderClientId> = Vec::new();
    let mut declined: Vec<OrderClientId> = Vec::new();
    for jo in journal {
        if let Some(&i) = index.get(&jo.order_client_id) {
            let f = &mut file[i].1;
            // The pseudo owner of an operator's order is a fallback GUESS ("no mount
            // minted this"), never a claim: against a real owner in the file it is no conflict, and
            // the facts the journal knows about the order still supplement the entry.
            if f.mount_id != jo.mount_id && jo.mount_id != MountId::PROTECTIVE_STOP {
                conflicts.push(NoteCoreItem::OwnerConflict {
                    order: f.order_client_id.clone(),
                    file: f.mount_id,
                    journal: jo.mount_id,
                });
                continue;
            }
            if f.venue.is_none() && f.symbol.is_none() && f.unread.is_none() {
                f.venue = jo.venue;
                f.symbol = jo.symbol;
                f.account = jo.account;
            }
            // The journal's terms win where it knows them (the precedence above): it folds the registry's CURRENT
            // request.
            f.price = jo.price.or(f.price);
            f.trigger_price = jo.trigger_price.or(f.trigger_price);
            // …and so does what is left of it: the line's is the mint's whole quantity, the journal's less its fills
            f.remaining = jo.remaining.or(f.remaining);
            f.reduce_only |= jo.reduce_only;
            // A journal that remembers no lifetime (`OrderOwnerCandidate::time_in_force`) leaves the file's.
            let line_learns_lifetime = jo.time_in_force.is_some() && f.time_in_force.is_none();
            if jo.time_in_force.is_some() {
                f.time_in_force = jo.time_in_force;
                f.gtd_expiry = jo.gtd_expiry;
            }
            if f.order_type.is_none() {
                f.order_type = jo.order_type;
            }
            // A line written before the field: the next boot's journal holds this order as adopted and
            // no longer knows its lifetime, so the line must. The new date restarts the line's time-to-live.
            if line_learns_lifetime && let Some(log) = log.as_deref_mut() {
                log.record(OrderOwnerRecord::Own { entry: Box::new(f.clone()), ts: now_ms });
            }
            continue;
        }
        // the candidate's text, rendered for its entry's line and the notes
        let order_client_id = sessions.render(jo.order_client_id);
        if jo.mount_id == MountId::PROTECTIVE_STOP
            && !(jo.tier.is_some_and(|t| t != vike_model::AccountTier::Paper)
                && jo.venue.is_some_and(restore_venue_gate))
        {
            declined.push(order_client_id);
            continue;
        }
        journal_only.push(order_client_id.clone());
        let entry = OrderOwnerEntry {
            order_client_id,
            mount_id: jo.mount_id,
            venue: jo.venue,
            symbol: jo.symbol,
            account: jo.account,
            tag: None,
            // the journal does not record a plain order's id (decision 0313): the ownership file alone does, so the
            // restore mints one for its mount (`restore_owned_order`)
            oid: None,
            price: jo.price,
            reduce_only: jo.reduce_only,
            trigger_price: jo.trigger_price,
            time_in_force: jo.time_in_force,
            gtd_expiry: jo.gtd_expiry,
            remaining: jo.remaining,
            order_type: jo.order_type,
            venue_order_id: None,
            unread: None,
        };
        if let Some(log) = log.as_deref_mut() {
            log.record(OrderOwnerRecord::Own { entry: Box::new(entry.clone()), ts: now_ms });
        }
        file.push((jo.order_client_id, entry));
    }
    if !conflicts.is_empty() {
        let (count, conflicts) = (conflicts.len(), sample_items(&conflicts));
        warn_note(notes, NoteCoreRestore::OwnerConflict { count, conflicts });
    }
    if !declined.is_empty() {
        let (count, orders) = (declined.len(), sample(&declined));
        warn_note(notes, NoteCoreRestore::OperatorOrdersDeclined { count, orders });
    }
    if !journal_only.is_empty() {
        let (count, orders) = (journal_only.len(), sample(&journal_only));
        warn_note(
            notes,
            match (log.is_some(), file_usable) {
                (true, true) => NoteCoreRestore::OwnersFromJournal { count, orders },
                (true, false) => NoteCoreRestore::OwnersFileUnreadable { count, orders },
                (false, _) => NoteCoreRestore::OwnersNoFile { count, orders },
            },
        );
    }
    file
}

/// How strict a trading state is: `Active` < `Reducing` < `Halted`.
/// How often: twice per journaled engine whose trading state the restore carries; never on the fold.
fn strictness(state: TradingState) -> u8 {
    match state {
        TradingState::Active => 0,
        TradingState::Reducing => 1,
        TradingState::Halted => 2,
    }
}

/// What a snapshot's book held, for the note of a tier refusal ([`refuse_other_tier`]) or of a skip
/// ([`dropped_book`]): the open positions, the live resting orders and the money. `positions` is what decides whether
/// a refusal is loud.
struct OtherBook {
    /// Each position a typed item, written `SYMBOL +size @ average` ([`NoteCoreItem::Position`]).
    positions: Vec<NoteCoreItem>,
    resting: usize,
    balance: f64,
    realized_pnl: f64,
    commissions_paid: f64,
    fill_ids: usize,
}

impl OtherBook {
    /// How often: once per journaled engine the restore refuses for its tier or skips; never on the fold.
    fn of(snap: &EngineSnapshot) -> Self {
        Self {
            positions: snap
                .account
                .positions
                .iter()
                .filter(|(_, p)| p.size != 0.0)
                .map(|((_, symbol, _), p)| NoteCoreItem::Position {
                    symbol: *symbol,
                    size: p.size,
                    price: p.average_price,
                })
                .collect(),
            resting: snap.registry.iter().filter(|(_, o)| o.status.is_live()).count(),
            balance: snap.account.balance,
            realized_pnl: snap.account.realized_pnl,
            commissions_paid: snap.account.commissions_paid,
            fill_ids: snap.seen_trade_ids.len(),
        }
    }
}

/// **A snapshot that states a tier other than the engine's is ANOTHER BOOK, and none of it is restored**: not the
/// positions, PnL, commissions, balances or fill dedup `restore_runtime_state` would put back. The Binance lane twin
/// `binance#PERP` carries one route key at `demo` and at `live` (decision 0184), and a `paper` engine's key is its
/// `demo` successor's: a cold tier flip (the tradehub down while the account row changes) would otherwise put a
/// simulated or demo position into the real book, where a flatten sizes from it and `quarantine` does not fold the
/// phantom away. (A HOT flip never reaches here: the stopped engine's tombstone is journaled as a stand-in,
/// `EngineSnapshot::stand_in`, which matches no engine, and the new engine starts empty.)
///
/// A book that was FLAT loses nothing: a WARN says what was left out (with resting orders only, it also says where
/// the book was saved). One that held a position is LOUD, because the operator changed the tier with something open
/// and must look: an ERROR line naming the key, both tiers and what was left out (with each position's average
/// price and the `Snapshot` it came from), the same words on the ring (the door, the GUI), and the engine comes up
/// HALTED, so it opens nothing until an operator resumes it (the module doc names the commands). The book itself
/// (positions, resting orders with their ids) is SAVED under the state directory first
/// ([`vike_journal::save_refused_book`]): the journal's next `Snapshot` replaces it as the restore base, and a flip
/// back to this tier would otherwise find a flat book while the venue keeps the position.
///
/// Only a STRICTER journaled trading state survives the refusal (decision 0127, verdict 7: only an operator's
/// resume loosens a restored halt): an operator who halted the node and then changed an account's tier finds that
/// account halted too, not trading at the new tier.
/// How often: once per journaled engine restored onto its live engine (the boot restore, a late join); never on the
/// fold.
fn refuse_other_tier<C: ExecutionClient>(
    e: &mut Engine<C>,
    snap: &EngineSnapshot,
    snap_tier: vike_model::AccountTier,
    key: &str,
    saved: &RestoreSavedBooks<'_>,
    notes: &mut Vec<PendingNote>,
) {
    let book = OtherBook::of(snap);
    let left_out = NoteCoreRestoreBook::Book {
        resting: book.resting,
        balance: book.balance,
        realized_pnl: book.realized_pnl,
        fees: book.commissions_paid,
        fill_ids: book.fill_ids,
    };
    let (journaled, running) = (snap_tier, e.tier);
    let seq = saved
        .snap_sequence
        .map_or(NoteCoreRestoreSeq::Unknown, |seq| NoteCoreRestoreSeq::Seq { seq });
    // a book that held a position or a resting order is saved first, and its note says where (or why not)
    let sessions: std::sync::Arc<dyn vike_model::orders::client_id::OrderSessionsRender> =
        e.registry.sessions().clone();
    let kept = || match vike_journal::save_refused_book(
        saved.state_dir,
        saved.snap_sequence,
        key,
        snap,
        snap_tier,
        running,
        &sessions,
    ) {
        Ok(path) => NoteCoreRestoreKept::Saved { path: path.display().to_string() },
        Err(why) => NoteCoreRestoreKept::NotSaved { why },
    };
    if book.positions.is_empty() {
        let note = if book.resting == 0 {
            NoteCoreRestore::TierSkipped {
                key: key.to_string(),
                journaled,
                running,
                book: left_out,
                seq,
            }
        } else {
            let (book, kept) = (left_out, kept());
            NoteCoreRestore::TierSkippedKept {
                key: key.to_string(),
                journaled,
                running,
                book,
                seq,
                kept,
            }
        };
        warn_note(notes, note);
        carry_trading_state(e, snap.trading_state, key, notes);
        return;
    }
    let note = NoteCoreRestore::TierRefused {
        key: key.to_string(),
        journaled,
        running,
        positions: book.positions.len(),
        listed: sample_items(&book.positions),
        book: left_out,
        seq,
        kept: kept(),
    };
    tracing::error!(target: "vike_core::core", "{note}");
    notes.push(note.into());
    e.trading_state = TradingState::Halted;
}

/// Raise `e` to the journaled trading state `state` when that is STRICTER than the engine's (only an operator's
/// resume loosens a restored halt), and say so. The one place the rule is spelled: a restored engine, a tier-refused
/// one and a skipped one all go through it.
/// How often: once per journaled engine restored, refused or skipped (the boot restore, a late join); never on the
/// fold.
fn carry_trading_state<C: ExecutionClient>(
    e: &mut Engine<C>,
    state: TradingState,
    key: &str,
    notes: &mut Vec<PendingNote>,
) {
    if strictness(state) > strictness(e.trading_state) {
        let (restored, booted) = (state_name(state), state_name(e.trading_state));
        warn_note(
            notes,
            NoteCoreRestore::TradingStateCarried { key: key.to_string(), restored, booted },
        );
        e.trading_state = state;
    }
}

/// Where a refused book is saved, and the `Snapshot` it came from.
pub(in crate::runtime) struct RestoreSavedBooks<'a> {
    /// `CoreConfig::state_dir`; `None` = nothing is saved (the note says so).
    pub(in crate::runtime) state_dir: Option<&'a std::path::Path>,
    /// `CoreConfig::restored_snap_sequence`.
    pub(in crate::runtime) snap_sequence: Option<u64>,
}

/// What a SKIPPED snapshot's book held, as the tail of its `RESTORE ENGINE SKIPPED` note: `None`
/// when it held no open position and no live resting order (nothing was lost by not restoring it).
/// The same figures a tier refusal names ([`OtherBook`]).
/// How often: once per journaled engine the restore skips; never on the fold.
fn dropped_book(snap: &EngineSnapshot) -> Option<NoteCoreRestoreDropped> {
    let book = OtherBook::of(snap);
    (!book.positions.is_empty() || book.resting > 0).then(|| NoteCoreRestoreDropped::Dropped {
        positions: book.positions.len(),
        listed: sample_items(&book.positions),
        resting: book.resting,
        balance: book.balance,
        realized_pnl: book.realized_pnl,
        fees: book.commissions_paid,
    })
}

/// A snapshot the restore does NOT apply. Its book is dropped, but two facts about it are not:
/// the journaled trading state still reaches the engine that owns its route key (`owner`, when
/// there is one) when it is STRICTER ([`carry_trading_state`], the rule of the tier refusal), so a
/// halted account does not come up active because its market or its label moved; and a book that
/// held an open position or a resting order is named in the note and logged at ERROR by the caller
/// (the third field of the pushed row).
/// How often: once per journaled engine the restore does not apply (the boot restore, a late join); never on the fold.
pub(in crate::runtime) fn skip_snapshot<C: ExecutionClient>(
    skipped: &mut Vec<(bool, NoteCoreRestore, bool)>,
    key: &str,
    snap: &EngineSnapshot,
    owner: Option<&mut Engine<C>>,
    why: NoteCoreRestoreSkip,
    notes: &mut Vec<PendingNote>,
) {
    if let Some(e) = owner {
        carry_trading_state(e, snap.trading_state, key, notes);
    }
    let (note, held) = match dropped_book(snap) {
        None => (NoteCoreRestore::EngineSkipped { why }, false),
        Some(dropped) => (NoteCoreRestore::EngineSkippedHeld { why, dropped }, true),
    };
    // a stopped engine's tombstone, as the journal's one read of the record says
    let tombstone = snap.stand_in;
    skipped.push((tombstone, note, held));
}

/// Put each journaled engine's account state back onto the live engine with its ROUTE KEY
/// (`EngineSnapshot::route_key`, the venue when absent): `Engine::restore_runtime_state`, and the trading state only
/// when it is STRICTER than the live engine's. A snapshot is SKIPPED, with a `RESTORE ENGINE SKIPPED` note, when its
/// key is carried by another snapshot too (two accounts of one venue in a v16 `Snapshot`: which is which is
/// unknowable), when no engine of this core has its key or its venue, when it STATES a tier other than the engine's
/// ([`refuse_other_tier`]: a snapshot that states none is restored), or when it has no route key and its market
/// (symbol, quote asset) is not the live engine's. The note is a WARN, except for a key read as a stand-in by
/// `EngineSnapshot::account` (a stopped engine's tombstone, expected to be skipped): INFO, and a skip that dropped an
/// open position or a resting order: ERROR, naming them ([`dropped_book`]). Every skip that has an engine to give it
/// to ([`skip_snapshot`]) carries the snapshot's trading state to it when that is stricter, as a tier refusal does.
///
/// Returns the INDEX (0 the primary, then the extras in order) of every engine whose snapshot was
/// refused for its tier, so the caller can drop the per-mount ledgers of the mounts that trade it, and
/// beside it the index of every engine a journaled book was put back on (the boot's position snapshot
/// states only those books as their venues'), and each such engine's ended modify-chain records
/// (`CoreCold::restored_chain_ends`) where it has any.
/// How often: once per core, at assembly; never on the fold.
#[expect(clippy::type_complexity, reason = "the boot step's three answers, spelled once here")]
pub(in crate::runtime) fn apply_restored_engines<C: ExecutionClient>(
    engine: &mut Engine<C>,
    extras: &mut [(f64, Engine<C>)],
    snaps: Vec<EngineSnapshot>,
    saved: &RestoreSavedBooks<'_>,
    rest_orders: bool,
    notes: &mut Vec<PendingNote>,
) -> (Vec<usize>, Vec<usize>, Vec<(usize, Vec<(OrderIdKey, vike_model::OrderRecord)>)>) {
    let mut tier_refused: Vec<usize> = Vec::new();
    let mut restored: Vec<usize> = Vec::new();
    let mut chain_ends = Vec::new();
    if snaps.is_empty() {
        return (tier_refused, restored, chain_ends);
    }
    // The words the notes name (`EngineSnapshot::route_word`, the journal's words before format 40), and the
    // ACCOUNT each snapshot is (`EngineSnapshot::account`): a stand-in's (a stopped primary's tombstone) is no
    // account's book here, so it matches no engine.
    let keys: Vec<String> =
        snaps.iter().map(|s| s.route_word().unwrap_or_else(|| s.venue.word().to_owned())).collect();
    let accounts: Vec<Option<AccountRef>> = snaps
        .iter()
        .map(|s| {
            let (key, stand_in) = s.account();
            (!stand_in).then_some(key)
        })
        .collect();
    let mut applied = 0usize;
    // Each skip says whether it is a tombstone (logged lower, below), its note, and whether the dropped
    // book held anything (an ERROR below).
    let mut skipped: Vec<(bool, NoteCoreRestore, bool)> = Vec::new();
    for ((snap, key), account) in snaps.iter().zip(&keys).zip(&accounts) {
        let carriers = account.map_or(1, |a| accounts.iter().filter(|k| **k == Some(a)).count());
        // The engine's index: 0 the primary, then the extras in order; a stand-in engine carries no book.
        let carries = |e: &Engine<C>| account.is_some_and(|a| e.route_key == a && !e.stand_in);
        let at = if carries(engine) {
            Some(0)
        } else {
            extras.iter().position(|(_, e)| carries(e)).map(|i| i + 1)
        };
        let mut owner: Option<&mut Engine<C>> = match at {
            None => None,
            Some(0) => Some(&mut *engine),
            Some(i) => Some(&mut extras[i - 1].1),
        };
        if carriers > 1 {
            // Each carrier raises the owner's state to its own when stricter, so the engine ends at
            // the strictest of them: which one is its own is unknowable, a looser guess is not safe.
            let why = NoteCoreRestoreSkip::SharedKey { key: key.clone(), carriers };
            skip_snapshot(&mut skipped, key, snap, owner.as_deref_mut(), why, notes);
            continue;
        }
        let (Some(at), Some(e)) = (at, owner) else {
            let why = NoteCoreRestoreSkip::NoEngine { key: key.clone() };
            skip_snapshot(&mut skipped, key, snap, None::<&mut Engine<C>>, why, notes);
            continue;
        };
        match restore_onto(&mut *e, snap, key, saved, rest_orders, notes) {
            RestoredOnto::Applied(ends) => {
                applied += 1;
                restored.push(at);
                if !ends.is_empty() {
                    chain_ends.push((at, ends));
                }
            }
            RestoredOnto::TierRefused => tier_refused.push(at),
            RestoredOnto::Skipped(why) => {
                skip_snapshot(&mut skipped, key, snap, Some(e), why, notes)
            }
        }
    }
    say_skipped(skipped, notes);
    let summary = NoteCoreRestore::EnginesRestored { applied, engines: snaps.len() };
    tracing::info!(target: "vike_core::core", "{summary}");
    notes.push(summary.into());
    (tier_refused, restored, chain_ends)
}

/// What [`restore_onto`] did with one journaled engine.
pub(in crate::runtime) enum RestoredOnto {
    /// Its state is on the engine, and these are the ENDED records of its modify chains the snapshot carried
    /// (`CoreCold::restored_chain_ends`), each under its key: no registry holds them after a boot.
    Applied(Vec<(OrderIdKey, vike_model::OrderRecord)>),
    /// It stated another tier: nothing was restored ([`refuse_other_tier`] said so and kept the book).
    TierRefused,
    /// It was left off for this reason (the caller notes it through [`skip_snapshot`]).
    Skipped(NoteCoreRestoreSkip),
}

/// **Put ONE journaled engine's account state on the live engine `e` that carries its route key `key`**: the boot
/// restore's rule for each engine (its venue, its tier, a default account's market, then the state and the stricter
/// trading state), shared with the late join of an account the boot did not run (`late_join.rs`), so the two restore
/// one book the same way. With `rest_orders` (off under `CoreConfig::restore_orders_off`) the client is handed its
/// journaled resting orders back too ([`rest_restored_orders`]): a paper book rests them, a venue none.
/// How often: once per journaled engine restored onto its live engine (the boot restore, a late join); never on the
/// fold.
pub(in crate::runtime) fn restore_onto<C: ExecutionClient>(
    e: &mut Engine<C>,
    snap: &EngineSnapshot,
    key: &str,
    saved: &RestoreSavedBooks<'_>,
    rest_orders: bool,
    notes: &mut Vec<PendingNote>,
) -> RestoredOnto {
    if e.venue != snap.venue {
        return RestoredOnto::Skipped(NoteCoreRestoreSkip::OtherVenue {
            key: key.to_string(),
            venue: snap.venue,
        });
    }
    // WHOSE book it is. A snapshot that states a tier other than this engine's is not restored (`refuse_other_tier`);
    // one that states none (written before the field) is restored, and the next `Snapshot` states this engine's tier.
    if let Some(snap_tier) = snap.tier
        && snap_tier != e.tier
    {
        refuse_other_tier(e, snap, snap_tier, key, saved, notes);
        return RestoredOnto::TierRefused;
    }
    if snap.route_key.is_none() && (e.symbol != snap.symbol || e.quote_asset != snap.quote_asset) {
        return RestoredOnto::Skipped(NoteCoreRestoreSkip::OtherMarket {
            key: key.to_string(),
            symbol: snap.symbol,
            quote: snap.quote_asset,
            engine_symbol: e.symbol,
            engine_quote: e.quote_asset,
        });
    }
    e.restore_runtime_state(snap);
    let chain_ends = restored_chain_ends_of(snap);
    if rest_orders {
        let client = &mut e.client;
        let sessions = std::sync::Arc::clone(e.registry.sessions());
        rest_restored_orders(
            &mut e.registry,
            &*sessions,
            snap,
            &mut |order: &vike_model::OrderRecord, mark: Option<f64>, n: u64| {
                client.rest_restored(order, mark, n)
            },
        );
    }
    carry_trading_state(e, snap.trading_state, key, notes);
    RestoredOnto::Applied(chain_ends)
}

/// The ENDED records of `snap`'s modify chains (each terminal row with a `replaces`), each under the key it carries:
/// read in the table the journal was read under, as its `replaces` is, which the registry shares, so no text is parsed
/// here. What [`restore_onto`] files for `CoreCold::restored_chain_ends`. A plain function, as [`rest_restored_orders`]
/// is, and for its reason.
/// How often: once per journaled engine restored onto its live engine (the boot restore, a late join); never on the
/// fold.
#[cold]
#[inline(never)]
fn restored_chain_ends_of(snap: &EngineSnapshot) -> Vec<(OrderIdKey, vike_model::OrderRecord)> {
    (snap.registry.iter())
        .filter(|(_, o)| o.status.is_terminal() && o.replaces.is_some())
        .map(|(_, o)| (o.request.order_client_id, o.clone()))
        .collect()
}

/// Say each skipped journaled engine (`skip_snapshot`'s list): INFO for a stopped engine's tombstone
/// (`CoreThread::write_snap`'s, skipped BY DESIGN), ERROR for one that held an open position or a resting order (as
/// loud as a tier refusal), WARN otherwise.
/// How often: once per boot restore and once per late join; never on the fold.
pub(in crate::runtime) fn say_skipped(
    skipped: Vec<(bool, NoteCoreRestore, bool)>,
    notes: &mut Vec<PendingNote>,
) {
    for (tombstone, note, held_something) in skipped {
        if tombstone {
            tracing::info!(target: "vike_core::core", "{note}");
            notes.push(note.into());
        } else if held_something {
            tracing::error!(target: "vike_core::core", "{note}");
            notes.push(note.into());
        } else {
            warn_note(notes, note);
        }
    }
}

/// **The attribution ledgers of the mounts (`slots`) that trade an engine whose journaled state was
/// refused for its tier are NOT restored** — neither the journal's rows nor the ownership file's.
/// A ledger is the mount's slice of the engine's book (position, realized PnL, commissions), and the
/// book it was a slice of was another tier's: restored beside an empty engine it would make the
/// mount hold a position the account does not, and its realized PnL feeds the per-mount budget
/// latch (`cold/risk.rs`). The file is told too (a zero `Ledger` record), or its entry, which
/// outranks the journal's, would bring the other tier's numbers back at the next boot.
///
/// Only a ledger that holds something is touched. A ledger parked for a mount that is not mounted yet
/// (`pending_owners`) belongs to no engine this boot knows, so it is left to the runtime mount that
/// takes it over. `log` is `Some` only with `boot_ms` read, the clock rule `assemble_core` keeps.
/// How often: once per boot restore, late join or account start that refused a book for its tier; never on the fold.
pub(in crate::runtime) fn forget_refused_mount_ledgers(
    slots: &[usize],
    mount_ids: &MountIds,
    mount_attribute: &mut [MountAttribution],
    mut log: Option<&mut Box<dyn OrderOwnersHook>>,
    boot_ms: i64,
    notes: &mut Vec<PendingNote>,
) {
    let mut forgotten: Vec<&str> = Vec::new();
    for &i in slots {
        if mount_attribute[i] == MountAttribution::default() {
            continue;
        }
        let dropped = std::mem::take(&mut mount_attribute[i]);
        if let Some(log) = log.as_deref_mut() {
            let zero = MountAttribution::default();
            for leg in &dropped.legs {
                let key = Some((leg.key, leg.account));
                log.record(OrderOwnerRecord::ledger_row(
                    mount_ids.slot(i),
                    &zero,
                    key,
                    None,
                    false,
                    boot_ms,
                ));
            }
            let own =
                OrderOwnerRecord::ledger_row(mount_ids.slot(i), &zero, None, None, false, boot_ms);
            log.record(own);
        }
        forgotten.push(mount_ids.slot_name(i));
    }
    if !forgotten.is_empty() {
        let (count, mounts) = (forgotten.len(), sample(&forgotten));
        warn_note(notes, NoteCoreRestore::MountLedgerDropped { count, mounts });
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Give each restored arm its `cond_engine` row back: the engine its journaled ROUTE KEY names, or, for an arm
    /// with none, the engine its owning MOUNT trades (`route_of_venue` over the mount's route, which defers to the
    /// venue for a foreign leg); the mount is `CoreConfig::conditional_owners`'. An arm with neither keeps no row (the
    /// payload route, the declared residual on `CoreConfig::order_emulation_arms`).
    ///
    /// An arm that sits on an engine in `tier_refused` (its snapshot was another tier's book,
    /// [`apply_restored_engines`]) is DISARMED instead, said in one note: it would fire an order
    /// onto an account its journal never armed it on. An arm no mount or route key places is judged
    /// on the engine its payload venue's default account runs, the engine its fire would reach.
    ///
    /// ⚠ **A core-held reduce-only stop (`RestoreArmRoute::reduce_only`) ALWAYS gets its row, or is dropped.**
    /// Its fire is capped to ONE engine's position, so the row is not optional the way a plain arm's is:
    /// a single-account box journals no route key and the arm has no mount, so the lookup above finds
    /// nothing and a plain arm would simply keep the payload route, and the flag with it LOST.
    /// For such an arm the venue's own engine answers instead (`armed_engine`: the sole account, or
    /// engine 0 for a venue this core runs nothing for), and where that is ambiguous (several accounts
    /// of the venue and no route key: a crash-tail arm records none) or the route key names an account
    /// this core does not run, the arm is DISARMED with a note, because a cap judged against another
    /// account's position is the one wrong answer.
    /// How often: once per core at assembly and once per account that joins late; never on the fold.
    pub(in crate::runtime) fn restore_arm_routes(
        &mut self,
        arms: Vec<RestoreArmRoute>,
        owners: Vec<(OrderIdKey, MountId)>,
        tier_refused: &[usize],
    ) {
        let owners: std::collections::BTreeMap<OrderIdKey, MountId> = owners.into_iter().collect();
        let mut unrouted: Vec<OrderClientId> = Vec::new();
        let mut other_tier: Vec<OrderClientId> = Vec::new();
        let mut core_held_unplaced: Vec<OrderClientId> = Vec::new();
        let mut core_held_restored = 0usize;
        for RestoreArmRoute { arm, venue, route_key, reduce_only, order_client_id } in arms {
            let mount = owners.get(&arm).and_then(|&mid| self.hot.mount_ids.position(mid));
            let engine = match route_key {
                Some(rk) => self.engine_index_for_route_key(rk),
                None => mount.and_then(|slot| self.route_of_venue(EngineRoute::Mount(slot), venue)),
            };
            let engine = match engine {
                None if reduce_only && route_key.is_none() => self.armed_engine(arm, venue),
                engine => engine,
            };
            if !tier_refused.is_empty() {
                let judged = match engine {
                    Some(i) => Some(i),
                    None if route_key.is_none() => {
                        self.engine_index_for_route_key(AccountRef::sole_account_of(venue))
                    }
                    None => None,
                };
                if judged.is_some_and(|i| tier_refused.contains(&i)) {
                    let book = self
                        .cold
                        .emulated
                        .books_mut()
                        .find_map(|(_, b)| b.contains(arm).then_some(b));
                    if let Some(book) = book {
                        book.disarm(arm);
                    }
                    other_tier.push(self.name_of_key(arm));
                    continue;
                }
            }
            // a paper engine's quotes judge its arm (`fire_paper_conditionals`, which takes the venue's sole account
            // for an arm with no row), so it comes back marked: the bar open across the restart skips it
            let quoted = engine
                .or_else(|| self.engine_index_for_route_key(AccountRef::sole_account_of(venue)));
            if quoted.is_some_and(|i| {
                self.engine(i).stated_tier() == Some(vike_model::AccountTier::Paper)
            }) {
                self.cold.emulated.with(&mut self.rare, |e| e.mark_restored_on_paper(arm));
            }
            match engine {
                Some(engine) => {
                    core_held_restored += usize::from(reduce_only);
                    if reduce_only {
                        // HELD until the first reconcile pass of its account (`core_held.rs`).
                        let books = &self.cold.emulated.order_emulation_arms;
                        let crossed = super::core_held::restored_crossing(books, arm);
                        let end = OrderEmulationStopWaitEnd::PassOrLapse;
                        let hold = OrderEmulationStopWait { engine, until: None, crossed, end };
                        self.cold.stop_holds.insert(arm, hold);
                    }
                    let sessions = self.hot.engine.registry.sessions();
                    self.cold.emulated.with(&mut self.rare, |e| {
                        e.cond_engine.insert(
                            arm,
                            OrderEmulationArmRoute {
                                engine,
                                mount,
                                reduce_only,
                                covered: false,
                                rearms: 0,
                                // not snapped: a restored arm's fire files under no id
                                id: None,
                                named: None,
                            },
                        );
                        // the operator's id comes back beside the arm id, so its cancel keeps its meaning (it is
                        // spent already: `assemble_core` spends every restored arm's id, placed or not)
                        if let Some(named) = order_client_id {
                            e.tie(named, arm, 0, sessions);
                        }
                    });
                }
                None if reduce_only => {
                    let book = self
                        .cold
                        .emulated
                        .books_mut()
                        .find_map(|(_, b)| b.contains(arm).then_some(b));
                    if let Some(book) = book {
                        book.disarm(arm);
                    }
                    core_held_unplaced.push(self.name_of_key(arm));
                }
                None if route_key.is_some() => unrouted.push(self.name_of_key(arm)),
                None => {}
            }
        }
        self.refresh_tick_conditionals();
        if core_held_restored > 0 {
            let note = NoteCoreRestore::StopsRearmed { count: core_held_restored };
            tracing::warn!(target: "vike_core::core", "{note}");
            self.say_restore(note);
        }
        if !core_held_unplaced.is_empty() {
            let (count, arms) = (core_held_unplaced.len(), sample(&core_held_unplaced));
            let note = NoteCoreRestore::StopsUnplaced { count, arms };
            tracing::warn!(target: "vike_core::core", "{note}");
            self.say_restore(note);
        }
        if !unrouted.is_empty() {
            let (count, arms) = (unrouted.len(), sample(&unrouted));
            self.say_restore(NoteCoreRestore::ArmsUnrouted { count, arms });
        }
        if !other_tier.is_empty() {
            let (count, arms) = (other_tier.len(), sample(&other_tier));
            let note = NoteCoreRestore::ArmsOtherTier { count, arms };
            tracing::warn!(target: "vike_core::core", "{note}");
            self.say_restore(note);
        }
    }

    /// Tell the mount of each HELD exit a broken journal lost (the order client id's owner per the ownership
    /// file) with a synthetic terminal `OrderRejected` (`RefusalCoreOrder::HeldExitLost`) through the lane
    /// real lifecycle events use, and forget the entry: nothing will ever hold or release it. A lost
    /// exit whose order client id no mount owns is in the PROTECTION LOST line only.
    /// How often: once per core, at assembly; never on the fold.
    pub(in crate::runtime) fn tell_lost_held_exits(&mut self, lost: Vec<RestoreLostHeldExit>) {
        for exit in lost {
            // the journal's key, under the core's table (the one the boot read the journal under): an id no order was
            // filed under has no mount
            let order = exit.order_client_id;
            if self.mount_for_order(self.number_of_key(None, order)).is_none() {
                continue;
            }
            let index = self.engine_index_for_route_key(AccountRef::sole_account_of(exit.venue));
            let kind = OrderEventKind::Rejected {
                error: vike_errors::NestedError::new(
                    super::refusals::RefusalCoreOrder::HeldExitLost.error_code(),
                ),
                cause: None,
            };
            let key = vike_model::InstrumentKey { venue: exit.venue, symbol: exit.symbol };
            self.queue_order_event_of_key(index.unwrap_or(0), key, order, kind);
            self.cold.restored_orders.with(&mut self.rare, |o| o.shift_remove(order));
            // the ownership file's line is text
            self.record_owner(OrderOwnerRecord::Forget {
                order_client_id: self.name_of_key(order),
            });
        }
    }

    /// Under `CoreConfig::restored_paper_orders_gone`: a restored order not judged yet (a mounted slot's or a waiting
    /// mount's) whose engine is a PAPER book. No reconcile pass ever runs for a paper engine, so the boot settles it
    /// here, or the entry would wait for ever (decision 0127's verdict 8 and its amendment of 2026-12-09):
    /// - the boot handed it back to its book ([`rest_restored_orders`]: the engine's registry holds it): ADOPTED
    ///   as a venue's first pass adopts one (`restore.rs`'s `restore_adopt`): its engine row, the entry spent, and its
    ///   mount hears `Accepted`; a waiting mount's entry stays (`OrderStageRestore::AwaitsMount { adopted: true }`) for
    ///   its mount to bind; a stopped strategy's (its parked line, no mount of its id waiting) is adopted as an
    ///   operator's and cancelled, as a pass does;
    /// - no journaled registry held it (an ownership line with no journal, an order a snap-only restore's tail
    ///   minted): GONE: its mount hears `Canceled` (`CancelCause::PaperLostAtRestart`), the file forgets it, and it
    ///   is counted as `restored_orders_gone`;
    /// - its book holds it ENDED, not live (only at a bind: a waiting mount's order its book rested ended before the
    ///   mount landed, an operator's cancel, the book's fill, a liquidation): the entry spent and its mount told that
    ///   end once (`paper_restore_word`), never `Accepted`; the end it is told retires it, as any order's end does (its
    ///   own end, told to no mount, may have let its id go before the bind).
    ///
    /// Only the entries `filter` takes, by their engine, their mount and their key: the boot's all; a late account's
    /// join, its joined engine's (`account_change.rs`'s `add_engine_hot`, after its book rested again: a book refused
    /// for its tier rested nothing, so its orders read not held, the boot's rule too); a mount's bind, that mount's,
    /// each now its slot's (`mount/mount_runtime.rs`'s `install_mount`), adopted at the boot or not.
    ///
    /// Out of line: each caller's copy has one call site, the bind's under `dispatch` (`account_change.rs`'s
    /// `add_engine_hot` says what an inlined cold copy there costs).
    /// How often: once at assembly, once per account that joins late and once per mount added at run time; never on the
    /// fold.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn restored_paper_orders_gone_at_boot(
        &mut self,
        filter: impl Fn(usize, MountId, OrderIdKey) -> bool,
    ) {
        if !self.hot.config.restored_paper_orders_gone || self.hot.config.restore_orders_off {
            return;
        }
        let mut gone: Vec<OrderClientId> = Vec::new();
        let mut kept: Vec<OrderClientId> = Vec::new();
        // A waiting mount's entry (no slot yet) on a paper engine that its book does not hold: only forgotten, as a
        // pass would.
        let mut pending_gone: Vec<OrderClientId> = Vec::new();
        // a stopped strategy's order its book rested again: cancelled once the walk is done
        let mut cancel: Vec<OrderIdKey> = Vec::new();
        // each entry by the key its line was given where it loaded; its text only for the file and the notes
        type Walked =
            (OrderIdKey, OrderClientId, vike_model::InstrumentKey, Option<AccountLabel>, MountId);
        let walk: Vec<Walked> = (self.restored_in_order().into_iter())
            .filter_map(|(order, o, _)| {
                let key = vike_model::InstrumentKey { venue: o.venue?, symbol: o.symbol? };
                Some((order, o.order_client_id.clone(), key, o.account, o.mount_id))
            })
            .collect();
        for (order, order_client_id, key, account, mount_id) in walk {
            if self.cold.pending_owners.contains_key(mount_id) {
                let label = account.unwrap_or_default();
                let Some(index) =
                    self.engine_index_for_route_key(AccountRef { venue: key.venue, label })
                else {
                    continue;
                };
                if self.engine(index).tier != vike_model::AccountTier::Paper
                    || !filter(index, mount_id, order)
                {
                    continue;
                }
                // held, a mount's order waits adopted for its bind (an operator's, which none binds, as it was); a
                // stopped strategy's is adopted as an operator's and cancelled (`restore.rs`'s `restore_adopt`, A5)
                let held = self.engine(index).registry.contains_key(&order);
                let stopped = held && self.share_stopped(mount_id);
                if stopped {
                    self.intern_order_key(None, order, &order_client_id);
                    cancel.push(order);
                }
                self.cold.restored_orders.with(&mut self.rare, |store| match held {
                    true if stopped => {
                        if let Some((_, stage)) = store.get_mut(order) {
                            *stage = OrderStageRestore::Adopted;
                        }
                    }
                    true if mount_id != MountId::PROTECTIVE_STOP => {
                        if let Some((_, stage)) = store.get_mut(order) {
                            *stage = OrderStageRestore::AwaitsMount { adopted: true };
                        }
                    }
                    true => {}
                    false => {
                        store.shift_remove(order);
                    }
                });
                if !held {
                    pending_gone.push(order_client_id);
                }
                continue;
            }
            let Some(slot) = self.hot.mount_ids.position(mount_id) else {
                continue;
            };
            let Some(index) = self.restored_engine(slot, key.venue, account) else {
                continue;
            };
            if self.engine(index).tier != vike_model::AccountTier::Paper
                || !filter(index, mount_id, order)
            {
                continue;
            }
            self.cold.restored_orders.with(&mut self.rare, |o| o.shift_remove(order));
            // its book's record: it rests while not ended; one that ended before its mount bound (an operator's cancel,
            // the book's fill) is told that end, once, and is neither kept nor gone
            let status = self.engine(index).registry.get(&order).map(|o| o.status);
            let held = status.is_some_and(|s| s.is_live());
            if held && self.order_client_id_row_needed(index) {
                self.set_row_of_key(order, index);
            }
            if status.is_none() {
                self.record_owner(OrderOwnerRecord::Forget {
                    order_client_id: order_client_id.clone(),
                });
            }
            if self.mount_for_order(self.number_of_key(None, order)).is_some()
                || (held && self.emulated_child_of_key(order))
            {
                let kind = paper_restore_word(status);
                self.queue_order_event_of_key(index, key, order, kind);
            }
            match (held, status) {
                (true, _) => kept.push(order_client_id),
                (false, None) => gone.push(order_client_id),
                (false, Some(_)) => {}
            }
        }
        if !kept.is_empty() {
            self.say_restore(paper_kept_note(&kept));
        }
        for order_client_id in &pending_gone {
            self.record_owner(OrderOwnerRecord::Forget {
                order_client_id: order_client_id.clone(),
            });
        }
        if !cancel.is_empty() {
            self.share_orders_cancel(cancel);
            // a book that cancels at once has ended them already
            self.forget_ended_operator_stops();
        }
        // a waiting mount's row goes once nothing of it is left: no order to judge, no ledger, no id floor (the pass's
        // rule too, `restore.rs`'s `restore_orders_at_pass`)
        let store = &self.cold.restored_orders;
        self.cold.pending_owners.with(&mut self.rare, |t| {
            t.retain(|mid, p| {
                p.ledger.is_some()
                    || p.ids_floor.is_some()
                    || (store.values())
                        .any(|(o, s)| o.mount_id == mid && s.matched() == RARE_RESTORED_ORDERS)
            })
        });
        gone.extend(pending_gone);
        if gone.is_empty() {
            return;
        }
        self.cold.restore_counters.restored_orders_gone += gone.len() as u64;
        let (count, orders) = (gone.len(), sample(&gone));
        self.say_restore(NoteCoreRestore::PaperBookGone { count, orders });
    }

    /// One note per VENUE whose restored orders will wait, because `CoreConfig::restore_venue_gate` keeps that venue's
    /// adoption off: the declared table (decision 0120) or, on a box whose operator refused reconcile, the composition
    /// root closing the gate for every venue because no pass will ever come (`docs/ops/reconcile-on-restart.md`).
    /// How often: once per core, at assembly; never on the fold.
    pub(in crate::runtime) fn note_gated_restores(&mut self) {
        if self.hot.config.restore_orders_off {
            return;
        }
        // in first-seen order
        let mut per_venue: Vec<(GatedVenue, usize)> = Vec::new();
        let walk = self.restored_in_order();
        for o in walk.iter().map(|&(_, o, _)| o) {
            let Some(venue) = GatedVenue::of(o) else { continue };
            if let GatedVenue::Typed(v) = venue
                && (self.hot.config.restore_venue_gate)(v)
            {
                continue;
            }
            match per_venue.iter_mut().find(|(seen, _)| *seen == venue) {
                Some((_, n)) => *n += 1,
                None => per_venue.push((venue, 1)),
            }
        }
        let notes: Vec<NoteCoreRestore> = per_venue
            .iter()
            .map(|(venue, n)| NoteCoreRestore::OrderRestoreOff {
                venue: venue.to_string(),
                count: *n,
            })
            .collect();
        for note in notes {
            self.say_restore(note);
        }
    }
}

/// A gated entry's venue as [`CoreThread::note_gated_restores`] counts it: its typed venue, or the venue WORD of a
/// line this build cannot read (`OrderOwnerEntry::unread`), counted under that word and never under another venue.
#[derive(Clone, Copy, PartialEq)]
enum GatedVenue<'a> {
    Typed(vike_model::Venue),
    Unread(&'a str),
}

impl<'a> GatedVenue<'a> {
    /// `o`'s venue, `None` for a line that names none. An unread line whose venue word is a venue's (its label is
    /// what could not be read) counts under that venue.
    /// How often: once per restored order line `note_gated_restores` counts, at assembly; never on the fold.
    fn of(o: &'a OrderOwnerEntry) -> Option<Self> {
        match &o.unread {
            None => o.venue.map(Self::Typed),
            Some(words) => {
                let word = words.venue.as_deref()?;
                Some(vike_model::Venue::from_word(word).map_or(Self::Unread(word), Self::Typed))
            }
        }
    }
}

impl std::fmt::Display for GatedVenue<'_> {
    /// How often: once per gated venue a boot note names, at assembly; never on the fold.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Typed(v) => v.word(),
            Self::Unread(word) => word,
        })
    }
}
