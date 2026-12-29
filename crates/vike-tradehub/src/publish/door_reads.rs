//! What the control door reads off the published cell, per command: the engine rosters and what a command names.

use super::*;

/// **Whether the node holds an order under `order_client_id` that is in no row of `orders`**: a held bracket exit or
/// an order held for its release (`held_exits`), an emulated order (`emulated_orders`: a working parent's order client
/// id, a trigger kind's arm id) or a core-held stop (`core_held_stops`: its arm id, or the operator's own id beside it).
/// The door's half of decision 0207's amendment of 2026-11-26; the core asks the same stores (`vike_core`'s
/// `core_holds_key`). Command cadence: a scan of three short lists, each empty on a node that holds nothing.
fn held_by_node(snap: &CoreSnapshot, order_client_id: OrderIdKey) -> bool {
    snap.held_exits.iter().any(|h| h.order_client_id == order_client_id)
        || snap.emulated_orders.iter().any(|e| e.id == order_client_id)
        || snap
            .core_held_stops
            .iter()
            .any(|s| s.arm_id == order_client_id || s.order_client_id == Some(order_client_id))
}

/// **The STAND-IN view the door names for an id the published list does not carry** (never a published row): an ended
/// order the list let go (`NodeReadings::ended`, its status), or one the node holds itself ([`held_by_node`], stated
/// `EMULATED`: held client-side). Its id and status are all that `crate::server::refusal::order_client_id_reuse_refusal`
/// reads. Every other field is empty (its venue the `user` word no engine of an account runs under, its symbol the
/// empty one), and every other door gate passes over such an order.
fn stand_in_view(order_client_id: OrderIdKey, status: vike_model::OrderStatus) -> OrderView {
    OrderView {
        order_client_id,
        status,
        venue: vike_model::Named::Known(vike_model::Venue::User),
        account: None,
        symbol: vike_marketdata::Symbol::default(),
        side: 0,
        qty: 0.0,
        order_type: vike_model::OrderType::default(),
        price: None,
        trigger_price: None,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        data_delay: None,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    }
}

/// The HELD reconcile divergence a `ReconcileConfirm` or a `ReconcileCancel` names, out of a snapshot's
/// `recon.alerts` (none for an id the snapshot does not hold), and for a `Cancel` or a `Modify` every held
/// `UnknownOrder` row: a venue order this node does not know, which the unknown-id refusal counts in its words
/// (`crate::server::control::lowering::unknown_order_refusal`). Empty for every other command. Read by the audit
/// record, by that refusal (`crate::server::control::accept_command`'s `recon` parameter) and by the Preview; ONE
/// function behind [`PublisherHandle::reconcile_alerts_named_by`], as [`named_orders`] is for orders.
pub(crate) fn named_reconcile_alerts(
    cmd: &vike_tradehub_client::wire::CommandWire,
    alerts: &[ReconcileAlertView],
) -> Vec<ReconcileAlertView> {
    use vike_tradehub_client::wire::CommandWire;
    match cmd {
        CommandWire::ReconcileConfirm { id } | CommandWire::ReconcileCancel { id } => {
            alerts.iter().filter(|a| a.id == *id).cloned().collect()
        }
        CommandWire::Cancel(_) | CommandWire::Modify { .. } => alerts
            .iter()
            .filter(|a| a.kind == vike_model::ReconcileDivergenceKind::UnknownOrder)
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

impl PublisherHandle {
    /// **The VENUES this node runs an ENGINE for** — the set a wire command's addressed venue
    /// (`vike_tradehub_client::wire::CommandWire::addressed_venue`) is checked against before it is
    /// lowered ([`crate::server::refusal::venue_refusal`]), read off the arc-swap snapshot cell PER CALL
    /// exactly like [`Self::snapshot_frame_now`] (a read, never the fold).
    ///
    /// One entry per ENGINE, in the core's own registration order (primary first, then extras) —
    /// `vike_execution::Portfolio::venues` is documented as "one block per engine". ⚠ Two engines of
    /// ONE exchange (a box with a labelled account) therefore contribute the SAME string twice, and that is
    /// left as it is rather than deduplicated: this answers "does this node run `v` at all", which
    /// is the only question a venue-keyed address can pose, and collapsing it would quietly imply
    /// the wire could tell the two accounts apart. It cannot: naming ONE ACCOUNT of a venue is a
    /// separate, designed-elsewhere change to what the wire carries, and this method is
    /// deliberately not a down payment on it.
    ///
    /// **EMPTY means "this core has not published yet", NOT "this node runs no engines"** — every
    /// built snapshot carries at least the primary block, so the empty answer is reachable only
    /// before the first `publish` (the core publishes when its state goes dirty, so a feed-less
    /// paper daemon can sit there for a while). A caller must therefore treat empty as UNKNOWN and
    /// never as a refusal set: refusing against it would deadlock such a daemon permanently, since
    /// a refused command never reaches the core and so never makes it dirty. `venue_refusal` says
    /// the same thing from the other side. A core that started with no account publishes only its
    /// placeholders (`vike_core::NO_ACCOUNT_ROUTE_KEY`, and a not-running account's a mount waits
    /// on), which are no venue's engine: empty there too, and the core itself refuses what reaches it
    /// (the not-running account by name, else `ACCOUNT_NOT_RUNNING`).
    ///
    /// Command cadence, never the per-message fold: one `Vec` per operator action.
    pub fn engine_venues(&self) -> Vec<String> {
        let snap = self.shared.cell.load();
        let accounts = snap.portfolio.venues.iter().filter(|v| !is_placeholder_block(v));
        accounts.map(|v| v.venue.word().to_string()).collect()
    }

    /// **The ROUTING KEYS this node runs an engine under** — one per ENGINE, same cell, same
    /// per-call read and same registration order as [`Self::engine_venues`], differing in exactly
    /// one thing: the field it reads. `vike_execution::VenueBlock::route_key` is
    /// the engine's account key — whose word is the bare venue id for the DEFAULT account, `venue#LABEL`
    /// for a labelled one — and its own doc is the authority for why a gate compares against it
    /// and never against `venue`.
    ///
    /// ⚠ **This is a SIBLING of [`Self::engine_venues`], not a replacement for it**, and the two
    /// answer genuinely different questions rather than one question at two resolutions. That one
    /// asks *does this node run this EXCHANGE at all* — the only question a venue-keyed address can
    /// pose, and the one `crate::server::refusal::venue_refusal`'s exactness argument is written against.
    /// This one asks *does this node run THIS BOOK*, which is the question a two-account node makes
    /// answerable and a one-account node answers identically (the keys ARE the venues there, by
    /// construction — see `vike_model::accounts::account_keys::AccountRef::word`). Re-pointing the first
    /// at these keys would change what an existing refusal MEANS, so the gates are added beside
    /// each other: `crate::server::refusal::account_refusal` reads this one.
    ///
    /// ⚠ Duplicates are NOT possible here the way they are in [`Self::engine_venues`] — two engines
    /// of one exchange contribute the same `venue` twice and two DIFFERENT route keys, which is the
    /// whole of what this accessor buys. That is a property of the mount rather than of this
    /// method, so the refusal built on it still sorts and dedups what it PRINTS.
    ///
    /// **EMPTY means "this core has not published yet", NOT "this node runs no engines"** — the
    /// identical rule [`Self::engine_venues`] states at length, inherited here rather than
    /// re-argued, and inherited STRUCTURALLY: both read the same `portfolio.venues`, so they are
    /// empty together and no caller can see one roster populated while the other is not.
    ///
    /// **One key per account that RUNS** (v0.1.80 review b): the NEWEST block of each key ([`current_venue_blocks`])
    /// minus the accounts the node lists as not running ([`Self::not_running`]). The core's list only grows and a
    /// stopped account keeps its block, but the core counts only live engines when it asks whether a venue has
    /// several ("a STOPPED account is no longer an account of the exchange"); the bracket gate
    /// (`crate::server::refusal::bracket_book_refusal`) counts these keys against it, and a raw list refused every
    /// bracket of a venue while a restarted account's old block (a duplicate key) or a stopped lane twin's was in
    /// the roster. Empty together with [`Self::engine_venues`] except when EVERY published engine is stopped, where
    /// every command naming an account is refused by the not-running gate first.
    ///
    /// Command cadence, never the per-message fold: one `Vec` per operator action.
    pub fn engine_route_keys(&self) -> Vec<AccountRef> {
        running_route_keys(&self.shared.cell.load().portfolio.venues, &self.not_running())
    }

    /// **The engine BLOCKS this node runs** — one per ENGINE, same cell, same per-call read and same
    /// registration order as [`Self::engine_route_keys`], for the one gate that needs more than a
    /// key: a bracket's (`crate::server::refusal::bracket_refusal`), which must know what the ONE engine a
    /// bracket reaches TRADES (`vike_execution::VenueBlock::trades`) and which lane that engine is
    /// mounted on, because a venue adapter places every order on its engine's own instrument.
    ///
    /// Whole blocks rather than a third projection, so the "does it trade this symbol" answer is
    /// `VenueBlock::trades` itself and not a second spelling of it. EMPTY on the same terms as the
    /// two siblings, and empty TOGETHER with them: all three read one `portfolio.venues`.
    ///
    /// **The NEWEST block of each route key**, like the frame ([`current_venue_blocks`]): the core's list only grows, so
    /// an account that stopped and started again has its stopped engine's block BEFORE the new one, and every
    /// consumer here resolves a block by route key, first match (`plan_submit_symbol`, `bracket_refusal`, the
    /// notional ceiling), which would judge the order against an engine the core no longer routes to.
    ///
    /// Command cadence, never the per-message fold: one clone per operator action.
    pub fn engine_blocks(&self) -> Vec<vike_execution::VenueBlock> {
        current_venue_blocks(&self.shared.cell.load().portfolio.venues).cloned().collect()
    }

    /// **Every order the published snapshot holds**, off the same cell and per call like
    /// [`Self::engine_blocks`]: what the account watcher waits on after it cancels a stopped account's book
    /// (decision 0169). Command cadence, never the per-message fold: one clone.
    pub fn published_orders(&self) -> Vec<vike_execution::OrderView> {
        self.shared.cell.load().orders.iter().map(|o| OrderView::clone(o)).collect()
    }

    /// **The order a command names**, off the same snapshot cell as [`Self::engine_blocks`] and
    /// per call like it ([`named_orders`] says which: every row a `Modify`'s id names, the order of
    /// ANY status a `Submit`'s id already belongs to).
    ///
    /// The `Modify` half is for the gates that need to know which instrument a bare client order
    /// id rests on: the notional ceiling (`crate::server::control::ControlLimits::vet`), which sizes
    /// a `Modify` with its OPEN row's contract multiplier, and the several-accounts gate, which counts every
    /// row. No open row for an order this snapshot does not hold (not published yet, terminal, never
    /// existed), which the ceiling reads as "unknown"
    /// and sizes at 1.0 exactly as it always did. The `Submit` half is
    /// `crate::server::refusal::order_client_id_reuse_refusal`'s: an empty answer there is "the id is free as
    /// far as this snapshot can see" (a publish is coalesced, so an order placed a moment ago may
    /// not be in it yet; the gate's doc states that residual). An order the snapshot let go an hour after
    /// it ended is answered from the id and status the publisher kept (`NodeReadings::ended`), so that half still
    /// sees every order this process published, and an id the node holds itself off `orders` (a held bracket exit
    /// or release, an emulated order, a core-held stop: [`held_by_node`]) is answered too. Both answers are
    /// [`stand_in_view`]s, never published rows: the held one is stated `EMULATED`, the ended one its status.
    ///
    /// ⚠ **No new read of the core**: `CoreSnapshot::orders` is built by the same coalesced publish
    /// as `portfolio.venues`, through the same arc-swap load. Reading the two in separate calls can
    /// straddle a publish, and that is harmless: the roster has exactly one transition (empty to
    /// published) and a multiplier grid is immutable after construction, so the worst a straddle
    /// yields is the order missing from an older snapshot — the unknown case above.
    ///
    /// Command cadence, never the per-message fold: one scan of the registry and at most one clone.
    pub fn orders_named_by(
        &self,
        cmd: &vike_tradehub_client::wire::CommandWire,
    ) -> Vec<vike_execution::OrderView> {
        let snap = self.shared.cell.load();
        // the snapshot carries the core's table by its render face; this door reads a command's ids into it
        let sessions = vike_order_sessions::OrderSessions::of_face(&snap.order_sessions);
        let mut named = named_orders(cmd, &snap.orders, &sessions);
        // An id the published list does not carry may belong to an order the NODE holds itself (a held bracket exit
        // or release, an emulated order, a core-held stop: `held_by_node`), or to one that ended over an hour ago
        // (`NodeReadings::ended`): the door refuses its reuse either way. Each id looked up once in the core's table
        // (never added to it): a text it holds no key for names no order the node held or published.
        if let Some((ids, _)) = crate::server::refusal::command_order_client_ids(cmd) {
            let ended = self.shared.facts.ended.lock().unwrap_or_else(PoisonError::into_inner);
            for key in ids.iter().filter_map(|id| sessions.lookup(id)) {
                if named.iter().any(|o| o.order_client_id == key) {
                    continue;
                }
                if held_by_node(&snap, key) {
                    named.push(stand_in_view(key, vike_model::OrderStatus::Emulated));
                } else if let Some(&status) = ended.get(&key) {
                    named.push(stand_in_view(key, status));
                }
            }
        }
        named
    }

    /// **The HELD divergence a `ReconcileConfirm` names**, off the same snapshot cell and per call like
    /// [`Self::orders_named_by`]: the audit record's source for WHAT was confirmed, and a cancel's or a
    /// modify's held `UnknownOrder` rows ([`named_reconcile_alerts`]). Command cadence, never the per-message
    /// fold: one scan, and a clone of only the rows named.
    pub fn reconcile_alerts_named_by(
        &self,
        cmd: &vike_tradehub_client::wire::CommandWire,
    ) -> Vec<ReconcileAlertView> {
        named_reconcile_alerts(cmd, &self.shared.cell.load().reconcile.alerts)
    }

    /// **The published mount rows an `UnlatchMount` judges** (decision 0239), off the same snapshot cell and per
    /// call like [`Self::orders_named_by`] ([`named_mounts`] says which): every REAL mount row (never the residual)
    /// for that verb, and nothing for any other, so a command that names no mount clones nothing. Command cadence,
    /// never the per-message fold.
    pub fn mounts_named_by(
        &self,
        cmd: &vike_tradehub_client::wire::CommandWire,
    ) -> Vec<vike_execution::MountView> {
        named_mounts(cmd, &self.shared.cell.load().mounts)
    }
}
