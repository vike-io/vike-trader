//! deribit and bybit: a symbol of another contract kind, money model, settle coin or expiry is refused by name.

use super::*;

/// [`submit`] of `qty` (a lot of 10 dollars, of 1,000 contracts, ... is more than one).
fn submit_quantity(venue: &str, symbol: &str, qty: f64) -> CommandWire {
    let CommandWire::Submit(mut req) = submit(venue, symbol, None) else { unreachable!() };
    req.qty = qty;
    CommandWire::Submit(req)
}

/// **deribit admits a perpetual of the engine's own money model**, by its user name and on
/// its own grid: an INVERSE engine takes another inverse instrument of its coin (the admission carries the
/// inverse contract value), a LINEAR one another linear perpetual (the default value).
#[test]
fn deribit_admits_a_perpetual_of_the_engines_money_model() {
    let facts = Table::eth();
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("deribit", "ethusd.p", None),
        &[deribit_engine("ETHUSD_260327", true)],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "ETHUSD.P");
    let admit = admit.expect("admitted first");
    assert_eq!((admit.grid.tick_size, admit.grid.lot_size), (Some(0.05), Some(1.0)));
    assert_eq!(admit.contract_value, Some(vike_model::ContractValue::inverse(1.0)));

    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("deribit", "ethusdc.p", None),
        &[deribit_engine("BTCUSDC.P", false)],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "ETHUSDC.P");
    let admit = admit.expect("admitted first");
    assert_eq!((admit.grid.tick_size, admit.grid.lot_size), (Some(0.01), Some(0.0001)));
    assert_eq!(admit.contract_value, None, "linear is the default");
    assert_eq!(facts.asked(), ["deribit/ETHUSD.P", "deribit/ETHUSDC.P"]);
}

/// **An inverse contract of another coin is refused BY NAME at the door** (decision 0258: an inverse engine keeps
/// its books in its settle coin, one per engine), naming both instruments and both coins, before any lookup is
/// committed and with nothing admitted; the Preview prints the same words. A contract of the engine's own coin is
/// admitted.
#[test]
fn deribit_refuses_an_inverse_contract_of_another_coin_by_name() {
    let facts = Table::eth();
    let btc = [deribit_engine("BTCUSD.P", true)];
    for (other, coin) in [("ETHUSD.P", "ETH"), ("SOLUSD.P", "SOL")] {
        let why =
            refused(plan_submit_symbol(&submit("deribit", other, None), &btc, Some(&facts), true));
        assert!(why.contains(&format!("`{other}` settles in {coin}")), "{why}");
        assert!(why.contains("mounted on `BTCUSD.P`, keeps its books in BTC"), "{why}");
        assert!(why.contains("one settle coin"), "{why}");
        assert_eq!(
            submit_symbol_refusal(&submit("deribit", other, None), &btc, Some(&facts))
                .map(|r| r.text),
            Some(why)
        );
    }
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit_quantity("deribit", "BTCUSD_260327", 10.0),
        &btc,
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "BTCUSD_260327", "the engine's own coin is admitted");
    assert!(admit.is_some());
}

/// **The other money model is refused BY NAME**, naming both instruments and both models, and a
/// Preview prints exactly that. Nothing is admitted.
#[test]
fn deribit_refuses_the_other_money_model_by_name() {
    let facts = Table::eth();
    let inverse_engine = [deribit_engine("BTCUSD.P", true)];
    let why = refused(plan_submit_symbol(
        &submit("deribit", "ETHUSDC.P", None),
        &inverse_engine,
        Some(&facts),
        true,
    ));
    assert!(why.contains("`ETHUSDC.P`") && why.contains("`BTCUSD.P`"), "{why}");
    assert!(why.contains("LINEAR") && why.contains("INVERSE"), "{why}");
    assert!(why.contains("one account trades one money model"), "{why}");
    assert!(why.contains("REFUSED"), "says what happened: {why}");
    assert_eq!(
        submit_symbol_refusal(&submit("deribit", "ETHUSDC.P", None), &inverse_engine, Some(&facts))
            .map(|r| r.text),
        Some(why)
    );
    let linear_engine = [deribit_engine("BTCUSDC.P", false)];
    let why = refused(plan_submit_symbol(
        &submit("deribit", "ETHUSD.P", None),
        &linear_engine,
        Some(&facts),
        true,
    ));
    assert!(why.contains("INVERSE") && why.contains("mounted on `BTCUSDC.P`"), "{why}");
}

/// **Only a perpetual, a dated future and a USDC option are symbols of this adapter** (decision 0233): a
/// coin-settled option and a spot pair are refused by name, and a combo, a bare symbol of another venue, an old
/// instrument name and anything with a character no instrument has by the door's reading of a user name, each BEFORE
/// any lookup (the name reaches a JSON-RPC frame downstream).
#[test]
fn deribit_refuses_a_coin_option_a_spot_pair_and_a_combo_by_name_before_any_lookup() {
    let facts = Table::eth();
    let roster = [deribit_engine("BTCUSD.P", true)];
    for (typed, what) in [
        ("BTC-27MAR26-60000-C", "coin-settled option"),
        ("BTCUSDC", "spot pair"),
        ("ETHUSDT", "carries no row"),
        ("BTC-FS-31OCT26_PERP", "carries no row"),
        ("BTC-27FOO26", "carries no row"),
        ("BTC-PERPETUAL", "carries no row"),
        ("ETH_USDC-27MAR26-D5-C", "not a deribit option name"),
        ("ETH-PERPETUAL\"}", "is not a symbol"),
        ("ETH PERP", "is not a symbol"),
        ("A-B-C-D-E-F", "carries no row"),
    ] {
        let why = refused(plan_submit_symbol(
            &submit("deribit", typed, None),
            &roster,
            Some(&facts),
            true,
        ));
        assert!(why.contains(what), "{typed}: {why}");
    }
    assert!(facts.asked().is_empty(), "a refused spelling never looks anything up");
}

/// **deribit's two refusals of its own, byte for byte**: the other money model and a mount that is no future, each
/// with its id, said before the fences every venue shares. What the door says when its venue row fences by the mount.
#[test]
fn deribits_own_money_model_refusals_are_pinned_byte_for_byte() {
    let facts = Table::eth();
    let cases = [
        (
            deribit_engine("BTCUSD.P", true),
            "tradehub.symbol.deribit_money_model",
            "submit: this node's `deribit` engine trades `BTCUSD.P` only, not `ETHUSDC.P`: `ETHUSDC.P` is LINEAR (its \
             amount counts the base coin) but this engine is mounted on `BTCUSD.P`, which is INVERSE (its amount \
             counts US dollars), and one account trades one money model. Use an account mounted on a linear \
             perpetual. The order was REFUSED",
        ),
        (
            deribit_engine("ETH_USDC-27MAR26-2500-C", false),
            "tradehub.symbol.deribit_mount_not_a_future",
            "submit: this node's `deribit` engine trades `ETH_USDC-27MAR26-2500-C` only, not `ETHUSDC.P`: this engine \
             is mounted on `ETH_USDC-27MAR26-2500-C`, which is not a perpetual or a dated future, and only an engine \
             mounted on one adds another instrument. Use an account mounted on a perpetual. The order was REFUSED",
        ),
    ];
    for (engine, id, text) in cases {
        let SymbolPlan::Refuse(why) = plan_submit_symbol(
            &submit("deribit", "ETHUSDC.P", None),
            &[engine],
            Some(&facts),
            true,
        ) else {
            panic!("expected a refusal");
        };
        assert_eq!((why.id.as_str(), why.text.as_str()), (id, text));
    }
}

/// **A dated future and a USDC option are admitted** by the engine of their money model, by their user names
/// (an option's is the venue's own name: the decimal point of a strike keeps its lower-case `d`), on their own
/// grids. An inverse engine takes an inverse dated future and refuses the linear option; a linear one, mounted on a
/// perpetual OR on a dated future, takes a linear dated future and a USDC option.
#[test]
fn deribit_admits_a_dated_future_and_a_usdc_option_of_the_engines_money_model() {
    let facts = Table::eth();
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit_quantity("deribit", "btcusd_260327", 10.0),
        &[deribit_engine("BTCUSD.P", true)],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "BTCUSD_260327");
    let admit = admit.expect("admitted first");
    assert_eq!((admit.grid.tick_size, admit.grid.lot_size), (Some(2.5), Some(10.0)));
    assert_eq!(admit.contract_value, Some(vike_model::ContractValue::inverse(1.0)));

    // an inverse engine mounted on a DATED future takes another inverse instrument of its coin too
    let (symbol, _) = placed(plan_submit_symbol(
        &submit("deribit", "ETHUSD.P", None),
        &[deribit_engine("ETHUSD_260327", true)],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "ETHUSD.P");

    for mounted in ["BTCUSDC.P", "BTCUSDC_260327"] {
        let engine = [deribit_engine(mounted, false)];
        for (typed, canonical) in [
            ("btcusdc_260327", "BTCUSDC_260327"),
            ("eth_usdc-27mar26-2500-c", "ETH_USDC-27MAR26-2500-C"),
            ("XRP_USDC-27MAR26-2D5-C", "XRP_USDC-27MAR26-2d5-C"),
        ] {
            if mounted == canonical {
                continue;
            }
            let (symbol, admit) = placed(plan_submit_symbol(
                &submit_quantity("deribit", typed, 1000.0),
                &engine,
                Some(&facts),
                true,
            ));
            assert_eq!(symbol, canonical, "mounted on {mounted}");
            assert_eq!(
                admit.expect("admitted first").contract_value,
                None,
                "linear is the default"
            );
        }
    }

    let why = refused(plan_submit_symbol(
        &submit_quantity("deribit", "ETH_USDC-27MAR26-2500-C", 1000.0),
        &[deribit_engine("BTCUSD.P", true)],
        Some(&facts),
        true,
    ));
    assert!(why.contains("LINEAR") && why.contains("INVERSE"), "{why}");
    assert!(why.contains("one account trades one money model"), "{why}");
}

/// A published bybit block (the demo account `DEMO`) mounted on `symbol`, valued INVERSE when `inverse`.
fn bybit_engine(symbol: &str, inverse: bool) -> vike_execution::VenueBlock {
    valued_engine("bybit#DEMO", symbol, inverse)
}

/// **A linear engine refuses a coin-margined contract BY NAME** (the bybit demo proof of the classes,
/// 2026-10-31: the inverse perpetual and the inverse dated future, `BTCUSD.P` and `BTCUSD_261225` by their user names,
/// were admitted into the linear `bybit#DEMO` engine, after which the
/// engine DROPPED the fill of every linear symbol, a dated future and a spot pair among them, while the venue
/// filled them). The sentence names both kinds, both symbols, the consequence and the way out, the preview
/// prints exactly it, and nothing is asked of the price lane or admitted.
#[test]
fn a_linear_bybit_engine_refuses_a_coin_margined_contract_by_name() {
    let facts = Table::eth();
    let roster = [bybit_engine("BTCUSDT.P", false)];
    for typed in ["btcusd.p", "BTCUSD_261225"] {
        let canonical = typed.to_ascii_uppercase();
        let why = refused(plan_submit_symbol(
            &submit("bybit", typed, Some("DEMO")),
            &roster,
            Some(&facts),
            true,
        ));
        assert!(why.contains(&format!("`{canonical}` is INVERSE")), "{why}");
        assert!(why.contains("mounted on `BTCUSDT.P`, is LINEAR"), "{why}");
        assert!(
            why.contains(
                "DROP the fills of every linear symbol it trades, its mounted `BTCUSDT.P` included"
            ),
            "{why}"
        );
        assert!(why.contains("NOT admitted") && why.contains("decision 0233"), "{why}");
        assert!(why.contains("Use a separate account mounted on an inverse contract"), "{why}");
        assert!(why.contains("The order was REFUSED"), "says what happened: {why}");
        assert_eq!(
            submit_symbol_refusal(&submit("bybit", typed, Some("DEMO")), &roster, Some(&facts))
                .map(|r| r.text),
            Some(why),
            "the preview prints the same words"
        );
    }
    assert!(facts.events().is_empty(), "a refusal admits and prices nothing: {:?}", facts.events());
}

/// **Everything a linear bybit engine took before, it still takes**: a perpetual, a dated linear future and a
/// spot pair, each with the linear default value (no row in the engine's grid).
#[test]
fn a_linear_bybit_engine_still_admits_every_linear_class() {
    let facts = Table::eth();
    let roster = [bybit_engine("BTCUSDT.P", false)];
    for (typed, canonical) in
        [("ethusdt.p", "ETHUSDT.P"), ("ETHUSDT_261127", "ETHUSDT_261127"), ("dogeusdt", "DOGEUSDT")]
    {
        let (symbol, admit) = placed(plan_submit_symbol(
            &submit("bybit", typed, Some("DEMO")),
            &roster,
            Some(&facts),
            true,
        ));
        assert_eq!(symbol, canonical);
        assert_eq!(admit.expect("admitted first").contract_value, None, "{typed}: linear");
    }
}

/// **The rule is the ENGINE's kind, not the venue's name**: an engine mounted on an inverse contract takes
/// another inverse one and refuses a linear one, naming the symbol it would lose (the fills of a linear
/// symbol in an inverse engine are dropped from the first one). Bybit mounts no inverse contract today; the
/// row is for the day it does, and for any other venue whose facts state an inverse symbol.
#[test]
fn an_inverse_engine_takes_an_inverse_contract_and_refuses_a_linear_one() {
    let facts = Table::eth();
    let roster = [bybit_engine("BTCUSD.P", true)];
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("bybit", "btcusd_261225", Some("DEMO")),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "BTCUSD_261225");
    assert_eq!(
        admit.expect("admitted first").contract_value,
        Some(vike_model::ContractValue::inverse(1.0))
    );
    let why = refused(plan_submit_symbol(
        &submit("bybit", "ETHUSDT_261127", Some("DEMO")),
        &roster,
        Some(&facts),
        true,
    ));
    assert!(why.contains("`ETHUSDT_261127` is LINEAR"), "{why}");
    assert!(why.contains("mounted on `BTCUSD.P`, is INVERSE"), "{why}");
    assert!(why.contains("DROP the fills of `ETHUSDT_261127`"), "{why}");
    assert!(why.contains("Use a separate account mounted on a linear contract"), "{why}");
}

/// **One settle coin per inverse engine, for bybit as for deribit** (decision 0258, item 7): a bybit engine mounted
/// on `BTCUSD.P` keeps its books in BTC, so the coin-margined `ETHUSD.P` is refused at the door in the shared rule's
/// words (both coins are their kept rows' settle coins), the preview prints them, and a contract of its own coin is
/// admitted.
///
/// Base: the coin fence was deribit's alone, so `ETHUSD.P` was ADMITTED into the `BTCUSD.P` engine.
#[test]
fn a_bybit_inverse_engine_refuses_an_inverse_contract_of_another_coin_by_name() {
    let facts = Table::eth();
    let roster = [bybit_engine("BTCUSD.P", true)];
    let order = submit("bybit", "ethusd.p", Some("DEMO"));
    let why = refused(plan_submit_symbol(&order, &roster, Some(&facts), true));
    assert!(why.contains("`ETHUSD.P` settles in ETH"), "{why}");
    assert!(why.contains("mounted on `BTCUSD.P`, keeps its books in BTC"), "{why}");
    assert!(why.contains("one settle coin"), "{why}");
    assert_eq!(submit_symbol_refusal(&order, &roster, Some(&facts)).map(|r| r.text), Some(why));
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("bybit", "btcusd_261225", Some("DEMO")),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "BTCUSD_261225", "the engine's own coin is admitted");
    assert!(admit.is_some());
}

/// **One settle coin per LINEAR engine too** (decision 0258, item 7; the owner's ruling of 2026-11-22): a binance engine
/// mounted on the USDT-settled `BTCUSDT.P` keeps its books in the USDT wallet, so the USDC-settled linear `BTCUSDC.P`
/// is refused at the door in the shared rule's words (both coins are the kept rows' settle coins, `vike_model::MoneyModel`),
/// the preview prints them, and a linear contract of its own coin is admitted.
///
/// Base: the door judged a settle coin on an inverse engine only, so `BTCUSDC.P` was ADMITTED into the `BTCUSDT.P` engine.
#[test]
fn a_linear_engine_refuses_a_linear_contract_of_another_settle_coin_by_name() {
    let facts = Table::eth();
    let roster = [engine("binance#DEMO", "BTCUSDT.P")];
    let order = submit("binance", "btcusdc.p", Some("DEMO"));
    let why = refused(plan_submit_symbol(&order, &roster, Some(&facts), true));
    // The shared rule's sentence, byte for byte (inside the door's account wrapper).
    assert!(
        why.contains(
            "`BTCUSDC.P` settles in USDC but this engine, mounted on `BTCUSDT.P`, keeps its books in USDT, and one \
             engine holds one settle coin (the venue keeps one wallet per coin). Use an account mounted on a USDC \
             contract"
        ),
        "{why}"
    );
    assert_eq!(submit_symbol_refusal(&order, &roster, Some(&facts)).map(|r| r.text), Some(why));
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("binance", "ethusdt.p", Some("DEMO")),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "ETHUSDT.P", "a linear contract of the engine's own coin is admitted");
    assert!(admit.is_some());
}

/// **A symbol the engine already trades is not judged again**: a restart restores an admission the engine
/// holds (the boot's re-admission does not pass the door at all), and an order on it is placed, refreshed, as
/// before, whatever kind it is. Deribit's own rule (above) is untouched: its words fire first.
#[test]
fn a_restored_admission_of_the_other_kind_is_placed_not_refused() {
    let facts = Table::eth();
    let mut restored = bybit_engine("BTCUSDT", false);
    restored.extra_symbols = vec!["BTCUSD".to_string()].into();
    restored.contract_values = Arc::new(indexmap::IndexMap::from([(
        "BTCUSD".to_string(),
        vike_model::ContractValue::inverse(1.0),
    )]));
    let (symbol, _) = placed(plan_submit_symbol(
        &submit("bybit", "btcusd", Some("DEMO")),
        &[restored],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "BTCUSD");
}

/// **End to end, through a real core**: the coin-margined order is refused and reaches no venue, so the
/// engine's grid never gets an inverse row, and the dated linear future and the mounted perpetual both fill
/// and BOOK. (Before the fence the same sequence admitted `BTCUSD.P`, and the next fill of every linear symbol
/// was dropped by `Account::kind_is_unknown_for`: `vike-execution`'s `admit_symbol` suite pins that half.)
#[test]
fn a_refused_coin_margined_admission_leaves_every_linear_fill_booked() {
    let facts = Table::eth();
    let mut node = Node::start("bybit", "BTCUSDT.P", AccountTier::Demo);
    let err = node
        .send(limit("inv", "bybit", "BTCUSD.P", 12.0, 3000.0), Some(&facts))
        .expect_err("a coin-margined contract is refused by a linear engine");
    assert!(err.contains("INVERSE") && err.contains("DROP"), "{err}");
    assert!(!node.blocks()[0].trades("BTCUSD.P"), "nothing was admitted");

    node.send(limit("dated", "bybit", "ETHUSDT_261127", 0.1, 3000.0), Some(&facts))
        .expect("a dated linear future is admitted");
    node.venue_saw("dated");
    let cell = node.core.snapshot_cell();
    wait_until("the dated future's position", || {
        cell.load().positions.iter().any(|p| p.symbol == "ETHUSDT_261127" && p.size > 0.0)
    });
    node.send(limit("own", "bybit", "BTCUSDT.P", 0.01, 60_000.0), Some(&facts))
        .expect("the mounted perpetual");
    node.venue_saw("own");
    wait_until("the mounted perpetual's position", || {
        cell.load().positions.iter().any(|p| p.symbol == "BTCUSDT.P" && p.size > 0.0)
    });
    assert!(
        node.submitted.lock().unwrap().iter().all(|o| o.order_client_id != key("inv")),
        "the refused order never reached the venue"
    );
    node.core.shutdown_and_join();
}

/// **A deribit option's user name is the venue's own name** (decision 0290's O-3): the door reads it by its shape,
/// idempotently, a decimal strike keeping the venue's lower-case `d`; a perpetual and a dated future are their user
/// names (`BTCUSD.P`, `BTCUSDC.P`, `BTCUSD_261225`), and the old instrument names name no row.
#[test]
fn deribit_reads_each_instrument_class_by_its_user_name() {
    for (typed, canonical) in [
        ("btc_usdc-6nov26-77000-c", "BTC_USDC-6NOV26-77000-C"),
        ("TRX_USDC-6NOV26-0D275-P", "TRX_USDC-6NOV26-0d275-P"),
    ] {
        let got = door_symbol("deribit", typed).expect("a rule").expect(typed);
        assert_eq!(got, canonical, "{typed}");
        assert_eq!(door_symbol("deribit", &got), Some(Ok(canonical.to_string())));
    }
    let rows = crate::testutil::door_rows();
    for (typed, user) in
        [("btcusd.p", "BTCUSD.P"), (" btcusdc.p ", "BTCUSDC.P"), ("btcusd_261225", "BTCUSD_261225")]
    {
        assert_eq!(door_user_symbol("deribit", typed, &rows).as_deref(), Ok(user), "{typed}");
    }
    for old in ["ETH-PERPETUAL", "BTC_USDC-PERPETUAL", "BTC-25DEC26"] {
        let why = door_user_symbol("deribit", old, &rows).expect_err(old);
        assert!(why.contains("carries no row"), "{old}: {why}");
    }
}

/// **Every expiry the calendar has is a deribit option name**, with a one- or two-digit day, in every year a `YY`
/// spells (2000 to 2099). A real day is one the civil round trip keeps.
#[test]
fn deribit_admits_every_real_expiry() {
    use vike_utility::calendar::{civil_from_days, days_from_civil};
    const MONTHS: [&str; 12] =
        ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
    for yy in 0..100_i64 {
        for (month, word) in (1_u32..).zip(MONTHS) {
            for day in 1..=31_u32 {
                let date = (2000 + yy, month, day);
                if civil_from_days(days_from_civil(date.0, month, day)) != date {
                    continue;
                }
                for expiry in [format!("{day}{word}{yy:02}"), format!("{day:02}{word}{yy:02}")] {
                    let name = format!("ETH_USDC-{expiry}-2500-C");
                    assert_eq!(door_symbol("deribit", &name), Some(Ok(name.clone())), "{name}");
                }
            }
        }
    }
}

/// **A day the calendar does not have is no deribit option name** (owner, 2026-11-13: refuse at once): a 31
/// February, a 29 February outside a leap year, a 31st in a 30-day month and a day 0 are refused at the door by the
/// option's shape. The day the venue would refuse never reaches it; every real day stays admitted
/// (`deribit_admits_every_real_expiry`).
#[test]
fn deribit_refuses_an_expiry_the_calendar_does_not_have() {
    use vike_utility::calendar::{civil_from_days, days_from_civil};
    const MONTHS: [&str; 12] =
        ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
    let mut refused = 0;
    for yy in 0..100_i64 {
        for (month, word) in (1_u32..).zip(MONTHS) {
            for day in 0..=31_u32 {
                let date = (2000 + yy, month, day);
                if civil_from_days(days_from_civil(date.0, month, day)) == date {
                    continue;
                }
                for expiry in [format!("{day}{word}{yy:02}"), format!("{day:02}{word}{yy:02}")] {
                    let option = format!("ETH_USDC-{expiry}-2500-C");
                    let why = door_symbol("deribit", &option).expect("a rule").expect_err(&option);
                    assert!(
                        why.starts_with(&format!("`{option}` is not a deribit option name (")),
                        "{why}"
                    );
                    refused += 1;
                }
            }
        }
    }
    // Per year twelve day-0s and the 29-31 February, 31 April, June, September and November that do not exist.
    assert_eq!(refused, 2 * (100 * 12 + 100 * 7 - 25), "every impossible day was asked");
}

/// An engine mounted on anything but a perpetual or a dated future (an option) adds no instrument.
#[test]
fn a_deribit_engine_not_mounted_on_a_perpetual_adds_nothing() {
    let facts = Table::eth();
    let roster = [deribit_engine("ETH_USDC-27MAR26-2500-C", false)];
    let why = refused(plan_submit_symbol(
        &submit("deribit", "ETHUSDC.P", None),
        &roster,
        Some(&facts),
        true,
    ));
    assert!(why.contains("not a perpetual") && why.contains("ETH_USDC-27MAR26-2500-C"), "{why}");
}
