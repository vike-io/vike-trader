//! The cancel-then-new MODIFY state machine — pure. It decides, from what the engine's registry says
//! about the OLD order and the NEW (replacement) one, what to send next and when the modify has ended;
//! it sends nothing, reads no clock and touches no registry. The caller that acts on it is `vike-core`'s
//! `runtime/apply/modify.rs`, which observes the two orders at the drain-loop boundary and carries out
//! each [`ModifyAct`](crate::modify::ModifyAct) through the engine's ordinary submit and cancel paths.
//!
//! # Why a level-triggered machine
//!
//! It is handed the CURRENT status of both orders on every pass instead of reacting to events, so a
//! lost, reordered or late event cannot wedge it: the same pass that would have followed the event
//! follows the status. The one thing events cannot say, that nothing happened, is a clock the caller
//! passes in (`now_ms`).
//!
//! # The two orderings
//!
//! * [`ModifyPlacement::NewFirst`](crate::modify::ModifyPlacement::NewFirst) — a REDUCE-ONLY trigger order (a protective stop). The new one is placed
//!   first and the old one is cancelled once the new one is ANSWERED, so the position is never without a
//!   stop. Two reduce-only orders cannot close more than the position holds (the venue clips the second),
//!   so the overlap cannot over-close; if one of the two fills during the overlap the other is cancelled
//!   (the first to fill wins).
//! * [`ModifyPlacement::CancelFirst`](crate::modify::ModifyPlacement::CancelFirst) — everything else (a limit order, an entry stop): the old one is
//!   cancelled, and only when the venue says it is gone is the new one placed. A limit order loses its
//!   place in the queue; an entry stop has a moment with neither. A fill that beats the cancel ends the
//!   modify (nothing is placed twice).
//!
//! Either way a failure leaves the OLD order standing whenever it can (`ModifyEnd::old_stands`), and says why in
//! words ([`ModifyEnd::words`](crate::modify::ModifyEnd::words)); the one failure that cannot is the refusal of the new order after the old one
//! was cancelled, and its words say the order is GONE.

use vike_model::{OrderRequest, OrderStatus};

/// How long the venue may take to answer the NEW order before the modify gives up on it.
pub const PLACE_WAIT_MS: i64 = 30_000;
/// How long the venue may take to confirm the cancel of the OLD order before the modify says so.
pub const CANCEL_WAIT_MS: i64 = 15_000;
/// A cancel-first modify whose cancel is still unconfirmed after this long is dropped (the order is
/// said to STAND; if the cancel lands later the order is gone and the words said so).
pub const CANCEL_GIVE_UP_MS: i64 = 600_000;

/// What the registry says about one order, reduced to what the machine needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifyOrderStatus {
    /// Not in the registry (never placed here, or already swept away as terminal).
    Unknown,
    /// Sent, not answered yet (INITIALIZED, SUBMITTED).
    Pending,
    /// Answered and resting (ACCEPTED, TRIGGERED, PENDING_CANCEL, the emulated and released states).
    Resting,
    /// PARTIALLY_FILLED: resting with some of it executed.
    Partly,
    /// FILLED.
    Filled,
    /// CANCELED, EXPIRED, LIQUIDATED: ended without executing in full.
    Gone,
    /// REJECTED, DENIED: the venue (or the gate) refused it.
    Refused,
}

impl ModifyOrderStatus {
    /// Reduce a registry status (`None` = not in the registry).
    #[must_use]
    pub fn of(status: Option<OrderStatus>) -> ModifyOrderStatus {
        match status {
            None => ModifyOrderStatus::Unknown,
            Some(OrderStatus::Initialized | OrderStatus::Submitted) => ModifyOrderStatus::Pending,
            Some(
                OrderStatus::Accepted
                | OrderStatus::Triggered
                | OrderStatus::PendingCancel
                | OrderStatus::Emulated
                | OrderStatus::Released,
            ) => ModifyOrderStatus::Resting,
            Some(OrderStatus::PartiallyFilled) => ModifyOrderStatus::Partly,
            Some(OrderStatus::Filled) => ModifyOrderStatus::Filled,
            Some(OrderStatus::Canceled | OrderStatus::Expired | OrderStatus::Liquidated) => {
                ModifyOrderStatus::Gone
            }
            Some(OrderStatus::Rejected | OrderStatus::Denied) => ModifyOrderStatus::Refused,
        }
    }

    /// Still on its way to being, or being, at the venue.
    fn alive(self) -> bool {
        matches!(
            self,
            ModifyOrderStatus::Pending | ModifyOrderStatus::Resting | ModifyOrderStatus::Partly
        )
    }

    /// Answered by the venue and in force, or already executed.
    fn in_force(self) -> bool {
        matches!(
            self,
            ModifyOrderStatus::Resting | ModifyOrderStatus::Partly | ModifyOrderStatus::Filled
        )
    }
}

/// Which order goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifyPlacement {
    /// Place the new order, cancel the old one once the new one is answered.
    NewFirst,
    /// Cancel the old order, place the new one once the old one is gone.
    CancelFirst,
}

impl ModifyPlacement {
    /// The ordering for the resting order `req`: a reduce-only trigger order goes NEW-FIRST (never an
    /// unprotected moment); every other kind goes cancel-first.
    #[must_use]
    pub fn of(req: &OrderRequest) -> ModifyPlacement {
        if req.reduce_only && req.order_type.is_trigger() {
            ModifyPlacement::NewFirst
        } else {
            ModifyPlacement::CancelFirst
        }
    }
}

/// What the caller sends this pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifyAct {
    /// Nothing.
    Nothing,
    /// Place the new order now (cancel-first, the old one is gone).
    SubmitNew,
    /// Cancel the old order (new-first, the new one is answered; or the new one ended and the old
    /// must follow).
    CancelOld,
    /// Cancel the new order (the old one ended; the new one is redundant, or it never answered).
    CancelNew,
}

/// A refusal carried inside another as its nested error (`vike_errors::ParamValue::Error`), whose words only a
/// screen's table holds: what [`ModifyEnd::refusal`]'s catalog value carries of the replacement's typed refusal. Its
/// `Display` (a log line's, a ring line's; never a screen's, which renders the error) names it by its id number. It
/// holds the interned handle (8 bytes), not the `ErrorCode` (144): every refusal enum that carries
/// `RefusalExecutionOrder` (a bridge's) stays small.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CarriedError(pub vike_errors::NestedError);

impl vike_errors::AsParam for CarriedError {
    fn as_param(&self) -> vike_errors::ParamValue {
        vike_errors::ParamValue::Error(self.0)
    }
}

impl std::fmt::Display for CarriedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error #{:016x}", self.0.written().id.0)
    }
}

/// How a modify ended. `PartialEq` alone: two endings carry a quantity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModifyEnd {
    /// The new order rests (or already executed) and the old one is gone.
    Replaced,
    /// The venue REFUSED the new order. `old_stands`: new-first (the old order was never touched).
    NewRefused { old_stands: bool },
    /// The venue did not answer the new order within [`PLACE_WAIT_MS`]. `old_stands` as above.
    NewSilent { old_stands: bool },
    /// New-first: the new order is answered but the old one did not confirm its cancel within
    /// [`CANCEL_WAIT_MS`]: BOTH rest.
    OldNotCancelled,
    /// Cancel-first: the cancel was unconfirmed for [`CANCEL_GIVE_UP_MS`]; the modify is dropped.
    CancelUnconfirmed,
    /// Cancel-first, RESUMED by the boot after a restart cut it (`vike_core`'s `runtime/apply/modify.rs`): nothing
    /// proved the old order ended (no terminal, no restore verdict, no venue answer its kind can be trusted for), so
    /// nothing was placed, and whether the old order still rests is not known. Unlike [`Self::CancelUnconfirmed`] no
    /// cancel this process sent is waited for, so the words never say the order stands.
    ResumeUnconfirmed,
    /// Cancel-first, RESUMED after a restart: a cancel WITHDREW the modify before anything proved its old order's end
    /// (`vike_core`'s `OrderStageModify::Resumed`), so nothing was placed, and whether the old order still rests
    /// is for a reconcile pass to tell. Never [`Self::OldGone`]'s "cancelled by someone else": no one saw it end.
    WithdrawnUnproven,
    /// The old order FILLED during the modify; nothing is left to move (a new one, if placed, is
    /// cancelled).
    OldFilled,
    /// The old order was cancelled or expired by someone else during the modify (a new one, if
    /// placed, is cancelled).
    OldGone,
    /// The new order was cancelled or expired on its own (a bracket's sibling filled, say) before the
    /// old one was cancelled; the old one is cancelled too. Cancel-first: the order is gone.
    NewGone,
    /// New-first: the old order is cancelled and the new one is gone as well: nothing rests.
    BothGone,
    /// Cancel-first: the old order is gone (cancelled, expired or liquidated) with `filled` filled, which leaves nothing
    /// of the order to place (what is left is nothing or floors to no whole lot), so nothing was placed (the core's
    /// sizing at send, `vike_core`'s `left_to_place`).
    NothingLeft { filled: f64 },
}

impl ModifyEnd {
    /// `true` when the OLD order is untouched and still resting after this ending.
    #[must_use]
    pub fn old_stands(self) -> bool {
        matches!(
            self,
            ModifyEnd::NewRefused { old_stands: true }
                | ModifyEnd::NewSilent { old_stands: true }
                | ModifyEnd::OldNotCancelled
                | ModifyEnd::CancelUnconfirmed
        )
    }

    /// `true` when the modify did what was asked.
    #[must_use]
    pub fn succeeded(self) -> bool {
        self == ModifyEnd::Replaced
    }

    /// [`Self::words`] of a replacement refused with a TYPED error `inner` (`refusal` a catalog id to name beside it, when
    /// the caller has one; an event carries none, so the core passes `None`): the catalog value whose words a screen renders are those, byte for byte, `inner` carried in it as a
    /// nested error (the core links no catalog to say it). `None` for every ending but [`ModifyEnd::NewRefused`].
    /// Cold: once per refused replacement.
    #[must_use]
    pub fn refusal(
        self,
        (old, new): (&str, &str),
        inner: vike_errors::ErrorCode,
        refusal: Option<&str>,
        gate: Option<vike_model::RefusalOrderDenial>,
    ) -> Option<crate::execution_engine::RefusalExecutionOrder> {
        use crate::execution_engine::RefusalExecutionOrder as R;
        let ModifyEnd::NewRefused { old_stands } = self else { return None };
        let judge = if gate.is_some() { "our risk gate" } else { "the venue" };
        let gate = gate.map_or_else(Box::default, |denial| {
            format!(" [{}]", denial.id().word()).into_boxed_str()
        });
        let inner = CarriedError(vike_errors::NestedError::new(inner));
        let (old, new): (Box<str>, Box<str>) = (old.into(), new.into());
        Some(match (old_stands, refusal.map(Box::<str>::from)) {
            (true, Some(refusal)) => {
                R::ModifyReplacementRefused { judge, new, refusal, inner, gate, old }
            }
            (false, Some(refusal)) => {
                R::ModifyReplacementRefusedGone { old, judge, new, refusal, inner, gate }
            }
            (true, None) => R::ModifyReplacementRefusedBare { judge, new, inner, gate, old },
            (false, None) => R::ModifyReplacementRefusedBareGone { old, judge, new, inner, gate },
        })
    }

    /// The catalog value of every ending but [`ModifyEnd::Replaced`] (`None` for that one), whose replacement carried
    /// no typed refusal ([`Self::refusal`]'s): [`Self::words`]' words with no `reason`, byte for byte, so a failed
    /// modify's event carries an id for each ending and a strategy hears it (never `UNSTATED`). Cold: once per
    /// ended modify.
    #[must_use]
    pub fn ending(
        self,
        (old, new): (&str, &str),
        gate: Option<vike_model::RefusalOrderDenial>,
    ) -> Option<crate::execution_engine::RefusalExecutionOrder> {
        use crate::execution_engine::RefusalExecutionOrder as R;
        let judge = if gate.is_some() { "our risk gate" } else { "the venue" };
        let gate = gate.map_or_else(Box::default, |denial| {
            format!(" [{}]", denial.id().word()).into_boxed_str()
        });
        let placed = !new.is_empty();
        let (old, new): (Box<str>, Box<str>) = (old.into(), new.into());
        Some(match self {
            ModifyEnd::Replaced => return None,
            ModifyEnd::NewRefused { old_stands: true } => {
                R::ModifyReplacementRefusedUnstated { judge, new, gate, old }
            }
            ModifyEnd::NewRefused { old_stands: false } => {
                R::ModifyReplacementRefusedUnstatedGone { old, judge, new, gate }
            }
            ModifyEnd::NewSilent { old_stands: true } => {
                R::ModifyReplacementSilent { new, secs: PLACE_WAIT_MS / 1000, old }
            }
            ModifyEnd::NewSilent { old_stands: false } => {
                R::ModifyReplacementSilentGone { old, new, secs: PLACE_WAIT_MS / 1000 }
            }
            ModifyEnd::OldNotCancelled => {
                R::ModifyOldNotCancelled { new, old, secs: CANCEL_WAIT_MS / 1000 }
            }
            ModifyEnd::CancelUnconfirmed => {
                R::ModifyCancelUnconfirmed { old, secs: CANCEL_GIVE_UP_MS / 1000 }
            }
            ModifyEnd::ResumeUnconfirmed => R::ModifyResumeUnconfirmed { old },
            ModifyEnd::WithdrawnUnproven => R::ModifyWithdrawnUnproven { old },
            ModifyEnd::OldFilled if placed => R::ModifyOldFilledReplacementCancelled { old },
            ModifyEnd::OldFilled => R::ModifyOldFilled { old },
            ModifyEnd::OldGone if placed => R::ModifyOldGoneReplacementCancelled { old },
            ModifyEnd::OldGone => R::ModifyOldGone { old },
            ModifyEnd::NewGone => R::ModifyNewGone { new, old },
            ModifyEnd::BothGone => R::ModifyBothGone { old, new },
            ModifyEnd::NothingLeft { filled } => R::ModifyGoneNothingLeft { old, filled },
        })
    }

    /// The operator's words for this ending. `old` and `new` are the two order client ids (`new` empty
    /// when none was placed), `reason` is words to show for the refusal (an event carries none, so the core passes
    /// `None`; a typed refusal is [`Self::refusal`]'s), and `gate` is our risk gate's
    /// typed refusal when IT, not the venue, refused the replacement: a refused replacement's words name that
    /// judge and the denial's id, so the operator is never sent to the venue for our own gate's verdict. Every
    /// other ending ignores `gate`.
    #[must_use]
    pub fn words(
        self,
        old: &str,
        new: &str,
        reason: Option<&str>,
        gate: Option<vike_model::RefusalOrderDenial>,
    ) -> String {
        let mut why =
            reason.filter(|r| !r.is_empty()).map(|r| format!(" ({r})")).unwrap_or_default();
        if let Some(denial) = gate {
            why.push_str(&format!(" [{}]", denial.id().word()));
        }
        let judge = if gate.is_some() { "our risk gate" } else { "the venue" };
        match self {
            ModifyEnd::Replaced => format!("order {old} was replaced by {new}"),
            ModifyEnd::NewRefused { old_stands: true } => format!(
                "{judge} REFUSED the replacement {new}{why}; the old order {old} STANDS unchanged"
            ),
            ModifyEnd::NewRefused { old_stands: false } => format!(
                "the old order {old} was cancelled but {judge} REFUSED the replacement {new}{why}: \
                 the order is GONE, place it again"
            ),
            ModifyEnd::NewSilent { old_stands: true } => format!(
                "the venue did not answer the replacement {new} within {} s; it is being cancelled and \
                 the old order {old} STANDS unchanged",
                PLACE_WAIT_MS / 1000
            ),
            ModifyEnd::NewSilent { old_stands: false } => format!(
                "the old order {old} was cancelled and the venue has not answered the replacement {new} \
                 within {} s: it may still be placed, check the open orders before placing it again",
                PLACE_WAIT_MS / 1000
            ),
            ModifyEnd::OldNotCancelled => format!(
                "the replacement {new} is in force but the venue did not confirm the cancel of the old \
                 order {old} within {} s: BOTH rest, cancel {old} by hand",
                CANCEL_WAIT_MS / 1000
            ),
            ModifyEnd::CancelUnconfirmed => format!(
                "the venue did not confirm the cancel of {old} for {} s, so nothing was placed and the \
                 order is left as it is; if it is cancelled later it is GONE and must be placed again",
                CANCEL_GIVE_UP_MS / 1000
            ),
            ModifyEnd::ResumeUnconfirmed => format!(
                "a restart cut the move of {old} while its cancel was out, and its end is unconfirmed: nothing was \
                 placed; check the open orders: if {old} still rests it is unchanged, else the order is GONE and must \
                 be placed again"
            ),
            ModifyEnd::WithdrawnUnproven => format!(
                "the move of {old} was withdrawn before its old order's end was proven: nothing was placed; a \
                 reconcile pass will tell whether {old} still rests, or check the open orders: if it does, cancel it \
                 again"
            ),
            ModifyEnd::OldFilled => format!(
                "the order {old} FILLED before it could be changed; nothing is left to move{}",
                if new.is_empty() { "" } else { " and the replacement is being cancelled" }
            ),
            ModifyEnd::OldGone => format!(
                "the order {old} was cancelled by someone else before it could be changed{}",
                if new.is_empty() { "" } else { "; the replacement is being cancelled" }
            ),
            ModifyEnd::NewGone => format!(
                "the replacement {new} ended on its own (cancelled or expired) while {old} was being \
                 moved; {old} is cancelled too, nothing of this order rests"
            ),
            ModifyEnd::BothGone => format!(
                "the old order {old} was cancelled and the replacement {new} is gone as well: NOTHING \
                 of this order rests, place it again"
            ),
            ModifyEnd::NothingLeft { filled } => {
                format!("the order {old} is gone with {filled} filled: nothing is left to place")
            }
        }
    }
}

/// The result of one pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModifyStep {
    /// What to send.
    pub send: ModifyAct,
    /// `Some` when the modify is over (the caller drops the machine after carrying out `send`).
    pub end: Option<ModifyEnd>,
}

impl ModifyStep {
    const WAIT: ModifyStep = ModifyStep { send: ModifyAct::Nothing, end: None };

    fn send(send: ModifyAct) -> ModifyStep {
        ModifyStep { send, end: None }
    }

    fn end(send: ModifyAct, end: ModifyEnd) -> ModifyStep {
        ModifyStep { send, end: Some(end) }
    }
}

/// Where the modify stands. New-first runs `Placing` (the new order is out) then `Cancelling` (the
/// old order's cancel is out); cancel-first runs them the other way round: it BEGINS in `Cancelling`
/// (the cancel is out) and moves to `Placing` once the old order is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Placing,
    Cancelling,
}

/// One modify in flight: an ordering, a phase and the instant the phase began.
#[derive(Debug, Clone)]
pub struct ModifyReplace {
    placement: ModifyPlacement,
    phase: Phase,
    since_ms: i64,
    warned_cancel: bool,
}

impl ModifyReplace {
    /// Begin a modify whose first half (new-first: the new order; cancel-first: the cancel) is being
    /// sent now, at `now_ms`.
    #[must_use]
    pub fn begin(placement: ModifyPlacement, now_ms: i64) -> ModifyReplace {
        let phase = match placement {
            ModifyPlacement::NewFirst => Phase::Placing,
            ModifyPlacement::CancelFirst => Phase::Cancelling,
        };
        ModifyReplace { placement, phase, since_ms: now_ms, warned_cancel: false }
    }

    /// The ordering this modify runs.
    #[must_use]
    pub fn placement(&self) -> ModifyPlacement {
        self.placement
    }

    /// Whether this modify has sent its old order's cancel: a cancel-first one from its start, a new-first one once its
    /// replacement was answered. What a flatten's take reads of where it stands (`vike_core`'s
    /// `runtime/apply/modify_rest.rs`): a new-first old order that stands though its cancel was sent had it refused.
    #[must_use]
    pub fn cancel_sent(&self) -> bool {
        self.placement == ModifyPlacement::CancelFirst || self.phase == Phase::Cancelling
    }

    /// When the cancel of a CANCEL-FIRST modify went out, while it still waits for the old order to be gone (`None`
    /// once its replacement is out, and for a new-first modify): what a restart must keep of it, because the old
    /// order is going and nothing replaces it yet. [`Self::begin`] at that instant resumes it.
    #[must_use]
    pub fn cancelling_since(&self) -> Option<i64> {
        (self.placement == ModifyPlacement::CancelFirst && self.phase == Phase::Cancelling)
            .then_some(self.since_ms)
    }

    /// `true` once a cancel-first modify has waited past [`CANCEL_WAIT_MS`] and said so (the caller
    /// asks it once, to print the advisory once).
    #[must_use]
    pub fn take_cancel_advisory(&mut self, now_ms: i64) -> bool {
        let due = self.placement == ModifyPlacement::CancelFirst
            && self.phase == Phase::Cancelling
            && !self.warned_cancel
            && now_ms.saturating_sub(self.since_ms) > CANCEL_WAIT_MS;
        if due {
            self.warned_cancel = true;
        }
        due
    }

    /// One pass: the registry's view of the `old` and `new` orders at `now_ms`.
    #[must_use]
    pub fn step(
        &mut self,
        old: ModifyOrderStatus,
        new: ModifyOrderStatus,
        now_ms: i64,
    ) -> ModifyStep {
        let waited = now_ms.saturating_sub(self.since_ms);
        match (self.placement, self.phase) {
            // ---- new-first: the new order is out ------------------------------------------------
            (ModifyPlacement::NewFirst, Phase::Placing) => {
                // The old order ended while the new one was being placed: the new one is redundant.
                if old == ModifyOrderStatus::Filled {
                    return ModifyStep::end(cancel_new_if_alive(new), ModifyEnd::OldFilled);
                }
                if !old.alive() {
                    return ModifyStep::end(cancel_new_if_alive(new), ModifyEnd::OldGone);
                }
                match new {
                    ModifyOrderStatus::Refused => ModifyStep::end(
                        ModifyAct::Nothing,
                        ModifyEnd::NewRefused { old_stands: true },
                    ),
                    ModifyOrderStatus::Resting
                    | ModifyOrderStatus::Partly
                    | ModifyOrderStatus::Filled => {
                        self.phase = Phase::Cancelling;
                        self.since_ms = now_ms;
                        ModifyStep::send(ModifyAct::CancelOld)
                    }
                    ModifyOrderStatus::Gone => {
                        ModifyStep::end(ModifyAct::CancelOld, ModifyEnd::NewGone)
                    }
                    ModifyOrderStatus::Pending | ModifyOrderStatus::Unknown
                        if waited > PLACE_WAIT_MS =>
                    {
                        ModifyStep::end(
                            cancel_new_if_alive(new),
                            ModifyEnd::NewSilent { old_stands: true },
                        )
                    }
                    ModifyOrderStatus::Pending | ModifyOrderStatus::Unknown => ModifyStep::WAIT,
                }
            }
            // ---- new-first: the old order's cancel is out ---------------------------------------
            (ModifyPlacement::NewFirst, Phase::Cancelling) => {
                if old == ModifyOrderStatus::Filled {
                    return ModifyStep::end(cancel_new_if_alive(new), ModifyEnd::OldFilled);
                }
                if old == ModifyOrderStatus::Gone || old == ModifyOrderStatus::Unknown {
                    // We cancelled it. Whether the new order still stands decides the ending.
                    return if new.in_force() {
                        ModifyStep::end(ModifyAct::Nothing, ModifyEnd::Replaced)
                    } else {
                        ModifyStep::end(ModifyAct::Nothing, ModifyEnd::BothGone)
                    };
                }
                if !new.in_force() && new != ModifyOrderStatus::Pending {
                    // The new order ended on its own while the old one still rests: the old one
                    // follows (the pair is one logical order).
                    return ModifyStep::end(ModifyAct::CancelOld, ModifyEnd::NewGone);
                }
                if waited > CANCEL_WAIT_MS {
                    return ModifyStep::end(ModifyAct::Nothing, ModifyEnd::OldNotCancelled);
                }
                ModifyStep::WAIT
            }
            // ---- cancel-first: the cancel is out ------------------------------------------------
            (ModifyPlacement::CancelFirst, Phase::Cancelling) => match old {
                ModifyOrderStatus::Gone | ModifyOrderStatus::Unknown => {
                    self.phase = Phase::Placing;
                    self.since_ms = now_ms;
                    ModifyStep::send(ModifyAct::SubmitNew)
                }
                ModifyOrderStatus::Filled => {
                    ModifyStep::end(ModifyAct::Nothing, ModifyEnd::OldFilled)
                }
                ModifyOrderStatus::Refused => {
                    ModifyStep::end(ModifyAct::Nothing, ModifyEnd::OldGone)
                }
                ModifyOrderStatus::Pending
                | ModifyOrderStatus::Resting
                | ModifyOrderStatus::Partly
                    if waited > CANCEL_GIVE_UP_MS =>
                {
                    ModifyStep::end(ModifyAct::Nothing, ModifyEnd::CancelUnconfirmed)
                }
                ModifyOrderStatus::Pending
                | ModifyOrderStatus::Resting
                | ModifyOrderStatus::Partly => ModifyStep::WAIT,
            },
            // ---- cancel-first: the new order is out ---------------------------------------------
            (ModifyPlacement::CancelFirst, Phase::Placing) => match new {
                ModifyOrderStatus::Resting
                | ModifyOrderStatus::Partly
                | ModifyOrderStatus::Filled => {
                    ModifyStep::end(ModifyAct::Nothing, ModifyEnd::Replaced)
                }
                ModifyOrderStatus::Refused => {
                    ModifyStep::end(ModifyAct::Nothing, ModifyEnd::NewRefused { old_stands: false })
                }
                ModifyOrderStatus::Gone => ModifyStep::end(ModifyAct::Nothing, ModifyEnd::NewGone),
                ModifyOrderStatus::Pending | ModifyOrderStatus::Unknown
                    if waited > PLACE_WAIT_MS =>
                {
                    ModifyStep::end(ModifyAct::Nothing, ModifyEnd::NewSilent { old_stands: false })
                }
                ModifyOrderStatus::Pending | ModifyOrderStatus::Unknown => ModifyStep::WAIT,
            },
        }
    }
}

/// Cancel the new order only while it can still be at the venue.
fn cancel_new_if_alive(new: ModifyOrderStatus) -> ModifyAct {
    if new.alive() { ModifyAct::CancelNew } else { ModifyAct::Nothing }
}

#[path = "modify_tests.rs"]
#[cfg(test)]
mod modify_tests;
