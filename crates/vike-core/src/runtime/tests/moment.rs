//! LIVE MOMENTS (decision 0307's step 3, `crate::runtime::moment`), white-box over the real `dispatch` path: two
//! series of one venue, each heard by its own mount on a paper book. A moment waits for every bar it expects and
//! folds them as one; its timeout lets it go ahead without one, said once; a series that missed five moments in a
//! row is no longer waited for until its next bar; a later bar of the venue lets the waiting moment go first; a bar
//! whose moment went ahead folds its fills, history and price with no step, said once; a re-close while it waits is
//! the newer bar; a symbol admitted, given back and admitted again has its bars reach its own book (the moment plan's
//! book position). At boot, before a mounted series has any bar, its first moment waits for it as later ones do: by
//! two mounts' series and by one mount's declared leg, the timeout journaled, the leg mount's step held until the late
//! first bar completes its set (`held_steps.rs` holds the rest of that rule).

use super::*;
use std::sync::Mutex as TestMutex;
use std::sync::atomic::AtomicI64;
use vike_model::Venue;

use vike_execution::Account;
use vike_journal::{Journal, JournalFileConfig, JournalRecord, MomentTimeoutCause};
use vike_model::RiskLimits;
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;

use crate::runtime::test_support::{
    BOOK_NOTES, MOMENT_TIMEOUT_NOTES, core_of, param, params_of, said_note, said_notes, said_times,
};
use crate::scratch::Scratch;
use vike_errors::List;
use vike_marketdata::test_support::bar_interval;
use vike_model::SymbolId;

const H: i64 = 3_600_000;
/// An hour's open, the first bar's.
const T0: i64 = 472_222 * H;
const BTC: &str = "BTCUSDT";
const ETH: &str = "ETHUSDT";

/// What each step read: `(mount, bar open, own position, closed bars it held)`.
type Log = Arc<TestMutex<Vec<(&'static str, i64, f64, usize)>>>;

/// Logs what it read at every bar and buys 1 at market on the bar opened at `buy_at`.
struct Probe {
    label: &'static str,
    buy_at: Option<i64>,
    log: Log,
}

impl Strategy<LiveBroker<'_>> for Probe {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let read = (self.label, bar.timestamp, b.position_now().0, b.history().len());
        self.log.lock().unwrap().push(read);
        if self.buy_at == Some(bar.timestamp) {
            b.place(SymbolId::OWN, "", 1, 1.0, vike_model::OrderPlacement::Market, false);
        }
    }
}

type Core = CoreThread<ExecutionClientPaperMulti>;

/// A core on venue `sim` with a stated `paper` account, a book for BTCUSDT and ETHUSDT, one mount on each 1h series
/// (BTCUSDT's first), the ETHUSDT one buying on the bar opened at `eth_buy_at`, and a clock the test moves.
fn rig(eth_buy_at: Option<i64>) -> (Core, Log, Arc<AtomicI64>) {
    let log = Log::default();
    let now = Arc::new(AtomicI64::new(T0 + H));
    let mut client = ExecutionClientPaperMulti::new();
    client.add_book(ExecutionClientPaper::new(Venue::Sim, BTC, 0.0, 0.0, 0.0));
    client.add_book(ExecutionClientPaper::new(Venue::Sim, ETH, 0.0, 0.0, 0.0));
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        BTC,
    );
    engine.share_sessions(vike_model::test_support::table());
    engine.set_extra_symbols(vec![ETH.into()]);
    engine.set_tier(vike_model::AccountTier::Paper);
    let probe = |label, buy_at| {
        let strategy = Box::new(Probe { label, buy_at, log: Arc::clone(&log) });
        let mut mount = crate::testkit::mount_of(vike_model::Venue::Sim, label, "1h", strategy);
        mount.controller_id = Some(label.to_string());
        mount
    };
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(probe(BTC, None)),
        extra_mounts: vec![probe(ETH, eth_buy_at)],
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    (core_of(engine, Vec::new(), config), log, now)
}

/// The bar of `symbol` opened `k` hours after `T0`, closing at `100 + k`.
fn bar(symbol: &str, k: i64) -> Ingest {
    let close = 100.0 + k as f64;
    Ingest::BarClose(BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        interval: vike_marketdata::test_support::bar_interval("1h"),
        bar: Bar::ohlcv(T0 + k * H, close, close, close, close, 1.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    })
}

/// Both series' bars opened at hour `k`, ETHUSDT's first: one moment.
fn both(core: &mut Core, now: &AtomicI64, k: i64) {
    now.store(T0 + (k + 1) * H, Ordering::Relaxed);
    core.dispatch(bar(ETH, k));
    core.dispatch(bar(BTC, k));
}

/// The `sim` moment closing at `close` went ahead without `symbol`'s hourly series at its 2000 ms timeout.
fn deadline(close: i64, symbol: &str) -> vike_errors::ErrorCode {
    let missing = List::of([crate::NoteCoreItem::Series {
        venue: Venue::Sim,
        symbol: vike_marketdata::Symbol::new(symbol),
        interval: bar_interval("1h"),
    }]);
    NoteCoreData::MomentDeadline { venue: Venue::Sim, close, missing, timeout_ms: 2000 }
        .error_code()
}

/// The steps the log holds at the bar opened at hour `k`, in step order.
fn steps_at(log: &Log, k: i64) -> Vec<&'static str> {
    log.lock().unwrap().iter().filter(|r| r.1 == T0 + k * H).map(|r| r.0).collect()
}

/// **A moment waits for every bar it expects and folds them as one, ranked**: ETHUSDT's bar comes first and waits
/// (its series was expected beside BTCUSDT's), and BTCUSDT's completes the moment inside its dispatch: the BTCUSDT
/// mount (slot 0) steps first, whatever order the bars came in. Nothing is said.
#[test]
fn a_moment_waits_for_its_bars_and_folds_them_in_rank() {
    let (mut core, log, now) = rig(None);
    both(&mut core, &now, 0);
    now.store(T0 + 2 * H, Ordering::Relaxed);
    core.dispatch(bar(ETH, 1));
    assert_eq!(core.cold.open_moments.len(), 1, "the ETHUSDT bar waits for BTCUSDT's");
    assert!(
        core.rare & crate::runtime::core_thread::RARE_OPEN_MOMENTS != 0,
        "the open moment sets its bit"
    );
    assert!(steps_at(&log, 1).is_empty(), "nothing of the moment stepped");
    core.dispatch(bar(BTC, 1));
    assert!(core.cold.open_moments.is_empty());
    assert_eq!(
        core.rare & crate::runtime::core_thread::RARE_OPEN_MOMENTS,
        0,
        "the folded moment clears it"
    );
    assert_eq!(steps_at(&log, 1), vec![BTC, ETH], "one fold, in rank");
    assert_eq!(said_notes(&core, &MOMENT_TIMEOUT_NOTES).len(), 0);
}

/// **A bar that does not come within the timeout**: the moment goes ahead at the boundary once
/// `MOMENT_TIMEOUT_DEFAULT_MS` passed from its first bar (not a millisecond before), without it, said once; after
/// FIVE moments in a row without it the series is no longer waited for, and its next bar is waited for again.
#[test]
fn a_moment_goes_ahead_at_its_timeout_and_a_series_missing_five_sleeps() {
    let (mut core, log, now) = rig(None);
    both(&mut core, &now, 0);
    for k in 1..=5 {
        let at = T0 + (k + 1) * H;
        now.store(at, Ordering::Relaxed);
        core.dispatch(bar(BTC, k));
        assert_eq!(core.cold.open_moments.len(), 1, "hour {k}: BTCUSDT waits for ETHUSDT");
        core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS - 1);
        assert!(steps_at(&log, k).is_empty(), "hour {k}: still waiting a millisecond before");
        core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS);
        assert_eq!(steps_at(&log, k), vec![BTC], "hour {k}: the moment went ahead without ETHUSDT");
    }
    let first = deadline(T0 + 2 * H, ETH);
    assert_eq!(said_times(&core, first), 1, "each timeout said once");
    assert_eq!(said_notes(&core, &MOMENT_TIMEOUT_NOTES).len(), 5);
    // the sixth: ETHUSDT missed five in a row, and is waited for no more
    now.store(T0 + 7 * H, Ordering::Relaxed);
    core.dispatch(bar(BTC, 6));
    assert!(core.cold.open_moments.is_empty(), "a sleeping series is not waited for");
    assert_eq!(steps_at(&log, 6), vec![BTC]);
    // its next bar wakes it: it opens its own moment (nothing of BTCUSDT closes then) and is waited for again
    both(&mut core, &now, 7);
    assert_eq!(steps_at(&log, 7), vec![BTC, ETH]);
    now.store(T0 + 9 * H, Ordering::Relaxed);
    core.dispatch(bar(BTC, 8));
    assert_eq!(core.cold.open_moments.len(), 1, "awake again: BTCUSDT waits for it");
}

/// **A later bar of the venue lets the waiting moment go first**: BTCUSDT's next bar comes while the moment before
/// waits for ETHUSDT; that moment goes ahead (said, a later bar came first), then the new bar opens its own.
#[test]
fn a_later_bar_of_the_venue_lets_the_waiting_moment_go_first() {
    let (mut core, log, now) = rig(None);
    both(&mut core, &now, 0);
    now.store(T0 + 2 * H, Ordering::Relaxed);
    core.dispatch(bar(BTC, 1));
    now.store(T0 + 3 * H, Ordering::Relaxed);
    core.dispatch(bar(BTC, 2));
    assert_eq!(steps_at(&log, 1), vec![BTC], "the waiting moment went first");
    assert_eq!(said_note(&core, NoteCoreDataId::MomentSuperseded.word()).len(), 1);
    assert_eq!(core.cold.open_moments.len(), 1, "the new bar waits for ETHUSDT's");
}

/// **A LATE bar folds without a step, said once**: ETHUSDT's mount buys at hour 1; its bar of hour 2 comes after
/// the moment of hour 2 went ahead without it, so the ETHUSDT mount takes no step at hour 2, while the bar's open
/// fills the buy, joins the history and marks; the next step reads both. A re-close of a bar is no late bar.
#[test]
fn a_late_bar_fills_and_marks_and_steps_nothing() {
    let (mut core, log, now) = rig(Some(T0 + H));
    both(&mut core, &now, 0);
    both(&mut core, &now, 1);
    let at = T0 + 3 * H;
    now.store(at, Ordering::Relaxed);
    core.dispatch(bar(BTC, 2));
    core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS);
    assert_eq!(steps_at(&log, 2), vec![BTC], "the moment went ahead without ETHUSDT");
    now.store(at + 5_000, Ordering::Relaxed);
    core.dispatch(bar(ETH, 2));
    assert_eq!(steps_at(&log, 2), vec![BTC], "the late bar stepped no strategy");
    let (symbol, interval) = (ETH.into(), bar_interval("1h"));
    let late = NoteCoreData::LateBar {
        venue: Venue::Sim,
        symbol,
        interval,
        close: T0 + 3 * H,
        late_ms: 5000,
    };
    assert_eq!(said_times(&core, late.error_code()), 1);
    let eth = SeriesKey::from_words("sim", ETH, "1h").expect("roster words");
    let eth = &core.hot.bars[&eth];
    assert_eq!(eth.closed.len(), 3, "the late bar joined the history");
    core.dispatch(bar(ETH, 2)); // the same window again: a re-close, P0's
    assert_eq!(said_note(&core, NoteCoreDataId::LateBar.word()).len(), 1, "said once");
    both(&mut core, &now, 3);
    let eth_reads: Vec<_> =
        log.lock().unwrap().iter().filter(|r| r.0 == ETH).map(|r| (r.1, r.2, r.3)).collect();
    assert_eq!(
        eth_reads,
        [(T0, 0.0, 1), (T0 + H, 0.0, 2), (T0 + 3 * H, 1.0, 4)],
        "the next step holds the late bar and the buy it filled"
    );
}

/// **A window that closes again while its moment waits is the newer bar**: the moment folds the re-closed bar once.
#[test]
fn a_reclose_while_the_moment_waits_is_the_newer_bar() {
    let (mut core, log, now) = rig(None);
    both(&mut core, &now, 0);
    now.store(T0 + 2 * H, Ordering::Relaxed);
    core.dispatch(bar(ETH, 1));
    core.dispatch(bar(ETH, 1));
    assert_eq!(core.cold.open_moments.len(), 1);
    core.dispatch(bar(BTC, 1));
    assert_eq!(steps_at(&log, 1), vec![BTC, ETH], "each mount stepped once");
}

/// **An order placed while its moment WAITS does not fill on that moment's bar** (the moments spec's §3.8): the ETHUSDT
/// bar of hour 1 waits for BTCUSDT's, and an operator's market buy of ETHUSDT comes in meanwhile. When the moment goes,
/// the ETHUSDT bar of hour 1 (its open 101, every price of it from before the buy) fills nothing; the bar of hour 2,
/// all after the buy, fills it at its open, 102. Without the guard the buy filled at 101, on prices from before it.
#[test]
fn an_order_placed_while_its_moment_waits_fills_on_the_next_bar() {
    let (mut core, _log, now) = rig(None);
    both(&mut core, &now, 0);
    now.store(T0 + 2 * H + 500, Ordering::Relaxed);
    core.dispatch(bar(ETH, 1));
    assert_eq!(core.cold.open_moments.len(), 1, "the ETHUSDT bar waits for BTCUSDT's");
    let buy = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: ETH.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(buy)))));
    core.dispatch(bar(BTC, 1));
    assert!(core.cold.open_moments.is_empty(), "the moment went");
    let both_sides = vike_model::events::PositionSide::Both;
    let held = |core: &Core| core.hot.engine.position_and_average_of_key(ETH.into(), both_sides);
    assert_eq!(held(&core).0, 0.0, "the bar that closed before the buy filled nothing");
    both(&mut core, &now, 2);
    assert_eq!(held(&core), (1.0, 102.0), "the next bar's open filled it");
}

/// A core on venue `sim` with a stated `paper` account on BTCUSDT ALONE, whose client holds BTCUSDT's book and opens a
/// symbol's book at its first order (`with_book_maker`), one mount on BTCUSDT's 1h series.
fn rig_admitting() -> (Core, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(T0 + H));
    let mut client = ExecutionClientPaperMulti::new().with_book_maker(|symbol| {
        ExecutionClientPaper::new(Venue::Sim, symbol.as_str(), 0.0, 0.0, 0.0)
    });
    client.add_book(ExecutionClientPaper::new(Venue::Sim, BTC, 0.0, 0.0, 0.0));
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        BTC,
    );
    engine.share_sessions(vike_model::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    let strategy = Box::new(Probe { label: BTC, buy_at: None, log: Log::default() });
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(vike_model::Venue::Sim, BTC, "1h", strategy)),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    (core_of(engine, Vec::new(), config), now)
}

/// Hour `k`'s bars of ETHUSDT (at `1000 + k`) then BTCUSDT (at `100 + k`): one moment, two prices no book shares.
fn pair(core: &mut Core, now: &AtomicI64, k: i64) {
    now.store(T0 + (k + 1) * H, Ordering::Relaxed);
    for (symbol, price) in [(ETH, 1000.0 + k as f64), (BTC, 100.0 + k as f64)] {
        core.dispatch(Ingest::BarClose(BarUpdate {
            venue: vike_model::Venue::Sim,
            symbol: symbol.into(),
            interval: vike_marketdata::test_support::bar_interval("1h"),
            bar: Bar::ohlcv(T0 + k * H, price, price, price, price, 1.0),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
    }
}

/// ETHUSDT admitted on the account (`release` false) or given back (true).
fn admit_eth(core: &mut Core, release: bool) {
    let grid = vike_model::SymbolGrid {
        tick_size: Some(0.01),
        lot_size: Some(0.001),
        ..Default::default()
    };
    core.dispatch(Ingest::Command(Command::AdmitSymbol(Box::new(
        vike_execution::SymbolAdmission {
            route_key: vike_execution::testing::account_key("sim"),
            symbol: ETH.into(),
            grid,
            contract_value: None,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: None,
            quote_rate: None,
            rate_as_of_ms: None,
            initial_margin_requirement: None,
            release,
            margin_mode: None,
        },
    ))));
}

/// An operator's market order of one `symbol` on `side`.
fn market(core: &mut Core, symbol: &str, side: i32) {
    let order = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        side,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(order)))));
}

/// **A symbol admitted mid-run, given back and admitted again: its bars reach its own book, and so do the others'**
/// (decision 0308's moment plan keeps each series' book POSITION in its client, `ExecutionClient::book_index`, and the
/// fills at the open hand it to `on_bar_sides_at`). ETHUSDT is admitted with no book: its position is planned as none,
/// and the book its first order opens is found by its symbol until the plan moves; BTCUSDT's position is its own. Given
/// back, ETHUSDT's bars reach no book; admitted again, its position is planned as its book's. Every fill is at its own
/// symbol's open (ETHUSDT at 1000 + k, BTCUSDT at 100 + k), and a debug build checks each kept position and the
/// client's position against its hash on every bar.
#[test]
fn a_symbol_admitted_mid_run_and_given_back_has_its_bars_reach_its_own_book() {
    let (mut core, now) = rig_admitting();
    let both_sides = vike_model::events::PositionSide::Both;
    let held =
        |core: &Core, symbol| core.hot.engine.position_and_average_of_key(symbol, both_sides);
    let planned = |core: &mut Core, symbol: &str| {
        let key = SeriesKey::from_words("sim", symbol, "1h").expect("roster words");
        let id = core.hot.bars.get_index_of(&key);
        let id = id.expect("the series is filed");
        core.series_account(id).map(|account| (account, core.series_book(id)))
    };
    pair(&mut core, &now, 0);
    assert_eq!(
        planned(&mut core, ETH),
        None,
        "ETHUSDT is no symbol of the account: no book takes its bar"
    );
    admit_eth(&mut core, false);
    pair(&mut core, &now, 1);
    assert_eq!(planned(&mut core, ETH), Some((0, usize::MAX)), "admitted, with no book yet");
    market(&mut core, ETH, 1);
    market(&mut core, BTC, 1);
    pair(&mut core, &now, 2);
    assert_eq!(planned(&mut core, BTC), Some((0, 0)));
    assert_eq!(held(&core, ETH.into()), (1.0, 1002.0), "the maker's book, found by its symbol");
    assert_eq!(held(&core, BTC.into()), (1.0, 102.0), "BTCUSDT's book, by its position");
    market(&mut core, ETH, -1);
    pair(&mut core, &now, 3);
    assert_eq!(held(&core, ETH.into()).0, 0.0, "flat at 1003");
    admit_eth(&mut core, true);
    let given_back = said_note(&core, NoteCoreRoutingId::GivenBack.word());
    assert_eq!(given_back.iter().filter(|code| param(code, "symbol") == ETH).count(), 1);
    pair(&mut core, &now, 4);
    assert_eq!(planned(&mut core, ETH), None, "given back: no book takes its bar");
    market(&mut core, BTC, -1);
    pair(&mut core, &now, 5);
    assert_eq!(held(&core, BTC.into()).0, 0.0, "BTCUSDT's own book closed it at 105");
    admit_eth(&mut core, false);
    pair(&mut core, &now, 6);
    assert_eq!(planned(&mut core, ETH), Some((0, 1)), "admitted again: its book's position");
    market(&mut core, ETH, 1);
    pair(&mut core, &now, 7);
    assert_eq!(held(&core, ETH.into()), (1.0, 1007.0), "its own book, by its position");
}

/// **At boot a moment waits for a mounted series that has no bar yet**: ETHUSDT's first bar comes before BTCUSDT has
/// any. It waits for BTCUSDT's (every mounted series is expected from its first moment, as in a backtest), and
/// BTCUSDT's completes the moment: one fold, in rank. Before, the ETHUSDT mount decided at once, on its bar alone.
#[test]
fn at_boot_a_moment_waits_for_a_mounted_series_with_no_bar_yet() {
    let (mut core, log, _now) = rig(None);
    core.dispatch(bar(ETH, 0));
    assert_eq!(core.cold.open_moments.len(), 1, "ETHUSDT's first bar waits for BTCUSDT's first");
    assert!(steps_at(&log, 0).is_empty(), "no mount decided on one series' bar alone");
    core.dispatch(bar(BTC, 0));
    assert!(core.cold.open_moments.is_empty());
    assert_eq!(steps_at(&log, 0), vec![BTC, ETH], "one fold, in rank");
    assert_eq!(said_notes(&core, &MOMENT_TIMEOUT_NOTES).len(), 0);
}

/// What each step of [`Legs`] stepped on: `(the bar's series symbol, its open)`.
type LegLog = Arc<TestMutex<Vec<(String, i64)>>>;

/// Logs the series symbol and open of every bar it steps on.
struct Legs(LegLog);

impl Strategy<LiveBroker<'_>> for Legs {
    fn on_bar(&mut self, _: &mut LiveBroker, bar: &Bar) {
        let symbol = bar.symbol.as_ref().map_or(String::new(), |s| s.as_str().to_string());
        self.0.lock().unwrap().push((symbol, bar.timestamp));
    }
}

/// [`rig`]'s account with ONE mount on BTCUSDT's 1h series trading ETHUSDT as a declared leg (a rebalance's shape),
/// journaled into `dir`.
fn rig_leg(dir: &Scratch) -> (Core, LegLog, Arc<AtomicI64>) {
    let log = LegLog::default();
    let now = Arc::new(AtomicI64::new(T0 + H));
    let mut client = ExecutionClientPaperMulti::new();
    client.add_book(ExecutionClientPaper::new(Venue::Sim, BTC, 0.0, 0.0, 0.0));
    client.add_book(ExecutionClientPaper::new(Venue::Sim, ETH, 0.0, 0.0, 0.0));
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        BTC,
    );
    engine.share_sessions(vike_model::test_support::table());
    engine.set_extra_symbols(vec![ETH.into()]);
    engine.set_tier(vike_model::AccountTier::Paper);
    let mut mount =
        crate::testkit::mount_of(Venue::Sim, BTC, "1h", Box::new(Legs(Arc::clone(&log))));
    mount.symbols = vec![MountLeg::same_venue(ETH)];
    mount.controller_id = Some("legs".into());
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes: 4 << 20, flush_every: 64 },
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    };
    (core_of(engine, Vec::new(), config), log, now)
}

/// **At boot a moment waits for a declared leg's first bar, up to its timeout, journaled**: the mount trades BTCUSDT
/// and ETHUSDT and neither has a bar. BTCUSDT's first bar waits for ETHUSDT's; nothing steps a millisecond before the
/// timeout; at it the moment goes ahead without ETHUSDT, said once and journaled (`MomentTimeout`, its cause the
/// deadline), and the mount's step is held: it decides only with every bar of its set (decision 0307 as amended
/// 2026-12-13). ETHUSDT's first bar, late, folds and completes the set: the mount steps once on both hour-0 bars; the
/// next moment holds both. Before, the mount decided on BTCUSDT's first bar at once, then again on ETHUSDT's at the
/// same close.
#[test]
fn at_boot_a_moment_waits_for_a_legs_first_bar_up_to_its_timeout_journaled() {
    let dir = Scratch::reserved("vco-moment-boot-leg");
    let (mut core, log, now) = rig_leg(&dir);
    let at = T0 + H;
    core.dispatch(bar(BTC, 0));
    assert_eq!(core.cold.open_moments.len(), 1, "BTCUSDT's first bar waits for ETHUSDT's first");
    core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS - 1);
    assert!(log.lock().unwrap().is_empty(), "still waiting a millisecond before its timeout");
    core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS);
    let step = |symbol: &str, k: i64| (symbol.to_string(), T0 + k * H);
    assert!(
        log.lock().unwrap().is_empty(),
        "the moment went ahead without ETHUSDT; the step waits for it"
    );
    assert_eq!(said_times(&core, deadline(at, ETH)), 1, "said once");
    now.store(at + 5_000, Ordering::Relaxed);
    core.dispatch(bar(ETH, 0));
    let first = [step(BTC, 0), step(ETH, 0)];
    assert_eq!(
        *log.lock().unwrap(),
        first,
        "the late first bar completed the set: one step on both"
    );
    let late = said_note(&core, NoteCoreDataId::LateBar.word());
    let series = |code: &vike_errors::ErrorCode| {
        params_of(code, &["venue", "symbol", "interval"]) == ["sim", ETH, "1h"]
    };
    assert_eq!(late.iter().filter(|code| series(code)).count(), 1);
    now.store(T0 + 2 * H, Ordering::Relaxed);
    core.dispatch(bar(ETH, 1));
    assert_eq!(core.cold.open_moments.len(), 1, "ETHUSDT's bar waits for BTCUSDT's");
    core.dispatch(bar(BTC, 1));
    let steps = [step(BTC, 0), step(ETH, 0), step(BTC, 1), step(ETH, 1)];
    assert_eq!(*log.lock().unwrap(), steps, "one fold, BTCUSDT then its leg");
    drop(core);

    let timeouts: Vec<_> = Journal::read_all(&dir, &vike_model::test_support::table())
        .unwrap()
        .into_iter()
        .filter_map(|r| match r {
            JournalRecord::MomentTimeout {
                now_ms, venue, close_ms, series, inputs, cause, ..
            } => Some((now_ms, venue, close_ms, series, inputs.len(), cause)),
            _ => None,
        })
        .collect();
    let eth = vike_model::SeriesKey::from_words("sim", ETH, "1h").expect("a series");
    let deadline = MomentTimeoutCause::Deadline;
    let want = (at + crate::MOMENT_TIMEOUT_DEFAULT_MS, Venue::Sim, at, vec![eth], 0, deadline);
    assert_eq!(timeouts, [want], "the one timeout, journaled with what it waited for");
}

/// A strategy that hears steps (`ABI_VERSION` 17): logs each bar and each step, the step's participants with their
/// closes in slot order (its own symbol, then its leg).
struct Basket(Arc<TestMutex<Vec<String>>>);

impl Strategy<LiveBroker<'_>> for Basket {
    fn hears_bar_steps(&self) -> bool {
        true
    }
    fn on_bar(&mut self, _: &mut LiveBroker, bar: &Bar) {
        let symbol = bar.symbol.as_ref().map_or("", |s| s.as_str());
        self.0.lock().unwrap().push(format!("bar {symbol} {}", bar.timestamp));
    }
    fn on_bar_step(&mut self, _: &mut LiveBroker, step: &vike_model::BarStep<'_>) {
        let names = [BTC, ETH];
        let heard: Vec<String> = step
            .participants()
            .map(|slot| {
                format!("{}={}", names[slot.index()], step.bar(slot).map_or(f64::NAN, |b| b.close))
            })
            .collect();
        self.0.lock().unwrap().push(format!("step {} {}", step.timestamp, heard.join(",")));
    }
}

/// **A mount's step follows its LAST series of the moment** (P6, `CoreThread::deliver_bar_step`): one mount on
/// BTCUSDT with ETHUSDT as a leg hears both bars of a moment, its own first whatever order they came in, then ONE step
/// holding both, by slot; once per moment.
#[test]
fn a_mounts_step_follows_its_last_series_of_the_moment_with_both_bars() {
    let log: Arc<TestMutex<Vec<String>>> = Arc::default();
    let now = Arc::new(AtomicI64::new(T0 + H));
    let mut client = ExecutionClientPaperMulti::new();
    client.add_book(ExecutionClientPaper::new(Venue::Sim, BTC, 0.0, 0.0, 0.0));
    client.add_book(ExecutionClientPaper::new(Venue::Sim, ETH, 0.0, 0.0, 0.0));
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        BTC,
    );
    engine.share_sessions(vike_model::test_support::table());
    engine.set_extra_symbols(vec![ETH.into()]);
    engine.set_tier(vike_model::AccountTier::Paper);
    let mut mount =
        crate::testkit::mount_of(Venue::Sim, BTC, "1h", Box::new(Basket(Arc::clone(&log))));
    mount.symbols = vec![MountLeg::same_venue(ETH)];
    mount.controller_id = Some("basket".into());
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let mut core = core_of(engine, Vec::new(), config);
    for k in 0..2 {
        both(&mut core, &now, k);
    }
    let open = |k: i64| T0 + k * H;
    let close = |k: i64| 100.0 + k as f64;
    let mut want = Vec::new();
    for k in 0..2 {
        want.push(format!("bar {BTC} {}", open(k)));
        want.push(format!("bar {ETH} {}", open(k)));
        want.push(format!("step {} {BTC}={},{ETH}={}", open(k), close(k), close(k)));
    }
    assert_eq!(*log.lock().unwrap(), want);
}

/// A core over a recording client on venue `sim` with one mount on BTCUSDT `interval` (a [`Probe`]), its clock `now`.
fn book_rig(
    interval: &str,
    now: &Arc<AtomicI64>,
) -> CoreThread<vike_execution::testing::RecordingClient> {
    let probe = Box::new(Probe { label: BTC, buy_at: None, log: Log::default() });
    let clock = Arc::clone(now);
    crate::runtime::test_support::core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(Venue::Sim, BTC, interval, probe)),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    })
}

/// BTCUSDT's `interval` bar opened at `open`, flat at 100.
fn btc_bar(interval: &str, open: i64) -> Box<BarUpdate> {
    Box::new(BarUpdate {
        venue: Venue::Sim,
        symbol: BTC.into(),
        interval: vike_marketdata::test_support::bar_interval(interval),
        bar: Bar::ohlcv(open, 100.0, 100.0, 100.0, 100.0, 1.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    })
}

/// BTCUSDT's `interval` series seeded with the bars opened at `opens`.
fn btc_seed(interval: &str, opens: &[i64]) -> Ingest {
    Ingest::BarSeed(Box::new(BarSeed {
        venue: Venue::Sim,
        symbol: BTC.into(),
        interval: vike_marketdata::test_support::bar_interval(interval),
        bars: opens.iter().map(|&open| btc_bar(interval, open).bar).collect(),
    }))
}

/// **The book moves to a longer interval and back, said once each** (decision 0307 item 9, amended 2026-12-09, the
/// owner's fallback): BTCUSDT 1h and 4h, the 4h traded, the 1h filed by its seed and stopping after hour 2. The 00–04
/// 4h bar is input-only (the 1h two closes behind); the 04–08 one takes the paper book (six behind: `BOOK MOVED`) and
/// the 08–12 one keeps it. The 1h's 11–12 bar comes late and overlaps the span the 4h bar judged: input-only. Its 12–13
/// bar takes the book back (`BOOK BACK`), and the 12–16 4h bar is input-only again.
#[test]
fn the_book_moves_to_a_longer_interval_and_back_said_once_each() {
    let t = T0 - T0.rem_euclid(4 * H);
    let now = Arc::new(AtomicI64::new(t));
    let mut core = book_rig("4h", &now);
    core.dispatch(btc_seed("1h", &[t, t + H]));
    // (interval, open in hours from `t`, length in hours)
    let bars = [
        ("4h", 0, 4),
        ("4h", 4, 4),
        ("4h", 8, 4),
        ("1h", 11, 1),
        ("1h", 12, 1),
        ("1h", 13, 1),
        ("4h", 12, 4),
    ];
    for (interval, open, hours) in bars {
        now.store(t + (open + hours) * H, Ordering::Relaxed);
        core.dispatch(Ingest::BarClose(*btc_bar(interval, t + open * H)));
    }
    let handed: Vec<i64> = core.hot.engine.client.bars.iter().map(|b| b.timestamp).collect();
    let books = said_notes(&core, &BOOK_NOTES);
    assert_eq!(handed, [4, 8, 12, 13].map(|k| t + k * H), "{books:?}");
    let moved = said_note(&core, NoteCoreDataId::BookMoved.word());
    let series =
        |code: &vike_errors::ErrorCode| params_of(code, &["venue", "symbol", "from", "to"]);
    assert_eq!(
        moved.iter().map(series).collect::<Vec<_>>(),
        [["sim", BTC, "1h", "4h"]],
        "{books:?}"
    );
    let (from, to) = (bar_interval("4h"), bar_interval("1h"));
    let back = NoteCoreData::BookBack { venue: Venue::Sim, symbol: BTC.into(), from, to };
    assert_eq!(said_times(&core, back.error_code()), 1, "{books:?}");
    assert_eq!(books.len(), 2, "nothing else said: {books:?}");
}

/// **A trade-count bar takes no silent time series' place, and says so once** (the owner's rulings of 2026-12-09: a
/// count series is input-only while a time series of its symbol is filed, and a main series gone silent with nothing to
/// take over is said): BTCUSDT on 1m and `1000t`, the 1m filed by its seed and silent after 12:02. The count bar closing
/// at 12:07:59.9 (the 1m five closes behind) reaches no book and says `main 1m silent, no fallback`; the next count bar
/// says nothing more.
#[test]
fn a_count_bar_takes_no_silent_time_series_place_and_says_so_once() {
    const M: i64 = 60_000;
    let now = Arc::new(AtomicI64::new(T0));
    let mut core = book_rig("1000t", &now);
    core.dispatch(btc_seed("1m", &[T0, T0 + M]));
    for (open, close) in [(2 * M, 8 * M - 100), (8 * M, 10 * M)] {
        now.store(T0 + close, Ordering::Relaxed);
        core.dispatch(Ingest::CountBarClose {
            update: btc_bar("1000t", T0 + open),
            close_ms: T0 + close,
        });
    }
    assert!(core.hot.engine.client.bars.is_empty(), "no count bar reached the book");
    let books = said_notes(&core, &BOOK_NOTES);
    let silent = said_note(&core, NoteCoreDataId::BookSilent.word());
    let series = |code: &vike_errors::ErrorCode| params_of(code, &["venue", "symbol", "main"]);
    assert_eq!(silent.iter().map(series).collect::<Vec<_>>(), [["sim", BTC, "1m"]], "{books:?}");
    assert_eq!(books.len(), 1, "nothing else said: {books:?}");
}
