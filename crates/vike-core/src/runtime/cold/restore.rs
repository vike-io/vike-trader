//! ORDER RESTORE at the reconcile pass: after a restart, the orders a previous session left
//! resting go back into the engine registry, and the mounts that own them hear what became of them.
//!
//! The hook is [`CoreThread::restore_orders_at_pass`], called once per pass from
//! `crates/vike-core/src/runtime/cold/reconcile.rs`'s `reconcile_reports`, AFTER the pass's engine is
//! resolved and BEFORE `reconcile_compute` diffs the venue's reports against the registry, so an
//! order adopted here is a known local order to that diff and raises no `UnknownOrder`.
//!
//! # What it reads
//!
//! - [`CoreCold::restored_orders`], the orders the ownership file remembers, each with its step
//!   ([`OrderStageRestore`]): the ones NOT JUDGED yet, of a MOUNTED slot or of a mount not mounted yet (one whose
//!   mount has a [`CoreCold::pending_owners`] row), in that order (`CoreThread::restored_in_order`).
//! - This pass's open-order and fill reports, as the fold received them in
//!   [`ReconcileReports`]. A FAILED fetch never reaches this code: in
//!   `crates/vike-tradehub-core/src/reconcile_manager/manager.rs`'s `run_pass_at` the `fetch_mass_status` error arm
//!   `continue`s and sends no command,
//!   so every pass seen here is a successful fetch and the planner's "the venue reports nothing"
//!   reading of an empty list is sound. No per-pass state is needed for that.
//!
//! The verdicts are `vike_execution::recon::plan_restore`'s, whose module doc holds every rule; this file
//! only supplies its scope and applies its plan. It plans by KEY: the
//! pass's rows arrive keyed (the bridge parsed each id once, or the lease reader on a gatewayhub link), the restored
//! entries were keyed once where the ownership file loaded (`assemble.rs`'s `assemble_core`), both under the core's one
//! session table, and a row this file renames in place (the translation step, the venue-order-id join) gets the ref's
//! key. The ownership store (`restored_orders`) is by that key, and the plan's verdicts come back
//! with their refs' keys (`RestorePlan::gone_keys` and its twins): no text the core holds is parsed back. The file and
//! the notes are told the line's text.
//!
//! # The translation step (a venue whose reports do not echo our order client id)
//!
//! A venue may name an order on the wire by a HASH of the order client id, and a restart empties the bridge's
//! registry of those hashes, so its reports carry a hash this crate cannot invert and cannot compute (vike-core
//! sits below the bridge, and the bridge may not read the ownership file). The core therefore asks
//! the pass's client, per restored entry, `ExecutionClient::wire_id_for` (by the entry's key); for the entries that
//! answer `Some`, it rewrites THIS pass's order and fill reports in place (wire id back to order client id, and
//! the venue-native symbol back to the entry's unified symbol) before planning, and the same
//! rewritten vectors go on to `reconcile_compute`, so the existing `MissingFill` path books a fill
//! under the real order client id and `mount_for_order` finds its mount. A client with the default `None` makes
//! the map empty and the pass reads exactly as it did. Once the plan adopts an order, and before the registry
//! write, the client is told `(order client id, unified symbol, the report's venue order id)` through
//! `ExecutionClient::adopt_restored`, so its own wire state (its hash registry, its order client id -> asset map
//! and the order's venue id) matches what the session that placed the order would hold.
//!
//! **The venue-order-id join** (the order twin of the planner's fill join): a venue whose rows carry
//! no order client id of ours (a venue order table with no field for one) lists a resting order as
//! `order_client_id: None` after a restart of BOTH daemons, since the bridge that named it died too.
//! After the wire translation, `vike_execution::recon::name_by_venue_order_id` names such a row in place
//! by the venue order id the ownership line learned at the acknowledgement (same symbol, one ref per
//! id), so the planner adopts it, the diff reads it as ours, and the client is taught the order WITH
//! that id, which is what lets the bridge name it from then on. ⚠ It runs only where this venue's
//! restore is open (`CoreConfig::restore_venue_gate`): such a venue (`crates/vike-venues/src/venue_restore.rs`'s
//! `VENUE_ID_RESTORE_VENUES`) opens only with its own demo smoke of the round trip, as every row does. ⚠ Only restored entries are translated here, and only on a pass that has some.
//! A later pass reads what the client reports: a hashing venue's own reconcile client
//! names a row it knows by our order client id, and a hash it does not know stays the venue's. Which venues
//! translate: `crates/vike-venues/src/venue_restore.rs`'s `WIRE_ID_RESTORE_VENUES`.
//!
//! # The scope of a pass
//!
//! One pass reads one (venue, account). The scope's venue is the pass's venue; its account is the
//! engine's account LABEL TEXT (`spawn.rs`'s `label_on_venue` of the pass's route key: `None` for the venue's
//! default account) and its symbols are the symbols the engine of this route serves (`symbol` plus
//! `extra_symbols`), never every mount's. That is the same spelling `OrderOwnerEntry::account` was
//! written in at mint (`CoreThread::minted_facts`: the label text of the book the order went to, `None` for
//! the default account), which is what lets the planner compare the two with `==`. An entry for another account,
//! another venue, a symbol this engine does not serve or without venue and symbol facts is not
//! judged: it stays for a later pass.
//!
//! # A symbol the client was not told about is HELD (decision 0174)
//!
//! The venue's silence about an order is only an answer for a symbol the pass's client FETCHED. The
//! engine serves its mounted symbol, its declared legs and the symbols admitted on demand
//! (decision 0173), but a reconcile client reads an admitted symbol only after it was told the engine
//! admitted it, and it may not have been (the lease could not answer the symbol's facts at boot, or the
//! gatewayhub restarted alone and its new daemon knows nothing). So when the pass carries a list
//! (`ReconcileReports::admitted_symbols`), an ON-DEMAND symbol of the engine that is not on it is
//! taken out of the scope: its restored orders are neither adopted from a report that cannot list
//! them nor declared gone, they stay in `restored_orders` and in the file, and ONE note per order
//! (`CoreCold::restore_unread`, an edge set) says so; the first pass whose client has been told judges
//! them. A report that does list the order still adopts it, and a terminal one still proves it
//! closed. The mounted symbol and a declared leg are judged either way, and a pass with no list
//! (`None`: a client that keeps none, a journal written before the field) judges the engine's symbols
//! as it always did. The list is journaled with the pass, so a replay takes the same verdicts. The
//! pass's DIFF reads the same set (`CoreThread::unread_symbols`): its two local-side sweeps skip the
//! local orders and positions of a symbol the client was not told about (`vike_execution::recon::diff_scoped`),
//! so no `OrphanLocalOrder` or `OrphanLocalPosition` row is held for what the client could not have seen.
//!
//! # Silence is UNPROVEN, and an order is gone only on proof (decision 0192)
//!
//! The venue not listing a restored order proves nothing on its own: a page the read did not cover,
//! a kind it does not list, a fill row that names its order by an id the entry did not know. So an
//! absent entry is returned by the planner as UNPROVEN, not gone: it is neither adopted nor told
//! to a mount, it stays in `restored_orders` (its step `OrderStageRestore::Unproven`) and in the file, and ONE note
//! per order says so. A later pass resolves it by:
//!
//! - a report that lists it (ADOPT) or reports it closed (GONE: a terminal report is proof);
//! - a fill of it, matched by its order client id OR by the venue order id the ownership file learned at the
//!   acknowledgement (`OrderOwnerRecord::VenueId`, `OrderOwnerEntry::venue_order_id`, same symbol): FILLED
//!   WHILE DOWN, so the strategy is never told "cancelled" about an order that traded;
//! - or [`RESTORE_QUIET_PASSES`] QUIET passes: passes in which it was in scope and absent, whose
//!   fill window opened at or after the first such pass (`ReconcileReports::since`), so the
//!   lookback in which a fill could have shown has gone by that many times. The core counts them
//!   (`restore_refs`, `hold_unproven`) and the planner reads the count (`quiet_passes`). A bounded
//!   window is read as no shorter than [`RESTORE_MIN_QUIET_SPAN_MS`] (ten minutes of wall clock), so
//!   a one-millisecond `reconcile_lookback_ms` cannot make three passes seconds apart a proof.
//!
//! What this still cannot see (residuals, named in `docs/ops/reconcile-on-restart.md`): a read the
//! venue truncated or paged away (the quiet passes then retire the order after about the lookback,
//! an hour by default), and a fill older than the lookback (invisible to every pass).
//!
//! **The KIND twin of the symbol rule.** An entry whose recorded kind is a TRIGGER kind (stop,
//! stop-limit, take-profit) is declared gone by silence only when the pass's client claims to list
//! trigger orders (`ReconcileReports::lists_trigger_orders`, from `ReconcileClient::lists_trigger_orders`,
//! default `false`): the venue may keep a stop where the client does not look, so without the claim
//! the entry stays UNPROVEN for good (until a report, a fill or the time-to-live resolves it). An
//! entry that records NO kind (a line written before the field) may be a stop, so it is judged as a
//! trigger kind: an old plain limit on a client that does not claim stays held until the file's
//! thirty-day time-to-live. The claim is journaled with the pass. **The PROTECTION hold:** on a venue that keeps a
//! reduce-only order as a price on a filled order, which a restarted client cannot name
//! (`crates/vike-venues/src/venue_restore.rs`'s `PROTECTION_HOLD_RESTORE_VENUES`, read here for the pass's venue, so
//! nothing new is journaled), a REDUCE-ONLY entry is held the same way, claim or no claim, and its step's `kind_listed`
//! says so, so a resumed modify of it never reads the silence as its end
//! (`vike_execution::recon::kind_is_listed` is the one law).
//!
//! # What each verdict does
//!
//! - **ADOPT** (the order client id is still resting at the venue). The report goes into the engine registry
//!   through `Engine::reregister_orders` (insert-only, no event, no journal record), with
//!   the limit price, the trigger price, the `reduce_only` flag and the lifetime the entry carries (a
//!   venue report carries no flag and no lifetime, and states a price or a trigger only where its
//!   bridge reads one, which then stands: the remembered one fills only a price the report left
//!   unset): they come from the entry's `own` line in the ownership
//!   file, written at the mint, and from the JOURNAL for a line that lacks them or an order a modify moved
//!   (decision 0127 amends decision 0120's verdict 8), so a box with NO journal restores them too, the
//!   order's engine row (`OrderFacts::row`) is set for a non-primary engine, the pass's fill rows inside the report's
//!   filled quantity are marked as folded (`Engine::mark_adopted_fills`: the report's figure already holds
//!   them, and a venue's later replay of one must not add it again), and the owning mount is sent a
//!   synthetic `OrderAccepted` through the ONE lane real order events use: it is pushed on
//!   the engine's `order_events` buffer, which `dispatch_applied_fills` delivers right after the
//!   command, so the id stamp (the id the restore filed the order under, decision 0313), the per-mount routing and the
//!   `on_order_event` call are exactly a real event's. It is a liveness confirmation (a restored `SpreadMaker` side stays
//!   unverified until a non-terminal event of its id or a fill arrives) and nothing else: it reaches neither the
//!   journal nor the account/registry fold. The entry leaves `restored_orders`, and only AFTER the
//!   registry holds the order.
//! - **GONE** (the venue reports it closed, or it stayed absent for the quiet passes above, and no
//!   fill in the window). The
//!   mount is sent a synthetic `Canceled { cause: GoneAtRestart }` (`RESTORE_GONE_REASON`'s case) through the same lane,
//!   which stamps the restored order's id on the event and retires it from the mount's index; the
//!   ownership entry is forgotten in the file at once (`OrderOwnerRecord::Forget`; the linger prune
//!   writes a harmless second one) and leaves `restored_orders`.
//! - **FILLED WHILE DOWN** (a fill report in the window, by order client id or venue order id, or the venue
//!   reports it filled). Neither
//!   adopted nor gone: the pass's existing `MissingFill` path owns the fill. The entry's step becomes
//!   `OrderStageRestore::FilledWhileDown`, which no pass counts again; the file entry, the order's mount
//!   (`OrderFacts::mount`) and the id stay, and the ordinary terminal path or the time-to-live retires them (the entry
//!   leaves the store at the order's terminal prune). That terminal path is the fill of
//!   it the book folds (the pass's booking or the stream's) that takes the last of what was left of it: the entry's
//!   `remaining` (the journal's quantity less its fills, else the `own` line's quantity), less what a terminal row of
//!   the pass says never filled (the step's `left`), so every partial fill before it reaches the mount
//!   under the order's id; an entry that knows no quantity ends at its first fill. No registry holds the order, so
//!   `dispatch_applied_fills` tells its mount `Filled` under its id ONCE (the step's `told`), as
//!   a completing live fill would, so the maker never cancels an order that traded (a demo account, 2026-11-25).
//!   The hook RETURNS the keys of the orders it spent this way, and the pass books their fills at once when they are stamped
//!   after the restored journal's last record and before the account's first venue link start (decisions
//!   0043 and 0120, amended twice on 2026-11-20: `crates/vike-core/src/runtime/cold/reconcile.rs`'s
//!   `book_own_fills_filled_while_down` holds the limits). The step remembers them
//!   (`CoreThread::spent_filled_of_key`), and a later pass books such an order's fill whatever its stamp, on
//!   a venue whose stream and history share the trade id (the shutdown seam, agreed 2026-11-22).
//!
//! # A mount that is not mounted yet
//!
//! An entry of a mount id no slot carries (`OrderStageRestore::AwaitsMount`, its mount's row in `pending_owners`) is
//! judged like the others, with two differences, both signed off: an ADOPTED order goes into the registry (so the
//! diff does not call it external) and nobody is told, and a GONE order is only forgotten (file and
//! store, plus the note) because there is no mount to tell. The entry of an adopted
//! order stays (`AwaitsMount { adopted: true }`), so that when a mount of that id lands it binds the order's id and
//! ownership as always, and the NEXT pass confirms the order to the new mount (it is then a mounted slot's `Restored`
//! entry and already in the registry: delivered, not counted again); the one judge of a venue's restored order is its
//! pass. A PAPER book has no pass: each order of the mount on a paper book is settled AT the bind
//! (`boot_restore.rs`'s `restored_paper_orders_gone_at_boot`: confirmed while the book rests it, told its end if it
//! ended first, gone if the book never held it). A waiting entry that filled while
//! down is left alone and uncounted: spending it would lose the bind, and counting it each pass
//! would repeat. A waiting mount's row goes at the pass's end once nothing of it is left to judge and it holds no
//! ledger and no id floor. A fill of a waiting entry that the STREAM delivers (the account folds it at once, and no
//! pass books it again) is folded into its mount's row: its ledger, its ownership line and the closed-trade ledger
//! the journal holds for that id (`crates/vike-core/src/runtime/cold/order_events.rs`'s
//! `fold_unbound_fill`), so the bind hands over what its own order did. The pass after the bind then ends such an
//! order for its new mount: the fill it lists that the book already folded takes its part of what is left of the order
//! (`CoreThread::restore_filled`).
//!
//! The pseudo mount `vike_model::MountId::PROTECTIVE_STOP` holds an OPERATOR's resting order
//! (the control door, the GUI Trade window, a bracket ticket) that the boot restore filed there: a
//! protective stop or a plain limit. No mount ever binds it, and the pass adopts it silently like
//! a waiting mount's entry, so it is a known local order (cancellable by order client id, visible in the order table).
//! Unlike those it is judged at its adoption (`OrderStageRestore::Adopted`), so a settled book
//! keeps the cheap early return below. Only a `demo` or `live` engine adopts one (decision 0192
//! verdict 6, amended on 2026-11-01; an adopted order is reachable by every
//! registry-driven cancel, as before the restart): the boot files only such a book's order, and the
//! pass releases the entries of a `paper` engine, and a stop's on a client that lists no trigger
//! orders (`release_operator_stops`; a released entry the pass's report lists TERMINAL is over, and
//! its line is forgotten in the file).
//!
//! An ADOPTED operator's order that later ENDS (canceled, filled or expired, seen by the engine) has
//! its line forgotten at once, by the registry's verdict and not by a mount's event buffer: see
//! `crates/vike-core/src/runtime/cold/order_events.rs`'s `forget_ended_operator_stops`.
//!
//! # Cost
//!
//! Pass cadence, never the per-message fold. A pass for a venue with nothing restored, with the venue
//! gate off or with the operator switch on costs one flag read, one test of the rare word
//! (`RARE_RESTORED_ORDERS`) and, past both, a function-pointer call.
//! With entries, one pass builds one ref per entry and the plan; the mount delivery then stamps each event off the
//! order's facts (one load), a restart-time cost bounded by the orders a previous session left resting.
//!
//! `src/runtime/cold/restore.rs` is the ONE consumer of `restored_orders` at a PASS (a mounted slot's entries and a
//! waiting mount's). At BOOT `runtime/cold/boot_restore.rs`
//! spends exactly two kinds of entry (one on a PAPER book under `CoreConfig::restored_paper_orders_gone`: adopted, its mount
//! hearing `Accepted`, when the boot rested it again from the journal's registry, else gone; and a held exit a broken
//! journal lost), and an ADOPT puts the entry's limit price, trigger price, `reduce_only` flag and lifetime (its `own` line's, the journal's where the line
//! lacks them or a modify moved the order) on what the venue report leaves unset (decision 0127). ⚠ **Silence is NOT proof (decision 0192):** an entry the report does not list is UNPROVEN
//! and becomes gone only by a terminal report, by `RESTORE_QUIET_PASSES` quiet passes, or never, for a trigger kind on a client
//! that does not claim to list trigger orders. ⚠ Only restored entries are translated, so on a translating venue a
//! LATER pass reads what its client reports: our order client id for an order the account's client knows, the venue's
//! own id for one it does not (which venues translate: their bridges' pages). A second pass over the same reports is a no-op. The gate is
//! `CoreConfig::restore_venue_gate` (default: `vike_venues`'s `restores_orders` table, a row turns on
//! only after its demo smoke) plus `restore_orders_off`; a test opens the gate with `|_| true`, nothing
//! else may open it (the live root only LOWERS it, below). ⚠ Entries of a mount that is not mounted yet (`AwaitsMount`) are adopted into the
//! registry without telling anyone (the entry stays for its mount to bind, and the pass after
//! the bind confirms it to the new mount; a paper book's is settled at the bind), and their GONE verdict only forgets;
//! a waiting entry that
//! filled while down is left uncounted.
//! ⚠ **A restored order keeps its own id, so no refusal guards it from a new place** (decision 0313): a new place
//! takes the mount's next id, above every restored one, and never reaches the restored order's address, so the old
//! refusal of a submit over a restored, unjudged order (and its fail-open window) is gone. A maker that re-quotes
//! while its restored quote waits for the first pass may rest a second quote beside it until the pass adopts the
//! first; the strategy holds both ids.
//! ⚠ **The first pass still has a deadline: the restored-stop hold** (`vike_venues::venue_restore::RESTORED_STOP_HOLD_MS`,
//! `crates/vike-core/src/runtime/cold/core_held.rs`'s module doc). `MAX_RECONCILE_STARTUP_DELAY_MS`, half of it, is the ceiling `vike-config`
//! enforces on `config.reconcile_startup_delay_ms` at the write and at the load;
//! `the_startup_delay_bound_is_half_the_stop_hold` holds the two together, so neither moves alone.
//! ⚠ **A refused reconcile closes the venue gate.** `flags.reconcile_off` starts no driver, so no pass ever comes
//! and a restored entry would wait on a promise nothing keeps. The live root therefore closes `restore_venue_gate`
//! for every venue on that verdict (`crates/vike-tradehub/src/reconcile_config.rs`'s `restore_venue_gate`, in
//! `live_runtime_with`'s `CoreConfig` literal): the entry waits as for a table-off venue, nothing is held for it,
//! and `note_gated_restores` says so once per venue. It is the gate and not `restore_orders_off` because that switch
//! also skips `restored_paper_orders_gone_at_boot`, which a paper maker on such a box still needs. It rescues no
//! order: the order stays resting at the venue, unknown to the engine, which is what `flags.reconcile_off` has always
//! cost (and what `restore_orders_off` costs too).
//! ⚠ **A strategy's cancel of a restored order before the first pass sends nothing.** If
//! `strategies/market_making/spread_maker.rs`'s `RESTORED_QUOTE_VERIFY_MS` runs out before the first pass, the
//! maker's cancel by the restored order's id resolves to its order client id but `Engine::cancel_order_with_intent`
//! sends nothing for an order the registry does not hold (a venue's book gets no restored order at boot; only a paper book's rest again), so the venue order is untouched
//! and the pass's `Accepted` under its id hands the side back.
//! `a_cancel_by_id_of_a_restored_order_waits_for_the_pass_to_register_it` pins it: a change that lets a cancel reach
//! a registry-less order, or puts a venue book's restored orders into the registry at boot, must re-open this. It leaves no ring
//! line per such cancel, only one note per boot. ⚠ **That silence is the STRATEGY's
//! cancel only.** An OPERATOR's cancel of an order no registry holds (`Command::Order`) is said:
//! `crates/vike-core/src/runtime/refusals/unheld.rs`'s `report_unheld_cancel` (its doc is the contract), called from `dispatch`'s `Command::Order` arm (through `crates/vike-core/src/runtime/cold/apply.rs`'s `enter_operator_order`) and
//! nowhere else. It sends nothing to the venue and changes no cancel; `runtime/tests/unheld_cancel.rs` pins both halves, so lowering that
//! call into `apply_intent_routed` would make every maker pull one line per tick. ⚠ **The ONE verb that does send a cancel for a held row** is
//! `Command::CancelReconcileOrder` (`vike-trader trade reconcile cancel <id>`, decision 0196 rule (b); the same file's `cancel_reconcile_order`,
//! whose doc lists its checks): `demo` tier only, ONE `ExecutionClient::cancel`, never journaled, no strategy, GUI or MCP constructor, and
//! it folds nothing and removes no row (the next pass clears it). ⚠ **It tells the client the row's symbol FIRST**
//! (`ExecutionClient::adopt_restored`, FIFO ahead of the cancel), because a per-symbol router bridge (its page says so) sends a cancel
//! of an order client id it never heard to the MOUNTED symbol and reads the venue's "unknown order" there as gone. **Only where
//! `row_symbol_is_taught` says so** (its doc is the rule, over two `vike_venues` tables: only a venue whose restore is open and whose
//! reports echo our order client id is taught; `crates/vike-core/src/runtime/tests/unheld_cancel/reconcile_cancel.rs`'s
//! `the_teaching_reaches_the_venues_whose_restore_is_open_and_whose_reports_echo_the_order_client_id`). The twin
//! is the same file's `announce_recovered_orders`, reached from `confirm_reconcile` only, for a re-registered journal-divergence order (no production root supplies a journal view today). Which venues it is proven on (demo, 2026-10-24) and which are still unproven is
//! `docs/ops/reconcile-on-restart.md`'s "Resolving what the engine holds".

use super::*;
use vike_execution::execution_engine::OrderEventOut;
use vike_execution::recon::{
    RESTORE_MIN_QUIET_SPAN_MS, RESTORE_QUIET_PASSES, RestorePlan, RestoreScope, RestoredOrderRef,
    kind_is_listed, name_by_venue_order_id, plan_restore_ranked, reports_by_key,
};
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{FillReport, OrderEvent, OrderEventKind, OrderStatusReport};
use vike_venues::venue_restore::PROTECTION_HOLD_RESTORE_VENUES;

/// **Where a restored order stands in the core's process**: the ONE stored step of each entry of
/// [`CoreCold::restored_orders`], beside its ownership line. What is no step happens in one call and the entry leaves
/// the store in it: a held exit the journal lost, a paper book's order kept, ended or gone at a boot, a join or its
/// mount's bind, adopted
/// (a mount's), gone, or ended with no verdict (its prune, its mount's unmount, an operator's order released). Every
/// class of step reads it through ONE `match`, [`Self::matched`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum OrderStageRestore {
    /// The ownership file brought it back after a restart; its mount is mounted and its account runs, and it waits for
    /// its account's first pass. An operator's order (`MountId::PROTECTIVE_STOP`, which no mount binds) waits here too.
    Restored,
    /// As `Restored`, but its account did not start: its mount waits on the account's placeholder, and its account's
    /// join makes it `Restored` (`late_join.rs`'s `restore_awaiting_rows`).
    AwaitsAccount,
    /// Its mount is not mounted (it has no slot): its mount's bind files it under its slot. `adopted`: a pass (a venue
    /// book) or the paper law (a paper book) already put it in its engine's registry, unknown to any mount; a pass that
    /// resolves its unproven hold gives it back from that registry. A HINT, read by no judge: the bind settles EVERY
    /// paper book's entry of its mount, adopted or not (`cold/mount_runtime.rs`'s `mount_strategy_runtime`; the boot
    /// may have found no book for it), and a venue's waits for its pass.
    AwaitsMount { adopted: bool },
    /// A pass found it absent, and silence is no proof (decision 0192): `first_ms`, the core clock of the first pass
    /// that found it so (a later pass counts as QUIET only if its fill window opened at or after it,
    /// `ReconcileReports::since`); `quiet`, the quiet passes counted so far (`RESTORE_QUIET_PASSES` make it gone);
    /// `kind_listed`, the latest pass's client reads the order's KIND (`vike_execution::recon::kind_is_listed`), so its
    /// silence may become an answer, and the venue's own answer to a cancel of it is one (`apply/modify.rs`'s resumed
    /// modify). Where it waits (a slot's, a mount's to come, an operator's) is read from its line, never stored.
    Unproven { first_ms: i64, quiet: u32, kind_listed: bool },
    /// An operator's order a pass adopted (no mount owns it), or a stopped strategy's adopted to be cancelled
    /// (`CoreThread::share_stopped`): it lives until it ends, when its line is forgotten
    /// (`runtime/cold/order_events.rs`'s `forget_ended_operator_stops`).
    Adopted,
    /// A pass found it FILLED WHILE DOWN (a slot's order): `left`, what its fills must still take before its mount
    /// hears `Filled` (`OrderOwnerEntry::remaining`, less what the venue's terminal row says never filled; `None`,
    /// unknown, and its first fill ends it); `told`, its mount heard `Filled`. Kept past its pass for the shutdown
    /// seam's booking (`reconcile.rs`'s `book_own_fills_filled_while_down`), until its order's terminal prune.
    FilledWhileDown { left: Option<f64>, told: bool },
}

impl OrderStageRestore {
    /// **The ONE `match` on a restored order's step** (no `_` arm: a step added later answers here or does not
    /// compile): its class, the bit of [`CoreThread::rare`] its entry holds (`core_thread.rs`'s `RareRestore`), which
    /// every reader of the store asks. Per class, the three questions:
    /// - [`RARE_RESTORED_ORDERS`], NOT JUDGED yet. What RESTS: maybe the order at its venue, unproven; nothing in a
    ///   registry from the restore, but `AwaitsMount { adopted: true }`. What is SENT: nothing. What is HEARD: the
    ///   verdict when it comes (`Accepted`, `Canceled` for `GoneAtRestart` or `PaperLostAtRestart`, `Rejected` for a
    ///   lost held exit), and the once-per-order notes; nothing while it waits.
    /// - [`RARE_RESTORE_FILLED`], filled while down. RESTS: maybe what is left; no registry holds it. SENT: nothing.
    ///   HEARD: its fills, then `Filled` once (`told`).
    /// - [`RARE_OPERATOR_STOPS`], an operator's order adopted. RESTS: in its engine's registry. SENT: nothing (a
    ///   stopped strategy's: its cancel, once). HEARD: nothing; the file forgets it at its end.
    ///
    /// How often: once per restored entry a reader of the store looks at (a pass, a boot, a join, a prune, a cancel
    /// or a modify past the store's bits of the rare word); never in a run that restored no order.
    pub(crate) fn matched(&self) -> u64 {
        use OrderStageRestore as S;
        match self {
            S::Restored | S::AwaitsAccount | S::AwaitsMount { .. } | S::Unproven { .. } => {
                RARE_RESTORED_ORDERS
            }
            S::FilledWhileDown { .. } => RARE_RESTORE_FILLED,
            S::Adopted => RARE_OPERATOR_STOPS,
        }
    }
}

/// What one applied plan did, for the counters and the note.
#[derive(Default)]
struct Applied {
    /// Orders newly written into the registry.
    adopted: u64,
    /// Mount deliveries queued: a mount told its restored order is alive.
    confirmed: u64,
    /// GONE verdicts.
    gone: u64,
    /// Of those, the ones whose mount is not mounted (nobody told).
    gone_unmounted: u64,
    /// FILLED-WHILE-DOWN entries newly counted.
    filled: u64,
    /// The order client ids this pass acted on.
    touched: Vec<OrderClientId>,
}

/// What a pass says about how far its reports' SILENCE can be trusted, besides the reports: the
/// parts of `ReconcileReports` the restore reads.
pub(in crate::runtime) struct ReconcilePassFacts<'a> {
    /// `ReconcileReports::since`: where the pass's fill window opened (ms; `0` = unbounded).
    pub(in crate::runtime) since: i64,
    /// `ReconcileReports::admitted_symbols`: the on-demand symbols the pass's client was told about
    /// (`None`: it keeps no list).
    pub(in crate::runtime) admitted: Option<&'a [String]>,
    /// `ReconcileReports::lists_trigger_orders`: the client claims its open-order read lists the
    /// venue's trigger kinds.
    pub(in crate::runtime) lists_trigger_orders: bool,
}

/// The (venue, account) one pass reads, as an ownership entry names it (`account`: `None` for the venue's
/// default account).
#[derive(Clone, Copy)]
struct PassAccount {
    venue: vike_model::Venue,
    account: Option<AccountLabel>,
}

/// A planner ref's identity as the core compares it, row for row with the refs (which carry the planner's words).
#[derive(Clone, Copy)]
struct RefTerms {
    venue: Option<vike_model::Venue>,
    account: Option<AccountLabel>,
    symbol: Option<Symbol>,
    /// A line this build cannot read (`OrderOwnerEntry::unread`): no pass's.
    unread: bool,
}

impl RefTerms {
    /// The planner's applicability, by value: a ref of another venue or account is not this pass's
    /// (an entry naming no venue or no account applies to every one), and an unread line is none's, as its words
    /// are to the planner.
    ///
    /// How often: up to twice per restored order not judged yet, per delivered reconcile pass (the wire-id join
    /// and the unread hold).
    fn applies(self, pass: PassAccount) -> bool {
        !self.unread
            && self.venue.is_none_or(|v| v == pass.venue)
            && (self.account.is_none() || self.account == pass.account)
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The symbols engine `index` admitted on demand that this pass's client was NOT told about
    /// (`admitted`: `ReconcileReports::admitted_symbols`): it did not fetch them, so the venue's silence
    /// about them is not an answer (see "The scope of a pass"). Empty unless the pass carries a list.
    /// The restore planner and the pass's diff (`vike_execution::recon::diff_scoped`) read the SAME set.
    ///
    /// How often: once per delivered reconcile pass for its diff (`reconcile_reports`), and once more while a
    /// restored order is not judged yet.
    pub(in crate::runtime) fn unread_symbols(
        &self,
        index: usize,
        admitted: Option<&[String]>,
    ) -> Vec<Symbol> {
        admitted.map_or_else(Vec::new, |told| {
            // the lease's words, read once here
            let told: Vec<Symbol> = told.iter().map(|t| Symbol::new(t)).collect();
            let e = self.engine(index);
            e.extra_symbols()
                .iter()
                .copied()
                .filter(|s| {
                    e.gate.limits.grid_row(*s).is_some_and(|g| g.on_demand) && !told.contains(s)
                })
                .collect()
        })
    }

    /// The restore hook of one reconcile pass; the module doc is the contract. `index` is the pass's
    /// engine, `venue` the exchange it read and `account_key` the route key of its account (the
    /// venue itself for a venue's sole account). The rows carry their keys, parsed by the bridge under the core's
    /// table: a row it renames in place gets the ref's key. Returns the keys of the orders of a MOUNTED slot it
    /// judged FILLED WHILE DOWN this pass (`Self::restore_filled`).
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`; past its two tests only while a
    /// restored order is not judged yet.
    pub(in crate::runtime) fn restore_orders_at_pass(
        &mut self,
        index: usize,
        venue: vike_model::Venue,
        account_key: AccountRef,
        orders: &mut [OrderStatusReport],
        fills: &mut [FillReport],
        facts: ReconcilePassFacts<'_>,
    ) -> Vec<OrderIdKey> {
        if self.hot.config.restore_orders_off || self.rare & RARE_RESTORED_ORDERS == 0 {
            return Vec::new();
        }
        if !(self.hot.config.restore_venue_gate)(venue) {
            return Vec::new();
        }
        // An engine whose key is not a legal account of this venue cannot be named in a scope.
        let Some(label) = label_on_venue(account_key, venue) else {
            return Vec::new();
        };
        // the pass's account as an ownership entry names it: the default account by no label
        let pass = PassAccount { venue, account: Some(label).filter(|l| !l.is_default()) };
        let unread = self.unread_symbols(index, facts.admitted);
        // vike-execution's planner is said in the ownership file's words: the scope and the refs leave as text here
        let scope = {
            let e = self.engine(index);
            RestoreScope {
                venue: venue.word().to_string(),
                account: label.text().map(str::to_string),
                symbols: std::iter::once(e.symbol)
                    .chain(e.extra_symbols().iter().copied())
                    .filter(|s| !unread.contains(s))
                    .map(|s| s.to_string())
                    .collect(),
                lists_trigger_orders: facts.lists_trigger_orders,
                holds_protections: PROTECTION_HOLD_RESTORE_VENUES.contains(&venue),
            }
        };
        self.release_operator_stops(index, pass, facts.lists_trigger_orders, orders);
        // The ownership file's ids with the keys they were given where the file loaded: the planner joins them to the
        // rows by key.
        let (refs, terms, restored_keys) = self.restore_refs(facts.since);
        // The rows rewritten to our ids BEFORE the planner reads them (applicability the planner's own: a ref of another
        // venue or account is not this pass's), so the plan adopts them and the caller's diff reads them as ours.
        let applies = |at: usize| terms[at].applies(pass);
        let by_key =
            self.join_pass_rows(index, &scope, applies, (&refs, &restored_keys), orders, fills);
        let plan = plan_restore_ranked(&scope, &refs, &restored_keys, &by_key, fills);
        self.hold_unread(pass, account_key, &unread, (&refs, &terms, &restored_keys), &plan);
        self.hold_unproven(index, venue, account_key, &scope, &plan);
        let filled = self.apply_restore_plan(index, venue, account_key, &plan, (&*orders, &*fills));
        // a waiting mount's row goes once nothing of it is left: no order to judge, no ledger, no id floor (its bind
        // resumes its counter above that, decision 0313); the paper law's rule too, `boot_restore.rs`'s
        // `restored_paper_orders_gone_at_boot`
        if self.rare & RARE_PENDING_OWNERS != 0 {
            let store = &self.cold.restored_orders;
            self.cold.pending_owners.with(&mut self.rare, |t| {
                t.retain(|mid, p| {
                    p.ledger.is_some()
                        || p.ids_floor.is_some()
                        || store
                            .values()
                            .any(|(o, s)| o.mount_id == mid && s.matched() == RARE_RESTORED_ORDERS)
                })
            });
            // a stopped strategy's id the pass left with nothing is forgotten (decision 0113's verdict 5)
            let parked: Vec<MountId> = self
                .cold
                .pending_owners
                .iter()
                .filter(|(_, p)| p.parked)
                .map(|(id, _)| id)
                .collect();
            for id in parked {
                self.share_forget_when_done(id);
            }
        }
        filled
    }

    /// After pass `index`'s restore, on the LIVE core: the modify chains a `Snapshot` carried onto its engine
    /// (`vike_execution::OrderChainMembers`) that it holds no unended member of are forgotten, so they ride no later
    /// `Snapshot`, unless the chain is still owed: the pass's venue reports one of its orders resting (`orders`, the
    /// head an `UnknownOrder` row will hold once its streak confirms it), a held `UnknownOrder` row names one, or a
    /// restored entry of the ownership file not judged yet does (a mounted slot's or a waiting mount's). Those stores
    /// are asked by each chain's members' keys (`OrderChainMembers::keys_of`), each entry by the key its line was given
    /// where the file loaded: no text rendered or parsed. A replay core asks none of it (the caller): it judges no
    /// restore, so its rows are the live core's or more, never fewer. Cold: the caller asks it only while the engine
    /// holds a row.
    ///
    /// How often: once per delivered reconcile pass of a live core whose engine holds a modify chain
    /// (`reconcile_reports`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn forget_unowed_chains(
        &mut self,
        index: usize,
        orders: &[OrderStatusReport],
    ) {
        let rows = (self.cold.reconcile_alerts.values())
            .filter(|h| h.kind == vike_model::ReconcileDivergenceKind::UnknownOrder)
            .filter_map(|h| h.reported_order.as_ref().map(|o| o.order_client_id));
        let resting =
            orders.iter().filter(|o| !o.status.is_terminal()).filter_map(|o| o.order_client_id);
        let mut owed: Vec<OrderIdKey> = rows.chain(resting).collect();
        if self.rare & RARE_RESTORED_ORDERS != 0 {
            let chains = self.engine(index).chains();
            let max_gen = self.chain_keys_cap();
            let restored = &self.cold.restored_orders;
            for root in chains.roots() {
                owed.extend(chains.keys_of(root, max_gen).filter(|&k| {
                    restored.get(k).is_some_and(|(_, s)| s.matched() == RARE_RESTORED_ORDERS)
                }));
            }
        }
        self.engine_mut(index).forget_unowed_chains(&owed);
    }

    /// The step of the restored order keyed `key` while it is [`OrderStageRestore::Unproven`] (a pass found it absent).
    ///
    /// How often: once per look of a modify a restart cut at its old order (`cold/modify.rs`'s `resume_told`);
    /// one bit read while no restored order waits.
    pub(crate) fn unproven_of_key(&self, key: OrderIdKey) -> Option<&OrderStageRestore> {
        if self.rare & RARE_RESTORED_ORDERS == 0 {
            return None;
        }
        let (_, stage) = self.cold.restored_orders.get(key)?;
        matches!(stage, OrderStageRestore::Unproven { .. }).then_some(stage)
    }

    /// Whether [`CoreCold::restored_orders`] holds the entry keyed `key` NOT JUDGED yet and of a mounted slot (its
    /// mount has no [`CoreCold::pending_owners`] row: a waiting mount's or an operator's order has one), out of line:
    /// an order-cadence caller asks it only past [`RARE_RESTORED_ORDERS`].
    ///
    /// How often: once per cancel, modify or rebalance look at an order no registry holds, while a restored order
    /// is not judged yet (`RARE_RESTORED_ORDERS`).
    #[cold]
    #[inline(never)]
    pub(crate) fn restored_holds_key(&self, key: OrderIdKey) -> bool {
        self.cold.restored_orders.get(key).is_some_and(|(o, s)| {
            s.matched() == RARE_RESTORED_ORDERS
                && !self.cold.pending_owners.contains_key(o.mount_id)
        })
    }

    /// A test's [`Self::unproven_of_key`] of the restored order named `order_client_id`.
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn unproven_named(
        &self,
        order_client_id: &OrderClientId,
    ) -> Option<&OrderStageRestore> {
        self.unproven_of_key(self.key_lookup(order_client_id.as_str())?)
    }

    /// A test's look at the restored entry named `order_client_id`, while [`Self::restored_holds_key`] says so (a
    /// mounted slot's, not judged yet; [`CoreCold::restored_orders`] is by key).
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn restored_named(
        &self,
        order_client_id: &(impl AsRef<str> + ?Sized),
    ) -> Option<&vike_execution::order_owners::OrderOwnerEntry> {
        let key = self.key_lookup(order_client_id.as_ref())?;
        let (entry, _) = self.cold.restored_orders.get(key)?;
        self.restored_holds_key(key).then_some(entry)
    }

    /// Whether a restored entry is named `order_client_id` ([`Self::restored_named`]).
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn restored_has(&self, order_client_id: &(impl AsRef<str> + ?Sized)) -> bool {
        self.restored_named(order_client_id).is_some()
    }

    /// Whether a pass spent the restored order keyed `key` as FILLED WHILE DOWN
    /// ([`OrderStageRestore::FilledWhileDown`]): one bit read while none was. Out of line: the fill path reaches it.
    ///
    /// How often: once per fill row a reconcile pass matches to an order no registry holds, and once per look of
    /// a modify a restart cut; never on a run's own fill path.
    #[cold]
    #[inline(never)]
    pub(crate) fn spent_filled_of_key(&self, key: OrderIdKey) -> bool {
        self.rare & RARE_RESTORE_FILLED != 0
            && self
                .cold
                .restored_orders
                .get(key)
                .is_some_and(|(_, s)| s.matched() == RARE_RESTORE_FILLED)
    }

    /// Say, once per order, which restored orders this pass could not prove gone (the module doc,
    /// "Silence is UNPROVEN"), and keep the count that turns enough quiet passes into a proof. They
    /// stay in `restored_orders` and in the file and no mount is told. Each becomes
    /// [`OrderStageRestore::Unproven`]: the first pass that finds one absent sets it (and the note names it), every
    /// later one stores the quiet count the planner was handed (`restore_refs` computed it, this pass
    /// included when its fill window opened after the first) and whether its client reads the order's kind
    /// (`scope`'s, `vike_execution::recon::kind_is_listed`: the trigger claim and the protection hold; its `kind_listed`);
    /// an order a pass resolves (adopted, gone, filled) gets its step back
    /// (a mounted slot's or an operator's `Restored`, a waiting mount's `AwaitsMount`, adopted while pass `index`'s
    /// engine holds it), before the plan's verdict sets its last, so a later hold is announced again.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn hold_unproven(
        &mut self,
        index: usize,
        venue: vike_model::Venue,
        account_key: AccountRef,
        scope: &RestoreScope,
        plan: &RestorePlan,
    ) {
        let now = self.hot.config.clock.now_ms();
        // an adopted report's order by the key its report carried; a gone or filled entry by its line's key; each
        // with whether the pass's engine holds it (a pass adopted it before its hold)
        let resolved: Vec<(OrderIdKey, bool)> =
            (plan.adopt.iter().filter_map(|r| r.order_client_id))
                .chain(plan.gone_keys.iter().copied())
                .chain(plan.filled_keys.iter().copied())
                .map(|key| (key, self.engine(index).registry.contains_key(&key)))
                .collect();
        let pending = &self.cold.pending_owners;
        let mut fresh: Vec<OrderClientId> = Vec::new();
        self.cold.restored_orders.with(&mut self.rare, |store| {
            for (key, adopted) in resolved {
                if let Some((o, stage @ OrderStageRestore::Unproven { .. })) = store.get_mut(key) {
                    // a mounted slot's or an operator's, else a waiting mount's
                    let bound =
                        o.mount_id == MountId::PROTECTIVE_STOP || !pending.contains_key(o.mount_id);
                    *stage = match bound {
                        true => OrderStageRestore::Restored,
                        false => OrderStageRestore::AwaitsMount { adopted },
                    };
                }
            }
            for (r, &key) in plan.unproven.iter().zip(&plan.unproven_keys) {
                let kind_listed = kind_is_listed(scope, r);
                match store.get_mut(key) {
                    Some((_, OrderStageRestore::Unproven { quiet, kind_listed: listed, .. })) => {
                        *quiet = r.quiet_passes;
                        *listed = kind_listed;
                    }
                    Some((_, stage)) if stage.matched() == RARE_RESTORED_ORDERS => {
                        *stage =
                            OrderStageRestore::Unproven { first_ms: now, quiet: 0, kind_listed };
                        fresh.push(r.order_client_id.clone());
                    }
                    _ => {}
                }
            }
        });
        if fresh.is_empty() {
            return;
        }
        let note = NoteCoreRestore::Unproven {
            venue,
            account: account_key,
            count: fresh.len(),
            quiet: RESTORE_QUIET_PASSES,
            orders: super::boot_restore::sample(&fresh),
        };
        tracing::warn!(target: "vike_core::reconcile", "{note}");
        self.say_restore(note);
    }

    /// An operator's order (an entry of the pseudo mount) is adopted by a pass only for a `demo` or
    /// `live` engine (decision 0192 verdict 6, amended by the owner on 2026-11-01), and a STOP only
    /// where its client lists trigger orders: a client that does not can neither prove such a stop
    /// still rests nor find it again, so an entry nobody can judge is not kept waiting (a limit it
    /// lists like every client, so a limit stays). The boot files only a `demo` or `live` book's order
    /// of an open venue (`merge_journal_owners`), but the ownership file can outlive a tier change and
    /// the claim is the pass's, so the pass asks again. The entries of THIS pass's (venue, account)
    /// are released from memory otherwise (the file keeps its line until its time-to-live), with ONE
    /// note. The exception is an entry the pass's own report lists in a TERMINAL state: the venue says
    /// it is over (a terminal report is proof, as for any restored order), so nothing remains to wait
    /// for and the file forgets its line, with a note of its own.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn release_operator_stops(
        &mut self,
        index: usize,
        pass: PassAccount,
        lists_trigger_orders: bool,
        orders: &[OrderStatusReport],
    ) {
        let paper = self.engine(index).tier == vike_model::AccountTier::Paper;
        // the pseudo mount's row stands while one of its orders waits (the pass's end drops it)
        if !paper && lists_trigger_orders
            || !self.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP)
        {
            return;
        }
        let mut released: Vec<(OrderIdKey, OrderClientId)> = Vec::new();
        self.cold.restored_orders.with(&mut self.rare, |store| {
            store.retain(|key, (o, stage)| {
                if o.mount_id != MountId::PROTECTIVE_STOP || stage.matched() != RARE_RESTORED_ORDERS
                {
                    return true;
                }
                // on a venue book only a trigger kind goes (a line with no kind may be one)
                let judged = paper || o.order_type.as_ref().is_none_or(|k| k.is_trigger());
                let ours = judged && o.venue == Some(pass.venue) && o.account == pass.account;
                if ours {
                    released.push((key, o.order_client_id.clone()));
                }
                !ours
            })
        });
        // a released entry by the key its line was given where it loaded: the rows are asked by it, the file and the
        // note are told its text
        let (ended, released): (Vec<_>, Vec<_>) = released.into_iter().partition(|&(key, _)| {
            orders.iter().any(|o| o.order_client_id == Some(key) && o.status.is_terminal())
        });
        let ended: Vec<OrderClientId> = ended.into_iter().map(|(_, c)| c).collect();
        let released: Vec<OrderClientId> = released.into_iter().map(|(_, c)| c).collect();
        let venue = pass.venue;
        if !ended.is_empty() {
            for order_client_id in &ended {
                self.record_owner(vike_execution::order_owners::OrderOwnerRecord::Forget {
                    order_client_id: order_client_id.clone(),
                });
            }
            let (count, orders) = (ended.len(), super::boot_restore::sample(&ended));
            let note = NoteCoreRestore::OperatorOrdersEnded { venue, count, orders };
            tracing::warn!(target: "vike_core::reconcile", "{note}");
            self.say_restore(note);
        }
        if !released.is_empty() {
            let (count, orders) = (released.len(), super::boot_restore::sample(&released));
            let note = if paper {
                NoteCoreRestore::OperatorOrdersOnPaper { venue, count, orders }
            } else {
                NoteCoreRestore::OperatorOrdersUnlisted { venue, count, orders }
            };
            tracing::warn!(target: "vike_core::reconcile", "{note}");
            self.say_restore(note);
        }
    }

    /// Say, once per order, which restored orders this pass could not judge because their symbol was
    /// not read: an admitted symbol whose facts the lease could not answer, or a gatewayhub that
    /// restarted and has not been told yet. They stay in `restored_orders` (and in the file), so the
    /// first pass whose client has been told judges them. An order client id that is no longer held (adopted,
    /// gone, or its symbol read again) leaves the edge set, so a later hold is announced again. `refs` come with their
    /// keys (row for row, keyed where the pass read them), the adopted rows' kind.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn hold_unread(
        &mut self,
        pass: PassAccount,
        account_key: AccountRef,
        unread: &[Symbol],
        (refs, terms, restored_keys): (&[RestoredOrderRef], &[RefTerms], &[OrderIdKey]),
        plan: &RestorePlan,
    ) {
        let spent = |key: OrderIdKey| {
            plan.adopt.iter().any(|a| a.order_client_id == Some(key))
                || plan.gone_keys.contains(&key)
                || plan.filled_keys.contains(&key)
        };
        let mut held: Vec<(OrderClientId, OrderIdKey)> = refs
            .iter()
            .zip(terms)
            .zip(restored_keys)
            .filter(|&((_, t), &key)| {
                t.applies(pass) && t.symbol.is_some_and(|s| unread.contains(&s)) && !spent(key)
            })
            .map(|((r, _), &key)| (r.order_client_id.clone(), key))
            .collect();
        // in the file's words' order for the note; one per order (one key per text)
        held.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        held.dedup_by(|a, b| a.1 == b.1);
        // kept by number: each held one numbered here, by the key its line was given, when nothing numbered it yet
        let numbered: Vec<(OrderClientId, OrderCoreId)> = held
            .into_iter()
            .map(|(c, key)| {
                let n = self.intern_order_key(None, key, &c);
                (c, n)
            })
            .collect();
        let mut now_held = vike_execution::OrderSlotSet::default();
        for &(_, n) in &numbered {
            now_held.insert(n);
        }
        let fresh: Vec<OrderClientId> = self.cold.restore_unread.with(&mut self.rare, |u| {
            u.retain(&mut |n| now_held.contains(n));
            numbered.into_iter().filter(|&(_, n)| u.insert(n)).map(|(c, _)| c).collect()
        });
        if fresh.is_empty() {
            return;
        }
        // shortcut: past `vike_errors::MAX_LIST_ITEMS` symbols the note lists `…` for the rest, until the kit has a
        // list kind that holds every one
        let note = NoteCoreRestore::HeldUnread {
            venue: pass.venue,
            account: account_key,
            count: fresh.len(),
            symbols: vike_errors::List::texts(unread),
            orders: super::boot_restore::sample(&fresh),
        };
        tracing::warn!(target: "vike_core::reconcile", "{note}");
        self.say_restore(note);
    }

    /// **One pass's rows joined to restored refs, in place, then ranked one per key**: the order restore's join, which a
    /// restored flatten take reads its own orders through too (`cold/closes.rs`'s `takes_read`), so a step
    /// added here reaches both. In order:
    /// 1. the translation step (decision 0121): a client whose reports name an order by a function of its order client
    ///    id ([`ExecutionClient::wire_id_for`], each ref asked by its key, `restored_keys` row for row, each answer the
    ///    wire id's key in the core's table, which the client keyed) has the rows rewritten back to the order client id
    ///    ([`translate_wire_ids`]);
    ///    a client with the default (`None`) pays one trait call per ref and nothing else. A wire id two refs give names
    ///    the later one;
    /// 2. a row that names no order client id (fxcm, IG after a restart of both daemons) is named by the venue order id
    ///    the ref learned (`vike_execution::recon::name_by_venue_order_id`);
    /// 3. the rows ranked one per key, a live one over a terminal duplicate (`vike_execution::recon::reports_by_key`).
    ///
    /// `applies(at)`: may the pass judge ref `at` (its position in `refs`)? The caller's diff reads the same rewritten rows.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet, and once per pass
    /// that reads a restored flatten take's orders (`cold/closes.rs`'s `takes_read`).
    pub(in crate::runtime) fn join_pass_rows<'o>(
        &self,
        index: usize,
        scope: &RestoreScope,
        applies: impl Fn(usize) -> bool,
        (refs, restored_keys): (&[RestoredOrderRef], &[OrderIdKey]),
        orders: &'o mut [OrderStatusReport],
        fills: &mut [FillReport],
    ) -> std::collections::BTreeMap<OrderIdKey, (&'o OrderStatusReport, vike_model::OrderStatus)>
    {
        let engine = self.engine(index);
        let mut wire = vike_execution::OrderKeyMap::default();
        for (at, &key) in restored_keys.iter().enumerate() {
            if !applies(at) {
                continue;
            }
            if let Some(w) = engine.client.wire_id_for(key, engine.registry.sessions()) {
                wire.insert(w, at);
            }
        }
        if !wire.is_empty() {
            translate_wire_ids(&wire, refs, restored_keys, orders, fills);
        }
        name_by_venue_order_id(scope, refs, restored_keys, orders);
        reports_by_key(orders)
    }

    /// One planner ref per restored entry: the mounted ones first, then the pending ones (an entry
    /// of a mount id no slot carries yet), each order client id once. A ref carries the kind, the `reduce_only` flag
    /// (the planner's protection hold reads it) and the venue id the ownership file learned, and the quiet passes
    /// counted for it: the passes before this one,
    /// plus this one if its fill window (`since`) opened at or after the first pass that found the
    /// order absent (`since <= 0` is an unbounded window, which covers every fill there ever was).
    /// A bounded window is READ as no shorter than [`RESTORE_MIN_QUIET_SPAN_MS`] (ten minutes): a
    /// tiny `reconcile_lookback_ms` must not turn three passes seconds apart into a proof, so the
    /// pass counts only once that span has gone by since the first silence. Each ref comes with its entry's key, row
    /// for row (the one its line was given where it loaded).
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn restore_refs(&self, since: i64) -> (Vec<RestoredOrderRef>, Vec<RefTerms>, Vec<OrderIdKey>) {
        let reach = match since {
            ..=0 => i64::MAX,
            _ => since.min(self.hot.config.clock.now_ms() - RESTORE_MIN_QUIET_SPAN_MS),
        };
        let (mut refs, mut terms, mut keys) = (Vec::new(), Vec::new(), Vec::new());
        for (key, o, stage) in self.restored_in_order() {
            // the planner's words, the entry's line's (an unread line's own, which no scope names)
            let (venue, account) = o.venue_account_words();
            let quiet_passes = match stage {
                OrderStageRestore::Unproven { first_ms, quiet, .. } => {
                    quiet + u32::from(reach >= first_ms)
                }
                _ => 0,
            };
            refs.push(RestoredOrderRef {
                order_client_id: o.order_client_id.clone(),
                venue,
                symbol: o.symbol.map(|s| s.to_string()),
                account,
                order_type: o.order_type.clone(),
                venue_order_id: o.venue_order_id.clone(),
                quiet_passes,
                reduce_only: o.reduce_only,
            });
            let unread = o.unread.is_some();
            terms.push(RefTerms { venue: o.venue, account: o.account, symbol: o.symbol, unread });
            keys.push(key);
        }
        (refs, terms, keys)
    }

    /// **The restored orders NOT JUDGED yet, in the order the notes and the planner read them**: a mounted slot's
    /// first, in the store's order (the bind files a waiting mount's at the end, as a mounted slot's always was), then
    /// each waiting mount's (its [`CoreCold::pending_owners`] row, in mount-number order: an operator's order waits
    /// under one too), in the store's order. Each with its key and its step. Cold: a pass, a boot or a join asks it.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet, and once or twice
    /// per boot, account join or mount bind (`boot_restore.rs`).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn restored_in_order(
        &self,
    ) -> Vec<(OrderIdKey, &vike_execution::order_owners::OrderOwnerEntry, OrderStageRestore)> {
        let pending = &self.cold.pending_owners;
        let not_judged: Vec<_> = (self.cold.restored_orders.iter())
            .filter(|(_, (_, s))| s.matched() == RARE_RESTORED_ORDERS)
            .map(|(key, (o, s))| (key, o, *s))
            .collect();
        let mut walk: Vec<_> = not_judged
            .iter()
            .copied()
            .filter(|&(_, o, _)| !pending.contains_key(o.mount_id))
            .collect();
        for mid in pending.keys() {
            walk.extend(not_judged.iter().copied().filter(|&(_, o, _)| o.mount_id == mid));
        }
        walk
    }

    /// Apply `plan`; see the module doc for each verdict. Returns what [`Self::restore_filled`] spent.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn apply_restore_plan(
        &mut self,
        index: usize,
        venue: vike_model::Venue,
        account_key: AccountRef,
        plan: &RestorePlan,
        (orders, fills): (&[OrderStatusReport], &[FillReport]),
    ) -> Vec<OrderIdKey> {
        let mut done = Applied::default();
        self.restore_adopt(index, plan, fills, &mut done);
        self.restore_gone(index, plan, orders, &mut done);
        let filled = self.restore_filled(index, plan, (orders, fills), &mut done);

        self.cold.restore_counters.restored_orders_adopted += done.adopted;
        self.cold.restore_counters.restored_orders_gone += done.gone;
        self.cold.restore_counters.restored_orders_filled_while_down += done.filled;
        if done.adopted + done.confirmed + done.gone + done.filled == 0 {
            return filled; // a repeat pass: every verdict was already applied
        }
        done.touched.sort_unstable();
        done.touched.dedup();
        self.say_restore(NoteCoreRestore::PassApplied {
            venue,
            account: account_key,
            adopted: done.adopted,
            told: done.confirmed,
            gone: done.gone,
            gone_unmounted: done.gone_unmounted,
            filled: done.filled,
            orders: super::boot_restore::sample(&done.touched),
        });
        filled
    }

    /// ADOPT: registry write, engine row, and the owning mount's liveness confirmation. A stopped strategy's order (its
    /// stop's cancel had not landed at the crash) is adopted as an operator's and cancelled in one batch.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn restore_adopt(
        &mut self,
        index: usize,
        plan: &RestorePlan,
        fills: &[FillReport],
        done: &mut Applied,
    ) {
        if plan.adopt.is_empty() {
            return;
        }
        let fresh: Vec<OrderStatusReport> = plan
            .adopt
            .iter()
            .filter(|r| {
                r.order_client_id.is_some_and(|key| !self.engine(index).registry.contains_key(&key))
            })
            .cloned()
            .collect();
        let sessions = Arc::clone(self.hot.engine.registry.sessions());
        // Tell the client BEFORE the registry write, so the first WS event or fill of a restored
        // order it receives already resolves (a client with no restart-lost state ignores this).
        let announced: Vec<vike_execution::RestoredOrder> =
            fresh.iter().filter_map(vike_execution::RestoredOrder::of_report).collect();
        if !announced.is_empty() {
            self.engine_mut(index).client.adopt_restored(&announced, &sessions);
        }
        // The REMEMBERED terms of each adopted order (the ownership line, else the journal:
        // decision 0127, closing decision 0120's verdict 8): a venue report carries no `reduce_only`
        // flag and no lifetime, and a limit or trigger price only where its bridge reads one, so the
        // rebuilt registry entry could rest at no price, a stop would forget that it is a reduce-only
        // one at its level, and a modify that sends the lifetime would re-place it as `GTC`. A price
        // the report stated stands (the venue's own); the memory fills one it left unset.
        // Read before the entries are spent below;
        // the venue still decides that the order exists, the memory only says where it rested and what
        // it was. A lifetime nothing remembers stays `lifetime_unknown`, which refuses such a modify.
        // each entry beside the key its report carried: its line is found by that key, the one it was given at load
        let terms: Vec<(OrderIdKey, vike_execution::order_owners::OrderOwnerEntry)> = announced
            .iter()
            .filter_map(|&vike_execution::RestoredOrder { order_client_id: key, .. }| {
                Some((key, self.cold.restored_orders.get(key)?.0.clone()))
            })
            .collect();
        done.adopted = self.engine_mut(index).reregister_orders(&fresh) as u64;
        self.engine_mut(index).mark_adopted_fills(&fresh, fills);
        for (key, entry) in terms {
            if let Some(order) = self.engine_mut(index).registry.get_mut(&key) {
                if order.request.price.is_none() {
                    order.request.price = entry.price;
                }
                if order.request.trigger_price.is_none() {
                    order.request.trigger_price = entry.trigger_price;
                }
                order.request.reduce_only |= entry.reduce_only;
                if let Some(lifetime) = entry.time_in_force {
                    order.request.time_in_force = lifetime;
                    order.request.gtd_expiry = entry.gtd_expiry;
                    order.lifetime_unknown = false;
                }
            }
        }
        let mut cancel: Vec<OrderIdKey> = Vec::new();
        for r in &plan.adopt {
            let Some(key) = r.order_client_id else { continue };
            let order_client_id = &sessions.render(key);
            if fresh.iter().any(|f| f.order_client_id == Some(key)) {
                done.touched.push(order_client_id.clone());
            }
            // The order's own engine, the row a submit would have written, so its lifecycle events
            // route to the engine that holds it and not to the primary.
            if self.order_client_id_row_needed(index) {
                self.set_row_of_key(key, index);
            }
            // Only the entry of a MOUNTED slot is spent (and only now that the registry holds the
            // order); a waiting mount's stays, adopted, for its mount to bind, and an operator's, which no
            // mount ever binds, lives on adopted until it ends.
            let Some((o, stage)) = self.cold.restored_orders.get(key) else { continue };
            if stage.matched() != RARE_RESTORED_ORDERS {
                continue;
            }
            let (mount_id, name) = (o.mount_id, o.order_client_id.clone());
            // a stopped strategy's order whose cancel had not landed (the stop-keep law): no mount of its id waits, so
            // it is adopted as an operator's and cancelled below
            let stopped = self.share_stopped(mount_id);
            if stopped {
                cancel.push(key);
            }
            let operator = mount_id == MountId::PROTECTIVE_STOP || stopped;
            if operator {
                // no mount owns it, so its end must forget the file's line itself, read by its number
                self.intern_order_key(None, key, &name);
            }
            let bound = !operator && !self.cold.pending_owners.contains_key(mount_id);
            let spent = self.cold.restored_orders.with(&mut self.rare, |store| {
                if bound {
                    return store.shift_remove(key).is_some();
                }
                if let Some((_, stage)) = store.get_mut(key) {
                    *stage = match operator {
                        true => OrderStageRestore::Adopted,
                        false => OrderStageRestore::AwaitsMount { adopted: true },
                    };
                }
                false
            });
            if spent {
                // A working emulated order's child is confirmed to its law too (`emulated.rs`), an
                // operator's included: its parent awaits exactly this. Asked by the report's key.
                if self.mount_for_order(self.number_of_key(None, key)).is_some()
                    || self.emulated_child_of_key(key)
                {
                    let at = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
                    self.queue_order_event_of_key(index, at, key, OrderEventKind::Accepted);
                    done.confirmed += 1;
                }
                done.touched.push(order_client_id.clone());
            }
        }
        self.share_orders_cancel(cancel);
    }

    /// Whether a restored order of id `mount_id` is a STOPPED strategy's (the stop-keep law): its pending row is the
    /// parked line's and no mount of the id waits for its strategy or its account. Such an order is adopted as an
    /// operator's and cancelled ([`Self::share_orders_cancel`]): its stop's cancel had not landed at the crash.
    ///
    /// How often: once per restored order a reconcile pass adopts or the paper boot settles.
    pub(in crate::runtime) fn share_stopped(&self, mount_id: MountId) -> bool {
        mount_id != MountId::PROTECTIVE_STOP
            && self.cold.pending_owners.get(mount_id).is_some_and(|p| p.parked)
            && self.waiting_mount(mount_id).is_none()
    }

    /// The stopped strategies' orders `keys` adopted as an operator's (`OrderStageRestore::Adopted`), cancelled in ONE
    /// batch by a latch's path (`latch_mount`: `OrderCancelIntent::RiskOff`, then a `Snapshot` due); their ends forget
    /// their lines
    /// (`forget_ended_operator_stops`). Nothing for none.
    ///
    /// How often: once per reconcile pass that adopts, and per paper boot that settles, a stopped strategy's order.
    pub(in crate::runtime) fn share_orders_cancel(&mut self, keys: Vec<OrderIdKey>) {
        if keys.is_empty() {
            return;
        }
        let now = self.hot.engine.now_ms;
        self.apply_intent_with_cancel_intent(
            OrderIntent::CancelBatch(keys),
            now,
            OrderCancelIntent::RiskOff,
        );
        self.rare |= RARE_MOUNT_SNAP_DUE;
    }

    /// GONE: forget the entry in the file and the tables, and tell the mount when there is one. While a resumed modify
    /// waits (`cold/modify.rs`'s `resume_told`), the verdict is kept in the stage of the waiting modify whose old
    /// order this is, and of no other (`cold/modify.rs`'s `prove_old_gone`): it is the proof its replacement may go
    /// out on. An order the pass's `orders` list LIQUIDATED is told `CancelCause::Margin`, the word a paper book's is
    /// told (`boot_restore.rs`'s `paper_restore_word`); any other, `CancelCause::GoneAtRestart`.
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn restore_gone(
        &mut self,
        index: usize,
        plan: &RestorePlan,
        orders: &[OrderStatusReport],
        done: &mut Applied,
    ) {
        let waits = self.modifies_open();
        for (r, &key) in plan.gone.iter().zip(&plan.gone_keys) {
            done.gone += 1;
            done.touched.push(r.order_client_id.clone());
            if waits {
                self.prove_old_gone(key);
            }
            self.record_owner(vike_execution::order_owners::OrderOwnerRecord::Forget {
                order_client_id: r.order_client_id.clone(),
            });
            // a waiting mount's or an operator's leaves too (its row goes at the pass's end); nobody hears it
            let entry = self.cold.restored_orders.with(&mut self.rare, |o| o.shift_remove(key));
            match entry.filter(|(o, _)| !self.cold.pending_owners.contains_key(o.mount_id)) {
                Some((entry, _)) => {
                    let heard = self.mount_for_order(self.number_of_key(None, key)).is_some()
                        || self.emulated_child_of_key(key);
                    // the entry's own typed instrument (the ref carries its words for the planner)
                    if let (true, Some(venue), Some(symbol)) = (heard, entry.venue, entry.symbol) {
                        let liquidated = orders.iter().any(|o| {
                            o.order_client_id == Some(key)
                                && o.status == vike_model::OrderStatus::Liquidated
                        });
                        let cause = if liquidated {
                            vike_model::events::CancelCause::Margin
                        } else {
                            vike_model::events::CancelCause::GoneAtRestart
                        };
                        let kind = OrderEventKind::Canceled { cause, error: None };
                        let at = vike_model::InstrumentKey { venue, symbol };
                        self.queue_order_event_of_key(index, at, key, kind);
                    } else {
                        done.gone_unmounted += 1;
                    }
                }
                None => done.gone_unmounted += 1,
            }
        }
    }

    /// FILLED WHILE DOWN: counted once, off the planner's set; the fill itself is the existing
    /// `MissingFill` path's. Returns the keys of the orders spent here: entries of a MOUNTED slot, whose
    /// fill the pass books at once so their mount hears it. A pending entry is not spent, so its fill
    /// waits for the pass after its mount binds. What is left of each, when its entry knows it
    /// (`OrderOwnerEntry::remaining`), less what a terminal row of the pass's `orders` says never filled (a partial
    /// fill, then a cancel while down), is what its fills must take before its mount hears `Filled`
    /// (`OrderStageRestore::FilledWhileDown`'s `left`). The fills of it in the pass's `fills` that pass `index`'s book
    /// already folded (the stream delivered them before this pass, while its mount waited or before its first pass;
    /// no pass books them again) take their part now, when no registry holds the order (one that does ends by its own
    /// status): when they take the last of it (an entry that knows no quantity: any of them), its mount is told
    /// `Filled` here, once (the step's `told`).
    ///
    /// How often: once per delivered reconcile pass while a restored order is not judged yet
    /// (`restore_orders_at_pass`).
    fn restore_filled(
        &mut self,
        index: usize,
        plan: &RestorePlan,
        (orders, fills): (&[OrderStatusReport], &[FillReport]),
        done: &mut Applied,
    ) -> Vec<OrderIdKey> {
        let mut spent = Vec::new();
        for (order_client_id, &key) in plan.filled_while_down.iter().zip(&plan.filled_keys) {
            let book = self.engine(index);
            let folded: f64 = match book.registry.contains_key(&key) {
                true => 0.0,
                false => (fills.iter())
                    .filter(|f| f.order_client_id == Some(key))
                    .filter(|f| book.account.has_folded_fill(&f.trade_id))
                    .map(|f| f.last_qty)
                    .sum(),
            };
            let pending = &self.cold.pending_owners;
            let filled = self.cold.restored_orders.with(&mut self.rare, |store| {
                let (o, stage) = store.get_mut(key)?;
                // a mounted slot's alone: a waiting mount's would lose its bind
                if stage.matched() != RARE_RESTORED_ORDERS || pending.contains_key(o.mount_id) {
                    return None;
                }
                // shortcut: on a box with no journal the line's whole quantity is all it knows, so an order partly filled
                // before the stop never takes the last of it and its mount hears no `Filled`; record fills in the file to fix
                let left = o.remaining.map(|remaining| {
                    let never = orders
                        .iter()
                        .find(|o| o.order_client_id == Some(key) && o.status.is_terminal())
                        .map_or(0.0, |o| (o.qty - o.filled_qty).max(0.0));
                    remaining - never - folded
                });
                // the entry's own typed instrument, where its end is told
                let at = o.venue.zip(o.symbol);
                let ends = folded > 0.0
                    && at.is_some()
                    && left.is_none_or(|left| {
                        left <= vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE
                    });
                *stage = OrderStageRestore::FilledWhileDown { left, told: ends };
                Some(at.filter(|_| ends))
            });
            if let Some(ended) = filled {
                done.filled += 1;
                done.touched.push(order_client_id.clone());
                // by its line's key (the planner's row for row): an order is spent once
                spent.push(key);
                // the fill path finds it by its number, numbered here when nothing numbered it yet
                self.intern_order_key(None, key, order_client_id);
                // its end, as a completing fill would tell it
                if let Some((venue, symbol)) = ended
                    && self.mount_for_order(self.number_of_key(None, key)).is_some()
                {
                    let at = vike_model::InstrumentKey { venue, symbol };
                    self.queue_order_event_of_key(index, at, key, OrderEventKind::Filled);
                }
            }
        }
        spent
    }

    /// Put one synthetic lifecycle event on `index`'s engine buffer, the lane
    /// `crates/vike-core/src/runtime/hot/order_events.rs`'s `dispatch_order_events`
    /// drains: the strategy's ids are left `None` here because that lane stamps them off the order's facts (the id the
    /// restore filed it under), and retires the id at a terminal kind. `key` is the order's typed instrument;
    /// `order_client_id` the order's key (a store's, a request's, a restored line's keyed where it loaded): nothing
    /// parsed.
    ///
    /// How often: once per restored order a pass, a boot, a join or a mount's bind confirms or ends to its mount,
    /// and once per held leg dropped unsent whose mount is told (`cold/contingency.rs`'s `tell_held_leg_dropped`:
    /// in a backtest too, only while a bracket or an OTO child is held).
    pub(crate) fn queue_order_event_of_key(
        &mut self,
        index: usize,
        key: vike_model::InstrumentKey,
        order_client_id: OrderIdKey,
        kind: OrderEventKind,
    ) {
        self.engine_mut(index).order_events.push(OrderEventOut {
            order_core_id: None,
            key,
            order_client_id,
            event: OrderEvent { order_strategy_id: None, rebalance_strategy_id: None, kind },
        });
    }
}

/// Rewrite the pass's reports from a venue wire id back to the restored order client id it names, in place:
/// `order_client_id` becomes the order client id and, for an order report or a fill, `symbol` becomes the
/// UNIFIED symbol the ownership record holds (a venue-native spelling such as a spot coin never
/// reaches the registry for a translated order). Rows naming no restored order are untouched. A row is matched by
/// its key (`wire` is `CoreThread::join_pass_rows`'s) and gets the ref's key.
///
/// How often: once per such pass on a client whose reports name an order by a wire id (`join_pass_rows`).
fn translate_wire_ids(
    wire: &vike_execution::OrderKeyMap<usize>,
    refs: &[RestoredOrderRef],
    restored_keys: &[OrderIdKey],
    orders: &mut [OrderStatusReport],
    fills: &mut [FillReport],
) {
    let rename = |key: &mut Option<OrderIdKey>, symbol: &mut vike_marketdata::Symbol| {
        let Some(&at) = key.and_then(|k| wire.get(k)) else { return };
        *key = Some(restored_keys[at]);
        if let Some(s) = &refs[at].symbol {
            *symbol = s.as_str().into();
        }
    };
    for o in orders.iter_mut() {
        rename(&mut o.order_client_id, &mut o.symbol);
    }
    for f in fills.iter_mut() {
        rename(&mut f.order_client_id, &mut f.symbol);
    }
}
