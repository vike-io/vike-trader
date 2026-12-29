//! The ONE canonical venue roster — THE authority on "every venue vike has a bridge crate for" —
//! and [`Venue`], the typed name of a venue, declared from the same rows.
//!
//! The per-venue capability tables that iterate it live in `vike-venues` (decision 0162):
//! `vike_venues::venue_caps::capabilities_for`, `vike_venues::venue_margin_support::venue_margin_support`,
//! `vike_venues::commissions::commission_schedule_for` and `vike_venues::venue_time_in_force::venue_time_in_force` were the four that
//! grew first, and each carried its OWN private copy of the venue-name list inside its rows and
//! completeness tests. That is the copy-drift disease one level up: adding a venue forced nothing
//! globally (and the lists HAD already drifted — cTrader was absent from three of the four). This
//! const is the single list they all test against instead, which is why the roster stays here, in the
//! vocabulary, below every table that is a row over it.
//!
//! **The contract:** every per-venue capability table's completeness test iterates [`VENUES`] and
//! asserts a declared row exists for each entry — so adding a venue here fails EVERY table's tests
//! until its rows land, and a new bridge crate cannot ship without declaring its capabilities.
//! Registry FALLBACK arms (`VenueCapabilities::UNSUPPORTED`, `VenueMarginSupport::UNKNOWN`, `TimeInForceOutcome::
//! NotEmitted`, `CommissionSchedule::Free`) stay for genuinely unknown strings, but no roster venue may
//! silently ride one — a roster venue's row is always NAMED, even when its value equals the
//! fallback (the named row is the declaration that the venue was CLASSIFIED, not forgotten).
//!
//! **One declaration, every form.** The `venue_roster!` invocation below is the only place a venue
//! is written. It declares [`Venue`] (`#[repr(u8)]`, `Copy`) through `vike_utility::word_enum!`, so
//! the type carries the workspace's one vocabulary of a closed word set (`ALL`, `WORDS`, `word`, the
//! EXACT `from_word` — `Bybit` is refused, because a lookup that quietly accepted a near miss would
//! be repairing the caller's spelling for them — and the operator's case-insensitive `parse`), and
//! it expands [`VENUES`], [`Venue::BRIDGES`] and [`Venue::has_bridge`] from the same rows, so a venue joins all of them
//! or none. Its first block is the BRIDGE roster; the block after the `;` holds the words a book or
//! a series is kept under with no venue behind it (`user`, decision 0272's reserved venue of a
//! user's file; `sim`, the frozen oracle's and the tests' book). A word in neither block is no
//! venue: there is no catch-all variant, because one would glue two different names into one. A
//! caller that needs a BRIDGE venue asks [`Venue::has_bridge`] of what `from_word` returned.
//!
//! **A venue crosses every wire and every file as its WORD**, never its discriminant: the serde
//! below writes `"binance"`, the same bytes a `String` or a `vike_marketdata::Symbol` of that word
//! writes, in JSON and in msgpack alike, and reads only a word this build knows. The discriminant
//! stays in the process, because two daemons may be two builds. A build that is older than a variant
//! cannot read a record that carries it, the same rollback door a new `Event` tag opens. The one number a
//! venue crosses our own wire as is its STABLE code ([`Venue::code`], pinned row by row and never reused: the
//! stream's keyed tick frames carry it), never the discriminant.
//!
//! There is no sibling slug list any more. `vike-catalog` carried one — `BRIDGE_VENUES`, which had
//! already been re-pointed at this const so the two could not drift — and the 2026-09-18 alias
//! ruling deleted it: a second NAME for one roster is an alias even when the VALUE cannot diverge,
//! and every catalog-side and credential-grid caller names this const directly now.
//!
//! The tables declare their `just new-venue` insertion points as marker comments (in the table or in
//! its pin test), so the SET of them is derived by `just new-venue-sites` and gated by
//! `crates/vike-ops/tests/venues/new_venue_gate.rs`, never listed here. The roster's own marker is
//! the last row of the bridge block: `scripts/new_venue.sh` renders `Name => "name",` above it, the
//! variant spelled as its `{Venue}` (the word with its first letter upper-cased), which is the rule
//! `crates/vike-ops/tests/common/rust_text.rs`'s `roster` holds every row to when the gates read it.
//!
//! Its children hold what a venue TELLS us, each name spelled from the crate root: `declaration.rs`
//! (`ClockRisk`, `Withhold`, `VenueAdapterDeclarationView`, `ClockDeclarationKind`: what a venue's
//! adapter declares to the daemons, whose words are lease-wire bytes), `preflight.rs` (`ServerTimeGap`, `CredentialGap`,
//! `NetReading`: what a startup probe answers), `report.rs`, the rows reconcile diffs
//! (`OrderStatusReport`, `FillReport`, `PositionStatusReport`), `reconcile.rs`, the words a pass and
//! its policy are spoken in (`ReconcileDivergenceKind`, `ReconcileDivergenceOrigin`,
//! `ReconcilePolicyName`), `position.rs`, the position words
//! beside them (`PositionLeg`, `PositionRows`, `PositionMode`, `PositionPrediction`), and `read.rs`,
//! what an operator may ASK a venue for and the answer's words (`VenueReadKind`, `VenueRead`, the
//! `VenueRead*` rows). What WE hold is `crate::money`'s.

use std::hash::{Hash, Hasher};

pub(crate) mod declaration;
pub(crate) mod position;
pub(crate) mod preflight;
pub(crate) mod read;
pub(crate) mod reconcile;
pub(crate) mod report;

/// Declare the venues ONCE: the bridge rows, a `;`, then the rows with no bridge. See the module doc
/// for why every form is expanded from here rather than written beside the enum.
macro_rules! venue_roster {
    (
        $($bridge:ident => $bridge_word:literal,)+
        ;
        $($other:ident => $other_word:literal,)+
    ) => {
        vike_utility::word_enum! {
            /// A venue, by its typed name: every bridge of [`VENUES`], then the words a book or a series
            /// is kept under with no venue behind it. Its serde, `Debug` and `Display` are its WORD
            /// ([`Venue::word`]); the discriminant never leaves the process. No `Ord` (the declaration
            /// order is the order the bridges landed, not the words' order) and no `Default` (no venue
            /// is an honest default).
            #[repr(u8)]
            #[derive(Clone, Copy, PartialEq, Eq)]
            pub enum Venue {
                $($bridge => $bridge_word,)+
                $($other => $other_word,)+
            }
        }

        /// Every venue with a `crates/bridges/<venue>` crate, by canonical lowercase venue id (each
        /// crate's `VENUE` const — `vike-ibkr`'s slug is `"ibkr"`), in the order the bridges landed.
        /// A venue joins it when its bridge crate lands (`just new-venue NAME`), and every capability
        /// table's completeness test then demands its rows.
        pub const VENUES: &[&str] = &[$($bridge_word,)+];

        impl Venue {
            /// The venues with a bridge crate, typed, in [`VENUES`]' order: what a typed table's
            /// per-venue walk iterates.
            pub const BRIDGES: &'static [Venue] = &[$(Venue::$bridge,)+];

            /// Does this venue have a bridge crate, i.e. is its word on [`VENUES`]? `false` for a word a
            /// book or a series is kept under with no venue behind it (`user`, `sim`).
            #[must_use]
            pub const fn has_bridge(self) -> bool {
                matches!(self, $(Venue::$bridge)|+)
            }
        }
    };
}

// The rows. ⚠ `#[rustfmt::skip]` because the last row of the bridge block is a `just new-venue` marker,
// and a marker with no recognised sibling below it is what rustfmt re-indents once a generated row lands
// above it (the row ends in a trailing `//` comment, so rustfmt aligns the marker to that comment's
// column — MEASURED at the tail of an array, a struct literal, a match block, a call argument list and a
// plain block alike). A MOVED marker renders the NEXT venue's row at the mangled indent and defeats
// `--remove`'s comparison. `crates/vike-ops/tests/venues/new_venue_gate/rustfmt_rule.rs`'s
// `a_trailing_comment_marker_is_rustfmt_skipped_unless_a_recognised_sibling_follows` is the gate.
#[rustfmt::skip]
venue_roster! {
    Binance => "binance",
    Bybit => "bybit",
    Okx => "okx",
    Deribit => "deribit",
    Oanda => "oanda",
    Ig => "ig",
    Fxcm => "fxcm",
    Dukascopy => "dukascopy",
    Polymarket => "polymarket",
    Ibkr => "ibkr",
    Ctrader => "ctrader",
    Alpaca => "alpaca",
    Aster => "aster",
    Hyperliquid => "hyperliquid",
    // vike:new-venue:row {Venue} => "{venue}", // TODO(new-venue: {venue}): keep the roster ordered by when the bridge landed
    ;
    User => "user",
    Sim => "sim",
}

/// The codes a venue that left the roster held: never handed to another venue (the pin in `code_tests.rs`).
pub const RETIRED_VENUE_CODES: &[u8] = &[];

impl Venue {
    /// The venue's STABLE number on our own wire between our processes (the stream's keyed tick frames,
    /// `vike_market_stream::binary_ticks`): fixed per venue for good, never reused for another, and NOT the
    /// discriminant, which is the declaration order and stays in the process. `0` is no venue. Exhaustive, so a
    /// new venue does not compile until it is given the next unused code; a retired venue's code joins
    /// [`RETIRED_VENUE_CODES`]. Pinned, every row, by `code_tests.rs`.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Venue::Binance => 1,
            Venue::Bybit => 2,
            Venue::Okx => 3,
            Venue::Deribit => 4,
            Venue::Oanda => 5,
            Venue::Ig => 6,
            Venue::Fxcm => 7,
            Venue::Dukascopy => 8,
            Venue::Polymarket => 9,
            Venue::Ibkr => 10,
            Venue::Ctrader => 11,
            Venue::Alpaca => 12,
            Venue::Aster => 13,
            Venue::Hyperliquid => 14,
            // vike:new-venue:row Venue::{Venue} => 0, // TODO(new-venue: {venue}): the next unused code, never one of RETIRED_VENUE_CODES
            Venue::User => 254,
            Venue::Sim => 255,
        }
    }

    /// The venue whose [`Venue::code`] is `code`, `None` for a code no venue of this build holds (a newer
    /// build's, a retired one's, or `0`): a reader refuses it, never guesses.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Venue> {
        Venue::ALL.iter().copied().find(|venue| code != 0 && venue.code() == code)
    }

    /// **Does this venue CLIP a reduce-only order at the account's NET position?** `true` where the adapter puts
    /// the flag on the wire AND the venue cuts the order at the account's net, on every account the bridge runs:
    /// binance, bybit, okx, deribit, aster and hyperliquid. `false` where the flag is not sent (alpaca, ig, fxcm,
    /// dukascopy, polymarket, ibkr, ctrader), where the venue may act on one SIDE of a hedging account (oanda sends
    /// `positionFill: REDUCE_ONLY` and cuts it at the side it closes, which on a hedging account is not vike's net:
    /// `crates/vike-venues/src/venue_caps.rs`'s `OANDA`), and for a word with no bridge. A venue not named here
    /// counts, the safe answer: the per-owner closing-only law then counts every close against the owner's own
    /// share (`vike_risk::closing_only`).
    ///
    /// The ONE home of the fact (it replaced the capability row's `supports_reduce_only`, whose table it equals):
    /// the closing-only law, the window's and the preflight's readers, the docs data (which still publishes it under
    /// the key `supports_reduce_only`) and every bridge's capability assert ask it. A const fn, not a trait method:
    /// it changes no layout a strategy file is compiled against.
    #[must_use]
    pub const fn clips_reduce_only(self) -> bool {
        matches!(
            self,
            Venue::Binance
                | Venue::Bybit
                | Venue::Okx
                | Venue::Deribit
                | Venue::Aster
                | Venue::Hyperliquid
        )
    }
}

#[cfg(test)]
#[path = "code_tests.rs"]
mod code_tests;

#[cfg(test)]
#[path = "clips_tests.rs"]
mod clips_tests;

/// `Display`, `Debug` and serde for a closed vocabulary that crosses every wire and file as its WORD:
/// [`Venue`], `crate::DataProvider` and `crate::Feed`. Each has `word()` and the EXACT `from_word()`;
/// `$words` is its known words, which a refusal names.
///
/// - `Display` is the bare word, padding honoured. `Debug` is the word QUOTED, as a `String` prints
///   (`vike_marketdata::Symbol`'s rule), so a `{:?}` of a row holding one reads as it did when the
///   field was text.
/// - serde writes `serialize_str(word)`: the bytes a `String` or a `Symbol` of the word writes, in JSON
///   and msgpack alike. It reads only the exact word, from a string or msgpack bytes; any other word,
///   a wrong case included, is refused with `unknown_variant` naming the known words, and a number is
///   no word.
/// - Its `JsonSchema` (behind `ws-schema`) is that string, described by `$expecting`.
/// - `numbered as <code>, <from_code>`: on a lease that numbers names (`crate::lease_names`) it is its code instead
///   (`$name::<code>`), read back by `$name::<from_code>` and refused when no member holds it.
macro_rules! word_serde {
    ($name:ident, $expecting:literal, $words:expr $(, numbered as $code:ident, $from_code:ident)?) => {
        #[cfg(feature = "ws-schema")]
        impl ::schemars::JsonSchema for $name {
            fn schema_name() -> ::std::borrow::Cow<'static, str> {
                ::std::borrow::Cow::Borrowed(::std::stringify!($name))
            }

            fn schema_id() -> ::std::borrow::Cow<'static, str> {
                ::std::borrow::Cow::Borrowed(::std::concat!(
                    ::std::module_path!(),
                    "::",
                    ::std::stringify!($name)
                ))
            }

            fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
                ::schemars::json_schema!({ "type": "string", "description": $expecting })
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Display::fmt(self.word(), f)
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Debug::fmt(self.word(), f)
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                $(
                    if crate::orders::client_id::names_numbered() {
                        return serializer.serialize_u8(self.$code());
                    }
                )?
                serializer.serialize_str(self.word())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<$name, D::Error> {
                $(
                    if crate::orders::client_id::names_numbered() {
                        let code = <u8 as ::serde::Deserialize>::deserialize(deserializer)?;
                        return $name::$from_code(code).ok_or_else(|| {
                            <D::Error as ::serde::de::Error>::invalid_value(
                                ::serde::de::Unexpected::Unsigned(u64::from(code)),
                                &$expecting,
                            )
                        });
                    }
                )?
                struct Word;
                impl ::serde::de::Visitor<'_> for Word {
                    type Value = $name;

                    fn expecting(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                        f.write_str($expecting)
                    }

                    fn visit_str<E: ::serde::de::Error>(self, word: &str) -> Result<$name, E> {
                        $name::from_word(word).ok_or_else(|| E::unknown_variant(word, &$words))
                    }

                    fn visit_bytes<E: ::serde::de::Error>(self, bytes: &[u8]) -> Result<$name, E> {
                        let word = ::std::str::from_utf8(bytes).map_err(|_| {
                            E::invalid_value(::serde::de::Unexpected::Bytes(bytes), &self)
                        })?;
                        self.visit_str(word)
                    }
                }
                deserializer.deserialize_str(Word)
            }
        }
    };
}
pub(crate) use word_serde;

word_serde!(Venue, "a venue's word", Venue::WORDS, numbered as code, from_code);

/// serde of an `Option<Venue>` field that crosses as the WORD, `""` when no venue is named (`#[serde(with = ..)]`):
/// the bytes the `String` it replaced wrote (`crate::orders::ExecutionReport::venue`). Reads `""` as `None` and any
/// other word as [`Venue`]'s own serde does (a word no venue of this build holds is refused).
pub mod venue_stated {
    use super::Venue;

    /// The word, or `""`.
    pub fn serialize<S: serde::Serializer>(
        venue: &Option<Venue>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(venue.map_or("", Venue::word))
    }

    /// `None` for `""`, else the venue whose word it is.
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Venue>, D::Error> {
        struct Stated;
        impl serde::de::Visitor<'_> for Stated {
            type Value = Option<Venue>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a venue's word or \"\"")
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<Option<Venue>, E> {
                if word.is_empty() {
                    return Ok(None);
                }
                Venue::from_word(word)
                    .map(Some)
                    .ok_or_else(|| E::unknown_variant(word, &Venue::WORDS))
            }

            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Option<Venue>, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        deserializer.deserialize_str(Stated)
    }
}

/// serde of a [`Venue`] field that crosses a BINARY form (msgpack between our processes) as its [`Venue::code`] and a
/// readable one (JSON: a page, a kept file, a golden) as its word, byte for byte what it was (`#[serde(with = ..)]`;
/// the owner's rule of 2026-12-02, our wires carry numbers). A binary reader takes the code, or the word an older
/// writer put there; a code no venue of this build holds is refused. [`venue_coded::text`] is the same for a
/// `String` that holds a venue's word.
pub mod venue_coded {
    use super::Venue;
    use serde::de::{self, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// The code on a binary form, the word on a readable one.
    pub fn serialize<S: Serializer>(venue: &Venue, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            return venue.serialize(s);
        }
        s.serialize_u8(venue.code())
    }

    /// [`serialize`]'s inverse.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Venue, D::Error> {
        if d.is_human_readable() {
            return Venue::deserialize(d);
        }
        d.deserialize_any(CodeOrWord)
    }

    /// The venue of `code`, refused when no venue of this build holds it.
    fn of_code<E: de::Error>(code: u64) -> Result<Venue, E> {
        u8::try_from(code)
            .ok()
            .and_then(Venue::from_code)
            .ok_or_else(|| E::invalid_value(de::Unexpected::Unsigned(code), &"a venue's code"))
    }

    /// A binary form's venue: its code, or its word.
    struct CodeOrWord;

    impl Visitor<'_> for CodeOrWord {
        type Value = Venue;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a venue's code or word")
        }

        fn visit_u64<E: de::Error>(self, code: u64) -> Result<Venue, E> {
            of_code(code)
        }

        fn visit_str<E: de::Error>(self, word: &str) -> Result<Venue, E> {
            Venue::from_word(word).ok_or_else(|| E::unknown_variant(word, &Venue::WORDS))
        }

        fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Venue, E> {
            let word = std::str::from_utf8(bytes)
                .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
            self.visit_str(word)
        }
    }

    /// A `String` holding a venue's word: its venue's code on a binary form, the text itself when it names no venue.
    pub mod text {
        use super::{Deserialize, Deserializer, Serializer, Venue, Visitor, de, of_code};

        /// The code of the venue `word` names on a binary form, else the text.
        pub fn serialize<S: Serializer>(word: &str, s: S) -> Result<S::Ok, S::Error> {
            match Venue::from_word(word) {
                Some(venue) if !s.is_human_readable() => s.serialize_u8(venue.code()),
                _ => s.serialize_str(word),
            }
        }

        /// [`serialize`]'s inverse: a code's venue word, or the text.
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
            if d.is_human_readable() {
                return String::deserialize(d);
            }
            d.deserialize_any(CodeOrText)
        }

        /// A binary form's venue word: its code, or the text.
        struct CodeOrText;

        impl Visitor<'_> for CodeOrText {
            type Value = String;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a venue's code or a word")
            }

            fn visit_u64<E: de::Error>(self, code: u64) -> Result<String, E> {
                of_code(code).map(|venue| venue.word().to_owned())
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<String, E> {
                Ok(text.to_owned())
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<String, E> {
                std::str::from_utf8(bytes)
                    .map(str::to_owned)
                    .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))
            }
        }
    }
}

impl Hash for Venue {
    /// One byte, the discriminant: a derived hash writes it as an `isize`, two steps of a
    /// word-at-a-time hasher (`vike_marketdata::WordHash`) where one does.
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u8(*self as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    /// The roster is exactly the `crates/bridges/*` set — DERIVED from the tree, never a pinned
    /// count. Every bridge crate's package name is `vike-<venue id>` (`crates/bridges/vike-ibkr`
    /// → package `vike-ibkr` → id `"ibkr"`, the one directory whose name is not the id), so the
    /// directory walk yields the canonical ids directly.
    ///
    /// This test used to be `assert_eq!(VENUES.len(), 14)`, which gated the WRONG direction: a new
    /// bridge crate whose roster entry was forgotten left the length at 14 and passed green, while
    /// a correctly-added venue turned it red until someone bumped the number. A declared number
    /// checked against itself gates nothing — the whole point of this const is that adding a venue
    /// fails every capability table's completeness test, and that only holds if the roster is
    /// derived from the crates rather than hand-declared alongside them.
    #[test]
    fn roster_matches_the_bridge_crates() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("bridges");
        let mut found: Vec<String> = fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .map(|e| e.expect("readable dir entry").path())
            .filter(|p| p.join("Cargo.toml").is_file())
            .map(|p| {
                let manifest = fs::read_to_string(p.join("Cargo.toml")).expect("read manifest");
                // `[package]` is the first table in every bridge manifest, so the first `name =`
                // line is the package name.
                let name = manifest
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("name = "))
                    .unwrap_or_else(|| panic!("no package name in {}", p.display()))
                    .trim()
                    .trim_matches('"')
                    .to_string();
                name.strip_prefix("vike-")
                    .unwrap_or_else(|| panic!("bridge package {name} must be named vike-<venue>"))
                    .to_string()
            })
            .collect();
        found.sort();
        let mut roster: Vec<String> = VENUES.iter().map(|v| v.to_string()).collect();
        roster.sort();
        assert_eq!(
            roster, found,
            "VENUES must be exactly the crates/bridges/* set (one id per bridge crate)"
        );
    }

    #[test]
    fn no_duplicates() {
        let mut sorted = Venue::WORDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), Venue::WORDS.len(), "duplicate venue word in the roster");
    }

    /// Canonical ids are lowercase ASCII (they key credentials, hist-store partitions, and every
    /// capability registry).
    #[test]
    fn ids_are_lowercase_ascii() {
        for word in Venue::WORDS {
            assert!(!word.is_empty());
            assert!(
                word.chars().all(|c| c.is_ascii_lowercase()),
                "venue word {word:?} must be lowercase ascii"
            );
        }
    }

    /// [`VENUES`] is exactly the venues with a bridge, in declaration order, and the rest are the
    /// two words with no venue behind them. With `roster_matches_the_bridge_crates`, this pins every
    /// word: the bridges' by the tree, the other two here.
    #[test]
    fn the_bridge_block_is_the_roster() {
        let bridges: Vec<&str> =
            Venue::ALL.iter().filter(|v| v.has_bridge()).map(|v| v.word()).collect();
        assert_eq!(bridges, VENUES);
        assert_eq!(Venue::BRIDGES.iter().map(|v| v.word()).collect::<Vec<_>>(), VENUES);
        let others: Vec<&str> =
            Venue::ALL.iter().filter(|v| !v.has_bridge()).map(|v| v.word()).collect();
        assert_eq!(others, ["user", "sim"]);
        assert_eq!(Venue::ALL[0], Venue::Binance, "the bridges come first");
    }

    /// `from_word` is exact and case-SENSITIVE: a lookup that quietly accepted a near miss would be
    /// repairing the caller's spelling for them.
    #[test]
    fn the_word_lookup_is_exact() {
        assert_eq!(Venue::from_word("bybit"), Some(Venue::Bybit));
        assert_eq!(
            Venue::from_word("Bybit"),
            None,
            "ids are lowercase and the lookup does not repair"
        );
        assert_eq!(Venue::from_word("bybitt"), None);
        assert_eq!(Venue::from_word(""), None);
        for venue in Venue::ALL {
            assert_eq!(Venue::from_word(venue.word()), Some(venue), "every word finds itself");
        }
    }

    /// The serde is the WORD: every venue writes the bytes a `String` and a `Symbol` of its word
    /// write, in JSON and in msgpack, and reads back from them; a word this build does not know is
    /// refused, never read as another venue.
    #[test]
    fn every_venue_crosses_as_its_word() {
        for venue in Venue::ALL {
            let word = venue.word();
            let symbol = vike_marketdata::Symbol::new(word);
            let json = serde_json::to_string(&venue).expect("json");
            assert_eq!(json, serde_json::to_string(word).expect("json"), "{word}: JSON bytes");
            assert_eq!(json, serde_json::to_string(&symbol).expect("json"), "{word}: as a Symbol");
            assert_eq!(serde_json::from_str::<Venue>(&json).expect("reads back"), venue);
            let packed = rmp_serde::to_vec(&venue).expect("msgpack");
            assert_eq!(packed, rmp_serde::to_vec(word).expect("msgpack"), "{word}: msgpack bytes");
            assert_eq!(packed, rmp_serde::to_vec(&symbol).expect("msgpack"), "{word}: as a Symbol");
            assert_eq!(rmp_serde::from_slice::<Venue>(&packed).expect("reads back"), venue);
            let value = serde_json::Value::String(word.to_string());
            assert_eq!(serde_json::from_value::<Venue>(value).expect("from a Value"), venue);
        }
        let unknown = serde_json::from_str::<Venue>("\"Bybit\"").expect_err("refused");
        assert!(unknown.to_string().contains("unknown variant `Bybit`"), "{unknown}");
        // The refusal names the known words (no neighbour of the bridge block's END is spelled here: a
        // `just new-venue` row lands there).
        assert!(unknown.to_string().contains("one of `binance`, `bybit`"), "{unknown}");
        assert!(unknown.to_string().contains("`user`, `sim`"), "{unknown}");
        let packed = rmp_serde::to_vec("nosuchvenue").expect("msgpack");
        assert!(rmp_serde::from_slice::<Venue>(&packed).is_err(), "msgpack refuses it too");
        assert!(serde_json::from_str::<Venue>("3").is_err(), "a discriminant is not a venue");
    }

    /// `Debug` prints the word quoted (as a `String` did), `Display` the bare word, padding honoured;
    /// the type is one byte, and an absent one costs nothing.
    #[test]
    fn it_prints_as_its_word_and_is_one_byte() {
        assert_eq!(format!("{:?}", Venue::Hyperliquid), "\"hyperliquid\"");
        assert_eq!(format!("{:?}", Some(Venue::Ig)), "Some(\"ig\")");
        assert_eq!(Venue::Okx.to_string(), "okx");
        assert_eq!(format!("{:>5}|", Venue::Okx), "  okx|");
        assert_eq!(size_of::<Venue>(), 1);
        assert_eq!(size_of::<Option<Venue>>(), 1);
    }
}
