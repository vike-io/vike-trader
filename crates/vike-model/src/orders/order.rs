//! The resting-order record + the frozen OrderRequest intent.
//! Exact ports of `core/orders.py::OrderResting` and `core/order_intent.py::OrderRequest`
//! (+ `OrderResting::from_request`, the 6-kind B2 dispatch).

use serde::{Deserialize, Serialize};

use crate::orders::client_id::{OrderIdKey, OrderSessionsRender};
use crate::orders::refusals::{RefusalOrderList, RefusalOrderTerms};
use crate::time::{MS_PER_DAY, utc_day};

/// Resting-order kind. Serialized as the Python strings; the kinds appended from `stop_limit` on
/// have no Python twin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderKind {
    Market,
    MarketClose,
    LimitClose,
    Limit,
    Stop,
    Trailing,
    /// A stop at `price` (the trigger) whose fill is a limit at [`OrderResting::limit`]. Once
    /// triggered, a limit this event does not reach turns the order, in place, into a plain
    /// [`OrderKind::Limit`] at that limit (`crate::order_fill_price`'s law).
    StopLimit,
    /// An if-touched order at `price` (the trigger): touched from the favourable side (a buy at or
    /// below, a sell at or above). With no [`OrderResting::limit`] it fills at the activation
    /// price (market-if-touched); with one, it takes the limit part of [`OrderKind::StopLimit`]
    /// (limit-if-touched).
    TakeProfit,
    /// A market order whose unfilled remainder rests, in place, as the plain [`OrderKind::Limit`]
    /// at the price of its first fill. An event that fills it whole fills it as
    /// [`OrderKind::Market`] (`crate::order_fill_price`'s law).
    MarketToLimit,
    /// An opening-auction order ([`TimeInForce::AtOpen`]): it takes part ONCE, at the open of the bar
    /// the caller's session calendar names (the first bar of the next session), at `price` or better
    /// when it carries one. An auction that does not fill it is over: the order ends, it never rests.
    AuctionOpen,
    /// The closing-auction twin of [`OrderKind::AuctionOpen`] ([`TimeInForce::AtClose`]): the close of
    /// the session's last bar. Not [`OrderKind::MarketClose`], which is the close of EVERY bar.
    AuctionClose,
    /// A [`OrderKind::Trailing`] stop whose fill is a limit: it fires by the trailing law, and at the
    /// stop level P it fired at its limit becomes P − [`OrderResting::limit_offset`] for a sell, P +
    /// it for a buy ([`OrderResting::trailing_limit_at`]); from there it is the limit part of
    /// [`OrderKind::StopLimit`], the fire price its activation (`crate::order_fill_price`'s law).
    TrailingLimit,
    /// The if-touched twin of [`OrderKind::Trailing`] (IB `TRAIL MIT`, and `TRAIL LIT` with a
    /// [`OrderResting::limit_offset`]): a sell tracks the LOWEST price since it rests and fires when the
    /// price rises to that low plus its trail, a buy mirrors it. With an offset its limit is set off the
    /// trigger it fired at ([`OrderResting::trailing_limit_at`]), then the limit part of
    /// [`OrderKind::StopLimit`] (`crate::order_fill_price`'s law).
    TrailingTakeProfit,
    /// A market-to-limit at the opening auction (IB `MTL` with TIF `AUC`): filled as a market order at
    /// the open of the bar the caller's session calendar names, exactly as a market
    /// [`OrderKind::AuctionOpen`]; what the lane leaves rests in place as the plain [`OrderKind::Limit`]
    /// at the price the auction booked ([`OrderResting::rest_as_limit`]).
    AuctionOpenToLimit,
}

impl OrderKind {
    /// Every variant, in declaration order (the vocabulary of `crate::VOCABULARIES`: a code is a position here, so a
    /// new variant is appended). A HAND list; the test `order_kind_all_is_every_variant_in_declaration_order` keeps it whole.
    pub const ALL: &'static [OrderKind] = &[
        OrderKind::Market,
        OrderKind::MarketClose,
        OrderKind::LimitClose,
        OrderKind::Limit,
        OrderKind::Stop,
        OrderKind::Trailing,
        OrderKind::StopLimit,
        OrderKind::TakeProfit,
        OrderKind::MarketToLimit,
        OrderKind::AuctionOpen,
        OrderKind::AuctionClose,
        OrderKind::TrailingLimit,
        OrderKind::TrailingTakeProfit,
        OrderKind::AuctionOpenToLimit,
    ];
}

/// Its serde word (`snake_case`), what a refusal that names a kind writes (`crate::RefusalBacktestOrder`'s gates).
impl core::fmt::Display for OrderKind {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            OrderKind::Market => "market",
            OrderKind::MarketClose => "market_close",
            OrderKind::LimitClose => "limit_close",
            OrderKind::Limit => "limit",
            OrderKind::Stop => "stop",
            OrderKind::Trailing => "trailing",
            OrderKind::StopLimit => "stop_limit",
            OrderKind::TakeProfit => "take_profit",
            OrderKind::MarketToLimit => "market_to_limit",
            OrderKind::AuctionOpen => "auction_open",
            OrderKind::AuctionClose => "auction_close",
            OrderKind::TrailingLimit => "trailing_limit",
            OrderKind::TrailingTakeProfit => "trailing_take_profit",
            OrderKind::AuctionOpenToLimit => "auction_open_to_limit",
        })
    }
}

/// A pending order (mutable resting record — engines ratchet `extreme` / cap `size` in place).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderResting {
    pub kind: OrderKind,
    /// +1 buy / -1 sell
    pub side: i32,
    pub size: f64,
    /// limit/stop trigger
    #[serde(default)]
    pub price: Option<f64>,
    /// trailing distance (absolute)
    #[serde(default)]
    pub trail: Option<f64>,
    /// running best price since submission (trailing only)
    #[serde(default)]
    pub extreme: Option<f64>,
    /// Transaction.Weight: cross-symbol fill priority (higher fills first)
    #[serde(default)]
    pub weight: f64,
    /// protective stop to arm when this entry fills (risk sizing; portfolio only)
    #[serde(default)]
    pub stop: Option<f64>,
    /// The order may only REDUCE the position it meets at its fill: the simulator caps it to that
    /// position and drops it (in words) when the position is flat or on its own side (it is set by
    /// `OrderBrokerSimulator::submit_stop_reduce`). `OrderResting::from_request` leaves it `false`; the paper
    /// book sets it from its request and reads it ONLY to tell an order-list entry from an exit
    /// inside one bar (`vike_fills::fill_resolution::resolve_intrabar_fills_path_first`), never to
    /// cap or refuse. Serde: `default` + skipped when `false`, so every pre-existing fixture and
    /// persisted body is byte-identical.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reduce_only: bool,
    /// The LIMIT price of a [`OrderKind::StopLimit`] or of a limit-if-touched
    /// [`OrderKind::TakeProfit`]; `price` stays the trigger. `None` on every other kind, and taken
    /// back to `None` when a triggered order turns into a plain `Limit` at it
    /// ([`OrderResting::rest_as_limit`]). Serde: `default` + skipped when `None`, so every
    /// pre-existing fixture and persisted body is byte-identical
    /// (`working_order_without_limit_is_byte_identical`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    /// WHEN the order comes alive ([`OrderRelease`]); `None` is at once, which every constructor
    /// produces. `OrderResting::from_request` copies [`OrderRequest::release`]. A held order takes
    /// part in no event before its release holds ([`OrderResting::is_held`]): that deferral is each
    /// fill lane's, never `crate::order_fill_price`'s. Serde: `default` + skipped when `None`, so
    /// every pre-existing fixture and persisted body is byte-identical
    /// (`working_order_without_release_is_byte_identical`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<OrderRelease>,
    /// The ACTIVATION level of a trailing kind ([`OrderKind::Trailing`], [`OrderKind::TrailingLimit`]):
    /// nothing trails until the price reaches it (a sell's from below, a buy's from above), and
    /// `extreme` is `None` until then. `None` trails at once. `OrderResting::from_request` copies a
    /// trailing request's [`OrderRequest::trigger_price`]; `None` on every other kind.
    /// `crate::order_fill_price` never reads it: a lane that holds an unactivated order decides the
    /// activation before the law (the simulator's path walk). Serde: `default` + skipped when
    /// `None`, so every pre-existing fixture and persisted body is byte-identical
    /// (`working_order_without_activation_or_offset_is_byte_identical`). The live core's conditional
    /// book journals it, and `limit_offset`, in [`crate::ConditionalKindTerms`] (an arm the legacy
    /// stop/trailing shape cannot state, which an older build skips instead of arming a plain stop).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<f64>,
    /// How far a [`OrderKind::TrailingLimit`]'s limit sits from the stop level it fires at, zero or
    /// more, in price ([`OrderResting::trailing_limit_at`]); `None` on every other kind. Serde: as
    /// [`OrderResting::activation`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_offset: Option<f64>,
    /// An ALL-OR-NONE limit ([`OrderAttributes::all_or_none`]): it fills only on an event that can fill
    /// all of it, a lane's own rule (a volume cap holds it whole). Serde: `default` + skipped when
    /// `false`, so every pre-existing fixture and persisted body is byte-identical
    /// (`working_order_without_the_attribute_fields_is_byte_identical`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_or_none: bool,
    /// A DISCRETIONARY limit's amount ([`OrderAttributes::discretionary_amount`]): it executes up to
    /// `price` + this for a buy, `price` − this for a sell ([`OrderResting::discretion_limit`]), and books
    /// as a taker ([`OrderResting::books_as_maker`]). Serde: as [`OrderResting::activation`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discretionary_amount: Option<f64>,
    /// A PERCENT trail, above 0 and below 100, in place of `trail` ([`OrderResting::trail_distance`], the
    /// one place it becomes a price); `None` on every order whose trail is a price. Serde: as
    /// [`OrderResting::activation`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail_percent: Option<f64>,
    /// A stop's ADJUSTMENT ([`OrderStopAdjust`]): once the price reaches its level, the order becomes its
    /// target in place, once (`crate::order_fill_price`'s law). Boxed: it is rare and 48 bytes, and
    /// every resting order of every book carries the slot (`a_working_order_is_224_bytes`). Serde: as
    /// [`OrderResting::activation`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<Box<OrderStopAdjust>>,
    /// ENGINE-LOCAL identity handle — `0` means "not yet stamped", which is what every
    /// constructor produces and what every path that does not opt into an identity-keyed
    /// side-table leaves it at. Stamped (monotonically, per replay) by the vike-backtest
    /// queue-position model so a CANCELED order's queue state can never be adopted by a
    /// later order that merely happens to rest at the same (side, price); a re-submit builds
    /// a fresh `OrderResting`, hence a fresh identity. `#[serde(skip)]`: never on the wire,
    /// so the persisted/fixture schema is unchanged and a round-trip resets it to `0`.
    #[serde(skip)]
    pub qid: u64,
    /// The STRATEGY's id of this order (decision 0313: the `crate::OrderStrategyId` its placing verb returned), as
    /// the engine that rests it keys it, so a fill of it names the id with one field read: the simulator stamps it
    /// at the place (keyed with the mount in a portfolio run, an emulated child's own key) and keeps it across a
    /// new `qid`. `None` for an order no strategy id names (an engine's inherent verb, a forced close) and on every
    /// book that keeps the id elsewhere (the live core's facts). ENGINE-LOCAL as `qid` is: `#[serde(skip)]`, never on
    /// the wire, so the persisted/fixture schema is unchanged and a round-trip resets it to `None`.
    #[serde(skip)]
    pub strategy_id: Option<crate::OrderStrategyId>,
}

impl OrderResting {
    pub fn new(kind: OrderKind, side: i32, size: f64) -> Self {
        OrderResting {
            kind,
            side,
            size,
            price: None,
            trail: None,
            extreme: None,
            weight: 0.0,
            stop: None,
            reduce_only: false,
            limit: None,
            release: None,
            activation: None,
            limit_offset: None,
            all_or_none: false,
            discretionary_amount: None,
            trail_percent: None,
            adjust: None,
            qid: 0,
            strategy_id: None,
        }
    }

    /// The limit a [`OrderKind::TrailingLimit`] that fired at the stop level `stop` rests at: `stop`
    /// less its [`OrderResting::limit_offset`] for a sell, plus it for a buy (IB `TRAIL LIMIT`'s
    /// `lmtPriceOffset`); a limit-offset [`OrderKind::TrailingTakeProfit`]'s, at its trigger, the same
    /// (IB `TRAIL LIT`). The ONE place the offset is applied, so every fill lane sets the same
    /// [`OrderResting::limit`] at the fire.
    #[must_use]
    pub fn trailing_limit_at(&self, stop: f64) -> f64 {
        let offset = self.limit_offset.expect("trailing_limit requires limit_offset");
        if self.side > 0 { stop + offset } else { stop - offset }
    }

    /// The trailing DISTANCE, in price, at the extreme `extreme`: `trail` itself, or `extreme` ×
    /// [`OrderResting::trail_percent`] / 100. The ONE place a percent becomes a price, so every fill
    /// lane trails a percent order alike; a price trail's distance is its `trail`, bit for bit.
    #[inline]
    #[must_use]
    pub fn trail_distance(&self, extreme: f64) -> f64 {
        match self.trail_percent {
            Some(p) => extreme * p / 100.0,
            None => self.trail.expect("trailing requires trail"),
        }
    }

    /// The worst price a `Limit` at `price` may fill at: `price` itself, or `price` moved by its
    /// [`OrderResting::discretionary_amount`] toward the market (L + d for a buy, L − d for a sell). The
    /// ONE place the discretion is applied, so every fill lane prices it alike.
    #[inline]
    #[must_use]
    pub fn discretion_limit(&self, price: f64) -> f64 {
        match self.discretionary_amount {
            None => price,
            Some(d) if self.side > 0 => price + d,
            Some(d) => price - d,
        }
    }

    /// Whether the order is still HELD at `ts`: it has a [`OrderRelease`] that does not hold yet, its price
    /// condition (if any) read through `price_of` ([`OrderRelease::holds`]). The one test every fill lane
    /// applies before an event may touch the order.
    #[inline]
    #[must_use]
    pub fn is_held(
        &self,
        ts: i64,
        price_of: impl FnOnce(vike_marketdata::Symbol) -> Option<f64>,
    ) -> bool {
        self.release.is_some_and(|r| !r.holds(ts, price_of))
    }

    /// A triggered stop-limit, limit-if-touched or trailing-limit whose limit was not reached becomes,
    /// in place, the plain resting `Limit` at that limit (what a venue releases). The ONE conversion
    /// every fill lane applies, so the order's later fills read the `Limit` law and book as a maker. A
    /// market-to-limit's remainder takes it too, once the lane has set `limit` to the price of the
    /// first fill.
    pub fn rest_as_limit(&mut self) {
        self.kind = OrderKind::Limit;
        self.price = self.limit.take();
    }

    /// Whether this order's fill books as a MAKER: by ORDER KIND, the one rule every working-order
    /// fill site reads, so a marketable limit books as a maker and a `LimitClose` as a taker. The
    /// caveat is `crate::money::commissions`' module doc. A DISCRETIONARY limit is a taker: its executions
    /// inside the discretion take liquidity.
    #[inline]
    #[must_use]
    pub fn books_as_maker(&self) -> bool {
        self.kind == OrderKind::Limit && self.discretionary_amount.is_none()
    }

    /// Whether a limit bounds this order's fill price: a `Limit`, a `StopLimit`, a `TrailingLimit`, a
    /// `TakeProfit` that carries a limit (limit-if-touched), a `TrailingTakeProfit` that carries a limit
    /// offset (IB `TRAIL LIT`), and an auction order that carries one (`price`, its limit:
    /// limit-on-open, limit-on-close). Such a fill never prices worse than its limit, so it pays no
    /// fixed slippage. A `LimitClose` is not one: it fills at the close and books as a taker.
    #[inline]
    #[must_use]
    pub fn is_limit_bounded(&self) -> bool {
        match self.kind {
            OrderKind::Limit | OrderKind::StopLimit | OrderKind::TrailingLimit => true,
            OrderKind::TakeProfit => self.limit.is_some(),
            OrderKind::TrailingTakeProfit => self.limit_offset.is_some(),
            OrderKind::AuctionOpen | OrderKind::AuctionClose => self.price.is_some(),
            _ => false,
        }
    }

    /// The worst price this order may fill at, where [`Self::is_limit_bounded`] says a limit bounds it
    /// (that list, not a second one), read where its kind keeps the limit: a `Limit`'s price moved by its
    /// discretion ([`Self::discretion_limit`]), an auction order's `price`, any other kind's `limit` (a
    /// stop-limit's, a limit-if-touched's, a trailing limit's, which the fill law sets at its fire).
    /// `None` for a fill no limit bounds.
    #[inline]
    #[must_use]
    pub fn fill_limit(&self) -> Option<f64> {
        if !self.is_limit_bounded() {
            return None;
        }
        match self.kind {
            OrderKind::Limit => self.price.map(|p| self.discretion_limit(p)),
            OrderKind::AuctionOpen | OrderKind::AuctionClose => self.price,
            _ => self.limit,
        }
    }
}

/// OrderResting time-in-force. Maps to FIX `TimeInForce(59)`; each venue maps it to its own TIF at the
/// edge. Default `Gtc`. Additive field — existing fixtures without it deserialize as `Gtc`. On a lease that numbers
/// names it is its code ([`TimeInForce::code`], `crate::lease_names`); the derive is the word form (`remote = "Self"`),
/// which the hand impls below call everywhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", remote = "Self")]
pub enum TimeInForce {
    /// good-till-canceled (FIX 1)
    #[default]
    Gtc,
    /// immediate-or-cancel (FIX 3)
    Ioc,
    /// fill-or-kill (FIX 4)
    Fok,
    /// good-till-date — see [`OrderRequest::gtd_expiry`] (FIX 6)
    Gtd,
    /// day (FIX 0)
    Day,
    /// post-only / maker-only (FIX ExecInst 6, "participate don't initiate"): the order RESTS until
    /// canceled, and if it would take liquidity when it arrives at the venue it must NOT execute —
    /// the venue (or the paper book, or the simulator) refuses it with
    /// [`RejectCause::PostOnlyWouldCross`](crate::events::RejectCause::PostOnlyWouldCross). It is a
    /// variant of this type, not a flag beside it, because every venue spells it as the order's
    /// lifetime or kind (Binance `GTX`, Bybit `PostOnly`, Hyperliquid `Alo`, OKX `ordType`) and
    /// because the venues that have it take no expiry with it, so "post-only AND good-till-date" is
    /// unrepresentable instead of refused venue by venue. Meaningful on a LIMIT order only. Appended
    /// LAST: `ALL` and the declaration order of the five older variants are unchanged.
    PostOnly,
    /// at the opening auction (FIX 2, "at the opening"; IB `OPG`): a market or limit order that
    /// takes part ONCE, in the auction that opens the next session, and is over after it, filled or
    /// not. [`time_in_force_expired`] never expires it: the auction is its deadline, and only a book that knows
    /// the session can enforce that (the simulator, through its session calendar; the paper book has
    /// none and refuses it). Appended after `PostOnly`, with `AtClose`: `ALL` and the older variants'
    /// order are unchanged.
    AtOpen,
    /// at the closing auction (FIX 7, "at the close"; IB `MOC`/`LOC`): [`TimeInForce::AtOpen`]'s twin
    /// at the auction that closes the session.
    AtClose,
}

impl TimeInForce {
    /// Every variant, in declaration order. A HAND list, not complete by construction: its
    /// completeness is held by the test `time_in_force_all_is_every_variant_in_declaration_order`
    /// beside this module, whose exhaustive `match` stops compiling when a variant is added.
    pub const ALL: &'static [TimeInForce] = &[
        TimeInForce::Gtc,
        TimeInForce::Ioc,
        TimeInForce::Fok,
        TimeInForce::Gtd,
        TimeInForce::Day,
        TimeInForce::PostOnly,
        TimeInForce::AtOpen,
        TimeInForce::AtClose,
    ];

    /// An AUCTION lifetime ([`TimeInForce::AtOpen`], [`TimeInForce::AtClose`]): the one lifetime that
    /// means something on a MARKET order too (market-on-open), so [`lifetime_refusal`] and the
    /// capability preflight judge it on a market order as well as on a limit order.
    #[inline]
    #[must_use]
    pub const fn is_auction(self) -> bool {
        matches!(self, TimeInForce::AtOpen | TimeInForce::AtClose)
    }

    /// The operator's word for this lifetime: lowercase, hyphenated (`post-only`). The words
    /// [`TimeInForce::parse`] reads and the node's `submit` carries on its wire.
    #[must_use]
    pub const fn as_word(self) -> &'static str {
        match self {
            TimeInForce::Gtc => "gtc",
            TimeInForce::Ioc => "ioc",
            TimeInForce::Fok => "fok",
            TimeInForce::Gtd => "gtd",
            TimeInForce::Day => "day",
            TimeInForce::PostOnly => "post-only",
            TimeInForce::AtOpen => "at-open",
            TimeInForce::AtClose => "at-close",
        }
    }

    /// The INPUT door for a lifetime typed by an operator (the CLI) or sent by a caller (the node's
    /// `submit`): trimmed, ASCII case-insensitive, an underscore accepted for the hyphen (`post_only`
    /// beside `post-only`, `at_open` beside `at-open`). Anything
    /// else is REFUSED, naming the accepted words — never lowered to the default `Gtc`, which would
    /// rest an order the operator meant to expire.
    pub fn parse(input: &str) -> Result<TimeInForce, TimeInForceError> {
        let word = input.trim();
        TimeInForce::ALL
            .iter()
            .copied()
            .find(|t| {
                let w = t.as_word();
                w.eq_ignore_ascii_case(word) || w.replace('-', "_").eq_ignore_ascii_case(word)
            })
            .ok_or_else(|| TimeInForceError { input: input.to_owned() })
    }

    /// The accepted words of [`TimeInForce::parse`], comma-separated, for refusal messages.
    #[must_use]
    pub fn accepted_words() -> String {
        TimeInForce::ALL.iter().map(|t| t.as_word()).collect::<Vec<_>>().join(", ")
    }

    /// Its code on a lease that numbers names, and in the trade lease's compact form: its place in [`Self::ALL`].
    #[must_use]
    pub fn code(self) -> u8 {
        // `ALL` holds every variant (its test), so the search always finds it; eight places fit a byte
        TimeInForce::ALL.iter().position(|t| *t == self).map_or(u8::MAX, |at| at as u8)
    }

    /// The lifetime whose [`Self::code`] is `code`; `None` for any other.
    #[must_use]
    pub fn from_code(code: u8) -> Option<TimeInForce> {
        TimeInForce::ALL.get(usize::from(code)).copied()
    }
}

impl Serialize for TimeInForce {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return s.serialize_u8(self.code());
        }
        TimeInForce::serialize(self, s)
    }
}

impl<'de> Deserialize<'de> for TimeInForce {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::get_code(d, TimeInForce::from_code, "a lifetime's code");
        }
        TimeInForce::deserialize(d)
    }
}

/// Its word ([`TimeInForce::as_word`]): what a refusal that names a lifetime writes (`crate::RefusalOrderTerms`).
impl core::fmt::Display for TimeInForce {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_word())
    }
}

/// [`TimeInForce::parse`] refused its input: not one of the lifetime words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeInForceError {
    /// the refused input, verbatim
    pub input: String,
}

impl core::fmt::Display for TimeInForceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write_unknown_word(f, "time in force", &self.input, &TimeInForce::accepted_words())
    }
}

/// The one sentence a refused order WORD gets ([`TimeInForceError`], [`OrderTypeError`]): the
/// input verbatim, and every word that is accepted.
fn write_unknown_word(
    f: &mut core::fmt::Formatter<'_>,
    what: &str,
    input: &str,
    accepted: &str,
) -> core::fmt::Result {
    write!(f, "unknown {what} {input:?}: expected one of {accepted}")
}

impl std::error::Error for TimeInForceError {}

/// What KIND of order an [`OrderRequest`] is — the platform's own vocabulary, lowercase on the
/// wire (`"market"`, `"limit"`, `"stop"`, `"stop_limit"`, `"take_profit"`, `"market_to_limit"`,
/// `"trailing"`, `"trailing_limit"`, `"pegged"`, `"trailing_take_profit"`). `stop` is a stop-loss trigger, `take_profit` a take-profit
/// trigger, `stop_limit` a stop whose fill is a limit, `trailing` a stop that trails the market by
/// [`OrderRequest::trail`] (or [`OrderRequest::trail_percent`]), `trailing_limit` that trailing stop whose fill is a limit
/// [`OrderRequest::limit_offset`] past its stop, and `trailing_take_profit` the if-touched twin of
/// `trailing`; all six are TRIGGER kinds
/// ([`OrderType::is_trigger`]), the last three the TRAILING kinds ([`OrderType::is_trailing`]).
/// `market_to_limit` is a market order whose unfilled remainder rests as a limit at its first fill's
/// price, and `pegged` an order the venue keeps priced off a [`OrderPeg`]. Venue spellings
/// (`STOP_MARKET`, `LMT`, …) are never this type's business: each adapter maps the enum to its
/// own words in a `match` of its own.
///
/// [`OrderType::Unrecognized`] carries a word this platform does not know, VERBATIM. It exists so
/// that data written before this type existed, and a venue's own text on an order adopted from
/// it, survive a read and a re-write byte for byte; the core's capability preflight
/// (`vike_venues::venue_caps`'s `preflight_order_at`) refuses to SEND one.
///
/// **Two doors in, deliberately different:**
///
/// - **STORED data** — serde (`Deserialize`: the journal, snapshots, wire bytes a server already
///   accepted) and [`OrderType::from_stored`] (a venue's report): an EXACT match of the ten
///   lowercase words, anything else becomes `Unrecognized(original)`. Never refuses, never
///   normalises, so re-serializing yields the bytes that were read (`"LIMIT"` stays `"LIMIT"`).
/// - **OPERATOR / CALLER input** — [`OrderType::parse`]: trims and ignores ASCII case
///   (`" Limit "` is `Limit`), and REFUSES anything else, naming the accepted words. No synonyms:
///   a venue word such as `stop_market` is not ours. It never yields `Unrecognized`.
///
/// `Default` is `Market` — what every engine's "else" branch has always treated an order as.
///
/// On a lease that numbers names a recognised kind is its code ([`OrderType::code`], `crate::lease_names`) and an
/// `Unrecognized` one its word, as ever; the derive is the word form (`remote = "Self"`), which the hand impls below
/// call everywhere else.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
pub enum OrderType {
    /// an unpriced taker
    #[default]
    Market,
    /// a priced order at `price`
    Limit,
    /// a stop-loss trigger at `trigger_price`
    Stop,
    /// a stop trigger at `trigger_price` whose fill is a limit at `price`
    StopLimit,
    /// a take-profit trigger at `trigger_price`
    TakeProfit,
    /// an unpriced taker whose unfilled remainder rests as a limit at its first fill's price. An
    /// older build reads the word as `Unrecognized` and refuses to send it.
    MarketToLimit,
    /// a trailing stop: it trails the best price since it activated by `trail` (in price, never a
    /// percent), from `trigger_price` when it states one (its activation level), at once when not,
    /// and fires as a market order. An older build reads the word as `Unrecognized` and refuses to
    /// send it.
    Trailing,
    /// a [`OrderType::Trailing`] stop whose fill is a limit `limit_offset` past the stop level it
    /// fired at (worse by the offset: below it for a sell, above it for a buy). Read by an older
    /// build as `trailing` is.
    TrailingLimit,
    /// a pegged order: its price follows [`OrderRequest::peg`]'s anchor, moved by the peg's offset,
    /// as the market moves. It states no price and no trigger. Where the venue holds the peg (ibkr's
    /// row, on the anchors it lists) it is sent as itself; everywhere else the emulated route is the
    /// engine's, `vike_execution::emulated` (decision 0275): plain limits, one at a time, re-priced on
    /// every move. Polymarket, aster and an IOC or FOK lifetime keep their refusal by name. An older
    /// build reads the word as `Unrecognized` and refuses to send it.
    Pegged,
    /// the if-touched twin of a [`OrderType::Trailing`] stop (IB `TRAIL MIT`): a sell tracks the
    /// LOWEST price since it rests and fires when the price rises `trail` (or `trail_percent`) above
    /// it, a buy mirrors it. With a `limit_offset` (zero or more) its fill is a limit that far past
    /// the trigger (IB `TRAIL LIT`), as `take_profit` is market- or limit-if-touched by its price. It
    /// states no price and, in this wave, no activation. An older build reads the word as
    /// `Unrecognized` and refuses to send it.
    TrailingTakeProfit,
    /// a word outside the ten, kept verbatim (see the type doc). MUST stay the LAST variant:
    /// serde tries the named variants first and falls back to this one.
    #[serde(untagged)]
    Unrecognized(String),
}

impl Serialize for OrderType {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.code() {
            Some(code) if crate::orders::client_id::names_numbered() => s.serialize_u8(code),
            _ => OrderType::serialize(self, s),
        }
    }
}

impl<'de> Deserialize<'de> for OrderType {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if !crate::orders::client_id::names_numbered() {
            return OrderType::deserialize(d);
        }
        /// A recognised kind's code, or an `Unrecognized` kind's word (the STORED door's verdict).
        struct CodeOrWord;
        impl serde::de::Visitor<'_> for CodeOrWord {
            type Value = OrderType;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an order kind's code, or a word")
            }
            fn visit_u64<E: serde::de::Error>(self, code: u64) -> Result<OrderType, E> {
                u8::try_from(code)
                    .ok()
                    .and_then(OrderType::from_code)
                    .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Unsigned(code), &self))
            }
            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<OrderType, E> {
                Ok(OrderType::from_stored(word))
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<OrderType, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        d.deserialize_any(CodeOrWord)
    }
}

impl OrderType {
    /// The ten recognised kinds, in declaration order. A HAND list: its completeness is held by
    /// the test `order_type_known_is_every_recognised_variant_in_declaration_order` beside this
    /// module, whose exhaustive `match` stops compiling when a variant is added.
    pub const KNOWN: &'static [OrderType] = &[
        OrderType::Market,
        OrderType::Limit,
        OrderType::Stop,
        OrderType::StopLimit,
        OrderType::TakeProfit,
        OrderType::MarketToLimit,
        OrderType::Trailing,
        OrderType::TrailingLimit,
        OrderType::Pegged,
        OrderType::TrailingTakeProfit,
    ];

    /// The wire word: the canonical lowercase word, or an `Unrecognized` kind's text verbatim.
    pub fn as_str(&self) -> &str {
        match self {
            OrderType::Market => "market",
            OrderType::Limit => "limit",
            OrderType::Stop => "stop",
            OrderType::StopLimit => "stop_limit",
            OrderType::TakeProfit => "take_profit",
            OrderType::MarketToLimit => "market_to_limit",
            OrderType::Trailing => "trailing",
            OrderType::TrailingLimit => "trailing_limit",
            OrderType::Pegged => "pegged",
            OrderType::TrailingTakeProfit => "trailing_take_profit",
            OrderType::Unrecognized(text) => text,
        }
    }

    /// One of the ten kinds this platform knows (not [`OrderType::Unrecognized`]).
    pub fn is_recognized(&self) -> bool {
        !matches!(self, OrderType::Unrecognized(_))
    }

    /// A recognised kind's code on a lease that numbers names, and in the trade lease's compact form: its place in
    /// [`Self::KNOWN`]. `None` for [`OrderType::Unrecognized`], which keeps its word.
    #[must_use]
    pub fn code(&self) -> Option<u8> {
        OrderType::KNOWN.iter().position(|k| k == self).and_then(|at| u8::try_from(at).ok())
    }

    /// The recognised kind whose [`Self::code`] is `code`; `None` for any other.
    #[must_use]
    pub fn from_code(code: u8) -> Option<OrderType> {
        OrderType::KNOWN.get(usize::from(code)).cloned()
    }

    /// A TRIGGER kind: `stop`, `stop_limit`, `take_profit`, `trailing`, `trailing_limit`,
    /// `trailing_take_profit` — the test the capability preflight (`vike_venues::venue_caps`)
    /// classifies an order kind by.
    pub fn is_trigger(&self) -> bool {
        matches!(
            self,
            OrderType::Stop
                | OrderType::StopLimit
                | OrderType::TakeProfit
                | OrderType::Trailing
                | OrderType::TrailingLimit
                | OrderType::TrailingTakeProfit
        )
    }

    /// A TRAILING kind: `trailing`, `trailing_limit`, `trailing_take_profit`. The kinds whose `trail`
    /// (or `trail_percent`) is live (every other request's `trail` is backtest-only) and whose
    /// `trigger_price` is an OPTIONAL activation level rather than the trigger itself
    /// ([`order_terms_refusal`]; the trailing take-profit takes none in this wave).
    pub fn is_trailing(&self) -> bool {
        matches!(
            self,
            OrderType::Trailing | OrderType::TrailingLimit | OrderType::TrailingTakeProfit
        )
    }

    /// The STORED door (see the type doc): an exact match of a canonical word, else
    /// `Unrecognized(text)` verbatim. The same verdict as `Deserialize`, for text that arrives as
    /// a `&str` (a venue report's order type) rather than through serde.
    pub fn from_stored(text: &str) -> OrderType {
        OrderType::KNOWN
            .iter()
            .find(|k| k.as_str() == text)
            .cloned()
            .unwrap_or_else(|| OrderType::Unrecognized(text.to_owned()))
    }

    /// The INPUT door (see the type doc): an operator's or a caller's word, trimmed and ASCII
    /// case-insensitive. Anything that is not one of the ten words is refused; the error's
    /// `Display` names the accepted words.
    pub fn parse(input: &str) -> Result<OrderType, OrderTypeError> {
        let word = input.trim();
        OrderType::KNOWN
            .iter()
            .find(|k| k.as_str().eq_ignore_ascii_case(word))
            .cloned()
            .ok_or_else(|| OrderTypeError { input: input.to_owned() })
    }

    /// The accepted words of [`OrderType::parse`], comma-separated, for refusal messages.
    pub fn accepted_words() -> String {
        OrderType::KNOWN.iter().map(OrderType::as_str).collect::<Vec<_>>().join(", ")
    }
}

impl core::fmt::Display for OrderType {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// [`OrderType::parse`] refused its input: not one of the ten order-type words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderTypeError {
    /// the refused input, verbatim
    pub input: String,
}

impl core::fmt::Display for OrderTypeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write_unknown_word(f, "order type", &self.input, &OrderType::accepted_words())
    }
}

impl std::error::Error for OrderTypeError {}

/// The price SERIES a trigger order's `trigger_price` is evaluated against (a full
/// trigger-type taxonomy, reduced to the three sources the reachable venues actually expose).
///
/// Unmodeled, this was a live-vs-backtest divergence: last=99, mark=101, SL=100 fires on a
/// mark-triggering venue (hyperliquid) but on no last-triggering one, and no emulator/backtest
/// could reproduce the timing. `Option<TriggerBy>` on [`OrderRequest`] models it; `None` means
/// "the venue's default source" — what each adapter produced before the field existed:
///
/// - binance perp: no `workingType` sent → venue default `CONTRACT_PRICE` (last)
/// - bybit:        hardcoded `triggerBy: "LastPrice"` (last)
/// - okx:          no `slTriggerPxType` sent → venue default `last`
/// - hyperliquid:  no field exists — triggers evaluate against MARK by venue law
/// - core emulator (`OrderEmulationBook`) / backtest: trade/bar prices (last)
///
/// `Some(source)` asks the venue adapter to honor that source; an adapter that cannot express it
/// on its wire must synthesize a terminal `OrderRejected` (deny loudly — never silently
/// substitute a different trigger series; the roster-gate philosophy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum TriggerBy {
    /// last traded price (the default series at every venue except hyperliquid)
    Last,
    /// venue mark price (perp fair price; hyperliquid's ONLY trigger series)
    Mark,
    /// venue underlying index price
    Index,
}

// A trade lease carries it as its place (`crate::lease_codes`), every other wire as its word.
crate::lease_coded_enum!(TriggerBy);

/// The words a held order ENDS in when it ends before its [`OrderRelease`] sends it (a cancel, or a mount
/// leverage cap refusing it at its release), as its mount hears the `Canceled`: the live core's
/// (`vike_core`'s `cancel_held_release`) and the simulator's (`OrderBrokerSimulator::release_held`).
pub const RELEASE_CANCELED_REASON: &str = "canceled before its release";

/// WHEN a held order may be released: sent to its venue by the live core, made live in a book by
/// the simulator. Every condition it states must hold, an AND: the time `at` (FIX EffectiveTime
/// (168), IB `goodAfterTime`) and, for a CONDITIONAL order (the owner's ruling: a time release plus
/// a price condition, IB's price condition), a [`OrderReleasePrice`].
///
/// The core's held table and the fill lanes' deferral go through this one type and this one
/// predicate ([`OrderRelease::holds`]), so a condition added here reaches every holder.
/// `deny_unknown_fields` is what makes that growth safe: a build that does not know a condition
/// REFUSES the whole record (a journal rollback door, like a new variant) instead of dropping the
/// condition and releasing on time alone.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderRelease {
    /// not before this instant, epoch ms: the order takes part in events stamped at or after it
    pub at: i64,
    /// and not before this price condition is met; `None` (every release written before the field,
    /// skipped on the wire) is time alone, byte for byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<OrderReleasePrice>,
}

/// A price condition of a [`OrderRelease`]: `symbol`'s price at or beyond `level` on the `side` it names.
/// A level, not an edge: it is met while the price stands there, so a price already past the level at
/// `at` releases the order then (IB's price condition reads the same way).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderReleasePrice {
    /// the instrument whose price is read, on the venue of the order it holds back (or on `venue`)
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: vike_marketdata::Symbol,
    /// the price level
    pub level: f64,
    /// which side of `level` meets the condition
    pub side: OrderReleasePriceSide,
    /// The venue whose price is read, a venue with a bridge ([`price_source`]), when it is NOT the
    /// order's own: a PRICE SOURCE only, never traded. `None` is the order's own venue, the
    /// condition every build before the field wrote, byte for byte; a door writes a condition naming
    /// the order's own venue as `None`. Typed, it serializes as its word, the bytes the interned text it
    /// replaced wrote (every door wrote a roster id); a word no venue of this build holds refuses the
    /// record. ⚠ `deny_unknown_fields` above: a build that does not know the key cannot parse a record
    /// carrying it, so a journal holding one is stamped a format step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<crate::Venue>,
}

/// The [`OrderReleasePrice::venue`] `venue` names, or why it cannot be one, in words: it must be a roster
/// id exactly (`crate::VENUES`, lower case, no alias) of a venue with a bridge, since the core finds that
/// venue's engines by it. The one parse of that word, at the door. Whether this node runs a price feed
/// for it is the node's question, at accept.
pub fn price_source(venue: &str) -> Result<crate::Venue, String> {
    crate::Venue::from_word(venue).filter(|v| v.has_bridge()).ok_or_else(|| {
        format!(
            "the price venue `{venue}` is not a venue this platform knows (one of {})",
            crate::VENUES.join(", ")
        )
    })
}

/// Which side of a [`OrderReleasePrice::level`] meets it, the level itself included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
pub enum OrderReleasePriceSide {
    /// the price is at or above the level
    Above,
    /// the price is at or below the level
    Below,
}

// A trade lease carries it as its place (`crate::lease_codes`), every other wire as its word.
crate::lease_coded_enum!(OrderReleasePriceSide);

/// A side written as its serde word, `above` or `below`: the word after "at or" in a held order's note
/// (`vike_core::NoteCoreHeldRelease::HeldOnPrice`).
impl std::fmt::Display for OrderReleasePriceSide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Above => "above",
            Self::Below => "below",
        })
    }
}

impl OrderReleasePrice {
    /// Whether `price` meets the condition. A price that is no finite number meets nothing.
    #[inline]
    #[must_use]
    pub fn met_by(self, price: f64) -> bool {
        price.is_finite()
            && match self.side {
                OrderReleasePriceSide::Above => price >= self.level,
                OrderReleasePriceSide::Below => price <= self.level,
            }
    }
}

impl OrderRelease {
    /// Whether every condition holds at `now_ms`: a clock or an event stamped at or after `at`, AND,
    /// when a [`OrderReleasePrice`] is stated, its symbol's price as `price_of` answers it meets it. A
    /// price `price_of` cannot answer (`None`) holds nothing back from a time-only release and
    /// releases no conditional one. `price_of` is asked only when the time holds, by the condition's symbol HANDLE,
    /// so a reader compares handles, never text.
    #[inline]
    #[must_use]
    pub fn holds(
        self,
        now_ms: i64,
        price_of: impl FnOnce(vike_marketdata::Symbol) -> Option<f64>,
    ) -> bool {
        now_ms >= self.at
            && self.price.is_none_or(|c| price_of(c.symbol).is_some_and(|p| c.met_by(p)))
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// The ONE time-in-force expiry law (dedup A4).
//
// Extracted so the two sites that decide "is this resting order expired?" — the
// backtest paper exchange (`crates/vike-paper/src/client/expiry.rs`'s `OrderExpiry` — `vike_backtest::paper`
// until the paper exchange left that crate — native venue-style
// terminalization as `OrderExpired`) and the live core's managed GTD/DAY sweep
// (`vike_core`'s `sweep_gtd_expiry`, which cancels the venue-resting order) — read
// the SAME decision from one place, closing the divergence where the live sweep
// enforced Gtd only and skipped Day. The TERMINAL vocabulary stays per-site (paper
// owns its book so it mints `OrderExpired`; the live sweep must round-trip a venue
// cancel, so its terminal is the venue's authoritative `OrderCanceled`) — this law
// is only the boolean "expired?" predicate, never the terminalization.
// ─────────────────────────────────────────────────────────────────────────────

/// Is a resting order with time-in-force `tif` expired as of `now_ms`? The single expiry decision
/// both the backtest paper book and the live managed sweep route through.
///
/// - `Gtc` / `Ioc` / `Fok` / `PostOnly`: never expired by this predicate. (`Ioc`/`Fok` are
///   immediate-execution semantics, not a resting deadline; they are enforced — if at all — on the
///   arrival bar, not here. `PostOnly` rests like `Gtc`: it is judged once, at arrival.)
/// - `Gtd`: expired once `now_ms >= deadline`, an INCLUSIVE boundary (at the deadline the order is
///   expired). A `Gtd` with no `gtd_expiry` has no deadline and never expires.
/// - `Day`: expired once `now_ms` lands on a strictly later UTC day than `day_anchor_ms` (the
///   order's session anchor). Same-day (including the anchor itself) is never expired.
/// - `AtOpen` / `AtClose`: never expired by this predicate. Their deadline is the auction itself,
///   which only a book that knows the session enforces (it ends the order after its one auction).
///
/// `day_anchor_ms` is meaningful only for `Day`; callers pass any value (e.g. `now_ms`) for the
/// other variants. The caller owns choosing the anchor: the order's birth (the paper book's
/// `day_anchor_of`, the live core's creation stamp `created_ms`).
pub fn time_in_force_expired(
    tif: TimeInForce,
    gtd_expiry: Option<i64>,
    day_anchor_ms: i64,
    now_ms: i64,
) -> bool {
    time_in_force_deadline(tif, gtd_expiry, day_anchor_ms)
        .is_some_and(|deadline| now_ms >= deadline)
}

/// **The instant a resting order expires**, [`time_in_force_expired`]'s rule as one number: the order is expired from
/// it on (inclusive), and `None` means this law never expires it. A book computes it ONCE, at the order's birth, and
/// keeps it, so a bar asks one compare against its nearest deadline, never this law per order.
///
/// - `Gtd`: its `gtd_expiry` (`None`: no date, no deadline).
/// - `Day`: the first millisecond of the UTC day after `day_anchor_ms`'s (`None` past the last representable day,
///   where no later day exists).
/// - every other lifetime: `None`.
pub fn time_in_force_deadline(
    tif: TimeInForce,
    gtd_expiry: Option<i64>,
    day_anchor_ms: i64,
) -> Option<i64> {
    match tif {
        TimeInForce::Gtd => gtd_expiry,
        TimeInForce::Day => (utc_day(day_anchor_ms) + 1).checked_mul(MS_PER_DAY),
        TimeInForce::Gtc
        | TimeInForce::Ioc
        | TimeInForce::Fok
        | TimeInForce::PostOnly
        | TimeInForce::AtOpen
        | TimeInForce::AtClose => None,
    }
}

/// Why the lifetime an operator (or a caller of the node's `submit`) asked for cannot be sent (a
/// [`RefusalOrderTerms`], its `Display` the words), or `None`. The ONE rule the CLI (before it asks the node) and the node's door (before it
/// lowers the order) both apply, so a refusal reads the same wherever it is raised:
///
/// - a lifetime other than the default `gtc` belongs to a LIMIT order: a market order has no resting
///   price to expire or protect, and a stop's lifetime is its trigger's business (no adapter reads a
///   request TIF there), so the word would be dropped silently. The auction lifetimes
///   ([`TimeInForce::is_auction`]) are the exception: they belong to a market OR a limit order
///   (market-on-open, limit-on-close), and `at-open` to a `market_to_limit` too (the opening
///   auction's market-to-limit, IB `AUC`: its remainder rests as a limit at the auction's price; not
///   `at-close`, after which nothing of the session is left for a remainder), and to nothing else;
/// - `gtd` needs an expiry in the future (`gtd_expiry`, epoch ms) and nothing but `gtd` takes one;
/// - a [`OrderRelease`] must be in the future (a past one is a clock in the wrong unit far more often
///   than an intent), and a `gtd` order must not expire at or before its release.
///
/// Whether the VENUE can do the lifetime is a different question, answered by its capability row
/// (`vike_venues::preflight_order`'s `TIF_UNSUPPORTED`), not here.
#[must_use]
pub fn lifetime_refusal(
    order_type: &OrderType,
    tif: TimeInForce,
    gtd_expiry: Option<i64>,
    release: Option<OrderRelease>,
    now_ms: i64,
) -> Option<RefusalOrderTerms> {
    use RefusalOrderTerms as R;
    let auction_kind = matches!(order_type, OrderType::Market | OrderType::Limit)
        || (tif == TimeInForce::AtOpen && *order_type == OrderType::MarketToLimit);
    if tif.is_auction() && !auction_kind {
        let order_type = order_type.clone();
        return Some(if tif == TimeInForce::AtOpen {
            R::AtOpenOffKind { order_type }
        } else {
            R::AuctionOffKind { tif, order_type }
        });
    }
    if tif != TimeInForce::Gtc && !tif.is_auction() && *order_type != OrderType::Limit {
        return Some(R::LifetimeOffLimit { tif, order_type: order_type.clone() });
    }
    let expiry = match (tif, gtd_expiry) {
        (TimeInForce::Gtd, None) => Some(R::GtdWithoutExpiry),
        (TimeInForce::Gtd, Some(deadline)) if deadline <= now_ms => {
            Some(R::GtdExpiryPast { deadline, now_ms })
        }
        (TimeInForce::Gtd, Some(_)) | (_, None) => None,
        (other, Some(_)) => Some(R::ExpiryOffGtd { tif: other }),
    };
    if expiry.is_some() {
        return expiry;
    }
    let at = release?.at;
    if at <= now_ms {
        return Some(R::ReleasePast { at, now_ms });
    }
    match (tif, gtd_expiry) {
        (TimeInForce::Gtd, Some(deadline)) if deadline <= at => {
            Some(R::GtdBeforeRelease { deadline, at })
        }
        _ => None,
    }
}

/// Which of an order's numbers is no finite number (NaN or ±inf), or `None`: its price, its trigger price, its
/// quantity, in that order (`None` for a number the caller does not judge). THE one law of them: the pre-trade gate
/// applies it at its entry to every order and every modify, with or without a cap armed (`vike_risk::RiskGate`, the
/// owner's «fix» of 2026-12-21), and [`order_terms_refusal`]'s first two arms answer a price and a trigger price as it
/// does, so a door and the gate refuse one order in the same words. A non-finite number would slip every comparison a
/// cap makes (`NaN > cap` is false).
///
/// Each number's test is [`not_finite`], inline; the refusal is built out of line.
#[inline]
#[must_use]
pub fn non_finite_refusal(
    price: Option<f64>,
    trigger_price: Option<f64>,
    qty: Option<f64>,
) -> Option<RefusalOrderTerms> {
    if !(not_finite(price) || not_finite(trigger_price) || not_finite(qty)) {
        return None;
    }
    non_finite_named(price, trigger_price, qty)
}

/// Whether a number is stated and is no finite number (NaN or ±inf): THE test of one number that
/// [`non_finite_refusal`], [`order_terms_refusal`] and the pre-trade gate's entry (`vike_risk::RiskGate`'s `judge`) ask
/// of each number of every order, and a combo's law ([`OrderCombo::validate`]) and the client's guardrail
/// (`vike_client::verbs`'s `unsizeable_submit_refusal`) ask too, each in its own refusal. One value a call, presence
/// first: a test of three values in one function made LLVM test every value before its presence, 17 instructions an
/// order more on the gate (gdb on the CI box, 2026-12-22).
/// `#[inline]`, the cross-crate floor: `inline(always)` counted the same, `judged` 199 and `order_terms_refusal` 82
/// instructions a call.
#[inline]
#[must_use]
pub fn not_finite(x: Option<f64>) -> bool {
    x.is_some_and(|x| !x.is_finite())
}

/// [`non_finite_refusal`]'s refusal, once one of its numbers is no finite number.
#[cold]
#[inline(never)]
fn non_finite_named(
    price: Option<f64>,
    trigger_price: Option<f64>,
    qty: Option<f64>,
) -> Option<RefusalOrderTerms> {
    let broken = |x: Option<f64>| x.filter(|&v| not_finite(Some(v)));
    broken(price)
        .map(|price| RefusalOrderTerms::PriceNotFinite { price })
        .or_else(|| {
            broken(trigger_price)
                .map(|trigger_price| RefusalOrderTerms::TriggerPriceNotFinite { trigger_price })
        })
        .or_else(|| broken(qty).map(|qty| RefusalOrderTerms::QuantityNotFinite { qty }))
}

/// Why an order's PRICES cannot be sent (a [`RefusalOrderTerms`]), or `None`. The ONE rule the node's door, the
/// CLI, the MCP tool and the strategy drain apply beside [`lifetime_refusal`], so a trigger kind
/// never leaves without the trigger it fires at (an adapter would send it as the plain order its
/// `price` makes). It refuses ONLY:
///
/// - a price or trigger price that is not a finite number ([`non_finite_refusal`]);
/// - a trigger kind ([`OrderType::is_trigger`]) with no trigger price above zero;
/// - a `stop_limit` with no limit price above zero;
/// - a trigger kind that STATES a limit price (`price`) of zero or below (a `take_profit` that
///   states none is a market-if-touched order and stays admitted);
/// - a `market_to_limit` that states a limit price at all: its limit is the price of its first
///   fill, so a stated one would be dropped or read as something else;
/// - a TRAILING kind ([`OrderType::is_trailing`]) that states a price (its stop trails the market and
///   a `trailing_limit`'s limit is its offset from that stop, so a price would be dropped), that has
///   not exactly one distance (a `trail` above zero, a finite distance in price, or a
///   `trail_percent` above 0 and below 100), or whose activation (`trigger_price`, optional) is not
///   above zero; a `trailing_limit` with no `limit_offset` of zero or more;
/// - a `trailing_take_profit` that states an activation (`trigger_price`: it would run the other way
///   from a trailing stop's, and no venue page says how), or a negative `limit_offset` (its offset is
///   optional: none is IB's `TRAIL MIT`, one `TRAIL LIT`);
/// - a `limit_offset` on any kind but `trailing_limit` and `trailing_take_profit`, a `trail_percent` on
///   any kind that does not trail;
/// - a `pegged` order with no `peg`, or one that states a price or a trigger price (the venue prices
///   it off the peg's anchor), or whose peg offset is not a finite number; a `peg` on any other kind.
///
/// `trail` is read for the three trailing kinds ONLY: on every other request it keeps its backtest-only
/// meaning and is never judged here. A caller whose carrier has no trail yet passes `None`, and a
/// trailing kind is refused there in this rule's words; so is a `pegged` order where the carrier has no
/// peg. A caller whose carrier has no percent passes `None` for `trail_percent`.
///
/// The lifetime terms of the other wave-2 orders (an auction lifetime, a [`OrderRelease`]) are
/// [`lifetime_refusal`]'s.
///
/// Nothing else: a market or limit order that also carries a trigger price is left alone (the
/// pre-trade gate sizes one), a plain `limit` at zero or below is left alone too (a combo net can be
/// negative, `vike_client::verbs::unsizeable_submit_refusal`'s doc), and whether the VENUE takes the
/// kind is its capability row's question (`vike_venues::preflight_order`), not this one's.
#[must_use]
pub fn order_terms_refusal(
    order_type: &OrderType,
    price: Option<f64>,
    trigger_price: Option<f64>,
    trail: Option<f64>,
    limit_offset: Option<f64>,
    peg: Option<&OrderPeg>,
    trail_percent: Option<f64>,
) -> Option<RefusalOrderTerms> {
    use RefusalOrderTerms as R;
    if not_finite(price) || not_finite(trigger_price) {
        return non_finite_named(price, trigger_price, None);
    }
    if not_finite(limit_offset) {
        return limit_offset.map(|limit_offset| R::LimitOffsetNotFinite { limit_offset });
    }
    let offset = peg.map(|p| p.offset);
    if not_finite(offset) {
        return offset.map(|offset| R::PegOffsetNotFinite { offset });
    }
    if not_finite(trail_percent) {
        return trail_percent.map(|trail_percent| R::TrailPercentNotFinite { trail_percent });
    }
    if let Some(why) = peg_terms_refusal(order_type, price, trigger_price, peg) {
        return Some(why);
    }
    if *order_type == OrderType::MarketToLimit
        && let Some(price) = price
    {
        return Some(R::MarketToLimitPrice { order_type: order_type.clone(), price });
    }
    if let Some(limit_offset) = limit_offset
        && !matches!(order_type, OrderType::TrailingLimit | OrderType::TrailingTakeProfit)
    {
        return Some(R::LimitOffsetOffTrailing { order_type: order_type.clone(), limit_offset });
    }
    if order_type.is_trailing() {
        return trailing_terms_refusal(
            order_type,
            price,
            trigger_price,
            trail,
            limit_offset,
            trail_percent,
        );
    }
    if let Some(trail_percent) = trail_percent {
        return Some(R::TrailPercentOffTrailing { order_type: order_type.clone(), trail_percent });
    }
    // the trigger kinds' three rules, in this order, under one test of the kind (a `stop_limit` is one): every order
    // is asked it, and a kind's test is not free (`OrderType` has a word variant)
    if order_type.is_trigger() {
        if !trigger_price.is_some_and(|t| t > 0.0) {
            return Some(R::TriggerPriceNeeded { order_type: order_type.clone() });
        }
        if *order_type == OrderType::StopLimit && !price.is_some_and(|p| p > 0.0) {
            return Some(R::LimitPriceNeeded { order_type: order_type.clone() });
        }
        if let Some(price) = price
            && price <= 0.0
        {
            return Some(R::LimitPriceNotPositive { price, order_type: order_type.clone() });
        }
    }
    None
}

impl OrderRequest {
    /// [`order_terms_refusal`] over this request's own terms (kind, price, trigger, trail, limit
    /// offset, peg and trail percent): the whole-request call a bridge's last-line floor makes.
    #[must_use]
    pub fn terms_refusal(&self) -> Option<RefusalOrderTerms> {
        order_terms_refusal(
            &self.order_type,
            self.price,
            self.trigger_price,
            self.trail,
            self.limit_offset,
            self.peg.as_ref(),
            self.trail_percent,
        )
    }

    /// **The price this order states**: its `price`, else its `trigger_price` (a stop states a trigger and no
    /// price), kept only when it is a finite number above zero. A MARKET order states none, whatever number it
    /// names: it fills at the market (a paper book rests it as a market, [`OrderResting::from_request`]), so
    /// its number must not cost or risk it. The kind is asked only of an order that names a good number.
    /// Not the gate's judged price, which keeps a market order's trigger and widens a discretionary limit
    /// (`vike_risk::RiskGate::check_inner`). How often: once per order an exposure, cash or open-risk sum
    /// values at its own price.
    #[inline]
    #[must_use]
    pub fn stated_price(&self) -> Option<f64> {
        self.price
            .or(self.trigger_price)
            .filter(|p| p.is_finite() && *p > 0.0 && !matches!(self.order_type, OrderType::Market))
    }

    /// Whether this is a PLAIN order: a market with no price or a limit at a finite price, `Gtc`, carrying no
    /// other term (no trigger, trail, offset, peg, expiry, release, attribute, adjustment, visible size, link, list,
    /// combo leg, or backtest-only field), reduce-only or not. The ONE predicate every plain door asserts in a debug
    /// build ([`OrderResting::from_request_plain`]) and [`OrderRequestPlain::write`] writes; its size is not judged
    /// (a plain order's quantity is refused where any order's is), nor its reduce-only flag, which every plain door
    /// judges as the full one does (`vike_execution::Engine::submit_order_owned_plain`'s `REDUCE_ONLY`). Every field
    /// is NAMED (no `..`): a field `OrderRequest` gains does not compile here until someone decides whether it breaks
    /// plain. How often: in a debug build once per plain door an order passes; a release build's plain path never
    /// asks it.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        let OrderRequest {
            order_type,
            price,
            trigger_price,
            time_in_force,
            gtd_expiry,
            parent_order_id,
            linked_order_ids,
            order_list_id,
            contingency_type,
            weight,
            stop,
            trail,
            extreme,
            on_close,
            combo_legs,
            display_quantity,
            release,
            limit_offset,
            peg,
            attributes,
            trail_percent,
            adjust,
            // who the order is, where it goes and how much: an order of any kind has them
            order_client_id: _,
            venue: _,
            symbol: _,
            side: _,
            qty: _,
            timestamp: _,
            // whether it may only reduce: the caller's word, which every plain door judges as the full one does
            reduce_only: _,
            // the margin mode asked of the venue: its adapter's, no rule of the gate or of a book reads it
            margin_mode: _,
            // the price series a TRIGGER is judged by: a plain order has no trigger to judge
            trigger_by: _,
            // the account that routes the order: read before any door, by none of their rules
            account: _,
            // the delay label the live core stamps: a record, never a gate
            data_delay: _,
        } = self;
        (match order_type {
            OrderType::Market => price.is_none(),
            OrderType::Limit => price.is_some_and(f64::is_finite),
            _ => false,
        }) && *time_in_force == TimeInForce::Gtc
            && trigger_price.is_none()
            && gtd_expiry.is_none()
            && parent_order_id.is_none()
            && linked_order_ids.is_empty()
            && order_list_id.is_none()
            && contingency_type.is_none()
            && *weight == 0.0
            && stop.is_none()
            && trail.is_none()
            && extreme.is_none()
            && !on_close
            && combo_legs.is_empty()
            && display_quantity.is_none()
            && release.is_none()
            && limit_offset.is_none()
            && peg.is_none()
            && attributes.is_none()
            && trail_percent.is_none()
            && adjust.is_none()
    }

    /// [`Self::is_plain`], or a plain limit whose price is no finite number any more: what a plain order may be
    /// BEHIND the gate, whose grid can snap a finite price off the finite numbers (`vike_model::sent_on_grid`: on a
    /// 0.01 tick a limit past about 1.8e302 goes out at an infinity, and a sell at `f64::MAX` at a NaN, by the full
    /// gate and the plain one alike). The doors behind the gate assert this one (a paper book's plain door,
    /// [`OrderResting::from_request_plain`]): neither skips a rule that reads whether the price is finite, so each
    /// rests such an order as the full door rests it. How often: debug builds only, once per plain order at each such
    /// door; the request is copied only when [`Self::is_plain`] refused it.
    #[must_use]
    pub fn is_plain_sent(&self) -> bool {
        self.is_plain()
            || (self.price.is_some_and(|p| !p.is_finite())
                && OrderRequest { price: Some(0.0), ..self.clone() }.is_plain())
    }
}

/// An order request WRITTEN plain ([`OrderRequest::is_plain`]) and not changed since but by the engine it was handed
/// to, which writes its gate's grid price and size into it (`vike_execution::Engine::submit_order_owned_plain`; the
/// request is [`OrderRequest::is_plain_sent`] from there on), held as `R`: the box its
/// caller owns, or a borrow of the request. It is the one thing a plain door accepts
/// (`vike_execution::Engine::submit_order_owned_plain`, `vike_risk::RiskGate::check_terms_plain`,
/// `vike_execution::ExecutionClient::submit_born_plain`, [`OrderResting::from_request_plain`]), so an order of
/// another kind cannot reach one by mistake: each of them skips the rules a plain order cannot meet, and would
/// rest a stop as a market order. A reduce-only plain order is judged as such by every plain door, told so by its
/// caller's `REDUCE_ONLY` (a debug build asserts it is the request's flag). The field is private and nothing lends it
/// `&mut`, so [`Self::write`] is its only maker but [`Self::promise`], which says so in its caller's code. A newtype
/// of its holder: it costs nothing at run time.
#[derive(Debug, Clone, Copy)]
pub struct OrderRequestPlain<R>(R);

impl<R: std::ops::DerefMut<Target = OrderRequest>> OrderRequestPlain<R> {
    /// Write `request`'s KIND plain and hand it back held plain: a market for `price` `None`, a limit at `price`
    /// otherwise, `Gtc`, every other term at the value a plain order carries (so a box that last carried another
    /// order keeps none of its terms).
    ///
    /// ⚠ **It OVERWRITES the 22 kind fields and CHECKS NOTHING of what the request held.** A request that was a stop,
    /// a trailing exit or a `Gtd` order comes back `Ok` as a plain market or limit, and no assert of any door can
    /// see what it was: each reads the request this wrote. So the caller's fork is the ONLY guard that the order was
    /// meant plain. It is asked of the caller's own row, before this (the core's: `BufferedSubmit::plain`, and a
    /// MARKET where the row is reduce-only), never of this answer.
    ///
    /// ⚠ **Eleven fields are the caller's, and this leaves each as it finds it**: `order_client_id`, `venue`,
    /// `symbol`, `account`, `side`, `qty`, `timestamp`, `reduce_only`, `margin_mode`, `trigger_by` and `data_delay`.
    /// A RECYCLED box (a registry hands back a freed order's request) still holds the PREVIOUS order's values in all
    /// eleven, and no assert covers `margin_mode`, `trigger_by`, `account` or `data_delay` ([`OrderRequest::is_plain`]
    /// ignores them): a caller that skips one sends the old order's margin mode, trigger source, account or delay
    /// label with the new order. A plain door asserts the reduce-only flag against its caller's `REDUCE_ONLY` in a
    /// debug build.
    ///
    /// ⚠ **It is the LAST write.** The answer lends no `&mut`, so whatever the caller still owes the request (a minted
    /// id, the delay label) is written BEFORE this.
    ///
    /// `Err` hands the request back, written the same, when the limit's price is no
    /// finite number: it is not plain, and the full door refuses it as it refuses any such price. That test is the
    /// one thing this costs at run time, and the plain gate asks it nowhere else. Every field is NAMED (no `..`), as
    /// in [`OrderRequest::is_plain`], which a debug build asserts of the answer. How often: once per plain order.
    #[inline]
    pub fn write(mut request: R, price: Option<f64>) -> Result<Self, R> {
        let OrderRequest {
            order_type,
            price: limit,
            trigger_price,
            time_in_force,
            gtd_expiry,
            parent_order_id,
            linked_order_ids,
            order_list_id,
            contingency_type,
            weight,
            stop,
            trail,
            extreme,
            on_close,
            combo_legs,
            display_quantity,
            release,
            limit_offset,
            peg,
            attributes,
            trail_percent,
            adjust,
            // the caller's, as `is_plain` leaves them
            order_client_id: _,
            venue: _,
            symbol: _,
            side: _,
            qty: _,
            timestamp: _,
            reduce_only: _,
            margin_mode: _,
            trigger_by: _,
            account: _,
            data_delay: _,
        } = &mut *request;
        *order_type = if price.is_some() { OrderType::Limit } else { OrderType::Market };
        (*limit, *trigger_price) = (price, None);
        (*time_in_force, *gtd_expiry) = (TimeInForce::Gtc, None);
        (*parent_order_id, *order_list_id, *contingency_type) = (None, None, None);
        linked_order_ids.clear();
        combo_legs.clear();
        (*weight, *stop, *trail, *extreme, *on_close) = (0.0, None, None, None, false);
        (*display_quantity, *release, *limit_offset, *peg) = (None, None, None, None);
        (*attributes, *trail_percent, *adjust) = (None, None, None);
        if price.is_some_and(|p| !p.is_finite()) {
            return Err(request);
        }
        debug_assert!(request.is_plain(), "the plain writer wrote a request that is not plain");
        Ok(OrderRequestPlain(request))
    }
}

impl<'a> OrderRequestPlain<&'a OrderRequest> {
    /// `request` held plain on its caller's WORD, past [`Self::write`]: the one way to a plain door that no
    /// compiler checks, so every call of it is a line to read. For a body that took the request through a plain
    /// door and holds it untyped (it shares its source with the full path), and for a test of a door's own
    /// guard. A debug build checks the word at every door it reaches ([`OrderRequest::is_plain`]; behind the gate,
    /// [`OrderRequest::is_plain_sent`]).
    #[inline]
    #[must_use]
    pub fn promise(request: &'a OrderRequest) -> Self {
        OrderRequestPlain(request)
    }
}

impl<R: std::ops::Deref<Target = OrderRequest>> OrderRequestPlain<R> {
    /// This request lent, still held plain: what a door that only reads it takes.
    #[inline]
    #[must_use]
    pub fn lent(&self) -> OrderRequestPlain<&OrderRequest> {
        let request: &OrderRequest = &self.0;
        OrderRequestPlain(request)
    }
}

impl<R> OrderRequestPlain<R> {
    /// The holder itself, no longer held plain: whoever has it may change the request again.
    #[inline]
    #[must_use]
    pub fn into_inner(self) -> R {
        self.0
    }
}

impl<R: std::ops::Deref<Target = OrderRequest>> std::ops::Deref for OrderRequestPlain<R> {
    type Target = OrderRequest;

    #[inline]
    fn deref(&self) -> &OrderRequest {
        &self.0
    }
}

/// [`order_terms_refusal`]'s rules for a pegged order and for a peg (the numbers already finite).
fn peg_terms_refusal(
    order_type: &OrderType,
    price: Option<f64>,
    trigger_price: Option<f64>,
    peg: Option<&OrderPeg>,
) -> Option<RefusalOrderTerms> {
    use RefusalOrderTerms as R;
    if *order_type != OrderType::Pegged {
        return peg.map(|p| R::PegOffPegged { order_type: order_type.clone(), anchor: p.anchor });
    }
    if peg.is_none() {
        return Some(R::PegNeeded { order_type: order_type.clone() });
    }
    match (price, trigger_price) {
        (Some(price), _) => Some(R::PegStatesPrice { order_type: order_type.clone(), price }),
        (None, Some(trigger_price)) => {
            Some(R::PegStatesTriggerPrice { order_type: order_type.clone(), trigger_price })
        }
        (None, None) => None,
    }
}

/// [`order_terms_refusal`]'s rules for a trailing kind (the numbers already finite, but `trail`).
fn trailing_terms_refusal(
    order_type: &OrderType,
    price: Option<f64>,
    trigger_price: Option<f64>,
    trail: Option<f64>,
    limit_offset: Option<f64>,
    trail_percent: Option<f64>,
) -> Option<RefusalOrderTerms> {
    use RefusalOrderTerms as R;
    let take_profit = *order_type == OrderType::TrailingTakeProfit;
    if let Some(price) = price {
        let order_type = order_type.clone();
        return Some(if take_profit {
            R::TrailingTakeProfitPrice { order_type, price }
        } else {
            R::TrailingPrice { order_type, price }
        });
    }
    if not_finite(trail) {
        return trail.map(|trail| R::TrailNotFinite { trail });
    }
    match (trail, trail_percent) {
        (Some(_), Some(_)) => {
            return Some(R::TrailTwice { order_type: order_type.clone() });
        }
        (Some(t), None) if t > 0.0 => {}
        (None, Some(p)) if p > 0.0 && p < 100.0 => {}
        (None, Some(trail_percent)) => {
            return Some(R::TrailPercentOutOfRange {
                trail_percent,
                order_type: order_type.clone(),
            });
        }
        _ => return Some(R::TrailNeeded { order_type: order_type.clone() }),
    }
    if take_profit && let Some(activation) = trigger_price {
        return Some(R::TrailingTakeProfitActivation {
            order_type: order_type.clone(),
            activation,
        });
    }
    if let Some(activation) = trigger_price
        && activation <= 0.0
    {
        return Some(R::ActivationNotPositive { activation, order_type: order_type.clone() });
    }
    match (order_type, limit_offset) {
        (OrderType::TrailingLimit, None) => {
            Some(R::LimitOffsetNeeded { order_type: order_type.clone() })
        }
        (_, Some(limit_offset)) if limit_offset < 0.0 => {
            Some(R::LimitOffsetNegative { limit_offset, order_type: order_type.clone() })
        }
        _ => None,
    }
}

/// Why an order's DISPLAY quantity ([`OrderRequest::display_quantity`]) cannot be sent (a [`RefusalOrderTerms`]), or
/// `None` (`None` too when it names none). The ONE rule the node's door, the CLI and the MCP tool apply beside
/// [`order_terms_refusal`]. It refuses:
///
/// - a display on anything but a `limit` order: only a resting limit has a part to hide;
/// - a display that is not a number of zero or more (NaN included). A display of ZERO is a HIDDEN
///   order: the venue shows none of it;
/// - a display of at least the order's quantity, which hides nothing.
///
/// Whether the VENUE can show a slice is its capability row's question (`vike_venues::venue_caps`'s
/// `supports_display_quantity`), and whether it can hide a whole order its `hidden` attribute word's, not
/// this one's.
#[must_use]
pub fn display_refusal(
    order_type: &OrderType,
    qty: f64,
    display_qty: Option<f64>,
) -> Option<RefusalOrderTerms> {
    use RefusalOrderTerms as R;
    let display = display_qty?;
    if *order_type != OrderType::Limit {
        return Some(R::DisplayOffLimit { order_type: order_type.clone() });
    }
    if display.is_nan() || display < 0.0 {
        return Some(R::DisplayNegative { display });
    }
    (display >= qty).then_some(R::DisplayHidesNothing { display, qty })
}

/// An operator's side WORD → the [`OrderRequest::side`] sign: `buy` / `b` / `long` → `+1`,
/// `sell` / `s` / `short` → `-1`, ASCII case-insensitively; any other word is `None`, and each
/// surface words its own refusal.
///
/// The ONE vocabulary every text surface that places an order reads a side through — the CLI's
/// order verbs and the Telegram `/submit` — so a word one surface accepts the other cannot refuse.
/// `side` itself stays `i32` (`docs/decisions/0018-typization-in-tiers-side-stays-i32.md`); this
/// is only the spelling an operator types.
#[must_use]
pub fn side_from_word(word: &str) -> Option<i32> {
    const BUY: [&str; 3] = ["buy", "b", "long"];
    const SELL: [&str; 3] = ["sell", "s", "short"];
    if BUY.iter().any(|w| word.eq_ignore_ascii_case(w)) {
        Some(1)
    } else if SELL.iter().any(|w| word.eq_ignore_ascii_case(w)) {
        Some(-1)
    } else {
        None
    }
}

/// The [`OrderRequest::side`] sign as a listed order prints it: `BUY` above zero, `SELL` otherwise.
///
/// The ONE upper-case side word of every surface that lists an order (the Account window, the
/// options ticket, the CLI's stop table, a core-held stop's log line); it reads back through
/// [`side_from_word`]. A venue's own wire word stays its bridge's.
#[must_use]
pub const fn side_word(side: i32) -> &'static str {
    if side > 0 { "BUY" } else { "SELL" }
}

/// A submission intent — what a strategy / manual ticket / (later) bracket builds.
///
/// `side` is +1 buy / -1 sell. `order_type` is an [`OrderType`] (the trigger kinds take a
/// `trigger_price` and are market/limit by whether `price` is set; a venue whose row does not
/// declare a kind has it refused by the capability preflight); `price` is the limit price,
/// `trigger_price` the trigger level (on a trailing kind, its OPTIONAL activation level). The
/// contingency slots carry a linked group's links ([`build_bracket`], [`build_order_list`]).
/// The five trailing fields
/// (`weight`/`stop`/`trail`/`extreme`/`on_close`) are backtest-only additive fields — the live path
/// ignores them — except `trail` on the three trailing kinds ([`OrderType::is_trailing`]), where it is
/// the live trailing distance, beside [`OrderRequest::limit_offset`].
///
/// `Default` lets callers build with `OrderRequest { ..Default::default() }` on the hot path (the
/// live runtime's per-order construction) without a serde round-trip. Every field's Rust `Default`
/// equals its `#[serde(default)]`, pinned by `default_literal_matches_serde` below; the three fields
/// serde requires have a Rust default only (`venue` [`crate::Venue::Sim`], `symbol` empty, `order_type`
/// market).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderRequest {
    /// The order's KEY (decision 0317, plan D's N5″-5): numbers under the table of the process that holds the
    /// request, [`OrderIdKey::EMPTY`] for one the core mints. Its serde is its text through the table a scope names
    /// (`crate::orders::client_id::with_order_table`), so a journal, a snapshot and a frame keep their bytes; a venue
    /// sees the text its bridge renders through its own table.
    pub order_client_id: OrderIdKey,
    /// The venue, typed: it serializes as its word, the bytes the `String` it replaced wrote, and a word
    /// no venue of this build holds refuses the record (text becomes a `Venue` where it enters).
    pub venue: crate::Venue,
    /// canonical symbol (resolver maps to the venue symbol at the edge), interned; serialized as its text (its number
    /// on a lease that numbers names, `crate::lease_names`)
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: vike_marketdata::Symbol,
    pub side: i32,
    pub qty: f64,
    /// the order kind; serde field name `order_type`, the lowercase word (see [`OrderType`])
    pub order_type: OrderType,
    #[serde(default)]
    pub price: Option<f64>,
    #[serde(default)]
    pub trigger_price: Option<f64>,
    #[serde(default)]
    pub reduce_only: bool,
    /// Time-in-force (default GTC). Venues map it to their own TIF at the edge.
    #[serde(default)]
    pub time_in_force: TimeInForce,
    /// Good-till-date expiry (epoch ms) — only meaningful for [`TimeInForce::Gtd`].
    #[serde(default)]
    pub gtd_expiry: Option<i64>,
    #[serde(default)]
    pub timestamp: i64,
    // --- reserved contingency (OCO/brackets) ---
    /// Keys, as [`Self::order_client_id`].
    #[serde(default)]
    pub parent_order_id: Option<OrderIdKey>,
    #[serde(default)]
    pub linked_order_ids: Vec<OrderIdKey>,
    #[serde(default)]
    pub order_list_id: Option<OrderIdKey>,
    /// How this leg's fill acts on `linked_order_ids` ([`ContingencyType`]); the bytes the `String`
    /// it replaced carried (`"OTO"`, `"OCO"`).
    #[serde(default)]
    pub contingency_type: Option<ContingencyType>,
    // --- backtest-only additive fields ---
    #[serde(default)]
    pub weight: f64,
    #[serde(default)]
    pub stop: Option<f64>,
    /// The trailing DISTANCE, in price (never a percent: that is [`OrderRequest::trail_percent`]). LIVE on the three trailing kinds
    /// ([`OrderType::is_trailing`]), which [`order_terms_refusal`] refuses without one above zero; on
    /// every other request the backtest-only field it always was (`OrderResting::from_request` lowers
    /// any request that carries one to a trailing stop), byte for byte.
    #[serde(default)]
    pub trail: Option<f64>,
    #[serde(default)]
    pub extreme: Option<f64>,
    #[serde(default)]
    pub on_close: bool,
    /// Combo legs — EMPTY means "not a combo", i.e. every existing order (see [`OrderComboLeg`]).
    ///
    /// Present ⇒ this ONE request IS the whole multi-leg order (never N children): `symbol` names
    /// the venue's combo instrument once the adapter has resolved it (it may be empty at submit
    /// time), `price` is the SIGNED NET limit per combo unit, `qty` is combo UNITS, and
    /// `order_type` stays [`OrderType::Limit`]/[`OrderType::Market`] as usual.
    ///
    /// Serde: `default` + `skip_serializing_if` empty, so every pre-existing wire body, fixture and
    /// journal record stays BYTE-IDENTICAL (`order_request_without_combo_legs_is_byte_identical`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub combo_legs: Vec<OrderComboLeg>,
    /// Requested margin/trade mode for THIS order (see [`crate::MarginMode`] and the per-venue
    /// `vike_venues::venue_margin_support` capability map).
    ///
    /// `None` (the default) means "the venue's current default behavior" — every adapter produces
    /// EXACTLY the wire bytes it produced before this field existed (OKX: the hardcoded
    /// `tdMode:"cross"`). `Some(mode)` asks the venue adapter to honor that mode; an adapter that
    /// cannot honor the requested mode on its trading surface must synthesize a terminal
    /// `OrderRejected` (deny loudly — never silently coerce, the roster-gate philosophy).
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every pre-existing wire body, fixture
    /// and journal record stays BYTE-IDENTICAL
    /// (`order_request_without_margin_mode_is_byte_identical`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_mode: Option<crate::MarginMode>,
    /// Requested trigger price SOURCE for trigger orders (`stop`/`take_profit`) — see
    /// [`TriggerBy`] for the per-venue `None` defaults. Meaningless on non-trigger orders
    /// (adapters ignore it there, exactly as they ignore `trigger_price`).
    ///
    /// `None` (the default) means "the venue's current default series" — every adapter produces
    /// EXACTLY the wire bytes it produced before this field existed. `Some(source)` asks the
    /// adapter to honor that source; an adapter that cannot express it must synthesize a terminal
    /// `OrderRejected` (deny loudly — never silently coerce).
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every pre-existing wire body, fixture
    /// and journal record stays BYTE-IDENTICAL
    /// (`order_request_without_trigger_by_is_byte_identical`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_by: Option<TriggerBy>,
    /// WHICH ACCOUNT of `venue` this order is for. `None` means the sender named none, and resolves
    /// exactly as it did before this field existed.
    ///
    /// ⚠ NOT a route key. The payload's `venue` does TWO jobs — routing, and selecting the capability
    /// row that `vike_venues::capabilities_for` / `preflight_order_at` / `modify_semantics` are facts about.
    /// Collapsing the two into one per-account string makes the capability lookup read a name
    /// `vike_model::VENUES` does not contain, whereupon `preflight_order_at`'s unknown-venue
    /// affordance answers `Ok(())` and every capability check is skipped in silence. So `venue` stays
    /// canonical and this is the second coordinate, exactly as `vike_execution::Engine` already
    /// splits `venue` from `route_key`.
    ///
    /// ⚠ **Serde goes through `crate::accounts::account_keys::wire_account_option`, NOT through
    /// `AccountLabel`'s own impls, and that is load-bearing rather than a style choice.** Those
    /// impls REFUSE to serialize `AccountLabel::Default` — correctly, for every carrier that can
    /// render the default account as an absent field. This one cannot: `Some(Default)` and `None`
    /// ROUTE DIFFERENTLY (on a two-account venue the first reaches the unlabelled book and the
    /// second is refused as ambiguous), and `vike_core`'s journal is required to record which
    /// account an order was for. Before the pair existed, a journaled submit naming `DEFAULT`
    /// reached an `.expect` on that refusal and killed the core's fold thread — the module doc on
    /// `wire_account_option` carries the incident and names the gate.
    ///
    /// A `Named` label's bytes are UNCHANGED by the pair, so every document already written reads
    /// back identically; the only value whose representation moved is the one no writer could
    /// emit.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
    /// The DELAY LABEL of the market data this order was priced off (decision 0140): what the
    /// venue said about `(venue, symbol)`'s stream when the live core passed the order through its
    /// pre-trade checks. The live core STAMPS it (`vike_core`'s submit path, beside the capability
    /// preflight) from the label its feeds last reported; a caller does not set it.
    ///
    /// A RECORD, never a gate: it neither refuses nor holds an order, and no adapter reads it, except the ibkr
    /// bridge's one rule for an order that OPENS exposure off a non-real-time stream (a market order, or a price
    /// outside a 5 percent band around the delayed mark, is refused: decision 0140's 2026-10-27 amendment, E07).
    /// `None` means no label was stated for that stream (a venue that does not label its data, or
    /// none reported yet) — not "real-time".
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every pre-existing wire body, fixture
    /// and journal record stays BYTE-IDENTICAL
    /// (`order_request_without_data_delay_is_byte_identical`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_delay: Option<crate::StreamDelay>,
    /// The quantity the venue SHOWS of this order (an iceberg's visible slice, FIX DisplayQuantity
    /// 1138); `None` shows all of it. Where the venue's capability row does not wire it
    /// (`vike_venues::venue_caps`'s `supports_display_quantity`) the emulated route is the engine's,
    /// `vike_execution::emulated` (decision 0275: one plain limit of the visible size at a time), and a
    /// hidden order (0) is refused at the core edge; the order is never sent at its full size.
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every pre-existing wire body, fixture
    /// and journal record stays BYTE-IDENTICAL
    /// (`order_request_without_display_or_release_is_byte_identical`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_quantity: Option<f64>,
    /// Hold the order until its [`OrderRelease`] holds; `None` sends it now. The live core holds it in
    /// its own table and sends it then, through the ordinary submit path (so the pre-trade gate
    /// judges it at release); the simulator defers it in every fill lane
    /// ([`OrderResting::is_held`]). [`lifetime_refusal`] refuses one in the past.
    ///
    /// Serde: as [`OrderRequest::display_quantity`]. ⚠ A build older than the field drops the key
    /// silently and sends the order NOW (the node's wire needs a feature word for it); a build that
    /// has the field refuses a record whose `OrderRelease` carries a condition it does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<OrderRelease>,
    /// A [`OrderType::TrailingLimit`]'s limit offset, zero or more, in price: at the stop level P it
    /// fires at, its limit is P − this for a sell and P + this for a buy. `None` on every other kind,
    /// and [`order_terms_refusal`] refuses one there.
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every pre-existing wire body, fixture
    /// and journal record stays BYTE-IDENTICAL (`order_request_without_limit_offset_is_byte_identical`).
    /// ⚠ A build older than the field drops the key, and reads the kind as `Unrecognized` and
    /// refuses it, so no order goes out without its offset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_offset: Option<f64>,
    /// A [`OrderType::Pegged`] order's peg: the anchor the venue prices it off and the offset from
    /// it. `None` on every other kind, and [`order_terms_refusal`] refuses one there.
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every pre-existing wire body, fixture
    /// and journal record stays BYTE-IDENTICAL (`order_request_without_peg_is_byte_identical`). ⚠ A
    /// build older than the field drops the key, and reads the kind as `Unrecognized` and refuses
    /// it, so no order goes out without its peg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peg: Option<OrderPeg>,
    /// A LIMIT order's attributes ([`OrderAttributes`]: all-or-none, sweep-to-fill, a discretionary
    /// amount), judged by [`attributes_refusal`] at the doors and by the venue's attribute words
    /// (`vike_venues::venue_caps`'s `ORDER_ATTRIBUTES`) at the core edge. `None` on every other order.
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every pre-existing wire body, fixture and
    /// journal record stays BYTE-IDENTICAL (`order_request_without_the_attribute_keys_is_byte_identical`).
    /// ⚠ A build older than the field DROPS the key silently and sends a plain limit (the node's wire
    /// carries it under a feature word for that reason).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<OrderAttributes>,
    /// A trailing kind's distance as a PERCENT of the extreme, above 0 and below 100, in place of
    /// `trail` (exactly one of the two: [`order_terms_refusal`]); `trail` keeps its meaning, a price,
    /// byte for byte. Serde: as [`OrderRequest::attributes`]; an older build drops it, and a trailing
    /// order with only a percent then has no trail and is refused by its terms rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail_percent: Option<f64>,
    /// A `stop` or `stop_limit`'s ADJUSTMENT ([`OrderStopAdjust`]): once the price reaches its level, the
    /// order becomes its target (another stop, a stop-limit or a trailing stop), once. Judged by
    /// [`stop_adjust_refusal`]. Serde: as [`OrderRequest::attributes`]; an older build drops it silently and
    /// keeps the plain stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<OrderStopAdjust>,
}

impl Default for OrderRequest {
    /// Every field's own default, the venue [`crate::Venue::Sim`] (the tests' book: `Venue` has no default).
    fn default() -> Self {
        OrderRequest {
            order_client_id: OrderIdKey::EMPTY,
            venue: crate::Venue::Sim,
            symbol: vike_marketdata::Symbol::default(),
            side: 0,
            qty: 0.0,
            order_type: OrderType::default(),
            price: None,
            trigger_price: None,
            reduce_only: false,
            time_in_force: TimeInForce::default(),
            gtd_expiry: None,
            timestamp: 0,
            parent_order_id: None,
            linked_order_ids: Vec::new(),
            order_list_id: None,
            contingency_type: None,
            weight: 0.0,
            stop: None,
            trail: None,
            extreme: None,
            on_close: false,
            combo_legs: Vec::new(),
            margin_mode: None,
            trigger_by: None,
            account: None,
            data_delay: None,
            display_quantity: None,
            release: None,
            limit_offset: None,
            peg: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
        }
    }
}

/// The ATTRIBUTES a limit order may carry beside its kind (IB's order attributes): fields, not
/// kinds, so a limit stays a limit everywhere it is read. Each member is skipped when empty, and
/// `deny_unknown_fields` makes a build that does not know a later member REFUSE the record instead
/// of dropping it. A HIDDEN order is no member: it is a display of zero ([`OrderRequest::display_quantity`]).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderAttributes {
    /// Fill all of it in one execution or none of it (IB `allOrNone`); a resting order, unlike `fok`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_or_none: bool,
    /// Take every venue's liquidity at once up to the limit (IB `sweepToFill`); on one book, a limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sweep_to_fill: bool,
    /// The market sees the limit L; the order executes up to L + this for a buy, L − this for a sell
    /// (IB `discretionaryAmt`), above zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discretionary_amount: Option<f64>,
}

/// A stop's ADJUSTMENT (IB's adjustable stop; the auto trailing stop is its [`OrderStopAdjustTo::Trailing`]
/// target): once the price reaches `at` (a sell stop's at or above it, a buy stop's at or below), the
/// order becomes `to` in place, once. `deny_unknown_fields`, as [`OrderRelease`]: a build that does not know
/// a term refuses the record instead of dropping it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderStopAdjust {
    /// the level that triggers the adjustment, on the protected side of the stop
    pub at: f64,
    /// what the order becomes there
    pub to: OrderStopAdjustTo,
}

/// The target of a [`OrderStopAdjust`]. Serde: the snake_case variant word as the key of its terms
/// (`{"stop_limit":{"stop":..,"limit":..}}`); `deny_unknown_fields` on every variant's terms.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields, remote = "Self")]
pub enum OrderStopAdjustTo {
    /// a stop at `stop` (IB `adjustedOrderType` `STP`)
    Stop { stop: f64 },
    /// a stop-limit, the trigger `stop`, the limit `limit` (`STP LMT`)
    StopLimit { stop: f64, limit: f64 },
    /// a trailing stop whose stop starts at `stop` and trails by exactly one of `trail` (in price)
    /// and `trail_percent` (`TRAIL`, IB's `adjustableTrailingUnit` 0 or 100)
    Trailing {
        stop: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trail: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trail_percent: Option<f64>,
    },
}

// A trade lease carries it as its place and its fields (`crate::lease_codes`), every other wire as its tag.
crate::lease_coded_enum!(OrderStopAdjustTo);

impl OrderStopAdjustTo {
    /// The target's stop level.
    #[must_use]
    pub fn stop(self) -> f64 {
        match self {
            OrderStopAdjustTo::Stop { stop }
            | OrderStopAdjustTo::StopLimit { stop, .. }
            | OrderStopAdjustTo::Trailing { stop, .. } => stop,
        }
    }
}

/// Why a limit order's [`OrderAttributes`] cannot be sent (a [`RefusalOrderTerms`]), or `None` (`None` too when
/// it has none). The ONE rule every door applies beside [`order_terms_refusal`]. It refuses:
///
/// - any attribute on anything but a `limit` order, or with an auction lifetime (an auction clears
///   at one price: nothing is left to fill whole, sweep or take at discretion);
/// - all-or-none with `ioc` or `fok` (all-or-none that must execute at once IS `fok`: use it);
/// - sweep-to-fill with `post-only` (a sweep takes liquidity), and a discretionary amount with it (an
///   execution inside the discretion takes liquidity: a discretion is a taker by design);
/// - a discretionary amount that is not a finite number above zero.
///
/// Whether the VENUE takes an attribute is its capability row's question (`vike_venues::venue_caps`'s
/// `ORDER_ATTRIBUTES` words), not this one's.
#[must_use]
pub fn attributes_refusal(
    order_type: &OrderType,
    tif: TimeInForce,
    attributes: Option<&OrderAttributes>,
) -> Option<RefusalOrderTerms> {
    use RefusalOrderTerms as R;
    let a = attributes?;
    if *order_type != OrderType::Limit {
        return Some(R::AttributeOffLimit { order_type: order_type.clone() });
    }
    if tif.is_auction() {
        return Some(R::AttributeAuction { tif });
    }
    if a.all_or_none && matches!(tif, TimeInForce::Ioc | TimeInForce::Fok) {
        return Some(R::AllOrNoneAtOnce { tif });
    }
    if a.sweep_to_fill && tif == TimeInForce::PostOnly {
        return Some(R::SweepPostOnly);
    }
    if a.discretionary_amount.is_some() && tif == TimeInForce::PostOnly {
        return Some(R::DiscretionPostOnly);
    }
    match a.discretionary_amount {
        Some(amount) if !(amount.is_finite() && amount > 0.0) => {
            Some(R::DiscretionNotPositive { amount })
        }
        _ => None,
    }
}

/// Why a stop's [`OrderStopAdjust`] cannot be sent (a [`RefusalOrderTerms`]), or `None` (`None` too when it has
/// none). The
/// ONE rule every door applies beside [`order_terms_refusal`]. `side` is the order's (+1 buy / -1
/// sell), `trigger_price` its stop. It refuses:
///
/// - an adjustment on anything but a `stop` or a `stop_limit`;
/// - an `at` that is not a finite number above zero, or not on the PROTECTED side of the stop (a sell
///   stop's `at` above its stop, a buy stop's below): the stop would fire before the price got there;
/// - a target whose stop is not a finite number above zero, whose terms [`order_terms_refusal`]
///   refuses (a stop-limit target's limit; a trailing target needs exactly one distance), or whose
///   stop is not on the near side of `at` (a sell's below it, a buy's above it): it would fire at once.
#[must_use]
pub fn stop_adjust_refusal(
    order_type: &OrderType,
    side: i32,
    trigger_price: Option<f64>,
    adjust: Option<&OrderStopAdjust>,
) -> Option<RefusalOrderTerms> {
    use RefusalOrderTerms as R;
    let adj = adjust?;
    if !matches!(order_type, OrderType::Stop | OrderType::StopLimit) {
        return Some(R::AdjustOffStop { order_type: order_type.clone() });
    }
    let at = adj.at;
    if !(at.is_finite() && at > 0.0) {
        return Some(R::AdjustLevelNotPositive { at });
    }
    let stop = trigger_price.unwrap_or(f64::NAN);
    let protected = if side < 0 { at > stop } else { at < stop };
    if !protected {
        return Some(R::AdjustLevelUnprotected { at, stop });
    }
    let to = adj.to.stop();
    if !(to.is_finite() && to > 0.0) {
        return Some(R::AdjustTargetNotPositive { to });
    }
    let target = match adj.to {
        OrderStopAdjustTo::Stop { .. } => None,
        OrderStopAdjustTo::StopLimit { stop, limit } => order_terms_refusal(
            &OrderType::StopLimit,
            Some(limit),
            Some(stop),
            None,
            None,
            None,
            None,
        ),
        OrderStopAdjustTo::Trailing { trail, trail_percent, .. } => {
            order_terms_refusal(&OrderType::Trailing, None, None, trail, None, None, trail_percent)
        }
    };
    if let Some(why) = target {
        return Some(R::AdjustTarget { why: Box::new(why) });
    }
    let near = if side < 0 { to < at } else { to > at };
    (!near).then_some(R::AdjustTargetFar { to, at })
}

/// Which price of the touch an order follows: a NATIVE pegged order's anchor ([`OrderPeg`]) and the
/// anchor the emulated route prices its child off (the emulated route is the engine's,
/// `vike_execution::emulated`). Serde is the word, snake_case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
pub enum OrderPegAnchor {
    /// The order's OWN side of the touch: the best bid for a buy, the best ask for a sell (IB's
    /// `PEG BEST`, on IBKR ATS).
    Best,
    /// The midpoint of the touch (IB's `PEG MID`).
    Mid,
    /// The FAR side of the touch: the best ask for a buy, the best bid for a sell (IB's `PEG MKT`).
    Market,
    /// The order's own side of the national best bid and offer (IB's relative order, `REL`,
    /// "pegged to primary"). An executor reads one book, so it prices this one as [`OrderPegAnchor::Best`];
    /// the two differ at the venue only.
    Primary,
}

// A trade lease carries it as its place (`crate::lease_codes`), every other wire as its word.
crate::lease_coded_enum!(OrderPegAnchor);

/// Its word ([`OrderPegAnchor::as_word`]): what a refusal that names an anchor writes (`crate::RefusalOrderTerms`).
impl core::fmt::Display for OrderPegAnchor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_word())
    }
}

impl OrderPegAnchor {
    /// Every anchor, in declaration order.
    pub const ALL: [OrderPegAnchor; 4] = [
        OrderPegAnchor::Best,
        OrderPegAnchor::Mid,
        OrderPegAnchor::Market,
        OrderPegAnchor::Primary,
    ];

    /// The anchor's word, as serde spells it.
    pub fn as_word(self) -> &'static str {
        match self {
            Self::Best => "best",
            Self::Mid => "mid",
            Self::Market => "market",
            Self::Primary => "primary",
        }
    }

    /// The anchor a word names, exactly (`"mid"`, never `"Mid"`).
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_word() == word)
    }

    /// The words of [`OrderPegAnchor::parse`], comma-separated, for refusal messages.
    pub fn accepted_words() -> String {
        Self::ALL.map(Self::as_word).join(", ")
    }

    /// The price for `side` (+1 buy / -1 sell) on a touch of `bid` / `ask`, moved by `offset`
    /// toward the far side: a positive offset is aggressive (a buy pays more, a sell asks less), a negative
    /// one passive. `None` on a touch it cannot price (a side missing or not finite, a crossed book) or a
    /// price that is not positive. Not snapped to the grid: the caller rounds by side.
    pub fn price(self, side: i32, bid: f64, ask: f64, offset: f64) -> Option<f64> {
        if !(bid.is_finite() && ask.is_finite() && bid > 0.0 && bid <= ask) {
            return None;
        }
        let anchor = match self {
            Self::Best | Self::Primary if side > 0 => bid,
            Self::Best | Self::Primary => ask,
            Self::Market if side > 0 => ask,
            Self::Market => bid,
            Self::Mid => (bid + ask) / 2.0,
        };
        let px = anchor + f64::from(side) * offset;
        (px.is_finite() && px > 0.0).then_some(px)
    }
}

/// A [`OrderType::Pegged`] order's peg: the venue keeps the order at `anchor`'s price moved by
/// `offset`, in price units, signed as in [`OrderPegAnchor::price`] (a positive offset is aggressive; each
/// venue bridge maps the sign onto its own). ⚠ `deny_unknown_fields`: a term added here later is
/// REFUSED by a build that does not know it, never dropped so the order goes out without it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderPeg {
    pub anchor: OrderPegAnchor,
    pub offset: f64,
}

/// How a contingent order's fill acts on the orders [`OrderRequest::linked_order_ids`] names (FIX
/// `ContingencyType`, tag 1385). RUST-NATIVE.
///
/// - `Oto`, one-triggers-other: the fill ARMS the order's children, the orders whose
///   `parent_order_id` names it (held off the venue until then). A bracket's entry.
/// - `Oco`, one-cancels-other: the fill CANCELS every linked order that is not its child. A bracket's
///   exits.
/// - `Ouo`, one-updates-other: a fill of `q` REDUCES every linked order that is not its child by `q`,
///   and one reduced to nothing is cancelled. A ladder's stop and targets.
///
/// Serde is the upper-case word, the exact bytes the `String` this replaced carried for `"OTO"` and
/// `"OCO"` (`bracket_leg_shaped_request_is_byte_identical_too`). ⚠ A word outside the three does not
/// parse, so a record from a build that knows a fourth fails to read here: a fourth word owes a rollback
/// door of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE", remote = "Self")]
pub enum ContingencyType {
    Oto,
    Oco,
    Ouo,
}

// A trade lease carries it as its place (`crate::lease_codes`), every other wire as its word.
crate::lease_coded_enum!(ContingencyType);

/// One combo leg: a venue instrument and its SIGNED ratio per combo unit.
///
/// `ratio` +2 = buy 2 units of this leg per combo BOUGHT; -1 = sell 1 per combo bought. Selling the
/// combo flips every leg (the venue convention, and LEAN's `GroupOrderManager` ratio).
///
/// ⚠ **`deny_unknown_fields` (the owner's ruling 14 of 2026-11-11):** a key a later build adds to a
/// leg is REFUSED by a build that does not know it, never dropped, wherever a leg is read: the
/// tradehub's `Combo` command (`vike_tradehub_client::wire::OrderComboWire::legs`, this type
/// itself), the gateway lease's order intent and the command JOURNAL, whose read of a record
/// carrying such a leg fails to parse rather than replaying the combo without the key. So a new leg
/// field owes a journal format step and a wire feature word. Every build so far wrote only these three keys (`symbol` and `ratio` since the
/// combo shipped, `limit` since format 23), so no journal any build wrote is refused by it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderComboLeg {
    /// the leg's instrument, interned; serialized as its text, the bytes the `String` it replaced wrote (its number on
    /// a lease that numbers names, `crate::lease_names`)
    #[serde(with = "crate::lease_names::symbol")]
    pub symbol: vike_marketdata::Symbol,
    pub ratio: i32,
    /// This leg's OWN limit price (a combo leg limit, LEAN's `ComboLegLimitOrder`): a price of the
    /// leg's instrument, never a net. The leg BUYS when `side × ratio > 0` and crosses at an ask at or
    /// below it, and SELLS otherwise and crosses at a bid at or above it ([`combo_legs_cross`]). Every
    /// leg of a combo states one or none does, and never beside [`OrderCombo::net_limit`]
    /// ([`OrderCombo::validate`]). `None` on every combo priced by its net.
    ///
    /// Serde: `default` + `skip_serializing_if` `None`, so every leg written before the field keeps
    /// its bytes. ⚠ A build older than the field drops the key and lowers the spec as a combo MARKET
    /// order (no net limit, no leg limit): `vike_journal`'s format step refuses such a journal there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
}

/// The combo leg law, written once: a leg trades `|ratio| × qty` of its instrument on the side
/// `sign(side) × sign(ratio)` of its combo's `side` and `qty`. Every judge, lowering, valuation and
/// fill of a combo leg calls these two, but the simulator's, which keeps its own copy
/// (`crates/vike-simulator/src/engine/sim_broker/combos.rs`).
impl OrderComboLeg {
    /// **The side this leg trades** when its combo trades `combo_side`: `sign(combo_side) × sign(ratio)`,
    /// +1 buys the leg and -1 sells it (selling the combo flips every leg), 0 for a zero ratio or a zero
    /// side, which [`OrderCombo::validate`] refuses. How often: once per leg each time a combo is judged,
    /// lowered, valued or filled.
    #[inline]
    #[must_use]
    pub fn side(&self, combo_side: i32) -> i32 {
        combo_side.signum() * self.ratio.signum()
    }

    /// **The quantity this leg trades** for `combo_qty` combo units: `|ratio| × combo_qty`, in the leg's
    /// own instrument (pass the combo's remaining quantity for the part still to trade). The ratio's
    /// magnitude converts to `f64` exactly, so the product rounds once. How often: as [`Self::side`].
    #[inline]
    #[must_use]
    pub fn qty(&self, combo_qty: f64) -> f64 {
        f64::from(self.ratio.unsigned_abs()) * combo_qty
    }
}

vike_errors::error_enum! {
    /// Why a [`OrderCombo`] is not a legal combo. Returned by [`OrderCombo::validate`] and by
    /// [`build_combo`]; also the `Deserialize` error, so an invalid spec cannot enter from a journal
    /// record or a wire body either.
    #[derive(Debug, Clone, PartialEq)]
    pub enum ComboError with ids ComboErrorId {
        /// fewer than 2 legs — a 0-leg spec would lower to a NON-combo `OrderRequest` (an empty
        /// `combo_legs` IS the "not a combo" sentinel), a 1-leg spec is not an atomic multi-leg order
        TooFewLegs { legs: usize } => "order.combo.too_few_legs": "combo needs 2..=N legs, got {legs}",
        /// a leg with `ratio == 0` contributes nothing to the net and no quantity to the venue
        ZeroRatio { leg: usize } => "order.combo.zero_ratio": "combo leg {leg} has ratio 0",
        /// a leg with an empty instrument name
        EmptyLegSymbol { leg: usize } => "order.combo.empty_leg_symbol": "combo leg {leg} has an empty symbol",
        /// `side` must be exactly +1 or -1 (the workspace-wide convention; 0 is NOT a buy)
        InvalidSide { side: i32 } => "order.combo.invalid_side": "combo side must be +1 or -1, got {side}",
        /// `qty` (combo units) must be finite and > 0
        InvalidQuantity { qty: f64 } => "order.combo.invalid_quantity":
            "combo qty must be finite and > 0, got {qty}",
        /// `net_limit`, when present, must be finite (its SIGN is free — credit combos are negative)
        NonFiniteNetLimit { net_limit: f64 } => "order.combo.non_finite_net_limit":
            "combo net_limit must be finite, got {net_limit}",
        /// a net limit AND leg limits: a combo is priced by its net or by its legs, never both
        NetAndLegLimits => "order.combo.net_and_leg_limits":
            "a combo states a net limit or a limit per leg, never both",
        /// leg `leg` states no limit while another leg does: every leg states one or none does
        MissingLegLimit { leg: usize } => "order.combo.missing_leg_limit":
            "combo leg {leg} states no limit while another leg does: every leg states one or none does",
        /// leg `leg`'s limit is not finite
        NonFiniteLegLimit { leg: usize, limit: f64 } => "order.combo.non_finite_leg_limit":
            "combo leg {leg}'s limit must be finite, got {limit}",
        /// two legs name this one instrument: the per-leg books (fills, marks, risk) are keyed by
        /// symbol, so its legs could not be told apart
        RepeatedLegSymbol { symbol: vike_marketdata::Symbol } => "order.combo.repeated_leg_symbol":
            "a combo names each leg's instrument once, and {symbol} twice",
        /// a lifetime other than GTC on a BOOK that models only a resting GTC combo (the simulator's,
        /// the paper book's): [`OrderCombo::book_lifetime_refusal`], never [`OrderCombo::validate`]
        NotGtc { tif: TimeInForce } => "order.combo.not_gtc": "a combo rests as a GTC order, not a {tif} one",
    }
}

impl std::error::Error for ComboError {}

/// An atomic multi-leg order at a NET price. RUST-NATIVE (no Python twin).
///
/// Ports the LEAN combo-order vocabulary (`Orders/ComboOrder*.cs`) onto the vike model. A combo is
/// ONE order everywhere downstream — one order client id, one [`crate::events::Event`] stream, one
/// `OrderRecord` — because v1 is venue-native (Deribit combo books) and the VENUE is the group
/// manager.
///
/// INVARIANTS (enforced by [`OrderCombo::validate`], which [`build_combo`] and `Deserialize` both
/// run — there is no way to obtain an unvalidated spec from outside this module's constructors):
/// ≥ 2 legs, every `ratio != 0`, every leg symbol non-empty, `side ∈ {-1, +1}`, `qty` finite > 0,
/// `net_limit` finite when present, [`OrderComboLeg::limit`] on every leg or on none, finite, never
/// beside a `net_limit`, and no instrument named by two legs. The lifetime is the venue's to take (a
/// book's limit is [`OrderCombo::book_lifetime_refusal`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "OrderComboUnchecked")]
pub struct OrderCombo {
    /// The venue, typed as [`OrderRequest::venue`] is: its word on the wire and in the journal.
    pub venue: crate::Venue,
    /// +1 buy the combo / -1 sell it (legs flip sign with it, venue-side). NEVER 0.
    pub side: i32,
    /// combo units (leg qty = |ratio| × qty, on the leg's own grid)
    pub qty: f64,
    /// 2..=N legs, ordered — leg order is the venue-creation order (Deribit normalizes it)
    pub legs: Vec<OrderComboLeg>,
    /// NET limit per combo unit, SIGNED: Σ(ratio_i × px_i). Debit > 0, credit < 0, zero legal
    /// (Deribit futures spreads quote far-minus-near — negative in backwardation).
    /// `None` = combo MARKET order.
    ///
    /// NOTHING anywhere may clamp this to ≥ 0 — and, equally binding, no consumer may use the
    /// SIGNED net as a MAGNITUDE. A risk/notional/margin check that wants a size must take
    /// `net_limit.abs()` (or a per-leg gross Σ|ratio_i·px_i|·qty); feeding the signed net into a
    /// `notional` makes every credit combo look negative-sized (see `vike_risk::RiskGate::check`).
    pub net_limit: Option<f64>,
    #[serde(default)]
    pub time_in_force: TimeInForce,
    /// As [`OrderBracket::account`], and carried onto the one request [`build_combo`] builds (decision
    /// 0254: every leg of a group on one account; a combo is one order). `None` resolves as it did
    /// before the field. Serde: absent when `None`, so every spec written before it keeps its bytes.
    /// ⚠ A build older than the field drops the key and routes the combo by its venue alone:
    /// `vike_journal`'s format step refuses such a journal there.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
    /// The combo's ONE order client id when its sender minted it (a remote combo through the node's
    /// door, as a remote submit's): the runtime places the combo under it instead of minting one, so a
    /// resend under the same id is refused whole. `None` = the runtime mints the id, as before the
    /// field (a strategy's combo). Serde: absent when `None`, so every spec written before it keeps its
    /// bytes. ⚠ A build older than the field drops the key and mints an id of its own on replay:
    /// `vike_journal`'s format step refuses such a journal there. A key of the core's table, written as its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_client_id: Option<OrderIdKey>,
}

/// Deserialization shadow of [`OrderCombo`] — exists ONLY so `#[serde(try_from)]` can route every
/// decoded spec through [`OrderCombo::validate`]. Keep the fields in sync with `OrderCombo`.
#[derive(Deserialize)]
struct OrderComboUnchecked {
    venue: crate::Venue,
    side: i32,
    qty: f64,
    legs: Vec<OrderComboLeg>,
    net_limit: Option<f64>,
    #[serde(default)]
    time_in_force: TimeInForce,
    #[serde(default, with = "crate::accounts::account_keys::wire_account_option")]
    account: Option<crate::accounts::account_keys::AccountLabel>,
    #[serde(default)]
    order_client_id: Option<OrderIdKey>,
}

impl TryFrom<OrderComboUnchecked> for OrderCombo {
    type Error = ComboError;
    fn try_from(w: OrderComboUnchecked) -> Result<Self, Self::Error> {
        let spec = Self {
            venue: w.venue,
            side: w.side,
            qty: w.qty,
            legs: w.legs,
            net_limit: w.net_limit,
            time_in_force: w.time_in_force,
            account: w.account,
            order_client_id: w.order_client_id,
        };
        spec.validate()?;
        Ok(spec)
    }
}

impl OrderCombo {
    /// Check every invariant documented on the struct. Cheap, allocation-free, and the ONE place
    /// the combo invariants live — `build_combo` and `Deserialize` both call it.
    pub fn validate(&self) -> Result<(), ComboError> {
        if self.legs.len() < 2 {
            return Err(ComboError::TooFewLegs { legs: self.legs.len() });
        }
        for (i, leg) in self.legs.iter().enumerate() {
            if leg.ratio == 0 {
                return Err(ComboError::ZeroRatio { leg: i });
            }
            if leg.symbol.is_empty() {
                return Err(ComboError::EmptyLegSymbol { leg: i });
            }
            if self.legs[..i].iter().any(|e| e.symbol == leg.symbol) {
                return Err(ComboError::RepeatedLegSymbol { symbol: leg.symbol });
            }
        }
        if self.side != 1 && self.side != -1 {
            return Err(ComboError::InvalidSide { side: self.side });
        }
        if not_finite(Some(self.qty)) || self.qty <= 0.0 {
            return Err(ComboError::InvalidQuantity { qty: self.qty });
        }
        if not_finite(self.net_limit)
            && let Some(net_limit) = self.net_limit
        {
            return Err(ComboError::NonFiniteNetLimit { net_limit });
        }
        if self.legs.iter().any(|l| l.limit.is_some()) {
            if self.net_limit.is_some() {
                return Err(ComboError::NetAndLegLimits);
            }
            for (i, leg) in self.legs.iter().enumerate() {
                match leg.limit {
                    None => return Err(ComboError::MissingLegLimit { leg: i }),
                    Some(limit) if not_finite(leg.limit) => {
                        return Err(ComboError::NonFiniteLegLimit { leg: i, limit });
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }

    /// The lifetime rule of the two BOOKS, the simulator's and the paper book's, which model only a
    /// resting GTC combo: `Some(NotGtc)` for any other lifetime, `None` for GTC. A limit of those
    /// books, not of the order ([`Self::validate`] takes every lifetime: deribit takes IOC, FOK and
    /// GTD combos natively), so no venue path asks it; the books ask [`Self::book_refusal`].
    pub fn book_lifetime_refusal(&self) -> Option<ComboError> {
        (self.time_in_force != TimeInForce::Gtc)
            .then_some(ComboError::NotGtc { tif: self.time_in_force })
    }

    /// May a BOOK rest this combo (the simulator's, the paper book's): [`Self::validate`], then
    /// [`Self::book_lifetime_refusal`], the first refusal or `None`. The ONE composition both books
    /// call, so a rule added here reaches both.
    pub fn book_refusal(&self) -> Option<ComboError> {
        self.validate().err().or_else(|| self.book_lifetime_refusal())
    }
}

/// The NET price of one combo unit: `Σ(ratio_i × px_i)` — the ONE sign law every layer shares
/// (model, paper fill, risk, venue adapter). SIGNED: a credit structure yields a NEGATIVE net.
///
/// Naive left-to-right fold in leg order deliberately (leg order is the venue-creation order, so
/// the sum order is part of the contract — do NOT reorder or compensate).
///
/// PRICE SIDE is the CALLER's contract and this function cannot check it: `px` must be the price
/// the combo would ACTUALLY trade that leg at, per leg. Buying the combo (`side == +1`) pays the
/// ASK on `+ratio` legs and receives the BID on `-ratio` legs; selling flips both. Feeding mid or
/// last uniformly yields an optimistic net — use [`combo_net_from_legs`], which picks the side for
/// you from the combo side and each leg's own ratio sign.
pub fn combo_net(legs: &[(i32, f64)]) -> f64 {
    let mut net = 0.0;
    for (ratio, px) in legs {
        net += f64::from(*ratio) * *px;
    }
    net
}

/// [`combo_net`] over real [`OrderComboLeg`]s, with the book side decided ONCE instead of at each call
/// site: `px(symbol, want_ask)` is asked for the ASK when the combo would BUY that leg and the BID
/// when it would SELL it (`want_ask = side * ratio > 0`).
///
/// Leg order is preserved verbatim (the venue-creation order), so the fold order matches
/// [`combo_net`]'s contract.
pub fn combo_net_from_legs(
    side: i32,
    legs: &[OrderComboLeg],
    px: impl Fn(vike_marketdata::Symbol, bool) -> f64,
) -> f64 {
    let mut net = 0.0;
    for leg in legs {
        let want_ask = leg.side(side) > 0;
        net += f64::from(leg.ratio) * px(leg.symbol, want_ask);
    }
    net
}

/// LEAN `ComboLimitFill`'s aggregate crossing law: `Some(net)` when the achievable net crosses the
/// limit, `None` otherwise.
///
/// buy (`side == +1`): fills when `net <= limit`; sell (`side == -1`): fills when `net >= limit`.
/// Credit combos make BOTH `net` and `limit` negative — there is no `≥ 0` clamp anywhere on this
/// path, by design.
///
/// `side == 0` is NOT a buy: the workspace convention is strictly ±1 (see [`OrderCombo::validate`]),
/// so a zero/garbage side returns `None` (never fill) rather than silently taking a branch. A NaN
/// net or limit also returns `None` — both comparisons are false, which is the safe verdict.
pub fn combo_net_cross(side: i32, limit: f64, legs: &[(i32, f64)]) -> Option<f64> {
    let net = combo_net(legs);
    let crosses = match side.signum() {
        1 => net <= limit,
        -1 => net >= limit,
        _ => false,
    };
    if crosses { Some(net) } else { None }
}

/// Build the ONE [`OrderRequest`] that carries a whole [`OrderCombo`] — the combo twin of
/// [`build_bracket`], and STATELESS the same way: the order client id is MINTED BY THE RUNTIME and passed in,
/// so id minting stays in its one place.
///
/// `symbol` is left EMPTY: the venue adapter resolves the combo instrument name at submit
/// (Deribit `private/create_combo`) and substitutes it. `price` carries the SIGNED net limit
/// verbatim — never absolute-valued, never clamped. A combo priced by its legs
/// ([`OrderComboLeg::limit`]) is a `Limit` with NO `price`: its limits ride on `combo_legs`, and a reader
/// that knows only the net refuses a priceless limit combo instead of sending it at market (the
/// deribit bridge's `kind_refusal`).
///
/// FALLIBLE on purpose: [`OrderCombo::validate`] runs first, so a 0-leg spec can never lower to an
/// `OrderRequest` with an EMPTY `combo_legs` — which is the "this is NOT a combo" sentinel and
/// would otherwise hand the venue an ordinary limit order on an empty symbol at the (possibly
/// negative) net price.
pub fn build_combo(
    spec: &OrderCombo,
    order_client_id: OrderIdKey,
) -> Result<OrderRequest, ComboError> {
    spec.validate()?;
    Ok(OrderRequest {
        order_client_id,
        venue: spec.venue,
        // resolved by the venue adapter at submit (PR-4) — see the doc comment above.
        symbol: vike_marketdata::Symbol::default(),
        side: spec.side,
        qty: spec.qty,
        order_type: if spec.net_limit.is_some() || spec.legs.iter().any(|l| l.limit.is_some()) {
            OrderType::Limit
        } else {
            OrderType::Market
        },
        price: spec.net_limit,
        time_in_force: spec.time_in_force,
        combo_legs: spec.legs.clone(),
        account: spec.account,
        ..Default::default()
    })
}

impl OrderResting {
    /// Map a frozen `OrderRequest` intent to a live mutable resting [`OrderResting`].
    /// Dispatch priority (byte-identical to the Python oracle's `order_request_to_working`):
    /// 1. a trailing kind → its own kind (`activation` = trigger_price, a trailing_limit's or a
    ///    trailing_take_profit's `limit_offset`, its `trail_percent`), and `trail.is_some()` on any other
    ///    request → trailing (no activation, the backtest-only meaning); 2. on_close+market → market_close;
    /// 3. on_close+limit → limit_close; 4. stop → stop (price = trigger_price, carries adjust);
    /// 5. stop_limit / take_profit → the same kind (price = trigger_price, limit = price; a stop_limit
    ///    carries adjust);
    /// 6. an auction lifetime on a market or limit → auction_open / auction_close (price = the
    ///    limit's price, `None` for a market; carries stop); 7. market_to_limit → market_to_limit, or
    ///    auction_open_to_limit at `at-open` (carries stop); 8. limit → limit (carries stop, all-or-none and
    ///    the discretionary amount); 9. else market (carries stop).
    ///
    /// Every kind carries `release`. Steps 5 to 7, the trailing kinds of step 1, the release and the
    /// attributes have no Python twin. Before step 5, both trigger kinds fell through to the last step and
    /// the paper book filled them AT ONCE as market orders. A trailing kind with no distance lowers to a
    /// trailing order the fill law cannot read: [`order_terms_refusal`] refuses one before this is asked.
    pub fn from_request(req: &OrderRequest) -> OrderResting {
        let mut o = working_kind(req);
        o.release = req.release;
        o
    }

    /// [`OrderResting::from_request`] for a request held plain ([`OrderRequestPlain`]): steps 8 and 9 alone, its
    /// kind read from the price, with none of the dispatch before them and nothing copied that a plain order
    /// cannot carry. A debug build asserts both the request (as the gate sent it, [`OrderRequest::is_plain_sent`])
    /// and the answer. How often: once per plain order a paper book rests.
    #[inline]
    #[must_use]
    pub fn from_request_plain(req: OrderRequestPlain<&OrderRequest>) -> OrderResting {
        let req = req.into_inner();
        debug_assert!(req.is_plain_sent(), "from_request_plain is asked of a plain request only");
        let kind = if req.price.is_some() { OrderKind::Limit } else { OrderKind::Market };
        let mut o = OrderResting::new(kind, req.side, req.qty);
        o.price = req.price;
        debug_assert!(
            o == Self::from_request(req)
                // by their words where the gate's grid made the price a NaN, which equals nothing, itself included
                || (o.price.is_some_and(f64::is_nan)
                    && format!("{o:?}") == format!("{:?}", Self::from_request(req))),
            "a plain request rests as the full dispatch says"
        );
        o
    }
}

/// [`OrderResting::from_request`]'s dispatch, before the release every kind carries.
fn working_kind(req: &OrderRequest) -> OrderResting {
    let side = req.side;
    let qty = req.qty;
    let trailing = match req.order_type {
        OrderType::Trailing => Some(OrderKind::Trailing),
        OrderType::TrailingLimit => Some(OrderKind::TrailingLimit),
        OrderType::TrailingTakeProfit => Some(OrderKind::TrailingTakeProfit),
        _ => req.trail.map(|_| OrderKind::Trailing),
    };
    if let Some(kind) = trailing {
        let offset_kind = matches!(kind, OrderKind::TrailingLimit | OrderKind::TrailingTakeProfit);
        return OrderResting {
            kind,
            side,
            size: qty,
            price: None,
            trail: req.trail,
            extreme: req.extreme,
            weight: req.weight,
            stop: None,
            reduce_only: false,
            limit: None,
            release: None,
            activation: req.trigger_price.filter(|_| req.order_type.is_trailing()),
            limit_offset: req.limit_offset.filter(|_| offset_kind),
            all_or_none: false,
            discretionary_amount: None,
            trail_percent: req.trail_percent.filter(|_| req.order_type.is_trailing()),
            adjust: None,
            qid: 0,
            strategy_id: None,
        };
    }
    if req.on_close && req.order_type == OrderType::Market {
        let mut o = OrderResting::new(OrderKind::MarketClose, side, qty);
        o.weight = req.weight;
        return o;
    }
    if req.on_close && req.order_type == OrderType::Limit {
        let mut o = OrderResting::new(OrderKind::LimitClose, side, qty);
        o.price = req.price;
        o.weight = req.weight;
        return o;
    }
    if req.order_type == OrderType::Stop {
        let mut o = OrderResting::new(OrderKind::Stop, side, qty);
        o.price = req.trigger_price;
        o.weight = req.weight;
        o.adjust = req.adjust.map(Box::new);
        return o;
    }
    let trigger_kind = match req.order_type {
        OrderType::StopLimit => Some(OrderKind::StopLimit),
        OrderType::TakeProfit => Some(OrderKind::TakeProfit),
        _ => None,
    };
    if let Some(kind) = trigger_kind {
        let mut o = OrderResting::new(kind, side, qty);
        o.price = req.trigger_price;
        o.limit = req.price;
        o.weight = req.weight;
        o.adjust = req.adjust.filter(|_| kind == OrderKind::StopLimit).map(Box::new);
        return o;
    }
    let entry_kind = if req.time_in_force.is_auction()
        && matches!(req.order_type, OrderType::Market | OrderType::Limit)
    {
        Some(if req.time_in_force == TimeInForce::AtOpen {
            OrderKind::AuctionOpen
        } else {
            OrderKind::AuctionClose
        })
    } else if req.order_type == OrderType::MarketToLimit {
        Some(if req.time_in_force == TimeInForce::AtOpen {
            OrderKind::AuctionOpenToLimit
        } else {
            OrderKind::MarketToLimit
        })
    } else {
        None
    };
    if let Some(kind) = entry_kind {
        let mut o = OrderResting::new(kind, side, qty);
        // a market auction order is unpriced whatever `price` it carries
        o.price = if req.order_type == OrderType::Limit { req.price } else { None };
        o.weight = req.weight;
        o.stop = req.stop;
        return o;
    }
    if req.order_type == OrderType::Limit {
        let mut o = OrderResting::new(OrderKind::Limit, side, qty);
        o.price = req.price;
        o.weight = req.weight;
        o.stop = req.stop;
        if let Some(a) = req.attributes {
            o.all_or_none = a.all_or_none;
            o.discretionary_amount = a.discretionary_amount;
        }
        return o;
    }
    // market (default)
    let mut o = OrderResting::new(OrderKind::Market, side, qty);
    o.weight = req.weight;
    o.stop = req.stop;
    o
}

/// A bracket order: an entry plus a protective stop-loss and take-profit that arm when the entry
/// fills, and cancel each other when either exits. RUST-NATIVE (no Python twin).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderBracket {
    /// The venue and the symbol, typed as [`OrderRequest::venue`] and [`OrderRequest::symbol`] are, and
    /// serialized as their words, the bytes the `String`s they replaced wrote: text becomes a `Venue` and
    /// a `Symbol` where it enters, so a build lowers them as they are.
    pub venue: crate::Venue,
    pub symbol: vike_marketdata::Symbol,
    /// entry side: +1 long / -1 short (the two exits are the opposite side, reduce-only)
    pub side: i32,
    pub qty: f64,
    /// entry order: `None` = market entry, `Some(px)` = limit entry
    pub entry_price: Option<f64>,
    /// stop-loss trigger price
    pub stop_loss: f64,
    /// take-profit limit price
    pub take_profit: f64,
    /// WHICH ACCOUNT of `venue` the bracket is for; `None` = the sender named none (a mounted
    /// strategy's bracket, whose route is its mount's engine, and every spec written before the field).
    ///
    /// Carried onto all three legs by [`build_bracket`], and read by the core's `lower_bracket` exactly
    /// as `lower_submit` reads [`OrderRequest::account`]: a venue that runs two engines refuses an
    /// account-less bracket as ambiguous. Serde is [`OrderRequest::account`]'s pair for the same reason
    /// (`Some(Default)` and `None` route differently), and an account-less spec serialises
    /// BYTE-IDENTICALLY to the pre-field one (it is journaled), while an old record reads back `None`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
    /// The sender's group STEM (a v2 id through its unique part,
    /// `crate::orders::client_id::OrderClientIdStem`), so a bracket resent after an unclear reply
    /// names the same three leg ids and is refused whole; `None` = the runtime mints the ids, as
    /// it does for every bracket today. Additive: absent on the wire and in the journal when
    /// `None`. The core's `lower_bracket` derives the three legs from it (`…EN`, `…SL`, `…TP1`, each
    /// with its intent read off the routed book) and refuses the bracket whole, nothing sent, when it
    /// is no v2 stem or a leg of it is in use or remembered from before a restart (decision 0270). A key of the
    /// core's table, TYPED where the stem enters (the tradehub's door: one of ours, its row and `U`, no suffix,
    /// `crate::orders::client_id::OrderSessionsRead::key_of_stem`), written as its text and read back typed
    /// (`deserialize_stem`); a text that is no v2 stem is a foreign key, which the core refuses.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_stem"
    )]
    pub order_client_id: Option<OrderIdKey>,
}

/// **A bracket's stem, read** ([`OrderBracket::order_client_id`]'s serde): the key [`OrderIdKey`]'s serde reads, and a
/// text it reads FOREIGN keyed as a stem by the reading table in scope
/// (`crate::orders::client_id::OrderSessionsRead::key_of_stem`), as the tradehub's door keys a sender's: what a stem a
/// named journal frame or a JSON command wrote as its text reads back as.
fn deserialize_stem<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<OrderIdKey>, D::Error> {
    let key = Option::<OrderIdKey>::deserialize(d)?;
    Ok(key.map(|key| {
        if key.is_ours() || key.is_empty() {
            return key;
        }
        crate::orders::client_id::in_read_scope(|table| {
            table.map_or(key, |table| table.key_of_stem(table.render(key).as_str()))
        })
    }))
}

/// Build a linked bracket as three [`OrderRequest`]s — `[entry, stop_loss, take_profit]` — filling
/// the reserved contingency slots: the entry is the OTO parent (fills → arms the exits); the two
/// exits are OCO siblings (either fills → cancels the other), reduce-only and opposite-side, sized
/// to the entry.
///
/// STATELESS by design — the vike answer to a stateful order-factory `bracket()`: the three
/// order client ids are MINTED BY THE RUNTIME and passed in, so id minting stays in its one place and this
/// function only wires the linkage. The entry order client id doubles as the shared `order_list_id`.
pub fn build_bracket(
    spec: &OrderBracket,
    entry_order_client_id: OrderIdKey,
    stop_loss_order_client_id: OrderIdKey,
    take_profit_order_client_id: OrderIdKey,
) -> [OrderRequest; 3] {
    let list_id = Some(entry_order_client_id);
    let exit_side = -spec.side;
    let (venue, symbol) = (spec.venue, spec.symbol);
    let entry = OrderRequest {
        order_client_id: entry_order_client_id,
        venue,
        symbol,
        side: spec.side,
        qty: spec.qty,
        order_type: if spec.entry_price.is_some() { OrderType::Limit } else { OrderType::Market },
        price: spec.entry_price,
        account: spec.account,
        order_list_id: list_id,
        contingency_type: Some(ContingencyType::Oto),
        linked_order_ids: vec![stop_loss_order_client_id, take_profit_order_client_id],
        ..Default::default()
    };
    let stop_loss = OrderRequest {
        order_client_id: stop_loss_order_client_id,
        venue,
        symbol,
        side: exit_side,
        qty: spec.qty,
        order_type: OrderType::Stop,
        trigger_price: Some(spec.stop_loss),
        account: spec.account,
        reduce_only: true,
        parent_order_id: Some(entry_order_client_id),
        order_list_id: list_id,
        contingency_type: Some(ContingencyType::Oco),
        linked_order_ids: vec![take_profit_order_client_id],
        ..Default::default()
    };
    let take_profit = OrderRequest {
        order_client_id: take_profit_order_client_id,
        venue,
        symbol,
        side: exit_side,
        qty: spec.qty,
        order_type: OrderType::Limit,
        price: Some(spec.take_profit),
        account: spec.account,
        reduce_only: true,
        parent_order_id: Some(entry_order_client_id),
        order_list_id: list_id,
        contingency_type: Some(ContingencyType::Oco),
        linked_order_ids: vec![stop_loss_order_client_id],
        ..Default::default()
    };
    [entry, stop_loss, take_profit]
}

/// One leg of an [`OrderList`]: an order, and its links to the list's other legs BY INDEX.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderListLeg {
    /// +1 buy / -1 sell
    pub side: i32,
    pub qty: f64,
    pub order_type: OrderType,
    #[serde(default)]
    pub price: Option<f64>,
    #[serde(default)]
    pub trigger_price: Option<f64>,
    /// A trailing leg's distance ([`OrderType::Trailing`], its activation in `trigger_price` as a
    /// trailing order's is), `None` for every other kind. Additive: absent on the wire and in the
    /// journal when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail: Option<f64>,
    #[serde(default)]
    pub reduce_only: bool,
    #[serde(default)]
    pub time_in_force: TimeInForce,
    /// OTO: the EARLIER leg whose fill arms this one, held off the venue until then; `None` = the leg
    /// is live at once.
    #[serde(default)]
    pub parent: Option<usize>,
    /// How this leg's fill acts on [`Self::linked`]: `Oco` or `Ouo`, set exactly when `linked` is not
    /// empty (`Oto` is [`Self::parent`]'s link, never a sibling's).
    #[serde(default)]
    pub contingency: Option<ContingencyType>,
    /// The legs this leg's fill cancels (`Oco`) or reduces (`Ouo`). Each names this leg back with the
    /// same type, and none is its parent or its child.
    #[serde(default)]
    pub linked: Vec<usize>,
    /// The client's own order id for this leg, so a client that retries a list after an unclear reply
    /// places nothing twice (the runtime refuses a list naming an id it already holds). A list names
    /// every leg's id or none ([`OrderList::client_order_client_ids`]); `None` everywhere = the runtime mints
    /// them. Additive: absent on the wire and in the journal when `None`. A key of the core's table, written as its
    /// text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_client_id: Option<OrderIdKey>,
}

/// A group of linked orders on ONE symbol of ONE account (decision 0254: every leg of a group on one
/// account): an OCO pair, an OTO chain, an OUO group, a bracket, or a ladder ([`build_ladder`]).
/// RUST-NATIVE. [`build_order_list`] lowers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderList {
    /// As [`OrderBracket::venue`] and [`OrderBracket::symbol`].
    pub venue: crate::Venue,
    pub symbol: vike_marketdata::Symbol,
    pub legs: Vec<OrderListLeg>,
    /// As [`OrderBracket::account`], and carried onto every leg the same way.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
}

impl OrderList {
    /// The order ids the list's legs name ([`OrderListLeg::order_client_id`]), in leg order: `Ok(None)`
    /// when no leg names one (the runtime mints them), refused in words when only some do, or when one
    /// is empty or named twice (its text rendered by `sessions`, the table the keys are in).
    pub fn client_order_client_ids<S: OrderSessionsRender + ?Sized>(
        &self,
        sessions: &S,
    ) -> Result<Option<Vec<OrderIdKey>>, RefusalOrderList> {
        let named: Vec<OrderIdKey> = self.legs.iter().filter_map(|l| l.order_client_id).collect();
        if named.is_empty() {
            return Ok(None);
        }
        if named.len() != self.legs.len() {
            return Err(RefusalOrderList::SomeLegIdsNamed {
                named: named.len(),
                legs: self.legs.len(),
            });
        }
        if let Some(leg) = named.iter().position(|c| c.is_empty()) {
            return Err(RefusalOrderList::LegIdEmpty { leg });
        }
        if let Some((leg, c)) = named.iter().enumerate().find(|(i, c)| named[..*i].contains(c)) {
            return Err(RefusalOrderList::LegIdTwice { leg, order_client_id: sessions.render(*c) });
        }
        Ok(Some(named))
    }
}

/// Build an [`OrderList`] as one [`OrderRequest`] per leg, in leg order, filling the contingency
/// slots as [`build_bracket`] does: a leg's `linked_order_ids` are its children (the legs whose
/// `parent` it is), then its [`OrderListLeg::linked`] legs; its `contingency_type` is its
/// [`OrderListLeg::contingency`], or `Oto` for a leg with children and no link; the first leg's order client id is
/// the shared `order_list_id`. A list shaped as a bracket builds [`build_bracket`]'s requests
/// (`an_order_list_shaped_as_a_bracket_builds_the_bracket`).
///
/// STATELESS like [`build_bracket`]: the order client ids, one per leg, are MINTED BY THE RUNTIME, or are the
/// ones the legs name ([`OrderList::client_order_client_ids`]), which `order_client_ids` must then be. FALLIBLE: a list
/// whose links the contingency book cannot resolve, or whose legs name only some ids, is refused in
/// words before anything is built. The terms of each order are its own question
/// (`order_terms_refusal`, the venue's capability row), not this one's; a caller that only asks whether the list
/// builds judges no venue here. The ids are KEYS of `sessions`, the table the legs' keys are in, so they compare as
/// keys (the core thread parses nothing here). A caller that only asks whether the list builds asks
/// [`order_list_build_refusal`], which builds nothing.
pub fn build_order_list<S: OrderSessionsRender + ?Sized>(
    spec: &OrderList,
    order_client_ids: &[OrderIdKey],
    sessions: &S,
) -> Result<Vec<OrderRequest>, RefusalOrderList> {
    order_list_build_refusal(spec, order_client_ids, sessions)?;
    let legs = &spec.legs;
    let child_of = |child: usize, parent: usize| legs[child].parent == Some(parent);
    let list_id = Some(order_client_ids[0]);
    let (venue, symbol) = (spec.venue, spec.symbol);
    Ok(legs
        .iter()
        .enumerate()
        .map(|(i, leg)| {
            let children: Vec<usize> = (0..legs.len()).filter(|&c| child_of(c, i)).collect();
            OrderRequest {
                order_client_id: order_client_ids[i],
                venue,
                symbol,
                side: leg.side,
                qty: leg.qty,
                order_type: leg.order_type.clone(),
                price: leg.price,
                trigger_price: leg.trigger_price,
                trail: leg.trail,
                reduce_only: leg.reduce_only,
                time_in_force: leg.time_in_force,
                account: spec.account,
                parent_order_id: leg.parent.map(|p| order_client_ids[p]),
                order_list_id: list_id,
                contingency_type: leg
                    .contingency
                    .or((!children.is_empty()).then_some(ContingencyType::Oto)),
                linked_order_ids: children
                    .iter()
                    .chain(&leg.linked)
                    .map(|&j| order_client_ids[j])
                    .collect(),
                ..Default::default()
            }
        })
        .collect())
}

/// Why [`build_order_list`] refuses `spec` with these order client ids, or `Ok`: every check it makes, in its order,
/// and nothing built (no request, no heap), so a caller that only judges the list before its mint (the core's drain
/// and its lowering) pays no build it throws away.
///
/// How often: once per order list judged before its mint (twice per list a strategy places: the drain, then the
/// lowering), and inside each [`build_order_list`].
pub fn order_list_build_refusal<S: OrderSessionsRender + ?Sized>(
    spec: &OrderList,
    order_client_ids: &[OrderIdKey],
    sessions: &S,
) -> Result<(), RefusalOrderList> {
    let legs = &spec.legs;
    if legs.len() < 2 {
        return Err(RefusalOrderList::TooFewLegs { legs: legs.len() });
    }
    if order_client_ids.len() != legs.len() {
        return Err(RefusalOrderList::IdCount { ids: order_client_ids.len(), legs: legs.len() });
    }
    if spec.client_order_client_ids(sessions)?.is_some_and(|named| named != order_client_ids) {
        return Err(RefusalOrderList::NotTheNamedIds);
    }
    list_links_refusal(legs)
}

/// [`build_order_list`]'s check of the links its legs state, in leg order, the first that fails: a parent not
/// earlier, a link without its type, a link the book cannot resolve or not linked back, a leg linked to nothing.
/// Its own frame, so the check's nested walk keeps its registers whatever code lands beside the list's build.
///
/// How often: once per order list built (a bracket, an OCO, a ladder).
#[inline(never)]
fn list_links_refusal(legs: &[OrderListLeg]) -> Result<(), RefusalOrderList> {
    let child_of = |child: usize, parent: usize| legs[child].parent == Some(parent);
    let has_child = |i: usize| (0..legs.len()).any(|c| child_of(c, i));
    for (i, leg) in legs.iter().enumerate() {
        if leg.parent.is_some_and(|p| p >= i) {
            return Err(RefusalOrderList::ParentNotEarlier { leg: i });
        }
        match (leg.contingency, leg.linked.is_empty()) {
            (None, true) | (Some(ContingencyType::Oco | ContingencyType::Ouo), false) => {}
            _ => return Err(RefusalOrderList::LinkWithoutType { leg: i }),
        }
        for (n, &j) in leg.linked.iter().enumerate() {
            if j >= legs.len()
                || j == i
                || child_of(i, j)
                || child_of(j, i)
                || leg.linked[..n].contains(&j)
            {
                return Err(RefusalOrderList::CannotLink { leg: i, other: j });
            }
            if !legs[j].linked.contains(&i) || legs[j].contingency != leg.contingency {
                return Err(RefusalOrderList::NotLinkedBack { leg: j, other: i });
            }
        }
        if leg.parent.is_none() && leg.linked.is_empty() && !has_child(i) {
            return Err(RefusalOrderList::LinkedToNothing { leg: i });
        }
    }
    Ok(())
}

/// One partial take-profit of a [`LadderSpec`]: a limit exit of `qty` at `price`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LadderTarget {
    pub price: f64,
    pub qty: f64,
}

/// A bracket ladder: an entry, ONE protective stop for its whole size, and N partial take-profits.
/// RUST-NATIVE. [`build_ladder`] lowers it to the [`OrderList`] it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LadderSpec {
    /// As [`OrderBracket::venue`] and [`OrderBracket::symbol`].
    pub venue: crate::Venue,
    pub symbol: vike_marketdata::Symbol,
    /// entry side: +1 long / -1 short (every exit is the opposite side, reduce-only)
    pub side: i32,
    /// the entry's size, and the stop's
    pub qty: f64,
    /// entry order: `None` = market entry, `Some(px)` = limit entry
    pub entry_price: Option<f64>,
    /// the stop's trigger price
    pub stop_loss: f64,
    /// the partial take-profits, one or more, whose sizes sum to no more than `qty`
    pub targets: Vec<LadderTarget>,
    /// As [`OrderBracket::account`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
}

/// The [`OrderList`] a [`LadderSpec`] is: leg 0 the entry, the OTO parent of every exit; leg 1 the
/// stop for the whole size; legs 2.. the targets in order. The stop and each target are linked OUO, so
/// a target's fill shrinks the stop by what it filled and the stop's fill shrinks every target by its
/// own; targets are not linked to one another. STATELESS: it builds no request, so it mints no id
/// ([`build_order_list`] takes the runtime's). Refused in words: no target, a target size that is not a
/// finite number above zero, targets that sum past the entry's size.
pub fn build_ladder(spec: &LadderSpec) -> Result<OrderList, RefusalOrderList> {
    if spec.targets.is_empty() {
        return Err(RefusalOrderList::LadderNoTarget);
    }
    if let Some((target, t)) =
        spec.targets.iter().enumerate().find(|(_, t)| !(t.qty.is_finite() && t.qty > 0.0))
    {
        return Err(RefusalOrderList::LadderTargetSize { target, qty: t.qty });
    }
    let total: f64 = spec.targets.iter().map(|t| t.qty).sum();
    // relative slack: target sizes that add up to the entry's in decimals carry a float residue
    if total > spec.qty * (1.0 + 1e-9) {
        return Err(RefusalOrderList::LadderTargetsPastEntry { total, qty: spec.qty });
    }
    let exit = |order_type, price, trigger_price, qty, linked| OrderListLeg {
        side: -spec.side,
        qty,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only: true,
        time_in_force: TimeInForce::default(),
        parent: Some(0),
        contingency: Some(ContingencyType::Ouo),
        linked,
        order_client_id: None,
    };
    let mut legs = vec![
        OrderListLeg {
            side: spec.side,
            qty: spec.qty,
            order_type: if spec.entry_price.is_some() {
                OrderType::Limit
            } else {
                OrderType::Market
            },
            price: spec.entry_price,
            trigger_price: None,
            trail: None,
            reduce_only: false,
            time_in_force: TimeInForce::default(),
            parent: None,
            contingency: None,
            linked: Vec::new(),
            order_client_id: None,
        },
        exit(
            OrderType::Stop,
            None,
            Some(spec.stop_loss),
            spec.qty,
            (2..spec.targets.len() + 2).collect(),
        ),
    ];
    legs.extend(
        spec.targets.iter().map(|t| exit(OrderType::Limit, Some(t.price), None, t.qty, vec![1])),
    );
    Ok(OrderList { venue: spec.venue, symbol: spec.symbol, legs, account: spec.account })
}

/// The per-leg crossing law of a combo priced by its legs ([`OrderComboLeg::limit`]; LEAN's
/// `ComboLegLimitFill`), the ONE law the simulator and the paper book share: `Some(prices)`, one per
/// leg in leg order, when EVERY leg crosses its own limit at the same moment, `None` otherwise (all or
/// nothing). `px(symbol, want_ask)` is [`combo_net_from_legs`]'s: the ASK of a leg the combo buys
/// (`side × ratio > 0`), which crosses at or below its limit, the BID of a leg it sells, which crosses
/// at or above it. A leg fills at that price, at or better than its limit (a marketable limit's touch).
/// A leg with no limit, a side that is not ±1, or a price or limit that is not finite crosses nothing.
pub fn combo_legs_cross(
    side: i32,
    legs: &[OrderComboLeg],
    px: impl Fn(vike_marketdata::Symbol, bool) -> f64,
) -> Option<Vec<f64>> {
    if legs.is_empty() || (side != 1 && side != -1) {
        return None;
    }
    legs.iter()
        .map(|leg| {
            let limit = leg.limit.filter(|l| l.is_finite())?;
            let buys = leg.side(side) > 0;
            let p = px(leg.symbol, buys);
            let crosses = if buys { p <= limit } else { p >= limit };
            (p.is_finite() && crosses).then_some(p)
        })
        .collect()
}

/// An instruction to EXERCISE `qty` contracts of a held option (`symbol`) on ONE account of `venue`
/// (decision 0254): not an order, so it has no price, no lifetime and no order id. RUST-NATIVE. The
/// simulator exercises an American option whose underlying the run carries; every venue refuses one
/// by name (decision 0234 keeps IBKR's option design closed, deribit's options are European and
/// exercise themselves at expiry, alpaca is deferred). [`ExerciseSpec::validate`] holds its terms.
///
/// ⚠ `deny_unknown_fields`: a term added later (IB's `exerciseAction` lapse, an override) is REFUSED
/// by a build that does not know it, never dropped so the option is exercised without it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExerciseSpec {
    /// As [`OrderBracket::venue`].
    pub venue: crate::Venue,
    /// the option's instrument, as [`OrderBracket::symbol`]
    pub symbol: vike_marketdata::Symbol,
    /// contracts to exercise, finite and above zero (whether the account holds that many long is
    /// the book's question)
    pub qty: f64,
    /// As [`OrderBracket::account`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
}

impl ExerciseSpec {
    /// Why this exercise cannot be asked for at all: no option named, or a quantity that is not a finite number above
    /// zero. Whether the account holds the option, and whether its venue or the simulator exercises one, is the
    /// asker's question.
    pub fn validate(&self) -> Result<(), RefusalOrderExercise> {
        if self.symbol.is_empty() {
            return Err(RefusalOrderExercise::NoOption);
        }
        if !(self.qty.is_finite() && self.qty > 0.0) {
            return Err(RefusalOrderExercise::BadQuantity { qty: self.qty, symbol: self.symbol });
        }
        Ok(())
    }
}

vike_errors::error_enum! {
    /// Why an option exercise is refused before any venue is asked, nothing sent: its own terms
    /// ([`ExerciseSpec::validate`]), or a venue off the roster, which nothing exercises an option on.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalOrderExercise with ids RefusalOrderExerciseId {
        /// It names no option.
        NoOption => outcome NotSent, "order.exercise.no_option":
            "an exercise names the option it exercises; this one names none",
        /// Its quantity is not a finite number above zero.
        BadQuantity { qty: f64, symbol: vike_marketdata::Symbol } => outcome NotSent, "order.exercise.bad_quantity":
            "an exercise of {qty} contracts of {symbol}: the quantity is not a finite number above zero",
        /// Its venue is no roster venue.
        NoRosterVenue { venue: crate::Venue } => outcome NotSent, "order.exercise.no_roster_venue":
            "{venue} is no roster venue, and nothing exercises an option there",
    }
}

#[path = "order_tests.rs"]
#[cfg(test)]
mod order_tests;
