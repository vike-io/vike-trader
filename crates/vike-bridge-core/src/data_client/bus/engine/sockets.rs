//! **What an engine holds, read in one step, and its venue's `market-data sockets` line** (decision 0333). From outside
//! (`ss`) most of a venue's sockets are a CDN's addresses: only the engine knows which venue and class each connection
//! is.
//!
//! - [`DataClientBusEngine::sockets`] reads one engine: per class the connections carrying it and its streams, under
//!   the engine's own locks, let go before the caller says anything. A borrowed connection (a `Borrowed` row: the
//!   venue's exec side's) counts 1 while it carries a stream. The totals since the engine's start are counted per
//!   dial, per session end and per REST seed asked, never per frame.
//! - [`every_engine_sockets`] reads every engine of the process: each joins at its construction as a weak entry, gone
//!   with its engine (an account's engine on alpaca, ig or oanda goes with its last session, its totals with it).
//! - [`sockets_lines`] is the line, one per venue holding a connection: a pure function over the reads, which the
//!   gatewayhub logs (`crates/vike-gatewayhub/src/data/sockets.rs`).

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};

use vike_data::market_data_limits::MarketDataClass;
use vike_model::Venue;
use vike_utility::mutex::lock;

use super::{DataClientBusEngine, DataClientBusVenue, Inner};

/// One engine's holdings and its totals since its start ([`DataClientBusEngine::sockets`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataClientBusSockets {
    pub venue: Venue,
    /// Its one connection is the venue's exec side's (a `Borrowed` row).
    pub borrowed: bool,
    /// Per class, in [`MarketDataClass::index`] order: the connections carrying it, and its streams.
    pub classes: [(usize, usize); 4],
    /// Its connections, every class together (a connection carrying several classes counts once).
    pub connections: usize,
    /// The row's `max_connections` (`None`: the row has none).
    pub max_connections: Option<usize>,
    /// Its dials (a reconnect's and a `Reopen` row's included; a poll and a borrowed connection dial nothing).
    pub dials: u64,
    /// Its sessions that ended: a fault, a watchdog, an announced close, a failed dial.
    pub endings: u64,
    /// The REST book seeds it asked (a `Rest` row's; a `Resubscribe` row seeds by re-subscribing, a snapshot stream on
    /// its own frames).
    pub seeds: u64,
}

/// An engine as the process's list reads it, without its venue type.
trait Sockets: Send + Sync {
    fn sockets(&self) -> DataClientBusSockets;
}

/// Every engine of the process (the module doc).
static ENGINES: Mutex<Vec<Weak<dyn Sockets>>> = Mutex::new(Vec::new());

/// `inner` joins the process's list, at its construction; an entry whose engine is gone leaves it.
pub(super) fn register<V: DataClientBusVenue>(inner: &Arc<Inner<V>>) {
    let mut engines = lock(&ENGINES);
    engines.retain(|engine| engine.strong_count() > 0);
    engines.push(Arc::downgrade(inner) as Weak<dyn Sockets>);
}

/// Every engine of the process, each read in one step ([`DataClientBusEngine::sockets`]); the list's lock is let go
/// before any engine's is taken.
#[must_use]
pub fn every_engine_sockets() -> Vec<DataClientBusSockets> {
    let engines: Vec<Arc<dyn Sockets>> = {
        let mut engines = lock(&ENGINES);
        engines.retain(|engine| engine.strong_count() > 0);
        engines.iter().filter_map(Weak::upgrade).collect()
    };
    engines.iter().map(|engine| engine.sockets()).collect()
}

impl<V: DataClientBusVenue> Sockets for Inner<V> {
    fn sockets(&self) -> DataClientBusSockets {
        let mut classes = [(0, 0); 4];
        let mut add = |held: [usize; 4]| {
            for (class, streams) in classes.iter_mut().zip(held) {
                class.0 += usize::from(streams > 0);
                class.1 += streams;
            }
            usize::from(held.iter().any(|&streams| streams > 0))
        };
        let connections = match &self.borrowed {
            Some(borrowed) => add(borrowed.held_per_class()),
            None => {
                let state = lock(&self.state);
                state
                    .conns
                    .iter()
                    .map(|conn| {
                        let mut held = [0; 4];
                        for stream in lock(&conn.shared).streams.values() {
                            held[stream.class.index()] += 1;
                        }
                        add(held)
                    })
                    .sum()
            }
        };
        DataClientBusSockets {
            venue: V::VENUE,
            borrowed: self.borrowed.is_some(),
            classes,
            connections,
            max_connections: self.limits.max_connections,
            dials: self.dials.load(Ordering::Relaxed),
            endings: self.endings.load(Ordering::Relaxed),
            seeds: self.seeds_asked.load(Ordering::Relaxed),
        }
    }
}

impl<V: DataClientBusVenue> DataClientBusEngine<V> {
    /// What this engine holds now and its totals since its start, read in one step (the module doc).
    #[must_use]
    pub fn sockets(&self) -> DataClientBusSockets {
        Sockets::sockets(&*self.inner)
    }
}

/// **The `market-data sockets` lines**: one per venue whose engines hold a connection, in venue word order, a venue's
/// engines summed (hyperliquid's two networks, an account's engine each on alpaca, ig and oanda). Per class
/// `connections/streams`, then the connections (`borrowed` where they are the exec side's), the row's most (`none`:
/// no ceiling) and the totals since start.
#[must_use]
pub fn sockets_lines(engines: &[DataClientBusSockets]) -> Vec<String> {
    let mut venues: BTreeMap<&'static str, DataClientBusSockets> = BTreeMap::new();
    for engine in engines {
        venues
            .entry(engine.venue.word())
            .and_modify(|sum| {
                for (class, more) in sum.classes.iter_mut().zip(engine.classes) {
                    class.0 += more.0;
                    class.1 += more.1;
                }
                sum.borrowed |= engine.borrowed;
                sum.connections += engine.connections;
                sum.dials += engine.dials;
                sum.endings += engine.endings;
                sum.seeds += engine.seeds;
            })
            .or_insert(*engine);
    }
    venues
        .into_iter()
        .filter(|(_, sum)| sum.connections > 0)
        .map(|(venue, sum)| {
            let classes: Vec<String> = MarketDataClass::ALL
                .iter()
                .map(|class| {
                    let (connections, streams) = sum.classes[class.index()];
                    format!("{}={connections}/{streams}", class.word())
                })
                .collect();
            let borrowed = if sum.borrowed { " borrowed" } else { "" };
            let max = sum.max_connections.map_or_else(|| "none".to_string(), |m| m.to_string());
            format!(
                "market-data sockets venue={venue} {} connections={}{borrowed} max={max} dials={} endings={} \
                 seeds={}",
                classes.join(" "),
                sum.connections,
                sum.dials,
                sum.endings,
                sum.seeds
            )
        })
        .collect()
}
