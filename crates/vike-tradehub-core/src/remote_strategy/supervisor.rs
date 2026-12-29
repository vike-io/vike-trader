//! The supervisor of one sandboxed mount: ONE thread that owns the child for its whole life (the kernel
//! sends a child's `PR_SET_PDEATHSIG` when the THREAD that forked it ends, so the child is started here and
//! nowhere else), sends it one event at a time, waits for the reply up to [`HOOK_DEADLINE`], hands the reply
//! to the core, and restarts the child by the module root's failure table.
//!
//! Three helper threads per child, each ending with it: the READER (frames in, decoded, into the shared
//! inbox under the child's generation, at most [`INBOX_FRAMES_MAX`] of them untaken), the WRITER (every frame out, one
//! job at a time, [`Writer`]: the supervisor never writes the pipe itself, so a child that reads nothing holds that
//! thread, and the hook's deadline bounds the send as it bounds the reply) and the TAIL (the child's stderr, the last [`REASON_TAIL`] bytes
//! kept for the reason a crash is reported in, and each line logged under the mount's id: the child's
//! log, the strategy file's own warnings included, has no other way out of the jail).
//!
//! **The shared ring** (`vike_ring_shm`, [`RING_BY_DEFAULT`]). Where a region can be made, the child is started SHARING
//! it (`vike_sandbox::region::spawn_strategy_process_sharing`: the protocol both ways on a socket on its fd 0, the ring's
//! memfd on its fd 1), and once it answers `Opened { ring: true }` each event goes by the ring and each reply comes by
//! it ([`HostRing`]): no `read`, no `write`, and no reader-thread hop. The socket keeps the build check, the open, every
//! state (the reader caches it as it comes), a message too long for a slot (an event: its `OnSocket` slot first, then
//! its frame, which the child reads as it is written; a reply: its frame first, then the slot, the reader draining the
//! socket meanwhile) and the child's death (its end of stream, which the reader turns into a poke of the
//! ring's wait, so a reply published before the death is applied first). A ring fault is the failure table's garbage
//! row, `garbage: ring: <fault>`. A child that did not attach, or a spawn with no region, speaks the pipe as before.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use vike_hub_protocol::{child_pipe, frame};
use vike_marketdata::Bar;
use vike_model::{OrderEvent, OrderEventKind, OrderStrategyId, OrderStrategyIds};
use vike_ring_shm::{
    Recv, RingShmHost, RingShmReader, RingShmWake, RingShmWriter, SLOT_PAYLOAD, SlotKind, Wait,
};
use vike_utility::errors::CarriedRefusal;

use super::protocol::{
    self, BrokerCall, Event, FromChild, Open, Opened, PerpMetricDelta, SeriesDelta, ToChild, View,
    ViewRow,
};
use super::proxy::{
    FoldView, Inbound, NoteTradehubCoreSandbox, Outbox, Pending, RefusalTradehubCoreSandbox,
    RemoteSpec, RemoteStatus, Replayed, SandboxDeath, Shared, TARGET,
};

/// How long a hook may take in the child before it is killed as hung (plan 2b §4: live 1 s).
pub const HOOK_DEADLINE: Duration = Duration::from_secs(1);
/// Whether a production child ([`SandboxCommand::start`]) is started with a shared ring for its hooks (the module
/// doc): on where the kernel makes one; off, every hook crosses the pipe, which stays whole as the fallback (one line
/// to turn the ring off is the kill switch). A `const`, as the backtest's `bulk::SHARED_BY_DEFAULT` is: no setting.
pub const RING_BY_DEFAULT: bool = true;
/// How long the supervisor spins on the ring for a reply before it sleeps: the child's wake-up, its hook and its encode.
/// Bounded per event, so a child cannot lengthen it.
pub(super) const HOST_SPIN: Duration = Duration::from_micros(50);
/// How long the child may take to answer `Open` (jail, load, build the strategy).
pub const OPEN_DEADLINE: Duration = Duration::from_secs(10);
/// How many crashes in [`CRASH_WINDOW`] stop the mount.
pub const CRASH_LIMIT: usize = 5;
/// The window [`CRASH_LIMIT`] counts crashes in.
pub const CRASH_WINDOW: Duration = Duration::from_secs(600);
/// How many events may wait for the child before it is restarted as stuck.
pub const QUEUE_CAP: usize = 4096;
/// The most deliveries of the reader the supervisor may leave untaken in the inbox (`Outbox::inbox`), and with
/// [`INBOX_BYTES_MAX`] the most bytes of them: past either the child is garbage and its reader stops reading. The
/// supervisor takes them while it waits for a reply, but not while the core applies one (`Supervisor::hand_to_core`),
/// and a child writes at most two frames a hook (its `Reply` with its orders, then a changed `State`: `serve`'s rule),
/// so 8 is four hooks' worth.
pub(super) const INBOX_FRAMES_MAX: usize = 8;
/// The most bytes of frames the inbox holds ([`INBOX_FRAMES_MAX`]): a hook's two frames, each at
/// [`protocol::CHILD_MAX_FRAME_LEN`].
pub(super) const INBOX_BYTES_MAX: usize = 2 * protocol::CHILD_MAX_FRAME_LEN as usize;
/// How much of the child's fd 1 and 2 a crash's reason keeps (the end of it).
const REASON_TAIL: usize = 2048;
/// How many of the child's stderr lines reach the daemon's log in a [`LOG_WINDOW`]; the rest are
/// counted and the count said once the window ends, so a user file printing per tick cannot flood the
/// box's journal.
const LOG_LINES_PER_WINDOW: u32 = 60;
/// The window [`LOG_LINES_PER_WINDOW`] counts in.
const LOG_WINDOW: Duration = Duration::from_secs(60);
/// The longest child stderr line logged whole; a longer one is logged in pieces this long.
const LOG_LINE_CAP: usize = 4096;
/// The wait before restart `n` (1-based) after a crash: at once, then 1, 2, 4 s (decision 0273).
const BACKOFF: [Duration; 4] =
    [Duration::ZERO, Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)];

/// A started child: the process, and the two ends of the protocol.
pub struct Launched {
    pub child: Box<dyn SandboxChild>,
    pub to_child: Box<dyn Write + Send>,
    pub from_child: Box<dyn Read + Send>,
    /// The child's stderr, when the launcher captures it.
    pub reasons: Option<Box<dyn Read + Send>>,
    /// The shared ring the child was handed (the module doc), used once it answers `Opened { ring: true }`; `None`
    /// speaks the pipe.
    pub ring: Option<RingShmHost>,
}

/// The process half of a started child.
pub trait SandboxChild: Send {
    /// SIGKILL it (a no-op once it is dead).
    fn kill(&mut self);
    /// Wait for it to end, and say how it ended ([`ChildExit`]: "exit code 3", "killed by signal 9").
    fn wait(&mut self) -> ChildExit;
}

/// How a child ended, as [`SandboxChild::wait`] read it: an exit code, a signal, or words (anything else, a wait
/// that failed, a child that is no process). Its `Display` is the words a reason carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildExit {
    Code(i32),
    Signal(i32),
    Said(String),
}

impl std::fmt::Display for ChildExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChildExit::Code(code) => write!(f, "exit code {code}"),
            ChildExit::Signal(signal) => write!(f, "killed by signal {signal}"),
            ChildExit::Said(words) => f.write_str(words),
        }
    }
}

/// Starts one child: called once per open and once per restart, on the supervisor thread.
pub type Launcher = Box<dyn FnMut() -> io::Result<Launched> + Send>;

/// The production child: `program args`, started by `vike_sandbox::spawn_strategy_process` (an empty
/// environment, working directory `/`; stdin and stdout the protocol, stderr the reason).
#[derive(Debug, Clone)]
pub struct SandboxCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl SandboxCommand {
    /// This binary's `strategy-sandbox live <builds> <artifact>` verb: `artifact` is the builder's answer
    /// RELATIVE to `builds` (`sdk-N/<folder>/<sha>.so`), which the child opens beneath `builds` with no
    /// link followed (`crates/vike-strategy-sandbox/src/lib.rs`'s module doc, "The artifact grant").
    ///
    /// # Errors
    /// The path of this binary cannot be read.
    pub fn multicall(builds: &Path, artifact: &Path) -> io::Result<SandboxCommand> {
        Ok(SandboxCommand {
            program: std::env::current_exe()?,
            args: vec![
                "strategy-sandbox".into(),
                "live".into(),
                builds.as_os_str().to_owned(),
                artifact.as_os_str().to_owned(),
            ],
        })
    }

    /// The launcher that starts this command.
    pub fn launcher(self) -> Launcher {
        Box::new(move || self.start().map(|(launched, _)| launched))
    }

    /// Start the child the one way a strategy process is started (`vike_sandbox::spawn_strategy_process`:
    /// an empty environment, working directory `/`, three pipes), or, with a shared ring (`ring_region`), the
    /// sharing way (`vike_sandbox::region::spawn_strategy_process_sharing`: a socket on fd 0, the ring on fd 1); with
    /// its process id (a test kills it by that). Off Linux the child refuses its jail by name, which the open reports.
    ///
    /// # Errors
    /// The spawn's own (or the socket's copy's).
    pub fn start(&self) -> io::Result<(Launched, u32)> {
        #[cfg(target_os = "linux")]
        if let Some(ring) = ring_region() {
            let (mut child, socket) = vike_sandbox::region::spawn_strategy_process_sharing(
                &self.program,
                &self.args,
                ring.file(),
            )?;
            let (pid, reasons) = (child.id(), child.stderr.take());
            let launched = Launched {
                to_child: Box::new(socket.try_clone()?),
                from_child: Box::new(socket),
                reasons: reasons.map(|r| Box::new(r) as Box<dyn Read + Send>),
                child: Box::new(ProcessChild(child)),
                ring: Some(ring),
            };
            return Ok((launched, pid));
        }
        let mut child = vike_sandbox::spawn_strategy_process(&self.program, &self.args)?;
        let piped = |what: &str| io::Error::other(format!("the child's {what} was not piped"));
        let to_child = child.stdin.take().ok_or_else(|| piped("stdin"))?;
        let from_child = child.stdout.take().ok_or_else(|| piped("stdout"))?;
        let (pid, reasons) = (child.id(), child.stderr.take());
        let launched = Launched {
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: reasons.map(|r| Box::new(r) as Box<dyn Read + Send>),
            child: Box::new(ProcessChild(child)),
            ring: None,
        };
        Ok((launched, pid))
    }
}

/// A fresh shared ring for the next child, when [`RING_BY_DEFAULT`] and the kernel makes one (a fresh region per child,
/// restarts included: nothing stale survives a crash). A refusal (an old kernel, a syscall filter) is said once per
/// process and the child takes the pipe.
#[cfg(target_os = "linux")]
fn ring_region() -> Option<RingShmHost> {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    #[cfg(feature = "test-support")]
    match FORCED.load(std::sync::atomic::Ordering::Relaxed) {
        1 => return None,
        2 => return RingShmHost::create().ok(),
        _ => {}
    }
    if !RING_BY_DEFAULT {
        return None;
    }
    RingShmHost::create()
        .inspect_err(|e| {
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!(target: TARGET, error = %e,
                    "sandboxed strategies: no shared ring can be made here; every hook crosses the pipe");
            }
        })
        .ok()
}

#[cfg(feature = "test-support")]
static FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Start every production child from now on with a shared ring (`true`) or the pipe (`false`), whatever
/// [`RING_BY_DEFAULT`] says: what a measurement interleaves in ONE build. `test-support` only.
#[cfg(feature = "test-support")]
pub fn use_shared_ring(ring: bool) {
    FORCED.store(if ring { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

struct ProcessChild(std::process::Child);

impl SandboxChild for ProcessChild {
    fn kill(&mut self) {
        let _ = self.0.kill();
    }
    fn wait(&mut self) -> ChildExit {
        match self.0.wait() {
            Ok(status) => child_exit(status),
            Err(e) => ChildExit::Said(format!("could not be waited for: {e}")),
        }
    }
}

#[cfg(unix)]
fn child_exit(status: std::process::ExitStatus) -> ChildExit {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => ChildExit::Code(code),
        (None, Some(sig)) => ChildExit::Signal(sig),
        (None, None) => ChildExit::Said(status.to_string()),
    }
}

#[cfg(not(unix))]
fn child_exit(status: std::process::ExitStatus) -> ChildExit {
    ChildExit::Said(status.to_string())
}

/// Start the supervisor thread and wait for the first open's answer (a child's refusal with its id kept).
pub(super) fn start(
    shared: Arc<Shared>,
    spec: RemoteSpec,
    launcher: Launcher,
) -> Result<Opened, CarriedRefusal> {
    let (tx, rx) = mpsc::channel();
    let name = format!("vt-remote-{}", shared.mount_id);
    std::thread::Builder::new()
        .name(name)
        .spawn(move || Supervisor::new(shared, spec, launcher).run(tx))
        .map_err(|e| format!("the supervisor thread did not start: {e}"))?;
    rx.recv().unwrap_or_else(|_| Err("the supervisor ended before the strategy opened".into()))
}

/// The child the supervisor runs now.
struct Live {
    child: Box<dyn SandboxChild>,
    /// Its pipe's writer, which holds the pipe.
    writer: Writer,
    generation: u64,
    tail: Arc<Mutex<VecDeque<u8>>>,
    /// What this child was sent: only what it does not hold is sent again.
    sent: Sent,
    /// Its shared ring, once it said it attached one (`Opened::ring`); `None` speaks the pipe.
    ring: Option<HostRing>,
}

/// The supervisor's half of a child's shared ring (the module doc): the event writer, the reply reader, and the reply's
/// buffer.
struct HostRing {
    events: RingShmWriter,
    replies: RingShmReader,
    /// A reply's payload, copied out: room for a whole slot, so it never grows and nothing is allocated from a number
    /// the child wrote.
    buf: Vec<u8>,
}

impl HostRing {
    /// Send hook `hook`'s event `frame` (`protocol::event_frame`'s): its body in a slot, or (one longer than a slot) an
    /// `OnSocket` slot FIRST, then its frame on the socket by the writer, so the ring stays the one ordered channel (the
    /// first event after an open carries the whole history). The slot goes first because the child reads the socket
    /// only once it saw it: a frame written first fills the socket's buffer and waits for a read that never comes (the CI box,
    /// 2026-12-23: a fresh child's first view, 25,176 closed trades in about 2 MB, and no hook of the mount since).
    fn send(
        &mut self,
        writer: &mut Writer,
        hook: &'static str,
        frame: Vec<u8>,
        deadline: Instant,
    ) -> Result<(), Crash> {
        let garbage = |fault| Crash::Said(format!("garbage: ring: {fault}"));
        if frame.len() - 4 <= SLOT_PAYLOAD {
            return self.events.send(SlotKind::Message, &frame[4..]).map_err(garbage);
        }
        self.events.send(SlotKind::OnSocket, &[]).map_err(garbage)?;
        writer.send(hook, framed(frame), deadline)
    }
}

/// One job of a child's WRITER (the module doc): bytes written whole on its pipe (with a shared ring, its socket).
type Job = Box<dyn FnOnce(&mut Box<dyn Write + Send>) -> io::Result<()> + Send>;

/// The job that writes `frame`, built with its four length bytes reserved (`protocol::event_frame`).
fn framed(frame: Vec<u8>) -> Job {
    Box::new(move |to_child: &mut Box<dyn Write + Send>| {
        frame::write_frame_reserved(to_child, frame)
    })
}

/// The supervisor's end of a child's WRITER (the module doc): its thread writes one job at a time and says each one's
/// end, and the supervisor hands it the next only once the last ended. So a child that reads nothing holds that thread
/// and one job's bytes, never the supervisor, which judges the send by the deadline it judges the reply by.
struct Writer {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<io::Result<()>>,
    /// The hook (or the open) whose job the thread holds, until `done` says its end.
    busy: Option<&'static str>,
}

impl Writer {
    /// Start the writer of `to_child`. Its thread ends with its channel ([`Live::end`]) or at a write that fails (a killed
    /// child's end of the pipe gone), and drops the pipe then.
    fn spawn(mut to_child: Box<dyn Write + Send>) -> Writer {
        let (jobs, todo) = mpsc::channel::<Job>();
        let (said, done) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("vt-remote-write".into()).spawn(move || {
            for job in todo {
                let wrote = job(&mut to_child);
                let broke = wrote.is_err();
                if said.send(wrote).is_err() || broke {
                    return;
                }
            }
        });
        if let Err(e) = spawned {
            tracing::error!(target: TARGET, error = %e,
                "sandboxed strategy: the writer did not start");
        }
        Writer { jobs, done, busy: None }
    }

    /// Hand the thread `job`, the bytes of `hook`, once the job it holds ended, waited for until `deadline`.
    fn send(&mut self, hook: &'static str, job: Job, deadline: Instant) -> Result<(), Crash> {
        if let Some(held) = self.busy {
            let left = deadline.saturating_duration_since(Instant::now());
            self.ended(held, self.done.recv_timeout(left))?;
        }
        self.jobs.send(job).map_err(|_| Crash::Said(WRITER_GONE.into()))?;
        self.busy = Some(hook);
        Ok(())
    }

    /// Why no reply came by the deadline when the child has not taken its bytes whole: the hang in those words, or the
    /// write's failure. `None` when the thread holds nothing: the child took every byte, so it is the hook that hung.
    fn unread(&mut self) -> Option<Crash> {
        let held = self.busy?;
        self.ended(held, self.done.recv_timeout(Duration::ZERO)).err()
    }

    /// The end of `held`'s job, as the thread said it (`said`): written, or why not.
    fn ended(
        &mut self,
        held: &'static str,
        said: Result<io::Result<()>, mpsc::RecvTimeoutError>,
    ) -> Result<(), Crash> {
        match said {
            Ok(Ok(())) => {
                self.busy = None;
                Ok(())
            }
            Ok(Err(e)) => Err(Crash::Said(format!("the pipe to the strategy broke: {e}"))),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(Crash::Said(format!(
                "hang: the strategy did not take its {held} event whole within {} ms",
                hook_deadline_ms()
            ))),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Crash::Said(WRITER_GONE.into())),
        }
    }
}

/// Why nothing can be sent: the writer's thread is gone (it never started, or it ended).
const WRITER_GONE: &str = "the pipe to the strategy broke: its writer is gone";

/// What ONE child was sent and holds (a restarted child gets a fresh one, so it is sent everything again): its names
/// (decision 0321), its universe, and of each history its length and its last bar, so only what is new is sent.
#[derive(Default)]
pub(super) struct Sent {
    names: protocol::SentNames,
    universe: Option<Arc<vike_core::MountUniverse>>,
    /// By the id's place in the universe.
    bars: Vec<Option<(usize, Bar)>>,
    /// By the input's declared place (`InputId::get`).
    inputs: Vec<Option<(usize, Bar)>>,
    /// The perp-metrics rows sent, by the input's declared place.
    perp_metrics: Vec<Vec<vike_marketdata::PerpMetric>>,
    /// The rows of each universe symbol's own perp sent (the short form `perp_metrics`), by the id's place.
    perp_metrics_of: Vec<Vec<vike_marketdata::PerpMetric>>,
    closed: usize,
    /// The view's rows as last sent: a row is sent again only when it changed (`View::places`).
    rows: protocol::SentRows,
}

impl Sent {
    /// The event that carries `hook` and `fold`'s read side (`inputs` declared) to this child: the view and the hook
    /// as changes to what it holds, each name numbered, and the names it has not been told.
    pub(super) fn event(
        &mut self,
        sequence: u64,
        hook: protocol::Hook,
        fold: Option<&FoldView>,
        inputs: usize,
        order_ids_floor: Option<OrderStrategyId>,
    ) -> Event {
        let view = fold.map(|v| self.view(v, inputs));
        let (hook, symbol) = self.names.hook(hook);
        Event { sequence, hook, view, order_ids_floor, names: self.names.fresh(), symbol }
    }

    /// The view the child is sent: the rows' statuses numbered, the universe when it changed, the histories as changes
    /// to what it holds.
    fn view(&mut self, v: &FoldView, inputs: usize) -> View {
        let universe = match &v.universe {
            Some(now)
                if !self
                    .universe
                    .as_ref()
                    .is_some_and(|held| Arc::ptr_eq(held, now) || held.keys() == now.keys()) =>
            {
                self.universe = Some(Arc::clone(now));
                // Its places may name other series now: each is sent whole (the child drops what it held).
                self.bars.clear();
                self.perp_metrics_of.clear();
                Some(now.keys().iter().map(|key| self.names.number(*key)).collect())
            }
            _ => None,
        };
        let rows = v
            .rows
            .iter()
            .map(|row| ViewRow {
                trading_status: self.names.status(row.trading_status.status),
                ..*row
            })
            .collect();
        let (rows, places, seq) = self.rows.rows(rows);
        let mut bars = Vec::new();
        for place in 0..v.rows.len() {
            let id = vike_model::SymbolId::from_index(place).get();
            if let Some(d) = delta(&mut self.bars, place, id, v.series(place), &mut self.names) {
                bars.push(d);
            }
        }
        let (mut deltas, mut perp_metrics) = (Vec::new(), Vec::new());
        if let Some(at) = &v.inputs {
            // Each declared place, a repeated name included: the child holds one series per place.
            self.perp_metrics.resize_with(inputs, Vec::new);
            for k in 0..inputs {
                let input = vike_model::InputId::nth(k);
                let held = at.closed_bars(input);
                if let Some(d) = delta(&mut self.inputs, k, input.get(), held, &mut self.names) {
                    deltas.push(d);
                }
                let seen = at.perp_metrics(input);
                let sent = &self.perp_metrics[k];
                if let Some(d) = PerpMetricDelta::between((input.get(), false), sent, seen) {
                    self.perp_metrics[k] = seen.to_vec();
                    perp_metrics.push(d);
                }
            }
            // Each universe symbol's own perp, when the strategy declared the short form (none walked otherwise).
            let symbols = at.perp_metrics_symbols();
            self.perp_metrics_of.resize_with(symbols, Vec::new);
            for (place, sent) in self.perp_metrics_of.iter_mut().enumerate() {
                let id = vike_model::SymbolId::from_index(place);
                let seen = at.perp_metrics_of(id);
                if let Some(d) = PerpMetricDelta::between((id.get(), true), sent, seen) {
                    *sent = seen.to_vec();
                    perp_metrics.push(d);
                }
            }
        }
        let rows_closed = v.closed.as_deref().map_or(&[][..], |ledger| ledger.rows());
        let closed_from = if rows_closed.len() >= self.closed { self.closed } else { 0 };
        let mut closed = rows_closed[closed_from..].to_vec();
        let closed_symbols = closed
            .iter_mut()
            .map(|row| self.names.number(std::mem::take(&mut row.symbol)))
            .collect();
        self.closed = rows_closed.len();
        View {
            rows,
            places,
            seq,
            equity: v.equity,
            index: v.index,
            now: v.strategy_now,
            bars,
            inputs: deltas,
            closed_from,
            closed,
            closed_symbols,
            trading_status: self.names.status(v.trading_status),
            leverage_ceiling: v.leverage_ceiling,
            universe,
            perp_metrics,
        }
    }
}

/// The change that brings the child's series at `place` (`sent[place]`, what it holds) to `now`, the place's number
/// on the pipe `id`; `sent` records that it holds `now`.
fn delta(
    sent: &mut Vec<Option<(usize, Bar)>>,
    place: usize,
    id: u32,
    now: &[Bar],
    names: &mut protocol::SentNames,
) -> Option<SeriesDelta> {
    if sent.len() <= place {
        sent.resize(place + 1, None);
    }
    let d = SeriesDelta::between(id, sent[place].as_ref(), now, names);
    sent[place] = now.last().map(|last| (now.len(), last.clone()));
    d
}

impl Live {
    /// Kill the child and say how it ended, with the end of what it printed.
    fn end(mut self) -> Ended {
        self.child.kill();
        // After the kill, so a process child dies by it, never by an orderly end: a thread child (a test's) sleeps on
        // the ring, where no pipe's end reaches, and its `Close` does.
        if let Some(ring) = &mut self.ring {
            let _ = ring.events.send(SlotKind::Close, &[]);
        }
        // its thread ends, the pipe with it (a write the kill broke ends by the kill)
        drop(self.writer);
        let exit = self.child.wait();
        let tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        let (a, b) = tail.as_slices();
        let text = String::from_utf8_lossy(&[a, b].concat()).trim().to_string();
        Ended { exit, last: text.lines().last().map(str::to_string) }
    }
}

/// How a killed child ended ([`Live::end`]): its exit and the last line it printed. Its `Display` is the words a
/// reason carries: `<exit>, last words: <last>`, or `<exit>` when it printed nothing.
pub(super) struct Ended {
    pub(super) exit: ChildExit,
    pub(super) last: Option<String>,
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.last {
            Some(last) => write!(f, "{}, last words: {last}", self.exit),
            None => write!(f, "{}", self.exit),
        }
    }
}

/// Why a child is restarted ([`End::Crash`]): the two deaths the catalog names by type, every other in words.
pub(super) enum Crash {
    /// Its pipe reached its end: the process ended.
    ProcessEnded,
    /// No reply to `hook` within [`HOOK_DEADLINE`].
    Hung { hook: &'static str },
    /// Anything else (a broken pipe, a garbage frame, a reply the core refused), in its words.
    Said(String),
}

impl std::fmt::Display for Crash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Crash::ProcessEnded => f.write_str("the strategy process ended"),
            Crash::Hung { hook } => {
                write!(f, "hang: no reply to {hook} within {} ms", hook_deadline_ms())
            }
            Crash::Said(words) => f.write_str(words),
        }
    }
}

/// [`HOOK_DEADLINE`] in whole milliseconds, as a hang's words and its note say it.
fn hook_deadline_ms() -> u64 {
    u64::try_from(HOOK_DEADLINE.as_millis()).unwrap_or(u64::MAX)
}

/// **Why a restarted child died, said once for the operator**: `<why> (<how it ended>)`, and beside those words the
/// typed twin of a death the catalog names ([`NoteTradehubCoreSandbox`]: it ended by itself, or it hung and was
/// killed), set only when its code renders back to exactly those words (`checked_error`).
pub(super) fn died(why: Crash, ended: Ended) -> SandboxDeath {
    let words = format!("{why} ({ended})");
    let ms = hook_deadline_ms();
    let note = match (why, ended.exit, ended.last) {
        (Crash::ProcessEnded, ChildExit::Code(code), None) => {
            NoteTradehubCoreSandbox::Exited { code }
        }
        (Crash::ProcessEnded, ChildExit::Code(code), Some(last)) => {
            NoteTradehubCoreSandbox::ExitedSaid { code, last }
        }
        (Crash::ProcessEnded, ChildExit::Signal(signal), None) => {
            NoteTradehubCoreSandbox::Killed { signal }
        }
        (Crash::ProcessEnded, ChildExit::Signal(signal), Some(last)) => {
            NoteTradehubCoreSandbox::KilledSaid { signal, last }
        }
        (Crash::Hung { hook }, ChildExit::Signal(signal), None) => {
            NoteTradehubCoreSandbox::Hung { hook, ms, signal }
        }
        (Crash::Hung { hook }, ChildExit::Signal(signal), Some(last)) => {
            NoteTradehubCoreSandbox::HungSaid { hook, ms, signal, last }
        }
        _ => return words.into(),
    };
    let says = note.checked_error().map(vike_errors::KeptError::from);
    SandboxDeath { words, says }
}

/// How serving a child (or waiting on it) ended.
enum End {
    /// The proxy went away: stop.
    Closing,
    /// The child died or misbehaved: restart it.
    Crash(Crash),
    /// A wait passed its deadline with no answer.
    Deadline,
    /// The host asked for a commission re-arm at this schedule (`RemoteHandle::commission_rearm`).
    Rearm(Option<vike_model::CommissionSchedule>),
    /// The child sent what no restart can mend (a state that is not msgpack): stop the mount, once.
    Stop(String),
}

/// A reply applied NOT AT ALL, with why: garbage, or one the core's replay refused (`protocol::apply_reply`).
/// Each order it placed is answered `Rejected` and the child is restarted.
struct Refused {
    calls: Vec<BrokerCall>,
    view: Option<FoldView>,
    why: String,
    /// The floor the child minted the reply above (its event's; a `load_state`'s is `above`, since the core's restore
    /// raised the counter past that event's floor, [`Supervisor::serve`]): an id at or below it names an order the mount
    /// held before the event, never answered.
    floor: Option<OrderStrategyId>,
    /// The mount's id floor raised to the core's last id as the refusal found it: an id above `floor` and at or below
    /// this one is one the core took meanwhile, answered as such ([`not_sent_answers`]).
    above: Option<OrderStrategyId>,
    /// The reason each new order is answered with above `above` ([`not_sent_answers`]).
    not_sent: vike_errors::ErrorCode,
}

/// Why a reply to a `load_state` that carries any call is applied not at all: a restore only restores state (its orders
/// answered [`RefusalTradehubCoreSandbox::PlacedOnLoadState`]).
const PLACED_ON_LOAD_STATE: &str =
    "garbage: a reply to a load_state carries calls: a restore only restores state";

/// The end each NEW order `calls` placed is heard with when it never reached the core: a terminal `Rejected` under its
/// id and no order client id (none was minted), as decision 0273 promises, so no order of the strategy's ends unheard.
/// New is above `floor` (the floor the child minted the reply above) and above every id answered before it: one at or
/// below names an order the mount held before the event, which a terminal would say ended. Above `above` (the core's
/// last id as the caller read it) the reason is `not_sent` (`RefusalOrder::NotSent`, or
/// [`RefusalTradehubCoreSandbox::PlacedOnLoadState`] for a restore's place). At or below `above` it is
/// [`RefusalTradehubCoreSandbox::IdTaken`], a GUARD no path reaches: the core mints for a gated mount in a turn only
/// while no event of it is in flight, every sandboxed mount carries its gate by type (`vike_core::StrategyMounted`), and
/// a core turn records each id before it uses it (`vike_core::MintGate::record`), so `above` is the event's floor. A
/// `load_state`'s refusal is answered above `above` itself (`Supervisor::serve`): the core raises the counter to the ids
/// it restored after that call, so its floor is stale. Kept so an id is never sent twice should one ever be taken. The supervisor's answer
/// (`Supervisor::answer_unapplied`).
pub(super) fn not_sent_answers(
    calls: &[BrokerCall],
    floor: Option<OrderStrategyId>,
    above: Option<OrderStrategyId>,
    not_sent: vike_errors::ErrorCode,
) -> Vec<OrderEvent> {
    let not_sent = vike_errors::NestedError::new(not_sent);
    let mut last = floor;
    calls
        .iter()
        .flat_map(BrokerCall::placed_ids)
        .filter(|&id| {
            let new = last.is_none_or(|last| id > last);
            if new {
                last = Some(id);
            }
            new
        })
        .map(|id| {
            let error = if above.is_some_and(|above| id <= above) {
                vike_errors::NestedError::new(RefusalTradehubCoreSandbox::IdTaken.error_code())
            } else {
                not_sent
            };
            OrderEvent {
                order_strategy_id: Some(id),
                rebalance_strategy_id: None,
                kind: OrderEventKind::Rejected { error, cause: None },
            }
        })
        .collect()
}

/// Cut `calls` at the first one placing an id no honest child mints: its broker mints from the event's `floor` in a
/// row (`Event::order_ids_floor`, every mint a call: `ViewBroker`'s `OrderBroker` verbs), so the k-th id a reply places
/// is at most `floor + k`. That call and every one after it are dropped, never spent and never answered, so one reply
/// moves the mount's counter by its own orders at most, never to `u64::MAX`, where every mint is one id. Why, in words,
/// when it cut: the reply is then garbage.
fn cut_past_floor(calls: &mut Vec<BrokerCall>, floor: Option<OrderStrategyId>) -> Option<String> {
    let mut most = floor.map_or(0, OrderStrategyId::get);
    let (k, id, next) = calls.iter().enumerate().find_map(|(k, call)| {
        call.placed_ids().find_map(|id| {
            most = most.saturating_add(1);
            (id.get() > most).then_some((k, id, most))
        })
    })?;
    calls.truncate(k);
    Some(format!("garbage: order id {id} skips ids (the next was {next})"))
}

struct Supervisor {
    shared: Arc<Shared>,
    spec: RemoteSpec,
    launcher: Launcher,
    generation: u64,
    /// How many symbol ids an intent may name: the mount's own and one per symbol the strategy declared
    /// (`Opened::symbols`). An id below it the core's universe does not hold (a leg the engine does not trade) the
    /// drain refuses in words.
    allowed: usize,
    inputs: Vec<String>,
    /// Whether the strategy hears its orders' events (`Opened::hears_order_events`): a reply's orders are answered
    /// only to one that does, as the core delivers events only to such a mount.
    hears_order_events: bool,
    /// Every order id a reply named, applied or not, up to the call that skipped ids (`cut_past_floor`): those the
    /// core never took are SPENT all the same (the strategy heard them `Rejected`), so no child mints one again, and the
    /// core is told them ([`Self::spend_at_core`]), so it mints none either. A `Cell`: the floor is read in the middle
    /// of `serve`.
    spent: Cell<OrderStrategyIds>,
    crashes: VecDeque<Instant>,
}

/// The supervisor's end, a panic of its thread included, opens the mount's gate: no event of it is in flight any more,
/// so the core's mint never waits on a supervisor that is gone (its next boundary takes the turn).
impl Drop for Supervisor {
    fn drop(&mut self) {
        self.shared.mint_gate.open();
    }
}

impl Supervisor {
    fn new(shared: Arc<Shared>, spec: RemoteSpec, launcher: Launcher) -> Supervisor {
        Supervisor {
            shared,
            spec,
            launcher,
            generation: 0,
            allowed: 0,
            inputs: Vec::new(),
            hears_order_events: true,
            spent: Cell::new(OrderStrategyIds::default()),
            crashes: VecDeque::new(),
        }
    }

    /// The highest order id the mount has used or spent: the core's last mint as last read, and every id a reply
    /// named. A child mints above it (`Open::order_ids_floor`, `Event::order_ids_floor`).
    fn ids_floor(&self) -> Option<OrderStrategyId> {
        self.spent.get().last().max(self.shared.core_ids_last())
    }

    /// Spend every id `calls` place, whatever becomes of the reply.
    fn spend(&self, calls: &[BrokerCall]) {
        let mut spent = self.spent.get();
        for id in calls.iter().flat_map(BrokerCall::placed_ids) {
            spent.resume_above(id);
        }
        self.spent.set(spent);
    }

    fn run(mut self, opened_tx: mpsc::Sender<Result<Opened, CarriedRefusal>>) {
        let mut live = match self.open(None, false) {
            Ok((live, opened)) => {
                tracing::info!(
                    target: TARGET,
                    mount_id = %self.shared.mount_id,
                    file = %self.spec.file,
                    sha256 = %self.spec.sha256,
                    "sandboxed strategy opened"
                );
                let _ = opened_tx.send(Ok(opened));
                live
            }
            Err(reason) => {
                let _ = opened_tx.send(Err(reason));
                return;
            }
        };
        loop {
            // Each end below opens the mount's gate once its child is gone: an event in flight in it (a hook that hung
            // past `HOOK_DEADLINE`, a reply refused) never leaves the core's mint waiting for a reply that cannot come.
            let reason = match self.serve(&mut live) {
                // the drop opens the gate
                End::Closing => {
                    live.end();
                    return;
                }
                End::Crash(why) => died(why, live.end()),
                End::Deadline => format!("no answer ({})", live.end()).into(),
                End::Stop(why) => {
                    let reason = format!("{why} ({})", live.end());
                    self.stop(&reason);
                    self.open_gate(0);
                    return;
                }
                End::Rearm(schedule) => {
                    let Some(facts) = self.rearmed_facts(schedule) else {
                        self.answer_rearm("kept: the account's rate moves no floor".to_string());
                        continue;
                    };
                    self.spec.facts = facts;
                    // Not a crash: the old child goes, a fresh one opens on the new facts.
                    live.end();
                    let state = self.shared.cache().state.clone();
                    match self.open(state, true) {
                        Ok((next, _)) => {
                            live = next;
                            self.answer_rearm(
                                "rebuilt at the account's own commission rate".to_string(),
                            );
                            continue;
                        }
                        Err(why) => {
                            self.answer_rearm(format!("the rebuild failed: {why}"));
                            why.to_string().into()
                        }
                    }
                }
            };
            self.open_gate(0);
            match self.restart(reason) {
                Some(next) => live = next,
                None => return,
            }
        }
    }

    /// The facts a commission re-arm at `schedule` rebuilds the strategy with, or `None` when it rebuilds
    /// nothing. The law is the in-process maker's, called as it was (`vike_market_making::commission_floor_rearm`, its
    /// logs included) over the floor the file holds now: the account rate it was handed, else the
    /// static lane's.
    fn rearmed_facts(
        &self,
        schedule: Option<vike_model::CommissionSchedule>,
    ) -> Option<vike_model::params::MountFacts> {
        let facts = &self.spec.facts;
        let mut held = vike_model::params::Params::default();
        if let Some(rate) =
            facts.commission_round_trip_rate_account.or(facts.commission_round_trip_rate_static)
        {
            held.insert("commission_round_trip_rate", rate);
        }
        let venue = facts.venue.map_or("", vike_model::Venue::word);
        let symbol = facts.symbol.map_or("", |symbol| symbol.as_str());
        let armed = vike_market_making::commission_floor_rearm(&held, schedule, venue, symbol)?;
        let rate = armed
            .get("commission_round_trip_rate")
            .and_then(vike_model::params::ParamValue::as_f64);
        Some(vike_model::params::MountFacts {
            commission_round_trip_rate_account: rate,
            ..facts.clone()
        })
    }

    /// Hand the host waiting in `RemoteHandle::commission_rearm` its answer.
    fn answer_rearm(&self, answer: String) {
        self.shared.outbox().rearmed = Some(answer);
        self.shared.wake.notify_all();
    }

    /// Stop the mount for good: events are dropped until an operator restarts it, and its resting orders
    /// rest. `reason` is what the operator is told.
    fn stop(&self, reason: &str) {
        tracing::error!(target: TARGET, mount_id = %self.shared.mount_id, %reason,
            "sandboxed strategy STOPPED; its resting orders rest, nothing is cancelled");
        let mut out = self.shared.outbox();
        out.refusing = true;
        out.dropped += out.events.len() as u64;
        out.events.clear();
        drop(out);
        self.shared.set_status(RemoteStatus::Stopped { reason: reason.to_string() });
    }

    /// Count a crash and start a fresh child, or stop the mount; `None` when the supervisor ends.
    fn restart(&mut self, mut reason: SandboxDeath) -> Option<Live> {
        loop {
            // A failed open that stopped the mount ([`End::Stop`]) is not a crash to count.
            if self.shared.outbox().refusing {
                return None;
            }
            self.shared.set_last_reason(&reason);
            let now = Instant::now();
            self.crashes.push_back(now);
            while self.crashes.front().is_some_and(|t| now.duration_since(*t) > CRASH_WINDOW) {
                self.crashes.pop_front();
            }
            let crashes = self.crashes.len();
            self.shared.set_crashes(crashes);
            if crashes >= CRASH_LIMIT {
                self.stop(&format!("crash loop: {reason}"));
                return None;
            }
            let status = RemoteStatus::Restarting { crashes, reason: reason.clone() };
            tracing::warn!(target: TARGET, mount_id = %self.shared.mount_id, status = %status,
                "sandboxed strategy died; its resting orders rest, nothing is cancelled");
            self.shared.set_status(status);
            if self.pause(BACKOFF[(crashes - 1).min(BACKOFF.len() - 1)]) {
                return None;
            }
            let state = self.shared.cache().state.clone();
            match self.open(state, true) {
                Ok((live, _)) => {
                    tracing::info!(target: TARGET, mount_id = %self.shared.mount_id,
                        "sandboxed strategy restarted");
                    self.shared.set_status(RemoteStatus::Running);
                    return Some(live);
                }
                Err(why) => reason = why.to_string().into(),
            }
        }
    }

    /// Wait `pause`, or less if the proxy goes away: `true` when it did.
    fn pause(&self, pause: Duration) -> bool {
        let deadline = Instant::now() + pause;
        let mut out = self.shared.outbox();
        loop {
            if out.closing {
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else { return false };
            out =
                self.shared.wake.wait_timeout(out, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Start a child and open the strategy in it (`state`: the bytes the last child sent, if any). A refused open
    /// keeps the child's id. `retell` is `Open::retell`: `true` for a child that takes a dead or rebuilt one's place
    /// (a restart, a re-arm), which re-hears the current trading status (decision 0305's defect 4); `false` for
    /// the first open, whose start delivery the core queues.
    fn open(
        &mut self,
        state: Option<vike_model::StrategyState>,
        retell: bool,
    ) -> Result<(Live, Opened), CarriedRefusal> {
        self.generation += 1;
        let generation = self.generation;
        let Launched { child, to_child, from_child, reasons, ring } =
            (self.launcher)().map_err(|e| format!("the sandbox process did not start: {e}"))?;
        let tail = Arc::new(Mutex::new(VecDeque::with_capacity(REASON_TAIL)));
        if let Some(reasons) = reasons {
            spawn_tail(reasons, Arc::clone(&tail), self.shared.mount_id.name().to_owned());
        }
        // Split before the open is answered, so the reader holds the waker from its first frame; an unused ring costs
        // nothing.
        let ring = ring.map(RingShmHost::split);
        let wake = ring.as_ref().map(|(_, _, wake)| wake.clone());
        spawn_reader(
            Arc::clone(&self.shared),
            generation,
            from_child,
            self.spec.build.clone(),
            wake.clone(),
        );
        *self.shared.ring_wake.lock().unwrap_or_else(PoisonError::into_inner) = wake;
        let writer = Writer::spawn(to_child);
        let mut live = Live { child, writer, generation, tail, sent: Sent::default(), ring: None };
        let open = Open {
            file: self.spec.file.clone(),
            params: self.spec.params.clone(),
            facts: self.spec.facts.clone(),
            state,
            retell,
            order_ids_floor: self.ids_floor(),
        };
        // This build first ([`child_pipe::check_build`]: the child refuses another one), then the open: encoded here,
        // written by the writer, so a child that reads neither is the open's deadline's.
        let mut opening = Vec::new();
        let deadline = Instant::now() + OPEN_DEADLINE;
        let sent = child_pipe::send_build(&mut opening, &self.spec.build)
            .and_then(|()| child_pipe::write_message(&mut opening, &ToChild::Open(Box::new(open))))
            .map_err(|e| e.to_string())
            .and_then(|()| {
                let job: Job = Box::new(move |w: &mut Box<dyn Write + Send>| {
                    w.write_all(&opening).and_then(|()| w.flush())
                });
                live.writer.send("open", job, deadline).map_err(|why| why.to_string())
            });
        if let Err(e) = sent {
            return Err(format!("the strategy could not be opened: {e} ({})", live.end()).into());
        }
        let answer = self.await_inbound(&live, deadline, |m| match m {
            FromChild::Opened(o) => Ok(Ok(*o)),
            FromChild::Refused { reason, id } => Ok(Err((reason, id))),
            other => Err(other),
        });
        match answer {
            Ok(Ok(opened)) => {
                live.ring = match ring {
                    Some((events, replies, _)) if opened.ring => {
                        Some(HostRing { events, replies, buf: Vec::with_capacity(SLOT_PAYLOAD) })
                    }
                    Some(_) => {
                        tracing::warn!(target: TARGET, mount_id = %self.shared.mount_id,
                            "sandboxed strategy: the child did not attach its shared ring; its hooks cross the pipe");
                        None
                    }
                    None => None,
                };
                self.allowed = 1 + opened.symbols.len();
                self.inputs.clone_from(&opened.inputs);
                self.hears_order_events = opened.hears_order_events;
                let mut cache = self.shared.cache();
                cache.state.clone_from(&opened.state);
                cache.params = opened.params.as_deref().cloned();
                drop(cache);
                Ok((live, opened))
            }
            Ok(Err((refused, id))) => {
                Err(CarriedRefusal::new(id, format!("refused: {refused} ({})", live.end())))
            }
            // `await_inbound` never answers a re-arm: that request is read by `next_event` alone.
            Err(End::Closing | End::Rearm(_)) => {
                Err(format!("the mount went away ({})", live.end()).into())
            }
            Err(End::Crash(why)) => Err(format!("{why} ({})", live.end()).into()),
            Err(End::Deadline) => Err(format!(
                "no answer to open within {} s ({})",
                OPEN_DEADLINE.as_secs(),
                live.end()
            )
            .into()),
            // Stopped once here, so a restart that opens on it ends instead of counting a crash.
            Err(End::Stop(why)) => {
                let reason = format!("{why} ({})", live.end());
                self.stop(&reason);
                Err(reason.into())
            }
        }
    }

    /// Wait for the message of the current child `want` picks, until `deadline`. A state frame updates
    /// the cache on the way; any other message, the child's death and the deadline end the wait.
    fn await_inbound<T>(
        &self,
        live: &Live,
        deadline: Instant,
        mut want: impl FnMut(FromChild) -> Result<T, FromChild>,
    ) -> Result<T, End> {
        let mut out = self.shared.outbox();
        loop {
            if let Some((m, _)) = self.inbound(&mut out, live.generation)? {
                return want(m).map_err(unexpected);
            }
            if out.closing {
                return Err(End::Closing);
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Err(End::Deadline);
            };
            out =
                self.shared.wake.wait_timeout(out, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// The current child's (`generation`'s) next message in the inbox that is not a state, with the bytes it weighs
    /// there: each state on the way is taken into the cache, another generation's deliveries are dropped, and the
    /// child's death or an unusable state ends the take.
    fn inbound(
        &self,
        out: &mut Outbox,
        generation: u64,
    ) -> Result<Option<(FromChild, usize)>, End> {
        while let Some((delivered, inbound, bytes)) = out.inbox.pop_front() {
            if delivered != generation {
                continue;
            }
            match inbound {
                Inbound::Gone(why) => return Err(End::Crash(why)),
                Inbound::Unusable(why) => return Err(End::Stop(why)),
                Inbound::Message(FromChild::State { state, params }) => {
                    let mut cache = self.shared.cache();
                    (cache.state, cache.params) = (state, params.map(|p| *p));
                }
                Inbound::Message(m) => return Ok(Some((m, bytes))),
            }
        }
        Ok(None)
    }

    /// The current child's reply to hook `seq`, until `deadline`: by its shared ring when it has one (spinning
    /// [`HOST_SPIN`], then asleep on the ring's futex), else by the pipe ([`Self::await_inbound`]). On the ring a reply
    /// published before anything the reader delivered is taken first (its death included: the reply is applied, the
    /// death read at the next event); the reader's poke makes the inbox read at once, a message there left for the
    /// slot naming it; a slot naming the socket waits for that frame on the pipe.
    fn await_reply(
        &self,
        live: &mut Live,
        seq: u64,
        deadline: Instant,
    ) -> Result<Vec<BrokerCall>, End> {
        let want = |m: FromChild| match m {
            FromChild::Reply { sequence, calls } if sequence == seq => Ok(calls),
            other => Err(other),
        };
        let Some(ring) = live.ring.as_mut() else {
            return self.await_inbound(live, deadline, want);
        };
        let wait = Wait { spin: HOST_SPIN, deadline: Some(deadline) };
        loop {
            let got = ring.replies.recv(&mut ring.buf, &wait);
            #[cfg(any(test, feature = "test-support"))]
            self.shared.ring_replies.fetch_add(
                u64::from(matches!(got, Ok(Recv::Message | Recv::OnSocket))),
                std::sync::atomic::Ordering::Relaxed,
            );
            match got {
                Ok(Recv::Message) => {
                    return match protocol::decode_from_child(&ring.buf) {
                        Ok(m) => want(m).map_err(unexpected),
                        Err(e) => Err(End::Crash(Crash::Said(format!(
                            "garbage: an undecodable frame: {e}"
                        )))),
                    };
                }
                Ok(Recv::OnSocket) => return self.await_inbound(live, deadline, want),
                Ok(Recv::Timeout) => return Err(End::Deadline),
                Ok(Recv::Close) => {
                    return Err(End::Crash(Crash::Said("garbage: ring: a close slot".into())));
                }
                Ok(Recv::Poked) => {
                    let mut out = self.shared.outbox();
                    // A message here is a long reply's frame: the child writes it BEFORE it publishes the `OnSocket`
                    // slot naming it, so the reader's poke for it can come first. It waits in the inbox for that slot
                    // (a child that ends without publishing it is hung at the deadline).
                    if let Some((m, bytes)) = self.inbound(&mut out, live.generation)? {
                        out.inbox.push_front((live.generation, Inbound::Message(m), bytes));
                    }
                    if out.closing {
                        return Err(End::Closing);
                    }
                }
                Err(fault) => {
                    return Err(End::Crash(Crash::Said(format!("garbage: ring: {fault}"))));
                }
            }
        }
    }

    /// Serve the current child until it dies, misbehaves, or the proxy goes away.
    fn serve(&mut self, live: &mut Live) -> End {
        let mut seq = 0u64;
        loop {
            let Some(pending) = self.next_event(live) else { return End::Closing };
            let pending = match pending {
                Ok(p) => p,
                Err(end) => return end,
            };
            seq += 1;
            let hook = pending.hook.name();
            let on_bar =
                matches!(pending.hook, protocol::Hook::Bar(_) | protocol::Hook::BarStep(_));
            // An order's end (a fill, a re-tune, ...) the child may die inside goes to the next child.
            let retry = pending.hook.is_lossless().then(|| pending.clone());
            // Kept: a reply that is not applied has its orders answered with this read side.
            let fold = pending.view;
            // EVERY event shuts the mount's gate: the core mints no id for it until the reply's ids are spent at the
            // core (`vike_core::MintGate`), and the floor below holds every id it minted. A `load_state` too: its reply
            // places nothing (a restore only restores state), and one that places all the same (a hostile child) is
            // refused below with nothing of it sent, its answers above the core's counter (the slot's restore may raise
            // or mint it while the `load_state` is in flight, which no turn does).
            let restoring = matches!(pending.hook, protocol::Hook::LoadState(_));
            let warm = matches!(pending.hook, protocol::Hook::BarWarm(_));
            self.shared.mint_gate.shut();
            let now = fold.as_ref().map_or(0, |v| v.now);
            let (inputs, ids_floor) = (self.inputs.len(), self.ids_floor());
            let event = live.sent.event(seq, pending.hook, fold.as_ref(), inputs, ids_floor);
            let crashed = |why: Crash| {
                if let Some(p) = retry.clone() {
                    self.shared.outbox().events.push_front(p);
                }
                End::Crash(why)
            };
            let frame = match protocol::event_frame(event) {
                Ok(frame) => frame,
                Err(e) => {
                    return crashed(Crash::Said(format!("the pipe to the strategy broke: {e}")));
                }
            };
            // the hook's deadline runs from the send: a child that does not read its event is late by it as well
            let deadline = Instant::now() + HOOK_DEADLINE;
            let sent = match live.ring.as_mut() {
                None => live.writer.send(hook, framed(frame), deadline),
                Some(ring) => ring.send(&mut live.writer, hook, frame, deadline),
            };
            if let Err(why) = sent {
                return crashed(why);
            }
            let mut calls = match self.await_reply(live, seq, deadline) {
                Ok(calls) => calls,
                Err(End::Crash(why)) => return crashed(why),
                Err(End::Stop(why)) => return End::Stop(why),
                // a child still holding its event's bytes unread did not hang in the hook: say which
                Err(End::Deadline) => {
                    return crashed(live.writer.unread().unwrap_or(Crash::Hung { hook }));
                }
                // `await_inbound` never answers a re-arm (see `open`).
                Err(End::Closing | End::Rearm(_)) => return End::Closing,
            };
            let floor = self.ids_floor();
            let skipped = cut_past_floor(&mut calls, ids_floor);
            self.spend(&calls);
            // a warm bar's orders were refused in the child, each heard `Denied` there (`serve`'s `deny_warm_calls`):
            // their ids are spent above, so the live bar's mint above them, and nothing of the reply reaches the core
            if warm {
                calls.clear();
            }
            // a restore's place is refused whole, each of its orders answered as placed on a restore
            let restored =
                (restoring && !calls.is_empty()).then(|| PLACED_ON_LOAD_STATE.to_string());
            let not_sent = if restored.is_some() {
                RefusalTradehubCoreSandbox::PlacedOnLoadState.error_code()
            } else {
                vike_model::RefusalOrder::NotSent.error_code()
            };
            let refused = match skipped.or(restored).or_else(|| self.refuse_calls(&calls, floor)) {
                Some(why) => {
                    let Some(core_last) = self.spend_at_core(fold.as_ref()) else {
                        return End::Closing;
                    };
                    let above = floor.max(core_last);
                    // a `load_state`'s floor is stale: the core raises the mount's counter to the ids it restored
                    // after the call (a boot, a late install), so an id at or below that counter names an order the
                    // mount holds (its own from before, or one the core restored under it), never answered
                    let floor = if restoring { above } else { ids_floor };
                    Some(Refused { calls, view: fold, why, floor, above, not_sent })
                }
                None if calls.is_empty() => None,
                None => match self.hand_to_core(calls, fold, on_bar, ids_floor) {
                    Ok(true) => None,
                    Ok(false) => return End::Closing,
                    Err(refused) => Some(*refused),
                },
            };
            if let Some(Refused { calls, view, why, floor, above, not_sent }) = refused {
                // The retried hook is queued first, so these answers go ahead of it.
                let crash = crashed(Crash::Said(why.clone()));
                let (answered, unsent) = self.answer_unapplied(calls, view, floor, above, not_sent);
                tracing::warn!(target: TARGET, mount_id = %self.shared.mount_id, answered,
                    modifies_and_cancels_unsent = unsent, reason = %why, "sandboxed strategy: a \
                    reply applied nothing; each new order it placed is answered rejected");
                return crash;
            }
            // a reply of no calls opens the gate here; one the core applied opened it in its apply (`open` is a load then)
            self.open_gate(now);
        }
    }

    /// Open the mount's gate: the event in flight is over (`vike_core::MintGate::open`). When the core waited at it, a
    /// reply of no calls hands the core its turn now ([`Self::apply_at_core`]), so the mount's next event cannot shut
    /// the gate first; with no lane yet its next boundary takes it. No lock: one load on a gate an apply opened.
    fn open_gate(&self, now: i64) {
        if self.shared.mint_gate.open()
            && let Some(lane) = self.shared.lane.get()
        {
            let _ = self.apply_at_core(lane, Vec::new(), now, false, now);
        }
    }

    /// Wait until the core has applied the reply just handed to it, so the next event sent is one the
    /// strategy would hear AFTER that reply's consequences in-process (`Outbox::applying`). `false` when
    /// the proxy went away meanwhile.
    fn await_applied(&self) -> bool {
        let mut out = self.shared.outbox();
        while !out.acked {
            if out.closing {
                return false;
            }
            out = self.shared.wake.wait(out).unwrap_or_else(PoisonError::into_inner);
        }
        out.acked = false;
        true
    }

    /// The next event to send, parking idle until there is one. `None` when the proxy is gone; an `Err`
    /// when the child must be restarted first (it died while idle, or the queue overflowed).
    fn next_event(&self, live: &Live) -> Option<Result<Pending, End>> {
        let mut out = self.shared.outbox();
        loop {
            match self.inbound(&mut out, live.generation) {
                Err(end) => return Some(Err(end)),
                Ok(Some((m, _))) => {
                    let why = Crash::Said(format!("garbage: unasked {m:?}"));
                    return Some(Err(End::Crash(why)));
                }
                Ok(None) => {}
            }
            // A slot published while nothing was asked: one load, before the supervisor parks.
            if live.ring.as_ref().is_some_and(|ring| ring.replies.pending()) {
                let why = Crash::Said("garbage: unasked: a ring slot".into());
                return Some(Err(End::Crash(why)));
            }
            if out.closing {
                return None;
            }
            if let Some(schedule) = out.rearm.take() {
                return Some(Err(End::Rearm(schedule)));
            }
            if out.dropped > 0 {
                tracing::warn!(target: TARGET, mount_id = %self.shared.mount_id, dropped = out.dropped,
                    "sandboxed strategy: market events dropped over the queue cap");
                out.dropped = 0;
            }
            if out.overflow {
                out.overflow = false;
                let waiting = out.events.len();
                out.events.retain(|p| p.hook.is_lossless());
                return Some(Err(End::Crash(Crash::Said(format!(
                    "event queue full: {waiting} events waiting (the market ones dropped)"
                )))));
            }
            if let Some(p) = out.events.pop_front() {
                return Some(Ok(p));
            }
            out.idle = true;
            out = self.shared.wake.wait(out).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Why a reply is garbage: an intent naming a symbol the mount does not trade, or an order id that is not
    /// new: at or below `floor` (the highest id the mount has used or spent) or below one the reply placed before it.
    fn refuse_calls(&self, calls: &[BrokerCall], floor: Option<OrderStrategyId>) -> Option<String> {
        let mut last = floor;
        for call in calls {
            if let Some(symbol) = call.symbol()
                && symbol.index() >= self.allowed
            {
                // the pipe carries no text for an id past the universe: an outside name's id reads "an untraded symbol"
                let words = vike_model::OutsideNames::default().words(symbol);
                return Some(format!(
                    "garbage: an intent for {words}, which this mount does not trade"
                ));
            }
            for id in call.placed_ids() {
                if last.is_some_and(|last| id <= last) {
                    return Some(format!("garbage: {}", protocol::not_new(id)));
                }
                last = Some(id);
            }
        }
        None
    }

    /// Answer each NEW order `calls` placed, which never reached the core (each caller says why on the operator's
    /// line), with [`not_sent_answers`] (above `floor`, the reply's event's or a `load_state`'s `above` ([`Refused`]'s
    /// `floor`), under `not_sent`; one at or below `above`,
    /// the core's last id, as taken): at the head of the queue, ahead of every later hook and of a retried one, so the
    /// strategy hears this end before anything it decides next. `view` is
    /// the read side of the hook that placed them. A modify or a cancel is not answered either: the order
    /// it names still rests. Nothing is answered to a strategy that hears no order events (the core
    /// delivers it none). Answers how many orders it answered, and how many modifies and cancels went
    /// nowhere (for the operator's line).
    fn answer_unapplied(
        &self,
        calls: Vec<BrokerCall>,
        view: Option<FoldView>,
        floor: Option<OrderStrategyId>,
        above: Option<OrderStrategyId>,
        not_sent: vike_errors::ErrorCode,
    ) -> (usize, usize) {
        let unsent = calls
            .iter()
            .filter(|c| matches!(c, BrokerCall::Modify { .. } | BrokerCall::Cancel { .. }))
            .count();
        if !self.hears_order_events {
            return (0, unsent);
        }
        let answers: Vec<Pending> = not_sent_answers(&calls, floor, above, not_sent)
            .into_iter()
            .map(|event| Pending { hook: protocol::Hook::OrderEvent(event), view: view.clone() })
            .collect();
        let answered = answers.len();
        let mut out = self.shared.outbox();
        for answer in answers.into_iter().rev() {
            out.events.push_front(answer);
        }
        (answered, unsent)
    }

    /// Hand a reply's intents to the core, then wait until it applied them ([`Self::await_applied`]);
    /// `Ok(false)` when the core or the proxy is gone, `Err` when its replay refused them (an order id the core minted
    /// meanwhile, `protocol::apply_reply`), to be answered against the core's last id as the replay found it
    /// ([`Replayed::core_last`], never as read later). Before the core's lane is attached the reply waits
    /// for it ([`Self::hold_for_lane`]). `view` is the hook's read side; `on_bar` says the reply
    /// answers a bar (`vike_execution::MountReply::on_bar`); `floor` is the floor the child minted the reply above
    /// (its event's).
    fn hand_to_core(
        &self,
        calls: Vec<BrokerCall>,
        view: Option<FoldView>,
        on_bar: bool,
        floor: Option<OrderStrategyId>,
    ) -> Result<bool, Box<Refused>> {
        let Some(lane) = self.shared.lane.get() else {
            return self.hold_for_lane(calls, view, on_bar, floor);
        };
        let (now, strategy_now) = view.as_ref().map_or((0, 0), |v| (v.now, v.strategy_now));
        let Some(Replayed { core_last, refused }) =
            self.apply_at_core(lane, calls, now, on_bar, strategy_now)
        else {
            return Ok(false);
        };
        let Some((calls, why)) = refused else { return Ok(true) };
        let not_sent = vike_model::RefusalOrder::NotSent.error_code();
        Err(Box::new(Refused { calls, view, why, floor, above: floor.max(core_last), not_sent }))
    }

    /// Hand `calls` to the core with the mount's spent ids (`LiveBroker::spend_order_ids_through`, so no id the core
    /// mints on its own before the next reply, a rebalance's child, is one the strategy heard `Rejected`), and wait
    /// until it applied them ([`Self::await_applied`]): what its replay found, `None` when the core or the proxy is
    /// gone. Until the core has told their consequences, what it delivers to this mount goes to the head of the queue;
    /// what it delivers after (a waiting rebalance's turn in the same apply) queues at the back, as a boundary pass's.
    /// The spend opens the mount's gate ([`Shared::mint_gate`]); the tell is built only when the core waited at it, so
    /// for a reply with no turn the core thread allocates, frees and counts nothing for it.
    /// `strategy_now` is what the hook's `now()` answered (`vike_execution::MountReply::strategy_now`).
    fn apply_at_core(
        &self,
        lane: &vike_execution::EventSender,
        calls: Vec<BrokerCall>,
        now: i64,
        on_bar: bool,
        strategy_now: i64,
    ) -> Option<Replayed> {
        let (opening, closing) = (Arc::clone(&self.shared), Arc::clone(&self.shared));
        let spent = self.spent.get().last();
        let apply = vike_core::MountReplyIntents {
            write: Box::new(move |broker: &mut vike_core::LiveBroker| {
                opening.outbox().applying = Some(0);
                let refused = protocol::apply_reply(calls, broker).err();
                // read BEFORE the spend: a refused order under an id at or below the core's own last mint is answered
                // as one whose id the core took
                let core_last = broker.order_ids().last();
                opening.note_core_ids(core_last);
                if let Some(spent) = spent {
                    broker.spend_order_ids_through(spent);
                }
                // the reply's ids spent: the core may mint for the mount again, and a mint that waited takes its turn
                // in this apply, before the ack (`vike_core::MintGate`); an open by the opener before this reply (one
                // of no calls) leaves the wait for this open's own word to read
                let turn = opening.mint_gate.open_in_apply();
                opening.outbox().replayed = Some(Replayed { core_last, refused });
                turn.then(|| {
                    let telling = Arc::clone(&opening);
                    Box::new(move || telling.outbox().applying = None) as Box<dyn FnOnce()>
                })
            }),
            applied: Box::new(move || {
                let mut out = closing.outbox();
                (out.applying, out.acked) = (None, true);
                drop(out);
                closing.wake.notify_all();
            }),
        };
        let reply = vike_execution::MountReply {
            mount_id: self.shared.mount_id,
            now,
            on_bar,
            strategy_now,
            apply: Box::new(apply),
        };
        if !(lane.mount_reply(reply).is_ok() && self.await_applied()) {
            return None;
        }
        self.shared.outbox().replayed.take()
    }

    /// The core's lane, waited for until the host attaches it (`RemoteHandle::attach`); `None` when the proxy went away
    /// first (the mount's end: its unmount, or a boot that never ran the core). Nothing else bounds the wait, and
    /// nothing needs to: the event in flight keeps the mount's gate shut, so the core mints nothing for it meanwhile.
    fn await_lane(&self) -> Option<&vike_execution::EventSender> {
        let mut out = self.shared.outbox();
        loop {
            // read under the outbox lock `attach` sets it under, so its wake-up is not lost
            if let Some(lane) = self.shared.lane.get() {
                return Some(lane);
            }
            if out.closing {
                return None;
            }
            out = self.shared.wake.wait(out).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// A reply that came before the host attached the core's lane (`RemoteHandle::attach`) is HELD for it
    /// ([`Self::await_lane`]: until the lane comes or the mount ends), its event still in flight: nothing is sent to the
    /// child meanwhile, so its next hook still follows this reply's consequences (the module root's in-process order)
    /// and a strategy cannot loop on an answer, and the mount's gate stays shut, so the core mints nothing for it. Once
    /// the lane came the queued MARKET events are dropped (the lossless ones stay, in order) and the full-queue flag
    /// cleared: nothing decided on them is replayed, and a queue that filled while the host held the lane back restarts
    /// nothing. The reply is handed to the core when it waited no longer than the spec's
    /// `RemoteSpec::held_reply_max_age`; otherwise each order it placed is answered rejected, only once the core took
    /// the spend ([`Self::spend_at_core`]), one at or below the core's last id at that moment as taken
    /// ([`Self::answer_unapplied`]: its ids stay spent), and the strategy re-decides on fresh events. One line per hold; `Ok(false)` when the proxy went
    /// away (nothing answered: no strategy hears it), `Err` as [`Self::hand_to_core`]'s.
    fn hold_for_lane(
        &self,
        calls: Vec<BrokerCall>,
        view: Option<FoldView>,
        on_bar: bool,
        floor: Option<OrderStrategyId>,
    ) -> Result<bool, Box<Refused>> {
        let started = Instant::now();
        #[cfg(test)]
        self.shared.holds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.await_lane().is_none() {
            return Ok(false);
        }
        let mut out = self.shared.outbox();
        let queued = out.events.len();
        out.events.retain(|p| p.hook.is_lossless());
        let dropped = (queued - out.events.len()) as u64 + std::mem::take(&mut out.dropped);
        out.overflow = false;
        drop(out);
        let held = started.elapsed();
        let (mount_id, waited_ms) = (&self.shared.mount_id, held.as_millis());
        let max_age = self.spec.held_reply_max_age;
        if held <= max_age {
            tracing::info!(target: TARGET, %mount_id, waited_ms, market_events_dropped = dropped,
                "sandboxed strategy replied before the core's lane was attached: held until it was");
            return self.hand_to_core(calls, view, on_bar, floor);
        }
        let Some(core_last) = self.spend_at_core(view.as_ref()) else { return Ok(false) };
        let not_sent = vike_model::RefusalOrder::NotSent.error_code();
        let (answered, unsent) =
            self.answer_unapplied(calls, view, floor, floor.max(core_last), not_sent);
        tracing::warn!(target: TARGET, %mount_id, answered, modifies_and_cancels_unsent = unsent,
            waited_ms, market_events_dropped = dropped, max_age_ms = max_age.as_millis(),
            "sandboxed strategy replied before the core's lane was attached and decided on a view older \
            than its max age: nothing applied, each order answered rejected");
        Ok(true)
    }

    /// Tell the core the ids a reply it never took spent (garbage, a hold past its age), before any of its orders is
    /// answered: a reply of no calls that only spends them ([`Self::apply_at_core`]), at the refused hook's `now`, once
    /// the core's lane is there ([`Self::await_lane`]: no answer goes out on a spend the core was never told). So no id
    /// the core mints for the mount on its own afterwards (a rebalance's child) is one the strategy heard `Rejected`:
    /// answers the core's last id as the spend found it ([`Replayed::core_last`]), or as last seen
    /// ([`Shared::core_ids_last`]) when the core was seen holding every id spent (its own mints), `None` when the core
    /// or the proxy is gone.
    fn spend_at_core(&self, view: Option<&FoldView>) -> Option<Option<OrderStrategyId>> {
        let lane = self.await_lane()?;
        let seen = self.shared.core_ids_last();
        // its counter only rises: one seen at or past every id spent needs no telling
        if self.spent.get().last() <= seen {
            return Some(seen);
        }
        let now = view.map_or(0, |v| v.now);
        self.apply_at_core(lane, Vec::new(), now, false, now).map(|replayed| replayed.core_last)
    }
}

/// A message the supervisor did not ask for, as the garbage it is.
fn unexpected(m: FromChild) -> End {
    End::Crash(Crash::Said(format!("garbage: unexpected {m:?}")))
}

/// The reader: frames from the child into the shared inbox, until the child is gone. The first frame is
/// the child's build ([`child_pipe::check_build`] against `ours`, `RemoteSpec::build`): another build is gone
/// before any message is decoded. A frame the inbox has no room for ([`flooded`]) is delivered as the child's end,
/// and the reader stops reading. With a shared ring, each delivery also pokes the ring's wait (`ring`), so a
/// supervisor asleep there reads its inbox at once (a state, a long reply's frame, the child's end).
fn spawn_reader(
    shared: Arc<Shared>,
    generation: u64,
    from_child: Box<dyn Read + Send>,
    ours: String,
    ring: Option<RingShmWake>,
) {
    let spawned = std::thread::Builder::new().name("vt-remote-read".into()).spawn(move || {
        let mut from_child = Counted { inner: from_child, bytes: 0 };
        let checked = child_pipe::check_build(&mut from_child, &ours, "the strategy process");
        from_child.bytes = 0;
        let mut inbound = match checked {
            Ok(()) => read_inbound(&mut from_child),
            Err(e) => gone(&e),
        };
        loop {
            let bytes = std::mem::take(&mut from_child.bytes);
            let mut out = shared.outbox();
            let mut ended = matches!(inbound, Inbound::Gone(_) | Inbound::Unusable(_));
            if let Some(why) = flooded(&out.inbox, bytes).filter(|_| !ended) {
                (inbound, ended) = (Inbound::Gone(Crash::Said(why)), true);
            }
            out.inbox.push_back((generation, inbound, bytes));
            out.idle = false;
            drop(out);
            shared.wake.notify_all();
            if let Some(ring) = &ring {
                ring.wake();
            }
            if ended {
                return;
            }
            inbound = read_inbound(&mut from_child);
        }
    });
    if let Err(e) = spawned {
        tracing::error!(target: TARGET, error = %e, "sandboxed strategy: the reader did not start");
    }
}

/// Why the child's next frame (`bytes` long) is one too many for `inbox`: [`INBOX_FRAMES_MAX`] deliveries or
/// [`INBOX_BYTES_MAX`] bytes the supervisor has not taken. Garbage, as an undecodable frame is.
fn flooded(inbox: &VecDeque<(u64, Inbound, usize)>, bytes: usize) -> Option<String> {
    let held = bytes + inbox.iter().map(|(_, _, b)| b).sum::<usize>();
    (inbox.len() >= INBOX_FRAMES_MAX || held > INBOX_BYTES_MAX).then(|| {
        format!(
            "garbage: {} frames ({held} bytes) its supervisor had not taken, over the inbox's \
             {INBOX_FRAMES_MAX} frames or {INBOX_BYTES_MAX} bytes",
            inbox.len() + 1
        )
    })
}

/// The child's pipe with its bytes counted: what each delivery in the inbox weighs.
struct Counted {
    inner: Box<dyn Read + Send>,
    bytes: usize,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n;
        Ok(n)
    }
}

/// The child's next message, fixed or msgpack, or why it is gone: a frame over [`protocol::CHILD_MAX_FRAME_LEN`] is
/// garbage, refused before anything is allocated ([`protocol::read_from_child`]'s capped read).
fn read_inbound(from_child: &mut impl Read) -> Inbound {
    match protocol::read_from_child(from_child) {
        Ok(m) => unusable_state(&m).map_or(Inbound::Message(m), Inbound::Unusable),
        Err(e) => gone(&e),
    }
}

/// Why a state the child sent cannot be kept: its bytes are not one msgpack value
/// (`vike_model::StrategyState::check`). Checked ONCE, as it arrives (the child sends a state only when its
/// bytes changed, so an unchanged state stays a byte compare there), on this reader thread, off the child's
/// hook path and off the fold. A scan, no document built: what the core saves (`RemoteStrategy`'s
/// `save_state`, the sidecar) and a restarted child loads is then msgpack.
fn unusable_state(message: &FromChild) -> Option<String> {
    let state = match message {
        FromChild::State { state: Some(state), .. } => state,
        FromChild::Opened(opened) => opened.state.as_ref()?,
        _ => return None,
    };
    let scanned = vike_model::StrategyState::check(state.bytes());
    scanned.err().map(|e| format!("the strategy's save_state is not valid msgpack: {e}"))
}

/// Why the child is gone, from the read that failed.
fn gone(e: &io::Error) -> Inbound {
    Inbound::Gone(match e.kind() {
        io::ErrorKind::UnexpectedEof => Crash::ProcessEnded,
        // Another build ([`child_pipe::check_build`]), in its own words.
        io::ErrorKind::Unsupported => Crash::Said(e.to_string()),
        io::ErrorKind::InvalidData => Crash::Said(format!("garbage: an undecodable frame: {e}")),
        _ => Crash::Said(format!("the pipe from the strategy broke: {e}")),
    })
}

/// The tail: [`read_reasons`] on a thread of its own.
fn spawn_tail(reasons: Box<dyn Read + Send>, tail: Arc<Mutex<VecDeque<u8>>>, mount_id: String) {
    let _ = std::thread::Builder::new()
        .name("vt-remote-tail".into())
        .spawn(move || read_reasons(reasons, &tail, &mount_id));
}

/// Read the child's stderr to its end: the last [`REASON_TAIL`] bytes kept in `tail` for a crash's
/// reason, and each line logged under `mount_id` (at most [`LOG_LINES_PER_WINDOW`] a window).
///
/// ⚠ The child's stderr is the ONLY way its log leaves the jail (no log file: a write channel past
/// it), the strategy file's own `tracing` events included. Kept only as a crash's tail, the spread
/// maker's edge-triggered `maker HOLDING` lines (its break-even refusal, with the numbers) never
/// reached the daemon's log, and a maker refusing by design read as a maker that was broken.
pub(super) fn read_reasons(mut reasons: impl Read, tail: &Mutex<VecDeque<u8>>, mount_id: &str) {
    let mut log =
        ChildLog { mount_id, line: Vec::new(), window: Instant::now(), logged: 0, dropped: 0 };
    let mut buffer = [0u8; 512];
    while let Ok(n) = reasons.read(&mut buffer) {
        if n == 0 {
            break;
        }
        {
            let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
            tail.extend(&buffer[..n]);
            let over = tail.len().saturating_sub(REASON_TAIL);
            tail.drain(..over);
        }
        log.push(&buffer[..n]);
    }
    log.flush();
    log.say_dropped();
}

/// The child's stderr, cut into lines and logged under its mount's id within the line budget.
struct ChildLog<'a> {
    mount_id: &'a str,
    line: Vec<u8>,
    window: Instant,
    logged: u32,
    dropped: u64,
}

impl ChildLog<'_> {
    fn push(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b'\n' {
                self.flush();
                continue;
            }
            if self.line.len() >= LOG_LINE_CAP {
                self.flush();
            }
            self.line.push(byte);
        }
    }

    fn flush(&mut self) {
        let text = String::from_utf8_lossy(&self.line).trim_end().to_string();
        self.line.clear();
        if text.is_empty() {
            return;
        }
        if self.window.elapsed() >= LOG_WINDOW {
            self.say_dropped();
            self.window = Instant::now();
            self.logged = 0;
        }
        if self.logged >= LOG_LINES_PER_WINDOW {
            self.dropped += 1;
            return;
        }
        self.logged += 1;
        tracing::info!(target: TARGET, mount_id = %self.mount_id, "sandboxed strategy: {text}");
    }

    fn say_dropped(&mut self) {
        if self.dropped > 0 {
            tracing::warn!(target: TARGET, mount_id = %self.mount_id, dropped = self.dropped,
                "sandboxed strategy: stderr lines over the log budget were dropped");
            self.dropped = 0;
        }
    }
}
