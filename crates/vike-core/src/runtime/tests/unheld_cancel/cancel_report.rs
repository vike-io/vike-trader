//! A cancel or mass cancel the registry cannot act on is said, naming the held rows it misses.

use super::*;
use vike_order_sessions::OrderSessions;

fn command(c: &mut CoreThread<RecordingClient<OrderSessions>>, intent: OrderIntent) {
    c.dispatch(Ingest::Command(Command::Order(intent)));
}

/// The ring's notes that held rows were NOT cancelled (`CoreThread::report_unreached_rows`), by id and params.
fn unreached(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<vike_errors::ErrorCode> {
    crate::runtime::test_support::said_notes(
        c,
        &[
            NoteCoreOrderId::UnreachedRows.word(),
            NoteCoreOrderId::UnreachedRowsNode.word(),
            NoteCoreOrderId::UnreachedRowsUpTo.word(),
        ],
    )
}

/// The rows an unreached-rows note names (its last param, `rows`).
fn rows_of(code: &vike_errors::ErrorCode) -> String {
    match code.params().last() {
        Some(vike_errors::ParamValue::Text(rows)) => {
            rows.get().map(|r| r.to_string()).unwrap_or_default()
        }
        other => panic!("an unreached-rows note ends in its rows, not {other:?}"),
    }
}

/// THE MEASURED CASE: the venue reports the order under our order client id, the registry does not hold it. The
/// cancel says so, names the held row, and still sends NOTHING to the venue.
#[test]
#[traced_test]
fn a_cancel_of_an_unregistered_order_client_id_is_rejected_out_loud_naming_the_held_row() {
    let mut c = core();
    let rows = hold(&mut c, vec![venue_order("v-1", "b6ibkrlim")]);
    assert_eq!(rows.len(), 1, "premise: the order is held as ONE UnknownOrder row");

    command(&mut c, OrderIntent::Cancel(vike_order_sessions::test_support::key("b6ibkrlim")));

    let said = lines(&c, "OrderCancelRejected b6ibkrlim");
    assert_eq!(said, ["OrderCancelRejected b6ibkrlim"], "one rejection line in the ring, no words");
    let detail = c.cold.reconcile_alerts[&rows[0]].detail.clone();
    let named = RefusalCoreOrder::CancelNotHeldRow { row: rows[0], detail };
    assert_eq!(refusals_of(&c, "b6ibkrlim"), [Some(named.error_code())], "its twin names the row");
    assert!(c.hot.engine.client.cancels.is_empty(), "no venue call: this is part 1, honesty only");
    assert_eq!(
        c.hot.engine.events_dropped_order_unknown, 0,
        "the line is not a venue event the fold drops"
    );
    assert!(logs_contain("cancel NOT sent"), "a WARN at the command");
}

/// A venue that spells the order client id its own way (Hyperliquid's hex) leaves no row that names it: the
/// reason lists the rows the node holds instead of claiming a match it cannot prove.
#[test]
fn a_row_that_does_not_name_the_order_client_id_is_listed_not_claimed() {
    let mut c = core();
    let rows = hold(&mut c, vec![venue_order("63531877324", "0xb395aaaa")]);

    command(&mut c, OrderIntent::Cancel(vike_order_sessions::test_support::key("b6hllim")));

    assert_eq!(lines(&c, "OrderCancelRejected b6hllim"), ["OrderCancelRejected b6hllim"]);
    let listed = RefusalCoreOrder::CancelNotHeldRows { count: 1, rows: format!("#{}", rows[0]) };
    assert_eq!(
        refusals_of(&c, "b6hllim"),
        [Some(listed.error_code())],
        "{:?}",
        c.cold.recent_notes
    );
    assert!(c.hot.engine.client.cancels.is_empty());
}

/// Nothing held anywhere: still said (a mistyped id must not look accepted), without inventing a row.
#[test]
fn a_cancel_of_an_id_nothing_knows_is_rejected_without_a_row() {
    let mut c = core();

    command(&mut c, OrderIntent::Cancel(vike_order_sessions::test_support::key("typo")));

    assert_eq!(lines(&c, "OrderCancelRejected typo"), ["OrderCancelRejected typo"]);
    let unknown = RefusalCoreOrder::CancelNotHeldUnknown;
    assert_eq!(refusals_of(&c, "typo"), [Some(unknown.error_code())], "{:?}", c.cold.recent_notes);
}

/// PRESERVE: a registry order is cancelled exactly as before and the rejection never appears.
#[test]
fn a_cancel_of_a_registered_order_is_unchanged() {
    let mut c = core();
    rest(&mut c, "r1");

    command(&mut c, OrderIntent::Cancel(vike_order_sessions::test_support::key("r1")));

    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["r1".to_string()],
        "the cancel reaches the client"
    );
    assert!(lines(&c, "OrderCancelRejected").is_empty(), "{:?}", c.hot.recent);
}

/// The boundary: only the OPERATOR path speaks. A strategy's cancel of a registry-less order (a
/// maker's `cancel` of a restored quote before the first pass) goes through `apply_intent`
/// and stays as quiet as the restore arithmetic in `crates/vike-core/src/runtime/cold/restore.rs`'s module doc assumes.
#[test]
fn a_cancel_lowered_outside_the_command_path_stays_silent() {
    let mut c = core();
    hold(&mut c, vec![venue_order("v-1", "b6lim")]);

    c.apply_intent(OrderIntent::Cancel(vike_order_sessions::test_support::key("b6lim")), 0);

    assert!(lines(&c, "OrderCancelRejected").is_empty(), "{:?}", c.hot.recent);
    assert!(c.hot.engine.client.cancels.is_empty());
}

/// One of every verb on [`VENUE`], naming ids nothing holds (`u1`, and `u2` for a batch) wherever it names one.
fn every_verb() -> Vec<OrderIntent> {
    let tif = vike_model::TimeInForce::Gtc;
    let order = || OrderRequest {
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        price: Some(100.0),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    };
    vec![
        OrderIntent::Submit(Box::new(order())),
        OrderIntent::SubmitBatch(vec![order()]),
        OrderIntent::Cancel(vike_order_sessions::test_support::key("u1")),
        OrderIntent::CancelBatch(vec![
            vike_order_sessions::test_support::key("u1"),
            vike_order_sessions::test_support::key("u2"),
        ]),
        OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key("u1"),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        OrderIntent::Confirm(vike_order_sessions::test_support::key("u1")),
        OrderIntent::MassCancel { venue: Some(VENUE), symbol: None, account: None },
        OrderIntent::Flatten { venue: VENUE, symbol: SYMBOL.into(), account: None },
        OrderIntent::MarketExit { venue: Some(VENUE), account: None },
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: VENUE,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: VENUE,
            symbol: SYMBOL.into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        OrderIntent::DisarmConditional { arm_id: vike_order_sessions::test_support::key("u1") },
        OrderIntent::Combo(Box::new(vike_model::OrderCombo {
            venue: VENUE,
            side: 1,
            qty: 1.0,
            legs: vec![
                vike_model::OrderComboLeg { symbol: "A".into(), ratio: 1, limit: None },
                vike_model::OrderComboLeg { symbol: "B".into(), ratio: -1, limit: None },
            ],
            net_limit: Some(0.01),
            time_in_force: tif,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::OrderList(Box::new(vike_model::OrderList {
            venue: VENUE,
            symbol: SYMBOL.into(),
            legs: [(95.0, 1), (105.0, 0)]
                .into_iter()
                .map(|(price, other)| vike_model::OrderListLeg {
                    side: 1,
                    qty: 1.0,
                    order_type: vike_model::OrderType::Limit,
                    price: Some(price),
                    trigger_price: None,
                    trail: None,
                    reduce_only: false,
                    time_in_force: tif,
                    parent: None,
                    contingency: Some(vike_model::ContingencyType::Oco),
                    linked: vec![other],
                    order_client_id: None,
                })
                .collect(),
            account: None,
        })),
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: VENUE,
            symbol: "BTC-27MAR26-100000-C".into(),
            qty: 1.0,
            account: None,
        })),
        OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: "basket".into(),
            legs: vec![vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: None,
        })),
    ]
}

/// **THE RULE'S VERB TABLE, WALKED** (the owner's A7 of 2026-11-29): every verb, sent as an operator's command to a
/// fresh core that holds no order and no row, says an `OrderCancelRejected` line for exactly each id
/// `OrderIntent::cancel_reach` says it cancels by id, and none for any other verb (a scope with nothing held in it adds
/// no line). A cancel batch's ids went unsaid before: the report had a cancel arm and a silent `_`.
#[test]
fn the_unheld_cancel_report_fires_for_exactly_the_ids_its_table_names() {
    let walk = every_verb();
    crate::runtime::test_support::assert_every_order_verb_once(&walk);
    let mut failures = Vec::new();
    for intent in walk {
        let expected: Vec<String> = match intent.cancel_reach() {
            vike_model::OrderIntentCancels::Ids(ids) => ids
                .iter()
                .map(|&i| vike_order_sessions::test_support::table().render(i).to_string())
                .collect(),
            vike_model::OrderIntentCancels::Scope { .. }
            | vike_model::OrderIntentCancels::ScopeThenFlatten { .. }
            | vike_model::OrderIntentCancels::Nothing => Vec::new(),
        };
        let verb = format!("{intent:?}");
        let mut c = core();
        command(&mut c, intent);
        let said = lines(&c, "OrderCancelRejected ");
        let each = expected
            .iter()
            .all(|id| said.iter().any(|l| *l == format!("OrderCancelRejected {id}")));
        if said.len() != expected.len() || !each {
            failures.push(format!("{verb}: expected {expected:?}, said {said:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// MIX: a mass-cancel cancels what the registry holds, as before, and says once that the held
/// `UnknownOrder` rows of its scope were not reached.
#[test]
#[traced_test]
fn a_mass_cancel_with_a_mix_cancels_the_registry_and_names_what_it_cannot_reach() {
    let mut c = core();
    rest(&mut c, "r1");
    let rows = hold(&mut c, vec![venue_order("v-1", "b6lim"), venue_order("v-2", "b6lim2")]);
    assert_eq!(rows.len(), 2, "premise");

    command(&mut c, OrderIntent::MassCancel { venue: Some(VENUE), symbol: None, account: None });

    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["r1".to_string()],
        "the registry order is cancelled"
    );
    let said = unreached(&c);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    let named = rows_of(&said[0]);
    for id in &rows {
        assert!(named.contains(&format!("#{id}")), "names row #{id}: {named}");
    }
    let note =
        NoteCoreOrder::UnreachedRows { verb: "MassCancel", venue: VENUE, count: 2, rows: named };
    assert_eq!(said[0], note.error_code(), "on bybit, 2 order(s): cancel them at the venue");
    assert!(logs_contain("NOT cancelled"), "a WARN at the command");
}

/// A mass-cancel with no held row in its scope leaves the ring as it was: no noise on the common case.
#[test]
fn a_mass_cancel_with_nothing_unreached_adds_no_line() {
    let mut c = core();
    rest(&mut c, "r1");
    let before = c.hot.recent.len();

    command(&mut c, OrderIntent::MassCancel { venue: Some(VENUE), symbol: None, account: None });

    assert_eq!(c.hot.engine.client.cancels, vec!["r1".to_string()]);
    assert!(unreached(&c).is_empty(), "{:?}", c.hot.recent);
    assert_eq!(c.hot.recent.len(), before, "no ring line at all");
}

// ---- review fixes: the panic button, the exact row, the restored entry, the symbol, the attribute ----

/// The panic button's cancel leg walks the same registry, so it skips the same held rows: it cancels
/// what the registry holds, as before, and says once which rows it could not reach.
#[test]
fn a_market_exit_says_which_held_rows_its_cancel_leg_could_not_reach() {
    let mut c = core();
    rest(&mut c, "r1");
    let rows = hold(&mut c, vec![venue_order("v-1", "b6lim"), venue_order("v-2", "b6lim2")]);
    assert_eq!(rows.len(), 2, "premise");

    command(&mut c, OrderIntent::MarketExit { venue: Some(VENUE), account: None });

    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["r1".to_string()],
        "the registry order is cancelled"
    );
    let said = unreached(&c);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    let named = rows_of(&said[0]);
    for id in &rows {
        assert!(named.contains(&format!("#{id}")), "names row #{id}: {named}");
    }
    let verb = "MarketExit (its cancel leg)";
    let note = NoteCoreOrder::UnreachedRows { verb, venue: VENUE, count: 2, rows: named };
    assert_eq!(said[0], note.error_code(), "on bybit, 2 order(s)");
}

/// An account named with NO venue is refused by the exit itself; the helper adds nothing on top.
#[test]
fn a_market_exit_naming_an_account_without_a_venue_adds_no_line() {
    let mut c = core();
    hold(&mut c, vec![venue_order("v-1", "b6lim")]);
    let alt =
        vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label");

    command(&mut c, OrderIntent::MarketExit { venue: None, account: Some(alt) });

    assert!(unreached(&c).is_empty(), "{:?}", c.hot.recent);
}

/// `b6lim` is a substring of the held `b6lim2`'s line; so are `Some`, `BTCUSDT` and the venue's name.
/// None of them is that order, and none may be reported as "held as UnknownOrder #N".
#[test]
fn a_cancel_names_a_row_only_on_the_exact_order_client_id() {
    let mut c = core();
    let rows = hold(&mut c, vec![venue_order("v-2", "b6lim2")]);
    assert_eq!(rows.len(), 1, "premise");

    let listed = RefusalCoreOrder::CancelNotHeldRows { count: 1, rows: format!("#{}", rows[0]) };
    for wrong in ["b6lim", "Some", SYMBOL, VENUE.word()] {
        command(&mut c, OrderIntent::Cancel(vike_order_sessions::test_support::key(wrong)));
        let said = refusals_of(&c, wrong);
        assert_eq!(said, [Some(listed.error_code())], "{wrong} named a row, or none: {said:?}");
    }
    command(&mut c, OrderIntent::Cancel(vike_order_sessions::test_support::key("b6lim2")));
    let detail = c.cold.reconcile_alerts[&rows[0]].detail.clone();
    let named = RefusalCoreOrder::CancelNotHeldRow { row: rows[0], detail };
    assert_eq!(refusals_of(&c, "b6lim2"), [Some(named.error_code())]);
}

/// An order the ownership file remembers and the first pass has not judged is not "never placed
/// here, or a mistyped id".
#[test]
fn an_order_client_id_the_ownership_file_remembers_is_not_called_a_typo() {
    let mut c = core();
    let key = vike_order_sessions::test_support::key("r9");
    c.cold.restored_orders.with(&mut c.rare, |o| {
        o.insert(
            key,
            (
                vike_execution::order_owners::OrderOwnerEntry {
                    order_client_id: "r9".into(),
                    ..Default::default()
                },
                OrderStageRestore::Restored,
            ),
        )
    });

    command(&mut c, OrderIntent::Cancel(vike_order_sessions::test_support::key("r9")));

    assert_eq!(lines(&c, "OrderCancelRejected r9"), ["OrderCancelRejected r9"]);
    let yet = RefusalCoreOrder::CancelNotHeldYet;
    assert_eq!(refusals_of(&c, "r9"), [Some(yet.error_code())], "{:?}", c.cold.recent_notes);
    assert!(c.hot.engine.client.cancels.is_empty(), "still nothing sent");
}

/// With a symbol the held rows cannot be filtered (they record no symbol), so the count is an upper
/// bound and the line says so; the symbol itself is not echoed.
#[test]
fn a_mass_cancel_with_a_symbol_says_up_to_n() {
    let mut c = core();
    hold(&mut c, vec![venue_order("v-1", "b6lim"), venue_order("v-2", "b6lim2")]);

    command(
        &mut c,
        OrderIntent::MassCancel {
            venue: Some(VENUE),
            symbol: Some("ETHUSDT".into()),
            account: None,
        },
    );

    let said = unreached(&c);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    let named = rows_of(&said[0]);
    let note = NoteCoreOrder::UnreachedRowsUpTo {
        verb: "MassCancel",
        venue: VENUE,
        count: 2,
        rows: named.clone(),
    };
    assert_eq!(said[0], note.error_code(), "up to 2 order(s), not filed by symbol");
    assert!(!named.contains("ETHUSDT"), "the wire text is not echoed: {named}");
}

/// A symbol with no venue is ignored by the cancel itself (it cancels nothing), so the line is not
/// written either.
#[test]
fn a_mass_cancel_with_a_symbol_and_no_venue_adds_no_line() {
    let mut c = core();
    hold(&mut c, vec![venue_order("v-1", "b6lim")]);

    command(
        &mut c,
        OrderIntent::MassCancel { venue: None, symbol: Some(SYMBOL.into()), account: None },
    );

    assert!(unreached(&c).is_empty(), "{:?}", c.hot.recent);
}

// ---- `mass-cancel <venue> <symbol>`: a named symbol narrows the venue-side cancel ----------------

/// THE DEFECT: the engine's mass-cancel takes no symbol, so `mass-cancel bybit BTCUSDT` cancelled
/// every live order of the venue and used the symbol only to scope the core-held stores. The registry
/// orders cancelled are now the named symbol's; no symbol keeps the venue-wide cancel.
#[test]
fn a_mass_cancel_naming_a_symbol_cancels_only_that_symbols_registry_orders() {
    let mut c = core();
    rest(&mut c, "btc1");
    rest_on(&mut c, "eth1", "ETHUSDT");

    command(
        &mut c,
        OrderIntent::MassCancel { venue: Some(VENUE), symbol: Some(SYMBOL.into()), account: None },
    );

    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["btc1".to_string()],
        "only the named symbol's order is cancelled; ETHUSDT keeps resting"
    );

    // SENTINEL: the same two orders with no symbol named are both cancelled, as ever.
    let mut all = core();
    rest(&mut all, "btc1");
    rest_on(&mut all, "eth1", "ETHUSDT");
    command(&mut all, OrderIntent::MassCancel { venue: Some(VENUE), symbol: None, account: None });
    assert_eq!(all.hot.engine.client.cancels, vec!["btc1".to_string(), "eth1".to_string()]);
}

/// A named symbol nothing rests on cancels nothing (it must not fall back to the whole venue).
#[test]
fn a_mass_cancel_naming_a_symbol_nothing_rests_on_cancels_nothing() {
    let mut c = core();
    rest(&mut c, "btc1");

    command(
        &mut c,
        OrderIntent::MassCancel {
            venue: Some(VENUE),
            symbol: Some("SOLUSDT".into()),
            account: None,
        },
    );

    assert!(c.hot.engine.client.cancels.is_empty(), "{:?}", c.hot.engine.client.cancels);
}

/// PRESERVE: a STRATEGY's `mass_cancel()` also carries its mount's symbol (`drain_broker`), but its
/// documented meaning is "cancel ALL of this engine's live orders" and it keeps pulling the whole engine
/// (`EngineRoute::Mount`).
#[test]
fn a_strategys_mass_cancel_still_pulls_the_whole_engine() {
    let mut c = core();
    c.hot.mount_engine = vec![0];
    rest(&mut c, "btc1");
    rest_on(&mut c, "eth1", "ETHUSDT");

    c.apply_intent_routed(
        OrderIntent::MassCancel { venue: Some(VENUE), symbol: Some(SYMBOL.into()), account: None },
        0,
        OrderCancelIntent::Unspecified,
        EngineRoute::Mount(0),
    );

    assert_eq!(c.hot.engine.client.cancels, vec!["btc1".to_string(), "eth1".to_string()]);
}
