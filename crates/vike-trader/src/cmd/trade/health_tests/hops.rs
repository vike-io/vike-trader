//! The node's door and its links to the other two hubs, as the link, session and datahub rows judge them.

use super::*;
use vike_client::health::HubLeg;
use vike_hub_protocol::status::{DaemonStatus, LogLineTotals};

// ---- the links to the other two hubs ----

/// Every read answered, by a node that publishes its hub links.
fn current_reads(snap: CoreSnapshotWire) -> Reads {
    Reads {
        features: Some(Ok(vec![
            FEATURE_RECONCILE_VERBS.to_string(),
            FEATURE_HUB_LINKS.to_string(),
        ])),
        ..reads(snap)
    }
}

/// A block's route key as a row names it.
fn key_of(b: &VenueBlockWire) -> String {
    vike_tradehub_client::wire::block_key(b).word()
}

fn lost_link(route_key: &str, down_ms: u64) -> TradeLinkDownWire {
    TradeLinkDownWire {
        route_key: route_key.into(),
        down_ms,
        closed: false,
        why_says: said("the gatewayhub is stopping"),
    }
}

fn closed_lease(route_key: &str) -> TradeLinkDownWire {
    TradeLinkDownWire {
        route_key: route_key.into(),
        down_ms: 1_000,
        closed: true,
        why_says: said("taken over by key-1"),
    }
}

fn lost_feed(venue: &str, of: u32) -> PriceLinkDownWire {
    PriceLinkDownWire {
        venue: venue.into(),
        down_ms: 65_000,
        of,
        why_says: said("connection refused"),
    }
}

fn hop_rows<'a>(checks: &'a [Check], name: &str, status: Status) -> Vec<&'a Check> {
    rows(checks, name).into_iter().filter(|c| c.status == status).collect()
}

/// **THE DEFECT: a tradehub that lost a dead gatewayhub read `HEALTH: OK`, because every engine still runs.** Every
/// lease redialling is a FAIL naming the gatewayhub, with how long and why, one line per account, and the exit says so.
#[test]
fn every_trade_link_lost_is_a_fail_naming_the_gatewayhub() {
    let mut snap = healthy();
    snap.trade_link_down = vec![lost_link("binance", 185_000), lost_link("bybit#DEMO", 60_000)];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(verdict(&checks), Verdict::Fail, "{checks:#?}");
    assert_eq!(exit_number(verdict(&checks)), 2);
    let row = hop_rows(&checks, "gateway-link", Status::Fail);
    assert_eq!(row.len(), 1, "{checks:#?}");
    assert_eq!(
        row[0].detail,
        "GATEWAYHUB DOWN: 2 of 2 trade links lost for 3m 5s (the gatewayhub is stopping), so no order \
         reaches a venue. The tradehub sees only its own links, and the engines still read RUNNING. On its \
         box: bin/vikectl status (system units: systemctl status vike-gatewayhub)"
    );
    assert_eq!(
        row[0].items,
        [
            "binance: down for 3m 5s (the gatewayhub is stopping)",
            "bybit#DEMO: down for 1m 0s (the gatewayhub is stopping)",
        ]
    );
    assert!(hop_rows(&checks, "gateway-link", Status::Pass).is_empty(), "{checks:#?}");
}

/// One lease down while another is up is that lease: the gatewayhub answers, so the headline would be false.
#[test]
fn one_trade_link_lost_beside_a_live_one_is_a_warn_about_that_lease() {
    let mut snap = healthy();
    snap.trade_link_down = vec![lost_link("bybit#DEMO", 12_000)];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(verdict(&checks), Verdict::Warn, "{checks:#?}");
    let row = hop_rows(&checks, "gateway-link", Status::Warn);
    assert_eq!(row.len(), 1, "{checks:#?}");
    assert_eq!(row[0].scope, "bybit#DEMO");
    assert_eq!(
        row[0].detail,
        "its trade link to the gatewayhub is DOWN for 12s (the gatewayhub is stopping), redialling: no order \
         of this account reaches the venue until it is back. 1 other trade link(s) are up, so the gatewayhub \
         answers: this is this lease"
    );
    assert!(!format!("{checks:?}").contains("GATEWAYHUB DOWN"), "{checks:#?}");
}

/// **A lease closed for good does not read RUNNING**, on the engine row either, and it is a FAIL however many others
/// are up: nothing heals it. Its engine row keeps its account and says where to look; another account's stays a PASS.
#[test]
fn a_lease_closed_for_good_does_not_read_running() {
    let mut snap = healthy();
    snap.trade_link_down = vec![closed_lease("binance")];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(verdict(&checks), Verdict::Fail, "{checks:#?}");
    let row = hop_rows(&checks, "gateway-link", Status::Fail);
    assert_eq!(row.len(), 1, "{checks:#?}");
    assert_eq!(row[0].scope, "binance");
    assert_eq!(
        row[0].detail,
        "its trade lease to the gatewayhub is CLOSED FOR GOOD (taken over by key-1): no order or cancel of this \
         account reaches the venue and nothing redials. Fix the cause, then set the account's `account.active` \
         off and on to open a new lease"
    );
    let engine = engine_row(&checks, "binance");
    assert_eq!(engine.status, Status::Warn);
    assert_eq!(
        engine.detail,
        "NOT TRADING (demo): its trade lease is closed for good, see `gateway-link`"
    );
    assert_eq!(engine_row(&checks, "bybit#DEMO").status, Status::Pass);
}

/// Every lease closed is no claim that the gatewayhub is down: each was refused or taken over by something that answers.
#[test]
fn every_lease_closed_does_not_say_the_gatewayhub_is_down() {
    let mut snap = healthy();
    snap.trade_link_down = vec![closed_lease("binance"), closed_lease("bybit#DEMO")];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(hop_rows(&checks, "gateway-link", Status::Fail).len(), 2, "{checks:#?}");
    assert!(!format!("{checks:?}").contains("GATEWAYHUB DOWN"), "{checks:#?}");
}

/// **Every link up is a PASS for that hop alone, and an account nothing fresh speaks for says UNKNOWN, never OK**: the
/// trade link stops at the gatewayhub. Only a node that says it publishes the lists gets a PASS for an empty one.
#[test]
fn every_link_up_is_a_pass_and_a_session_nobody_answered_for_stays_unknown() {
    let mut snap = healthy();
    // A scaffolded venue, whose row reports no path yet: every roster venue's bridge reports one.
    snap.venues.push(block("newvenue", None, "demo", TradingState::Active));
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(verdict(&checks), Verdict::Warn, "the newvenue engine has no active row here");
    let pass = hop_rows(&checks, "gateway-link", Status::Pass);
    assert_eq!(pass.len(), 1, "{checks:#?}");
    assert!(
        pass[0].detail.contains("3 trade link(s) to the gatewayhub are up"),
        "{}",
        pass[0].detail
    );
    let unknown = hop_rows(&checks, "gateway-link", Status::Unknown);
    assert_eq!(unknown.len(), 3, "one per account: {checks:#?}");
    let of = |key: &str| unknown.iter().find(|c| c.scope == key).expect(key).detail.as_str();
    assert!(of("binance").contains("no fresh answer"), "{}", of("binance"));
    assert!(of("bybit#DEMO").contains("no fresh answer"), "{}", of("bybit#DEMO"));
    assert!(of("newvenue").contains("reports no such path"), "{}", of("newvenue"));
    assert_eq!(only(&checks, "price-link").status, Status::Pass);
}

// ---- the gatewayhub's session with the venue, per account ----

/// The row of `key` on `gateway-link`.
fn session_row<'a>(checks: &'a [Check], key: &str) -> &'a Check {
    let mine =
        rows(checks, "gateway-link").into_iter().filter(|c| c.scope == key).collect::<Vec<_>>();
    assert_eq!(mine.len(), 1, "{key}: {checks:#?}");
    mine[0]
}

/// **THE DEFECT: `gateway-link` read UNKNOWN for every venue's session.** An account whose bridge said up reads up, one
/// that said down reads down in the bridge's words and what it costs, each on its own row.
#[test]
fn each_account_reads_its_own_session_with_the_venue() {
    let mut snap = healthy();
    snap.venue_path_up = vec!["binance".into()];
    snap.venue_link_down = vec![VenueLinkDownWire {
        route_key: "bybit#DEMO".into(),
        failed_restarts: 0,
        retry_in_ms: 30_000,
        no_adapter: false,
        why_says: said("reset by peer"),
        effect_says: said("orders still go out on their own path"),
    }];
    let checks = judge(NODE, &current_reads(snap));
    let binance = session_row(&checks, "binance");
    assert_eq!(binance.status, Status::Pass);
    assert!(binance.detail.contains("its path to the venue is up"), "{}", binance.detail);
    let bybit = session_row(&checks, "bybit#DEMO");
    assert_eq!(bybit.status, Status::Warn);
    assert_eq!(
        bybit.detail,
        "the venue path is DOWN: reset by peer (0 failure(s) so far, the next try in about 30 s); orders still \
         go out on their own path"
    );
    assert!(hop_rows(&checks, "gateway-link", Status::Unknown).is_empty(), "{checks:#?}");
}

/// **What the CI box shows now: Dukascopy failing and five FX accounts off on purpose.** A switched-off account reads off,
/// and no fault of this hop; one that failed to start reads why, in the refusal's words.
#[test]
fn a_switched_off_account_reads_off_on_purpose_and_a_failed_one_reads_why() {
    let mut snap = healthy();
    let mut dukascopy = not_running("dukascopy", None, Some("demo"), "adapter failed");
    dukascopy.detail_error =
        start_cause("the JForex sidecar would not start: the JNLP could not be fetched");
    snap.not_running = vec![dukascopy, not_running("ctrader", None, None, "account inactive")];
    let checks = judge(NODE, &current_reads(snap));

    let off = session_row(&checks, "ctrader");
    assert_eq!(off.status, Status::Pass);
    assert_eq!(
        off.detail,
        "no session with the venue, and none is wanted: account inactive, the operator's switch"
    );
    let failed = session_row(&checks, "dukascopy");
    assert_eq!(failed.status, Status::Warn);
    assert_eq!(
        failed.detail,
        "no session with the venue: adapter failed: the JForex sidecar would not start: the JNLP could not be fetched"
    );
}

/// **A switched-off account is read by its block's KEY** (A3; since protocol 6 the key is all a row says): the operator's
/// switch reads off on purpose, a key naming another block is not the switch, and nor is a row the node's own refusal
/// stopped (no block, its `error`).
#[test]
fn a_switched_off_account_is_read_by_its_block_key_not_its_badge() {
    let mut snap = healthy();
    let off = not_running("ctrader", None, None, "account inactive");
    let failed = not_running("dukascopy", None, Some("demo"), "adapter failed");
    // The node's own refusal names no block: it is not the switch.
    let mut refused = not_running("oanda", None, Some("demo"), "account inactive");
    refused.block_word = None;
    refused.error = start_cause("account inactive since the restart");
    snap.not_running = vec![off, failed, refused];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(session_row(&checks, "ctrader").status, Status::Pass, "{checks:#?}");
    assert_eq!(session_row(&checks, "dukascopy").status, Status::Warn, "{checks:#?}");
    assert_eq!(session_row(&checks, "oanda").status, Status::Warn, "{checks:#?}");
}

/// A box with no lease at all still says why an account it wanted has no session; a paper account is not on the row.
#[test]
fn a_box_with_no_lease_still_reads_its_failed_account_and_paper_is_not_on_the_row() {
    let mut snap = healthy();
    snap.venues = vec![block("binance", None, "paper", TradingState::Active)];
    snap.not_running = vec![not_running("okx", None, Some("demo"), "adapter failed")];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(session_row(&checks, "okx").status, Status::Warn);
    assert!(rows(&checks, "gateway-link").iter().all(|c| c.scope != "binance"), "{checks:#?}");
}

/// **THE OWNER'S OLD COMPLAINT, `OK` at a dead gateway: a bridge that panicked.** The lease stays up, every order is
/// refused and nothing restarts it. That is a FAIL on this row and `NOT TRADING` on the engine's, as a closed lease is,
/// though the bridge's path says nothing and the trade link reads up.
#[test]
fn a_lease_with_no_live_adapter_is_a_fail_and_never_reads_running() {
    let mut snap = healthy();
    snap.venues.push(block("dukascopy", None, "demo", TradingState::Active));
    snap.venue_link_down = vec![VenueLinkDownWire {
        route_key: "dukascopy".into(),
        failed_restarts: 0,
        retry_in_ms: 0,
        no_adapter: true,
        why_says: said("the gatewayhub reports none on this lease"),
        effect_says: said("every order and cancel of this account is refused"),
    }];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(verdict(&checks), Verdict::Fail, "{checks:#?}");
    let session = session_row(&checks, "dukascopy");
    assert_eq!(session.status, Status::Fail);
    assert!(session.detail.contains("NO LIVE ADAPTER"), "{}", session.detail);
    let engine = engine_row(&checks, "dukascopy");
    assert_eq!(engine.status, Status::Warn);
    assert_eq!(
        engine.detail,
        "NOT TRADING (demo): the gatewayhub has no live adapter for it, see `gateway-link`"
    );
}

/// **The same verdict on a venue whose bridge reports no session yet (fxcm, ig and ibkr while their bridge cannot vouch
/// either way)**: with a live adapter and no answer the row stays UNKNOWN and moves no verdict, and with no adapter it
/// is the FAIL and the `NOT TRADING` of any other venue.
#[test]
fn a_venue_that_reports_no_session_reads_unknown_until_its_adapter_is_gone() {
    for venue in ["fxcm", "ig", "ibkr"] {
        let mut snap = healthy();
        snap.venues.push(block(venue, None, "demo", TradingState::Active));
        let checks = judge(NODE, &current_reads(snap.clone()));
        assert_eq!(session_row(&checks, venue).status, Status::Unknown, "{venue}");

        snap.venue_link_down = vec![VenueLinkDownWire {
            route_key: venue.into(),
            failed_restarts: 0,
            retry_in_ms: 0,
            no_adapter: true,
            why_says: said("the gatewayhub reports none on this lease"),
            effect_says: said("every order and cancel of this account is refused"),
        }];
        let checks = judge(NODE, &current_reads(snap));
        assert_eq!(verdict(&checks), Verdict::Fail, "{venue}: {checks:#?}");
        assert_eq!(session_row(&checks, venue).status, Status::Fail, "{venue}");
        let engine = engine_row(&checks, venue);
        assert!(engine.detail.starts_with("NOT TRADING"), "{venue}: {}", engine.detail);
    }
}

/// **A lost trade link is judged by its own row**: no second row says the session is unknown behind a link that is down.
#[test]
fn an_account_whose_trade_link_is_lost_has_no_session_row_of_its_own() {
    let mut snap = healthy();
    snap.trade_link_down = vec![lost_link("bybit#DEMO", 12_000)];
    let checks = judge(NODE, &current_reads(snap));
    let on_row = rows(&checks, "gateway-link").into_iter().filter(|c| c.scope == "bybit#DEMO");
    assert_eq!(on_row.count(), 1, "{checks:#?}");
}

// ---- when the hub rows may lean on another row ----

/// **A flat box with no mount: every dial idle, and the datahub dead reads exactly the same.** `price-link` read PASS,
/// `datahub` pointed at it, and the whole read `HEALTH: OK` though no session was read. Nothing is claimed now.
#[test]
fn every_dial_idle_is_no_reading_of_the_datahub_and_the_datahub_row_does_not_lean_on_it() {
    let mut snap = healthy();
    snap.price_dials_up = Some(0);
    let answer = DatahubAnswer::NoAnswer("connection refused".to_string());
    let checks = judge(NODE, &Reads { hubs: leg(answer), ..current_reads(snap.clone()) });
    let price = only(&checks, "price-link");
    assert_eq!(price.status, Status::Unknown, "{}", price.detail);
    assert!(price.detail.contains("no price feed holds a session"), "{}", price.detail);
    let (word, detail) = said_of(&checks, "datahub");
    assert_eq!(word, Status::Unknown);
    // The whole sentence, with no pointer at `price-link` between "a dead daemon" and "Ask".
    assert_eq!(
        detail,
        format!(
            "unknown: this client cannot dial the datahub at {DATAHUB}: connection refused. A dead \
             SSH forward reads the same as a dead daemon. Ask: vike-trader backend ping --addr \
             {DATAHUB}"
        )
    );

    // One dial up is a reading: the row is the PASS it was and the pointer is back.
    snap.price_dials_up = Some(1);
    let answer = DatahubAnswer::NoAnswer("connection refused".to_string());
    let checks = judge(NODE, &Reads { hubs: leg(answer), ..current_reads(snap.clone()) });
    assert_eq!(only(&checks, "price-link").status, Status::Pass);
    assert!(said_of(&checks, "datahub").1.contains("`price-link`"));

    // A lost lane is a fact whatever the count says, and a node that does not say is read as it always was.
    snap.price_dials_up = Some(0);
    snap.price_link_down = vec![lost_feed("binance", 2)];
    assert_eq!(only(&judge(NODE, &current_reads(snap.clone())), "price-link").status, Status::Warn);
    snap.price_dials_up = None;
    snap.price_link_down.clear();
    assert_eq!(only(&judge(NODE, &current_reads(snap)), "price-link").status, Status::Pass);
}

/// **A dead gatewayhub with no lease row to judge the orders is a FAIL on its own row**: a STARTING door and a pre-fold
/// one read `DEGRADED ... gateway-link judges those` beside no such row, and STARTING added "ask again shortly".
#[test]
fn a_dead_gatewayhub_beside_a_door_with_no_engines_is_a_fail() {
    let starting = Reads {
        snap: Err(starting_snapshot_error("starting the accounts")),
        features: None,
        directory: None,
        mounts: None,
        hubs: leg(gateway_down()),
    };
    let checks = judge(NODE, &starting);
    let (word, detail) = said_of(&checks, "gatewayhub");
    assert_eq!(word, Status::Fail, "{detail}");
    assert_eq!(detail, format!("the datahub cannot reach it: {GATEWAY_DOWN}"));
    assert_eq!(verdict(&checks), Verdict::Fail);

    let pre_fold = Reads {
        snap: Ok(CoreSnapshotWire::empty()),
        features: None,
        directory: None,
        mounts: None,
        hubs: leg(gateway_down()),
    };
    let checks = judge(NODE, &pre_fold);
    assert_eq!(only(&checks, "gatewayhub").status, Status::Fail, "{checks:#?}");
}

/// **A box whose only running engines are paper beside an account that failed to start wants the gatewayhub**, and no
/// lease can speak for it: FAIL. A paper-only box, or one whose other accounts are all switched off, keeps today's words.
#[test]
fn a_dead_gatewayhub_is_a_fail_where_an_account_wants_it_and_keeps_its_words_where_none_does() {
    let paper = || {
        let mut snap = healthy();
        snap.venues = vec![block("binance", None, "paper", TradingState::Active)];
        snap
    };
    let mut mixed = paper();
    mixed.not_running = vec![not_running("okx", None, Some("demo"), "adapter failed")];
    let checks = judge(NODE, &Reads { hubs: leg(gateway_down()), ..current_reads(mixed) });
    assert_eq!(only(&checks, "gatewayhub").status, Status::Fail, "{checks:#?}");

    let degraded = |snap: CoreSnapshotWire| {
        let checks = judge(NODE, &Reads { hubs: leg(gateway_down()), ..current_reads(snap) });
        assert!(rows(&checks, "gatewayhub").is_empty(), "{checks:#?}");
        let (word, detail) = said_of(&checks, "datahub");
        assert_eq!(word, Status::Warn);
        assert!(detail.starts_with("DEGRADED: it serves the store"), "{detail}");
    };
    degraded(paper());
    let mut off = paper();
    off.not_running = vec![not_running("okx", None, None, "account inactive")];
    degraded(off);
}

/// **A wedged gatewayhub takes the handshake and gives no report**: that is no proof the daemon answers, so every lease
/// lost reads as the gatewayhub's, never as this tradehub's side of it.
#[test]
fn every_lease_lost_beside_a_gatewayhub_that_gave_no_report_does_not_blame_this_tradehub() {
    let mut snap = healthy();
    snap.trade_link_down = snap.venues.iter().map(|b| lost_link(&key_of(b), 65_000)).collect();
    let wedged = no_word(true, "no report in time");
    let checks = judge(NODE, &Reads { hubs: leg(wedged), ..current_reads(snap) });
    let row = rows(&checks, "gateway-link").into_iter().find(|c| c.status == Status::Fail);
    let detail = &row.expect("the FAIL row").detail;
    assert!(detail.starts_with("GATEWAYHUB DOWN: 2 of 2 trade links lost"), "{detail}");
    assert!(detail.contains("gave no report"), "{detail}");
    assert!(
        detail.contains("It took the datahub's handshake and gave no report, so it looks wedged."),
        "the wedged daemon's own words, not this tradehub's side: {detail}"
    );
}

/// **The datahub asked is this client's, whatever `--node` says, so a node on another box would be judged against the
/// wrong hubs in silence.** A node that advertises another one is said beside the two rows, and moves no verdict: a tunnel
/// to the right datahub differs too. One that advertises the same address, or none, adds nothing.
#[test]
fn a_node_advertising_another_datahub_is_said_and_moves_no_verdict() {
    let with_advert = |feature: Option<&str>| {
        let mut r = Reads { hubs: leg(up()), ..current_reads(healthy()) };
        if let (Some(feature), Some(Ok(features))) = (feature, r.features.as_mut()) {
            features.push(feature.to_string());
        }
        judge(NODE, &r)
    };
    let checks = with_advert(Some("datahub=<host>:7878"));
    let datahub = rows(&checks, "datahub");
    assert_eq!(datahub.len(), 2, "{checks:#?}");
    assert_eq!(datahub[1].status, Status::Unknown);
    assert!(datahub[1].detail.contains(DATAHUB), "{}", datahub[1].detail);
    assert!(datahub[1].detail.contains("advertises <host>:7878"), "{}", datahub[1].detail);

    assert_eq!(rows(&with_advert(Some(&format!("datahub={DATAHUB}"))), "datahub").len(), 1);
    assert_eq!(rows(&with_advert(None), "datahub").len(), 1);
}

/// A node that predates the lists writes the same nothing: its rows say so and move no verdict, and it is told from a
/// node whose capabilities could not be read. A non-empty list is a fact whatever the capabilities say.
#[test]
fn an_empty_list_from_a_node_that_does_not_say_it_publishes_one_proves_nothing() {
    let checks = judged(healthy());
    assert_eq!(verdict(&checks), Verdict::Ok, "{checks:#?}");
    for name in ["gateway-link", "price-link"] {
        let c = only(&checks, name);
        assert_eq!(c.status, Status::Unknown, "{name}");
        assert!(c.detail.starts_with("unknown (node too old)"), "{name}: {}", c.detail);
    }

    let unread = Reads { features: Some(Err(unanswered("down"))), ..reads(healthy()) };
    let checks = judge(NODE, &unread);
    for name in ["gateway-link", "price-link"] {
        assert!(only(&checks, name).detail.contains("capabilities could not be read"), "{name}");
    }

    let mut snap = healthy();
    snap.trade_link_down = vec![lost_link("binance", 1_000), lost_link("bybit#DEMO", 1_000)];
    let older_says_nothing = judge(NODE, &reads(snap));
    assert_eq!(verdict(&older_says_nothing), Verdict::Fail, "a list is a fact");
}

/// **A paper-only box has no link to claim**: no row at all, whatever it advertises.
#[test]
fn a_paper_only_box_has_no_link_rows() {
    let mut snap = healthy();
    snap.venues = vec![block("binance", None, "paper", TradingState::Active)];
    let checks = judge(NODE, &current_reads(snap));
    assert!(rows(&checks, "gateway-link").is_empty(), "{checks:#?}");
    assert!(rows(&checks, "price-link").is_empty(), "{checks:#?}");
}

/// Every price feed lost is the datahub: FAIL, words naming it, strategies blind. One venue's lane beside a live one is
/// that lane: WARN. The `price-feeds` row stays what it was: a connection is not a fresh price.
#[test]
fn every_price_link_lost_is_a_fail_naming_the_datahub_and_one_is_a_warn() {
    let mut snap = healthy();
    snap.price_link_down = vec![lost_feed("binance", 2), lost_feed("bybit", 2)];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(verdict(&checks), Verdict::Fail, "{checks:#?}");
    let row = only(&checks, "price-link");
    assert_eq!(row.status, Status::Fail);
    assert_eq!(
        row.detail,
        "DATAHUB unreachable from the tradehub: 2 of 2 price feeds lost for 1m 5s (connection refused), so the \
         strategies are blind. On its box: bin/vikectl status (system units: systemctl status vike-datahub)"
    );
    assert_eq!(row.items.len(), 2);
    assert_eq!(only(&checks, "price-feeds").status, Status::Unknown);

    let mut snap = healthy();
    snap.price_link_down = vec![lost_feed("bybit", 3)];
    let checks = judge(NODE, &current_reads(snap));
    assert_eq!(verdict(&checks), Verdict::Warn, "{checks:#?}");
    let row = only(&checks, "price-link");
    assert_eq!(row.status, Status::Warn);
    assert_eq!(row.scope, "bybit");
    assert_eq!(
        row.detail,
        "its price feed's lane to the datahub is DOWN for 1m 5s (connection refused): this venue's strategies \
         hear no quote, tick or bar. 2 other price feed(s) are up, so the datahub answers: this is this lane"
    );
}

/// `adapter failed` says what lies behind it when the node kept that, and a row with no cause reads as it always did.
#[test]
fn a_not_running_row_carries_the_cause_behind_its_word() {
    let mut snap = healthy();
    snap.venues.clear();
    let mut row = not_running("binance", None, Some("demo"), "adapter failed");
    row.detail_error = start_cause("the lease is held by key-9");
    snap.not_running =
        vec![row, not_running("bybit", Some("DEMO"), Some("demo"), "adapter failed")];
    let checks = judged(snap);
    assert_eq!(
        engine_row(&checks, "binance").detail,
        "NOT RUNNING (demo): adapter failed: the lease is held by key-9"
    );
    assert_eq!(engine_row(&checks, "bybit#DEMO").detail, "NOT RUNNING (demo): adapter failed");
}

// ---- the door ----

#[test]
fn the_starting_door_is_a_warn_carrying_the_progress() {
    let r = Reads {
        snap: Err(starting_snapshot_error(
            "starting the accounts; accounts: binance up, dukascopy starting",
        )),
        features: None,
        directory: None,
        mounts: None,
        hubs: None,
    };
    let checks = judge(NODE, &r);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].status, Status::Warn);
    assert!(checks[0].detail.starts_with("STARTING"), "{}", checks[0].detail);
    assert_eq!(
        checks[0].items,
        vec!["starting the accounts; accounts: binance up, dukascopy starting".to_string()]
    );
    assert_eq!(summary_line(&checks), "HEALTH: WARN 1");

    // The progress is the refusal's param, never a slice of its words: an older node's words, which carry no
    // error, are shown whole.
    let text = "tradehub snapshot error: starting: the accounts".to_string();
    let older = HubCallError::NotNow { id: None, text: text.clone(), error: None };
    let checks = judge(NODE, &Reads { snap: Err(older), ..r });
    assert_eq!((checks[0].status, &checks[0].items), (Status::Warn, &vec![text]));
}

#[test]
fn an_unreachable_node_and_a_refused_key_are_fails_and_ask_for_nothing_more() {
    let down = Reads {
        snap: Err(unanswered("connection refused")),
        features: None,
        directory: None,
        mounts: None,
        hubs: None,
    };
    let checks = judge(NODE, &down);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].status, Status::Fail);
    assert!(
        checks[0].detail.starts_with("TRADEHUB at <host>:7879 does not answer:"),
        "{}",
        checks[0].detail
    );
    assert!(checks[0].items[0].contains("vike-trader backend status"), "{:?}", checks[0].items);
    assert_eq!(summary_line(&checks), "HEALTH: FAIL 1");

    let denied = Reads {
        snap: Err(HubCallError::AccessDenied("tradehub snapshot denied: bad mac".into())),
        features: None,
        directory: None,
        mounts: None,
        hubs: None,
    };
    let checks = judge(NODE, &denied);
    assert_eq!(checks[0].status, Status::Fail);
    assert!(checks[0].detail.contains("refused the observe handshake"));
    assert!(checks[0].items.iter().any(|i| i.contains(DEVICE_KEY_WORDS)), "{:?}", checks[0].items);
}

// ---- the datahub's word on the gatewayhub ----

const DATAHUB: &str = "<host>:7878";
const GATEWAY_DOWN: &str = "gatewayhub 127.0.0.1:7880: cannot connect: connection refused";

/// A daemon's status block, up an hour, `errors` ERROR lines the newest `error_ago_ms` before it answered.
fn status_block(daemon: &str, errors: u64, error_ago_ms: i64) -> DaemonStatus {
    use vike_hub_protocol::status::{
        DaemonFact, FACT_CONNECTIONS, FACT_FETCHES_RUNNING, FACT_STREAM_SESSIONS,
    };
    DaemonStatus {
        daemon: daemon.to_string(),
        build: "git 0123abcd clean".to_string(),
        started_ms: 10_000_000,
        uptime_ms: 3_600_000,
        ready: true,
        log_lines: Some(LogLineTotals {
            errors,
            warnings: 3,
            latest_error_ms: if errors == 0 { 0 } else { 10_000_000 + 3_600_000 - error_ago_ms },
        }),
        facts: vec![
            DaemonFact::new(FACT_CONNECTIONS, 2_u32),
            DaemonFact::new(FACT_STREAM_SESSIONS, 1_u32),
            DaemonFact::new(FACT_FETCHES_RUNNING, 0_u32),
        ],
    }
}

fn up() -> DatahubAnswer {
    DatahubAnswer::Said(Box::new(GatewayStatusReply {
        reached: true,
        error: None,
        status: Some(status_block("gatewayhub", 0, 0)),
        market_data_venues: Vec::new(),
        credentialed_data_venues: Vec::new(),
        list_refusals: Vec::new(),
    }))
}

/// A reply with no word from the gatewayhub: `reached` says whether it took the datahub's handshake.
fn no_word(reached: bool, error: &str) -> DatahubAnswer {
    DatahubAnswer::Said(Box::new(GatewayStatusReply {
        reached,
        error: Some(error.to_string()),
        status: None,
        market_data_venues: Vec::new(),
        credentialed_data_venues: Vec::new(),
        list_refusals: Vec::new(),
    }))
}

/// [`up`], with the gatewayhub's record of oanda's refused list read.
fn up_with_a_refused_list() -> DatahubAnswer {
    let DatahubAnswer::Said(mut reply) = up() else { unreachable!("up() is said") };
    reply.list_refusals = vec![vike_catalog::held_list::HeldListRefusal {
        venue: "oanda".to_string(),
        why: "oanda /v3/instruments: HTTP 401".to_string(),
        refusal_id: None,
        at_ms: 1_794_826_800_000,
    }];
    DatahubAnswer::Said(reply)
}

/// **The datahub's and the gatewayhub's own lines are `log-lines` rows of their status blocks**: none is a PASS, one
/// within the last hour of the daemon's clock a WARN, an older one a PASS that says when; a datahub that gave no block
/// is UNKNOWN with the command that reads its log on its box.
#[test]
fn each_hubs_status_block_is_its_log_lines_row() {
    let judged_with = |datahub: Option<DaemonStatus>, answer: DatahubAnswer| {
        let leg = HubLeg { addr: DATAHUB.to_string(), answer, datahub };
        judge(NODE, &Reads { hubs: Some(leg), ..current_reads(healthy()) })
    };
    let of = |checks: &[Check], daemon: &str| {
        let row = rows(checks, "log-lines").into_iter().find(|c| c.scope == daemon);
        let row = row.unwrap_or_else(|| panic!("a {daemon} log-lines row in {checks:#?}"));
        (row.status, row.detail.clone())
    };
    let quiet = judged_with(Some(status_block("datahub", 0, 0)), up());
    assert_eq!(of(&quiet, "datahub").0, Status::Pass);
    assert_eq!(of(&quiet, "gatewayhub").0, Status::Pass);
    assert!(rows(&quiet, "datahub")[0].detail.contains("build git 0123abcd clean"), "{quiet:#?}");

    let mut rising = up();
    if let DatahubAnswer::Said(reply) = &mut rising {
        reply.status = Some(status_block("gatewayhub", 2, 60_000));
    }
    let checks = judged_with(Some(status_block("datahub", 1, 7_200_000)), rising);
    let (word, detail) = of(&checks, "gatewayhub");
    assert_eq!(word, Status::Warn, "{detail}");
    assert!(detail.contains("2 ERROR line(s) since the gatewayhub started"), "{detail}");
    let (word, detail) = of(&checks, "datahub");
    assert_eq!(word, Status::Pass, "an ERROR two hours old is information: {detail}");
    assert!(detail.contains("none in the last hour"), "{detail}");

    let older = judged_with(None, up());
    let (word, detail) = of(&older, "datahub");
    assert_eq!(word, Status::Unknown);
    assert!(detail.starts_with("unknown: the datahub gave no status block"), "{detail}");
    assert!(detail.contains("Ask: "), "{detail}");
}

/// **A refused kept-list read is a `lists` WARN row** (SYM-LISTS): the venue, when, the refusal in words and the command
/// that reads it again; none when nothing is refused.
#[test]
fn a_refused_list_read_is_a_lists_row_naming_when_why_and_the_refresh() {
    assert!(door_silent(up()).iter().all(|c| c.name != "lists"), "nothing refused: no row");
    let checks = door_silent(up_with_a_refused_list());
    let (word, detail) = said_of(&checks, "lists");
    assert_eq!(word, Status::Warn);
    assert_eq!(
        detail,
        "oanda: its instrument list was refused at 2026-11-16T11:00:00Z: oanda /v3/instruments: HTTP 401. Read it \
         again: vike-trader data catalog refresh --venue oanda"
    );
}

fn gateway_down() -> DatahubAnswer {
    no_word(false, GATEWAY_DOWN)
}

fn leg(answer: DatahubAnswer) -> Option<HubLeg> {
    Some(HubLeg { addr: DATAHUB.to_string(), answer, datahub: None })
}

/// The whole table of a node whose door does not answer, beside what the datahub answered.
fn door_silent(answer: DatahubAnswer) -> Vec<Check> {
    let snap = Err(unanswered("connection refused"));
    let r = Reads { snap, features: None, directory: None, mounts: None, hubs: leg(answer) };
    judge(NODE, &r)
}

/// A row by name as `(word, detail)`.
fn said_of(checks: &[Check], name: &str) -> (Status, String) {
    let row = only(checks, name);
    (row.status, row.detail.clone())
}

#[test]
fn a_dead_tradehub_with_a_live_gatewayhub_names_each_hop() {
    let checks = door_silent(up());
    assert_eq!(only(&checks, "door").status, Status::Fail);
    assert_eq!(said_of(&checks, "datahub"), (Status::Pass, format!("answers at {DATAHUB}")));
    let (word, detail) = said_of(&checks, "gatewayhub");
    assert_eq!(word, Status::Pass);
    assert!(detail.starts_with("up 1h 0m, per the datahub (2 connection(s)"), "{detail}");
    assert!(detail.contains("says nothing of any venue"), "{detail}");
    assert_eq!(summary_line(&checks), "HEALTH: FAIL 1");
}

#[test]
fn a_dead_tradehub_with_a_dead_gatewayhub_is_two_fails() {
    let checks = door_silent(gateway_down());
    assert_eq!(only(&checks, "datahub").status, Status::Pass);
    assert_eq!(
        said_of(&checks, "gatewayhub"),
        (Status::Fail, format!("the datahub cannot reach it: {GATEWAY_DOWN}"))
    );
    assert_eq!(summary_line(&checks), "HEALTH: FAIL 2");
}

#[test]
fn a_dead_tradehub_and_a_dead_datahub_leave_the_gatewayhub_unknown() {
    let checks = door_silent(DatahubAnswer::NoAnswer("connection refused".to_string()));
    assert_eq!(
        said_of(&checks, "datahub"),
        (Status::Fail, format!("DATAHUB at {DATAHUB} does not answer: connection refused"))
    );
    let (word, detail) = said_of(&checks, "gatewayhub");
    assert_eq!(word, Status::Unknown);
    assert!(detail.contains("no hub can see it"), "{detail}");
    assert!(
        detail.contains(
            "On its box: bin/vikectl status (system units: systemctl status vike-gatewayhub)"
        ),
        "{detail}"
    );
    assert_eq!(summary_line(&checks), "HEALTH: FAIL 2");
}

/// ⚠ An old datahub is `unknown`, never "down", and moves no verdict.
#[test]
fn an_old_datahub_reads_unknown_and_moves_no_verdict() {
    let checks = door_silent(DatahubAnswer::TooOld);
    assert_eq!(only(&checks, "datahub").status, Status::Pass);
    let (word, detail) = said_of(&checks, "gatewayhub");
    assert_eq!(word, Status::Unknown);
    assert!(detail.starts_with("unknown (datahub too old)"), "{detail}");
    assert_eq!(summary_line(&checks), "HEALTH: FAIL 1");
}

#[test]
fn a_datahub_that_refuses_this_box_judges_neither_hub() {
    let checks = door_silent(DatahubAnswer::Refused("bad mac".to_string()));
    let (word, detail) = said_of(&checks, "datahub");
    assert_eq!(word, Status::Unknown);
    assert!(detail.contains("the gatewayhub and datahub are not judged"), "{detail}");
    assert!(rows(&checks, "gatewayhub").is_empty());
    assert_eq!(summary_line(&checks), "HEALTH: FAIL 1");
}

/// A STARTING door answered, so the legs follow it, and a datahub this client cannot dial is no FAIL.
#[test]
fn a_starting_door_keeps_its_warn_and_carries_the_same_legs() {
    let starting = |answer| {
        let snap = Err(starting_snapshot_error("starting the accounts"));
        Reads { snap, features: None, directory: None, mounts: None, hubs: leg(answer) }
    };
    let checks = judge(NODE, &starting(up()));
    assert_eq!(only(&checks, "gatewayhub").status, Status::Pass);
    assert_eq!(summary_line(&checks), "HEALTH: WARN 1");

    let checks = judge(NODE, &starting(DatahubAnswer::NoAnswer("refused".to_string())));
    assert_eq!(only(&checks, "datahub").status, Status::Unknown);
    assert_eq!(summary_line(&checks), "HEALTH: WARN 1");
}

/// The door answered, every link is up, and the datahub cannot reach the gatewayhub: a degraded datahub, and the row
/// claims nothing about orders.
#[test]
fn a_live_node_beside_a_datahub_that_lost_the_gatewayhub_reads_degraded() {
    let r = Reads { hubs: leg(gateway_down()), ..current_reads(healthy()) };
    let checks = judge(NODE, &r);
    let (word, detail) = said_of(&checks, "datahub");
    assert_eq!(word, Status::Warn);
    assert!(
        detail.starts_with(&format!(
            "DEGRADED: it serves the store, new venue data fails: {GATEWAY_DOWN}"
        )),
        "{detail}"
    );
    assert!(detail.contains("`gateway-link` judges those"), "{detail}");
    assert!(rows(&checks, "gatewayhub").is_empty(), "the links are up: no FAIL for the daemon");
    assert_eq!(rows(&checks, "gateway-link")[0].status, Status::Pass);
}

#[test]
fn a_datahub_this_client_cannot_dial_moves_no_verdict_beside_a_live_node() {
    let answer = DatahubAnswer::NoAnswer("connection refused".to_string());
    let r = Reads { hubs: leg(answer), ..current_reads(healthy()) };
    let checks = judge(NODE, &r);
    let (word, detail) = said_of(&checks, "datahub");
    assert_eq!(word, Status::Unknown);
    assert!(detail.contains("A dead SSH forward reads the same"), "{detail}");
    assert!(detail.contains("`price-link`"), "{detail}");
    assert!(rows(&checks, "gatewayhub").is_empty());
    assert_eq!(count(&checks, Status::Fail), 0, "{checks:?}");
}

/// ⚠ **Every lease lost is `GATEWAYHUB DOWN` only if nothing says otherwise.** The datahub reaching the daemon turns it
/// into this tradehub's side; the datahub not reaching it agrees.
#[test]
fn every_lease_lost_reads_by_what_the_datahub_saw() {
    let mut snap = healthy();
    snap.trade_link_down = snap.venues.iter().map(|b| lost_link(&key_of(b), 65_000)).collect();

    let r = Reads { hubs: leg(up()), ..current_reads(snap.clone()) };
    let checks = judge(NODE, &r);
    let row = rows(&checks, "gateway-link").into_iter().find(|c| c.status == Status::Fail);
    let detail = &row.expect("the FAIL row").detail;
    assert!(
        detail.starts_with("ALL TRADE LINKS LOST: 2 of 2 trade links lost for 1m 5s"),
        "{detail}"
    );
    assert!(
        detail.contains(
            "The datahub still reaches the gatewayhub, so the fault is on this tradehub's side of \
             it: a key, a version or the network."
        ),
        "{detail}"
    );

    let r = Reads { hubs: leg(gateway_down()), ..current_reads(snap) };
    let checks = judge(NODE, &r);
    let row = rows(&checks, "gateway-link").into_iter().find(|c| c.status == Status::Fail);
    let detail = &row.expect("the FAIL row").detail;
    assert!(detail.starts_with("GATEWAYHUB DOWN: 2 of 2 trade links lost for 1m 5s"), "{detail}");
    assert!(detail.contains("The datahub cannot reach it either"), "{detail}");
}

#[test]
fn a_gatewayhub_that_takes_the_handshake_and_gives_no_report_is_a_warn() {
    let answer =
        no_word(true, "gatewayhub at 127.0.0.1:7880 does not advertise \"gateway_status\"");
    let checks = door_silent(answer);
    let (word, detail) = said_of(&checks, "gatewayhub");
    assert_eq!(word, Status::Warn);
    assert!(detail.contains("gave no report"), "{detail}");
    assert!(detail.contains("gateway_status"), "{detail}");
}

#[test]
fn a_pre_fold_frame_is_a_warn_and_nothing_else_is_judged() {
    let mut snap = healthy();
    snap.sequence = 0;
    let r = Reads { snap: Ok(snap), features: None, directory: None, mounts: None, hubs: None };
    let checks = judge(NODE, &r);
    assert_eq!(only(&checks, "door").status, Status::Warn);
    assert!(rows(&checks, "engine").is_empty() && rows(&checks, "trading").is_empty());
    assert_eq!(verdict(&checks), Verdict::Warn);
}

#[test]
fn a_handler_fault_is_a_fail() {
    let mut snap = healthy();
    snap.error = Some(vike_tradehub_client::test_support::observe_frame::fault_saying(
        "handler panicked: index out of bounds",
    ));
    let checks = judged(snap);
    let core = only(&checks, "core");
    assert_eq!(core.status, Status::Fail);
    assert!(core.detail.contains("index out of bounds"));
}

/// A core whose cancel-all sweep ALSO panicked publishes its fault as the liveness note naming the cause and the flag
/// (`vike_core::NoteCoreFault`): still a FAIL, in the fault's words.
#[test]
fn a_fault_whose_sweep_also_panicked_is_a_fail_in_its_words() {
    let panic =
        vike_tradehub_client::test_support::observe_frame::fault_saying("index out of bounds");
    let note =
        vike_errors_table::entry_of_word("core.liveness.fault.sweep_panicked").expect("known");
    let mut snap = healthy();
    snap.error = Some(
        vike_errors::ErrorCode::of(note.id, [vike_errors::ParamValue::error(panic.code())]).into(),
    );
    let checks = judged(snap);
    let core = only(&checks, "core");
    assert_eq!(core.status, Status::Fail, "{}", core.detail);
    assert!(
        core.detail.contains("index out of bounds (cancel-all sweep also panicked)"),
        "{}",
        core.detail
    );
}
