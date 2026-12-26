//! The store's one placement finding, returned as data: `StorePermissionWarning` and `permission_warning`;
//! and the ONE place a finding becomes a log line, `warn_once`.

use super::*;

/// Something about the credential store's PLACEMENT that its reader ought to know.
///
/// Returned as DATA rather than logged by the READ: every `crate::CredentialStore` read answers with
/// the finding in a field, because a caller that cannot log (`vike_boot`, which runs before a
/// subscriber exists) or that prints it itself (`vike-trader secrets` on stderr) must not have a log
/// line chosen for it. [`crate::CredentialRead::report`] and [`crate::CredentialScopedRead::report`] are what turn it
/// into a line, through [`warn_once`], so the two read shapes share one dedupe set.
///
/// **A finding is never a refusal.** Refusing to read a 0644 store would strand somebody mid-setup
/// with every venue on paper — strictly worse than the exposure it objects to. Reading one
/// SILENTLY is worse still, which is why this exists. The same reasoning covers
/// [`StorePermissionFinding::Symlink`] for a different reason: a symlinked store is a LEGITIMATE setup, and the
/// finding says where the store really is rather than objecting to it.
///
/// ⚠ **It covers every file of the store's layout**, not one path: on a split store `db/keys.db`, which holds every
/// venue key, beside `rows/settings.db`, and the frozen pre-split `db/vike.db` when one is left there (see
/// [`permission_warning`]). Each file's sentence names that file and says what IT holds: plaintext venue
/// credentials for `keys.db`, the frozen copy and a pre-split `vike.db`; for a split store's `settings.db` its
/// accounts, settings, access keys and the deployment's own credentials, also in plaintext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePermissionWarning {
    /// Each file of the layout with a finding, in layout order (`rows/settings.db`, then `db/keys.db`): the path
    /// asked about (the one the operator was shown, which for a symlink is not the file that is read) and what was
    /// found there. Empty only when [`Self::frozen_copy`] is the whole finding.
    pub findings: Vec<(PathBuf, StorePermissionFinding)>,
    /// The FROZEN pre-split `db/vike.db` beside a split store, and its finding: no reader or writer opens it since
    /// the split (the mirror is off since 2026-12-11), but it still holds, in plaintext, every venue key of the split
    /// day, many still valid. Worded as that copy, so nobody takes it for the live store.
    pub frozen_copy: Option<(PathBuf, StorePermissionFinding)>,
}

/// The two things [`permission_warning`] can find. Separate variants because the ADVICE differs:
/// one is fixed with `chmod`, the other is not a defect at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorePermissionFinding {
    /// `st_mode & 0o777` grants something to group or other. Unix only.
    ExposedMode(u32),
    /// The path is a SYMLINK: the file actually read lives elsewhere, and this path says
    /// nothing about that file's owner, its mode, or who may replace it in ITS directory.
    ///
    /// `target` is `read_link`'s answer (`None` only if the link became unreadable between the two
    /// calls); `target_mode` is the followed `st_mode & 0o777`, i.e. the mode of the file the
    /// engine will actually open, and `None` when the link dangles.
    Symlink { target: Option<PathBuf>, target_mode: Option<u32> },
}

/// What a file of the store holds, as its finding words it: the files differ, so the words do. A split store's
/// `settings.db` holds no venue key value (each is `crate::IN_KEYS` there), but the deployment's own credentials stay
/// in it in plaintext (`crate::db::mirror`'s `Keyed::in_keys` moves venue keys only).
#[derive(Clone, Copy)]
enum Holds {
    /// `keys.db`, and `vike.db` while it is the live store (before the split).
    Credentials,
    /// A split store's `settings.db`.
    Rows,
    /// The frozen `vike.db` beside a split store ([`StorePermissionWarning::frozen_copy`]).
    FrozenCredentials,
}

impl Holds {
    /// A file of the LIVE store, by its path: a split store's `settings.db` is [`Holds::Rows`], any other file
    /// [`Holds::Credentials`].
    fn of_live(path: &Path) -> Self {
        match crate::store_locator::split_settings_dir_of(path) {
            Some(_) => Self::Rows,
            None => Self::Credentials,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Credentials => "holds live venue credentials in PLAINTEXT",
            Self::Rows => {
                "holds the accounts, settings and access keys, and the deployment's own credentials in PLAINTEXT \
                 (the archive download keys, alert webhooks, bot tokens, data-provider API keys; the venue key \
                 values are in keys.db)"
            }
            Self::FrozenCredentials => "holds every venue credential of the split day in PLAINTEXT",
        }
    }
}

/// One file's sentence; [`StorePermissionWarning`]'s `Display` joins them.
fn write_finding(
    f: &mut std::fmt::Formatter<'_>,
    path: &Path,
    holds: Holds,
    finding: &StorePermissionFinding,
) -> std::fmt::Result {
    let (p, holds) = (path.display(), holds.words());
    match finding {
        StorePermissionFinding::ExposedMode(mode) => {
            write!(
                f,
                "{p} {holds} and is readable beyond its owner (mode {mode:04o}); run `chmod 600 {p}`"
            )?;
            // A named ACL entry (the CI box's CI-runner read grant, `docs/ops/live-smoke-lane.md`) shows as group
            // bits through the ACL mask, and a chmod rewrites the mask: said, never read (no ACL crate here).
            if mode & 0o070 != 0 {
                write!(
                    f,
                    " — unless the group bits are an ACL mask (`getfacl {p}` shows who is granted), \
                     which that chmod would revoke"
                )?;
            }
            Ok(())
        }
        StorePermissionFinding::Symlink { target, target_mode } => {
            write!(f, "{p} is a SYMLINK: the file it names, which {holds}, is ")?;
            match target {
                Some(t) => write!(f, "at {}", t.display())?,
                None => write!(f, "elsewhere")?,
            }
            match target_mode {
                Some(m) => write!(f, " (mode {m:04o})")?,
                None => write!(f, " (a DANGLING link — nothing is there)")?,
            }
            write!(
                f,
                "; check that file's owner and the permissions of the directory holding it — \
                 this path's own mode says nothing about either"
            )
        }
    }
}

impl std::fmt::Display for StorePermissionWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, (path, finding)) in self.findings.iter().enumerate() {
            // One line, so a log line and a `⚠`-prefixed stderr line carry every file.
            if i > 0 {
                f.write_str(". ")?;
            }
            write_finding(f, path, Holds::of_live(path), finding)?;
        }
        if let Some((path, finding)) = &self.frozen_copy {
            if !self.findings.is_empty() {
                f.write_str(". ")?;
            }
            f.write_str(
                "the FROZEN pre-split copy of the store, beside the split one (not the live store: \
                 nothing reads or writes it since the split): ",
            )?;
            write_finding(f, path, Holds::FrozenCredentials, finding)?;
        }
        Ok(())
    }
}

/// `Some` when a file of the credential store at `path` is a symlink, or when it grants any permission to
/// group or other (`mode & 0o077`).
///
/// ⚠ **`path` is the store's [`crate::db_path_in`] answer, and the question covers EVERY file of its layout**:
/// a split store's `rows/settings.db` AND the `db/keys.db` beside it, which holds every venue key (it was once asked
/// of `settings.db` alone, so a `chmod 644` or symlinked `keys.db` warned nowhere), and the frozen pre-split
/// `db/vike.db` when one is left beside them ([`StorePermissionWarning::frozen_copy`]: every key of the split day, in
/// plaintext); `db/vike.db` alone before the split; any other path alone. A file that is not there has no finding.
/// Every caller asks this one function, so none spells the layout.
///
/// Read-write-execute across both classes, not just read: a group-WRITABLE store lets somebody
/// substitute the keys an order is signed with, which is worse than letting them read it.
///
/// ⚠ **The stat is `symlink_metadata`, not `metadata`, and that is the difference between seeing a
/// symlinked store and not.** `metadata` FOLLOWS the link, so an owner-only target reported clean
/// and the indirection itself was invisible — while the path the operator was shown told them
/// nothing about where their credentials live, who owns that file, or who can replace it in its
/// own directory (a 0600 file in a 0777 directory is anybody's to substitute). On the regular-file
/// case the two calls are identical, so nothing about an ordinary install changes.
///
/// ⚠ **A symlink's OWN mode is not reported, and must not be**: on Linux it is 0777 by
/// construction and the kernel ignores it, so folding it into the `mode & 0o077` test would warn
/// on every symlinked store forever and tell the operator to `chmod` something that is already
/// irrelevant. The mode carried on that variant is the TARGET's — what the engine opens.
///
/// **Unix only.** On Windows the mode arm is a `None`-returning no-op: the mode bits do not exist
/// there and the equivalent question is an ACL query, which needs a Win32 crate this workspace does
/// not carry. The SYMLINK arm is not unix-specific, but reporting it alone on Windows would be a
/// finding this crate cannot pair with the permission question that gives it meaning, so the
/// Windows no-op is left exactly as it was.
///
/// ⚠ **`pub` so a caller can ask the question WITHOUT opening the store.** This performs one or two
/// `stat` calls and a `readlink` per file; it never reads the file's CONTENTS, so it pulls no credential
/// value into the process — which is what lets a command whose documented contract is "opens
/// nothing" (`vike-trader secrets path`) report a world-writable store.
#[cfg(unix)]
pub fn permission_warning(path: &Path) -> Option<StorePermissionWarning> {
    use std::os::unix::fs::PermissionsExt;
    // One file's finding; a file that is not there has none.
    let probe = |file: PathBuf| {
        let link = std::fs::symlink_metadata(&file).ok()?;
        let finding = if link.file_type().is_symlink() {
            StorePermissionFinding::Symlink {
                target: std::fs::read_link(&file).ok(),
                // FOLLOWED on purpose: the mode worth reporting is the one of the file that is
                // actually read, not the link's meaningless 0777.
                target_mode: std::fs::metadata(&file).ok().map(|m| m.permissions().mode() & 0o777),
            }
        } else {
            let mode = link.permissions().mode() & 0o777;
            if mode & 0o077 == 0 {
                return None;
            }
            StorePermissionFinding::ExposedMode(mode)
        };
        Some((file, finding))
    };
    let findings: Vec<(PathBuf, StorePermissionFinding)> =
        crate::store_locator::store_files_of(path).into_iter().filter_map(probe).collect();
    // Not a file of the live store, so not `store_files_of`'s: the split's leftover, asked here alone.
    let frozen_copy = crate::store_locator::split_settings_dir_of(path)
        .map(crate::store_locator::legacy_db_path_in)
        .and_then(probe);
    (!findings.is_empty() || frozen_copy.is_some())
        .then_some(StorePermissionWarning { findings, frozen_copy })
}

#[cfg(not(unix))]
pub fn permission_warning(_path: &Path) -> Option<StorePermissionWarning> {
    None
}

/// `true` the first time `message` is seen in this process — [`warn_once`]'s dedupe, so a per-frame
/// caller cannot flood the log.
fn first_time(message: &str) -> bool {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    // A poisoned mutex must not lose the finding: recover the guard rather than panic in a logging
    // path.
    match seen.lock() {
        Ok(mut g) => g.insert(message.to_string()),
        Err(poisoned) => poisoned.into_inner().insert(message.to_string()),
    }
}

/// **Every store finding, logged ONCE PER DISTINCT MESSAGE for the life of the process.**
///
/// ⚠ A per-call `warn!` floods the log: one caller reads credentials PER FRAME
/// (`crates/vike-desktop/src/main.rs`'s `workspace_credentials_checked`), and a store finding is a
/// permanent state, not a fault — a per-call line buried the whole WARN channel.
///
/// Keyed on the RENDERED MESSAGE, not a plain `Once`: the message embeds the paths, so two settings
/// directories in one process each get their line and a NEW finding is never swallowed by an old
/// one. A finding is a STATE, not an event, so the repeats carry no information; `vike-trader secrets`
/// prints the finding as data on every invocation.
///
/// ⚠ **ONE dedupe set per process, and this function owns it.** The scoped loaders in this crate
/// and `vike_secrets::credentials`' whole-map reads both call it, so the same finding reaching
/// the log by two doors prints once. A second `static` set anywhere would print it twice.
///
/// Callers pass a [`StorePermissionWarning`]'s `Display` — paths and an octal mode, never a value.
pub fn warn_once(message: &str) {
    if first_time(message) {
        tracing::warn!("{message}");
    }
}
