//! The dial SLOTS one process shares across every session it dials for: the research cloud's door (the cloud plan's
//! row 10.5), whose hundred sessions must not hold a hundred connections at a hub.
//!
//! Each connection of keys that carry [`DialSlots`] (`crate::auth::HubKeys::with_dial_slots`) to the datahub or the
//! backtesthub holds ONE slot of that hub for its life: taken before the dial, released when the connection drops
//! (a panic that unwinds through it included). A dial past its hub's slots WAITS for one to free, up to
//! [`DIAL_SLOT_WAIT`], and is then refused NOT NOW ([`RefusalDialSlot::Busy`], `accesshub.hub.busy`) with nothing
//! sent. Fairness among the waiters is the condvar's, not a queue's: the door's own queue is the fair one.
//!
//! **No user takes every slot.** A handle of ONE user ([`DialSlots::for_user`]: the door's keys of a session, of a
//! page and of a PC's tunnel) holds at most a quarter of a hub's slots, at least one ([`USER_SHARE_OF`]); a dial past
//! that share waits the same way for one of that user's own slots to free and is then refused NOT NOW
//! ([`RefusalDialSlot::UserShare`], `accesshub.hub.user_share`), while every other user still dials. A handle of no
//! user ([`DialSlots::new`]'s own) is held to the hub's slots alone.
//!
//! The datahub's count is the settings row `config.accesshub_datahub_slots`, which the door's binary reads and passes
//! to [`DialSlots::new`]; the datahub holds the same row as the door's SHARE of its connections and refuses a door
//! connection past it (`crate::refusal::RefusalHubLoop::ShareFull`), the guard for a door that miscounts. The
//! backtesthub's count is [`BACKTESTHUB_DIAL_SLOTS`]: its job queue is the bound behind it.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::call::HubCallError;
use crate::plane::Plane;

/// How many connections to the backtesthub one door holds at once: a submit or a poll is one short request, and the
/// daemon's job queue bounds the work behind them.
pub const BACKTESTHUB_DIAL_SLOTS: usize = 16;

/// How long a dial waits for a slot before it is refused NOT NOW: longer than a read's turn, shorter than a person's
/// patience with a tool call.
pub const DIAL_SLOT_WAIT: Duration = Duration::from_secs(10);

/// One user holds at most `1 / USER_SHARE_OF` of a hub's slots, and at least one (the module doc).
pub const USER_SHARE_OF: usize = 4;

vike_errors::error_enum! {
    /// A dial the door's slots could not take (this module's doc).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDialSlot with ids RefusalDialSlotId {
        /// Every one of the `slots` connections to `hub` was in use for the whole wait: nothing was sent.
        Busy { hub: &'static str, slots: usize, waited_ms: u64 } => outcome NotNow, "accesshub.hub.busy":
            "all {slots} connections to the {hub} are in use and none freed within {waited_ms} ms: nothing was \
             sent. Ask again shortly",
        /// The dial's user held its `share` of the `slots` connections to `hub` for the whole wait: nothing was sent.
        UserShare { hub: &'static str, share: usize, slots: usize, waited_ms: u64 }
            => outcome NotNow, "accesshub.hub.user_share":
            "this user holds {share} of the {slots} connections to the {hub}, its whole share, and none of them \
             freed within {waited_ms} ms: nothing was sent. Ask again once one of its calls is answered",
    }
}

/// What one hub's slots hold now: in all, and per user.
#[derive(Debug, Default)]
struct Held {
    all: usize,
    by_user: HashMap<String, usize>,
}

/// One hub's count: what is held, and the wake-up for a waiter when one frees.
#[derive(Debug)]
struct Count {
    held: Mutex<Held>,
    freed: Condvar,
    slots: usize,
    /// The hub's word, as a refusal names it.
    hub: &'static str,
}

impl Count {
    fn new(slots: usize, hub: &'static str) -> Self {
        Count { held: Mutex::default(), freed: Condvar::new(), slots, hub }
    }

    /// The most of these slots one user holds.
    fn share(&self) -> usize {
        (self.slots / USER_SHARE_OF).max(1)
    }
}

/// The slots of one process, per hub ([`DialSlots::take`]). Shared behind an `Arc` by every session's keys; a
/// [`DialSlots::for_user`] handle counts its dials against that user's share too.
#[derive(Debug)]
pub struct DialSlots {
    datahub: Arc<Count>,
    backtesthub: Arc<Count>,
    wait: Duration,
    /// The user this handle dials for; `None`: no user's share applies.
    user: Option<String>,
}

impl DialSlots {
    /// `datahub` slots for the datahub (the row `config.accesshub_datahub_slots`), [`BACKTESTHUB_DIAL_SLOTS`] for the
    /// backtesthub, each dial waiting up to [`DIAL_SLOT_WAIT`].
    pub fn new(datahub: usize) -> Self {
        DialSlots {
            datahub: Arc::new(Count::new(datahub, "datahub")),
            backtesthub: Arc::new(Count::new(BACKTESTHUB_DIAL_SLOTS, "backtesthub")),
            wait: DIAL_SLOT_WAIT,
            user: None,
        }
    }

    /// …waiting up to `wait` instead: a test's seam, so a refusal does not cost it [`DIAL_SLOT_WAIT`].
    #[must_use]
    pub fn waiting_at_most(self, wait: Duration) -> Self {
        DialSlots { wait, ..self }
    }

    /// The same slots, each dial of this handle counted for `user` too: at most a quarter of a hub's slots (at least
    /// one) are that user's at once.
    #[must_use]
    pub fn for_user(&self, user: &str) -> Self {
        DialSlots {
            datahub: Arc::clone(&self.datahub),
            backtesthub: Arc::clone(&self.backtesthub),
            wait: self.wait,
            user: Some(user.to_string()),
        }
    }

    fn count(&self, plane: Plane) -> &Arc<Count> {
        match plane {
            Plane::Data => &self.datahub,
            Plane::Backtest => &self.backtesthub,
        }
    }

    /// How many of `plane`'s slots are held now, by every user.
    pub fn held(&self, plane: Plane) -> usize {
        self.count(plane).held.lock().unwrap_or_else(PoisonError::into_inner).all
    }

    /// One of `plane`'s slots, waiting for one to free up to the wait; past it [`HubCallError::NotNow`] under
    /// [`RefusalDialSlot::UserShare`]'s id when this handle's user holds its share, else [`RefusalDialSlot::Busy`]'s.
    /// The slot is released when the returned guard drops.
    pub fn take(&self, plane: Plane) -> Result<DialSlot, HubCallError> {
        let count = self.count(plane);
        let start = Instant::now();
        let mut held = count.held.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let mine = self.user.as_ref().map(|u| held.by_user.get(u).copied().unwrap_or(0));
            let at_share = mine.is_some_and(|mine| mine >= count.share());
            if !at_share && held.all < count.slots {
                break;
            }
            let left = self.wait.saturating_sub(start.elapsed());
            if left.is_zero() {
                let (hub, slots) = (count.hub, count.slots);
                let waited_ms = u64::try_from(self.wait.as_millis()).unwrap_or(u64::MAX);
                let refusal = if at_share {
                    RefusalDialSlot::UserShare { hub, share: count.share(), slots, waited_ms }
                } else {
                    RefusalDialSlot::Busy { hub, slots, waited_ms }
                };
                return Err(HubCallError::NotNow {
                    id: Some(refusal.id().word().to_string()),
                    text: refusal.to_string(),
                    error: refusal.checked_error().map(Box::new),
                });
            }
            held = count.freed.wait_timeout(held, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        held.all += 1;
        if let Some(user) = &self.user {
            *held.by_user.entry(user.clone()).or_default() += 1;
        }
        let taken = Taken { count: Arc::clone(count), user: self.user.clone() };
        Ok(DialSlot { taken: Box::new(taken) })
    }
}

/// One held slot: released on drop. One pointer wide, so a connection that holds one grows by no more than that.
#[derive(Debug)]
pub struct DialSlot {
    taken: Box<Taken>,
}

/// What a [`DialSlot`] gives back: its hub's count, and the user it was counted for.
#[derive(Debug)]
struct Taken {
    count: Arc<Count>,
    user: Option<String>,
}

impl Drop for DialSlot {
    fn drop(&mut self) {
        let Taken { count, user } = &*self.taken;
        let mut held = count.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.all -= 1;
        if let Some(user) = user
            && let Some(mine) = held.by_user.get_mut(user)
        {
            *mine -= 1;
            if *mine == 0 {
                held.by_user.remove(user);
            }
        }
        // Every waiter: one at its user's share waits on its own slots, another on any.
        count.freed.notify_all();
    }
}

#[cfg(test)]
#[path = "slots_tests.rs"]
mod slots_tests;
