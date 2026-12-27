//! The `data realtime record` grammar — the verb roster, the subscription spec and the post-parse
//! rules over what `clap` read.

use vike_model::StreamLabel;

use super::{Args, COMMAND, RecordFlags, RecordVerb, Render, Spec, Verb, What};
use crate::refusals::RefusalCliDataPlane;

// ─── the vocabulary ──────────────────────────────────────────────────────────────────────────────

/// Every verb, in the order `--help` lists them — and the roster the unknown-verb refusal RENDERS
/// rather than restates, `crate::cmd::data::realtime`'s `VERBS` rule one rung down.
pub(super) const VERBS: &[Verb] = &[Verb::Ls, Verb::Add, Verb::Rm];

/// The roster as the unknown-verb refusal renders it.
fn verb_roster() -> String {
    VERBS.iter().map(|v| v.as_str()).collect::<Vec<_>>().join(" | ")
}

/// The word `record` does NOT have, and what to say when it is typed: `--lane` is the one an operator
/// reaches for — see the parent module's doc, ruling 1.
fn lane_refusal() -> String {
    format!(
        "`--lane` is not part of the `{COMMAND}` grammar: a subscription chooses its streams with \
         `--stream` (e.g. `{COMMAND} add binance:ETHUSDT.P --stream trades,depth`), and `--lane` in this \
         same group already names what a viewer watches (`data realtime watch --lane`)"
    )
}

/// `--stream`'s value: comma-separated stream words, each once, returned in `StreamLabel`'s order (the order the
/// recorder subscribes in, so two spellings of one set store one row).
pub(super) fn parse_streams(raw: &str) -> Result<Vec<StreamLabel>, String> {
    let known = || StreamLabel::WORDS.join(", ");
    let mut streams: Vec<StreamLabel> = Vec::new();
    for word in raw.split(',').map(str::trim) {
        if word.is_empty() {
            return Err(RefusalCliDataPlane::RecordStreamEmpty { known: known() }.rendered());
        }
        let Some(stream) = StreamLabel::from_word(word) else {
            let word = word.to_string();
            return Err(
                RefusalCliDataPlane::RecordStreamUnknown { word, known: known() }.rendered()
            );
        };
        if streams.contains(&stream) {
            return Err(RefusalCliDataPlane::RecordStreamTwice { stream: stream.word() }.rendered());
        }
        streams.push(stream);
    }
    streams.sort();
    Ok(streams)
}

/// The `--addr` refusal — ruling 3, in the shape this group already uses for a designed-and-unbuilt
/// thing: named, with what it is waiting on, never "unknown option".
fn remote_refusal() -> String {
    format!(
        "`--addr` is designed and not built on `{COMMAND}`: this verb edits the SUBSCRIPTION ROWS \
         in THIS box's settings database, and reaching another box's rows needs wire verbs \
         `vike_datahub_client::proto::Request` has no arm of \
         (docs/decisions/0081-a-recorded-subscription-is-a-write-verb.md classifies them Write, so \
         they will need the trader role on that box's access list). Run this verb ON the box \
         whose daemon records. ⚠ The address \
         is still USED — the venue check dials the configured datahub read-only — it simply cannot \
         be redirected by this flag yet"
    )
}

// ─── the spec ────────────────────────────────────────────────────────────────────────────────────

/// Parse this group's positional.
///
/// ⚠ **`@` MEANS A FAMILY HERE, and one module up it deliberately means nothing.**
/// `crate::cmd::data::realtime`'s `parse_key` reads the second part as a SYMBOL whatever it starts
/// with, because hyperliquid spells real instruments that way (`@107`) and that verb hands the
/// symbol to a venue VERBATIM. This grammar is the opposite: `family` is a COLUMN on the row being
/// written, so the marker has to be readable. The two parsers therefore cannot be shared, and that
/// is a property of the two nouns rather than duplication to be cleaned up — a subscription is a
/// stored selection and a live key is a wire address.
///
/// ⚠ The VENUE is not validated against a roster here. The recordable set is a per-BUILD fact about
/// a remote process ([`probe_venue`] is what asks it), and a roster in this binary would be the
/// thing the surface design's §7.1 says this grammar must not carry.
pub(super) fn parse_spec(raw: &str) -> Result<Spec, String> {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() == 3 {
        return Err(format!(
            "'{raw}' names a SERIES, not a subscription — the third part is a bar INTERVAL, and a \
             recorder subscription has none: it records the venue's own streams rather than a \
             resampled grid. `{COMMAND} add VENUE:SYMBOL` or `{COMMAND} add VENUE:@GROUP`"
        ));
    }
    if parts.len() != 2 || parts.iter().any(|p| p.trim().is_empty()) {
        return Err(format!(
            "'{raw}' is not VENUE:SYMBOL or VENUE:@GROUP — two non-empty parts, e.g. \
             binance:BTCUSDT.P or polymarket:@btc-updown-5m. The `@` marks a whole market GROUP, \
             recorded as ONE grouped series"
        ));
    }
    let venue = parts[0].trim();
    check_token("the venue", venue)?;
    let second = parts[1].trim();
    let what = match second.strip_prefix('@') {
        Some(family) => {
            if family.is_empty() {
                return Err(format!(
                    "'{raw}' names an EMPTY group — `@` is the marker and the group name follows \
                     it, e.g. polymarket:@btc-updown-5m"
                ));
            }
            check_token("the group", family)?;
            What::Family(family.to_string())
        }
        None => {
            check_token("the symbol", second)?;
            What::Symbol(second.to_string())
        }
    };
    Ok(Spec { venue: venue.to_string(), what })
}

/// The one shape check every part of a spec gets: no whitespace, no control characters, no comma.
///
/// ⚠ Narrow ON PURPOSE. A venue's own symbol spelling is the venue's business and this row is
/// handed to `vike_datahub::recording::build_recording_feed` verbatim, so anything that could be a
/// real spelling is admitted. What is refused is the two shapes that are always a typo here: a token
/// with whitespace in it (a shell quoting mistake) and a token with a COMMA in it (a TOML array
/// separator typed INSIDE one element — `add binance:BTCUSDT,ETHUSDT` is two subscriptions, and
/// storing it as one symbol would record a market that does not exist while reading correctly in
/// `ls`).
fn check_token(what: &str, token: &str) -> Result<(), String> {
    if token.is_empty() {
        return Err(format!("{what} is empty"));
    }
    if let Some(bad) = token.chars().find(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{what} ('{token}') contains {bad:?}, which no venue spells — that is a shell quoting \
             mistake rather than a name"
        ));
    }
    if token.contains(',') {
        return Err(format!(
            "{what} ('{token}') contains a comma. A subscription names ONE symbol or ONE group; \
             two symbols are two `add` runs, and storing the pair as one name would record a \
             market that does not exist while reading correctly in `{COMMAND} ls`"
        ));
    }
    Ok(())
}

// ─── the parsed line ─────────────────────────────────────────────────────────────────────────────

/// What `clap` read, resolved into the group's [`Args`]: the verb, then the post-parse rules every
/// verb shares.
pub(super) fn args_of(
    verb: &RecordVerb,
    configured_address: Option<&str>,
    hub_proxy: Option<std::net::SocketAddr>,
) -> Result<Args, String> {
    let (verb, flags) = match verb {
        RecordVerb::Ls(f) => (Verb::Ls, f),
        RecordVerb::Add(f) => (Verb::Add, f),
        RecordVerb::Rm(f) => (Verb::Rm, f),
        RecordVerb::Other(words) => return Err(refuse_a_non_verb(words)),
    };
    flags.args_for(verb, configured_address, hub_proxy)
}

/// What a word that is none of the three verbs is told.
fn refuse_a_non_verb(words: &[String]) -> String {
    match words.first().map(String::as_str).unwrap_or_default() {
        // The verb §7 named and the owner deleted, refused BY NAME rather than as unknown: its
        // columns are folded into `ls`, and the word is RESERVED because the real `status` —
        // configured and producing NOTHING — can only come from the daemon's in-process liveness,
        // which is a decision rather than an implementation detail.
        "status" => format!(
            "`{COMMAND} status` does not exist, and its columns are on `{COMMAND} ls`: the \
             rows are what this box is CONFIGURED to record, and a row is all the store can \
             answer for. The other question — configured and producing NOTHING — needs the \
             daemon's in-process liveness, which no wire verb serves; `data realtime status` \
             is one token away and is an ADVERTISEMENT of the live market-data plane rather \
             than a probe of either"
        ),
        other => format!("unknown `{COMMAND}` verb '{other}' ({})", verb_roster()),
    }
}

impl RecordFlags {
    /// Resolve `clap`'s raw flags for one verb. PURE — no I/O, no socket, no store.
    ///
    /// ⚠ Every flag is accepted by `clap` for every verb and refused PER VERB here, which is the
    /// discipline `crate::cmd::data` and `crate::cmd::data::realtime` both follow: an inapplicable
    /// flag is named in a message saying which verb it DOES belong to, where an unknown-option
    /// error would tell an operator the flag does not exist — which is false.
    fn args_for(
        &self,
        verb: Verb,
        configured_address: Option<&str>,
        hub_proxy: Option<std::net::SocketAddr>,
    ) -> Result<Args, String> {
        let profile = self.profile.clone();
        let profiles = self.profiles;
        let note = self.note.clone();
        let ord = self.ord.as_deref().map(parse_ord).transpose()?;
        let dry_run = self.dry_run;
        let render = self.format.as_deref().map(parse_render).transpose()?;
        let json_flag = self.json;

        // The word an operator will reach for, answered with the one this group has.
        if self.lane.is_some() {
            return Err(lane_refusal());
        }
        let streams = self.stream.as_deref().map(parse_streams).transpose()?;

        let positional = match self.spec.as_slice() {
            [] => None,
            [only] => Some(only.clone()),
            [already, spec, ..] => {
                return Err(format!(
                    "unexpected extra argument '{spec}' (the spec is already '{already}'); `{}` \
                     takes ONE subscription — a second is a second run",
                    verb.as_str()
                ));
            }
        };

        // ⚠ CONSUMED and then refused, rather than left to the unknown-option catch-all: the
        // flag is real, it is the established route switch on this plane, and it is the half of
        // this design that is not built. Its VALUE is read first so a trailing `--addr` with
        // nothing after it still reports the ordinary dangling-flag error.
        if self.addr.is_some() {
            return Err(remote_refusal());
        }

        // ⚠ `--json` IS `--format json`, so the two can disagree in exactly one way and the
        // contradiction is REFUSED rather than resolved — the rule both sibling groups follow.
        let render = match (render, json_flag) {
            (Some(Render::Table), true) => {
                return Err(
                    "--json and --format table ask for two different renderings. `--json` IS \
                            `--format json` — pass one"
                        .to_string(),
                );
            }
            (Some(r), _) => Some(r),
            (None, true) => Some(Render::Json),
            (None, false) => None,
        };

        let spec = match (verb, positional) {
            (Verb::Ls, Some(raw)) => {
                return Err(format!(
                    "`{COMMAND} ls` takes no positional argument ('{raw}') — it prints the whole \
                     subscription set, which is the only thing the rows can answer for. To choose a \
                     PROFILE, `--profile NAME`"
                ));
            }
            (Verb::Ls, None) => None,
            (_, Some(raw)) => Some(parse_spec(&raw)?),
            (v, None) => {
                return Err(format!(
                    "`{COMMAND} {}` needs a subscription: VENUE:SYMBOL or VENUE:@GROUP (e.g. \
                     binance:BTCUSDT.P, polymarket:@btc-updown-5m). `{COMMAND} ls` is what is stored \
                     today",
                    v.as_str()
                ));
            }
        };

        for (flag, given, belongs) in [
            ("--profiles", profiles, Verb::Ls),
            ("--note", note.is_some(), Verb::Add),
            ("--stream", streams.is_some(), Verb::Add),
            ("--ord", ord.is_some(), Verb::Rm),
        ] {
            if given && verb != belongs {
                return Err(format!(
                    "{flag} does not apply to `{}` — it belongs to `{COMMAND} {}`",
                    verb.as_str(),
                    belongs.as_str()
                ));
            }
        }
        if dry_run && !verb.writes() {
            return Err(format!(
                "--dry-run does not apply to `{}`, which writes nothing in the first place",
                verb.as_str()
            ));
        }
        if render.is_some() && verb.writes() {
            return Err(format!(
                "--format/--json do not apply to `{}`: it reports what it WROTE, and that report is \
                 prose an operator has to read — including the disclosure that a row takes effect at \
                 the daemon's next restart. `{COMMAND} ls --format json` is the machine form of the \
                 subscription set",
                verb.as_str()
            ));
        }
        if profiles && profile.is_some() {
            return Err(
                "--profiles and --profile ask opposite questions: one LISTS the profiles and \
                        the other SELECTS one. Pass one"
                    .to_string(),
            );
        }

        Ok(Args {
            verb,
            spec,
            profile,
            profiles,
            note,
            streams,
            ord,
            dry_run,
            render,
            // `--addr` is refused above: the recorder's datahub is the configured one.
            addr: vike_client::resolved::datahub_dial_address(None, configured_address),
            hub_proxy,
        })
    }
}

/// `--ord`'s value: which candidate row, when a SPEC matches more than one.
fn parse_ord(raw: &str) -> Result<i64, String> {
    let n: i64 = raw
        .trim()
        .parse()
        .map_err(|_| format!("--ord {raw:?} is not a whole number — it names a row's `ord`"))?;
    if n < 0 {
        return Err(format!(
            "--ord {raw:?} is negative, and no stored row carries a negative ord — `{COMMAND} ls` \
             prints the ords that exist"
        ));
    }
    Ok(n)
}

/// Parse a `--format` value into the axis.
fn parse_render(value: &str) -> Result<Render, String> {
    match value {
        "table" => Ok(Render::Table),
        "json" => Ok(Render::Json),
        "" => Err("--format was given an EMPTY value. Name `table` or `json`.".to_string()),
        "jsonl" => {
            Err("`--format jsonl` does not apply here: this verb answers ONE question about \
                        ONE box's stored subscription set, and the rows are part of that answer \
                        rather than a stream of their own. `--format json` is the machine form"
                .to_string())
        }
        other => Err(format!("unknown `--format {other}` (table | json)")),
    }
}
