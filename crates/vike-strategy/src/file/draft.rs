//! **A Studio DRAFT**: an unsaved `.rhai` editor buffer written as a strategy FILE, so it runs the way every file runs,
//! through a profile (the research-cloud plan's row 5.4, the owner's "yes" of 2026-12-09: one run request, the
//! profile). The Studio saves the draft (`Request::SaveStrategyFile`), then names it in the run's `[strategy] file`.
//!
//! # The rule
//!
//! * **Where:** `drafts/<16 hex>.rhai` under the strategies folder ([`DRAFTS_FOLDER`]), the hex the first sixteen of the
//!   draft TEXT's sha256 (lowercase, [`super::scan`]'s spelling). Content-addressed: the same buffer at the same keys
//!   is the same file, saved again as the same bytes, and a name only that text can hold never takes another file's
//!   place. The folder is the Studio's: nothing else is saved there.
//! * **What:** the buffer with a header IN FRONT of it (the header is the FIRST fenced `toml` block of the leading
//!   comment lines, `super`'s format): the buffer's own header table when it has one (checked first, so a buffer whose
//!   header the file would be refused for is refused here in the same words), with `[strategy] runs_on = "backtest"`
//!   written over whatever it said, and every key the run hands the file declared `type = "number"` (a Rhai
//!   `param()`'s kind) where that header does not declare it already. A cost key is never declared: every file has
//!   them. The trade size is declared as the `size` param, `type = "size"` (the one type that key takes), whether the
//!   run hands it `size` or a grid axis of it (`size.order_units`): the name the backtest judges a size axis by and
//!   writes its point into. The buffer itself follows unchanged; its own header block is a comment no parser reads
//!   any more.
//! * **Never live:** `runs_on = "backtest"` is the header word the trading node refuses to mount, on paper and live
//!   (`crates/vike-tradehub/src/config/mount.rs`'s `runs_here`), so a draft runs in a backtest and nowhere else.
//! * **Never listed:** the folder scan skips the strategies folder's own `drafts/` ([`super::scan::scan`]), so a draft is
//!   in no list a person reads (the Studio's files, MCP's, `vike-trader`'s); a run names it by path.
//! * **How many:** each save of a draft prunes the folder ([`prune_drafts`]): the newest [`DRAFTS_KEPT`] stay, and an
//!   older one goes only once it is [`DRAFT_KEPT_FOR`] old. A run reads its draft when it starts and no hub can say which
//!   drafts its running jobs named, so that age is the longest a job may run; the Studio saves a draft again before
//!   every run, so a pruned draft is written back the next time its buffer runs.

use std::path::Path;
use std::time::Duration;

use super::scan::{StrategyFileLanguage, sha256_hex};
use super::{ParamType, StrategyFileHeader};

/// The folder of the strategies folder a Studio's drafts are saved in, `/`-separated as every path a file is named by.
pub const DRAFTS_FOLDER: &str = "drafts";

/// How many hex digits of the draft text's sha256 name it: 64 bits, so two different buffers sharing a name is
/// never a case to plan for.
const NAME_HEX: usize = 16;

/// How many drafts a strategies folder keeps after a save, newest first by modification time (a save rewrites the
/// file, so a draft run again is new again).
pub const DRAFTS_KEPT: usize = 20;

/// The age below which a draft past [`DRAFTS_KEPT`] is still kept: the longest a job may run (the research-cloud plan's
/// row 4.3 deadline, 12 h), since a running job may still read the draft it named.
pub const DRAFT_KEPT_FOR: Duration = Duration::from_secs(12 * 60 * 60);

/// A draft: the path it is saved at under the strategies folder, and its whole text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyFileDraft {
    /// `drafts/<16 hex>.rhai`, the path a profile's `[strategy] file` names it by.
    pub file: String,
    /// The header, then the buffer.
    pub text: String,
}

/// **The draft of the Rhai buffer `source`** for a run that hands the file `keys` (its params' and its grid's, cost
/// keys among them or not): the module doc's rule. `Err` is the reason the buffer's own header is refused, in the
/// parser's words, or a header the draft could not write.
pub fn draft_of(source: &str, keys: &[&str]) -> Result<StrategyFileDraft, String> {
    let rhai = StrategyFileLanguage::Rhai;
    let mut header: toml::Table = match super::header::extract(source) {
        Err(why) if why == super::header::NO_HEADER => toml::Table::new(),
        Err(why) => return Err(why),
        Ok(block) => {
            StrategyFileHeader::parse_file(source, rhai)?;
            block.parse().map_err(|e: toml::de::Error| e.to_string())?
        }
    };
    let table = |value: Option<toml::Value>| match value {
        Some(toml::Value::Table(table)) => table,
        _ => toml::Table::new(),
    };
    let mut strategy = table(header.remove("strategy"));
    strategy.insert("runs_on".to_string(), "backtest".into());
    let mut params = table(header.remove("params"));
    // A grid's axis of a cost param's entry (`commission.percent`) is that cost param's, and an axis of the trade size
    // (`size.order_units`, `vike_model::TRADE_SIZE_AXIS_PREFIX`) is the `size` param's, whose one type is `size`.
    for key in keys {
        let param = key.split('.').next().unwrap_or_default();
        if vike_model::is_cost_key(param) {
            continue;
        }
        let (name, kind) =
            if param == "size" { (param, ParamType::Size) } else { (*key, ParamType::Number) };
        params.entry(name.to_string()).or_insert_with(|| {
            toml::Value::Table(toml::Table::from_iter([("type".to_string(), kind.word().into())]))
        });
    }
    // `[strategy]` first, as the format writes it, then the declarations, then any other table (`[run]`).
    let mut block = String::new();
    for (name, part) in [("strategy", strategy), ("params", params)] {
        let one = toml::Table::from_iter([(name.to_string(), toml::Value::Table(part))]);
        block.push_str(&toml::to_string(&one).map_err(|e| e.to_string())?);
    }
    block.push_str(&toml::to_string(&header).map_err(|e| e.to_string())?);
    let mut text = String::from(
        "// A Studio draft: the editor buffer below as it was run. A backtest only (`runs_on`).\n// ```toml\n",
    );
    for line in block.lines() {
        text.push_str(if line.is_empty() { "//" } else { "// " });
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("// ```\n");
    text.push_str(source);
    StrategyFileHeader::parse_file(&text, rhai)?;
    let file = format!("{DRAFTS_FOLDER}/{}.rhai", &sha256_hex(text.as_bytes())[..NAME_HEX]);
    Ok(StrategyFileDraft { file, text })
}

/// Whether `name` is a draft's FILE name, `<16 lowercase hex>.rhai`: the only files [`prune_drafts`] removes.
fn is_draft_name(name: &str) -> bool {
    name.strip_suffix(".rhai").is_some_and(|hex| {
        hex.len() == NAME_HEX && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// **Prune the `drafts/` folder of `strategies` after the draft `saved` (`drafts/<16 hex>.rhai`) was written there**:
/// the module doc's "How many". Only a draft-named regular file directly in that folder is ever removed (a link, a
/// folder or any other name is left alone), and "now" is the saved draft's own modification time, so this library
/// reads no clock. Answers the paths removed, under the strategies folder; nothing when `saved` is not a draft. `Err`
/// is the folder or a file that could not be read or removed: what is left is pruned by a later save.
pub fn prune_drafts(strategies: &Path, saved: &str) -> std::io::Result<Vec<String>> {
    let Some(name) = saved.strip_prefix(DRAFTS_FOLDER).and_then(|rest| rest.strip_prefix('/'))
    else {
        return Ok(Vec::new());
    };
    if !is_draft_name(name) {
        return Ok(Vec::new());
    }
    let folder = strategies.join(DRAFTS_FOLDER);
    let now = std::fs::metadata(folder.join(name))?.modified()?;
    let mut drafts = Vec::new();
    for entry in std::fs::read_dir(&folder)? {
        let entry = entry?;
        let Some(name) =
            entry.file_name().to_str().filter(|n| is_draft_name(n)).map(str::to_string)
        else {
            continue;
        };
        // `DirEntry::file_type` and `metadata` do not follow a link, so a link is never a draft here.
        if entry.file_type()?.is_file() {
            drafts.push((entry.metadata()?.modified()?, name));
        }
    }
    // Newest first; a tie by name, so one folder always prunes the same way.
    drafts.sort_by(|a, b| b.cmp(a));
    let mut removed = Vec::new();
    for (modified, name) in drafts.into_iter().skip(DRAFTS_KEPT) {
        if now.duration_since(modified).is_ok_and(|age| age >= DRAFT_KEPT_FOR) {
            match std::fs::remove_file(folder.join(&name)) {
                Ok(()) => removed.push(format!("{DRAFTS_FOLDER}/{name}")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(removed)
}
