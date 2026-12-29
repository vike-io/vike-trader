//! The live-STREAM vocabulary: what one delivered stream says about itself. A private module; every
//! name is spelled from the crate root (`vike_model::StreamStatus`, `vike_model::StreamDelay`), so the
//! folder is a layout choice that no consumer sees.
//!
//! - `status.rs` is [`crate::StreamStatus`], the stream-health disclosure (a gap opened, the data went
//!   stale, the stream recovered).
//! - `delay.rs` is [`crate::StreamDelay`], how far behind the market the data is: a label, never a gate
//!   (decision 0140).
//! - `label.rs` is [`crate::StreamLabel`], the closed vocabulary of the four tick-lane words a stream is
//!   named by.
//! - `lane.rs` is [`crate::DataLane`], what one live subscription is on: a tick lane or a bar interval.
//! - `word.rs` is [`crate::StreamWord`], what a status or delay disclosure names: a lane's word or a reserved one.

pub(crate) mod delay;
pub(crate) mod label;
pub(crate) mod lane;
pub(crate) mod status;
pub(crate) mod word;
