//! The PURE folds a restore is computed from: what a set of journal records says about order ownership, the
//! conditional books, the ids a tail minted, ended and used, the gateway cursors and the closed-trade ledgers. Each
//! takes records (and the parts of the base `Snapshot` it reads) and returns plain data: no core, no engine, no
//! file, no clock. `vike_core::replay` (the boot restore, the refold and the offline replay) is the caller; `tail`
//! holds the folds of a crash TAIL that the snap-only restore and a broken journal's last line read.
//!
//! It was `vike_core::replay::fold` until 2026-12-24: nothing here names the order core, so it sits with the records
//! it reads. Two pure functions stayed in vike-core, each for the core type it returns:
//! `crates/vike-core/src/replay/boot.rs`'s `resting_orders` and `crates/vike-core/src/replay/entry.rs`'s `fence_floor`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use vike_execution::execution_engine::{AppliedFx, AppliedLiquidation};
use vike_execution::{EngineSnapshot, Ingest};
use vike_model::EventRingCursor;
use vike_model::events::{Event, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{MountId, OrderRequest};

use crate::{JournalOrderClientIdMountFold, JournalRecord, JournalSnapshotOrderEmulationArm};

pub mod tail;

/// The order client id -> mount-id fold behind attribution durability (gap D) over a WHOLE record set: which
/// mount MINTED each order, `(order client id, mount_id)` in record order. The rule is the journal's
/// (`crates/vike-journal/src/order_client_id_mounts.rs`'s `JournalOrderClientIdMountFold`, one copy folded one
/// record at a time); this drives it over `records`. Each id is the KEY the records carry, so it means its order only
/// under the table they were read into.
///
/// Kept a pure function over records (no replay core, no engine) for the same reason
/// [`fold_conditionals`] is: it must be able to reconstruct history the mark-less replay core cannot.
pub fn fold_order_client_id_mounts(records: &[JournalRecord]) -> Vec<(OrderIdKey, MountId)> {
    fold_order_client_id_origins(records).0
}

/// [`fold_order_client_id_mounts`] plus the arms a MOUNT still owns at the end of the fold: `arm_id ->
/// mount_id` for every `OrderEmulationArmed` journaled under an open `StrategySubmit` and not fired or
/// disarmed since. The boot restore hands that map to the core (`vike_core::CoreConfig::conditional_owners`)
/// so a restored stop's fire books into the mount that armed it, exactly as `submit_fired` does
/// for a live arm. An entry for an arm a mass-cancel cleared is harmless: only arms that are still
/// in the restored books are looked up in it.
pub fn fold_order_client_id_origins(
    records: &[JournalRecord],
) -> JournalReplayOrderClientIdOrigins {
    let (origins, _) = fold_order_client_id_origins_with_fires(records);
    origins
}

/// [`fold_order_client_id_origins`]' answer: `(order client id, mount_id)` per minted order, and `arm_id -> mount_id`.
pub type JournalReplayOrderClientIdOrigins =
    (Vec<(OrderIdKey, MountId)>, BTreeMap<OrderIdKey, MountId>);

/// [`fold_order_client_id_origins`] plus, for each `OrderEmulationFire` of an arm a mount armed, that mount: `record
/// index -> mount_id`. A strategy's fire is the strategy's order in its id too (decision 0270), so a
/// replay lowers it as that mount's (`crates/vike-core/src/replay/refold.rs`'s `replay_tail`). Each id is the records'
/// key, of the table they were read under.
pub fn fold_order_client_id_origins_with_fires(
    records: &[JournalRecord],
) -> (JournalReplayOrderClientIdOrigins, HashMap<usize, MountId>) {
    let mut fold = JournalOrderClientIdMountFold::default();
    let mut out: Vec<(OrderIdKey, MountId)> = Vec::new();
    let mut fire_owner: HashMap<usize, MountId> = HashMap::new();
    for (i, rec) in records.iter().enumerate() {
        out.extend(fold.fold_record(rec));
        // a fire OPENS ownership by the mount that armed its arm: that mount is the fire's owner
        if let (JournalRecord::OrderEmulationFire { .. }, Some(mount)) = (rec, fold.open_owner()) {
            fire_owner.insert(i, mount);
        }
    }
    ((out, fold.into_arm_owners()), fire_owner)
}

/// The PURE membership fold behind re-arm-on-restore (emulator PR-3): the resting conditional
/// books at the end of a record sequence, derived from the base `Snapshot`'s captured books plus the
/// tail's conditional records — never from re-evaluating a trigger, and never from the replay
/// core's book state (see design point 1 of `crates/vike-core/src/replay.rs`'s module doc for why that state is
/// not trusted).
///
/// Fold rules, mirroring the live `apply_intent`/`submit_fired` semantics record-for-record:
/// - [`JournalRecord::OrderEmulationArmed`] ADDS the arm (its RESOLVED terms — a trailing arm's
///   mark-seeded extreme included). A refusal that happens BEFORE the arm id is spent writes
///   nothing; the duplicate-id backstop is the exception: it journals this record and spends the id
///   before the book refuses, and the `!books.iter().any(..)` guard below is what keeps the first arm.
///   Appended in record order, which IS live insertion (fire) order.
/// - [`JournalRecord::OrderEmulationFire`] / [`JournalRecord::OrderEmulationDisarmed`] REMOVE the arm
///   they name (both are written only when the live book actually changed).
/// - A `Command`/`StrategySubmit`-carried [`vike_model::OrderIntent::MassCancel`] clears its scope
///   exactly as the live arm does (all books / one venue / one (venue, symbol); a symbol without
///   a venue is ignored, the live no-op), and [`vike_model::OrderIntent::MarketExit`] clears its
///   venue scope (its lowering's mass-cancel leg is venue-scoped, symbol-`None`). A `StrategySubmit`'s
///   clears only the arms its own mount armed (`fold_intent_scope`), as the live mount-scoped clear does.
/// - The `Command`-carried `ArmConditional`/`DisarmConditional` intents themselves are IGNORED: the
///   `OrderEmulationArmed`/`OrderEmulationDisarmed` records above are their authoritative outcomes
///   (an intent can be refused; the record is only written for an applied mutation).
///
/// Returns the folded books plus the count of `OrderEmulationArmed` records seen (the arm-counter
/// bound `replay_from` patches with).
pub fn fold_conditionals(
    mut books: Vec<JournalSnapshotOrderEmulationArm>,
    tail: &[JournalRecord],
) -> (Vec<JournalSnapshotOrderEmulationArm>, u64) {
    let mut armed_count = 0u64;
    // Who armed each arm (its `Snapshot` row, else the mount whose `StrategySubmit` was open when it was armed): a
    // mount's own mass-cancel clears only that mount's arms, as the live core clears them.
    let mut armed_by: BTreeMap<OrderIdKey, MountId> =
        books.iter().filter_map(|c| Some((c.arm_id, c.mount_id?))).collect();
    let mut ownership = JournalOrderClientIdMountFold::default();
    for rec in tail {
        ownership.fold_record(rec);
        match rec {
            JournalRecord::OrderEmulationArmed { arm_id, resolved, .. } => {
                armed_count += 1;
                if let Some(mount) = ownership.open_owner() {
                    armed_by.entry(*arm_id).or_insert(mount);
                }
                if !books.iter().any(|c| c.arm_id == *arm_id) {
                    // A crash-tail arm's record carries no account: `route_key` stays `None`.
                    books.push(JournalSnapshotOrderEmulationArm {
                        arm_id: *arm_id,
                        terms: resolved.clone(),
                        route_key: None,
                        mount_id: None,
                    });
                }
            }
            JournalRecord::OrderEmulationFire { arm_id, .. }
            | JournalRecord::OrderEmulationDisarmed { arm_id, .. } => {
                books.retain(|c| c.arm_id != *arm_id);
            }
            // a flatten's take disarmed these (its record is their disarm:
            // `crates/vike-core/src/runtime/cold/closes.rs`)
            JournalRecord::OrderTakeClose { take, .. } => {
                books.retain(|c| !take.arms.iter().any(|a| a.arm_id == c.arm_id));
            }
            JournalRecord::Command {
                message: Ingest::Command(vike_execution::Command::Order(intent)),
                ..
            } => fold_intent_scope(&mut books, intent, None),
            JournalRecord::StrategySubmit { intent, mount_id, .. } => {
                fold_intent_scope(&mut books, intent, Some((*mount_id, &armed_by)))
            }

            // ── EXHAUSTIVE by design: NO `_` arm (see [`JournalRecord`]'s "Adding a variant"
            // contract). None of these can change book MEMBERSHIP:
            //   `Command` carrying anything but an order intent — a venue `Event`, a `Watchdog`, or a
            //     non-`Order` command. (The refined `Command` arm above catches the order-intent case;
            //     this one is its complement, and is what keeps the match exhaustive over `Command`.)
            //   `Snapshot`                — the fold's own STARTING books; never re-applied here.
            //   `MintedSubmit`        — a resolved order request; arms are not orders.
            //   `PortfolioSnapshot`       — a portfolio observation.
            //   `MarginCallLiquidate` — releases a reduce-only MARKET, arms/disarms nothing.
            //   `GtdExpire`           — expires a RESTING ORDER, not an arm (a mass-cancel-cleared
            //                           arm folds through its own intent, above).
            //   `ScheduleFire`        — an on_schedule DECISION; any arm it produced wrote its own
            //                           `OrderEmulationArmed`.
            //   `SharedCloseTimeout`  — a shared close's DECISION marker; any arm the step produced
            //                           wrote its own `OrderEmulationArmed`.
            //   `MomentTimeout`       — a live moment's DECISION marker; likewise.
            //   `StrategyFileMounted` — a mount opened on a strategy file; arms nothing.
            //   `Forecast`            — a forecast a mount published (book W35); arms nothing.
            //   `ExecutionReport`, `ExecutionReportsUnverified` — what the OMS stated after a fold; arm nothing.
            //   `PositionSnapshot`    — the accounts' positions at a boot, an observation; arms nothing.
            //   `DeniedRepeat`        — a count of denied orders; arms nothing.
            JournalRecord::Command { .. }
            | JournalRecord::Snapshot { .. }
            | JournalRecord::MintedSubmit { .. }
            | JournalRecord::PortfolioSnapshot { .. }
            | JournalRecord::MarginCallLiquidate { .. }
            | JournalRecord::GtdExpire { .. }
            | JournalRecord::ScheduleFire { .. }
            | JournalRecord::SharedCloseTimeout { .. }
            | JournalRecord::MomentTimeout { .. }
            | JournalRecord::StrategyFileMounted { .. }
            | JournalRecord::Forecast { .. }
            | JournalRecord::ExecutionReport { .. }
            | JournalRecord::ExecutionReportsUnverified { .. }
            | JournalRecord::PositionSnapshot { .. }
            | JournalRecord::DeniedRepeat { .. } => {}
        }
    }
    (books, armed_count)
}

/// The order client id ranges `records` reserved for counted denials, `(session, from, to)` each, in journal order
/// (every `JournalRecord::DeniedRepeat` names the range of its time: `crates/vike-core/src/runtime/journaling/denial_streaks.rs`).
/// A replay core skips each range of its session (`vike_core::CoreConfig::order_client_id_reserved`) and a restore
/// floors the session's sequence at the end of the last ([`reserved_through`]). A single-variant LOOKUP: the "Adding a
/// variant" contract's item 3.
pub fn fold_reserved_order_client_ids(records: &[JournalRecord]) -> Vec<(String, u64, u64)> {
    let mut ranges: Vec<(String, u64, u64)> = Vec::new();
    for rec in records {
        if let JournalRecord::DeniedRepeat { repeat, .. } = rec {
            let range =
                (repeat.order_client_id_session.clone(), repeat.reserved_from, repeat.reserved_to);
            if !ranges.contains(&range) {
                ranges.push(range);
            }
        }
    }
    ranges
}

/// The sequence `session` must resume at least at so it never mints inside a range `ranges` reserved: the end of
/// the highest one (0 with none).
pub fn reserved_through(ranges: &[(String, u64, u64)], session: &str) -> u64 {
    ranges.iter().filter(|(s, ..)| s == session).map(|&(_, _, to)| to).max().unwrap_or(0)
}

/// The book-clearing half of [`fold_conditionals`]: apply one journaled intent's effect on book
/// MEMBERSHIP (`MassCancel`/`MarketExit` scoping — the live `apply_intent` arms' exact clear
/// semantics). Every other intent leaves the books untouched (arms/disarms fold from their own
/// records instead — see the caller's doc).
///
/// ⚠ **The reducing verbs' `account`, mirrored as far as a record can carry it.** An account
/// named with NO venue clears NOTHING: the live core refuses that intent rather than reading it as
/// the global clear (`CoreThread::reduce_route_for_account`), so folding it as `(None, None)` would
/// restore books the live session never lost — every protective stop gone after a restart. An
/// account named ON a venue clears that venue's scope, because this fold is single-engine by
/// construction (`replay_from` refuses a multi-engine base) and on one engine a held account's
/// narrowed clear IS the venue scope.
///
/// **Residual, declared:** a labelled intent the live core REFUSED as unheld still clears here.
/// Telling the two apart needs the base engine's route key, and `EngineSnapshot` carries none —
/// the same missing fact `CoreConfig::order_emulation_arms`' residual names. It is reachable only by a
/// frame that passed the node's edge while it could not check (before the core's first publish)
/// or by a caller that bypasses the edge; `vike_tradehub::server::refusal::account_refusal` refuses an
/// unheld account before the Ack otherwise, so no write-ahead record of it is ever made.
///
/// **A MOUNT's own record** (`mount`: its id and who armed each arm) clears only the arms that mount armed, as
/// the live core's mount-scoped clear does (`CoreThread::clear_conditional_scope`'s `owner`): never another
/// mount's, an operator's or another account's stop on the pair. A mass-cancel of a mount whose account did not
/// start is never journaled (it acts on nothing live), so no record here stands for one.
fn fold_intent_scope(
    books: &mut Vec<JournalSnapshotOrderEmulationArm>,
    intent: &vike_model::OrderIntent,
    mount: Option<(MountId, &BTreeMap<OrderIdKey, MountId>)>,
) {
    let owned = |c: &JournalSnapshotOrderEmulationArm| {
        mount.is_none_or(|(id, armed_by)| armed_by.get(&c.arm_id).is_some_and(|&m| m == id))
    };
    let clear = |books: &mut Vec<JournalSnapshotOrderEmulationArm>,
                 venue: Option<vike_model::Venue>,
                 symbol: Option<vike_marketdata::Symbol>| {
        match (venue, symbol) {
            // the global clear: live it is never narrowed (no mount sends one)
            (None, None) => books.clear(),
            (Some(v), None) => books.retain(|c| !(c.terms.venue == v && owned(c))),
            (Some(v), Some(s)) => {
                books.retain(|c| !(c.terms.venue == v && c.terms.symbol == s && owned(c)))
            }
            (None, Some(_)) => {} // the live arm ignores symbol-without-venue
        }
    };
    // WHAT a record cancels is the core's own table (`OrderIntent::cancel_reach`): a scope clears its books; an id names
    // an order or an arm, whose own record (`OrderEmulationDisarmed`) clears the arm.
    use vike_model::OrderIntentCancels as C;
    match intent.cancel_reach() {
        // An account with no venue: refused live, so no clear.
        C::Scope { venue: None, account: Some(_), .. }
        | C::ScopeThenFlatten { venue: None, account: Some(_) } => {}
        C::Scope { venue, symbol, .. } => clear(books, venue, symbol),
        C::ScopeThenFlatten { venue, .. } => clear(books, venue, None),
        C::Ids(_) | C::Nothing => {}
    }
}

/// What the crash TAIL after a base `Snapshot` says about orders, for the boot restore's SNAP-ONLY
/// reading (`vike_core::replay::restore_for_boot` when the refold cannot run): the orders it MINTED and
/// the order client ids a journaled venue event ENDED. Each id is the tail's KEY, of the table it was read under.
pub struct JournalReplayTailFacts {
    /// Every `MintedSubmit` of the tail, in order: the resolved request and the route key it was
    /// lowered onto (`None` for the venue's sole/default account, and on a pre-v16 frame).
    pub minted: Vec<(OrderRequest, Option<vike_model::accounts::account_keys::AccountRef>)>,
    /// Every order client id a journaled event ended ([`Event::ended_order`]).
    pub(crate) terminal: BTreeSet<OrderIdKey>,
    /// Every order client id the tail USED, with its record's `now_ms`: each `MintedSubmit`'s, and each
    /// one a `Command` or `StrategySubmit` named itself (`named_order_client_ids`), answered or not: the tail's half of
    /// the late-retry memory (decision 0270's D7).
    pub used: Vec<(OrderIdKey, i64)>,
}

impl JournalReplayTailFacts {
    /// Whether the tail ended `order_client_id`.
    pub fn ended(&self, order_client_id: OrderIdKey) -> bool {
        self.terminal.contains(&order_client_id)
    }
}

/// [`JournalReplayTailFacts`] of `tail`. Four single-variant LOOKUPS, so the catch-all is the "Adding a variant" contract's item 3 on
/// `JournalRecord` (a new variant that mints or ends an order still does it through a `MintedSubmit` or a journaled
/// venue event, and one that names an id carries an `OrderIntent`).
pub fn tail_facts(tail: &[JournalRecord]) -> JournalReplayTailFacts {
    let mut facts =
        JournalReplayTailFacts { minted: Vec::new(), terminal: BTreeSet::new(), used: Vec::new() };
    for rec in tail {
        match rec {
            JournalRecord::MintedSubmit { request: req, route_key, now_ms, .. } => {
                if !req.order_client_id.is_empty() {
                    facts.used.push((req.order_client_id, *now_ms));
                }
                facts.minted.push((req.clone(), *route_key));
            }
            // `venue_event`, not an `Ingest::Event` pattern: a terminal that came over a gateway's trade
            // link is journaled as an `Ingest::GatewayEvent` (v18) and ended its order all the same.
            // Read as `Event` only, a closed order would restore as open until the first pass.
            JournalRecord::Command { message: msg, now_ms, .. } => {
                if let Some(order_client_id) = msg.venue_event().and_then(Event::ended_order) {
                    facts.terminal.insert(*order_client_id);
                }
                let intent = match msg {
                    Ingest::Command(vike_execution::Command::Order(intent)) => Some(intent),
                    Ingest::Command(vike_execution::Command::OrderOn(routed)) => {
                        Some(&routed.intent)
                    }
                    _ => None,
                };
                for order_client_id in intent.map(named_order_client_ids).unwrap_or_default() {
                    facts.used.push((order_client_id, *now_ms));
                }
            }
            JournalRecord::StrategySubmit { intent, now_ms, .. } => {
                facts.used.extend(named_order_client_ids(intent).into_iter().map(|c| (c, *now_ms)));
            }
            // the held exits a flatten's take dropped (`crates/vike-core/src/runtime/cold/closes.rs`): ended,
            // never sent
            JournalRecord::OrderTakeClose { take, .. } => {
                facts.terminal.extend(take.ended.iter().copied());
            }
            _ => {}
        }
    }
    facts
}

/// The order client ids an intent NAMES itself (a sender's own, never minted, so no `MintedSubmit`
/// records them): a submit's, a batch's, a combo's and an order list's legs'. A bracket's stem is no
/// order id; the legs it derives are minted. EXHAUSTIVE on purpose (no catch-all): a new
/// [`vike_model::OrderIntent`] must decide here whether it carries a sender's id.
fn named_order_client_ids(intent: &vike_model::OrderIntent) -> Vec<OrderIdKey> {
    use vike_model::OrderIntent as I;
    let ids: Vec<OrderIdKey> = match intent {
        I::Submit(req) => vec![req.order_client_id],
        I::SubmitBatch(reqs) => reqs.iter().map(|r| r.order_client_id).collect(),
        I::Combo(spec) => spec.order_client_id.iter().copied().collect(),
        I::OrderList(spec) => spec.legs.iter().filter_map(|l| l.order_client_id).collect(),
        I::Bracket(_)
        | I::Cancel(_)
        | I::CancelBatch(_)
        | I::Modify { .. }
        | I::Confirm(_)
        | I::MassCancel { .. }
        | I::Flatten { .. }
        | I::MarketExit { .. }
        | I::ArmConditional(_)
        | I::DisarmConditional { .. }
        | I::Exercise(_) => Vec::new(),
        // a label and target weights: each child's order client id is minted, so a `MintedSubmit` records it
        I::Rebalance(_) => Vec::new(),
    };
    ids.into_iter().filter(|id| !id.is_empty()).collect()
}

/// The gateway ring cursors a REFOLDED boot restore hands back (journal v18): per route key, where its
/// account's ring stood at the END of the readable journal. `base` is the latest `Snapshot`'s
/// `gateway_cursors` (an account quiet since the checkpoint has no record left in `tail` and keeps
/// the checkpoint's); each `GatewayEvent` of the `tail`, in journal order, then advances its
/// account's cursor by [`EventRingCursor::after`] -- the very rule the live fold applies, so the
/// cursor a restart presents is the one the core would have held had it never stopped.
///
/// Pure over records, like the folds around it. Only the Full refold folds the tail's events into an
/// engine, so only that path may return this: a snap-only restore keeps `base` unadvanced. A single-variant LOOKUP on purpose
/// (`if let`, the item 3 of [`JournalRecord`]'s "Adding a variant" contract): it asks
/// "is this THE gateway event?", not "what is this?".
///
/// **Only an account whose ENGINE is in `engines` advances.** The refold builds its replay core from the
/// base `Snapshot`'s engines alone, so a tail event of an account the `Snapshot` does not know (armed after the
/// last checkpoint, then traded, then a crash) reaches no engine: a cursor past it would tell the
/// gateway the event was applied and it would never send it again. Such an account keeps the `Snapshot`'s
/// cursor, or has none and opens its session fresh (a reconcile then recovers what it can). An engine
/// answers to its `route_key`, the venue id for the venue's default account.
pub fn fold_gateway_cursors(
    base: &[(vike_model::accounts::account_keys::AccountRef, EventRingCursor)],
    engines: &[EngineSnapshot],
    tail: &[JournalRecord],
) -> Vec<(vike_model::accounts::account_keys::AccountRef, EventRingCursor)> {
    // each engine's account read once (`EngineSnapshot::account`): a tombstone is no engine of the replay's book
    let accounts: Vec<vike_model::accounts::account_keys::AccountRef> = engines
        .iter()
        .filter_map(|e| {
            let (key, stand_in) = e.account();
            (!stand_in).then_some(key)
        })
        .collect();
    let mut held = base.to_vec();
    for rec in tail {
        if let JournalRecord::Command { message: Ingest::GatewayEvent(g), .. } = rec
            && accounts.contains(&g.route_key)
        {
            match held.iter().position(|(key, _)| *key == g.route_key) {
                Some(i) => held[i].1 = held[i].1.after(g.cursor),
                None => held.push((g.route_key, g.cursor)),
            }
        }
    }
    held
}

/// **What a mount's closed-trade ledger books from a journal's TAIL** (decision 0271 item 8,
/// `crates/vike-core/src/runtime/mount/closed_trades.rs`'s "A restart"): the venue events after the latest `Snapshot` that
/// the live core booked into a ledger, in journal order. They are journaled as events already and nothing of the
/// ledger is (the `Snapshot` carries its state), so a restart resumes each mount's ledger from the `Snapshot` and books
/// each of these on it through the same call: a fill the engine folded cannot be missing from the ledger.
#[derive(Debug, Clone, PartialEq)]
pub enum TradeClosedTail {
    /// A venue fill the engine folded. `owner` is the mount the journal says minted its order (a
    /// `StrategySubmit` and the `MintedSubmit` after it), `None` where the journal does not say (the core asks
    /// its own ownership table then); `margin_close` when the account-wide margin call released its order (a
    /// `MarginCallLiquidate` no mount owns, and the `MintedSubmit` after it) or its order is a leg of the operator's
    /// `Flatten` or panic button (`FlattenScope::holds_leg`): a liquidation. `booked` is what the
    /// ACCOUNT folded it with, on an account that holds a foreign-quoted symbol ([`closed_tail_booked`]); `None` from
    /// [`closed_tail`], and on every other account, whose fill states its own terms.
    Fill {
        fill: vike_model::events::FillEvent,
        owner: Option<MountId>,
        margin_close: bool,
        booked: Option<AppliedFx>,
    },
    /// The venue's own liquidation of a position, and what the ACCOUNT booked for it as it folded it: the quantity
    /// it closed, the commission it charged and the value it closed with ([`closed_tail_booked`]). `None` from
    /// [`closed_tail`], and for an event no replay core stated.
    Liquidated(vike_model::events::PositionLiquidated, Option<AppliedLiquidation>),
}

/// **What an ACCOUNT booked for one event of a tail, at the moment it folded it**: a fill's contract value and
/// commission (`AppliedFx`), a venue liquidation's quantity, commission and value (`AppliedLiquidation`), which a later
/// read of that account answers at the rate and with the position of the later moment. The replay core that refolds
/// the tail states one per event, in memory (`crates/vike-core/src/replay/refold.rs`'s `run_replay_core` reads them
/// back): nothing of it is journaled.
#[derive(Debug, Clone, PartialEq)]
pub enum TradeClosedTailBooked {
    /// A fill, named by its trade id.
    Fill(TradeId, AppliedFx),
    /// A venue liquidation, named by its own symbol, time and price.
    Liquidated(AppliedLiquidation),
}

/// `tail` ([`closed_tail`]) with what the account booked for each entry put on it: `booked` in the order the replay
/// cores folded the tail, the journal's. An entry takes the first record that names it and each record is taken once,
/// so two events of one name keep their order; an entry no record names keeps `None`. Pure.
pub fn closed_tail_booked(
    mut tail: Vec<TradeClosedTail>,
    booked: Vec<TradeClosedTailBooked>,
) -> Vec<TradeClosedTail> {
    let mut records = VecDeque::from(booked);
    for entry in &mut tail {
        let names = |record: &TradeClosedTailBooked| match (&*entry, record) {
            (TradeClosedTail::Fill { fill, .. }, TradeClosedTailBooked::Fill(id, _)) => {
                fill.trade_id == *id
            }
            (TradeClosedTail::Liquidated(p, _), TradeClosedTailBooked::Liquidated(applied)) => {
                p.symbol == applied.symbol
                    && p.timestamp == applied.timestamp
                    && p.liquidation_price.to_bits() == applied.price.to_bits()
            }
            _ => false,
        };
        let Some(i) = records.iter().position(names) else { continue };
        match (entry, records.remove(i)) {
            (TradeClosedTail::Fill { booked, .. }, Some(TradeClosedTailBooked::Fill(_, fx))) => {
                *booked = Some(fx);
            }
            (
                TradeClosedTail::Liquidated(_, booked),
                Some(TradeClosedTailBooked::Liquidated(applied)),
            ) => *booked = Some(applied),
            // `names` pairs a kind with its own only
            _ => {}
        }
    }
    tail
}

/// The [`TradeClosedTail`] of `tail`, the records after the base `Snapshot` whose `engines` it holds: each venue fill an
/// engine folded (its trade id new to them: in no base engine's `seen_trade_ids` and not earlier in the tail; an
/// empty id folds every time), and each venue liquidation (by the same rule; one with no id folds every time), in
/// journal order. `owners` is the journal's
/// order client id -> mount fold (`fold_order_client_id_origins`). Pure.
pub fn closed_tail(
    tail: &[JournalRecord],
    engines: &[EngineSnapshot],
    owners: &BTreeMap<OrderIdKey, MountId>,
) -> Vec<TradeClosedTail> {
    // the base engines' ids and the tail's, typed in the one table they were read under: an id equals another exactly
    // when their texts are equal
    let seen: HashSet<&TradeId> = engines.iter().flat_map(|e| &e.seen_trade_ids).collect();
    let mut seen_in_tail: HashSet<&TradeId> = HashSet::new();
    let mut seen_liquidation: HashSet<&TradeId> =
        engines.iter().flat_map(|e| &e.seen_liquidation_ids).collect();
    let mut margin_closes: BTreeSet<OrderIdKey> = BTreeSet::new();
    let mut margin_open = false;
    // the operator's forced close whose legs are being journaled (`flatten_window`)
    let mut flatten_open: Option<FlattenScope> = None;
    let mut out = Vec::new();
    for rec in tail {
        // A margin call's release journals its `MintedSubmit` right after it, before any other record.
        let after_margin_call = std::mem::replace(
            &mut margin_open,
            matches!(rec, JournalRecord::MarginCallLiquidate { mount_id: None, .. }),
        );
        flatten_open = flatten_window(flatten_open, rec);
        match rec {
            JournalRecord::MintedSubmit { request: req, .. } if after_margin_call => {
                margin_closes.insert(req.order_client_id);
            }
            JournalRecord::MintedSubmit { request: req, replaces: None, .. }
                if flatten_open.is_some_and(|scope| scope.holds_leg(req)) =>
            {
                margin_closes.insert(req.order_client_id);
            }
            JournalRecord::Command { message: msg, .. } => match msg.venue_event() {
                Some(Event::Fill(f)) => {
                    // new to the base engines and to the tail before it
                    if !seen.contains(&f.trade_id) && seen_in_tail.insert(&f.trade_id) {
                        out.push(TradeClosedTail::Fill {
                            fill: f.clone(),
                            owner: owners.get(&f.order_client_id).copied(),
                            margin_close: margin_closes.contains(&f.order_client_id),
                            booked: None,
                        });
                    }
                }
                Some(Event::PositionLiquidated(p)) => {
                    // an id-less frame (`None`) folds every time and is not deduped; an id is new as a fill's is
                    // (not in the base engines, not earlier in the tail)
                    if p.trade_id.as_ref().is_none_or(|id| seen_liquidation.insert(id)) {
                        out.push(TradeClosedTail::Liquidated(p.clone(), None));
                    }
                }
                // every other event: no ledger books it
                _ => {}
            },
            // every other record: not this fold's business
            _ => {}
        }
    }
    out
}

/// What an operator's journaled forced close reaches: an account `Flatten`'s venue and symbol, a `MarketExit`'s venue
/// (`None`: every one) and every symbol (`None`).
#[derive(Debug, Clone, Copy)]
struct FlattenScope {
    venue: Option<vike_model::Venue>,
    symbol: Option<vike_marketdata::Symbol>,
}

impl FlattenScope {
    /// Whether minted `req` is a leg of this close: a reduce-only market in its scope, as `vike_core`'s `lower_flatten`
    /// mints every one (a modify's replacement, a limit or a stop is none). Pure.
    fn holds_leg(self, req: &OrderRequest) -> bool {
        req.reduce_only
            && req.order_type == vike_model::OrderType::Market
            && self.venue.is_none_or(|v| v == req.venue)
            && self.symbol.is_none_or(|s| s == req.symbol)
    }
}

/// [`closed_tail`]'s window over an operator's forced close after record `rec`, `open` before it: a journaled `Command`
/// of an account `Flatten` or a `MarketExit` (the panic button, whose legs are `Flatten`s) opens it, since its legs are
/// orders no mount minted whose fills the live core booked as a liquidation of what the mounts hold (`vike_core`'s
/// `note_forced_closes`); what that command's own lowering journals keeps it open (each leg's `OrderTakeClose` and
/// `MintedSubmit`, the execution reports, the venue events its pump folded); any other record closes it. Pure.
fn flatten_window(open: Option<FlattenScope>, rec: &JournalRecord) -> Option<FlattenScope> {
    // shortcut: the journal marks no mint as a forced close, so the window is read from the records around it; a
    // reduce-only market minted by an input the journal never writes (a bar) right after a Flatten's own records
    // reads as one of its legs. Journal the forced mark on the `MintedSubmit` (a format step) if a node shows one.
    use vike_execution::Command as C;
    use vike_model::OrderIntent as I;
    let intent = match rec {
        JournalRecord::Command { message: Ingest::Command(C::Order(intent)), .. } => Some(intent),
        JournalRecord::Command { message: Ingest::Command(C::OrderOn(routed)), .. } => {
            Some(&routed.intent)
        }
        _ => None,
    };
    if let Some(intent) = intent {
        return match intent {
            I::Flatten { venue, symbol, .. } => {
                Some(FlattenScope { venue: Some(*venue), symbol: Some(*symbol) })
            }
            I::MarketExit { venue, .. } => Some(FlattenScope { venue: *venue, symbol: None }),
            _ => None,
        };
    }
    match rec {
        JournalRecord::Command { message, .. } if message.venue_event().is_some() => open,
        JournalRecord::MintedSubmit { .. }
        | JournalRecord::OrderTakeClose { .. }
        | JournalRecord::ExecutionReport { .. }
        | JournalRecord::ExecutionReportsUnverified { .. } => open,
        _ => None,
    }
}

#[path = "fold_tests.rs"]
#[cfg(test)]
mod fold_tests;

#[path = "fold_order_client_id_mount_tests.rs"]
#[cfg(test)]
mod fold_order_client_id_mount_tests;
