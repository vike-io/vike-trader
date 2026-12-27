//! The PRICE hop, measured: what the two hops of the strategy lane add between a venue pump's sink call in
//! the gatewayhub and the tradehub's consumer sink (B.11, M3 of the wave-2 plan).
//!
//! The path under test, every part REAL but the venue: a scripted venue client in a gatewayhub on loopback
//! (`DataLaneScript`, the testkit) -> its wire sink, the call a pump makes -> the tube's per-session queue
//! and writer (hop 1, `serde_json` out) -> the datahub's `DataClientStream` reader and `FeedBroker` ->
//! `DataClientSinkRouting` -> the strategy hub's session queue and writer (hop 2, `serde_json` out again) -> the
//! tradehub's `DataClientStrategyLane` reader (`serde_json` in) -> its consumer sink, where the harness stamps the
//! landing. Both sockets are loopback; both sides are in this process.
//!
//! # The baselines
//!
//! The same payload with no hop in it, two ways, so the paired difference can be read against either:
//! `*_sink_direct` calls the consumer sink on the sending thread (what a venue pump does today when the
//! mount owns the feed: the cost of the sink call and nothing else), and `*_sink_handoff` sends the payload
//! down a channel to a thread that makes the call (the same, plus one thread wake). The hop's cost is
//! `HOP-LATENCY-DELTA`'s difference of quantiles against each.
//!
//! # Not a gate
//!
//! `#[ignore]`d and print-only, in the style of `crates/vike-gatewayhub/tests/hop_latency.rs`: it asserts
//! NOTHING about time (the owner's ruling, D9: measure and publish, no CI ceiling; the target is +1 ms p99
//! for prices, both hops together). A short, non-ignored run asserts only that every sample of a small cell
//! LANDED, so a rotted harness is red.
//!
//! ```text
//! LANE=laneN just the CI box <branch> cargo test -p vike-datahub --test price_hop --release \
//!     -- --ignored --nocapture
//! ```
//!
//! Numbers compare only on one quiet box (the coordinator's the latency box lane, `crates/vike-core/CLAUDE.md`'s
//! "Measuring a hot-path change honestly"); a shared box's numbers are a smoke.
//!
//! # The legs and shapes
//!
//! Two verbs, `quote` and `trade` (both lossless, so a lag is a longer wait and never a conflated frame),
//! each in five shapes: paced (the queue empty), the open-loop rates of the measured group maxima
//! (`rate2056` is Binance perp trades, `rate3716` is Polymarket, the busiest feed), and a 16- and a
//! 128-deep burst. `trade_gateway_to_strat_shared` repeats the trade cell with the market-data hub's and the
//! recorder's holders subscribed to the SAME keys, so hop 1's session and the venue client's sink are shared
//! with them and `DataClientSinkRouting` makes three sink calls per frame (the shared-session case). `emit_*` in
//! the line is what the venue pump's sink call cost (it must never wait for a consumer).
//!
//! **The keyed cells** (decision 0193, acceptance A9) repeat the quote path for a CREDENTIALED venue
//! (`KEYED`, OANDA's shape: a `cs_venue=` session under the control key, quotes only). Three cells, in the
//! order they are run: the venue as it was BEFORE the broker shared it (`quote_keyed_gateway_to_strat_per_holder`,
//! `DataClientBrokerSharing::PerHolder`: the venue client delivering straight into the strategy lane's sink); the strategy
//! lane alone on the shared client (`quote_keyed_gateway_to_strat`), whose delta against the first is what
//! the move to the broker's routing costs every quote; and with the market data and recorder holders on the same
//! keys (`quote_keyed_gateway_to_strat_shared`), whose delta against the second is what the new holders cost
//! the strategy's hop.
//!
//! Not measured here: an anchor frame of ~44 KB beside the quotes (head of line), and a stalled reader (the
//! slow-consumer drills of `tests/strategy_lane.rs`).

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use vike_data::DataClientBuilder;

use vike_data::{DataClient, DataClientSink, HistoryStore, HistoryStoreMemory, RecordingSink};
use vike_datahub::feeds::{DataClientBrokerHolder, DataClientBrokerSharing, FeedBroker};
use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
use vike_datahub::strat::{StrategyLane, StrategyLaneLimits};
use vike_datahub_client::strat::{
    DataClientStrategyLane, StrategyLaneTimings, StreamOpenerStrategyLane,
};
use vike_gatewayhub::testkit::data::{DataCall, DataLaneScript, ScriptedSession};
use vike_gatewayhub::testkit::events::{quote, trade};
use vike_gatewayhub::testkit::gateway::LoopbackGateway;
use vike_gatewayhub::testkit::rest::RestLaneScript;
use vike_gatewayhub_client::opener::StreamOpenerGateway;
use vike_hub_protocol::auth::HubKeys;
use vike_market_stream::market::DataClientStream;
use vike_marketdata::{Bar, L2Book, L2BookLevel, L2BookUpdate, Symbol, TickQuote, TickTrade};
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamStatus, StreamWord, Venue};

use vike_datahub::test_support::keys;

use vike_gatewayhub::testkit::hop_stats;

use hop_stats::{Run, Shape, Stamps, box_line, delta_line, drive, line, report};

const VENUE: &str = "binance";
/// Symbols subscribed on every lane: a burst spreads over them.
const SYMBOLS: usize = 16;
/// The credentialed venue the keyed cells stream: OANDA's shape (decision 0193), a `cs_venue=` session under
/// the control key, quotes only (it publishes no trade tape).
const KEYED: &str = "oanda";
/// Symbols of a keyed cell: inside OANDA's stream ceiling (`vike_gatewayhub_client::credentialed_limits`), which
/// the broker enforces for the venue, so a keyed rig is built from the production row.
const KEYED_SYMBOLS: usize = 8;
/// The `ts` of the priming frames (the pipeline is up when one lands).
const PRIME: i64 = i64::MAX - 1_000;
/// Stamp slots of one rig: every cell of one measurement takes its own range.
const SLOTS: usize = 160_000;

const TRADE_KEY: &[u8] = b"datahub-price-hop-key";

fn trade_keys() -> HubKeys {
    keys().with_trade(TRADE_KEY.to_vec())
}

fn symbol(k: usize, symbols: usize) -> String {
    format!("SYM{:03}", k % symbols)
}

/// A venue word typed, outside any timed region (a pump hands its ticks under a key it typed once).
fn typed(venue: &str) -> Venue {
    Venue::from_word(venue).expect("a venue word")
}

/// The two verbs measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Quote,
    Trade,
}

impl Verb {
    fn word(self) -> &'static str {
        match self {
            Verb::Quote => "quote",
            Verb::Trade => "trade",
        }
    }
}

/// One sink call, as data: moved into the sink (a clone is not what a pump pays), its symbol interned when built.
enum Msg {
    Quote(Symbol, TickQuote),
    Trade(Symbol, TickTrade),
}

impl Msg {
    /// The call for sample `index`, which it carries in its `ts`, on one of `symbols` symbols.
    fn new(verb: Verb, index: usize, symbols: usize) -> Msg {
        let symbol = symbol(index, symbols);
        let x = 100.0 + (index % 997) as f64 * 0.01 + 1e-7;
        match verb {
            Verb::Quote => Msg::Quote(Symbol::new(&symbol), quote(&symbol, index as i64, x)),
            Verb::Trade => Msg::Trade(Symbol::new(&symbol), trade(&symbol, index as i64, x)),
        }
    }

    /// The priming frame of `verb`.
    fn prime(verb: Verb) -> Msg {
        let symbol = symbol(0, 1);
        match verb {
            Verb::Quote => Msg::Quote(Symbol::new(&symbol), quote(&symbol, PRIME, 1.0)),
            Verb::Trade => Msg::Trade(Symbol::new(&symbol), trade(&symbol, PRIME, 1.0)),
        }
    }

    /// Make the call a venue pump makes, under `venue`.
    fn play(self, sink: &dyn DataClientSink, venue: Venue) {
        match self {
            Msg::Quote(symbol, q) => sink.quote(InstrumentKey { venue, symbol }, q),
            Msg::Trade(symbol, t) => sink.trade(InstrumentKey { venue, symbol }, t),
        }
    }
}

fn messages(verb: Verb, base: usize, count: usize, symbols: usize) -> Vec<Msg> {
    (base..base + count).map(|index| Msg::new(verb, index, symbols)).collect()
}

/// The tradehub-side consumer sink: stamps the landing of the sample a frame carries, takes no lock and
/// allocates nothing, so it does not add to what it measures.
struct Probe {
    stamps: Arc<Stamps>,
    primed: AtomicBool,
}

impl Probe {
    fn new(stamps: Arc<Stamps>) -> Arc<Self> {
        Arc::new(Self { stamps, primed: AtomicBool::new(false) })
    }

    fn hit(&self, ts: i64) {
        if ts == PRIME {
            self.primed.store(true, Ordering::Release);
        } else if ts >= 0 {
            self.stamps.land(ts as usize);
        }
    }
}

impl DataClientSink for Probe {
    fn seed_bars(&self, _key: SeriesKey, _bars: Vec<Bar>) {}
    fn close_bar(&self, _key: SeriesKey, _bar: Bar) {}
    fn forming_bar(&self, _key: SeriesKey, _bar: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _price: f64, _ts: i64) {}
    fn bar_close_tick(&self, _: InstrumentKey, _price: f64, _ts: i64) {}
    fn l2_snapshot(
        &self,
        _venue: &str,
        _symbol: &str,
        _tick_size: f64,
        _bids: Vec<L2BookLevel>,
        _asks: Vec<L2BookLevel>,
        _ts: i64,
    ) {
    }
    fn quote(&self, _: InstrumentKey, quote: TickQuote) {
        self.hit(quote.timestamp);
    }
    fn trade(&self, _: InstrumentKey, trade: TickTrade) {
        self.hit(trade.timestamp);
    }
    fn book(&self, _: InstrumentKey, _book: Arc<L2Book>) {}
    fn book_update(&self, _: InstrumentKey, _update: L2BookUpdate) {}
    fn stream_status(
        &self,
        _venue: &str,
        _symbol: &str,
        _stream: StreamWord,
        _status: StreamStatus,
    ) {
    }
    fn data_delay(&self, _venue: &str, _symbol: &str, _stream: StreamWord, _delay: StreamDelay) {}
}

// ---- the rig: a scripted gatewayhub, a real datahub strategy lane, the tradehub's DataClientStrategyLane -----------------

/// One measurement rig. ⚠ Field order IS drop order: the feed (the tradehub side) goes first, the
/// datahub-side handles next. The gateway is never stopped (`_gateway`).
struct Rig {
    feed: DataClientStrategyLane,
    /// The market-data hub's and the recorder's handles, when the rig shares the venue client with them.
    _holders: Vec<Box<dyn DataClient + Send>>,
    probe: Arc<Probe>,
    stamps: Arc<Stamps>,
    /// The next unused stamp slot.
    next: usize,
    /// The venue the rig streams, and how many symbols its cells cycle over.
    venue: &'static str,
    symbols: usize,
    data: DataLaneScript,
    /// ⚠ NEVER stopped, because the datahub is not either (`serve_with_lanes` has no stop): its venue client
    /// lives as long as the process, and a stopped gateway sends it re-dialling the freed port, which a
    /// later rig's gateway may be given. T11 #3877's CI (the latency box, load ~140) failed
    /// `the_harness_lands_every_sample_of_a_short_run` on exactly that: the keyed rig's gateway got the
    /// shared rig's port, the shared rig's binance client re-dialled into it, and the samples went
    /// down that client's path, never this rig's.
    _gateway: std::mem::ManuallyDrop<LoopbackGateway>,
}

impl Rig {
    /// A rig whose `DataClientStrategyLane` holds `verbs` on `symbols` symbols of `venue`; `shared` adds the market data and
    /// recorder holders on the same keys. `keyed` makes `venue` a CREDENTIALED stream: the gatewayhub serves
    /// it as a `cs_venue=` session under the control key, as it serves OANDA (decision 0193), and the
    /// datahub asks for it the way `crate::feeds::venues::credentialed_client` does.
    fn start(
        venue: &'static str,
        keyed: bool,
        symbols: usize,
        verbs: &[Verb],
        shared: bool,
    ) -> Rig {
        Rig::start_with(venue, keyed, symbols, verbs, shared, |_| DataClientBrokerSharing::Shared)
    }

    /// [`Rig::start`] with the broker's sharing rule of the caller's choosing: `|_| DataClientBrokerSharing::PerHolder` is the
    /// shape a credentialed venue had before decision 0193, where the venue client delivered straight into the
    /// strategy lane's own sink and the broker's routing was not on the path at all.
    fn start_with(
        venue: &'static str,
        keyed: bool,
        symbols: usize,
        verbs: &[Verb],
        shared: bool,
        sharing: fn(&str) -> DataClientBrokerSharing,
    ) -> Rig {
        // A keyed rig still needs one keyless venue on the lane: the daemon advertises its data class
        // (`gateway_data`) from the keyless roster, as the real gatewayhub always has one.
        let data = if keyed {
            DataLaneScript::new(&[VENUE]).with_credentialed(&[venue])
        } else {
            DataLaneScript::new(&[venue])
        };
        let gateway = LoopbackGateway::start(data.clone(), RestLaneScript::new());
        let link = gateway.link();
        let builder: DataClientBuilder = Box::new(move |label, sink| {
            let opener = if keyed {
                StreamOpenerGateway::strategy(link.clone(), None, true, false)
            } else {
                StreamOpenerGateway::new(link.clone())
            };
            DataClientStream::new(opener, label, sink)
                .map(|client| Box::new(client) as Box<dyn DataClient + Send>)
                .map_err(|e| format!("the gatewayhub client could not start its reader: {e}"))
        });
        let broker = FeedBroker::new(builder, sharing);
        let hub = StrategyLane::new(
            Arc::clone(&broker),
            vec![venue.to_string()],
            None,
            StrategyLaneLimits::PRODUCTION,
        );
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
        let lanes = ServerLanes { strat: Some(Arc::clone(&hub)), ..ServerLanes::default() };
        std::thread::Builder::new()
            .name("hop-datahub".into())
            .spawn(move || {
                let _ = serve_with_lanes(
                    listener,
                    store,
                    None,
                    Some(trade_keys()),
                    None,
                    None,
                    lanes,
                    None,
                    ServerTimings::PRODUCTION,
                );
            })
            .expect("spawn the datahub");

        let stamps = Arc::new(Stamps::new(SLOTS));
        let probe = Probe::new(Arc::clone(&stamps));
        let opener = StreamOpenerStrategyLane::new(
            addr.to_string(),
            trade_keys(),
            StrategyLaneTimings::default(),
        );
        let mut feed = DataClientStrategyLane::new(
            opener,
            venue,
            Arc::clone(&probe) as Arc<dyn DataClientSink>,
        )
        .expect("the strat feed's reader thread");
        let mut held: Vec<Box<dyn DataClient + Send>> = Vec::new();
        let mut market_data: Option<Box<dyn DataClient + Send>> = None;
        if shared {
            // The GUI's and the recorder's holders on the keys the strategy lane takes: the recorder's
            // first, and the GUI's after the strategy's, because on a credentialed venue it may only
            // join a key an owner holds.
            broker.attach_sink(
                DataClientBrokerHolder::MarketData,
                Arc::new(RecordingSink::default()),
            );
            broker.attach_sink(DataClientBrokerHolder::Rec, Arc::new(RecordingSink::default()));
            market_data = Some(Box::new(broker.handle(DataClientBrokerHolder::MarketData, venue)));
            held.push(Box::new(broker.handle(DataClientBrokerHolder::Rec, venue)));
        }
        let take = |client: &mut Box<dyn DataClient + Send>, verb: &Verb, symbol: &str| {
            match verb {
                Verb::Quote => client.subscribe_quotes(Symbol::new(symbol)).map(|_| ()),
                Verb::Trade => client.subscribe_trades(Symbol::new(symbol)).map(|_| ()),
            }
            .expect("a shared holder subscribes");
        };
        for k in 0..symbols {
            for verb in verbs {
                let symbol = symbol(k, symbols);
                for client in held.iter_mut() {
                    take(client, verb, &symbol);
                }
                let subscribed = match verb {
                    Verb::Quote => feed.subscribe_quotes(Symbol::new(&symbol)),
                    Verb::Trade => feed.subscribe_trades(Symbol::new(&symbol)),
                };
                // The first subscribe waits for the dial; a transient `Err` while it comes up is retried.
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut result = subscribed;
                while result.is_err() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                    result = match verb {
                        Verb::Quote => feed.subscribe_quotes(Symbol::new(&symbol)),
                        Verb::Trade => feed.subscribe_trades(Symbol::new(&symbol)),
                    };
                }
                result.expect("the strategy lane takes the subscription");
                if let Some(market_data) = market_data.as_mut() {
                    take(market_data, verb, &symbol);
                }
            }
        }
        held.extend(market_data);
        Rig {
            feed,
            _holders: held,
            probe,
            stamps,
            next: 0,
            venue,
            symbols,
            data,
            _gateway: std::mem::ManuallyDrop::new(gateway),
        }
    }

    /// The venue client's wire sink: what a pump of the gatewayhub calls. ⚠ The client serving THIS rig's
    /// keys (its venue, asked for the rig's first symbol), never just the newest session: a client that
    /// dialled this gateway for anything else (another process's, re-dialling a port this gateway was
    /// given) holds none of them, and a sample played into it never reaches this rig's probe.
    fn venue_sink(&self) -> Arc<dyn DataClientSink> {
        let first = symbol(0, self.symbols);
        let ours = |session: &ScriptedSession| {
            session.venue == self.venue
                && session
                    .calls()
                    .iter()
                    .any(|call| matches!(call, DataCall::Subscribe(sub) if sub.symbol == first))
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(session) = self.data.sessions().into_iter().rev().find(|s| ours(s)) {
                return Arc::clone(&session.sink);
            }
            assert!(Instant::now() < deadline, "the gatewayhub never built the venue client");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Emit priming frames until one lands at the consumer: the whole path is up.
    fn prime(&self, verb: Verb) {
        let sink = self.venue_sink();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !self.probe.primed.swap(false, Ordering::AcqRel) {
            assert!(Instant::now() < deadline, "no priming frame reached the tradehub's sink");
            Msg::prime(verb).play(sink.as_ref(), typed(self.venue));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// One cell over the real path: the wire sink of the gatewayhub's venue client to the consumer sink.
    fn cell(&mut self, verb: Verb, shape: Shape, count: usize, warmup: usize) -> Run {
        assert!(self.next + count <= SLOTS, "the rig is out of stamp slots");
        self.prime(verb);
        let sink = self.venue_sink();
        let base = self.next;
        self.next += count;
        let (venue, symbols) = (typed(self.venue), self.symbols);
        drive(shape, base, warmup, &self.stamps, messages(verb, base, count, symbols), |m| {
            m.play(sink.as_ref(), venue)
        })
    }

    fn is_up(&self) -> bool {
        self.feed.is_up()
    }
}

/// The BASELINE with no hop at all: the consumer sink called on the sending thread.
fn sink_direct(verb: Verb, shape: Shape, count: usize, warmup: usize) -> Run {
    let stamps = Arc::new(Stamps::new(count));
    let probe = Probe::new(Arc::clone(&stamps));
    let venue = typed(VENUE);
    drive(shape, 0, warmup, &stamps, messages(verb, 0, count, SYMBOLS), |m| {
        m.play(probe.as_ref(), venue)
    })
}

/// The BASELINE with one thread wake: the payload goes down a channel to a thread that calls the sink.
fn sink_handoff(verb: Verb, shape: Shape, count: usize, warmup: usize) -> Run {
    let stamps = Arc::new(Stamps::new(count));
    let probe = Probe::new(Arc::clone(&stamps));
    let (tx, rx) = channel::<Msg>();
    let consumer = std::thread::Builder::new()
        .name("hop-handoff".into())
        .spawn(move || {
            let venue = typed(VENUE);
            while let Ok(m) = rx.recv() {
                m.play(probe.as_ref(), venue);
            }
        })
        .expect("spawn the handoff thread");
    let run = drive(shape, 0, warmup, &stamps, messages(verb, 0, count, SYMBOLS), |m| {
        let _ = tx.send(m);
    });
    drop(tx);
    let _ = consumer.join();
    run
}

/// `(shape, samples)` of a cell.
const SHAPES: [(Shape, usize); 5] = [
    (Shape::Paced, 4_000),
    (Shape::Rate(2_056), 6_000),
    (Shape::Rate(3_716), 8_000),
    (Shape::Burst(16), 4_000),
    (Shape::Burst(128), 4_096),
];

/// **The measurement.** Both verbs in every shape over the real path and over both baselines, then the
/// trade cells again with the market data and recorder holders sharing the venue client. One line per cell and a
/// delta line per pair.
#[test]
#[ignore = "a measurement, not a gate: run on a quiet lane, `--ignored --nocapture`, and quote the numbers"]
fn the_price_hop_from_the_gatewayhubs_sink_to_the_tradehubs_sink() {
    use Verb::{Quote, Trade};
    report(&box_line("HOP-LATENCY-BOX", "before"));
    let mut plain = Rig::start(VENUE, false, SYMBOLS, &[Quote, Trade], false);
    assert!(plain.is_up());
    for verb in [Quote, Trade] {
        for (shape, count) in SHAPES {
            let warmup = count / 20 + 8;
            let leg = format!("{}_gateway_to_strat", verb.word());
            let (direct_leg, handoff_leg) =
                (format!("{}_sink_direct", verb.word()), format!("{}_sink_handoff", verb.word()));
            let through = plain.cell(verb, shape, count, warmup);
            let direct = sink_direct(verb, shape, count, warmup);
            let handoff = sink_handoff(verb, shape, count, warmup);
            report(&line(&leg, shape, &through));
            report(&line(&direct_leg, shape, &direct));
            report(&line(&handoff_leg, shape, &handoff));
            report(&delta_line(&leg, &direct_leg, shape, &through, &direct));
            report(&delta_line(&leg, &handoff_leg, shape, &through, &handoff));
        }
    }
    drop(plain);

    let mut shared = Rig::start(VENUE, false, SYMBOLS, &[Trade], true);
    for (shape, count) in SHAPES {
        let warmup = count / 20 + 8;
        let leg = "trade_gateway_to_strat_shared";
        let through = shared.cell(Trade, shape, count, warmup);
        let handoff = sink_handoff(Trade, shape, count, warmup);
        report(&line(leg, shape, &through));
        report(&delta_line(leg, "trade_sink_handoff", shape, &through, &handoff));
    }
    drop(shared);

    // The KEYED venue (decision 0193, acceptance A9): the same quote path for a credentialed `cs_venue=`
    // session, the strategy lane alone and then with the market data and recorder holders on the SAME keys. What
    // the new holders add to the strategy's hop is the `quote_keyed_gateway_to_strat_shared` line's delta
    // against `quote_keyed_gateway_to_strat`: the routing lookup and one clone per extra holder, and the
    // strategy lane is still called first.
    //
    // The BASELINE of the keyed cells is the venue as it was before 0193: `PerHolder`, the venue client
    // delivering straight into the strategy lane's sink with no routing on the path
    // (`quote_keyed_gateway_to_strat_per_holder`). The `Shared` cell's delta against it is what the move to
    // the broker costs the strategy's hop on every quote: three `RwLock` reads, about six hash lookups and the
    // quote's clone for the consumers after the strategy lane.
    let mut per_holder = Rig::start_with(KEYED, true, KEYED_SYMBOLS, &[Quote], false, |_| {
        DataClientBrokerSharing::PerHolder
    });
    assert!(per_holder.is_up());
    let mut before = Vec::new();
    for (shape, count) in SHAPES {
        let warmup = count / 20 + 8;
        let through = per_holder.cell(Quote, shape, count, warmup);
        report(&line("quote_keyed_gateway_to_strat_per_holder", shape, &through));
        before.push(through);
    }
    drop(per_holder);
    let mut keyed = Rig::start(KEYED, true, KEYED_SYMBOLS, &[Quote], false);
    assert!(keyed.is_up());
    let mut alone = Vec::new();
    for ((shape, count), before) in SHAPES.into_iter().zip(&before) {
        let warmup = count / 20 + 8;
        let through = keyed.cell(Quote, shape, count, warmup);
        let handoff = sink_handoff(Quote, shape, count, warmup);
        report(&line("quote_keyed_gateway_to_strat", shape, &through));
        report(&delta_line(
            "quote_keyed_gateway_to_strat",
            "quote_sink_handoff",
            shape,
            &through,
            &handoff,
        ));
        report(&delta_line(
            "quote_keyed_gateway_to_strat",
            "quote_keyed_gateway_to_strat_per_holder",
            shape,
            &through,
            before,
        ));
        alone.push(through);
    }
    drop(keyed);
    let mut keyed_shared = Rig::start(KEYED, true, KEYED_SYMBOLS, &[Quote], true);
    for ((shape, count), alone) in SHAPES.into_iter().zip(&alone) {
        let warmup = count / 20 + 8;
        let through = keyed_shared.cell(Quote, shape, count, warmup);
        report(&line("quote_keyed_gateway_to_strat_shared", shape, &through));
        report(&delta_line(
            "quote_keyed_gateway_to_strat_shared",
            "quote_keyed_gateway_to_strat",
            shape,
            &through,
            alone,
        ));
    }
    drop(keyed_shared);
    report(&box_line("HOP-LATENCY-BOX", "after"));
}

/// The harness's own plumbing, on a short run that rides every PR: every sample of a small cell of both
/// verbs LANDED over the path, plain and shared, and over both baselines, and the lines carry their
/// fields. Asserts nothing about how long anything took.
#[test]
fn the_harness_lands_every_sample_of_a_short_run() {
    vike_log::test_init();
    let (count, warmup) = (24, 4);
    // Plain, shared, and the KEYED venue plain and shared (a credentialed `cs_venue=` session, quotes only).
    for (keyed, shared) in [(false, false), (false, true), (true, false), (true, true)] {
        let verbs: &[Verb] = match (keyed, shared) {
            (true, _) => &[Verb::Quote],
            (false, true) => &[Verb::Trade],
            (false, false) => &[Verb::Quote, Verb::Trade],
        };
        let (venue, symbols) = if keyed { (KEYED, KEYED_SYMBOLS) } else { (VENUE, SYMBOLS) };
        let mut rig = Rig::start(venue, keyed, symbols, verbs, shared);
        assert!(rig.is_up());
        for &verb in verbs {
            for shape in [Shape::Paced, Shape::Burst(4), Shape::Rate(1_000)] {
                let through = rig.cell(verb, shape, count, warmup);
                let direct = sink_direct(verb, shape, count, warmup);
                let handoff = sink_handoff(verb, shape, count, warmup);
                for run in [&through, &direct, &handoff] {
                    assert_eq!(run.lost, 0, "{} samples never landed", verb.word());
                    assert_eq!(run.cut, None);
                    assert_eq!(run.latency.len(), count - warmup);
                    assert_eq!(run.emit.len(), count - warmup);
                    let text = line("leg", shape, run);
                    for field in [
                        "HOP-LATENCY leg=leg",
                        "n=20",
                        "lost=0",
                        "p50_ns=",
                        "p99_ns=",
                        "p999_ns=",
                        "max_ns=",
                    ] {
                        assert!(text.contains(field), "the line lacks `{field}`: {text}");
                    }
                }
                let delta = delta_line("a", "b", shape, &through, &direct);
                assert!(delta.starts_with("HOP-LATENCY-DELTA leg=a baseline=b shape="), "{delta}");
            }
        }
    }
    // The keyed BASELINE (`PerHolder`: the venue client delivers into the strategy lane's own sink, no routing
    // on the path) lands its samples too, so the measurement's delta against it is built from real runs.
    let mut baseline = Rig::start_with(KEYED, true, KEYED_SYMBOLS, &[Verb::Quote], false, |_| {
        DataClientBrokerSharing::PerHolder
    });
    assert!(baseline.is_up());
    let through = baseline.cell(Verb::Quote, Shape::Burst(4), count, warmup);
    assert_eq!(through.lost, 0, "the per-holder baseline lost samples");
    assert_eq!(through.latency.len(), count - warmup);
}
