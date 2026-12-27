//! The asset-class taxonomy every instrument is tagged with. Ports no Python file — vike-native.
//!
//! Since `docs/decisions/0126-every-instrument-class-is-a-typed-contract-in-vike-model-and-feed-values-live-in-vike-marketdata.md`
//! this is the PROJECTION of an instrument's typed [`crate::Contract`] ([`crate::Contract::class`]):
//! the stored word, the picker tab and the docs page key on it, and the data that defines a class
//! lives on the contract. That record added `Bond`, `Fund`, `Warrant`, `Commodity` and `Combo`,
//! APPENDED after the eleven older words, so the rendered `CHECK` changes only by those additions.
//!
//! # ⚠ The variant list is declared ONCE, by the `asset_classes!` invocation below
//!
//! `docs/decisions/0061-an-instrument-names-its-kind.md` (superseded by 0126) stored a variant as a
//! word in the settings database — *"a column plus a `CHECK`
//! of the permitted words, with the enum in Rust remaining the single place the list is DEFINED.
//! Two lists — one in code, one in SQL — would be the fifth partial encoding this record refuses
//! everywhere else."*
//!
//! `vike-secrets` — which owns that schema — takes the word list as a PARAMETER and spells none of
//! its own, so the `CHECK` clause in the database is this declaration, rendered:
//! [`AssetClass::SQL_WORDS`] is how the schema builder does not have to duplicate anything, and
//! `vike_secrets::profile_store::profile_ddl` is what renders it.
//!
//! ⚠ **The reason this paragraph used to give for that shape is FALSE, and its own ⚠ told the next
//! reader not to re-argue it.** It read *"`vike-secrets` … declares **no `vike-*` dependency at
//! all**, by design and by gate (`crates/vike-boot/tests/dependency_floor.rs`), so it cannot name
//! [`AssetClass`] and could only ever hold a second copy of the word list … it is the
//! zero-dependency floor that refuses it, and moving this type down did not relax that floor by one
//! crate."* The door is open twice over. Tier 15's rule is *nothing above rank 10* — machine-checked
//! by `crates/vike-ops/tests/architecture/layer_gate/tiers.rs`'s
//! `every_tier_15_crate_names_nothing_above_the_vocabulary`, whose one exception row (the
//! store's edge to the change journal at rank 12) is not about this — and
//! this crate is AT rank 10, so [`AssetClass`] was nameable on the RANK before anything moved;
//! `docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md` (accepted 2026-09-20)
//! then made it nameable in fact, declaring `vike-model` in that crate's manifest.
//!
//! ⚠ **And the gate that sentence cited never said what it was cited for — it says close to the
//! opposite.** `crates/vike-boot/tests/dependency_floor.rs` has exactly one assertion about
//! `vike-*` edges, `the_vike_closure_is_exactly_the_pinned_set`, over a `VIKE_CLOSURE` that LISTS
//! `vike-model` and `vike-secrets` side by side; its other assertions are an `EXTERNAL_FLOOR` over
//! non-`vike` crates and that floor's exception table. Nothing there forbids a `vike-*` edge, and
//! the one place it could have been read as doing so is the pin whose own rows now name the edge.
//! A citation that refutes the sentence was carrying it.
//!
//! **The parameter stays regardless, and `vike_secrets::profile_store::profile_ddl`'s own doc is
//! the authority for why** (ruled 2026-09-26): the list is PASSED rather than copied, so there is
//! no duplication for a collapse to retire; the renderer's refusal of a word it will not
//! interpolate is reachable only because the words arrive as data; and the collapse is a six-crate
//! signature change. Read the ruling THERE — this page states the shape, not its argument, so the
//! two cannot rot apart.
//!
//! The macro is what makes that single declaration total: [`AssetClass::ALL`],
//! [`AssetClass::SQL_WORDS`], [`AssetClass::sql_word`] and [`AssetClass::from_sql_word`] are all
//! expanded from the same variant list, so a new variant joins every one of them or joins none.
//! ⚠ The picker-tab grouping is deliberately NOT generated, and deliberately NOT here:
//! `vike_catalog::tab_for` is a free function over `vike_catalog::PickerTab` carrying an exhaustive
//! `match`, because a tab is a JUDGEMENT about where a class belongs in the Symbol picker — a GUI
//! concern, not an instrument one — and that `match` is what forces a new variant's author to make
//! it.
//!
//! # ⚠ The stored word is the SERDE word, deliberately — it is not a third spelling
//!
//! [`AssetClass::sql_word`] returns the variant's own name, which is exactly what this type's
//! derived `Serialize` already writes into `vike_catalog::CatalogCache` on disk.
//! `sql_word_is_the_serde_word` pins that equality for every variant. A separate lowercase spelling
//! was available and refused: it would have been a second string form of one vocabulary, which is
//! the defect this module's doc opens with.
//!
//! ⚠ It is NOT `crates/vike-docs/src/rosters.rs`'s `asset_class_name` either, and must never be
//! wired to it. That is a PUBLISHED page slug (kebab-case, with `Index` rendered `index-instrument`
//! so it cannot collide with a directory's own index page) — coupling a database column to a
//! published URL would make a docs rename a schema migration.

use serde::{Deserialize, Serialize};

/// Declare the asset-class vocabulary ONCE. See this module's doc for why every derived form is
/// expanded from here rather than written beside the enum.
macro_rules! asset_classes {
    ($($variant:ident,)+) => {
        /// One asset class per instrument. Drives picker tabs, symbology expectations, market-hours,
        /// and — since `docs/decisions/0061` — the `mount.asset_class` column of the settings store.
        // Its serde is its variant's name (the stored word) on a readable form and its place in `AssetClass::ALL` on a
        // binary wire (`crate::binary_coded_enum!`), so a variant is only ever APPENDED here. A `//` note: the doc is
        // the page's schema (`ws.schema.json`).
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize)]
        #[serde(remote = "Self")]
        #[cfg_attr(
            feature = "ws-schema",
            derive(schemars::JsonSchema),
            schemars(rename = "AssetClass")
        )]
        pub enum AssetClass {
            $($variant,)+
        }

        crate::binary_coded_enum!(AssetClass);

        impl AssetClass {
            /// Every variant, in declaration order. Complete BY CONSTRUCTION: the enum is declared
            /// nowhere but this macro invocation, so a variant cannot exist and be absent here.
            pub const ALL: &'static [AssetClass] = &[$(AssetClass::$variant,)+];

            /// Every variant's stored word, in the same order as [`AssetClass::ALL`] — the list a
            /// SQL `CHECK` is rendered from, and the reason `vike-secrets` spells none of its own.
            pub const SQL_WORDS: &'static [&'static str] = &[$(stringify!($variant),)+];

            /// This class's stored word. Never operator input — a `&'static str` off a closed enum,
            /// which is what keeps it safe to interpolate into a `CHECK` clause (the same argument
            /// `vike_secrets::profile_store::ProfileKind::sql_word` makes for its own).
            #[must_use]
            pub const fn sql_word(self) -> &'static str {
                match self {
                    $(AssetClass::$variant => stringify!($variant),)+
                }
            }

            /// Parse a stored word back. `None` for anything outside the vocabulary — a word the
            /// schema's `CHECK` would have refused, so reaching that arm means the row was written
            /// by something other than this tree.
            #[must_use]
            pub fn from_sql_word(word: &str) -> Option<AssetClass> {
                $(if word == stringify!($variant) {
                    return Some(AssetClass::$variant);
                })+
                None
            }
        }
    };
}

asset_classes! {
    Equity,
    Etf,
    CryptoSpot,
    CryptoPerp,
    CryptoFuture,
    Option,
    Fx,
    Future,
    Index,
    PredictionMarket,
    Cfd,
    // Added by decision 0126 — APPENDED, so the eleven words above keep their order and spelling
    // (`the_first_eleven_stored_words_are_unchanged` pins them).
    Bond,
    Fund,
    Warrant,
    Commodity,
    Combo,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two generated lists describe the SAME declaration, so they cannot disagree in length or
    /// in order. Cheap, and it is what would catch a hand-edit of the expansion.
    #[test]
    fn all_and_sql_words_are_the_same_declaration() {
        assert_eq!(AssetClass::ALL.len(), AssetClass::SQL_WORDS.len());
        for (class, word) in AssetClass::ALL.iter().zip(AssetClass::SQL_WORDS) {
            assert_eq!(class.sql_word(), *word);
        }
    }

    /// Every word is distinct — a duplicate would make `from_sql_word` answer for the first variant
    /// and silently re-tag every row carrying the second.
    #[test]
    fn every_stored_word_is_distinct() {
        let mut seen: Vec<&str> = AssetClass::SQL_WORDS.to_vec();
        seen.sort_unstable();
        let before = seen.len();
        seen.dedup();
        assert_eq!(before, seen.len(), "two variants share a stored word: {seen:?}");
    }

    /// Round trip, both directions, for every variant — and a refusal for a word outside the
    /// vocabulary, which is the case a hand-written `mount` row would hit.
    #[test]
    fn every_class_round_trips_through_its_stored_word() {
        for class in AssetClass::ALL {
            assert_eq!(AssetClass::from_sql_word(class.sql_word()), Some(*class));
        }
        assert_eq!(AssetClass::from_sql_word("cryptospot"), None, "the word is case-sensitive");
        assert_eq!(AssetClass::from_sql_word("Perp"), None);
        assert_eq!(AssetClass::from_sql_word(""), None);
    }

    /// ⚠ **The stored word is the SERDE word.** `vike_catalog::CatalogCache` already writes these
    /// strings to disk through the derived `Serialize`, so the database column and the cache file
    /// carry ONE spelling. If a `#[serde(rename…)]` is ever added, this fails rather than quietly
    /// minting a second string form of one vocabulary.
    #[test]
    fn sql_word_is_the_serde_word() {
        for class in AssetClass::ALL {
            let json = serde_json::to_string(class).expect("AssetClass serializes");
            assert_eq!(
                json,
                format!("\"{}\"", class.sql_word()),
                "the serde spelling and the stored word have diverged for {class:?}"
            );
            let back: AssetClass =
                serde_json::from_str(&json).expect("AssetClass round-trips through serde");
            assert_eq!(back, *class);
        }
    }

    /// ⚠ **The eleven words that predate decision 0126 are a STORED vocabulary**: they sit in
    /// `mount.asset_class` rows, in catalog caches and in the `kind=properties` tape. The new
    /// classes were appended; none of these may be renamed, reordered or dropped.
    #[test]
    fn the_first_eleven_stored_words_are_unchanged() {
        assert_eq!(
            &AssetClass::SQL_WORDS[..11],
            &[
                "Equity",
                "Etf",
                "CryptoSpot",
                "CryptoPerp",
                "CryptoFuture",
                "Option",
                "Fx",
                "Future",
                "Index",
                "PredictionMarket",
                "Cfd",
            ]
        );
        assert_eq!(
            &AssetClass::SQL_WORDS[11..],
            &["Bond", "Fund", "Warrant", "Commodity", "Combo"]
        );
    }

    /// A stored word must be safe to render into a SQL `CHECK` as a single-quoted literal without
    /// any escaping — which is what lets `vike_secrets::profile_store::profile_ddl` interpolate it.
    /// ASCII letters only, non-empty. A variant named with a quote or a backslash would fail here
    /// long before it reached a database.
    #[test]
    fn every_stored_word_is_a_bare_sql_identifier_literal() {
        for word in AssetClass::SQL_WORDS {
            assert!(!word.is_empty(), "an empty stored word cannot be told from a missing claim");
            assert!(
                word.chars().all(|c| c.is_ascii_alphanumeric()),
                "{word:?} is not renderable as a bare quoted SQL literal"
            );
        }
    }
}
