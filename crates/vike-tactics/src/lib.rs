//! # vike-tactics: the order language a strategy rule is written in
//!
//! Decision 0269 (`docs/decisions/0269-the-strategy-labs-order-language-becomes-its-own-crate-on-the-order-layer-and-its-in-bar-fill-rules-become-simulator-options.md`).
//! A rule DECLARES orders; the order layer fills them. A rule implements [`Rule`]: its [`RuleDefaults`]
//! (the `entries_max` and commission its verbs default to), and what it does on a bar and after
//! its own fill, through [`Tactics`] (by convention the parameter `strategy`). The size an entry stating
//! none takes is the strategy's `size` setting, which its host hands the run ([`RuleRun::trade_size`]):
//!
//! ```ignore
//! fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
//!     if self.long_signal(bar) {
//!         strategy.entry(Long);
//!         strategy.exit(Long).percent_stop(1.0).percent_take(2.0);
//!     }
//!     if self.flat_signal(bar) {
//!         strategy.close(Long);
//!     }
//! }
//! ```
//!
//! A verb names what it names by a [`Name`], never text: `Long` and `Short` (`vike_model::OrderSide`)
//! are names and the side an entry takes, `Long.part(2)` ([`Part`]) is more of a side, and
//! [`names!`]`(Guard)` declares a name of the rule's own. Inside, the language compares names by
//! their ids alone; the label ("Long", "Long 2", or `.label(text)`) is what an order is shown by.
//!
//! [`RuleRun`] makes a rule a `vike_model::Strategy<B>` for EVERY broker implementing
//! `vike_model::OrderBroker`, so one rule runs in a backtest, on paper and live through one path.
//!
//! A rule trades its run's own symbol and those the run declares ([`RuleRun::trades`]), one book each:
//! [`Tactics::on`] makes another current for the verbs and reads after it, and
//! [`Tactics::position_of`] / [`Tactics::price_of`] read any. The signal on one symbol, the trade on
//! another:
//!
//! ```ignore
//! fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
//!     if bar.symbol.as_deref() == Some("BTCUSDT") && self.breaks_out(bar)
//!         && let Some(eth) = strategy.symbol_of("ETHUSDT") // a strategy keeps the id from its first ask
//!         && strategy.position_of(eth) == 0.0
//!     {
//!         strategy.on(eth).entry(Long);
//!         strategy.exit(Long).percent_stop(1.0).percent_take(2.0);
//!     }
//! }
//! let run = RuleRun::new(EthOnBtc::default(), vike_marketdata::Symbol::new("BTCUSDT")).trades(&["ETHUSDT"]);
//! ```
//!
//! A rule states a size as a `vike_model::TradeSize` (`.size(percent_of_equity(5.0))`, `order_value`,
//! `order_units`, `percent_risk`, `percent_risk_atr`; a bare number is units), and works one out itself from
//! [`TacticsSizing`] ([`Tactics::sizing`], [`TacticsSizing::order_units_for`]): the equity, the contract's value, the
//! header's commission, and the slippage and quantity step its run states ([`RuleRun::slippage`],
//! [`RuleRun::qty_step`]). A value, so a size read inside an order verb's builder borrows nothing.
//!
//! A rule reads a stored series beside its own bars by name, as of its last closed bar
//! ([`Tactics::input`], a [`TacticsInput`], declared in [`Rule::inputs`]; decision 0271), and the run's
//! closed trades so far as the broker's closed-trade ledger booked them ([`Tactics::closed_trades`]).
//! A week, a month, a quarter or an hour is built from a series' bars by [`HigherTimeframe`]
//! ([`HigherTimeframePeriod`]). The one read ahead, an input's WHOLE series ([`Tactics::input_whole`]),
//! is served by a backtest of a file marked `runs_on = "backtest"` alone (decision 0271's amendment).
//!
//! **What it is not.** It computes no fill and defines no exit kind: every order it sends is a kind
//! or a leg of the order layer, and meets the pre-trade gate and, live, the venue's capability row
//! as any order does. It reads no engine state beyond the seam's reads, names no simulator, and
//! holds no money: the lots and bindings it books are quantities and prices only (a closed trade's
//! money is the broker's ledger's, read through the seam). Normal edges: `vike-model`,
//! `vike-marketdata`, `vike-utility`'s calendar, `libm` (a size's floor) and `serde` (the book a restart
//! keeps, `RuleRun`'s `vike_model::Strategy::save_state`), nothing else (layer 15).
//!
//! The crate-root names below are the vocabulary; the modules are private, except the six a strategy
//! file names by path, what the strategy gallery's rules share (plan 2b, C3): [`signal`], [`helpers`],
//! [`rolling`], [`sizing`] (its `TacticsSizing` is named at the root), [`calendar`] and [`higher`]. What of
//! that vocabulary reads an indicator is `vike_indicators::strategy_kit`'s. [`reference`](mod@reference) is public for its
//! readers instead: the language described row by row, what `vike-trader backtest script-api` prints and the
//! backtesthub's `StrategyCatalog` answers.

mod book;
pub mod calendar;
mod frame;
mod header;
pub mod helpers;
pub mod higher;
mod input;
mod lots;
mod name;
// The language described row by row, for `script-api` and the backtesthub's `StrategyCatalog`.
pub mod reference;
// The refusals a rule's author reads, each with its catalog id (`refusals.json`).
pub mod refusals;
pub mod rolling;
mod rule;
mod run;
mod saved;
pub mod signal;
pub mod sizing;
mod tactics;
mod verbs;

pub use frame::{HigherTimeframe, HigherTimeframeHistoryBefore, HigherTimeframePeriod};
pub use header::RuleDefaults;
pub use input::TacticsInput;
pub use lots::{TacticsBookBinding, TacticsBookLot};
pub use name::{Name, Part};
pub use rule::Rule;
pub use run::{RuleRun, RuleRunOptions};
pub use sizing::TacticsSizing;
pub use tactics::Tactics;
pub use verbs::{TacticsClose, TacticsEntry, TacticsExit, TacticsOrder, TacticsTrail};
