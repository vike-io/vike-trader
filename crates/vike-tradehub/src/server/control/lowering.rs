//! Lowering a wire command into the core's real `Command`, and the mount spec a preview shares with it.

use super::*;
use vike_model::orders::client_id::OrderSessionsRead;

/// A mount the send would refuse, in the words `lower_command` refuses it with, so a preview cannot pass what the send
/// refuses: its account, its parameter table, the profile's refusals and its file fence (which asks the filesystem
/// and opens nothing). `None` for every other command.
pub(in crate::server) fn mount_refusal(cmd: &CommandWire) -> Option<HubRefusal> {
    let CommandWire::MountStrategy { file, .. } = cmd else { return None };
    if let Err(why) = mount_spec(cmd.clone()) {
        return Some(why);
    }
    crate::mount_factory::wire_file_refusal(file.as_deref()?)
        .map(|why| RefusalTradehubMountVerb::Refused { why }.into())
}

/// The [`MountSpec`] a `MountStrategy` frame states, judged by what reads nothing: the half of a mount's lowering a
/// preview shares with [`lower_command`], whose read of a script keeps what it read for the fold and so is the send's.
fn mount_spec(frame: CommandWire) -> Result<MountSpec, HubRefusal> {
    let CommandWire::MountStrategy {
        venue,
        account,
        symbol,
        interval,
        controller_id,
        file,
        name,
        rhai,
        params,
    } = frame
    else {
        return Err(RefusalTradehubMountVerb::NotAMount.into());
    };
    // ⚠ **THE WIRE CAN NAME ONE NOW, AND THE ARGUMENT THAT SAID IT MUST NOT IS ANSWERED
    // RATHER THAN DROPPED.** This arm hard-coded `account: None` and said why: *"a remote
    // peer mounting onto a second account would be naming a book the operator never armed
    // for that channel"*, with `ProfileDaemon::account` — a file the operator edits — as
    // the only door to a second account.
    //
    // What answers it is that the premise is not reachable. A peer cannot name a book the
    // operator never armed, because naming one resolves NOTHING: `mount_engine_resolution`
    // matches the label against the route keys of the engines this core actually runs, and
    // an account with no ACTIVE `account` row and no `__<LABEL>`
    // credentials has no engine and no route key. It is refused BY NAME. So the wire's
    // reach is exactly the set of books the operator already armed — which is the same
    // authority the profile door has, arrived at through a frame this peer signed.
    //
    // What the old comment got RIGHT and this keeps: absence still means the default
    // account, so every frame an existing client sends is unchanged, and
    // `ProfileDaemon::account` is untouched as the file-shaped door.
    //
    // `parse_wire_account` is the reader, and it is the same one the order plane uses:
    // `DEFAULT` is admitted here where `AccountLabel::parse` (an `account` row's label) refuses it,
    // because on the wire that
    // spelling is how a client says *"the unlabelled account, deliberately"* as opposed to
    // saying nothing at all.
    let account = match account
        .as_deref()
        .map(vike_model::accounts::account_keys::parse_wire_account)
        .transpose()
    {
        Ok(a) => a,
        Err(e) => return Err(field_refused("mount_strategy", "account", e)),
    };
    // `[strategy.params]`: the node wire carries JSON; `MountSpec` holds the profile
    // vocabulary's `Params`, which reads the JSON object directly. What a parameter table cannot hold (a `null`,
    // a non-object, an integer above `i64::MAX`) is a refusal, never a silent drop.
    let params: vike_model::params::Params = serde_json::from_value(params).map_err(|e| {
        HubRefusal::from(RefusalTradehubMountVerb::ParamsNotATable { why: e.to_string() })
    })?;
    // The interval's word, typed at this edge: one no bar interval reads is refused, never mounted at a width of 0.
    let interval = wire_interval("mount_strategy", &interval)?;
    // The venue's word, typed at this edge in the profile's refusal (`ProfileDaemon::mount_venue`, which the
    // validation below would raise for it): the spec holds a venue from here on.
    let venue = vike_model::Venue::from_word(&venue).ok_or_else(|| {
        let words = vike_model::Venue::WORDS.join(", ");
        mount_refused(
            crate::refusals::RefusalTradehubMountProfile::UnknownVenue { venue, words }.to_string(),
        )
    })?;
    // The strategy code is the SEND's alone (`lower_command`, which reads the store); a preview writes nothing.
    let spec = MountSpec {
        venue,
        symbol,
        interval,
        account,
        controller_id,
        file,
        name,
        rhai,
        params,
        order_client_id_code: None,
    };
    crate::mount_factory::validate_spec(&spec).map_err(mount_refused)?;
    Ok(spec)
}

/// [`RefusalTradehubCommand::FieldRefused`]: `verb`'s `field`, refused in `why`, another crate's words.
fn field_refused(verb: &'static str, field: &'static str, why: impl ToString) -> HubRefusal {
    RefusalTradehubCommand::FieldRefused { verb, field, why: why.to_string() }.into()
}

/// A frame's `interval` word typed where it enters (`BarInterval::from_word`), or `verb`'s field refusal naming it.
fn wire_interval(
    verb: &'static str,
    word: &str,
) -> Result<vike_marketdata::interval::BarInterval, HubRefusal> {
    vike_marketdata::interval::BarInterval::from_word(word)
        .ok_or_else(|| field_refused(verb, "interval", format!("`{word}` is no bar interval")))
}

/// [`RefusalTradehubMountVerb::Refused`]: a mount refused in words this verb does not own (the profile vocabulary, the strategy
/// file's fence and read, its strategy code).
fn mount_refused(why: String) -> HubRefusal {
    RefusalTradehubMountVerb::Refused { why }.into()
}

/// A wire release as the model's, its price condition on the symbol the release names, else on `order_symbol`
/// (the order's own), read on the venue it names, else on `order_venue` (the order's own), or why it cannot be one:
/// a level at or below zero (JSON carries no non-finite number), a blank symbol, a symbol or a venue with no
/// condition to read it, a venue that is no roster id (`vike_model::price_source`), and another venue with
/// no symbol (the venues spell one instrument differently). A condition naming the ORDER's own venue is written
/// `venue: None`, today's stored form. Whether an engine trades that symbol needs the roster:
/// [`super::super::refusal::release_symbol_refusal`]'s on the order's venue, [`super::super::refusal::release_venue_refusal`]'s on
/// another. The refusal is the submit's whole answer, `submit: `release` — …`.
fn model_release(
    r: vike_tradehub_client::wire::OrderReleaseWire,
    order_symbol: &str,
    order_venue: &str,
) -> Result<OrderRelease, HubRefusal> {
    use vike_tradehub_client::wire::OrderReleasePriceWire;
    let price = match r.price {
        None => None,
        Some(OrderReleasePriceWire::Above(level)) => Some((level, OrderReleasePriceSide::Above)),
        Some(OrderReleasePriceWire::Below(level)) => Some((level, OrderReleasePriceSide::Below)),
    };
    if let Some((level, _)) = price
        && (!level.is_finite() || level <= 0.0)
    {
        return Err(RefusalTradehubCommand::ReleaseLevelNotAPrice { level }.into());
    }
    let symbol = match (&price, r.symbol.as_deref().map(str::trim)) {
        (None, Some(named)) => {
            return Err(RefusalTradehubCommand::ReleaseSymbolWithoutCondition {
                symbol: named.to_string(),
            }
            .into());
        }
        (_, Some("")) => return Err(RefusalTradehubCommand::ReleaseSymbolBlank.into()),
        (_, named) => named.unwrap_or(order_symbol),
    };
    let venue = match r.venue.as_deref() {
        None => None,
        Some(named) if price.is_none() => {
            return Err(RefusalTradehubCommand::ReleaseVenueWithoutCondition {
                venue: named.to_string(),
            }
            .into());
        }
        Some(named) if named == order_venue => None,
        Some(named) => {
            let venue =
                price_source(named).map_err(|why| field_refused("submit", "release", why))?;
            if r.symbol.is_none() {
                return Err(RefusalTradehubCommand::ReleaseVenueWithoutSymbol {
                    venue: named.to_string(),
                }
                .into());
            }
            Some(venue)
        }
    };
    let price =
        price.map(|(level, side)| OrderReleasePrice { symbol: symbol.into(), level, side, venue });
    Ok(OrderRelease { at: r.at, price })
}

/// A `Submit`'s order-terms refusal (`vike_model::order_terms_refusal`) in the words
/// [`lower_command`] refuses it with. The dry run says it too (`preview.rs`'s `door_refusal`), the
/// one lowering refusal it does and only as the lowering's first fault, so a Preview and a Command
/// answer a trigger-less stop alike.
///
/// Beside the rule, a `trail` on any kind but the trailing ones is refused: the rule leaves it to its
/// backtest meaning, and `vike_model::OrderResting::from_request` would lower it as a trailing stop in a paper
/// book, a kind the sender did not name (a `trail_percent` there is the rule's own refusal). A peg whose anchor
/// is no word of ours is [`model_peg`]'s refusal, [`lower_command`]'s earlier fault, so the rule here judges only a
/// peg that reads.
///
/// After the terms, a limit's ATTRIBUTES (`vike_model::attributes_refusal`, judged with the order's lifetime; a
/// lifetime word that does not read is the lowering's earlier fault) and a stop's ADJUSTMENT
/// (`vike_model::stop_adjust_refusal`), each naming its field.
pub(in crate::server) fn submit_terms_refusal(
    order_type: &OrderType,
    req: &vike_tradehub_client::wire::OrderRequestWire,
) -> Option<HubRefusal> {
    let stray_trail: Option<HubRefusal> =
        req.trail.filter(|_| !order_type.is_trailing()).map(|trail| {
            RefusalTradehubCommand::StrayTrail { order_type: order_type.to_string(), trail }.into()
        });
    let peg = req.peg.as_ref().and_then(|p| model_peg(p).ok());
    let tif = req
        .time_in_force
        .as_deref()
        .and_then(|word| TimeInForce::parse(word).ok())
        .unwrap_or_default();
    stray_trail
        .or_else(|| {
            order_terms_refusal(
                order_type,
                req.price,
                req.trigger_price,
                req.trail,
                req.limit_offset,
                peg.as_ref(),
                req.trail_percent,
            )
            .map(|why| RefusalTradehubCommand::SubmitTerms { why: why.to_string() }.into())
        })
        .or_else(|| {
            attributes_refusal(order_type, tif, req.attributes.as_ref())
                .map(|why| RefusalTradehubCommand::SubmitAttributes { why: why.to_string() }.into())
        })
        .or_else(|| {
            stop_adjust_refusal(order_type, req.side, req.trigger_price, req.adjust.as_ref())
                .map(|why| RefusalTradehubCommand::SubmitAdjust { why: why.to_string() }.into())
        })
}

/// The wire peg as the model's, or why it is none: an anchor word that is not one of the four, exactly. The refusal
/// is the submit's whole answer, `submit: `peg` — …`.
fn model_peg(p: &vike_tradehub_client::wire::OrderPegWire) -> Result<OrderPeg, HubRefusal> {
    let anchor = OrderPegAnchor::parse(&p.anchor).ok_or_else(|| {
        HubRefusal::from(RefusalTradehubCommand::PegAnchorUnknown {
            anchor: p.anchor.clone(),
            accepted: OrderPegAnchor::accepted_words(),
        })
    })?;
    Ok(OrderPeg { anchor, offset: p.offset })
}

/// Lower ONE [`CommandWire`] into the core's real `(Command, order client id)` — the TOTAL mapping (every wire
/// variant maps). The returned `order_client_id` is what the [`vike_tradehub_client::proto::Response::Ack`] echoes: the order-client-id for
/// order-scoped verbs, empty for the account-wide ones (mass-cancel / flatten / close-all /
/// trading-state). `Err(refusal)` is a request the server refuses to lower — answered as the refusal frame
/// ([`vike_tradehub_client::proto::Response::Refused`]), never silently dropped. Every text id it carries (a submit's, a
/// cancel's, a modify's, a group's) is parsed into `sessions` here, once, on the door's thread: the core's table for a
/// command that is sent (`CommandSink::order_sessions`).
pub(in crate::server) fn lower_command(
    wc: CommandWire,
    sessions: &dyn OrderSessionsRead,
) -> Result<(Command, String), HubRefusal> {
    match wc {
        CommandWire::Submit(req) => {
            // SECURITY / idempotency policy: the NETWORK path must pre-mint its own order client id. An empty
            // one would let the runtime mint (fine in-process, but a remote peer then has no stable
            // handle to cancel/dedup by), so it is refused rather than lowered.
            if req.order_client_id.trim().is_empty() {
                return Err(RefusalTradehubCommand::SubmitOrderClientIdMissing.into());
            }
            let order_client_id = req.order_client_id.clone();
            // `parse_wire_account` is the ONE parser for this field, and it is the same one
            // `MountStrategy`'s arm below calls — so `DEFAULT` is admitted here exactly as it is
            // there, and the reserved spelling stays that function's business, not this arm's.
            // Absence still means the default account, so every pre-existing client's frame
            // lowers byte-identically. A malformed label is REFUSED here, not swallowed into
            // `None`: `None` routes to the venue's default book, and turning a typo'd account
            // name into a silent trade on the wrong book is exactly the misroute this field
            // exists to delete.
            let account = match req
                .account
                .as_deref()
                .map(vike_model::accounts::account_keys::parse_wire_account)
                .transpose()
            {
                Ok(a) => a,
                Err(e) => return Err(field_refused("submit", "account", e)),
            };
            // The INPUT door (`OrderType::parse`): the wire keeps the kind a string, trimmed and
            // case-insensitive here, so a word that is not one of ours is REFUSED, naming the
            // accepted words — never lowered into a kind every adapter would coerce into a market
            // order.
            let order_type = match OrderType::parse(&req.order_type) {
                Ok(t) => t,
                Err(e) => return Err(field_refused("submit", "order_type", e)),
            };
            // The LIFETIME (`time_in_force`, the second INPUT door of this arm): absent is the default
            // `gtc`, which is every frame sent before the field existed. A word that is not one of ours
            // is REFUSED naming the accepted ones, never lowered to `gtc` (an order the operator meant to
            // expire, or to keep off the book's taker side, would rest as a plain limit). The same
            // `lifetime_refusal` the CLI applies first judges the pair with the order's kind: a
            // lifetime belongs to a LIMIT order and `gtd` needs a future expiry.
            let time_in_force =
                match req.time_in_force.as_deref().map(TimeInForce::parse).transpose() {
                    Ok(t) => t.unwrap_or_default(),
                    Err(e) => return Err(field_refused("submit", "time_in_force", e)),
                };
            let now = vike_model::now_ms();
            if let Some(why) =
                lifetime_refusal(&order_type, time_in_force, req.gtd_expiry, None, now)
            {
                return Err(field_refused("submit", "time_in_force", why));
            }
            // The RELEASE (`release`, a mirror of the model's), by the same rule once the lifetime passed: a
            // past one is a clock in the wrong unit, and a `gtd` order must not expire before it. Its price
            // condition reads the symbol and the venue it names, else the ORDER's own, at a level above zero.
            let release = req
                .release
                .clone()
                .map(|r| model_release(r, &req.symbol, &req.venue))
                .transpose()?;
            if let Some(why) =
                lifetime_refusal(&order_type, time_in_force, req.gtd_expiry, release, now)
            {
                return Err(field_refused("submit", "release", why));
            }
            // The PEG (`peg`, a mirror of the model's): an anchor word that is not one of ours is REFUSED
            // naming the four, never read as another; whether the kind takes a peg is the terms rule's, next.
            let peg = req.peg.as_ref().map(model_peg).transpose()?;
            // The PRICES, by the one rule the CLI and the MCP tool apply first: a trigger kind with no
            // trigger to fire at would leave as the plain order its `price` makes (hyperliquid signed a
            // trigger-less `stop_limit` as a resting limit), so it is refused here, before the `Ack`. Then the
            // attributes and the adjustment, by their rules.
            if let Some(refusal) = submit_terms_refusal(&order_type, &req) {
                return Err(refusal);
            }
            // The DISPLAY, by the one rule the CLI and the MCP tool apply first: on a limit order only, above
            // zero and below the quantity, so no venue is handed a slice that hides nothing.
            if let Some(why) = display_refusal(&order_type, req.qty, req.display_quantity) {
                return Err(field_refused("submit", "display_quantity", why));
            }
            // The venue and the symbol, typed here, once (a word no venue holds refused naming the known ones).
            let (venue, symbol) =
                (lower_venue("submit", &req.venue)?, lower_symbol("submit", &req.symbol)?);
            let order = OrderRequest {
                order_client_id: sessions.parse(&req.order_client_id),
                venue,
                symbol,
                side: req.side,
                qty: req.qty,
                order_type,
                price: req.price,
                trigger_price: req.trigger_price,
                reduce_only: req.reduce_only,
                time_in_force,
                gtd_expiry: req.gtd_expiry,
                account,
                display_quantity: req.display_quantity,
                release,
                trail: req.trail,
                limit_offset: req.limit_offset,
                peg,
                attributes: req.attributes,
                trail_percent: req.trail_percent,
                adjust: req.adjust,
                ..Default::default()
            };
            Ok((Command::Order(OrderIntent::Submit(Box::new(order))), order_client_id))
        }
        // A cancel's and a modify's id, parsed once: an id the core's table never held was refused before the `Ack`
        // (`unknown_order_refusal`), so a parse here files no stranger's text in the core's foreign table.
        CommandWire::Cancel(order_client_id) => Ok((
            Command::Order(OrderIntent::Cancel(sessions.parse(&order_client_id))),
            order_client_id,
        )),
        CommandWire::Modify { order_client_id, new_qty, new_price, new_trigger_price } => {
            // A trigger is a PRICE to fire at: zero and below mean nothing (JSON carries no non-finite
            // number). Whether the order HAS a trigger is `modify_price_refusal`'s, which needs the book.
            if let Some(t) = new_trigger_price
                && (t.is_nan() || t <= 0.0)
            {
                return Err(RefusalTradehubCommand::ModifyTriggerNotAPrice { trigger: t }.into());
            }
            Ok((
                Command::Order(OrderIntent::Modify {
                    order_client_id: sessions.parse(&order_client_id),
                    new_qty,
                    new_price,
                    new_trigger_price,
                }),
                order_client_id,
            ))
        }
        // THE RISK-REDUCING TRIO carry their account through now. These three used to destructure
        // as `{ venue, symbol, .. }` — the `..` swallowed the account, so a `close-all
        // binance/ALT` reached the core as `close-all binance` and fanned over every account of the
        // exchange. The reader is the submit arm's (`lower_reduce_account`, over the ONE parser),
        // and absence still lowers to `None`, which the core fans out exactly as before: the
        // account-less frame every existing client sends is unchanged, the panic button included.
        CommandWire::MassCancel { venue, symbol, account } => {
            let account = lower_reduce_account("mass_cancel", account.as_deref())?;
            let venue = venue.as_deref().map(|v| lower_venue("mass_cancel", v)).transpose()?;
            let symbol = symbol.as_deref().map(|s| lower_symbol("mass_cancel", s)).transpose()?;
            Ok((Command::Order(OrderIntent::MassCancel { venue, symbol, account }), String::new()))
        }
        CommandWire::Flatten { venue, symbol, account } => {
            let account = lower_reduce_account("flatten", account.as_deref())?;
            let venue = lower_venue("flatten", &venue)?;
            let symbol = lower_symbol("flatten", &symbol)?;
            Ok((Command::Order(OrderIntent::Flatten { venue, symbol, account }), String::new()))
        }
        CommandWire::MarketExit { venue, account } => {
            let account = lower_reduce_account("market_exit", account.as_deref())?;
            let venue = venue.as_deref().map(|v| lower_venue("market_exit", v)).transpose()?;
            Ok((Command::Order(OrderIntent::MarketExit { venue, account }), String::new()))
        }
        CommandWire::SetTradingState(ws) => Ok((Command::SetTradingState(ws), String::new())),
        // STRATEGY-level write (split-plane B4): the wire carries the core's own externally-tagged
        // `StrategyParams` JSON (delegated, not mirrored — see the variant's doc in the client
        // crate), so lowering IS a deserialize into the journaled schema. An undecodable payload is
        // REFUSED here — answered as the refusal frame, never silently dropped — which is also what
        // keeps "the daemon folds only params shapes the core itself defines" true by construction.
        // The empty order client id is the account-wide-verb convention (nothing order-scoped to echo).
        CommandWire::UpdateParams { venue, symbol, interval, mount_id, params } => {
            let params: StrategyParams = serde_json::from_value(params).map_err(|e| {
                HubRefusal::from(RefusalTradehubCommand::UpdateParamsUndecodable {
                    why: e.to_string(),
                })
            })?;
            let interval = wire_interval("update_params", &interval)?;
            // typed at this edge: a word that is no venue is refused here, never an Ack that retunes nothing
            let venue = lower_venue("update_params", &venue)?;
            let update = ParamsUpdate {
                venue,
                symbol,
                interval,
                mount_id: mount_id.map(Into::into),
                params,
            };
            Ok((Command::UpdateParams(Box::new(update)), String::new()))
        }
        // RUNTIME strategy MOUNT (split-plane B5): validate the SPEC at this edge with the daemon's
        // own profile machinery — `crate::mount_factory::validate_spec` runs the SAME
        // `ProfileDaemon` refusals a `[strategy]` table faces at load (no file, the retired
        // `name`/`rhai`, the path rule, the Rhai numeric rule), so a remote peer gets a refusal
        // frame carrying the profile vocabulary's own message instead of a silent
        // recent-events note. RESOLUTION (reading the file, its header and params checks,
        // compiling or opening the strategy) still happens in the core via the injected
        // `CoreConfig::strategy_factory` (which validates AGAIN — this edge is UX, the factory is
        // the authority); a refusal the core raises later (duplicate LIVE id, unknown venue, the
        // file's own) surfaces in recent-events, the `UpdateParams` unknown-target contract. The
        // empty order client id is the account-wide-verb convention. A `file` met here came over the wire, so
        // it is fenced, and the file is read HERE rather than on the fold (`crate::mount_factory`'s
        // module doc).
        mount @ CommandWire::MountStrategy { .. } => {
            let mut spec = mount_spec(mount)?;
            if let Some(file) = spec.file.as_deref() {
                crate::mount_factory::read_wire_file(file).map_err(mount_refused)?;
            }
            // The mount's strategy code (decision 0270), read here on the connection's thread, never on the fold.
            let settings = crate::tradehub_cli::settings::booted_settings_dir();
            spec.order_client_id_code =
                crate::mount_factory::runtime_mount_order_client_id_code(settings, &spec)
                    .map_err(mount_refused)?;
            Ok((Command::MountStrategy(Box::new(spec)), String::new()))
        }
        // RUNTIME strategy UNMOUNT (split-plane B5): total except for an empty id (which can name
        // nothing). The core cancels the mount's attributed resting orders before removal — the
        // documented safe default (`vike_core`'s `unmount_strategy_runtime` arm is the authority).
        CommandWire::UnmountStrategy { controller_id, position } => {
            if controller_id.trim().is_empty() {
                return Err(empty_field("unmount_strategy", "mount id"));
            }
            Ok((Command::UnmountStrategy { controller_id, position }, String::new()))
        }
        // The operator's RECONCILE verb: the id is a held divergence's `ReconcileAlertViewWire::id`, and an
        // id the core does not hold is a recent-events note there, not an error here (the same
        // "unknown id is not a crash" contract `Command::ConfirmReconcile` documents). The empty order client id
        // is the account-wide-verb convention.
        CommandWire::ReconcileConfirm { id } => Ok((Command::ConfirmReconcile(id), String::new())),
        // The operator's CANCEL of one held `UnknownOrder` row (decision 0196, rule (b)): the id is a
        // held row's `ReconcileAlertViewWire::id`, and every refusal (an id not held, a row of another kind or
        // tier, one with no id the venue can cancel by) is the core's note and WARN, not an error here.
        CommandWire::ReconcileCancel { id } => {
            Ok((Command::CancelReconcileOrder(id), String::new()))
        }
        // The operator's PER-VENUE RESUME (decision 0180): the core releases the link dead-man's
        // halt of ONE venue. An empty venue can name nothing; a venue the node does not run was
        // refused before this point (`venue_refusal`, off `addressed_venue`), and one the link
        // dead-man holds nothing for is the core's refusal (a WARN and a note), because only the
        // fold knows what the latch holds. The empty order client id is the account-wide-verb convention.
        CommandWire::ResumeVenue { venue, force } => {
            if venue.trim().is_empty() {
                return Err(empty_field("resume_venue", "venue"));
            }
            let venue = lower_venue("resume_venue", &venue)?;
            Ok((Command::ResumeVenue { venue, force }, String::new()))
        }
        // ONE ACCOUNT's trading state: the book is the KEY, read here once (the venue's exact word and the parsed
        // label, the core's own resolution), so `DEFAULT` is the venue's default account. A malformed label, or a
        // venue word no build knows, is REFUSED here,
        // before the `Ack`: it is never read as another book (the submit arm's rule). An account the
        // node does not run was refused earlier (`account_refusal`, off the published roster); on an
        // unpublished roster the core's refusal is a note, and nothing moves.
        CommandWire::SetAccountTradingState { venue, account, state } => {
            if venue.trim().is_empty() {
                return Err(empty_field("set_account_trading_state", "venue"));
            }
            // Absent: the one account `one_account_addressed` left bare, the default one.
            let label = account
                .as_deref()
                .map_or(Ok(vike_model::accounts::account_keys::AccountLabel::Default), |text| {
                    vike_model::accounts::account_keys::parse_wire_account(text)
                })
                .map_err(|e| field_refused("set_account_trading_state", "account", e))?;
            let route_key = account_of(&venue, label).ok_or_else(|| {
                field_refused(
                    "set_account_trading_state",
                    "venue",
                    AccountRefError::UnknownVenue(venue),
                )
            })?;
            Ok((Command::SetAccountTradingState { route_key, state }, String::new()))
        }
        // THE GIVE-BACK of one admitted symbol (decision 0205): the book is the KEY, read here once (`DEFAULT` is the
        // venue's default account), and a malformed label or an unknown venue word is REFUSED here before the `Ack`
        // (never read as another book). The statement is an `AdmitSymbol` that states `release`: the engine decides
        // what it may give back. An account the node does not run was refused earlier (`account_refusal`), and the
        // symbol's spelling was settled by `plan_unadmit` against the published block.
        CommandWire::UnadmitSymbol { venue, account, symbol } => {
            if venue.trim().is_empty() {
                return Err(empty_field("unadmit_symbol", "venue"));
            }
            if symbol.trim().is_empty() {
                return Err(empty_field("unadmit_symbol", "symbol"));
            }
            let label = account
                .as_deref()
                .map_or(Ok(vike_model::accounts::account_keys::AccountLabel::Default), |text| {
                    vike_model::accounts::account_keys::parse_wire_account(text)
                })
                .map_err(|e| field_refused("unadmit_symbol", "account", e))?;
            let route_key = account_of(&venue, label).ok_or_else(|| {
                field_refused("unadmit_symbol", "venue", AccountRefError::UnknownVenue(venue))
            })?;
            Ok((
                Command::AdmitSymbol(Box::new(SymbolAdmission::releasing(
                    route_key,
                    symbol.trim(),
                ))),
                String::new(),
            ))
        }
        // THE UN-LATCH of one mount's budget (decision 0239): total except for an empty id, which can name no mount.
        // The id was settled against the published rows by `plan_unlatch`, and the core sanitizes it as it does
        // an unmount's; every other refusal (not latched, not flat, a live order) is the core's note and WARN.
        CommandWire::UnlatchMount { mount_id } => {
            if mount_id.trim().is_empty() {
                return Err(empty_field("unlatch_mount", "mount id"));
            }
            Ok((Command::UnlatchMount { mount_id: mount_id.into() }, String::new()))
        }
        // THE RESUME of a mount its not-active policy stopped (decision 0305): total except for an empty id. The core
        // sanitizes the id as it does an unmount's and refuses a mount it does not run or one that is not stopped.
        CommandWire::ResumeMount { mount_id } => {
            if mount_id.trim().is_empty() {
                return Err(empty_field("resume_mount", "mount id"));
            }
            Ok((Command::ResumeMount { mount_id: mount_id.into() }, String::new()))
        }
        // THE TP/SL BRACKET: the wire payload IS `OrderBracket`, field for field, so lowering is a
        // move — after `check_bracket`, which refuses before the `Ack` the VALUES the core would
        // only discover at RELEASE, with the entry already filled. The empty order client id is FORCED rather
        // than chosen: the runtime mints all three ids after this returns
        // (`vike_model::build_bracket`'s doc), so there is none to echo. That is the declared
        // exception to this function's pre-minted-id rule (`crates/vike-tradehub/CLAUDE.md`). Which
        // book it reaches, and whether that book's engine can hold it, was settled before this arm
        // ran (`account_refusal`'s bracket arm, then `bracket_refusal` in `accept_command`): this
        // function holds no roster, so it checks the frame only. The account is read by
        // `parse_wire_account`, the Submit arm's one parser: a malformed label is REFUSED here, never
        // swallowed into `None`, which would route the bracket to the venue's default book.
        CommandWire::Bracket(b) => {
            check_bracket(&b)?;
            let account = match b
                .account
                .as_deref()
                .map(vike_model::accounts::account_keys::parse_wire_account)
                .transpose()
            {
                Ok(a) => a,
                Err(e) => return Err(field_refused("bracket", "account", e)),
            };
            let spec = OrderBracket {
                venue: lower_venue("bracket", &b.venue)?,
                symbol: lower_symbol("bracket", &b.symbol)?,
                side: b.side,
                qty: b.qty,
                entry_price: b.entry_price,
                stop_loss: b.stop_loss,
                take_profit: b.take_profit,
                account,
                // The sender's group STEM (`bracket-stem`, decision 0270): the core derives the three leg ids from it
                // and refuses whole a stem that is no v2 stem or whose leg is in use; `None` mints them there. TYPED
                // here, where its text enters: its row and `U` (`OrderSessionsRead::key_of_stem`).
                order_client_id: b.order_client_id.map(|stem| sessions.key_of_stem(&stem)),
            };
            Ok((Command::Order(OrderIntent::Bracket(Box::new(spec))), String::new()))
        }
        // THE ORDER LIST: the wire payload IS `OrderList`, field for field, after its values are judged
        // (`model_order_list`, the half of `order_list_refusal` that needs no roster, which also refuses a leg
        // without its pre-minted id, the submit arm's rule). The `Ack` echoes every leg's id, comma-joined.
        CommandWire::OrderList(l) => {
            let spec = super::super::order_list::model_order_list(l, sessions)?;
            let order_client_ids: Vec<String> = spec
                .legs
                .iter()
                .filter_map(|leg| leg.order_client_id.map(|key| sessions.render(key).to_string()))
                .collect();
            Ok((Command::Order(OrderIntent::OrderList(Box::new(spec))), order_client_ids.join(",")))
        }
        // THE COMBO: the wire payload IS `OrderCombo`, field for field, after its values are judged (`model_combo`, the
        // whole of `combo_refusal`, which also refuses a combo without its pre-minted id, the submit arm's rule). The
        // `Ack` echoes that one id. Which book it reaches was settled before this arm ran (`one_account_addressed`,
        // `account_refusal`); what the venue takes is the core's verdict (`lower_combo`: a venue whose row takes no
        // combo, or a leg limit off a paper book, is a terminal reject by name).
        CommandWire::Combo(c) => {
            let spec = super::super::refusal::model_combo(c, sessions)?;
            let order_client_id: String = spec
                .order_client_id
                .map(|key| sessions.render(key).to_string())
                .unwrap_or_default();
            Ok((Command::Order(OrderIntent::Combo(Box::new(spec))), order_client_id))
        }
        // The REQ-7 settings write is NOT a core command: `accept_command` intercepts it and
        // lowers it onto disk ([`SettingsShowSource::apply_set_setting`]) before this function is
        // reached. The arm exists so the mapping stays total; a future surface that calls
        // `lower_command` directly gets an honest refusal, never a silent drop.
        CommandWire::SetSetting { .. } => Err(RefusalTradehubCommand::SetSettingNotCore.into()),
    }
}

/// **REFUSE a cancel or a modify naming an id the core's table never held** (minted, placed, restored or reported
/// here: every one of those is in it), in the core's words for an unheld cancel (`vike_core`'s `unheld_cancel_reason`),
/// before the `Ack`. The id is LOOKED UP (`OrderSessions::lookup`), never parsed: [`lower_command`]'s parse would
/// file a stranger's text in the core's foreign table for the process's life. `recon` is the published held rows: an
/// order the venue holds and this node does not know is one of its `UnknownOrder` rows. The send and the Preview
/// (`crates/vike-tradehub/src/server/preview.rs`'s `door_refusal`) ask it in the same place, off the same table.
pub(in crate::server) fn unknown_order_refusal(
    cmd: &CommandWire,
    sessions: &dyn OrderSessionsRead,
    recon: &[vike_execution::ReconcileAlertView],
) -> Option<HubRefusal> {
    let (verb, id) = match cmd {
        CommandWire::Cancel(id) => ("cancel", id),
        CommandWire::Modify { order_client_id, .. } => ("modify", order_client_id),
        _ => return None,
    };
    if sessions.lookup(id).is_some() {
        return None;
    }
    let unknown = recon
        .iter()
        .filter(|r| r.kind == vike_model::ReconcileDivergenceKind::UnknownOrder)
        .count();
    let why = if unknown == 0 {
        format!(
            "`{id}` is not in this node's order registry (never placed here, or a mistyped id), so nothing was \
             sent to the venue"
        )
    } else {
        format!(
            "`{id}` is not in this node's order registry, so nothing was sent to the venue. This node holds \
             {unknown} UnknownOrder row(s) for venue orders its registry does not know (see `vike-trader trade recon \
             ls`): an order placed before a restart is one of them and still rests at its venue. It cannot be \
             reached from here: cancel it at the venue"
        )
    };
    Some(field_refused(verb, "order_client_id", why))
}

/// [`RefusalTradehubCommand::EmptyField`]: `verb`'s naming field `what` is blank.
fn empty_field(verb: &'static str, what: &'static str) -> HubRefusal {
    RefusalTradehubCommand::EmptyField { verb, what }.into()
}

/// Read a risk-REDUCING verb's wire `account` for [`lower_command`] — `parse_wire_account`, the
/// ONE parser (so `DEFAULT` is admitted here exactly as the submit and mount arms admit it, and the
/// reserved spelling stays that function's business), with a malformed label REFUSED rather than
/// swallowed into `None`.
///
/// ⚠ The refusal matters MORE here than on a submit, and in the opposite direction. On a submit a
/// swallowed label routes to the default book; on a reducing verb `None` means *every account of
/// the venue* — so turning a typo'd `ALT` into `None` would widen a one-book cancel into a
/// whole-exchange one, which is the misroute this field exists to delete wearing its widest coat.
fn lower_reduce_account(
    verb: &'static str,
    account: Option<&str>,
) -> Result<Option<vike_model::accounts::account_keys::AccountLabel>, HubRefusal> {
    account
        .map(vike_model::accounts::account_keys::parse_wire_account)
        .transpose()
        .map_err(|e| field_refused(verb, "account", e))
}

/// A verb's venue word as the typed [`vike_model::Venue`] (a submit's, a group's, a reducing verb's): the one parse
/// of the wire's text (the exact word), and a word this build does not know is REFUSED naming the known ones, never
/// lowered onto no venue.
pub(in crate::server) fn lower_venue(
    verb: &'static str,
    word: &str,
) -> Result<vike_model::Venue, HubRefusal> {
    vike_model::Venue::from_word(word).ok_or_else(|| {
        let known = vike_model::Venue::WORDS.join(", ");
        field_refused(verb, "venue", format!("`{word}` is no venue (one of: {known})"))
    })
}

/// A verb's symbol text as a [`vike_marketdata::Symbol`], refused past
/// [`vike_marketdata::Symbol::MAX_READ_LEN`]: the journal's decode refuses such a symbol, so it is never journaled.
pub(in crate::server) fn lower_symbol(
    verb: &'static str,
    text: &str,
) -> Result<vike_marketdata::Symbol, HubRefusal> {
    if text.len() > vike_marketdata::Symbol::MAX_READ_LEN {
        let max = vike_marketdata::Symbol::MAX_READ_LEN;
        return Err(field_refused(verb, "symbol", format!("longer than {max} bytes")));
    }
    Ok(vike_marketdata::Symbol::new(text))
}

/// The audit VERB for a wire command — a stable, low-cardinality string for the audit record (read
/// off the wire command BEFORE it is consumed by [`lower_command`]).
pub(in crate::server) fn command_kind(wc: &CommandWire) -> &'static str {
    match wc {
        CommandWire::Submit(_) => "submit",
        CommandWire::Bracket(_) => "bracket",
        CommandWire::OrderList(_) => "order_list",
        CommandWire::Combo(_) => "combo",
        CommandWire::Cancel(_) => "cancel",
        CommandWire::Modify { .. } => "modify",
        CommandWire::MassCancel { .. } => "mass_cancel",
        CommandWire::Flatten { .. } => "flatten",
        CommandWire::MarketExit { .. } => "market_exit",
        CommandWire::SetTradingState(_) => "set_trading_state",
        CommandWire::UpdateParams { .. } => "update_params",
        CommandWire::MountStrategy { .. } => "mount_strategy",
        CommandWire::UnmountStrategy { .. } => "unmount_strategy",
        CommandWire::SetSetting { .. } => "set_setting",
        CommandWire::ReconcileConfirm { .. } => "recon_confirm",
        CommandWire::ReconcileCancel { .. } => "recon_cancel",
        CommandWire::ResumeVenue { .. } => "resume_venue",
        CommandWire::SetAccountTradingState { .. } => "set_account_trading_state",
        CommandWire::UnadmitSymbol { .. } => "unadmit_symbol",
        CommandWire::UnlatchMount { .. } => "unlatch_mount",
        CommandWire::ResumeMount { .. } => "resume_mount",
    }
}
