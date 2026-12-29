//! **A sandboxed mount starts WARM as an in-process one does** (decision 0195's items 8 and 9, the owner's MOM-5 «yes»
//! of 2026-12-29): on a REAL live core (`vike_core::spawn_core`), a series seeded with five bars, then its first live
//! bar. The core steps the seed through the mount's bar hook (`vike_core`'s `CoreThread::warm_mount`); a sandboxed
//! mount's proxy queues each warm bar as `Hook::BarWarm`, its child hears every order it places there `Denied` with the
//! denial `warming-up`, and the tradehub applies none of them. The live bar's order then reaches the venue client under
//! the id above the spent warm ones, as in process.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use vike_core::LiveBroker;
use vike_marketdata::Bar;
use vike_model::{OrderBroker, OrderPlacement, OrderStrategyId, Strategy, SymbolId, Venue};

use super::{BUILD, Launcher, RemoteStrategy, bar, ringed, serve, spec, thread_child, until};

/// Logs its start, each bar with its index and the id of the bid it places on it, and each order event it hears: the
/// same probe in the child and in process.
struct WarmProbe(Arc<Mutex<Vec<String>>>);

impl<B: OrderBroker> Strategy<B> for WarmProbe {
    fn on_start(&mut self, _b: &mut B) {
        self.0.lock().unwrap().push("start".to_string());
    }
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        let id =
            b.place(SymbolId::OWN, "bid", 1, 0.01, OrderPlacement::Limit { price: 50.0 }, false);
        self.0.lock().unwrap().push(format!("bar {} at {} placed {id}", b.index(), bar.timestamp));
    }
    fn on_order_event(&mut self, _b: &mut B, e: &vike_model::OrderEvent) {
        let id = e.order_strategy_id.map_or(0, OrderStrategyId::get);
        let heard = match &e.kind {
            vike_model::OrderEventKind::Denied { denial, .. } => format!("denied {id} {denial:?}"),
            other => format!("{other:?} {id}"),
        };
        self.0.lock().unwrap().push(heard);
    }
}

/// A venue client that counts the orders reaching it.
struct CountsSubmits(Arc<AtomicUsize>);

impl vike_execution::ExecutionClient for CountsSubmits {
    type Sessions = vike_order_sessions::OrderSessions;

    fn submit(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &Arc<Self::Sessions>,
    ) -> Result<(), &'static str> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &Arc<Self::Sessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
}

/// What a warm start leaves on a live core: what the mount heard up to its live bar's bid (in process, or sandboxed),
/// the orders its venue client was sent, and how often its child crashed.
struct WarmRun {
    heard: Vec<String>,
    sent: usize,
    crashes: usize,
}

/// Five bars seeded, then the sixth closed live, on a REAL core whose mount is [`WarmProbe`] in process or in a child.
fn warm_on_a_core(sandboxed: bool) -> WarmRun {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let (strategy, remote) = if sandboxed {
        let log = Arc::clone(&heard);
        let ring = ringed();
        let launcher: Launcher = Box::new(move || {
            let log = Arc::clone(&log);
            thread_child(ring, move |child_in, child_out, ring| {
                let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((WarmProbe(log), None)));
            })
        });
        let (proxy, remote) = RemoteStrategy::open(spec(), launcher).expect("it opens");
        (Box::new(proxy) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, Some(remote))
    } else {
        let probe = WarmProbe(Arc::clone(&heard));
        (Box::new(probe) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, None)
    };
    let sent = Arc::new(AtomicUsize::new(0));
    let engine = vike_execution::Engine::new(
        vike_execution::Account::new(
            10_000.0,
            Venue::Sim,
            None,
            vike_execution::BalanceMode::Delta,
        ),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        CountsSubmits(Arc::clone(&sent)),
        Venue::Sim,
        "BTCUSDT",
    );
    let mount = vike_core::Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: match &remote {
            Some(remote) => vike_core::StrategyMounted::gated(strategy, remote.mint_gate()),
            None => strategy.into(),
        },
    };
    let core = vike_core::spawn_core(
        engine,
        vike_core::CoreConfig { strategy: Some(mount), ..vike_core::CoreConfig::default() },
    );
    if let Some(remote) = &remote {
        remote.attach(core.event_sender());
    }
    let interval = vike_marketdata::test_support::bar_interval("1m");
    let bars = core.bar_sender();
    let seed = (0..5).map(|k| bar(k * 60_000, 100.0)).collect();
    let seed = vike_execution::BarSeed {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval,
        bars: seed,
    };
    bars.seed(seed).expect("the core is up");
    bars.close(vike_execution::BarUpdate {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval,
        bar: bar(5 * 60_000, 100.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    })
    .expect("the core is up");
    let live = |heard: &[String]| heard.iter().position(|h| h.starts_with("bar 5 "));
    until("the live bar's bid at the venue client", || {
        live(&heard.lock().unwrap()).is_some() && sent.load(Ordering::SeqCst) >= 1
    });
    let crashes = remote.as_ref().map_or(0, |remote| remote.crashes());
    core.shutdown_and_join();
    let mut heard = heard.lock().unwrap().clone();
    heard.truncate(live(&heard).expect("the live bar") + 1);
    WarmRun { heard, sent: sent.load(Ordering::SeqCst), crashes }
}

/// **A warm bar is stepped in the child and no order comes back**: each of the five seed bars reaches the child as a
/// warm bar, its bid heard `Denied` with the denial `warming-up` there, and none reaches the venue client; the live bar's
/// bid takes id 6 (the warm ones spent) and is the one order sent, the child never restarted (a reply whose ids skip
/// the spent ones would be garbage).
#[test]
fn a_warm_bar_is_stepped_in_the_child_and_no_order_comes_back() {
    let run = warm_on_a_core(true);
    let mut want = vec!["start".to_string()];
    for k in 0..5_i64 {
        want.push(format!("bar {k} at {} placed {}", k * 60_000, k + 1));
        want.push(format!("denied {} WarmingUp", k + 1));
    }
    want.push(format!("bar 5 at {} placed 6", 5 * 60_000));
    assert_eq!(run.heard, want, "the seed warm in the child, then the live bar");
    assert_eq!((run.sent, run.crashes), (1, 0), "only the live bar's bid is sent");
}

/// **A sandboxed and an in-process strategy leave their warm start alike**: the same bars at the same indices, the
/// same denials under the same ids, and the same first live verb under the same id.
#[test]
fn a_sandboxed_and_an_in_process_strategy_leave_their_warm_start_alike() {
    let in_process = warm_on_a_core(false);
    let sandboxed = warm_on_a_core(true);
    assert_eq!(sandboxed.heard, in_process.heard);
    assert_eq!((sandboxed.sent, sandboxed.crashes), (in_process.sent, 0));
}

/// Both, again over the SHARED RING (`super::over_the_ring`).
#[test]
fn the_warm_start_holds_over_the_shared_ring() {
    super::over_the_ring(&[
        a_warm_bar_is_stepped_in_the_child_and_no_order_comes_back,
        a_sandboxed_and_an_in_process_strategy_leave_their_warm_start_alike,
    ]);
}
