//! `TradingStatus`: the [`TradingState`] one route's orders are judged at, and WHY it is not `Active`
//! ([`TradingStatusCause`]), the one status every producer of "this account is not alive" hands a strategy
//! and the gate alike. Beside it, [`NotActivePolicy`]: what a mount asks the core to do for it while its
//! status is not `Active`.
//!
//! The ladder is not widened: "not running" and "no link" are CAUSES of `Reducing` or `Halted`, never new
//! steps, so `TradingState::strictness` stays the one comparison of states. A cause's step, its scope and
//! the way it lifts are DERIVED from the variant ([`TradingStatusCause::fixed_state`],
//! [`TradingStatusCause::scope`], [`TradingStatusCause::lifts`]), never stored beside it, and a status
//! holds its invariant by construction: its fields are private, [`TradingStatus::new`] refuses a cause at a
//! step it does not stand at, and a deserialized status passes the same check. A cause this build does not
//! know (a newer node's) is read as [`TradingStatusCause::Unknown`] at the step it was said: the state is
//! never lost with it.
//!
//! Vocabulary only: the predicate that judges an order against a status is vike-execution's
//! (`vike_risk::trading_status_admits`), and the producer is vike-core's status cache (step 2 of the
//! trading-status plan), published on `vike_execution::VenueBlock::trading_status`. Serde is the derive's own (the
//! variant names; a not-running block as its wire word, [`ArmingBlock`]'s serde): the observe wire carries a
//! `TradingStatus` as itself (`VenueBlockWire::trading_status` in vike-tradehub-client), whose reader takes a
//! status this build cannot read (a cause it does not know, a shape the check above refuses) as not said, so a
//! variant added here is additive on that wire.

use std::cmp::Ordering;

use serde::{Deserialize, Deserializer, Serialize};

use crate::accounts::account_keys::AccountRef;
use crate::{ArmingBlock, TradingState};

/// The state one route's orders are judged at, and why it is not `Active`.
///
/// ⚠ **Two rules hold by construction**: `cause` is `None` exactly when `state` is `Active`, and a cause
/// whose step is fixed ([`TradingStatusCause::fixed_state`]) stands at that step. The fields are private,
/// [`Self::active`], [`Self::new`] and [`Self::caused`] are the only builders, and `Deserialize` refuses a
/// shape that breaks either rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TradingStatus {
    #[serde(with = "route_stated")]
    route: Option<AccountRef>,
    state: TradingState,
    cause: Option<TradingStatusCause>,
    since_ms: i64,
}

/// [`TradingStatus`]'s fields as a wire or a file carries them, judged on the way in.
#[derive(Deserialize)]
struct TradingStatusParts {
    #[serde(with = "route_stated")]
    route: Option<AccountRef>,
    state: TradingState,
    cause: Option<CauseOnTheWire>,
    since_ms: i64,
}

/// A cause as a wire carries it: one this build reads, or any other value (a cause, or a reason inside one, that a
/// newer node added), read as [`TradingStatusCause::Unknown`] at the step it was said. A newer arming block's word is
/// not one: it reads as `ArmingBlock::AdapterFailed`, the block's own rule.
#[derive(Deserialize)]
#[serde(untagged)]
enum CauseOnTheWire {
    Known(TradingStatusCause),
    Unknown(serde::de::IgnoredAny),
}

impl<'de> Deserialize<'de> for TradingStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let TradingStatusParts { route, state, cause, since_ms } =
            TradingStatusParts::deserialize(deserializer)?;
        let cause = cause.map(|cause| match cause {
            CauseOnTheWire::Known(cause) => cause,
            CauseOnTheWire::Unknown(_) => TradingStatusCause::Unknown,
        });
        match cause {
            None if state == TradingState::Active => Ok(TradingStatus::active(route, since_ms)),
            None => Err(serde::de::Error::custom(TradingStatusError::NoCause(state))),
            Some(cause) => TradingStatus::new(route, state, cause, since_ms).ok_or_else(|| {
                serde::de::Error::custom(TradingStatusError::OffItsStep { state, cause })
            }),
        }
    }
}

/// Why a [`TradingStatus`] or a [`NotRunningBlock`] is refused on the way in: the broken rule, with the
/// values that broke it: the node writes these types itself, so a refusal is a bug report for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradingStatusError {
    /// A status that is not `Active` names no cause.
    NoCause(TradingState),
    /// The cause does not stand at the status's step: an `Active` status names none, and a cause with a fixed
    /// step ([`TradingStatusCause::fixed_state`]) stands at that step.
    OffItsStep { state: TradingState, cause: TradingStatusCause },
    /// The account runs under the block, so it is no reason it does not run.
    BlockRuns(ArmingBlock),
}

impl std::fmt::Display for TradingStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoCause(state) => write!(f, "a trading status at {state:?} names no cause"),
            Self::OffItsStep { state, cause } => {
                write!(f, "the cause {cause:?} does not stand at {state:?}")
            }
            Self::BlockRuns(block) => write!(
                f,
                "the account runs under the arming block {}, so it is no reason it does not run",
                block.word()
            ),
        }
    }
}

impl std::error::Error for TradingStatusError {}

/// A status's route on the wire, as the routing key's text it was before it was typed, so the observe wire keeps its
/// bytes: the account key's word ([`AccountRef::word`]), or `""` for no route. A word this build does not read (a
/// newer node's venue) reads as no route, so the status itself is still said.
mod route_stated {
    use crate::accounts::account_keys::AccountRef;

    /// The word, or `""`.
    pub(super) fn serialize<S: serde::Serializer>(
        route: &Option<AccountRef>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match route {
            Some(route) => serializer.collect_str(route),
            None => serializer.serialize_str(""),
        }
    }

    /// `None` for `""` and for a word that names no account key this build knows.
    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<AccountRef>, D::Error> {
        struct Stated;
        impl serde::de::Visitor<'_> for Stated {
            type Value = Option<AccountRef>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an account key's word or \"\"")
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<Option<AccountRef>, E> {
                Ok(AccountRef::from_word(word).ok())
            }

            fn visit_bytes<E: serde::de::Error>(
                self,
                bytes: &[u8],
            ) -> Result<Option<AccountRef>, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        deserializer.deserialize_str(Stated)
    }
}

/// `Active` on no route since 0: what a broker that knows no status answers (`crate::OrderBroker::trading_status`).
impl Default for TradingStatus {
    fn default() -> Self {
        TradingStatus::active(None, 0)
    }
}

impl TradingStatus {
    /// The `Active` status of `route` since `since_ms`: no cause.
    #[must_use]
    pub const fn active(route: Option<AccountRef>, since_ms: i64) -> Self {
        TradingStatus { route, state: TradingState::Active, cause: None, since_ms }
    }

    /// `cause` standing at `state` on `route` since `since_ms`, or `None` when the pair cannot be: an `Active`
    /// status names no cause ([`Self::active`] builds it), and a cause with a fixed step
    /// ([`TradingStatusCause::fixed_state`]) stands at that step and no other (`(Halted, AwaitingReconcile)` is
    /// refused). An operator's word stands at the step it said.
    #[must_use]
    pub fn new(
        route: Option<AccountRef>,
        state: TradingState,
        cause: TradingStatusCause,
        since_ms: i64,
    ) -> Option<Self> {
        let at_its_step = match cause.fixed_state() {
            Some(fixed) => fixed == state,
            None => state != TradingState::Active,
        };
        at_its_step.then_some(TradingStatus { route, state, cause: Some(cause), since_ms })
    }

    /// `cause` at its fixed step ([`TradingStatusCause::fixed_state`]) on `route` since `since_ms`: the
    /// builder for every cause but the operator's two. An operator's word names its step, so [`Self::new`]
    /// takes it; here it stands at `Halted`, the strictest, so a caller that names no step fails closed.
    #[must_use]
    pub fn caused(route: Option<AccountRef>, cause: TradingStatusCause, since_ms: i64) -> Self {
        let state = cause.fixed_state().unwrap_or(TradingState::Halted);
        TradingStatus { route, state, cause: Some(cause), since_ms }
    }

    /// The ROUTE KEY of the engine the status is of: venue and account, the engine's `route_key`, or `None`
    /// for a status of no route (a broker that knows no status, the mount-wide fold of none). A venue alone
    /// cannot tell two accounts of one venue apart (decision 0293), so a mount with legs on several accounts
    /// hears one status per route.
    #[must_use]
    pub const fn route(&self) -> Option<AccountRef> {
        self.route
    }

    /// This status on `route`: its step, cause and time kept. The sandbox pipe sends a status with no route and its
    /// route as two numbers beside it, which the child puts back here (`vike-tradehub-core`'s `PipeStatus`).
    #[must_use]
    pub const fn with_route(self, route: Option<AccountRef>) -> Self {
        TradingStatus { route, ..self }
    }

    /// The step orders are judged at.
    #[must_use]
    pub const fn state(&self) -> TradingState {
        self.state
    }

    /// Why the status is not `Active`; `None` exactly when it is.
    #[must_use]
    pub const fn cause(&self) -> Option<TradingStatusCause> {
        self.cause
    }

    /// Epoch milliseconds since which the status has stood.
    #[must_use]
    pub const fn since_ms(&self) -> i64 {
        self.since_ms
    }

    /// **The one fold of two statuses: the stricter state wins; at equal strictness, the cause that is
    /// harder to lift** ([`TradingStatusLift`]: by restart over by operator over by itself), because a
    /// strategy needs to know the worst. A remaining tie is broken by a fixed order (the cause declared
    /// later, then the smaller route), so a fold over several routes does not depend on the order it is
    /// folded in; two statuses that tie on all of it keep `self`.
    #[must_use]
    pub fn fold(self, other: TradingStatus) -> TradingStatus {
        match other.rank().cmp(&self.rank()).then_with(|| self.route.cmp(&other.route)) {
            Ordering::Greater => other,
            Ordering::Equal | Ordering::Less => self,
        }
    }

    /// `(strictness, how hard the cause is to lift, the cause's declaration)`, the order [`Self::fold`] reads.
    fn rank(&self) -> (u8, u8, u8) {
        let (lift, declared) = self.cause.map_or((0, 0), |cause| {
            let lift = match cause.lifts() {
                TradingStatusLift::ByItself => 0,
                TradingStatusLift::ByOperator => 1,
                TradingStatusLift::ByRestart => 2,
            };
            (lift, cause.declared())
        });
        (self.state.strictness(), lift, declared)
    }
}

/// **Why a status is not `Active`**: one variant per producer of "not alive", closed. Its step, scope and
/// lift are [`Self::fixed_state`], [`Self::scope`] and [`Self::lifts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TradingStatusCause {
    /// The operator's node-wide word (`SetTradingState`: `trade halt` / `resume`), and the run profile's
    /// initial state, which arrives as the same command. At the step it said.
    Operator,
    /// The operator's word for one account (`SetAccountTradingState`, decision 0188). At the step it said.
    OperatorAccount,
    /// A closing-only floor on one account (`HoldAccount`: a lane twin kept up to be closed).
    AccountHold,
    /// A stricter state the journal restored at boot.
    Restored,
    /// The silence dead-man tripped (`policy.deadman_timeout_ms`).
    SilenceDeadman,
    /// The link dead-man tripped for the venue (`policy.link_deadman_grace_ms`, decision 0180).
    LinkDeadman,
    /// A panic put the core in its safe state (decision 0302).
    Fault,
    /// The command journal could not write, so the core halted itself. A STALL's halt (no write failed) lifts by
    /// itself once the writer has caught up (decision 0279's amendment of 2026-11-25); [`Self::lifts`] reads the worst
    /// case, a failure's, which only a restart lifts.
    JournalFence,
    /// The own-PnL drawdown latch.
    DrawdownLatch,
    /// The HALT sentinel file is present. The file is the process's, so its scope is
    /// [`TradingStatusScope::Node`] (every engine of the process).
    HaltFile,
    /// The trade link to the gatewayhub is down: an order cannot leave the tradehub.
    GatewayLinkDown,
    /// The gatewayhub's own path to the venue is down for this account (the path report is keyed by the
    /// route): an order cannot reach the venue.
    VenueLinkDown,
    /// The account does not run, and why ([`NotRunningReason`]). An account whose orders are held RUNS, so
    /// it is [`Self::OrdersHeld`], never this.
    AccountNotRunning(NotRunningReason),
    /// The account runs at its tier and sends no order (`ArmingBlock::OrdersHeld`: its order path is not
    /// proven at that tier; code, not a setting, lifts it).
    OrdersHeld,
    /// The account was stopped in the running node (decision 0169).
    AccountStopped,
    /// The mount's loss budget latched it to closing only.
    MountBudgetLatch,
    /// The account's first balance has not arrived (decision 0246).
    AwaitingFirstBalance,
    /// After a live reconnect the account's reconcile pass has not completed (the owner's ruling: a mount
    /// waits for it before it is `Active` again).
    AwaitingReconcile,
    /// A cause this build cannot name: a newer node said it (`TradingStatus`'s `Deserialize` reads any cause
    /// it does not know as this), at the step it said. Never produced by this build's core.
    Unknown,
}

/// What a [`TradingStatusCause`] covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradingStatusScope {
    /// Every engine of the process.
    Node,
    /// One account (one engine, one route).
    Account,
    /// Every engine of one venue.
    Venue,
    /// One strategy mount.
    Mount,
}

/// What lifts a [`TradingStatusCause`]; [`TradingStatus::fold`] ranks them `ByItself` < `ByOperator` <
/// `ByRestart`.
///
/// **The rule:** `ByRestart` is only what a restart of the SAME build clears (a latched fault, the journal's
/// fence, an account the running node starts only at its start, this session's preflight verdict). A fact
/// about the build, the box, the deployment or the configuration is `ByOperator` whatever restart comes with
/// the fix: restarting the same binary changes nothing for it, and what clears it is a person's act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradingStatusLift {
    /// The producer lifts it when its condition clears (a link back, a pass done, a venue that answers, the
    /// watcher's release).
    ByItself,
    /// A person's act: a word, a row, a file removed, another build or deployment.
    ByOperator,
    /// A restart of the same build: nothing short of it clears this.
    ByRestart,
}

impl TradingStatusCause {
    /// The step the cause stands at, or `None` for the operator's two words and a cause this build cannot name,
    /// which stand at the step they were said at ([`TradingStatus::new`] holds a status to it).
    #[must_use]
    pub const fn fixed_state(self) -> Option<TradingState> {
        use TradingStatusCause as C;
        match self {
            C::Operator | C::OperatorAccount | C::Unknown => None,
            C::AccountHold
            | C::DrawdownLatch
            | C::MountBudgetLatch
            | C::AwaitingFirstBalance
            | C::AwaitingReconcile => Some(TradingState::Reducing),
            C::Restored
            | C::SilenceDeadman
            | C::LinkDeadman
            | C::Fault
            | C::JournalFence
            | C::HaltFile
            | C::GatewayLinkDown
            | C::VenueLinkDown
            | C::AccountNotRunning(_)
            | C::OrdersHeld
            | C::AccountStopped => Some(TradingState::Halted),
        }
    }

    /// What the cause covers.
    #[must_use]
    pub const fn scope(self) -> TradingStatusScope {
        use TradingStatusCause as C;
        match self {
            C::Operator
            | C::SilenceDeadman
            | C::Fault
            | C::JournalFence
            | C::DrawdownLatch
            | C::HaltFile => TradingStatusScope::Node,
            C::OperatorAccount
            | C::AccountHold
            | C::Restored
            | C::GatewayLinkDown
            | C::VenueLinkDown
            | C::AccountNotRunning(_)
            | C::OrdersHeld
            | C::AccountStopped
            | C::AwaitingFirstBalance
            | C::AwaitingReconcile
            | C::Unknown => TradingStatusScope::Account,
            C::LinkDeadman => TradingStatusScope::Venue,
            C::MountBudgetLatch => TradingStatusScope::Mount,
        }
    }

    /// What lifts the cause ([`TradingStatusLift`]'s rule). A link dead-man releases itself when every link
    /// is live again (decision 0180; `trade venue resume` releases it too), an account hold when the watcher
    /// releases it, a not-running account as its reason says ([`NotRunningReason::lifts`]). Held orders are a
    /// fact of the build: another build lifts them.
    #[must_use]
    pub const fn lifts(self) -> TradingStatusLift {
        use TradingStatusCause as C;
        match self {
            C::AccountHold
            | C::LinkDeadman
            | C::GatewayLinkDown
            | C::VenueLinkDown
            | C::AwaitingFirstBalance
            | C::AwaitingReconcile => TradingStatusLift::ByItself,
            C::Operator
            | C::OperatorAccount
            | C::Restored
            | C::SilenceDeadman
            | C::DrawdownLatch
            | C::HaltFile
            | C::OrdersHeld
            | C::AccountStopped
            | C::MountBudgetLatch
            | C::Unknown => TradingStatusLift::ByOperator,
            C::Fault | C::JournalFence => TradingStatusLift::ByRestart,
            C::AccountNotRunning(reason) => reason.lifts(),
        }
    }

    /// The cause an arming block stands for: `OrdersHeld` for held orders, `AccountNotRunning` for a block
    /// under which the account does not run, and `None` for one under which it runs (`ArmingBlock::None`,
    /// `ArmingBlock::PaperTier`), which holds nothing up.
    #[must_use]
    pub fn of_arming(block: ArmingBlock) -> Option<Self> {
        match block {
            ArmingBlock::OrdersHeld => Some(TradingStatusCause::OrdersHeld),
            block => NotRunningBlock::try_from(block).ok().map(|block| {
                TradingStatusCause::AccountNotRunning(NotRunningReason::Arming(block))
            }),
        }
    }

    /// The variant's place in the declaration, [`TradingStatus::fold`]'s last tie-break.
    const fn declared(self) -> u8 {
        use TradingStatusCause as C;
        match self {
            C::Operator => 0,
            C::OperatorAccount => 1,
            C::AccountHold => 2,
            C::Restored => 3,
            C::SilenceDeadman => 4,
            C::LinkDeadman => 5,
            C::Fault => 6,
            C::JournalFence => 7,
            C::DrawdownLatch => 8,
            C::HaltFile => 9,
            C::GatewayLinkDown => 10,
            C::VenueLinkDown => 11,
            C::AccountNotRunning(_) => 12,
            C::OrdersHeld => 13,
            C::AccountStopped => 14,
            C::MountBudgetLatch => 15,
            C::AwaitingFirstBalance => 16,
            C::AwaitingReconcile => 17,
            C::Unknown => 18,
        }
    }
}

/// **Why an account does not run**, closed: the arming's block, or a cause the node words itself because no
/// block names it (the `None` block of `vike_execution::ArmingNotRunningView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotRunningReason {
    /// The arming refused it, with a block under which it does not run.
    Arming(NotRunningBlock),
    /// It is active and the running node cannot start it: only a restart does (`vike_tradehub`'s
    /// `HotAccountStart::RestartRequired`).
    RestartRequired,
    /// The node stopped it to start it again by itself: its tier changed, or it follows the currency the
    /// venue now states (a remount).
    Restarting,
    /// A derived lane twin that no longer runs (its default account states two tiers, or no leverage).
    LaneTwinGone,
    /// The journal restored holdings under a key no account runs.
    RestoredWithoutAccount,
    /// A reason this build cannot name: a newer host's arming block or reason, read by a strategy file built on an
    /// older SDK (`vike_rust_strategy::abi::TradingStatusAbi::to_status`). The account does not run, at `Halted`, and
    /// an operator says why. Never produced by this build's node.
    Unknown,
}

impl NotRunningReason {
    /// What lifts it: the block's own answer ([`NotRunningBlock`]), a restart for an account the running
    /// node cannot start, the node itself for its own restart, the operator for a twin's or a restored
    /// key's rows.
    #[must_use]
    pub const fn lifts(self) -> TradingStatusLift {
        match self {
            NotRunningReason::Arming(block) => block.lifts(),
            NotRunningReason::RestartRequired => TradingStatusLift::ByRestart,
            NotRunningReason::Restarting => TradingStatusLift::ByItself,
            NotRunningReason::LaneTwinGone
            | NotRunningReason::RestoredWithoutAccount
            | NotRunningReason::Unknown => TradingStatusLift::ByOperator,
        }
    }
}

/// An [`ArmingBlock`] under which the account does NOT run (`ArmingBlock::runs` is false): the only blocks a
/// [`NotRunningReason::Arming`] carries. Built only through `TryFrom`, which refuses a block the account runs
/// under (`None`, `PaperTier`, `OrdersHeld`); serialized as the block's wire word and checked again on the
/// way in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ArmingBlock", into = "ArmingBlock")]
pub struct NotRunningBlock(ArmingBlock);

impl TryFrom<ArmingBlock> for NotRunningBlock {
    type Error = TradingStatusError;

    fn try_from(block: ArmingBlock) -> Result<Self, Self::Error> {
        if block.runs() {
            Err(TradingStatusError::BlockRuns(block))
        } else {
            Ok(NotRunningBlock(block))
        }
    }
}

impl From<NotRunningBlock> for ArmingBlock {
    fn from(block: NotRunningBlock) -> Self {
        block.0
    }
}

impl NotRunningBlock {
    /// `ArmingBlock::AccountInactive`, the block a stop of an account whose rows went inactive names (decision
    /// 0169): a block the account does not run under, so it needs no `TryFrom` (`trading_status_tests.rs` pins
    /// it to `TryFrom`'s answer).
    pub const ACCOUNT_INACTIVE: Self = NotRunningBlock(ArmingBlock::AccountInactive);

    /// The block.
    #[must_use]
    pub const fn block(self) -> ArmingBlock {
        self.0
    }

    /// What lifts it ([`TradingStatusLift`]'s rule). ⚠ EXHAUSTIVE on purpose, no `_` arm: a new block does
    /// not compile until somebody says what lifts it.
    #[must_use]
    pub const fn lifts(self) -> TradingStatusLift {
        use ArmingBlock as B;
        match self.0 {
            // The tradehub asks again, or arms the account at the open, by itself.
            // `NoGrid`: once the venue's kept list moves (the datahub recorded the row: decision 0337).
            B::VenueUnreachable
            | B::GatewayUnavailable
            | B::FeedsUnavailable
            | B::FxMarketClosed
            | B::NoGrid => TradingStatusLift::ByItself,
            // This session's verdict: a restart probes the venue again.
            B::PreflightFailed => TradingStatusLift::ByRestart,
            // A fact of the build or the box (another build or deployment lifts it), or of the rows.
            B::SdkAbsent
            | B::FeatureAbsent
            | B::NoLiveArm
            | B::NoAccountSupport
            | B::AccountInactive
            | B::NoAccountRow
            | B::TierConflict
            | B::NoAccountSymbol
            | B::LiveConnectionUnproven
            | B::NoCredentials
            | B::ExecFlagUnset
            | B::LiveSwitchOff
            | B::DemoOnlyArm
            | B::LiveOnlyArm
            | B::LiveCredentialsAbsent
            | B::LiveTierNotWired
            | B::AccountNotInStore
            | B::SidecarHeldElsewhere
            | B::AdapterFailed
            | B::TradeWireTooOld
            | B::CashAccountDerivative => TradingStatusLift::ByOperator,
            // Never carried: `TryFrom` refuses a block the account runs under.
            B::None | B::PaperTier | B::OrdersHeld => TradingStatusLift::ByOperator,
        }
    }
}

/// What a mount asks the core to do for it while its status is not `Active`. It only NARROWS: no policy
/// admits an order its status denies. A type only for now: nothing reads it yet.
///
/// Serde `snake_case`, as the sibling policy words (`DeadManAction`, `MountLossAction`): the one spelling a
/// row or a profile stores is `pause`, `stop` or `keep_running`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotActivePolicy {
    /// **The default**: the mount's own opening orders are cancelled and its data hooks keep running; it
    /// quotes again when its status is `Active` again.
    #[default]
    Pause,
    /// As `Pause`, then the mount is stopped; only the operator starts it again.
    Stop,
    /// Nothing is done for the mount: it hears the status and decides.
    KeepRunning,
}

#[path = "trading_status_tests.rs"]
#[cfg(test)]
mod trading_status_tests;
