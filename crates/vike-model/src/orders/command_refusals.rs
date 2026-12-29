//! The two refusals of a command that every producer of them says in ONE sentence: an order client id this node
//! cannot take ([`RefusalOrderClientId`]), and an account it cannot route the command to ([`RefusalOrderAccount`]).
//! The core's recent-events ring says them by id and typed params (decision 0319; a line is its id), and its held
//! orders' release (`crates/vike-core/src/runtime/cold/held_release.rs`) says its own the same way; each literal is the
//! bytes the core's ring wrote before its notes were typed, so a screen puts back exactly the words it showed.
//!
//! Nothing here is ever SENT: each is `outcome NotSent`. The tradehub's door refuses the same mistakes before the
//! Ack in its own frames (`crates/vike-tradehub/src/refusals.rs`'s `RefusalTradehubDoor`), whose ids an older screen
//! renders from its own table, so they stay that crate's.

use crate::accounts::account_keys::AccountLabel;
use crate::{OrderClientId, Venue};

vike_errors::error_enum! {
    /// Why an order client id a command brings is refused, nothing sent: the order or the store that holds it
    /// already, or the id space it belongs to. `order` is the id as the command named it; `status` an order's
    /// `OrderStatus::as_str`; `verb` the command's own name (`OrderIntent::order_client_ids_brought`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOrderClientId with ids RefusalOrderClientIdId {
        /// An order of the routed engine's registry that ended (decision 0207).
        UsedByEndedOrder { order: OrderClientId, status: &'static str } => outcome NotSent,
            "order.client_id.used_by_ended_order":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by an order that is \
             {status}: pick a new order client id",
        /// An order of the routed engine's registry that the venue answered and that is still live.
        UsedByLiveOrder { order: OrderClientId, status: &'static str } => outcome NotSent,
            "order.client_id.used_by_live_order":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by an order that is \
             {status} (still live): pick a new order client id, or change that order by this id with modify or cancel",
        /// The late-retry memory: an order before this node's last restart (decision 0270's D7).
        UsedBeforeRestart { order: OrderClientId } => outcome NotSent, "order.client_id.used_before_restart":
            "order {order} REFUSED, nothing sent: order client id {order} was used by an order before this node's \
             last restart (within 24 h): pick a new order client id",
        /// A leg the node holds until its parent fills.
        HeldByLeg { order: OrderClientId } => outcome NotSent, "order.client_id.held_by.leg":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by a leg this node holds \
             until its parent fills: pick a new order client id",
        /// An emulated order the node works itself.
        HeldByEmulated { order: OrderClientId } => outcome NotSent, "order.client_id.held_by.emulated":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by an emulated order this \
             node works itself: pick a new order client id",
        /// A reduce-only stop the node holds itself.
        HeldByStop { order: OrderClientId } => outcome NotSent, "order.client_id.held_by.stop":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by a stop this node holds \
             itself: pick a new order client id",
        /// A conditional order the node holds itself.
        HeldByConditional { order: OrderClientId } => outcome NotSent, "order.client_id.held_by.conditional":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by a conditional order \
             this node holds itself: pick a new order client id",
        /// An operator's id whose stop fired or ended: spent for the node's life.
        HeldBySpentStop { order: OrderClientId } => outcome NotSent, "order.client_id.held_by.spent_stop":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by a stop this node held \
             (its stop fired or ended, and an order client id names one order): pick a new order client id",
        /// An id of the arm-id form the node mints for its own conditional orders.
        HeldByArmIdForm { order: OrderClientId } => outcome NotSent, "order.client_id.held_by.arm_id_form":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by an arm id this node \
             mints for its own conditional orders: pick a new order client id",
        /// An order held for its release (`held_release.rs`): still live.
        HeldForRelease { order: OrderClientId } => outcome NotSent, "order.client_id.held_by.release":
            "order {order} REFUSED, nothing sent: order client id {order} is already used by an order held for its \
             release (still live): pick a new order client id, or change that order by this id with modify or cancel",
        /// An id of the space the node mints its own orders in, which no order of the node holds (decision 0207's
        /// amendment of 2026-11-28, point 3).
        OfThisNodesSpace { verb: &'static str, order: OrderClientId } => outcome NotSent,
            "order.client_id.of_this_nodes_space":
            "{verb} of {order} REFUSED, nothing sent: order client id {order} is of the id space this node mints its \
             own orders in (a later order of its own may be given it): pick an order client id of your own",
        /// An id that names an order on each of several accounts (`books`, their route keys).
        OnSeveralAccounts { verb: &'static str, order: OrderClientId, books: vike_errors::List } => outcome NotSent,
            "order.client_id.on_several_accounts":
            "{verb} of {order} REFUSED, nothing sent: order client id {order} names an order on each of {books}: the \
             id alone names neither (`mass-cancel <book> <symbol>` names one account)",
    }
}

vike_errors::error_enum! {
    /// Why a command is refused for the account it names or leaves out, nothing sent: an ambiguous venue, an account
    /// that does not run, one nobody mounted, or one with no venue (`crates/vike-model/src/accounts/account_ambiguity.rs` says
    /// why each refuses rather than resolves). `verb` is the command's own name; `accounts` the venue's route keys in
    /// engine order, `first` the one it used to reach; `reason` the NOT RUNNING row's word (`ArmingBlock::as_str`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOrderAccount with ids RefusalOrderAccountId {
        /// A venue the process runs `count` accounts of, named with no account.
        Ambiguous { verb: &'static str, venue: Venue, count: usize, accounts: vike_errors::List, first: String }
            => outcome NotSent, "order.account.ambiguous":
            "{verb} REFUSED: it names venue `{venue}` and no account, and this process runs {count} accounts of it — \
             {accounts}. Nothing was sent. This command used to reach `{first}` (the venue's default account) \
             whichever account was meant; naming the exchange is not naming a book. A strategy mount names its \
             account, and so may an order ticket (a submit's own `account`), a bracket and a combo (each its spec's \
             `account`); a conditional arm cannot name one yet. To close or reduce ONE account, name it on \
             `market_exit` / `mass_cancel` / `flatten`, which narrows the verb to that account's book — the same verbs \
             naming NO account reach EVERY account of the venue.",
        /// An account the composition root knows and does not run (decision 0156).
        NotRunning { verb: &'static str, account: AccountLabel, venue: Venue, reason: String }
            => outcome NotSent, "order.account.not_running":
            "{verb} REFUSED: it names account `{account}` of venue `{venue}`, which does NOT RUN on this node \
             ({reason}). Nothing was sent. It is NOT routed to the venue's default account and not filled by a paper \
             book instead: an account that does not run is not a spelling of one that does, and resolving it that way \
             would place the order in a book the sender never named.",
        /// An account nobody mounted.
        NotHeld { verb: &'static str, account: AccountLabel, venue: Venue } => outcome NotSent,
            "order.account.not_held":
            "{verb} REFUSED: it names account `{account}` of venue `{venue}`, and this process runs no engine for that \
             account. Nothing was sent. It is NOT routed to the venue's default account instead: an account nobody \
             mounted is not a spelling of the one that is, and resolving it that way would place the order in a book \
             the sender never named.",
        /// An account named with no venue.
        WithoutVenue { verb: &'static str, account: AccountLabel } => outcome NotSent, "order.account.without_venue":
            "{verb} REFUSED: it names account `{account}` and no venue. Nothing was sent. An account label names one \
             book OF a venue, so on its own it resolves to nothing — and it is NOT widened to every engine instead: \
             name the venue the account belongs to, or name neither for the whole-process verb.",
    }
}

#[path = "command_refusals_tests.rs"]
#[cfg(test)]
mod command_refusals_tests;
