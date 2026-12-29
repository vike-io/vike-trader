//! `server::control` — the CONTROL path's gating and acceptance: the server-edge limits
//! ([`ControlLimitsConfig`], [`ControlLimits`]), the ONE acceptance path every control surface
//! funnels through ([`accept_command`], with its [`ControlAcceptError`] and [`ControlAcceptReply`] verdicts) and
//! the lowering of a wire command into the core's real `Command` (`lower_command`).
//!
//! Split out of `server.rs` as a pure move; the module doc there carries the acceptance contract
//! (the gate ORDER, why a `Gone` closes the connection, why the rationale never reaches the core).
//! The routing gates `accept_command` consults are `super::refusal`'s.

use std::time::{Duration, Instant};
use vike_model::orders::client_id::OrderSessionsRead;

use vike_change_journal::ChangeActor;
use vike_core::{CommandRejected, CommandSink};
use vike_execution::{Command, MountSpec, ParamsUpdate, SymbolAdmission};
use vike_hub_protocol::refusal::HubRefusal;
use vike_model::accounts::account_keys::{AccountRef, AccountRefError};
use vike_model::{
    ContractValue, NotionalKind, OrderBracket, OrderIntent, OrderPeg, OrderPegAnchor, OrderRelease,
    OrderReleasePrice, OrderReleasePriceSide, OrderRequest, OrderType, StrategyParams, TimeInForce,
    attributes_refusal, display_refusal, lifetime_refusal, order_terms_refusal, price_source,
    stop_adjust_refusal,
};
use vike_tradehub_client::proto::Response;
use vike_tradehub_client::refusals::RefusalTradehub;
use vike_tradehub_client::wire::CommandWire;
use vike_utility::token_bucket::TokenBucket;

use super::post_only_door::post_only_cross_refusal;
use super::refusal::{
    account_refusal, awaiting_balance_refusal, bracket_refusal, check_bracket,
    lane_twin_closing_refusal, modify_price_refusal, not_running_refusal, one_account_addressed,
    open_order_named, order_account, order_client_id_reuse_refusal, release_symbol_refusal,
    release_venue_refusal, submit_side_refusal, venue_refusal,
};
use super::session_note;
use super::settings::SettingsShowSource;
use super::symbol_admission::{
    SymbolAdmitter, account_of,
    held_grid::{held_grid_refusal, modify_closes, order_closes, order_list_closes, rounding_note},
    lane_twin::{
        lane_addressed, live_twin_extra_symbol, live_twin_unsized_open,
        unconfirmed_leverage_refusal,
    },
    plan::{
        SymbolPlan, admission_refusal_while_not_active, outcome_name_resolved,
        plan_confirm_admission, plan_submit_symbol, with_confirmed_leverage,
    },
    price_wait::{await_price, own_first_mark},
    sizing::{foreign_contract_value, market_order_to_size, priced_for_sizing},
};
use super::unadmit::{UnadmitPlan, plan_unadmit};
use super::unlatch::{UnlatchPlan, plan_resume, plan_unlatch};
use crate::audit;
use crate::refusals::{RefusalTradehubCommand, RefusalTradehubLimit, RefusalTradehubMountVerb};

use self::lowering::{command_kind, lower_command, unknown_order_refusal};
use self::notes::{
    emulation_note, no_price_feed_refusal, nothing_to_flatten_note, runtime_mount_price_note,
};

pub(super) mod limits;
pub(super) mod lowering;
pub(super) mod notes;
mod notional;

/// The default command rate cap (commands/sec) when the rate knob is unset or unparseable.
pub(super) const DEFAULT_CONTROL_RATE: f64 = 20.0;

/// The server-edge control-limit KNOBS — the pure CONFIG half of [`ControlLimits`], owned by the
/// CALLER (audit F13): the daemon binary resolves both ONCE at startup (see `main.rs`'s
/// `resolve_control_limits`) and hands the result to [`super::serve`]. Fixed for the server's lifetime;
/// every accepted connection builds its own [`ControlLimits`] token bucket from it.
///
/// The two knobs come from DIFFERENT places, and deliberately so:
///
/// - `max_notional` is a **policy ceiling** — `policy.order_value_max`, via
///   `vike_config::Policy`. It has no environment layer at all.
///   ⚠ It was `VIKE_TRADEHUB_MAX_ORDER_NOTIONAL` until Phase 5 of the settings-unification design;
///   a ceiling that a shell export or a stale systemd unit can raise is not a ceiling, so the
///   variable was removed and a daemon that still finds it set refuses to start.
/// - `rate_per_sec` is the `config.tradehub_control_rate` row: it is a throughput knob, not a risk
///   ceiling — raising it cannot place a larger order — so it keeps the normal env layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlLimitsConfig {
    /// Per-order notional ceiling on Submit/Modify/Bracket (a bracket's every PRICED leg), the
    /// notional being `vike_model::ContractValue::order_notional`'s — `|qty| · |price| · |unit|` for a
    /// linear contract, `|qty| · |unit|` for an inverse one — see [`ControlLimits::vet`] for where the
    /// value comes from. `None` = no size cap (the core `RiskGate` is still the floor).
    pub max_notional: Option<f64>,
    /// Command rate cap, commands/sec (token bucket; the bucket caps at ~1s of rate).
    pub rate_per_sec: f64,
}

/// Server-side control-command limits — DEFENSE-IN-DEPTH beyond the scope key + the core `RiskGate`:
/// a per-order NOTIONAL ceiling and a command RATE limiter, enforced at the ONE edge every remote
/// command funnels through ([`accept_command`], which the TCP
/// [`vike_tradehub_client::proto::Request::Command`] arm calls for every control connection, the
/// Telegram channel's included). So even a stolen control device key — or any
/// non-GUI client — cannot place an arbitrarily large order or flood the core. Per-CONNECTION (control
/// connections are few; each gets its own bucket), built from
/// the ONE [`ControlLimitsConfig`] the binary resolved at startup and [`super::serve`] carries.
pub struct ControlLimits {
    /// Reject a Submit/Modify/Bracket whose notional (`ContractValue::order_notional` of the
    /// addressed engine's published value, the SAME function the core `RiskGate` calls) exceeds this —
    /// for a bracket, at any of its priced legs. `None` = no size cap.
    max_notional: Option<f64>,
    rate_per_sec: f64,
    bucket: TokenBucket,
    /// The price of each recent ALLOWED priced `Modify` this surface passed on, newest last, for
    /// [`RECENT_MODIFY_PRICE_TTL`]: the published snapshot is coalesced, so for a moment it still shows
    /// the price from BEFORE that modify. Bounded by [`RECENT_MODIFY_PRICE_CAP`].
    recent_modify_price: Vec<(String, f64, Instant)>,
    /// The wall clock the closed-market note reads (`crates/vike-tradehub/src/server/session_note.rs`): `vike_model::now_ms`, and a
    /// field only so a test can stand the door on a closed market (`Self::set_clock`).
    now_ms: fn() -> i64,
    /// The kept rows the closed-market note reads a symbol's class from: `crate::tradehub_cli::settings`'s
    /// `session_rows`, and a field only so a test can hand it a list (`Self::set_session_rows`).
    session_rows: fn() -> Vec<vike_model::Instrument>,
    /// The node's LATE-RETRY memory (decision 0270, D7; [`Self::with_boot_order_client_ids`]): EMPTY until handed one.
    boot_order_client_ids: std::sync::Arc<std::collections::HashSet<String>>,
    /// The session the core mints its own order client ids under ([`Self::with_order_client_id_session`]): EMPTY until
    /// handed one, and a surface never handed it refuses nothing on that ground.
    order_client_id_session: std::sync::Arc<str>,
    /// The core's order table ([`Self::with_order_sessions`]), the one the published rows' keys are said in: a
    /// command's TEXT id is looked up in it once (never added to it) and the rows compared by key. A new table until
    /// handed one (the process's test table under `vike-execution/test-support`), which holds no key a node's row names.
    order_sessions: std::sync::Arc<dyn OrderSessionsRead>,
    /// The node's identity block ([`Self::with_identity`]): which venues it dials a price feed for
    /// (`HubIdentityWire::prices_venue`). `None` until told: a surface never told refuses nothing on that ground.
    identity: Option<vike_tradehub_client::wire::HubIdentityWire>,
    /// The series the node's feeds were wired for at its start ([`Self::with_fed_series`]); read only on a paper-only
    /// node ([`Self::fed_series`]).
    fed_series: Vec<vike_model::SeriesKey>,
}

/// Why [`accept_command`] refused, and whether the SURFACE must close.
///
/// The three variants are exactly the three non-`Ack` outcomes the TCP arm has always produced;
/// splitting them out (instead of one `String`) is what preserves the "a `Gone` closes the
/// connection, a `Busy`/refusal does not" rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlAcceptError {
    /// Refused at the server edge — the rate limiter, the notional cap, or a command
    /// [`lower_command`] declines to lower (e.g. a submit with no pre-minted order-client-id). The
    /// surface stays open; the caller may send another command. The refusal FRAME: its id and its text
    /// (`crate::refusals`).
    Refused(HubRefusal),
    /// The core's ingest lane was FULL. Transient — retry.
    Busy,
    /// The core's ingest lane is CLOSED (the core is shutting down). Terminal for the surface.
    Gone,
}

impl ControlAcceptError {
    /// The refusal FRAME this outcome answers with, `{id, text}`: a busy core is
    /// `vike_tradehub_client::refusals::RefusalTradehub::Busy` (NOT NOW by its id; its text is
    /// `vike_tradehub_client::proto::BUSY_ERROR`, which an older client reads as NOT NOW), a closed core
    /// [`RefusalTradehubCommand::ShuttingDown`]. Their texts are the `Response::Error` bodies the TCP arm always sent.
    pub fn refusal(&self) -> HubRefusal {
        match self {
            ControlAcceptError::Refused(refusal) => refusal.clone(),
            ControlAcceptError::Busy => RefusalTradehub::Busy.into(),
            ControlAcceptError::Gone => RefusalTradehubCommand::ShuttingDown.into(),
        }
    }

    /// The operator-visible text: the [`Self::refusal`] frame's.
    pub fn message(&self) -> String {
        self.refusal().text
    }

    /// The reply the session writes: the refusal FRAME, which the session's `Response::older_form` turns back
    /// into the `Error` of [`Self::message`] for a client that reads no frame.
    pub fn reply(&self) -> Response {
        Response::Refused(self.refusal())
    }

    /// True when the surface must stop after reporting this (only [`ControlAcceptError::Gone`]).
    pub fn is_fatal(&self) -> bool {
        matches!(self, ControlAcceptError::Gone)
    }
}

impl std::fmt::Display for ControlAcceptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// What [`accept_command`] accepted — the reply-shaping half of its verdict. Almost every command
/// lowers into the core and echoes an order client id ([`vike_tradehub_client::proto::Response::Ack`]); the ONE exception is the REQ-7
/// settings write, which lands on DISK at the daemon edge (nothing enters the core, there is no
/// order client id) and whose caller instead needs `restart_required`
/// ([`vike_tradehub_client::proto::Response::SettingsWritten`]). An enum rather than a stringly convention so a surface cannot
/// accidentally ack a settings write as an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlAcceptReply {
    /// The command entered the core's single-writer lane; the order client id to echo (empty for the
    /// account-wide verbs, exactly as before), and the door's NOTES on it: plain-words sentences about a
    /// command that WAS sent (an order placed into a closed market, `crates/vike-tradehub/src/server/session_note.rs`'s `note_for`;
    /// a flatten whose engines show nothing to close, `nothing_to_flatten_note` below).
    /// Empty for every other command, and for one with nothing to say.
    OrderClientId {
        /// The minted/echoed order-client-id.
        order_client_id: String,
        /// What the door says about the command it sent; never a reason to refuse.
        notes: Vec<String>,
        /// The kind word of an order the node EMULATES (`emulation_note`), whose one sentence is among `notes`;
        /// `None` for every other command. `Response::Ack`'s `emulated`.
        emulated: Option<&'static str>,
    },
    /// A `SetSetting` landed on disk. `restart_required` is the restart-to-apply signal
    /// ([`SettingsShowSource::apply_set_setting`] decides it): `false` ONLY when the key is
    /// hot-safe ([`crate::hot_reload::classify`]) AND the daemon's summary tick confirmed the
    /// apply executed; `true` otherwise — the running node keeps its boot-time value.
    SettingsWritten {
        /// `true` ⇒ the running node keeps its boot-time value for this key until restarted.
        restart_required: bool,
    },
}

impl ControlAcceptReply {
    /// The echoed order client id alone, or the account-wide empty string for a settings write. ⚠ It drops the
    /// notes, so a surface that answers an operator reads [`Self::into_order_client_id_and_notes`].
    pub fn into_order_client_id(self) -> String {
        self.into_order_client_id_and_notes().0
    }

    /// The order client id and the door's notes (the empty string and none for a settings write).
    pub fn into_order_client_id_and_notes(self) -> (String, Vec<String>) {
        match self {
            ControlAcceptReply::OrderClientId { order_client_id, notes, .. } => {
                (order_client_id, notes)
            }
            ControlAcceptReply::SettingsWritten { .. } => (String::new(), Vec::new()),
        }
    }
}

/// **The ONE acceptance path.** Every remote control command — the TCP
/// [`vike_tradehub_client::proto::Request::Command`] arm's, the Telegram channel's (`vike-telegram`,
/// a client of that wire) included — funnels through here.
///
/// In order:
/// 1. [`ControlLimits::vet`] — consumes a rate token, then ([`submit_side_refusal`]) an order must be a buy or a
///    sell, then ([`one_account_addressed`], decision 0254) a
///    venue-scoped command that names no account must reach exactly one account, then the per-order notional
///    cap. Refusal short-circuits: NOTHING is lowered and nothing is audited.
///    Then [`venue_refusal`] — the ROUTING gate: a command naming a venue this node runs no engine
///    for is REFUSED rather than falling through to the primary engine. Inside this step, AFTER the
///    rate token (so mis-addressed frames cannot be flooded past the bucket) and before everything
///    below. Then [`account_refusal`] (the BOOK within that venue) and, for a bracket,
///    [`bracket_refusal`] (its values, and what the one engine it reaches can hold) and, for a plain
///    submit and a runtime mount, [`plan_submit_symbol`] (a symbol its engine does not trade: admitted first when the
///    venue's adapter signs on the order's own symbol, refused when it signs the mounted one) and,
///    right after that plan, a post-only limit order whose price would cross the best bid or ask the
///    node's price tap holds ([`post_only_cross_refusal`]; no top of book held, no refusal).
/// 2. [`audit::sanitize_reason`] — the rationale is remote free text landing in a structured JSON
///    log line, so it is stripped/capped HERE, once, for every surface.
/// 3. [`command_kind`] — read off the wire command BEFORE [`lower_command`] consumes it.
/// 4. [`lower_command`] — into the core's real `Command`/`OrderIntent`.
/// 5. `CommandSink::try_command` — the non-blocking single-writer lane.
/// 6. [`audit::record`] (the log line) — ONLY on acceptance. The durable record, with the actor's person and
///    device, is the session's ([`audit::journal_wire_command`] in the activity journal, for every accepted write).
///
/// **The ONE branch: `CommandWire::SetSetting` (REQ-7) replaces steps 4–6** — after the SAME rate
/// token and the SAME sanitizer, it lowers into the settings DATABASE instead of into the core
/// ([`SettingsShowSource::apply_set_setting`]: the loader-validated one-row write, no confirm
/// ceremony — 0086 point 7) and its audit record is [`audit::record_settings_write`], which carries
/// the old→new values. `settings` is that boot-threaded source — `None` (a server started without
/// one) refuses the verb; every other command ignores the parameter entirely.
///
/// The `reason` never reaches [`lower_command`], so it can never touch `OrderRequest`, the core
/// fold, the journal, or a venue. `peer` is the TCP peer, `None` when the socket cannot name it.
///
/// `actor` is the caller's authenticated identity, built once per connection by the session: the
/// peer, the scope, the key id and, when a device key signed, its person and device (decision
/// 0288). It is the ACTOR the change journal records for a settings write. `None` for a caller
/// that authenticated no key, which records the peer alone and NO key id, never an invented one.
///
/// `engines` is the venues this node runs an engine for
/// ([`crate::publish::PublisherHandle::engine_venues`]), against which the command's addressed
/// venue is checked by [`venue_refusal`] — step 1b, immediately after the rate token so a peer
/// cannot spam mis-addressed commands for free, and before ANYTHING is lowered, audited or sent.
/// An EMPTY slice means "this node cannot answer that question" and refuses nothing (see
/// [`venue_refusal`] for why that is a deadlock-avoidance rule rather than a soft default); a
/// caller with no engine roster at all passes `&[]` and is byte-identical to before this gate
/// existed.
///
/// `route_keys` is the ROUTING KEYS that same roster publishes, one per engine
/// ([`crate::publish::PublisherHandle::engine_route_keys`]), against which the named ACCOUNT of a
/// submit — or of a runtime MOUNT, the same verdict one plane up, or of a mass-cancel / flatten /
/// market exit that names one — is checked by
/// [`account_refusal`] — step 1c, immediately after the venue gate and for the case
/// that gate passes: the venue IS run and the account is not. It is a SECOND slice rather than a
/// wider first one because the two gates answer different questions and a refusal that widened
/// would change what an existing sentence means; [`account_refusal`]'s own doc argues it. Empty has
/// the identical UNKNOWN meaning `engines` has, and cannot disagree with it — both are projections
/// of one `portfolio.venues`, so they are empty together. ⚠ For every verb but a BRACKET: its gate
/// needs a POSITIVE answer ("the account it names runs", or, naming none, "this venue's one account
/// is the default one") that an empty roster cannot give, and it refuses there
/// (`crates/vike-tradehub/src/server/refusal.rs`'s `bracket_book_refusal` and `bracket_roster_unknown`).
///
/// `blocks` is the engine BLOCKS that same roster publishes
/// ([`crate::publish::PublisherHandle::engine_blocks`]), read by TWO gates. A bracket's, step
/// 1d ([`bracket_refusal`]), which must know what the one engine the account gate admitted it to
/// (the one it NAMES, or the venue's only default one) TRADES — a venue adapter places every order on its engine's own instrument, whatever the frame
/// names. And the notional ceiling of step 1, which reads the addressed engine's CONTRACT
/// MULTIPLIER for the instrument it sizes (`ControlLimits::vet`; an empty or unmatched roster
/// sizes at 1.0, as the ceiling did before it counted one). Every other verb ignores it. A surface
/// that passes `&[]` refuses every bracket rather than admitting one unchecked
/// ([`super::refusal::bracket_engine_refusal`]'s fail-closed arm).
///
/// `orders` is the order the command names, off the same published snapshot
/// ([`crate::publish::PublisherHandle::orders_named_by`]), read by THREE gates: step 1c', which refuses
/// a `Submit` whose order client id an order already carries (`order_client_id_reuse_refusal`; ANY status), the
/// notional ceiling of step 1, which sizes a `Modify` with the contract multiplier of the
/// instrument that (OPEN) order rests on (`ControlLimits::vet`; an order the snapshot does not
/// hold sizes at 1.0, as a `Modify` always did), and step 1d', which refuses the give-back of a symbol
/// with an order in it (`plan_unadmit`; every order of the symbol that has not ended, of any account: it
/// keeps the addressed account's by route key). Every other verb ignores it, and a surface that
/// passes `&[]` is byte-identical to the node before the edge could resolve one.
///
/// `recon` is the HELD reconcile divergence a `ReconcileConfirm` names, off the same published snapshot
/// ([`crate::publish::PublisherHandle::reconcile_alerts_named_by`]), read by TWO consumers: the audit
/// record, which names the divergence's account, kind and description beside the id
/// ([`audit::record_reconcile_confirm`]), and step 1e', which admits the symbol a row books when the
/// account's engine does not trade it ([`plan_confirm_admission`]) and refuses the confirm in words when
/// it cannot be admitted; an id the snapshot does not hold is still accepted and refused by the core. A `Cancel`
/// or a `Modify` gets every held `UnknownOrder` row, which the unknown-id refusal counts in its words
/// (`unknown_order_refusal`). Every other verb passes it empty and ignores it.
///
/// `mounts` is the published mount rows an `UnlatchMount` names ([`crate::publish::PublisherHandle::mounts_named_by`]:
/// every real mount row for that verb and EMPTY for every other command), read by ONE gate: step 1d'',
/// `super::unlatch::plan_unlatch` (decision 0239), which refuses a mount the node does not run, one that is not
/// latched and one that still holds a position, in words, before the `Ack`. It is advice: the core sees the
/// mount's live orders and armed conditionals too and refuses on them itself. EMPTY is "this node cannot judge"
/// and passes the frame on.
///
/// `facts` is where this surface looks up the FACTS of a symbol the addressed engine was not started
/// on (its grid and contract value), read by ONE gate: [`plan_submit_symbol`], step 1e, which
/// sends the engine a journaled `Command::AdmitSymbol` ahead of the order on the same lane
/// (decision 0173). `None` (a surface with no source) leaves that gate refusing a foreign symbol
/// by name, as the interim gate did; a symbol the engine already trades never asks for it.
///
/// `Ok` is the [`ControlAcceptReply`] verdict the surface shapes its reply from ([`ControlAcceptReply::OrderClientId`] ⇒
/// `Ack`, [`ControlAcceptReply::SettingsWritten`] ⇒ `SettingsWritten`).
#[expect(clippy::too_many_arguments)] // see `serve_with_link_policy`'s note — each engine roster is
// one more gate INPUT on a function whose parameter list is the whole acceptance surface, and each
// one is documented at its own name above.
pub fn accept_command(
    cmd: CommandWire,
    reason: Option<&str>,
    limits: &mut ControlLimits,
    sink: &CommandSink,
    settings: Option<&SettingsShowSource>,
    engines: &[String],
    route_keys: &[AccountRef],
    not_running: &[vike_execution::ArmingNotRunningView],
    blocks: &[vike_execution::VenueBlock],
    orders: &[vike_execution::OrderView],
    recon: &[vike_execution::ReconcileAlertView],
    mounts: &[vike_execution::MountView],
    facts: Option<&dyn SymbolAdmitter>,
    peer: Option<std::net::SocketAddr>,
    actor: Option<&ChangeActor>,
) -> Result<ControlAcceptReply, ControlAcceptError> {
    if let Some(refusal) = limits.vet_rate() {
        return Err(ControlAcceptError::Refused(refusal));
    }
    if let Some(refusal) = submit_side_refusal(&cmd) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // A node that dials no price feed (the paper-only arm) can fill no order: said, never rested silent.
    if let Some(refusal) = no_price_feed_refusal(&cmd, limits) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // A venue-scoped command that names no account reaches exactly one account or does not go (decision 0254).
    // Ahead of `lane_addressed`, which writes `DEFAULT` onto an account-less order and would hide the omission.
    let cmd = one_account_addressed(cmd, route_keys, not_running, blocks, facts)
        .map_err(ControlAcceptError::Refused)?;
    // A venue whose one account runs two engines (a lane twin is up) has the order put on the engine of
    // its lane before any gate reads the address ([`lane_addressed`]); every other command passes as it is.
    let mut cmd = lane_addressed(cmd, blocks, facts);
    // A Polymarket market NAME goes on its token id before any gate asks whether the order closes.
    outcome_name_resolved(&mut cmd, blocks, facts).map_err(ControlAcceptError::Refused)?;
    // The ceiling sizes a Submit with its engine's value for the symbol, and an engine lists no row for a
    // symbol it was never told about: its facts' value stands in (an inverse foreign symbol would
    // otherwise read as `qty · price`). Only asked when a ceiling is set. ⚠ An `Err` is the symbol door
    // REFUSING the symbol: there is no value to size it with, and the engine's default would count the
    // pair's own quote money against a ceiling in the account's (1,000 USDJPY "157000"), so the ceiling
    // is not applied here and the door's refusal is said at step 1e, in its place in the order of gates.
    let foreign =
        if limits.has_ceiling() { foreign_contract_value(&cmd, blocks, facts) } else { Ok(None) };
    if let Ok(value) = &foreign
        && let Some(refusal) = limits.vet_notional(&cmd, blocks, orders, *value)
    {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1a. AN ACCOUNT THAT DOES NOT RUN (decision 0156), FIRST among the routing gates so the
    // refusal names its REASON rather than the venue's or the account's bare absence — and so an
    // account-less order for a venue whose default account does not run is answered before the
    // `Ack` instead of by the core after it. `not_running_refusal`'s doc carries the classification.
    if let Some(refusal) = not_running_refusal(&cmd, not_running).or_else(|| {
        super::refusal::named_order_on_stopped_account_refusal(
            &cmd,
            orders,
            limits.order_sessions(),
            not_running,
        )
    }) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1a'. AN ACCOUNT STARTED IN THIS RUNNING NODE THAT HAS NOT YET BEEN GIVEN ITS VENUE BALANCE (decision
    // 0169): a MOUNT is held in words until the first reconcile pass lands the balance, because until then its
    // engine judges on the seed cash; an opening ORDER is the core's to refuse at dispatch (decision 0246's
    // verdict 3 as amended 2026-12-22). Right behind the not-running gate (the account runs, but is not yet
    // orderable) and ahead of everything that could cost a lookup or a lowering.
    if let Some(refusal) = awaiting_balance_refusal(&cmd, facts) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1a''. A LANE TWIN KEPT UP ONLY TO BE CLOSED (its row is gone, it still holds something): it takes no new
    // position. Reducing commands pass; `lane_twin_closing_refusal`'s doc carries the classification.
    if let Some(refusal) =
        lane_twin_closing_refusal(&cmd, orders, limits.order_sessions(), blocks, facts)
    {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1b. THE ROUTING GATE. Deliberately here — after the rate token (so a peer cannot flood
    // mis-addressed frames past the bucket) and before the sanitizer, the lowering, the core and
    // the audit record: a command that names a book this node does not have is not a command this
    // node may reinterpret, so nothing downstream should ever see it. A refusal is audited nowhere,
    // which is this daemon's uniform rule for every refused command (see the `SetSetting` arm's
    // declared note below).
    if let Some(refusal) = venue_refusal(&cmd, engines) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1c. THE ACCOUNT GATE, immediately after the venue one and deliberately in that order: a venue
    // this node does not run is refused in the VENUE's words above, so what reaches here is the
    // narrower fault — the exchange is mounted and the named BOOK is not. Before this the node
    // Acked such a frame and the core refused it out of band, so the client printed `accepted` over
    // an order that never existed; the whole of the change is that the node answers first. Same
    // audit rule as every refusal on this path: none.
    if let Some(refusal) = account_refusal(&cmd, route_keys) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1c'. A SUBMIT WHOSE ORDER CLIENT ID AN ORDER ALREADY CARRIES, said in words before the Ack. Past this
    // door the core registers the new order over the old one and the gatewayhub does not send an order client id it has
    // seen, so the command would be Acked and then die silently. `order_client_id_reuse_refusal`'s doc has the case, and
    // the second: an id (a list leg's, a combo's, a bracket stem's legs') used before this node's last restart.
    if let Some(refusal) = order_client_id_reuse_refusal(
        &cmd,
        orders,
        limits.order_sessions(),
        limits.boot_order_client_ids(),
    ) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // ...and a cancel or modify by an id two accounts' orders carry names neither (`order_on_several_accounts_refusal`),
    // and an id of the core's own id space is the core's to mint (`minted_space_refusal`).
    if let Some(refusal) =
        super::refusal::order_on_several_accounts_refusal(&cmd, orders, limits.order_sessions())
            .or_else(|| {
                super::refusal::minted_space_refusal(&cmd, limits.order_client_id_session())
            })
    {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1c'. A modify's TRIGGER on an order that has none, or any price on a trailing order, would move nothing
    // behind an `Ack` (`modify_price_refusal`); the preview says it in the same place (`preview.rs`'s `door_refusal`).
    if let Some(refusal) = modify_price_refusal(&cmd, orders, limits.order_sessions()) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // ...and a cancel or modify of an id the core's table never held, said here in the core's words instead of a
    // ring line after the `Ack`, and looked up rather than parsed (`unknown_order_refusal`).
    if let Some(refusal) = unknown_order_refusal(
        &cmd,
        &vike_order_sessions::OrderSessions::of_face(sink.order_sessions()),
        recon,
    ) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1c''. A release's price condition on a symbol the order's engine does not trade would hold the order
    // forever behind an `Ack` (`release_symbol_refusal`); the preview says it in the same place.
    if let Some(refusal) = release_symbol_refusal(&cmd, blocks) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // ...and one read on ANOTHER venue (decision 0267's 2.13), off an engine of that venue: none trades the symbol and
    // it is refused (`release_venue_refusal`); the engine that does is asked for the price below, once the order lowers.
    let price_venue = release_venue_refusal(&cmd, blocks).map_err(ControlAcceptError::Refused)?;
    // 1d. THE BRACKET'S OWN VERDICT, immediately after the account gate has established which ONE
    // engine a bracket reaches: its values, then what that engine can hold (does it trade the
    // bracket's symbol, and is its own lane one that can hold a stop-loss). It is the SAME call
    // `preview.rs`'s `preview_verdict` makes, rather than a second composition of the same checks, so a
    // Preview and a Command cannot answer one frame differently. `lower_command`
    // checks the values again for a caller that lowers a frame without this gate; the engine half
    // it cannot check, because it holds no roster. Same audit rule as every refusal here: none.
    if let Some(refusal) = bracket_refusal(&cmd, blocks) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1d. ...and an ORDER LIST's, by the same shape: its values, then what its one engine can hold. The SAME call the
    // Preview makes (`preview.rs`'s `door_refusal`).
    if let Some(refusal) = super::order_list::order_list_refusal(&cmd, blocks) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1d. ...and a COMBO's values, the same call the Preview makes (`combo_refusal`'s doc says why it reads no engine).
    if let Some(refusal) = super::refusal::combo_refusal(&cmd) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // 1d'. THE GIVE-BACK OF AN ADMITTED SYMBOL (decision 0205), judged against the same published block: the symbol
    // must be one the engine admitted, and the engine must be flat in it with no live order. The statement carries
    // the block's spelling of the symbol (`plan_unadmit`'s doc); it is advice, the engine is the authority.
    match plan_unadmit(&cmd, blocks, orders, limits.order_sessions()) {
        UnadmitPlan::Pass => {}
        UnadmitPlan::Refuse(why) => return Err(ControlAcceptError::Refused(why)),
        UnadmitPlan::Release { symbol: engine_spelling, .. } => {
            if let CommandWire::UnadmitSymbol { symbol, .. } = &mut cmd {
                *symbol = engine_spelling;
            }
        }
    }
    // 1d''. THE UN-LATCH OF A MOUNT'S BUDGET (decision 0239), judged against the published mount rows: the mount must
    // be one the node runs, latched, and flat. The command carries the published spelling of its id; it is advice,
    // the core is the authority (it also sees the mount's live orders and armed conditionals).
    match plan_unlatch(&cmd, mounts) {
        UnlatchPlan::Pass => {}
        UnlatchPlan::Refuse(why) => return Err(ControlAcceptError::Refused(why)),
        UnlatchPlan::Send { mount_id: published } => {
            if let CommandWire::UnlatchMount { mount_id } = &mut cmd {
                *mount_id = published;
            }
        }
    }
    // 1d'''. THE RESUME OF A STOPPED MOUNT (decision 0305), the same way: one the node runs, stopped by its policy.
    match plan_resume(&cmd, mounts) {
        UnlatchPlan::Pass => {}
        UnlatchPlan::Refuse(why) => return Err(ControlAcceptError::Refused(why)),
        UnlatchPlan::Send { mount_id: published } => {
            if let CommandWire::ResumeMount { mount_id } = &mut cmd {
                *mount_id = published;
            }
        }
    }
    // 1e. A PLAIN SUBMIT's symbol, against the same engine block: the plain-order twin of 1d. A
    // symbol the venue's adapter can sign comes back canonical (the venue's spelling) with its
    // admission; the admission is sent below, ahead of the order.
    //
    // The order is lowered ONCE here first, only to learn whether it can be: the plan below may open a
    // price subscription, and an order that cannot be lowered (an empty order client id, an unknown
    // order type) must not have cost one.
    if matches!(cmd, CommandWire::Submit(_)) {
        lower_command(
            cmd.clone(),
            &vike_order_sessions::OrderSessions::of_face(sink.order_sessions()),
        )
        .map_err(ControlAcceptError::Refused)?;
    }
    // 1c''' (here, once the order lowers: a frame that cannot be lowered must not have cost a price lane). The
    // price venue's engine is asked ONCE, committing: it opens the price lane, as an admission's first
    // committing ask does, and an `Err` is "no price can come", refused in its own words before the `Ack`. With no
    // facts source no price can come either. The pump goes back to the idle reaper when this acceptance ends, refused
    // or not: the lane keeper holds it from the first published HELD list on (`crate::readmit::release_price_holds`).
    let mut _price_venue_guard = None;
    if let Some(engine) = price_venue {
        let Some(source) = facts else {
            return Err(ControlAcceptError::Refused(
                RefusalTradehubCommand::ReleaseNoPriceSource {
                    symbol: engine.symbol,
                    venue: engine.venue,
                }
                .into(),
            ));
        };
        let asked = source.price(engine.route_key, &engine.symbol, true);
        _price_venue_guard =
            Some(PriceGuard { source, route_key: engine.route_key, symbol: engine.symbol });
        if let Err(why) = asked {
            return Err(ControlAcceptError::Refused(
                RefusalTradehubCommand::FieldRefused { verb: "submit", field: "release", why }
                    .into(),
            ));
        }
    }
    // The symbol the ceiling could not size (step 1) is refused now, with the door's words: the committing
    // plan below is asked again and a facts source that changed its answer meanwhile must not let an
    // unsized order through.
    let foreign = match foreign {
        Ok(value) => value,
        Err(why) => return Err(ControlAcceptError::Refused(why)),
    };
    let mut admit = None;
    // What an order held for its own symbol's first price leaves the engine (`own_first_mark`).
    let mut own_mark = None;
    // Whatever the plan opened is given back on EVERY way out that does not admit the symbol.
    let mut _price_guard = None;
    let mut waited_price = None;
    // A paper order whose venue's market is closed (a paper account follows its venue's clock), the same call the
    // Preview makes.
    if let Some(refusal) =
        super::symbol_admission::paper::paper_market_closed_refusal(&cmd, blocks, limits.now_ms())
    {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // A paper order no bar series can fill, on a node with no source to ask (the paper-only arm): judged from the
    // published mounts and the series its feeds were wired for, the same call the Preview makes.
    if let Some(refusal) = super::symbol_admission::paper::paper_unmounted_refusal(
        &cmd,
        blocks,
        facts,
        mounts,
        limits.fed_series(),
    ) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    match plan_submit_symbol(&cmd, blocks, facts, true) {
        SymbolPlan::Pass => {}
        SymbolPlan::Refuse(refusal) => return Err(ControlAcceptError::Refused(refusal)),
        SymbolPlan::Place { symbol, admit: mut admission, wait } => {
            // A mount places no order now, so it is held for no price: the lane its admission opens marks the symbol
            // before its strategy's first order.
            let wait = wait.filter(|_| !matches!(cmd, CommandWire::MountStrategy { .. }));
            if let (Some(source), Some(a)) = (facts, admission.as_deref()) {
                _price_guard =
                    Some(PriceGuard { source, route_key: a.route_key, symbol: a.symbol.clone() });
            }
            // An opening order on a symbol with no price yet is held for one (bounded), BEFORE
            // anything is sent: a refusal here leaves the engine as it was. The price it waited
            // for becomes the engine's first mark for the symbol.
            if let (Some(wait), Some(source)) = (&wait, facts) {
                let held = std::time::Instant::now();
                let px = await_price(source, wait, &symbol).map_err(|why| {
                    // ⚠ The reply may go to a client that has stopped listening: a client whose
                    // `config.node_ack_wait_ms` row is shorter than this hold (`PRICE_WAIT`) hangs up
                    // INSIDE it (the default outlasts it now; it used to be 2 s against 4 s), and
                    // a refusal is audited nowhere. v0.1.81's IG drill left no row, no audit line and no
                    // log line; this line is the one place that refusal can still be read.
                    let order_client_id = match &cmd {
                        CommandWire::Submit(req) => req.order_client_id.as_str(),
                        _ => "",
                    };
                    tracing::warn!(
                        order_client_id,
                        route_key = %wait.route_key,
                        venue = %wait.route_key.venue,
                        %symbol,
                        held_ms = u64::try_from(held.elapsed().as_millis()).unwrap_or(u64::MAX),
                        "vike-tradehub control: an order was held for a price and REFUSED at the door \
                         (its client may have stopped listening before this reply): {why}"
                    );
                    ControlAcceptError::Refused(why)
                })?;
                waited_price = Some(px);
                // ...and the time it was made, which the engine's first mark keeps.
                let made = source.price_made_ms(wait.route_key.venue, &symbol, px);
                // A symbol the engine already trades (a restored one) has no admission riding this order:
                // the cached facts carry the price instead, so its first mark does not race the tick.
                // The engine's own symbol takes the mark alone.
                if admission.is_none() {
                    own_mark = own_first_mark(wait, &symbol, px, made, blocks, facts);
                    if own_mark.is_none() {
                        admission = source.admission(wait.route_key, &symbol).ok().map(Box::new);
                    }
                }
                if let Some(a) = admission.as_mut() {
                    a.initial_mark = Some(px);
                    a.initial_mark_ms = made;
                }
            }
            // A priceless opening order on a LIVE lane twin's own symbol is sized HERE, at the price the door
            // holds, so `policy.order_value_max` binds whatever mark the twin engine has
            // ([`live_twin_unsized_open`]'s doc has the argument). Nothing to size it with is a refusal.
            //
            // A BRACKET with a MARKET entry is the same hole one verb over: its legs are sized by their
            // priced exits alone, which a client sets far under the entry's worth, so its ENTRY is sized
            // here at the same price ([`priced_for_sizing`] gives it that price as its entry price).
            if limits.has_ceiling()
                && let Some((route_key, own)) = live_twin_unsized_open(&cmd, blocks, facts)
                && cmd.addressed_venue().is_some()
            {
                let (verb, what) = match cmd {
                    CommandWire::Bracket(_) => ("bracket", "bracket"),
                    CommandWire::OrderList(_) => ("order list", "order list"),
                    _ => ("submit", "order"),
                };
                let px = waited_price.or_else(|| {
                    facts.and_then(|source| source.price(route_key, &own, false).ok().flatten())
                });
                let Some(px) = px.filter(|p| p.is_finite() && *p > 0.0) else {
                    return Err(ControlAcceptError::Refused(
                        RefusalTradehubLimit::LaneTwinUnpriced { verb, route_key, own, what }
                            .into(),
                    ));
                };
                if let Some(sized) = priced_for_sizing(&cmd, px)
                    && let Some(refusal) = limits.vet_notional(&sized, blocks, orders, None)
                {
                    return Err(ControlAcceptError::Refused(refusal));
                }
            }
            if let CommandWire::Submit(req) = &mut cmd {
                req.symbol = symbol;
            }
            admit = admission;
        }
    }
    // 1e'. A RECON CONFIRM whose held row books a symbol the account's engine does not trade (a polymarket wallet
    // token, 2026-11-10) has the symbol admitted first, planned as the opening order of the row's size would be: a
    // LOOK, nothing committed to the gatewayhub, so nothing is written at the venue. A refusal sends nothing.
    let reconcile_admit = match &cmd {
        CommandWire::ReconcileConfirm { id } => match recon.iter().find(|r| r.id == *id) {
            Some(row) => {
                plan_confirm_admission(row, blocks, facts).map_err(ControlAcceptError::Refused)?
            }
            None => None,
        },
        _ => None,
    };
    // 1f. A MARKET order against the ceiling, at the price this node holds: after the plan, so the symbol is the
    // canonical spelling the price is kept under and a first price the plan held the order for counts.
    if let Some(refusal) = limits.market_reason(&cmd, blocks, orders, foreign, facts, waited_price)
    {
        return Err(ControlAcceptError::Refused(refusal));
    }
    let audit_reason = audit::sanitize_reason(reason);
    let kind = command_kind(&cmd);
    if let CommandWire::SetSetting { file: _, key, value, confirm: _ } = cmd {
        // The REQ-7 settings write: same gate order as every command (the rate token above, the
        // sanitizer above), then the DATABASE write instead of the core one. NOTE the notional cap
        // is n/a by `notional_reason`'s own vetting decision at its arm. `file` and `confirm` are
        // not consulted (0086 point 6/7 — see `apply_set_setting`'s own doc): a row is named by
        // its `key`. They may arrive absent since step 1 of their retirement (`#[serde(default)]`
        // on the wire type) and are deleted from the wire in step 2.
        let src = settings.ok_or_else(|| {
            ControlAcceptError::Refused(RefusalTradehubCommand::SettingsWriteUnavailable.into())
        })?;
        // ⚠ **DECLARED: a REFUSED settings write appends NO change-journal row on this surface**,
        // and the `?` below is the whole mechanism — it returns before
        // [`audit::record_settings_write`] is reached, so a refusal of any kind (an unknown key, a
        // loader validation, a `Busy`/`ArmingRosterEmpty`/`Rejected` from the row writer) is
        // answered on the wire and recorded nowhere durable. That is the UNDER-recording direction,
        // on the surface whose whole reason for journalling is attribution, and it is kept
        // deliberately for now: it is this DAEMON's uniform rule, not a SetSetting quirk —
        // `audit::record` fires only after `CommandSink::try_command` succeeds, so no refused
        // control command of any verb has ever been journalled, and recording refusals for one verb
        // alone would make the daemon's own trail inconsistent with itself.
        //
        // The LOCAL surfaces answer the other way and say so at their own sites:
        // `crates/vike-trader/src/cmd/settings_write.rs`'s module doc (decision 2) and
        // `crates/vike-app-core/src/ui/tool_views/venues.rs`'s `apply_arming` both append a refusal
        // row. The asymmetry is now declared on both sides rather than on one.
        let (write, restart_required) =
            src.apply_set_setting(&key, &value).map_err(ControlAcceptError::Refused)?;
        // The record goes BOTH to the tracing line (console/journald) and to the durable change
        // journal — see `audit`'s module doc for why the log line alone was measured not to survive
        // on a real deployment. The journal is derived from the same boot-resolved settings
        // directory this write just landed in, so the ledger and the file it describes can never
        // resolve to two different projects.
        let journal = src.change_journal();
        audit::record_settings_write(audit::SettingsWriteAudit {
            peer,
            actor: audit::wire_actor(peer, actor),
            journal: journal.as_ref(),
            now_ms: vike_model::now_ms(),
            write: &write,
            reason: audit_reason.as_deref(),
            // The restart-to-apply bit the peer is about to be told, recorded so the journal
            // answers "was that ceiling actually ARMED" rather than only "was it written".
            outcome: if restart_required {
                vike_change_journal::ChangeOutcome::AppliedPendingRestart
            } else {
                vike_change_journal::ChangeOutcome::Applied
            },
        });
        return Ok(ControlAcceptReply::SettingsWritten { restart_required });
    }
    // **A node that is not ACTIVE changes nothing on the exchange** (review r2, item 9). Admitting a symbol
    // commits to the gatewayhub, which on a venue that posts a leverage (bybit, okx, binance) makes the exchange
    // hold the account's figure for the symbol: a WRITE on the venue account that neither the HALT sentinel nor the
    // kill switch used to stop, and that nothing undoes. So while the addressed engine is `Halted` (no new
    // orders) or `Reducing` (the daemon cannot tell here whether the write would RAISE the leverage, so any
    // might), an OPENING order whose admission would commit is refused before anything is sent; a reducing order
    // is let through WITHOUT the admission (the engine already trades the symbol), so a close is never held up.
    let not_active = admit.as_deref().and_then(|a| admission_refusal_while_not_active(a, blocks));
    if let Some(refusal) = not_active {
        if matches!(&cmd, CommandWire::Submit(req) if order_closes(req, blocks)) {
            admit = None;
        } else {
            return Err(ControlAcceptError::Refused(refusal));
        }
    }
    // **A POST-ONLY LIMIT ORDER THAT WOULD CROSS THE BOOK THIS NODE HOLDS IS REFUSED BY NAME** (decision 0242, item
    // 8), with its price and the best bid or ask it meets, before anything is sent: a venue that accepts such an
    // order and cancels it (bybit, okx) used to leave a plain `CANCELED`. After the symbol plan on purpose: the
    // order's symbol is now the canonical spelling the price tap is keyed by, and a symbol the door just
    // subscribed has had its hold for a first price. No quote the tap holds, or only a mid, answers `None`.
    if let Some(refusal) = post_only_cross_refusal(&cmd, None, blocks, facts) {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // An opening order the venue's grid refuses, on a symbol the engine already trades, judged from the grid this
    // node holds: said by name here instead of a denial the engine could only state after the Ack.
    if let Some(refusal) =
        held_grid_refusal(&cmd, None, orders, limits.order_sessions(), blocks, facts)
    {
        return Err(ControlAcceptError::Refused(refusal));
    }
    // Read before the command is lowered (moved): whether it is an OPENING order, for the live twin's rule below.
    // A bracket always opens (its entry does), so it is held to the same rule on an admitted symbol.
    let opens = match &cmd {
        CommandWire::Submit(req) => !order_closes(req, blocks),
        CommandWire::Bracket(_) => true,
        CommandWire::OrderList(l) => super::order_list::order_list_opens(l),
        _ => false,
    };
    // **The closed-market NOTE** (decision 0236): an order whose market is closed now is still sent, and the
    // answer says so. Read off the command as it will go (its symbol is the door's canonical spelling by
    // now), after every refusal above has passed, and said once the lane takes it, below. Never a refusal.
    let mut notes: Vec<String> =
        session_note::closed_market_note(&cmd, (limits.now_ms)(), limits.session_rows)
            .into_iter()
            .chain(rounding_note(&cmd, None, orders, limits.order_sessions(), blocks, facts))
            .collect();
    notes.extend(nothing_to_flatten_note(&cmd, blocks, route_keys));
    notes.extend(runtime_mount_price_note(&cmd, limits));
    let (lowered, order_client_id) =
        lower_command(cmd, &vike_order_sessions::OrderSessions::of_face(sink.order_sessions()))
            .map_err(ControlAcceptError::Refused)?;
    // ...and the EMULATED note (decision 0275), read off the order as it will reach the core.
    let emulated = emulation_note(&lowered, blocks).map(|(word, note)| {
        notes.push(note);
        word
    });
    if let Some(mark) = own_mark
        && let Err(rejected) = sink.try_command(Command::AdmitSymbol(Box::new(mark)))
    {
        return Err(match rejected {
            CommandRejected::Busy => ControlAcceptError::Busy,
            CommandRejected::Gone => ControlAcceptError::Gone,
        });
    }
    // The admission rides the lane the order is about to ride, so the fold applies it first. A
    // `Busy` on the order after it went is a retry that sends it again, and the command is
    // idempotent (it refreshes the grid); lowering ran first, so a refused frame admits nothing.
    if let Some(admission) = admit {
        tracing::info!(
            route_key = %admission.route_key,
            symbol = %admission.symbol,
            "admitting a symbol into the account's engine on demand (decision 0173)"
        );
        let (route_key, symbol) = (admission.route_key, admission.symbol.clone());
        // What the source's commit can restate (below) is built from this copy; a surface with no source
        // keeps no copy.
        let first = facts.map(|_| admission.clone());
        match sink.try_command(Command::AdmitSymbol(admission)) {
            Ok(()) => {
                if let Some(source) = facts {
                    source.admitted(route_key, &symbol);
                }
            }
            Err(rejected) => {
                return Err(match rejected {
                    CommandRejected::Busy => ControlAcceptError::Busy,
                    CommandRejected::Gone => ControlAcceptError::Gone,
                });
            }
        }
        // **The symbol's own margin rate** (decision 0182's per-symbol twin). `admitted` just committed the
        // admission to the daemon, which on a venue that posts a leverage made the venue hold the
        // account's figure for the symbol and read it back; a figure that came back is restated as a
        // SECOND `AdmitSymbol` (a refresh: the engine writes the symbol's `initial_margin_by_symbol` row), on the lane
        // the order is about to ride, so the order is judged at the leverage the venue holds. Nothing
        // confirmed, nothing sent: the symbol stays at the engine's own rate, as before.
        if let (Some(source), Some(first)) = (facts, first.as_deref())
            && let Some(second) = with_confirmed_leverage(source, first)
        {
            tracing::info!(
                %route_key, %symbol, initial_margin_requirement = ?second.initial_margin_requirement,
                "restating the admission with the symbol's own margin rate (the venue holds the \
                 account's leverage for it)"
            );
            if let Err(rejected) = sink.try_command(Command::AdmitSymbol(Box::new(second))) {
                return Err(match rejected {
                    CommandRejected::Busy => ControlAcceptError::Busy,
                    CommandRejected::Gone => ControlAcceptError::Gone,
                });
            }
        }
        // **A LIVE lane twin's extra symbol must be at the leverage the exchange was SEEN holding** (review r2,
        // finding 6): the commit above made the exchange hold the account's figure for the symbol and read it
        // back. Nothing confirmed is a refusal of the OPENING order on real money, where a demo twin trades the
        // symbol at the engine's own rate (the exchange keeping whatever it held for it). The symbol stays
        // admitted; the next order asks the exchange again ([`live_twin_extra_symbol`]).
        if let Some(source) = facts
            && opens
            && let Some(engine) = blocks.iter().find(|b| b.route_key == route_key)
            && live_twin_extra_symbol(route_key, engine, facts, &symbol)
            && source.confirmed_leverage(route_key, &symbol).is_none()
        {
            return Err(ControlAcceptError::Refused(unconfirmed_leverage_refusal(
                route_key, &symbol,
            )));
        }
    }
    // The confirm's admission (1e') rides the confirm's own lane, so the fold admits the symbol before it confirms.
    // It is the engine's alone: `SymbolAdmitter::admitted` is NOT called, so the gatewayhub is told nothing.
    if let Some(admission) = reconcile_admit {
        tracing::info!(
            route_key = %admission.route_key,
            symbol = %admission.symbol,
            "admitting a symbol into the account's engine for a reconcile confirm (nothing told to \
             the gatewayhub, nothing written at the venue)"
        );
        if let Err(rejected) = sink.try_command(Command::AdmitSymbol(admission)) {
            return Err(match rejected {
                CommandRejected::Busy => ControlAcceptError::Busy,
                CommandRejected::Gone => ControlAcceptError::Gone,
            });
        }
    }
    let confirmed = if let Command::ConfirmReconcile(id) = &lowered { Some(*id) } else { None };
    // The held row a `reconcile cancel` names, for the same audit reason: the generic line would not say
    // WHICH order was sent a cancel.
    let reconcile_cancelled =
        if let Command::CancelReconcileOrder(id) = &lowered { Some(*id) } else { None };
    // The venue (and the override) the line must carry: `audit::record` names neither, and a resume
    // of ONE venue is not an account-wide `set_trading_state`.
    let resumed = if let Command::ResumeVenue { venue, force } = &lowered {
        Some((*venue, *force))
    } else {
        None
    };
    // The account (and the state) the line must carry: the generic line would read as the node-wide
    // `set_trading_state` it is not.
    let account_set = if let Command::SetAccountTradingState { route_key, state } = &lowered {
        Some((*route_key, *state))
    } else {
        None
    };
    // The book and the symbol a give-back names (decision 0205), for the audit line and for the facts source: the
    // generic line would not say which slot was freed.
    let given_back = match &lowered {
        Command::AdmitSymbol(a) if a.release => Some((a.route_key, a.symbol.clone())),
        _ => None,
    };
    // The mount an un-latch names (decision 0239), for the audit line: the generic one would not say which mount.
    let unlatched =
        if let Command::UnlatchMount { mount_id } = &lowered { Some(*mount_id) } else { None };
    match sink.try_command(lowered) {
        Ok(()) => {
            if let Some(mount_id) = &unlatched {
                audit::record_unlatch_mount(peer, mount_id.name(), audit_reason.as_deref());
            } else if let Some((route_key, symbol)) = &given_back {
                audit::record_unadmit_symbol(peer, *route_key, symbol, audit_reason.as_deref());
                // The source now WATCHES for the engine to let go of the symbol, and forgets what it kept
                // for it when it has (`TradeLeaseRegistry::settle_releases`).
                if let Some(source) = facts {
                    source.release_requested(*route_key, symbol);
                }
            } else {
                match (confirmed, &resumed) {
                    (Some(id), _) => audit::record_reconcile_confirm(
                        peer,
                        id,
                        recon.iter().find(|a| a.id == id),
                        audit_reason.as_deref(),
                    ),
                    (None, Some((venue, force))) => audit::record_resume_venue(
                        peer,
                        venue.word(),
                        *force,
                        audit_reason.as_deref(),
                    ),
                    (None, None) => match (&account_set, reconcile_cancelled) {
                        (Some((route_key, state)), _) => audit::record_set_account_state(
                            peer,
                            *route_key,
                            *state,
                            audit_reason.as_deref(),
                        ),
                        (None, Some(id)) => audit::record_reconcile_cancel(
                            peer,
                            id,
                            recon.iter().find(|a| a.id == id),
                            audit_reason.as_deref(),
                        ),
                        (None, None) => {
                            audit::record(peer, kind, &order_client_id, audit_reason.as_deref())
                        }
                    },
                }
            }
            // The DURABLE record of who sent it (decision 0288 item 5) is the session's, for every accepted write of
            // the command table (`serve_session`'s activity record); the log line above is its console copy.
            // The log carries every note too, for whoever reads the node and not the answer.
            for note in &notes {
                tracing::info!(%order_client_id, "control door note: {note}");
            }
            Ok(ControlAcceptReply::OrderClientId { order_client_id, notes, emulated })
        }
        Err(CommandRejected::Busy) => Err(ControlAcceptError::Busy),
        Err(CommandRejected::Gone) => Err(ControlAcceptError::Gone),
    }
}

/// What the door's plan opened for a symbol it was about to admit, given back when the acceptance
/// ends without admitting it (a refusal, a `Busy` lane, any `?`): the source drops the price entry
/// it counted. A no-op for a symbol that WAS admitted meanwhile (the source checks), so it is
/// simply left armed to the end of the function.
struct PriceGuard<'a> {
    source: &'a dyn SymbolAdmitter,
    route_key: AccountRef,
    symbol: String,
}

impl Drop for PriceGuard<'_> {
    fn drop(&mut self) {
        self.source.release(self.route_key, &self.symbol);
    }
}
