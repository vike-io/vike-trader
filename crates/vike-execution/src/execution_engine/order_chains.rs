//! **Which modify chain an order belongs to, across a restart** ([`OrderChainMembers`]).
//!
//! A cancel-then-new modify links its orders by `OrderRecord::replaces`, each naming the chain's ROOT (the order the
//! operator first named). A replacement's id is its predecessor's next generation (`OrderIdKey::next_generation`,
//! decision 0270), so the root of a generation is its key's first generation, with no table. Not every member is a
//! generation: past its shape's cap a replacement is a FRESH MINT (and so is every member of a v1 chain), whose own
//! first generation is itself. Such a member's root is known only from its record's `replaces`, and a restart may
//! leave that record out: the journal `Snapshot` trims an ended member that filled nothing
//! (`Engine::journal_snapshot`), and a boot restore puts no journaled order in a registry at all (decision 0120: the
//! venue's first reconcile pass adopts the live ones, with no lineage).
//!
//! So the `Snapshot` carries one row per fresh-mint member of every OPEN chain, `(member, root)`
//! ([`crate::EngineSnapshot::chain_members`], journal format 49), and an engine rebuilt from it keeps them here. The
//! root of any member is then its record's `replaces`, else the row of it or of its first generation, else that first
//! generation ([`OrderChainMembers::root_of`]); and the chain's live order is the newest live record of that root
//! ([`OrderChainMembers::live_member`]), an adopted one (no `replaces`) by the same reading. A chain is OPEN while a
//! member the registry holds has not ended, or while the registry holds none of it (a boot before its venue's first
//! pass adopts its live order); after each pass the live core forgets a chain of neither kind that no restore still
//! owes, whose venue reports none of its orders resting and no held `UnknownOrder` row names
//! ([`OrderChainMembers::forget_unowed`]). A replay core judges no restore, so
//! it forgets none: its rows are the live core's, or more (a chain the live pass found gone rides until the next live
//! pass forgets it), never fewer.
//!
//! **The link is only as good as the tail's refold.** The rows are derived state: a refold of a `Snapshot` and its tail
//! writes one for every fresh mint the tail placed. Where the boot falls back to the `Snapshot` alone (its refold
//! failed), or a reduce-only replacement went out unrecorded under decision 0279's exit exemption, a fresh-mint live
//! order placed after the last `Snapshot` is adopted with no row: a command naming an earlier member then reads the
//! chain as ended while that live order is held. Both are degraded paths; the live order itself is named and reached
//! as any adopted order is.
//!
//! Plain functions of the registry and the rows, on no generic type: the core asks them at cancel and modify cadence
//! (a key that is not live), never on the fold, and they build once here.

use vike_model::orders::client_id::OrderIdKey;

use super::OrderRegistryOrders;

/// The `(member, root)` rows a `Snapshot` carried of the fresh-mint members of its open modify chains (the module
/// doc). Empty on every engine `new` built and on one rebuilt from a `Snapshot` that carried none: a core that never
/// restarted reads every chain off its registry's lineage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderChainMembers {
    rows: Vec<(OrderIdKey, OrderIdKey)>,
}

impl OrderChainMembers {
    /// The rows a `Snapshot` carried, each parsed into its key.
    pub fn from_rows(rows: Vec<(OrderIdKey, OrderIdKey)>) -> Self {
        Self { rows }
    }

    /// No row is held.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The root a row names for `key`.
    fn row_root(&self, key: OrderIdKey) -> Option<OrderIdKey> {
        self.rows.iter().find(|(member, _)| *member == key).map(|&(_, root)| root)
    }

    /// Whether a row names `root` as its chain's root.
    pub fn names_root(&self, root: OrderIdKey) -> bool {
        self.rows.iter().any(|&(_, r)| r == root)
    }

    /// The fresh-mint members the rows name of the chain rooted at `root`.
    pub fn members_of(&self, root: OrderIdKey) -> impl Iterator<Item = OrderIdKey> + '_ {
        self.rows.iter().filter(move |&&(_, r)| r == root).map(|&(member, _)| member)
    }

    /// **Every key a member of the chain rooted at `root` can have**: each generation of the root and of each fresh mint
    /// the rows name of it (`OrderIdKey::next_generation`, up to `max_gen`, the caller's id-shape cap), oldest first per
    /// base. What a store keyed by TEXT is asked by, each key rendered, instead of its entries parsed: at most
    /// `max_gen + 1` keys a base.
    ///
    /// shortcut: the caller's cap is the longest of its engines' shapes NOW. A chain minted before a restart under a
    /// longer cap than any of them (a broker code added or lengthened since) is walked only to the new one, so a member
    /// past it that a restore still owes is missed: the core's `forget_unowed_chains` can drop that chain's rows, and
    /// its `order_not_live` answers `Unknown` for it instead of naming the remembered order. Carry the cap in the
    /// chain's row if a node ever changes its broker code across a restart (the CI box configures none).
    pub fn keys_of(&self, root: OrderIdKey, max_gen: u8) -> impl Iterator<Item = OrderIdKey> + '_ {
        std::iter::once(root).chain(self.members_of(root)).flat_map(move |base| {
            std::iter::successors(Some(base), move |k| k.next_generation(max_gen))
        })
    }

    /// Each chain's root the rows name, once.
    pub fn roots(&self) -> Vec<OrderIdKey> {
        let mut roots: Vec<OrderIdKey> = self.rows.iter().map(|&(_, root)| root).collect();
        roots.sort_unstable();
        roots.dedup();
        roots
    }

    /// **The root of the chain `key` belongs to**: its record's `replaces`, else the root a row names for it, else its
    /// first generation's record's `replaces` or row, else that first generation (`key` itself for an order never
    /// replaced, or one no store knows).
    pub fn root_of(&self, registry: &OrderRegistryOrders, key: OrderIdKey) -> OrderIdKey {
        if let Some(root) = registry.get(&key).and_then(|mo| mo.replaces) {
            return root;
        }
        if let Some(root) = self.row_root(key) {
            return root;
        }
        let first = key.first_generation();
        registry
            .get(&first)
            .and_then(|mo| mo.replaces)
            .or_else(|| self.row_root(first))
            .unwrap_or(first)
    }

    /// **Whether `key` names a member of a modify chain**, live or ended: its record links it, its key is a later
    /// generation, a row names it or its first generation, or a row names it as a chain's root.
    pub fn is_member(&self, registry: &OrderRegistryOrders, key: OrderIdKey) -> bool {
        registry.get(&key).is_some_and(|mo| mo.replaces.is_some())
            || self.root_of(registry, key) != key
            || self.names_root(key)
    }

    /// **The chain's live order**: the newest live record whose root is `root`. A record its `replaces` links is newest
    /// as it was placed (the registry's order, read from its newest end, where the scan stops), and wins over any
    /// adopted one (only a modify since the restart links one); one that carries none (a reconcile pass adopted it after a restart, in
    /// the venue's order) is read by [`Self::root_of`] and is newest by its key (a generation's, else the later mint's),
    /// and never `root`'s own record (a root never replaced is no member of a chain, so a later generation nobody minted
    /// reaches nothing). With no row held, an adopted record's root is its first generation: one compare per live
    /// order, as the scan before the rows was.
    pub fn live_member(
        &self,
        registry: &OrderRegistryOrders,
        root: OrderIdKey,
    ) -> Option<OrderIdKey> {
        let live = || registry.iter().filter(|(_, mo)| mo.status.is_live());
        if let Some((key, _)) = live().rev().find(|(_, mo)| mo.replaces == Some(root)) {
            return Some(key);
        }
        let adopted_root = |key: OrderIdKey| {
            if self.rows.is_empty() { key.first_generation() } else { self.root_of(registry, key) }
        };
        live()
            .filter(|&(key, mo)| mo.replaces.is_none() && key != root && adopted_root(key) == root)
            .map(|(key, _)| key)
            .max()
    }

    /// **The rows a `Snapshot` of `registry` writes**: every fresh-mint member (its own first generation, not its
    /// root) of every OPEN chain, from the registry's lineage and from these rows (the module doc says when a chain is
    /// open). Unsorted: the writer renders and sorts them.
    ///
    /// shortcut: every fresh-mint member of an open chain rides every `Snapshot` (`ENDED_ORDER_KEEP_MS` trims the registry,
    /// not these rows), so a stop moved every bar on a shape with no room for a generation (Binance under a 10 to 12
    /// character broker code) carries one row per move for its chain's life; keep the root and the newest members only
    /// once a node arms such a shape (the CI box arms none: no broker code is configured).
    pub fn rows_to_write(&self, registry: &OrderRegistryOrders) -> Vec<(OrderIdKey, OrderIdKey)> {
        let mut members: Vec<(OrderIdKey, OrderIdKey)> = Vec::new();
        // the chains the registry holds a member of, and those of them with a member not ended
        let (mut held, mut open): (Vec<OrderIdKey>, Vec<OrderIdKey>) = (Vec::new(), Vec::new());
        for (key, mo) in registry.iter() {
            let root = match mo.replaces {
                Some(root) => root,
                // an order never replaced, and no row to say otherwise: no chain (the common case, one compare)
                None if self.rows.is_empty() && key.first_generation() == key => continue,
                None => self.root_of(registry, key),
            };
            if mo.replaces.is_none() && root == key && !self.names_root(key) {
                continue;
            }
            held.push(root);
            if !mo.status.is_terminal() {
                open.push(root);
            }
            if key != root && key.first_generation() == key {
                members.push((key, root));
            }
        }
        held.sort_unstable();
        held.dedup();
        for &(member, root) in &self.rows {
            // no member of it held: its fate is unknown (a boot before its venue's first pass), so it stays
            if held.binary_search(&root).is_err() {
                open.push(root);
            }
            members.push((member, root));
        }
        open.sort_unstable();
        open.dedup();
        members.retain(|(_, root)| open.binary_search(root).is_ok());
        members.sort_unstable();
        members.dedup();
        members
    }

    /// **Forget every chain no member of which `registry` holds unended and none of which `owed` names** (`owed`: the
    /// chains' orders a restore still owes a verdict, which a later pass may adopt, those the pass's venue reports
    /// resting, and those a held `UnknownOrder` row carries). Asked after each live reconcile pass's restore, so a chain
    /// whose live order the pass found gone or filled rides no later `Snapshot`. Cold: once per pass, and only while a
    /// row is held.
    pub fn forget_unowed(&mut self, registry: &OrderRegistryOrders, owed: &[OrderIdKey]) {
        if self.rows.is_empty() {
            return;
        }
        let unended = registry.iter().filter(|(_, mo)| !mo.status.is_terminal()).map(|(k, _)| k);
        let mut kept: Vec<OrderIdKey> =
            owed.iter().copied().chain(unended).map(|k| self.root_of(registry, k)).collect();
        kept.sort_unstable();
        kept.dedup();
        self.rows.retain(|(_, root)| kept.binary_search(root).is_ok());
    }
}
