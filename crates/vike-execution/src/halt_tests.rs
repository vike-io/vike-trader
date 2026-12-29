use super::*;
use std::assert_matches;
use std::path::{Path, PathBuf};
use vike_order_sessions::test_support::key;

fn req(reduce_only: bool) -> OrderRequest {
    OrderRequest {
        order_client_id: key("c1"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        reduce_only,
        ..Default::default()
    }
}

/// Every evidence value, so no test below can silently miss one.
fn all_evidence() -> Vec<PositionEvidence> {
    vec![
        PositionEvidence::NO_BOOK,
        PositionEvidence::Unknown("never fetched"),
        PositionEvidence::Flat,
        PositionEvidence::Opposing(0.5),
        PositionEvidence::Opposing(1000.0),
        PositionEvidence::Opposing(f64::MAX),
    ]
}

/// What a client without a book asks: the trading status's predicate at the HALT file's status, with no
/// position.
fn admits(request: &OrderRequest) -> bool {
    trading_status_admits(&halt_file_status(), OrderShape::of_submit(request), None).is_ok()
}

/// The whole rule, both directions. An opening order is refused; a reducing one is admitted so
/// a halt can never trap an operator in a position; a modify is refused; a refusal is the HALT file's own,
/// whose literal is the words its error renders at every client.
#[test]
fn a_halt_refuses_opening_orders_and_admits_reducing_ones() {
    assert!(!admits(&req(false)), "an OPENING submit must be refused under halt");
    assert!(
        admits(&req(true)),
        "a reduce_only submit must pass, or `market-exit` cannot flatten from under a HALT file"
    );
    let status = halt_file_status();
    assert_eq!(
        (status.state(), status.cause()),
        (vike_model::TradingState::Halted, Some(TradingStatusCause::HaltFile))
    );
    let refused = trading_status_admits(&status, OrderShape::Modify, None);
    assert_eq!(refused, Err(vike_model::RefusalOrderDenial::HaltFile), "every modify is refused");
    assert_eq!(vike_model::RefusalOrderDenial::HaltFile.to_string(), HALT_REJECT_REASON);
    assert_eq!(trading_status_admits(&status, OrderShape::Cancel, None), Ok(()), "never a cancel");
}

/// **THE byte-identical proof.** Under the DEFAULT mode the predicate is exactly
/// `request.reduce_only` — for every evidence value, including ones a venue with a real book
/// would produce — and the no-policy entry point agrees with it everywhere. Weaken this and the
/// default stops being behaviour-neutral on every venue.
#[test]
fn the_default_mode_is_exactly_reduce_only_whatever_the_evidence_says() {
    for evidence in all_evidence() {
        for reduce_only in [true, false] {
            assert_eq!(
                halt_admits_submit_under(&req(reduce_only), HaltAdmit::Admit, evidence),
                reduce_only,
                "Admit must ignore evidence entirely: {evidence:?}"
            );
            assert_eq!(
                admits(&req(reduce_only)),
                halt_admits_submit_under(&req(reduce_only), HaltAdmit::Admit, evidence),
                "the no-book clients' predicate must BE the Admit case, not a second copy of it"
            );
        }
    }
}

/// **THE restart case**, and the trap this whole design exists to avoid: a book that has never
/// been fetched must NOT read as "flat". Halt engaged, process just restarted, operator sends
/// the closing order — it is ADMITTED.
#[test]
fn verify_admits_a_closing_order_against_a_never_fetched_book() {
    assert!(
        halt_admits_submit_under(
            &req(true),
            HaltAdmit::Verify,
            PositionEvidence::Unknown("never fetched")
        ),
        "an empty-because-unfetched book refused the exit — halting now traps you, which is \
             the one thing docs/ops/kill-switches.md promises it cannot do"
    );
    // …and every other flavour of "no answer" behaves the same way. ⚠ The LAST one is the
    // decisive addition: a book that was fetched perfectly and simply holds no row for this
    // symbol is an ABSENCE, and a venue that omits a position it holds produces exactly that
    // shape — see `crates/bridges/ctrader/src/execution/positions.rs`'s `PositionsById` type doc for the
    // measured refusal it caused.
    for why in [
        "fetch failed",
        "socket dropped since the fetch",
        "poisoned lock",
        "the reconcile answer could not be read in full",
        "the reconcile answer was for another account",
        "the venue has reported no position in this symbol at all",
    ] {
        assert!(halt_admits_submit_under(
            &req(true),
            HaltAdmit::Verify,
            PositionEvidence::Unknown(why)
        ));
    }
    assert!(halt_admits_submit_under(&req(true), HaltAdmit::Verify, PositionEvidence::NO_BOOK));
}

/// The inverse, so fail-open on CLOSES does not quietly become fail-open on OPENS: with a
/// FETCHED, complete, genuinely flat book, a `reduce_only` order is opening risk and is REFUSED.
#[test]
fn verify_refuses_a_reduce_only_order_against_a_fetched_flat_book() {
    assert!(
        !halt_admits_submit_under(&req(true), HaltAdmit::Verify, PositionEvidence::Flat),
        "a reduce_only tag on a flat book is an OPEN — this is the case Verify exists for"
    );
}

/// Opposing exposure admits at ANY magnitude, including SMALLER than the order. An
/// `opposing >= requested` rule would deny a genuine partial exit; the adapter caps the excess
/// and cannot open with it.
#[test]
fn verify_admits_against_any_opposing_exposure_even_a_partial_one() {
    for opposing in [0.000_1, 1.0, 999.0, 1000.0, 1e9] {
        assert!(
            halt_admits_submit_under(
                &req(true),
                HaltAdmit::Verify,
                PositionEvidence::Opposing(opposing)
            ),
            "opposing={opposing} against a 1-unit exit must be admitted — it reduces"
        );
    }
}

/// `Verify` can only ever REFUSE MORE than `Admit`, never admit more. Stated as a property over
/// the whole input space, because "the knob cannot widen a ceiling" is the kind of claim that is
/// easy to assert and easy to break with one inverted match arm.
#[test]
fn verify_is_a_subset_of_admit_over_every_input() {
    for evidence in all_evidence() {
        for reduce_only in [true, false] {
            let r = req(reduce_only);
            let admit = halt_admits_submit_under(&r, HaltAdmit::Admit, evidence);
            let verify = halt_admits_submit_under(&r, HaltAdmit::Verify, evidence);
            assert!(
                admit || !verify,
                "Verify admitted something Admit refuses ({reduce_only}, {evidence:?}) — the \
                     policy widened the sentinel instead of tightening it"
            );
        }
    }
}

/// An OPENING order is refused under BOTH modes and every evidence value. Unknown evidence
/// fails OPEN for closes; it must not fail open for opens.
#[test]
fn an_opening_order_is_refused_under_every_mode_and_every_evidence() {
    for mode in [HaltAdmit::Admit, HaltAdmit::Verify] {
        for evidence in all_evidence() {
            assert!(
                !halt_admits_submit_under(&req(false), mode, evidence),
                "an order that does not even claim to reduce got through: {mode:?}/{evidence:?}"
            );
        }
    }
}

/// The constructor is what makes `Opposing(0.0)` — a value meaning "flat" that reads as "there
/// is something there" — unrepresentable, and it treats a broken number as NO evidence rather
/// than as flat.
#[test]
fn fetched_evidence_never_yields_a_zero_opposing_and_never_refuses_on_a_nan() {
    assert_eq!(PositionEvidence::fetched(0.0), PositionEvidence::Flat);
    assert_eq!(PositionEvidence::fetched(-5.0), PositionEvidence::Flat);
    assert_eq!(PositionEvidence::fetched(2.5), PositionEvidence::Opposing(2.5));
    for broken in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let event = PositionEvidence::fetched(broken);
        assert_matches!(event, PositionEvidence::Unknown(_), "{broken} produced {event:?}");
        assert!(
            halt_admits_submit_under(&req(true), HaltAdmit::Verify, event),
            "a broken computation must never be the thing that refuses an exit"
        );
    }
}

/// A uniquely named sentinel path under the system temp directory whose `Drop` removes the file, on
/// the unwinding path too (a trailing `remove_file` cleans up only when the test PASSES).
struct Sentinel(PathBuf);

impl Sentinel {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Self(std::env::temp_dir().join(format!("vike-sentinel-engaged-{tag}-{nanos}")))
    }
}

impl Drop for Sentinel {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// **The one `try_exists()` the enforcing clients share**: a handed path is engaged exactly while its
/// file exists, re-read each call (so `rm` resumes trading and nothing latches).
#[test]
fn a_handed_sentinel_is_engaged_exactly_while_its_file_exists() {
    let sentinel = Sentinel::new("exists");
    assert!(!sentinel_engaged(Some(sentinel.0.as_path())), "no file, not engaged");
    std::fs::write(&sentinel.0, b"").expect("touch the sentinel");
    assert!(sentinel_engaged(Some(sentinel.0.as_path())), "the file exists, engaged");
    std::fs::remove_file(&sentinel.0).expect("rm the sentinel");
    assert!(!sentinel_engaged(Some(sentinel.0.as_path())), "removed again: trading resumes");
}

/// **A sentinel that cannot be checked is ENGAGED** (decision 0013): here its directory is a regular
/// file (`ENOTDIR`); in the field, a state directory that lost its search permission. Before
/// `try_exists`, `Path::exists` read that error as "no file", and `touch HALT` stopped nothing.
#[cfg(unix)]
#[test]
fn a_sentinel_that_cannot_be_checked_reads_as_engaged() {
    let not_a_directory = Sentinel::new("not-a-directory");
    std::fs::write(&not_a_directory.0, b"").expect("a regular file where the directory should be");
    let sentinel = not_a_directory.0.join("HALT");
    assert!(sentinel.try_exists().is_err(), "the check itself fails");
    assert!(sentinel_engaged(Some(sentinel.as_path())), "engaged");
    assert!(sentinel_engaged(Some(sentinel.as_path())), "and still engaged on the next poll");
}

/// **Every byte of the two HALT events** every enforcing client emits, as the journal and the wire write them: the
/// caller's stamp, the HALT file's error (decision 0319: `order.halted`'s number, no params), no words, and no
/// `cause` / `denial` key at all.
#[test]
fn the_halt_events_carry_these_bytes() {
    let Event::OrderRejected(submit) = halt_submit_rejected(OrderIdKey::EMPTY, 7) else {
        panic!("a submit is refused terminally")
    };
    assert_eq!(
        serde_json::to_string(&submit).unwrap(),
        r#"{"order_client_id":"","timestamp":7,"error":{"id":13006664655297358041}}"#
    );
    let Event::OrderModifyRejected(modify) = halt_modify_rejected(OrderIdKey::EMPTY, 7) else {
        panic!("a modify is refused by the non-terminal advisory")
    };
    assert_eq!(
        serde_json::to_string(&modify).unwrap(),
        r#"{"order_client_id":"","timestamp":7,"error":{"id":13006664655297358041}}"#
    );
}

/// **A client handed no path — or the empty one `ProcessPaths::default()` carries — watches
/// nothing**, and in particular does not fall back to a process-wide sentinel (decision 0099). The
/// empty path is called out because `Path::new("").exists()` is false for a reason that has nothing
/// to do with the switch, and this arm is what makes that visible instead of looking armed.
#[test]
fn a_client_handed_no_sentinel_watches_nothing() {
    assert!(!sentinel_engaged(None));
    assert!(!sentinel_engaged(Some(Path::new(""))));
}
