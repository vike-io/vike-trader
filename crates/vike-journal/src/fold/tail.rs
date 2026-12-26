//! The pure folds of a crash tail: what of the latest `Snapshot`'s books its tail ended or moved. Each takes the
//! `Snapshot`'s rows and the records after it and returns the rows a restore that did not refold that tail still
//! holds (`vike_core::replay`'s snap-only restore), or names what a broken journal loses ([`lost_protection`]).
//! It was `vike_core::replay::boot::tail` until 2026-12-24.

use std::collections::HashMap;

use vike_model::orders::client_id::{OrderIdKey, OrderSessions};

use super::{JournalReplayTailFacts, fold_conditionals, tail_facts};
use crate::{JournalRecord, JournalSnapshotContingency, OrderHeldRelease};

/// A HELD exit (an OTO child kept off the venue until its parent fills) that a broken journal took
/// with it: its mount is told with a terminal reject at boot.
#[derive(Debug, Clone, PartialEq)]
pub struct RestoreLostHeldExit {
    pub order_client_id: vike_model::OrderClientId,
    pub venue: vike_model::Venue,
    pub symbol: vike_marketdata::Symbol,
}

/// What the last readable `Snapshot` (at `index`) and the tail after it held that a broken journal loses:
/// the count of armed conditionals and every held exit.
pub fn lost_protection(
    records: &[JournalRecord],
    index: usize,
    sessions: &OrderSessions,
) -> (usize, Vec<RestoreLostHeldExit>) {
    let JournalRecord::Snapshot { order_emulation_arms: conditionals, contingencies, .. } =
        &records[index]
    else {
        return (0, Vec::new());
    };
    let tail = &records[index + 1..];
    let (books, _) = fold_conditionals(conditionals.clone(), tail);
    let facts = tail_facts(tail, sessions);
    let held = live_contingencies(contingencies, &facts)
        .into_iter()
        .filter_map(|c| {
            let req = c.held_request?;
            Some(RestoreLostHeldExit {
                order_client_id: c.order_client_id,
                venue: req.venue,
                symbol: req.symbol,
            })
        })
        .collect();
    (books.len(), held)
}

/// `contingencies` minus every leg the tail ended or whose parent the tail ended (a filled parent
/// RELEASED its held child to the venue; a dead parent cascaded it away).
pub fn live_contingencies(
    contingencies: &[JournalSnapshotContingency],
    facts: &JournalReplayTailFacts,
) -> Vec<JournalSnapshotContingency> {
    contingencies
        .iter()
        .filter(|c| {
            !facts.ended(&c.order_client_id) && !c.parent.as_ref().is_some_and(|p| facts.ended(p))
        })
        .cloned()
        .collect()
}

/// The latest `Snapshot`'s emulated parents (`Snapshot.emulated`, decision 0275) minus every one its tail ENDED
/// (a journaled `Command::Emulated` end step): the restore when the refold cannot run. Each kept parent's
/// law awaits its child's confirmation, so a child the tail placed is adopted by the reconcile pass, never
/// placed twice. A pure fold of the records.
pub fn live_emulated(
    snap: &[crate::JournalSnapshotOrderEmulation],
    tail: &[JournalRecord],
) -> Vec<crate::JournalSnapshotOrderEmulation> {
    use vike_execution::{Command, Ingest};
    // the keys the records were read into, the `Snapshot`'s table: a parent is ended exactly when its key is
    let ended: Vec<OrderIdKey> = tail
        .iter()
        .filter_map(|r| match r {
            JournalRecord::Command {
                message: Ingest::Command(Command::Emulated(step)), ..
            } if matches!(step.verb, vike_execution::EmulatedVerb::End(_)) => Some(step.parent),
            _ => None,
        })
        .collect();
    snap.iter().filter(|e| !ended.contains(&e.request.order_client_id)).cloned().collect()
}

/// The latest `Snapshot`'s cancel-first modifies (`Snapshot.modifies`) less each whose replacement its tail placed (a
/// `MintedSubmit` naming the old order it `replaces`) and each a tail cancel reached (`TailCancels`, the fold
/// [`live_held_releases`] reads: a cancel naming its old order or the order the operator first named, a mass cancel or
/// a market exit of its account, a mount's of its mount): what a SNAP-ONLY restore hands the next core, which resumes
/// each (`crates/vike-core/src/runtime/apply/modify.rs`'s `restore_modifies`). A modify begun in the tail is in no
/// `Snapshot` and no refold ran it, so it is not resumed. Its old order's own end in the tail is no reason to drop it:
/// that end is what it waits for. A pure fold of the records.
pub fn live_modifies(
    snap: &[crate::JournalSnapshotOrderModify],
    tail: &[JournalRecord],
) -> Vec<crate::JournalSnapshotOrderModify> {
    let placed: Vec<OrderIdKey> = tail
        .iter()
        .filter_map(|r| match r {
            JournalRecord::MintedSubmit { replaces: Some(old), .. } => Some(*old),
            _ => None,
        })
        .collect();
    let cancels = TailCancels::of(tail);
    snap.iter()
        .filter(|m| {
            let (route_key, symbol) = (m.route_key, m.request.symbol);
            !placed.contains(&m.old)
                && !cancels.reaches(m.old, route_key, symbol, m.mount_id)
                && !cancels.reaches(m.root, route_key, symbol, m.mount_id)
        })
        .cloned()
        .collect()
}

/// **What a crash tail's commands cancel**, as the core's own table says it (`OrderIntent::cancel_reach`): the ids a
/// cancel names, the scopes a mass cancel or a market exit's cancel leg empties, and the held orders a journaled
/// `OrderOn` released. ONE fold for every snap-only book that must not bring back what the tail cancelled
/// ([`live_held_releases`], [`live_modifies`]).
struct TailCancels {
    /// The ids a cancel named (by key, under the table the records were read under).
    ids: std::collections::BTreeSet<OrderIdKey>,
    /// The held orders a journaled `OrderOn` released.
    released: std::collections::BTreeSet<OrderIdKey>,
    /// `(route key, symbol, mount)` scopes a mass-cancel or a market exit emptied (`None` = any).
    scopes: Vec<(
        Option<vike_model::accounts::account_keys::AccountRef>,
        Option<vike_marketdata::Symbol>,
        Option<vike_model::MountId>,
    )>,
}

impl TailCancels {
    /// The fold of `tail`. An order names one account, so a venue-scoped cancel reaches the account it was lowered onto
    /// (named by the payload, else by the record's route key, else the venue's default account), never the other
    /// accounts of that venue; only a cancel naming no venue reaches every one. A MOUNT's (a `StrategySubmit`) reaches
    /// only what that mount owns, as the live core's mount-scoped clear does
    /// (`crates/vike-core/src/runtime/apply/exit.rs`'s `lower_mass_cancel`).
    fn of(tail: &[JournalRecord]) -> Self {
        use vike_execution::{Command, Ingest};
        use vike_model::OrderIntent;
        let mut cancels = TailCancels {
            ids: std::collections::BTreeSet::new(),
            released: std::collections::BTreeSet::new(),
            scopes: Vec::new(),
        };
        for rec in tail {
            let (intent, route_key, released, mount) = match rec {
                JournalRecord::Command {
                    message: Ingest::Command(Command::OrderOn(o)), ..
                } => (
                    &o.intent,
                    vike_model::accounts::account_keys::AccountRef::from_word(&o.route_key).ok(),
                    true,
                    None,
                ),
                JournalRecord::Command { message: Ingest::Command(Command::Order(i)), .. } => {
                    (i, None, false, None)
                }
                JournalRecord::StrategySubmit { intent, route_key, mount_id, .. } => {
                    (intent, *route_key, false, Some(*mount_id))
                }
                // every other record: not this fold's business (a single-purpose lookup)
                _ => continue,
            };
            // The account a venue-scoped cancel was lowered onto (the venue typed as the intent holds it).
            let account_of =
                |venue: vike_model::Venue,
                 label: Option<&vike_model::accounts::account_keys::AccountLabel>| {
                    label
                        .map(|&label| vike_model::accounts::account_keys::AccountRef {
                            venue,
                            label,
                        })
                        .or(route_key)
                        .unwrap_or(vike_model::accounts::account_keys::AccountRef::sole_account_of(
                            venue,
                        ))
                };
            // A held order's own release ends its hold; otherwise WHAT a record cancels is the core's own table
            // (`OrderIntent::cancel_reach`): the ids it names, or a scope (a mass cancel's, a market exit's cancel leg).
            if let OrderIntent::Submit(req) = intent
                && released
            {
                cancels.released.insert(req.order_client_id);
                continue;
            }
            match intent.cancel_reach() {
                vike_model::OrderIntentCancels::Ids(keys) => {
                    cancels.ids.extend(keys.iter().copied())
                }
                vike_model::OrderIntentCancels::Scope { venue, symbol, account } => {
                    cancels.scopes.push((venue.map(|v| account_of(v, account)), symbol, mount));
                }
                vike_model::OrderIntentCancels::ScopeThenFlatten { venue, account } => {
                    cancels.scopes.push((venue.map(|v| account_of(v, account)), None, mount));
                }
                vike_model::OrderIntentCancels::Nothing => {}
            }
        }
        cancels
    }

    /// Whether a tail cancel reached the order keyed `key` on account `route_key` and `symbol`, owned by mount `owner`
    /// (`None`: no mount's): a cancel naming it, or a scope it lies in. A release is not a cancel ([`Self::released`]).
    fn reaches(
        &self,
        key: OrderIdKey,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: vike_marketdata::Symbol,
        owner: Option<vike_model::MountId>,
    ) -> bool {
        self.ids.contains(&key)
            || self.scopes.iter().any(|(k, s, m)| {
                k.is_none_or(|k| k == route_key)
                    && s.is_none_or(|s| s == symbol)
                    && m.is_none_or(|m| owner == Some(m))
            })
    }
}

/// The latest `Snapshot`'s rebalances (`Snapshot.rebalances`) moved by every `Command::Rebalance` step its tail
/// journaled, in order: a step's state replaces its mount's law of its id (or files a new one), an end takes it out.
/// The book is keyed by `(mount_id, id)` (decision 0313: `vike_model::RebalanceRequest::id`), and a format-37 record,
/// written before the ids (id `None`), by its mount alone: one rebalance a mount. The book a replay core of the tail
/// holds, and what the next core works again (`crates/vike-core/src/runtime/rebalance.rs`'s `restored_rebalances`, spec
/// §3.3): the same answer whether the refold ran or not, so both restores take it. A pure fold of the records.
///
/// A rebalance its strategy ASKED (its write-ahead `StrategySubmit { intent: Rebalance }`) that no step for its mount
/// and id followed was never accepted: the node went down before its boundary. It is filed in its first phase, ahead
/// of its mount's law in flight, so the restarted core ends it at its first boundary by the node, `restart before
/// planning` its error's words, nothing sent (spec §3.3's first row).
pub fn live_rebalances(
    snap: &[crate::JournalSnapshotRebalance],
    tail: &[JournalRecord],
) -> Vec<crate::JournalSnapshotRebalance> {
    use vike_execution::{Command, Ingest, RebalanceVerb};
    let mut book = snap.to_vec();
    let mut asked: Vec<(vike_model::MountId, vike_model::RebalanceRequest)> = Vec::new();
    for r in tail {
        // one lookup of the two records that move the book (`JournalRecord`'s single-variant lookups)
        let step = match r {
            JournalRecord::StrategySubmit {
                mount_id,
                intent: vike_model::OrderIntent::Rebalance(request),
                ..
            } => {
                asked.push((*mount_id, (**request).clone()));
                continue;
            }
            JournalRecord::Command {
                message: Ingest::Command(Command::Rebalance(step)), ..
            } => step,
            _ => continue,
        };
        // one rebalance of a mount names another: by its id, a format-37 one (no id) by its mount alone
        let same = |id: Option<vike_model::OrderStrategyId>| step.id.is_none() || id == step.id;
        // a step of the mount under the request's id: its boundary took it (accepted, or refused and ended)
        asked.retain(|(mount_id, request)| !(*mount_id == step.mount_id && same(request.id)));
        // the law of that mount and id (the core's own key, `apply_rebalance_step`'s)
        let at = book.iter().position(|b| b.mount_id == step.mount_id && same(b.id));
        match (&step.verb, at) {
            // a state replaces the law, and keeps the children the law already placed
            (RebalanceVerb::State(law), Some(i)) => book[i].law = law.clone(),
            (RebalanceVerb::State(law), None) => book.push(crate::JournalSnapshotRebalance {
                mount_id: step.mount_id,
                label: step.label.clone(),
                id: step.id,
                law: law.clone(),
                children: Vec::new(),
            }),
            (RebalanceVerb::Children(placed), Some(i)) => {
                book[i].children.extend(placed.iter().cloned());
            }
            (RebalanceVerb::Children(_), None) => {}
            (RebalanceVerb::End(_), Some(i)) => {
                book.remove(i);
            }
            (RebalanceVerb::End(_), None) => {}
        }
    }
    for (mount_id, request) in asked {
        let (label, id) = (request.label.clone(), request.id);
        let law = vike_execution::rebalance::RebalanceLaw {
            request,
            phase: vike_execution::rebalance::RebalancePhase::Clearing,
            waiting: Vec::new(),
            children: Vec::new(),
            wanted: Vec::new(),
            at_plan: Vec::new(),
            at_release: Vec::new(),
            notes: Vec::new(),
            restarted: false,
        };
        // a state that does not encode reads as one that does not read: it ends in words, nothing sent
        let law = law.to_document();
        let at = book.iter().position(|b| b.mount_id == mount_id).unwrap_or(book.len());
        let row =
            crate::JournalSnapshotRebalance { mount_id, label, id, law, children: Vec::new() };
        book.insert(at, row);
    }
    book
}

/// The latest `Snapshot`'s held orders (`held_releases`) minus every one its tail released (a journaled
/// `OrderOn` of its order client id, `crates/vike-core/src/runtime/cold/held_release.rs`; a plain submit reusing the order
/// client id was refused, so it does not count), cancelled by order client id, ended by a venue event, or ended by a
/// mass-cancel or market exit of ITS account: what a SNAP-ONLY restore holds again. An order names one account, so a
/// venue-scoped cancel reaches the held orders of the account it was lowered onto (named by the payload, else by the
/// record's route key, else the venue's default account), never the other accounts of that venue; only a cancel
/// naming no venue reaches every one. A MOUNT's (a `StrategySubmit`) reaches only the held orders that mount minted
/// (`owners`: order client id -> mount id), as the live core's mount-scoped clear does
/// (`crates/vike-core/src/runtime/apply/exit.rs`'s `lower_mass_cancel`). An order the tail held is lost with the tail
/// like every tail mint (its owning mount hears the reconcile pass's verdict on it). A pure fold of the records.
pub fn live_held_releases(
    held: &[OrderHeldRelease],
    tail: &[JournalRecord],
    owners: &HashMap<vike_model::OrderClientId, vike_model::MountId>,
    sessions: &OrderSessions,
) -> Vec<OrderHeldRelease> {
    let facts = tail_facts(tail, sessions);
    // by KEY, as the tail's records carry them (under `sessions`, the table they were read under): nothing rendered
    let cancels = TailCancels::of(tail);
    held.iter()
        .filter(|h| {
            let r = &h.request;
            if cancels.released.contains(&r.order_client_id) {
                return false;
            }
            // its text for the ownership file's map and the tail's ended set, both kept by text
            let c = sessions.render(r.order_client_id);
            let owner = owners.get(&c).copied();
            !facts.ended(&c) && !cancels.reaches(r.order_client_id, h.route_key, r.symbol, owner)
        })
        .cloned()
        .collect()
}

/// **What the flattens still out at the end of `tail` had taken** (D6, `crates/vike-core/src/runtime/watchdog/closes.rs`):
/// the base `Snapshot`'s, then each tail `OrderTakeClose`, its close bound to the first `MintedSubmit` after it when that
/// is a reduce-only order on the take's symbol and side minted at the take's own moment (the leg is minted right after
/// its take, by the same call at the same `now`, and nothing mints between; a crash between the two leaves the next
/// process's own mints unbound to it). A take settled before the crash is in none: its settle asks for a `Snapshot` at
/// the same boundary (`RARE_MOUNT_SNAP_DUE`), and one lost with that `Snapshot` settles again, finding its
/// effects in place.
pub fn takes_after(
    snap: &[crate::JournalOrderTakeClose],
    tail: &[JournalRecord],
) -> Vec<crate::JournalOrderTakeClose> {
    let mut takes = snap.to_vec();
    let mut unbound = None;
    for rec in tail {
        match rec {
            JournalRecord::OrderTakeClose { now_ms, take, .. } => {
                takes.push(take.clone());
                unbound = Some((takes.len() - 1, *now_ms));
            }
            JournalRecord::MintedSubmit { now_ms, request: r, .. } => {
                if let Some((at, taken_ms)) = unbound.take()
                    && *now_ms == taken_ms
                    && r.reduce_only
                    && r.side == takes[at].side
                    && r.symbol == takes[at].symbol
                {
                    takes[at].order = Some(r.order_client_id);
                }
            }
            _ => {}
        }
    }
    takes
}

#[path = "tail_tests.rs"]
#[cfg(test)]
mod tail_tests;
