//! The door's words on what will price a command, an emulated order, and a flatten with nothing to close.

use super::*;

/// **Why `cmd` is refused on a node that dials no price feed for its venue** (`limits`' [`ControlLimits::prices`]: a
/// paper-only node, `flags.tradehub_live` off, prices only the keyless venues it wired): an order (a submit, a bracket,
/// an order list, a combo) fills on its symbol's quotes and bars, and none reach such a venue here, so it would rest
/// unfilled without a word (the owner's "never silent", 2026-11-16). Every other command (a cancel, a mount, a read)
/// passes. The door and the Preview both ask it.
pub(crate) fn no_price_feed_refusal(
    cmd: &CommandWire,
    limits: &ControlLimits,
) -> Option<HubRefusal> {
    let order = matches!(
        cmd,
        CommandWire::Submit(_)
            | CommandWire::Bracket(_)
            | CommandWire::OrderList(_)
            | CommandWire::Combo(_)
    );
    // The command's venue read once, as `lower_venue` reads it: a word that names no venue is refused by name where the
    // command is lowered, never here as "no price".
    let venue = cmd.addressed_venue().filter(|_| order)?;
    let typed = vike_model::Venue::from_word(venue)?;
    if limits.prices(typed) {
        return None;
    }
    Some(
        RefusalTradehubCommand::NoPriceFeed {
            no_price: vike_tradehub_client::wire::no_price_feed(venue),
            venue: venue.to_string(),
        }
        .into(),
    )
}

/// **What a runtime mount is told when nothing will price it**, said at its start with the answer: on a venue the node
/// dials no price feed for, in [`no_price_feed_refusal`]'s words. A paper-only node wired its feeds once, at its start,
/// for the series its boot mounts traded ([`ControlLimits::fed_series`]), so a runtime mount on any other series of a
/// priced venue gets no bar either: the live arm's runtime bar lane rides a lease registry this mode has none of. `None`
/// for every other command, and on a live node.
pub(crate) fn runtime_mount_price_note(
    cmd: &CommandWire,
    limits: &ControlLimits,
) -> Option<String> {
    let CommandWire::MountStrategy { venue, symbol, interval, .. } = cmd else { return None };
    // Read once, as `lower_venue` reads it: a word that names no venue is refused by name with the mount.
    let typed = vike_model::Venue::from_word(venue)?;
    if !limits.prices(typed) {
        return Some(format!(
            "{}: this mount gets no price on this node and never trades",
            vike_tradehub_client::wire::no_price_feed(venue)
        ));
    }
    let fed = limits.fed_series()?;
    let fed = fed.iter().any(|k| {
        let (v, s) = (k.instrument.venue, k.instrument.symbol);
        v == typed && s == symbol.as_str() && k.interval.word().as_str() == interval
    });
    (!fed).then(|| {
        format!(
            "no price: this paper-only node wired its {venue} feed at its start, and no mount trades {symbol} {interval} \
             there, so this mount gets no bar and never trades (add it to the profile and restart to price it)"
        )
    })
}

/// **The EMULATED note** (decision 0275, in decision 0236's shape: one note on an ACCEPTED order, never a refusal):
/// a submit whose kind the addressed engine's venue does not hold is worked by the node, and the answer says so
/// with the route's word (`chase`, `iceberg`) and its one sentence (`vike_venues::OrderEmulationKind::note`). Judged as the
/// core judges it: `vike_venues::emulation_of` over the published engine's venue and tier, and only when the
/// order's child passes the row, since the core refuses the order otherwise and a refusal owes no note. `None` for
/// every other command, and on a surface that publishes no engine for the order's account.
pub(super) fn emulation_note(
    lowered: &Command,
    blocks: &[vike_execution::VenueBlock],
) -> Option<(&'static str, String)> {
    let Command::Order(OrderIntent::Submit(req)) = lowered else { return None };
    let key = account_of(req.venue.word(), req.account.unwrap_or_default())?;
    let engine = blocks.iter().find(|b| b.route_key == key)?;
    let route = vike_venues::emulation_of(req, engine.venue, engine.tier)?;
    vike_venues::preflight_order_at(&vike_venues::emulated_child(req), engine.venue, engine.tier)
        .ok()?;
    Some((route.as_word(), route.note(engine.venue)))
}

/// **The note a `Flatten`, or a `MarketExit` that names a book, owes when the engines it reaches show nothing to
/// close**, or `None`.
///
/// The core reads the position when it applies the command and mints nothing for a flat one, after the
/// `Ack` and in silence, so `flatten binance/DEFAULT BTCUSDT.P` and `close-all binance/DEFAULT` with the lane twin up
/// (the position is the twin's) and a mistyped symbol all read as a close that worked. A `MarketExit` that names no
/// book says nothing: the bare venue reaches both lanes, and the node-wide one every book.
/// The door's published blocks can say so first. Advice and never a refusal: they lag a fill that has just
/// landed, and the core's own read decides. An address the blocks do not cover says nothing (an empty
/// roster is the door's "cannot judge"; a label nobody can parse is `lower_command`'s refusal).
///
/// `route_keys` is who RUNS: a stopped account keeps its block for what it holds, and the core's fan-out skips it, so
/// its position is no reason to stay quiet (an empty roster is "cannot judge" here too).
pub(super) fn nothing_to_flatten_note(
    cmd: &CommandWire,
    blocks: &[vike_execution::VenueBlock],
    route_keys: &[AccountRef],
) -> Option<String> {
    let (venue, symbol, account) = match cmd {
        CommandWire::Flatten { venue, symbol, account } => (venue, Some(symbol), account),
        CommandWire::MarketExit { venue: Some(venue), account: account @ Some(_) } => {
            (venue, None, account)
        }
        _ => return None,
    };
    // A named account is that one engine; no account fans out over every engine of the venue.
    let named = match account.as_deref() {
        None => None,
        Some(text) => {
            let label = vike_model::accounts::account_keys::parse_wire_account(text).ok()?;
            // A venue no build knows has no block to read: nothing to say.
            Some(account_of(venue, label)?)
        }
    };
    let holds = |b: &vike_execution::VenueBlock| {
        b.positions.iter().any(|p| symbol.is_none_or(|s| p.symbol == *s) && p.size.abs() > 1e-12)
    };
    let runs =
        |b: &vike_execution::VenueBlock| route_keys.is_empty() || route_keys.contains(&b.route_key);
    // The command's word read once: one that names no venue reaches no block, and nothing is said.
    let typed = vike_model::Venue::from_word(venue);
    let of_venue = || blocks.iter().filter(|b| Some(b.venue) == typed);
    let reached: Vec<&vike_execution::VenueBlock> =
        of_venue().filter(|b| runs(b) && named.is_none_or(|key| b.route_key == key)).collect();
    if reached.is_empty() || reached.iter().any(|b| holds(b)) {
        return None;
    }
    let books: Vec<String> = reached.iter().map(|b| b.route_key.word()).collect();
    let hint = match of_venue().find(|b| holds(b)) {
        Some(b) if runs(b) => format!(
            "`{}` holds it: name that book, `{}`",
            b.route_key,
            vike_tradehub_client::wire::book_of_route_key(b.venue.word(), &b.route_key.word())
        ),
        Some(b) => format!(
            "`{}` holds it and that account is stopped, so no flatten reaches it until it runs again",
            b.route_key
        ),
        None => "Check the symbol against `trade position ls`".to_string(),
    };
    let books = books.join(", ");
    Some(match symbol {
        Some(symbol) => format!(
            "{symbol}: the node's published state shows no position on {books}, so this flatten closes nothing \
             unless a fill has just landed. {hint}"
        ),
        None => format!(
            "the node's published state shows no position on {books}, so this exit cancels that book's orders and \
             closes nothing unless a fill has just landed. {hint}"
        ),
    })
}
