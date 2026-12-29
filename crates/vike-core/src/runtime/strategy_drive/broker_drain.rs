//! The `LiveBroker` drain's root page. The role is three files: this page (its contract, below, the types both sides
//! read, `DrainVenue`, `OpeningHold` and `DrainAt`, the macro both expand, `lower_drained_submission`, and a test's
//! counter, `DRAINED_PLAIN`), `crates/vike-core/src/runtime/hot/broker_drain.rs` (the backtest path, every step and
//! order of a usual run: `drain_broker`, the fast path `drain_submission_alone`, the one body `drain_submission` and
//! its lowering `lower_drained_submit`) and `crates/vike-core/src/runtime/cold/broker_drain.rs` (the rest: the general
//! drain `drain_buffered_general`, the refusals, the leverage cap, the account rules of `[risk]`, the journaled and
//! told lowerings and the lookups of a mount by its order, fill or strategy).
//!
//! The `LiveBroker` drain: an intent's symbol and venue, the order a strategy's id names, and the apply.
//!
//! **A strategy addresses its orders by the id its placing verb returned, never by text** (decision 0313): a submit
//! carries its id and its label; the lowering files the order client id it mints under the id
//! (`CoreThread::own_order`), and a modify or a cancel finds the order by `(mount, id)` in the core's id index
//! (`crate::runtime::order_facts`). Every refusal of a placing verb is heard as `Denied` under its id. The label is
//! words for people: it rides to the ownership line and is compared nowhere.
//!
//! **A hook that buffered ONE submission and nothing past it (most that place) drains on a fast path**
//! (`CoreThread::drain_submission_alone`): the general drain's opening, its one body per submission (every refusal in
//! its order) and the same lowering, without the general drain's loop and lanes and, on a core with no journal, without
//! the dispatcher a submit's lowering passes through (`CoreThread::lower_drained_submit`). Every rule is the one
//! body's; a white-box test drives each case through both drains and compares what each leaves.
//!
//! **A PLAIN order forks ONCE, at the fast path's door** (the plain order path, the owner's order of 2026-12-25;
//! `CoreThread::drain_submission_alone`): a market order or a limit at a finite price, `Gtc`, with no term, takes the
//! `PLAIN` copy of the one body (`CoreThread::drain_submission`) and of its lowering (`hot/submit.rs`'s
//! `lower_submit_as`), where every question an order KIND brings is the constant `false`: one source, no second
//! spelling, and a debug build asserts each skipped answer. Its reduce-only flag is the fork's word (`REDUCE_ONLY`): a
//! plain order that is not reduce-only reads none, and a reduce-only MARKET order (a strategy's market close) takes the
//! copy that judges the flag wherever the body that is not `PLAIN` does. Every other row (a reduce-only limit among
//! them), and every row of the general drain, takes the body as it was.
//!
//! **The ACCOUNT RULES of `[risk]` cut or refuse a strategy's OPENING verb at the drain, after the leverage cap and BEFORE the
//! mint and the journal** (`CoreConfig::account_rules`, `vike_model::AccountRules`: the open-risk ceiling and the drawdown size
//! cut; the rules are `vike_risk::account_rules`', the gather is `crates/vike-core/src/runtime/cold/broker_drain.rs`'s
//! `account_rules_share`). The journal carries the order as it was cut, so a replay re-applies it with no new record, and the
//! pre-trade gate is unchanged. With no rule a submission tests one flag, the leverage cap's too (`DrainAt::late`), and
//! goes out as it always did; every judge is `#[cold] #[inline(never)]`, once per opening verb. The drawdown is the
//! MOUNT's own (its budget attribution, read only), its peak in
//! `CoreCold::mount_pnl_peaks`, raised by the mount's opening verbs and the risk clock and carried by every `Snapshot`
//! (`vike_journal::JournalRecord::Snapshot`'s `mount_pnl_peaks`), restored at boot so a restart never relaxes the cut. The
//! open risk counts EVERY resting opening order (the registry's, the held releases, emulated parents' unsent remainders, the
//! core's opening arms, resting combos leg by leg). The strategy hears a cut by its own hook, `vike_model::Strategy::on_order_resized`
//! (the order's id, the size asked, the size sent; never an order event, never published to the bus or journaled): the cut
//! queues it (`CoreCold::resizes_due`) and sets `RARE_STATUS_TELL` (the flag `status_tell_pending`, a bit of the core's `rare` word that every hook, order event and fill already
//! reads), so the status tell calls it (`cold/broker_drain.rs`'s `tell_resizes`), before the order's first event, never in the
//! drain. A 9th `OrderEventKind` variant cost the fills pump +9 instr an order in every form (F0 of 2026-12-20). The ring
//! says `order.account_rule_reduced`, and `CoreSnapshot::orders_reduced` counts. An operator's order passes no drain and is never cut. Suite:
//! `runtime/tests/safe_state/account_rules.rs`.

#[cfg(test)]
thread_local! {
    /// How many rows this thread's drains sent down the PLAIN copy of the fast path
    /// (`CoreThread::drain_submission_alone`'s fork): a white-box test's proof that a plain order took it and no other
    /// row did, read and reset by `CoreThread::drained_plain`. A thread's own, as a test's cores are.
    pub(in crate::runtime) static DRAINED_PLAIN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// **The venue of a drain's series** (`CoreThread::drain_broker`), named by what the caller holds and read on the
/// drain's slow path only, so a quiet step or delivery reads none.
#[derive(Clone, Copy)]
pub(in crate::runtime) enum DrainVenue {
    /// The mount's own: every hook step (each lane steps a mount on its own venue, `Audience`), on the slot's step
    /// broker.
    Mount,
    /// The mount's own, from a hook broker lent for the hook (`CoreThread::lend_broker`), not the slot's step broker:
    /// the one return whose id counter that broker does not hold yet (`CoreThread::take_back_order_ids`).
    Lent,
    /// The mount's own, from a BAR STEP of engine `engine` (`step_mount_on_bar_over`), whose broker holds the equity it
    /// was lent (written after its call where it was valued on demand, `StepEquity`, NaN where it was not asked): the
    /// drain keeps that equity with its key for the order events its orders raise (`CoreHot::step_equity`).
    Step(usize),
    /// The venue an order event names (`OrderEventOut::venue`).
    Of(vike_model::Venue),
    /// The venue of the engine a fill folded on: `(engine, the fill's venue)`.
    Fill(usize, vike_model::Venue),
}

/// **Why a mount's OPENING orders are refused at the drain**, each by name, while a covered reduce, a cancel, a
/// modify and a mass cancel pass (`CoreThread::opens_on_mount` is what opens): one per drain, read once.
#[derive(Debug, Clone, Copy)]
pub(in crate::runtime) enum OpeningHold {
    /// An input of the mount is stale (decision 0271, `CoreThread::input_hold`).
    Stale(crate::runtime::inputs::StaleInput),
    /// The mount's not-active policy `stop` stopped it (decision 0305, `crates/vike-core/src/runtime/mount/mount_policy.rs`):
    /// what it still sends (its `on_stop`'s orders, a sandboxed mount's late answer) may close, never open.
    Stopped,
    /// The mount's step is HELD for a bar of its set (decision 0307 as amended 2026-12-13, `runtime/moment.rs`'s
    /// `HeldStep`): what a lane still drains while it waits (an `on_fill`, a tick, a timer) may close, never open.
    Awaiting,
}

/// **What every submission of one drain is judged at** (`CoreThread::drain_submission`), read once per drain
/// (`CoreThread::drain_at`).
#[derive(Clone, Copy)]
pub(in crate::runtime) struct DrainAt {
    pub(in crate::runtime) mount_index: usize,
    /// The drain's venue (`CoreThread::drain_opening`'s).
    pub(in crate::runtime) venue: vike_model::Venue,
    /// The drain series' key.
    pub(in crate::runtime) symbol: vike_marketdata::Symbol,
    pub(in crate::runtime) now: i64,
    /// Why the mount's opening orders are refused, if they are.
    pub(in crate::runtime) hold: Option<OpeningHold>,
    /// Whether a submission meets a judge past the trading status ([`CoreThread::drain_submission_late`]): the
    /// leverage cap (`MountBudget::max_leverage`) or an account rule of `[risk]` (`CoreConfig::account_rules`). One flag, so the
    /// plain submission's line tests one byte.
    pub(in crate::runtime) late: bool,
}

/// **A drained submission's request and its lowering** (the tail of `CoreThread::drain_submission` and of its
/// late judges' arm `CoreThread::drain_submission_late`), spelled once: `$sent` the quantity it goes out with,
/// `$spare` the box the request is written into (the core's spare one, else a default one: each arm spells its own
/// fallback), `$lower` the lowering, given the request as `$req` and the ownership row as `$owned`. A macro, not a
/// method: each arm writes the request straight from the row it holds, so the fast path moves nothing it did not move
/// before (a method taking the row by value or by reference cost it 18 to 30 instructions an order, measured
/// 2026-12-20).
///
/// `$plain` (each arm's `PLAIN` const): the row is a PLAIN order (`CoreThread::drain_submission`'s `PLAIN`), so every
/// field an order kind brings (the trigger, the trail and its offset, the lifetime and its expiry, the release, the
/// attributes wave's terms, the peg, the visible size) is written as the CONSTANT a plain row holds there, with no read
/// of the row or its terms, and the reduce-only flag as `$reduce_only` (each arm's `REDUCE_ONLY` const, the fork's
/// word). The box is the last order's, of any kind, so each of those fields is still written (trap: a recycled box),
/// and the arm asserts, in a debug build, that the row holds those constants.
macro_rules! lower_drained_submission {
    ($core:ident, $s:ident, $t:ident, $sent:expr, $mount_index:ident, $ven:ident, $symbol_name:ident, $now:ident,
     $plain:expr, $reduce_only:expr, $spare:expr, |$req:ident, $owned:ident| $lower:expr) => {{
            // A leg the strategy names by its account (`SYMBOL@venue/LABEL`, decision 0293) is sent by its
            // symbol and carries its account, which routes it; every other name is sent as named (the resolved
            // name itself, its last read): `leg_order_target`'s rule, the resolved name's handle or the leg's symbol
            // interned where the leg was declared (`MountLeg::symbol_key`). With `ven` it is what the lowering reads
            // the order by (`submit_names`). The request is written into the box the last one sent came back in
            // (`CoreHot::spare_request`): a submit allocates no box once the first is sent.
            let mut req = $spare;
            let (key, account) = $core.leg_order_target($mount_index, $symbol_name);
            {
                // Written field by field into that box, straight from the drained row: no request is built beside
                // it and copied over. Every field is named (no `..`), so a field `OrderRequest` gains cannot ride over
                // from the order the box last carried; its two lists are emptied in place. ⚠ The fast path's lowering
                // skips the steps an empty id and no link make moot (`lower_submit`'s `DRAINED`, which asserts both).
                let OrderRequest {
                    order_client_id,
                    venue: req_venue,
                    symbol: req_symbol,
                    account: req_account,
                    side,
                    qty,
                    order_type,
                    price,
                    trigger_price,
                    trail,
                    limit_offset,
                    reduce_only,
                    time_in_force,
                    gtd_expiry,
                    release,
                    attributes,
                    trail_percent,
                    adjust,
                    peg,
                    display_quantity,
                    timestamp,
                    parent_order_id,
                    linked_order_ids,
                    order_list_id,
                    contingency_type,
                    weight,
                    stop,
                    extreme,
                    on_close,
                    combo_legs,
                    margin_mode,
                    trigger_by,
                    data_delay,
                } = &mut *req;
                *order_client_id = OrderIdKey::EMPTY;
                (*req_venue, *req_symbol, *req_account) = ($ven, key, account);
                (*side, *qty, *order_type) = ($s.side, $sent, $s.order_type);
                // Each kind field below: a PLAIN row's constant (`$plain`, the macro's doc), else the row's own.
                (*price, *trigger_price) = ($s.price, if $plain { None } else { $s.trigger });
                // a trailing kind's distance and a trailing-limit's offset; `None` for every other verb
                (*trail, *limit_offset) = if $plain { (None, None) } else { ($t.trail, $t.limit_offset) };
                *reduce_only = if $plain { $reduce_only } else { $s.reduce_only };
                // the lifetime the strategy named (order cadence, not message cadence): `Gtc` for every
                // verb that names none, i.e. the request as it always was
                (*time_in_force, *gtd_expiry) = if $plain {
                    (vike_model::TimeInForce::Gtc, None)
                } else {
                    ($s.time_in_force, $t.gtd_expiry)
                };
                // held by the core until it holds (`held_release.rs`); `None` for every other verb
                *release = if $plain { None } else { $t.release };
                // the attributes wave's terms (`LiveBrokerState::submit_limit_attributed`,
                // `submit_trailing_take_profit`, `submit_trailing_percent`, `submit_stop_adjustable`)
                (*attributes, *trail_percent, *adjust) =
                    if $plain { (None, None, None) } else { ($t.attributes, $t.trail_percent, $t.adjust) };
                // a pegged order's peg and a limit's visible size (`OrderBroker::place`'s working kinds), emulated where
                // the venue holds neither (decision 0275)
                (*peg, *display_quantity) = if $plain { (None, None) } else { ($t.peg, $t.display_quantity) };
                *timestamp = $now;
                // what a strategy's single order never carries, each at its default
                (*parent_order_id, *order_list_id, *contingency_type) = (None, None, None);
                linked_order_ids.clear();
                combo_legs.clear();
                (*weight, *stop, *extreme, *on_close) = (0.0, None, None, false);
                (*margin_mode, *trigger_by, *data_delay) = (None, None, None);
            }
            // The id and the label ride into the ownership record (`own_order_client_id`), which files the order under
            // the id in the mount's index (keyed by the BUFFERING mount: two mounts' id 1 are two orders), so a restart
            // can restore it. With no ownership line to write, the order comes back by its number alone
            // (`submit_by_number`): its name is not copied to be returned (a close hold files the number, `closing_ids`).
            $core.hot.submit_by_number = $core.rare & RARE_ORDER_OWNERS == 0;
            $core.hot.submit_names = Some(($ven, key));
            let $owned = $s.id.map(|id| (id, $s.label.as_str()));
            let $req = req;
            $lower;
            // a submit that took no lowering (refused before one) leaves them set: nothing else may read them
            $core.hot.submit_by_number = false;
            $core.hot.submit_names = None;
    }};
}

// the path the two halves name the macro by (`hot/broker_drain.rs`, `cold/broker_drain.rs`)
pub(in crate::runtime) use lower_drained_submission;
