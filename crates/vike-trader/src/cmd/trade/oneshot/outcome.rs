//! The look at the node's recent events after an acknowledged write: what answers it, and the bounded wait.

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_client::first_frame::is_node_frame;
use vike_client::hubkeys;
use vike_model::events::EventKind;
use vike_model::{OrderGroupKind, OrderGroupNote, OrderGroupVerdict, RefusalOrderGroup};
use vike_tradehub_client::TradehubCoreHandle;
use vike_tradehub_client::wire::{CommandWire, CoreSnapshotWire, RecentNoteWire};

use super::WriteContext;

#[cfg(test)]
use super::sent_order_client_id;

// ---- the look at the node's recent events, after a write the node acknowledged ----------------------
//
// ⚠ The node's Ack is for the COMMAND: it answers before the core acts, so a denial or a rejection
// shows up afterwards and only in the node's recent events (the REPL's `recent`): a line that names the
// order and carries no words, and its typed twin (`CoreSnapshotWire::recent_notes`: the event's kind, the
// order and the refusal's error), which is what the look reads (SPEC_NO_TEXT Q4); the words are put
// together here. Without this look a script that read `accepted` had no way to learn the order was
// refused a moment later.
// It runs AFTER the Ack (the command is sent, and its receipt printed, before anything below runs),
// never lengthens the send, and is cut off at [`OUTCOME_WAIT`] counted from the Ack, the observe
// connection's dial included. `--no-wait` skips it. It changes no exit code: a command the node
// accepted still exits `0` whatever event follows.

/// How long the look waits, in all, for the node's own word on a command it acknowledged.
const OUTCOME_WAIT: Duration = Duration::from_secs(2);

/// How often the look re-reads the frame the node pushes while it waits.
const OUTCOME_POLL: Duration = Duration::from_millis(50);

/// What the look says of a bracket or an order list sent to a node that publishes no typed note on a linked group
/// (`CoreSnapshotWire::group_notes` absent): its outcome is in its recent events only as words, which are not read.
const NODE_TOO_OLD: &str = "the node is too old to report a bracket's or an order list's outcome";

/// What the look says of a command answered by an order's events, sent to a node that publishes no typed twin of its
/// recent-events lines (`CoreSnapshotWire::recent_notes` absent): its lines' words are not read.
const NODE_TOO_OLD_FOR_ORDERS: &str = "the node is too old to report an order's outcome";

/// Which typed twins of the node's recent events, which of its own notes (or, for a bracket and an order list, which
/// of its typed group notes) answer ONE acknowledged command.
///
/// shortcut: a twin is matched by its order client id and kind alone, newest first, and a cancel takes no baseline;
/// an earlier cancel of the SAME id (or the same mass-cancel's note) still in the ring reads as this command's
/// answer. Upgrade by taking a cancel's baseline ([`Target::take_baseline`]) from a frame read before the send.
#[derive(Default)]
pub(super) struct Target {
    /// The order client id the twins name; empty for a command that has none.
    order_client_id: String,
    /// The event kinds that name [`Target::order_client_id`] and settle the command.
    kinds: &'static [EventKind],
    /// The core's typed notes that answer it, by catalog id and the params naming its scope ([`Says`]).
    says: Vec<Says>,
    /// A BRACKET or an ORDER LIST: answered by the node's typed note on it ([`OrderGroupNote`], [`Group::answers`]),
    /// never by the words of a line. `None` for every other command.
    group: Option<Group>,
    /// Whether the look needs the ring as it stood before the send ([`ring_now`]): a bracket, an order list and a
    /// combo, whose answers no id the client knew before the Ack tells from an earlier send's.
    pub(super) baseline: bool,
    /// The number of the newest group note the node had published when a bracket or an order list was sent
    /// ([`ring_now`]): only a note past it answers, for the reason [`Target::before`] gives.
    notes_before: u64,
    /// The number of the newest typed twin the node had published at the same read: only a twin past it answers. A
    /// bracket cannot tell its legs' twins from an earlier bracket's by an order client id, and a submit under an id
    /// the ring already names (an earlier order's `OrderFilled <id>`, the core refusing the reuse) would print that
    /// order's outcome.
    twins_before: u64,
}

/// A linked group the look waits on, as the node's typed notes name it.
struct Group {
    kind: OrderGroupKind,
    /// The venue the group was sent to: the core mints a BRACKET's three order client ids AFTER the Ack, so its notes
    /// are known by the venue (a bracket's legs are then the ids its refusal note names), and so is a group's refusal
    /// from before any leg id was taken (it names no leg).
    venue: String,
    /// An ORDER LIST's leg ids, minted by this client before the send: its notes are known by them.
    legs: Vec<String>,
}

impl Group {
    /// Whether `note` is the node's word on this group: a bracket's refusal or held exit on its venue; an order list's
    /// refusal naming exactly its legs, or one of its legs held; an order list's refusal that names no leg (refused
    /// before its ids were taken) on its venue. Only a note numbered past the send is asked ([`Target::notes_before`]),
    /// so a note naming no leg is never an earlier run's.
    fn answers(&self, note: &OrderGroupNote) -> bool {
        note.group == self.kind
            && match (self.kind, &note.verdict) {
                (OrderGroupKind::Bracket, _) => note.venue.word() == self.venue,
                (OrderGroupKind::OrderList, OrderGroupVerdict::RefusedWhole { .. })
                    if note.legs.is_empty() =>
                {
                    note.venue.word() == self.venue
                }
                (OrderGroupKind::OrderList, OrderGroupVerdict::RefusedWhole { .. }) => {
                    note.legs == self.legs
                }
                (OrderGroupKind::OrderList, OrderGroupVerdict::LegHeld) => {
                    note.legs.iter().any(|leg| self.legs.iter().any(|mine| leg == mine))
                }
            }
    }

    /// The group's legs, each in words ([`said`]): among the fresh `twins`, in ring order, a bracket's rejected legs
    /// (the `OrderRejected` twins of the ids its answering note names) or every twin naming an order list's leg; then
    /// each of its legs held, its note (`notes`, the fresh ones) rendered from the catalog. When an order list was
    /// refused whole, a leg the note names with no `OrderRejected` twin of its own (a list the venue refused whole, no
    /// leg its culprit, or a twin not in the ring yet) reads as refused with the list's reason; a refusal that names no
    /// leg (nothing was registered) adds none. PURE.
    fn legs(
        &self,
        node_key: vike_errors::HubKey,
        frame: &CoreSnapshotWire,
        twins: &[&RecentNoteWire],
        notes: &[&OrderGroupNote],
        answer: &OrderGroupNote,
    ) -> Vec<String> {
        // A twin's id is a key of the reader's table the frame was read into; a note's leg and this client's leg are
        // text, looked up in it (no insert: an id it does not hold is no twin's) and compared as keys.
        let sessions = vike_tradehub_client::observe_decode::reader_sessions();
        let names = |twin: &RecentNoteWire, leg: &str| {
            twin.order_client_id.is_some_and(|id| sessions.lookup(leg) == Some(id))
        };
        let leg_twins: Vec<&RecentNoteWire> = twins
            .iter()
            .copied()
            .filter(|twin| match self.kind {
                OrderGroupKind::Bracket => {
                    twin.event_kind() == Some(EventKind::OrderRejected)
                        && answer.legs.iter().any(|leg| names(twin, leg.as_str()))
                }
                OrderGroupKind::OrderList => self.legs.iter().any(|leg| names(twin, leg)),
            })
            .collect();
        let mut legs: Vec<String> =
            leg_twins.iter().map(|twin| said(node_key, frame, twin).1).collect();
        legs.extend(
            notes
                .iter()
                .filter(|n| n.verdict == OrderGroupVerdict::LegHeld && self.answers(n))
                .map(|n| n.to_string()),
        );
        if let (OrderGroupKind::OrderList, OrderGroupVerdict::RefusedWhole { refusal }) =
            (self.kind, &answer.verdict)
        {
            // the reason the core put on each leg's `OrderRejected`: the capability row's, else the refusal's words
            let reason = match refusal {
                RefusalOrderGroup::ListRefused { reason } => reason.clone(),
                other => other.to_string(),
            };
            for id in &answer.legs {
                let rejected = |twin: &&RecentNoteWire| {
                    twin.event_kind() == Some(EventKind::OrderRejected) && names(twin, id.as_str())
                };
                if !leg_twins.iter().any(rejected) {
                    legs.push(format!("OrderRejected {id} ({reason})"));
                }
            }
        }
        legs
    }
}

/// A typed note of the core's that answers a command (a `RecentLine::Runtime` twin, `RecentNoteWire::says`): one of
/// `words` (catalog ids), each text param of `params` saying the command's own scope (the order it named, its verb, its
/// venue). The core writes no words (the line is the id), so the look decides on these.
struct Says {
    words: Vec<&'static str>,
    params: Vec<(&'static str, String)>,
}

impl Says {
    /// Any of `words`, whatever its params.
    fn any(words: impl IntoIterator<Item = &'static str>) -> Self {
        Self { words: words.into_iter().collect(), params: Vec::new() }
    }

    /// [`Self::any`], its param `name` the text `value`.
    fn naming(mut self, name: &'static str, value: &str) -> Self {
        self.params.push((name, value.to_string()));
        self
    }

    /// Whether `code` is one of its notes, naming its scope.
    fn answers(&self, node_key: vike_errors::HubKey, code: &vike_errors::ErrorCode) -> bool {
        let Some(entry) = vike_errors_table::entry_of(node_key, code.id) else { return false };
        self.words.contains(&entry.word)
            && self
                .params
                .iter()
                .all(|(name, want)| text_param(entry, code, name).is_some_and(|got| *got == **want))
    }
}

/// The text param `name` of `code`, `entry` its row in the table: `None` when it names no such param or it is no text.
fn text_param(
    entry: &vike_errors_table::Entry,
    code: &vike_errors::ErrorCode,
    name: &str,
) -> Option<String> {
    let at = entry.params.iter().position(|p| *p == name)?;
    // a venue's or an enum value's code off the wire is worded by the vocabularies this process may not have met
    vike_model::teach_param_vocabularies();
    code.params().get(at)?.named()
}

/// `twin` in words: the refusal it carries (`RecentNoteWire::refusal_words`, else the error on `frame`'s order row), and
/// its line rendered from the twin as the REPL's `recent` and the MCP say it (`RecentNoteWire::said`),
/// `<kind> <order client id>` with that refusal in parentheses. An order's twin: the look reads no runtime note's
/// ([`seen_in`]). PURE.
fn said(
    node_key: vike_errors::HubKey,
    frame: &CoreSnapshotWire,
    twin: &RecentNoteWire,
) -> (Option<String>, String) {
    let sessions = vike_tradehub_client::observe_decode::reader_sessions();
    let line = twin.said(node_key, &sessions, &frame.orders).unwrap_or_else(|| {
        // an older node's fill twin carries no figures and its line is never guessed: the event and its order alone
        let id = twin.order_client_id.map(|id| sessions.render(id));
        let kind = twin.event_kind().map(|kind| kind.wire_tag());
        kind.zip(id).map(|(kind, id)| format!("{kind} {}", id.as_str())).unwrap_or_default()
    });
    (twin.refusal_words(node_key, &frame.orders), line)
}

impl Target {
    /// What to look for after `cmd`, or `None` for a command the look does not cover: the lifecycle
    /// words, a modify, and `flatten` (its close order is minted on the node, so no line names it).
    pub(super) fn of(cmd: &CommandWire) -> Option<Self> {
        // `OrderSubmitted` is left out on purpose: it says the order went to the venue, not what the
        // venue answered.
        const PLACED: &[EventKind] = &[
            EventKind::OrderAccepted,
            EventKind::OrderRejected,
            EventKind::OrderDenied,
            EventKind::OrderTriggered,
            EventKind::OrderPartiallyFilled,
            EventKind::OrderFilled,
            EventKind::Fill,
            EventKind::OrderCanceled,
            EventKind::OrderExpired,
        ];
        const CANCELLED: &[EventKind] = &[
            EventKind::OrderCanceled,
            EventKind::OrderCancelRejected,
            EventKind::OrderFilled,
            EventKind::OrderExpired,
        ];
        // The node's note that rows it holds were NOT cancelled (`vike-core`'s `report_unreached_rows`)
        // names its scope: the venue (with a symbol, `up to` a count), or the node.
        let unreached = |verb: &str, venue: Option<&str>| {
            vec![match venue {
                Some(venue) => Says::any([
                    "core.order.cancel.unreached_rows",
                    "core.order.cancel.unreached_rows_up_to",
                ])
                .naming("venue", venue)
                .naming("verb", verb),
                None => Says::any(["core.order.cancel.unreached_rows_node"]).naming("verb", verb),
            }]
        };
        match cmd {
            // The core's note for a submit it refuses after the Ack, its id already used or of the node's own space
            // (`vike_model::RefusalOrderClientId`, naming the id: `vike-core`'s `refusals.rs`), which writes no
            // `OrderRejected` (that would be the other order's). A capability preflight's refusal is the order's own
            // `OrderRejected <id>`, which stays the answer. Only notes new since the send count.
            CommandWire::Submit(o) => Some(Self {
                order_client_id: o.order_client_id.clone(),
                kinds: PLACED,
                says: vec![
                    Says::any(vike_model::RefusalOrderClientIdId::WORDS)
                        .naming("order", &o.order_client_id),
                ],
                ..Self::default()
            }),
            CommandWire::Cancel(order_client_id) => Some(Self {
                order_client_id: order_client_id.clone(),
                kinds: CANCELLED,
                ..Self::default()
            }),
            CommandWire::MassCancel { venue, .. } => {
                Some(Self { says: unreached("MassCancel", venue.as_deref()), ..Self::default() })
            }
            CommandWire::MarketExit { venue, .. } => Some(Self {
                says: unreached("MarketExit (its cancel leg)", venue.as_deref()),
                ..Self::default()
            }),
            // The core's typed notes on a bracket (`vike-core`'s `note_group`): REFUSED WHOLE (a leg the venue refuses,
            // or a stem in use) and each exit it HOLDS, on the bracket's venue.
            CommandWire::Bracket(b) => Some(Self {
                group: Some(Group {
                    kind: OrderGroupKind::Bracket,
                    venue: b.venue.clone(),
                    legs: Vec::new(),
                }),
                baseline: true,
                ..Self::default()
            }),
            // An order list's typed notes, by the ids this client minted: REFUSED WHOLE naming its legs, and each of
            // ITS legs the core HOLDS; by its venue, a REFUSED WHOLE from before the core took any id (naming none).
            CommandWire::OrderList(l) => Some(Self {
                group: Some(Group {
                    kind: OrderGroupKind::OrderList,
                    venue: l.venue.clone(),
                    legs: l.legs.iter().filter_map(|leg| leg.order_client_id.clone()).collect(),
                }),
                baseline: true,
                ..Self::default()
            }),
            // A combo: its one id (minted by this client before the send) settles the look as a submit's does, and so
            // does a core note about it that names no id (refused before its id was taken, `vike-core`'s
            // `lower_combo`; an account or an id refusal of the verb `combo`); only notes new since the send count
            // (`baseline`), so an earlier combo's note is never this one's answer. An older node wrote them in words
            // (`combo on <venue> REFUSED ...`), read by prefix.
            CommandWire::Combo(c) => Some(Self {
                order_client_id: c.order_client_id.clone().unwrap_or_default(),
                kinds: PLACED,
                says: vec![
                    Says::any([
                        "core.order.combo.refused",
                        "core.order.combo.order_id_in_use",
                        "core.order.combo.revalidation_failed",
                    ]),
                    Says::any(vike_model::RefusalOrderAccountId::WORDS).naming("verb", "combo"),
                    Says::any(vike_model::RefusalOrderClientIdId::WORDS).naming("verb", "combo"),
                ],
                baseline: true,
                ..Self::default()
            }),
            _ => None,
        }
    }

    /// Take what `frame` already held as the baseline: only a group note or a twin NEW since it answers
    /// ([`Target::notes_before`], [`Target::twins_before`]).
    pub(super) fn take_baseline(&mut self, frame: &CoreSnapshotWire) {
        self.notes_before =
            frame.group_notes.iter().flatten().map(|n| n.sequence).max().unwrap_or(0);
        self.twins_before =
            frame.recent_notes.iter().flatten().map(|n| n.sequence).max().unwrap_or(0);
    }
}

/// What answered the command: its kind, the refusal it carries in words (if any) and its line in words ([`said`]).
struct Seen {
    kind: String,
    reason: Option<String>,
    line: String,
    /// A bracket's or an order list's legs ([`Group::legs`]): the lines that carry its order client ids. Empty for
    /// every other command.
    legs: Vec<String>,
}

/// The NEWEST thing in `frame` that answers `target`. PURE.
///
/// A bracket or an order list is answered by the newest of the frame's group notes ([`Group::answers`]) numbered past
/// [`Target::notes_before`], reported as kind `note` with the note rendered from the catalog. Every other command by
/// the newest typed twin of its recent events (`CoreSnapshotWire::recent_notes`, oldest first as the node sends them)
/// numbered past [`Target::twins_before`] that names its order with one of its kinds, put into words here ([`said`]);
/// else by the newest runtime note's twin that answers it ([`Says::answers`]: its id and the params naming its scope),
/// reported as kind `note` in the catalog's words. No line is read (protocol 6 carries none), and no event line is
/// parsed.
fn seen_in(
    node_key: vike_errors::HubKey,
    frame: &CoreSnapshotWire,
    target: &Target,
) -> Option<Seen> {
    let twins: Vec<&RecentNoteWire> =
        frame.recent_notes.iter().flatten().filter(|n| n.sequence > target.twins_before).collect();
    if let Some(group) = &target.group {
        let notes: Vec<&OrderGroupNote> = frame
            .group_notes
            .iter()
            .flatten()
            .filter(|n| n.sequence > target.notes_before)
            .collect();
        let answer = notes.iter().rev().find(|n| group.answers(n))?;
        let line = answer.to_string();
        return Some(Seen {
            kind: "note".to_string(),
            reason: Some(line.clone()),
            line,
            legs: group.legs(node_key, frame, &twins, &notes, answer),
        });
    }
    // The target's id is the command's text, looked up once in the reader's table the frame was read into (no
    // insert: an id it does not hold names no twin) and compared with each twin's key.
    let wanted = (!target.order_client_id.is_empty())
        .then(|| {
            vike_tradehub_client::observe_decode::reader_sessions().lookup(&target.order_client_id)
        })
        .flatten();
    let answer = twins.iter().rev().find_map(|twin| {
        let kind = twin.event_kind().filter(|kind| target.kinds.contains(kind))?;
        let named = wanted.is_some() && twin.order_client_id == wanted;
        named.then_some((twin, kind))
    });
    if let Some((twin, kind)) = answer {
        let (reason, line) = said(node_key, frame, twin);
        return Some(Seen { kind: kind.wire_tag().to_string(), reason, line, legs: Vec::new() });
    }
    let note = twins.iter().rev().find_map(|twin| {
        let code = twin.says.as_ref()?.code();
        target.says.iter().any(|says| says.answers(node_key, &code)).then_some(code)
    });
    let line = vike_errors_table::words_of(node_key, &note?);
    Some(Seen { kind: "note".to_string(), reason: Some(line.clone()), line, legs: Vec::new() })
}

/// The node's frame as it stands NOW, for a bracket's, an order list's or a combo's baseline
/// ([`Target::take_baseline`]). `None` when it cannot be read (no observe key, no connection): the look then says so
/// itself.
pub(super) fn ring_now(ctx: &WriteContext<'_>) -> Option<Arc<CoreSnapshotWire>> {
    let (key, _) = ctx.keys.observe()?;
    let dial = vike_client::resolved::hub_dial(&ctx.node, ctx.keys.hub_proxy());
    super::connect_observe(&dial, key, ctx.keys.patience().observe_stall)
        .ok()
        .map(|(_observe, snap)| snap)
}

/// Re-read the node's frame (`read` returns the one in hand) until it answers `target` or `deadline` passes. The read
/// is a closure so a test can play the node. `Err`, said at the node's first frame (the client's own placeholder
/// before it, which no node sent, is waited past): [`NODE_TOO_OLD`], a bracket or an order list sent to a node whose
/// frame carries no group notes; [`NODE_TOO_OLD_FOR_ORDERS`], a command answered by its order's events sent to one
/// whose frame carries no typed twins.
fn wait_for_outcome(
    node_key: vike_errors::HubKey,
    mut read: impl FnMut() -> Arc<CoreSnapshotWire>,
    target: &Target,
    deadline: Instant,
    poll: Duration,
) -> Result<Option<Seen>, &'static str> {
    loop {
        let frame = read();
        if is_node_frame(&frame) {
            if target.group.is_some() && frame.group_notes.is_none() {
                return Err(NODE_TOO_OLD);
            }
            if !target.order_client_id.is_empty() && frame.recent_notes.is_none() {
                return Err(NODE_TOO_OLD_FOR_ORDERS);
            }
        }
        if let Some(seen) = seen_in(node_key, &frame, target) {
            return Ok(Some(seen));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(poll.min(left));
    }
}

/// What the look found, and how long it took.
pub(super) struct Look {
    event: Option<Seen>,
    /// Why the node's recent events could not be read at all (no observe key, no connection), or a group's outcome
    /// not at all ([`NODE_TOO_OLD`]).
    unavailable: Option<String>,
    waited: Duration,
}

impl Look {
    /// The human line: `outcome: <kind> (<reason>)`, or that nothing was seen and where to look.
    pub(super) fn line(&self) -> String {
        match (&self.event, &self.unavailable) {
            (Some(Seen { kind, reason: Some(why), .. }), _) => format!("outcome: {kind} ({why})"),
            (Some(Seen { kind, .. }), _) => format!("outcome: {kind}"),
            (None, Some(why)) => format!("outcome: not seen ({why}; look at recent)"),
            (None, None) => {
                format!("outcome: not seen within {} s (look at recent)", OUTCOME_WAIT.as_secs())
            }
        }
    }

    /// A bracket's or an order list's legs, one ring line each (empty for every other command and when none was seen).
    pub(super) fn legs(&self) -> &[String] {
        match &self.event {
            Some(seen) => seen.legs.as_slice(),
            None => &[],
        }
    }

    /// The `--json` additions: `node_event` (the line's kind, reason and text, or `null`; a bracket's
    /// also `legs`, the lines that carry its order client ids) and `waited_ms`, plus `unavailable` when the
    /// events could not be read. ⚠ NOT named `outcome`: that key already holds the string
    /// `accepted`, which scripts read.
    pub(super) fn add_to(&self, doc: &mut serde_json::Value) {
        doc["node_event"] = match &self.event {
            Some(Seen { kind, reason, line, legs }) => {
                let mut event = serde_json::json!({ "kind": kind, "reason": reason, "line": line });
                if !legs.is_empty() {
                    event["legs"] = serde_json::json!(legs);
                }
                event
            }
            None => serde_json::Value::Null,
        };
        doc["waited_ms"] = serde_json::json!(u64::try_from(self.waited.as_millis()).unwrap_or(0));
        if let Some(why) = &self.unavailable {
            doc["unavailable"] = serde_json::json!(why);
        }
    }
}

/// Look for the node's own word on the command it just acknowledged: dial the OBSERVE side, re-read
/// its pushed frame and stop at the first answer [`seen_in`] takes, or at [`OUTCOME_WAIT`].
///
/// The dial and the reads run on a thread of their own so a node that accepts the connection and
/// then says nothing cannot hold this process past the bound; the thread is left behind, and ends
/// with the process.
pub(super) fn look_for_outcome(ctx: &WriteContext<'_>, target: Target) -> Look {
    let started = Instant::now();
    let deadline = started + OUTCOME_WAIT;
    let mut look = Look { event: None, unavailable: None, waited: Duration::ZERO };
    if ctx.keys.observe().is_none() {
        look.unavailable =
            Some(format!("no {} to read the node's recent events with", hubkeys::DEVICE_KEY_WORDS));
        return look;
    }
    let (node, keys, stall) =
        (ctx.node.clone(), ctx.keys.clone(), ctx.keys.patience().observe_stall);
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("outcome-look".to_string()).spawn(move || {
        let Some((key, _)) = keys.observe() else { return };
        let dial = vike_client::resolved::hub_dial(&node, keys.hub_proxy());
        let node_key = vike_tradehub_client::node_words::node_key(&dial.target);
        let found =
            TradehubCoreHandle::connect_with_read_timeout(&dial, key, stall).map(|observe| {
                wait_for_outcome(node_key, || observe.snapshot(), &target, deadline, OUTCOME_POLL)
            });
        let _ = tx.send(found.map_err(|e| e.to_string()));
    });
    match spawned {
        Err(e) => look.unavailable = Some(format!("cannot start the look: {e}")),
        Ok(_) => match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Ok(Ok(event))) => look.event = event,
            Ok(Ok(Err(too_old))) => look.unavailable = Some(too_old.to_string()),
            Ok(Err(why)) => {
                look.unavailable = Some(format!("cannot read the node's recent events: {why}"))
            }
            // A timeout is silence: nothing answered in time, a hung dial included.
            Err(_) => {}
        },
    }
    look.waited = started.elapsed();
    look
}

#[path = "outcome_look_tests.rs"]
#[cfg(test)]
mod outcome_look_tests;
