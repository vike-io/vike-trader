//! The reads: the CONNECT rung against an unreachable node, and a book narrowing a real read.

use super::*;

// -------------------------------------------------------------------------------------------
// The CONNECT rung on a read against an unreachable node.
// -------------------------------------------------------------------------------------------

/// A READ against an unreachable node is the CONNECT rung, not a usage error: the command line
/// parsed fine (a valid bare-venue book, a syntactically valid address) and the very same
/// invocation may well work later against a live node. Port 1 on loopback refuses immediately on
/// every platform this ships to — the same fact `tests/shipped_cli/exit_codes.rs`'s own connect cases rely on.
///
/// ⚠ The child's settings database holds a DEVICE key. Without one, `order ls`
/// refuses BEFORE it ever tries to open a socket (`keys.observe_absent_message`, plain
/// `ExitCode::FAILURE` — a DIFFERENT rung), so asserting the CONNECT classification requires
/// getting a key to resolve first — exactly what `tests/shipped_cli/exit_codes.rs`'s
/// `a_node_connect_failure_is_three` does for `trade status`.
#[test]
fn a_read_with_no_node_exits_on_the_connect_rung() {
    let settings = tempfile::tempdir().expect("tempdir");
    common::seed_device(settings.path(), "not-a-real-key");
    let out = run(
        &["trade", "order", "ls", "--node", "127.0.0.1:1", "--json"],
        &[("VIKE_SETTINGS_DIR", settings.path().to_str().expect("utf-8 temp path"))],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(Exit::Connect as i32), "stderr: {err}");
    assert!(
        err.contains("cannot open observe connection"),
        "must classify the SOCKET, not merely fail: {err}"
    );
    assert!(out.stdout.is_empty(), "a connect failure must print nothing to stdout: {out:?}");
}

/// **`order ls` takes the plane's book spelling and every row names its account**, over the shipped
/// binary: `bybit/DEMO` used to exit 4, and a bare `bybit` mixed DEMO and LIVE with `account: null` on
/// each row. A bare venue stays every account of it; a book naming one, `DEFAULT` included, narrows.
#[test]
fn order_ls_narrows_to_the_account_a_book_names_and_every_row_names_its_own() {
    let mut frame = vike_tradehub_client::wire::CoreSnapshotWire::empty();
    frame.sequence = 3;
    frame.venues = serde_json::from_value(serde_json::json!([{
        "venue": "bybit", "balance": 0.0, "realized_pnl": 0.0, "commissions_paid": 0.0,
        "funding_paid": 0.0, "equity": 0.0, "unrealized": 0.0, "missing_prices": 0,
        "margin_used": 0.0, "free_buying_power": 0.0, "trading_state": "Active", "positions": [],
        "route_key": "bybit#DEMO", "account": "DEMO", "tier": "demo",
    }]))
    .expect("one block");
    frame.orders = vec![
        common::wire_order("c-demo", "bybit", Some("DEMO")),
        common::wire_order("c-live", "bybit", Some("LIVE")),
        common::wire_order("c-default", "bybit", None),
        common::wire_order("c-other", "binance", None),
    ];
    let node = common::spawn_frame_node(frame).to_string();
    let settings = tempfile::tempdir().expect("tempdir");
    common::seed_device(settings.path(), "not-a-real-key");
    let dir = settings.path().to_str().expect("utf-8 temp path");
    let read = |book: &str, extra: &[&str]| {
        let mut line = vec!["trade", "order", "ls", book, "--node", node.as_str()];
        line.extend_from_slice(extra);
        let out = run(&line, &[("VIKE_SETTINGS_DIR", dir)]);
        assert_eq!(out.status.code(), Some(0), "{book}: {out:?}");
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let order_client_ids_and_accounts = |book: &str| -> Vec<(String, Option<String>)> {
        let rows: serde_json::Value =
            serde_json::from_str(&read(book, &["--json"])).expect("one JSON array");
        let rows = rows.as_array().expect("an array").iter();
        rows.map(|r| {
            assert_eq!(r["account_known"], true, "{r}");
            let account = r["account"].as_str().map(str::to_string);
            (r["order_client_id"].as_str().expect("an order client id").to_string(), account)
        })
        .collect()
    };
    let row = |order_client_id: &str, account: Option<&str>| {
        (order_client_id.to_string(), account.map(str::to_string))
    };

    assert_eq!(order_client_ids_and_accounts("bybit/DEMO"), [row("c-demo", Some("DEMO"))]);
    assert_eq!(order_client_ids_and_accounts("bybit/DEFAULT"), [row("c-default", None)]);
    assert!(
        order_client_ids_and_accounts("bybit/ALT").is_empty(),
        "no order of it is an empty answer"
    );
    assert_eq!(
        order_client_ids_and_accounts("bybit"),
        [row("c-demo", Some("DEMO")), row("c-live", Some("LIVE")), row("c-default", None),]
    );

    let table = read("bybit/DEMO", &[]);
    assert!(table.starts_with("account: bybit/DEMO\n"), "{table}");
    let line = table.lines().find(|l| l.starts_with("c-demo")).expect("the row");
    assert_eq!(line.split_whitespace().nth(2), Some("DEMO"), "{table}");
    assert!(read("bybit/DEFAULT", &[]).starts_with("account: bybit/DEFAULT\n"));
    assert!(read("bybit", &[]).starts_with("account: bybit\n"));
}

/// **`position ls` of a bare venue reads every account of it, the same as `order ls`.** It read the
/// default account alone, so on a box where bybit is DEMO and LIVE it listed nothing beside an open live
/// position. A book naming one, `DEFAULT` included, narrows. The rows and their keys are unchanged.
#[test]
fn position_ls_of_a_bare_venue_reads_every_account_and_a_book_narrows() {
    let block = |venue: &str, account: Option<&str>, symbol: &str| {
        serde_json::json!({
            "venue": venue, "balance": 0.0, "realized_pnl": 0.0, "commissions_paid": 0.0,
            "funding_paid": 0.0, "equity": 0.0, "unrealized": 0.0, "missing_prices": 0,
            "margin_used": 0.0, "free_buying_power": 0.0, "trading_state": "Active",
            "route_key": account.map_or(venue.to_string(), |a| format!("{venue}#{a}")),
            "account": account, "tier": "demo",
            "positions": [{
                "venue": venue, "symbol": symbol, "position_side": "BOTH", "size": 1.0,
                "average_price": 100.0, "unrealized": 0.0, "leverage": 0.0, "liquidation_price": 0.0,
            }],
        })
    };
    let mut frame = vike_tradehub_client::wire::CoreSnapshotWire::empty();
    frame.sequence = 3;
    frame.venues = serde_json::from_value(serde_json::json!([
        block("bybit", Some("DEMO"), "ETHUSDT"),
        block("bybit", Some("LIVE"), "BTCUSDT"),
        block("bybit", None, "SOLUSDT"),
        block("binance", None, "XRPUSDT"),
    ]))
    .expect("the blocks");
    let node = common::spawn_frame_node(frame).to_string();
    let settings = tempfile::tempdir().expect("tempdir");
    common::seed_device(settings.path(), "not-a-real-key");
    let dir = settings.path().to_str().expect("utf-8 temp path");
    let read = |book: &str, extra: &[&str]| {
        let mut line = vec!["trade", "position", "ls", book, "--node", node.as_str()];
        line.extend_from_slice(extra);
        let out = run(&line, &[("VIKE_SETTINGS_DIR", dir)]);
        assert_eq!(out.status.code(), Some(0), "{book}: {out:?}");
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let symbols_and_accounts = |book: &str| -> Vec<(String, Option<String>)> {
        let rows: serde_json::Value =
            serde_json::from_str(&read(book, &["--json"])).expect("one JSON array");
        let rows = rows.as_array().expect("an array").iter();
        rows.map(|r| {
            let account = r["account"].as_str().map(str::to_string);
            (r["symbol"].as_str().expect("a symbol").to_string(), account)
        })
        .collect()
    };
    let row =
        |symbol: &str, account: Option<&str>| (symbol.to_string(), account.map(str::to_string));

    assert_eq!(
        symbols_and_accounts("bybit"),
        [row("ETHUSDT", Some("DEMO")), row("BTCUSDT", Some("LIVE")), row("SOLUSDT", None)]
    );
    assert_eq!(symbols_and_accounts("bybit/LIVE"), [row("BTCUSDT", Some("LIVE"))]);
    assert_eq!(symbols_and_accounts("bybit/DEFAULT"), [row("SOLUSDT", None)]);
    assert!(symbols_and_accounts("bybit/ALT").is_empty(), "no position of it is an empty answer");

    let table = read("bybit", &[]);
    assert!(table.starts_with("account: bybit\n"), "{table}");
    let line = table.lines().find(|l| l.contains("BTCUSDT")).expect("the live position's row");
    assert_eq!(line.split_whitespace().nth(1), Some("LIVE"), "{table}");
    assert!(read("bybit/DEFAULT", &[]).starts_with("account: bybit/DEFAULT\n"));
    assert!(read("bybit/LIVE", &[]).starts_with("account: bybit/LIVE\n"));
}
