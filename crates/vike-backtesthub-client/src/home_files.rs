//! **The ONE file service of a user's home** (the research-cloud plan's row 11.5, u30): `Request::HomeFile`, one verb
//! that lists, reads, writes and deletes the files of the connection's user's home (`users/<id>/`), every folder the
//! home holds (`vike_paths::state_path::USER_HOME_DIRS`: `strategies`, `indicators`, `research`, `runs`, `marks`).
//! Before it only the strategy files had verbs (`ListStrategyFiles`, `ReadStrategyFile`, `SaveStrategyFile`, which
//! the backtesthub now answers through the same service), so a cloud user could not write an indicator, a study or a
//! recipe at all. The guards are the server's (`vike_backtesthub`'s `home_files` module doc); the user is the
//! handshake's, never a field here.

use serde::{Deserialize, Serialize};
use vike_hub_protocol::call::HubCallError;

use crate::refusals::RefusalBacktesthubId;

/// The most entries [`HomeFileAnswer::Listed`] carries; past it the listing is `truncated` (a runs folder can hold
/// thousands, and `ListRuns` pages those).
pub const HOME_LIST_MAX: usize = 1_000;

/// The biggest file [`HomeFileRequest::Read`] answers and [`HomeFileRequest::Save`] writes; a bigger one is refused
/// either way, so no save leaves a file the service cannot read back (a run's big documents are paged by
/// `Request::ReadRunArtifact`).
pub const HOME_FILE_MAX_BYTES: u64 = 1 << 20;

/// The size of a file a [`HomeFileRequest::Read`] was refused as too big (`RefusalBacktesthub::HomeFileTooBig`'s
/// `bytes`), read off the refusal's typed error by its id, never its words; `None` for any other refusal. It tells a
/// file too big to read from no file at all with no listing of its folder, which stops at [`HOME_LIST_MAX`].
#[must_use]
pub fn too_big_bytes(refused: &HubCallError) -> Option<u64> {
    let HubCallError::Refused { error: Some(error), .. } = refused else { return None };
    match error.params() {
        [_, vike_errors::ParamValue::Uint(bytes), _]
            if error.id == RefusalBacktesthubId::HomeFileTooBig.number() =>
        {
            Some(*bytes)
        }
        _ => None,
    }
}

/// One home-file operation, `Request::HomeFile`'s payload. Every path is under the user's home, `/`-separated, its
/// first part one of the home's folders (`indicators/rsi_band.rhai`, `research/studies/rhai/cohort/study.rhai`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum HomeFileRequest {
    /// The entries of one folder of the home, sorted, at most [`HOME_LIST_MAX`]: [`HomeFileAnswer::Listed`].
    List {
        /// The folder (`indicators`, `research/studies/rhai`).
        folder: String,
    },
    /// One file's text, at most [`HOME_FILE_MAX_BYTES`]: [`HomeFileAnswer::Text`].
    Read {
        /// The file.
        path: String,
    },
    /// Write one file whole, created or replaced atomically: [`HomeFileAnswer::Saved`]. Never under `runs` or
    /// `marks` (the backtesthub writes those); a file under `strategies` is judged as `Request::SaveStrategyFile` is
    /// (the library never, a file a LIVE mount trades only confirmed, `crate::strategy_save`).
    Save {
        /// The file.
        path: String,
        /// Its whole new text.
        text: String,
        /// The writer's person confirmed writing a file a live mount trades (`crate::strategy_save`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_live: bool,
    },
    /// Remove one file, or one saved run's whole folder (`runs/<id>`): [`HomeFileAnswer::Deleted`]. A file a LIVE
    /// mount trades is judged as a save of it is.
    Delete {
        /// The file, or `runs/<id>`.
        path: String,
        /// As [`HomeFileRequest::Save`]'s.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_live: bool,
    },
}

impl HomeFileRequest {
    /// Whether it writes or deletes (a `VerbScope::Write` act on any daemon, refused by one with no hub keys).
    #[must_use]
    pub fn writes(&self) -> bool {
        matches!(self, HomeFileRequest::Save { .. } | HomeFileRequest::Delete { .. })
    }
}

/// `Response::HomeFile`'s payload, one per [`HomeFileRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum HomeFileAnswer {
    /// The folder's entries.
    Listed {
        /// The folder, as asked.
        folder: String,
        /// Its entries, sorted by name.
        entries: Vec<WireHomeEntry>,
        /// More entries than [`HOME_LIST_MAX`] were there.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
    },
    /// The file's text.
    Text {
        /// The file, as asked.
        path: String,
        /// Its text.
        text: String,
    },
    /// The file was written.
    Saved {
        /// The file, as asked.
        path: String,
        /// The sha256 (lowercase hex) of the text written.
        sha256: String,
    },
    /// The file, or the run's folder, was removed.
    Deleted {
        /// The path, as asked.
        path: String,
    },
}

/// One entry of a listed folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireHomeEntry {
    /// Its name in the folder.
    pub name: String,
    /// A file's size in bytes; `None` for a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}
