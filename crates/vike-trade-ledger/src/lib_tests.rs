use super::*;

const PLAIN: TradeClosedLedgerOptions = TradeClosedLedgerOptions { whole_entry_commission: false };

fn fill(side: i32, size: f64, price: f64, commission: f64, ts: i64) -> Fill {
    Fill {
        side,
        size,
        price,
        commission,
        timestamp: ts,
        is_maker: false,
        symbol: "ETHUSDT".into(),
        mode: vike_model::FillMode::NextOpen,
        order_strategy_id: None,
        rebalance_strategy_id: None,
    }
}

/// One fill at par: a linear unit worth its price, the commission in the account's money.
fn book(ledger: &mut TradeClosedLedger, f: &Fill, tag: &str, bar: usize) -> Vec<TradeClosedRow> {
    ledger.apply(f, tag, bar, ContractValue::linear(1.0), 1.0).to_vec()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn pyramided_entries_close_oldest_first_one_row_per_lot() {
    let mut l = TradeClosedLedger::new(PLAIN);
    book(&mut l, &fill(1, 1.0, 10.0, 0.0, 1), "A", 1);
    book(&mut l, &fill(1, 1.0, 11.0, 0.0, 2), "B", 2);
    book(&mut l, &fill(1, 1.0, 12.0, 0.0, 3), "C", 3);
    let rows = book(&mut l, &fill(-1, 2.0, 13.0, 0.0, 4), "", 5);
    let got: Vec<(&str, f64, f64)> =
        rows.iter().map(|r| (r.tag.as_str(), r.entry_price, r.net)).collect();
    assert_eq!(got, [("A", 10.0, 3.0), ("B", 11.0, 2.0)], "first in, first out, a row per lot");
    assert_eq!(l.lots().len(), 1);
    assert_eq!((l.lots()[0].tag.as_str(), l.lots()[0].qty), ("C", 1.0), "the youngest stays open");
    assert_eq!(rows[0].bars(), 4, "bars from the entry's to the exit's");
}

#[test]
fn a_partial_exit_splits_a_lot_and_both_commissions_by_quantity() {
    let mut l = TradeClosedLedger::new(PLAIN);
    // 0.4 entry commission on 4 units (0.1 a unit), 0.2 exit commission on 1 unit, then 0.6 on the last 3.
    book(&mut l, &fill(1, 4.0, 100.0, 0.4, 1), "A", 0);
    let first = book(&mut l, &fill(-1, 1.0, 110.0, 0.2, 2), "", 1);
    assert_eq!(first.len(), 1);
    assert!(close(first[0].pnl, 10.0));
    assert!(close(first[0].commission, 0.1 + 0.2), "{}", first[0].commission);
    assert!(close(first[0].net, 10.0 - 0.1 - 0.2), "{}", first[0].net);
    assert!(close(l.lots()[0].entry_commission_left(), 0.3), "three units' share stays on the lot");
    let rest = book(&mut l, &fill(-1, 3.0, 90.0, 0.6, 3), "", 2);
    assert!(close(rest[0].net, -30.0 - 0.3 - 0.6), "{}", rest[0].net);
    assert!(l.lots().is_empty());
}

#[test]
fn the_whole_entry_commission_goes_to_the_first_row_that_closes_a_lot() {
    let mut l = TradeClosedLedger::new(TradeClosedLedgerOptions { whole_entry_commission: true });
    book(&mut l, &fill(1, 4.0, 100.0, 0.4, 1), "A", 0);
    let first = book(&mut l, &fill(-1, 1.0, 110.0, 0.2, 2), "", 1);
    assert!(close(first[0].net, 10.0 - 0.4 - 0.2), "{}", first[0].net);
    assert_eq!(l.lots()[0].entry_commission_left(), 0.0, "nothing left to charge");
    let rest = book(&mut l, &fill(-1, 3.0, 90.0, 0.6, 3), "", 2);
    assert!(close(rest[0].net, -30.0 - 0.6), "{}", rest[0].net);
    // Once the lot is closed both readings sum to the same net.
    let mut shared = TradeClosedLedger::new(PLAIN);
    for (f, tag) in [(fill(1, 4.0, 100.0, 0.4, 1), "A"), (fill(-1, 1.0, 110.0, 0.2, 2), "")] {
        book(&mut shared, &f, tag, 0);
    }
    book(&mut shared, &fill(-1, 3.0, 90.0, 0.6, 3), "", 0);
    let sum = |l: &TradeClosedLedger| compensated_sum(l.rows().iter().map(|r| r.net));
    assert!(close(sum(&l), sum(&shared)));
}

#[test]
fn a_flip_closes_then_opens_with_the_rest_of_the_fill_and_its_commission_share() {
    let mut l = TradeClosedLedger::new(PLAIN);
    book(&mut l, &fill(1, 1.0, 10.0, 0.1, 1), "A", 0);
    book(&mut l, &fill(1, 1.0, 11.0, 0.1, 2), "B", 1);
    // 3 units sold at 12, 0.3 commission: closes A and B, opens 1 short with 0.1 of the commission.
    let rows = book(&mut l, &fill(-1, 3.0, 12.0, 0.3, 3), "S", 2);
    let nets: Vec<f64> = rows.iter().map(|r| r.net).collect();
    assert_eq!(nets.len(), 2);
    assert!(close(nets[0], 2.0 - 0.1 - 0.1) && close(nets[1], 1.0 - 0.1 - 0.1), "{nets:?}");
    let lot = &l.lots()[0];
    assert_eq!((lot.side, lot.qty, lot.tag.as_str()), (-1, 1.0, "S"), "a reversal opens a lot");
    assert!(close(lot.entry_commission_left(), 0.1));
    let short = book(&mut l, &fill(1, 1.0, 11.5, 0.05, 4), "", 3);
    assert_eq!(short[0].side, -1);
    assert!(close(short[0].net, 0.5 - 0.1 - 0.05), "{}", short[0].net);
}

#[test]
fn lots_of_another_symbol_are_not_closed() {
    let mut l = TradeClosedLedger::new(PLAIN);
    book(&mut l, &fill(1, 1.0, 10.0, 0.0, 1), "", 0);
    let btc = Fill { symbol: "BTCUSDT".into(), ..fill(-1, 1.0, 50.0, 0.0, 2) };
    assert!(book(&mut l, &btc, "", 1).is_empty(), "a short of another symbol opens");
    assert_eq!(l.lots().len(), 2);
}

#[test]
fn a_fill_of_no_quantity_books_nothing() {
    let mut l = TradeClosedLedger::new(PLAIN);
    book(&mut l, &fill(1, 1.0, 10.0, 0.0, 1), "", 0);
    assert!(book(&mut l, &fill(-1, 0.0, 11.0, 0.0, 2), "", 1).is_empty());
    assert!(book(&mut l, &fill(-1, f64::NAN, 11.0, 0.0, 2), "", 1).is_empty());
    assert_eq!(l.lots().len(), 1);
}

/// The most held keeps, after every fill, the bits the two filtered compensated sums gave when every fill took them:
/// `note_held`'s one walk, its one-lot form and the pure close it skips in a book of at most two lots.
#[test]
fn the_most_held_keeps_the_bits_of_two_sums_taken_after_every_fill() {
    let two_sums = |lots: &[OpenLot]| {
        let held =
            |side: i32| compensated_sum(lots.iter().filter(|l| l.side == side).map(|l| l.qty));
        let (long, short) = (held(1), held(-1));
        [long + short, long, short]
    };
    let btc = |f: Fill| Fill { symbol: "BTCUSDT".into(), ..f };
    // each fill, and the lots open after it
    let fills = [
        (fill(1, 0.1, 10.0, 0.0, 1), 1),
        (fill(1, 0.2, 11.0, 0.0, 2), 2),
        (btc(fill(-1, 0.3, 50.0, 0.0, 3)), 3),
        (fill(1, 0.7, 12.0, 0.0, 4), 4),
        // pure closes of a book of three or more: summed
        (fill(-1, 0.05, 13.0, 0.0, 5), 4),
        (fill(-1, 0.12, 13.0, 0.0, 6), 3),
        (btc(fill(1, 0.3, 49.0, 0.0, 7)), 2),
        // a pure close of a two-lot book: skipped
        (fill(-1, 0.1, 14.0, 0.0, 8), 2),
        // flips: one lot, short then long
        (fill(-1, 1.0, 14.0, 0.0, 9), 1),
        (fill(1, 0.1 + 0.2, 15.0, 0.0, 10), 1),
    ];
    let mut l = TradeClosedLedger::new(PLAIN);
    let mut want = [0.0_f64; 3];
    let mut check = |l: &mut TradeClosedLedger, f: &Fill, lots: usize, i: usize| {
        book(l, f, "", i);
        assert_eq!(l.lots().len(), lots, "lots after fill {i}");
        for (w, now) in want.iter_mut().zip(two_sums(l.lots())) {
            *w = w.max(now);
        }
        assert_eq!(l.max_held.map(f64::to_bits), want.map(f64::to_bits), "after fill {i}");
    };
    for (i, (f, lots)) in fills.iter().enumerate() {
        check(&mut l, f, *lots, i);
    }
    // the last lot closed whole: a pure close of a one-lot book
    let last = l.lots()[0].qty;
    check(&mut l, &fill(-1, last, 16.0, 0.0, 11), 0, 10);
}

#[test]
fn the_account_rate_converts_the_price_pnl_and_the_commission_rate_the_commission() {
    let mut l = TradeClosedLedger::new(PLAIN);
    let half = ContractValue::linear(1.0).in_account(0.5).expect("a rate");
    l.apply(&fill(1, 1.0, 10.0, 0.2, 1), "", 0, half, 0.5);
    let rows = l.apply(&fill(-1, 1.0, 12.0, 0.2, 2), "", 1, half, 1.0).to_vec();
    // (12 - 10) at 0.5, less the entry commission at its own 0.5 and the exit commission at 1.0.
    assert!(close(rows[0].net, 1.0 - 0.1 - 0.2), "{}", rows[0].net);
}

#[test]
fn the_statistics_count_rows_net_split_long_and_short_and_keep_open_lots_apart() {
    let mut l = TradeClosedLedger::new(PLAIN);
    // Long 2 at 100 in two lots, closed at 110 (bar 4): two winners of 10 less 1 commission each.
    book(&mut l, &fill(1, 1.0, 100.0, 0.5, 1), "", 0);
    book(&mut l, &fill(1, 1.0, 100.0, 0.5, 2), "", 2);
    book(&mut l, &fill(-1, 2.0, 110.0, 1.0, 3), "", 4);
    // A short of 1 at 100 closed at 105 (bar 6): a loser of 5 and 0.5 + 0.5.
    book(&mut l, &fill(-1, 1.0, 100.0, 0.5, 4), "", 5);
    book(&mut l, &fill(1, 1.0, 105.0, 0.5, 5), "", 6);
    // A free round trip at one price: even.
    book(&mut l, &fill(1, 1.0, 100.0, 0.0, 6), "", 7);
    book(&mut l, &fill(-1, 1.0, 100.0, 0.0, 7), "", 8);
    // Still open: long 3 at 100, marked at 104.
    book(&mut l, &fill(1, 3.0, 100.0, 0.3, 8), "", 9);
    let m = l.metrics(|_| Some((104.0, ContractValue::linear(1.0))));
    let all = &m.all;
    assert_eq!((all.trades, all.winners, all.losers, all.even), (4, 2, 1, 1));
    assert!(close(all.percent_profitable, 0.5), "even rows stay in the denominator");
    assert!(close(all.gross_profit, 18.0) && close(all.gross_loss, 6.0));
    assert!(close(all.net_profit, 12.0) && close(all.expected_payoff, 3.0));
    assert!(close(all.profit_factor, 3.0));
    assert!(
        close(all.average_win, 9.0)
            && close(all.average_loss, -6.0)
            && close(all.win_loss_ratio, 1.5)
    );
    assert!(close(all.largest_win, 9.0) && close(all.largest_loss, -6.0));
    assert!(close(all.largest_win_percent, 0.5) && close(all.largest_loss_percent, 1.0));
    // Bars: 4 and 2 (the longs), 1 (the short), 1 (the even one).
    assert!(
        close(all.average_bars, 2.0)
            && close(all.average_bars_win, 3.0)
            && close(all.average_bars_loss, 1.0)
    );
    assert!(close(all.commission, 3.0), "{}", all.commission);
    assert_eq!(all.open_trades, 1);
    assert!(close(all.open_pnl, 12.0), "the open lot's price P&L at the mark");
    assert!(
        close(all.max_held, 3.0) && close(m.long.max_held, 3.0) && close(m.short.max_held, 1.0)
    );
    assert_eq!((m.long.trades, m.long.winners, m.long.even, m.long.open_trades), (3, 2, 1, 1));
    assert_eq!((m.short.trades, m.short.losers, m.short.open_trades), (1, 1, 0));
    assert!(close(m.short.net_profit, -6.0) && m.short.profit_factor == 0.0);
    assert_eq!(m.long.profit_factor, f64::INFINITY, "nothing lost, something won");
    // ...and the open lot is LISTED, with every fact a reader needs to book it its own way.
    assert_eq!(m.trades.len(), 4, "the open lot is no closed row");
    assert_eq!(
        m.open_trades,
        vec![LotOpenEntry {
            symbol: "ETHUSDT".into(),
            tag: String::new(),
            side: 1,
            entry_timestamp: 8,
            entry_bar: 9,
            entry_price: 100.0,
            qty: 3.0,
            entry_commission: 0.3,
            price: Some(104.0),
            pnl: all.open_pnl,
        }]
    );
}

/// The trades still open at the end are listed oldest entry first, each with what is left of it and
/// the entry commission it still carries (none once `whole_entry_commission` booked it), and they survive
/// the wire. A lot the mark cannot price is listed with no price and no P&L.
#[test]
fn the_trades_still_open_are_listed_with_what_is_left_of_them() {
    for (options, entry_commission) in
        [(PLAIN, 1.0), (TradeClosedLedgerOptions { whole_entry_commission: true }, 0.0)]
    {
        let mut l = TradeClosedLedger::new(options);
        // Long 4 at 100 (commission 2.0), half of it closed at 110; then a short lot of 1 at 120.
        book(&mut l, &fill(1, 4.0, 100.0, 2.0, 1), "Long", 0);
        book(&mut l, &fill(-1, 2.0, 110.0, 0.0, 2), "", 3);
        let mut btc_short = fill(-1, 1.0, 120.0, 0.5, 3);
        btc_short.symbol = "BTCUSDT".into();
        book(&mut l, &btc_short, "Short", 4);
        let m = l.metrics(|s| (s == "ETHUSDT").then_some((105.0, ContractValue::linear(1.0))));
        let open: Vec<(&str, f64, f64, Option<f64>)> = m
            .open_trades
            .iter()
            .map(|o| (o.tag.as_str(), o.qty, o.entry_commission, o.price))
            .collect();
        assert_eq!(
            open,
            vec![("Long", 2.0, entry_commission, Some(105.0)), ("Short", 1.0, 0.5, None)],
            "{options:?}"
        );
        assert!(close(m.open_trades[0].pnl, 10.0) && m.open_trades[1].pnl == 0.0);
        assert_eq!(m.all.open_trades, m.open_trades.len());
        let back: TradeClosedMetrics =
            serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back.open_trades, m.open_trades);
    }
}

#[test]
fn a_walk_range_runs_from_the_first_reach_of_one_price_to_the_next_reach_of_the_other() {
    let walk = [103.0, 100.0, 109.0, 106.0];
    assert_eq!(walk_range(&walk, None, None), (100.0, 109.0));
    assert_eq!(walk_range(&walk, None, Some(101.5)), (101.5, 103.0), "out on the way down");
    assert_eq!(walk_range(&walk, None, Some(103.0)), (103.0, 103.0), "out at the open");
    assert_eq!(walk_range(&walk, Some(104.0), None), (104.0, 109.0), "in on the way up");
    assert_eq!(
        walk_range(&walk, Some(101.0), Some(108.0)),
        (100.0, 108.0),
        "in and out in one bar"
    );
    assert_eq!(walk_range(&walk, None, Some(120.0)), (100.0, 109.0), "a price the walk never met");
}

/// `walk_range` as it was before it cut the walk in place: the walk collected, cut and folded.
fn walk_range_collected(walk: &[f64], from: Option<f64>, to: Option<f64>) -> (f64, f64) {
    let first_reach = |walk: &[f64], price: f64| {
        if walk.len() == 1 {
            return (walk[0] == price).then_some(0);
        }
        walk.windows(2).position(|s| s[0].min(s[1]) <= price && price <= s[0].max(s[1]))
    };
    let mut points: Vec<f64> = walk.to_vec();
    if let Some(x) = from
        && let Some(i) = first_reach(&points, x)
    {
        points = std::iter::once(x).chain(points[i + 1..].iter().copied()).collect();
    }
    if let Some(y) = to
        && let Some(i) = first_reach(&points, y)
    {
        points.truncate(i + 1);
        points.push(y);
    }
    let lo = points.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    (lo, hi)
}

/// Cutting the walk in place changes no bit: every walk of up to five points over four prices (a NaN
/// among them, so ties, repeats and unreachable stretches all occur), empty and one-point walks
/// included, against every entry and exit among nine prices or none, gives the collected form's range.
#[test]
fn a_walk_range_cut_in_place_is_the_collected_walks_to_the_bit() {
    let alphabet = [100.0, 101.0, 102.5, f64::NAN];
    let ends: Vec<Option<f64>> = [99.0, 100.0, 100.5, 101.0, 102.0, 102.5, 103.0, f64::NAN]
        .into_iter()
        .map(Some)
        .chain([None])
        .collect();
    let mut cases = 0;
    for len in 0..=5_u32 {
        for code in 0..4_usize.pow(len) {
            let walk: Vec<f64> = (0..len).map(|k| alphabet[code / 4_usize.pow(k) % 4]).collect();
            for &from in &ends {
                for &to in &ends {
                    let (lo, hi) = walk_range(&walk, from, to);
                    let (want_lo, want_hi) = walk_range_collected(&walk, from, to);
                    assert_eq!(
                        (lo.to_bits(), hi.to_bits()),
                        (want_lo.to_bits(), want_hi.to_bits()),
                        "{walk:?} from {from:?} to {to:?}"
                    );
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 1365 * 81);
}

/// **A lot opened and closed inside one bar meets that bar from its entry to its exit**: bought at 101
/// on the way down of 103, 100, 109, 106 and sold at 108 on the way up, it met 100 .. 108 (not the
/// open's 103 before it, nor the 109 after), and the bar's mark leaves nothing pending.
#[test]
fn a_lot_opened_and_closed_inside_one_bar_meets_it_from_entry_to_exit() {
    let mut l = TradeClosedLedger::new(PLAIN).with_account(TradeClosedAccountTerms::new(1000.0));
    let walk = [103.0, 100.0, 109.0, 106.0];
    book(&mut l, &fill(1, 2.0, 101.0, 0.2, DAY), "", 1);
    book(&mut l, &fill(-1, 2.0, 108.0, 0.2, DAY + 1), "", 1);
    assert_eq!(l.pending, vec![0], "the row waits for its exit bar's mark");
    l.mark_bar("ETHUSDT".into(), 1, &walk);
    l.mark_close(DAY, |_| Some((walk[3], ContractValue::linear(1.0))));
    assert!(l.pending.is_empty() && l.lots().is_empty());
    let m = l.metrics(|_| Some((106.0, ContractValue::linear(1.0))));
    let [row] = &m.trades[..] else { panic!("{:?}", m.trades) };
    // (108 - 101) * 2 and (100 - 101) * 2, less the 0.2 entry commission.
    assert!(close(row.runup, 13.8) && close(row.drawdown, -2.2), "{row:?}");
}

const DAY: i64 = 86_400_000;

/// **Only a ledger with an account keeps the per-fill closes** the account-wide figures read: the same fills give the
/// same rows either way, one close a closing fill with the account (two rows of one fill are one close), none without.
#[test]
fn only_a_ledger_with_an_account_keeps_its_closes() {
    let book_all = |l: &mut TradeClosedLedger| {
        book(l, &fill(1, 1.0, 100.0, 0.1, DAY), "", 1);
        book(l, &fill(1, 1.0, 101.0, 0.1, 2 * DAY), "", 2);
        book(l, &fill(-1, 2.0, 103.0, 0.2, 3 * DAY), "", 3);
    };
    let mut kept = TradeClosedLedger::new(PLAIN).with_account(TradeClosedAccountTerms::new(1000.0));
    let mut none = TradeClosedLedger::new(PLAIN);
    book_all(&mut kept);
    book_all(&mut none);
    assert_eq!(kept.rows(), none.rows(), "the rows do not depend on the account");
    assert_eq!(kept.trade_closes.len(), 1, "one closing fill, one close");
    assert!(none.trade_closes.is_empty(), "no account, no closes");
}

/// **A ledger made without marks keeps no row waiting for one** (the live core's, which never marks a bar) and
/// answers what the ledger that takes marks answers when none comes: a thousand rounds of a pyramided entry, closed
/// across both lots by a flip that the next buy closes, leave the one holding every row waiting and the other none,
/// with the same rows, lots and statistics.
#[test]
fn a_ledger_without_marks_keeps_no_row_waiting_and_answers_the_same() {
    let book_all = |l: &mut TradeClosedLedger| {
        for k in 0..1_000_usize {
            let (ts, bar, step) = (4 * k as i64, 2 * k, (k % 7) as f64);
            book(l, &fill(1, 1.0, 100.0 + step, 0.1, ts), "A", bar);
            book(l, &fill(1, 0.5, 101.0, 0.05, ts + 1), "B", bar);
            book(l, &fill(-1, 2.0, 99.0 + step, 0.2, ts + 2), "", bar + 1);
            book(l, &fill(1, 0.5, 100.5, 0.05, ts + 3), "", bar + 1);
        }
    };
    let mut marked = TradeClosedLedger::new(PLAIN);
    let mut unmarked = TradeClosedLedger::new(PLAIN).without_marks();
    book_all(&mut marked);
    book_all(&mut unmarked);
    assert_eq!(unmarked.rows().len(), 3_000, "three rows a round");
    assert_eq!(marked.pending.len(), 3_000, "one that takes marks keeps every row waiting");
    assert!(unmarked.pending.is_empty(), "one made without marks keeps none");
    assert_eq!(unmarked.rows(), marked.rows());
    assert_eq!(unmarked.lots(), marked.lots());
    let mark = |_: Symbol| Some((100.0, ContractValue::linear(1.0)));
    assert_eq!(unmarked.metrics(mark), marked.metrics(mark));
}

/// Daily bars of one symbol: a long of 2 bought at 102 (commission 0.2) on bar 1's open and stopped out at
/// 101.5 (commission 0.2) on the way down of bar 3, then a short of 1 sold at 104 on the way up of bar 4
/// and bought back at bar 5's open at 103. Capital 1,000.
fn two_trades() -> TradeClosedLedger {
    two_trades_on(TradeClosedAccountTerms::new(1000.0))
}

fn two_trades_on(terms: TradeClosedAccountTerms) -> TradeClosedLedger {
    let mut l = TradeClosedLedger::new(PLAIN).with_account(terms);
    let walks = [
        [100.0, 99.0, 101.0, 100.0],
        [102.0, 101.0, 105.0, 104.0],
        [104.0, 103.5, 106.0, 105.0],
        [103.0, 100.0, 109.0, 106.0],
        [102.0, 101.0, 106.0, 105.0],
        [103.0, 102.0, 104.0, 103.5],
    ];
    let fills = [
        (1, fill(1, 2.0, 102.0, 0.2, DAY)),
        (3, fill(-1, 2.0, 101.5, 0.2, 3 * DAY)),
        (4, fill(-1, 1.0, 104.0, 0.0, 4 * DAY)),
        (5, fill(1, 1.0, 103.0, 0.0, 5 * DAY)),
    ];
    for (bar, walk) in walks.iter().enumerate() {
        for (_, f) in fills.iter().filter(|(b, _)| *b == bar) {
            book(&mut l, f, "", bar);
        }
        l.mark_bar("ETHUSDT".into(), bar, walk);
        l.mark_close(bar as i64 * DAY, |_| Some((walk[3], ContractValue::linear(1.0))));
    }
    l
}

#[test]
fn a_trade_meets_the_bars_it_was_held_through_and_its_exit_bar_up_to_the_exit() {
    let m = two_trades().metrics(|_| Some((103.5, ContractValue::linear(1.0))));
    let [long, short] = &m.trades[..] else { panic!("{:?}", m.trades) };
    // Met 101 .. 106 (bar 3's 100 and 109 came after the stop): (106 - 102) * 2 and (101 - 102) * 2,
    // less the entry commission.
    assert!(close(long.runup, 7.8) && close(long.drawdown, -2.2), "{long:?}");
    assert!(
        close(long.net, -1.4) && close(long.net_percent, -1.4 / 204.0) && close(long.cum_net, -1.4)
    );
    assert_eq!(long.bars, 2);
    // In at 104 on the way up of bar 4, so not its 101: 104 .. 106, and bar 5's open alone.
    assert!(close(short.runup, 1.0) && close(short.drawdown, -2.0), "{short:?}");
    assert!(close(short.cum_net, -0.4) && short.side == -1);
}

#[test]
fn the_account_figures_of_two_trades() {
    let a = two_trades().metrics(|_| Some((103.5, ContractValue::linear(1.0)))).account;
    // Intrabar, from the closed-trade equity's peak and trough (the capital until the long closes): to the short at
    // bar 4's high, -1.4 - 2, and to the long at bar 2's high, 7.8. The equity at the closes (5.8 at bar 2) is no peak.
    assert!(
        close(a.drawdown, 3.4)
            && close(a.drawdown_percent, 0.0034)
            && close(a.drawdown_init_percent, 0.0034),
        "{a:?}"
    );
    assert!(
        close(a.runup, 7.8)
            && close(a.runup_percent, 0.0078)
            && close(a.runup_init_percent, 0.0078)
    );
    assert!(
        close(a.total_pnl, -0.4)
            && close(a.total_return, -0.0004)
            && close(a.net_profit_percent, -0.0004)
    );
    // The closed-trade equity: 998.6 after the long, 999.6 after the short; it never falls.
    assert!(close(a.drawdown_close, 0.0) && close(a.drawdown_close_percent, 0.0));
    assert!(close(a.runup_close, 1.0) && close(a.runup_close_percent, 1.0 / 998.6));
    assert!(close(a.average_drawdown_percent, 0.0) && close(a.average_drawdown_days, 0.0));
    assert!(close(a.average_runup_percent, 1.0 / 998.6) && close(a.average_runup_days, 2.0));
    assert!(close(a.runup_now_percent, 1.0 / 998.6));
    // One month (-0.04%): no deviation for the Sharpe; its whole shortfall below 2%/12 for the Sortino.
    assert_eq!(a.sharpe, 0.0);
    assert!(close(a.sortino, -1.0), "{}", a.sortino);
    assert!(close(a.cagr, libm::pow(0.9996, 365.0 / 5.0) - 1.0));
    assert!(close(a.buy_hold_percent, 1.5 / 102.0) && close(a.buy_hold, 1000.0 * 1.5 / 102.0));
    assert!(close(a.outperformance, -0.0004 - 1.5 / 102.0));
    let m = two_trades().metrics(|_| None);
    // Buy and hold from the first entry (102) at each close after it: 104, 105, 106, 105, 103.5.
    let line: Vec<(i64, f64)> = m.buy_hold_curve.clone();
    assert_eq!(line.len(), 5, "{line:?}");
    assert!(line[0].0 == DAY && close(line[0].1, 1000.0 * 104.0 / 102.0));
    assert!(line[4].0 == 5 * DAY && close(line[4].1, 1000.0 * 103.5 / 102.0));
}

/// The margin at each close from the first entry's bar (1): 2 x 104 and 2 x 105 at half, nothing,
/// 1 x 105 at all of it, nothing; five bars. Buy and hold where the closed-trade equity ends: the
/// short's exit at 103, against the last close's 103.5.
#[test]
fn the_margin_used_and_buy_and_hold_where_the_equity_ends() {
    let terms = TradeClosedAccountTerms {
        margin_long: 0.5,
        margin_short: 1.0,
        ..TradeClosedAccountTerms::new(1000.0)
    };
    let a = two_trades_on(terms).metrics(|_| Some((103.5, ContractValue::linear(1.0)))).account;
    assert!(close(a.average_margin, (104.0 + 105.0 + 105.0) / 5.0), "{}", a.average_margin);
    assert!(close(a.margin_eff, -0.4 / a.average_margin));
    assert!(close(a.buy_hold_chart, 1000.0 * (103.0 / 102.0 - 1.0)), "{}", a.buy_hold_chart);
    assert!(close(a.buy_hold, 1000.0 * (103.5 / 102.0 - 1.0)));
    let none = two_trades().metrics(|_| Some((103.5, ContractValue::linear(1.0)))).account;
    assert_eq!((none.average_margin, none.margin_eff), (0.0, 0.0), "no margin stated, none used");
}

/// Ten round trips of one unit at 100 on 1,000: +1 +1 +1 -1 +2 0 -1 -1 +30 -1. Net percents mean
/// 3.1%, sample deviation 9.5155%: only the +30% lies past two of them.
#[test]
fn expectancy_outliers_their_averages_and_the_streaks() {
    let mut l = TradeClosedLedger::new(PLAIN).with_account(TradeClosedAccountTerms::new(1000.0));
    let nets = [1.0, 1.0, 1.0, -1.0, 2.0, 0.0, -1.0, -1.0, 30.0, -1.0];
    for (i, net) in nets.iter().enumerate() {
        let t = 2 * i as i64;
        book(&mut l, &fill(1, 1.0, 100.0, 0.0, t), "", 0);
        book(&mut l, &fill(-1, 1.0, 100.0 + net, 0.0, t + 1), "", 0);
    }
    let all = l.metrics(|_| None).all;
    assert!(close(all.expectancy_percent, 0.031), "{}", all.expectancy_percent);
    assert_eq!(all.outliers, 1);
    assert!(close(all.outliers_pnl, 30.0) && close(all.outliers_pnl_percent, 0.03));
    assert!(
        close(all.average_win_percent, 0.0125) && close(all.average_loss_percent, -0.01),
        "{all:?}"
    );
    // Winning runs 3, 1, 1 (the even row ends one); losing runs 1, 2, 1.
    assert_eq!((all.win_streak, all.loss_streak), (3, 2));
    assert!(close(all.average_win_streak, 5.0 / 3.0) && close(all.average_loss_streak, 4.0 / 3.0));
    assert_eq!(outliers(&[0.5]), vec![false], "one row has no deviation");
}

#[test]
fn a_ledger_with_no_account_reports_no_account_figures() {
    let mut l = TradeClosedLedger::new(PLAIN);
    book(&mut l, &fill(1, 1.0, 10.0, 0.0, 1), "", 0);
    book(&mut l, &fill(-1, 1.0, 12.0, 0.0, 2), "", 1);
    let m = l.metrics(|_| None);
    assert_eq!(m.account, TradeClosedAccountStatistics::default());
    assert_eq!(m.trades.len(), 1);
    assert!(
        close(m.trades[0].runup, 2.0) && close(m.trades[0].drawdown, 0.0),
        "entry and exit prices only"
    );
}

/// **A ledger resumed from another's rows and lots books on as that one would**: after a pyramid and a partial
/// close, a ledger built from the rows and the lots alone (each lot's per-unit commission and value read back) holds
/// the same rows and lots, and a close across both lots and a flip then make the same rows and lots, bit for
/// bit, as on the ledger that never stopped.
#[test]
fn a_resumed_ledger_books_on_as_the_ledger_it_was_taken_from() {
    let mut whole = TradeClosedLedger::new(PLAIN);
    let value = ContractValue::linear(0.5);
    let fills = [
        (fill(1, 2.0, 100.0, 0.3, 1), "A", 0),
        (fill(1, 1.0, 102.0, 0.17, 2), "B", 1),
        (fill(-1, 0.5, 103.0, 0.07, 3), "", 2),
    ];
    for (f, tag, bar) in &fills {
        whole.apply(f, tag, *bar, value, 1.0);
    }
    let lots = whole.lots().iter().map(|l| OpenLot::resumed(&l.state())).collect();
    let mut resumed = TradeClosedLedger::resumed(whole.rows().to_vec(), lots);
    assert_eq!(resumed.rows(), whole.rows());
    assert_eq!(resumed.lots(), whole.lots());
    for (f, bar) in [(fill(-1, 2.0, 104.0, 0.11, 4), 3), (fill(-1, 1.5, 101.0, 0.09, 5), 4)] {
        let a = whole.apply(&f, "", bar, value, 1.0).to_vec();
        let b = resumed.apply(&f, "", bar, value, 1.0).to_vec();
        assert_eq!(a, b, "the same rows at bar {bar}");
    }
    assert_eq!(resumed.rows(), whole.rows());
    assert_eq!(resumed.lots(), whole.lots());
}

/// **A lot's persisted state is what it shows, and a lot resumed from it persists the same state**: each
/// of the nine fields read off the lot, the per-unit commission and the value included, after a pyramid and a
/// partial close left two lots of different sizes open.
#[test]
fn a_lots_state_is_its_fields_and_survives_a_resume() {
    let mut l = TradeClosedLedger::new(PLAIN);
    let value = ContractValue::linear(0.5);
    l.apply(&fill(1, 2.0, 100.0, 0.3, 1), "A", 0, value, 1.0);
    l.apply(&fill(1, 1.0, 102.0, 0.17, 2), "", 1, value, 1.0);
    l.apply(&fill(-1, 0.5, 103.0, 0.07, 3), "", 2, value, 1.0);
    assert_eq!(l.lots().len(), 2);
    for lot in l.lots() {
        let s = lot.state();
        assert_eq!(
            (s.symbol.as_str(), s.tag.as_str(), s.side, s.entry_timestamp, s.entry_bar),
            (lot.symbol.as_str(), lot.tag.as_str(), lot.side, lot.entry_timestamp, lot.entry_bar)
        );
        assert_eq!((s.price.to_bits(), s.qty.to_bits()), (lot.price.to_bits(), lot.qty.to_bits()));
        assert_eq!(s.commission_per_unit.to_bits(), lot.entry_commission_per_unit().to_bits());
        assert_eq!(s.value, lot.value());
        assert_eq!(OpenLot::resumed(&s).state(), s);
    }
}

#[test]
fn an_infinite_profit_factor_survives_the_wire_as_null() {
    let m = TradeClosedMetrics {
        all: TradeClosedStatistics { profit_factor: f64::INFINITY, ..Default::default() },
        ..Default::default()
    };
    let json = serde_json::to_string(&m).expect("serializes");
    assert!(json.contains("\"profit_factor\":null"), "{json}");
    let back: TradeClosedMetrics = serde_json::from_str(&json).expect("reads back");
    assert_eq!(back, m);
}

/// `TradeClosedLedger::mark_close` as it was before it read each lot's mark once: four sums, each
/// asking `mark` for every lot again.
fn mark_close_asking_four_times(
    l: &mut TradeClosedLedger,
    ts: i64,
    mark: impl Fn(Symbol) -> Option<(f64, ContractValue)>,
) {
    let open_equity = |l: &TradeClosedLedger, price: fn(&OpenLot) -> f64| {
        compensated_sum(l.lots.iter().map(|lot| {
            mark(lot.symbol).map_or(0.0, |(last, value)| {
                let px = Some(price(lot)).filter(|p| !p.is_nan()).unwrap_or(last);
                value.in_settle(
                    value.unrealized_pnl(lot.price, px, f64::from(lot.side) * lot.qty),
                    px,
                ) - lot.entry_commission_left()
            })
        }))
    };
    let close = l.cum + open_equity(l, |_| f64::NAN);
    let worst = l.cum + open_equity(l, |l| if l.side > 0 { l.bar_met.0 } else { l.bar_met.1 });
    let best = l.cum + open_equity(l, |l| if l.side > 0 { l.bar_met.1 } else { l.bar_met.0 });
    let i = &mut l.intrabar;
    if i.peak - worst > i.drawdown {
        (i.drawdown, i.drawdown_from) = (i.peak - worst, i.peak);
    }
    if best - i.trough > i.runup {
        (i.runup, i.runup_from) = (best - i.trough, i.trough);
    }
    (i.peak, i.trough) = (i.peak.max(l.cum), i.trough.min(l.cum));
    l.month_ends.note(ts, close);
    l.marked_from_to = Some((l.marked_from_to.map_or(ts, |(first, _)| first), ts));
    if let Some(r) = l.buy_hold_at(&mark) {
        l.buy_hold.push((ts, r));
    }
    if l.first_entry.is_some() {
        let (long, short) = l.account.map_or((0.0, 0.0), |a| (a.margin_long, a.margin_short));
        let used = compensated_sum(l.lots.iter().map(|lot| {
            let rate = if lot.side > 0 { long } else { short };
            mark(lot.symbol).map_or(0.0, |(px, value)| {
                value.in_settle(value.gross_notional(lot.qty, px), px) * rate
            })
        }));
        l.margin = (l.margin.0 + used, l.margin.1 + 1);
    }
}

/// `TradeClosedLedger::mark_bar` as it was before it read the whole walk's range once and stepped out of line for
/// the rows waiting for their exit bar's mark: every lot of the symbol walks the bar itself, every bar walks the
/// waiting rows.
fn mark_bar_walking_for_each_lot(
    l: &mut TradeClosedLedger,
    symbol: Symbol,
    bar: usize,
    walk: &[f64],
) {
    if walk.is_empty() {
        return;
    }
    for lot in l.lots.iter_mut().filter(|lot| lot.symbol == symbol) {
        lot.bar_met = walk_range(walk, (lot.entry_bar == bar).then_some(lot.price), None);
        widen(&mut lot.met, lot.bar_met);
    }
    let (rows, row_met) = (&l.rows, &mut l.row_met);
    l.pending.retain(|&i| {
        let row = &rows[i];
        if row.symbol != symbol || row.exit_bar > bar {
            return true;
        }
        if row.exit_bar == bar {
            let from = (row.entry_bar == bar).then_some(row.entry_price);
            widen(&mut row_met[i].met, walk_range(walk, from, Some(row.exit_price)));
        }
        false
    });
    match l.marked.iter_mut().find(|(s, _)| *s == symbol) {
        Some(m) => m.1 = bar,
        None => l.marked.push((symbol, bar)),
    }
}

/// Reading each lot's mark once changes no bit: over 60 bars of three symbols (a linear one, an
/// inverse one and one `mark` cannot price), with pyramided longs and shorts, partial closes and flips,
/// every close leaves the ledger exactly as the four separate sums did (its curve, intrabar extremes,
/// buy and hold and margin), and `mark` is asked once per run of lots on one symbol, buy and hold
/// reusing the last answer. Nor does a bar's mark that reads the whole walk's range once: a second ledger
/// booked the same fills and marked only by the two functions as they were (`mark_bar_walking_for_each_lot`,
/// `mark_close_asking_four_times`) is this one after every bar's marks and after every close.
#[test]
fn mark_close_reads_each_lot_once_and_samples_what_four_reads_did() {
    let terms = TradeClosedAccountTerms {
        margin_long: 0.5,
        margin_short: 0.25,
        ..TradeClosedAccountTerms::new(10_000.0)
    };
    let mut l = TradeClosedLedger::new(PLAIN).with_account(terms);
    let on = |symbol: &str, side, size, price, commission, ts| Fill {
        symbol: symbol.into(),
        ..fill(side, size, price, commission, ts)
    };
    let inverse = ContractValue::inverse(100.0);
    let (mut seed, mut prices) = (0x5EED_u64, [100.0, 30_000.0, 0.5]);
    let (mut widest, mut saved, mut waited) = (0, 0, 0);
    let mut as_it_was = l.clone();
    for bar in 0..60_usize {
        let ts = bar as i64 * DAY;
        let mut walks = [[0.0; 4]; 3];
        for (walk, price) in walks.iter_mut().zip(&mut prices) {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let step = ((seed >> 33) % 401) as f64 / 10_000.0 - 0.02;
            let open = *price;
            *price *= 1.0 + step;
            *walk = [open, open.min(*price) * 0.997, open.max(*price) * 1.004, *price];
        }
        let [eth, btc, xrp] = walks.map(|w| w[0]);
        let fills = |l: &mut TradeClosedLedger| {
            if bar % 7 == 0 {
                book(l, &on("ETHUSDT", 1, 1.0, eth, 0.05, ts), "E", bar);
            }
            if bar % 11 == 3 {
                book(l, &on("ETHUSDT", -1, 2.5, eth, 0.07, ts), "F", bar);
            }
            if bar % 5 == 1 {
                l.apply(&on("BTCUSDT", -1, 3.0, btc, 0.0001, ts), "S", bar, inverse, 1.0);
            }
            if bar % 9 == 4 {
                l.apply(&on("BTCUSDT", 1, 4.0, btc, 0.0001, ts), "B", bar, inverse, 1.0);
            }
            if bar == 2 || bar == 30 {
                book(l, &on("XRPUSDT", 1, 100.0, xrp, 0.01, ts), "X", bar);
            }
        };
        fills(&mut l);
        fills(&mut as_it_was);
        waited += l.pending.len();
        for (symbol, walk) in ["ETHUSDT", "BTCUSDT", "XRPUSDT"].iter().zip(&walks) {
            l.mark_bar(Symbol::new(symbol), bar, walk);
            mark_bar_walking_for_each_lot(&mut as_it_was, Symbol::new(symbol), bar, walk);
        }
        assert_eq!(format!("{l:?}"), format!("{as_it_was:?}"), "bar {bar}: its marks");
        let mark = |symbol: Symbol| match symbol.as_str() {
            "ETHUSDT" => Some((walks[0][3], ContractValue::linear(1.0))),
            "BTCUSDT" => Some((walks[1][3], inverse)),
            _ => None,
        };
        let mut four_reads = l.clone();
        let asked = std::cell::Cell::new(0);
        l.mark_close(ts, |symbol| {
            asked.set(asked.get() + 1);
            mark(symbol)
        });
        mark_close_asking_four_times(&mut four_reads, ts, mark);
        assert_eq!(format!("{l:?}"), format!("{four_reads:?}"), "bar {bar}");
        mark_close_asking_four_times(&mut as_it_was, ts, mark);
        let mut runs: Vec<Symbol> =
            l.lots.iter().map(|lot| lot.symbol).chain(l.first_entry.map(|(s, _)| s)).collect();
        runs.dedup();
        assert_eq!(asked.get(), runs.len(), "bar {bar}");
        saved += l.lots.len() + usize::from(l.first_entry.is_some()) - asked.get();
        widest = widest.max(l.lots.len());
    }
    assert!(widest >= 4 && l.margin.1 > 50, "{widest} lots at most, {} samples", l.margin.1);
    assert!(saved > 0, "a run of lots on one symbol asks once");
    assert!(waited > 10, "{waited} rows waited for their exit bar's mark");
    assert!(l.lots.iter().any(|lot| lot.symbol == "XRPUSDT"), "an unpriced lot stays open");
}

/// A book of ONE symbol, as a backtest's crossover holds it (flat, one lot, a flip, lots pyramided, a close `mark`
/// cannot price), marks every bar and closes it exactly as the two functions as they were did
/// (`mark_bar_walking_for_each_lot`, `mark_close_asking_four_times`), and asks `mark` once a close from its first
/// entry on: the one lot's terms and buy and hold read one answer. Its list of trades names each row's symbol and tag
/// as their text.
#[test]
fn a_one_symbol_book_marks_as_it_did_and_asks_once_a_close() {
    let terms = TradeClosedAccountTerms {
        margin_long: 0.5,
        margin_short: 0.25,
        ..TradeClosedAccountTerms::new(1_000_000.0)
    };
    let mut l = TradeClosedLedger::new(PLAIN).with_account(terms);
    let mut as_it_was = l.clone();
    let symbol = Symbol::new("EURUSD");
    let (mut seed, mut price) = (0x00C0_FFEE_u64, 1.1_f64);
    // closes seen flat after an entry, with one lot, with two or more; closes `mark` could not price
    let (mut shapes, mut unpriced) = ([0_usize; 3], 0);
    for bar in 0..400_usize {
        let ts = bar as i64 * DAY;
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let open = price;
        price *= 1.0 + ((seed >> 33) % 401) as f64 / 100_000.0 - 0.002;
        let walk = [open, open.min(price) * 0.9995, open.max(price) * 1.0007, price];
        // a fill on about half the bars: one or two lots either way (two flips one), half a lot more, or all of
        // what is held closed (the lots are all of one side: what is held is their sum, signed)
        let held: f64 = l.lots.iter().map(|lot| f64::from(lot.side) * lot.qty).sum();
        let (side, size) = match (seed >> 13) % 10 {
            0 => (1, 1.0),
            1 => (-1, 1.0),
            2 => (1, 2.0),
            3 => (-1, 2.0),
            4 if held != 0.0 => (vike_model::closing_side(held), held.abs()),
            5 => (1, 0.5),
            _ => (0, 0.0),
        };
        if side != 0 {
            let f = Fill { symbol, ..fill(side, size, open, 0.00002, ts) };
            let tag = if side > 0 { "L" } else { "S" };
            for ledger in [&mut l, &mut as_it_was] {
                ledger.apply(&f, tag, bar, ContractValue::linear(1.0), 1.0);
            }
        }
        l.mark_bar(symbol, bar, &walk);
        mark_bar_walking_for_each_lot(&mut as_it_was, symbol, bar, &walk);
        assert_eq!(format!("{l:?}"), format!("{as_it_was:?}"), "bar {bar}: its mark");
        let priced = !bar.is_multiple_of(37);
        unpriced += usize::from(!priced);
        let mark = |_: Symbol| priced.then_some((price, ContractValue::linear(1.0)));
        let asked = std::cell::Cell::new(0);
        l.mark_close(ts, |s| {
            asked.set(asked.get() + 1);
            mark(s)
        });
        mark_close_asking_four_times(&mut as_it_was, ts, mark);
        assert_eq!(format!("{l:?}"), format!("{as_it_was:?}"), "bar {bar}: its close");
        assert_eq!(asked.get(), usize::from(l.first_entry.is_some()), "bar {bar}: one ask a close");
        if l.first_entry.is_some() {
            shapes[l.lots.len().min(2)] += 1;
        }
    }
    assert!(
        shapes.iter().all(|&n| n > 10) && unpriced > 5,
        "{shapes:?} closes flat, one lot, more; {unpriced}"
    );
    let listed = l.metrics(|_| Some((price, ContractValue::linear(1.0)))).trades;
    assert_eq!(listed.len(), l.rows.len());
    for (entry, row) in listed.iter().zip(&l.rows) {
        assert_eq!(
            (entry.symbol.as_str(), entry.tag.as_str()),
            (row.symbol.as_str(), row.tag.as_str())
        );
    }
}

/// **A close of no lot, or of one, adds no compensated sum and changes no bit**: before the first entry, with
/// one short marked at its own entry price (a P&L of minus zero), at a loss, with a mark that cannot price it,
/// flat again after its exit, then one inverse lot, at a price of zero too, every close leaves the ledger as
/// the four sums did.
#[test]
fn a_close_of_no_lot_or_of_one_lot_samples_what_the_four_sums_did() {
    // the fill booked before the bar's marks, the bar's walk, the mark's answer
    type Step = (Option<(Fill, ContractValue)>, [f64; 4], Option<(f64, ContractValue)>);
    let terms = TradeClosedAccountTerms {
        margin_long: 0.5,
        margin_short: 0.25,
        ..TradeClosedAccountTerms::new(10_000.0)
    };
    let mut l = TradeClosedLedger::new(PLAIN).with_account(terms);
    let (linear, inverse) = (ContractValue::linear(1.0), ContractValue::inverse(100.0));
    let flat = [100.0; 4];
    let wide = [100.0, 98.0, 103.0, 101.0];
    let steps: [Step; 8] = [
        (None, wide, Some((101.0, linear))),
        (Some((fill(-1, 2.0, 100.0, 0.0, DAY), linear)), flat, Some((100.0, linear))),
        (None, wide, Some((101.0, linear))),
        (None, wide, None),
        (Some((fill(1, 2.0, 99.0, 0.3, 4 * DAY), linear)), wide, Some((99.0, linear))),
        (None, wide, Some((101.0, linear))),
        (
            Some((fill(1, 3.0, 30_000.0, 0.0001, 6 * DAY), inverse)),
            [30_000.0; 4],
            Some((30_100.0, inverse)),
        ),
        (None, [30_000.0, 0.0, 30_500.0, 0.0], Some((0.0, inverse))),
    ];
    let mut held = [0; 2];
    for (bar, (booked, walk, marked)) in steps.into_iter().enumerate() {
        let ts = bar as i64 * DAY;
        if let Some((booked, value)) = booked {
            l.apply(&booked, "", bar, value, 1.0);
        }
        l.mark_bar(Symbol::new("ETHUSDT"), bar, &walk);
        let mut four_sums = l.clone();
        l.mark_close(ts, |_| marked);
        mark_close_asking_four_times(&mut four_sums, ts, |_| marked);
        assert_eq!(format!("{l:?}"), format!("{four_sums:?}"), "bar {bar}");
        held[l.lots.len()] += 1;
    }
    assert_eq!(held, [3, 5], "bars closed with no lot, and with one");
    assert_eq!(l.rows.len(), 1);
}

/// **A whole walk's bound tied on the two zeros keeps the FIRST zero the walk met; every other range is
/// `f64::min`'s and `f64::max`'s to the bit**: every walk of one to four points of NaN, the infinities, plus and
/// minus one and both zeros (2,800 walks, built at run time), against `walk_range`'s fold of the same walk.
#[test]
fn a_bound_tied_on_both_zeros_keeps_the_first_zero_met_and_every_other_range_is_min_and_maxs_bits()
{
    const POINTS: [f64; 7] = [f64::NAN, f64::NEG_INFINITY, -1.0, -0.0, 0.0, 1.0, f64::INFINITY];
    let mut walks = 0;
    for len in 1..=4u32 {
        for n in 0..POINTS.len().pow(len) {
            let walk: Vec<f64> =
                (0..len).map(|i| POINTS[n / POINTS.len().pow(i) % POINTS.len()]).collect();
            let walk = std::hint::black_box(walk.as_slice());
            let (range, fold) = (whole_walk_range(walk), walk_range(walk, None, None));
            // the ONE intended difference from `f64::min`/`f64::max`, which leave a tie of the two zeros open: a
            // bound that is zero is the walk's first zero, whichever of the two the fold kept
            let first_zero = walk.iter().find(|p| **p == 0.0);
            for (bound, was) in [(range.0, fold.0), (range.1, fold.1)] {
                match first_zero.filter(|_| bound == 0.0) {
                    Some(zero) => {
                        assert_eq!((bound.to_bits(), was), (zero.to_bits(), 0.0), "{walk:?}")
                    }
                    None => assert_eq!(bound.to_bits(), was.to_bits(), "{walk:?}"),
                }
            }
            walks += 1;
        }
    }
    assert_eq!(walks, 7 + 49 + 343 + 2401);
}

/// **The buy-and-hold line keeps every stride-th sample and the last**, as its filter over every sample's index
/// did: for counts on both sides of each multiple of [`BUY_HOLD_POINTS`], the stamps kept are those whose index
/// the stride divides, and the last.
#[test]
fn the_buy_and_hold_line_keeps_each_strides_sample_and_the_last() {
    let unit = ContractValue::linear(1.0);
    for count in [0, 1, 2, 511, 512, 513, 1023, 1024, 1025, 1537] {
        let mut l =
            TradeClosedLedger::new(PLAIN).with_account(TradeClosedAccountTerms::new(1000.0));
        book(&mut l, &fill(1, 1.0, 100.0, 0.0, 0), "", 0);
        for k in 0..count {
            l.mark_close(k, |_| Some((100.0 + k as f64, unit)));
        }
        let stride = (count as usize).div_ceil(BUY_HOLD_POINTS).max(1);
        let want: Vec<i64> = (0..count)
            .filter(|k| (*k as usize).is_multiple_of(stride) || *k == count - 1)
            .collect();
        let kept: Vec<i64> = l.metrics(|_| None).buy_hold_curve.iter().map(|p| p.0).collect();
        assert_eq!(kept, want, "{count} samples");
    }
}

/// **A run of bars marked in one call is the per-bar pair to the bit** (`TradeClosedLedger::mark_bars`): over seeded
/// runs of bars with fills between them (entries and exits both ways, pyramids, flips, a fill at a bar's open and one
/// between two, a lot and a first entry of a symbol no bar prices, a commission, margins), a ledger marked bar by bar
/// with `mark_bar` then `mark_close` and one marked a run at a time hold the same state after every run, to the last
/// bit of every float, and answer the same metrics.
#[test]
fn a_run_of_bars_marked_in_one_call_is_the_per_bar_pair_to_the_bit() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    let (eth, btc) = (Symbol::new("ETHUSDT"), Symbol::new("BTCUSDT"));
    let mut fast_runs = 0;
    for case in 0..64 {
        let terms = TradeClosedAccountTerms {
            margin_long: 0.5,
            margin_short: 0.25,
            ..TradeClosedAccountTerms::new(10_000.0)
        };
        let new = || TradeClosedLedger::new(PLAIN).with_account(terms);
        let (mut pair, mut runs) = (new(), new());
        let value =
            if case % 4 == 3 { ContractValue::linear(0.1) } else { ContractValue::linear(1.0) };
        let mut price = 100.0;
        let bars: Vec<Bar> = (0..120)
            .map(|i| {
                let open = price;
                price *= 1.0 + 0.02 * (next() - 0.5);
                let close = if next() < 0.05 { open } else { price };
                let (hi, lo) = (
                    open.max(close) * (1.0 + 0.01 * next()),
                    open.min(close) * (1.0 - 0.01 * next()),
                );
                Bar {
                    timestamp: i * 60_000,
                    open,
                    high: hi,
                    low: lo,
                    close,
                    volume: 1.0,
                    symbol: None,
                }
            })
            .collect();
        let mut step = 0;
        while step < bars.len() {
            // the fills of this step: none on most, one or two (a pyramid, a flip, another symbol's) on some
            let fills = if step == 0 || next() < 0.15 { 1 + usize::from(next() < 0.3) } else { 0 };
            for _ in 0..fills {
                let between = step > 0 && next() < 0.5;
                let (bar, ts) = if between {
                    (step - 1, bars[step].timestamp - 1)
                } else {
                    (step, bars[step].timestamp)
                };
                let symbol = if next() < 0.1 { btc } else { eth };
                let side = if next() < 0.5 { 1 } else { -1 };
                let size = [0.5, 1.0, 2.0][(next() * 3.0) as usize];
                let f = Fill { symbol, ..fill(side, size, bars[bar].close, 0.01 * size, ts) };
                pair.apply(&f, "", bar, value, 1.0);
                runs.apply(&f, "", bar, value, 1.0);
            }
            // the steps up to the next one that books a fill
            let span = 1 + (1..bars.len() - step).take_while(|_| next() >= 0.15).count();
            for (bar, at) in bars[step..step + span].iter().zip(step..) {
                pair.mark_bar(eth, at, &bar.path_points());
                pair.mark_close(bar.timestamp, |s| (s == eth).then_some((bar.close, value)));
            }
            fast_runs += usize::from(runs.pending.is_empty() && runs.lots.len() <= 1);
            runs.mark_bars(eth, step, &bars[step..step + span], value);
            assert_eq!(
                format!("{runs:?}"),
                format!("{pair:?}"),
                "case {case}, the run from step {step}"
            );
            step += span;
        }
        let mark = |s: Symbol| (s == eth).then_some((price, value));
        assert_eq!(
            format!("{:?}", runs.metrics(mark)),
            format!("{:?}", pair.metrics(mark)),
            "case {case}"
        );
    }
    assert!(fast_runs > 200, "most runs hold one lot or none: {fast_runs}");
}
