//! **The ONE file service of a user's home** (the research-cloud plan's row 11.5, u30): `Request::HomeFile`'s list,
//! read, write and delete over the connection's [`StudyDirs`], and the ONE path guard every file of a home is reached
//! through ([`checked_read`], [`checked_write`]): `crate::studio_run::StrategyFiles`' read and save of a strategy file
//! (`ReadStrategyFile`, `SaveStrategyFile`) ask the same two. Every refusal leaves nothing read or written:
//!
//! - **the user's own home only**: a path is relative and `/`-separated, its first part one of the home's folders
//!   (`vike_paths::state_path::USER_HOME_DIRS`), every other part one plain name (never empty, `.`, `..`, a root or a
//!   drive); the home is the handshake's user's (`StudyDirs::for_user`), so no path can name another user's;
//! - **no link**: a folder on the way that is a link or no folder, a link at the end, a real path out of the folder;
//! - **the free-space floor and the home's byte budget** (row 3.9): a save asks `StudyDirs::user_write_refusal` first;
//! - **one size limit** (`HOME_FILE_MAX_BYTES`, `too_big`): a save bigger than a read answers is refused;
//! - **the strategy library is read-only** (row 2.1): it is in no home, so nothing here reads or writes it, and a
//!   name in its spelling is refused by the live-save verdict below;
//! - **a file a LIVE mount trades** (`vike_backtesthub_client::strategy_save`): a save or delete under `strategies/`
//!   is judged by the connection BEFORE this module runs, by the verdict `SaveStrategyFile` meets
//!   (`super::backtesthub_server`'s `connection.rs`, `live_save_refusal`, over [`strategy_written`]);
//! - **runs and marks are the server's to write**: a user lists, reads and deletes them (a whole FINISHED run,
//!   `runs/<id>`), never writes one: another reader trusts a saved run as this daemon wrote it. `runs` is no folder:
//!   the home's runs are rows of its runs database (`vike_paths::state_path::RUNS_DB_FILE`, decision 0078's amendment
//!   of 2026-12-15), so `runs` lists the runs, `runs/<id>` lists one run's documents and files, and those are read
//!   through `vike_runs` ([`runs_list`], [`runs_read`]).
//!
//! A strategy file saved here is `StrategyFiles::save_text`'s save (its extension check, its drafts' prune).

use std::path::{Component, Path, PathBuf};

use vike_backtesthub_client::home_files::{
    HOME_FILE_MAX_BYTES, HOME_LIST_MAX, HomeFileAnswer, HomeFileRequest, WireHomeEntry,
};
use vike_backtesthub_client::proto::Response;
use vike_backtesthub_client::refusals::RefusalBacktesthub;
use vike_hub_protocol::refusal::HubRefusal;
use vike_paths::state_path::{
    INDICATORS_SUBDIR, MARKS_SUBDIR, PROJECT_STRATEGIES_DIR, RESEARCH_SUBDIR, RUNS_SUBDIR,
    USER_HOME_DIRS,
};

use crate::backtesthub_server::StudyDirs;

/// Why a READ under a folder is refused ([`checked_read`]); each caller words it.
#[derive(Debug)]
pub(crate) enum ReadRefusal {
    /// The file itself is a link.
    Link,
    /// Its real path is outside the folder's (a linked folder on the way).
    LeadsOut,
    /// It or the folder cannot be resolved.
    Io(std::io::Error),
}

/// **The read half of the one guard**: `path` under `root` is no link and its real path stays under `root`'s; its real
/// path. A missing file is the [`ReadRefusal::Io`] its resolution fails with.
pub(crate) fn checked_read(root: &Path, path: &Path) -> Result<PathBuf, ReadRefusal> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(ReadRefusal::Link);
    }
    let real = path.canonicalize().map_err(ReadRefusal::Io)?;
    if !real.starts_with(root.canonicalize().map_err(ReadRefusal::Io)?) {
        return Err(ReadRefusal::LeadsOut);
    }
    Ok(real)
}

/// Why a WRITE or a delete under a folder is refused ([`checked_write`]); its `Display` is the words a caller puts in
/// its sentence.
#[derive(Debug)]
pub(crate) enum WriteRefusal {
    /// The path is not under the folder.
    Outside,
    /// A folder on the way is a link.
    LinkOnTheWay,
    /// A part of the way is a file, not a folder.
    NotAFolder,
    /// The created folder's real path is outside the folder's.
    LeadsOut,
    /// The file itself is a link.
    Link,
    /// A folder could not be created or resolved.
    Io(std::io::Error),
}

impl std::fmt::Display for WriteRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let why = match self {
            WriteRefusal::Outside => "it is outside the folder",
            WriteRefusal::LinkOnTheWay => "a folder on its path is a link, which could lead out",
            WriteRefusal::NotAFolder => "a part of its path is not a folder",
            WriteRefusal::LeadsOut => "its folder leads out of the folder",
            WriteRefusal::Link => "it is a link, and a link is not written through",
            WriteRefusal::Io(e) => return e.fmt(f),
        };
        f.write_str(why)
    }
}

/// **The write half of the one guard**: every folder between `root` and `path` that exists is a real folder (no link:
/// checked BEFORE any folder is created, since a link could lead the write out), the parent then created and its real
/// path still under `root`'s, and `path` itself no link.
pub(crate) fn checked_write(root: &Path, path: &Path) -> Result<(), WriteRefusal> {
    let parent = no_link_on_the_way(root, path)?;
    std::fs::create_dir_all(parent).map_err(WriteRefusal::Io)?;
    let root = root.canonicalize().map_err(WriteRefusal::Io)?;
    if !parent.canonicalize().map_err(WriteRefusal::Io)?.starts_with(&root) {
        return Err(WriteRefusal::LeadsOut);
    }
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(WriteRefusal::Link);
    }
    Ok(())
}

/// Every folder between `root` and `path` that exists is a real folder, no link; `path`'s parent. Creates nothing.
fn no_link_on_the_way<'a>(root: &'a Path, path: &'a Path) -> Result<&'a Path, WriteRefusal> {
    let parent = path.parent().unwrap_or(root);
    let mut at = root.to_path_buf();
    for part in parent.strip_prefix(root).map_err(|_| WriteRefusal::Outside)? {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => return Err(WriteRefusal::LinkOnTheWay),
            Ok(m) if !m.is_dir() => return Err(WriteRefusal::NotAFolder),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(parent)
}

/// The strategy file a home write or delete names (its path under the user's `strategies/` folder) and its
/// `confirm_live`: what the one live-save verdict judges before the request runs. `None` for a read and for every
/// other folder.
pub(crate) fn strategy_written(operation: &HomeFileRequest) -> Option<(&str, bool)> {
    let (HomeFileRequest::Save { path, confirm_live, .. }
    | HomeFileRequest::Delete { path, confirm_live }) = operation
    else {
        return None;
    };
    Some((path.strip_prefix(PROJECT_STRATEGIES_DIR)?.strip_prefix('/')?, *confirm_live))
}

/// The folder `top` (one of `USER_HOME_DIRS`) is, for this connection: where this daemon itself reads it, so a file
/// written here is the one a run, a study or an indicator load finds.
fn folder_of(study: &StudyDirs, top: &str) -> Option<PathBuf> {
    match top {
        PROJECT_STRATEGIES_DIR => Some(study.strategies.roots.mine.clone()),
        RUNS_SUBDIR => Some(study.runs_root.clone()),
        MARKS_SUBDIR => Some(crate::study_files::marks_root(&study.runs_root)),
        RESEARCH_SUBDIR => study.studies_root.parent().map(Path::to_path_buf),
        // Beside the runs, where `vike_rhai::UserIndicators::load` reads the home's.
        INDICATORS_SUBDIR => {
            study.runs_root.parent().and_then(Path::parent).map(|home| home.join(INDICATORS_SUBDIR))
        }
        _ => None,
    }
}

/// `path` resolved: its home folder's name, that folder, the file under it and the part under the folder (`""` for the
/// folder itself). Refused: a first part that is no folder of the home, any other part that is not one plain name.
fn resolve<'a>(
    study: &StudyDirs,
    path: &'a str,
) -> Result<(&'static str, PathBuf, PathBuf, &'a str), RefusalBacktesthub> {
    let (first, rest) = path.split_once('/').unwrap_or((path, ""));
    let top = USER_HOME_DIRS
        .into_iter()
        .find(|dir| *dir == first)
        .ok_or_else(|| refused(path, "its first part is not one of the home's folders"))?;
    let plain = |part: &str| {
        matches!(Path::new(part).components().collect::<Vec<_>>()[..], [Component::Normal(_)])
    };
    if !rest.is_empty() && !rest.split('/').all(plain) {
        return Err(refused(
            path,
            "each part under the folder is one plain name (no `.`, `..`, empty part or root)",
        ));
    }
    let root =
        folder_of(study, top).ok_or_else(|| refused(path, "this server holds no such folder"))?;
    let file = if rest.is_empty() {
        root.clone()
    } else {
        rest.split('/').fold(root.clone(), |p, part| p.join(part))
    };
    Ok((top, root, file, rest))
}

/// [`resolve`] of a path that names a FILE, never a home folder itself.
fn resolve_file<'a>(
    study: &StudyDirs,
    path: &'a str,
) -> Result<(&'static str, PathBuf, PathBuf, &'a str), RefusalBacktesthub> {
    let resolved = resolve(study, path)?;
    if resolved.3.is_empty() {
        return Err(refused(path, "it names a folder of the home, not a file in it"));
    }
    Ok(resolved)
}

/// **`Request::HomeFile` answered** over the connection's [`StudyDirs`]: the answer, or a declared refusal frame.
pub(crate) fn answer(study: &StudyDirs, operation: HomeFileRequest) -> Response {
    let answered = match operation {
        HomeFileRequest::List { folder } => list(study, folder).map_err(HubRefusal::from),
        HomeFileRequest::Read { path } => read(study, path).map_err(HubRefusal::from),
        HomeFileRequest::Save { path, text, .. } => save(study, path, &text),
        HomeFileRequest::Delete { path, .. } => delete(study, path).map_err(HubRefusal::from),
    };
    answered.map_or_else(Response::Refused, Response::HomeFile)
}

/// `path` refused as no file of the home, `why`.
fn refused(path: &str, why: &str) -> RefusalBacktesthub {
    RefusalBacktesthub::HomePath { path: path.to_string(), why: why.to_string() }
}

/// `path` refused naming the filesystem's `why`.
fn failed(path: &str, why: impl ToString) -> RefusalBacktesthub {
    RefusalBacktesthub::HomeFileFailed { path: path.to_string(), why: why.to_string() }
}

/// The read guard's refusal of `path`, in this verb's words.
fn read_refused(path: &str, refusal: ReadRefusal) -> RefusalBacktesthub {
    match refusal {
        ReadRefusal::Link => refused(path, "it is a link, and a link is not read"),
        ReadRefusal::LeadsOut => refused(path, "it leads out of its folder through a link"),
        ReadRefusal::Io(e) => failed(path, e),
    }
}

/// A folder's entries, sorted, at most [`HOME_LIST_MAX`]; a folder not created yet holds none. A link is not listed.
fn list(study: &StudyDirs, folder: String) -> Result<HomeFileAnswer, RefusalBacktesthub> {
    let (top, root, dir, rest) = resolve(study, &folder)?;
    if top == RUNS_SUBDIR {
        let entries = runs_list(&root, rest).map_err(|why| failed(&folder, why))?;
        return Ok(listed(folder, entries));
    }
    if std::fs::symlink_metadata(&dir).is_err() {
        return Ok(HomeFileAnswer::Listed { folder, entries: Vec::new(), truncated: false });
    }
    let real = checked_read(&root, &dir).map_err(|refusal| read_refused(&folder, refusal))?;
    let mut entries: Vec<WireHomeEntry> = std::fs::read_dir(&real)
        .map_err(|e| failed(&folder, e))?
        .flatten()
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            let bytes = if kind.is_dir() {
                None
            } else if kind.is_file() {
                Some(entry.metadata().ok()?.len())
            } else {
                return None;
            };
            Some(WireHomeEntry { name: entry.file_name().to_string_lossy().into_owned(), bytes })
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(listed(folder, entries))
}

/// `entries` as a listing of `folder`, at most [`HOME_LIST_MAX`].
fn listed(folder: String, mut entries: Vec<WireHomeEntry>) -> HomeFileAnswer {
    let truncated = entries.len() > HOME_LIST_MAX;
    entries.truncate(HOME_LIST_MAX);
    HomeFileAnswer::Listed { folder, entries, truncated }
}

/// The `runs` "folder" of the runs database `runs_db`: `rest` empty lists every FINISHED run as a folder by its id;
/// `rest` a run id lists that run's documents (`vike_runs::held_documents`) and files (`vike_runs::run_files`), each
/// with its size. Anything deeper is no folder.
fn runs_list(runs_db: &Path, rest: &str) -> Result<Vec<WireHomeEntry>, String> {
    if rest.is_empty() {
        let scan = vike_runs::scan_runs_indexed(runs_db);
        let runs =
            scan.runs.iter().map(|run| WireHomeEntry { name: run.run_id.clone(), bytes: None });
        return Ok(runs.collect());
    }
    let dir = vike_runs::finished_run_dir(runs_db, rest).map_err(|e| e.to_string())?;
    let held = vike_runs::held_documents(&dir);
    let documents = vike_runs::RUN_DOCUMENTS
        .iter()
        .filter(|file| held & vike_runs::run_document_bit(file) != 0)
        .map(|file| (file.to_string(), vike_runs::read_document(&dir, file)));
    let files = vike_runs::run_files(&dir).map_err(|e| e.to_string())?.unwrap_or_default();
    let files = files
        .into_iter()
        .filter(|name| !vike_runs::RUN_DOCUMENTS.contains(&name.as_str()))
        .map(|name| {
            let bytes = vike_runs::read_run_file(&dir, &name);
            (name, bytes)
        });
    Ok(documents
        .chain(files)
        .map(|(name, bytes)| WireHomeEntry { name, bytes: bytes.ok().map(|b| b.len() as u64) })
        .collect())
}

/// One document or file of a FINISHED run, `rest` being `<run id>/<name>`: a run document (`vike_runs::read_document`)
/// or a file the run keeps (`vike_runs::read_run_file`, what its script wrote, a study's artifact).
fn runs_read(runs_db: &Path, rest: &str) -> Result<Vec<u8>, String> {
    let Some((run_id, name)) = rest.split_once('/').filter(|(_, name)| !name.contains('/')) else {
        return Err(no_run_file(rest));
    };
    let dir = vike_runs::finished_run_dir(runs_db, run_id).map_err(|e| e.to_string())?;
    let read = if vike_runs::RUN_DOCUMENTS.contains(&name) {
        vike_runs::read_document(&dir, name)
    } else {
        vike_runs::read_run_file(&dir, name)
    };
    read.map_err(|e| e.to_string())
}

/// A `runs/` path that names no run's document, in words.
fn no_run_file(rest: &str) -> String {
    format!("runs/{rest} is no document of a run: a run's documents are runs/<id>/<name>")
}

/// One file's text, at most [`HOME_FILE_MAX_BYTES`].
fn read(study: &StudyDirs, path: String) -> Result<HomeFileAnswer, RefusalBacktesthub> {
    let (top, root, file, rest) = resolve_file(study, &path)?;
    if top == RUNS_SUBDIR {
        let bytes = runs_read(&root, rest).map_err(|why| failed(&path, why))?;
        too_big(&path, bytes.len() as u64)?;
        let text = String::from_utf8(bytes).map_err(|e| failed(&path, e))?;
        return Ok(HomeFileAnswer::Text { path, text });
    }
    let real = checked_read(&root, &file).map_err(|refusal| read_refused(&path, refusal))?;
    let meta = std::fs::metadata(&real).map_err(|e| failed(&path, e))?;
    if !meta.is_file() {
        return Err(failed(&path, "not a file (a folder is listed, never read)"));
    }
    too_big(&path, meta.len())?;
    let text = std::fs::read_to_string(&real).map_err(|e| failed(&path, e))?;
    Ok(HomeFileAnswer::Text { path, text })
}

/// The ONE size limit of a home file, for a read and a save alike: a save never writes what a read refuses.
fn too_big(path: &str, bytes: u64) -> Result<(), RefusalBacktesthub> {
    if bytes > HOME_FILE_MAX_BYTES {
        return Err(RefusalBacktesthub::HomeFileTooBig {
            path: path.to_string(),
            bytes,
            max: HOME_FILE_MAX_BYTES,
        });
    }
    Ok(())
}

/// Write one file whole and atomically, past the one guard every user write asks (row 3.9, its refusal its own frame).
/// A strategy file is `StrategyFiles::save_text`'s save.
fn save(study: &StudyDirs, path: String, text: &str) -> Result<HomeFileAnswer, HubRefusal> {
    let (top, root, file, rest) = resolve_file(study, &path)?;
    if matches!(top, RUNS_SUBDIR | MARKS_SUBDIR) {
        return Err(RefusalBacktesthub::HomeWrittenByTheServer { path }.into());
    }
    too_big(&path, text.len() as u64)?;
    if let Some(refusal) = study.user_write_refusal(&root, text.len() as u64) {
        return Err(refusal.into());
    }
    let sha256 = if top == PROJECT_STRATEGIES_DIR {
        study.strategies.save_text(rest, text).map_err(|why| failed(&path, why))?.0
    } else {
        checked_write(&root, &file).map_err(|why| failed(&path, why))?;
        vike_utility::atomic_file::write_atomic(&file, text.as_bytes())
            .map_err(|e| failed(&path, e))?;
        vike_hub_protocol::hash::sha256_hex(text.as_bytes())
    };
    Ok(HomeFileAnswer::Saved { path, sha256 })
}

/// Remove one file (no link, none on the way), or one FINISHED saved run whole, `runs/<id>` (a run still running has no
/// manifest yet and is refused, as `vike_runs::remove_run` refuses it). A run's own document or file is never removed
/// alone: the run goes whole.
fn delete(study: &StudyDirs, path: String) -> Result<HomeFileAnswer, RefusalBacktesthub> {
    let (top, root, file, rest) = resolve_file(study, &path)?;
    if top == RUNS_SUBDIR {
        if rest.contains('/') {
            return Err(failed(
                &path,
                "a run's document is removed with its run: delete runs/<id>",
            ));
        }
        vike_runs::remove_run(&root, rest).map_err(|why| failed(&path, why))?;
        return Ok(HomeFileAnswer::Deleted { path });
    }
    no_link_on_the_way(&root, &file).map_err(|why| failed(&path, why))?;
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            let why = "not a file (a link or a folder): delete a folder's files, or a saved run as runs/<id>";
            return Err(failed(&path, why));
        }
        Err(e) => return Err(failed(&path, e)),
    }
    std::fs::remove_file(&file).map_err(|e| failed(&path, e))?;
    Ok(HomeFileAnswer::Deleted { path })
}

#[cfg(test)]
#[path = "home_files_tests.rs"]
mod home_files_tests;
