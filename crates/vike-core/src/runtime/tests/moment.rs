//! LIVE MOMENTS (decision 0307's step 3, `crate::runtime::moment`), white-box over the real `dispatch` path: two
//! series of one venue, each heard by its own mount on a paper book. A moment waits for every bar it expects and
//! folds them as one; its timeout lets it go ahead without one, said once; a series that missed five moments in a
//! row is no longer waited for until its next bar, and a real account holding its symbol says `BARS MISSING` once a
//! stretch and closes nothing, while a paper mount's own share of it closes at the fifth miss (not the fourth) at its
//! last bar's close, a fill the mount hears, its own reversing order taken, and a stopped mount's share stays; a later
//! bar of the venue lets the waiting moment go first; a bar
//! whose moment went ahead folds its fills, history and price with no step, said once; a re-close while it waits is
//! the newer bar; a symbol admitted, given back and admitted again has its bars reach its own book (the moment plan's
//! book position). At boot, before a mounted series has any bar, its first moment waits for it as later ones do: by
//! two mounts' series and by one mount's declared leg, the timeout journaled, the leg mount's step held until the late
//! first bar completes its set (`held_steps.rs` holds the rest of that rule). A daily FX series beside an hour one
//! keeps its moment across both changes of the clocks, its day rolled at 17:00 New York (21:00 or 22:00 UTC), and at
//! boot, before its first bar, it is expected on that day too. A BARS FILL (the bars a reconnect lost) folds each bar
//! late with no step, on a core that assembles no moment too, skips a bar the series holds, joins the moment open at a
//! bar's close, and fills a resting order on the bar that crosses it.

use super::*;
use std::sync::Mutex as TestMutex;
use std::sync::atomic::AtomicI64;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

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
    let eth = Box::new(Probe { label: ETH, buy_at: eth_buy_at, log: Arc::clone(&log) });
    rig_with(log, eth)
}

/// [`rig`] with `eth` the ETHUSDT mount's strategy, the BTCUSDT mount's a [`Probe`] logging into `log`.
fn rig_with(
    log: Log,
    eth: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
) -> (Core, Log, Arc<AtomicI64>) {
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
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(vec![ETH.into()]);
    engine.set_tier(vike_model::AccountTier::Paper);
    let named = |label: &str, strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>| {
        let mut mount = crate::testkit::mount_of(vike_model::Venue::Sim, label, "1h", strategy);
        mount.controller_id = Some(label.to_string());
        mount
    };
    let btc = Box::new(Probe { label: BTC, buy_at: None, log: Arc::clone(&log) });
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(named(BTC, btc)),
        extra_mounts: vec![named(ETH, eth)],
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

/// [`rig`] with its `sim` account at `tier`, holding `held` ETHUSDT: both series' hour-0 bars, then two stretches of
/// five moments ETHUSDT misses (hours 1 to 5 and 7 to 11), its hour-6 bar between them. Answers the core.
fn two_stretches(tier: vike_model::AccountTier, held: f64) -> Core {
    let (mut core, _log, now) = rig(None);
    core.hot.engine.set_tier(tier);
    let key =
        (vike_model::InstrumentKey::new(Venue::Sim, ETH), vike_model::events::PositionSide::Both);
    let entry =
        vike_execution::PositionEntry { size: held, average_price: 100.0, ..Default::default() };
    core.hot.engine.account.positions.insert(key, entry);
    both(&mut core, &now, 0);
    for stretch in [1, 7] {
        for k in stretch..stretch + 5 {
            let at = T0 + (k + 1) * H;
            now.store(at, Ordering::Relaxed);
            core.dispatch(bar(BTC, k));
            core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS);
        }
        both(&mut core, &now, stretch + 5);
    }
    core
}

/// How many log lines say `BARS MISSING`.
fn bars_missing_lines(lines: &[&str]) -> usize {
    lines.iter().filter(|l| l.contains("BARS MISSING")).count()
}

/// **A real venue's account never closes a position for missing bars; it says `BARS MISSING` once a stretch**
/// (decision 0307 item 8): the `sim` account at the `demo` tier holds 2 ETHUSDT, and ETHUSDT's fifth missed moment in a
/// row says one WARN, naming the series and the account, in each of two stretches; the position is not closed.
#[tracing_test::traced_test]
#[test]
fn a_real_account_says_bars_missing_once_a_stretch_and_closes_nothing() {
    let core = two_stretches(vike_model::AccountTier::Demo, 2.0);
    let both_sides = vike_model::events::PositionSide::Both;
    assert_eq!(core.hot.engine.position_and_average_of_key(ETH.into(), both_sides).0, 2.0);
    logs_assert(|lines: &[&str]| {
        let said: Vec<&&str> = lines.iter().filter(|l| l.contains("BARS MISSING")).collect();
        if said.len() != 2 {
            return Err(format!("not once a stretch: {said:?}"));
        }
        let named = said.iter().all(|l| l.contains("WARN") && l.contains("sim:ETHUSDT:1h"));
        if !named {
            return Err(format!("not a WARN naming the series: {said:?}"));
        }
        Ok(())
    });
}

/// **A paper account whose position no strategy holds, and a real one holding nothing there, say no `BARS MISSING`**:
/// the paper four-bar close is each strategy's own share's (`a_paper_mounts_share_closes_at_its_last_close_*`), and a
/// position no mount holds is the operator's, which it does not close; a real account with nothing on the symbol has
/// nothing to close.
#[tracing_test::traced_test]
#[test]
fn a_paper_account_or_a_flat_real_one_says_no_bars_missing() {
    two_stretches(vike_model::AccountTier::Paper, 2.0);
    two_stretches(vike_model::AccountTier::Demo, 0.0);
    logs_assert(|lines: &[&str]| match bars_missing_lines(lines) {
        0 => Ok(()),
        n => Err(format!("{n} BARS MISSING lines")),
    });
}

/// What a [`Hearer`] heard: each fill's `(side, size, price, stamp, mode)`.
type Heard = Arc<TestMutex<Vec<(i32, f64, f64, i64, vike_model::FillMode)>>>;

/// The ETHUSDT mount of [`long_eth`]: logs each step into the rig's log as [`Probe`] does, buys 1 at market on its bar
/// of hour 1, rests `sell` (a sell limit's `(qty, price)`) on its bar of hour 3, and keeps every fill it hears.
struct Hearer {
    sell: Option<(f64, f64)>,
    heard: Heard,
    log: Log,
}

impl Strategy<LiveBroker<'_>> for Hearer {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let read = (ETH, bar.timestamp, b.position_now().0, b.history().len());
        self.log.lock().unwrap().push(read);
        if bar.timestamp == T0 + H {
            b.place(SymbolId::OWN, "", 1, 1.0, vike_model::OrderPlacement::Market, false);
        }
        if let Some((qty, price)) = self.sell.filter(|_| bar.timestamp == T0 + 3 * H) {
            b.place(SymbolId::OWN, "", -1, qty, vike_model::OrderPlacement::Limit { price }, false);
        }
    }

    fn on_fill(&mut self, _b: &mut LiveBroker, fill: &vike_model::Fill) {
        let heard = (fill.side, fill.size, fill.price, fill.timestamp, fill.mode);
        self.heard.lock().unwrap().push(heard);
    }
}

/// [`rig_with`] whose ETHUSDT mount (slot 1) is a [`Hearer`] resting `sell`, and both series' bars of hours 0 to 3: the
/// buy of hour 1 filled at hour 2's open (102), so the mount holds a share of 1 whose last bar closed at 103.
fn long_eth(sell: Option<(f64, f64)>) -> (Core, Log, Heard, Arc<AtomicI64>) {
    let (log, heard) = (Log::default(), Heard::default());
    let eth = Box::new(Hearer { sell, heard: Arc::clone(&heard), log: Arc::clone(&log) });
    let (mut core, log, now) = rig_with(log, eth);
    // a core with mounts captures its fills, as `prepare_engines` arms it: what credits a mount's share
    core.hot.engine.collect_applied_fills = true;
    for k in 0..=3 {
        both(&mut core, &now, k);
    }
    assert_eq!(core.hot.mount_attribution[1].size, 1.0, "PREMISE: the ETHUSDT mount holds 1");
    (core, log, heard, now)
}

/// BTCUSDT's bars of `hours` alone, each moment let go at its timeout: one ETHUSDT miss each.
fn btc_alone(core: &mut Core, now: &AtomicI64, hours: std::ops::Range<i64>) {
    for k in hours {
        let at = T0 + (k + 1) * H;
        now.store(at, Ordering::Relaxed);
        core.dispatch(bar(BTC, k));
        core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS);
    }
}

/// **The fifth missed moment closes a paper strategy's OWN share at its last bar's close, and it hears the fill as its
/// own** (decision 0307 item 8, the owner's answer of 2026-12-28): the ETHUSDT mount holds 1 bought at 102, and its
/// series' last bar closed at 103; BTCUSDT's hours 4 to 8 come alone. At the fifth miss (the moment closing at hour 9)
/// the core sells exactly the mount's share: the account and the share are flat, the share booked +1, and the mount
/// heard ONE sell of 1 at 103, made at the close and stamped at that moment's close. Its next bar steps it flat.
#[test]
fn a_paper_mounts_share_closes_at_its_last_close_at_the_fifth_miss_and_it_hears_its_fill() {
    let (mut core, log, heard, now) = long_eth(None);
    btc_alone(&mut core, &now, 4..8);
    assert_eq!(core.hot.mount_attribution[1].size, 1.0, "four misses close nothing");
    btc_alone(&mut core, &now, 8..9);
    let both_sides = vike_model::events::PositionSide::Both;
    let share = &core.hot.mount_attribution[1];
    assert_eq!(
        (share.size, share.realized_pnl),
        (0.0, 1.0),
        "the share sold at 103, bought at 102"
    );
    assert_eq!(core.hot.engine.position_and_average_of_key(ETH.into(), both_sides).0, 0.0);
    let heard = heard.lock().unwrap().clone();
    assert_eq!(heard.len(), 2, "its buy, then its close: {heard:?}");
    assert_eq!(heard[1], (-1, 1.0, 103.0, T0 + 9 * H, vike_model::FillMode::Close));
    both(&mut core, &now, 9);
    let reads: Vec<(i64, f64)> =
        log.lock().unwrap().iter().filter(|r| r.0 == ETH).map(|r| (r.1, r.2)).collect();
    assert_eq!(reads.last(), Some(&(T0 + 9 * H, 0.0)), "its next bar steps it flat");
}

/// **Bars back before the fifth miss close nothing, and the count starts again**: four ETHUSDT misses, its bar of hour
/// 8, four more misses: the share stays; the fifth miss after that bar closes it at that bar's close, 108.
#[test]
fn a_paper_share_is_not_closed_before_the_fifth_miss_and_its_bar_resets_the_count() {
    let (mut core, _log, heard, now) = long_eth(None);
    btc_alone(&mut core, &now, 4..8);
    both(&mut core, &now, 8);
    btc_alone(&mut core, &now, 9..13);
    assert_eq!(core.hot.mount_attribution[1].size, 1.0, "four misses after its bar close nothing");
    assert_eq!(heard.lock().unwrap().len(), 1, "only its buy was heard");
    btc_alone(&mut core, &now, 13..14);
    assert_eq!(core.hot.mount_attribution[1].size, 0.0, "the fifth miss after its bar closes it");
    let last = heard.lock().unwrap().last().copied();
    assert_eq!(last.map(|f| f.2), Some(108.0), "at the close of its last bar, hour 8's");
}

/// **What the strategy rests that would reverse its closed share is taken first** (the close's D6, `send_close`): the
/// mount rests a sell limit of 2 at 105 on its long 1. The fifth miss sells the share and cancels that limit, so the
/// bar of hour 9 (opening at 109, through 105) fills nothing: the share stays flat. Left resting, it would sell 2 and
/// leave the share short 2.
#[test]
fn a_paper_four_bar_close_takes_the_strategys_order_that_would_reverse_it() {
    let (mut core, _log, _heard, now) = long_eth(Some((2.0, 105.0)));
    btc_alone(&mut core, &now, 4..9);
    assert_eq!(core.hot.mount_attribution[1].size, 0.0, "the fifth miss closed the share");
    both(&mut core, &now, 9);
    both(&mut core, &now, 10);
    assert_eq!(core.hot.mount_attribution[1].size, 0.0, "the limit was taken: nothing reversed it");
}

/// **A strategy the operator stopped keeps its share at the fifth miss** (the owner's «ok» of 2026-12-28 to "the rule
/// closes only RUNNING strategies' shares"): the ETHUSDT mount holds 1 and is stopped keeping it
/// (`UnmountPosition::Keep`); five ETHUSDT misses close nothing: the account still holds 1 and no fill is heard.
#[test]
fn a_paper_four_bar_close_leaves_a_stopped_strategys_share() {
    let (mut core, _log, heard, now) = long_eth(None);
    core.dispatch(Ingest::Command(Command::UnmountStrategy {
        controller_id: ETH.into(),
        position: vike_model::UnmountPosition::Keep,
    }));
    btc_alone(&mut core, &now, 4..9);
    let both_sides = vike_model::events::PositionSide::Both;
    assert_eq!(core.hot.engine.position_and_average_of_key(ETH.into(), both_sides).0, 1.0);
    assert_eq!(heard.lock().unwrap().len(), 1, "only its buy was heard");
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
    // a core with mounts captures its fills, as `prepare_engines` arms it: what credits a mount's share
    core.hot.engine.collect_applied_fills = true;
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
/// symbol's book at its first order (`with_book_maker`), one mount on BTCUSDT's 1h series: a core that assembles no
/// moment.
fn rig_admitting() -> (Core, Log, Arc<AtomicI64>) {
    let log = Log::default();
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
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    let strategy = Box::new(Probe { label: BTC, buy_at: None, log: Arc::clone(&log) });
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(crate::testkit::mount_of(vike_model::Venue::Sim, BTC, "1h", strategy)),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    (core_of(engine, Vec::new(), config), log, now)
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
    let (mut core, _log, now) = rig_admitting();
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
    engine.share_sessions(vike_order_sessions::test_support::table());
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

    let timeouts: Vec<_> = Journal::read_all(&dir, &vike_order_sessions::test_support::table())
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
    engine.share_sessions(vike_order_sessions::test_support::table());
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
) -> CoreThread<vike_execution::testing::RecordingClient<OrderSessions>> {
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

const DAY: i64 = 24 * H;
const EUR: &str = "EURUSD";
const GBP: &str = "GBPUSD";

/// Epoch-ms for a UTC instant.
fn utc(y: i64, mo: u32, d: u32, h: i64) -> i64 {
    vike_utility::calendar::days_from_civil(y, mo, d) * DAY + h * H
}

/// A core on oanda with a stated `paper` account, a book for EURUSD and GBPUSD, one mount on EURUSD 1h (slot 0) and
/// one on GBPUSD 1d (slot 1), every series under the FX week's calendar as the tradehub answers an FX pair's
/// (`CoreConfig::series_calendar`), and a clock the test moves.
fn fx_rig() -> (Core, Log, Arc<AtomicI64>) {
    let log = Log::default();
    let now = Arc::new(AtomicI64::new(0));
    let mut client = ExecutionClientPaperMulti::new();
    client.add_book(ExecutionClientPaper::new(Venue::Oanda, EUR, 0.0, 0.0, 0.0));
    client.add_book(ExecutionClientPaper::new(Venue::Oanda, GBP, 0.0, 0.0, 0.0));
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Oanda, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Oanda,
        EUR,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(vec![GBP.into()]);
    engine.set_tier(vike_model::AccountTier::Paper);
    let probe = |label, interval| {
        let strategy = Box::new(Probe { label, buy_at: None, log: Arc::clone(&log) });
        let mut mount = crate::testkit::mount_of(Venue::Oanda, label, interval, strategy);
        mount.controller_id = Some(label.to_string());
        mount
    };
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(probe(EUR, "1h")),
        extra_mounts: vec![probe(GBP, "1d")],
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        series_calendar: Some(Box::new(|_: SeriesKey| Some(vike_venues::session::FX_WEEK))),
        ..CoreConfig::default()
    };
    (core_of(engine, Vec::new(), config), log, now)
}

/// Oanda's closed `interval` bar of `symbol` opened at `open`.
fn fx_bar(symbol: &str, interval: &str, open: i64) -> Ingest {
    Ingest::BarClose(BarUpdate {
        venue: Venue::Oanda,
        symbol: symbol.into(),
        interval: bar_interval(interval),
        bar: Bar::ohlcv(open, 1.1, 1.1, 1.1, 1.1, 1.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    })
}

/// What [`fx_week`] saw: the closes after Thursday's at which an hour bar left its moment WAITING, the opens of the
/// daily bars the GBPUSD mount stepped on, and how many `LATE BAR` and `MOMENT TIMEOUT` lines were said.
type FxWeek = (Vec<i64>, Vec<i64>, usize, usize);

/// [`fx_rig`] through a week whose clocks change on its weekend: GBPUSD's daily bars opened at `days` (Thursday's,
/// Friday's and Monday's, each from 17:00 New York, a day long), and every EURUSD hour bar while the FX market trades
/// in it, from the one closing with Thursday's daily bar to the one closing with Monday's. Each comes at its close,
/// the hour bar first, after the drain-loop boundary at that clock (a moment left waiting an hour before goes at its
/// timeout).
fn fx_week(days: [i64; 3]) -> FxWeek {
    let (mut core, log, now) = fx_rig();
    let closes = days.map(|open| open + DAY);
    let mut waits = Vec::new();
    for hour in (closes[0] - H..closes[2]).step_by(H as usize) {
        let close = hour + H;
        let trades = (hour..close)
            .step_by(vike_model::MS_PER_MINUTE as usize)
            .any(|t| vike_venues::session::FX_WEEK.is_open_civil(t));
        if !trades {
            continue;
        }
        now.store(close, Ordering::Relaxed);
        core.release_due_moments(close);
        core.dispatch(fx_bar(EUR, "1h", hour));
        if close > closes[0] && !core.cold.open_moments.is_empty() {
            waits.push(close);
        }
        if let Some(k) = closes.iter().position(|&c| c == close) {
            core.dispatch(fx_bar(GBP, "1d", days[k]));
        }
    }
    let gbp = log.lock().unwrap().iter().filter(|r| r.0 == GBP).map(|r| r.1).collect();
    let late = said_note(&core, NoteCoreDataId::LateBar.word()).len();
    (waits, gbp, late, said_notes(&core, &MOMENT_TIMEOUT_NOTES).len())
}

/// **A daily FX bar keeps its moment across the March change of the clocks** (the FX day rolls at 17:00 New York):
/// Friday 2026-03-06's bar closes at 22:00 UTC (EST), Monday 2026-03-09's at 21:00 UTC (EDT, from Sunday's 21:00 UTC
/// open). No hour moment of the week's first day waits for the daily bar (it is not due before its close), the moment
/// at Monday's close waits for it as Friday's did, and the GBPUSD mount steps on it: nothing late, nothing timed out.
#[test]
fn a_daily_fx_bar_keeps_its_moment_across_the_march_change_of_the_clocks() {
    let days = [utc(2026, 3, 4, 22), utc(2026, 3, 5, 22), utc(2026, 3, 8, 21)];
    assert_eq!(
        fx_week(days),
        (vec![utc(2026, 3, 6, 22), utc(2026, 3, 9, 21)], days.to_vec(), 0, 0),
        "(waits, GBPUSD steps, late bars, timeouts)"
    );
}

/// **A daily FX bar keeps its moment across the November change of the clocks**: Friday 2026-10-30's bar closes at
/// 21:00 UTC (EDT), Monday 2026-11-02's at 22:00 UTC (EST, from Sunday's 22:00 UTC open). The moment at Monday's 21:00
/// UTC hour does not wait for it, the one at its close does, and the GBPUSD mount steps on it.
#[test]
fn a_daily_fx_bar_keeps_its_moment_across_the_november_change_of_the_clocks() {
    let days = [utc(2026, 10, 28, 21), utc(2026, 10, 29, 21), utc(2026, 11, 1, 22)];
    assert_eq!(
        fx_week(days),
        (vec![utc(2026, 10, 30, 21), utc(2026, 11, 2, 22)], days.to_vec(), 0, 0),
        "(waits, GBPUSD steps, late bars, timeouts)"
    );
}

/// **A day OFF the FX cut keeps its plain step across both changes** (a control: the same answers with the calendar
/// read or not): a venue that rolls its day at 16:00 UTC in both seasons (IG's) is not on the 17:00 New York cut, so
/// its grid is the plain day under the FX week's calendar too (decision 0329, verdict 3). Its moments wait at 16:00
/// UTC on Friday and on Monday, before and after each change of the clocks, and its mount steps on every bar.
#[test]
fn a_day_off_the_fx_cut_keeps_its_plain_step_across_both_changes_of_the_clocks() {
    for (days, waits) in [
        (
            [utc(2026, 3, 4, 16), utc(2026, 3, 5, 16), utc(2026, 3, 8, 16)],
            vec![utc(2026, 3, 6, 16), utc(2026, 3, 9, 16)],
        ),
        (
            [utc(2026, 10, 28, 16), utc(2026, 10, 29, 16), utc(2026, 11, 1, 16)],
            vec![utc(2026, 10, 30, 16), utc(2026, 11, 2, 16)],
        ),
    ] {
        assert_eq!(
            fx_week(days),
            (waits, days.to_vec(), 0, 0),
            "(waits, GBPUSD steps, late bars, timeouts)"
        );
    }
}

/// [`fx_rig`] from a boot with no bar of either series: every EURUSD hour bar of the FX day opened at `day` (from
/// 17:00 New York, a day long, the market open throughout), then GBPUSD's first daily bar, that day's, right after the
/// hour bar closing with it. Each comes at its close, after the drain-loop boundary at that clock. The same
/// [`FxWeek`], its waits from the first hour on.
fn fx_boot(day: i64) -> FxWeek {
    let (mut core, log, now) = fx_rig();
    let mut waits = Vec::new();
    for hour in (day..day + DAY).step_by(H as usize) {
        let close = hour + H;
        now.store(close, Ordering::Relaxed);
        core.release_due_moments(close);
        core.dispatch(fx_bar(EUR, "1h", hour));
        if !core.cold.open_moments.is_empty() {
            waits.push(close);
        }
        if close == day + DAY {
            core.dispatch(fx_bar(GBP, "1d", day));
        }
    }
    let gbp = log.lock().unwrap().iter().filter(|r| r.0 == GBP).map(|r| r.1).collect();
    let late = said_note(&core, NoteCoreDataId::LateBar.word()).len();
    (waits, gbp, late, said_notes(&core, &MOMENT_TIMEOUT_NOTES).len())
}

/// **At boot a daily FX series with no bar yet is expected on its FX day** (decision 0307 as amended 2026-12-27): the
/// node starts at 17:00 New York, before GBPUSD has a bar. No hour moment waits for it at 00:00 UTC, where the plain
/// UTC grid put its first close; the moment at the day's close waits for it, and the GBPUSD mount steps on its first
/// bar: nothing late, nothing timed out. In winter (the day from 22:00 UTC) and in summer (from 21:00 UTC). Before,
/// the 00:00 UTC moment waited in vain, its timeout counted GBPUSD's miss, and GBPUSD's first bar then folded LATE: no
/// decision on the boot's first day.
#[test]
fn at_boot_a_daily_fx_series_with_no_bar_yet_is_expected_on_its_fx_day() {
    for day in [utc(2026, 3, 4, 22), utc(2026, 6, 2, 21)] {
        assert_eq!(
            fx_boot(day),
            (vec![day + DAY], vec![day], 0, 0),
            "(waits, GBPUSD steps, late bars, timeouts)"
        );
    }
}

/// The 1h bar opened `k` hours after `T0`, flat at `close`.
fn flat(k: i64, close: f64) -> Bar {
    Bar::ohlcv(T0 + k * H, close, close, close, close, 1.0)
}

/// A BARS FILL of `symbol`'s 1h series (MOM-6, `Ingest::BarFill`): the bars `(k, close)` its feed lost, oldest first.
fn fill(symbol: &str, bars: &[(i64, f64)]) -> Ingest {
    Ingest::BarFill(Box::new(BarSeed {
        venue: Venue::Sim,
        symbol: symbol.into(),
        interval: bar_interval("1h"),
        bars: bars.iter().map(|&(k, close)| flat(k, close)).collect(),
    }))
}

/// **A fill on a core that assembles no moment steps nothing and says one line** (MOM-6, decision 0307 item 7):
/// BTCUSDT's feed lost hours 1 to 3. Their fill folds each as a late bar: no step at a missed close, one `BARS FILLED`
/// naming the three, no `LATE BAR`. The next live close steps once, the three in its history.
#[test]
fn a_fill_on_a_one_series_core_steps_nothing_and_the_next_close_reads_it() {
    let (mut core, log, now) = rig_admitting();
    assert_eq!(core.rare & crate::runtime::core_thread::RARE_ASSEMBLE_MOMENTS, 0, "no assembly");
    core.dispatch(bar(BTC, 0));
    now.store(T0 + 4 * H + 30_000, Ordering::Relaxed);
    core.dispatch(fill(BTC, &[(1, 101.0), (2, 102.0), (3, 103.0)]));
    assert_eq!(log.lock().unwrap().len(), 1, "no step at a missed close");
    let filled = NoteCoreData::BarsFilled {
        venue: Venue::Sim,
        symbol: BTC.into(),
        interval: bar_interval("1h"),
        first: T0 + 2 * H,
        last: T0 + 4 * H,
        count: 3,
    };
    assert_eq!(said_times(&core, filled.error_code()), 1, "one line for the fill");
    assert!(said_note(&core, NoteCoreDataId::LateBar.word()).is_empty(), "none per bar");
    now.store(T0 + 5 * H, Ordering::Relaxed);
    core.dispatch(bar(BTC, 4));
    let reads: Vec<_> = log.lock().unwrap().iter().map(|r| (r.1, r.3)).collect();
    assert_eq!(reads, [(T0, 1), (T0 + 4 * H, 5)], "one step, the filled bars in its history");
}

/// **A fill bar at or before the series' last close is skipped and replaces nothing**: hours 0 and 1 came live; a fill
/// of hours 0 to 2, the first two at another price, keeps the live bars and adds hour 2 alone, counted alone.
#[test]
fn a_fill_bar_at_or_before_the_last_close_is_skipped_and_replaces_nothing() {
    let (mut core, _log, now) = rig_admitting();
    core.dispatch(bar(BTC, 0));
    now.store(T0 + 2 * H, Ordering::Relaxed);
    core.dispatch(bar(BTC, 1));
    now.store(T0 + 3 * H + 1_000, Ordering::Relaxed);
    core.dispatch(fill(BTC, &[(0, 999.0), (1, 999.0), (2, 102.0)]));
    let btc = SeriesKey::from_words("sim", BTC, "1h").expect("roster words");
    let closes: Vec<f64> = core.hot.bars[&btc].closed.iter().map(|b| b.close).collect();
    assert_eq!(closes, [100.0, 101.0, 102.0], "the live bars kept, hour 2 added");
    let filled = said_note(&core, NoteCoreDataId::BarsFilled.word());
    let said = params_of(&filled[0], &["first", "last", "count"]);
    assert_eq!(said, [(T0 + 3 * H).to_string(), (T0 + 3 * H).to_string(), "1".into()]);
}

/// **A fill bar closing at the moment its venue holds open joins it**: ETHUSDT's feed drops; the moment of hour 1 goes
/// at its timeout without it, and BTCUSDT's hour 2 opens the next, waiting for it. ETHUSDT's fill of hours 1 and 2
/// folds hour 1 late (no step) and hands hour 2 to the waiting moment, which folds both mounts in rank, ETHUSDT's with
/// hour 1 in its history: one `BARS FILLED`, no `LATE BAR`.
#[test]
fn a_fill_bar_closing_at_the_open_moment_joins_it() {
    let (mut core, log, now) = rig(None);
    both(&mut core, &now, 0);
    let at = T0 + 2 * H;
    now.store(at, Ordering::Relaxed);
    core.dispatch(bar(BTC, 1));
    core.release_due_moments(at + crate::MOMENT_TIMEOUT_DEFAULT_MS);
    now.store(T0 + 3 * H, Ordering::Relaxed);
    core.dispatch(bar(BTC, 2));
    assert_eq!(core.cold.open_moments.len(), 1, "BTCUSDT's hour 2 waits for ETHUSDT's");
    now.store(T0 + 3 * H + 1_000, Ordering::Relaxed);
    core.dispatch(fill(ETH, &[(1, 101.0), (2, 102.0)]));
    assert!(core.cold.open_moments.is_empty(), "the fill's hour 2 completed the moment");
    assert_eq!(steps_at(&log, 1), vec![BTC], "hour 1 folded late: no ETHUSDT step");
    assert_eq!(steps_at(&log, 2), vec![BTC, ETH], "hour 2 joined its moment: one fold, in rank");
    let eth = log.lock().unwrap().iter().find(|r| r.0 == ETH && r.1 == T0 + 2 * H).map(|r| r.3);
    assert_eq!(eth, Some(3), "ETHUSDT decided with hour 1 in its history");
    assert!(said_note(&core, NoteCoreDataId::LateBar.word()).is_empty());
    assert_eq!(said_note(&core, NoteCoreDataId::BarsFilled.word()).len(), 1);
}

/// **An order resting before the hole fills on the fill bar that crosses it, at the price those bars give on time**
/// (P1 of a late bar): a buy limit at 102.5 rests after hour 0. The bars of hours 1 to 3 (104, 102, 103) come as a
/// fill: hour 1 does not reach it, hour 2 fills it. The same bars on time fill it at the same price.
#[test]
fn a_resting_order_fills_on_the_fill_bar_that_crosses_it_at_the_on_time_price() {
    let missed = [(1, 104.0), (2, 102.0), (3, 103.0)];
    let held = |filled: bool| {
        let (mut core, _log, now) = rig_admitting();
        core.dispatch(bar(BTC, 0));
        let buy = vike_model::OrderRequest {
            venue: Venue::Sim,
            symbol: BTC.into(),
            side: 1,
            qty: 1.0,
            price: Some(102.5),
            order_type: vike_model::OrderType::Limit,
            ..Default::default()
        };
        core.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(buy)))));
        if filled {
            now.store(T0 + 4 * H + 1_000, Ordering::Relaxed);
            core.dispatch(fill(BTC, &missed));
        } else {
            for (k, close) in missed {
                now.store(T0 + (k + 1) * H, Ordering::Relaxed);
                core.dispatch(Ingest::BarClose(BarUpdate {
                    venue: Venue::Sim,
                    symbol: BTC.into(),
                    interval: bar_interval("1h"),
                    bar: flat(k, close),
                    sides: None,
                    lane: vike_execution::SeriesLaneNo::NONE,
                }));
            }
        }
        let both_sides = vike_model::events::PositionSide::Both;
        core.hot.engine.position_and_average_of_key(BTC.into(), both_sides)
    };
    let filled = held(true);
    assert_eq!(filled.0, 1.0, "the resting buy filled on the fill");
    assert!(filled.1 <= 102.5, "on hour 2, the bar that crossed it: {filled:?}");
    assert_eq!(filled, held(false), "at the price the same bars give on time");
}
