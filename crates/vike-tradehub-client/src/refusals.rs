//! The tradehub's refusals a CLIENT decides on, declared once (`vike_errors::error_enum!`) in the crate the node
//! and every reader of its wire link, and sent as the refusal frame (`vike_hub_protocol::refusal::HubRefusal`,
//! [`crate::proto::Response::Refused`]) to a client that said it reads one. Their texts are byte for byte what the
//! node's `Response::Error` always carried, so an older client, answered that `Error`, reads what it always read.
//!
//! A refusal only SHOWN to a person keeps `Response::Error` until refusal step 3 declares it here.

use vike_hub_protocol::refusal::HubRefusal;
use vike_utility::errors::FailureOutcome;

vike_errors::error_enum! {
    /// A node refusal a client decides on.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalTradehub with ids RefusalTradehubId {
        /// The node's door answers every verb while its engines are still starting
        /// (`crates/vike-tradehub/src/server/starting.rs`): nothing was done, ask again shortly. `progress` is where
        /// the start has got to.
        Starting { progress: String } => outcome NotNow, "tradehub.starting": "starting: {progress}",
        /// The node's core could not take a command because its ingest lane was FULL
        /// (`crates/vike-tradehub/src/server/control.rs`'s `ControlAcceptError::Busy`): nothing was executed, and
        /// the same command is taken shortly.
        Busy => outcome NotNow, "tradehub.busy": "core busy, retry",
    }
}

impl From<RefusalTradehub> for HubRefusal {
    fn from(refusal: RefusalTradehub) -> Self {
        HubRefusal::new(refusal.id().word(), &refusal).with_error(refusal.checked_error())
    }
}

/// What a node's refusal FRAME says the refused verb DID, read by its id: the outcome its table declares
/// ([`RefusalTradehubId::failure_outcome`]: `NotNow` for a node still starting or a busy core, nothing done and asked
/// again shortly); [`FailureOutcome::Refused`] for an id this build does not know (the node answered, and its text is
/// shown).
#[must_use]
pub fn frame_outcome(refusal: &HubRefusal) -> FailureOutcome {
    RefusalTradehubId::from_number(vike_hub_protocol::catalog_id::number_of(&refusal.id))
        .map_or(FailureOutcome::Refused, RefusalTradehubId::failure_outcome)
}

/// Where a still-starting node's start has got to, read off the error its refusal travels as
/// ([`RefusalTradehub::Starting`]'s `progress`): `None` for any other error.
#[must_use]
pub fn starting_progress(error: &vike_errors::ErrorCode) -> Option<String> {
    let starting = RefusalTradehubId::Starting.word().as_bytes();
    match error.params() {
        [vike_errors::ParamValue::Text(progress)]
            if error.id == vike_errors::ErrorId(vike_utility::fnv::fnv1a64(starting)) =>
        {
            Some(progress.written().to_string())
        }
        _ => None,
    }
}

/// A refusal frame's words for a person: its `error` in the table's words (`vike_errors_table::words`, byte for byte
/// the text a node of this build drops beside it, [`frame_without_text`]), else its text (an older node's, a refusal
/// with no `error`, an id this build's table does not know).
#[must_use]
pub fn frame_text(refusal: &HubRefusal) -> String {
    refusal
        .error
        .as_deref()
        .and_then(vike_errors_table::words)
        .unwrap_or_else(|| refusal.text.clone())
}

/// The frame as it goes on the wire (SPEC_NO_TEXT §4): one that carries its `error` goes with its text EMPTY, the key
/// kept so a positional reader keeps its places; every reader of this build renders it ([`frame_text`]).
pub(crate) fn frame_without_text<S: serde::Serializer>(
    refusal: &HubRefusal,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::Serialize;
    if refusal.error.is_none() {
        return refusal.serialize(serializer);
    }
    HubRefusal { text: String::new(), ..refusal.clone() }.serialize(serializer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{BUSY_ERROR, STARTING_ERROR_PREFIX, is_starting_error, starting_error};

    /// **The frame and the older text agree**: a starting node's frame carries the id a client decides on and the
    /// very text an older client is answered, which still begins with the prefix an older client reads.
    #[test]
    fn a_starting_frame_reads_not_now_by_its_id_and_keeps_the_older_text() {
        let frame = HubRefusal::from(RefusalTradehub::Starting { progress: "binance up".into() });
        assert_eq!(frame.id, "tradehub.starting");
        assert_eq!(frame.text, starting_error("binance up"));
        assert!(frame.text.starts_with(STARTING_ERROR_PREFIX) && is_starting_error(&frame.text));
        assert_eq!(frame_outcome(&frame), FailureOutcome::NotNow);
        let unknown =
            HubRefusal::new("tradehub.from_a_newer_node", "starting: words alone decide nothing");
        assert_eq!(frame_outcome(&unknown), FailureOutcome::Refused);
    }

    /// **A starting node's progress is read off its error's param, never cut out of its words**: a busy core's
    /// error, which carries none, reads no progress.
    #[test]
    fn the_starting_progress_is_the_errors_param() {
        let starting = RefusalTradehub::Starting { progress: "binance up; okx starting".into() };
        let error = starting.checked_error().expect("a starting refusal renders back to its text");
        assert_eq!(starting_progress(&error).as_deref(), Some("binance up; okx starting"));
        let busy = RefusalTradehub::Busy.checked_error().expect("renders back");
        assert_eq!(starting_progress(&busy), None);
    }

    /// **A busy core's frame is NOT NOW by its id, in the bytes every node has sent**: an older client, answered
    /// the `Error` of the same text, still reads it by [`BUSY_ERROR`].
    #[test]
    fn a_busy_frame_reads_not_now_by_its_id_and_keeps_the_older_bytes() {
        let frame = HubRefusal::from(RefusalTradehub::Busy);
        assert_eq!(frame.id, "tradehub.busy");
        assert_eq!(frame.text, BUSY_ERROR);
        assert_eq!(frame_outcome(&frame), FailureOutcome::NotNow);
    }

    /// **A frame with its `error` crosses without its text, and reads the same words**: the wire's `text` is empty,
    /// the reader's words are the node's byte for byte; a frame with no `error` keeps its text.
    #[test]
    fn a_frame_with_its_error_crosses_without_text_and_reads_the_same_words() {
        use crate::proto::Response;
        let frame = HubRefusal::from(RefusalTradehub::Starting { progress: "binance up".into() });
        assert!(frame.error.is_some(), "the node states it");
        let json = serde_json::to_string(&Response::Refused(frame.clone())).expect("serializes");
        let Ok(Response::Refused(read)) = serde_json::from_str::<Response>(&json) else {
            panic!("a frame: {json}")
        };
        assert_eq!((read.text.as_str(), &read.error), ("", &frame.error), "{json}");
        assert_eq!(frame_text(&read), starting_error("binance up"));

        let bare = HubRefusal::new("tradehub.from_a_newer_node", "its own words");
        let json = serde_json::to_string(&Response::Refused(bare.clone())).expect("serializes");
        assert!(json.contains("its own words"), "{json}");
        assert_eq!(frame_text(&bare), "its own words");
    }
}
