//! The start guards: what the boot wired for the price feeds, which a hot start is checked against first.

use super::*;

/// Why an account of `venue` at `tier` cannot be started in the running tradehub for want of the right
/// Hyperliquid price feed, or `None` when it can. Hyperliquid's price feed is ONE per venue wired for one
/// network: a `live` account (the main network) started beside a feed wired for the TEST network would have its
/// opening orders priced and ceiling-checked off the test book. The reverse is allowed as it always was (a `demo`
/// account beside the main-network feed: mainnet wins, said at the boot). The words are those of a MOUNT's feed,
/// which keeps the restart; the price-only feed is moved instead (`StartGuards::refusal`, decision 0314). The
/// account is then NOT RUNNING, so the control door refuses its orders (foreign coins included) until the restart.
pub(crate) fn hyperliquid_feed_refusal(
    venue: &str,
    tier: Result<AccountTier, vike_model::ArmingBlock>,
    feed: Option<vike_model::VenueNetwork>,
) -> Option<String> {
    (crate::feeds::follows_tier(venue)
        && feed == Some(vike_model::VenueNetwork::Testnet)
        && tier.is_ok_and(|t| vike_model::VenueNetwork::for_tier(t) == vike_model::VenueNetwork::Mainnet))
    .then(|| {
        "Hyperliquid's price feed was wired for the TEST network when this tradehub started, and a `live` \
         account trades on the main network, so it would be priced off the wrong book. A strategy mounted on \
         Hyperliquid reads that feed, so it is not re-dialled under it: the account starts with the next \
         restart of this tradehub (batch every account change into that one restart)"
            .to_string()
    })
}

/// What the boot wired for the price feeds, which a hot start is checked against BEFORE anything is dialled
/// (`AccountFollowWorldLive::start`). A struct of its own so the decision runs without a core; the state is shared
/// with the late feeds (`crate::late_feeds`, decision 0314), which change it as a feed joins.
pub(super) struct StartGuards {
    pub(super) feeds: Arc<crate::late_feeds::FeedGuards>,
}

impl StartGuards {
    /// Why the feeds do not let `label`'s account of `venue` start now, or `None` when they do:
    ///
    /// * its venue's feed WAITS for the price path (the late feeds wire it): NOT RUNNING `price feeds unavailable`,
    ///   which the watcher asks again on its backoff, so the account starts once the feed has joined;
    /// * its venue's feed does not join (a cap only an operator mends, or a start with no late feeds): the restart;
    /// * a `live` Hyperliquid account beside a TEST-network feed ([`hyperliquid_feed_refusal`]): when that feed is the
    ///   price-only one, the late feeds are asked to move it to the main network and the account waits as above; a
    ///   MOUNT's feed is not moved under its strategy, so that keeps the restart.
    pub(super) fn refusal(
        &self,
        accounts: &AccountDirectory,
        venue: &str,
        label: &AccountLabel,
    ) -> Option<HotAccountStart> {
        let tier = account_tier(Some(accounts), venue, label);
        let runs_at = tier.as_ref().ok().copied();
        let waits = || {
            HotAccountStart::NotRunning(ArmingNotRunning {
                venue: venue.to_string(),
                account: *label,
                tier: runs_at,
                block: ArmingBlock::FeedsUnavailable,
            })
        };
        if self.feeds.is_capped(venue) {
            return Some(HotAccountStart::RestartRequired(format!(
                "{venue}'s price feed is not wired in this running tradehub and does not join it (a cap an \
                 operator must raise first, or a start that cannot wire a feed later), so an account started \
                 now would trade without prices"
            )));
        }
        if self.feeds.is_waiting(venue) {
            return Some(waits());
        }
        let why = hyperliquid_feed_refusal(venue, tier, self.feeds.hl_network())?;
        if self.feeds.hl_movable() {
            self.feeds.ask_hl_mainnet();
            return Some(waits());
        }
        Some(HotAccountStart::RestartRequired(why))
    }
}
