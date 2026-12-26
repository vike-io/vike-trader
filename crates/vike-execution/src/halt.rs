//! What an engaged HALT sentinel lets OUT at an execution client — the trading status's ONE predicate
//! ([`vike_risk::trading_status_admits`]) at [`halt_file_status`], with no position,
//! which every [`crate::ExecutionClient`] asks, whichever side of the seam it sits on.
//!
//! The sentinel FILE's PATH (path precedence, armability probe, once-per-process report) lives in
//! `crates/vike-boot/src/halt.rs`. **The decision lives here and in `vike_risk`** (and with it the shared
//! `try_exists()`, [`sentinel_engaged`], which reads a path it cannot check as engaged):
//! `vike-paper`'s `ExecutionClientPaper` must refuse an opening order under a HALT file like any
//! venue adapter (operators rehearse the kill switch on the paper daemon) yet must not depend on
//! bridge-core's ureq/tungstenite/rustls stack, so the rule moved DOWN to the crate both share and
//! bridge-core re-exports it. vike-execution also declares the trait this predicate gates and runs its
//! in-process twin, [`vike_risk::RiskGate`] under `TradingState::Halted`.
//!
//! ## ⚠ The two mechanisms agree on POLICY and differ in VERIFICATION STRENGTH
//!
//! [`vike_risk::RiskGate`] admits only a POSITION-VERIFIED reduce (`vike_model::is_covered_reduce`: the
//! order must OPPOSE the position and be COVERED by it) because it holds the position book, so it hands the
//! predicate the position. The `ExecutionClient` boundary does not (one exception is noted on
//! [`halt_admits_submit_under`]), so it hands the predicate NONE, and the caller-asserted `reduce_only` flag
//! is the only evidence in existence: the predicate admits a flagged submit and refuses every modify. The
//! honest residual — a strategy bug that mis-tags its entries `reduce_only` can open risk through a HALT file
//! on a FLAT book, which nothing anywhere catches — is argued in `crates/vike-boot/src/halt.rs`'s module doc,
//! next to the file that engages it. Never "simplify" by deleting either layer.
//!
//! ⚠ The exception does NOT weaken that residual: an adapter's book is evidence FOR a reduce and
//! never against one. It is built forwards from what the process observed, so "no such position"
//! and "not learned yet" are the same state in it, and a gate refusing on that silence would refuse
//! an operator's exit after every restart. Verification can only ever ADD admits at this boundary —
//! which is why the exception is spelled `closes || …` and not `closes`.
//!
//! ## The halt-admit POLICY — and why `Verify` is weaker than the word suggests
//!
//! [`halt_admits_submit_under`] weighs a [`vike_model::HaltAdmit`] mode and the venue's own
//! [`PositionEvidence`]: `Admit` (the default, `vike_config::Policy::halt_admit`'s too) is the
//! predicate at [`halt_file_status`] with no position, the flag-trusting rule above; `Verify` additionally
//! refuses a submit the venue's own book PROVES opens risk.
//!
//! ⚠ **`Verify` refuses only what it can prove, and THIS PARAGRAPH IS THE SINGLE AUTHORITY for
//! that** (`docs/ops/kill-switches.md`, `vike_config::Policy::halt_admit` and
//! `crates/vike-model/src/orders/halt_admit.rs` cite it rather than restating it). Every unknown
//! ADMITS: never fetched, fetch failed, a reconcile answer this build could not fully read, an
//! answer for another account, socket dropped since the fetch, poisoned lock, unresolvable symbol
//! — **and, decisively, a book holding no position in the symbol being judged at all**. The
//! promise being kept is *"halting cannot trap you"*, not *"halting is airtight"*: an operator who
//! restarts a process under a halt and finds a book not yet filled in must still be able to close.
//!
//! ⚠ **A refusal must rest on a POSITIVE report, never on an absence — and the difference is not
//! decidable at this crate.** [`PositionEvidence::Flat`] is always manufactured from an absence
//! somewhere (an opposing-exposure total of `0`), so it is a FACT only if the producing layer had
//! positive evidence about that instrument; the word "COMPLETE" on [`PositionEvidence::fetched`] is
//! that layer's whole obligation. `crates/bridges/ctrader/src/execution/positions.rs`'s `unauthoritative_for`
//! is the one implementation, and its type doc carries the MEASURED trap a weaker rule let through:
//! a venue that omitted a position from an otherwise perfect reconcile answer, whose exit was then
//! refused under an engaged halt. Only requiring a positive report catches a row never sent.
//!
//! `vike_venues::venue_halt_verify::halt_verify_support` is the per-venue row saying where `Verify` is
//! real (cTrader alone today) and, everywhere else, why it degrades to `Admit`. That degrade is REPORTED at
//! MOUNT by `vike_tradehub_core::make_engine`, for the reason
//! `vike_boot::halt::halt_path_arming_error` exists: a switch that is not armed looks
//! exactly like one that is, until it is needed.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use vike_model::events::{Event, OrderModifyRejected, OrderRejected};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{HaltAdmit, OrderRequest, TradingStatus, TradingStatusCause};

use vike_risk::{OrderShape, trading_status_admits};

/// What the venue's own position book says about a submit — the third argument to
/// [`halt_admits_submit_under`], and a THREE-state answer on purpose.
///
/// ⚠ **`Option<f64>` is the obvious shape and it is the bug.** The first position-verified admit
/// on cTrader (#1180) looked the position up in a map that starts EMPTY, read the absent entry as
/// "flat" through `unwrap_or(0.0)`, and refused a genuine exit after every restart. "We have not
/// been told" and "we have been told there is nothing" are different facts and only one of them
/// may refuse; making that unrepresentable is this enum's entire job.
/// `crates/bridges/ctrader/src/execution/positions.rs`'s `PositionsById` is the evidence-PRODUCING half, and
/// the one that actually decides which state you get.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PositionEvidence {
    /// No trustworthy answer, WITH the reason (logged when a submit is admitted on it). Never
    /// fetched, fetch failed, a reconcile answer that could not be read in full or was for another
    /// account, socket dropped since, poisoned lock, unresolvable symbol, **or no position reported
    /// in this symbol at all** — every one of them ADMITS. See the module doc.
    Unknown(&'static str),
    /// The venue POSITIVELY reported on this instrument, the answer was complete, and there is no
    /// exposure this submit could reduce. The one case a halt may refuse on evidence: the order
    /// OPENS. ⚠ An absence of any report is [`Self::Unknown`], never this.
    Flat,
    /// Fetched, and this much opposing exposure exists (venue-native units, magnitude ≥ 0 — the
    /// side lives in the question, not the number). The submit genuinely reduces something.
    Opposing(f64),
}

impl PositionEvidence {
    /// The evidence a venue whose halt boundary holds no position book supplies — a named
    /// constant so the venues that share the reason share the wording.
    pub const NO_BOOK: Self =
        PositionEvidence::Unknown("this adapter's halt boundary holds no position book");

    /// Build evidence from a FETCHED, COMPLETE book's opposing-exposure total. `> 0` ⇒
    /// [`Self::Opposing`]; `0` (or negative) ⇒ [`Self::Flat`]; **non-finite ⇒ [`Self::Unknown`]**,
    /// because a NaN is a broken computation and evidence that is not evidence must never refuse.
    ///
    /// ⚠ **The caller owes the word COMPLETE, and this function cannot check it.** A `0` over a
    /// book that silently dropped rows it could not decode, or was never told anything about this
    /// instrument, is an absence of information wearing the costume of a fact; the producing layer
    /// must answer [`Self::Unknown`] there and never reach here.
    /// `crates/bridges/ctrader/src/execution/positions.rs`'s `unauthoritative_for` is the rule (provenance
    /// AND per-symbol coverage), and `crates/bridges/ctrader/src/transport/connection/reconcile.rs`'s
    /// `rebuild_position_book` sets the provenance half.
    ///
    /// Constructing through this rather than the variants makes `Opposing(0.0)` — "flat" reading
    /// as "there is something there" — impossible.
    pub fn fetched(opposing_quantity: f64) -> Self {
        if !opposing_quantity.is_finite() {
            return PositionEvidence::Unknown(
                "the opposing-exposure total was not a finite number",
            );
        }
        if opposing_quantity > 0.0 {
            PositionEvidence::Opposing(opposing_quantity)
        } else {
            PositionEvidence::Flat
        }
    }

    /// A short label for a log line — for `Unknown`, the reason itself.
    pub fn label(&self) -> &'static str {
        match self {
            PositionEvidence::Unknown(why) => why,
            PositionEvidence::Flat => "the venue reports no opposing position",
            PositionEvidence::Opposing(_) => "the venue reports opposing exposure",
        }
    }
}

/// The words the error of the synthesized terminal `OrderRejected` renders when a submit is refused under
/// halt: the catalog's own literal for its id (`vike_model::RefusalOrderDenialId::HaltFile`, `order.halted`). Public so
/// tests can pin a halt rejection by its exact wording.
pub const HALT_REJECT_REASON: &str = vike_model::RefusalOrderDenialId::HaltFile.template();

/// **The event an engaged HALT file refuses a submit with, at every client that enforces it** (the shared
/// `ExecutionClientActor` and its bulk door, cTrader, dukascopy, the gatewayhub's trade dispatch and its tradehub
/// client, `vike_paper::ExecutionClientPaper`): the TERMINAL `OrderRejected` the venue-adapter contract owes an order
/// that never reached the venue, its error the HALT file's denial (which renders [`HALT_REJECT_REASON`]), with no
/// cause.
///
/// ONE builder so the clients cannot drift about the bytes: paper and live must refuse alike, and
/// `docs/ops/kill-switches.md`'s gap 5 was one hand-built copy that had. `timestamp` stays the caller's, by its own
/// rule (the request's, a batch's first, or a clock read).
#[must_use]
pub fn halt_submit_rejected(order_client_id: OrderIdKey, timestamp: i64) -> Event {
    Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id,
        timestamp,
        // the HALT file's own denial, its specific id (`order.halted`): a unit variant, which renders
        // [`HALT_REJECT_REASON`]
        error: Some(vike_errors::NestedError::new(
            vike_model::RefusalOrderDenial::HaltFile.error_code(),
        )),
    })
}

/// [`halt_submit_rejected`]'s twin for a modify or a trigger modify, which an engaged HALT refuses outright: the
/// NON-terminal `OrderModifyRejected` (the resting order keeps its terms), with the same error. No
/// `denial`: the HALT file is not the engine's gate.
#[must_use]
pub fn halt_modify_rejected(order_client_id: OrderIdKey, timestamp: i64) -> Event {
    Event::OrderModifyRejected(OrderModifyRejected {
        order_client_id,
        timestamp,
        denial: None,
        error: Some(vike_errors::NestedError::new(
            vike_model::RefusalOrderDenial::HaltFile.error_code(),
        )),
    })
}

/// **The trading status an engaged HALT file is at an execution client**: `Halted`, caused by `HaltFile`,
/// on the empty route (the file is the process's, so it is every route's). Every client whose boundary holds
/// no position book (`vike_bridge_core::ExecutionClientActor`, the gatewayhub's trade client, dukascopy's,
/// `vike_paper::ExecutionClientPaper`) asks `vike_risk::trading_status_admits` at it with NO position:
/// - a submit is the [`vike_risk::OrderShape::Order`] it is, admitted only when it asserts `reduce_only` — a
///   halt stops orders that OPEN risk and must never trap an operator in a position. A cancel does not
///   discharge that: getting out of a POSITION requires SENDING an order (`OrderIntent::Flatten` mints a
///   `reduce_only` MARKET leg for `|position|`), so without this exemption `market-exit` under a HALT file
///   would mass-cancel and then have every flatten leg rejected, leaving the operator halted WITH the
///   position open;
/// - a modify is [`vike_risk::OrderShape::Modify`], refused.
///
/// Those clients are unaffected by the halt-admit policy: `Verify` has nothing to verify against there. One
/// shared predicate, because the original pair of clients had already drifted once (only hyperliquid's
/// blocked `submit_batch`).
///
/// ⚠ **ONE client EXTENDS this rather than replacing it, and the difference is load-bearing.**
/// `crates/bridges/ctrader/src/execution/mod.rs`'s `halt_admits_this_submit` is `closes || <this>`: it also
/// admits what that venue's own POSITION BOOK proves is a close, because on a hedging account a
/// plain opposite-side MARKET order closes without carrying `reduce_only`. It extends because the book is
/// evidence FOR a close only: it holds nothing until the venue ANSWERS a best-effort reconcile, so
/// a restarted daemon can have heard nothing about a held position, and a verified-ONLY gate
/// shipped there first refused exactly those exits. For a future client: **hold only the request ⇒
/// ask the predicate here; hold a position book ⇒ ask it AND admit what the book proves on top — never
/// instead** ([`halt_admits_submit_under`]).
#[must_use]
pub fn halt_file_status() -> TradingStatus {
    TradingStatus::caused(None, TradingStatusCause::HaltFile, 0)
}

/// Whether an engaged HALT file lets `request` out under an explicit halt-admit POLICY and the venue's own
/// [`PositionEvidence`]: the predicate at [`halt_file_status`] with no position, and under `Verify` the
/// venue's proof on top.
///
/// **Under [`HaltAdmit::Admit`] — the default, and every deployment with no `policy.halt_admit`
/// row — the rule is `request.reduce_only` and `evidence` is IGNORED. Under [`HaltAdmit::Verify`]
/// it is additionally not [`PositionEvidence::Flat`]: strictly TIGHTER, never wider**
/// (`verify_is_a_subset_of_admit_over_every_input` pins that over the whole input space).
///
/// ⚠ **[`PositionEvidence::Opposing`] admits at ANY magnitude, deliberately — including one SMALLER
/// than the order.** `opposing >= requested` (mirroring `vike_model::is_covered_reduce`, which
/// [`vike_risk::RiskGate`] uses) would be a trap here: a `reduce_only` MARKET order for more than is
/// open is CAPPED by the venue adapter (`crates/bridges/ctrader/src/execution/positions.rs`'s `plan_reduce`
/// closes `min(requested, available)` and cannot open), so refusing it would deny a genuine partial
/// exit exactly when an operator needs it. The `f64` is carried for the admit log line, and so that
/// `Flat` is a distinct state instead of `Opposing(0.0)`.
///
/// ⚠ **A RESTING `reduce_only` order is NOT capped.** cTrader sends a limit or stop as a plain new
/// order (`crates/bridges/ctrader/src/execution/mod.rs`'s `submit` asks `plan_reduce` for a market order
/// only), so under an engaged HALT it is admitted at any size and rests at its own size, uncapped:
/// the same inherited trust in the flag as fxcm, whose adapter carries no reduce-only flag on the
/// wire either (oanda's says `positionFill: REDUCE_ONLY` since 2026-11-09; ig refuses a `reduce_only` limit or stop by name, so there the gate admits
/// it and the adapter then refuses it).
///
/// ⚠ **There is deliberately no `Refuse` mode** — see [`vike_model::HaltAdmit`]: it disarms the
/// panic button in exactly the situations that halt on their own. `Verify` degrades TOWARD `Admit`
/// on every unknown, so it cannot be reached by accident either.
#[inline]
pub fn halt_admits_submit_under(
    request: &OrderRequest,
    mode: HaltAdmit,
    evidence: PositionEvidence,
) -> bool {
    if trading_status_admits(&halt_file_status(), OrderShape::of_submit(request), None).is_err() {
        // Opens or adds, by the caller's own assertion: refused under BOTH modes. A `Verify` that
        // admitted an unknown-book OPEN would be the fail-open rule aimed at the wrong half.
        return false;
    }
    match mode {
        HaltAdmit::Admit => true,
        HaltAdmit::Verify => !matches!(evidence, PositionEvidence::Flat),
    }
}

/// Whether the sentinel a client was handed is engaged right now — the ONE `try_exists()` every
/// enforcing client's submit seam asks (the shared `ExecutionClientActor`, cTrader's,
/// dukascopy's and hyperliquid's own clients, and `vike_paper::ExecutionClientPaper` once a mount
/// armed it), so they cannot drift apart about what an absent or unreadable path means.
///
/// `Some(path)` is the ordinary case: the client's mount handed it `ProcessPaths::halt_path`, and
/// the answer is whether that file exists, re-read on every call so `rm` resumes trading and
/// nothing latches.
///
/// **A path that cannot be CHECKED is ENGAGED** (decision 0013: a protection refuses, never reads
/// as off). `Path::exists` answered `false` on a permission or I/O error, so a state directory that
/// lost its search permission made `touch HALT` stop nothing. The failure is logged once at `error`
/// per episode (a later successful check re-arms the line), never per poll.
///
/// **`None` — a client that was never handed a path — watches NOTHING, and says so.** That is the
/// shape of a test double or a tool, and also of a mount that forgot to wire the sentinel: a dead
/// kill switch reading exactly like an armed one, which is why the arm logs ONCE per process at
/// `error`. The structural guard is the gate
/// (`crates/vike-ops/tests/settings_secrets/bridge_inputs_gate.rs`'s
/// `every_live_start_hands_its_client_the_halt_path`); this line is the backstop for what a text
/// gate cannot see. An EMPTY path is the same state — `ProcessPaths::default()` carries one —
/// because `Path::new("").exists()` is false for a reason that has nothing to do with the switch.
///
/// Takes everything it uses as an argument, apart from the two log flags.
///
/// The `target:` of those logs stays `"vike_bridge_core::halt"`, deliberately: it is the log contract
/// `docs/ops/kill-switches.md` tells an operator to grep, and `crates/vike-boot/src/halt.rs`'s
/// reports and the shared `ExecutionClientActor`'s halt admissions log under the same target.
#[must_use]
pub fn sentinel_engaged(path: Option<&Path>) -> bool {
    static UNREADABLE_REPORTED: AtomicBool = AtomicBool::new(false);
    match path {
        Some(p) if !p.as_os_str().is_empty() => match p.try_exists() {
            Ok(engaged) => {
                if UNREADABLE_REPORTED.load(Ordering::Relaxed) {
                    UNREADABLE_REPORTED.store(false, Ordering::Relaxed);
                }
                engaged
            }
            Err(error) => {
                if !UNREADABLE_REPORTED.swap(true, Ordering::Relaxed) {
                    tracing::error!(
                        target: "vike_bridge_core::halt",
                        path = %p.display(),
                        %error,
                        "HALT SENTINEL CANNOT BE CHECKED: the kill switch counts as ENGAGED, so \
                         opening orders are refused until the file's directory can be read again \
                         (docs/ops/kill-switches.md)"
                    );
                }
                true
            }
        },
        _ => {
            static UNWIRED_REPORTED: AtomicBool = AtomicBool::new(false);
            if !UNWIRED_REPORTED.swap(true, Ordering::Relaxed) {
                tracing::error!(
                    target: "vike_bridge_core::halt",
                    "HALT KILL SWITCH IS NOT WIRED for an exec client: it was built without a \
                     sentinel path, so it watches no file and `touch <project>/settings/state/HALT` \
                     will not stop it. Every live mount must hand its client \
                     `ProcessPaths::halt_path` (docs/ops/kill-switches.md)"
                );
            }
            false
        }
    }
}

#[path = "halt_tests.rs"]
#[cfg(test)]
mod halt_tests;
