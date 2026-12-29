//! What the host taught the loop (plan D's N5″-4): its session table, the restored orders' keys and symbols, and the
//! process-wide memory a rebuilt connection inherits.

use super::*;

/// What the HOST taught this client about orders it restored (`ExecutionClient::adopt_restored`: the pairs of
/// order client id and the unified symbol the engine registered the order under). The call comes from another
/// thread than the exec loop's, so it is parked here and the loop drains it ([`run_loop_with`]'s head). The
/// symbols let the fills of an order this connection did not place itself (rebound from the venue's open
/// orders after a rebuild) carry the symbol the engine knows the order by.
///
/// It is also the HANDOVER: the first `adopt_restored` (even an empty one) tells the loop the host has the
/// client in hand and has taught what it knows. A client built for a host ([`Taught::gated`]) holds the
/// learning's executions replay until then, so the replay never runs ahead of the teaching; one built with
/// [`Taught::default`] (the test door) has no such wait.
///
/// It also hands over the host's session table (plan D's N5″-4): the one the loop reads and renders every order id in,
/// and the taught orders are keyed in it.
#[derive(Clone)]
pub(crate) struct Taught(std::sync::Arc<TaughtShared>);

struct TaughtShared {
    orders: std::sync::Mutex<Vec<(OrderIdKey, String)>>,
    handed_over: std::sync::atomic::AtomicBool,
    /// The loop is holding the executions replay for the handover (a test reads it).
    awaiting: std::sync::atomic::AtomicBool,
    /// The client's [`KEPT_TAUGHT`] key; `None` keeps nothing.
    identity: Option<String>,
    /// The host's session table.
    sessions: Arc<OrderSessions>,
}

/// The most pairs [`KEPT_TAUGHT`] holds for one client identity, past which a new one is said and not kept.
const MAX_KEPT_TAUGHT: usize = 4096;

/// What [`KEPT_TAUGHT`] holds for one client identity: each order's symbol by its key, and the table the keys are of.
type KeptTaught = (Arc<OrderSessions>, OrderKeyIndex<String>);

/// `key` of `from` in the table `to`: the same key in the same table, else its text parsed there.
pub(super) fn key_into(
    key: OrderIdKey,
    from: &Arc<OrderSessions>,
    to: &Arc<OrderSessions>,
) -> OrderIdKey {
    if Arc::ptr_eq(from, to) { key } else { to.parse(from.render(key).as_str()) }
}

/// **What the host taught a client AFTER its handover, kept for the next client of that identity** (one exec
/// client id on one gateway). The gatewayhub rebuilds this adapter after IB's daily logoff, with no epoch change,
/// so the tradehub says nothing, and hands the new client only what ITS ledger holds
/// (`crates/vike-gatewayhub/src/trade/session/adapter.rs`'s `start_adapter_locked`). An order the engine adopted from a
/// PREVIOUS daemon is in no ledger: without this it comes back untaught ([`EventMapper`]'s `is_untaught`), and
/// from the first logoff on its fills reach no engine while the engine holds it live. The handover's own pairs are
/// the ledger's, which teaches them again, and are not kept.
///
/// shortcut: an entry leaves only with the process, because a client cannot tell a finished order from one it is
/// about to learn; a stale one only names a symbol for a replayed fill the engine dedups. Bounded per identity.
static KEPT_TAUGHT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, KeptTaught>>,
> = std::sync::LazyLock::new(Default::default);

/// The unit tests' client: handed over, over the process's test table (`vike_order_sessions::test_support::table`).
#[cfg(test)]
impl Default for Taught {
    fn default() -> Self {
        Taught::new(true, None, vike_order_sessions::test_support::table())
    }
}

impl Taught {
    pub(super) fn new(
        handed_over: bool,
        identity: Option<String>,
        sessions: Arc<OrderSessions>,
    ) -> Self {
        Taught(std::sync::Arc::new(TaughtShared {
            orders: std::sync::Mutex::new(Vec::new()),
            handed_over: std::sync::atomic::AtomicBool::new(handed_over),
            awaiting: std::sync::atomic::AtomicBool::new(false),
            identity,
            sessions,
        }))
    }

    /// A handover still to come: the executions replay of the learning waits for the host's first teaching. Over the
    /// test doors' table (`crate::testing::order_sessions`).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn gated() -> Self {
        Taught::new(false, None, crate::testing::order_sessions())
    }

    /// The test door's client with no handover to wait for, over the test doors' table.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn handed_over_for_test() -> Self {
        Taught::new(true, None, crate::testing::order_sessions())
    }

    /// [`Self::gated`] for a client of `identity` over the host's `sessions`: it starts knowing what [`KEPT_TAUGHT`]
    /// holds for it, and adds to it what it is taught after its handover.
    pub(crate) fn gated_as(identity: String, sessions: Arc<OrderSessions>) -> Self {
        let kept = KEPT_TAUGHT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let pairs = kept.get(&identity).map(|(from, pairs)| {
            pairs
                .iter()
                .map(|(key, symbol)| (key_into(key, from, &sessions), symbol.clone()))
                .collect()
        });
        drop(kept);
        let taught = Taught::new(false, Some(identity), sessions);
        *taught.0.orders.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            pairs.unwrap_or_default();
        taught
    }

    /// Keep what the host taught after the handover ([`KEPT_TAUGHT`]).
    pub(super) fn keep(&self, orders: &[(OrderIdKey, String)]) {
        let Some(identity) = self.0.identity.as_ref().filter(|_| self.handed_over()) else {
            return;
        };
        let own = &self.0.sessions;
        let mut kept = KEPT_TAUGHT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (from, table) = kept
            .entry(identity.clone())
            .or_insert_with(|| (Arc::clone(own), OrderKeyIndex::default()));
        // Kept under another table (a host that made a new one): moved into this client's first.
        if !Arc::ptr_eq(from, own) {
            for (key, symbol) in std::mem::take(table).iter() {
                table.insert(key_into(key, from, own), symbol.clone());
            }
            *from = Arc::clone(own);
        }
        for (key, symbol) in orders {
            let key = *key;
            if table.len() >= MAX_KEPT_TAUGHT && !table.contains_key(key) {
                tracing::warn!(
                    order_client_id = %own.render(key),
                    cap = MAX_KEPT_TAUGHT,
                    "ibkr: the table of restored orders is full: this order's fills stop at the next rebuild \
                     of the bridge, and the reconcile reports them"
                );
                continue;
            }
            table.insert(key, symbol.clone());
        }
    }

    /// Park what the host taught (its `adopt_restored`: each order by its key in `sessions`). A key of another table
    /// than the one this client was handed is carried over by its text.
    pub(crate) fn teach(&self, orders: &[RestoredOrder], sessions: &OrderSessions) {
        let own = &self.0.sessions;
        let ours = std::ptr::eq(sessions, Arc::as_ptr(own));
        let keyed: Vec<(OrderIdKey, String)> = orders
            .iter()
            .map(|order| {
                let key = order.order_client_id;
                let key = if ours { key } else { own.parse(sessions.render(key).as_str()) };
                (key, order.symbol.clone())
            })
            .collect();
        self.teach_keys(keyed);
    }

    /// Park what the host taught and mark the client handed over. Returns at once (the host's contract: no
    /// network, no waiting).
    fn teach_keys(&self, orders: Vec<(OrderIdKey, String)>) {
        self.keep(&orders);
        let mut parked = self.0.orders.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        parked.extend(orders);
        drop(parked);
        // After the pairs are parked: a loop that reads `true` finds them.
        self.0.handed_over.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The host's session table (the loop's).
    pub(crate) fn sessions(&self) -> &Arc<OrderSessions> {
        &self.0.sessions
    }

    pub(super) fn take(&self) -> Vec<(OrderIdKey, String)> {
        let mut parked = self.0.orders.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *parked)
    }

    pub(super) fn handed_over(&self) -> bool {
        self.0.handed_over.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The fail-safe: the host did not come, go ahead without it.
    pub(super) fn release(&self) {
        self.0.handed_over.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn set_awaiting(&self, awaiting: bool) {
        self.0.awaiting.store(awaiting, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the loop holds the executions replay for the host's handover now.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn is_awaiting(&self) -> bool {
        self.0.awaiting.load(std::sync::atomic::Ordering::SeqCst)
    }
}
