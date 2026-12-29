//! **A converting run on the core** (decision 0243 phase 3, the core-route plan's Part C): a symbol quoted in another
//! currency than the dollar ledger, booked through its conversion pair, runs on `both` and the two engines agree on
//! every figure `both` compares, each mount hearing on the core what it heard on the simulator. The core admits each
//! pair's rate inside its own loop, at each moment's open (`vike_core::history::CoreStepper::conversion`), and judges
//! a rate's age at the step's close by the pair's window (twice its interval), the instant the simulator judges a bar
//! step at.
//!
//! - a yen cross (`BTCJPY`) on `USDJPY`, whose pair closes every weekend: the stale rate denies openings on both;
//! - the same cross charged a money amount an order (`per_order`): the account's dollars as stated, on both;
//! - an own-mark pair (`USDJPY` on its own series);
//! - a USDT symbol on a USDT-USD pair with holes, booked one-to-one where the pair has no rate;
//! - a portfolio whose FIRST slot is quoted in dollars and whose second is converted: the converted slot is judged by
//!   the pair's window, never by the account's default one (its openings would be denied stale where the simulator
//!   fills them);
//! - a yen cross whose entries are sized from the account's MONEY (`order_value`, `percent_of_equity`): the units
//!   are worth that money at the pair's rate.
//!
//! A pair whose rate jumps past the core account's cap refuses the run (`crate::run::core_route::knobs`'s tests hold
//! it through a profile).
//!
//! The VECTORIZED kernel is held to the core's stale-rate instants here too (the core is the reference): over one
//! gapped pair, `vike_backtest_vectorized::VectorBacktestEngine::run_with_conversions` drops an opening at the
//! instants the core denies it, stamp for stamp, at both ends of the gap.

use vike_backtest_vectorized::{Matrix, VectorBacktestEngine};
use vike_execution::ConversionSeries;
use vike_model::{AccountPerQuoteLeg, Commission, Costs};

use super::*;

/// Hours each run reads: enough for every probe to fill and close several times.
const N: usize = 2_000;

/// Whether the pair has no bar opening `hour` hours after [`START`] (a Wednesday's midnight): its weekend, Friday 22:00
/// to Sunday 22:00.
pub(super) fn weekend(hour: i64) -> bool {
    (70..118).contains(&hour.rem_euclid(168))
}

fn every_hour(_: i64) -> bool {
    false
}

/// Hourly bars of each of `traded` from [`START`] (`hourly_store`'s, seed for seed), and the pair `pair` from a day
/// before the run, each price times `scale`, the bars opening at an hour `missing` names left out: each to the bar that
/// opens at the window's end instant (`START` plus `n` hours), which a pair must cover, so a pair that is also traded
/// holds as many bars in the window as every other slot.
pub(super) fn store_with_pair(
    traded: &[&str],
    n: usize,
    pair: &str,
    scale: f64,
    missing: fn(i64) -> bool,
) -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    for (k, symbol) in traded.iter().enumerate() {
        let bars = lcg_bars(n + 1, SEED ^ (k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        store.append_bars(VENUE, symbol, HOURLY, &bars, None).expect("the double stores bars");
    }
    let bars = pair_bars(n, scale, missing);
    store.append_bars(VENUE, pair, HOURLY, &bars, None).expect("the double stores bars");
    Arc::new(store)
}

/// [`store_with_pair`]'s pair: hourly bars from a day before [`START`] to the bar opening `n` hours after it, each
/// price times `scale`, the bars opening at an hour `missing` names left out.
fn pair_bars(n: usize, scale: f64, missing: fn(i64) -> bool) -> Vec<Bar> {
    lcg_bars(n + 25, SEED ^ 0x5eed)
        .into_iter()
        .map(|b| Bar {
            timestamp: b.timestamp - 24 * HOUR,
            open: b.open * scale,
            high: b.high * scale,
            low: b.low * scale,
            close: b.close * scale,
            ..b
        })
        .filter(|b| !missing((b.timestamp - START) / HOUR))
        .collect()
}

/// The probe on `symbols` in `cross` mode on `word`, its account booking `quote` through `pair` (hourly, on the
/// probe's venue), over `store`, a pair's weekend no hole to the data plan (`data.max_gap`).
pub(super) fn converted_run(
    word: EventsEngine,
    tag: &str,
    symbols: &[&str],
    quote: &str,
    pair: &str,
    store: Arc<dyn HistoryStore + Send + Sync>,
) -> TradingRecord {
    let text = converted_text(word, tag, symbols, quote, pair);
    run_backtest(&probe_profile(&text), store).unwrap_or_else(|e| panic!("{tag}: {e}"))
}

/// [`converted_run`]'s profile.
fn converted_text(
    word: EventsEngine,
    tag: &str,
    symbols: &[&str],
    quote: &str,
    pair: &str,
) -> String {
    let row = format!("[account.conversion]\n{quote} = \"user:{pair}:1h\"\n");
    probe_text(word, symbols, N, tag, "cross", &row)
        .replace("kind = \"bar\"\n", "kind = \"bar\"\nrequire_coverage = true\nmax_gap = \"3d\"\n")
}

/// `both`'s answer says the two engines agree, and each mount heard the same on both.
fn assert_agree(record: &TradingRecord, tag: &str, symbols: &[&str]) {
    let line = &record.data_warnings.last().expect("both says one line").words;
    assert!(line.contains("agree on everything compared"), "{tag}: {line}");
    assert_heard_alike(tag, symbols);
}

/// When `record` dropped an order because a conversion rate was stale: each drop's stamp, the instant it was judged at.
fn stale_drops(record: &TradingRecord) -> Vec<i64> {
    let TradingRecordSource::Backtest(counts) = &record.source else {
        panic!("not a backtest's record: {:?}", record.source)
    };
    let stale =
        vike_errors::KeptError::from(vike_model::RefusalOrderDenial::QuoteRateStale.error_code());
    let drops = counts.dropped.iter().zip(&counts.dropped_at);
    drops.filter(|(d, _)| d.reason == stale).map(|(_, &at)| at).collect()
}

/// The weekend, bar by bar: the pair's last close before it is at hour 70 of the week (Friday 22:00), so with a
/// window of twice its hour a decision judged at a close up to hour 72 is fresh and one judged at hour 73 to 119 (the
/// resumed pair's first close is admitted at the open of the bar closing at hour 120) is stale. The core's denials
/// (the newest it keeps) are the simulator's last ones, stamp for stamp, each inside that span.
#[test]
fn a_yen_cross_books_on_the_core_as_on_the_simulator_across_its_pairs_weekends() {
    let tag = "conv-cross";
    let store = store_with_pair(&["BTCJPY"], N, "USDJPY", 1.0, weekend);
    let run =
        |word, tag: &str| converted_run(word, tag, &["BTCJPY"], "JPY", "USDJPY", store.clone());
    let both = run(EventsEngine::Both, tag);
    assert_agree(&both, tag, &["BTCJPY"]);

    let core = stale_drops(&both);
    let simulator = stale_drops(&run(EventsEngine::Simulator, "conv-cross-sim"));
    assert!(!core.is_empty(), "{tag}: a weekend's stale rate denied an opening");
    assert!(
        simulator.ends_with(&core),
        "{tag}: the core denied {core:?}, the simulator {simulator:?}"
    );
    for at in &simulator {
        let hour_of_week = ((at - START) / HOUR).rem_euclid(168);
        assert!(
            (73..=119).contains(&hour_of_week),
            "{tag}: denied at hour {hour_of_week} of its week"
        );
    }
}

/// A commission the run states as a MONEY AMOUNT (`per_order`) is the account's dollars on a converted symbol
/// (decision 0243's amendment of 2026-12-25, `vike_model::Commission::is_in_account_currency`): the two engines
/// agree, and the run paid exactly one dollar an order, never one yen at the pair's rate. It goes through a profile,
/// so it holds that the bar lane's configuration carries the law's answer to the core's books and its record.
#[test]
fn a_money_amount_commission_books_as_stated_on_the_core_as_on_the_simulator() {
    let tag = "conv-amount";
    let store = store_with_pair(&["BTCJPY"], N, "USDJPY", 1.0, every_hour);
    let size = "size = { order_units = 1.0 }";
    let text = converted_text(EventsEngine::Both, tag, &["BTCJPY"], "JPY", "USDJPY")
        .replace(size, &format!("{size}\ncommission = {{ per_order = 1.0 }}"));
    let both = run_backtest(&probe_profile(&text), store).unwrap_or_else(|e| panic!("{tag}: {e}"));
    assert_agree(&both, tag, &["BTCJPY"]);

    let TradingRecordSource::Backtest(counts) = &both.source else {
        panic!("not a backtest's record: {:?}", both.source)
    };
    // the probe's orders each fill whole, so a fill is an order; a sum of exact ones is exact
    let orders = counts.maker_fills + counts.taker_fills;
    assert!(orders > 0, "{tag}: the probe traded");
    assert_eq!(
        both.commissions_paid.to_bits(),
        (orders as f64).to_bits(),
        "{tag}: one dollar an order, never one yen at the rate: {} over {orders} orders",
        both.commissions_paid
    );
}

/// A `flood` probe (forty market buys of one unit) on ibkr's FX pair `symbol` (`USDJPY` or `EURUSD`, its kept row
/// handed as a door holds it) over 48 hourly bars from [`FX_START`] on `word`, each price times `scale`, the account
/// booking `tables` (an `[account.conversion]` row, or nothing). The store holds the pair from a day before the run
/// to the bar opening at its end, what a pair that books itself must cover.
fn ibkr_fx_run(
    word: EventsEngine,
    tag: &str,
    symbol: &str,
    scale: f64,
    tables: &str,
) -> TradingRecord {
    use vike_model::{Contract, ContractFx, Instrument};
    let n = 48;
    let end = |start: i64| start + n as i64 * HOUR;
    let text = probe_text(word, &[symbol], n, tag, "flood", tables)
        .replace("venue = \"user\"", "venue = \"ibkr\"")
        .replace(&format!("from = \"{START}\""), &format!("from = \"{FX_START}\""))
        .replace(&format!("to = \"{}\"", end(START)), &format!("to = \"{}\"", end(FX_START)));
    let mut profile = probe_profile(&text);
    let fx = |raw: &str, base: &str, quote: &str| {
        Instrument::new(Venue::Ibkr, raw, base, quote, Contract::Fx(ContractFx::default()))
    };
    // ibkr's list of these runs, one list whichever pair runs: the profile's, and the process's too, because the
    // core's paper book reads a unit only an ibkr row states off the kept list its process holds
    // (`vike_paper::paper_contract_value`)
    let rows = vec![fx("USD.JPY.IDEALPRO", "USD", "JPY"), fx("EUR.USD.IDEALPRO", "EUR", "USD")];
    vike_catalog::hold_kept_list("ibkr", rows.clone());
    let series = [("ibkr".to_string(), symbol.to_string())];
    profile.kept = vike_backtest::run::KeptRows::of(&vike_catalog::spelled(rows), &series);
    let bars: Vec<Bar> = lcg_bars(n + 25, SEED)
        .into_iter()
        .map(|b| Bar {
            timestamp: b.timestamp - START + FX_START - 24 * HOUR,
            open: b.open * scale,
            high: b.high * scale,
            low: b.low * scale,
            close: b.close * scale,
            ..b
        })
        .collect();
    let store = HistoryStoreMemory::new();
    store
        .append_bars(SeriesOrigin::venue(Venue::Ibkr), symbol, HOURLY, &bars, None)
        .expect("the double stores bars");
    run_backtest(&profile, Arc::new(store)).unwrap_or_else(|e| panic!("{tag}: {e}"))
}

/// **The money amount of a venue's commission table is the money the venue documents it in, on the core as on the
/// simulator** (the owner's word of 2026-12-27, «usd»; decision 0243's amendment of that date): ibkr charges FX
/// 0.2 bps with a minimum of 2.00 DOLLARS (`vike_venues::commission_currency_for_row`). `USDJPY` on a dollar
/// account books through its own price, some 150 yen a dollar; one unit an order is far under the minimum, so each
/// order pays two dollars (2 yen, about a cent and a third, while the row's `2.0` was read as the quote's money),
/// and the two engines book the same money to the bit, each writing the minimum in yen where its rate changes
/// (`vike_model::CommissionSchedule::in_quote`). A pair quoted in the account's own dollars (`EURUSD`) pays the two
/// dollars an order it always did, to the bit, and `both` agrees on it.
///
/// The converted pair runs each engine alone, their money compared here: `both`'s own walk compares a fill's
/// commission as each engine's fill states it, the simulator's in the account's money and the core's book's in the
/// quote's, so it calls any quote-priced commission of a converted symbol a difference (a percent's too).
#[test]
fn a_venue_tables_minimum_books_in_the_dollars_it_is_documented_in_on_the_core_as_on_the_simulator()
{
    let orders_of = |record: &TradingRecord| {
        let TradingRecordSource::Backtest(counts) = &record.source else {
            panic!("not a backtest's record: {:?}", record.source)
        };
        (counts.maker_fills + counts.taker_fills) as f64
    };

    let tag = "conv-table";
    let yen = "[account.conversion]\nJPY = \"ibkr:USDJPY:1h\"\n";
    let sim = ibkr_fx_run(EventsEngine::Simulator, tag, "USDJPY", 1.0 / 200.0, yen);
    let core = ibkr_fx_run(EventsEngine::Core, tag, "USDJPY", 1.0 / 200.0, yen);
    assert_money_alike(&core, &sim);
    let orders = orders_of(&core);
    assert_eq!((orders, orders_of(&sim)), (FLOOD as f64, FLOOD as f64), "{tag}: every buy filled");
    assert!(
        (core.commissions_paid - 2.0 * orders).abs() < 1e-9 * orders,
        "{tag}: two dollars an order, never two yen at the rate: {} over {orders} orders",
        core.commissions_paid
    );

    let tag = "conv-table-dollar";
    let both = ibkr_fx_run(EventsEngine::Both, tag, "EURUSD", 1.0 / 30_000.0, "");
    // a flood only buys, so it closes no trade for `assert_agree` to compare: `both`'s line and each mount's fills
    let line = &both.data_warnings.last().expect("both says one line").words;
    assert!(line.contains("agree on everything compared"), "{tag}: {line}");
    let fills = |engine| {
        let mount = heard(engine, tag, "EURUSD");
        let mount = mount.lock().unwrap_or_else(PoisonError::into_inner);
        fill_bits(&mount.fills)
    };
    assert_eq!(fills("core"), fills("sim"), "{tag}: the fills each mount heard");
    let orders = orders_of(&both);
    assert_eq!(orders, FLOOD as f64, "{tag}: every buy of the flood filled");
    assert_eq!(
        both.commissions_paid.to_bits(),
        (2.0 * orders).to_bits(),
        "{tag}: two dollars an order, as before, to the bit: {}",
        both.commissions_paid
    );
}

#[test]
fn an_own_mark_pair_books_on_the_core_as_on_the_simulator() {
    let tag = "conv-own";
    let store = store_with_pair(&[], N, "USDJPY", 1.0, every_hour);
    let both = converted_run(EventsEngine::Both, tag, &["USDJPY"], "JPY", "USDJPY", store);
    assert_agree(&both, tag, &["USDJPY"]);
    assert_eq!(stale_drops(&both), Vec::<i64>::new(), "{tag}: its own bar's close is never stale");
}

#[test]
fn a_usdt_symbol_books_one_to_one_where_its_pair_has_no_rate_on_the_core_as_on_the_simulator() {
    let tag = "conv-usdt";
    // the pair near one dollar a USDT, missing every weekend: one to one there, never stale
    let store = store_with_pair(&["BTCUSDT"], N, "USDT-USD", 1.0 / 30_000.0, weekend);
    let both = converted_run(EventsEngine::Both, tag, &["BTCUSDT"], "USDT", "USDT-USD", store);
    assert_agree(&both, tag, &["BTCUSDT"]);
    assert_eq!(stale_drops(&both), Vec::<i64>::new(), "{tag}: a one-to-one rate is never stale");
}

#[test]
fn a_converted_second_slot_is_judged_by_its_pairs_window_on_the_core_as_on_the_simulator() {
    let tag = "conv-second";
    let symbols = ["EURUSD", "USDJPY"];
    let store = store_with_pair(&["EURUSD"], N, "USDJPY", 1.0, every_hour);
    let both = converted_run(EventsEngine::Both, tag, &symbols, "JPY", "USDJPY", store);
    assert_agree(&both, tag, &symbols);
    let stale = stale_drops(&both);
    assert_eq!(stale, Vec::<i64>::new(), "{tag}: a rate an hour old is fresh by the pair's window");
}

/// **A size worked out from the account's money buys that money on a converted symbol** (decision 0243 item 2, the
/// sizing call): on a dollar account a yen cross's `order_value = 1000` opens units worth 1,000 dollars at the close
/// it was decided at (units × the close in yen × dollars a yen), and `percent_of_equity = 10` a tenth of the account.
/// The pair stands at 150 yen a dollar through the run and no lot is stated, so nothing is floored. The core read
/// the venue's unit at no rate (`OrderBroker::contract_value`), 150 times too few units; and the two engines agree.
#[test]
fn a_size_from_money_buys_that_money_on_a_converted_symbol() {
    let store = hourly_store(&["BTCJPY"], N + 1);
    let pair: Vec<Bar> =
        (-24..=N as i64).map(|h| flat_bar_unit_volume(START + h * HOUR, 150.0)).collect();
    store.append_bars(VENUE, "USDJPY", HOURLY, &pair, None).expect("the double stores bars");
    let cross = lcg_bars(N + 1, SEED);
    for (tag, size, money) in [
        ("conv-size-value", "order_value = 1000.0", 1_000.0),
        ("conv-size-percent", "percent_of_equity = 10.0", CASH / 10.0),
    ] {
        let text = converted_text(EventsEngine::Both, tag, &["BTCJPY"], "JPY", "USDJPY")
            .replace("size = { order_units = 1.0 }", &format!("size = {{ {size} }}"));
        let both = run_backtest(&probe_profile(&text), store.clone())
            .unwrap_or_else(|e| panic!("{tag}: {e}"));
        let (at, units) = {
            let heard = heard("core", tag, "BTCJPY");
            let heard = heard.lock().unwrap();
            let first = heard.fills.first().unwrap_or_else(|| panic!("{tag}: the probe traded"));
            (first.timestamp, first.size)
        };
        // the bar it was decided at closed before the fill: no other close is within a part in 1e12 of it
        let worth = |bar: &Bar| units * bar.close / 150.0;
        let decided = cross.iter().filter(|bar| bar.timestamp <= at);
        assert!(
            decided.clone().any(|bar| ((worth(bar) - money) / money).abs() < 1e-12),
            "{tag}: {units} units, worth {:?} dollars at the last close before the fill, never {money}",
            decided.map(worth).next_back()
        );
        assert_agree(&both, tag, &["BTCJPY"]);
    }
}

/// Whether the pair has no bar opening `hour` hours after [`START`]: a gap from hour 10 to hour 29, both of whose
/// ends fall inside the forty bars a `flood` probe buys on.
fn early_gap(hour: i64) -> bool {
    (10..30).contains(&hour)
}

/// The vectorized kernel's stale-rate instants are the CORE's, over one pair with a gap (the core is the reference).
/// The core's probe buys one unit a bar on forty bars (`flood`), each an opening the gate judges at its bar's close.
/// The pair's last close before the gap is at hour 10 and its first after it at hour 31, admitted at the open of the
/// bar closing at hour 32, so by the pair's window (twice its hour) the core denies the openings judged at hours 13
/// to 31 and no other. The kernel's one verb is a target weight, which held over bars would reduce too, so each of
/// the forty decisions is its own run's lone opening from flat, over the same bars and the same pair, its bar length
/// stated: the instants it drops at are the core's, stamp for stamp.
#[test]
fn the_vector_kernel_denies_openings_at_the_cores_instants_across_a_gap_in_its_pair() {
    let tag = "conv-vector";
    let store = store_with_pair(&["BTCJPY"], N, "USDJPY", 1.0, early_gap);
    let text = converted_text(EventsEngine::Core, tag, &["BTCJPY"], "JPY", "USDJPY")
        .replace("mode = \"cross\"", "mode = \"flood\"");
    let core = run_backtest(&probe_profile(&text), store).unwrap_or_else(|e| panic!("{tag}: {e}"));
    let core = stale_drops(&core);
    let span: Vec<i64> = (13..=31).map(|hour| START + hour * HOUR).collect();
    assert_eq!(core, span, "{tag}: the core denies over the gap's span, each at its bar's close");

    // the store's `BTCJPY`, to the bar after the flood's last decision
    let bars = lcg_bars(FLOOD + 2, SEED);
    let ts: Vec<i64> = bars.iter().map(|b| b.timestamp).collect();
    let column = |cells: Vec<f64>| Matrix::new(cells, bars.len(), 1);
    let opens = column(bars.iter().map(|b| b.open).collect());
    let closes = column(bars.iter().map(|b| b.close).collect());
    let zeros = column(vec![0.0; bars.len()]);
    let series = ConversionSeries {
        quote_currency: vike_model::currency_asset("JPY").expect("a currency code"),
        pair: "user:USDJPY:1h".into(),
        leg: AccountPerQuoteLeg::AccountIsBase,
        interval_ms: HOUR,
        bars: Arc::new(pair_bars(N, 1.0, early_gap)),
        symbols: vec!["BTCJPY".to_string()],
        par_where_missing: false,
    };
    let free = Costs {
        commission: Commission::None,
        commission_set: false,
        slippage: None,
        slippage_set: false,
    };
    let kernel: Vec<i64> = (1..=FLOOD)
        .flat_map(|t| {
            let mut weights = vec![f64::NAN; bars.len()];
            weights[t] = 0.5;
            let record = VectorBacktestEngine::run_with_conversions(
                &opens,
                &closes,
                &zeros,
                &zeros,
                &ts,
                &column(weights),
                &free,
                CASH,
                1.0,
                &["BTCJPY".to_string()],
                false,
                std::slice::from_ref(&series),
                HOUR,
                &[],
                &[],
            )
            .expect("no slippage table to refuse");
            stale_drops(&record)
        })
        .collect();
    assert_eq!(kernel, core, "{tag}: the kernel drops where the core denies, stamp for stamp");
}
