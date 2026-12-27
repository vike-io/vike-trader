//! The `Fixture` — a throwaway settings directory holding NO store (`Fixture::empty`), the EMPTY
//! store `vike-trader secrets init` creates (`Fixture::initialised`), or a store SEEDED through the
//! writers production uses (`Fixture::seeded`, `Fixture::seeded_with`) — and the doors a test reads
//! and edits it through.
//!
//! A store is seeded the way a box gets one: `vike_secrets::create_store` creates it EMPTY, the
//! operator creates each ACCOUNT with its tier (`AccountEdit::Create`), and the account's keys are
//! written against it by FIELD (`vike_secrets::save_owned_credentials_unjournalled`, decision 0156
//! item 6). A name-addressed write (`vike_secrets::save_credentials_to_store_unjournalled`) files a
//! DEPLOYMENT row (no account, no venue) or a hub key, and mints no account.
//!
//! ⚠ **The `plant_*` doors are the one exception, and say so.** An older store holds shapes no
//! writer makes any more — a second unlabelled account of one `(venue, tier)`, a second ACTIVE row of
//! a venue under one address at another tier (decision 0274), a credential row under a LEGACY name
//! filed against an account, an ALIAS row — because the retired schema-2 fill or an older writer made
//! them and nothing converts a store (decision 0117). The readers must keep answering for those
//! shapes, so a test that is about one plants it by SQL, the only way left to make it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use vike_model::AccountTier;
use vike_secrets::{AccountEdit, AccountRows, CredentialOwner, CredentialUpsertIntent, StoreTable};

use super::values::{fake_value, is_hub_key};

/// The shared store's ACCOUNTS, `(venue, tier, fields)`, each unlabelled and holding one row per
/// field: one binance demo account with two keys, one binance live account with one (PLANTED, see
/// [`Fixture::seeded`]), and one dukascopy demo account (the UNLABELLED shape the ambiguity guard is
/// about).
pub const FIXTURE_ACCOUNTS: [(&str, AccountTier, &[&str]); 3] = [
    ("binance", AccountTier::Demo, &["API_KEY", "API_SECRET"]),
    ("binance", AccountTier::Live, &["API_KEY"]),
    ("dukascopy", AccountTier::Demo, &["LOGIN", "PASSWORD"]),
];

/// The shared store's one DEPLOYMENT row — a credential no account owns.
pub const FIXTURE_DEPLOYMENT_KEY: &str = "CLOUDFLARE_API_TOKEN";

/// The `superseded_at` marker the retired schema-2 fill wrote on an ALIAS row (a second spelling of
/// one account field). Spelled here because no production code writes it any more; the readers'
/// widened predicate (`crates/vike-secrets/src/db/read.rs`'s `live_predicate`) still answers such a
/// row.
const AGED_ALIAS_MARK: &str = "alias-of-the-canonical-tier-spelling";

/// `(name, fake value)` for every key, in the order given — the rows a seeded store holds.
pub fn fake_rows<K: AsRef<str>>(keys: impl IntoIterator<Item = K>) -> Vec<(String, String)> {
    keys.into_iter().map(|k| (k.as_ref().to_string(), fake_value(k.as_ref()))).collect()
}

/// The NAMES a `CredentialMap` holds, sorted — `CredentialMap` deliberately exposes `keys` and no per-key
/// `get`, so an assertion about which names survived says so here, once.
pub fn key_names(map: &vike_secrets::CredentialMap) -> BTreeSet<String> {
    map.keys().map(str::to_string).collect()
}

pub struct Fixture {
    _dir: tempfile::TempDir,
    settings: PathBuf,
}

impl Fixture {
    /// A settings directory with NOTHING in it — no database. The live gate's own shape, and the
    /// starting point every other constructor adds a store to.
    pub fn empty() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let settings = dir.path().join("settings");
        std::fs::create_dir_all(&settings).expect("settings dir");
        Fixture { _dir: dir, settings }
    }

    /// An EMPTY store as a box held it BEFORE the split (row 1.2): `<settings>/db/vike.db` alone, stamped, no
    /// row (`create_store` makes a split one now). Every writer and reader answers it as it always did.
    ///
    /// It IS the creator's store: `create_store` makes one (born split) in a scratch directory and its
    /// `rows/settings.db` becomes this directory's `db/vike.db` (the same schema, stamp and venue roster a creation
    /// laid down before the split; a born-split `settings.db` holds no key), in a 0700 `db/`.
    pub fn before_the_split() -> Fixture {
        let fx = Fixture::empty();
        let made = Fixture::empty();
        made.init();
        let db = fx.dir().join("db");
        std::fs::create_dir_all(&db).expect("db/");
        #[cfg(unix)]
        std::fs::set_permissions(&db, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .expect("0700");
        std::fs::copy(
            vike_secrets::split_db_path_in(made.dir()),
            vike_secrets::legacy_db_path_in(fx.dir()),
        )
        .expect("the store before the split");
        fx
    }

    /// An EMPTY store at the current schema, stamped, no row, BORN SPLIT ([`Self::init`]): `rows/settings.db`
    /// beside `db/keys.db`, the layout `vike-trader secrets init` makes and every split box runs. A test of the
    /// split itself starts from [`Self::before_the_split`] instead.
    pub fn initialised() -> Fixture {
        let fx = Fixture::empty();
        fx.init();
        fx
    }

    /// A store holding exactly `rows`, BY NAME: created EMPTY, then written through the
    /// name-addressed writer. A name `is_hub_key` claims lands in `hub_key`, every other one in
    /// `credential` as a DEPLOYMENT row — and a refused write panics with the refusal.
    pub fn seeded_with<K: AsRef<str>, V: AsRef<str>>(
        rows: impl IntoIterator<Item = (K, V)>,
        is_hub_key: impl Fn(&str) -> bool,
    ) -> Fixture {
        let fx = Fixture::initialised();
        fx.write(rows, is_hub_key);
        fx
    }

    /// The shared store: [`FIXTURE_ACCOUNTS`], each created and its fields attached, and the
    /// [`FIXTURE_DEPLOYMENT_KEY`] deployment row.
    pub fn seeded() -> Fixture {
        let fx = Fixture::initialised();
        for (venue, tier, fields) in FIXTURE_ACCOUNTS {
            // ⚠ binance's `live` row is PLANTED: beside the active unlabelled `demo` row it is a second
            // ACTIVE row under `binance/DEFAULT`, which `AccountEdit::Create` refuses since decision
            // 0274 and an older store may still hold.
            let id = if venue == "binance" && tier == AccountTier::Live {
                fx.plant_account(venue, tier, None)
            } else {
                fx.create_account(venue, tier, None)
            };
            fx.attach(id, fields);
        }
        fx.write([(FIXTURE_DEPLOYMENT_KEY, fake_value(FIXTURE_DEPLOYMENT_KEY))], is_hub_key);
        fx
    }

    /// Create the EMPTY store in this directory — `vike_secrets::create_store`, the one creator.
    pub fn init(&self) -> vike_secrets::StoreCreation {
        vike_secrets::create_store(self.arg())
            .unwrap_or_else(|e| panic!("create_store refused: {e}"))
    }

    /// Write `rows` BY NAME into this directory's store through
    /// `save_credentials_to_store_unjournalled` — hub keys (by `is_hub_key`) and deployment rows
    /// in one call each, both `CredentialUpsertIntent::Add` — panicking with the refusal if either write is
    /// refused.
    pub fn write<K: AsRef<str>, V: AsRef<str>>(
        &self,
        rows: impl IntoIterator<Item = (K, V)>,
        is_hub_key: impl Fn(&str) -> bool,
    ) {
        let mut node = Vec::new();
        let mut credentials = Vec::new();
        for (k, v) in rows {
            let row = (k.as_ref().to_string(), v.as_ref().to_string());
            if is_hub_key(&row.0) { node.push(row) } else { credentials.push(row) }
        }
        if !node.is_empty() {
            self.try_write(StoreTable::HubKey, &node, CredentialUpsertIntent::Add)
                .unwrap_or_else(|e| panic!("the hub-key write was refused: {e}"));
        }
        if !credentials.is_empty() {
            self.try_write(StoreTable::Credential, &credentials, CredentialUpsertIntent::Add)
                .unwrap_or_else(|e| panic!("the credential write was refused: {e}"));
        }
    }

    /// One name-addressed write, its answer handed back — for a test whose subject is the refusal.
    pub fn try_write(
        &self,
        table: StoreTable,
        rows: &[(String, String)],
        intent: CredentialUpsertIntent,
    ) -> std::io::Result<vike_secrets::StoreBackend> {
        vike_secrets::save_credentials_to_store_unjournalled(self.dir(), table, rows, intent)
    }

    /// **Create an account** — the operator's act, through the production router — and answer its
    /// id.
    pub fn create_account(&self, venue: &str, tier: AccountTier, label: Option<&str>) -> i64 {
        self.edit(AccountEdit::Create { venue, tier, label })
            .unwrap_or_else(|e| panic!("creating ({venue}, {tier}, {label:?}) was refused: {e}"))
            .after
            .expect("a create returns its row")
            .id
    }

    /// **Attach `fields` to account `id`** through the owner-addressed writer (`CredentialUpsertIntent::Add`),
    /// each holding `fake_value` of the NAME the writer files it under; answers those names, in the
    /// order given.
    pub fn attach(&self, id: i64, fields: &[&str]) -> Vec<String> {
        let venue = self.row(id).unwrap_or_else(|| panic!("no account {id}")).venue;
        let rows: Vec<(String, String)> = fields
            .iter()
            .map(|f| {
                let name = vike_secrets::account_credential_name(&venue, id, f);
                ((*f).to_string(), fake_value(&name))
            })
            .collect();
        let done = vike_secrets::save_owned_credentials_unjournalled(
            self.dir(),
            &CredentialOwner::Account(id),
            &rows,
            CredentialUpsertIntent::Add,
        )
        .unwrap_or_else(|e| panic!("attaching {fields:?} to account {id} was refused: {e}"));
        let expected: Vec<String> =
            fields.iter().map(|f| vike_secrets::account_credential_name(&venue, id, f)).collect();
        assert_eq!(done.names, expected, "the writer filed new fields under its own names");
        done.names
    }

    /// **Attach `fields` to `venue`'s APPLICATION rows** (`CredentialOwner::Venue` — cTrader's OAuth
    /// client, shared by every account of the venue), each holding `fake_value` of the name the
    /// writer files it under; answers those names.
    pub fn attach_venue(&self, venue: &str, fields: &[&str]) -> Vec<String> {
        let rows: Vec<(String, String)> = fields
            .iter()
            .map(|f| ((*f).to_string(), fake_value(&vike_secrets::venue_credential_name(venue, f))))
            .collect();
        vike_secrets::save_owned_credentials_unjournalled(
            self.dir(),
            &CredentialOwner::Venue(venue.to_string()),
            &rows,
            CredentialUpsertIntent::Add,
        )
        .unwrap_or_else(|e| panic!("attaching {fields:?} to venue {venue} was refused: {e}"))
        .names
    }

    /// **An ACTIVE account row planted by SQL**, for a shape the writer refuses
    /// (`vike_secrets::plant_account_for_test`); answers the id.
    pub fn plant_account(&self, venue: &str, tier: AccountTier, label: Option<&str>) -> i64 {
        vike_secrets::plant_account_for_test(self.dir(), venue, tier, label)
    }

    /// [`Self::create_account`] then [`Self::attach`]; answers the id.
    pub fn account_with(
        &self,
        venue: &str,
        tier: AccountTier,
        label: Option<&str>,
        fields: &[&str],
    ) -> i64 {
        let id = self.create_account(venue, tier, label);
        if !fields.is_empty() {
            self.attach(id, fields);
        }
        id
    }

    /// The NAME account `(venue, tier)`'s `field` is stored under — `account_credential_name` over
    /// [`Self::id_of`].
    pub fn key(&self, venue: &str, tier: &str, field: &str) -> String {
        vike_secrets::account_credential_name(venue, self.id_of(venue, tier), field)
    }

    /// **An UNLABELLED account row as an older store holds one, planted by SQL** — a second row of
    /// one `(venue, tier)` is the shape the retired fill made for dukascopy's two demo accounts and
    /// `AccountEdit::Create` refuses (`AmbiguousUnlabelledAccount`). Each `(name, field)` in `rows`
    /// is planted against it under that LEGACY name ([`Self::plant_legacy_credential`]). Answers the
    /// id.
    pub fn plant_aged_account(&self, venue: &str, tier: AccountTier, rows: &[(&str, &str)]) -> i64 {
        let id = self.plant_account(venue, tier, None);
        for (name, field) in rows {
            self.plant_legacy_credential(id, name, field);
        }
        id
    }

    /// **A credential row under a LEGACY name, filed against account `id` at `field`, as the retired
    /// fill filed it** (`DUKASCOPY_DEMO1_LOGIN` at `LOGIN`), holding `fake_value(name)`. Planted by
    /// SQL: the owner-addressed writer names a NEW row `{venue}#{id}.{FIELD}`, and a name-addressed
    /// write files no account at all.
    pub fn plant_legacy_credential(&self, id: i64, name: &str, field: &str) {
        self.conn()
            .execute(
                "INSERT INTO credential (account_id, field, value, name) VALUES (?1, ?2, ?3, ?4)",
                (id, field, fake_value(name), name),
            )
            .unwrap_or_else(|e| panic!("planting {name} on account {id} failed: {e}"));
    }

    /// **An ALIAS row as an older store holds one**: `alias`, a second spelling of the LIVE row
    /// `live` at the same owner and field with the same value, filed superseded under the retired
    /// fill's marker. No writer files one any more; the readers still answer it under its own name.
    /// The value is read through [`Self::values`], so on a split store the alias row holds it in its own row.
    pub fn plant_aged_alias(&self, live: &str, alias: &str) {
        let planted = self
            .values()
            .execute(
                "INSERT INTO main.credential (account_id, venue_id, field, value, name, secret, \
                 superseded_at) \
                 SELECT account_id, venue_id, field, value, ?2, secret, ?3 FROM credential \
                 WHERE name = ?1 AND superseded_at IS NULL",
                (live, alias, AGED_ALIAS_MARK),
            )
            .unwrap_or_else(|e| panic!("planting the alias {alias} of {live} failed: {e}"));
        assert_eq!(planted, 1, "`{live}` must be a live row to alias");
    }

    /// Every credential NAME the whole-table read answers, sorted.
    pub fn credential_names(&self) -> BTreeSet<String> {
        key_names(
            &vike_secrets::read_table(
                &self.db(),
                StoreTable::Credential,
                vike_secrets::CredentialScope::Full,
            )
            .map(|(m, _)| m)
            .expect("read the credential table"),
        )
    }

    pub fn arg(&self) -> Option<&str> {
        Some(self.settings.to_str().expect("utf-8 temp path"))
    }

    pub fn dir(&self) -> &Path {
        &self.settings
    }

    /// The settings database of this directory's LAYOUT (`vike_secrets::db_path_in`): `rows/settings.db` once
    /// split, else `db/vike.db`.
    pub fn db(&self) -> PathBuf {
        vike_secrets::db_path_in(&self.settings)
    }

    /// **A connection to the settings database** — the `Connection::open(fx.db()).expect("open")`
    /// preamble in front of nearly every raw-SQL assertion. It opens whatever is there, so call it
    /// after the store exists. ⚠ On a split store a venue key's value reads `vike_secrets::IN_KEYS` here:
    /// an assertion about a VALUE reads through [`Self::values`].
    pub fn conn(&self) -> rusqlite::Connection {
        super::sql::open(&self.db())
    }

    /// **[`Self::conn`], reading each row as every reader does.** On a split store `keys.db` is attached as `keys`
    /// and TEMP views named `credential` and `venue_setting` put each value held there back (what
    /// `crates/vike-secrets/src/db/mirror.rs`'s `open_for_values` lays down), so a raw `SELECT` sees the value a
    /// reader answers; a write names `main.<table>`. Before the split it is [`Self::conn`].
    pub fn values(&self) -> rusqlite::Connection {
        let conn = self.conn();
        let keys = vike_secrets::keys_db_path_in(self.dir());
        if !keys.is_file() {
            return conn;
        }
        conn.execute("ATTACH DATABASE ?1 AS keys", [keys.to_str().expect("utf-8 temp path")])
            .expect("attach keys.db");
        for (table, held, id) in [
            ("credential", "credential_value", "credential_id"),
            ("venue_setting", "venue_setting_value", "venue_setting_id"),
        ] {
            let select: Vec<String> = super::sql::columns(&conn, table)
                .iter()
                .map(|c| match c.as_str() {
                    "value" | "notes" => format!(
                        "CASE WHEN r.value IS '{held_mark}' THEN k.{c} ELSE r.{c} END AS {c}",
                        held_mark = vike_secrets::IN_KEYS
                    ),
                    other => format!("r.\"{other}\" AS \"{other}\""),
                })
                .collect();
            conn.execute_batch(&format!(
                "CREATE TEMP VIEW {table} AS SELECT {} FROM main.{table} r \
                 LEFT JOIN keys.{held} k ON k.{id} = r.id;",
                select.join(", ")
            ))
            .expect("the value view");
        }
        conn
    }

    /// **A DEPLOYMENT row's value moved into `keys.db`**, as a split store holds a value the write law claims
    /// (`vike_secrets::move_credential_to_keys_db_for_test`, the one spelling the other crates' tests share). Every
    /// row of `name` moves (a retired one too); a row the writer already filed in `keys.db` stays as it is.
    pub fn move_to_keys_db(&self, name: &str) {
        vike_secrets::move_credential_to_keys_db_for_test(self.dir(), name);
    }

    pub fn accounts(&self) -> Vec<vike_secrets::AccountRow> {
        match super::store::store_in(self.dir()).accounts().expect("the store opened") {
            AccountRows::Known(rows) => rows,
            AccountRows::Unanswerable(why) => panic!("the store could not be asked: {why}"),
        }
    }

    pub fn row(&self, id: i64) -> Option<vike_secrets::AccountRow> {
        self.accounts().into_iter().find(|a| a.id == id)
    }

    /// The row an operator would pick for a venue/tier, by the cells a listing shows.
    pub fn id_of(&self, venue: &str, tier: &str) -> i64 {
        let rows = self.accounts();
        let hit: Vec<&vike_secrets::AccountRow> =
            rows.iter().filter(|a| a.venue == venue && a.tier.as_str() == tier).collect();
        assert_eq!(hit.len(), 1, "the fixture must carry ONE {venue}/{tier} row: {hit:?}");
        hit[0].id
    }

    /// The write, through the door a production caller uses — the Backend-aware router, never the
    /// db function directly, so every test here exercises the store choice as well as the write.
    pub fn edit(
        &self,
        edit: AccountEdit<'_>,
    ) -> Result<vike_secrets::AccountWrite, vike_secrets::StoreError> {
        vike_secrets::edit_account_in_unjournalled(self.dir(), edit)
    }
}
