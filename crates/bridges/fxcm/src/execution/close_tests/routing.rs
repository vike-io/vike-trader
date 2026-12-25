//! The account's mode and the routing table: which route a reduce-only close, a stop and a plain order take.

use super::*;
use vike_model::Venue;

/// What a late close asks of a netted account (`ExecutionClientActorLateCloses`): the trades of its instrument, long positive.
#[test]
fn net_units_nets_the_trades_of_one_instrument() {
    let trades = [
        trade("1", EURUSD, true, 5000, 1.0),
        trade("2", EURUSD, false, 2000, 2.0),
        trade("3", "USD/JPY", true, 9000, 3.0),
    ];
    assert_eq!(net_units(&trades, EURUSD), 3000.0);
    assert_eq!(net_units(&trades, "GBP/USD"), 0.0, "no trade reads flat");
    let desk = |mode| CloseDesk::new(mode, None, None).nets();
    assert!(desk(PositionMode::OneWay));
    assert!(!desk(PositionMode::Hedge) && !desk(PositionMode::Unknown));
}

/// **A reduce-only close of the mixed-case CFD `USOIL.CFD` finds its facing trades** (audit flag FXCM-1, decision 0290),
/// over the kept rows as the catalog makes them of the measured Offers table: the order's user name sends its row's
/// wire name `USOil` (case kept), which is exactly what the shim reports a trade of that row under, so a hedging
/// account closes the trades by id and a netting account's late close reads the position it holds. It used to send
/// the upper-cased `USOIL`, which no trade's `USOil` matched: the close was refused and the netting position read 0.
#[test]
fn a_mixed_case_cfd_close_finds_its_facing_trades_by_its_row() {
    let wire = crate::instrument::names::wire_name("USOIL.CFD").expect("the kept row");
    assert_eq!(wire, "USOil");
    assert_eq!(crate::instrument::names::wire_name("usoil.cfd"), Ok("USOil".to_string()));
    let book = r#"[
      {"trade_id":"201","instrument":"USOil","buysell":"B","amount":10,"open_time":1.0},
      {"trade_id":"202","instrument":"USOil","buysell":"B","amount":20,"open_time":2.0},
      {"trade_id":"203","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":0.5}
    ]"#;
    // the hedging account: route, then the legs, oldest first, on USOil's trades alone
    let t0 = Instant::now();
    let mut hedged = CloseDesk::new(PositionMode::Hedge, None, None);
    assert_eq!(hedged.route(&wire, MARKET, true, t0), Route::CloseByTrade);
    let mut seen = Vec::new();
    let closed = close_by_trade(
        &wire,
        false,
        25,
        || Ok(book.to_string()),
        |id, amount| {
            seen.push((id.to_string(), amount));
            Ok(placed(id))
        },
        || true,
    )
    .expect("USOil's trades face the sell");
    assert_eq!(seen, vec![("201".to_string(), 10), ("202".to_string(), 15)]);
    assert_eq!(closed.units, 25);
    // the netting account: a late close asks what the position holds
    let trades = parse_open_trades(book).expect("the shim's shape");
    assert!(CloseDesk::new(PositionMode::OneWay, None, None).nets());
    assert_eq!(net_units(&trades, &wire), 30.0);
    assert_eq!(net_units(&trades, "USOIL"), 0.0, "the old upper-cased spelling is no row's");
}

/// **A trade is on the order's instrument when both name its row alike** (FXCM-1, decision 0290): the shim names a CFD's
/// trade `USOil` or `Copper` and a pair's `EUR/USD`, the order sends its kept row's wire name, the same spelling, so a
/// reduce-only close finds the trades facing it and a late close on a netting account reads the position; another
/// case or slash of the name (`USOIL`, `eurusd`) is no row's and reads flat.
#[test]
fn a_trade_is_on_the_orders_instrument_when_both_name_its_row_alike() {
    let trades = [
        trade("1", "USOil", true, 10, 1.0),
        trade("2", "Copper", true, 20, 2.0),
        trade("3", EURUSD, true, 1000, 3.0),
    ];
    for (wire, units) in [("USOil", 10), ("Copper", 20), (EURUSD, 1000)] {
        assert_eq!(net_units(&trades, wire), units as f64, "{wire}");
        let legs = plan_close(&trades, wire, false, units).expect(wire);
        assert_eq!(legs.iter().map(|(_, u)| *u).sum::<i64>(), units, "{wire}");
    }
    for other in ["USOIL", "COPPER", "EURUSD", "eur/usd", "UsOil"] {
        assert_eq!(net_units(&trades, other), 0.0, "{other}");
    }
}

// ---- the account's mode --------------------------------------------------------------------------------------------

#[test]
fn only_a_maintenance_type_of_zero_is_a_netting_account() {
    let mode = |t: &str| {
        position_mode(Some(&format!(
            r#"{{"maintenance_type":"{t}","account_kind":"32","hedge_margin_pct":0.0}}"#
        )))
    };
    assert_eq!(mode("0"), PositionMode::OneWay);
    assert_eq!(mode("1"), PositionMode::Hedge);
    assert_eq!(mode("2"), PositionMode::Hedge);
    // Not read is NOT assumed either way: an old shim, a failed read, a missing or empty value, junk.
    assert_eq!(position_mode(None), PositionMode::Unknown);
    assert_eq!(position_mode(Some("not json")), PositionMode::Unknown);
    assert_eq!(position_mode(Some(r#"{"account_kind":"32"}"#)), PositionMode::Unknown);
    assert_eq!(position_mode(Some(r#"{"maintenance_type":""}"#)), PositionMode::Unknown);
    assert_eq!(position_mode(Some(r#"{"maintenance_type":0}"#)), PositionMode::Unknown);
}

// ---- the routing table -----------------------------------------------------------------------------------------------

#[test]
fn a_netting_account_and_a_plain_order_go_out_exactly_as_before() {
    for mode in [PositionMode::OneWay, PositionMode::Hedge, PositionMode::Unknown] {
        for shape in [MARKET, PRICED, UNPRICED] {
            for gap in [None, Some(&*GAP)] {
                for hold in [None, Some(&*HOLD)] {
                    assert_eq!(
                        route(mode, shape, false, gap, hold, Some(&*EXIT_GAP)),
                        Route::Place,
                        "plain {shape:?}, {mode:?}"
                    );
                }
            }
        }
    }
    for shape in [MARKET, PRICED, UNPRICED] {
        for gap in [None, Some(&*GAP)] {
            assert_eq!(
                route(PositionMode::OneWay, shape, true, gap, Some(&*HOLD), Some(&*EXIT_GAP)),
                Route::Place,
                "a netting account closes with the opposite order, old shim or new, hold or none"
            );
        }
    }
}

#[test]
fn a_reduce_only_market_order_closes_by_trade_unless_the_shim_cannot() {
    for mode in [PositionMode::Hedge, PositionMode::Unknown] {
        assert_eq!(route(mode, MARKET, true, None, None, None), Route::CloseByTrade);
        // The OLD-SHIM answer is a refusal that names the gap, never the order that would lock a pair.
        assert_eq!(route(mode, MARKET, true, Some(&*GAP), None, None), Route::Refuse(GAP.clone()));
        // ...and the gap outranks a hold: the shim is the thing to fix.
        assert_eq!(
            route(mode, MARKET, true, Some(&*GAP), Some(&*HOLD), None),
            Route::Refuse(GAP.clone())
        );
        // A hold refuses a reduce-only MARKET order in its own words.
        assert_eq!(
            route(mode, MARKET, true, None, Some(&*HOLD), None),
            Route::Refuse(HOLD.clone())
        );
    }
}

/// **The capability row's `reduce_only_kinds` is this table's verdict, executed.** For every kind the row accepts, on a
/// HEDGING account with a shim that has both entry points, a reduce-only order (a PRICED limit stands for a bracket's
/// take-profit) routes to a placement, never a refusal, exactly when the row lists the kind. What the table refuses
/// beyond that is a fact about the account (a stop on a netting one) or the moment (a hold), which a per-venue row
/// cannot state and which therefore stays the adapter's, by name.
#[test]
fn the_row_lists_exactly_the_reduce_only_kinds_a_hedging_account_places() {
    let capabilities = vike_venues::capabilities_for(Venue::Fxcm);
    for kind in capabilities.supported_order_kinds.iter() {
        let shape = Shape::of(kind, Some(1.1)).expect("a kind the row accepts has a routing shape");
        let routed = route(PositionMode::Hedge, shape, true, None, None, None);
        assert_eq!(
            !matches!(routed, Route::Refuse(_)),
            capabilities.reduce_only_kinds.contains(kind),
            "fxcm/{kind}: {routed:?}"
        );
    }
}

/// **A reduce-only PRICED limit on a hedging account is the trade's take-profit** (`L`), where it used to be refused: its
/// plain venue form is an entry order, which OPENS a trade when it is hit. An unpriced one rests at a fixed distance from
/// the quote, which can only be an entry, so it stays refused by name; an old shim names its gap. A lost close reply holds
/// MARKET closes only: placing an exit closes nothing.
#[test]
fn a_reduce_only_limit_is_bound_to_a_trade_when_it_names_its_price() {
    for mode in [PositionMode::Hedge, PositionMode::Unknown] {
        for hold in [None, Some(&*HOLD)] {
            assert_eq!(
                route(mode, PRICED, true, Some(&*GAP), hold, None),
                Route::BindExit(ExitKind::Limit),
                "the close gap and a hold are about closes, not about an exit"
            );
        }
        assert_eq!(
            route(mode, PRICED, true, None, None, Some(&*EXIT_GAP)),
            Route::Refuse(EXIT_GAP.clone()),
            "an old shim: a named gap, never the entry order"
        );
        for exit_gap in [None, Some(&*EXIT_GAP)] {
            let Route::Refuse(why) = route(mode, UNPRICED, true, None, None, exit_gap) else {
                panic!("an unpriced reduce-only limit on {mode:?} must be refused");
            };
            assert_eq!(
                why,
                RefusalFxcmOrder::LimitUnpriced { mode: position_mode_words(mode) },
                "the account is named"
            );
        }
    }
}

/// **A stop exists on this venue only as the protective order of a trade.** Reduce-only on a hedging account it is bound;
/// not reduce-only it would be a stop ENTRY, which opens a trade when it is hit; on a netting account there is no
/// per-trade order at all; on an old shim the gap is named. None of them is `Place`.
#[test]
fn a_stop_is_bound_to_a_trade_and_refused_everywhere_it_would_open_one() {
    for mode in [PositionMode::Hedge, PositionMode::Unknown] {
        assert_eq!(
            route(mode, Shape::Stop, true, None, None, None),
            Route::BindExit(ExitKind::Stop)
        );
        assert_eq!(
            route(mode, Shape::Stop, true, Some(&*GAP), Some(&*HOLD), Some(&*EXIT_GAP)),
            Route::Refuse(EXIT_GAP.clone()),
            "the close gap is not the exit gap"
        );
        assert_eq!(
            route(mode, Shape::Stop, true, Some(&*GAP), Some(&*HOLD), None),
            Route::BindExit(ExitKind::Stop),
            "a stop is held by neither the close gap nor a lost close reply"
        );
        let Route::Refuse(why) = route(mode, Shape::Stop, false, None, None, None) else {
            panic!("a stop that is not reduce-only on {mode:?} must be refused");
        };
        assert_eq!(
            why,
            RefusalFxcmOrder::StopNotReduceOnly { mode: position_mode_words(mode) },
            "the account is named"
        );
    }
    for reduce_only in [true, false] {
        for exit_gap in [None, Some(&*EXIT_GAP)] {
            let Route::Refuse(why) =
                route(PositionMode::OneWay, Shape::Stop, reduce_only, None, None, exit_gap)
            else {
                panic!("a stop on a netting account must be refused");
            };
            assert_eq!(why, RefusalFxcmOrder::StopOnNetting);
        }
    }
}

#[test]
fn the_routing_shape_of_an_order_type() {
    assert_eq!(Shape::of(&OrderType::Market, None), Some(Shape::Market));
    assert_eq!(Shape::of(&OrderType::Limit, Some(1.1)), Some(Shape::Limit { priced: true }));
    assert_eq!(Shape::of(&OrderType::Limit, None), Some(Shape::Limit { priced: false }));
    assert_eq!(Shape::of(&OrderType::Stop, None), Some(Shape::Stop));
    for other in [OrderType::StopLimit, OrderType::TakeProfit, OrderType::from_stored("iceberg")] {
        assert_eq!(Shape::of(&other, Some(1.1)), None, "{other}");
    }
}
