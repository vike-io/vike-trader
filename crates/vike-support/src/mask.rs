//! Masking one text part of a support bundle (decision 0306, verdict 5). Every text the bundle carries
//! goes through one [`Masker`] before it is zipped: the user's note, each log slice, the agent transcript,
//! the profile, the engine snapshot, the parts a door hands in, `processes.txt` and the manifest itself.
//! [`mask_text`] is the same masking with no credential value and no machine name handed in.
//!
//! **Secrets, always:**
//! - **By value**: every credential value the door read from its store (`crate::Options::secret_values`),
//!   of [`SHORTEST_SECRET_VALUE`] characters or more, its percent-encoded form and its JSON-escaped form,
//!   wherever it appears (`vike_model::secret::Secret::redact`, `***`). A shorter value would mask
//!   ordinary words.
//! - **By name**, the STRICT rule (`vike_venues::secret_names::matches_secret_rule`, never `is_secret`, which
//!   excuses a few names so `config show` stays readable): the value ASSIGNED to a name the rule calls
//!   secret (`NAME=value`, `name: value`, `"name":"value"`, `name = "value"`, a JSON-escaped
//!   `\"name\":\"value\"`; a dotted or hyphenated name is asked whole and by its last segment), and the
//!   user and password of a URL (`scheme://user:password@host`). This module spells no list of names.
//! - **By shape**, for a token no store holds: a Discord webhook's `/api/webhooks/<id>/<token>`, a
//!   Telegram `bot<id>:<token>`, the token after `Bearer` or `Basic`, a JWT (`eyJ….….…`), an EVM private
//!   key (`0x` and 64 hex digits), and a URL path segment or query value of [`SHORTEST_URL_TOKEN`]
//!   characters or more that mixes letters and digits. An e-mail address becomes `<email>`.
//!
//! **Addresses and identities, unless the user keeps them** (`--keep-addresses`): every IPv4 and IPv6
//! address but a loopback or an unspecified one (`127.0.0.1`, `::1`, `0.0.0.0` say nothing about the
//! machine, and they are how `processes.txt` tells which local process dialled), the host of a
//! `host:port` pair (`api.example.com:443`, a one-label `mybox:7001`), a `user@host`, an EVM wallet
//! address (`0x` and 40 hex digits) and an IBKR account number (`U`/`DU` and digits) become [`ADDRESS`]
//! or `<account>`; the user name in a `/home/<user>` or `\Users\<user>` path and the machine's own host
//! and user names (the `HOSTNAME`, `COMPUTERNAME`, `USERDOMAIN`, `USER`, `USERNAME`, `LOGNAME` values of the
//! environment the door handed in, and the OS's host name, `crate::Options::host_name`) become `<user>` or
//! [`ADDRESS`], and the venue account ids the door read (`crate::Options::account_ids`) `<account>`, each
//! as a whole word of [`SHORTEST_NAME`] characters or more, never `vike` itself and never a part inside a
//! `vike-…` program or file name (a name that opens one, a host `vike-sql5`, is masked). A port stays.
//!
//! ⚠ **What it cannot see**, stated rather than implied: a secret no store holds, with no name before it
//! and no known shape (a password typed into a note); a seed phrase (twelve or twenty-four words cannot
//! be told from prose without the BIP-39 word list, which this tree does not carry); a host name with
//! neither a port nor a user before it; and anything in a binary part (the journal's segments, which
//! `--without journal` leaves out).

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};

use vike_config::redact::REDACTED;
use vike_model::secret::Secret;
use vike_venues::secret_names::matches_secret_rule;

/// What a masked address is replaced by.
pub const ADDRESS: &str = "<address>";
const EMAIL: &str = "<email>";
const ACCOUNT: &str = "<account>";
const USER: &str = "<user>";

/// The shortest credential value masked wherever it appears.
pub(crate) const SHORTEST_SECRET_VALUE: usize = 8;

/// The shortest machine name or account id masked as a word: a shorter one would mask ordinary words.
/// A user's name inside a home path is masked whatever its length (`home_user`).
pub(crate) const SHORTEST_NAME: usize = 4;

/// The shortest URL path segment or query value read as a token.
pub(crate) const SHORTEST_URL_TOKEN: usize = 24;

/// `text` masked with no credential value and no machine name handed in: secrets by name and by shape,
/// and addresses too unless `keep_addresses` (the module doc says which). Masking a masked text changes
/// nothing.
pub fn mask_text(text: &str, keep_addresses: bool) -> String {
    Masker::new(&[], &[], &[], keep_addresses).mask(text)
}

/// The masking of one bundle: the door's credential values, the machine's names and the venue account
/// ids, the address choice.
pub(crate) struct Masker {
    /// Each credential value, its percent-encoded and its JSON-escaped form, longest first.
    secrets: Vec<Secret<String>>,
    /// The machine's host and user names and the venue account ids, and what each becomes.
    names: Vec<(String, &'static str)>,
    keep_addresses: bool,
}

impl Masker {
    pub(crate) fn new(
        secret_values: &[Secret<String>],
        env: &[(String, String)],
        account_ids: &[String],
        keep_addresses: bool,
    ) -> Self {
        let mut values = Vec::new();
        for secret in secret_values {
            let value = secret.expose().trim();
            if value.chars().count() >= SHORTEST_SECRET_VALUE {
                values.push(value.to_string());
                values.push(vike_utility::percent::percent_encode(value));
                // Inside a JSON string (a log line, the manifest): `"`, `\` and control bytes escaped.
                let json = serde_json::to_string(value).unwrap_or_default();
                if let Some(inner) = json.strip_prefix('"').and_then(|j| j.strip_suffix('"')) {
                    values.push(inner.to_string());
                }
            }
        }
        // Longest first, so a value inside a longer one cannot leave the longer one's rest behind.
        values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        let machine = env.iter().filter_map(|(name, value)| {
            let with = match name.to_ascii_uppercase().as_str() {
                "HOSTNAME" | "COMPUTERNAME" | "USERDOMAIN" => ADDRESS,
                "USER" | "USERNAME" | "LOGNAME" => USER,
                _ => return None,
            };
            Some((value.trim(), with))
        });
        let accounts = account_ids.iter().map(|id| (id.trim(), ACCOUNT));
        let mut names: Vec<(String, &'static str)> = machine
            .chain(accounts)
            .filter(|(value, _)| value.len() >= SHORTEST_NAME && *value != VIKE)
            .map(|(value, with)| (value.to_string(), with))
            .collect();
        names.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.cmp(b)));
        names.dedup();
        Masker { secrets: values.into_iter().map(Secret::new).collect(), names, keep_addresses }
    }

    /// The user chose `--keep-addresses`.
    pub(crate) fn keeps_addresses(&self) -> bool {
        self.keep_addresses
    }

    pub(crate) fn mask(&self, text: &str) -> String {
        let mut text = text.to_string();
        for secret in &self.secrets {
            text = secret.redact(&text);
        }
        let shapes = |b: &[u8], i| {
            webhook(b, i)
                .or_else(|| telegram(b, i))
                .or_else(|| after_bearer(b, i))
                .or_else(|| jwt(b, i))
                .or_else(|| hex_key(b, i, self.keep_addresses))
                .or_else(|| email(b, i))
        };
        let text = mask_assignments(&mask_url_tokens(&rewrite(&mask_userinfo(&text), shapes)));
        if self.keep_addresses {
            return text;
        }
        let mut text = rewrite(&text, |b, i| {
            user_at_host(b, i).or_else(|| account(b, i)).or_else(|| home_user(b, i))
        });
        for (name, with) in &self.names {
            text = replace_name(&text, name, with);
        }
        mask_host_ports(&mask_ips(&text))
    }
}

/// A claim on `text`: keep up to `.0`, replace `[.0, .1)` by `.2`.
type Span = (usize, usize, &'static str);

/// `text` rewritten left to right: at each byte `at` may claim a span starting there or later. Every
/// matcher starts and ends its span on an ASCII byte, so each cut is on a character boundary.
fn rewrite(text: &str, at: impl Fn(&[u8], usize) -> Option<Span>) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut i) = (0, 0);
    while i < b.len() {
        match at(b, i) {
            Some((from, end, with)) => {
                out.push_str(&text[copied..from]);
                out.push_str(with);
                (copied, i) = (end, end);
            }
            None => i += 1,
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// The end of the run of bytes `f` accepts from `from`.
fn run(b: &[u8], from: usize, f: impl Fn(u8) -> bool) -> usize {
    from + b[from.min(b.len())..].iter().take_while(|&&c| f(c)).count()
}

fn is_token_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

/// No letter or digit right before `i`.
fn starts_word(b: &[u8], i: usize) -> bool {
    i == 0 || !b[i - 1].is_ascii_alphanumeric()
}

/// `/api/webhooks/<id>/<token>` → `/api/webhooks/<redacted>`.
fn webhook(b: &[u8], i: usize) -> Option<Span> {
    const PATH: &[u8] = b"/api/webhooks/";
    if !b[i..].starts_with(PATH) {
        return None;
    }
    let id = i + PATH.len();
    let id_end = run(b, id, |c| c.is_ascii_digit());
    if id_end == id || b.get(id_end) != Some(&b'/') {
        return None;
    }
    let end = run(b, id_end + 1, is_token_byte);
    (end > id_end + 1).then_some((id, end, REDACTED))
}

/// `bot<id>:<token>` → `bot<redacted>`.
fn telegram(b: &[u8], i: usize) -> Option<Span> {
    if !b[i..].starts_with(b"bot") || !starts_word(b, i) {
        return None;
    }
    let id_end = run(b, i + 3, |c| c.is_ascii_digit());
    if id_end - (i + 3) < 5 || b.get(id_end) != Some(&b':') {
        return None;
    }
    let end = run(b, id_end + 1, is_token_byte);
    (end - (id_end + 1) >= 20).then_some((i + 3, end, REDACTED))
}

/// The token after `Bearer ` or `Basic ` (any case): eight characters or more, with a digit or a
/// base64 sign, so prose (`Basic setup`) keeps its words.
fn after_bearer(b: &[u8], i: usize) -> Option<Span> {
    if !starts_word(b, i) {
        return None;
    }
    let word = [b"bearer".as_slice(), b"basic"]
        .into_iter()
        .find(|w| b.get(i..i + w.len()).is_some_and(|s| s.eq_ignore_ascii_case(w)))?;
    let from = skip_blanks(b, i + word.len());
    if from == i + word.len() {
        return None;
    }
    let end = run(b, from, |c| c.is_ascii_alphanumeric() || b"._~+/=-".contains(&c));
    let token = &b[from..end];
    (token.len() >= 8 && token.iter().any(|c| c.is_ascii_digit() || b"+/=".contains(c)))
        .then_some((from, end, REDACTED))
}

/// A JWT: `eyJ` and three dot-separated base64url parts.
fn jwt(b: &[u8], i: usize) -> Option<Span> {
    if !b[i..].starts_with(b"eyJ") || (i > 0 && is_token_byte(b[i - 1])) {
        return None;
    }
    let mut end = i;
    for part in 0..3 {
        if part > 0 {
            if b.get(end) != Some(&b'.') {
                return None;
            }
            end += 1;
        }
        let next = run(b, end, is_token_byte);
        if next == end {
            return None;
        }
        end = next;
    }
    Some((i, end, REDACTED))
}

/// `0x` and 64 hex digits (an EVM private key) → `<redacted>`, always; `0x` and 40 (a wallet address) →
/// [`ADDRESS`] unless the addresses are kept.
fn hex_key(b: &[u8], i: usize, keep_addresses: bool) -> Option<Span> {
    if !(b[i..].starts_with(b"0x") || b[i..].starts_with(b"0X")) || !starts_word(b, i) {
        return None;
    }
    let end = run(b, i + 2, |c| c.is_ascii_hexdigit());
    if b.get(end).is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_') {
        return None;
    }
    match end - (i + 2) {
        64 => Some((i, end, REDACTED)),
        40 if !keep_addresses => Some((i, end, ADDRESS)),
        _ => None,
    }
}

/// `local@domain.tld` → `<email>`.
fn email(b: &[u8], i: usize) -> Option<Span> {
    let local = |c: u8| c.is_ascii_alphanumeric() || b"._%+-".contains(&c);
    if !local(b[i]) || (i > 0 && local(b[i - 1])) {
        return None;
    }
    let at = run(b, i, local);
    if b.get(at) != Some(&b'@') {
        return None;
    }
    let mut end = run(b, at + 1, |c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-');
    while end > at + 1 && b[end - 1] == b'.' {
        end -= 1;
    }
    is_host_name(std::str::from_utf8(&b[at + 1..end]).ok()?).then_some((i, end, EMAIL))
}

/// `user@host` (a host that starts with a letter, or an IPv4) → [`ADDRESS`]; never `vike-trader@2` (a log
/// slot) or `zip@0.6.6` (a version).
fn user_at_host(b: &[u8], i: usize) -> Option<Span> {
    let user = |c: u8| c.is_ascii_alphanumeric() || b"._-".contains(&c);
    if !user(b[i]) || (i > 0 && user(b[i - 1])) {
        return None;
    }
    let at = run(b, i, user);
    if b.get(at) != Some(&b'@') {
        return None;
    }
    let end = run(b, at + 1, |c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-');
    let host = std::str::from_utf8(&b[at + 1..end]).ok()?.trim_end_matches('.');
    let named = host.bytes().next().is_some_and(|c| c.is_ascii_alphabetic());
    (named || host.parse::<Ipv4Addr>().is_ok()).then_some((i, at + 1 + host.len(), ADDRESS))
}

/// An IBKR account number, `U` or `DU` and five to nine digits → `<account>`.
fn account(b: &[u8], i: usize) -> Option<Span> {
    if !starts_word(b, i) {
        return None;
    }
    let digits = if b[i..].starts_with(b"DU") {
        i + 2
    } else if b[i] == b'U' {
        i + 1
    } else {
        return None;
    };
    let end = run(b, digits, |c| c.is_ascii_digit());
    let bounded = !b.get(end).is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_');
    ((5..=9).contains(&(end - digits)) && bounded).then_some((i, end, ACCOUNT))
}

/// The user name of a `/home/<user>` or `\Users\<user>` path (any separators, any case) → `<user>`.
fn home_user(b: &[u8], i: usize) -> Option<Span> {
    let sep = |c: u8| c == b'/' || c == b'\\';
    if !sep(b[i]) || (i > 0 && sep(b[i - 1])) {
        return None;
    }
    let dir = run(b, i, sep);
    let dir_end = run(b, dir, |c| c.is_ascii_alphabetic());
    let name = &b[dir..dir_end];
    if !(name.eq_ignore_ascii_case(b"home") || name.eq_ignore_ascii_case(b"users")) {
        return None;
    }
    let from = run(b, dir_end, sep);
    if from == dir_end {
        return None;
    }
    let end = run(b, from, |c| !sep(c) && !c.is_ascii_whitespace() && !b"\"'<>:;,".contains(&c));
    (end > from).then_some((from, end, USER))
}

/// vike's own word: never masked as a name, or `vike's own processes` and every `vike-…` file name would
/// change.
const VIKE: &str = "vike";

/// Every occurrence of the name `word` with no letter, digit or `_` on either side → `with`, except one
/// inside a `vike-…` token that opens BEFORE it (a program or file name, `vike-tradehub.2026-11-25`): a
/// host called `tradehub` keeps `vike-tradehub` whole. A name that itself opens the token is the name, so
/// a host called `vike-sql5` is masked alone and in `vike-sql5-redis`, and `vike-tradehub` keeps its text.
/// Case-sensitive, so a host `VIKE` keeps `vike-desktop`.
fn replace_name(text: &str, word: &str, with: &str) -> String {
    let b = text.as_bytes();
    let word_byte = |c: Option<&u8>| c.is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_');
    let in_vike_token = |start: usize| {
        let from = start - b[..start].iter().rev().take_while(|&&c| is_token_byte(c)).count();
        from < start && b[from..].starts_with(b"vike-")
    };
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(at) = text[from..].find(word) {
        let (start, end) = (from + at, from + at + word.len());
        if !word_byte(start.checked_sub(1).and_then(|p| b.get(p)))
            && !word_byte(b.get(end))
            && !in_vike_token(start)
        {
            out.push_str(&text[copied..start]);
            out.push_str(with);
            copied = end;
        }
        from = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// Inside each URL, after its authority: a path segment or query value of [`SHORTEST_URL_TOKEN`]
/// characters or more that mixes letters and digits → `<redacted>` (an RPC key in a path, a token in a
/// query). Order ids (digits only) and words keep their text.
fn mask_url_tokens(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(at) = text[from..].find("://") {
        let start = from + at + 3;
        let url_end = start
            + text[start..]
                .find(|c: char| c.is_whitespace() || "\"'<>\\`".contains(c))
                .unwrap_or(text.len() - start);
        let mut i = start + text[start..url_end].find(['/', '?', '#']).unwrap_or(url_end - start);
        while i < url_end {
            if !is_token_byte(b[i]) {
                i += 1;
                continue;
            }
            let end = run(b, i, is_token_byte).min(url_end);
            let segment = &b[i..end];
            if segment.len() >= SHORTEST_URL_TOKEN
                && segment.iter().any(u8::is_ascii_digit)
                && segment.iter().any(u8::is_ascii_alphabetic)
            {
                out.push_str(&text[copied..i]);
                out.push_str(REDACTED);
                copied = end;
            }
            i = end;
        }
        from = url_end;
    }
    out.push_str(&text[copied..]);
    out
}

/// `scheme://user:password@host` → `scheme://<redacted>@host`.
fn mask_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let authority = tail
            .find(|c: char| c.is_whitespace() || "/?#\"'<>\\".contains(c))
            .unwrap_or(tail.len());
        rest = match tail[..authority].rfind('@') {
            Some(user_end) => {
                out.push_str(REDACTED);
                &tail[user_end..]
            }
            None => tail,
        };
    }
    out.push_str(rest);
    out
}

/// The value assigned to every name the strict rule calls secret → `<redacted>`.
fn mask_assignments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    // A log repeats its few keys on every line: ask the rule once per name.
    let mut secret: HashMap<&str, bool> = HashMap::new();
    let (mut copied, mut i) = (0, 0);
    while i < b.len() {
        if !is_name_byte(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_name_byte(b[i]) {
            i += 1;
        }
        let Some((from, to, quote_it)) = assigned_value(b, start, i) else { continue };
        let name = &text[start..i];
        if !*secret.entry(name).or_insert_with(|| names_a_secret(name)) {
            continue;
        }
        out.push_str(&text[copied..from]);
        out.push_str(if quote_it { "\"<redacted>\"" } else { REDACTED });
        (copied, i) = (to, to);
    }
    out.push_str(&text[copied..]);
    out
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')
}

/// The span of the value assigned to the name at `b[start..end]`, and whether a bare value replacing it
/// must be quoted (the name was a JSON key, so `"seed":42` stays JSON); `None` when no value follows.
fn assigned_value(b: &[u8], start: usize, end: usize) -> Option<(usize, usize, bool)> {
    let json_key = start > 0 && b[start - 1] == b'"' && b.get(end) == Some(&b'"');
    let mut at = end;
    if json_key {
        at += 1;
    } else if b[end..].starts_with(b"\\\"") {
        at += 2;
    }
    at = skip_blanks(b, at);
    let op = *b.get(at)?;
    // `==` is a comparison and `::` a path, never an assignment.
    if !matches!(op, b'=' | b':') || b.get(at + 1) == Some(&op) {
        return None;
    }
    at = skip_blanks(b, at + 1);
    match *b.get(at)? {
        b'"' => Some((at + 1, closing_quote(b, at + 1)?, false)),
        b'\'' => Some((at + 1, at + 1 + b[at + 1..].iter().position(|&c| c == b'\'')?, false)),
        b'\\' if b.get(at + 1) == Some(&b'"') => {
            let from = at + 2;
            Some((from, from + b[from..].windows(2).position(|w| w == b"\\\"")?, false))
        }
        b'{' | b'[' => None,
        _ => {
            let len = b[at..]
                .iter()
                .position(|&c| c.is_ascii_whitespace() || b",;&)}]\"'<>\\".contains(&c))
                .unwrap_or(b.len() - at);
            (len > 0).then_some((at, at + len, json_key))
        }
    }
}

fn skip_blanks(b: &[u8], mut at: usize) -> usize {
    while matches!(b.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    at
}

/// The index of the `"` closing a string opened before `from`, a `\"` skipped.
fn closing_quote(b: &[u8], mut at: usize) -> Option<usize> {
    while at < b.len() {
        match b[at] {
            b'\\' => at += 2,
            b'"' => return Some(at),
            _ => at += 1,
        }
    }
    None
}

/// The strict rule, asked of the whole name and of its last dotted segment, a hyphen read as `_`.
pub(crate) fn names_a_secret(name: &str) -> bool {
    let name = name.trim_matches(['.', '-']).replace('-', "_");
    !name.is_empty()
        && (matches_secret_rule(&name) || name.rsplit('.').next().is_some_and(matches_secret_rule))
}

/// Every IPv4 and IPv6 address but a loopback or an unspecified one → [`ADDRESS`]; a port stays.
fn mask_ips(text: &str) -> String {
    let b = text.as_bytes();
    let is_ip_byte = |c: u8| c.is_ascii_hexdigit() || c == b':' || c == b'.';
    let is_word_byte = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut i) = (0, 0);
    while i < b.len() {
        if !is_ip_byte(b[i]) {
            i += 1;
            continue;
        }
        let mut start = i;
        while i < b.len() && is_ip_byte(b[i]) {
            i += 1;
        }
        // `addr:203.0.113.7`: a single `:` separates a name from the address (a `::` opens an IPv6).
        if b[start] == b':' && b.get(start + 1) != Some(&b':') {
            start += 1;
        }
        let bounded = !(start > 0 && is_word_byte(b[start - 1]))
            && !b.get(i).is_some_and(|&c| is_word_byte(c));
        if let Some(len) = bounded.then(|| masked_ip_len(&text[start..i])).flatten() {
            out.push_str(&text[copied..start]);
            out.push_str(ADDRESS);
            copied = start + len;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// How much of `run` (a maximal run of hex digits, `:` and `.`) is an address to mask: all of it, all of
/// it but trailing punctuation, or the host of an `IPv4:port`.
fn masked_ip_len(run: &str) -> Option<usize> {
    if !run.contains(['.', ':']) {
        return None;
    }
    let trimmed = run.trim_end_matches(['.', ':']);
    if let Some(ip) = [run, trimmed].into_iter().find(|s| maskable_ip(s)) {
        return Some(ip.len());
    }
    let (host, port) = trimmed.rsplit_once(':')?;
    let is_port = (1..=5).contains(&port.len()) && port.bytes().all(|c| c.is_ascii_digit());
    (is_port && host.parse::<Ipv4Addr>().is_ok_and(maskable_v4)).then_some(host.len())
}

fn maskable_ip(s: &str) -> bool {
    if let Ok(v4) = s.parse::<Ipv4Addr>() {
        return maskable_v4(v4);
    }
    // A digit, so a word pair like `Bad::Add` is not read as an address.
    s.contains(':')
        && s.bytes().any(|c| c.is_ascii_digit())
        && s.parse::<Ipv6Addr>().is_ok_and(|v6| {
            !(v6.is_loopback() || v6.is_unspecified())
                && v6.to_ipv4_mapped().is_none_or(maskable_v4)
        })
}

fn maskable_v4(ip: Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_unspecified())
}

/// The host of every `host.domain:port` or one-label `host:port` (a port of two digits or more, so
/// `attempt:3` keeps its text) → [`ADDRESS`]; the port stays. Not `localhost`, not a path's file
/// (`src/lib.rs:42`) and not a `file:line:column`.
fn mask_host_ports(text: &str) -> String {
    let b = text.as_bytes();
    let is_host_byte = |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'-';
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut i) = (0, 0);
    while i < b.len() {
        if !is_host_byte(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_host_byte(b[i]) {
            i += 1;
        }
        let digits = b[(i + 1).min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
        let port_follows = b.get(i) == Some(&b':') && (1..=5).contains(&digits);
        let after_port = b.get(i + 1 + digits);
        let line_column = port_follows
            && after_port == Some(&b':')
            && b.get(i + 2 + digits).is_some_and(u8::is_ascii_digit);
        let in_a_path = start > 0
            && (b[start - 1] == b'_'
                || b[start - 1] == b'\\'
                || (b[start - 1] == b'/' && !(start > 1 && b[start - 2] == b'/')));
        let host = &text[start..i];
        let one_label = digits >= 2
            && !after_port.is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'.')
            && is_one_label_host(host);
        if port_follows && !line_column && !in_a_path && (is_host_name(host) || one_label) {
            out.push_str(&text[copied..start]);
            out.push_str(ADDRESS);
            copied = i;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Two labels or more, none empty, the last alphabetic (a top-level domain).
fn is_host_name(s: &str) -> bool {
    let mut labels = s.split('.');
    let last = labels.next_back().unwrap_or_default();
    s.contains('.')
        && labels.all(|l| !l.is_empty())
        && last.len() >= 2
        && last.bytes().all(|c| c.is_ascii_alphabetic())
}

/// One label of two characters or more, starting with a letter, never `localhost`.
fn is_one_label_host(s: &str) -> bool {
    s.len() >= 2
        && s.bytes().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        && !s.eq_ignore_ascii_case("localhost")
}

#[cfg(test)]
#[path = "mask_tests.rs"]
mod tests;
