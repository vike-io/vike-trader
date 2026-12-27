//! The `client` unit suites, one file each: they read the book's private fields through `use super::*`, so they live
//! under `client` (the crate's `tests/` cannot see them); `support` holds the builders several share.

use super::*;

#[cfg(test)]
mod attributes;
#[cfg(test)]
mod book_fill;
#[cfg(test)]
mod bracket;
#[cfg(test)]
mod combo;
#[cfg(test)]
mod commission_schedule;
#[cfg(test)]
mod entry_terms;
#[cfg(test)]
mod exchange_models;
#[cfg(test)]
mod inverse;
#[cfg(test)]
mod kept_bar;
#[cfg(test)]
mod modify;
#[cfg(test)]
mod moment_wait;
#[cfg(test)]
mod open_fill;
#[cfg(test)]
mod post_only;
#[cfg(test)]
mod quote;
#[cfg(test)]
mod quote_clock;
#[cfg(test)]
mod quote_reach;
#[cfg(test)]
mod reduce_only;
#[cfg(test)]
mod restart_rest;
#[cfg(test)]
mod side_fill;
#[cfg(test)]
mod slippage;
#[cfg(test)]
mod support;
#[cfg(test)]
mod taken_after_close;
#[cfg(test)]
mod time_in_force_expiry;
#[cfg(test)]
mod trailing_kinds;
#[cfg(test)]
mod trigger_kinds;
#[cfg(test)]
mod volume_cap;
