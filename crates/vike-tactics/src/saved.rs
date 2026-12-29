//! The book a restart keeps: what `crate::RuleRun` answers `vike_model::Strategy::save_state` with, and reads back
//! in `load_state`. The core writes it to the mount's state sidecar at a clean shutdown and, when
//! `vike_config::Config::strategy_state_save_ms` is set, on that timer
//! (`crates/vike-core/src/runtime/cold/timers.rs`'s `save_all_strategy_state`), and hands it back when the mount is built
//! again, so a strategy that restarts still knows its lots and the orders it rests.
//!
//! **What is saved**, each book under its symbol's TEXT (the run's own, then each one `crate::RuleRun::trades`
//! declared), never its number: every order the book holds (`TacticsBook::named`; one whose cancel was sent and
//! whose end is not yet heard is saved cancelled, so it counts as gone), its lots and bindings, the exits that fired,
//! wait for their entry or hold a share with no level, the stacked closes counted, and the fills-a-day cap's day
//! and count. A restored order keeps its `vike_model::OrderStrategyId` (decision 0313), so its fill and its end,
//! which the core delivers under that id, find it. An order whose end the old process heard AFTER the save is never
//! told again: the next modify of it is refused `vike_model::RefusalOrderDenial::NoSuchOrder`, which
//! `RuleRun::on_order_event` takes as its end (so a stop is placed again under a new id).
//!
//! **What is not**: the run's options (the run that loads states them), each book's symbol number and read index
//! and the run's names (asked of the broker and filed again on the next pass: `Books::resolved` goes `false`), the
//! caches (`Books::atr`, `Books::closed_net`, `Books::input_places`) and what is empty between passes. An order held
//! unsent lives within one pass, so none is saved. Nor is the book of a symbol the run did not declare (a backtest's,
//! made on its first `crate::Tactics::on`): live, `on` reaches the declared symbols alone.
//!
//! **Loading** reads the state whole and checks it before it writes a book, so a refusal leaves nothing half-loaded:
//! another version than [`SAVED_VERSION`], a state that does not read, or a book of a symbol the run no longer
//! trades is refused (`crate::refusals::RefusalTacticsSaved`), and the core then starts the strategy with an empty
//! book and a warning. A declared symbol the state holds no book of starts empty. An order's kind is saved in this
//! module's own form (`SavedPlacement`), never `vike_model::OrderPlacement`'s serde.
//!
//! ⚠ **The save is a moment.** With no save timer the last save is the previous clean shutdown's, so after a crash
//! the book can be a whole session older than the orders the core restored:
//! - the fill of an order sent after the save names an id the book does not hold, and books an unnamed lot, as a
//!   fill no order made does (`TacticsBook::on_fill`);
//! - an order that ended after the save stays on the book until a modify of it is refused (above), and one the rule
//!   never names again stays (an entry so held still counts toward `RuleDefaults::entries_max`);
//! - a lot closed after the save stays booked: the fill that closed it was heard by the old process alone.

use serde::{Deserialize, Serialize};
use vike_model::{
    OrderPeg, OrderPegAnchor, OrderPlacement, OrderSide, OrderStrategyId, StrategyState,
    StrategyStateRefusal,
};

use crate::book::{
    Books, TacticsBook, TacticsBookDormantExit, TacticsBookLeg, TacticsBookSentOrder,
    TacticsBookTicket, TacticsBookWaitingGuard, TacticsBookWaitingTrail,
};
use crate::lots::{TacticsBookBinding, TacticsBookLot};
use crate::name::Name;
use crate::refusals::RefusalTacticsSaved;
use crate::verbs::{Level, TacticsTrail};

/// The form of the saved book this build writes and reads.
pub(crate) const SAVED_VERSION: u32 = 1;

/// A [`Name`] as it is saved (`Name::saved`, read back by `Name::restored`): its id, its label's text, its number
/// and its side (`+1`, `-1`).
#[derive(Serialize, Deserialize)]
pub(crate) struct SavedName {
    pub(crate) id: u64,
    pub(crate) base: String,
    pub(crate) part: Option<u32>,
    pub(crate) side: Option<i32>,
}

/// The saved state: its version, and a book per symbol.
#[derive(Serialize, Deserialize)]
struct Saved {
    v: u32,
    books: Vec<SavedBook>,
}

/// The version alone, read before the rest: a later build's books may not read as this one's.
#[derive(Deserialize)]
struct SavedVersion {
    v: u32,
}

/// One [`TacticsBook`], under its symbol's text.
#[derive(Serialize, Deserialize)]
struct SavedBook {
    symbol: String,
    named: Vec<SavedOrder>,
    spent: Vec<(SavedName, usize, usize)>,
    opened: Vec<(SavedName, usize, Option<String>)>,
    waiting: Vec<SavedTrail>,
    lots: Vec<SavedLot>,
    bindings: Vec<SavedBinding>,
    waiting_guards: Vec<SavedGuard>,
    dormant: Vec<SavedDormant>,
    drops: u32,
    fill_day: i64,
    fills_today: usize,
    capped_day: Option<i64>,
}

/// A [`TacticsBookSentOrder`] that was sent: its id is known.
#[derive(Serialize, Deserialize)]
struct SavedOrder {
    id: OrderStrategyId,
    exit: Option<OrderStrategyId>,
    name: SavedName,
    leg: TacticsBookLeg,
    lots: SavedName,
    lots_id: usize,
    group: Option<SavedName>,
    label: Option<String>,
    sizes: Option<(f64, f64)>,
    epoch: usize,
    ticket: SavedTicket,
    cancelled: bool,
}

/// A [`TacticsBookTicket`], its kind as [`SavedPlacement`].
#[derive(Serialize, Deserialize)]
struct SavedTicket {
    kind: SavedPlacement,
    side: i32,
    size: f64,
    reduce_only: bool,
}

/// An [`OrderPlacement`] as it is saved: this module's own form, so `OrderPlacement`'s serde stays the one wire's
/// (its doc), and a kind added to it fails to compile here until it is given a saved form. A peg is saved as
/// [`SavedPeg`], for the same reason.
#[derive(Serialize, Deserialize)]
enum SavedPlacement {
    Market,
    Limit { price: f64 },
    Stop { trigger: f64 },
    StopLimit { trigger: f64, limit: f64 },
    TakeProfit { trigger: f64, limit: Option<f64> },
    Trailing { trail: f64, activation: Option<f64> },
    Pegged { peg: SavedPeg },
    Iceberg { price: f64, display: f64 },
}

/// An [`OrderPeg`] as it is saved: never through its serde, which refuses a term it does not know (one wire's
/// `deny_unknown_fields`), so a term added to it would refuse every saved book holding a pegged order.
#[derive(Serialize, Deserialize)]
struct SavedPeg {
    anchor: SavedPegAnchor,
    offset: f64,
}

/// An [`OrderPegAnchor`] as it is saved; an anchor added to it fails to compile here until it is given one.
#[derive(Serialize, Deserialize)]
enum SavedPegAnchor {
    Best,
    Mid,
    Market,
    Primary,
}

impl From<OrderPeg> for SavedPeg {
    fn from(p: OrderPeg) -> SavedPeg {
        let anchor = match p.anchor {
            OrderPegAnchor::Best => SavedPegAnchor::Best,
            OrderPegAnchor::Mid => SavedPegAnchor::Mid,
            OrderPegAnchor::Market => SavedPegAnchor::Market,
            OrderPegAnchor::Primary => SavedPegAnchor::Primary,
        };
        SavedPeg { anchor, offset: p.offset }
    }
}

impl From<SavedPeg> for OrderPeg {
    fn from(p: SavedPeg) -> OrderPeg {
        let anchor = match p.anchor {
            SavedPegAnchor::Best => OrderPegAnchor::Best,
            SavedPegAnchor::Mid => OrderPegAnchor::Mid,
            SavedPegAnchor::Market => OrderPegAnchor::Market,
            SavedPegAnchor::Primary => OrderPegAnchor::Primary,
        };
        OrderPeg { anchor, offset: p.offset }
    }
}

impl From<TacticsBookTicket> for SavedTicket {
    fn from(t: TacticsBookTicket) -> SavedTicket {
        let kind = match t.kind {
            OrderPlacement::Market => SavedPlacement::Market,
            OrderPlacement::Limit { price } => SavedPlacement::Limit { price },
            OrderPlacement::Stop { trigger } => SavedPlacement::Stop { trigger },
            OrderPlacement::StopLimit { trigger, limit } => {
                SavedPlacement::StopLimit { trigger, limit }
            }
            OrderPlacement::TakeProfit { trigger, limit } => {
                SavedPlacement::TakeProfit { trigger, limit }
            }
            OrderPlacement::Trailing { trail, activation } => {
                SavedPlacement::Trailing { trail, activation }
            }
            OrderPlacement::Pegged { peg } => SavedPlacement::Pegged { peg: peg.into() },
            OrderPlacement::Iceberg { price, display } => {
                SavedPlacement::Iceberg { price, display }
            }
        };
        SavedTicket { kind, side: t.side, size: t.size, reduce_only: t.reduce_only }
    }
}

impl From<SavedTicket> for TacticsBookTicket {
    fn from(t: SavedTicket) -> TacticsBookTicket {
        let kind = match t.kind {
            SavedPlacement::Market => OrderPlacement::Market,
            SavedPlacement::Limit { price } => OrderPlacement::Limit { price },
            SavedPlacement::Stop { trigger } => OrderPlacement::Stop { trigger },
            SavedPlacement::StopLimit { trigger, limit } => {
                OrderPlacement::StopLimit { trigger, limit }
            }
            SavedPlacement::TakeProfit { trigger, limit } => {
                OrderPlacement::TakeProfit { trigger, limit }
            }
            SavedPlacement::Trailing { trail, activation } => {
                OrderPlacement::Trailing { trail, activation }
            }
            SavedPlacement::Pegged { peg } => OrderPlacement::Pegged { peg: peg.into() },
            SavedPlacement::Iceberg { price, display } => {
                OrderPlacement::Iceberg { price, display }
            }
        };
        TacticsBookTicket { kind, side: t.side, size: t.size, reduce_only: t.reduce_only }
    }
}

/// A [`TacticsBookLot`], its side `+1` or `-1`.
#[derive(Serialize, Deserialize)]
struct SavedLot {
    name: SavedName,
    side: i32,
    qty: f64,
    price: f64,
    entry_timestamp: i64,
}

/// A [`TacticsBookBinding`], its side `+1` or `-1`.
#[derive(Serialize, Deserialize)]
struct SavedBinding {
    name: SavedName,
    side: i32,
    entry_ms: i64,
    price: f64,
    size: f64,
    left: f64,
}

/// A [`TacticsBookWaitingTrail`], its trail `(after_ticks, by_ticks)`.
#[derive(Serialize, Deserialize)]
struct SavedTrail {
    name: SavedName,
    lots: SavedName,
    lots_id: usize,
    side: i32,
    size: f64,
    trail: (f64, f64),
    group: Option<SavedName>,
    label: Option<String>,
}

/// A [`TacticsBookWaitingGuard`].
#[derive(Serialize, Deserialize)]
struct SavedGuard {
    name: SavedName,
    lots: SavedName,
    size: Option<f64>,
    claim: f64,
    take: Option<Level>,
    cut: Option<Level>,
    group: Option<SavedName>,
    label: Option<String>,
}

/// A [`TacticsBookDormantExit`].
#[derive(Serialize, Deserialize)]
struct SavedDormant {
    name: SavedName,
    lots: SavedName,
    size: f64,
    group: Option<SavedName>,
}

/// The run's books as they are saved (the module doc): always `Some`, an empty book too, since the core keeps the
/// file it holds on a `None` and a book that emptied would come back.
pub(crate) fn save(books: &Books) -> Option<StrategyState> {
    let symbols = std::iter::once(&books.own).chain(&books.declared);
    let saved = symbols.zip(&books.all).map(|(symbol, book)| SavedBook::of(symbol, book));
    let saved = Saved { v: SAVED_VERSION, books: saved.collect() };
    // encoding fails only for a map key that does not serialize, and the saved form holds no map
    StrategyState::of(&saved).ok()
}

/// Loads `state` into `books`, or refuses it in words having written nothing (the module doc).
pub(crate) fn load(books: &mut Books, state: &StrategyState) -> Result<(), StrategyStateRefusal> {
    let refused = |refusal: RefusalTacticsSaved| StrategyStateRefusal::new(refusal.to_string());
    let SavedVersion { v } = state.read().map_err(StrategyStateRefusal::new)?;
    if v != SAVED_VERSION {
        return Err(refused(RefusalTacticsSaved::Version { saved: v, reads: SAVED_VERSION }));
    }
    let saved: Saved = state.read().map_err(StrategyStateRefusal::new)?;
    let mut places = Vec::with_capacity(saved.books.len());
    for book in &saved.books {
        let mut symbols = std::iter::once(&books.own).chain(&books.declared);
        let Some(at) = symbols.position(|symbol| **symbol == *book.symbol) else {
            return Err(refused(RefusalTacticsSaved::SymbolGone { symbol: book.symbol.clone() }));
        };
        places.push(at);
    }
    let mut restored: Vec<TacticsBook> =
        std::iter::repeat_with(TacticsBook::default).take(1 + books.declared.len()).collect();
    for (at, book) in places.into_iter().zip(saved.books) {
        restored[at] = book.book();
    }
    for (old, book) in books.all.iter_mut().zip(restored) {
        let (symbol, bound_exits, names) = (old.symbol, old.bound_exits, old.names.take());
        *old = TacticsBook { symbol, bound_exits, names, ..book };
        old.number_opened();
    }
    books.resolved = false;
    books.quiet = false;
    Ok(())
}

fn label_saved(label: Option<&str>) -> Option<String> {
    label.map(str::to_string)
}

fn label_restored(label: Option<String>) -> Option<Box<str>> {
    label.map(String::into_boxed_str)
}

impl SavedBook {
    /// `book`, of `symbol`, as it is saved.
    fn of(symbol: &str, book: &TacticsBook) -> SavedBook {
        let named = book.named.iter().filter_map(|n| {
            // one held unsent between passes is one its pass cancelled with its entry (`Tactics::send_held`)
            debug_assert!(
                n.id.is_some() || n.cancelled,
                "an order resting between passes was sent"
            );
            Some(SavedOrder {
                id: n.id?,
                exit: n.exit,
                name: n.name.saved(),
                leg: n.leg,
                lots: n.lots.saved(),
                lots_id: n.lots_id,
                group: n.group.map(Name::saved),
                label: label_saved(n.label.as_deref()),
                sizes: n.sizes,
                epoch: n.epoch,
                ticket: n.ticket.into(),
                cancelled: n.cancelled,
            })
        });
        let opened = book
            .opened
            .iter()
            .map(|(lots, filled, label)| (lots.saved(), *filled, label_saved(label.as_deref())));
        let waiting = book.waiting.iter().map(|w| SavedTrail {
            name: w.name.saved(),
            lots: w.lots.saved(),
            lots_id: w.lots_id,
            side: w.side,
            size: w.size,
            trail: (w.trail.after_ticks, w.trail.by_ticks),
            group: w.group.map(Name::saved),
            label: label_saved(w.label.as_deref()),
        });
        let lots = book.lots.iter().map(|l| SavedLot {
            name: l.name.saved(),
            side: i32::from(l.side),
            qty: l.qty,
            price: l.price,
            entry_timestamp: l.entry_timestamp,
        });
        let bindings = book.bindings.iter().map(|b| SavedBinding {
            name: b.name.saved(),
            side: i32::from(b.side),
            entry_ms: b.entry_ms,
            price: b.price,
            size: b.size,
            left: b.left,
        });
        let waiting_guards = book.waiting_guards.iter().map(|w| SavedGuard {
            name: w.name.saved(),
            lots: w.lots.saved(),
            size: w.size,
            claim: w.claim,
            take: w.take,
            cut: w.cut,
            group: w.group.map(Name::saved),
            label: label_saved(w.label.as_deref()),
        });
        let dormant = book.dormant.iter().map(|d| SavedDormant {
            name: d.name.saved(),
            lots: d.lots.saved(),
            size: d.size,
            group: d.group.map(Name::saved),
        });
        SavedBook {
            symbol: symbol.to_string(),
            named: named.collect(),
            spent: book
                .spent
                .iter()
                .map(|&(exit, lots, opened)| (exit.saved(), lots, opened))
                .collect(),
            opened: opened.collect(),
            waiting: waiting.collect(),
            lots: lots.collect(),
            bindings: bindings.collect(),
            waiting_guards: waiting_guards.collect(),
            dormant: dormant.collect(),
            drops: book.drops,
            fill_day: book.fill_day,
            fills_today: book.fills_today,
            capped_day: book.capped_day,
        }
    }

    /// The book this saved, its symbol, options and names left to the run that loads it.
    fn book(self) -> TacticsBook {
        let group = |g: Option<SavedName>| g.as_ref().map(Name::restored);
        let named = self.named.into_iter().map(|n| TacticsBookSentOrder {
            id: Some(n.id),
            exit: n.exit,
            name: Name::restored(&n.name),
            leg: n.leg,
            lots: Name::restored(&n.lots),
            lots_id: n.lots_id,
            group: group(n.group),
            label: label_restored(n.label),
            sizes: n.sizes,
            epoch: n.epoch,
            ticket: n.ticket.into(),
            cancelled: n.cancelled,
        });
        let spent = self
            .spent
            .into_iter()
            .map(|(exit, lots, opened)| (Name::restored(&exit), lots, opened));
        let opened = self
            .opened
            .into_iter()
            .map(|(lots, filled, label)| (Name::restored(&lots), filled, label_restored(label)));
        let waiting = self.waiting.into_iter().map(|w| TacticsBookWaitingTrail {
            name: Name::restored(&w.name),
            lots: Name::restored(&w.lots),
            lots_id: w.lots_id,
            side: w.side,
            size: w.size,
            trail: TacticsTrail { after_ticks: w.trail.0, by_ticks: w.trail.1 },
            group: group(w.group),
            label: label_restored(w.label),
        });
        let lots = self.lots.into_iter().map(|l| TacticsBookLot {
            name: Name::restored(&l.name),
            side: OrderSide::of(l.side),
            qty: l.qty,
            price: l.price,
            entry_timestamp: l.entry_timestamp,
        });
        let bindings = self.bindings.into_iter().map(|b| TacticsBookBinding {
            name: Name::restored(&b.name),
            side: OrderSide::of(b.side),
            entry_ms: b.entry_ms,
            price: b.price,
            size: b.size,
            left: b.left,
        });
        let waiting_guards = self.waiting_guards.into_iter().map(|w| TacticsBookWaitingGuard {
            name: Name::restored(&w.name),
            lots: Name::restored(&w.lots),
            size: w.size,
            claim: w.claim,
            take: w.take,
            cut: w.cut,
            group: group(w.group),
            label: label_restored(w.label),
        });
        let dormant = self.dormant.into_iter().map(|d| TacticsBookDormantExit {
            name: Name::restored(&d.name),
            lots: Name::restored(&d.lots),
            size: d.size,
            group: group(d.group),
        });
        TacticsBook {
            named: named.collect(),
            spent: spent.collect(),
            opened: opened.collect(),
            waiting: waiting.collect(),
            lots: lots.collect(),
            bindings: bindings.collect(),
            waiting_guards: waiting_guards.collect(),
            dormant: dormant.collect(),
            drops: self.drops,
            fill_day: self.fill_day,
            fills_today: self.fills_today,
            capped_day: self.capped_day,
            ..TacticsBook::default()
        }
    }
}
