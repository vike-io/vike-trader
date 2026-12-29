//! Runtime wiring tests for the CONNECTION-state dead-man (M13) — the on-`CoreThread` half of the
//! feature (the pure latch is unit-tested in [`super::link_deadman`]). The sibling of
//! [`super::deadman_tests`], and deliberately the same shape: a synchronous `CoreThread` (no OS
//! thread) with a `RecordingClient` so the exact cancels a trip issued are observable, driven with
//! injected timestamps and zero wall-clock sleeps.
//!
//! What is covered here and NOT in the latch's own tests, because it needs an engine and a client:
//! (a) the feature-absent config builds nothing and the sweep is a no-op; (b) a trip on venue A
//! cancels A's orders that can open and leaves B's untouched — the venue-SCOPED cancel; (c)
//! `CancelAllAndHalt` halts ONLY the dead venue's engines and writes no sentinel, and a `Live`
//! re-arms the venue (c2..c6: prior state kept, operator override, faulted core, a boot with a
//! down link);
//! (d) a `Live` inside the grace is silent, over the real `Ingest::StreamStatus` dispatch arm;
//! (e) a weekend of `Stale` through that same arm cancels nothing; (f) an unarmed venue's link
//! death is dropped; (g) a trip on a venue that is NOT engine 0 cancels THAT engine's book — the
//! one claim every other test here would pass on a mis-route; (h) a venue with TWO ACCOUNTS has
//! BOTH books pulled, which the account-scoped `MassCancel` routing this trip used first could
//! not do; (i) the FIRST link death of a mount trips with no prior `Live` — the production
//! sequence, since no bridge here discloses `Live` on a first connect; (j) the same trip over the
//! REAL venue strings and the REAL `vike_venues::link_deadman_default` table — a disclosed drop of
//! a venue whose row arms the trip pulls that venue's book while a mounted book of a venue whose row does not
//! positively SURVIVES, and that venue's disconnect on the same core pulls nothing at all; (k) the trip cancels what
//! OPENS and keeps what only REDUCES (decision 0343, `link_deadman/keeps_reduce_only.rs`).

use super::*;
use tracing_test::traced_test;
use vike_execution::testing::RecordingClient;
use vike_model::DeadManAction;
use vike_model::TradingState;
use vike_model::Venue;
use vike_model::{FeedStatus, OrderRequest};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

// The runtime's shared white-box assembly; `core_with_venues` below keeps its own two-venue engines
// and injected clock, which are this file's subject.
use crate::runtime::test_support::{core_of, listed, nested, param, said_note, word_id};
use vike_execution::testing::engine_on;
use vike_model::StreamWord;

#[path = "link_deadman/trip_and_halt.rs"]
#[cfg(test)]
mod trip_and_halt;

#[path = "link_deadman/price_only_venue.rs"]
#[cfg(test)]
mod price_only_venue;

#[path = "link_deadman/link_sources.rs"]
#[cfg(test)]
mod link_sources;

#[path = "link_deadman/resume_venue.rs"]
#[cfg(test)]
mod resume_venue;

#[path = "link_deadman/market_hours.rs"]
#[cfg(test)]
mod market_hours;

#[path = "link_deadman/keeps_reduce_only.rs"]
#[cfg(test)]
mod keeps_reduce_only;

/// The two venues every test here mounts: `sim` is the ARMED one, `other` is the sibling whose
/// book must survive `sim`'s link death.
const ARMED: Venue = Venue::Sim;
const SIBLING: Venue = Venue::User;
const SYMBOL: &str = "BTCUSDT";

fn engine_for(venue: Venue) -> Engine<RecordingClient<OrderSessions>> {
    engine_on(venue, SYMBOL, RecordingClient::<OrderSessions>::default())
}

/// The injected clock. ⚠ Load-bearing rather than tidiness: [`CoreThread::dispatch`] re-stamps
/// `engine.now_ms` from `config.clock` at the top of EVERY message, so the observe hook reads the
/// CLOCK's answer and not whatever a test wrote onto the engine — under the default `ClockLive` a
/// disconnect is stamped with a real epoch timestamp and no injected sweep time can ever be past
/// it. Measured: with the wall clock, `a_trip_cancels_only_the_venue_whose_link_died` records zero
/// cancels and the two acting tests fail while the three "must not trip" ones pass, i.e. the
/// harness reads green for the wrong reason. `AtomicI64` rather than `ClockTest` because the
/// config's clock is `Box<dyn Clock + Send>` and the test needs a second handle to advance it.
type StepClock = Arc<std::sync::atomic::AtomicI64>;

/// Build a synchronous two-venue `CoreThread<RecordingClient>` with the given `CoreConfig` — the
/// `test_support::core_with` shape plus one EXTRA engine, which is what makes the venue-scoped
/// claim testable at all (a single-engine core cannot show that a sibling was spared) — and the
/// handle to its injected clock.
fn core_with(config: CoreConfig) -> (CoreThread<RecordingClient<OrderSessions>>, StepClock) {
    core_with_venues(config, ARMED, SIBLING)
}

/// [`core_with`] over NAMED venues — so one test can drive the same wiring with the venue strings a
/// real mount uses (`"binance"` beside `"oanda"`) and therefore fold the REAL
/// `vike_venues::link_deadman_default` table into the config rather than a stand-in.
fn core_with_venues(
    mut config: CoreConfig,
    primary: Venue,
    sibling: Venue,
) -> (CoreThread<RecordingClient<OrderSessions>>, StepClock) {
    let clock: StepClock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let read = Arc::clone(&clock);
    config.clock = Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed));
    let core = core_of(engine_for(primary), vec![(1.0, engine_for(sibling))], config);
    (core, clock)
}

fn link_config(grace_ms: u64, action: DeadManAction) -> CoreConfig {
    CoreConfig {
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(grace_ms),
            action,
            venues: [ARMED].into_iter().collect(),
            clock: None,
        }),
        ..Default::default()
    }
}

/// Submit a resting order on `venue` under `order_client_id` through the ONE order-write path; it registers
/// live (`RecordingClient` never acks, so it stays cancelable).
fn submit(c: &mut CoreThread<RecordingClient<OrderSessions>>, venue: &str, order_client_id: &str) {
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::from_word(venue).expect("a venue word"),
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        0,
    );
}

/// Drive a feed-status transition through the REAL dispatch arm at simulated time `now`, so these
/// tests exercise the same path a bridge's `stream_status` disclosure takes rather than poking the
/// latch directly. Advancing the injected clock is what makes the timestamp `dispatch` stamps the
/// one the test means.
fn feed(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    clock: &StepClock,
    venue: &str,
    status: FeedStatus,
    now: i64,
) {
    feed_stream(c, clock, venue, "depth", status, now);
}

/// [`feed`] under a NAMED stream label. The label decides the SOURCE of the disclosure
/// (`vike_venues::link_deadman::DeadManLinkSource::of`): every venue lane word is the venue's own socket and the
/// two reserved words are the hub links, so one test drives the label a real CEX tick pump stamps
/// (`"ticks"` — `crates/vike-bridge-core/src/depth.rs`'s `disclose_link`) and another the
/// trade link's: a latch that had grown a condition on the venue words would pass every other test
/// here and fail those.
fn feed_stream(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    clock: &StepClock,
    venue: &str,
    stream: &str,
    status: FeedStatus,
    now: i64,
) {
    clock.store(now, std::sync::atomic::Ordering::Relaxed);
    c.dispatch(Ingest::StreamStatus(Box::new(StreamStatusUpdate {
        venue: vike_model::Venue::from_word(venue).expect("a venue's word"),
        symbol: SYMBOL.into(),
        stream: StreamWord::from_word(stream).expect("a stream's word"),
        status,
    })));
}

/// The source a tick pump's own `"ticks"` word names.
const VENUE_SOURCE: vike_venues::link_deadman::DeadManLinkSource =
    vike_venues::link_deadman::DeadManLinkSource::Venue;

/// The config of a core whose venues `price_only` are priced by a price-only feed (no mount): the
/// link dead-man hears `armed` (a price-only venue must be listed there too, or it is not heard).
fn price_only_config(action: DeadManAction, armed: &[&str], price_only: &[&str]) -> CoreConfig {
    let set = |v: &[&str]| {
        v.iter().map(|s| vike_model::Venue::from_word(s).expect("a venue's word")).collect()
    };
    CoreConfig {
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(1000),
            action,
            venues: set(armed),
            clock: None,
        }),
        price_only: Some(PriceOnlyConfig {
            venues: price_only
                .iter()
                .map(|v| vike_model::Venue::from_word(v).expect("a venue's word"))
                .collect(),
            sweep_interval: std::time::Duration::from_secs(30),
            max_price_age: std::time::Duration::from_secs(60),
            price_source: Default::default(),
        }),
        ..Default::default()
    }
}

/// How many cancels the primary engine's client has been asked for `order_client_id`. `RecordingClient` never
/// terminalizes a cancel, so every ACT of the acting half on a resting order shows as one more.
fn cancels_of(c: &CoreThread<RecordingClient<OrderSessions>>, order_client_id: &str) -> usize {
    c.hot.engine.client.cancels.iter().filter(|x| x.as_str() == order_client_id).count()
}

/// A core whose latch arms BOTH venues, so two venues can be halted at once and one released.
fn both_armed_config(action: DeadManAction) -> CoreConfig {
    CoreConfig {
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(1000),
            action,
            venues: [ARMED, SIBLING].into_iter().collect(),
            clock: None,
        }),
        ..Default::default()
    }
}

/// The operator's `resume-venue` through the REAL dispatch arm, at simulated time `now`.
fn resume(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    clock: &StepClock,
    venue: &str,
    force: bool,
    now: i64,
) {
    clock.store(now, std::sync::atomic::Ordering::Relaxed);
    c.dispatch(Ingest::Command(Command::ResumeVenue {
        venue: Venue::from_word(venue).expect("a roster venue"),
        force,
    }));
}

/// The venue each liveness note of `id` named, oldest first.
fn venues_of(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    id: NoteCoreLivenessId,
) -> Vec<String> {
    said_note(c, id.word()).iter().map(|n| param(n, "venue")).collect()
}

/// The venue resumes the core refused for `why` (`NoteCoreLiveness::VenueResumeRefused`), each as its refusal.
fn refused_for(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    why: RefusalCoreVenueResumeId,
) -> Vec<vike_errors::ErrorCode> {
    said_note(c, NoteCoreLivenessId::VenueResumeRefused.word())
        .iter()
        .map(|n| nested(n, "why"))
        .filter(|refusal| refusal.id == word_id(why.word()))
        .collect()
}

/// What each operator venue resume said it did (`NoteCoreLiveness::VenueResumed`'s sub-note), oldest first.
fn resumes(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<vike_errors::ErrorCode> {
    said_note(c, NoteCoreLivenessId::VenueResumed.word())
        .iter()
        .map(|n| nested(n, "said"))
        .collect()
}
