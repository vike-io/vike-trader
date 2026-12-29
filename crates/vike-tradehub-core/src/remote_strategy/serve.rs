//! The CHILD's half of the pipe: serve one mount's hooks to the tradehub that spawned the process.
//!
//! `crates/vike-strategy-sandbox`'s `live` verb jails the process, loads the strategy file and calls
//! [`serve`] with a builder over the loaded file; this crate's tests call it with a strategy written in
//! Rust over a pair of pipes, which is how both halves of the protocol are tested together without a
//! process. The serve loop is generic over the strategy, so the two are the same code.

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use vike_hub_protocol::{child_pipe, frame};
use vike_model::Strategy;
use vike_ring_shm::{RingShmChild, RingShmReader, RingShmWriter, SLOT_PAYLOAD, SlotKind};
use vike_utility::errors::{CarriedRefusal, Declared};

use super::protocol::{
    self, BrokerCall, FromChild, Hook, Open, Opened, STATE_REFRESH, ToChild, ViewBroker,
};

/// How long the child spins on the shared ring after its reply before it sleeps: long enough to catch the next
/// conflated book or quote without a wake-up, short enough to give the CPU back between bars.
pub(super) const CHILD_SPIN: Duration = Duration::from_micros(20);

/// Serve one mount over `input` / `output` until the tradehub closes the pipe (`Ok`).
///
/// `identity` is this process's build, the pipe's first frame, which the tradehub's must match
/// ([`child_pipe::check_build`]): the binary's `vike_buildinfo::summary`, handed in by the composition root.
/// `ring` is the shared ring the tradehub handed this child, attached (`vike_ring_shm::RingShmChild::attach`): after the
/// open each event comes by it and each reply goes by it (`Opened::ring` says so), a message too long for a slot by
/// the socket in its place, every state by the socket; its `Close` slot ends the serve as the pipe's end does. `None`
/// serves every message over the pipe.
/// `build` makes the strategy from the `Open` (its params text and mount facts), with the file's
/// effective-params line when it has one (`Opened::echo`); its `Err` is answered as
/// [`FromChild::Refused`] in its words, its id kept. The strategy's `save_state` is the bytes it encodes
/// (`vike_model::StrategyState`; a strategy file's own, which its host never decodes), sent and compared
/// as they are. A hook that panics unwinds out of this function: the process dies, which the tradehub
/// reads as a crash and restarts.
///
/// # Errors
/// The pipe failed, the tradehub is another build ([`child_pipe::check_build`]), or it sent what this
/// protocol does not allow (a frame that is not a message, a second `Open`, a view that does not fit what
/// this side holds), or a ring slot it refuses (`vike_ring_shm::RingShmFault`).
pub fn serve<S, R, W>(
    mut input: R,
    mut output: W,
    identity: &str,
    ring: Option<RingShmChild>,
    build: impl FnOnce(&Open) -> Result<(S, Option<Vec<(String, String)>>), CarriedRefusal>,
) -> io::Result<()>
where
    S: Strategy<ViewBroker>,
    R: Read,
    W: Write,
{
    child_pipe::send_build(&mut output, identity)?;
    child_pipe::check_build(&mut input, identity, "the tradehub")?;
    let open = match child_pipe::read_message::<_, ToChild>(&mut input)? {
        ToChild::Open(open) => *open,
        ToChild::Event(_) => return Err(refuse("an event before the open")),
    };
    let (mut strategy, echo) = match build(&open) {
        Ok(built) => built,
        Err(refusal) => {
            let id = refusal.declared_id().map(str::to_owned);
            let refused = FromChild::Refused { reason: refusal.to_string(), id };
            return child_pipe::write_message(&mut output, &refused);
        }
    };
    if let Some(state) = &open.state
        && let Err(refusal) = strategy.load_state(state)
    {
        warn_state_refused(&open.file, &refusal);
    }
    let mut said = (strategy.save_state(), strategy.params());
    let opened = Opened {
        symbols: strategy.symbols(),
        inputs: strategy.inputs(),
        warmup: strategy.warmup(),
        state: said.0.clone(),
        params: said.1.clone().map(Box::new),
        echo,
        hears_bar_steps: strategy.hears_bar_steps(),
        hears_order_events: strategy.hears_order_events(),
        hears: strategy.hears().bits(),
        ring: ring.is_some(),
    };
    // One broker for the child's life: its id counter goes on across hooks, from the mount's floor.
    let mut broker = ViewBroker::for_mount(open.facts.symbol, &opened.inputs);
    child_pipe::write_message(&mut output, &FromChild::Opened(Box::new(opened)))?;
    broker.resume_ids_above(open.order_ids_floor);
    let mut ring = ring.map(ChildRing::of);
    let mut said_at = Instant::now();
    // A child opened in place of a dead one hears the CURRENT status first, once (`Open::retell`).
    let mut retell = open.retell;
    loop {
        let next = match &mut ring {
            None => match protocol::read_to_child(&mut input) {
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                read => read.map(Some),
            },
            Some(ring) => ring.next(&mut input),
        };
        let event = match next {
            Ok(Some(ToChild::Event(event))) => *event,
            Ok(Some(ToChild::Open(_))) => return Err(refuse("a second open")),
            Ok(None) => return Ok(()),
            Err(e) => return Err(e),
        };
        let (sequence, viewed) = (event.sequence, event.view.is_some());
        let hook = broker.receive(event).map_err(|why| refuse(&why))?;
        // With the view it came with, before its hook, its calls riding this event's reply; never the history
        // and never twice: every route but the one a hook that is itself a status tells.
        if retell && viewed {
            retell = false;
            let told = match &hook {
                Hook::TradingStatus(pipe) => Some(pipe.status.route()),
                _ => None,
            };
            for status in broker.route_statuses() {
                if Some(status.route()) != told {
                    strategy.on_trading_status(&mut broker, &status);
                }
            }
        }
        // An order-cadence hook (a fill, an order's end, a re-tune, a state) is when a state moves.
        let retuned = hook.is_lossless();
        run_hook(&mut strategy, &mut broker, hook, &open.file);
        let calls = std::mem::take(&mut broker.calls);
        match &mut ring {
            None => protocol::write_reply(&mut output, sequence, calls)?,
            Some(ring) => ring.reply(&mut output, sequence, calls)?,
        }
        // AFTER the reply, so a state never stands between a hook and its orders.
        if retuned || said_at.elapsed() >= STATE_REFRESH {
            said_at = Instant::now();
            // The state's bytes are compared: an unchanged state costs one copy and no decode.
            let now = (strategy.save_state(), strategy.params());
            if now != said {
                said = now;
                let (state, params) = (said.0.clone(), said.1.clone().map(Box::new));
                child_pipe::write_message(&mut output, &FromChild::State { state, params })?;
            }
        }
    }
}

fn refuse(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("the tradehub sent {why}"))
}

/// The child's half of the shared ring: events in, replies out, with the socket for what a slot cannot hold.
struct ChildRing {
    events: RingShmReader,
    replies: RingShmWriter,
    /// The slot's payload, copied out: room for a whole one, so it never grows.
    buf: Vec<u8>,
}

impl ChildRing {
    fn of(ring: RingShmChild) -> ChildRing {
        let (events, replies) = ring.split();
        ChildRing { events, replies, buf: Vec::with_capacity(SLOT_PAYLOAD) }
    }

    /// The tradehub's next message: a slot's body, or for an `OnSocket` slot the one frame it writes on the socket
    /// after it (read here as it is written: a frame over the socket's buffer waits for this read); `None` at its
    /// `Close`. The child waits with no deadline: the tradehub's death reaches it as its parent-death signal.
    fn next(&mut self, input: &mut impl Read) -> io::Result<Option<ToChild>> {
        let wait = vike_ring_shm::Wait { spin: CHILD_SPIN, deadline: None };
        match self.events.recv(&mut self.buf, &wait) {
            Ok(vike_ring_shm::Recv::Message) => protocol::decode_to_child(&self.buf).map(Some),
            Ok(vike_ring_shm::Recv::OnSocket) => protocol::read_to_child(input).map(Some),
            Ok(vike_ring_shm::Recv::Close) => Ok(None),
            // A wait with no deadline and no waker ends with neither.
            Ok(vike_ring_shm::Recv::Timeout | vike_ring_shm::Recv::Poked) => {
                Err(refuse("a ring wait that ended with nothing"))
            }
            Err(fault) => Err(refuse(&format!("a ring slot this child refuses: {fault}"))),
        }
    }

    /// The reply to hook `sequence`: its body in a slot, or (a reply longer than a slot) its frame on the socket FIRST,
    /// then an `OnSocket` slot in its place, so the ring stays the one ordered channel. Frame first is safe this way
    /// only: the tradehub's reader drains the socket whatever its supervisor waits on (an event goes slot first).
    fn reply(
        &mut self,
        output: &mut impl Write,
        sequence: u64,
        calls: Vec<BrokerCall>,
    ) -> io::Result<()> {
        let frame = protocol::reply_frame(sequence, calls)?;
        let sent = if frame.len() - 4 <= SLOT_PAYLOAD {
            self.replies.send(SlotKind::Message, &frame[4..])
        } else {
            frame::write_frame_reserved(output, frame)?;
            self.replies.send(SlotKind::OnSocket, &[])
        };
        // Full only when the tradehub took nothing it was sent: its bug, not this child's.
        sent.map_err(|fault| refuse(&format!("a ring this child cannot write: {fault}")))
    }
}

/// Report that the strategy of `file` refused the state it was handed (`Strategy::load_state`'s `Err`), in its
/// words: it runs from the state it had. Its stderr line, which the tradehub logs under the mount's id
/// (`supervisor.rs`). The pipe carries no answer back: what a refusal does on the tradehub is a later word (W2).
fn warn_state_refused(file: &str, refusal: &vike_model::StrategyStateRefusal) {
    tracing::warn!(file, reason = %refusal, "the strategy refused its saved state: it keeps its own");
}

/// Make the one hook call `hook` names, on the strategy of `file` (the child's).
pub(super) fn run_hook<S: Strategy<ViewBroker>>(
    s: &mut S,
    b: &mut ViewBroker,
    hook: Hook,
    file: &str,
) {
    match hook {
        Hook::Start => s.on_start(b),
        Hook::Stop => s.on_stop(b),
        Hook::Bar(bar) => s.on_bar(b, &bar),
        Hook::TickQuote(q) => s.on_tick_quote(b, &q),
        Hook::TickTrade(t) => s.on_tick_trade(b, &t),
        Hook::OrderBook(book) => s.on_l2_book(b, &book),
        Hook::Fill(fill) => s.on_fill(b, &fill),
        Hook::FeedStatus(status) => s.on_feed_status(b, status),
        Hook::TradingStatus(pipe) => s.on_trading_status(b, &pipe.status),
        Hook::Mark(mark) => s.on_tick_mark(b, &mark),
        Hook::ReferenceQuote { venue, quote } => s.on_tick_quote_reference(b, venue, &quote),
        Hook::Flow(flow) => s.on_flow_toxicity(b, flow),
        Hook::OrderEvent(event) => s.on_order_event(b, &event),
        Hook::OrderResized { order, asked, sent } => s.on_order_resized(b, order, asked, sent),
        Hook::ParamsUpdated(params) => s.on_strategy_params(b, &params),
        Hook::LoadState(state) => {
            if let Err(refusal) = s.load_state(&state) {
                warn_state_refused(file, &refusal);
            }
        }
        Hook::BarStep(step) => {
            let bars: Vec<Option<&vike_marketdata::Bar>> =
                step.bars.iter().map(Option::as_ref).collect();
            let ids = |ids: &[u32]| {
                ids.iter().map(|&s| vike_model::SymbolId::from_u32(s)).collect::<Vec<_>>()
            };
            let (joined, left) = (ids(&step.joined), ids(&step.left));
            let lent = vike_model::BarStep {
                timestamp: step.timestamp,
                bars: &bars,
                joined: &joined,
                left: &left,
            };
            s.on_bar_step(b, &lent);
        }
        Hook::BarWarm(bar) => {
            s.on_bar(b, &bar);
            deny_warm_calls(s, b);
        }
    }
}

/// A WARM bar's orders (decision 0195's item 9), refused here as the core refuses an in-process strategy's (`vike_core`'s
/// `CoreThread::deny_warm_orders`): each id a placing call minted for an order (a place, a deny, a group's legs; a
/// rebalance names no order) heard `Denied` with the denial `warming-up` by a strategy that hears its orders' ends, the
/// rounds again while those hooks place, at most [`vike_core::WARM_DENIAL_ROUNDS`], what the last leaves unheard with
/// one WARN. Every call stays in `b.calls`, so the reply carries each id the child minted: the supervisor spends them
/// and applies none (`supervisor.rs`'s `Supervisor::serve`).
fn deny_warm_calls<S: Strategy<ViewBroker>>(s: &mut S, b: &mut ViewBroker) {
    use vike_model::{OrderEvent, OrderEventKind, RefusalOrderDenial, StrategyHears};
    let hears = s.hears_order_events() && s.hears().any(StrategyHears::ORDER_ENDS);
    let error = vike_errors::NestedError::new(RefusalOrderDenial::WarmingUp.error_code());
    let mut heard = 0;
    for round in 0..=vike_core::WARM_DENIAL_ROUNDS {
        let ids: Vec<vike_model::OrderStrategyId> = (b.calls[heard..].iter())
            .filter(|call| !matches!(call, BrokerCall::Rebalance { .. }))
            .flat_map(BrokerCall::placed_ids)
            .collect();
        heard = b.calls.len();
        if ids.is_empty() {
            break;
        }
        if round == vike_core::WARM_DENIAL_ROUNDS {
            tracing::warn!(
                dropped = ids.len(),
                "WARM START: orders placed past the last round of denials are dropped unheard"
            );
            break;
        }
        if !hears {
            break;
        }
        for id in ids {
            let kind = OrderEventKind::Denied { error, denial: RefusalOrderDenial::WarmingUp };
            let event =
                OrderEvent { order_strategy_id: Some(id), rebalance_strategy_id: None, kind };
            s.on_order_event(b, &event);
        }
    }
}
