//! vike-fills — the shared FILL cluster: ONE definition of what a fill costs, when it happens
//! and at what price.
//!
//! - [`bar_walk`] — the walk of one bar, the four stretches the in-bar path walk meets the resting orders
//!   along, for the simulator's bar lane and the paper book alike.
//! - [`broker_sim`] — the cost scalars: `adverse_fill_price` (+ its `MIN_ADVERSE_FACTOR` floor) and
//!   `commission`. The commission and funding arithmetic is `vike_model::ContractValue`'s (`fee`, `funding`).
//! - [`costs`] — THE cost type, `Costs`: a run's commission and slippage read from its params, one
//!   grammar for a strategy file's backtest, the vectorized kernel and a research study.
//! - [`fill_model`] — the tiered fill-price models: bar, L1 tick (spread-crossing), L2 book walk.
//! - [`fill_resolution`] — adverse-first intrabar ordering with the SL/TP bracket cap.
//! - [`in_bar`] — the in-bar rules' laws: where in the resting book an order stands and which levels a bar's
//!   walk is cut at (`vike_model::InBarRules`), for the paper book and, after its switch, the simulator.
//! - [`latency`] — the opt-in two-leg order-latency models of the tick/book replay, and the
//!   in-flight queue that holds an order action until its delivery stamp.
//! - [`main_series`] — which series of a symbol judges its stops and paper fills: the shortest
//!   awake one (the owner's ruling of 2026-12-09), asked by the live core and the backtest alike.
//! - [`market_impact`] — the opt-in market-impact slippage (Almgren et al. 2005), its market
//!   context, what a slippage table resolves to, and the fit of its coefficients.
//! - [`queue_model`] — the opt-in queue-position models of resting maker limits on the tick/book
//!   replay, the per-symbol tracker the replay keeps them in, and the one gate the simulator and the
//!   paper book's book options judge a resting limit by (`queue_gate`).
//! - [`staleness`] — the opt-in stale-price wait discipline market orders defer under.
//!
//! # Why this is its own crate
//!
//! The paper exchange (`vike-paper`) and the simulator (`vike-simulator`) are the SAME cost model seen
//! from two sides: a paper `ExecutionClient` on a live feed must charge exactly what `OrderBrokerSimulator`
//! charges, or "backtest == paper == live" stops being checkable. A leaf below both, on vike-model,
//! vike-marketdata, vike-math and the error kit (vike-errors, vike-utility) alone, gives them one
//! definition without the paper path compiling the simulator. Callers name
//! it directly (`vike_fills::fill_model::…`); nothing re-exports it
//! (`docs/decisions/0087-the-simulator-leaves-the-harness.md`).
//!
//! PARITY RULES: see vike-model — f64 end-to-end, same expression order, no mul_add/fast-math.

pub mod bar_walk;
pub mod broker_sim;
pub mod costs;
pub mod fill_model;
pub mod fill_resolution;
pub mod in_bar;
pub mod latency;
pub mod main_series;
pub mod market_impact;
pub mod queue_model;
// The cost params' refusals (`costs::costs_of`'s), one typed variant each.
pub mod refusals;
pub mod staleness;
