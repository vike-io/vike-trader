//! The submit's flag readers, which the one-shot `submit` and the REPL's both call, and the one rule over its terms;
//! and the one refusal of a missing `@` token (`price_token_missing`), which `bracket`, `oto` and `ladder` raise too.

use vike_model::{OrderAttributes, OrderStopAdjust, OrderType};
use vike_tradehub_client::wire::{OrderPegWire, OrderReleaseWire, OrderRequestWire};

use crate::exit::CliError;
use vike_client::refusals::RefusalClientSubmitRuleId;
use vike_client::verbs;

/// The one rule over a built submit's terms (`vike_client::verbs::submit_rules_refusal`: a trail off a trailing kind,
/// its prices, its display, its attributes, a stop's adjustment, its lifetime, its release, in that order, each the
/// `vike_model` rule the node's door applies again) as this door shows it, `submit: error [<id>]: <text>` (`<id>` its
/// `shown_id()`: the `vike_model` rule's own `order.terms.*` id where the variant carries one, the owner's B2), the text
/// opening with the flag it judged where the rule is one flag's (`--display`, `--at`), and for a lifetime named on an
/// order that is no limit (an auction aside) ending where this grammar puts a limit's price. The one-shot
/// `submit_verb` and the REPL's `parse_submit` each call it beside `verbs::unsizeable_submit_refusal`. PURE but for
/// the clock.
pub(crate) fn submit_rules_usage(req: &OrderRequestWire) -> Option<String> {
    use vike_model::TimeInForce;
    let refusal = verbs::submit_rules_refusal(req)?;
    let tif =
        req.time_in_force.as_deref().and_then(|w| TimeInForce::parse(w).ok()).unwrap_or_default();
    let off_a_limit = tif != TimeInForce::Gtc
        && !tif.is_auction()
        && OrderType::parse(&req.order_type) != Ok(OrderType::Limit);
    let hint = if refusal.id() == RefusalClientSubmitRuleId::Lifetime && off_a_limit {
        " (a lifetime needs a limit order: give @<price>)"
    } else {
        ""
    };
    // The flag the rule judged, where it is one flag's (this dialect's half: the MCP tool names its argument).
    let flag = match refusal.id() {
        RefusalClientSubmitRuleId::Display => "--display: ",
        RefusalClientSubmitRuleId::Release => "--at: ",
        _ => "",
    };
    let text = format!("{flag}{refusal}{hint}");
    Some(format!("submit: {}", vike_utility::errors::render_refusal(refusal.shown_id(), text)))
}

/// A submit's trail, limit offset and percent trail, in that order ([`trail_flags`]' answer).
pub(crate) type TrailTerms = (Option<f64>, Option<f64>, Option<f64>);

/// `--trail` / `--offset` / `--trail-percent` → the wire trail, limit offset and percent trail, or a usage
/// error for a value that is no number. A `--type pegged` order's `--offset` is its peg's ([`peg_flag`]),
/// never a limit offset. Which kind takes them and what the numbers must be (one distance, a percent above 0
/// and below 100) is [`submit_rules_usage`]'s, by the shared rule. The REPL's `parse_submit` calls it too.
/// PURE.
pub(crate) fn trail_flags(
    (trail, offset, trail_percent): (Option<&str>, Option<&str>, Option<&str>),
    order_type: &str,
) -> Result<TrailTerms, CliError> {
    // `order_type` is a wire word already (`trigger_order`'s), so the STORED door reads it exactly.
    let offset = offset.filter(|_| OrderType::from_stored(order_type) != OrderType::Pegged);
    let number = |what: &str, flag: &str, raw: Option<&str>| {
        raw.map(|raw| {
            raw.parse::<f64>()
                .map_err(|_| CliError::usage(format!("submit: not a {what}: {flag} {raw:?}")))
        })
        .transpose()
    };
    Ok((
        number("price", "--trail", trail)?,
        number("price", "--offset", offset)?,
        number("percent", "--trail-percent", trail_percent)?,
    ))
}

/// `--all-or-none` / `--sweep-to-fill` / `--discretion <amount>` → the wire attributes, or a usage error for
/// an amount that is no number. `None` unless one is named, so an order naming none is the frame it always
/// was (never an empty `attributes`). What they may ride (a limit order, a lifetime that fits) is
/// [`submit_rules_usage`]'s. The REPL's `parse_submit` calls it too. PURE.
pub(crate) fn attributes_flag(
    (all_or_none, sweep_to_fill, discretion): (bool, bool, Option<&str>),
) -> Result<Option<OrderAttributes>, CliError> {
    let discretionary_amount = discretion
        .map(|raw| {
            raw.parse::<f64>().map_err(|_| {
                CliError::usage(format!("submit: not an amount: --discretion {raw:?}"))
            })
        })
        .transpose()?;
    let a = OrderAttributes { all_or_none, sweep_to_fill, discretionary_amount };
    Ok((a != OrderAttributes::default()).then_some(a))
}

/// The six `--adjust-*` values as typed, [`adjust_flag`]'s input: each grammar fills one.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct AdjustTerms<'a> {
    pub(crate) at: Option<&'a str>,
    pub(crate) to: Option<&'a str>,
    pub(crate) stop: Option<&'a str>,
    pub(crate) limit: Option<&'a str>,
    pub(crate) trail: Option<&'a str>,
    pub(crate) trail_percent: Option<&'a str>,
}

/// The `--adjust-*` flags → the wire adjustment of a stop, or a usage error: a target or a target's price
/// without `--adjust-at`, an `--adjust-at` without `--adjust-to`, a value that is no number, and what
/// `vike_client::verbs::stop_adjust_from_terms` refuses (an unknown target, its stop missing, a term of
/// another target). `None` without any. Whether the numbers hold (the level on the protected side of the
/// stop, the target's stop on the near side of it, one trail) is [`submit_rules_usage`]'s. The REPL's
/// `parse_submit` calls it too. PURE.
pub(crate) fn adjust_flag(t: AdjustTerms<'_>) -> Result<Option<OrderStopAdjust>, CliError> {
    let usage = |msg: String| CliError::usage(format!("submit: {msg}"));
    let number = |flag: &str, raw: Option<&str>| {
        raw.map(|raw| raw.parse::<f64>().map_err(|_| usage(format!("not a price: {flag} {raw:?}"))))
            .transpose()
    };
    let Some(at) = number("--adjust-at", t.at)? else {
        let named = [t.to, t.stop, t.limit, t.trail, t.trail_percent].iter().any(Option::is_some);
        return if named {
            Err(usage(
                "--adjust-to and its prices need --adjust-at <price>: the level at which the stop \
                 is adjusted"
                    .to_string(),
            ))
        } else {
            Ok(None)
        };
    };
    let to = t.to.ok_or_else(|| {
        usage("--adjust-at needs --adjust-to stop|stop-limit|trailing".to_string())
    })?;
    verbs::stop_adjust_from_terms(
        at,
        to,
        number("--adjust-stop", t.stop)?,
        number("--adjust-limit", t.limit)?,
        number("--adjust-trail", t.trail)?,
        number("--adjust-trail-percent", t.trail_percent)?,
    )
    .map(Some)
    .map_err(|e| usage(format!("--adjust-to: {e}")))
}

/// `--peg <anchor>` / `--offset` → the wire peg, or a usage error: an anchor that is not `best | mid | market |
/// primary` (any case: `vike_client::verbs::peg_of_word`, the MCP tool's reader too), an offset that is no number.
/// No `--offset` is an offset of 0. Which kind takes a peg (`--type pegged`, and it needs one) and what the numbers
/// must be is [`submit_rules_usage`]'s, by the shared rule. The REPL's `parse_submit` calls it too. PURE.
pub(crate) fn peg_flag(
    (peg, offset): (Option<&str>, Option<&str>),
) -> Result<Option<OrderPegWire>, CliError> {
    let Some(word) = peg else {
        return Ok(None);
    };
    let offset = offset
        .map(|raw| {
            raw.parse::<f64>()
                .map_err(|_| CliError::usage(format!("submit: not a price: --offset {raw:?}")))
        })
        .transpose()?
        .unwrap_or(0.0);
    verbs::peg_of_word(word, offset)
        .map(Some)
        .map_err(|refusal| CliError::usage(format!("submit: {}", refusal.rendered())))
}

/// `--display <qty>` → the wire display quantity, or a usage error for a value that is no number. What it
/// may be is [`submit_rules_usage`]'s. The REPL's `parse_submit` calls it too. PURE.
pub(crate) fn display_flag(raw: Option<&str>) -> Result<Option<f64>, CliError> {
    raw.map(|raw| {
        raw.parse::<f64>().map_err(|_| {
            CliError::usage(format!("submit: not a display quantity: --display {raw:?}"))
        })
    })
    .transpose()
}

/// `--time-in-force` / `--expires` / `--post-only` → the wire lifetime word and the `gtd` expiry
/// (epoch ms), both `None` for the default `gtc` (so an order that names no lifetime is the frame it
/// always was). PURE.
///
/// What it reads, in the order it refuses:
///
/// - `--post-only` is its own lifetime (maker-only) and does not combine with `--time-in-force`;
///   `--time-in-force` takes the lifetimes `day | gtc | ioc | fok | gtd` and the auctions
///   `at-open | at-close`, any case, and nothing else (post-only is not a `--time-in-force` word: one
///   spelling);
/// - `--expires` is a UTC instant (`2026-11-01T12:00:00Z`) or epoch MILLISECONDS (a number small enough to be
///   seconds is refused: a good-till-date order that ends in 1970 is not what anyone typed).
///
/// Whether the pair hangs together with the order's kind (a lifetime other than `gtc` belongs to a limit order,
/// an auction to a market or a limit order, `gtd` needs an expiry in the future and nothing else takes one) is
/// [`submit_rules_usage`]'s, by `vike_model::lifetime_refusal`, the rule the node's door applies again. Whether
/// the VENUE can do it is not asked here: the node's capability row refuses by name. The REPL's
/// `parse_submit` calls it too, so the two grammars cannot come to differ.
pub(crate) fn lifetime_flags(
    tif: Option<&str>,
    expires: Option<&str>,
    post_only: bool,
) -> Result<(Option<String>, Option<i64>), CliError> {
    use vike_model::TimeInForce;
    let usage = |msg: String| CliError::usage(format!("submit: {msg}"));
    let lifetime = match (post_only, tif) {
        (true, Some(_)) => {
            return Err(usage(
                "--post-only is a lifetime of its own and does not combine with --time-in-force"
                    .to_string(),
            ));
        }
        (true, None) => TimeInForce::PostOnly,
        (false, None) => TimeInForce::Gtc,
        (false, Some(word)) => match TimeInForce::parse(word) {
            Ok(TimeInForce::PostOnly) => {
                return Err(usage(
                    "post-only is its own flag: write --post-only, not --time-in-force post-only"
                        .to_string(),
                ));
            }
            Ok(t) => t,
            Err(_) => {
                return Err(usage(format!(
                    "--time-in-force {word:?} is not a time in force - expected day, gtc, ioc, \
                     fok, gtd, at-open or at-close"
                )));
            }
        },
    };
    let expiry = expires.map(|when| instant_ms("--expires", when)).transpose().map_err(usage)?;
    let word = (lifetime != TimeInForce::Gtc).then(|| lifetime.as_word().to_string());
    Ok((word, expiry))
}

/// `--at` / `--when-price` → the wire release (hold the order on the node until then, and until the price
/// condition holds). A price condition rides a moment, so `--when-price` needs `--at`
/// (`vike_client::verbs::release_price_from_word` reads its word). `--when-price-on` names the venue that
/// condition reads, so it needs `--when-price`, whose word must name the symbol
/// (`vike_client::verbs::release_venue_from_word`, the roster rule `vike_model::price_source`); it
/// goes out as typed. `None` without either, so an order that names none is the frame it always was. Whether
/// the moment holds (in the future, and before a `gtd` expiry) is [`submit_rules_usage`]'s, by
/// `vike_model::lifetime_refusal`, the rule the node's door applies again. PURE. The REPL's `parse_submit`
/// calls it too.
pub(crate) fn release_flag(
    (at, when_price, when_price_on): (Option<&str>, Option<&str>, Option<&str>),
) -> Result<Option<OrderReleaseWire>, CliError> {
    let usage = |msg: String| CliError::usage(format!("submit: {msg}"));
    if when_price_on.is_some() && when_price.is_none() {
        return Err(usage(
            "--when-price-on needs --when-price <cond>: it names the venue whose price that \
             condition reads"
                .to_string(),
        ));
    }
    let when = match (at, when_price) {
        (None, None) => return Ok(None),
        (None, Some(_)) => {
            return Err(usage(
                "--when-price needs --at <when>: a held order is released at a moment, and the \
                 price condition is checked from then"
                    .to_string(),
            ));
        }
        (Some(when), _) => when,
    };
    let (price, symbol) = when_price
        .map(verbs::release_price_from_word)
        .transpose()
        .map_err(|e| usage(format!("--when-price: {e}")))?
        .unzip();
    let symbol = symbol.flatten();
    let venue = when_price_on
        .map(|venue| verbs::release_venue_from_word(venue, symbol.as_deref()))
        .transpose()
        .map_err(|e| usage(format!("--when-price-on: {e}")))?;
    let at = instant_ms("--at", when).map_err(usage)?;
    Ok(Some(OrderReleaseWire { at, price, symbol, venue }))
}

/// `--expires` / `--at` (`flag`): epoch MILLISECONDS or a UTC instant (`YYYY-MM-DDTHH:MM:SSZ`). A bare
/// number under 10^11 is seconds (10^11 ms is March 1973), and is refused rather than read as a 1970 instant.
fn instant_ms(flag: &str, when: &str) -> Result<i64, String> {
    let when = when.trim();
    if !when.is_empty() && when.bytes().all(|b| b.is_ascii_digit()) {
        return match when.parse::<i64>() {
            Ok(ms) if ms >= 100_000_000_000 => Ok(ms),
            Ok(_) => Err(format!(
                "{flag} {when} looks like epoch SECONDS; give milliseconds, or a UTC instant like \
                 2026-11-01T12:00:00Z"
            )),
            Err(_) => Err(format!("{flag} {when} is not a usable number")),
        };
    }
    vike_model::parse_utc_timestamp_ms(when).ok_or_else(|| {
        format!(
            "{flag} {when:?} is not a UTC instant like 2026-11-01T12:00:00Z (the Z is required) \
             or epoch milliseconds"
        )
    })
}

/// The refusal of an order line that wrote no `@` token where the token alone decides limit vs market, `verb`
/// being the line's own (`submit`, `bracket`, `oto`, `ladder`): `RefusalCliOrderLine::PriceTokenMissing`, rendered
/// `error [cli.trade.order.price_token_missing]: <verb>: no price token: ...`. A missing token used to MEAN a market
/// order, and PowerShell drops an unquoted `@60000`, so a limit typed there went out as a real market order.
/// [`trigger_order`] raises it for `submit` (the one-shot verb's and the REPL's), `bracket_verb` and the order lists'
/// `head_of` for theirs. PURE.
pub(crate) fn price_token_missing(verb: &'static str) -> CliError {
    CliError::usage(crate::refusals::RefusalCliOrderLine::PriceTokenMissing { verb }.rendered())
}

/// `--type` / `--trigger` → the wire order-type word and the trigger price of a native trigger
/// order, or `None` when neither flag was given (the order stays the limit or market order its
/// `@` token made). `price_token` is that token as written, without its `@` (`market` for
/// `@market`), `None` when the line wrote none. PURE.
///
/// **The `@` token is REQUIRED where it alone decides limit vs market**: a plain order (no `--type`)
/// and a `take-profit`. Either without one is [`price_token_missing`]'s refusal, never a market order.
/// Every other `--type` needs `@<price>` already (`stop-limit`) or refuses one, so for those a missing
/// token changes nothing and `@market` is not asked for.
///
/// The two flags come together: a trigger kind without a price to fire at, and a trigger price
/// without a kind, are both usage errors — `stop` and `take-profit` cannot be told apart from the
/// price alone. `stop-limit` is a stop whose fill is a limit, so it REQUIRES the `@price`; `stop`
/// carries only the trigger, so an `@price` with it is refused rather than passed on for a venue
/// adapter to read as it likes. `take-profit` takes `@<price>` (a limit-if-touched) or `@market` (a
/// market-if-touched; `vike_model::OrderRequest`'s docs). The word
/// is the platform's own (`OrderType::as_str`); the flag value is hyphenated, and the underscore
/// spelling the node prints is accepted too. A non-finite trigger is left to
/// [`verbs::unsizeable_submit_refusal`], and a limit at zero or below on a trigger kind to
/// [`submit_rules_usage`], which `submit_verb` calls next. The REPL's `parse_submit` calls all
/// three too, so the two grammars cannot come to differ on a trigger order.
///
/// `--type market-to-limit` is the one `--type` that is no trigger kind: a market order whose unfilled
/// remainder rests as a limit at the price of its first fill, so it takes neither `--trigger` nor an
/// `@<price>` (its limit is that first fill's), and its trigger price is `None`.
///
/// `--type trailing` / `trailing-limit` are the trigger kinds whose `--trigger` is OPTIONAL: it is the
/// activation (nothing trails until the price reaches it), and without it the stop trails at once. Their
/// trail and limit offset are [`trail_flags`]'; an `@<price>`, a missing trail or a zero activation is
/// [`submit_rules_usage`]'s to refuse, in the shared rule's words.
///
/// `--type trailing-take-profit` is the trailing kind that takes NO `--trigger` (refused here): its
/// activation would run the other way from a trailing stop's, and `vike_model::order_terms_refusal` refuses
/// one in this build. Its trail and optional offset are [`trail_flags`]', an `@<price>` [`submit_rules_usage`]'s.
///
/// `--type pegged` takes no `--trigger` (refused here); its peg is [`peg_flag`]'s, and an `@<price>` is
/// [`submit_rules_usage`]'s to refuse.
pub(crate) fn trigger_order(
    kind: Option<&str>,
    trigger: Option<&str>,
    price_token: Option<&str>,
) -> Result<Option<(&'static str, Option<f64>)>, CliError> {
    let has_price = price_token.is_some_and(|p| p != "market");
    // `--type` is read ONCE, through the model's input door (`OrderType::parse`: trimmed, ASCII
    // case-insensitive), the CLI's dashes standing for the model's underscores; the `&'static` row
    // of `OrderType::KNOWN` it names gives the wire word. A word the model does not know is `None`.
    let known: Option<&'static OrderType> = kind
        .and_then(|k| OrderType::parse(&k.replace('-', "_")).ok())
        .and_then(|parsed| OrderType::KNOWN.iter().find(|row| **row == parsed));
    let trailing = known.filter(|t| t.is_trailing());
    if trailing == Some(&OrderType::TrailingTakeProfit) && trigger.is_some() {
        return Err(CliError::usage(
            "submit: --type trailing-take-profit takes no --trigger: its activation would run the \
             other way from a trailing stop's, and this build refuses one (it trails from the \
             moment it rests)"
                .to_string(),
        ));
    }
    if let Some(kind) = trailing {
        let activation = trigger
            .map(|raw| {
                raw.parse::<f64>().map_err(|_| {
                    CliError::usage(format!("submit: not an activation price: --trigger {raw:?}"))
                })
            })
            .transpose()?;
        return Ok(Some((kind.as_str(), activation)));
    }
    if let Some(row) = known.filter(|t| **t == OrderType::MarketToLimit) {
        return match (trigger, has_price) {
            (Some(_), _) => Err(CliError::usage(
                "submit: --type market-to-limit takes no --trigger: it is a market order whose \
                 remainder rests as a limit at its first fill's price"
                    .to_string(),
            )),
            (None, true) => Err(CliError::usage(
                "submit: --type market-to-limit takes no @<price>: its limit is the price of its \
                 first fill"
                    .to_string(),
            )),
            (None, false) => Ok(Some((row.as_str(), None))),
        };
    }
    if let Some(row) = known.filter(|t| **t == OrderType::Pegged) {
        return match trigger {
            Some(_) => Err(CliError::usage(
                "submit: --type pegged takes no --trigger: the venue prices it off its --peg anchor"
                    .to_string(),
            )),
            None => Ok(Some((row.as_str(), None))),
        };
    }
    let (kind, trigger) = match (kind, trigger) {
        (None, None) if price_token.is_none() => return Err(price_token_missing("submit")),
        (None, None) => return Ok(None),
        (Some(kind), Some(trigger)) => (kind, trigger),
        (Some(_), None) => {
            return Err(CliError::usage("submit: --type needs --trigger <price>".to_string()));
        }
        (None, Some(_)) => {
            return Err(CliError::usage(
                "submit: --trigger needs --type stop|stop-limit|take-profit|trailing|trailing-limit"
                    .to_string(),
            ));
        }
    };
    // The trailing kinds, market-to-limit and pegged returned above, so a TRIGGER kind left here is a
    // stop, a stop-limit or a take-profit; a market or limit `--type` is not a trigger kind.
    let word = match known.filter(|t| t.is_trigger()) {
        Some(row) => row.as_str(),
        None => {
            return Err(CliError::usage(format!(
                "submit: --type {kind:?} is not a trigger kind - expected stop, stop-limit, \
                 take-profit, trailing, trailing-limit or trailing-take-profit, or market-to-limit \
                 or pegged (a limit or market order is spelled @<price> / @market)"
            )));
        }
    };
    let px: f64 = trigger
        .parse()
        .map_err(|_| CliError::usage(format!("submit: not a trigger price: {trigger:?}")))?;
    // A trigger is a PRICE: zero and below mean nothing to fire at (and NaN is no price). An
    // infinity is left to `verbs::unsizeable_submit_refusal`, which words it.
    if px.is_nan() || px <= 0.0 {
        return Err(CliError::usage(format!(
            "submit: --trigger must be a price above zero, got {trigger:?}"
        )));
    }
    match (known, has_price) {
        (Some(OrderType::StopLimit), false) => Err(CliError::usage(
            "submit: --type stop-limit needs the limit price as @<price>".to_string(),
        )),
        (Some(OrderType::Stop), true) => Err(CliError::usage(format!(
            "submit: --type {kind} takes no @<price> - only --trigger (use stop-limit for a limit \
             fill)"
        ))),
        (Some(OrderType::TakeProfit), _) if price_token.is_none() => {
            Err(price_token_missing("submit"))
        }
        _ => Ok(Some((word, Some(px)))),
    }
}
