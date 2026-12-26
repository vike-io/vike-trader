//! Shared helpers for the panel suites: harness builders, grid builders (in memory and over a real
//! throwaway store), tree walkers. The process, the typed values and the dry write are
//! `vike_account_manager::test_support`'s, shared with vike-app-core's credential suite.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use egui::accesskit::Role;
use egui_kittest::kittest::NodeT;
use egui_kittest::{Harness, Node};
use vike_account_manager::test_support::{dry_credentials, pencil};
use vike_account_manager::{
    AccountManagerCredentialWrite, AccountManagerGrids, account_manager_ui,
};
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::feed_status::DataClientConnectionState;
use vike_paths::scratch::ScratchDir;
use vike_secrets::account_credentials::CredentialRegistry;
use vike_secrets::account_directory::AccountDirectory;
use vike_secrets::{AccountRow, AccountRows, CredentialOwner, CredentialScope};
use vike_ui_theme::appearance::ThemeAppearance;

// ------------------------------------------------------------------------------------------
// Grids in memory — account ROWS and their fields, no store on disk
// ------------------------------------------------------------------------------------------

/// One ACTIVE account row of `venue` at `tier`, `label` `None` for the default account.
pub(crate) fn row(id: i64, venue: &str, tier: AccountTier, label: Option<&str>) -> AccountRow {
    AccountRow {
        id,
        venue: venue.to_string(),
        tier,
        label: label.map(str::to_string),
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    }
}

/// The grid over `venues` that `rows` and `book` fold to — the three store reads, in memory.
pub(crate) fn grids_of(
    venues: &[&str],
    rows: Vec<AccountRow>,
    book: CredentialRegistry,
) -> AccountManagerGrids {
    let dir = AccountDirectory::from_rows(AccountRows::Known(rows), Some(BTreeMap::new()))
        .with_credentials(book);
    AccountManagerGrids::for_venues(venues, &dir, &HashMap::new())
}

/// ONE venue whose DEFAULT account holds a DEMO row (id 1) and a LIVE row (id 2) and no credential
/// — so a count of ✏ buttons is a count of THAT venue's account rows, and the rail's single row is
/// the SELECTED one, which the detail pane is therefore showing.
pub(crate) fn one_venue(venue: &'static str) -> AccountManagerGrids {
    demo_and_live(&[venue], venue)
}

/// The grid over `venues` in which `venue`'s DEFAULT account holds a DEMO row (id 1) and a LIVE row
/// (id 2) and no credential; [`one_venue`] is it over that venue alone.
pub(crate) fn demo_and_live(venues: &[&str], venue: &str) -> AccountManagerGrids {
    grids_of(
        venues,
        vec![row(1, venue, AccountTier::Demo, None), row(2, venue, AccountTier::Live, None)],
        CredentialRegistry::new(),
    )
}

/// The harness over [`one_venue`].
pub(crate) fn harness(venue: &'static str) -> Harness<'static, ()> {
    harness_with(venue, HashMap::new())
}

/// The same, with a live-feed status map — the fact the DETAIL pane's `Status` row renders and
/// the rail's dots deliberately do not.
pub(crate) fn harness_with(
    venue: &'static str,
    live: HashMap<String, DataClientConnectionState>,
) -> Harness<'static, ()> {
    harness_grids(one_venue(venue), live)
}

/// The same, over a grid the caller built — the door the sentinel-value suite and the
/// unreadable-store suite come through. The grid carries its own store health.
pub(crate) fn harness_grids(
    grids: AccountManagerGrids,
    live: HashMap<String, DataClientConnectionState>,
) -> Harness<'static, ()> {
    // `journal: None` — these tests assert about the TREE, and a ledger they never write to is one
    // fewer thing that could make them pass for the wrong reason.
    AccountManagerHarness { live, ..AccountManagerHarness::new(grids) }.build()
}

// ------------------------------------------------------------------------------------------
// A REAL throwaway store — for the suites that Save, Remove or read a value back
// ------------------------------------------------------------------------------------------

/// An EMPTY settings database in a self-deleting scratch directory, created the one way a store
/// comes into being (`vike-trader secrets init`'s library half).
pub(crate) fn scratch_store(tag: &str) -> ScratchDir {
    // The system temp directory is legitimate in a test — `crates/vike-ops/tests/hygiene/system_temp_gate.rs`
    // scopes itself to production code. `ScratchDir` is unique per process and self-deleting.
    let dir = ScratchDir::create_in(&std::env::temp_dir(), tag).expect("scratch root");
    vike_secrets::create_store(Some(dir.path().to_str().expect("utf-8 scratch root")))
        .expect("create the empty store");
    dir
}

/// Create an account row with its tier — the operator's act; a credential write never creates one.
pub(crate) fn create_account(
    dir: &Path,
    venue: &str,
    tier: AccountTier,
    label: Option<&str>,
) -> i64 {
    match vike_secrets::edit_account_in_unjournalled(
        dir,
        vike_secrets::AccountEdit::Create { venue, tier, label },
    ) {
        Ok(created) => created.after.expect("a create returns its row").id,
        // A neighbour at another tier under the same address: refused by the writer (decision 0274),
        // held by an older store, so planted the way such a store holds it.
        Err(vike_secrets::StoreError {
            kind: vike_secrets::StoreErrorKind::AccountLabelInUse { .. },
            ..
        }) => vike_secrets::plant_account_for_test(dir, venue, tier, label),
        Err(e) => panic!("create the account: {e}"),
    }
}

/// Write `pairs` (field, value) to `owner` through the record-less test door; returns the NAMES the
/// writer stored them under, in order.
pub(crate) fn seed_fields(
    dir: &Path,
    owner: &CredentialOwner,
    pairs: &[(&str, &str)],
) -> Vec<String> {
    let rows: Vec<(String, String)> =
        pairs.iter().map(|(f, v)| ((*f).to_string(), (*v).to_string())).collect();
    vike_secrets::save_owned_credentials_unjournalled(
        dir,
        owner,
        &rows,
        vike_secrets::CredentialUpsertIntent::Add,
    )
    .expect("seed the fields")
    .names
}

/// The store's handle over `dir`, unscoped.
pub(crate) fn store_at(dir: &Path) -> vike_secrets::CredentialStore {
    vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(dir)),
        CredentialScope::Full,
    )
}

/// The grid the panel's caller would build over `dir`'s store this frame.
pub(crate) fn store_grids(dir: &Path) -> AccountManagerGrids {
    AccountManagerGrids::read(&store_at(dir), &HashMap::new())
}

/// Every account's and venue's credential fields the store holds — what any reader of the box
/// would see, values and all (redacted in `Debug`).
pub(crate) fn stored_book(dir: &Path) -> CredentialRegistry {
    store_at(dir).credential_registry().expect("the credential store reads")
}

/// Account `id`'s TRIMMED value of `field`, as the store holds it.
pub(crate) fn stored_field(dir: &Path, id: i64, field: &str) -> Option<String> {
    stored_book(dir).account(id).and_then(|f| f.get(field)).map(str::to_string)
}

// ------------------------------------------------------------------------------------------
// Tree walkers
// ------------------------------------------------------------------------------------------

/// Every accessibility node matching `pred`, in tree order.
///
/// Walked explicitly rather than through `get_by_*` because a plain label could render the SAME ✏
/// glyph as a plain label, and this test must count BUTTONS. (egui files a `Role::Label`'s text
/// under the node's `value`, not its `label`, so the two are already distinguishable — asserting
/// the role as well means the count cannot start matching the legend if that ever changes.)
pub fn nodes<'t, 'h>(h: &'t Harness<'h, ()>, pred: impl Fn(&Node<'t>) -> bool) -> Vec<Node<'t>> {
    h.root().children_recursive().filter(|n| pred(n)).collect()
}

pub(crate) fn edit_buttons<'t, 'h>(h: &'t Harness<'h, ()>) -> Vec<Node<'t>> {
    nodes(h, |n| {
        let a = n.accesskit_node();
        a.role() == Role::Button && a.label().as_deref() == Some(pencil().as_str())
    })
}

pub(crate) fn text_fields<'t, 'h>(h: &'t Harness<'h, ()>) -> Vec<Node<'t>> {
    nodes(h, |n| {
        matches!(
            n.accesskit_node().role(),
            Role::TextInput | Role::MultilineTextInput | Role::PasswordInput
        )
    })
}

pub(crate) fn password_fields<'t, 'h>(h: &'t Harness<'h, ()>) -> Vec<Node<'t>> {
    nodes(h, |n| n.accesskit_node().role() == Role::PasswordInput)
}

/// **The ONE panel harness every suite in this binary opens** — the REAL `account_manager_ui` at a
/// window size, under the app's type or a whole installed appearance. Each suite's own constructor
/// (`harness_grids` above, `account_editor`'s `harness` and `harness_preselect`, `layout`'s and
/// `selection_colour`'s `panel`) is a thin wrapper that sets exactly the options it needs.
///
/// [`AccountManagerHarness::new`] carries the defaults; a wrapper overrides fields with `..`.
pub(crate) struct AccountManagerHarness {
    pub(crate) size: egui::Vec2,
    /// The grid — and with it the health of the reads it was folded from.
    pub(crate) grids: AccountManagerGrids,
    pub(crate) live: HashMap<String, DataClientConnectionState>,
    pub(crate) credentials: AccountManagerCredentialWrite<'static>,
    /// Asked once per frame that DRAWS, never on the type-binding first frame — so a one-shot
    /// `take` in the closure a wrapper passes is offered on the first drawn frame and never again.
    pub(crate) preselect: Box<dyn FnMut() -> Option<AccountLabel>>,
    /// `Some` installs this whole appearance (`appearance_ready`) INSTEAD of the app's type alone
    /// (`type_ready`) — the theme is what the panel reads its accent from.
    pub(crate) appearance: Option<ThemeAppearance>,
    /// Whether [`AccountManagerHarness::build`] settles the panel with one more `run()` before returning it.
    pub(crate) run: bool,
}

impl AccountManagerHarness {
    /// A 1000×800 window, no live feed, [`dry_credentials`], no preselection, the app's type, and a
    /// `run()` before the harness is handed back.
    pub(crate) fn new(grids: AccountManagerGrids) -> Self {
        AccountManagerHarness {
            size: egui::vec2(1000.0, 800.0),
            grids,
            live: HashMap::new(),
            credentials: dry_credentials(),
            preselect: Box::new(|| None),
            appearance: None,
            run: true,
        }
    }

    pub(crate) fn build(self) -> Harness<'static, ()> {
        let AccountManagerHarness {
            size,
            grids,
            live,
            credentials,
            mut preselect,
            appearance,
            run,
        } = self;
        // The app's type (faces AND sizes), so the widths this suite measures are the app's — and
        // bound before the first draw, because the panel draws icons.
        let mut h = Harness::builder().with_size(size).build_ui(move |ui| {
            let ready = match &appearance {
                Some(look) => vike_ui_theme::harness::appearance_ready(ui.ctx(), look),
                None => vike_ui_theme::harness::type_ready(ui.ctx()),
            };
            if ready {
                account_manager_ui(ui, &grids, &live, credentials, preselect());
            }
        });
        if run {
            h.run();
        }
        h
    }
}
