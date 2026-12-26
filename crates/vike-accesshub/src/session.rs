//! **One MCP session**: its own `vike_mcp::Server`, served by `vike_mcp::serve` on a thread of its own over a pipe, as
//! the stdio server is served over stdin. A message goes into the pipe as one line; each line the server writes back is
//! routed to the HTTP request that waits on its JSON-RPC `id` ([`Session::request`]).
//!
//! Closing the pipe ([`Session::close`]) is the stdio server's end of input: it answers what it started, then ends, and
//! every request still waiting is let go ([`Sent::Waiting`]'s receiver disconnects).
//!
//! The pipe holds at most [`PIPE_LINES`] lines the server has not read (it reads no further line while an inline
//! request is unanswered): one more is refused ([`Unsent::Full`]) and queued nowhere, so a client flooding a busy
//! session grows nothing here. The session's place among its user's ([`UserHold`]) is held by its server's thread and
//! given back when that thread ends, a run still answering after the pipe closed included.

use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;
use vike_hub_protocol::pass::Caller;
use vike_utility::mutex::lock;

use crate::door::UserHold;

/// The most lines the pipe holds that its server has not read yet.
pub(crate) const PIPE_LINES: usize = 16;

/// The requests waiting on an answer, by their id's JSON text; `open` is false once the session's server ended.
struct Waiters {
    open: bool,
    by_id: HashMap<String, Sender<Vec<u8>>>,
}

/// One session: whose it is, the pipe into its server, the requests waiting on it.
pub(crate) struct Session {
    /// The caller whose pass opened it: only that caller reaches it again.
    pub(crate) caller: Caller,
    /// The pipe's sending end; `None` once closed.
    input: Mutex<Option<SyncSender<Vec<u8>>>>,
    waiters: Arc<Mutex<Waiters>>,
    last_used: Mutex<Instant>,
}

/// What [`Session::request`] did with a request.
pub(crate) enum Sent {
    /// Sent: its answer arrives here, one line; a disconnect is a session that ended first.
    Waiting(Receiver<Vec<u8>>),
    /// A request with this id is already waiting in this session.
    Duplicate,
    /// The pipe is full ([`Unsent::Full`]): not sent, nothing waits on it.
    Full,
    /// The session's server has ended.
    Gone,
}

/// Why [`Session::send`] took no line.
pub(crate) enum Unsent {
    /// The pipe holds [`PIPE_LINES`] lines its server has not read: nothing was queued.
    Full,
    /// The session is closed, or its server ended.
    Gone,
}

impl Session {
    /// A session for `caller` over `server`, its thread started, holding `hold` until that thread ends.
    ///
    /// # Errors
    /// No thread could be started.
    pub(crate) fn open(
        caller: Caller,
        mut server: vike_mcp::Server,
        hold: UserHold,
    ) -> io::Result<Arc<Session>> {
        Session::serving(caller, hold, move |reader, writer| {
            vike_mcp::serve(reader, writer, &mut server)
        })
    }

    /// [`Session::open`] with `serve` as its server's loop over the pipe: a test serves one that reads nothing.
    fn serving(
        caller: Caller,
        hold: UserHold,
        serve: impl FnOnce(BufReader<Pipe>, Router) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Arc<Session>> {
        let (input, pipe) = mpsc::sync_channel::<Vec<u8>>(PIPE_LINES);
        let waiters = Arc::new(Mutex::new(Waiters { open: true, by_id: HashMap::new() }));
        let routes = Arc::clone(&waiters);
        std::thread::Builder::new().name("accesshub-sess".into()).spawn(move || {
            // The user's place, given back only when this thread ends.
            let _hold = hold;
            let reader = BufReader::new(Pipe { lines: pipe, held: Vec::new(), at: 0 });
            let writer = Router { line: Vec::new(), waiters: Arc::clone(&routes) };
            if let Err(e) = serve(reader, writer) {
                tracing::warn!(error = %e, "accesshub: a session's server ended on an error");
            }
            let mut ended = lock(&routes);
            ended.open = false;
            ended.by_id.clear();
        })?;
        let input = Mutex::new(Some(input));
        Ok(Arc::new(Session { caller, input, waiters, last_used: Mutex::new(Instant::now()) }))
    }

    /// Send the request `line` (one line, newline included) whose id's JSON text is `id`.
    pub(crate) fn request(&self, id: &str, line: Vec<u8>) -> Sent {
        let (answer, waiting) = mpsc::channel();
        {
            let mut waiters = lock(&self.waiters);
            if !waiters.open {
                return Sent::Gone;
            }
            if waiters.by_id.contains_key(id) {
                return Sent::Duplicate;
            }
            // Registered BEFORE the line goes in, so an answer cannot overtake its waiter.
            waiters.by_id.insert(id.to_string(), answer);
        }
        if let Err(unsent) = self.send(line) {
            lock(&self.waiters).by_id.remove(id);
            return match unsent {
                Unsent::Full => Sent::Full,
                Unsent::Gone => Sent::Gone,
            };
        }
        Sent::Waiting(waiting)
    }

    /// Send a notification or a response `line`, which nothing waits on; never blocks.
    pub(crate) fn send(&self, line: Vec<u8>) -> Result<(), Unsent> {
        *lock(&self.last_used) = Instant::now();
        let input = lock(&self.input);
        let input = input.as_ref().ok_or(Unsent::Gone)?;
        input.try_send(line).map_err(|e| match e {
            TrySendError::Full(_) => Unsent::Full,
            TrySendError::Disconnected(_) => Unsent::Gone,
        })
    }

    /// Stop waiting on `id` (the client cancelled it): its request is let go.
    pub(crate) fn forget(&self, id: &str) {
        lock(&self.waiters).by_id.remove(id);
    }

    /// Close the pipe: the server answers what it started, then ends.
    pub(crate) fn close(&self) {
        lock(&self.input).take();
    }

    /// Whether the session still takes messages: its pipe open and its server running.
    pub(crate) fn is_open(&self) -> bool {
        lock(&self.waiters).open && lock(&self.input).is_some()
    }

    /// Whether, at `now`, it has taken no message for `idle` with no request waiting: a long run keeps it open.
    pub(crate) fn idle_past(&self, now: Instant, idle: std::time::Duration) -> bool {
        lock(&self.waiters).by_id.is_empty() && now.duration_since(*lock(&self.last_used)) >= idle
    }
}

/// The pipe's reading end, as the server's input.
struct Pipe {
    lines: Receiver<Vec<u8>>,
    held: Vec<u8>,
    at: usize,
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.held.len() {
            match self.lines.recv() {
                Ok(next) => (self.held, self.at) = (next, 0),
                Err(_) => return Ok(0), // the pipe closed: the server's end of input
            }
        }
        let n = buf.len().min(self.held.len() - self.at);
        buf[..n].copy_from_slice(&self.held[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The server's output: each whole line goes to the request waiting on its id.
struct Router {
    line: Vec<u8>,
    waiters: Arc<Mutex<Waiters>>,
}

impl Router {
    fn route(&self, line: &[u8]) {
        // shortcut: a line with no id (a notification the server sends of its own) reaches no client; the stdio
        // server sends none today. A GET /mcp stream would carry them, when one is needed.
        let Some(id) = serde_json::from_slice::<Value>(line)
            .ok()
            .and_then(|m| m.get("id").map(Value::to_string))
        else {
            return;
        };
        if let Some(waiter) = lock(&self.waiters).by_id.remove(&id) {
            let _ = waiter.send(line.to_vec());
        }
    }
}

impl Write for Router {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.line.extend_from_slice(buf);
        while let Some(end) = self.line.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.line.drain(..=end).collect();
            self.route(line.trim_ascii_end());
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
