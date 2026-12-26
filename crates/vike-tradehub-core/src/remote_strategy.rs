//! A Rust strategy FILE mounted live: it runs in its own sandboxed process, and the core holds a proxy
//! (plan 2b §4; decision 0273 items 3-5, with the owner's 2026-11-12 answer Q2: the tradehub spawns the
//! child itself, over a pipe, no strategyhub between them).
//!
//! The mount is an ordinary `vike_core::Mount` whose strategy is a [`RemoteStrategy`], which a root holds sealed
//! ([`StrategySandboxed`]) and mounts only with its gate (`crate::StrategyHosted::into_build`). So its order ids'
//! filing, its order client ids, its ownership, its loss budget, its `[risk]` ceilings, the account tier and
//! HALT stay where they are: the core keeps the mount, and only the strategy's CODE is elsewhere. The one thing
//! the child does for the core is MINT each order's id (decision 0313: a placing verb answers it at the call),
//! above the mount's floor, which the core's replay lines its own counter up with (`protocol`'s module doc).
//!
//! - **The fold never waits on a strategy.** Each hook the core calls on the proxy copies the broker's read
//!   side (a few scalars and `Arc` bumps: [`protocol::ViewRow::of`] over the core's own `LiveBroker`) and
//!   pushes one event onto the mount's bounded queue. The mount's SUPERVISOR thread (`supervisor.rs`) owns the
//!   child: it sends the event, waits for the reply up to [`HOOK_DEADLINE`], and hands the reply's intents to
//!   the core as `vike_execution::Ingest::MountReply`, which the core applies as the mount's own orders through
//!   its one drain (every gate).
//! - **One event in flight per mount.** Quote, book, mark, reference-quote and flow events conflate (the
//!   newest per stream; a declared mount's books per leg) while one is in flight; bars, trades, fills,
//!   order events, params and feed status queue in order, up to [`QUEUE_CAP`].
//! - **No id is the child's and the core's both** (decision 0313 as amended 2026-12-21). While any event of the mount
//!   is in flight (a `load_state` too), the mount's gate is shut (`vike_core::MintGate`, born with the proxy and
//!   carried inside the mount's strategy handle, `vike_core::StrategyMounted`, so no root mounts the proxy without it)
//!   and no core turn mints an id for the mount: a rebalance's child waits, and takes the id above the reply's in that reply's apply. The gate opens
//!   once the reply's ids are spent at the core, or the reply placed nothing, or the child is gone (a hang past
//!   [`HOOK_DEADLINE`], a refused reply: its restart). A core turn records each id it mints before it uses it
//!   (`vike_core::MintGate::record`), so a turn that panics leaves the floor above its ids.
//! - **The in-process order holds.** The next event is sent only once the core APPLIED the last reply
//!   (`vike_core::MountReplyIntents::applied`), and what that application delivers to the mount (the drain's
//!   `Denied`, a fill) goes to the head of the queue, so the strategy hears every consequence of its
//!   orders before any hook that reached the core while its reply travelled, as it would in-process. A
//!   waiting rebalance's turn in that apply comes after the consequences are told (the tell
//!   `vike_core::MountReplyIntents::write` answers), so what it delivers queues behind those hooks, as a
//!   boundary pass's would: a rebalance's end is never heard ahead of its child's fill. What
//!   cannot hold without the fold waiting: such a hook's broker view is the one the core read when it
//!   folded the hook, before that reply was applied.
//! - **`warmup`, `inputs`, `symbols`** are answered at mount from the child's `Opened`, and `save_state` /
//!   `params` from the last state the child sent (`protocol::STATE_REFRESH`); `load_state` is forwarded.
//!
//! # A failure stops taking that strategy's orders and CANCELS NOTHING (owner, 10-20)
//!
//! The core's own protections keep running (core-held stops, the risk clock, the margin call, HALT), and
//! the strategy's resting orders rest.
//!
//! | failure | what happens |
//! |---|---|
//! | crash, abort, `exit`, OOM, EOF on the pipe | [`RemoteStatus::Restarting`] `(n/5): <exit, stderr tail>`; a fresh child opens with the last cached state and the mount's id floor (`protocol::Open::order_ids_floor`: above every id the core used and every id a reply named, applied or not), so it never mints an id twice; a strategy that keeps its ids in its saved state finds its resting orders by them, one that saved none places new ones, and the core refuses neither (decision 0313, the owner's В1 (a)); then it hears the order ends queued while it was down |
//! | hang: no reply within [`HOOK_DEADLINE`], counted from the event's send; or the event not read whole by then (`hang: the strategy did not take its <hook> event whole within <ms> ms`: a child that reads nothing holds only the supervisor's writer thread, `supervisor.rs`'s `Writer`) | SIGKILL, then as above; the reason names the hook; the mount's gate opens before the restart's wait, so a core mint that waited on the reply goes on |
//! | garbage: a shared-ring fault (`garbage: ring: <fault>`: a counter out of its bounds, a slot whose position, kind or length does not hold, a full ring, wake-ups past the cap, `vike_ring_shm::RingShmFault`), an undecodable frame, a frame declared over the sandbox's cap (`protocol.rs`'s `CHILD_MAX_FRAME_LEN`, 16 MiB: never allocated, a fixed frame as a msgpack one), more frames than the inbox holds while the core applies a reply (`supervisor.rs`'s `INBOX_FRAMES_MAX`, 8, or two frame caps of bytes), a wrong `seq`, an intent naming a symbol the mount does not trade, an order id the mount has used (`order id N is not new for this mount`; the core's replay refuses one the core minted while the reply travelled the same way, and a group whose first id and legs disagree, before it mints, `protocol::apply_reply`), an order id past the next an honest child mints (`order id N skips ids`: it mints from the event's floor in a row; that call and the rest are dropped unspent, `supervisor.rs`'s `cut_past_floor`, so one reply moves the counter by its own orders at most), a reply to a `load_state` that carries any call (a restore only restores state: the SDK's `load_state` is handed no broker, so only a forged frame places there) | SIGKILL, NONE of that reply's intents applied, then as above; its ids are SPENT at the core first, acked, once the core's lane is there (`supervisor.rs`'s `spend_at_core`, `vike_core::LiveBroker::spend_order_ids_through`), so no id the core mints for the mount on its own (a rebalance's child) is one of them; then each NEW order the reply placed (above its event's floor; a `load_state`'s, above the core's counter as that spend found it, since the core raises the counter to the ids it restored after that call) is heard `Rejected` under its id as never sent (decision 0273), ahead of every later hook, by a strategy that hears order events: `vike_model::RefusalOrder::NotSent`, or [`RefusalTradehubCoreSandbox::PlacedOnLoadState`] for a `load_state`'s; [`RefusalTradehubCoreSandbox::IdTaken`], for an id at or below the core's last id as that spend found it, is a guard no path reaches (the gate shut for every event, its turns' ids recorded before use), so no order of the strategy's ends unheard and no answer names a core order; garbage before the host attached the core's lane waits for the lane to spend (`supervisor.rs`'s `await_lane`), so that child is killed only once the lane comes and sits idle until then, which is harmless: it holds no key, runs sandboxed, is sent no event meanwhile, and what it writes stops at the inbox's cap (`supervisor.rs`'s `flooded`) |
//! | a reply before the host attached the core's lane ([`RemoteHandle::attach`]) | HELD for it until it comes or the mount ends, its event still in flight (nothing sent to the child, the mount's gate shut); once it came the queued market events are dropped (the lossless ones kept, in order), then the reply is applied if it waited no longer than `RemoteSpec::held_reply_max_age` (the box's live moment timeout), else each order it placed is heard `Rejected` under its id (decision 0273: never re-sent from a stale view), only once the core acked its ids' spend (as garbage's are, with the same guard); a mount that ends first answers nothing; one line per hold |
//! | a full queue ([`QUEUE_CAP`]) | SIGKILL, the market events over the cap dropped and counted (never an order's end), then as above |
//! | [`CRASH_LIMIT`] crashes in [`CRASH_WINDOW`] | [`RemoteStatus::Stopped`] `crash loop: <last reason>`; events are dropped until an operator restarts the mount |
//! | a state whose bytes are not msgpack (checked once, as a changed state arrives) | [`RemoteStatus::Stopped`] `the strategy's save_state is not valid msgpack: <why>` at once, no restart (a restart would be handed the same bytes); at the first open, the mount does not run |
//! | the first open fails (refused, no answer, no process) | [`StrategySandboxed::open`] answers the reason: that mount does not run, the others do |
//!
//! The host reads the mount's status, the crashes counted at the last one and why the child last died
//! ([`RemoteHandle::status`], [`RemoteHandle::crashes`], [`RemoteHandle::last_reason`]); the tradehub publishes them
//! on the mount's row (`MountViewWire::sandbox`) and tells a stop or a run of restarts to its alert rules
//! (decision 0281).
//!
//! # Where the child comes from
//!
//! A [`Launcher`] starts it, from the supervisor thread (a child's parent-death signal follows the THREAD
//! that spawned it). In production that is [`SandboxCommand::multicall`]: this same binary's
//! `strategy-sandbox live <builds> <artifact>` verb, started by `vike_sandbox::spawn_strategy_process` (stdin and
//! stdout the protocol, stderr the reason), which jails itself before it loads the artifact and serves the
//! mount with [`serve`]. No hub process ever loads a strategy file. Only Linux runs one: elsewhere the
//! child refuses its jail by name, and the open says so. With a shared ring ([`RING_BY_DEFAULT`]) it is started
//! sharing one instead (a socket for the protocol, the ring's memfd as its stdout), and its hooks cross the ring
//! (`supervisor.rs`'s module doc).

pub mod protocol;
mod proxy;
mod serve;
mod supervisor;

pub use proxy::{
    NoteTradehubCoreSandbox, NoteTradehubCoreSandboxId, RefusalTradehubCoreSandbox,
    RefusalTradehubCoreSandboxId, RemoteHandle, RemoteSpec, RemoteStatus, RemoteStrategy,
    SandboxDeath, StrategySandboxed,
};
pub use serve::serve;
#[cfg(feature = "test-support")]
pub use supervisor::use_shared_ring;
pub use supervisor::{
    CRASH_LIMIT, CRASH_WINDOW, ChildExit, HOOK_DEADLINE, Launched, Launcher, OPEN_DEADLINE,
    QUEUE_CAP, RING_BY_DEFAULT, SandboxChild, SandboxCommand,
};

#[cfg(test)]
#[path = "remote_strategy_tests.rs"]
mod remote_strategy_tests;
