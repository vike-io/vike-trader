//! `ma_cross` — the fixture strategy `tests/equivalence.rs` drives down BOTH mechanisms.
//!
//! This file is an ORDINARY user strategy: it obeys the entry-file contract (a file exporting
//! `events<B: OrderBroker + 'static>(&vike_model::params::Params) -> Box<dyn Strategy<B> + Send>`),
//! it imports only crates the user-facing API surface declares, and it has no idea FFI exists. That
//! is the whole point: the
//! equivalence test compiles THESE EXACT BYTES twice — once as a `#[path]` module of the test
//! binary and once as the cdylib
//! template's module by the real builder — and compares what the two produced.
//!
//! ⚠ **It is deliberately NOT a buy-and-hold.** A strategy that submits one order on bar 1 and
//! never reads the broker again would agree across the two mechanisms for reasons that say
//! nothing about them: it exercises one `place` thunk and no arithmetic at all. This one
//! folds a running float sum into two simple moving averages, flips a SIGNED target position on
//! every crossing, and sizes that target from three separate reads back across the broker vtable
//! (`price`, `equity`, `position`) — so the comparison covers four of the fifteen `BrokerVTableAbi`
//! thunks, the host's bar lent on every bar, the `warmup` export, and a float fold whose result
//! decides both the DIRECTION and the SIZE of every order.
//!
//! ⚠ **It used to implement `on_bar` and `warmup` AND NOTHING ELSE, and that was a constraint of
//! the STRATEGY FILE rather than of the strategy** — `StrategyVTableAbi` carried exactly those two, so a
//! fixture implementing `on_fill` would have diverged for a reason already written down. At
//! `ABI_VERSION` 3 that constraint is gone, and this file now overrides every hook the vtable
//! carries. Each override is written to CHANGE BEHAVIOUR rather than merely to be present,
//! because the proof is a bit-for-bit comparison of what the two mechanisms TRADED: a hook that
//! arrived but changed nothing would be indistinguishable from a hook that never arrived.
//!
//! **What each override puts at stake**, so a reader can tell what a red run is telling them:
//!
//! | hook | how a failure to deliver it shows up |
//! |---|---|
//! | `warmup` | the R2 gate opens at a different bar; every index shifts |
//! | `on_start` | `armed` stays false and the strategy trades NOTHING at all |
//! | `on_bar` | the SMA fold never advances |
//! | `on_fill` | `percent_scale` never shrinks, so every order after the first fill is sized wrong |
//! | `on_tick_quote` | the tick lane's whole fold is empty — no trades at all |
//! | `on_tick_trade` | the print never reaches the fold; the SMA runs on quotes alone |
//! | `on_l2_book` | `book_bias` stays 0 and every tick-lane order is sized wrong |
//! | `on_stop` | the parting order is absent from the engine's `pending` list |
//! | `inputs` | the run loads no input for it, so [`input_scale`] stays 1.0 and every order's SIZE differs |
//!
//! ⚠ **And it reads the two broker reads `ABI_VERSION` 6 forwards** (decision 0271), each switched
//! off by an ordinary params reading (no `input` key, `ledger_gain = 0`) so `tests/equivalence.rs`
//! proves each contribution non-empty the way it proves the two crates' below:
//!
//! | read | how a failure to deliver it shows up |
//! |---|---|
//! | `OrderBroker::input` and `OrderBroker::input_bars` (the input it declares) | [`input_scale`] stays 1.0: every order's SIZE differs |
//! | `OrderBroker::closed_trades` | [`ledger_scale`] stays 1.0 (`None` is "no ledger"): every order after the first close is sized differently |
//!
//! ⚠ **It also reaches the OTHER TWO crates the user-facing API surface declares**, and that is
//! the whole content of the design's open question 3. A manifest that merely LISTS
//! `vike-strategy` and `vike-indicators` proves nothing — an unnamed crate is dead code the
//! linker drops, so the strategy file would build, load and agree while resolving neither. So:
//!
//! | crate | what this file actually reaches | how a failure to deliver it shows up |
//! |---|---|---|
//! | `vike_indicators` | the CATALOG, by name — `registry::make_with("rsi", …)`, advanced on every bar AND every tick | `rsi_scale` stays 1.0 and every order's SIZE differs from the run with it on |
//! | `vike_strategy` | the CONTROLLER framework — a `vike_strategy::Controller` (`MomentumController`, copied verbatim from the shipped `strategies/trend/momentum.rs`) answering a `vike_strategy::PositionExecutorIntent`, invited at every decision point | `controller_scale` stays 1.0; same, and the intent's SIDE and QTY both feed the multiplier |
//!
//! Each is switched OFF by an ordinary params reading (`rsi_period = 0`, no `[controller]`
//! table), which is what lets `tests/equivalence.rs` prove the contributions are non-empty by
//! running the compiled half twice and requiring the two trade lists to DIFFER — rather than by
//! asserting that a `use` line is present.
//!
//! ⚠ The six LIVE-ONLY hooks (`on_feed_status`, `on_tick_mark`, `on_tick_quote_reference`, `on_flow_toxicity`,
//! `on_order_event`, `on_strategy_params`) are implemented too, but the equivalence tape never makes
//! the engine fire them (the first four are heard only on events a run's caller supplies beside its
//! market, `vike_simulator::TickEvent`'s heard variants, which the tape carries none of). They are
//! therefore written to submit a SELF-DESCRIBING order through the broker
//! (`"<hook>:<payload>"`), which is the only channel a strategy file has back to its host, so
//! `tests/equivalence.rs`'s narrower witnesses can dispatch them directly against a real built
//! `.so` and read back exactly which hook fired with exactly which payload. That is a weaker
//! proof than the equivalence comparison and the test says so where it lives.
//!
//! ⚠ Those six PLACE ON A FABRICATED SYMBOL, which `OrderBrokerSimulator` refuses by name (no symbol of the
//! run). That is harmless only because no backtest run of this fixture calls them — the same fact
//! that makes them unprovable by the equivalence comparison. A witness that drives one of them must
//! therefore use a broker of its own, never an `OrderBrokerSimulator`, and the ones in `tests/equivalence.rs`
//! do. ⚠ **Since `ABI_VERSION` 18 an engine delivers `on_order_event` for EVERY order of a mount that hears
//! them** (decision 0313: no order is unheard by its label any more), so this fixture answers
//! `hears_order_events` `false`, the answer that is not the trait's default: the engine then fires none, and the
//! live-only witness compares the declaration the file states with the one the source compiled in states.
//!
//! ⚠ **The four hooks `ABI_VERSION` 8 wired (`symbols`, `params`, `save_state`, `load_state`) are
//! implemented too**, and no backtest engine calls them either: `symbols` names the legs a live
//! mount declares, and the other three serve the live parameter plane and a restart. Each answers
//! from the strategy's own fields (`load_state` restores two of them), so the narrower witness
//! (`tests/equivalence/live_only.rs`) compares what the strategy file answers with what the same
//! source compiled in answers, before and after a `load_state`. **`commission_stated` and `stated_slippage`
//! (`ABI_VERSION` 13) likewise**: a backtest's harness reads them before the run, never the engine, so
//! the same witness compares them.
//!
//! ⚠ **No `Cargo.toml` sits beside this file, deliberately.** `tests/load_refusals.rs`'s fixture
//! builder walks `tests/fixtures/*` and skips any directory without one, so this fixture costs
//! that test binary nothing.

use vike_indicators::Indicator;
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::params::{ParamValue, Params};
use vike_model::{
    FeedStatus, Fill, FlowToxicity, InputId, OrderBroker, OrderEvent, OrderEventKind,
    OrderPlacement, PositionControllerParams, Strategy, StrategyParams, SymbolId, TickMark,
    TradeClosedRow, TradingState, TradingStatus, TripleBarrier, Venue,
};
use vike_strategy::{Controller, PositionExecutorIntent};

/// A market order through the one broker interface: untagged, so it fills and is heard exactly as
/// the retired `submit_market` was (`OrderBroker::place`'s doc).
fn market<B: OrderBroker>(broker: &mut B, symbol: SymbolId, side: i32, qty: f64) {
    broker.place(symbol, "", side, qty, OrderPlacement::Market, false);
}

/// A live-only hook's witness: a market order on the mount's own symbol whose LABEL is `what`, the hook and
/// its payload (a symbol is an id since `ABI_VERSION` 20, so the evidence rides the label).
fn witness<B: OrderBroker>(broker: &mut B, what: &str, side: i32, qty: f64) {
    broker.place(SymbolId::OWN, what, side, qty, OrderPlacement::Market, false);
}

/// A dual-SMA crossover holding a signed, equity-scaled target position.
pub struct MaCross {
    fast: usize,
    slow: usize,
    /// Fraction of equity the target notional is sized at, signed by the crossover.
    percent: f64,
    /// Every close this instance has been shown, in order — the fold input. On the bar lane it is
    /// fed by `on_bar`; on the tick lane by `on_tick_quote` and `on_tick_trade` together.
    closes: Vec<f64>,
    /// `-1` short, `0` flat, `1` long: the position this strategy currently WANTS.
    signal: i32,
    /// Set by `on_start`. Until it is true this strategy submits nothing at all, so a mechanism
    /// that never delivered `on_start` produces an EMPTY trade list rather than a subtly
    /// different one — the loudest failure available for a hook whose payload is nothing.
    armed: bool,
    /// Set by `on_trading_status` while the account is `Active` (decision 0305): ENTRIES wait for it, so a
    /// mechanism that never delivered the start tell trades nothing, as for `armed`.
    trading: bool,
    /// How many fills this instance has been told about, capped where it is consumed.
    fills: usize,
    /// How many of those were BUYS — the fill's `side`, read rather than counted past.
    buy_fills: usize,
    /// The running filled QUANTITY — the fill's `size`, read for its magnitude rather than only
    /// for being positive. Both feed `percent_scale` below.
    filled_units: f64,
    /// The order-size multiplier `on_fill` walks down — the behaviour change that makes a
    /// delivered fill distinguishable from an undelivered one.
    percent_scale: f64,
    /// Top-of-book size bias in `[-1, 1]`, read out of `on_l2_book`'s best bid/ask. Scales
    /// tick-lane order size, so a book that never arrived shows up as a different trade list.
    book_bias: f64,
    /// The id of the last symbol a market hook delivered (`OrderBroker::symbol_id` of its row), `None` before
    /// one or for a row naming none the broker trades. `on_stop` has no payload of its own, so the parting order
    /// is placed on a symbol the strategy was TOLD about.
    last_symbol: Option<SymbolId>,
    /// A REAL indicator out of `vike_indicators`' catalog, resolved BY NAME through
    /// [`vike_indicators::make_with`] rather than by naming a struct — because "the
    /// catalog" is the surface the design's open question 3 is about, and a direct `Rsi::new()`
    /// would prove only that one type is reachable.
    ///
    /// `None` when the params document asks for no period. That is the off switch
    /// `tests/equivalence.rs`'s differential probe flips to prove this contribution is not inert.
    rsi: Option<Box<dyn Indicator>>,
    /// The indicator's latest reading, `NAN` until it warms. Read by [`rsi_scale`] on every
    /// decision, so an indicator that never advanced — or a catalog that resolved nothing —
    /// changes the SIZE of every order this strategy sends.
    rsi_last: f64,
    /// A `vike_strategy::Controller` (the shipped momentum file's [`MomentumController`], copied
    /// verbatim below with its own params reader) so the surface under test is the framework's
    /// trait and intent.
    ///
    /// It is invited at every decision point and its answer scales order size. `None` when the
    /// params document carries no `[controller]` table — the other half of the differential
    /// probe.
    controller: Option<MomentumController>,
    /// The stored series this strategy reads beside its own bars (`Strategy::inputs`), named by the
    /// params document; `None` declares none, and [`input_scale`] is then 1.0.
    input: Option<String>,
    /// How hard the closed-trade ledger moves order size ([`ledger_scale`]); `0.0`, the fallback,
    /// is the off switch.
    ledger_gain: f64,
    /// The bars every step this instance heard carried (`on_bar_step`, `ABI_VERSION` 17): each
    /// [`STEP_REPRICE`]-th clears `signal`, so a step never delivered, or delivered without its bars, moves
    /// the trade list.
    step_bars: usize,
}

/// The mean of the last `n` closes, or `None` until there are `n` of them.
///
/// An explicit `+=` fold rather than `iter().sum()`: the two are the same operation on `f64`
/// (`Sum for f64` is `fold(0.0, Add::add)`), and spelling it keeps the fold order visible at the
/// site whose bit-for-bit result the equivalence test compares.
fn sma(closes: &[f64], n: usize) -> Option<f64> {
    if n == 0 || closes.len() < n {
        return None;
    }
    let mut sum = 0.0;
    for c in &closes[closes.len() - n..] {
        sum += *c;
    }
    Some(sum / n as f64)
}

impl MaCross {
    /// The ONE decision body, shared by the bar lane and the tick lane so the two cannot drift
    /// about what a crossing means. `size_scale` is 1.0 on the bar lane and carries the book bias
    /// on the tick lane.
    fn decide<B: OrderBroker>(
        &mut self,
        broker: &mut B,
        symbol: Option<SymbolId>,
        size_scale: f64,
    ) {
        if !self.armed || !self.trading {
            return;
        }
        // The controller is invited BEFORE any gate below can return early, so its own momentum
        // reference advances on a schedule the crossover does not decide — which is what makes
        // its answer depend on the whole tape rather than on the handful of bars a crossing
        // happens to land on.
        let control_scale = self.controller_scale(broker, symbol);
        let (Some(fast), Some(slow)) = (sma(&self.closes, self.fast), sma(&self.closes, self.slow))
        else {
            return;
        };
        let want = if fast > slow {
            1
        } else if fast < slow {
            -1
        } else {
            0
        };
        if want == self.signal {
            return;
        }
        let Some(symbol) = symbol else {
            return;
        };
        let price = broker.price(symbol);
        if !price.is_finite() || price <= 0.0 {
            return;
        }
        let target = broker.equity()
            * self.percent
            * self.percent_scale
            * size_scale
            * control_scale
            * rsi_scale(self.rsi_last)
            * input_scale(broker, self.input.is_some())
            * ledger_scale(broker.closed_trades(), self.ledger_gain)
            * f64::from(want)
            / price;
        let delta = target - broker.position(symbol);
        if delta.abs() <= f64::EPSILON {
            self.signal = want;
            return;
        }
        market(broker, symbol, if delta > 0.0 { 1 } else { -1 }, delta.abs());
        self.signal = want;
    }

    /// Invite the `vike_strategy` controller and turn its answer into an order-size multiplier.
    ///
    /// The multiplier reads the intent's SIDE and its QTY — not merely that an intent came back —
    /// so a framework that was linked but answered with a default-constructed intent scales
    /// differently from one that read the `[controller]` table. `1.0` when there is no controller
    /// or when it declines, which is what the differential probe in `tests/equivalence.rs` uses
    /// as its baseline.
    fn controller_scale<B: OrderBroker>(&mut self, broker: &B, symbol: Option<SymbolId>) -> f64 {
        let Some(c) = self.controller.as_mut() else {
            return 1.0;
        };
        // the row's symbol's id (`OrderBroker::symbol_id`); a row naming none the broker trades invites nothing
        let Some(symbol) = symbol else {
            return 1.0;
        };
        match c.evaluate(broker, symbol) {
            Some(intent) => 1.0 + CONTROL_GAIN * f64::from(intent.side) * intent.qty,
            None => 1.0,
        }
    }

    /// Advance the catalog indicator by one bar and remember its reading.
    ///
    /// Takes a `Bar` because that is what [`vike_indicators::Indicator::next`] takes; the tick
    /// lanes synthesize one through [`flat_bar`] rather than skipping the indicator, so the
    /// contribution is live on BOTH lanes the equivalence comparison drives.
    fn feed_indicator(&mut self, bar: &Bar) {
        if let Some(indicator) = self.rsi.as_mut() {
            let mut lines = indicator.value();
            indicator.next(bar, &mut lines);
            self.rsi_last = lines.first().copied().unwrap_or(f64::NAN);
        }
    }
}

impl<B: OrderBroker> Strategy<B> for MaCross {
    /// Declared so the equivalence comparison covers the `warmup` export too — the engine folds
    /// this into its own R2 gate (`StrategyEngine::new`), so a strategy file answering differently would
    /// shift every bar index and be visible in the trade list rather than nowhere.
    fn warmup(&self) -> usize {
        self.slow
    }

    /// Read once, before the run: the run loads exactly these, so a mechanism that never asked
    /// leaves the strategy reading an input nobody loaded.
    fn inputs(&self) -> Vec<String> {
        self.input.iter().cloned().collect()
    }

    /// The arming latch. Cheap to deliver, catastrophic to miss — which is exactly why the rest
    /// of the strategy is gated on it.
    fn on_start(&mut self, _broker: &mut B) {
        self.armed = true;
    }

    /// The account's right to trade: the gate [`MaCross::decide`] reads, so an undelivered start tell is an
    /// EMPTY trade list on both lanes. A status other than `Active` (never told by the simulator, which
    /// tells `Active`) also describes itself as an order, the live-only witnesses' channel.
    fn on_trading_status(&mut self, broker: &mut B, status: &TradingStatus) {
        self.trading = status.state() == TradingState::Active;
        if !self.trading {
            let cause = status.cause().map_or_else(String::new, |c| format!("{c:?}"));
            let route = status.route().map_or_else(String::new, |route| route.to_string());
            let what = format!("status:{route}:{}:{cause}", status.state().word());
            witness(broker, &what, 1, status.since_ms() as f64);
        }
    }

    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        self.closes.push(bar.close);
        self.feed_indicator(bar);
        let symbol = bar.symbol.and_then(|s| broker.symbol_id(s));
        self.last_symbol = symbol;
        self.decide(broker, symbol, 1.0);
    }

    /// Each fill walks the size multiplier down. A mechanism that never delivered a fill keeps
    /// sizing at 1.0 and the trade SIZES diverge from the second trade onward — a difference the
    /// bit-for-bit comparison reports on `trade[N].size` rather than one a reader has to infer.
    ///
    /// ⚠ **All THREE of `side`, `size` and the arrival itself decide the multiplier, and the
    /// comment here used to claim that while the body read only `fill.size <= 0.0`.** A count
    /// alone is satisfied by a mirror that crossed every field wrong; what makes a wrong field
    /// visible is a field being READ into behaviour:
    ///
    /// * `fills` — the arrival. A hook never delivered leaves it at 0.
    /// * `buy_fills` — the SIDE. A mirror that crossed `side` inverted walks a different ladder.
    /// * `filled_units` vs [`FILL_UNITS_LADDER`] — the SIZE's MAGNITUDE, not merely its sign. A
    ///   mirror that halved every size crosses the ladder later in the run, or never; one that
    ///   zeroed them is refused by the guard below and leaves `fills` at 0 as well.
    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        if fill.size <= 0.0 || fill.side == 0 {
            return;
        }
        self.fills += 1;
        if fill.side > 0 {
            self.buy_fills += 1;
        }
        self.filled_units += fill.size;
        let size_step = usize::from(self.filled_units > FILL_UNITS_LADDER);
        let steps = self.fills.min(5) + self.buy_fills.min(3) + size_step;
        self.percent_scale = 1.0 - 0.01 * steps as f64;
    }

    /// Declared, so the engine asks it and steps the strategy (`ABI_VERSION` 17).
    fn hears_bar_steps(&self) -> bool {
        true
    }

    /// Declined (`ABI_VERSION` 18), so an engine delivers no order event: `on_order_event` places a witness order
    /// (the live-only witness's channel), and the event a simulator would answer it with would place again.
    fn hears_order_events(&self) -> bool {
        false
    }

    /// `ABI_VERSION` 23: every kind a version names (the witnesses hand it each hook it implements), the one bit no
    /// version names left out: an answer that is not the trait's default, so the live-only witness compares one.
    fn hears(&self) -> vike_model::StrategyHears {
        vike_model::StrategyHears::ALL.without(vike_model::StrategyHears::from_bits(1 << 31))
    }

    /// The step: its bars are counted (a bar the host lent wrong reads as another close and moves nothing here,
    /// but a missing one shifts every later re-price), and every [`STEP_REPRICE`]-th clears `signal`.
    fn on_bar_step(&mut self, _broker: &mut B, step: &vike_model::BarStep<'_>) {
        for slot in step.participants() {
            let close = step.bar(slot).map_or(0.0, |b| b.close);
            if close.is_finite() && close > 0.0 {
                self.step_bars += 1;
                if self.step_bars.is_multiple_of(STEP_REPRICE) {
                    self.signal = 0;
                }
            }
        }
    }

    fn on_tick_quote(&mut self, broker: &mut B, q: &TickQuote) {
        self.closes.push(q.mid());
        self.feed_indicator(&flat_bar(q.timestamp, q.mid(), &q.symbol));
        let symbol = broker.symbol_id(q.symbol);
        self.last_symbol = symbol;
        // The book bias moves size by at most 10%, so a book that never arrived changes every
        // tick-lane order's size without changing the direction of a single one.
        let scale = 1.0 + 0.1 * self.book_bias;
        self.decide(broker, symbol, scale);
    }

    fn on_tick_trade(&mut self, broker: &mut B, t: &TickTrade) {
        self.closes.push(t.price);
        self.feed_indicator(&flat_bar(t.timestamp, t.price, &t.symbol));
        let symbol = broker.symbol_id(t.symbol);
        self.last_symbol = symbol;
        let scale = 1.0 + 0.1 * self.book_bias;
        self.decide(broker, symbol, scale);
    }

    /// Reads TWO real levels — the best bid's and the best ask's resting size — rather than only
    /// asking whether a book arrived. A cursor that delivered the levels in the wrong order, or
    /// dropped one side, or lost the quantities, changes this number and therefore every
    /// subsequent order's size.
    fn on_l2_book(&mut self, _broker: &mut B, book: &L2Book) {
        self.book_bias = top_of_book_bias(book);
    }

    /// A parting order, sized from the fill count. It never fills (the run is over), so it lands
    /// in the engine's `pending` list — which is where `tests/equivalence.rs` reads it, because a
    /// `TradingRecord` carries no trace of `on_stop` at all.
    ///
    /// A LIMIT far below any price this fixture's series reaches, deliberately: `pending` may also
    /// hold a market order from the final bar, and `OrderKind::Limit` is what lets the test say
    /// "the parting order is HERE" rather than "something is here". `ON_STOP_PRICE` is public so
    /// the test asserts the price the strategy actually used.
    fn on_stop(&mut self, broker: &mut B) {
        let Some(symbol) = self.last_symbol else {
            return;
        };
        let (qty, limit) =
            (1.0 + self.fills as f64, OrderPlacement::Limit { price: ON_STOP_PRICE });
        broker.place(symbol, "", 1, qty, limit, false);
    }

    // ---- the six LIVE-ONLY hooks ----------------------------------------------------------
    //
    // No backtest engine fires any of these (each one's own doc in `vike_model::strategy` says
    // so), so they cannot change a trade list and cannot be proven by the equivalence
    // comparison. What they CAN do is describe themselves through the one channel a strategy file has
    // back to its host — an order — so a direct dispatch against a real built `.so` reads back
    // which hook fired and what payload reached it. The label carries the evidence; the qty
    // carries whatever scalar the payload has.

    fn on_feed_status(&mut self, broker: &mut B, status: FeedStatus) {
        let (name, code) = match status {
            FeedStatus::Disconnected => ("disconnected", 1.0),
            FeedStatus::Stale => ("stale", 2.0),
            FeedStatus::Live => ("live", 3.0),
        };
        witness(broker, &format!("feed:{name}"), 1, code);
    }

    fn on_tick_mark(&mut self, broker: &mut B, mark: &TickMark) {
        witness(broker, &format!("mark:{}:{}", mark.symbol, mark.timestamp), 1, mark.price);
    }

    fn on_tick_quote_reference(&mut self, broker: &mut B, venue: Venue, q: &TickQuote) {
        witness(broker, &format!("refq:{venue}:{}", q.symbol), 1, q.mid());
    }

    fn on_flow_toxicity(&mut self, broker: &mut B, flow: FlowToxicity) {
        witness(broker, &format!("flow:{}", flow.timestamp), 1, flow.bid);
        witness(broker, &format!("flow:{}", flow.timestamp), -1, flow.ask);
    }

    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        // The typed payload (`ABI_VERSION` 21), each part as its `Debug`: what crossed is what reads back.
        let (kind, payload) = match &event.kind {
            OrderEventKind::Accepted => ("accepted", String::new()),
            OrderEventKind::Rejected { error, cause } => {
                ("rejected", format!("{error:?}|{cause:?}"))
            }
            OrderEventKind::Denied { error, denial } => {
                ("denied", format!("{error:?}|{}", denial.id().word()))
            }
            OrderEventKind::Canceled { cause, error } => {
                ("canceled", format!("{cause:?}|{error:?}"))
            }
            OrderEventKind::Expired => ("expired", String::new()),
            OrderEventKind::Filled => ("filled", String::new()),
            OrderEventKind::ModifyDenied { error, denial } => {
                ("modify_denied", format!("{error:?}|{}", denial.id().word()))
            }
            OrderEventKind::ModifyRejected { error } => ("modify_rejected", format!("{error:?}")),
        };
        // The order's two ids (`ABI_VERSION` 18), each rendered `none` when ABSENT, which crosses as 0 and must
        // read back `None`, never as an id.
        let id = |id: Option<vike_model::OrderStrategyId>| {
            id.map_or("none".to_string(), |id| id.to_string())
        };
        let (order, rebalance) = (id(event.order_strategy_id), id(event.rebalance_strategy_id));
        let what = format!("ord:{order}:{rebalance}:{kind}:{payload}");
        witness(broker, &what, 1, 1.0);
    }

    fn on_order_resized(
        &mut self,
        broker: &mut B,
        order: vike_model::OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        // the order's id and both sizes, by value (sdk-17): what crossed is what reads back
        witness(broker, &format!("resized:{order}:{asked}"), 1, sent);
    }

    fn on_strategy_params(&mut self, broker: &mut B, params: &StrategyParams) {
        match params {
            StrategyParams::PositionController(p) => {
                // `take_profit` is the field a TOML hop could not have carried at all when it is
                // `None` — reporting it is what makes this witness say something about the
                // ENCODING and not only about the dispatch.
                let tp = match p.barriers.take_profit {
                    Some(v) => format!("some({v})"),
                    None => "none".to_string(),
                };
                witness(
                    broker,
                    &format!("params:controller:{}:{}:{tp}", p.cooldown_ms, p.threshold),
                    1,
                    p.qty,
                );
            }
            StrategyParams::SpreadMaker(_) => {
                witness(broker, "params:spread_maker", 1, 1.0);
            }
            StrategyParams::Xemm(_) => {
                witness(broker, "params:xemm", 1, 1.0);
            }
            StrategyParams::Params(_) => {
                witness(broker, "params:params", 1, 1.0);
            }
        }
    }

    // ---- the four hooks `ABI_VERSION` 8 wired, which no backtest engine calls ----------------

    /// The legs a live mount would declare, named after the windows so a strategy file that
    /// declared none (or another) differs from the same source compiled in.
    fn symbols(&self) -> Vec<String> {
        vec![format!("LEG{}", self.fast), format!("LEG{}", self.slow)]
    }

    /// The commission it states, from its own fields.
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        let per_share = self.slow as f64 / 1_000.0;
        Some(vike_model::CommissionSchedule::PerShareWithFloor {
            per_share,
            min: 0.0,
            max_percent: 0.0,
        })
    }

    /// The slippage it states, from its own fields: the `ticks` table, every key but its two absent.
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        Some(vike_model::ProfileEngineSlippage {
            model: vike_model::SlippageModel::Ticks,
            value: None,
            ticks: Some(self.fast as f64),
            tick: Some(0.01),
            base: None,
            exec_time: None,
            window: None,
            gamma: None,
            eta: None,
        })
    }

    /// The live params, from the strategy's OWN fields, never an echo: a controller bag whose
    /// barriers are all `None`, the value only a JSON hop carries.
    fn params(&self) -> Option<StrategyParams> {
        Some(StrategyParams::PositionController(PositionControllerParams::new(
            self.slow as i64 * 1_000,
            self.percent,
            TripleBarrier::default(),
            self.percent_scale,
        )))
    }

    /// The restart state: the fill counters and the size multiplier they walk down.
    fn save_state(&self) -> Option<vike_model::StrategyState> {
        let saved = SavedCounters {
            fills: Some(self.fills),
            buy_fills: Some(self.buy_fills),
            pct_scale: Some(self.percent_scale),
        };
        vike_model::StrategyState::of(&saved).ok()
    }

    /// Restores what `save_state` saved; a key the state lacks keeps its value, and a state that is no
    /// `SavedCounters` is refused in words, nothing of it applied.
    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        let saved = state.read::<SavedCounters>().map_err(|why| {
            vike_model::StrategyStateRefusal::new(format!("ma_cross keeps its counters: {why}"))
        })?;
        if let Some(n) = saved.fills {
            self.fills = n;
        }
        if let Some(n) = saved.buy_fills {
            self.buy_fills = n;
        }
        if let Some(x) = saved.pct_scale {
            self.percent_scale = x;
        }
        Ok(())
    }
}

/// What the fixture saves (msgpack with field names, `vike_model::StrategyState`); a field the state
/// lacks reads as `None` and keeps its value.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedCounters {
    #[serde(default)]
    fills: Option<usize>,
    #[serde(default)]
    buy_fills: Option<usize>,
    #[serde(default)]
    pct_scale: Option<f64>,
}

/// Top-of-book size bias in `[-1, 1]` — `(bidQty - askQty) / (bidQty + askQty)` over the best
/// level of each side, `0.0` when either side is empty.
///
/// ⚠ **Public and a free function so `tests/equivalence.rs`'s engine-emission probe can call THIS
/// expression rather than a second copy of it.** The probe's whole job is to assert that a real
/// run produces a NON-ZERO bias — a claim about this arithmetic over the engine's real book — and
/// a re-typed copy would let the two drift until the probe asserted something the strategy does
/// not compute.
pub fn top_of_book_bias(book: &L2Book) -> f64 {
    match (book.best_bid(), book.best_ask()) {
        (Some(b), Some(a)) if b.qty + a.qty > 0.0 => (b.qty - a.qty) / (b.qty + a.qty),
        _ => 0.0,
    }
}

/// How many of the input's last closes [`input_scale`] averages.
pub const INPUT_WINDOW: usize = 10;

/// How hard the input moves order size: `1 + gain * (last close / mean of the window - 1)`.
pub const INPUT_GAIN: f64 = 0.5;

/// Order-size multiplier from the declared input: its last closed bar (`OrderBroker::input`) against
/// the mean of its last [`INPUT_WINDOW`] closes (`OrderBroker::input_bars`), the two reads a strategy file's
/// broker forwards, both by the input's place (its first and only, `ABI_VERSION` 21). `1.0` with no input
/// declared, or before its first bar closes.
pub fn input_scale<B: OrderBroker>(broker: &B, declared: bool) -> f64 {
    if !declared {
        return 1.0;
    }
    let input = InputId::nth(0);
    let (Some(last), bars) = (broker.input(input), broker.input_bars(input)) else {
        return 1.0;
    };
    let window = &bars[bars.len().saturating_sub(INPUT_WINDOW)..];
    let mut sum = 0.0;
    for b in window {
        sum += b.close;
    }
    let mean = sum / window.len() as f64;
    if mean > 0.0 { 1.0 + INPUT_GAIN * (last.close / mean - 1.0) } else { 1.0 }
}

/// Order-size multiplier from the closed-trade ledger: `1 + gain * Σnet / Σ(qty * entry_price)`,
/// what the closed trades returned on what they put in, so a row's `net`, `qty` and `entry_price`
/// each decide it. `1.0` with no ledger (`None`: a broker that keeps none) or before a close.
pub fn ledger_scale(rows: Option<&[TradeClosedRow]>, gain: f64) -> f64 {
    let Some(rows) = rows else { return 1.0 };
    let (mut net, mut put_in) = (0.0, 0.0);
    for r in rows {
        net += r.net;
        put_in += r.qty * r.entry_price;
    }
    if put_in > 0.0 { 1.0 + gain * net / put_in } else { 1.0 }
}

/// The catalog name this fixture resolves an indicator by. A registry LOOKUP rather than a struct
/// name, because the surface under test is the catalog: a `use vike_indicators::indicators::Rsi`
/// would prove one type reachable and say nothing about `registry()`.
pub const RSI_NAME: &str = "rsi";

/// How hard the indicator's reading moves order size: `1 + gain * (rsi - 50)`. At the fixture's
/// period a reading wanders roughly 25..75, so the multiplier spans about ±5% — small enough that
/// the crossover still decides direction, large enough that every order's SIZE differs from the
/// no-indicator run in a way the bit-for-bit comparison reports on `trade[N].size`.
pub const RSI_SCALE_GAIN: f64 = 0.002;

/// Order-size multiplier from the catalog indicator's latest reading — `1.0` while it is NaN (it
/// has not warmed, or there is no indicator at all).
///
/// ⚠ **Public and a free function for the same reason as [`top_of_book_bias`]**: the probe in
/// `tests/equivalence.rs` calls THIS expression rather than a second copy of it, so the two
/// cannot drift until the probe is asserting arithmetic the strategy does not perform.
pub fn rsi_scale(rsi: f64) -> f64 {
    if rsi.is_finite() { 1.0 + RSI_SCALE_GAIN * (rsi - 50.0) } else { 1.0 }
}

/// Resolve the fixture's indicator out of the real catalog, or `None` for a period of zero.
///
/// Public so the probe builds the SAME instance the strategy builds, through the same registry
/// call with the same parameter.
pub fn make_rsi(period: usize) -> Option<Box<dyn Indicator>> {
    if period == 0 {
        return None;
    }
    Some(vike_indicators::make_with(RSI_NAME, &[period as f64]).unwrap_or_else(|| {
        panic!(
            "the indicator catalog must resolve `{RSI_NAME}` — a None here means the registry \
             linked but answered nothing, which would make this fixture's indicator silently \
             inert on BOTH mechanisms and let the comparison agree for the wrong reason"
        )
    }))
}

/// How hard the controller's answer moves order size: `1 + gain * side * qty`. With the params
/// document's `qty` this is a few percent either way, signed by the intent's DIRECTION — so a
/// framework that crossed the side wrong scales the opposite way rather than not at all.
pub const CONTROL_GAIN: f64 = 0.01;

/// An OHLC bar with no range at all, at `price`. The tick lanes hand this to the catalog
/// indicator, which takes a `Bar` and nothing else — feeding it is what keeps the indicator's
/// contribution live on the `run_ticks` lane instead of leaving it to the bar lane alone.
fn flat_bar(ts: i64, price: f64, symbol: &str) -> Bar {
    Bar {
        timestamp: ts,
        open: price,
        high: price,
        low: price,
        close: price,
        volume: 0.0,
        symbol: Some(symbol.into()),
    }
}

/// The running filled quantity at which `on_fill`'s multiplier takes its extra step down — the
/// threshold that makes the fill's SIZE decide behaviour rather than only its presence.
///
/// Chosen to sit PARTWAY through a run rather than before or after it: at the fixture's sizing
/// (roughly a third of ~100k equity at ~100 a unit, so a few hundred units a fill) both lanes
/// cross it, and cross it at a bar the tape decides. A threshold nothing reaches, or one
/// everything passes on its first fill, would be a constant wearing a magnitude's clothes.
pub const FILL_UNITS_LADDER: f64 = 5_000.0;

/// Every this many step bars (`on_bar_step`) the strategy re-prices its target.
pub const STEP_REPRICE: usize = 37;

/// The price `on_stop`'s parting LIMIT rests at — far below anything this fixture's series
/// reaches, so it can never fill and can never be confused with a working order from the run.
/// Public for the same reason as the tag above.
pub const ON_STOP_PRICE: f64 = 1.0;

// ---- the shipped `strategies/trend/momentum.rs`'s controller, VERBATIM -------------------------
//
// A strategy file names only the template's surface, and `MomentumController` left the library
// (plan 2b): this copy of the file's `barriers_from_params`, `MomentumController` and its
// `Controller` impl keeps both halves on the behaviour the library's had.

/// Read a [`TripleBarrier`] from a params table — every leg OPTIONAL (absent ⇒ un-armed):
/// `tp`/`sl`/`trailing` are absolute price offsets from the entry fill, `time_limit_ms` the max
/// holding duration.
fn barriers_from_params(params: &Params) -> TripleBarrier {
    TripleBarrier::new(
        params.get("tp").and_then(ParamValue::as_f64),
        params.get("sl").and_then(ParamValue::as_f64),
        params.get("time_limit_ms").and_then(ParamValue::as_integer),
        params.get("trailing").and_then(ParamValue::as_f64),
    )
}

/// A price-momentum threshold [`Controller`]. Each invitation (only while the pair is flat AND past
/// cooldown) compares the mark ([`OrderBroker::price`]) to the mark at its PREVIOUS invitation: a move
/// `>= threshold` opens LONG, `<= -threshold` SHORT, otherwise it declines. The first-ever
/// invitation only records the mark. Deterministic and read-only, so parity-clean on the bar and
/// tick paths.
#[derive(Debug, Clone)]
pub struct MomentumController {
    /// Position size (units) each opened intent carries.
    pub qty: f64,
    /// Absolute price move (since the last invitation) that arms a long (`>=`) / short (`<= -`).
    /// `0.0` ⇒ always open from the second invitation on (up/flat → long, down → short).
    pub threshold: f64,
    /// The triple barrier every opened position is guarded by (market entry, emulated exits).
    pub barriers: TripleBarrier,
    /// The mark observed at the previous invitation (`None` before the first) — the momentum origin.
    last_ref: Option<f64>,
}

impl MomentumController {
    /// A momentum controller sizing every entry at `qty`, arming on a `threshold` move, guarding each
    /// position with `barriers`. Starts with no reference (declines its first invitation).
    pub fn new(qty: f64, threshold: f64, barriers: TripleBarrier) -> Self {
        MomentumController { qty, threshold, barriers, last_ref: None }
    }

    /// Read a params table (unknown keys ignored, missing keys default): `qty` (default `1.0`),
    /// `threshold` (default `0.0`) and the barrier legs (see [`barriers_from_params`]). The
    /// harness-level `venue`/`cooldown_ms` are read by [`controller_harness`].
    pub fn from_params(params: &Params) -> Self {
        let qty = params.get("qty").and_then(ParamValue::as_f64).unwrap_or(1.0);
        let threshold = params.get("threshold").and_then(ParamValue::as_f64).unwrap_or(0.0);
        MomentumController::new(qty, threshold, barriers_from_params(params))
    }
}

impl Controller for MomentumController {
    fn evaluate<B: OrderBroker>(
        &mut self,
        broker: &B,
        symbol: SymbolId,
    ) -> Option<PositionExecutorIntent> {
        let px = broker.price(symbol);
        let side = match self.last_ref {
            Some(previous) if px - previous >= self.threshold => 1,
            Some(previous) if px - previous <= -self.threshold => -1,
            _ => 0, // no reference yet, or the move is inside the threshold band
        };
        self.last_ref = Some(px);
        if side == 0 {
            return None;
        }
        Some(PositionExecutorIntent::market(symbol, side, self.qty, self.barriers))
    }

    /// Hot-swap `qty`, `threshold` and `barriers` (`cooldown_ms` is the harness's). `last_ref` is
    /// DELIBERATELY kept: it is evolving STATE, not a tunable, so the new `threshold` applies on the
    /// very next [`evaluate`](Controller::evaluate) without a spurious first-invitation reset.
    fn apply_params(&mut self, params: &PositionControllerParams) {
        self.qty = params.qty;
        self.threshold = params.threshold;
        self.barriers = params.barriers;
    }
}

/// The entry-file contract: lenient param reading, same idiom as the built-in `from_params` arms.
pub fn events<B: vike_model::OrderBroker + 'static>(
    params: &Params,
) -> Box<dyn vike_model::Strategy<B> + Send> {
    let window = |key: &str, default: usize| -> usize {
        params
            .get(key)
            .and_then(ParamValue::as_integer)
            .map(|i| i.max(1) as usize)
            .unwrap_or(default)
    };
    let pct = params
        .get("pct")
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .unwrap_or(0.25);
    // ⚠ Both default to OFF, and that is the same rule the rest of this reader follows: every
    // value the equivalence params document carries DIFFERS from the fallback, so a params table
    // that failed to cross runs a visibly different strategy rather than the same one. Off is
    // also the spelling `tests/equivalence.rs`'s differential probes flip to, which is why the
    // switches are ordinary param readings rather than a knob invented for a test.
    let rsi_period = params
        .get("rsi_period")
        .and_then(ParamValue::as_integer)
        .map(|i| i.max(0) as usize)
        .unwrap_or(0);
    // `from_params` reads a `Params` TABLE; a `controller` key holding anything else still builds
    // the controller, from its defaults, exactly as a read of a non-table value always did.
    let no_table = Params::new();
    let controller = params
        .get("controller")
        .map(|c| MomentumController::from_params(c.as_table().unwrap_or(&no_table)));
    // Both OFF by default too: no input declared, a ledger read for nothing.
    let input = params.get("input").and_then(ParamValue::as_str).map(str::to_string);
    let ledger_gain = params.get("ledger_gain").and_then(ParamValue::as_float).unwrap_or(0.0);
    Box::new(MaCross {
        fast: window("fast", 5),
        slow: window("slow", 20),
        percent: pct,
        closes: Vec::new(),
        signal: 0,
        armed: false,
        trading: false,
        fills: 0,
        buy_fills: 0,
        filled_units: 0.0,
        percent_scale: 1.0,
        book_bias: 0.0,
        last_symbol: None,
        rsi: make_rsi(rsi_period),
        rsi_last: f64::NAN,
        controller,
        input,
        ledger_gain,
        step_bars: 0,
    })
}
