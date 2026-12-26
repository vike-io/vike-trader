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
//!   fills them).
//!
//! A pair whose rate jumps past the core account's cap refuses the run (`crate::run::core_route::knobs`'s tests hold
//! it through a profile).

use super::*;

/// Hours each run reads: enough for every probe to fill and close several times.
const N: usize = 2_000;

/// Whether the pair has no bar opening `hour` hours after [`START`] (a Wednesday's midnight): its weekend, Friday 22:00
/// to Sunday 22:00.
fn weekend(hour: i64) -> bool {
    (70..118).contains(&hour.rem_euclid(168))
}

fn every_hour(_: i64) -> bool {
    false
}

/// Hourly bars of each of `traded` from [`START`] (`hourly_store`'s, seed for seed), and the pair `pair` from a day
/// before the run, each price times `scale`, the bars opening at an hour `missing` names left out: each to the bar that
/// opens at the window's end instant (`START` plus `n` hours), which a pair must cover, so a pair that is also traded
/// holds as many bars in the window as every other slot.
fn store_with_pair(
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
    let bars: Vec<Bar> = lcg_bars(n + 25, SEED ^ 0x5eed)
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
        .collect();
    store.append_bars(VENUE, pair, HOURLY, &bars, None).expect("the double stores bars");
    Arc::new(store)
}

/// The probe on `symbols` in `cross` mode on `word`, its account booking `quote` through `pair` (hourly, on the
/// probe's venue), over `store`, a pair's weekend no hole to the data plan (`data.max_gap`).
fn converted_run(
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
