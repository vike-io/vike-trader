//! The terms an adopted order gets back: the journal's price, its lifetime, a stop's trigger.

use super::*;

// --- the restore at the PASS and at boot (decision 0127): the journal's price at adoption, a paper
// --- book, and a held exit a broken journal lost. Driven like `restore_tests`, over its helpers.

/// **A journal candidate is adopted with its journaled price.** The venue's report carries no
/// price; the candidate the journal supplied does, so the registry entry the adoption rebuilds rests
/// at it (decision 0120's verdict 8, amended for a box with a journal).
#[test]
fn a_journal_candidate_is_adopted_with_its_journaled_price() {
    let dir = Scratch::reserved("vco-restore-journal-price");
    let (nb, events) = (cell(), Events::default());
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
        order_client_id: key("j-px"),
        mount_id: "maker_b".into(),
        venue: Some(vike_model::Venue::Sim),
        symbol: Some("BTCUSDT".into()),
        account: None,
        price: Some(101.25),
        ..crate::replay::OrderOwnerCandidate::default()
    }];
    let mut core = assembled(config);
    assert!(core.restored_has(&oid("j-px")), "precondition: a restored entry");

    run(&mut core, vec![report(&oid("j-px"), vike_model::OrderStatus::Accepted)], Vec::new());

    let order = core.hot.engine.registry.get(&key("j-px")).expect("adopted");
    assert_eq!(order.request.price, Some(101.25), "the journal's price, which no report carries");
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
    // a candidate names no id: the restore minted the mount's first (decision 0313)
    let told = vec![("Accepted".to_string(), Some(sid(1)))];
    assert_eq!(heard(&events), told, "its mount is told, under the id minted at its restore");
}

/// A core whose first pass adopted `op-1` from ONE ownership line and no journal: `lifetime` is the JSON text that
/// follows the line's price (the empty text: a line written before the field).
fn adopted_from_a_line(dir: &Scratch, lifetime: &str) -> Core {
    let line = format!(
        r#"{{"kind":"own","order_client_id":"op-1","mount_id":"gone","ts":{NOW},"venue":"sim","symbol":"BTCUSDT","order_type":"limit","price":101.5{lifetime}}}"#
    );
    std::fs::write(dir.join(ORDER_OWNERS_FILE), format!("{line}\n")).unwrap();
    let mut core = assembled(open(config_on(dir, Vec::new())));
    run(&mut core, vec![report(&oid("op-1"), OrderStatus::Accepted)], Vec::new());
    assert!(core.hot.engine.registry.contains_key(&key("op-1")), "adopted: {:?}", core.hot.recent);
    core
}

/// **The ownership line remembers the lifetime**, so a box with no journal puts it back too.
#[test]
fn an_adopted_order_takes_its_lifetime_from_its_ownership_line() {
    let dir = Scratch::created("vco-restore-lifetime-line");
    let core = adopted_from_a_line(&dir, r#","time_in_force":"GTD","gtd_expiry":4102444800000"#);
    let request = &core.hot.engine.registry[&key("op-1")].request;
    assert_eq!(request.time_in_force, vike_model::TimeInForce::Gtd);
    assert_eq!(request.gtd_expiry, Some(4_102_444_800_000));
}

/// **A journal supplies the lifetime an old ownership line lacks** (every line written before the field).
#[test]
fn the_journal_supplies_the_lifetime_an_old_ownership_line_lacks() {
    let dir = Scratch::created("vco-restore-lifetime-journal");
    let line = format!(
        r#"{{"kind":"own","order_client_id":"op-1","mount_id":"gone","ts":{NOW},"venue":"sim","symbol":"BTCUSDT","order_type":"limit"}}"#
    );
    std::fs::write(dir.join(ORDER_OWNERS_FILE), format!("{line}\n")).unwrap();
    let mut config = open(config_on(&dir, Vec::new()));
    config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
        order_client_id: key("op-1"),
        mount_id: "gone".into(),
        time_in_force: Some(vike_model::TimeInForce::Day),
        ..crate::replay::OrderOwnerCandidate::default()
    }];
    let mut core = assembled(config);

    run(&mut core, vec![report(&oid("op-1"), OrderStatus::Accepted)], Vec::new());

    let adopted = &core.hot.engine.registry[&key("op-1")];
    assert_eq!(adopted.request.time_in_force, vike_model::TimeInForce::Day);
    assert!(!adopted.lifetime_unknown);
}

/// **What the journal supplied outlives the next restart.** An order placed under the previous release has an old line
/// and a journal that knows its lifetime. Once adopted, the next boot's journal holds it as adopted and states none
/// (`resting_orders`), so the line must have learned it, or the second restart refuses a good modify.
#[test]
fn a_lifetime_the_journal_supplied_survives_the_restart_after_the_adoption() {
    use vike_model::TimeInForce::PostOnly;

    let dir = Scratch::created("vco-restore-lifetime-learned");
    let line = format!(
        r#"{{"kind":"own","order_client_id":"op-1","mount_id":"gone","ts":{NOW},"venue":"sim","symbol":"BTCUSDT","order_type":"limit"}}"#
    );
    std::fs::write(dir.join(ORDER_OWNERS_FILE), format!("{line}\n")).unwrap();
    let boot = |time_in_force: Option<vike_model::TimeInForce>| {
        let mut config = open(config_on(&dir, Vec::new()));
        config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
            order_client_id: key("op-1"),
            mount_id: "gone".into(),
            time_in_force,
            ..crate::replay::OrderOwnerCandidate::default()
        }];
        assembled(config)
    };

    let lines = || std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap().lines().count();
    drop(boot(Some(PostOnly))); // the upgrade's boot; the drop flushes the ownership writer
    assert_eq!(lines(), 2, "the old line and the one that learned the lifetime");
    drop(boot(Some(PostOnly)));
    assert_eq!(lines(), 2, "a line that knows it is not written again");
    let mut core = boot(None);
    run(&mut core, vec![report(&oid("op-1"), OrderStatus::Accepted)], Vec::new());

    let adopted = &core.hot.engine.registry[&key("op-1")];
    assert_eq!(adopted.request.time_in_force, PostOnly);
    assert!(!adopted.lifetime_unknown);
}

/// **A line that names no lifetime, and no journal: nobody knows it, and a modify says so** instead of sending the
/// registry's default as if it were the order's. `sim` is no venue whose modify anybody has read (fail closed).
#[test]
fn a_modify_of_an_adopted_order_whose_lifetime_nobody_remembers_is_refused_by_name() {
    let dir = Scratch::created("vco-restore-lifetime-unknown");
    let mut core = adopted_from_a_line(&dir, "");

    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Modify {
        order_client_id: vike_order_sessions::test_support::key("op-1"),
        new_qty: None,
        new_price: Some(99.0),
        new_trigger_price: None,
    })));
    core.drain_delivered(); // what `handle` does after a message: the ring's line

    assert!(core.hot.engine.client.modifies.is_empty(), "nothing is sent");
    // the line names the order alone (SPEC_NO_TEXT Q4); its typed twin carries which refusal it is
    assert!(
        core.hot.recent.iter().any(|l| &**l == "OrderModifyRejected op-1"),
        "{:?}",
        core.hot.recent
    );
    let said = vike_execution::execution_engine::RefusalExecutionOrder::ModifyLifetimeUnknown {
        venue: core.hot.engine.venue,
    };
    let twin = core.cold.recent_notes.iter().rev().find_map(|n| match &n.line {
        vike_execution::RecentLine::Order {
            kind: vike_model::events::EventKind::OrderModifyRejected,
            order_client_id,
            error,
        } if *order_client_id == key("op-1") => Some(error),
        _ => None,
    });
    assert_eq!(
        twin.map(|error| error.as_deref().map(vike_errors::KeptError::code)),
        Some(said.checked_error()),
        "the refusal is said: {:?}",
        core.cold.recent_notes
    );
}

/// **A mount's stop is adopted with the same terms**, and its mount is told as for any adopted
/// order. The journal's `reduce_only` and trigger price land on the registry entry whatever the
/// report says.
#[test]
fn a_mounts_stop_is_adopted_with_its_journaled_terms() {
    let dir = Scratch::reserved("vco-restore-mount-stop");
    let (nb, events) = (cell(), Events::default());
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.journal_orders = vec![stop_candidate("j-stop", "maker_b")];
    let mut core = assembled(config);
    assert!(core.restored_has(&oid("j-stop")), "precondition: a restored entry");

    run(&mut core, vec![stop_report("j-stop")], Vec::new());

    let order = core.hot.engine.registry.get(&key("j-stop")).expect("adopted");
    assert!(order.request.reduce_only);
    assert_eq!(order.request.trigger_price, Some(90.0));
    let told = vec![("Accepted".to_string(), Some(sid(1)))];
    assert_eq!(heard(&events), told, "its mount is told, under the id minted at its restore");
}

/// **The ownership FILE alone rebuilds a stop** (the audit's G6 interim). `the CI box` runs with the
/// journal on, but the file path must carry the terms too: boot 1 mints a reduce-only stop through
/// the one writer (`own_order_client_id`), boot 2 has NO journal candidate, and the adoption still puts the
/// kind, the trigger price and the `reduce_only` flag back on the registry entry, which a venue
/// report never carries.
#[test]
fn the_ownership_file_alone_restores_the_terms_of_a_stop() {
    let dir = Scratch::reserved("vco-restore-file-terms");
    let (nb, events) = (cell(), Events::default());
    let mut first = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
    let mut resting = vike_model::OrderRecord::new(vike_model::OrderRequest {
        order_client_id: key("file-stop"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(90.0),
        reduce_only: true,
        ..Default::default()
    });
    resting.status = OrderStatus::Accepted;
    first.hot.engine.registry.insert(key("file-stop"), resting);
    let order = first.numbered("file-stop");
    first.own_order_client_id(order, 0, None);
    drop(first);

    let mut core = restart(&dir, &nb, &events);
    let entry = core.restored_named(&oid("file-stop")).expect("the file remembers it");
    assert_eq!(entry.order_type, Some(vike_model::OrderType::Stop), "the kind is on the line");
    assert!(entry.reduce_only && entry.trigger_price == Some(90.0), "so are the terms: {entry:?}");

    run(&mut core, vec![stop_report("file-stop")], Vec::new());

    let adopted = core.hot.engine.registry.get(&key("file-stop")).expect("adopted");
    assert!(adopted.request.reduce_only, "still reduce-only, from the file");
    assert_eq!(adopted.request.trigger_price, Some(90.0), "at its level, from the file");
    // its line names no id (no placing verb made it): the restore minted the mount's first (decision 0313)
    let told = vec![("Accepted".to_string(), Some(sid(1)))];
    assert_eq!(heard(&events), told, "its mount is told, under the id minted at its restore");
}

/// The pseudo owner is a fallback GUESS, never a claim: when the ownership file already names a
/// real mount for the order client id, the journal's pseudo candidate is no `RESTORE OWNER CONFLICT`, the
/// file's owner stands and the journal's facts still supplement the entry.
#[test]
fn the_pseudo_owner_never_conflicts_with_a_real_one() {
    let dir = Scratch::reserved("vco-restore-pseudo-no-conflict");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.journal_orders =
        vec![stop_candidate(order_client_id.as_str(), vike_model::MountId::PROTECTIVE_STOP.name())];
    let core = assembled(config);

    let conflict = said_note(&core, NoteCoreRestoreId::OwnerConflict.word());
    assert!(conflict.is_empty(), "{conflict:?}");
    let held = core.restored_named(&order_client_id).expect("the file's entry stands");
    assert_eq!(held.mount_id.name(), "maker_b", "the file's owner");
    assert!(held.reduce_only, "and the journal's terms supplement it");
    assert_eq!(held.trigger_price, Some(90.0));
}

/// **The journal's price and trigger price win over the ownership line's** where it knows them: the
/// line was written at the mint, and a modify has moved the order since (the journal folds the
/// registry's CURRENT request). The line's terms are only the fallback for a journal that carries
/// none.
#[test]
fn the_journals_modified_terms_win_over_the_lines_mint_time_ones() {
    // a limit quoted at 100, modified to 101.5 while the process lived
    let dir = Scratch::reserved("vco-restore-journal-price-wins");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
        price: Some(101.5),
        trigger_price: None,
        reduce_only: false,
        ..stop_candidate(order_client_id.as_str(), "maker_b")
    }];
    let core = assembled(config);
    let entry = core.restored_named(&order_client_id).expect("restored");
    assert_eq!(entry.price, Some(101.5), "the modified quote, not the mint-time 100: {entry:?}");

    // a stop minted at 90 and moved to 85
    let dir = Scratch::reserved("vco-restore-journal-trigger-wins");
    let (order_client_id, nb, events) = rest_one_stop(&dir);
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
        trigger_price: Some(85.0),
        ..stop_candidate(order_client_id.as_str(), "maker_b")
    }];
    let core = assembled(config);
    let entry = core.restored_named(&order_client_id).expect("restored");
    assert_eq!(entry.trigger_price, Some(85.0), "the moved trigger: {entry:?}");

    // the control: a journal that carries no terms leaves the line's
    let dir = Scratch::reserved("vco-restore-journal-silent-keeps-line");
    let (order_client_id, nb, events) = rest_one_stop(&dir);
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
        trigger_price: None,
        ..stop_candidate(order_client_id.as_str(), "maker_b")
    }];
    let core = assembled(config);
    let entry = core.restored_named(&order_client_id).expect("restored");
    assert_eq!(entry.trigger_price, Some(90.0), "the line's, as the fallback: {entry:?}");
}
