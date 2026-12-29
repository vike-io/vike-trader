//! **A refusal of any enum, carried in another's field** ([`CarriedReason`]): the bridges' cancel carrier
//! (`vike_bridge_core::refusals::RefusalBridgeCoreOrder::CancelNotSentEarlierOrder`'s `why`, from
//! `vike_bridge_core::rest::VenueRestRefusing`'s boxed `why`, whose enum is the bridge's) and hyperliquid's
//! `CrossSwitchFailed`. It lives here, below every catalog, so a carrier of any crate names it at one path (the refusal
//! frame's spec, M12: no re-export at its old path).

use core::fmt;

use crate::{AsParam, ErrorCode, ErrorEnum, ParamValue};

/// **A refusal of any enum, carried in another's field**: its error travels as the carrier's `Error` param, so a screen
/// renders it from its own id; its words stay in this process, for the log and the gate's comparison. A reason with no
/// error (`vike_bridge_core::refusals::VenueFailure` with no `own`) travels as `Text` of its words, as a field with no
/// kind does.
#[derive(Debug, Clone, PartialEq)]
pub struct CarriedReason {
    error: Option<Box<ErrorCode>>,
    words: String,
}

impl CarriedReason {
    /// `why`, its error and its words.
    #[must_use]
    pub fn of(why: &dyn ErrorEnum) -> Self {
        Self { error: why.checked_error().map(Box::new), words: why.to_string() }
    }
}

impl fmt::Display for CarriedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.words)
    }
}

impl ErrorEnum for CarriedReason {
    fn checked_error(&self) -> Option<ErrorCode> {
        self.error.as_deref().copied()
    }
}

impl AsParam for CarriedReason {
    fn as_param(&self) -> ParamValue {
        self.error
            .as_deref()
            .map_or_else(|| ParamValue::text(&self.words), |code| ParamValue::error(*code))
    }
}
