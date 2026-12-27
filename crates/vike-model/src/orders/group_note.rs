//! [`OrderGroupNote`], what the core says about a LINKED GROUP a sender handed it (a bracket, an order list), as a
//! type: its verdict, a refusal by its catalog id ([`RefusalOrderGroup`]) with typed params, never a sentence. The core
//! publishes its newest notes on its snapshot (`vike_execution::CoreSnapshot::group_notes`) and a tradehub carries them
//! on the observe wire as they are (`vike_tradehub_client::wire::CoreSnapshotWire::group_notes`), so a reader decides on
//! the fields and renders the note from the catalog ([`OrderGroupNote`]'s `Display`), and no reader parses the
//! recent-events line the core writes beside it (`vike-trader`'s one-shot look is the reader). The serde shape is the
//! plain derive: a variant or a field added here is a wire change, and a reader leaves out a note it cannot read.

use crate::{OrderClientId, Venue};

/// Which linked group a note is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OrderGroupKind {
    /// An entry and its stop-loss and take-profit (`crate::OrderBracket`).
    Bracket,
    /// An OCO pair, an OTO chain, an OUO group or a ladder (`crate::OrderList`).
    OrderList,
}

/// What the core did with the group.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OrderGroupVerdict {
    /// Every leg refused and nothing sent, for `refusal`.
    RefusedWhole { refusal: RefusalOrderGroup },
    /// One leg held off the venue until its parent fills.
    LegHeld,
}

vike_errors::error_enum! {
    /// Why the core refused a linked group WHOLE ([`OrderGroupVerdict::RefusedWhole`]): one id per cause, its params
    /// typed. A param that is text is text at its source: a label the sender or the settings wrote, or the words of a
    /// rule another crate states (the list builder's, the venue capability row's), until that rule has its own catalog.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub enum RefusalOrderGroup with ids RefusalOrderGroupId {
        /// It names an account (its label, as the sender wrote it) that no engine of this node runs.
        AccountNotHeld { account: String } => "order.group.account_not_held":
            "it names account `{account}`, and this node runs no engine for it",
        /// It names an account the node knows and does NOT run (decision 0156); `reason` is why, as the node's
        /// not-running row says it.
        AccountNotRunning { account: String, reason: String } => "order.group.account_not_running":
            "it names account `{account}`, which does not run on this node ({reason})",
        /// It names no account, and the node runs several accounts of its venue (`accounts`, their routing keys).
        AccountAmbiguous { accounts: Vec<String> } => "order.group.account_ambiguous":
            "it names no account, and this node runs several of its venue: {accounts:?}",
        /// Its legs cannot be built as stated; `rule` is the list builder's sentence (`crate::build_order_list`).
        BrokenList { rule: String } => "order.group.broken_list":
            "it cannot be built as stated: {rule}",
        /// The order client id it was sent under is not a group stem (a v2 id through its unique part).
        NotAStem { order_client_id: OrderClientId } => "order.group.not_a_stem":
            "its order client id {order_client_id} is not a group stem (a v2 id through its unique part)",
        /// An order id it names, or a leg id of its stem, is already used on this node.
        OrderIdInUse { order_client_id: OrderClientId } => "order.group.order_id_in_use":
            "its order id {order_client_id} is already used",
        /// Its leg `leg` (counted from 0 in the group's order) is refused by the venue's capability row; `reason` is
        /// that row's refusal, the one the leg's `OrderRejected` carries.
        LegRefused { leg: u32, reason: String } => "order.group.leg_refused":
            "its leg {leg} is refused ({reason})",
        /// The venue cannot hold the list whole; `reason` is the capability row's words.
        ListRefused { reason: String } => "order.group.list_refused":
            "the venue cannot hold it ({reason})",
    }
}

/// One note the core wrote about a linked group (the module doc).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OrderGroupNote {
    /// The core numbers its notes from 1 in the order it writes them, so a reader takes the ones past the last number
    /// it saw.
    pub sequence: u64,
    pub group: OrderGroupKind,
    pub verdict: OrderGroupVerdict,
    /// The venue the sender named.
    pub venue: Venue,
    /// The legs the note is about: every leg of a group refused whole (none when it was refused before its ids
    /// existed), or the one leg held.
    pub legs: Vec<OrderClientId>,
}

/// The note as a person reads it, from the catalog: a held leg, or the group refused with its refusal's id and words.
impl core::fmt::Display for OrderGroupNote {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let group = match self.group {
            OrderGroupKind::Bracket => "bracket",
            OrderGroupKind::OrderList => "order list",
        };
        match &self.verdict {
            OrderGroupVerdict::LegHeld => {
                let leg = match self.group {
                    OrderGroupKind::Bracket => "bracket exit",
                    OrderGroupKind::OrderList => "order list leg",
                };
                let id = self.legs.first().map_or("", OrderClientId::as_str);
                write!(f, "{leg} {id} held pending entry fill")
            }
            OrderGroupVerdict::RefusedWhole { refusal } => write!(
                f,
                "{group} on {} REFUSED WHOLE, nothing was sent: {}",
                self.venue,
                refusal.rendered()
            ),
        }
    }
}
