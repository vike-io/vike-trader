//! **The cTrader one-time OAuth sign-in**: print the authorize URL, take the browser's `?code=...`
//! redirect, exchange the code for a [`crate::transport::oauth::Token`] IN THE SAME PROCESS, and
//! write the grant into the credential store as the named ACCOUNT's `ACCESS_TOKEN` /
//! `REFRESH_TOKEN` fields. Nothing else holds it: no token file, no copy on the terminal. The
//! authorize and token URLs are built on the account's tier's `ctrader <type> login rest` row of the
//! same settings database's `venue_url` table ([`oauth_base_of`], decision 0265).
//!
//! # Two doors, one body
//!
//! [`run`] is the whole tool, behind this crate's `authorize` feature (it links `clap`). A RELEASE
//! reaches it as `vike-backend ctrader-authorize` (the multicall row, through
//! `vike_gatewayhub::ctrader_authorize_cli`, whose `ctrader-authorize` feature turns `authorize` on);
//! a source build also has the `ctrader_authorize` bin
//! (`crates/bridges/ctrader/src/bin/ctrader_authorize.rs`), a shim over the same function. The
//! caller hands the name the messages print and the ONE process-environment sweep its root owns;
//! nothing here reads the environment.
//!
//! # How the code arrives: a listener, or one pasted line
//!
//! * **By default** a plain HTTP server on `127.0.0.1:5033` (the default redirect URI is
//!   `http://localhost:5033/`; `--redirect-uri` overrides the address the browser is sent to) waits
//!   for the redirect and answers it with a "captured" page ([`handle_connection`]). The browser has
//!   to run on the same machine.
//! * **`--paste`**, for a box with no browser (a server, a container, an SSH session): no socket is
//!   opened. The tool prints the URL, the operator opens it on ANY machine and clicks Allow, the
//!   browser then fails to load the redirect address (nothing listens there), and the operator
//!   copies that whole address from the address bar — or the bare code — and pastes it as ONE line
//!   on standard input ([`code_from_pasted_line`]). An empty line, or a line with no `code`, is
//!   refused without being echoed, and nothing is written. The authorize URL carries no `state`
//!   (`crate::transport::oauth`'s `build_authorize_url` sends none), so there is none to check.
//!
//! ⚠ The code is a credential until the exchange spends it: it never travels on argv (decision
//! 0036), and no message, `Debug` or log line carries it.
//!
//! # The grant belongs to an EXISTING account (decision 0156 item 6)
//!
//! A credential belongs to its account, and the account — with its tier — is the operator's to
//! create; this tool never creates one. So it is told which account the grant is for:
//! `--account-id ID` (the row's id, as `vike-trader account ls` prints it), or
//! `--tier TIER [--label LABEL]` (the ONE active ctrader row at that tier with that label; none is
//! the unlabelled account). No such row is REFUSED before the browser flow starts, naming
//! `vike-trader account add --venue ctrader --tier …` as the way in ([`resolve_target`]). The
//! grant is written through `vike_secrets::save_owned_credentials` — one transaction for the pair,
//! one `credential_write` journal record under `Actor::cli` — the same writer the daemon's
//! rotation (`crate::transport::token_store`'s `persist`) uses for the same two fields.
//!
//! # ⚠ The grant lives ONLY in the credential store (the owner's ruling of 2026-10-31)
//!
//! This tool used to write the live access + refresh token to a file first (`token.json` in the
//! working directory, then `<project>/settings/state/ctrader_token.json`, owner-only) so that a
//! refused store write still left the operator holding the grant, and it printed the first six and
//! last four characters of each token. All of that is gone: every key lives as a row of the
//! settings database and nowhere else, so there is no `--token-file`, no file writer, and nothing
//! derived from a token's characters is printed (only that a grant arrived, and its lifetime). If
//! the store write is refused the grant is NOT saved anywhere, and the error says so: run the
//! browser flow again ([`grant_not_saved`]). This tool never reads, moves or deletes a pre-existing
//! `token.json` or `ctrader_token.json` — a box that has one keeps it, untouched and unread.
//!
//! This covers only the catch+exchange+write half; the "prove the connection" half
//! (ApplicationAuth/AccountAuth/live quote) is the bridge's `transport` and `execution` work.
//!
//! Usage: `vike-backend ctrader-authorize (--account-id ID | --tier TIER [--label LABEL])
//! [--paste] [--redirect-uri URI] [--scope SCOPE]` — the defaults are `http://localhost:5033/` and
//! `trading`. [`AuthorizeCli`] is the whole command line, read by `clap` through
//! `vike_utility::cli::Program` with `hide_values` (decision 0155): a usage error names a flag and
//! never echoes a value, and a stray positional — what a pasted secret looks like — is printed as
//! `<hidden>`. The app pair is read from the CREDENTIAL STORE as the VENUE's application fields
//! `CLIENT_ID` / `CLIENT_SECRET` — the fields every cTrader start reads, held once for every
//! account — never argv or the environment (decision 0095). The five process variables this tool
//! used to read (`CTRADER_REDIRECT_URI`, `CTRADER_SCOPE`, `CTRADER_TOKEN_FILE` and the app pair)
//! are retired: this tool REFUSES to run while one is set ([`refuse_retired_variables`]), as every
//! booting root refuses to start. The settings it takes out of its caller's sweep are
//! `VIKE_SETTINGS_DIR`, for the credential store, and `VIKE_NO_LIVE_KEYS`, the credential read's
//! scope (a value other than `true` or `false` refuses the run); the only other names it looks up
//! in the sweep are those five, and only to refuse them.
//!
//! An operator tool, not a daemon: all output is raw `println!`/`eprintln!`, not `tracing` (per
//! CLAUDE.md — protocol/result stdout stays raw), and a fatal refusal ends the process with exit 1
//! ([`fatal_exit`]): the multicall runs one tool per process.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;

use crate::config::{ACCESS_TOKEN, CLIENT_ID, CLIENT_SECRET, REFRESH_TOKEN};
use crate::transport::oauth::{self, Token};
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_secrets::account_credentials::CredentialRegistry;
use vike_utility::cli::{CliExit, Program};
/// The venue whose application pair this tool reads and whose account it writes the grant to.
const VENUE: vike_model::Venue = vike_model::Venue::Ctrader;

const LISTEN_ADDRESS: &str = "127.0.0.1:5033";
const DEFAULT_REDIRECT_URI: &str = "http://localhost:5033/";
const DEFAULT_SCOPE: &str = "trading";

/// **Which account the grant is written to** — an EXISTING ctrader `account` row, named one of two
/// ways. A credential belongs to its account (decision 0156 item 6) and this tool never creates
/// one, so there is no default: an unnamed account is refused by [`parse_args_from`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum AccountTarget {
    /// `--account-id ID` — the row's id, as `vike-trader account ls` prints it.
    Id(i64),
    /// `--tier TIER [--label LABEL]` — the ONE active ctrader row at that tier with that label
    /// ([`AccountLabel::Default`], the unlabelled account, when no label is given).
    Address { tier: AccountTier, label: AccountLabel },
}

/// The command line as `clap` reads it (decision 0155: through `vike_utility::cli::Program`, built
/// with `hide_values` — this tool takes a credential-adjacent command line, so a usage error names
/// a flag but never echoes a value, and a stray positional, the shape a pasted secret takes, is
/// printed as `<hidden>`). The account is three RAW options here and becomes an [`AccountTarget`]
/// in [`AuthorizeCli::into_args`], because "exactly one of two ways" is a rule over all three.
#[derive(clap::Parser, Debug, Clone, PartialEq, Eq)]
#[command(
    name = "ctrader_authorize",
    about = "The cTrader one-time OAuth sign-in: prints the authorize URL, takes the browser's \
             redirect (caught on the redirect URI's port, or pasted as one line with --paste), \
             exchanges the code and files the grant in the credential store against an EXISTING \
             ctrader account (no token file is written)"
)]
struct AuthorizeCli {
    /// The redirect URI registered with the application (the catcher listens on its port).
    #[arg(
        long,
        value_name = "URI",
        value_parser = vike_utility::cli::non_empty,
        default_value = DEFAULT_REDIRECT_URI,
    )]
    redirect_uri: String,
    /// The OAuth scope to request.
    #[arg(
        long,
        value_name = "SCOPE",
        value_parser = vike_utility::cli::non_empty,
        default_value = DEFAULT_SCOPE,
    )]
    scope: String,
    /// The ctrader account the grant belongs to, by its row number (`vike-trader account ls`
    /// prints it). Exclusive with --tier/--label.
    #[arg(long, value_name = "ID", value_parser = vike_utility::cli::non_empty)]
    account_id: Option<String>,
    /// The tier of the ONE active ctrader account the grant belongs to (paper | demo | live).
    #[arg(long, value_name = "TIER", value_parser = vike_utility::cli::non_empty)]
    tier: Option<String>,
    /// With --tier: the account's label (none = the unlabelled account).
    #[arg(long, value_name = "LABEL", value_parser = vike_utility::cli::non_empty)]
    label: Option<String>,
    /// Headless: open no listener. Open the printed URL in a browser on any machine, click Allow,
    /// then paste the address the browser was sent to (or the code alone) as one line on standard
    /// input. For a server, a container or an SSH session.
    #[arg(long)]
    paste: bool,
}

/// The flow's parameters, from the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AuthorizeArgs {
    redirect_uri: String,
    scope: String,
    account: AccountTarget,
    /// `--paste`: the code arrives as one line on standard input, not on the listener.
    paste: bool,
}

/// The usage line, under the name the caller runs this tool as.
fn usage(bin: &str) -> String {
    format!(
        "usage: {bin} (--account-id ID | --tier TIER [--label LABEL]) [--paste] \
         [--redirect-uri URI] [--scope SCOPE]"
    )
}

impl AuthorizeCli {
    /// The rule `clap` cannot say as one line: the account is named exactly one way, and an id, a
    /// tier or a label is a legal one. The refusals are decision 0156 item 6's own.
    fn into_args(self) -> Result<AuthorizeArgs, String> {
        let Self { redirect_uri, scope, account_id, tier, label, paste } = self;
        let account = match (account_id, tier, label) {
            (Some(id), None, None) => AccountTarget::Id(id.parse::<i64>().map_err(|_| {
                "--account-id takes the account row's number (`vike-trader account ls` prints \
                 it)"
                .to_string()
            })?),
            (None, Some(tier), label) => AccountTarget::Address {
                tier: tier.parse::<AccountTier>().map_err(|e| format!("--tier: {e}"))?,
                label: match label {
                    Some(l) => AccountLabel::parse(&l).map_err(|e| format!("--label: {e}"))?,
                    None => AccountLabel::Default,
                },
            },
            (Some(_), _, _) => {
                return Err("--account-id and --tier/--label name the account two ways — pass one"
                    .to_string());
            }
            (None, None, Some(_)) => {
                return Err("--label names an account only beside --tier".to_string());
            }
            (None, None, None) => {
                return Err(
                    "name the account the grant belongs to — the grant is a credential of \
                            ONE account, and this tool never creates one"
                        .to_string(),
                );
            }
        };
        Ok(AuthorizeArgs { redirect_uri, scope, account, paste })
    }
}

/// The program's identity for the parse, under the name the caller runs it as. `hide_values`: no
/// value of this command line ever appears in a usage error.
fn program(bin: &str) -> Program<'_> {
    Program::new(bin, concat!("ctrader_authorize ", env!("CARGO_PKG_VERSION"))).hide_values()
}

/// Read `argv` (WITHOUT the program name) as the flow's parameters; nothing is printed and no
/// process exits — the outcome of `--help`, `--version` and every refusal is the [`CliExit`].
///
/// # Errors
/// The [`CliExit`] a process would have printed.
fn parse_args_from(bin: &str, argv: &[String]) -> Result<AuthorizeArgs, CliExit> {
    let cli: AuthorizeCli = program(bin).try_parse_from(argv)?;
    // A refusal the rule made after the parse: stderr, the usage rung, the usage line beneath it —
    // and, like every refusal of this tool, no value of the command line is quoted back.
    cli.into_args().map_err(|msg| CliExit {
        code: vike_utility::cli::USAGE_EXIT,
        to_stdout: false,
        text: format!("{bin}: {msg}\n{}\n", usage(bin)),
    })
}

/// The process variables this tool read until decision 0095, each with what replaced it.
///
/// ⚠ Refused HERE, not merely ignored: this tool boots nothing, so `vike_config::REMOVED_ENV`'s
/// startup refusal never reaches it, and ignoring a leftover one would do the wrong thing in silence
/// — `CTRADER_SCOPE=accounts` minting a `trading` grant, `CTRADER_TOKEN_FILE` promising a token file
/// this tool no longer writes. The `vike-config` table carries the same five for every booting
/// root.
const RETIRED_VARIABLES: [(&str, &str); 5] = [
    ("CTRADER_REDIRECT_URI", "pass --redirect-uri <URI> instead"),
    ("CTRADER_SCOPE", "pass --scope <SCOPE> instead"),
    (
        "CTRADER_TOKEN_FILE",
        "this tool writes no token file any more: the grant goes into the credential store only",
    ),
    (
        "CTRADER_CLIENT_ID",
        "the app pair is read from the credential store as cTrader's VENUE application field \
         `CLIENT_ID` — write it there (the value never on argv) once the variable is unset",
    ),
    (
        "CTRADER_CLIENT_SECRET",
        "the app pair is read from the credential store as cTrader's VENUE application field \
         `CLIENT_SECRET` — write it there (the value never on argv) once the variable is unset",
    ),
];

/// Refuse to run while a [`RETIRED_VARIABLES`] name is set — by NAME, never by value (one of them
/// is a secret). A blank value is unset, the rule every booting root applies to the same five.
fn refuse_retired_variables(process_env: &HashMap<String, String>) -> Result<(), String> {
    let set: Vec<String> = RETIRED_VARIABLES
        .iter()
        .filter(|(var, _)| process_env.get(*var).is_some_and(|v| !v.trim().is_empty()))
        .map(|(var, instead)| {
            format!("  {var} is set, but this tool no longer reads it: {instead}")
        })
        .collect();
    if set.is_empty() {
        return Ok(());
    }
    Err(format!(
        "refusing to start — decision 0095 retired these process variables, and a set one would be \
         ignored in silence:\n{}\nUnset them and run again. Nothing was read and nothing was written.",
        set.join("\n")
    ))
}

/// The credential store, out of the caller's ONE process-environment sweep: opened by
/// `vike_secrets::open_credential_store`, the door for a root that runs no boot —
/// `VIKE_SETTINGS_DIR` (else the workspace walk) and `VIKE_NO_LIVE_KEYS` parsed strictly. A store
/// that exists and would not open is refused at its first read ([`run`] names the reason).
///
/// # Errors
/// `vike_secrets::CredentialScopeError`'s message, as is, when `VIKE_NO_LIVE_KEYS` is neither `true` nor
/// `false`: the tool refuses to start on it.
fn open_store(
    process_env: &HashMap<String, String>,
) -> Result<vike_secrets::CredentialStore, String> {
    vike_secrets::open_credential_store(process_env).map_err(|e| e.to_string())
}

/// **The ONE ctrader `account` row the grant is written to**, or why there is none — asked BEFORE
/// the browser flow, so a refused run has spent no authorization code.
///
/// A credential belongs to its account and the account is the operator's to create (decision 0156
/// item 6), so every miss is a refusal naming the way in, never a create: no `account` table, no
/// such row, a row of another venue (a cTrader grant filed under a binance account would be read by
/// nothing and would sit beside that account's keys), or — for a `(tier, label)` address — more
/// than one active row answering it.
fn resolve_target(
    accounts: &vike_secrets::AccountRows,
    target: &AccountTarget,
) -> Result<i64, String> {
    const CREATE: &str = "create it first with `vike-trader account add --venue ctrader --tier \
                          <demo|live> [--label <LABEL>]`, then run this again (`vike-trader account \
                          ls` prints every row and its id)";
    let Some(rows) = accounts.known() else {
        return Err(format!(
            "the credential store has no `account` table to write the grant to — a credential \
             belongs to its account and this tool never creates one: run `vike-trader secrets init`, \
             then {CREATE}"
        ));
    };
    match target {
        AccountTarget::Id(id) => match rows.iter().find(|r| r.id == *id) {
            Some(row) if row.venue == VENUE.word() => Ok(row.id),
            Some(row) => Err(format!(
                "account row {id} is a `{}` account, not a ctrader one — refusing to write a \
                 cTrader grant to it",
                row.venue
            )),
            None => Err(format!(
                "no account row {id} in the credential store — this tool never creates one: \
                 {CREATE}"
            )),
        },
        AccountTarget::Address { tier, label } => {
            let matched: Vec<i64> = rows
                .iter()
                .filter(|r| {
                    r.active
                        && r.venue == VENUE.word()
                        && r.tier == *tier
                        && r.label.as_deref() == label.text()
                })
                .map(|r| r.id)
                .collect();
            match matched.as_slice() {
                [id] => Ok(*id),
                [] => Err(format!(
                    "no active ctrader account at tier `{tier}` labelled `{label}` — this tool \
                     never creates one: {CREATE}"
                )),
                many => Err(format!(
                    "{} active ctrader accounts answer tier `{tier}` labelled `{label}` (ids {:?}) \
                     — name one with --account-id",
                    many.len(),
                    many
                )),
            }
        }
    }
}

/// The Spotware application pair: the VENUE's `CLIENT_ID` / `CLIENT_SECRET` fields, out of the
/// credential store's book — held once for every ctrader account, never an account's own field.
fn app_pair(book: &CredentialRegistry) -> Result<(String, String), String> {
    let get = |field: &str| {
        book.venue(VENUE.word()).and_then(|v| v.get(field)).map(str::to_string).ok_or_else(|| {
            format!(
                "cTrader's application field `{field}` is not in the credential store — the OAuth \
                 client pair is the VENUE's, held once for every ctrader account; write it there \
                 (the value never on argv) and run this again"
            )
        })
    };
    Ok((get(CLIENT_ID)?, get(CLIENT_SECRET)?))
}

/// The OAuth base the browser flow and the code exchange go to: the `ctrader <type> login rest` row of
/// the settings database's `venue_url` table at the type of the account the grant is written to
/// (decision 0265). The account row `id` is one [`resolve_target`] found.
fn oauth_base_of(
    settings_dir: &std::path::Path,
    accounts: &vike_secrets::AccountRows,
    id: i64,
) -> Result<String, String> {
    let tier = accounts
        .known()
        .and_then(|rows| rows.iter().find(|r| r.id == id))
        .map(|r| r.tier)
        .ok_or_else(|| format!("account row {id} vanished from the credential store"))?;
    let rows = vike_secrets::venue_url::read_venue_urls(settings_dir)
        .map_err(|e| format!("the venue_url table would not read: {e}"))?;
    crate::config::ctrader_oauth_base(
        &vike_secrets::venue_url::venue_urls_of(&rows, VENUE.word()),
        tier,
    )
}

/// The one line this tool prints about the token it just received: THAT a grant arrived and how long
/// it lives, and nothing derived from either secret (no head, no tail, no length). The values reach
/// the credential store and no other place.
fn grant_received_line(token: &Token) -> String {
    format!("[+] grant received (expiresIn={}s)", token.expires_in)
}

/// The refusal when the grant could not be written to the credential store. The grant is NOT saved
/// anywhere else (this tool writes no file, by the owner's ruling of 2026-10-31), so the operator
/// reruns the browser flow, and the message says so. `reason` is the writer's own error: it carries
/// the store path, the account row and the field names, never a value.
fn grant_not_saved(bin: &str, account: i64, reason: &dyn std::fmt::Display) -> String {
    format!(
        "writing the grant to account row {account}: {reason} — the grant was NOT saved anywhere \
         (this tool writes no file): run {bin} again and repeat the browser flow"
    )
}

/// Minimal percent-decoder for a query-string value: `%XX` -> the byte `0xXX`, `+` -> space (the
/// `application/x-www-form-urlencoded` convention `parse_qs` also applies), everything else
/// passed through. No external URL crate: the one value this catcher reads (the OAuth `code`) is
/// from the same small ASCII-safe set the encoder side
/// (`vike_utility::percent::percent_encode`) writes. Invalid/truncated `%` escapes are passed
/// through literally rather than erroring, since a malformed code is a webserver's problem, not
/// this catcher's.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The first `code` parameter of a query string (`code=abc&scope=trading` -> `abc`),
/// percent-decoded (the Python reference used `parse_qs`, which auto-decodes) so a code containing
/// `%2F`/`%2B`/`%3D` round-trips correctly instead of being passed to `exchange_code` still escaped.
fn code_in_query(query: &str) -> Option<String> {
    query.split('&').find_map(|pair| pair.strip_prefix("code=")).map(percent_decode)
}

/// Extract the `code` query parameter from an HTTP request line's path, e.g.
/// `GET /?code=abc123&scope=trading HTTP/1.1` -> `Some("abc123")`. Minimal parse: no external URL
/// crate, only what this one redirect shape needs.
fn extract_code_from_request_line(line: &str) -> Option<String> {
    let path = line.split_whitespace().nth(1)?; // "/?code=..."
    code_in_query(path.split_once('?')?.1)
}

/// Why a pasted line gave no code. Its words never quote the line: it may be a code with a typo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasteMiss {
    /// Nothing but whitespace, or end of input.
    Empty,
    /// An address with no `code` parameter (a refused consent's `?error=...`, a bare
    /// `http://localhost:5033/`), or text that is no code.
    NoCode,
}

impl PasteMiss {
    /// The refusal the operator reads. Nothing was exchanged and nothing was written.
    fn words(self) -> &'static str {
        match self {
            Self::Empty => {
                "the pasted line is empty — paste the address the browser was sent to after \
                 Allow (it holds `code=`), or the code alone. Nothing was written: run this again"
            }
            Self::NoCode => {
                "the pasted line holds no authorization code — paste the WHOLE address from the \
                 browser's address bar after you clicked Allow (it holds `code=`; an address \
                 holding `error=` means the consent was refused), or the code alone. Nothing was \
                 written: run this again"
            }
        }
    }
}

/// **The code out of the ONE line pasted in `--paste` mode**: the whole redirected address
/// (`http://localhost:5033/?code=abc&scope=trading`, a `#fragment` dropped), its query alone
/// (`code=abc&...`), or the bare code (one token: no whitespace, no `/ & : ? #`, and an `=` only as
/// trailing padding). The value is percent-decoded as the listener's is.
///
/// # Errors
/// [`PasteMiss::Empty`] for a blank line; [`PasteMiss::NoCode`] for an address or query with no
/// (or an empty) `code`, and for text that cannot be a bare code (`error=access_denied`).
fn code_from_pasted_line(line: &str) -> Result<String, PasteMiss> {
    let line = line.trim();
    if line.is_empty() {
        return Err(PasteMiss::Empty);
    }
    let query = match line.split_once('?') {
        Some((_, query)) => Some(query),
        None if line.starts_with("code=") || line.contains("&code=") => Some(line),
        None => None,
    };
    let not_a_token = |c: char| c.is_whitespace() || "/&:=?#".contains(c);
    let code = match query {
        Some(query) => code_in_query(query.split_once('#').map_or(query, |(head, _)| head)),
        None if line.trim_end_matches('=').contains(not_a_token) => None,
        None => Some(percent_decode(line)),
    };
    code.filter(|c| !c.is_empty()).ok_or(PasteMiss::NoCode)
}

/// Handle one accepted connection: read the request line, extract `?code=`, write the response
/// body, and return the captured code (if any). Mirrors the Python `Handler.do_GET`: a bare hit
/// (no code) gets a "waiting" page; a code hit gets the "captured" page.
fn handle_connection(stream: &mut TcpStream) -> Option<String> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).ok()?;

    // Drain the rest of the request headers (up to the blank line) so the client doesn't hang.
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if line == "\r\n" || line == "\n" => break,
            Ok(_) => continue,
        }
    }

    let code = extract_code_from_request_line(&request_line);
    let body: &[u8] = if code.is_some() {
        b"<h2>Code captured. You can close this tab and return to the terminal.</h2>"
    } else {
        b"<h2>cTrader catcher ready. Waiting for ?code=...</h2>"
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
    code
}

/// The default way in: bind the listener, print the URL, block for the redirect that carries a code.
fn listen_for_code(authorize_url: &str, redirect_uri: &str) -> String {
    let listener = TcpListener::bind(LISTEN_ADDRESS)
        .unwrap_or_else(|e| fatal_exit(&format!("bind {LISTEN_ADDRESS}: {e}")));

    println!("{}", "=".repeat(70));
    println!("OPEN THIS URL IN YOUR BROWSER, then click Allow:\n");
    println!("   {authorize_url}\n");
    println!("(catcher listening on {redirect_uri} — will auto-exchange on redirect)");
    println!("{}", "=".repeat(70));

    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        if let Some(code) = handle_connection(&mut stream) {
            return code;
        }
    }
    fatal_exit("no code captured")
}

/// `--paste`: print the URL and read ONE line of standard input ([`code_from_pasted_line`]). No
/// socket is opened, so the browser may run on any machine.
fn read_pasted_code(authorize_url: &str, redirect_uri: &str) -> String {
    println!("{}", "=".repeat(70));
    println!("OPEN THIS URL IN A BROWSER (on any machine), then click Allow:\n");
    println!("   {authorize_url}\n");
    println!(
        "The browser is then sent to {redirect_uri}?code=... and that page will not load (nothing \
         listens there) — that is expected. Copy the WHOLE address from the address bar (or the \
         code alone), paste it here and press Enter:"
    );
    println!("{}", "=".repeat(70));
    let _ = std::io::stdout().flush();

    let mut line = String::new();
    if let Err(e) = std::io::stdin().lock().read_line(&mut line) {
        fatal_exit(&format!("reading the pasted line from standard input: {e}"));
    }
    code_from_pasted_line(&line).unwrap_or_else(|miss| fatal_exit(miss.words()))
}

/// Print a fatal error to stderr and exit(1). Returns `!` so it can be used in any expression
/// position (`unwrap_or_else` closures, match arms).
fn fatal_exit(msg: &str) -> ! {
    eprintln!("[FAIL] {msg}");
    std::process::exit(1);
}

/// **The whole tool.** `bin` is the name the messages and the usage line print (`vike-backend
/// ctrader-authorize`, or `ctrader_authorize` for the source-build bin); `process_env` is the
/// caller's ONE process-environment sweep; `argv` is the command line WITHOUT the program name.
/// A usage error, `--help` and `--version` come back as the exit code; a refusal after the parse
/// ends the process with exit 1 ([`fatal_exit`]).
pub fn run(bin: &str, process_env: &HashMap<String, String>, argv: &[String]) -> ExitCode {
    // The command line FIRST: `--help`, `--version` and every usage error answer before anything is
    // read from the environment or the credential store.
    let args = match parse_args_from(bin, argv) {
        Ok(args) => args,
        Err(exit) => return exit.finish(),
    };
    // The credential chain from the caller's ONE sweep — the shape of
    // `hyperliquid_builder_fee_approve`: the settings-directory override comes out of the sweep and
    // nothing below reads the environment.
    refuse_retired_variables(process_env).unwrap_or_else(|e| fatal_exit(&e));
    let store = open_store(process_env).unwrap_or_else(|e| fatal_exit(&e));
    // The ACCOUNT first, before anything else is read or the browser is opened: a grant with no
    // account to hold it would be an authorization code spent for nothing.
    let accounts = store
        .accounts()
        .unwrap_or_else(|e| fatal_exit(&format!("the credential store would not open: {e}")));
    let account = resolve_target(&accounts, &args.account).unwrap_or_else(|e| fatal_exit(&e));
    let settings_dir = store
        .location()
        .map(|l| l.settings_dir().to_path_buf())
        .unwrap_or_else(|| fatal_exit("no credential store was located to write the grant to"));
    let (client_id, client_secret) = store
        .credential_registry()
        .map_err(|e| format!("the credential store would not open: {e}"))
        .and_then(|book| app_pair(&book))
        .unwrap_or_else(|e| fatal_exit(&e));
    let (redirect_uri, scope) = (args.redirect_uri, args.scope);
    let oauth_base =
        oauth_base_of(&settings_dir, &accounts, account).unwrap_or_else(|e| fatal_exit(&e));

    let authorize_url = oauth::build_authorize_url(&oauth_base, &client_id, &redirect_uri, &scope);

    let code = if args.paste {
        read_pasted_code(&authorize_url, &redirect_uri)
    } else {
        listen_for_code(&authorize_url, &redirect_uri)
    };
    // Not even the head of the one-time code: it is a credential until the exchange below spends it.
    println!("[+] Captured the authorization code — exchanging immediately.");

    let token: Token =
        match oauth::exchange_code(&oauth_base, &client_id, &client_secret, &code, &redirect_uri) {
            Ok(t) => t,
            Err(e) => fatal_exit(&format!("token exchange: {e}")),
        };
    println!("{}", grant_received_line(&token));

    // THE GRANT, onto the account's two fields: one transaction for the pair and one journal
    // record (`Actor::cli`), through the writer the daemon's rotation uses for the same fields.
    // `Add`: the account may hold no grant yet. This is the ONLY place the grant goes: a refused
    // store write leaves it nowhere, and the operator reruns the browser flow ([`grant_not_saved`]).
    let fields = [
        (ACCESS_TOKEN.to_string(), token.access_token.clone()),
        (REFRESH_TOKEN.to_string(), token.refresh_token.clone()),
    ];
    let journal = vike_secrets::ChangeStamp {
        actor: vike_change_journal::ChangeActor::cli("ctrader_authorize"),
        process: vike_change_journal::ChangeProcess::current(env!("CARGO_PKG_VERSION")),
        now_ms: vike_model::now_ms(),
    };
    match vike_secrets::save_owned_credentials(
        &settings_dir,
        &vike_secrets::CredentialOwner::Account(account),
        &fields,
        vike_secrets::CredentialUpsertIntent::Add,
        journal,
    ) {
        // The account row and the FIELD names, never a value.
        Ok((_, journal_error)) => {
            println!(
                "[+] grant written to account row {account} ({ACCESS_TOKEN} / {REFRESH_TOKEN}) in {}",
                vike_secrets::db_path_in(&settings_dir).display()
            );
            if let Some(e) = journal_error {
                eprintln!("[WARN] {e}");
            }
        }
        Err(e) => fatal_exit(&grant_not_saved(bin, account, &e)),
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
#[path = "authorize_tests.rs"]
mod tests;
