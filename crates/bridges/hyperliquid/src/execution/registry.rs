//! The shared `cloid → order_client_id` registry: exec REGISTERS at submit, the WS pump and the reconcile client RESOLVE.
//! It also holds each terminal `OrderFilled` of our orders until the `userFills` rows of its `oid` cover it
//! ([`OrderClientIdVenueRegistry::hold_wrap`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use vike_model::events::{Event, OrderFilled, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use crate::execution::event_mapper::{cloid_from_order_client_id, venue_oid};

/// Deterministic `cloid → framework order-client-id` table (see [`cloid_from_order_client_id`]).
///
/// HL's `cloid` is `keccak(order client id)` — one-way — so the WS pump cannot invert it; exec REGISTERS each
/// mapping at submit and the pump RESOLVES it when an `orderUpdates`/`userFills` frame carries the
/// cloid back, as the reconcile client does for its `/info` rows. Shared (`Arc<Mutex<_>>`) between the
/// exec thread (writer) and the pump and reconcile threads (readers). In memory only: a gatewayhub
/// restart empties it and `adopt_restored` refills it (decision 0121).
#[derive(Clone, Default)]
pub struct OrderClientIdVenueRegistry {
    inner: Arc<Mutex<HashMap<String, String>>>,
    /// order_ids retired by a native `modify` (cancel-replace), each stamped with the instant it was
    /// retired. A native modify keeps the SAME cloid on a NEW oid, so HL may stream a `canceled`
    /// `orderUpdates` for the OLD oid — which, sharing the cloid, would wrongly cancel the live
    /// re-placed order. The pump consults this to DROP that stale cancel. TTL-pruned so an oid whose
    /// stale cancel never arrives can't leak.
    retired: Arc<Mutex<HashMap<u64, std::time::Instant>>>,
    /// cloids seeded by [`Self::register_restored`] — orders a PREVIOUS session placed. They resolve
    /// like any other, but the pump's first-snapshot history floor must not read them as "this
    /// process minted it" ([`Self::is_restored`]).
    restored: Arc<Mutex<std::collections::HashSet<String>>>,
    /// `cloid → oid` of the latest `open`/`resting` `orderUpdates` row the pump saw. A cancel-replace
    /// keeps the cloid on a NEW oid, and when the `modify` reply was ambiguous exec never learned it:
    /// exec reads this ([`Self::take_live_oid`]) when it next needs the oid. Bounded like `inner`
    /// (only registered cloids are recorded, one slot each). Its reverse, under the same lock, names a
    /// cloid-less row's order by its oid ([`Self::order_of_oid`]).
    /// shortcut: never pruned, as `inner` is not: it grows by one slot per order of ours that ever rested; drop a slot
    /// with its order's end if a process's lifetime order count ever makes that matter.
    live_order_ids: Arc<Mutex<LiveOrderIds>>,
    /// The `userFills` trade ids this process's pump has already decoded, whether it emitted the row
    /// or the first-snapshot floor dropped it ([`Self::first_sight_of_fill`]). HL replays recent
    /// account history on every reconnect; this is what lets the pump leave a row it already saw out
    /// of the replay instead of re-emitting it into a core that would only drop it again (and say
    /// so at WARN when the fill is foreign and several accounts claim its symbol).
    seen_fills: Arc<Mutex<std::collections::HashSet<TradeId>>>,
    /// Per venue `oid` of one of our orders: the `userFills` rows the pump counted and the terminal `OrderFilled` wraps
    /// waiting for them ([`Self::hold_wrap`]). Keyed by the `oid`, which both carry, so a cancel-replace's new oid never
    /// mixes with the old one's rows. An entry lives until a deadline after its last wrap went out, its order is
    /// canceled or retired ([`Self::forget_count`]), [`WRAP_COUNT_TTL`] passes with no row and no wrap released, or the
    /// table reaches [`WRAP_HOLDS_CAP`].
    wrap_holds: Arc<Mutex<HashMap<u64, WrapHold>>>,
}

/// How long a held wrap waits for the rows that cover it before it goes out uncovered, and how long an entry keeps its
/// count after its last wrap went out (so the second wrap of one fill, the answer's or the `orderUpdates` row's, is
/// covered at once). An uncovered wrap is out by this plus one [`HELD_ENDS_TICK`]. The same generous ceiling as
/// [`RETIRED_TTL`].
pub(super) const WRAP_HOLD_DEADLINE: Duration = Duration::from_secs(30);

/// How often the exec thread wakes with no command to send the held wraps a tick lets go ([`WrapRelease::Tick`],
/// `ExecutionState::send_held_ends`), whatever the socket's state.
pub(super) const HELD_ENDS_TICK: Duration = Duration::from_secs(1);

/// How long an entry with no wrap held and none released keeps its count after its last row: a partial row that lands
/// after its order's cancel makes a count no end will release. A resting order filled in parts further apart than this
/// has its end go out at the deadline, under its last row.
pub(super) const WRAP_COUNT_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// The most orders [`OrderClientIdVenueRegistry`]'s `wrap_holds` counts before it forgets every one holding no wrap: the
/// backstop behind [`WRAP_COUNT_TTL`].
/// shortcut: at the cap the live counts of resting orders go with the idle ones (each such end then goes out at the
/// deadline, under the last row counted after the clear); evict the idlest instead if a day's idle counts reach it.
const WRAP_HOLDS_CAP: usize = 10_000;

/// Which held wraps [`OrderClientIdVenueRegistry::take_released`] lets go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WrapRelease {
    /// The pump's, once per decoded frame: each its rows cover, and each past [`WRAP_HOLD_DEADLINE`].
    Covered,
    /// The exec thread's, each [`HELD_ENDS_TICK`] whatever the socket's state: each its rows covered a tick or more ago
    /// (the pump sends a frame's events right after decoding it, so they are out by then), and each past the deadline.
    /// It overtakes rows only when the core's lane stayed full for a whole tick, or, past the deadline, rows of the
    /// frame the pump is sending at that instant; each row still unsent then ends the order again, as it did before the hold.
    Tick,
    /// A graceful stop, after the pump has stopped: every one.
    All,
}

/// [`OrderClientIdVenueRegistry`]'s `live_order_ids`: `cloid → oid` and its reverse, kept in step.
#[derive(Default)]
struct LiveOrderIds {
    by_cloid: HashMap<String, u64>,
    by_oid: HashMap<u64, String>,
}

impl LiveOrderIds {
    /// `cloid` rests under `oid` now (a modify's new one replaces its old one in both maps).
    fn insert(&mut self, cloid: &str, oid: u64) {
        if let Some(old) = self.by_cloid.insert(cloid.to_string(), oid) {
            self.by_oid.remove(&old);
        }
        self.by_oid.insert(oid, cloid.to_string());
    }

    /// Forget `cloid`'s oid in both maps, giving it back.
    fn remove(&mut self, cloid: &str) -> Option<u64> {
        let oid = self.by_cloid.remove(cloid)?;
        self.by_oid.remove(&oid);
        Some(oid)
    }
}

/// One venue order's entry in [`OrderClientIdVenueRegistry`]'s `wrap_holds`.
struct WrapHold {
    /// The GROSS size of the rows counted (before a base-token commission is netted out of a spot fill), in whole lots
    /// of `sz_decimals`: integers add up exactly where float sizes fall an ulp short.
    lots: u64,
    /// The size decimals of the coin its rows were counted in.
    sz_decimals: u32,
    /// The trade ids of the rows counted, the last one last: a row counts once, whatever lists it again.
    tids: Vec<TradeId>,
    /// When the last of them was counted.
    counted_at: Option<Instant>,
    /// Our order's key, from a wrap of it held here: what a row naming the order by its `oid` alone is named by
    /// ([`OrderClientIdVenueRegistry::order_of_oid`]).
    order: Option<OrderIdKey>,
    /// The terminal wraps waiting, each with when it was held.
    held: Vec<(OrderFilled, Instant)>,
    /// When the last of its wraps went out (`None`: none has yet).
    released: Option<Instant>,
}

impl WrapHold {
    fn new() -> Self {
        Self {
            lots: 0,
            sz_decimals: 0,
            tids: Vec::new(),
            counted_at: None,
            order: None,
            held: Vec::new(),
            released: None,
        }
    }

    /// Push into `out` each held wrap `due` lets go: under the last row counted (a fill the core folded, so the end is
    /// told at its last known money), or as it came when none was.
    fn release(&mut self, now: Instant, due: WrapRelease, out: &mut Vec<Event>) {
        if self.held.is_empty() {
            return;
        }
        let (counted, lots, sz_decimals) = (self.tids.last(), self.lots, self.sz_decimals);
        // rows counted a tick ago or more are sent ([`WrapRelease::Tick`])
        let sent =
            self.counted_at.is_some_and(|at| now.saturating_duration_since(at) >= HELD_ENDS_TICK);
        let goes = |wrap: &OrderFilled, at: Instant| {
            let covered = counted.is_some() && lots >= lots_of(wrap.fill.last_qty, sz_decimals);
            let due = match due {
                WrapRelease::All => true,
                WrapRelease::Covered => covered,
                WrapRelease::Tick => covered && sent,
            };
            due || now.saturating_duration_since(at) >= WRAP_HOLD_DEADLINE
        };
        let (going, kept): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.held).into_iter().partition(|(wrap, at)| goes(wrap, *at));
        self.held = kept;
        for (mut wrap, _) in going {
            if let Some(tid) = counted {
                wrap.fill.trade_id = tid.clone();
            }
            out.push(Event::OrderFilled(wrap));
            self.released = Some(now);
        }
    }
}

/// `qty` in whole lots of `sz_decimals` decimals, the venue's size step.
fn lots_of(qty: f64, sz_decimals: u32) -> u64 {
    (qty * 10f64.powi(sz_decimals as i32)).round() as u64
}

/// `holds`' entry for `oid`, made when there is none (at [`WRAP_HOLDS_CAP`], after forgetting every entry holding no
/// wrap).
fn entry(holds: &mut HashMap<u64, WrapHold>, oid: u64) -> &mut WrapHold {
    if holds.len() >= WRAP_HOLDS_CAP && !holds.contains_key(&oid) {
        holds.retain(|_, hold| !hold.held.is_empty());
    }
    holds.entry(oid).or_insert_with(WrapHold::new)
}

/// The most trade ids [`OrderClientIdVenueRegistry::first_sight_of_fill`] remembers before it forgets them all.
/// 50k ids is a few MB; a forgotten id only costs a re-emission the engine's own never-pruned
/// `seen_trade_ids` collapses, i.e. exactly the behaviour before the ledger existed.
pub(super) const SEEN_FILLS_CAP: usize = 50_000;

/// How long a retired oid suppresses a stale `orderUpdates` cancel. A cancel-replace's stale cancel
/// arrives within a beat; 30 s is a generous ceiling that still bounds the map.
pub(super) const RETIRED_TTL: std::time::Duration = std::time::Duration::from_secs(30);

impl OrderClientIdVenueRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Derive `order_client_id`'s cloid, record `cloid → order_client_id`, and return the cloid to put on the wire.
    pub fn register(&self, order_client_id: &str) -> String {
        let cloid = cloid_from_order_client_id(order_client_id);
        self.inner.lock().unwrap().insert(cloid.clone(), order_client_id.to_string());
        cloid
    }

    /// [`Self::register`] for an order a PREVIOUS session placed (the exec client's `adopt_restored`,
    /// `client.rs`'s `with_venue_hooks`): `cloid → order_client_id` resolves from now on, and the cloid is remembered as
    /// restored so it is NOT proof of authorship for the first-snapshot floor. ⚠ That floor drops a
    /// pre-spawn row only when the order is foreign, and an adoption can run BEFORE the pump's first
    /// `userFills` snapshot: reading a restored order as ours would fold the previous session's fills
    /// into a fresh `Account`. The fills of the window the process was down are the reconcile pass's.
    pub fn register_restored(&self, order_client_id: &str) -> String {
        let cloid = self.register(order_client_id);
        self.restored.lock().unwrap().insert(cloid.clone());
        cloid
    }

    /// Was `cloid` seeded by [`Self::register_restored`] (a previous session's order)?
    pub fn is_restored(&self, cloid: &str) -> bool {
        self.restored.lock().unwrap().contains(cloid)
    }

    /// The framework order client id a venue `cloid` maps to, if exec registered it this session (else `None`,
    /// so a foreign/unknown order's event keeps the venue id and the core drops it as not-ours).
    pub fn resolve(&self, cloid: &str) -> Option<String> {
        self.inner.lock().unwrap().get(cloid).cloned()
    }

    /// Pump side: record that a `userFills` row with trade id `tid` was decoded, and say whether this
    /// is the FIRST time this process has seen it. `false` = a replay of a row already seen.
    /// ⚠ shortcut: the ledger is cleared at [`SEEN_FILLS_CAP`] entries, so a very old row may count
    /// as new again; the engine's own trade-id dedup is still behind it.
    pub fn first_sight_of_fill(&self, tid: &TradeId) -> bool {
        let mut seen = self.seen_fills.lock().unwrap();
        if seen.len() >= SEEN_FILLS_CAP {
            seen.clear();
        }
        seen.insert(tid.clone())
    }

    /// Pump side: `cloid`'s order rests under `oid` now (only a cloid this process registered).
    pub fn learn_live_oid(&self, cloid: &str, oid: u64) {
        if self.inner.lock().unwrap().contains_key(cloid) {
            self.live_order_ids.lock().unwrap().insert(cloid, oid);
        }
    }

    /// Exec side: drop whatever was learned for `cloid` — called just before a modify is sent, so
    /// only rows streamed AFTER the send can be read as its outcome.
    pub fn forget_live_oid(&self, cloid: &str) {
        self.live_order_ids.lock().unwrap().remove(cloid);
    }

    /// Exec side: CONSUME the oid the pump learned for `cloid`, if any.
    pub fn take_live_oid(&self, cloid: &str) -> Option<u64> {
        self.live_order_ids.lock().unwrap().remove(cloid)
    }

    /// Mark `oid` retired by a native modify — the pump then suppresses a subsequent stale
    /// `orderUpdates` cancel of it. Opportunistically prunes expired entries.
    pub fn retire_oid(&self, oid: u64) {
        let mut m = self.retired.lock().unwrap();
        let now = std::time::Instant::now();
        m.retain(|_, t| now.duration_since(*t) < RETIRED_TTL);
        m.insert(oid, now);
        drop(m);
        // its stale cancel is suppressed, so the count of its rows is forgotten here
        self.forget_count(oid);
    }

    /// If `oid` is a retired oid still inside the suppression window, CONSUME it (remove) and return
    /// `true` so the pump drops that one stale cancel; expired/unknown → `false`. Prunes as it goes.
    pub fn take_retired(&self, oid: u64) -> bool {
        let mut m = self.retired.lock().unwrap();
        let now = std::time::Instant::now();
        m.retain(|_, t| now.duration_since(*t) < RETIRED_TTL);
        m.remove(&oid).is_some()
    }

    /// **Hold an order's end until its money came** (the `/exchange` answer's, the confirm's and an `orderUpdates` row's
    /// terminal `OrderFilled` of one of our orders, each named by its `oid`): the wrap is kept here and `None` comes back;
    /// it goes out from [`Self::count_fill`] or [`Self::take_released`]. Any other event, and a wrap of no size or with
    /// no `oid`, comes back to be sent as it is. Each event is its own message to the core, so a wrap sent before its
    /// `userFills` rows makes each of them end the order again, and one sent after them under the `oid` (no fill's
    /// trade id) ends it with nothing told.
    pub(crate) fn hold_wrap(&self, event: Event, now: Instant) -> Option<Event> {
        let Event::OrderFilled(wrap) = event else { return Some(event) };
        let Some(oid) =
            venue_oid(wrap.fill.trade_id.text().as_str()).filter(|_| wrap.fill.last_qty > 0.0)
        else {
            return Some(Event::OrderFilled(wrap));
        };
        let mut holds = self.wrap_holds.lock().unwrap_or_else(PoisonError::into_inner);
        let hold = entry(&mut holds, oid);
        hold.order = Some(wrap.order_client_id);
        hold.held.push((wrap, now));
        None
    }

    /// Pump side, for a `userFills` row of one of our orders `oid` it hands on: add its GROSS size, in lots of its
    /// coin's `sz_decimals` (those of the order's first row counted, for every later one), and remember its trade id
    /// `tid` (a row already counted adds nothing); each held wrap of `oid` the rows now cover goes into `out` (right
    /// after the row) under `tid`.
    pub(crate) fn count_fill(
        &self,
        oid: u64,
        gross: f64,
        sz_decimals: u32,
        tid: TradeId,
        now: Instant,
        out: &mut Vec<Event>,
    ) {
        let mut holds = self.wrap_holds.lock().unwrap_or_else(PoisonError::into_inner);
        let hold = entry(&mut holds, oid);
        if hold.tids.contains(&tid) {
            return;
        }
        // one entry never adds lots of two sizes (a coin's decimals changed, or first listed, between two rows)
        if hold.tids.is_empty() {
            hold.sz_decimals = sz_decimals;
        }
        // a size past u64 lots (a hostile frame) saturates: the pump thread never panics on input
        hold.lots = hold.lots.saturating_add(lots_of(gross, hold.sz_decimals));
        hold.tids.push(tid);
        hold.counted_at = Some(now);
        hold.release(now, WrapRelease::Covered, out);
    }

    /// The key of OUR order venue `oid` names, for a `userFills` row that names its order by `oid` alone (a trigger
    /// order's fill may carry no cloid): the order whose wrap is held here under it, else the registered order the pump
    /// saw resting under it ([`Self::learn_live_oid`]). `None` for any other `oid`: HL gives every order its own,
    /// venue-wide, so no foreign order's row carries one of these.
    pub(crate) fn order_of_oid(&self, oid: u64, sessions: &OrderSessions) -> Option<OrderIdKey> {
        let held = self
            .wrap_holds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&oid)
            .and_then(|hold| hold.order);
        held.or_else(|| {
            let cloid = self
                .live_order_ids
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .by_oid
                .get(&oid)
                .cloned()?;
            self.resolve(&cloid).map(|order_client_id| sessions.parse(&order_client_id))
        })
    }

    /// Forget what was counted of `oid` (its order was canceled or retired by a modify: no end of it comes), unless a
    /// wrap of it is held.
    pub(crate) fn forget_count(&self, oid: u64) {
        let mut holds = self.wrap_holds.lock().unwrap_or_else(PoisonError::into_inner);
        if holds.get(&oid).is_some_and(|hold| hold.held.is_empty()) {
            holds.remove(&oid);
        }
    }

    /// Into `out`, each held wrap `due` lets go ([`WrapRelease`]): the pump's once per decoded frame (a pong too), whose
    /// rows decoded before this frame are already sent; the exec thread's tick; a graceful stop's. Forgets each entry
    /// holding no wrap a deadline after its last wrap went out, or, none gone out, [`WRAP_COUNT_TTL`] after its last row.
    pub(crate) fn take_released(&self, now: Instant, due: WrapRelease, out: &mut Vec<Event>) {
        let mut holds = self.wrap_holds.lock().unwrap_or_else(PoisonError::into_inner);
        if holds.is_empty() {
            return;
        }
        for hold in holds.values_mut() {
            hold.release(now, due, out);
        }
        let within = |at: Instant, ttl: Duration| now.saturating_duration_since(at) < ttl;
        holds.retain(|_, hold| {
            !hold.held.is_empty()
                || match hold.released {
                    Some(at) => within(at, WRAP_HOLD_DEADLINE),
                    None => hold.counted_at.is_some_and(|at| within(at, WRAP_COUNT_TTL)),
                }
        });
    }
}
