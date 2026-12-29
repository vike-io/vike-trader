//! The `venue.*` block of `vike-trader config show` — every DECLARED venue field
//! (`vike_venues::venue_fields::VENUE_FIELDS`) with its value and where the value came from, plus
//! every stored row the catalog does not declare, flagged as read by nothing. Secret values are
//! never printed.

use std::collections::{BTreeMap, BTreeSet};

use vike_secrets::venue_setting::{SettingTier, VenueSettings, venue_setting_key};
use vike_venues::venue_fields::{VENUE_FIELDS, VenueField, VenueFieldName, venue_field};

/// One printed row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VenueRow {
    /// The dotted key an operator types.
    pub(crate) key: String,
    /// The value in force, `-` for an empty default, `<set>` for a secret field's row or an
    /// undeclared row (whose secrecy nothing can say).
    pub(crate) value: String,
    /// Where the value came from ([`VenueOrigin`]).
    pub(crate) origin: VenueOrigin,
    /// Whether the field is a secret. `false` beside a `<set>` value therefore means exactly one
    /// thing: a [`VenueOrigin::Undeclared`] row, whose value is withheld because nothing can say it is safe.
    pub(crate) secret: bool,
    /// What the field does.
    pub(crate) doc: &'static str,
}

// The row a display slot shows is the one stored at EXACTLY its tier, `VenueSettings::get_exact`,
// never `get`'s tier-fallback. `get` answers "the row for this tier, else the machine-scoped one",
// which is right for a READER that wants an effective value. This display wants the opposite
// question — "did an operator actually store a value AT THIS SCOPE" — because a display built on
// `get` would render a stray machine-scoped row as though it were every tier's own stored value, and
// a stray tier-scoped row under a machine-scoped field's `Any` slot could never surface at all
// (`get`'s fallback only ever targets `Any`, so it is a no-op when the query tier already IS `Any`).

fn declared_row(f: &VenueField, tier: SettingTier, stored: Option<&str>) -> VenueRow {
    let (value, origin) = match stored {
        Some(_) if f.secret => ("<set>".to_string(), VenueOrigin::Database),
        Some(v) => (v.to_string(), VenueOrigin::Database),
        None if f.default.is_empty() => ("-".to_string(), VenueOrigin::Default),
        None => (f.default.to_string(), VenueOrigin::Default),
    };
    VenueRow {
        key: venue_setting_key(f.venue, tier.tier(), &f.field),
        value,
        origin,
        secret: f.secret,
        doc: f.doc,
    }
}

/// Every declared field (a tier-scoped field once per tier), matched to a stored row by EXACT
/// scope, then every stored row that neither loop above claimed — either its field is declared by
/// nothing, or it is declared but stored at a scope that field does not use — flagged rather than
/// silently rendered as if it were the matching declared row's value. Narrowed by `filter` (a
/// substring of the key).
pub(crate) fn venue_rows(
    stored: &BTreeMap<String, VenueSettings>,
    filter: Option<&str>,
) -> Vec<VenueRow> {
    let mut out = Vec::new();
    // `(venue, tier, field)` — every row a declared field claimed at ITS OWN scope, so the second
    // pass below can tell "no reader will find this" from "already shown above".
    let mut claimed: BTreeSet<(&str, SettingTier, &VenueFieldName)> = BTreeSet::new();
    for f in VENUE_FIELDS {
        let s = stored.get(f.venue);
        let mut claim_and_push = |t: SettingTier| {
            let value = s.and_then(|s| s.get_exact(t, &f.field));
            if value.is_some() {
                claimed.insert((f.venue, t, &f.field));
            }
            out.push(declared_row(f, t, value));
        };
        if f.tier_scoped {
            for t in vike_model::AccountTier::ALL.map(SettingTier::Tier) {
                claim_and_push(t);
            }
        } else {
            claim_and_push(SettingTier::Any);
        }
    }
    for s in stored.values() {
        for (tier, field, value) in s.rows() {
            if claimed.contains(&(s.venue(), tier, field)) {
                continue;
            }
            let key = venue_setting_key(s.venue(), tier.tier(), field);
            out.push(match venue_field(s.venue(), field) {
                // A DECLARED field stored at a scope it does not use is not a typo, and its
                // secrecy is known: show the value (it is what to re-write at the right scope)
                // unless the field is a secret, and carry the field's own `secret` flag, so `<set>`
                // beside `secret: false` below can only mean "a row no field declares".
                Some(f) => VenueRow {
                    key,
                    value: if f.secret { "<set>".to_string() } else { value.to_string() },
                    origin: VenueOrigin::Misscoped,
                    secret: f.secret,
                    doc: "declared, but stored at a scope that field does not use — this row is \
                          not read as that field's value",
                },
                None => VenueRow {
                    key,
                    value: "<set>".to_string(),
                    origin: VenueOrigin::Undeclared,
                    secret: false,
                    doc: "declared by no field: NOTHING READS THIS ROW",
                },
            });
        }
    }
    out.retain(|r| filter.is_none_or(|p| r.key.contains(p)));
    out
}

/// The human table.
pub(crate) fn print_venue_table(rows: &[VenueRow]) {
    if rows.is_empty() {
        return;
    }
    println!();
    println!(
        "venue settings — `vike-trader config set venue.<venue>[.<tier>].<field> <value>` (restart to apply):"
    );
    let width = rows.iter().map(|r| r.key.len()).max().unwrap_or(0);
    for r in rows {
        let mark = if r.origin.is_flagged() { "⚠ " } else { "  " };
        println!("{mark}{:<width$}  {:<24}  {}", r.key, r.value, r.origin);
    }
}

/// Where a venue row's value came from. The last two are rows nothing reads, which need different fixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VenueOrigin {
    /// A stored row at the field's own scope.
    Database,
    /// No stored row: the field's default stands.
    Default,
    /// A stored row no field declares — nothing reads it.
    Undeclared,
    /// A stored row whose field IS declared but at another scope — nothing reads it either, but the operator
    /// needs a different fix (re-write it at the field's scope).
    Misscoped,
}

impl VenueOrigin {
    /// The printed cell and the `--json` word.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            VenueOrigin::Database => "database",
            VenueOrigin::Default => "default",
            VenueOrigin::Undeclared => "undeclared",
            VenueOrigin::Misscoped => "misscoped",
        }
    }

    /// Whether it is one of the two flagged shapes (a row nothing reads).
    fn is_flagged(self) -> bool {
        matches!(self, VenueOrigin::Undeclared | VenueOrigin::Misscoped)
    }
}

/// The table's cell: [`VenueOrigin::as_str`].
impl std::fmt::Display for VenueOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use vike_secrets::VenueSettingRow;
    use vike_secrets::venue_setting::VenueSettings;

    use super::*;

    fn stored(rows: &[(&str, Option<&str>, &str, &str)]) -> BTreeMap<String, VenueSettings> {
        let rows: Vec<VenueSettingRow> = rows
            .iter()
            .map(|(v, t, f, val)| VenueSettingRow {
                venue: (*v).to_string(),
                tier: t.map(|t| t.parse().expect("a tier")),
                field: (*f).to_string(),
                value: (*val).to_string(),
            })
            .collect();
        let mut out = BTreeMap::new();
        for r in &rows {
            out.entry(r.venue.clone()).or_insert_with(|| VenueSettings::from_rows(&r.venue, &rows));
        }
        out
    }

    #[test]
    fn every_declared_field_is_listed_with_its_origin() {
        let rows = venue_rows(&stored(&[("polymarket", None, "PROXY_PORT", "11080")]), None);
        let port = rows.iter().find(|r| r.key == "venue.polymarket.proxy_port").unwrap();
        assert_eq!((port.value.as_str(), port.origin), ("11080", VenueOrigin::Database));
        let host = rows.iter().find(|r| r.key == "venue.polymarket.proxy_host").unwrap();
        assert_eq!((host.value.as_str(), host.origin), ("127.0.0.1", VenueOrigin::Default));
        for tier in ["paper", "demo", "live"] {
            assert!(rows.iter().any(|r| r.key == format!("venue.ibkr.{tier}.backend")), "{tier}");
        }
    }

    #[test]
    fn a_secret_value_and_an_undeclared_row_are_never_printed() {
        let rows = venue_rows(
            &stored(&[
                ("polymarket", None, "SOCKS_PROXY", "socks5h://u:hunter2@h:1"),
                ("binance", None, "MAINNET", "1"),
            ]),
            None,
        );
        let sp = rows.iter().find(|r| r.key == "venue.polymarket.socks_proxy").unwrap();
        assert_eq!(sp.value, "<set>");
        let stray = rows.iter().find(|r| r.key == "venue.binance.mainnet").unwrap();
        assert_eq!(stray.origin, VenueOrigin::Undeclared);
        assert_eq!(stray.value, "<set>");
        assert!(!format!("{rows:?}").contains("hunter2"));
    }

    /// Both shapes of a row nothing reads carry the table's warning mark; a row that is read does not. The cells are
    /// the words `--json` has always written.
    #[test]
    fn both_unread_shapes_are_flagged_and_nothing_else_is() {
        assert!(VenueOrigin::Undeclared.is_flagged() && VenueOrigin::Misscoped.is_flagged());
        assert!(!VenueOrigin::Database.is_flagged() && !VenueOrigin::Default.is_flagged());
        let cells = [
            VenueOrigin::Database,
            VenueOrigin::Default,
            VenueOrigin::Undeclared,
            VenueOrigin::Misscoped,
        ]
        .map(VenueOrigin::as_str);
        assert_eq!(cells, ["database", "default", "undeclared", "misscoped"]);
    }

    #[test]
    fn the_filter_narrows_by_key() {
        let rows = venue_rows(&BTreeMap::new(), Some("ibkr"));
        assert!(!rows.is_empty() && rows.iter().all(|r| r.key.starts_with("venue.ibkr.")));
    }

    /// **PF-36, one direction.** A MACHINE-scoped row must not satisfy a TIER-SCOPED field's
    /// display slot. Under the rejected `s.get(tier, field)` design — `get`'s own tier-fallback
    /// shortcut — this row would have rendered as though it were EVERY tier's own stored value
    /// (`get(Paper, "backend")` falls through to the `Any` row when no `Paper` row exists). All three
    /// tier rows this suite's OTHER test already found present must therefore show the field's
    /// DEFAULT here, never the stray value — and the stray row itself must still be shown, flagged,
    /// rather than vanishing (the pre-PF-36 second loop's `venue_field(..).is_none()` check let a
    /// row for a DECLARED field name disappear silently once it existed at any scope).
    #[test]
    fn a_machine_scoped_row_does_not_satisfy_a_tier_scoped_field_and_is_flagged() {
        let rows = venue_rows(&stored(&[("ibkr", None, "BACKEND", "cpapi")]), None);
        for tier in ["paper", "demo", "live"] {
            let key = format!("venue.ibkr.{tier}.backend");
            let row = rows.iter().find(|r| r.key == key).unwrap_or_else(|| panic!("{key} missing"));
            assert_eq!(
                (row.value.as_str(), row.origin),
                ("socket", VenueOrigin::Default),
                "{key}: a machine-scoped row must not render as this tier's own stored value"
            );
        }
        let stray = rows
            .iter()
            .find(|r| r.key == "venue.ibkr.backend")
            .expect("the machine-scoped row must be shown, flagged, not silently dropped");
        // A declared field stored at the wrong scope is its own state, not a typo: the field is
        // known to be non-secret, so the value is shown (it is what to re-write at the right
        // scope) and the origin says "misscoped" rather than "undeclared".
        assert_eq!(
            (stray.origin, stray.value.as_str(), stray.secret),
            (VenueOrigin::Misscoped, "cpapi", false)
        );
    }

    /// …and a mis-scoped row of a SECRET field keeps the secret's redaction and its flag, so
    /// `<set>` beside `secret: false` always means "a row no field declares", never "a redaction".
    #[test]
    fn a_misscoped_secret_row_stays_redacted_and_flagged_secret() {
        let rows = venue_rows(
            &stored(&[("polymarket", Some("demo"), "SOCKS_PROXY", "socks5h://u:hunter2@h:1")]),
            None,
        );
        let stray = rows
            .iter()
            .find(|r| r.key == "venue.polymarket.demo.socks_proxy")
            .expect("the mis-scoped secret row is shown");
        assert_eq!(
            (stray.origin, stray.value.as_str(), stray.secret),
            (VenueOrigin::Misscoped, "<set>", true)
        );
        assert!(!format!("{rows:?}").contains("hunter2"));
        // A row no field declares is still the ambiguous-by-design one.
        let rows = venue_rows(&stored(&[("binance", None, "MAINNET", "1")]), None);
        let typo = rows.iter().find(|r| r.key == "venue.binance.mainnet").unwrap();
        assert_eq!(
            (typo.origin, typo.value.as_str(), typo.secret),
            (VenueOrigin::Undeclared, "<set>", false)
        );
    }

    /// **PF-36, the other direction.** A TIER-scoped row must not satisfy a MACHINE-scoped field's
    /// display slot. `get(Any, field)` can never reach it through the fallback (the fallback always
    /// targets `Any`, so it is a no-op when the query is already `Any`) — this direction was never
    /// about `get` leaking a value across scopes, it is about the row not silently VANISHING, which
    /// the pre-PF-36 second loop let happen for any field the catalog declares at all, regardless of
    /// the scope it was actually stored at.
    #[test]
    fn a_tier_scoped_row_does_not_satisfy_a_machine_scoped_field_and_is_flagged() {
        let rows =
            venue_rows(&stored(&[("polymarket", Some("demo"), "PROXY_HOST", "<host>")]), None);
        let any_row = rows.iter().find(|r| r.key == "venue.polymarket.proxy_host").unwrap();
        assert_eq!(
            (any_row.value.as_str(), any_row.origin),
            ("127.0.0.1", VenueOrigin::Default),
            "the machine-scoped display must show the default, never the stray tier row's value"
        );
        let stray = rows
            .iter()
            .find(|r| r.key == "venue.polymarket.demo.proxy_host")
            .expect("the tier-scoped row must be shown, flagged, not silently dropped");
        assert_eq!(
            (stray.origin, stray.value.as_str(), stray.secret),
            (VenueOrigin::Misscoped, "<host>", false)
        );
    }
}
