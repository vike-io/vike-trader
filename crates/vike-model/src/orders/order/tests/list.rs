//! The linked groups: a bracket, an order list and a ladder, and the contingency words.

use super::*;
use crate::test_support::{key, keys, table};

#[test]
fn build_bracket_wires_oto_oco_linkage() {
    let spec = OrderBracket {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1, // long entry
        qty: 3.0,
        entry_price: Some(100.0), // limit entry
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let [entry, stop_loss, take_profit] = build_bracket(&spec, key("E"), key("S"), key("T"));

    // shared order-list id = the entry order client id; the three orders all carry it
    assert_eq!(entry.order_list_id, Some(key("E")));
    assert_eq!(stop_loss.order_list_id, Some(key("E")));
    assert_eq!(take_profit.order_list_id, Some(key("E")));

    // entry: OTO parent, limit, long, links to both exits
    assert_eq!(entry.contingency_type, Some(ContingencyType::Oto));
    assert_eq!(entry.order_type, OrderType::Limit);
    assert_eq!(entry.side, 1);
    assert_eq!(entry.price, Some(100.0));
    assert_eq!(entry.parent_order_id, None);
    assert_eq!(entry.linked_order_ids, keys(&["S", "T"]));

    // stop-loss: OCO child of entry, opposite side, reduce-only, stop @ trigger, links to TP
    assert_eq!(stop_loss.contingency_type, Some(ContingencyType::Oco));
    assert_eq!(stop_loss.parent_order_id, Some(key("E")));
    assert_eq!(stop_loss.side, -1);
    assert!(stop_loss.reduce_only);
    assert_eq!(stop_loss.order_type, OrderType::Stop);
    assert_eq!(stop_loss.trigger_price, Some(95.0));
    assert_eq!(stop_loss.linked_order_ids, keys(&["T"]));

    // take-profit: OCO child of entry, opposite side, reduce-only, limit @ tp, links to SL
    assert_eq!(take_profit.contingency_type, Some(ContingencyType::Oco));
    assert_eq!(take_profit.parent_order_id, Some(key("E")));
    assert_eq!(take_profit.side, -1);
    assert!(take_profit.reduce_only);
    assert_eq!(take_profit.order_type, OrderType::Limit);
    assert_eq!(take_profit.price, Some(110.0));
    assert_eq!(take_profit.linked_order_ids, keys(&["S"]));
    // a spec that names no account builds three legs that name none
    assert!([&entry, &stop_loss, &take_profit].iter().all(|o| o.account.is_none()));
}

/// A bracket NAMES its account, and all three legs carry it: the entry is routed by it and the
/// held exits are released onto the engine it resolved to. `Some(Default)` is carried too — it is a
/// NAME, and routes differently from `None` on a venue that runs two engines.
#[test]
fn build_bracket_carries_the_account_onto_all_three_legs() {
    use crate::accounts::account_keys::AccountLabel;
    for account in [AccountLabel::parse("PERP").unwrap(), AccountLabel::Default] {
        let spec = OrderBracket {
            venue: crate::Venue::Binance,
            symbol: "BTCUSDT.P".into(),
            side: 1,
            qty: 1.0,
            entry_price: None,
            stop_loss: 95.0,
            take_profit: 110.0,
            account: Some(account),
            order_client_id: None,
        };
        for leg in build_bracket(&spec, key("E"), key("S"), key("T")) {
            assert_eq!(leg.account, Some(account), "{:?}", leg.order_client_id);
        }
    }
}

/// The spec is journaled and sent between crates as JSON: an account-less spec is BYTE-IDENTICAL to the
/// pre-field one (no `account` key), a record written before the field reads back as `None`, and a
/// named spec round-trips, the unlabelled account included (its own `AccountLabel` serde refuses it,
/// which is why the field goes through `wire_account_option`).
#[test]
fn a_bracket_spec_serialises_its_account_only_when_named_and_reads_an_old_record() {
    use crate::accounts::account_keys::AccountLabel;
    let spec = |account| OrderBracket {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account,
        order_client_id: None,
    };
    let bare = serde_json::to_string(&spec(None)).unwrap();
    assert!(!bare.contains("account"), "{bare}");
    let old = r#"{"venue":"binance","symbol":"BTCUSDT.P","side":1,"qty":1.0,
                  "entry_price":100.0,"stop_loss":95.0,"take_profit":110.0}"#;
    assert_eq!(serde_json::from_str::<OrderBracket>(old).unwrap(), spec(None));
    for account in [AccountLabel::parse("PERP").unwrap(), AccountLabel::Default] {
        let named = spec(Some(account));
        let json = serde_json::to_string(&named).expect("a named spec serialises");
        assert_eq!(serde_json::from_str::<OrderBracket>(&json).unwrap(), named, "{json}");
    }
}

/// The type's words are the upper-case bytes the `String` field carried (`"OTO"`, `"OCO"`; the
/// whole-request pin is `bracket_leg_shaped_request_is_byte_identical_too`), `"OUO"` beside them, and
/// no other spelling reads.
#[test]
fn contingency_type_words_are_the_bytes_the_string_carried() {
    for (kind, word) in [
        (ContingencyType::Oto, r#""OTO""#),
        (ContingencyType::Oco, r#""OCO""#),
        (ContingencyType::Ouo, r#""OUO""#),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), word);
        assert_eq!(serde_json::from_str::<ContingencyType>(word).unwrap(), kind);
    }
    assert!(serde_json::from_str::<ContingencyType>(r#""oco""#).is_err());
}

fn bracket_shaped_list() -> OrderList {
    let leg =
        |side, order_type, price, trigger_price, parent: Option<usize>, linked: Vec<usize>| {
            OrderListLeg {
                side,
                qty: 3.0,
                order_type,
                price,
                trigger_price,
                trail: None,
                reduce_only: parent.is_some(),
                time_in_force: TimeInForce::Gtc,
                parent,
                contingency: (!linked.is_empty()).then_some(ContingencyType::Oco),
                linked,
                order_client_id: None,
            }
        };
    OrderList {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        legs: vec![
            leg(1, OrderType::Limit, Some(100.0), None, None, vec![]),
            leg(-1, OrderType::Stop, None, Some(95.0), Some(0), vec![2]),
            leg(-1, OrderType::Limit, Some(110.0), None, Some(0), vec![1]),
        ],
        account: None,
    }
}

/// The test table's keys of the first `n` leg ids: what the list names and is built with.
fn id_keys(n: usize) -> Vec<OrderIdKey> {
    keys(&["E", "S", "T", "U", "V"][..n])
}

/// A list names every leg's order id or none: the ids it names are the ones it is built with, and a
/// list naming only some, an empty one or one twice is refused at the model's door. No id is the bytes
/// the leg always had.
#[test]
fn an_order_list_names_every_legs_order_id_or_none() {
    let mut spec = bracket_shaped_list();
    assert_eq!(spec.client_order_client_ids(&table()), Ok(None));
    assert!(!serde_json::to_string(&spec.legs[0]).unwrap().contains("order_client_id"));
    for (leg, id) in spec.legs.iter_mut().zip(["E", "S", "T"]) {
        leg.order_client_id = Some(key(id));
    }
    assert_eq!(spec.client_order_client_ids(&table()), Ok(Some(id_keys(3))));
    assert_eq!(
        build_order_list(&spec, &id_keys(3), &table()).unwrap()[1].order_client_id,
        key("S")
    );
    assert!(build_order_list(&spec, &keys(&["E", "S", "X"]), &table()).is_err(), "not its ids");

    let mut some = spec.clone();
    some.legs[2].order_client_id = None;
    let err = build_order_list(&some, &id_keys(3), &table()).unwrap_err().to_string();
    assert!(err.contains("every leg's order id or none: 2 of its 3"), "{err}");
    let mut twice = spec.clone();
    twice.legs[2].order_client_id = Some(key("S"));
    let err = twice.client_order_client_ids(&table()).unwrap_err().to_string();
    assert!(err.contains("order id S is named twice"), "the text, rendered: {err}");
    let mut empty = spec;
    empty.legs[0].order_client_id = Some(OrderIdKey::EMPTY);
    assert!(empty.client_order_client_ids(&table()).unwrap_err().to_string().contains("empty"));
}

/// ONE shape of linkage: the list a bracket is builds exactly the three requests `build_bracket` does.
#[test]
fn an_order_list_shaped_as_a_bracket_builds_the_bracket() {
    let spec = OrderBracket {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 3.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let built = build_order_list(&bracket_shaped_list(), &id_keys(3), &table()).unwrap();
    assert_eq!(built, build_bracket(&spec, key("E"), key("S"), key("T")).to_vec());
}

/// The ladder: the entry is the OTO parent of the stop and every target; the stop (whole size) and
/// each target are linked OUO both ways; targets are not linked to one another.
#[test]
fn build_ladder_links_the_stop_and_each_target_ouo() {
    let spec = LadderSpec {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 0.3,
        entry_price: None,
        stop_loss: 105.0,
        // sums to the entry's size in decimals, past it by a float residue: still a ladder
        targets: vec![
            LadderTarget { price: 95.0, qty: 0.1 },
            LadderTarget { price: 90.0, qty: 0.2 },
        ],
        account: None,
    };
    let [entry, stop, t1, t2] = <[OrderRequest; 4]>::try_from(
        build_order_list(&build_ladder(&spec).unwrap(), &id_keys(4), &table()).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (entry.order_type.clone(), entry.side, entry.parent_order_id),
        (OrderType::Market, -1, None)
    );
    assert_eq!(entry.contingency_type, Some(ContingencyType::Oto));
    assert_eq!(
        entry.linked_order_ids,
        id_keys(4)[1..].to_vec(),
        "the entry links its three children"
    );
    assert_eq!(
        (stop.order_type.clone(), stop.trigger_price, stop.qty),
        (OrderType::Stop, Some(105.0), 0.3)
    );
    assert_eq!(stop.linked_order_ids, keys(&["T", "U"]));
    for (t, px, qty) in [(&t1, 95.0, 0.1), (&t2, 90.0, 0.2)] {
        assert_eq!((t.order_type.clone(), t.price, t.qty), (OrderType::Limit, Some(px), qty));
        assert_eq!(t.linked_order_ids, keys(&["S"]), "a target links the stop alone");
    }
    for exit in [&stop, &t1, &t2] {
        assert_eq!(exit.contingency_type, Some(ContingencyType::Ouo));
        assert_eq!(exit.parent_order_id, Some(key("E")));
        assert!(exit.reduce_only && exit.side == 1, "{:?}", exit.order_client_id);
    }
    assert!([&entry, &stop, &t1, &t2].iter().all(|o| o.order_list_id == Some(key("E"))));

    for (targets, why) in [
        (vec![], "one take-profit target"),
        (vec![LadderTarget { price: 95.0, qty: 0.0 }], "above zero"),
        (vec![LadderTarget { price: 95.0, qty: 0.2 }; 2], "past the entry"),
    ] {
        let err = build_ladder(&LadderSpec { targets, ..spec.clone() }).unwrap_err().to_string();
        assert!(err.contains(why), "{err}");
    }
}

/// A list whose links the contingency book cannot resolve is refused in words, nothing built; the judge alone
/// (`order_list_build_refusal`, which builds nothing) answers each refusal the build gives, and passes the list it
/// builds.
#[test]
fn build_order_list_refuses_links_the_book_cannot_resolve() {
    type Edit = fn(&mut Vec<OrderListLeg>);
    let refused = |edit: Edit, n: usize| {
        let mut spec = bracket_shaped_list();
        edit(&mut spec.legs);
        let err = build_order_list(&spec, &id_keys(n), &table()).unwrap_err();
        assert_eq!(order_list_build_refusal(&spec, &id_keys(n), &table()), Err(err.clone()));
        err.to_string()
    };
    assert_eq!(order_list_build_refusal(&bracket_shaped_list(), &id_keys(3), &table()), Ok(()));
    let cases: [(Edit, usize, &str); 8] = [
        (|l| l.truncate(1), 1, "two legs"),
        (|_| {}, 2, "order ids for 3 legs"),
        (|l| l[1].parent = Some(2), 3, "not an earlier leg"),
        (|l| l[1].contingency = Some(ContingencyType::Oto), 3, "OCO or OUO"),
        (|l| l[1].linked = vec![0], 3, "cannot link leg 0"),
        (|l| l[1].linked = vec![2, 2], 3, "cannot link leg 2"),
        (|l| l[2].contingency = Some(ContingencyType::Ouo), 3, "back with the same type"),
        (
            |l| {
                l[1].parent = None;
                l[1].linked.clear();
                l[1].contingency = None;
                l[2].linked.clear();
                l[2].contingency = None;
            },
            3,
            "leg 1 is linked to nothing",
        ),
    ];
    for (edit, n, why) in cases {
        let err = refused(edit, n);
        assert!(err.contains(why), "{why}: {err}");
    }
}

#[test]
fn bracket_leg_shaped_request_is_byte_identical_too() {
    crate::test_support::in_table(|| {
        // Second compatibility pin: the byte-identity claim must hold for the CONTINGENCY-carrying
        // payloads that actually dominate the journal, not just a plain limit order.
        let req = OrderRequest {
            order_client_id: key("S"),
            venue: crate::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 3.0,
            order_type: OrderType::Stop,
            trigger_price: Some(95.0),
            reduce_only: true,
            timestamp: 7,
            parent_order_id: Some(key("E")),
            linked_order_ids: keys(&["T"]),
            order_list_id: Some(key("E")),
            contingency_type: Some(ContingencyType::Oco),
            on_close: true,
            ..Default::default()
        };
        let js = serde_json::to_string(&req).unwrap();
        assert_eq!(
            js,
            r#"{"order_client_id":"S","venue":"binance","symbol":"BTCUSDT","side":-1,"qty":3.0,"order_type":"stop","price":null,"trigger_price":95.0,"reduce_only":true,"time_in_force":"GTC","gtd_expiry":null,"timestamp":7,"parent_order_id":"E","linked_order_ids":["T"],"order_list_id":"E","contingency_type":"OCO","weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":true}"#
        );
        assert!(!js.contains("combo_legs"));
        assert_eq!(serde_json::from_str::<OrderRequest>(&js).unwrap(), req);
    })
}

#[test]
fn build_bracket_market_entry_short() {
    let spec = OrderBracket {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: -1, // short entry
        qty: 1.0,
        entry_price: None, // market entry
        stop_loss: 105.0,
        take_profit: 90.0,
        account: None,
        order_client_id: None,
    };
    let [entry, stop_loss, take_profit] = build_bracket(&spec, key("E"), key("S"), key("T"));
    assert_eq!(entry.order_type, OrderType::Market);
    assert_eq!(entry.price, None);
    // exits are the opposite (long) side, sized to the entry
    assert_eq!(stop_loss.side, 1);
    assert_eq!(take_profit.side, 1);
    assert_eq!(stop_loss.qty, 1.0);
    assert_eq!(take_profit.qty, 1.0);
}
