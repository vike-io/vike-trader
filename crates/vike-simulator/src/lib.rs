//! vike-simulator — the backtest SIMULATOR: one run, no harness.
//!
//! [`StrategyEngine`]/[`OrderBrokerSimulator`] are the ONE event engine (any N symbols; several strategy files over one
//! account as a portfolio run, [`StrategyEngine::new_mounted`] and [`StrategyEngineMounts`]), and around it the
//! opt-in realism models the engine consults
//! — market impact (`vike_fills::market_impact::ImpactModelAlmgrenChriss`, charged per lane), two-leg order latency
//! (`vike_fills::latency::LatencyModelKind`) and queue
//! position (`vike_fills::queue_model::QueueModelKind`). The reinforcement-learning and hedging
//! environments whose every episode is one engine run are `vike-ml-agent-training`'s, over this
//! crate's public API, and the ONE vectorized kernel is `vike-backtest-vectorized`'s
//! (`crates/vike-backtest-vectorized/src/lib.rs`'s `VectorBacktestEngine`). It holds no strategy: the simulator test fixtures that are coupled to it are test support
//! (`test_support::fixtures`, behind `test-support`). The
//! engines were unified per the 2026-07-04 engine-unification spec; `SingleSymbolEngine` and
//! `fast_backtest` are retired.
//!
//! What this crate is NOT is the harness: profiles, hist replay, parameter sweeps and searches, the
//! backtesthub and the bins all stay in `vike-backtest`, which depends on this crate. This one
//! opens no store, reads no environment and names no venue — the split and its argument are
//! docs/decisions/0087-the-simulator-leaves-the-harness.md.
//!
//! # One name per item — the modules are SEALED
//!
//! Every module below is `pub(crate)`, and the items callers need are named ONCE, at this crate's
//! root (`vike_simulator::OrderBrokerSimulator`, never `vike_simulator::engine::OrderBrokerSimulator`). That is the remedy the root
//! `CLAUDE.md`'s one-name rule prescribes for a name that has already SPLIT, and these had: while the
//! simulator lived in `vike-backtest`, callers spelled both `vike_backtest::OrderBrokerSimulator` and
//! `vike_backtest::engine::OrderBrokerSimulator`, `…::LatencyModelKind` and `…::latency::LatencyModelKind`.
//!
//! ⚠ **Nothing from another crate is re-exported here, and nothing should be.** A run returns a
//! `vike_analytics::TradingRecord`, sizes through `vike_portfolio::sizing`, and fills through
//! `vike_fills::{broker_sim, fill_model, fill_resolution, staleness}` — callers name those crates
//! directly, exactly as this crate's own modules do. `vike-backtest` once re-exported all of them
//! (plus a `vike_model` "backward compatibility" block and the paper exchange); those second names
//! were retired with the split rather than carried here.
//!
//! PARITY RULES: see vike-model — f64 end-to-end, same expression order, no mul_add/fast-math;
//! `%` on timestamps is Python floor-mod → `rem_euclid`.

#![warn(unreachable_pub)]

pub(crate) mod engine;
pub(crate) mod impact; // opt-in market-impact slippage — every lane, charged the terms its price law misses
pub(crate) mod mounted; // a portfolio run: several strategy files over one broker
pub(crate) mod refusals; // the one path a refusal takes into the run's dropped orders

// The bar, tick and calendar builders the crate's own test binaries share, compiled once here rather
// than once per binary (and the unified benchmark schedule vike-backtest's bench shares). Off by default;
// only dev edges (this crate's self dev-dependency, vike-backtest's) turn `test-support` on.
// The one `pub mod`: its items have no second spelling at the root, so the sealing above is intact.
#[cfg(feature = "test-support")]
pub mod test_support;

// ── The crate-root vocabulary ─────────────────────────────────────────────────────────────────
// Only THIS crate's own items. Adding a name here is how an item becomes reachable at all, so an
// item a caller needs goes HERE — never a `pub mod` that would mint the second, module-path
// spelling the sealing exists to prevent.

pub use engine::{
    EquitySampling, FillModelKind, InputSeries, Inputs, LEDGER_EVENTS_FORMAT, LedgerEvent,
    LedgerEventKind, LedgerStart, MirrorFunding, NoteSimulatorData, NoteSimulatorDataId,
    OptionExpirySource, OrderBrokerSimulator, RESOLUTION_PROBE_SENTINEL, ResolutionSource,
    SettlementFill, SettlementVariation, ShortfallCover, StrategyEngine, StrategyEngineConfig,
    TickEvent, book_touch, decode_ledger_events, encode_ledger_events, rebuild_equity_curve,
    rebuild_equity_curve_format_1,
};
// The impact MODEL (`ImpactModel`, `ImpactModelAlmgrenChriss`, `ImpactInputs`, `ImpactTerms`, its constants and
// `DEFAULT_IMPACT_WINDOW`) and its market context (the bar window and the tick lane's `ImpactModelTickWindow`) are
// `vike_fills::market_impact`'s, named there and never re-exported here: the paper book charges the same model over
// the same windows and cannot name this crate.
pub use mounted::{StrategyEngineMount, StrategyEngineMountReport, StrategyEngineMounts};
