//! **A crash's TAIL on an account that converts a quote currency (decision 0183), through the real restart**
//! (`crate::replay::restore_for_boot` + `RestoreReport::apply_to`, then a new core over the same journal and ownership
//! file): a fill or a venue liquidation journaled after the newest `Snapshot` is booked on the mount's closed-trade
//! ledger at assembly (`crate::runtime::closed_trades`'s "A restart"), and it must book what the ACCOUNT booked for
//! that event when it folded it, value, quantity and commission, never the event read again against the rate and the
//! position the book holds after the restart, and split among several holders as the live booking splits it.
//!
//! The account is in USD and the mounted symbol quoted in yen. Every rate is a JOURNALED admission stamped at its
//! bar's close (an order is born there, and the usual window would deny it `quote-rate-stale` an hour later), so the
//! boot's refold prices each event with the rate that preceded it. The rate MOVES between the event and the crash:
//! the book the next core holds is at [`R2`], the event was folded at [`R1`]. Every figure is a dyadic rational,
//! compared by `to_bits`.

use super::liquidation_shares::{
    LOTS_LEFT_SAID, assert_share_took_the_accounts_commission, operator_sells,
};
use super::*;
use crate::replay::{RestoreOutcome, RestoreReport, restore_for_boot};
use crate::runtime::test_support::{core_of, sim_engine_with};
use crate::scratch::Scratch;
use vike_order_sessions::OrderSessions;

/// 128 yen a dollar: the rate every event of a test is folded at.
const R1: f64 = 1.0 / 128.0;
/// The rate the book holds at the crash, 1.25 times [`R1`] (one step, inside `MAX_QUOTE_RATE_STEP`).
const R2: f64 = 5.0 / 512.0;
/// A fill's commission in yen: [`COMMISSION`] dollars at [`R1`].
const YEN_COMMISSION: f64 = 64.0;

/// One test's directories: the journal's, the strategy state's (the ownership file) and the restore's scratch, and
/// whether a boot writes the ownership file there (`owners`; `false`: the journal alone, path e).
struct Dirs {
    journal: Scratch,
    state: Scratch,
    tmp: Scratch,
    owners: bool,
}

fn dirs(tag: &str) -> Dirs {
    Dirs {
        journal: Scratch::reserved(&format!("vco-crash-tail-{tag}")),
        state: Scratch::created(&format!("vco-crash-tail-{tag}-state")),
        tmp: Scratch::created(&format!("vco-crash-tail-{tag}-tmp")),
        owners: true,
    }
}

fn journal(dir: &std::path::Path) -> JournalConfig {
    JournalConfig {
        dir: dir.to_path_buf(),
        file: vike_journal::JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 },
        snapshot_every: u64::MAX,
    }
}

/// The orders one mount's strategy sends at its next bar (the parent's `Ledgered::orders`).
type Orders = Arc<TestMutex<Vec<(i32, f64)>>>;

/// A mount of the parent's strategy on the rig's symbol, coded `code` (so a v2 session mints for it) and named `name`.
fn ledger_mount(code: &str, name: &str, strategy: Ledgered) -> Mount {
    Mount {
        order_client_id_code: vike_model::orders::client_id::OrderClientIdStrategyCode::parse(code),
        account: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1h".into(),
        strategy: Box::new(strategy).into(),
        symbols: Vec::new(),
        underlying_symbol: None,
        controller_id: Some(name.to_string()),
    }
}

/// One boot of the parent's mount over `dirs` on `clock`, and after it one more mount per queue of `others` (each
/// sends what its queue holds), all on one engine: a USD account whose mounted symbol is quoted in yen, as the node
/// assembles one, told its currency and its mount's before the core is assembled, with no rate yet. `restore` is what
/// the boot restore hands it (none: the first boot).
fn boot(
    dirs: &Dirs,
    clock: &Arc<std::sync::atomic::AtomicI64>,
    restore: Option<RestoreReport>,
    others: &[Orders],
) -> Rig {
    let (reads, orders) = (Arc::default(), Arc::default());
    let strategy = Ledgered { reads: Arc::clone(&reads), orders: Arc::clone(&orders) };
    let other = |(n, orders): (usize, &Orders)| {
        let strategy = Ledgered { reads: Arc::default(), orders: Arc::clone(orders) };
        ledger_mount(&format!("000{}", n + 2), &format!("ledger-{}", n + 2), strategy)
    };
    let read = Arc::clone(clock);
    let mut config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(ledger_mount("0001", "ledger", strategy)),
        extra_mounts: others.iter().enumerate().map(other).collect(),
        clock: Box::new(move || read.load(std::sync::atomic::Ordering::SeqCst)),
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        journal: Some(journal(&dirs.journal)),
        journal_fence_waits_out_stalls: true,
        ..CoreConfig::default()
    };
    if dirs.owners {
        config.order_owners = Some(Box::new(
            vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(&dirs.state),
        ));
    }
    if let Some(restore) = restore {
        restore.apply_to(&mut config);
    }
    let mut engine = sim_engine_with(RecordingClient::<OrderSessions>::default());
    engine.set_account_currency("USD").expect("a currency code");
    engine.declare_mount_quote_currency("JPY").expect("a quote currency");
    let mut core = core_of(engine, Vec::new(), config);
    // What `spawn_core` arms for a core with a mount, so a fill reaches its strategy.
    core.hot.engine.collect_applied_fills = true;
    Rig { core, reads, orders }
}

/// The node's admission of the mounted symbol's yen rate, observed at `at`, the core's clock from then on: a
/// JOURNALED command, so a replay prices every later event with it.
fn admit_rate(rig: &mut Rig, clock: &std::sync::atomic::AtomicI64, at: i64, rate: f64) {
    clock.store(at, std::sync::atomic::Ordering::SeqCst);
    let admission = vike_execution::SymbolAdmission {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Sim,
        ),
        symbol: "BTCUSDT".into(),
        grid: vike_model::SymbolGrid::default(),
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: vike_model::Asset::from_word("JPY"),
        quote_rate: Some(rate),
        rate_as_of_ms: Some(at),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    };
    rig.core.dispatch(Ingest::Command(Command::AdmitSymbol(Box::new(admission))));
}

/// The venue fills the `n`th order sent, whole, at `px` at `ts`, charging [`YEN_COMMISSION`] yen.
fn yen_fill(rig: &mut Rig, n: usize, px: f64, ts: i64) {
    yen_fill_charged(rig, n, px, ts, YEN_COMMISSION);
}

/// [`yen_fill`], charged `yen`: a JOURNALED venue event (the parent's `fill` publishes past the journal).
fn yen_fill_charged(rig: &mut Rig, n: usize, px: f64, ts: i64, yen: f64) {
    let sent = &rig.core.hot.engine.client.submissions[n];
    let order_client_id = sent.order_client_id;
    let event = FillEvent {
        trade_id: TradeId::prefixed(
            "t-",
            format_args!("{}-{ts}", vike_order_sessions::test_support::name(order_client_id)),
        ),
        order_client_id,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: sent.side,
        last_qty: sent.qty,
        last_price: px,
        commission: yen,
        commission_asset: vike_model::Asset::from_word("JPY"),
        liquidity_side: "taker".to_string().into(),
        timestamp: ts,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    rig.core.dispatch(Ingest::Event(Event::Fill(event)));
    rig.core.dispatch_applied_fills();
}

/// The first boot up to its newest `Snapshot`: the rate [`R1`] at the first bar's close, long 2 from 100 there (its
/// commission [`COMMISSION`] dollars), and the `Snapshot`, which holds the one lot and no closed row. The rate is
/// then observed again at the next bar's close, still [`R1`]: whatever follows is the journal's TAIL.
fn long_2_below_the_snapshot(dirs: &Dirs, clock: &Arc<std::sync::atomic::AtomicI64>) -> Rig {
    let mut rig = boot(dirs, clock, None, &[]);
    admit_rate(&mut rig, clock, H, R1);
    decide(&mut rig, 0, 100.0, Some((1, 2.0)));
    let sent = rig.core.hot.engine.client.submissions.len();
    assert_eq!(sent, 1, "the entry reached the venue: {:?}", rig.core.hot.recent);
    yen_fill(&mut rig, 0, 100.0, H);
    assert_eq!(lots_of(&rig), vec![(1, 2.0, 100.0)], "premise: one lot");
    assert!(rows_of(&rig).is_empty(), "premise: no closed row below the `Snapshot`");
    rig.core.write_snap(H);
    admit_rate(&mut rig, clock, 2 * H, R1);
    rig
}

/// The venue's own liquidation of the rig's long at 90, of the `qty` its frame states (`0.0`: the whole position), its
/// fee 1,536 yen, 12 dollars at [`R1`]: a JOURNALED venue event of the second bar's close.
fn yen_liquidated(live: &mut Rig, qty: f64) {
    let event = vike_model::events::PositionLiquidated {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty,
        liquidation_price: 90.0,
        fee: 1_536.0,
        timestamp: 2 * H,
        trade_id: Some("liq-1".into()),
        route_key: None,
        fee_currency: vike_model::Asset::from_word("JPY"),
    };
    live.core.dispatch(Ingest::Event(Event::PositionLiquidated(event)));
}

/// The rate moves to [`R2`] a minute later, the node crashes (no exit `Snapshot`), and the production restart
/// brings the next core up over the same journal and ownership file, with the same mounts ([`boot`]'s `others`).
fn rate_moves_then_crash_and_restart(
    live: Rig,
    dirs: &Dirs,
    clock: &Arc<std::sync::atomic::AtomicI64>,
    others: &[Orders],
) -> Rig {
    let restore = rate_moves_then_crash(live, dirs, clock);
    boot(dirs, clock, Some(restore), others)
}

/// [`rate_moves_then_crash_and_restart`] up to the boot restore's report, the next core not built yet.
fn rate_moves_then_crash(
    mut live: Rig,
    dirs: &Dirs,
    clock: &Arc<std::sync::atomic::AtomicI64>,
) -> RestoreReport {
    let now = 2 * H + 60_000;
    admit_rate(&mut live, clock, now, R2);
    crate::testkit::waiting_out_stalls(|| {
        live.core.cold.journal.get_mut().expect("journal").flush()
    })
    .expect("flush");
    drop(live);
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal(&dirs.journal)), &dirs.tmp, now, &[])
            .expect("the journal reads");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    restore
}

/// The restarted mount's one closed row carries the realized P&L the ACCOUNT booked, to the bit.
fn assert_row_took_the_accounts_pnl(rig: &Rig) {
    let account = rig.core.hot.engine.account.realized_pnl;
    let rows = rows_of(rig);
    assert_eq!(
        rows[0].pnl.to_bits(),
        account.to_bits(),
        "the closed row booked {}, the account {account}",
        rows[0].pnl
    );
}

/// **A tail FILL is booked with what the account folded it with.** The close of the long (sell 2 at 104, 64 yen of
/// commission) is journaled after the `Snapshot`, at [`R1`]: the account booked half a dollar of commission and
/// 8 yen of profit at 1/128. After the restart the row holds exactly that, not 64 as if yen were dollars, nor the
/// profit in yen.
#[test]
fn a_crash_tail_fill_books_the_commission_and_value_the_account_booked() {
    let dirs = dirs("fill");
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    decide(&mut live, H, 104.0, Some((-1, 2.0)));
    let sent = live.core.hot.engine.client.submissions.len();
    assert_eq!(sent, 2, "the close reached the venue: {:?}", live.core.hot.recent);
    yen_fill(&mut live, 1, 104.0, 2 * H);
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &[]);
    assert_share_took_the_accounts_commission(&rig, YEN_COMMISSION * R1);
    assert_row_took_the_accounts_pnl(&rig);
}

/// **A tail LIQUIDATION is booked with what the account folded it with.** The venue's own liquidation of the long
/// at 90, its fee 1,536 yen, is journaled after the `Snapshot`, at [`R1`]: the account booked 12 dollars of commission
/// and 20 yen of loss at 1/128. After the restart the row holds exactly that, not the fee and the loss at the
/// [`R2`] the book holds by then.
#[test]
fn a_crash_tail_liquidation_books_the_commission_and_value_the_account_booked() {
    let dirs = dirs("liquidation");
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    yen_liquidated(&mut live, 0.0);
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &[]);
    assert_share_took_the_accounts_commission(&rig, 1_536.0 * R1);
    assert_row_took_the_accounts_pnl(&rig);
}

/// **A tail liquidation closes what the ACCOUNT closed, at the whole commission it booked.** The venue's frame states
/// 5 where the account holds 2: the account clamps it to its 2 and books the whole fee, 12 dollars
/// (`vike_execution::Account::apply_liquidation`). After the restart the row closes those 2 at that commission, never
/// the 2/5 of it the frame's own quantity leaves.
#[test]
fn a_crash_tail_over_reported_liquidation_books_what_the_account_closed_and_charged() {
    let dirs = dirs("over-reported");
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    yen_liquidated(&mut live, 5.0);
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &[]);
    assert_share_took_the_accounts_commission(&rig, 1_536.0 * R1);
    assert_eq!(rows_of(&rig)[0].qty, 2.0, "the row closes what the account closed");
}

/// **A tail liquidation the account booked nothing for books nothing.** After the `Snapshot` an operator's ticket
/// sells the account's long (the mount's lot stays: the ticket is not its trade, decision 0116), then the venue's
/// liquidation frame arrives for a position the account no longer holds, and the account books nothing for it, not
/// even its fee. After the restart the mount's ledger holds its lot and no closed row, as it did live.
#[test]
fn a_crash_tail_liquidation_the_account_booked_nothing_for_books_nothing() {
    let dirs = dirs("nothing-booked");
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    operator_sells(&mut live, 2.0);
    let sent = live.core.hot.engine.client.submissions.len();
    assert_eq!(sent, 2, "the ticket reached the venue: {:?}", live.core.hot.recent);
    yen_fill(&mut live, 1, 95.0, 2 * H);
    assert_eq!(
        lots_of(&live),
        vec![(1, 2.0, 100.0)],
        "premise: the ticket is not the mount's trade"
    );
    let paid = live.core.hot.engine.account.commissions_paid;
    yen_liquidated(&mut live, 0.0);
    let account = live.core.hot.engine.account.commissions_paid;
    assert_eq!(
        account.to_bits(),
        paid.to_bits(),
        "premise: the account booked nothing for the frame"
    );
    assert!(rows_of(&live).is_empty(), "premise: nor did the live ledger: {:?}", rows_of(&live));
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &[]);
    assert_eq!(lots_of(&rig), vec![(1, 2.0, 100.0)], "its lot stays");
    assert!(rows_of(&rig).is_empty(), "no closed row: {:?}", rows_of(&rig));
}

/// **The holders of a tail liquidation together pay the commission the account booked, split as live.** Three mounts
/// hold 4, 2 and 1 of one position (their fills charge nothing, so a row's commission is its part of the fee alone),
/// and the venue liquidates it whole after the `Snapshot` for 1,536 yen, 12 dollars. Every holder but the last takes
/// `commission * quantity / whole`; the last takes what is left, so nothing is lost to the three divisions (taken each
/// on its own they add to 11.999999999999998). Every quantity is a power of two, so a row carries its part to the bit.
#[test]
fn a_crash_tail_liquidations_holders_together_pay_the_commission_the_account_booked() {
    const HELD: [f64; 3] = [4.0, 2.0, 1.0];
    let dirs = dirs("holders");
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let others: [Orders; 2] = Default::default();
    let mut live = boot(&dirs, &clock, None, &others);
    admit_rate(&mut live, &clock, H, R1);
    others[0].lock().unwrap().push((1, HELD[1]));
    others[1].lock().unwrap().push((1, HELD[2]));
    decide(&mut live, 0, 100.0, Some((1, HELD[0])));
    let sent: Vec<f64> = live.core.hot.engine.client.submissions.iter().map(|s| s.qty).collect();
    assert_eq!(sent, HELD, "each mount's entry reached the venue: {:?}", live.core.hot.recent);
    for n in 0..HELD.len() {
        yen_fill_charged(&mut live, n, 100.0, H, 0.0);
    }
    live.core.write_snap(H);
    admit_rate(&mut live, &clock, 2 * H, R1);
    yen_liquidated(&mut live, 0.0);
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &others);
    let account = rig.core.hot.engine.account.commissions_paid;
    assert_eq!(account.to_bits(), (1_536.0 * R1).to_bits(), "the account booked {account}");
    let paid: Vec<f64> = (0..HELD.len())
        .map(|i| {
            let ledger = rig.core.hot.mount_closed[i].as_deref().expect("a ledger");
            assert_eq!(ledger.rows().len(), 1, "mount {i}: {:?}", ledger.rows());
            ledger.rows()[0].commission
        })
        .collect();
    for (part, held) in paid.iter().zip(HELD).take(2) {
        assert_eq!(
            part.to_bits(),
            (account * held / 7.0).to_bits(),
            "a holder before the last takes commission * quantity / whole: {paid:?}"
        );
    }
    let together = (paid[0] + paid[1]) + paid[2];
    assert_eq!(
        together.to_bits(),
        account.to_bits(),
        "the rows booked {paid:?}, {together} together, the account {account}"
    );
}

/// **An operator's Flatten closed in a crash tail is booked on the closed trades** (decision 0271 item 8; the row «Два
/// остатка после PR-share-1», item 1): below the `Snapshot` the mount holds the account's long 2; after it the operator's
/// Flatten sends its one leg, whose fill closes the account's 2 and, live, the mount's lot (a forced close books into
/// what the mounts hold). The node crashes before another `Snapshot`; after the restart the closed trades hold that
/// close, not the lot.
#[test]
fn a_flatten_close_in_a_crash_tail_is_booked_into_the_closed_trades() {
    let dirs = dirs("flatten");
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    let flatten = OrderIntent::Flatten {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    };
    let _ = live.core.handle(Ingest::Command(Command::Order(flatten)));
    let sent: Vec<_> =
        live.core.hot.engine.client.submissions.iter().map(|s| (s.side, s.qty)).collect();
    assert_eq!(sent, vec![(1, 2.0), (-1, 2.0)], "PREMISE: one leg, of the account's 2");
    yen_fill(&mut live, 1, 104.0, 2 * H);
    assert!(lots_of(&live).is_empty(), "PREMISE: live, the leg closed the mount's lot");
    assert_eq!(rows_of(&live).len(), 1, "PREMISE: one closed row live");
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &[]);
    assert!(lots_of(&rig).is_empty(), "the tail's leg closed the lot: {:?}", lots_of(&rig));
    assert_eq!(rows_of(&rig).len(), 1, "one closed row: {:?}", rows_of(&rig));
}

/// The rig's mount's share, its own row's `(size, average, realized, commissions)` as bits.
fn share_of(rig: &Rig) -> (u64, u64, u64, u64) {
    let a = &rig.core.hot.mount_attribution[0];
    let bits = |x: f64| x.to_bits();
    (bits(a.size), bits(a.average_price), bits(a.realized_pnl), bits(a.commissions_paid))
}

/// **A crash without the ownership file folds the tail into the share** (the row «CRASH TAIL leftovers», item b): the
/// journal alone (no ownership file), so the restart's share comes from the `Snapshot`. Below it the mount holds 2;
/// after it the mount buys 1 more. After the restart the share is the one the live core held, to the bit, never the 2
/// the `Snapshot` held.
#[test]
fn a_crash_without_the_ownership_file_folds_the_tail_into_the_share() {
    let dirs = Dirs { owners: false, ..dirs("no-file") };
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    decide(&mut live, H, 104.0, Some((1, 1.0)));
    let sent = live.core.hot.engine.client.submissions.len();
    assert_eq!(sent, 2, "PREMISE: the add reached the venue: {:?}", live.core.hot.recent);
    yen_fill(&mut live, 1, 104.0, 2 * H);
    let held = share_of(&live);
    assert_eq!(f64::from_bits(held.0), 3.0, "PREMISE: live, the share holds 3");
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &[]);
    assert_eq!(lots_of(&rig).len(), 2, "PREMISE: the closed trades took the tail");
    assert_eq!(share_of(&rig), held, "the share the live core held, the tail folded in");
}

/// **A crash without the ownership file folds a tail liquidation into the share** (the same row, item b; PR-share-2b's
/// side gap): the venue liquidates the mount's long 2 after the `Snapshot`; the restart's share is the flat one the live
/// core held, the fee the account booked in it, never the `Snapshot`'s long.
#[test]
fn a_crash_without_the_ownership_file_folds_a_tail_liquidation_into_the_share() {
    let dirs = Dirs { owners: false, ..dirs("no-file-liquidation") };
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    yen_liquidated(&mut live, 0.0);
    let held = share_of(&live);
    assert_eq!(f64::from_bits(held.0), 0.0, "PREMISE: live, the share is flat");
    let rig = rate_moves_then_crash_and_restart(live, &dirs, &clock, &[]);
    assert!(lots_of(&rig).is_empty(), "PREMISE: the closed trades took the tail");
    assert_eq!(share_of(&rig), held, "the share the live core held, the liquidation folded in");
}

/// The check that `n` lines carry [`LOTS_LEFT_SAID`], for a traced test's `logs_assert`.
fn lots_left_said(n: usize) -> impl Fn(&[&str]) -> Result<(), String> {
    move |lines: &[&str]| {
        let said = lines.iter().filter(|l| l.contains(LOTS_LEFT_SAID)).count();
        if said == n { Ok(()) } else { Err(format!("said {said} times, not {n}: {lines:?}")) }
    }
}

/// **A crash tail's liquidation that leaves the account flat says the lots a mount still holds** (the row «CRASH TAIL
/// leftovers», item d): after the `Snapshot` the operator's ticket sells 1 of the account's 2 (the mount keeps both
/// lots), then the venue liquidates the 1 the account holds. Live it is said once; the restart books the tail on the
/// `Snapshot`'s ledgers and says it once more, where it books it, and the boot restore's refold says nothing.
#[test]
#[tracing_test::traced_test]
fn a_crash_tail_liquidation_that_leaves_the_account_flat_says_lots_left() {
    let dirs = dirs("lots-left");
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let mut live = long_2_below_the_snapshot(&dirs, &clock);
    operator_sells(&mut live, 1.0);
    yen_fill(&mut live, 1, 95.0, 2 * H);
    yen_liquidated(&mut live, 0.0);
    let kept = vec![(1, 1.0, 100.0)];
    assert_eq!(lots_of(&live), kept, "PREMISE: the mount keeps the lot the account does not hold");
    logs_assert(lots_left_said(1));
    let restore = rate_moves_then_crash(live, &dirs, &clock);
    logs_assert(lots_left_said(1));
    let rig = boot(&dirs, &clock, Some(restore), &[]);
    assert_eq!(lots_of(&rig), kept, "PREMISE: the restart booked the tail as live did");
    logs_assert(lots_left_said(2));
}
