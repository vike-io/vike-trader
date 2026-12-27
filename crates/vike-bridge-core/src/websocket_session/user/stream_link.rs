//! **An account's private stream, as its pump says it is**: the reading behind `trade health`'s `gateway-link` row for
//! every venue whose fills and venue-side cancels come back on [`super::run_user`].
//!
//! The lease to the gatewayhub stays up through a stream that is down, and the engine stays `RUNNING`, so nothing else
//! can say so. Each pump writes ONE named sub-path of its account's one link cell (`crate::venue_link::venue_link` by
//! the route key, [`crate::venue_link::VenueLink::claim_path`]), which the gatewayhub's status verb reads for every
//! reporting venue alike (`crates/vike-gatewayhub/src/trade/adapters/venue_link.rs`'s `cell`): the one reading every venue
//! answers in, with what each way down costs the orders, and in the one state vocabulary
//! (`crate::venue_link::VenueLinkState::connection_state`): `Connecting` while a session the venue or the socket ended
//! reopens (or the venue refuses opens its refusal mode still spares), `Error` once a stall, an open or the key failed.
//! The cell reads the worst of an account's pumps: one that gave up, then a failure, then a reopen. It changes no
//! order's fate: the pump reconnects, resyncs and gives up exactly as it did without it.
//!
//! The pump finds its cell through the thread it runs on ([`report_on_this_thread`]), because every venue's pump body
//! calls the loop on the thread [`super::spawn_user`] or [`super::spawn_user_with_resync`] made and only those builders
//! hold the account's `EventSender` in every venue: a fenced pump's own closures hold the fence and no sender. A pump on a thread nobody
//! told (a test driver, a capture tap) writes nothing. ⚠ A venue whose body runs the loop on ANOTHER thread leaves its
//! account's cell unknown for ever, so a new venue spawning its own thread calls [`report_on_this_thread`] itself, as
//! oanda's transactions stream and IBKR's Client Portal pump do.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use vike_execution::EventSender;
use vike_model::accounts::account_keys::AccountRef;

use crate::link_history::VenueLinkRecord;
use crate::venue_link::{
    NoteBridgeCoreLink, NoteBridgeCoreLinkId, VenueLinkDown, VenueLinkPath, VenueLinkState,
    venue_link,
};

/// The longest reason kept: a venue's error text goes onto every observe frame while the stream is down.
const WHY_LIMIT: usize = 240;

/// **The account a pump on this thread reports for**: its key, which names the account's link cell
/// (`crate::venue_link::venue_link`) and its rows in `crate::link_history`.
#[derive(Debug, Clone, Copy)]
pub struct VenueLinkStream(AccountRef);

impl VenueLinkStream {
    /// The link of the account `events` speaks for; `None` on a bare lane, which names no account.
    #[must_use]
    pub fn of(events: &EventSender) -> Option<Self> {
        events.route_key.map(stream_link)
    }
}

/// A pump whose thread panicked, for the session's row: [`NoteBridgeCoreLink::StreamPanicked`]'s words.
const PANICKED_WHY: &str = NoteBridgeCoreLinkId::StreamPanicked.template();

/// A pump's replay supervisor whose thread panicked: the stream goes on, and what a reconnect's gap held is not read
/// back. [`NoteBridgeCoreLink::ReplayPanicked`]'s words, for its line.
const REPLAY_PANICKED_PATH: &str = "private stream replay";
const REPLAY_PANICKED_WHY: &str = NoteBridgeCoreLinkId::ReplayPanicked.template();

/// **The replay supervisor of the account `events` speaks for panicked** (decision 0302: a dead thread is noticed):
/// one `error` line, and a sub-path of the account's cell of its own gives up, so the cell reads failed until the next
/// start resets it. A bare lane (no route key) only says the line.
pub(super) fn replay_panicked(events: &EventSender) {
    tracing::error!(
        target: "vike_bridge_core",
        "{REPLAY_PANICKED_WHY}: a reconnect's gap is no longer read back, and the account's link reads failed"
    );
    if let Some(route_key) = events.route_key {
        let down =
            failed(&NoteBridgeCoreLink::ReplayPanicked, &NoteBridgeCoreLink::ReplayPanickedEffect);
        venue_link(route_key).claim_path(REPLAY_PANICKED_PATH).gave_up(down);
    }
}

/// The [`VenueLinkStream`] of the account `account`: what a pump is told to report for ([`report_on_this_thread`]),
/// because a start hands its host a client and no slot for this.
#[must_use]
pub fn stream_link(account: AccountRef) -> VenueLinkStream {
    VenueLinkStream(account)
}

thread_local! {
    static THIS_PUMP: RefCell<Option<VenueLinkStream>> = const { RefCell::new(None) };
}

/// Tell the pump on this thread which account's link it writes.
pub fn report_on_this_thread(link: Option<VenueLinkStream>) {
    THIS_PUMP.with_borrow_mut(|cell| *cell = link);
}

/// One pump's place in its account's link: a sub-path of the cell. It leaves when the pump ends, unless the pump gave
/// up or PANICKED (dropped while its thread unwinds): that is the reading the operator needs, never the one a clean
/// stop leaves, and the next start's reset of the cell ends it.
pub(super) struct VenueLinkStreamLane {
    /// The pump's sub-path and the account's key; `None` on a thread nobody told.
    link: Option<(VenueLinkPath, AccountRef)>,
    keep: bool,
    /// The open session, in `crate::link_history`; none while the stream is down. The cell above is what is true now, and
    /// this is what stays: a drop when the pump ends says we ended it.
    session: Option<VenueLinkRecord>,
}

impl VenueLinkStreamLane {
    /// This thread's pump, not open yet: its sub-path is claimed and reads "opening" (a reopen, `Connecting`).
    pub(super) fn of_this_thread() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let link = THIS_PUMP.with_borrow(|link| *link).map(|VenueLinkStream(account)| {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            (venue_link(account).claim_path(&format!("private stream {id}")), account)
        });
        let lane = Self { link, keep: false, session: None };
        let (opening, reopening) =
            (NoteBridgeCoreLink::StreamOpening, NoteBridgeCoreLink::StreamReopening);
        lane.write(VenueLinkState::Down(down(&opening, &reopening, 0, Duration::ZERO)));
        lane
    }

    fn write(&self, state: VenueLinkState) {
        if let Some((path, _)) = &self.link {
            path.set(state, None);
        }
    }

    pub(super) fn open(&mut self) {
        self.write(VenueLinkState::Up);
        if let Some((_, account)) = self.link {
            let thread = std::thread::current();
            self.session =
                Some(VenueLinkRecord::trade(Some(account), thread.name().unwrap_or("user-data")));
        }
    }

    /// The stream is down and the pump opens it again after `wait`, `failed_opens` failures since it last worked
    /// (`crate::venue_link::VenueLinkDown::failed_restarts`). A failed open ends no session, so it writes no row.
    pub(super) fn down(&mut self, why: &NoteBridgeCoreLink, failed_opens: u32, wait: Duration) {
        if let Some(session) = self.session.take() {
            session.ended(&why.to_string());
        }
        let reopening = NoteBridgeCoreLink::StreamReopening;
        self.write(VenueLinkState::Down(down(why, &reopening, failed_opens, wait)));
    }

    /// The venue refused the key, in its `words`: the pump is ending and nothing opens the stream again.
    pub(super) fn gave_up(&mut self, words: &str, failed_opens: u32) {
        self.keep = true;
        if let Some((path, _)) = &self.link {
            let why = NoteBridgeCoreLink::StreamSaid { words: words.to_string() };
            path.gave_up(down(
                &why,
                &NoteBridgeCoreLink::StreamGaveUp,
                failed_opens,
                Duration::ZERO,
            ));
        }
    }
}

/// A stream lost for good in this crate's words, with their twins: a failure (`VenueLinkDown::failed`), said at once.
fn failed(why: &NoteBridgeCoreLink, effect: &NoteBridgeCoreLink) -> VenueLinkDown {
    VenueLinkDown::failed(String::new(), "", 0, Duration::ZERO)
        .why_said(why)
        .effect_said(effect.template(), effect)
}

/// A stream down in the pump's words, with their twins: a venue's words cut at [`WHY_LIMIT`].
fn down(
    why: &NoteBridgeCoreLink,
    effect: &NoteBridgeCoreLink,
    failed_opens: u32,
    wait: Duration,
) -> VenueLinkDown {
    let why = match why {
        NoteBridgeCoreLink::StreamSaid { words } => {
            NoteBridgeCoreLink::StreamSaid { words: words.chars().take(WHY_LIMIT).collect() }
        }
        own => own.clone(),
    };
    VenueLinkDown { failed_restarts: failed_opens, retry_in: wait, ..VenueLinkDown::default() }
        .why_said(&why)
        .effect_said(effect.template(), effect)
}

impl Drop for VenueLinkStreamLane {
    fn drop(&mut self) {
        if std::thread::panicking() {
            if let Some(session) = self.session.take() {
                session.ended(PANICKED_WHY);
            }
            if let Some((path, _)) = &self.link {
                path.gave_up(failed(
                    &NoteBridgeCoreLink::StreamPanicked,
                    &NoteBridgeCoreLink::StreamPanickedEffect,
                ));
            }
        } else if !self.keep
            && let Some((path, _)) = &self.link
        {
            path.leave();
        }
    }
}

#[path = "stream_link_tests.rs"]
#[cfg(test)]
mod stream_link_tests;
