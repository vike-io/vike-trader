//! What the panel may SAY: the row classifiers, the table filter and the digest.

use vike_config::Origin;
use vike_tradehub_client::wire::SettingsShowRowWire;

use super::{BackendSettingsState, PREDATES_SETTINGS_SHOW};

#[cfg(doc)]
use super::{
    editor::settings_edit_panel, section::backend_settings_section, should_fetch_settings,
};

// ---------------------------------------------------------------------------------------------
// What the panel may SAY — the derivations, each one a fold over rows that are already on screen
// ---------------------------------------------------------------------------------------------

/// Is this row SET — i.e. does some layer name it, rather than it standing at its compiled-in
/// default? Measured exactly the way `vike_config::describe` measures it: by key
/// PRESENCE in a parsed layer. ⚠ A row whose value equals the code default still reports
/// its layer, and this must not "improve" on that by diffing against a default — the wire does not
/// carry the default (`SettingsShowRow::default` is one of the seven fields it drops), so the panel could
/// not do it even if it should.
///
/// The ONE place the panel turns the wire's origin text into [`Origin`], through its one parser
/// ([`Origin::from_kind`]); the table's filter, its ORIGIN cell's shade, the badge and the findings all
/// decide through here. A word this build does not know (an older node's file name) is still a
/// layer that set the row.
#[must_use]
pub(crate) fn row_is_set(row: &SettingsShowRowWire) -> bool {
    Origin::from_kind(&row.origin) != Some(Origin::Default)
}

/// Is this row read by NOTHING? The CLI's own READ cell, verbatim: `"NO"` is the one value that
/// means nothing in the workspace reads this key.
///
/// ⚠ **`read_by` is a fact about the WORKSPACE, not about the node being looked at.** It answers
/// "which binary reads this key", not "does THIS daemon read it" — `config.node_addr` and
/// `config.backtest_addr` are, by `crates/vike-tradehub/src/hot_reload.rs`'s own comments, keys
/// this daemon never reads, and they still arrive with a non-`NO` cell. The panel therefore
/// renders the column under the CLI's own heading and says what it means, rather than rewording
/// it into "in force here".
#[must_use]
pub(crate) fn row_read_by_nothing(row: &SettingsShowRowWire) -> bool {
    row.read_by == "NO"
}

/// The amber finding: a row that is SET and read by NOTHING — a configured key that is a
/// misconfiguration rather than a setting in force. The CLI prints a paragraph per such key under
/// its table; this panel has room for a marker and a count.
///
/// ⚠ **The CLI's paragraph carries a VERDICT this panel cannot have.**
/// `vike_config::Reader::verdict()` says why a key is read by nothing — and
/// `unread_verdict`/`why_unread` are two more of the seven `SettingsShowRow` fields [`SettingsShowRowWire`] drops. So the panel names the finding
/// and points at `vike-trader config show` on the node's own box for the reason, rather than
/// inventing one. Reproducing "READ: NO" with no verdict beside it is the exact state that
/// correction removed.
#[must_use]
pub(crate) fn row_is_finding(row: &SettingsShowRowWire) -> bool {
    row_is_set(row) && row_read_by_nothing(row)
}

/// Where the CLI's reason for a `READ: NO` row actually lives — the panel points here instead of
/// guessing, because the wire drops `unread_verdict` and `why_unread`.
pub(crate) const UNREAD_VERDICT_POINTER: &str = "`vike-trader config show` on the node's own box prints the reason a key is read by nothing — the \
     wire row does not carry it";

/// The settings DATABASE a write lands one row of, spelled out: `<settings dir>/rows/settings.db`,
/// joined from `vike_secrets::ROWS_DIR` and `vike_secrets::SETTINGS_DB_FILE` (the split store's rows: the server
/// start splits a store before any daemon runs, and `secrets init` creates one split). `None` when the node reported no settings directory — which
/// is the same condition the write half refuses with *"this node resolved no settings directory at
/// boot"*, so the panel can say so before the click rather than after it.
///
/// ⚠ It joined the row's FILE name (`<settings dir>/config.toml`) until 0086 was applied to this
/// screen. Nothing reads or writes a settings file, so that target told the operator the save would
/// land somewhere it never does.
#[must_use]
pub(crate) fn write_target(settings_dir: Option<&str>) -> Option<String> {
    let dir = settings_dir?;
    let sep = if dir.contains('\\') && !dir.contains('/') { '\\' } else { '/' };
    Some(format!(
        "{}{sep}{}{sep}{}",
        dir.trim_end_matches(['/', '\\']),
        vike_secrets::ROWS_DIR,
        vike_secrets::SETTINGS_DB_FILE
    ))
}

/// The settings table's row filter — the `set · N` / `all · N` segmented control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendSettingsFilter {
    /// Only rows some layer names — `row_is_set`.
    #[default]
    Set,
    /// Every typed key the node answered with.
    All,
}

/// What the Backend segment's badge and the status line may say — and, for every state in which
/// the node has not answered, WHY there is no number instead of a plausible one.
///
/// ⚠ **Five states, not three.** [`BackendSettingsState`] has `Unsupported` and `Error` beside
/// the three obvious ones and both are reachable on day one (an older node; a device the node
/// does not admit, or none; a node started with no settings source; a `policy` row that stopped loading
/// after an edit — reachable from this panel's OWN write if a hand edit lands between). A digest
/// that modelled three would render a permissions failure as "loading…" forever.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendSettingsDigest {
    /// No backend is connected — there is nothing to ask and no number to give.
    NoBackend,
    /// A backend is connected and **nothing has asked it yet** — [`BackendSettingsState::Idle`].
    ///
    /// ⚠ **This used to be folded into [`Self::Loading`] and that was a lie with a defect behind
    /// it.** The auto-fetch lived inside [`backend_settings_section`], which the two-tab redesign
    /// made conditional on the Backend tab being DRAWN, while the digest is rendered on BOTH tabs
    /// by design — so on the default (Credentials) tab the state stayed `Idle` for ever and the
    /// status line said `reading…` about a fetch nothing had requested. The fetch is now driven by
    /// the TOOL rather than by one tab (see [`should_fetch_settings`]'s doc), and this variant is
    /// the belt: `not read yet` and `reading` are different sentences, so a future re-hiding of
    /// the driver shows up as a digest that stops advancing rather than as a plausible one.
    NotFetched,
    /// A fetch is in flight — [`BackendSettingsState::Pending`].
    Loading,
    /// The node does not advertise `settings-show`.
    Unsupported,
    /// The fetch faulted; the text is the fault verbatim.
    Error(String),
    /// The node answered. Every field below is a fold over the rows it sent.
    Counts {
        /// Rows the node answered with — every typed settings key, unfiltered (`Request::
        /// SettingsShow` is a unit variant: no filter, no page, no cursor).
        keys: usize,
        /// Rows some layer names (`row_is_set`).
        set: usize,
        /// Rows that are SET and read by nothing (`row_is_finding`).
        findings: usize,
        /// The first finding's key, for the amber line — naming one is more use than a count
        /// alone, and the table's filter is how the rest are found.
        first_finding: Option<String>,
        /// The settings directory the node resolved at boot, as it rendered it. `None` ⇒ the node
        /// runs on compiled-in defaults (no project above its working directory).
        settings_dir: Option<String>,
    },
}

impl BackendSettingsDigest {
    /// Fold the render state (plus whether a backend is connected at all) into the digest.
    #[must_use]
    pub fn of(has_backend: bool, state: &BackendSettingsState) -> Self {
        if !has_backend {
            return BackendSettingsDigest::NoBackend;
        }
        match state {
            BackendSettingsState::Idle => BackendSettingsDigest::NotFetched,
            BackendSettingsState::Pending => BackendSettingsDigest::Loading,
            BackendSettingsState::Unsupported => BackendSettingsDigest::Unsupported,
            BackendSettingsState::Error(e) => BackendSettingsDigest::Error(e.clone()),
            BackendSettingsState::Loaded(show) => {
                let set = show.rows.iter().filter(|r| row_is_set(r)).count();
                let findings: Vec<&SettingsShowRowWire> =
                    show.rows.iter().filter(|r| row_is_finding(r)).collect();
                BackendSettingsDigest::Counts {
                    keys: show.rows.len(),
                    set,
                    findings: findings.len(),
                    first_finding: findings.first().map(|r| r.key.clone()),
                    settings_dir: show.settings_dir.clone(),
                }
            }
        }
    }

    /// The number beside the `Backend` segment's label — `None` in every state where the node has
    /// not answered, so the segment renders no number rather than a plausible one.
    #[cfg(test)]
    #[must_use]
    pub fn badge_count(&self) -> Option<usize> {
        match self {
            BackendSettingsDigest::Counts { set, .. } => Some(*set),
            _ => None,
        }
    }

    /// Whether the segment carries the amber dot: at least one SET row read by nothing.
    #[cfg(test)]
    #[must_use]
    pub fn has_finding(&self) -> bool {
        matches!(self, BackendSettingsDigest::Counts { findings, .. } if *findings > 0)
    }

    /// The one-line digest the status bar renders when the Backend tab is the INACTIVE one.
    ///
    /// ⚠ Every branch that is not `Counts` says what is not known and why — never a zero, never
    /// an ellipsis that outlives the fault.
    ///
    /// The line is TEXT and carries no warning glyph: an icon cannot live inside a string (it
    /// would draw in a text family — `vike_ui_theme::icons`' module doc). A renderer leads the
    /// line with `icons::WARNING` when `has_finding` is true.
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            BackendSettingsDigest::NoBackend => {
                "Backend settings  no backend connected — nothing to read".to_string()
            }
            BackendSettingsDigest::NotFetched => "Backend settings  not read yet".to_string(),
            BackendSettingsDigest::Loading => "Backend settings  reading…".to_string(),
            BackendSettingsDigest::Unsupported => {
                format!("Backend settings  {PREDATES_SETTINGS_SHOW}")
            }
            BackendSettingsDigest::Error(e) => format!("Backend settings  unavailable — {e}"),
            BackendSettingsDigest::Counts { keys, set, findings, first_finding, .. } => {
                let mut s = format!("Backend settings  {keys} keys · {set} set");
                if *findings > 0 {
                    match first_finding {
                        Some(k) if *findings == 1 => {
                            s.push_str(&format!(" · 1 read by nothing: {k}"));
                        }
                        Some(k) => {
                            s.push_str(&format!(" · {findings} read by nothing, incl. {k}"));
                        }
                        None => s.push_str(&format!(" · {findings} read by nothing")),
                    }
                }
                s
            }
        }
    }
}
