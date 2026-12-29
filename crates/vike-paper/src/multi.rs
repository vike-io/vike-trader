//! N per-symbol paper books behind one `ExecutionClient`: `ExecutionClientPaperMulti`.

use std::collections::{HashMap, VecDeque};
use std::hash::BuildHasherDefault;
use std::ops::{Index, IndexMut};
use std::sync::Arc;

use vike_execution::ExecutionClient;
use vike_marketdata::{Bar, BarSides, Symbol, WordHash};
use vike_model::OrderRequest;
use vike_model::events::{Event, OrderSubmitted};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use crate::client::ExecutionClientPaper;
use crate::refusals::RefusalPaperOrder;

/// A door's answer (`ExecutionClient`'s), its book's as it is.
type Sent = Result<(), &'static str>;

/// Phase D remainder: N per-symbol paper books behind ONE `ExecutionClient` — the
/// multi-symbol paper twin. Each book keeps `ExecutionClientPaper`'s single-symbol
/// engine-primitive fill semantics untouched (r7 law); this wrapper only ROUTES:
/// submits by `request.symbol` (a miss synthesizes the terminal `OrderRejected` — the
/// dead-path rule: no order silently vanishes), bars by `bar.symbol` (None = every book,
/// the single-book compatibility case), cancels/modifies broadcast (books no-op silently
/// on unknown order client ids). It rewrites nothing: a book's fill is named `paper-<order client id>-<n>`,
/// so two books sharing one account (which refuses a fill under a trade id it already folded) never
/// name two fills alike.
///
/// **Combos are NOT routed here** (combo PR-3): a combo's `symbol` is empty and its legs span
/// several instruments, so there is no single book to route it to. It therefore falls into the
/// no-book arm below and is terminally `OrderRejected` — loudly, per the dead-path rule, never
/// silently dropped or half-routed to one leg's book. Drive a combo through a single
/// `ExecutionClientPaper` fed symbol-tagged bars for every leg instead; that book prices legs from
/// `leg_marks` regardless of its own `symbol`.
#[derive(Default)]
pub struct ExecutionClientPaperMulti {
    /// The books by their symbol's INTERNED handle, in registration order: a bar finds its book by the handle it
    /// carries (one hash of the handle's stored word, no text read), or by the position the core planned for its
    /// series (`ExecutionClient::on_bar_sides_at`, no hash), a verb naming a symbol's text interns it once where it
    /// enters. Never removed from: a position, once a symbol's, stays its own.
    books: Books,
    /// The positions of the books that may hold events, DESCENDING (every book a call queued an event in is
    /// listed, `with_book`): `poll_events` drains the first book that holds one in registration order, the list's
    /// LAST, as a scan of every book did, without visiting the books that hold none. Descending, so a drained book
    /// leaves by a pop, which shifts no entry.
    ready: Vec<usize>,
    events: VecDeque<Event>,
    /// The book a symbol with none gets, when set ([`Self::with_book_maker`]): an ACCOUNT-WIDE paper account
    /// (polymarket's, which trades every token the door admits) opens one per token as it comes.
    book_maker: Option<BookMaker>,
    /// The latest instant the core said bars closed at (`ExecutionClient::bars_closed`), which a book the maker opens
    /// later hears too; `None` while it said none.
    closed_through: Option<i64>,
    /// The table the engine's keys are under (`ExecutionClient::share_order_sessions`), which a book added or made
    /// later is given too; `None` while none was shared.
    sessions: Option<Arc<OrderSessions>>,
    /// The lot the engine last stated for each symbol (`ExecutionClient::on_lot`), by its handle: a book added or made
    /// later is given its symbol's, since the engine states a lot where it changes, never per send.
    lots: Vec<(Symbol, f64)>,
}

/// Builds the paper book of a symbol, by its handle ([`ExecutionClientPaperMulti::with_book_maker`]).
type BookMaker = Box<dyn Fn(Symbol) -> ExecutionClientPaper + Send>;

/// **The books in registration order, and each one's position by its symbol's handle**: an `IndexMap`'s two halves,
/// kept apart so the lookup is std's `HashMap::get`, which is `#[inline]` all the way down. `IndexMap::get_index_of`
/// is not: whether it was inlined into the doors below hung on how rustc merged this crate's codegen units, so an
/// unrelated change to the crate made every lookup a call (+5 instr a quote, F0 tick-core-msg-streams, 2026-12-17).
/// A position never moves: nothing is removed, and a re-added symbol's book takes its old place.
#[derive(Default)]
struct Books {
    /// Each book with the handle it was registered under.
    list: Vec<Slot>,
    /// The position in `list` of each handle's book.
    at: HashMap<Symbol, usize, BuildHasherDefault<WordHash>>,
}

/// One book of [`Books`] and the handle it was registered under. `repr(C)`: the book at the slot's own address, as an
/// `IndexMap` bucket held it, so a door reaching a book by position adds no offset to it (F0 folio-core).
#[repr(C)]
struct Slot {
    book: ExecutionClientPaper,
    key: Symbol,
}

impl Books {
    /// The position of `key`'s book.
    #[inline]
    fn get_index_of(&self, key: &Symbol) -> Option<usize> {
        self.at.get(key).copied()
    }

    /// `book` registered under `key`, replacing in its place the book `key` had: its position.
    #[inline]
    fn insert_full(&mut self, key: Symbol, book: ExecutionClientPaper) -> usize {
        match self.at.get(&key) {
            Some(&at) => {
                self.list[at].book = book;
                at
            }
            None => {
                self.list.push(Slot { book, key });
                self.at.insert(key, self.list.len() - 1);
                self.list.len() - 1
            }
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.list.len()
    }

    /// The book of `key`.
    #[inline]
    fn get(&self, key: &Symbol) -> Option<&ExecutionClientPaper> {
        self.get_index_of(key).map(|at| &self.list[at].book)
    }

    /// The book at `at` when it was registered under `key`: a positional door's one check.
    #[inline]
    fn at_key(&mut self, at: usize, key: Symbol) -> Option<&mut ExecutionClientPaper> {
        match self.list.get_mut(at) {
            Some(slot) if slot.key == key => Some(&mut slot.book),
            _ => None,
        }
    }

    #[inline]
    fn values(&self) -> impl Iterator<Item = &ExecutionClientPaper> {
        self.list.iter().map(|slot| &slot.book)
    }

    #[inline]
    fn values_mut(&mut self) -> impl Iterator<Item = &mut ExecutionClientPaper> {
        self.list.iter_mut().map(|slot| &mut slot.book)
    }
}

impl Index<usize> for Books {
    type Output = ExecutionClientPaper;

    #[inline]
    fn index(&self, at: usize) -> &ExecutionClientPaper {
        &self.list[at].book
    }
}

impl IndexMut<usize> for Books {
    #[inline]
    fn index_mut(&mut self, at: usize) -> &mut ExecutionClientPaper {
        &mut self.list[at].book
    }
}

impl ExecutionClientPaperMulti {
    pub fn new() -> Self {
        Self::default()
    }

    /// **An account-wide paper account**: a symbol with no book (an order on it, its quote, its stated contract value)
    /// gets one from `make`, so every symbol the door admits fills on its own book like the venue's (the owner,
    /// 2026-11-16: a manual paper order fills at the current quote on every venue, polymarket included). Without a
    /// maker a symbol with no book is refused, as ever.
    #[must_use]
    pub fn with_book_maker(
        mut self,
        make: impl Fn(Symbol) -> ExecutionClientPaper + Send + 'static,
    ) -> Self {
        self.book_maker = Some(Box::new(make));
        self
    }

    /// The position of `key`'s book (a symbol's interned handle: one hash of its stored word, no text read), made by
    /// the maker when there is none and one is set ([`Self::book_made`]).
    fn book_for(&mut self, key: Symbol) -> Option<usize> {
        match self.books.get_index_of(&key) {
            Some(at) => Some(at),
            None => self.book_made(key),
        }
    }

    /// [`Self::book_for`]'s miss: `key`'s book from the maker, `None` without one. Out of line and cold, so every
    /// order's lookup is the hash alone: F0 2026-12-09 against main, folio-core 100000 10 -8.29 instr/step and 10000
    /// 100 -81.07 (R33's own submit test included).
    #[cold]
    #[inline(never)]
    fn book_made(&mut self, key: Symbol) -> Option<usize> {
        let make = self.book_maker.as_ref().filter(|_| !key.is_empty())?;
        let mut book = make(key);
        if let Some(close) = self.closed_through {
            book.bars_closed(close);
        }
        if let Some(sessions) = &self.sessions {
            book.share_order_sessions(sessions);
        }
        self.give_lot(key, &mut book);
        Some(self.books.insert_full(key, book))
    }

    /// `book`, filed under `key`, given the lot the engine stated for `key`, as `on_lot` routes one.
    fn give_lot(&self, key: Symbol, book: &mut ExecutionClientPaper) {
        if let Some(&(_, lot)) = self.lots.iter().find(|(symbol, _)| *symbol == key) {
            book.on_lot(key, lot);
        }
    }

    /// `f` on the book at `at`, which is then listed in `ready` when it holds an event: every event a book queues is
    /// queued by a call through here, or through `on_bar_sides_at`, which lists its book the same way.
    fn with_book<R>(&mut self, at: usize, f: impl FnOnce(&mut ExecutionClientPaper) -> R) -> R {
        let book = &mut self.books[at];
        let answer = f(book);
        if book.has_events() {
            self.note_ready(at);
        }
        answer
    }

    /// The book at `at` listed in `ready`, once: it holds an event.
    fn note_ready(&mut self, at: usize) {
        if let Err(slot) = self.ready.binary_search_by(|listed| at.cmp(listed)) {
            self.ready.insert(slot, at);
        }
    }

    /// Register one per-symbol book (keyed by its symbol's handle, kept by the book; re-adding replaces, in its
    /// place).
    pub fn add_book(&mut self, mut book: ExecutionClientPaper) {
        if let Some(sessions) = &self.sessions {
            book.share_order_sessions(sessions);
        }
        let key = book.key.symbol;
        self.give_lot(key, &mut book);
        let at = self.books.insert_full(key, book);
        self.with_book(at, |_| ());
    }

    /// The book of `symbol`, by its handle.
    pub fn book(&self, symbol: Symbol) -> Option<&ExecutionClientPaper> {
        self.books.get(&symbol)
    }

    /// The position of the book the order the core numbered `order` rests in, by the number.
    fn book_numbered(&self, order: Option<vike_execution::OrderCoreId>) -> Option<usize> {
        let order = order?;
        self.books.values().position(|book| book.rests_numbered(order))
    }
}

impl ExecutionClient for ExecutionClientPaperMulti {
    type Sessions = OrderSessions;

    fn submit(&mut self, request: &OrderRequest, sessions: &Arc<OrderSessions>) -> Sent {
        self.submit_numbered(request, sessions, None, request.symbol)
    }

    /// Routed with its number to the order's book, found by the order's interned `symbol` (no text read), which names
    /// its events by the number; a dead route's own two events name the order by name alone.
    fn submit_numbered(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        order: Option<vike_execution::OrderCoreId>,
        symbol: Symbol,
    ) -> Sent {
        match self.book_for(symbol) {
            Some(at) => {
                self.with_book(at, |book| book.submit_numbered(request, sessions, order, symbol))
            }
            None => {
                // emitter-split rule: a dead route must synthesize a terminal
                self.events.push_back(Event::OrderSubmitted(OrderSubmitted {
                    order_client_id: request.order_client_id,
                    timestamp: request.timestamp,
                }));
                let why = RefusalPaperOrder::NoBook { symbol: request.symbol };
                self.events.push_back(Event::OrderRejected(vike_model::events::OrderRejected {
                    cause: None,
                    order_client_id: request.order_client_id,
                    timestamp: request.timestamp,
                    error: crate::refusals::refusal_error(&why),
                }));
                Ok(())
            }
        }
    }

    /// Routed as [`ExecutionClient::submit_numbered`] is, to the order's book, which answers by return what it can; a
    /// dead route answers nothing so.
    fn submit_born(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        match self.book_for(symbol) {
            Some(at) => {
                self.with_book(at, |book| book.submit_born(request, sessions, order, symbol))
            }
            None => self.submit_numbered(request, sessions, Some(order), symbol).map(|()| None),
        }
    }

    /// [`Self::submit_born`]'s route to the order's book by its plain door; a dead route takes the full one. How
    /// often: once per plain order a history core's drain sends a portfolio's books.
    fn submit_born_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        match self.book_for(symbol) {
            Some(at) => {
                self.with_book(at, |book| book.submit_born_plain(request, sessions, order, symbol))
            }
            None => self.submit_born(request.into_inner(), sessions, order, symbol),
        }
    }

    /// [`Self::submit_born_plain`]'s route of a plain reduce-only order, by the book's door for one; a dead route takes
    /// the full one. How often: once per plain reduce-only order a history core's drain sends a portfolio's books.
    fn submit_born_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        match self.book_for(symbol) {
            Some(at) => self.with_book(at, |book| {
                book.submit_born_plain_reduce_only(request, sessions, order, symbol)
            }),
            None => self.submit_born(request.into_inner(), sessions, order, symbol),
        }
    }

    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        intent: vike_model::OrderCancelIntent,
    ) -> Sent {
        self.cancel_numbered(key, sessions, None, intent, vike_model::events::CancelCause::User)
    }

    fn modify(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Sent {
        // by the order's interned symbol, made by no maker
        match self.books.get_index_of(&order.symbol) {
            Some(at) => self.with_book(at, |book| book.modify(order, sessions, new_qty, new_price)),
            None => Ok(()),
        }
    }

    /// Routed to the order's book like `modify`, by hand: the trait's default would refuse every
    /// trigger modify here and shadow the book's own.
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Sent {
        match self.books.get_index_of(&order.symbol) {
            Some(at) => self.with_book(at, |book| {
                book.modify_trigger(order, sessions, new_qty, new_price, new_trigger_price)
            }),
            None => Ok(()), // no book holds it, so nothing rests to move: `modify`'s no-op
        }
    }

    /// To the book the numbered order rests in, found by its number; an order no book holds by number is cancelled by
    /// its key, fanned out to every book. Either way the book is handed `cause`, the cause the cancel was sent for,
    /// and answers with it.
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        order: Option<vike_execution::OrderCoreId>,
        intent: vike_model::OrderCancelIntent,
        cause: vike_model::events::CancelCause,
    ) -> Sent {
        if let Some(at) = self.book_numbered(order) {
            return self
                .with_book(at, |book| book.cancel_numbered(key, sessions, order, intent, cause));
        }
        for at in 0..self.books.len() {
            // no-op + no event on books that don't hold it
            self.with_book(at, |book| book.cancel_numbered(key, sessions, None, intent, cause))?;
        }
        Ok(())
    }

    /// Each order by [`ExecutionClient::cancel_numbered`], in order: what the default batch does by key.
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        orders: &[Option<vike_execution::OrderCoreId>],
        intent: vike_model::OrderCancelIntent,
        cause: vike_model::events::CancelCause,
    ) -> Sent {
        for (at, &key) in keys.iter().enumerate() {
            self.cancel_numbered(key, sessions, orders.get(at).copied().flatten(), intent, cause)?;
        }
        Ok(())
    }

    /// To the book the numbered order rests in, found by its number, else routed as [`ExecutionClient::modify`].
    fn modify_numbered(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Sent {
        match self.book_numbered(number) {
            Some(at) => self.with_book(at, |book| {
                book.modify_numbered(order, sessions, number, new_qty, new_price)
            }),
            None => self.modify(order, sessions, new_qty, new_price),
        }
    }

    /// Routed by the number to the book the order rests in, as [`Self::modify_numbered`]; `false` where none does.
    fn modify_numbered_in_place(
        &mut self,
        order: &OrderRequest,
        number: vike_execution::OrderCoreId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> bool {
        match self.book_numbered(Some(number)) {
            Some(at) => self.with_book(at, |book| {
                book.modify_numbered_in_place(order, number, new_qty, new_price)
            }),
            None => false,
        }
    }

    /// To the book the numbered order rests in, found by its number, else routed as [`ExecutionClient::modify_trigger`].
    fn modify_trigger_numbered(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Sent {
        match self.book_numbered(number) {
            Some(at) => self.with_book(at, |book| {
                book.modify_trigger_numbered(
                    order,
                    sessions,
                    number,
                    new_qty,
                    new_price,
                    new_trigger_price,
                )
            }),
            None => self.modify_trigger(order, sessions, new_qty, new_price, new_trigger_price),
        }
    }

    /// The same declaration its per-symbol books make — this client IS N of them, and routing a
    /// modify to one of them does not change what that modify means. Spelled out rather than
    /// inherited from the trait default, for the reason the boxed `ExecutionClient` impl gives:
    /// a default would silently shadow the book's own override.
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        Some(vike_venues::ModifySemantics::InPlaceRemaining)
    }

    /// Its books' events and its own, in order; a book's typed answer has no event here (its book's `poll_events`).
    fn poll_events(&mut self) -> Option<Event> {
        loop {
            match self.poll_numbered()? {
                vike_execution::Polled::Event(event, _) => return Some(event),
                vike_execution::Polled::Book(answer) => {
                    debug_assert!(false, "a typed answer polled as an event: {answer:?}");
                }
            }
        }
    }

    /// The answers in [`ExecutionClient::poll_events`]' order, each event with its book's number for its order, and a
    /// book's typed answer as it is (`ExecutionClientPaper::answering_typed`).
    fn poll_numbered(&mut self) -> Option<vike_execution::Polled> {
        // a book's fill names its order (`paper-<order client id>-<n>`), and an order is in one book
        if let Some(event) = self.events.pop_front() {
            return Some(vike_execution::Polled::Event(event, None));
        }
        // the first book in registration order that holds one: `ready` lists every book that may
        while let Some(&at) = self.ready.last() {
            if let Some(numbered) = self.books[at].poll_numbered() {
                return Some(numbered);
            }
            self.ready.pop();
        }
        None
    }

    /// Exactly whether [`Self::poll_events`] would return an event: its own queue holds one, or a book `ready` lists does.
    fn has_events(&self) -> bool {
        !self.events.is_empty() || self.ready.iter().any(|&at| self.books[at].has_events())
    }

    /// Its books' answer: it emits no fill of its own (only a dead route's submit and rejection), and each book's ids
    /// are unique in that book and carry the order client id, while one order rests in one book (the engine never
    /// sends one id twice: a paper book answers a submit before the next message, so a repeat finds it answered and is
    /// refused, decision 0207), so no two books mint one id.
    fn mints_unique_trade_ids(&self) -> bool {
        self.books.values().all(ExecutionClient::mints_unique_trade_ids)
    }

    fn on_bar(&mut self, bar: &Bar) {
        self.on_bar_sides(bar, None);
    }

    /// Routed as a bar is, its quote sides with it (a wrapper that let the trait default drop them
    /// would fill its books at the mid).
    fn on_bar_sides(&mut self, bar: &Bar, sides: Option<&BarSides>) {
        match bar.symbol {
            // by the handle the bar carries: no text is read
            Some(symbol) => {
                if let Some(at) = self.books.get_index_of(&symbol) {
                    self.with_book(at, |book| book.on_bar_sides(bar, sides));
                }
            }
            // symbol-less bar: the single-book compatibility case — every book sees it
            None => {
                for at in 0..self.books.len() {
                    self.with_book(at, |book| book.on_bar_sides(bar, sides));
                }
            }
        }
    }

    /// The book's position in registration order: a book is never removed and a re-added one keeps its place, so a
    /// position answered stays that symbol's book's.
    fn book_index(&self, symbol: Symbol) -> Option<usize> {
        self.books.get_index_of(&symbol)
    }

    /// The book at `at` takes the bar when its symbol IS the bar's (one handle compare, no hash; kept in a release
    /// build, so a stale or foreign position never hands a bar to another book); any other bar is routed by its
    /// symbol as [`ExecutionClient::on_bar_sides`] routes it (a position the core planned none for, `usize::MAX`).
    fn on_bar_sides_at(&mut self, at: usize, bar: &Bar, sides: Option<&BarSides>) {
        // the book found and checked once, then fed and listed as `with_book` does (which would index it again)
        if let Some(symbol) = bar.symbol
            && let Some(book) = self.books.at_key(at, symbol)
        {
            // the book's `on_bar_sides` in its two halves, the idle one in line and the eager one out of line
            let own_bar = symbol == book.key.symbol;
            if !book.keep_idle_bar(bar, sides, own_bar) {
                book.on_bar_eager(bar, sides, own_bar);
            }
            let events = book.has_events();
            debug_assert_eq!(
                self.books.get_index_of(&symbol),
                Some(at),
                "the position and the hash agree"
            );
            if events {
                self.note_ready(at);
            }
            return;
        }
        self.on_bar_sides(bar, sides);
    }

    /// Routed to `symbol`'s book (a wrapper that let the trait default drop it would keep refusing an IG epic).
    fn on_contract_value(&mut self, symbol: Symbol, value: vike_model::ContractValue) {
        if let Some(at) = self.book_for(symbol) {
            self.with_book(at, |book| book.on_contract_value(symbol, value));
        }
    }

    /// Routed to `symbol`'s book, which takes it as its position (a wrapper that let the trait default drop it would
    /// leave a restored position flat to the book's reduce-only law).
    fn on_position(&mut self, symbol: Symbol, size: f64) {
        if let Some(at) = self.book_for(symbol) {
            self.with_book(at, |book| book.on_position(symbol, size));
        }
    }

    /// Routed to `symbol`'s book, which holds its position on it (a wrapper that let the trait default drop it would
    /// leave the book's reduce-only law reading the raw sum the account no longer holds), and kept: the engine states a
    /// lot where it changes, never per send, so a book the maker opens later ([`Self::book_made`]) or one added later is
    /// given it before its first fill. A symbol with no book has none made here.
    fn on_lot(&mut self, symbol: Symbol, lot: f64) {
        match self.lots.iter_mut().find(|(key, _)| *key == symbol) {
            Some(stated) => stated.1 = lot,
            None => self.lots.push((symbol, lot)),
        }
        if let Some(at) = self.books.get_index_of(&symbol) {
            self.books[at].on_lot(symbol, lot);
        }
    }

    /// Routed to `symbol`'s book (a wrapper that let the trait default drop it would leave the book's minimum in the
    /// wrong money). shortcut: not kept for a book the maker opens later, which only polymarket's account has and
    /// whose table has no money amount; keep it like the lot when a made book can charge one.
    fn on_quote_rate(&mut self, symbol: Symbol, rate: f64) {
        if let Some(at) = self.books.get_index_of(&symbol) {
            self.books[at].on_quote_rate(symbol, rate);
        }
    }

    /// Routed to its symbol's book (a wrapper that let the trait default drop it would lose every restored order).
    fn rest_restored(
        &mut self,
        order: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        match self.book_for(order.request.symbol) {
            Some(at) => self.with_book(at, |book| book.rest_restored(order, mark, last_fill_n)),
            None => false,
        }
    }

    /// Routed to its symbol's book, as a bar is, found by the handle, nothing interned (a wrapper that let the trait
    /// default drop it would leave its books on the bar clock).
    fn on_tick_quote_key(&mut self, symbol: Symbol, bid: f64, ask: f64, timestamp: i64) {
        if let Some(at) = self.book_for(symbol) {
            // the book found by this very handle: its quote door's own symbol test would only answer yes
            self.with_book(at, |book| book.quote_now(bid, ask, timestamp));
        }
    }

    /// Routed to its symbol's book, found by the handle. A print makes no book: it keeps the context a later quote
    /// fill's impact charge reads, and a book whose book options are on judges its orders on it, so it goes through
    /// `with_book` (its fills are listed for `poll_events`).
    fn on_tick_trade_key(&mut self, symbol: Symbol, price: f64, size: f64, timestamp: i64) {
        if let Some(at) = self.books.get_index_of(&symbol) {
            self.with_book(at, |book| book.on_tick_trade_key(symbol, price, size, timestamp));
        }
    }

    /// Whether some book's book options are on, asked once by the core. shortcut: a book the maker opens later
    /// (`with_book_maker`) is not asked until the core's engine set next changes; ask again there if an account-wide
    /// paper account ever takes the book options.
    fn takes_l2_books(&self) -> bool {
        self.books.values().any(ExecutionClient::takes_l2_books)
    }

    /// Routed to its symbol's book, found by the handle; a book makes no book, and judges no order.
    fn on_l2_book(&mut self, symbol: Symbol, book: &Arc<vike_marketdata::L2Book>) {
        if let Some(at) = self.books.get_index_of(&symbol) {
            self.books[at].on_l2_book(symbol, book);
        }
    }

    /// Whether some book wants the in-bar facts, asked once by the core (the shortcut of
    /// [`ExecutionClient::takes_l2_books`] holds here too).
    fn wants_in_bar_facts(&self) -> bool {
        self.books.values().any(ExecutionClient::wants_in_bar_facts)
    }

    /// Routed to the book the order's submit lands in next, the maker's included (`book_for`); a symbol with
    /// no book hears nothing, its submit is refused right after.
    fn in_bar_facts(
        &mut self,
        symbol: Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        if let Some(at) = self.book_for(symbol) {
            self.books[at].in_bar_facts(symbol, order, facts);
        }
    }

    /// Fanned out: each book judges the keys it holds and ignores the rest.
    fn fill_at_close(&mut self, keys: &[OrderIdKey], bar_width_ms: i64) {
        for at in 0..self.books.len() {
            self.with_book(at, |book| book.fill_at_close(keys, bar_width_ms));
        }
    }

    /// Fanned out, as [`ExecutionClient::fill_at_close`]: each book judges the numbers it holds and ignores the rest.
    fn fill_at_close_numbered(
        &mut self,
        orders: &[vike_execution::OrderCoreId],
        bar_width_ms: i64,
    ) {
        for at in 0..self.books.len() {
            self.with_book(at, |book| book.fill_at_close_numbered(orders, bar_width_ms));
        }
    }

    /// Fanned out, as [`ExecutionClient::fill_at_close`]: each book judges the keys it holds and ignores the rest.
    fn fill_at_open(&mut self, keys: &[OrderIdKey]) {
        for at in 0..self.books.len() {
            self.with_book(at, |book| book.fill_at_open(keys));
        }
    }

    /// Fanned out: whichever book an order of the held drain lands in holds it.
    fn hold_for_close(&mut self, hold: bool) {
        for at in 0..self.books.len() {
            self.with_book(at, |book| book.hold_for_close(hold));
        }
    }

    /// Fanned out, and kept for a book the maker opens later: an order lands in its symbol's book.
    fn bars_closed(&mut self, close_ms: i64) {
        self.closed_through = Some(self.closed_through.map_or(close_ms, |c| c.max(close_ms)));
        for book in self.books.values_mut() {
            book.bars_closed(close_ms);
        }
    }

    fn share_order_sessions(&mut self, sessions: &Arc<OrderSessions>) {
        for book in self.books.values_mut() {
            book.share_order_sessions(sessions);
        }
        self.sessions = Some(Arc::clone(sessions));
    }

    /// Phase-one teardown seam, fanned out to every book — the same shape `detach` below already
    /// has. Spelled out for the reason `modify_semantics` above gives: this wrapper delegates every
    /// other method, and a wrapper that delegates `detach` but inherits the trait's `begin_detach`
    /// no-op is exactly the shape `crates/vike-execution/src/execution_engine/client.rs`'s
    /// `ExecutionClient::begin_detach` warns about. Today every book is a `ExecutionClientPaper`,
    /// whose own `begin_detach` is the default no-op (an in-process book owns no thread and has no
    /// flag to raise), so this buys nothing yet — it costs nothing either, and the delegation is
    /// what keeps the trap closed the day a book grows a thread.
    fn begin_detach(&mut self) {
        for at in 0..self.books.len() {
            self.with_book(at, ExecutionClientPaper::begin_detach);
        }
    }

    fn detach(&mut self) {
        for at in 0..self.books.len() {
            self.with_book(at, ExecutionClientPaper::detach);
        }
    }
}
