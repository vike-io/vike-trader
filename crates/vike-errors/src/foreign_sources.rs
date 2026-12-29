//! **The typed sources of [`crate::Foreign`] words** (the refusal frame's spec, §1.1): the four source traits a
//! boundary type implements (`VenueSource`, `ChildSource`, `SettingSource`, `RequestSource`; each impl in a file of the
//! gate's `BOUNDARY_FILES`, PR 1c), [`ForeignLibrary`] for a calling crate's newtype over a library's error (its impls
//! in `LIBRARY_NEWTYPES`' files), [`LibraryIo`] (a library's words inside an `io::Error`), [`ForeignPath`] and its
//! [`PathRewrite`], [`StderrTail`] and [`StrategyText`]. None is built from a `&str`, a `String` or a `&Path`, and none
//! has a `From` of a text or a `Deserialize`, so our own sentence cannot pass for foreign words by accident.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ChildStderr;

/// What a venue said, held by a bridge's boundary type (`vike_bridge_core::VenueText`, PR 2).
pub trait VenueSource {
    /// The venue's words.
    fn venue_text(&self) -> &str;
}

/// What a child process or a compiler said (`vike_hub_protocol::child_pipe::ChildOutput`).
pub trait ChildSource {
    /// The child's words.
    fn child_text(&self) -> &str;
}

/// A settings, profile, header or saved value as read (`vike_config::SettingValue`,
/// `vike_strategy::file::StrategyHeaderValue`, `vike_runs::SavedWords`).
pub trait SettingSource {
    /// The value as read.
    fn setting_text(&self) -> &str;
}

/// A word a person sent in a request (`vike_hub_protocol::RequestWord`).
pub trait RequestSource {
    /// The word as sent.
    fn request_text(&self) -> &str;
}

/// A calling crate's newtype over a library's error: the orphan rule lets each crate implement it for its own type, so
/// no shared list exists. The kit implements it only for std's parse errors.
pub trait ForeignLibrary: fmt::Display {}

impl ForeignLibrary for std::num::ParseIntError {}
impl ForeignLibrary for std::num::ParseFloatError {}
impl ForeignLibrary for std::str::Utf8Error {}
impl ForeignLibrary for std::string::FromUtf8Error {}

/// A library's words as an `io::Error`'s payload (`io::Error::new(kind, LibraryIo::of(&e))`), the one payload
/// [`crate::Foreign::io`] reads as foreign besides the OS's own.
#[derive(Debug)]
pub struct LibraryIo(Box<str>);

impl LibraryIo {
    /// `error`'s words.
    #[must_use]
    pub fn of(error: &impl ForeignLibrary) -> Self {
        LibraryIo(error.to_string().into())
    }
}

impl fmt::Display for LibraryIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LibraryIo {}

/// [`crate::Foreign::io`]'s answer for an io error our own code built: its words are ours, so they never travel as
/// foreign; the caller writes the error's `kind()` word and logs once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OursInIo;

/// A path the OS returned or a person named: built only by [`ForeignPath::canonical`], [`ForeignPath::entry`],
/// [`ForeignPath::named`], [`ForeignPath::setting`] and the joins, never from a `&Path` our code wrote.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ForeignPath(PathBuf);

impl ForeignPath {
    /// What the OS resolves `path` to (the project root, a store folder).
    ///
    /// # Errors
    /// The OS's, for a path that does not resolve.
    pub fn canonical(path: &Path) -> io::Result<Self> {
        path.canonicalize().map(ForeignPath)
    }

    /// What a directory walk returned.
    #[must_use]
    pub fn entry(entry: &std::fs::DirEntry) -> Self {
        ForeignPath(entry.path())
    }

    /// A path a person named in a request.
    #[must_use]
    pub fn named(word: &impl RequestSource) -> Self {
        ForeignPath(PathBuf::from(word.request_text()))
    }

    /// A path a setting holds.
    #[must_use]
    pub fn setting(value: &impl SettingSource) -> Self {
        ForeignPath(PathBuf::from(value.setting_text()))
    }

    /// This path joined with a word a person sent.
    #[must_use]
    pub fn join(&self, word: &impl RequestSource) -> Self {
        ForeignPath(self.0.join(word.request_text()))
    }

    /// This path joined with one of OUR path segments: one segment, `[A-Za-z0-9._-]+` (the gate's rule, PR 1c).
    #[must_use]
    pub fn join_segment(&self, segment: &'static str) -> Self {
        ForeignPath(self.0.join(segment))
    }

    /// This path as a screen shows it, through `rewrite` (the builder's `UserPaths`, which masks the box's own
    /// folders).
    #[must_use]
    pub fn shown(&self, rewrite: &impl PathRewrite) -> crate::Foreign {
        crate::Foreign::said(rewrite.path(&self.0.to_string_lossy()))
    }

    /// The path.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// How a path is shown to a person (`vike_strategy_builder::diagnostics::UserPaths`, PR 6): sealed by the gate (one
/// impl, PR 1c), not by the type system, since its implementer sits above the kit.
pub trait PathRewrite {
    /// `raw` as the person reads it.
    fn path(&self, raw: &str) -> String;
}

/// A child's stderr, read through this so its last [`StderrTail::KEPT`] bytes are kept for [`crate::Foreign::stderr`].
pub struct StderrTail {
    stderr: ChildStderr,
    tail: VecDeque<u8>,
}

impl StderrTail {
    /// How many of the last bytes are kept.
    pub const KEPT: usize = 4096;

    /// A child's stderr, from its `spawn`.
    #[must_use]
    pub fn new(stderr: ChildStderr) -> Self {
        StderrTail { stderr, tail: VecDeque::with_capacity(Self::KEPT) }
    }

    /// The kept tail, read as UTF-8 with each bad sequence replaced.
    pub(crate) fn text(&self) -> String {
        let (front, back) = self.tail.as_slices();
        let mut bytes = Vec::with_capacity(self.tail.len());
        bytes.extend_from_slice(front);
        bytes.extend_from_slice(back);
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn keep(&mut self, read: &[u8]) {
        let read = &read[read.len().saturating_sub(Self::KEPT)..];
        let overflow = (self.tail.len() + read.len()).saturating_sub(Self::KEPT);
        self.tail.drain(..overflow);
        self.tail.extend(read);
    }
}

impl Read for StderrTail {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.stderr.read(buf)?;
        self.keep(&buf[..read]);
        Ok(read)
    }
}

impl fmt::Debug for StderrTail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StderrTail").field("kept", &self.tail.len()).finish_non_exhaustive()
    }
}

/// A strategy's own words, read on the host side of the ABI (a rebalance request's `label`): built only by
/// [`StrategyText::of`], in the gate's `STRATEGY_TEXT_FILES` (PR 1c).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StrategyText(Box<str>);

impl StrategyText {
    /// The words a strategy handed the host.
    #[must_use]
    pub fn of(text: String) -> Self {
        StrategyText(text.into())
    }

    pub(crate) fn words(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use crate::{Foreign, ForeignLibrary, LibraryIo, OursInIo};

    #[test]
    fn io_takes_the_os_and_a_bare_kind_and_a_library_payload() {
        let os = io::Error::from_raw_os_error(2);
        assert_eq!(Foreign::io(&os).map(|f| f.to_string()), Ok(os.to_string()));
        let bare = io::Error::from(io::ErrorKind::UnexpectedEof);
        assert_eq!(Foreign::io(&bare).map(|f| f.to_string()), Ok(bare.to_string()));
        let parse = "x".parse::<u8>().unwrap_err();
        let library = io::Error::new(io::ErrorKind::InvalidData, LibraryIo::of(&parse));
        assert_eq!(Foreign::io(&library).map(|f| f.to_string()), Ok(parse.to_string()));
        let _: &dyn ForeignLibrary = &parse;
    }

    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "our own code built"))]
    fn io_refuses_our_own_words() {
        let ours = io::Error::other(String::from("a sentence of ours"));
        assert_eq!(Foreign::io(&ours), Err(OursInIo));
    }
}
