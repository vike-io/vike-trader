//! The values a ForexConnect call takes and returns: an order's side, a placement's ids, a lost placement's terms, a rate.

/// One side of an FX order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OrderSideWire {
    Buy,
    Sell,
}

impl OrderSideWire {
    /// ForexConnect's `BuySell` code.
    pub(super) fn code(self) -> &'static str {
        match self {
            OrderSideWire::Buy => "B",
            OrderSideWire::Sell => "S",
        }
    }
}

/// Result of placing an order — all ids needed to cancel it.
#[derive(Clone, Debug)]
pub(crate) struct PlacedOrder {
    pub order_id: vike_model::OrderVenueId,
    pub offer_id: String,
    pub account_id: String,
    /// The limit price the shim SENT (the caller's rate snapped onto the grid, or the pip-distance
    /// price of the unpriced entry), or `0.0` for a market placement - a true-market order carries no
    /// resting price, so its execution price arrives with the fill on the async event lane. The
    /// adapter logs it beside the VENUE's own rate ([`FxcmSession::order_rate`]).
    pub rate: f64,
}

/// What a placement SENT, kept when its reply was lost (the outcome is UNKNOWN) so a later
/// [`FxcmSession::find_order`] can look the order up in the venue's Orders table and tell it from any
/// other: the RequestID the shim sent it with, plus every term the shim checks a candidate row against.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingLookup {
    pub request_id: String,
    pub account_id: String,
    pub offer_id: String,
    pub side: OrderSideWire,
    /// Base units (`lots * base_unit_size`), the unit the venue's `Amount` is in.
    pub amount: i32,
    /// A limit entry (its `rate` is checked), as opposed to a market order.
    pub limit: bool,
    /// The rate the shim sent (`0.0` for a market order).
    pub rate: f64,
}

/// What the venue's Orders table holds for one order ([`FxcmSession::order_rate`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VenueRate {
    pub rate: f64,
    /// The instrument's price grid (`10^-digits`); `0.0` when the shim could not read it.
    pub tick: f64,
}
