//! An engine that admitted symbols (decision 0173): the rows `build` publishes and the byte-identical text.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- an engine that admitted symbols (decision 0173): the rows `build` publishes ----

/// binance/BTC plus `n` admitted symbols, each holding a position (every third one short, every
/// fifth one also holding the opposite leg), with account marks on the even ones and a different
/// price-board rung per symbol so every `mark_source` shows up. Admitted through the engine's own
/// `admit_symbol`, the body of `Command::AdmitSymbol`.
fn engine_with_admitted_symbols(
    n: usize,
    limits: RiskLimits,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_with_limits(limits);
    hold(&mut e, "BTC", PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() });
    e.account.set_mark_from(vike_model::Venue::Binance, "BTC", 101.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        101.0,
        0,
    );
    for i in 0..n {
        let symbol = format!("ADM{i}USDT");
        let admission = vike_execution::SymbolAdmission {
            route_key: vike_execution::testing::account_key("binance"),
            symbol: symbol.clone(),
            grid: vike_model::SymbolGrid {
                tick_size: Some(0.01),
                lot_size: Some(0.001),
                ..Default::default()
            },
            contract_value: None,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: None,
            quote_rate: None,
            rate_as_of_ms: None,
            initial_margin_requirement: None,
            release: false,
            margin_mode: None,
        };
        assert_eq!(e.admit_symbol(&admission), vike_execution::AdmitOutcome::Admitted);
        let sign = if i % 3 == 0 { -1.0 } else { 1.0 };
        hold(
            &mut e,
            &symbol,
            PositionEntry {
                size: sign * (1.0 + i as f64),
                average_price: 50.0 + i as f64,
                ..Default::default()
            },
        );
        if i % 5 == 0 {
            e.account.positions.insert(
                (
                    vike_model::InstrumentKey::new(vike_model::Venue::Binance, symbol.as_str()),
                    PositionSide::Short,
                ),
                PositionEntry { size: -0.5, average_price: 60.0, ..Default::default() },
            );
        }
        if i % 2 == 0 {
            e.account.set_mark_from(
                vike_model::Venue::Binance,
                &symbol,
                55.0 + i as f64,
                MarkSource::VenueMark,
                0,
            );
        }
        match i % 4 {
            0 => e.price_board.set_mark(
                vike_model::InstrumentKey::new(vike_model::Venue::Binance, &symbol),
                55.0 + i as f64,
                0,
            ),
            1 => e.price_board.set_quote(
                vike_model::InstrumentKey::new(vike_model::Venue::Binance, &symbol),
                54.0 + i as f64,
                56.0 + i as f64,
                0,
            ),
            2 => e.price_board.set_last_trade(
                vike_model::InstrumentKey::new(vike_model::Venue::Binance, &symbol),
                52.0 + i as f64,
                0,
            ),
            _ => false, // no price at all: counted in `missing_prices`
        };
    }
    e
}

/// The rows `build` publishes for an engine that admitted 0, 1 and 16 symbols are the account's
/// own: one `PositionView` per position in insertion order and one mark per mark slot, naming the
/// venue and the symbol the account's interned keys spell (compared as `Symbol::to_string` renders them),
/// with the unrealized figure and its source the resolver gave. The
/// gate-off and armed cases both run, because the armed one prices every leg again for its badge: there
/// every leg's leverage and cross liquidation estimate are recomputed here at the price the position is
/// valued at (`Engine::resolved_position_price`: a long at the bid, a short at the ask, owner 2026-11-15),
/// never the account slot's mark.
#[test]
fn admitted_symbols_publish_the_rows_the_account_holds() {
    for n in [0, 1, 16] {
        for limits in [RiskLimits::new(), armed(0.25)] {
            let is_armed = limits.initial_margin_requirement.is_some();
            let e = engine_with_admitted_symbols(n, limits);
            let mm = 0.5;
            let snap = build_at_mm(&e, 1_000.0, mm);
            let config = PriceBoardConfig::default();
            let re = e.resolve_equity(1_000.0, &config);
            let ctx = format!("{n} admitted, armed={is_armed}");

            assert_eq!(snap.positions.len(), e.account.positions.len(), "{ctx}");
            assert_eq!(snap.portfolio.venues[0].positions, snap.positions, "{ctx}: the mirror");
            let listed = &snap.portfolio.venues[0].extra_symbols;
            assert_eq!(listed.as_slice(), e.extra_symbols(), "{ctx}");
            let again = build_at_mm(&e, 1_000.0, mm);
            let shared = listed.is_shared_with(&again.portfolio.venues[0].extra_symbols);
            assert_eq!(shared, n > 0, "{ctx}: two publishes share the symbols while there are any");

            // The cross pool, accumulated in the order `margin_figures` walks the legs.
            let mut cross_total = 0.0;
            for ((k, _), p) in &e.account.positions {
                if p.size != 0.0
                    && let Some(mark) = e.resolved_position_price(*k, p.size, &config)
                {
                    cross_total +=
                        e.account.contract_value_of_key(k.symbol).gross_notional(p.size, mark);
                }
            }
            for (i, (((k, side), p), rp)) in
                e.account.positions.iter().zip(&re.per_position).enumerate()
            {
                let s = k.symbol.as_str();
                let row = &snap.positions[i];
                assert_eq!(row.venue, k.venue.word(), "{ctx}: leg {i}");
                assert_eq!(row.symbol, s.to_string(), "{ctx}: leg {i}");
                assert_eq!(row.position_side, *side, "{ctx}: leg {i}");
                assert_eq!(row.size.to_bits(), p.size.to_bits(), "{ctx}: leg {i}");
                assert_eq!(
                    row.average_price.to_bits(),
                    p.average_price.to_bits(),
                    "{ctx}: leg {i}"
                );
                assert_eq!(row.unrealized.to_bits(), rp.unrealized.to_bits(), "{ctx}: leg {i}");
                assert_eq!(row.mark_source, rp.mark_source, "{ctx}: leg {i}");
                let (want_leverage, want_liquidation): (f64, f64) =
                    match (is_armed, e.resolved_position_price(*k, p.size, &config)) {
                        (true, Some(mark)) => {
                            let own = e
                                .account
                                .contract_value_of_key(s.into())
                                .gross_notional(p.size, mark);
                            (
                                4.0,
                                vike_model::ContractValue::linear(1.0).cross_liquidation_price(
                                    re.equity,
                                    p.size,
                                    mark,
                                    cross_total - own,
                                    mm,
                                ),
                            )
                        }
                        (true, None) => (4.0, 0.0),
                        (false, _) => (0.0, 0.0),
                    };
                assert_eq!(
                    row.leverage.to_bits(),
                    want_leverage.to_bits(),
                    "{ctx}: leg {i} leverage"
                );
                assert_eq!(
                    row.liquidation_price.to_bits(),
                    want_liquidation.to_bits(),
                    "{ctx}: leg {i} liq"
                );
            }

            let want_marks: Vec<(String, String, f64)> = e
                .account_marks()
                .map(|(k, px)| (k.venue.word().to_string(), k.symbol.to_string(), px))
                .collect();
            let got_marks: Vec<(String, String, f64)> =
                snap.marks.iter().map(|(v, s, px)| (v.to_string(), s.to_string(), *px)).collect();
            assert_eq!(got_marks, want_marks, "{ctx}: the marks");
            assert_eq!(snap.marks.len(), 1 + n.div_ceil(2), "{ctx}: BTC plus the even symbols");
        }
    }
}

/// FNV-1a over the `Debug` text of everything `build` publishes about positions, marks, venue
/// blocks and orders, for an engine that admitted `n` symbols: the bytes a reader formatting a
/// snapshot sees.
fn published_text_hash(n: usize, armed_gate: bool) -> (u64, usize) {
    let limits = if armed_gate { armed(0.25) } else { RiskLimits::new() };
    let e = engine_with_admitted_symbols(n, limits);
    let snap = build_at_mm(&e, 1_000.0, 0.5);
    let dump = format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
        snap.positions, snap.marks, snap.portfolio, snap.orders, snap.balance
    );
    // `VenueBlock::admits_symbols` (the capability gate) is a field the string builder never had; it is
    // `false` for every engine here (no fail-closed flag), so cutting it keeps the pins about the rest.
    let dump = dump.replace(", admits_symbols: false", "");
    // ...and so are `VenueBlock::quote_rates` / `quote_rates_in`, the conversion-rate table: EMPTY for
    // an engine with no symbol quoted in a foreign currency (every engine here), so cutting the two
    // empty fields keeps the pins proving that such an engine publishes what it always did.
    let dump = dump.replace(", quote_rates: [], quote_rates_in: \"\"", "");
    // ...and `VenueBlock::ledger_currency`, the currency group: EMPTY (the dollar group) for every engine here.
    let dump = dump.replace(", ledger_currency: \"\"", "");
    // ...and `VenueBlock::currency_assumed` (the ledger currency is only an assumed USD): `false` for every engine
    // here, none was told an assumption.
    let dump = dump.replace(", currency_assumed: false", "");
    // ...and `Portfolio::primary_currency_stated`, the primary group an OBSERVER is told: `None` on every
    // portfolio the core builds itself (its first block is the primary's).
    let dump = dump.replace(", primary_ccy_stated: None", "");
    // ...and `Portfolio::group_curves`, the other currency groups' curves: EMPTY on a node of one currency,
    // and `snapshot::build` leaves it empty (the publish site fills it for a node of several).
    let dump = dump.replace(", group_curves: []", "");
    // ...and the three health counters: refused colliding fills and the foreign-currency ledger's two.
    // All three read `0` for every engine here.
    let dump = dump.replace(
        ", colliding_fills_refused: 0, commissions_unconverted: 0, commissions_at_stale_rate: 0",
        "",
    );
    // ...and the order client id's account code and shape (decision 0270): not said for every engine here.
    let dump = dump.replace(", account_code: None, order_client_id_shape: None", "");
    // ...and `VenueBlock::trading_status` (decision 0305): `build` leaves it unsaid, the publish site fills it.
    let dump = dump.replace(", trading_status: None", "");
    // ...and `Portfolio::unreadable_accounts`, the keys an OBSERVER could not read: EMPTY on every portfolio the
    // core builds itself (its keys are typed).
    let dump = dump.replace(", unreadable_accounts: []", "");
    // ...and `PositionView::lot`, the lot the gate holds a position to (decision 0346): no engine here holds one.
    let dump = dump.replace(", lot: None", "");
    let mut h = vike_utility::fnv::Fnv1a64::new();
    h.write(dump.as_bytes());
    (h.finish(), dump.len())
}

/// The published snapshot is byte-identical to the one the builder made when positions and marks
/// carried `String`s and the extra symbols were a `Vec<String>`: the hashes below were taken from
/// that build (the parent of the commit that introduced `Interned` and `SymbolList`) over this very
/// scenario, and `Debug` is what a reader formatting a snapshot sees. A change that moves one is a
/// change of what the core publishes, not of how it is held.
#[test]
fn the_published_text_is_what_the_string_builder_published() {
    // RE-PINNED 2026-11-13 for the owner's phase-4 rename (P4.5c): the published text spells the key
    // words out (the same values; the lengths grew by exactly the longer names). The old values are in git.
    // Re-pinned again 2026-11-14 on the package tree (P4.5b's words beside P4.5c's): 31 bytes longer in every row.
    // Re-pinned 2026-11-15, the (16, armed) row ONLY, for the owner's ruling that a position is valued at the price it
    // can be closed at: the liquidation badge reads `Engine::resolved_position_price` (a long at the bid, a short at
    // the ask), no longer the account slot, so the legs this scenario prices by a quote or a trade and not by an
    // account mark gained or moved their badge. `admitted_symbols_publish_the_rows_the_account_holds` recomputes
    // every one of those badges from the resolver; the other five rows did not move.
    // Re-pinned 2026-11-28 for the typed account key, every row by exactly 17 bytes: the block gained
    // `VenueBlock::stand_in` (`, stand_in: false`, the placeholder fact the key's `#stopped` text carried before),
    // and its typed `route_key` prints as the quoted word its `String` did.
    // Re-pinned 2026-12-23 for the owner's commission names, every row by exactly 21 bytes: the account's charge
    // fields print in their «commission» names (the same values).
    // Re-pinned 2026-12-27 for the per-owner closing law's readings (door PR 1): each position prints
    // `shares: []`, each order and held row its `reduce_only` and `mount` (the same values).
    let pinned: [(usize, bool, u64, usize); 6] = [
        (0, false, 0x6f98_e0ac_2e4a_ded4, 1269),
        (0, true, 0x866f_cd5b_cf71_009e, 1286),
        (1, false, 0x6541_c1fd_40e1_8869, 2291),
        (1, true, 0xf7ca_8e4f_40d5_5532, 2325),
        (16, false, 0x1560_70ac_f635_f8fc, 11545),
        (16, true, 0x802b_3f0b_f3d6_534a, 11633),
    ];
    // Every row is measured before the verdict, so a move names all six at once.
    let moved: Vec<String> = pinned
        .iter()
        .filter_map(|&(n, armed_gate, hash, len)| {
            let got = published_text_hash(n, armed_gate);
            (got != (hash, len)).then(|| {
                format!(
                    "{n} admitted, armed={armed_gate}: {:#x}, {} (want {hash:#x}, {len})",
                    got.0, got.1
                )
            })
        })
        .collect();
    assert!(moved.is_empty(), "{} of 6 rows moved:\n{}", moved.len(), moved.join("\n"));
}
