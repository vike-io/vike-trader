//! The order rows of `trade order ls`: the filter, each row's account, the JSON, a refusal, the float tail.

use super::*;

#[test]
fn a_venue_filter_selects_only_that_venues_orders() {
    let s = snap_with(vec![order("a", "binance", "BTCUSDT"), order("b", "okx", "BTCUSDT")]);
    let book = crate::cmd::trade::selector::parse("binance").unwrap();
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, Some(&book), None);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].order_client_id, "a");
}

// ⚠ Named in lowercase ("flat", not "FLAT"): the literal brief spelling trips rustc's
// `non_snake_case` lint, and this crate's `cargo clippy -- -D warnings` gate denies every
// warning, that one included. The behaviour under test is unchanged.
#[test]
fn json_is_flat_and_every_row_carries_its_own_venue_and_account() {
    let s = snap_with(vec![order("a", "binance", "BTCUSDT")]);
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    let arr = v.as_array().expect("the document is an ARRAY, never a nesting");
    assert_eq!(arr[0]["venue"], "binance");
    assert!(
        arr[0].get("account").is_some(),
        "the account KEY is always present - absent means the wire named none, and a machine \
             reader must not have to infer which book a row belongs to"
    );
}

/// An order with no `account` beside a block of its venue, on a node that says `tier` or not.
fn venue_with_tier(account: Option<&str>, tier: Option<&str>) -> VenueBlockWire {
    VenueBlockWire { tier: tier.map(Into::into), ..venue_block("bybit", account, vec![]) }
}

/// **Each row names its account**: a labelled order says which; an unnamed one on a node that names
/// them (any block carries a `tier`) is the default account, in both output shapes.
#[test]
fn every_order_row_names_its_account() {
    let mut s = snap_with(vec![
        OrderViewWire {
            account: Some(vike_tradehub_client::wire::account_label(Some("DEMO"))),
            ..order("a", "bybit", "BTCUSDT")
        },
        OrderViewWire {
            account: Some(vike_tradehub_client::wire::account_label(Some("LIVE"))),
            ..order("b", "bybit", "BTCUSDT")
        },
        order("c", "bybit", "BTCUSDT"),
    ]);
    s.venues = vec![venue_with_tier(Some("DEMO"), Some("demo"))];
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(v[0]["account"], "DEMO");
    assert_eq!(v[1]["account"], "LIVE");
    assert!(v[2]["account"].is_null(), "the unlabelled account is wire-null: {v}");
    assert!(rows.iter().all(|r| r.account_known), "{rows:?}");

    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let cell = |order_client_id: &str| {
        let line = table.lines().find(|l| l.starts_with(order_client_id)).expect(order_client_id);
        line.split_whitespace().nth(2).expect("the ACCOUNT cell").to_string()
    };
    assert_eq!((cell("a"), cell("b"), cell("c")), ("DEMO".into(), "LIVE".into(), "-".into()));
}

/// **An older node's silence is never the default account** (`OrderViewWire::account`'s doc): with no
/// `tier` on any block, an unnamed order is the account of the one block its venue has, and with
/// several, or none, nobody can say, which the row says.
#[test]
fn an_unnamed_order_on_an_older_node_is_its_one_blocks_or_unknown() {
    let mut s = snap_with(vec![order("a", "bybit", "BTCUSDT")]);
    s.venues = vec![venue_with_tier(Some("ALT"), None)];
    let row = order_rows(vike_errors::HubKey::LOCAL, &s, None, None).remove(0);
    assert_eq!((row.account.and_then(|l| l.text()), row.account_known), (Some("ALT"), true));

    s.venues.push(venue_with_tier(None, None));
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);
    assert_eq!((rows[0].account.and_then(|l| l.text()), rows[0].account_known), (None, false));
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert!(v[0]["account"].is_null());
    assert_eq!(v[0]["account_known"], false);
    assert!(
        rows_table(vike_errors::HubKey::LOCAL, &rows)
            .lines()
            .nth(1)
            .expect("the row")
            .contains(" ? "),
        "{rows:?}"
    );

    s.venues.clear();
    assert!(
        !order_rows(vike_errors::HubKey::LOCAL, &s, None, None)[0].account_known,
        "no block says nothing either"
    );
}

/// **A resting trailing order shows its terms**: the trail, a trailing limit's offset and the activation, in
/// the table's last cell and as three JSON keys on its row only; every other row keeps its bytes (a stop's
/// trigger is not an activation, and a limit row grows no key).
#[test]
fn a_trailing_order_shows_its_trail_offset_and_activation_and_no_other_row_changes() {
    let trailing = OrderViewWire {
        order_type: vike_model::OrderType::from_stored("trailing_limit"),
        price: None,
        trigger_price: Some(70_000.0),
        trail: Some(50.0),
        limit_offset: Some(5.0),
        ..order("t", "okx", "BTC-USDT-SWAP")
    };
    let stop = OrderViewWire {
        order_type: vike_model::OrderType::from_stored("stop"),
        price: None,
        trigger_price: Some(60_000.0),
        ..order("s", "okx", "BTC-USDT-SWAP")
    };
    let limit = order("l", "okx", "BTC-USDT-SWAP");
    let plain_before = rows_json(
        vike_errors::HubKey::LOCAL,
        &order_rows(
            vike_errors::HubKey::LOCAL,
            &snap_with(vec![limit.clone(), stop.clone()]),
            None,
            None,
        ),
        &[],
    );
    let rows =
        order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![trailing, limit, stop]), None, None);

    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let line = |order_client_id: &str| {
        table.lines().find(|l| l.starts_with(order_client_id)).expect(order_client_id).to_string()
    };
    assert!(line("t").ends_with(" trail=50 offset=5 activation=70000"), "{table}");
    assert!(line("l").ends_with(" -") && line("s").ends_with(" -"), "{table}");

    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(v[0]["trail"], 50.0);
    assert_eq!(v[0]["limit_offset"], 5.0);
    assert_eq!(v[0]["activation"], 70_000.0);
    let after: serde_json::Value = serde_json::Value::Array(v.as_array().unwrap()[1..].to_vec());
    let before: serde_json::Value = serde_json::from_str(&plain_before).unwrap();
    assert_eq!(after, before, "the limit and the stop rows keep their bytes");
}

#[test]
fn an_empty_result_is_an_empty_array_and_not_an_error() {
    let rows = order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![]), None, None);
    assert_eq!(rows_json(vike_errors::HubKey::LOCAL, &rows, &[]).trim(), "[]");
}

#[test]
fn the_table_names_every_column_even_when_there_are_no_rows() {
    let table = rows_table(vike_errors::HubKey::LOCAL, &[]);
    for header in ["ORDER_CLIENT_ID", "VENUE", "SYMBOL", "SIDE", "QTY", "STATUS"] {
        assert!(table.contains(header), "the header row must survive an empty result");
    }
}

/// **`trade order ls` puts a v2 id's words beside it** (decision 0270's decode surfaces), `-` beside a v1 id in the
/// same table, every later column still aligned; a table of v1 ids alone has no WORDS column and keeps its bytes.
#[test]
fn trade_order_ls_shows_a_v2_ids_words_beside_it() {
    let v1 = order("a", "bybit", "BTCUSDT");
    assert!(
        !rows_table(
            vike_errors::HubKey::LOCAL,
            &order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![v1.clone()]), None, None)
        )
        .contains("WORDS")
    );
    let id = "C00000Bq7w2e9r4t1y6OL";
    let rows = order_rows(
        vike_errors::HubKey::LOCAL,
        &snap_with(vec![order(id, "bybit", "BTCUSDT"), v1]),
        None,
        None,
    );
    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    assert!(table.lines().next().expect("the header").contains(" WORDS "), "{table}");
    let line = |order_client_id: &str| {
        table.lines().find(|l| l.starts_with(order_client_id)).expect(order_client_id).to_string()
    };
    let said = "CLI (by hand) · no strategy · account #11 · opens or adds long";
    assert!(line(id).contains(said), "{table}");
    assert_eq!(line("a ").split_whitespace().nth(1), Some("-"), "{table}");
    let venue_at = |l: String| l.split(" bybit ").next().expect("a cell").chars().count();
    assert_eq!(venue_at(line(id)), venue_at(line("a ")), "the columns after it align:\n{table}");

    // `--json`: an additive `words` key on the v2 row only.
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(v[0]["words"], said, "{v}");
    assert!(v[1].get("words").is_none(), "a v1 row keeps its bytes: {v}");
}

/// The catalog id `word` with `why` in its one hole (`order.submit.terms` is `{why}`), as it travels.
fn said(word: &str, why: &str) -> vike_errors::ErrorCode {
    let entry = vike_errors_table::entry_of_word(word).expect("a catalog id this build knows");
    vike_errors::ErrorCode::of(entry.id, [vike_errors::ParamValue::text(why)])
}

/// `order ls` names WHY a refused order was refused, from its `error`: the JSON row always carries a `reason` key
/// (null when the node sent none) and the error's id in its own `refusal_id` key on that row only, and the table
/// ends with a REASON column, `error [<id>]: <words>`.
#[test]
fn a_refused_order_shows_its_reason_in_json_and_in_the_table() {
    let why = "INVALID_REQUEST: more digits than symbol allows";
    let mut refused = order("a", "ctrader", "EURUSD");
    refused.status = "REJECTED".into();
    refused.error = Some(said("order.submit.terms", why).into());
    let s = snap_with(vec![refused, order("b", "ctrader", "GBPUSD")]);
    let rows = order_rows(vike_errors::HubKey::LOCAL, &s, None, None);

    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(
        (v[0]["reason"].as_str(), v[0]["refusal_id"].as_str()),
        (Some(why), Some("order.submit.terms"))
    );
    assert!(v[1].get("reason").is_some_and(serde_json::Value::is_null), "the key is always there");
    assert!(v[1].get("refusal_id").is_none(), "{}", v[1]);

    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let mut lines = table.lines();
    assert!(lines.next().unwrap().ends_with(" REASON"), "{table}");
    assert!(lines.next().unwrap().ends_with(&format!(" error [order.submit.terms]: {why}")));
    assert!(lines.next().unwrap().ends_with(" -"), "an order with no reason reads `-`");
}

/// A refusal that carries its `error` (decision 0319) reads it in the table's words under its OWN id (the owner's B2),
/// in the table and in JSON: the words the producer set it from, byte for byte. An id this build's table does not
/// know reads `error #<n>`.
#[test]
fn a_refusal_with_an_error_reads_it_under_its_own_id() {
    let old = vike_model::RefusalOrderDenialId::MountStopped.template();
    let mut refused = order("a", "ctrader", "EURUSD");
    refused.status = "REJECTED".into();
    refused.error = Some(vike_model::RefusalOrderDenial::MountStopped.error_code().into());
    let rows =
        order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![refused.clone()]), None, None);
    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    assert!(
        table
            .lines()
            .nth(1)
            .unwrap()
            .ends_with(&format!(" error [order.risk.mount_stopped]: {old}")),
        "{table}"
    );
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(
        (v[0]["reason"].as_str(), v[0]["refusal_id"].as_str()),
        (Some(old), Some("order.risk.mount_stopped"))
    );
    refused.error = Some(vike_errors::ErrorCode::of(vike_errors::ErrorId(7), []).into());
    let table = rows_table(
        vike_errors::HubKey::LOCAL,
        &order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![refused]), None, None),
    );
    assert!(table.lines().nth(1).unwrap().ends_with(" error [#0000000000000007]"), "{table}");
}

/// A refusal that carries its `error` arrives with no words and no id (SPEC_NO_TEXT §4): the JSON row still says
/// both, in the table's words, under the error's own id.
#[test]
fn a_refusal_with_only_its_error_has_its_words_and_id_in_json() {
    let mut refused = order("a", "ctrader", "EURUSD");
    refused.status = "REJECTED".into();
    refused.error = Some(vike_model::RefusalOrderDenial::MountStopped.error_code().into());
    let rows = order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![refused]), None, None);
    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(
        (v[0]["reason"].as_str(), v[0]["refusal_id"].as_str()),
        (Some("mount-stopped"), Some("order.risk.mount_stopped"))
    );
}

/// `order ls` is the table the OKX demo showed `80925.93000000001` in (the venue held `80925.93`): the
/// engine's price is `round_to_step`'s `n * tick`, one ULP off its grid point. The table shortens it
/// (as the preview does), while `--json` keeps the engine's exact value, a number a script parses back.
#[test]
fn order_ls_spells_a_grid_multiple_without_its_float_tail_and_json_keeps_the_value() {
    let noisy_price = 8_092_593.0_f64 * 0.01;
    let noisy_quantity = 7.0_f64 * 0.01 * 0.01;
    assert_eq!(noisy_price.to_string(), "80925.93000000001");
    let mut o = order("b99okxmkt", "okx", "BTC-USDT-SWAP");
    o.price = Some(noisy_price);
    o.qty = noisy_quantity;
    o.filled_qty = noisy_quantity;
    let rows = order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![o]), None, None);

    let table = rows_table(vike_errors::HubKey::LOCAL, &rows);
    let row = table.lines().nth(1).expect("one order row");
    assert!(row.split_whitespace().any(|c| c == "80925.93"), "{table}");
    assert_eq!(row.split_whitespace().filter(|c| *c == "0.0007").count(), 2, "{table}");
    assert!(!table.contains("80925.93000000001"), "{table}");

    let v: serde_json::Value =
        serde_json::from_str(&rows_json(vike_errors::HubKey::LOCAL, &rows, &[])).unwrap();
    assert_eq!(
        v[0]["price"].as_f64(),
        Some(noisy_price),
        "--json is the engine's value, untouched"
    );
}

/// A venue's free text, carried in its error, never breaks the one-line-per-order table.
#[test]
fn a_multiline_reason_stays_on_one_table_line() {
    let mut refused = order("a", "ctrader", "EURUSD");
    refused.error = Some(said("order.submit.terms", "first line\r\nsecond line").into());
    let table = rows_table(
        vike_errors::HubKey::LOCAL,
        &order_rows(vike_errors::HubKey::LOCAL, &snap_with(vec![refused]), None, None),
    );
    assert_eq!(table.lines().count(), 2, "header + one row: {table}");
    assert!(table.ends_with("first line  second line"), "{table}");
}
