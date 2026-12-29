//! **The book of a snapshot the boot restore refused for its tier, saved where an operator can find it**
//! (`crates/vike-core/src/runtime/cold/boot_restore.rs`'s `refuse_other_tier`, decision 0127's tier rule).
//!
//! The core only calls [`save_refused_book`]; the file's writing lives here, below it. In vike-core the file's `json!`
//! under the order table moved how that crate compiles the fold although it never runs there (F0 `core 1000000`,
//! `crates/vike-core/CLAUDE.md`'s rule on codegen units), so the cold code is out of vike-core's codegen units.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vike_execution::EngineSnapshot;
use vike_model::AccountTier;
use vike_model::orders::client_id::OrderSessionsRender;

/// The subdirectory of the state directory a refused book is saved in.
const REFUSED_BOOKS_DIR: &str = "refused-books";

/// **Save the book of a refused snapshot where an operator can find it**:
/// `<state_dir>/refused-books/<route key>-<snap seq>.json` (every character of the key outside
/// `[A-Za-z0-9._-]` becomes `_`, so `binance#PERP` is `binance_PERP`; `noseq` when the restore named
/// no `Snapshot`). It holds the positions (size and average price), the resting orders with their ids
/// and the money of the journaled engine, so a book that is refused and then replaced as the restore
/// base (the engine of the new tier writes its own `Snapshot`) can still be recovered by hand.
///
/// `state_dir` is the core's `CoreConfig::state_dir` (`None`: nothing is saved, the note says so) and
/// `snap_sequence` its `CoreConfig::restored_snap_sequence`; `sessions` is the table the journal was read under.
///
/// Written ONCE per refusal and never removed by code: an existing file is left as it is, which is
/// also what makes a boot that repeats the refusal harmless. A failure is returned as text for the
/// note, never a refused start. The state directory is the daemon's own writable tree, not the
/// settings database or a credential store.
pub fn save_refused_book(
    state_dir: Option<&Path>,
    snap_sequence: Option<u64>,
    key: &str,
    snap: &EngineSnapshot,
    snap_tier: AccountTier,
    engine_tier: AccountTier,
    sessions: &Arc<dyn OrderSessionsRender>,
) -> Result<PathBuf, String> {
    let Some(root) = state_dir else {
        return Err("no state directory is configured".to_string());
    };
    let dir = root.join(REFUSED_BOOKS_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let safe: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    let seq = snap_sequence.map_or_else(|| "noseq".to_string(), |s| s.to_string());
    let path = dir.join(format!("{safe}-{seq}.json"));
    let body = refused_book_json(snap_sequence, key, snap, snap_tier, engine_tier, sessions);
    let text = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            file.write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        // An earlier refusal of this very snapshot saved it already: keep that file.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    Ok(path)
}

/// The JSON of the file [`save_refused_book`] writes, built under `sessions`: a resting order's keys render as their
/// text only under the table the journal was read under, which the engine's registry shares, and outside it `json!`
/// panics the boot. Its own plain function, as it was in vike-core, where the same `json!` inline in the scope's
/// closure moved how that crate compiled the fold (F0 `core 1000000`: +208k instructions against this form).
#[inline(never)]
fn refused_book_json(
    snap_sequence: Option<u64>,
    key: &str,
    snap: &EngineSnapshot,
    snap_tier: AccountTier,
    engine_tier: AccountTier,
    sessions: &Arc<dyn OrderSessionsRender>,
) -> serde_json::Value {
    let resting: Vec<_> = snap.registry.iter().filter(|(_, o)| o.status.is_live()).collect();
    vike_model::orders::client_id::with_order_table_render(sessions, || {
        serde_json::json!({
            "what": "the journaled book of another tier, refused by the boot restore: nothing of it \
                     was restored into the running engine",
            "route_key": key,
            "journaled_tier": snap_tier.as_str(),
            "engine_tier": engine_tier.as_str(),
            "journal_snap_seq": snap_sequence,
            "venue": snap.venue,
            "symbol": snap.symbol,
            "extra_symbols": snap.extra_symbols,
            "trading_state": snap.trading_state,
            "snapshot_now_ms": snap.now_ms,
            "positions": snap.account.positions,
            "resting_orders": resting,
            "balance": snap.account.balance,
            "realized_pnl": snap.account.realized_pnl,
            "commissions_paid": snap.account.commissions_paid,
        })
    })
}
