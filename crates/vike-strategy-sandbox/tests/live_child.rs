//! The live verb's production route, end to end (plan 2b F5): the real builder builds a real strategy
//! file, the real jail is applied by a real child process, the real loader opens the file, and a real
//! core mounts it through `vike_tradehub_core::remote_strategy`. Proven here, each a check of its own:
//!
//! - the child's orders reach the core's venue client as the mount's own;
//! - `kill -9` of the child cancels NOTHING (the orders rest), the mount restarts, and the restarted
//!   child adopts them from the state it last sent (it modifies; it does not place again);
//! - a hook that hangs is killed at the deadline and applies nothing;
//! - a reply naming a symbol the mount does not trade applies nothing;
//! - an artifact that is not there leaves the mount unopened, with the reason;
//! - a live child holds no `GLIBC_TUNABLES` (a backtest's malloc tunables), on its shared ring and on the pipe;
//! - an artifact reached through a LINKED build folder is refused by the child's jail (a link anywhere in
//!   `sdk-N/<folder>/<sha>.so` under the builds directory), while the same file named directly passes it.
//!
//! Every mount here is started the production way (`SandboxCommand::start`), so with `RING_BY_DEFAULT` on each child
//! runs its hooks over a fresh SHARED RING: it maps fd 1 before its jail and then waits and wakes on a shared futex
//! under the jail's allow-list, which a refused call would fail here (the jail's seccomp test for the ring). The kill
//! check asserts the replies crossed the ring (`RemoteHandle::ring_replies`), the first child's and the restarted one's,
//! so a child that silently fell back to the pipe fails it.
//!
//! `harness = false`: this binary is ALSO the child. Started as `<this> strategy-sandbox live <builds> <artifact>`
//! it runs the crate's real verb (`vike_strategy_sandbox::run`), jail and all, which needs a process with
//! one thread and no descriptor above stderr — a libtest harness has neither.
//!
//! `-- --prepare-latency` builds the two latency probes and leaves them, with this binary's path, in
//! `sandbox-latency/` beside this binary (`target/<profile>/deps/`, where the latency binary is too) for `crates/vike-core/tests/runtime_latency.rs`'s `sandbox-mounted*`
//! variants, then exits (it runs cargo, so never under the latency job's `chrt`).

use std::io::{Read, Write};
use std::process::ExitCode;

const NAME: &str = "live_child";
/// The build this binary states at both ends of the pipe, as its own child and as the tradehub
/// (`crates/vike-core/tests/runtime_latency.rs`'s `sandbox_mount` runs this binary as its child, with it).
const BUILD: &str = "live_child";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("strategy-sandbox") {
        return vike_strategy_sandbox::run(&args[1..], no_backtest, no_study, BUILD);
    }
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    return linux::main(&args);
    #[cfg(not(target_os = "linux"))]
    {
        println!("SKIP: a Rust strategy file runs only on Linux");
        ExitCode::SUCCESS
    }
}

/// A `vike_strategy_sandbox::BacktestServe` (its loaded files are the backtesthub's `StrategyFileBuilds`) that serves
/// nothing.
fn no_backtest(
    _input: Box<dyn Read + Send>,
    _output: Box<dyn Write + Send>,
    _region: Option<std::fs::File>,
    _identity: &str,
    _builds: Vec<(
        Result<
            vike_backtesthub::studio_run::StrategyFileBuilds,
            vike_utility::errors::CarriedRefusal,
        >,
        Option<u32>,
    )>,
) -> ExitCode {
    ExitCode::from(2)
}

/// The loaded study file `vike_strategy_sandbox::StudyServe` hands its serve function.
type LoadedStudy = (
    Box<dyn Fn(&[u8], &(dyn Fn(&[u8]) -> Vec<u8> + Sync)) -> Vec<u8> + Send + Sync>,
    std::sync::Arc<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>,
);

fn no_study(
    _input: Box<dyn Read + Send>,
    _output: Box<dyn Write + Send>,
    _study: Result<Option<LoadedStudy>, vike_utility::errors::CarriedRefusal>,
) -> ExitCode {
    ExitCode::from(2)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use vike_core::{CoreConfig, CoreHandle, spawn_core};
    use vike_execution::{Account, BalanceMode, Engine, ExecutionClient};
    use vike_model::events::{Event, OrderAccepted, OrderSubmitted};
    use vike_model::{OrderRequest, RiskLimits};
    use vike_risk::RiskGate;
    use vike_strategy_builder::render;
    use vike_tradehub_core::remote_strategy::{
        Launcher, RemoteHandle, RemoteSpec, RemoteStatus, RemoteStrategy, StrategySandboxed,
    };
    use vike_tradehub_core::{MountPlacement, StrategyHosted};

    /// The latency harness's `BookProbe`, as a strategy file: it exists, so the core runs a hook per book.
    pub const BOOK_PROBE: &str = r#"
use vike_model::params::Params;
use vike_model::{OrderBroker, Strategy};
use vike_marketdata::L2Book;

pub struct BookProbe;

impl<B: OrderBroker> Strategy<B> for BookProbe {
    fn on_l2_book(&mut self, _broker: &mut B, _book: &L2Book) {}
}

pub fn events<B: OrderBroker + 'static>(_params: &Params) -> Box<dyn Strategy<B> + Send> {
    Box::new(BookProbe)
}
"#;

    /// The latency harness's `QuoteProbe`, as a strategy file, plus what the checks below need: its state
    /// (whether it placed), and a `mode` param (`hang`, `stray`) for the failure checks.
    pub const QUOTE_PROBE: &str = r#"
use vike_model::params::{ParamValue, Params};
use vike_model::{OrderBroker, OrderPlacement, OrderStrategyId, Strategy, SymbolId};
use vike_marketdata::L2Book;

pub struct QuoteProbe {
    /// Its two quotes' ids (bid, ask) once placed: it works them by id, and keeps them in its saved state.
    quotes: Option<(OrderStrategyId, OrderStrategyId)>,
    out: bool,
    mode: String,
}

impl<B: OrderBroker> Strategy<B> for QuoteProbe {
    fn on_l2_book(&mut self, b: &mut B, book: &L2Book) {
        match self.mode.as_str() {
            "hang" => std::thread::sleep(std::time::Duration::from_secs(60)),
            "stray" => {
                // `ETHUSDT` is no symbol this mount trades: the child's door gives it its own id outside the universe
                let stray = b.symbol("ETHUSDT").unwrap_or(SymbolId::UNTRADED);
                b.place(stray, "", 1, 1.0, OrderPlacement::Market, false);
            }
            _ => {}
        }
        let (Some(bid), Some(ask)) = (book.best_bid(), book.best_ask()) else { return };
        self.out = !self.out;
        let step = if self.out { 0.01 } else { 0.0 };
        let (bid, ask) = (bid.price - step, ask.price + step);
        if let Some((bid_id, ask_id)) = self.quotes {
            b.modify(bid_id, None, Some(bid), None);
            b.modify(ask_id, None, Some(ask), None);
        } else {
            let bid_id = b.place(SymbolId::OWN, "bid", 1, 1.0, OrderPlacement::Limit { price: bid }, false);
            let ask_id = b.place(SymbolId::OWN, "ask", -1, 1.0, OrderPlacement::Limit { price: ask }, false);
            self.quotes = Some((bid_id, ask_id));
        }
    }
    fn save_state(&self) -> Option<vike_model::StrategyState> {
        let ids = self.quotes.map(|(bid, ask)| (bid.get(), ask.get()));
        vike_model::StrategyState::of(&ids).ok()
    }
    fn load_state(
        &mut self,
        state: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        let ids: Option<(u64, u64)> = state.read().unwrap_or(None);
        self.quotes = ids.and_then(|(bid, ask)| Some((OrderStrategyId::new(bid)?, OrderStrategyId::new(ask)?)));
        Ok(())
    }
}

pub fn events<B: OrderBroker + 'static>(params: &Params) -> Box<dyn Strategy<B> + Send> {
    let mode = params.get("mode").and_then(ParamValue::as_str).unwrap_or("quote").to_string();
    Box::new(QuoteProbe { quotes: None, out: false, mode })
}
"#;

    /// A file that logs ONE warning of its own, from its `events` entry (so at the `Open`).
    pub const LOG_PROBE: &str = r#"
use vike_marketdata::Bar;
use vike_model::params::Params;
use vike_model::{OrderBroker, Strategy};

struct LogProbe;

impl<B: OrderBroker> Strategy<B> for LogProbe {
    fn on_bar(&mut self, _broker: &mut B, _bar: &Bar) {}
}

pub fn events<B: OrderBroker + 'static>(_params: &Params) -> Box<dyn Strategy<B> + Send> {
    tracing::warn!(rungs = 3, "f3-log-probe: a file's own warning");
    Box::new(LogProbe)
}
"#;

    pub fn main(args: &[String]) -> ExitCode {
        // This binary plays the hub: the boot's step 0 first, so no descriptor it inherited (CI's runner
        // hands it two pipes) reaches the strategy process, which would refuse it.
        let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
        if let Err(why) = vike_sandbox::probe() {
            println!("SKIP: this box cannot apply the jail ({why}); nothing to prove here");
            return ExitCode::SUCCESS;
        }
        if let Some(at) = args.iter().position(|a| a == "--cpu-per-hook") {
            let dir =
                PathBuf::from(args.get(at + 1).expect("the folder `--prepare-latency` filled"));
            cpu_per_hook(&dir);
            return ExitCode::SUCCESS;
        }
        let prepare = args.iter().any(|a| a == "--prepare-latency");
        let dir = if prepare {
            let me = std::env::current_exe().expect("this binary's path");
            me.parent().expect("this binary's directory").join("sandbox-latency")
        } else {
            PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("live-child-strategy-files")
        };
        let book = build(BOOK_PROBE, "book_probe.rs", &dir);
        let quote = build(QUOTE_PROBE, "quote_probe.rs", &dir);
        if prepare {
            let me = std::env::current_exe().expect("this binary's path");
            std::fs::copy(&book, dir.join("book_probe.so")).expect("place the book probe");
            std::fs::copy(&quote, dir.join("quote_probe.so")).expect("place the quote probe");
            std::fs::write(dir.join("program"), me.to_string_lossy().as_bytes()).expect("program");
            println!("prepared {} (program {})", dir.display(), me.display());
            return ExitCode::SUCCESS;
        }
        super::a_live_childs_environment_holds_no_malloc_tunables();
        a_killed_child_cancels_nothing_and_its_restart_adopts_the_orders(&quote);
        a_hung_hook_is_killed_and_applies_nothing(&quote);
        a_stray_symbol_applies_nothing(&quote);
        a_missing_artifact_is_the_mounts_reason();
        a_linked_folder_in_the_live_path_is_refused(&quote);
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let maker = workspace.join("strategies/market_making/spread_maker.rs");
        let maker_text = std::fs::read_to_string(&maker)
            .unwrap_or_else(|e| panic!("{}: {e} (the shipped maker file)", maker.display()));
        the_spread_maker_file_quotes_in_the_sandbox_at_the_in_process_commission_floor(&build(
            &maker_text,
            "market_making/spread_maker.rs",
            &dir,
        ));
        super::a_files_own_warning_reaches_the_childs_stderr(&build(
            LOG_PROBE,
            "other/log_probe.rs",
            &dir,
        ));
        println!("{}: ok", super::NAME);
        ExitCode::SUCCESS
    }

    fn build(src: &str, name: &str, dir: &Path) -> PathBuf {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let env = render::child_env(&std::env::vars().collect());
        render::build_strategy_file(
            src,
            name,
            dir,
            &workspace,
            &cargo,
            &env,
            render::Profile::of_this_binary(),
            &render::CargoHomePin::disabled(),
        )
        .unwrap_or_else(|e| panic!("the template must build {name}:\n{e}"))
    }

    /// The production start of `command` (`SandboxCommand::start`: with `RING_BY_DEFAULT` on, sharing a fresh ring, so
    /// every check here runs the jailed child on the ring), recording each pid.
    fn launcher(
        command: vike_tradehub_core::remote_strategy::SandboxCommand,
        pids: Arc<Mutex<Vec<u32>>>,
    ) -> Launcher {
        Box::new(move || {
            let (launched, pid) = command.start()?;
            pids.lock().unwrap().push(pid);
            Ok(launched)
        })
    }

    /// `-- --cpu-per-hook <dir>`: what ONE hook of the quoting probe costs, the PIPE and the RING interleaved in this one
    /// build (`vike_tradehub_core::remote_strategy::use_shared_ring`), at 1,000 books a second and back to back. `dir`
    /// holds `quote_probe.so` (`--prepare-latency` fills it). Per run it prints a `CPU-PER-HOOK` line: the CPU of the
    /// supervisor's threads (`vt-remote-*`: the supervisor, the reader, the writer, the tail) and of the child process (each task's
    /// `schedstat` run time, user and kernel) over the timed hooks, per hook, and the round trip's p50 and p99 (a book
    /// sent to its two modifies at the venue, the latency harness's `sandbox-roundtrip`). The pacing thread and the core
    /// are not counted: they are the same work whatever crosses.
    fn cpu_per_hook(dir: &Path) {
        const HOOKS: u64 = 3_000;
        let command = vike_tradehub_core::remote_strategy::SandboxCommand {
            program: std::env::current_exe().expect("this binary"),
            args: vec![
                "strategy-sandbox".into(),
                "live".into(),
                dir.as_os_str().to_owned(),
                "quote_probe.so".into(),
            ],
        };
        for rep in 1..=5 {
            for ring in [false, true] {
                for (rate, gap) in
                    [("1000/s", Some(Duration::from_millis(1))), ("back-to-back", None)]
                {
                    vike_tradehub_core::remote_strategy::use_shared_ring(ring);
                    let n = node_of(command.clone(), "").expect("the probe opens");
                    quoting(&n);
                    let pid = *n.pids.lock().unwrap().last().expect("a child");
                    let mut trips = Vec::with_capacity(HOOKS as usize);
                    let before = cpu_ns(pid);
                    let mut next = Instant::now();
                    for i in 0..HOOKS {
                        if let Some(gap) = gap {
                            while Instant::now() < next {
                                std::hint::spin_loop();
                            }
                            next += gap;
                        }
                        let sent = Instant::now();
                        book(&n.core);
                        while n.venue.modifies.load(Ordering::Acquire) < 2 * (i + 2) {
                            std::hint::spin_loop();
                        }
                        trips.push(sent.elapsed().as_nanos() as u64);
                    }
                    let cpu = cpu_ns(pid).saturating_sub(before);
                    // each reply crossed the transport measured: the jailed child attached the ring, or was handed none
                    assert_eq!(
                        n.remote.ring_replies() >= HOOKS,
                        ring,
                        "ring {ring}: the replies' way"
                    );
                    trips.sort_unstable();
                    let at = |q: f64| trips[((trips.len() - 1) as f64 * q) as usize];
                    let transport = if ring { "ring" } else { "pipe" };
                    println!(
                        "CPU-PER-HOOK rep={rep} transport={transport} rate={rate} hooks={HOOKS} cpu_ns_per_hook={} \
                         p50_ns={} p99_ns={}",
                        cpu / HOOKS,
                        at(0.5),
                        at(0.99)
                    );
                    n.core.shutdown_and_join();
                }
            }
        }
    }

    /// The probe's two quotes placed and accepted, then its first modifies: every later book modifies both.
    fn quoting(n: &Node) {
        book(&n.core);
        until("the two quotes", || n.venue.submits.load(Ordering::SeqCst) == 2);
        let sender = n.core.event_sender();
        for order_client_id in n.venue.order_client_ids.lock().unwrap().clone() {
            let submitted = OrderSubmitted { order_client_id, timestamp: 0 };
            sender.blocking_send(Event::OrderSubmitted(submitted)).unwrap();
            let accepted = OrderAccepted { order_client_id, venue_order_id: None, timestamp: 0 };
            sender.blocking_send(Event::OrderAccepted(accepted)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(300));
        book(&n.core);
        until("the first modifies", || n.venue.modifies.load(Ordering::SeqCst) == 2);
    }

    /// The run time of this process's sandbox threads (`vt-remote-*`) and of every task of the child `pid`, in ns
    /// (`/proc/<task>/schedstat`'s first field: user and kernel time on a CPU).
    fn cpu_ns(pid: u32) -> u64 {
        let ran = |task: &Path| -> u64 {
            std::fs::read_to_string(task.join("schedstat"))
                .ok()
                .and_then(|s| s.split_whitespace().next()?.parse().ok())
                .unwrap_or(0)
        };
        let tasks = |dir: String| {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .collect::<Vec<_>>()
        };
        let ours: u64 = tasks("/proc/self/task".into())
            .iter()
            .filter(|t| {
                std::fs::read_to_string(t.join("comm")).is_ok_and(|c| c.starts_with("vt-remote"))
            })
            .map(|t| ran(t))
            .sum();
        ours + tasks(format!("/proc/{pid}/task")).iter().map(|t| ran(t)).sum::<u64>()
    }

    /// The venue client: it counts what reaches the venue and keeps the ids it was sent.
    #[derive(Clone, Default)]
    struct Venue {
        order_client_ids: Arc<Mutex<Vec<vike_model::orders::client_id::OrderIdKey>>>,
        submits: Arc<AtomicU64>,
        modifies: Arc<AtomicU64>,
        cancels: Arc<AtomicU64>,
    }

    impl ExecutionClient for Venue {
        type Sessions = vike_order_sessions::OrderSessions;

        fn submit(
            &mut self,
            request: &OrderRequest,
            _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
        ) -> Result<(), &'static str> {
            self.order_client_ids.lock().unwrap().push(request.order_client_id);
            self.submits.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn cancel(
            &mut self,
            _key: vike_model::orders::client_id::OrderIdKey,
            _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
            _intent: vike_model::OrderCancelIntent,
        ) -> Result<(), &'static str> {
            self.cancels.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn modify(
            &mut self,
            _order: &OrderRequest,
            _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
            _quantity: Option<f64>,
            _price: Option<f64>,
        ) -> Result<(), &'static str> {
            self.modifies.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
            Some(vike_venues::ModifySemantics::InPlaceTotal)
        }
    }

    struct Node {
        core: CoreHandle,
        remote: RemoteHandle,
        venue: Venue,
        pids: Arc<Mutex<Vec<u32>>>,
    }

    fn node(artifact: &Path, params: &str) -> Result<Node, String> {
        node_of(super::live_command(artifact), params)
    }

    /// [`node`] over the child `command` starts.
    fn node_of(
        command: vike_tradehub_core::remote_strategy::SandboxCommand,
        params: &str,
    ) -> Result<Node, String> {
        let pids = Arc::new(Mutex::new(Vec::new()));
        let spec = RemoteSpec {
            file: "market_making/quote_probe.rs".into(),
            sha256: "test".into(),
            params: params.into(),
            facts: vike_model::params::MountFacts {
                symbol: Some(vike_marketdata::Symbol::new("BTCUSDT")),
                venue: Some(vike_model::Venue::Sim),
                interval: vike_marketdata::interval::BarInterval::from_word("1m"),
                ..Default::default()
            },
            controller_id: None,
            build: super::BUILD.into(),
            held_reply_max_age: std::time::Duration::from_millis(
                vike_core::MOMENT_TIMEOUT_DEFAULT_MS.unsigned_abs(),
            ),
        };
        let (proxy, remote) = StrategySandboxed::open(spec, launcher(command, Arc::clone(&pids)))
            .map_err(|refused| refused.to_string())?;
        let venue = Venue::default();
        let engine = Engine::new(
            Account::new(1_000_000.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            venue.clone(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        let mount = StrategyHosted::Sandboxed(proxy)
            .into_build(MountPlacement::new(vike_model::Venue::Sim, "BTCUSDT", 0.0, 0.0))
            .into_mount();
        let core =
            spawn_core(engine, CoreConfig { strategy: Some(mount), ..CoreConfig::default() });
        remote.attach(core.event_sender());
        Ok(Node { core, remote, venue, pids })
    }

    /// **The production route of the shipped spread maker FILE** (plan 2b, the tradehub's sandboxed
    /// mount): built by the real builder from `strategies/market_making/spread_maker.rs`, opened in the
    /// sandbox on a live mount's facts (its grid and the static commission schedule's floor, as the tradehub's
    /// `config/sandboxed.rs` hands them), it prices at the floor the in-process maker armed
    /// (`vike_tradehub_core::commission_round_trip_maker_for`, the venue table's row of the mount's kept row); its account re-arm (`RemoteHandle::commission_rearm`)
    /// moves it to the account's own rate (`vike_model::commission_round_trip_maker`, the rate
    /// `vike_market_making::commission_floor_rearm` arms); and mounted on a core it quotes both sides.
    fn the_spread_maker_file_quotes_in_the_sandbox_at_the_in_process_commission_floor(
        artifact: &Path,
    ) {
        use vike_core::LiveBroker;
        use vike_model::{CommissionSchedule, Strategy, StrategyParams};

        // The test's paper venue client is the `sim` mount every check here uses; the floor is the one
        // hyperliquid's perpetual row of the commission table states, handed as the tradehub hands the floor of a
        // mount whose kept row is that perpetual's (this process holds no kept list, and no name is read for one).
        let (venue_name, symbol) = ("sim", "BTCUSDT");
        let floor = vike_model::commission_round_trip_maker(vike_venues::commission_schedule_for(
            "hyperliquid",
        ));
        assert!(floor.is_some(), "hyperliquid's perpetual row states a floor");
        let spec = RemoteSpec {
            file: "market_making/spread_maker.rs".into(),
            sha256: "test".into(),
            params: "qty = 0.001\n".into(),
            facts: vike_model::params::MountFacts {
                symbol: Some(vike_marketdata::Symbol::new(symbol)),
                venue: vike_model::Venue::from_word(venue_name),
                interval: vike_marketdata::interval::BarInterval::from_word("1m"),
                tick_size: Some(1.0),
                commission_round_trip_rate_static: floor,
                commission_round_trip_rate_account: None,
            },
            controller_id: None,
            build: super::BUILD.into(),
            held_reply_max_age: std::time::Duration::from_millis(
                vike_core::MOMENT_TIMEOUT_DEFAULT_MS.unsigned_abs(),
            ),
        };
        let pids = Arc::new(Mutex::new(Vec::new()));
        let launch = launcher(super::live_command(artifact), pids);
        let (proxy, remote) = StrategySandboxed::open(spec, launch).expect("the maker file opens");
        // The mount line the tradehub prints is the maker that RUNS on these facts, never the bare
        // table's outcome-token defaults (`price_domain=UnitInterval tick_size=0` on a perpetual).
        let echo = proxy.proxy().echo().expect("the maker file echoes");
        for (key, value) in
            [("tick_size", "1"), ("price_domain", "Unbounded"), ("horizon_mode", "ConstantTau")]
        {
            assert!(
                echo.iter().any(|(k, v)| k == key && v == value),
                "{key}={value} is not in the mount line: {echo:?}"
            );
        }
        let rate = |proxy: &RemoteStrategy| match Strategy::<LiveBroker>::params(proxy) {
            Some(StrategyParams::SpreadMaker(m)) => {
                m.avellaneda_stoikov.and_then(|a| a.commission_round_trip_rate)
            }
            other => panic!("not a spread maker's params: {other:?}"),
        };
        assert_eq!(
            rate(proxy.proxy()),
            floor,
            "the static floor, as the in-process maker armed it"
        );
        let schedule = CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 5.5 };
        let account_rate = vike_model::commission_round_trip_maker(schedule);
        assert_ne!(account_rate, floor, "a schedule whose rate moves the floor");
        assert!(remote.commission_rearm()(Some(schedule)).is_none(), "the mount keeps its proxy");
        assert_eq!(rate(proxy.proxy()), account_rate, "the account's own rate after the re-arm");

        let venue = Venue::default();
        let engine = Engine::new(
            Account::new(
                1_000_000.0,
                vike_model::Venue::from_word(venue_name).expect("a venue word"),
                None,
                BalanceMode::Delta,
            ),
            RiskGate::new(RiskLimits::new()),
            venue.clone(),
            vike_model::Venue::from_word(venue_name).expect("a venue word"),
            symbol,
        );
        let mount = StrategyHosted::Sandboxed(proxy)
            .into_build(MountPlacement::new(
                vike_model::Venue::from_word(venue_name).expect("a venue word"),
                symbol,
                0.0,
                0.0,
            ))
            .into_mount();
        let core =
            spawn_core(engine, CoreConfig { strategy: Some(mount), ..CoreConfig::default() });
        remote.attach(core.event_sender());
        for step in 0..5_u32 {
            let mid = 100_000.0 + f64::from(step);
            let mut b = vike_marketdata::L2Book::new(1.0);
            b.apply_snapshot(
                u64::from(step) + 1,
                &[vike_marketdata::L2BookLevel::new(mid - 1.0, 1.0)],
                &[vike_marketdata::L2BookLevel::new(mid + 1.0, 1.0)],
            );
            let update = vike_execution::BookUpdate {
                venue: vike_model::Venue::from_word(venue_name).expect("a venue word"),
                symbol: symbol.into(),
                book: Arc::new(b),
                lane: vike_execution::TickLaneNo::NONE,
            };
            core.tick_sender().book(update).expect("the core takes the book");
        }
        until("the maker's two quotes", || venue.submits.load(Ordering::SeqCst) >= 2);
        println!(
            "spread maker file: floor {floor:?} -> account rate {account_rate:?}, {} quotes",
            venue.submits.load(Ordering::SeqCst)
        );
        core.shutdown_and_join();
    }

    fn book(core: &CoreHandle) {
        let mut b = vike_marketdata::L2Book::new(0.01);
        b.apply_snapshot(
            1,
            &[vike_marketdata::L2BookLevel::new(100.0, 1.0)],
            &[vike_marketdata::L2BookLevel::new(100.02, 1.0)],
        );
        let update = vike_execution::BookUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            book: Arc::new(b),
            lane: vike_execution::TickLaneNo::NONE,
        };
        core.tick_sender().book(update).expect("the core takes the book");
    }

    fn until(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn a_killed_child_cancels_nothing_and_its_restart_adopts_the_orders(artifact: &Path) {
        let n = node(artifact, "").expect("the strategy opens");
        book(&n.core);
        until("the two quotes", || n.venue.submits.load(Ordering::SeqCst) == 2);
        // The venue takes both: their order events reach the child, which then sends its state.
        let sender = n.core.event_sender();
        for order_client_id in n.venue.order_client_ids.lock().unwrap().clone() {
            let id = || order_client_id;
            sender
                .blocking_send(Event::OrderSubmitted(OrderSubmitted {
                    order_client_id: id(),
                    timestamp: 0,
                }))
                .unwrap();
            sender
                .blocking_send(Event::OrderAccepted(OrderAccepted {
                    order_client_id: id(),
                    venue_order_id: None,
                    timestamp: 0,
                }))
                .unwrap();
        }
        std::thread::sleep(Duration::from_millis(500));
        book(&n.core);
        until("the first modifies", || n.venue.modifies.load(Ordering::SeqCst) == 2);
        // With the ring on, the jailed child ATTACHED it: its replies crossed it, never the pipe fallback.
        let (ring, on_ring) =
            (vike_tradehub_core::remote_strategy::RING_BY_DEFAULT, n.remote.ring_replies());
        assert_eq!(on_ring >= 2, ring, "the first child's replies on the ring: {on_ring}");

        let first = n.pids.lock().unwrap()[0];
        let killed = std::process::Command::new("kill").args(["-9", &first.to_string()]).status();
        assert!(killed.expect("kill runs").success(), "kill -9 {first}");
        until("the restart", || {
            n.pids.lock().unwrap().len() == 2 && n.remote.status() == RemoteStatus::Running
        });
        let reason = n.remote.last_reason().unwrap_or_default();
        assert!(reason.contains("killed by signal 9"), "the reason names the kill: {reason}");
        assert_eq!(n.venue.cancels.load(Ordering::SeqCst), 0, "a crash cancels nothing");
        let snap = n.core.snapshot();
        assert_eq!(snap.orders.len(), 2, "both quotes rest: {:?}", snap.orders);

        book(&n.core);
        until("the restarted child's modifies", || n.venue.modifies.load(Ordering::SeqCst) == 4);
        assert_eq!(n.venue.submits.load(Ordering::SeqCst), 2, "it adopted them: no second place");
        let restarted = n.remote.ring_replies();
        assert_eq!(restarted > on_ring, ring, "the restarted child on its fresh ring: {restarted}");
        n.core.shutdown_and_join();
        println!("ok: kill -9 cancels nothing; the restart adopts the resting quotes ({reason})");
    }

    fn a_hung_hook_is_killed_and_applies_nothing(artifact: &Path) {
        let n = node(artifact, "mode = \"hang\"\n").expect("the strategy opens");
        let t = Instant::now();
        book(&n.core);
        until("the restart", || n.pids.lock().unwrap().len() == 2);
        let reason = n.remote.last_reason().unwrap_or_default();
        assert!(reason.contains("hang: no reply to on_l2_book"), "{reason}");
        // The deadline is 1 s and the hang a minute: a slow restart on a loaded box is far under this bound.
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "killed at the deadline, not at the hook's end"
        );
        assert_eq!(n.venue.submits.load(Ordering::SeqCst), 0, "the hung hook applied nothing");
        n.core.shutdown_and_join();
        println!("ok: a hung hook is killed at the deadline ({reason})");
    }

    fn a_stray_symbol_applies_nothing(artifact: &Path) {
        let n = node(artifact, "mode = \"stray\"\n").expect("the strategy opens");
        book(&n.core);
        until("the restart", || n.pids.lock().unwrap().len() == 2);
        let reason = n.remote.last_reason().unwrap_or_default();
        // the pipe carries the outside id alone, so the supervisor cannot name its text (awaiting the owner)
        assert!(
            reason.contains(
                "garbage: an intent for an untraded symbol, which this mount does not trade"
            ),
            "{reason}"
        );
        assert_eq!(n.venue.submits.load(Ordering::SeqCst), 0, "none of the reply was applied");
        n.core.shutdown_and_join();
        println!("ok: garbage applies nothing ({reason})");
    }

    fn a_missing_artifact_is_the_mounts_reason() {
        let missing = Path::new("/nonexistent/vike/strategy.so");
        let Err(reason) = node(missing, "") else { panic!("a missing artifact opened") };
        println!("ok: a missing artifact does not open ({reason})");
    }

    /// A link anywhere in the live path refuses the child's jail, as it refuses a backtest's: `artifact`'s
    /// build folder, linked from a second builds directory, reaches the same file. Named directly, the child
    /// passes its jail (and goes on to the protocol, which this check does not speak: not exit 3); through
    /// the link it exits 3, its jail naming the artifact. The `live-load` verb (the deploy's pre-flight of a
    /// mounted file, `deploy/docker/vikectl`'s `load_mounts`) answers each by its exit: 0 for the file named
    /// directly, 3 through the link, and 4 for a regular file at an artifact's path that is no strategy file.
    fn a_linked_folder_in_the_live_path_is_refused(artifact: &Path) {
        let folder = artifact.parent().expect("the build folder");
        let sdk = folder.parent().and_then(Path::file_name).expect("the SDK folder's name");
        let linked = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("live-child-linked-builds");
        let _ = std::fs::remove_dir_all(&linked);
        std::fs::create_dir_all(linked.join(sdk)).expect("the second builds directory");
        let through = linked.join(sdk).join(folder.file_name().expect("the build folder's name"));
        std::os::unix::fs::symlink(folder, &through).expect("the linked build folder");
        let via_link = through.join(artifact.file_name().expect("the artifact's name"));
        assert!(
            via_link.is_file(),
            "the link must reach the artifact, or the refusal proves nothing"
        );
        let run = |verb: &str, artifact: &Path| {
            let mut command = super::live_command(artifact);
            command.args[1] = verb.into();
            let out = vike_sandbox::spawn_strategy_process(&command.program, &command.args)
                .expect("spawn the live verb")
                .wait_with_output()
                .expect("the live verb ends");
            (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
        };
        let jail = |artifact: &Path| run("live", artifact);
        let (direct, said) = jail(artifact);
        assert!(
            direct != Some(3) && !said.contains("no jail"),
            "named directly: {direct:?} {said}"
        );
        let (linked_code, said) = jail(&via_link);
        assert_eq!(linked_code, Some(3), "through the link the jail must refuse: {said}");
        assert!(said.contains(" is refused: "), "the jail names the artifact: {said}");
        println!("ok: a linked build folder in the live path is refused ({})", said.trim());

        let (loaded, said) = run("live-load", artifact);
        assert_eq!(loaded, Some(0), "live-load of the built file: {said}");
        let (linked_code, said) = run("live-load", &via_link);
        assert_eq!(linked_code, Some(3), "live-load through the link: the jail refuses: {said}");
        let garbage = linked.join(sdk).join("0badf11e").join(artifact.file_name().expect("name"));
        std::fs::create_dir_all(garbage.parent().expect("its folder")).expect("the folder");
        std::fs::write(&garbage, "not a strategy file\n").expect("the non-artifact");
        let (refused, said) = run("live-load", &garbage);
        assert_eq!(
            refused,
            Some(4),
            "live-load of a file that is no strategy: the loader refuses: {said}"
        );
        println!("ok: live-load answers 0 loaded, 3 the jail refused, 4 the loader refused");
    }
}

/// A live child holds NO `GLIBC_TUNABLES`, on its shared ring and on the pipe alike: a shell started the production way
/// (`SandboxCommand::start`) says what it holds. Those are a backtest's (`vike_sandbox::BACKTEST_GLIBC_TUNABLES`,
/// `crates/vike-backtesthub/src/strategy_sandbox/relay_tests.rs`'s `a_backtest_child_starts_with_the_malloc_tunables`);
/// a live mount lives for days. Leaves the ring forced on, as `RING_BY_DEFAULT` has it.
#[cfg(target_os = "linux")]
fn a_live_childs_environment_holds_no_malloc_tunables() {
    use vike_tradehub_core::remote_strategy::{SandboxCommand, use_shared_ring};
    let shell = SandboxCommand {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "printf 'tunables=%s\\n' \"${GLIBC_TUNABLES-none}\" >&2".into()],
    };
    for ring in [false, true] {
        use_shared_ring(ring);
        let (mut launched, _pid) = shell.start().expect("the shell starts as a live child");
        assert_eq!(launched.ring.is_some(), ring, "started on the ring: {ring}");
        let mut said = String::new();
        launched.reasons.take().expect("its stderr").read_to_string(&mut said).expect("its line");
        let _ = launched.child.wait();
        assert_eq!(said.trim(), "tunables=none", "a live child (ring: {ring}) holds none");
    }
    println!("ok: a live child holds no malloc tunables, on its shared ring and on the pipe");
}

/// The production command of the live verb (`SandboxCommand::multicall`) over an artifact the builder
/// answered: its builds directory is three folders up (`sdk-N/<folder>/<sha>.so`, decision 0296), and the
/// artifact is named under it, as the tradehub names it.
#[cfg(target_os = "linux")]
fn live_command(artifact: &std::path::Path) -> vike_tradehub_core::remote_strategy::SandboxCommand {
    let builds = artifact.ancestors().nth(3).unwrap_or(std::path::Path::new("/"));
    let beneath = artifact.strip_prefix(builds).unwrap_or(artifact);
    vike_tradehub_core::remote_strategy::SandboxCommand::multicall(builds, beneath)
        .expect("this binary's path")
}

#[cfg(target_os = "linux")]
mod log_probe {
    use std::io::Read;
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use vike_tradehub_core::remote_strategy::{Launcher, RemoteSpec, StrategySandboxed};

    /// The child's stderr, passed on to the supervisor's tail and copied here as it is read.
    struct Tee {
        inner: Box<dyn Read + Send>,
        copy: Arc<Mutex<Vec<u8>>>,
    }

    impl Read for Tee {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buffer)?;
            self.copy.lock().unwrap().extend_from_slice(&buffer[..n]);
            Ok(n)
        }
    }

    /// A strategy file's OWN `tracing::warn!` (F3's log slot, `ABI_VERSION` 9) appears in the sandbox
    /// child's stderr log, written by the child's subscriber: the child is the production verb, jailed,
    /// started by `SandboxCommand::start`, and the file warns at the `Open`.
    pub(super) fn a_files_own_warning_reaches_the_childs_stderr(artifact: &Path) {
        let copy = Arc::new(Mutex::new(Vec::new()));
        let command = super::live_command(artifact);
        let seen = Arc::clone(&copy);
        let launcher: Launcher = Box::new(move || {
            let (mut launched, _pid) = command.start()?;
            launched.reasons = launched.reasons.take().map(|inner| {
                Box::new(Tee { inner, copy: Arc::clone(&seen) }) as Box<dyn Read + Send>
            });
            Ok(launched)
        });
        let spec = RemoteSpec {
            file: "other/log_probe.rs".into(),
            sha256: "test".into(),
            params: String::new(),
            facts: vike_model::params::MountFacts {
                symbol: Some(vike_marketdata::Symbol::new("BTCUSDT")),
                venue: Some(vike_model::Venue::Sim),
                interval: vike_marketdata::interval::BarInterval::from_word("1m"),
                ..Default::default()
            },
            controller_id: None,
            build: super::BUILD.into(),
            held_reply_max_age: std::time::Duration::from_millis(
                vike_core::MOMENT_TIMEOUT_DEFAULT_MS.unsigned_abs(),
            ),
        };
        let (_proxy, _remote) =
            StrategySandboxed::open(spec, launcher).expect("the log probe opens");
        let deadline = Instant::now() + Duration::from_secs(20);
        let line = loop {
            let text = String::from_utf8_lossy(&copy.lock().unwrap()).into_owned();
            if let Some(line) = text.lines().find(|l| l.contains("f3-log-probe")) {
                break line.to_string();
            }
            assert!(
                Instant::now() < deadline,
                "the file's own warning never reached the child's stderr; it held: {text}"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(line.contains("WARN") && line.contains("rungs=3"), "{line}");
        println!("ok: the file's own warning is on the child's stderr: {line}");
    }
}
#[cfg(target_os = "linux")]
use log_probe::a_files_own_warning_reaches_the_childs_stderr;
