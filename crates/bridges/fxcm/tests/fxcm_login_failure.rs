//! **A login that does not happen must still answer.** The wiring proof for the refusal path, run
//! on EVERY box — with a ForexConnect shim or without one, every CI runner, every the CI box lane and
//! every fresh clone.
//!
//! # What this covers that the unit tests cannot
//!
//! `crates/bridges/fxcm/src/execution/mod.rs`'s own `#[cfg(test)]` module drives `refuse_every_command`
//! DIRECTLY: it proves the loop answers a submit with `OrderSubmitted` + a reject carrying the
//! reason, and returns on `Shutdown`. What it cannot prove is that anything CALLS it — a test
//! witnesses only what it does not do itself, and that module hands the function its own channel.
//!
//! So this file goes in through the front door: [`vike_fxcm::spawn_execution_client`], the same
//! constructor the start (`VenueAdapterFxcm` in `crates/bridges/fxcm/src/adapter.rs`) uses. Restore
//! the old `Err(_) => return` in `run` and this goes red — the reject that arrives then is
//! `vike_bridge_core::exec_actor`'s generic dead-channel backstop, which names neither the venue
//! nor the cause, and it arrives only when the send loses a race it usually wins.
//!
//! # ⚠ It used to SKIP on a box with the shim, and that skip was reachable in CI
//!
//! The first version of this file returned early when [`vike_fxcm::sdk_available`] answered `true`
//! — because with a shim present, a login against placeholder credentials would go to the network.
//! The premise was wrong in the one way that matters: **a shim IS present on the boxes this
//! actually runs on.** The loader's rung 2 is `<exe_dir>/<shim>`, a nextest binary's exe directory
//! is `target/debug/deps/`, and `build.rs` copies the built shim into exactly that directory — so
//! on any lane whose `target/` has ever seen a `--features fxcm` build, a stale `libfcshim.so` sits
//! there and this test skipped. MEASURED on a the CI box lane: `1 test run: 1 passed`, having asserted
//! nothing. The skip line went to stdout, which nextest hides for a PASSING test, so the run looked
//! identical to a real one. `just verify-branch` picks a lane automatically, which is how a green
//! could be reported for a test that never executed a single assertion.
//!
//! The cure is not a louder skip — it is [`UNREACHABLE_LOGIN`], a credential the FFI can never hand
//! to the SDK. The refusal is then driven through a path THE SHIM CANNOT REACH, on every box, with
//! no packet leaving the machine, and the only thing that differs between a shim box and a
//! shim-less one is WHICH cause the reject carries. Both are asserted; neither is skipped.
//!
//! # ⚠ What it still does NOT cover
//!
//! The SDK's own words. Reaching `LoginFailureClass::Reported` needs a real ForexConnect session to
//! fail, which needs the proprietary SDK staged and a real host to talk to — no CI runner has
//! either, by design. What is proven here is that a login failure's REASON SURVIVES THE EXEC PATH
//! and reaches the operator; that the reason is the venue's own text is proven by
//! `crates/bridges/fxcm/tests/fxcm_smokes/fxcm_live_smoke.rs` on a box with the SDK, and by the redaction and
//! rendering cases in `crates/bridges/fxcm/src/transport/sys.rs`.

use std::time::Duration;

use vike_bridge_core::execution_drive::drain;

use vike_execution::{ExecutionClient, event_channel};
use vike_fxcm::refusals::RefusalFxcmOrder;
use vike_fxcm::{FxcmConfig, SESSION_UNAVAILABLE, spawn_execution_client};
use vike_model::OrderCancelIntent;
use vike_model::OrderRequest;
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

/// A login name `FxcmSession::login` can never pass to the SDK: it carries an interior NUL, which
/// `CString::new` refuses at the FFI boundary.
///
/// ⚠ **This is the load-bearing line of the file** — see the module doc's second section. It makes
/// the login fail on a box WITH the shim, deterministically, in microseconds, without opening a
/// socket or sending a credential anywhere, so the refusal path below is exercised rather than
/// skipped. On a box without the shim it changes nothing at all: `Shim::get()` answers `None`
/// before the argument is ever converted, so that box takes byte-identically the path it always
/// took.
const UNREACHABLE_LOGIN: &str = "not-a-real-login\0with-an-interior-nul";

fn order(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Fxcm,
        symbol: "EURUSD".into(),
        side: 1,
        qty: 1000.0,
        order_type: vike_model::OrderType::Limit,
        timestamp: 1_700_000_000_000,
        ..Default::default()
    }
}

#[test]
fn a_submit_to_a_venue_whose_session_never_opened_comes_back_rejected_with_the_reason() {
    // The PREMISE, asserted rather than assumed, and asserted on BOTH boxes — a test that reports
    // which configuration it ran in cannot later be mistaken for one that ran in the other.
    let shim = vike_fxcm::sdk_shim_path();
    match shim {
        None => {
            let why = vike_fxcm::sdk_unavailable_reason()
                .expect("no shim loaded, so the loader must have recorded why");
            assert!(
                why.contains("NOT RUNNING"),
                "the loader's diagnostic must say the cost: {why}"
            );
        }
        Some(path) => assert!(
            !path.is_empty(),
            "this box HAS a shim, so the login below fails on the interior NUL instead — but the \
             loader must still be able to name what it opened"
        ),
    }

    let (events, mut rx) = event_channel(64);
    let mut client = spawn_execution_client(
        FxcmConfig {
            user: UNREACHABLE_LOGIN.into(),
            password: vike_model::secret::Secret::new("not-a-real-password".into()),
            url: "http://127.0.0.1:1/Hosts.jsp".into(),
            connection: "Demo".into(),
            fx_clock: None,
        },
        events,
        table(),
        // The session never opens, so no order reaches the lent grid.
        None,
    )
    // A sentinel this test owns and never creates, as the start hands one: no `HALT KILL SWITCH IS NOT WIRED` line.
    .with_halt_path(std::path::PathBuf::from("fxcm-login-failure-never-engaged/HALT"));

    let order_client_id = "fxcm-dead-session";
    client.submit(&order(order_client_id), &table()).unwrap();
    let seen = drain(|| rx.try_recv().ok(), 2, Duration::from_secs(10));

    assert_eq!(
        seen.len(),
        2,
        "a submit to a venue with no session owes exactly OrderSubmitted + one terminal \
         (shim = {shim:?}). Got {seen:?}"
    );
    match &seen[0] {
        Event::OrderSubmitted(e) => assert_eq!(e.order_client_id, key(order_client_id)),
        other => panic!(
            "the emitter split owes a synchronous OrderSubmitted first — a bare terminal is what \
             the dead-channel backstop produces, i.e. the exec thread exited instead of refusing. \
             Got {other:?}"
        ),
    }
    match &seen[1] {
        Event::OrderRejected(e) => {
            assert_eq!(e.order_client_id, key(order_client_id));
            // The reject is the session's own refusal, its one param the login's failure.
            let error = e
                .error
                .map(vike_errors::NestedError::written)
                .expect("the session's refusal, typed");
            let [vike_errors::ParamValue::Text(cause)] = error.params() else {
                panic!("the login's failure is the one param: {error:?}")
            };
            let cause = cause.written().to_string();
            let why = RefusalFxcmOrder::SessionUnavailable { error: cause.clone() };
            assert_eq!(
                e.error,
                why.checked_error().map(vike_errors::NestedError::new),
                "the reject must be MARKED as a dead SESSION rather than a venue reject — a live \
                 smoke treats a venue reject as acceptable (market closed) and passes, so without \
                 this marker a dead account reads GREEN"
            );
            assert!(why.to_string().starts_with(SESSION_UNAVAILABLE), "{why}");
            assert!(
                !cause.is_empty(),
                "…and must carry the CAUSE after the marker, not the marker alone: {why}"
            );
            // The CAUSE differs by box, and both are asserted so neither configuration can pass
            // by doing nothing.
            match shim {
                // No shim: the cause is the loader's own answer, which names the file it wanted.
                None => assert!(
                    cause.contains("shim"),
                    "with no shim the cause is the loader's diagnostic, which names it: {cause}"
                ),
                // A shim: the login got as far as the FFI boundary and was refused there, by
                // `UNREACHABLE_LOGIN`. Nothing reached the network.
                Some(_) => assert!(
                    cause.contains("NUL"),
                    "with a shim present this test forces the refusal at the FFI boundary, so the \
                     cause must be that refusal — anything else means the login went somewhere it \
                     was never meant to go: {cause}"
                ),
            }
        }
        other => panic!("expected the terminal OrderRejected, got {other:?}"),
    }

    // A cancel is answered too — the other half of "no command may vanish" — in the one form of an arming refusal
    // (B-15): the order this thread refused ends cancelled, nothing of it ever rested.
    client.cancel(key(order_client_id), &table(), OrderCancelIntent::Unspecified).unwrap();
    let seen = drain(|| rx.try_recv().ok(), 1, Duration::from_secs(10));
    match seen.first() {
        Some(Event::OrderCanceled(e)) => assert_eq!(e.order_client_id, key(order_client_id)),
        other => panic!("a cancel on a dead session must be ANSWERED, not dropped: {other:?}"),
    }
    // An order an earlier process placed may still rest at the venue: refused NON-terminally, in the login's words.
    client.cancel(key("fxcm-restored-order"), &table(), OrderCancelIntent::Unspecified).unwrap();
    let seen = drain(|| rx.try_recv().ok(), 1, Duration::from_secs(10));
    match seen.first() {
        Some(Event::OrderCancelRejected(e)) => {
            assert_eq!(e.order_client_id, key("fxcm-restored-order"));
            let cancel = RefusalFxcmOrder::SessionUnavailableCancel { error: String::new() };
            assert_eq!(
                e.error.map(vike_errors::NestedError::written).as_ref().map(|error| error.id),
                Some(cancel.error_code().id),
                "the session's own cancel refusal: {e:?}"
            );
        }
        other => panic!("a cancel on a dead session must be REFUSED, not dropped: {other:?}"),
    }

    // And the thread still stops: `detach` sends Shutdown and joins. A refusal loop that ignored it
    // would hang every shipped binary's teardown, so this line is load-bearing rather than tidy.
    client.detach();
}
