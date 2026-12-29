//! The replay core's inert collaborators: the no-op client, the inert strategy and the stamp clock.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use vike_execution::ExecutionClient;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsNew};
use vike_model::{Clock, OrderRequest, Strategy};

use crate::LiveBroker;

/// A PURE no-op [`ExecutionClient`] for replay: it suppresses ALL venue side-effects and
/// synthesizes NO events. The original venue events are already in the journal as `Ingest::Event`
/// records and are re-pumped during replay; a client that ALSO emitted events would double the
/// state and (correctly) break the fence. This is the deliberate OPPOSITE of `TestExecutionClient`
/// (which DOES synthesize). `submit`/`cancel` are explicit no-ops; every other method (including
/// `poll_events`, the load-bearing one) uses the trait default, and the default `poll_events`
/// returns `None` — so no event is ever synthesized.
///
/// `S` is the session table its engine keys orders under: the host's (`vike_order_sessions::OrderSessions`), as no
/// crate of vike-core's closure names the type (decision 0317's amendment of 2026-12-28).
pub struct ExecutionClientJournalReplay<S> {
    /// The table type alone: the client holds no table.
    table: std::marker::PhantomData<fn() -> S>,
}

impl<S> Default for ExecutionClientJournalReplay<S> {
    fn default() -> Self {
        ExecutionClientJournalReplay { table: std::marker::PhantomData }
    }
}

impl<S> std::fmt::Debug for ExecutionClientJournalReplay<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExecutionClientJournalReplay")
    }
}

impl<S: OrderSessionsNew> ExecutionClient for ExecutionClientJournalReplay<S> {
    type Sessions = S;

    fn submit(&mut self, _request: &OrderRequest, _sessions: &Arc<S>) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: OrderIdKey,
        _sessions: &Arc<S>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    // modify / submit_batch / cancel_batch / detach / on_bar: trait defaults are already no-ops.
    // poll_events: default returns None -> NO synthesized events (the load-bearing property).
}

/// A [`Strategy`] with every hook at its trait default (no-op) — mounted by [`replay_from`] SOLELY
/// to mirror the base snapshot's `EngineSnapshot::collect_applied_fills` flag (see the mount site
/// below for why). Its hooks are never actually invoked: the tail pump only ever sends
/// `Ingest::Event`/`Ingest::Command` (see the loop below), never the Quote/Trade/Book/BarClose
/// messages that would dispatch to a mount — so mounting it has NO other observable effect on the
/// replayed state.
#[derive(Debug)]
pub(crate) struct JournalReplayInertStrategy;

impl Strategy<LiveBroker<'_>> for JournalReplayInertStrategy {}

/// A [`Clock`] that replays a recorded sequence of `now_ms` stamps — the tail commands' journaled
/// dispatch timestamps, in order. The core reads the clock exactly once per dispatched message
/// (`runtime.rs`: `engine.now_ms = clock.now_ms()`), so popping the front per call hands message
/// `k` its exact recorded stamp. Once only the last stamp remains it is PEEKED, not popped, so any
/// further reads (the exit snapshot's single clock read, which is not part of `state_hash`) repeat
/// the last value harmlessly. Interior-mutable (`Mutex`) because [`Clock::now_ms`] takes `&self`.
pub struct JournalReplayQueueClock {
    stamps: Mutex<VecDeque<i64>>,
}

impl JournalReplayQueueClock {
    /// Seed with the tail commands' recorded `now_ms`, in journal order.
    pub fn new(stamps: Vec<i64>) -> Self {
        JournalReplayQueueClock { stamps: Mutex::new(stamps.into()) }
    }
}

impl Clock for JournalReplayQueueClock {
    fn now_ms(&self) -> i64 {
        let mut q = self.stamps.lock().unwrap();
        if q.len() > 1 {
            q.pop_front().expect("len > 1 checked just above")
        } else {
            // keep the last stamp resident so post-tail reads repeat it (empty ⇒ degenerate 0)
            q.front().copied().unwrap_or(0)
        }
    }
}
