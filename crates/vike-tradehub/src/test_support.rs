//! The paper node the hub tests stand up, compiled under `cfg(test)` and the `test-support` feature only:
//! `vike-trader`'s and `vike-mcp`'s DEV edges and this crate's self dev-dependency turn it on, and the shipped daemon
//! never compiles it.
//!
//! [`spawn_paper_node`] mounts the outcome-token maker (`vike_tradehub_core::test_support::paper_maker`) on a PAPER
//! core and serves it with this crate's REAL [`crate::server::serve`] and [`crate::publish`] on an ephemeral
//! loopback port. Those crates carried six copies of it until 2026-12-10; what differed between them (the keys and
//! their device list, a settings source, a stamped identity and its mount rows) is a parameter here. A test whose
//! node differs otherwise (no command sink, its own limits, link policy or listener) keeps its own spawner.

use std::net::{SocketAddr, TcpListener};

use vike_core::LiveBroker;
use vike_hub_protocol::auth::HubKeys;
use vike_market_making::MakerParamError;
use vike_model::Strategy;
use vike_model::params::Params;
use vike_tradehub_client::wire::{HubIdentityWire, MountViewWire};
use vike_tradehub_core::StrategyCorePaper;

use crate::publish::{self, PublisherHandle};
use crate::server::{self, settings::SettingsShowSource};

/// Far-future resolution so the A-S horizon is positive.
const RESOLUTION_TIMESTAMP: i64 = 3_000_000_000;

/// A PAPER node on `venue`/`token`, served on `127.0.0.1:0` with the core's `CommandSink` threaded in (control
/// ENABLED). `from_params` is the maker's reader (`vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params`:
/// no library may name the strategy-lab crate). `keys` are the node's keys and the device list it admits by;
/// `settings` the store a settings write lands in; `identity` and `mounts` what the publisher stamps into every
/// frame (`None` and empty are [`publish::spawn`]'s). No account-admin source and no datahub advertisement.
///
/// Hold the returned mount for the case's lifetime. The publisher is for a test that acts on a NODE-side event
/// (a subscription registering) rather than on a clock.
pub fn spawn_paper_node<S: for<'a> Strategy<LiveBroker<'a>> + Send + 'static>(
    from_params: fn(&Params) -> Result<S, MakerParamError>,
    venue: vike_model::Venue,
    token: &str,
    keys: HubKeys,
    settings: Option<SettingsShowSource>,
    identity: Option<HubIdentityWire>,
    mounts: Vec<MountViewWire>,
) -> (StrategyCorePaper, SocketAddr, PublisherHandle) {
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        from_params,
        venue,
        token,
        Some(RESOLUTION_TIMESTAMP),
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let publisher =
        publish::spawn_with_mounts(mount.handle.snapshot_cell(), identity, mounts, Vec::new());
    let serving = publisher.clone();
    let commands = Some(mount.handle.command_sink());
    std::thread::Builder::new()
        .name("th-paper-node".into())
        .spawn(move || {
            let _ = server::serve(
                listener,
                serving,
                keys,
                commands,
                server::control::ControlLimitsConfig::default(),
                settings,
                None,
                None,
            );
        })
        .expect("spawn th-paper-node thread");
    (mount, addr, publisher)
}

/// The catalog word of a kept error (`vike_errors_table::entry_of`), `None` for none or an id this build's table does not
/// know: what a test compares a typed refusal on a row with.
#[must_use]
pub fn kept_word(error: Option<&vike_errors::KeptError>) -> Option<&'static str> {
    vike_errors_table::entry_of(vike_errors::HubKey::LOCAL, error?.id()).map(|entry| entry.word)
}
