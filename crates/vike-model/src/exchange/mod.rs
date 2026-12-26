//! How a simulated exchange executes an order, as CONFIGURATION: the `[exchange]` table
//! (`profile.rs`: [`crate::ProfileExchange`] and its child tables) and the in-bar fill rules (`in_bar.rs`:
//! [`crate::InBarRules`]). Plain data both the backtest profile and the daemon's run part read (decision 0327);
//! the engines that apply it (the simulator, the paper book) convert at their edge. Every name is spelled from the
//! crate root.

pub(crate) mod in_bar;
pub(crate) mod profile;

#[path = "profile_tests.rs"]
#[cfg(test)]
mod profile_tests;
