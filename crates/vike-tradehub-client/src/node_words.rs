//! What an observe frame says that `vike_execution::CoreSnapshot` has no field for: a side cell the bridge
//! writes and the frame reads, because that type is built in the latency-gated measured crates and
//! must not grow a display-only field. The desktop's `crates/vike-app-core/src/backend/observe_bridge.rs`'s
//! `BackendObserveBridgeHandle::node_words` is the one read; a link drop clears it, so nothing a node said outlives its
//! connection. It is a decode of the frame, so it lives beside [`crate::observe_decode`] (it moved from
//! `vike-app-core` with it, D56), where a window crate below the desktop can read it.

use vike_errors::HubKey;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountNamed;

use crate::wire::{
    CoreSnapshotWire, MountViewWire, PriceLinkDownWire, TradeLinkDownWire, VenueBlockWire,
    VenueLinkDownWire, block_key,
};

/// The frame's words, as of the bridge's last look. Empty before the first frame, from an older node
/// (each field's own doc says what its absence means) and between a link drop and the next connection.
#[derive(Clone, Debug, PartialEq)]
pub struct BackendNodeWords {
    /// [`running_tiers`] of the frame, the one word `vike-trader`'s identity lines print too: what the
    /// daemon's tag says.
    pub running: String,
    /// Whether the node runs NO live account: a folded frame (never the pre-fold placeholder, `sequence` 0) in which
    /// every running account states its tier ([`running_tiers`]' rule) and none is `live`; running nothing counts.
    /// `false` whenever that is not known, so a writing role keeps its REAL-orders warning
    /// (`crates/vike-app-core/src/backend/tradehub_control.rs`'s `access_line`).
    pub live_none: bool,
    /// How many venues the node runs an account on ([`runs`]). Two accounts of a venue are one venue.
    pub venues: usize,
    /// The route keys of the RUNNING accounts whose key changed in the database under them
    /// (`CoreSnapshotWire::key_changed`).
    pub key_changed: Vec<AccountNamed>,
    /// The running accounts whose way to their venue is lost right now, each with what to call it.
    pub lost: Vec<BackendNodeWordsLostAccount>,
    /// The route keys of the running accounts whose bridge last said its path to the venue is up
    /// (`CoreSnapshotWire::venue_path_up`). Absent is "not known", never "down".
    pub path_up: Vec<AccountNamed>,
    /// What the node runs, one row per strategy: `strategy_status`'s answer, not the frame's, which
    /// the bridge asks for beside the stream. Empty before the first answer and from an older node.
    pub mounts: Vec<MountViewWire>,
    /// The catalog key these words were read under ([`node_key`] of the node's address): a screen words the frame's
    /// other codes under it too. [`HubKey::LOCAL`] for the words of no frame.
    pub key: HubKey,
}

/// The words of no frame ([`BackendNodeWords::NONE`]).
impl Default for BackendNodeWords {
    fn default() -> Self {
        Self::NONE.clone()
    }
}

/// **The catalog key a code the node at `address` sent renders under** (`vike_hub_protocol::conn::hub_key` of the
/// tradehub): what a screen of that node hands [`BackendNodeWords::of`] and the wire's render methods (`crate::wire`).
#[must_use]
pub fn node_key(address: &str) -> HubKey {
    vike_hub_protocol::conn::hub_key(vike_errors::Producer::Tradehub, address)
}

/// One running account whose way to its venue is lost: the frame's `trade_link_down`,
/// `venue_link_down` (`no_adapter` included) or `price_link_down`, whichever cuts it off first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendNodeWordsLostAccount {
    /// The account's routing key, as the frame names it (`crate::wire::block_key`).
    pub route_key: AccountNamed,
    /// What a badge calls it: `NO LINK`, `NO ADAPTER`, `VENUE DOWN`, `NO PRICES`.
    pub word: &'static str,
    /// What it costs, in a sentence.
    pub why: String,
}

/// How one account's way to its venue stands, as the frame says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendNodeWordsAccountLink<'a> {
    /// Its bridge said, on the node's last asks, that its path to the venue is up.
    Up,
    /// Nothing says: no fresh answer, a venue whose bridge reports no path (its connection row's `path_report`,
    /// `vike_venues::venue_connection`), an older node. Never "up", and never "down" either.
    NotKnown,
    /// Lost, and how.
    Lost(&'a BackendNodeWordsLostAccount),
}

impl BackendNodeWords {
    /// The words of no frame, for a caller with no connection.
    pub const NONE: &'static BackendNodeWords = &BackendNodeWords {
        running: String::new(),
        live_none: false,
        venues: 0,
        key_changed: Vec::new(),
        lost: Vec::new(),
        path_up: Vec::new(),
        mounts: Vec::new(),
        key: HubKey::LOCAL,
    };

    /// How the account `route_key` stands.
    pub fn link_of(&self, route_key: &AccountNamed) -> BackendNodeWordsAccountLink<'_> {
        match self.lost.iter().find(|l| l.route_key == *route_key) {
            Some(lost) => BackendNodeWordsAccountLink::Lost(lost),
            None if self.path_up.contains(route_key) => BackendNodeWordsAccountLink::Up,
            None => BackendNodeWordsAccountLink::NotKnown,
        }
    }

    /// Read one frame, its phrases in the words of the catalog `key` (the node's connection) picks.
    pub fn of(key: HubKey, w: &CoreSnapshotWire) -> Self {
        let running = running_tiers(Some(w), &[]);
        let mut venues: Vec<&vike_model::Named<vike_model::Venue>> =
            w.venues.iter().filter(|b| runs(b, w)).map(|b| &b.venue).collect();
        venues.sort_unstable();
        venues.dedup();
        BackendNodeWords {
            running,
            live_none: w.sequence != 0
                && frame_tiers(w).into_iter().all(|t| t.is_some_and(|t| t != AccountTier::Live)),
            venues: venues.len(),
            key_changed: w.key_changed.clone(),
            lost: w
                .venues
                .iter()
                .filter(|b| runs(b, w))
                .filter_map(|b| lost_account(key, b, w))
                .collect(),
            path_up: w.venue_path_up.clone(),
            mounts: Vec::new(),
            key,
        }
    }
}

/// Block `b`'s account, when the frame says it is cut off: the first hop that is down wins, so a lost
/// trade link is not also blamed on the venue past it.
fn lost_account(
    key: HubKey,
    b: &VenueBlockWire,
    w: &CoreSnapshotWire,
) -> Option<BackendNodeWordsLostAccount> {
    let route_key = block_key(b);
    let on = |word, why| BackendNodeWordsLostAccount { route_key: route_key.clone(), word, why };
    if let Some(link) = w.trade_link_down.iter().find(|l| l.route_key == route_key) {
        return Some(on("NO LINK", trade_link_why(key, link)));
    }
    if let Some(path) = w.venue_link_down.iter().find(|d| d.route_key == route_key) {
        let word = if path.no_adapter { "NO ADAPTER" } else { "VENUE DOWN" };
        return Some(on(word, venue_path_why(key, path)));
    }
    let feed = w.price_link_down.iter().find(|p| p.venue == b.venue)?;
    Some(on("NO PRICES", price_link_why(key, feed)))
}

/// The node's words for why, or that it gave none.
fn said(why: &str) -> &str {
    if why.is_empty() { "no reason given" } else { why }
}

fn trade_link_why(key: HubKey, link: &TradeLinkDownWire) -> String {
    let why = link.why_words(key);
    let why = said(&why);
    if link.closed {
        format!(
            "The node's link to the gatewayhub for this account is closed for good ({why}): no order \
             of it reaches the venue, and nothing redials."
        )
    } else {
        format!(
            "The node's link to the gatewayhub for this account is down ({why}), redialling: no order \
             of it reaches the venue until it is back."
        )
    }
}

/// `VenueLinkDownWire::say`, the one wording of that outage, as a sentence of its own.
fn venue_path_why(key: HubKey, path: &VenueLinkDownWire) -> String {
    let words = path.say(key);
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", chars.as_str())
}

fn price_link_why(key: HubKey, feed: &PriceLinkDownWire) -> String {
    format!(
        "This venue's price feed to the node is down ({}): its strategies hear no quote, tick or bar.",
        said(&feed.why_words(key))
    )
}

/// Whether the node runs the account behind block `b`. ⚠ A STOPPED engine keeps its published block
/// (decision 0169 item 5), so a block does not say the account runs: the node's own list does, by
/// route key alone (`CoreSnapshotWire::stopped_row`, the CLI's and the node's own rule), because a tier
/// change lists the account under its NEW tier beside the block's OLD one.
fn runs(b: &VenueBlockWire, w: &CoreSnapshotWire) -> bool {
    w.stopped_row(&block_key(b)).is_none()
}

/// What [`running_tiers`] says of an engine or a mount whose tier the node did not state, or stated in a word this
/// build cannot read ([`VenueBlockWire::tier`]'s rule: never guessed, and never paper: decision 0156).
const TIER_NOT_STATED: &str = "tier ?";

/// **What a node RUNS: the tier of every account it runs**, the loud word first, `LIVE` in capitals so it is
/// impossible to miss: `demo`, `LIVE + demo + paper`, `demo + tier ?`, or `nothing running`. The one word the
/// desktop's daemon tag (`name [LIVE + demo]`, [`BackendNodeWords::running`]), `vike-trader`'s `trade status` and
/// `backend connect` identity lines and its `build` health row print.
///
/// ⚠ **Never `HubIdentityWire::live`.** That is `flags.tradehub_live`, a STOP (decision 0156 item 4): on, each account
/// runs at its own row's tier, so it read `LIVE` on a node with only demo accounts; off, only `paper` accounts run, so
/// it read `paper` on a node with none, running nothing. An account is `paper` only when its row says so.
///
/// The `frame`'s engines answer: the newest block under each account's key ([`block_key`]; the core's list only
/// grows), an account with no strategy mounted included, and a NOT RUNNING account's retained block not counted.
/// `mounts` answer only with no frame to read (its read failed, or it is the pre-fold placeholder, `sequence` 0, which
/// says nothing of what runs: `crates/vike-client/src/first_frame.rs`'s `is_pre_fold`), so nothing there is
/// `nothing running`, only `tier ?`.
pub fn running_tiers(frame: Option<&CoreSnapshotWire>, mounts: &[MountViewWire]) -> String {
    let frame = frame.filter(|f| f.sequence != 0);
    let tiers: Vec<Option<AccountTier>> = match frame {
        Some(f) => frame_tiers(f),
        None => {
            mounts.iter().filter(|m| !m.not_running).map(|m| m.tier.and_then(|t| t.get())).collect()
        }
    };
    if tiers.is_empty() {
        return if frame.is_some() { "nothing running" } else { TIER_NOT_STATED }.to_string();
    }
    let mut said: Vec<&str> = AccountTier::ALL
        .into_iter()
        .rev()
        .filter(|tier| tiers.contains(&Some(*tier)))
        .map(|tier| if tier == AccountTier::Live { "LIVE" } else { tier.as_str() })
        .collect();
    if tiers.contains(&None) {
        said.push(TIER_NOT_STATED);
    }
    said.join(" + ")
}

/// The tier of every account frame `f` runs, `None` where it is not stated: the newest block under each account's key
/// ([`block_key`]; the core's list only grows), a NOT RUNNING account's retained block not counted. The one reading
/// [`running_tiers`] and [`BackendNodeWords::live_none`] share.
fn frame_tiers(f: &CoreSnapshotWire) -> Vec<Option<AccountTier>> {
    let mut newest: Vec<(AccountNamed, &VenueBlockWire)> = Vec::new();
    for block in &f.venues {
        let key = block_key(block);
        match newest.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = block,
            None => newest.push((key, block)),
        }
    }
    newest
        .iter()
        .filter(|(key, _)| f.stopped_row(key).is_none())
        .map(|(_, block)| block.tier.and_then(|t| t.get()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{ArmingNotRunningViewWire, HubIdentityWire};
    use vike_model::TradingState;

    fn block(venue: &str, route_key: &str, tier: Option<&str>) -> VenueBlockWire {
        VenueBlockWire {
            account_code: None,
            order_client_id_shape: None,
            trading_status: None,
            venue: venue.into(),
            balance: 0.0,
            realized_pnl: 0.0,
            commissions_paid: 0.0,
            funding_paid: 0.0,
            equity: 0.0,
            unrealized: 0.0,
            missing_prices: 0,
            margin_used: 0.0,
            free_buying_power: 0.0,
            trading_state: TradingState::Active,
            positions: Vec::new(),
            account: None,
            route_key: Some(route_key.into()),
            symbols: Vec::new(),
            tier: tier.map(Into::into),
            contract_values: Vec::new(),
            admits_symbols: false,
            quote_rates: Vec::new(),
            quote_rates_in: None,
            ledger_currency: None,
            currency_assumed: false,
            balance_is_own_book: false,
        }
    }

    /// A FOLDED frame (`sequence` 1): the pre-fold placeholder says nothing of what runs.
    fn frame(venues: Vec<VenueBlockWire>) -> CoreSnapshotWire {
        CoreSnapshotWire {
            sequence: 1,
            venues,
            identity: Some(HubIdentityWire {
                name: "tradehub".into(),
                strategy: "spread_maker".into(),
                params: String::new(),
                // The daemon's switch is ON in every row below, and must never be what the tag says.
                live: true,
                build: vike_marketdata::Symbol::EMPTY,
                advertise_addr: String::new(),
                priced_venues: None,
            }),
            ..CoreSnapshotWire::empty()
        }
    }

    /// The daemon's tag, as the status bar reads it.
    fn tag(w: &CoreSnapshotWire) -> String {
        BackendNodeWords::of(vike_errors::HubKey::LOCAL, w).running
    }

    /// ⚠ The screenshot's defect: the daemon's switch on, only demo accounts running, `[LIVE]`.
    #[test]
    fn the_tag_names_what_runs_not_the_daemons_switch() {
        let demo = frame(vec![block("bybit", "bybit", Some("demo"))]);
        assert_eq!(tag(&demo), "demo");
        let both = frame(vec![
            block("okx", "okx", Some("paper")),
            block("bybit", "bybit#MAIN", Some("live")),
            block("bybit", "bybit", Some("demo")),
        ]);
        assert_eq!(tag(&both), "LIVE + demo + paper", "the loud word first");
    }

    fn stopped(route_key: &str, tier: Option<&str>) -> ArmingNotRunningViewWire {
        ArmingNotRunningViewWire {
            venue: route_key.into(),
            account: None,
            route_key: route_key.into(),
            tier: tier.map(Into::into),
            detail_error: None,
            block_word: Some(vike_model::ArmingBlock::NoCredentials),
            error: None,
        }
    }

    /// A stopped engine keeps its block: a live account the node lists as not running is not what
    /// runs.
    #[test]
    fn a_stopped_account_is_not_in_the_tag_or_the_count() {
        let mut w = frame(vec![
            block("binance", "binance", Some("live")),
            block("bybit", "bybit", Some("demo")),
        ]);
        w.not_running = vec![stopped("binance", None)];
        assert_eq!(tag(&w), "demo");
        assert_eq!(BackendNodeWords::of(vike_errors::HubKey::LOCAL, &w).venues, 1);
    }

    /// ⚠ A tier change lists the account under its NEW tier while the stopped engine's block keeps
    /// the OLD one, so the route key alone decides (`CoreSnapshotWire::stopped_row`): a match on the tier
    /// as well read that stopped engine as running, counted it and blamed its dead link.
    #[test]
    fn a_tier_change_reads_the_stopped_engine_as_stopped() {
        let mut w =
            frame(vec![block("bybit", "bybit", Some("demo")), block("okx", "okx", Some("paper"))]);
        w.trade_link_down = vec![trade_link("bybit", true)];
        w.not_running = vec![stopped("bybit", Some("live"))];
        assert_eq!(tag(&w), "paper");
        let words = BackendNodeWords::of(vike_errors::HubKey::LOCAL, &w);
        assert_eq!(words.venues, 1);
        assert!(words.lost.is_empty(), "not one more lost account: {:?}", words.lost);
    }

    /// An unsaid or unknown tier is unknown, never paper; a node that runs nothing says that.
    #[test]
    fn an_unsaid_tier_is_unknown_and_nothing_running_says_so() {
        assert_eq!(tag(&frame(vec![block("okx", "okx", None)])), "tier ?");
        assert_eq!(tag(&frame(vec![block("okx", "okx", Some("sim"))])), "tier ?");
        assert_eq!(tag(&frame(Vec::new())), "nothing running");
    }

    /// The tag is `vike-trader`'s word too ([`running_tiers`], one rule): the pre-fold
    /// placeholder (`sequence` 0) says nothing of what runs, so it reads `tier ?`, never `nothing running`
    /// (before the rule was one, the desktop read it as `nothing running`).
    #[test]
    fn the_pre_fold_placeholder_reads_as_not_stated() {
        let placeholder = CoreSnapshotWire { sequence: 0, ..frame(Vec::new()) };
        assert_eq!(tag(&placeholder), "tier ?");
    }

    /// ⚠ The owner's report: `can place REAL orders` on a node running only paper. `live_none` is true only
    /// when every running account states a tier and none is live; an unstated tier, one live account or the
    /// pre-fold placeholder keep it false (not known: the warning stays).
    #[test]
    fn live_none_only_when_every_running_tier_is_stated_and_none_is_live() {
        let live_none =
            |w: &CoreSnapshotWire| BackendNodeWords::of(vike_errors::HubKey::LOCAL, w).live_none;
        let paper_demo =
            frame(vec![block("okx", "okx", Some("paper")), block("bybit", "bybit", Some("demo"))]);
        assert!(live_none(&paper_demo));
        assert!(live_none(&frame(Vec::new())), "running nothing runs nothing live");
        let one_live = frame(vec![
            block("okx", "okx", Some("paper")),
            block("bybit", "bybit#MAIN", Some("live")),
        ]);
        assert!(!live_none(&one_live));
        assert!(!live_none(&frame(vec![
            block("okx", "okx", Some("paper")),
            block("bybit", "bybit", None)
        ])));
        assert!(!live_none(&CoreSnapshotWire { sequence: 0, ..paper_demo }));
        assert!(!BackendNodeWords::default().live_none && !BackendNodeWords::NONE.live_none);
        // A stopped live account is not what runs.
        let mut stopped_live = frame(vec![
            block("binance", "binance", Some("live")),
            block("bybit", "bybit", Some("demo")),
        ]);
        stopped_live.not_running = vec![stopped("binance", None)];
        assert!(live_none(&stopped_live));
    }

    /// ⚠ `0 venues` on a node with 11 engines: the count is venues the node runs an account on, not
    /// the desktop's market-data feeds, and two accounts of a venue are one venue.
    #[test]
    fn the_count_is_the_venues_the_node_runs() {
        let w = frame(vec![
            block("bybit", "bybit", Some("demo")),
            block("bybit", "bybit#SUB", Some("demo")),
            block("binance", "binance", Some("demo")),
            block("binance", "binance#PERP", Some("demo")),
            block("okx", "okx", Some("demo")),
        ]);
        assert_eq!(BackendNodeWords::of(vike_errors::HubKey::LOCAL, &w).venues, 3);
        assert_eq!(BackendNodeWords::of(vike_errors::HubKey::LOCAL, &frame(Vec::new())).venues, 0);
    }

    fn trade_link(route_key: &str, closed: bool) -> TradeLinkDownWire {
        TradeLinkDownWire { route_key: route_key.into(), down_ms: 60_000, closed, why_says: None }
    }

    fn venue_path(route_key: &str, no_adapter: bool) -> VenueLinkDownWire {
        VenueLinkDownWire {
            route_key: route_key.into(),
            failed_restarts: 0,
            retry_in_ms: 0,
            no_adapter,
            why_says: None,
            effect_says: None,
        }
    }

    /// Each hop reads as itself, the first one down wins, and `venue_path_up` is the only thing that
    /// says "up": the same account with nothing said reads "not known".
    #[test]
    fn a_lost_or_adapterless_account_reads_as_such_and_only_the_list_says_up() {
        let mut w = frame(vec![
            block("binance", "binance", Some("demo")),
            block("bybit", "bybit", Some("demo")),
            block("okx", "okx", Some("demo")),
            block("deribit", "deribit", Some("demo")),
            block("hyperliquid", "hyperliquid", Some("demo")),
            block("polymarket", "polymarket", Some("demo")),
        ]);
        w.trade_link_down = vec![trade_link("binance", false), trade_link("bybit", true)];
        // A lost trade link is not also blamed on the venue past it.
        w.venue_link_down = vec![
            venue_path("binance", false),
            venue_path("okx", true),
            venue_path("deribit", false),
        ];
        w.price_link_down = vec![PriceLinkDownWire {
            venue: "hyperliquid".into(),
            down_ms: 1,
            of: 2,
            why_says: None,
        }];
        w.venue_path_up = vec!["polymarket".into()];
        let words = BackendNodeWords::of(vike_errors::HubKey::LOCAL, &w);
        let lost = |key: &str| match words.link_of(&key.into()) {
            BackendNodeWordsAccountLink::Lost(l) => (l.word, l.why.clone()),
            other => panic!("{key} reads {other:?}"),
        };
        assert_eq!(lost("binance").0, "NO LINK");
        assert!(lost("binance").1.contains("redialling"), "{}", lost("binance").1);
        assert!(lost("bybit").1.contains("closed for good"), "{}", lost("bybit").1);
        assert_eq!(lost("okx").0, "NO ADAPTER");
        assert!(
            lost("okx").1.starts_with("The gatewayhub has NO LIVE ADAPTER"),
            "{}",
            lost("okx").1
        );
        assert_eq!(lost("deribit").0, "VENUE DOWN");
        assert!(lost("deribit").1.starts_with("The venue path is DOWN"), "{}", lost("deribit").1);
        assert_eq!(lost("hyperliquid").0, "NO PRICES");
        assert!(lost("hyperliquid").1.contains("no reason given"), "{}", lost("hyperliquid").1);
        assert_eq!(words.link_of(&"polymarket".into()), BackendNodeWordsAccountLink::Up);
        assert_eq!(words.link_of(&"nobody".into()), BackendNodeWordsAccountLink::NotKnown);
        assert_eq!(words.lost.len(), 5);
    }

    /// An account the node does not run is NOT RUNNING, its own state: not one more lost account.
    #[test]
    fn a_stopped_account_is_not_counted_lost() {
        let mut w = frame(vec![block("binance", "binance", Some("demo"))]);
        w.trade_link_down = vec![trade_link("binance", true)];
        w.not_running = vec![stopped("binance", None)];
        assert!(BackendNodeWords::of(vike_errors::HubKey::LOCAL, &w).lost.is_empty());
    }
}
