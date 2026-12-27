//! **The verb tables of the order-verb safety rules**: each rule that holds for some [`OrderIntent`] verbs and not
//! others is ONE method here, an exhaustive `match` over every variant with NO `_ =>` arm, so a new verb does not
//! compile until every rule has answered for it (the owner's architecture of 2026-11-28, decision 0207's amendment of
//! that day). The check a rule needs state for is not here: the core asks it (the last word) and the tradehub's
//! control door asks it before the `Ack` (the early refusal), and both learn WHICH verbs it covers from the method,
//! so the two cannot list different verbs.
//!
//! The methods read only the variants' own fields and this crate's types, so they live beside [`OrderIntent`]
//! (decision 0311).

use crate::OrderClientId;
use crate::orders::client_id::{OrderIdKey, OrderSessions};

use crate::OrderIntent;

impl OrderIntent {
    /// **The verb's word and the order client ids it names EXISTING orders by, by their text alone** (no engine, no
    /// account), or `None` for a verb that names none so. Decision 0207's amendment of 2026-11-28, point 2: one id on
    /// two accounts' engines is two orders, so on a node where several engines hold an id these verbs name neither
    /// and are REFUSED whole, nothing sent (the core's `refuse_order_on_several_engines`, the door's
    /// `order_on_several_accounts_refusal`).
    #[inline]
    pub fn order_client_ids_named_by_text(&self) -> Option<(&'static str, &[OrderIdKey])> {
        match self {
            Self::Cancel(order_client_id) => {
                Some(("cancel", std::slice::from_ref(order_client_id)))
            }
            Self::CancelBatch(order_client_ids) => Some(("cancel batch", order_client_ids)),
            Self::Modify { order_client_id, .. } => {
                Some(("modify", std::slice::from_ref(order_client_id)))
            }
            Self::Confirm(order_client_id) => {
                Some(("confirm", std::slice::from_ref(order_client_id)))
            }
            // an arm by the arm id the core minted for it: one arm of one core, never two engines' orders
            Self::DisarmConditional { .. } => None,
            // a new order's terms: the id it brings is a new order's, not a name of an existing one
            Self::Submit(_)
            | Self::SubmitBatch(_)
            | Self::Bracket(_)
            | Self::OrderList(_)
            | Self::Combo(_)
            | Self::ArmConditional(_) => None,
            // a book, a position or an account, by venue, symbol and account: no order by its id
            Self::MassCancel { .. }
            | Self::Flatten { .. }
            | Self::MarketExit { .. }
            | Self::Exercise(_) => None,
            // target weights by leg: it names no order by its id, and its children are the core's own orders
            Self::Rebalance(_) => None,
        }
    }

    /// **The verb's word and the order client ids it BRINGS to the node for the orders it creates**, or `None` for a
    /// verb that brings none: an empty id is the core's to mint, and a verb naming existing orders names, it does not
    /// bring. A bracket brings every leg id its stem can name, each role under every intent (none for a text that is
    /// no v2 stem, which the core refuses in its own words). Decision 0207: an id an order of the node holds is
    /// refused (the amendment of 2026-11-26), and one of the node's own id space that no order holds is refused (the
    /// amendment of 2026-11-28, point 3), by the core (`refuse_minted_space_ids`) and the door
    /// (`order_client_id_reuse_refusal`, `minted_space_refusal`). Each id is its KEY in `sessions`, the table the
    /// intent's keys are in: a leg id a bracket's stem names is parsed into it here.
    #[inline]
    pub fn order_client_ids_brought(
        &self,
        sessions: &OrderSessions,
    ) -> Option<(&'static str, Vec<OrderIdKey>)> {
        let given = |id: &OrderIdKey| (!id.is_empty()).then_some(*id);
        let some = |verb, ids: Vec<OrderIdKey>| (!ids.is_empty()).then_some((verb, ids));
        // ⚠ Each id is taken BEFORE its `vec!`: `vec![x?]` allocates the vector first, so a minted submit (every
        // strategy order) paid an allocation and a free for nothing (F0: +180 instructions an order).
        match self {
            Self::Submit(req) => {
                let id = given(&req.order_client_id)?;
                Some(("submit", vec![id]))
            }
            Self::SubmitBatch(reqs) => some(
                "submit batch",
                reqs.iter().filter_map(|r| given(&r.order_client_id)).collect(),
            ),
            Self::OrderList(list) => some(
                "order list",
                list.legs.iter().filter_map(|l| given(l.order_client_id.as_ref()?)).collect(),
            ),
            Self::Combo(combo) => {
                let id = given(combo.order_client_id.as_ref()?)?;
                Some(("combo", vec![id]))
            }
            Self::Bracket(bracket) => {
                let stem = bracket.order_client_id.filter(|s| !s.is_empty())?;
                Some((
                    "bracket",
                    bracket_leg_ids(&sessions.render(stem))
                        .iter()
                        .map(|id| sessions.parse(id.as_str()))
                        .collect(),
                ))
            }
            // they name existing orders, or an arm, by their ids: `order_client_ids_named_by_text`'s
            Self::Cancel(_)
            | Self::CancelBatch(_)
            | Self::Modify { .. }
            | Self::Confirm(_)
            | Self::DisarmConditional { .. } => None,
            // the core mints what they place: an arm's id, a flatten's close, an exit's legs
            Self::ArmConditional(_)
            | Self::MassCancel { .. }
            | Self::Flatten { .. }
            | Self::MarketExit { .. } => None,
            // an instruction, not an order
            Self::Exercise(_) => None,
            // the core mints each child's order client id; the rebalance's own id is the strategy's, no client id
            Self::Rebalance(_) => None,
        }
    }

    /// **Which book the verb addresses** ([`crate::OrderIntentAccount`]). A verb that may open names ONE book, refused by
    /// name when no engine runs it (an account named, or the venue's default account the node does not run) and when
    /// it names no account on a venue of several; a verb that only reduces fans out over the accounts it names none
    /// of. Read by the core (`refuse_default_not_running`, `strategy_route`, `intent_names_an_account`) and the
    /// tradehub's door (`not_running_refusal`). `#[inline(always)]`: every strategy submit asks it, and with the typed
    /// venue's word read in its reducing arms the compiler called it out of line (+18 instructions an order).
    #[inline(always)]
    pub fn account_address<'a>(&'a self) -> crate::OrderIntentAccount<'a> {
        use crate::OrderIntentAccount as A;
        let one = |verb, venue, account| A::OneBook { verb, venue, account };
        match self {
            Self::Submit(req) => one("submit", req.venue, req.account.as_ref()),
            Self::Bracket(spec) => one("bracket", spec.venue, spec.account.as_ref()),
            Self::OrderList(spec) => one("order list", spec.venue, spec.account.as_ref()),
            Self::Combo(spec) => one("combo", spec.venue, spec.account.as_ref()),
            // an arm is a promise to submit into one book later, and it names that book now
            Self::ArmConditional(c) => one("ArmConditional", c.venue, c.account.as_ref()),
            // an instruction on one account's held option
            Self::Exercise(spec) => one("exercise", spec.venue, spec.account.as_ref()),
            Self::SubmitBatch(_) => A::EachLeg,
            Self::MassCancel { venue, account, .. } | Self::MarketExit { venue, account } => {
                A::Reducing { venue: *venue, account: account.as_ref() }
            }
            Self::Flatten { venue, account, .. } => {
                A::Reducing { venue: Some(*venue), account: account.as_ref() }
            }
            Self::Cancel(_) | Self::CancelBatch(_) | Self::Modify { .. } | Self::Confirm(_) => {
                A::ByOrder
            }
            Self::DisarmConditional { .. } => A::ByArm,
            // its legs are the mount's declared symbols, and each child is a submit of its own, asked its account
            // questions when it is sent (the specification's verb table: the children are judged, not the call)
            Self::Rebalance(_) => A::EachLeg,
        }
    }

    /// **What the verb meets on a STOPPED account** ([`OrderIntentOnStoppedAccount`](crate::OrderIntentOnStoppedAccount),
    /// decision 0169 and 0305's verb table). Read by the core (each lowering asks `is_retired` of the engine it lands
    /// on: `refuse_for_stopped_account`, `modify_resting`, `arm_conditional_as`, the exercise arm) and the tradehub's
    /// door (`named_order_on_stopped_account_refusal`: a verb naming orders by id reads their account off its rows).
    #[inline]
    pub fn on_stopped_account(&self) -> crate::OrderIntentOnStoppedAccount {
        use crate::OrderIntentOnStoppedAccount as S;
        match self {
            // an order, or a change of one, the stop's cancels would never reach
            Self::Submit(_)
            | Self::SubmitBatch(_)
            | Self::Bracket(_)
            | Self::OrderList(_)
            | Self::Combo(_)
            | Self::Modify { .. } => S::Refused,
            // a promise to submit on the account later (its fire would be refused): the owner's A8 of 2026-11-29
            Self::ArmConditional(_) => S::Refused,
            // an instruction to the account's venue: the owner's A10 of 2026-11-29
            Self::Exercise(_) => S::Refused,
            // it takes orders or an arm away, or reads one: the client is attached for exactly this
            Self::Cancel(_)
            | Self::CancelBatch(_)
            | Self::MassCancel { .. }
            | Self::Confirm(_)
            | Self::DisarmConditional { .. } => S::Passes,
            // its closes are submits, its cancel a mass cancel
            Self::Flatten { .. } | Self::MarketExit { .. } => S::AsLowered,
            // its children are submits and cancels, each meeting the stopped account as itself (the specification's
            // verb table: the call is not judged, its children are)
            Self::Rebalance(_) => S::AsLowered,
        }
    }

    /// **What the verb cancels** ([`OrderIntentCancels`](crate::OrderIntentCancels)). Read by the core's report of an
    /// operator's cancel that reaches nothing (`report_unheld_cancel`), the boot's fold of the held releases a crash tail
    /// ended (`live_held_releases`) and the replay's fold of the conditional books a cancel cleared (`fold_intent_scope`).
    #[inline]
    pub fn cancel_reach(&self) -> crate::OrderIntentCancels<'_> {
        use crate::OrderIntentCancels as C;
        match self {
            Self::Cancel(order_client_id) => C::Ids(std::slice::from_ref(order_client_id)),
            Self::CancelBatch(order_client_ids) => C::Ids(order_client_ids),
            Self::MassCancel { venue, symbol, account } => {
                C::Scope { venue: *venue, symbol: *symbol, account: account.as_ref() }
            }
            Self::MarketExit { venue, account } => {
                C::ScopeThenFlatten { venue: *venue, account: account.as_ref() }
            }
            // it places, changes or reads; a flatten's closes have no cancel leg; a disarm takes its own arm away
            Self::Submit(_)
            | Self::SubmitBatch(_)
            | Self::Modify { .. }
            | Self::Confirm(_)
            | Self::Flatten { .. }
            | Self::Bracket(_)
            | Self::ArmConditional(_)
            | Self::DisarmConditional { .. }
            | Self::Combo(_)
            | Self::OrderList(_)
            | Self::Exercise(_) => C::Nothing,
            // it names no order: what its wave 0 cancels goes through the drain's cancel, a verb of its own
            Self::Rebalance(_) => C::Nothing,
        }
    }

    /// **How the verb is judged against its venue's capability row** ([`OrderIntentPreflight`](crate::OrderIntentPreflight)).
    /// Each lowering of the core spells its own step (`lower_submit`, `lower_submit_batch`'s `batch_leg_is_plain`,
    /// `lower_bracket`, `lower_order_list`, the combo and exercise arms, `modify_resting`), walked against this table by
    /// `the_capability_refusal_fires_for_exactly_the_verbs_its_table_preflights`.
    #[inline]
    pub fn preflight_form(&self) -> crate::OrderIntentPreflight {
        use crate::OrderIntentPreflight as P;
        match self {
            Self::Submit(_) => P::Order,
            Self::SubmitBatch(_) => P::EachLeg,
            Self::Bracket(_) | Self::OrderList(_) => P::Group,
            Self::Combo(_) => P::Combo,
            Self::Exercise(_) => P::Exercise,
            Self::Modify { .. } => P::Modify,
            Self::ArmConditional(_) | Self::Flatten { .. } | Self::MarketExit { .. } => P::Later,
            // each child is preflighted as the market order it is, when the law sends it
            Self::Rebalance(_) => P::Later,
            Self::Cancel(_)
            | Self::CancelBatch(_)
            | Self::MassCancel { .. }
            | Self::Confirm(_)
            | Self::DisarmConditional { .. } => P::Nothing,
        }
    }

    /// **The verb, without its terms** ([`OrderIntentKind`](crate::OrderIntentKind)): the key of the tables a reader
    /// holding no intent asks too ([`crate::OrderIntentKind::status_judged`],
    /// [`crate::OrderIntentKind::opens_whatever_its_legs`]).
    #[inline]
    pub const fn kind(&self) -> crate::OrderIntentKind {
        use crate::OrderIntentKind as K;
        match self {
            Self::Submit(_) => K::Submit,
            Self::SubmitBatch(_) => K::SubmitBatch,
            Self::Cancel(_) => K::Cancel,
            Self::CancelBatch(_) => K::CancelBatch,
            Self::Modify { .. } => K::Modify,
            Self::Confirm(_) => K::Confirm,
            Self::MassCancel { .. } => K::MassCancel,
            Self::Flatten { .. } => K::Flatten,
            Self::MarketExit { .. } => K::MarketExit,
            Self::Bracket(_) => K::Bracket,
            Self::ArmConditional(_) => K::ArmConditional,
            Self::DisarmConditional { .. } => K::DisarmConditional,
            Self::Combo(_) => K::Combo,
            Self::OrderList(_) => K::OrderList,
            Self::Exercise(_) => K::Exercise,
            Self::Rebalance(_) => K::Rebalance,
        }
    }
}

impl crate::OrderIntentKind {
    /// **How the trading status judges the verb at the strategy drain** ([`OrderIntentStatus`](crate::OrderIntentStatus),
    /// decision 0305's verb table: its D cells). Read by the drain, one constant per buffered verb
    /// (`vike_core`'s `drain_broker_buffered`). The operator's order is judged by the engine's gate after the journal
    /// (0305's last row), which no table needs.
    #[inline]
    pub const fn status_judged(self) -> crate::OrderIntentStatus {
        use crate::OrderIntentStatus as S;
        match self {
            // an order that leaves now, every leg against the position it trades
            Self::Submit | Self::Bracket | Self::OrderList | Self::Combo => S::Whole,
            Self::SubmitBatch => S::EachLeg,
            // its fire is judged by the gate, so the drain asks what that gate cannot see
            Self::ArmConditional => S::AtFire,
            // no gate behind the drain sees the mount's latch
            Self::Modify => S::LatchOnly,
            // the panic button works from a halted core
            Self::Flatten | Self::MarketExit => S::Exempt,
            Self::Cancel
            | Self::CancelBatch
            | Self::MassCancel
            | Self::Confirm
            | Self::DisarmConditional
            | Self::Exercise => S::Never,
            // each child as its own submit, judged at the drain the law sends it through
            Self::Rebalance => S::EachLeg,
        }
    }

    /// **Whether the verb counts as OPENING whatever its legs do** (the owner's A9 of 2026-11-29: one rule for whether a
    /// combo opens). A combo's legs are instruments the engine may not trade yet and its side is the combo's, so no
    /// reader can tell a combo that closes from one that opens: the door holds it for a balance and refuses it on a lane
    /// twin kept up to be closed (`vike_tradehub`'s `awaiting_balance_refusal`, `lane_twin_closing_refusal`), the drain
    /// holds it for a stale input or a stopped mount (`vike_core`'s `drain_broker_buffered`), and the simulator refuses
    /// it to a stopped strategy (`vike_simulator`'s `trading_status_combo_refusal`). Every other verb opens or not by its
    /// orders against the position, as each reader judges them.
    #[inline]
    pub const fn opens_whatever_its_legs(self) -> bool {
        match self {
            Self::Combo => true,
            Self::Submit
            | Self::SubmitBatch
            | Self::Cancel
            | Self::CancelBatch
            | Self::Modify
            | Self::Confirm
            | Self::MassCancel
            | Self::Flatten
            | Self::MarketExit
            | Self::Bracket
            | Self::ArmConditional
            | Self::DisarmConditional
            | Self::OrderList
            | Self::Exercise
            | Self::Rebalance => false,
        }
    }
}

/// Every leg id a bracket's `stem` can name: its three roles under every intent (`OrderClientIdStem::leg`). Empty for
/// a text that is no v2 stem.
fn bracket_leg_ids(stem: &OrderClientId) -> Vec<OrderClientId> {
    use crate::orders::client_id::{
        OrderClientIdGenerator, OrderClientIdIntent, OrderClientIdLegRole, OrderClientIdStem,
    };
    let Some(stem) = OrderClientIdStem::given(stem.as_str().trim()) else { return Vec::new() };
    // A given stem is v2 text, so its legs draw no sequence number from this generator.
    let mut unused = OrderClientIdGenerator::resume(String::new(), 0);
    OrderClientIdLegRole::BRACKET
        .into_iter()
        .flat_map(|role| OrderClientIdIntent::ALL.map(|intent| (role, intent)))
        .map(|(role, intent)| stem.leg(&mut unused, intent, role))
        .collect()
}
