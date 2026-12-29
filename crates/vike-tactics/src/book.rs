//! The language's own book: every order it has sent, by the ID its placing verb returned
//! (`vike_model::OrderStrategyId`, decision 0313), with the name, the leg and the lots that order is
//! for; the exits that have fired, wait for their entry or hold a share with no level; the lots and
//! bindings its fills made; and the fills-a-day cap.
//!
//! It learns what the order layer did through three doors only, each naming the order by its id:
//! a fill (`vike_model::Fill::order_strategy_id`), an order's end (a terminal `vike_model::OrderEvent`'s
//! `order_strategy_id`), and what it sent itself. It never reads the engine's queue. An order it
//! cancelled stays filed until its end is heard or the next bar's settle, so a fill racing the cancel
//! still finds the order that made it; it counts as gone for everything else. The rule's NAME for an
//! order ([`crate::Name`]) goes beside it, compared by its id alone; its label, text for people, is
//! what the order is sent with and nothing here reads.
//!
//! A run keeps one book per symbol it trades ([`Books`]), each with its own lots, exits and
//! fills-a-day cap. An id names one order of the mount whatever its symbol, so an order's end is
//! looked for in every book.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::{Deref, DerefMut};

use vike_marketdata::Symbol;
use vike_model::{
    Fill, LOT_DUST, MS_PER_DAY, OrderBroker, OrderPlacement, OrderStrategyId, SymbolId,
    closing_side, round_to, snap_limit,
};

use crate::lots::{self, TacticsBookBinding, TacticsBookLot, book_fill, closes_of};
use crate::name::Name;
use crate::refusals::RefusalTacticsName;
use crate::tactics::{Pending, Setup};
use crate::verbs::{Level, TacticsTrail};

/// One order as the language sends it through `vike_model::OrderBroker`: its kind and prices, its
/// side and size, and whether it may only reduce the position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TacticsBookTicket {
    pub(crate) kind: OrderPlacement,
    pub(crate) side: i32,
    pub(crate) size: f64,
    pub(crate) reduce_only: bool,
}

impl TacticsBookTicket {
    pub(crate) fn new(kind: OrderPlacement, side: i32, size: f64) -> TacticsBookTicket {
        TacticsBookTicket { kind, side, size, reduce_only: false }
    }

    pub(crate) fn exit(kind: OrderPlacement, side: i32, size: f64) -> TacticsBookTicket {
        TacticsBookTicket { reduce_only: true, ..TacticsBookTicket::new(kind, side, size) }
    }

    /// A pegged order or an iceberg: the seam modifies neither (a modify of one is refused: cancel it
    /// and send it again), and an order list's leg carries neither a peg nor a visible size, so it is
    /// sent alone and replaced, never modified.
    pub(crate) fn standalone(&self) -> bool {
        matches!(self.kind, OrderPlacement::Pegged { .. } | OrderPlacement::Iceberg { .. })
    }

    /// Whether `old`, the order this one replaces, can take it by a modify: the same kind, side and
    /// reduce-only flag, an if-touched order with a limit or without one as before, and a trailing
    /// order with the same trail and activation (a modify moves only its size). A standalone one
    /// only when it is the same order again, which sends nothing.
    pub(crate) fn modifies(&self, old: &TacticsBookTicket) -> bool {
        if self.standalone() || old.standalone() {
            return self == old;
        }
        let same_kind = match (self.kind, old.kind) {
            (
                OrderPlacement::TakeProfit { limit: a, .. },
                OrderPlacement::TakeProfit { limit: b, .. },
            ) => a.is_some() == b.is_some(),
            (
                OrderPlacement::Trailing { trail: a, activation: x },
                OrderPlacement::Trailing { trail: b, activation: y },
            ) => a == b && x == y,
            (a, b) => std::mem::discriminant(&a) == std::mem::discriminant(&b),
        };
        same_kind && self.side == old.side && self.reduce_only == old.reduce_only
    }

    /// The new prices a modify of `old`, the order this one restates, states, `(limit price, trigger)`,
    /// each `None` where the kind has none (`vike_model::modified_prices` puts each on its kind). A
    /// stop-limit's or a take-profit's trigger only when it moved: once it fires the order rests as the
    /// limit it released, with no trigger left, and a modify naming one is refused
    /// (`execution.modify.no_trigger`), so the same trigger again is left unnamed (`None` keeps it).
    pub(crate) fn modify_prices(&self, old: &TacticsBookTicket) -> (Option<f64>, Option<f64>) {
        let moved = |trigger: f64| match old.kind {
            OrderPlacement::StopLimit { trigger: was, .. }
            | OrderPlacement::TakeProfit { trigger: was, .. } => {
                (trigger != was).then_some(trigger)
            }
            _ => Some(trigger),
        };
        match self.kind {
            OrderPlacement::Market
            | OrderPlacement::Trailing { .. }
            | OrderPlacement::Pegged { .. } => (None, None),
            OrderPlacement::Limit { price } | OrderPlacement::Iceberg { price, .. } => {
                (Some(price), None)
            }
            OrderPlacement::Stop { trigger } => (None, Some(trigger)),
            OrderPlacement::StopLimit { trigger, limit } => (Some(limit), moved(trigger)),
            OrderPlacement::TakeProfit { trigger, limit } => (limit, moved(trigger)),
        }
    }
}

/// What an order is to the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum TacticsBookLeg {
    Lot,
    Drop,
    Take,
    Cut,
    Trail,
    Free,
}

impl TacticsBookLeg {
    pub(crate) fn is_guard(self) -> bool {
        matches!(self, TacticsBookLeg::Take | TacticsBookLeg::Cut | TacticsBookLeg::Trail)
    }
}

/// One order the language has sent.
#[derive(Debug, Clone)]
pub(crate) struct TacticsBookSentOrder {
    /// The id its placing verb returned; `None` while it is held unsent: an entry held to the end of
    /// its pass so an exit issued with it can go as its OTO child (`Tactics::send_held`), or that child.
    pub(crate) id: Option<OrderStrategyId>,
    /// The exit this leg joined, as `vike_model::OrderBroker::place_exit_leg` names one: its first
    /// leg's id (its own for that first leg). `None` for an order not placed as an exit's leg.
    pub(crate) exit: Option<OrderStrategyId>,
    pub(crate) name: Name,
    pub(crate) leg: TacticsBookLeg,
    pub(crate) lots: Name,
    /// `lots`' number in the book (`TacticsBook::lots_id`).
    pub(crate) lots_id: usize,
    pub(crate) group: Option<Name>,
    /// The label it is sent with when not its name's: the rule's own (`TacticsEntry::label`), or a close's
    /// (`drop <lots>`). Display only.
    pub(crate) label: Option<Box<str>>,
    /// An entry's `(asked, full)` sizes: `full` also carries the opposite position it meant to close.
    pub(crate) sizes: Option<(f64, f64)>,
    /// How many entries had filled under `lots` when this order was last issued (`TacticsBook::opened`).
    pub(crate) epoch: usize,
    /// What was sent, as modified since; its size is what the order still asks.
    pub(crate) ticket: TacticsBookTicket,
    /// A cancel was sent: it names only its own fill now.
    pub(crate) cancelled: bool,
}

impl TacticsBookSentOrder {
    pub(crate) fn rests(&self) -> bool {
        !self.cancelled
    }

    /// What it is sent with, and what `crate::RuleRun::order_name` answers: its own label, else its name's.
    pub(crate) fn label(&self) -> Cow<'_, str> {
        match &self.label {
            Some(label) => Cow::Borrowed(label),
            None => self.name.label(),
        }
    }
}

/// A trailing leg issued with its entry: its level needs the fill price, so `TacticsBook::on_fill` sends it.
pub(crate) struct TacticsBookWaitingTrail {
    pub(crate) name: Name,
    pub(crate) lots: Name,
    /// `lots`' number in the book (`TacticsBook::lots_id`).
    pub(crate) lots_id: usize,
    pub(crate) side: i32,
    pub(crate) size: f64,
    pub(crate) trail: TacticsTrail,
    pub(crate) group: Option<Name>,
    /// Its exit's own label (`TacticsExit::label`).
    pub(crate) label: Option<Box<str>>,
}

/// The stop and target of an exit issued for an entry still to come (`crate::RuleRun::bound_exits`, or a
/// level in percent of that entry), sent when that entry fills.
pub(crate) struct TacticsBookWaitingGuard {
    pub(crate) name: Name,
    pub(crate) lots: Name,
    pub(crate) size: Option<f64>,
    /// What it holds of its entry while it waits, which the exits issued after it are sized against.
    pub(crate) claim: f64,
    pub(crate) take: Option<Level>,
    pub(crate) cut: Option<Level>,
    pub(crate) group: Option<Name>,
    /// Its exit's own label (`TacticsExit::label`).
    pub(crate) label: Option<Box<str>>,
}

/// An exit with no level, which holds its share of its entry all the same (`crate::RuleRun::bound_exits`).
pub(crate) struct TacticsBookDormantExit {
    pub(crate) name: Name,
    pub(crate) lots: Name,
    pub(crate) size: f64,
    pub(crate) group: Option<Name>,
}

/// What the language remembers between hooks, for one symbol.
#[derive(Default)]
pub(crate) struct TacticsBook {
    /// The symbol its orders trade and its reads read, by the broker's number ([`SymbolId::OWN`] the run's own; a
    /// declared leg's resolved once, `Books::resolve`), so no verb or read carries its text.
    pub(crate) symbol: SymbolId,
    pub(crate) named: Vec<TacticsBookSentOrder>,
    /// `(exit, lots' number, entries opened under the lots' name when it was last issued)`: an exit
    /// that has fired is not issued again while its lots live (under `bound_exits`, until another
    /// entry fills).
    pub(crate) spent: Vec<(Name, usize, usize)>,
    /// Each lots name a verb has named, by its number (`TacticsBook::lots_id`), with how many
    /// entries have filled under it (a fill counts by its order's number), and the label its entry
    /// was last sent with when the rule stated one (`TacticsEntry::label`): what a close of those
    /// lots shows (`drop <label>`). Display only. Found by a scan while the book has few
    /// (`TacticsBook::LOTS_LISTED_MAX`), else by its id (`NameRegistry::lots`).
    pub(crate) opened: Vec<(Name, usize, Option<Box<str>>)>,
    /// The names this book files ([`NameRegistry`]): the run's own (on its own book, the first, only, from its
    /// first verb on) and, once it has more than `TacticsBook::LOTS_LISTED_MAX`, its lots names' numbers.
    pub(crate) names: Option<Box<NameRegistry>>,
    pub(crate) waiting: Vec<TacticsBookWaitingTrail>,
    pub(crate) lots: Vec<TacticsBookLot>,
    /// Every entry still bound, oldest first. Kept on every run; read only under `bound_exits`.
    pub(crate) bindings: Vec<TacticsBookBinding>,
    pub(crate) waiting_guards: Vec<TacticsBookWaitingGuard>,
    pub(crate) dormant: Vec<TacticsBookDormantExit>,
    pub(crate) bound_exits: bool,
    /// How many stacked closes it has named (`crate::RuleRun::stacked_closes`): each takes the next
    /// number into its name, so no two share one.
    pub(crate) drops: u32,
    pub(crate) fill_day: i64,
    pub(crate) fills_today: usize,
    /// The UTC day the fills-a-day cap has closed.
    pub(crate) capped_day: Option<i64>,
}

/// Every name a run's verbs have named, each once per label address: what refuses a second label of one id
/// (`Books::register`). While the run has named at most [`NameRegistry::LISTED_MAX`] they are a list, scanned as
/// they always were, so a rule of a handful of names pays that scan and nothing more; past it every name is FILED
/// BY ITS ID, so a call looks at its own id's names alone, never every name the run has used (a rule minting a
/// name a signal made that look grow with the run). And, on a book with more than [`TacticsBook::LOTS_LISTED_MAX`]
/// lots names, each one's number in `TacticsBook::opened` by its id (`TacticsBook::lots_id`), for the same
/// reason. Nothing iterates any of the maps, so their order reaches nothing; the hasher is seedless anyway. Boxed
/// in the book that carries it, so no book grows by it: a book's size moves where the heap puts every allocation
/// after it (the bench's idle folio rows).
#[derive(Default)]
pub(crate) struct NameRegistry {
    /// The run's names, oldest first, while there are at most `LISTED_MAX`; empty once they are filed by id.
    listed: Vec<Name>,
    /// Each id's first name: the label every later name of that id must have.
    first: HashMap<u64, Name, BuildHasherDefault<NameIdHash>>,
    /// The other addresses an id's label has come at (one text two crates compiled apart, a restored
    /// name's interned text), oldest first: none in most runs.
    elsewhere: HashMap<u64, Vec<Name>, BuildHasherDefault<NameIdHash>>,
    /// Each lots name's number in its book's `opened`, by its id: its first row there.
    lots: HashMap<u64, usize, BuildHasherDefault<NameIdHash>>,
}

impl NameRegistry {
    /// How many names a run keeps as a list before it files them by id: the most at which a scan of the list
    /// still costs no more than a probe of the maps. MEASURED (the CI box, 2026-12-28, `perf stat` of a call over n
    /// known names in turn): a scan costs 86.5 + 2.5n instructions a call, a probe 164, so they cross past 31.
    pub(crate) const LISTED_MAX: usize = 31;

    /// Files `name` by its id, refusing a second label of a known id; the call that takes the run past its list
    /// files the list's names first, oldest first. Out of line, so `Books::register`, which a rule of few names
    /// runs on every verb, carries none of it.
    /// How often: per verb and option name of a run past its list; never in a run of few names.
    #[inline(never)]
    fn file_by_id(&mut self, name: Name) -> Result<(), RefusalTacticsName> {
        for k in std::mem::take(&mut self.listed) {
            let first = *self.first.entry(k.id()).or_insert(k);
            if !first.same_address(k) {
                self.elsewhere.entry(k.id()).or_default().push(k);
            }
        }
        // a new id is filed as its own first name, which its own address passes
        let known = looked_at(*self.first.entry(name.id()).or_insert(name));
        let elsewhere = || self.elsewhere.get(&name.id()).into_iter().flatten();
        if known.same_address(name) || elsewhere().any(|&k| looked_at(k).same_address(name)) {
            return Ok(());
        }
        // every name filed under one id has its first's label, so the first answers for them all
        if !known.same_label(name) {
            return Err(RefusalTacticsName::SharedId {
                known: known.to_string(),
                name: name.to_string(),
            });
        }
        // a known label at a new address (one text two crates compiled apart): its next call is the pointer test
        self.elsewhere.entry(name.id()).or_default().push(name);
        Ok(())
    }
}

/// [`NameRegistry`]'s hasher: its key is a name's id, already an FNV-1a mix (`crate::name`), passed through, so
/// a call hashes nothing.
#[derive(Default)]
struct NameIdHash(u64);

impl Hasher for NameIdHash {
    fn finish(&self) -> u64 {
        self.0
    }

    /// Never reached (an id writes one `u64`); still a hash, so a stray caller stays correct.
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(byte);
        }
    }

    fn write_u64(&mut self, id: u64) {
        self.0 = id;
    }
}

#[cfg(test)]
thread_local! {
    /// The filed names `Books::register` and `TacticsBook::lots_id` have looked at on this thread: what their cost
    /// tests count.
    pub(crate) static NAMES_LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `name`, a filed name `Books::register` or `TacticsBook::lots_id` looks at, counted (`NAMES_LOOKED_AT`) in a test
/// build only.
fn looked_at(name: Name) -> Name {
    #[cfg(test)]
    NAMES_LOOKED_AT.with(|n| n.set(n.get() + 1));
    name
}

/// The level `trail` waits for: `after_ticks` past `entry` the way the position wants the price to
/// go. `side` closes the position.
pub(crate) fn activation(trail: TacticsTrail, entry: f64, side: i32, tick: Option<f64>) -> f64 {
    vike_model::take_profit_price(entry, -side, trail.after_ticks * tick.unwrap_or(0.0))
}

/// The snapped level a trail with no offset leaves at, `None` for one that trails.
pub(crate) fn touch_level(
    trail: TacticsTrail,
    entry: f64,
    side: i32,
    tick: Option<f64>,
) -> Option<f64> {
    (trail.by_ticks == 0.0).then(|| snap_limit(side, activation(trail, entry, side, tick), tick))
}

/// The if-touched order a trail with no offset rests as at `level`: with a limit there (a limit
/// fill), or with `at_market` a market once touched.
pub(crate) fn touch_ticket(level: f64, side: i32, size: f64, at_market: bool) -> TacticsBookTicket {
    let limit = (!at_market).then_some(level);
    TacticsBookTicket::exit(OrderPlacement::TakeProfit { trigger: level, limit }, side, size)
}

/// [`TacticsBook::holds`] over the fields it reads, so a book can judge its own lists in place.
fn holds_in(
    bound: bool,
    bindings: &[TacticsBookBinding],
    lots: &[TacticsBookLot],
    name: Name,
) -> bool {
    if bound {
        bindings.iter().any(|b| b.name == name)
    } else {
        lots.iter().any(|l| l.name == name)
    }
}

/// Whether an entry of `lots` is still to come (it rests among `named`).
fn coming_in(named: &[TacticsBookSentOrder], lots: Name) -> bool {
    named.iter().any(|m| m.rests() && m.leg == TacticsBookLeg::Lot && m.lots == lots)
}

/// One [`TacticsBook`] per symbol a run trades, its own first (`crate::RuleRun::trades`), and which one is
/// CURRENT: a `Books` reads and writes as the current symbol's book (`crate::Tactics::on` moves it,
/// and every pass starts on the run's own).
pub(crate) struct Books {
    pub(crate) all: Vec<TacticsBook>,
    pub(crate) at: usize,
    /// The run's own symbol's text, as [`crate::RuleRun::new`] names it: a declaration of it is the own book.
    pub(crate) own: Box<str>,
    /// The symbols [`crate::RuleRun::trades`] declared, in order: book `k + 1` is `declared[k]`'s, and
    /// `vike_model::Strategy::symbols` answers them (a live mount's legs, the ids `1..` of its universe).
    pub(crate) declared: Vec<Box<str>>,
    /// Whether each declared book's id has been asked of the broker (`Books::resolve`), at the run's first pass.
    pub(crate) resolved: bool,
    /// [`Books::quiet_now`] as the last door that can change a book's lists left it (a pass's end, a fill, an order's
    /// end, a bar's settle, a restore), so a bar tests one field, not five lengths a book. Never `true` while a list
    /// holds anything; `false` while they are all empty only until the next of those doors.
    pub(crate) quiet: bool,
    /// `crate::Tactics::closed_net`'s running sum: how many closed rows it has added, and their net.
    pub(crate) closed_net: std::cell::Cell<(usize, f64)>,
    /// The inputs the rule declares (`crate::Rule::inputs`), read once by [`crate::RuleRun::new`]: an input's
    /// place among them is its `vike_model::InputId`.
    pub(crate) inputs: Box<[Box<str>]>,
    /// The pass has held an entry unsent (`crate::Tactics`' `send_entry`; an exit's leg is held only with its entry):
    /// its end sends what it held (`crate::Tactics`' `send_held`), and a pass that held none skips that walk. `false`
    /// between passes.
    pub(crate) held: bool,
    /// The pass's end is lowering its last order with nothing held before it and no entry waiting for a stop
    /// (`crate::Tactics::finish`): an entry lowered then has no exit to go with and nothing to go after, so it is
    /// sent at once, as the walk would send it alone. `false` outside that one lowering.
    pub(crate) lowering_last: bool,
    /// Each literal `crate::Tactics::input` has read, with its place among [`Books::inputs`]: found by its text
    /// on its first read, then by the literal's address and length (as `crate::name::Name::same_address`
    /// does), so an input read every bar compares no text.
    pub(crate) input_places: std::cell::RefCell<Vec<(&'static str, vike_model::InputId)>>,
    /// The ATRs a `percent_risk_atr` size has asked for, one per symbol and length (`crate::Tactics`' `atr_of`):
    /// on the run, not a book, so no book grows by them.
    pub(crate) atr: Vec<TacticsBookAtr>,
    /// The entries a pass sized by the loss to their protective stop (`percent_risk`), lowered and not yet sent:
    /// each waits in its pass for the first exit issued for its lots (`crate::Tactics`' `send_awaiting`), whose stop
    /// sizes it, and is refused at the pass's end, or on `crate::Tactics::on`, with none. Empty between passes; on
    /// the run, not the pass, so a pass that names none builds nothing for it.
    pub(crate) awaiting_stop: Vec<crate::verbs::TacticsEntry>,
    /// The order a builder is recording (`crate::Tactics`' verbs), empty between passes: on the run, not the pass, so
    /// a bar builds none of it, and boxed by the run's first verb, so no run grows by it (a run's size moves where the
    /// heap puts every allocation after it: unboxed, +3 instructions a step on the bench's idle 100-symbol folio rows).
    pub(crate) pending: Option<Box<Pending>>,
}

/// An ATR over one symbol's own bars at one length, for a `percent_risk_atr` size: the indicator itself
/// (`vike_indicators::indicators::Atr`), fed only when an entry asks, with every bar the broker holds that it has not
/// taken, so its value is the indicator's over the same bars and no bar pays for it. A length the indicator
/// refuses (0, or above its registry range) has no ATR: the entry is refused as `SizeNeedsAtr`.
pub(crate) struct TacticsBookAtr {
    pub(crate) symbol: SymbolId,
    pub(crate) length: u32,
    /// `None` for a length the indicator refuses.
    average: Option<vike_indicators::indicators::Atr>,
    /// How many of the broker's bars it has taken: the next is the bar at this place. By place, not by open time: a
    /// trade-count series opens several bars in one millisecond (decision 0315).
    taken: usize,
    /// What the ATR read of the last bar it took (its open time; its high, low and close bits), to see that bar is
    /// still where it was, as it was.
    through: (i64, [u64; 3]),
    /// The indicator before that last bar, from which a re-closed one is taken again.
    before: Option<vike_indicators::indicators::Atr>,
    value: f64,
}

impl TacticsBookAtr {
    /// An ATR of `length` bars of `symbol`, nothing taken yet.
    pub(crate) fn new(symbol: SymbolId, length: u32) -> Self {
        let average = vike_indicators::indicators::Atr::new(f64::from(length)).ok();
        TacticsBookAtr {
            symbol,
            length,
            average,
            taken: 0,
            through: (0, [0; 3]),
            before: None,
            value: f64::NAN,
        }
    }

    /// Takes the `bars` (the broker's whole history, oldest first) it has not taken; its value after them, `NaN`
    /// until it has `length` bars. While its last bar is where it was, as it was, the history only grew: the bars
    /// after it. That bar with the same open and other prices re-closed (`replace_last`, a reconnect): taken again
    /// from the indicator before it. Anything else replaced the history (a seed, a shorter history): taken again
    /// from the first bar. A seed that rewrites older bars and keeps that last one is not seen, as
    /// `crates/vike-tradehub-core/src/remote_strategy/protocol.rs`'s `SeriesDelta::between` does not send it to a
    /// sandboxed file either.
    pub(crate) fn feed(&mut self, bars: &[vike_marketdata::Bar]) -> f64 {
        let Some(average) = &mut self.average else { return f64::NAN };
        let mut from = self.taken;
        if let Some(at) = from.checked_sub(1) {
            let still = bars.get(at).map(Self::read);
            if still != Some(self.through) {
                match &self.before {
                    Some(before) if still.is_some_and(|(open, _)| open == self.through.0) => {
                        average.clone_from(before);
                        from = at;
                    }
                    _ => {
                        vike_indicators::Indicator::reset(average);
                        from = 0;
                        self.value = f64::NAN;
                    }
                }
            }
        }
        if let Some(last) = bars.len().checked_sub(1).filter(|&last| last >= from) {
            for bar in &bars[from..last] {
                average.next(bar);
            }
            self.before = Some(average.clone());
            self.value = average.next(&bars[last]);
            self.through = Self::read(&bars[last]);
        }
        self.taken = bars.len();
        self.value
    }

    /// What the ATR reads of a bar, to compare.
    fn read(bar: &vike_marketdata::Bar) -> (i64, [u64; 3]) {
        (bar.timestamp, [bar.high.to_bits(), bar.low.to_bits(), bar.close.to_bits()])
    }
}

impl Deref for Books {
    type Target = TacticsBook;

    fn deref(&self) -> &TacticsBook {
        &self.all[self.at]
    }
}

impl DerefMut for Books {
    fn deref_mut(&mut self) -> &mut TacticsBook {
        &mut self.all[self.at]
    }
}

impl Books {
    /// The book of the run's own `symbol`, alone.
    pub(crate) fn new(symbol: &str) -> Books {
        Books {
            all: vec![TacticsBook::of(SymbolId::OWN, false)],
            at: 0,
            own: symbol.into(),
            declared: Vec::new(),
            resolved: false,
            quiet: false,
            closed_net: std::cell::Cell::new((0, 0.0)),
            inputs: Box::default(),
            held: false,
            lowering_last: false,
            input_places: std::cell::RefCell::default(),
            atr: Vec::new(),
            awaiting_stop: Vec::new(),
            pending: None,
        }
    }

    /// Declares `symbol` a symbol the run trades beside its own, with a book of its own; `""`, the run's own
    /// symbol and one already declared add none.
    pub(crate) fn declare(&mut self, symbol: &str) {
        if symbol.is_empty() || *self.own == *symbol || self.declared.iter().any(|d| **d == *symbol)
        {
            return;
        }
        self.declared.push(symbol.into());
        let bound_exits = self.all[0].bound_exits;
        // its id until `Books::resolve` asks it: past every universe, it names no symbol
        self.all.push(TacticsBook::of(SymbolId::UNTRADED, bound_exits));
    }

    /// Each declared book's id, asked of `broker` by its text once ([`OrderBroker::symbol`], the one door from
    /// text, at the run's first pass: a run keeps its broker, and a universe does not change). A text the
    /// broker does not trade gets its own id outside its universe ([`SymbolId::UNTRADED`] from a broker that
    /// keeps no table of them), which its verbs refuse in words naming the text and its reads answer as a
    /// symbol not traded.
    pub(crate) fn resolve(&mut self, broker: &dyn OrderBroker) {
        if self.resolved {
            return;
        }
        for (book, name) in self.all[1..].iter_mut().zip(&self.declared) {
            book.symbol = broker.symbol(name).unwrap_or(SymbolId::UNTRADED);
        }
        self.resolved = true;
    }

    /// The book of `symbol`: the one holding it, else one added on first use for a symbol the run did not
    /// declare. Asked after [`Self::resolve`].
    pub(crate) fn add(&mut self, symbol: SymbolId) -> usize {
        if let Some(at) = self.all.iter().position(|b| b.symbol == symbol) {
            return at;
        }
        let bound_exits = self.all[0].bound_exits;
        self.all.push(TacticsBook::of(symbol, bound_exits));
        self.all.len() - 1
    }

    /// Files `name` on the run's first sight of it, or of its label at another address, and refuses,
    /// in words naming both, a name whose id the run knows under another label: two names are never
    /// merged. The verb that brought it is refused by name, as terms no kind states are (decision
    /// 0302: what a rule writes is answered with a refusal, never a panic). Every later call is a
    /// pointer and length test (`Name::same_address`) after a scan of the run's few names
    /// ([`NameRegistry::LISTED_MAX`]), or after one probe by its id however many the run has filed.
    /// How often: per verb, and per name its options name.
    pub(crate) fn register(&mut self, name: Name) -> Result<(), RefusalTacticsName> {
        // the run's names are filed with its own book, the first
        let names = &mut **self.all[0].names.get_or_insert_with(Box::default);
        let listed = || names.listed.iter().filter(|k| looked_at(**k).id() == name.id());
        if listed().any(|k| k.same_address(name)) {
            return Ok(());
        }
        if let Some(k) = listed().find(|k| !k.same_label(name)) {
            return Err(RefusalTacticsName::SharedId {
                known: k.to_string(),
                name: name.to_string(),
            });
        }
        if names.first.is_empty() && names.listed.len() < NameRegistry::LISTED_MAX {
            // a new id, or a known label at a new address (one text two crates compiled apart): its next call is
            // the pointer test
            names.listed.push(name);
            return Ok(());
        }
        // one past the list: every name is filed by its id from here on
        names.file_by_id(name)
    }

    /// The book a fill of `symbol` is for: the book of its id in `broker`'s universe
    /// ([`OrderBroker::symbol_id`], by the row's handle), else the run's own when the fill or the run names no
    /// symbol (a single-symbol mount's "mine") or the fill names the run's own text (a broker with no
    /// universe), else none (not this run's).
    pub(crate) fn of_fill(&self, broker: &dyn OrderBroker, symbol: Symbol) -> Option<usize> {
        let by_id =
            broker.symbol_id(symbol).and_then(|id| self.all.iter().position(|b| b.symbol == id));
        // the text only when the id finds no book
        let own = || symbol.is_empty() || self.own.is_empty() || *self.own == *symbol.as_str();
        by_id.or_else(|| own().then_some(0))
    }

    /// A run's rare work, ONE function for a bar's start (`end` is `None`) and an order's end (`Some`
    /// of its id), so the inliner, which cannot tell which a call asks, copies it into neither of
    /// `crate::RuleRun`'s two callers, whose own line is then field tests alone. At a bar's start the declared
    /// books' ids are asked the first time (`Books::resolve`) and every book settles (`TacticsBook::settle`);
    /// at an order's end the book it is filed in forgets it, and an exit waiting for an entry that ended with
    /// it dies too.
    /// How often: per bar while anything rests or waits ([`Books::quiet`]), per order end.
    pub(crate) fn rare(&mut self, broker: &mut dyn OrderBroker, end: Option<OrderStrategyId>) {
        match end {
            None => {
                self.resolve(broker);
                for book in &mut self.all {
                    book.settle(broker);
                }
                self.quiet = self.quiet_now();
            }
            Some(id) => {
                if let Some(at) = self.all.iter_mut().position(|book| book.end(id)) {
                    self.all[at].retire_guards(broker);
                    self.quiet = self.quiet_now();
                }
            }
        }
    }

    /// Whether a bar's settle would do nothing: the declared books' ids are known and no book holds an order or an
    /// exit (`TacticsBook::settle`). What [`Books::quiet`] keeps.
    /// How often: per acting pass's end, per fill, per order end that finds its order, per settle.
    pub(crate) fn quiet_now(&self) -> bool {
        let quiet = |b: &TacticsBook| {
            let exits = b.spent.len() | b.waiting.len() | b.waiting_guards.len() | b.dormant.len();
            (b.named.len() | exits) == 0
        };
        self.resolved && self.all.iter().all(quiet)
    }
}

impl TacticsBook {
    /// An empty book of `symbol`.
    fn of(symbol: SymbolId, bound_exits: bool) -> TacticsBook {
        TacticsBook { symbol, bound_exits, ..TacticsBook::default() }
    }

    /// Where the order `id` names is filed; `None` for an id the book files no order under, and for
    /// `None` (a fill no order of the strategy made).
    pub(crate) fn filed(&self, id: Option<OrderStrategyId>) -> Option<usize> {
        let id = id?;
        self.named.iter().position(|n| n.id == Some(id))
    }

    /// What the next leg of the exit `name` joins (`vike_model::OrderBroker::place_exit_leg`'s
    /// `joins`): the exit its legs still on the book joined, `None` when none is (the leg starts it).
    pub(crate) fn joins(&self, name: Name) -> Option<OrderStrategyId> {
        self.named.iter().filter(|n| n.rests() && n.name == name).find_map(|n| n.exit)
    }

    /// How many lots names a book numbers by a scan of `opened` alone; past it, by their id too
    /// (`NameRegistry::lots`): the most at which the scan still costs no more than a probe. MEASURED (the CI box,
    /// 2026-12-28, `perf stat` of a call over n known lots names in turn): a scan costs 38 + 3n instructions a
    /// call, a probe 76 (out of line, `TacticsBook::lots_id_by_id`), so they cross past 12.
    pub(crate) const LOTS_LISTED_MAX: usize = 12;

    /// The number of the lots name `lots` (`TacticsBook::opened`), given on first use, and counted
    /// by that number after: a scan of a book's few lots names ([`TacticsBook::LOTS_LISTED_MAX`]), as
    /// before, else one probe by its id (`TacticsBook::lots_id_by_id`), however many the book has numbered.
    /// How often: per order placed or restated, per close, per fill no order made.
    pub(crate) fn lots_id(&mut self, lots: Name) -> usize {
        if self.opened.len() <= Self::LOTS_LISTED_MAX {
            if let Some(id) = self.opened.iter().position(|(name, ..)| looked_at(*name) == lots) {
                return id;
            }
            if self.opened.len() < Self::LOTS_LISTED_MAX {
                self.opened.push((lots, 0, None));
                return self.opened.len() - 1;
            }
        }
        // one past the list: every number is found by its id from here on
        self.lots_id_by_id(lots)
    }

    /// `lots_id` past the book's list: one probe by its id (`NameRegistry::lots`), a new name's row pushed. The
    /// call that takes the book past its list, and the first after a restore (`TacticsBook::number_opened`),
    /// numbers every row first, an id's first row its number, as a scan finds it. Out of line, so `lots_id`, which
    /// `Tactics::place` runs per order, carries none of it for a book of few lots names.
    /// How often: per order placed or restated, per close and per fill no order made, of a book past its list.
    #[inline(never)]
    fn lots_id_by_id(&mut self, lots: Name) -> usize {
        let numbers = &mut self.names.get_or_insert_with(Box::default).lots;
        if numbers.is_empty() {
            for (at, (name, ..)) in self.opened.iter().enumerate() {
                numbers.entry(name.id()).or_insert(at);
            }
        }
        *numbers.entry(lots.id()).or_insert_with(|| {
            self.opened.push((lots, 0, None));
            self.opened.len() - 1
        })
    }

    /// Drops the numbers by id (`NameRegistry::lots`) once a restore has put `opened` back
    /// (`crate::saved`): the next `lots_id` past the list numbers its rows anew.
    /// How often: per book, per restore.
    pub(crate) fn number_opened(&mut self) {
        if let Some(names) = &mut self.names {
            names.lots.clear();
        }
    }

    /// What a close of `lots` is shown as: `drop <the label its entry was sent with>`, else `drop
    /// <lots' name>`; numbered `n` under `crate::RuleRun::stacked_closes`.
    pub(crate) fn drop_label(&mut self, lots: Name, n: Option<u32>) -> String {
        let at = self.lots_id(lots);
        let shown = self.opened[at].2.as_deref().map_or_else(|| lots.label(), Cow::Borrowed);
        match n {
            None => format!("drop {shown}"),
            Some(n) => format!("drop {shown} {n}"),
        }
    }

    /// Whether the fills-a-day cap leaves the verbs acting at `ts` (`crate::RuleRun::fills_a_day`).
    pub(crate) fn uncapped(&self, ts: i64) -> bool {
        self.capped_day.is_none_or(|day| day != ts.div_euclid(MS_PER_DAY))
    }

    /// What the exits of `lots` other than `name` hold of them, each exit once, whether its legs
    /// rest, wait for their entry or have no level (`bound_exits`). The exits of one `group` are
    /// alternatives (one fill pulls the rest), so one of that group holds nothing against another.
    pub(crate) fn reserved(&self, name: Name, lots: Name, group: Option<Name>) -> f64 {
        let legs = self.named.iter().filter(|n| n.rests() && n.leg.is_guard() && n.lots == lots);
        let legs = legs.map(|n| (n.name, n.ticket.size, n.group));
        let waiting = self.waiting_guards.iter().filter(|w| w.lots == lots);
        let trails = self.waiting.iter().filter(|w| w.lots == lots);
        let dormant = self.dormant.iter().filter(|d| d.lots == lots);
        let held = legs
            .chain(waiting.map(|w| (w.name, w.claim, w.group)))
            .chain(trails.map(|w| (w.name, w.size, w.group)))
            .chain(dormant.map(|d| (d.name, d.size, d.group)));
        let mut seen: Vec<Name> = Vec::new();
        let mut total = 0.0;
        for (exit, size, theirs) in held {
            let alternative = group.is_some() && theirs == group;
            if exit != name && !alternative && !seen.contains(&exit) {
                seen.push(exit);
                total += size;
            }
        }
        total
    }

    /// Cancels every order `gone` names that still rests (one not sent yet is only dropped).
    pub(crate) fn pull_where(
        &mut self,
        broker: &mut dyn OrderBroker,
        gone: impl Fn(&TacticsBookSentOrder) -> bool,
    ) {
        for n in &mut self.named {
            if n.rests() && gone(n) {
                if let Some(id) = n.id {
                    broker.cancel(id);
                }
                n.cancelled = true;
            }
        }
    }

    /// Whether the lots of `name` are held: what is bound to them under `bound_exits`, the lots
    /// themselves otherwise.
    pub(crate) fn holds(&self, name: Name) -> bool {
        holds_in(self.bound_exits, &self.bindings, &self.lots, name)
    }

    pub(crate) fn held_in(&self, name: Name) -> f64 {
        if self.bound_exits {
            self.bindings.iter().filter(|b| b.name == name).map(|b| b.left).sum()
        } else {
            self.lots.iter().filter(|l| l.name == name).map(|l| l.qty).sum()
        }
    }

    /// What the `entries_max` limit counts.
    pub(crate) fn entries_held(&self) -> usize {
        if self.bound_exits { self.bindings.len() } else { self.lots.len() }
    }

    /// The fill price of the oldest held entry of `name`.
    pub(crate) fn entry_price(&self, name: Name) -> Option<f64> {
        if self.bound_exits {
            self.bindings.iter().find(|b| b.name == name).map(|b| b.price)
        } else {
            self.lots.iter().find(|l| l.name == name).map(|l| l.price)
        }
    }

    /// Takes `fill` off the bindings, after it is booked on the lots; what it opens is bound to, and
    /// counted under, the lots numbered `opens`.
    fn bind(&mut self, fill: &Fill, closed: f64, own: Option<Name>, opens: usize) {
        let flat = self.lots.is_empty();
        let (name, count, _) = &mut self.opened[opens];
        if lots::bind(&mut self.bindings, fill, closed, own, *name, flat) {
            *count += 1;
        }
    }

    /// An exit dies with its lots, unless an entry of that name is still to come. In place, every
    /// bar: nothing is moved, collected or cloned.
    pub(crate) fn retire_guards(&mut self, broker: &mut dyn OrderBroker) {
        let (bound, bindings, booked, named) =
            (self.bound_exits, &self.bindings, &self.lots, &self.named);
        let holds = |name: Name| holds_in(bound, bindings, booked, name);
        let coming = |lots: Name| coming_in(named, lots);
        let opened = &self.opened;
        // a rule with no exit keeps all four empty: skip the four (out-of-line) retains every bar
        let none = self.spent.is_empty()
            && self.waiting.is_empty()
            && self.waiting_guards.is_empty()
            && self.dormant.is_empty();
        if !none {
            self.spent.retain(|&(_, lots, _)| holds(opened[lots].0));
            self.waiting.retain(|w| coming(w.lots));
            // One whose entry has just filled is sent by `RuleRun::on_fill` right after.
            self.waiting_guards.retain(|w| coming(w.lots) || holds(w.lots));
            self.dormant.retain(|d| coming(d.lots) || holds(d.lots));
        }
        // a cancelled leg moves neither what is held nor which entry rests: each is judged as met
        for at in 0..self.named.len() {
            let n = &self.named[at];
            if n.rests()
                && n.leg.is_guard()
                && !self.holds(n.lots)
                && !coming_in(&self.named, n.lots)
            {
                if let Some(id) = n.id {
                    broker.cancel(id);
                }
                self.named[at].cancelled = true;
            }
        }
    }

    /// Before a rule runs: an order cancelled since the last bar is forgotten.
    pub(crate) fn settle(&mut self, broker: &mut dyn OrderBroker) {
        self.named.retain(TacticsBookSentOrder::rests);
        self.retire_guards(broker);
    }

    /// The order `id` names has ended (a terminal lifecycle event); `true` when it was filed.
    pub(crate) fn end(&mut self, id: OrderStrategyId) -> bool {
        let before = self.named.len();
        self.named.retain(|n| n.id != Some(id));
        self.named.len() != before
    }

    /// Books `fill` of the order its id names, and does what that fill sets off: a filled entry
    /// sends the trailing legs waiting for it, a filled exit is spent and pulls its other legs, a
    /// group member pulls the rest of its group, the resting entries are resized, and the
    /// fills-a-day cap counts it. `Some(lots)` when an entry of `lots` filled. `filed` is where the
    /// fill's order is filed (`TacticsBook::filed` of its id, which the caller asks once); a fill whose id
    /// the book does not know (none: the engine's margin call) only closes lots. What it sends trades the
    /// book's symbol, with the run's cap and touch rule (`setup`). `tick` prices a trail that waited and the
    /// cap's close, nothing else: its caller asks the grid for it only when the book holds one of the two.
    pub(crate) fn on_fill(
        &mut self,
        broker: &mut dyn OrderBroker,
        setup: &Setup,
        fill: &Fill,
        filed: Option<usize>,
        held: f64,
        tick: Option<f64>,
    ) -> Option<Name> {
        let Some(at) = filed else {
            self.on_cover(broker, fill, held);
            return None;
        };
        let n = &mut self.named[at];
        n.ticket.size -= fill.size;
        // nothing left to ask, or a reduce-only order with nothing left on the side it reduces
        let ended = n.ticket.size <= LOT_DUST
            || (n.ticket.reduce_only && held * f64::from(n.ticket.side) >= 0.0);
        let who = if ended { self.named.remove(at) } else { self.named[at].clone() };
        let closed = closes_of(&self.lots, fill);
        book_fill(&mut self.lots, fill, who.lots);
        let own = (who.leg.is_guard() || who.leg == TacticsBookLeg::Drop) && who.lots != Name::NONE;
        self.bind(fill, closed, own.then_some(who.lots), who.lots_id);
        if who.leg == TacticsBookLeg::Lot {
            self.arm_trails(broker, who.lots, fill.price, (tick, setup.touch_at_market));
        }
        if who.leg.is_guard() {
            self.spent.push((who.name, who.lots_id, who.epoch));
            self.pull_where(broker, |n| n.id != who.id && n.name == who.name && n.leg.is_guard());
        }
        if let Some(group) = who.group {
            self.pull_where(broker, |n| n.id != who.id && n.group == Some(group));
        }
        // no order rests and no exit is filed (a market entry that filled whole, alone on its book): there is no
        // guard to retire and no entry to resize, so neither is called (the test a bar makes before it settles,
        // `crate::RuleRun`'s `on_bar`). Called on the empty lists they cost ~110 instructions a fill (callgrind
        // 2026-12-25, core_stepper's `core` row).
        let exits =
            self.spent.len() | self.waiting.len() | self.waiting_guards.len() | self.dormant.len();
        let quiet = (self.named.len() | exits) == 0;
        if !quiet {
            self.retire_guards(broker);
            self.resize_entries(broker, held);
        }
        if let Some(cap) = setup.fills_a_day {
            self.count_against_cap(broker, fill, (cap, tick), held);
        }
        (who.leg == TacticsBookLeg::Lot).then_some(who.lots)
    }

    /// A fill no order of the book made (the engine's margin call names no order): it only closes
    /// lots, and the exits of lots it emptied die. Not counted against the fills-a-day cap.
    fn on_cover(&mut self, broker: &mut dyn OrderBroker, fill: &Fill, held: f64) {
        let closed = closes_of(&self.lots, fill);
        book_fill(&mut self.lots, fill, Name::NONE);
        let unnamed = self.lots_id(Name::NONE);
        self.bind(fill, closed, None, unnamed);
        self.retire_guards(broker);
        self.resize_entries(broker, held);
    }

    /// What the fills-a-day cap does on the fill that reaches it: it cancels every order, closes what
    /// is held (`OrderBroker::place_close_from_fill`: live, a reduce-only market order; a simulator
    /// fills it from the fill's own price on the grid, its nearest tick by `vike_model::round_to`), and
    /// the verbs do nothing until the UTC day ends.
    fn count_against_cap(
        &mut self,
        broker: &mut dyn OrderBroker,
        fill: &Fill,
        (cap, tick): (usize, Option<f64>),
        held: f64,
    ) {
        let day = fill.timestamp.div_euclid(MS_PER_DAY);
        if self.fill_day != day {
            self.fill_day = day;
            self.fills_today = 0;
        }
        self.fills_today += 1;
        if self.fills_today != cap {
            return;
        }
        self.capped_day = Some(day);
        self.waiting.clear();
        self.waiting_guards.clear();
        self.dormant.clear();
        self.pull_where(broker, |_| true);
        if held != 0.0 {
            let ticket =
                TacticsBookTicket::exit(OrderPlacement::Market, closing_side(held), held.abs());
            let name = Name::CAP_CLOSE;
            let level = round_to(fill.price, tick);
            let (side, size) = (ticket.side, ticket.size);
            let id = broker.place_close_from_fill(self.symbol, &name.label(), side, size, level);
            let lots_id = self.lots_id(Name::NONE);
            self.named.push(TacticsBookSentOrder {
                id: Some(id),
                exit: None,
                name,
                leg: TacticsBookLeg::Drop,
                lots: Name::NONE,
                lots_id,
                group: None,
                label: None,
                sizes: None,
                epoch: 0,
                ticket,
                cancelled: false,
            });
        }
    }

    /// Sends the trailing legs that waited for this entry, which filled at `entry`. Every entry's fill asks it, so
    /// with no trail waiting (a rule that trails nothing) it returns at once: taking the empty list, splitting it
    /// into two new ones and setting up the loop cost ~60 instructions a fill (callgrind 2026-12-25, core_stepper's
    /// `core` row), and sent nothing.
    fn arm_trails(
        &mut self,
        broker: &mut dyn OrderBroker,
        lots: Name,
        entry: f64,
        (tick, touch_at_market): (Option<f64>, bool),
    ) {
        if self.waiting.is_empty() {
            return;
        }
        let (now, later): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.waiting).into_iter().partition(|w| w.lots == lots);
        self.waiting = later;
        for w in now {
            let ticket = match touch_level(w.trail, entry, w.side, tick) {
                Some(level) => touch_ticket(level, w.side, w.size, touch_at_market),
                None => {
                    let activation = Some(activation(w.trail, entry, w.side, tick));
                    let trail = w.trail.by_ticks * tick.unwrap_or(0.0);
                    TacticsBookTicket::exit(
                        OrderPlacement::Trailing { trail, activation },
                        w.side,
                        w.size,
                    )
                }
            };
            let joins = self.joins(w.name);
            let label = w.label.as_deref().map_or_else(|| w.name.label(), Cow::Borrowed);
            let (symbol, side, size) = (self.symbol, ticket.side, ticket.size);
            let id = broker.place_exit_leg(symbol, joins, &label, side, size, ticket.kind);
            let epoch = self.opened[w.lots_id].1;
            self.named.push(TacticsBookSentOrder {
                id: Some(id),
                exit: Some(joins.unwrap_or(id)),
                name: w.name,
                leg: TacticsBookLeg::Trail,
                lots: w.lots,
                lots_id: w.lots_id,
                group: w.group,
                label: w.label,
                sizes: None,
                epoch,
                ticket,
                cancelled: false,
            });
        }
    }

    /// While the position is on a resting entry's own side there is nothing for it to close, so it
    /// asks only what it asked; otherwise its full size. An entry of size 0, there only to close the
    /// position it faced, is cancelled once there is nothing for it to close. A standalone entry
    /// (`TacticsBookTicket::standalone`) is cancelled and placed anew at its new size, under a new id.
    fn resize_entries(&mut self, broker: &mut dyn OrderBroker, held: f64) {
        let mut renewed = Vec::new();
        for n in self.named.iter_mut().filter(|n| n.rests()) {
            let Some((asked, full)) = n.sizes else { continue };
            let size =
                if held != 0.0 && (held > 0.0) == (n.ticket.side > 0) { asked } else { full };
            if n.ticket.size != size {
                n.ticket.size = size;
                // one held unsent goes at its new size
                let Some(id) = n.id else { continue };
                if n.ticket.standalone() {
                    broker.cancel(id);
                    n.cancelled = true;
                    if size > 0.0 {
                        renewed.push(n.clone());
                    }
                } else {
                    broker.modify(id, Some(size), None, None);
                }
            }
        }
        for mut n in renewed {
            n.cancelled = false;
            let t = n.ticket;
            let id = broker.place(self.symbol, &n.label(), t.side, t.size, t.kind, t.reduce_only);
            n.id = Some(id);
            self.named.push(n);
        }
        self.pull_where(broker, |n| n.ticket.size <= 0.0);
    }
}

#[cfg(test)]
#[path = "book_tests.rs"]
mod book_tests;
