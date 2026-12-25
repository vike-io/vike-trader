//! `orders::order`'s unit suites, one child per part of the order vocabulary: the resting record
//! (`resting`), the order-terms rules (`terms`), the lifetime (`lifetime`), the linked groups (`list`),
//! the combo and the request's added fields (`combo`) and the order words (`words`). Every child reads
//! the module through this file's `use super::*`. The children live in `order/tests/` and are declared by `#[path]`
//! because `order.rs` is a hot file that stays byte-identical (`crates/vike-model/CLAUDE.md`'s "A hot file stays whole").

use super::*;

#[path = "order/tests/combo.rs"]
#[cfg(test)]
mod combo;
#[path = "order/tests/lifetime.rs"]
#[cfg(test)]
mod lifetime;
#[path = "order/tests/list.rs"]
#[cfg(test)]
mod list;
#[path = "order/tests/resting.rs"]
#[cfg(test)]
mod resting;
#[path = "order/tests/terms.rs"]
#[cfg(test)]
mod terms;
#[path = "order/tests/words.rs"]
#[cfg(test)]
mod words;
