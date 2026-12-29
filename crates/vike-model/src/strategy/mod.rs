//! The unified strategy seam — ONE `Strategy` trait + the ONE `OrderBroker` handle it trades through
//! (decision 0277: the `Broker` and `HftBroker` traits it replaced are deleted, their reads moved into
//! it and their verbs into its `place`, `modify` and `cancel`).
//!
//! `OrderBroker` is the strategy's window onto whichever execution stack is running it:
//! - backtest: the sim engine core implements `OrderBroker` with DIRECT mutation (fast path);
//! - live/paper: the per-`on_bar` live context implements `OrderBroker` by BUFFERING submissions,
//!   drained through the one live path (mint → RiskGate → client) after the handler returns.
//!
//! Write-once rule: a strategy written as `impl<B: OrderBroker> Strategy<B>` runs UNCHANGED on both
//! stacks (the r7 gate proves the results are bit-identical). A strategy that needs
//! backtest-only power (weighted/bracket submits, sizers, multi-TF
//! reads) is written against the concrete sim broker instead — `impl Strategy<OrderBrokerSimulator>` —
//! and the type system documents that it is not live-portable.
//!
//! Dispatch is GENERIC (monomorphized), never `dyn`, in the backtest hot loop — a vtable per
//! verb would regress the ~70 ns/bar engine. The live side may box the strategy
//! (`Box<dyn Strategy<LiveBroker> + Send>`): one virtual call per closed bar is noise there.
//!
//! # Where the line runs — and why widening [`OrderBroker`] would not move it
//!
//! The recurring proposal is "add the missing accessors to [`OrderBroker`] and every strategy becomes
//! portable". It is wrong, and the reason is worth stating once here rather than re-deriving it:
//! what keeps a backtest-only strategy backtest-only is not a missing READ, it is a CONCEPT the
//! live stack does not have. Four of them, each owned by the simulator alone:
//!
//! * the **position sizer** — the backtest's non-`raw` submit routes the requested size through a
//!   `PositionSizer` that may ignore it entirely (a percent-of-equity sizer returns
//!   `pct·equity/(price·mult)` and never reads the intent). The live path is ALWAYS raw. A verb
//!   added here would have to either always-raw (losing the concept) or invent a live sizer.
//! * the **shared-cash gate `weight`** — the priority order entries are DROPPED in when cash runs
//!   out. Live has no shared-cash gate, so a `weight` argument on a portable verb would name
//!   nothing on one of the two stacks.
//! * the **protective stop attached to the entry** — a field on the backtest order that also feeds
//!   the sizer's risk basis. Live arms a bracket as SEPARATE orders.
//! * the **run's symbol universe** — a backtest runs a slice of N symbols the run picks; a live mount
//!   trades its own `(venue, symbol)` series and the legs it declared, which is all
//!   [`OrderBroker::symbols`] answers there.
//!
//! So `impl Strategy<OrderBrokerSimulator>` is a deliberate, load-bearing SECOND form, not a backlog item:
//! it is how a strategy says "I drive simulator machinery", and the type system is what stops it
//! being mounted live. The genuinely portable ones are written `impl<B: OrderBroker> Strategy<B>`, and
//! that is pinned by COMPILATION rather than by assertion — see
//! `crates/vike-strategy-lab/src/lib.rs`'s `stand_in`: a fn generic over the broker that builds
//! every shipped taker file, its body type-checked at its DEFINITION, so narrowing a file's impl
//! back to one concrete broker stops compiling.
//!
//! ⚠ A second such probe once covered `TickPairMse`, and it was deleted with the portability it
//! claimed. Making that strategy generic silently swapped `position_of(&symbol).size` — the exchange's
//! own state — for [`OrderBroker::position`], which on `OrderBrokerSimulator` returns the response-latency SHADOW
//! whenever the opt-in latency gate is armed. Same code, different number, on a path a profile knob
//! reaches. `crates/vike-simulator/src/test_support/fixtures.rs`'s
//! `the_fixtures_are_deliberately_not_portable` records that, so the next reader does not
//! re-derive it from an impl that merely looks narrower than it needs to be.
//!
//! ⚠ **Adding a verb here whose NAME already exists as an inherent method on a concrete broker
//! creates a silent generic-vs-concrete split.** The inherent method wins at every concrete call
//! site while generic `B: OrderBroker` code gets the trait's — the same source line meaning two
//! different things. The tree dodged this once: `OrderBrokerSimulator`'s 7-argument inherent `submit_limit`
//! shadowed the deleted `Broker` trait's 4-argument one, so that impl spelled the delegation as UFCS.
//! Either pick a non-colliding name, or make the concrete broker's impl delegate explicitly.
//!
//! # What belongs in this module, and what does NOT
//!
//! This module is the SEAM — the traits and the event/lifecycle views every strategy on either
//! stack is written against. It is NOT a home for strategy configuration.
//!
//! A strategy family's tuning parameters enter this crate on exactly ONE criterion: the family
//! supports a LIVE re-tune, so its params ride [`StrategyParams`] — a serde field of the runtime's
//! journaled command lane (`vike_execution::Command::UpdateParams`), which sits BELOW every
//! strategy and must be able to name them. Two families qualify today: the `SpreadMaker` /
//! Avellaneda-Stoikov maker (its params tree is [`maker_params`], with its `AsParams` bag in
//! `maker_params/as_params.rs`, split out of this file so a re-tune diff never reads like a change
//! to the seam above) and the `PositionController`
//! harness ([`crate::strategy::triple_barrier::PositionControllerParams`]).
//!
//! Every OTHER family — `pairs_zscore`, `funding_carry`/`funding_capture`, `grid`/`dca_accumulate`,
//! `trailing_scalper`, `momentum`, the Polymarket takers, … — keeps its knobs as plain fields on
//! its own struct next to its implementation and reads them from the harness TOML params table in
//! its `from_params`. None of them appear here, and a new family should not unless it needs the
//! live-tune lane.

use crate::events::Event;
use crate::money::position::Fill;
use crate::orders::order::OrderListLeg;
use crate::orders::placement::OrderPlacement;
use vike_marketdata::{Bar, L2Book, PerpMetric, TickQuote, TickTrade};

mod failures;
mod forecast;
mod hears;
mod lifecycle;
mod state;
mod symbol_id;
pub mod triple_barrier;

pub use failures::StrategyFailures;
pub use forecast::{Forecast, ForecastRow};
pub use hears::StrategyHears;
pub use lifecycle::{
    BarStep, FeedStatus, FlowToxicity, LeverageCeiling, OrderEvent, OrderEventKind,
    RESERVED_SOURCE_KEY, TickMark,
};
pub use state::{StrategyState, StrategyStateRefusal};
pub use symbol_id::{InputId, OutsideNames, SymbolId, SymbolIds};

/// The strategy's ONE execution handle (decision 0277): the PORTABLE ORDER seam (decision 0269, item 2),
/// every kind and every group of the order layer placed, modified and cancelled by the ID its placing
/// verb returned on either stack (decision 0313), plus the account and market reads. A strategy written as
/// `impl<B: OrderBroker> Strategy<B>` runs over the simulator's `OrderBrokerSimulator` and the live core's
/// `LiveBroker` (a paper engine is the live core over the paper book) through one path.
///
/// Every verb NAMES an inherent twin of the two concrete brokers, so the trait adds no order law:
/// each order meets the pre-trade gate and, live, the venue's capability row as any order of its kind
/// does (decision 0219 refuses a group whole, 0237 has the core hold a reduce-only stop where the row
/// cannot rest it). [`OrderBroker::deny`] sends nothing: it is the brokers' own refusal at intake,
/// handed the caller's words.
///
/// **Every verb that sends an order, and every per-symbol read, names its SYMBOL by NUMBER**, a [`SymbolId`]
/// (decision 0318, amending 0277's rule 1): [`SymbolId::OWN`] is the mount's own symbol, and a strategy gets
/// each other id ONCE, at start, from [`OrderBroker::symbol`], the one door from text. No verb or read carries
/// text: the simulator reads the id's book by its place, and live the id becomes the mount's interned symbol
/// with one array read (`LiveBrokerState::key_of`), which the drain resolves by the mount's declaration. An id
/// past the universe names no symbol: a verb is refused, a read answers as for a symbol not traded.
/// [`OrderBroker::modify`] and [`OrderBroker::cancel`] name no symbol: an id names ONE order of the mount,
/// whatever its symbol.
///
/// **An order is addressed by its [`crate::OrderStrategyId`], never by text** (decision 0313). Every
/// placing verb returns the id it minted at the call, from the mount's own counter
/// ([`crate::OrderStrategyIds`]), so the n-th order a strategy places is id n on every engine; a mount
/// never hands an id out twice, so a place can never take another order's address. The `label` beside
/// it is free text for people (the ownership file, the notes): no broker compares it, and `""` is an
/// empty label and nothing more. A fill names its order ([`Fill::order_strategy_id`]), as do its
/// lifecycle events ([`OrderEvent::order_strategy_id`]), heard by the mount's declaration
/// ([`Strategy::hears_order_events`]), never by the order.
///
/// Its verb names are its own (never an inherent method's of a concrete broker, the split this
/// module's doc warns of). Verbs only one engine has (weighted submits, `cancel_all`, target-percent,
/// a sizer) stay inherent methods of the concrete broker, so a strategy that calls one is written
/// against that broker.
pub trait OrderBroker {
    /// Place `order` on `symbol`, labelled `label`, and answer its id: `side` +1 buy / −1 sell, `qty` in
    /// units (raw: no sizer), and with `reduce_only` an order that may only shrink the position it meets
    /// (refused while there is nothing on its side to reduce, and capped to the position at its fill).
    /// Terms the order-terms rule refuses (`crate::order_terms_refusal`) are refused in its words.
    ///
    /// The id is minted at the call, whatever happens next: a refused order is heard `Denied` under it
    /// (decision 0313). `label` is text for people, compared nowhere; `""` is an empty label. A strategy
    /// that never modifies, cancels or tracks the order may ignore the id.
    ///
    /// While the route is closing-only (`Strategy::on_trading_status` said `Reducing`, for a restart's first
    /// reconcile pass or an account hold) on a venue whose `Venue::clips_reduce_only` is true, an order sent here
    /// with `reduce_only: false` that only closes what THIS strategy's own position holds (its ledger on that
    /// account and symbol, less its own resting closes) leaves `reduce_only` set when the venue can flag its kind
    /// and the flag fits the account's net position; so does the replacement a `modify` of it places after
    /// cancelling it. Where the flag would not fit (another strategy holds the opposite position on the symbol, or
    /// other reduce-only orders hold the room), it leaves as you sent it, plain. The venue's own reduce-only rule
    /// then applies to a flagged one. It may end `Canceled { cause: CancelCause::ReduceOnly }`, fill short of its
    /// size, or be `Rejected`. A limit order of yours that you cancel in the same callback is cancelled before it
    /// is sent. Other strategies' and the operator's orders never count against yours. While an order of YOURS
    /// without `reduce_only` rests on the symbol, or when the order would close more than your own position or
    /// open one, it is `Denied`; a stop of yours that fires there cancels your plain closes first and fires once
    /// they have ended.
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> crate::OrderStrategyId;
    /// Place `order` as [`OrderBroker::place`] does, on `terms` ([`crate::OrderTerms`]: its lifetime, a `gtd`
    /// expiry and its release), and answer its id. PLAIN terms (`OrderTerms::default()`) are
    /// [`OrderBroker::place`] itself. An engine that works the terms judges them where it takes the order, by the
    /// rule every door applies (`crate::lifetime_refusal`), never here.
    ///
    /// DEFAULT: plain terms go to [`OrderBroker::place`]; any other is refused by name through
    /// [`OrderBroker::deny`], nothing sent, the answer of an engine that works no termed order: a lifetime or an
    /// expiry `crate::RefusalOrderTerms::LifetimeOffEngine`, else a release `ReleaseOffEngine`.
    fn place_on_terms(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
        terms: crate::OrderTerms,
    ) -> crate::OrderStrategyId {
        use crate::RefusalOrderTerms as R;
        let why = if terms.time_in_force != crate::TimeInForce::Gtc || terms.gtd_expiry.is_some() {
            R::LifetimeOffEngine { tif: terms.time_in_force }
        } else if let Some(at) = terms.release {
            R::ReleaseOffEngine { at }
        } else {
            return self.place(symbol, label, side, qty, order, reduce_only);
        };
        self.deny(symbol, label, qty, why.error_code())
    }
    /// Place a reduce-only `order` on `symbol` as a LEG of an exit, labelled `label`, and answer its id.
    /// An exit is the stop, target and trailing orders protecting one position, named by its FIRST leg:
    /// `joins` is `None` for that first leg and the first leg's id for every other (decision 0313: a
    /// number, never a name). Nothing links the legs here: one leg's fill cancels no other (the strategy
    /// cancels them by id, or an order list's OCO does). DEFAULT: [`OrderBroker::place`] with
    /// `reduce_only`, the live meaning (`joins` unread); a simulator whose in-bar fill rules read which
    /// orders are one exit's overrides it.
    fn place_exit_leg(
        &mut self,
        symbol: SymbolId,
        joins: Option<crate::OrderStrategyId>,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
    ) -> crate::OrderStrategyId {
        let _ = joins;
        self.place(symbol, label, side, qty, order, true)
    }
    /// Place a market order on `symbol`, labelled `label`, that fills at THIS bar's close, and answer its
    /// id. DEFAULT: a market order through [`OrderBroker::place`], the live meaning (a bar strategy runs at
    /// the bar's close, so a market order sent then meets it); a simulator that fills a market order at the
    /// NEXT bar's open overrides it.
    fn place_at_close(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        reduce_only: bool,
    ) -> crate::OrderStrategyId {
        self.place(symbol, label, side, qty, OrderPlacement::Market, reduce_only)
    }
    /// Place a reduce-only market order on `symbol`, labelled `label`, sent in reaction to a fill at
    /// `level` to close what is held (the order language's fills-a-day cap), and answer its id. DEFAULT: a
    /// reduce-only market order through [`OrderBroker::place`], the live meaning; a simulator walking the
    /// bar that fill is inside overrides it with the fill measured for that close: at the first point of
    /// the walk at or past `level` on the order's side.
    fn place_close_from_fill(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        level: f64,
    ) -> crate::OrderStrategyId {
        let _ = level;
        self.place(symbol, label, side, qty, OrderPlacement::Market, true)
    }
    /// Whether a reduce-only order placed while nothing is held on its side RESTS, judged only at its
    /// fill. DEFAULT `false`, the live meaning and [`OrderBroker::place`]'s contract: it is refused at
    /// intake, so an exit issued with the entry it protects goes as that entry's OTO child. A
    /// simulator running the reference's backtest-only rule answers `true` (the owner's ruling of
    /// 2026-11-10 on decision 0269's wave 2).
    fn rests_reduce_only_while_flat(&self) -> bool {
        false
    }
    /// Place `legs` as ONE order list on `symbol` (`crate::OrderListLeg`: OTO through `parent`, OCO
    /// or OUO through `contingency` and `linked`, by index), each leg with its label; the list is
    /// judged and refused WHOLE (`crate::build_order_list`). Answers one id per leg, in leg order: a
    /// broker mints them in a row, so leg `k`'s is the first's [`crate::OrderStrategyId::nth`]`(k)`.
    /// Live a list still trades the dispatching series, as before the symbol: it carries the symbol from
    /// the live multi-symbol step.
    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<crate::OrderStrategyId>;
    /// Modify the order `order` names IN PLACE: a new size, a new limit price, a new trigger, each `None`
    /// unchanged. Where each price lands on its kind is `crate::modified_prices`' rule (a stop's one
    /// price is its trigger; a trailing order modifies its size only). An id naming no working order
    /// (never placed, refused, or already ended) is heard `ModifyDenied` (`crate::RefusalOrderDenial::NoSuchOrder`).
    fn modify(
        &mut self,
        order: crate::OrderStrategyId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    );
    /// Cancel the order `order` names, of any kind, a group's leg included; a rebalance's id, or one of its
    /// children's, ends the rebalance. No-op for an id naming no working order.
    fn cancel(&mut self, order: crate::OrderStrategyId);
    /// Refuse an order on `symbol`, labelled `label`, that its caller judged it cannot send: terms only the
    /// caller can read (`vike_tactics`' `.chase()` and `.iceberg(visible)` combinations), and answer its id.
    /// Nothing is sent; the order ends as a terminal [`OrderEventKind::Denied`] (`crate::RefusalOrderDenial::StrategyRefused`)
    /// carrying `error`, the caller's refusal as it travels (its catalog id and params, decision 0319: no words cross),
    /// through the path the broker's own refusals at intake take, so the strategy hears it as it hears any refused
    /// order. `qty` is the order's size, for the refusal's record.
    fn deny(
        &mut self,
        symbol: SymbolId,
        label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> crate::OrderStrategyId;
    /// **REBALANCE the mount to `legs`' target WEIGHTS of its equity** (decision 0312), labelled `label`, on
    /// `options`' terms, and answer its id. The broker records it as a [`crate::RebalanceRequest`] whose legs are its
    /// universe's symbols, so a journal's bytes are what a request named by text wrote:
    /// the engine works it with the one law below both engines (`vike_execution::rebalance`), the reductions first
    /// and the increases sized once every reduction ended, each child the mount's own market order judged as one it
    /// placed by hand. Its own events are heard under its id; each child takes the mount's next id when the law
    /// places it and carries this one as its rebalance's ([`OrderEvent::rebalance_strategy_id`]). One rebalance a
    /// mount: a new one replaces the one in flight. DEFAULT: refused (`crate::RefusalOrderDenial::BrokenRebalance`'s error),
    /// the answer of a broker that works no rebalance (never a silent no-op).
    fn rebalance(
        &mut self,
        label: &str,
        legs: &[(SymbolId, f64)],
        options: crate::RebalanceOptions,
    ) -> crate::OrderStrategyId {
        let _ = (legs, options);
        self.deny(
            SymbolId::OWN,
            label,
            0.0,
            crate::RefusalOrderDenial::BrokenRebalance.error_code(),
        )
    }
    /// **Publish a FORECAST for `symbol`** (book W35): what the strategy
    /// expects of it over [`Forecast::horizon_ms`], beside its orders and independent of them. Nothing
    /// is sent and no order or position is touched: a broker that keeps forecasts RECORDS it with its
    /// [`OrderBroker::now`] as a [`ForecastRow`], under the symbol's text ([`SymbolId::OWN`]'s is the mount's own).
    /// A forecast names a symbol of the strategy's UNIVERSE (decision 0318): one on an id past it (a name outside
    /// it the door answered, [`SymbolId::UNTRADED`]) is REFUSED, nothing recorded, and said once per name at warn
    /// in words naming its text ([`OutsideNames::refuse_forecast`]); declare the symbol in `symbols()` to forecast it.
    /// The simulator keeps every one in the run's result (`vike_analytics::TradingRecord::forecasts`,
    /// saved with the run as `vike_runs::FORECASTS_FILE`); a paper, demo or live mount's core journals
    /// each one (`vike_journal::JournalRecord::Forecast`), which the datahub keeps as the
    /// `kind=exec_forecast` series.
    ///
    /// DEFAULT: nothing is recorded, the answer of a broker that keeps no forecast. A strategy that
    /// publishes none runs exactly as before on every broker.
    fn publish_forecast(&mut self, symbol: SymbolId, forecast: Forecast) {
        let _ = (symbol, forecast);
    }
    /// The AVERAGE ENTRY PRICE of the position in `symbol`, `0.0` when flat: the engine's own book of it,
    /// read beside [`OrderBroker::position`].
    fn average_price(&self, symbol: SymbolId) -> f64;
    /// The run's symbol UNIVERSE, the ids in the run's order: what a strategy that ranks symbols ranks.
    /// DEFAULT: none, a broker with no universe. The simulator answers its run's symbols (a portfolio
    /// mount's, its own first). The live core answers the mount's: its own symbol, then each declared leg
    /// (`Strategy::symbols`, in order). A runtime-loaded Rust strategy's broker answers what its host's
    /// broker answers. A broker that answers a universe answers [`OrderBroker::symbol_name`] for it too.
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(0)
    }
    /// The ONE door from text to a [`SymbolId`]: the first id of [`OrderBroker::symbols`] whose
    /// [`OrderBroker::symbol_name`] is `name`, and `""` the mount's own ([`SymbolId::OWN`]). A name outside the
    /// universe: a broker that keeps a table of them ([`crate::OutsideNames`]: the live core, the simulator, the
    /// sandboxed child) answers that name's own id OUTSIDE the universe, whose verbs are refused in words naming it
    /// and whose reads answer it as not traded, and says so at its first ask; DEFAULT `None`. A strategy calls it
    /// once, at start, and keeps the id: it searches by name, so it never belongs on a per-event path.
    fn symbol(&self, name: &str) -> Option<SymbolId> {
        if name.is_empty() {
            return Some(SymbolId::OWN);
        }
        self.symbols().find(|id| self.symbol_name(*id) == name)
    }
    /// The text of `id`, for a log line, a display or the strategy's own message, never for a decision;
    /// `""` for an id past the universe. DEFAULT `""`: a broker with no universe.
    fn symbol_name(&self, id: SymbolId) -> &str {
        let _ = id;
        ""
    }
    /// The id of a row's symbol (`bar.symbol`, a tick's or a fill's): how a hook that hears several
    /// symbols tells which one its event is. `None` for a symbol outside the universe (a watched
    /// reference). DEFAULT: by its text, [`OrderBroker::symbol_name`]; a broker that holds its universe's
    /// handles answers by handle.
    fn symbol_id(&self, symbol: vike_marketdata::Symbol) -> Option<SymbolId> {
        self.symbols().find(|id| self.symbol_name(*id) == symbol.as_str())
    }

    // --- reads ---
    /// Signed position size in `symbol` (0.0 when flat).
    fn position(&self, symbol: SymbolId) -> f64;
    /// Last mark for `symbol` (the engine's post-fill price; live: the bar close).
    fn price(&self, symbol: SymbolId) -> f64;
    /// Account equity now (cash + Σ pos·price·mult / live: resolver-priced via `resolve_equity`).
    fn equity(&self) -> f64;
    /// Closed bars of `symbol` up to and INCLUDING the current step (no look-ahead).
    fn bars(&self, symbol: SymbolId) -> &[Bar];
    /// Current step index (bars processed so far minus one).
    fn index(&self) -> usize;
    /// Current engine time, epoch milliseconds: in `on_bar`, the bar's CLOSE, where a bar step decides
    /// (`vike_marketdata::interval::bar_close`; on a trade-count series, `"60t"`, the bar's own close, its last trade's
    /// time), live and in a backtest that states its bar length (every harness run does); in every other hook, its
    /// event's own time (a fill's hook, the fill's).
    fn now(&self) -> i64;

    // --- pre-trade liquidity reads (defaulted: an engine with no book answers "I don't know") ---

    /// **What would `qty` units actually cost me right now?** The volume-weighted price of
    /// consuming the resting book best-level-outward — `side` +1 buy (walks asks) / −1 sell
    /// (walks bids).
    ///
    /// This exists because a strategy cannot gate on a price it has no way to see. Without it the
    /// only price surface is [`OrderBroker::price`], a single scalar, and every strategy that sizes off
    /// it is implicitly assuming infinite depth at the top of book. Reading this before ordering
    /// is what lets a strategy refuse a trade whose edge does not survive the liquidity actually
    /// on offer.
    ///
    /// `None` means **the answer is unavailable or the book cannot honour it** — no L2 data for
    /// that symbol, or the displayed depth does not cover `qty`. It is never a price. A strategy
    /// must treat `None` as "do not trade this size", not as "assume the last price": that
    /// distinction is the whole value of the verb. Pair it with [`OrderBroker::depth_within_price`] to
    /// size DOWN to what is available instead of giving up.
    ///
    /// Displayed depth upper-bounds real fill quality (it ignores queue position, hidden size and
    /// the taker's own impact), so this is a bound, not a guarantee. The backtest answers it from
    /// the replayed L2 book with exactly the law its own fill path uses, so a strategy that gates
    /// on this read and then submits gets a fill consistent with what it was told.
    ///
    /// DEFAULT `None`: every existing broker — live, paper, bar-only backtest — is unchanged and
    /// needs no edit. A book-less engine truthfully says it does not know.
    fn quote_vwap(&self, symbol: SymbolId, side: i32, qty: f64) -> Option<f64> {
        let _ = (symbol, side, qty);
        None
    }

    /// **How much could I get without paying worse than `limit_px`?** Total displayed size at
    /// `limit_px` or better (buy: asks at or below; sell: bids at or above).
    ///
    /// The sizing half of [`OrderBroker::quote_vwap`]: a strategy that knows the worst price it can
    /// accept asks this for the quantity that price supports, and submits THAT rather than a size
    /// the market cannot fill. `0.0` — the default, and the honest answer for a book-less engine —
    /// means "nothing available", which correctly sizes such a strategy to no trade.
    fn depth_within_price(&self, symbol: SymbolId, side: i32, limit_px: f64) -> f64 {
        let _ = (symbol, side, limit_px);
        0.0
    }

    /// **How far behind the market is the data I am pricing `symbol` off?** The venue's delay
    /// label for that symbol's stream (decision 0140): real-time, delayed (a stock on an account
    /// without a real-time entitlement), or frozen.
    ///
    /// INFORMATION, never a gate: a strategy may trade off a delayed price, and nothing below it
    /// refuses or holds an order because of the label (`crate::StreamDelay`'s module doc). The label
    /// is recorded with every order the live core passes, so the strategy reading it is about
    /// knowing, not about permission.
    ///
    /// `None` means **no label was stated**: the venue does not label its streams, or the stream has
    /// not yet sent one. DEFAULT `None`, so every existing broker is unchanged; the live broker
    /// answers for its mount's own symbol.
    fn data_delay(&self, symbol: SymbolId) -> Option<crate::StreamDelay> {
        let _ = symbol;
        None
    }

    /// **May I trade `symbol` now, and if not, why?** The [`crate::TradingStatus`] of the account
    /// (the route) `symbol`'s orders go to (decision 0305): its state, the cause when it is not `Active`
    /// and since when. Per symbol, as [`OrderBroker::position`] is, so a leg on another account
    /// (decision 0293) answers that account's. The same value [`Strategy::on_trading_status`] last
    /// delivered for that route: a hook that heard `Halted` never reads `Active` here.
    ///
    /// **`None` is the MOUNT-WIDE status**, what every order of the mount is judged against (decision 0305,
    /// verdict 4): the fold of all its routes and its budget latch, so a leg's halted account refuses an
    /// order on the mount's own route too. `Some(id)` answers that symbol's own route; read
    /// `trading_status(None)` before placing.
    ///
    /// INFORMATION for the strategy: the drain and the gate refuse what the status refuses whatever the
    /// strategy reads. DEFAULT `Active` on no route ([`crate::TradingStatus::default`]), the answer of a
    /// broker that knows no status; the live core, the simulator and a strategy file's host answer it.
    fn trading_status(&self, symbol: Option<SymbolId>) -> crate::TradingStatus {
        let _ = symbol;
        crate::TradingStatus::default()
    }

    /// **What leverage am I held to?** The mount's own cap and the leverage its account's engine margins at
    /// ([`LeverageCeiling`]), so a strategy sizes inside them instead of learning them from a refusal.
    ///
    /// READ ONLY: no verb sets it, the owner's ruling of 2026-11-23 (a cap a strategy could raise is no cap).
    /// INFORMATION for the strategy: the judges refuse what they refuse whatever it reads. DEFAULT
    /// [`LeverageCeiling::default`], no figure in either half: a broker that holds none.
    fn leverage_ceiling(&self) -> LeverageCeiling {
        LeverageCeiling::default()
    }

    /// **Which grid does the pre-trade gate hold `symbol`'s orders to?** The tick, lot and minimum
    /// size / notional the engine's own gate applies ([`crate::Grid`]): live, the gate's limits
    /// (the venue's instrument properties at a demo or live tier, the run profile's `[risk]` on paper);
    /// in a backtest, the instrument data's point-in-time properties. A strategy that would otherwise
    /// send an order the gate rounds or refuses reads it to snap, size or refuse in words first.
    ///
    /// `None` means no grid is known (no instrument data, or a symbol this broker cannot answer for).
    /// DEFAULT `None`, so every existing broker is unchanged.
    fn instrument_grid(&self, symbol: SymbolId) -> Option<crate::Grid> {
        let _ = symbol;
        None
    }

    /// **What is one unit of `symbol`'s quantity worth?** The contract's kind and per-unit factor
    /// ([`crate::ContractValue`], decision 0170) the engine's own ledger books it at: live, the
    /// account's value of the mount's own symbol; in a backtest, the run's per-symbol value. A strategy
    /// that folds its own PnL (`vike_strategy`'s position executor) reads it so a 50-point future
    /// realizes 50 times the price move, and an inverse contract books its PnL in the settle coin.
    ///
    /// `None` means this broker cannot answer for `symbol`. DEFAULT `None`, so every existing broker is
    /// unchanged; a caller that needs a value takes `unwrap_or_default()`, the linear 1.0 unit.
    fn contract_value(&self, symbol: SymbolId) -> Option<crate::ContractValue> {
        let _ = symbol;
        None
    }

    /// **Which market's trading day is `symbol`'s?** (decision 0329) The calendar row its market keeps
    /// ([`crate::MarketDayKind`]), so a higher timeframe the strategy builds (`vike_tactics::HigherTimeframe`, the
    /// frames of `vike_tactics::higher`) is cut by that day, the FX pair's from 17:00 New York, as the harness, the
    /// stores and the core's bar grid cut it. Resolved where the run or the mount starts, from the symbol's row: the
    /// simulator from the harness's kept rows (`vike_simulator::StrategyEngineConfig::market_days`), the live core
    /// from its series calendar (`vike_core::CoreConfig::series_calendar`), a strategy file's host and the strategy
    /// pipe from their broker's answer. Never a name compared per bar.
    ///
    /// DEFAULT [`crate::MarketDayKind::Utc`], the day from 00:00 UTC: a broker that knows no market, and every
    /// symbol no row gives a calendar.
    fn market_day(&self, symbol: SymbolId) -> crate::MarketDayKind {
        let _ = symbol;
        crate::MarketDayKind::Utc
    }

    /// **The last bar of the input `input` that had CLOSED by now** (decision 0271): `input` is the place
    /// ([`InputId::nth`]) of one of the strategy's [`Strategy::inputs`]. A bar of interval `I` opened at
    /// `ts` closes at `ts + I` and is seen by an event at `t` once `ts + I <= t`, so a bar closing
    /// exactly at `t` is seen and the bar in progress at `t` never is. A bar lane's event is the bar's
    /// CLOSE, where the strategy decides (a fill's hook inside the bar sees the inputs as of its open);
    /// a tick lane's is the tick.
    ///
    /// `None` before the input's first bar closes, and for a place past the inputs declared. The last
    /// of [`OrderBroker::input_bars`], which is what a broker answers.
    fn input(&self, input: InputId) -> Option<&Bar> {
        self.input_bars(input).last()
    }

    /// **Every bar of the input `input` that had CLOSED by now, oldest first** (decision 0271): the
    /// history [`OrderBroker::input`] is the last of, under the same as-of rule. It holds what the run loaded
    /// of the input before its window (a backtest reads a higher timeframe's whole stored history, and
    /// a lower or equal one from one of its bars before the window: `vike_backtest`'s input loader),
    /// so a strategy can warm an indicator of the input on its first bar. An input is read by its PLACE,
    /// never its name, so no read searches a list of names and a strategy file's read crosses its ABI as
    /// that number (`vike_rust_strategy::abi`).
    ///
    /// Empty before the input's first bar closes, and for a place past the inputs declared. DEFAULT
    /// empty: a broker that loads no input. The simulator answers it from its as-of view, and a paper or
    /// live mount from the inputs its tradehub reads from the datahub, by the same rule and to the same
    /// depth (`vike_core`'s input view).
    fn input_bars(&self, input: InputId) -> &[Bar] {
        let _ = input;
        &[]
    }

    /// **The WHOLE series of the input `input` this run loaded, the bars still to come included**,
    /// oldest first: every bar [`OrderBroker::input_bars`] holds on the run's LAST event, whatever the
    /// event now (decision 0271's amendment of 2026-11-14). The one read that looks into the future: a
    /// strategy that reads it is better in a backtest than it can ever be live.
    ///
    /// `None` where no whole series is served, which is NOT an empty one: paper and live (the future is
    /// not there), and a backtest whose strategy file's header lets it run beyond a backtest (only
    /// `runs_on = "backtest"` is served, so a file that can mount on paper or live never reads ahead in
    /// its own backtest). DEFAULT `None`: the simulator alone answers it.
    fn input_whole(&self, input: InputId) -> Option<&[Bar]> {
        let _ = input;
        None
    }

    /// **The last row of the perp-metrics input `input` seen by now** (decision 0328, verdict 4): `input` is the place
    /// of a `perp_metrics:VENUE:SYMBOL` name among the strategy's [`Strategy::inputs`]. A row has no width, so it is seen
    /// once `now >= ts`. Its fields are each `None` where no producer set them: a strategy reading the funding rate
    /// looks for the last row whose `funding_rate` is set ([`OrderBroker::perp_metrics`] holds them all).
    ///
    /// `None` before the input's first row, for a place past the inputs declared, and for a place naming a bar input.
    /// The last of [`OrderBroker::perp_metrics`], which is what a broker answers.
    fn perp_metric(&self, input: InputId) -> Option<&PerpMetric> {
        self.perp_metrics(input).last()
    }

    /// **Every row of the perp-metrics input `input` seen by now, oldest first** (decision 0328, verdict 4): the history
    /// [`OrderBroker::perp_metric`] is the last of, one row per `ts` (each field taken from the producer that set it:
    /// `vike_data::perp_metrics_log::merged_by_ts`), under the rule a row is seen once `now >= ts`. It holds what the
    /// run loaded of the series before its window (a backtest reads its whole stored history), so a strategy can warm
    /// a statistic of it on its first bar.
    ///
    /// Empty before the input's first row, for a place past the inputs declared, and for a place naming a bar input
    /// (whose bars [`OrderBroker::input_bars`] answers). DEFAULT empty: a broker that loads no input. The simulator
    /// answers it from its as-of view, and a paper or live mount from the rows its tradehub reads from the datahub.
    fn perp_metrics(&self, input: InputId) -> &[PerpMetric] {
        let _ = input;
        &[]
    }

    /// **The last row of `symbol`'s OWN perp metrics seen by now**: the last of [`OrderBroker::perp_metrics_of`], which
    /// is what a broker answers. `None` where that read is empty.
    fn perp_metric_of(&self, symbol: SymbolId) -> Option<&PerpMetric> {
        self.perp_metrics_of(symbol).last()
    }

    /// **Every row of `symbol`'s OWN perp metrics seen by now, oldest first** (decision 0328's amendment of 2026-12-16):
    /// a strategy that declares the short form `perp_metrics` among its [`Strategy::inputs`] reads ONE series per symbol
    /// of its universe ([`OrderBroker::symbols`]), each that symbol's perp on its own venue, under
    /// [`OrderBroker::perp_metrics`]' rule (a row is seen once `now >= ts`, and the history before the window is in it).
    /// So a basket reads every member's funding without naming one. The symbol-to-series index is built once, where the
    /// run or the mount starts: no read compares a name.
    ///
    /// Empty for a strategy that declared no short form, for a symbol past the universe, and before the series' first
    /// row. DEFAULT empty: a broker that loads no input. The simulator answers it from its as-of view, a paper or live
    /// mount from the rows its tradehub reads for its own symbol and for each declared leg.
    fn perp_metrics_of(&self, symbol: SymbolId) -> &[PerpMetric] {
        let _ = symbol;
        &[]
    }

    /// **Whether this broker's history only GROWS**: every [`OrderBroker::bars`] it answers for a symbol,
    /// every [`OrderBroker::input_bars`] and [`OrderBroker::input_whole`] for an input, and every
    /// [`OrderBroker::closed_trades`], over its whole life, is a prefix of ONE series that never changes,
    /// so a reader that folded an earlier answer keeps the fold and reads only what is past it
    /// (`vike_tactics::Tactics::closed_net`). DEFAULT
    /// `false`: a live mount's view rewrites a bar it already answered (the same bar arriving again, a
    /// lane re-read). The simulator, whose series are fixed at its construction and whose ledger only
    /// appends, answers `true`.
    fn history_only_grows(&self) -> bool {
        false
    }

    /// **The strategy's closed trades so far, in the order the fills closed them**: the run's
    /// closed-trade ledger (`vike_trade_ledger`: one lot per entry fill, first in first
    /// out, each row net of its share of both commissions), as the engine booked it, never a second
    /// booking. A fill's rows are in it before the strategy hears that fill.
    ///
    /// `None` means this broker keeps no closed-trade ledger, which is NOT "no trade closed": the
    /// simulator and a paper, demo or live mount (`vike_core::LiveBroker`) always keep one (an empty
    /// slice before the first close). DEFAULT `None`.
    fn closed_trades(&self) -> Option<&[crate::TradeClosedRow]> {
        None
    }
}

/// The ONE strategy trait, generic over its broker (monomorphized per engine).
///
/// All handlers default to no-ops; implement only what the strategy needs. Handlers are
/// skipped until `index >= warmup()` (the R2 gate) — enforced by the engines, not here.
#[expect(unused_variables)]
pub trait Strategy<B: OrderBroker> {
    fn warmup(&self) -> usize {
        0
    }
    /// The stored series this strategy READS beside its own bars, each by the name it passes to
    /// [`OrderBroker::input`] (decision 0271): `VENUE:SYMBOL:INTERVAL`, or `LANE:VENUE:SYMBOL:INTERVAL`
    /// for a `source=` lane such as a user's CSV import (`user-<label>`); `perp_metrics:VENUE:SYMBOL` for a
    /// perpetual's stored perp metrics, read through [`OrderBroker::perp_metrics`] (decision 0328), and
    /// `perp_metrics` alone for the reader's own symbol's: in a run or a mount of several symbols that is one series
    /// per symbol, each read through [`OrderBroker::perp_metrics_of`]. A backtest plans and loads
    /// each one before it starts and refuses one the store does not hold; a profile's `[inputs]` may
    /// point a name at another series. A live mount reads each from the datahub and is refused by name
    /// when one cannot be read.
    /// Read once, before the run or the mount. Default: none, so every existing strategy is unchanged.
    fn inputs(&self) -> Vec<String> {
        Vec::new()
    }
    /// The symbols this strategy TRADES beside the one it is mounted on, on the mount's own venue: a
    /// live mount declares each as a leg (`vike_core::Mount::symbols`), so its bars reach the
    /// strategy and an order naming it is routed there, while an order naming any other symbol is
    /// refused. A leg on ANOTHER venue's account is named `SYMBOL@venue/LABEL`
    /// ([`crate::accounts::account_keys::parse_leg_name`], decision 0293), the name its orders, reads
    /// and fills carry; the mount binds it, a file names no account. A backtest trades the run's
    /// symbols and reads nothing here. Read once, before the mount.
    /// Default: none, so every existing strategy trades its own symbol alone.
    fn symbols(&self) -> Vec<String> {
        Vec::new()
    }
    /// **The commission this strategy states** (decision 0269 and the owner's ruling of 2026-11-18): the
    /// default of its `commission` param, what a backtest charges each fill unless the run sets that
    /// param; with neither, its venue's commission table by the symbol's kept row (2026-12-25), else none. Live,
    /// the venue charges what it charges. Read once, before the run. Default: none (states nothing).
    fn commission_stated(&self) -> Option<crate::CommissionSchedule> {
        None
    }
    /// **The slippage this strategy states** (the owner's ruling of 2026-11-18, decision 0269's addendum):
    /// the default of its `slippage` param, what a backtest charges unless the run sets that param; there
    /// is no venue table of slippage, so with neither a fill slips nothing.
    /// Read once, before the run. Default: none.
    fn stated_slippage(&self) -> Option<crate::ProfileEngineSlippage> {
        None
    }
    /// **Whether this strategy hears [`Self::on_bar_step`]**: a strategy that overrides the hook answers `true`
    /// here. Read once, before the run or the mount. Default `false`: an engine then builds no step and calls
    /// nothing, so a strategy that has no use for the step costs nothing per bar.
    fn hears_bar_steps(&self) -> bool {
        false
    }
    /// **Whether this strategy hears [`Self::on_order_event`]** (decision 0313): every order of the mount's, or
    /// none. Read once, before the run or the mount, as [`Self::hears_bar_steps`] is; an engine never decides it
    /// per order, by a label or anything else. Fills reach [`Self::on_fill`] either way. Default `true`; a strategy
    /// that reacts to no order event may answer `false`, and its engine then builds and delivers none. Which order
    /// events it hears, all, the ends alone or none, is [`Self::hears`]' to say.
    fn hears_order_events(&self) -> bool {
        true
    }
    /// **What this strategy's per-message and per-order hooks hear** ([`StrategyHears`]): quotes, trades, books,
    /// marks, reference quotes, flow, fills, an order's updates and its ends. Read once, before the run or the
    /// mount, as [`Self::hears_bar_steps`] is. Default [`StrategyHears::ALL`]; a strategy states less with
    /// [`StrategyHears::without`], and an engine then builds no call of a kind it left out: the live core leaves a
    /// mount that hears no quote, trade or book out of its market's tick table, hands it no fill
    /// ([`Self::on_fill`]; its ledger books the fill) and no order event it left out. `vike_tactics::RuleRun`
    /// hears no tick and no order update.
    fn hears(&self) -> StrategyHears {
        StrategyHears::ALL
    }
    /// **The strategy starts.** Backtest: once, before the first bar. Live: before the mount's first hook (at the
    /// boot or at a runtime mount, each start of the node's process a start), and again when the operator RESUMES
    /// a mount its not-active policy `stop` stopped (`vike-trader trade strategy resume`, decision 0305); a mount
    /// restored stopped hears it only at its resume. Its orders meet the gate as any hook's. ⚠ Live, unlike a
    /// backtest:
    /// - **it runs AFTER [`Self::load_state`]**: a field set here overwrites the state a restart restored, so a
    ///   strategy that keeps state initialises it where `load_state` has not;
    /// - **it runs over the restored book**: the positions and the resting orders of before the restart are in
    ///   place, so an opening order placed here is placed again at every restart unless the strategy kept the id
    ///   of the one that rests in its saved state (decision 0313: a restored order comes back under its own id);
    /// - **a start can follow a start**: live calls no [`Self::on_stop`] at a shutdown, an unmount or a restart onto
    ///   another build, only when the not-active policy stops the mount;
    /// - **a sandboxed strategy's crash restart is NOT a start**: the child is opened again with the state it last
    ///   saved and goes on hearing the mount's hooks, as the mount it serves goes on in the node (the node's process
    ///   did not start), so it hears no `on_start` there.
    fn on_start(&mut self, broker: &mut B) {}
    /// Backtest: fires once per symbol per step (bar carries its symbol tag).
    /// Live: fires once per CLOSED bar of the mounted series.
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {}
    /// **The step is over** ([`BarStep`]): every one of this strategy's series with a bar at the step has heard
    /// [`Self::on_bar`], so a basket decides here once, over all of them, instead of guessing the step's end
    /// from a count of bars. Called only when [`Self::hears_bar_steps`] answers `true`, past warmup, right after
    /// the strategy's LAST series with a bar at the step (a portfolio of mounts: each mount's own, so its orders
    /// meet the gate before the next mount's bars, as live drains them; decision 0300 item 4). Its orders are a
    /// bar step's: placed at the step's close, as `on_bar`'s are (a `fill = "close"` strategy's fill at it).
    fn on_bar_step(&mut self, broker: &mut B, step: &BarStep<'_>) {}
    fn on_tick_quote(&mut self, broker: &mut B, q: &TickQuote) {}
    fn on_tick_trade(&mut self, broker: &mut B, t: &TickTrade) {}
    /// L2 book update for the mounted symbol (R8 HFT track). Net-new Rust surface — no Python
    /// twin — so default no-op keeps every existing strategy compiling unchanged.
    fn on_l2_book(&mut self, broker: &mut B, book: &L2Book) {}
    /// An order THIS strategy caused FILLED (fully or partly): it is the mount that minted the order's
    /// order client id that hears it, with the position and equity as they stood after THAT fill.
    /// Live, a fill nobody on this mount asked for — an operator ticket, a reconcile-synthesised
    /// fill, a liquidation, a Polymarket settlement — is NOT delivered here (decision 0116): the
    /// account takes it and `OrderBroker::position` shows it on the next hook. The simulator still fires
    /// this hook for settlement and expiry (the accepted parity gap in that record).
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {}
    /// A feed-health transition for the mounted stream (net-hardening §B): the feed disconnected,
    /// went stale, or recovered (see [`FeedStatus`]). This is the seam a strategy uses to "pull my
    /// quotes when my feed dies" (and resume on recovery). Fires ONLY on a status CHANGE (feed
    /// up↔down) — the data layer's stream-health machine already debounces to one signal per
    /// transition, so this is an OCCASIONAL control event, never a per-market-message call, and
    /// stays off the live core's per-tick hot path. Default no-op keeps every existing strategy
    /// (backtest and live) compiling and behaving unchanged; net-new Rust surface, no Python twin.
    /// A tick replay fires it only when its profile asks (`data.feed_status`): on the mounted series'
    /// recorded stream-health markers, as `vike_simulator::TickEvent::FeedStatus`. The bar engine never
    /// does. Harmless to implement in a portable `impl<B: OrderBroker> Strategy<B>`.
    fn on_feed_status(&mut self, broker: &mut B, status: FeedStatus) {}
    /// **The account's right to trade changed** (decision 0305; see [`crate::TradingStatus`]): delivered
    /// once per route the mount trades on right after [`Self::on_start`] and BEFORE its first data hook, with
    /// the current status (live and the simulator alike), then on every change of that route's status, before the next data hook or
    /// order event the mount sees (so a refusal under the new status never arrives first). A mount with
    /// legs on several accounts hears one per route; [`OrderBroker::trading_status`] answers the same value.
    /// Every change is told, in order, live and in the simulator alike (the owner's В4, 2026-12-01): two changes with
    /// no hook between them (a halt and its resume) are both heard live, as the simulator tells each schedule point.
    /// The event is per ROUTE; orders are judged against the mount-wide status, which
    /// `broker.trading_status(None)` answers ([`OrderBroker::trading_status`]).
    ///
    /// NOT warmup-gated: a safety signal, as `on_feed_status` is. An order sent from here passes the
    /// drain and the gate like any hook's, so one the status refuses is `Denied` with its typed denial,
    /// never silent. Its typical use: pull the quotes outside `Active`, quote again on `Active`. Default
    /// no-op, so every existing strategy behaves as before. The FEED's health is the other axis
    /// ([`Strategy::on_feed_status`]).
    fn on_trading_status(&mut self, broker: &mut B, status: &crate::TradingStatus) {}
    /// A REFERENCE/underlying MARK for a series this strategy WATCHES but is NOT mounted on (see
    /// [`TickMark`]) — the cross-symbol routing seam ("Option B"). The runtime routes a mark of the
    /// strategy's declared underlying symbol (a DIFFERENT symbol than the mounted one — e.g. the
    /// `btcusdt` RTDS spot a Polymarket BTC up/down maker anchors its fair mid on) here. Delivered off
    /// the OCCASIONAL mark-drain lane — an underlying mark drains WITH the venue marks (`drain_market`),
    /// well off the per-tick / per-market-message `p99 < 10µs` event fold, and touches no OMS fold —
    /// only the mounted strategy's hook + any orders it buffers, drained through the one live path. The
    /// broker ctx is built on the strategy's OWN (venue, symbol) — the underlying rides only in `mark`
    /// — so a strategy reads its own position/price and buffers orders exactly as on any other hook.
    /// NOT warmup-gated (an underlying observation is a market fact regardless of bar count, mirroring
    /// `on_feed_status`/`on_fill`).
    ///
    /// Default no-op: a strategy that ignores this hook is entirely UNAFFECTED — every existing
    /// strategy behaves identically, and a mount that declares no underlying is never routed one. Net-new
    /// Rust surface, no Python twin; a tick replay fires it only for a series its profile names
    /// (`[[data.mark]]`, as `vike_simulator::TickEvent::Mark`), the bar engine never. Harmless in a
    /// portable `impl<B: OrderBroker> Strategy<B>`.
    fn on_tick_mark(&mut self, broker: &mut B, mark: &TickMark) {}
    /// An L1 touch from a DECLARED leg on a DIFFERENT VENUE — the cross-EXCHANGE reference-price
    /// seam, and the input a cross-exchange market maker (xEMM) prices its maker quotes off.
    ///
    /// The runtime routes a `TickQuote` here when the mount declared a leg
    /// `MountLeg::at(symbol, venue)` whose venue is NOT the mount's own and the tick matches that
    /// `(venue, symbol)` pair. `venue` names WHICH venue the touch came from — carried as an
    /// argument, not in the tick, because **no tick type carries a venue**: [`TickQuote`] and
    /// [`TickTrade`] carry `symbol` only and `L2Book` carries neither, and stamping a venue onto a
    /// journaled serde payload would be a wire change. Two venues can also legitimately use the
    /// SAME symbol string, so venue attribution cannot be inferred from the payload.
    ///
    /// WHY IT IS A DISTINCT HOOK, NOT `on_tick_quote`. Overloading `on_tick_quote` would make
    /// "which book am I resting in" depend on an operator not typing the same ticker for both legs
    /// — a maker that mistakes the reference venue's touch for its own quotes off its own quotes
    /// and self-references. A distinct hook makes the two lanes structurally disjoint: the runtime
    /// dispatches a tick to EITHER `on_tick_quote` (the mount's OWN venue) or here (a declared
    /// foreign venue), never both.
    ///
    /// THE BROKER IS THE MOUNT'S OWN. The `ctx` is built on the mount's `(venue, symbol)` — its own
    /// engine, its own bars, its own mark — and any order buffered here drains against the mount's
    /// OWN series, exactly as on `on_bar`/`on_tick_quote`. That is load-bearing rather than
    /// incidental: an order placed here is the MOUNT's, routed by the drain's `(venue, symbol)`. Draining
    /// a reference-venue tick on the reference venue's series would route a maker quote to the WRONG
    /// venue — placing the maker's own quote on the venue it meant to hedge on. So a strategy may
    /// safely place/re-price/pull its maker quotes from this hook; it must NOT assume the ctx
    /// describes the venue named by `venue`.
    ///
    /// Delivered off the same per-tick lane `on_tick_quote` rides, so it IS a per-market-message
    /// hook — but only for a mount that declared a foreign-venue leg. A runtime where no mount
    /// declared one never reaches the dispatch at all (one bool read), so the `p99 < 10µs` fold is
    /// untouched for every existing runtime. NOT warmup-gated: a reference touch is a market fact
    /// regardless of the mount's own bar count (mirroring `on_feed_status`/`on_tick_mark`).
    ///
    /// Default no-op: a strategy that ignores this hook is entirely UNAFFECTED, and a mount that
    /// declares no foreign-venue leg is never routed one. Net-new Rust surface, no Python twin; a tick
    /// replay fires it only for another venue's series its profile names (`[[data.reference]]`: a heard
    /// `vike_simulator::TickEvent::Reference`, or a traded leg's own touch,
    /// `vike_simulator::StrategyEngineConfig::reference_legs`), the bar engine never. Harmless in a
    /// portable `impl<B: OrderBroker> Strategy<B>`.
    fn on_tick_quote_reference(&mut self, broker: &mut B, venue: crate::Venue, q: &TickQuote) {}
    /// A per-side FLOW-TOXICITY update for the mounted stream (RTDS wallet-toxicity guard, see
    /// [`FlowToxicity`]): the current normalized toxic-flow intensity on each side of the book. This
    /// is the seam a market maker uses to WIDEN and CUT SIZE on the side toxic (edge-carrying /
    /// size-moving) flow is hitting. Delivered off the OCCASIONAL control lane — the runtime routes a
    /// toxicity reading for the mount's EXACT `(venue, symbol)` here (the toxic tape's asset IS the
    /// mounted token), NOT per market message, so an update folds at toxicity cadence and the
    /// `p99 < 10µs` market/tick fold is untouched (this hook touches NO OMS fold — only the mounted
    /// strategy's reaction + any orders it buffers, drained through the one live path). NOT
    /// warmup-gated (toxic flow is a market fact regardless of bar count, mirroring
    /// `on_feed_status`/`on_tick_mark`).
    ///
    /// Default no-op: a strategy that ignores this hook is entirely UNAFFECTED — every existing
    /// strategy behaves identically, and a mount fed no toxicity is never routed one. Net-new Rust
    /// surface, no Python twin; the tick engine fires it on a `vike_simulator::TickEvent::Flow` its
    /// caller supplies (no store keeps a toxicity series, so no profile names one), the bar engine
    /// never. Harmless in a portable `impl<B: OrderBroker> Strategy<B>`.
    fn on_flow_toxicity(&mut self, broker: &mut B, flow: FlowToxicity) {}
    /// An order-lifecycle transition for one of THIS strategy's orders — the venue ACCEPTED /
    /// REJECTED / CANCELED / EXPIRED it, the `RiskGate` DENIED it, or it FILLED COMPLETELY (see
    /// [`OrderEvent`]). This is the seam a position/order manager (e.g. a `PositionExecutor`
    /// harness) uses to drive retry / refresh / early-abort off a reject or cancel it would
    /// otherwise only infer from a fill timeout — and to detect a venue cancel it could not see at
    /// all — and the seam a strategy uses to free the slot an order held, by the id its placing verb
    /// returned ([`OrderEvent::order_strategy_id`]).
    ///
    /// ⚠ The FILL ITSELF is not delivered here: the executed quantity, price and the resulting
    /// position/equity stay on the richer [`Strategy::on_fill`] path (post-dedup, per-fill
    /// snapshot), which fires FIRST and is unchanged. What [`OrderEventKind::Filled`] adds is the
    /// ORDER's death — the fact `on_fill` structurally cannot carry, and the one that makes all
    /// three ways a resting order dies arrive through ONE hook with ONE shape.
    ///
    /// Delivered off the OCCASIONAL order-outcome lane: the runtime routes each transition to the
    /// mount that MINTED the order — the SAME routing `on_fill` uses; an order no mount minted reaches
    /// none (decision 0116), and a mount whose [`Self::hears_order_events`] answers `false` hears none of
    /// its own — so this is OFF the per-tick / per-market-message hot path. An order event folds at ORDER cadence (a
    /// submit reply / a cancel), never per quote or bar, so the `p99 < 10µs` market/tick fold is
    /// untouched. NOT warmup-gated (an order outcome is an account fact regardless of bar count,
    /// mirroring `on_fill`). Because the live core is single-writer, this hook runs on the SAME core
    /// thread as the tick handlers, so any order it buffers drains through the one live path exactly
    /// like `on_fill`'s.
    ///
    /// Default no-op: a strategy that ignores this hook is entirely UNAFFECTED — SpreadMaker and
    /// every existing strategy behave identically. Net-new Rust surface, no Python twin; harmless in
    /// a portable `impl<B: OrderBroker> Strategy<B>`. The backtest engines fire it for the orders placed
    /// through [`OrderBroker`] alone (their end, delivered before the next bar: `OrderBrokerSimulator`'s bar
    /// lane), so a strategy that places none never hears it there.
    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {}
    /// **An account rule of `[risk]` cut this strategy's order before it left** (`crate::AccountRules`: the account's
    /// open-risk ceiling, the mount's drawdown size cut): `order` is the id its placing verb returned (or a modify
    /// named), `asked` the size the strategy asked for and `sent` the size the order went out with, the one its fills
    /// and its journal record carry. The order works on with `sent`; a refused order is no cut (its `Denied` is an
    /// order event). Heard before the order's own first event, never inside the hook whose order it was; orders it
    /// buffers drain through the one live path. The words for a person are `crate::NoteOrderResized`'s
    /// (`order.risk.resized`), rendered where shown. Only the core's engines cut (live and its backtest alike); the
    /// simulator states no account rule, so it never calls it. Default no-op: a strategy that sizes its exits from its
    /// fills (`vike_tactics`' lots) needs nothing more. RUST-NATIVE, no Python twin (sdk-17).
    fn on_order_resized(
        &mut self,
        broker: &mut B,
        order: crate::OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
    }
    /// A LIVE PARAMETER update for the mounted strategy (the live-parameter plane). Delivered off
    /// an OCCASIONAL control lane (a GUI/operator re-tune, not a market message — the runtime's
    /// `Command::UpdateParams`), so it is off the per-tick hot path and touches NO OMS fold. The
    /// strategy hot-swaps its own tunables from `params` — typically by matching its own
    /// [`StrategyParams`] variant and ignoring any other — and the new values take effect on its
    /// NEXT tick (a re-price rides the existing modify-in-place path, so resting orders / queue
    /// position are preserved; nothing is canceled just because a knob changed).
    ///
    /// Default no-op: a strategy that ignores this hook is entirely UNAFFECTED — there is no
    /// behavior change until an update is actually sent. Because the live core is single-writer
    /// (this hook and the tick handlers run on the SAME core thread, serialized through the one
    /// ingest queue), the swap is a plain `&mut self` field set — no lock, no arc-swap, and so NO
    /// per-tick read cost is added on the hot path. Net-new Rust surface, no Python twin; a
    /// live-only signal the backtest engines never fire, harmless in a portable `impl<B: OrderBroker>`.
    fn on_strategy_params(&mut self, broker: &mut B, params: &StrategyParams) {}
    /// The READ side of the live-parameter plane: this strategy's CURRENT live tunables, or `None`
    /// when it publishes none. The exact inverse of [`Strategy::on_strategy_params`] — what comes
    /// back is the bag that hook would consume, so an operator surface can read-modify-write one
    /// knob without re-typing (and thereby silently reverting) the rest.
    ///
    /// The AUTHORITY must be the strategy's own live fields, never an echo of the last bag it was
    /// handed: an implementor that transforms what it was given (as the `SpreadMaker` file does —
    /// it strips the A-S sub-bag into a live estimator and re-attaches it on read, which may have
    /// CLAMPED it) would otherwise report a value nobody holds. A clamp showing up in the read-back
    /// is information; a cached input reporting it away is the declared-but-unread failure this
    /// workspace engineers against.
    ///
    /// Default `None`, the [`Strategy::on_strategy_params`] precedent verbatim: a strategy that
    /// ignores this hook is entirely UNAFFECTED. `None` is a FIRST-CLASS answer rather than a gap —
    /// the mounts that can answer this read are exactly the mounts `Command::UpdateParams` can
    /// address, so a strategy with no [`StrategyParams`] variant (a registry strategy mounted by
    /// name off a free-form TOML table) is honestly unreadable AND unwritable by this plane.
    ///
    /// Called off the COLD path only — the runtime fills it at the coalesced snapshot publish
    /// (`vike_core`'s `mount_views`), never on the per-message fold. It takes `&self` and returns an
    /// OWNED value, so an implementor whose params are expensive to materialise would pay that at
    /// every publish; every implementor today is a plain struct copy.
    fn params(&self) -> Option<StrategyParams> {
        None
    }
    /// **The strategy stops.** Backtest: once, when the run is over (its orders land in a book no bar comes to),
    /// or when the run's not-active policy `stop` stopped it. Live: when the mount's not-active policy `stop` stopped
    /// it (decision 0305); the mount is stopped FIRST, so what this sends may close, never open (an opening order is
    /// refused by name, a covered reduce passes, in every executor alike), and no hook follows until an operator
    /// resumes the mount, which hands [`Self::on_start`] again: a strategy that releases state here gets it back
    /// there. An unmount or a shutdown calls it never.
    fn on_stop(&mut self, broker: &mut B) {}
    /// Serialize this strategy's durable state (e.g. a market-maker's circuit-breaker counters +
    /// estimator) so it can survive a process restart, or `None` if it has nothing to persist —
    /// the default, so every existing strategy is unaffected. The runtime calls this at a
    /// checkpoint cadence it owns; the strategy owns the shape of its state entirely, encoding its own
    /// serde types with [`StrategyState::of`] (msgpack with field names, `ABI_VERSION` 15).
    fn save_state(&self) -> Option<StrategyState> {
        None
    }
    /// Restore durable state previously returned by [`Strategy::save_state`] (e.g. on mount after
    /// a restart), read back with [`StrategyState::read`]; a state saved as JSON before still reads
    /// ([`StrategyState::from_json_value`]). `Err` ([`StrategyStateRefusal`], sdk-7) is the strategy REFUSING
    /// the state in its own words (one it cannot read, another version of its own), having applied none of it:
    /// the caller reports it, naming the mount, and the strategy runs from the state it was built with.
    /// Default `Ok(())`, so a strategy that never saves state accepts and is unaffected.
    fn load_state(&mut self, state: &StrategyState) -> Result<(), StrategyStateRefusal> {
        Ok(())
    }
    /// **What this strategy's hooks FAILED with so far** ([`StrategyFailures`]): read once, after a
    /// backtest's run, into its record and report. Answered by what RUNS a strategy, never by the
    /// strategy itself: a `.rs` file's host counts the hooks it dispatched that failed (a user file may not
    /// override this, `vike_rust_strategy::host::UNWIRED_HOOKS`), a `.rhai` script its fail-safe's errors.
    /// Default: none, which a strategy that cannot fail answers truly.
    fn failures(&self) -> StrategyFailures {
        StrategyFailures::default()
    }
}

/// A boxed strategy is a strategy: every hook forwards to the inner `dyn Strategy<B>` through
/// one deref. This is what lets the live side box a strategy (`Box<dyn Strategy<LiveBroker> +
/// Send>`, per the module doc) and the backtest harness (`vike-backtest`'s
/// `run::strategy_builder`) hand back a `Box<dyn Strategy<OrderBrokerSimulator>>` from a profile — neither
/// caller needs to know or care that the strategy underneath is boxed. NOT feature-gated: this
/// is a general blanket utility, not an HFT-only or live-only seam, and it does not touch the
/// generic monomorphized backtest hot loop (nothing calls it there unless a strategy is
/// deliberately boxed).
impl<B: OrderBroker> Strategy<B> for Box<dyn Strategy<B>> {
    fn warmup(&self) -> usize {
        (**self).warmup()
    }
    fn inputs(&self) -> Vec<String> {
        (**self).inputs()
    }
    fn symbols(&self) -> Vec<String> {
        (**self).symbols()
    }
    fn commission_stated(&self) -> Option<crate::CommissionSchedule> {
        (**self).commission_stated()
    }
    fn stated_slippage(&self) -> Option<crate::ProfileEngineSlippage> {
        (**self).stated_slippage()
    }
    fn hears_bar_steps(&self) -> bool {
        (**self).hears_bar_steps()
    }
    fn hears_order_events(&self) -> bool {
        (**self).hears_order_events()
    }
    fn hears(&self) -> StrategyHears {
        (**self).hears()
    }
    fn on_start(&mut self, broker: &mut B) {
        (**self).on_start(broker)
    }
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        (**self).on_bar(broker, bar)
    }
    fn on_bar_step(&mut self, broker: &mut B, step: &BarStep<'_>) {
        (**self).on_bar_step(broker, step)
    }
    fn on_tick_quote(&mut self, broker: &mut B, q: &TickQuote) {
        (**self).on_tick_quote(broker, q)
    }
    fn on_tick_trade(&mut self, broker: &mut B, t: &TickTrade) {
        (**self).on_tick_trade(broker, t)
    }
    fn on_l2_book(&mut self, broker: &mut B, book: &L2Book) {
        (**self).on_l2_book(broker, book)
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        (**self).on_fill(broker, fill)
    }
    fn on_feed_status(&mut self, broker: &mut B, status: FeedStatus) {
        (**self).on_feed_status(broker, status)
    }
    fn on_trading_status(&mut self, broker: &mut B, status: &crate::TradingStatus) {
        (**self).on_trading_status(broker, status)
    }
    fn on_tick_mark(&mut self, broker: &mut B, mark: &TickMark) {
        (**self).on_tick_mark(broker, mark)
    }
    fn on_tick_quote_reference(&mut self, broker: &mut B, venue: crate::Venue, q: &TickQuote) {
        (**self).on_tick_quote_reference(broker, venue, q)
    }
    fn on_flow_toxicity(&mut self, broker: &mut B, flow: FlowToxicity) {
        (**self).on_flow_toxicity(broker, flow)
    }
    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        (**self).on_order_event(broker, event)
    }
    fn on_order_resized(
        &mut self,
        broker: &mut B,
        order: crate::OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        (**self).on_order_resized(broker, order, asked, sent)
    }
    fn on_strategy_params(&mut self, broker: &mut B, params: &StrategyParams) {
        (**self).on_strategy_params(broker, params)
    }
    fn on_stop(&mut self, broker: &mut B) {
        (**self).on_stop(broker)
    }
    fn params(&self) -> Option<StrategyParams> {
        (**self).params()
    }
    fn save_state(&self) -> Option<StrategyState> {
        (**self).save_state()
    }
    fn load_state(&mut self, state: &StrategyState) -> Result<(), StrategyStateRefusal> {
        (**self).load_state(state)
    }
    fn failures(&self) -> StrategyFailures {
        (**self).failures()
    }
}

pub mod maker_params;
pub mod xemm_params;

pub use xemm_params::XemmParams;

// Re-exported so the split moved no public path: `vike_model::strategy::SpreadMakerParams` and
// `vike_model::SpreadMakerParams` (via lib.rs) both still resolve, as they did when these types
// were inline in this file.
pub use maker_params::{
    AsParams, HorizonMode, KappaMode, LadderLevel, LadderOffsetUnit, LadderParams,
    LadderSizeProfile, PriceDomain, QuoteStyle, RefreshTolerance, ReservationModel, RewardParams,
    SpreadMakerParams, SpreadModel, SpreadSource, ToxicityParams, VarianceMode,
};
/// The typed, serde-friendly payload of a live-parameter update — the runtime routes one of these
/// to a mounted strategy and calls [`Strategy::on_strategy_params`]. A tagged union (one variant per
/// tunable strategy family) that a strategy MATCHES its own arm of and ignores the rest: a typed
/// alternative to a stringly-typed blob, and additive — a new strategy adds a variant without
/// disturbing the others (an externally-tagged enum, so a journal predating a variant simply never
/// carries it; old payloads still decode). It is journaled with its `Command`, so every variant is
/// serde.
// A live-parameter update is constructed one-at-a-time on a manual tune and journaled with its
// Command — never held in bulk on any hot path — so the size disparity between the maker-params
// variant and the smaller controller variant is immaterial; boxing would add an allocation per
// param update for no real benefit.
#[expect(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum StrategyParams {
    /// New tunables for the `SpreadMaker` market maker.
    SpreadMaker(SpreadMakerParams),
    /// New tunables for a `vike_strategy::ControllerHarness` mount (the controller → `PositionExecutor`
    /// live-params plane, position-executor stage 6): the harness post-exit cooldown + the
    /// controller's intent template (size / triple barrier) + the reference controller's decision
    /// knob. Consumed by `vike_strategy::ControllerHarness::on_strategy_params`, which hot-swaps the
    /// controller's tunables and the harness cooldown atomically and bumps its epoch. Additive —
    /// mirrors [`Self::SpreadMaker`]; a journal predating it never carries this variant.
    PositionController(crate::strategy::triple_barrier::PositionControllerParams),
    /// New tunables for the CROSS-EXCHANGE maker (the `XemmMaker` file). Additive, exactly like the
    /// two above: this enum is externally tagged, so a journal predating this variant simply never
    /// carries it and old payloads still decode.
    ///
    /// The two SYMBOLS an xEMM trades are deliberately NOT in the payload — they are mount
    /// IDENTITY, held on the maker outside its config bag, so a live re-tune can widen the edge or
    /// cut size but can never repoint a leg while an unhedged position is open.
    Xemm(XemmParams),
    /// New tunables for ANY strategy, as the key/value bag its `from_params` reads (the same
    /// [`crate::params::Params`] a profile's `[strategy.params]` table is, serde-identical to its
    /// TOML, decision 0145). A strategy outside the three typed families is live-tunable by
    /// re-reading its knobs from this bag in `on_strategy_params` and returning its current bag from
    /// `params()`. Additive like the arms above: a journal predating it never carries it.
    Params(crate::params::Params),
}

#[cfg(test)]
mod order_event_tests;

#[cfg(test)]
mod place_on_terms_tests;

/// A minimal recording [`OrderBroker`] test double — the shared mock the strategy-layer
/// tests drive (`vike-strategy`'s position-executor + controller machine tests, `vike_execution::emulated`'s
/// law, and this crate's own boxed-forwarding test below). It captures every order verb, and lets a
/// test script `now`/`price`/`position`/`equity` and the instrument's grid and contract value; the rest of the
/// reads are inert. Consolidated here — the [`OrderBroker`]
/// trait's home — from the near-identical per-crate copies (Phase 4 test-support consolidation) so a
/// new strategy-layer test inherits it instead of re-declaring a broker. Gated behind `test-support`
/// (compiled only under `cfg(test)` or when a consumer enables `vike-model/test-support` as a
/// dev-dependency), so a default build never sees it.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct OrderBrokerMock {
    /// Engine clock returned by [`OrderBroker::now`], epoch ms.
    pub now: i64,
    /// Last mark returned by [`OrderBroker::price`].
    pub price: f64,
    /// Signed position returned by [`OrderBroker::position`] of every symbol.
    pub pos: f64,
    /// Returned by [`OrderBroker::equity`] (`0.0` by default, the inert answer).
    pub equity: f64,
    /// Every [`OrderBroker::place`] captured as `(symbol, label, side, qty, order, reduce_only)`, the
    /// three verbs whose default goes through it included, an unlabelled one (`""`) too. The `k`-th
    /// minted id of [`Self::ids`] is the order's: places (on terms too), group legs and denies share one counter.
    pub placed: Vec<(SymbolId, String, i32, f64, OrderPlacement, bool)>,
    /// Every [`OrderBroker::place_on_terms`] captured as `(symbol, label, side, qty, order, reduce_only, terms)`,
    /// plain terms too: the mock takes every term, as an engine that works them does.
    pub placed_on_terms: Vec<(SymbolId, String, i32, f64, OrderPlacement, bool, crate::OrderTerms)>,
    /// Every [`OrderBroker::deny`] captured as `(label, error)`.
    pub denied: Vec<(String, vike_errors::ErrorCode)>,
    /// Every [`OrderBroker::place_group`] captured whole.
    pub groups: Vec<Vec<(String, OrderListLeg)>>,
    /// Every [`OrderBroker::modify`], as `(id, new_qty, new_price)`.
    pub modified: Vec<(crate::OrderStrategyId, Option<f64>, Option<f64>)>,
    /// Every [`OrderBroker::cancel`], by id.
    pub cancelled: Vec<crate::OrderStrategyId>,
    /// The mount's counter: every placing verb mints its id here, as a real broker does.
    pub ids: crate::OrderStrategyIds,
    /// [`OrderBroker::instrument_grid`] of every symbol.
    pub grid: Option<crate::Grid>,
    /// [`OrderBroker::contract_value`] of every symbol (`None`: the broker does not say).
    pub value: Option<crate::ContractValue>,
    /// Every [`OrderBroker::publish_forecast`] captured as `(symbol, forecast)`.
    pub forecasts: Vec<(SymbolId, Forecast)>,
    /// [`OrderBroker::trading_status`] of every symbol (`Active` by default).
    pub status: crate::TradingStatus,
    /// [`OrderBroker::leverage_ceiling`] (no figure by default).
    pub leverage: LeverageCeiling,
    /// The universe's names, [`OrderBroker::symbol_name`] of each id of [`OrderBroker::symbols`] (none by
    /// default: only [`SymbolId::OWN`] has an id, by [`OrderBroker::symbol`]'s `""`).
    pub symbols: Vec<String>,
}

#[cfg(any(test, feature = "test-support"))]
impl OrderBrokerMock {
    /// A broker whose clock starts at `now` — for tests that must stamp a submit time BEFORE the
    /// first `start` (so refresh/backoff timers key off it). Avoids the `field_reassign_with_default`
    /// lint an immediate `b.now = ..` after `default()` would trip.
    pub fn at(now: i64) -> Self {
        OrderBrokerMock { now, ..Default::default() }
    }

    /// Every submission, of any kind: "did the strategy route ANY order".
    pub fn submits(&self) -> usize {
        self.placed.len()
    }
}

/// The seam over an inert book, so any strategy written over [`OrderBroker`] (an order-language
/// rule, a Rhai script whose `on_bar` takes `strategy`, `vike_execution::emulated`'s law) mounts on it.
#[cfg(any(test, feature = "test-support"))]
impl OrderBroker for OrderBrokerMock {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> crate::OrderStrategyId {
        self.placed.push((symbol, label.to_string(), side, qty, order, reduce_only));
        self.ids.mint()
    }
    fn place_on_terms(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
        terms: crate::OrderTerms,
    ) -> crate::OrderStrategyId {
        self.placed_on_terms.push((
            symbol,
            label.to_string(),
            side,
            qty,
            order,
            reduce_only,
            terms,
        ));
        self.ids.mint()
    }
    fn place_group(
        &mut self,
        _symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<crate::OrderStrategyId> {
        let ids = legs.iter().map(|_| self.ids.mint()).collect();
        self.groups.push(legs);
        ids
    }
    // shortcut: a modify's trigger is not recorded; widen `modified` when a test modifies one
    fn modify(
        &mut self,
        order: crate::OrderStrategyId,
        qty: Option<f64>,
        price: Option<f64>,
        _trigger: Option<f64>,
    ) {
        self.modified.push((order, qty, price));
    }
    fn cancel(&mut self, order: crate::OrderStrategyId) {
        self.cancelled.push(order);
    }
    fn deny(
        &mut self,
        _symbol: SymbolId,
        label: &str,
        _quantity: f64,
        error: vike_errors::ErrorCode,
    ) -> crate::OrderStrategyId {
        self.denied.push((label.to_string(), error));
        self.ids.mint()
    }
    fn publish_forecast(&mut self, symbol: SymbolId, forecast: Forecast) {
        self.forecasts.push((symbol, forecast));
    }
    fn average_price(&self, _symbol: SymbolId) -> f64 {
        0.0
    }
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.symbols.len())
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.symbols.get(id.index()).map_or("", String::as_str)
    }
    fn position(&self, _symbol: SymbolId) -> f64 {
        self.pos
    }
    fn price(&self, _symbol: SymbolId) -> f64 {
        self.price
    }
    fn equity(&self) -> f64 {
        self.equity
    }
    fn bars(&self, _symbol: SymbolId) -> &[Bar] {
        &[]
    }
    fn index(&self) -> usize {
        0
    }
    fn now(&self) -> i64 {
        self.now
    }
    fn instrument_grid(&self, _symbol: SymbolId) -> Option<crate::Grid> {
        self.grid
    }
    fn contract_value(&self, _symbol: SymbolId) -> Option<crate::ContractValue> {
        self.value
    }
    fn trading_status(&self, _symbol: Option<SymbolId>) -> crate::TradingStatus {
        self.status
    }
    fn leverage_ceiling(&self) -> LeverageCeiling {
        self.leverage
    }
}

#[cfg(test)]
mod boxed_strategy_tests;
