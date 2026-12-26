//! vike-ml-agent-training — the environments an agent is TRAINED in, research side, every episode one
//! unmodified run of the event simulator (`vike_simulator::StrategyEngine`):
//!
//! - [`AgentEnvironment`]: `reset(seed, window)` / `step(action)`, the reinforcement-learning
//!   environment (the contract is `crates/vike-ml-agent-training/src/rl_environment.rs`'s module doc);
//! - [`HedgingEnvironment`]: an option held to expiry while the agent trades the hedge, a layer on
//!   [`AgentEnvironment`], and the rows a hedging network trains on ([`hedging_training_rows`]; the
//!   contract is `crates/vike-ml-agent-training/src/hedging_environment.rs`'s module doc). Its feature
//!   law is `vike_options::hedge_features`.
//!
//! They left `vike-simulator` (decision 0291's amendment of 2026-12-14): they drive only its public API,
//! so the engine crate keeps the one run and this crate the agent's seat over it. A research study FILE
//! names this crate beside `vike-simulator` (the study template); every other user-code host stays off
//! it, as off the simulator, which the fences refuse transitively. Like the simulator it opens no store,
//! reads no environment and names no venue.
//!
//! One name per item: the modules are private and the items are named once, here. Nothing from another
//! crate is re-exported.

#![warn(unreachable_pub)]

mod hedging_environment; // an option held to expiry, hedged by the agent environment's one symbol
mod rl_environment; // reset(seed, window) / step(action) over one engine run per episode

pub use hedging_environment::{
    HEDGE_FEATURES, HEDGE_PRICE_COLUMN, HedgeObservation, HedgeStep, HedgedOption,
    HedgingEnvironment, HedgingRows, hedging_training_rows,
};
pub use rl_environment::{
    AgentAction, AgentEnvironment, AgentEvent, AgentObservation, AgentQuote, AgentStep,
};
