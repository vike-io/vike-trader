//! What `TradeLaneBridge` answers for its PREFLIGHT: the batch, the plan's clock risks and the per-read clock, credential and network legs, and the snapshot it starts from.

use super::*;

/// A venue with a WIRED clock endpoint of this risk class (the planted bridge answers the read it is given).
const fn wired(risk: ClockRisk) -> VenueAdapterDeclaration {
    VenueAdapterDeclaration {
        clock: ClockDeclaration::Wired {
            endpoint: "planted",
            auth: ClockAuthentication::Public,
            risk,
        },
        ..PLANTED_DECLARATION
    }
}

static SIGNED: PlantedAdapter = PlantedAdapter {
    declaration: wired(ClockRisk::SignedTimestamp),
    server_time: Some(|_| Ok(1_700_000_000_123)),
    ..PlantedAdapter::new(
        vike_model::Venue::Binance,
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
    )
};
static NONCE: PlantedAdapter = PlantedAdapter {
    declaration: wired(ClockRisk::NonceWindow),
    server_time: Some(|_| Err("timed out".to_string())),
    ..PlantedAdapter::new(
        vike_model::Venue::Hyperliquid,
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
    )
};
static NO_CLOCK: PlantedAdapter = PlantedAdapter {
    declaration: VenueAdapterDeclaration {
        clock: ClockDeclaration::NotWired {
            reason: "ig publishes no clock",
            unmeasured_risk: None,
        },
        ..PLANTED_DECLARATION
    },
    ..PlantedAdapter::new(
        vike_model::Venue::Ig,
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
    )
};
static RISKY: PlantedAdapter = PlantedAdapter {
    declaration: VenueAdapterDeclaration {
        clock: ClockDeclaration::NotWired {
            reason: "polymarket publishes no clock",
            unmeasured_risk: Some("its signature binds the timestamp into every order"),
        },
        ..PLANTED_DECLARATION
    },
    ..PlantedAdapter::new(
        vike_model::Venue::Polymarket,
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
    )
};
static CLOCK_REG: [VenueAdapterRow; 4] = [
    VenueAdapterRow::Adapter(&SIGNED),
    VenueAdapterRow::Adapter(&NONCE),
    VenueAdapterRow::Adapter(&NO_CLOCK),
    VenueAdapterRow::Adapter(&RISKY),
];

fn clock_lane() -> TradeLaneBridge {
    let policy = ["binance", "hyperliquid", "ig", "polymarket"]
        .iter()
        .fold(vike_tradehub_core::AdapterPolicy::default(), |p, v| {
            p.with_account(v, &AccountLabel::Default, AccountTier::Demo)
        });
    lane(&CLOCK_REG, &policy)
}

fn venues_of(names: &[&str]) -> Vec<vike_model::Venue> {
    names.iter().map(|v| vike_model::Venue::from_word(v).expect("a venue")).collect()
}

/// The batch preflight: nothing asked means nothing measured; otherwise one clock leg per venue (a venue
/// whose account states no tier is declared NotChecked, no read) and the network reading last.
#[test]
fn the_batch_preflight_has_a_clock_leg_per_venue_and_the_network_last() {
    let lane = lane(&MIXED_REG, &vike_tradehub_core::AdapterPolicy::default());
    assert!(lane.preflight(&[], PreflightStep::Batch).legs.is_empty());
    let legs = lane.preflight(&[vike_model::Venue::Binance], PreflightStep::Batch).legs;
    assert!(
        matches!(&legs[0], PreflightLegWire::Clock { venue, leg: ServerTimeGapWire::NotChecked, reason: Some(why), .. }
            if *venue == vike_model::Venue::Binance && why.contains("no account row states its tier")),
        "{legs:?}"
    );
    assert!(matches!(legs.last(), Some(PreflightLegWire::Network { .. })), "{legs:?}");
}

/// **The plan carries each wired venue's clock risk class WITH the bridge's remedy sentence**, the number
/// of wired reads (they buy time budget) and no measurement: a declared gap is not wired.
#[test]
fn the_plan_carries_the_clock_risk_and_its_remedy() {
    let lane = clock_lane();
    let all = venues_of(&["binance", "hyperliquid", "ig", "polymarket"]);
    let answer = lane.preflight(&all, PreflightStep::Plan);
    assert!(answer.legs.is_empty(), "a plan measures nothing");
    let lists = answer.plan.expect("the venue lists");
    assert_eq!(lists.wired_clock_reads, 2);
    assert_eq!(
        lists.clock_risks.len(),
        2,
        "only a WIRED venue has a risk: {:?}",
        lists.clock_risks
    );
    assert_eq!(lists.clock_risks["binance"].class, ClockRisk::SignedTimestamp);
    assert_eq!(lists.clock_risks["binance"].remedy, ClockRisk::SignedTimestamp.remedy());
    assert_eq!(lists.clock_risks["hyperliquid"].class, ClockRisk::NonceWindow);
    assert_eq!(lists.clock_risks["hyperliquid"].remedy, ClockRisk::NonceWindow.remedy());
    // The question names the venues: one that is not asked has no entry.
    let only =
        lane.preflight(&venues_of(&["hyperliquid"]), PreflightStep::Plan).plan.expect("lists");
    assert_eq!(only.wired_clock_reads, 1);
    assert!(
        only.clock_risks.contains_key("hyperliquid") && !only.clock_risks.contains_key("binance")
    );
}

/// **A clock question is ONE read per venue named**: a stamp for a wired venue, the venue's error for one
/// that did not answer, and the row's own sentence (and what a drifted clock costs) for a declared gap.
#[test]
fn a_clock_question_is_one_read_and_a_declared_gap_states_its_reason() {
    let lane = clock_lane();
    let legs = lane
        .preflight(
            &venues_of(&["binance", "hyperliquid", "ig", "polymarket"]),
            PreflightStep::Clock,
        )
        .legs;
    assert_eq!(legs.len(), 4, "one leg per venue named, no network, no credential: {legs:?}");
    assert!(matches!(
        &legs[0],
        PreflightLegWire::Clock { venue, leg: ServerTimeGapWire::ServerTime { server_ms: 1_700_000_000_123, .. }, reason: None, .. }
            if *venue == vike_model::Venue::Binance
    ));
    assert!(matches!(
        &legs[1],
        PreflightLegWire::Clock { leg: ServerTimeGapWire::Unreachable(why), .. } if why.contains("timed out")
    ));
    assert!(matches!(
        &legs[2],
        PreflightLegWire::Clock { leg: ServerTimeGapWire::NotChecked, reason: Some(why), at_stake: None, .. }
            if why == "ig publishes no clock"
    ));
    assert!(matches!(
        &legs[3],
        PreflightLegWire::Clock { leg: ServerTimeGapWire::UnmeasuredRisk, reason: Some(why), at_stake: Some(cost), .. }
            if why == "polymarket publishes no clock"
                && cost == "its signature binds the timestamp into every order"
    ));
}

/// A credential question asked BEFORE any plan builds the probes first: the answer is the probe table's own
/// (here a venue that would go live and offers no probe), never "no credential probe was planned", which is
/// what an unbuilt table says.
#[test]
fn a_credential_question_before_any_plan_builds_its_probes() {
    let lane = clock_lane();
    let legs = lane.preflight(&venues_of(&["binance"]), PreflightStep::Credential).legs;
    assert!(
        matches!(&legs[..], [PreflightLegWire::Credential { venue, label: vike_model::accounts::account_keys::AccountLabel::Default, leg: CredentialGapWire::Rejected(why) }]
            if *venue == vike_model::Venue::Binance && !why.contains("was planned")),
        "{legs:?}"
    );
}

/// The network question answers ONE network leg whatever venues it names.
#[test]
fn a_network_question_answers_one_network_leg() {
    let legs = clock_lane().preflight(&[], PreflightStep::Network).legs;
    assert!(matches!(&legs[..], [PreflightLegWire::Network { .. }]), "{legs:?}");
}

/// **The wire's network leg carries the numbers the report prints**, and the clock and credential legs
/// carry what the originals said (one mapping, shared by the lane and every scripted double).
#[test]
fn the_wire_legs_carry_the_probes_words_and_numbers() {
    assert_eq!(
        network_result(NetReading::Alive { rounds: Some(7) }),
        PreflightLegWire::Network {
            reading: NetReadingWire::Alive,
            rounds: Some(7),
            since_ms: None
        }
    );
    assert!(matches!(
        network_result(NetReading::Dead { since_ms: 42 }),
        PreflightLegWire::Network {
            reading: NetReadingWire::Dead(_),
            rounds: None,
            since_ms: Some(42)
        }
    ));
    assert_eq!(
        network_result(NetReading::Unknown),
        PreflightLegWire::Network {
            reading: NetReadingWire::Unknown,
            rounds: None,
            since_ms: None
        }
    );
    assert_eq!(
        credential_result(
            vike_model::Venue::Okx,
            AccountLabel::Default,
            Err(CredentialGap::Unanswered { waited_ms: 5, detail: "d".into() })
        ),
        PreflightLegWire::Credential {
            venue: vike_model::Venue::Okx,
            label: vike_model::accounts::account_keys::AccountLabel::Default,
            leg: CredentialGapWire::Unanswered { waited_ms: 5, detail: "d".into() }
        }
    );
    assert_eq!(
        clock_result(vike_model::Venue::Binance, Ok(10), 12, 4),
        PreflightLegWire::Clock {
            venue: vike_model::Venue::Binance,
            leg: ServerTimeGapWire::ServerTime { server_ms: 10, local_ms: 12, rtt_ms: 4 },
            reason: None,
            at_stake: None
        }
    );
}

/// A policy-less table for the directory the lane was built from: the snapshot never carries a stop.
#[test]
fn the_lane_drops_a_preflight_stop_from_its_snapshot() {
    let mut policy = vike_tradehub_core::AdapterPolicy::default().with_account(
        "binance",
        &AccountLabel::Default,
        AccountTier::Demo,
    );
    policy.preflight_failed.insert("binance".to_string());
    let lane = lane(&MIXED_REG, &policy);
    let table = lane.arming_table_quiet();
    let row = table
        .rows
        .iter()
        .find(|r| r.venue == vike_model::Venue::Binance)
        .expect("the account's row");
    assert_ne!(
        row.block_word,
        vike_model::ArmingBlockWire::Known(ArmingBlock::PreflightFailed),
        "the stop is the tradehub's overlay over the table, never the daemon's state"
    );
}

#[test]
fn the_constructor_over_a_directory_matches_the_snapshot_one() {
    let policy = vike_tradehub_core::AdapterPolicy::default().with_account(
        "binance",
        &AccountLabel::Default,
        AccountTier::Live,
    );
    let a = TradeLaneBridge::new(&MIXED_REG, HashMap::new(), &policy.accounts, &BTreeMap::new());
    let b = lane(&MIXED_REG, &policy);
    let (mut a, mut b) = (a.arming_table_quiet(), b.arming_table_quiet());
    assert!(a.start_inputs.keys().eq(b.start_inputs.keys()), "both count the same accounts");
    // Each lane counts from its own draw (`StartedKeys::start_inputs`): a counter compares only with itself.
    a.start_inputs.clear();
    b.start_inputs.clear();
    assert_eq!(a, b);
}
