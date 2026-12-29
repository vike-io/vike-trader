//! ONE record per fact: the first-wins memory in front of an account's event ring.
//!
//! Every venue reports the same order fact through up to three producers that cannot see each other: the
//! command loop (`vike_bridge_core::exec_actor::run_loop` answers a submit with `OrderAccepted` and a cancel
//! with an `Acked` `OrderCanceled` (ts 0, no reason) the moment the venue's REST call returns), the venue's private
//! stream (its own row), and the history replay (the gap-sentinel re-lists a window of venue history five
//! seconds after a command, at most once per five seconds while commands come, and at every reconnect). Measured on the v0.1.88 node (DEMO, 2026-10-25): one
//! far order, placed and cancelled, left `OrderAccepted` x2 and `OrderCanceled` x3 in the journal on Binance,
//! OKX and Hyperliquid. The engine folded each copy as a no-op, but the journal, the ring and `recent` kept all
//! of them. Every producer's events pass `AccountSession::emit_event` and nothing else, so the repeat is
//! stopped here, once, for every venue, outside the core fold. The same holds for an EXECUTION: the stream and
//! the replay report one fill twice (`FillEvent 25115f7a14 0.001@80512` twice in a row in a node's `recent`
//! ring, v0.1.88); the engine drops the second by its exec id, so the books were right, and the journal and the
//! ring carried both.
//!
//! # The rules
//!
//! * **Keyed by an order's KEY inside ONE account** (its order client id in the daemon's session table,
//!   `AccountSessions::order_sessions`, decision 0317's N5″ amendment: equal keys are equal texts; the session is one
//!   `(venue, account)`, so two accounts never share a memory), **first report wins, per class.** The order classes are `OrderAccepted` and the
//!   terminal words `OrderCanceled` / `OrderExpired`. Rejects, modifies and every non-order event are never
//!   looked at; the fill classes are the next bullet.
//! * **Only an order this session saw ACCEPTED can repeat.** A terminal or a fill for an order client id the memory never
//!   saw accepted (a restart, a rebuilt adapter, an order placed before this ring existed) passes untouched, and
//!   so does a lone event of any class.
//! * **A fill is MONEY, so it is dropped only when it is CERTAINLY the same execution** that already passed in
//!   the same lane (`Fill`, `OrderPartiallyFilled` or `OrderFilled`) for an order the memory holds accepted: the
//!   same venue exec id AND the same order AND the same instrument and side AND the same quantity AND the same
//!   price (compared bit for bit; the first four are the engine's own fill print and its order, the commission and the
//!   time a replay restates are not part of the identity). Anything else passes untouched, because a wrongly
//!   kept duplicate is only noise (the engine drops it by exec id) where a wrongly dropped fill is a wrong
//!   order or position: the same exec id with other numbers, another order, instrument or side (it does not
//!   take the first one's place); every other execution of the same order (partial fills have different exec
//!   ids, and so do two fills of the same size and price); a number that is not finite, the commission
//!   included (the engine refuses it BEFORE it burns the exec id, so a corrected retransmission must reach
//!   it); a fill that names no order of ours (a foreign execution is the reconcile's business). An EMPTY exec id
//!   cannot be told apart from anything and cannot exist (`TradeId` refuses it at every door). The ACCEPTED
//!   condition is load-bearing for the wraps: a wrap that finds its order still Submitted (the venue's fill
//!   overtook its accept) is refused by the engine without burning the exec id, and only a redelivery after
//!   the accept completes the order (`known_gap_a_fill_that_finds_the_order_submitted_is_refused_and_not_kept`);
//!   a wrap first told before the accept is therefore never remembered, and its redelivery passes. The three
//!   lanes are told apart: the bare report and each wrap of one execution are three facts, each told once.
//!   The final `OrderFilled` is judged by its own execution like the others, never by `(order, class)`: venues
//!   that wrap EVERY fill in an `OrderFilled` (fxcm) would lose their second one. The window is the
//!   memory's `cap` in executions; a fill older than that, or told after [`OnceMemory::clear`], passes again.
//!   A new life of an order client id forgets its executions too (below).
//! * **`OrderAccepted`**: the first one that NAMES the venue's order passes and is remembered; a later one is
//!   dropped. An accept that names none (the resolver's optimistic answer to an UNKNOWN submit, which the client
//!   does not take for the venue's word on the order) always passes and is NOT remembered: remembering it would
//!   make the venue's own stamped terminal, which is what resolves that order, read as a repeat of the loop's
//!   synthetic one.
//! * **Terminal**: the first passes. Once the VENUE has spoken (a terminal stamped with its time) every later
//!   terminal of the order is dropped, whatever its word. While the only one so far is the LOOP's synthetic
//!   cancel (cause `Acked`: the answer to OUR cancel, not the venue's word on the order; "too late" and
//!   "not found" are swallowed into it), a venue-stamped terminal of the SAME word is its repeat and is
//!   dropped, but one of ANOTHER word (an `OrderExpired` after our `OrderCanceled`) is a disagreement about the
//!   order's final state and passes once.
//! * **Bounded**: a FIFO ring of order client ids, `cap` of them (and, apart, one of executions). An order older than that
//!   is forgotten and its replay would pass again, which is what it did before this module.
//! * **A Submit the dispatch thread admits starts a NEW LIFE of its order client id** ([`OnceMemory::forget`]). The Submit
//!   dedup set (`crate::trade::dedup`) is per ADAPTER, so a changed start or a panic rebuild empties it and the
//!   same order client id is admitted again while this memory still holds the first life as ended; its accept and
//!   terminal would be dropped as repeats and the order would stick at Initialized. The executions told under
//!   the order client id are forgotten with it (a marker fill a venue mints from the order client id alone, ctrader's and ig's, would
//!   otherwise read as the first life's).
//! * **Counted**: every dropped repeat is counted per class ([`OnceMemoryRepeats`]: accepts, terminals, fills) and the
//!   session reports the totals when it is retired.
//! * **The memory spans one unbroken client view of the ring.** It is cleared with the ring on a rebuild, when a
//!   client opens WITHOUT a replayable cursor and the moment the ring evicts events an attached client has not read (`clear`):
//!   that client reconciles and may leave an order UNKNOWN, and the venue's own row is what resolves it (the
//!   client treats the synthetic cancel as an advisory, `vike-gatewayhub-client`'s `synthetic_cancel_order_client_id`); a
//!   fill that fell out of the ring unread is recovered by the venue's redelivery, which only a cleared memory
//!   lets through. The shared exec loop's history replay sends each fill once, so the session tells the adapter's
//!   event lane what fell out (`crates/vike-gatewayhub/src/trade/session.rs`'s `forget_unread`) and the replay sends
//!   them again.
//!
//! The loop's synthetic cancel is told by its typed cause, [`vike_model::events::CancelCause::Acked`]
//! (`OrderCanceled::is_acked`, as the client does), never by its time or its words: a venue whose OWN cancel row
//! carries neither (polymarket, ibkr) states `Venue` and is the venue's word on the order.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};

use vike_execution::OrderKeyIndex;
use vike_model::FiniteNumbers;
use vike_model::events::{Event, FillEvent, TradeId};
use vike_model::orders::client_id::OrderIdKey;

/// Which event carried a fill. A bit each, in [`Execution::lanes`].
#[derive(Debug, Clone, Copy)]
enum Lane {
    /// `Event::Fill`, the bare execution report.
    Bare,
    /// `Event::OrderPartiallyFilled`.
    Partial,
    /// `Event::OrderFilled`.
    Filled,
}

impl Lane {
    fn bit(self) -> u8 {
        match self {
            Lane::Bare => 1,
            Lane::Partial => 2,
            Lane::Filled => 4,
        }
    }
}

/// What the memory holds of one execution (the first report of its exec id).
#[derive(Debug)]
struct Execution {
    /// The order the report named: the fill's own for a bare report, the wrap's for a wrap.
    order: OrderIdKey,
    /// The instrument and the side the fill states (the engine's own fill print holds both, so a re-stamped
    /// symbol or a flipped side is not certainly the same execution).
    symbol: String,
    side: i32,
    /// The reported quantity and price as bits: an identity test, never arithmetic.
    qty: u64,
    price: u64,
    /// The lanes it already passed in, as [`Lane::bit`]s.
    lanes: u8,
}

/// Which terminal word a report carries. A bit each, in [`Seen::words`].
#[derive(Debug, Clone, Copy)]
enum Word {
    Canceled,
    Expired,
}

impl Word {
    fn bit(self) -> u8 {
        match self {
            Word::Canceled => 1,
            Word::Expired => 2,
        }
    }
}

/// Who has ended the order so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// No terminal has passed.
    No,
    /// Only the loop's synthetic cancel has: the venue has not spoken.
    Synthetic,
    /// A terminal stamped by the venue has: the venue has spoken.
    Venue,
}

/// What the memory holds of one order (it exists only once an accept NAMING the venue's order passed).
#[derive(Debug)]
struct Seen {
    ended: Ended,
    /// The terminal words that passed, as [`Word::bit`]s.
    words: u8,
    /// The exec ids remembered under this order, oldest first: exactly the entries of [`OnceMemory::execs`] that name
    /// it (one the execution ring ages out leaves this list with it), so the order takes them away by id, never by
    /// a scan of the whole memory.
    trades: VecDeque<TradeId>,
}

/// How many repeats a memory has dropped, per class, since it was built (a counter, not a bound: `u64`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OnceMemoryRepeats {
    /// Dropped `OrderAccepted`s.
    pub accepted: u64,
    /// Dropped `OrderCanceled` / `OrderExpired`s.
    pub terminal: u64,
    /// Dropped `Fill` / `OrderPartiallyFilled` / `OrderFilled`s.
    pub fill: u64,
}

/// The first-wins memory. See the module doc.
#[derive(Debug)]
pub struct OnceMemory {
    cap: usize,
    order: VecDeque<OrderIdKey>,
    seen: OrderKeyIndex<Seen>,
    /// The executions that passed, by exec id (`order`'s twin for fills; `execution_order` is its FIFO, with stale slots
    /// after a [`OnceMemory::forget`]), each listed in its order's [`Seen::trades`].
    execs: HashMap<TradeId, Execution>,
    execution_order: VecDeque<TradeId>,
    repeats: OnceMemoryRepeats,
}

impl OnceMemory {
    /// An empty memory of at most `cap` orders and `cap` executions (at least one each).
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            order: VecDeque::new(),
            seen: OrderKeyIndex::default(),
            execs: HashMap::new(),
            execution_order: VecDeque::new(),
            repeats: OnceMemoryRepeats::default(),
        }
    }

    /// Whether `event` is a first report (`true`: let it through, it is remembered) or a repeat of a fact the
    /// ring already carries (`false`: drop it, and count it). `key`: the key of the order the event names
    /// (`Event::order_client_id`), `None` when it names none or an empty id, which is never judged.
    pub fn admit(&mut self, event: &Event, key: Option<OrderIdKey>) -> bool {
        let Some(key) = key else { return true };
        let (admitted, count) = match event {
            Event::OrderAccepted(a) => {
                let named = a.venue_order_id.as_ref().is_some_and(|v| !v.is_empty());
                (self.accepted(key, named), &mut self.repeats.accepted)
            }
            Event::OrderCanceled(c) => {
                let synthetic = c.is_acked();
                (self.ended(key, Word::Canceled, synthetic), &mut self.repeats.terminal)
            }
            Event::OrderExpired(_) => {
                (self.ended(key, Word::Expired, false), &mut self.repeats.terminal)
            }
            Event::Fill(f) => (self.execution(Lane::Bare, key, f), &mut self.repeats.fill),
            Event::OrderPartiallyFilled(w) => {
                (self.execution(Lane::Partial, key, &w.fill), &mut self.repeats.fill)
            }
            Event::OrderFilled(w) => {
                (self.execution(Lane::Filled, key, &w.fill), &mut self.repeats.fill)
            }
            _ => return true,
        };
        if !admitted {
            *count = count.saturating_add(1);
        }
        admitted
    }

    /// The repeats dropped so far.
    pub fn repeats(&self) -> OnceMemoryRepeats {
        self.repeats
    }

    /// A new life of order `key` begins (the dispatch thread admitted a Submit for it): what was remembered of an earlier
    /// one, its executions included, is forgotten, so the new order's accept, terminal and fills are first reports.
    pub fn forget(&mut self, key: OrderIdKey) {
        // The key stays in `order` (and its executions in `execution_order`) until it ages out; a slot there only
        // evicts a newer entry of the same key early, which forgets more, never less.
        if let Some(gone) = self.seen.remove(key) {
            self.forget_executions(key, gone);
        }
    }

    /// The executions told under order `key` leave with the order that held them: the ones its [`Seen::trades`] lists,
    /// which are all of them, since every execution is remembered under an order the memory holds accepted, and an
    /// order leaves `seen` only through here, [`Self::accepted`]'s ageing or [`Self::clear`]. The cost is the order's
    /// own executions, never the memory's `cap`.
    fn forget_executions(&mut self, key: OrderIdKey, gone: Seen) {
        for trade in gone.trades {
            // Always this order's (the list is the map's twin): the test is the scan's own, kept so a slip in the
            // twin could never take another order's execution away.
            if let Entry::Occupied(entry) = self.execs.entry(trade)
                && entry.get().order == key
            {
                entry.remove();
            }
        }
    }

    /// Forget everything: the next report of every order and every execution is a first one. The counts are kept.
    pub fn clear(&mut self) {
        self.order.clear();
        self.seen.clear();
        self.execution_order.clear();
        self.execs.clear();
    }

    /// How many executions are remembered.
    pub fn executions(&self) -> usize {
        self.execs.len()
    }

    /// How many orders are remembered.
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Whether nothing is remembered.
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    fn accepted(&mut self, key: OrderIdKey, named: bool) -> bool {
        if self.seen.contains_key(key) {
            return false;
        }
        // An accept that names no venue order passes and is not remembered (module doc).
        if named {
            self.order.push_back(key);
            while self.order.len() > self.cap {
                if let Some(old) = self.order.pop_front()
                    && let Some(gone) = self.seen.remove(old)
                {
                    self.forget_executions(old, gone);
                }
            }
            self.seen.insert(key, Seen { ended: Ended::No, words: 0, trades: VecDeque::new() });
        }
        true
    }

    /// Whether a fill reported in `lane` for order `key` is a first report (`true`) or CERTAINLY the same execution
    /// that already passed in that lane (`false`). See the module doc: everything else passes.
    fn execution(&mut self, lane: Lane, key: OrderIdKey, fill: &FillEvent) -> bool {
        // Judged only for an order this ring saw ACCEPTED (an empty order client id has no key) and only for a fill the
        // engine would take: it refuses a number that is not finite BEFORE it burns the exec id, so a corrected
        // retransmission must still reach it.
        if !self.seen.contains_key(key) || !fill.numbers_finite() {
            return true;
        }
        let (qty, px) = (fill.last_qty.to_bits(), fill.last_price.to_bits());
        // `get_mut(&TradeId)`: a repeat (the hot case) allocates nothing.
        if let Some(seen) = self.execs.get_mut(&fill.trade_id) {
            if seen.order != key
                || seen.symbol != fill.symbol.as_str()
                || seen.side != fill.side
                || seen.qty != qty
                || seen.price != px
            {
                // Not certainly the same execution: it passes, and the first report keeps its place.
                return true;
            }
            if seen.lanes & lane.bit() != 0 {
                return false;
            }
            seen.lanes |= lane.bit();
            return true;
        }
        self.execution_order.push_back(fill.trade_id.clone());
        while self.execution_order.len() > self.cap {
            if let Some(old) = self.execution_order.pop_front()
                && let Some(aged) = self.execs.remove(&old)
                && let Some(order) = self.seen.get_mut(aged.order)
                && let Some(at) = order.trades.iter().position(|trade| *trade == old)
            {
                // It leaves its order's list with the map; the ring ages oldest first, so it is all but always the front.
                order.trades.remove(at);
            }
        }
        if let Some(order) = self.seen.get_mut(key) {
            order.trades.push_back(fill.trade_id.clone());
        }
        self.execs.insert(
            fill.trade_id.clone(),
            Execution {
                order: key,
                symbol: fill.symbol.as_str().to_string(),
                side: fill.side,
                qty,
                price: px,
                lanes: lane.bit(),
            },
        );
        true
    }

    fn ended(&mut self, key: OrderIdKey, word: Word, synthetic: bool) -> bool {
        let Some(seen) = self.seen.get_mut(key) else { return true };
        let first = match seen.ended {
            Ended::No => true,
            Ended::Synthetic => !synthetic && seen.words & word.bit() == 0,
            Ended::Venue => false,
        };
        if first {
            seen.ended = if synthetic { Ended::Synthetic } else { Ended::Venue };
            seen.words |= word.bit();
        }
        first
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use vike_model::events::{
        CancelCause, FillEvent, OrderAccepted, OrderCancelRejected, OrderCanceled, OrderExpired,
        OrderFilled, OrderPartiallyFilled, OrderRejected,
    };
    use vike_order_sessions::test_support::key;

    /// The forwarder's door: the event's key (none for an empty one), then judged.
    fn admit(memory: &mut OnceMemory, event: &Event) -> bool {
        memory.admit(event, crate::trade::session::event_key(event))
    }

    fn accepted(order_client_id: &str) -> Event {
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key(order_client_id),
            venue_order_id: Some("v1".into()),
            timestamp: 5,
        })
    }

    fn bare_accepted(order_client_id: &str) -> Event {
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key(order_client_id),
            venue_order_id: None,
            timestamp: 5,
        })
    }

    /// The loop's answer to our cancel: `cancel_event`'s shape.
    fn loop_canceled(order_client_id: &str) -> Event {
        Event::OrderCanceled(OrderCanceled {
            order_client_id: key(order_client_id),
            timestamp: 0,
            error: None,
            cause: CancelCause::Acked,
            filled_qty: None,
        })
    }

    /// A venue row (the stream's or the replay's): stamped with the venue's time.
    fn venue_canceled(order_client_id: &str) -> Event {
        Event::OrderCanceled(OrderCanceled {
            order_client_id: key(order_client_id),
            timestamp: 9,
            error: None,
            cause: CancelCause::User,
            filled_qty: None,
        })
    }

    /// The venue's OWN cancel that states no time (polymarket's, ibkr's): the venue's word on the order, never the
    /// loop's answer, so a stamped repeat of it is dropped.
    #[test]
    fn a_venue_cancel_with_no_time_and_no_words_is_the_venues_word() {
        let mut memory = OnceMemory::new(8);
        let own = Event::OrderCanceled(OrderCanceled {
            order_client_id: key("a"),
            timestamp: 0,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        });
        assert_eq!(
            passes(&mut memory, &[accepted("a"), own, venue_expired("a")]),
            [true, true, false],
            "the venue has spoken: a later terminal of any word is dropped"
        );
    }

    fn venue_expired(order_client_id: &str) -> Event {
        Event::OrderExpired(OrderExpired { order_client_id: key(order_client_id), timestamp: 9 })
    }

    fn passes(memory: &mut OnceMemory, events: &[Event]) -> Vec<bool> {
        events.iter().map(|e| admit(memory, e)).collect()
    }

    #[test]
    fn the_accept_the_loop_states_and_the_stream_states_again_is_one_record() {
        let mut memory = OnceMemory::new(8);
        // The loop, the venue's NEW row, and a later replay of the open order.
        assert_eq!(
            passes(&mut memory, &[accepted("a"), accepted("a"), accepted("a")]),
            [true, false, false]
        );
    }

    #[test]
    fn a_cancel_the_loop_the_stream_and_every_replay_state_is_one_record() {
        let mut memory = OnceMemory::new(8);
        let got = passes(
            &mut memory,
            &[
                accepted("a"),
                loop_canceled("a"),
                venue_canceled("a"),
                // The gap-sentinel, once after this command and again after the next.
                venue_canceled("a"),
                venue_canceled("a"),
            ],
        );
        assert_eq!(got, [true, true, false, false, false]);
    }

    #[test]
    fn the_stream_row_that_beats_the_rest_answer_wins_and_the_loop_answer_is_the_repeat() {
        let mut memory = OnceMemory::new(8);
        assert_eq!(
            passes(&mut memory, &[accepted("a"), venue_canceled("a"), loop_canceled("a")]),
            [true, true, false]
        );
    }

    #[test]
    fn a_venue_row_of_another_word_after_the_loops_cancel_is_a_disagreement_and_passes_once() {
        let mut memory = OnceMemory::new(8);
        assert_eq!(
            passes(
                &mut memory,
                &[
                    accepted("a"),
                    loop_canceled("a"),
                    venue_expired("a"),
                    // Now the venue has spoken: neither word, from anyone, passes again.
                    venue_expired("a"),
                    venue_canceled("a"),
                    loop_canceled("a"),
                ]
            ),
            [true, true, true, false, false, false]
        );
    }

    #[test]
    fn once_the_venue_has_spoken_a_later_terminal_of_any_word_is_dropped() {
        let mut memory = OnceMemory::new(8);
        assert_eq!(
            passes(&mut memory, &[accepted("a"), venue_expired("a"), venue_canceled("a")]),
            [true, true, false]
        );
    }

    #[test]
    fn a_lone_event_of_every_class_passes_untouched() {
        let mut memory = OnceMemory::new(8);
        assert!(admit(&mut memory, &accepted("lone-accept")));
        // A terminal for an order this memory never saw accepted (a restart, a rebuilt adapter): not a repeat,
        // however often the venue says it.
        for _ in 0..3 {
            assert!(admit(&mut memory, &venue_canceled("never-accepted")));
            assert!(admit(&mut memory, &venue_expired("never-accepted")));
            assert!(admit(&mut memory, &loop_canceled("never-accepted")));
        }
        assert_eq!(memory.len(), 1, "a terminal without an accept remembers nothing");
    }

    #[test]
    fn an_accept_that_names_no_venue_order_passes_and_is_never_remembered() {
        let mut memory = OnceMemory::new(8);
        // Bare accepts pass however often they come and leave nothing behind, so the venue's stamped terminal that
        // resolves an UNKNOWN order is never a repeat of the loop's synthetic one.
        assert_eq!(
            passes(
                &mut memory,
                &[
                    bare_accepted("a"),
                    bare_accepted("a"),
                    loop_canceled("a"),
                    venue_canceled("a"),
                    venue_canceled("a"),
                ]
            ),
            [true, true, true, true, true]
        );
        assert!(memory.is_empty());
        // The first accept that names the venue's order is remembered; a bare one after it is its repeat.
        assert_eq!(
            passes(&mut memory, &[accepted("b"), bare_accepted("b"), accepted("b")]),
            [true, false, false]
        );
    }

    #[test]
    fn forget_makes_the_next_life_of_an_order_client_id_a_first_report_and_leaves_the_others() {
        let mut memory = OnceMemory::new(8);
        assert!(admit(&mut memory, &accepted("a")) && admit(&mut memory, &accepted("b")));
        assert!(
            admit(&mut memory, &loop_canceled("a")) && !admit(&mut memory, &venue_canceled("a"))
        );
        memory.forget(key("a"));
        // a's second life: its accept and its terminal are first reports; b is untouched.
        assert_eq!(
            passes(
                &mut memory,
                &[accepted("a"), loop_canceled("a"), venue_canceled("a"), accepted("b")]
            ),
            [true, true, false, false]
        );
        memory.forget(key("never-seen"));
    }

    #[test]
    fn every_dropped_repeat_is_counted_by_class_and_clear_keeps_the_counts() {
        let mut memory = OnceMemory::new(8);
        assert_eq!(memory.repeats(), OnceMemoryRepeats::default());
        let _ = passes(
            &mut memory,
            &[
                accepted("a"),
                accepted("a"),
                accepted("a"),
                loop_canceled("a"),
                venue_canceled("a"),
                venue_expired("a"),
                venue_expired("a"),
                bare_accepted("c"),
            ],
        );
        // Two accepts dropped; the venue's cancel (same word as the loop's) and the second expiry dropped.
        assert_eq!(memory.repeats(), OnceMemoryRepeats { accepted: 2, terminal: 2, fill: 0 });
        memory.clear();
        assert_eq!(memory.repeats(), OnceMemoryRepeats { accepted: 2, terminal: 2, fill: 0 });
    }

    fn exec(order_client_id: &str, id: &'static str, qty: f64, px: f64) -> FillEvent {
        FillEvent {
            trade_id: id.into(),
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: 1,
            last_qty: qty,
            last_price: px,
            commission: 0.0,
            commission_asset: vike_model::Asset::from_word("USDT"),
            liquidity_side: Default::default(),
            timestamp: 1,
            mark_price: None,
            position_side: Default::default(),
        }
    }

    fn fill(order_client_id: &str, id: &'static str) -> Event {
        Event::Fill(exec(order_client_id, id, 0.001, 80_512.0))
    }

    fn partial(order_client_id: &str, id: &'static str) -> Event {
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: key(order_client_id),
            fill: exec(order_client_id, id, 0.001, 80_512.0),
            timestamp: 1,
        })
    }

    fn filled(order_client_id: &str, id: &'static str) -> Event {
        Event::OrderFilled(OrderFilled {
            order_client_id: key(order_client_id),
            fill: exec(order_client_id, id, 0.001, 80_512.0),
            timestamp: 1,
        })
    }

    /// A memory that has seen each of `order_client_ids` accepted (fills are judged only for such orders).
    fn with_orders(cap: usize, order_client_ids: &[&str]) -> OnceMemory {
        let mut memory = OnceMemory::new(cap);
        for order_client_id in order_client_ids {
            assert!(admit(&mut memory, &accepted(order_client_id)));
        }
        memory
    }

    #[test]
    fn the_execution_the_stream_states_and_every_replay_states_again_is_one_record() {
        let mut memory = with_orders(8, &["a"]);
        assert_eq!(
            passes(&mut memory, &[fill("a", "t1"), fill("a", "t1"), fill("a", "t1")]),
            [true, false, false]
        );
        // A commission and a time restated by the replay are not part of the identity.
        let mut restated = exec("a", "t1", 0.001, 80_512.0);
        restated.commission = 0.5;
        restated.timestamp = 99;
        assert!(!admit(&mut memory, &Event::Fill(restated)));
        // Counted apart from the accepts and the terminals.
        assert_eq!(memory.repeats(), OnceMemoryRepeats { accepted: 0, terminal: 0, fill: 3 });
    }

    #[test]
    fn a_fill_and_its_two_wraps_are_each_stated_once() {
        let mut memory = with_orders(8, &["a"]);
        // The bare report and the two wraps of ONE execution are three different facts, each told once.
        let one = [fill("a", "t1"), partial("a", "t1"), filled("a", "t1")];
        assert_eq!(passes(&mut memory, &one), [true, true, true]);
        assert_eq!(passes(&mut memory, &one), [false, false, false]);
        assert_eq!(memory.repeats().fill, 3);
        assert_eq!(
            memory.executions(),
            1,
            "one execution is remembered once, whatever lanes carried it"
        );
    }

    #[test]
    fn only_the_same_execution_id_order_and_numbers_are_a_repeat() {
        let mut memory = with_orders(8, &["a", "b"]);
        assert!(admit(&mut memory, &fill("a", "t1")));
        // Another execution of the same order and the same numbers.
        assert!(admit(&mut memory, &fill("a", "t2")));
        // The same exec id with another quantity, price, order, instrument or side is not certainly the same
        // execution ...
        assert!(admit(&mut memory, &Event::Fill(exec("a", "t1", 0.002, 80_512.0))));
        assert!(admit(&mut memory, &Event::Fill(exec("a", "t1", 0.001, 80_513.0))));
        assert!(admit(&mut memory, &fill("b", "t1")));
        assert!(admit(
            &mut memory,
            &Event::Fill(FillEvent {
                symbol: "ETHUSDT".into(),
                ..exec("a", "t1", 0.001, 80_512.0)
            })
        ));
        assert!(admit(
            &mut memory,
            &Event::Fill(FillEvent { side: -1, ..exec("a", "t1", 0.001, 80_512.0) })
        ));
        // ... and none of those took the first report's place.
        assert!(!admit(&mut memory, &fill("a", "t1")));
        assert!(!admit(&mut memory, &fill("a", "t2")));
        assert_eq!(memory.repeats().fill, 2);
    }

    #[test]
    fn a_fill_with_no_order_or_a_number_that_is_not_finite_is_never_judged() {
        let mut memory = with_orders(8, &["a"]);
        for _ in 0..3 {
            assert!(
                admit(&mut memory, &fill("", "t1")),
                "a foreign execution is not this door's to judge"
            );
            assert!(admit(&mut memory, &filled("", "t1")));
            assert!(admit(&mut memory, &Event::Fill(exec("a", "t9", f64::NAN, 80_512.0))));
            assert!(admit(&mut memory, &Event::Fill(exec("a", "t9", 0.001, f64::INFINITY))));
            // The engine refuses a non-finite commission BEFORE it burns the exec id: the corrected
            // retransmission must still reach it, so the first copy is not remembered.
            assert!(admit(
                &mut memory,
                &Event::Fill(FillEvent {
                    commission: f64::NAN,
                    ..exec("a", "t8", 0.001, 80_512.0)
                })
            ));
        }
        assert_eq!(memory.executions(), 0, "and nothing of them is remembered");
        assert_eq!(memory.repeats(), OnceMemoryRepeats::default());
    }

    #[test]
    fn a_fill_of_an_order_the_ring_never_saw_accepted_is_never_judged() {
        // A restart, a rebuilt adapter, a venue that fills with no accept, an accept that names no venue order.
        let mut memory = OnceMemory::new(8);
        assert!(admit(&mut memory, &bare_accepted("u")));
        for order_client_id in ["ghost", "u"] {
            assert_eq!(
                passes(
                    &mut memory,
                    &[
                        fill(order_client_id, "t1"),
                        fill(order_client_id, "t1"),
                        filled(order_client_id, "t1"),
                        filled(order_client_id, "t1")
                    ]
                ),
                [true, true, true, true]
            );
        }
        assert_eq!(memory.executions(), 0);
        assert_eq!(memory.repeats(), OnceMemoryRepeats::default());
    }

    #[test]
    fn a_wrap_that_comes_before_the_accept_is_not_remembered_so_the_redelivery_after_it_passes() {
        // The engine refuses a wrap that finds its order still Submitted WITHOUT burning the exec id; only a
        // redelivery after the accept completes the order. That redelivery must reach it.
        let mut memory = OnceMemory::new(8);
        assert!(admit(&mut memory, &filled("a", "t1")), "the fill overtook its accept");
        assert!(admit(&mut memory, &accepted("a")));
        assert!(
            admit(&mut memory, &filled("a", "t1")),
            "the sentinel's redelivery: the engine takes it now"
        );
        assert!(!admit(&mut memory, &filled("a", "t1")), "and the next one is a repeat");
    }

    #[test]
    fn executions_are_a_bounded_ring_and_clear_forgets_them() {
        let mut memory = with_orders(2, &["a"]);
        assert!(
            admit(&mut memory, &fill("a", "t1"))
                && admit(&mut memory, &fill("a", "t2"))
                && admit(&mut memory, &fill("a", "t3"))
        );
        assert_eq!(memory.executions(), 2, "bounded");
        assert!(
            !admit(&mut memory, &fill("a", "t2")) && !admit(&mut memory, &fill("a", "t3")),
            "still remembered"
        );
        assert!(admit(&mut memory, &fill("a", "t1")), "forgotten: a first report again");
        memory.clear();
        assert_eq!(memory.executions(), 0);
        assert!(admit(&mut memory, &fill("a", "t3")), "cleared: a first report again");
        assert_eq!(memory.repeats().fill, 2, "the counts are kept");
    }

    #[test]
    fn an_order_that_ages_out_takes_its_executions_with_it() {
        let mut memory = with_orders(2, &["a", "b"]);
        assert!(admit(&mut memory, &fill("a", "t1")) && admit(&mut memory, &fill("b", "t2")));
        assert_eq!(memory.executions(), 2);
        // `c` pushes `a` out of the two-order ring; `a`'s execution leaves with it, `b`'s stays.
        assert!(admit(&mut memory, &accepted("c")));
        assert_eq!(memory.executions(), 1);
        assert!(!admit(&mut memory, &fill("b", "t2")));
    }

    #[test]
    fn a_new_life_of_an_order_client_id_forgets_its_executions_and_leaves_the_others() {
        let mut memory = with_orders(8, &["a", "b"]);
        assert!(admit(&mut memory, &fill("a", "t1")) && admit(&mut memory, &fill("b", "t2")));
        assert!(!admit(&mut memory, &fill("a", "t1")));
        memory.forget(key("a"));
        // The new life's marker fill (a venue that mints the exec id from the order client id alone) is a first report
        // once its accept has passed ...
        assert!(admit(&mut memory, &accepted("a")));
        assert_eq!(passes(&mut memory, &[fill("a", "t1"), fill("a", "t1")]), [true, false]);
        // ... and the other order's execution is untouched.
        assert!(!admit(&mut memory, &fill("b", "t2")));
        memory.forget(key("never-seen"));
    }

    #[test]
    fn rejects_modifies_and_advisories_are_never_judged() {
        let mut memory = OnceMemory::new(8);
        assert!(admit(&mut memory, &accepted("a")));
        let reject = Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key("a"),
            timestamp: 1,
            error: None,
        });
        let advisory = Event::OrderCancelRejected(OrderCancelRejected {
            order_client_id: key("a"),
            timestamp: 0,
            error: None,
        });
        for _ in 0..3 {
            assert!(admit(&mut memory, &reject) && admit(&mut memory, &advisory));
        }
    }

    #[test]
    fn an_event_without_an_order_client_id_is_never_judged() {
        let mut memory = OnceMemory::new(8);
        assert!(admit(&mut memory, &accepted("")) && admit(&mut memory, &accepted("")));
        assert!(memory.is_empty());
    }

    #[test]
    fn the_memory_is_a_ring_the_oldest_order_is_forgotten_and_its_repeat_passes_again() {
        let mut memory = OnceMemory::new(2);
        assert!(
            admit(&mut memory, &accepted("a"))
                && admit(&mut memory, &accepted("b"))
                && admit(&mut memory, &accepted("c"))
        );
        assert_eq!(memory.len(), 2, "bounded");
        assert!(
            !admit(&mut memory, &accepted("b")) && !admit(&mut memory, &accepted("c")),
            "still remembered"
        );
        assert!(admit(&mut memory, &accepted("a")), "forgotten: a first report again");
        assert_eq!(memory.len(), 2);
    }

    #[test]
    fn clear_makes_every_next_report_a_first_one() {
        let mut memory = OnceMemory::new(8);
        assert!(admit(&mut memory, &accepted("a")) && admit(&mut memory, &venue_canceled("a")));
        assert!(!admit(&mut memory, &venue_canceled("a")));
        memory.clear();
        assert!(memory.is_empty());
        assert!(admit(&mut memory, &venue_canceled("a")), "unwitnessed again: passes untouched");
        assert!(admit(&mut memory, &accepted("a")));
    }

    /// **The per-order lists forget exactly what the scan they replaced forgot** (`forget_executions` was
    /// `execs.retain(|_, e| e.order != key)`): a long seeded run of accepts (named and bare), fills (repeats, another
    /// order's exec id, other numbers, every lane), terminals, new lives and clears over a small memory. Before every
    /// step that can forget an order the scan's set is read off the memory as it stands, and after it exactly that set
    /// has left; after every step each order's list is exactly its executions.
    #[test]
    fn the_per_order_lists_forget_exactly_what_the_scan_forgot() {
        let mut memory = OnceMemory::new(4);
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let orders = ["a", "b", "c", "d", "e", "f"];
        let ids = ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7"];
        let (mut forgetting_steps, mut forgotten) = (0, 0);
        for _ in 0..50_000 {
            let (order, id, roll, named) =
                (orders[next(orders.len())], ids[next(ids.len())], next(100), next(5) > 0);
            // The order this step may forget: a new life's, or the oldest one a named first accept pushes out.
            let leaving = match roll {
                2..=11 => Some(key(order)),
                12..=39
                    if named
                        && !memory.seen.contains_key(key(order))
                        && memory.order.len() == memory.cap =>
                {
                    memory.order.front().copied()
                }
                _ => None,
            };
            let owed: HashSet<TradeId> = leaving
                .filter(|&leaving| memory.seen.contains_key(leaving))
                .map(|leaving| {
                    let scan = memory.execs.iter().filter(|(_, e)| e.order == leaving);
                    scan.map(|(trade, _)| trade.clone()).collect()
                })
                .unwrap_or_default();
            let before: HashSet<TradeId> = memory.execs.keys().cloned().collect();
            match roll {
                0..=1 => memory.clear(),
                2..=11 => memory.forget(key(order)),
                12..=39 => {
                    admit(&mut memory, &if named { accepted(order) } else { bare_accepted(order) });
                }
                40..=89 => {
                    let fill = exec(order, id, if next(4) == 0 { 0.002 } else { 0.001 }, 80_512.0);
                    let (order_client_id, timestamp) = (key(order), 1);
                    let event = match next(3) {
                        0 => Event::Fill(fill),
                        1 => Event::OrderPartiallyFilled(OrderPartiallyFilled {
                            order_client_id,
                            fill,
                            timestamp,
                        }),
                        _ => Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp }),
                    };
                    admit(&mut memory, &event);
                }
                _ => {
                    let terminal = match next(3) {
                        0 => loop_canceled(order),
                        1 => venue_canceled(order),
                        _ => venue_expired(order),
                    };
                    admit(&mut memory, &terminal);
                }
            }
            let after: HashSet<TradeId> = memory.execs.keys().cloned().collect();
            if roll <= 1 {
                assert!(after.is_empty(), "cleared");
            } else if roll <= 39 {
                // A new life or an accept takes the leaving order's executions and touches no other.
                assert!(after.is_subset(&before));
                let left: HashSet<TradeId> = before.difference(&after).cloned().collect();
                assert_eq!(left, owed, "the scan's set left, and nothing else");
                if !owed.is_empty() {
                    forgetting_steps += 1;
                    forgotten += owed.len();
                }
            }
            for (trade, e) in &memory.execs {
                let held = memory.seen.get(e.order).expect("an execution's order is held");
                assert_eq!(held.trades.iter().filter(|t| *t == trade).count(), 1, "listed once");
            }
            let listed: usize = memory.seen.iter().map(|(_, seen)| seen.trades.len()).sum();
            assert_eq!(listed, memory.execs.len(), "each list holds its order's executions only");
        }
        assert!(
            forgetting_steps > 500,
            "the run forgot executions often enough to mean something: {forgetting_steps} steps, {forgotten}"
        );
    }

    /// A production memory's size: `crates/vike-gatewayhub/src/server/limits.rs`'s
    /// `GATEWAY_TRADE_DEDUP_ORDER_CLIENT_IDS`, written out because `src/trade/**` names no server path
    /// (`crates/vike-gatewayhub/tests/trade/trade_boundary.rs`'s `trade_names_no_server_path`).
    const FULL: usize = 4_096;
    /// The orders [`steady_state_cost`] measures, each accepted and then filled once.
    const STEADY: usize = 2_000;

    /// One order's accept at steady state, out of line so callgrind counts it by name.
    #[inline(never)]
    fn steady_accept(memory: &mut OnceMemory, (event, key): &(Event, OrderIdKey)) -> bool {
        memory.admit(event, Some(*key))
    }

    /// One fill at steady state, out of line (and of another shape, so it is not merged with the accept's).
    #[inline(never)]
    fn steady_fill(memory: &mut OnceMemory, fill: &Event, key: OrderIdKey) -> bool {
        memory.admit(fill, Some(key))
    }

    /// **What the memory costs per accepted order and per fill once it is FULL** (print-only): [`FULL`] orders, each
    /// with one execution, then [`STEADY`] more, each accepted (pushing the oldest order, and its execution, out) and
    /// filled once, the way a busy session's memory turns over. Per accept is `steady_accept`'s inclusive count over
    /// [`STEADY`], per fill `steady_fill`'s, under callgrind on a lane (release, one test per process):
    ///
    /// ```text
    /// cargo test -p vike-gatewayhub --release --lib --no-run
    /// valgrind --tool=callgrind --callgrind-out-file=tmp/cg.once <lib test binary> --ignored --exact \
    ///   trade::once::tests::steady_state_cost --test-threads=1
    /// callgrind_annotate --inclusive=yes tmp/cg.once | grep -E 'steady_(accept|fill)'
    /// ```
    #[test]
    #[ignore = "a measurement, not a gate: run under callgrind on a lane (its doc)"]
    fn steady_state_cost() {
        let orders: Vec<((Event, OrderIdKey), Event)> = (0..FULL + STEADY)
            .map(|i| {
                let name = format!("o{i}");
                let trade_id = TradeId::new(format!("t{i}")).expect("a non-empty id");
                let fill = FillEvent { trade_id, ..exec(&name, "-", 0.001, 80_512.0) };
                ((accepted(&name), key(&name)), Event::Fill(fill))
            })
            .collect();
        let mut memory = OnceMemory::new(FULL);
        for ((accept, key), fill) in &orders[..FULL] {
            assert!(memory.admit(accept, Some(*key)) && memory.admit(fill, Some(*key)));
        }
        assert_eq!((memory.len(), memory.executions()), (FULL, FULL), "full before the measure");
        for (accept, fill) in &orders[FULL..] {
            assert!(steady_accept(&mut memory, accept));
            assert!(steady_fill(&mut memory, fill, accept.1));
        }
        assert_eq!((memory.len(), memory.executions()), (FULL, FULL), "full after it");
        println!(
            "ONCE-COST {STEADY} steady orders over a memory of {FULL}: {:?}",
            memory.repeats()
        );
    }
}
