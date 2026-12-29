//! ibkr's VENUE ADAPTER — the `vike_bridge_core::venue_adapter::VenueAdapter` contract over the
//! socket/cpapi exec client and a dedicated reconcile client on the exec's OWN product
//! (docs/decisions/0096-each-bridge-mounts-itself-behind-one-contract.md, decision 0140).
//!
//! Moved, behaviour unchanged, from `vike-tradehub-core`: its `("ibkr", _)` arm (now
//! [`VenueAdapterIbkr::start`]), its arming-probe row ([`VenueAdapterIbkr::resolve`]) and its clock,
//! book-identity and grid-source rows ([`VenueAdapterIbkr::declaration`]).
//!
//! ⚠ **Compiled only under this crate's `ibkr` umbrella** (`ibkr-socket` + `ibkr-cpapi`): the start
//! reads BOTH backends — the cpapi and socket reconcile clients and the socket contract pre-fetch. A build without
//! the feature has no IBKR start at all, and `vike-tradehub`'s registry says so with a
//! `FeatureAbsent` row: the venue runs paper and the arming screen names the missing feature.
//!
//! IBKR reads the started ACCOUNT's credential FIELDS — `ACCOUNT`, `CLIENT_ID`,
//! `DATA_CLIENT_ID`, `RECON_CLIENT_ID`, `MKTDATA_TYPE` (`AdapterInputs::credentials`, decision 0156
//! item 6) — and its tier's gateway: the `venue.ibkr.<tier>.backend` row and the tier's `venue_url`
//! addresses (`crate::config::gateway_addresses`), NOT the generic `API_KEY`/`API_SECRET` shape. An
//! account that holds neither its `ACCOUNT` nor, on the socket backend, the gateway's login pair does
//! not run (absent credentials are the live gate: `crate::config::account_is_stored`).
//! The exec backend (socket by default, or cpapi) is chosen inside
//! [`crate::connect_execution_client`] by `config.backend`.
//!
//! # An account that stores no `ACCOUNT` learns it from the gateway (socket only)
//!
//! The exec connect takes the account from the login's `managedAccounts`
//! (`crate::config::account_from_gateway`: exactly ONE, or the start is refused in words, NOT RUNNING), and the
//! start puts it in the config before the contract pre-fetch and the reconcile client read it. The account so learned
//! reaches the store only as the venue's answer about the book: the start reports it as the contract's
//! `BookConfirmed`, which the gatewayhub PARKS (its `book_identity` module's `record_confirmation`) and
//! `vike-trader account confirm` folds into the `account` row's `venue_account_id`. Nothing here writes a credential.
//! A stored `ACCOUNT` is checked against the same list and, when the login manages it, starts exactly as before.
//!
//! ⚠ **So the missing field is no longer an accidental live gate**: a `live` account holding only its gateway
//! login pair, which did NOT RUN before for want of `ACCOUNT`, STARTS the live engine at its next start once its
//! `account` row is active. `account.active` is the switch, as the root `CLAUDE.md` says it should be.
//!
//! # The account's tier picks the arm, and ONE decision (`VenueAdapterIbkr::decide`)
//!
//! An account has ONE tier ([`vike_bridge_core::venue_adapter::AdapterInputs::tier`], its `account`
//! row's) and its fields are that tier's: there is no demo set stored beside a live one, so neither
//! arm reads, falls back to or warns about the other tier's account. `resolve` and `start` are the
//! same function over the same inputs, so the arming screen and the start cannot disagree:
//!
//! 1. **A `live` account arms the LIVE tier** — `ArmingResolution::Armed` at the live tier, bound
//!    `AccountTier::Live`, with a REAL-MONEY warning at start — **only when ALL of these hold**, read
//!    in this order:
//!    * its `ACCOUNT` is stored, or on the socket backend the gateway's login pair
//!      (`crate::config::account_is_stored`);
//!    * the settings database's `account` table has an ACTIVE ibkr/live row for this account
//!      (`account.active` is the off switch). A store that cannot say — no table, unreadable, a
//!      process that read none — is NOT "active": real money is never armed on an assumption;
//!    * the LIVE tier's config loads (`venue.ibkr.live.backend` parses and the live addresses
//!      resolve: `crate::config::gateway_addresses`);
//!    * its backend is `socket` or `cpapi`. A `cpapi` LIVE tier arms HELD:
//!      `held_below_live: Some(ArmingHeldBelowLive::OrdersHeld)` (below).
//!
//!    A `live` account whose `ACCOUNT` is stored and that one of the other rules refuses does NOT
//!    RUN, with [`ArmingNotRunningCause::LiveTierNotWired`] (the cause for "present and not used"), and the
//!    start names the rule at `error!`. It never starts the demo tier: its `ACCOUNT` is a live
//!    account.
//! 2. **A `demo` account arms the DEMO tier exactly as it always did** — an `ACCOUNT` whose config
//!    loads on the demo tier's gateway rows answers
//!    `ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: Some(ArmingHeldBelowLive::DemoOnlyArm) }`,
//!    byte for byte, whatever the `account` table says of a live row. (`paper` never reaches a
//!    bridge; it reads as `demo` does.)
//! 3. **Otherwise PAPER** with [`ArmingNotRunningCause::NoCredentials`]: no credential stored (neither `ACCOUNT`
//!    nor, on the socket, the gateway's login pair), or a demo config the loader refuses. No new cause: a shared `ArmingNotRunningCause` is a coordinated change.
//!
//! ⚠ **cpapi LIVE starts with every ORDER HELD** (stage A of
//! `docs/decisions/0140-ibkr-rides-one-session-one-product-one-tier.md`). The cpapi backend has NO
//! observed live fill path (`crates/bridges/vike-ibkr/src/transport/cpapi/decode.rs`'s
//! `decode_websocket_frame` decodes only `sor`; a fill is recovered only by `request_open_orders` on a
//! `StreamResync`), so a real order could be placed and its fill never seen. So a `(cpapi, live)`
//! arm resolves `Armed { tier: AccountTier::Live, held_below_live: Some(ArmingHeldBelowLive::OrdersHeld) }`:
//! it connects to the real account, its reconcile client rides the SAME CP Gateway session, and its
//! exec client refuses every order loudly (`orders_held`'s `held`, the shared `ExecutionClientOrdersHeld`: a synthesized terminal
//! `OrderRejected` per order), with `vike-tradehub-core` holding it in front as well. The hold is lifted
//! only by the change that adds the cpapi fill decoder from captured live frames (stage B), never
//! by a setting. Former name, kept because decision 0140's Context cites it: the hold replaced
//! `LiveRefusal::CpapiHeld`, which refused a cpapi LIVE tier outright (paper, `LiveTierNotWired`).
//!
//! ⚠ **The reconcile client rides the exec's OWN product, on BOTH tiers** (decision 0140;
//! `start_with` picks it by `config.backend`). One IBKR account admits ONE session
//! (`docs/ops/ibkr-socket-gateway.md` §5), so a socket exec gets the socket
//! `crate::reconcile::socket::ReconcileClientIbkrSocket` — another API client id
//! (the account's `RECON_CLIENT_ID`, default `client_id + 2`) on the same IB Gateway login — and a
//! cpapi exec gets `crate::reconcile::cpapi::ReconcileClientIbkrCpapi` against the same CP Gateway. A cpapi
//! reconcile is never built beside a socket exec: it would evict one session, or read whichever
//! account the CP Gateway holds. Because reconcile now rides the exec's own gateway the LIVE tier
//! builds one too, under the root rollout rule (ibkr stays at `quarantine` until its POSITION
//! report is proven complete on a live account). Like the demo tier there is NO auto-reconnect and
//! NO auto-relogin in the start: a failed connect (`IbkrError::Connect`) leaves the account NOT
//! RUNNING with `ArmingBlock::VenueUnreachable` (decision 0156, never a paper stand-in), which the
//! tradehub's account watcher asks again until IB Gateway answers; any later failure is
//! `ArmingBlock::AdapterFailed` and parks. The gatewayhub's supervisor rebuilds a dropped session
//! (`crates/vike-gatewayhub/CLAUDE.md`).
//!
//! ⚠ **A LIVE ACCOUNT THAT DOES NOT ARM IS NAMED, NOT IGNORED.** Whatever the live tier does not
//! do, the log says which and why, in ONE function (`VenueAdapterIbkr::say_what_the_live_tier_is`)
//! that `start` calls for the account it is starting and [`VenueAdapter::report_not_running_account`]
//! calls for a labelled account that is never started. A `live` account written WITHOUT its
//! `ACCOUNT` (a client id, and the account forgotten) is an `error!` naming the field it lacks. The
//! REAL-MONEY announcement of a started live client is a separate, single call
//! (`VenueAdapterIbkr::announce_live_start`).
//!
//! ⚠ WEAKER ROBUSTNESS CONTRACT, the same as cTrader's: `connect` is a BLOCKING, FALLIBLE handshake
//! performed synchronously at start (socket: TCP connect + API handshake to a running TWS/Gateway;
//! cpapi: a browser-authenticated Client Portal Gateway). A connect failure leaves the account
//! NOT RUNNING (`AdapterOutcome::paper()` is folded into `ArmingBlock::AdapterFailed` by the
//! host, decision 0156) — there is no in-thread reconnect.

use std::sync::Arc;

use vike_bridge_core::venue_adapter::{
    AdapterInputs, AdapterOutcome, AdapterRequest, ArmingHeldBelowLive, ArmingNotRunningCause,
    ArmingResolution, BookConfirmed, BookIdentityRule, ClockDeclaration, VenueAdapter,
    VenueAdapterDeclaration, VenueAdapterExecutionOutcome, VenueAdapterExecutionRunning,
    account_phrase, reconcile_if_enabled,
};
use vike_execution::recon::ReconcileClient;
use vike_execution::{EventSender, ExecutionClient};
use vike_model::SymbolProperties;
use vike_model::{AccountTier, GridSource};
use vike_order_sessions::OrderSessions;
use vike_venues::IbkrBackend;

use crate::config::{
    IbkrConfig, account_is_stored, gateway_addresses, load_ibkr_config_from, required_fields,
};
use crate::reconcile::cpapi::{VENUE, recon_client};
use crate::refusals::RefusalIbkrVenueRead;
use crate::transport::error_codes::IbkrError;

mod orders_held;

/// ibkr's start. `vike_tradehub::registry::REGISTRY` holds `&VenueAdapterIbkr` under that crate's
/// `ibkr` feature.
pub struct VenueAdapterIbkr;

/// What the settings database's `account` table says about this account's LIVE row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveRow {
    /// A row for this venue, tier `live` and this label exists and is active.
    Active,
    /// The row exists and the operator switched it off (`account.active`).
    Deactivated,
    /// The table answered and holds no such row.
    NoRow,
    /// The table could not be asked, with the reason (a fixed sentence — never a path or a value).
    Unknowable(&'static str),
}

/// A process that read no settings store (a test, a tool): nothing can say the account is active.
const STORE_UNREAD: &str =
    "this process read no settings store, so nothing says the LIVE account is active";
/// A store with no `account` table (no database, or one older than the table).
const STORE_NO_TABLE: &str = "the settings store carries no `account` table (`vike-trader secrets init` creates it), so nothing says the LIVE account is active";
/// A store that exists and would not answer.
const STORE_UNREADABLE: &str = "the settings store's `account` table would not read, so nothing says the LIVE account is active";

/// Why a `live` account's stored `ACCOUNT` does not arm. One variant per rule of the module doc's
/// list after the first, in the order they are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveRefusal {
    Deactivated,
    NoRow,
    Unknowable(&'static str),
    GatewayRefused,
    BackendUnwired,
}

impl LiveRefusal {
    /// The reason, as a clause of the sentences `say_what_the_live_tier_is` speaks. Names settings
    /// and tables, never a credential field's value.
    fn why(self) -> &'static str {
        match self {
            LiveRefusal::Deactivated => {
                "its `account` row is deactivated (`account.active` is off), which is the off \
                 switch for the LIVE tier"
            }
            LiveRefusal::NoRow => {
                "the settings database has no LIVE ibkr row in its `account` table for it, so \
                 nothing says it is active (`vike-trader account ls` prints the rows)"
            }
            LiveRefusal::Unknowable(why) => why,
            LiveRefusal::GatewayRefused => {
                "its gateway does not load: a live address row refused or not `host:port` \
                 (`vike-trader config url ls --venue ibkr`; the start names the row), or a \
                 `venue.ibkr.live.backend` that is neither `socket` nor `cpapi`"
            }
            LiveRefusal::BackendUnwired => {
                "its backend is `oauth`, which has no backend of its own yet — set \
                 `venue.ibkr.live.backend` to `socket`"
            }
        }
    }
}

/// What a `live` account holds of the LIVE tier and whether it arms.
enum LiveTier {
    /// No credential stored (`account_is_stored`): the ordinary unconfigured state, silent but for a
    /// half-written set.
    Absent,
    /// Stored, and every rule holds. Carries the config the start connects with.
    Arms(IbkrConfig),
    /// Stored, and one rule refuses it.
    Refused(LiveRefusal),
}

/// [`LiveTier`] without the config, for the sentence-speaking half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveSummary {
    /// No stored LIVE `ACCOUNT`: a `live` account without one, or an account whose tier is not
    /// `live` (whose `ACCOUNT` is no live account).
    Absent,
    Arms,
    Refused(LiveRefusal),
}

/// What `resolve` and `start` both act on.
enum VenueAdapterStartPlan {
    /// Start the LIVE tier — real funds.
    Live(IbkrConfig),
    /// Start the DEMO (paper-account) tier, as this arm always did.
    Demo(IbkrConfig),
    /// Start no client, and why.
    Paper(ArmingNotRunningCause),
}

/// A [`VenueAdapterStartPlan`] plus the fact the log needs beside it.
struct Decision {
    plan: VenueAdapterStartPlan,
    live: LiveSummary,
}

impl VenueAdapterIbkr {
    /// This `demo` account's config — its credential stored and every optional field parseable — on
    /// the DEMO tier's gateway settings (`AdapterInputs::settings`, decision 0095).
    fn config(inputs: &AdapterInputs<'_>) -> Option<IbkrConfig> {
        load_ibkr_config_from(AccountTier::Demo, &inputs.credentials, inputs.settings)
    }

    /// What the `account` table says about this account's LIVE row — the `active` flag is the
    /// operator's off switch, and a table that cannot be asked is never read as "active".
    fn live_row(inputs: &AdapterInputs<'_>) -> LiveRow {
        let Some(rows) = inputs.accounts.rows() else {
            return LiveRow::Unknowable(STORE_UNREAD);
        };
        let Ok(accounts) = rows else {
            return LiveRow::Unknowable(STORE_UNREADABLE);
        };
        let Some(known) = accounts.known() else {
            return LiveRow::Unknowable(STORE_NO_TABLE);
        };
        let mut mine = known.iter().filter(|r| {
            r.venue == VENUE.word()
                && r.tier == AccountTier::Live
                && r.label.as_deref() == inputs.account.text()
        });
        match mine.next() {
            None => LiveRow::NoRow,
            Some(first) => {
                if first.active || mine.any(|r| r.active) {
                    LiveRow::Active
                } else {
                    LiveRow::Deactivated
                }
            }
        }
    }

    /// A `live` account's LIVE tier, rule by rule, in the order the module doc lists them.
    fn live_tier(inputs: &AdapterInputs<'_>) -> LiveTier {
        // The FIELDS alone decide "stored" — `ACCOUNT`, or the gateway's login pair on the socket
        // (the Gateway holds the login) — never the loader: a live GATEWAY row nobody can parse must
        // not turn a stored live account into "the store holds nothing".
        if !account_is_stored(AccountTier::Live, &inputs.credentials, inputs.settings) {
            return LiveTier::Absent;
        }
        match Self::live_row(inputs) {
            LiveRow::Active => {}
            LiveRow::Deactivated => return LiveTier::Refused(LiveRefusal::Deactivated),
            LiveRow::NoRow => return LiveTier::Refused(LiveRefusal::NoRow),
            LiveRow::Unknowable(why) => return LiveTier::Refused(LiveRefusal::Unknowable(why)),
        }
        let Some(config) =
            load_ibkr_config_from(AccountTier::Live, &inputs.credentials, inputs.settings)
        else {
            return LiveTier::Refused(LiveRefusal::GatewayRefused);
        };
        match config.backend {
            // `cpapi` arms too, with every order held (`live_orders_held`; decision 0140, stage A).
            IbkrBackend::Socket | IbkrBackend::Cpapi => LiveTier::Arms(config),
            IbkrBackend::Oauth => LiveTier::Refused(LiveRefusal::BackendUnwired),
        }
    }

    /// **THE decision** `resolve` and `start` share: the account's tier picks the arm — a `live`
    /// account the LIVE tier when it arms, else paper with the cause named; a `demo` account the
    /// DEMO tier when its config loads, else paper.
    fn decide(inputs: &AdapterInputs<'_>) -> Decision {
        let (plan, live) = match inputs.tier {
            AccountTier::Live => match Self::live_tier(inputs) {
                LiveTier::Arms(config) => (VenueAdapterStartPlan::Live(config), LiveSummary::Arms),
                // A stored LIVE `ACCOUNT` that a rule refuses: present and unused, never the demo
                // tier — it is a live account.
                LiveTier::Refused(why) => (
                    VenueAdapterStartPlan::Paper(ArmingNotRunningCause::LiveTierNotWired),
                    LiveSummary::Refused(why),
                ),
                LiveTier::Absent => (
                    VenueAdapterStartPlan::Paper(ArmingNotRunningCause::NoCredentials),
                    LiveSummary::Absent,
                ),
            },
            // `paper` never reaches a bridge (`vike-tradehub-core` returns first); it reads as `demo` does.
            AccountTier::Demo | AccountTier::Paper => {
                let plan = Self::config(inputs).map_or(
                    VenueAdapterStartPlan::Paper(ArmingNotRunningCause::NoCredentials),
                    VenueAdapterStartPlan::Demo,
                );
                (plan, LiveSummary::Absent)
            }
        };
        Decision { plan, live }
    }

    /// **Everything this arm says about a LIVE account it does not use**, in one place: `start`
    /// calls it for the account it is starting and [`VenueAdapter::report_not_running_account`] for a
    /// labelled account that is never started, so the two cannot word one fact two ways. A
    /// DIAGNOSTIC: it returns nothing and is reached only after the decision, so it cannot move a
    /// venue between paper and live. Every line carries `venue`, `account` and `found_tier` (never
    /// `tier`, which on a start line means the tier that was BOUND —
    /// `crates/vike-ops/tests/venues/live_mount_line_gate.rs`), and no credential value; the only
    /// credential words in it are the FIELD names a half-written set lacks.
    fn say_what_the_live_tier_is(inputs: &AdapterInputs<'_>, decision: &Decision) {
        let account = inputs.account;
        let whose = account_phrase(account);
        match (&decision.plan, decision.live) {
            // A live account a rule refused: it is why the venue is on paper.
            (
                VenueAdapterStartPlan::Paper(ArmingNotRunningCause::LiveTierNotWired),
                LiveSummary::Refused(why),
            ) => {
                // A refused ADDRESS is named in the same one line, the row and all (decision 0265).
                let address = match why {
                    LiveRefusal::GatewayRefused => {
                        gateway_addresses(AccountTier::Live, inputs.settings)
                            .err()
                            .map(|refusal| format!(" ({refusal})"))
                    }
                    _ => None,
                }
                .unwrap_or_default();
                tracing::error!(
                    venue = VENUE.word(),
                    account = %account,
                    found_tier = AccountTier::Live.as_str(),
                    "ibkr: a LIVE-tier account is stored for {whose} and it is NOT used: {}{address}. \
                     ibkr is NOT RUNNING: nothing was signed and no order can reach the live account. \
                     `vike-trader secrets ls` names what the store holds",
                    why.why()
                );
            }
            // A `live` account with no `ACCOUNT`. If it holds any other field the set is
            // half-written, and the missing field names are the answer (names only, never a value).
            (VenueAdapterStartPlan::Paper(_), LiveSummary::Absent)
                if inputs.tier == AccountTier::Live =>
            {
                let missing = inputs.credentials.missing(&required_fields());
                if inputs.credentials.holds_any() && !missing.is_empty() {
                    let names =
                        missing.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
                    tracing::error!(
                        venue = VENUE.word(),
                        account = %account,
                        found_tier = AccountTier::Live.as_str(),
                        missing_keys = %missing.join(", "),
                        "ibkr: a LIVE-tier credential set is stored for {whose} but it is INCOMPLETE \
                         — {names} unset or blank (on the socket backend the gateway's login pair, \
                         `USERNAME` and `PASSWORD`, stands in for it and the account is learned at \
                         connect; the Client Portal backend needs the field). Completing it does not \
                         mount it by itself: the LIVE tier arms only with an ACTIVE LIVE account row \
                         (tier `live`) and a socket gateway. ibkr is NOT RUNNING and nothing was signed. \
                         To trade the paper account, give it its own account row at tier `demo` \
                         with its paper-account `ACCOUNT`; `vike-trader secrets ls` names what the \
                         store holds"
                    );
                }
            }
            _ => {}
        }
    }

    /// **A DEMO account's refused gateway ADDRESS, named** (decision 0265): it holds its credential
    /// (`account_is_stored`) and does not run because its tier's `venue_url` row is missing, is the live one
    /// or (the socket row) is not `host:port` ([`crate::config::gateway_addresses`]). The arming cause stays the loader's `NoCredentials`
    /// (a new shared `ArmingNotRunningCause` is a coordinated change); this line names the row. A LIVE account's
    /// refused address rides its one refusal line ([`Self::say_what_the_live_tier_is`]). `start` and
    /// [`VenueAdapter::report_not_running_account`] both call it.
    fn say_a_refused_demo_address(inputs: &AdapterInputs<'_>, decision: &Decision) {
        let stored = account_is_stored(inputs.tier, &inputs.credentials, inputs.settings);
        if !matches!(decision.plan, VenueAdapterStartPlan::Paper(_))
            || inputs.tier == AccountTier::Live
            || !stored
        {
            return;
        }
        if let Err(why) = gateway_addresses(inputs.tier, inputs.settings) {
            tracing::error!(
                venue = VENUE.word(),
                account = %inputs.account,
                found_tier = inputs.tier.as_str(),
                "{why}. ibkr is NOT RUNNING for this account: nothing was dialled"
            );
        }
    }

    /// **The real-money warning of a started LIVE client** — one call, the only line that announces
    /// the live tier (`crates/vike-ops/tests/venues/live_mount_line_gate.rs` holds the
    /// convention: `venue`, `account`, `tier`, and a message that begins with the prefix an alert
    /// rule matches on). Names the gateway endpoint, which is a setting and not a credential.
    fn announce_live_start(inputs: &AdapterInputs<'_>, config: &IbkrConfig) {
        tracing::warn!(
            venue = VENUE.word(),
            account = %inputs.account,
            tier = AccountTier::Live.as_str(),
            backend = ?config.backend,
            host = %config.host,
            port = config.port,
            "⚠ REAL-MONEY: ibkr: LIVE exec client — real orders on a REAL-FUNDS Gateway account \
             (real funds). There is no auto-reconnect and no auto-relogin on this tier: one IBKR \
             account admits one session, and a dead socket latches the venue closed until the host \
             rebuilds it (a restart)"
        );
    }

    /// **The real-money line of a started LIVE client whose orders are HELD** (`(cpapi, live)`,
    /// stage A of decision 0140): the same convention as [`Self::announce_live_start`], because the
    /// session IS the real account (its data and its reconcile are real; only its orders are
    /// refused). Said instead of that line, never beside it.
    fn announce_held_live_start(inputs: &AdapterInputs<'_>, config: &IbkrConfig) {
        tracing::warn!(
            venue = VENUE.word(),
            account = %inputs.account,
            tier = AccountTier::Live.as_str(),
            backend = ?config.backend,
            cpapi_url = %config.cpapi_url,
            "⚠ REAL-MONEY: ibkr: LIVE exec client with every ORDER HELD — connected to a REAL-FUNDS \
             account over the Client Portal Gateway; its data and reconcile run and EVERY order is \
             refused, because cpapi has no observed live fill path (decision 0140, stage A). No \
             setting lifts the hold. There is no auto-reconnect and no auto-relogin on this tier"
        );
    }
}

/// **Whether a LIVE arm on `config` holds every order**: stage A of
/// `docs/decisions/0140-ibkr-rides-one-session-one-product-one-tier.md`. `cpapi` has no observed
/// live fill path, so its LIVE tier binds, serves data and reconciles, and sends no order
/// (`orders_held`'s `held`). The one place the rule is written: `resolve` answers
/// `ArmingHeldBelowLive::OrdersHeld` off it and `start_with` wraps the client off it, so the two cannot
/// disagree. Only stage B (the fill decoder from captured live frames) changes it.
fn live_orders_held(config: &IbkrConfig) -> bool {
    config.backend == IbkrBackend::Cpapi
}

impl VenueAdapter for VenueAdapterIbkr {
    fn venue(&self) -> vike_model::Venue {
        VENUE
    }

    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration {
            addresses_accounts: true,
            process_exclusive: None,
            // Interval-only reconcile: `vike_tradehub_core::assemble_runtime` threads no trigger for this venue.
            // The start states no grid: the engine and every order take the datahub's row (decision 0337 item 4); its
            // pre-fetch (`crates/bridges/vike-ibkr/src/instrument/properties.rs`'s `fetch_ibkr_properties`) reads the
            // contract's point value alone.
            grid_source: GridSource::NoGrid,
            // `crates/bridges/vike-ibkr/src/config.rs`'s `load_ibkr_config_from`: the `ACCOUNT`
            // field selects the `DU…`/`U…` account every order is placed in. An account that stores
            // none is named by the book its start reported and `vike-trader account confirm` folded
            // (`venue_account_id`, read before these fields).
            book_identity: BookIdentityRule::Named {
                name_fields: &["ACCOUNT"],
                evm_key_fields: &[],
            },
            // Neither backend offers a public clock: the socket API's time request rides the
            // authenticated TWS socket and the CP Gateway is a LOCAL process, so a "server time"
            // read there would largely be this host comparing itself against itself.
            clock: ClockDeclaration::NotWired {
                reason: "feature-gated here, and both backends put the clock behind an \
                         authenticated TWS socket / local CP-Gateway session this pre-mount step \
                         does not open",
                unmeasured_risk: None,
            },
        }
    }

    fn resolve(&self, inputs: &AdapterInputs<'_>) -> ArmingResolution {
        match Self::decide(inputs).plan {
            VenueAdapterStartPlan::Live(config) => ArmingResolution::Armed {
                tier: AccountTier::Live,
                held_below_live: live_orders_held(&config)
                    .then_some(ArmingHeldBelowLive::OrdersHeld),
            },
            VenueAdapterStartPlan::Demo(_) => ArmingResolution::Armed {
                tier: AccountTier::Demo,
                held_below_live: Some(ArmingHeldBelowLive::DemoOnlyArm),
            },
            VenueAdapterStartPlan::Paper(cause) => ArmingResolution::NotRunning(cause),
        }
    }

    fn start(&self, req: AdapterRequest<'_>) -> AdapterOutcome {
        // Read BEFORE `req` moves into `start_with`; the connect closure hands them to the client.
        let halt_path = req.inputs.process.halt_path.clone();
        let sessions = std::sync::Arc::clone(req.inputs.order_sessions);
        let grids = req.grids.clone();
        start_with(
            req,
            crate::reconcile::socket::socket_reconcile_client,
            recon_client,
            move |config, events| {
                crate::connect_execution_client(config, events, &sessions, grids).map(
                    |(client, account)| {
                        let client = client.with_halt_path(halt_path);
                        (
                            Box::new(client)
                                as Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>,
                            account,
                        )
                    },
                )
            },
            crate::fetch_ibkr_properties,
        )
    }

    /// A labelled account is started only when it armed, so one with no usable account never
    /// reaches `start`; `vike-tradehub-core` asks for what `start` would have said (see the trait method).
    fn report_not_running_account(&self, inputs: &AdapterInputs<'_>) {
        let decision = Self::decide(inputs);
        Self::say_what_the_live_tier_is(inputs, &decision);
        Self::say_a_refused_demo_address(inputs, &decision);
    }

    /// The account's open orders, every contract's, read on its RUNNING socket reconcile connection
    /// (`crate::reconcile::venue_read`): no connection of its own. The cpapi backend, the balance and the
    /// positions are not offered.
    fn venue_read(
        &self,
        inputs: &AdapterInputs<'_>,
        kind: vike_model::VenueReadKind,
    ) -> Result<vike_model::VenueRead, vike_utility::errors::CarriedRefusal> {
        if kind != vike_model::VenueReadKind::OpenOrders {
            return Err(vike_model::not_offered_words(VENUE.word(), kind).into());
        }
        let config = match Self::decide(inputs).plan {
            VenueAdapterStartPlan::Demo(config) | VenueAdapterStartPlan::Live(config) => config,
            VenueAdapterStartPlan::Paper(_) => {
                return Err(RefusalIbkrVenueRead::AccountDoesNotArm.carried());
            }
        };
        match config.backend {
            IbkrBackend::Socket | IbkrBackend::Oauth => {
                crate::reconcile::venue_read::open_orders(&config).map_err(|why| why.carried())
            }
            IbkrBackend::Cpapi => Err(RefusalIbkrVenueRead::CpapiBackend.carried()),
        }
    }

    /// **The gateway the daemon supervises**: the port the SOCKET bridge dials, read from the tier's own rows
    /// (`crate::gateway_watch::IbkrGateway::supervised`). `cpapi` and `oauth` answer `None` (the cpapi pump redials and
    /// resyncs by itself), and a row that cannot be read says why at warn and supervises nothing (the start refuses the
    /// same row). Moved unchanged from the gatewayhub's `link_watch`, which named this venue.
    fn link_probe(
        &self,
        inputs: &AdapterInputs<'_>,
        _route_key: vike_model::accounts::account_keys::AccountRef,
    ) -> Option<Box<dyn vike_bridge_core::venue_link::VenueLinkProbe>> {
        match crate::gateway_watch::IbkrGateway::supervised(inputs.tier, inputs.settings) {
            Ok(gateway) => gateway.map(|g| Box::new(g) as _),
            Err(why) => {
                tracing::warn!("TRADE-LINK: the ibkr gateway is not supervised: {why}");
                None
            }
        }
    }
}

/// [`VenueAdapterIbkr::start`]'s body, with its NETWORK steps as parameters — the two reconcile
/// factories (socket and cpapi), the exec connect and the contract pre-fetch — so a test can reach the
/// connected branch, the backend's choice of reconcile client and the connect-failure demotion
/// without a Gateway. `start` passes the real four. **The order is one connection at a time, exec first**:
/// the exec connect, then the contract pre-fetch, then the reconcile client, each only after the previous one
/// ended (and `GatewayGate::dial` spaces them on the socket backend). One IBKR account admits effectively
/// one session and the gateway behaves badly under rapid or simultaneous reconnects (2026-10-17), so a
/// connect that fails or is refused by the link watchdog's rebuild schedule dials nothing else: no contract
/// pre-fetch, no reconcile client. (It was the legacy order, reconcile first, until then.)
///
/// **The reconcile client is the exec's own product** (decision 0140), on BOTH tiers: `socket`
/// (and `oauth`, which dials the socket today) builds `socket_reconcile`, `cpapi` builds `cpapi_reconcile`;
/// the other factory is never called, so a cpapi session is never opened beside a socket exec.
/// A `cpapi` LIVE tier's exec holds every order (module doc).
///
/// `connect` answers the client and the account its session trades (`crate::connect_execution_client`): an
/// account that stores no `ACCOUNT` takes the gateway's, which every later step reads off the config and the
/// outcome reports as the venue's `BookConfirmed` (module doc).
fn start_with<S, R, C, G>(
    req: AdapterRequest<'_>,
    socket_reconcile: S,
    cpapi_reconcile: R,
    connect: C,
    fetch_contract: G,
) -> AdapterOutcome
where
    S: FnOnce(&IbkrConfig, &str, &Arc<OrderSessions>) -> Option<Box<dyn ReconcileClient>>,
    R: FnOnce(&IbkrConfig, &str, &Arc<OrderSessions>) -> Option<Box<dyn ReconcileClient>>,
    C: FnOnce(
        &IbkrConfig,
        EventSender,
    ) -> Result<
        (Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>, String),
        IbkrError,
    >,
    G: FnOnce(&IbkrConfig, &str) -> Option<SymbolProperties>,
{
    // A LIVE account that does not arm is the one thing about the store that is said either way:
    // the reason the venue does not run, or the field a half-written live set lacks.
    let decision = VenueAdapterIbkr::decide(&req.inputs);
    VenueAdapterIbkr::say_what_the_live_tier_is(&req.inputs, &decision);
    VenueAdapterIbkr::say_a_refused_demo_address(&req.inputs, &decision);
    let (mut config, tier) = match decision.plan {
        VenueAdapterStartPlan::Paper(_) => return AdapterOutcome::paper(),
        VenueAdapterStartPlan::Demo(config) => (config, AccountTier::Demo),
        VenueAdapterStartPlan::Live(config) => (config, AccountTier::Live),
    };
    // `tier` is the plan's bound tier — `Demo` or `Live`, never `Paper`.
    let held = tier == AccountTier::Live && live_orders_held(&config);
    match connect(&config, req.events.clone()) {
        Ok((client, account)) => {
            // An account that stores no `ACCOUNT` trades the one the gateway's login named: the pre-fetch and
            // the reconcile client read it from here on, and the store learns it only as the venue's answer.
            let learned = config.account.is_empty().then(|| account.clone());
            config.account = account;
            // The order hold wraps the CONNECTED client, so the session (and the connect failure
            // below) is the same as an unheld start's; only the order doors refuse.
            let client: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> = if held {
                VenueAdapterIbkr::announce_held_live_start(&req.inputs, &config);
                Box::new(orders_held::held(
                    client,
                    req.events.clone(),
                    req.inputs.account.to_string(),
                ))
            } else {
                if tier == AccountTier::Live {
                    VenueAdapterIbkr::announce_live_start(&req.inputs, &config);
                } else {
                    tracing::warn!(
                        venue = VENUE.word(),
                        account = %req.inputs.account,
                        tier = AccountTier::Demo.as_str(),
                        backend = ?config.backend,
                        "ibkr: config present → LIVE exec client (real orders on the resolved Gateway account)"
                    );
                }
                client
            };
            // The contract's point value: one blocking best-effort `contractDetails` pre-fetch over a dedicated
            // throwaway socket connection. On failure — unreachable Gateway, unparseable symbol, empty reply, OR the
            // cpapi backend (the fetch is socket-only) — the default value stands. Its grid fields feed nothing.
            let contract = fetch_contract(&config, req.symbol);
            // Reconcile LAST, on its OWN dedicated connection, so a report fetch never contends the exec
            // transport: on the exec's IB Gateway under `reconcile_client_id` (socket), or its own HTTP agent
            // against the exec's CP Gateway (cpapi). Either way the SAME session the exec rides, so the
            // LIVE tier gets one too, a `cpapi` LIVE tier whose orders are held included. LAZY: with
            // reconciliation off nothing is dialled. A factory that cannot connect resolves `None`
            // (unwired, one `warn!`) and exec is unaffected.
            let sessions = req.inputs.order_sessions;
            let recon = reconcile_if_enabled(req.reconcile_enabled, || match config.backend {
                IbkrBackend::Socket | IbkrBackend::Oauth => {
                    socket_reconcile(&config, req.symbol, sessions)
                }
                IbkrBackend::Cpapi => cpapi_reconcile(&config, req.symbol, sessions),
            });
            AdapterOutcome {
                exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                    client,
                    bound_tier: tier,
                    // No grid of its own: the gatewayhub's start hands the engine the datahub's row.
                    grid: None,
                    // The contract's own multiplier (`resolve_multiplier`: the claim, or a unanimous
                    // reply, else `0.0`, which the fold reads as the inert `1.0`) — the deribit
                    // arm's shape, so an E-mini's PnL is booked at 50 per point.
                    contract_value: contract
                        .map(|c| vike_model::ContractValue::linear(c.multiplier())),
                    margin_mode: None,
                    leg_grids: Vec::new(),
                }),
                reconcile: recon,
                // Parked by the gatewayhub, folded by `vike-trader account confirm` (module doc).
                identity: learned.map(|book| BookConfirmed {
                    book,
                    evidence: "IB Gateway login's `managedAccounts`",
                    tier,
                }),
            }
        }
        Err(e) => {
            // The account does not arm. Nothing else was dialled: no contract pre-fetch and no reconcile
            // client for a session that never connected. A SOCKET connect or handshake that failed
            // (`IbkrError::Connect`: IB Gateway not running, its port refused, its link watchdog's spaced
            // schedule) is no refusal of the account: the host folds it into `ArmingBlock::VenueUnreachable`,
            // which the tradehub asks again until the gateway answers. Every other failure (a protocol or
            // configuration refusal) is `ArmingBlock::AdapterFailed` (decision 0156), which it does not.
            let unreachable = matches!(e, IbkrError::Connect(_));
            tracing::warn!(
                error = %e,
                unreachable,
                "ibkr: exec connect failed → the account is NOT RUNNING (decision 0156)"
            );
            if tier == AccountTier::Live {
                tracing::error!(
                    venue = VENUE.word(),
                    account = %req.inputs.account,
                    found_tier = AccountTier::Live.as_str(),
                    "ibkr: the LIVE gateway connect failed, so this ibkr account is NOT RUNNING \
                     (decision 0156). This start does not retry and does not log in: the gatewayhub \
                     rebuilds a lost session on its supervisor schedule (a gateway that lost its link \
                     to IBKR on the link watchdog's spaced one: about 60 s, then 2 and 5 min), and a \
                     gateway that stays down needs the operator (`vike-ibkr-gateway`)"
                );
            }
            if unreachable { AdapterOutcome::unreachable() } else { AdapterOutcome::paper() }
        }
    }
}

#[cfg(test)]
mod tests;
