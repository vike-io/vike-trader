//! [`EquitySample`]: one point on an equity curve, and [`EquitySeries`], whose curve it is (one account's, the
//! node's `TOTAL` or another currency group's `TOTAL_<CCY>`). Emitted by the vike-core equity sampler, persisted
//! as the `kind=equity` HistoryStore series, read back through the datahub. Pure data — no I/O.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Asset;
use crate::accounts::account_keys::AccountRef;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EquitySample {
    pub timestamp: i64,
    /// Whose curve this point is on. Named `venue` for its serde key, which is the word ([`EquitySeries`]).
    pub venue: EquitySeries,
    pub equity: f64,
    pub realized: f64,
    pub unrealized: f64,
    pub missing_prices: u32,
}

/// The primary currency group's series, and the prefix of every other group's.
const TOTAL: &str = "TOTAL";

/// **Whose equity curve an [`EquitySample`] is a point of**, written as its WORD in every format: the serde of
/// [`EquitySample::venue`], the store's `symbol=` partition and the datahub's columns run.
///
/// | Series | Word |
/// |---|---|
/// | `Account`, a venue's default account | the venue word, `binance`: the series every account of the venue wrote before the split |
/// | `Account`, a labelled account | its routing key's word ([`AccountRef::word`]), `binance#PERP` |
/// | `Total`, the primary currency group's sum | `TOTAL` |
/// | `Group`, another currency group's sum | `TOTAL_<code>`, `TOTAL_EUR` (the dollar group `TOTAL_USD`) |
///
/// No account word starts with `TOTAL` (a venue word is lower case), so [`Self::from_word`] reads exactly what
/// `Display` writes. A word it does not read refuses the read: a JSON reply, a columns body, a store scan.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum EquitySeries {
    /// One account's curve.
    Account(AccountRef),
    /// The sum of the accounts of the node's PRIMARY currency group.
    Total,
    /// The sum of the accounts of another currency group.
    Group(Asset),
}

impl EquitySeries {
    /// The series `word` names ([`EquitySeries`]'s table), or `None` when it names none: `TOTAL_` with no code or a
    /// code no [`Asset`] holds, a word starting `TOTAL` with no `_`, a word that is no account key.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        match word.strip_prefix(TOTAL) {
            Some("") => Some(EquitySeries::Total),
            Some(rest) => {
                rest.strip_prefix('_').and_then(Asset::from_word).map(EquitySeries::Group)
            }
            None => AccountRef::from_word(word).ok().map(EquitySeries::Account),
        }
    }
}

impl fmt::Display for EquitySeries {
    /// The word ([`EquitySeries`]'s table), written without an allocation.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EquitySeries::Account(account) => fmt::Display::fmt(account, f),
            EquitySeries::Total => f.write_str(TOTAL),
            EquitySeries::Group(code) => write!(f, "{TOTAL}_{}", code.word()),
        }
    }
}

impl fmt::Debug for EquitySeries {
    /// The word QUOTED, as the `String` it replaced printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string(), f)
    }
}

/// The series' kind on a binary wire (`[kind, …]`): a code is for good.
const ACCOUNT: u8 = 0;
const TOTAL_KIND: u8 = 1;
const GROUP: u8 = 2;

impl Serialize for EquitySeries {
    /// The word, as a string, in a readable form (JSON: the bytes the `String` field wrote). In a binary one (msgpack,
    /// our own wires: the owner's rule of 2026-12-02) its kind and numbers: `[0, venue code]` for a venue's default
    /// account, `[0, venue code, label]` for a labelled one (the operator's own word), `[1]` for `TOTAL`, `[2, currency]`
    /// for another group's sum.
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        if s.is_human_readable() {
            return s.collect_str(self);
        }
        match self {
            EquitySeries::Account(account) => {
                let label = account.label.text();
                let mut seq = s.serialize_seq(Some(2 + usize::from(label.is_some())))?;
                seq.serialize_element(&ACCOUNT)?;
                seq.serialize_element(&account.venue.code())?;
                if let Some(label) = label {
                    seq.serialize_element(label)?;
                }
                seq.end()
            }
            EquitySeries::Total => {
                let mut seq = s.serialize_seq(Some(1))?;
                seq.serialize_element(&TOTAL_KIND)?;
                seq.end()
            }
            EquitySeries::Group(code) => {
                let mut seq = s.serialize_seq(Some(2))?;
                seq.serialize_element(&GROUP)?;
                seq.serialize_element(code.word())?;
                seq.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for EquitySeries {
    /// [`EquitySeries::from_word`], from a string or msgpack bytes (a readable form, an older peer), or the binary
    /// form's `[kind, …]`; any other word or number is refused, naming it.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Series;
        impl<'de> serde::de::Visitor<'de> for Series {
            type Value = EquitySeries;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "an equity series: an account key, `TOTAL` or `TOTAL_<code>`, or its [kind, …]",
                )
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<EquitySeries, E> {
                EquitySeries::from_word(word)
                    .ok_or_else(|| E::custom(format!("{word:?} names no equity series")))
            }

            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<EquitySeries, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<EquitySeries, A::Error> {
                use serde::de::Error;
                let kind: u8 =
                    seq.next_element()?.ok_or_else(|| A::Error::invalid_length(0, &self))?;
                let series = match kind {
                    ACCOUNT => {
                        let code: u8 = seq
                            .next_element()?
                            .ok_or_else(|| A::Error::invalid_length(1, &self))?;
                        let venue = crate::Venue::from_code(code).ok_or_else(|| {
                            // not-a-refusal: serde's own words for a series no build writes; its frame does not decode
                            A::Error::custom(format!("no venue of this build has the code {code}"))
                        })?;
                        let label = match seq.next_element::<String>()? {
                            None => crate::accounts::account_keys::AccountLabel::Default,
                            Some(text) => crate::accounts::account_keys::AccountLabel::parse(&text)
                                // not-a-refusal: serde's own words for a series no build writes; its frame does not decode
                                .map_err(|why| A::Error::custom(format!("{text:?}: {why}")))?,
                        };
                        EquitySeries::Account(AccountRef { venue, label })
                    }
                    TOTAL_KIND => EquitySeries::Total,
                    GROUP => {
                        let word: String = seq
                            .next_element()?
                            .ok_or_else(|| A::Error::invalid_length(1, &self))?;
                        EquitySeries::Group(Asset::from_word(&word).ok_or_else(|| {
                            // not-a-refusal: serde's own words for a series no build writes; its frame does not decode
                            A::Error::custom(format!("{word:?} is no currency"))
                        })?)
                    }
                    other => {
                        // not-a-refusal: serde's own words for a series no build writes; its frame does not decode
                        return Err(A::Error::custom(format!(
                            "no equity series kind has the code {other}"
                        )));
                    }
                };
                Ok(series)
            }
        }
        d.deserialize_any(Series)
    }
}

#[path = "equity_tests.rs"]
#[cfg(test)]
mod equity_tests;
