//! What the rows say: every account they name, resolved through the one tier authority, by row id and route key.

use super::*;

/// What the rows say about an account that may be a LANE TWIN (`vike_secrets::AccountRows::derive_lane_twins`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountFollowTwin {
    /// An ordinary account: the row is the operator's own.
    No,
    /// A twin the rows DERIVE now (`AccountDirectory::is_derived_lane_twin`).
    Derived,
    /// A twin that runs and whose derived row is gone from the view ([`AccountFollowWatcher::follow_lane_twins`]).
    Vanished,
}

/// One account the rows name, resolved through the one authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountFollowTarget {
    pub(crate) venue: String,
    pub(crate) label: AccountLabel,
    pub(crate) route_key: AccountRef,
    /// The tier it runs at, or the block that says it does not.
    pub(crate) tier: Result<AccountTier, ArmingBlock>,
    pub(crate) twin: AccountFollowTwin,
    /// The id of the active row it runs on at that tier ([`row_id`]); `None` for a derived lane twin (its row
    /// carries its parent's id) and an account that does not run. What a rename leaves in place.
    pub(crate) id: Option<i64>,
}

/// Every account the rows know of on any roster venue, resolved by `account_tier`: the function the
/// boot path calls, so a row means the same thing to both.
pub(crate) fn wanted_accounts(accounts: &AccountDirectory) -> Vec<AccountFollowTarget> {
    let mut out = Vec::new();
    for venue in vike_model::VENUES.iter() {
        for label in known_accounts(venue, Some(accounts)) {
            let tier = account_tier(Some(accounts), venue, &label);
            let derived =
                label.text().is_some_and(|text| accounts.is_derived_lane_twin(venue, text));
            let id = match tier {
                Ok(tier) if !derived => row_id(accounts, venue, &label, tier),
                _ => None,
            };
            // Every `VENUES` word is a venue's: no row of the roster is skipped here.
            let Some(route_key) = account_of(venue, label) else { continue };
            out.push(AccountFollowTarget {
                venue: (*venue).to_string(),
                route_key,
                label,
                tier,
                twin: if derived { AccountFollowTwin::Derived } else { AccountFollowTwin::No },
                id,
            });
        }
    }
    out
}

/// The id of the active row `label`'s account of `venue` runs on at `tier` (the lowest of several, the book
/// `AccountDirectory::account_row` picks), or `None` when the rows hold none.
fn row_id(
    accounts: &AccountDirectory,
    venue: &str,
    label: &AccountLabel,
    tier: AccountTier,
) -> Option<i64> {
    let rows = accounts.rows()?.ok()?.known()?;
    rows.iter()
        .filter(|r| {
            r.active && r.venue == venue && r.tier == tier && r.label.as_deref() == label.text()
        })
        .map(|r| r.id)
        .min()
}

/// The route key row `id` carries NOW, active or not, or `None` when no row has that id or the rows were not
/// read. A derived lane twin's row carries its parent's id and is never the one.
pub(super) fn route_key_of_row(accounts: &AccountDirectory, id: i64) -> Option<AccountRef> {
    let rows = accounts.rows()?.ok()?.known()?;
    let row = rows.iter().find(|r| {
        r.id == id
            && !r.label.as_deref().is_some_and(|l| accounts.is_derived_lane_twin(&r.venue, l))
    })?;
    let label = match row.label.as_deref() {
        None => AccountLabel::Default,
        Some(text) => AccountLabel::parse(text).ok()?,
    };
    account_of(&row.venue, label)
}

/// **The route key of every account the rows configure, active or not, by venue, or why they could not be read**:
/// what the door counts a bare venue by (decision 0254). A derived lane twin is one account's second lane, no account,
/// so it is left out; a default account nobody wrote a row for is no account either, which is why this does not ask
/// [`known_accounts`]. A label the grammar refuses names no addressable account, as there.
pub(crate) fn configured_accounts(
    accounts: &AccountDirectory,
) -> Result<HashMap<vike_model::Venue, Vec<AccountRef>>, String> {
    let rows = match accounts.rows() {
        Some(Ok(rows)) => rows,
        Some(Err(why)) => return Err(why.to_string()),
        None => return Err("the rows were not read".to_string()),
    };
    let rows = rows.known().ok_or("this box has no account table")?;
    let mut by_venue: HashMap<vike_model::Venue, Vec<AccountRef>> = HashMap::new();
    for row in rows {
        let label = match row.label.as_deref() {
            None => AccountLabel::Default,
            Some(text) if accounts.is_derived_lane_twin(&row.venue, text) => continue,
            Some(text) => match AccountLabel::parse(text) {
                Ok(label) => label,
                Err(_) => continue,
            },
        };
        // A row of a venue this build does not know names no account the door can address. The row's word is read
        // here, once: the door's verb takes the typed venue (`AccountReadiness::configured_accounts`).
        let Some(key) = account_of(&row.venue, label) else { continue };
        let keys = by_venue.entry(key.venue).or_default();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    Ok(by_venue)
}

/// The route keys of the operator's REAL accounts that spell a lane twin's label: the rows hold an account under
/// the label (so `derive_lane_twins` stands down for the venue), and it is not a derived twin. What the control
/// door must be told, because the published block of such an engine is the derived twin's to the letter when it is
/// mounted on the twin's symbol ([`AccountFollowWorld::publish_lane_twin_flags`]).
pub(super) fn real_twin_label_keys(wanted: &[AccountFollowTarget]) -> Vec<AccountRef> {
    wanted
        .iter()
        .filter(|w| {
            w.twin == AccountFollowTwin::No
                && w.label
                    .text()
                    .is_some_and(|text| vike_venues::is_lane_twin_label(&w.venue, text))
        })
        .map(|w| w.route_key)
        .collect()
}
