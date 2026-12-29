//! [`PRE_TRADE_CEILINGS`] — **every pre-trade ceiling an operator of this workspace can write, the
//! HOME it lives in, and the ACT it judges** — in one table, so that two ceilings sharing a name
//! cannot be read as one.
//!
//! # The defect this replaces
//!
//! MEASURED on the live box: two files carried a ceiling of the same name, kept in step by a
//! comment.
//!
//! ```text
//! settings/policy.toml    max_notional_per_order = 100
//! settings/run-live.toml  [risk] max_notional_per_order = 100.0   # mirrors settings/policy.toml
//! ```
//!
//! ⚠ That was the box before decision 0086: the first of the two is the settings row
//! `policy.order_value_max` now, and no file is read for it. The finding is unchanged — two
//! homes, one name — and so is the run profile's `[risk]` table, the second of them.
//!
//! They do **not** constrain the same act, and nothing in the tree said so where an operator looks.
//! `vike_tradehub_core::AdapterPolicy::from` drops the `policy` value on the floor — deliberately, with
//! a written reason beside a `_` binding — so it never reaches `vike_model::RiskLimits` and never
//! judges a strategy-emitted order; it guards four EDGE surfaces instead (the desktop, the node's door, and the
//! CLI and the MCP through one shared gate). The run profile's
//! `[risk]` twin is the only one of the two that reaches `vike_risk::RiskGate`'s
//! `over-max-notional` lane, i.e. every order the core admits from any origin. Every order the
//! policy key touches is ALSO judged by the profile key; the reverse is false.
//!
//! So the two numbers can disagree, and when they do the pick is **silent**: `min(policy, profile)`
//! on the operator-typed lane, `profile ALONE` on the strategy lane, with nothing comparing them at
//! load, at mount or at submit. Lowering the policy ceiling that `vike-trader config show` and the GUI
//! surface show tightens what a human may TYPE and changes nothing about what a mounted strategy
//! may SIZE.
//!
//! **This table is not a fix for that — it is the disclosure of it.** Merging the two would be the
//! wrong move and is refused on purpose: they are different gates, and merging two different gates
//! because they share a name is how a ceiling disappears. `crates/vike-tradehub-core/src/policy.rs`'s
//! module doc already ruled on the tempting version of that merge (folding
//! `Policy::order_value_max` into `RiskLimits` MOVES `require_live_risk_budget`'s
//! pre-connect refusal, whose operator-facing text names the profile's `[risk]` table) and called
//! it "a decision, not plumbing".
//!
//! # …and the second half, which is stranger
//!
//! `Policy::max_total_exposure` shipped declared-but-unread and was **DELETED for it** — it is the
//! worked example the whole [`crate::consumed`] gate exists because of, and
//! [`crate::policy::PolicyPatch::max_total_exposure`] is now a tombstone that hard-errors the load.
//! The same key is alive, read, mandatory for a live mount and threaded into the pre-trade gate in
//! a run profile's `[risk]` table — the mirror-image defect of the one the field was deleted for:
//! not "shown and dead" but "live and invisible". No `config show` payload covered it, because that
//! command reads the four settings sections and a run profile is not one of them. It has a row here,
//! and `vike-trader config show` renders this table, which is what closes that half.
//!
//! # Why a table and not a comment
//!
//! Exactly the argument [`crate::consumed`] makes one tier down: a `//` comment claiming a ceiling
//! is enforced somewhere is precisely as green when it is false, and this workspace has already
//! shipped that failure twice (`Policy::max_total_exposure`, `Policy::rate.max_utilization`). Each
//! row here names a repo-relative FILE and a NEEDLE for its declaration and for every site that
//! enforces it, and `crates/vike-config/tests/ceilings_are_distinct.rs` opens those files and
//! looks. The relationship itself is DERIVED rather than written: [`shared_names`] computes which
//! names more than one home carries, and the gate then requires those rows to name different acts
//! and **disjoint** enforcement sites. Fold the policy key into `RiskLimits` and both rows point at
//! `crates/vike-risk/src/gate.rs` — the gate reddens, and the author has to state the merge instead
//! of performing it by accident.
//!
//! # …and why a table is not enough either
//!
//! A table describing a relationship is still prose with a test on its spelling: every gate in the
//! paragraph above compares ROWS to ROWS, so an author who folds
//! [`crate::Policy::order_value_max`] into `vike_model::RiskLimits` and leaves this file
//! alone passes all of them. The commission was to make the RELATIONSHIP itself machine-checked,
//! so three gates read PRODUCTION code rather than this table:
//!
//! - **The drop is behavioural.** `crates/vike-tradehub-core/src/policy_tests.rs`'s
//!   `a_policy_per_order_ceiling_reaches_nothing_the_mount_carries` projects two `Policy` values
//!   that differ ONLY in `order_value_max` and requires the resulting `AdapterPolicy`s to be
//!   EQUAL — and equal to the no-file default. Carrying the field means adding somewhere to carry
//!   it, and the moment that exists the two projections differ. No comment, no needle, no spelling:
//!   the value is either observable on the mount's side of the seam or it is not.
//! - **The deny lanes are a ROSTER, and this table must cover it.**
//!   `ceilings_are_distinct.rs`'s `every_pre_trade_deny_lane_is_named_or_exempt` harvests every
//!   reason `vike_risk::RiskGate` can refuse an order with out of `crates/vike-risk/src/gate.rs`
//!   (and the crate root it answers through) and requires each to be claimed by a row here or listed with a written reason for why it is
//!   not a size ceiling an operator writes. A NEW pre-trade ceiling lane therefore reddens until
//!   somebody classifies it — the `vike_model::VENUES` playbook, pointed at a second roster.
//! - **The mount refusal has ONE owner.** [`Ceiling::refuses_live_mount_when_absent`] is compared
//!   against the keys `crates/vike-tradehub-core/src/budget.rs`'s `require_live_risk_budget` actually
//!   pushes, and no NAME may carry the flag from two homes. That is the one axis on which the two
//!   `order_value_max`s differ in code rather than in prose, so it is the one that can be
//!   held: absence of the profile key stops the box starting live, absence of the policy key
//!   changes nothing at all.
//!
//! ⚠ **Rows are keyed by repo-relative PATH**, so a file MOVE or RENAME invalidates them — the
//! repo-wide trap the root `CLAUDE.md`'s file-move bullet describes, of which this is one more
//! instance. `git grep` the old path before you push; the gate's existence check is the half that
//! catches it.
//!
//! # What this table is NOT
//!
//! It carries no VALUES and resolves no file. A run profile is the run part of the ACTIVE daemon row
//! of the settings database (decision 0111 retired the file it used to be, 0297 the `run` kind), and `vike-trader` deliberately links neither `vike-core` nor `vike-execution` (it
//! takes `vike-ops` with `default-features = false` precisely to stay out of that closure — the
//! `light-consumers` CI lane exists to hold it there), so the disclosure surface can name a run
//! profile's ceilings, their scopes and their absence semantics, and cannot print their numbers.
//! Saying which file holds them, and that this command did not read it, is the honest shape.

/// Where an operator writes a ceiling: a settings row, or a run profile's `[risk]` table.
///
/// The split is the whole point of the table: [`Self::PolicySettings`] is the box's own risk tier
/// (no env layer, no CLI layer — both traits are sealed, so a ceiling here cannot be widened from
/// a shell export), while [`Self::RunProfileRisk`] travels with the daemon profile you activate
/// (its run part, decision 0297).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CeilingHome {
    /// The `policy` section of the settings database — the row `policy.<key>`, written with
    /// `vike-trader config set` — loaded into [`crate::Policy`]. ⚠ It was the file
    /// `<project>/settings/policy.toml` until decision 0086, and the variant was `PolicyFile`.
    PolicySettings,
    /// The `[risk]` table of the run profile — the run part of the ACTIVE daemon row (decision
    /// 0297) — loaded into `vike_model::ProfileRisk`.
    RunProfileRisk,
}

impl CeilingHome {
    /// How the home is spelled to an operator — what `vike-trader config show` prints.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            CeilingHome::PolicySettings => "policy (settings database)",
            CeilingHome::RunProfileRisk => "run profile [risk]",
        }
    }

    /// The operator-facing file that documents this home's keys, repo-root-relative.
    ///
    /// Gated: `ceilings_are_distinct.rs` opens it, and for a shared name requires it to name the
    /// OTHER home's file — so the warning at the key cannot quietly stop saying that a twin exists.
    #[must_use]
    pub fn operator_doc(self) -> &'static str {
        match self {
            // ⚠ Until decision 0086 this named `settings/policy.example.toml`, the commented
            // template an operator copied to get a `policy.toml`. 0086 deletes every settings
            // TOML (verdict 1: no binary reads one, so a template to copy is dead weight), and
            // `docs/ops/kill-switches.md` already tabulated every `policy` key with the
            // property that matters here — which act each ceiling binds — so it is the surviving
            // page rather than a second one invented for this table alone.
            CeilingHome::PolicySettings => "docs/ops/kill-switches.md",
            // The run profile is the run part of the ACTIVE daemon row, written by `vike-trader config
            // profile create run` (decisions 0111, 0297); its operator page is `docs/ops/run-profile.md`, which carries the command,
            // the two keys a live mount needs and the same-named policy twins.
            CeilingHome::RunProfileRisk => "docs/ops/run-profile.md",
        }
    }

    /// Whether `vike-trader config show`'s settings table resolves this home's VALUES.
    ///
    /// `false` for [`Self::RunProfileRisk`] and that is the disclosure gap this table names rather
    /// than hides — see the module doc's last section for why the command does not link the crate
    /// that would parse it.
    #[must_use]
    pub fn value_shown_by_config_show(self) -> bool {
        matches!(self, CeilingHome::PolicySettings)
    }
}

/// One source site a row claims, verified by opening the file and looking for the needle.
///
/// The needle is the thing ITSELF — the deny reason string, the resolver call — never the bare key
/// name, for the reason [`crate::consumed`] states: a field name appears in log lines and doc
/// comments, and neither is enforcement.
#[derive(Debug, Clone, Copy)]
pub struct Site {
    /// Repo-root-relative path. Must exist.
    pub file: &'static str,
    /// Text that must appear in that file.
    pub needle: &'static str,
    /// What this site DOES, in one clause — rendered beside the ceiling.
    pub what: &'static str,
}

/// One pre-trade ceiling: where it is written, what it judges, where that judgement happens.
#[derive(Debug, Clone, Copy)]
pub struct Ceiling {
    /// The key exactly as an operator types it. **Not unique** — that is the finding this table
    /// exists for; [`shared_names`] derives which names collide.
    pub name: &'static str,
    /// Where the key is written.
    pub home: CeilingHome,
    /// Where the field is declared in code.
    pub declared_at: Site,
    /// **The ACT this ceiling judges** — the column that distinguishes two rows sharing a name.
    pub guards: &'static str,
    /// Every site that actually refuses on this ceiling. EMPTY means nothing enforces it from this
    /// home, in which case [`Self::absent_means`] must say what enforces the concept instead.
    pub enforced_at: &'static [Site],
    /// What an unset value means here. Never "probably uncapped" — the two answers in this table
    /// are genuinely different, and one of them REFUSES a mount.
    pub absent_means: &'static str,
    /// **Whether a LIVE mount REFUSES TO START when this ceiling is absent** — the one axis on
    /// which two same-named ceilings differ in the CODE rather than in prose, and therefore the one
    /// a gate can hold.
    ///
    /// `crates/vike-tradehub-core/src/budget.rs`'s `require_live_risk_budget` is the only function in the
    /// workspace that refuses a mount for a missing ceiling, and it keys on the
    /// `vike_model::RiskLimits` a run profile built. `ceilings_are_distinct.rs` reads the keys it
    /// pushes onto `missing` and requires them to be exactly the rows here carrying `true` — and
    /// requires no NAME to carry it from two homes. So moving that refusal onto the policy-side
    /// twin (the "decision, not plumbing" `crates/vike-tradehub-core/src/policy.rs`'s module doc declines
    /// to make silently) reddens this table instead of landing quietly, and the two spellings
    /// cannot stop being distinguishable here without somebody saying so.
    pub refuses_live_mount_when_absent: bool,
}

impl Ceiling {
    /// Whether anything refuses on this ceiling from this home.
    #[must_use]
    pub fn is_enforced(&self) -> bool {
        !self.enforced_at.is_empty()
    }
}

/// **THE TABLE.** One row per (key, home) pair. Ordered by key, then by home, so the two rows of a
/// shared name are adjacent in every rendering.
///
/// A new operator-writable pre-trade ceiling belongs here the day it lands, in either home.
pub const PRE_TRADE_CEILINGS: &[Ceiling] = &[
    Ceiling {
        name: "account_positions_value_max",
        home: CeilingHome::PolicySettings,
        declared_at: Site {
            file: "crates/vike-config/src/policy.rs",
            needle: "pub account_positions_value_max",
            what: "declared on `Policy`",
        },
        guards: "one engine's whole projected gross open notional — every symbol of one \
                 (venue, account) plus every live unfilled order. THE account-aggregate axis; \
                 `[risk] position_value_max` is ONE position's.",
        enforced_at: &[
            Site {
                file: "crates/vike-tradehub-core/src/policy.rs",
                needle: "account_positions_value_max,",
                what: "CARRIED by `AdapterPolicy::from` onto `RiskLimits::max_account_exposure`",
            },
            Site {
                file: "crates/vike-risk/src/gate.rs",
                // ⚠ The needle is the deny call's typed ARGUMENT, not the reason's words: since
                // decision 0319 the lane returns `RefusalExecutionRisk::OverAccountExposure`, whose
                // literal holds the words and whose figures ride as params, so the variant named at
                // the deny site is the code that enforces the lane. (The old needle, the quoted words,
                // survived only in `//` comments — the "a comment is exactly as green when it is false"
                // failure `every_enforcement_needle_is_matched_by_CODE` exists to catch.)
                needle: "RefusalExecutionRisk::OverAccountExposure { projected, cap }",
                what: "denied by `RiskGate::judge`'s account lane (every check runs it)",
            },
        ],
        absent_means: "NO LIMIT on this axis — the gate runs no comparison and the producer folds \
                       no book, byte-identical to before the field existed. Deliberately NOT part \
                       of `require_live_risk_budget`'s refusal, so arriving at it cannot stop an \
                       existing deployment from starting.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "leverage_max",
        home: CeilingHome::PolicySettings,
        declared_at: Site {
            file: "crates/vike-config/src/policy.rs",
            needle: "pub leverage_max",
            what: "declared on `Policy`",
        },
        guards: "the run profile's OWN leverage, from above: it NARROWS the profile's `[risk] \
                 leverage_max` (a `min` — never a raise, never a leverage of its own) once per \
                 mount, so the buying-power gate and the account leverage each perp bridge posts \
                 read the SAME number. It judges no order itself and has no lane of its own; a \
                 profile that names no leverage is unchanged.",
        enforced_at: &[Site {
            file: "crates/vike-tradehub-core/src/engine.rs",
            needle: "narrowed_to_leverage_ceiling(policy.and_then(|p| p.leverage_max))",
            what: "NARROWS the run profile's leverage at the top of `make_engine_for_account`, \
                   before the gate or any bridge reads it",
        }],
        absent_means: "NO ceiling — byte-identical to a box that never had the key: the run \
                       profile's own `leverage_max` (or the mount's 1x floor when it names none) \
                       stands. Deliberately not an armed default: the old `1.0` would, once \
                       enforced, have clamped every deployment with no `policy.leverage_max` row \
                       to 1x from a value nobody wrote.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "leverage_max",
        home: CeilingHome::RunProfileRisk,
        declared_at: Site {
            file: "crates/vike-model/src/risk/profile.rs",
            needle: "pub leverage_max",
            what: "declared on `ProfileRisk`",
        },
        guards: "the pre-trade BUYING-POWER check for every order this engine admits, by \
                 converting to an initial-margin fraction (`im = 1.0 / leverage_max`) at the \
                 config edge. The leverage AUTHORITY: the `policy.leverage_max` row only NARROWS \
                 this number before it is converted.",
        enforced_at: &[
            Site {
                file: "crates/vike-model/src/risk/profile.rs",
                needle: "fn initial_margin_requirement",
                what: "converted at the config edge onto `RiskLimits::initial_margin_requirement`",
            },
            Site {
                file: "crates/vike-risk/src/gate.rs",
                needle: "Self::refusal(RefusalOrderDenial::InsufficientMargin)",
                what: "denied by `RiskGate::judge`'s buying-power lane (every check runs it)",
            },
        ],
        absent_means: "the buying-power lane stays off here; a LIVE mount then applies its own \
                       conservative 1x rescue.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "mount_leverage_max",
        home: CeilingHome::PolicySettings,
        declared_at: Site {
            file: "crates/vike-config/src/policy.rs",
            needle: "pub mount_leverage_max",
            what: "declared on `Policy`",
        },
        guards: "ONE MOUNT's verbs, not the engine's, a SOFT budget: a verb (an order, a list, a \
                 combo, a modify, a release) that would take the mount's gross notional past this \
                 many times its account engine's sizing equity is refused before the engine's gate, \
                 each verb judged with the mount's resting orders, its callback's earlier verbs \
                 among them, in the drain's order (a covered reduce, a cancel and a size-only \
                 decrease pass; a modify is judged as its whole order or list at its new terms), \
                 in the backtest simulator too; the engine's `RiskGate` stays \
                 the account's hard limit. A \
                 mount's own `mount.max_leverage` column may only narrow it. Never a latch, never a \
                 venue write, and the engine's margin rate is untouched (decision 0249).",
        enforced_at: &[
            Site {
                file: "crates/vike-tradehub/src/venue_arming/mount_budget.rs",
                needle: "max_leverage: policy.mount_leverage_max",
                what: "CARRIED onto the core's default mount budget at the live start",
            },
            Site {
                file: "crates/vike-core/src/runtime/cold/broker_drain.rs",
                needle: "judge_mount_leverage_in(Some(cap), equity, rows",
                what: "judged per verb on the mount's own book with its resting orders, by the \
                       core's drain (`leverage_refusal_on`), a held order at its release",
            },
            Site {
                file: "crates/vike-risk/src/lib.rs",
                needle: "Some(RefusalExecutionRisk::MountLeverageOver { gross_notional_after, cap, sizing_equity })",
                what: "the one typed refusal `mount_leverage_refusal` refuses by, live and backtest",
            },
        ],
        absent_means: "NO cap — byte-identical to a box that never had the key: no mount is judged, \
                       unless a mount's own `mount.max_leverage` column states one. A cap above an \
                       engine's own leverage changes nothing there, because the engine's gate binds \
                       first.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "open_long_max",
        home: CeilingHome::RunProfileRisk,
        declared_at: Site {
            file: "crates/vike-model/src/risk/profile.rs",
            needle: "pub open_long_max",
            what: "declared on `ProfileRisk`",
        },
        guards: "how many symbols of the ACCOUNT may hold a LONG slot at once (a long position, or a live \
                 buy that can still open one), whoever opened them: a buy that is no covered reduce on a \
                 NEW long symbol past it is refused when placed; a pending exit frees no slot.",
        enforced_at: &[Site {
            file: "crates/vike-risk/src/gate.rs",
            needle: "Self::refusal(RefusalOrderDenial::OverOpenLong)",
            what: "denied by `RiskGate::judge`'s open-position lane (every check runs it)",
        }],
        absent_means: "NO LIMIT — the gate runs no comparison and the engine's gather folds no book. \
                       Deliberately NOT part of `require_live_risk_budget`'s refusal, so arriving at the \
                       key cannot stop an existing deployment from starting. `0` is refused at load: \
                       leave the key out for no limit.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "open_positions_max",
        home: CeilingHome::RunProfileRisk,
        declared_at: Site {
            file: "crates/vike-model/src/risk/profile.rs",
            needle: "pub open_positions_max",
            what: "declared on `ProfileRisk`",
        },
        guards: "how many symbols of the ACCOUNT may hold a slot at once (a position, or a live order that \
                 can still open one), whoever opened them — another strategy, the operator, the venue's \
                 reconcile: an order that is no covered reduce on a NEW symbol past it is refused when \
                 placed, an add to an open symbol passes, and a pending exit frees no slot.",
        enforced_at: &[Site {
            file: "crates/vike-risk/src/gate.rs",
            needle: "Self::refusal(RefusalOrderDenial::OverOpenPositions)",
            what: "denied by `RiskGate::judge`'s open-position lane (every check runs it)",
        }],
        absent_means: "NO LIMIT — the gate runs no comparison and the engine's gather folds no book. \
                       Deliberately NOT part of `require_live_risk_budget`'s refusal, so arriving at the \
                       key cannot stop an existing deployment from starting. `0` is refused at load: \
                       leave the key out for no limit.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "open_short_max",
        home: CeilingHome::RunProfileRisk,
        declared_at: Site {
            file: "crates/vike-model/src/risk/profile.rs",
            needle: "pub open_short_max",
            what: "declared on `ProfileRisk`",
        },
        guards: "how many symbols of the ACCOUNT may hold a SHORT slot at once (a short position, or a \
                 live sell that can still open one): a sell that is no covered reduce on a NEW short symbol \
                 past it is refused when placed; a pending exit frees no slot.",
        enforced_at: &[Site {
            file: "crates/vike-risk/src/gate.rs",
            needle: "Self::refusal(RefusalOrderDenial::OverOpenShort)",
            what: "denied by `RiskGate::judge`'s open-position lane (every check runs it)",
        }],
        absent_means: "NO LIMIT — the gate runs no comparison and the engine's gather folds no book. \
                       Deliberately NOT part of `require_live_risk_budget`'s refusal, so arriving at the \
                       key cannot stop an existing deployment from starting. `0` is refused at load: \
                       leave the key out for no limit.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "order_value_max",
        home: CeilingHome::PolicySettings,
        declared_at: Site {
            file: "crates/vike-config/src/policy.rs",
            needle: "pub order_value_max",
            what: "declared on `Policy`",
        },
        guards: "an order a HUMAN types at an EDGE — the desktop's client-side order preview, the \
                 daemon's remote-control socket, and the command line's write verbs. It reaches no \
                 `RiskLimits` and judges NO strategy-emitted order: `AdapterPolicy::from` drops it \
                 with a written reason.",
        enforced_at: &[
            Site {
                file: "crates/vike-desktop/src/main.rs",
                needle: "OrderLimits::with_max_notional",
                what: "caps the desktop's client-side order preview; the write is dropped before \
                       the wire",
            },
            Site {
                file: "crates/vike-tradehub/src/server/control/notional.rs",
                needle: "fn notional_reason",
                what: "REFUSES a sized remote control command (`Submit` with a price, `Modify` \
                       with both, and an opening market order at the price the node holds) before \
                       it reaches the core",
            },
            Site {
                file: "crates/vike-client/src/order_gate.rs",
                needle: "fn notional_ceiling_refusal",
                what: "REFUSES an order of either door (the `vike-trader trade` REPL and its one-shot \
                       verbs, and every `vike-mcp` write tool, at the preview and again at the send) \
                       whose notional the guardrail measures over the cap, before the wire and before \
                       a preview token; an order it cannot price is not checked",
            },
        ],
        absent_means: "NO LIMIT at any of the four edges (the desktop, the node's door, the CLI and \
                       the MCP), and no compiled default: the preview's cap is `f64::INFINITY`, \
                       `ControlLimitsConfig::default()` is `None`, and neither door prints a cap. \
                       Resolved ONCE at startup on the daemon, so a change lands only on restart.",
        refuses_live_mount_when_absent: false,
    },
    Ceiling {
        name: "order_value_max",
        home: CeilingHome::RunProfileRisk,
        declared_at: Site {
            file: "crates/vike-model/src/risk/profile.rs",
            needle: "pub order_value_max",
            what: "declared on `ProfileRisk`",
        },
        guards: "EVERY order this engine admits, whatever its origin — strategy-emitted, \
                 control-socket-originated, reconcile-originated — but a position-covered reduce, \
                 so a flatten of a position bigger than one order is never denied. This is the only \
                 one of the two same-named ceilings that reaches the pre-trade gate.",
        enforced_at: &[Site {
            file: "crates/vike-risk/src/gate.rs",
            needle: "Self::refusal(RefusalOrderDenial::OverMaxNotional)",
            what: "denied by `RiskGate::judge`'s per-order notional lane (every check runs it)",
        }],
        absent_means: "TWO different answers. On a venue `vike_tradehub_core::would_go_live` reports \
                       live-intent it REFUSES THE MOUNT pre-connect \
                       (`EngineError::MissingRiskBudget`) and the daemon exits FAILURE — absent \
                       does not mean uncapped, it means the box does not start live. On every \
                       other mount (paper, backtest) it is simply no ceiling.",
        refuses_live_mount_when_absent: true,
    },
    Ceiling {
        name: "position_value_max",
        home: CeilingHome::RunProfileRisk,
        declared_at: Site {
            file: "crates/vike-model/src/risk/profile.rs",
            needle: "pub position_value_max",
            what: "declared on `ProfileRisk`",
        },
        guards: "ONE SYMBOL at ONE VENUE — the projected open value of the order's own symbol \
                 at this engine's venue (one position), NOT the account, NOT cross-symbol, NOT \
                 cross-venue. An operator who sized it for a book of N symbols has an N-times \
                 weaker cap than they wrote; the ACCOUNT axis is `account_positions_value_max`, above.",
        enforced_at: &[Site {
            file: "crates/vike-risk/src/gate.rs",
            needle: "Self::refusal(RefusalOrderDenial::OverMaxExposure)",
            what: "denied by `RiskGate::judge`'s per-symbol exposure lane (every check runs it)",
        }],
        absent_means: "Same split as its sibling above, and this is the load-bearing one: on a \
                       live-intent venue it is one of exactly TWO keys \
                       `require_live_risk_budget` demands, so absence REFUSES the mount before any \
                       venue session exists. A compiled default was deliberately not chosen. On a \
                       paper or backtest mount, absence is no ceiling.",
        refuses_live_mount_when_absent: true,
    },
];

/// Every row carrying `name`, in table order.
pub fn ceilings_named(name: &str) -> impl Iterator<Item = &'static Ceiling> + '_ {
    PRE_TRADE_CEILINGS.iter().filter(move |c| c.name == name)
}

/// **The relationship, DERIVED** — every ceiling name that more than one home carries.
///
/// Computed from [`PRE_TRADE_CEILINGS`] rather than written down, so it cannot disagree with the
/// table; `crates/vike-config/tests/ceilings_are_distinct.rs` is what holds each returned name to
/// naming different acts at disjoint enforcement sites, and `vike-trader config show` renders the
/// warning from this call. Returned in table order, deduplicated.
#[must_use]
pub fn shared_names() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for c in PRE_TRADE_CEILINGS {
        if out.contains(&c.name) {
            continue;
        }
        if PRE_TRADE_CEILINGS.iter().filter(|o| o.name == c.name).count() > 1 {
            out.push(c.name);
        }
    }
    out
}

#[path = "ceilings_tests.rs"]
#[cfg(test)]
mod ceilings_tests;
