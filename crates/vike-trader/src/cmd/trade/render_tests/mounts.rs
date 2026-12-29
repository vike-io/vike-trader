//! `MountRow`: the mount table and its JSON, the PRODUCT column, a latched, stopped or tierless mount.

use super::*;

// ---- MountRow ----

fn mount(
    strategy: &str,
    venue: &str,
    symbol: &str,
    interval: &str,
    live: bool,
    asset_class: Option<&str>,
) -> MountViewWire {
    MountViewWire {
        order_client_id_code: None,
        strategy: strategy.into(),
        params: format!("venue={venue} symbol={symbol}"),
        live,
        venue: Some(venue.into()),
        symbol: Some(symbol.into()),
        interval: Some(interval.into()),
        mount_id: None,
        typed_params: None,
        asset_class: asset_class.map(Into::into),
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: None,
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    }
}

fn status_with(mounts: Vec<MountViewWire>) -> StrategyStatusWire {
    StrategyStatusWire {
        identity: vike_tradehub_client::wire::HubIdentityWire {
            name: "hub-a".into(),
            strategy: "".into(),
            params: String::new(),
            live: false,
            build: "".into(),
            advertise_addr: String::new(),
            priced_venues: None,
        },
        effective_params: String::new(),
        mounts,
    }
}

#[test]
fn mount_rows_projects_every_field() {
    let status = status_with(vec![mount(
        "spread_maker",
        "polymarket",
        "TOK-A",
        "1m",
        true,
        Some("PredictionMarket"),
    )]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].strategy, "spread_maker");
    assert_eq!(rows[0].venue, "polymarket");
    assert_eq!(rows[0].symbol, "TOK-A");
    assert_eq!(rows[0].interval, "1m");
    assert!(rows[0].live);
    assert_eq!(rows[0].asset_class.as_deref(), Some("PredictionMarket"));
}

/// A mount the node refused shows the refusal its params hold under its one id, in the table and the JSON alike.
#[test]
fn a_refused_mount_shows_its_refusal_id_once() {
    let mut refused = mount("grid", "bybit", "BTCUSDT", "1m", false, None);
    refused.params = String::new();
    let compile = vike_errors_table::entry_of_word("strategy.build.compile_failed").expect("known");
    refused.error = Some(
        vike_errors::ErrorCode::of(compile.id, [vike_errors::ParamValue::text("error[E0425]")])
            .into(),
    );
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status_with(vec![refused]));
    assert_eq!(
        rows[0].params,
        "error [strategy.build.compile_failed]: compile failed:\nerror[E0425]"
    );
}

#[test]
fn mounts_table_names_every_column_even_when_there_are_no_rows() {
    let table = mounts_table(&[], true);
    for header in ["STRATEGY", "VENUE", "SYMBOL", "INTERVAL", "MODE", "PRODUCT", "PARAMS"] {
        assert!(table.contains(header), "the header row must survive an empty result: {table}");
    }
}

/// The em-dash placeholder for an unnamed product, and the column stays aligned across an ASCII
/// cell and a multi-byte one — the same property `crate::cmd::trade::status::registry_lines`
/// pins for the identical cell. Only reachable under `knows_class = true`: an em dash is a claim
/// ("this mount names no product") this function may make only once it knows the node COULD have
/// said otherwise.
#[test]
fn mounts_table_shows_an_em_dash_for_an_unnamed_product_when_the_node_knows_the_capability() {
    let status = status_with(vec![
        mount("spread_maker", "binance", "BTCUSDT", "1m", false, None),
        mount("np", "okx", "ETHUSDT", "1m", true, Some("CryptoPerp")),
    ]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);
    let table = mounts_table(&rows, true);
    assert!(table.contains('—'), "an unnamed product renders as an em dash, not a blank: {table}");
    assert!(table.contains("CryptoPerp"), "{table}");
}

/// **The Critical fix this round covers.** Against a node that does NOT advertise
/// `FEATURE_MOUNT_CLASS`, the PRODUCT column must be ABSENT — not filled with em dashes — and
/// every other column must still render correctly. An em dash here would tell an operator on an
/// old node "this mount names no product," which is indistinguishable from "your daemon predates
/// this feature" only to the code, never to the reader looking at a screen full of dashes; the
/// consequence `MountViewWire::asset_class`'s own doc names is an operator sent to upgrade a node
/// that may already be current.
#[test]
fn mounts_table_omits_the_product_column_when_the_node_does_not_know_the_capability() {
    let status = status_with(vec![mount("spread_maker", "binance", "BTCUSDT", "1m", true, None)]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);
    let table = mounts_table(&rows, false);
    assert!(!table.contains("PRODUCT"), "the column must be ABSENT, not dashed: {table}");
    assert!(
        !table.contains('—'),
        "no placeholder may stand in for a column this function cannot answer: {table}"
    );
    for header in ["STRATEGY", "VENUE", "SYMBOL", "INTERVAL", "MODE", "PARAMS"] {
        assert!(table.contains(header), "every other column still renders: {table}");
    }
    assert!(table.contains("spread_maker"), "{table}");
}

/// The header-survives-an-empty-result rule holds under EITHER `knows_class` value — there is no
/// row to read the capability off, so the caller's own explicit parameter is what makes this
/// answerable at all (see `mounts_table`'s own doc).
#[test]
fn mounts_table_omits_the_product_column_over_an_empty_result_too() {
    let table = mounts_table(&[], false);
    assert!(!table.contains("PRODUCT"), "{table}");
    for header in ["STRATEGY", "VENUE", "SYMBOL", "INTERVAL", "MODE", "PARAMS"] {
        assert!(table.contains(header), "the header row must survive an empty result: {table}");
    }
}

/// **A LATCHED mount says so** (decision 0239): its row ends with the note that names the verb that clears it and the
/// id to give it, in the table, in `trade status`'s registry lines and (as `"latched": true`) in the JSON; an
/// unlatched row is byte-identical to before the flag existed and writes no `latched` key, because a node that
/// predates the flag writes none and silence must never read as "not latched".
#[test]
fn a_latched_mount_row_names_the_verb_that_clears_it_and_a_free_one_changes_nothing() {
    let mut latched = mount("grid", "binance", "BTCUSDT", "1m", true, Some("CryptoPerp"));
    latched.latched = true;
    latched.mount_id = Some("binance__BTCUSDT__1m".into());
    let free = mount("grid", "binance", "ETHUSDT", "1m", true, Some("CryptoPerp"));
    let status = status_with(vec![latched, free]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);

    for knows_class in [true, false] {
        let table = mounts_table(&rows, knows_class);
        let lines: Vec<&str> = table.lines().collect();
        assert!(lines[1].contains("BUDGET LATCHED"), "{table}");
        assert!(lines[1].contains("trade strategy reset-budget binance__BTCUSDT__1m"), "{table}");
        assert!(!lines[2].contains("LATCHED"), "the free row is untouched: {table}");
        let registry = crate::cmd::trade::status::registry_lines(
            vike_errors::HubKey::LOCAL,
            &status,
            knows_class,
            None,
        )
        .join("\n");
        assert!(registry.contains("BUDGET LATCHED"), "{registry}");
        assert_eq!(registry.matches("LATCHED").count(), 1, "{registry}");
    }

    let v: serde_json::Value = serde_json::from_str(&mounts_json(&rows, true)).unwrap();
    assert_eq!(v[0]["latched"], true, "{v}");
    assert_eq!(v[0]["mount_id"], "binance__BTCUSDT__1m", "{v}");
    assert!(v[1].get("latched").is_none(), "no key for a mount that is not latched: {v}");
}

/// **A STOPPED mount says so** (decision 0305), as a latched one does: its row ends with the note that names
/// `trade strategy resume` and the id to give it, in the table, in `trade status`'s registry lines and (as
/// `"stopped": true`) in the JSON; a running row writes no `stopped` key, silence never reading as "running".
#[test]
fn a_stopped_mount_row_names_the_verb_that_resumes_it_and_a_running_one_changes_nothing() {
    let mut stopped = mount("grid", "binance", "BTCUSDT", "1m", true, Some("CryptoPerp"));
    stopped.stopped = true;
    stopped.stop_cause = Some("policy".into());
    stopped.mount_id = Some("binance__BTCUSDT__1m".into());
    let running = mount("grid", "binance", "ETHUSDT", "1m", true, Some("CryptoPerp"));
    let status = status_with(vec![stopped, running]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);

    for knows_class in [true, false] {
        let table = mounts_table(&rows, knows_class);
        let lines: Vec<&str> = table.lines().collect();
        assert!(lines[1].contains("STOPPED by its not-active policy"), "{table}");
        assert!(lines[1].contains("trade strategy resume binance__BTCUSDT__1m"), "{table}");
        assert!(!lines[2].contains("STOPPED"), "the running row is untouched: {table}");
        let registry = crate::cmd::trade::status::registry_lines(
            vike_errors::HubKey::LOCAL,
            &status,
            knows_class,
            None,
        )
        .join("\n");
        assert_eq!(registry.matches("STOPPED").count(), 1, "{registry}");
    }

    let v: serde_json::Value = serde_json::from_str(&mounts_json(&rows, true)).unwrap();
    assert_eq!(v[0]["stopped"], true, "{v}");
    assert!(v[1].get("stopped").is_none(), "no key for a running mount: {v}");
}

/// **A stopped row says WHY it is stopped** (`MountViewWire::stop_cause`), in the table, in `trade status`'s registry
/// lines and (as `"stop_cause"`, its word) in the JSON: its policy's stop and the operator's name the resume, a mount
/// the operator's stop-and-close is closing names the unmount that ends the close and no resume, and a row that states
/// no cause (an older node) claims none; a cause this build does not know is shown by its word.
#[test]
fn a_stopped_mount_row_says_why_it_is_stopped() {
    let row = |id: &str, cause: Option<&str>| MountViewWire {
        stopped: true,
        stop_cause: cause.map(Into::into),
        mount_id: Some(id.into()),
        ..mount("grid", "binance", "BTCUSDT", "1m", true, None)
    };
    let status = status_with(vec![
        row("m_pol", Some("policy")),
        row("m_op", Some("operator")),
        row("m_close", Some("closing")),
        row("m_old", None),
        row("m_new", Some("paused")),
    ]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);
    let notes = [
        "[STOPPED by its not-active policy: no strategy call reaches it; `vike-trader trade strategy resume m_pol` runs \
         it again]",
        "[STOPPED by the operator: no strategy call reaches it; `vike-trader trade strategy resume m_op` runs it again]",
        "[CLOSING: the operator's stop-and-close closes its share and unmounts it once it is flat; `vike-trader trade \
         strategy unmount m_close` ends the close and keeps the rest]",
        "[STOPPED: no strategy call reaches it; `vike-trader trade strategy resume m_old` runs it again]",
        "[STOPPED (paused): no strategy call reaches it; `vike-trader trade strategy resume m_new` runs it again]",
    ];
    let table = mounts_table(&rows, false);
    let registry =
        crate::cmd::trade::status::registry_lines(vike_errors::HubKey::LOCAL, &status, false, None)
            .join("\n");
    for (i, note) in notes.into_iter().enumerate() {
        let line = table.lines().nth(i + 1).expect("one row per mount");
        assert!(line.ends_with(note), "{note}: {table}");
        assert!(registry.contains(note), "{note}: {registry}");
    }

    let v: serde_json::Value = serde_json::from_str(&mounts_json(&rows, true)).unwrap();
    let causes: Vec<_> = (0..5).map(|i| v[i].get("stop_cause").cloned()).collect();
    assert_eq!(
        causes,
        ["policy", "operator", "closing"]
            .map(|w| Some(serde_json::Value::String(w.into())))
            .into_iter()
            .chain([None, Some(serde_json::Value::String("paused".into()))])
            .collect::<Vec<_>>(),
        "{v}"
    );
}

/// A row that states no tier reads `?` (decision 0156's `MODE ?`): `live` is true for a demo account and false for a
/// stopped one, so neither `LIVE` nor `paper` follows from it.
#[test]
fn a_mount_row_that_states_no_tier_claims_none() {
    for live in [false, true] {
        assert_eq!(mount_mode(&mount("spread_maker", "bybit", "BTCUSDT", "1m", live, None)), "?");
    }
}

/// **A mount row names its account and the tier that account runs at NOW**, in both tables and the JSON, so a demo and
/// a live mount of one venue no longer look alike: `demo` is no longer `LIVE`, a stale `live` loses to the tier in
/// both directions of a tier change, and an account the node does not run says so whatever the row's other fields hold.
/// A node from before the fields writes neither, so its rows claim no tier.
#[test]
fn a_mount_row_names_its_account_and_the_tier_it_runs_at_now() {
    let row = |key: &str, tier: Option<&str>, live: bool, not_running: bool| MountViewWire {
        route_key: Some(key.into()),
        tier: tier.map(Into::into),
        not_running,
        ..mount("spread_maker", "bybit", "BTCUSDT", "1m", live, None)
    };
    let status = status_with(vec![
        row("bybit#DEMO", Some("demo"), true, false),
        row("bybit#LIVE", Some("live"), false, false),
        row("bybit#PAPER", Some("paper"), true, false),
        row("bybit#OFF", Some("demo"), false, true),
        row("", None, true, false),
        row("", None, false, false),
    ]);
    let words = [
        "demo (bybit#DEMO)",
        "LIVE (bybit#LIVE)",
        "paper (bybit#PAPER)",
        "NOT RUNNING (bybit#OFF)",
        "?",
        "?",
    ];

    let table = mounts_table(&mount_rows(vike_errors::HubKey::LOCAL, &status), true);
    let registry =
        crate::cmd::trade::status::registry_lines(vike_errors::HubKey::LOCAL, &status, true, None);
    for (i, word) in words.into_iter().enumerate() {
        let table_row = table.lines().nth(i + 1).expect("one row per mount");
        assert!(table_row.contains(&format!(" {word} ")), "{word}: {table}");
        let registry_row = &registry[i + 4];
        assert!(registry_row.contains(&format!("  {word} ")), "{word}: {registry:?}");
    }

    let v: serde_json::Value =
        serde_json::from_str(&mounts_json(&mount_rows(vike_errors::HubKey::LOCAL, &status), true))
            .unwrap();
    assert_eq!(v[0]["route_key"], "bybit#DEMO", "{v}");
    assert_eq!(v[0]["tier"], "demo", "{v}");
    assert_eq!(v[0]["live"], true, "`live` keeps its name and meaning: {v}");
    assert!(v[0].get("not_running").is_none(), "only `true` is a claim: {v}");
    assert_eq!(v[3]["not_running"], true, "{v}");
    for key in ["route_key", "tier", "not_running"] {
        assert!(v[4].get(key).is_none(), "an older node's row gains no `{key}`: {v}");
    }
}

#[test]
fn mounts_json_is_flat_with_no_nesting_and_no_total_row() {
    let status = status_with(vec![mount("spread_maker", "polymarket", "TOK-A", "1m", false, None)]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);
    let v: serde_json::Value = serde_json::from_str(&mounts_json(&rows, true)).unwrap();
    let arr = v.as_array().expect("the document is an ARRAY, never a nesting");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["strategy"], "spread_maker");
    assert_eq!(arr[0]["venue"], "polymarket");
    assert!(arr[0]["asset_class"].is_null());
}

/// **Fix round 2, Finding 4.** `mounts_json`'s `asset_class_known` key must carry the SAME
/// `knows_class` fact `mounts_table`'s PRODUCT-column gate does, per row — a machine consumer
/// reading `"asset_class": null` with no marker cannot tell "this node cannot say" from "this
/// mount genuinely names none," which is the identical three-way ambiguity the table's em dash
/// used to hide, and worse for an unattended agent than for a human glancing at a dash.
#[test]
fn mounts_json_carries_asset_class_known_in_both_states() {
    let status = status_with(vec![mount("spread_maker", "polymarket", "TOK-A", "1m", false, None)]);
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status);

    let known: serde_json::Value = serde_json::from_str(&mounts_json(&rows, true)).unwrap();
    assert_eq!(known[0]["asset_class_known"], true, "{known}");

    let unknown: serde_json::Value = serde_json::from_str(&mounts_json(&rows, false)).unwrap();
    assert_eq!(unknown[0]["asset_class_known"], false, "{unknown}");
}

#[test]
fn mounts_an_empty_result_is_an_empty_array_and_not_an_error() {
    let rows = mount_rows(vike_errors::HubKey::LOCAL, &status_with(vec![]));
    assert_eq!(mounts_json(&rows, true).trim(), "[]");
}

/// **W-1, the tier pair: a mount's tier is read typed.** `live` is the one that matters and reads `LIVE`; a word this
/// build does not read is shown as it came, never `LIVE` and never `?`; an unsaid tier is `?`.
#[test]
fn a_mounts_tier_is_read_typed_and_an_unknown_one_shown_by_its_word() {
    let mut m = mount("s", "bybit", "BTCUSDT", "1m", true, None);
    m.route_key = Some("bybit#DEMO".into());
    m.tier = Some("live".into());
    assert_eq!(mount_mode(&m), "LIVE (bybit#DEMO)");
    m.tier = Some("sandbox".into());
    assert_eq!(mount_mode(&m), "sandbox (bybit#DEMO)");
    m.tier = None;
    assert_eq!(mount_mode(&m), "? (bybit#DEMO)");
}
