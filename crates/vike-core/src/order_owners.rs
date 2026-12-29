//! ORDER OWNERSHIP across a restart, the CORE's half (decision 0113): which sites send the ownership file its
//! records, and the two laws of a resting order the boot's restore reads ([`is_resting_protective_stop`],
//! [`is_resting_limit`]).
//!
//! The file itself (its JSON lines, the `th-order-owners` writer thread, the boot load and the compaction) left this
//! crate on 2026-12-28: `crates/vike-tradehub-core/src/order_owners.rs`'s `OrderOwnerLog`, whose `//!` block is the
//! file's contract. What the core sends and what a boot load hands it are typed, one crate below the core
//! (`crates/vike-execution/src/order_owners.rs`: `OrderOwnerRecord`, `OrderOwnerLoad`, `OrderOwnerEntry`), and the
//! handle is `CoreConfig::order_owners`, an `OrderOwnersHook`. The core sends every record from its own thread, in
//! the order it always did, and the file and its bytes are the same
//! (`crates/vike-core/src/runtime/tests/order_owners/core_lines.rs` pins the lines the core's sites write).
//!
//! The fold only SENDS a record, through
//! `crates/vike-core/src/runtime/hot/order_events.rs`'s `own_order_client_id` and
//! `crates/vike-core/src/runtime/cold/order_events.rs`'s `record_owner`: a
//! new site that files an order a mount's strategy caused as that mount's (the `mount` of its facts in `CoreHot::orders`, `crates/vike-core/src/runtime/order_facts.rs`'s `CoreOrders`) calls `own_order_client_id`, or that
//! order loses its owner at the next restart (a refusal id, which submits nothing, does not).
//! ⚠ The file has a second reader that parses its keys BY NAME, outside the writer's crate: the boot `wire_id_for` prefetch
//! (`crates/vike-tradehub/src/venue_backend/gateway/restore.rs`'s `BootHints`). A renamed `own` key is renamed there too, or
//! every line is skipped in silence (`an_own_line_as_the_core_writes_it_is_asked_about` pins a verbatim line).
//! ⚠ The file stays std + `serde_json`. No SQLite or other storage crate enters its crate for it: the
//! record argues why; `rusqlite` is an argued exception for `vike-secrets` alone
//! (`crates/vike-boot/tests/dependency_floor.rs`'s `FLOOR_EXCEPTIONS`), not a precedent.
//! The `own` record also carries what the order WAS (the writer's module doc lists its fields), so the file path rebuilds a resting
//! stop's terms with the journal off or torn (the journal supplements a line that lacks the kind and flags, and its price and
//! trigger price WIN where it knows them: a modify moved the order after the line was written), and
//! `crates/vike-core/src/runtime/cold/order_events.rs`'s `restore_owned_order` files a restored order under
//! its strategy id (the line's `oid`; a rebalance child's from its restored rebalance; else the mount's next one) in
//! `CoreHot::orders`, on its engine, and into `CoreCold::restored_orders` (unless the core holds it for its release), at boot and when a runtime mount binds the
//! `pending_owners` row of its id; `CoreConfig::restore_orders_off` switches all three off (ownership and ledgers still restore).
//! ⚠ **A mount's counter resumes above every id it ever used** (the writer's module doc's `floor` record; boot also reads the restored
//! rebalances' ids, `CoreThread::resume_ids_above_rebalances`, and a mount's install reads only its OWN, so it never raises a
//! running mount's counter under a reply in flight), so a new place never takes an id a restored order holds; no
//! refusal guards it any more.
//!
//! ⚠ The ownership restore at BOOT never touches an engine registry (a PAPER book's journaled resting orders go back through the journal restore, `crates/vike-core/src/runtime/cold/boot_restore.rs`'s `rest_restored_orders`): the entries are memories the reconcile pass
//!   confirms (`crates/vike-core/src/runtime/cold/restore.rs`'s module doc). `own_order_client_id` stays the fold's single writer of the `own` line (the boot's `merge_journal_owners` writes one only for an order the file did not know, or a line that learns its lifetime): a new caller passes the id and
//!   label it knows (or `None`). The venue's own order id follows as a `venue_id` record (`runtime/cold/order_events.rs`'s `record_venue_id`;
//!   a trigger kind records no id, since its acknowledged id is the trigger order's, not its fill's), so a fill row that carries
//!   no order client id joins its order after a restart.

/// Is `mo` a RESTING protective stop by shape: it rests at the venue (`Accepted`, `Triggered` or
/// `PartiallyFilled`, never a `Submitted` or `PendingCancel` order whose rest cannot be claimed),
/// is `reduce_only` and is a `Stop` or `StopLimit` (a take-profit is profit-taking, not protection;
/// a stop that is not reduce-only can OPEN a position once the position it guards has closed).
/// Position cover is not asked: a reduce-only stop on a flat book is harmless.
pub(crate) fn is_resting_protective_stop(mo: &vike_model::OrderRecord) -> bool {
    mo.status.is_modifiable()
        && mo.request.reduce_only
        && matches!(
            mo.request.order_type,
            vike_model::OrderType::Stop | vike_model::OrderType::StopLimit
        )
}

/// Is `mo` a RESTING plain `Limit` order (resting as in [`is_resting_protective_stop`]): the other
/// operator's order a restart files under `vike_model::MountId::PROTECTIVE_STOP`. No flag is asked: a limit is
/// the order the operator left, and it trades only at its own price. A trigger kind keeps the stop rule.
pub(crate) fn is_resting_limit(mo: &vike_model::OrderRecord) -> bool {
    mo.status.is_modifiable() && mo.request.order_type == vike_model::OrderType::Limit
}
