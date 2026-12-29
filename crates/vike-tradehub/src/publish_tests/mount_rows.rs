//! The mount rows: the boot mounts' series, the live rows' latch and code, and the rows as they stand now.

use super::*;
use crate::publish::mount_rows::write_live_mount;
use vike_marketdata::Symbol;
use vike_model::MountId;

/// A row's id, symbol and account as typed values (what the rows compare by), from their words.
fn row_key(
    id: &str,
    symbol: &str,
    route_key: &str,
) -> (Option<MountId>, Option<Symbol>, Option<AccountNamed>) {
    (Some(id.into()), Some(symbol.into()), Some(route_key.into()))
}

/// **The boot mounts' series are the core's rows' when the boot rows name none** (the daemon's own rows,
/// `wire_mount_rows`): read off the boot rows, a paper-only node's every order on its own mounted symbol was refused
/// `no price feed reaches`. A runtime mount is no boot series, a boot row that names its series keeps it, and a boot
/// row the core has not listed yet names none.
#[test]
fn the_boot_mount_series_are_read_off_the_cores_rows() {
    let boot = vec![boot_mount_row("polymarket__TOK__1m", "polymarket")];
    let runtime = mount_row("bybit", "ETHUSDT", "1m");
    let handle =
        publisher_of(vec![mount_row("polymarket", "TOK", "1m"), runtime], boot.clone(), None);
    assert_eq!(
        handle.boot_mount_series(),
        [vike_model::SeriesKey::from_words("polymarket", "TOK", "1m").unwrap()]
    );

    let stated = vike_tradehub_client::wire::MountViewWire {
        venue: Some(Venue::Binance.into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some(vike_marketdata::test_support::bar_interval("1h").into()),
        ..boot_mount_row("", "binance")
    };
    let handle = publisher_of(Vec::new(), vec![stated], None);
    assert_eq!(
        handle.boot_mount_series(),
        [vike_model::SeriesKey::from_words("binance", "BTCUSDT", "1h").unwrap()]
    );

    let handle = spawn_with_mounts(
        Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
            "polymarket",
            "TOK",
            vike_order_sessions::test_support::table(),
        ))),
        None,
        boot,
        Vec::new(),
    );
    assert!(handle.boot_mount_series().is_empty(), "a core that listed nothing names no series");
}

/// **The mount rows the `StrategyStatus` overlay reads carry the budget latch** (decision 0239): each REAL mount row
/// of the published cell hands out its `latched` flag, the residual row is left out, and the rows an un-latch (or an
/// order, `server/tests/paper_demo_login_door.rs`) is judged against are the same real ones, for those verbs alone.
#[test]
fn the_live_mount_rows_carry_the_budget_latch() {
    use vike_tradehub_client::wire::CommandWire;
    let snap = fully_populated_snapshot();
    let handle = spawn(Arc::new(ArcSwap::from_pointee(snap)), None);
    let live = handle.live_mount_params();
    assert_eq!(live.len(), 2, "the residual row is no mount: {live:?}");
    assert!(live.iter().all(|m| m.latched), "both fixture mounts are latched: {live:?}");
    assert!(
        live.iter().all(|m| m.stopped == Some(vike_execution::MountStopCause::Policy)),
        "and stopped by their policy (decision 0305): {live:?}"
    );
    assert_eq!(live[0].mount_id, MountId::new("bybit__BTCUSDT__1m"));

    let rows = handle
        .mounts_named_by(&CommandWire::UnlatchMount { mount_id: "bybit__BTCUSDT__1m".into() });
    assert_eq!(rows.len(), 2, "the real mount rows, for that verb");
    assert!(rows.iter().all(|m| m.latched && m.kind == vike_execution::MountViewKind::Mount));
    assert!(
        handle.mounts_named_by(&CommandWire::Cancel("c".into())).is_empty(),
        "any other verb clones nothing"
    );
    handle.shutdown();
}

/// **The mount rows carry each mount's strategy code** (decision 0270): a runtime mount's from the record the door
/// stamped (`write_live_mount`), as its four characters; a mount with none says none.
#[test]
fn a_runtime_mount_row_carries_its_strategy_code() {
    let spec = |cid: &str, code: Option<i64>| vike_execution::MountSpec {
        venue: vike_model::Venue::Bybit,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        account: None,
        controller_id: Some(cid.into()),
        file: Some("buy_hold.rhai".into()),
        name: None,
        rhai: None,
        params: vike_model::params::Params::new(),
        order_client_id_code: code
            .and_then(vike_model::orders::client_id::OrderClientIdStrategyCode::new),
    };
    let records = [
        vike_tradehub_core::mount_topology::MountRecord::stamped(spec("rt_coded", Some(363)), 1),
        vike_tradehub_core::mount_topology::MountRecord::stamped(spec("rt_plain", None), 1),
    ];
    let live = |id: &str| MountLiveParams {
        mount_id: id.into(),
        venue: Some(Venue::Bybit),
        symbol: "BTCUSDT".into(),
        interval: Some(vike_marketdata::test_support::bar_interval("1m")),
        typed_params: None,
        latched: false,
        stopped: None,
    };
    let blank = || vike_tradehub_client::wire::MountViewWire {
        order_client_id_code: None,
        live: false,
        strategy: Symbol::EMPTY,
        params: String::new(),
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
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let mut row = blank();
    write_live_mount(&mut row, live("rt_coded"), &records);
    assert_eq!(row.order_client_id_code.as_ref().map(|c| c.as_str()), Some("00A3"));
    let mut row = blank();
    write_live_mount(&mut row, live("rt_plain"), &records);
    assert_eq!(row.order_client_id_code, None);
}

/// **A stopped row says WHY it is stopped** (the core's `MountView::stopped`): the overlay writes the cause beside the
/// old peers' `stopped` flag, so an operator's stop and his stop-and-close no longer read as the not-active policy's.
#[test]
fn a_stopped_mount_row_carries_its_stop_cause() {
    use vike_execution::MountStopCause;
    for cause in [MountStopCause::Policy, MountStopCause::Operator, MountStopCause::Closing] {
        let mut row = boot_mount_row("bybit__BTCUSDT__1m", "bybit");
        let live = MountLiveParams {
            mount_id: "bybit__BTCUSDT__1m".into(),
            venue: Some(Venue::Bybit),
            symbol: "BTCUSDT".into(),
            interval: Some(vike_marketdata::test_support::bar_interval("1m")),
            typed_params: None,
            latched: false,
            stopped: Some(cause),
        };
        write_live_mount(&mut row, live, &[]);
        assert!(row.stopped, "{cause:?}: old peers read the flag");
        assert_eq!(row.stop_cause_of(), Some(cause), "{row:?}");
    }
    let mut row = boot_mount_row("bybit__BTCUSDT__1m", "bybit");
    row.stopped = true;
    let running = MountLiveParams {
        mount_id: "bybit__BTCUSDT__1m".into(),
        venue: Some(Venue::Bybit),
        symbol: "BTCUSDT".into(),
        interval: None,
        typed_params: None,
        latched: false,
        stopped: None,
    };
    write_live_mount(&mut row, running, &[]);
    assert_eq!((row.stopped, row.stop_cause), (false, None), "a running mount states no cause");
}

// -----------------------------------------------------------------------------------------
// The mount rows as they stand now (`PublisherHandle::mount_rows_now`).
// -----------------------------------------------------------------------------------------

/// **A mount added while the node runs has a row, naming the account it trades, and a boot mount unmounted meanwhile
/// has none.** Matched by id: by position, the boot row's strategy and its demo account were written onto the runtime
/// mount that took its place, so a `bybit#LIVE` strategy read as `bybit#DEMO`, and the mount itself had no row at all.
#[test]
fn a_runtime_mount_has_a_row_and_an_unmounted_boot_mount_has_none() {
    let dir = tempfile::tempdir().expect("temp state dir");
    record_runtime_mount(dir.path(), "rt-x", "LIVE", 5);
    let rt = vike_execution::MountView {
        mount_id: "rt_x".into(),
        latched: true,
        ..mount_row("bybit", "ETHUSDT", "1m")
    };
    let kept = mount_row("bybit", "SOLUSDT", "1m");
    let boot = vec![
        boot_mount_row("bybit__BTCUSDT__1m", "bybit#DEMO"),
        boot_mount_row(kept.mount_id.name(), "bybit#DEMO"),
    ];
    let handle = publisher_of(vec![rt, kept], boot.clone(), Some(dir.path().to_path_buf()));

    let rows = handle.mount_rows_now(boot);
    assert_eq!(
        rows.iter().map(|r| (r.mount_id, r.symbol, r.route_key.clone())).collect::<Vec<_>>(),
        [
            row_key("bybit__SOLUSDT__1m", "SOLUSDT", "bybit#DEMO"),
            row_key("rt_x", "ETHUSDT", "bybit#LIVE"),
        ],
        "the boot row that lost its mount is gone, the one that kept it first, the runtime mount after: {rows:?}"
    );
    assert_eq!(rows[0].strategy, "boot strategy", "a boot row keeps its own text");
    assert_eq!(rows[1].strategy, "grid", "a runtime row says what was mounted");
    assert!(rows[1].params.starts_with("venue=bybit symbol=ETHUSDT interval=1m"), "{rows:?}");
    assert_eq!(rows[1].asset_class, None, "a mount command names no product");
    assert!(rows[1].latched, "the core's own state rides a runtime row too");
    handle.shutdown();
}

/// **A row goes only when the core has SAID its mount is gone.** A placeholder frame lists no mount because nothing is
/// built yet, and the frame of a core that faulted in its publish lists none because it could not build them: both keep
/// the boot rows, because an omission reads as "that mount is gone", a claim about a live book. So does a row that
/// carries no id to be matched by (the identity fallback).
#[test]
fn a_boot_row_stays_until_the_core_has_said_its_mount_is_gone() {
    let boot = || vec![boot_mount_row("bybit__BTCUSDT__1m", "bybit#DEMO")];
    let cell_of = |seq, fault: Option<&str>| {
        let mut snap =
            CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
        snap.sequence = seq;
        snap.fault = fault.map(str::to_string);
        Arc::new(ArcSwap::from_pointee(snap))
    };
    for cell in [cell_of(0, None), cell_of(7, Some("panic during snapshot publish"))] {
        let handle = spawn_with_mounts(cell, None, boot(), Vec::new());
        assert_eq!(handle.mount_rows_now(boot()), boot());
        handle.shutdown();
    }

    let handle = spawn_with_mounts(cell_of(7, None), None, boot(), Vec::new());
    assert!(handle.mount_rows_now(boot()).is_empty(), "a built frame without it says it is gone");
    let idless = vec![boot_mount_row("", "")];
    assert_eq!(handle.mount_rows_now(idless.clone()), idless);
    handle.shutdown();
}

/// **A boot mount the start DEACTIVATED keeps its row** (owner 2026-11-14): the core does not hold it because its
/// account's venue is not connected, and the account is on the NOT RUNNING list, so the row stays (the overlay then
/// marks it not running); a boot mount whose account RUNS and that the core does not hold is gone, as before.
#[test]
fn a_deactivated_boot_mount_keeps_its_row_while_its_account_does_not_run() {
    let mut snap =
        CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.sequence = 7;
    let boot = vec![
        boot_mount_row("fxcm__EURUSD__1m", "fxcm"),
        boot_mount_row("bybit__ETHUSDT__1m", "bybit"),
    ];
    let handle =
        spawn_with_mounts(Arc::new(ArcSwap::from_pointee(snap)), None, boot.clone(), Vec::new());
    handle.set_not_running(vec![vike_execution::ArmingNotRunningView {
        account: default_account_of("fxcm"),
        tier: Some(vike_model::AccountTier::Demo),
        reason: "FX market closed: login at 2026-11-15T21:00:00Z".into(),
        block: Some(vike_model::ArmingBlock::FxMarketClosed),
        refusal_id: None,
    }]);
    let rows = handle.mount_rows_now(boot);
    assert_eq!(
        rows.iter().map(|r| r.mount_id).collect::<Vec<_>>(),
        [Some("fxcm__EURUSD__1m".into())]
    );
    handle.shutdown();
}

/// **A `.rs` mount the start deactivated for its BUILD keeps its row, NOT RUNNING with the reason, and reads its
/// file's params line once it runs** (the owner's ruling of 2026-11-14). Its account runs, so only the build state
/// keeps the row the core does not hold yet; a failed build's row carries the compiler's words.
#[test]
fn a_boot_mount_waiting_for_its_build_keeps_its_row_with_the_reason_and_reads_its_params_once_it_runs()
 {
    let boot = vec![boot_mount_row("bybit__BTCUSDT__1m", "bybit")];
    let builds = crate::config::MountBuilds::default();
    let waiting = publisher_of(Vec::new(), boot.clone(), None).with_mount_builds(builds.clone());
    builds.set("bybit__BTCUSDT__1m", Err("NOT RUNNING: building market_making/maker.rs".into()));
    let rows = waiting.mount_rows_now(boot.clone());
    assert_eq!(rows.len(), 1, "the row stays while the core does not hold it: {rows:?}");
    assert!(rows[0].not_running, "{rows:?}");
    assert!(!rows[0].refused, "a mount that builds is not refused: {rows:?}");
    assert!(rows[0].building, "it waits for its build (`MountViewWire::building`): {rows:?}");
    assert_eq!(rows[0].params, "NOT RUNNING: building market_making/maker.rs");

    // A builder that does not answer yet: the mount still waits, in the builder's words.
    builds.set("bybit__BTCUSDT__1m", Err("the builder did not answer".into()));
    let rows = waiting.mount_rows_now(boot.clone());
    assert_eq!(
        (rows[0].not_running, rows[0].building, rows[0].refused, rows[0].params.as_str()),
        (true, true, false, "the builder did not answer")
    );

    // A failed build is the node's REFUSAL of the file (`MountViewWire::refused`), whatever its account does.
    builds.refuse("bybit__BTCUSDT__1m", "error[E0425]: cannot find value `x`".into());
    let rows = waiting.mount_rows_now(boot.clone());
    assert_eq!(
        (rows[0].not_running, rows[0].refused, rows[0].building, rows[0].params.as_str()),
        (true, true, false, "error[E0425]: cannot find value `x`")
    );
    waiting.shutdown();

    let running = publisher_of(vec![mount_row("bybit", "BTCUSDT", "1m")], boot.clone(), None)
        .with_mount_builds(builds.clone());
    builds.set("bybit__BTCUSDT__1m", Ok("qty=0.001 half_spread=0.0005".into()));
    let rows = running.mount_rows_now(boot.clone());
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(!rows[0].not_running && !rows[0].refused && !rows[0].building, "{rows:?}");
    assert_eq!(rows[0].params, "qty=0.001 half_spread=0.0005");
    running.shutdown();

    // A mount that never waited for a build is as before: gone when its account runs and the core does not hold it.
    let plain = publisher_of(Vec::new(), boot.clone(), None);
    assert!(plain.mount_rows_now(boot).is_empty());
    plain.shutdown();
}

/// **A record the start's resurrect had refused does not speak for the boot mount it collided with, and a later
/// re-mount of that id does.** A profile mount holds id X on the demo account; the file still holds X on the live
/// account from before the restart, a mount the core refused as a duplicate. Reading it would call a demo mount live.
/// When the operator unmounts X and mounts it on the live account, the new stamp makes the record the truth.
#[test]
fn a_refused_record_does_not_name_the_account_and_a_later_remount_does() {
    let dir = tempfile::tempdir().expect("temp state dir");
    record_runtime_mount(dir.path(), "bybit__BTCUSDT__1m", "LIVE", 5);
    let boot = vec![boot_mount_row("bybit__BTCUSDT__1m", "bybit#DEMO")];
    let handle = publisher_of(
        vec![mount_row("bybit", "BTCUSDT", "1m")],
        boot.clone(),
        Some(dir.path().to_path_buf()),
    );
    assert_eq!(handle.mount_rows_now(boot.clone())[0].route_key, Some("bybit#DEMO".into()));

    record_runtime_mount(dir.path(), "bybit__BTCUSDT__1m", "LIVE", 6);
    let now = handle.mount_rows_now(boot);
    assert_eq!(now[0].route_key, Some("bybit#LIVE".into()), "{now:?}");
    assert_eq!(now[0].strategy, "grid", "{now:?}");
    handle.shutdown();
}

/// **A runtime mount with no record still has a row, and it does not read paper while its orders may reach a venue.**
/// Its account is unknown (no project, or a failed write): it names none, and `live` says whether any account of the
/// venue trades at one, because the core's row does not say which it is on.
#[test]
fn a_runtime_mount_with_no_record_has_a_row_that_names_no_account() {
    let block = |tier| vike_execution::VenueBlock {
        venue: vike_model::Venue::Bybit,
        route_key: vike_execution::testing::account_key("bybit#A"),
        tier: Some(tier),
        ..Default::default()
    };
    for (tier, live) in
        [(vike_model::AccountTier::Demo, true), (vike_model::AccountTier::Paper, false)]
    {
        let mut snap =
            CoreSnapshot::empty("bybit", "BTCUSDT", vike_order_sessions::test_support::table());
        snap.sequence = 1;
        snap.mounts = vec![mount_row("bybit", "ETHUSDT", "1m")].into();
        snap.portfolio.venues = vec![block(tier)];
        let handle =
            spawn_with_mounts(Arc::new(ArcSwap::from_pointee(snap)), None, Vec::new(), Vec::new());
        let rows = handle.mount_rows_now(Vec::new());
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].mount_id, Some("bybit__ETHUSDT__1m".into()));
        assert_eq!(rows[0].strategy, "unknown");
        assert_eq!(rows[0].route_key, None);
        assert_eq!(rows[0].live, live, "{tier:?}: {rows:?}");
        handle.shutdown();
    }
}
