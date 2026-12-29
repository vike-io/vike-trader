use super::*;
use vike_model::Venue;
use vike_model::events::{
    AccountState, CommissionCorrectionEvent, FundingEvent, PositionLiquidated,
};
use vike_order_sessions::test_support::key;

/// `contract_value_of_key` (by handle) answers what the published grid (`contract_value_grid`, by text) holds
/// through the grid's writers: construction, an admission, a par value that removes the row, a forget and a restore.
#[test]
fn a_value_read_by_handle_answers_what_the_published_grid_holds() {
    let mut values = IndexMap::new();
    values.insert("ETHUSD".to_string(), vike_model::ContractValue::inverse(10.0));
    let mut a = Account::new(1.0, Venue::Sim, Some(values), BalanceMode::Delta);
    let agree = |a: &Account, step: &str| {
        for s in ["ETHUSD", "BTCUSD", "SOLUSD", ""] {
            let handle = Symbol::new(s);
            let grid =
                a.contract_value_grid().get(s).copied().unwrap_or(a.contract_value_default());
            assert_eq!(a.contract_value_of_key(handle), grid, "{step}: {s}");
            assert_eq!(a.base_value_of_key(handle), grid, "{step}: base {s}");
        }
    };
    agree(&a, "new");
    a.admit_contract_value("BTCUSD", vike_model::ContractValue::linear(0.01));
    agree(&a, "admitted");
    a.admit_contract_value("BTCUSD", a.contract_value_default());
    agree(&a, "par removes the row");
    let restored = Account::restore(&a.snapshot()).expect("the snapshot restores");
    agree(&restored, "restored");
    a.forget_symbol(InstrumentKey::new(Venue::Sim, "ETHUSD"));
    agree(&a, "forgotten");
}

/// **A values stamp names one state of one account's values, in the whole process**: every writer of the grid or of
/// the fx book's symbols draws a new one, no two accounts share one, and a restore never repeats an older one. That is
/// what lets a holder of `base_value_of_key` (the core's bar-step broker) read it again only when the stamp moved: a
/// stamp seen before answers what it answered then.
#[test]
fn a_values_stamp_moves_with_every_value_writer_and_is_never_repeated() {
    let mut a = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
    let other = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
    let eur = Symbol::new("EURUSD");
    let mut seen = vec![other.values_epoch()];
    let mut fresh = |a: &Account, step: &str| {
        assert!(!seen.contains(&a.values_epoch()), "{step}: a stamp seen before");
        seen.push(a.values_epoch());
    };
    fresh(&a, "new");
    a.admit_contract_value("BTCUSD", vike_model::ContractValue::linear(0.01));
    fresh(&a, "admitted");
    let base = vike_model::ContractValue::linear(100_000.0);
    let eur_code = vike_model::Asset::from_word("EUR").expect("an asset");
    a.declare_quoted("EURUSD".into(), eur_code, base, vike_model::Asset::USD).expect("declared");
    fresh(&a, "declared foreign");
    assert_eq!(a.base_value_of_key(eur), base, "the fx book's base unit");
    let held = a.values_epoch();
    assert_eq!(a.base_value_of_key(eur), base, "an unchanged stamp answers as before");
    assert_eq!(a.values_epoch(), held, "a read draws no stamp");
    let restored = Account::restore(&a.snapshot()).expect("the snapshot restores");
    fresh(&restored, "restored");
    a.forget_symbol(InstrumentKey::new(Venue::Sim, "EURUSD"));
    fresh(&a, "forgotten");
    assert_eq!(a.base_value_of_key(eur), a.contract_value_of_key(eur), "gone from the fx book");
}

#[test]
fn unrealized_at_applies_multiplier_and_side() {
    // multiplier 10 for "BTC", default 1
    let mut mults = IndexMap::new();
    mults.insert("BTC".to_string(), vike_model::ContractValue::linear(10.0));
    let account = Account::new(1.0, Venue::Binance, Some(mults), BalanceMode::Delta);
    // long 2 @ 100, priced at 105 -> (105-100)*2*10 = 100
    assert_eq!(account.unrealized_at_key("BTC".into(), 2.0, 100.0, 105.0), 100.0);
    // short 2 @ 100 (size stored signed, mirroring unrealized_pnl): short valued at 105 ->
    // loss -> (105-100) * (-2) * 10 = -100
    assert_eq!(account.unrealized_at_key("BTC".into(), -2.0, 100.0, 105.0), -100.0);
    // default multiplier (unknown symbol) = 1
    assert_eq!(account.unrealized_at_key("ETH".into(), 1.0, 10.0, 12.0), 2.0);
}

#[test]
fn unrealized_at_matches_unrealized_pnl_when_price_equals_mark() {
    let mut mults = IndexMap::new();
    mults.insert("BTC".to_string(), vike_model::ContractValue::linear(10.0));
    let mut account = Account::new(1.0, Venue::Binance, Some(mults), BalanceMode::Delta);
    let key: PositionKey = (InstrumentKey::new(Venue::Binance, "BTC"), PositionSide::Long);
    account
        .positions
        .insert(key, PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() });
    account.set_mark_from(Venue::Binance, "BTC", 105.0, MarkSource::VenueMark, 0);

    let via_marks = account.unrealized_of_key(&key);
    let pos = account.positions[&key];
    let via_supplied_price =
        account.unrealized_at_key("BTC".into(), pos.size, pos.average_price, 105.0);

    assert_eq!(via_supplied_price, via_marks);
}

// --- margin_in_use_priced (the ONE shared margin fold) -----------------------------------

/// The fold at the account's own marks with a per-symbol rate: the price closure every
/// marks-valued caller passes (`price_of = marks lookup`).
fn at_marks(a: &Account, rate_of: impl Fn(&str) -> Option<f64>) -> f64 {
    a.margin_in_use_priced(
        |(k, _side), _p| a.mark_of(*k),
        |(InstrumentKey { symbol: s, .. }, _side), _p| rate_of(s),
    )
}

/// Two open positions, one with a bespoke multiplier and one flat, plus one unmarked.
fn margin_account() -> Account {
    let mut mults = IndexMap::new();
    mults.insert("ETHUSDT".to_string(), vike_model::ContractValue::linear(10.0)); // multiplier ≠ 1
    let mut a = Account::new(1.0, Venue::Binance, Some(mults), BalanceMode::Delta);
    // BTC: long 2 @ ..., marked 100, mult 1
    a.positions.insert(
        (InstrumentKey::new(Venue::Binance, "BTCUSDT"), PositionSide::Both),
        PositionEntry { size: 2.0, average_price: 90.0, ..Default::default() },
    );
    a.set_mark_from(Venue::Binance, "BTCUSDT", 100.0, MarkSource::VenueMark, 0);
    // ETH: short 3 @ ..., marked 50, mult 10
    a.positions.insert(
        (InstrumentKey::new(Venue::Binance, "ETHUSDT"), PositionSide::Both),
        PositionEntry { size: -3.0, average_price: 55.0, ..Default::default() },
    );
    a.set_mark_from(Venue::Binance, "ETHUSDT", 50.0, MarkSource::VenueMark, 0);
    a
}

#[test]
fn margin_in_use_folds_abs_size_mark_multiplier_rate_in_order() {
    let a = margin_account();
    // flat rate 0.1 over both: BTC 2·100·1·0.1 = 20 ; ETH 3·50·10·0.1 = 150 → 170
    let used = at_marks(&a, |_s| Some(0.1));
    assert_eq!(used.to_bits(), 170.0_f64.to_bits());
    // multiplier IS folded for the mult=10 position (else ETH would be 15, total 35).
    assert_ne!(used, 35.0);
}

#[test]
fn margin_in_use_none_rate_excludes_that_position() {
    let a = margin_account();
    // rate only for BTC; ETH declined → excluded. 2·100·1·0.1 = 20.
    let used = at_marks(&a, |s| if s == "BTCUSDT" { Some(0.1) } else { None });
    assert_eq!(used.to_bits(), 20.0_f64.to_bits());
}

#[test]
fn margin_in_use_skips_flat_and_unmarked() {
    let mut a = margin_account();
    // add a flat position (counts 0) and an unmarked one (unpriceable → 0)
    a.positions.insert(
        (InstrumentKey::new(Venue::Binance, "FLAT"), PositionSide::Both),
        PositionEntry { size: 0.0, average_price: 10.0, ..Default::default() },
    );
    a.set_mark_from(Venue::Binance, "FLAT", 10.0, MarkSource::VenueMark, 0);
    a.positions.insert(
        (InstrumentKey::new(Venue::Binance, "NOMARK"), PositionSide::Both),
        PositionEntry { size: 5.0, average_price: 10.0, ..Default::default() },
    );
    // still 170 — the flat and the unmarked contribute nothing.
    let used = at_marks(&a, |_s| Some(0.1));
    assert_eq!(used.to_bits(), 170.0_f64.to_bits());
}

#[test]
fn margin_in_use_gate_and_snapshot_policies_agree_on_no_override_position() {
    // Reproduce the closed divergence at the Account level: per-symbol margin armed for BTC
    // only (initial_margin_by_symbol={BTCUSDT:0.2}, no global default). ETH has NO override.
    let a = margin_account();
    let mut initial_margin_by_symbol: IndexMap<String, f64> = IndexMap::new();
    initial_margin_by_symbol.insert("BTCUSDT".to_string(), 0.2);
    // initial_margin_for(sym) = initial_margin_by_symbol.get(sym).or(None)  → BTC Some(0.2), ETH None.
    let initial_margin_for = |s: &str| initial_margin_by_symbol.get(s).copied();

    // GATE policy (order on BTC, order im 0.2): no-override ETH falls back to the order im.
    let order_initial_margin = 0.2_f64;
    let gate = at_marks(&a, |s| Some(initial_margin_for(s).unwrap_or(order_initial_margin)));

    // OLD snapshot policy (the BUG): initial_margin_for with no fallback → ETH skipped, understated.
    let old_snapshot = at_marks(&a, initial_margin_for);

    // NEW snapshot policy: fall back to the max armed rate (0.2 here) → ETH now counted.
    let fallback = 0.2_f64;
    let new_snapshot = at_marks(&a, |s| Some(initial_margin_for(s).unwrap_or(fallback)));

    // BTC 2·100·1·0.2 = 40 ; ETH 3·50·10·0.2 = 300.
    assert_eq!(old_snapshot.to_bits(), 40.0_f64.to_bits()); // ETH invisible → understated
    assert_eq!(gate.to_bits(), 340.0_f64.to_bits()); // gate always counted ETH
    assert_eq!(new_snapshot.to_bits(), gate.to_bits()); // divergence closed
}

/// The price pin: `margin_in_use_priced` with a marks-lookup price closure values the fold at the
/// marks (170, as above), and a caller-supplied price re-values the SAME fold at that price.
#[test]
fn margin_in_use_priced_marks_closure_values_at_marks_and_price_generalizes() {
    let a = margin_account();
    let via_priced =
        a.margin_in_use_priced(|(k, _side), _p| a.marks.get(k).copied(), |_k, _p| Some(0.1));
    assert_eq!(via_priced.to_bits(), 170.0_f64.to_bits());
    // a different price basis re-values the fold: BTC 2·90·1·0.1 = 18 ; ETH 3·45·10·0.1 = 135
    let repriced = a.margin_in_use_priced(
        |(InstrumentKey { symbol: s, .. }, _side), _p| {
            Some(if s == "BTCUSDT" { 90.0 } else { 45.0 })
        },
        |_k, _p| Some(0.1),
    );
    assert_eq!(repriced.to_bits(), 153.0_f64.to_bits());
    // None from the price closure is the same unpriceable skip the unmarked position takes
    let btc_only = a.margin_in_use_priced(
        |(InstrumentKey { symbol: s, .. }, _side), _p| (s == "BTCUSDT").then_some(100.0),
        |_k, _p| Some(0.1),
    );
    assert_eq!(btc_only.to_bits(), 20.0_f64.to_bits());
}

// --- net-exposure query helpers ------------------------------------------------------------

#[test]
fn net_quantity_sums_signed_size_per_symbol() {
    let a = margin_account(); // BTC long 2, ETH short 3
    assert_eq!(a.net_qty("BTCUSDT"), 2.0);
    assert_eq!(a.net_qty("ETHUSDT"), -3.0);
    assert_eq!(a.net_qty("NOPE"), 0.0);
}

#[test]
fn net_and_gross_notional_price_signed_and_abs() {
    let a = margin_account();
    let marks = |(k, _side): &PositionKey, _p: &PositionEntry| a.marks.get(k).copied();
    // BTC 2·100·1 = 200 (long, +) ; ETH 3·50·10 = 1500 (short, −) → net −1300
    assert_eq!(a.net_notional_priced(marks).to_bits(), (-1_300.0_f64).to_bits());
    // gross never nets long against short: 200 + 1500 = 1700 (multiplier folded for ETH)
    assert_eq!(a.gross_notional_priced(marks).to_bits(), 1_700.0_f64.to_bits());
}

#[test]
fn notional_skips_flat_and_unpriceable_like_margin() {
    let mut a = margin_account();
    a.positions.insert(
        (InstrumentKey::new(Venue::Binance, "FLAT"), PositionSide::Both),
        PositionEntry { size: 0.0, average_price: 10.0, ..Default::default() },
    );
    // NOMARK has a size but no marks entry → price_of returns None → excluded.
    a.positions.insert(
        (InstrumentKey::new(Venue::Binance, "NOMARK"), PositionSide::Both),
        PositionEntry { size: 5.0, average_price: 10.0, ..Default::default() },
    );
    let marks = |(k, _side): &PositionKey, _p: &PositionEntry| a.marks.get(k).copied();
    // still 1700 / −1300 — the flat and the unpriceable contribute nothing.
    assert_eq!(a.gross_notional_priced(marks).to_bits(), 1_700.0_f64.to_bits());
    assert_eq!(a.net_notional_priced(marks).to_bits(), (-1_300.0_f64).to_bits());
}

/// PIN for `sum_priced`, the one loop the margin, net and gross folds share: a FLAT position is
/// skipped before its price is asked (an infinite price would otherwise poison the sum: `0 · inf` is
/// NaN), the rate is asked only of a position that priced, and the terms are summed in the
/// `positions` insertion order (`1 + 1e16` rounds back to `1e16`, so that order nets to 0 where the
/// reverse nets to 1).
#[test]
fn the_priced_folds_skip_flat_before_pricing_and_sum_in_insertion_order() {
    let mut a = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    for (symbol, size) in [("ONE", 1.0), ("BIG", 1.0), ("NEG", -1.0), ("FLAT", 0.0), ("NOPX", 1.0)]
    {
        a.positions.insert(
            (InstrumentKey::new(Venue::Binance, symbol), PositionSide::Both),
            PositionEntry { size, average_price: 1.0, ..Default::default() },
        );
    }
    let priced = std::cell::Cell::new(0);
    let rated = std::cell::Cell::new(0);
    let price_of = |(InstrumentKey { symbol: s, .. }, _side): &PositionKey, _p: &PositionEntry| {
        priced.set(priced.get() + 1);
        match s.as_str() {
            "ONE" => Some(1.0),
            "BIG" | "NEG" => Some(1e16),
            "FLAT" => Some(f64::INFINITY),
            _ => None,
        }
    };
    let net = a.net_notional_priced(price_of);
    assert_eq!(net.to_bits(), 0.0_f64.to_bits());
    let gross = a.gross_notional_priced(price_of);
    assert_eq!(gross.to_bits(), 2e16_f64.to_bits());
    let used = a.margin_in_use_priced(price_of, |_k, _p| {
        rated.set(rated.get() + 1);
        Some(0.5)
    });
    assert_eq!(used.to_bits(), 1e16_f64.to_bits());
    // each fold priced the four non-flat positions, and the margin fold rated the three that priced
    assert_eq!((priced.get(), rated.get()), (12, 3));
}

/// Past `LINEAR_SCAN_ROWS` rows `position_entry_key` probes the map by `PositionProbe`, which hashes and compares as
/// the key itself: every row is found by its own side and by no other, and a symbol the map lacks is not found.
#[test]
fn the_hashed_position_read_finds_each_row_by_its_key_alone() {
    const SIDES: [PositionSide; 3] = [PositionSide::Both, PositionSide::Long, PositionSide::Short];
    let mut a = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    let rows = LINEAR_SCAN_ROWS + 4;
    let key = |i: usize| InstrumentKey::new(Venue::Binance, &format!("S{i}"));
    for i in 0..rows {
        let size = i as f64 + 1.0;
        a.positions.insert((key(i), SIDES[i % 3]), PositionEntry { size, ..Default::default() });
    }
    for i in 0..rows {
        let found = a.position_entry_key(key(i), SIDES[i % 3]).map(|p| p.size);
        assert_eq!(found, Some(i as f64 + 1.0));
        assert!(a.position_entry_key(key(i), SIDES[(i + 1) % 3]).is_none());
    }
    assert!(a.position_entry_key(key(rows), PositionSide::Both).is_none());
}

/// `Account::position_hot` is a hint, never state: after the map's entries move under it (a removal shifts every later
/// key down one), the read and the fold past `LINEAR_SCAN_ROWS` still find each key's own entry, never the one that
/// now sits at the kept index.
#[test]
fn a_kept_position_index_never_answers_for_another_key() {
    let mut a = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    let rows = LINEAR_SCAN_ROWS + 4;
    let key = |i: usize| InstrumentKey::new(Venue::Binance, &format!("S{i}"));
    let size =
        |a: &Account, i: usize| a.position_entry_key(key(i), PositionSide::Both).map(|p| p.size);
    let value = vike_model::ContractValue::default();
    for i in 0..rows {
        a.fold((key(i), PositionSide::Both), 1, i as f64 + 1.0, 100.0, value);
    }
    // the read keeps row `rows - 2`'s index; a removal ahead of it moves the last row into that index
    assert_eq!(size(&a, rows - 2), Some((rows - 1) as f64));
    a.positions.shift_remove(&(key(0), PositionSide::Both));
    assert_eq!(size(&a, rows - 2), Some((rows - 1) as f64));
    // a second removal moves the last row into the index kept now: the fold of the kept row books its own entry
    a.positions.shift_remove(&(key(1), PositionSide::Both));
    a.fold((key(rows - 2), PositionSide::Both), 1, 1.0, 100.0, value);
    assert_eq!(size(&a, rows - 2), Some(rows as f64));
    assert_eq!(size(&a, rows - 1), Some(rows as f64));
    assert_eq!(size(&a, 0), None);
}

/// `Account::position_indexed` answers each key's own index and entry, whether the kept index holds that key (the
/// fold's) or another (moved under it by a removal), and none for a key the map lacks.
#[test]
fn the_indexed_position_read_answers_its_own_key_wherever_the_kept_index_points() {
    let mut a = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    let key = |i: usize| (InstrumentKey::new(Venue::Binance, &format!("S{i}")), PositionSide::Both);
    let value = vike_model::ContractValue::default();
    for i in 0..4 {
        a.fold(key(i), 1, i as f64 + 1.0, 100.0, value);
    }
    let read = |a: &Account, i: usize| a.position_indexed(&key(i)).map(|(at, p)| (at, p.size));
    // the fold kept row 3's index
    assert_eq!(read(&a, 3), Some((3, 4.0)));
    assert_eq!(read(&a, 1), Some((1, 2.0)));
    // a removal moves row 3 to index 2, and row 2's old index 3 now holds nothing
    a.positions.shift_remove(&key(0));
    assert_eq!(read(&a, 3), Some((2, 4.0)));
    assert_eq!(read(&a, 2), Some((1, 3.0)));
    assert_eq!(read(&a, 0), None);
}

// --- margin_mode carrier -------------------------------------------------------------------

#[test]
fn position_entry_defaults_to_cross_none() {
    let p = PositionEntry::default();
    assert_eq!(p.margin_mode, MarginMode::Cross);
    assert_eq!(p.isolated_margin, None);
    // an explicit two-field construction is Cross/None too (the byte-identity default path).
    let q = PositionEntry { size: 1.0, average_price: 2.0, ..Default::default() };
    assert_eq!(q.margin_mode, MarginMode::Cross);
    assert_eq!(q.isolated_margin, None);
}

/// THE byte-identity proof at the serde level: a Cross/None position serializes to EXACTLY
/// the two-field object it did before this field existed (no `margin_mode`, no
/// `isolated_margin` key). Since `state_hash` is FNV over these canonical JSON bytes, absence
/// of both keys is proof the hash is unchanged for any all-cross account.
#[test]
fn cross_position_serializes_without_the_new_keys() {
    let p = PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() };
    let json = serde_json::to_string(&p).unwrap();
    assert_eq!(json, r#"{"size":2.0,"average_price":100.0}"#);
    assert!(!json.contains("margin_mode") && !json.contains("isolated_margin"));
}

/// A `Cash` position also leaves `isolated_margin` None — but Cash is NOT the skip default, so
/// it DOES serialize its mode (only `Cross` is skipped). Documents the carrier's shape.
#[test]
fn isolated_position_carries_mode_and_wallet_through_serde() {
    let iso = PositionEntry {
        size: 2.0,
        average_price: 100.0,
        margin_mode: MarginMode::Isolated,
        isolated_margin: Some(250.0),
        lot: None,
    };
    let json = serde_json::to_string(&iso).unwrap();
    assert!(json.contains(r#""margin_mode":"Isolated""#), "{json}");
    assert!(json.contains(r#""isolated_margin":250.0"#), "{json}");
    let back: PositionEntry = serde_json::from_str(&json).unwrap();
    assert_eq!(back, iso);

    // Cash carries its mode but no wallet.
    let cash = PositionEntry {
        size: 1.0,
        average_price: 10.0,
        margin_mode: MarginMode::Cash,
        isolated_margin: None,
        lot: None,
    };
    let cjson = serde_json::to_string(&cash).unwrap();
    assert!(cjson.contains(r#""margin_mode":"Cash""#), "{cjson}");
    assert!(!cjson.contains("isolated_margin"), "{cjson}");
    assert_eq!(serde_json::from_str::<PositionEntry>(&cjson).unwrap(), cash);
}

/// Compat pin: an OLD two-field journal/snapshot object (no mode keys) deserializes to
/// Cross/None — `#[serde(default)]` makes the new fields optional on the wire.
#[test]
fn legacy_two_field_json_deserializes_to_cross_none() {
    let p: PositionEntry = serde_json::from_str(r#"{"size":-3.0,"average_price":55.0}"#).unwrap();
    assert_eq!(p, PositionEntry { size: -3.0, average_price: 55.0, ..Default::default() });
    assert_eq!(p.margin_mode, MarginMode::Cross);
    assert_eq!(p.isolated_margin, None);
}

/// The fold (sole position writer) carries an isolated position's mode + wallet forward across
/// a subsequent fill — the mode is not reset to Cross by a fill on an existing isolated pos.
#[test]
fn fold_carries_margin_mode_forward_across_fills() {
    let mut a = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    let key: PositionKey = (InstrumentKey::new(Venue::Binance, "BTCUSDT"), PositionSide::Both);
    // Seed an ISOLATED position directly.
    a.positions.insert(
        key,
        PositionEntry {
            size: 1.0,
            average_price: 100.0,
            margin_mode: MarginMode::Isolated,
            isolated_margin: Some(50.0),
            lot: None,
        },
    );
    // Add to it via the fold (a buy 1 @ 110).
    a.fold(key, 1, 1.0, 110.0, vike_model::ContractValue::default());
    let p = a.positions[&key];
    assert_eq!(p.size, 2.0);
    assert_eq!(p.margin_mode, MarginMode::Isolated, "mode must survive the fill");
    assert_eq!(p.isolated_margin, Some(50.0), "allocated wallet must survive the fill");
}

/// A cross (default) position folded through a fill stays Cross/None — byte-identical carrier.
#[test]
fn fold_keeps_cross_positions_cross() {
    let mut a = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    let key: PositionKey = (InstrumentKey::new(Venue::Binance, "BTCUSDT"), PositionSide::Both);
    a.fold(key, 1, 1.0, 100.0, vike_model::ContractValue::default());
    a.fold(key, 1, 1.0, 120.0, vike_model::ContractValue::default());
    let p = a.positions[&key];
    assert_eq!(p.margin_mode, MarginMode::Cross);
    assert_eq!(p.isolated_margin, None);
}

// --- restore_folded and the balance mode ------------------------------------------------

/// A journaled `Authoritative` account (venue wallet 5000) holding 2 BTCUSDT @ 100.
fn authoritative_snapshot() -> crate::engine_snapshot::EngineSnapshotAccount {
    let mut src = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    src.positions.insert(
        (InstrumentKey::new(Venue::Binance, "BTCUSDT"), PositionSide::Both),
        PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
    );
    src.apply_account_state(
        &AccountState {
            venue: Venue::Binance,
            balances: vec![(vike_model::Asset::USDT, 5000.0)],
            timestamp: 0,
            route_key: None,
        },
        vike_model::Asset::USDT,
    );
    assert_eq!(src.balance_mode, BalanceMode::Authoritative, "precondition");
    src.snapshot()
}

/// The boot restore writes the snapshot's ABSOLUTE balance onto a mount-built (`Delta`) account; the
/// mode that makes it absolute must come with it, or `equity_all` adds the configured seed to a number
/// that already is the whole wallet (measured on the CI box: OANDA 100999.99 for a 99999.99 wallet).
#[test]
fn restore_folded_brings_an_authoritative_mode_back_with_its_absolute_balance() {
    let snap = authoritative_snapshot();
    let mut live = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    live.marks.insert(InstrumentKey::new(Venue::Binance, "BTCUSDT"), 105.0);
    live.restore_folded(&snap);

    assert_eq!(live.balance_mode, BalanceMode::Authoritative);
    assert_eq!(live.balance, 5000.0);
    assert_eq!(live.realized_pnl_at_balance_sync, None, "the first reconcile pass still re-adopts");
    // balance + (105 - 100) * 2: the 1000 seed is NOT in it
    assert_eq!(live.equity_all(1000.0), 5010.0);
}

/// The control: a `Delta` snapshot restores into `Delta` (seed + balance + realized + unrealized), and a
/// restore never DOWNGRADES a mount that is already `Authoritative`.
#[test]
fn restore_folded_leaves_a_delta_snapshot_in_delta_and_never_downgrades() {
    let mut src = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    src.positions.insert(
        (InstrumentKey::new(Venue::Binance, "BTCUSDT"), PositionSide::Both),
        PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
    );
    src.balance = -3.0;
    src.realized_pnl = 12.0;
    let snap = src.snapshot();

    let mut live = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    live.marks.insert(InstrumentKey::new(Venue::Binance, "BTCUSDT"), 105.0);
    live.restore_folded(&snap);
    assert_eq!(live.balance_mode, BalanceMode::Delta);
    assert_eq!(live.equity_all(1000.0), 1000.0 - 3.0 + 12.0 + 10.0);

    let mut auth = Account::new(1.0, Venue::Binance, None, BalanceMode::Authoritative);
    auth.restore_folded(&snap);
    assert_eq!(auth.balance_mode, BalanceMode::Authoritative);
}

/// **A commission, a funding and a forced close stated in a LONG asset word book exactly what the same amounts with no
/// asset stated book** (what such a word read as before it was held: `Asset::from_word` answered `None` past seven
/// bytes), and what a short code no dollar label names books, on a single-currency ledger, the one every venue that
/// can send such a code runs; the word is now ATTRIBUTED (`commissions_by_asset`), carried through a snapshot and said once per
/// `(venue, word)`. The only test in this binary that books a long word, so the process-wide said-set is exact here.
#[test]
fn a_long_asset_word_books_as_an_unstated_one_and_is_attributed_and_said_once() {
    use vike_model::events::TradeId;
    const LONG: &str = "1000SATS";
    let book = |venue: Venue, asset: Option<vike_model::Asset>| {
        let mut a = Account::new(100.0, venue, None, BalanceMode::Delta);
        let fill = |id: &str, side: i32, qty: f64| FillEvent {
            trade_id: TradeId::new(id).expect("test ids are non-empty"),
            order_client_id: key("c1"),
            venue,
            symbol: "1000SATSUSDT".into(),
            side,
            last_qty: qty,
            last_price: 0.25,
            commission: 0.125,
            commission_asset: asset,
            liquidity_side: "taker".into(),
            timestamp: 1,
            mark_price: None,
            position_side: PositionSide::Both,
        };
        assert!(a.apply_fill(&fill("t1", 1, 40.0)).applied());
        let correction = CommissionCorrectionEvent {
            trade_id: TradeId::new("t1").expect("test ids are non-empty"),
            order_client_id: key("c1"),
            venue,
            symbol: "1000SATSUSDT".into(),
            last_price: 0.25,
            extra_commission: 0.0625,
            commission_asset: asset,
            timestamp: 2,
        };
        assert!(matches!(
            a.apply_commission_correction(&correction),
            CommissionFold::Applied { .. }
        ));
        a.apply_funding(&FundingEvent {
            venue,
            symbol: "1000SATSUSDT".into(),
            position_side: PositionSide::Both,
            funding_rate: 0.0001,
            amount: -0.5,
            mark_price: None,
            timestamp: 3,
            route_key: None,
            currency: asset,
        });
        a.apply_liquidation(&PositionLiquidated {
            venue,
            symbol: "1000SATSUSDT".into(),
            position_side: PositionSide::Both,
            qty: 10.0,
            liquidation_price: 0.2,
            fee: 0.03125,
            timestamp: 4,
            trade_id: Some("liq-1".into()),
            route_key: None,
            fee_currency: asset,
        });
        a
    };
    let money = |a: &Account| {
        [a.balance, a.commissions_paid, a.funding_paid, a.realized_pnl].map(f64::to_bits)
    };
    let long = vike_model::Asset::from_word(LONG).expect("a long word is held");
    assert!(long.is_long() && long.word() == LONG);
    assert!(vike_model::Asset::long_words_held() >= 1, "the node's frame counts it");
    let said = |venue: Venue| {
        let said = LONG_ASSETS_SAID.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        said.iter().filter(|held| **held == (venue, long)).count()
    };

    let unstated = book(Venue::Binance, None);
    let short = book(Venue::Binance, vike_model::Asset::from_word("BNB"));
    assert_eq!(said(Venue::Binance), 0, "nothing long, nothing said");
    let in_long = book(Venue::Binance, Some(long));
    assert_eq!(money(&in_long), money(&unstated), "booked as an unstated asset books");
    assert_eq!(money(&in_long), money(&short), "booked as a short non-dollar code books");
    assert_eq!(
        in_long
            .commissions_by_asset
            .iter()
            .map(|(asset, commission)| (asset.word(), *commission))
            .collect::<Vec<_>>(),
        [(LONG, 0.125 + 0.0625 + 0.03125)],
        "the fill's commission, its correction and the forced close's commission, attributed to the word"
    );
    assert!(unstated.commissions_by_asset.is_empty(), "an unstated asset is attributed to nothing");
    // A fill, a correction, a funding and a forced close: one line.
    assert_eq!(said(Venue::Binance), 1, "said once for the venue and the word");

    let again = book(Venue::Binance, Some(long));
    assert_eq!(money(&again), money(&unstated));
    assert_eq!(said(Venue::Binance), 1, "another ledger of the venue: not said again");
    let other_venue = book(Venue::Bybit, Some(long));
    assert_eq!(said(Venue::Bybit), 1, "said once for a new venue");
    assert_eq!(money(&other_venue), money(&book(Venue::Bybit, None)));

    // The snapshot writes the word; a restore holds it again, attributed.
    let snap = in_long.snapshot();
    let text = serde_json::to_string(&snap).expect("serializes");
    assert!(text.contains(&format!("[\"{LONG}\",")), "the tally row is the word: {text}");
    let restored =
        Account::restore(&serde_json::from_str(&text).expect("reads")).expect("restores");
    assert_eq!(restored.commissions_by_asset, in_long.commissions_by_asset);
    assert_eq!(said(Venue::Binance), 1);
}

/// A snapshot row's venue is TYPED (journal format 41's step): a foreign row keeps its venue through the restore, as its
/// word key did, and a word this build does not know refuses the snapshot where it is READ, naming it, so neither
/// `restore` nor `restore_folded` ever sees one (never keyed under another venue).
#[test]
fn a_snapshot_rows_venue_word_is_read_into_its_key_at_the_restore() {
    let mut src = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
    for venue in [Venue::Sim, Venue::Binance] {
        src.positions.insert(
            (InstrumentKey::new(venue, "BTCUSDT"), PositionSide::Both),
            PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
        );
    }
    src.set_mark_from(Venue::Binance, "BTCUSDT", 101.0, MarkSource::VenueMark, 0);
    let snap = src.snapshot();
    let restored = Account::restore(&snap).expect("restores");
    assert_eq!(
        restored.positions.keys().copied().collect::<Vec<_>>(),
        src.positions.keys().copied().collect::<Vec<_>>()
    );
    assert_eq!(restored.mark_of(InstrumentKey::new(Venue::Binance, "BTCUSDT")), Some(101.0));

    let mut unknown = serde_json::to_value(&snap).expect("written");
    unknown["positions"][1][0][0] = serde_json::json!("nosuchvenue");
    let refused = serde_json::from_value::<crate::engine_snapshot::EngineSnapshotAccount>(unknown)
        .expect_err("an unknown word refuses the snapshot");
    assert!(refused.to_string().contains("nosuchvenue"), "{refused}");
}
