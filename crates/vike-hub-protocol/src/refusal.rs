//! The hubs' refusal FRAME (the owner's Q8 of 2026-11-23): `{id, text}`, the one shape a hub answers a refusal it
//! DECLARED with an id in, on each hub's wire as `Response::Refused` (the datahub's, the tradehub's, the gatewayhub's
//! and the backtesthub's protocols embed it), instead of the bare `Response::Error(String)`.
//!
//! The id is what a client decides on (a type, never the text: decision 0301); the text is for a person, byte for
//! byte what the `Error` carried. The ids a client DECIDES on are declared once, by `vike_errors::error_enum!`, in
//! the client crate of the hub that raises them (`refusals.rs` of `vike-tradehub-client`, `vike-datahub-client`,
//! `vike-gatewayhub-client` and `vike-backtesthub-client`: the lowest crate the hub and its readers both link), and
//! read back with the id enum's `from_word` (`None`: an id this build does not know, read by its text alone). Whether
//! an id means "ask again later" is its table's `outcome` column (`vike_errors::error_enum!`'s doc).
//!
//! ⚠ **A hub sends the frame only to a client that said it reads it** (`crate::features::FEATURE_REFUSAL_FRAME`, the
//! client's `crate::handshake::HandshakeFrame::Reads`): an older client cannot decode a `Refused` variant, so each
//! hub turns it back into the `Error` text it always was at the one place it writes a reply. Every refusal without
//! an id keeps `Response::Error`; refusal step 3 moves each into its hub's `refusals.rs`, and no wire change is
//! needed then, since the frame carries any id as a string.
//!
//! # The connection loop's own refusals
//!
//! [`RefusalHubLoop`] is what every hub's CONNECTION LOOP answers on its own, the same on each (decision 0288's
//! amendment of 2026-12-10): a command above what the connection holds (a device's role by the command table, or a
//! shared key's scope), a device whose re-read row admits a write no more, and a request that does not decode. The
//! four hubs answer it as their refusal frame (the backtesthub since 2026-12-10), and an older client of each is
//! answered the `Error` it always read (the backtesthub's carries the rendered `error [<id>]: <text>`, as before its
//! frame).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::access::{CommandRoles, ROLES, Role, role_may};
use crate::auth::{Scope, VerbScope};

vike_errors::error_enum! {
    /// The refusals of a hub's connection loop, one spelling for every hub (this module's doc).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHubLoop with ids RefusalHubLoopId {
        /// The command is above what this connection holds: a device's role ([`RefusalHubLoop::above_role`]) or a
        /// shared key's scope ([`RefusalHubLoop::above_scope`]). `verb` is the request's wire tag, never its payload.
        AboveRole { verb: &'static str, needs: String, holds: String } => "hub.command.above_role":
            "{verb} requires {needs}; this connection holds {holds}",
        /// A device's row, re-read before a write (`crate::access::recheck`), admits it no more: revoked, or its role
        /// lowered since connect. Coarse on purpose, as the handshake's own refusal.
        AccessDenied => "hub.session.access_denied": "access denied",
        /// A well-framed body that is no request of this hub (the other plane's verbs are named apart, by
        /// `crate::plane::wrong_plane_message`).
        Undecodable { why: String } => "hub.request.undecodable": "unrecognized/undecodable request: {why}",
        /// The research cloud's door already holds its `share` of this hub's connections (the cloud plan's row 10.5):
        /// the door's own slots should have held this dial back, so this is the hub's guard for a door that miscounts.
        /// The connection is closed after this answer; the door dials again once one of its connections ends.
        ShareFull { share: usize } => outcome NotNow, "hub.session.share_full":
            "the research cloud's door already holds its {share} connections to this hub: this one is closed. Ask \
             again once one has ended",
        /// A refusal whose code cannot travel as itself ([`HubRefusal::of`]: its `checked_error()` is `None`, a field
        /// no kind renders back), sent in its place by its id's number; the producer logs the refusal it stands for.
        Unrenderable { id: u64 } => "hub.refusal.unrenderable":
            "a refusal (#{id:x}) holds more than a frame carries, so it is sent without its words",
    }
}

impl RefusalHubLoop {
    /// `verb`, whose table row is `command`, refused to a device at `role`: it names the roles that may send it.
    pub fn above_role(verb: &'static str, command: CommandRoles, role: Role) -> Self {
        let may: Vec<&str> =
            ROLES.into_iter().filter(|r| role_may(*r, command)).map(Role::word).collect();
        let needs = match may.as_slice() {
            [] => "a daemon's own key".to_string(),
            [one] => format!("the role {one}"),
            [lower @ .., highest] => format!("the role {} or {highest}", lower.join(", ")),
        };
        RefusalHubLoop::AboveRole { verb, needs, holds: format!("the role {role}") }
    }

    /// `verb`, which needs `needs` of a connection, refused to one under `scope`: a key's scope, by its word.
    pub fn above_scope(verb: &'static str, needs: VerbScope, scope: Scope) -> Self {
        let needed = match needs {
            VerbScope::Read => Scope::Read,
            VerbScope::Write => Scope::Write,
            VerbScope::Trade => Scope::Trade,
        };
        RefusalHubLoop::AboveRole {
            verb,
            needs: format!("the {} scope", needed.name()),
            holds: format!("the {} scope", scope.name()),
        }
    }
}

/// The loop's refusal as the hubs' frame, under its id.
impl From<RefusalHubLoop> for HubRefusal {
    fn from(refusal: RefusalHubLoop) -> Self {
        HubRefusal::new(refusal.id().word(), &refusal)
    }
}

/// One refusal a hub declared: its stable id and the text a person reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct HubRefusal {
    /// The declared id (`tradehub.starting`): the id enum's `word()` on the hub's side, its `from_word` on a
    /// client's.
    // It crosses a binary body as its NUMBER and a readable one as this word (`crate::catalog_id`), and a client
    // decides on it by that number (the id enum's `from_number` of `crate::catalog_id::number_of`); a `//` note, so
    // the page's schema (`ws.schema.json`) reads the doc above byte for byte.
    #[serde(with = "crate::catalog_id")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
    pub id: String,
    /// The refusal's text, for a person: what the `Response::Error` carried.
    pub text: String,
    /// The refusal as it travels (decision 0319): its own id's number and its fields, which a screen puts into words
    /// ahead of [`Self::text`]. Absent from a hub that states none, and from an older hub; an older client ignores the
    /// key, and an error this build cannot read is `None` (`vike_errors::error_or_none`). Boxed: a frame rides in an
    /// `Err`, which the inline code would make 144 bytes wider.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::boxed::option::serialize"
    )]
    pub error: Option<Box<vike_errors::ErrorCode>>,
    /// Where in an authored text the refusal points (u29): the rows of a strategy file's refused Build, each at its
    /// file, line and column (`vike_utility::errors::SourceDiagnostic`), so a surface underlines them without reading
    /// [`Self::text`] for a line number. Empty, and absent from the frame, for every other refusal; an older peer
    /// reads none. LAST, and skipped when empty: on a positional wire (the strategy builder's) a frame that carries
    /// rows always carries [`Self::error`] too, so no skipped field ever sits before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<vike_utility::errors::SourceDiagnostic>,
}

impl HubRefusal {
    /// The frame of a refusal declared with `id`, worded `text`, with no `error`.
    pub fn new(id: &str, text: impl fmt::Display) -> Self {
        HubRefusal {
            id: id.to_string(),
            text: text.to_string(),
            error: None,
            diagnostics: Vec::new(),
        }
    }

    /// This frame with the rows of the text it refused ([`Self::diagnostics`]).
    #[must_use]
    pub fn with_diagnostics(
        self,
        diagnostics: Vec<vike_utility::errors::SourceDiagnostic>,
    ) -> Self {
        HubRefusal { diagnostics, ..self }
    }

    /// This frame with `error`, the refusal as it travels: what a hub that holds the refusal enum states through
    /// `error_enum!`'s `checked_error()`, so a screen that renders it shows [`Self::text`] byte for byte; `None` (a
    /// refusal that does not render back to its text) leaves the frame with none.
    #[must_use]
    pub fn with_error(self, error: Option<vike_errors::ErrorCode>) -> Self {
        HubRefusal { error: error.map(Box::new), ..self }
    }

    /// The frame of `refusal`: its shown id, its text and its code (`checked_error()`). A refusal whose code does not
    /// render back to its text is sent as [`RefusalHubLoop::Unrenderable`] under its id's number, with that frame's
    /// own code, so no frame ever leaves with words and no code; the caller logs the refusal it stands for (this
    /// crate links no tracing). Not used yet: the hubs move onto it with their PRs (3 to 6).
    pub fn of<E: vike_errors::ErrorEnum + vike_utility::errors::Declared + ?Sized>(
        refusal: &E,
    ) -> Self {
        let id = refusal.declared_id().unwrap_or_default();
        match refusal.checked_error() {
            Some(code) => HubRefusal::new(id, refusal).with_error(Some(code)),
            None => {
                let unrenderable =
                    RefusalHubLoop::Unrenderable { id: crate::catalog_id::number_of(id).0 };
                HubRefusal::new(unrenderable.id().word(), &unrenderable)
                    .with_error(unrenderable.checked_error())
            }
        }
    }
}

/// The frame as it goes on a wire that renders it from its code (SPEC_NO_TEXT §4; `#[serde(serialize_with =
/// "vike_hub_protocol::refusal::frame_without_text")]`, the tradehub's `Response::Refused`): one that carries its
/// `error` goes with its text EMPTY, the key kept so a positional reader keeps its places; one without goes whole.
///
/// # Errors
/// The serializer's own.
pub fn frame_without_text<S: serde::Serializer>(
    refusal: &HubRefusal,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if refusal.error.is_none() {
        return refusal.serialize(serializer);
    }
    HubRefusal { text: String::new(), ..refusal.clone() }.serialize(serializer)
}

/// The text alone: what a person reads, as the `Error` it replaces read.
impl fmt::Display for HubRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// A frame travels inside an `io::Error` too (an opener's refused open), so a reader can find its id by type.
impl std::error::Error for HubRefusal {}

/// A frame always has its id: what a carrier holding one shows (`vike_utility::errors`'s "A carrier shows ONE id").
impl vike_utility::errors::Declared for HubRefusal {
    fn declared_id(&self) -> Option<&str> {
        Some(&self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::{HubRefusal, RefusalHubLoop};

    /// A refusal whose code does not render back to its text (a hand `ErrorEnum`: a table declared here would join
    /// the generated catalog, which reads this file whole).
    struct Unfit;
    impl std::fmt::Display for Unfit {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("at Some(1.5)")
        }
    }
    impl vike_errors::ErrorEnum for Unfit {
        fn checked_error(&self) -> Option<vike_errors::ErrorCode> {
            None
        }
    }
    impl vike_utility::errors::Declared for Unfit {
        fn declared_id(&self) -> Option<&str> {
            Some("of.unfit")
        }
    }

    /// **`HubRefusal::of` never sends words without a code**: a refusal that renders back goes under its id with its
    /// text and code; one that does not goes as `Unrenderable` under its id's number, with that frame's own code. A
    /// frame with a code goes on a code-rendering wire with its text empty, one without whole.
    #[test]
    fn a_frame_of_a_refusal_carries_its_code_or_stands_aside() {
        let plain = RefusalHubLoop::ShareFull { share: 3 };
        let frame = HubRefusal::of(&plain);
        assert_eq!(
            (frame.id.as_str(), frame.text.clone()),
            ("hub.session.share_full", plain.to_string())
        );
        assert_eq!(frame.error.as_deref(), plain.checked_error().as_ref());
        assert!(frame.error.is_some());

        let unfit = HubRefusal::of(&Unfit);
        let number = crate::catalog_id::number_of("of.unfit").0;
        assert_eq!(unfit.id, "hub.refusal.unrenderable");
        assert_eq!(
            unfit.text,
            format!(
                "a refusal (#{number:x}) holds more than a frame carries, so it is sent without its words"
            )
        );
        assert_eq!(
            unfit.error.as_deref(),
            RefusalHubLoop::Unrenderable { id: number }.checked_error().as_ref()
        );
        assert!(unfit.error.is_some(), "the stand-in renders back");

        let wire = |frame: &HubRefusal| {
            let mut out = Vec::new();
            super::frame_without_text(frame, &mut serde_json::Serializer::new(&mut out))
                .expect("writes");
            String::from_utf8(out).expect("utf-8")
        };
        assert!(wire(&frame).contains(r#""text":"""#), "a frame with a code goes without its text");
        let bare = HubRefusal::new("of.unfit", Unfit);
        assert_eq!(wire(&bare), serde_json::to_string(&bare).expect("writes"));
    }
    use crate::access::{ACCESS_DENIED, CommandRoles, Role};
    use crate::auth::{Scope, VerbScope};

    /// The loop's three refusals, each under its id and in its words: a device's refusal names the roles that may, a
    /// shared key's the scope, and the re-check's text is the handshake's own coarse one.
    #[test]
    fn the_loop_refusals_name_who_may_under_one_id_each() {
        let save = CommandRoles::of_scope(VerbScope::Write, true);
        let above = RefusalHubLoop::above_role("SaveStrategyFile", save, Role::Reader);
        assert_eq!(
            above.to_string(),
            "SaveStrategyFile requires the role backtester, trader or admin; this connection holds the role reader"
        );
        let frame = HubRefusal::from(above.clone());
        assert_eq!((frame.id.as_str(), frame.text), ("hub.command.above_role", above.to_string()));
        let backfill = CommandRoles::of_scope(VerbScope::Write, false);
        assert_eq!(
            RefusalHubLoop::above_role("Backfill", backfill, Role::Backtester).to_string(),
            "Backfill requires the role trader or admin; this connection holds the role backtester"
        );
        let lane = CommandRoles::of_scope(VerbScope::Trade, false);
        assert_eq!(
            RefusalHubLoop::above_role("StrategyOpen", lane, Role::Admin).to_string(),
            "StrategyOpen requires a daemon's own key; this connection holds the role admin"
        );
        assert_eq!(
            RefusalHubLoop::above_scope("Backfill", VerbScope::Write, Scope::Read).to_string(),
            "Backfill requires the control scope; this connection holds the observe scope"
        );
        assert_eq!(RefusalHubLoop::AccessDenied.to_string(), ACCESS_DENIED);
        let undecodable = RefusalHubLoop::Undecodable { why: "eof".into() };
        assert_eq!(
            undecodable.rendered(),
            "error [hub.request.undecodable]: unrecognized/undecodable request: eof"
        );
        let full = RefusalHubLoop::ShareFull { share: 8 };
        assert_eq!(HubRefusal::from(full.clone()).id, "hub.session.share_full");
        let not_now = vike_utility::errors::FailureOutcome::NotNow;
        assert_eq!(full.id().failure_outcome(), not_now, "the door asks again");
    }

    /// The frame's bytes ARE the wire: `{id, text}` under each hub's `Refused` tag.
    #[test]
    fn the_frame_is_pinned_to_its_json_bytes() {
        let frame = HubRefusal::new("tradehub.starting", "starting: binance up");
        let bytes = r#"{"id":"tradehub.starting","text":"starting: binance up"}"#;
        assert_eq!(serde_json::to_string(&frame).unwrap(), bytes);
        assert_eq!(serde_json::from_str::<HubRefusal>(bytes).unwrap(), frame);
        assert_eq!(frame.to_string(), "starting: binance up");
    }

    /// **`error` is additive** (decision 0319): it rides after the text, an older reader (the frame as it was, `{id,
    /// text}`) reads the frame that carries it, and an error this build cannot read leaves the frame read, `None`.
    #[test]
    fn the_error_rides_beside_the_text_and_an_older_reader_reads_on() {
        #[derive(Debug, PartialEq, serde::Deserialize)]
        struct Older {
            id: String,
            text: String,
        }
        let code = vike_errors::ErrorCode::of(vike_errors::ErrorId(7), []);
        let frame = HubRefusal::new("tradehub.starting", "starting").with_error(Some(code));
        let bytes = r#"{"id":"tradehub.starting","text":"starting","error":{"id":7}}"#;
        assert_eq!(serde_json::to_string(&frame).unwrap(), bytes);
        assert_eq!(serde_json::from_str::<HubRefusal>(bytes).unwrap(), frame);
        let older = Older { id: "tradehub.starting".into(), text: "starting".into() };
        assert_eq!(serde_json::from_str::<Older>(bytes).unwrap(), older);
        let later = r#"{"id":"tradehub.starting","text":"starting","error":{"id":7,"params":[{"date":1}]}}"#;
        assert_eq!(
            serde_json::from_str::<HubRefusal>(later).unwrap(),
            HubRefusal::new("tradehub.starting", "starting")
        );
    }
}
