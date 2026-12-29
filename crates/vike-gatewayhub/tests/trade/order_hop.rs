//! The ORDER hop, measured: what the gatewayhub's trade lane adds between a core's `submit` and the
//! venue adapter, and between the adapter's acknowledgement and the core (B.11, M1 of the wave-2 plan).
//!
//! A real gatewayhub server on loopback over a `TradeLaneScript` lane, the client crate's REAL `TradeLeaseBuilder`
//! and `ExecutionClientGateway` as the peer (real `serde_json` encode and decode, a real socket, the daemon's
//! reader, dedup, HALT gate, budget count and exec thread), and the scripted exec client standing in for
//! the venue. Every hop leg has an IN-PROCESS BASELINE over the same scripted client and the same payload
//! with no hop in it: a bare `ExecutionClientActor`-shaped channel (clone, `mpsc` send, a thread wake, the call). The
//! hop's cost is the paired difference, which the `HOP-LATENCY-DELTA` lines print.
//!
//! # Not a gate
//!
//! `#[ignore]`d and print-only, in the style of `tests/hop_latency.rs`: it asserts NOTHING about time (the
//! owner's ruling, D9: measure and publish, no CI ceiling; the targets are +250 us p99 for orders). The one
//! thing a short, non-ignored run asserts is that every sample of a small cell LANDED, so a rotted harness
//! is red; it asserts nothing about how long anything took.
//!
//! ```text
//! LANE=laneN just the CI box <branch> cargo test -p vike-gatewayhub --test trade --release \
//!     -- --ignored --nocapture order_hop::
//! ```
//!
//! Numbers compare only on one quiet box (the coordinator's the latency box lane, `crates/vike-core/CLAUDE.md`'s
//! "Measuring a hot-path change honestly"); a shared box's numbers are a smoke.
//!
//! # The legs
//!
//! | leg | from -> to | baseline |
//! |---|---|---|
//! | `submit_to_adapter` | `ExecutionClientGateway::submit` -> the scripted adapter's `submit` is entered | `submit_to_adapter_direct` |
//! | `submit_to_cmdack` | a RAW peer writes `TradeUp::Submit` -> reads the daemon's `CommandAck` (and, from the same sample, `raw_submit_to_adapter`) | `submit_to_cmdack_direct` |
//! | `submit_to_accepted` | `submit` -> the adapter answers `OrderAccepted` -> `Ingest::GatewayEvent` in the core's channel (both hops) | `submit_to_accepted_direct` |
//! | `submit_to_filled` | `submit` -> the adapter answers a whole market order back to back (`OrderSubmitted`, `OrderAccepted`, `Fill`, `OrderFilled`: with the `CommandAck`, the five frames down of one binance order) -> the `OrderFilled` in the core's channel | `submit_to_filled_direct` |
//!
//! Each lease leg runs twice: named msgpack (`<leg>`), and with both ends stating one program (`<leg>_compact`),
//! so its order frames travel in the lease's compact form; the `<leg>_compact` delta against `<leg>` is the
//! form's gain on the same box at the same moment.
//!
//! Shapes: paced (the mean rate of an order path, one in flight) and a 16-deep burst. The raw ack leg is
//! paced only. `emit_*` in the line is what the sending call itself cost (`submit` is an enqueue on the
//! fold thread: that figure is the one the core-hop latency gate protects).
//!
//! Each cell is a fresh gateway and session, a warm-up that is discarded, then thousands of samples.
//!
//! `the_order_hop_over_the_unix_socket_against_tcp` runs the three answering legs over the daemon's unix socket
//! (`<leg>_unix`, its link's TCP port dead so a cell cannot quietly be a TCP one) against loopback TCP (`<leg>_tcp`),
//! interleaved: `order_hop::the_order_hop_over`.
#![cfg(feature = "trade")]

use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use vike_execution::{ExecutionClient, Ingest};
use vike_gatewayhub::testkit::trade::{ScriptedAdapter, TradeLaneScript};
use vike_gatewayhub::trade::lane::TradeLane;
use vike_gatewayhub_client::proto::{AdapterReply, Request, Response, TradeDown, TradeUp};
use vike_gatewayhub_client::trade::TradeLeaseBuilder;
use vike_hub_protocol::auth::Scope;
use vike_model::AccountTier;
use vike_model::OrderRequest;
use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderAccepted, OrderFilled, OrderSubmitted, PositionSide,
    TradeId,
};
use vike_order_sessions::test_support::key;

use vike_gatewayhub::testkit::{hop_stats, raw_peer, trade_rig};

use hop_stats::{Run, Shape, Spin, Stamps, box_line, delta_line, drive, line, report};
use raw_peer::Raw;
use trade_rig::{fast_trade_timings, order, rig, rig_with, start_args};
use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub::testkit::gateway::{TradeKit, fast_timings, trade_keys};
use vike_gatewayhub_client::client::GatewayLink;
use vike_gatewayhub_client::test_support::fake_trade_peer::account;

/// A fresh order whose `ts` carries its sample index (the field the adapter's hook reads back).
fn payload(index: usize) -> OrderRequest {
    OrderRequest {
        order_client_id: key(&format!("hop{index}")),
        timestamp: index as i64,
        ..order("unused")
    }
}

fn payloads(base: usize, count: usize) -> Vec<OrderRequest> {
    (base..base + count).map(payload).collect()
}

/// What the adapter does when a submit reaches it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hook {
    /// Stamp the arrival.
    Arrive,
    /// Answer `OrderAccepted` on the adapter's event lane (the venue's ack); the receiver stamps it.
    Accept,
    /// Answer the whole order back to back, as an instantly filled market order: `OrderSubmitted` and
    /// `OrderAccepted` (a REST answer), then `Fill` and `OrderFilled` (`terminal_events`); the receiver stamps
    /// the `OrderFilled`.
    Fill,
}

/// The fill of sample `request` (its index in `ts`).
fn fill_of(request: &OrderRequest) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new(format!("t{}", request.timestamp)).expect("a non-empty id"),
        order_client_id: request.order_client_id,
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: request.qty,
        last_price: 64_123.45,
        commission: 0.0123,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: request.timestamp,
        mark_price: Some(64_123.5),
        position_side: PositionSide::Both,
    }
}

/// Install `hook` on `adapter`, stamping into `stamps` (sample `i` is index `i`, base 0).
fn install(adapter: &ScriptedAdapter, hook: Hook, stamps: &Arc<Stamps>) {
    let stamps = Arc::clone(stamps);
    adapter.on_submit(move |request, events| {
        let (order_client_id, timestamp) = (request.order_client_id, request.timestamp);
        let accepted = || {
            Event::OrderAccepted(OrderAccepted { order_client_id, venue_order_id: None, timestamp })
        };
        match hook {
            Hook::Arrive => stamps.land(timestamp as usize),
            Hook::Accept => {
                let _ = events.blocking_send(accepted());
            }
            Hook::Fill => {
                let fill = fill_of(request);
                for event in [
                    Event::OrderSubmitted(OrderSubmitted { order_client_id, timestamp }),
                    accepted(),
                    Event::Fill(fill.clone()),
                    Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp }),
                ] {
                    let _ = events.blocking_send(event);
                }
            }
        }
    });
}

/// The core's side of an answering cell: stamp the event `hook` answers with (`OrderAccepted`, or the
/// `OrderFilled` that ends a `Fill` answer) as it reaches the ingest channel, over the hop (`GatewayEvent`)
/// or direct (`Event`).
fn stamp_answer(hook: Hook, stamps: &Arc<Stamps>) -> impl FnMut(Ingest) + Send + 'static {
    let stamps = Arc::clone(stamps);
    move |ingest| match (hook, ingest.venue_event()) {
        (Hook::Accept, Some(Event::OrderAccepted(a))) => stamps.land(a.timestamp as usize),
        (Hook::Fill, Some(Event::OrderFilled(f))) => stamps.land(f.timestamp as usize),
        _ => {}
    }
}

/// The program both ends state in a COMPACT cell: one program, so the lease's hot frames are compact.
const PROGRAM: &str = "hop-program";

/// The HOP legs `submit_to_adapter` (`Hook::Arrive`) and `submit_to_accepted` (`Hook::Accept`): a real
/// lease, `ExecutionClientGateway::submit` as the sender. `compact`: both ends state one program, so the order's
/// frames travel in the compact form (`vike_gatewayhub_client::proto::encode_compact_up`); else named msgpack.
fn hop_submit(hook: Hook, shape: Shape, count: usize, warmup: usize, compact: bool) -> Run {
    hop_submit_over(hook, shape, count, warmup, compact, false)
}

/// [`hop_submit`] over the daemon's unix socket (`unix`: a server over a state directory, the link naming its
/// socket, decision 0025's amendment of 2026-11-27) or over TCP.
fn hop_submit_over(
    hook: Hook,
    shape: Shape,
    count: usize,
    warmup: usize,
    compact: bool,
    unix: bool,
) -> Run {
    let stamps = Arc::new(Stamps::new(count));
    let dir = tempfile::tempdir().expect("a state directory");
    // Declared first, dropped last: the server outlives the client that talks to it.
    let build = compact.then(|| PROGRAM.to_string());
    let rig = rig_with(
        TradeLaneScript::new(&["binance"]),
        ServerConfig::PRODUCTION,
        TradeKit {
            build: build.clone(),
            state_dir: unix.then(|| dir.path().to_path_buf()),
            ..TradeKit::default()
        },
    );
    let gateway = match rig.gw.unix_socket() {
        // A dead port behind the socket: a measured unix cell cannot quietly be a TCP one.
        Some(socket) if unix => {
            assert!(vike_log::poll::wait_until(Duration::from_secs(5), || socket.exists()));
            GatewayLink::new("127.0.0.1:1", trade_keys())
                .with_timings(fast_timings())
                .with_unix_socket(Some(socket.to_path_buf()))
        }
        _ => rig.gw.trade_link(),
    };
    let (events, mut rx) = vike_execution::event_channel(4096);
    let mut events = events.routed(vike_execution::testing::account_key("binance"));
    // The lane stands in for a core's: its table is the test table, the one the payloads are keyed in.
    events.sessions = Some(vike_order_sessions::test_support::table());
    let link = TradeLeaseBuilder::new(gateway.with_build(build), account("hop-orders"), events)
        .with_timings(fast_trade_timings());
    let session = link.open().expect("the lease opens");
    assert_eq!(session.speaks_compact(), compact);
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    install(&adapter, hook, &stamps);
    // The core's ingest. An `Arrive` cell expects nothing on it but still drains it.
    let receiver =
        Spin::start("hop-core-rx", move || rx.try_recv().ok(), stamp_answer(hook, &stamps));
    let mut exec = session.execution_client();
    let sessions = vike_order_sessions::test_support::table();
    let run = drive(shape, 0, warmup, &stamps, payloads(0, count), |o| {
        exec.submit(&o, &sessions).expect("sent");
    });
    drop(receiver);
    drop(exec);
    drop(session);
    run
}

/// The BASELINE legs: the same scripted exec client behind a bare `ExecutionClientActor`-shaped channel, no socket.
fn direct_submit(hook: Hook, shape: Shape, count: usize, warmup: usize) -> Run {
    let stamps = Arc::new(Stamps::new(count));
    let lane = TradeLaneScript::new(&["binance"]);
    let (events, mut rx) = vike_execution::event_channel(4096);
    let (account, tier) = (vike_execution::testing::account_key("binance"), AccountTier::Demo);
    let started = lane
        .start_adapter(
            account,
            tier,
            &start_args(),
            events.routed(vike_execution::testing::account_key("binance")),
            None,
        )
        .expect("the scripted adapter starts");
    let adapter = lane.adapter("binance", None).expect("the adapter was started");
    install(&adapter, hook, &stamps);
    let receiver =
        Spin::start("hop-core-rx", move || rx.try_recv().ok(), stamp_answer(hook, &stamps));
    let (tx, queue) = channel::<OrderRequest>();
    let mut client = started.client;
    let sessions = vike_order_sessions::test_support::table();
    let exec = std::thread::Builder::new()
        .name("hop-direct-exec".into())
        .spawn(move || {
            while let Ok(request) = queue.recv() {
                client.submit(&request, &sessions).expect("sent");
            }
        })
        .expect("spawn the direct exec thread");
    // `ExecutionClientActor::submit` clones the request into its channel; so does the hop's client.
    let run = drive(shape, 0, warmup, &stamps, payloads(0, count), |o| {
        let _ = tx.send(o.clone());
    });
    drop(tx);
    let _ = exec.join();
    drop(receiver);
    run
}

/// Open a raw lease on the rig's gateway and start the adapter; the connection.
fn raw_lease(rig: &trade_rig::Rig) -> Raw {
    let mut raw = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
    raw.reads_order_keys();
    raw.send(&Request::TradeOpen {
        client_id: "hop-raw".to_string(),
        venue: vike_model::Venue::Binance,
        account: vike_model::accounts::account_keys::AccountLabel::Default,
        tier: AccountTier::Demo,
        resume: None,
        takeover: false,
        row: None,
    });
    match raw.recv::<Response>() {
        Response::TradeOpened(_) => {}
        other => panic!("{other:?}"),
    }
    let mut start = start_args();
    start.rid = 1;
    start.route_key = vike_execution::testing::account_key("binance");
    raw.send(&TradeUp::AdapterStart(start));
    loop {
        match raw.recv::<TradeDown>() {
            TradeDown::AdapterReply { rid: 1, .. } => return raw,
            TradeDown::Heartbeat => {}
            other => panic!("{other:?}"),
        }
    }
}

/// The RAW ack leg: write `TradeUp::Submit`, read the daemon's `CommandAck`. Paced. Two runs from the same
/// samples: the ack, and the adapter's arrival (`raw_submit_to_adapter`).
fn raw_ack(count: usize, warmup: usize) -> (Run, Run) {
    let acked = Stamps::new(count);
    let arrived = Arc::new(Stamps::new(count));
    let rig = rig();
    let mut raw = raw_lease(&rig);
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    install(&adapter, Hook::Arrive, &arrived);
    let mut emit = Vec::with_capacity(count);
    for k in 0..count {
        let order = payload(k);
        // Two `Stamps`, two bases: each run is internally consistent, and both are stamped now.
        acked.stamp_sent(k);
        arrived.stamp_sent(k);
        let started = Instant::now();
        raw.send(&TradeUp::Submit { command_sequence: k as u64 + 1, order });
        if k >= warmup {
            emit.push(started.elapsed().as_nanos() as u64);
        }
        loop {
            match raw.recv::<TradeDown>() {
                TradeDown::CommandAck { command_sequence: cseq } if cseq == k as u64 + 1 => break,
                TradeDown::Heartbeat | TradeDown::CommandAck { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        acked.land(k);
        // The ack may precede the adapter call; wait for it (bounded) so the sample is whole.
        let waited = Instant::now();
        while !arrived.has_landed(k) && waited.elapsed() < Duration::from_secs(2) {
            std::hint::spin_loop();
        }
        std::thread::sleep(hop_stats::GAP);
    }
    let latency = |stamps: &Stamps| -> Vec<u64> {
        (warmup..count).filter_map(|k| stamps.latency(k)).collect()
    };
    let lost = |stamps: &Stamps| (warmup..count).filter(|&k| stamps.latency(k).is_none()).count();
    (
        Run { latency: latency(&acked), emit: emit.clone(), lost: lost(&acked), cut: None },
        Run { latency: latency(&arrived), emit, lost: lost(&arrived), cut: None },
    )
}

/// The BASELINE of the ack leg: a request queue to a thread that answers on a second queue.
fn direct_ack(count: usize, warmup: usize) -> Run {
    let acked = Stamps::new(count);
    let lane = TradeLaneScript::new(&["binance"]);
    let (events, _rx) = vike_execution::event_channel(16);
    let (account, tier) = (vike_execution::testing::account_key("binance"), AccountTier::Demo);
    let started = lane
        .start_adapter(account, tier, &start_args(), events, None)
        .expect("the scripted adapter starts");
    let (tx, queue) = channel::<OrderRequest>();
    let (ack_tx, ack_rx) = channel::<()>();
    let mut client = started.client;
    let sessions = vike_order_sessions::test_support::table();
    let exec = std::thread::Builder::new()
        .name("hop-direct-ack".into())
        .spawn(move || {
            while let Ok(request) = queue.recv() {
                // The daemon acks when the command is QUEUED, before the adapter is entered.
                let _ = ack_tx.send(());
                client.submit(&request, &sessions).expect("sent");
            }
        })
        .expect("spawn the direct ack thread");
    let mut emit = Vec::with_capacity(count);
    for k in 0..count {
        let order = payload(k);
        acked.stamp_sent(k);
        let started = Instant::now();
        let _ = tx.send(order);
        if k >= warmup {
            emit.push(started.elapsed().as_nanos() as u64);
        }
        ack_rx.recv().expect("the direct thread answers");
        acked.land(k);
        std::thread::sleep(hop_stats::GAP);
    }
    drop(tx);
    let _ = exec.join();
    Run {
        latency: (warmup..count).filter_map(|k| acked.latency(k)).collect(),
        emit,
        lost: 0,
        cut: None,
    }
}

/// `(shape, samples)` of a submit cell: a paced mean-rate cell and a 16-deep burst.
const SUBMIT_SHAPES: [(Shape, usize); 2] = [(Shape::Paced, 5_000), (Shape::Burst(16), 4_000)];

/// **The unix socket against TCP** (decision 0025's amendment of 2026-11-27): the answering legs over the daemon's
/// unix socket (`<leg>_unix`) and over loopback TCP (`<leg>_tcp`), interleaved cell by cell in one process, with a
/// delta line per pair (the unix leg against the TCP one). Both cells speak the compact frames, as a tradehub and a
/// gatewayhub of one program do.
#[cfg(unix)]
#[test]
#[ignore = "a measurement, not a gate: run on a quiet lane, `--ignored --nocapture`, and quote the numbers"]
fn the_order_hop_over_the_unix_socket_against_tcp() {
    report(&box_line("HOP-LATENCY-BOX", "before"));
    for rep in 0..2 {
        for (leg, hook) in [
            ("submit_to_adapter", Hook::Arrive),
            ("submit_to_accepted", Hook::Accept),
            ("submit_to_filled", Hook::Fill),
        ] {
            for (shape, count) in SUBMIT_SHAPES {
                let warmup = count / 20 + 8;
                let tcp = hop_submit_over(hook, shape, count, warmup, true, false);
                let unix = hop_submit_over(hook, shape, count, warmup, true, true);
                let (tcp_leg, unix_leg) = (format!("{leg}_tcp"), format!("{leg}_unix"));
                report(&format!("HOP-LATENCY-REP rep={rep}\n"));
                report(&line(&tcp_leg, shape, &tcp));
                report(&line(&unix_leg, shape, &unix));
                report(&delta_line(&unix_leg, &tcp_leg, shape, &unix, &tcp));
            }
        }
    }
    report(&box_line("HOP-LATENCY-BOX", "after"));
}

/// **The measurement.** Every leg against its baseline; one line per cell and a delta line per pair.
#[test]
#[ignore = "a measurement, not a gate: run on a quiet lane, `--ignored --nocapture`, and quote the numbers"]
fn the_order_hop_from_submit_to_adapter_ack_and_event() {
    report(&box_line("HOP-LATENCY-BOX", "before"));
    for (leg, hook) in [
        ("submit_to_adapter", Hook::Arrive),
        ("submit_to_accepted", Hook::Accept),
        ("submit_to_filled", Hook::Fill),
    ] {
        for (shape, count) in SUBMIT_SHAPES {
            let warmup = count / 20 + 8;
            // Named, compact and the baseline interleaved, so the box's load lands on all three alike.
            let hop = hop_submit(hook, shape, count, warmup, false);
            let compact = hop_submit(hook, shape, count, warmup, true);
            let base = direct_submit(hook, shape, count, warmup);
            let (baseline, compact_leg) = (format!("{leg}_direct"), format!("{leg}_compact"));
            report(&line(leg, shape, &hop));
            report(&line(&compact_leg, shape, &compact));
            report(&line(&baseline, shape, &base));
            report(&delta_line(leg, &baseline, shape, &hop, &base));
            report(&delta_line(&compact_leg, &baseline, shape, &compact, &base));
            report(&delta_line(&compact_leg, leg, shape, &compact, &hop));
        }
    }
    let (count, warmup) = (5_000, 258);
    let (ack, adapter) = raw_ack(count, warmup);
    let base = direct_ack(count, warmup);
    report(&line("submit_to_cmdack", Shape::Paced, &ack));
    report(&line("raw_submit_to_adapter", Shape::Paced, &adapter));
    report(&line("submit_to_cmdack_direct", Shape::Paced, &base));
    report(&delta_line("submit_to_cmdack", "submit_to_cmdack_direct", Shape::Paced, &ack, &base));
    report(&box_line("HOP-LATENCY-BOX", "after"));
}

/// The harness's own plumbing, on a short run that rides every PR: every sample of a small cell of every
/// leg LANDED, and the lines carry their fields. Asserts nothing about how long anything took.
#[test]
fn the_harness_lands_every_sample_of_a_short_run() {
    vike_log::test_init();
    for hook in [Hook::Arrive, Hook::Accept, Hook::Fill] {
        for shape in [Shape::Paced, Shape::Burst(4)] {
            let (count, warmup) = (24, 4);
            for run in [
                hop_submit(hook, shape, count, warmup, false),
                hop_submit(hook, shape, count, warmup, true),
                direct_submit(hook, shape, count, warmup),
            ] {
                assert_eq!(run.lost, 0, "samples never landed");
                assert_eq!(run.cut, None);
                assert_eq!(run.latency.len(), count - warmup);
                assert_eq!(run.emit.len(), count - warmup);
                let text = line("leg", shape, &run);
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
        }
    }
    // The unix socket's cells land too (a unix box).
    #[cfg(unix)]
    for hook in [Hook::Accept, Hook::Fill] {
        let run = hop_submit_over(hook, Shape::Paced, 24, 4, true, true);
        assert_eq!((run.lost, run.latency.len()), (0, 20), "every unix sample landed");
    }
    let (ack, adapter) = raw_ack(20, 4);
    assert_eq!((ack.lost, adapter.lost), (0, 0));
    assert_eq!((ack.latency.len(), adapter.latency.len()), (16, 16));
    let base = direct_ack(20, 4);
    assert_eq!(base.latency.len(), 16);
    let delta = delta_line("a", "b", Shape::Paced, &ack, &base);
    assert!(
        delta.starts_with("HOP-LATENCY-DELTA leg=a baseline=b shape=paced dp50_ns="),
        "{delta}"
    );
}
