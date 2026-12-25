use crate::testing::RecordingClient;
use crate::{Account, BalanceMode, Engine, EventBusOutbox};
use vike_model::RiskLimits;
use vike_model::events::PositionSide;
use vike_model::test_support::key;
use vike_risk::RiskGate;

fn engine_with_state() -> Engine<RecordingClient> {
    let mut e = Engine::new(
        Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::default()),
        RecordingClient::default(),
        vike_model::Venue::Sim,
        "BTCUSDT",
    );
    let req: vike_model::OrderRequest = serde_json::from_value(serde_json::json!({
        "order_client_id": "s1", "venue": "sim", "symbol": "BTCUSDT",
        "side": 1, "qty": 2.0, "order_type": "limit", "price": 101.0
    }))
    .unwrap();
    e.now_ms = 1_000;
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&req, 1_000, &mut outbox);
    e
}

/// A snapshot's venue words (the engine's and its account's) are read once, where the snapshot is read: a word that
/// is no venue refuses it, naming the word (no engine, no panic), and the empty word (a no-account core's
/// placeholder, journaled before the venue was typed) reads as `user` and restores on it.
#[test]
fn a_snapshots_venue_word_is_read_once_where_the_snapshot_is_read() {
    vike_model::test_support::in_table(|| {
        let snap = serde_json::to_value(engine_with_state().snapshot_state()).unwrap();
        let sim = serde_json::Value::from("sim");
        assert_eq!((&snap["venue"], &snap["account"]["venue"]), (&sim, &sim), "the word");
        let read = |engine: &str, account: &str| {
            let mut json = snap.clone();
            json["venue"] = engine.into();
            json["account"]["venue"] = account.into();
            serde_json::from_value::<crate::engine_snapshot::EngineSnapshot>(json)
        };
        for (engine, account) in [("nosuchvenue", "sim"), ("sim", "nosuchvenue")] {
            let refused = read(engine, account).expect_err("an unknown word is refused");
            assert!(refused.to_string().contains("`nosuchvenue`"), "{refused}");
        }
        let placeholder = read("", "").expect("the placeholder's word");
        let back = Engine::from_snapshot(&placeholder, RecordingClient::default())
            .expect("the placeholder restores");
        assert_eq!(
            (back.venue, back.account.venue),
            (vike_model::Venue::User, vike_model::Venue::User)
        );
    })
}

#[test]
fn snapshot_restore_round_trips_exactly() {
    vike_model::test_support::in_table(|| {
        let live = engine_with_state();
        let snap = live.snapshot_state();
        let restored = Engine::from_snapshot(&snap, RecordingClient::default())
            .expect("the snapshot restores");
        // Debug-format compare = exhaustive field check (catches any field a future dev
        // forgets to add to the DTO). Client/exec_db excluded by comparing re-snapshots.
        assert_eq!(snap, restored.snapshot_state());
        assert_eq!(
            crate::engine_snapshot::state_hash(&[snap]),
            crate::engine_snapshot::state_hash(&[restored.snapshot_state()])
        );
    })
}

/// The determinism fence in bytes. `state_hash` is compared ACROSS BINARY VERSIONS
/// (`vike_core::replay` re-hashes a restored snapshot and compares it to the hash a
/// possibly-older binary recorded in the journal), so the canonical JSON of a
/// default-limits snapshot is a persisted format. Adding a field that serializes when it
/// is off silently changes every recorded hash and surfaces as a spurious "determinism
/// fence failed" on a perfectly valid journal.
///
/// If this test fails you changed that format. Either mark the new field
/// `skip_serializing_if` so an off/default value stays ABSENT (the fix for the
/// `max_slippage_bps`/`require_fillable` knobs), or deliberately bump the journal
/// `VERSION` and re-pin the constant below.
/// Decision 0140: an order's delay label is stamped from a NON-journaled lane, so the fence must
/// not see it — a labelled registry and its unlabelled replay hash alike — while the snapshot
/// itself keeps the label for a restore.
#[test]
fn an_orders_delay_label_is_kept_in_the_snapshot_and_left_out_of_the_hash() {
    vike_model::test_support::in_table(|| {
        let plain = engine_with_state().snapshot_state();
        let mut labelled = plain.clone();
        for (_, order) in &mut labelled.registry {
            order.request.data_delay = Some(vike_model::StreamDelay::DELAYED);
        }
        assert!(!labelled.registry.is_empty(), "the fixture rests an order");
        assert_eq!(
            crate::engine_snapshot::state_hash(std::slice::from_ref(&labelled)),
            crate::engine_snapshot::state_hash(std::slice::from_ref(&plain)),
        );
        let json = serde_json::to_string(&labelled).unwrap();
        assert!(json.contains(r#""data_delay":{"Delayed":{"lag_ms":null}}"#), "{json}");
        assert!(!serde_json::to_string(&plain).unwrap().contains("data_delay"));
    })
}

/// A build that predates the field recomputes the hash without it (the rollback): the flag moves nothing.
#[test]
fn an_orders_unknown_lifetime_is_not_part_of_the_state_hash() {
    vike_model::test_support::in_table(|| {
        let live = engine_with_state();
        let mut flagged = live.snapshot_state();
        flagged.registry[0].1.lifetime_unknown = true;
        assert_eq!(
            crate::engine_snapshot::state_hash(&[live.snapshot_state()]),
            crate::engine_snapshot::state_hash(&[flagged]),
        );
    })
}

/// Two engines with EVERY field `state_hash` leaves out set (and a second order beside the one that
/// holds them), for the streaming hash to be checked against its clone-and-clear spec.
fn engines_with_every_excluded_field_set() -> Vec<super::EngineSnapshot> {
    let mut snap = engine_with_state().snapshot_state();
    let mut second = snap.registry[0].clone();
    second.0 = "s2".into();
    second.1.request.order_client_id = key("s2");
    snap.registry.push(second);
    let order = &mut snap.registry[0].1;
    order.request.data_delay = Some(vike_model::StreamDelay::DELAYED);
    order.deferred_events.push(vike_model::events::Event::OrderSubmitted(
        vike_model::events::OrderSubmitted { order_client_id: key("s1"), timestamp: 1_000 },
    ));
    order.replaces = Some(key("s0"));
    order.lifetime_unknown = true;
    snap.now_ms = 1_234;
    snap.account.marks.push(((vike_model::Venue::Sim, "BTCUSDT".into()), 101.5));
    snap.tier = Some(vike_model::AccountTier::Live);
    snap.native_time_release = true;
    snap.account_code = Some(vike_model::orders::client_id::OrderClientIdAccountCode::of_id(7));
    snap.broker_code_len = Some(8);
    snap.funding_clocks.push(super::FundingClock {
        symbol: "BTCUSDT".into(),
        next_timestamp: 2_000,
        rate: 0.0001,
        price: None,
        settled_timestamp: 1_000,
        armed: false,
    });
    snap.seen_trade_ids = vec!["t1".into(), "t2".into()];
    snap.seen_trade_days = vec![20_000, 20_001];
    snap.fsm_only_trade_ids = vec!["t3".into()];
    snap.fsm_only_trade_days = vec![20_000];
    snap.account_only_trade_ids = vec!["t2".into()];
    snap.fill_window_days = Some(4);
    snap.fill_floor_ms = Some(900);
    snap.ended_orders_left_out = 3;
    snap.chain_members.push(("s1".into(), "s0".into()));
    let mut labelled = snap.clone();
    labelled.route_key = Some(sim_alt());
    // a stand-in, and the no-account placeholder (hashed as the words a build before format 40 wrote)
    let mut tombstone = labelled.clone();
    tombstone.stand_in = true;
    let mut placeholder = snap.clone();
    placeholder.route_key = Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
        vike_model::Venue::User,
    ));
    placeholder.stand_in = true;
    vec![snap, labelled, tombstone, placeholder]
}

/// The streaming hash IS the clone-and-clear one, for a state where every excluded field is set and
/// for the pinned plain one, and the formatter writes the bytes `serde_json` writes.
#[test]
fn the_streaming_state_hash_equals_its_clone_and_clear_spec() {
    vike_model::test_support::in_table(|| {
        let rich = engines_with_every_excluded_field_set();
        let plain = vec![engine_with_state().snapshot_state()];
        for engines in [&rich, &plain, &Vec::new()] {
            assert_eq!(super::state_hash(engines), super::state_hash_by_clone(engines));
        }
        assert_eq!(super::state_hash(&plain), 7_489_123_288_696_764_239, "the pinned hash");
        let json = serde_json::to_string(&rich).unwrap();
        for key in [
            "data_delay",
            "deferred_events",
            "replaces",
            "lifetime_unknown",
            "tier",
            "native_time_release",
            "account_code",
            "broker_code_len",
            "funding_clocks",
            "seen_trade_days",
            "fsm_only_trade_days",
            "fill_window_days",
            "fill_floor_ms",
            "ended_orders_left_out",
            "chain_members",
        ] {
            assert!(json.contains(&format!("\"{key}\":")), "the fixture writes {key}: {json}");
        }

        // A record shaped like the journal's: another `*engines` key first, the hashed one, a key after.
        #[derive(serde::Serialize)]
        struct Record<'a> {
            sequence: u64,
            awaiting_engines: &'a [super::EngineSnapshot],
            engines: &'a [super::EngineSnapshot],
            hash: u64,
        }
        let record = Record { sequence: 1, awaiting_engines: &plain, engines: &rich, hash: 0 };
        let mut hasher = super::StateHashFormatter::at_key("engines");
        let mut written = Vec::new();
        serde::Serialize::serialize(
            &record,
            &mut serde_json::Serializer::with_formatter(&mut written, &mut hasher),
        )
        .unwrap();
        assert_eq!(written, serde_json::to_vec(&record).unwrap(), "the bytes are unchanged");
        assert_eq!(
            hasher.finish(),
            Some(super::state_hash(&rich)),
            "the value of the key is hashed"
        );
    })
}

#[test]
fn state_hash_of_a_default_limits_snapshot_is_pinned() {
    vike_model::test_support::in_table(|| {
        let snap = engine_with_state().snapshot_state();
        let json = serde_json::to_string(&snap).unwrap();
        assert!(
            !json.contains("max_slippage_bps") && !json.contains("require_fillable"),
            "off-by-default impact knobs must not reach the canonical JSON: {json}"
        );
        assert!(
            !json.contains("price_collar") && !json.contains("collar_by_symbol"),
            "the off-by-default price collar must not reach the canonical JSON: {json}"
        );
        assert!(
            !json.contains("max_account_exposure"),
            "the off-by-default ACCOUNT-aggregate exposure ceiling must not reach the canonical \
         JSON: {json}"
        );
        assert!(
            !json.contains("max_sizing_equity"),
            "the off-by-default SIZING-EQUITY ceiling must not reach the canonical JSON: {json}"
        );
        // Re-pinned 2026-11-14 for the phase-4 stored words (P4.5b's order client id keys and P4.5c's field words): the canonical JSON's keys
        // moved, nothing it describes did (the same value at the two pins below). Re-pinned 2026-11-19 for format 34: the
        // FSM trade ids are written as their difference from the account's, so the empty `seen_fsm_trade_ids` key is gone.
        // Re-pinned 2026-12-23 for format 50 (a trade's charge named «commission»): the account's keys moved, and the
        // hash in the old words is still the pin before it.
        assert_eq!(
            crate::engine_snapshot::state_hash_before_commission_names(std::slice::from_ref(&snap)),
            1_005_010_948_775_595_809,
            "the hash a build before format 50 recorded"
        );
        assert_eq!(
            crate::engine_snapshot::state_hash(&[snap]),
            7_489_123_288_696_764_239,
            "canonical-JSON hash drift"
        );
    })
}

/// The exact canonical bytes of [`RiskLimits`] on its own, OFF and FULLY ARMED, so a move of
/// the type to another crate (or any edit to its serde attributes) is checked against the
/// journal format directly: the bytes carry field names and values, never a crate path, and
/// this is the proof. The armed value sets every optional axis — both ceilings, the impact
/// knobs, the collar and its per-symbol map, and a full plus a partial per-symbol grid.
#[test]
fn risk_limits_canonical_bytes_are_pinned_off_and_fully_armed() {
    use vike_model::{PriceCollar, SymbolGrid};
    let off = RiskLimits::default();
    let off_json = concat!(
        r#"{"tick_size":null,"lot_size":null,"min_notional":null,"min_qty":null,"#,
        r#""max_notional_per_order":null,"max_total_exposure":null,"#,
        r#""max_orders_per_window":null,"window_ms":0,"max_leverage":null,"#,
        r#""block_reduce_only_overshoot":false,"initial_margin_requirement":null,"initial_margin_by_symbol":{},"#,
        r#""required_free_buying_power_percent":0.0}"#,
    );
    assert_eq!(serde_json::to_string(&off).unwrap(), off_json);
    assert_eq!(serde_json::from_str::<RiskLimits>(off_json).unwrap(), off);

    let mut armed = RiskLimits {
        tick_size: Some(0.5),
        lot_size: Some(0.01),
        min_notional: Some(10.0),
        min_qty: Some(0.001),
        max_notional_per_order: Some(25_000.0),
        max_total_exposure: Some(100_000.0),
        max_account_exposure: Some(250_000.0),
        max_sizing_equity: Some(50_000.0),
        max_orders_per_window: Some(5),
        window_ms: 1_000,
        max_leverage: Some(10.0),
        block_reduce_only_overshoot: true,
        initial_margin_requirement: Some(0.1),
        required_free_buying_power_percent: 0.05,
        max_slippage_bps: Some(25.0),
        require_fillable: true,
        price_collar: Some(PriceCollar { percent: 0.1, abs_floor: 0.02 }),
        ..RiskLimits::default()
    };
    let (eth, sol) =
        (vike_marketdata::Symbol::new("ETHUSDT"), vike_marketdata::Symbol::new("SOLUSDT"));
    armed.symbol_rows.set_initial_margin(eth, 0.2);
    armed.symbol_rows.set_collar(eth, PriceCollar { percent: 0.05, abs_floor: 1.0 });
    armed.symbol_rows.set_grid(
        eth,
        SymbolGrid {
            tick_size: Some(0.01),
            lot_size: Some(0.001),
            min_notional: Some(5.0),
            min_qty: Some(0.001),
            on_demand: false,
            tick_bands: None,
        },
    );
    armed.symbol_rows.set_grid(sol, SymbolGrid { lot_size: Some(0.1), ..SymbolGrid::default() });
    let armed_json = concat!(
        r#"{"tick_size":0.5,"lot_size":0.01,"min_notional":10.0,"min_qty":0.001,"#,
        r#""max_notional_per_order":25000.0,"max_total_exposure":100000.0,"#,
        r#""max_account_exposure":250000.0,"max_sizing_equity":50000.0,"#,
        r#""max_orders_per_window":5,"window_ms":1000,"max_leverage":10.0,"#,
        r#""block_reduce_only_overshoot":true,"initial_margin_requirement":0.1,"#,
        r#""initial_margin_by_symbol":{"ETHUSDT":0.2},"required_free_buying_power_percent":0.05,"#,
        r#""max_slippage_bps":25.0,"require_fillable":true,"#,
        r#""price_collar":{"percent":0.1,"abs_floor":0.02},"#,
        r#""collar_by_symbol":{"ETHUSDT":{"percent":0.05,"abs_floor":1.0}},"#,
        r#""grid_by_symbol":{"ETHUSDT":{"tick_size":0.01,"lot_size":0.001,"#,
        r#""min_notional":5.0,"min_qty":0.001},"SOLUSDT":{"lot_size":0.1}}}"#,
    );
    assert_eq!(serde_json::to_string(&armed).unwrap(), armed_json);
    assert_eq!(serde_json::from_str::<RiskLimits>(armed_json).unwrap(), armed);
}

/// v17's `route_key`: the default account writes NO key (so the pinned hash above is
/// untouched), a labelled engine writes its key, and `from_snapshot` gives it back.
#[test]
fn a_snapshot_without_route_key_hashes_byte_identically() {
    vike_model::test_support::in_table(|| {
        let default = engine_with_state().snapshot_state();
        assert_eq!(default.route_key, None, "route key == venue writes none");
        let json = serde_json::to_string(&default).unwrap();
        assert!(!json.contains("route_key"), "{json}");

        let mut labelled = engine_with_state();
        labelled.route_key = sim_alt();
        let snap = labelled.snapshot_state();
        assert_eq!((snap.route_key, snap.stand_in), (Some(sim_alt()), false));
        assert!(serde_json::to_string(&snap).unwrap().contains(r#""route_key":"sim#ALT""#));
        let back = Engine::from_snapshot(&snap, RecordingClient::default())
            .expect("the snapshot restores");
        assert_eq!(back.route_key, sim_alt(), "the restored engine routes as the account it was");
        assert!(!back.stand_in);
        assert_eq!(back.venue, vike_model::Venue::Sim, "and its venue stays the canonical id");
        assert_eq!(back.snapshot_state(), snap);
    })
}

fn sim_alt() -> vike_model::accounts::account_keys::AccountRef {
    vike_model::accounts::account_keys::AccountRef::from_word("sim#ALT").expect("an account key")
}

/// A STAND-IN is snapshotted as its account plus `stand_in` (format 40) and restored a stand-in of the same
/// account, its word the one a build before format 40 wrote. That older word reads into the same pair; the
/// no-account placeholder's word names no account and reads back its own venue's default account; a word that is
/// no key and no stand-in's refuses the read by name.
#[test]
fn a_stand_in_round_trips_and_its_older_word_reads_into_the_pair() {
    vike_model::test_support::in_table(|| {
        use vike_model::accounts::account_keys::AccountRef;
        let mut tombstone = engine_with_state();
        tombstone.route_key = sim_alt();
        tombstone.stand_in = true;
        let snap = tombstone.snapshot_state();
        assert_eq!((snap.route_key, snap.stand_in), (Some(sim_alt()), true));
        assert_eq!(snap.route_word().as_deref(), Some("sim#ALT#stopped"));
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains(r#""stand_in":true,"route_key":"sim#ALT""#), "{json}");
        let back = Engine::from_snapshot(&snap, RecordingClient::default()).expect("it restores");
        assert_eq!((back.route_key, back.stand_in), (sim_alt(), true));
        assert_eq!(back.snapshot_state(), snap, "and is written back byte for byte");

        // the JSON a build before format 40 wrote: no `stand_in`, the suffix on the word
        let older = |word: &str| {
            let mut v = serde_json::to_value(&snap).unwrap();
            v.as_object_mut().unwrap().remove("stand_in");
            v["route_key"] = word.into();
            serde_json::from_value::<super::EngineSnapshot>(v)
        };
        assert_eq!(older("sim#ALT#stopped").unwrap(), snap, "the older word reads into the pair");
        let no_account = older("no-account#stopped").unwrap();
        assert_eq!(no_account.account(), (AccountRef::sole_account_of(snap.venue), true));
        assert_eq!(no_account.route_word().as_deref(), Some("sim#stopped"));
        let plain = older("sim#ALT").unwrap();
        assert_eq!((plain.route_key, plain.stand_in), (Some(sim_alt()), false));
        let refused = older("sim#alt").unwrap_err().to_string();
        assert!(refused.contains("sim#alt"), "a word that is no key is refused by name: {refused}");
    })
}

/// Journal format 40 moved no hash: a stand-in's [`super::state_hash`] (and the no-account placeholder's) is the one
/// a build before it recorded for the same engine under its route-key word. The pins were taken from that build
/// (`vike_journal`'s `SNAPSHOT_STAND_INS_39` holds the same five engines), so since journal format 50 they are the
/// hash in that build's words for a trade's charge ([`super::state_hash_before_commission_names`]).
#[test]
fn a_stand_in_hashes_as_the_word_a_build_before_format_40_wrote() {
    vike_model::test_support::in_table(|| {
        use vike_model::Venue;
        use vike_model::accounts::account_keys::AccountRef;
        let engine = |venue: Venue, symbol: &str, key: AccountRef, stand_in: bool| {
            let mut e = Engine::new(
                Account::new(1.0, venue, None, BalanceMode::Delta),
                RiskGate::new(RiskLimits::default()),
                RecordingClient::default(),
                venue,
                symbol,
            );
            (e.route_key, e.stand_in) = (key, stand_in);
            e.snapshot_state()
        };
        let pinned = [
            // (engine, its route-key word before format 40, its hash then)
            (
                engine(Venue::User, "", AccountRef::sole_account_of(Venue::User), true),
                Some("no-account#stopped"),
                15_968_917_589_443_968_608,
            ),
            (
                engine(Venue::Sim, "BTCUSDT", AccountRef::sole_account_of(Venue::Sim), false),
                None,
                16_482_928_049_314_741_755,
            ),
            (
                engine(Venue::Sim, "BTCUSDT", sim_alt(), false),
                Some("sim#ALT"),
                3_416_279_566_417_048_487,
            ),
            (
                engine(Venue::Sim, "BTCUSDT", sim_alt(), true),
                Some("sim#ALT#stopped"),
                16_367_311_180_109_354_849,
            ),
            (
                engine(
                    Venue::Binance,
                    "BTCUSDT",
                    AccountRef::sole_account_of(Venue::Binance),
                    true,
                ),
                Some("binance#stopped"),
                17_962_699_033_865_023_300,
            ),
        ];
        for (e, word, hash) in &pinned {
            assert_eq!(e.route_word().as_deref(), *word);
            let one = std::slice::from_ref(e);
            assert_eq!(super::state_hash_before_commission_names(one), *hash, "{word:?}");
            assert_ne!(
                super::state_hash(one),
                *hash,
                "{word:?}: this build's words hash another value"
            );
        }
        let engines: Vec<_> = pinned.into_iter().map(|(e, ..)| e).collect();
        assert_eq!(super::state_hash_before_commission_names(&engines), 13_662_582_809_860_079_177);
    })
}

/// The no-account placeholder (`Venue::User`'s default account, a stand-in) hashes and reads back as the
/// `no-account#stopped` a build before format 40 wrote.
#[test]
fn the_no_account_placeholder_keeps_its_older_word() {
    vike_model::test_support::in_table(|| {
        use vike_model::accounts::account_keys::AccountRef;
        let placeholder = AccountRef::sole_account_of(vike_model::Venue::User);
        let mut snap = engine_with_state().snapshot_state();
        snap.venue = vike_model::Venue::User;
        (snap.route_key, snap.stand_in) = (Some(placeholder), true);
        assert_eq!(snap.route_word().as_deref(), Some("no-account#stopped"));
        let mut v = serde_json::to_value(&snap).unwrap();
        v.as_object_mut().unwrap().remove("stand_in");
        v["route_key"] = "no-account#stopped".into();
        assert_eq!(serde_json::from_value::<super::EngineSnapshot>(v).unwrap(), snap);
    })
}

/// `tier`: an engine nobody told its tier writes NO key (the seed says nothing, so its canonical
/// JSON is what it always was), a told one writes it - `paper` included, the case a boot restore
/// needs to tell a paper book from an old snapshot - and a tier set by plain assignment to
/// anything but `Paper` is a statement too.
#[test]
fn only_a_stated_tier_reaches_the_snapshot() {
    vike_model::test_support::in_table(|| {
        use vike_model::AccountTier;
        let unstated = engine_with_state().snapshot_state();
        assert_eq!(unstated.tier, None);
        assert!(!serde_json::to_string(&unstated).unwrap().contains("tier"));

        for tier in AccountTier::ALL {
            let mut e = engine_with_state();
            e.set_tier(tier);
            let snap = e.snapshot_state();
            assert_eq!(snap.tier, Some(tier), "a told {tier:?} engine says so");
            let json = serde_json::to_string(&snap).unwrap();
            assert!(json.ends_with(&format!(r#","tier":"{}"}}"#, tier.as_str())), "{json}");
        }

        let mut assigned = engine_with_state();
        assigned.tier = AccountTier::Live;
        assert_eq!(assigned.snapshot_state().tier, Some(AccountTier::Live));
    })
}

/// `stated_tier` is the statement the snapshot writes, and the seed is NOT one: a check that
/// relaxes for a simulated book (`vike-core`'s capability preflight) reads `Some(Paper)` only
/// from an engine the mount told, never from a real-client engine whose builder forgot `set_tier`.
#[test]
fn stated_tier_is_what_the_snapshot_says_and_the_paper_seed_is_not_a_statement() {
    vike_model::test_support::in_table(|| {
        use vike_model::AccountTier;
        let seeded = engine_with_state();
        assert_eq!(seeded.tier, AccountTier::Paper, "the seed");
        assert_eq!(seeded.stated_tier(), None, "…which nobody stated");
        for tier in AccountTier::ALL {
            let mut e = engine_with_state();
            e.set_tier(tier);
            assert_eq!(e.stated_tier(), Some(tier), "a told {tier:?} engine");
            assert_eq!(e.stated_tier(), e.snapshot_state().tier);
            let back = Engine::from_snapshot(&e.snapshot_state(), RecordingClient::default())
                .expect("the snapshot restores");
            assert_eq!(
                back.stated_tier(),
                Some(tier),
                "a replay core reads what the live engine read"
            );
        }
        let mut assigned = engine_with_state();
        assigned.tier = AccountTier::Live;
        assert_eq!(assigned.stated_tier(), Some(AccountTier::Live));
    })
}

/// The hash does not see the tier (`state_hash` clears it): the pinned hash above holds for a
/// `demo`/`live`/`paper` engine alike, and a hash this build records is the one a build that
/// predates the field recomputes.
#[test]
fn the_tier_is_not_in_the_state_hash() {
    vike_model::test_support::in_table(|| {
        use vike_model::AccountTier;
        let want = crate::engine_snapshot::state_hash(&[engine_with_state().snapshot_state()]);
        assert_eq!(want, 7_489_123_288_696_764_239, "the pinned hash of the unstated engine");
        for tier in AccountTier::ALL {
            let mut e = engine_with_state();
            e.set_tier(tier);
            assert_eq!(crate::engine_snapshot::state_hash(&[e.snapshot_state()]), want, "{tier:?}");
        }
    })
}

/// The id shape's inputs (decision 0270): an engine nobody told writes neither key, a told one writes
/// both and gets them back from `from_snapshot` (a replay core builds the live engine's plan), and the
/// hash sees neither (the pinned hash holds, so a build from before the fields recomputes it).
#[test]
fn the_order_client_id_inputs_ride_the_snapshot_and_stay_out_of_the_state_hash() {
    vike_model::test_support::in_table(|| {
        use vike_model::orders::client_id::OrderClientIdAccountCode;
        let untold = engine_with_state().snapshot_state();
        assert_eq!((untold.account_code, untold.broker_code_len), (None, None));
        let json = serde_json::to_string(&untold).unwrap();
        assert!(!json.contains("account_code") && !json.contains("broker_code_len"), "{json}");

        let mut e = engine_with_state();
        e.account_code = OrderClientIdAccountCode::of_id(7);
        e.broker_code_len = 8;
        let snap = e.snapshot_state();
        assert_eq!(snap.account_code, Some(OrderClientIdAccountCode::of_id(7)));
        assert_eq!(snap.broker_code_len, Some(8));
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.ends_with(r#","account_code":"07","broker_code_len":8}"#), "{json}");
        assert_eq!(
            crate::engine_snapshot::state_hash(std::slice::from_ref(&snap)),
            7_489_123_288_696_764_239,
            "the pinned hash of the untold engine"
        );
        let back = Engine::from_snapshot(&snap, RecordingClient::default())
            .expect("the snapshot restores");
        assert_eq!(
            (back.account_code, back.broker_code_len),
            (OrderClientIdAccountCode::of_id(7), 8)
        );
        assert_eq!(back.snapshot_state(), snap);
        let parsed: super::EngineSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, snap, "the keys read back");
    })
}

/// `from_snapshot` gives the tier back (a replay core re-snapshots what it was handed, so the
/// boot restore sees the journal's tier and not a seed), and a tier-less snapshot comes back
/// tier-less: UNKNOWN stays unknown through the replay core, which is what keeps the first restart
/// after the upgrade restoring as it always did.
#[test]
fn a_rebuilt_engine_re_snapshots_the_tier_it_was_given() {
    vike_model::test_support::in_table(|| {
        use vike_model::AccountTier;
        for tier in AccountTier::ALL {
            let mut e = engine_with_state();
            e.set_tier(tier);
            let snap = e.snapshot_state();
            let back = Engine::from_snapshot(&snap, RecordingClient::default())
                .expect("the snapshot restores");
            assert_eq!(back.tier, tier);
            assert_eq!(back.snapshot_state(), snap, "{tier:?}");
        }
        let old = engine_with_state().snapshot_state();
        assert_eq!(old.tier, None);
        let back =
            Engine::from_snapshot(&old, RecordingClient::default()).expect("the snapshot restores");
        assert_eq!(back.tier, AccountTier::Paper, "the seed");
        assert_eq!(back.snapshot_state().tier, None, "and it is still not a statement");
    })
}

/// Both directions of the compatibility the journal needs: a snapshot WITHOUT the key reads back
/// `None`, and one carrying the key AND a key this build has never heard of still parses (the
/// struct takes no `deny_unknown_fields`, which is what a build that predates `tier` relies on to
/// read a journal this one wrote).
#[test]
fn a_snapshot_reads_with_or_without_a_tier_and_with_keys_it_does_not_know() {
    vike_model::test_support::in_table(|| {
        let mut e = engine_with_state();
        e.set_tier(vike_model::AccountTier::Demo);
        let mut tree = serde_json::to_value(e.snapshot_state()).unwrap();
        tree.as_object_mut().unwrap().insert("a_future_field".into(), 1.into());
        let parsed: super::EngineSnapshot = serde_json::from_value(tree.clone()).unwrap();
        assert_eq!(parsed.tier, Some(vike_model::AccountTier::Demo));
        tree.as_object_mut().unwrap().remove("tier");
        let parsed: super::EngineSnapshot = serde_json::from_value(tree).unwrap();
        assert_eq!(parsed.tier, None, "an absent key is unknown");
    })
}

/// `restore_runtime_state` writes the folded account, the three dedup sets and the gate's
/// window onto a mount-built engine, and leaves its limits, route key, trading state and
/// configuration alone.
#[test]
fn restore_runtime_state_keeps_limits_client_and_route_key() {
    vike_model::test_support::in_table(|| {
        use crate::account::PositionEntry;
        let mut journaled = engine_with_state();
        journaled.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Both),
            PositionEntry { size: 3.0, average_price: 99.0, ..Default::default() },
        );
        journaled.account.realized_pnl = 12.5;
        journaled.account.commissions_paid = 0.25;
        journaled.seed_seen_trade_ids(["t-1".to_string()]);
        journaled.trading_state = vike_model::TradingState::Reducing;
        journaled.gate.set_throttle_times(vec![900, 950]);
        let snap = journaled.snapshot_state();

        let limits = RiskLimits { max_notional_per_order: Some(5.0), ..RiskLimits::default() };
        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(limits.clone()),
            RecordingClient::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        live.route_key = sim_alt();
        live.equity_seed = 777.0;
        live.restore_runtime_state(&snap);

        assert_eq!(
            live.position_size(vike_model::events::PositionSide::Both),
            3.0,
            "the position came back"
        );
        assert_eq!(live.account.realized_pnl, 12.5);
        assert_eq!(live.account.commissions_paid, 0.25);
        assert!(live.seen_trade_ids().any(|t| t == "t-1"), "with its dedup");
        assert_eq!(live.gate.throttle_times(), vec![900, 950], "the rate window came back");
        assert_eq!(*live.gate.limits, limits, "the settings' limits stay");
        assert_eq!(live.route_key, sim_alt(), "the engine keeps its own route key");
        assert_eq!(live.trading_state, vike_model::TradingState::Active, "the caller decides it");
        assert_eq!(live.equity_seed, 777.0, "configuration stays");
        assert!(live.registry.is_empty(), "no journaled order enters the registry at boot");
    })
}

/// The boot restore tells the client each restored position of its venue, at the gate's figure
/// (`ExecutionClient::on_position`), so a paper book's reduce-only law meets the position the engine
/// holds (decision 0237's amendment); another venue's position is not this client's.
#[test]
fn restore_runtime_state_tells_the_client_the_restored_positions() {
    vike_model::test_support::in_table(|| {
        use crate::account::PositionEntry;
        let mut journaled = engine_with_state();
        for (venue, symbol, size) in
            [(vike_model::Venue::Sim, "BTCUSDT", 3.0), (vike_model::Venue::Bybit, "ETHUSDT", 1.0)]
        {
            journaled.account.positions.insert(
                (vike_model::InstrumentKey::new(venue, symbol), PositionSide::Both),
                PositionEntry { size, average_price: 99.0, ..Default::default() },
            );
        }
        let snap = journaled.snapshot_state();

        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::default()),
            RecordingClient::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        live.restore_runtime_state(&snap);
        assert_eq!(live.client.positions, vec![("BTCUSDT".to_string(), 3.0)]);
    })
}

/// The boot restore tells the client the lot of every symbol a fill can land on (`ExecutionClient::on_lot`), not only
/// a position's: the mount's, each other one it accepts and each journaled order's, whose book the boot rests again and
/// may fill several times in its first bar.
#[test]
fn restore_runtime_state_tells_the_client_the_lot_of_every_symbol_a_fill_can_land_on() {
    vike_model::test_support::in_table(|| {
        let mut snap = engine_with_state().snapshot_state();
        snap.registry[0].1.request.symbol = "SOLUSDT".into();
        let limits = RiskLimits { lot_size: Some(0.1), ..RiskLimits::default() };
        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(limits),
            RecordingClient::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        assert_eq!(live.client.lots, vec![("BTCUSDT".to_string(), 0.1)], "stated at assembly");
        live.set_extra_symbols(vec![vike_marketdata::Symbol::new("ETHUSDT")]);
        live.client.lots.clear();
        live.restore_runtime_state(&snap);
        let lot = |symbol: &str| (symbol.to_string(), 0.1);
        assert_eq!(live.client.lots, vec![lot("BTCUSDT"), lot("ETHUSDT"), lot("SOLUSDT")]);
    })
}

/// The boot restore of a journaled `Authoritative` account onto a mount-built (`Delta`) engine
/// brings the mode with the absolute balance, so the engine's resolved equity is the wallet and
/// not the wallet plus the configured seed, and the next `Snapshot` states the mode it came from.
#[test]
fn restore_runtime_state_keeps_an_authoritative_balance_out_of_the_seed() {
    vike_model::test_support::in_table(|| {
        let mut journaled = engine_with_state();
        journaled.account.balance = 5_000.0;
        journaled.account.balance_mode = BalanceMode::Authoritative;
        let snap = journaled.snapshot_state();

        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::default()),
            RecordingClient::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        live.restore_runtime_state(&snap);

        let config = crate::price_board::PriceBoardConfig::default();
        assert_eq!(live.resolved_equity(1_000.0, &config), 5_000.0, "no seed on top of the wallet");
        assert_eq!(live.snapshot_state().account.balance_mode, BalanceMode::Authoritative);
    })
}

#[test]
fn hash_changes_when_state_changes() {
    vike_model::test_support::in_table(|| {
        let a = engine_with_state().snapshot_state();
        let mut b_engine = engine_with_state();
        b_engine.account.balance += 1.0;
        let b = b_engine.snapshot_state();
        assert_ne!(
            crate::engine_snapshot::state_hash(&[a]),
            crate::engine_snapshot::state_hash(&[b])
        );
    })
}

/// state_hash BYTE-IDENTITY for an all-CROSS account: a default (Cross/None) position
/// serializes with NEITHER margin key, so the determinism fence is unchanged on the default
/// path.
#[test]
fn cross_position_adds_no_margin_keys_to_the_hash_surface() {
    vike_model::test_support::in_table(|| {
        use crate::account::PositionEntry;
        let mut e = engine_with_state();
        e.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Both),
            PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
        );
        let snap = e.snapshot_state();
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("BTCUSDT"), "precondition: the cross position is in the snapshot");
        assert!(
            !json.contains("margin_mode") && !json.contains("isolated_margin"),
            "an all-cross account must not add either key to the canonical JSON (hash surface): {json}"
        );
    })
}

/// THE wire-identity pin for the interned fold keys: `EngineSnapshotAccount`'s `(Symbol, Symbol,
/// PositionSide)` / `(Symbol, Symbol)` / `Symbol` keys must render as the `String` keys did, because `state_hash` is FNV over these canonical JSON bytes and is compared ACROSS
/// BINARY VERSIONS by `vike_core::replay` — a key that rendered differently would fail the
/// determinism fence on a perfectly valid journal.
///
/// This asserts the EXACT rendered JSON fragments rather than "it round-trips": a round-trip
/// would still pass if `Symbol` had picked up a newtype/struct representation.
#[test]
fn account_snapshot_key_wire_is_byte_identical() {
    vike_model::test_support::in_table(|| {
        use crate::account::PositionEntry;
        let mut e = engine_with_state();
        e.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Long),
            PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
        );
        e.account.set_mark_from(
            vike_model::Venue::Sim,
            "BTCUSDT",
            105.0,
            crate::MarkSource::VenueMark,
            1_000,
        );
        e.account
            .commissions_by_asset
            .insert(vike_model::Asset::from_word("BNB").expect("an asset"), 0.5);
        let json = serde_json::to_string(&e.snapshot_state()).unwrap();

        // A position key is THREE bare JSON strings, in the same order and the same spelling the
        // `(String, String, String)` key produced — `PositionSide::Long` renders "LONG".
        assert!(
            json.contains(r#"[["sim","BTCUSDT","LONG"],{"size":2.0,"average_price":100.0}]"#),
            "position key must render as three plain JSON strings: {json}"
        );
        // A mark key is TWO bare strings, and the per-asset commission key one.
        assert!(json.contains(r#"[["sim","BTCUSDT"],105.0]"#), "mark key wire changed: {json}");
        assert!(json.contains(r#"["BNB",0.5]"#), "fee-asset key wire changed: {json}");
        // Nothing interned may leak a wrapper representation.
        assert!(!json.contains("Symbol") && !json.contains("PositionSide"), "{json}");

        // …and the whole DTO still round-trips into the same value.
        let back: super::EngineSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, e.snapshot_state());
    })
}

/// A mark key's venue is TYPED (format 41's step, C9's find): a word reads as its venue, the EMPTY word a journal from
/// before the engine's venue was typed may hold as `Venue::User` (as the engine's own venue reads it), and a word off
/// the roster refuses the snapshot, naming it.
#[test]
fn a_mark_keys_venue_word_reads_as_its_venue() {
    vike_model::test_support::in_table(|| {
        let json = serde_json::to_string(&engine_with_state().snapshot_state()).unwrap();
        let with_mark = |word: &str| {
            let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
            v["account"]["marks"] = serde_json::json!([[[word, "BTCUSDT"], 105.0]]);
            serde_json::from_value::<super::EngineSnapshot>(v)
        };
        for (word, venue) in [("sim", vike_model::Venue::Sim), ("", vike_model::Venue::User)] {
            let snap = with_mark(word).expect("a mark this build reads");
            assert_eq!(snap.account.marks, [((venue, "BTCUSDT".into()), 105.0)], "{word:?}");
        }
        let refused = with_mark("nosuchvenue").expect_err("a venue off the roster");
        assert!(refused.to_string().contains("nosuchvenue"), "{refused}");
    })
}

/// A position key's venue is TYPED the same way (format 41's step): the bytes its word wrote, the EMPTY word read as
/// `Venue::User`, and a word off the roster refusing the snapshot, naming it.
#[test]
fn a_position_keys_venue_word_reads_as_its_venue() {
    vike_model::test_support::in_table(|| {
        let json = serde_json::to_string(&engine_with_state().snapshot_state()).unwrap();
        let entry =
            crate::account::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() };
        let with_position = |word: &str| {
            let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
            v["account"]["positions"] =
                serde_json::json!([[[word, "BTCUSDT", PositionSide::Long], entry]]);
            serde_json::from_value::<super::EngineSnapshot>(v)
        };
        for (word, venue) in [("sim", vike_model::Venue::Sim), ("", vike_model::Venue::User)] {
            let snap = with_position(word).expect("a position this build reads");
            let want = [((venue, "BTCUSDT".into(), PositionSide::Long), entry)];
            assert_eq!(snap.account.positions, want, "{word:?}");
        }
        let written =
            serde_json::to_value(&with_position("sim").unwrap().account.positions).unwrap();
        assert_eq!(written[0][0][0], "sim", "the typed key writes the word it read");
        let refused = with_position("nosuchvenue").expect_err("a venue off the roster");
        assert!(refused.to_string().contains("nosuchvenue"), "{refused}");
    })
}

/// The `PositionSide` key element is a CLOSED SET, so a venue label outside
/// `{BOTH,LONG,SHORT}` folds to `Both` instead of minting a fourth, permanently-orphaned key.
/// Every live producer hands the key a typed `PositionSide` (`account.rs`'s module doc), so
/// this pins only the string door a label can still take (`PositionSide::from_word_or_both`): an
/// unknown word folds to `Both`, never a fourth key. A venue word is mapped by its bridge,
/// never through here.
#[test]
fn an_unrecognized_side_label_folds_to_both_not_a_fourth_key() {
    let key: crate::account::PositionKey = (
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        PositionSide::from_word_or_both("long"),
    );
    assert_eq!(key.1, PositionSide::Both);
    for (label, want) in
        [("BOTH", PositionSide::Both), ("LONG", PositionSide::Long), ("SHORT", PositionSide::Short)]
    {
        assert_eq!(PositionSide::from_word_or_both(label), want, "{label}");
        assert_eq!(want.to_string(), label, "{label} must render back unchanged");
    }
}

/// An ISOLATED position survives the full `EngineSnapshot` serde round-trip carrying its mode
/// AND its allocated wallet. (Also exercises the `#[serde(default)]` compat: the surrounding cross positions have no
/// keys, the isolated one does, and both deserialize.)
#[test]
fn isolated_position_round_trips_through_engine_snapshot() {
    vike_model::test_support::in_table(|| {
        use crate::account::PositionEntry;
        use vike_model::MarginMode;
        let mut e = engine_with_state();
        e.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT"), PositionSide::Both),
            PositionEntry {
                size: 3.0,
                average_price: 50.0,
                margin_mode: MarginMode::Isolated,
                isolated_margin: Some(75.0),
            },
        );
        let snap = e.snapshot_state();
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains(r#""margin_mode":"Isolated""#), "{json}");
        let back: super::EngineSnapshot = serde_json::from_str(&json).unwrap();
        let (_, pos) = back.account.positions.iter().find(|((_, s, _), _)| s == "ETHUSDT").unwrap();
        assert_eq!(pos.margin_mode, MarginMode::Isolated);
        assert_eq!(pos.isolated_margin, Some(75.0));
        // and the pinned all-cross hash from the sibling test is unaffected by this isolated pos
        // living in a DIFFERENT snapshot — restore is exact.
        let restored = Engine::from_snapshot(&back, RecordingClient::default())
            .expect("the snapshot restores");
        assert_eq!(back, restored.snapshot_state());
    })
}

/// `from_snapshot` PriceBoard re-seed (self-consistency): `PriceBoard` sits OUTSIDE
/// `EngineSnapshot`, so a journal restore rebuilds `Account.marks` but would leave the read-side
/// board EMPTY — and `resolved_position_price` (the price the resolver-routed gate now reads)
/// would return `Missing`/0.0 for a symbol whose restored mark is actually fresh, the two mark
/// stores disagreeing until the next tick. Assert the board answers the restored mark BEFORE any
/// tick, matching `Account.marks`.
#[test]
fn from_snapshot_reseeds_price_board_from_restored_marks() {
    vike_model::test_support::in_table(|| {
        use crate::account::PositionEntry;
        use crate::price_board::PriceBoardConfig;
        let mut e = engine_with_state();
        // A real open position plus a fresh venue mark in Account.marks.
        e.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Both),
            PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
        );
        e.account.set_mark_from(
            vike_model::Venue::Sim,
            "BTCUSDT",
            105.0,
            crate::MarkSource::VenueMark,
            1_000,
        );
        let snap = e.snapshot_state();
        assert!(
            snap.account
                .marks
                .iter()
                .any(|((v, s), m)| *v == vike_model::Venue::Sim && s == "BTCUSDT" && *m == 105.0),
            "precondition: the mark rode into the snapshot"
        );

        let restored = Engine::from_snapshot(&snap, RecordingClient::default())
            .expect("the snapshot restores");
        let pos = restored.position_size(vike_model::events::PositionSide::Both);
        assert_eq!(pos, 2.0, "precondition: the position restored");
        // BEFORE any tick: the resolver must return the restored mark, not Missing/0.0.
        assert_eq!(
            restored.resolved_position_price(
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
                pos,
                &PriceBoardConfig::default()
            ),
            Some(105.0),
            "PriceBoard must be re-seeded from Account.marks on restore"
        );
        // and the account side agrees — the two mark stores are consistent post-restore.
        assert_eq!(
            restored
                .account
                .mark_of(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT")),
            Some(105.0)
        );
    })
}

/// Every key [`super::COMMISSION_KEYS_BEFORE_FORMAT_50`] renames is one an engine snapshot writes (a coin ledger's
/// `commissions_paid`, an account's three once a correction booked), so the hash in the old words differs exactly
/// where a build before journal format 50 spelled the keys otherwise.
#[test]
fn the_keys_hashed_in_their_old_words_are_the_ones_an_engine_writes() {
    vike_model::test_support::in_table(|| {
        let mut snap = engine_with_state().snapshot_state();
        snap.account.commission_corrected = vec![("t1".into(), 0.5, "USDT".into(), 0.5)];
        let json = serde_json::to_string(&snap).unwrap();
        for (before, now) in super::COMMISSION_KEYS_BEFORE_FORMAT_50 {
            assert!(json.contains(&format!("\"{now}\":")), "{now}: {json}");
            assert!(!json.contains(&format!("\"{before}\":")), "{before}: {json}");
        }
        let one = std::slice::from_ref(&snap);
        assert_ne!(super::state_hash(one), super::state_hash_before_commission_names(one));
    })
}
