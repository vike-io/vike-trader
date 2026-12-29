//! The order-write vocabulary: [`OrderIntent`], every ORDER-SCOPED instruction the core accepts, the
//! payloads of an emulated arm ([`ConditionalIntent`], [`ConditionalKindTerms`], [`ConditionalAdjust`]) and of a
//! rebalance ([`RebalanceRequest`], [`RebalanceLeg`], [`RebalanceOptions`]). They
//! live beside [`OrderRequest`] so the order-verb safety rules (`intent_rules.rs`: exhaustive methods of
//! [`OrderIntent`]) are vocabulary the tradehub's control door and the core both read
//! (`docs/decisions/0311-order-verb-safety-rules-are-exhaustive-matches-on-orderintent-in-vike-model-read-by-the-door-and-the-core.md`).
//! A `pub(crate)` module: every name is spelled from the crate root.
//!
//! **A journaled payload is a persisted schema.** `vike_execution::Command` carries these inside
//! `vike_execution::Ingest::Command`, so a field added later is `#[serde(default)]` so an old journal still
//! replays, and an optional one also `skip_serializing_if` so a payload that does not use it keeps its
//! pre-field bytes. A NEW variant replays old journals unchanged, but a journal containing it needs the new
//! binary.
//!
//! **A venue is a [`Venue`] and a symbol a [`Symbol`] here, never text** (identity seam PR 9): each
//! producer parses its text ONCE at its door, and both write the word they always did, so a payload's
//! journal and wire bytes are unchanged. A venue word this build does not know is a decode REFUSAL.

use vike_marketdata::Symbol;

use crate::orders::client_id::OrderIdKey;
use crate::{OrderRequest, Venue};

/// Every ORDER-SCOPED instruction the core accepts — the ONE write contract. Both the external
/// Command path and the LiveBroker strategy drain lower into the core's single `apply_intent`
/// site, so mint + RiskGate are STRUCTURAL on every order path. Serde: journaled inside
/// `Ingest::Command`. Payloads boxed like `Command` variants. `Clone` for the journal's held submit, kept as its owned
/// twin (`crates/vike-journal/src/writer/append.rs`'s `held_submit`: a writer holds no read face to decode it back).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum OrderIntent {
    /// Empty `order_client_id` ⇒ the runtime mints one; non-empty respected.
    Submit(Box<OrderRequest>),
    SubmitBatch(Vec<OrderRequest>),
    /// The order its key names in the core's table, written as its text there (the journal's `O`, the serde): a door
    /// parses an operator's text once, a strategy's drain hands over the key its mint filed.
    Cancel(OrderIdKey),
    CancelBatch(Vec<OrderIdKey>),
    Modify {
        order_client_id: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        /// The trigger price to move a trigger order's trigger to, beside `new_price` (a stop-limit's
        /// or a take-profit's limit). Where the two land on each kind is `vike_model::modified_prices`
        /// (an explicit trigger wins on a stop). `None` is every modify written before the field, and
        /// is skipped on the wire, so their journal bytes are unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_trigger_price: Option<f64>,
    },
    /// Actively re-confirm one order's status with the venue (order-scoped `QueryOrder`).
    Confirm(OrderIdKey),
    /// None/None = ALL engines + clear ALL conditional books; Some(v)/Some(s) = every account of
    /// that venue + clear that (venue,symbol) book; Some(v)/None = every account of that venue +
    /// clear that venue's books; None/Some = ignored (surfaced to recent-events).
    MassCancel {
        venue: Option<Venue>,
        symbol: Option<Symbol>,
        /// **WHICH ACCOUNT of `venue` this cancel is for** — the risk-REDUCING verbs' half of the
        /// account-routing seam
        /// (`docs/superpowers/specs/2026-09-22-the-order-payload-names-its-account-design.md`
        /// §4.4); [`Self::Flatten`] and [`Self::MarketExit`] carry the same field, and this is
        /// the one statement of its three states:
        ///
        /// * `None` — the verb keeps its reach EXACTLY: every account of `venue`, or every engine
        ///   when `venue` is `None` too (§4.5 of
        ///   `docs/superpowers/specs/2026-09-13-the-wire-names-an-account-from-the-misroute.md`:
        ///   the sender meant all of them). Every internal producer (the dead-man, the shutdown
        ///   sweep, a strategy's `mass_cancel`, the panic button's own legs) passes it.
        /// * `Some(account)` of a venue — THAT account's book only. `vike_core` resolves it to the typed
        ///   account key and refuses by name when no engine carries it, never widening back to
        ///   the venue: a narrowed verb that silently fanned out would reduce books nobody named.
        /// * `Some(account)` with NO venue — refused: a label names one book OF a venue, so on its
        ///   own it resolves to nothing.
        ///
        /// ⚠ **Serde goes through `vike_model::accounts::account_keys::wire_account_option`**, as
        /// `vike_model::OrderRequest::account` does: the wire admits `DEFAULT`, and
        /// `AccountLabel`'s own `Serialize` refuses `AccountLabel::Default`, so the plain impls
        /// would panic the fold thread's journal writer on that spelling.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::accounts::account_keys::wire_account_option"
        )]
        account: Option<crate::accounts::account_keys::AccountLabel>,
    },
    /// Close the (venue, symbol) net position: reduce-only market for |position|, resolved at
    /// apply time. No-op when flat. An account-less flatten closes that position on EVERY account
    /// of `venue`; `account` narrows it to one (the three states: [`Self::MassCancel`]'s field).
    Flatten {
        venue: Venue,
        symbol: Symbol,
        /// See [`Self::MassCancel`]'s `account`. `venue` is never absent here, so the no-venue
        /// refusal cannot arise.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::accounts::account_keys::wire_account_option"
        )]
        account: Option<crate::accounts::account_keys::AccountLabel>,
    },
    /// PANIC BUTTON — "get me out": cancel every live order, then flatten every open position.
    ///
    /// A COMPOUND verb: no state of its own, no orders minted directly. The runtime EXPANDS it at
    /// apply time into one [`Self::MassCancel`] applied FIRST, then one [`Self::Flatten`] per
    /// non-flat position (derived from the POST-cancel account, in the `Account`'s own (venue,
    /// symbol, position_side) insertion order), each lowered through the SAME `apply_intent` site,
    /// so mint → RiskGate → client stays structural.
    ///
    /// **USABLE FROM A HALTED CORE — no precondition.** `RiskGate` admits a POSITION-COVERED
    /// reduce under `Halted` (`vike_model::is_covered_reduce`), which is exactly the shape a
    /// flatten leg mints (side opposite the position, qty `|position|`), so the exit runs under
    /// `Active`, `Reducing` and `Halted` alike; under a halt the runtime logs a warning + a
    /// `recent` note saying it is PROCEEDING. A kill switch must stop opening risk, never trap
    /// you in it.
    ///
    /// **BEST-EFFORT, NOT ATOMIC.** Against a real venue the mass-cancel is fire-and-forget over
    /// the adapter's actor thread: its ACKs may land after the flatten legs are already on the
    /// wire, and a resting order can still fill after a flatten leg. Re-issue the exit if the
    /// board is not flat afterwards.
    ///
    /// `venue: None` = every engine (global exit); `Some(v)` = every account of that venue;
    /// `Some(v)` + `account` = that ONE account of it. A flat, order-free book is a no-op beyond
    /// the mass-cancel. ⚠ **The unscoped panic button — `venue: None, account: None` — reaches
    /// every engine and no gate of the account family may ever refuse it**: naming an account is
    /// an OPT-IN narrowing of an exit, never a precondition for one.
    MarketExit {
        venue: Option<Venue>,
        /// See [`Self::MassCancel`]'s `account`, including the refusal of an account named with no
        /// venue (which here would otherwise read as the global exit).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::accounts::account_keys::wire_account_option"
        )]
        account: Option<crate::accounts::account_keys::AccountLabel>,
    },
    /// Entry + protective SL + TP as one contingent batch (runtime mints 3 order client ids, wires OTO/OCO).
    Bracket(Box<crate::OrderBracket>),
    /// Arm an emulated stop/trailing in the core-owned OrderEmulationBook (ARM bypasses the gate;
    /// only the FIRE crosses it).
    ArmConditional(ConditionalIntent),
    /// Disarm ONE emulated conditional by the `arm_id` the runtime minted when it was armed —
    /// the individual-cancel primitive (`MassCancel` stays the coarse verb). The OrderEmulationBook
    /// is keyed by `arm_id`, so exactly-one is structural; a `OrderEmulationDisarmed` record is
    /// journaled write-ahead of the book mutation. An unknown/stale id is a LOUD no-op (surfaced
    /// to recent-events), never a panic and never silent. Like ARM, a disarm bypasses the
    /// RiskGate — removing a resting emulated arm is not an order reaching a venue.
    DisarmConditional {
        arm_id: OrderIdKey,
    },
    /// An atomic multi-leg order at a SIGNED net price — ONE venue order, ONE order client id, ONE
    /// `OrderRecord` (the venue is the group manager; venue-native only). The runtime mints the
    /// single order client id and lowers this through [`crate::build_combo`], exactly as `Bracket`
    /// lowers through `build_bracket`; risk is `vike_risk::RiskGate::check_combo` across every leg,
    /// never `check` on the net (a credit combo's `OrderCombo::net_limit` is negative).
    /// `vike_core`'s `lower_combo` is the lowering and carries its full contract.
    Combo(Box<crate::OrderCombo>),
    /// A group of linked orders on one account and one symbol, an OCO, OTO or OUO group or a ladder
    /// (`vike_model::OrderList`; the runtime mints one order client id per leg and lowers it through
    /// `vike_model::build_order_list`, as `Bracket` lowers through `build_bracket`). Boxed: `vike_execution::Ingest`'s
    /// measured 168-byte bound holds. ⚠ A NEW variant: a build from before it cannot parse a
    /// journal frame carrying one.
    OrderList(Box<crate::OrderList>),
    /// Exercise a held option on ONE account (`vike_model::ExerciseSpec`): an instruction, not an
    /// order, so nothing is minted. Every venue refuses one by name (decision 0234 keeps IBKR's option
    /// design closed; deribit's options are European and exercise themselves at expiry; alpaca is
    /// deferred); the simulator's verb is its own. Boxed: `vike_execution::Ingest`'s 168-byte bound holds. ⚠ A NEW
    /// variant: a build from before it cannot parse a journal frame carrying one, so the frame raises
    /// `vike_journal`'s format stamp.
    Exercise(Box<crate::ExerciseSpec>),
    /// Move a mount to target WEIGHTS of its equity ([`RebalanceRequest`]): a STRATEGY's verb, worked by the core
    /// with the one law the simulator works it with (`vike_execution::rebalance`): the reductions first, then the
    /// increases sized on what the reductions actually raised. It mints no order itself: each child is the mount's
    /// own market order, judged as one it placed by hand. No door builds one (v1). Boxed: `vike_execution::Ingest`'s
    /// 168-byte bound holds. ⚠ A NEW variant: a build from before it cannot parse a journal frame carrying one, so
    /// the frame raises `vike_journal`'s format stamp.
    Rebalance(Box<RebalanceRequest>),
}

/// [`OrderIntent::Rebalance`]'s payload: the target weights a strategy asks its mount to hold, and the terms of
/// the move. A weight is a share of the mount's equity (negative is short); a leg the mount holds that the request
/// does not name is not touched (close one by naming it at `0.0`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RebalanceRequest {
    /// The rebalance's LABEL: text for people (its notes, its journal records, each child's `<leg>/<label>`),
    /// compared nowhere (decision 0313). Its serde key stays `tag`, so a journal's bytes stay.
    #[serde(rename = "tag")]
    pub label: String,
    /// The legs, in the strategy's order (the order each wave is sent in).
    pub legs: Vec<RebalanceLeg>,
    /// The terms of the move; the default is the law's.
    pub options: RebalanceOptions,
    /// The rebalance's id, stamped by the broker that took it (`crate::OrderBroker::rebalance` returns it): its
    /// own events are heard under it, each child carries it as its rebalance's, and a restart files the book under
    /// it. `None` as a strategy builds the request; absent from a journal written before the id
    /// (`vike_journal`'s format step for it), which restores keyed by its mount alone. LAST, so a positional
    /// encoding (the sandbox pipe) that skips it while `None` shifts no field after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<crate::OrderStrategyId>,
}

/// One leg of a [`RebalanceRequest`]: a symbol the mount declared, as the strategy names it, and its target weight.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RebalanceLeg {
    pub leg: Symbol,
    pub weight: f64,
}

/// The terms of a [`RebalanceRequest`]'s move.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RebalanceOptions {
    /// The cash kept back, a fraction of equity; `None` is the law's default (`vike_execution::rebalance`'s
    /// `DEFAULT_CASH_BUFFER`, 0.25 %).
    pub buffer: Option<f64>,
    /// The smallest increase worth sending, a fraction of equity; `0` sends any size the venue takes.
    pub min_order: f64,
}

/// **Which book an [`OrderIntent`] addresses** ([`OrderIntent::account_address`], decision 0254 and the account-routing
/// law: a verb that may OPEN resolves to one book, a verb that only REDUCES fans out over the accounts it names none
/// of). The doors and the core read it to know which verbs ask the account questions (an account no engine runs, the
/// venue's default account that does not run, a venue of several accounts named by no account); the answers need
/// state and stay with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderIntentAccount<'a> {
    /// May open, on ONE book: the account it names, or the venue's default one when it names none. Never fanned out.
    /// `verb` is the word the core's account refusals say it in.
    OneBook {
        verb: &'static str,
        venue: crate::Venue,
        account: Option<&'a crate::accounts::account_keys::AccountLabel>,
    },
    /// Only reduces: every account of `venue` (`None`: every venue) when it names no account, else the one it names.
    Reducing {
        venue: Option<crate::Venue>,
        account: Option<&'a crate::accounts::account_keys::AccountLabel>,
    },
    /// Each leg is a [`Self::OneBook`] of its own.
    EachLeg,
    /// Names orders by their id: each is its own order's account's.
    ByOrder,
    /// Names an arm by the arm id the core minted: its own arm's.
    ByArm,
}

/// **What an [`OrderIntent`] meets on a STOPPED account** ([`OrderIntent::on_stopped_account`], decision 0169), or on
/// one that did not start (decision 0305's ruling 3): the stop cancels the account's orders and its client stays
/// attached only for those cancels, so a verb that would put an order (or the promise of one) at its venue is
/// refused, and a verb that only takes orders away or reads goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderIntentOnStoppedAccount {
    /// Refused, the whole verb: it would put an order, a change of one, or an arm at the stopped account's venue.
    Refused,
    /// Goes on: it takes orders away or only reads.
    Passes,
    /// Answered by the verbs it lowers into (a flatten's closes, a market exit's cancel and closes).
    AsLowered,
}

/// **What an [`OrderIntent`] cancels** ([`OrderIntent::cancel_reach`]): the orders it names by id, the orders of a
/// scope, the orders of a scope before its closes, or nothing. Read wherever a verb's cancels are followed: the core's
/// operator-cancel report, the boot's held-release fold and the replay's conditional-book fold. The scope is typed as
/// the intent holds it, so every reader compares values and reads no word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderIntentCancels<'a> {
    /// The orders these ids name (a cancel, a cancel batch).
    Ids(&'a [OrderIdKey]),
    /// Every order of the scope: `venue` (`None`: every venue), `symbol` (`None`: every symbol of it), `account` (`None`:
    /// every account of the venue). A mass cancel.
    Scope {
        venue: Option<Venue>,
        symbol: Option<Symbol>,
        account: Option<&'a crate::accounts::account_keys::AccountLabel>,
    },
    /// Every order of the scope, then the closes of its positions: a market exit.
    ScopeThenFlatten {
        venue: Option<Venue>,
        account: Option<&'a crate::accounts::account_keys::AccountLabel>,
    },
    /// Nothing: it places, changes or reads an order, closes a position (a flatten has no cancel leg), or disarms an arm
    /// by its own id.
    Nothing,
}

/// **An [`OrderIntent`]'s verb without its terms** ([`OrderIntent::kind`]): the key of the verb tables whose answer
/// depends on the verb alone, so a reader that holds no intent (the strategy drain judging a buffered order before
/// its intent exists, the backtest's simulator) reads the same table as one that holds one (the tradehub's door).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrderIntentKind {
    Submit,
    SubmitBatch,
    Cancel,
    CancelBatch,
    Modify,
    Confirm,
    MassCancel,
    Flatten,
    MarketExit,
    Bracket,
    ArmConditional,
    DisarmConditional,
    Combo,
    OrderList,
    Exercise,
    Rebalance,
}

/// **How the trading status judges a verb** ([`OrderIntentKind::status_judged`], decision 0305's verb table): the one
/// predicate `vike_risk::trading_status_admits` judges it, at the strategy drain before its id is minted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderIntentStatus {
    /// Judged WHOLE on the route's status, each leg against the position it trades; one refused leg refuses the verb.
    /// A submit the core holds for its release is judged at its release instead.
    Whole,
    /// Each leg as its own submit.
    EachLeg,
    /// Judged when it fires: only on what that later judge cannot see (an account no engine runs, the mount's latch).
    AtFire,
    /// Judged only by the mount's budget latch, which no gate behind the drain sees.
    LatchOnly,
    /// Usable from a halted core: the panic button (its closes are covered reduces the gate admits under `Halted`).
    Exempt,
    /// Never judged: it takes orders away, reads one or sends none.
    Never,
}

/// **How an [`OrderIntent`] is judged against its venue's capability row** ([`OrderIntent::preflight_form`]; the core's
/// preflight is `vike_venues::preflight_order_at`, `vike_venues::emulation_of` and their siblings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderIntentPreflight {
    /// One order: emulated where the venue lacks its form (a pegged order, a visible size), judged as its child then;
    /// otherwise by the row; a reduce-only stop the row refuses is held by the core; a lone OUO leg by its list's rule.
    Order,
    /// Each leg as an [`Self::Order`] (a batch, the owner's A4 of 2026-11-29).
    EachLeg,
    /// Every leg against the row, refused WHOLE on one leg's deny (a bracket, an order list, which an order list's own
    /// row judges too); no leg is emulated, so a leg the venue lacks refuses the group (the owner's A5 (b)).
    Group,
    /// The venue's combo row (and leg limits on a paper book only).
    Combo,
    /// The venue's exercise words.
    Exercise,
    /// The venue's modify-mode row; a cancel-then-new's replacement is an [`Self::Order`].
    Modify,
    /// Judged as what it becomes: an arm at its fire, a flatten's and a market exit's closes.
    Later,
    /// Sends no order: a cancel, a cancel batch, a mass cancel, a confirm, a disarm.
    Nothing,
}

/// `ArmConditional` payload — `price` = fixed stop trigger, `trail` = trailing distance (extreme
/// seeds from the current mark at apply time; refused into recent-events without a mark). An arm
/// those two cannot state carries [`ConditionalKindTerms`] instead, `price` and `trail` `None`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConditionalIntent {
    pub venue: Venue,
    pub symbol: Symbol,
    pub side: i32,
    pub qty: f64,
    pub price: Option<f64>,
    pub trail: Option<f64>,
    /// Requested trigger price SOURCE the emulated arm evaluates against (`vike_model::TriggerBy`):
    /// `None`/`Some(Last)` = trade/bar prices, `Some(Mark)` = the core's mark lane, `Some(Index)`
    /// = REFUSED at apply time (the core has no index lane — surfaced to recent-events, never
    /// silently evaluated off a different series). `None` keeps a `Command`/`StrategySubmit` record's
    /// pre-field bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_by: Option<crate::TriggerBy>,
    /// The terms of an arm the two legacy fields cannot state ([`ConditionalKindTerms`]), with
    /// `price` and `trail` `None`. A build from before the key ignores it and arms NOTHING ("neither
    /// price nor trail set"). Boxed: `vike_execution::Ingest`'s measured 168-byte bound holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind_terms: Option<Box<ConditionalKindTerms>>,
    /// The ACCOUNT of `venue` the arm protects and fires on, when the order it holds named one (a strategy's
    /// leg on another account, decision 0293; `vike_model::OrderRequest::account`): the arm lives on that
    /// account's engine. `None` (every arm before the key, and every arm of an order naming none) arms on the
    /// route's engine, as before. Additive serde, the `trigger_by` precedent: `None` writes no key.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
}

/// The terms of an emulated arm whose kind the LEGACY shape cannot state: anything but a plain stop
/// (`price`) or a plain trailing stop with no activation (`trail` + `extreme`), so a `stop_limit`, a
/// `take_profit`, a `trailing_limit`, a trailing stop with an activation (wave 3 of the order kinds).
/// It rides [`ConditionalIntent::kind_terms`] and `vike_journal`'s `OrderEmulationRecord::kind_terms`,
/// whose legacy `price`/`trail`/`extreme` are then `None`: a build from before the key reads an arm
/// with neither and skips it with its warning, never restoring it as a plain stop (a take-profit's
/// trigger lies on the far side of the market for a stop: that stop would fire at once). The fields
/// are [`OrderResting`](crate::OrderResting)'s, which [`Self::of`] and [`Self::working_order`]
/// convert to and from. An arm armed before it reached its activation has `extreme` `None` and
/// restores so.
///
/// The attributes wave (decision 0267) adds a trailing take-profit, a percent trail and a stop's
/// adjustment, each written so that a build from before it SKIPS the arm with its warning: the kind
/// word `trailing_take_profit` reads back `Unrecognized` there; a percent trail writes `trail` `None`
/// (that build's emulator holds no trailing arm without one); an adjustment carries the stop's own
/// trigger and limit inside [`Self::adjust`], `price`/`limit` `None`, since a `stop` with a trigger
/// beside an ignored key would be armed there as a plain stop without its adjustment.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConditionalKindTerms {
    /// In the request vocabulary: a word a later build adds reads back `Unrecognized` (that one
    /// arm is not armed), never a frame that fails to parse.
    pub kind: crate::OrderType,
    /// The trigger of a `stop`, `stop_limit` or `take_profit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    /// A trailing kind's distance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail: Option<f64>,
    /// A trailing kind's ratcheted extreme; `None` until it activates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extreme: Option<f64>,
    /// A `stop_limit`'s (or a limit-if-touched `take_profit`'s) limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    /// A `trailing_limit`'s offset from the stop level it fires at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_offset: Option<f64>,
    /// A trailing kind's activation level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<f64>,
    /// A trailing kind's distance as a PERCENT of the extreme, in place of `trail`, which is then
    /// `None` (`vike_model::OrderResting::trail_percent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail_percent: Option<f64>,
    /// A `stop`'s or `stop_limit`'s adjustment, with the trigger and limit it rests at until then
    /// ([`ConditionalAdjust`]); `price` and `limit` are then `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<ConditionalAdjust>,
}

/// An adjustable arm's terms ([`ConditionalKindTerms::adjust`]): the stop's trigger and limit until its
/// adjustment, and the adjustment (`vike_model::OrderStopAdjust`'s `at` and `to`). The trigger lives HERE
/// and never in [`ConditionalKindTerms::price`], so a build from before the key reads a stop with no
/// trigger and skips it, instead of arming a plain stop that never adjusts.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConditionalAdjust {
    /// The trigger until the adjustment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    /// A `stop_limit`'s limit until the adjustment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    /// The level that triggers the adjustment.
    pub at: f64,
    /// What the arm becomes there.
    pub to: crate::OrderStopAdjustTo,
}

impl ConditionalKindTerms {
    /// The terms of a resting arm, `None` when the legacy shape states it whole (a `Stop` with no
    /// adjustment, or a price-trailing `Trailing` with no activation), so those arms keep the bytes
    /// they always had.
    pub fn of(order: &crate::OrderResting) -> Option<Self> {
        use crate::{OrderKind, OrderType};
        let kind = match order.kind {
            OrderKind::Stop if order.adjust.is_none() => return None,
            OrderKind::Trailing if order.activation.is_none() && order.trail_percent.is_none() => {
                return None;
            }
            OrderKind::Stop => OrderType::Stop,
            OrderKind::Trailing => OrderType::Trailing,
            OrderKind::StopLimit => OrderType::StopLimit,
            OrderKind::TakeProfit => OrderType::TakeProfit,
            OrderKind::TrailingLimit => OrderType::TrailingLimit,
            OrderKind::TrailingTakeProfit => OrderType::TrailingTakeProfit,
            _ => return None,
        };
        let adjust = order.adjust.as_deref().map(|a| ConditionalAdjust {
            price: order.price,
            limit: order.limit,
            at: a.at,
            to: a.to,
        });
        let unadjusted = adjust.is_none();
        Some(Self {
            kind,
            price: order.price.filter(|_| unadjusted),
            trail: order.trail,
            extreme: order.extreme,
            limit: order.limit.filter(|_| unadjusted),
            limit_offset: order.limit_offset,
            activation: order.activation,
            trail_percent: order.trail_percent,
            adjust,
        })
    }

    /// The resting arm these terms state, `None` for a kind the emulator does not arm (a word it
    /// does not know included).
    pub fn working_order(&self, side: i32, qty: f64) -> Option<crate::OrderResting> {
        use crate::{OrderKind, OrderType};
        let kind = match self.kind {
            OrderType::Stop => OrderKind::Stop,
            OrderType::Trailing => OrderKind::Trailing,
            OrderType::StopLimit => OrderKind::StopLimit,
            OrderType::TakeProfit => OrderKind::TakeProfit,
            OrderType::TrailingLimit => OrderKind::TrailingLimit,
            OrderType::TrailingTakeProfit => OrderKind::TrailingTakeProfit,
            _ => return None,
        };
        let mut o = crate::OrderResting::new(kind, side, qty);
        o.price = self.price;
        o.trail = self.trail;
        o.extreme = self.extreme;
        o.limit = self.limit;
        o.limit_offset = self.limit_offset;
        o.activation = self.activation;
        o.trail_percent = self.trail_percent;
        if let Some(a) = self.adjust {
            (o.price, o.limit) = (a.price, a.limit);
            o.adjust = Some(Box::new(crate::OrderStopAdjust { at: a.at, to: a.to }));
        }
        Some(o)
    }
}
