//! An operator's stop or limit across a restart: filed, adopted, released and forgotten.

use super::*;
use vike_order_sessions::OrderSessions;

/// The notes a pass said of operator's orders it did NOT adopt (on a paper engine, or by a client that lists no
/// trigger orders).
fn not_adopted(core: &Core) -> Vec<vike_errors::ErrorCode> {
    let ids = [NoteCoreRestoreId::OperatorOrdersOnPaper, NoteCoreRestoreId::OperatorOrdersUnlisted];
    said_notes(core, &ids.map(NoteCoreRestoreId::word))
}

/// Whether any line of the ring names `name`: a line still in words, or a restore note whose order sample lists it.
fn named_on_the_ring(core: &Core, name: &str) -> bool {
    let samples = [NoteCoreRestoreSampleId::Listed, NoteCoreRestoreSampleId::ListedMore]
        .map(|id| word_id(id.word()));
    let lists = |code: &vike_errors::ErrorCode| {
        code.params().iter().any(|p| match p {
            vike_errors::ParamValue::Error(e) => {
                let sample = e.written();
                samples.contains(&sample.id)
                    && crate::runtime::test_support::listed(&sample, "names")
                        .iter()
                        .any(|n| n == name)
            }
            _ => false,
        })
    };
    core.hot.recent.iter().any(|l| l.contains(name))
        || said_notes(core, &NoteCoreRestoreId::WORDS).iter().any(lists)
}

/// Whether the boot said ONE operator's order waits for the first pass (`RESTORE OPERATOR ORDERS: 1 ..`).
fn waiting_one(core: &Core) -> bool {
    said_note(core, NoteCoreRestoreId::OperatorOrdersWait.word())
        .iter()
        .any(|code| param(code, "count") == "1")
}
use vike_model::accounts::account_keys::AccountLabel;

/// **The restart cycle of an operator's stop** (the node restarts and every resting order stays at
/// the venue). The operator's reduce-only stop (no mount minted it) comes back from the journal
/// under the reserved pseudo mount, the pass adopts it silently with the `reduce_only` flag and the
/// trigger price the journal knows (a venue report carries neither), it raises no `UnknownOrder`,
/// and it LEAVES the pending table at its adoption, so a settled book keeps the cheap early return
/// of `restore_orders_at_pass` (the pseudo mount is no permanent tenant).
#[test]
fn an_operators_stop_is_adopted_with_its_terms_and_leaves_the_pending_table() {
    let dir = Scratch::reserved("vco-restore-protective-stop");
    let mut config = open(config_on(&dir, Vec::new()));
    config.journal_orders = vec![stop_candidate("op-stop", MountId::PROTECTIVE_STOP.name())];
    let mut core = assembled(config);
    core.hot.engine.tier = vike_model::AccountTier::Demo;
    assert!(!core.restored_has("op-stop"), "no mount owns it");
    assert!(
        core.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP),
        "it waits under the pseudo mount, for a pass to adopt it silently"
    );
    let held = [NoteCoreRestoreId::OwnersHeld.word(), NoteCoreRestoreId::OwnersHeldLedger.word()];
    assert!(
        waiting_one(&core) && said_notes(&core, &held).is_empty(),
        "the boot says what waits for what, not that a mount is missing: {:?}",
        core.cold.recent_notes
    );

    run_claiming_trigger_orders(&mut core, vec![stop_report("op-stop")], Vec::new());

    let adopted = core.hot.engine.registry.get(&key("op-stop")).expect("adopted");
    assert!(adopted.request.reduce_only, "still a reduce-only stop");
    assert_eq!(adopted.request.trigger_price, Some(90.0), "with its level");
    assert_eq!(adopted.request.order_type, vike_model::OrderType::Stop);
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
    assert!(
        core.cold.reconcile_alerts.is_empty(),
        "adopted before the diff, so no UnknownOrder is held"
    );
    assert!(
        !core.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP),
        "the adopted stop left the pending table: {:?}",
        core.cold.pending_owners.keys().map(MountId::name).collect::<Vec<_>>()
    );
    assert!(
        core.hot.engine.registry.contains_key(&key("op-stop")),
        "and it is a known local order"
    );
}

/// **An operator's stop is adopted on a `demo` or `live` book of an open venue, and nowhere else**
/// (decision 0192 verdict 6; `live` by the owner's "yes" of 2026-11-01). A paper book, a book that
/// states no tier, and a venue whose order restore is closed (it will never run the pass that would
/// adopt it) file nothing (not in the pending table, not in the ownership file), and ONE WARN note
/// says so, instead of the boot promising an adoption nobody will make.
#[test]
fn an_operators_stop_is_filed_on_a_demo_or_live_book_of_an_open_venue_only() {
    use vike_model::AccountTier::{Demo, Live, Paper};
    for (why, tier, gate_open, filed) in [
        ("demo, gate open", Some(Demo), true, true),
        ("live, gate open (the owner's yes, 2026-11-01)", Some(Live), true, true),
        ("live, but the venue's restore gate is closed", Some(Live), false, false),
        ("paper", Some(Paper), true, false),
        ("no tier stated", None, true, false),
        ("demo, but the venue's restore gate is closed", Some(Demo), false, false),
    ] {
        let dir = Scratch::reserved("vco-restore-operator-stop-filing");
        let mut config = config_on(&dir, Vec::new());
        let gate: fn(vike_model::Venue) -> bool = if gate_open { |_| true } else { |_| false };
        config.restore_venue_gate = gate;
        config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
            tier,
            ..stop_candidate("op-stop", MountId::PROTECTIVE_STOP.name())
        }];
        let core = assembled(config);
        let waiting = core.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP);
        assert_eq!(waiting, filed, "{why}: recent {:?}", core.hot.recent);
        let declined = said_note(&core, NoteCoreRestoreId::OperatorOrdersDeclined.word());
        assert_eq!(
            declined.iter().any(|code| param(code, "count") == "1"),
            !filed,
            "{why}: one note when declined: {declined:?}"
        );
        let off = !said_note(&core, NoteCoreRestoreId::OrderRestoreOff.word()).is_empty();
        assert!(
            !(off && waiting_one(&core)),
            "{why}: never two contradicting notes about one venue: {:?}",
            core.cold.recent_notes
        );
        drop(core);
        let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap_or_default();
        assert_eq!(text.contains("op-stop"), filed, "{why}: the ownership file: {text}");
    }
}

/// **…and the pass asks for the client's claim.** A client that does not list trigger orders can
/// neither prove an operator's stop still rests nor be trusted to find it again, so on a `demo`
/// engine too the entry is released with one note and nothing is adopted, even when the report
/// happens to list the stop.
#[test]
fn an_operators_stop_is_released_when_the_client_lists_no_trigger_orders() {
    let dir = Scratch::reserved("vco-restore-operator-stop-no-claim");
    let mut config = open(config_on(&dir, Vec::new()));
    config.journal_orders = vec![stop_candidate("op-stop", MountId::PROTECTIVE_STOP.name())];
    let mut core = assembled(config);
    core.hot.engine.tier = vike_model::AccountTier::Demo;
    assert!(core.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP));

    run(&mut core, vec![stop_report("op-stop")], Vec::new());

    assert!(
        !core.hot.engine.registry.contains_key(&key("op-stop")),
        "not adopted without the claim"
    );
    let unlisted = said_note(&core, NoteCoreRestoreId::OperatorOrdersUnlisted.word());
    assert!(!unlisted.is_empty(), "recent {:?}", core.cold.recent_notes);
    assert!(
        core.cold.pending_owners.is_empty() && core.cold.restored_orders.is_empty(),
        "released from memory: {:?}",
        *core.cold.pending_owners
    );
}

/// **…and a modify of that stop the restart cut places NOTHING when the pass releases it**: the release is no verdict
/// on the stop, which the report even lists as resting, so its end is unconfirmed: its cancel was sent again at the
/// first boundary, and no replacement goes out beside a stop that may still rest.
#[test]
fn a_resumed_modify_of_a_released_operators_stop_places_nothing() {
    let dir = Scratch::reserved("vco-restore-operator-stop-modify");
    let mut config = open(config_on(&dir, Vec::new()));
    config.journal_orders = vec![stop_candidate("op-stop", MountId::PROTECTIVE_STOP.name())];
    let mut core = assembled(config);
    core.hot.engine.tier = vike_model::AccountTier::Demo;
    let route_key = core.hot.engine.route_key;
    core.restore_modifies(vec![vike_journal::JournalSnapshotOrderModify {
        route_key,
        mount_id: None,
        root: key("op-stop"),
        old: key("op-stop"),
        request: vike_model::OrderRequest {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            order_type: vike_model::OrderType::Stop,
            trigger_price: Some(85.0),
            reduce_only: true,
            ..Default::default()
        },
        since_ms: NOW,
        filled_at_plan: 0.0,
    }]);
    core.drive_modifies(NOW);
    assert_eq!(core.cold.modifies.len(), 1, "the restore still owes its verdict");
    assert_eq!(core.hot.engine.client.cancels.len(), 1, "its cancel goes out again");

    run(&mut core, vec![stop_report("op-stop")], Vec::new());
    assert!(core.cold.pending_owners.is_empty(), "premise: released");
    core.drive_modifies(NOW + 1);

    assert!(core.cold.modifies.is_empty(), "ended: nothing can prove the stop's end");
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "nothing placed beside it: {:?}",
        core.hot.recent
    );
}

/// **An operator's resting LIMIT is adopted as ours, on a `demo` and on a `live` book** (the control
/// door's order, the CI box 2026-11-01: four of them came back from a clean restart as held `UnknownOrder`
/// rows; `live` by the owner's "yes" of the same day). Its candidate waits under the pseudo mount,
/// and the pass adopts it with the order client id, venue id, size and filled size the venue reports and the
/// price the journal knows, holds nothing for it, and remembers it as an operator's (its end forgets
/// its line). The trigger claim is not asked: every client lists a limit, so `run`'s client, which
/// claims nothing, adopts it.
#[test]
fn an_operators_limit_is_adopted_with_its_terms_on_a_demo_or_live_engine_and_holds_no_unknown_order()
 {
    for tier in [vike_model::AccountTier::Demo, vike_model::AccountTier::Live] {
        let dir = Scratch::reserved(&format!("vco-restore-operator-limit-{}", tier.as_str()));
        let mut config = open(config_on(&dir, Vec::new()));
        config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
            price: Some(101.5),
            reduce_only: false,
            trigger_price: None,
            order_type: Some(vike_model::OrderType::Limit),
            tier: Some(tier),
            ..stop_candidate("op-limit", MountId::PROTECTIVE_STOP.name())
        }];
        let mut core = assembled(config);
        core.hot.engine.tier = tier;
        assert!(core.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP));

        let listed = OrderStatusReport {
            filled_qty: 0.25,
            ..report(&oid("op-limit"), OrderStatus::PartiallyFilled)
        };
        run(&mut core, vec![listed], Vec::new());

        let adopted = core.hot.engine.registry.get(&key("op-limit"));
        let adopted = adopted.unwrap_or_else(|| panic!("{tier:?}: adopted as ours"));
        assert_eq!(adopted.request.price, Some(101.5), "{tier:?}: the journal's price");
        assert_eq!(adopted.request.order_type, vike_model::OrderType::Limit);
        assert_eq!((adopted.request.qty, adopted.filled_qty), (1.0, 0.25), "the venue's sizes");
        assert_eq!(adopted.venue_order_id.as_ref().map(|v| v.as_str()), Some("v-op-limit"));
        assert_eq!(adopted.status, OrderStatus::PartiallyFilled);
        let held: Vec<_> = core.cold.reconcile_alerts.values().map(|a| a.kind).collect();
        assert!(held.is_empty(), "{tier:?}: no UnknownOrder: {held:?}");
        assert!(
            (core.key_lookup("op-limit").and_then(|k| core.cold.restored_orders.get(k)))
                .is_some_and(
                    |(_, s)| *s == crate::runtime::cold::restore::OrderStageRestore::Adopted
                ),
            "{tier:?}: remembered as an operator's"
        );
        assert!(
            !core.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP),
            "{tier:?}: left pending"
        );
    }
}

/// **The pass asks the tier again.** The ownership file outlives a tier change, so a pending
/// pseudo-mount entry whose engine is now a `paper` book is released at the pass with one note, even
/// on a client that claims trigger orders, and the venue's listing of the stop adopts nothing (it
/// stays an `UnknownOrder`).
#[test]
fn an_operators_stop_on_a_paper_engine_is_released_at_the_pass_not_adopted() {
    let dir = Scratch::reserved("vco-restore-operator-stop-paper");
    let mut first = open(config_on(&dir, Vec::new()));
    first.journal_orders = vec![stop_candidate("op-stop", MountId::PROTECTIVE_STOP.name())];
    drop(assembled(first)); // boot 1 files the pseudo entry in the ownership file
    let mut core = assembled(open(config_on(&dir, Vec::new())));
    assert!(
        core.cold.pending_owners.contains_key(MountId::PROTECTIVE_STOP),
        "precondition: the file's pseudo entry waits: {:?}",
        core.hot.recent
    );
    core.hot.engine.tier = vike_model::AccountTier::Paper;

    run_claiming_trigger_orders(&mut core, vec![stop_report("op-stop")], Vec::new());
    // The pass after it, which holds the stop's `UnknownOrder` (its second pass in a row).
    run_claiming_trigger_orders(&mut core, vec![stop_report("op-stop")], Vec::new());

    assert!(
        !core.hot.engine.registry.contains_key(&key("op-stop")),
        "not adopted on a paper engine"
    );
    assert!(!not_adopted(&core).is_empty(), "recent {:?}", core.cold.recent_notes);
    let on_paper = said_note(&core, NoteCoreRestoreId::OperatorOrdersOnPaper.word());
    assert!(!on_paper.is_empty(), "for the tier: {:?}", core.cold.recent_notes);
    assert!(
        core.cold.pending_owners.is_empty() && core.cold.restored_orders.is_empty(),
        "released from memory: {:?}",
        *core.cold.pending_owners
    );
    assert_eq!(
        core.cold.reconcile_alerts.values().map(|a| a.kind).collect::<Vec<_>>(),
        vec![vike_model::ReconcileDivergenceKind::UnknownOrder],
        "the stop stays what it was: an order the engine does not hold"
    );
}

/// A `bybit`/`BTCUSDT` account engine routed as `route_key` (`bybit#DEMO`, `bybit#LIVE`: how the node
/// mounts a labelled account), told it runs at `tier`.
fn bybit_account(
    route_key: &str,
    tier: vike_model::AccountTier,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(Venue::Bybit, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    e.route_key = vike_execution::testing::account_key(route_key);
    e.set_tier(tier);
    e
}

/// The journal's candidate for the operator's `Stop` `order_client_id` on bybit account `label`, recorded while
/// that account ran at `tier`.
fn bybit_stop_candidate(
    order_client_id: &str,
    label: &str,
    tier: vike_model::AccountTier,
) -> crate::replay::OrderOwnerCandidate {
    crate::replay::OrderOwnerCandidate {
        venue: Some(vike_model::Venue::Bybit),
        account: Some(AccountLabel::parse(label).expect("a label")),
        order_type: Some(vike_model::OrderType::Stop),
        tier: Some(tier),
        ..stop_candidate(order_client_id, MountId::PROTECTIVE_STOP.name())
    }
}

/// One pass of bybit account `label`'s reconcile client, which lists `listed` and CLAIMS to list
/// trigger orders (`ReconcileClientBybit::lists_trigger_orders`, stamped on the pass by the manager).
fn bybit_pass(core: &mut Core, label: &str, listed: Vec<OrderStatusReport>) {
    core.reconcile_reports(ReconcileReports {
        lists_trigger_orders: true,
        ..pass_for("bybit", Some(&format!("bybit#{label}")), listed, Vec::new())
    });
    core.dispatch_applied_fills();
}

/// The row `order/realtime` gives a resting operator stop, as bybit's parser reads it
/// (`crates/bridges/bybit/tests/offline/claim_prereqs.rs`): a live SELL `Stop` carrying the order client id.
fn bybit_stop_report(order_client_id: &str) -> OrderStatusReport {
    OrderStatusReport { venue: vike_model::Venue::Bybit, ..stop_report(order_client_id) }
}

/// **0192's rule on a bybit book that has a DEMO and a LIVE account side by side** (the shape the CI box
/// runs; the claim is the client's, so it holds for both): an operator's stop whose report lists it is
/// ADOPTED into its own account's engine and no other, on `bybit#DEMO` and, since the owner's "yes" of
/// 2026-11-01, on `bybit#LIVE` too: a candidate recorded at `live` is filed at boot like one recorded at
/// `demo`, and one filed while the account still ran at `demo` (the ownership file outlives a tier
/// change) is adopted by the LIVE pass. Nothing is held for any of them.
#[test]
fn a_bybit_operators_stop_is_adopted_on_the_demo_and_on_the_live_account() {
    use vike_model::AccountTier::{Demo, Live};
    let dir = Scratch::reserved("vco-restore-bybit-operator-stops");

    // boot 1: the journal names three operator stops
    let mut first = open(config_on(&dir, Vec::new()));
    first.journal_orders = vec![
        bybit_stop_candidate("demo-stop", "DEMO", Demo),
        bybit_stop_candidate("live-stop", "LIVE", Demo),
        bybit_stop_candidate("born-live-stop", "LIVE", Live),
    ];
    let boot1 = core_of(
        bybit_account("bybit#DEMO", Demo),
        vec![(1_000.0, bybit_account("bybit#LIVE", Demo))],
        first,
    );
    let declined = said_note(&boot1, NoteCoreRestoreId::OperatorOrdersDeclined.word());
    assert!(declined.is_empty(), "a stop recorded at live is filed too: {declined:?}");
    drop(boot1);

    // boot 2: the file is the memory; the LIVE account now runs at its own tier
    let mut core = core_of(
        bybit_account("bybit#DEMO", Demo),
        vec![(1_000.0, bybit_account("bybit#LIVE", Live))],
        open(config_on(&dir, Vec::new())),
    );

    bybit_pass(&mut core, "DEMO", vec![bybit_stop_report("demo-stop")]);
    assert!(
        core.hot.engine.registry.contains_key(&key("demo-stop")),
        "adopted on the DEMO account"
    );
    assert!(core.hot.extra_engines[0].1.registry.is_empty(), "and not into the LIVE engine");
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
    assert!(
        core.cold.reconcile_alerts.is_empty(),
        "adopted before the diff, so no UnknownOrder is held"
    );

    let live_listed = vec![bybit_stop_report("live-stop"), bybit_stop_report("born-live-stop")];
    bybit_pass(&mut core, "LIVE", live_listed);
    for order_client_id in ["live-stop", "born-live-stop"] {
        assert!(
            core.hot.extra_engines[0].1.registry.contains_key(&key(order_client_id)),
            "{order_client_id}: adopted on LIVE"
        );
        assert!(
            !core.hot.engine.registry.contains_key(&key(order_client_id)),
            "{order_client_id}: and not into the DEMO engine"
        );
    }
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 3);
    assert!(not_adopted(&core).is_empty(), "recent {:?}", not_adopted(&core));
    assert!(core.cold.reconcile_alerts.is_empty(), "nothing held on either account");
    assert!(core.hot.engine.registry.contains_key(&key("demo-stop")), "the DEMO stop is untouched");

    let mut filed = file_order_client_ids(core, &dir);
    filed.sort();
    assert_eq!(filed, ["born-live-stop", "demo-stop", "live-stop"], "all three were filed");
}

/// A stop of ANOTHER venue and account (`binance#PERP`) filed beside `op-stop`: an engine this
/// pass-and-event never serves, so nothing about `op-stop` may touch its entry.
fn other_route_stop(order_client_id: &str) -> crate::replay::OrderOwnerCandidate {
    crate::replay::OrderOwnerCandidate {
        venue: Some(vike_model::Venue::Binance),
        account: Some(AccountLabel::parse("PERP").expect("a label")),
        ..stop_candidate(order_client_id, MountId::PROTECTIVE_STOP.name())
    }
}

/// Boot 1 files the operator's stop `op-stop` (and `other-key`, see [`other_route_stop`]) in the
/// ownership file; boot 2 adopts `op-stop` at its first pass and is returned.
///
/// ⚠ The engine has NO mount, as in production, where the engine that holds an operator's stop is
/// usually one nobody mounted a strategy on: `assembled` arms the fill capture "as `spawn_core_multi`
/// does for a core with mounts", and that is exactly what hid the defect (an engine with the capture
/// off buffers no lifecycle event), so it is turned off again here.
fn adopted_operators_stop(dir: &Scratch) -> Core {
    let mut first = open(config_on(dir, Vec::new()));
    first.journal_orders = vec![
        stop_candidate("op-stop", MountId::PROTECTIVE_STOP.name()),
        other_route_stop("other-key"),
    ];
    drop(assembled(first)); // boot 1 files both pseudo entries in the ownership file
    let mut core = assembled(open(config_on(dir, Vec::new())));
    core.hot.engine.collect_applied_fills = false;
    core.hot.engine.tier = vike_model::AccountTier::Demo;
    run_claiming_trigger_orders(&mut core, vec![stop_report("op-stop")], Vec::new());
    assert!(core.hot.engine.registry.contains_key(&key("op-stop")), "precondition: adopted");
    assert!(
        (core.key_lookup("op-stop").and_then(|k| core.cold.restored_orders.get(k)))
            .is_some_and(|(_, s)| *s == crate::runtime::cold::restore::OrderStageRestore::Adopted),
        "and remembered as an operator's"
    );
    core
}

/// The order client ids the ownership file would hand a NEW boot, after `core` is gone.
fn file_order_client_ids(core: Core, dir: &Scratch) -> Vec<OrderClientId> {
    drop(core);
    vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(dir)
        .start(NOW, &vike_order_sessions::test_support::face())
        .order_client_ids
        .into_iter()
        .map(|(_, o)| o.order_client_id)
        .collect()
}

/// The venue event that ends `order_client_id` the way `how` says.
fn order_ends(how: &str, order_client_id: &str) -> Event {
    use vike_model::events::{CancelCause, OrderCanceled, OrderExpired};
    match how {
        "canceled" => Event::OrderCanceled(OrderCanceled {
            order_client_id: key(order_client_id),
            timestamp: 9,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }),
        "expired" => Event::OrderExpired(OrderExpired {
            order_client_id: key(order_client_id),
            timestamp: 9,
        }),
        "filled" => Event::OrderFilled(OrderFilled {
            order_client_id: key(order_client_id),
            fill: vike_model::events::FillEvent {
                side: -1,
                ..fill_event(order_client_id, "t-stop", 1.0, 90.0)
            },
            timestamp: 9,
        }),
        other => unreachable!("no such ending: {other}"),
    }
}

/// **The end of an adopted operator's stop forgets its line in the ownership file.** No mount owns
/// the stop, so `order_client_id_mount`'s terminal prune never sees it; without this the line sat in the file
/// until its time-to-live and was restored (and noted) at every boot. A cancel, an expiry and a FILL
/// all end it (a fill has no lifecycle event at all), on an engine with no mount (see
/// [`adopted_operators_stop`]: the first version of this test armed the capture and passed while the
/// real engine never buffered the event). The entry of the other route stays, and the control, where
/// nothing ends the stop, keeps both lines.
#[test]
fn an_adopted_operators_stop_is_forgotten_in_the_file_when_its_order_ends() {
    let file_after = |end: Option<&str>| -> Vec<OrderClientId> {
        let dir = Scratch::reserved(&format!(
            "vco-restore-operator-stop-forget-{}",
            end.unwrap_or("none")
        ));
        let mut core = adopted_operators_stop(&dir);
        if let Some(how) = end {
            core.dispatch(Ingest::Event(order_ends(how, "op-stop")));
            assert!(
                core.hot.engine.registry[&key("op-stop")].status.is_terminal(),
                "{how}: precondition, the engine folded the event"
            );
            assert!(
                core.rare & RARE_OPERATOR_STOPS == 0,
                "{how}: the ended stop is no longer remembered"
            );
        }
        file_order_client_ids(core, &dir)
    };
    assert_eq!(file_after(None), ["op-stop", "other-key"], "control: nothing forgot it");
    for how in ["canceled", "expired", "filled"] {
        assert_eq!(
            file_after(Some(how)),
            ["other-key"],
            "{how}: its line goes, the other route's stays"
        );
    }
}

/// `stage_adopted` — **`OrderStageRestore::Adopted`: an operator's stop a pass lists, on a demo engine whose client lists
/// trigger orders, is adopted and lives on under its line** (bit 16), no mount owning it to hear it; the venue's cancel
/// ends it, the file forgets its line, and the entry and bit 16 go.
#[test]
fn stage_adopted() {
    let dir = Scratch::reserved("vco-restore-stage-adopted");
    let mut core = adopted_operators_stop(&dir);
    assert_ne!(core.rare & RARE_OPERATOR_STOPS, 0, "bit 16 while it lives");
    assert!(core.hot.mounts.is_empty(), "no mount to hear it");
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);

    core.dispatch(Ingest::Event(order_ends("canceled", "op-stop")));

    let entry = core.key_lookup("op-stop").and_then(|k| core.cold.restored_orders.get(k));
    assert!(entry.is_none(), "the entry goes: {entry:?}");
    assert_eq!(core.rare & RARE_OPERATOR_STOPS, 0, "bit 16 clears");
    assert_eq!(file_order_client_ids(core, &dir), ["other-key"], "the file forgets its line");
}

/// **The next boot says nothing of a stop that ended.** The stale line is the whole symptom: the
/// boot noted `RESTORE OPERATOR ORDERS` and the pass noted `UNPROVEN` or `NOT adopted` for it at
/// every start. After the end only the entry of the other route is noted.
#[test]
fn the_next_boot_says_nothing_of_an_operators_stop_that_ended() {
    let dir = Scratch::reserved("vco-restore-operator-stop-next-boot");
    let mut core = adopted_operators_stop(&dir);
    core.dispatch(Ingest::Event(order_ends("canceled", "op-stop")));
    drop(core);

    let mut next = assembled(open(config_on(&dir, Vec::new())));
    next.hot.engine.tier = vike_model::AccountTier::Demo;
    run_claiming_trigger_orders(&mut next, Vec::new(), Vec::new());
    run_claiming_trigger_orders(&mut next, Vec::new(), Vec::new());

    assert!(named_on_the_ring(&next, "other-key"), "precondition: the boot still names what waits");
    assert!(
        !named_on_the_ring(&next, "op-stop"),
        "nothing names the ended stop: {:?}",
        next.cold.recent_notes
    );
}

/// **A stop that still rests is not forgotten.** Another order of the engine ends, and a terminal
/// frame the engine REFUSES (a reject of a stop already accepted is not a legal transition) ends
/// nothing: the registry, not the event's shape, decides.
#[test]
fn an_operators_stop_that_still_rests_is_not_forgotten() {
    let dir = Scratch::reserved("vco-restore-operator-stop-still-rests");
    let mut core = adopted_operators_stop(&dir);
    let mut other = vike_model::OrderRecord::new(vike_model::OrderRequest {
        order_client_id: key("other-order"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    });
    other.status = OrderStatus::Accepted;
    core.hot.engine.registry.insert(key("other-order"), other);

    core.dispatch(Ingest::Event(order_ends("canceled", "other-order")));
    assert!(
        core.hot.engine.registry[&key("other-order")].status.is_terminal(),
        "precondition: it ended"
    );
    core.dispatch(Ingest::Event(Event::OrderRejected(vike_model::events::OrderRejected {
        cause: None,
        order_client_id: key("op-stop"),
        timestamp: 9,
        error: None,
    })));

    assert!(
        !core.hot.engine.registry[&key("op-stop")].status.is_terminal(),
        "the engine refused the reject"
    );
    assert!(
        (core.key_lookup("op-stop").and_then(|k| core.cold.restored_orders.get(k)))
            .is_some_and(|(_, s)| *s == crate::runtime::cold::restore::OrderStageRestore::Adopted),
        "so the stop is still remembered"
    );
    assert_eq!(file_order_client_ids(core, &dir), ["op-stop", "other-key"], "and its line stays");
}

/// **A restored operator's stop whose order the venue reports TERMINAL is released at the first
/// pass**, on both ways a pass can meet it: an engine whose client lists no trigger orders releases
/// the entry from memory (the file kept the line), and a claiming `demo` engine hands it to the
/// planner (a terminal report is proof). The line goes in either; a stop the venue still lists live
/// but the client cannot judge keeps its line, as before.
#[test]
fn an_operators_stop_the_venue_reports_ended_is_forgotten_at_the_first_pass() {
    let file_after = |claiming: bool, reported: OrderStatus| -> Vec<OrderClientId> {
        let dir = Scratch::reserved(&format!(
            "vco-restore-operator-stop-reported-{claiming}-{}",
            reported.as_str()
        ));
        let mut first = open(config_on(&dir, Vec::new()));
        first.journal_orders = vec![
            stop_candidate("op-stop", MountId::PROTECTIVE_STOP.name()),
            other_route_stop("other-key"),
        ];
        drop(assembled(first));
        let mut core = assembled(open(config_on(&dir, Vec::new())));
        core.hot.engine.tier = vike_model::AccountTier::Demo;
        let row = OrderStatusReport { status: reported, ..stop_report("op-stop") };
        if claiming {
            run_claiming_trigger_orders(&mut core, vec![row], Vec::new());
        } else {
            run(&mut core, vec![row], Vec::new());
        }
        file_order_client_ids(core, &dir)
    };
    for claiming in [false, true] {
        assert_eq!(
            file_after(claiming, OrderStatus::Canceled),
            ["other-key"],
            "claiming {claiming}: the venue says it is over, so its line goes"
        );
    }
    assert_eq!(
        file_after(false, OrderStatus::Accepted),
        ["op-stop", "other-key"],
        "control: listed live on a client that cannot judge it, the line stays"
    );
}
