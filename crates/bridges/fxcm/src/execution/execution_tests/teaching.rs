//! An order's row in the reconcile listing, and the orders a previous process placed, re-taught after a gatewayhub restart.

use super::*;

/// One Orders row as `forex_connect_orders` writes it: a resting BUY limit entry of 1000 EUR/USD.
fn order_row(order_id: &str) -> String {
    format!(
        r#"[{{"order_id":"{order_id}","instrument":"EUR/USD","buysell":"B","amount":1000,"type":"LE","status":"W"}}]"#
    )
}

/// The order client id the reconcile listing names for `order_id`'s row, as its key in the process's test table.
fn listed_order_client_id(order_id: &str) -> Option<vike_model::orders::client_id::OrderIdKey> {
    let rows = crate::reconcile::parse_orders(
        &order_row(order_id),
        "EURUSD",
        &vike_order_sessions::test_support::table(),
    )
    .expect("rows");
    rows.into_iter().next().and_then(|o| o.order_client_id)
}

/// **The listing names our order client id for an order this process placed** (the demo of 2026-11-09: a far limit `fxt2fx0801`,
/// venue order `416262101`, listed as `order_client_id=None`, so every pass held an `UnknownOrder` beside an `OrphanLocalOrder`).
/// The placement's answer routes the venue id (`RouteTable::insert`), and that is what binds it for the listing; the
/// venue's own cancel of it ends OUR order and the binding with it.
#[test]
fn a_placed_orders_listing_row_names_its_order_client_id_until_the_venue_ends_it() {
    let ours = OrderClientId::new("fxt2fx0801");
    let mut routes = RouteTable::default();
    routes.insert("416262101".into(), id_key(&ours));
    assert_eq!(
        listed_order_client_id("416262101"),
        Some(vike_order_sessions::test_support::key("fxt2fx0801"))
    );

    let (mut placed, mut closes) = (OrderKeyIndex::default(), OrderKeyIndex::default());
    placed.insert(id_key(&ours), exit_order("416262101"));
    let evs =
        fold_without_exits(&canceled_envelope("416262101"), &mut routes, &mut placed, &mut closes);
    assert_eq!(event_names(&evs), ["OrderCanceled"]);
    assert_eq!(order_client_id_of(&evs), Some(id_key(&ours)), "the venue's cancel ends OUR order");
    assert_eq!(listed_order_client_id("416262101"), None, "a dead route names nothing");
}

/// An order this process does not route (a person's, or one an earlier process placed) stays foreign: its row names no
/// order client id and its venue events publish nothing.
#[test]
fn an_order_this_process_does_not_route_stays_foreign() {
    assert_eq!(listed_order_client_id("416262199"), None);
    let mut routes = RouteTable::default();
    let (mut placed, mut closes) = (OrderKeyIndex::default(), OrderKeyIndex::default());
    let evs =
        fold_without_exits(&canceled_envelope("416262199"), &mut routes, &mut placed, &mut closes);
    assert!(evs.is_empty(), "{evs:?}");
}

/// **After a gatewayhub restart** the new process holds no route and no binding, so an order the old one placed lists as
/// `order_client_id=None` and its venue events publish nothing (the test above). The re-teaching carries the venue order id the core
/// holds, and that rebuilds both: the listing names our order client id at once (`bind_restored`, what `adopt_restored` runs on the
/// caller's thread), and once the session thread has routed the teaching (`adopt_taught`) a fill of the order routes to
/// it and the venue's removal of another ends ITS order and drops the route, as for an order this process placed. An
/// order taught with no venue id (or an empty one) teaches nothing.
#[test]
fn a_pre_restart_order_lists_under_our_order_client_id_and_routes_its_events_after_the_reteaching()
{
    let (resting, filled) = ("416262301", "416262302");
    let restored = [
        vike_execution::RestoredOrder {
            venue_order_id: Some(resting.into()),
            ..vike_execution::RestoredOrder::new(key("fxt2fx0901"), "EURUSD")
        },
        vike_execution::RestoredOrder {
            venue_order_id: Some(filled.into()),
            ..vike_execution::RestoredOrder::new(key("fxt2fx0902"), "EURUSD")
        },
        vike_execution::RestoredOrder::new(key("fxt2fx0903"), "EURUSD"),
        vike_execution::RestoredOrder {
            venue_order_id: Some("".into()),
            ..vike_execution::RestoredOrder::new(key("fxt2fx0904"), "EURUSD")
        },
    ];
    // The listing, over a table of its own (the restart left it empty).
    let mut ours = crate::execution::registry::OrderClientIdLookup::default();
    let listed = |ours: &crate::execution::registry::OrderClientIdLookup| {
        crate::reconcile::parse_orders_with(
            &order_row(resting),
            "EURUSD",
            ours,
            &vike_order_sessions::test_support::table(),
        )
        .expect("rows")
        .remove(0)
        .order_client_id
    };
    assert_eq!(listed(&ours), None, "the restart's hole");
    let taught = super::bind_restored(&restored, &table(), &mut ours);
    assert_eq!(taught, restored[..2], "only an order with a venue id teaches");
    assert_eq!(
        listed(&ours),
        Some(vike_order_sessions::test_support::key("fxt2fx0901")),
        "the listing names our order client id"
    );

    // The session thread's routes, empty after the restart until the teaching reaches them.
    let mut routes = RouteTable::default();
    let (mut placed, mut closes) = (OrderKeyIndex::default(), OrderKeyIndex::default());
    let fill = fill_envelope(filled, "T-0902", "B", 1000);
    assert!(fold_without_exits(&fill, &mut routes, &mut placed, &mut closes).is_empty());
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(taught).expect("the session thread's lane");
    // Neither order is a trade-bound exit (the venue lists none), and here the entry reads fail: nothing more is rebuilt.
    super::adopt_taught(
        &rx,
        &mut routes,
        &mut placed,
        &mut OrderKeyIndex::default(),
        &mut OrderKeyIndex::default(),
        || Ok((Vec::new(), Vec::new())),
        || Err("not read in this test".to_string()),
    );
    assert!(placed.is_empty());
    // Routed, but still a previous process's: an exit among them stays one a new exit of its rate takes over.
    assert!(
        routes.routes().contains_key(&OrderVenueId::new(resting))
            && !routes.placed_here(&resting.into())
    );
    let evs = fold_without_exits(&fill, &mut routes, &mut placed, &mut closes);
    assert_eq!(event_names(&evs), ["Fill", "OrderFilled"], "{evs:?}");
    assert_eq!(order_client_id_of(&evs), Some(key("fxt2fx0902")), "the fill reaches OUR order");
    let evs =
        fold_without_exits(&canceled_envelope(resting), &mut routes, &mut placed, &mut closes);
    assert_eq!(event_names(&evs), ["OrderCanceled"]);
    assert_eq!(
        order_client_id_of(&evs),
        Some(key("fxt2fx0901")),
        "the venue's removal ends OUR order"
    );
    assert!(!routes.routes().contains_key(&OrderVenueId::new(resting)), "and drops its route");
    // This process's own placement (or a takeover's answer) of a re-taught id makes it this process's.
    routes.insert(filled.into(), key("fxt2fx0907"));
    assert!(routes.placed_here(&filled.into()));
}

/// The actor's half of the re-teaching ([`super::adopt_restored_hook`]): `adopt_restored` hands the session thread the
/// orders with a venue id (FIFO with nothing else: its own lane), and a teaching with no venue id sends nothing at all.
#[test]
fn adopt_restored_hands_the_session_thread_the_venue_ids() {
    use vike_bridge_core::exec_actor::ExecutionClientActor;
    use vike_execution::ExecutionClient;
    let (events, _rx) = vike_execution::event_channel(8);
    let (tx, taught) = std::sync::mpsc::channel();
    let mut client = ExecutionClientActor::spawn("fxcm-adopt-test", events, |_rx| {})
        .with_adopt_restored(super::adopt_restored_hook(tx));
    let with_id = vike_execution::RestoredOrder {
        venue_order_id: Some("416262305".into()),
        ..vike_execution::RestoredOrder::new(key("fxt2fx0906"), "EURUSD")
    };
    client.adopt_restored(
        &[vike_execution::RestoredOrder::new(key("fxt2fx0905"), "EURUSD")],
        &table(),
    );
    client.adopt_restored(std::slice::from_ref(&with_id), &table());
    client.detach();
    assert_eq!(taught.try_iter().collect::<Vec<_>>(), [vec![with_id]]);
}

/// The node's OWN cancel unbinds the order when the venue confirms it (the `Cancel` arm's `routes.remove`), as it drops the
/// route: the listing then names nothing for it, and the venue's echo publishes nothing (the test above).
#[test]
fn the_nodes_own_cancel_unbinds_the_order() {
    let mut routes = RouteTable::default();
    routes.insert("416262102".into(), key("fxt2fx0802"));
    assert_eq!(listed_order_client_id("416262102"), Some(key("fxt2fx0802")));
    routes.remove(&"416262102".into());
    assert_eq!(listed_order_client_id("416262102"), None);
}

/// **The advisory a cancel of an exit the VENUE already removed gets** (the core's own OCO cancel of the take-profit
/// of a stop that fired: the venue deleted it in the fire's own batch, so the exec thread holds no row) says that the
/// venue may have removed it, instead of reading as a fault. The head stays what callers and logs have always matched.
#[test]
fn a_cancel_that_finds_no_row_says_the_venue_may_have_removed_the_order() {
    let why = super::no_resting_order(&"take-profit".into()).to_string();
    assert!(why.starts_with("no resting order for take-profit"), "{why}");
    for needle in
        ["never placed here", "already ended", "removed by the venue", "other exit of a trade"]
    {
        assert!(why.contains(needle), "`{needle}` is missing from: {why}");
    }
}

// ---- an exit a previous process placed, after the core re-taught it (a gatewayhub restart) ------------------------------

/// The venue's book as the shim writes it: `trades` long EUR/USD trades of 1000, and `exits` (order, trade, type, rate),
/// each a SELL exit of 1000 with the account and offer ids.
fn venue_book(trades: &[&str], exits: &[(&str, &str, &str, f64)]) -> (String, String) {
    let trades: Vec<serde_json::Value> = trades
        .iter()
        .map(|id| {
            serde_json::json!({"trade_id":id,"instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":46321.5})
        })
        .collect();
    let exits: Vec<serde_json::Value> = exits
        .iter()
        .map(|(order, trade, kind, rate)| {
            serde_json::json!({"order_id":order,"trade_id":trade,"type":kind,"buysell":"S","amount":1000,
                "rate":rate,"account_id":"7","offer_id":"1"})
        })
        .collect();
    (serde_json::Value::from(trades).to_string(), serde_json::Value::from(exits).to_string())
}

/// The Offers table as `forex_connect_offers` writes it: one forex row per `(instrument, offer id)` (no `offer_id` key for `None`,
/// as a shim older than the instrument terms writes it).
fn offers_json(rows: &[(&str, Option<&str>)]) -> String {
    let rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|(instrument, offer_id)| {
            // A pair's contract currency is its base (`GBP` of `GBP/USD`): the catalog names no row that contradicts it.
            let base = instrument.split('/').next().unwrap_or_default();
            let mut row = serde_json::json!({"instrument":instrument,"bid":1.1,"ask":1.1002,"digits":5,
                "instrument_type":1,"contract_currency":base,"contract_multiplier":1.0,"subscription":"T",
                "trading_status":"O","bid_tradable":"T","ask_tradable":"T","base_unit":1000,"quote_age_ms":0});
            if let Some(id) = offer_id {
                row["offer_id"] = serde_json::json!(id);
            }
            row
        })
        .collect();
    serde_json::Value::from(rows).to_string()
}

/// One teaching, `(venue order id, order client id, symbol)` each, as `adopt_restored` hands it to the session thread.
fn teaching(orders: &[(&str, &str, &str)]) -> Vec<vike_execution::RestoredOrder> {
    orders
        .iter()
        .map(|(venue_order_id, order_client_id, symbol)| vike_execution::RestoredOrder {
            venue_order_id: Some((*venue_order_id).into()),
            ..vike_execution::RestoredOrder::new(key(order_client_id), *symbol)
        })
        .collect()
}

/// What the session thread makes of one teaching over `book` (the exits read) and `entry` (the account id and the
/// Offers table, or why they were not read), read the way `run` reads them (the shim's JSON through the bridge's own
/// parsers): its maps, and the reasons of what it could not rebuild.
fn adopt_with(
    taught: Vec<vike_execution::RestoredOrder>,
    book: &(String, String),
    entry: Result<(&str, &str), &str>,
) -> (StopBook, OrderKeyIndex<String>) {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(taught).expect("the session thread's lane");
    let (mut routes, mut placed, mut exits, mut unbuilt) = (
        RouteTable::default(),
        OrderKeyIndex::default(),
        OrderKeyIndex::default(),
        OrderKeyIndex::default(),
    );
    super::adopt_taught(
        &rx,
        &mut routes,
        &mut placed,
        &mut exits,
        &mut unbuilt,
        || {
            Ok((
                crate::execution::close::parse_open_trades(&book.0)?,
                crate::execution::exit::parse_open_exits(&book.1)?,
            ))
        },
        || {
            let (account, offers) = entry.map_err(str::to_string)?;
            let offers =
                crate::account::quote_rate::parse_offers(offers).map_err(|why| why.to_string())?;
            Ok((account.to_string(), offers))
        },
    );
    ((routes, placed, OrderKeyIndex::default(), exits), unbuilt)
}

/// [`adopt_with`] of EURUSD orders (`venue order id -> order_client_id`) whose entry reads fail: the exit tests.
fn adopt(taught: &[(&str, &str)], book: &(String, String)) -> StopBook {
    let orders: Vec<(&str, &str, &str)> = taught.iter().map(|(v, c)| (*v, *c, "EURUSD")).collect();
    adopt_with(teaching(&orders), book, Err("not read in this test")).0
}

/// **A cancel of a pre-restart exit deletes it at the venue.** The core re-taught the stop and the take-profit of one
/// trade by their venue order ids; the venue's listing names each one's trade, rate and the account and offer ids a delete
/// needs, so both are rebuilt (in `placed` and as one-leg groups) and are this process's own from then on. The stop's
/// cancel deletes it at the venue and ends it; the take-profit's, refused by the venue, is the NON-terminal advisory in the
/// venue's words and keeps its route. An order the venue lists no exit for is an entry, and its reads fail here: routed,
/// not rebuilt (the entry tests below).
#[test]
fn a_re_taught_exit_is_rebuilt_from_the_listing_and_its_cancel_deletes_it_at_the_venue() {
    let book = venue_book(
        &["187100001"],
        &[("416262401", "187100001", "S", 1.085), ("416262402", "187100001", "L", 1.125)],
    );
    let (mut routes, placed, _closes, mut exits) = adopt(
        &[("416262401", "fxt2fx1001"), ("416262402", "fxt2fx1002"), ("416262403", "fxt2fx1003")],
        &book,
    );
    let ids = |order_client_id: &str| {
        placed
            .get(key(order_client_id))
            .map(|p| (p.order_id.clone(), p.account_id.clone(), p.offer_id.clone()))
    };
    assert_eq!(ids("fxt2fx1001"), Some(("416262401".into(), "7".into(), "1".into())));
    assert!(ids("fxt2fx1002").is_some() && ids("fxt2fx1003").is_none(), "an entry is not rebuilt");
    let (stop, take_profit) = (OrderClientId::new("fxt2fx1001"), OrderClientId::new("fxt2fx1002"));
    assert!(
        !exits.get(id_key(&stop)).expect("held").unknown_legs()
            && !exits.get(id_key(&take_profit)).expect("held").unknown_legs()
    );
    assert!(
        routes.placed_here(&"416262401".into()),
        "a second order client id's exit of its rate does not take it over"
    );
    assert!(
        !routes.placed_here(&"416262403".into())
            && routes.routes().contains_key(&OrderVenueId::new("416262403"))
    );

    let mut venue = Script::new(&book.0, &book.1);
    let group = exits.get_mut(id_key(&stop)).expect("the stop");
    let (evs, gone) = super::cancel_exit(group, &mut routes, id_key(&stop), &mut venue);
    assert!(gone);
    assert!(
        matches!(&evs[..], [Event::OrderCanceled(c)] if c.order_client_id == key("fxt2fx1001")),
        "{evs:?}"
    );
    assert_eq!(venue.log, ["delete 416262401"]);
    assert!(
        !routes.routes().contains_key(&OrderVenueId::new("416262401")),
        "the venue's echo of it is unroutable"
    );
    assert_eq!(
        crate::execution::registry::process().order_client_id_of(&"416262401".into()),
        None,
        "and the listing names it no more"
    );

    venue.delete_refused.insert("416262402".into());
    let group = exits.get_mut(id_key(&take_profit)).expect("the take-profit");
    let (evs, gone) = super::cancel_exit(group, &mut routes, id_key(&take_profit), &mut venue);
    assert!(!gone);
    // `ExitsResting`, its legs naming the venue's own words.
    let resting =
        crate::refusals::RefusalFxcmOrder::ExitsResting { left: 1, of: 1, legs: String::new() };
    let says_why = |e: &vike_errors::ErrorCode| {
        e.id == resting.error_code().id
            && e.params().iter().any(|p| {
                matches!(p, vike_errors::ParamValue::Text(t) if t.written().contains("ORA-refused"))
            })
    };
    assert!(
        matches!(&evs[..], [Event::OrderCancelRejected(r)] if r.error.map(vike_errors::NestedError::written).as_ref().is_some_and(says_why)),
        "the venue's own words: {evs:?}"
    );
    assert!(routes.routes().contains_key(&OrderVenueId::new("416262402")));
}

/// **One leg of several is never told as the whole order filled.** The core holds the first leg's id of a stop over two
/// trades; the venue lists the other leg too, at the same rate, and nothing names it (it may be this order's or anyone's).
/// So the re-taught leg's fill is a PARTIAL fill and the other exit stays unrouted (its fill publishes nothing, as before
/// the re-teaching). The control: the same stop with no such exit beside it fills the order.
#[test]
fn a_re_taught_exit_beside_an_unnamed_one_like_it_tells_its_fill_as_partial() {
    let two = venue_book(
        &["187100011", "187100012"],
        &[("416262411", "187100011", "S", 1.085), ("416262412", "187100012", "S", 1.085)],
    );
    let (mut routes, mut placed, mut closes, mut exits) =
        adopt(&[("416262411", "fxt2fx1011")], &two);
    assert!(exits.get(key("fxt2fx1011")).expect("held").unknown_legs());
    let mut fold =
        |v: serde_json::Value| folded(&v, &mut routes, &mut placed, &mut closes, &mut exits);
    let evs = fold(fill_envelope("416262411", "187100011-close-416262411", "S", 1000));
    assert_eq!(event_names(&evs), ["Fill", "OrderPartiallyFilled"]);
    assert!(
        matches!(&evs[1], Event::OrderPartiallyFilled(p) if p.order_client_id == key("fxt2fx1011")),
        "{evs:?}"
    );
    assert!(fold(fill_envelope("416262412", "187100012-close-416262412", "S", 1000)).is_empty());
    assert!(exits.contains_key(key("fxt2fx1011")), "the order lives until the core cancels it");

    // the other leg named by another order of this process is not unknown: the fill is the order's own
    let (_, _, _, exits) = adopt(&[("416262411", "fxt2fx1021"), ("416262412", "fxt2fx1022")], &two);
    assert!(
        !exits.get(key("fxt2fx1021")).expect("held").unknown_legs()
            && !exits.get(key("fxt2fx1022")).expect("held").unknown_legs()
    );

    let one = venue_book(&["187100011"], &[("416262411", "187100011", "S", 1.085)]);
    let (mut routes, mut placed, mut closes, mut exits) =
        adopt(&[("416262411", "fxt2fx1031")], &one);
    let evs = folded(
        &fill_envelope("416262411", "187100011-close-416262411", "S", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
        &mut exits,
    );
    assert_eq!(event_names(&evs), ["Fill", "OrderFilled"]);
    assert!(exits.is_empty() && placed.is_empty(), "the order ended");
}

/// An exits listing that cannot be read rebuilds nothing (it is not known whether the order is an exit or an entry; the
/// routes stand, as before the rebuild) and says why at the cancel; an order this thread already holds is never
/// overwritten by a teaching of it.
#[test]
fn a_teaching_rebuilds_nothing_over_an_unread_listing_or_an_order_held_here() {
    let (tx, rx) = std::sync::mpsc::channel();
    let one = || teaching(&[("416262441", "fxt2fx1041", "EURUSD")]);
    tx.send(one()).expect("lane");
    let (mut routes, mut placed, mut exits, mut unbuilt) = (
        RouteTable::default(),
        OrderKeyIndex::default(),
        OrderKeyIndex::default(),
        OrderKeyIndex::default(),
    );
    super::adopt_taught(
        &rx,
        &mut routes,
        &mut placed,
        &mut exits,
        &mut unbuilt,
        || Err("timeout".to_string()),
        || panic!("an order that may be an exit is never read as an entry"),
    );
    assert!(
        routes.routes().contains_key(&OrderVenueId::new("416262441"))
            && placed.is_empty()
            && exits.is_empty()
    );
    assert!(
        super::nothing_to_act_on(&unbuilt, key("fxt2fx1041"), &table())
            .to_string()
            .contains("not known whether")
    );

    let book = venue_book(&["187100041"], &[("416262441", "187100041", "S", 1.085)]);
    placed.insert(key("fxt2fx1041"), exit_order("416262441"));
    tx.send(one()).expect("lane");
    super::adopt_taught(
        &rx,
        &mut routes,
        &mut placed,
        &mut exits,
        &mut unbuilt,
        || {
            Ok((
                crate::execution::close::parse_open_trades(&book.0)?,
                crate::execution::exit::parse_open_exits(&book.1)?,
            ))
        },
        || panic!("nothing to read"),
    );
    assert!(exits.is_empty(), "held here already: left as it is");
}

/// **A cancel of a pre-restart resting ENTRY deletes it at the venue.** The exits read lists neither order, so both are
/// entries: each is rebuilt from the login's account id and the offer id of its own symbol's Offers row, and a cancel
/// sends `forex_connect_delete_order` with exactly those ids and ends the order; a venue refusal is the NON-terminal advisory in
/// the venue's words and the order stays held.
#[test]
fn a_re_taught_entry_is_rebuilt_from_the_account_and_offers_and_its_cancel_deletes_it_at_the_venue()
{
    let offers = offers_json(&[("EUR/USD", Some("1")), ("GBP/USD", Some("2"))]);
    let ((mut routes, mut placed, _, exits), unbuilt) = adopt_with(
        teaching(&[("416262501", "fxt2fx1101", "EURUSD"), ("416262502", "fxt2fx1102", "GBPUSD")]),
        &venue_book(&[], &[]),
        Ok(("7", &offers)),
    );
    assert!(exits.is_empty() && unbuilt.is_empty(), "{unbuilt:?}");
    let ids =
        |p: &super::PlacedOrder| (p.order_id.clone(), p.account_id.clone(), p.offer_id.clone());
    let (first, second) = (OrderClientId::new("fxt2fx1101"), OrderClientId::new("fxt2fx1102"));
    assert_eq!(
        ids(placed.get(id_key(&second)).expect("held")),
        ("416262502".into(), "7".into(), "2".into())
    );

    let mut asked = Vec::new();
    let event = super::cancel_resting(&mut placed, &mut routes, &unbuilt, id_key(&first), |p| {
        asked.push(ids(p));
        Ok(super::OrderCancelAck::Canceled)
    });
    assert!(
        matches!(&event, Event::OrderCanceled(c) if c.order_client_id == key("fxt2fx1101")),
        "{event:?}"
    );
    assert_eq!(asked, [("416262501".into(), "7".to_string(), "1".to_string())]);
    assert!(
        !placed.contains_key(id_key(&first))
            && !routes.routes().contains_key(&OrderVenueId::new("416262501"))
    );

    let event = super::cancel_resting(&mut placed, &mut routes, &unbuilt, id_key(&second), |_| {
        Err(crate::transport::sys::FxcmError::Native {
            code: -6,
            message: "ORA-20103: order not found".into(),
        })
    });
    let said = crate::refusals::RefusalFxcmOrder::Native {
        code: -6,
        message: "ORA-20103: order not found".into(),
    };
    assert!(
        matches!(&event, Event::OrderCancelRejected(r)
            if r.error == said.checked_error().map(vike_errors::NestedError::new)),
        "the venue's own words: {event:?}"
    );
    assert!(
        placed.contains_key(id_key(&second))
            && routes.routes().contains_key(&OrderVenueId::new("416262502"))
    );
}

/// **An entry that cannot be rebuilt is refused in words that say why** (the Offers read failed, its symbol has no row,
/// the row has no offer id from a shim older than the instrument terms), never with the bare "no resting order", and
/// nothing is sent; a modify reads the same words. An order no teaching named keeps the three-case sentence.
#[test]
fn a_re_taught_entry_that_cannot_be_rebuilt_is_refused_in_words() {
    let refused = |entry: Result<(&str, &str), &str>, symbol: &str, says: &str| {
        let ((mut routes, mut placed, _, _), unbuilt) = adopt_with(
            teaching(&[("416262601", "fxt2fx1201", symbol)]),
            &venue_book(&[], &[]),
            entry,
        );
        assert!(placed.is_empty(), "{says}");
        let event =
            super::cancel_resting(&mut placed, &mut routes, &unbuilt, key("fxt2fx1201"), |_| {
                unreachable!("nothing is sent for an order that was not rebuilt")
            });
        let why = super::nothing_to_act_on(&unbuilt, key("fxt2fx1201"), &routes.sessions);
        let words = why.to_string();
        assert!(words.contains(says) && words.contains("by hand"), "{says}: {words}");
        assert!(words.contains("was placed before the gatewayhub restarted"), "{words}");
        match &event {
            Event::OrderCancelRejected(r) => {
                assert_eq!(
                    r.error,
                    why.checked_error().map(vike_errors::NestedError::new),
                    "{says}"
                );
                assert_eq!(
                    why.id().failure_outcome(),
                    vike_utility::errors::FailureOutcome::NotSent,
                    "{says}: nothing was sent"
                );
            }
            other => panic!("{says}: {other:?}"),
        }
        assert!(
            super::nothing_to_act_on(&unbuilt, key("fxt2fx1201"), &table())
                .to_string()
                .contains(says)
        );
    };
    refused(Err("the Offers table could not be read: timeout"), "EURUSD", "timeout");
    let with_ids = offers_json(&[("EUR/USD", Some("1"))]);
    refused(Ok(("7", &with_ids)), "USDZAR", "not in the venue's Offers table");
    let without = offers_json(&[("EUR/USD", None)]);
    refused(Ok(("7", &without)), "EURUSD", "carries no offer id");
    assert!(
        super::nothing_to_act_on(&OrderKeyIndex::default(), key("c-x"), &table())
            .to_string()
            .contains("never placed here")
    );
}
