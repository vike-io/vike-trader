//! The scripted session cut at every frame: a report a crash cut off is regenerated and journaled at the next boot.

use super::*;

/// Which reports a case looks for.
type ReportPick = Box<dyn Fn(&ExecutionReport) -> bool>;

/// A mount on sim/BTCUSDT's `account` that rests one bid on its first quote, minting under strategy code `code`.
fn bidder(code: &str, account: AccountLabel, id: &str) -> Mount {
    Mount {
        order_client_id_code: OrderClientIdStrategyCode::parse(code),
        // named: on a venue of two accounts an order naming none is refused as ambiguous
        account: Some(account),
        symbols: Vec::new(),
        controller_id: Some(id.into()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(RestOnce { done: Arc::default() }).into(),
    }
}

/// **The scripted session**: two accounts (`sim`, `sim#ALT`) with a mount each resting a bid, an operator order on
/// each, their lifecycles over plain and ringed events, a commission correction, a modify, a cancel, a late fill after it
/// and a deny, a `Snapshot` every 4 records.
fn run_session(dir: &Path) {
    let config = CoreConfig {
        order_client_id_session: Some((SESSION.into(), 5)),
        strategy: Some(bidder("0001", AccountLabel::Default, "bidder-a")),
        extra_mounts: vec![bidder("0002", alt(), "bidder-b")],
        ..journaled_config(dir, 1_000_000.0, 4)
    };
    let handle = spawn_core_multi(engine(None), vec![(1_000_000.0, engine(Some(ALT)))], config);
    let cell = handle.snapshot_cell();
    // the core's own words when a wait runs out
    let wait_for_orders = |n: usize, what: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while cell.load_full().orders.len() != n {
            let s = cell.load_full();
            assert!(
                std::time::Instant::now() < deadline,
                "{what}: orders {:?}, recent events {:#?}",
                s.orders.iter().map(|o| &o.order_client_id).collect::<Vec<_>>(),
                s.recent_events
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    wait_for_orders(2, "both mounts' bids rest");
    let bid_of = |code: &str| {
        let code = OrderClientIdStrategyCode::parse(code);
        let snap = cell.load_full();
        snap.orders
            .iter()
            .map(|o| snap.order_sessions.render(o.order_client_id).as_str().to_owned())
            .find(|id| {
                matches!(parse_order_client_id(id), Some(OrderClientIdReading::V2(p)) if Some(p.strat) == code)
            })
            .expect("the mount's bid")
    };
    let bid_a = bid_of("0001");
    // every order names its account: on a venue of two accounts one naming none is refused as ambiguous
    let submit = |account: AccountLabel, request: OrderRequest| {
        let request = OrderRequest { account: Some(account), ..request };
        handle.send_command(Command::Order(OrderIntent::Submit(Box::new(request))))
    };
    submit(AccountLabel::Default, sim_limit("op1", 1, 2.0, 100.0));
    submit(alt(), sim_limit("op2", -1, 1.0, 101.0));
    wait_for_orders(4, "both operator orders");
    let events = handle.event_sender();
    let send = |e: Event| events.blocking_send(e).unwrap();
    let ring = |g: GatewayEvent| events.blocking_send_gateway(g).unwrap();
    send(Event::OrderSubmitted(OrderSubmitted { order_client_id: key("op1"), timestamp: 4 }));
    send(accepted("op1", "V1"));
    send(Event::OrderSubmitted(OrderSubmitted {
        order_client_id: vike_order_sessions::test_support::key(bid_a.as_str()),
        timestamp: 4,
    }));
    send(accepted(&bid_a, "VA"));
    ring(ringed(accepted("op2", "V2"), ALT, 1));
    ring(ringed(fill("op1", "f1", 0.5), "sim", 1));
    send(Event::CommissionCorrection(CommissionCorrectionEvent {
        trade_id: TradeId::new("f1").expect("non-empty"),
        order_client_id: key("op1"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        last_price: 100.0,
        extra_commission: 0.02,
        commission_asset: vike_model::Asset::from_word("USDT"),
        timestamp: 8,
    }));
    handle.send_command(Command::Order(OrderIntent::Modify {
        order_client_id: vike_order_sessions::test_support::key("op1"),
        new_qty: None,
        new_price: Some(99.0),
        new_trigger_price: None,
    }));
    send(Event::OrderModified(OrderModified {
        order_client_id: key("op1"),
        venue_order_id: None,
        new_qty: None,
        new_price: Some(99.0),
        new_trigger_price: None,
        timestamp: 9,
    }));
    ring(ringed(fill(&bid_a, "fa", 1.0), "sim", 2));
    send(Event::OrderCanceled(OrderCanceled {
        order_client_id: key("op1"),
        timestamp: 10,
        error: None,
        cause: vike_model::events::CancelCause::User,
        filled_qty: None,
    }));
    send(fill("op1", "f2", 0.25));
    submit(AccountLabel::Default, sim_limit("big", 1, 1_000.0, 100.0));
    ring(ringed(fill("op2", "f3", 1.0), ALT, 2));
    handle.shutdown_and_join();
}

/// The journal at `src` as a crash after its first `k` records leaves it, at `dst`: every byte past the k-th record's
/// frame zeroed (a clean end), and nothing else (no durable copy, which would mend the cut).
fn cut_copy(src: &Path, dst: &Path, k: usize) {
    let segment = only_segment(src);
    let mut bytes = std::fs::read(&segment).unwrap();
    let at = if k == 0 { HEADER } else { record_frames(&bytes)[k - 1].1 };
    bytes[at..].fill(0);
    std::fs::create_dir_all(dst).unwrap();
    std::fs::write(dst.join(segment.file_name().unwrap()), bytes).unwrap();
}

/// `JournalRecord` has no `==`: two records are the same when they serialize the same.
fn same(a: &[JournalRecord], b: &[JournalRecord]) -> bool {
    let json = |r: &[JournalRecord]| {
        vike_order_sessions::test_support::in_table(|| serde_json::to_string(r)).unwrap()
    };
    json(a) == json(b)
}

fn keyed(reports: Vec<ExecutionReport>) -> BTreeMap<(u64, OrderClientId), Vec<ExecutionReport>> {
    let mut by_key: BTreeMap<(u64, OrderClientId), Vec<ExecutionReport>> = BTreeMap::new();
    for r in reports {
        by_key
            .entry((
                r.caused_by_sequence,
                vike_order_sessions::test_support::name(r.order_client_id),
            ))
            .or_default()
            .push(r);
    }
    by_key
}

/// **What a boot after a crash at frame `k` must end with**: every report of the uncut run whose cause survived the
/// cut, field for field (a report carries no sequence of its own), unless an unverified record covers its cause,
/// where only the ones written before the crash remain; and no report the uncut run did not write.
fn assert_ends_with_the_uncut_reports(uncut: &[JournalRecord], booted: &[JournalRecord], k: usize) {
    let cut = k.checked_sub(1).map(|i| record_sequence(&uncut[i]));
    let expected = keyed(
        reports(uncut)
            .into_iter()
            .filter(|r| cut.is_some_and(|c| r.caused_by_sequence <= c))
            .collect(),
    );
    let got = keyed(reports(booted));
    let windows = unverified(booted);
    for (key, want) in &expected {
        let have = got.get(key).cloned().unwrap_or_default();
        let covered =
            windows.iter().any(|(after, through, _, _)| key.0 > *after && key.0 <= *through);
        if covered {
            assert!(want.starts_with(&have), "cut {k}, {key:?}: only the written ones: {have:#?}");
        } else {
            assert_eq!(&have, want, "cut {k}, {key:?}: regenerated field for field");
        }
    }
    for key in got.keys() {
        assert!(
            expected.contains_key(key),
            "cut {k}: {key:?} is a report the uncut run never wrote"
        );
    }
}

/// **Record order**: past the cut prefix, the boot journals the unverified record, then the owed reports, and only
/// then any `Snapshot` or the boot's `PositionSnapshot` (whose books hold what the owed reports state).
fn assert_owed_first(booted: &[JournalRecord], k: usize) {
    let rest = &booted[k..];
    let snap = rest.iter().position(|r| {
        matches!(r, JournalRecord::Snapshot { .. } | JournalRecord::PositionSnapshot { .. })
    });
    let owed_end = snap.unwrap_or(rest.len());
    assert!(
        rest[..owed_end].iter().all(|r| matches!(
            r,
            JournalRecord::ExecutionReport { .. }
                | JournalRecord::ExecutionReportsUnverified { .. }
        )),
        "cut {k}: the boot writes what is owed before anything else: {:#?}",
        &rest[..owed_end]
    );
    assert!(
        rest[owed_end..].iter().all(|r| !matches!(
            r,
            JournalRecord::ExecutionReport { .. }
                | JournalRecord::ExecutionReportsUnverified { .. }
        )),
        "cut {k}: nothing owed after the boot Snapshot or the position snapshot"
    );
}

/// **EVERY CUT POINT ENDS WITH THE UNCUT RUN'S REPORTS.** The scripted session, cut after each of its frames in turn:
/// after the boot, the reports keyed by `(caused_by_sequence, order_client_id)` equal the uncut run's with a cause at
/// or before the cut, field for field, or an unverified record names the window (a cut before the first `Snapshot`,
/// with no checkpoint to refold from). A restore that refolded owes no unverified record (no watchdog tick, every
/// order in the base), and what is owed comes before the boot `Snapshot`.
#[test]
fn every_cut_point_ends_with_the_uncut_runs_reports() {
    let uncut_dir = Scratch::reserved("report-crash-uncut");
    let root = Scratch::created("report-crash-cuts");
    let tmp = Scratch::created("report-crash-cuts-tmp");
    run_session(&uncut_dir);
    let uncut = records(&uncut_dir);
    assert!(reports(&uncut).len() >= 15, "the session reports enough: {:#?}", reports(&uncut));
    let mut regenerated = 0;
    for k in 0..=uncut.len() {
        let dir = root.join(format!("cut-{k}"));
        cut_copy(&uncut_dir, &dir, k);
        let restored = restore(&dir, &tmp);
        let refolded = *restored.outcome() == RestoreOutcome::Full;
        regenerated += restored.owed_execution_reports().reports.len();
        if refolded {
            assert_eq!(
                restored.owed_execution_reports().unverified,
                None,
                "cut {k}: a refold that saw everything owes no unverified record"
            );
        }
        let booted = boot(&dir, restored);
        assert!(same(&booted[..k], &uncut[..k]), "cut {k}: the prefix is kept as written");
        assert_owed_first(&booted, k);
        assert_ends_with_the_uncut_reports(&uncut, &booted, k);
    }
    assert!(regenerated > 0, "some cut owed a regenerated report");
}

/// Where a report of the uncut run sits, and its cause.
fn report_at(
    uncut: &[JournalRecord],
    pick: impl Fn(&ExecutionReport) -> bool,
) -> (usize, ExecutionReport) {
    uncut
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, r)| match r {
            JournalRecord::ExecutionReport { report, .. } if pick(report) => {
                Some((i, report.clone()))
            }
            _ => None,
        })
        .expect("the session wrote such a report")
}

fn status_is(report: &ExecutionReport, status: OrderStatus) -> bool {
    report.fill.is_none() && report.order.as_ref().is_some_and(|o| o.status == status)
}

/// **A REPORT A CRASH CUT OFF IS JOURNALED AT THE NEXT BOOT**, one case per cause kind (a fill, a commission correction, an
/// accept, a cancel, a registration, a deny): the session cut right after the report's cause, so the cause is durable
/// and the report is not. The boot regenerates it, equal to the one the crash took, and journals it.
#[test]
fn a_report_a_crash_cut_off_is_journaled_at_the_next_boot() {
    let uncut_dir = Scratch::reserved("report-crash-kinds-uncut");
    let root = Scratch::created("report-crash-kinds");
    let tmp = Scratch::created("report-crash-kinds-tmp");
    run_session(&uncut_dir);
    let uncut = records(&uncut_dir);
    let kinds: [(&str, ReportPick); 6] = [
        ("fill", Box::new(|r| r.fill.is_some())),
        ("commission correction", Box::new(|r| r.commission_correction.is_some())),
        ("accept", Box::new(|r| status_is(r, OrderStatus::Accepted))),
        ("cancel", Box::new(|r| status_is(r, OrderStatus::Canceled))),
        ("registration", Box::new(|r| status_is(r, OrderStatus::Initialized))),
        ("deny", Box::new(|r| status_is(r, OrderStatus::Denied))),
    ];
    for (kind, pick) in kinds {
        let (_, lost) = report_at(&uncut, pick);
        let cause = uncut
            .iter()
            .position(|r| record_sequence(r) == lost.caused_by_sequence)
            .expect("its cause is journaled");
        let dir = root.join(kind.replace(' ', "-"));
        cut_copy(&uncut_dir, &dir, cause + 1);
        let restored = restore(&dir, &tmp);
        assert_eq!(*restored.outcome(), RestoreOutcome::Full, "{kind}: {:?}", restored.notes());
        assert!(
            restored.owed_execution_reports().reports.iter().any(|(_, r)| *r == lost),
            "{kind}: regenerated: {:#?}",
            restored.owed_execution_reports()
        );
        let booted = boot(&dir, restored);
        assert!(reports(&booted[cause + 1..]).contains(&lost), "{kind}: journaled again");
    }
}

/// **A LATE FILL ON A SESSION OLDER THAN THE READABLE JOURNAL REGENERATES AS OURS.** The session that minted the id
/// is named by no record of this journal (it ended before it: a journal moved aside, a v1 session); only `vike.db`
/// remembers it, and the live core held it as a past session. A crash cuts the fill's report off: the boot restore,
/// handed the recorded sessions as the tradehub hands them (`restore_for_boot`'s `past_sessions`), regenerates it
/// OURS, field for field, and so does one handed none: the `Snapshot` carries the past sessions its core held
/// (`Snapshot.order_client_id_past_sessions`, decision 0304).
#[test]
fn a_late_fill_on_a_session_older_than_the_journal_regenerates_as_ours() {
    let uncut_dir = Scratch::reserved("report-crash-old-session-uncut");
    let root = Scratch::created("report-crash-old-session");
    let tmp = Scratch::created("report-crash-old-session-tmp");
    let older: (String, u64) = ("Wzzzzzzz00000".into(), 3);
    let config = CoreConfig {
        order_client_id_session: Some((SESSION.into(), 5)),
        order_client_id_past_sessions: vec![older.clone()],
        // a `Snapshot` after every record: the base a refold starts from, before the late fill
        ..journaled_config(&uncut_dir, 1_000_000.0, 1)
    };
    let handle = spawn_core_multi(engine(None), vec![(1_000_000.0, engine(Some(ALT)))], config);
    let events = handle.event_sender();
    events.blocking_send(fill("EXT-0", "warm", 1.0)).unwrap();
    let late = minted(&older.0, 2, "0003");
    events.blocking_send_gateway(ringed(fill(&late, "late", 1.0), "sim", 1)).unwrap();
    handle.shutdown_and_join();

    let uncut = records(&uncut_dir);
    let (_, lost) = report_at(&uncut, |r| {
        r.order_client_id == vike_order_sessions::test_support::key(late.as_str())
    });
    assert_eq!(lost.ownership, ExecutionOwnership::Ours, "live, the recorded session made it ours");
    assert!(
        uncut.iter().all(|r| !matches!(r, JournalRecord::Snapshot { order_client_id_session, .. }
            if *order_client_id_session == older.0)),
        "no record of this journal names the older session"
    );
    let cause = uncut
        .iter()
        .position(|r| record_sequence(r) == lost.caused_by_sequence)
        .expect("its cause is journaled");
    let dir = root.join("cut");
    cut_copy(&uncut_dir, &dir, cause + 1);
    let regenerated = |restored: &RestoreReport| -> Vec<ExecutionReport> {
        let owed = &restored.owed_execution_reports().reports;
        owed.iter()
            .map(|(_, r)| r.clone())
            .filter(|r| r.order_client_id == vike_order_sessions::test_support::key(late.as_str()))
            .collect()
    };
    // Decision 0304: the `Snapshot` carries the past sessions its core held, so even a boot handed none (a `vike.db`
    // that could not be read) reads the id as ours.
    let without = regenerated(&restore(&dir, &tmp));
    assert_eq!(
        without,
        std::slice::from_ref(&lost),
        "the newest `Snapshot`'s past sessions make it ours"
    );
    let restored = restore_recorded(&dir, &tmp, std::slice::from_ref(&older));
    assert_eq!(*restored.outcome(), RestoreOutcome::Full, "{:?}", restored.notes());
    assert_eq!(regenerated(&restored), [lost], "regenerated OURS, field for field");
}

/// **A PANIC HALT IS JOURNALED, SO A REFOLD DENIES WHAT IT DENIED.** A handler panic halts the live core (safe
/// state), and the next order is DENIED. A replay core does not panic where the live one did, so a refold from the
/// `Snapshot` BEFORE the panic would fold that order as an open one. The halt writes a `Snapshot` of the halted
/// engines, as every trading-state change a replay cannot reproduce does: cut right after the denied order's cause,
/// the boot regenerates it DENIED, or names it unverified, and never as anything else.
#[test]
fn an_order_a_panic_halt_denied_is_never_regenerated_as_open() {
    let uncut_dir = Scratch::reserved("report-crash-panic-uncut");
    let root = Scratch::created("report-crash-panic");
    let tmp = Scratch::created("report-crash-panic-tmp");
    let config = CoreConfig {
        order_client_id_session: Some((SESSION.into(), 5)),
        panic_on_trade_id: Some("boom".into()),
        // a `Snapshot` after every record: there is one before the panic for a refold to start from
        ..journaled_config(&uncut_dir, 1_000_000.0, 1)
    };
    let handle = spawn_core_multi(engine(None), vec![(1_000_000.0, engine(Some(ALT)))], config);
    let cell = handle.snapshot_cell();
    let submit = |id: &str| {
        let request =
            OrderRequest { account: Some(AccountLabel::Default), ..sim_limit(id, 1, 1.0, 100.0) };
        handle.send_command(Command::Order(OrderIntent::Submit(Box::new(request))));
    };
    submit("op1");
    handle.event_sender().blocking_send(fill("op1", "boom", 0.5)).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while cell.load_full().fault.is_none() {
        assert!(std::time::Instant::now() < deadline, "the panic never halted the core");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    submit("denied1");
    handle.shutdown_and_join();

    let uncut = records(&uncut_dir);
    let (_, denied) = report_at(&uncut, |r| r.order_client_id == key("denied1"));
    assert!(status_is(&denied, OrderStatus::Denied), "the halt denied it live: {denied:?}");
    let cause = uncut
        .iter()
        .position(|r| record_sequence(r) == denied.caused_by_sequence)
        .expect("its cause is journaled");
    let dir = root.join("cut");
    cut_copy(&uncut_dir, &dir, cause + 1);
    let restored = restore(&dir, &tmp);
    let owed = restored.owed_execution_reports();
    let regenerated: Vec<&ExecutionReport> = owed
        .reports
        .iter()
        .map(|(_, r)| r)
        .filter(|r| r.order_client_id == key("denied1"))
        .collect();
    assert!(
        regenerated.iter().all(|r| status_is(r, OrderStatus::Denied)),
        "never regenerated as anything but DENIED: {owed:#?}"
    );
    let named = owed.unverified.as_ref().is_some_and(|w| {
        w.order_client_ids.contains(&vike_order_sessions::test_support::key("denied1"))
    });
    assert!(!regenerated.is_empty() || named, "a DENIED report or an unverified entry: {owed:#?}");
    let booted = boot(&dir, restored);
    let journaled: Vec<ExecutionReport> = reports(&booted[cause + 1..])
        .into_iter()
        .filter(|r| r.order_client_id == key("denied1"))
        .collect();
    assert!(
        journaled.iter().all(|r| status_is(r, OrderStatus::Denied)),
        "the boot journals it DENIED or not at all: {journaled:#?}"
    );
}

/// **A SECOND BOOT OWES NOTHING.** The first boot journals what the crash cut off, and its process dies right after
/// (its exit `Snapshot` never reaches the disk): the next boot finds the regenerated reports written and owes none of
/// them again, and a clean stop owes nothing at all.
#[test]
fn a_second_boot_owes_nothing() {
    let uncut_dir = Scratch::reserved("report-crash-second-uncut");
    let root = Scratch::created("report-crash-second");
    let tmp = Scratch::created("report-crash-second-tmp");
    run_session(&uncut_dir);
    let uncut = records(&uncut_dir);
    let (at, _) = report_at(&uncut, |r| r.fill.is_some());
    let first = root.join("first");
    cut_copy(&uncut_dir, &first, at);
    let restored = restore(&first, &tmp);
    let owed = restored.owed_execution_reports().reports.len();
    assert!(owed > 0, "the cut owes the fill's report");
    let booted = boot(&first, restored);
    assert!(
        restore(&first, &tmp).owed_execution_reports().reports.is_empty(),
        "after a clean stop nothing is owed"
    );
    // the first boot's process dies with what it owed written and its exit `Snapshot` not
    let exit = at
        + booted[at..]
            .iter()
            .position(|r| matches!(r, JournalRecord::Snapshot { .. }))
            .expect("the first boot's exit Snapshot");
    assert!(exit >= at + owed, "what was owed precedes it");
    let second = root.join("second");
    cut_copy(&first, &second, exit);
    let again = restore(&second, &tmp);
    assert_eq!(
        again.owed_execution_reports(),
        &Default::default(),
        "the regenerated reports are written: {:#?}",
        &booted[at..]
    );
}

/// **A TORN REPORT FRAME IS REGENERATED.** The crash tore the report's own frame (its length written, half its
/// payload not): the restore reads the readable prefix (a torn tail, refolded), regenerates the report, and the boot
/// journals it after the live open dropped the torn frame.
#[test]
fn a_torn_report_frame_is_regenerated() {
    let uncut_dir = Scratch::reserved("report-crash-torn-uncut");
    let root = Scratch::created("report-crash-torn");
    let tmp = Scratch::created("report-crash-torn-tmp");
    run_session(&uncut_dir);
    let uncut = records(&uncut_dir);
    let (at, lost) = report_at(&uncut, |r| r.fill.is_some());
    let dir = root.join("torn");
    cut_copy(&uncut_dir, &dir, at + 1);
    let segment = only_segment(&dir);
    let mut bytes = std::fs::read(&segment).unwrap();
    let (start, end) = record_frames(&bytes)[at];
    bytes[start + 8 + (end - start - 8) / 2..end].fill(0);
    std::fs::write(&segment, bytes).unwrap();

    let restored = restore(&dir, &tmp);
    assert!(
        matches!(restored.outcome(), RestoreOutcome::TornTail { refolded: true, .. }),
        "{:?}",
        restored.outcome()
    );
    let booted = boot(&dir, restored);
    assert!(same(&booted[..at], &uncut[..at]), "the readable prefix is kept");
    assert!(reports(&booted[at..]).contains(&lost), "regenerated: {:#?}", &booted[at..]);
}
