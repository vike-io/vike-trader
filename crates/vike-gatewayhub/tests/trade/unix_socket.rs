//! **The project's unix socket beside the loopback port** (decision 0025's amendment of 2026-11-27, the owner's
//! ruling): a trade server over a state directory listens on `<state_dir>/gatewayhub.sock`, owner-only, AND on its
//! port; a link that names the socket goes through it, and falls back to TCP for any reason it cannot (no file:
//! an older daemon; a stale file nobody listens on; a file that is not a socket); a link that names no socket (an
//! older tradehub) keeps TCP. A stale socket is replaced at the start, a live one or a foreign file never, and the
//! clean stop removes the daemon's own file. The handshake and the frames are the same bytes on both: a lease's
//! submit and its answer round-trip over either.
#![cfg(all(feature = "trade", unix))]

use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use vike_execution::ExecutionClient;
use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub::testkit::gateway::{TradeKit, fast_timings, trade_keys};
use vike_gatewayhub::testkit::trade::TradeLaneScript;
use vike_gatewayhub::testkit::trade_rig::{
    Rig, accepted, fast_trade_timings, order, rig, rig_with, start_args,
};
use vike_gatewayhub_client::client::GATEWAYHUB_SOCKET_FILE;
use vike_gatewayhub_client::client::{GatewayClient, GatewayLink};
use vike_gatewayhub_client::proto::AdapterReply;
use vike_gatewayhub_client::test_support::fake_trade_peer::{account, lane_with_capacity};
use vike_gatewayhub_client::trade::TradeLeaseBuilder;
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::stream::Transport;
use vike_log::poll::wait_until;
use vike_model::events::Event;
use vike_order_sessions::test_support::key;

const WAIT: Duration = Duration::from_secs(5);

/// A trade server over the state directory `dir`: it makes its unix socket there.
fn unix_rig(dir: &Path) -> Rig {
    rig_with(
        TradeLaneScript::new(&["binance"]),
        ServerConfig::PRODUCTION,
        TradeKit { state_dir: Some(dir.to_path_buf()), ..TradeKit::default() },
    )
}

fn socket_in(dir: &Path) -> PathBuf {
    dir.join(GATEWAYHUB_SOCKET_FILE)
}

/// A link whose TCP address answers nothing: whatever works over it went through the unix socket.
fn dead_tcp_link(socket: &Path) -> GatewayLink {
    GatewayLink::new("127.0.0.1:1", trade_keys())
        .with_timings(fast_timings())
        .with_unix_socket(Some(socket.to_path_buf()))
}

/// Open a lease over `link`, start the adapter, submit, let the adapter accept: the `OrderAccepted` reaches the core.
fn round_trip(rig: &Rig, link: GatewayLink, client_id: &str) {
    let (events, mut lane) = lane_with_capacity(64);
    let session = TradeLeaseBuilder::new(link, account(client_id), events)
        .with_timings(fast_trade_timings())
        .open()
        .expect("the lease opens");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    let mut exec = session.execution_client();
    exec.submit(&order("ux1"), &vike_order_sessions::test_support::table()).expect("written");
    assert!(wait_until(WAIT, || !adapter.calls().is_empty()), "the submit reached the adapter");
    assert!(adapter.emit(accepted("ux1")));
    let got = lane.collect_until(
        WAIT,
        1,
        |i| matches!(i.venue_event(), Some(Event::OrderAccepted(a)) if a.order_client_id == key("ux1")),
    );
    assert_eq!(got.len(), 1, "the answer came back to the core");
}

fn transport_of(link: &GatewayLink) -> Transport {
    GatewayClient::connect(link, Scope::Trade).expect("connects").transport()
}

#[test]
fn the_socket_is_owner_only_beside_the_port_and_the_clean_stop_removes_it() {
    let dir = tempfile::tempdir().expect("dir");
    let path = socket_in(dir.path());
    let mut rig = unix_rig(dir.path());
    assert!(wait_until(WAIT, || path.exists()), "the socket is made at the start");
    let meta = std::fs::symlink_metadata(&path).expect("meta");
    assert!(meta.file_type().is_socket());
    assert_eq!(meta.permissions().mode() & 0o777, 0o600, "owner-only");
    // The port still serves, unchanged.
    assert_eq!(transport_of(&rig.gw.trade_link()), Transport::Tcp);
    rig.gw.stop().expect("a clean stop");
    assert!(!path.exists(), "the clean stop removes the daemon's own socket");
}

#[test]
fn a_lease_goes_through_the_socket_and_round_trips_with_the_port_dead() {
    let dir = tempfile::tempdir().expect("dir");
    let rig = unix_rig(dir.path());
    let link = dead_tcp_link(&socket_in(dir.path()));
    assert!(wait_until(WAIT, || socket_in(dir.path()).exists()));
    assert_eq!(transport_of(&link), Transport::Unix);
    round_trip(&rig, link, "ux-unix");
}

/// An older tradehub: its link names no socket, so it dials the port of a daemon that listens on both.
#[test]
fn an_older_client_reaches_a_daemon_that_listens_on_both_over_tcp() {
    let dir = tempfile::tempdir().expect("dir");
    let rig = unix_rig(dir.path());
    let link = rig.gw.trade_link();
    assert_eq!(transport_of(&link), Transport::Tcp);
    round_trip(&rig, link, "ux-old-client");
}

/// An older gatewayhub (or one with no state directory) makes no socket: the link falls back to TCP.
#[test]
fn a_link_falls_back_to_tcp_when_there_is_no_socket_file() {
    let rig = rig();
    let dir = tempfile::tempdir().expect("dir");
    let link = rig.gw.trade_link().with_unix_socket(Some(socket_in(dir.path())));
    assert_eq!(transport_of(&link), Transport::Tcp);
    round_trip(&rig, link, "ux-old-server");
}

/// A stale socket nobody listens on (refused) and a file that is not a socket: TCP, every time.
#[test]
fn a_link_falls_back_to_tcp_when_nothing_answers_on_the_socket() {
    let rig = rig();
    let dir = tempfile::tempdir().expect("dir");
    let stale = socket_in(dir.path());
    drop(UnixListener::bind(&stale).expect("bind"));
    assert!(stale.exists(), "a crashed run's file");
    assert_eq!(transport_of(&rig.gw.trade_link().with_unix_socket(Some(stale))), Transport::Tcp);
    let plain = dir.path().join("plain-file");
    std::fs::write(&plain, b"not a socket").expect("write");
    assert_eq!(transport_of(&rig.gw.trade_link().with_unix_socket(Some(plain))), Transport::Tcp);
}

/// A crashed run's socket is replaced at the start (nothing answers on it), and the daemon is reached through it.
#[test]
fn a_stale_socket_from_a_crashed_run_is_replaced_at_the_start() {
    let dir = tempfile::tempdir().expect("dir");
    let path = socket_in(dir.path());
    drop(UnixListener::bind(&path).expect("bind"));
    assert!(path.exists(), "a crashed run's file");
    let rig = unix_rig(dir.path());
    // Its TCP port dead, a link reaches the daemon only through a socket it made in the stale one's place (an inode
    // number may be reused, so the answer is the proof, not the inode).
    let link = dead_tcp_link(&path);
    assert!(wait_until(WAIT, || GatewayClient::connect(&link, Scope::Trade).is_ok()));
    assert_eq!(transport_of(&link), Transport::Unix);
    drop(rig);
}

/// A socket another process listens on, and a file that is not a socket, are left as they are: the daemon serves TCP
/// alone, and its stop removes nothing that is not its own.
#[test]
fn a_live_socket_or_a_foreign_file_is_left_alone_and_the_port_serves() {
    let dir = tempfile::tempdir().expect("dir");
    let path = socket_in(dir.path());
    let other = UnixListener::bind(&path).expect("another listener");
    let before = std::fs::symlink_metadata(&path).expect("meta").ino();
    let mut rig = unix_rig(dir.path());
    assert_eq!(transport_of(&rig.gw.trade_link()), Transport::Tcp, "the port serves");
    rig.gw.stop().expect("a clean stop");
    let after = std::fs::symlink_metadata(&path).expect("still there");
    assert_eq!(after.ino(), before, "the other listener's socket was neither replaced nor removed");
    drop(other);

    let dir = tempfile::tempdir().expect("dir");
    let path = socket_in(dir.path());
    std::fs::write(&path, b"someone's file").expect("write");
    let mut rig = unix_rig(dir.path());
    assert_eq!(transport_of(&rig.gw.trade_link()), Transport::Tcp);
    rig.gw.stop().expect("a clean stop");
    assert_eq!(std::fs::read(&path).expect("kept"), b"someone's file");
}
