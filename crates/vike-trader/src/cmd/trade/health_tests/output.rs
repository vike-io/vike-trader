//! The grammar, a healthy node's whole table, and the output: verdict, exit numbers, JSON.

use super::*;

// ---- the grammar ----

#[test]
fn both_flag_forms_parse_and_json_defaults_off() {
    assert_eq!(parsed(&["--node", NODE]).unwrap(), Args { node: NODE.to_string(), json: false });
    assert_eq!(
        parsed(&["--json", "--node=<host>:7879"]).unwrap(),
        Args { node: NODE.to_string(), json: true }
    );
}

#[test]
fn a_missing_node_errors_naming_the_flag() {
    let err = parsed(&["--json"]).unwrap_err();
    assert!(err.contains("--node"), "{err}");
}

#[test]
fn help_short_circuits_even_without_a_node_and_a_bare_word_is_refused() {
    for spelling in ["-h", "--help"] {
        assert!(parsed(&[spelling]).unwrap_err().is_help(), "{spelling}");
    }
    let err = parsed(&["--node", NODE, "halted"]).unwrap_err();
    assert!(!err.is_help(), "{err}");
}

// ---- OK ----

#[test]
fn a_healthy_node_is_ok_and_names_what_the_wire_cannot_say() {
    let checks = judged(healthy());
    assert_eq!(verdict(&checks), Verdict::Ok, "{checks:#?}");
    assert_eq!(summary_line(&checks), "HEALTH: OK");
    assert_eq!(exit_number(verdict(&checks)), 0);
    assert_eq!(only(&checks, "door").status, Status::Pass);
    assert!(only(&checks, "build").detail.contains("vike-tradehub 0.1.72"));
    assert!(only(&checks, "build").detail.ends_with("(demo)"));
    // One engine row per account, with the tier it runs at and the row's agreement.
    let engines = rows(&checks, "engine");
    assert_eq!(engines.len(), 2);
    assert!(engines.iter().all(|c| c.status == Status::Pass && c.detail.contains("demo")));
    assert!(only(&checks, "trading").detail.contains("2 engine(s) Active: binance, bybit#DEMO"));
    // What the current frame carries is judged: a day of uptime and no sentinel file are PASS rows.
    assert_eq!(only(&checks, "uptime").status, Status::Pass);
    assert_eq!(only(&checks, "uptime").detail, "up 1d 0h");
    assert_eq!(only(&checks, "halt-sentinel").status, Status::Pass);
    // The facts only the box holds are rows of their own, each with its command, none a verdict.
    // The other daemons' lines are their status blocks' `log-lines` rows, and no datahub was asked here.
    assert!(rows(&checks, "journal").is_empty());
    let c = only(&checks, "price-feeds");
    assert_eq!(c.status, Status::Unknown);
    assert!(c.detail.contains("unknown (not on the wire)"), "{}", c.detail);
    assert!(c.detail.contains("Ask: "), "{}", c.detail);
    // No Hyperliquid account, so no Hyperliquid-only rows.
    assert!(rows(&checks, "leverage").is_empty() && rows(&checks, "hl-approval").is_empty());
}

/// The `build` row says what runs, whatever `flags.tradehub_live` says: a node of demo engines is `demo`.
#[test]
fn the_build_row_says_what_runs_whatever_the_switch_says() {
    for switch in [false, true] {
        let mut snap = healthy();
        snap.identity.as_mut().expect("an identity").live = switch;
        let checks = judged(snap);
        let build = only(&checks, "build");
        assert_eq!(build.status, Status::Pass);
        assert!(build.detail.ends_with("daemon \"node-a\" (demo)"), "{switch}: {}", build.detail);
    }
}

/// **A paper-only node lists every strategy mount on a venue it does not price as never trading** (`flags.tradehub_live`
/// off: it prices only the keyless venues it wired, `HubIdentityWire::priced_venues`; the owner's "never silent" and
/// his yes of 2026-11-16): one WARN `mounts` row, one item per such mount in the node's own words, and a mount on a
/// venue it prices is not listed. A node with the switch on, a paper-only node that prices every mounted venue, and one
/// that runs no mount, have no such row.
#[test]
fn a_paper_only_node_lists_each_mount_on_a_venue_it_does_not_price_as_never_trading() {
    use vike_tradehub_client::wire::no_price_feed;
    let mount = |id: &str, venue: &str, symbol: &str| MountViewWire {
        order_client_id_code: None,
        strategy: "s".into(),
        params: String::new(),
        live: false,
        venue: Some(venue.into()),
        symbol: Some(symbol.into()),
        interval: Some("1m".into()),
        mount_id: Some(id.into()),
        typed_params: None,
        asset_class: None,
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: Some(venue.into()),
        tier: Some("paper".into()),
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let paper_only = |priced: &[&str]| {
        let mut snap = healthy();
        let identity = snap.identity.as_mut().expect("an identity");
        identity.live = false;
        identity.priced_venues = Some(priced.iter().map(|v| (*v).into()).collect());
        snap
    };
    let mounts = || {
        vec![
            mount("a", "oanda", "EUR_USD"),
            mount("b", "binance", "BTCUSDT"),
            mount("c", "ig", "CS.D.EURUSD.MINI.IP"),
        ]
    };
    let mut asked = reads(paper_only(&["binance"]));
    asked.mounts = Some(mounts());
    let checks = judge(NODE, &asked);
    let row = only(&checks, "mounts");
    assert_eq!(row.status, Status::Warn);
    assert!(row.detail.starts_with("2 mount(s) get no price on this node"), "{}", row.detail);
    assert_eq!(
        row.items,
        [
            format!("a oanda/EUR_USD 1m: {}", no_price_feed("oanda")),
            format!("c ig/CS.D.EURUSD.MINI.IP 1m: {}", no_price_feed("ig"))
        ]
    );
    let mut all_priced = reads(paper_only(&["binance", "oanda", "ig"]));
    all_priced.mounts = Some(mounts());
    assert!(rows(&judge(NODE, &all_priced), "mounts").is_empty(), "every mounted venue is priced");
    let mut live = reads(healthy());
    live.mounts = Some(mounts());
    assert!(
        rows(&judge(NODE, &live), "mounts").is_empty(),
        "the switch is on: feeds price the mounts"
    );
    assert!(rows(&judged(paper_only(&[])), "mounts").is_empty(), "no mount, nothing to say");
}

/// **The one word, over everything a frame can say.** A stopped account's retained block is not running, a later block
/// of one key is the newer engine, a word no tier spells is not guessed at, and a frame that is no reading (the pre-fold
/// placeholder, no frame at all) leaves the mount rows to answer: never `nothing running`, which only a read can say.
/// The words are the desktop's daemon tag's (one rule): the loud word first, joined by ` + `.
#[test]
fn running_tiers_says_what_the_engines_run_and_never_guesses() {
    let stated = |tier: Option<&str>| MountViewWire {
        order_client_id_code: None,
        strategy: "s".into(),
        params: String::new(),
        live: true,
        venue: None,
        symbol: None,
        interval: None,
        mount_id: None,
        typed_params: None,
        asset_class: None,
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: None,
        tier: tier.map(Into::into),
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let at = |tier: &str| block("bybit", Some("A"), tier, TradingState::Active);

    let mut frame = healthy();
    assert_eq!(running_tiers(Some(&frame), &[stated(Some("live"))]), "demo", "the frame outranks");
    frame.venues = vec![at("live"), at("demo")];
    assert_eq!(running_tiers(Some(&frame), &[]), "demo", "the newer block of one key");
    frame.venues = vec![at("demo"), block("okx", None, "paper", TradingState::Active)];
    assert_eq!(running_tiers(Some(&frame), &[]), "demo + paper");
    frame.venues.push(block("binance", None, "live", TradingState::Active));
    assert_eq!(running_tiers(Some(&frame), &[]), "LIVE + demo + paper");
    frame.venues.push(block("ig", None, "sim", TradingState::Active));
    assert_eq!(running_tiers(Some(&frame), &[]), "LIVE + demo + paper + tier ?");

    frame.venues = vec![at("demo")];
    frame.not_running = vec![not_running("bybit", Some("A"), Some("demo"), "account inactive")];
    assert_eq!(running_tiers(Some(&frame), &[]), "nothing running", "a retained block");

    let mut placeholder = healthy();
    placeholder.sequence = 0;
    assert_eq!(running_tiers(Some(&placeholder), &[]), "tier ?");
    assert_eq!(running_tiers(Some(&placeholder), &[stated(Some("demo"))]), "demo");
    assert_eq!(running_tiers(None, &[stated(Some("demo")), stated(None)]), "demo + tier ?");
    let stopped = MountViewWire { not_running: true, ..stated(Some("live")) };
    assert_eq!(running_tiers(None, &[stopped]), "tier ?");
    assert_eq!(running_tiers(None, &[]), "tier ?");
}

#[test]
fn the_table_has_one_word_per_row_and_ends_with_the_verdict() {
    let checks = judged(healthy());
    let text = human(NODE, &checks);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "vike-trader trade health: <host>:7879");
    assert!(lines[1].starts_with("STATUS"), "{text}");
    for line in &lines[2..lines.len() - 2] {
        let first = line.split_whitespace().next().unwrap_or("");
        assert!(["PASS", "WARN", "FAIL", "UNKNOWN"].contains(&first), "{line:?} in\n{text}");
    }
    assert!(lines[lines.len() - 2].contains("fact(s) are not on the wire"), "{text}");
    assert_eq!(lines[lines.len() - 1], "HEALTH: OK");
}

/// **Pinned on the code from before the link rows: every line a healthy node's table printed stays, in its order.**
/// The hub-link rows, the core's `counters` row (plan S14), the `log-lines` row, the `alerts-unsent` row (D15), the
/// `journal-size` row and the tally of unknown rows, which counts them, are the only lines allowed to differ; the
/// `journal` row lost the tradehub to `log-lines` (plan S9), then the other two daemons to their status blocks'
/// `log-lines` rows, which a node judged with no datahub asked does not show.
#[test]
fn pinned_the_healthy_table_keeps_every_line_it_had() {
    let text = human(NODE, &judged(healthy()));
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !l.contains("gateway-link") && !l.contains("price-link"))
        .filter(|l| !l.starts_with("PASS     counters ") && !l.starts_with("PASS     log-lines "))
        .filter(|l| !l.starts_with("PASS     alerts-unsent "))
        .filter(|l| !l.starts_with("PASS     journal-size "))
        .filter(|l| !l.contains("fact(s) are not on the wire"))
        .collect();
    assert_eq!(
        kept,
        [
            "vike-trader trade health: <host>:7879",
            "STATUS   CHECK          ACCOUNT     DETAIL",
            "PASS     door                       ready: serving snapshots (seq 41)",
            "PASS     build                      vike-tradehub 0.1.72 (abc1234, clean) — daemon \"node-a\" (demo)",
            "PASS     uptime                     up 1d 0h",
            "PASS     core                       no handler fault",
            "PASS     engine         binance     RUNNING at tier demo (the active row agrees)",
            "PASS     engine         bybit#DEMO  RUNNING at tier demo (the active row agrees)",
            "PASS     trading                    2 engine(s) Active: binance, bybit#DEMO",
            "PASS     duplicates                 no route key is published twice and no stopped engine keeps a block",
            "PASS     keys                       no running account reports a changed key",
            "PASS     recon                      nothing is held for an operator",
            "PASS     orders                     no order is resting",
            "PASS     positions                  flat: no non-flat position",
            "PASS     prices                     every open position has a price source",
            "UNKNOWN  price-feeds                unknown (not on the wire): whether each price-only feed is live now (a priced position can carry a stale quote, and a venue with nothing open proves nothing). Ask: bin/vikectl logs | grep -i -E 'strat|runs no price feed' (system units: journalctl -u vike-datahub -u vike-tradehub)",
            "PASS     halt-sentinel              no HALT sentinel file",
            "HEALTH: OK",
        ]
    );
}

// ---- the output ----

/// **A directory that read and lists nothing is an answer**: no account is active, so an engine that
/// runs has no row stating it, the same WARN as one row missing among others. Only a FAILED read leaves
/// the rows unknown, and that keeps its own row and judges the engines on their own.
#[test]
fn a_directory_that_read_empty_is_no_active_row_not_an_unread_one() {
    let mut r = reads(healthy());
    r.directory = Some(Ok(AccountDirectoryWire { venues: Vec::new(), accounts: Vec::new() }));
    let checks = judge(NODE, &r);
    assert!(rows(&checks, "rows").is_empty(), "the read answered: {checks:#?}");
    let row = engine_row(&checks, "binance");
    assert_eq!(row.status, Status::Warn, "{}", row.detail);
    assert!(row.detail.contains("no active row states it"), "{}", row.detail);
    assert_eq!(verdict(&checks), Verdict::Warn);
}

/// **A failed `StrategyStatus` read is said on the `mounts` row**, where it used to read the same as "no
/// mount is latched". UNKNOWN, so it moves no verdict, and it names the command that answers. A read that
/// answered with nothing latched still adds no row.
#[test]
fn a_failed_strategy_status_read_shows_the_mounts_row_as_unread() {
    let unread = Reads {
        features: Some(Err(HubCallError::OutcomeUnknown(io::Error::other("the node hung up")))),
        mounts: None,
        ..reads(healthy())
    };
    let checks = judge(NODE, &unread);
    let row = only(&checks, "mounts");
    assert_eq!(row.status, Status::Unknown, "{}", row.detail);
    assert!(row.detail.contains("the node hung up"), "{}", row.detail);
    assert!(row.detail.contains("vike-trader trade strategy ls"), "{}", row.detail);
    assert_eq!(verdict(&checks), Verdict::Ok, "{checks:#?}");

    assert!(rows(&judged(healthy()), "mounts").is_empty(), "a read that answered says nothing");
}

#[test]
fn a_directory_that_failed_is_said_and_the_rest_is_still_judged() {
    let mut r = reads(healthy());
    r.directory = Some(Err(HubCallError::NotOffered {
        feature: "directory".into(),
        text: "no \"directory\" capability".into(),
    }));
    let checks = judge(NODE, &r);
    assert_eq!(only(&checks, "rows").status, Status::Unknown);
    assert!(only(&checks, "rows").detail.contains("vike-trader account ls"));
    // Without rows there is nothing to disagree with: the engines are judged on their own.
    assert!(rows(&checks, "engine").iter().all(|c| c.status == Status::Pass), "{checks:#?}");
}

#[test]
fn the_exit_numbers_are_the_verdict_and_are_pinned() {
    assert_eq!(exit_number(Verdict::Ok), 0);
    assert_eq!(exit_number(Verdict::Warn), 1);
    assert_eq!(exit_number(Verdict::Fail), 2);
}

#[test]
fn unknown_rows_never_move_the_verdict() {
    let checks = vec![
        Check::new(Status::Pass, "door", "ready"),
        unknown("uptime", "how long", "systemctl show vike-tradehub"),
    ];
    assert_eq!(verdict(&checks), Verdict::Ok);
    assert_eq!(words(&checks), vec!["PASS", "UNKNOWN"]);
}

#[test]
fn json_carries_the_verdict_the_counts_and_every_row() {
    let mut snap = healthy();
    snap.venues[1].trading_state = TradingState::Halted;
    snap.reconcile = vec![reconcile_row(12, "OrphanLocalPosition")];
    let checks = judged(snap);
    let doc: serde_json::Value = serde_json::from_str(&json_body(NODE, &checks)).expect("JSON");
    assert_eq!(doc["node"], NODE);
    assert_eq!(doc["verdict"], "FAIL");
    assert_eq!(doc["fail"], 1);
    assert_eq!(doc["warn"], 1);
    assert_eq!(doc["unknown"], count(&checks, Status::Unknown));
    let rows = doc["checks"].as_array().expect("an array of rows");
    assert_eq!(rows.len(), checks.len());
    let halted = rows.iter().find(|r| r["status"] == "FAIL").expect("the FAIL row");
    assert_eq!(
        (halted["check"].as_str(), halted["account"].as_str()),
        (Some("trading"), Some("bybit#DEMO"))
    );
    let door = &rows[0];
    assert_eq!((door["check"].as_str(), door["account"].is_null()), (Some("door"), true));
}

/// **A tradehub that refused its start (exit 78, parked) has no door**, so its reason comes from the note it left in
/// this box's state directory: one FAIL row naming the refusal and the restart; nothing without a note.
#[test]
fn a_parked_tradehubs_refusal_is_read_from_its_note_on_this_box() {
    let settings = tempfile::tempdir().expect("a settings dir");
    assert!(refused_start_check(Some(settings.path())).is_none(), "no note, no row");
    assert!(refused_start_check(None).is_none(), "no settings dir, no row");
    let state = settings.path().join(vike_paths::state_path::STATE_SUBDIR);
    std::fs::create_dir_all(&state).expect("the state dir");
    std::fs::write(
        state.join(vike_paths::state_path::TRADEHUB_REFUSED_START_FILE),
        "refused at 2026-11-14T12:00:00Z\nbad run profile row `r`: no [risk] table\n",
    )
    .expect("the note");
    let row = refused_start_check(Some(settings.path())).expect("the note is a row");
    assert_eq!((row.status, row.name), (Status::Fail, "refused"));
    assert!(row.detail.contains("bin/vikectl restart tradehub"), "{}", row.detail);
    assert_eq!(
        row.items,
        ["refused at 2026-11-14T12:00:00Z", "bad run profile row `r`: no [risk] table"]
    );
}
