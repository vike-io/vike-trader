//! Scripted fake JForex bridge — TEST SUPPORT for `tests/sidecar/dukascopy_exec.rs`.
//!
//! Speaks the real stdio protocol (`vike_dukascopy::transport`) so the exec client
//! can be integration-tested with no Java and no network. Modes (the first APPLICATION argument —
//! see [`mode_of`], which skips the JVM options a real `java` command line puts in front):
//!   (none)      handshake `ready`, then echo: submit → Accepted + Filled,
//!               cancel → Canceled, shutdown/EOF → exit 0
//!   fatal       emit `fatal`, exit 1 (login-failure path)
//!   silent      exit 1 with no output (silent-death handshake path)
//!   ready-die   emit `ready` then exit 1 (dead-child-after-handshake path)
//!   hang-once <log>    the first launch (counted by appending its pid to the file `<log>`) sends nothing and
//!               never exits (a hung login); any later launch behaves like the default mode
//!   hang-always <log>  every launch hangs and logs its pid
//!   die-once <log>     the first launch (counted in `<log>` like the hang modes) behaves like the default mode until its first
//!               command, then dies the way the real sidecar does when JForex ends its session: a submit is Accepted
//!               and then answered `fatal` "JForex session disconnected" and exit 2; a cancel (of any order client id) is answered
//!               by the same `fatal` and exit 2 with no event; a submit with the order client id `unanswered` dies at once, before
//!               any event (the order is still `Submitted` on the node). Every later launch behaves like the default
//!               mode (the client's supervisor restarted it)
//!   stop-die-once <log>  the default mode, plus a venue that HOLDS stop-losses: a `stop` submit is answered `OrderAccepted`
//!               (venue id `sl:FAKE-1`) and its order client id is appended to `<log>.book`, the venue's resting stop-losses, which
//!               OUTLIVES every launch like the real venue's (a `stop` with the order client id `unanswered` is never answered at
//!               all); every `cancel` a launch receives is appended to `<log>.cancels` (a cancel of a stop order client id also
//!               takes it out of the book and is answered `OrderCanceled`); the first launch dies, with no event and the book
//!               untouched, on a `cancel` of an order client id that starts with `DIE` (`fatal` "JForex session disconnected",
//!               exit 2: a protection named so dies with its cancel in flight). Every later launch behaves
//!               like the default mode and loads nothing: it has no memory of the book, as the real new sidecar has none.
//!               Every command line a launch reads is appended VERBATIM to `<log>.wire` (the bytes the client wrote,
//!               which `tests/sidecar/dukascopy_wire_pins.rs` pins); `adopt-die-once` keeps the same file
//!   adopt-die-once <log> \[<k>\]  `stop-die-once`'s venue (protections kept in `<log>.book` across launches, every cancel logged in
//!               `<log>.cancels`, the first launch dying on a `cancel` of `DIE`) with a sidecar that ADOPTS: its `ready` announces
//!               `adopt`, and right after it (the first launch: an empty census) a later launch sends a `position` line per
//!               line of `<log>.positions` (`SYMBOL size average_price`) and the `adopted` census of `<log>.adopted` (`order_client_id symbol side
//!               state amount stop_loss take_profit [price commission]`, the last two read by the `recon` answer alone). A
//!               market order the first launch is sent whose order client id starts with `DIE` is accepted and then the
//!               session ends (`fatal`, exit 2) before its fill. A protection sent again to a later launch is TAKEN OVER when `<log>.book`
//!               holds its order client id; when it does not, it is SET again (added to the book, its id appended to
//!               `<log>.armed`: `StopPlan`'s re-arm) if the census lists a FILLED order facing it, and refused ("no open long
//!               order to protect") if not. The first launch answers no protection named `unanswered` (a later launch takes
//!               it over like any held one) and no other order whose order client id starts with `unanswered`. Its `recon` answer lists the census's orders; a cancel of an order client id that is in
//!               neither the book nor the census is answered `OrderCancelRejected`. A reduce-only LIMIT is a take-profit
//!               like a `stop` is a stop-loss. The `<k>` launches after the first (none when absent) are refused logins like
//!               `die-then-refuse`'s (a restart that never says `ready`); the launch after them is the first later one
//!   die-then-refuse <log> <k>  the first launch says `ready` and dies at once (`fatal` "JForex session disconnected",
//!               exit 2); the next `<k>` launches are refused logins (`fatal`, exit 1, never `ready`); every later
//!               launch behaves like the default mode (a restart that backs off, then comes back)
//!   flap <log> <k>  each of the first `<k>` launches says `ready` and dies at once (`fatal` "JForex session disconnected",
//!               exit 2): a venue that accepts the login and ends the session again; every later launch behaves like
//!               the default mode
//!   netting-die-once <log>  the `netting` mode with the venue's book kept in `<log>.book` across launches; the first
//!               launch dies (`fatal`, exit 2) after filling its first submit and sending that fill's `position` line
//!   die-then-hang <log>  the first launch says `ready` and dies at once; every later launch hangs without a word (a restart
//!               that is stuck logging in, which a detach must cut short and reap)
//!   quiet <log> \[<ms>\]  each launch is counted in `<log>` like the hang modes, says nothing for `<ms>` (none when absent)
//!               before its `instruments` line and `ready`, then behaves like the default mode: unasked it writes nothing
//!               (an idle account with the node's reconcile pass off), and every `recon` question's id is appended to
//!               `<log>.recon` before it is answered (an empty venue)
//!   wedge-once <log>  the first launch (counted in `<log>`) says `ready` and then reads every command and answers NONE (a
//!               wedged JVM or strategy thread: alive, and silent for ever); every later launch behaves like `quiet`
//!   ghost       emit an `event` BEFORE `ready` (protocol violation the reader must
//!               drop), then behave like the default mode
//!   accept-die  `ready`; first submit → Accepted only, then exit 1 (in-flight order
//!               at reader EOF → synthetic "bridge died" rejection path)
//!   reduce-flat  as the default mode, but the venue holds NOTHING: a `reduce_only` submit is refused the way the Java
//!               sidecar refuses one on a flat venue (`NettingPlan`): a terminal `OrderRejected` in its words, carrying
//!               the typed cause `nothing_to_reduce`. A submit that is not reduce-only is served as usual
//!   reduce-flat-old-jar  as `reduce-flat`, but the refusal carries no cause key: a jar from before the typed cause
//!   fill-reject  as the default mode, but a submit is Accepted and then answered `OrderRejected` "fill rejected: ..."
//!               (what a jar of v0.1.96 and earlier sends for the venue's ORDER_FILL_REJECTED after its ORDER_SUBMIT_OK);
//!               a submit with the order client id `refused` gets the rejection alone (the venue never accepted it)
//!   jar-lines <file>  as the default mode, but a submit is Accepted and then answered by the lines the real jar
//!               writes, raw (the canonical event has no `code`): the rest of every line of `<file>` that starts with
//!               `<order client id> `, in order (an `OrderCanceled` of one of its reasons, `Proto.java`'s `orderCanceled`;
//!               a fill's two lines, `orderFilled`)
//!   old-jar     as the default mode, but the `ready` line announces no features: a jar built before the modify
//!               command (the client must refuse a `modify` for it in words), and no `instruments` line follows it (the
//!               jar from before the account's list: every grid of the venue is then "not now"); every other mode
//!               writes the recorded-shape list just before `ready`
//!   no-trigger-entry  as the default mode, but the `ready` line does not announce `trigger-entry`: a jar of the
//!               release before the native stop-limit and if-touched orders (the client must refuse both by name and
//!               send neither); the default mode announces it and answers them like any submit
//!   modify-reject  as the default mode, but every `modify` command is answered `OrderModifyRejected`
//!               (the default mode answers it with `OrderModified` echoing the requested terms)
//!   ticks-stale / ticks-one-sided / ticks-ghost  as the default mode, but a `subscribe` of EURUSD is answered with a
//!               tick that is a minute old / has a zero bid / is for an instrument nobody subscribed (the price
//!               lane's judgement of a bad tick, `vike_dukascopy::feed::accept`); the default mode answers every
//!               `subscribe` with one fresh, two-sided tick per symbol, and says nothing to an `unsubscribe`
//!   ticks-no-ccy / ccy-eur / ccy-bad  as the default mode, but the `ready` line states no account currency (a jar of the
//!               price lane's release, before the field) / states `EUR` / states a word that is no currency code; the
//!               default mode states `USD`, and `old-jar` none
//!   balance-zero  as the default mode, but the `ready` line states a balance of 0.0 (the default states
//!               `READY_BALANCE`; a figure the engine must not adopt, `crate::ready_balance`)
//!   ticks-no-acks  as the default mode, but the `ready` line does not announce `tick-acks` and a `subscribe` is
//!               answered with the tick alone: the jar of the release before the answers existed (the client must
//!               not wait for an answer it will never get)
//!   ticks-nack  as the default mode, but a `subscribe` of GBPUSD is DECLINED (a `subscription` line with `ok` false and
//!               a reason) and quoted not at all; the default mode answers every symbol `ok` before its tick
//!   recon <file>  as the default mode, plus a venue that ANSWERS the `recon` question from `<file>` (every mode answers it; the
//!               others from what they model, the default an empty venue). `<file>` holds the answer's body as JSON (the
//!               `recon` envelope minus `kind` and `id`: `orders`, `positions`, `foreign`, `ts`, or `error`), read at each
//!               question so a test can change it between two; an absent or empty file is an empty (flat) venue, `{}` is
//!               the malformed answer (neither lists nor an error), `SILENT` is no answer at all and `WRONG-ID` answers
//!               another question's id
//!   unsettled <file>  `recon <file>`'s venue, with a JForex that answers no change in time: a submit that is not a market
//!               order is Accepted and RESTS (no fill), and every `cancel` and `modify` is answered with the `unsettled`
//!               line (`StrategyBridge.java`'s answer when JForex said neither yes nor no within its bound), a modify's
//!               naming the terms it asked for
//!   recon-die   as the default mode, but the session ends (`fatal` "JForex session disconnected", exit 2) on the first `recon`
//!               question, unanswered
//!   no-recon    as the default mode, but the `ready` line does not announce `recon` and the command is skipped as unknown:
//!               the jar of the release before the reconcile query (the node must hand out no reconcile client for it)
//!   ticks-no-terms  as the default mode, but the `ready` line does not announce `terms` and no terms line is written: the
//!               jar of the release before the venue's terms (a metal or a CFD is then not admitted). The default mode
//!               announces `terms` and writes one `terms` line per subscribed symbol, before its first tick, from
//!               [`terms_of`] (the venue-documented figures; GAS.CMD/USD states 100 units per contract)
//!   terms-silent  as the default mode, but the `terms` word is announced and no line is ever written (a closed market)
//!   netting     position-per-order book emulation (the Java sidecar's netting truth):
//!               a submit first net-closes opposing orders in book order at the SUBMIT
//!               price (per-close fills under the submitting order client id, mirroring
//!               NettingPlan/StrategyBridge), any remainder opens a fresh order; after
//!               every fill the venue-authoritative `position` line goes out (signed
//!               size in units + signed-weighted avg of the remaining orders' entries); a
//!               REDUCE-ONLY submit opens nothing (`NettingPlan.compute` with `reduceOnly`):
//!               with nothing opposing it is refused, and a quantity beyond what is open is
//!               dropped, its last close leg the order's `OrderFilled` (the jar's shape)
//!
//! It is a real bin target (so `CARGO_BIN_EXE_…` works from integration tests) but is
//! never shipped anywhere — it does nothing unless run by hand or by the tests.
//!
//! # ⚠ It also stands in for the JVM's ARGUMENT PARSING, not just the sidecar's protocol
//!
//! `ExecutionClientDukascopy::spawn` starts this program where a real run starts `java`, so the
//! argv it receives is a JVM command line: `[-Duser.home=<dir>] -Xmx512m -jar <path>`. Any option
//! of the JVM section (every leading `-` word, [`jvm_section_len`]) is skipped, so a new JVM flag
//! needs no change here; the heap flag is not interpreted, only tolerated. Two behaviours below
//! model the JVM rather than the sidecar, and both exist so a test can observe something the
//! protocol cannot carry:
//!
//! * [`jvm_option`] splits argv the way `java` does — options up to `-jar`, then the jar, then the
//!   application's own arguments — so the MODE is read from the application section. A flag placed
//!   after `-jar` is invisible to it, which is exactly what a real JVM would do with it;
//! * when `-Duser.home=<dir>` is present, [`report_user_home`] creates `<dir>/JForex` and writes
//!   the received value into [`USER_HOME_REPORT`] inside it — the one observable act of the SDK's
//!   `com/dukascopy/login/utils/NetworkUtil`, whose constant pool holds `user.home`,
//!   `defaultJForexFolderPath` and `"Cannot create the JForex directory."`.
//!
//! ⚠ **This is a MODEL of the JVM, not the JVM.** What a test built on it can prove is that the
//! flag reaches a real child process as one intact argv element, positioned where a JVM reads its
//! own options. That a real JVM then honours `-Duser.home`, and that the SDK builds its folder from
//! it, rests on the bytecode measurement above and on a run on an SDK-staged box — never on this
//! file. Say so in the test rather than letting its name overclaim.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use vike_dukascopy::{
    AdoptedOrder, Envelope, SidecarCommand, UnsettledVerb, encode_line, parse_command,
};
use vike_model::events::LiquiditySide;
use vike_model::events::{
    CancelCause, Event, FillEvent, OrderAccepted, OrderCanceled, OrderFilled, OrderModified,
    OrderModifyRejected, OrderPartiallyFilled, OrderRejected, RejectCause,
};
use vike_model::orders::client_id::{OrderIdKey, with_order_table};
use vike_order_sessions::OrderSessions;

/// The `balance` of the `ready` line: the figure the owner's demo account 8 stated on 2026-10-20
/// (`bridge ready ... balance=10000.0`), which `tests/dukascopy_ready_balance.rs` reads back.
const READY_BALANCE: f64 = 10_000.0;

/// The `instruments` line every mode but `old-jar` writes just before `ready`: the recorded-shape fixture
/// (`vike_dukascopy::test_support::listed` reads the same file), the account's list a test's facts are judged on.
const INSTRUMENTS_LINE: &str = include_str!("../../tests/fixtures/instruments_line.json");

/// This process's order table: every order id on a line it reads or writes goes through it (one thread does both).
static TABLE: LazyLock<Arc<OrderSessions>> = LazyLock::new(Default::default);

/// `id`'s key in this process's table, the one an event names its order by.
fn key(id: &str) -> OrderIdKey {
    TABLE.parse(id)
}

/// The command on `line`, its order ids read into this process's table.
fn command(line: &str) -> Option<SidecarCommand> {
    with_order_table(&TABLE, || parse_command(line))
}

fn emit(env: &Envelope) {
    write_line(&with_order_table(&TABLE, || encode_line(env)));
}

fn write_line(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").expect("stdout open");
    out.flush().expect("stdout flush");
}

/// An `event` line carrying the jar's `words` beside `event` (its event's `reason`: `Proto.java`), as the real jar writes
/// a refusal: the canonical [`Event`] has no field for them, and the reader takes them from the line.
fn emit_said(event: Event, words: &str) {
    let line =
        with_order_table(&TABLE, || encode_line(&Envelope::Event { event: Box::new(event) }));
    // An encoded line is JSON; were it not, it goes out as encoded, without the words (the test reading it fails).
    let said = serde_json::from_str::<serde_json::Value>(&line).map(|mut value| {
        value["event"]["reason"] = words.into();
        value.to_string()
    });
    write_line(said.as_deref().unwrap_or(&line));
}

/// The file this program writes the `user.home` it was given into, inside the `JForex` folder it
/// creates beneath that home — `<user.home>/JForex/user-home.txt`.
///
/// A file rather than merely the directory's existence, so a test can compare the exact STRING that
/// survived the trip through the OS argv rather than only "something was created near here": a
/// truncated or re-quoted path would still make a directory, just not the right one.
const USER_HOME_REPORT: &str = "user-home.txt";

/// The value of a JVM option this process was given (`-Dkey=value` → `Some(value)`), or `None` when
/// the JVM section of argv does not carry it.
///
/// ⚠ **Only the section BEFORE `-jar` is searched**, because that is the only section a JVM reads
/// its own options from. A `-Duser.home=` sitting after `-jar <path>` is an argument to
/// `Bridge.main`, and this function must not find it — otherwise a test built on it would pass for
/// a command line the real JVM ignores, which is the exact failure
/// `crates/bridges/dukascopy/src/execution/mod.rs`'s `jvm_args` orders its arguments to avoid.
fn jvm_option(argv: &[String], prefix: &str) -> Option<String> {
    argv[..jvm_section_len(argv)].iter().find_map(|a| a.strip_prefix(prefix).map(str::to_string))
}

/// How many leading argv entries a JVM would treat as its OWN options: everything up to `-jar`, or
/// up to the first bare (non-`-`) word, which is the main class in the other invocation form.
fn jvm_section_len(argv: &[String]) -> usize {
    argv.iter().position(|a| a == "-jar" || !a.starts_with('-')).unwrap_or(argv.len())
}

/// The application's own first argument — this program's MODE — skipping the JVM section and the
/// `-jar <path>` pair, exactly as `Bridge.main`'s `args[0]` would.
///
/// With no JVM options at all (`spawn_with_program(BRIDGE, &["netting".into()], …)`, how every
/// pre-existing test in `tests/sidecar/dukascopy_exec.rs` drives this file) the JVM section is empty and
/// this is `argv[0]` — byte-identical to the `args().nth(1)` it replaced.
fn mode_of(argv: &[String]) -> String {
    if let Some(mode) = argv.get(app_start(argv)) {
        return mode.clone();
    }
    // A test that starts this program through the REAL adapter (`tests/dukascopy_adapter.rs`) cannot add an application
    // argument to the JVM command line the start builds, so it writes the mode into the jar file it stages: the first
    // word of `-jar <path>`'s file. An empty file (every older test's staged jar) is the default mode.
    argv.iter()
        .position(|a| a == "-jar")
        .and_then(|i| argv.get(i + 1))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| text.split_whitespace().next().unwrap_or_default().to_string())
        .unwrap_or_default()
}

/// Index of the application's first argument (the mode).
fn app_start(argv: &[String]) -> usize {
    let mut i = jvm_section_len(argv);
    if argv.get(i).is_some_and(|a| a == "-jar") {
        i += 2; // `-jar` and the jar path itself
    }
    i
}

/// The hang modes' LAUNCH LOG: appends this process's pid as one line to the file named by the
/// argument after the mode and returns how many launches the file now records. A test counts the
/// launches (and checks each pid is gone) without the sidecar protocol, which a hung child never
/// speaks.
fn log_launch(argv: &[String]) -> usize {
    let path = argv.get(app_start(argv) + 1).expect("hang modes take a launch-log path");
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path).expect("log");
    writeln!(log, "{}", std::process::id()).expect("log write");
    std::fs::read_to_string(path).expect("log read").lines().count()
}

/// The `jar-lines` mode's answer to order `id`: the rest of every line of `file` that starts with `<id> `, written out
/// byte for byte, in order (the test writes the real jar's lines there). A missing file or line answers nothing, and
/// the test fails waiting for that order's answer.
fn emit_jar_lines(file: &str, id: &str) {
    let lines = std::fs::read_to_string(file).unwrap_or_default();
    for line in lines.lines().filter_map(|l| l.strip_prefix(id)?.strip_prefix(' ')) {
        println!("{line}"); // stdout is line-buffered: the newline flushes it
    }
}

/// Append `line` to the file `path` (created if absent): the `stop-die-once` mode's book, cancel and wire logs.
fn append_line(path: &str, line: &str) {
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).expect("file");
    writeln!(file, "{line}").expect("file write");
}

/// The orders the `adopt-die-once` mode pretends the venue lists at a restart: one per line of `<log>.adopted`,
/// `order_client_id symbol side state amount stop_loss take_profit [price commission]` (a test writes the file before it
/// kills the first launch), with the open price and the venue-signed commission (a charge is negative) only its `recon`
/// answer states (0 when absent).
fn adopted_rows(log: &str) -> Vec<(AdoptedOrder, f64, f64)> {
    std::fs::read_to_string(format!("{log}.adopted"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let order = AdoptedOrder {
                order_client_id: f.next()?.to_string(),
                order_id: "FAKE-ORD".into(),
                symbol: f.next()?.to_string(),
                side: f.next()?.parse::<i32>().ok()?,
                state: f.next()?.to_string(),
                amount: f.next()?.parse::<f64>().ok()?,
                requested: 0.0,
                stop_loss: f.next()?.parse::<f64>().ok()?,
                take_profit: f.next()?.parse::<f64>().ok()?,
            };
            let mut optional = || f.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            let (price, commission) = (optional(), optional());
            Some((order, price, commission))
        })
        .collect()
}

fn adopted_orders(log: &str) -> Vec<AdoptedOrder> {
    adopted_rows(log).into_iter().map(|(order, ..)| order).collect()
}

fn adopted_order_client_ids(log: &str) -> Vec<String> {
    adopted_orders(log).into_iter().map(|o| o.order_client_id).collect()
}

/// What an adopting sidecar says right after `ready`: the first launch has nothing to adopt (an empty census); a later
/// one sends a `position` line per line of `<log>.positions` (`SYMBOL size average_price`: what the venue lists) and then the
/// census of `<log>.adopted`, which ENDS the lines, as `StrategyBridge.adoptOpenOrders` does.
fn emit_adoption(log: &str, launches: usize) {
    if launches > 1 {
        for line in std::fs::read_to_string(format!("{log}.positions")).unwrap_or_default().lines()
        {
            let mut f = line.split_whitespace();
            let (Some(symbol), Some(size), Some(avg_px)) = (
                f.next(),
                f.next().and_then(|s| s.parse::<f64>().ok()),
                f.next().and_then(|s| s.parse::<f64>().ok()),
            ) else {
                continue;
            };
            emit(&Envelope::Position {
                symbol: symbol.to_string(),
                size,
                average_price: avg_px,
                timestamp: 1,
            });
        }
    }
    let orders = if launches > 1 { adopted_orders(log) } else { Vec::new() };
    emit(&Envelope::Adopted { orders, foreign: 0 });
}

/// Do what the JForex SDK does with the home it is handed: make `<home>/JForex` and record the
/// value. Failures are FATAL here — a stub that silently skipped this would make its test green for
/// the wrong reason.
fn report_user_home(home: &str) {
    let folder = Path::new(home).join("JForex");
    std::fs::create_dir_all(&folder).expect("Cannot create the JForex directory.");
    std::fs::write(folder.join(USER_HOME_REPORT), home).expect("user.home report");
}

/// A refused login: `fatal`, exit 1, never `ready`.
fn refuse_login() -> ! {
    emit(&Envelope::Fatal {
        reason: "login failed (scripted refusal)".into(),
        class: None,
        failure: None,
        message: None,
    });
    std::process::exit(1);
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Some(home) = jvm_option(&argv, "-Duser.home=") {
        report_user_home(&home);
    }
    let mode = mode_of(&argv);
    // How many launches the launch log records, this one included (0 in the modes that keep no log).
    let mut launches = 0usize;
    match mode.as_str() {
        "die-once" | "netting-die-once" | "flap" | "stop-die-once" => launches = log_launch(&argv),
        "adopt-die-once" => {
            launches = log_launch(&argv);
            let refusals: usize =
                argv.get(app_start(&argv) + 2).and_then(|k| k.parse().ok()).unwrap_or(0);
            if launches > 1 && launches <= 1 + refusals {
                refuse_login();
            }
        }
        "quiet" | "wedge-once" => {
            launches = log_launch(&argv);
            let before_ready = argv.get(app_start(&argv) + 2).and_then(|ms| ms.parse().ok());
            if let Some(ms) = before_ready {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
        }
        "die-then-hang" => {
            launches = log_launch(&argv);
            if launches > 1 {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
        "die-then-refuse" => {
            launches = log_launch(&argv);
            let refusals: usize = argv
                .get(app_start(&argv) + 2)
                .and_then(|k| k.parse().ok())
                .expect("die-then-refuse takes a log path and a refusal count");
            if launches > 1 && launches <= 1 + refusals {
                refuse_login();
            }
        }
        "fatal" => {
            emit(&Envelope::Fatal {
                reason: "login failed (scripted)".into(),
                class: None,
                failure: None,
                message: None,
            });
            std::process::exit(1);
        }
        "silent" => std::process::exit(1),
        // The login that hangs after `Authorize task in queue`: no `ready`, no `fatal`, no exit.
        // `hang-once` hangs only its FIRST launch (a respawn then behaves like the default mode);
        // `hang-always` hangs every launch.
        "hang-always" => {
            log_launch(&argv);
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
        "hang-once" => {
            if log_launch(&argv) == 1 {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
        "ghost" => {
            // Protocol violation: an event before the ready handshake — the Rust
            // reader must log + drop it, never pump it into ingest.
            emit(&Envelope::Event {
                event: Box::new(Event::OrderAccepted(OrderAccepted {
                    order_client_id: key("ghost"),
                    venue_order_id: Some("GHOST-0".into()),
                    timestamp: 0,
                })),
            });
        }
        _ => {}
    }

    // A jar of the modify era announces the feature, and one of the price lane's era the ticks; `old-jar` mode is
    // the one before both (says nothing). The default mode is a jar of the native take-profit's era (`take-profit`);
    // only the adopting modes announce `adopt` as well.
    let features = if mode == "old-jar" {
        vec![]
    } else {
        let mut features =
            vec!["modify".to_string(), vike_dukascopy::feed::FEATURE_TICKS.to_string()];
        if mode != "ticks-no-acks" {
            features.push(vike_dukascopy::feed::FEATURE_TICK_ACKS.to_string());
        }
        if mode == "adopt-die-once" {
            features.push("adopt".to_string());
        }
        features.push("take-profit".to_string());
        // The reconcile query: every mode but the jar of the release before it.
        if mode != "no-recon" {
            features.push("recon".to_string());
        }
        if mode != "ticks-no-terms" {
            features.push(vike_dukascopy::feed::FEATURE_TERMS.to_string());
        }
        // The venue's own stop-limit and if-touched orders: every mode but the jar of the release before them.
        if mode != "no-trigger-entry" {
            features.push("trigger-entry".to_string());
        }
        features
    };
    // The account's instrument list, just before `ready` as the jar writes it (`InstrumentList.java`): the recorded-shape
    // fixture. Every mode but the jar from before the list.
    if mode != "old-jar" {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{}", INSTRUMENTS_LINE.trim_end()).expect("stdout open");
        out.flush().expect("stdout flush");
    }
    emit(&Envelope::Ready {
        account: "FAKE-DEMO".into(),
        balance: if mode == "balance-zero" { 0.0 } else { READY_BALANCE },
        features,
        currency: ready_currency(&mode),
    });
    if mode == "adopt-die-once" {
        let log = argv.get(app_start(&argv) + 1).expect("adopt-die-once takes a log path");
        emit_adoption(log, launches);
    }
    if mode == "ready-die" {
        std::process::exit(1);
    }
    if (mode == "die-then-refuse" || mode == "die-then-hang") && launches == 1 {
        emit(&Envelope::Fatal {
            reason: "JForex session disconnected".into(),
            class: None,
            failure: None,
            message: None,
        });
        std::process::exit(2);
    }
    if mode == "flap" {
        let flaps: usize = argv
            .get(app_start(&argv) + 2)
            .and_then(|k| k.parse().ok())
            .expect("flap takes a log path and a launch count");
        if launches <= flaps {
            emit(&Envelope::Fatal {
                reason: "JForex session disconnected".into(),
                class: None,
                failure: None,
                message: None,
            });
            std::process::exit(2);
        }
    }
    if mode == "netting" {
        run_netting(None, 0);
        return;
    }
    if mode == "netting-die-once" {
        // The VENUE's book outlives a sidecar process: the book lives in a file beside the launch log, and the first
        // launch dies after its first submit has been filled and its `position` line sent.
        let log = argv.get(app_start(&argv) + 1).expect("netting-die-once takes a log path");
        let persist =
            Persist { book: format!("{log}.book").into(), die_after_first_submit: launches == 1 };
        run_netting(Some(persist), launches as u64 * 1000);
        return;
    }
    // The first launch of `die-once` dies on its first command, like the real sidecar when JForex ends its session.
    let dies = mode == "die-once" && launches == 1;
    // `stop-die-once`: the launch log's path, beside which the venue's book of resting stop-losses is kept.
    // `adopt-die-once` is the same venue with a sidecar that ADOPTS (see the module doc).
    let adopting = mode == "adopt-die-once";
    let stop_log = (mode == "stop-die-once" || adopting)
        .then(|| argv.get(app_start(&argv) + 1).expect("the stop modes take a log path").clone());
    // `wedge-once`: the first launch reads its commands and answers none.
    let wedged = mode == "wedge-once" && launches == 1;
    // The stop modes' `<log>.wire`: every command line as the client wrote it.
    let wire = stop_log.as_ref().map(|log| format!("{log}.wire"));

    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if let Some(wire) = &wire {
            append_line(wire, &line);
        }
        if wedged {
            continue;
        }
        match command(&line) {
            Some(SidecarCommand::Submit { order }) => {
                // The order's text, as the venue's books and this script's names read it.
                let id = TABLE.render(order.order_client_id);
                if let Some(log) = &stop_log
                    && (order.order_type == vike_model::OrderType::Stop
                        || (order.order_type == vike_model::OrderType::Limit && order.reduce_only))
                {
                    // The venue takes the stop-loss (or take-profit) and keeps it; an `unanswered` one is never
                    // answered. A sidecar that adopts is sent a protection again after a restart: the price the venue
                    // still holds is TAKEN OVER (accepted, nothing added), and one it no longer holds is refused the
                    // way `StopPlan.java` refuses a stop with nothing to protect.
                    let book = format!("{log}.book");
                    let held = std::fs::read_to_string(&book)
                        .unwrap_or_default()
                        .lines()
                        .any(|l| l == id.as_str());
                    // `StopPlan.java` SETS the price on an open facing order that carries none: the re-arm a test watches
                    // `<log>.armed` for.
                    let open_facing = adopted_orders(log).iter().any(|o| {
                        o.state == "FILLED" && o.side == -order.side && o.symbol == order.symbol
                    });
                    if adopting && launches > 1 && !held && open_facing {
                        append_line(&book, id.as_str());
                        append_line(&format!("{log}.armed"), id.as_str());
                        emit(&Envelope::Event {
                            event: Box::new(Event::OrderAccepted(OrderAccepted {
                                order_client_id: order.order_client_id,
                                venue_order_id: Some("sl:FAKE-ORD".into()),
                                timestamp: order.timestamp,
                            })),
                        });
                        continue;
                    }
                    if adopting && launches > 1 && !held {
                        emit_said(
                            Event::OrderRejected(OrderRejected {
                                order_client_id: order.order_client_id,
                                timestamp: order.timestamp,
                                cause: None,
                                error: None,
                            }),
                            "no open long order to protect: a stop here is reduce-only, it never opens a \
                             position",
                        );
                        continue;
                    }
                    // `unanswered` is the first launch's alone: a later one TAKES IT OVER like any held protection.
                    if id != "unanswered" || launches > 1 {
                        if !held {
                            append_line(&book, id.as_str());
                        }
                        emit(&Envelope::Event {
                            event: Box::new(Event::OrderAccepted(OrderAccepted {
                                order_client_id: order.order_client_id,
                                venue_order_id: Some("sl:FAKE-1".into()),
                                timestamp: order.timestamp,
                            })),
                        });
                    }
                    continue;
                }
                if dies && id == "unanswered" {
                    // The session ends before the sidecar has said a word about this order.
                    emit(&Envelope::Fatal {
                        reason: "JForex session disconnected".into(),
                        class: None,
                        failure: None,
                        message: None,
                    });
                    std::process::exit(2);
                }
                if order.reduce_only && (mode == "reduce-flat" || mode == "reduce-flat-old-jar") {
                    // The venue holds nothing: `NettingPlan`'s refusal, nothing sent, nothing opened.
                    emit_said(
                        Event::OrderRejected(OrderRejected {
                            order_client_id: order.order_client_id,
                            timestamp: order.timestamp,
                            cause: (mode == "reduce-flat").then_some(RejectCause::NothingToReduce),
                            error: None,
                        }),
                        "reduce-only: no open long order to reduce (nothing is open, or what is open is \
                         already being closed): a reduce-only order never opens a position; this order was \
                         NOT sent",
                    );
                    continue;
                }
                // The first launch never answers an order whose order client id starts with `unanswered` (the venue may or
                // may not hold it, or have filled it: the census says which).
                if adopting && launches == 1 && id.as_str().starts_with("unanswered") {
                    continue;
                }
                if adopting && order.order_type == vike_model::OrderType::Limit {
                    // A resting limit: the venue takes it and it rests (the order a restart leaves for the next sidecar).
                    emit(&Envelope::Event {
                        event: Box::new(Event::OrderAccepted(OrderAccepted {
                            order_client_id: order.order_client_id,
                            venue_order_id: Some("FAKE-1".into()),
                            timestamp: order.timestamp,
                        })),
                    });
                    continue;
                }
                if mode == "unsettled" && order.order_type != vike_model::OrderType::Market {
                    // It rests at the venue: its cancel and its modify are what JForex leaves unanswered.
                    emit(&Envelope::Event {
                        event: Box::new(Event::OrderAccepted(OrderAccepted {
                            order_client_id: order.order_client_id,
                            venue_order_id: Some("11".into()),
                            timestamp: order.timestamp,
                        })),
                    });
                    continue;
                }
                if mode == "jar-lines" {
                    emit(&Envelope::Event {
                        event: Box::new(Event::OrderAccepted(OrderAccepted {
                            order_client_id: order.order_client_id,
                            venue_order_id: Some("FAKE-1".into()),
                            timestamp: order.timestamp,
                        })),
                    });
                    let file = argv.get(app_start(&argv) + 1).map_or("", String::as_str);
                    emit_jar_lines(file, id.as_str());
                    continue;
                }
                let refused = mode == "fill-reject" && id == "refused";
                if !refused {
                    emit(&Envelope::Event {
                        event: Box::new(Event::OrderAccepted(OrderAccepted {
                            order_client_id: order.order_client_id,
                            venue_order_id: Some("FAKE-1".into()),
                            timestamp: order.timestamp,
                        })),
                    });
                }
                if mode == "fill-reject" {
                    emit_said(
                        Event::OrderRejected(OrderRejected {
                            order_client_id: order.order_client_id,
                            timestamp: order.timestamp,
                            cause: None,
                            error: None,
                        }),
                        "fill rejected: scripted venue refusal",
                    );
                    continue;
                }
                if mode == "accept-die" {
                    // Die with the order accepted but never terminal: the client's
                    // reader-EOF drain must synthesize its rejection.
                    std::process::exit(1);
                }
                // The adopting mode's first launch dies after its accept of a market order named `DIE...`: the venue
                // may fill it (the census says whether it did).
                if dies || (adopting && launches == 1 && id.as_str().starts_with("DIE")) {
                    emit(&Envelope::Fatal {
                        reason: "JForex session disconnected".into(),
                        class: None,
                        failure: None,
                        message: None,
                    });
                    std::process::exit(2);
                }
                // Dual-publish (mirrors the real sidecar's Proto.orderFilled): the bare
                // FillEvent (Account folds position/PnL) then the OrderFilled wrap (FSM).
                let fill = FillEvent {
                    trade_id: "FAKE-1:1".into(),
                    order_client_id: order.order_client_id,
                    venue: vike_model::Venue::Dukascopy,
                    symbol: order.symbol,
                    side: order.side,
                    last_qty: order.qty,
                    last_price: order.price.unwrap_or(1.1),
                    commission: 0.0,
                    commission_asset: None,
                    liquidity_side: LiquiditySide::Taker,
                    timestamp: order.timestamp,
                    mark_price: None,
                    position_side: vike_model::events::PositionSide::Both,
                };
                emit(&Envelope::Event { event: Box::new(Event::Fill(fill.clone())) });
                emit(&Envelope::Event {
                    event: Box::new(Event::OrderFilled(OrderFilled {
                        order_client_id: order.order_client_id,
                        fill,
                        timestamp: order.timestamp,
                    })),
                });
            }
            Some(SidecarCommand::Cancel { order_client_id }) => {
                if mode == "unsettled" {
                    emit(&Envelope::Unsettled {
                        verb: UnsettledVerb::Cancel,
                        order_client_id,
                        reason: "no answer from Dukascopy within 2s (scripted)".into(),
                        new_qty: None,
                        new_price: None,
                        new_trigger_price: None,
                    });
                    continue;
                }
                if let Some(log) = &stop_log {
                    append_line(&format!("{log}.cancels"), &order_client_id);
                    if launches == 1 && order_client_id.starts_with("DIE") {
                        // The venue's book (`<log>.book`) is left as it is: the stop-losses outlive the sidecar.
                        emit(&Envelope::Fatal {
                            reason: "JForex session disconnected".into(),
                            class: None,
                            failure: None,
                            message: None,
                        });
                        std::process::exit(2);
                    }
                    let book = format!("{log}.book");
                    let before = std::fs::read_to_string(&book).unwrap_or_default();
                    let kept: Vec<String> = before
                        .lines()
                        .filter(|l| *l != order_client_id)
                        .map(str::to_string)
                        .collect();
                    std::fs::write(&book, kept.join("\n")).expect("book file");
                    // A sidecar that adopts answers a cancel of an id it knows nothing of, by name, instead of
                    // staying silent (`StrategyBridge.handleCancel`): known = a protection it holds or an order it adopted.
                    let adopted_here = adopted_order_client_ids(log).contains(&order_client_id);
                    if adopting
                        && launches > 1
                        && !adopted_here
                        && !before.lines().any(|l| l == order_client_id)
                    {
                        emit_said(
                            Event::OrderCancelRejected(vike_model::events::OrderCancelRejected {
                                order_client_id: key(&order_client_id),
                                timestamp: 0,
                                error: None,
                            }),
                            "the JForex sidecar knows no order with this order_client_id, so the cancel was \
                             NOT sent",
                        );
                        continue;
                    }
                }
                if dies {
                    emit(&Envelope::Fatal {
                        reason: "JForex session disconnected".into(),
                        class: None,
                        failure: None,
                        message: None,
                    });
                    std::process::exit(2);
                }
                emit(&Envelope::Event {
                    event: Box::new(Event::OrderCanceled(OrderCanceled {
                        order_client_id: key(&order_client_id),
                        timestamp: 0,
                        error: None,
                        cause: CancelCause::User,
                        filled_qty: None,
                    })),
                });
            }
            // The modify: echo the requested terms as `OrderModified` (the sidecar's ORDER_CHANGED_OK mapping), or
            // refuse in `modify-reject` mode (its ORDER_CHANGED_REJECTED mapping).
            Some(SidecarCommand::Modify {
                order_client_id,
                new_qty,
                new_price,
                new_trigger_price,
                timestamp: ts,
            }) => {
                if mode == "unsettled" {
                    emit(&Envelope::Unsettled {
                        verb: UnsettledVerb::Modify,
                        order_client_id,
                        reason: "no answer from Dukascopy within 2s (scripted)".into(),
                        new_qty,
                        new_price,
                        new_trigger_price,
                    });
                    continue;
                }
                if mode == "modify-reject" {
                    let refused = Event::OrderModifyRejected(OrderModifyRejected {
                        order_client_id: key(&order_client_id),
                        timestamp: ts,
                        denial: None,
                        error: None,
                    });
                    emit_said(refused, "scripted refusal");
                    continue;
                }
                emit(&Envelope::Event {
                    event: Box::new(Event::OrderModified(OrderModified {
                        order_client_id: key(&order_client_id),
                        venue_order_id: Some("FAKE-1".into()),
                        new_qty,
                        new_price,
                        new_trigger_price,
                        timestamp: ts,
                    })),
                });
            }
            // The price lane: the answer (a jar that gives them) and one tick per subscribed symbol (the real sidecar
            // sends the ticks as the market moves).
            Some(SidecarCommand::Subscribe { symbols }) => {
                for symbol in &symbols {
                    if answer_subscribe(symbol, &mode) {
                        // like the real sidecar, the terms go out at the instrument's first tick, BEFORE the tick
                        if mode != "ticks-no-terms" && mode != "terms-silent" {
                            emit(&Envelope::Terms(terms_of(symbol)));
                        }
                        emit_tick(symbol, &mode);
                    }
                }
            }
            Some(SidecarCommand::Unsubscribe { .. }) => {}
            Some(SidecarCommand::Recon { id }) => answer_reconcile(id, &mode, &argv),
            Some(SidecarCommand::Shutdown) => break,
            None => eprintln!("fake bridge: skipped unparseable line"),
        }
    }
}

/// Emit the `recon` envelope of question `id` from `body`, the answer's JSON minus `kind` and `id` (parsed as the real
/// envelope, so a body that is not one fails here and not in the reader).
fn emit_reconcile_body(id: u64, body: &str) {
    let mut value: serde_json::Value = serde_json::from_str(body).expect("the recon body is JSON");
    let object = value.as_object_mut().expect("the recon body is a JSON object");
    object.insert("kind".into(), "recon".into());
    object.insert("id".into(), id.into());
    let envelope: Envelope = serde_json::from_value(value).expect("the body is a recon envelope");
    emit(&envelope);
}

/// The `positions` of a `<log>.positions` file (`SYMBOL size average_price` per line): what the adopting mode's venue lists.
fn listed_positions(log: &str) -> Vec<vike_dukascopy::ReconcilePosition> {
    std::fs::read_to_string(format!("{log}.positions"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            Some(vike_dukascopy::ReconcilePosition {
                symbol: f.next()?.to_string(),
                size: f.next()?.parse().ok()?,
                average_price: f.next()?.parse().ok()?,
            })
        })
        .collect()
}

/// Answer one `recon` question the way the mode's venue would. The jar of the release before the query skips the command
/// (`no-recon`, `old-jar`); `recon <file>` answers from the file; the adopting mode answers from its census files; the
/// default modes list an empty venue. The netting modes answer from their book in `run_netting`.
fn answer_reconcile(id: u64, mode: &str, argv: &[String]) {
    const FLAT: &str = r#"{"orders":[],"positions":[]}"#;
    match mode {
        "no-recon" | "old-jar" => eprintln!("fake bridge: unknown cmd skipped: recon"),
        // The session ends with the question open: the reader's EOF must fail it at once, in words.
        "recon-die" => {
            emit(&Envelope::Fatal {
                reason: "JForex session disconnected".into(),
                class: None,
                failure: None,
                message: None,
            });
            std::process::exit(2);
        }
        "quiet" | "wedge-once" => {
            let log = argv.get(app_start(argv) + 1).expect("the quiet modes take a log path");
            append_line(&format!("{log}.recon"), &id.to_string());
            emit_reconcile_body(id, FLAT);
        }
        "recon" | "unsettled" => {
            let file = argv.get(app_start(argv) + 1).expect("recon takes a body file");
            let body = std::fs::read_to_string(file).unwrap_or_default();
            match body.trim() {
                "SILENT" => {}
                "WRONG-ID" => emit_reconcile_body(id + 1000, "{}"),
                "" => emit_reconcile_body(id, FLAT),
                body => emit_reconcile_body(id, body),
            }
        }
        "adopt-die-once" => {
            let log = argv.get(app_start(argv) + 1).expect("adopt-die-once takes a log path");
            let orders: Vec<vike_dukascopy::ReconcileOrder> = adopted_rows(log)
                .into_iter()
                .map(|(a, price, commission)| vike_dukascopy::ReconcileOrder {
                    order_id: a.order_id,
                    order_client_id: Some(a.order_client_id),
                    symbol: a.symbol,
                    side: a.side,
                    state: a.state,
                    command: String::new(),
                    order_type: None,
                    amount: a.amount,
                    requested: a.requested,
                    price,
                    stop_loss: a.stop_loss,
                    take_profit: a.take_profit,
                    commission,
                    created: 1,
                    filled: 0,
                })
                .collect();
            emit(&Envelope::Recon {
                id,
                orders: Some(orders),
                positions: Some(listed_positions(log)),
                foreign: 0,
                timestamp: 1,
                error: None,
            });
        }
        _ => emit_reconcile_body(id, FLAT),
    }
}

/// The netting modes' answer: every entry of the book is a FILLED order of the venue (no order client id: the book keeps none), and the
/// position is the net over them, as `NetPosition.java` computes it.
fn emit_reconcile_book(id: u64, book: &[OpenOrder], symbol: &str) {
    let orders: Vec<vike_dukascopy::ReconcileOrder> = book
        .iter()
        .enumerate()
        .filter(|(_, e)| e.1 > 0.0)
        .map(|(i, (side, qty, px))| vike_dukascopy::ReconcileOrder {
            order_id: format!("NET-O{i}").into(),
            order_client_id: None,
            symbol: symbol.to_string(),
            side: *side,
            state: "FILLED".to_string(),
            command: if *side > 0 { "BUY" } else { "SELL" }.to_string(),
            order_type: None,
            amount: *qty,
            requested: *qty,
            price: *px,
            stop_loss: 0.0,
            take_profit: 0.0,
            commission: 0.0,
            created: 1,
            filled: 2,
        })
        .collect();
    let mut size = 0.0;
    let mut notional = 0.0;
    for (side, qty, px) in book.iter().filter(|e| e.1 > 0.0) {
        let signed = *side as f64 * qty;
        size += signed;
        notional += signed * px;
    }
    let positions = if orders.is_empty() {
        Vec::new()
    } else {
        let avg_px = if size == 0.0 { 0.0 } else { notional / size };
        vec![vike_dukascopy::ReconcilePosition {
            symbol: symbol.to_string(),
            size,
            average_price: avg_px,
        }]
    };
    emit(&Envelope::Recon {
        id,
        orders: Some(orders),
        positions: Some(positions),
        foreign: u32::try_from(book.iter().filter(|e| e.1 > 0.0).count()).unwrap_or(0),
        timestamp: 1,
        error: None,
    });
}

/// The account currency the `ready` line states in `mode`: USD by default (the demo account's), none for the jars
/// of the releases before the field (`old-jar`, and `ticks-no-ccy` = a jar of the price lane's era that states no
/// currency), another money in `ccy-eur`, and a word that is no currency code in `ccy-bad`.
fn ready_currency(mode: &str) -> Option<String> {
    match mode {
        "old-jar" | "ticks-no-ccy" => None,
        "ccy-eur" => Some("EUR".to_string()),
        "ccy-bad" => Some("usd1".to_string()),
        _ => Some("USD".to_string()),
    }
}

/// The jar's `subscription` answer for one subscribed symbol, in the modes that give one; `false` = it declined the
/// symbol, which is then not quoted.
fn answer_subscribe(symbol: &str, mode: &str) -> bool {
    if mode == "ticks-no-acks" {
        return true;
    }
    let declined = mode == "ticks-nack" && symbol == "GBPUSD";
    let reason = if declined { "scripted decline: unknown instrument" } else { "" };
    emit(&Envelope::Subscription {
        symbol: symbol.to_string(),
        ok: !declined,
        reason: reason.to_string(),
    });
    !declined
}

/// The terms line the fake writes for `symbol`: the VENUE-DOCUMENTED figures (XAU/USD 1 oz step 1, XAG/USD 50 oz step 10,
/// COPPER.CMD/USD 20 step 1, a stock or index CFD 1 step 1, a currency pair 1000 step 1) on the SDK's own pip scales.
/// GAS.CMD/USD states 100 units per contract, the one the node must refuse.
fn terms_of(symbol: &str) -> vike_dukascopy::VenueTerms {
    let (class, min, step, pip, pip_scale, per_contract) = match symbol {
        "XAUUSD" => ("METAL", 1.0, 1.0, 0.01, 2, 1.0),
        "XAGUSD" => ("METAL", 50.0, 10.0, 0.01, 2, 1.0),
        "COPPER.CMD/USD" => ("CFD", 20.0, 1.0, 0.001, 3, 1.0),
        "GAS.CMD/USD" => ("CFD", 1.0, 1.0, 0.001, 3, 100.0),
        s if s.contains('/') => ("CFD", 1.0, 1.0, 0.01, 2, 1.0),
        "USDJPY" | "EURJPY" | "GBPJPY" => ("FOREX", 1000.0, 1.0, 0.01, 2, 1.0),
        _ => ("FOREX", 1000.0, 1.0, 0.0001, 4, 1.0),
    };
    let quote = symbol
        .rsplit('/')
        .next()
        .filter(|q| q.len() == 3)
        .unwrap_or(&symbol[symbol.len().saturating_sub(3)..]);
    vike_dukascopy::VenueTerms {
        symbol: symbol.to_string(),
        class: class.to_string(),
        min: Some(min),
        step: Some(step),
        max: Some(5.0e8),
        per_contract: Some(per_contract),
        pip: Some(pip),
        pip_scale: Some(pip_scale),
        tick_scale: Some(pip_scale + 1),
        quote: Some(quote.to_string()),
    }
}

/// One scripted tick for `symbol`, shaped by the mode (see the module doc). A bad mode spoils EURUSD only, so a test
/// that asks for EURUSD and then for another pair knows the bad tick was already judged when the second pair's good
/// one arrives (the fake answers, and the reader delivers, in order).
fn emit_tick(symbol: &str, mode: &str) {
    let now = vike_model::now_ms();
    let spoiled = symbol == "EURUSD";
    let (symbol, bid, time) = match mode {
        "ticks-stale" if spoiled => (symbol, 1.1, now - 60_000),
        "ticks-one-sided" if spoiled => (symbol, 0.0, now),
        "ticks-ghost" if spoiled => ("GBPUSD", 1.3, now),
        // The conversion pairs of the multi-currency money, at a plausible market (a USD account): a JPY pair
        // is about 150 yen to the dollar, a pound is about 1.35 dollars.
        _ if symbol == "USDJPY" => (symbol, 150.09, now),
        _ if symbol == "GBPUSD" => (symbol, 1.3499, now),
        _ => (symbol, 1.1, now),
    };
    let spread = if bid > 100.0 { 0.02 } else { 0.0002 };
    emit(&Envelope::Tick { symbol: symbol.to_string(), bid, ask: bid + spread, time });
}

/// One open position-per-order entry in the netting mode's book: (side, qty units, entry px).
type OpenOrder = (i32, f64, f64);

/// What `netting-die-once` keeps across launches: the venue's book in a file (it outlives a sidecar process), and
/// whether THIS launch dies once it has filled its first submit.
struct Persist {
    book: std::path::PathBuf,
    die_after_first_submit: bool,
}

/// The book a dead launch left, one `side qty px` line per open entry (none: an empty book).
fn load_book(path: &Path) -> Vec<OpenOrder> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        })
        .collect()
}

fn save_book(path: &Path, book: &[OpenOrder]) {
    let text: String = book.iter().map(|(side, qty, px)| format!("{side} {qty} {px}\n")).collect();
    std::fs::write(path, text).expect("book file");
}

/// The Java sidecar's net-position emulation in miniature (see `NettingPlan.java` /
/// `StrategyBridge.onMessage` ORDER_CLOSE_OK): opposing FILLED orders are closed in book order,
/// each close realized at that order's OWN entry on the venue side, and the authoritative
/// `position` line follows every fill — the exact stream shape the exec client re-anchors from.
fn run_netting(persist: Option<Persist>, sequence_base: u64) {
    let mut book: Vec<OpenOrder> = persist.as_ref().map(|p| load_book(&p.book)).unwrap_or_default();
    let mut trade_sequence = sequence_base;
    // The instrument of the book (the netting modes trade one): the last submit's, EURUSD until the first.
    let mut symbol = String::from("EURUSD");
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match command(&line) {
            Some(SidecarCommand::Submit { order }) => {
                symbol = order.symbol.to_string();
                let order_client_id = order.order_client_id;
                let px = order.price.unwrap_or(1.1);
                // Plan pass (NettingPlan candidate order): which opposing entries close, how much.
                let mut remaining = order.qty;
                let mut closes: Vec<(usize, f64)> = Vec::new();
                for (i, entry) in book.iter().enumerate() {
                    if remaining <= 0.0 {
                        break;
                    }
                    if entry.0 == order.side {
                        continue; // not opposing
                    }
                    let amt = remaining.min(entry.1);
                    closes.push((i, amt));
                    remaining -= amt;
                }
                if order.reduce_only {
                    // A reduce-only order never opens: nothing to close is refused, the surplus is dropped.
                    if closes.is_empty() {
                        emit_said(
                            Event::OrderRejected(OrderRejected {
                                order_client_id,
                                timestamp: order.timestamp,
                                cause: None,
                                error: None,
                            }),
                            "reduce-only: no open order to reduce; this order was NOT sent",
                        );
                        continue;
                    }
                    remaining = 0.0;
                }
                emit(&Envelope::Event {
                    event: Box::new(Event::OrderAccepted(OrderAccepted {
                        order_client_id,
                        venue_order_id: Some(format!("NET-{}", trade_sequence + 1).into()),
                        timestamp: order.timestamp,
                    })),
                });
                // Apply pass, one leg at a time: every non-final piece is an
                // OrderPartiallyFilled wrap, exactly one terminal OrderFilled per order client id (C2),
                // and the `position` line after EACH fill reflects the book at THAT moment
                // (like the real sidecar computing from engine.getOrders per ORDER_CLOSE_OK).
                let pieces = closes.len() + usize::from(remaining > 0.0);
                for (n, (i, amt)) in closes.iter().enumerate() {
                    book[*i].1 -= amt;
                    trade_sequence += 1;
                    emit_netting_fill(
                        n + 1 == pieces,
                        order_client_id,
                        &order.symbol,
                        order.side,
                        *amt,
                        px,
                        order.timestamp,
                        trade_sequence,
                    );
                    emit_position(&book, &order.symbol, order.timestamp);
                }
                book.retain(|e| e.1 > 0.0);
                if remaining > 0.0 {
                    book.push((order.side, remaining, px));
                    trade_sequence += 1;
                    emit_netting_fill(
                        true,
                        order_client_id,
                        &order.symbol,
                        order.side,
                        remaining,
                        px,
                        order.timestamp,
                        trade_sequence,
                    );
                    emit_position(&book, &order.symbol, order.timestamp);
                }
                if let Some(p) = &persist {
                    save_book(&p.book, &book);
                    if p.die_after_first_submit {
                        emit(&Envelope::Fatal {
                            reason: "JForex session disconnected".into(),
                            class: None,
                            failure: None,
                            message: None,
                        });
                        std::process::exit(2);
                    }
                }
            }
            Some(SidecarCommand::Cancel { order_client_id }) => {
                emit(&Envelope::Event {
                    event: Box::new(Event::OrderCanceled(OrderCanceled {
                        order_client_id: key(&order_client_id),
                        timestamp: 0,
                        error: None,
                        cause: CancelCause::User,
                        filled_qty: None,
                    })),
                });
            }
            Some(SidecarCommand::Modify { .. }) => {
                eprintln!("fake bridge: netting mode does not modify")
            }
            Some(SidecarCommand::Subscribe { .. } | SidecarCommand::Unsubscribe { .. }) => {
                eprintln!("fake bridge: netting mode prices nothing");
            }
            Some(SidecarCommand::Recon { id }) => emit_reconcile_book(id, &book, &symbol),
            Some(SidecarCommand::Shutdown) => break,
            None => eprintln!("fake bridge: skipped unparseable line"),
        }
    }
}

/// Dual-publish one fill (bare FillEvent then the FSM wrap), mirroring `Proto.orderFilled`.
fn emit_netting_fill(
    full: bool,
    order_client_id: OrderIdKey,
    symbol: &str,
    side: i32,
    qty: f64,
    px: f64,
    ts: i64,
    trade_sequence: u64,
) {
    let fill = FillEvent {
        trade_id: vike_model::events::TradeId::prefixed("NET:", trade_sequence),
        order_client_id,
        venue: vike_model::Venue::Dukascopy,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Taker,
        timestamp: ts,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    emit(&Envelope::Event { event: Box::new(Event::Fill(fill.clone())) });
    let event = if full {
        Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp: ts })
    } else {
        Event::OrderPartiallyFilled(OrderPartiallyFilled { order_client_id, fill, timestamp: ts })
    };
    emit(&Envelope::Event { event: Box::new(event) });
}

/// The venue-authoritative net position: signed unit sum + signed-weighted average entry over
/// the still-open entries (`NetPosition.java`'s law — economically the net basis even for a
/// mixed book). Fully-closed (zero-qty) entries are skipped, like CLOSED orders dropping out
/// of `engine.getOrders`.
fn emit_position(book: &[OpenOrder], symbol: &str, ts: i64) {
    let mut size = 0.0;
    let mut notional = 0.0;
    for (side, qty, px) in book.iter().filter(|e| e.1 > 0.0) {
        let signed = *side as f64 * qty;
        size += signed;
        notional += signed * px;
    }
    let avg_px = if size == 0.0 { 0.0 } else { notional / size };
    emit(&Envelope::Position {
        symbol: symbol.to_string(),
        size,
        average_price: avg_px,
        timestamp: ts,
    });
}
