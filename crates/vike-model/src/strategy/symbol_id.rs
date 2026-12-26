//! [`SymbolId`]: a strategy's NUMBER for a symbol of its universe, the twin of [`crate::OrderStrategyId`]
//! (its number for an order).
//!
//! The contract:
//! - It is the DENSE index of the broker's universe ([`crate::OrderBroker::symbols`]): `0` is the mount's
//!   own symbol ([`SymbolId::OWN`]), then the declared legs in `Strategy::symbols()` order.
//!   A plain backtest's universe is its run's symbols, in the run's order.
//! - A strategy gets one from its broker: [`crate::OrderBroker::symbol`] (the one door from text, called once,
//!   at start), [`crate::OrderBroker::symbol_id`] (a row's `Symbol`), or [`SymbolId::OWN`]. It keeps it and
//!   indexes its own per-symbol state by [`SymbolId::index`] (a `Vec`, not a map of names).
//! - It is NOT the core's key: a broker maps it to the interned `vike_marketdata::Symbol` its core keys on
//!   with one array read. It never reaches a journal, a snapshot, a `state_hash` or a publication, and it
//!   has no serde, so a strategy cannot save one in its state: a restart mints it again.
//! - An id past the universe's end names no symbol; a broker answers it as it answers a name it does not
//!   trade (a refusal, `0.0`, `None`), never by panicking.
//! - A NAME outside the universe asked at the door gets its own id OUTSIDE the universe ([`OutsideNames`], one
//!   table a mount), counted down from below [`SymbolId::UNTRADED`]: its verbs are refused and its reads answer
//!   it as not traded, as any id past the universe, but every refusal or drop names its exact text.
//! - A FORECAST names a symbol of the universe: one on an id past it (an outside name's, the sentinel) is refused,
//!   nothing recorded, and said once per name at warn ([`OutsideNames::refuse_forecast`]).

/// A symbol of the strategy's universe, by its place in [`crate::OrderBroker::symbols`] (see the module doc).
/// `Default` is [`SymbolId::OWN`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct SymbolId(u32);

impl SymbolId {
    /// The mount's own symbol: the first of the universe (what [`crate::OrderBroker::symbol`] answers for `""`).
    pub const OWN: SymbolId = SymbolId(0);

    /// The id past every universe and every outside id ([`OutsideNames`]): what an order layer keeps for a name it
    /// has no id for (a broker that keeps no table of outside names, or one past [`OutsideNames::CAP`]). Its verbs
    /// are refused and its reads answer it as not traded; its words are "an untraded symbol", never its number.
    pub const UNTRADED: SymbolId = SymbolId(u32::MAX);

    /// The id of the universe's `index`-th symbol: for a BROKER minting one (a strategy asks its broker). An index
    /// past `u32::MAX` (a universe no run holds) saturates to an id past every universe, which names no symbol.
    #[must_use]
    pub fn from_index(index: usize) -> SymbolId {
        SymbolId(u32::try_from(index).unwrap_or(u32::MAX))
    }

    /// The id as its place in the universe: what a strategy indexes its own per-symbol `Vec` by.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The id as the `u32` an ABI or a pipe carries.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The id a `u32` from an ABI or a pipe names (unchecked: a broker answers an id past its universe as
    /// one it does not trade).
    #[must_use]
    pub const fn from_u32(raw: u32) -> SymbolId {
        SymbolId(raw)
    }
}

/// An input of the strategy, by its PLACE in what `Strategy::inputs` declared: the number
/// [`crate::OrderBroker::input`], [`crate::OrderBroker::input_bars`] and [`crate::OrderBroker::input_whole`] read
/// by, so no read compares an input's name. A strategy builds one with [`InputId::nth`]; a place past the inputs
/// declared names no input and reads as one the run serves no bars of (`&[]`, `None`), never a panic. Like
/// [`SymbolId`] it has no serde: a restart builds it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct InputId(u32);

impl InputId {
    /// The `k`-th input `Strategy::inputs` declared (a `k` past `u32::MAX` saturates to a place past every
    /// input, which names none).
    #[must_use]
    pub fn nth(k: usize) -> InputId {
        InputId(u32::try_from(k).unwrap_or(u32::MAX))
    }

    /// The place, what a broker indexes its declared inputs by.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The place as the `u32` an ABI or a pipe carries.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The input a `u32` from an ABI or a pipe names (unchecked: a place past the inputs reads as no bars).
    #[must_use]
    pub const fn from_u32(raw: u32) -> InputId {
        InputId(raw)
    }
}

/// The ids of a universe of `count` symbols, in its order: what [`crate::OrderBroker::symbols`] answers. `Copy`,
/// so a strategy iterates it while it places on the broker it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolIds {
    next: u32,
    end: u32,
}

impl SymbolIds {
    /// The ids `0..count` (a count past `u32::MAX` holds `u32::MAX` of them, more than any run holds).
    #[must_use]
    pub fn new(count: usize) -> SymbolIds {
        SymbolIds { next: 0, end: u32::try_from(count).unwrap_or(u32::MAX) }
    }
}

impl Iterator for SymbolIds {
    type Item = SymbolId;

    fn next(&mut self) -> Option<SymbolId> {
        (self.next < self.end).then(|| {
            self.next += 1;
            SymbolId::from_u32(self.next - 1)
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.end - self.next) as usize;
        (left, Some(left))
    }
}

impl ExactSizeIterator for SymbolIds {}

/// The names a broker's door ([`crate::OrderBroker::symbol`]) was asked for that its universe does not hold, each with
/// its OWN id OUTSIDE the universe (decision 0318): the `k`-th name asked takes `u32::MAX - 1 - k`, counted down from
/// below [`SymbolId::UNTRADED`], so no universe, however it grows, reaches one. One table a mount (live, the slot's
/// universe; the simulator, its broker), at most [`OutsideNames::CAP`] names. A repeat of a name answers its id again,
/// found by text at the door (the boundary, asked once at start); an id finds its name by a plain index, so a
/// refusal, a denial or a drop names the exact text the strategy asked for.
#[derive(Debug, Default)]
pub struct OutsideNames {
    /// Each name minted, with whether a forecast on it has been refused yet (said once).
    names: Vec<(Box<str>, bool)>,
    /// Whether the door has said the table is full (it says so once).
    full_said: bool,
    /// Whether a forecast on an id the table never minted (the sentinel's) has been refused yet (said once).
    unnamed_forecast_said: bool,
}

impl OutsideNames {
    /// The most names one table holds: past it the door answers [`SymbolId::UNTRADED`].
    pub const CAP: usize = 1024;

    /// The lowest id the table mints, its [`Self::CAP`]-th name's.
    const FLOOR: u32 = u32::MAX - Self::CAP as u32;

    /// The door's answer for `name`, a text its universe does not hold: its id outside the universe, minted at its
    /// first ask, else [`SymbolId::UNTRADED`] once [`Self::CAP`] other names are held. Beside it, the line the door
    /// says, if any: at a name's first ask, and once when the table is first full.
    pub fn door(&mut self, name: &str) -> (SymbolId, Option<String>) {
        if let Some(k) = self.names.iter().position(|(n, _)| **n == *name) {
            return (Self::id_at(k), None);
        }
        if self.names.len() >= Self::CAP {
            let first = !std::mem::replace(&mut self.full_said, true);
            let said = first.then(|| {
                format!(
                    "the strategy asked for more than {} symbols it does not trade here: `{name}` and every later one \
                     is named as an untraded symbol",
                    Self::CAP
                )
            });
            return (SymbolId::UNTRADED, said);
        }
        self.names.push((name.into(), false));
        let said = format!(
            "the strategy asked for `{name}`, a symbol it does not trade here (neither the mount's own nor a declared \
             leg): it gets an id outside the universe; every order on it is refused in words naming it, and every \
             read answers it as not traded"
        );
        (Self::id_at(self.names.len() - 1), Some(said))
    }

    /// The text of `id` if the table minted it.
    #[must_use]
    pub fn name(&self, id: SymbolId) -> Option<&str> {
        self.names.get(Self::at(id)?).map(|(n, _)| &**n)
    }

    /// The refusal of a FORECAST on `id`, an id PAST the universe (decision 0318: a strategy forecasts only a symbol
    /// of its universe): the line to say at warn, at the first refusal of each name (once for every id the table
    /// never minted, the sentinel's among them), else `None`.
    pub fn refuse_forecast(&mut self, id: SymbolId) -> Option<String> {
        let words = self.words(id);
        let said = match Self::at(id).and_then(|k| self.names.get_mut(k)) {
            Some((_, said)) => said,
            None => &mut self.unnamed_forecast_said,
        };
        (!std::mem::replace(said, true)).then(|| {
            format!("{words} is not in this strategy's symbols(); declare it to forecast it")
        })
    }

    /// The words of an id PAST the universe, in a refusal or a drop (never a lookup): the table's name
    /// for it; "an untraded symbol" for [`SymbolId::UNTRADED`] and an outside id the table never minted (a number no
    /// one should read); else `symbol #<id>`, an id past the universe the strategy chose itself.
    #[must_use]
    pub fn words(&self, id: SymbolId) -> String {
        match self.name(id) {
            Some(name) => name.to_string(),
            None if id.0 >= Self::FLOOR => "an untraded symbol".to_string(),
            None => format!("symbol #{}", id.0),
        }
    }

    /// The table index `id` would have, were it minted.
    fn at(id: SymbolId) -> Option<usize> {
        (u32::MAX - 1).checked_sub(id.0).map(|k| k as usize)
    }

    fn id_at(k: usize) -> SymbolId {
        SymbolId(u32::MAX - 1 - k as u32)
    }
}

#[cfg(test)]
#[path = "symbol_id_tests.rs"]
mod symbol_id_tests;
