//! **What the order path asks about a symbol, worked out ONCE per symbol**: the market its order meter is counted on
//! and that meter's budget key (`crate::trade::dispatch`'s `spend`, on the dispatch thread), and the control door's
//! spelling verdict (`AccountSession::submit_refusal`, on the lease's reader). Worked out on every submit, cancel and
//! modify, they cost a clone of the symbol's whole kept `vike_model::Instrument`, two upper-cased copies of its name,
//! three locked hash lookups in the kept lists, the rate-limit table read twice by the venue's text and a fresh `String`
//! budget key; read from here, one locked lookup by the interned symbol (its stored hash, no text read) and no
//! allocation.
//!
//! # The same answers, never a stale one
//!
//! Every fact is a function of the venue, the name and this process's kept lists, so an answer is kept only while
//! `vike_catalog::kept_lists_generation` stands where it stood when the answer was worked out: after a list changed,
//! the next order asks again, exactly as every order asked before. The adapter's start works out its mount and its
//! legs, and an admitted symbol (`TradeUp::SymbolProperties`) its own, so the first order on them pays nothing; any
//! other name is worked out at its first order. The memo is bounded ([`ORDER_SYMBOL_FACTS_MAX`]): past it, it starts
//! again.

use std::collections::HashMap;

use vike_marketdata::Symbol;
use vike_venues::VenueRateLimitsMarket;

use crate::budget::ceiling::{BudgetCeilingAxis, market_of};
use crate::budget::key::BudgetKey;
use crate::budget::ledger::Budget;

/// The most names one session keeps facts for: past it the memo starts again, so a client that sends ever new names
/// cannot grow it without bound.
pub const ORDER_SYMBOL_FACTS_MAX: usize = 1024;

/// Where an order of a symbol is counted: the order meter on the symbol's market.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderBudget {
    /// The market the order meter is counted on (`crate::budget::ceiling::market_of`).
    pub market: VenueRateLimitsMarket,
    /// The order meter's key (`Budget::key_of` on the `Orders` axis): `None` for a venue word no `Venue` holds, which
    /// the ledger counts as unmetered.
    pub key: Option<BudgetKey>,
}

/// One symbol's facts.
#[derive(Debug)]
struct SymbolFacts {
    budget: OrderBudget,
    /// `vike_catalog::respelled_symbol`'s words: `None` when the name is written as the venue's list writes it, or
    /// nothing judges it.
    respelled: Option<String>,
}

/// One account session's facts per symbol, on the session's venue.
#[derive(Debug)]
pub struct OrderSymbolFacts {
    venue: String,
    /// The kept lists' generation the facts were worked out under.
    generation: u64,
    facts: HashMap<Symbol, SymbolFacts>,
}

impl OrderSymbolFacts {
    /// No facts yet, on `venue` (a roster word; any other word counts unmetered and is judged by nothing, as before).
    #[must_use]
    pub fn new(venue: &str) -> Self {
        Self {
            venue: venue.to_string(),
            generation: vike_catalog::kept_lists_generation(),
            facts: HashMap::new(),
        }
    }

    /// Where an order of `symbol` is counted.
    pub fn budget(&mut self, symbol: Symbol) -> OrderBudget {
        self.fresh();
        if let Some(facts) = self.facts.get(&symbol) {
            return facts.budget;
        }
        self.work_out(symbol).budget
    }

    /// Why a NEW order of `symbol` is refused for its spelling (`vike_catalog::respelled_symbol`), or `None`.
    pub fn respelled(&mut self, symbol: Symbol) -> Option<String> {
        self.fresh();
        if let Some(facts) = self.facts.get(&symbol) {
            return facts.respelled.clone();
        }
        self.work_out(symbol).respelled.clone()
    }

    /// Forget every fact once a kept list changed. Read BEFORE any fact is worked out, so a list that changes while
    /// one is worked out moves the number past the one it is kept under.
    fn fresh(&mut self) {
        let now = vike_catalog::kept_lists_generation();
        if now != self.generation {
            self.facts.clear();
            self.generation = now;
        }
    }

    fn work_out(&mut self, symbol: Symbol) -> &SymbolFacts {
        if self.facts.len() >= ORDER_SYMBOL_FACTS_MAX {
            self.facts.clear();
        }
        let market = market_of(&self.venue, &symbol);
        let facts = SymbolFacts {
            budget: OrderBudget {
                market,
                key: Budget::key_of(&self.venue, market, BudgetCeilingAxis::Orders),
            },
            respelled: vike_catalog::respelled_symbol(&self.venue, &symbol),
        };
        self.facts.entry(symbol).or_insert(facts)
    }
}

#[cfg(test)]
#[path = "order_symbol_facts_tests.rs"]
mod order_symbol_facts_tests;
