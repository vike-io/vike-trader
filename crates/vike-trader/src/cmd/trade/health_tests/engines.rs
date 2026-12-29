//! The engine rows: halted, reducing, held, stopped, NOT RUNNING, a dead venue path, a duplicate block.

use super::*;

// ---- a halted or reducing venue ----

#[test]
fn a_halted_venue_is_a_fail_naming_the_account_and_the_way_out() {
    let mut snap = healthy();
    snap.venues[1].trading_state = TradingState::Halted;
    let checks = judged(snap);
    let halted: Vec<_> =
        rows(&checks, "trading").into_iter().filter(|c| c.status == Status::Fail).collect();
    assert_eq!(halted.len(), 1);
    assert_eq!(halted[0].scope, "bybit#DEMO");
    assert!(halted[0].detail.starts_with("HALTED"), "{}", halted[0].detail);
    assert!(halted[0].items.iter().any(|i| i.contains("trade resume")), "{:?}", halted[0].items);
    // The Active engine is still reported Active, beside it.
    assert!(only_pass(&checks, "trading").detail.contains("1 engine(s) Active: binance"));
    assert_eq!(verdict(&checks), Verdict::Fail);
    assert_eq!(summary_line(&checks), "HEALTH: FAIL 1");
    assert_eq!(exit_number(verdict(&checks)), 2);
    assert!(human(NODE, &checks).contains("HALTED"));
}

fn only_pass<'a>(checks: &'a [Check], name: &str) -> &'a Check {
    checks
        .iter()
        .find(|c| c.name == name && c.status == Status::Pass)
        .unwrap_or_else(|| panic!("no PASS `{name}` row in {checks:#?}"))
}

#[test]
fn a_reducing_venue_is_a_warn() {
    let mut snap = healthy();
    snap.venues[0].trading_state = TradingState::Reducing;
    let checks = judged(snap);
    assert_eq!(verdict(&checks), Verdict::Warn);
    assert_eq!(summary_line(&checks), "HEALTH: WARN 1");
    assert_eq!(exit_number(verdict(&checks)), 1);
    let reducing =
        rows(&checks, "trading").into_iter().find(|c| c.status == Status::Warn).expect("a WARN");
    assert_eq!(reducing.scope, "binance");
}

/// A stopped engine's last block may still say Halted; the account is NOT RUNNING and nothing
/// halts it, so it must not be counted as a halted venue.
#[test]
fn a_stopped_engines_retained_state_is_not_a_halted_venue() {
    let mut snap = healthy();
    snap.venues[1].trading_state = TradingState::Halted;
    snap.not_running = vec![not_running("bybit", Some("DEMO"), Some("demo"), "account inactive")];
    let checks = judged(snap);
    assert!(rows(&checks, "trading").iter().all(|c| c.status == Status::Pass), "{checks:#?}");
}

// ---- a held reconcile row ----

#[test]
fn a_held_row_is_a_warn_with_its_kind_its_effect_and_the_confirm_hint() {
    let mut snap = healthy();
    snap.reconcile =
        vec![reconcile_row(12, "OrphanLocalPosition"), reconcile_row(15, "BalanceDrift")];
    let checks = judged(snap);
    let recon = only(&checks, "recon");
    assert_eq!(recon.status, Status::Warn);
    assert!(recon.detail.contains("2 held for an operator"), "{}", recon.detail);
    assert!(recon.detail.contains("(BalanceDrift x1, OrphanLocalPosition x1)"), "{}", recon.detail);
    assert!(recon.detail.contains("vike-trader trade reconcile ls --node <host>:7879"));
    assert!(recon.detail.contains("trade reconcile confirm <id> --node <control addr>"));
    assert!(
        recon
            .items
            .iter()
            .any(|i| i.starts_with("#12 bybit#DEMO OrphanLocalPosition: detail of 12 second line"))
    );
    assert!(recon.items.iter().any(|i| i.contains("drop the LOCAL position")), "{:?}", recon.items);
    assert_eq!(verdict(&checks), Verdict::Warn);
}

// ---- the operator's armed core-held stops ----

/// A core-held stop as the node lists it: a reduce-only trigger row of the one emulated list, `waiting` while HELD.
fn core_held_stop(arm: &str, held: bool, rearms: u8) -> OrderEmulationViewWire {
    OrderEmulationViewWire {
        id: vike_order_sessions::test_support::key(arm),
        venue: "polymarket".into(),
        account: None,
        symbol: "TOKEN".into(),
        side: -1,
        qty: 5.0,
        kind: "stop".into(),
        reduce_only: true,
        trigger: Some(0.4),
        price: None,
        trail: None,
        peg: None,
        display_quantity: None,
        filled: 0.0,
        average_price: 0.0,
        child: None,
        waiting_says: held
            .then(|| said("restored: held until its account's first reconcile pass"))
            .flatten(),
        rearms,
        held,
        order_client_id: None,
        mount: None,
    }
}

/// No stop listed, no row: a node that predates the field also lists none, and a PASS would claim what it cannot
/// know. The older `core_held_stops` field alone adds none either: the row reads the ONE emulated list, so a stop is
/// never counted from two lists; and an emulated row that is no core-held stop (a chase, a stop that may open) adds
/// none.
#[test]
fn no_core_held_stop_adds_no_row() {
    let checks = judged(healthy());
    assert!(rows(&checks, "stops").is_empty(), "{checks:#?}");
    let mut snap = healthy();
    snap.core_held_stops = vec![OrderEmulationStopViewWire {
        arm_id: vike_order_sessions::test_support::key("s0a1"),
        venue: "polymarket".into(),
        symbol: "TOKEN".into(),
        account: "polymarket".into(),
        side: -1,
        qty: 5.0,
        trigger_price: 0.4,
        held: false,
        rearms: 0,
        order_client_id: None,
    }];
    snap.emulated_orders =
        vec![OrderEmulationViewWire { reduce_only: false, ..core_held_stop("s0a2", false, 0) }];
    let checks = judged(snap);
    assert!(rows(&checks, "stops").is_empty(), "{checks:#?}");
}

/// A latched mount is a WARN row that names it and the verb that clears it (decision 0239); a mount that is not
/// latched, and a node that listed no mount, add no row (a node from before the flag writes none, so a PASS row
/// would claim what it cannot know).
#[test]
fn a_latched_mount_is_a_warn_row_and_no_latched_mount_adds_none() {
    let mount = |id: &str, latched: bool| vike_tradehub_client::wire::MountViewWire {
        order_client_id_code: None,
        strategy: "grid".into(),
        params: String::new(),
        live: true,
        venue: Some("binance".into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: Some(id.into()),
        typed_params: None,
        asset_class: None,
        latched,
        stopped: false,
        stop_cause: None,
        route_key: None,
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let snap = healthy();
    let mut r = reads(snap.clone());
    r.mounts = Some(vec![mount("free", false)]);
    assert!(rows(&judge(NODE, &r), "mounts").is_empty(), "a free mount adds no row");
    r.mounts = None;
    assert!(rows(&judge(NODE, &r), "mounts").is_empty(), "no mount read adds no row");

    r.mounts = Some(vec![mount("free", false), mount("binance__BTCUSDT__1m", true)]);
    let checks = judge(NODE, &r);
    let row = only(&checks, "mounts");
    assert_eq!(row.status, Status::Warn);
    assert!(row.detail.contains("1 mount(s) latched"), "{}", row.detail);
    assert!(row.detail.contains("trade strategy reset-budget"), "{}", row.detail);
    assert_eq!(row.items, vec!["binance__BTCUSDT__1m binance/BTCUSDT 1m".to_string()]);
    assert_eq!(verdict(&checks), Verdict::Warn);
}

/// A mount the node lists HALTED on an account it does not run is a WARN `mounts` row naming it and its account (the
/// step-2b review's S5: such a node starts, where it used to exit and page); a mount whose account runs adds none. A
/// mount whose strategy FILE the node refused is a `mounts` row of its own, with the node's reason, never that one, and
/// so is a mount that waits for its build, with where it stands.
#[test]
fn a_mount_halted_on_an_account_that_does_not_run_is_a_warn_row() {
    let mount = |id: &str, not_running: bool| vike_tradehub_client::wire::MountViewWire {
        order_client_id_code: None,
        strategy: "grid".into(),
        params: String::new(),
        live: false,
        venue: Some("bybit".into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: Some(id.into()),
        typed_params: None,
        asset_class: None,
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: Some("bybit#ALT".into()),
        tier: None,
        not_running,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let mut r = reads(healthy());
    r.mounts = Some(vec![mount("runs", false)]);
    assert!(rows(&judge(NODE, &r), "mounts").is_empty(), "a mount whose account runs adds no row");

    r.mounts = Some(vec![mount("runs", false), mount("waits", true)]);
    let checks = judge(NODE, &r);
    let row = only(&checks, "mounts");
    assert_eq!(row.status, Status::Warn);
    assert!(row.detail.contains("1 mount(s) HALTED: their account does not run"), "{}", row.detail);
    assert_eq!(row.items, vec!["waits bybit/BTCUSDT 1m on bybit#ALT".to_string()]);
    assert_eq!(verdict(&checks), Verdict::Warn);

    // A mount whose strategy FILE the node refused (`MountViewWire::refused`, `not_running` beside it) is a row of its
    // own with the node's reason, never in the account sentence: its account may run.
    let why = "NOT RUNNING: strategy resolve failed: no strategy file maker.rhai";
    let refused = vike_tradehub_client::wire::MountViewWire {
        params: why.to_string(),
        refused: true,
        ..mount("broken", true)
    };
    r.mounts = Some(vec![mount("runs", false), refused.clone()]);
    let checks = judge(NODE, &r);
    let row = only(&checks, "mounts");
    assert_eq!(row.status, Status::Warn);
    assert!(
        row.detail.contains("1 mount(s) NOT RUNNING: the node refused their strategy file"),
        "{}",
        row.detail
    );
    assert_eq!(row.items, vec![format!("broken bybit/BTCUSDT 1m: {why}")]);
    assert_eq!(verdict(&checks), Verdict::Warn);

    r.mounts = Some(vec![mount("waits", true), refused]);
    let checks = judge(NODE, &r);
    let mounts = rows(&checks, "mounts");
    assert_eq!(mounts.len(), 2, "{mounts:?}");
    let halted = mounts.iter().find(|c| c.detail.contains("HALTED")).expect("the account row");
    assert_eq!(halted.items, vec!["waits bybit/BTCUSDT 1m on bybit#ALT".to_string()]);
    let refused_row = mounts
        .iter()
        .find(|c| c.detail.contains("the node refused their strategy file"))
        .expect("the refused row");
    assert_eq!(refused_row.items, vec![format!("broken bybit/BTCUSDT 1m: {why}")]);

    // A mount that waits for its build (`MountViewWire::building`, `not_running` beside it) is a row of its own with
    // where it stands, never in the account sentence: its account may run.
    let stands = "NOT RUNNING: building market_making/maker.rs";
    let building = vike_tradehub_client::wire::MountViewWire {
        params: stands.to_string(),
        building: true,
        ..mount("builds", true)
    };
    r.mounts = Some(vec![mount("runs", false), building.clone()]);
    let checks = judge(NODE, &r);
    let row = only(&checks, "mounts");
    assert_eq!(row.status, Status::Warn);
    assert!(
        row.detail.contains("1 mount(s) NOT RUNNING YET: each waits for its strategy file's build"),
        "{}",
        row.detail
    );
    assert_eq!(row.items, vec![format!("builds bybit/BTCUSDT 1m: {stands}")]);
    assert_eq!(verdict(&checks), Verdict::Warn);

    r.mounts = Some(vec![mount("waits", true), building]);
    let checks = judge(NODE, &r);
    let mounts = rows(&checks, "mounts");
    assert_eq!(mounts.len(), 2, "{mounts:?}");
    let halted = mounts.iter().find(|c| c.detail.contains("HALTED")).expect("the account row");
    assert_eq!(halted.items, vec!["waits bybit/BTCUSDT 1m on bybit#ALT".to_string()]);
    let building_row =
        mounts.iter().find(|c| c.detail.contains("NOT RUNNING YET")).expect("the building row");
    assert_eq!(building_row.items, vec![format!("builds bybit/BTCUSDT 1m: {stands}")]);
}

/// A mount its not-active policy stopped is a WARN row that names it and the command that resumes it (decision 0305);
/// a running mount adds no row (a node from before the flag writes none, so a PASS row would claim what it cannot know).
#[test]
fn a_stopped_mount_is_a_warn_row_naming_its_resume_and_a_running_one_adds_none() {
    let mount = |id: &str, stopped: bool| vike_tradehub_client::wire::MountViewWire {
        order_client_id_code: None,
        strategy: "grid".into(),
        params: String::new(),
        live: true,
        venue: Some("binance".into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: Some(id.into()),
        typed_params: None,
        asset_class: None,
        latched: false,
        stopped,
        stop_cause: None,
        route_key: None,
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let mut r = reads(healthy());
    r.mounts = Some(vec![mount("running", false)]);
    assert!(rows(&judge(NODE, &r), "mounts").is_empty(), "a running mount adds no row");
    r.mounts = Some(vec![mount("running", false), mount("binance__BTCUSDT__1m", true)]);
    let checks = judge(NODE, &r);
    let row = only(&checks, "mounts");
    assert_eq!(row.status, Status::Warn);
    assert!(row.detail.contains("1 mount(s) stopped"), "{}", row.detail);
    assert_eq!(
        row.items,
        vec![format!(
            "binance__BTCUSDT__1m binance/BTCUSDT 1m: vike-trader trade strategy resume binance__BTCUSDT__1m \
                 --node {NODE}"
        )]
    );
    assert_eq!(verdict(&checks), Verdict::Warn);

    // Each item says why its mount is stopped (`MountViewWire::stop_cause`), and the detail names no one cause: a
    // mount the operator's stop-and-close is closing names the unmount that ends the close, never the resume.
    let caused = |id: &str, cause: &str| vike_tradehub_client::wire::MountViewWire {
        stop_cause: Some(cause.into()),
        ..mount(id, true)
    };
    r.mounts = Some(vec![
        caused("m_pol", "policy"),
        caused("m_op", "operator"),
        caused("m_close", "closing"),
    ]);
    let checks = judge(NODE, &r);
    let row = only(&checks, "mounts");
    assert_eq!(
        row.detail,
        "3 mount(s) stopped: none hears a hook or opens an order until an operator resumes it (a restart does not), \
         and one the operator's stop-and-close is closing is unmounted once it is flat"
    );
    assert_eq!(
        row.items,
        vec![
            format!(
                "m_pol binance/BTCUSDT 1m (its not-active policy `stop`): vike-trader trade strategy resume m_pol \
                 --node {NODE}"
            ),
            format!(
                "m_op binance/BTCUSDT 1m (the operator's stop): vike-trader trade strategy resume m_op --node {NODE}"
            ),
            format!(
                "m_close binance/BTCUSDT 1m (closing for the operator's stop-and-close, unmounted once flat): \
                 vike-trader trade strategy unmount m_close --node {NODE} ends the close and keeps the rest"
            ),
        ]
    );
}

/// An armed stop is PASS and says what it is (held by the node, not the venue) and where to list it; a stop held for
/// the first pass, or re-armed after a failed close, is a WARN that counts it.
#[test]
fn armed_core_held_stops_are_a_pass_and_a_held_or_rearmed_one_is_a_warn() {
    let mut snap = healthy();
    snap.emulated_orders = vec![core_held_stop("s0a1", false, 0)];
    let checks = judged(snap.clone());
    let stops = only(&checks, "stops");
    assert_eq!(stops.status, Status::Pass, "{}", stops.detail);
    assert!(stops.detail.contains("1 core-held reduce-only stop(s) armed"), "{}", stops.detail);
    assert!(stops.detail.contains("NODE's memory"), "{}", stops.detail);
    assert!(stops.detail.contains("vike-trader trade order stops --node <host>:7879"));
    assert!(stops.items.iter().any(|i| i.starts_with("s0a1 SELL 5 TOKEN")), "{:?}", stops.items);

    snap.emulated_orders = vec![core_held_stop("s0a1", true, 0), core_held_stop("s0a2", false, 2)];
    let checks = judged(snap);
    let stops = only(&checks, "stops");
    assert_eq!(stops.status, Status::Warn);
    assert!(stops.detail.contains("2 core-held reduce-only stop(s) armed"), "{}", stops.detail);
    assert!(
        stops.detail.contains("1 HELD until its account's first reconcile pass"),
        "{}",
        stops.detail
    );
    assert!(stops.detail.contains("1 RE-ARMED"), "{}", stops.detail);
    assert_eq!(verdict(&checks), Verdict::Warn);
}

/// An empty list means "nothing held" only on a node that advertises `recon-verbs`.
#[test]
fn an_empty_reconcile_list_is_told_from_an_older_node() {
    let mut r = reads(healthy());
    assert_eq!(only(&judge(NODE, &r), "recon").status, Status::Pass);
    r.features = Some(Ok(vec!["strategy-verbs".to_string()]));
    let older = judge(NODE, &r);
    assert_eq!(only(&older, "recon").status, Status::Unknown);
    assert!(only(&older, "recon").detail.contains("proves nothing"));
    r.features = None;
    assert_eq!(only(&judge(NODE, &r), "recon").status, Status::Unknown);
}

// ---- a NOT RUNNING account ----

#[test]
fn a_not_running_account_is_a_warn_with_the_nodes_reason() {
    let mut snap = healthy();
    snap.venues.truncate(1);
    snap.not_running = vec![not_running("bybit", Some("DEMO"), Some("demo"), "adapter failed")];
    let checks = judged(snap);
    let down = engine_row(&checks, "bybit#DEMO");
    assert_eq!(down.status, Status::Warn);
    assert_eq!(down.detail, "NOT RUNNING (demo): adapter failed");
    assert_eq!(engine_row(&checks, "binance").status, Status::Pass);
    assert_eq!(verdict(&checks), Verdict::Warn);
}

#[test]
fn an_active_row_with_no_engine_and_no_reason_is_a_fail() {
    let mut r = reads(healthy());
    if let Some(Ok(d)) = &mut r.directory {
        d.accounts.push(AccountDirectoryAccountWire {
            id: 3,
            venue: "oanda".to_string(),
            label: None,
            tier: "demo".to_string(),
            venue_account_id: None,
        });
    }
    let checks = judge(NODE, &r);
    let missing = engine_row(&checks, "oanda");
    assert_eq!(missing.status, Status::Fail);
    assert!(missing.detail.contains("NO engine and NO NOT RUNNING reason"), "{}", missing.detail);
    assert_eq!(verdict(&checks), Verdict::Fail);
}

#[test]
fn a_tier_the_row_does_not_state_is_a_warn() {
    let mut snap = healthy();
    snap.venues[0].tier = Some("live".into());
    snap.venues[1].tier = None;
    let checks = judged(snap);
    let wrong = engine_row(&checks, "binance");
    assert_eq!(wrong.status, Status::Warn);
    assert!(wrong.detail.contains("RUNNING at tier live, but its active row states demo"));
    let unpublished = engine_row(&checks, "bybit#DEMO");
    assert_eq!(unpublished.status, Status::Warn);
    assert!(unpublished.detail.contains("tier not published"), "{}", unpublished.detail);
}

/// [`healthy`] with the engine `venue`/`label` at `engine`, and the directory's rows of `venue` replaced
/// by `rows`, in id order.
fn with_rows(
    venue: &str,
    label: Option<&str>,
    engine: &str,
    rows: &[(Option<&str>, &str)],
) -> Reads {
    let mut snap = healthy();
    snap.venues.retain(|b| b.venue != venue.into());
    snap.venues.push(block(venue, label, engine, TradingState::Active));
    let mut r = reads(snap);
    let Some(Ok(d)) = &mut r.directory else { panic!("the directory was read") };
    d.accounts.retain(|a| a.venue != venue);
    for (i, (label, tier)) in rows.iter().enumerate() {
        d.accounts.push(AccountDirectoryAccountWire {
            id: 10 + i as i64,
            venue: venue.to_string(),
            label: label.map(str::to_string),
            tier: (*tier).to_string(),
            venue_account_id: None,
        });
    }
    r
}

/// **An account's rows fold as the arming rule folds them, whatever order they come in.** Each row of a key
/// used to overwrite the last, so a `paper` row with a higher id read a false WARN beside a `live` engine,
/// and two non-paper tiers read PASS when the last row happened to match.
#[test]
fn an_accounts_rows_fold_by_the_arming_rule() {
    let row = |r: &Reads, key: &str| {
        let checks = judge(NODE, r);
        let found = engine_row(&checks, key);
        (found.status, found.detail.clone())
    };
    for rows in [[(None, "live"), (None, "paper")], [(None, "paper"), (None, "live")]] {
        let (status, detail) = row(&with_rows("binance", None, "live", &rows), "binance");
        assert_eq!(status, Status::Pass, "{rows:?}: {detail}");
        assert!(detail.contains("RUNNING at tier live (the active row agrees)"), "{detail}");
    }

    // Two rows of ONE tier are fine (dukascopy's two demo books).
    let two_demo = [(None, "demo"), (None, "demo")];
    let (status, detail) = row(&with_rows("dukascopy", None, "demo", &two_demo), "dukascopy");
    assert_eq!(status, Status::Pass, "{detail}");

    // Two non-paper tiers, whichever the engine runs at and whichever row comes last: no PASS, and
    // the words say what the node does about it.
    for (engine, rows) in [
        ("demo", [(None, "live"), (None, "demo")]),
        ("live", [(None, "live"), (None, "demo")]),
        ("demo", [(None, "demo"), (None, "live")]),
    ] {
        let (status, detail) = row(&with_rows("binance", None, engine, &rows), "binance");
        assert_eq!(status, Status::Warn, "{engine} {rows:?}: {detail}");
        assert!(detail.contains(&format!("RUNNING at tier {engine}")), "{detail}");
        assert!(detail.contains("two active tiers"), "{detail}");
        assert!(detail.contains("keeps running"), "{detail}");
        assert!(detail.contains("does NOT RUN"), "{detail}");
    }

    // IBKR's tier is the VENUE's (decision 0140): two labels at two tiers run neither.
    let by_label = [(None, "demo"), (Some("LIVE"), "live")];
    let (status, detail) = row(&with_rows("ibkr", None, "demo", &by_label), "ibkr");
    assert_eq!(status, Status::Warn, "{detail}");
    assert!(detail.contains("two active tiers"), "{detail}");
}

/// A stopped account whose rows conflict names that, not whichever row came last.
#[test]
fn a_stopped_account_with_two_tiers_says_so() {
    let mut snap = healthy();
    snap.venues.clear();
    snap.not_running = vec![not_running("binance", None, None, "two active tiers")];
    let mut r = reads(snap);
    let Some(Ok(d)) = &mut r.directory else { panic!("the directory was read") };
    d.accounts = [(1, "demo"), (2, "live")]
        .map(|(id, tier)| AccountDirectoryAccountWire {
            id,
            venue: "binance".to_string(),
            label: None,
            tier: tier.to_string(),
            venue_account_id: None,
        })
        .to_vec();
    let checks = judge(NODE, &r);
    let row = engine_row(&checks, "binance");
    assert_eq!(row.status, Status::Warn);
    assert!(row.detail.starts_with("NOT RUNNING (two active tiers)"), "{}", row.detail);
}

/// **F8 of the twin review: the derived perpetual lane is expected, not a permanent WARN.** The twin
/// `binance#PERP` runs on `BTCUSDT.P` over the default account's row and has no row of its own, so it used to
/// read "RUNNING, but no active row states it" on every health run. It is judged against the row it is
/// derived from: PASS at that row's tier, a WARN only when the tier differs. An operator's own account that
/// merely spells the label (it is mounted on another symbol) is still the old finding.
#[test]
fn a_derived_lane_twin_is_judged_against_the_row_it_is_derived_from() {
    let twin = |symbol: &str, tier: &str| VenueBlockWire {
        symbols: vec![symbol.into()],
        ..block("binance", Some("PERP"), tier, TradingState::Active)
    };
    let with = |block: VenueBlockWire| {
        let mut snap = healthy();
        snap.venues.push(block);
        judged(snap)
    };

    let checks = with(twin("BTCUSDT.P", "demo"));
    let lane = engine_row(&checks, "binance#PERP");
    assert_eq!(lane.status, Status::Pass, "{}", lane.detail);
    assert!(lane.detail.contains("RUNNING at tier demo"), "{}", lane.detail);
    assert_eq!(verdict(&checks), Verdict::Ok);

    let checks = with(twin("BTCUSDT.P", "live"));
    let lane = engine_row(&checks, "binance#PERP");
    assert_eq!(lane.status, Status::Warn);
    assert!(lane.detail.contains("RUNNING at tier live, but its active row states demo"));

    let checks = with(twin("ETHUSDT", "demo"));
    let own = engine_row(&checks, "binance#PERP");
    assert_eq!(own.status, Status::Warn, "not mounted on the lane's symbol: not the twin");
    assert!(own.detail.contains("no active row states it"), "{}", own.detail);
}

/// [`healthy`] plus a dukascopy engine (and its active row) whose venue paths `down` names.
fn with_dukascopy(down: Vec<VenueLinkDownWire>, stopped: bool) -> Vec<Check> {
    let mut snap = healthy();
    snap.venues.push(block("dukascopy", None, "demo", TradingState::Active));
    snap.venue_link_down = down;
    if stopped {
        snap.not_running = vec![not_running("dukascopy", None, Some("demo"), "adapter failed")];
    }
    let mut dir = directory();
    dir.accounts.push(AccountDirectoryAccountWire {
        id: 3,
        venue: "dukascopy".to_string(),
        label: None,
        tier: "demo".to_string(),
        venue_account_id: None,
    });
    judge(
        NODE,
        &Reads {
            snap: Ok(snap),
            features: Some(Ok(vec![FEATURE_RECONCILE_VERBS.to_string()])),
            directory: Some(Ok(dir)),
            mounts: None,
            hubs: None,
        },
    )
}

fn sidecar_down() -> VenueLinkDownWire {
    VenueLinkDownWire {
        route_key: "dukascopy".into(),
        failed_restarts: 2,
        retry_in_ms: 20_000,
        no_adapter: false,
        why_says: said("JForex session disconnected"),
        effect_says: None,
    }
}

/// **A dead venue path never reads as a healthy engine** (the owner's rule after 2026-10-26, when `PASS engine
/// dukascopy RUNNING at tier demo` stood for 2.5 hours over a dead JForex sidecar): the row is WARN, keeps what it
/// already said, and names the reason and what to expect. The other engines are untouched.
#[test]
fn a_running_engine_whose_venue_path_is_down_is_never_a_pass() {
    let checks = with_dukascopy(vec![sidecar_down()], false);
    let row = engine_row(&checks, "dukascopy");
    assert_eq!(row.status, Status::Warn, "{}", row.detail);
    for said in [
        "RUNNING at tier demo (the active row agrees)",
        "the venue path is DOWN: JForex session disconnected",
        "2 failure(s) so far",
        "next try in about 20 s",
        "orders are refused until its bridge has it back",
    ] {
        assert!(row.detail.contains(said), "{said:?} missing from {}", row.detail);
    }
    assert_eq!(verdict(&checks), Verdict::Warn, "the verdict is not OK while a path is down");
    assert_eq!(engine_row(&checks, "binance").status, Status::Pass);
    assert_eq!(engine_row(&checks, "bybit#DEMO").status, Status::Pass);
}

/// **The row promises no try nobody stated**: a bridge whose lane ended (OANDA's give-up: failures, no wait) and one that
/// is opening a session (cTrader's: neither) are still WARN, in their own words about the orders, with no "next try".
#[test]
fn a_down_path_with_no_stated_next_try_says_none() {
    let gave_up = VenueLinkDownWire {
        failed_restarts: 4,
        retry_in_ms: 0,
        effect_says: said("orders still go out"),
        ..sidecar_down()
    };
    let opening = VenueLinkDownWire {
        failed_restarts: 0,
        retry_in_ms: 0,
        effect_says: said("orders wait"),
        ..sidecar_down()
    };
    // The WHOLE row, so a "next try" clause has nowhere to hide.
    for (down, said) in [
        (
            gave_up,
            "RUNNING at tier demo (the active row agrees); the venue path is DOWN: JForex session \
             disconnected (4 failure(s) so far); orders still go out",
        ),
        (
            opening,
            "RUNNING at tier demo (the active row agrees); the venue path is DOWN: JForex session \
             disconnected; orders wait",
        ),
    ] {
        let checks = with_dukascopy(vec![down], false);
        let row = engine_row(&checks, "dukascopy");
        assert_eq!(row.status, Status::Warn, "{}", row.detail);
        assert_eq!(row.detail, said, "no next try is promised");
    }
}

/// Up reads exactly as before the field existed (an empty list is also an older node's frame), and a row that was
/// already a WARN stays one with the outage added to it.
#[test]
fn an_engine_with_no_down_path_reads_as_it_always_did() {
    let checks = with_dukascopy(Vec::new(), false);
    let row = engine_row(&checks, "dukascopy");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Status::Pass, "RUNNING at tier demo (the active row agrees)")
    );
    assert_eq!(verdict(&checks), Verdict::Ok);

    let mut snap = healthy();
    snap.venues[0] = block("binance", None, "live", TradingState::Active);
    snap.venue_link_down =
        vec![VenueLinkDownWire { route_key: "binance".into(), ..sidecar_down() }];
    let checks = judged(snap);
    let row = engine_row(&checks, "binance");
    assert_eq!(row.status, Status::Warn);
    assert!(
        row.detail.contains("RUNNING at tier live, but its active row states demo"),
        "{}",
        row.detail
    );
    assert!(row.detail.contains("the venue path is DOWN"), "{}", row.detail);
}

/// The outage of an account the node lists NOT RUNNING is history: its row says why it does not run, not that its
/// path is down.
#[test]
fn a_down_path_of_an_account_that_does_not_run_is_not_said() {
    let checks = with_dukascopy(vec![sidecar_down()], true);
    let row = engine_row(&checks, "dukascopy");
    assert_eq!(row.detail, "NOT RUNNING (demo): adapter failed");
}

#[test]
fn a_node_that_knows_no_account_is_a_fail() {
    let mut snap = healthy();
    snap.venues.clear();
    let r = Reads { snap: Ok(snap), features: None, directory: None, mounts: None, hubs: None };
    let checks = judge(NODE, &r);
    assert_eq!(only(&checks, "engine").status, Status::Fail);
}

/// A fresh server's EMPTY node (no daemon profile, no account; the owner, 2026-11-16): the directory read and lists
/// no row, so the `engine` row says the node runs nothing and why, as a WARN, never a FAIL.
#[test]
fn a_node_with_no_active_row_runs_nothing_and_says_why() {
    let mut snap = healthy();
    snap.venues.clear();
    let r = Reads {
        snap: Ok(snap),
        features: Some(Ok(vec![FEATURE_RECONCILE_VERBS.to_string()])),
        directory: Some(Ok(AccountDirectoryWire { venues: Vec::new(), accounts: Vec::new() })),
        mounts: Some(Vec::new()),
        hubs: None,
    };
    let checks = judge(NODE, &r);
    let engine = only(&checks, "engine");
    assert_eq!(engine.status, Status::Warn, "{checks:#?}");
    assert!(engine.detail.contains("no active row"), "{}", engine.detail);
    assert!(engine.detail.contains("daemon profile"), "{}", engine.detail);
}

// ---- a stale duplicate block ----

#[test]
fn one_route_key_published_twice_is_a_fail() {
    let mut snap = healthy();
    snap.venues.insert(1, block("bybit", Some("DEMO"), "demo", TradingState::Active));
    let checks = judged(snap);
    let dup = only(&checks, "duplicates");
    assert_eq!(dup.status, Status::Fail);
    assert_eq!(dup.scope, "bybit#DEMO");
    assert!(dup.detail.starts_with("2 blocks share this route key"), "{}", dup.detail);
    assert_eq!(verdict(&checks), Verdict::Fail);
}

#[test]
fn a_stopped_account_that_keeps_its_block_is_a_warn_and_its_position_is_unmanaged() {
    let mut snap = healthy();
    snap.venues[1].positions = vec![position("ETHUSDT", 8.34)];
    snap.not_running = vec![not_running("bybit", Some("DEMO"), Some("demo"), "account inactive")];
    let checks = judged(snap);
    let stale = only(&checks, "duplicates");
    assert_eq!((stale.status, stale.scope.as_str()), (Status::Warn, "bybit#DEMO"));
    assert!(stale.detail.contains("stopped engine's block is still published"));
    let positions = only(&checks, "positions");
    assert_eq!(positions.status, Status::Warn);
    assert!(
        positions.detail.contains("1 on an account that is NOT RUNNING"),
        "{}",
        positions.detail
    );
    assert!(positions.items[0].contains("nothing manages it"), "{:?}", positions.items);
    // The account is NOT RUNNING, not "RUNNING" because a block exists for it.
    assert!(engine_row(&checks, "bybit#DEMO").detail.starts_with("NOT RUNNING"));
}

#[test]
fn blocks_without_route_keys_leave_duplicates_unknown() {
    let mut snap = healthy();
    for b in &mut snap.venues {
        b.route_key = None;
    }
    let r = Reads { snap: Ok(snap), features: None, directory: None, mounts: None, hubs: None };
    let checks = judge(NODE, &r);
    let dup = only(&checks, "duplicates");
    assert_eq!(dup.status, Status::Unknown);
    assert!(dup.detail.contains("2 block(s) carry no route key"), "{}", dup.detail);
}
