//! A collected bundle ([`Plan`]), its printed list, and the one write ([`pack`]) that turns it into
//! `support-<UTC>.zip`, refusing a zip over the cap rather than writing part of one.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use vike_utility::bytes::iec_bytes;
use vike_utility::zip::ZipError;

use super::BundleFile;

/// A bundle collected and zipped in memory by [`crate::plan`]: what it holds, and nothing written yet.
pub struct Plan {
    /// Every file of the zip with its sizes, `manifest.json` last. Over the cap, the files after the
    /// one that passed it were not compressed: their `zipped_bytes` is 0 and their `bytes` the raw size.
    pub files: Vec<BundleFile>,
    file_name: String,
    /// The finished zip; empty over the cap, where collection stopped compressing.
    zip: Vec<u8>,
    zip_bytes: u64,
    since: Duration,
    cap_bytes: u64,
}

/// The file [`pack`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedBundle {
    /// `<out_dir>/support-<UTC>.zip`.
    pub path: PathBuf,
    /// Its size.
    pub bytes: u64,
}

/// Why a bundle could not be collected or written: a type to decide on, its `Display` the words a
/// person reads.
#[derive(Debug)]
pub enum SupportError {
    /// The zip is over the cap: nothing is written, and the words say what to leave out.
    OverCap {
        /// The zip's size when collection stopped, just past the cap: it is at least this.
        zip_bytes: u64,
        /// The cap ([`crate::BUNDLE_CAP_BYTES`]).
        cap_bytes: u64,
        /// The window it was collected over.
        since: Duration,
        /// What `--without journal` would take out of the zip.
        journal_bytes: u64,
    },
    /// A door's part has a name that is not a plain file name, repeats one, or is one the bundle writes.
    PartName(String),
    /// The zip is past its format's limits.
    Zip(ZipError),
    /// The file could not be written.
    Write {
        /// Where.
        path: PathBuf,
        /// Why.
        error: io::Error,
    },
}

impl fmt::Display for SupportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SupportError::OverCap { zip_bytes, cap_bytes, since, journal_bytes } => {
                f.write_str(&over_cap_words(*zip_bytes, *cap_bytes, *since, *journal_bytes))
            }
            SupportError::PartName(name) => write!(
                f,
                "a part named {name:?} cannot go in the bundle: a part's name is a plain file name \
                 (letters, digits, '.', '_', '-'), given once, and not one the bundle writes itself"
            ),
            SupportError::Zip(e) => write!(f, "the bundle's zip could not be made: {e}"),
            SupportError::Write { path, error } => {
                write!(f, "the bundle could not be written to {}: {error}", path.display())
            }
        }
    }
}

impl std::error::Error for SupportError {}

impl Plan {
    pub(crate) fn new(
        file_name: String,
        files: Vec<BundleFile>,
        zip: Vec<u8>,
        zip_bytes: u64,
        since: Duration,
        cap_bytes: u64,
    ) -> Self {
        Plan { files, file_name, zip, zip_bytes, since, cap_bytes }
    }

    /// The name [`pack`] gives the file: `support-<UTC>.zip`.
    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    /// The zip's size: what [`pack`] writes, and what the cap is held against. Over the cap, the size
    /// when collection stopped compressing: the bundle is at least that.
    pub fn zip_bytes(&self) -> u64 {
        self.zip_bytes
    }

    /// The cap the zip is held against.
    pub fn cap_bytes(&self) -> u64 {
        self.cap_bytes
    }

    /// The zip weighs more than the cap, so [`pack`] refuses it.
    pub fn over_cap(&self) -> bool {
        self.zip_bytes() > self.cap_bytes
    }

    /// What `--without journal` would take out of the zip: the journal, its snapshot, the transcript (a
    /// file not zipped, past the cap, counted at its raw size).
    pub fn journal_bytes(&self) -> u64 {
        self.files
            .iter()
            .filter(|f| {
                f.name.starts_with("journal/")
                    || f.name.starts_with("agent/")
                    || f.name == "engine_snapshot.json"
            })
            .map(|f| if f.zipped_bytes == 0 { f.bytes } else { f.zipped_bytes })
            .sum()
    }

    /// The list a door prints (the GUI shows) before packing: every file with its size, the total, and,
    /// over the cap, what to leave out.
    pub fn listing(&self) -> String {
        let width = self.files.iter().map(|f| f.name.len()).max().unwrap_or(0);
        let mut out = format!("{}, {} files:\n", self.file_name, self.files.len());
        for f in &self.files {
            let zipped = if f.zipped_bytes == 0 {
                "not zipped".to_string()
            } else {
                iec_bytes(f.zipped_bytes)
            };
            let cut = match f.window.as_ref().and_then(|w| w.left_out.as_deref()) {
                Some(left_out) => format!("; left out: {left_out}"),
                None => String::new(),
            };
            out.push_str(&format!(
                "  {zipped:>10}  {:width$}  ({} before zipping{cut})\n",
                f.name,
                iec_bytes(f.bytes),
            ));
        }
        let content: u64 = self.files.iter().map(|f| f.bytes).sum();
        out.push_str(&format!(
            "total: {} zipped ({} before zipping); the cap is {}\n",
            iec_bytes(self.zip_bytes()),
            iec_bytes(content),
            iec_bytes(self.cap_bytes),
        ));
        if self.over_cap() {
            out.push_str(&over_cap_words(
                self.zip_bytes(),
                self.cap_bytes,
                self.since,
                self.journal_bytes(),
            ));
            out.push('\n');
        }
        out
    }
}

/// Write `plan`'s zip to `<out_dir>/support-<UTC>.zip` (the directory made if missing), whole or not at
/// all (`vike_utility::atomic_file::write_atomic`).
///
/// # Errors
/// [`SupportError::OverCap`] when the zip weighs more than the cap, with nothing written;
/// [`SupportError::Write`] when the file could not be written.
pub fn pack(plan: &Plan, out_dir: &Path) -> Result<PackedBundle, SupportError> {
    if plan.over_cap() {
        return Err(SupportError::OverCap {
            zip_bytes: plan.zip_bytes(),
            cap_bytes: plan.cap_bytes,
            since: plan.since,
            journal_bytes: plan.journal_bytes(),
        });
    }
    let path = out_dir.join(&plan.file_name);
    std::fs::create_dir_all(out_dir)
        .and_then(|()| vike_utility::atomic_file::write_atomic(&path, &plan.zip))
        .map_err(|error| SupportError::Write { path: path.clone(), error })?;
    Ok(PackedBundle { path, bytes: plan.zip_bytes() })
}

/// The refusal's words: the size, the cap, and what to leave out.
fn over_cap_words(zip_bytes: u64, cap_bytes: u64, since: Duration, journal_bytes: u64) -> String {
    let mut drop = Vec::new();
    if journal_bytes > 0 {
        drop.push(format!(
            "leave out the journal and the agent transcript (--without journal, {} of the zip)",
            iec_bytes(journal_bytes)
        ));
    }
    drop.push(format!("take a shorter window than {} (--since)", since_words(since)));
    format!(
        "the bundle is at least {}, over the {} cap (collection stopped compressing there), so it is \
         not written: {}",
        iec_bytes(zip_bytes),
        iec_bytes(cap_bytes),
        drop.join(", or ")
    )
}

/// A window in the `--since` spelling: `2h`, `30m`, `1d`, `45s`.
fn since_words(since: Duration) -> String {
    let s = since.as_secs();
    match s {
        0 => "0s".to_string(),
        _ if s.is_multiple_of(86_400) => format!("{}d", s / 86_400),
        _ if s.is_multiple_of(3_600) => format!("{}h", s / 3_600),
        _ if s.is_multiple_of(60) => format!("{}m", s / 60),
        _ => format!("{s}s"),
    }
}
