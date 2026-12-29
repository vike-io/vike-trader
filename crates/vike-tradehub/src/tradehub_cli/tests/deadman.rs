//! The dead-man policy fold (M4) and the LINK dead-man (M13).

use super::*;
use std::assert_matches;

// ---------------------------------------------------------------------------------------------
// The dead-man switch (M4) — the policy key REACHES `CoreConfig`. The trip behaviour itself is
// `crates/vike-core/src/runtime/tests/safety/deadman.rs`'s job (`trips_after_timeout_and_cancels_all_
// open_orders`, `cancel_all_and_halt_engages_the_sentinel`); these pin only the fold from the
// file's two keys to the config the live mount hands the core, which is the half that did not
// exist before. Asserting the config is far more robust than racing a timer, and it is the
// whole of what this binary adds. The file→`Policy` half is `vike-config`'s own; `Policy`'s
// fields are public, so the variants are spelled as struct updates rather than round-tripped
// through a temp file that would prove the loader a second time.
// ---------------------------------------------------------------------------------------------

/// **The re-ruling, pinned at the seam:** a live mount that says NOTHING arms NO dead-man.
/// This test was `the_default_policy_arms_the_deadman_at_sixty_seconds_halting_on_the_
/// process_sentinel` for one morning and asserted the opposite; `vike_config::Policy::
/// deadman_timeout_ms` records why the ruling reversed (the switch observes silence, so an
/// armed default halted every session-bounded venue at every close). The absent key and the
/// explicit zero reach the core IDENTICALLY — `None`, no `DeadMan`, no timer — and are told
/// apart only by the warning, which the sibling test below pins.
#[test]
fn a_policy_that_says_nothing_arms_no_deadman() {
    assert!(
        deadman_config_from_policy(&vike_config::Policy::default()).is_none(),
        "an ABSENT key is OFF — nothing arms the silence-detector unless an operator writes it"
    );
}

/// The recommended line, WRITTEN, arms the switch at sixty seconds, halting, writing the
/// process's ONE HALT sentinel. Each of the four is asserted separately, because each is a
/// distinct way to be wrong — `None` (not armed), a different number (armed at the wrong
/// silence), `CancelAll` (trips and lets the strategy re-quote into a market it has not seen),
/// and a `None` halt file (engages the in-process gate but leaves the venue adapters'
/// cross-process check un-tripped).
#[test]
fn the_recommended_line_arms_the_deadman_at_sixty_seconds_halting_on_the_process_sentinel() {
    let policy = vike_config::Policy {
        deadman_timeout_ms: Some(vike_config::RECOMMENDED_DEADMAN_TIMEOUT_MS),
        ..vike_config::Policy::default()
    };
    let config = deadman_config_from_policy(&policy).expect("a written key ARMS the dead-man");
    assert_eq!(config.timeout, Duration::from_secs(60));
    assert_eq!(config.action, vike_model::DeadManAction::CancelAllAndHalt);
    assert!(config.action.engages_halt(), "the default action must engage HALT, not only cancel");
    // The resolver is memoized process-wide, so this is the path the start's halt report printed and
    // the one `touch HALT` in the runbook writes; the submit boundary that checks it is the gatewayhub's.
    assert_eq!(
        config.halt_file,
        Some(vike_boot::halt::halt_path_from_env()),
        "the automatic trip and the manual kill switch must write ONE file"
    );
}

/// `deadman_timeout_ms = 0` is the EXPLICIT-off spelling, and it disables by ABSENCE: the core
/// gets `None`, builds no `DeadMan` and arms no timer — not a config with a zero inside it,
/// which the core would clamp to 1 ms and trip on the first quiet millisecond.
#[test]
fn deadman_timeout_zero_disarms_the_switch_by_absence() {
    let policy = vike_config::Policy {
        deadman_timeout_ms: Some(vike_config::DEADMAN_DISABLED_MS),
        ..vike_config::Policy::default()
    };
    assert!(deadman_config_from_policy(&policy).is_none(), "0 means OFF, and OFF means None");
}

/// The absent-key warning's DECISION, with no subscriber: a message for `None` only — not for
/// the explicit zero (the operator's recorded decision) and not for an armed value — and the
/// message names the file, the key, what the switch would do, the recommendation as a
/// paste-ready line, the zero that silences it, and the successor. The EMISSION (once, through
/// `tracing`) is `crates/vike-tradehub/tests/deadman_absent_warning.rs`'s job, in its own
/// binary, because a global-subscriber capture cannot share a test binary with tests that
/// drive `live_runtime_with` under no subscriber.
///
/// ⚠ **This used to be a PAIR — one test per `Authority` arm — because the remedy used to
/// render differently depending on whether a box's settings files still answered.**
/// `docs/decisions/0086` deletes the files arm outright: there is one store now, so there is one
/// rendering, and this test carries what both halves used to prove.
#[test]
fn the_absent_key_warning_fires_for_none_alone_and_names_what_an_operator_needs() {
    let absent = vike_config::Policy::default();
    let msg = deadman_absent_warning(&absent).expect("an absent key WARNS whichever store answers");
    assert!(msg.contains("`policy.deadman_timeout_ms`"), "names the key: {msg}");
    assert!(msg.contains("cancel every resting"), "says what it would do: {msg}");
    assert!(msg.contains("engage HALT"), "…and that the default action halts: {msg}");
    assert!(msg.contains("observes SILENCE, not the connection"), "states the cost: {msg}");
    // The remedy, both halves, in the vocabulary of the store that answered.
    assert!(
        msg.contains("vike-trader config set policy.deadman_timeout_ms 60000"),
        "the arming line must be a command this box can run: {msg}"
    );
    assert!(
        msg.contains("vike-trader config set policy.deadman_timeout_ms 0"),
        "…and so must the one that records a decision AGAINST it: {msg}"
    );
    assert!(
        msg.contains("the settings database does not carry `policy.deadman_timeout_ms`"),
        "the headline names the store: {msg}"
    );
    // ⚠ The sentence this message must NOT contain any more. It said "this live mount has NO
    // automatic stop", which became FALSE the day the connection-state switch shipped armed by
    // default (M13) — an operator reading it would disable a real protection or write a key
    // they do not need. The successor is now named as SHIPPED, not as coming, and the sentence says
    // which stop is missing.
    assert!(
        msg.contains(
            "so this live mount has no automatic stop for \"the feed went QUIET and orders are \
             still resting\""
        ),
        "the link dead-man IS an automatic stop and is on by default: {msg}"
    );
    assert!(
        msg.contains("CONNECTION-state dead-man is armed by default"),
        "names what IS armed: {msg}"
    );
    assert!(msg.contains("link_deadman_grace_ms"), "names the key that governs it: {msg}");

    let decided = vike_config::Policy {
        deadman_timeout_ms: Some(vike_config::DEADMAN_DISABLED_MS),
        ..vike_config::Policy::default()
    };
    assert_eq!(deadman_absent_warning(&decided), None, "an explicit 0 is a decision");

    let armed =
        vike_config::Policy { deadman_timeout_ms: Some(5_000), ..vike_config::Policy::default() };
    assert_eq!(deadman_absent_warning(&armed), None, "an armed switch has nothing to warn");
}

/// The SIBLING half of the same warning: `link_deadman_grace_ms = 0`'s way back is `config unset`,
/// which removes the row so the grace is the compiled-in default again — not a hand edit of a line
/// and not a write of today's default number into a new row.
#[test]
fn the_link_grace_way_back_is_a_config_unset() {
    let both_off = vike_config::Policy {
        link_deadman_grace_ms: Some(vike_config::LINK_DEADMAN_DISABLED_MS),
        ..vike_config::Policy::default()
    };
    let msg = deadman_absent_warning(&both_off).unwrap();
    assert!(msg.contains("Run `vike-trader config unset policy.link_deadman_grace_ms`"), "{msg}");
    // The whole paragraph about the link switch: its way back is the unset, never a `config set`.
    assert!(
        msg.contains(
            "\n\n⚠ AND NEITHER IS THE OTHER ONE: you wrote `link_deadman_grace_ms = 0`, which \
             turns the CONNECTION-state dead-man off for EVERY venue. So this mount has NO \
             automatic stop of any kind — not for a dead socket and not for a quiet feed. Run \
             `vike-trader config unset policy.link_deadman_grace_ms` to restore the connection-state \
             switch at its default grace; this key stays a separate decision.\n\n"
        ),
        "{msg}"
    );
    assert!(msg.contains("AND NEITHER IS THE OTHER ONE"), "{msg}");
    assert!(msg.contains("NO automatic stop of any kind"), "{msg}");
}

// --- THE LINK DEAD-MAN's fold (M13) --------------------------------------------------------
// The FOUR inputs are the policy grace, `vike_venues::link_deadman_default`, the venues this
// mount has and the LANES it subscribed for each; each test below moves ONE of them.

/// A mounted venue whose lanes DO carry a disconnect, for the fold tests — the disclosure half
/// is a separate question, tested against real [`StrategyLanePlan`]s by
/// [`the_cex_arm_subscribes_no_lane_that_could_report_a_dead_link`] below.
fn seen(venue: &str) -> (String, DeadManLinkDisclosure) {
    (venue.to_string(), DeadManLinkDisclosure::Discloses { lane: "a test lane" })
}

/// The same venue mounted over a plan whose only voice is the datahub link (no venue-side lane).
fn unseen(venue: &str) -> (String, DeadManLinkDisclosure) {
    (
        venue.to_string(),
        DeadManLinkDisclosure::StrategyLinkOnly { lane: "a test lane: the datahub link only" },
    )
}

/// The armed set's words, sorted: the set is typed (`vike_model::Venue`), the assertions read words.
fn armed_words(
    venues: &std::collections::HashSet<vike_model::Venue>,
) -> std::collections::BTreeSet<&'static str> {
    venues.iter().map(|v| v.word()).collect()
}

/// **The default, and the whole point of M13:** a policy that says NOTHING arms the link
/// switch on the venues the table says default ON — the exact opposite of the silence switch's
/// absent-key behaviour two tests up, and deliberately so.
#[test]
fn a_policy_that_says_nothing_arms_the_link_deadman_on_the_armed_venues() {
    let policy = vike_config::Policy::default();
    let venues = [seen("binance"), seen("oanda")];
    let config = link_deadman_config_from_policy(&policy, &venues)
        .expect("an ABSENT key ARMS the link dead-man — that is the M13 default");
    assert_eq!(config.grace, Duration::from_millis(vike_config::DEFAULT_LINK_DEADMAN_GRACE_MS));
    assert_eq!(config.action, vike_model::DeadManAction::CancelAllAndHalt, "shares deadman_action");
    assert_eq!(
        armed_words(&config.venues),
        std::collections::BTreeSet::from(["binance", "oanda"]),
        "both are armed: binance around the clock, oanda while its market is open"
    );
    // ⚠ …and the FX venue is on the market clock (decision 0336), so a weekend close cannot trip it;
    // the crypto venue is not on it.
    let clock = config.clock.as_ref().expect("a session venue is armed on the market clock");
    assert_eq!(armed_words(&clock.venues), std::collections::BTreeSet::from(["oanda"]));
    assert_eq!(clock.reopen_grace, vike_venues::link_deadman::LINK_DEADMAN_REOPEN_GRACE);
    // Decision 0180: the link dead-man's halt is the dead venue's alone, so its config carries NO
    // sentinel path (the field is gone); the silence switch beside it still does.
}

/// `link_deadman_grace_ms = 0` disarms it by ABSENCE, the sibling's idiom: the core gets
/// `None`, builds no latch and arms no timer.
#[test]
fn a_zero_link_grace_disarms_the_switch_by_absence() {
    let policy = vike_config::Policy {
        link_deadman_grace_ms: Some(vike_config::LINK_DEADMAN_DISABLED_MS),
        ..vike_config::Policy::default()
    };
    assert!(
        link_deadman_config_from_policy(&policy, &[seen("binance")]).is_none(),
        "0 means OFF, and OFF means None"
    );
}

/// **An FX-only start arms every venue on the MARKET CLOCK** (decision 0336): oanda, ig and ibkr are
/// `SessionBounded` rows, armed while their markets are open, and the clock names all three and no
/// other. Before that decision this start built nothing at all. (A mount with no armed venue still
/// builds nothing: `an_armed_venue_whose_lanes_disclose_nothing_here_is_not_armed`.)
#[test]
fn an_fx_only_start_arms_the_link_deadman_on_market_hours() {
    let policy = vike_config::Policy::default();
    let venues = [seen("oanda"), seen("ig"), unseen("ibkr")];
    let config = link_deadman_config_from_policy(&policy, &venues).expect("armed on the clock");
    let all = std::collections::BTreeSet::from(["ibkr", "ig", "oanda"]);
    assert_eq!(armed_words(&config.venues), all);
    let clock = config.clock.as_ref().expect("the clock");
    assert_eq!(
        armed_words(&clock.venues),
        all,
        "every one of them sleeps while its market is closed"
    );
}

/// ⚠ **A crypto-only start carries no clock**: its venues trade around the clock, so the config is the one
/// it always was (`clock: None`, the core's latch byte for byte as before decision 0336).
#[test]
fn a_crypto_only_start_carries_no_market_clock() {
    let policy = vike_config::Policy::default();
    let venues = [seen("binance"), seen("polymarket"), seen("hyperliquid"), seen("deribit")];
    let config = link_deadman_config_from_policy(&policy, &venues).expect("armed");
    assert_eq!(config.venues.len(), 4);
    assert!(config.clock.is_none(), "no session venue, no clock");
}

/// ⚠ **A venue the TABLE arms but this MOUNT cannot hear about is not armed either** — the
/// second half of the fold, and the one a venue-table-only version got wrong: it put binance
/// in the config's venue set (and printed an ARMED line for it) on a daemon that subscribes no
/// lane carrying a binance disconnect.
#[test]
fn an_armed_venue_whose_lanes_disclose_nothing_here_is_not_armed() {
    let policy = vike_config::Policy::default();
    assert!(
        link_deadman_config_from_policy(&policy, &[unseen("binance"), unseen("bybit")]).is_none(),
        "no venue can reach the latch on this mount ⇒ no config at all"
    );
    let config = link_deadman_config_from_policy(
        &policy,
        &[unseen("binance"), seen("polymarket"), unseen("okx")],
    )
    .expect("the one venue with a disclosing lane still arms");
    assert_eq!(
        armed_words(&config.venues),
        std::collections::BTreeSet::from(["polymarket"]),
        "only the venue this mount can actually hear a disconnect from"
    );
}

/// **The PRICE-ONLY venues** (`wire_price_only_feeds`: the control door's price handle for a venue no mount
/// names) are the admitting venues that no mount names, and nothing else: on a box that mounts bybit alone
/// they are binance, okx, aster, hyperliquid, deribit, ctrader, oanda, ig, ibkr, dukascopy, fxcm and polymarket (the
/// three before it never a mount: no profile names them); mounting one removes it; a venue the door does not admit for is never one (alpaca is admitted and has
/// no price-only feed: the table in `docs/ops/trading-any-symbol.md`).
#[test]
fn the_price_only_venues_are_the_admitting_venues_no_mount_names() {
    let admitting = crate::server::symbol_admission::admitting_venues();
    let only = |mounted: &[&str]| {
        let mounted: Vec<String> = mounted.iter().map(|m| (*m).to_string()).collect();
        let mut v = crate::feeds::price_only_venues(&admitting, &mounted);
        v.sort();
        v
    };
    assert_eq!(
        only(&["bybit"]),
        [
            "aster",
            "binance",
            "ctrader",
            "deribit",
            "dukascopy",
            "fxcm",
            "hyperliquid",
            "ibkr",
            "ig",
            "oanda",
            "okx",
            "polymarket"
        ]
    );
    assert_eq!(
        only(&["bybit", "okx", "hyperliquid", "deribit"]),
        ["aster", "binance", "ctrader", "dukascopy", "fxcm", "ibkr", "ig", "oanda", "polymarket"]
    );
    let rest = only(&["ctrader", "ig", "oanda", "polymarket"]);
    assert!(!rest.contains(&"ctrader".to_string()), "a mounted ctrader is its mount's");
    assert!(!rest.contains(&"ig".to_string()), "a mounted ig is its mount's");
    assert!(!rest.contains(&"oanda".to_string()), "a mounted oanda is its mount's");
    assert!(!rest.contains(&"polymarket".to_string()), "a mounted polymarket token is its mount's");
    assert_eq!(
        only(&[
            "aster",
            "binance",
            "bybit",
            "deribit",
            "hyperliquid",
            "okx",
            "ctrader",
            "ig",
            "oanda"
        ]),
        ["dukascopy", "fxcm", "ibkr", "polymarket"],
        "ibkr, dukascopy and fxcm have no feed arm, so no mount ever removes them from the set; polymarket has \
         one, and only a mount that names a token removes it"
    );
    assert!(
        only(&[
            "aster",
            "binance",
            "bybit",
            "deribit",
            "dukascopy",
            "fxcm",
            "hyperliquid",
            "okx",
            "ctrader",
            "ig",
            "oanda",
            "ibkr",
            "polymarket"
        ])
        .is_empty()
    );
    assert!(crate::feeds::price_only_venues(&[], &[]).is_empty(), "no admission, no venue");
    // The clock (owner ruling 2026-10-25) sweeps every engine, so a node with no price-only venue still
    // gets the config: an EMPTY venue set, the 30 s cadence and the price bound. The cadence is the
    // production constant, pinned here; `live_runtime` passing it is pinned by
    // `the_price_only_set_reaches_the_link_deadman_and_the_core`.
    assert_eq!(PRICE_ONLY_SWEEP, Duration::from_secs(30), "the risk clock's production cadence");
    let clock = price_only_config(&[], None, PRICE_ONLY_SWEEP);
    assert!(clock.venues.is_empty(), "nothing is price-only");
    assert_eq!(clock.sweep_interval, Duration::from_secs(30), "…and the clock still runs");
    assert_eq!(clock.max_price_age, vike_core::MAX_PRICE_AGE);
}

/// **The sweeps' price age is the door's price age, and the network each feed prices from is stated**:
/// the bound is `MAX_PRICE_AGE` itself (one constant, so the door and the core never disagree about a stale
/// price), deribit is ALWAYS priced from the mainnet host (a real deribit account is on the testnet, so the
/// core keeps it out of the margin call and the drawdown latch), Hyperliquid carries the tier its feed was
/// wired on, and no other venue is named (the CEX feeds are mainnet by design over a demo account).
#[test]
fn the_price_only_config_carries_the_price_bound_and_the_feed_networks() {
    use vike_model::AccountTier::{Demo, Live};
    // ibkr is in the set and in no `price_source` row: its feed dials the same gateway as its exec (the tier's
    // own `venue.ibkr.demo.*` rows), so it is trusted rather than crossed. dukascopy is in the set and in no
    // `price_source` row either: its quotes come from the same DEMO JForex session its exec signs on (the sidecar
    // logs into the demo server only).
    let all: Vec<String> =
        ["aster", "binance", "deribit", "dukascopy", "hyperliquid", "ibkr", "okx"]
            .into_iter()
            .map(str::to_string)
            .collect();
    let po = price_only_config(&all, Some(Demo), PRICE_ONLY_SWEEP);
    assert_eq!(po.max_price_age, vike_core::MAX_PRICE_AGE);
    assert_eq!(po.max_price_age, Duration::from_secs(60));
    let want: std::collections::HashMap<vike_model::Venue, vike_model::AccountTier> =
        [(vike_model::Venue::Deribit, Live), (vike_model::Venue::Hyperliquid, Demo)]
            .into_iter()
            .collect();
    assert_eq!(po.price_source, want);

    // Hyperliquid mounted (not price-only) or unwired: no entry, so it is trusted rather than guessed.
    let po = price_only_config(&all, None, PRICE_ONLY_SWEEP);
    assert!(!po.price_source.contains_key(&vike_model::Venue::Hyperliquid));
    let po = price_only_config(&["binance".to_string()], Some(Live), PRICE_ONLY_SWEEP);
    assert!(po.price_source.is_empty(), "a venue that is not price-only is never named");
}

/// **A price-only venue IS in the link dead-man's set, beside the mounted ones** — through the lane
/// reading `price_only_link_disclosure` gives it, so the same table decides: the CEX venues (the
/// pump) and hyperliquid and deribit (their engine's quote stream) arm, and nothing that is not price-only is added. The
/// core is told which of them it may leave unwatched while they hold nothing (`price_only_config`).
#[test]
fn a_price_only_venue_is_in_the_link_deadman_set() {
    let mounted = [seen("bybit")];
    let price_only: Vec<String> =
        ["aster", "binance", "deribit", "dukascopy", "hyperliquid", "ibkr", "okx"]
            .into_iter()
            .map(str::to_string)
            .collect();
    let venues: Vec<_> = mounted
        .iter()
        .cloned()
        .chain(price_only.iter().map(|v| (v.clone(), price_only_link_disclosure(v))))
        .collect();
    let config =
        link_deadman_config_from_policy(&vike_config::Policy::default(), &venues).expect("armed");
    for venue in ["bybit", "binance", "okx", "aster", "hyperliquid", "deribit", "ibkr", "dukascopy"]
    {
        assert!(
            armed_words(&config.venues).contains(venue),
            "{venue} is heard by the link dead-man"
        );
    }
    // ibkr's own pump discloses only `Stale`, so the two hub links are its voice: it arms by the
    // `StrategyLinkOnly` reading, on its `SessionBounded` row's market clock
    // (decision 0336; no ibkr symbol states its hours, so it never sleeps).
    assert_matches!(
        price_only_link_disclosure("ibkr"),
        DeadManLinkDisclosure::StrategyLinkOnly { .. }
    );
    assert!(matches!(
        vike_venues::link_deadman_default(vike_model::Venue::Ibkr),
        vike_venues::link_deadman::LinkDeadMan::SessionBounded { .. }
    ));
    assert!(price_only_link_disclosure("ibkr").arms("ibkr"));
    // dukascopy's price lane discloses no link state (an FX weekend close and a dead sidecar are both
    // silence), so the two hub links are its voice: it arms by the `StrategyLinkOnly` reading, while the FX
    // week is open.
    assert_matches!(
        price_only_link_disclosure("dukascopy"),
        DeadManLinkDisclosure::StrategyLinkOnly { .. }
    );
    assert!(matches!(
        vike_venues::link_deadman_default(vike_model::Venue::Dukascopy),
        vike_venues::link_deadman::LinkDeadMan::SessionBounded { .. }
    ));
    assert!(price_only_link_disclosure("dukascopy").arms("dukascopy"));
    // fxcm's is dukascopy's, for the same reason: its price lane (an Offers table polled off the reconcile
    // session) discloses no link state either, and its row is `SessionBounded`.
    assert_matches!(
        price_only_link_disclosure("fxcm"),
        DeadManLinkDisclosure::StrategyLinkOnly { .. }
    );
    assert!(matches!(
        vike_venues::link_deadman_default(vike_model::Venue::Fxcm),
        vike_venues::link_deadman::LinkDeadMan::SessionBounded { .. }
    ));
    assert!(price_only_link_disclosure("fxcm").arms("fxcm"));
    // hyperliquid's and deribit's rows are `Armed` (PR A of the market-hours spec): their price-only reading must be
    // `Discloses` (the engine's quote stream), because `StrategyLinkOnly` over an `Armed` row arms NOTHING (the trap).
    for venue in ["hyperliquid", "deribit"] {
        assert_matches!(price_only_link_disclosure(venue), DeadManLinkDisclosure::Discloses { .. });
        assert!(price_only_link_disclosure(venue).arms(venue), "{venue}");
    }
    assert_matches!(price_only_link_disclosure("okx"), DeadManLinkDisclosure::Discloses { .. });
    // oanda is price-only too, and its `SessionBounded` row arms it on the market clock (decision 0336: a
    // weekend close drops its own socket, so it sleeps while the FX week is closed).
    assert_matches!(price_only_link_disclosure("oanda"), DeadManLinkDisclosure::Discloses { .. });
    assert!(price_only_link_disclosure("oanda").arms("oanda"));
    let with_oanda: Vec<_> = venues
        .iter()
        .cloned()
        .chain([("oanda".to_string(), price_only_link_disclosure("oanda"))])
        .collect();
    let armed = link_deadman_config_from_policy(&vike_config::Policy::default(), &with_oanda)
        .expect("armed");
    assert!(armed.venues.contains(&vike_model::Venue::Oanda), "oanda is armed");
    assert_eq!(
        armed_words(&armed.clock.as_ref().expect("the market clock").venues),
        std::collections::BTreeSet::from(["dukascopy", "ibkr", "oanda"]),
        "…on the market clock, with the other session venues and none of the 24/7 ones"
    );
    let po = price_only_config(&price_only, None, PRICE_ONLY_SWEEP);
    let expected: std::collections::HashSet<vike_model::Venue> =
        config.venues.iter().copied().filter(|v| *v != vike_model::Venue::Bybit).collect();
    assert_eq!(po.venues, expected);
    assert_eq!(po.sweep_interval, Duration::from_secs(30));
    assert!(
        !po.venues.contains(&vike_model::Venue::Bybit),
        "a mounted venue is never gated on holdings: its windows keep every rule they had"
    );
}

/// **ctrader and ig, price-only, are read as their mounts are**: ctrader's own socket discloses nothing, so only
/// the two hub links speak for it (`StrategyLinkOnly`), and ig's Lightstreamer quote lane does (`Discloses`). Both
/// rows are `SessionBounded`, so both are ARMED while the FX week is open (decision 0336): an outage past the
/// grace then cancels and halts the venue while it holds an admitted symbol or a live order (and nothing
/// otherwise: the core's holdings gate), and a session the venue ends at the close cannot trip it.
#[test]
fn a_price_only_ctrader_and_ig_are_armed_on_market_hours() {
    let mounted = [seen("bybit")];
    let price_only: Vec<String> = ["ctrader", "ig"].into_iter().map(str::to_string).collect();
    assert_matches!(
        price_only_link_disclosure("ctrader"),
        DeadManLinkDisclosure::StrategyLinkOnly { .. }
    );
    assert!(price_only_link_disclosure("ctrader").arms("ctrader"));
    assert_matches!(price_only_link_disclosure("ig"), DeadManLinkDisclosure::Discloses { .. });
    assert!(price_only_link_disclosure("ig").arms("ig"));
    let venues: Vec<_> = mounted
        .iter()
        .cloned()
        .chain(price_only.iter().map(|v| (v.clone(), price_only_link_disclosure(v))))
        .collect();
    let config =
        link_deadman_config_from_policy(&vike_config::Policy::default(), &venues).expect("armed");
    assert_eq!(
        armed_words(&config.venues),
        std::collections::BTreeSet::from(["bybit", "ctrader", "ig"]),
        "ctrader and ig are heard by the link dead-man"
    );
    assert_eq!(
        armed_words(&config.clock.as_ref().expect("the market clock").venues),
        std::collections::BTreeSet::from(["ctrader", "ig"]),
        "…while the FX week is open; bybit around the clock"
    );
    let po = price_only_config(&price_only, None, PRICE_ONLY_SWEEP);
    let want: std::collections::HashSet<vike_model::Venue> =
        [vike_model::Venue::Ctrader, vike_model::Venue::Ig].into_iter().collect();
    assert_eq!(po.venues, want);
    let demo: std::collections::HashMap<vike_model::Venue, vike_model::AccountTier> =
        want.iter().map(|v| (*v, vike_model::AccountTier::Demo)).collect();
    assert_eq!(po.price_source, demo, "both feeds are the DEMO account's");
}

/// **polymarket, price-only, is swept and held to the holdings gate and arms NOTHING.** Its table row is `Armed`
/// (the venue trades continuously), but the price-only feed is a quote subscription per token whose own pump
/// nothing here hears as a link, and a Polymarket account has never had a link dead-man unless a mount named a
/// token: reading it `StrategyLinkOnly` over an `Armed` row keeps it out of the armed set (`arms` is true for an
/// `Inert` or `SessionBounded` row only), so the door admitting tokens does not add a cancel-and-HALT on a datahub or gatewayhub
/// outage that nothing armed before. The arming report says so in the words of a lane the daemon does not carry.
#[test]
fn a_price_only_polymarket_is_swept_and_arms_no_dead_man() {
    assert_matches!(
        price_only_link_disclosure("polymarket"),
        DeadManLinkDisclosure::StrategyLinkOnly { .. }
    );
    assert!(matches!(
        vike_venues::link_deadman_default(vike_model::Venue::Polymarket),
        vike_venues::link_deadman::LinkDeadMan::Armed { .. }
    ));
    assert!(!price_only_link_disclosure("polymarket").arms("polymarket"));
    let price_only = ["polymarket".to_string()];
    let venues: Vec<_> = [seen("bybit")]
        .into_iter()
        .chain(price_only.iter().map(|v| (v.clone(), price_only_link_disclosure(v))))
        .collect();
    let config =
        link_deadman_config_from_policy(&vike_config::Policy::default(), &venues).expect("armed");
    assert!(
        !config.venues.contains(&vike_model::Venue::Polymarket),
        "a price-only polymarket arms no link dead-man"
    );
    let report = link_deadman_arming_report(&vike_config::Policy::default(), &venues).join("\n");
    assert!(report.contains("LINK DEAD-MAN off for polymarket"), "{report}");
    let po = price_only_config(&price_only, None, PRICE_ONLY_SWEEP);
    assert!(
        po.venues.contains(&vike_model::Venue::Polymarket),
        "the sweep and the holdings gate still read it"
    );
    assert!(po.price_source.is_empty(), "its quotes are trusted, as the CEX feeds' are");
}

/// **`price_only_link_disclosure` of every roster venue and of a word that names none, byte for
/// byte**: the reading and the `lane` the arming report prints (`link_deadman_arming_report`'s
/// `over {lane}`). alpaca has no price-only arm and answers the fallback's pump, as an unknown word
/// does.
#[test]
fn every_price_only_link_disclosure_is_pinned_verbatim() {
    use DeadManLinkDisclosure::{Discloses, StrategyLinkOnly};
    const PUMP: DeadManLinkDisclosure = Discloses {
        lane: "the on-demand quote/trade/book tick pump of each admitted symbol (the mounts' \
               pump, subscribed by the control door), watched only while the venue holds an \
               admitted symbol or a live order",
    };
    const IG: DeadManLinkDisclosure = Discloses {
        lane: "the on-demand Lightstreamer quote lane of each admitted epic onto a CoreLaneSink, \
               watched only while the venue holds an admitted symbol or a live order",
    };
    const OANDA: DeadManLinkDisclosure = Discloses {
        lane: "the on-demand pricing-stream of each admitted pair onto a CoreLaneSink, watched \
               only while the venue holds an admitted symbol or a live order",
    };
    const ENGINE: DeadManLinkDisclosure = Discloses {
        lane: "the on-demand quote stream of each admitted symbol on the venue's one market-data \
               engine (its health voice, said on the quotes lane), watched only while the venue \
               holds an admitted symbol or a live order",
    };
    const HUB_LINKS: DeadManLinkDisclosure = StrategyLinkOnly {
        lane: "the strategy-lane link to the datahub (a GapStart per held symbol when the \
               datahub session drops) AND the account's trade link to the gatewayhub, while the \
               venue holds an admitted symbol or a live order",
    };
    #[rustfmt::skip]
    const MATRIX: &[(&str, DeadManLinkDisclosure)] = &[
        ("binance",       PUMP),
        ("bybit",         PUMP),
        ("okx",           PUMP),
        ("deribit",       ENGINE),
        ("oanda",         OANDA),
        ("ig",            IG),
        ("fxcm",          HUB_LINKS),
        ("dukascopy",     HUB_LINKS),
        ("polymarket",    HUB_LINKS),
        ("ibkr",          HUB_LINKS),
        ("ctrader",       HUB_LINKS),
        ("alpaca",        PUMP),
        ("aster",         PUMP),
        ("hyperliquid",   ENGINE),
        ("no-such-venue", PUMP),
    ];
    assert_eq!(MATRIX.len(), vike_model::VENUES.len() + 1, "every roster venue, one unknown word");
    for &(venue, want) in MATRIX {
        assert!(venue == "no-such-venue" || vike_model::VENUES.contains(&venue), "{venue}");
        assert_eq!(price_only_link_disclosure(venue), want, "{venue}");
    }
}

fn ctrader_and_ig_feed_tiers() -> std::collections::BTreeMap<String, vike_model::AccountTier> {
    ["ctrader", "ig"].into_iter().map(|v| (v.to_string(), vike_model::AccountTier::Demo)).collect()
}

/// **A `live` ctrader or ig account is never swept off the demo feed** (`price_source_tiers`): the gatewayhub
/// opens the venue's ONE credentialed stream as its default `demo` account whatever other accounts exist, so
/// the feed's network is `Demo`. The core's rule (`vike_core::PriceOnlyConfig::price_source`: an engine on a
/// real network at another tier than its feed is out of the margin call and the drawdown latch; the mechanism
/// is proved in `vike-core`'s `drawdown_latch` tests) is applied here to the table this daemon hands it: a
/// `live` engine of either venue is excluded, a `demo` one is swept, a `paper` one has no network, and a venue
/// that is not price-only is never named.
#[test]
fn a_live_ctrader_or_ig_engine_on_the_demo_feed_is_out_of_the_sweeps_and_a_demo_one_is_not() {
    use crate::venue_arming::deadman::price_source_tiers;
    use vike_model::AccountTier::{Demo, Live, Paper};
    let venues: Vec<String> = ["ctrader", "ig"].into_iter().map(str::to_string).collect();
    // Whatever Hyperliquid's tier, the credentialed pair's is the demo account's.
    for hl in [None, Some(Live), Some(Demo)] {
        assert_eq!(price_source_tiers(&venues, hl), ctrader_and_ig_feed_tiers());
    }
    let po = price_only_config(&venues, None, PRICE_ONLY_SWEEP);
    let excluded = |venue: vike_model::Venue, tier| {
        tier != Paper && po.price_source.get(&venue).is_some_and(|feed| *feed != tier)
    };
    for venue in [vike_model::Venue::Ctrader, vike_model::Venue::Ig] {
        assert!(excluded(venue, Live), "a live {venue} account is out of the sweeps");
        assert!(!excluded(venue, Demo), "a demo {venue} account is swept on the demo feed");
        assert!(!excluded(venue, Paper), "a paper book has no network");
    }
    let one = price_source_tiers(&["ctrader".to_string()], None);
    assert!(!one.contains_key("ig"), "only a price-only venue is named");
}

/// **The wiring in `live_runtime_with`, pinned on the whitespace-free source** (the runtime needs a datahub
/// and a core): the dead-man's venue list is the mounts' plans PLUS the price-only set built from the same
/// `admitting` and `mounted_venues` the feeds are wired from, and the same set reaches the core, on the cadence
/// `live_runtime` hands it: `PRICE_ONLY_SWEEP`, its argument after the backend to `live_runtime_with` (the splice
/// tests pass a short one through the same parameter; only the past order client id sessions follow it).
#[test]
fn the_price_only_set_reaches_the_link_deadman_and_the_core() {
    let src: String = include_str!("../live_runtime.rs").split_whitespace().collect();
    for needle in [
        "venue_plans.iter().map(|(v,plan)|(v.clone(),adapter_link_disclosure(plan))).collect();",
        "crate::feeds::price_only_venues(&admitting,&mounted_venues);",
        "link_venues.extend(price_only_set.iter().map(|v|(v.clone(),price_only_link_disclosure(v))));",
        "link_deadman:link_deadman_config_from_policy(policy,&link_venues),",
        "price_only:Some(price_only_config(&price_only_set,hl_price_tier,price_only_sweep)),",
        ".with_follow_rows(follow_rows),PRICE_ONLY_SWEEP,order_client_id_past_sessions,order_client_id_session_recorder,)}",
        "hl_unmounted.then(||crate::venue_arming::tier::feed_tier(\"hyperliquid\",&plan_table,&adapter_policy))",
    ] {
        assert!(src.contains(needle), "live_runtime_with lost `{needle}`");
    }
}

/// **The price-only wiring's joins in `live_runtime_with`, pinned on the whitespace-free source** (the repo's
/// wiring-pin idiom; the runtime itself needs a datahub and a core). Each fragment is a way the wiring went
/// quietly wrong: the Hyperliquid network hard-coded instead of asked of the rows (`hl_price_network`), the
/// price-only feeds asked about a different venue list than the mounts' (`mounted_venues`), the watchers not
/// registered with the door (`watchers.extend`), the feeds not handed to the teardown (`feeds.extend`), the
/// wired network not reaching the account follower (`hl_feed_network`, through the feed guards), and the late
/// feeds asked to wire the price-only feeds a start with no datahub wired none of over the very same inputs
/// (decision 0314).
#[test]
fn the_price_only_wiring_joins_in_live_runtime_are_pinned() {
    let src: String = include_str!("../live_runtime.rs").split_whitespace().collect();
    for needle in [
        "hl_unmounted.then(||crate::feeds::hl_price_network(&plan_table,&adapter_policy))",
        "crate::feeds::wire_price_only_feeds(&admitting,&mounted_venues,hl_price_network,&handle,&wrap,",
        "watchers.extend(price_only.watchers);",
        "hl_feed_network=price_only.hl_network;",
        "feeds.extend(price_only.feeds);",
        "hl_feed_network=Some(*network);",
        "never_join,hl_feed_network,hl_price_network.is_some()&&late_make.is_some(),",
        "feeds:Arc::clone(&feed_guards),reconcile_legs:reconcile_driver",
        "admitting:admitting.clone(),mounted:mounted_venues.clone(),hl_network:hl_price_network,",
    ] {
        assert!(src.contains(needle), "live_runtime_with lost `{needle}`");
    }
    // …and the watchers it registered are what the door is bound to.
    assert!(
        src.contains("facts.bind_prices(watchers);"),
        "the door is bound to the registered watchers"
    );
}

/// **The CEX arm's two lanes, gated on the CODE.** The kline lane subscribes BARS and nothing else; the
/// tick pump is `subscribe_ticks`; and neither calls `subscribe_depth`, the silent-no-op trap (it emits
/// `DataClientSink::l2_snapshot`, which every sink this daemon owns drops: a depth-wired maker connects,
/// reports healthy and posts zero orders forever).
///
/// This replaced the gate on the bybit `reconcile_feed_statuses` row's single-writer condition
/// (`the_cex_arm_subscribes_only_the_bar_verb_on_the_status_bearing_handle`): that row keyed on the
/// bridge's `Feeds::status` string, which this process no longer holds, so the condition it guarded is
/// gone. The surviving half of it — "the bar lane is bars only" — is the same scan, aimed at the same
/// anchors.
#[test]
fn the_cex_arm_subscribes_bars_then_the_tick_pump_and_never_depth() {
    const FEEDS: &str = include_str!("../../feeds/cex.rs");
    // Anchored on the kline lane's function (`wire_venue_feeds`' CEX arm calls it, then calls the
    // tick-pump function, which sits directly below it in the file).
    let arm_start = FEEDS.find("fn wire_cex_kline_lane(").expect(
        "the CEX kline lane's function head has moved — this scan is anchored on it and would \
             otherwise check nothing",
    );
    // Bound the first scan at LANE 2's banner, where the tick pump takes over.
    let lane2_banner = FEEDS[arm_start..]
        .find("── LANE 2:")
        .expect("the CEX arm's lane-2 banner has moved — re-anchor this scan");
    let lane1 = &FEEDS[arm_start..arm_start + lane2_banner];
    assert!(
        lane1.contains("subscribe_bars"),
        "the CEX arm must still subscribe bars in its kline lane, or this gate is checking nothing"
    );
    for forbidden in ["subscribe_trades", "subscribe_depth", "subscribe_book", "subscribe_ticks"] {
        assert!(
            !lane1.contains(forbidden),
            "the CEX kline lane now calls `{forbidden}`: bars are this lane's one verb (the pump is \
             lane 2's, and depth is the silent-no-op trap)"
        );
    }
    // Lane 2 runs from its banner to the arming announcement.
    let lane2_start = arm_start + lane2_banner;
    let lane2_end = FEEDS[lane2_start..]
        .find("/// The CEX arming disclosure")
        .expect("the arming announcement's doc has moved — re-anchor this scan");
    let lane2 = &FEEDS[lane2_start..lane2_start + lane2_end];
    assert!(
        lane2.contains("subscribe_ticks("),
        "the CEX tick pump is `subscribe_ticks` — losing it silently un-arms the link dead-man on four venues"
    );
    // The comment above names the trap by its verb; only a CALL is forbidden.
    assert!(
        !lane2.contains(".subscribe_depth(") && !lane2.contains(".subscribe_bars("),
        "the tick pump lane subscribes the pump, not depth and not bars"
    );
}

/// ⚠ **The fact behind that filter, read off the REAL plans rather than asserted in prose.**
/// The CEX arm subscribes the kline lane and the tick pump; the kline lane discloses nothing,
/// the TICK PUMP discloses its transport state onto the core tick lane
/// (`crates/vike-bridge-core/src/depth.rs`'s `disclose_link`, one copy for the binance family, bybit and okx),
/// and the DOM depth lane — the venue's OTHER emitter — is deliberately not subscribed here.
/// Polymarket's `subscribe_book` reaches the core through a sink instead; deribit's and hyperliquid's
/// mounts through their one market-data engine's session lanes.
///
/// ⚠ **The panic arm is the point of the test and it has now flipped direction.** It used to
/// fire on `Discloses` (a depth subscription added without revisiting the decision); it fires
/// on `StrategyLinkOnly` now, because losing the pump's disclosure would silently un-arm four venues on
/// every live daemon while `vike_venues::link_deadman_default` still called them Armed —
/// exactly the false-promise state this whole fold exists to prevent, wearing the other face.
#[test]
fn the_cex_arm_subscribes_the_tick_pump_that_reports_a_dead_link() {
    for venue in [
        StrategyLanePlanCex::Binance,
        StrategyLanePlanCex::Bybit,
        StrategyLanePlanCex::Okx,
        StrategyLanePlanCex::Aster,
    ] {
        let plan = StrategyLanePlan::Cex { venue, mainnet: true };
        match adapter_link_disclosure(&plan) {
            DeadManLinkDisclosure::Discloses { lane } => {
                assert!(
                    lane.contains("tick pump"),
                    "the CEX arm's disclosure must name the lane it rests on: {lane}"
                );
                assert!(
                    lane.contains("NOT the kline lane"),
                    "…and must say which subscribed lane does NOT carry it, since that is the \
                         one a reader assumes: {lane}"
                );
            }
            DeadManLinkDisclosure::StrategyLinkOnly { lane: why } => panic!(
                "the CEX arm claims to disclose NOTHING ({why:?}) — if the tick pump's \
                     transport disclosure was removed or a subscription changed, then \
                     vike_venues::link_deadman_default's Armed rows for binance/aster/bybit/okx are \
                     a promise this daemon cannot keep: fix the pump, or move those rows, and say \
                     so here"
            ),
        }
    }
    // …and the venue whose disclosure rides a SINK rather than the tick lane is unaffected.
    assert_matches!(
        adapter_link_disclosure(&StrategyLanePlan::Polymarket),
        DeadManLinkDisclosure::Discloses { .. }
    );
    for plan in [
        StrategyLanePlan::Deribit,
        StrategyLanePlan::Hyperliquid(vike_model::VenueNetwork::Mainnet),
    ] {
        let DeadManLinkDisclosure::Discloses { lane } = adapter_link_disclosure(&plan) else {
            panic!("{plan:?} reads the engine's health voice")
        };
        assert!(lane.contains("market-data engine") && lane.contains("quote"), "{lane}");
    }
}

/// ⚠ **The end-to-end arming claim for the newly-covered venues, over the REAL plans and the
/// REAL table** — the join every other test here takes one leg of. A default `Policy`, a
/// CEX mount, and the four venues the table arms all end up in the config's venue set AND read
/// ARMED in the operator's startup lines. This is the test that would have been red on the day
/// the feature shipped.
#[test]
fn a_default_cex_start_arms_the_link_deadman_and_says_so() {
    let policy = vike_config::Policy::default();
    let mounted: Vec<(String, DeadManLinkDisclosure)> = [
        StrategyLanePlanCex::Binance,
        StrategyLanePlanCex::Bybit,
        StrategyLanePlanCex::Okx,
        StrategyLanePlanCex::Aster,
    ]
    .into_iter()
    .map(|v| {
        let plan = StrategyLanePlan::Cex { venue: v, mainnet: true };
        (v.slug().to_string(), adapter_link_disclosure(&plan))
    })
    .collect();

    let config = link_deadman_config_from_policy(&policy, &mounted)
        .expect("a default CEX mount now builds the switch — that is the whole change");
    assert_eq!(
        armed_words(&config.venues),
        std::collections::BTreeSet::from(["aster", "binance", "bybit", "okx"]),
        "every CEX venue the table arms is in the switch's venue set"
    );

    let lines = link_deadman_arming_report(&policy, &mounted);
    assert_eq!(lines.len(), 4, "one line per mounted venue");
    for line in &lines {
        assert!(line.contains("ARMED"), "an armed venue must READ armed: {line}");
        assert!(line.contains("120000 ms"), "…at the default grace: {line}");
        assert!(line.contains("tick pump"), "…naming the lane it rests on: {line}");
    }

    // ⚠ …and the venue-table half still decides independently: an FX venue mounted through a
    // DISCLOSING lane is armed only while its market is open (decision 0336), because its market has
    // sessions, while the CEX venue is armed around the clock. Without this the test above would pass
    // on a fold that had quietly become "whatever the mount can hear".
    let with_fx = [mounted[0].clone(), seen("oanda")];
    let config = link_deadman_config_from_policy(&policy, &with_fx).expect("binance still arms");
    let clock = config.clock.as_ref().expect("oanda is on the market clock");
    assert!(
        clock.venues.contains(&vike_model::Venue::Oanda)
            && !clock.venues.contains(&vike_model::Venue::Binance),
        "a session-bounded venue sleeps while its market is closed however well this daemon hears it"
    );
    let lines = link_deadman_arming_report(&policy, &with_fx);
    assert!(
        lines[1].contains("ARMED for oanda at 120000 ms while its market is open"),
        "{}",
        lines[1]
    );
    assert!(
        lines[1].contains("Asleep from the Friday 17:00 New York close to 5 min after the Sunday"),
        "…and says when it sleeps: {}",
        lines[1]
    );

    // ⚠ …and deribit, on its one market-data engine, is armed over its OWN quote and book streams and says so
    // (PR A of the market-hours spec) — asserted over the real `StrategyLanePlan`, since the line describes a real
    // mount. It read "The venue's own socket can never trip it" while #4527 had already made the engine's book
    // health disclose: a false claim about which outage halts the venue.
    let with_deribit = [
        mounted[0].clone(),
        ("deribit".to_string(), adapter_link_disclosure(&StrategyLanePlan::Deribit)),
    ];
    let lines = link_deadman_arming_report(&policy, &with_deribit);
    assert!(lines[1].contains("ARMED for deribit at 120000 ms over"), "{}", lines[1]);
    assert!(
        lines[1].contains("quote and book streams") && lines[1].contains("market-data engine"),
        "…over the engine's own streams: {}",
        lines[1]
    );
    assert!(
        !lines[1].contains("The venue's own socket can never trip it"),
        "the retired false claim is gone: {}",
        lines[1]
    );
    assert!(!lines[1].contains("no automatic stop"), "{}", lines[1]);
}

/// **The datahub link is watched on every venue whose own socket cannot open a window** (alpaca, ctrader),
/// and hyperliquid and deribit on their engine's own streams (PR A), over the REAL plans and the REAL table, with the CEX venues and polymarket
/// exactly as before, and oanda and ig ARMED while their market is open (decision 0336), as alpaca and
/// ctrader are: the pin of which venues a node arms, so a row or reading that moves (PR A's trap: an
/// `Armed` row under the `StrategyLinkOnly` reading arms NOTHING) is read here.
#[test]
fn the_datahub_link_arms_the_venues_that_used_to_be_unwatched() {
    let policy = vike_config::Policy::default();
    let plans: [(&str, StrategyLanePlan); 9] = [
        ("binance", StrategyLanePlan::Cex { venue: StrategyLanePlanCex::Binance, mainnet: true }),
        ("polymarket", StrategyLanePlan::Polymarket),
        ("hyperliquid", StrategyLanePlan::Hyperliquid(vike_model::VenueNetwork::Mainnet)),
        ("deribit", StrategyLanePlan::Deribit),
        ("alpaca", StrategyLanePlan::Alpaca),
        ("ctrader", StrategyLanePlan::Ctrader),
        ("oanda", StrategyLanePlan::Oanda),
        ("ig", StrategyLanePlan::Ig),
        ("aster", StrategyLanePlan::Cex { venue: StrategyLanePlanCex::Aster, mainnet: true }),
    ];
    let mounted: Vec<(String, DeadManLinkDisclosure)> =
        plans.iter().map(|(v, p)| ((*v).to_string(), adapter_link_disclosure(p))).collect();
    let config = link_deadman_config_from_policy(&policy, &mounted).expect("armed");
    let armed: Vec<&str> = armed_words(&config.venues).into_iter().collect();
    assert_eq!(
        armed,
        [
            "alpaca",
            "aster",
            "binance",
            "ctrader",
            "deribit",
            "hyperliquid",
            "ig",
            "oanda",
            "polymarket"
        ],
        "every mounted venue is watched"
    );
    let on_clock: Vec<&str> =
        armed_words(&config.clock.as_ref().expect("the market clock").venues).into_iter().collect();
    assert_eq!(
        on_clock,
        ["alpaca", "ctrader", "ig", "oanda"],
        "the session venues sleep while closed"
    );
    let lines = link_deadman_arming_report(&policy, &mounted);
    for (i, (venue, _)) in plans.iter().enumerate() {
        let line = &lines[i];
        assert!(line.contains(&format!("ARMED for {venue}")), "{line}");
        assert_eq!(line.contains("while its market is open"), on_clock.contains(venue), "{line}");
    }
    // The CEX and polymarket lines are the ones they always were (their lane text is unchanged).
    assert!(lines[0].contains("tick pump") && !lines[0].contains("datahub outage"), "{}", lines[0]);
    assert!(lines[1].contains("subscribe_book on every seated token"), "{}", lines[1]);
    // alpaca sleeps per symbol, not by its venue: its line says so.
    assert!(lines[4].contains("Asleep per symbol"), "{}", lines[4]);
}

/// **the CI box's thirteen venues fold to the armed set they had, plus oanda and ig on the market clock** (decision
/// 0336; the 2026-12-18 boot armed bybit, binance, okx, aster, hyperliquid, deribit, ctrader, ibkr, dukascopy and
/// fxcm and left oanda, ig and polymarket off). Every one of them rides its price-only reading there.
#[test]
fn prod2s_venues_fold_to_the_same_armed_set_plus_oanda_and_ig() {
    let words = [
        "binance",
        "bybit",
        "okx",
        "aster",
        "hyperliquid",
        "deribit",
        "ctrader",
        "ibkr",
        "dukascopy",
        "fxcm",
        "oanda",
        "ig",
        "polymarket",
    ];
    let venues: Vec<_> =
        words.iter().map(|v| (v.to_string(), price_only_link_disclosure(v))).collect();
    let config =
        link_deadman_config_from_policy(&vike_config::Policy::default(), &venues).expect("armed");
    let armed: Vec<&str> = armed_words(&config.venues).into_iter().collect();
    assert_eq!(
        armed,
        [
            "aster",
            "binance",
            "bybit",
            "ctrader",
            "deribit",
            "dukascopy",
            "fxcm",
            "hyperliquid",
            "ibkr",
            "ig",
            "oanda",
            "okx"
        ],
        "polymarket stays off; oanda and ig join"
    );
    let on_clock: Vec<&str> =
        armed_words(&config.clock.as_ref().expect("the market clock").venues).into_iter().collect();
    assert_eq!(on_clock, ["ctrader", "dukascopy", "fxcm", "ibkr", "ig", "oanda"]);
}

/// A written grace and the lighter action both arrive verbatim — the file edge has already
/// refused everything outside the bounds, so nothing is clamped here.
#[test]
fn a_written_link_grace_and_the_cancel_all_action_reach_the_core_config() {
    let policy = vike_config::Policy {
        link_deadman_grace_ms: Some(45_000),
        deadman_action: vike_model::DeadManAction::CancelAll,
        ..vike_config::Policy::default()
    };
    let config =
        link_deadman_config_from_policy(&policy, &[seen("polymarket")]).expect("45 s arms it");
    assert_eq!(config.grace, Duration::from_secs(45));
    assert_eq!(config.action, vike_model::DeadManAction::CancelAll);
    assert!(!config.action.engages_halt());
}

/// The per-venue REPORT distinguishes the THREE ways a venue can be off, by NAME, and a venue armed
/// only while its market is open — the reason it is one line per venue rather than a count. Each arm
/// is asserted on the fact an operator would act on differently.
#[test]
fn the_arming_report_tells_the_off_reasons_and_the_market_hours_apart() {
    let venues = [seen("polymarket"), seen("oanda"), seen("user"), unseen("binance")];
    let lines = link_deadman_arming_report(&vike_config::Policy::default(), &venues);
    assert_eq!(lines.len(), 4, "one line per mounted venue");
    assert!(lines[0].contains("ARMED for polymarket at 120000 ms over"), "{}", lines[0]);
    assert!(
        lines[1].contains("ARMED for oanda at 120000 ms while its market is open"),
        "the SESSION venue is armed while open (decision 0336): {}",
        lines[1]
    );
    assert!(
        lines[1].contains("Asleep from the Friday 17:00 New York close")
            && lines[1].contains("remembered and watched again from the wake")
            && lines[1].contains("a trip before the close stays until its link is back"),
        "…and says when it sleeps and what a close does to a link down: {}",
        lines[1]
    );
    // The RESIDUAL reason (an `Inert` row: a book with no venue behind it, the one left since hyperliquid and
    // deribit went `Armed`) — nothing in the policy rows can fix this one.
    assert!(lines[2].contains("off for user"), "{}", lines[2]);
    assert!(lines[2].contains("no disconnect disclosure is claimed"), "{}", lines[2]);
    // ⚠ The MOUNT reason: the venue table arms binance, and this daemon still cannot hear it.
    // The line must not say ARMED — that was the false promise this case was added for.
    assert!(lines[3].contains("off for binance"), "{}", lines[3]);
    assert!(
        !lines[3].contains("ARMED"),
        "an unreachable venue may not read as armed: {}",
        lines[3]
    );
    assert!(
        lines[3].contains("THIS DAEMON subscribes no lane"),
        "says whose fault it is — the mount's, not the venue's: {}",
        lines[3]
    );

    // …and the operator's own off-switch is reported as ITS own reason, on every venue —
    // through the one store there is, and the way back is `config unset` (it removes the row, so
    // the key is the default again) rather than "delete the line" or a write of today's default
    // (same class as the silence dead-man's own remedy; `crates/vike-config/src/remedy.rs`'s
    // `unset_clause` carries the argument).
    let off = vike_config::Policy {
        link_deadman_grace_ms: Some(vike_config::LINK_DEADMAN_DISABLED_MS),
        ..vike_config::Policy::default()
    };
    for line in link_deadman_arming_report(&off, &venues) {
        assert!(line.contains("`link_deadman_grace_ms = 0` in the settings database"), "{line}");
        assert!(
            line.contains("Run `vike-trader config unset policy.link_deadman_grace_ms`"),
            "{line}"
        );
        assert!(!line.contains("config set policy.link_deadman_grace_ms"), "{line}");
        assert!(!line.contains("Delete the line"), "{line}");
        assert!(!line.contains("settings/policy.toml"), "{line}");
    }
}

/// **The startup line names where a venue's published holiday closures END** (RISK-5): past that instant a holiday
/// reads open again, so a table that ends is never read as "no more holidays". oanda's last closure runs to the New
/// Year's Day close; ctrader, whose broker's closures the table does not hold, says no holiday is known.
#[test]
fn the_startup_line_names_where_the_published_holidays_end() {
    let lines = link_deadman_arming_report(
        &vike_config::Policy::default(),
        &[seen("oanda"), seen("ctrader")],
    );
    assert!(
        lines[0].contains("holiday closures oanda published, the last ending 2027-01-01T22:00:00Z")
            && lines[0].contains("a holiday after that is armed"),
        "{}",
        lines[0]
    );
    assert!(lines[1].contains("no holiday is known: a holiday is armed"), "{}", lines[1]);
}

/// **A run profile may not lower this ceiling either** — the twin of
/// `the_run_profile_cannot_touch_the_deadman`, and worth its own test because this switch is
/// ON by default: a `[guards]` table that could reach it would be able to DISARM a protection
/// the operator never had to ask for.
#[test]
fn the_run_profile_cannot_touch_the_link_deadman() {
    let profile =
        vike_config::run_profile::samples::live().expect("the shipped live sample parses");
    let mut config = vike_core::CoreConfig {
        submit_ack_timeout: Some(Duration::from_secs(7)),
        link_deadman: link_deadman_config_from_policy(
            &vike_config::Policy::default(),
            &[seen("binance")],
        ),
        ..vike_core::CoreConfig::default()
    };
    let _ = vike_tradehub_core::apply_guards_and_sinks(&profile, &mut config);
    assert_eq!(
        config.submit_ack_timeout,
        Some(vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT),
        "the profile's [guards] must have been APPLIED for this test to prove anything"
    );
    let ldm = config.link_deadman.expect("the profile must not have disarmed the link dead-man");
    assert_eq!(
        ldm.grace,
        Duration::from_millis(vike_config::DEFAULT_LINK_DEADMAN_GRACE_MS),
        "…nor moved its grace"
    );
}

/// A configured timeout and the lighter action both arrive: the file's `"cancel_all"` is the
/// core's `CancelAll` (one type, `vike_model::DeadManAction`), and the milliseconds are carried
/// verbatim — the file edge already refused what would need clamping.
#[test]
fn a_configured_timeout_and_the_cancel_all_action_reach_the_core_config() {
    let policy = vike_config::Policy {
        deadman_timeout_ms: Some(5_000),
        deadman_action: vike_model::DeadManAction::CancelAll,
        ..vike_config::Policy::default()
    };
    let config = deadman_config_from_policy(&policy).expect("5 s arms it");
    assert_eq!(config.timeout, Duration::from_secs(5));
    assert_eq!(config.action, vike_model::DeadManAction::CancelAll);
    assert!(!config.action.engages_halt(), "cancel_all pulls the book and leaves the state alone");
}

/// **A run profile may not lower a policy ceiling.** `apply_guards_and_sinks` runs immediately
/// after the `CoreConfig` literal in `live_runtime_with` and overwrites the guards it names; it
/// must have no way to reach `deadman`, or a `[guards]` table — a file with none of
/// the `policy` section's protections — could disarm the switch. Driven through the shipped LIVE
/// sample profile, which DOES name `submit_ack_timeout_ms`, and the assertion on that field is
/// what proves the profile was actually applied rather than ignored: a test where nothing
/// changed would be green for the wrong reason.
#[test]
fn the_run_profile_cannot_touch_the_deadman() {
    let profile =
        vike_config::run_profile::samples::live().expect("the shipped live sample parses");
    // A WRITTEN key: the default policy arms nothing now, and a test that started from `None`
    // could not tell "the profile disarmed it" from "it was never armed".
    let armed = vike_config::Policy {
        deadman_timeout_ms: Some(vike_config::RECOMMENDED_DEADMAN_TIMEOUT_MS),
        ..vike_config::Policy::default()
    };
    let mut config = vike_core::CoreConfig {
        // Deliberately NOT the sample's 30 s, so the overwrite below is observable.
        submit_ack_timeout: Some(Duration::from_secs(7)),
        deadman: deadman_config_from_policy(&armed),
        ..vike_core::CoreConfig::default()
    };
    let _ = vike_tradehub_core::apply_guards_and_sinks(&profile, &mut config);
    assert_eq!(
        config.submit_ack_timeout,
        Some(vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT),
        "the profile's [guards] must have been APPLIED for this test to prove anything"
    );
    let dm = config.deadman.expect("the profile must not have disarmed the dead-man");
    assert_eq!(dm.timeout, Duration::from_secs(60), "…nor moved its timeout");
    assert_eq!(dm.action, vike_model::DeadManAction::CancelAllAndHalt, "…nor its action");
}

/// …and a policy that DOES name the band reaches the projection the live mount threads into
/// `make_engine`. Pure: the file→`Policy` half is `vike-config`'s own `tests/load.rs`; this pins
/// the daemon's hand-off, which is the half that did not exist before Phase 6c.
#[test]
fn a_configured_band_reaches_the_live_starts_projection() {
    let policy =
        vike_config::Policy { market_slippage: Some(0.002), ..vike_config::Policy::default() };
    assert_eq!(vike_tradehub_core::AdapterPolicy::from(&policy).market_slippage, Some(0.002));
}

/// **The FACT behind hyperliquid's and deribit's `Discloses` readings, read off the engine rather than asserted in
/// prose** (PR A of the market-hours spec; it replaced the test that read deribit's old feed for `stream_status`
/// nowhere). Both venues' feeds run on their one market-data engine (decision 0333), whose session lane says a
/// top-of-book stream's health on `quotes` and a book's on `book` (`crates/vike-bridge-core/src/data_client/bus/client.rs`'s
/// `DataClientBusLane`), and the engine's refusal frame ends no connection (decision 0336: a refusal is no link
/// outage). An engine that stopped saying either, or went back to ending a connection on a refusal, makes this red:
/// the rows and these readings must then be revisited together. The files are read at run time and the test says
/// so and passes when the tree is not there (a mirror without `crates/vike-bridge-core/src`).
#[test]
fn hyperliquid_and_deribit_read_their_engines_health_voice() {
    let bus = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("vike-bridge-core")
        .join("src")
        .join("data_client")
        .join("bus");
    let (Ok(client), Ok(engine)) = (
        std::fs::read_to_string(bus.join("client.rs")),
        std::fs::read_to_string(bus.join("engine.rs")),
    ) else {
        eprintln!("skipped: {} is not in this tree", bus.display());
        return;
    };
    assert!(
        client.contains(
            "(LaneBook::None, DataClientBusStream::Top(_)) => (StreamLabel::Quotes, true)"
        ),
        "a top-of-book stream's health is said on quotes"
    );
    assert!(
        client.contains("(LaneBook::Whole, _) => (StreamLabel::Book, false)"),
        "a book's on book"
    );
    assert!(
        !engine.contains("DataClientBusFrame::Refused(why) => WebsocketSessionFrameOutcome::Fatal"),
        "a venue's refusal must not end the connection: it would open a gap on every stream it carries"
    );
    for (venue, plan) in [
        ("deribit", StrategyLanePlan::Deribit),
        ("hyperliquid", StrategyLanePlan::Hyperliquid(vike_model::VenueNetwork::Mainnet)),
    ] {
        assert_matches!(adapter_link_disclosure(&plan), DeadManLinkDisclosure::Discloses { .. });
        assert!(adapter_link_disclosure(&plan).arms(venue), "{venue}");
        assert_matches!(price_only_link_disclosure(venue), DeadManLinkDisclosure::Discloses { .. });
    }
}
