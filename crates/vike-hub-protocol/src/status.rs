//! **The status block every hub daemon answers about itself**: the tradehub's, the datahub's, the backtesthub's and the
//! gatewayhub's `Request::Status` and the strategy builder's `builder::Request::Status` all answer one
//! [`DaemonStatus`], declared here, below every client, so no hub keeps a copy of it and a reader of one daemon's block
//! reads every daemon's. A new daemon answers the same block and is one more row where a reader lists the daemons.
//!
//! # What it says, and what it never says
//!
//! Who answered, its build, when it started and how long it has run, whether it serves, its ERROR and WARN lines since
//! it started, and the numbers it owns ([`DaemonStatus::facts`]: connections, sessions, work in flight).
//!
//! ⚠ **Nothing about trading**: no account, position, order, armed venue or credential, and the log lines are TOTALS,
//! never per target (a target is a module path, and a bridge's names its venue). That is what lets every role read
//! it, the lowest included. A daemon's fact that says more stays on that daemon's own verb, never here: the
//! gatewayhub's kept-list refusals, credentialed venues and budget rows are its `GatewayStatus` answer.
//!
//! # Wire
//!
//! A hub answers the verb where it advertises [`crate::features::FEATURE_DAEMON_STATUS`], and a client refuses
//! client-side against one that does not (decision 0112). Every field after `ready` is additive, so a reader decodes
//! an older daemon's block and a newer one's alike. ⚠ No field is skipped when empty: the strategy builder's wire is
//! POSITIONAL msgpack ([`crate::child_pipe`]), where a skipped field shifts every one after it.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// One daemon's word about itself ([`self`]'s module doc).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct DaemonStatus {
    /// Which daemon answered, by the word an operator types after `vike-backend` (`tradehub`, `datahub`,
    /// `gatewayhub`, `backtesthub`, `strategy-builder`).
    // Its code in a msgpack body ([`DAEMONS`]), its word in JSON.
    #[serde(with = "daemon_word::text")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
    pub daemon: String,
    /// Its build: `vike_buildinfo::summary()` (`git <sha> clean, built …`). Empty when the process was handed none.
    pub build: String,
    /// When its counting began (its log subscriber's start, the first moments of the process), epoch ms on its clock.
    pub started_ms: i64,
    /// How long it has run since then, in ms.
    pub uptime_ms: u64,
    /// It serves its verbs. `false` is a daemon still starting: the tradehub's starting door, which answers this verb
    /// and refuses every other one.
    pub ready: bool,
    /// Its ERROR and WARN lines since it started, summed over every target. `None`: the process counts none (no
    /// `vike_log::init` ran in it), which is never "no line".
    #[serde(default)]
    pub log_lines: Option<LogLineTotals>,
    /// The numbers the daemon owns, by name, in its order. Names a reader may look for: [`FACT_CONNECTIONS`],
    /// [`FACT_EPOCH`] and the gatewayhub's [`FACT_STREAM_SESSIONS`] and [`FACT_FETCHES_RUNNING`].
    #[serde(default)]
    pub facts: Vec<DaemonFact>,
}

/// A daemon's ERROR and WARN lines since it started, every target summed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct LogLineTotals {
    pub errors: u64,
    pub warnings: u64,
    /// When its newest ERROR line was logged, epoch ms on its clock; `0` = none yet. What tells a count that is still
    /// rising from one left over from the start.
    #[serde(default)]
    pub latest_error_ms: i64,
}

/// One number a daemon owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct DaemonFact {
    // Its code in a msgpack body ([`FACTS`]), its word in JSON.
    #[serde(with = "fact_name::text")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
    pub name: String,
    pub value: u64,
}

/// Authenticated connections right now.
pub const FACT_CONNECTIONS: &str = "connections";
/// A number minted per process start: a new one is a restart.
pub const FACT_EPOCH: &str = "epoch";
/// The gatewayhub's open `stream` sessions.
pub const FACT_STREAM_SESSIONS: &str = "stream_sessions";
/// The gatewayhub's fetches running right now.
pub const FACT_FETCHES_RUNNING: &str = "fetches_running";

/// Every daemon's word ([`DaemonStatus::daemon`]), its CODE on a binary wire its place here (`crate::wire_code`'s
/// rule: a msgpack body carries the number, JSON the word). Append only: a code is for good. A word not here (a
/// newer daemon's) crosses as its text.
pub const DAEMONS: [&str; 5] =
    ["tradehub", "datahub", "gatewayhub", "backtesthub", "strategy-builder"];

/// Every fact's name ([`DaemonFact::name`]), coded as [`DAEMONS`] are. Append only.
pub const FACTS: [&str; 4] =
    [FACT_CONNECTIONS, FACT_EPOCH, FACT_STREAM_SESSIONS, FACT_FETCHES_RUNNING];

/// The place of `word` in `list`, as a code.
fn place_of(list: &[&str], word: &str) -> Option<usize> {
    list.iter().position(|known| *known == word)
}

crate::vocabulary! {
    /// A daemon's word ([`DAEMONS`]).
    mod daemon_word: String as "daemon" {
        code: |v: &String| place_of(&DAEMONS, v).map_or(u64::MAX, |at| u64::try_from(at).unwrap_or(u64::MAX)),
        from_code: |c: u64| usize::try_from(c).ok().and_then(|at| DAEMONS.get(at)).map(|w| (*w).to_owned()),
        word: |v: &String| v.clone(),
        from_word: |w: &str| place_of(&DAEMONS, w).map(|_| w.to_owned()),
    }
}

crate::vocabulary! {
    /// A fact's name ([`FACTS`]).
    mod fact_name: String as "daemon fact" {
        code: |v: &String| place_of(&FACTS, v).map_or(u64::MAX, |at| u64::try_from(at).unwrap_or(u64::MAX)),
        from_code: |c: u64| usize::try_from(c).ok().and_then(|at| FACTS.get(at)).map(|w| (*w).to_owned()),
        word: |v: &String| v.clone(),
        from_word: |w: &str| place_of(&FACTS, w).map(|_| w.to_owned()),
    }
}

impl DaemonStatus {
    /// The block of `daemon` as of now: its counting began at `since` (`None`: a process that counts nothing, a
    /// test, reads up 0 ms).
    #[must_use]
    pub fn read_now(
        daemon: &str,
        build: String,
        ready: bool,
        since: Option<Instant>,
        log_lines: Option<LogLineTotals>,
        facts: Vec<DaemonFact>,
    ) -> Self {
        let uptime = since.map_or(Duration::ZERO, |since| since.elapsed());
        let uptime_ms = u64::try_from(uptime.as_millis()).unwrap_or(u64::MAX);
        let started = SystemTime::now().checked_sub(uptime).unwrap_or(UNIX_EPOCH);
        let started_ms = started
            .duration_since(UNIX_EPOCH)
            .map_or(0, |span| i64::try_from(span.as_millis()).unwrap_or(i64::MAX));
        DaemonStatus {
            daemon: daemon.to_string(),
            build,
            started_ms,
            uptime_ms,
            ready,
            log_lines,
            facts,
        }
    }

    /// The value of the fact named `name`, `None` when the daemon states none.
    #[must_use]
    pub fn fact(&self, name: &str) -> Option<u64> {
        self.facts.iter().find(|fact| fact.name == name).map(|fact| fact.value)
    }
}

impl DaemonFact {
    /// The fact `name` = `value`; a count past `u64` saturates.
    pub fn new(name: &str, value: impl TryInto<u64>) -> Self {
        DaemonFact { name: name.to_string(), value: value.try_into().unwrap_or(u64::MAX) }
    }
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod status_tests;
