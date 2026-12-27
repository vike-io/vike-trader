//! The `datahub` and `gatewayhub` rows of [`super::judge`]: the datahub's word on the gatewayhub, and a node
//! advertising another datahub than the one asked. The words of each row are in the parent's module doc.

use super::*;
use vike_hub_protocol::status::{FACT_CONNECTIONS, FACT_FETCHES_RUNNING, FACT_STREAM_SESSIONS};

/// What the rest of the report can say for the two hubs, which is what `hub_checks` may lean on and point at.
#[derive(Clone, Copy)]
pub(super) struct Beside {
    pub(super) door_answered: bool,
    /// A `gateway-link` row judges a lease here, or nothing here wants the gatewayhub at all.
    pub(super) needs_no_gatewayhub_row: bool,
    /// A `price-link` row reads the datahub from the tradehub's side.
    pub(super) price_link_reads: bool,
}
impl Beside {
    /// A door that gave no engine to judge: no other row speaks for either hub.
    pub(super) fn no_rows(door_answered: bool) -> Self {
        Self { door_answered, needs_no_gatewayhub_row: false, price_link_reads: false }
    }
}
/// `datahub` and `gatewayhub`: what the datahub says of the gatewayhub. The rule is to name the hop and never claim past
/// it, so what stands beside these rows decides two words:
///
/// * The door answered and the datahub cannot be dialled from here: UNKNOWN, because a tunnel not forwarded reads the same
///   as a dead daemon. It points at `price-link` only where that row reads the datahub (at least one dial holds a session).
///   With the door silent too, FAIL.
/// * The datahub cannot reach the gatewayhub, and a lease's `gateway-link` row judges the orders (links that are up prove
///   the daemon alive whatever the datahub's own hop says), or nothing here wants it: WARN `datahub DEGRADED`. Otherwise
///   nothing else can speak for it (a silent or a starting door, a pre-fold one, a box whose only engines are paper beside
///   an account that failed to start): FAIL `gatewayhub`.
///
/// A datahub too old to be asked, or one that refuses this box's key, is UNKNOWN and moves no verdict.
pub(super) fn hub_checks(hubs: Option<&HubLeg>, beside: Beside) -> Vec<Check> {
    let Some(HubLeg { addr, answer, datahub }) = hubs else { return Vec::new() };
    let answers = || {
        let own = datahub
            .as_ref()
            .map_or_else(String::new, |b| format!(": {}, build {}", up_words(b), b.build));
        Check::new(Status::Pass, "datahub", format!("answers at {addr}{own}"))
    };
    let gatewayhub = |status, detail: String| Check::new(status, "gatewayhub", detail);
    let on_its_box = box_status("vike-gatewayhub");
    match answer {
        DatahubAnswer::Refused(why) => vec![Check::new(
            Status::Unknown,
            "datahub",
            format!(
                "unknown: the datahub at {addr} refused this box ({why}), so the gatewayhub and datahub are not \
                 judged: this verb sees them only through the tradehub"
            ),
        )],
        DatahubAnswer::NoAnswer(why) if beside.door_answered => {
            let pointer = if beside.price_link_reads {
                ", and `price-link` is the tradehub's own reading of it"
            } else {
                ""
            };
            vec![Check::new(
                Status::Unknown,
                "datahub",
                format!(
                    "unknown: this client cannot dial the datahub at {addr}: {why}. A dead SSH forward reads the same \
                     as a dead daemon{pointer}. Ask: vike-trader backend ping --addr {addr}"
                ),
            )]
        }
        DatahubAnswer::NoAnswer(why) => vec![
            Check::new(
                Status::Fail,
                "datahub",
                format!("DATAHUB at {addr} does not answer: {why}"),
            ),
            gatewayhub(
                Status::Unknown,
                format!("unknown: no hub can see it. On its box: {on_its_box}"),
            ),
        ],
        DatahubAnswer::TooOld => vec![
            answers(),
            gatewayhub(
                Status::Unknown,
                format!(
                    "unknown (datahub too old): whether the gatewayhub is up, because this datahub does not offer \
                     to say. Ask, on its box: {on_its_box}"
                ),
            ),
        ],
        DatahubAnswer::Said(reply) => {
            let words = said(reply.error.as_deref().unwrap_or_default());
            let refusals = reply.list_refusals.iter().map(list_refusal_check);
            match &reply.status {
                Some(block) => {
                    let count =
                        |name| block.fact(name).map_or_else(|| "?".to_string(), |n| n.to_string());
                    [
                        answers(),
                        gatewayhub(
                            Status::Pass,
                            format!(
                                "{}, per the datahub ({} connection(s), {} stream session(s), {} fetch(es) running): \
                                 the daemon, and this row says nothing of any venue (build {})",
                                up_words(block),
                                count(FACT_CONNECTIONS),
                                count(FACT_STREAM_SESSIONS),
                                count(FACT_FETCHES_RUNNING),
                                block.build
                            ),
                        ),
                    ]
                    .into_iter()
                    .chain(refusals)
                    .collect()
                }
                None if reply.reached => [
                    answers(),
                    gatewayhub(
                        Status::Warn,
                        format!("it took the datahub's handshake and gave no report: {words}"),
                    ),
                ]
                .into_iter()
                .chain(refusals)
                .collect(),
                None if beside.door_answered && beside.needs_no_gatewayhub_row => vec![Check::new(
                    Status::Warn,
                    "datahub",
                    format!(
                        "DEGRADED: it serves the store, new venue data fails: {words}. Orders do not pass through it: \
                         `gateway-link` judges those"
                    ),
                )],
                None => vec![
                    answers(),
                    gatewayhub(Status::Fail, format!("the datahub cannot reach it: {words}")),
                ],
            }
        }
    }
}

/// How long a daemon has been up, in its status block's words (a daemon still starting says so).
fn up_words(block: &DaemonStatus) -> String {
    let up = if block.ready { "up" } else { "STARTING, up" };
    format!("{up} {}", span(block.uptime_ms))
}

/// `log-lines` of the datahub and of the gatewayhub, one row each (scope: the daemon), off each one's status block:
/// [`super::book::log_lines_check`]'s words for the tradehub's, its totals instead of its targets (a block names no
/// target). An ERROR in the last hour of the daemon's own clock is WARN, never FAIL; no block is UNKNOWN with the
/// command that reads the lines on the daemon's box. No row when the datahub was not asked, as [`hub_checks`].
pub(super) fn daemon_log_checks(hubs: Option<&HubLeg>) -> Vec<Check> {
    let Some(leg) = hubs else { return Vec::new() };
    let gatewayhub = match &leg.answer {
        DatahubAnswer::Said(reply) => reply.status.as_ref(),
        _ => None,
    };
    let datahub = leg.datahub.as_ref();
    [("datahub", datahub), ("gatewayhub", gatewayhub)]
        .into_iter()
        .map(|(daemon, block)| daemon_log_check(daemon, block).scope(daemon))
        .collect()
}

fn daemon_log_check(daemon: &str, block: Option<&DaemonStatus>) -> Check {
    let ask = box_log(&format!("-u vike-{daemon}"), " --since <boot> | grep ' ERROR '");
    let lines = block.and_then(|b| b.log_lines.map(|lines| (b, lines)));
    let Some((block, lines)) = lines else {
        let what = format!("the {daemon}'s ERROR and WARN lines since it started");
        return match block {
            // It answered and counts nothing (a process `vike_log::init` never ran in): said, never zero lines.
            Some(_) => unknown("log-lines", &what, &ask),
            // Down, unreachable or older than the verb: its own row says which.
            None => Check::new(
                Status::Unknown,
                "log-lines",
                format!(
                    "unknown: the {daemon} gave no status block (its own row says why). Ask: {ask}"
                ),
            ),
        };
    };
    let (errors, warnings) = (lines.errors, lines.warnings);
    if errors == 0 {
        let detail = format!("no ERROR line since the {daemon} started ({warnings} WARN)");
        return Check::new(Status::Pass, "log-lines", detail);
    }
    // The daemon's own clock on both sides: its start and its newest ERROR are stamped by the same process.
    let now = block.started_ms.saturating_add(i64::try_from(block.uptime_ms).unwrap_or(i64::MAX));
    let latest = lines.latest_error_ms;
    let ago = (latest > 0 && now >= latest).then(|| now - latest);
    let said = format!("{errors} ERROR line(s) since the {daemon} started ({warnings} WARN)");
    match ago {
        Some(ms) if ms >= super::book::RECENT_ERROR_MS => {
            let newest = span(u64::try_from(ms).unwrap_or(0));
            let detail =
                format!("{said}, none in the last hour (the newest {newest} before it answered)");
            Check::new(Status::Pass, "log-lines", detail)
        }
        _ => Check::new(
            Status::Warn,
            "log-lines",
            format!("{said}, the newest within the last hour: the count is rising"),
        )
        .items(vec![format!("read them: {ask}")]),
    }
}

/// `lists`, one row per venue whose last kept-list read the gatewayhub recorded as refused
/// (`vike_catalog::held_list::refusals`): WARN, the venue, when and the refusal in words (its id once, worded from its
/// number), and the command that reads it again. Nothing reads it again by itself (no timer), so the row stays until a
/// read succeeds.
fn list_refusal_check(refused: &vike_catalog::held_list::HeldListRefusal) -> Check {
    let venue = &refused.venue;
    let id = refused.refusal_id.map(vike_hub_protocol::catalog_id::word_of);
    let why = vike_utility::errors::render_refusal_or_text(id.as_deref(), &refused.why);
    Check::new(
        Status::Warn,
        "lists",
        format!(
            "{venue}: its instrument list was refused at {}: {why}. Read it again: \
             vike-trader data catalog refresh --venue {venue}",
            vike_model::time::epoch_ms_to_utc_timestamp(refused.at_ms),
        ),
    )
}
/// The two hub rows read the datahub at THIS client's `config.datahub_addr`, whatever `--node` says, so a node on another
/// box would be judged against the wrong hubs with nothing to show for it. A node that advertises another address says so.
/// UNKNOWN, no verdict: the advertisement is a dial address, and a tunnel to the right datahub differs from it too.
pub(super) fn foreign_datahub_check(
    features: Option<&[String]>,
    hubs: Option<&HubLeg>,
) -> Option<Check> {
    let advertised = advertised_datahub(features?)?;
    let addr = hubs?.addr.trim();
    (advertised != addr).then(|| {
        Check::new(
            Status::Unknown,
            "datahub",
            format!(
                "unknown: these rows asked the datahub at {addr}, this client's `config.datahub_addr`, and this node \
                 advertises {advertised}, so they may describe other hubs than this node's (a tunnel reads the same). \
                 Ask: vike-trader backend ping --addr {advertised}"
            ),
        )
    })
}
