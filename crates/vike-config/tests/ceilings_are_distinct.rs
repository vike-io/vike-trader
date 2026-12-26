//! The [`vike_config::ceilings`] gate — **two ceilings that share a name must be provably two
//! ceilings**, every site either of them claims must be real CODE, and the relationship between
//! them must be held by something that reads the tree rather than this table.
//!
//! # What this is for
//!
//! MEASURED on the live box: `settings/policy.toml` and the run profile `VIKE_RUN_PROFILE` names
//! both carried `order_value_max`, kept in step by a `# mirrors settings/policy.toml`
//! comment. They do not constrain the same act — the policy key guards four EDGE surfaces and is
//! dropped by `vike_tradehub_core::AdapterPolicy::from` before it can reach `vike_model::RiskLimits`, while
//! the profile key is the one that judges every order the core admits. The relationship was written
//! in a TOML comment and nowhere else, and a comment is exactly as green when it is false.
//!
//! `vike_config::ceilings::PRE_TRADE_CEILINGS` replaced the comment with a table. This file is what
//! makes the table a mechanism rather than a longer comment.
//!
//! # The two tiers, and why the second exists
//!
//! **Tier one compares the table to the tree.** Every declaration and every enforcement site opens
//! and contains what the row says ([`every_claimed_site_exists_and_contains_its_needle`]); a shared
//! name names different acts at disjoint sites ([`a_shared_name_names_two_different_acts`]); each
//! home's operator file names the other's ([`a_shared_name_is_disclosed_at_both_homes`]); an
//! unenforced row says what does the work instead
//! ([`an_unenforced_ceiling_says_what_enforces_the_concept_instead`]); every rendered column
//! carries something to render ([`every_row_is_legible`]).
//!
//! **Tier two is the correction this file was sent back for.** Tier one proves the TABLE is
//! self-consistent; it does not gate the RELATIONSHIP. Fold `Policy::order_value_max` into
//! `vike_model::RiskLimits` and leave this file alone and every tier-one test still passes — the
//! rows did not move, so nothing compared to rows can notice. Three gates therefore read
//! PRODUCTION code:
//!
//! - [`every_enforcement_needle_is_matched_by_code`] — a needle satisfied only by `//` commentary
//!   is not evidence of enforcement. This one is not hypothetical: the `account_positions_value_max` row
//!   claimed the bare quoted `over-account-exposure` in `crates/vike-risk/src/lib.rs`, which
//!   occurs three times there and is a COMMENT every time (the lane builds its reason with
//!   `format!`, so the closing quote never follows the token). Deleting the account lane outright
//!   would have left that row green — this table's own stated defect, inside this table's own fix.
//! - [`every_pre_trade_deny_lane_is_named_or_exempt`] — the deny reasons `vike_risk::RiskGate` can
//!   return are a ROSTER, harvested from the gate's files ([`RISK_GATE_FILES`]). Each must be claimed by a
//!   row or carry a written reason for why it is not an operator-written size ceiling. A NEW
//!   pre-trade ceiling lane reddens until somebody classifies it, which is the `vike_model::VENUES`
//!   playbook aimed at a second roster.
//! - [`the_live_mount_refusal_is_owned_by_exactly_the_rows_that_claim_it`] — the keys
//!   `crates/vike-tradehub-core/src/budget.rs`'s `require_live_risk_budget` refuses a live mount over must
//!   be exactly the rows flagged `refuses_live_mount_when_absent`, and no NAME may carry that flag
//!   from two homes. That is the one axis on which the two `order_value_max`s differ in CODE
//!   rather than in prose, so it is the one a gate can hold.
//!
//! The fourth member of tier two lives where it can be behavioural rather than textual:
//! `crates/vike-tradehub-core/src/policy_tests.rs`'s
//! `a_policy_per_order_ceiling_reaches_nothing_the_mount_carries` projects two `Policy` values
//! differing ONLY in that key and requires the `AdapterPolicy`s to be equal. That is the gate on
//! "`AdapterPolicy::from` starts forwarding the field", and it needs no needle at all.
//!
//! ⚠ Directions are separate tests on purpose, never one loop with several asserts — they fail for
//! different reasons and want different fixes, and a single test reports whichever fired first.
//! Same rule `crates/vike-config/tests/policy_is_consumed.rs` states for its own four. Their number
//! is deliberately not written here; every count this workspace has put in prose has rotted.
//!
//! # What this gate deliberately does NOT do
//!
//! It does not compare the two numbers, because there are no numbers here — the table is static
//! data and a run profile is not loaded by this crate. And it does not require them to agree: they
//! judge different acts, so agreement is not the correct relationship. What an operator needs is to
//! know that both exist and which one judges what.
//!
//! ⚠ **The declared blind spot**: [`deny_lanes`] resolves a deny site's NAMED `RefusalOrderDenial` variant
//! (refusal step 2 made every deny typed: `Self::deny(RefusalOrderDenial::…)`, its word in
//! [`DENIAL_CATALOG_FILE`]). A deny whose denial is computed (`RiskGate`'s impact veto passes an
//! `ImpactDeny`'s own denial through) names no lane this file can read, so those sites are COUNTED
//! instead — [`DYNAMIC_DENY_SITES`] is a ratchet, and a new computed deny fails it rather than
//! slipping past the roster unnoticed.
//!
//! ⚠ **The mirror**: the run profile's operator file lives under `docs/`, which
//! `scripts/publish_mirror.sh` never publishes — `crates/vike-ops/tests/release/publish_mirror_gate.rs`
//! pins that `docs` is absent from ALLOW and asserts the produced tree has none. These are RUNTIME
//! reads, not `include_str!`, so the mirror still COMPILES; but a hard failure there would ship a
//! PERMANENTLY RED test in the public tree. [`read_claimed_file`] therefore skips — loudly, and
//! only when the file's whole TOP-LEVEL DIRECTORY is absent, which is the mirror and nothing else.
//! A file missing while its directory is present is still a hard failure, because that is a rename
//! and renames are what these path-keyed rows exist to catch. Same shape as `vike-core`'s latency
//! pin, which reads `.github/workflows/ci.yml` at run time and skips where there is no workflow.

use std::collections::{BTreeMap, BTreeSet};

use vike_config::ceilings::{PRE_TRADE_CEILINGS, Site};
use vike_config::{Ceiling, ceilings_named, shared_names};

use vike_config::test_support::workspace_root;

/// Every site a row claims, declaration included.
fn sites(c: &'static Ceiling) -> impl Iterator<Item = &'static Site> {
    std::iter::once(&c.declared_at).chain(c.enforced_at.iter())
}

/// Read a file a row (or this gate's own machinery) claims.
///
/// `None` means **this tree does not carry that file's top-level directory at all** — the public
/// source mirror, which ships no `docs/`. Anything else is a hard failure: a file missing from a
/// directory that IS here is a rename, and re-keying the row is the fix.
fn read_claimed_file(file: &str) -> Option<String> {
    let root = workspace_root(env!("CARGO_MANIFEST_DIR"));
    let path = root.join(file);
    match std::fs::read_to_string(&path) {
        Ok(body) => Some(body),
        Err(e) => {
            let top = file.split('/').next().unwrap_or(file);
            if !root.join(top).exists() {
                eprintln!(
                    "SKIPPED for `{file}`: this tree carries no `{top}/` at all, which is the \
                     public source mirror — `scripts/publish_mirror.sh` withholds that directory \
                     deliberately. In the private tree it is always present and this never skips."
                );
                return None;
            }
            panic!(
                "`{file}` is claimed by a `PRE_TRADE_CEILINGS` row and could not be read ({e}), \
                 while `{top}/` IS present — so this is a MOVE, not a mirror.\n\
                 Re-key the row: these rows are keyed by repo-relative path, and a rename \
                 invalidates them silently until this test runs."
            )
        }
    }
}

/// Does `needle` occur somewhere in `body` that a Rust compiler would look at?
///
/// A line is CODE for this purpose when the needle appears before any `//` on it. That is a
/// deliberately conservative reading — it will not credit a needle that only ever occurs after a
/// `//`, which is exactly the case this exists to refuse. It cannot see `/* */`, which this
/// workspace does not use.
fn occurs_outside_a_comment(body: &str, needle: &str) -> bool {
    body.lines().any(|line| line.match_indices(needle).any(|(at, _)| !line[..at].contains("//")))
}

/// `check` over every claimed site of every row whose file this checkout carries, with its body.
fn for_each_readable_site(check: impl Fn(&Ceiling, &Site, &str)) {
    for c in PRE_TRADE_CEILINGS {
        for s in sites(c) {
            let Some(body) = read_claimed_file(s.file) else { continue };
            check(c, s, &body);
        }
    }
}

/// Direction 1 — the claim is checkable, so check it.
#[test]
fn every_claimed_site_exists_and_contains_its_needle() {
    for_each_readable_site(|c, s, body| {
        assert!(
            body.contains(s.needle),
            "{} ({}): `{}` no longer contains `{}`.\n\
             Either the site moved — find the real one and re-point the row — or this ceiling \
             lost its last enforcement, which is the `Policy::max_total_exposure` defect \
             arriving again and must be fixed in the code, not by deleting the row.",
            c.name,
            c.home.label(),
            s.file,
            s.needle,
        );
    });
}

/// Tier two — **a needle a comment can satisfy is not evidence of enforcement.**
///
/// Direction 1 asks whether the text is in the file. That is not the question: a `//` comment
/// ABOUT a lane sits in the same file as the lane, survives the lane's deletion, and keeps the row
/// green. This is the exact failure `vike_config::consumed` exists for (a field name appears in log
/// lines and doc comments, and neither is enforcement), and this table shipped one — the
/// `account_positions_value_max` row's needle matched three comments and never the deny, which builds its
/// reason with `format!`.
///
/// Applied to DECLARATIONS as well as enforcement sites: a `pub` field that exists only in prose
/// is no more real than a lane that does.
#[test]
fn every_enforcement_needle_is_matched_by_code() {
    for_each_readable_site(|c, s, body| {
        assert!(
            occurs_outside_a_comment(body, s.needle),
            "{} ({}): `{}` contains `{}` ONLY inside `//` commentary.\n\
             A comment about a ceiling is exactly as green when the ceiling is gone — which is \
             the whole reason this table replaced a comment. Point the needle at the thing \
             ITSELF (the deny reason string as the code builds it, the `fn` line, the field \
             declaration), not at a sentence describing it.",
            c.name,
            c.home.label(),
            s.file,
            s.needle,
        );
    });
}

/// Direction 2 — **the gate this table exists for.**
///
/// Two rows sharing a name must judge different acts at disjoint sites. The disjointness is on the
/// `(file, needle)` PAIR rather than on the file alone, because one file legitimately holds several
/// lanes (`crates/vike-risk/src/gate.rs` carries the per-order, per-symbol and account lanes side
/// by side) — while the merge this test is here to refuse would land the policy row on the profile
/// row's exact lane.
#[test]
fn a_shared_name_names_two_different_acts() {
    let shared = shared_names();
    assert!(
        !shared.is_empty(),
        "no ceiling name is carried by two homes — if that became true by a key being REMOVED, \
         delete this expectation deliberately; it is here because the collision is the finding"
    );
    for name in shared {
        let rows: Vec<&Ceiling> = ceilings_named(name).collect();

        // The acts must be distinct prose. Identical `guards` on two rows means the table is
        // asserting they ARE one ceiling, in which case they should be one key.
        let acts: BTreeSet<&str> = rows.iter().map(|c| c.guards).collect();
        assert_eq!(
            acts.len(),
            rows.len(),
            "`{name}` is carried by {} homes that claim the same act. Two ceilings with one name \
             and one act are a duplication to resolve, not a table row.",
            rows.len(),
        );

        // …and no enforcement site may be shared between them. THIS is the merge alarm.
        for (i, a) in rows.iter().enumerate() {
            for b in &rows[i + 1..] {
                for sa in a.enforced_at {
                    for sb in b.enforced_at {
                        assert!(
                            !(sa.file == sb.file && sa.needle == sb.needle),
                            "`{name}`: the `{}` row and the `{}` row both claim `{}` / `{}`.\n\
                             Two same-named ceilings enforcing at one site are ONE gate wearing two \
                             keys — and merging two different gates because they share a name is \
                             how a ceiling disappears. If the merge was deliberate, collapse the \
                             rows and say so; if it was not, the fold is the bug.",
                            a.home.label(),
                            b.home.label(),
                            sa.file,
                            sa.needle,
                        );
                    }
                }
            }
        }
    }
}

/// Direction 3 — the ⚠ at each key is gated, so it cannot quietly stop saying a twin exists.
///
/// An operator reading `docs/ops/kill-switches.md` and an operator reading
/// `docs/ops/tradehub-the CI box.md` never see each other's file. Each must therefore learn from
/// their own that the key they are typing has a same-named sibling somewhere else, and be told
/// where. Checked by content, not by a comment claiming it was done.
///
/// ⚠ The file `CeilingHome::PolicySettings::operator_doc()` names (`docs/ops/kill-switches.md`)
/// must disclose every shared key and the sibling file's path.
///
/// ⚠ The run-profile half reads a `docs/` path, so it SKIPS in the public mirror and only there —
/// see this file's module doc.
#[test]
fn a_shared_name_is_disclosed_at_both_homes() {
    for name in shared_names() {
        let rows: Vec<&Ceiling> = ceilings_named(name).collect();
        for a in &rows {
            let Some(doc) = read_claimed_file(a.home.operator_doc()) else { continue };
            assert!(
                doc.contains(name),
                "{}: the operator file for the `{}` home never mentions the key",
                name,
                a.home.label(),
            );
            for b in rows.iter().filter(|b| b.home != a.home) {
                assert!(
                    doc.contains(b.home.operator_doc()),
                    "`{name}` is written in two files, and `{}` never names the other one \
                     (`{}`).\nAn operator editing this file must be told from THIS file that a \
                     same-named ceiling exists elsewhere and judges a different act — that is the \
                     comment this table replaced, and it has to stay checked.",
                    a.home.operator_doc(),
                    b.home.operator_doc(),
                );
            }
        }
    }
}

/// Direction 4 — a ceiling that enforces nothing has to say what does.
#[test]
fn an_unenforced_ceiling_says_what_enforces_the_concept_instead() {
    for c in PRE_TRADE_CEILINGS.iter().filter(|c| !c.is_enforced()) {
        assert!(
            c.absent_means.len() > 80,
            "{} ({}) claims no enforcement site. That is legal, but the row must say what enforces \
             the concept instead — a ceiling reported as set and bound to nothing is the defect \
             `Policy::max_total_exposure` was deleted for.",
            c.name,
            c.home.label(),
        );
    }
}

/// Direction 5 — every column a disclosure surface renders carries something to render.
#[test]
fn every_row_is_legible() {
    for c in PRE_TRADE_CEILINGS {
        assert!(!c.name.is_empty(), "a row has no key name");
        assert!(
            !c.guards.trim().is_empty(),
            "{}: `guards` is the column that distinguishes two \
             rows sharing a name; it cannot be empty",
            c.name
        );
        assert!(
            !c.absent_means.trim().is_empty(),
            "{} ({}): what an unset value means is the difference between `uncapped` and `the \
             daemon refuses to start live`, and this table has BOTH answers in it",
            c.name,
            c.home.label(),
        );
        for s in sites(c) {
            assert!(!s.what.trim().is_empty(), "{}: a site with no description", c.name);
            assert!(
                s.file.starts_with("crates/")
                    || s.file.starts_with("docs/")
                    || s.file.starts_with("settings/"),
                "{}: `{}` is not a repo-root-relative path — a shorthand path is relative to an \
                 unstated base and cannot be checked",
                c.name,
                s.file,
            );
        }
    }
}

/// The one row `vike-trader config show` cannot print a VALUE for must SAY so, rather than being
/// absent from the payload — which is how `max_total_exposure` came to be alive at 500 on a live
/// box and covered by no disclosure at all.
#[test]
fn a_ceiling_whose_value_config_show_cannot_resolve_is_still_in_the_table() {
    let unresolved: Vec<&Ceiling> =
        PRE_TRADE_CEILINGS.iter().filter(|c| !c.home.value_shown_by_config_show()).collect();
    assert!(
        !unresolved.is_empty(),
        "the run-profile home vanished from the table; if a `config show` that resolves run \
         profiles has landed, delete this test deliberately"
    );
    assert!(
        unresolved.iter().any(|c| c.name == "position_value_max"),
        "`position_value_max` (`max_total_exposure` until the trading names) is enforced, \
         mandatory for a live mount, and resolved by no settings file this command reads. It must \
         have a row or the disclosure gap is back."
    );
}

// ─── Tier two: the roster ──────────────────────────────────────────────────────────────────────

/// The pre-trade gate, read at run time so this gate sees the real lanes rather than a list of
/// them. `vike-config` links neither `vike-execution` nor `vike-tradehub-core` (and must not — it sits below
/// both), so a SOURCE read is the only seam available here, and it is the same one every meta-gate
/// in this workspace uses. Two files: `RiskGate`'s methods with their deny sites (`gate.rs`), and the crate root
/// with `RefusalExecutionRisk::denial`'s lane map and the trading-status predicate ([`STATUS_PREDICATE`]), read as
/// one text.
const RISK_GATE_FILES: [&str; 2] = ["crates/vike-risk/src/gate.rs", "crates/vike-risk/src/lib.rs"];

/// Where `RiskGate`'s deny reasons are WORDED: `vike_model::RefusalOrderDenial`'s refusal catalog (refusal
/// step 2). A lane is a variant's declared word, read from this file as `Variant => "id": "word"`.
const DENIAL_CATALOG_FILE: &str = "crates/vike-model/src/orders/refusals.rs";

/// `vike_tradehub_core::require_live_risk_budget` — the only function in the workspace that refuses a mount
/// because a ceiling is absent.
const ARMING_FILE: &str = "crates/vike-tradehub-core/src/budget.rs";

/// Deny reasons `RiskGate` can return that are NOT an operator-written ceiling on order SIZE or
/// EXPOSURE, each with the reason it is not one. A lane leaves this list the day an operator can
/// write a number that arms it from a `policy` row or a run profile's `[risk]` table — at which
/// point it needs a `PRE_TRADE_CEILINGS` row instead.
///
/// ⚠ This is an EXEMPTION table, not a denylist: a lane that is in neither this list nor the table
/// fails the roster test. Being wrong here costs a row that says why; being silent costs the whole
/// point of the table.
const NOT_AN_OPERATOR_SIZE_CEILING: &[(&str, &str)] = &[
    ("invalid-side", "a validity check on the request itself; no number arms it"),
    ("not-a-combo", "a validity check on a combo request; no number arms it"),
    (
        "repeated-leg-symbol",
        "a validity check on a combo request: one symbol named in two legs; no number arms it",
    ),
    ("non-positive-size", "a validity check on the rounded quantity; no number arms it"),
    (
        "the order's terms cannot be placed as stated",
        "a validity check that the order's terms can be placed as the venue states them, the venue's facts \
         judged and no operator number: the order's prices against the venue's own banded price grid (an IBKR \
         market rule, the datahub's row of the symbol: `execution.risk.price_off_band`), and a price, trigger \
         price or size that is no finite number (`execution.risk.terms`, `vike_model::non_finite_refusal`, an \
         order's and a combo's); no number arms it",
    ),
    (
        "account-exposure-unpriced",
        "a fail-closed guard on `account_positions_value_max`'s own sum: a position or live order with no \
         price yet (a restart before the first quote) makes the figure unknowable, so no number \
         arms it; the ceiling it protects is the `account_positions_value_max` row",
    ),
    (
        "halted",
        "the HALT sentinel — a kill switch, armed by a FILE's existence rather than by a ceiling. \
         `policy.halt_admit` tunes how much evidence it demands, which is a mode, not a size cap.",
    ),
    (
        "reduce-only",
        "a flag on the order, not a ceiling: the request itself asked to reduce and would not",
    ),
    (
        "reduce-only-overshoot",
        "armed by a run profile's `block_reduce_only_overshoot`, a BOOLEAN — it refuses an order \
         larger than the position it claims to reduce, so the bound is the position, not a number \
         an operator writes",
    ),
    (
        "below-min-qty",
        "a FLOOR, not a ceiling — it refuses orders that are too SMALL, and its value is the \
         venue's own lot grid on a live mount",
    ),
    (
        "below-min-notional",
        "a FLOOR for the same reason as `below-min-qty`, from the same venue-fetched grid",
    ),
    (
        "quote-rate-stale",
        "a validity check on the conversion rate of a symbol quoted in a currency other than the \
         account's: once the rate is older than the engine's staleness window every number the \
         gate would judge an OPENING order by is a number the market has left, so it is refused \
         (a covered reduce is not); no operator-written number arms it",
    ),
    (
        "no-reference-price",
        "a validity check on a priceless order on a symbol `AdmitSymbol` installed (decision 0173): \
         with no price its notional would be zero and every ceiling above would pass it, so no \
         number arms this one. It is also the NAME of a priceless order the engine cannot price at \
         all (no mark) that the `below-min-notional` floor refuses: that order was refused \
         already, and zero is no verdict on its size (decision 0198)",
    ),
    (
        "no-mark-for-mounted-symbol",
        "the mark floor (`RiskGate::require_mark`, armed by `assemble_engine` for the derived \
         lane twin engine alone): the same validity check as `no-reference-price` for the engine's own \
         MOUNTED symbol, which no tick reaches on a lane twin — with no mark of its own the engine \
         would judge a market order at notional zero and pass every ceiling, so an OPENING order \
         is refused (a covered reduce is not); it asks whether a mark EVER arrived, not whether it \
         is fresh; no operator-written number arms it",
    ),
    (
        "price-collar",
        "a PRICE band (the fat-finger guard), not a size ceiling — and not operator-writable from \
         either file today: `ProfileRisk::to_risk_limits` sets its `price_collar` to `None` on \
         purpose, with the reason written at that line",
    ),
    (
        "rate-limited",
        "a THROUGHPUT ceiling (`orders_per_window_max`/`orders_window_ms`), not a size one. The same \
         distinction `crates/vike-tradehub/src/tradehub_cli/settings.rs`'s `resolve_control_limits` \
         draws for `VIKE_TRADEHUB_CONTROL_RATE` and its `config.tradehub_control_rate` row, which \
         are never `policy` precisely because raising them cannot place a larger order.",
    ),
    ("zero-ratio", "a validity check on a combo leg whose ratio is zero; no number arms it"),
    ("no-mark", "a validity check on a combo leg whose symbol has no mark; no number arms it"),
    (
        "off-grid-qty",
        "a validity check on a combo leg whose size is not a lot multiple — the venue's own lot \
         grid, not an operator-written number",
    ),
    (
        "account-not-running",
        "a trading-status refusal: the account does not run; a state, not a number",
    ),
    (
        "halted: HALT file present",
        "a trading-status refusal: the HALT file is present, a kill switch armed by a FILE's \
         existence; a state, not a number",
    ),
    (
        "this account's orders are held at its arming",
        "a trading-status refusal: the account runs with its orders held at its arming; a state, \
         not a number",
    ),
    (
        "ACCOUNT_NOT_RUNNING",
        "a trading-status refusal: the account was stopped; a state, not a number",
    ),
    (
        "gateway-link-down",
        "a trading-status refusal: the trade link to the gatewayhub is down; a state, not a number",
    ),
    (
        "venue-link-down",
        "a trading-status refusal: the gatewayhub's path to the venue is down; a state, not a number",
    ),
    (
        "mount-budget-latch",
        "a trading-status refusal: the mount's loss budget latched it to closing only; the budget's \
         own numbers are the `mount_loss_max` rows, this lane is the latch's state",
    ),
    (
        "awaiting-first-balance",
        "a trading-status refusal: the account's first balance has not arrived; a state, not a number",
    ),
    (
        "awaiting-reconcile",
        "a trading-status refusal: the account's reconcile pass has not completed; a state, not a \
         number",
    ),
];

/// Deny sites whose reason this gate cannot read because the code COMPUTES it. A ratchet: it may
/// shrink, never grow without somebody saying why.
///
/// Four today. `RiskGate`'s pre-trade impact veto passes an `ImpactDeny`'s own string through, and
/// those knobs (`max_slippage_bps`/`require_fillable`) are not operator-writable from either file
/// (`ProfileRisk::to_risk_limits` leaves both off, with the reason at that line). The other three
/// pass the trading-status predicate's denial through (the early state arm, the halt re-check, the
/// combo's arm); its lanes are read off the predicate's own body ([`STATUS_PREDICATE`]), so the
/// roster sees them. If this number grows, a lane has been added that the roster below cannot see,
/// and the fix is to give it a literal reason or a row — not to bump the constant.
const DYNAMIC_DENY_SITES: usize = 4;

/// The trading-status predicate `RiskGate` passes its state arms' denials through: every
/// `RefusalOrderDenial` variant its body names is a lane of the gate.
const STATUS_PREDICATE: &str = "pub fn trading_status_admits(";

/// `RefusalOrderDenial`'s catalog rows, variant → word, read out of [`DENIAL_CATALOG_FILE`]'s
/// `pub enum RefusalOrderDenial` block only (the file declares other refusal enums whose variant names
/// may repeat).
fn denial_words(catalog: &str) -> BTreeMap<String, String> {
    let Some(start) = catalog.find("pub enum RefusalOrderDenial with ids") else {
        return BTreeMap::new();
    };
    let block = catalog[start..].split("\n    }\n").next().unwrap_or("");
    block
        .lines()
        .filter_map(|line| {
            let (variant, rest) = line.trim().split_once(" => \"")?;
            if variant.is_empty() || !variant.chars().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            let word = rest.split_once("\": \"")?.1.split('"').next()?;
            Some((variant.to_string(), word.to_string()))
        })
        .collect()
}

/// Harvest every deny lane `RiskGate` can return, out of the real source: lane word → the
/// `RefusalOrderDenial` variant that carries it.
///
/// One entry per `return Self::deny(` / `return Self::deny_as(` site, and per site of the same
/// lane in `RiskGate::judge`, which answers a refusal for its caller to build the verdict from
/// (`return Err(`, since the lean order path's L2): the STATEMENT is taken up to its `;`, and the
/// first variant it names as `RefusalOrderDenial::Variant` or `RefusalExecutionRisk::Variant` (a lane that
/// names figures, decision 0319, is the variant of its lane's name) that the catalog holds is looked
/// up — so `Self::deny(RefusalOrderDenial::Halted)` yields `halted`, and
/// `RefusalExecutionRisk::OverAccountExposure { projected, cap }` yields its lane's word all the same. A
/// variant whose lane bears another name is read as the lane `RefusalExecutionRisk::denial` names on the
/// variant's own line (`Self::Terms { .. } => RefusalOrderDenial::BrokenTerms`): derived, never listed. A
/// site that names no catalogued variant (a denial passed through, `Self::refusal(d.denial())`) is
/// COUNTED as dynamic instead (see [`DYNAMIC_DENY_SITES`]). The helpers' own bodies are not `return`
/// sites, so they never count.
/// Every variant the trading-status predicate's body names ([`STATUS_PREDICATE`]) is a lane too: it is
/// what three of the dynamic sites pass through.
///
/// Only the production half of the file is scanned — everything before its `#[cfg(test)]` — so a
/// test that constructs a verdict cannot invent a lane.
fn deny_lanes(src: &str, words: &BTreeMap<String, String>) -> (BTreeMap<String, String>, usize) {
    let prod = src.split("\n#[cfg(test)]").next().unwrap_or(src);
    let token =
        |t: &str| t.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("").to_string();
    // `RefusalExecutionRisk::denial`'s one-line arms: variant → the catalogued lane it answers
    let denial_fn = prod.split("pub fn denial(&self) -> RefusalOrderDenial {").nth(1).unwrap_or("");
    let carried: BTreeMap<String, String> = denial_fn
        .split("\n    }\n")
        .next()
        .unwrap_or("")
        .lines()
        .filter_map(|line| line.split_once("=> RefusalOrderDenial::"))
        .filter(|&(_, lane)| words.contains_key(&token(lane)))
        .flat_map(|(arm, lane)| arm.split("Self::").skip(1).map(move |v| (token(v), token(lane))))
        .collect();
    let mut lanes = BTreeMap::new();
    let mut dynamic = 0usize;
    for call in ["return Self::deny(", "return Self::deny_as(", "return Err("] {
        let mut rest = prod;
        while let Some(at) = rest.find(call) {
            rest = &rest[at + call.len()..];
            let stmt = rest.split(';').next().unwrap_or("");
            let named = |prefix: &str| {
                stmt.split(prefix).skip(1).map(token).find_map(|v| {
                    let lane = match carried.get(&v) {
                        Some(lane) if prefix == "RefusalExecutionRisk::" => lane.clone(),
                        _ => v.clone(),
                    };
                    words
                        .contains_key(&lane)
                        .then(|| (stmt.find(&format!("{prefix}{v}")).unwrap_or(usize::MAX), lane))
                })
            };
            let variant = [named("RefusalOrderDenial::"), named("RefusalExecutionRisk::")]
                .into_iter()
                .flatten()
                .min()
                .map(|(_, v)| v);
            match variant.and_then(|v| words.get(&v).map(|w| (w.clone(), v.clone()))) {
                Some((word, v)) => {
                    lanes.insert(word, v);
                }
                None => dynamic += 1,
            }
        }
    }
    if let Some(at) = prod.find(STATUS_PREDICATE) {
        let body = prod[at..].split("\n}\n").next().unwrap_or("");
        for named in body.split("RefusalOrderDenial::").skip(1) {
            let variant = named.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
            if let Some(word) = words.get(variant) {
                lanes.insert(word.clone(), variant.to_string());
            }
        }
    }
    (lanes, dynamic)
}

/// Does a table needle cite `variant` as a deny call's argument (`RefusalOrderDenial::X)` or
/// `RefusalOrderDenial::X,`, or the lane's figures `RefusalExecutionRisk::X { …`), so a needle for
/// `OverMaxExposure` can never claim a longer variant name?
fn needle_names_variant(needle: &str, variant: &str) -> bool {
    let cites = |prefix: &str| {
        [")", ",", " {"].iter().any(|end| needle.contains(&format!("{prefix}{variant}{end}")))
    };
    cites("RefusalOrderDenial::") || cites("RefusalExecutionRisk::")
}

/// Tier two — **the deny lanes are a roster, and this table must cover it.**
///
/// The table's tier-one gates all compare rows to rows, so a NEW pre-trade ceiling — a fresh
/// `Self::deny` armed by a fresh `[risk]` key — lands with every one of them green and the
/// disclosure surface silent about it. This is the `vike_model::VENUES` playbook aimed at a second
/// roster: the set is DERIVED from the code, and a member is either a covered row or an exempt row
/// with a written reason.
#[test]
fn every_pre_trade_deny_lane_is_named_or_exempt() {
    // Each file's production half, joined: `deny_lanes` cuts at the first `#[cfg(test)]` it meets.
    let mut src = String::new();
    for file in RISK_GATE_FILES {
        let Some(body) = read_claimed_file(file) else { return };
        src.push_str(body.split("\n#[cfg(test)]").next().unwrap_or(&body));
        src.push('\n');
    }
    let Some(catalog) = read_claimed_file(DENIAL_CATALOG_FILE) else { return };
    let words = denial_words(&catalog);
    assert!(
        words.len() > 5,
        "read only {words:?} from `{DENIAL_CATALOG_FILE}` — the catalog reader has stopped matching \
         `RefusalOrderDenial`'s `Variant => \"id\": \"word\"` rows. Re-read the enum before touching anything else."
    );
    let (lanes, dynamic) = deny_lanes(&src, &words);
    assert!(
        lanes.len() > 5,
        "harvested only {lanes:?} from {RISK_GATE_FILES:?} — the extractor has stopped matching the \
         real call sites, which would make this whole test vacuously green. Re-read `RiskGate`'s \
         `deny` call shape before touching anything else."
    );
    assert_eq!(
        dynamic, DYNAMIC_DENY_SITES,
        "{RISK_GATE_FILES:?} now have {dynamic} deny site(s) whose reason this gate cannot read \
         (it was {DYNAMIC_DENY_SITES}). A computed reason names no lane, so the roster below cannot \
         see it. Give the new site a literal reason, or — if it is genuinely a pass-through of an \
         already-classified verdict — raise this constant WITH the reason written on it."
    );

    let exempt: BTreeSet<&str> = NOT_AN_OPERATOR_SIZE_CEILING.iter().map(|(l, _)| *l).collect();
    for (lane, why) in NOT_AN_OPERATOR_SIZE_CEILING {
        assert!(!why.trim().is_empty(), "{lane}: an exemption with no reason is not an exemption");
        assert!(
            lanes.contains_key(*lane),
            "`{lane}` is exempted here but {RISK_GATE_FILES:?} no longer deny on it. Delete the \
             row — a stale exemption is how a lane that comes BACK slips past this roster."
        );
    }

    for (lane, variant) in &lanes {
        // ⚠ A row claims a lane only by citing its VARIANT as a deny call's argument
        // (`RefusalOrderDenial::X)` / `RefusalOrderDenial::X,`, `needle_names_variant`), never by a bare token:
        // a DECLARATION needle is an identifier (`pub leverage_max`, `fn guardrail_capabilities`)
        // which could acquire a lane's word by pure coincidence as either roster grows, and a
        // declaration is not evidence that a lane is enforced. (Before refusal step 2 the same rule
        // was "the needle must spell the reason's opening quote"; the reasons now live in the
        // catalog, so the deny call naming the variant is the code that enforces the lane.)
        let claimed: Vec<&Ceiling> = PRE_TRADE_CEILINGS
            .iter()
            .filter(|c| c.enforced_at.iter().any(|s| needle_names_variant(s.needle, variant)))
            .collect();
        let is_exempt = exempt.contains(lane.as_str());
        assert!(
            !(claimed.is_empty() && !is_exempt),
            "`RiskGate` can refuse an order with `{lane}` and NOTHING classifies it.\n\
             It is a pre-trade refusal an operator will meet, so it is one of two things:\n  \
             (a) an operator-written ceiling — give it a `PRE_TRADE_CEILINGS` row naming the file \
             it is written in, the act it judges and what an unset value means; or\n  \
             (b) not one — add it to `NOT_AN_OPERATOR_SIZE_CEILING` with the reason.\n\
             Leaving it unclassified is how `max_total_exposure` came to be enforced, mandatory \
             for a live mount, and in no payload `config show` printed."
        );
        assert!(
            !(is_exempt && !claimed.is_empty()),
            "`{lane}` is BOTH exempted as not-an-operator-ceiling and claimed by {} — one of the \
             two is wrong, and while they disagree neither is evidence.",
            claimed
                .iter()
                .map(|c| format!("{} ({})", c.name, c.home.label()))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
}

/// Every key `require_live_risk_budget` refuses a live mount over, harvested from its own source.
///
/// `missing.push` is that function's private idiom, and the scan stops at the file's `#[cfg(test)]`
/// so a test fixture cannot invent a key.
fn live_runtime_required_keys(src: &str) -> BTreeSet<String> {
    const PUSH: &str = "missing.push(\"";
    let prod = src.split("\n#[cfg(test)]").next().unwrap_or(src);
    let mut out = BTreeSet::new();
    let mut rest = prod;
    while let Some(at) = rest.find(PUSH) {
        rest = &rest[at + PUSH.len()..];
        if let Some(end) = rest.find('"') {
            out.insert(rest[..end].to_string());
        }
    }
    out
}

/// Tier two — **the live-mount refusal has exactly one owner, and the table names it.**
///
/// This is the one axis on which the two `order_value_max`s differ in CODE rather than in
/// prose: absence of the run profile's key REFUSES a live mount pre-connect
/// (`EngineError::MissingRiskBudget`, the daemon exits failure); absence of the
/// `policy.order_value_max` row changes nothing anywhere.
/// `crates/vike-tradehub-core/src/policy.rs`'s module doc calls moving that
/// refusal "a decision, not plumbing" — so it must not be movable without a red test, and the
/// second assertion is what makes it one: no NAME may carry the flag from two homes, because two
/// ceilings that both refuse the mount are no longer distinguishable by the only structural
/// difference between them.
#[test]
fn the_live_mount_refusal_is_owned_by_exactly_the_rows_that_claim_it() {
    let Some(src) = read_claimed_file(ARMING_FILE) else { return };
    let from_code = live_runtime_required_keys(&src);
    assert!(
        !from_code.is_empty(),
        "no `missing.push` literal found in `{ARMING_FILE}` — either `require_live_risk_budget` \
         stopped refusing anything (a LIVE-TRADING gate disappearing, which is the finding, not a \
         reason to relax this) or its idiom changed and this extractor must follow it"
    );

    let claimed: BTreeSet<String> = PRE_TRADE_CEILINGS
        .iter()
        .filter(|c| c.refuses_live_mount_when_absent)
        .map(|c| c.name.to_string())
        .collect();
    assert_eq!(
        from_code, claimed,
        "`require_live_risk_budget` refuses a live mount over {from_code:?} while \
         `PRE_TRADE_CEILINGS` flags {claimed:?}.\n\
         If a key JOINED the refusal, a live box that used to start now exits FAILURE when it is \
         absent — say so on its row (`refuses_live_mount_when_absent`), because `absent_means` is \
         what `vike-trader config show` prints and an operator reading `uncapped` there would be \
         reading the opposite of the truth. If a key LEFT it, absence silently became `uncapped` \
         on a live mount, which is the direction that trades."
    );

    for name in shared_names() {
        let owners: Vec<&Ceiling> =
            ceilings_named(name).filter(|c| c.refuses_live_mount_when_absent).collect();
        assert!(
            owners.len() <= 1,
            "`{name}` is flagged as refusing the live mount from {} homes ({}).\n\
             The two same-named ceilings are then indistinguishable on the ONE axis where they \
             differ in code rather than in prose. If the refusal genuinely moved, it moved — and \
             moving it is the decision `crates/vike-tradehub-core/src/policy.rs` declines to make silently.",
            owners.len(),
            owners.iter().map(|c| c.home.label()).collect::<Vec<_>>().join(", "),
        );
    }
}
