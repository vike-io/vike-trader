//! HOT: runs on every order of a usual run (`lower_submit`); kept whole: no split without an F0.
//! The venue-facing submit tail (`submit_resolved`) and the synthesized capability refusal, plus
//! the submit arms of `apply_intent_routed` — `Submit`, `SubmitBatch` and `Bracket`, one method
//! each — and the minted-submit journal write three of the four minting sites share
//! (`journal_minted_submit`; `lower_combo` is the third).
//!
//! `apply/submit.rs`'s `journal_minted_submit` is the one minted-submit journal write shared by Submit,
//! SubmitBatch and `lower_combo`. `lower_bracket` keeps its own on purpose: it resolves one route key for
//! three legs inside one journal borrow, and a per-leg helper call would resolve and allocate it three
//! times on a labelled engine. Do not "dedupe" it. `lower_bracket` opens with `lower_submit`'s account step: a spec that NAMES its
//! account (`OrderBracket.account`) resolves through `route_for_payload_account` BEFORE the ambiguity gate, an unheld account is
//! refused by name (`unheld_account_refusal("bracket", ..)`, said with its group twin by `note_group_unminted`) before anything is minted, and `None` short-circuits, so a mounted strategy's bracket and every
//! spec written before the field take the path they always took (per command, never on the fold).
//!
//! **`lower_bracket`'s capability preflight is ATOMIC and now reads each leg's `reduce_only` against the row's
//! `VenueCapabilities::reduce_only_kinds`** (`crates/vike-venues/src/venue_caps.rs`'s `preflight_order_at`, `PreflightDeny::ReduceOnly`).
//! The exits are held until the entry fills and `submit_resolved` never preflights a released child again, so this is the ONLY
//! place a venue that cannot rest a reduce-only stop or limit is told before the entry is sent. A
//! refusal registers all three legs `Rejected`, sends nothing, holds nothing; the culprit's `OrderRejected` carries the preflight's
//! `error`, every sibling's the typed `RefusalCoreOrder::BracketSibling` (`order.bracket.sibling_refused`), and the log names each sibling
//! `BRACKET_ATOMIC_REFUSED: culprit=<order client id> leg=<entry|stop_loss|take_profit> venue=<venue>` (`BRACKET_LEGS` in
//! `crates/vike-core/src/runtime/apply/submit.rs`, in `build_bracket`'s order), plus one `bracket for <venue> REFUSED WHOLE`
//! line on the recent-events ring. What the row cannot see (the account's mode, the instrument class, the open size) is still
//! refused by the adapter after the entry.

use super::*;
use vike_model::orders::client_id::{OrderClientIdLegRole, OrderClientIdStem};
use vike_model::{OrderGroupKind, OrderGroupVerdict, RefusalOrderGroup};

/// The three legs of a bracket in the order `build_bracket` returns them, as the refusal words
/// name them.
const BRACKET_LEGS: [&str; 3] = ["entry", "stop_loss", "take_profit"];

/// **Whether a batch leg takes no step of the single submit's but the plain ones** (the owner's A4 of 2026-11-29: a
/// batch's leg is judged as its own submit, `OrderIntent::preflight_form`'s `EachLeg`). `lower_submit` holds a leg with
/// a release (`held_release.rs`), holds or places linked a leg with a contingency link and judges a lone OUO leg by its
/// list's rule, may EMULATE a pegged or visible-size order (`vike_venues::emulation_of`) and may hold a reduce-only
/// trigger order itself (`arm_core_held_stop`); the batch's one call takes none of those steps, so a batch with such a
/// leg goes leg by leg through the single submit. Field tests only: per leg of a batch, a command and not a message.
fn batch_leg_is_plain(r: &OrderRequest) -> bool {
    r.release.is_none()
        && !super::has_contingency_links(r)
        && r.order_type != vike_model::OrderType::Pegged
        && r.display_quantity.is_none()
        && !(r.reduce_only && r.order_type.is_trigger())
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Submit ONE resolved request to its engine — the venue-facing tail shared by the plain
    /// `Submit`/`Bracket` paths and the OTO-child RELEASE: route by venue, stamp the clock,
    /// `submit_order` (gate → register → `client.submit`), drain the outbox to the bus. It does NOT
    /// touch the contingency book (the caller owns that) and does NOT re-run the capability preflight
    /// (a released child was preflighted atomically with its bracket before it was ever held). The
    /// order client id is the caller's; nothing is returned.
    pub(crate) fn submit_resolved(&mut self, req: &OrderRequest, now: i64) {
        // Released to the venue as a PLAIN order — the core keeps the OTO/OCO linkage in its book,
        // so the venue (or an OCO-enforcing paper client) must not re-interpret it. Stripping is
        // what makes the release land as a normal resting order rather than being re-held by a
        // client that also enforces OTO. See `strip_contingency_links`.
        let req = strip_contingency_links(req.clone());
        // ⚠ THE ORDER'S OWN ENGINE FIRST, and only then its venue string. This order was ROUTED
        // once already, when it was submitted and held (`apply_intent_routed` recorded the index in
        // `order_client_id_venue` for every non-primary engine), and re-deriving it from `req.venue` would
        // send a labelled account's held OTO child to that venue's DEFAULT account on release — the
        // one moment in an order's life when the caller that knew the account is long gone.
        //
        // ⚠ **§5.1 of the account-routing spec names THIS fallback as a Class-A site, and Stage 1
        // deliberately leaves it in place. The argument, written here so the next reader does not
        // have to re-derive it:**
        //
        // * the fallback is REACHED — the insert below is gated on `engine_index != 0`, so an order routed
        //   to engine 0 records nothing and comes back through the venue string on release. But a row of
        //   `order_client_id_venue` is retired only after its order ENDED (`prune_terminal_order_client_ids`), and a
        //   held child has not, so an order routed to a NON-zero engine keeps its exact index while it can
        //   be released and never reaches the fallback at all. A labelled account's held child is therefore routed by its
        //   recorded index, which is the hazard the paragraph above describes and it does not fire;
        // * what remains is an order whose routing WAS engine 0, re-deriving `sole_account_of` —
        //   which answers engine 0 too wherever engine 0 is its own venue's default account. That is
        //   the shape the mount fan-out produces: `vike_tradehub_core::accounts_to_run` keeps the default
        //   account FIRST and its own doc calls that ordering load-bearing.
        //
        // **A refusal here would also point the wrong way under §4.5.** A released OTO child is the
        // protective leg of a bracket — risk-REDUCING — and dropping it would leave a filled entry
        // with no exit, which is the trading-halt failure that law exists to prevent. The §5.1
        // repair is to make the fallback IMPOSSIBLE rather than to refuse at it, and the honest
        // version of that (recording `order_client_id_venue` for engine 0 as well) grows a map entry on every
        // single-account submit — a change to the single-account path, which is the one thing this
        // stage may not make.
        //
        // ⚠ **That last sentence used to end "It belongs with Stage 2's wire key", and that stage
        // HAS since arrived — by another route, and it brought the PERMISSION with it.** The ORDER
        // PAYLOAD names the account (`OrderRequest::account`) instead of the misroute spec's wire
        // key, and the order-payload spec's §2 quotes this very comment before answering it: *"This
        // is that stage, so it may make it."* So "the one thing this stage may not make" is no
        // longer the obstacle — the licence is granted. RE-MEASURED here on 2026-09-25, what is
        // left is a COST and a REACH problem rather than a rule:
        //
        // * the COST is unchanged, and paying it WOULD work for this function. `order_client_id_venue` is
        //   INSERT-ONLY — nothing in this crate removes, clears or retains it — so dropping the
        //   `engine_index != 0` guard turns a map that stays EMPTY for the life of every single-account
        //   process into one that grows an entry per submit and never sheds one. Every order client id this
        //   function can be handed was minted by the `Submit` or `Bracket` arm above, so with the
        //   guard gone the lookup always hits and the tail below really does become unreachable.
        //   An unbounded per-submit allocation on the commonest deployment is the price, and it is
        //   why this is a decision rather than a tidy-up;
        // * gating the insert on `RARE_MULTI_ACCOUNT` instead costs nothing and keeps the
        //   single-account path byte-identical — but it buys a WEAKER property than stage 4 asks
        //   for. The fallback becomes unreached on a multi-account box and merely PROVABLY EXACT on
        //   a single-account one (one engine per venue there, so `sole_account_of` cannot answer
        //   wrong). The `unwrap_or(0)` still has to be spelled, so the guarantee stays a prose
        //   argument rather than a type — which is precisely what "structurally impossible" asks to
        //   stop relying on;
        // * a third route — resolving `req.account` here the way the `Submit` arm does — cannot
        //   work at all. A bracket's protective legs are built by `vike_model::build_bracket`, and a
        //   MOUNTED strategy's `OrderBracket` names no account (its route is the mount's engine), so
        //   exactly the orders this fallback exists for arrive with `account: None` by construction
        //   (a spec that names one is resolved in `lower_bracket` and recorded in `order_client_id_venue`);
        // * and NONE of the three reaches the OTHER `order_client_id_venue` fallbacks. The `Cancel` /
        //   `CancelBatch` / `Modify` / `Confirm` arms, and `dispatch_applied_fills`, take a bare
        //   order client id off the wire or off a fill — a caller may always name one this process never
        //   placed — so no submit-time insert can make those total. Making them structural means a
        //   refusal, i.e. a behaviour change on four operator verbs, which stage 4's "safe to stop:
        //   yes" does not license.
        //
        // ⚠ What the payload DID change is the reach of the argument's first bullet above, and it
        // holds: a request naming an account is resolved by
        // [`CoreThread::route_for_payload_account`] BEFORE
        // the insert below, so a labelled book is a non-zero index and IS recorded.
        //
        // ⚠ **CORRECTED: a labelled account CAN be engine 0**, which this paragraph used to deny
        // ("engine 0 is that venue's DEFAULT"). The node puts every running DEFAULT engine first and the
        // labelled ones after, so engine 0 is labelled exactly when no default account runs at boot
        // (decisions 0156 and 0172), and a default started later (`add_engine_hot`) lands at a higher
        // index. [`CoreThread::order_client_id_row_needed`] records an engine-0 order on such a node, so
        // `lower_submit`, the batch arm and `lower_combo` never reach this fallback for it.
        //
        // ⚠ **RULED 2026-09-26: LEAVE IT.** The argument above (re-measured 2026-09-25, #2170) is
        // the full case, and this is the verdict on it rather than another re-measurement — written
        // here so the next reader does not mistake a true argument for an open question.
        // The payload plane already closed the path that mattered: a labelled order is routed and
        // recorded correctly, never through this fallback. What paying the cost would still buy is
        // narrower than it looks — only the unlabelled bracket-leg residual, already exact on a
        // single-account box — against an unbounded, never-shed `order_client_id_venue` entry per submit,
        // forever, on the path that keeps that map EMPTY today. Not worth it. **Reopens if
        // `order_client_id_venue` ever gains bounded or evicted storage** (an entry retired on the order's own
        // terminal event, say) — that would make the same repair free instead of unbounded, and the
        // decision above would need re-arguing rather than re-affirming.
        //
        // ⚠ **That condition is MET since 2026-11-24**: a row retires `ORDER_CLIENT_ID_PRUNE_LINGER_MS` after its order
        // ended (`prune_terminal_order_client_ids`), so the "INSERT-ONLY" bullet above no longer holds and the
        // repair would cost a row per order in that window, not per order ever. Nothing on this path changed
        // with it, and the verdict is not re-argued here.
        //
        // The chain itself — `order_client_id_venue`, then the venue's sole-account engine, then engine 0 — is
        // spelled ONCE, in `CoreThread::held_release_engine`, because the account-scoped
        // mass-cancel must attribute a held exit to exactly the book this line releases it onto.
        let engine_index = self.held_release_engine(req.order_client_id, req.venue);
        // The exit was numbered when its bracket was lowered (one hash: a release, per exit, never per message), found
        // by its key
        let slot = if engine_index != 0 {
            Some(self.set_row_of_key(req.order_client_id, engine_index))
        } else {
            self.hot.orders.id_on_key(engine_index, req.order_client_id)
        };
        // A release onto a stopped account, or the placeholder of one that did not start, is refused terminally as
        // every other submit path refuses it: its no-op client would leave it `Submitted` for ever, heard by no one.
        if self.refuse_for_stopped_account(engine_index, &req, now) {
            return;
        }
        self.engine_mut(engine_index).now_ms = now;
        let mut outbox = EventBusOutbox::default();
        self.engine_mut(engine_index).submit_order_as(&req, slot, now, &mut outbox);
        // Drive the outbox contingency-aware: a released exit vetoed by the RiskGate at arm-time
        // (`OrderDenied`) must clean its own now-stale book entry (`drive_contingency_on_terminal`),
        // not linger active-but-dead. No children to cascade (an exit is a leaf); the surviving OCO
        // sibling is kept or canceled per `CoreConfig::oco_cancel_sibling_on_dead_exit` (keep is the
        // default — see `drive_contingency_on_terminal`).
        if self.rare & RARE_EXECUTION_REPORTS != 0 {
            self.report_submitted(engine_index, std::slice::from_ref(&req));
        }
        self.publish_and_drive_outbox(engine_index, outbox, now, std::slice::from_ref(&req));
    }

    /// Synthesize the TERMINAL refusal lifecycle for an order the capability preflight
    /// ([`vike_venues::preflight_order`]) refused — the exact event shape of the Combo arm's
    /// `supports_combo` rejection: register the order so the FSM has an entry to advance, then
    /// `OrderSubmitted` → `OrderRejected`. No order may silently vanish, and there is no venue client on the other
    /// side of a refusal, so the core emits the whole lifecycle itself. Per-ORDER log + note — off the fold path.
    ///
    /// `refused` is the refusal's words (`CATEGORY_CONDITION: key=value`, e.g. `TIF_UNSUPPORTED: tif=Fok venue=ig`),
    /// said by the log line and the note only, and its `error` where a catalog value states it (the preflight's own
    /// refusal): an event carries no words, so a sibling leg refused for its culprit carries neither.
    pub(crate) fn synthesize_capability_reject(
        &mut self,
        engine_index: usize,
        req: &vike_model::OrderRequest,
        refused: (&str, Option<vike_errors::ErrorCode>),
        now: i64,
    ) {
        let slot = self.hot.orders.id_on_key(engine_index, req.order_client_id);
        self.synthesize_capability_reject_as(engine_index, req, refused, now, slot);
    }

    /// [`Self::synthesize_capability_reject`] of an order the lowering numbered `slot` already (`lower_submit`'s): its
    /// registration and its two events go by the number, so no name is asked (plan D's N2). `error` is the refusal as
    /// it travels (decision 0319), set by a site whose words are a catalog value's (`checked_error()`); the event
    /// carries no words, which the log line still says (SPEC_NO_TEXT §5). The ring says it by the `OrderRejected`
    /// line's twin alone, which carries `error`, so every caller passes one.
    pub(crate) fn synthesize_capability_reject_as(
        &mut self,
        engine_index: usize,
        req: &vike_model::OrderRequest,
        (reason, error): (&str, Option<vike_errors::ErrorCode>),
        now: i64,
        slot: Option<vike_execution::OrderCoreId>,
    ) {
        tracing::warn!(
            target: "vike_core::core",
            order_client_id = %self.key_shown(req.order_client_id),
            venue = %req.venue,
            reason,
            "order REFUSED by capability preflight"
        );
        debug_assert!(error.is_some(), "a capability reject's twin says it by its error: {reason}");
        let engine = self.engine_mut(engine_index);
        let mut mo = vike_model::OrderRecord::new(req.clone());
        mo.created_ms = Some(now);
        engine.registry.insert_full_as(req.order_client_id, mo, slot);
        self.publish_synthesized_numbered(
            engine_index,
            Event::OrderSubmitted(vike_model::events::OrderSubmitted {
                order_client_id: req.order_client_id,
                timestamp: now,
            }),
            None,
            slot,
        );
        self.publish_synthesized_numbered(
            engine_index,
            Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: req.order_client_id,
                timestamp: now,
                error: error.map(vike_errors::NestedError::new),
            }),
            Some(req),
            slot,
        );
    }

    /// **Say, once per `(venue, kind)`, that a PAPER engine was let through where the venue's own row
    /// would have refused** a reduce-only order ([`vike_venues::preflight_order_at`] skips that one axis
    /// for a stated `paper` tier, decision 0201): `paper: the live <venue> adapter would refuse this
    /// (<kind>)`. The relaxation has a cost the operator must be able to see, because a strategy that
    /// works on a paper account through it (a bracket on IG or Dukascopy) is refused on the demo and
    /// live account of the same venue; the line is on the recent-events ring (never the hot fold),
    /// and `paper_noted` bounds it to one line per pair per run.
    ///
    /// Called for a request that PASSED the preflight, with the route the preflight judged it by.
    /// Costs one `bool` test for every order that is not reduce-only and one tier compare for one that
    /// is; the second preflight (with no tier, so the venue's whole row) runs only for a paper
    /// engine's reduce-only order. It reads the request and the capability table and nothing else, so
    /// the replay core says the same thing.
    ///
    /// `#[inline]`: an order that is not reduce-only asks one test here and calls nothing.
    #[inline]
    pub(crate) fn note_paper_admit(&mut self, routed: Option<usize>, req: &OrderRequest) {
        if req.reduce_only {
            self.note_paper_reduce_only(routed, req);
        }
    }

    /// **The told lane's facts of `req`** (`CoreCold::told_facts`, taken), told to engine `engine_index`'s book under
    /// the order's key, when that book asked for them (`CoreCold::in_bar_facts_engines`: an order routed to an engine
    /// whose book asked nothing tells nothing). `lower_submit`'s `TOLD` copy alone. Cold.
    #[cold]
    #[inline(never)]
    fn tell_in_bar_facts(&mut self, engine_index: usize, req: &OrderRequest) {
        if let Some(facts) = self.cold.told_facts.take()
            && self.cold.in_bar_facts_engines.contains(&engine_index)
        {
            let client = &mut self.engine_mut(engine_index).client;
            client.in_bar_facts(req.symbol, req.order_client_id, facts);
        }
    }

    /// [`Self::note_paper_admit`] of a reduce-only order.
    #[inline(never)]
    fn note_paper_reduce_only(&mut self, routed: Option<usize>, req: &OrderRequest) {
        if self.engine(routed.unwrap_or(0)).stated_tier() != Some(vike_model::AccountTier::Paper) {
            return;
        }
        let live = self.capabilities_venue(routed, req.venue).preflight(req, None).err();
        if let Some(live) = live
            && let vike_venues::PreflightDeny::ReduceOnly { kind, venue } = &live
            && self.cold.paper_noted.insert((req.venue, req.order_type.clone()))
        {
            let (venue, kind) = (*venue, kind.clone());
            self.say_note(&NoteCoreOrder::PaperLiveWouldRefuse { venue, kind, live });
        }
    }

    /// **Whether engine `engine_index` is a STOPPED account's (decision 0169), and if so the order is refused**: its
    /// whole lifecycle is synthesized terminal with `ACCOUNT_NOT_RUNNING`. Asked of the FINAL index (the one
    /// the order would be handed to, `unwrap_or(0)` included), by the single order, the bracket and the combo
    /// alike: the client of a stopped account stays attached until its cancels are answered, so anything it
    /// is sent now would rest at the venue after the mass cancel and nothing would ever cancel it. One
    /// `contains` on an empty list on every core that never stopped an account.
    pub(super) fn refuse_for_stopped_account(
        &mut self,
        engine_index: usize,
        req: &vike_model::OrderRequest,
        now: i64,
    ) -> bool {
        if !self.is_retired(engine_index) {
            return false;
        }
        let slot = self.hot.orders.id_on_key(engine_index, req.order_client_id);
        self.refuse_stopped_as(engine_index, req, now, slot);
        true
    }

    /// [`Self::refuse_for_stopped_account`] of an order the lowering numbered `slot` already, refused by the number
    /// ([`Self::synthesize_capability_reject_as`]): whether it was refused. `#[inline]`: one test on every order of an
    /// account that runs, its refusal out of line.
    #[inline]
    fn refuse_for_stopped_account_as(
        &mut self,
        engine_index: usize,
        req: &vike_model::OrderRequest,
        now: i64,
        slot: Option<vike_execution::OrderCoreId>,
    ) -> bool {
        if !self.is_retired(engine_index) {
            return false;
        }
        self.refuse_stopped_as(engine_index, req, now, slot);
        true
    }

    /// The stopped account's refusal of `req` (`refuse_for_stopped_account`'s doc), numbered `slot`.
    fn refuse_stopped_as(
        &mut self,
        engine_index: usize,
        req: &vike_model::OrderRequest,
        now: i64,
        slot: Option<vike_execution::OrderCoreId>,
    ) {
        // the catalog's word, then the account (and, for an account that did not start, why): the drain's own words
        let (_, refusal) = self.stopped_account_refusal(engine_index);
        let reason = refusal.to_string();
        let refused = (reason.as_str(), refusal.checked_error());
        self.synthesize_capability_reject_as(engine_index, req, refused, now, slot);
    }

    /// The [`OrderIntent::Submit`] arm of [`Self::apply_intent_routed`]: resolve the payload's
    /// account, refuse an ambiguous venue, refuse an explicit order client id the node holds or remembers
    /// ([`Self::refuse_explicit_order_client_id`]), hold a core-held stop, mint, journal, capability-preflight, hold
    /// a contingent child, submit. Returns the order's order client id, or nothing when it refused before the mint,
    /// because the explicit order client id is held, or because the core holds the stop itself; nothing either for an
    /// order sent and numbered by a submit that asked by number ([`CoreHot::submit_by_number`]), whose number
    /// [`CoreHot::lowered`] holds. The request stays in
    /// the box it came in until the engine's registry takes it (`Engine::submit_order_owned`): it is not moved on
    /// the way. The box of an order it sent or refused is kept for the drain's next submit
    /// ([`CoreHot::spare_request`]). The drain's fast path lowers its submit here straight
    /// (`CoreThread::lower_drained_submit`), as the dispatcher's arm does.
    ///
    /// **`DRAINED`: the drain's fast path's own submit** (`CoreThread::lower_drained_submit`; R3 of the core-speed
    /// intake, the owner's go of 2026-12-16). Its request was written field by field by the drain
    /// (`CoreThread::drain_submission`'s request write) and is lowered on a core that journals nothing, so these steps
    /// below cannot fire on it, and that instantiation asks none of them: an explicit order client id's two refusals
    /// (the drain writes `OrderIdKey::EMPTY`, so the id is minted), a held order's release and its expiry (a release
    /// comes through `apply_routed_order` alone, and a modify's replacement through `place_replacement`, each setting
    /// `RARE_RELEASING` around its own lowering), the OUO
    /// rule and the contingency hold (the drain writes no link, list or contingency type), the mount's names as a
    /// fallback (the drain names the order typed, `CoreHot::submit_names`), and the journal's: the minted-submit
    /// record and a repeated denial's held records, count and rename (`lower_drained_submit` lowers here only when
    /// `CoreCold::journal` is `None`, `begin_denial_candidate` marks only a journaled intent and `count_denial`
    /// counts only a held one). The same lines judge every submit: on that path each skipped step's predicate is the
    /// constant `false`, never a second spelling of it, and a debug build asserts the predicate there.
    /// `#[inline(never)]`: each instantiation has one caller, and stays out of line as the one function with two
    /// callers did.
    ///
    /// **`TOLD`: the told lane's submit** (`CoreThread::lower_told_submit`, a book that asked for the in-bar facts):
    /// right before the order is handed to its engine, after every core-side hold and refusal, the facts
    /// (`CoreCold::told_facts`) are told to that engine's book under the order's key ([`Self::tell_in_bar_facts`]).
    /// A copy of its own, so the two others carry nothing of it. An order the core holds (a release, an emulated kind,
    /// a held OTO leg) is sent later through the plain copies and hears none.
    #[inline(never)]
    pub(in crate::runtime) fn lower_submit<const DRAINED: bool, const TOLD: bool>(
        &mut self,
        mut req: Box<OrderRequest>,
        now: i64,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        // what a drained submit carries by construction (the method doc): each step it makes moot is skipped below
        debug_assert!(
            !DRAINED
                || (self.rare & RARE_RELEASING == 0
                    && !has_contingency_links(&req)
                    && self.rare & RARE_JOURNAL == 0
                    && self.cold.denial_candidate.is_none()
                    && self.cold.coalesced_denial.is_none()
                    && self.hot.submit_names.is_some()),
            "a drained submit is no release, carries no link, names its order typed and is lowered on a core that \
             journals nothing"
        );
        // A HELD order's release (`held_release.rs`): `apply_routed_order` took it out of the table
        // already, so every answer below (sent, refused, expired) ends the hold. One `bool` read.
        let releasing = !DRAINED && self.rare & RARE_RELEASING != 0;
        if releasing {
            self.rare &= !RARE_RELEASING;
        }
        // A strategy's submit whose gate denial may be counted (`denial_streaks.rs`): this lowering's alone. None on a
        // drained submit's core, which journals nothing (the method doc).
        // Nothing sets it on a core that journals nothing (`begin_denial_candidate`): one test of the word there.
        let candidate = if DRAINED || self.rare & RARE_JOURNAL == 0 {
            None
        } else {
            self.take_denial_candidate()
        };
        // A drain's own submit that reads its order back by number (`CoreHot::submit_by_number`): this lowering's
        // alone, as `candidate`.
        let by_number = std::mem::take(&mut self.hot.submit_by_number);
        // A drain's own submit names its order TYPED (`CoreHot::submit_names`, converted where the strategy's text
        // entered), the same values the request's own typed fields carry. `None` for every other submit (an
        // operator's, a fire, a replay's), which reads those fields.
        let names = self.hot.submit_names.take();
        debug_assert!(
            names.is_none_or(|(venue, symbol)| venue == req.venue && symbol == req.symbol),
            "a drain's typed names are its order's own venue and symbol"
        );
        // **THE PAYLOAD NAMES ITS ACCOUNT, AND THAT IS RESOLVED BEFORE THE GATE BELOW.**
        //
        // The ordering is the fix, not an optimisation. `ambiguous_accounts` asks
        // `routed_engine(route, venue).is_some()`, and for `EngineRoute::Payload` that is
        // `None` UNCONDITIONALLY — an `EngineRoute` carries no account, because until
        // `OrderRequest::account` existed a payload had nowhere to name one. So a wire
        // order on a two-account venue was refused as AMBIGUOUS before routing was
        // consulted at all, whatever it said: the sender had named a book and the refusal
        // told them to name a book. Resolving first turns the statement into an
        // `EngineRoute::Engine`, and everything downstream — the gate, the write-ahead
        // route key, `capabilities_venue`, `route_of` — is handed a determined destination and is
        // untouched.
        //
        // ⚠ **`None` short-circuits to `route` and reaches none of this.** That is the
        // no-regression anchor: every strategy order, every pre-field ticket and every
        // journal replay carries no account, so this arm is a discriminant test and
        // nothing else for them — no lookup, no allocation, no behaviour change.
        // `CoreThread::route_for_payload_account` carries the other two answers and why an
        // unheld account may not fall through to the venue's default book.
        let route = match req.account.as_ref() {
            None => route,
            Some(account) => match self.submit_account_route(route, req.venue, account) {
                Some(resolved) => resolved,
                // Refused on the SAME terms as the ambiguity refusal below — before
                // the mint, so no order client id is burned and no sequence gap is left, and with
                // an EMPTY return because nothing exists to name.
                None => {
                    self.pump_client();
                    return Vec::new();
                }
            },
        };
        // **AN ACCOUNT-LESS ORDER FOR A VENUE WHOSE DEFAULT ACCOUNT DOES NOT RUN** (decision 0156).
        //
        // Naming no account names the venue's DEFAULT one, and since 0156 that account may have no
        // engine (no paper engine stands in for it). Then no engine resolves the payload and the
        // `unwrap_or(0)` below would hand the order to ENGINE ZERO — another account, possibly
        // another exchange. So it is refused like any order naming an account this process runs
        // no engine for, with the reason the default account does not run, before the mint. Every
        // other verb that opens on one book asks the same through `refuse_default_not_running`
        // (`OrderIntent::account_address`'s table); this is the submit hop's own spelling of it.
        //
        // ⚠ Cost: one `is_empty` on every account-less submit of a node whose accounts all run —
        // every node before 0156 — and the lookups only when something does not run. The `N = 0`
        // affordance for an id nobody named (a sim or test venue) is untouched: it is refused
        // only when the composition root NAMED the venue's default account as not running.
        if req.account.is_none()
            && !self.hot.config.not_running.is_empty()
            && self.submit_default_not_running(route, req.venue)
        {
            self.pump_client();
            return Vec::new();
        }
        // **§4.2's TABLE, ROW 1 — REFUSE BEFORE ANYTHING IS MINTED OR JOURNALED.**
        //
        // §4.5's law: *"A risk-REDUCING venue verb that names no account fans out to EVERY
        // account of that venue. A risk-INCREASING one refuses."* A submit is the
        // risk-INCREASING side by definition — it is the verb that opens exposure — so a
        // request naming an exchange this process runs several accounts of, and no account,
        // is refused rather than routed to the venue's default book.
        //
        // ⚠ **The direction is not symmetric and inverting it is the whole hazard.** Fanning
        // a submit out would place N orders in N books, every one of them an account the
        // sender did not name — strictly worse than the misroute this replaces, which put
        // ONE order in ONE wrong book. §4.5's licence for a fan-out (*"A fan-out can never
        // reach an account the sender did not mean, because the sender meant all of them"*)
        // is true only of a reducing verb and does not transfer.
        //
        // BEFORE THE MINT, following `lower_combo`'s validate-then-mint rule: *"a refused
        // spec that burned an order client id would leave a sequence gap, and a gap is only diagnostic
        // while an id that exists but names no order stays impossible."* Nothing was
        // minted, nothing was journaled, nothing reached an engine — so the return is EMPTY
        // (the documented contract is "order client ids of orders SUBMITTED") rather than the
        // `vec![order_client_id]` the capability and RiskGate refusals below return, which NAME an
        // order because one exists by then.
        if let Some(candidates) = self.ambiguous_accounts(route, req.venue) {
            self.refuse_ambiguous("submit", req.venue, &candidates);
            self.pump_client();
            return Vec::new();
        }
        // ⚠ ROUTED BEFORE THE MINT AND THE JOURNAL WRITE, which is a MOVE rather than a new call
        // (§9 item 12): the write-ahead record has to carry the RESOLVED route key, and the mint
        // renders the ROUTED engine's plan (decision 0270), so the resolution has to have happened.
        // Pure `&self` reads, so nothing observable moves. The typed venue routes by value (`route_of_venue`).
        let routed = self.route_of_venue(route, req.venue);
        let engine_index = routed.unwrap_or(0);
        // a drained submit's id is minted: the drain writes none (the method doc)
        let minted = DRAINED || req.order_client_id.is_empty();
        debug_assert_eq!(minted, req.order_client_id.is_empty(), "a drained submit brings no id");
        // **AN EXPLICIT ORDER CLIENT ID THE NODE ALREADY HOLDS OR REMEMBERS IS REFUSED** (decisions 0207 and
        // 0270, and 0207's amendment of 2026-11-26), before anything below can REPLACE what holds it:
        // `synthesize_capability_reject` and `gate_and_register` both insert under the order client id, which
        // hides a resting order behind a fresh `INITIALIZED` one nothing will ever answer, and a core-held store
        // under the same id makes the id name two orders. The door refuses the same reuse from the PUBLISHED
        // snapshot; this is the backstop for the window its coalesced publish leaves.
        //
        // Asked only for a submit that brought its own order client id (an operator's wire command): a minted
        // order client id (every strategy order, a fired stop, a flatten) skips this branch on the `minted`
        // bool. An UNANSWERED registry order (`INITIALIZED` or `SUBMITTED`) is not refused: that is the
        // in-flight retry the gatewayhub's dedup exists for, and `run_submit_hop` depends on it (its probe never
        // answers). `refuse_explicit_order_client_id` says what else refuses. ⚠ BEFORE the core-held stop's arm
        // below, which takes the submit whole: asked after it, a stop under a held id was armed and its id dropped.
        // An explicit id of the core's own id space that no order holds is refused there too, first
        // (`submit_explicit_order_client_id`).
        // the order's id as text, for the core's text stores (its facts, the registry's name): an explicit id's
        // rendered once there, a mint's as it was minted
        let mut name = if minted {
            OrderClientId::default()
        } else {
            let Some((back, explicit)) =
                self.submit_explicit_order_client_id(req, engine_index, releasing)
            else {
                self.pump_client();
                return Vec::new();
            };
            req = back;
            explicit
        };
        // **A REDUCE-ONLY STOP ON A VENUE WITH NO NATIVE STOP IS HELD BY THE CORE, NOT REFUSED** (the
        // owner rule of 2026-10-26). Taken here, BEFORE the mint, so it burns no order client id and journals no
        // `MintedSubmit` (the same validate-then-mint rule as the refusals above); the refusal just
        // below stays for everything else. `arm_core_held_stop` has the contract, and keeps an explicit id beside
        // its arm id. Costs two discriminant tests on a submit that is not a stop; per order, never per message. An
        // order held for its release is not asked: the preflight below refuses what the row cannot rest.
        if req.release.is_none() && self.arm_core_held_stop(&req, now, route) {
            return Vec::new();
        }
        // The capability row of the ROUTED engine and its STATED tier, and whether that engine EMULATES the order
        // (decision 0275): read ONCE here, before the mint, which reads whether it is emulated, and judged by the
        // preflight below. Nothing between moves what they read (the mint writes the order's id alone).
        //
        // The caps row comes from the ROUTED ENGINE (`Self::capabilities_venue`), not from `req.venue` — the request's
        // venue is what routed it, and routing is a per-ACCOUNT question while a caps row is a per-EXCHANGE fact.
        // Byte-identical today (a routed request's venue IS the engine's), and the reason it is spelled this way is in
        // `capabilities_venue`'s own doc: reading the routing string would let a per-account key silently skip every
        // check below rather than fail closed. The engine's STATED tier rides along (`Engine::stated_tier`: two field
        // loads and a compare on a value this arm already reads the engine for): a `paper` book is not judged by the
        // row's reduce-only kinds, which are the LIVE adapter's refusals (decision 0201). An order kind the venue does
        // not hold is judged as its CHILD would be (`emulated.rs`): two compares on every other order.
        let tier = self.engine(engine_index).stated_tier();
        let capabilities_venue = self.capabilities_venue(routed, req.venue);
        let emulation = capabilities_venue.emulation(&req, tier);
        // the sequence a candidate's id is minted under, when the generator minted it
        let mut minted_at = None;
        if minted {
            let drawn = self.hot.order_client_id_gen.sequence();
            // A cancel-then-new modify's pending successor (`R<n>`, `apply/modify.rs`) is this mint's id.
            let successor = if self.rare & RARE_SUCCESSOR != 0 {
                self.take_order_client_id_successor()
            } else {
                None
            };
            match successor {
                Some(next) => {
                    // its key, no text: the facts file the key beside it, and its name is rendered from it where read
                    req.order_client_id = next;
                }
                None => {
                    let key = names.map(|(_, symbol)| symbol);
                    // a PLAIN order on a history core is minted with no text (decision 0270's amendment of
                    // 2026-12-08); one held for its release, linked or emulated (the T path) keeps its text there. A
                    // live core mints every order with no text (`CoreThread::mint_order_client_id`).
                    let textless = self.engine(engine_index).registry.frees_finished()
                        && req.release.is_none()
                        && (DRAINED || !has_contingency_links(&req))
                        && emulation.is_none();
                    let (id, key) =
                        self.mint_order_client_id(route, engine_index, &req, key, textless);
                    req.order_client_id = key;
                    name = id;
                }
            }
            minted_at = (self.hot.order_client_id_gen.sequence() == drawn + 1).then_some(drawn);
        }
        // the key the order is minted or named under: what an exit below renders an EMPTY name from (a history core's
        // plain order mints no text, `CoreThread::mint_order_client_id`'s `textless`)
        let minted_key = req.order_client_id;
        // Minted-order-client-id `execution_order` gap: the write-ahead `Command` that carried this submit had
        // an EMPTY order client id (the mint just happened, AFTER that record), so journal the now-
        // RESOLVED request so a reader of the journal can tie the minted order client id to its terms even for
        // an order that terminalizes without ever filling. Only when we actually minted (an
        // explicit-order-client-id submit is already fully resolved in its write-ahead `Command`). Cold-ish
        // relative to the p99 event fold — submits are orders, not market data — and gated on
        // journaling being on, so the desktop/no-journal path is byte-identical. A drained submit's core journals
        // nothing (the method doc).
        if minted && !DRAINED {
            self.journal_minted_submit(engine_index, &req, now);
        }
        // The order's number, minted here once (`number_lowered`: every order); every branch below returns exactly
        // this one order client id.
        // an empty name is a mint that drew no text (a history core's plain order, a live core's every mint): numbered
        // under its key
        // Its facts keep the key its mint built or its door keyed (decision 0317), filed at their birth; the request
        // carries it to the registration.
        let order = if name.is_empty() {
            self.number_lowered_key(minted_key, engine_index)
        } else {
            self.number_lowered(&name, minted_key, engine_index, minted)
        };
        let slot = Some(order);
        self.engine_mut(engine_index).now_ms = now;
        // A STOPPED account (decision 0169) refuses, whoever sent it (a strategy included).
        if self.refuse_for_stopped_account_as(engine_index, &req, now, slot) {
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        // A held order whose `gtd` lifetime ended while it was held, or a modify's replacement past the lifetime it
        // keeps (`place_replacement`), EXPIRES instead of being sent (the one expiry law, `time_in_force_expired`; a
        // `day` order's day starts at this registration).
        if releasing && self.submit_release_expired(engine_index, &req, now, slot) {
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        // Capability preflight (w2-task-5), the sibling of the Combo arm's supports_combo
        // gate: an order the venue's declared `VenueCapabilities` row cannot honor is refused HERE
        // — a synthesized terminal lifecycle with a machine-readable reason — instead of
        // reaching the adapter to be silently coerced (a "stop" firing as an immediate
        // market, a non-GTC TIF resting GTC). AFTER the journal write on purpose (a
        // refused order is exactly the audit trail worth keeping — the combo-arm
        // doctrine); the order client id is still returned, matching this arm's RiskGate-denial
        // shape (the refusal events NAME the order). The row, the tier and the emulation are the ones read before the
        // mint, above. No allocation on the accepted path (the `Result` is `Ok(())`).
        let deny = match emulation {
            None => capabilities_venue.preflight(&req, tier).err(),
            Some(_) => capabilities_venue.preflight(&vike_venues::emulated_child(&req), tier).err(),
        };
        if let Some(deny) = deny {
            self.submit_preflight_denied(engine_index, &req, deny, now, slot);
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        // A lone OUO leg is judged as the list it belongs to would be (`lower_order_list`), and once
        // accepted it raises the journal's format as an accepted list does: one discriminant compare
        // on every other submit; none on a drained one, which names no contingency type (the method doc).
        if !DRAINED
            && req.contingency_type == Some(vike_model::ContingencyType::Ouo)
            && self.submit_ouo_leg(engine_index, routed, tier, &req, now, slot)
        {
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        self.note_paper_admit(routed, &req);
        // The order PASSED pre-trade: record the delay label of the data it was priced off
        // (decision 0140) with it. A RECORD, never a gate — nothing below reads it to refuse or
        // hold — and the core's own table is the authority, so a caller's value is overwritten.
        // One `is_empty` branch on a core whose feeds label nothing; one note per order priced off
        // data that is not real-time (`runtime/data_delay.rs`).
        self.stamp_data_delay(&mut req);
        // An order with a RELEASE is held by the core until it holds (`held_release.rs`): accepted and
        // preflighted above, sent at its release, unless its venue holds a time release itself (the row's
        // `release` word: then it goes now, with its release). One `Option` test on every other submit.
        if req.release.is_some() && !self.release_held_by_venue(routed, &req) {
            self.submit_held_release(engine_index, order, req, now);
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        // An EMULATED order is armed in the core's own book instead of sent (`emulated.rs`): one
        // `Option` test on every other submit.
        if let Some(emulated) = emulation {
            let counted = candidate.is_some();
            self.submit_emulated(engine_index, route, order, req, emulated, counted, now);
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        // Live-runtime OTO/OCO submit-hold: a request that carries contingency linkage is
        // recorded in the shared book (byte-identical: plain orders are never inserted). If
        // it is a HELD exit (has a parent that has not filled), it must NOT go live to the
        // venue yet — store its resolved request and return; its parent's fill releases it
        // (`drive_contingency_on_fill`). An ENTRY / link-free leg (not held) falls through to
        // the normal submit below. `order_client_id_venue` is already recorded above, so a later
        // release/cancel routes to the right engine. A drained submit carries no link (the method doc).
        if !DRAINED && has_contingency_links(&req) {
            // a leg sent beside its linked legs goes there (`send_live_leg`), but not the told lane's nor a counted one
            let alone = !TOLD && candidate.is_none();
            match self.submit_linked_leg(engine_index, req, order, &name, minted_key, alone, now) {
                // an ENTRY or a link-free leg, its links stripped: the normal submit below
                Ok(plain) => req = plain,
                // held, or sent beside its linked legs
                Err(ids) => return ids,
            }
        }
        // the told lane's in-bar facts, to the book before its submit (the method doc)
        if TOLD {
            self.tell_in_bar_facts(engine_index, &req);
        }
        let mut outbox = EventBusOutbox::default();
        match candidate {
            // a strategy's submit: its held records and a repeated denial's count decided at the verdict
            Some(c) => self.submit_strategy_order(
                (engine_index, route),
                &mut req,
                (c, minted_at),
                (slot, names),
                now,
                &mut outbox,
            ),
            // No execution report reads the request back: the order is HANDED to its engine, judged where it lies
            // and kept by the registry, never copied. Its outbox then holds no denial of it (a refused order comes
            // back and takes the tail below), so the drive reads no request.
            // A drain's own submit of an order this lowering numbered asks for no name back (`by_number`): its number is
            // on `CoreHot::lowered`, so the name is not copied to be returned.
            None if self.rare & RARE_EXECUTION_REPORTS == 0 => {
                let order_client_id =
                    (!by_number || slot.is_none()).then(|| self.named(name.clone(), minted_key));
                // a drained submit names its order (the method doc)
                let names =
                    if DRAINED { names } else { names.or_else(|| self.mount_order_names(route)) };
                let hint_slot = self.risk_hint_slot(route);
                // a history core's book answers a drain's submit by return (plan D's C2): its `Submitted` and `Accepted`
                // are folded where the pump below would have folded them first (`fold_born`), named by this order's
                // number and stamped with its request's time, as the book stamps them (the gate writes no time)
                let by_return = by_number && self.answers_by_return(engine_index);
                let at = req.timestamp;
                let engine = self.engine_mut(engine_index);
                let sent = engine.submit_order_owned(
                    req,
                    slot,
                    names,
                    hint_slot,
                    by_return,
                    now,
                    &mut outbox,
                );
                match sent {
                    Ok((spare, last)) => {
                        // an outbox drive that pumped would fold the book's queue before the born answers
                        debug_assert!(
                            last.is_none() || outbox.0.is_empty(),
                            "a born order's outbox is empty"
                        );
                        self.hot.spare_request = Some(spare);
                        // an outbox with no event drives nothing: a book that answered by return left it empty, and
                        // one that never took an event holds no buffer, so it is forgotten, not dropped: its drop is a
                        // call per order (F0 2026-12-10: 29 instructions, 33 once `Event` carried a boxed error)
                        if !outbox.0.is_empty() {
                            self.publish_and_drive_outbox(engine_index, outbox, now, &[]);
                        } else if outbox.0.capacity() == 0 {
                            std::mem::forget(outbox);
                        }
                        // no denial is counted on a drained submit's core (the method doc)
                        if !DRAINED && self.rare & RARE_JOURNAL != 0 {
                            self.clear_coalesced_denial();
                        }
                        if let (Some(order), Some(last)) = (slot, last) {
                            let born = crate::runtime::ingest::Born { order, at, last };
                            self.fold_born(engine_index, born);
                        }
                        self.pump_client();
                        // a `match`, not `map_or_else`: that one is a call of its own on every order
                        return match order_client_id {
                            Some(c) => vec![c],
                            None => Vec::new(),
                        };
                    }
                    Err(refused) => req = refused,
                }
            }
            None => self.engine_mut(engine_index).submit_order_as(&req, slot, now, &mut outbox),
        }
        // every order that did not leave by the fast arm's return: its outbox is driven and its id returned there
        self.submit_tail(engine_index, req, outbox, name, minted_key, slot, now)
    }

    /// [`Self::lower_submit`]'s account step for a request that NAMES its account: the route that account resolves
    /// to ([`Self::route_for_payload_account`]), or `None` once an account this process runs no engine for is refused
    /// by name ([`Self::refuse_unheld_account`]), before anything is minted. The caller pumps and returns nothing.
    ///
    /// How often: never in a backtest (a strategy's order names no account); live, once per operator's order that
    /// names an account.
    #[cold]
    #[inline(never)]
    fn submit_account_route(
        &mut self,
        route: EngineRoute,
        venue: vike_model::Venue,
        account: &vike_model::accounts::account_keys::AccountLabel,
    ) -> Option<EngineRoute> {
        let resolved = self.route_for_payload_account(route, venue.word(), account);
        if resolved.is_none() {
            self.refuse_unheld_account("submit", venue, account);
        }
        resolved
    }

    /// [`Self::lower_submit`]'s refusal of an order that names NO account for a venue whose DEFAULT account does not
    /// run (decision 0156), asked on a node that lists an account it does not run: when no engine resolves the
    /// payload and the composition root named that venue's default account as not running, the order is refused by
    /// name as an account no engine runs ([`Self::refuse_unheld_account`]), `true`, before anything is minted. The
    /// caller pumps and returns nothing.
    ///
    /// How often: never in a backtest (its accounts all run); live, per account-less order of a node whose root named
    /// an account that does not run.
    #[cold]
    #[inline(never)]
    fn submit_default_not_running(&mut self, route: EngineRoute, venue: vike_model::Venue) -> bool {
        let refused = self.route_of_venue(route, venue).is_none()
            && self.hot.config.not_running.iter().any(|nr| {
                nr.account_key()
                    == Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(venue))
            });
        if refused {
            let default = vike_model::accounts::account_keys::AccountLabel::Default;
            self.refuse_unheld_account("submit", venue, &default);
        }
        refused
    }

    /// [`Self::lower_submit`]'s two questions of a submit that BROUGHT its order client id, asked before anything can
    /// replace what holds the id ([`Self::refuse_explicit_order_client_id`]'s doc). The request and its id's text,
    /// rendered once here for the core's text stores; `None` once a question refused it and said so: the caller pumps
    /// and returns nothing. The box goes in and comes back, because the first question is asked on the intent whole.
    ///
    /// How often: never for a minted order (every strategy order, a fired stop, a flatten); per order that brings its
    /// own id: an operator's wire command, live, and a held order's release, in a backtest too.
    #[cold]
    #[inline(never)]
    fn submit_explicit_order_client_id(
        &mut self,
        mut req: Box<OrderRequest>,
        engine_index: usize,
        releasing: bool,
    ) -> Option<(Box<OrderRequest>, OrderClientId)> {
        // An explicit id of the core's own id space that no order holds (decision 0207's amendment of 2026-11-28):
        // the table's question (`refuse_minted_space_ids`), asked on the intent whole. Not of a minted order (its hop
        // asks nothing) nor of a held order's release (its id is the core's own mint).
        if !releasing {
            let intent = OrderIntent::Submit(req);
            let refused = self.refuse_minted_space_ids(&intent);
            let OrderIntent::Submit(back) = intent else { return None };
            req = back;
            if refused {
                return None;
            }
        }
        let name = self.name_of_key(req.order_client_id);
        if self.refuse_explicit_order_client_id(engine_index, req.order_client_id, releasing) {
            return None;
        }
        Some((req, name))
    }

    /// [`Self::lower_submit`]'s expiry of an order being RELEASED: whether its lifetime ended while the core held it
    /// (a held order's `gtd`, or a modify's replacement past the lifetime it keeps; the one expiry law,
    /// `vike_model::time_in_force_expired`), and if so it EXPIRES instead of being sent, terminal under the number the
    /// lowering gave it, in `RefusalCoreOrder::ExpiredBeforeRelease`'s words. The caller pumps and returns the
    /// order's id.
    ///
    /// How often: per release of a held order and per modify's replacement (the caller tested `releasing`), in a
    /// backtest and live; never for an order sent as it is placed.
    #[cold]
    #[inline(never)]
    fn submit_release_expired(
        &mut self,
        engine_index: usize,
        req: &OrderRequest,
        now: i64,
        slot: Option<OrderCoreId>,
    ) -> bool {
        if !vike_model::time_in_force_expired(req.time_in_force, req.gtd_expiry, now, now) {
            return false;
        }
        let refusal = crate::runtime::refusals::RefusalCoreOrder::ExpiredBeforeRelease {
            gtd_expiry: req.gtd_expiry.unwrap_or_default(),
            now,
        };
        let words = refusal.to_string();
        let refused = (words.as_str(), Some(refusal.error_code()));
        self.synthesize_capability_reject_as(engine_index, req, refused, now, slot);
        true
    }

    /// [`Self::lower_submit`]'s capability refusal: the order its venue's row cannot honor (`deny`) ends terminal
    /// under the number the lowering gave it, in the preflight's words and with its error
    /// ([`Self::synthesize_capability_reject_as`]). The caller pumps and returns the order's id.
    ///
    /// How often: per order its venue's capability row refuses, in a backtest and live; never for an order the row
    /// takes.
    #[cold]
    #[inline(never)]
    fn submit_preflight_denied(
        &mut self,
        engine_index: usize,
        req: &OrderRequest,
        deny: vike_venues::PreflightDeny,
        now: i64,
        slot: Option<OrderCoreId>,
    ) {
        let words = deny.to_string();
        let refused = (words.as_str(), deny.checked_error());
        self.synthesize_capability_reject_as(engine_index, req, refused, now, slot);
    }

    /// [`Self::lower_submit`]'s judgement of a lone OUO leg, as the list it belongs to would be judged
    /// (`lower_order_list`): `true` once the routed venue's row cannot hold the list and the leg is refused in
    /// `RefusalCoreOrder::ListCannotHold`'s words, terminal under the number the lowering gave it (a stated `paper`
    /// book at `tier` is not asked); an accepted leg raises the journal's format as an accepted list does and answers
    /// `false`. The caller pumps and returns a refused leg's id.
    ///
    /// How often: per OUO leg sent alone, in a backtest and live; never for another order.
    #[cold]
    #[inline(never)]
    fn submit_ouo_leg(
        &mut self,
        engine_index: usize,
        routed: Option<usize>,
        tier: Option<vike_model::AccountTier>,
        req: &OrderRequest,
        now: i64,
        slot: Option<OrderCoreId>,
    ) -> bool {
        let refusal = (tier != Some(vike_model::AccountTier::Paper))
            .then(|| {
                self.capabilities_venue(routed, req.venue)
                    .order_list_refusal(std::slice::from_ref(req))
            })
            .flatten();
        if let Some(refusal) = refusal {
            let reason = refusal.to_string();
            let error = crate::runtime::refusals::RefusalCoreOrder::ListCannotHold {
                reason: reason.clone(),
            }
            .checked_error();
            self.synthesize_capability_reject_as(engine_index, req, (&reason, error), now, slot);
            return true;
        }
        if self.rare & RARE_JOURNAL != 0 {
            self.stamp_journal_order_list_version();
        }
        false
    }

    /// [`Self::lower_submit`]'s hold of an order with a RELEASE its venue does not hold itself (`held_release.rs`):
    /// accepted and preflighted, numbered `order`, it is kept by the core until its release
    /// ([`Self::hold_for_release`]); a leg of a list is refused instead ([`Self::refuse_linked_release`]). Either way
    /// the request ends here. The caller pumps and returns the order's id.
    ///
    /// How often: per order placed with a release, in a backtest and live; never for an order without one.
    #[cold]
    #[inline(never)]
    fn submit_held_release(
        &mut self,
        engine_index: usize,
        order: OrderCoreId,
        req: Box<OrderRequest>,
        now: i64,
    ) {
        // a leg of a list is never held where its list cannot reach it (`refuse_linked_release`); asked of a drained
        // submit too, which carries no link (`lower_drained_submission!` in `strategy_drive/broker_drain.rs` clears
        // the link fields before it lowers; `lower_submit`'s opening assert only states it), so its answer is that
        // copy's constant
        if has_contingency_links(&req) {
            self.refuse_linked_release(engine_index, &req, now, Some(order));
            return;
        }
        self.hold_for_release(engine_index, order, *req);
    }

    /// [`Self::lower_submit`]'s arm of an EMULATED order (decision 0275, `emulated.rs`): numbered `order`, it is armed
    /// in the core's own book as `emulated` instead of sent ([`Self::arm_emulated`]). `counted`: the lowering is a
    /// strategy's submit whose denial may be counted, so its held records reach the journal first
    /// ([`Self::frame_held_submits`]), and where the journal cannot write them the order ends NOT SENT, refused in
    /// the journal's words. Either way the request ends here. The caller pumps and returns the order's id.
    ///
    /// How often: per pegged or visible-size order on a venue that does not hold the kind, in a backtest and live;
    /// never for another order.
    #[cold]
    #[inline(never)]
    fn submit_emulated(
        &mut self,
        engine_index: usize,
        route: EngineRoute,
        order: OrderCoreId,
        req: Box<OrderRequest>,
        emulated: vike_venues::OrderEmulationKind,
        counted: bool,
        now: i64,
    ) {
        // its records reach the journal before a child can leave, or it ends NOT SENT
        if counted && !self.frame_held_submits() {
            let refusal =
                vike_execution::execution_engine::RefusalExecutionOrder::JournalCannotWrite;
            let words = vike_execution::execution_engine::JOURNAL_CANNOT_WRITE_REASON;
            let refused = (words, Some(refusal.error_code()));
            self.synthesize_capability_reject_as(engine_index, &req, refused, now, Some(order));
            return;
        }
        self.arm_emulated(engine_index, route, order, *req, emulated, now);
    }

    /// [`Self::lower_submit`]'s OTO/OCO step for a request that carries contingency linkage: numbered `order`, it
    /// enters the shared book ([`Self::insert_book_leg`]; a plain order never does). `Err`: the ids to return, of a
    /// HELD exit, whose resolved request is stored until its parent's fill releases it (`drive_contingency_on_fill`),
    /// or of a lone leg sent beside its linked legs as ONE claim on a spot holding ([`Self::send_live_leg`], only when
    /// `alone`: neither the told lane's submit nor a strategy's counted one), its client pumped. `Ok`: an ENTRY or a
    /// leg of no live group, its links stripped (`strip_contingency_links`), for the caller's normal submit. `name`
    /// is the order's id as text, empty when its mint drew none (then rendered from `minted_key`).
    ///
    /// How often: per order placed with a contingency link outside a bracket or a list's own lowering (a lone OTO,
    /// OCO or OUO leg), in a backtest and live; never for a plain order.
    #[cold]
    #[inline(never)]
    fn submit_linked_leg(
        &mut self,
        engine_index: usize,
        mut req: Box<OrderRequest>,
        order: OrderCoreId,
        name: &OrderClientId,
        minted_key: OrderIdKey,
        alone: bool,
        now: i64,
    ) -> Result<Box<OrderRequest>, Vec<OrderClientId>> {
        // the leg by its number, its links' names numbered on its engine (`insert_book_leg`)
        let leg = self.insert_book_leg(engine_index, &[(req.order_client_id, order)], &req);
        if self.cold.contingency.is_held(leg) {
            let name = self.named(name.clone(), minted_key);
            if self.keeps_recent() {
                self.say_contingency(NoteCoreContingency::OtoHeld { child: name.clone() });
            }
            self.cold.held_orders.with(&mut self.rare, |s| s.insert(leg, *req));
            return Err(vec![name]);
        }
        // A non-held leg (an OTO entry) still goes to the venue — but as a PLAIN order:
        // the core owns the OTO/OCO emulation in its book, so the venue must not
        // re-interpret the linkage (an OCO-enforcing client would otherwise re-hold or
        // double-manage it). See `strip_contingency_links`.
        *req = strip_contingency_links(std::mem::take(&mut *req));
        // a lone leg live beside its linked legs (an OCO pair) is ONE claim on a spot holding, as a group's leg is
        if alone && let Some(linked) = self.linked_exits_named(leg) {
            self.send_live_leg(engine_index, (leg, &*req), Some(linked), now);
            self.pump_client();
            return Err(vec![self.named(name.clone(), minted_key)]);
        }
        Ok(req)
    }

    /// [`Self::lower_submit`]'s tail for an order that did not leave by the fast arm's return: one the gate refused
    /// there (its request came back), a strategy's counted submit ([`Self::submit_strategy_order`]) and every submit
    /// of a core that states execution reports. The submit is reported where reports are owed, its outbox driven,
    /// a counted denial's id read back, the client pumped and the box kept as the drain's next
    /// ([`CoreHot::spare_request`]). The order's id, `name` or the one rendered from `minted_key` when it is empty.
    ///
    /// How often: per order the gate refuses, in a backtest (an admitted one returns before it); live, also per
    /// strategy order of a journaling core and per order of a core that states execution reports.
    #[cold]
    #[inline(never)]
    fn submit_tail(
        &mut self,
        engine_index: usize,
        req: Box<OrderRequest>,
        outbox: EventBusOutbox,
        mut name: OrderClientId,
        minted_key: OrderIdKey,
        slot: Option<OrderCoreId>,
        now: i64,
    ) -> Vec<OrderClientId> {
        // Drive the outbox contingency-aware: a linked ENTRY vetoed HERE by the RiskGate
        // (`OrderDenied`) must cascade-drop its already-held children, not orphan them. Its events name the order
        // this lowering numbered, so they fold by the number.
        let submitted = std::slice::from_ref(&*req);
        if self.rare & RARE_EXECUTION_REPORTS != 0 {
            self.report_submitted(engine_index, submitted);
        }
        self.publish_and_drive_outbox_numbered(engine_index, outbox, now, submitted, slot);
        // a counted denial's id is the one its range gave it (`count_denial` renamed the order): the mint's was given
        // back. None on a drained submit's core, which journals nothing (`broker_drain.rs`'s `lower_drained_submit`
        // tests this word and takes the general lowering before it calls here; `lower_submit`'s opening assert only
        // states it), so the word answers what that copy's constant did.
        if self.rare & RARE_JOURNAL != 0 && self.take_coalesced_denial() {
            name = self.name_of_key(req.order_client_id);
        }
        self.pump_client();
        let name = self.named(name, minted_key);
        // the box is the drain's next
        self.hot.spare_request = Some(req);
        vec![name]
    }

    /// `name`, the id a lowering returns or says: rendered from `key` when it is EMPTY, a mint that drew no text (a
    /// history core's plain order, decision 0270's amendment of 2026-12-08; a live core's every mint); every other name
    /// as it is.
    pub(super) fn named(&self, name: OrderClientId, key: OrderIdKey) -> OrderClientId {
        if name.is_empty() { self.name_of_key(key) } else { name }
    }

    /// The [`OrderIntent::SubmitBatch`] arm of [`Self::apply_intent_routed`]: a batch whose every
    /// leg resolves engine 0 is minted (or its explicit id refused as a single submit's would be),
    /// journaled and preflighted per leg and submitted to engine 0 as one batch; any other batch
    /// re-enters the dispatcher as one `Submit` per leg.
    pub(super) fn lower_submit_batch(
        &mut self,
        mut reqs: Vec<OrderRequest>,
        now: i64,
        cancel_intent: OrderCancelIntent,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        // ⚠ **AN AMBIGUOUS LEG IS NOT `all_primary`, and that clause is load-bearing rather
        // than defensive.** `route_of` resolves an account-less leg to its venue's DEFAULT
        // engine, so on a two-account PRIMARY venue the comparison against `0` is satisfied
        // by the very leg §4.2 refuses — and the whole batch would then be submitted to
        // engine 0 without ever re-entering the single-submit arm where the refusal lives.
        // Answering `false` here routes every leg back through that arm, which refuses the
        // ambiguous ones BY NAME and submits the rest exactly as before.
        //
        // ⚠ **AND NEITHER IS AN UNROUTABLE ONE — which is why this asks `== Some(0)` and
        // not `unwrap_or(0) == 0`.** The two spellings differ on exactly one input: a leg
        // naming a venue NO engine of this process claims, where `route_of` answers `None`.
        // `unwrap_or(0)` turned that `None` into the primary engine, so a leg that resolved
        // NOTHING counted as resolving engine 0 and the whole batch — that leg included —
        // took the single-call path below. `all_primary` is consumed twice further down as
        // the statement *"every leg resolves engine 0"*, and for that leg the statement was
        // false; the arm was reading its own predicate wider than the predicate held.
        //
        // This changes WHICH PATH such a leg takes and NOT WHERE IT LANDS. §4.2's `N = 0`
        // cell is a decision, not an oversight — `CoreThread::ambiguous_accounts`' own doc
        // records it — so the single-submit arm still does `unwrap_or(0)` for an unknown
        // venue and still puts it on engine 0. What it stops doing is BYPASSING that arm:
        // an unroutable leg now passes through the same mint → journal → capability
        // preflight → contingency sequence as any other single submit, and whatever the
        // stage that widens §4.2's other two rows decides to do about `N = 0` will be
        // reached by a batched leg and not only by a lone one.
        // ⚠ **AND NEITHER IS A LEG THAT NAMES AN ACCOUNT — the same argument as the first
        // clause, one row further down the sender table.** That clause is about a leg that
        // said too LITTLE; this one is about a leg that said something this predicate
        // cannot see. `all_primary` asks only about `r.venue`, so on a core whose engine 0
        // is the leg's venue a `{venue: "binance", account: Some("NOSUCH")}` leg finds the
        // ambiguity gate silent (a single-account venue has nothing to be ambiguous about)
        // and `route_of` answering `Some(0)` through its `sole_account_of` fallback — and
        // the batch would then be minted, journaled under engine 0's key and submitted
        // into engine 0's book without ever re-entering the single-submit arm where
        // `CoreThread::route_for_payload_account` lives. That is the exact misroute the
        // `Submit` arm refuses, reached through its sibling intent.
        //
        // ⚠ The dangerous core here is the SINGLE-account one, not the multi-account one.
        // A labelled leg on a genuinely ambiguous venue is already forced down the slow
        // path by the first clause, so it was never the hole; the hole is the venue with
        // nothing to be ambiguous ABOUT, where the gate is silent by construction and the
        // fallback answers `Some(0)` — a client's typo trading the one book the node has,
        // with nothing anywhere saying so.
        //
        // Spelled as `is_none()` rather than as a resolution because this predicate's job
        // is to decide WHICH PATH a leg takes, not where it lands: every labelled leg goes
        // through the single-submit arm and that arm resolves it, refusing the unheld ones
        // BY NAME and routing the held ones to the account they name. A leg naming an
        // account that resolves to engine 0 anyway lands exactly where it would have —
        // this changes its path and not its destination, the same trade the unroutable
        // clause above already makes and argues. An account-LESS batch is byte-identical:
        // `r.account` is `None` for every leg any caller builds today, so the added clause
        // is a discriminant test that always passes and the predicate is the one it was.
        // A stopped PRIMARY (decision 0169) takes no batch: each leg re-enters the single-submit arm, which refuses it.
        // ⚠ AND NEITHER IS A LEG THE SINGLE SUBMIT TAKES A STEP FOR (`OrderIntent::preflight_form`'s `EachLeg`: each
        // leg as an `Order`, the owner's A4 of 2026-11-29): a release it holds, a contingency link it holds or
        // places linked, a pegged or visible-size order it may emulate, a reduce-only trigger order it may hold
        // itself. The batch's one call below takes none of those steps.
        let all_primary = !self.is_retired(0)
            && reqs.iter().all(|r| {
                r.account.is_none()
                    && batch_leg_is_plain(r)
                    && self.ambiguous_accounts(route, r.venue).is_none()
                    && self.route_of_venue(route, r.venue) == Some(0)
            });
        if !all_primary {
            // mixed venues: route each via the single-submit path (which mints + routes)
            let mut minted = Vec::with_capacity(reqs.len());
            for r in reqs {
                minted.extend(self.apply_intent_routed(
                    OrderIntent::Submit(Box::new(r)),
                    now,
                    cancel_intent,
                    route,
                ));
            }
            return minted;
        }
        let mut minted = Vec::with_capacity(reqs.len());
        // A leg that brought its own order client id asks the single submit's question (`refuse_explicit_order_client_id`): one the
        // node holds answered, holds in a core-held store or remembers from before its restart is refused in those
        // words and leaves the batch here, before its row or its journal record; the legs that pass go on as one batch.
        reqs.retain_mut(|r| {
            let was_minted = r.order_client_id.is_empty();
            let name = if was_minted {
                let (name, key) = self.mint_order_client_id(route, 0, r, None, false);
                r.order_client_id = key;
                name
            } else {
                if self.refuse_explicit_order_client_id(0, r.order_client_id, false) {
                    return false;
                }
                self.name_of_key(r.order_client_id)
            };
            // numbered as the single-submit arm numbers it (`number_lowered`: its row at zero included); a mint that
            // drew no text by its key; its key is filed with its facts
            if name.is_empty() {
                self.number_lowered_key_cold(r.order_client_id, 0);
            } else {
                self.number_lowered(&name, r.order_client_id, 0, was_minted);
            }
            // Same minted-order-client-id gap closure as the single-submit arm: journal each server-
            // minted request's resolved terms so its `execution_order` row can be seeded even when
            // it never fills (the explicit-order-client-id legs are already resolved in the write-ahead).
            //
            // The route key is engine 0's — `all_primary` above is exactly the statement
            // that every leg resolves it, and since that predicate asks `== Some(0)` the
            // statement now holds for every leg that reaches here rather than for every leg
            // but an unroutable one — so `journal_route_key` answers `None` on every box
            // whose engine 0 is its venue's default account, which is every box.
            if was_minted {
                self.journal_minted_submit(0, r, now);
            }
            // the id returned: its text, rendered from its key where its mint drew none
            minted.push(self.named(name, r.order_client_id));
            true
        });
        self.hot.engine.now_ms = now;
        // Capability preflight per leg (w2-task-5): a refused leg gets its synthesized
        // terminal lifecycle (same shape as the Submit arm); the survivors proceed as one
        // batch. The mixed-venue path above needs no twin of this — each of its legs
        // re-enters the Submit arm, which preflights it there.
        //
        // Caps row from the ROUTED engine, per leg, exactly as the Submit arm does. It is
        // spelled per LEG rather than hoisted to `self.hot.engine.venue` because the Submit arm
        // spells it that way and the two arms must not drift — `capabilities_venue`'s own doc is
        // the argument for the shape. It is NOT a hedge against a leg that resolves no
        // engine: `all_primary` above asks `== Some(0)`, so a leg naming a venue no engine
        // answers for never reaches this loop at all. It answers `false`, every leg
        // re-enters the Submit arm, and the identical `capabilities_venue(routed, …)` call THERE
        // keeps it on its own string (the unknown-venue affordance).
        let mut reqs: Vec<_> = reqs
            .into_iter()
            .filter(|r| {
                let routed = self.route_of_venue(route, r.venue);
                let deny = {
                    let tier = self.engine(routed.unwrap_or(0)).stated_tier();
                    self.capabilities_venue(routed, r.venue).preflight(r, tier).err()
                };
                match deny {
                    None => {
                        self.note_paper_admit(routed, r);
                        true
                    }
                    Some(deny) => {
                        self.synthesize_capability_reject(
                            0,
                            r,
                            (&deny.to_string(), deny.checked_error()),
                            now,
                        );
                        false
                    }
                }
            })
            .collect();
        // The survivors passed pre-trade: each records its delay label, as in the Submit arm.
        for r in &mut reqs {
            self.stamp_data_delay(r);
        }
        let mut outbox = EventBusOutbox::default();
        // shortcut: each surviving leg's number is found again by its key (one hash per leg of a batch, which is a
        // command, not a message); a batch that carried its numbers through the preflight filter would skip it.
        let slots: Vec<_> =
            reqs.iter().map(|r| self.hot.orders.id_on_key(0, r.order_client_id)).collect();
        self.hot.engine.submit_order_batch_as(&reqs, &slots, now, &mut outbox);
        // Contingency-aware drain (all-primary, so idx 0): a batched linked leg vetoed here
        // drives the cascade too — same guarantee as the single-submit path. Inert unless a
        // leg names a book entry (empty book ⇒ classifier no-op).
        if self.rare & RARE_EXECUTION_REPORTS != 0 {
            self.report_submitted(0, &reqs);
        }
        self.publish_and_drive_outbox(0, outbox, now, &reqs);
        self.pump_client();
        minted
    }

    /// The [`OrderIntent::Bracket`] arm of [`Self::apply_intent_routed`]: resolve the spec's
    /// account, refuse an ambiguous venue, take the sender's stem (refused whole when it is in use) or
    /// mint one, derive the three legs' order client ids from it, journal all three legs, preflight
    /// the bracket atomically, hold the exits and submit the entry.
    pub(super) fn lower_bracket(
        &mut self,
        spec: OrderBracket,
        now: i64,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        // **THE SPEC NAMES ITS ACCOUNT, resolved BEFORE the ambiguity gate below** — `lower_submit`'s
        // step for the same reason, and its argument is not repeated here: `routed_engine` answers
        // `None` for `EngineRoute::Payload`, so a bracket on a venue that runs two engines (a lane
        // twin beside the spot engine, or a labelled account) was refused as ambiguous whatever it
        // named. Resolving first hands the gate, the journal's route key, `capabilities_venue` and `route_of`
        // an `EngineRoute::Engine`. An unheld account is refused BY NAME before anything is minted
        // and never falls through to the venue's default book (`route_for_payload_account`).
        //
        // ⚠ `account: None` short-circuits to `route` and reaches none of this: a mounted strategy's
        // bracket (its route is the mount's engine, which `route_for_payload_account` also lets win)
        // and every spec written before the field take the path they always took.
        let route = match spec.account.as_ref() {
            None => route,
            Some(account) => {
                match self.route_for_payload_account(route, spec.venue.word(), account) {
                    Some(resolved) => resolved,
                    None => {
                        let (line, refusal) =
                            self.unheld_account_refusal("bracket", spec.venue, account);
                        self.note_group_unminted(
                            &line,
                            OrderGroupKind::Bracket,
                            spec.venue,
                            refusal,
                        );
                        self.pump_client();
                        return Vec::new();
                    }
                }
            }
        };
        // §4.2 row 1, the risk-INCREASING side of §4.5's law — the `Submit` arm's twin, and
        // refused BEFORE the three order client ids are minted for the same sequence-gap reason. A
        // bracket opens exposure; it is not a reducing verb even though two of its three
        // legs are protective, because the ENTRY is what decides the direction.
        if let Some(candidates) = self.ambiguous_accounts(route, spec.venue) {
            let line = Self::ambiguous_refusal("bracket", spec.venue, &candidates);
            let refusal = RefusalOrderGroup::AccountAmbiguous { accounts: candidates };
            self.note_group_unminted(&line, OrderGroupKind::Bracket, spec.venue, refusal);
            self.pump_client();
            return Vec::new();
        }
        let routed = self.route_of_venue(route, spec.venue);
        let engine_index = routed.unwrap_or(0);
        // ONE stem for the group (decision 0270): the SENDER's (`OrderBracket::order_client_id`, so a resend
        // names the same three legs), refused whole BEFORE anything is journaled when it is no v2 stem or a
        // leg of it is in use; else minted on the routed engine's plan, one sequence number (a v1 session's
        // stem mints each leg whole, entry, stop, take-profit, as before).
        // a minted stem's legs are keyed under its row (decision 0317), a sender's under the row its text names. A stem
        // carries no intent, so the table keys none as ours: its key is FOREIGN, its text the sender's, read once here
        // (a key of ours is a whole id, never a stem)
        // shortcut: the stem is read off its text (the render hands back the sender's stored text, no number written),
        // as the wire carries a stem as an id key; a typed stem on the wire (its row and `U`) would retire the read.
        let (stem, row) = match spec.order_client_id.filter(|key| !key.is_empty()) {
            None => self.mint_stem(route, engine_index),
            Some(key) => match (!key.is_ours())
                .then(|| OrderClientIdStem::given(self.name_of_key(key).as_str()))
                .flatten()
            {
                None => {
                    let refusal =
                        RefusalOrderGroup::NotAStem { order_client_id: self.name_of_key(key) };
                    return self.refuse_bracket_stem(&spec, refusal);
                }
                Some(stem) => {
                    if let Some(leg) =
                        self.stem_in_use(engine_index, &stem, &OrderClientIdLegRole::BRACKET)
                    {
                        self.refuse_order_id_in_use(engine_index, leg);
                        let refusal = RefusalOrderGroup::OrderIdInUse {
                            order_client_id: self.name_of_key(leg),
                        };
                        return self.refuse_bracket_stem(&spec, refusal);
                    }
                    let row = stem.row(self.hot.engine.registry.sessions());
                    (stem, row)
                }
            },
        };
        let entry_intent =
            self.order_client_id_intent(engine_index, spec.side, false, &spec.symbol);
        let exit_intent = self.order_client_id_intent(engine_index, -spec.side, true, &spec.symbol);
        let [en, stop_loss_role, take_profit_role] = OrderClientIdLegRole::BRACKET;
        let ((entry, entry_key), (stop_loss, stop_loss_key), (take_profit, take_profit_key)) = (
            self.mint_leg(engine_index, &stem, (entry_intent, en), row),
            self.mint_leg(engine_index, &stem, (exit_intent, stop_loss_role), row),
            self.mint_leg(engine_index, &stem, (exit_intent, take_profit_role), row),
        );
        // ⚠ The three order client ids get their `order_client_id_venue` row exactly when [`CoreThread::order_client_id_row_needed`] says so: a
        // non-primary engine, or an engine 0 that is a LABELLED account (route key `venue#LABEL`), however the
        // bracket reached it (it NAMED the account, or a mount routed it). The exits are released long after the
        // caller that knew the account is gone, and `held_release_engine`'s fallback re-derives the engine from
        // the VENUE: on a node whose engine 0 is a labelled account (the default one inactive at boot) that
        // later starts the default account at another index, the fallback is the DEFAULT engine, and both
        // reduce-only exits would go to a book that holds no position while the labelled one is left naked. A
        // default account at engine 0 keeps its cost of nothing; a row costs three map entries per bracket, a
        // command and not a message.
        // Each leg's number goes with it to the book (`place_linked_group`): no leg is looked up by its name.
        let group: Vec<(OrderIdKey, OrderCoreId)> =
            [(&entry, entry_key), (&stop_loss, stop_loss_key), (&take_profit, take_profit_key)]
                .into_iter()
                .map(|(leg, key)| (key, self.number_keyed(leg, key, engine_index)))
                .collect();
        // the legs' ids as the bracket returns and says them: rendered once from their keys where their mint drew no
        // text (a live core's)
        let (entry, stop_loss, take_profit) = (
            self.named(entry, entry_key),
            self.named(stop_loss, stop_loss_key),
            self.named(take_profit, take_profit_key),
        );
        let mut orders = build_bracket(&spec, entry_key, stop_loss_key, take_profit_key);
        for o in orders.iter_mut() {
            o.timestamp = now;
        }
        // Same minted-order-client-id gap closure as the Submit/SubmitBatch arms: all THREE bracket
        // legs (entry, SL, TP) are ALWAYS node-made here (minted, or derived from a sender's
        // stem, never a caller's whole id), and the write-ahead `Command`/`StrategySubmit`
        // record for this intent carries the pre-mint `OrderBracket` with no order client ids at all —
        // so without this, a leg that terminalizes without ever filling (e.g. the SL/TP
        // sibling canceled by its OCO partner's fill) has no recorded terms for a reader of
        // the journal to find. Gated on journaling being on; borrowed serialize; counts
        // against the same `journaled_since_snap` cadence. Cold path (order submission, not
        // the market-event fold), so the p99 gate is untouched.
        let rk = self.journal_route_key(engine_index, spec.venue);
        if let Some(journal) = self.cold.journal.get_mut() {
            for o in orders.iter() {
                journal.append_minted_submit(now, o, rk).expect("journal append");
                self.cold.journaled_since_snap += 1;
            }
        }
        self.engine_mut(engine_index).now_ms = now;
        // A STOPPED account refuses the WHOLE bracket (`refuse_for_stopped_account`): a mounted strategy
        // reaches it here through `EngineRoute::Mount`, past the edge's refusal.
        if self.is_retired(engine_index) {
            for o in &orders {
                self.refuse_for_stopped_account(engine_index, o, now);
            }
            self.pump_client();
            return vec![entry, stop_loss, take_profit];
        }
        // Capability preflight (w2-task-5), ATOMIC over the bracket: a bracket with a
        // child the venue's declared row cannot hold is refused WHOLE — submitting the
        // entry while refusing its protective stop would strand a naked position, and
        // letting the child through invites the silent-coercion class (a "stop" firing
        // immediately as market on a venue with no native trigger). The culprit carries
        // its machine-readable reason; each sibling carries `BRACKET_ATOMIC_REFUSED:
        // culprit=<order client id> leg=<name> venue=<venue>` so the group refusal is traceable from any leg.
        // The preflight also reads each leg's `reduce_only` against the row's `reduce_only_kinds`
        // (`PreflightDeny::ReduceOnly`): the exits are HELD until the entry fills and are never
        // preflighted again (`submit_resolved`), so this is the only place a venue that cannot
        // rest a reduce-only stop or limit (IG, Dukascopy's limit) can be told before the entry
        // is sent.
        // Caps row from the ROUTED engine, as in the Submit arm — every leg carries the
        // bracket's own `spec.venue`, so one resolution covers all three. Scoped so the
        // `&self` borrow ends before the `&mut self` refusal loop below.
        //
        // A `paper` engine's bracket is not judged by the row's reduce-only kinds (they are the LIVE
        // adapter's refusals; the simulator holds both exits), decision 0201: the engine's stated tier
        // rides along, and each admitted leg that the venue's row would have refused is said once.
        let tier = self.engine(engine_index).stated_tier();
        let refusal = {
            let capabilities_venue = self.capabilities_venue(routed, spec.venue);
            orders.iter().enumerate().find_map(|(i, o)| {
                capabilities_venue
                    .preflight(o, tier)
                    .err()
                    .map(|d| (i, d, capabilities_venue.venue()))
            })
        };
        if let Some((ci, deny, venue)) = refusal {
            let culprit = self.name_of_key(orders[ci].order_client_id);
            let reason = deny.to_string();
            // `build_bracket` fixes the leg order. The leg and the venue are on every sibling's reason
            // (the culprit's own names the kind and the venue), so whichever row an operator reads says
            // which exit the venue cannot hold, and where.
            let leg = BRACKET_LEGS[ci];
            let sibling = crate::runtime::refusals::RefusalCoreOrder::BracketSibling {
                culprit: culprit.clone(),
                leg,
                venue,
            };
            let sibling_reason = sibling.to_string();
            for (i, o) in orders.iter().enumerate() {
                let refused = if i == ci {
                    (reason.as_str(), deny.checked_error())
                } else {
                    (sibling_reason.as_str(), sibling.checked_error())
                };
                self.synthesize_capability_reject(engine_index, o, refused, now);
            }
            let legs = vec![entry.clone(), stop_loss.clone(), take_profit.clone()];
            self.note_group(
                &NoteCoreOrder::BracketLegRefused { venue, leg, refusal: deny },
                OrderGroupKind::Bracket,
                OrderGroupVerdict::RefusedWhole {
                    refusal: RefusalOrderGroup::LegRefused {
                        leg: u32::try_from(ci).unwrap_or(u32::MAX),
                        reason,
                    },
                },
                spec.venue,
                legs,
            );
            self.pump_client();
            return vec![entry, stop_loss, take_profit];
        }
        self.place_linked_group(
            engine_index,
            routed,
            Vec::from(orders),
            &group,
            OrderGroupKind::Bracket,
            now,
        );
        vec![entry, stop_loss, take_profit]
    }

    /// Refuse a bracket whose SENDER's stem cannot be placed (`refusal`), whole and before anything is
    /// journaled or sent: one ring line in the refusal's words, and nothing to name.
    #[cold]
    #[inline(never)]
    fn refuse_bracket_stem(
        &mut self,
        spec: &OrderBracket,
        refusal: RefusalOrderGroup,
    ) -> Vec<OrderClientId> {
        let (venue, symbol) = (spec.venue, spec.symbol);
        self.note_group(
            &NoteCoreOrder::BracketRefusedWhole { venue, symbol, refusal: refusal.clone() },
            OrderGroupKind::Bracket,
            OrderGroupVerdict::RefusedWhole { refusal },
            spec.venue,
            Vec::new(),
        );
        self.pump_client();
        Vec::new()
    }

    /// The tail [`Self::lower_bracket`] and `lower_order_list` share once a linked group passed its
    /// atomic preflight WHOLE: say each paper admit, stamp each leg's delay label, record every leg's
    /// links in the book, HOLD every leg with an unfilled parent (`kind` names it on the note, `bracket exit <order
    /// client id> held pending entry fill` or `order list leg ...`, whose typed twin `note_group` writes), then submit
    /// the rest as plain orders. `group` is each leg's number, as its lowering numbered it (`number_lowered`): the
    /// book, the held map and the registry take every leg by it.
    pub(super) fn place_linked_group(
        &mut self,
        engine_index: usize,
        routed: Option<usize>,
        mut orders: Vec<OrderRequest>,
        group: &[(OrderIdKey, OrderCoreId)],
        kind: OrderGroupKind,
        now: i64,
    ) {
        for o in &orders {
            self.note_paper_admit(routed, o);
        }
        // Live-runtime OTO/OCO submit-hold (the WHOLE bracket): record all three legs'
        // linkage in the shared book, then submit ONLY the OTO entry and HOLD the protective
        // exits off the venue until the entry fills (`drive_contingency_on_fill` releases
        // them). This is the emulation the feature exists for — a stop-loss / take-profit
        // sitting live at the venue before the entry fills is a naked order that can trigger
        // and open an unwanted position; holding it is what makes the bracket an atomic OTO.
        // `build_bracket` stamps the entry active (no parent) and sl/tp held (parent =
        // entry), so the split falls straight out of `is_held`. `order_client_id_venue` for all three is
        // already recorded above, so a later release/cancel routes correctly.
        self.engine_mut(engine_index).now_ms = now;
        // The bracket passed pre-trade whole: every leg records its delay label (decision 0140),
        // as in the Submit arm, and each leg not real-time gets its own note.
        for o in &mut orders {
            self.stamp_data_delay(o);
        }
        for o in &orders {
            if has_contingency_links(o) {
                self.insert_book_leg(engine_index, group, o);
            }
        }
        // ORDERING IS LOAD-BEARING: hold EVERY exit into `held_orders` FIRST, THEN submit the
        // entry. The entry's `submit_order` can be vetoed by the RiskGate right here (an
        // `OrderDenied` in its outbox), and `publish_and_drive_outbox` then cascade-drops the
        // entry's held children. If the children were still being inserted AFTER the entry
        // submit, that cascade would find them gone from the book and the loop would go on to
        // submit them to the venue — a naked exit on a denied entry. So exits are fully held
        // before the entry can be denied.
        let mut entries = Vec::new();
        for o in orders {
            let leg = self.number_in_group(engine_index, group, o.order_client_id);
            if self.cold.contingency.is_held(leg) {
                // a ring that keeps no line keeps no group note either (`note_group`): nothing to build
                if self.keeps_recent() {
                    let name = self.name_of_key(o.order_client_id);
                    let order = name.clone();
                    let held = match kind {
                        OrderGroupKind::Bracket => NoteCoreOrder::BracketExitHeld { order },
                        OrderGroupKind::OrderList => NoteCoreOrder::ListLegHeld { order },
                    };
                    self.note_group(&held, kind, OrderGroupVerdict::LegHeld, o.venue, vec![name]);
                }
                self.cold.held_orders.with(&mut self.rare, |s| s.insert(leg, o));
            } else {
                entries.push((leg, o));
            }
        }
        for (leg, o) in entries {
            // the OTO entry goes to the venue as a PLAIN order (the core owns the linkage in
            // its book) — see `strip_contingency_links`. A RiskGate veto here drives the
            // cascade via `publish_and_drive_outbox`, dropping the held exits.
            let plain = strip_contingency_links(o);
            let linked = self.linked_exits_named(leg);
            self.send_live_leg(engine_index, (leg, &plain), linked, now);
        }
        self.pump_client();
    }

    /// THE send of `plain`, a leg of a linked group live at once, numbered `leg`, its links stripped (the core owns them in
    /// its book, `strip_contingency_links`): [`Self::place_linked_group`]'s every live leg and [`Self::lower_submit`]'s lone
    /// one. Its engine is told the leg's group `linked` (`linked_exits_named`, `vike_execution::Engine::linked_exits`) for
    /// the send alone, so the spot rule counts it and its live linked legs as ONE claim on a holding; then its outbox is
    /// driven contingency-aware, so a RiskGate veto cascade-drops its held exits. Cold: once per live leg of a linked order (a
    /// strategy's `submit_bracket` reaches it on its bar), never per message of a bar or a quote with no such order.
    #[cold]
    #[inline(never)]
    fn send_live_leg(
        &mut self,
        engine_index: usize,
        (leg, plain): (OrderCoreId, &OrderRequest),
        linked: Option<vike_execution::execution_engine::LinkedExits<OrderIdKey>>,
        now: i64,
    ) {
        let engine = self.engine_mut(engine_index);
        engine.linked_exits = linked;
        let mut outbox = EventBusOutbox::default();
        engine.submit_order_as(plain, Some(leg), now, &mut outbox);
        engine.linked_exits = None;
        let submitted = std::slice::from_ref(plain);
        if self.rare & RARE_EXECUTION_REPORTS != 0 {
            self.report_submitted(engine_index, submitted);
        }
        self.publish_and_drive_outbox(engine_index, outbox, now, submitted);
    }

    /// Journal one SERVER-MINTED request's resolved terms (`append_minted_submit`) under the route
    /// key of the engine it was routed to — the write [`Self::lower_submit`],
    /// [`Self::lower_submit_batch`] and [`Self::lower_combo`] each make once they have minted a
    /// order client id. Each caller keeps its own `if minted` gate.
    ///
    /// [`Self::lower_bracket`] keeps its own spelling of this write: it resolves ONE route key for
    /// all three legs and appends them inside one journal borrow, so calling this once per leg
    /// would resolve that key three times (and allocate it three times on a labelled engine).
    ///
    /// `#[inline]`: a core that journals nothing (a history core) asks one test here and calls nothing.
    #[inline]
    pub(super) fn journal_minted_submit(
        &mut self,
        engine_index: usize,
        req: &OrderRequest,
        now: i64,
    ) {
        // a core that journals nothing (a history core) builds nothing for the record
        if self.rare & RARE_JOURNAL != 0 {
            self.write_minted_submit(engine_index, req, now);
        }
    }

    /// [`Self::journal_minted_submit`]'s write, on a core that journals.
    #[inline(never)]
    fn write_minted_submit(&mut self, engine_index: usize, req: &OrderRequest, now: i64) {
        // ⚠ The route key is resolved BEFORE the journal borrow, not inside it: the
        // `&self` read of the routed engine and the `&mut self.journal` of the append
        // cannot overlap. `None` on every single-account box, so this allocates nothing
        // there whether journaling is on or off.
        let rk = self.journal_route_key(engine_index, req.venue);
        // a modify's new order names the one it replaces (set around its submit by `place_replacement`),
        // so a restore gives it that order's owner with no `StrategySubmit` of its own
        let replaces = self.engine(engine_index).replacing;
        if let Some(journal) = self.cold.journal.get_mut() {
            // a HELD record counts toward the cadence when it is framed (`frame_held_submits`), never when dropped
            let held = journal.deferred_submits().is_some();
            journal
                .append_minted_submit_replacing(now, req, rk, replaces.as_ref())
                .expect("journal append");
            self.cold.journaled_since_snap += u64::from(!held);
        }
    }

    /// [`Self::lower_submit`]'s mint of a cancel-then-new modify's pending successor (`apply/modify.rs`'s
    /// `place_replacement`), taken: the caller tested [`RARE_SUCCESSOR`], so a mint with none calls nothing.
    #[cold]
    #[inline(never)]
    fn take_order_client_id_successor(&mut self) -> Option<OrderIdKey> {
        self.cold.order_client_id_successor.with(&mut self.rare, Option::take)
    }

    /// [`Self::lower_submit`]'s list-version stamp of an OUO leg's journal (the caller tested [`RARE_JOURNAL`]).
    #[cold]
    #[inline(never)]
    fn stamp_journal_order_list_version(&mut self) {
        if let Some(journal) = self.cold.journal.get_mut() {
            journal.stamp_order_list_version();
        }
    }
}
