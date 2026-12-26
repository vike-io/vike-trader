//! The words an account is listed with when it stops, and the exposure reads a stop makes.

use super::*;

/// The reason a lane twin of `venue` is listed with when it stops because its row went (the operator
/// un-stated the margin leverage, or the parent row stopped being a default account of a tier the twin is
/// derived at): the sentence the door's refusal carries (`not_running_refusal`), so the operator hears what
/// to do and not "account inactive" about an account that is active. `ran_at` is the tier the engine ran
/// at, so a `live` twin is told to state a leverage on the LIVE account and never sent to the demo one
/// (`None`, a tier nobody recorded, names both).
///
/// `conflict` is the other way a twin's row goes while the figure is still stated: the default account's
/// rows state TWO active tiers (a demo and a live one), the account does not run
/// (`ArmingBlock::TierConflict`, decision 0156) and the table derives no twin of either. The sentence then
/// says that, never "state a leverage" about an account that has one.
pub(crate) fn lane_twin_stopped_why(
    venue: &str,
    ran_at: Option<AccountTier>,
    conflict: bool,
) -> RefusalTradehubNotRunning {
    let venue = venue.to_string();
    if conflict {
        return RefusalTradehubNotRunning::PerpLaneTwoTiers { venue };
    }
    let tier = ran_at.map_or("demo or live", AccountTier::as_str);
    RefusalTradehubNotRunning::PerpLaneNoLeverage { venue, tier }
}

/// **The words a NOT RUNNING row leads with when its account stops**: a block's badge (no id: the row's block says it),
/// or the node's own sentence, kept TYPED so the row carries its twin (`ArmingNotRunningView::refusal_id`, the one form
/// the observe wire carries since protocol 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StopWords {
    /// A block's badge (`ArmingBlock::as_str`).
    Badge(&'static str),
    /// The node's own sentence.
    Said(RefusalTradehubNotRunning),
}

impl StopWords {
    /// The sentence as it travels (its catalog id and params), `None` for a badge.
    pub(crate) fn error(&self) -> Option<vike_errors::KeptError> {
        match self {
            StopWords::Badge(_) => None,
            StopWords::Said(said) => said.checked_error().map(vike_errors::KeptError::from),
        }
    }
}

impl std::fmt::Display for StopWords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StopWords::Badge(badge) => f.write_str(badge),
            StopWords::Said(said) => said.fmt(f),
        }
    }
}

/// The reason an account is listed with when it stops: the arming word (a badge, no id), and each position it
/// still holds at the venue (`SYMBOL size`), because a stop does not close a position and must not hide one.
pub(crate) fn stop_reason(open: &[(String, f64)]) -> StopWords {
    let inactive = vike_model::NotRunningBlock::ACCOUNT_INACTIVE;
    let reason = vike_model::NotRunningReason::Arming(inactive);
    with_positions(reason, StopWords::Badge(inactive.block().as_str()), open)
}

/// The key under which the warning about an engine that cannot be started again is said once.
pub(super) fn remount_held_key(key: AccountRef) -> String {
    format!("remount-held:{key}")
}

/// What an account that runs is stopped FOR ([`AccountFollowWorld::stopping`]): which words lead its NOT RUNNING
/// row and which block a reader keys on, set here rather than rewritten into the words afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountStop<'a> {
    /// Its rows went inactive: [`stop_reason`], keyed `ArmingBlock::AccountInactive`.
    Inactive,
    /// Its row states another tier, which it comes back at: [`restart_reason`], no block.
    Restart(AccountTier),
    /// A lane twin whose row went, in the sentence that says what to do ([`lane_twin_stopped_why`]): no block.
    TwinGone(&'a RefusalTradehubNotRunning),
}

impl AccountStop<'_> {
    /// The row's reason (its id when it is the node's own sentence), with each position `open` still holds at the
    /// venue, and its block.
    pub(crate) fn entry_words(self, open: &[(String, f64)]) -> (StopWords, Option<ArmingBlock>) {
        match self {
            AccountStop::Inactive => (stop_reason(open), Some(ArmingBlock::AccountInactive)),
            AccountStop::Restart(to) => (restart_reason(to, open), None),
            // The twin's words are the perp lane's (`lane_twin_stopped_why`): a twin that no longer runs.
            AccountStop::TwinGone(why) => (
                with_positions(
                    vike_model::NotRunningReason::LaneTwinGone,
                    StopWords::Said(why.clone()),
                    open,
                ),
                None,
            ),
        }
    }
}

/// `word`, or with a position open the row that names it: its own id (`position_open`) is the news, the words it
/// wraps held bare, and the fact `reason` they say is the row's own (`RefusalTradehubNotRunning::reason`).
pub(super) fn with_positions(
    reason: vike_model::NotRunningReason,
    word: StopWords,
    open: &[(String, f64)],
) -> StopWords {
    if open.is_empty() {
        return word;
    }
    let held: Vec<String> = open.iter().map(|(symbol, size)| format!("{symbol} {size}")).collect();
    let reason = NotRunningWrapped { reason, words: word.to_string() };
    StopWords::Said(RefusalTradehubNotRunning::PositionOpen { reason, held: held.join(", ") })
}

/// How many orders of `route_key` are still live in the published `orders`.
pub(crate) fn live_orders_of(orders: &[vike_execution::OrderView], route_key: AccountRef) -> usize {
    orders
        .iter()
        .filter(|o| {
            o.status.is_live() && crate::server::refusal::order_account(o) == Some(route_key)
        })
        .count()
}

/// The positions the newest engine of `route_key` holds, from the published engine blocks. The NEWEST,
/// because a stopped account that started again has two blocks under one key and the old one is history.
pub(crate) fn open_positions(
    blocks: &[vike_execution::VenueBlock],
    route_key: AccountRef,
) -> Vec<(String, f64)> {
    blocks
        .iter()
        .rfind(|b| b.route_key == route_key)
        .map(|b| {
            b.positions
                .iter()
                .filter(|p| p.size.abs() > 1e-12)
                .map(|p| (p.symbol.to_string(), p.size))
                .collect()
        })
        .unwrap_or_default()
}

/// **Whether the published snapshot says `route_key`'s engine holds something**: an open position
/// ([`open_positions`]) or a live order ([`live_orders_of`]), the two reads a stop makes. ⚠ With no publisher (no
/// observe address, so no snapshot) NOTHING can be read, and that is answered `true`: "unknown" is not "flat".
/// This is the question a kept-up lane twin is stopped on, and a wrong "flat" cancels a protective order and
/// leaves a position with nothing watching it.
pub(super) fn holds_something(
    publisher: Option<&crate::publish::PublisherHandle>,
    route_key: AccountRef,
) -> bool {
    let Some(publisher) = publisher else { return true };
    !open_positions(&publisher.engine_blocks(), route_key).is_empty()
        || live_orders_of(&publisher.published_orders(), route_key) > 0
}
