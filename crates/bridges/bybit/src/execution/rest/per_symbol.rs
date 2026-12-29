//! One account engine, many symbols: bybit's router, which signs every order, cancel, modify and
//! status query on the ORDER's own symbol, with THAT symbol's price/qty grid. The rule (the mounted
//! default, the lazily built and cached foreign client from `instruments-info`, the negative cache,
//! the light client for cancel and status, the order client id map and its mounted fallback) is
//! `vike_bridge_core::per_symbol`'s `VenueRestPerSymbol`, one copy for binance, aster, bybit and okx, held
//! inside this type; its module doc is the contract. Bybit's departure stays here: **a submit passes the
//! account-mode check first** ([`VenueRestPerSymbolBybit::with_mode_check`]: `crate::account::modes`): a symbol held in
//! hedge position mode is put in one-way, or its order is refused in words. A cancel, modify or status
//! query never asks.

use std::sync::Arc;

use vike_bridge_core::confirm::ConfirmByOrderClientId;
use vike_bridge_core::grid_cell::{GridBorrower, GridLender};
use vike_bridge_core::per_symbol::{self, ClientFactory, OrderClientIdSymbols};
use vike_bridge_core::rest::{VenueRest, refused};
use vike_bridge_core::transport::VenueApiError;
use vike_model::OrderRequest;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use crate::refusals::RefusalBybitOrder;

/// Runs before the FIRST order of a symbol (`crate::account::modes::Modes::ensure`, which caches): `Ok` = the symbol is
/// in the modes the adapter orders in (or was put there), `Err(why)` = the order is refused in those words,
/// nothing signed. Blocking REST: exec thread only.
pub type ModeCheck = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// bybit's line for a submit refused for want of a client (`vike_bridge_core::per_symbol::RefusalLog`).
fn refused_no_client(request: &OrderRequest, why: &str) {
    tracing::warn!(target: "vike_bybit::execution::rest::per_symbol", symbol = %request.symbol, %why, "order refused: no client for its symbol");
}

/// See the module doc.
pub struct VenueRestPerSymbolBybit<R> {
    router: per_symbol::VenueRestPerSymbol<R>,
    /// The account-mode rule every SUBMIT passes first ([`ModeCheck`]). `None` = none (the confirm worker's
    /// router, tests).
    modes: Option<ModeCheck>,
}

impl<R> VenueRestPerSymbolBybit<R> {
    /// `mounted_symbol` is the label orders on the mounted instrument carry.
    pub fn new(
        mounted_symbol: impl Into<String>,
        mounted: R,
        make: ClientFactory<R>,
        order_client_ids: Arc<OrderClientIdSymbols>,
    ) -> Self {
        Self {
            router: per_symbol::VenueRestPerSymbol::new(
                mounted_symbol,
                mounted,
                make,
                order_client_ids,
                refused_no_client,
            ),
            modes: None,
        }
    }

    /// Every submit (single or batch) asks `check` for its symbol first: an `Err` is a terminal
    /// `OrderRejected` in its words and the order is not signed. For a symbol other than the mounted one
    /// the check runs AFTER its grid is fetched, so an unknown symbol is still refused for its grid.
    #[must_use]
    pub fn with_mode_check(mut self, check: ModeCheck) -> Self {
        self.modes = Some(check);
        self
    }

    /// The mode check for `symbol` (empty = the mounted one).
    fn modes_ok(&self, symbol: &str) -> Result<(), String> {
        let Some(check) = &self.modes else { return Ok(()) };
        check(if symbol.is_empty() { self.router.mounted_symbol() } else { symbol })
    }

    /// Cancel and status of a foreign order use the client `make_light` builds (it must fetch nothing)
    /// unless the full one already exists (`vike_bridge_core::per_symbol`'s
    /// `VenueRestPerSymbolBybit::with_light_factory`). Modify and submit still need the grid.
    #[must_use]
    pub fn with_light_factory(mut self, make_light: ClientFactory<R>) -> Self {
        self.router = self.router.with_light_factory(make_light);
        self
    }

    /// Every client signs on its symbol's lent grid and follows it (`vike_bridge_core::per_symbol`'s
    /// `VenueRestPerSymbol::with_grids`, G4); `None` keeps the grid each client was built on.
    #[must_use]
    pub fn with_grids(mut self, lender: Option<GridLender>) -> Self
    where
        R: GridBorrower,
    {
        if let Some(lender) = lender {
            self.router = self.router.with_grids(lender);
        }
        self
    }
}

impl<R: VenueRest> VenueRestPerSymbolBybit<R> {
    /// The submit of `request` on its own symbol's client, `send` the call that signs it there: the account-mode check
    /// first, then the order's age asked again.
    fn submit_with(
        &self,
        request: &OrderRequest,
        send: impl FnOnce(&R) -> Vec<Event>,
    ) -> Vec<Event> {
        self.router.note_submit(request);
        self.router
            .on(&request.symbol, |r| match self.modes_ok(&request.symbol) {
                // The grid fetch and the mode check spend the order's time: the age is asked again before the POST.
                Ok(()) => match vike_bridge_core::exec_actor::too_old_to_post(request) {
                    Some(why) => refused(request, why),
                    None => send(r),
                },
                Err(why) => {
                    tracing::warn!(target: "vike_bybit::execution::rest::per_symbol", symbol = %request.symbol, %why, "order refused: the symbol's account mode is not one this adapter orders in");
                    refused(request, RefusalBybitOrder::ModeRefused { why })
                }
            })
            .unwrap_or_else(|why| {
                refused_no_client(request, &why.err.msg);
                refused(request, RefusalBybitOrder::NoClient { why: why.err.msg })
            })
    }
}

/// Every door forwarded by hand, or the trait's default shadows it: the submit through the mode check, the rest through
/// the shared router, which finds a foreign order's symbol by its KEY (a submit records it so).
impl<R: VenueRest> VenueRest for VenueRestPerSymbolBybit<R> {
    fn submit_order(&self, request: &OrderRequest, sessions: &OrderSessions) -> Vec<Event> {
        self.submit_with(request, |r| r.submit_order(request, sessions))
    }

    fn cancel_order_typed(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
    ) -> Result<vike_bridge_core::rest::OrderCancelAck, vike_bridge_core::refusals::VenueFailure>
    {
        self.router.cancel_order_typed(key, sessions)
    }

    fn confirm_order(&self, key: OrderIdKey, sessions: &OrderSessions, ts: i64) -> Vec<Event> {
        self.router.confirm_order(key, sessions, ts)
    }

    fn modify_order(
        &self,
        order: &OrderRequest,
        sessions: &OrderSessions,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Vec<Event> {
        self.router.modify_order(order, sessions, new_qty, new_price)
    }

    // Forwarded by hand: the trait's default would shadow the venue's trigger modify with its refusal.
    fn modify_trigger(
        &self,
        order: &OrderRequest,
        sessions: &OrderSessions,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Vec<Event> {
        self.router.modify_trigger(order, sessions, new_qty, new_price, new_trigger_price)
    }

    /// The mounted client's native batch when EVERY order is on the mounted symbol; otherwise the
    /// per-order fan-out, which routes each order to its own symbol.
    fn submit_batch(&self, requests: &[OrderRequest], sessions: &OrderSessions) -> Vec<Event> {
        // A mounted batch the mode check refuses falls through to the per-order fan-out, which words
        // each order's refusal (the check caches, so it asks the venue once).
        if self.router.all_mounted(requests) && self.modes_ok("").is_ok() {
            return self.router.with_mounted(|m| m.submit_batch(requests, sessions));
        }
        requests.iter().flat_map(|r| self.submit_order(r, sessions)).collect()
    }

    /// The mounted client's native batch when no key is a foreign order; otherwise per key through
    /// THIS router's cancel, first error wins.
    fn cancel_batch(
        &self,
        keys: &[OrderIdKey],
        sessions: &OrderSessions,
    ) -> Result<(), VenueApiError> {
        self.router.cancel_batch_with(keys, sessions, |key| self.cancel_order(key, sessions))
    }
}

impl<R: ConfirmByOrderClientId> ConfirmByOrderClientId for VenueRestPerSymbolBybit<R> {
    const LOOKUP_WINDOW: Option<std::time::Duration> = R::LOOKUP_WINDOW;

    fn confirm_when(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
        ts: i64,
        absent_rejects: bool,
    ) -> Vec<Event> {
        self.router.confirm_when(key, sessions, ts, absent_rejects)
    }
}
