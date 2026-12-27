//! HOT: the lowering of one order (`lower_submit`, its body `lower_submit_as`) and the per-order steps it asks in
//! line: the stopped account's test (`refuse_for_stopped_account_as`), the paper note's (`note_paper_admit`), the
//! id it returns (`named`) and the minted-submit journal's test (`journal_minted_submit`): every order of a usual
//! run. The role's contract, the steps an order kind or a rare state brings (each `#[cold]`) and the group verbs:
//! `crates/vike-core/src/runtime/cold/submit.rs`.

use crate::runtime::hot::apply::has_contingency_links;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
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
    ///
    /// How often: once per order the core lowers alone that is not a PLAIN one or is a reduce-only one (a plain market
    /// close), and once per leg of a batch or a linked
    /// group, in a backtest and live; one test unless the order is reduce-only.
    #[inline]
    pub(crate) fn note_paper_admit(&mut self, routed: Option<usize>, req: &OrderRequest) {
        if req.reduce_only {
            self.note_paper_reduce_only(routed, req);
        }
    }

    /// [`Self::refuse_for_stopped_account`] of an order the lowering numbered `slot` already, refused by the number
    /// ([`Self::synthesize_capability_reject_as`]): whether it was refused. `#[inline]`: one test on every order of an
    /// account that runs, its refusal out of line.
    ///
    /// How often: once per order the core lowers alone (every copy of `lower_submit_as`), in a backtest and live; its
    /// refusal out of line.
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
    /// **`DRAINED`: the drain's fast path's own submit** (`CoreThread::lower_drained_submit`; the owner's go of
    /// 2026-12-16). Its request was written field by field by the drain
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
    /// constant `false`, never a second spelling of it, and a debug build asserts the predicate there. The late judges'
    /// PLAIN row is drained too (`CoreThread::drain_submission_late`: the same request write, on a core that journals
    /// nothing, through `CoreThread::apply_journaled_strategy_intent`).
    /// `#[inline(never)]`: each instantiation has one caller (the drained PLAIN one those two), and stays out of line.
    ///
    /// **`TOLD`: the told lane's submit** (`CoreThread::lower_told_submit`, a book that asked for the in-bar facts):
    /// right before the order is handed to its engine, after every core-side hold and refusal, the facts
    /// (`CoreCold::told_facts`) are told to that engine's book under the order's key ([`Self::tell_in_bar_facts`]).
    /// A copy of its own, so the two others carry nothing of it. An order the core holds (a release, an emulated kind,
    /// a held OTO leg) is sent later through the plain copies and hears none.
    ///
    /// This is [`Self::lower_submit_as`] with `PLAIN` off: that one is the body (the `#[inline(never)]` function the
    /// `DRAINED` paragraph names), and its doc says what `PLAIN` is.
    ///
    /// How often: once per order that is not a fast path's PLAIN one; a forwarder, in line.
    #[inline]
    pub(in crate::runtime) fn lower_submit<const DRAINED: bool, const TOLD: bool>(
        &mut self,
        req: Box<OrderRequest>,
        now: i64,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        self.lower_submit_as::<DRAINED, TOLD, false, false>(req, now, route)
    }

    /// [`Self::lower_submit`]'s body, which says what it does and what `DRAINED` and `TOLD` are.
    ///
    /// **`PLAIN`: a drain's fast path's PLAIN order** (`CoreThread::drain_submission`'s `PLAIN`: a market order or a
    /// limit, `Gtc`, with no trigger and no term of another kind; the plain order path, the owner's order of
    /// 2026-12-25). The steps below that an order KIND brings cannot fire on it, and its copies ask none of
    /// them: the core-held stop's arm (no trigger kind), a modify's pending successor (a
    /// replacement's own, set around its own lowering alone: a debug build asserts none waits here), the emulation
    /// (not pegged, no visible size) and with it the engine's tier, the
    /// release's two tests (it names none), the lone OUO leg's rule and the linked leg's hold (no contingency type, no
    /// link) and the paper note of a reduce-only order. Its capability preflight is its venue's plain door
    /// (`CapabilitiesVenue::preflight_plain`: one load and one bit test, the full preflight's answer for such an
    /// order at every tier), and the full preflight is asked only for the words of an order that door refuses
    /// ([`Self::submit_plain_denial`]). As with `DRAINED`, each skipped step's predicate is the constant `false`, never
    /// a second spelling of it, and a debug build asserts the predicate there. Everything that is no order kind (the
    /// account, the ambiguity gate, the mint, the journal's record, a stopped account, the data delay) is the body
    /// every submit takes. Two copies: the one a core that journals
    /// nothing takes (`DRAINED`: the fast path's own lowering, `CoreThread::lower_drained_submit`, and the late judges'
    /// row through `CoreThread::apply_journaled_strategy_intent`) and a journaling core's (that function's).
    ///
    /// **`REDUCE_ONLY`: that PLAIN order is a reduce-only MARKET order** (a strategy's market close; the fork's word,
    /// `false` with `PLAIN` off, where the request's flag is read as ever). Its copies ask what the flag brings where
    /// the full lowering asks it: the engine's stated tier and the FULL preflight with it (the row's reduce-only kinds,
    /// which a `paper` tier is not judged by), the paper note of a reduce-only order, and its engine's plain door told
    /// so (`Engine::submit_order_owned_plain`'s `REDUCE_ONLY`). The core-held stop's arm stays skipped: a market is no
    /// trigger kind, which that arm asks first.
    ///
    /// **Its engine's door is the plain one** where the order is HANDED to its engine (a core that states no execution
    /// report): `Engine::submit_order_owned_plain`, the request written plain (`vike_model::OrderRequestPlain::write`)
    /// as the LAST write of it, after the mint and the data delay. ⚠ That writer REWRITES the request's kind and tests
    /// nothing but a limit's price: an order of another kind lowered by a `PLAIN` copy would leave as a plain order,
    /// and every debug assert behind that door would hold by construction. So the fork is the ONLY guard
    /// (`CoreThread::drain_submission_alone`: `BufferedSubmit::plain`, and a market where it is reduce-only; `PLAIN` is
    /// `true` through it alone), and a debug build asserts here, on the request, that the writer has nothing to change,
    /// as `CoreThread::drain_submission` asserts it on the row. A limit at no finite price (the writer's `Err`; no verb
    /// buffers one plain) takes the door every order takes, `Engine::submit_order_owned`, which refuses it. An order
    /// LENT to its engine (a core that journals or states reports) takes the full door too.
    ///
    /// How often: once per order, of any kind, the core lowers alone (never per market message); each copy has one
    /// caller, the drained PLAIN one those two; the `REDUCE_ONLY` copies once per plain market close.
    #[inline(never)]
    #[expect(
        clippy::too_many_lines,
        reason = "one order's lowering, its steps and a debug build's asserts in line, not cut yet"
    )]
    pub(in crate::runtime) fn lower_submit_as<
        const DRAINED: bool,
        const TOLD: bool,
        const PLAIN: bool,
        const REDUCE_ONLY: bool,
    >(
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
        // what a PLAIN order is (the method doc): each step its kind makes moot is skipped below
        debug_assert!(
            !PLAIN
                || (matches!(
                    req.order_type,
                    vike_model::OrderType::Market | vike_model::OrderType::Limit
                ) && req.reduce_only == REDUCE_ONLY
                    && (!REDUCE_ONLY || matches!(req.order_type, vike_model::OrderType::Market))
                    && req.release.is_none()
                    && !has_contingency_links(&req)
                    && self.rare & (RARE_SUCCESSOR | RARE_RELEASING) == 0),
            "a PLAIN order is a market order or a limit, reduce-only exactly where its copy says so and then a market, \
             with no release and no link, no replacement's successor waits for its mint and it is no release"
        );
        const { assert!(PLAIN || !REDUCE_ONLY, "`REDUCE_ONLY` is a PLAIN copy's word") };
        // A HELD order's release (`held_release.rs`): `apply_routed_order` took it out of the table
        // already, so every answer below (sent, refused, expired) ends the hold. One `bool` read; none on a drained
        // submit nor on a PLAIN one, which is neither a release nor a replacement (the method docs: each sets and
        // clears the bit around its own lowering).
        let releasing = !DRAINED && !PLAIN && self.rare & RARE_RELEASING != 0;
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
        // The ordering is the rule, not an optimisation. `ambiguous_accounts` asks
        // `routed_engine(route, venue).is_some()`, and for `EngineRoute::Payload` that is
        // `None` UNCONDITIONALLY — an `EngineRoute` carries no account. So asked first, a wire
        // order on a two-account venue would be refused as AMBIGUOUS before routing was
        // consulted at all, whatever it said: the sender named a book and the refusal would
        // tell them to name a book. Resolving first turns the statement into an
        // `EngineRoute::Engine`, and everything downstream — the gate, the write-ahead
        // route key, `capabilities_venue`, `route_of_venue` — is handed a determined destination.
        //
        // ⚠ **`None` short-circuits to `route` and reaches none of this.** Every strategy order,
        // every ticket that names no account and every journal replay of one carries no account,
        // so this arm is a discriminant test and nothing else for them — no lookup, no allocation.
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
        // ⚠ Cost: one `is_empty` on every account-less submit of a node whose accounts all run,
        // and the lookups only when something does not run. The `N = 0`
        // affordance for an id nobody named (a sim or test venue) stands: it is refused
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
        // sender did not name — strictly worse than a misroute to the default book, which puts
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
        // ⚠ ROUTED BEFORE THE MINT AND THE JOURNAL WRITE:
        // the write-ahead record has to carry the RESOLVED route key, and the mint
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
        // below, which takes the submit whole: asked after it, a stop under a held id would be armed and its id dropped.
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
        // its arm id. Costs two discriminant tests on a submit that is not a stop. An
        // order held for its release is not asked: the preflight below refuses what the row cannot rest. Nor is a
        // PLAIN order, which is no stop (the method doc).
        if !PLAIN && req.release.is_none() && self.arm_core_held_stop(&req, now, route) {
            return Vec::new();
        }
        // The capability row of the ROUTED engine and its STATED tier, and whether that engine EMULATES the order
        // (decision 0275): read ONCE here, before the mint, which reads whether it is emulated, and judged by the
        // preflight below. Nothing between moves what they read (the mint writes the order's id alone).
        //
        // The caps row comes from the ROUTED ENGINE (`Self::capabilities_venue`), not from `req.venue` — the request's
        // venue is what routed it, and routing is a per-ACCOUNT question while a caps row is a per-EXCHANGE fact.
        // A routed request's venue IS the engine's, and the reason it is spelled this way is in
        // `capabilities_venue`'s own doc: reading the routing string would let a per-account key silently skip every
        // check below rather than fail closed. The engine's STATED tier rides along (`Engine::stated_tier`: two field
        // loads and a compare on a value this arm already reads the engine for): a `paper` book is not judged by the
        // row's reduce-only kinds, which are the LIVE adapter's refusals (decision 0201). An order kind the venue does
        // not hold is judged as its CHILD would be (`emulated.rs`): two compares on every other order.
        //
        // ⚠ A PLAIN order reads no emulation (the method doc): no venue emulates it. Nor the tier, as its plain door
        // answers for every tier, but a reduce-only one's (`REDUCE_ONLY`), which its full preflight judges by; `tier`
        // is `None` on the other copies, which read it nowhere below.
        let capabilities_venue = self.capabilities_venue(routed, req.venue);
        let (tier, emulation) = if PLAIN {
            debug_assert!(
                capabilities_venue
                    .emulation(&req, self.engine(engine_index).stated_tier())
                    .is_none(),
                "no venue emulates a PLAIN order"
            );
            (if REDUCE_ONLY { self.engine(engine_index).stated_tier() } else { None }, None)
        } else {
            let tier = self.engine(engine_index).stated_tier();
            (tier, capabilities_venue.emulation(&req, tier))
        };
        // the sequence a candidate's id is minted under, when the generator minted it
        let mut minted_at = None;
        if minted {
            let drawn = self.hot.order_client_id_gen.sequence();
            // A cancel-then-new modify's pending successor (`R<n>`, `cold/modify.rs`'s `modify_successor`) is this
            // mint's id. Never a PLAIN order's (the method doc).
            let successor = if !PLAIN && self.rare & RARE_SUCCESSOR != 0 {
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
                        && (PLAIN || req.release.is_none())
                        && (DRAINED || PLAIN || !has_contingency_links(&req))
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
        // The write-ahead `Command` that carried this submit had
        // an EMPTY order client id (the mint just happened, AFTER that record), so journal the now-
        // RESOLVED request so a reader of the journal can tie the minted order client id to its terms even for
        // an order that terminalizes without ever filling. Only when we actually minted (an
        // explicit-order-client-id submit is already fully resolved in its write-ahead `Command`), and gated on
        // journaling being on (`journal_minted_submit`). A drained submit's core journals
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
        // Capability preflight, the sibling of the Combo arm's supports_combo
        // gate: an order the venue's declared `VenueCapabilities` row cannot honor is refused HERE
        // — a synthesized terminal lifecycle with a machine-readable reason — instead of
        // reaching the adapter to be silently coerced (a "stop" firing as an immediate
        // market, a non-GTC TIF resting GTC). AFTER the journal write on purpose (a
        // refused order is exactly the audit trail worth keeping — the combo-arm
        // doctrine); the order client id is still returned, matching this arm's RiskGate-denial
        // shape (the refusal events NAME the order). The row, the tier and the emulation are the ones read before the
        // mint, above. No allocation on the accepted path (the `Result` is `Ok(())`). A PLAIN order asks its venue's
        // plain door, and the full preflight only for the words of one that door refuses (the method doc); a reduce-only
        // one asks the full preflight at its tier, which judges the row's reduce-only kinds as for any order.
        let deny = if PLAIN && REDUCE_ONLY {
            capabilities_venue.preflight(&req, tier).err()
        } else if PLAIN {
            if capabilities_venue.preflight_plain(&req) {
                None
            } else {
                self.submit_plain_denial(routed, &req)
            }
        } else {
            match emulation {
                None => capabilities_venue.preflight(&req, tier).err(),
                Some(_) => {
                    capabilities_venue.preflight(&vike_venues::emulated_child(&req), tier).err()
                }
            }
        };
        if let Some(deny) = deny {
            self.submit_preflight_denied(engine_index, &req, deny, now, slot);
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        // A lone OUO leg is judged as the list it belongs to would be (`lower_order_list`), and once
        // accepted it raises the journal's format as an accepted list does: one discriminant compare
        // on every other submit; none on a drained one, which names no contingency type (the method doc), nor on a
        // PLAIN one (the same, and its copies hold no tier).
        if !DRAINED
            && !PLAIN
            && req.contingency_type == Some(vike_model::ContingencyType::Ouo)
            && self.submit_ouo_leg(engine_index, routed, tier, &req, now, slot)
        {
            self.pump_client();
            return vec![self.named(name, minted_key)];
        }
        // a PLAIN order that is not reduce-only meets nothing the note asks
        if !PLAIN || REDUCE_ONLY {
            self.note_paper_admit(routed, &req);
        }
        // The order PASSED pre-trade: record the delay label of the data it was priced off
        // (decision 0140) with it. A RECORD, never a gate — nothing below reads it to refuse or
        // hold — and the core's own table is the authority, so a caller's value is overwritten.
        // One `is_empty` branch on a core whose feeds label nothing; one note per order priced off
        // data that is not real-time (`cold/data_delay.rs`).
        self.stamp_data_delay(&mut req);
        // An order with a RELEASE is held by the core until it holds (`held_release.rs`): accepted and
        // preflighted above, sent at its release, unless its venue holds a time release itself (the row's
        // `release` word: then it goes now, with its release). One `Option` test on every other submit; none on a
        // PLAIN one, which names no release.
        if !PLAIN && req.release.is_some() && !self.release_held_by_venue(routed, &req) {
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
        // recorded in the shared book (plain orders are never inserted). If
        // it is a HELD exit (has a parent that has not filled), it must NOT go live to the
        // venue yet — store its resolved request and return; its parent's fill releases it
        // (`drive_contingency_on_fill`). An ENTRY / link-free leg (not held) falls through to
        // the normal submit below. Its engine was filed with its number above (`note_order_engine`, and
        // `OrderFacts::row` where `order_client_id_row_needed` says so), so a later release/cancel routes to the
        // right engine. A drained submit carries no link (the method doc), nor does a
        // PLAIN one.
        if !DRAINED && !PLAIN && has_contingency_links(&req) {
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
                // A PLAIN order takes its engine's plain door, written plain LAST (the method doc). ⚠ The writer
                // rewrites the request's kind, so what the drain wrote must be plain already, but for a limit at no
                // finite price: the one request the writer hands back, for the door every order takes.
                let sent = if PLAIN {
                    debug_assert!(
                        req.is_plain() || {
                            let mut priced = req.clone();
                            priced.price = Some(0.0);
                            req.price.is_some_and(|p| !p.is_finite()) && priced.is_plain()
                        },
                        "the plain writer would change this request: an order of another kind reached a PLAIN lowering"
                    );
                    let price = req.price;
                    match vike_model::OrderRequestPlain::write(req, price) {
                        Ok(plain) => engine.submit_order_owned_plain::<REDUCE_ONLY>(
                            plain,
                            slot,
                            names,
                            hint_slot,
                            by_return,
                            now,
                            &mut outbox,
                        ),
                        Err(req) => engine.submit_order_owned(
                            req,
                            slot,
                            names,
                            hint_slot,
                            by_return,
                            now,
                            &mut outbox,
                        ),
                    }
                } else {
                    engine.submit_order_owned(
                        req,
                        slot,
                        names,
                        hint_slot,
                        by_return,
                        now,
                        &mut outbox,
                    )
                };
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

    /// `name`, the id a lowering returns or says: rendered from `key` when it is EMPTY, a mint that drew no text (a
    /// history core's plain order, decision 0270's amendment of 2026-12-08; a live core's every mint); every other name
    /// as it is.
    ///
    /// How often: once per order `lower_submit_as` returns by its id (each one the drain does not read back by number,
    /// and each of its refusals), in a backtest and live; once per leg a group's lowering returns.
    pub(in crate::runtime) fn named(&self, name: OrderClientId, key: OrderIdKey) -> OrderClientId {
        if name.is_empty() { self.name_of_key(key) } else { name }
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
    ///
    /// How often: once per minted order of a lowering that is not the drain's own (`lower_submit_as` with `DRAINED`
    /// off), in a backtest and live, one test on a core that journals nothing; once per minted leg of a batch and per
    /// combo.
    #[inline]
    pub(in crate::runtime) fn journal_minted_submit(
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
}
