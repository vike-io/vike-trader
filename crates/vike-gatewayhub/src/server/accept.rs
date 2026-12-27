//! The listener: the accept loop, the connection cap, and the graceful stop.
//!
//! [`serve`] owns a bound loopback listener and runs until the stop flag the boot armed
//! (`vike_boot::stop::StopSignal::flag`, raised by SIGTERM, SIGINT or the stdio word) goes up. It is
//! deliberately unlike the datahub's `serve_inner`, whose loop "has no teardown at ALL" and whose
//! stop was always SIGKILL: this daemon holds venue sessions and credentials, and a stop must reach
//! every connection (a stream session writes its `Bye(ServerStopping)`, a running fetch is
//! cancelled), join their threads, and only then return, so the root can run its own teardown after.
//!
//! # How a blocked `accept` learns of the stop
//!
//! The std listener has no timeout and a signal handler may only store a bool, so a named watcher
//! thread (`gw-stop`) polls the flag every `vike_boot::stop::STOP_POLL` and, when it goes up, wakes the
//! accept loop with a connection to the listener's own (loopback) address. The loop sees its internal
//! `stopping` flag, drops that connection and leaves. The watcher repeats the wake until the loop has
//! really left, so one refused connect cannot strand it.
//!
//! # The unix socket beside the port
//!
//! A daemon that serves the trade class over a project state directory ALSO listens on the project's unix socket
//! (`crate::server::bind::bind_unix`, decision 0025's amendment of 2026-11-27), on a `gw-accept-unix` thread with the
//! same cap, registry and connection threads as the port: a connection is a connection whichever socket it came
//! in on, and the handshake and frames are the same bytes. The watcher wakes that accept too (a connect to the
//! socket), the drain waits for both loops' connections, and the socket file goes with its listener.
//!
//! # The connection cap
//!
//! A slot is taken BEFORE the thread is spawned and released by `Drop`
//! (`crate::server::stats::ServerStatisticsSlot`), so a burst of accepts cannot race the count past the cap and a
//! panicking connection thread cannot leak a place. Past the cap a connection is dropped WITHOUT a
//! reply: writing an error frame would spend a thread and an allocation on the peer that is already
//! exhausting them, and would answer an unauthenticated stranger.
//!
//! # Refusing to start unsafe
//!
//! No keys, no start (the tradehub's rule): a daemon that holds credentials and offers no
//! authentication would let any local process spend them. And a listener bound off-loopback is
//! refused here as well as at `crate::server::bind::bind_loopback`, so a root that bound its own socket
//! cannot serve on a public one.

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use vike_boot::stop::STOP_POLL;
#[cfg(feature = "trade")]
use vike_gatewayhub_client::proto::trade_compact_feature;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::stream::HubStream;
use vike_utility::mutex::lock;

use super::bind::check_listener;
use super::connection::handle_connection;
use super::ctl::ConnectionRegistry;
use super::features::{served_features, strategy_lane_features};
use super::lanes::ServerLanes;
use super::limits::ServerConfig;
use super::shared::ServerShared;
use super::stats::ServerStatistics;

/// How long a failed `accept` backs off, so a persistent fault (descriptor exhaustion) is a slow log
/// line and not a hot loop.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

/// Serve `listener` until `stop` is raised, then drain. Blocks the calling thread.
///
/// `keys` must hold at least one of the `Read` and `Write` keys. `lanes` are asked for their build
/// facts ONCE, here; the `Welcome` every connection gets is computed from them and never changes.
#[cfg_attr(not(feature = "trade"), expect(clippy::unit_arg))] // `TradeArg` is `()` without the trade feature
pub fn serve(
    listener: TcpListener,
    keys: HubKeys,
    lanes: ServerLanes,
    config: ServerConfig,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    serve_inner(listener, keys, lanes, config, TradeArg::default(), stop)
}

/// [`serve`] with the trade lane mounted: the same server, plus the `trade` class (`TradeOpen`, the arming
/// and preflight queries) over `setup`'s lane. The class is served only when the key set holds the Trade
/// key (`Scope::Trade`); without it the lane is NOT mounted, nothing trade-shaped is advertised and the
/// daemon says so once at start (absence of the key is the switch: fail closed).
#[cfg(feature = "trade")]
pub fn serve_with_trade(
    listener: TcpListener,
    keys: HubKeys,
    lanes: ServerLanes,
    config: ServerConfig,
    setup: super::trade::TradeSetup,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    serve_inner(listener, keys, lanes, config, Some(setup), stop)
}

/// What `serve_inner` is handed besides the common arguments: the trade lane's setup, or nothing at all in a
/// build without the `trade` feature.
#[cfg(feature = "trade")]
type TradeArg = Option<super::trade::TradeSetup>;
#[cfg(not(feature = "trade"))]
type TradeArg = ();

fn serve_inner(
    listener: TcpListener,
    keys: HubKeys,
    lanes: ServerLanes,
    config: ServerConfig,
    trade: TradeArg,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    #[cfg(not(feature = "trade"))]
    let () = trade;
    // The project's unix socket beside the port, for a daemon that serves the trade class over a state directory.
    #[cfg(feature = "trade")]
    let unix_dir = trade.as_ref().and_then(|setup| setup.state_dir.clone());
    #[cfg(not(feature = "trade"))]
    let unix_dir: Option<std::path::PathBuf> = None;
    if !keys.has(Scope::Read) && !keys.has(Scope::Write) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "vike-gatewayhub: no hub key is configured, so the daemon refuses to start: it holds \
             venue credentials and has no key-less mode (decision 0164, verdict 6)",
        ));
    }
    check_listener(&listener).map_err(io::Error::from)?;
    let local = listener.local_addr()?;

    let data_venues = lanes.data.venues();
    let rest = lanes.rest.facts();
    let mut features = served_features(&data_venues, &rest);
    features.extend(strategy_lane_features(lanes.data.as_ref()));
    // The refusal frame and the stream refusal classes, to a client that says it reads them: a BUILD fact. Not in
    // the client's `KNOWN_FEATURES`, which its test peers advertise whole and which never read the client's word.
    features.push(vike_hub_protocol::features::FEATURE_REFUSAL_FRAME.to_string());
    #[cfg(feature = "trade")]
    let (features, trade_hub, trade_compact, key_store) = {
        let mut features = features;
        // The program this daemon runs, advertised with the trade strings: a tradehub of the same program speaks
        // the lease's compact form (`vike_gatewayhub_client::proto::FEATURE_TRADE_COMPACT_PREFIX`).
        let mut compact = None;
        let mut key_store = None;
        let hub = match trade {
            Some(setup) if keys.has(Scope::Trade) => {
                compact = setup.build.as_deref().map(trade_compact_feature);
                key_store = setup.settings_dir.clone();
                Some(super::trade::build_hub(setup, &config))
            }
            Some(_) => {
                tracing::warn!(
                    "vike-gatewayhub: a trade lane is configured but no Trade key is held; the trade class is NOT served (nothing trade-shaped is advertised)"
                );
                None
            }
            None => None,
        };
        if let Some(hub) = &hub {
            features.extend(super::features::trade_features(&hub.venues()));
            features.extend(compact.clone());
        }
        (features, hub, compact, key_store)
    };
    #[cfg(not(feature = "trade"))]
    let (trade_compact, key_store) = (None, None);
    let unix = unix_listener(unix_dir.as_deref());
    tracing::info!(
        addr = %local,
        unix = ?unix_path_of(unix.as_ref()),
        keys = ?keys,
        features = ?features,
        "vike-gatewayhub: serving (AUTHENTICATION REQUIRED; the `Debug` of the keys reports presence only)"
    );
    let shared = Arc::new(ServerShared {
        keys,
        lanes,
        features,
        data_venues,
        rest,
        config,
        stats: ServerStatistics::new(),
        registry: ConnectionRegistry::new(),
        credentialed_sessions: super::stream::CredentialedStreamSessions::default(),
        #[cfg(feature = "trade")]
        trade: trade_hub,
        key_store,
        trade_compact,
    });

    let stopping = Arc::new(AtomicBool::new(false));
    let accept_done = Arc::new(AtomicBool::new(false));
    let handles: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
    let (unix_path, unix_accept) = spawn_unix_accept(unix, &shared, &stopping, &handles)?;
    let watcher = spawn_watcher(
        local,
        unix_path,
        stop,
        Arc::clone(&stopping),
        Arc::clone(&accept_done),
        unix_accept.as_ref().map(|(_, done)| Arc::clone(done)),
    )?;

    for incoming in listener.incoming() {
        if stopping.load(Ordering::SeqCst) {
            break;
        }
        match incoming {
            Ok(stream) => admit(&shared, stream.into(), &handles),
            Err(e) => {
                tracing::warn!(error = %e, "vike-gatewayhub: accept failed, continuing");
                std::thread::sleep(ACCEPT_BACKOFF);
            }
        }
    }
    accept_done.store(true, Ordering::SeqCst);
    // The unix loop leaves on the watcher's wake; its listener (and the socket file) goes with it.
    if let Some((accept, _)) = unix_accept {
        let _ = accept.join();
    }
    let handles = std::mem::take(&mut *lock(&handles));

    // The drain: tell every connection, wait for the threads, join what finished.
    tracing::info!(connections = shared.registry.len(), "vike-gatewayhub: stopping");
    shared.registry.stop_all();
    // Two steps inside the one budget: the polite interrupt gets the first half, and whatever is still
    // running (a writer blocked on a peer that stopped reading) has its socket cut for the second.
    let budget = shared.config.timings.stop_drain;
    let started = Instant::now();
    let mut cut = false;
    while !handles.iter().all(JoinHandle::is_finished) && started.elapsed() < budget {
        if !cut && started.elapsed() >= budget / 2 {
            shared.registry.hard_close_all();
            cut = true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut left_behind = 0usize;
    for handle in handles {
        if handle.is_finished() {
            let _ = handle.join();
        } else {
            left_behind += 1;
        }
    }
    if left_behind > 0 {
        tracing::warn!(
            left_behind,
            "vike-gatewayhub: connection threads still inside a venue call at the end of the stop \
             budget; they end when the call returns"
        );
    }
    // The trade sessions outlive their connections, so they end here: every lease said goodbye above, now
    // the adapters are detached (a resting order is not cancelled: that is the client's own sweep).
    #[cfg(feature = "trade")]
    if let Some(hub) = &shared.trade {
        hub.shutdown();
    }
    let _ = watcher.join();
    tracing::info!("vike-gatewayhub: stopped");
    Ok(())
}

/// Take one accepted connection: a place under the cap, a registration with the stop, a `gw-conn` thread.
fn admit(shared: &Arc<ServerShared>, stream: HubStream, handles: &Mutex<Vec<JoinHandle<()>>>) {
    let slot = shared.stats.connections.enter();
    if shared.stats.connections.get() > shared.config.limits.max_connections {
        tracing::warn!(
            peer = ?stream.peer_addr(),
            transport = stream.transport().word(),
            cap = shared.config.limits.max_connections,
            "vike-gatewayhub: connection REFUSED - already at the connection cap; dropping \
             without a reply"
        );
        return;
    }
    let socket = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "vike-gatewayhub: could not clone an accepted socket; dropping it");
            return;
        }
    };
    let Some((control, registration)) = shared.registry.register(socket) else {
        return;
    };
    let mut handles = lock(handles);
    handles.retain(|h| !h.is_finished());
    let for_thread = Arc::clone(shared);
    let spawned = std::thread::Builder::new().name("gw-conn".into()).spawn(move || {
        let _slot = slot;
        let _registration = registration;
        handle_connection(&for_thread, stream, control);
    });
    match spawned {
        Ok(handle) => handles.push(handle),
        Err(e) => {
            tracing::warn!(error = %e, "vike-gatewayhub: could not spawn a connection thread")
        }
    }
}

#[cfg(unix)]
type UnixListening = super::bind::UnixSocketListener;
/// No platform socket: nothing is ever bound.
#[cfg(not(unix))]
type UnixListening = std::convert::Infallible;

/// The project's unix socket under `dir`, or `None` with the reason logged: the daemon then serves TCP alone.
fn unix_listener(dir: Option<&std::path::Path>) -> Option<UnixListening> {
    let dir = dir?;
    #[cfg(unix)]
    {
        match super::bind::bind_unix(dir) {
            Ok(listener) => Some(listener),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "vike-gatewayhub: no unix socket in {}; serving loopback TCP alone (the tradehub dials TCP)",
                    dir.display()
                );
                None
            }
        }
    }
    #[cfg(not(unix))]
    {
        tracing::info!(
            "vike-gatewayhub: this platform has no unix sockets; serving loopback TCP alone ({})",
            dir.display()
        );
        None
    }
}

/// The socket's path, for the start's log line.
#[cfg(unix)]
fn unix_path_of(unix: Option<&UnixListening>) -> Option<std::path::PathBuf> {
    unix.map(|listening| listening.path().to_path_buf())
}
#[cfg(not(unix))]
fn unix_path_of(unix: Option<&UnixListening>) -> Option<std::path::PathBuf> {
    unix.map(|never| match *never {})
}

/// The unix accept loop and the flag it raises when it has left; `(None, None)` with no socket.
type UnixAccept = (Option<std::path::PathBuf>, Option<(JoinHandle<()>, Arc<AtomicBool>)>);

fn spawn_unix_accept(
    unix: Option<UnixListening>,
    shared: &Arc<ServerShared>,
    stopping: &Arc<AtomicBool>,
    handles: &Arc<Mutex<Vec<JoinHandle<()>>>>,
) -> io::Result<UnixAccept> {
    let Some(unix) = unix else { return Ok((None, None)) };
    #[cfg(not(unix))]
    {
        let _ = (shared, stopping, handles);
        match unix {}
    }
    #[cfg(unix)]
    {
        let path = unix.path().to_path_buf();
        let done = Arc::new(AtomicBool::new(false));
        let (shared, stopping, handles, left) =
            (Arc::clone(shared), Arc::clone(stopping), Arc::clone(handles), Arc::clone(&done));
        let accept = std::thread::Builder::new().name("gw-accept-unix".into()).spawn(move || {
            for incoming in unix.listener().incoming() {
                if stopping.load(Ordering::SeqCst) {
                    break;
                }
                match incoming {
                    Ok(stream) => admit(&shared, stream.into(), &handles),
                    Err(e) => {
                        tracing::warn!(error = %e, "vike-gatewayhub: unix accept failed, continuing");
                        std::thread::sleep(ACCEPT_BACKOFF);
                    }
                }
            }
            // The socket file goes before the flag: a stop that returned has removed it.
            drop(unix);
            left.store(true, Ordering::SeqCst);
        })?;
        Ok((Some(path), Some((accept, done))))
    }
}

/// The stop watcher. See the module doc.
fn spawn_watcher(
    local: SocketAddr,
    unix_path: Option<std::path::PathBuf>,
    stop: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    accept_done: Arc<AtomicBool>,
    unix_done: Option<Arc<AtomicBool>>,
) -> io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name("gw-stop".into()).spawn(move || {
        while !stop.load(Ordering::SeqCst) && !accept_done.load(Ordering::SeqCst) {
            std::thread::sleep(STOP_POLL);
        }
        if accept_done.load(Ordering::SeqCst) {
            return;
        }
        stopping.store(true, Ordering::SeqCst);
        let unix_left = || unix_done.as_ref().is_none_or(|done| done.load(Ordering::SeqCst));
        // Wake each blocked accept, and keep waking it until it has left.
        while !accept_done.load(Ordering::SeqCst) || !unix_left() {
            if !accept_done.load(Ordering::SeqCst) {
                let _ = TcpStream::connect_timeout(&local, Duration::from_secs(1));
            }
            #[cfg(unix)]
            if !unix_left()
                && let Some(path) = &unix_path
            {
                let _ = vike_hub_protocol::stream::connect_unix_bounded(path);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        #[cfg(not(unix))]
        let _ = unix_path;
    })
}

#[cfg(test)]
#[path = "accept_tests.rs"]
mod accept_tests;
