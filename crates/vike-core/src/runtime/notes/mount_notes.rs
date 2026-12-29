//! **What the mount doors say in the recent-events ring** ([`NoteCoreMount`]) and **why a mount is refused**
//! ([`RefusalCoreMount`]), by catalog id and typed params, never in words: the core writes the id word as the line and
//! the note as its typed twin (`crate::runtime::journaling::ring`'s `say_mount`), and a screen puts the words back
//! (`vike_errors_table::words_of`). Each template is the sentence the core wrote itself before, byte for byte
//! (`crates/vike-core/src/runtime/tests/notes/mounts_liveness_notes.rs` keeps the old `format!`s and proves it per variant), but the
//! parcel door's duplicate, which now gives the runtime door's hint too. A clause a line said only sometimes is an id
//! of its own, so a reader decides on the id, never on a word.
//!
//! `mount` of a LIVE mount (mounted, stopped, resumed, unmounted, or the one a duplicate collides with) is its
//! `vike_model::MountId`, a typed param; of a refused or misspelled one it is the sanitized id
//! (`vike_model::mount_id_with`), never interned (`vike_model::MountId` is a never-freed table), so it
//! travels as text. `slot` is a mount's index.

use vike_errors::List;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::{MountId, TradingStatusCause, Venue};

use super::liveness_notes::AsDebug;
use super::refusals::{RefusalCoreCountBarMount, RefusalCoreMountLeg};

vike_errors::error_enum! {
    /// **A line of the mount doors** (`mount_runtime.rs`'s runtime mount, unmount and parcel mount; `assemble.rs`'s boot
    /// door; `mount_policy.rs`'s not-active policy and resume): said once per command, per mount or per status change.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreMount with ids NoteCoreMountId {
        /// A mount refused by the rule of every door, for `reason`.
        Refused { mount: String, reason: RefusalCoreMount } => "core.mount.refused":
            "MOUNT REFUSED: `{mount}` {reason}",
        /// A mount whose id is already live.
        RefusedDuplicate { mount: MountId } => "core.mount.refused_duplicate":
            "MOUNT REFUSED: duplicate strategy-mount id `{mount}` — a mount with this identity is already live (give \
             the new mount a distinct controller_id)",
        /// `AccountChange::AddMounts` handed a parcel of another type.
        RefusedParcel => "core.mount.refused_parcel":
            "MOUNT REFUSED: the deactivated mounts arrived as a parcel of another type",
        /// A parcel mount whose account is listed NOT RUNNING: it mounts when the account starts.
        WaitsForAccount { mount: String, account: AccountRef } => "core.mount.waits_for_account":
            "MOUNT `{mount}` waits for its account `{account}`, which does not run: it mounts when the account starts",
        /// A runtime mount landed.
        Mounted { mount: MountId, venue: Venue, symbol: Symbol, interval: String } => "core.mount.mounted":
            "MOUNTED strategy `{mount}` ({venue}/{symbol} @ {interval})",
        /// A mount the start deactivated landed from its parcel.
        MountedDeactivated { mount: MountId, venue: Venue, symbol: Symbol, interval: String }
            => "core.mount.mounted_deactivated":
            "MOUNTED strategy `{mount}` ({venue}/{symbol} @ {interval}): the start deactivated it (its account's venue \
             was not connected, or its strategy file was still building), and it runs now",
        /// The strategy's `symbols()` panicked (`panic` its payload): it trades its own symbol alone.
        LegsPanicked { mount: MountId, panic: String } => "core.mount.legs_panicked":
            "MOUNT `{mount}`: the strategy's symbol declaration panicked ({panic}): it trades its own symbol alone",
        /// Legs the mount's engine on `venue` does not trade: undeclared, their orders refused.
        LegsUntraded { mount: MountId, legs: List, venue: Venue } => "core.mount.legs_untraded":
            "MOUNT `{mount}`: it also trades {legs}, which its engine on {venue} does not trade: undeclared, so its \
             orders there are refused",
        /// A restored mount took back `held` resting orders.
        OwnersBound { mount: MountId, held: usize } => "core.mount.owners_bound":
            "ORDER OWNERS BOUND: mount `{mount}` took back {held} resting order(s) from before the restart",
        /// An unmount of a blank id.
        UnmountRefusedEmpty => "core.mount.unmount_refused_empty": "UNMOUNT REFUSED: empty mount id",
        /// An unmount of an id the core does not run.
        UnmountRefusedNoMount { mount: String } => "core.mount.unmount_refused_no_mount":
            "UNMOUNT REFUSED: no live strategy mount with id `{mount}`",
        /// A mount unmounted, `canceled` of its orders cancelled.
        Unmounted { mount: MountId, canceled: usize } => "core.mount.unmounted":
            "UNMOUNTED strategy `{mount}` — canceled {canceled} attributed order(s)",
        /// The stopped mount kept `rows` non-zero rows of its position, parked under its id (decision 0113's verdict 5).
        SharesParked { mount: MountId, rows: usize } => "core.mount.shares_parked":
            "SHARES PARKED: the stopped strategy `{mount}` keeps {rows} non-zero position row(s) under its id; the \
             operator may close them by hand, and a mount of `{mount}` takes them back",
        /// The operator's stop-and-close began (`vike_model::UnmountPosition::Close`): the mount is stopped, `canceled`
        /// of its orders cancelled, and the core closes its share; it is unmounted once flat.
        UnmountClosing { mount: MountId, canceled: usize } => "core.mount.unmount_closing":
            "UNMOUNT AND CLOSE: strategy `{mount}` is stopped, {canceled} attributed order(s) canceled, and the core \
             closes its position; it is unmounted once flat",
        /// A stop-and-close of a mount that is closing already.
        UnmountRefusedClosing { mount: MountId } => "core.mount.unmount_refused_closing":
            "UNMOUNT REFUSED: strategy `{mount}` is closing its position already and is unmounted once flat (an \
             unmount without `--close` ends the close and keeps the rest)",
        /// A closing mount still holds `size` of `symbol` on `venue`, no close of it is in flight and the account's
        /// book shows nothing there to reduce: nothing is sent. Said once per stall.
        UnmountCloseStalled { mount: MountId, venue: Venue, symbol: Symbol, size: f64 }
            => "core.mount.unmount_close_stalled":
            "UNMOUNT CLOSE STALLED: strategy `{mount}` still holds {size} of {venue}/{symbol}, no close of it is in \
             flight and the account's book shows nothing there to reduce, so nothing is sent. It is offered again \
             when the book shows room; an unmount without `--close` keeps the rest",
        /// The not-active policy cancelled `orders` opening orders and disarmed `arms` opening conditionals of mount
        /// `slot` as its status left `Active` (`state` its word, `cause` its cause).
        PolicyCancelledOpening {
            slot: usize,
            venue: Venue,
            symbol: Symbol,
            state: &'static str,
            cause: AsDebug<Option<TradingStatusCause>>,
            orders: usize,
            arms: usize,
        } => "core.mount.policy_cancelled_opening":
            "MOUNT NOT-ACTIVE POLICY: mount {slot} ({venue}/{symbol}) {state} ({cause}): {orders} opening order(s) \
             cancelled and {arms} opening conditional(s) disarmed, its reduce-only stops and exits kept",
        /// The not-active policy `stop` stopped mount `slot`.
        PolicyStopped { slot: usize, mount: MountId, state: &'static str, cause: AsDebug<Option<TradingStatusCause>> }
            => "core.mount.policy_stopped":
            "MOUNT STOPPED: mount {slot} (`{mount}`) by its not-active policy `stop` ({state} {cause}); its position \
             and its reduce-only orders stay, and `vike-trader trade strategy resume {mount}` runs it again",
        /// A resume of an id the core does not run.
        ResumeRefusedNoMount { mount: String } => "core.mount.resume_refused_no_mount":
            "MOUNT RESUME REFUSED: no live strategy mount with id `{mount}`",
        /// A resume of a mount that is not stopped.
        ResumeRefusedNotStopped { mount: MountId } => "core.mount.resume_refused_not_stopped":
            "MOUNT RESUME REFUSED: mount `{mount}` is not stopped",
        /// A resume of a mount the core is closing for its unmount.
        ResumeRefusedClosing { mount: MountId } => "core.mount.resume_refused_closing":
            "MOUNT RESUME REFUSED: mount `{mount}` is closing its position for its unmount (an unmount without \
             `--close` ends the close and keeps the rest; mount it again to run it)",
        /// The operator resumed mount `slot`, which has no status.
        Resumed { slot: usize, mount: MountId } => "core.mount.resumed":
            "MOUNT RESUMED: mount {slot} (`{mount}`) by the operator",
        /// The operator resumed mount `slot` at its status `state` (its word) for `cause`.
        ResumedAt { slot: usize, mount: MountId, state: &'static str, cause: AsDebug<Option<TradingStatusCause>> }
            => "core.mount.resumed_at":
            "MOUNT RESUMED: mount {slot} (`{mount}`) by the operator at {state} {cause}",
    }
}

vike_errors::error_enum! {
    /// **Why a mount is refused**, by every door alike (the boot's `resolve_mount_engines`, the runtime
    /// `mount_strategy_runtime`, the parcel's `add_mounts_hot`): the engine its account names
    /// (`assemble.rs`'s `mount_engine_resolution`), its legs (`mount_legs_resolution`, `MountLeg::declare_strategy_legs`),
    /// its inputs (`inputs.rs`'s `open_mount_inputs`), the strategy factory and, at the two run-time doors only, its
    /// symbol (`mount_runtime.rs`'s `mount_symbol_refusal`). Each text continues
    /// ``MOUNT REFUSED: `{mount}` `` ([`NoteCoreMount::Refused`]). `mounted` lists every route key the core runs, each
    /// as its `Debug` (`assemble.rs`'s `MountedKey`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalCoreMount with ids RefusalCoreMountId {
        /// The core holds no strategy factory: runtime mounts are off on this binary.
        NoFactory => "mount.refused.no_factory":
            "— no strategy factory is configured on this core (runtime mounts are disabled on this binary)",
        /// The strategy factory refused the spec in its own words (`why`, the composition root's).
        Factory { why: String } => "mount.refused.factory": "— {why}",
        /// The strategy factory panicked (`panic` its payload).
        FactoryPanicked { panic: String } => "mount.refused.factory_panicked":
            "— strategy factory panicked: {panic}",
        /// An account-less mount on a venue of `carriers` engines: which account it meant cannot be inferred.
        VenueAmbiguous { venue: Venue, carriers: usize, mounted: List, choices: List }
            => "mount.refused.venue_ambiguous":
            "names venue `{venue}` and no account, and this core runs {carriers} engines of it (mounted: [{mounted:?}]). \
             Which one it meant cannot be inferred: the default account's route key IS the bare venue, so an \
             account-less mount would resolve to it and look correct. Name the account on the mount (`account = \
             \"<one of>\"`), choosing from {choices}: a label addresses the labelled account armed from an ACTIVE \
             {venue} account row carrying it (`vike-trader account ls` lists them), and `DEFAULT` addresses the \
             unlabelled account this venue already had (its route key is the bare `{venue}`); the mounted keys above \
             are the spellings this core answers to",
        /// An account-less mount on a venue this core runs no engine for.
        NoVenueEngine { venue: Venue, mounted: List } => "mount.refused.no_venue_engine":
            "names venue `{venue}`, and this core runs no engine for it (mounted: [{mounted:?}]). It must NOT fall \
             through to ENGINE ZERO — on a live daemon that is whichever venue was mounted first, so every order this \
             strategy places would be signed and sent on a book its author did not choose. That is the same failure \
             the account arm refuses, wearing a venue instead of a label. Mount `{venue}` on this core, or drop the \
             mount",
        /// A mount naming an account (`label` of `venue`, route key `key`) this core runs no engine for.
        NoAccountEngine { label: AccountLabel, venue: Venue, key: AccountRef, mounted: List }
            => "mount.refused.no_account_engine":
            "names account `{label}` of venue `{venue}`, and this core runs no engine with route key `{key}` \
             (mounted: [{mounted:?}]). It must NOT fall through to that venue's default account — a strategy executing \
             on an account its author did not choose is silent and unrecoverable. Arm the account (an ACTIVE {venue} \
             account row labelled {label}: `vike-trader account add --venue {venue} --tier <tier> --label {label}`, or \
             `vike-trader account activate --id N` on the row `vike-trader account ls` lists, plus its `__{label}` \
             credential keys), or drop `account` from the mount",
        /// The strategy's `inputs()` panicked (`panic` its payload).
        InputsPanicked { panic: String } => "mount.refused.inputs_panicked":
            "— its `Strategy::inputs` panicked: {panic}",
        /// The strategy reads inputs (`names`, each in backticks) and this core reads none.
        NoInputOpener { names: List } => "mount.refused.no_input_opener":
            "reads the input {names} (`Strategy::inputs`), and this core reads no input (it was handed no \
             `CoreConfig::input_opener`; a tradehub reads them from the datahub, on its paper arm and its live one), \
             so it would read nothing where its backtest read one (decision 0271). Mount it on a tradehub, or mount a \
             strategy that reads no input",
        /// The datahub does not serve inputs the strategy reads: `missing` names each with its reason.
        // shortcut: `missing` is each input and its reason joined by `; ` as ONE text (a `vike_errors::List` joins
        // its items by `, ` only); a list with its own separator would carry them as sub-notes.
        InputsMissing { missing: String } => "mount.refused.inputs_missing":
            "reads an input the datahub does not serve ({missing}): a live mount reads every input its strategy \
             declares, as a backtest does, so it is not mounted (decision 0271). Fill it (`vike-trader data history \
             fetch …` for a venue's series; Studio → Data → Import CSV, or `vike-trader data history import csv-bars …`, \
             for a user's lane) and mount again",
        /// A mount on trade-count bars that declares legs or inputs.
        CountBars { refusal: RefusalCoreCountBarMount } => carries refusal, "mount.refused.count_bars": "{refusal}",
        /// A leg name the leg rule refuses (`MountLeg::named`).
        LegName { refusal: RefusalCoreMountLeg } => "mount.refused.leg_name":
            "a symbol the strategy declares: {refusal}",
        /// A leg whose kept row writes its user name another way (`vike_catalog::respelled_symbol`, its words).
        LegRespelled { why: String } => "mount.refused.leg_respelled": "a symbol the strategy declares: {why}",
        /// A leg named by its account (`symbol` on `venue`) whose account resolves no engine, for `reason`.
        LegAccount { leg: String, venue: Venue, symbol: String, reason: Box<RefusalCoreMount> }
            => "mount.refused.leg_account":
            "— its leg `{leg}` {reason} (a leg names its account as `{symbol}@{venue}/<LABEL>`)",
        /// A runtime or parcel mount on `symbol`, which the engine of `account` would deny every order of
        /// (`vike_execution::Engine::symbol_denial`, the order path's own law): refused before its strategy starts.
        SymbolNotAdmitted { symbol: Symbol, account: AccountRef } => "mount.refused.symbol_not_admitted":
            "trades `{symbol}`, which account `{account}` does not trade: its engine was started on another symbol and \
             no admission added `{symbol}` (decision 0173), so every order of this strategy would be denied \
             `symbol-not-admitted`. Nothing was mounted and the strategy did not start: mount it on a symbol the \
             account trades, or admit `{symbol}` into `{account}` first (an order on it through the node's control \
             door admits it) and mount again",
        /// A leg that names the mount's own account.
        LegOwnAccount { leg: String, symbol: String } => "mount.refused.leg_own_account":
            "— its leg `{leg}` names the mount's own account: a leg there is named by its symbol alone (`{symbol}`)",
        /// A plain leg on another venue spelled like the mount's own instrument on `mount_venue`.
        LegNamedLikeOwn { leg: String, venue: Venue, mount_venue: Venue, symbol: String }
            => "mount.refused.leg_named_like_own":
            "— its leg `{leg}` on `{venue}` is named like the mount's own instrument on `{mount_venue}`, so its orders \
             and reads would resolve to the mount's own book: name the leg by its account, `{symbol}@{venue}/<LABEL>` \
             (or `{symbol}@{venue}` where `{venue}` runs one account)",
        /// The stopped mount `parked` keeps a share of `symbol`, one this mount would trade.
        ShareParked { parked: MountId, symbol: Symbol } => "mount.refused.share_parked":
            "— the stopped strategy `{parked}` keeps a share of `{symbol}` here: close it, or mount `{parked}` again \
             to take it back",
    }
}
