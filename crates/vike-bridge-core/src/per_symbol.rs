//! One account engine, many symbols: a [`VenueRest`] that signs every order, cancel, modify and
//! status query on the ORDER's own symbol, with THAT symbol's price/qty grid. Owner ruling
//! 2026-10-03/04: *an account trades any symbol of its exchange, added when first traded*; the engine
//! is per account and the adapter signs on the order's symbol, never on the mounted one.
//!
//! * **The mounted symbol is the default.** An order whose symbol is the mounted one (any case) or is
//!   empty goes to the mounted client UNCHANGED, byte for byte; the factory is never asked.
//! * **Another symbol gets its own client**, built lazily by the venue's [`ClientFactory`] (which
//!   fetches that symbol's grid, off the core thread, on the exec thread) and cached for the life of
//!   the router. A factory failure is a terminal `OrderRejected` carrying its reason (submit), a
//!   `Err` (cancel) or a non-terminal `OrderModifyRejected` (modify): nothing is ever signed on a
//!   guessed grid or on the mounted symbol. The fetch is bounded by the transport's own timeout.
//! * **Every client follows its symbol's LENT grid** where the router was given the gatewayhub's lender
//!   ([`VenueRestPerSymbol::with_grids`], G4): the mounted client and each foreign one hold the symbol's
//!   [`GridCell`], and a call that finds the cell's generation moved first moves the client onto the new grid in place
//!   ([`GridBorrower::regrid`], the venue's own setter: no network, no rebuild), so an order signs on the grid the
//!   door admitted it on and a venue's grid change reaches the wire within the lender's refresh, not at a restart.
//!   With no lender (a smoke, a tool) a client keeps the grid it was built on.
//! * **A cancel or a status query never waits for the grid where the venue supplies a light factory**
//!   ([`VenueRestPerSymbol::with_light_factory`]; bybit, okx and binance PERP do, binance spot and aster do
//!   not yet): they take the full client when one exists, else a client built with no network, so a
//!   foreign order's cancel after a restart survives a down grid endpoint. Modify still needs the grid.
//! * **Cancel, modify and status know their symbol from [`OrderClientIdSymbols`]**, filled at submit (and read
//!   from the order on modify), by the order's KEY. An order the router never saw (an order adopted by reconcile, or one
//!   from before a restart) falls back to the MOUNTED symbol: the venue answers "unknown order" there.
//!   Carrying the symbol on `ExecutionClient`/`ExecutionClientActorCommand`/`VenueRest` would close that; that seam
//!   change is declined (decision 0250), so the map stays.
//!
//! The map is shared (`Arc`) between the command loop's router and the confirm worker's router, so a
//! status query for a foreign order lands on the right symbol too. ONE copy for binance, aster and
//! okx, used as is, and for bybit inside its own `VenueRestPerSymbol`
//! (`crates/bridges/bybit/src/execution/rest/per_symbol.rs`), which adds bybit's account-mode check before a submit
//! and strikes a refused cancel from its cancel notes: those two are bybit's alone and stay there.
//! okx's contract sizes (`crates/bridges/okx/src/execution/rest/per_symbol.rs`'s `ContractSizes`) stay in okx. Each
//! venue keeps its OWN refusal log line ([`RefusalLog`]: its target and its words), handed in at
//! [`VenueRestPerSymbol::new`].
//!
//! [`OrderClientIdSymbols`] is also the table alpaca, oanda and vike-ibkr stamp a fill's symbol from, bounded at
//! each venue's own cap and with each venue's own line when it is full ([`OrderClientIdSymbols::with_cap`]).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_execution::OrderKeyIndex;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderRequest, SymbolProperties};
use vike_order_sessions::OrderSessions;
use vike_utility::mutex::lock;

use crate::confirm::ConfirmByOrderClientId;
#[cfg(doc)]
use crate::grid_cell::GridCell;
use crate::grid_cell::{GridBorrower, GridHold, GridLender};
use crate::refusals::VenueFailure;
use crate::rest::{VenueRest, modify_not_sent, refused};
use crate::transport::VenueApiError;

/// Builds the client for an order symbol other than the mounted one, or says why it cannot: the bridge's refusal,
/// nothing sent ([`VenueFailure::own`] coded `0`, a variant of the bridge's own catalog), shown to the operator verbatim
/// and carried by the refused submit, modify or cancel as its `error`. Runs blocking REST (the grid fetch): exec
/// thread only.
pub type ClientFactory<R> = Box<dyn Fn(&str) -> Result<R, VenueFailure> + Send + Sync>;

/// The venue's own line for an order refused because no client could be built for its symbol
/// (`why` is the factory's reason). A plain `fn` so each venue's `tracing` target and words stay its
/// own: a log target is a compile-time constant of the callsite, so it cannot be a parameter here.
pub type RefusalLog = fn(&OrderRequest, &str);

/// Which symbol each order was submitted on, by the order's KEY (an [`OrderKeyIndex`]): the ONE such table of every
/// bridge. An empty symbol is never recorded.
///
/// * **The router's** ([`VenueRestPerSymbol`]; binance, aster, bybit, okx) records only the orders OFF the
///   mounted symbol, in a table with no cap (`OrderClientIdSymbols::default()`) that nothing empties (`record` says why).
///   It also keeps the FOREIGN symbols the command loop's router has been asked about since the
///   gap-sentinel last looked ([`Self::touch`], [`Self::take_touched`]): the sentinel replays the history
///   of those, and of the mounted symbol, instead of every symbol the engine ever admitted.
/// * **A bridge whose fills carry the symbol their ORDER was submitted under** (alpaca, oanda, vike-ibkr)
///   records every order in a table bounded at the venue's own cap ([`Self::with_cap`]), and each order's
///   entry leaves when it ends ([`Self::forget`]).
pub struct OrderClientIdSymbols {
    by_key: Mutex<OrderKeyIndex<String>>,
    touched: Mutex<Vec<String>>,
    /// The most orders kept; `OrderClientIdSymbols::default()`'s is `usize::MAX`.
    cap: usize,
    /// The venue's own line for an order not recorded because the table is full: a plain `fn`, so its
    /// `tracing` target and words stay the venue's (as [`RefusalLog`]'s do).
    full_log: fn(&str, usize),
}

impl Default for OrderClientIdSymbols {
    /// The router's table: no cap, so nothing is ever refused and the log never runs.
    fn default() -> Self {
        Self::with_cap(usize::MAX, |_, _| {})
    }
}

impl OrderClientIdSymbols {
    /// A table that keeps at most `cap` orders. Past it a new order is not recorded and
    /// `full_log(the order's key number, cap)` says so; nothing is evicted to make room, because a live order's entry
    /// is the only thing that books its fill. Entries leave with their order ([`Self::forget`]), so the cap
    /// is a leak guard.
    pub fn with_cap(cap: usize, full_log: fn(&str, usize)) -> Self {
        Self { by_key: Mutex::default(), touched: Mutex::default(), cap, full_log }
    }

    /// Remember that the order keyed `key` was submitted (or, for a restored order, taught) under `symbol`. Past the
    /// cap `full_log` is told the order by its key's number, and nothing is evicted.
    pub fn record(&self, key: OrderIdKey, symbol: &str) {
        if key.is_empty() || symbol.is_empty() {
            return;
        }
        let mut by_key = lock(&self.by_key);
        if by_key.len() >= self.cap && !by_key.contains_key(key) {
            (self.full_log)(&key.number().to_string(), self.cap);
            return;
        }
        // shortcut (the router's table): never evicted, one short entry per foreign order for the life
        // of the process. A CLEARED map once sent a live order's cancel to the mounted symbol, where the
        // venue's "unknown order" is swallowed as "already gone": a LIVE order reported canceled. Evict
        // only when the exec thread learns an order is terminal, if the growth ever matters.
        by_key.insert(key, symbol.to_string());
    }

    /// The orders the core restored at boot (`ExecutionClient::adopt_restored`'s orders): each one
    /// that names a symbol is recorded by its key, so its cancel goes to its own symbol and its fill carries it;
    /// an empty symbol is skipped, and the venue order id is not this table's. Never touches the
    /// network (the fold calls it).
    pub fn adopt(&self, orders: &[vike_execution::RestoredOrder]) {
        for o in orders {
            self.record(o.order_client_id, &o.symbol);
        }
    }

    /// The symbol the order keyed `key` was recorded under.
    pub fn symbol_of(&self, key: OrderIdKey) -> Option<String> {
        lock(&self.by_key).get(key).cloned()
    }

    /// The symbol a fill of the order keyed `key` carries: the one the order was submitted under, else the venue's
    /// own spelling `venue_symbol` (an order nobody recorded).
    pub fn label(&self, key: OrderIdKey, venue_symbol: &str) -> String {
        self.symbol_of(key).unwrap_or_else(|| venue_symbol.to_string())
    }

    /// Drop what is kept for the order keyed `key`: its order ended.
    pub fn forget(&self, key: OrderIdKey) {
        lock(&self.by_key).remove(key);
    }

    /// A command (submit, cancel, modify, status) named the foreign `symbol`: the next gap-sentinel reads it.
    /// Upper-cased, de-duplicated and bounded by the engine's own cap of extra symbols; an empty symbol is
    /// the mounted one and is never kept (the sentinel always reads that).
    pub fn touch(&self, symbol: &str) {
        let symbol = symbol.to_ascii_uppercase();
        let mut touched = lock(&self.touched);
        if !symbol.is_empty()
            && touched.len() < vike_execution::MAX_EXTRA_SYMBOLS
            && !touched.contains(&symbol)
        {
            touched.push(symbol);
        }
    }

    /// The foreign symbols touched since the last call, oldest first; the list starts again.
    pub fn take_touched(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.touched))
    }
}

/// How long a failed client build (a grid fetch that found no row or could not be reached) is
/// remembered, so a burst of orders on a bad symbol costs ONE blocking fetch on the exec thread, not
/// one per order (and a cancel queued behind them does not wait for N timeouts). Shortcut: not
/// configurable and no early retry; a symbol the venue lists a moment later is tried again after this
/// long.
pub const NEGATIVE_TTL: Duration = Duration::from_secs(30);

struct Clients<R> {
    mounted: R,
    /// Upper-cased order symbol -> its client.
    others: HashMap<String, R>,
    /// Upper-cased order symbol -> when its build failed, and why ([`NEGATIVE_TTL`]).
    failed: HashMap<String, (Instant, VenueFailure)>,
    /// Upper-cased order symbol -> its GRID-LESS client, built by `make_light` for cancel and status.
    light: HashMap<String, R>,
    /// Upper-cased order symbol (empty: the mounted one) -> the lent cell its client signs on
    /// ([`VenueRestPerSymbol::with_grids`]).
    holds: HashMap<String, GridHold>,
}

/// See the module doc.
pub struct VenueRestPerSymbol<R> {
    mounted_symbol: String,
    clients: Mutex<Clients<R>>,
    make: ClientFactory<R>,
    /// Builds a client that signs a cancel or a status query with NO network: those two never format a
    /// price or a size, so a venue whose grid fetch is down or slow must not hold them up. `None` =
    /// they take the full client like every other call (aster, and binance spot, today).
    make_light: Option<ClientFactory<R>>,
    order_client_ids: Arc<OrderClientIdSymbols>,
    refusal_log: RefusalLog,
    /// The gatewayhub's lender and the venue's in-place setter ([`Self::with_grids`]); `None` = every client keeps
    /// the grid it was built on.
    grids: Option<(GridLender, Regrid<R>)>,
}

/// A client's in-place move onto a new grid ([`GridBorrower::regrid`], as [`VenueRestPerSymbol::with_grids`] keeps it).
type Regrid<R> = fn(&mut R, SymbolProperties);

impl<R> VenueRestPerSymbol<R> {
    /// `mounted_symbol` is the label orders on the mounted instrument carry (the core label, `.P`
    /// included on a binance-family perp lane; okx's `instId`). `refusal_log` is the venue's own
    /// line for a submit refused for want of a client ([`RefusalLog`]).
    pub fn new(
        mounted_symbol: impl Into<String>,
        mounted: R,
        make: ClientFactory<R>,
        order_client_ids: Arc<OrderClientIdSymbols>,
        refusal_log: RefusalLog,
    ) -> Self {
        Self {
            mounted_symbol: mounted_symbol.into(),
            clients: Mutex::new(Clients {
                mounted,
                others: HashMap::new(),
                failed: HashMap::new(),
                light: HashMap::new(),
                holds: HashMap::new(),
            }),
            make,
            make_light: None,
            order_client_ids,
            refusal_log,
            grids: None,
        }
    }

    /// **Every client signs on its symbol's lent grid** (G4): the mounted client and each foreign one borrow the
    /// symbol's [`GridCell`] from `lender` on their first call, and are moved onto the cell's grid
    /// ([`GridBorrower::regrid`]) whenever its generation moved, before the call is made. A symbol the lender has no
    /// cell for keeps the grid its client was built on, and is asked again on its next call.
    #[must_use]
    pub fn with_grids(mut self, lender: GridLender) -> Self
    where
        R: GridBorrower,
    {
        self.grids = Some((lender, R::regrid));
        self
    }

    /// `client` (of `symbol`, kept under `key`) moved onto its lent grid when the cell moved since it was last set.
    /// Under the router's lock, which the lender's refresh never takes: one atomic load when nothing moved.
    fn follow(
        &self,
        holds: &mut HashMap<String, GridHold>,
        key: &str,
        symbol: &str,
        client: &mut R,
    ) {
        let Some((lend, regrid)) = &self.grids else { return };
        if !holds.contains_key(key) {
            let Ok(cell) = lend.lend(symbol) else { return };
            holds.insert(key.to_owned(), GridHold::new(cell));
        }
        if let Some(grid) = holds.get_mut(key).and_then(GridHold::moved) {
            regrid(client, grid);
        }
    }

    /// Cancel and status of a foreign order use the client `make_light` builds (it must fetch nothing)
    /// unless the full one already exists. After a restart a foreign order's cancel then does not wait
    /// for, nor fail with, the venue's grid fetch (HALT's mass-cancel over many symbols would
    /// otherwise serialise behind one fetch each). Modify and submit still need the grid.
    #[must_use]
    pub fn with_light_factory(mut self, make_light: ClientFactory<R>) -> Self {
        self.make_light = Some(make_light);
        self
    }

    /// The label orders on the mounted instrument carry, as given to [`Self::new`].
    pub fn mounted_symbol(&self) -> &str {
        &self.mounted_symbol
    }

    /// [`Self::on`] for a modify of `order`: on its own symbol (a symbol not mounted is touched in the
    /// order client id table), or, when it names none, on the one its order was recorded under by its key; a client
    /// that cannot be had answers the non-terminal `OrderModifyRejected` in its words.
    fn modify_on(&self, order: &OrderRequest, f: impl FnOnce(&R) -> Vec<Event>) -> Vec<Event> {
        let symbol = if order.symbol.is_empty() {
            self.symbol_of(order.order_client_id)
        } else {
            if !self.is_mounted(&order.symbol) {
                self.order_client_ids.touch(&order.symbol);
            }
            order.symbol.as_str().to_owned()
        };
        // No client could be had, so nothing was sent; the factory's words are the bridge's own.
        self.on(&symbol, f).unwrap_or_else(|why| vec![modify_not_sent(order, why)])
    }

    /// [`Self::on`] for the calls that never format a price or a size (cancel, status).
    fn on_light<X>(&self, symbol: &str, f: impl FnOnce(&R) -> X) -> Result<X, VenueFailure> {
        let Some(make_light) = &self.make_light else { return self.on(symbol, f) };
        let mut clients = lock(&self.clients);
        if self.is_mounted(symbol) {
            return Ok(f(&clients.mounted));
        }
        let key = symbol.to_uppercase();
        let Clients { others, light, .. } = &mut *clients;
        if let Some(full) = others.get(&key) {
            return Ok(f(full));
        }
        match light.entry(key) {
            Entry::Occupied(e) => Ok(f(e.get())),
            Entry::Vacant(e) => Ok(f(e.insert(make_light(symbol)?))),
        }
    }

    /// Run `f` on the mounted client (the confirm closure's lazy server-time read, a mounted batch), on its lent grid.
    pub fn with_mounted<X>(&self, f: impl FnOnce(&R) -> X) -> X {
        let mut clients = lock(&self.clients);
        let Clients { mounted, holds, .. } = &mut *clients;
        self.follow(holds, "", &self.mounted_symbol, mounted);
        f(mounted)
    }

    /// The mounted symbol (any case) or an empty one.
    pub fn is_mounted(&self, symbol: &str) -> bool {
        symbol.is_empty() || symbol.eq_ignore_ascii_case(&self.mounted_symbol)
    }

    /// Run `f` on the client for `symbol`, building (and caching) it first when it is not mounted.
    /// `Err` is the factory's refusal (remembered for [`NEGATIVE_TTL`]).
    pub fn on<X>(&self, symbol: &str, f: impl FnOnce(&R) -> X) -> Result<X, VenueFailure> {
        let mut clients = lock(&self.clients);
        if self.is_mounted(symbol) {
            let Clients { mounted, holds, .. } = &mut *clients;
            self.follow(holds, "", &self.mounted_symbol, mounted);
            return Ok(f(mounted));
        }
        let key = symbol.to_uppercase();
        if let Some((at, why)) = clients.failed.get(&key)
            && at.elapsed() < NEGATIVE_TTL
        {
            return Err(why.clone());
        }
        let Clients { others, failed, holds, .. } = &mut *clients;
        let client = match others.entry(key.clone()) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => match (self.make)(symbol) {
                Ok(client) => {
                    failed.remove(&key);
                    e.insert(client)
                }
                Err(why) => {
                    failed.insert(key, (Instant::now(), why.clone()));
                    return Err(why);
                }
            },
        };
        self.follow(holds, &key, symbol, client);
        Ok(f(client))
    }

    /// The symbol the order keyed `key` was recorded under (empty for the mounted one, or an order the router never
    /// saw), touched for the gap-sentinel.
    fn symbol_of(&self, key: OrderIdKey) -> String {
        let symbol = self.order_client_ids.symbol_of(key).unwrap_or_default();
        self.order_client_ids.touch(&symbol);
        symbol
    }

    /// The submit's bookkeeping, before its client is asked: a FOREIGN order is recorded on its symbol by its key
    /// and the symbol touched for the gap-sentinel; a mounted one records nothing.
    pub fn note_submit(&self, request: &OrderRequest) {
        if !self.is_mounted(&request.symbol) {
            self.order_client_ids.record(request.order_client_id, &request.symbol);
            self.order_client_ids.touch(&request.symbol);
        }
    }

    /// Every order of the batch is on the mounted symbol (or names none).
    pub fn all_mounted(&self, requests: &[OrderRequest]) -> bool {
        requests.iter().all(|r| self.is_mounted(&r.symbol))
    }

    /// The mounted client's native batch cancel when no key is a foreign order; otherwise `cancel_one`
    /// per key, first error wins (the `VenueRest` default). `cancel_one` is the caller's own cancel, so
    /// a wrapper's per-cancel bookkeeping (bybit's cancel notes) runs for each key of the fan-out.
    pub fn cancel_batch_with(
        &self,
        keys: &[OrderIdKey],
        sessions: &OrderSessions,
        cancel_one: impl Fn(OrderIdKey) -> Result<crate::rest::OrderCancelAck, VenueApiError>,
    ) -> Result<(), VenueApiError>
    where
        R: VenueRest,
    {
        if keys.iter().all(|&key| self.order_client_ids.symbol_of(key).is_none()) {
            return lock(&self.clients).mounted.cancel_batch(keys, sessions);
        }
        let mut first_err = None;
        for &key in keys {
            if let Err(e) = cancel_one(key) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }
}

/// Each door routes by the order's KEY: a submit records its order by key ([`VenueRestPerSymbol::note_submit`]), and a
/// cancel, status or modify finds the symbol by key.
impl<R: VenueRest> VenueRest for VenueRestPerSymbol<R> {
    fn submit_order(&self, request: &OrderRequest, sessions: &OrderSessions) -> Vec<Event> {
        self.note_submit(request);
        // A first order on a symbol fetches its grid here: what that spent counts, so the age is asked again.
        self.on(&request.symbol, |r| match crate::exec_actor::too_old_to_post(request) {
            Some(why) => refused(request, why),
            None => r.submit_order(request, sessions),
        })
        .unwrap_or_else(|why| {
            (self.refusal_log)(request, &why.err.msg);
            refused(request, why)
        })
    }

    /// The order's own symbol's client's answer, or the factory's refusal (nothing sent).
    fn cancel_order_typed(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
    ) -> Result<crate::rest::OrderCancelAck, VenueFailure> {
        let symbol = self.symbol_of(key);
        self.on_light(&symbol, |r| r.cancel_order_typed(key, sessions)).unwrap_or_else(Err)
    }

    fn confirm_order(&self, key: OrderIdKey, sessions: &OrderSessions, ts: i64) -> Vec<Event> {
        let symbol = self.symbol_of(key);
        self.on_light(&symbol, |r| r.confirm_order(key, sessions, ts)).unwrap_or_default()
    }

    fn modify_order(
        &self,
        order: &OrderRequest,
        sessions: &OrderSessions,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Vec<Event> {
        self.modify_on(order, |r| r.modify_order(order, sessions, new_qty, new_price))
    }

    fn modify_trigger(
        &self,
        order: &OrderRequest,
        sessions: &OrderSessions,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Vec<Event> {
        self.modify_on(order, |r| {
            r.modify_trigger(order, sessions, new_qty, new_price, new_trigger_price)
        })
    }

    /// A refused order was never routed: the mounted client's answer (no symbol's client is built for it).
    fn submit_refused(
        &self,
        request: &OrderRequest,
        why: crate::refusals::RefusalBridgeCoreOrder,
    ) -> Vec<Event> {
        self.with_mounted(|m| m.submit_refused(request, why))
    }

    /// The mounted client's native batch when EVERY order is on the mounted symbol; otherwise the
    /// per-order fan-out, which routes each order to its own symbol.
    fn submit_batch(&self, requests: &[OrderRequest], sessions: &OrderSessions) -> Vec<Event> {
        if self.all_mounted(requests) {
            return self.with_mounted(|m| m.submit_batch(requests, sessions));
        }
        requests.iter().flat_map(|r| self.submit_order(r, sessions)).collect()
    }

    /// The mounted client's native batch when no key is a foreign order; otherwise per key, first error
    /// wins (the `VenueRest` default).
    fn cancel_batch(
        &self,
        keys: &[OrderIdKey],
        sessions: &OrderSessions,
    ) -> Result<(), VenueApiError> {
        self.cancel_batch_with(keys, sessions, |key| self.cancel_order(key, sessions))
    }
}

/// The active confirm asks about the order's OWN symbol (a foreign order) or the mounted one.
impl<R: ConfirmByOrderClientId> ConfirmByOrderClientId for VenueRestPerSymbol<R> {
    const LOOKUP_WINDOW: Option<Duration> = R::LOOKUP_WINDOW;

    fn confirm_when(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
        ts: i64,
        absent_rejects: bool,
    ) -> Vec<Event> {
        let symbol = self.symbol_of(key);
        self.on_light(&symbol, |r| r.confirm_when(key, sessions, ts, absent_rejects))
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "per_symbol_tests.rs"]
mod tests;
