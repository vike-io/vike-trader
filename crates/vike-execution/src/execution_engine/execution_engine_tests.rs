use super::*;
use crate::MarkSource;
use crate::bus::EventHandler;
use crate::testing::{EngineBuilder, RecordingClient};
use crate::{Account, BalanceMode};
use vike_model::OrderRequest;
use vike_model::OrderStatus;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::{FillEvent, OrderFilled};
use vike_model::test_support::key;

fn oid(text: &str) -> OrderClientId {
    OrderClientId::new(text)
}

fn engine() -> Engine<RecordingClient> {
    EngineBuilder::default().build()
}

/// The dense valuation walk answers what the lookup walk answers, to the bit: `resolved_equity`, `resolve_equity`
/// and `resolved_own_pnl` read the same with the table filled and while it is stale (a position opened, the
/// positions replaced by others, a cell forgotten, a value admitted), and again once it is refilled.
#[test]
fn the_dense_valuation_walk_answers_what_the_lookup_walk_answers() {
    use vike_marketdata::Symbol;
    use vike_model::events::PositionSide;
    let config = crate::price_board::PriceBoardConfig::default();
    let mut e = engine();
    let venue = e.venue;
    let add = |e: &mut Engine<RecordingClient>, symbol: &str, size: f64, px: f64| {
        let s = Symbol::new(symbol);
        let entry = crate::PositionEntry { size, average_price: 100.0, ..Default::default() };
        e.account
            .positions
            .insert((vike_model::InstrumentKey { venue, symbol: s }, PositionSide::Both), entry);
        e.price_board.set_bar_close(vike_model::InstrumentKey { venue, symbol: s }, px, 1);
    };
    let read = |e: &Engine<RecordingClient>| {
        let run = e.resolved_equity(1_000.0, &config).to_bits();
        let full = e.resolve_equity(1_000.0, &config).equity.to_bits();
        assert_eq!(run, full, "the decision walk and the publish walk agree");
        (run, e.resolved_own_pnl(&config).to_bits())
    };
    for i in 0..12 {
        add(&mut e, &format!("S{i}USDT"), 1.0 + f64::from(i), 101.0 + f64::from(i) * 0.37);
    }
    let by_lookup = read(&e);
    e.sync_valuation_slots();
    assert_eq!(read(&e), by_lookup, "a filled table");
    add(&mut e, "NEWUSDT", -2.0, 49.0);
    let stale = read(&e);
    e.sync_valuation_slots();
    assert_eq!(read(&e), stale, "a position the table had not seen");
    let kept: Vec<_> = e.account.positions.drain(..).collect();
    for (i, ((k, side), entry)) in kept.iter().enumerate() {
        let symbol = Symbol::new(&format!("S{}USDT", 12 - i));
        e.account
            .positions
            .insert((vike_model::InstrumentKey { venue: k.venue, symbol }, *side), *entry);
    }
    let replaced = read(&e);
    e.sync_valuation_slots();
    assert_eq!(read(&e), replaced, "positions replaced by others at the same indices");
    e.price_board.forget(vike_model::InstrumentKey::new(e.venue, "S3USDT"));
    let forgotten = read(&e);
    e.sync_valuation_slots();
    assert_eq!(read(&e), forgotten, "a forgotten cell moved every later one");
    e.account.admit_contract_value("S5USDT", vike_model::ContractValue::linear(10.0));
    let valued = read(&e);
    e.sync_valuation_slots();
    assert_eq!(read(&e), valued, "a value admitted");
    assert_ne!(valued, forgotten, "the admitted value moved the equity");
}

/// **A write that finds or makes its cell syncs the valuation table, and a bar close at its kept index compares
/// nothing** (`Engine::sync_valuation_slots`' list of writers): a bar close and a last price that made their cells
/// leave the table at the key it reads; a close written where the last one was leaves the table as it stood, so a
/// position put into the map behind every door stays unseen until a writer syncs; a tick syncs nothing, even one that
/// made its cell (`Engine::write_tick`, the list's one exception).
#[test]
fn a_write_that_makes_a_cell_syncs_the_valuation_table() {
    use crate::price_board::{BarCloseSlots, TickPrice};
    use vike_model::InstrumentKey;
    use vike_model::events::PositionSide;
    let mut e = engine();
    let venue = e.venue;
    let key_now = |e: &Engine<RecordingClient>| {
        (e.account.positions.len(), e.price_board.slot_key(), e.account.values_epoch())
    };
    let a = InstrumentKey::new(venue, "AUSDT");
    let mut slots = BarCloseSlots::default();
    e.write_bar_close(a, &mut slots, 100.0, 1, 1);
    assert_eq!(e.valuation_key, key_now(&e), "a close that made its cell");
    let entry = crate::PositionEntry { size: 1.0, average_price: 99.0, ..Default::default() };
    e.account.positions.insert((a, PositionSide::Both), entry);
    e.write_bar_close(a, &mut slots, 101.0, 2, 2);
    assert_ne!(e.valuation_key, key_now(&e), "a close at the kept index syncs nothing");
    let mut cell = None;
    let quote = TickPrice::Quote { bid: 9.0, ask: 10.0 };
    e.sync_valuation_slots();
    let before = e.valuation_key;
    e.write_tick(InstrumentKey::new(venue, "BUSDT"), &mut cell, quote, 3, 3);
    assert_eq!(e.valuation_key, before, "a tick that made its cell syncs nothing");
    assert_ne!(e.valuation_key, key_now(&e), "the tick's cell moved the board's key");
    e.write_last_price(InstrumentKey::new(venue, "CUSDT"), 5.0, MarkSource::TradeTick, 4);
    assert_eq!(e.valuation_key, key_now(&e), "a last price that made its cell");
}

/// **The equity walk values a position whose cell holds a fresh bar close alone in line and hands every other one to
/// the whole law** (`Engine::resolved_unrealized`): `resolved_equity` reads what the publish walk (`resolve_equity`, the
/// law for every position) reads, to the bit, with the hand-over at the first position, in the middle, at the last or
/// nowhere: a cell with a quote, a trade or a venue mark, a bar close past a freshness window (with and without the
/// last-known floor), a position with no cell, and a table the positions moved past.
#[test]
fn the_bar_close_walk_hands_every_other_position_to_the_law() {
    use crate::price_board::PriceBoardConfig;
    use vike_marketdata::Symbol;
    use vike_model::events::PositionSide;
    let mut e = engine();
    e.now_ms = 10_000;
    let venue = e.venue;
    let configs = [
        PriceBoardConfig::default(),
        PriceBoardConfig { bar_max_age_ms: Some(2_500), ..PriceBoardConfig::default() },
        PriceBoardConfig {
            bar_max_age_ms: Some(2_500),
            stale_fallback: true,
            ..PriceBoardConfig::default()
        },
    ];
    let read = |e: &Engine<RecordingClient>| -> Vec<u64> {
        configs
            .iter()
            .map(|config| {
                let run = e.resolved_equity(1_000.0, config).to_bits();
                assert_eq!(run, e.resolve_equity(1_000.0, config).equity.to_bits());
                run
            })
            .collect()
    };
    // six positions, long and short, each cell a bar close alone; S0 and S1 closed past the window
    for i in 0..6_u8 {
        let s = Symbol::new(&format!("S{i}USDT"));
        let size = if i % 2 == 0 { 1.5 + f64::from(i) } else { -0.75 - f64::from(i) };
        let entry = crate::PositionEntry {
            size,
            average_price: 100.0 + f64::from(i),
            ..Default::default()
        };
        e.account
            .positions
            .insert((vike_model::InstrumentKey { venue, symbol: s }, PositionSide::Both), entry);
        e.price_board.set_bar_close(
            vike_model::InstrumentKey { venue, symbol: s },
            101.25 + f64::from(i) * 0.37,
            6_000 + i64::from(i) * 1_000,
        );
    }
    e.sync_valuation_slots();
    let all_bar_closes = read(&e);
    assert_ne!(
        all_bar_closes[0], all_bar_closes[1],
        "the window prices the stale closes at nothing"
    );
    assert_ne!(all_bar_closes[1], all_bar_closes[2], "the floor prices them stale");
    // a position last that the table has not seen (no sync), then the same one in the table with no cell: Missing,
    // so the equity stays
    let entry = crate::PositionEntry { size: 2.0, average_price: 50.0, ..Default::default() };
    e.account
        .positions
        .insert((vike_model::InstrumentKey::new(venue, "NOCELLUSDT"), PositionSide::Both), entry);
    assert_eq!(read(&e), all_bar_closes, "a position with no price adds nothing");
    e.sync_valuation_slots();
    assert_eq!(read(&e), all_bar_closes, "nor with its slot");
    // then a venue mark on S5, a quote on the short S3 and a trade on S0: the hand-over moves to the front
    let mut seen = vec![all_bar_closes];
    let v = e.venue;
    e.price_board.set_mark(vike_model::InstrumentKey::new(v, "S5USDT"), 103.0, 9_990);
    seen.push(read(&e));
    e.price_board.set_quote(vike_model::InstrumentKey::new(v, "S3USDT"), 104.5, 104.75, 9_900);
    seen.push(read(&e));
    e.price_board.set_last_trade(vike_model::InstrumentKey::new(v, "S0USDT"), 99.5, 9_950);
    seen.push(read(&e));
    for (k, pair) in seen.windows(2).enumerate() {
        assert_ne!(pair[0][0], pair[1][0], "step {k} moved the equity");
    }
}

/// **The quote walk answers what the law answers, to the bit** (`Engine::resolved_equity`'s positions whose cell holds a
/// quote): long at the bid, short at the ask, a quote past `quote_max_age_ms` (with and without the last-known floor),
/// a venue mark (read, and not read under `use_mark = false`) and a cell holding a quote and a trade, each against the
/// publish walk (`resolve_equity`), which values every position by the whole law.
#[test]
fn the_quote_walk_answers_what_the_law_answers() {
    use crate::price_board::PriceBoardConfig;
    use vike_model::events::PositionSide;
    let mut e = engine();
    e.now_ms = 10_000;
    let configs = [
        PriceBoardConfig::default(),
        PriceBoardConfig { quote_max_age_ms: Some(2_500), ..PriceBoardConfig::default() },
        PriceBoardConfig {
            quote_max_age_ms: Some(2_500),
            stale_fallback: true,
            ..PriceBoardConfig::default()
        },
        PriceBoardConfig { use_mark: false, ..PriceBoardConfig::default() },
    ];
    let read = |e: &Engine<RecordingClient>| -> Vec<u64> {
        configs
            .iter()
            .map(|config| {
                let run = e.resolved_equity(1_000.0, config).to_bits();
                assert_eq!(run, e.resolve_equity(1_000.0, config).equity.to_bits());
                run
            })
            .collect()
    };
    // four positions, long and short, each cell a quote; Q0's quote is past the window
    let v = e.venue;
    for i in 0..4_u8 {
        let s = format!("Q{i}USDT");
        let size = if i % 2 == 0 { 1.5 + f64::from(i) } else { -0.75 - f64::from(i) };
        let entry = crate::PositionEntry {
            size,
            average_price: 100.0 + f64::from(i),
            ..Default::default()
        };
        let key = vike_model::InstrumentKey::new(v, &s);
        e.account.positions.insert((key, PositionSide::Both), entry);
        let bid = 101.25 + f64::from(i) * 0.37;
        e.price_board.set_quote(key, bid, bid + 0.5, 7_000 + i64::from(i) * 1_000);
    }
    e.sync_valuation_slots();
    let quotes = read(&e);
    assert_ne!(quotes[0], quotes[1], "the window prices the stale quote at nothing");
    assert_ne!(quotes[1], quotes[2], "the floor prices it stale");
    // a venue mark on Q3 (read, then dropped by `use_mark = false`) and a trade beside Q2's quote
    e.price_board.set_mark(vike_model::InstrumentKey::new(v, "Q3USDT"), 103.0, 9_990);
    let marked = read(&e);
    assert_ne!(marked[0], quotes[0], "the mark outranks the quote");
    assert_eq!(marked[3], quotes[3], "unless the walk reads no mark");
    e.price_board.set_last_trade(vike_model::InstrumentKey::new(v, "Q2USDT"), 99.5, 9_950);
    assert_eq!(read(&e), marked, "a fresh side quote outranks the trade");
}

/// **The walk's sum of no position and of one is `compensated_sum`'s, bit for bit** (`Engine::resolved_unrealized`
/// answers `+0.0` for none and `0.0 + u` for one, running no sum): for every kind of `u` a position can add, signed
/// zeros, a subnormal, the infinities and a NaN (its bits) included.
#[test]
fn the_sum_of_none_and_of_one_position_is_the_compensated_sum() {
    use vike_math::summation::compensated_sum;
    assert_eq!(compensated_sum([0.0_f64; 0]).to_bits(), 0.0_f64.to_bits(), "no position: +0.0");
    let one = [
        0.0,
        -0.0,
        1.5,
        -2.25,
        1e-310,
        -1e-310,
        f64::MAX,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        -f64::NAN,
    ];
    for u in one {
        assert_eq!(
            (0.0 + u).to_bits(),
            compensated_sum([u]).to_bits(),
            "one position adding {u:e}"
        );
    }
}

/// **The quote walk prices in its call-free loop only a cell whose law IS the plain side quote, and hands the first
/// other one to the whole law** (`Engine::resolved_unrealized_from`, then `Engine::resolved_unrealized_law`):
/// `resolved_equity` reads what the publish walk (`resolve_equity`, the law for every position) reads, to the bit, on
/// a book whose quoted positions sit before, between and after cells the quote does not price: a trade alone, a bar
/// close alone, no cell, then a venue mark beside a fresh quote (the mark is the price unless `use_mark = false`) and a
/// quote past its window (with and without the last-known floor), each hand-over moving the equity.
#[test]
fn the_quote_walk_hands_every_position_a_plain_quote_does_not_price_to_the_law() {
    use crate::price_board::PriceBoardConfig;
    use vike_model::events::PositionSide;
    let mut e = engine();
    e.now_ms = 10_000;
    let configs = [
        PriceBoardConfig::default(),
        PriceBoardConfig { quote_max_age_ms: Some(2_500), ..PriceBoardConfig::default() },
        PriceBoardConfig {
            quote_max_age_ms: Some(2_500),
            stale_fallback: true,
            ..PriceBoardConfig::default()
        },
        PriceBoardConfig { use_mark: false, ..PriceBoardConfig::default() },
    ];
    let read = |e: &Engine<RecordingClient>| -> Vec<u64> {
        configs
            .iter()
            .map(|config| {
                let run = e.resolved_equity(1_000.0, config).to_bits();
                assert_eq!(run, e.resolve_equity(1_000.0, config).equity.to_bits());
                run
            })
            .collect()
    };
    // seven positions, long and short: Q a fresh quote, T a trade alone, B a bar close alone, N no cell
    let v = e.venue;
    let key = |name: &str| vike_model::InstrumentKey::new(v, name);
    let book = ["Q0USDT", "T1USDT", "Q2USDT", "B3USDT", "Q4USDT", "N5USDT", "Q6USDT"];
    for (i, name) in (0_u8..).zip(book) {
        let size = if i % 2 == 0 { 1.5 + f64::from(i) } else { -0.75 - f64::from(i) };
        let entry = crate::PositionEntry {
            size,
            average_price: 100.0 + f64::from(i),
            ..Default::default()
        };
        e.account.positions.insert((key(name), PositionSide::Both), entry);
        let px = 101.25 + f64::from(i) * 0.37;
        match name.as_bytes()[0] {
            b'Q' => e.price_board.set_quote(key(name), px, px + 0.5, 9_000 + i64::from(i) * 100),
            b'T' => e.price_board.set_last_trade(key(name), px, 9_500),
            b'B' => e.price_board.set_bar_close(key(name), px, 9_000),
            _ => false,
        };
    }
    let unsynced = read(&e);
    e.sync_valuation_slots();
    let mixed = read(&e);
    assert_eq!(mixed, unsynced, "the table moves no answer");
    // a venue mark beside Q0's fresh quote: the law prices Q0 at the mark, its quote does not
    e.price_board.set_mark(key("Q0USDT"), 97.0, 9_990);
    let marked = read(&e);
    assert_ne!(marked[0], mixed[0], "the mark, not Q0's bid, is the price");
    assert_eq!(marked[3], mixed[3], "unless the walk reads no mark");
    // Q4's quote past the window (off its average of 104): nothing under the window, the stale quote under the floor
    e.price_board.set_quote(key("Q4USDT"), 105.0, 105.5, 7_000);
    let aged = read(&e);
    assert_ne!(aged[1], marked[1], "the window prices the aged quote at nothing");
    assert_ne!(aged[1], aged[2], "the floor prices it stale");
}

/// **A bar's close through its one door** (`Engine::write_bar_close`, decision 0309 as amended 2026-12-02) writes the
/// board's rung on the bar's time and the account mark the old slot wrote under the bar-close law on the core clock
/// (`by_name`: the write into the account slot by name), the second close at the cell the first kept; and a fresh
/// venue mark keeps the account mark while the board takes the close.
#[test]
fn a_bar_close_through_its_door_writes_what_the_writes_by_name_did() {
    let mut by_door = engine();
    let mut by_name = engine();
    let (venue, symbol) = (by_door.venue, "BTCUSDT");
    let key = vike_model::InstrumentKey::new(venue, symbol);
    let mut slots = crate::price_board::BarCloseSlots::default();
    for (px, ts, now) in [(100.0, 60_000, 61_000), (101.5, 120_000, 121_000)] {
        by_door.write_bar_close(key, &mut slots, px, ts, now);
        by_name.account.set_mark_from(venue, symbol, px, MarkSource::BarClose, now);
        by_name.price_board.set_bar_close(key, px, ts);
        assert!(slots.cell.is_some(), "the door kept the cell");
        assert_eq!(by_door.account_mark(key), Some(px));
        assert_eq!(by_door.account_mark(key), by_name.account.mark_of(key));
        assert_eq!(by_door.account_mark_provenance(key), Some((MarkSource::BarClose, now)));
        assert_eq!(by_door.account_mark_provenance(key), by_name.account.mark_provenance(key));
        for e in [&by_door, &by_name] {
            assert_eq!(e.price_board.cell(key).and_then(|c| c.bar_close), Some((px, ts)));
        }
    }
    by_door.write_venue_mark(key, 99.0, MarkSource::VenueMark, 122_000);
    by_door.write_bar_close(key, &mut slots, 102.0, 180_000, 122_500);
    assert_eq!(by_door.account_mark(key), Some(99.0), "the fresh venue mark owns the account mark");
    let cell = by_door.price_board.cell(key).and_then(|c| c.bar_close);
    assert_eq!(cell, Some((102.0, 180_000)), "the board takes the close in its own rung");
    by_door.write_bar_close(key, &mut slots, 103.0, 240_000, 132_001);
    assert_eq!(by_door.account_mark(key), Some(103.0), "past its window the venue mark yields");
}

/// **The account mark read by kept indices is the lookup's** (`Engine::account_mark_kept`): kept at the first read,
/// read by index after, and still the lookup's answer when a venue mark owns the slot, past its window, for another key
/// read through the same keep, and once a forgotten cell moved the board's layout.
#[test]
fn the_account_mark_read_by_kept_indices_answers_the_lookup() {
    let mut e = engine();
    let venue = e.venue;
    let (a, b) = (
        vike_model::InstrumentKey::new(venue, "AUSDT"),
        vike_model::InstrumentKey::new(venue, "BUSDT"),
    );
    let (mut sa, mut sb) = (
        crate::price_board::BarCloseSlots::default(),
        crate::price_board::BarCloseSlots::default(),
    );
    let kept = std::cell::Cell::new(None);
    assert_eq!(e.account_mark_kept(b, &kept), None, "no price yet");
    assert_eq!(kept.get(), None, "nothing to keep");
    e.write_bar_close(a, &mut sa, 50.0, 60_000, 61_000);
    e.write_bar_close(b, &mut sb, 100.0, 60_000, 61_000);
    assert_eq!(e.account_mark_kept(b, &kept), Some(100.0));
    assert!(kept.get().is_some(), "the first read keeps both indices");
    e.write_bar_close(b, &mut sb, 101.0, 120_000, 121_000);
    assert_eq!(e.account_mark_kept(b, &kept), Some(101.0), "read by index");
    e.write_venue_mark(b, 99.0, MarkSource::VenueMark, 122_000);
    e.write_bar_close(b, &mut sb, 102.0, 180_000, 122_500);
    assert_eq!(e.account_mark_kept(b, &kept), e.account_mark(b), "the venue mark owns it");
    assert_eq!(e.account_mark_kept(b, &kept), Some(99.0));
    e.write_bar_close(b, &mut sb, 103.0, 240_000, 132_001);
    assert_eq!(e.account_mark_kept(b, &kept), Some(103.0), "past its window it yields");
    assert_eq!(e.account_mark_kept(a, &kept), Some(50.0), "another key: looked up and kept");
    assert_eq!(e.account_mark_kept(b, &kept), Some(103.0), "and back");
    e.price_board.forget(a);
    e.account.forget_symbol(a);
    assert_eq!(
        e.account_mark_kept(b, &kept),
        e.account_mark(b),
        "the layout moved under the kept indices"
    );
    assert_eq!(e.account_mark_kept(b, &kept), Some(103.0));
}

/// **The account mark is what the one slot was, write for write** (decision 0309 as amended 2026-12-02): an engine
/// whose bar closes, ticks and last prices live in its board cell (`write_bar_close`, `write_tick`,
/// `write_last_price`) and whose venue marks go through `write_venue_mark` answers, after every step, what an account
/// slot fed every write under `MarkSource`'s law at WRITE answers (`Account::set_mark_from_key`, the oracle): the same
/// keys in the same order and the same prices to the bit (`account_marks`, the journal `Snapshot`'s `marks`), the
/// same mark per key and the same provenance. Over dead prices (zero, negative, NaN, infinite), both venue windows (a
/// streamed and a reconcile mark, and a zero window), a forgotten symbol and a snapshot restore (an old journal's
/// unowned slot), on a clock that runs forward and on one that steps BACK (the provenance's time then is the latest
/// of the writes since the venue mark, so only its source is compared there).
#[test]
fn the_account_mark_over_the_board_answers_what_the_one_slot_answered() {
    use crate::price_board::TickPrice;
    let pxs = [100.0, 101.25, 99.5, 0.0, -1.0, f64::NAN, f64::INFINITY, 102.0];
    for (run, (backward, staleness)) in
        [(false, 10_000), (true, 10_000), (false, 0), (true, 0)].into_iter().enumerate()
    {
        let mut e = engine();
        let venue = e.venue;
        let mut oracle = Account::new(1.0, venue, None, BalanceMode::Delta);
        e.account.set_mark_staleness_ms(staleness);
        oracle.set_mark_staleness_ms(staleness);
        let keys = ["A", "B", "C"].map(|s| vike_model::InstrumentKey::new(venue, s));
        let mut kept = [crate::price_board::BarCloseSlots::default(); 3];
        let mut cells = [None; 3];
        let mut state = 0x2545_F491_4F6C_DD1D_u64 ^ run as u64;
        let mut next = |n: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % n
        };
        let mut now = 1_000_000_i64;
        for step in 0..4_000 {
            let steps: &[i64] = if backward {
                &[0, 1, 5_000, 9_999, 10_000, 10_001, 60_000, 200_000, -3_000, -20_000]
            } else {
                &[0, 1, 5_000, 9_999, 10_000, 10_001, 60_000, 200_000]
            };
            now += steps[next(steps.len() as u64) as usize];
            let k = next(3) as usize;
            let key = keys[k];
            let px = pxs[next(pxs.len() as u64) as usize];
            let ts = now - 500;
            match next(20) {
                0..=2 => {
                    let source = if next(2) == 0 {
                        MarkSource::VenueMark
                    } else {
                        MarkSource::ReconcileMark
                    };
                    e.write_venue_mark(key, px, source, now);
                    oracle.set_mark_from_key(key, px, source, now);
                }
                3..=7 => {
                    e.write_bar_close(key, &mut kept[k], px, ts, now);
                    oracle.set_mark_from_key(key, px, MarkSource::BarClose, now);
                }
                8..=12 => {
                    let ask = pxs[next(pxs.len() as u64) as usize];
                    e.write_tick(key, &mut cells[k], TickPrice::Quote { bid: px, ask }, ts, now);
                    oracle.set_mark_from_key(key, (px + ask) / 2.0, MarkSource::TradeTick, now);
                }
                13..=15 => {
                    e.write_tick(key, &mut cells[k], TickPrice::Trade(px), ts, now);
                    oracle.set_mark_from_key(key, px, MarkSource::TradeTick, now);
                }
                16..=17 => {
                    e.write_last_price(key, px, MarkSource::TradeTick, now);
                    oracle.set_mark_from_key(key, px, MarkSource::TradeTick, now);
                }
                18 => {
                    e.account.forget_symbol(key);
                    e.price_board.forget(key);
                    oracle.forget_symbol(key);
                }
                _ => {
                    let snap = e.snapshot_state();
                    let restored = oracle.snapshot();
                    assert_eq!(
                        format!("{:?}", snap.account.marks),
                        format!("{:?}", restored.marks),
                        "run {run} step {step}: the snapshot's marks"
                    );
                    e = Engine::from_snapshot(&snap, RecordingClient::default())
                        .expect("the snapshot restores");
                    oracle = Account::restore(&restored).expect("the account restores");
                    e.account.set_mark_staleness_ms(staleness);
                    oracle.set_mark_staleness_ms(staleness);
                }
            }
            let got: Vec<_> = e.account_marks().map(|(k, px)| (k, px.to_bits())).collect();
            let want: Vec<_> = oracle.marks_iter().map(|(k, px)| (*k, px.to_bits())).collect();
            assert_eq!(got, want, "run {run} step {step}: the keys, their order and their prices");
            for key in keys {
                let (mark, at) = (e.account_mark(key), e.account_mark_provenance(key));
                assert_eq!(mark.map(f64::to_bits), oracle.mark_of(key).map(f64::to_bits));
                let want = oracle.mark_provenance(key);
                if backward {
                    assert_eq!(at.map(|(s, _)| s), want.map(|(s, _)| s), "run {run} step {step}");
                } else {
                    assert_eq!(at, want, "run {run} step {step}: {key:?}'s provenance");
                }
            }
        }
    }
}

/// **A tick's price through its one door** (`Engine::write_tick`, the bar close's twin) writes the board's quote
/// (last-trade) rung on the tick's time and the account mark the old slot wrote at the quote's mid (a print's price)
/// under the trade-tick law on the core clock (`by_name`), the next tick at the cell the first kept; and a fresh venue
/// mark keeps the account mark while the board takes the quote.
#[test]
fn a_tick_through_its_door_writes_what_the_writes_by_name_did() {
    use crate::price_board::TickPrice;
    let mut by_door = engine();
    let mut by_name = engine();
    let (venue, symbol) = (by_door.venue, "BTCUSDT");
    let key = vike_model::InstrumentKey::new(venue, symbol);
    let mut cell = None;
    let ticks = [
        (TickPrice::Quote { bid: 100.0, ask: 100.5 }, 60_000, 61_000),
        (TickPrice::Trade(100.25), 60_500, 61_200),
        (TickPrice::Quote { bid: 101.0, ask: 101.25 }, 61_000, 61_400),
    ];
    for (price, ts, now) in ticks {
        by_door.write_tick(key, &mut cell, price, ts, now);
        let mid = match price {
            TickPrice::Quote { bid, ask } => {
                by_name.price_board.set_quote(key, bid, ask, ts);
                (bid + ask) / 2.0
            }
            TickPrice::Trade(px) => {
                by_name.price_board.set_last_trade(key, px, ts);
                px
            }
        };
        by_name.account.set_mark_from(venue, symbol, mid, MarkSource::TradeTick, now);
        assert!(cell.is_some(), "the door kept the cell");
        assert_eq!(by_door.account_mark(key), Some(mid));
        assert_eq!(by_door.account_mark(key), by_name.account.mark_of(key));
        assert_eq!(by_door.account_mark_provenance(key), Some((MarkSource::TradeTick, now)));
        let rungs = |e: &Engine<RecordingClient>| {
            e.price_board.cell(key).map(|c| (c.mark, c.bid, c.ask, c.last_trade, c.bar_close))
        };
        assert_eq!(rungs(&by_door), rungs(&by_name), "the same board rungs");
    }
    by_door.write_venue_mark(key, 99.0, MarkSource::VenueMark, 61_500);
    by_door.write_tick(key, &mut cell, TickPrice::Quote { bid: 102.0, ask: 102.5 }, 62_000, 61_600);
    assert_eq!(by_door.account_mark(key), Some(99.0), "the fresh venue mark owns the account mark");
    let quote = by_door.price_board.cell(key).map(|c| (c.bid, c.ask));
    assert_eq!(
        quote,
        Some((Some((102.0, 62_000)), Some((102.5, 62_000)))),
        "the board takes the quote"
    );
}

/// `accepts_symbol_key` (by handle) answers what `accepts_symbol_key` (by text) answers through every writer of the
/// extra symbols: a whole list, one more, a restore from the engine's own snapshot, and a whole list again.
#[test]
fn the_symbol_filter_by_handle_answers_what_the_filter_by_text_answers() {
    fn agree<C: ExecutionClient>(e: &Engine<C>, step: &str) {
        for s in [e.symbol.as_str(), "LEGA", "LEGB", "LEGC", "LEG", ""] {
            let handle = vike_marketdata::Symbol::new(s);
            assert_eq!(
                e.accepts_symbol_key(handle),
                e.accepts_symbol_key(s.into()),
                "{step}: {s:?}"
            );
        }
    }
    let mut e = engine();
    agree(&e, "new");
    e.set_extra_symbols(vec!["LEGA".into(), "LEGB".into()]);
    agree(&e, "a whole list");
    e.push_extra_symbol("LEGC".into());
    agree(&e, "one more");
    let restored = Engine::from_snapshot(&e.snapshot_state(), RecordingClient::default())
        .expect("the snapshot restores");
    agree(&restored, "restored");
    assert_eq!(restored.extra_symbols(), e.extra_symbols(), "the restore keeps the list");
    e.set_extra_symbols(vec!["LEGB".into()]);
    agree(&e, "a shorter list");
}

/// `local_view()` must report the registered order client id, the folded trade_id, and the net position
/// after one submit+fill — the owned read `recon::diff` consumes across the reconcile driver's
/// thread boundary.
#[test]
fn local_view_reports_order_fill_and_position() {
    let mut engine_under_test = engine();
    let mut outbox = EventBusOutbox::default();

    let req = OrderRequest {
        order_client_id: key("c1"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    };
    engine_under_test.submit_order(&req, 1, &mut outbox);
    assert!(
        engine_under_test.registry.contains_key(&key("c1")),
        "submit registers the order client id"
    );

    let fill = FillEvent {
        trade_id: "t1".into(),
        order_client_id: key("c1"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: vike_model::events::PositionSide::Both,
    };
    // Real venue adapters emit both the bare fold lane and the FSM wrap for one fill (see
    // price_board_wiring.rs's comment on the same idiom).
    engine_under_test.on_event(&Event::Fill(fill.clone()), &mut outbox);
    engine_under_test.on_event(
        &Event::OrderFilled(OrderFilled { order_client_id: key("c1"), fill, timestamp: 1 }),
        &mut outbox,
    );

    let owned = engine_under_test.local_view();
    assert_eq!(owned.venue, "sim");
    assert!(owned.orders.contains_key(&key("c1")), "order client id present in orders");
    assert!(owned.seen_trade_ids.contains("t1"), "trade_id present in seen set");
    assert_eq!(
        owned.positions.get(&("BTCUSDT".to_string(), vike_model::events::PositionSide::Both)),
        Some(&1.0),
        "net position folded"
    );

    // as_view borrows the same content back out as a ReconcileLocalView.
    let view = owned.as_view();
    assert_eq!(view.venue, "sim");
    assert!(view.orders.contains_key(&key("c1")));
    assert!(view.seen_trade_ids.contains("t1"));
    assert_eq!(
        view.positions.get(&("BTCUSDT".to_string(), vike_model::events::PositionSide::Both)),
        Some(&1.0)
    );
}

/// The liquidation law's partition at the ADMITTING gate: an Isolated position is backed by
/// its own walled-off wallet, not the shared equity the gate admits against, so it must not
/// inflate the gate's `margin_used` (double-charging a mixed account). The same book with the
/// position CROSS must still be charged: the filter keys on the MODE.
#[test]
fn gate_margin_used_excludes_isolated_positions() {
    use vike_model::MarginMode;
    let mk = |mode: MarginMode| {
        let mut engine = Engine::new(
            Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits {
                initial_margin_requirement: Some(0.1),
                ..RiskLimits::new()
            }),
            RecordingClient::default(),
            Venue::Sim,
            "BTCUSDT",
        );
        engine.share_sessions(vike_model::test_support::table());
        engine.equity_seed = 50.0; // equity 50 (no balance/realized/unreal: avg == mark)
        // an open ETH position that prices 10·100·1·0.1 = 100 margin IF counted
        engine.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT"),
                vike_model::events::PositionSide::Both,
            ),
            crate::account::PositionEntry {
                size: 10.0,
                average_price: 100.0,
                margin_mode: mode,
                isolated_margin: mode.is_isolated().then_some(100.0),
            },
        );
        engine.account.set_mark_from(
            vike_model::Venue::Sim,
            "ETHUSDT",
            100.0,
            MarkSource::VenueMark,
            0,
        );
        // the gate's margin fold is resolver-priced: feed the board's mark slot the same price
        // the write-sites would
        engine.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT"),
            100.0,
            0,
        );
        engine
    };
    let order = OrderRequest {
        order_client_id: key("c1"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    };
    // order margin = 100·1·1·0.1 = 10 vs equity 50.
    // Isolated ETH excluded → margin_used 0 → free 50 ≥ 10 → ADMITTED.
    let mut iso = mk(MarginMode::Isolated);
    let mut outbox = EventBusOutbox::default();
    iso.submit_order(&order, 1, &mut outbox);
    assert_eq!(
        iso.client.submissions.len(),
        1,
        "an isolated position must not consume the shared gate margin"
    );
    // Cross ETH counted → margin_used 100 > equity 50 → free 0 → DENIED.
    let mut cross = mk(MarginMode::Cross);
    let mut outbox = EventBusOutbox::default();
    cross.submit_order(&order, 1, &mut outbox);
    assert!(
        cross.client.submissions.is_empty(),
        "the same book cross-margined must still be charged (filter keys on mode)"
    );
    assert!(
        outbox.0.iter().any(|e| matches!(e, Event::OrderDenied(_))),
        "cross case denies through the normal veto path"
    );
}

fn order_report(
    order_client_id: &str,
    status: OrderStatus,
    filled: f64,
) -> vike_model::OrderStatusReport {
    vike_model::OrderStatusReport {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        venue_order_id: "v7".into(),
        order_client_id: Some(key(order_client_id)),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 2.0,
        filled_qty: filled,
        average_price: if filled > 0.0 { 100.0 } else { 0.0 },
        status,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

/// Whether `outbox` holds an `OrderModifyRejected` that says the order's lifetime is the reason.
fn refused_over_its_lifetime(outbox: &EventBusOutbox) -> bool {
    outbox.0.iter().any(|event| {
        matches!(event, Event::OrderModifyRejected(r)
            if crate::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "").contains("lifetime"))
    })
}

/// **An order rebuilt from a venue report has no lifetime anybody knows** (a report carries none), and the
/// registry's default `gtc` is no knowledge. A venue whose modify sends the lifetime again would change it in silence,
/// so that modify is REFUSED by name with nothing sent; a venue whose modify leaves the lifetime alone takes it as
/// it always did. Unknown venue strings are refused: nobody has read their modify.
#[test]
fn a_modify_of_an_order_rebuilt_from_a_report_is_refused_where_the_venue_resends_its_lifetime() {
    for (venue, sent) in [
        (Venue::Oanda, false),
        (Venue::Ibkr, false),
        (Venue::Hyperliquid, false),
        (Venue::Binance, false),
        (Venue::Deribit, false),
        (Venue::Bybit, true),
        (Venue::Okx, true),
        (Venue::Sim, false),
    ] {
        let mut engine = crate::testing::engine_on(venue, "BTCUSDT", RecordingClient::default());
        assert_eq!(
            engine.reregister_orders(&[order_report("lost", OrderStatus::Accepted, 0.0)]),
            1
        );
        let mut outbox = EventBusOutbox::default();
        engine.modify_order(&oid("lost"), None, Some(99.0), 5, &mut outbox);
        assert_eq!(!engine.client.modifies.is_empty(), sent, "{venue}: {:?}", outbox.0);
        assert_eq!(refused_over_its_lifetime(&outbox), !sent, "{venue}: {:?}", outbox.0);
    }
}

/// A cancel-then-new modify PLACES the order again on every venue, so the unknown lifetime is refused on all of them.
#[test]
fn a_replacement_of_an_order_rebuilt_from_a_report_is_refused_on_every_venue() {
    for venue in [Venue::Oanda, Venue::Bybit] {
        let mut engine = crate::testing::engine_on(venue, "BTCUSDT", RecordingClient::default());
        engine.reregister_orders(&[order_report("lost", OrderStatus::Accepted, 0.0)]);
        let mut outbox = EventBusOutbox::default();
        let plan = engine.plan_replacement(key("lost"), None, Some(99.0), None, 5, &mut outbox);
        assert!(plan.is_none(), "{venue}: {plan:?}");
        assert!(refused_over_its_lifetime(&outbox), "{venue}: {:?}", outbox.0);
    }
}

/// PRESERVE: once the lifetime is known (`vike-core`'s restore clears the flag), and for an order placed through the
/// engine, the modify goes out on the same venue.
#[test]
fn a_modify_of_an_order_whose_lifetime_is_known_is_sent() {
    let mut engine = crate::testing::engine_on(Venue::Oanda, "BTCUSDT", RecordingClient::default());
    engine.reregister_orders(&[order_report("lost", OrderStatus::Accepted, 0.0)]);
    engine.registry.get_mut(&key("lost")).unwrap().lifetime_unknown = false;
    let mut outbox = EventBusOutbox::default();
    engine.modify_order(&oid("lost"), None, Some(99.0), 5, &mut outbox);
    assert_eq!(engine.client.modifies.len(), 1, "{:?}", outbox.0);
    assert!(!refused_over_its_lifetime(&outbox), "{:?}", outbox.0);
}

/// A fill row `id` of `qty`, naming its order by `order_client_id`, or by the venue order id `v7` when `order_client_id` is `None`.
fn fill_row(id: &str, order_client_id: Option<&str>, qty: f64) -> vike_model::FillReport {
    vike_model::FillReport {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        trade_id: vike_model::events::TradeId::new(id).unwrap(),
        venue_order_id: "v7".into(),
        order_client_id: order_client_id.map(key),
        side: 1,
        last_qty: qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Maker,
        timestamp: 5,
    }
}

/// `mark_adopted_fills`' judgement, read off the FSM's dedup set: the rows an adopted report holds are marked, by order client id
/// or by venue order id; another order's are not; and a report that lags its own rows marks none of them, because a
/// fill marked but not in the report would never be counted.
#[test]
fn only_the_fills_inside_an_adopted_report_are_marked() {
    let seen = |report: vike_model::OrderStatusReport, fills: &[vike_model::FillReport]| {
        let mut engine_under_test = engine();
        engine_under_test.mark_adopted_fills(&[report], fills);
        // the account's ledger is empty, so the FSM set is all of its difference
        engine_under_test.snapshot_state().fsm_only_trade_ids
    };
    let held = || order_report("a", OrderStatus::PartiallyFilled, 0.5);
    assert_eq!(seen(held(), &[fill_row("e1", Some("a"), 0.5)]), ["e1"]);
    assert_eq!(seen(held(), &[fill_row("e1", None, 0.2)]), ["e1"], "joined by the venue order id");
    assert!(seen(held(), &[fill_row("e1", Some("b"), 0.2)]).is_empty(), "another order's row");
    assert!(
        seen(held(), &[fill_row("e1", Some("a"), 0.5), fill_row("e2", Some("a"), 0.2)]).is_empty(),
        "the rows exceed the report"
    );
    let no_venue_id = vike_model::OrderStatusReport { venue_order_id: "".into(), ..held() };
    let bare = vike_model::FillReport { venue_order_id: "".into(), ..fill_row("e1", None, 0.2) };
    assert!(seen(no_venue_id, &[bare]).is_empty(), "two empty ids join nothing");
}

/// Order-loss recovery (recon JournalDivergence confirm): `reregister_orders` INSERT-ONLY re-seeds
/// a lost order from its venue report (status/filled/venue_id restored, `created_ms: None` adopted),
/// never clobbers an order client id already present, and skips reports with no order_client_id.
#[test]
fn reregister_orders_reseeds_lost_order_insert_only() {
    let mut engine_under_test = engine();

    // an order local already knows must NOT be clobbered by a re-register.
    let mut outbox = EventBusOutbox::default();
    let req = OrderRequest {
        order_client_id: key("keep"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    engine_under_test.submit_order(&req, 1, &mut outbox);
    let keep_before = engine_under_test.registry.get(&key("keep")).cloned().unwrap();

    // one lost order to recover + one no-order-client-id report (skipped) + the already-known "keep".
    let no_order_client_id = vike_model::OrderStatusReport {
        order_client_id: None,
        ..order_report("x", OrderStatus::Accepted, 0.0)
    };
    let n = engine_under_test.reregister_orders(&[
        order_report("lost", OrderStatus::PartiallyFilled, 0.5),
        no_order_client_id,
        order_report("keep", OrderStatus::Canceled, 0.0), // already known → must be left untouched
    ]);
    assert_eq!(n, 1, "only the genuinely-lost order is re-registered");

    let lost = engine_under_test.registry.get(&key("lost")).expect("lost order re-registered");
    assert_eq!(lost.status, OrderStatus::PartiallyFilled, "status reconstructed from the report");
    assert_eq!(lost.filled_qty, 0.5);
    assert_eq!(lost.average_fill_price, 100.0);
    assert_eq!(lost.venue_order_id.as_ref().map(|v| v.as_str()), Some("v7"));
    assert_eq!(lost.created_ms, None, "adopted order is never swept by the stuck watchdog");

    assert_eq!(
        engine_under_test.registry.get(&key("keep")),
        Some(&keep_before),
        "existing order untouched"
    );
    assert!(
        !engine_under_test.registry.contains_key(&key("x")),
        "a no-order-client-id report is skipped"
    );

    // idempotent: a second pass with the same lost report (now present) re-registers nothing.
    assert_eq!(
        engine_under_test.reregister_orders(&[order_report("lost", OrderStatus::Filled, 2.0)]),
        0
    );
    assert_eq!(
        engine_under_test.registry.get(&key("lost")).unwrap().status,
        OrderStatus::PartiallyFilled,
        "not clobbered"
    );
}

/// A lost STOP re-registered from a report that states its terms rests at its trigger again (and a trailing
/// order with its distance), not at no price: the terms ride `OrderRecord::from_status_report`.
#[test]
fn reregister_orders_rebuilds_a_stop_with_its_trigger() {
    let mut engine_under_test = engine();
    let stop = vike_model::OrderStatusReport {
        side: -1,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(95.0),
        ..order_report("stop", OrderStatus::Accepted, 0.0)
    };
    let trailing = vike_model::OrderStatusReport {
        venue_order_id: "v8".into(),
        order_type: vike_model::OrderType::Trailing,
        trigger_price: Some(110.0),
        trail_percent: Some(1.5),
        ..order_report("trail", OrderStatus::Accepted, 0.0)
    };
    assert_eq!(engine_under_test.reregister_orders(&[stop, trailing]), 2);
    let stop = &engine_under_test.registry.get(&key("stop")).expect("re-registered").request;
    assert_eq!((stop.order_type.clone(), stop.side), (vike_model::OrderType::Stop, -1));
    assert_eq!((stop.price, stop.trigger_price), (None, Some(95.0)), "it rests at its trigger");
    let trail = &engine_under_test.registry.get(&key("trail")).expect("re-registered").request;
    assert_eq!(
        (trail.trigger_price, trail.trail, trail.trail_percent),
        (Some(110.0), None, Some(1.5))
    );
}

#[path = "submit_modify_tests.rs"]
mod submit_modify;

/// What the core moves per order event: `vike_model::OrderEvent`'s size pin is `an_order_event_keeps_its_size` (a
/// cancel's cause one byte, the venue's words on no record; F0 of 2026-12-12: 88 bytes with them).
#[test]
fn an_order_event_out_keeps_its_size() {
    assert_eq!(size_of::<OrderEventOut>(), 72);
}

/// **The count a cancel-first modify awaits is its own cancel's, and is kept past the bound**
/// (`Engine::forget_filled_at_cancel` until `Engine::release_filled_at_cancel`): a count an earlier order under the
/// same id left is forgotten when the modify starts, and the one its cancel states outlives every other count noted
/// meanwhile (the oldest of those goes instead), so a live core and a replay read the same. Released, it is the oldest
/// again. `Engine::final_filled` is the larger of the folded count it is handed and the stated one.
#[test]
fn a_cancel_count_a_modify_awaits_is_its_own_and_kept_past_the_bound() {
    let mut e = engine();
    let old = key("old");
    e.note_filled_at_cancel(old, 2.0);
    e.forget_filled_at_cancel(old);
    assert_eq!(e.filled_at_cancel(&old), None, "the earlier order's count is forgotten");
    e.note_filled_at_cancel(old, 5.0);
    for n in 0..MAX_PENDING_MODIFIES + 3 {
        e.note_filled_at_cancel(key(&format!("c{n}")), 1.0);
    }
    assert_eq!(e.filled_at_cancel(&old), Some(5.0), "awaited: never evicted");
    assert_eq!(e.filled_at_cancel(&key("c0")), None, "the oldest other count went");
    assert_eq!(e.final_filled(&old, 3.0), 5.0, "the stated count over the folded");
    assert_eq!(e.final_filled(&old, 6.0), 6.0, "the folded count over the stated");
    assert_eq!(e.final_filled(&key("never"), 4.0), 4.0, "nothing stated: the folded count");
    e.release_filled_at_cancel(old);
    e.note_filled_at_cancel(key("d0"), 1.0);
    assert_eq!(e.filled_at_cancel(&old), None, "released: the oldest, evicted");
}

/// **A final count is never lowered** (`Engine::note_filled_at_cancel`): the cancel's answer and a reconcile pass's
/// cancelled or expired row may both state one, in either order, and a fill is never undone, so the higher stands.
#[test]
fn a_noted_cancel_count_keeps_the_higher() {
    let mut e = engine();
    let old = key("old");
    e.forget_filled_at_cancel(old);
    e.note_filled_at_cancel(old, 0.5);
    e.note_filled_at_cancel(old, 0.3);
    assert_eq!(e.filled_at_cancel(&old), Some(0.5), "a later lower count changes nothing");
    e.note_filled_at_cancel(old, 0.7);
    assert_eq!(e.filled_at_cancel(&old), Some(0.7), "a higher one stands");
}
