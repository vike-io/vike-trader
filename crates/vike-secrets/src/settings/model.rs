//! The settings rows as plain data: `SettingRow`, `VenueSettingRow`, `StoredSettings`, `Adoption` and the sources.

use super::*;

/// The four settings SECTIONS a [`SettingRow`] may carry — `setting.section`'s `CHECK` list, and
/// the first segment of the dotted key an operator names (`policy.leverage_max`).
///
/// Stated here and in the DDL's `CHECK` because they are two different gates on the same
/// vocabulary: this one is what a Rust caller is refused by, that one is what a hand `INSERT` is
/// refused by. [`section_is_known`] is how the first is applied, so no caller re-spells the list.
/// The two lists are held equal as a set by `crates/vike-secrets/tests/gates/settings_sections.rs`'s
/// `the_setting_section_check_lists_exactly_the_settings_sections`, which reads the `CHECK`'s words
/// out of the shipped `DDL`.
pub const SETTINGS_SECTIONS: [&str; 4] = ["policy", "config", "preferences", "flags"];

/// Is `section` one of [`SETTINGS_SECTIONS`]?
#[must_use]
pub fn section_is_known(section: &str) -> bool {
    SETTINGS_SECTIONS.contains(&section)
}

/// One row of the `setting` table: a settings SECTION, a dotted key inside that section's file, and
/// **one JSON SCALAR**.
///
/// The value being a rendering rather than a typed column is 0057's *validate-on-load — PRESERVED,
/// and cheaply*: `vike_config::mirror` PARSES each row's value with `serde_json` and deserializes
/// the section's existing patch type from the assembled object, so no second validator is written,
/// every bound stays imported from `vike_model`, and a tombstoned key is refused with the message
/// it has always had.
///
/// ⚠ **It held a TOML rendering until 2026-09-18**, and the reader then spliced those renderings
/// back into a synthetic TOML document and parsed that — one scalar rendered as TOML, stored as
/// TOML, re-rendered as TOML and parsed twice. A JSON scalar is parsed once, by a parser that
/// decides the type. `vike_config::mirror`'s module doc carries what the change cost and what it
/// had to refuse to keep (`null`, a datetime, a non-finite float).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SettingRow {
    /// One of [`SETTINGS_SECTIONS`].
    pub section: String,
    /// The key's path INSIDE that section's file, dotted — `leverage_max`, `rate.max_utilization`.
    /// No section prefix: the `policy` section holds `leverage_max`, not `policy.leverage_max`.
    pub key: String,
    /// One JSON scalar — `1.0`, `"warn"`, `true`.
    pub value: String,
}

/// One row of the `venue_setting` table: a BRIDGE's operational configuration — the JForex server a
/// dukascopy account connects to, the IBKR gateway's host and port, the polymarket egress proxy.
///
/// ⚠ **`value` is a PLAIN STRING, not a JSON scalar, and that is the point of the table.**
/// [`SettingRow::value`] holds one JSON scalar because a typed schema deserializes it;
/// nothing deserializes these, so there is no encoding contract to get wrong. Writing a bare string
/// into `setting.value` is exactly what broke the CI box on 2026-09-21 — this table removes the class
/// rather than encoding around it.
///
/// ⚠ `tier` is `None` for a MACHINE-SCOPED value. The polymarket proxy is the family that takes
/// that shape: one process has one declared egress (`vike_polymarket::declare_egress`), so it is not
/// account-aware and cannot become so without that declaration changing shape. The DDL's total
/// `UNIQUE (venue, tier, field)` keeps the two scopes apart, because the
/// table stores that `None` as the word `'any'` — a real value a `UNIQUE` constrains. (⚠ Until §5.2
/// step 7 this read *"The DDL's two partial unique indexes keep the two scopes apart"*: the table
/// stored SQL NULL, which a `UNIQUE` does not constrain, so one index per scope was needed and the
/// NULL decided which applied — the shape owner ruling 2 refuses.)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct VenueSettingRow {
    /// The roster venue id, lowercase — `vike_model::VENUES`' spelling.
    pub venue: String,
    /// The tier a tier-scoped value answers for — `vike_model::AccountTier`, the one tier vocabulary
    /// (decision 0129) — or `None` for a machine-scoped value. The DDL `CHECK`s the stored words.
    /// No credential name carries a tier token any more (decision 0156 item 6).
    ///
    /// ⚠ **`None` is the RUST spelling only.** The column stores `'any'` for it since §5.2 step 7
    /// (SQL NULL before), and nothing outside `crate::schema::stored_venue_setting_tier` and
    /// `crate::schema::venue_setting_tier_of_stored` may translate between the two: a stored
    /// `'any'` that reached this field would render the legacy name `{HEAD}_ANY_{FIELD}`, which no
    /// store holds, and the row would stop answering with nothing to say why.
    pub tier: Option<vike_model::AccountTier>,
    /// The field name as the legacy credential key spelled it, upper-case — `SERVER`, `PROXY_HOST`.
    pub field: String,
    /// The value, verbatim. No encoding, no quoting.
    pub value: String,
}

/// Everything the settings tables hold, as data. **No connection, no path, no handle** — see this
/// module's doc for why that is the whole point of the type.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StoredSettings {
    /// `setting` rows, sorted by `(section, key)`.
    pub settings: Vec<SettingRow>,
    /// `venue_setting` rows, sorted by `(venue, tier, field)`.
    ///
    /// ⚠ **A THIRD table rather than a `config` key, and the reason is `deny_unknown_fields`.**
    /// Ruling 10 first filed these ten values as `setting` rows under `config.venue.<venue>…`, and
    /// that shape cannot work: `vike_config::Config` carries `#[serde(deny_unknown_fields)]` and
    /// has no `venue` field, so the whole `config` section failed to deserialize — MEASURED on
    /// the CI box 2026-09-21, where it took the arming ceiling with it and every venue read `paper`.
    /// Giving `Config` a map field would fix that by punching a permanent hole in the one property
    /// that schema exists for: at sixteen roster venues it would be the largest subtree in the
    /// settings model where a typo is accepted in silence.
    ///
    /// ⚠ **The earlier ruling's stated reason did not survive measurement either.** It chose a
    /// `section.key` path because *"`CONSUMPTION` refuses it if nothing reads it"* — but that table
    /// is a fixed list of literal keys and `is_consumed` answers `true` for a key it does not
    /// carry, so an unread `config.venue.*` key was never going to be gated under either shape.
    /// What a column table buys instead is real: the DDL's
    /// `CHECK (tier IN ('any','paper','demo','live'))` refuses a mistyped tier at write time, and
    /// its `UNIQUE (venue, tier, field)` encodes that a machine-scoped row (`'any'`) and a
    /// tier-scoped one are different rows rather than two spellings nobody compares. (⚠ Until §5.2
    /// step 7 this quoted `CHECK (tier IN ('paper','demo','live'))` and credited *"the two partial
    /// unique indexes"* with the second half — the NULL-discriminated shape step 7 retired.)
    pub venue: Vec<VenueSettingRow>,
}

impl StoredSettings {
    /// Every row, sorted — the shape both the reader and the writer produce, so two
    /// [`StoredSettings`] built from the same facts compare equal whatever order they were built
    /// in. The mirror gate leans on exactly that.
    pub fn sorted(mut self) -> Self {
        self.settings.sort();
        self.venue.sort();
        self
    }

    /// `true` when there is nothing at all — a store whose tables exist and are empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.settings.is_empty() && self.venue.is_empty()
    }
}

/// What [`read_settings`] found, and **why it found nothing when it found nothing**.
///
/// **The ADOPTION SEAL — the one probe that decides which source answers for every settings key.**
///
/// Present means: this box resolves its settings from the ROWS, and the four files are not opened
/// for resolution at all. Absent means: the files answer exactly as they always have. There is no
/// third state and no per-key fallback — `crates/vike-secrets/src/store.rs`'s [`crate::StoreBackend`]
/// decides which store answers for a credential NAME on one probe before any lookup, and this is
/// the same shape one table over. A key missing from the source that answered is MISSING and
/// resolves to its compiled-in default; it does not go looking in a file.
///
/// Created by the first [`write_setting_row_in`] and moved by every sanctioned write after it. See
/// [`crate::schema::DDL`] for the table and for its two dead columns (`venues_declared`,
/// `arming_rows`, dead since decision 0119), which this type does not carry.
///
/// ⚠ **[`setting_rows`](Adoption::setting_rows) is MECHANISM, not disclosure**: it is the ERASE
/// detector. Every sanctioned write updates it inside the transaction that changes the table, so a
/// disagreement in EITHER direction means rows arrived or left by some route other than the writer.
///
/// It is a COUNT and deliberately not a digest. A digest would make the store tamper-evident and
/// would also refuse a boot over a hand-edited `preferences.log_file_level` — the JSON incident
/// with a different value in the column. Counts are the largest check that cannot brick a box over
/// a legal value, and what they leave silent is stated where it can be acted on:
/// `vike_config::mirror`'s integrity check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adoption {
    /// RFC 3339 UTC, as `config adopt` observed it. Disclosure.
    pub adopted_at: String,
    /// The `vike-trader` version that performed the adoption. Disclosure.
    pub tool_version: String,
    /// Which of the four settings files existed at adoption, comma-separated in the order
    /// `vike_config::SECTION_FILES` listed them, or empty for none. Scopes the drift report, and
    /// tells a later deletion PR what it is deleting. ⚠ That constant was deleted with the files on
    /// 2026-09-27 (#2210, docs/decisions/0086), and the in-tree writers pass this empty since; it
    /// was cited as a live order here until 2026-09-28.
    pub files_present: String,
    /// `setting` rows as the last sanctioned write left them. The ERASE detector.
    pub setting_rows: usize,
}

/// An enum rather than an empty [`StoredSettings`] for the reason [`crate::AccountRows`] is one: three
/// of the four answers below mean *this box has not mirrored yet*, which is the ordinary state, and
/// collapsing them into "the settings rows are empty" would let a caller report an authoritative
/// nothing about a store it cannot see. During the mirror period all four are equally harmless —
/// the files win — which is exactly why the distinction has to be carried NOW, before they do not.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsSource {
    /// The tables are there and these are their rows (possibly none), together with the ADOPTION
    /// SEAL read from the same open.
    ///
    /// ⚠ **`adopted: None` is the ordinary answer and is not a degraded one.** It is every box that
    /// has mirrored but not crossed, which on the day `config adopt` ships is every box in the
    /// world. It is also `vike-trader secrets init`'s fresh store, whose `setting` table is created
    /// EMPTY by the shared DDL batch — which is exactly why the seal cannot be a table probe or a
    /// row count. See [`Adoption`].
    Rows {
        /// The tables' rows.
        rows: StoredSettings,
        /// The seal, or `None` when this box has not crossed.
        adopted: Option<Adoption>,
    },

    /// [`crate::StoreBackend::Absent`] — no settings database on this box at all.
    NoDatabase {
        /// Where a database would be.
        path: PathBuf,
    },
    /// A database at [`crate::SCHEMA_VERSION`] that predates the settings tables — i.e. a box
    /// migrated before 0057 Phase 1 and not mirrored since.
    TablesAbsent {
        /// The database that was opened.
        path: PathBuf,
    },
}

impl SettingsSource {
    /// The rows, or `None` for every arm that has none. The shape a loader wants: an unmirrored box
    /// contributes no layer, exactly as an absent file contributes no layer.
    #[must_use]
    pub fn rows(&self) -> Option<&StoredSettings> {
        match self {
            SettingsSource::Rows { rows, .. } => Some(rows),
            SettingsSource::NoDatabase { .. } | SettingsSource::TablesAbsent { .. } => None,
        }
    }

    /// The ADOPTION SEAL, or `None` for every arm that carries none.
    ///
    /// ⚠ **This is the probe, and it is asked of the SOURCE rather than of the rows**, because
    /// three of the states a caller can be in have rows and no seal and one has neither. A caller
    /// that reaches for [`SettingsSource::rows`] alone gets exactly the `Option` that threw this
    /// distinction away for the whole of the mirror period — see [`Adoption`].
    #[must_use]
    pub fn adoption(&self) -> Option<&Adoption> {
        match self {
            SettingsSource::Rows { adopted, .. } => adopted.as_ref(),
            SettingsSource::NoDatabase { .. } | SettingsSource::TablesAbsent { .. } => None,
        }
    }
}

impl std::fmt::Display for SettingsSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingsSource::Rows { rows, adopted: Some(a) } => write!(
                f,
                "{} setting rows — sealed {} by {}",
                rows.settings.len(),
                a.adopted_at,
                a.tool_version
            ),
            SettingsSource::Rows { rows, adopted: None } => write!(
                f,
                "{} setting rows — no integrity seal yet (decision 0086: there is no \
                 second source for these rows to answer below any more)",
                rows.settings.len()
            ),

            SettingsSource::NoDatabase { path } => {
                write!(
                    f,
                    "no settings database at {} — every key resolves to its compiled-in default",
                    path.display()
                )
            }
            SettingsSource::TablesAbsent { path } => write!(
                f,
                "the settings database {} carries no settings tables yet — it was migrated before \
                 they existed, and the first `vike-trader config set` creates them",
                path.display()
            ),
        }
    }
}

/// What [`write_settings`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SettingsWritten {
    /// `setting` rows after the write.
    pub settings: usize,
    /// `true` when this call created the `setting` table (a store migrated before it existed).
    pub tables_created: bool,
}
