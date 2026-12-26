//! **`config.tariff_limits`'s grammar** — the research cloud's ONE table of limits by tariff (the cloud plan's row
//! 4.6, counted in CPU UNITS since decision 0330), and the one parser both the write and the load run, and the
//! backtesthub reads it with.
//!
//! The row is `name:units/period:at_once=N:cap=N` entries joined by commas,
//! `basic:50/day:at_once=1:cap=60,plus:3000/month:at_once=2:cap=600`: a tariff's name, the UNITS it is credited each
//! period (1 unit = 1 CPU-second of the research cloud's box, measured per job), the period (`day`: reset at 00:00
//! UTC, the rest dropped; `month`: credited monthly, the rest carried over), how many of a user's jobs RUN at once
//! (`at_once`), and the most units ONE job may spend (`cap`: past it the job is stopped). ⚠ The figures are a HOSTED
//! server's own row, written there and never in code (the public mirror ships no tariff figure).
//!
//! **A tariff's ID** is an optional `id=X` part, and is its name when left out. Each user's ledger of units left is
//! kept by the id, never by the name the site's pass names (`Tariff::id`), so a RENAMED tariff keeps every ledger by
//! keeping its old name as its id: `basic:50/day:at_once=1:cap=60` renamed is
//! `starter:50/day:at_once=1:cap=60:id=basic`. A new id is another tariff, which starts each ledger afresh.
//!
//! **The RUNS form still LOADS** (`TariffEntry::RunsForm`): an entry with no `=` is read by the grammar before units,
//! `name:runs/period:paper[:id]`, and checked by its rules, so a store written before units boots (a stored row the
//! load refused would stop the tradehub at the deploy: `crate::mirror`'s `apply_rows` marks the seal). It meters
//! NOTHING: the backtesthub closes a connection naming such a tariff until the row is rewritten in units.
//! `// shortcut: the runs form loads only so a store written before units boots; delete this branch once no hosted
//! row holds it.`
//!
//! **Absent is every own install**: no table, and a caller with no tariff (every connection until the site's signed
//! pass names one, the cloud plan's row 10.3) has no quota at all. Every rule below is a refusal at the write and at the
//! load (`Config::apply`), so a stored row the reader cannot parse does not exist.

use crate::refusals::RefusalConfig;

/// How often a tariff's units are credited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaPeriod {
    /// Every UTC day at 00:00: the day's units REPLACE what was left.
    Day,
    /// Every month from the day the tariff started: the month's units are ADDED to what was left.
    Month,
}

/// One row of the table, in units: a tariff and its limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tariff {
    /// The tariff's name, the word the site's pass names it by: a lower-case letter or digit, then `[a-z0-9_-]`, at
    /// most [`MAX_TARIFF_NAME`] characters.
    pub name: String,
    /// The tariff's stable id, what its users' ledgers are kept by (the module doc): the entry's `id=` part, else
    /// [`Self::name`]. The alphabet and length of a name, and unique in the table.
    pub id: String,
    /// The units credited each [`Self::period`], at least 1.
    pub units: u64,
    /// How often they are credited.
    pub period: QuotaPeriod,
    /// How many of one user's jobs RUN at once, at least 1 (the rest wait in the queue).
    pub at_once: u32,
    /// The most units one job may spend, at least 1: past it the job is stopped.
    pub cap: u64,
}

/// One entry of the table: a tariff in units, or one of the runs form, which loads and meters nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TariffEntry {
    /// A tariff in units.
    Units(Tariff),
    /// An entry still written in the runs form (`name:runs/period:paper[:id]`, before units): it loads so the store
    /// boots, and a connection naming it is closed until the row is rewritten in units (the module doc).
    RunsForm {
        /// The tariff's name.
        name: String,
    },
}

impl TariffEntry {
    /// The tariff's name, whichever form it is written in.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            TariffEntry::Units(tariff) => &tariff.name,
            TariffEntry::RunsForm { name } => name,
        }
    }
}

/// The longest tariff name, in characters (`RefusalConfig::TariffLimitsName` states it).
pub const MAX_TARIFF_NAME: usize = 32;

/// The longest an offending token is repeated in a refusal, in characters: a value pasted into the wrong key is not
/// printed whole.
const SHOWN_CHARS: usize = 24;

/// `s`, cut to [`SHOWN_CHARS`] characters with an ellipsis when it was longer.
fn shown(s: &str) -> String {
    if s.chars().count() <= SHOWN_CHARS {
        return s.to_string();
    }
    let head: String = s.chars().take(SHOWN_CHARS).collect();
    format!("{head}…")
}

/// Parse `config.tariff_limits`: one [`TariffEntry`] per entry, in the order written, empty for the empty string (no
/// table), or the refusal naming the rule the value broke.
///
/// Grammar, every rule a refusal rather than a repair:
/// - entries are joined by `,`; no whitespace anywhere, no empty entry or part;
/// - an entry with a `=` is the units form `name:units/period:at_once=N:cap=N`, with an optional `:id=X`, its `key=`
///   parts in any order, each once; `units`, `at_once` and `cap` whole numbers in digits, each at least 1;
/// - an entry with no `=` is the runs form `name:runs/period:paper` or `name:runs/period:paper:id` ([`TariffEntry::RunsForm`]):
///   `runs` at least 1, `paper` a whole number, 0 allowed;
/// - `name` and `id` are each a lower-case letter or digit, then `[a-z0-9_-]`, at most [`MAX_TARIFF_NAME`]
///   characters; each name appears once and each id once (an id left out is the name);
/// - `period` is `day` or `month`.
pub fn parse_tariff_limits(value: &str) -> Result<Vec<TariffEntry>, RefusalConfig> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let mut parsed: Vec<(TariffEntry, String)> = Vec::new();
    for entry in value.split(',') {
        let (tariff, id) = entry_of(entry)?;
        if parsed.iter().any(|(seen, _)| seen.name() == tariff.name()) {
            return Err(RefusalConfig::TariffLimitsTwice { name: tariff.name().to_string() });
        }
        if parsed.iter().any(|(_, seen)| *seen == id) {
            return Err(RefusalConfig::TariffLimitsTwice { name: id });
        }
        parsed.push((tariff, id));
    }
    Ok(parsed.into_iter().map(|(entry, _)| entry).collect())
}

/// One entry and its id, or the refusal for it.
fn entry_of(entry: &str) -> Result<(TariffEntry, String), RefusalConfig> {
    let shape = || RefusalConfig::TariffLimitsShape { entry: shown(entry) };
    if entry.is_empty() || entry.chars().any(char::is_whitespace) {
        return Err(shape());
    }
    if entry.contains('=') {
        let tariff = units_form(entry)?;
        let id = tariff.id.clone();
        return Ok((TariffEntry::Units(tariff), id));
    }
    runs_form(entry)
}

/// The name, the credit and its period of an entry's first two parts, checked: what both forms open with.
fn credit_of<'a>(
    entry: &str,
    name: &'a str,
    credit: &'a str,
) -> Result<(&'a str, QuotaPeriod), RefusalConfig> {
    let (count, period) = credit
        .split_once('/')
        .ok_or_else(|| RefusalConfig::TariffLimitsShape { entry: shown(entry) })?;
    if !valid_name(name) {
        return Err(RefusalConfig::TariffLimitsName { name: shown(name) });
    }
    let period = match period {
        "day" => QuotaPeriod::Day,
        "month" => QuotaPeriod::Month,
        other => {
            return Err(RefusalConfig::TariffLimitsPeriod {
                name: name.to_string(),
                period: shown(other),
            });
        }
    };
    Ok((count, period))
}

/// A units-form entry, `name:units/period:at_once=N:cap=N[:id=X]`, or the refusal for it.
fn units_form(entry: &str) -> Result<Tariff, RefusalConfig> {
    let shape = || RefusalConfig::TariffLimitsShape { entry: shown(entry) };
    let mut parts = entry.split(':');
    let (Some(name), Some(credit)) = (parts.next(), parts.next()) else { return Err(shape()) };
    let (units, period) = credit_of(entry, name, credit)?;
    let units = at_least_one(name, "units", units)?;
    let (mut at_once, mut cap, mut id) = (None, None, None);
    for part in parts {
        let (key, value) = part.split_once('=').ok_or_else(shape)?;
        let slot = match key {
            "at_once" => &mut at_once,
            "cap" => &mut cap,
            "id" => &mut id,
            _ => return Err(shape()),
        };
        if slot.replace(value).is_some() || value.is_empty() {
            return Err(shape());
        }
    }
    let (Some(at_once), Some(cap)) = (at_once, cap) else { return Err(shape()) };
    let at_once = u32::try_from(at_least_one(name, "jobs at once", at_once)?).map_err(|_| {
        RefusalConfig::TariffLimitsCount {
            name: name.to_string(),
            what: "jobs at once",
            digits: shown(at_once),
        }
    })?;
    let cap = at_least_one(name, "units a job", cap)?;
    let id = id.unwrap_or(name);
    if !valid_name(id) {
        return Err(RefusalConfig::TariffLimitsName { name: shown(id) });
    }
    Ok(Tariff { name: name.to_string(), id: id.to_string(), units, period, at_once, cap })
}

/// A runs-form entry, `name:runs/period:paper[:id]`, checked by the rules it was written under, and its id.
fn runs_form(entry: &str) -> Result<(TariffEntry, String), RefusalConfig> {
    let shape = || RefusalConfig::TariffLimitsShape { entry: shown(entry) };
    let mut parts = entry.split(':');
    let (Some(name), Some(credit), Some(paper), id, None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(shape());
    };
    if id == Some("") {
        return Err(shape());
    }
    let (runs, _) = credit_of(entry, name, credit)?;
    let id = id.unwrap_or(name);
    if !valid_name(id) {
        return Err(RefusalConfig::TariffLimitsName { name: shown(id) });
    }
    at_least_one(name, "runs", runs)?;
    u32::try_from(count(name, "paper strategies", paper)?).map_err(|_| {
        RefusalConfig::TariffLimitsCount {
            name: name.to_string(),
            what: "paper strategies",
            digits: shown(paper),
        }
    })?;
    Ok((TariffEntry::RunsForm { name: name.to_string() }, id.to_string()))
}

/// Whether `name` is a tariff name: a lower-case letter or digit, then `[a-z0-9_-]`, at most [`MAX_TARIFF_NAME`].
fn valid_name(name: &str) -> bool {
    let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    name.len() <= MAX_TARIFF_NAME
        && name.bytes().next().is_some_and(word)
        && name.bytes().all(|b| word(b) || b == b'_' || b == b'-')
}

/// `digits` as a count of `what` for the tariff `name`, or the refusal for it.
fn count(name: &str, what: &'static str, digits: &str) -> Result<u64, RefusalConfig> {
    let refused =
        || RefusalConfig::TariffLimitsCount { name: name.to_string(), what, digits: shown(digits) };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refused());
    }
    digits.parse::<u64>().map_err(|_| refused())
}

/// [`count`], refused at 0 ([`RefusalConfig::TariffLimitsZero`]): a tariff of 0 of `what` refuses every run.
fn at_least_one(name: &str, what: &'static str, digits: &str) -> Result<u64, RefusalConfig> {
    match count(name, what, digits)? {
        0 => Err(RefusalConfig::TariffLimitsZero { name: name.to_string(), what }),
        n => Ok(n),
    }
}

#[path = "tariffs_tests.rs"]
#[cfg(test)]
mod tariffs_tests;
