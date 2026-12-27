//! The strategy LIBRARY beside a user's own files, and the archive of the library COPIES the retired seed left.
//!
//! A release carries its strategy files as one asset, unpacked whole to `<project>/vendor/vike-strategies/`
//! (read-only, replaced by every release): the LIBRARY. Nothing copies it into a project any more (decision
//! 0281's amendment of 2026-12-10): a backtest reads a library file in place when the user's own folder
//! (`<project>/users/<id>/strategies`) has none by that name (`crate::file::scan::StrategyRoots`), and a mount
//! trades only a file of the user's own folder.
//!
//! [`differs_from_shipped`] is the lister's `edited` mark: a user's file whose library twin exists and holds
//! other bytes. It is information only; nothing acts on it.
//!
//! Until 2026-12-10 a seed copied every library file into the strategies folder, so a box holds hundreds of
//! copies nobody wrote, each hiding the library's newer version of itself. [`library_copies`] names them (a
//! file byte-identical to its library twin, or to the twin in `vendor/vike-strategies-seeded`, the seed's record
//! of what it copied), and [`archive`] MOVES the ones its caller chose into an archive folder with a
//! [`ARCHIVE_MANIFEST`], deleting nothing. `vike-trader strategy archive-library-copies` is the one caller: the
//! server's move into the user's home runs it (`deploy/docker/vikectl`'s `match_layout`), skipping every
//! file a mount names; an own install runs it by hand.
//!
//! **The library is read-only; a mount trades the user's own copy** (the owner, 2026-12-10). A mount names a
//! file of the user's folder, never one under the library, and [`copy_library_file`] is the ONE way a library
//! file becomes the user's: copied in under the same relative name, never over a file already there.
//! [`library_relative`] reads the library spelling (`vendor/vike-strategies/<file>`) a person may name.
//!
//! This module and the strategy-file scan are the crate's only filesystem I/O; the strategies themselves stay
//! pure.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The list [`archive`] writes into its archive folder BEFORE it moves anything: one moved path per line,
/// relative to the strategies folder, `/`-separated.
pub const ARCHIVE_MANIFEST: &str = "MANIFEST";

/// The relative name a LIBRARY spelling names: the shipped tree's folder
/// (`vike_paths::state_path::SHIPPED_STRATEGIES_DIR`, under the project), a `/`, then the file, names that file
/// (`trend/x.rs`); any other name is `None`.
pub fn library_relative(file: &str) -> Option<&str> {
    file.strip_prefix(vike_paths::state_path::SHIPPED_STRATEGIES_DIR)?
        .strip_prefix('/')
        .filter(|rest| !rest.is_empty())
}

/// What [`copy_library_file`] did with a library file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryCopy {
    /// Absent from the user's folder: copied in (or, under a dry run, would be).
    Copied,
    /// The user's folder already holds these very bytes: nothing written.
    AlreadyThere,
}

/// Why [`copy_library_file`] copied nothing, each a path it names; `Display` is the sentence a person reads.
#[derive(Debug)]
pub enum LibraryCopyRefusal {
    /// The library holds no plain file of that name.
    NotInLibrary { file: PathBuf, library: PathBuf },
    /// The user's folder already holds a DIFFERENT file of that name: it is theirs, never overwritten.
    Differs { file: PathBuf, strategies: PathBuf },
    /// The user's folder holds something that is not a plain file there (a folder, a link).
    NotAFile { path: PathBuf },
    /// The filesystem refused a read or the copy.
    Io(io::Error),
}

impl std::fmt::Display for LibraryCopyRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LibraryCopyRefusal::NotInLibrary { file, library } => write!(
                f,
                "{} is not a file of the strategy library ({})",
                file.display(),
                library.display()
            ),
            LibraryCopyRefusal::Differs { file, strategies } => write!(
                f,
                "{} already holds a DIFFERENT {}: it is yours and is never overwritten. Name it as it is, \
                 or move it aside and copy the library's again",
                strategies.display(),
                file.display()
            ),
            LibraryCopyRefusal::NotAFile { path } => {
                write!(f, "{} is not a plain file, so nothing is copied", path.display())
            }
            LibraryCopyRefusal::Io(e) => write!(f, "{e}"),
        }
    }
}

/// **Make the library file `relative` the user's own** (the owner, 2026-12-10: a mount trades only the
/// user's copy; the library is read-only): copy `shipped/<relative>` to `strategies/<relative>` with
/// `create_new`. A file already there with the same bytes is [`LibraryCopy::AlreadyThere`]; one with OTHER
/// bytes is refused and never overwritten: it is the user's. `dry_run` writes nothing.
///
/// # Errors
/// [`LibraryCopyRefusal`]: no such library file, a different file already in the user's folder, a path that is not
/// a plain file there, or the I/O error naming its path.
pub fn copy_library_file(
    shipped: &Path,
    strategies: &Path,
    relative: &Path,
    dry_run: bool,
) -> Result<LibraryCopy, LibraryCopyRefusal> {
    let new = match on_disk(&shipped.join(relative)).map_err(LibraryCopyRefusal::Io)? {
        OnDisk::File(bytes) => bytes,
        OnDisk::Absent | OnDisk::Other => {
            let (file, library) = (relative.to_path_buf(), shipped.to_path_buf());
            return Err(LibraryCopyRefusal::NotInLibrary { file, library });
        }
    };
    let dest = strategies.join(relative);
    match on_disk(&dest).map_err(LibraryCopyRefusal::Io)? {
        OnDisk::File(mine) if mine == new => Ok(LibraryCopy::AlreadyThere),
        OnDisk::File(_) => Err(LibraryCopyRefusal::Differs {
            file: relative.to_path_buf(),
            strategies: strategies.to_path_buf(),
        }),
        OnDisk::Other => Err(LibraryCopyRefusal::NotAFile { path: dest }),
        OnDisk::Absent if dry_run => Ok(LibraryCopy::Copied),
        OnDisk::Absent => match create(&dest, &new).map_err(LibraryCopyRefusal::Io)? {
            true => Ok(LibraryCopy::Copied),
            // Something appeared there first: judge it as above.
            false => copy_library_file(shipped, strategies, relative, dry_run),
        },
    }
}

/// The lister's `edited` mark: `relative` (a path under `strategies`) has a library twin under `shipped` and
/// its bytes differ. A file with no twin, or one either side of which cannot be read, is not marked: the mark
/// is information, never a judgement.
pub fn differs_from_shipped(shipped: &Path, strategies: &Path, relative: &Path) -> bool {
    match (std::fs::read(shipped.join(relative)), std::fs::read(strategies.join(relative))) {
        (Ok(twin), Ok(mine)) => twin != mine,
        _ => false,
    }
}

/// The library copies in the user's folder `strategies`, as paths relative to it, sorted: every plain file
/// byte-identical to its twin under one of `libraries` (the library, the seed's record). An edited file, one
/// no library holds, a link and anything under a name starting with `.` are never named; an absent folder
/// names nothing.
pub fn library_copies(libraries: &[&Path], strategies: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if strategies.is_dir() {
        walk(strategies, Path::new(""), &mut files)?;
    }
    let mut out = Vec::new();
    for relative in files {
        let mine = std::fs::read(strategies.join(&relative)).map_err(with_path(&relative))?;
        let mut copy = false;
        for library in libraries {
            let twin = library.join(&relative);
            match std::fs::read(&twin) {
                Ok(bytes) if bytes == mine => copy = true,
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Err(e) => return Err(with_path(&twin)(e)),
            }
        }
        if copy {
            out.push(relative);
        }
    }
    out.sort();
    Ok(out)
}

/// MOVE each of `files` (paths relative to `strategies`) to the same relative path under `archive`, by a
/// rename: nothing is copied and nothing deleted. [`ARCHIVE_MANIFEST`] is written first, so a stop half way
/// leaves the list of every file that may have moved. Refused before anything is written when a name climbs
/// out (`..`, absolute) or a destination exists (an archive is never written over, its manifest included).
/// Stops at the first rename that fails and says which; what moved before it stays moved.
pub fn archive(strategies: &Path, archive: &Path, files: &[PathBuf]) -> io::Result<()> {
    if archive.join(ARCHIVE_MANIFEST).exists() {
        return Err(taken(&archive.join(ARCHIVE_MANIFEST)));
    }
    for relative in files {
        let inside = relative.components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if !inside {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a path inside the strategies folder", relative.display()),
            ));
        }
        if archive.join(relative).exists() || relative == Path::new(ARCHIVE_MANIFEST) {
            return Err(taken(&archive.join(relative)));
        }
    }
    std::fs::create_dir_all(archive).map_err(with_path(archive))?;
    let list: String = files
        .iter()
        .map(|p| {
            let line: Vec<_> = p.components().map(|c| c.as_os_str().to_string_lossy()).collect();
            line.join("/") + "\n"
        })
        .collect();
    std::fs::write(archive.join(ARCHIVE_MANIFEST), list)
        .map_err(with_path(&archive.join(ARCHIVE_MANIFEST)))?;
    for relative in files {
        let to = archive.join(relative);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(with_path(parent))?;
        }
        std::fs::rename(strategies.join(relative), &to).map_err(with_path(&to))?;
    }
    Ok(())
}

/// What a path holds, read without following a link.
enum OnDisk {
    Absent,
    /// A folder, a link or anything else that is not a plain file.
    Other,
    File(Vec<u8>),
}

fn on_disk(path: &Path) -> io::Result<OnDisk> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(OnDisk::Absent),
        Err(e) => Err(with_path(path)(e)),
        Ok(meta) if meta.is_file() => {
            std::fs::read(path).map(OnDisk::File).map_err(with_path(path))
        }
        Ok(_) => Ok(OnDisk::Other),
    }
}

/// Create `dest` holding `bytes` with `create_new`: `false` when something is already there.
fn create(dest: &Path, bytes: &[u8]) -> io::Result<bool> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(with_path(parent))?;
    }
    match std::fs::OpenOptions::new().write(true).create_new(true).open(dest) {
        Ok(mut out) => {
            if let Err(e) = out.write_all(bytes).and_then(|()| out.sync_all()) {
                drop(out);
                let _ = std::fs::remove_file(dest);
                return Err(with_path(dest)(e));
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(with_path(dest)(e)),
    }
}

fn taken(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{} is in the archive already", path.display()),
    )
}

/// An I/O error that names the path it happened on.
fn with_path(path: &Path) -> impl FnOnce(io::Error) -> io::Error + '_ {
    move |e| io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Every plain file under `root/at`, as paths relative to `root`; a name starting with `.` is skipped and a
/// symbolic link is neither followed nor named.
fn walk(root: &Path, at: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(root.join(at))? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        // `file_type` does not follow a symbolic link, so a link is neither a file nor a dir here.
        let kind = entry.file_type()?;
        let relative = at.join(entry.file_name());
        if kind.is_dir() {
            walk(root, &relative, out)?;
        } else if kind.is_file() {
            out.push(relative);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "shipped_tests.rs"]
mod shipped_tests;
