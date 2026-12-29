//! The producer-side ingest lanes — the types venue adapters hold (fire-and-forget senders +
//! payloads). The consumer (the single-writer core thread) lives in vike-core; this split is
//! why bridges depend on vike-execution but never on vike-core. A `#[doc(hidden)]` `pub` item here is
//! pub for vike-core (the lane consumer), not venue API.
//!
//! **A journaled payload is a persisted schema.** A field added later is `#[serde(default)]` so an
//! old journal still replays, and an optional one also `skip_serializing_if` so a payload that does
//! not use it keeps its pre-field bytes. A NEW variant replays old journals unchanged, but a
//! journal containing it needs the new binary.
//!
//! **The SENDERS are the crate's `runtime` feature** (default ON): [`MarketSender`], [`BarSender`],
//! [`TickSender`], [`EventSender`], the conflation state behind `MarketSender`, [`event_channel`] and
//! [`market_data_channel`] hold a `tokio` channel end. Every payload here is unconditional, so a
//! crate that reads the journaled ones and sends nothing (`vike-journal`) links no async runtime.
//!
//! **A closed bar carries its series NUMBER beside it** ([`BarUpdate::lane`], a [`SeriesLaneNo`]): each core's bar
//! lane hands out one number per series key ([`SeriesLanes`], shared by every clone of its [`BarSender`] and by the
//! core's handle), a producer asks it once per series ([`BarSender::series_no`]) and stamps every bar of the series
//! with it, so the core finds the series by index instead of hashing the key per bar. In memory only
//! (`#[serde(skip)]`): a bar read back from any wire or journal carries [`SeriesLaneNo::NONE`] and folds by its key, as
//! does a bar whose producer asks no number. `vike_marketdata::Bar` (SDK boundary) carries nothing new.
//!
//! **A quote, a trade and a book carry their pair's NUMBER the same way** ([`QuoteUpdate::lane`], a [`TickLaneNo`]):
//! each core's tick lane hands out one number per `(venue, symbol)` ([`TickLanes`], shared by every clone of its
//! [`TickSender`] and by the core), a producer asks it once per pair ([`TickSender::pair_no`]) and stamps every tick
//! of the pair with it. The core files its tick row of a pair AT that number (`vike_core`'s `CoreThread::tick_row`), so
//! a tick of an interleaved several-symbol stream reads its row by index instead of hashing its names. In memory
//! only, as the bar's: `#[serde(skip)]`, [`TickLaneNo::NONE`] from any wire and from a producer that asks none.

use std::sync::Arc;
#[cfg(feature = "runtime")]
use std::sync::Mutex;
#[cfg(feature = "runtime")]
use std::sync::atomic::AtomicU64;
#[cfg(feature = "runtime")]
use tokio::sync::mpsc;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::AccountRef;

use vike_marketdata::{Bar, BarSides, FundingRate, L2Book, TickQuote, TickTrade};
use vike_model::events::{CancelCause, Event};
use vike_model::{
    EventRingCursor, FeedStatus, FillReport, FlowToxicity, InstrumentKey, MountId, OrderIntent,
    OrderStatusReport, PositionStatusReport, SeriesKey, StrategyParams, StreamDelay, StreamWord,
    Venue,
};

use crate::execution_engine::{Engine, ExecutionClient};
use crate::rebalance::RebalanceEnd;
use crate::recon::{ReconcileBalanceTolerance, ReconcilePolicy};
use vike_model::TradingState;

/// The core thread has exited (shutdown or channel closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreGone;

/// The [`Command::OrderOn`] payload: one [`OrderIntent`] and the ROUTE it lowers onto ([`RoutedOrderRoute`]): an
/// account's engine, or on a REPLAY core one of its mounts or a modify's replacement. An intent whose payload names a
/// venue other than that engine's exchange defers to the payload, exactly as a mount's own route does (`vike_core`'s
/// `routed_engine`).
///
/// ⚠ **Its bytes are the WORD `route_key` held when it was text** ([`RoutedOrderRoute`]'s serde, and the journal codec's
/// route word): a journal, a named frame and a JSON document hold what they held (`vike_journal`'s
/// `a_routed_orders_route_writes_the_bytes_its_word_wrote` pins each route).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct RoutedOrder {
    pub route_key: RoutedOrderRoute,
    pub intent: OrderIntent,
}

/// **Where a [`RoutedOrder`] lowers, said by its SENDER** (decision 0317: the core is handed keys, never a word to
/// read): the live core sends only [`Self::Account`] (a held order's release), and the replay host
/// (`vike_core`'s `replay/refold.rs`), which reads each journal record once, says which of the three a record names.
///
/// **Its bytes are the word each was before it was typed**: an account's word ([`AccountRef::word`]), a mount's id
/// ([`MountId::name`]), the replaced order's text (rendered by the table in scope, as an `OrderIdKey`'s serde is; the
/// journal codec renders it by its writer's). **Read back, a word is an account when [`AccountRef::from_word`] reads it,
/// else the mount this process knows by that id, else the empty mount id, which names no mount**
/// ([`Self::of_word`]). No core journals a word that is no account's but a replay core into its scratch journal (a
/// mount's, a replaced order's), which is read back for its counts alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutedOrderRoute {
    /// The engine of this account (`Engine::route_key`).
    Account(AccountRef),
    /// A REPLAY core's mount (a v2 journal's strategy record): lowered as that mount's, so its labels are minted as
    /// the live core minted them (decision 0270). A live core refuses it as it refuses a key it holds no engine for.
    Mount(MountId),
    /// A REPLAY core's modify in flight, by the key of the order it replaces: the journal's record of that modify's
    /// replacement (a `MintedSubmit` naming what it `replaces`), placed at the record's size.
    Replaces(vike_model::orders::client_id::OrderIdKey),
}

impl RoutedOrderRoute {
    /// The route a WORD names where it is read back (a journal's, a document's): an account when
    /// [`AccountRef::from_word`] reads it, else the mount this process knows by that id ([`MountId::find`], which
    /// interns nothing), else the empty mount id, which names no mount (the type's doc).
    ///
    /// How often: once per `RoutedOrder` a journal or a document is read with.
    pub fn of_word(word: &str) -> RoutedOrderRoute {
        match AccountRef::from_word(word) {
            Ok(account) => RoutedOrderRoute::Account(account),
            Err(_) => RoutedOrderRoute::Mount(MountId::find(word).unwrap_or_default()),
        }
    }
}

impl serde::Serialize for RoutedOrderRoute {
    /// The word (the type's doc), as the `String` it replaced serialized.
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            RoutedOrderRoute::Account(account) => s.serialize_str(&account.word()),
            RoutedOrderRoute::Mount(id) => s.serialize_str(id.name()),
            RoutedOrderRoute::Replaces(old) => serde::Serialize::serialize(old, s),
        }
    }
}

impl<'de> serde::Deserialize<'de> for RoutedOrderRoute {
    /// What a `String` reads (a string, or UTF-8 bytes), read once by [`RoutedOrderRoute::of_word`].
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let word = <String as serde::Deserialize>::deserialize(d)?;
        Ok(RoutedOrderRoute::of_word(&word))
    }
}

/// The [`Command::Emulated`] payload: one step of an EMULATED order (decision 0275), the order kind the
/// venue does not hold that the core works through plain limits (`vike_venues::emulation_of`). The live
/// core decides each step at its drain-loop boundary (`vike_core`'s `runtime/cold/emulated.rs`, driving
/// `crate::emulated`'s law) and sends it through its own command door, so it is journaled write-ahead
/// like any command and a replay core re-applies it with no law, no clock and no price.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct EmulatedStep {
    /// The parent's order client id (the order its owner sees), as its key (decision 0317): its serde is the text,
    /// through the table in scope, so its bytes are the text's (`vike_model::orders::client_id::with_order_table`).
    pub parent: vike_model::orders::client_id::OrderIdKey,
    /// The owning mount's id, so a replay mints a child as that mount's order; `None` for an operator's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_id: Option<MountId>,
    pub verb: EmulatedVerb,
}

/// What one [`EmulatedStep`] does.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum EmulatedVerb {
    /// One child verb the law decided: a `Submit` of a plain limit (its order client id empty: minted as the
    /// parent's owner), or a `Modify` (the price alone) or `Cancel` naming the live child.
    Child(OrderIntent),
    /// The parent ENDS, as its owner hears it once.
    End(EmulatedEnd),
}

/// How an emulated parent ends.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum EmulatedEnd {
    /// Its whole size filled.
    Filled,
    /// It stopped, or was cancelled, with what is left unfilled: `cause` says who ended it, as a type
    /// (`vike_model::events::CancelCause::User` for its owner's cancel or a mass-cancel, `Node` when its law stopped,
    /// `error` then saying why: `crate::emulated::OrderEmulationEnded`), never in words (SPEC_NO_TEXT §3.4,
    /// `vike_journal`'s format 41).
    Canceled {
        cause: CancelCause,
        #[serde(
            skip_serializing_if = "Option::is_none",
            with = "vike_errors::code_serde::nested::option"
        )]
        error: Option<vike_errors::NestedError>,
    },
}

/// A named record's (format 34..=38) and a JSON one's (31..=33) `EmulatedEnd`: a `Canceled` written before the cause
/// held its WORDS, read as [`CanceledForm::Words`].
impl<'de> serde::Deserialize<'de> for EmulatedEnd {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        enum Form {
            Filled,
            Canceled(CanceledForm),
        }
        Ok(match Form::deserialize(deserializer)? {
            Form::Filled => EmulatedEnd::Filled,
            Form::Canceled(form) => {
                let (cause, error) = form.typed();
                EmulatedEnd::Canceled { cause, error }
            }
        })
    }
}

/// A law end's `Canceled` as a named or JSON record holds it: this build's cause and error, or the WORDS a record
/// from before them held ([`EmulatedEnd`]'s, [`RebalanceVerb::End`]'s). The words are not kept (the owner's Q1 of
/// 2026-12-12: no field holds an old record's words), so such an end reads with the cause a record from before the
/// cause states (code 0) and no error.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum CanceledForm {
    Words(String),
    Typed {
        #[serde(default = "cause_before_the_field")]
        cause: CancelCause,
        #[serde(default, deserialize_with = "vike_errors::error_or_none")]
        error: Option<vike_errors::NestedError>,
    },
}

impl CanceledForm {
    fn typed(self) -> (CancelCause, Option<vike_errors::NestedError>) {
        match self {
            CanceledForm::Words(_words) => (cause_before_the_field(), None),
            CanceledForm::Typed { cause, error } => (cause, error),
        }
    }
}

/// The cause a law end written before the cause reads as: code 0, the reader's own (no producer states it).
fn cause_before_the_field() -> CancelCause {
    CancelCause::of_code(0)
}

/// [`RebalanceVerb::End`]'s serde: `null` for `Filled` (the bytes a step wrote before the cause), the cause and the
/// error for `Canceled`; a record from before them held `Canceled`'s words instead ([`CanceledForm`]).
mod rebalance_end_form {
    use super::{CanceledForm, RebalanceEnd};
    use serde::{Deserialize, Serialize};

    #[derive(Serialize)]
    struct Canceled<'a> {
        cause: &'a vike_model::events::CancelCause,
        #[serde(
            skip_serializing_if = "Option::is_none",
            with = "vike_errors::code_serde::nested::option"
        )]
        error: &'a Option<vike_errors::NestedError>,
    }

    pub(super) fn serialize<S: serde::Serializer>(
        end: &RebalanceEnd,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match end {
            RebalanceEnd::Filled => serializer.serialize_none(),
            RebalanceEnd::Canceled { cause, error } => {
                serializer.serialize_some(&Canceled { cause, error })
            }
        }
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<RebalanceEnd, D::Error> {
        Ok(match Option::<CanceledForm>::deserialize(deserializer)? {
            None => RebalanceEnd::Filled,
            Some(form) => {
                let (cause, error) = form.typed();
                RebalanceEnd::Canceled { cause, error }
            }
        })
    }
}

/// The [`Command::Rebalance`] payload: one step of a strategy's REBALANCE to target weights, the law
/// `crate::rebalance`'s `RebalanceLaw` decided. The live core decides each step at its drain-loop boundary
/// (`vike_core`'s `runtime/cold/rebalance.rs`) and sends it through its own command door write-ahead of the
/// children it releases, so it is journaled like any command and a replay core re-applies it with no law,
/// no clock and no price: each child is its own write-ahead `StrategySubmit` after it.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct RebalanceStep {
    /// The mount's id: the book holds at most one rebalance a mount.
    pub mount_id: MountId,
    /// The rebalance's label: words for people, compared nowhere (decision 0313). Its serde key stays `tag`, so the
    /// bytes of a step written before the ids read unchanged.
    #[serde(rename = "tag")]
    pub label: String,
    pub verb: RebalanceVerb,
    /// The rebalance's id (`vike_model::RebalanceRequest::id`, stamped by its broker): what its events are heard
    /// under and what the book keys it by within its mount. Absent from a step written before the id
    /// (`vike_journal`'s format 38 stamps one that carries it), which a restore keys by its mount alone. LAST, so
    /// a positional encoding that skips it while `None` shifts no field after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<vike_model::OrderStrategyId>,
}

/// What one [`RebalanceStep`] does.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum RebalanceVerb {
    /// The law's saved state after a transition (its accept, its plan, its release, a restart): what the
    /// book holds from here. A `serde_json::Value`, so a state a later law cannot read still parses as a
    /// record and is refused where it is decoded, in words (decision 0275's rule).
    State(serde_json::Value),
    /// The children a step just placed, by their ids and the order client ids their drain minted: journaled right
    /// AFTER them (an order client id exists only once its order is minted), so a restart still finds each child by
    /// its id, names it back to the law (`crate::rebalance`'s `RebalanceLaw::placed`, in this order) and waits for
    /// its end (spec §3.3).
    Children(Vec<RebalanceChildRef>),
    /// It ENDED, as its strategy hears it once: `Filled`, or `Canceled` with its cause and error (SPEC_NO_TEXT §3.4,
    /// `vike_journal`'s format 41), never words.
    End(#[serde(with = "rebalance_end_form")] RebalanceEnd),
}

/// One child a rebalance placed ([`RebalanceVerb::Children`], and the `Snapshot`'s book): its label, its wave
/// (`reduce_only`: wave 1), the key of the order client id its order was minted under and its id.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RebalanceChildRef {
    /// Words for people (`crate::rebalance::child_label`), compared nowhere; the serde key stays `tag`.
    #[serde(rename = "tag")]
    pub label: String,
    pub reduce_only: bool,
    /// Its order's key (decision 0317): its serde is the text, through the table in scope, so its bytes are the
    /// text's (`vike_model::orders::client_id::with_order_table`). Empty for a child its drain refused.
    pub order_client_id: vike_model::orders::client_id::OrderIdKey,
    /// The id its `OrderBroker::place` returned (decision 0313). Absent from a child journaled before the id
    /// (`vike_journal`'s format 38 stamps one that carries it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<vike_model::OrderStrategyId>,
}

/// GUI/session commands. Everything an outside thread may ask of the core.
/// Payloads are boxed so the queued message stays small (clippy large_enum_variant).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum Command {
    /// The order-write contract — every order-scoped verb (see [`OrderIntent`]).
    Order(OrderIntent),
    /// An order-write that names the ENGINE it lowers onto by its route key ([`RoutedOrder`]): the
    /// shape a journal REPLAY re-applies a strategy's submit, a conditional's fire or a margin-call
    /// release in, because [`Command::Order`] lowers by the payload's venue and a venue that runs a
    /// labelled account (or two engines) cannot be told apart by that. One live sender: the core's
    /// release of an order it HELD for its release (`vike_core`'s `held_release.rs`), journaled in the
    /// production journal so a replay re-applies it; the operator's doors, the strategy drain and the
    /// sweeps keep their own routes. Boxed, like the
    /// other payloads here, so `Ingest` does not grow.
    OrderOn(Box<RoutedOrder>),
    /// One step of an EMULATED order ([`EmulatedStep`], decision 0275): a child the core's law placed,
    /// re-priced or pulled, or the parent's end. ONE sender, the live core's own drain-loop boundary;
    /// journaled write-ahead like every command, so a replay re-applies the step and runs no law. ⚠ A NEW
    /// variant: a build from before it cannot parse the frame, so the frame raises `vike_journal`'s format
    /// stamp.
    Emulated(Box<EmulatedStep>),
    /// One step of a strategy's REBALANCE ([`RebalanceStep`]): the law's state after a transition, or its
    /// end. ONE sender, the live core's own drain-loop boundary; journaled write-ahead like every command, so
    /// a replay re-applies the step and runs no law. ⚠ A NEW variant: a build from before it cannot parse the
    /// frame, so the frame raises `vike_journal`'s format stamp (`REBALANCE_VERSION`, the intent's own).
    Rebalance(Box<RebalanceStep>),
    /// LIVE PARAMETER update for a mounted strategy (RUST-NATIVE). Routes typed
    /// [`StrategyParams`] to ONE mount (the one [`ParamsUpdate::mount_id`] names, or the sole mount
    /// on the payload's `(venue, symbol, interval)` when it names none; an ambiguous update is
    /// refused with a recent-events note, never delivered to the first mount) and calls
    /// its `Strategy::on_strategy_params` hook, so a running strategy is re-tuned WITHOUT
    /// unmounting (which would lose queue position). INTERNAL lane plumbing (like
    /// `Ingest::StreamStatus`), NOT the serde `Event` wire union; an occasional session verb, off
    /// the p99<10µs event fold, touching NO OMS state.
    UpdateParams(Box<ParamsUpdate>),
    SetTradingState(TradingState),
    /// Set the trading state of ONE account's engine, addressed by `route_key`, and touch no other
    /// engine: `SetTradingState` is node-wide (it also loosens every other engine a latch or an
    /// operator halt holds), this is its per-account twin.
    ///
    /// **Precedence: the STRICTER state wins, and only a node-wide `SetTradingState(Active)` clears what
    /// the node holds.** The core keeps the strictest state any node-wide rule asked for (the drawdown
    /// latch's `Reducing`, a node-wide `halt`/`reduce`, the silence dead-man's `Halted`, a faulted core)
    /// as the node's state (`CoreCold::node_floor`, rebuilt at a restart as the minimum across the
    /// restored engines), and an account-scoped state looser than it, or than a [`Command::HoldAccount`]
    /// on the engine, lands AT the floor, said in recent-events. A tighter state always lands. An engine
    /// the link dead-man holds `Halted` stays so (a tighter state is remembered for when its venue is
    /// released; a looser one is skipped). An unknown route key, or a STOPPED account, is a refusal note,
    /// never a panic, and a command that would change nothing is not journaled.
    ///
    /// Journaled (a replay core re-applies it through the same dispatch), and the FIRST such record
    /// raises the journal segment to format 21: an older build refuses the directory from then on.
    /// Occasional, off the p99<10µs event fold. The wire door is `CommandWire::SetAccountTradingState`.
    SetAccountTradingState {
        /// The account, written as its word (the bytes the `String` key wrote).
        route_key: AccountRef,
        state: TradingState,
    },
    /// **HOLD ONE account's engine `Reducing`** (`hold: true`), or release the hold (`false`): the account
    /// watcher's door for a lane twin it keeps up only to be CLOSED (its row is gone, or its tier restart
    /// waits for it to be flat), so a strategy MOUNTED on it cannot open exposure. Unlike
    /// [`Command::SetAccountTradingState`] it is a FLOOR on the engine that a node-wide `SetTradingState`
    /// cannot loosen (the node-wide word sets the state the engine returns to), and it only ever RAISES: an
    /// engine already `Halted` stays `Halted`. A release lifts only what the hold set: an engine that is
    /// not at the hold's own `Reducing` any more (an operator's `Halted`), or that was `Reducing` before
    /// the hold, is left alone, and an engine with no hold (a restarted account is a new engine) is not
    /// touched at all. The hold is keyed to the engine, not the route key.
    ///
    /// Journaled like its twin, and not journaled when it would change nothing (a release with no hold, a
    /// hold already held, an unknown or stopped account); the first record raises the segment to format 21.
    /// Occasional, off the p99<10µs event fold. No wire door: the node raises it, an operator does not.
    HoldAccount {
        /// The account, written as its word (the bytes the `String` key wrote).
        route_key: AccountRef,
        hold: bool,
    },
    /// The operator's `resume-venue` (decision 0180): release the LINK DEAD-MAN's halt of ONE venue
    /// and nothing else. The core puts each engine of `venue` back to the state it held before the
    /// halt (the latch remembers it; after a restart it does not, and the core reads the other
    /// venues' state instead), and leaves every other venue, the drawdown latch and an operator's
    /// node-wide halt alone, which `SetTradingState` cannot do. It REFUSES while one of the venue's
    /// links is still down unless `force`, and a forced resume re-opens the venue's windows so a link
    /// that stays down trips again after a fresh grace. A refusal is a note and a WARN, never a panic.
    /// Occasional, off the p99<10µs event fold; the wire door is `CommandWire::ResumeVenue`.
    ///
    /// ⚠ Deliberately NOT journaled ([`Command::journaled_never`]): the halt it releases is an overlay
    /// the journal never held, so a replay core cannot re-apply it.
    ResumeVenue {
        /// Typed at the control door (`CommandWire::ResumeVenue` keeps the word on the wire).
        venue: Venue,
        force: bool,
    },
    /// LIVE per-symbol leverage / margin change (RUST-NATIVE): writes `RiskLimits.initial_margin_by_symbol` on
    /// the target venue's engine, so a running engine is re-leveraged without a restart. An
    /// occasional control command (like `SetTradingState`), off the p99 event fold.
    SetMargin(Box<MarginUpdate>),
    /// ADMIT one more symbol into ONE account's engine (decision 0173): an account trades any symbol
    /// of its exchange, added the first time it is traded. The command carries the symbol's OWN
    /// facts (grid, contract value), resolved by the caller off the fold thread, so the fold needs
    /// no venue and a journal replay reproduces the engine without one. Sent BEFORE the first order
    /// on the symbol, on the same lane. Idempotent: a repeat refreshes the grid (the node re-sends
    /// it after a restart, which restores positions but not the symbol set). A refusal is a note in
    /// recent-events, never a panic. Occasional, off the p99<10µs event fold.
    AdmitSymbol(Box<SymbolAdmission>),
    /// Fetched venue reconciliation reports awaiting fold-thread diff/resolve — the write verb of
    /// `vike_tradehub_core::ReconcileManager`, whose thread does ONLY the blocking REST fetch. The
    /// single-writer fold thread reads its OWN engine's `local_view()`, runs the PURE
    /// `recon::diff` + `recon::resolve`, and folds the result through the SAME `on_event` path real
    /// venue events use, so there is NO cross-thread local-state read and NO staleness window.
    /// It carries raw REPORTS, never a net snapshot. Occasional (startup and the interval cadence), never the per-message hot fold.
    ReconcileReports(Box<ReconcileReports>),
    /// Operator approval of one held reconcile alert: the fold thread folds its `proposed_events`
    /// through the SAME `on_event` path, then removes it from the held store — the write half of
    /// `CoreSnapshot.recon.alerts`. The `u64` is a `ReconcileAlertView.id`, assigned by
    /// `reconcile_reports` when the alert was first held: the digest of the divergence's identity
    /// (venue, account, kind, instrument), so the same divergence has the same id after a restart
    /// and a retried id can only reach it. The held store itself restarts empty (a pass rebuilds
    /// it), and a pass that no longer raises a divergence removes its row, so an id the store does
    /// not hold - confirmed, cleared, or from before a restart - hits the unknown-id no-op a
    /// duplicate GUI click would (surfaced to recent-events, never a panic).
    ///
    /// The operator's production constructor is `CommandWire::ReconcileConfirm` (`vike-trader trade recon
    /// confirm`). An `OrphanLocalPosition` alert proposes no events; its confirm DROPS the local
    /// position through `ReconAlert::orphan_position` (`vike_core`'s `confirm_reconcile`).
    ConfirmReconcile(u64),
    /// The operator's `recon cancel <id>` (decision 0196, rule (b)): send ONE cancel, through the
    /// account's own `ExecutionClient`, for the venue order the held `UnknownOrder` row `id` names
    /// by the client id the row carries. Operator only (`CommandWire::ReconcileCancel`; no strategy,
    /// GUI or MCP constructor) and `demo` tier only: the core refuses any other row, tier or kind
    /// with a ring note and a WARN. It folds nothing and removes no row: the row clears at the next
    /// reconcile pass if the venue really cancelled the order. The `u64` is the same
    /// `ReconcileAlertView.id` [`Command::ConfirmReconcile`] takes.
    ///
    /// ⚠ Deliberately NOT journaled ([`Command::journaled_never`]): it changes no folded state, the
    /// held store it reads is not rebuilt by a replay, and a journaled new variant would stamp the
    /// segment format for a command a replay core could only refuse.
    /// Occasional, off the p99<10µs event fold.
    CancelReconcileOrder(u64),
    /// RUNTIME strategy MOUNT: add one mount to the running core WITHOUT a restart. The payload is
    /// a serializable SPEC; the core resolves it through the composition root's injected factory
    /// (`vike_core::CoreConfig::strategy_factory`; vike-execution sits below the strategy crates and
    /// can name no `Strategy` type). Occasional, off the p99<10µs event fold. Every failure
    /// (duplicate mount id, unknown venue, no factory, resolve error) is a REFUSAL note in
    /// recent-events, never a panic: unlike the spawn-time duplicate PANIC (a configuration fault
    /// at assembly), the process must keep trading.
    ///
    /// ⚠ Deliberately NOT journaled ([`Command::journaled_never`]): mount lifecycle is session
    /// topology, and the mount-less replay core could only replay it as a refusal (`StrategySubmit` provenance still names the mount id). Restart survival is
    /// DAEMON-LEVEL instead: the core records the spec in the `vike_tradehub_core::mount_topology` sidecar
    /// (gated on `CoreConfig::state_dir`; unmount removes it), and the composition root re-sends
    /// this command at startup (vike-tradehub's `mount_factory`'s `resurrect_runtime_mounts`).
    MountStrategy(Box<MountSpec>),
    /// RUNTIME strategy UNMOUNT: remove the mount whose MOUNT ID matches `controller_id` (the
    /// explicit [`MountSpec::controller_id`], else the derived `{venue}__{symbol}__{interval}` id —
    /// `vike_model::mount_id_with` is the identity law). Same discipline as
    /// [`Command::MountStrategy`]. Cancelling the mount's attributed live orders BEFORE removal is
    /// the core arm's contract, documented there.
    UnmountStrategy {
        controller_id: String,
        /// What the stop does with the position the mount holds (decision 0113's verdict 5): absent means
        /// `Keep`, the default (the share stays open, parked under the mount's id); `Close` asks the core to
        /// close the mount's own share reduce-only and to remove the mount once that share is flat.
        #[serde(default)]
        position: vike_model::UnmountPosition,
    },
    /// The operator's `trade strategy reset-budget <mount>` (decision 0239): clear ONE mount's budget LATCH, the fire-once
    /// liquidate-only state a breached `MountBudget` puts it in. `mount_id` is the id `MountView::mount_id`
    /// publishes (a `controller_id` is sanitized the way the core stores it, as `UnmountStrategy`'s is).
    ///
    /// The core REFUSES (a recent-events note and a WARN, nothing changes) a mount that is not latched, one
    /// that still holds a position (its flatten is offered again when the budget flattens) and one that still
    /// has a live order or an armed conditional. It ACCEPTS a latched mount that is flat and quiet: the latch
    /// is cleared and the loss budget is re-armed from the mount's CURRENT net realized PnL (the new base: a
    /// further loss of `max_loss` latches it again; `max_notional` is unchanged), said in a note. The account's
    /// trading state and every other mount are untouched, and nothing is written at any venue.
    ///
    /// ⚠ Deliberately NOT journaled as a `Command` ([`Command::journaled_never`]): a new journaled
    /// variant is a frame a build from before it cannot parse, which the boot restore answers by
    /// restoring nothing from the directory (decision 0205's argument), and the replay core has no mount to
    /// un-latch. The result is durable the way the latch is: the core writes a `Snapshot` at once, whose per-mount
    /// rows carry `latched` (absent while false) and `loss_base` (absent while zero), both additive keys with no
    /// format step. Occasional, off the p99<10µs event fold; the wire door is `CommandWire::UnlatchMount`.
    UnlatchMount {
        mount_id: MountId,
    },
    /// RESUME one mount its not-active policy STOPPED (decision 0305, verdict 8: `stop` does not resume by itself, an
    /// operator's command for the mount does), by the `mount_id` the core publishes (sanitized as `UnlatchMount`'s
    /// is). From the next message the mount hears its hooks again; its trading status is untouched, so every order it
    /// sends is judged as ever and nothing reopens. A mount the core does not run, or one that is not stopped, is
    /// refused in a recent-events note (the node's door refuses both first, typed, before the `Ack`). NOT journaled,
    /// for `UnlatchMount`'s reason: the stop and its lifting are durable through the `Snapshot` the core writes at
    /// once (`JournalSnapshotMountAttribution::stopped`), and a replay core runs no policy. The wire door is
    /// `CommandWire::ResumeMount`.
    ResumeMount {
        mount_id: MountId,
    },
    Shutdown,
}

impl Command {
    /// **The ONE law of which commands no build journals**, whatever they carry: `vike_core`'s `dispatch` keeps them
    /// out of its `journaled` match by asking this, and `vike_journal`'s codec refuses to write them
    /// (`CodecError::Refused`). Each changes nothing a replay core could re-apply: the runtime mount's lifecycle
    /// ([`Command::MountStrategy`], [`Command::UnmountStrategy`]) is session topology, restored from the
    /// `vike_tradehub_core::mount_topology` sidecar (an unmount's cancels are journaled as the venue's own events);
    /// [`Command::ResumeVenue`] releases an overlay the journal never held (decision 0180);
    /// [`Command::CancelReconcileOrder`] folds nothing (decision 0196); [`Command::UnlatchMount`] (decision 0239) and
    /// [`Command::ResumeMount`] (decision 0305) are durable through the `Snapshot` their arm writes, and a new journaled
    /// variant is a frame a build from before it cannot parse. A command this says `false` of can still stay out by
    /// its payload (`dispatch`'s other arms).
    ///
    /// EXHAUSTIVE on purpose, as [`Ingest::venue_event`] is: a variant added to [`Command`] does not compile until it
    /// is classified here, and one classified as journaled needs its code in the journal's codec.
    ///
    /// How often: once per command a journaling core folds (`dispatch`, behind its journal bit), and once per command
    /// the journal's codec refuses in a debug build; never on a history core.
    #[inline]
    pub fn journaled_never(&self) -> bool {
        match self {
            Command::MountStrategy(_)
            | Command::UnmountStrategy { .. }
            | Command::ResumeVenue { .. }
            | Command::CancelReconcileOrder(_)
            | Command::UnlatchMount { .. }
            | Command::ResumeMount { .. } => true,
            Command::Order(_)
            | Command::OrderOn(_)
            | Command::Emulated(_)
            | Command::Rebalance(_)
            | Command::UpdateParams(_)
            | Command::SetTradingState(_)
            | Command::SetAccountTradingState { .. }
            | Command::HoldAccount { .. }
            | Command::SetMargin(_)
            | Command::AdmitSymbol(_)
            | Command::ReconcileReports(_)
            | Command::ConfirmReconcile(_)
            | Command::Shutdown => false,
        }
    }
}

/// The [`Command::MountStrategy`] payload: WHERE the mount sits (`venue`/`symbol`/`interval` — the
/// addressing triple every strategy verb uses), WHO it is (`controller_id`, required when a mount
/// on the same triple already exists, as in spawn-time config), and WHAT to run — the profile
/// `[strategy]` vocabulary verbatim: a strategy `file` under the node's `<project>/strategies/`,
/// plus the free-form `params` table. RESOLUTION (file → `Box<dyn Strategy>`) happens in the core
/// via the injected factory.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MountSpec {
    /// Target venue — must name an engine the core already runs (a mount cannot conjure one). Typed where the spec
    /// is made (the control door refuses a word that is no venue, in the profile's words); serialized as its word,
    /// the bytes the `String` wrote, so the `vike_tradehub_core::mount_topology` sidecar reads back unchanged.
    pub venue: Venue,
    /// The mount's own symbol.
    pub symbol: String,
    /// The mount's bar-series interval (e.g. `1m`), typed where the spec was made (a profile's row, the control
    /// door); serialized as its word, the bytes the `String` wrote.
    pub interval: BarInterval,
    /// **WHICH ACCOUNT of [`Self::venue`] this mount trades on.** `None` (every pre-field spec,
    /// file or wire frame) is the venue's DEFAULT account: the same engine, the same route key,
    /// byte-identical. `Some(label)` names a second account, and `vike_core`'s runtime mount
    /// REFUSES it by name when this core runs no engine for it rather than falling through to the
    /// default: a strategy executing on an account its author did not name is silent and
    /// unrecoverable.
    ///
    /// ⚠ **Serde goes through `vike_model::accounts::account_keys::wire_account_option`, not
    /// `AccountLabel`'s own impls.** `crates/vike-tradehub/src/server/control/lowering.rs`'s
    /// `CommandWire::MountStrategy` parses the field with `parse_wire_account`, which ADMITS
    /// `DEFAULT` (the wire's "the unlabelled account, deliberately"), and `AccountLabel`'s
    /// `Serialize` refuses it, so the `vike_tradehub_core::mount_topology` sidecar (this field's ONE
    /// writer; the journal excludes `MountStrategy`) failed QUIETLY and the mount was not
    /// resurrected after a restart. The cure is the representation, deliberately NOT a refusal at
    /// the mount edge: the order plane (`vike_model::OrderRequest::account`) admits `DEFAULT`
    /// through the same parser, and the two planes must not disagree about one spelling. A `Named`
    /// label's bytes are unchanged.
    /// `vike_tradehub_core::mount_topology`'s `a_mount_naming_the_default_account_is_recorded_and_reads_back`
    /// is the gate.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "vike_model::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<vike_model::accounts::account_keys::AccountLabel>,
    /// Optional explicit mount identity (`Mount::controller_id` semantics): `None` derives
    /// the legacy `{venue}__{symbol}__{interval}` id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_id: Option<String>,
    /// The strategy FILE (`[strategy] file = "..."`): its path under the node's
    /// `<project>/strategies/` folder, a `.rs` or a `.rhai` file. Absent from the JSON while
    /// `None`, so a topology sidecar written before the field reads back unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// ⚠ RETIRED: a registry strategy name. Carried only so the factory refuses it with the fix
    /// (name the file instead); a strategy is a file, and nothing mounts by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// ⚠ RETIRED: a Rhai script path outside the strategies folder. Carried only so the factory
    /// refuses it with the fix, as [`Self::name`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhai: Option<String>,
    /// The `[strategy.params]` table (default empty). The factory applies a profile load's
    /// refusals (unknown/mistyped keys refuse, never mount at a compiled default).
    ///
    /// A TABLE by type (decision 0145): its JSON is the object `serde_json::Value` wrote before
    /// this field was [`vike_model::params::Params`], byte for byte, so a `vike_tradehub_core::mount_topology`
    /// sidecar written then reads back unchanged. What a parameter table cannot hold (a non-object
    /// such as `5`, `[1]` or `null`; a `null` inside; an integer above `i64::MAX`; a duplicate key)
    /// is refused when the spec is DESERIALIZED.
    #[serde(default)]
    pub params: vike_model::params::Params,
    /// The mount's STRATEGY CODE (decision 0270, `vike_core::Mount::order_client_id_code`): stamped by the composition
    /// root that reads the settings store (the tradehub's door and its resurrect, never a wire peer), carried to the
    /// core's mount arm. `None` mints `0000`; absent from the JSON while `None`, so the topology sidecar of a mount
    /// without one is byte-identical to the one an older build wrote, and an older build reads past the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_client_id_code: Option<vike_model::orders::client_id::OrderClientIdStrategyCode>,
}

/// The [`Command::ReconcileReports`] payload: the three venue report kinds a reconcile pass
/// fetched, plus the `venue` this pass READ (the canonical exchange id — the health-probe key, the
/// label on every note and log line, and the identity half of a held alert's dedup row), the
/// [`Self::route_key`] that selects the target ENGINE, the `since` lower bound the reports were
/// pulled with, and the `policy` that decides fold-vs-quarantine per divergence kind. Built on the
/// reconcile-manager thread; consumed on the fold thread via `recon::diff`/`recon::resolve`.
///
/// ⚠ **`venue` and `route_key` are two facts.** With one field, a second account of one exchange
/// breaks either way: spelled canonically, its reports diff against the FIRST account's local
/// view and fold into the first account's book (under `hybrid`, `PositionDrift` rewrites position
/// size onto the other account's number); spelled as the route key, the manager's per-venue health
/// gate (`ReconcileManager::should_reconcile`) reads an unknown venue as `Healthy`, silently dropping
/// the degraded-feed suppression for that account.
///
/// `balance` is the venue's authoritative cash ([`crate::recon::ReconcileClient::fetch_balance`]),
/// fetched off-fold alongside the reports. `None` (the default trait impl, or a fetch error) means
/// "not reported": the fold thread leaves `Account` balance/mode untouched.
///
/// `generate_missing_orders`, `reconcile_balance` and `balance_tol` mirror the matching
/// `vike_tradehub_core::ReconcileConfig` fields for this one pass: they ride ALONGSIDE `policy` because the
/// fold thread has no other view of the driver's `ReconcileConfig` (built on a different thread).
///
/// The rows' order client ids are KEYS of the core's table (the lease's reader parsed the venue's text into it,
/// decision 0317); their serde is the text, through that table in scope.
///
/// `venue` is typed by the producer (the reconcile manager reads its leg's word once per pass); its serde and its
/// journal row write the word, the bytes the `String` wrote.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReconcileReports {
    pub venue: Venue,
    pub since: i64,
    pub orders: Vec<OrderStatusReport>,
    pub fills: Vec<FillReport>,
    pub positions: Vec<PositionStatusReport>,
    pub policy: ReconcilePolicy,
    pub balance: Option<f64>,
    /// `false` (the default, inert): `recon::resolve` never synthesizes `UnknownOrder` adoption
    /// events.
    #[serde(default)]
    pub generate_missing_orders: bool,
    /// Cash reconcile (`VIKE_RECONCILE_BALANCE`). `false` (the default) ⇒ the fold thread takes
    /// the silent authoritative balance seed; `true` ⇒ venue cash is DIFFED against the
    /// realized-PnL-corrected local balance and any drift routed through `policy` (quarantined by
    /// default — a surprise cash move is never auto-folded).
    #[serde(default)]
    pub reconcile_balance: bool,
    /// The money tolerance `diff_balance` compares against, read only when `reconcile_balance` is
    /// `true`. Default [`ReconcileBalanceTolerance::default`], the conservative constant.
    #[serde(default)]
    pub balance_tol: ReconcileBalanceTolerance,
    /// Which ENGINE this pass's divergences fold into — `None` meaning "[`Self::venue`]'s sole
    /// account in this process", which is also what every pre-field journal meant, so a replayed
    /// pass routes exactly where it routed live.
    ///
    /// Read through [`Self::route`], never directly: that accessor makes `None` mean the venue's sole
    /// account. Typed, and written as its word (the bytes the `String` key wrote).
    ///
    /// `Some` is produced: `vike_tradehub_core::ReconcileLeg` keys the reconcile manager per ACCOUNT, so a
    /// labelled account enqueues a payload carrying the canonical venue AND its own route key.
    ///
    /// ⚠ `None` means exactly one thing, ENFORCED at both ends: every account of a venue this
    /// process runs several ENGINES of is stamped at assembly
    /// (`vike_tradehub_core::ReconcileLeg::name_accounts_of_shared_venues`, the DEFAULT account's leg included),
    /// and `vike_core`'s `CoreThread::reconcile_reports` REFUSES a `None` payload on a venue it
    /// runs several engines of rather than folding it against the default book. ⚠ BOTH ends must
    /// count ENGINES, or a venue with two engines and one reconcile leg has that leg's own pass
    /// refused every interval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_key: Option<AccountRef>,
    /// The ADMITTED symbols (decision 0173) the client that fetched these reports had been told about
    /// when it read them (`crate::recon::ReconcileClient::admitted_symbols`, the claim of
    /// `crate::recon::admitted_throughout`). `None`, the default: the client keeps no list, and the
    /// restore step judges every symbol the engine serves, exactly as it did before this field.
    /// `Some`: an on-demand symbol of the engine that is NOT listed was not fetched, so the venue's
    /// silence about an order on it says nothing and the restore step HOLDS that order
    /// (`crates/vike-core/src/runtime/cold/restore.rs`'s module doc); a declared leg and the mounted
    /// symbol are judged either way. `Some(vec![])` is a claim ("told nothing"), not an absence.
    ///
    /// Journaled with the pass, so a replay takes the restore verdicts the live pass took; `serde`
    /// reads every journal written before the field as `None`, and a `None` writes no key, so a box
    /// whose client keeps no list keeps its bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted_symbols: Option<Vec<String>>,
    /// The KIND twin of [`Self::admitted_symbols`]: the client that fetched these reports CLAIMS its
    /// open-order read lists the venue's trigger orders (`crate::recon::ReconcileClient::lists_trigger_orders`,
    /// read by the manager beside the fetch). `false`, the default and every client's answer unless
    /// it proves otherwise: the restore step does not declare a restored order of a trigger kind
    /// gone on the venue's silence, it holds it as unproven
    /// (`crates/vike-core/src/runtime/cold/restore.rs`'s module doc, "A KIND the client does not list").
    ///
    /// Journaled with the pass, so a replay takes the restore verdicts the live pass took; `serde`
    /// reads every journal written before the field as `false` (the safe side: hold), and a `false`
    /// writes no key, so a box whose client makes no claim keeps its bytes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lists_trigger_orders: bool,
    /// **When the pass that fetched these reports BEGAN**, on the reconcile manager's wall clock (its pass clock,
    /// read before any leg's fetch, so never later than this leg's own fetch began). The core's trading status
    /// (decision 0305) lets a pass end the wait after a recovery that may have lost events (`AwaitingReconcile`) only
    /// when it began at or after the recovery: a pass fetched before the reconnect and delivered after it says
    /// nothing of what landed while the link was down. `None` (a journal written before the field, a test's hand-built pass)
    /// ends no such wait. Journaled with the pass; it also orders the pass's cash figure when
    /// [`Self::balance_read_ms`] is `None`. A `None` writes no key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_started_ms: Option<i64>,
    /// **The pass's balance read FAILED** (the reconcile manager's `fetch_balance` errored, so [`Self::balance`] is
    /// `None` for that reason and not because the venue reports none). The core's trading status (decision 0305) keeps
    /// an account's first-balance wait (`AwaitingFirstBalance`, 0246's door) standing over such a pass, as the door
    /// does. Journaled with the pass and read by nothing a replay folds; `false` (every journal written before the
    /// field) writes no key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub balance_failed: bool,
    /// **When the pass's balance read began**, on the reconcile manager's wall clock (just before its `fetch_balance`,
    /// after every other read of the pass): what the core orders the pass's cash figure by against the fills that
    /// reached it (`vike_core`'s `apply_reconcile_balance`, `crate::Account::anchor_pass_balance`), and the stamp of the
    /// `BalanceDrift` frame the pass proposes. `None` (a journal written before the field, a test's hand-built pass):
    /// [`Self::fetch_started_ms`], earlier, so a fill between the two is counted the way that reads the lower equity.
    /// Journaled with the pass, so a replay orders what the live pass ordered; a `None` writes no key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_read_ms: Option<i64>,
}

impl ReconcileReports {
    /// The engine this pass routes to: `route_key`, else [`Self::venue`]'s sole account — what a venue
    /// with ONE account produces; a labelled account's pass carries `Some` (see `route_key`).
    ///
    /// ⚠ Route with THIS, never with `self.venue`: the two are equal for a venue with one account,
    /// which is why the wrong one cannot be spotted by reading. `vike_core`'s `confirm_reconcile`
    /// re-resolves the same engine from a HELD alert minutes later, so the choice outlives the
    /// pass.
    #[inline]
    pub fn route(&self) -> AccountRef {
        self.route_key.unwrap_or(AccountRef::sole_account_of(self.venue))
    }
}

/// The payload of a [`Command::UpdateParams`] live-parameter update. `(venue, symbol, interval)`
/// names the target series EXACTLY (the same key the bar path resolves a mount by), `mount_id`
/// names WHICH mount on it, and `params` is the typed [`StrategyParams`] the mount's
/// `on_strategy_params` hook consumes.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParamsUpdate {
    /// Typed at the control door (a word that is no venue is refused there); serialized and journaled as its word,
    /// the bytes the `String` wrote.
    pub venue: Venue,
    pub symbol: String,
    /// Typed where the update was made (the control door); serialized as its word, the bytes the `String` wrote,
    /// and journaled as that word (`vike_journal`'s codec row).
    pub interval: BarInterval,
    /// The mount to retune, by the id [`crate::MountView::mount_id`] publishes (a
    /// `controller_id` is sanitized the way the core stores it, so `maker-a` finds `maker_a`).
    ///
    /// `None` is the pre-field shape and means "the ONE mount on the triple": it is delivered when
    /// exactly one live mount sits on `(venue, symbol, interval)` and REFUSED (a recent-events note,
    /// nothing retuned) when two or more share it, because the core never picks the first. `Some`
    /// must also agree with the triple, or it is refused as a stale view. `Some("")` is refused.
    ///
    /// `serde(default)` reads every journal and wire frame written before the field existed, and
    /// `None` serializes with no key, so those bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_id: Option<MountId>,
    pub params: StrategyParams,
}

/// The payload of a [`Command::SetMargin`] live leverage change: set `symbol`'s initial-margin
/// fraction (`1/leverage`) on `venue`'s engine (`RiskLimits.initial_margin_by_symbol`). Other engines and
/// symbols are untouched. `venue` is serialized and journaled as its word, the bytes the `String` wrote.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MarginUpdate {
    pub venue: Venue,
    pub symbol: String,
    pub initial_margin_requirement: f64,
}

/// The payload of a [`Command::AdmitSymbol`]: WHICH account's engine (`route_key`, the engine's own
/// `Engine::route_key`, written as its word), WHICH symbol, and the facts the engine needs to judge an
/// order on it. `Engine::admit_symbol` applies it.
///
/// `grid` must carry a tick and a lot: a `None` field of a [`vike_model::SymbolGrid`] INHERITS the
/// mounted symbol's scalar, which is the very defect admission closes, so a grid without them is
/// refused. `on_demand` is set by the engine, whatever the caller wrote. `contract_value` is `None`
/// for the default (`Linear`, 1.0), which is every first-wave venue's.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SymbolAdmission {
    pub route_key: AccountRef,
    pub symbol: String,
    pub grid: vike_model::SymbolGrid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_value: Option<vike_model::ContractValue>,
    /// A price the caller observed for the symbol, seeded into the engine's price board when the
    /// admission folds (decision 0174). The engine only sees quotes for symbols it accepts, so without
    /// it the first order on a new symbol is judged with no mark: no collar, no exposure cap. It rides
    /// the journaled command, so a replay seeds the same mark. A non-finite or non-positive value is
    /// ignored, and a mark the engine already holds is never overwritten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_mark: Option<f64>,
    /// When [`Self::initial_mark`] was MADE, epoch ms in the node's clock (the clock the engine's `now_ms`
    /// is stamped from): the venue's own time where the door's price lane states one, else when the price
    /// reached the node. The seeded price keeps it, so a reader that judges a price's age (a held order's
    /// release) never reads the door's first price as younger than it is. `None` (a caller that does not
    /// know, every admission written before the field) stamps it when the admission folds, as before; a
    /// time after the fold's reads as the fold's. No format step: a build that does not know the key
    /// ignores it and stamps at the fold, which is that `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_mark_ms: Option<i64>,
    /// The currency the symbol is QUOTED in ("JPY" for USDJPY), set ONLY for a symbol quoted in a
    /// currency other than the account's; `None` is a symbol quoted in the account's own currency,
    /// which is every first-wave venue's, and writes no key (so such an admission keeps its bytes and
    /// its journal version). `Some` makes the money of the symbol the account's through
    /// [`Self::quote_rate`]: the engine multiplies the symbol's contract value by it
    /// (`vike_model::ContractValue::in_account`), so notional, margin and both PnLs come out in the
    /// account's currency. A quote currency the caller could not name is NOT `None`: the caller
    /// refuses the symbol, because an absent currency is never read as the account's. Also the MOUNTED
    /// symbol's, on a ledger that is not in the mount's money (a EUR account mounted on `EURUSD`
    /// admits it quoted in `USD`): the engine's own symbol is then rated like any other, and a mount
    /// the engine holds as foreign-quoted (`Engine::declare_mount_quote_currency`) is refused an
    /// admission that names no currency. The code is the value `vike_model::currency_asset` makes of the
    /// caller's word (trimmed, upper case): the engine compares it as it stands, so the caller reads it once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_currency: Option<vike_model::Asset>,
    /// Account-currency units per ONE unit of [`Self::quote_currency`] (USDJPY on a USD account is about
    /// `1/150`, never `150`), observed at [`Self::rate_as_of_ms`]. Required with `quote_currency`: an
    /// admission that names a foreign currency and carries no usable rate is refused, never valued
    /// at par. Journaled with the command, so a replay prices every fill with the rate that preceded
    /// it and needs no venue. A repeat admission of the symbol is how the rate is refreshed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_rate: Option<f64>,
    /// When [`Self::quote_rate`] was observed, in the node's clock (the clock the engine's `now_ms`
    /// is stamped from); the engine judges the rate stale once it is older than
    /// `vike_execution::account::DEFAULT_QUOTE_RATE_TTL_MS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_as_of_ms: Option<i64>,
    /// This symbol's INITIAL-MARGIN rate (`1 / leverage`: 0.25 is 4x, 1.0 is no leverage), when the
    /// venue holds a leverage for the symbol that differs from the engine's. `None` writes nothing:
    /// the symbol is margined at what it always was, the engine-wide `RiskLimits::initial_margin_requirement`
    /// (or by an operator's `Command::SetMargin` row). `Some(x)` for `x` in `(0, 1]` writes the
    /// symbol's `RiskLimits::initial_margin_by_symbol` row, which `RiskLimits::initial_margin_for` already puts ahead of the
    /// engine-wide rate in every reader (the gate's buying power, the margin fold, the published
    /// block), and a repeat admission REPLACES it. The admission is the COMPLETE statement of an
    /// ADMITTED symbol's row: a repeat admission with `None` REMOVES the row an earlier one wrote
    /// (the node re-sends the figure with every refresh, so a missing figure means "the venue states
    /// none", and the old one must not keep margining the symbol). Any other value (not finite, or
    /// outside `(0, 1]`: no leverage anybody holds) is IGNORED, exactly as `None` (decision 0183
    /// item 11) and never refuses the admission, which also carries the quote-currency rate refresh.
    /// Journaled with the command, so a replay margins the symbol as the live run did (a NaN is
    /// journaled as `null`, which reads back as `None`: ignored, the same verdict).
    ///
    /// Stated for the mounted symbol too, where it is the only field an admission writes (the
    /// outcome stays `Mounted`): a spot symbol mounted on an engine whose engine-wide rate is a
    /// perp's leverage says `1.0` here. For the mounted symbol `None` writes nothing (its row may be
    /// the operator's `Command::SetMargin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_margin_requirement: Option<f64>,
    /// **This statement GIVES THE SYMBOL BACK** (decision 0205): the engine takes an on-demand symbol out
    /// (`Engine::unadmit_symbol`) instead of admitting it, and the slot it held is free again. Only
    /// `route_key` and `symbol` mean anything on such a statement; build it with [`Self::releasing`].
    ///
    /// ⚠ **Why a key on this record and not a variant of [`Command`]**: the journal is the one place a
    /// release must be readable by a build from before it. A new variant is a frame that build cannot parse,
    /// the walk calls that a schema mismatch (`JournalCorruptCause::ParseFailed`) and the boot restore then restores
    /// NOTHING from the directory and moves it aside. A record that is an `AdmitSymbol` with one more key
    /// parses everywhere: such a build ignores the key, finds an empty grid and refuses the record
    /// (`grid-incomplete`, a recent-events note), so the symbol simply stays admitted there, which is all that
    /// build ever did. The journal format version does not move, and a release needs no stamp of its own
    /// (an `AdmitSymbol` is format 19 already, and the symbol being released was admitted under it).
    /// Absent from the bytes while `false`, so every admission keeps the bytes it always had.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub release: bool,

    /// **The margin mode a position opened FROM FLAT on this symbol takes** (decision 0218), when it is
    /// not the type default: `Isolated` for a perpetual the venue lets the account hold in isolated margin
    /// ONLY (Hyperliquid's `onlyIsolated`, `strictIsolated`, `noCross`), `Cash` for a fully funded spot pair
    /// (it never liquidates). `None` writes nothing and, like [`Self::initial_margin_requirement`], a repeat admission
    /// with `None` (or `Some(Cross)`) REMOVES a mode an earlier admission wrote: the admission is the
    /// COMPLETE statement of an admitted symbol's mode, and the node re-sends it with every refresh.
    ///
    /// It is the SAME per-asset fact the mount states for its own symbol (`Account::with_default_margin_modes`,
    /// resolved by the composition root), carried by the admission for a symbol the engine was not mounted on;
    /// `Account::admit_margin_mode` writes it and `EngineSnapshotAccount::admitted_margin_modes` snapshots it. It moves
    /// no position that is already open (the fold carries a position's own mode forward), it is IGNORED for the
    /// engine's MOUNTED symbol (the mount's grid is that symbol's authority), and it does not change a single
    /// number the order path computes: it routes the position into the isolated or cash pool of the margin and
    /// liquidation laws, exactly as a reconcile pass or a mounted isolated coin already does.
    ///
    /// ⚠ A field of the MEASURED admission type: `serde` reads every journal and wire frame written before it
    /// as `None`, and `None` writes no key, so an admission that states no mode keeps its bytes (and the
    /// journal stays at its version).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_mode: Option<vike_model::MarginMode>,
}

impl SymbolAdmission {
    /// The statement that gives `symbol` back to `route_key`'s engine ([`Self::release`]). Everything else is
    /// empty: the grid carries no tick and no lot, which is what makes a build that does not know the key
    /// refuse it instead of reading it as an admission.
    #[must_use]
    pub fn releasing(route_key: AccountRef, symbol: impl Into<String>) -> Self {
        SymbolAdmission {
            route_key,
            symbol: symbol.into(),
            grid: vike_model::SymbolGrid::default(),
            contract_value: None,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: None,
            quote_rate: None,
            rate_as_of_ms: None,
            initial_margin_requirement: None,
            release: true,
            margin_mode: None,
        }
    }

    /// **The statement that the MOUNTED symbol's grid, or a DECLARED leg's, is now `grid`** (decision 0337):
    /// `route_key`'s engine's own `symbol` or a leg its strategy declared at assembly, the grid and nothing else
    /// ([`Self::states_the_grid_alone`]), the existing record a replay and an older build read (an older build reads it
    /// as the no-op it always was for either, and keeps its grid).
    #[must_use]
    pub fn mount_grid(
        route_key: AccountRef,
        symbol: impl Into<String>,
        grid: vike_model::SymbolGrid,
    ) -> Self {
        SymbolAdmission {
            route_key,
            symbol: symbol.into(),
            grid,
            contract_value: None,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: None,
            quote_rate: None,
            rate_as_of_ms: None,
            initial_margin_requirement: None,
            release: false,
            margin_mode: None,
        }
    }

    /// **Whether this statement carries a complete GRID and nothing else** (a tick and a lot; no contract value,
    /// mark, currency, rate, margin rate or mode, and no release): of the engine's MOUNTED symbol, the one shape that
    /// restates the mount's grid (`Engine::admit_symbol`'s mounted arm, decision 0337), and of a leg DECLARED at
    /// assembly the one that moves its row (which any other admission of it leaves alone). No producer before decision 0337
    /// wrote such a statement of a mount (each stated a mark, a contract value, a rate or a margin rate beside its
    /// grid, and a mark's or a unit's statement an empty grid), so an older journal folds as it always did. Every field
    /// is named: a field added later decides here whether it is part of the grid.
    #[must_use]
    pub fn states_the_grid_alone(&self) -> bool {
        let SymbolAdmission {
            route_key: _,
            symbol: _,
            grid,
            contract_value,
            initial_mark,
            initial_mark_ms,
            quote_currency,
            quote_rate,
            rate_as_of_ms,
            initial_margin_requirement,
            release,
            margin_mode,
        } = self;
        grid.tick_size.is_some()
            && grid.lot_size.is_some()
            && contract_value.is_none()
            && initial_mark.is_none()
            && initial_mark_ms.is_none()
            && quote_currency.is_none()
            && quote_rate.is_none()
            && rate_as_of_ms.is_none()
            && initial_margin_requirement.is_none()
            && !*release
            && margin_mode.is_none()
    }

    /// Whether the admission states a conversion rate that is not a finite number. `serde_json` writes
    /// a non-finite `f64` as `null`, so a journaled `Some(NaN)` reads back as `None`: the live engine
    /// would refuse it (`no-quote-rate`, or `quote-currency-missing` for an admission that names no
    /// currency) and a replay would not see it at all and admit the symbol at par. The core refuses
    /// such a command BEFORE it can be journaled (`vike_core`'s `dispatch`), so the two cannot differ.
    /// (`initial_margin_requirement` needs no twin: a figure that is not a number is ignored, which is also what
    /// `null` reads back as.)
    pub fn states_non_finite_rate(&self) -> bool {
        self.quote_rate.is_some_and(|r| !r.is_finite())
    }
}

/// One ingest message. `Market` is a marker — the payload rides the conflation slot.
/// Bar lanes: `BarSeed`/`BarClose` are LOSSLESS (a missed close = a hole in the series);
/// forming-bar updates conflate with the ticks (latest-wins per series key).
// large_enum_variant: Event IS the dominant hot-path variant; boxing it would trade a
// 168-byte move (measured, and pinned below this enum) for a per-event heap allocation + pointer
// chase on exactly the path the p99<10µs gate protects. Commands (rare) are already boxed.
// repr(u8): the variant is a one-byte tag that every `match` on the per-message path reads with one compare. Left
// to niche-filling, the typed account key's fields moved the tag into an 8-byte field of `Event` and every message
// paid a wider compare and one more drop flag (F0, core-msg: +2 instructions per message).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum Ingest {
    Event(Event),
    /// A venue event that arrived over a gateway's TRADE LINK, with the position it held in that
    /// gateway's per-account event ring ([`GatewayEvent`]). Journaled INSTEAD of
    /// [`Ingest::Event`], never beside it: the event and its cursor are ONE record, so a crash can
    /// never leave the event folded and its cursor unrecorded (or the reverse), and an event that
    /// is not idempotent (a funding payment has no id and `apply_funding` is not a set) can never
    /// be folded twice across a restart. Folded exactly as an [`Ingest::Event`] is
    /// (`vike_core`'s dispatch calls one shared helper for both); the cursor only rides along.
    /// Boxed: `Event` is the one unboxed hot variant (see the size guard below).
    ///
    /// ⚠ Every consumer of the journal that reads an `Event` out of an `Ingest` must read this
    /// variant too, or the event vanishes there without a sound. Ask [`Ingest::venue_event`] instead
    /// of matching `Ingest::Event` by hand.
    GatewayEvent(Box<GatewayEvent>),
    /// The ACCOUNT's trade link to its venue gateway went down or came back ([`TradeLinkUpdate`]):
    /// the remote execution client's disclosure that its orders cannot be answered right now. An
    /// OCCASIONAL control event, fired only on a TRANSITION, so it adds no steady-state traffic and
    /// touches NO OMS fold. The core files it per account so the stuck-order watchdog stops counting
    /// while the link is down and resumes counting from the link-up instant. Boxed; NOT journaled (a
    /// transport fact about this process's connection, like [`Ingest::StreamStatus`]: a restart
    /// begins with the link presumed up until its client discloses otherwise, which is why the
    /// client owes its INITIAL state at attach: see [`TradeLinkUpdate`]).
    ///
    /// Not a venue event: [`Ingest::venue_event`] answers `None` for it, and it never advances the
    /// silence dead-man's freshness.
    TradeLink(Box<TradeLinkUpdate>),
    /// A trading fact the core cannot observe itself ([`TradingStatusFact`], decision 0305), sent by the
    /// host on a TRANSITION only. The twin of [`Ingest::TradeLink`]: NOT journaled (it moves the core's
    /// trading-status cache, never an engine's `trading_state`, so a replay that never sees it reaches the
    /// same state), it never advances the silence dead-man's freshness, and [`Ingest::venue_event`] answers
    /// `None` for it.
    TradingStatusFact(TradingStatusFact),
    Command(Command),
    Market,
    /// REST warmup backfill: replace the whole series (boxed — rare, large)
    BarSeed(Box<BarSeed>),
    /// a bar CLOSED — append to the series (lossless lane); inline (136 bytes, under `Event`'s), no box per bar
    BarClose(BarUpdate),
    /// L2/tick lanes — lossless, per-update strategy dispatch. They touch NO parity-gated OMS fold path, only the
    /// mounted strategy's tick handlers. A QUOTE and a TRADE ride inline: their 72 and 64 bytes are well inside the
    /// `Event` that sets the enum's size (the size guards below), so they cost no other message a byte and themselves
    /// no heap allocation on the feed's thread and free on the core's per tick; a book stays boxed.
    Quote(QuoteUpdate),
    Trade(TradeUpdate),
    Book(Box<BookUpdate>),
    /// Opt-in stuck-order watchdog tick: sweep orders stuck pre-ack past `submit_ack_timeout`.
    /// No payload; only enqueued when the watchdog is enabled.
    Watchdog,
    /// Feed-health status CHANGE — the disconnect/stale/recover signal a mounted strategy reacts
    /// to (`Strategy::on_feed_status`). Fired ONLY on a `StreamStatus` transition (a feed's
    /// stream-health machine → its `DataClientSink` boundary), so it adds no per-market-message
    /// traffic and touches NO OMS fold path. Boxed; NOT journaled (advisory telemetry).
    StreamStatus(Box<StreamStatusUpdate>),
    /// Per-side FLOW-TOXICITY update (RTDS wallet-toxicity guard) — the widen/cut signal a mounted
    /// market maker reacts to (`Strategy::on_flow_toxicity`). Fired at toxicity cadence by an aggregator
    /// over the wallet-attributed activity tape, NOT per market message, and touches NO OMS fold
    /// path. Boxed; NOT journaled. The twin of [`Ingest::StreamStatus`].
    Flow(Box<FlowUpdate>),
    /// A stream's DELAY LABEL changed (decision 0140): real-time, delayed or frozen, as the venue
    /// said for the data it sent. Fired only when the label is first known and on each CHANGE, never
    /// per market message, and it touches NO OMS fold: the core files it on every mount of that
    /// `(venue, symbol)` and in the table the submit path stamps an order from. The label is
    /// information, never a gate. Boxed; NOT journaled. The twin of [`Ingest::StreamStatus`].
    DataDelay(Box<DataDelayUpdate>),
    /// A venue's PUBLIC funding rate and next settlement time for one perpetual
    /// ([`FundingRateUpdate`], `vike_data::DataClientSink::funding`): market data, not an account's
    /// settlement. The core keeps a funding clock on every PAPER engine that holds the symbol and, when
    /// the venue rolls to the next settlement, books the one it passed as a journaled
    /// [`Event::Funding`] on that engine's own position; a live engine ignores it (its venue's own
    /// settlement events are its funding). Sent at the venue's cadence (about a second), never per
    /// trade, and it touches NO OMS fold itself. Boxed; NOT journaled (a replay re-applies the funding
    /// events the live core journaled instead). [`Ingest::venue_event`] answers `None`.
    FundingRate(Box<FundingRateUpdate>),
    /// A change to the SET of accounts the RUNNING core holds (decision 0169, slice S1: an engine is
    /// APPENDED; slice S2: one is STOPPED, never removed). A cold control message, sent once per account start by the tradehub's account
    /// watcher, never on the market path. Boxed so `Ingest` does not grow (the size guard below).
    ///
    /// ⚠ **Never serialized, never journaled, and LAST on purpose**: it carries a live engine, not
    /// data (`#[serde(skip)]`: serializing it is an error that cannot happen, because the core's
    /// `dispatch` journals nothing for it), and a variant added at the end moves no existing
    /// variant's index. A replay or a refold skips it. [`Ingest::venue_event`] answers `None`.
    #[serde(skip)]
    Accounts(Box<AccountChange>),
    /// A SANDBOXED strategy answered one hook of mount `mount_id` ([`MountReply`]): the intents its process
    /// sent back, applied by the core as that mount's own orders, through the drain every in-process mount's
    /// orders take (every gate, the tier, the loss budget, HALT). Sent by the mount's supervisor thread in
    /// `vike-tradehub-core`, once per answered hook, never on the market path. Boxed (the size guard below).
    ///
    /// ⚠ **Never serialized, never journaled, LAST on purpose**, as [`Ingest::Accounts`]: it carries a
    /// closure, not data (`#[serde(skip)]`), and the ORDERS it applies are journaled at the drain as every
    /// strategy order is, which is what a replay re-applies. [`Ingest::venue_event`] answers `None`.
    #[serde(skip)]
    MountReply(Box<MountReply>),
    /// A bar of a TRADE-COUNT series (`"60t"`, decision 0315) CLOSED at `close_ms`, its `n`th trade's time: the
    /// lossless lane, as [`Ingest::BarClose`]. A count bar has no fixed width to add to its open and [`Bar`] carries no
    /// close (an SDK row), so the close rides beside it; the core folds it on its own arm, so the time arm's code
    /// and [`BarUpdate`]'s bytes stay as they were (every time bar would write a close field). Not journaled, as
    /// no bar is. Last on purpose: no existing variant's one-byte tag moves.
    CountBarClose {
        update: Box<BarUpdate>,
        close_ms: i64,
    },
    /// A TRADE-COUNT series' whole history ([`Ingest::BarSeed`]'s), each bar's close in `closes`, index for index:
    /// [`Ingest::CountBarClose`]'s twin, so [`BarSeed`] and the time seed's arm stay as they were. Not journaled.
    CountBarSeed {
        seed: Box<BarSeed>,
        closes: Vec<i64>,
    },
    /// A perpetual's stored PERP METRICS read again by the host ([`PerpMetricSeed`], decision 0328, verdict 4): the rows
    /// a mount's `perp_metrics:VENUE:SYMBOL` input reads, sent on a cold timer (the tradehub's input refresher), never on
    /// the market path. Filed into every mount input of that perp, nothing else: it fills no order, moves no mark and
    /// steps no strategy. Boxed; NOT journaled (nothing of an input is), and [`Ingest::venue_event`] answers `None`. Last
    /// on purpose: no existing variant's one-byte tag moves.
    PerpMetricSeed(Box<PerpMetricSeed>),
    /// A BARS FILL (decision 0344): the closed bars of ONE series its feed lost to a reconnect, oldest first, fetched
    /// again by the gatewayhub's engine and handed on the lossless lane ([`Ingest::BarClose`]'s), so they land after
    /// every earlier close of the series and before every later one. The core folds each as a LATE bar (decision 0307
    /// item 7: its fills, history and price, no decision at its close; `vike_core`'s `CoreThread::fold_fill`) and
    /// replaces no bar it holds. Boxed (rare, a list); NOT journaled, as no bar is; [`Ingest::venue_event`] answers
    /// `None`. Last on purpose: no existing variant's one-byte tag moves.
    BarFill(Box<BarSeed>),
}

/// The rows of one perpetual's `kind=perp_metrics` series the host read again ([`Ingest::PerpMetricSeed`]): `rows`
/// ts-ascending, one per `ts` (each field from the producer that set it), every row newer than the last it sent and any
/// it re-read. The perp is named as the host opened its mount inputs (`vike_core::InputRead::key`'s instrument).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PerpMetricSeed {
    pub venue: Venue,
    pub symbol: Symbol,
    pub rows: Vec<vike_marketdata::PerpMetric>,
}

impl PerpMetricSeed {
    /// The perp these rows are of.
    #[inline]
    #[must_use]
    pub fn key(&self) -> InstrumentKey {
        InstrumentKey { venue: self.venue, symbol: self.symbol }
    }
}

/// The answer of a sandboxed strategy to ONE hook ([`Ingest::MountReply`]).
///
/// `apply` is type-erased because `Ingest` sits below the core: the core downcasts it to the one
/// type it applies (`vike_core::MountReplyIntents`, which writes the intents into that mount's own
/// `LiveBroker`) and REFUSES, with a note, a parcel of any other type, as it does an
/// [`AccountChange`] engine of another client type.
pub struct MountReply {
    /// The mount the hook ran on, as the core names it (`CoreHot::mount_ids`). The core drains the
    /// intents on the mount's OWN series, which is where every lane's drain sends a symbol-less intent of
    /// that mount (its own symbol on an undeclared mount, which hears no other; its own symbol on a
    /// declared one, whatever series dispatched), and the core's index of the mount's order ids keys on it
    /// whatever the lane.
    pub mount_id: MountId,
    /// The hook's `now` (the event time the strategy decided at), which the drain judges a lifetime by.
    pub now: i64,
    /// The hook was `on_bar` (its `now` is that bar's time): a mount whose file declares `fill = "close"`
    /// has these intents fill at that bar's close on a paper engine, as an in-process strategy's bar
    /// orders do (`vike_core::CoreConfig::mount_fills_at_close`).
    pub on_bar: bool,
    /// What the hook's `OrderBroker::now` answered: on a bar, that bar's CLOSE, which a trade-count bar's
    /// width alone gives and the core keeps no longer by the time the reply lands. A bar's intents are never
    /// born before it (`vike_core`'s `CoreThread::apply_mount_reply`).
    pub strategy_now: i64,
    /// The intents, type-erased; see the type's doc.
    pub apply: Box<dyn std::any::Any + Send>,
}

impl std::fmt::Debug for MountReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MountReply")
            .field("mount_id", &self.mount_id)
            .field("now", &self.now)
            .field("on_bar", &self.on_bar)
            .field("strategy_now", &self.strategy_now)
            .finish_non_exhaustive()
    }
}

/// A change to the set of engines a running core holds ([`Ingest::Accounts`]).
///
/// The engine travels as `Box<dyn Any + Send>` because `Ingest` is not generic over the core's client
/// type: the core downcasts it to the `Engine<C>` it was spawned over (production: `C =
/// Box<dyn ExecutionClient + Send>`) and REFUSES, with a note, a parcel of any other type. The
/// engine's index in the core is its attribution key for ever, so a change only ever APPENDS.
pub enum AccountChange {
    /// Append `engine` (built by the same code as a startup engine) with equity seed `seed`.
    AddEngine {
        /// The equity seed the core folds this engine against (`RuntimeConfig::seed_cash`).
        seed: f64,
        /// An `Engine<C>`, type-erased; see the type's doc.
        engine: Box<dyn std::any::Any + Send>,
        /// The account's trading-status facts from its start ([`TradingStatusFact::OrdersHeld`],
        /// [`TradingStatusFact::FirstBalancePending`]), folded in the SAME message as the append, before any mount
        /// follows the account onto the engine: sent behind it, they left one dispatch in which a mount that waited on
        /// the account's placeholder read `Active` (decision 0305). Each names the engine's own route key.
        facts: Vec<TradingStatusFact>,
    },
    /// STOP the account `not_running` names (decision 0169, slice S2), phase one: cancel its resting
    /// orders (and ONLY its own), tombstone its engine and list it as NOT RUNNING with `not_running`'s
    /// reason. Its client stays attached, so the venue's answers to those cancels still reach the
    /// engine; [`AccountChange::DetachEngine`] ends the session once they have. The engine is NOT removed:
    /// the list only grows, so every index stays the attribution key of what it wrote; a later start of
    /// the same account appends a new one.
    StopEngine {
        /// The account that stops: venue, label, route key and the reason it is listed with.
        not_running: crate::read_model::ArmingNotRunningView,
    },
    /// STOP, phase two: begin the detach of the client of the account `route_key` whose engine
    /// [`AccountChange::StopEngine`] tombstoned (the lease closes on the link's own thread; nothing joins
    /// on the fold). Sent by the caller once the account's orders are terminal, or a bound has passed.
    DetachEngine {
        /// The route key of the stopped account.
        route_key: AccountRef,
    },
    /// **MOUNT the strategies the boot DEACTIVATED** because their account's venue was not connected (owner
    /// 2026-11-14: a strategy trades only on a connected venue; decision 0156's 2026-11-14 amendment), now that the
    /// account's engine has joined: sent right behind its [`AccountChange::AddEngine`], on the same FIFO. Each is
    /// mounted as a runtime mount is (the same engine resolution, inputs, legs and state load), and none is written
    /// to the runtime-mount topology: it is the profile's mount, which the next boot builds again.
    AddMounts {
        /// A `Vec<vike_core::Mount>`, type-erased as [`AccountChange::AddEngine`]'s engine is.
        mounts: Box<dyn std::any::Any + Send>,
    },
    /// **A price-only venue's feed now dials another NETWORK** (decision 0314: Hyperliquid's price-only feed moved to
    /// the main network beside its first `live` account): the core's `PriceOnlyConfig::price_source` row for `venue`
    /// becomes `tier`, so the margin call and the drawdown latch judge an engine against the network its prices now
    /// come from. Config, not state, like the rest of this enum: never journaled, and the next boot derives the row
    /// from the feed it wires. Cold, once per move.
    PriceSource {
        /// The venue whose feed moved (`PriceOnlyConfig::price_source` keys its row by it).
        venue: Venue,
        /// The tier whose network the venue's feed dials now.
        tier: vike_model::AccountTier,
    },
}

impl AccountChange {
    /// An [`AccountChange::AddEngine`] over `engine`, whatever its client type, with no status facts.
    #[must_use]
    pub fn add_engine<C: ExecutionClient + Send + 'static>(
        seed: f64,
        engine: Engine<C>,
    ) -> AccountChange {
        AccountChange::AddEngine { seed, engine: Box::new(engine), facts: Vec::new() }
    }
}

impl std::fmt::Debug for AccountChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccountChange::AddEngine { seed, facts, .. } => f
                .debug_struct("AddEngine")
                .field("seed", seed)
                .field("facts", facts)
                .finish_non_exhaustive(),
            AccountChange::StopEngine { not_running } => {
                f.debug_struct("StopEngine").field("not_running", not_running).finish()
            }
            AccountChange::DetachEngine { route_key } => {
                f.debug_struct("DetachEngine").field("route_key", route_key).finish()
            }
            AccountChange::AddMounts { .. } => f.debug_struct("AddMounts").finish_non_exhaustive(),
            AccountChange::PriceSource { venue, tier } => {
                f.debug_struct("PriceSource").field("venue", venue).field("tier", tier).finish()
            }
        }
    }
}

/// One venue event that came over a gateway's trade link, and the ring position it held there
/// ([`Ingest::GatewayEvent`]).
///
/// `route_key` names the ACCOUNT whose ring the cursor belongs to, the core's typed account key (written
/// as its word: the bare venue id for a venue's default account, the bytes the interned text wrote). It
/// rides the record because the sender's own route key is `None` for exactly
/// that default account, and because the engine an event folds into is NOT a safe stand-in for the
/// ring it came from (an event the router cannot attribute still advanced its ring). The
/// producer, which owns the link, knows it.
///
/// The event names its order by its KEY in the core's session table (decision 0317, plan D's N5″-5): the gateway
/// reader puts it there on its own thread, so the core folds the answer by key and parses nothing.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GatewayEvent {
    pub event: Event,
    pub route_key: AccountRef,
    pub cursor: EventRingCursor,
}

/// One transition of an account's TRADE LINK ([`Ingest::TradeLink`]).
///
/// `route_key` names the account exactly as [`GatewayEvent::route_key`] does (the bare venue id for
/// a venue's default account), and is what the core matches against each engine's own route key;
/// `venue` is the account's venue, typed where the producer names it (serde: its word, as the text it
/// replaced), and read only for the operator's log.
/// `up == false` is the link going down, `up == true` the link re-established; the producer fires
/// one message per transition and never repeats a state. `at_timestamp_ms` is the producer's wall clock at
/// the transition, for the operator's log; the core counts the watchdog's resumed interval on its
/// own dispatch clock, the clock every order's `created_ms` was stamped with.
///
/// ⚠ **A producer owes its INITIAL link state, not only its transitions.** `ExecLink` is not
/// journaled, so a core that starts or restores holds an EMPTY link map and presumes every link
/// up. A client that connects (or first dials) while the link is down must therefore send
/// `up: false` at attach, before the core's first stuck-order sweep can see an order of the
/// restored snapshot (its `created_ms` is old, so the ladder would confirm and then reject an
/// order that may rest at the venue, with the link still down). "One message per transition"
/// counts the attach as the transition from "unknown" to the client's current state. The same
/// debt exists for the dead-man's trade-link `StreamStatus`: a source that starts down and
/// discloses nothing opens no window.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TradeLinkUpdate {
    pub route_key: AccountRef,
    pub venue: Venue,
    pub up: bool,
    pub at_timestamp_ms: i64,
}

/// One fact for the core's trading status ([`Ingest::TradingStatusFact`], decision 0305) that only the host
/// knows. `route_key` names the account as [`TradeLinkUpdate::route_key`] does; a key no running engine
/// carries is said and ignored. A producer sends a transition only, and owes its INITIAL state (nothing
/// is journaled, so a restarted core starts with none of these facts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TradingStatusFact {
    /// The HALT sentinel file is present (`engaged`) or not, process-wide (the tradehub's mirror of it).
    HaltFile { engaged: bool },
    /// The account runs with its orders held (`vike_model::ArmingBlock::OrdersHeld`), from its start.
    OrdersHeld { route_key: AccountRef },
    /// The gatewayhub's path to the account's venue went down or came back (the tradehub's path watch), at `at_ms`
    /// on the producer's wall clock: a path back up makes the account wait for a reconcile pass begun after it.
    VenueLink { route_key: AccountRef, up: bool, at_ms: i64 },
    /// The account's trade link may have LOST events (a new gatewayhub epoch, a ring that no longer holds the client's
    /// cursor, a seq the stream skipped, a pass the gatewayhub asked for: a bridge's resync, a venue session
    /// re-established), at `at_ms` on the producer's wall clock: the account waits for a reconcile
    /// pass begun after it, which the producer asks for right behind this fact. A resume the ring served lost nothing
    /// and sends none.
    EventsMissed { route_key: AccountRef, at_ms: i64 },
    /// The account's first reconcile pass is owed (decision 0246); the pass itself clears it.
    FirstBalancePending { route_key: AccountRef },
}

impl Ingest {
    /// The venue [`Event`] this message carries, if it carries one: [`Ingest::Event`] and
    /// [`Ingest::GatewayEvent`] alike.
    ///
    /// The ONE place that answers "is this message a venue event?" for the readers of a journal
    /// (the tearsheet's fills, the boot restore's crash-tail facts, the execution stream's foreign fills). It is
    /// EXHAUSTIVE on purpose: a variant added to [`Ingest`] must be classified here, where a `_ =>`
    /// would have dropped it from every reader without a sound.
    pub fn venue_event(&self) -> Option<&Event> {
        match self {
            Ingest::Event(e) => Some(e),
            Ingest::GatewayEvent(g) => Some(&g.event),
            Ingest::TradeLink(_)
            | Ingest::TradingStatusFact(_)
            | Ingest::Command(_)
            | Ingest::Market
            | Ingest::BarSeed(_)
            | Ingest::BarClose(_)
            | Ingest::CountBarClose { .. }
            | Ingest::CountBarSeed { .. }
            | Ingest::Quote(_)
            | Ingest::Trade(_)
            | Ingest::Book(_)
            | Ingest::Watchdog
            | Ingest::StreamStatus(_)
            | Ingest::Flow(_)
            | Ingest::DataDelay(_)
            | Ingest::FundingRate(_)
            | Ingest::Accounts(_)
            | Ingest::MountReply(_)
            | Ingest::PerpMetricSeed(_)
            | Ingest::BarFill(_) => None,
        }
    }

    /// [`Self::venue_event`], owned: what a test reading a bridge's lane takes, a keyed send (plan D's N5″-3) as its
    /// event, so no reader drops one without a sound.
    pub fn into_venue_event(self) -> Option<Event> {
        match self {
            Ingest::Event(e) => Some(e),
            Ingest::GatewayEvent(g) => Some(g.event),
            // No other variant carries one: `Self::venue_event`'s exhaustive match is the classification.
            other => {
                debug_assert!(other.venue_event().is_none(), "classified in venue_event, not here");
                None
            }
        }
    }
}

// ⚠ SIZE GUARDS (plan idea I-20): `Ingest::Event(Event)` is the dominant hot-path variant and is
// deliberately NOT boxed, so a move of an `Ingest` is a move of an `Event`. MEASURED 2026-10-10
// on the latency box (x86_64 Linux, rustc 1.97.1): `size_of::<Ingest>() == size_of::<Event>() == 168`. The
// comment above this enum used to say "240-byte move" and nobody noticed it was stale for as long
// as it was, which is what these two lines are for: a field added to `Event` or to any `Ingest`
// variant that grows the move past the bound stops the build HERE, where the person who grew it
// has to either shrink it (box the new field) or raise the bound and say what the p99 gate
// (`crates/vike-core/tests/runtime_latency.rs`) made of it. The bound is the measured size, not a
// guess, and not a ceiling with headroom: headroom is how a 168-byte move becomes a 240-byte one.
// 64-bit only: the sizes are not claimed for other pointer widths.
// 200 since PR 7: `OrderFilled` carries two 40-byte `OrderClientId`s, 16 bytes more each than the `String`s they
// replaced; F0 on the integrated branch measured the core and the simulator lower with them than with the `String`s
// (no allocation per id), and the latency gate runs in its CI.
// 224 since the typed trade id: a paper book's id is its order's 40-byte `OrderClientId` and its count (48 bytes, 24
// more than the text it replaced) instead of a heap text per fill; F0 measured the core rows 29-33 instr/bar lower and
// the simulator's single-symbol row 1 higher, by code layout (none of its lines changed), and the latency gate passed.
// 232 since `#[repr(u8)]` (the typed account key): the one-byte tag sits before the `Event` instead of inside its
// niche, 8 bytes more than `Event` itself; it is what keeps the per-message variant test a one-byte compare.
// 160 and 152 since N5″-5 (measured on the CI box, x86_64 Linux): every order an event names is its 16-byte
// `OrderIdKey`, not a 40-byte `OrderClientId`, and a paper trade id is the key and its count (32 bytes, not 48).
#[cfg(target_pointer_width = "64")]
const _: () =
    assert!(std::mem::size_of::<Ingest>() <= 160, "Ingest grew past its measured 160 bytes");
#[cfg(target_pointer_width = "64")]
const _: () =
    assert!(std::mem::size_of::<Event>() <= 152, "Event grew past its measured 152 bytes");
// The refusal records, 40 bytes (a cancel refusal, which has no denial, 32) since 4c step 2 (SPEC_NO_TEXT §5, measured
// on the latency box): the key, the time, the cause or denial and the error's 8 bytes (a box then, a `vike_errors::NestedError`
// handle since, its generation the `Option`'s niche), no words (88 and 80 with them). Under `Event`'s
// 152, so they do not set its size; a field put back grows every refusal's move.
#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::size_of;
    use vike_model::events::{
        OrderCancelRejected, OrderCanceled, OrderDenied, OrderModifyRejected, OrderRejected,
    };
    assert!(size_of::<OrderRejected>() <= 40, "OrderRejected grew past its measured 40 bytes");
    assert!(size_of::<OrderCancelRejected>() <= 32, "OrderCancelRejected grew past its 32 bytes");
    assert!(size_of::<OrderModifyRejected>() <= 40, "OrderModifyRejected grew past its 40 bytes");
    assert!(size_of::<OrderDenied>() <= 40, "OrderDenied grew past its measured 40 bytes");
    // 56 since journal format 47: the venue's final filled quantity (`OrderCanceled::filled_qty`, an `Option<f64>`),
    // still far under `Event`'s 152, so no message's move grew
    assert!(size_of::<OrderCanceled>() <= 56, "OrderCanceled grew past its 56 bytes");
};
// The inline closed bar (`Ingest::BarClose`, unboxed since the once-vs-per-bar study: the box was one allocation and one
// free per live bar, 128 instr/bar on `core-msg`): 136 bytes, under `Event`'s, so it does not set the enum's size either.
// A field that grows it past `Event` would grow EVERY message's move: box it again, or measure first. Its series number
// (`BarUpdate::lane`, a `u32`) took 4 of the 7 padding bytes its other fields' 129 bytes left.
#[cfg(target_pointer_width = "64")]
const _: () =
    assert!(std::mem::size_of::<BarUpdate>() <= 136, "BarUpdate grew past its measured 136 bytes");
// The inline quote (`Ingest::Quote`, unboxed since the tick study's tail): 72 bytes, so it never sets the enum's size.
// A field that grows it past `Event` would grow EVERY message's move: box it again, or measure first. Its pair number
// (`QuoteUpdate::lane`, a `u32`) took 4 of the 7 padding bytes beside the venue's byte.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    std::mem::size_of::<QuoteUpdate>() <= 72,
    "QuoteUpdate grew past its measured 72 bytes"
);
// The inline trade (`Ingest::Trade`, unboxed as the quote is: the box was one allocation on the feed's thread and one
// free on the core's per print): 64 bytes, the same rule.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    std::mem::size_of::<TradeUpdate>() <= 64,
    "TradeUpdate grew past its measured 64 bytes"
);

/// A per-side FLOW-TOXICITY update on the control lane. Routed by EXACT `(venue, symbol)` like
/// [`StreamStatusUpdate`] (the toxic tape's `asset` IS the mounted token), carrying the
/// [`FlowToxicity`] the `on_flow_toxicity` hook receives. `(venue, symbol)` typed where the names entered, as
/// [`QuoteUpdate`]'s; serde writes their words, as before.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FlowUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    pub flow: FlowToxicity,
}

/// A feed-health status CHANGE on the control lane, routed to the strategy mounted on
/// `(venue, symbol)`, carrying the [`FeedStatus`] its `on_feed_status` hook receives. `stream`
/// names the lane as the data verbs do ([`StreamWord::Bars`] for a bar stream, [`StreamWord::Lane`]
/// for a tick lane; the CEX tick pumps' own link disclosure stamps [`StreamWord::TickLink`], which
/// names their socket, not a lane). Dispatch routes
/// the status to the strategy by `(venue, symbol)`, but ⚠ **`stream` is LOAD-BEARING for the core's
/// connection-state dead-man**: it names the SOURCE of the disclosure
/// (`vike_venues::link_deadman::DeadManLinkSource::of`), and the latch keeps one window per source, so a
/// `Live` closes only the window of the source whose word it carries. Two words are RESERVED for the
/// hub links ([`StreamWord::TradeLink`], [`StreamWord::StrategyLink`]); every other word
/// is the venue's own socket. A producer owes a closing `Live` under the SAME word as each
/// `Disconnected`, and nothing between producer and core may rewrite, normalize or coalesce the field.
/// All three names are typed where they entered (the core parses none); serde writes their words, as before.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StreamStatusUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    pub stream: StreamWord,
    pub status: FeedStatus,
}

/// A stream's delay-label CHANGE on the control lane (decision 0140), routed by EXACT
/// `(venue, symbol)` like [`StreamStatusUpdate`]. `stream` names the lane as the data verbs do
/// (`quotes`, `1m`, …) — diagnostics only; the core files the label per `(venue, symbol)`,
/// because an order is priced off its symbol, not off one lane. Typed as [`StreamStatusUpdate`]'s.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DataDelayUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    pub stream: StreamWord,
    pub delay: StreamDelay,
}

/// A venue's public funding rate for one perpetual on the tick lane ([`Ingest::FundingRate`]), routed by
/// EXACT `(venue, symbol)` like [`StreamStatusUpdate`]: the symbol is the series symbol the core keys
/// the engine's position by. `funding` is the feed's row verbatim (`rate` per `interval_ms`, `next_timestamp`
/// the settlement the rate applies to). Typed as [`StreamStatusUpdate`]'s.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FundingRateUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    pub funding: FundingRate,
}

/// L1 quote update on the tick lane. Carries (venue, symbol) explicitly — `TickQuote.symbol`
/// is empty on single-symbol paths and there is no venue on the tick itself — TYPED where the names
/// entered (the feed's sink, a bridge's pump), as a bar's [`SeriesKey`] is: the core compares no text
/// per quote and frees no name. Serde writes the two as their words, as before (`Ingest::Quote` is not
/// journaled either way).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QuoteUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    pub quote: TickQuote,
    /// The pair's number on its core's tick lane (the module doc), [`TickLaneNo::NONE`] from a producer that asks
    /// none. Not serialized; it sits in the padding beside `venue` (the size guard below).
    #[serde(skip)]
    pub lane: TickLaneNo,
}

/// Executed-trade update on the tick lane. (venue, symbol) explicit and typed — see [`QuoteUpdate`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TradeUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    pub trade: TickTrade,
    /// The pair's number on its core's tick lane, as [`QuoteUpdate::lane`].
    #[serde(skip)]
    pub lane: TickLaneNo,
}

/// L2 book update on the tick lane. `L2Book` carries neither venue/symbol nor a ts, so both
/// ride the wrapper, typed as [`QuoteUpdate`]'s; the dispatch clock stamps `now`.
///
/// **The book rides behind an [`Arc`], NOT by value.** A venue pump keeps ONE standing book and
/// folds each depth delta into it; by value, every delta deep-cloned two whole `BTreeMap`s (up to
/// a 1000-level binance seed) and paid the matching drop on the core thread the `p99 < 10µs` gate
/// measures. With an `Arc` the send is a refcount bump; a pump mutates its own copy through
/// [`Arc::make_mut`], so it deep-clones ONLY while a consumer still holds the previous handle, on
/// the PUMP thread. The backtest's twin is `crates/vike-marketdata/src/orderbook/seq.rs`'s `apply_book_event`
/// (through `Rc::make_mut`, from `crates/vike-simulator/src/engine/run_ticks.rs`).
///
/// SERDE (the `Ingest` derive is all-or-nothing, though `Ingest::Book` is not journaled): `book`
/// goes through the `book_serde::{serialize_book, de_book}` pair, which call `L2Book`'s OWN impls, so
/// the bytes equal a bare book's and no `serde/rc` feature is needed (the workspace does not
/// enable it). Pinned by `arc_book_field_serializes_exactly_like_a_bare_book`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BookUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    #[serde(
        serialize_with = "book_serde::serialize_book",
        deserialize_with = "book_serde::de_book"
    )]
    pub book: Arc<L2Book>,
    /// The pair's number on its core's tick lane, as [`QuoteUpdate::lane`].
    #[serde(skip)]
    pub lane: TickLaneNo,
}

/// **A pair's NUMBER on one core's tick lane** ([`QuoteUpdate::lane`], [`TradeUpdate::lane`], [`BookUpdate::lane`]):
/// dense from 0, handed out once per `(venue, symbol)` by the lane's [`TickLanes`] ([`TickSender::pair_no`]), the same
/// through every clone of that core's [`TickSender`]. Only a registry mints one (the field is private). The core
/// files its tick row of a pair at the pair's number and checks a stamped tick's names against the row's
/// (`vike_core`'s `CoreThread::tick_row`): a number decides how fast a tick finds its row, never which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickLaneNo(u32);

impl TickLaneNo {
    /// No number: the core finds the row by its names. What `Default` and a deserialized tick give.
    pub const NONE: TickLaneNo = TickLaneNo(u32::MAX);

    /// The number as an index into the core's tick rows (`u32::MAX` for [`Self::NONE`], past any table).
    #[inline]
    #[must_use]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

impl Default for TickLaneNo {
    fn default() -> Self {
        TickLaneNo::NONE
    }
}

/// **The pair numbers of one core's tick lane** ([`TickLaneNo`]): every `(venue, symbol)` a producer or the core asked
/// about, at the number it was handed, never removed. One per core channel (`vike_core`'s `CoreHandle`), shared by
/// every clone of its [`TickSender`] and by the core, which files its tick rows in this order; asked once per pair per
/// producer, never per tick.
///
/// It also carries the core's word on which pairs' L2 books NOTHING on the core reads ([`Self::book_unheard`]), so a
/// producer that folds a book for the core alone keeps it instead of sending it.
#[cfg(feature = "runtime")]
#[derive(Default)]
pub struct TickLanes {
    keys: Mutex<
        indexmap::IndexSet<InstrumentKey, std::hash::BuildHasherDefault<vike_marketdata::WordHash>>,
    >,
    /// The pairs whose books no reader on the core takes, as the core last planned them ([`Self::set_book_unheard`]).
    unheard_books: Mutex<
        std::collections::HashSet<
            InstrumentKey,
            std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
        >,
    >,
    /// Whether [`Self::unheard_books`] holds any pair: while it holds none a book's ask is this one load.
    any_unheard_book: std::sync::atomic::AtomicBool,
}

#[cfg(feature = "runtime")]
impl TickLanes {
    /// `key`'s number, handed out on first sight: one lock and one insert.
    pub fn number(&self, key: InstrumentKey) -> TickLaneNo {
        let mut keys = self.keys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        u32::try_from(keys.insert_full(key).0).map_or(TickLaneNo::NONE, TickLaneNo)
    }

    /// The pair handed number `no`, `None` past the last one handed out: what the core files a row of in order.
    pub fn key(&self, no: usize) -> Option<InstrumentKey> {
        let keys = self.keys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        keys.get_index(no).copied()
    }

    /// **Whether nothing on the core reads `key`'s L2 books**, as the core said last ([`Self::set_book_unheard`]):
    /// `false` until it says so, and again after [`Self::hear_every_book`].
    pub fn book_unheard(&self, key: InstrumentKey) -> bool {
        self.any_unheard_book.load(std::sync::atomic::Ordering::Acquire)
            && self
                .unheard_books
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(&key)
    }

    /// The core's word on `key`'s books, said where it plans the pair's tick row (cold): `unheard` when no reader on the
    /// core takes them.
    pub fn set_book_unheard(&self, key: InstrumentKey, unheard: bool) {
        use std::sync::atomic::Ordering;
        if !unheard && !self.any_unheard_book.load(Ordering::Acquire) {
            return;
        }
        let mut set = self.unheard_books.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if unheard {
            set.insert(key);
        } else {
            set.remove(&key);
        }
        self.any_unheard_book.store(!set.is_empty(), Ordering::Release);
    }

    /// Every pair's books heard again until the core plans its row anew: what the core says where its plans move.
    pub fn hear_every_book(&self) {
        let mut set = self.unheard_books.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        set.clear();
        self.any_unheard_book.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// The whole history of one bar series (a REST warmup), its names typed where they entered ([`SeriesKey`]): three
/// fields, so its serde is the three words the `String`s wrote, and [`Self::key`] the series.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BarSeed {
    pub venue: Venue,
    pub symbol: Symbol,
    pub interval: BarInterval,
    pub bars: Vec<Bar>,
}

impl BarSeed {
    /// The series this seed is of.
    #[inline]
    #[must_use]
    pub fn key(&self) -> SeriesKey {
        SeriesKey {
            instrument: InstrumentKey { venue: self.venue, symbol: self.symbol },
            interval: self.interval,
        }
    }
}

/// One closed bar of a series, its names typed where they entered ([`SeriesKey`]): three fields, as [`BarSeed`]'s.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BarUpdate {
    pub venue: Venue,
    pub symbol: Symbol,
    pub interval: BarInterval,
    pub bar: Bar,
    /// The QUOTE SIDES of the bar's window (the bid's and the ask's path), folded by the node from
    /// the venue's quotes (the cTrader and Polymarket synthesizer, and `vike_tradehub_core`'s
    /// `CoreLaneSink` beside every venue candle), handed to the paper book with the bar
    /// (`ExecutionClient::on_bar_sides`, decision 0285); `None` where no quote came, and skipped on
    /// the wire then, so every journal written before the field replays byte for byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sides: Option<Box<BarSides>>,
    /// The bar's series number on its core's bar lane (the module doc), [`SeriesLaneNo::NONE`] from a producer that
    /// asks none. Not serialized, so the bytes above stay as they were; it sits in the struct's padding (the size
    /// guard above).
    #[serde(skip)]
    pub lane: SeriesLaneNo,
}

/// **A series' NUMBER on one core's bar lane** ([`BarUpdate::lane`]): dense from 0, handed out once per series key
/// by the lane's [`SeriesLanes`] ([`BarSender::series_no`]), the same through every clone of that core's
/// [`BarSender`]. Only a registry mints one (the field is private), so a producer stamps a number its lane handed
/// out or [`Self::NONE`]. The core checks a numbered bar's key against the key it filed the number under and folds
/// any other by its key (`vike_core`'s `CoreThread::bar_series_id`): a number never routes a bar to another series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesLaneNo(u32);

impl SeriesLaneNo {
    /// No number: the core finds the series by its key. What `Default` and a deserialized bar give.
    pub const NONE: SeriesLaneNo = SeriesLaneNo(u32::MAX);

    /// The number as an index into the core's lane table (`u32::MAX` for [`Self::NONE`], past any table).
    #[inline]
    #[must_use]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

impl Default for SeriesLaneNo {
    fn default() -> Self {
        SeriesLaneNo::NONE
    }
}

/// **The series numbers of one core's bar lane** ([`SeriesLaneNo`]): every series key a producer asked about, at the
/// number it was handed, never removed. One per core channel (`vike_core`'s `CoreHandle`, and
/// [`market_data_channel`]'s own), shared by every clone of its [`BarSender`]; asked once per series per producer,
/// never per bar.
#[cfg(feature = "runtime")]
#[derive(Default)]
pub struct SeriesLanes(
    Mutex<indexmap::IndexSet<SeriesKey, std::hash::BuildHasherDefault<vike_marketdata::WordHash>>>,
);

#[cfg(feature = "runtime")]
impl SeriesLanes {
    /// `key`'s number, handed out on first sight: one lock and one insert.
    pub fn number(&self, key: SeriesKey) -> SeriesLaneNo {
        let mut keys = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        u32::try_from(keys.insert_full(key).0).map_or(SeriesLaneNo::NONE, SeriesLaneNo)
    }
}

impl BarUpdate {
    /// The series this bar is of.
    #[inline]
    #[must_use]
    pub fn key(&self) -> SeriesKey {
        SeriesKey {
            instrument: InstrumentKey { venue: self.venue, symbol: self.symbol },
            interval: self.interval,
        }
    }
}

/// One bar series as the snapshot exposes it: closed bars behind an `Arc` (pointer-copy
/// per snapshot; the Vec is rebuilt only on a bar CLOSE — ~1/minute) + the small forming
/// bar copied per publish. The GUI converts to its render model at this boundary.
#[derive(Debug, Clone, Default)]
pub struct BarSeries {
    pub closed: Arc<Vec<Bar>>,
    pub forming: Option<Bar>,
}

/// Latest price tick of one instrument — the live-feed seam. Which SLOT it fills downstream
/// depends on the publish verb: [`MarketSender::publish`] carries the venue's REAL mark price
/// (the `PriceBoard` MARK slot), [`MarketSender::publish_bar_close`] a kline feed's candle-close
/// snapshot (the BAR-CLOSE slot). Its instrument is TYPED where the tick entered ([`InstrumentKey`]: the venue
/// and the interned symbol), so the core files it with no word read; in memory only, no serde.
#[derive(Debug, Clone)]
pub struct MarketTick {
    pub key: InstrumentKey,
    pub price: f64,
    pub timestamp: i64,
}

/// Per-symbol latest-wins slots + the shared marker state. `marker_in_flight` lives under the
/// same lock as the slots so the slot-write/marker-send decision is atomic.
#[cfg(feature = "runtime")]
#[doc(hidden)]
pub struct MarketConflation {
    #[doc(hidden)]
    pub state: Mutex<MarketConflationState>,
    #[doc(hidden)]
    pub drops: AtomicU64,
}

#[cfg(feature = "runtime")]
#[derive(Default)]
#[doc(hidden)]
pub struct MarketConflationState {
    /// instrument -> freshest REAL-mark tick; insertion-ordered drain. Every slot map here is hashed by the key's
    /// venue byte and its symbol's stored hash (`vike_marketdata::WordHash`), no text read: each key is an
    /// instrument this process subscribed.
    #[doc(hidden)]
    pub slots: indexmap::IndexMap<
        InstrumentKey,
        MarketTick,
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    >,
    /// instrument -> freshest candle-close tick — a SEPARATE slot map from `slots` so a
    /// 1s-cadence real-mark stream can never conflate away a kline feed's bar-close tick for the
    /// same symbol (the two feed different `PriceBoard` slots downstream)
    #[doc(hidden)]
    pub bar_close_slots: indexmap::IndexMap<
        InstrumentKey,
        MarketTick,
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    >,
    /// instrument -> freshest `(bid, ask, timestamp)` TOP of book the node's price tap hands the core for a
    /// symbol whose engine hears no tick of it (decision 0208): filed as a side-aware QUOTE, never in the mark
    /// slot, so a position there is valued at the bid (long) or the ask (short), never at the mid (owner,
    /// 2026-11-15). A slot map of its own, so a real-mark stream never conflates it away.
    #[doc(hidden)]
    pub top_slots: indexmap::IndexMap<
        InstrumentKey,
        (f64, f64, i64),
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    >,
    /// the series (its typed [`SeriesKey`]) -> freshest FORMING bar (intrabar updates conflate;
    /// closes ride the lossless BarClose lane)
    #[doc(hidden)]
    pub forming: indexmap::IndexMap<
        SeriesKey,
        Bar,
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    >,
    /// at most ONE marker is ever queued; the core clears it when it drains the slots
    #[doc(hidden)]
    pub marker_in_flight: bool,
}

/// Producer half of the market-data conflation lane (Clone per feed thread).
#[cfg(feature = "runtime")]
#[derive(Clone)]
pub struct MarketSender {
    #[doc(hidden)]
    pub inner: Arc<MarketConflation>,
    #[doc(hidden)]
    pub ingest: mpsc::Sender<Ingest>,
}

/// Lossless bar lane (REST seed + closed klines) — a missed close is a series hole, so
/// these back-pressure the feed thread instead of conflating.
#[cfg(feature = "runtime")]
#[derive(Clone)]
pub struct BarSender {
    #[doc(hidden)]
    pub ingest: mpsc::Sender<Ingest>,
    /// The lane's series numbers ([`Self::series_no`]): one registry per core channel, shared by every clone.
    #[doc(hidden)]
    pub lanes: Arc<SeriesLanes>,
}

/// Lossless L2/tick lane. Unlike [`MarketSender`] (latest-wins mark conflation),
/// each quote/trade/book update is a DISTINCT event a strategy may act on, so these back-pressure
/// the feed rather than conflate — mirroring [`BarSender`]'s lossless discipline.
#[cfg(feature = "runtime")]
#[derive(Clone)]
pub struct TickSender {
    #[doc(hidden)]
    pub ingest: mpsc::Sender<Ingest>,
    /// The lane's pair numbers ([`Self::pair_no`]): one registry per core channel, shared by every clone.
    #[doc(hidden)]
    pub lanes: Arc<TickLanes>,
}

/// Lossless exec-event lane for venue tasks (async or blocking contexts).
#[cfg(feature = "runtime")]
#[derive(Clone)]
pub struct EventSender {
    #[doc(hidden)]
    pub ingest: mpsc::Sender<Ingest>,
    /// **WHICH ACCOUNT the producer behind this handle speaks for** — set by [`EventSender::routed`] at
    /// the MOUNT, `None` on every handle the core hands out. A venue adapter cannot answer that (it holds
    /// one credential set and stamps the canonical venue id), so without it `vike_core`'s router cannot
    /// tell two accounts' account-wide payloads apart; the mount knows, so the answer is attached there
    /// rather than taught to every bridge. A default account's handle carries its key too (the link
    /// history names the account by it); only the stamp skips it.
    #[doc(hidden)]
    pub route_key: Option<AccountRef>,
    /// **The core's session table, by its RENDER face** (decision 0317 as amended 2026-12-02, 2026-12-28 and
    /// 2026-12-29): the table every event sent through this handle names its order in, so a producer (the gateway
    /// link's reader) puts a key of the CORE's table into the event on its own thread, having opened the face by the
    /// table's own type (`vike_order_sessions::OrderSessions::of_face`). Set by the core's handle (`vike_core`'s
    /// `CoreHandle::event_sender`) or by the host itself. `None` on a sender with no core behind it
    /// ([`event_channel`]): its producer's events carry keys of its own table (a gateway daemon's).
    #[doc(hidden)]
    pub sessions: Option<Arc<dyn vike_model::orders::client_id::OrderSessionsRender>>,
    /// **How many times the receiver lost what this lane brought it before anyone read it**, shared by every clone:
    /// a gatewayhub account ring that evicted events its client never read, or a client that opened with a cursor the
    /// ring evicted past (`crates/vike-gatewayhub/src/trade/session.rs`'s `forget_unread` counts it up). A producer
    /// that sends a replayed fact ONCE (`crates/vike-bridge-core/src/exec_actor.rs`'s `run_loop`, its gap-sentinel)
    /// sends it again once this moved: that redelivery is what brings back a fill that fell out. A core's lane never
    /// moves it.
    #[doc(hidden)]
    pub lost_unread: Arc<AtomicU64>,
}

/// A raw `EventSender` + ingest receiver with NO core thread behind it (the core-thread twin is
/// `CoreHandle::event_sender`).
///
/// Two users. Venue-adapter integration tests use it to observe exactly what a client pushes into
/// the ingest lane. And a process that HOSTS venue adapters but runs no core — the gateway daemon,
/// whose bridges emit into the receiver this returns and whose trade sessions relay each `Ingest`
/// over the wire to the one process that does run a core — builds its senders here: that is a
/// production use of the function, not only a test fixture.
#[cfg(feature = "runtime")]
pub fn event_channel(capacity: usize) -> (EventSender, mpsc::Receiver<Ingest>) {
    let (tx, rx) = mpsc::channel(capacity);
    (EventSender { ingest: tx, route_key: None, sessions: None, lost_unread: Arc::default() }, rx)
}

/// A `(BarSender, MarketSender)` pair + the ingest receiver behind them, with NO core thread — the
/// bar/market-lane twin of [`event_channel`]. A live market-data feed impl (or its test) can push
/// closed bars / forming updates / ticks and observe exactly what lands on the ingest lane. Both
/// senders share one ingest channel, as `spawn_core` hands the core's single ingest to
/// `bar_sender()`/`market_sender()`. Today's venue feeds implement `vike_data::DataClient` against
/// the sink seam and call this nowhere; the gateway daemon's credentialed data sessions (which host
/// feeds but no core) are the production caller it is kept for, with [`event_channel`] as its
/// twin.
#[cfg(feature = "runtime")]
pub fn market_data_channel(capacity: usize) -> (BarSender, MarketSender, mpsc::Receiver<Ingest>) {
    let (tx, rx) = mpsc::channel(capacity);
    let market = MarketSender {
        inner: Arc::new(MarketConflation {
            state: Mutex::new(MarketConflationState::default()),
            drops: AtomicU64::new(0),
        }),
        ingest: tx.clone(),
    };
    let bars = BarSender { ingest: tx, lanes: Arc::default() };
    (bars, market, rx)
}

mod book_serde;

#[cfg(feature = "runtime")]
mod senders;

#[cfg(test)]
mod event_channel_tests;

#[cfg(test)]
mod serde_tests;

#[cfg(test)]
mod order_intent_tests;

#[cfg(test)]
mod conflation_tests;
