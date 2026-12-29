//! The pipe between a tradehub and ONE sandboxed strategy process (plan 2b §4, decision 0273's table):
//! the messages, their codec, and the two halves that must agree about a broker READ, kept in one file
//! so they cannot drift apart: [`ViewRow::of`] asks the core's own `LiveBroker` what a hook would read,
//! and [`ViewBroker`] answers the strategy file from those answers inside the child.
//!
//! - **Open.** [`ToChild::Open`] is answered by [`FromChild::Opened`] (what the core asks a strategy
//!   synchronously at mount: `symbols`, `inputs`, `warmup`) or [`FromChild::Refused`]. A child opened in a
//!   dead one's place ([`Open::retell`]) hears the CURRENT trading status of each route in the first view it
//!   gets, before that event's hook (decision 0305): every [`ViewRow`] carries its route's status, so the
//!   read is current on every event and a restart never leaves it stale.
//! - **Events.** [`ToChild::Event`] is one hook call the core made on the proxy, with its `view`; it is
//!   answered by [`FromChild::Reply`] (the [`BrokerCall`]s the hook made, in order) with the same `seq`.
//!   ONE event is in flight per mount. A new bar is appended to the history the child already holds,
//!   never re-sent ([`SeriesDelta`]): a bar history by its row's place in the universe, an input by its declared
//!   place.
//! - **Names, once** (decision 0321). Each name (a symbol, an account's label) crosses once per child, as a new entry
//!   of [`Event::names`], the first time the supervisor sends it ([`SentNames`]): decided at SEND time against what
//!   that child holds, so a conflated event loses none and a restarted child is told every one again. Every hook
//!   after carries numbers: a row is its place, the universe is [`View::universe`] (sent when it changed), a status's
//!   route is [`PipeStatus`]'s two numbers, a hook's own symbol is [`Event::symbol`], a series' bars name theirs in
//!   [`SeriesDelta::symbol`] (one for all, the common case) or [`SeriesDelta::symbols`], a reference venue is its code. The child puts each back ([`ViewBroker::receive`]); an
//!   index past its table is refused in words, so the child stops and the supervisor restarts it from nothing.
//! - **State.** [`FromChild::State`] carries the strategy's `save_state` and `params` when they changed,
//!   at most every [`STATE_REFRESH`] and after a re-tune, AFTER the reply it follows (never in its way):
//!   the proxy answers the core's `save_state`/`params` from that cache, so the fold never waits. The
//!   state crosses as the BYTES the strategy encoded (`vike_model::StrategyState`, msgpack with field
//!   names, decision 0296's ABI 15), compared as bytes, checked once as msgpack where it arrives, and saved
//!   to the sidecar as they are: nothing parses it on the way.
//! - **Order ids** (decision 0313). The child MINTS each order's `OrderStrategyId`, because a placing verb
//!   answers it at the call and the core is a pipe away: [`ViewBroker`] holds the mount's counter, mirrored,
//!   for the child's whole life, and raises it above [`Open::order_ids_floor`] and each
//!   [`Event::order_ids_floor`] (the highest id the mount has used or spent: the core mints too, a
//!   rebalance's children and a restored order's id). Each placing [`BrokerCall`] carries its id, and the
//!   core's replay ([`apply_reply`]) lines its own counter up with it (`OrderStrategyIds::next_is`), so the
//!   order is filed under the very id the strategy holds. A reply whose first id the mount has used is
//!   applied NOT AT ALL: a protocol fault, in words ("order id N is not new for this mount").
//!
//! **The codec is the child pipe's** (`vike_hub_protocol::child_pipe`, which the sandboxed BACKTEST's pipe
//! speaks too): msgpack, not the node wire's JSON (the pipe carries NaN by design: a declared mount's
//! `average_price` row is NaN, a buggy strategy's price is refused by the drain in words), in the node
//! wire's frame, POSITIONAL (a struct is an array of its fields, no names: under half the bytes of a quote,
//! a trade, a bar, an order event or a reply, two thirds to four fifths of a book, whose levels are numbers
//! either way; `measure_the_pipe_per_event`) behind the one same-build handshake: each side's FIRST frame
//! is its build (the binary's `vike_buildinfo::summary`, handed in as a parameter: `RemoteSpec::build` on
//! the tradehub's side, `serve`'s `identity` on the child's, because a library links no `vike-buildinfo`)
//! and each refuses another build in words before it reads a message. A payload whose type leaves a field out
//! before its last one when it is at its default (`skip_serializing_if`: the maker's optional sub-bags in
//! `SpreadMakerParams`, the mount facts' absent symbol, venue or interval)
//! crosses as a NAMED island (`vike_hub_protocol::child_pipe::named`), whose later fields would otherwise
//! read into the wrong slots; one left out at the END reads back as its `#[serde(default)]` (`Forecast`'s
//! confidence, [`Event::names`]). `every_message_crosses_positional_as_it_crosses_named` holds the list.
//!
//! **Numbers, not words** (the owner's rule of 2026-12-02): every variant of ours crosses as its index, every payload's
//! symbol as its index of the child's table, a cause or a denial as its code (`codes`, the private child module
//! whose doc gives the rule); text crosses only as a person's, a strategy's or a setting's words, a name told once,
//! and the build. `every_text_on_the_sandbox_pipe_is_pinned` holds what is left.
//!
//! **The intents are verb calls, replayed onto the core's own `LiveBroker`.** The child's broker records
//! each `OrderBroker` write it is asked for ([`BrokerCall`]); the core replays them through the
//! same trait onto a `LiveBroker` it builds for the mount, so the buffering code is the core's own, then
//! drains it. ⚠ [`ViewBroker`] overrides exactly the write verbs `LiveBroker` overrides (`place`,
//! `place_group`, `modify`, `cancel`, `deny`, `rebalance`, `publish_forecast`) and leaves every other default to
//! the trait, which funnels into `place` on both sides: a verb `LiveBroker` starts overriding must be
//! overridden here too, or the child would buffer what the default buffers instead. One verb is overridden here
//! AHEAD of `LiveBroker`: `place_on_terms`, which crosses whole so the core's verb judges the terms; until
//! `LiveBroker` works them, its default answers exactly what the child's would (plain terms a `place`, any other a
//! `deny` by name).

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vike_core::LiveBroker;
use vike_marketdata::{Bar, L2Book, PerpMetric, Symbol, TickQuote, TickTrade, WordHash};
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::{
    ContractValue, FeedStatus, Fill, FlowToxicity, Grid, InputId, MarketDayKind, OrderBroker,
    OrderEvent, OrderListLeg, OrderPlacement, OrderStrategyId, OrderStrategyIds, OrderTerms,
    RebalanceOptions, StrategyParams, StrategyState, StreamDelay, SymbolId, SymbolIds, TickMark,
    TradeClosedRow, TradingStatus, Venue,
};

mod codes;
mod fixed;

pub use fixed::{
    decode_from_child, decode_to_child, event_frame, read_from_child, read_to_child, reply_frame,
    write_event, write_reply,
};

/// The most one frame from the child may declare (every frame the host reads off it, fixed or msgpack, goes through
/// [`read_from_child`], which reads with `vike_hub_protocol::child_pipe::read_body_capped`: refused over it before
/// anything is allocated, and allocated only as its bytes arrive): 16 MiB. The child runs a user's code, and the
/// pipe's own ceiling (`vike_hub_protocol::frame::MAX_FRAME_LEN`, 64 MiB, a hub ANSWER's) let four bytes make this
/// order-signing process allocate 64 MiB a mount. The largest frame a child sends legitimately is a state
/// ([`FromChild::State`], and its [`FromChild::Opened`]): the largest the CI box ever saved is 82,471 bytes (a JSON
/// sidecar of 2026-11-19; today's msgpack one is 300), so this is 200 times that, room for a strategy that keeps a
/// long history in its state. A frame over it is garbage (the module root's failure table).
pub const CHILD_MAX_FRAME_LEN: u32 = 16 << 20;

/// How often, at most, the child sends its strategy's `save_state` / `params` (when they changed):
/// the staleness of the proxy's cache, which a restart of the CHILD reloads (a restart of the tradehub
/// reads the sidecar the core wrote from that cache).
pub const STATE_REFRESH: Duration = Duration::from_secs(1);

/// What the tradehub sends the child. Written by hand, each variant as its index (`codes`).
#[derive(Debug, Deserialize)]
pub enum ToChild {
    /// The first message, once per child.
    Open(Box<Open>),
    /// One hook call.
    Event(Box<Event>),
}

/// Open the strategy: build it from its params and hand it its durable state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Open {
    /// The strategy file, as its folder names it (for the child's own words).
    pub file: String,
    /// The mount's params as TOML TEXT, the form the C-ABI takes
    /// (`vike_rust_strategy::host::StrategyFileHost::new`).
    pub params: String,
    /// The mount FACTS (`vike_model::params::MountFacts`, the strategy file interface 9): the symbol, venue
    /// and interval it runs on, and the tick size and commission rates a maker reads; handed to the file beside
    /// the params. A NAMED island: an absent symbol, venue or interval is left out.
    #[serde(with = "vike_hub_protocol::child_pipe::named")]
    pub facts: vike_model::params::MountFacts,
    /// The state to `load_state` before the first hook: a restarted child's last cached state (the very
    /// bytes the strategy encoded), `None` on a fresh mount (the core then forwards the sidecar's through
    /// [`Hook::LoadState`]).
    pub state: Option<StrategyState>,
    /// **Re-tell the trading status** (decision 0305): `true` for a child opened in place of one that died
    /// (a restart, a re-arm), which heard none of what the dead one heard. Before the first hook that carries
    /// a view, the child calls `on_trading_status` once per route among that view's rows, with the CURRENT
    /// status, but for the route of a hook that is itself one (`serve`), which tells its own. `false` for a
    /// first open: the core's own start delivery is queued.
    pub retell: bool,
    /// The highest order id the mount has used or spent (decision 0313): the core's last mint as the parent
    /// last read it, and every id a reply named, applied or not. The child mints above it, so a restarted
    /// child never hands out an id twice. `None` before the mount's first order. LAST: positional.
    pub order_ids_floor: Option<OrderStrategyId>,
}

/// One hook call the core made on the mount's proxy.
#[derive(Debug, Serialize, Deserialize)]
pub struct Event {
    pub sequence: u64,
    pub hook: Hook,
    /// The broker's read side at the call; `None` for [`Hook::LoadState`], which has no broker.
    pub view: Option<View>,
    /// [`Open::order_ids_floor`] as it stands when the event is SENT: the core mints between hooks too (a
    /// rebalance's children), so the child raises its counter above it before the hook.
    pub order_ids_floor: Option<OrderStrategyId>,
    /// The hook payload's own symbol (a bar's, a tick's, a mark's, a reference quote's, a fill's) as an index of the
    /// child's table, its field not written (`codes`); `None` for a hook with none, or an empty one.
    pub symbol: Option<u32>,
    /// The names this child is told for the first time, in its table's order ([`SentNames`]). Each crosses as its text
    /// and is interned once, where it arrives. LAST, and left out while empty, which is almost every hook
    /// (`vike_hub_protocol::child_pipe`'s module doc: a field left out at the END reads back as its default).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<Symbol>,
}

/// The hook and its payload: one variant per `vike_model::Strategy` hook that takes a broker, plus
/// `load_state`. Written by hand, each variant as its index and each payload's symbol left out (`codes`).
#[derive(Debug, Clone, Deserialize)]
pub enum Hook {
    Start,
    Stop,
    Bar(Bar),
    TickQuote(TickQuote),
    TickTrade(TickTrade),
    /// Shared with the core's book lane (`vike_core::LiveBroker::shared_l2_book`), so the fold thread copies no level;
    /// it crosses as the bare book (`codes` writes it, `shared_book` reads it).
    OrderBook(#[serde(deserialize_with = "shared_book")] Arc<L2Book>),
    Fill(#[serde(deserialize_with = "codes::read_fill")] Fill),
    FeedStatus(FeedStatus),
    /// The account's right to trade (decision 0305).
    TradingStatus(PipeStatus),
    Mark(#[serde(deserialize_with = "codes::read_mark")] TickMark),
    /// The venue crosses as its code ([`Venue::code`], decision 0321), never its word.
    ReferenceQuote {
        #[serde(deserialize_with = "venue_code")]
        venue: Venue,
        quote: TickQuote,
    },
    Flow(FlowToxicity),
    OrderEvent(#[serde(deserialize_with = "codes::read_order_event")] OrderEvent),
    ParamsUpdated(
        #[serde(deserialize_with = "vike_hub_protocol::child_pipe::named::deserialize")]
        Box<StrategyParams>,
    ),
    /// The state the core loads (its sidecar's bytes, handed on as they are).
    LoadState(StrategyState),
    /// The basket's step (`Strategy::on_bar_step`), its bars copied.
    BarStep(Box<BarStepCopy>),
    /// An account rule's cut of an order (`Strategy::on_order_resized`, sdk-17): its id, the size asked and the size
    /// sent.
    OrderResized {
        order: OrderStrategyId,
        asked: f64,
        sent: f64,
    },
    /// A live mount's WARM bar (decision 0195's item 9; `vike_core::LiveBroker::warming_up`), its view the bar's as of
    /// its close: the child runs `on_bar`, hears each order it placed `Denied` with the denial `warming-up` (`serve`'s
    /// `deny_warm_calls`), and replies with every call it made, which the supervisor spends the ids of and applies
    /// none of. Positional msgpack, not the fixed layout: a mount's warm bars cross once. LAST: every older variant
    /// keeps its tag.
    BarWarm(Bar),
}

/// A `vike_model::BarStep` as it crosses the pipe: the step's bars copied by slot (`None` a slot with no bar), the
/// symbols that joined and left by their ids' numbers (`SymbolId::get`: a `SymbolId` has no serde).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarStepCopy {
    pub timestamp: i64,
    pub bars: Vec<Option<Bar>>,
    pub joined: Vec<u32>,
    pub left: Vec<u32>,
    /// Each slot's bar's symbol as an index of the child's table, one per slot, the bar's own field crossing empty
    /// ([`SentNames::hook`]); empty in process ([`Self::of`]), the symbols still in the bars. LAST: positional.
    pub symbols: Vec<Option<u32>>,
}

impl BarStepCopy {
    /// `step`, copied for the pipe.
    #[must_use]
    pub fn of(step: &vike_model::BarStep<'_>) -> Self {
        BarStepCopy {
            timestamp: step.timestamp,
            bars: step.bars.iter().map(|b| b.cloned()).collect(),
            joined: step.joined.iter().map(|s| s.get()).collect(),
            left: step.left.iter().map(|s| s.get()).collect(),
            symbols: Vec::new(),
        }
    }
}

/// [`Hook::OrderBook`]'s shared book, read as the bare `L2Book` it always crossed as (`codes` writes it from the shared
/// book). By hand rather than serde's `rc` feature, which would reach every derive in the tree.
fn shared_book<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Arc<L2Book>, D::Error> {
    L2Book::deserialize(deserializer).map(Arc::new)
}

/// [`Hook::ReferenceQuote`]'s venue from its [`Venue::code`] (decision 0321; `codes` writes it). A code no venue of
/// this build holds is refused, which one build's two ends never send.
fn venue_code<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Venue, D::Error> {
    let code = u8::deserialize(deserializer)?;
    Venue::from_code(code).ok_or_else(|| {
        serde::de::Error::invalid_value(
            serde::de::Unexpected::Unsigned(code.into()),
            &"a venue code this build holds",
        )
    })
}

/// [`ViewRow::market_day`] as its [`MarketDayKind::code`], as [`venue_code`] carries a venue: every row of every hook
/// carries one, and its variant's NAME cost the `sandbox-hook` F0 row ~280 instructions a row a hook (a string written,
/// checked as UTF-8 and matched). A code no kind of this build holds is refused, which one build's two ends never send.
mod market_day_code {
    use serde::{Deserialize, Deserializer, Serializer, de};
    use vike_model::MarketDayKind;

    pub(super) fn serialize<S: Serializer>(
        kind: &MarketDayKind,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(kind.code())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<MarketDayKind, D::Error> {
        let code = u8::deserialize(deserializer)?;
        MarketDayKind::from_code(code).ok_or_else(|| {
            de::Error::invalid_value(
                de::Unexpected::Unsigned(code.into()),
                &"a market day code this build holds",
            )
        })
    }
}

impl Hook {
    /// The hook's name, for the reason a missed deadline is reported in.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Hook::Start => "on_start",
            Hook::Stop => "on_stop",
            Hook::Bar(_) | Hook::BarWarm(_) => "on_bar",
            Hook::TickQuote(_) => "on_tick_quote",
            Hook::TickTrade(_) => "on_tick_trade",
            Hook::OrderBook(_) => "on_l2_book",
            Hook::Fill(_) => "on_fill",
            Hook::FeedStatus(_) => "on_feed_status",
            Hook::TradingStatus(_) => "on_trading_status",
            Hook::Mark(_) => "on_tick_mark",
            Hook::ReferenceQuote { .. } => "on_tick_quote_reference",
            Hook::Flow(_) => "on_flow_toxicity",
            Hook::OrderEvent(_) => "on_order_event",
            Hook::ParamsUpdated(_) => "on_strategy_params",
            Hook::LoadState(_) => "load_state",
            Hook::BarStep(_) => "on_bar_step",
            Hook::OrderResized { .. } => "on_order_resized",
        }
    }

    /// Whether the hook must reach a restarted child (an order's end, a fill, a re-tune, a state, a
    /// feed's death, the account's right to trade): the hooks a restart re-delivers and a full queue never
    /// drops.
    #[must_use]
    pub fn is_lossless(&self) -> bool {
        matches!(
            self,
            Hook::Fill(_)
                | Hook::OrderEvent(_)
                | Hook::OrderResized { .. }
                | Hook::ParamsUpdated(_)
                | Hook::LoadState(_)
                | Hook::FeedStatus(_)
                | Hook::TradingStatus(_)
                | Hook::Start
                | Hook::Stop
        )
    }

    /// The payload's own symbol taken out, its field left empty: `None` for a hook with none, or an empty one.
    fn take_symbol(&mut self) -> Option<Symbol> {
        let field = match self {
            Hook::Bar(bar) => return bar.symbol.take(),
            Hook::BarWarm(bar) => return Self::warm_symbol(bar).take(),
            Hook::TickQuote(quote) | Hook::ReferenceQuote { quote, .. } => &mut quote.symbol,
            Hook::TickTrade(trade) => &mut trade.symbol,
            Hook::Mark(mark) => &mut mark.symbol,
            Hook::Fill(fill) => &mut fill.symbol,
            _ => return None,
        };
        Some(std::mem::take(field)).filter(|symbol| !symbol.is_empty())
    }

    /// Put back the symbol [`Self::take_symbol`] took.
    fn put_symbol(&mut self, symbol: Symbol) {
        match self {
            Hook::Bar(bar) => bar.symbol = Some(symbol),
            Hook::BarWarm(bar) => *Self::warm_symbol(bar) = Some(symbol),
            Hook::TickQuote(quote) | Hook::ReferenceQuote { quote, .. } => quote.symbol = symbol,
            Hook::TickTrade(trade) => trade.symbol = symbol,
            Hook::Mark(mark) => mark.symbol = symbol,
            Hook::Fill(fill) => fill.symbol = symbol,
            _ => {}
        }
    }

    /// A warm bar's symbol field, in its own arm and out of line: an or-pattern with [`Hook::Bar`] shares one block,
    /// so the compiler no longer knows a bar is a bar after it and [`ViewBroker::receive`] runs its second match for
    /// every bar hook (F0's `sandbox-hook` rows, +6 instructions a hook).
    /// How often: once a warm bar, a mount's history at its start.
    #[cold]
    #[inline(never)]
    fn warm_symbol(bar: &mut Bar) -> &mut Option<Symbol> {
        &mut bar.symbol
    }
}

/// The `LiveBroker` read side of one hook call, as the core answered it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct View {
    /// One row per id of the mount's universe (`OrderBroker::symbols`, the own one at least): `[k]` is what a read
    /// of id `k` answers, `[0]` the mount's own, then each declared leg. An id past the rows is a symbol the mount
    /// does not trade. With [`Self::places`], only the rows that changed.
    pub rows: Vec<ViewRow>,
    /// `None`: [`Self::rows`] is every row, which the child takes whole. `Some`: the place of each row in
    /// [`Self::rows`], the rows that changed since the last view this child was sent, every other row as it holds it
    /// ([`SentRows`]): what the supervisor sends but on a child's first view and after a rebuilt universe.
    pub places: Option<Vec<u32>>,
    /// This view's number among the views this child was sent (1 its first): a change of rows ([`Self::places`]) is
    /// taken only by a child that holds view `seq - 1`, so a missed change is refused, never folded in wrong. A whole
    /// view is taken at any number (`0` for one built by hand).
    pub seq: u32,
    pub equity: f64,
    pub index: usize,
    pub now: i64,
    /// The closed-bar history each id reads (`OrderBroker::bars`), as a change to what the child holds, by the id's
    /// place.
    pub bars: Vec<SeriesDelta>,
    /// The as-of bars of each declared input, as a change to what the child holds, by its declared place
    /// (`InputId::get`, its place in [`Opened::inputs`]).
    pub inputs: Vec<SeriesDelta>,
    /// The closed-trade ledger from row `closed_from` on (the rows before it the child holds), each row's symbol not
    /// written (`codes`): its index rides [`Self::closed_symbols`].
    pub closed_from: usize,
    #[serde(serialize_with = "codes::coded", deserialize_with = "codes::read_closed")]
    pub closed: Vec<TradeClosedRow>,
    /// Each row of [`Self::closed`]'s symbol as an index of the child's table, one per row (decision 0321).
    pub closed_symbols: Vec<u32>,
    /// The mount-wide status (`OrderBroker::trading_status(None)`, decision 0305): every route folded with the
    /// budget latch, what every order of the mount is judged against.
    pub trading_status: PipeStatus,
    /// The mount's leverage ceiling (`OrderBroker::leverage_ceiling`, sdk-7), read only.
    pub leverage_ceiling: vike_model::LeverageCeiling,
    /// The universe (`vike_core::MountUniverse::keys`, decision 0318), each id's name as an index of the child's
    /// table in `SymbolId` order: sent when it differs from what the child holds (its first view, a rebuilt
    /// universe, whose series are then each sent whole), `None` on every other hook.
    pub universe: Option<Vec<u32>>,
    /// The perp-metrics rows each declared perp-metrics input has seen (`vike_core::InputsAt::perp_metrics`, decision
    /// 0328), as a change to what the child holds, by its declared place, and those of each universe symbol's own perp
    /// under the short form `perp_metrics` (`vike_core::InputsAt::perp_metrics_of`, [`PerpMetricDelta::of_symbol`]), by
    /// its id. LAST: positional, and left out while empty
    /// (`vike_hub_protocol::child_pipe`'s module doc: a field left out at the END reads back as its default), which
    /// is every hook of a mount with no such input: an empty list written and read cost the `sandbox-hook` F0 row
    /// ~185 instructions a hook.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub perp_metrics: Vec<PerpMetricDelta>,
}

/// A change to the perp-metrics rows the child holds at declared input place `place` (or, [`Self::of_symbol`], at
/// universe id `place`): drop what it holds from `from` on, then append `rows` (the core may replace a tail it holds, so
/// a change need not start at the end).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerpMetricDelta {
    pub place: u32,
    /// Whether `place` is a universe id (`vike_model::SymbolId`, the short form's series of that symbol's own perp,
    /// `OrderBroker::perp_metrics_of`) rather than a declared input's place (`vike_model::InputId`).
    pub of_symbol: bool,
    pub from: usize,
    pub rows: Vec<PerpMetric>,
}

impl PerpMetricDelta {
    /// The change that brings a child holding `sent` to `now` at `place` (an input's, or a universe id's when
    /// `of_symbol`), or `None` when it holds `now`: from the first row where they differ.
    #[must_use]
    pub fn between(
        (place, of_symbol): (u32, bool),
        sent: &[PerpMetric],
        now: &[PerpMetric],
    ) -> Option<PerpMetricDelta> {
        let from =
            sent.iter().zip(now).position(|(a, b)| a != b).unwrap_or(sent.len().min(now.len()));
        (from < now.len() || sent.len() != now.len()).then(|| PerpMetricDelta {
            place,
            of_symbol,
            from,
            rows: now[from..].to_vec(),
        })
    }
}

/// What a hook reads about ONE symbol, as the core's `LiveBroker` answered it. Its place in [`View::rows`] is its
/// id, so it carries no name.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViewRow {
    pub position: f64,
    pub price: f64,
    pub average_price: f64,
    /// Its variant by index (`codes`).
    #[serde(serialize_with = "codes::coded")]
    pub data_delay: Option<StreamDelay>,
    pub grid: Option<Grid>,
    /// Its kind by index (`codes`).
    #[serde(serialize_with = "codes::coded")]
    pub contract_value: Option<ContractValue>,
    /// The trading day the symbol's market keeps (decision 0329), what `OrderBroker::market_day` answers; it crosses
    /// as its code ([`market_day_code`]).
    #[serde(with = "market_day_code")]
    pub market_day: MarketDayKind,
    /// The status of the account (route) the symbol trades on (decision 0305). LAST: positional.
    pub trading_status: PipeStatus,
}

impl ViewRow {
    /// The row of id `symbol`, read through `broker`'s own answers (the core's `LiveBroker`), so the child reads
    /// exactly what an in-process hook would.
    pub fn of<B: OrderBroker>(broker: &B, symbol: SymbolId) -> ViewRow {
        ViewRow {
            position: OrderBroker::position(broker, symbol),
            price: broker.price(symbol),
            average_price: broker.average_price(symbol),
            data_delay: broker.data_delay(symbol),
            grid: broker.instrument_grid(symbol),
            contract_value: broker.contract_value(symbol),
            market_day: broker.market_day(symbol),
            trading_status: PipeStatus::of(broker.trading_status(Some(symbol))),
        }
    }
}

/// A [`TradingStatus`] as the pipe carries it (decision 0321): the status with no route, and the route as two numbers
/// beside it, `route_venue` its venue's [`Venue::code`] (`0`: no route) and `route_label` `0` for the venue's default
/// account, `k + 1` for name `k` of the child's table. [`Self::of`] is the in-process form (the route inside, both
/// numbers `0`), which [`SentNames::status`] numbers on the way out and [`ViewBroker`] puts back on the way in. The
/// status crosses as numbers (`codes`); its own serde (the observe wire's bytes) is untouched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipeStatus {
    #[serde(serialize_with = "codes::coded", deserialize_with = "codes::read_status")]
    pub status: TradingStatus,
    pub route_venue: u8,
    pub route_label: u32,
}

impl PipeStatus {
    /// `status` in process: its route inside it.
    #[must_use]
    pub const fn of(status: TradingStatus) -> PipeStatus {
        PipeStatus { status, route_venue: 0, route_label: 0 }
    }
}

/// The supervisor's side of what ONE child holds of the view's rows: each row as last sent (statuses numbered), and the
/// number of the last view sent ([`View::seq`]). A restarted child gets a fresh one, so its first view carries every
/// row. A row is sent again only when it changed: a hook re-sent every row of the universe, most of them as they were.
#[derive(Debug, Default)]
pub struct SentRows {
    held: Vec<ViewRow>,
    views: u32,
}

impl SentRows {
    /// `rows`, every row of the view being built (statuses numbered), as the view carries them, with the view's
    /// number: the rows that changed and their places ([`View::places`]), or every row when the child holds another
    /// count of them (its first view, a rebuilt universe).
    pub fn rows(&mut self, rows: Vec<ViewRow>) -> (Vec<ViewRow>, Option<Vec<u32>>, u32) {
        self.views = self.views.wrapping_add(1);
        if rows.len() != self.held.len() {
            self.held.clone_from(&rows);
            return (rows, None, self.views);
        }
        let (mut changed, mut places) = (Vec::new(), Vec::new());
        for (place, (held, now)) in (0u32..).zip(self.held.iter_mut().zip(rows)) {
            if !same_row(held, &now) {
                *held = now;
                changed.push(now);
                places.push(place);
            }
        }
        (changed, Some(places), self.views)
    }
}

/// Whether `a` and `b` read alike, bit for bit: a row whose average price is NaN (a declared mount's) is not sent again
/// on every hook for being unequal to itself.
fn same_row(a: &ViewRow, b: &ViewRow) -> bool {
    let bits = |r: &ViewRow| (r.position.to_bits(), r.price.to_bits(), r.average_price.to_bits());
    let rest = |r: &ViewRow| ViewRow { position: 0.0, price: 0.0, average_price: 0.0, ..*r };
    bits(a) == bits(b) && rest(a) == rest(b)
}

/// The supervisor's side of ONE child's name table (decision 0321): each name sent to that child so far, found by its
/// handle (the stored hash, no text read), with its index; and those numbered since the last event was built, which
/// that event tells ([`Event::names`]). A restarted child gets a fresh one, so it is told every name again.
#[derive(Debug, Default)]
pub struct SentNames {
    held: HashMap<Symbol, u32, BuildHasherDefault<WordHash>>,
    fresh: Vec<Symbol>,
}

/// How many names one child's table is expected to stay under: the core sends a mount its universe, its routes'
/// labels and its series' symbols, so a table past it is a leak. Asserted in a debug build, never refused (Q9).
const NAMES_EXPECTED: u32 = 4096;

impl SentNames {
    /// The index of `name` in the child's table: numbered now when it is new, and told with the event being built.
    pub fn number(&mut self, name: Symbol) -> u32 {
        let next = u32::try_from(self.held.len()).unwrap_or(u32::MAX);
        let fresh = &mut self.fresh;
        *self.held.entry(name).or_insert_with(|| {
            debug_assert!(next < NAMES_EXPECTED, "a child's name table passed {NAMES_EXPECTED}");
            fresh.push(name);
            next
        })
    }

    /// The names numbered since the last call: what the event being built tells.
    pub fn fresh(&mut self) -> Vec<Symbol> {
        std::mem::take(&mut self.fresh)
    }

    /// `status` as the pipe carries it ([`PipeStatus`]): its route taken out, as two numbers beside it.
    pub fn status(&mut self, status: TradingStatus) -> PipeStatus {
        let Some(route) = status.route() else { return PipeStatus::of(status) };
        let route_label = match route.label {
            AccountLabel::Default => 0,
            AccountLabel::Named(label) => self.number(label).saturating_add(1),
        };
        PipeStatus { status: status.with_route(None), route_venue: route.venue.code(), route_label }
    }

    /// `hook` as the pipe carries it, with its payload's symbol as an index ([`Event::symbol`]): a status's route
    /// numbered, a step's bars' symbols in [`BarStepCopy::symbols`].
    pub fn hook(&mut self, mut hook: Hook) -> (Hook, Option<u32>) {
        match &mut hook {
            Hook::TradingStatus(pipe) => *pipe = self.status(pipe.status),
            Hook::BarStep(step) => {
                let step = &mut **step;
                step.symbols = step
                    .bars
                    .iter_mut()
                    .map(|bar| {
                        bar.as_mut().and_then(|bar| bar.symbol.take()).map(|s| self.number(s))
                    })
                    .collect();
            }
            _ => {}
        }
        let symbol = hook.take_symbol().map(|symbol| self.number(symbol));
        (hook, symbol)
    }
}

/// A change to the one series the child holds at `place` (an id's place in the universe, an input's among those
/// declared): drop what it holds from `from` on, then append `bars`, each bar's symbol put back as an index of the
/// child's table (the bar's own field crosses empty): `symbol` for every bar when `symbols` is empty (a series' bars
/// share one, so the common change allocates no list), else one per bar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesDelta {
    pub place: u32,
    pub from: usize,
    pub bars: Vec<Bar>,
    pub symbol: Option<u32>,
    /// LAST, and left out while empty, the common change (`vike_hub_protocol::child_pipe`'s module doc).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<Option<u32>>,
}

impl SeriesDelta {
    /// The change that brings a child holding `sent` (its length and its last bar) to `now`, or `None`
    /// when it already holds `now`. The history only grows, or re-closes its last bar in place (a
    /// reconnect's overlap), so the common case sends only the new bars; anything else resends it whole.
    /// The bars' symbols are numbered in `names`.
    #[must_use]
    pub fn between(
        place: u32,
        sent: Option<&(usize, Bar)>,
        now: &[Bar],
        names: &mut SentNames,
    ) -> Option<SeriesDelta> {
        let from = match sent {
            Some((n, last)) if *n > 0 && *n <= now.len() && now[*n - 1] == *last => *n,
            Some((n, last))
                if *n > 0 && *n <= now.len() && now[*n - 1].timestamp == last.timestamp =>
            {
                *n - 1
            }
            Some((0, _)) | None if now.is_empty() => return None,
            _ => 0,
        };
        if sent.is_some_and(|(n, _)| *n == now.len()) && from == now.len() {
            return None;
        }
        let mut bars = now[from..].to_vec();
        let first = bars.first().and_then(|bar| bar.symbol);
        let (symbol, symbols) = if bars.iter().all(|bar| bar.symbol == first) {
            (first.map(|s| names.number(s)), Vec::new())
        } else {
            (None, bars.iter().map(|bar| bar.symbol.map(|s| names.number(s))).collect())
        };
        for bar in &mut bars {
            bar.symbol = None;
        }
        Some(SeriesDelta { place, from, bars, symbol, symbols })
    }
}

/// One write a strategy made on the child's broker, replayed in order onto the core's own. A call that places
/// carries the id the child minted for it (decision 0313); a modify and a cancel name their order by its id. A
/// symbol crosses as its id's number (`SymbolId::get`, decision 0318: its place in the universe the view's rows
/// follow), since a `SymbolId` has no serde (no strategy saves one). Written by hand, each variant as its index
/// (`codes`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub enum BrokerCall {
    Place {
        id: OrderStrategyId,
        symbol: u32,
        label: String,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    },
    /// `first` is the first leg's id, the rest in a row after it; `None` for a group of no legs, which places none.
    PlaceGroup {
        first: Option<OrderStrategyId>,
        symbol: u32,
        /// Each leg by position, every field written (`codes`).
        #[serde(deserialize_with = "codes::read_legs")]
        legs: Vec<(String, OrderListLeg)>,
    },
    Modify {
        order: OrderStrategyId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    },
    Cancel {
        order: OrderStrategyId,
    },
    Deny {
        id: OrderStrategyId,
        symbol: u32,
        label: String,
        qty: f64,
        #[serde(with = "vike_errors::code_serde")]
        error: vike_errors::ErrorCode,
    },
    /// A forecast the strategy published (book W35), replayed onto the core's `LiveBroker`, which journals it.
    PublishForecast {
        symbol: u32,
        forecast: vike_model::Forecast,
    },
    /// A rebalance the strategy asked (decision 0312), its legs by id, replayed onto the core's `LiveBroker`, whose
    /// drain judges its legs (an undeclared one refuses it whole, `BrokenRebalance`).
    Rebalance {
        id: OrderStrategyId,
        label: String,
        legs: Vec<(u32, f64)>,
        options: RebalanceOptions,
    },
    /// An order placed on its terms (`OrderBroker::place_on_terms`), every term by position (`codes`), replayed
    /// onto the core's `LiveBroker`'s own verb, which judges them. LAST: positional.
    PlaceOnTerms {
        id: OrderStrategyId,
        symbol: u32,
        label: String,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
        #[serde(deserialize_with = "codes::read_terms")]
        terms: OrderTerms,
    },
}

/// The words a reply is refused in when the child names an order id the mount has used (decision 0313: an id names
/// one order, never two).
pub(super) fn not_new(id: OrderStrategyId) -> String {
    format!("order id {id} is not new for this mount")
}

impl BrokerCall {
    /// The symbol the call names ([`SymbolId::OWN`] is the mount's own), or `None` for a call by id, for a forecast
    /// (not an order: the mount's symbol check does not hold it) and for a rebalance (the core's drain judges its legs
    /// and refuses an undeclared one in words, as a backtest does, never as garbage).
    #[must_use]
    pub fn symbol(&self) -> Option<SymbolId> {
        match self {
            BrokerCall::Place { symbol, .. }
            | BrokerCall::PlaceGroup { symbol, .. }
            | BrokerCall::Deny { symbol, .. }
            | BrokerCall::PlaceOnTerms { symbol, .. } => Some(SymbolId::from_u32(*symbol)),
            // A forecast is not an order: it may name any symbol, as the backtest and `LiveBroker` record it.
            BrokerCall::Modify { .. }
            | BrokerCall::Cancel { .. }
            | BrokerCall::PublishForecast { .. }
            | BrokerCall::Rebalance { .. } => None,
        }
    }

    /// The id the call's first order took in the child, `None` for a call that places nothing.
    #[must_use]
    pub fn first_id(&self) -> Option<OrderStrategyId> {
        match self {
            BrokerCall::Place { id, .. }
            | BrokerCall::Deny { id, .. }
            | BrokerCall::Rebalance { id, .. }
            | BrokerCall::PlaceOnTerms { id, .. } => Some(*id),
            BrokerCall::PlaceGroup { first, .. } => *first,
            BrokerCall::Modify { .. }
            | BrokerCall::Cancel { .. }
            | BrokerCall::PublishForecast { .. } => None,
        }
    }

    /// The id of each order the call places, in order: one for a place, the strategy's own refusal of one and a
    /// rebalance (heard under its own id), one per leg of a group (in a row from its first), none for a modify, a
    /// cancel or a forecast.
    pub fn placed_ids(&self) -> impl Iterator<Item = OrderStrategyId> {
        let n = match self {
            BrokerCall::PlaceGroup { legs, .. } => legs.len(),
            _ => 1,
        };
        self.first_id().into_iter().flat_map(move |first| (0..n).map(move |k| first.nth(k)))
    }

    /// Make this call on the core's `broker`, through the verb the strategy called in the child, under the id the
    /// child minted: the core's next mint is lined up with it first (`OrderStrategyIds::next_is`). A symbol id past
    /// the core's universe is the child's own (its door's outside ids, `ViewBroker`'s `outside`), which the core's
    /// table does not hold: it reaches the core as [`SymbolId::UNTRADED`], "an untraded symbol" (a rebalance leg's
    /// refusal; a forecast's, which the child refuses first), never as a number the core could name otherwise.
    ///
    /// Past `next_is` the core's verb mints exactly the child's ids (each placing verb of `LiveBroker` mints its next
    /// id, a group one per leg in a row), so the core never holds the call's order under another id: a group whose
    /// first id and legs disagree, the one shape that would mint other ids, is refused before anything is minted or
    /// buffered. A verb that broke that law is said at `error!` (`say_minted_otherwise`), never refused.
    ///
    /// # Errors
    /// The call, applied not at all, with why in words (boxed: the error is a whole call): the child's id is not new
    /// for this mount, or the call is a group whose first id and legs disagree (a hostile or broken child: an honest
    /// one names a first id for each group of legs, and none for an empty one).
    pub fn apply(self, broker: &mut LiveBroker<'_>) -> Result<(), Box<(BrokerCall, String)>> {
        if let BrokerCall::PlaceGroup { first, legs, .. } = &self
            && first.is_some() == legs.is_empty()
        {
            let (n, names) = (legs.len(), if first.is_some() { "names a" } else { "names no" });
            let why = format!("a group of {n} leg(s) {names} first id");
            return Err(Box::new((self, why)));
        }
        let wanted = self.first_id();
        if let Some(id) = wanted
            && !broker.order_ids().next_is(id)
        {
            return Err(Box::new((self, not_new(id))));
        }
        // shortcut: the pipe names no outside id's text, so each reads as the sentinel; if a refusal must name it
        // here, the child tells the supervisor "id N = text" once per new name and this maps it through the core's door
        let universe = broker.symbols().count().max(1);
        let id = |raw: u32| {
            let id = SymbolId::from_u32(raw);
            if id.index() < universe { id } else { SymbolId::UNTRADED }
        };
        let minted = match self {
            BrokerCall::Place { id: _, symbol, label, side, qty, order, reduce_only } => {
                Some(broker.place(id(symbol), &label, side, qty, order, reduce_only))
            }
            BrokerCall::PlaceGroup { first, symbol, legs } => {
                let n = legs.len();
                let ids = broker.place_group(id(symbol), legs);
                let in_a_row = ids.len() == n
                    && ids.iter().enumerate().all(|(k, id)| first.map(|f| f.nth(k)) == Some(*id));
                if !in_a_row {
                    say_minted_otherwise(&ids, &first);
                }
                debug_assert!(
                    in_a_row,
                    "the core minted {ids:?} for the child's group from {first:?}"
                );
                ids.first().copied()
            }
            BrokerCall::Modify { order, new_qty, new_price, new_trigger } => {
                broker.modify(order, new_qty, new_price, new_trigger);
                None
            }
            BrokerCall::Cancel { order } => {
                broker.cancel(order);
                None
            }
            BrokerCall::Deny { id: _, symbol, label, qty, error } => {
                Some(broker.deny(id(symbol), &label, qty, error))
            }
            BrokerCall::PublishForecast { symbol, forecast } => {
                broker.publish_forecast(id(symbol), forecast);
                None
            }
            BrokerCall::Rebalance { id: _, label, legs, options } => {
                let legs: Vec<(SymbolId, f64)> =
                    legs.into_iter().map(|(s, w)| (id(s), w)).collect();
                Some(broker.rebalance(&label, &legs, options))
            }
            BrokerCall::PlaceOnTerms {
                id: _,
                symbol,
                label,
                side,
                qty,
                order,
                reduce_only,
                terms,
            } => Some(broker.place_on_terms(
                id(symbol),
                &label,
                side,
                qty,
                order,
                reduce_only,
                terms,
            )),
        };
        if minted != wanted {
            say_minted_otherwise(&minted, &wanted);
        }
        debug_assert_eq!(minted, wanted, "the core minted another id than the child's");
        Ok(())
    }
}

/// A placing verb of the core's broker minted other ids than the child's past `next_is` and the group's shape check: a
/// verb that breaks "each placing verb mints its next id" (`LiveBrokerState::ids`), a bug. Said at `error!` in release
/// (one compare a replayed call, on the cold replay: `CoreThread::apply_mount_reply`); a debug build panics after.
/// Never a refusal: the order is buffered under the core's id now, so refusing would end an order the drain sends
/// (decision 0303) or answer an id the core holds.
#[cold]
fn say_minted_otherwise(minted: &dyn std::fmt::Debug, wanted: &dyn std::fmt::Debug) {
    tracing::error!(
        ?minted,
        ?wanted,
        "sandboxed strategy: the core minted another id than the child's"
    );
}

/// Replay a reply's `calls` onto the core's `broker`, in order ([`BrokerCall::apply`]), or NONE of them when the first
/// id the reply places is not new for this mount: the core minted it meanwhile (a rebalance's child, a restored
/// order's id), so the child's counter fell behind the core's.
///
/// # Errors
/// The calls not applied, handed back with why, for the parent to answer each new order they placed and to restart
/// the child above the floor: the whole reply when its first id is not new; the call [`BrokerCall::apply`] refused and
/// the rest after it otherwise (a later id that is not new, a group whose first id and legs disagree).
pub fn apply_reply(
    calls: Vec<BrokerCall>,
    broker: &mut LiveBroker<'_>,
) -> Result<(), (Vec<BrokerCall>, String)> {
    // One look before any call is made, so a reply is applied whole or not at all (the call itself looks again); at
    // the first id it PLACES, so a forged group of no legs naming one moves no counter
    let first = calls.iter().flat_map(BrokerCall::placed_ids).next();
    if let Some(id) = first
        && !broker.order_ids().next_is(id)
    {
        return Err((calls, not_new(id)));
    }
    let mut calls = calls.into_iter();
    while let Some(call) = calls.next() {
        if let Err(refused) = call.apply(broker) {
            let (call, why) = *refused;
            return Err((std::iter::once(call).chain(calls).collect(), why));
        }
    }
    Ok(())
}

/// What the child sends the tradehub. Written by hand, each variant as its index (`codes`).
#[derive(Debug, Deserialize)]
pub enum FromChild {
    /// Boxed: the answer is read once, and every other message stays small (its bytes are `Opened`'s).
    Opened(Box<Opened>),
    /// The open refused: its bare words and, when the child's refusal is declared (`strategy.sandbox.*`), its id,
    /// which the mount's NOT RUNNING row shows. Positional with no skip: this pipe is one build's.
    Refused {
        reason: String,
        id: Option<String>,
    },
    Reply {
        sequence: u64,
        calls: Vec<BrokerCall>,
    },
    /// The state as the bytes the strategy encoded, and its params.
    State {
        state: Option<StrategyState>,
        #[serde(deserialize_with = "vike_hub_protocol::child_pipe::named::deserialize")]
        params: Option<Box<StrategyParams>>,
    },
}

/// What the core asks a strategy synchronously at mount, answered once.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Opened {
    pub symbols: Vec<String>,
    pub inputs: Vec<String>,
    pub warmup: usize,
    /// The state as the bytes the strategy encoded.
    pub state: Option<StrategyState>,
    #[serde(with = "vike_hub_protocol::child_pipe::named")]
    pub params: Option<Box<StrategyParams>>,
    /// The file's effective-params line (its optional `echo` export), `(key, value)` in its order.
    pub echo: Option<Vec<(String, String)>>,
    /// Whether the strategy hears steps (`Strategy::hears_bar_steps`).
    pub hears_bar_steps: bool,
    /// Whether the strategy hears its orders' events (`Strategy::hears_order_events`, decision 0313), read once
    /// per mount.
    pub hears_order_events: bool,
    /// What its hooks hear (`Strategy::hears`, `vike_model::StrategyHears::bits`), read once per mount: a mount deaf to
    /// ticks is left out of the core's tick table, so no tick reaches the pipe for it. LAST: positional, and an older
    /// child that sends none hears every kind ([`hears_every_kind`]), as every child did before.
    #[serde(default = "hears_every_kind")]
    pub hears: u32,
    /// Whether the child attached the shared ring its tradehub handed it (`vike_ring_shm::RingShmChild::attach`): from
    /// the next message on, each event and reply crosses the ring (`supervisor.rs`'s `HostRing`), the socket keeping the
    /// rest. `false` (a child handed none, or one that could not attach) keeps every message on the pipe. LAST:
    /// positional, and both ends are one build (`child_pipe::check_build`).
    #[serde(default)]
    pub ring: bool,
}

/// [`Opened::hears`] of a child that sends none: every kind (`vike_model::StrategyHears::ALL`), never `0`, which would
/// hear nothing.
fn hears_every_kind() -> u32 {
    vike_model::StrategyHears::ALL.bits()
}

/// The child's broker: answers every read from the last [`View`] and records every write as a
/// [`BrokerCall`]. Its read partition is `LiveBroker`'s, carried by the rows the core read through it. Its
/// placing verbs mint each order's id from the mount's counter, mirrored here for the child's whole life
/// ([`ViewBroker::resume_ids_above`]), and answer it, as `LiveBroker`'s do.
#[derive(Debug, Default)]
pub struct ViewBroker {
    /// Each row's status with its route put back ([`PipeStatus::of`]'s form).
    rows: Vec<ViewRow>,
    /// The number of the last view taken in ([`View::seq`]).
    views: u32,
    equity: f64,
    index: usize,
    now: i64,
    /// The closed-bar history each id reads, `[k]` id `k`'s ([`View::bars`]): no name searched.
    bars: Vec<Vec<Bar>>,
    /// The as-of bars of each declared input, `[k]` the series of the input at declared place `k`
    /// ([`Opened::inputs`]): what `OrderBroker::input_bars` answers by its `InputId`, no name searched.
    inputs: Vec<Vec<Bar>>,
    /// The perp-metrics rows each declared input has seen, `[k]` the input at declared place `k`
    /// ([`View::perp_metrics`]): what `OrderBroker::perp_metrics` answers by its `InputId`; empty for a bar input.
    perp_metrics: Vec<Vec<PerpMetric>>,
    /// The rows of each universe symbol's own perp seen, `[k]` id `k`'s ([`PerpMetricDelta::of_symbol`]): what
    /// `OrderBroker::perp_metrics_of` answers by its `SymbolId`; empty when the strategy declared no short form.
    perp_metrics_of: Vec<Vec<PerpMetric>>,
    closed: Vec<TradeClosedRow>,
    /// The mount-wide status the last view carried (`trading_status(None)`).
    mount_status: TradingStatus,
    /// The leverage ceiling the last view carried.
    leverage_ceiling: vike_model::LeverageCeiling,
    /// The mount's order-id counter, mirrored: every placing verb mints here. Kept across hooks, never reset.
    ids: OrderStrategyIds,
    /// The mount's own symbol ([`Open::facts`]): the name of id 0 before a view carried a universe (a core with none).
    own: Option<Symbol>,
    /// The names this child was told ([`Event::names`]), `[k]` the `k`-th: each interned once, when it arrived.
    names: Vec<Symbol>,
    /// The universe ([`View::universe`]), each id's handle in `SymbolId` order: what `symbol_name`, `symbol` and
    /// `symbol_id` answer from. Empty before a view carried one.
    universe: Vec<Symbol>,
    /// The names the strategy asked the door for that the mount does not trade, each with its own id outside the
    /// universe (`vike_model::OutsideNames`): the child's, for its whole life. A forecast on one is refused here, in
    /// words naming it; the pipe carries an order's id alone, so the supervisor names such an id "an untraded
    /// symbol" (an order's refusal, `Supervisor::refuse_calls`; [`BrokerCall::apply`]).
    outside: std::cell::RefCell<vike_model::OutsideNames>,
    /// The writes of the hook running now, taken by the serve loop after it returns.
    pub calls: Vec<BrokerCall>,
}

impl ViewBroker {
    /// The broker of a child whose mount trades `own` ([`Open::facts`]' symbol) and whose strategy declared `inputs`
    /// ([`Opened::inputs`]): one series per declared place, a repeated name included, from the first hook on.
    #[must_use]
    pub fn for_mount(own: Option<Symbol>, inputs: &[String]) -> ViewBroker {
        let perp_metrics = vec![Vec::new(); inputs.len()];
        let inputs = vec![Vec::new(); inputs.len()];
        ViewBroker { own, inputs, perp_metrics, ..ViewBroker::default() }
    }

    /// The handle of universe place `index`, as the core's `LiveBroker` orders its universe (0 the mount's own, then
    /// its declared legs); the mount's own symbol for place 0 before a view carried a universe.
    fn universe_key(&self, index: usize) -> Option<Symbol> {
        match self.universe.get(index) {
            Some(key) => Some(*key),
            None if index == 0 && self.universe.is_empty() => Some(self.own.unwrap_or_default()),
            None => None,
        }
    }

    /// The universe place `name` holds (its first), `None` for a symbol the mount does not trade.
    fn universe_place(&self, name: &str) -> Option<SymbolId> {
        (0..self.universe.len().max(1))
            .find(|&i| self.universe_key(i).is_some_and(|key| key.as_str() == name))
            .map(SymbolId::from_index)
    }

    /// Learn the names an event tells ([`Event::names`]), after those already held.
    pub fn learn(&mut self, names: Vec<Symbol>) {
        self.names.extend(names);
    }

    /// Take in one event ([`ToChild::Event`]): learn its names, raise the id counter above its floor, absorb its
    /// view, and hand back its hook with every name put back (its payload's symbol, a status's route, a step's bars').
    ///
    /// # Errors
    /// What [`Self::absorb`] refuses, an index past the child's table, a route code no venue holds, or a step whose
    /// symbols do not match its bars, in words: the child then stops, and the parent restarts it from nothing.
    pub fn receive(&mut self, event: Event) -> Result<Hook, String> {
        let Event { sequence: _, mut hook, view, order_ids_floor, names, symbol } = event;
        self.learn(names);
        self.resume_ids_above(order_ids_floor);
        if let Some(view) = view {
            self.absorb(view)?;
        }
        if let Some(k) = symbol {
            hook.put_symbol(name_at(&self.names, k)?);
        }
        match &mut hook {
            Hook::TradingStatus(pipe) => *pipe = route_back(&self.names, *pipe)?,
            Hook::BarStep(step) if !step.symbols.is_empty() => {
                let step = &mut **step;
                if step.symbols.len() != step.bars.len() {
                    // not-a-refusal: the supervisor numbers one symbol per slot (one build); a mismatch is a pipe bug
                    return Err(format!(
                        "a step of {} bars with {} symbols",
                        step.bars.len(),
                        step.symbols.len()
                    ));
                }
                for (bar, k) in step.bars.iter_mut().zip(&step.symbols) {
                    if let (Some(bar), Some(k)) = (bar, k) {
                        bar.symbol = Some(name_at(&self.names, *k)?);
                    }
                }
            }
            _ => {}
        }
        Ok(hook)
    }

    /// Raise the counter so no id at or below `floor` is minted ([`Open::order_ids_floor`],
    /// [`Event::order_ids_floor`]); `None` raises nothing.
    pub fn resume_ids_above(&mut self, floor: Option<OrderStrategyId>) {
        if let Some(floor) = floor {
            self.ids.resume_above(floor);
        }
    }

    /// Take in the view of the next hook.
    ///
    /// # Errors
    /// A change that does not fit what the child holds (the parent's bookkeeping and the child's
    /// disagree), in words: the child then stops, and the parent restarts it from nothing.
    pub fn absorb(&mut self, view: View) -> Result<(), String> {
        let View {
            mut rows,
            places,
            seq,
            equity,
            index,
            now,
            bars,
            inputs,
            closed_from,
            mut closed,
            closed_symbols,
            trading_status,
            leverage_ceiling,
            universe,
            perp_metrics,
        } = view;
        if let Some(universe) = universe {
            self.universe =
                universe.into_iter().map(|k| name_at(&self.names, k)).collect::<Result<_, _>>()?;
            // A new universe numbers its places anew: the parent sends each series whole after it.
            self.bars.clear();
            self.perp_metrics_of.clear();
        }
        for row in &mut rows {
            row.trading_status = route_back(&self.names, row.trading_status)?;
        }
        match places {
            None => self.rows = rows,
            Some(places) => {
                if seq != self.views.wrapping_add(1) {
                    // not-a-refusal: the supervisor numbers each view it sends this child (one build); a gap is a pipe
                    // bug for the log, and the child is restarted, which sends every row again
                    return Err(format!(
                        "a change of rows for view {seq}, view {} held",
                        self.views
                    ));
                }
                if places.len() != rows.len() {
                    // not-a-refusal: one place per changed row (one build)
                    return Err(format!("{} changed rows at {} places", rows.len(), places.len()));
                }
                for (place, row) in places.into_iter().zip(rows) {
                    let held = self.rows.len();
                    let Some(slot) = self.rows.get_mut(place as usize) else {
                        // not-a-refusal: a change names a row the child holds (one build)
                        return Err(format!("a changed row at {place} past the {held} held"));
                    };
                    *slot = row;
                }
            }
        }
        self.views = seq;
        self.mount_status = route_back(&self.names, trading_status)?.status;
        (self.equity, self.index, self.now) = (equity, index, now);
        self.leverage_ceiling = leverage_ceiling;
        for d in bars {
            let (place, held) = (SymbolId::from_u32(d.place).index(), self.rows.len());
            if place >= held {
                // not-a-refusal: the hub sends a series per row it sends (one build), so a place past them is a pipe
                // bug for the log, never a person's input
                return Err(format!("series place {place} past the {held} rows"));
            }
            if self.bars.len() <= place {
                self.bars.resize_with(place + 1, Vec::new);
            }
            apply_to(&mut self.bars[place], d, &self.names)?;
        }
        for d in inputs {
            let declared = self.inputs.len();
            let Some(series) = self.inputs.get_mut(InputId::from_u32(d.place).index()) else {
                // not-a-refusal: the hub numbers the places from the child's own declared list (one build), so a
                // place past it is a pipe bug for the log, never a person's input
                return Err(format!("input place {} past the {declared} declared", d.place));
            };
            apply_to(series, d, &self.names)?;
        }
        for PerpMetricDelta { place, of_symbol, from, rows } in perp_metrics {
            let held = if of_symbol {
                // a universe id's own perp: grown on demand, as the history of an id is
                let id = SymbolId::from_u32(place).index();
                if self.perp_metrics_of.len() <= id {
                    self.perp_metrics_of.resize_with(id + 1, Vec::new);
                }
                &mut self.perp_metrics_of[id]
            } else {
                let declared = self.perp_metrics.len();
                let Some(held) = self.perp_metrics.get_mut(InputId::from_u32(place).index()) else {
                    // not-a-refusal: the hub numbers the places from the child's own declared list (one build)
                    return Err(format!("perp-metrics place {place} past the {declared} declared"));
                };
                held
            };
            if from > held.len() {
                // not-a-refusal: the supervisor sends what this child holds (one build); a gap is a pipe bug for the log
                return Err(format!("perp metrics {place} from {from}, {} held", held.len()));
            }
            held.truncate(from);
            held.extend(rows);
        }
        if closed_from > self.closed.len() {
            return Err(format!("closed trades from {closed_from}, {} held", self.closed.len()));
        }
        if closed_symbols.len() != closed.len() {
            // not-a-refusal: the supervisor numbers one symbol per closed row (one build); a mismatch is a pipe bug
            return Err(format!(
                "{} closed trades, {} symbols",
                closed.len(),
                closed_symbols.len()
            ));
        }
        for (row, k) in closed.iter_mut().zip(closed_symbols) {
            row.symbol = name_at(&self.names, k)?;
        }
        self.closed.truncate(closed_from);
        self.closed.extend(closed);
        Ok(())
    }

    /// The row a read of `symbol` answers from, its place in the universe ([`View::rows`]); `None` past it, a
    /// symbol the mount does not trade, which every read answers as not traded, as `LiveBroker` answers it.
    fn row(&self, symbol: SymbolId) -> Option<&ViewRow> {
        self.rows.get(symbol.index())
    }

    /// The status of each route among the rows, once per route, in row order: what a re-told child hears
    /// (`Open::retell`).
    #[must_use]
    pub fn route_statuses(&self) -> Vec<TradingStatus> {
        let mut out: Vec<TradingStatus> = Vec::new();
        for row in &self.rows {
            let status = row.trading_status.status;
            if !out.iter().any(|s| s.route() == status.route()) {
                out.push(status);
            }
        }
        out
    }
}

/// Name `k` of the child's table (`names`).
///
/// # Errors
/// An index past the table, in words.
fn name_at(names: &[Symbol], k: u32) -> Result<Symbol, String> {
    match names.get(k as usize) {
        Some(name) => Ok(*name),
        // not-a-refusal: the supervisor tells this child every name it numbers (one build); an index past them is a
        // pipe bug for the log, never a person's input
        None => Err(format!("name {k} past the {} this child was told", names.len())),
    }
}

/// `pipe` with its route put back from its two numbers ([`PipeStatus::of`]'s form); one with no venue code as it is.
///
/// # Errors
/// A venue code no venue of this build holds, or a label index past the child's table, in words.
fn route_back(names: &[Symbol], pipe: PipeStatus) -> Result<PipeStatus, String> {
    if pipe.route_venue == 0 {
        return Ok(pipe);
    }
    let Some(venue) = Venue::from_code(pipe.route_venue) else {
        // not-a-refusal: the supervisor writes `Venue::code` (one build); a code this build lacks is a pipe bug
        return Err(format!("route venue code {} names no venue", pipe.route_venue));
    };
    let label = match pipe.route_label {
        0 => AccountLabel::Default,
        k => AccountLabel::Named(name_at(names, k - 1)?),
    };
    Ok(PipeStatus::of(pipe.status.with_route(Some(AccountRef { venue, label }))))
}

/// Apply `d` to the one `series` it names: drop what it holds from `d.from` on, then append its bars, each with its
/// symbol put back from `names`.
fn apply_to(series: &mut Vec<Bar>, d: SeriesDelta, names: &[Symbol]) -> Result<(), String> {
    if d.from > series.len() {
        return Err(format!("series {} from {}, {} held", d.place, d.from, series.len()));
    }
    if !d.symbols.is_empty() && d.symbols.len() != d.bars.len() {
        // not-a-refusal: the supervisor numbers one symbol per bar (one build); a mismatch is a pipe bug
        return Err(format!(
            "series {}: {} bars, {} symbols",
            d.place,
            d.bars.len(),
            d.symbols.len()
        ));
    }
    let shared = d.symbol.map(|k| name_at(names, k)).transpose()?;
    series.truncate(d.from);
    series.reserve(d.bars.len());
    for (i, mut bar) in d.bars.into_iter().enumerate() {
        bar.symbol = match d.symbols.get(i) {
            Some(k) => k.map(|k| name_at(names, k)).transpose()?,
            None => shared,
        };
        series.push(bar);
    }
    Ok(())
}

impl OrderBroker for ViewBroker {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> OrderStrategyId {
        let id = self.ids.mint();
        let label = label.to_string();
        let symbol = symbol.get();
        self.calls.push(BrokerCall::Place { id, symbol, label, side, qty, order, reduce_only });
        id
    }
    /// Recorded whole, so the core's own verb judges the terms (the seam's default would cross them as a `place` or
    /// a `deny`, the terms lost).
    fn place_on_terms(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
        terms: OrderTerms,
    ) -> OrderStrategyId {
        let id = self.ids.mint();
        let (symbol, label) = (symbol.get(), label.to_string());
        let call =
            BrokerCall::PlaceOnTerms { id, symbol, label, side, qty, order, reduce_only, terms };
        self.calls.push(call);
        id
    }
    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        let ids: Vec<OrderStrategyId> = legs.iter().map(|_| self.ids.mint()).collect();
        let first = ids.first().copied();
        self.calls.push(BrokerCall::PlaceGroup { first, symbol: symbol.get(), legs });
        ids
    }
    fn modify(
        &mut self,
        order: OrderStrategyId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    ) {
        self.calls.push(BrokerCall::Modify { order, new_qty, new_price, new_trigger });
    }
    fn cancel(&mut self, order: OrderStrategyId) {
        self.calls.push(BrokerCall::Cancel { order });
    }
    fn deny(
        &mut self,
        symbol: SymbolId,
        label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        let id = self.ids.mint();
        let (symbol, label) = (symbol.get(), label.to_string());
        self.calls.push(BrokerCall::Deny { id, symbol, label, qty, error });
        id
    }
    fn rebalance(
        &mut self,
        label: &str,
        legs: &[(SymbolId, f64)],
        options: RebalanceOptions,
    ) -> OrderStrategyId {
        let id = self.ids.mint();
        let label = label.to_string();
        let legs = legs.iter().map(|&(s, w)| (s.get(), w)).collect();
        self.calls.push(BrokerCall::Rebalance { id, label, legs, options });
        id
    }
    /// A forecast names a symbol of the mount's universe (decision 0318): one past it is refused HERE, where an
    /// outside name's text is, nothing sent, said at `warn!` once per name (the child's stderr, as the door's line).
    fn publish_forecast(&mut self, symbol: SymbolId, forecast: vike_model::Forecast) {
        if self.universe_key(symbol.index()).is_none() {
            if let Some(said) = self.outside.get_mut().refuse_forecast(symbol) {
                tracing::warn!("{said}");
            }
            return;
        }
        self.calls.push(BrokerCall::PublishForecast { symbol: symbol.get(), forecast });
    }
    fn average_price(&self, symbol: SymbolId) -> f64 {
        self.row(symbol).map_or(0.0, |r| r.average_price)
    }
    fn position(&self, symbol: SymbolId) -> f64 {
        self.row(symbol).map_or(0.0, |r| r.position)
    }
    fn price(&self, symbol: SymbolId) -> f64 {
        self.row(symbol).map_or(0.0, |r| r.price)
    }
    fn equity(&self) -> f64 {
        self.equity
    }
    /// The history the core's `LiveBroker` lends id `symbol`, held at its place; none past the rows.
    fn bars(&self, symbol: SymbolId) -> &[Bar] {
        if self.row(symbol).is_none() {
            return &[];
        }
        self.bars.get(symbol.index()).map_or(&[], Vec::as_slice)
    }
    fn index(&self) -> usize {
        self.index
    }
    fn now(&self) -> i64 {
        self.now
    }
    fn data_delay(&self, symbol: SymbolId) -> Option<StreamDelay> {
        self.row(symbol).and_then(|r| r.data_delay)
    }
    fn instrument_grid(&self, symbol: SymbolId) -> Option<Grid> {
        self.row(symbol).and_then(|r| r.grid)
    }
    fn contract_value(&self, symbol: SymbolId) -> Option<ContractValue> {
        self.row(symbol).and_then(|r| r.contract_value)
    }
    /// The row's market day, as `LiveBroker` answered it; the UTC day past the rows, as `LiveBroker` answers it.
    fn market_day(&self, symbol: SymbolId) -> MarketDayKind {
        self.row(symbol).map_or(MarketDayKind::Utc, |r| r.market_day)
    }
    /// `None`: the mount-wide status the view carried, as `LiveBroker` answers it. A symbol: the row's status; an id
    /// past the rows reads its own route's, as `LiveBroker` answers it (the drain refuses its orders anyway);
    /// `Active` on no route before any view, as the trait's default answers.
    fn trading_status(&self, symbol: Option<SymbolId>) -> TradingStatus {
        let Some(symbol) = symbol else { return self.mount_status };
        self.row(symbol)
            .or_else(|| self.rows.first())
            .map_or_else(TradingStatus::default, |r| r.trading_status.status)
    }
    /// The ceiling the view carried, as `LiveBroker` answered it; no figure before any view.
    fn leverage_ceiling(&self) -> vike_model::LeverageCeiling {
        self.leverage_ceiling
    }
    /// The input at its declared place, none past the inputs declared: no name is searched.
    fn input_bars(&self, input: InputId) -> &[Bar] {
        self.inputs.get(input.index()).map_or(&[], Vec::as_slice)
    }
    /// The perp-metrics rows at the input's declared place, none past the inputs declared: no name is searched.
    fn perp_metrics(&self, input: InputId) -> &[PerpMetric] {
        self.perp_metrics.get(input.index()).map_or(&[], Vec::as_slice)
    }

    /// The rows of the symbol's own perp at its universe id, none past what the core sent: no name is searched.
    fn perp_metrics_of(&self, symbol: SymbolId) -> &[PerpMetric] {
        self.perp_metrics_of.get(symbol.index()).map_or(&[], Vec::as_slice)
    }
    fn closed_trades(&self) -> Option<&[TradeClosedRow]> {
        Some(&self.closed)
    }
    /// The core's universe as the rows carry it, one id per row.
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.rows.len())
    }
    /// The trait's door over the core's universe as the view carried it (`ViewBroker::universe_key`), by its text:
    /// asked once at start (decision 0318). A name the mount does not trade gets its own id outside the universe
    /// from the child's table, said at `warn!` at its first ask in the child, whose stderr the daemon logs under the
    /// mount's id, as the in-process broker says it (`vike_core`'s `LiveBrokerState::outside_id`).
    fn symbol(&self, name: &str) -> Option<SymbolId> {
        if name.is_empty() {
            return Some(SymbolId::OWN);
        }
        if let Some(id) = self.universe_place(name) {
            return Some(id);
        }
        let (id, said) = self.outside.borrow_mut().door(name);
        if let Some(said) = said {
            tracing::warn!(symbol = name, "{said}");
        }
        Some(id)
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.universe_key(id.index()).map_or("", |key| key.as_str())
    }
    /// A handle matched against the universe's handles, as the core's `LiveBroker` matches it: equal by pointer for
    /// the handles the child lends in its bars, no text read.
    fn symbol_id(&self, symbol: Symbol) -> Option<SymbolId> {
        if self.universe.is_empty() {
            return (self.own.unwrap_or_default() == symbol).then_some(SymbolId::OWN);
        }
        self.universe.iter().position(|key| *key == symbol).map(SymbolId::from_index)
    }
}
