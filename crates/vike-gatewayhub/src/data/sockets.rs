//! **The `market-data sockets` line** (decision 0333): once [`FIRST_AFTER`] after the start and then every [`EVERY`],
//! ONE INFO line per venue whose market-data engines hold a connection, so an operator can tell which venue and class
//! each of the daemon's sockets is (from outside, `ss` shows a CDN's addresses). The numbers and the line are
//! `crates/vike-bridge-core/src/data_client/bus/engine/sockets.rs`'s `sockets_lines` (one read per engine, no frame
//! pays anything, no lock held while a line is written); what each number says is
//! `docs/ops/gatewayhub-the CI box.md`'s "What to look at after it starts (read-only)".

use std::time::Duration;

use vike_bridge_core::data_client::bus::engine::sockets::{every_engine_sockets, sockets_lines};

/// The first line, once the start's first holders (the tick pumps, the recorder's sessions) are on their engines.
const FIRST_AFTER: Duration = Duration::from_secs(60);

/// How often the line repeats: a venue's socket count moves when a symbol is added or a connection redials, and ten
/// minutes shows that within the hour at 144 lines a venue a day.
const EVERY: Duration = Duration::from_secs(600);

/// Start the thread, for the process's life. A thread that cannot be spawned is logged.
pub(crate) fn start() {
    let spawned = std::thread::Builder::new().name("gw-md-sockets".to_string()).spawn(|| {
        std::thread::sleep(FIRST_AFTER);
        loop {
            for line in sockets_lines(&every_engine_sockets()) {
                tracing::info!("vike-gatewayhub: {line}");
            }
            std::thread::sleep(EVERY);
        }
    });
    if let Err(e) = spawned {
        tracing::error!(error = %e, "vike-gatewayhub: the market-data sockets line did not start");
    }
}
