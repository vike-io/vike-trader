//! COLD: only a sandboxed mount has a gate; an in-process mount (a usual run's) asks nothing here.
//!
//! **A sandboxed mount's MINT GATE** (decision 0313 as amended 2026-12-21): the mount's order ids are one counter in two
//! copies, the core's and its child's, and while one event of the mount is IN FLIGHT in the child (decision 0273's "one
//! in flight per mount": sent, its reply not yet applied) no core TURN mints an id for that mount, so the copies never
//! diverge.
//!
//! * **The supervisor's side** (`vike_tradehub_core`'s `remote_strategy`): it SHUTS the gate before it sends ANY event
//!   (a `load_state` too, whose reply may place nothing) and OPENS it once that event's ids are spent at the core (the
//!   reply's apply), or it placed none, or its reply never comes (the child's restart, the supervisor's end). Its next
//!   event's floor takes the core's last id as the core's turns recorded it ([`MintGate::core_last`]).
//! * **The core's side**: it mints for a gated mount on its own in ONE place, the boundary drive of its rebalances
//!   (`CoreThread::drive_rebalances`), which first takes the mount's TURN ([`MintGate::turn`]): refused while the gate is
//!   shut (the work waits for a later pass, and the core is noted waiting), granted otherwise, and a shut asked during a
//!   turn waits for its end. Each id a turn mints is recorded the moment it is minted, before it is used
//!   ([`MintGate::record`]), so a turn that panics leaves no id under the floor. A core that waited takes its turn in the
//!   apply of the reply that opens the gate, BEFORE the ack (`CoreThread::apply_mount_reply`), so the next event cannot
//!   shut the gate first, and after the reply's own consequences are told (the tell `crate::MountReplyIntents::write`
//!   answers), so what the turn delivers queues behind the mount's hooks as a boundary pass's would; a reply of no
//!   order is applied for that alone ([`MintGate::open`]'s `true`).
//!
//! The gate travels INSIDE its mount's strategy handle (`crate::StrategyMounted`), so the core holds it in the mount's
//! slot. The type forces it where a sandboxed mount is built: a handle is gated only by `StrategyMounted::gated`, which
//! takes the strategy and its gate together, and outside `vike_tradehub_core` the proxy is held only sealed with its gate
//! (`vike_tradehub_core`'s `StrategySandboxed`), whose one way into a mount builds that handle
//! (`StrategyHosted::into_build`). So no id is ever the child's and the core's both, and the core's replay refusing a
//! shared id (decision 0313's no-shared-id rule, `vike_tradehub_core`'s `RefusalTradehubCoreSandbox::IdTaken`) is a
//! guard no path reaches. What a restore mints (a restored order's id, a counter raised above a restored rebalance's ids
//! or the file's floor) runs only where the mount's slot is made, with no turn, and may run while the slot's own
//! `load_state` is in flight under a shut gate: harmless, since a `load_state` reply is never applied and the orders it
//! placed are answered above the counter so raised (`vike_tradehub_core`'s
//! `RefusalTradehubCoreSandbox::PlacedOnLoadState`). An in-process mount has no gate: one copy, no race.
//!
//! **No lock per event.** Its state is one atomic word and the core's last id one atomic number: a shut is a load and a
//! compare-exchange, an open a load (and one read-modify-write while it is still shut), a floor's read two loads. The
//! mutex and condvar serve only a shut that finds a core turn in progress, and the end of THAT turn: a turn whose end
//! finds no shut waiting is one read-modify-write, no lock and no wake. Both are cold, a turn being taken only while the
//! mount's rebalance book holds work.
//!
//! **Why no wake-up is lost.** A shut that finds a turn in progress takes the lock, then sets `SHUT_WAITS` and reads
//! the turn's bit in ONE read-modify-write; the turn's end clears its bit in one too, and takes the lock to wake only
//! when that read-modify-write finds `SHUT_WAITS` set. Two read-modify-writes of one word are ordered, so one comes
//! first: the end's first, the shut reads the turn over and does not wait; the shut's first, the end reads the bit and
//! takes the lock, which the shut holds until it is queued on the condvar, so the wake finds it. The shut clears its
//! bit under the lock once it waits no more, so a later turn's end takes no lock.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::SeqCst};
use std::sync::{Condvar, Mutex, PoisonError};

use vike_model::OrderStrategyId;

/// An event of the mount is in flight: shut by the supervisor, not opened yet.
const IN_FLIGHT: u8 = 1;
/// The core is minting for the mount ([`MintTurn`]).
const CORE_MINTING: u8 = 2;
/// The core found the gate shut with work to mint, and has not had its turn since.
const CORE_WAITS: u8 = 4;
/// A shut is waiting, under [`MintGate::turn_lock`], for the turn in progress to end: only then does that end wake it.
const SHUT_WAITS: u8 = 8;

/// One sandboxed mount's gate (the module doc). Shared by the mount's supervisor and the core, each by an `Arc`.
#[derive(Default)]
pub struct MintGate {
    /// [`IN_FLIGHT`], [`CORE_MINTING`], [`CORE_WAITS`] and [`SHUT_WAITS`].
    state: AtomicU8,
    /// The core's last id for the mount as its last turn left it, `0` before any.
    core_last: AtomicU64,
    /// Cold: a shut that found a turn in progress waits here for its end ([`Self::turn_ended`]).
    turn_lock: Mutex<()>,
    /// Notified at the end of a core turn a shut waits for ([`SHUT_WAITS`]).
    turn_ended: Condvar,
}

impl MintGate {
    /// The open gate.
    ///
    /// How often: once per sandboxed mount's proxy built; never for an in-process mount.
    #[must_use]
    pub fn new() -> MintGate {
        MintGate::default()
    }

    /// The supervisor's, before it sends an event that can place: waits out a core turn in progress (never longer: a
    /// turn holds no wait), then shuts.
    ///
    /// How often: once per event the supervisor sends a sandboxed mount's child; never for an in-process mount.
    pub fn shut(&self) {
        let mut state = self.state.load(SeqCst);
        loop {
            if state & CORE_MINTING != 0 {
                // cold: the bit first, then the check, both under the lock the turn's end wakes under (the module doc)
                let mut held = self.turn_lock.lock().unwrap_or_else(PoisonError::into_inner);
                while self.state.fetch_or(SHUT_WAITS, SeqCst) & CORE_MINTING != 0 {
                    held = self.turn_ended.wait(held).unwrap_or_else(PoisonError::into_inner);
                }
                self.state.fetch_and(!SHUT_WAITS, SeqCst);
                drop(held);
                state = self.state.load(SeqCst);
                continue;
            }
            match self.state.compare_exchange_weak(state, state | IN_FLIGHT, SeqCst, SeqCst) {
                Ok(_) => return,
                Err(now) => state = now,
            }
        }
    }

    /// The supervisor's, once the event in flight is over: its ids spent at the core, none placed, or its reply never
    /// coming. `true` when this open ends a shut the core waited at: the opener then hands the core a reply (one of no
    /// calls when it has none), whose apply gives the core its turn. An open gate stays open: one load.
    ///
    /// How often: once per event of a sandboxed mount that is over; never for an in-process mount.
    pub fn open(&self) -> bool {
        if self.state.load(SeqCst) & IN_FLIGHT == 0 {
            return false;
        }
        let was = self.state.fetch_and(!IN_FLIGHT, SeqCst);
        was & IN_FLIGHT != 0 && was & CORE_WAITS != 0
    }

    /// The supervisor's, inside a reply's apply on the core thread: [`Self::open`], answering [`Self::waited`] as it
    /// stands after the open, read from the open's own word (exact: only the core thread changes `CORE_WAITS`). Unlike
    /// [`Self::open`]'s answer it holds for a gate the opener opened before a reply of no calls. One load on an open
    /// gate, as [`Self::open`].
    ///
    /// How often: once per reply of a sandboxed mount applied on the core thread; never for an in-process mount.
    #[must_use]
    pub fn open_in_apply(&self) -> bool {
        let state = self.state.load(SeqCst);
        let was =
            if state & IN_FLIGHT == 0 { state } else { self.state.fetch_and(!IN_FLIGHT, SeqCst) };
        was & CORE_WAITS != 0
    }

    /// The core's last id for the mount as its turns recorded it (`None` before any): an event's floor takes it.
    ///
    /// How often: once per event the supervisor sends a sandboxed mount's child (its floor).
    #[must_use]
    pub fn core_last(&self) -> Option<OrderStrategyId> {
        OrderStrategyId::new(self.core_last.load(SeqCst))
    }

    /// The core's, inside a turn, the moment it minted `id` and before the id is used (WRITE-AHEAD): a turn that panics
    /// after it minted still leaves the next event's floor at or above `id`. The last id only rises.
    ///
    /// How often: once per id a core turn mints for a sandboxed mount, and once per turn's end.
    pub fn record(&self, id: OrderStrategyId) {
        self.core_last.fetch_max(id.get(), SeqCst);
    }

    /// The core's, where it is about to mint for the mount: its turn, or `None` while an event is in flight (the core is
    /// noted waiting, so the open hands it its turn).
    ///
    /// How often: once per boundary drive of a sandboxed mount's rebalance that has an id to mint
    /// (`CoreThread::drive_rebalances`); never for an in-process mount.
    pub fn turn(&self) -> Option<MintTurn<'_>> {
        let mut state = self.state.load(SeqCst);
        loop {
            let (next, granted) = if state & IN_FLIGHT != 0 {
                (state | CORE_WAITS, false)
            } else {
                ((state | CORE_MINTING) & !CORE_WAITS, true)
            };
            match self.state.compare_exchange_weak(state, next, SeqCst, SeqCst) {
                Ok(_) => return granted.then_some(MintTurn { gate: self }),
                Err(now) => state = now,
            }
        }
    }

    /// The core's, where a reply of the mount is applied: it waited at the gate, and the gate is open now.
    ///
    /// How often: once per reply of a sandboxed mount applied while the rebalance book holds work
    /// (`CoreThread::mint_turn_waited`); never for an in-process mount.
    #[must_use]
    pub fn waited(&self) -> bool {
        let state = self.state.load(SeqCst);
        state & CORE_WAITS != 0 && state & IN_FLIGHT == 0
    }
}

/// The core's turn at a [`MintGate`]: a shut waits until it ends ([`MintTurn::end`], or its drop).
///
/// Each id the turn mints is recorded before it is used ([`MintGate::record`]), so a panic inside a turn drops it with
/// [`MintGate::core_last`] at or above every id the turn handed out: the mount's next event is sent with a floor above
/// them all.
pub struct MintTurn<'a> {
    gate: &'a MintGate,
}

impl MintTurn<'_> {
    /// End the turn, the mount's counter at `last`.
    ///
    /// How often: once per core turn that ends by its last id.
    pub fn end(self, last: Option<OrderStrategyId>) {
        if let Some(last) = last {
            self.gate.record(last);
        }
    }
}

impl Drop for MintTurn<'_> {
    /// How often: once per core turn, at its end.
    fn drop(&mut self) {
        if self.gate.state.fetch_and(!CORE_MINTING, SeqCst) & SHUT_WAITS != 0 {
            // under the lock the waiting shut checks under, so it is queued by now (the module doc)
            drop(self.gate.turn_lock.lock().unwrap_or_else(PoisonError::into_inner));
            self.gate.turn_ended.notify_all();
        }
    }
}

#[path = "../mount/tests/mint_gate.rs"]
#[cfg(test)]
mod mint_gate_tests;
