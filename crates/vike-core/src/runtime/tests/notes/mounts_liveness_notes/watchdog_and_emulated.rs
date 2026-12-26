//! Every order-watchdog and emulated note renders back to its words.

use super::*;

/// Every `NoteCoreWatchdog` variant renders back to the words `cold/delivery_window.rs` and `cold/watchdog_orders.rs`
/// wrote.
#[test]
fn every_watchdog_note_renders_back_to_its_words() {
    let mut built = BTreeSet::new();
    for route_key in routes() {
        for order_client_id in orders() {
            for symbol in symbols() {
                for hours in HOURS {
                    renders!(
                        NoteCoreWatchdog::DeliveryWindowFlagUnknown {
                            account: route_key,
                            order: order_client_id.clone(),
                            symbol,
                            hours,
                        },
                        format!(
                            "DELIVERY WINDOW on {route_key}: the adopted order {order_client_id} on {symbol} rests {} h \
                             before its delivery and nothing remembers whether it only reduces, so it is NOT cancelled: \
                             cancel it by hand if it opens a position",
                            hours
                        ),
                        built
                    );
                    renders!(
                        NoteCoreWatchdog::DeliveryWindowCancelling {
                            account: route_key,
                            order: order_client_id.clone(),
                            symbol,
                            hours,
                        },
                        format!(
                            "DELIVERY WINDOW on {route_key}: cancelling our resting opening order {order_client_id} on \
                             {symbol}, {} h before its delivery (a reduce-only order stays)",
                            hours
                        ),
                        built
                    );
                }
            }
        }
    }
    for resting in COUNTS {
        renders!(
            NoteCoreWatchdog::ShutdownCancelled { resting },
            format!("shutdown: cancelled {resting} resting order(s); positions untouched"),
            built
        );
    }
    let every: BTreeSet<&'static str> =
        NoteCoreWatchdogId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
    assert_eq!(every.len(), 3, "the order watchdog's 3 ids");
}

/// Every `NoteCoreEmulated` variant and its wait (`NoteCoreEmulatedWait`) render back to the words `emulated.rs` and
/// `crate::emulator`'s restore wrote, the armed lines `vike_venues::OrderEmulationKind::note`'s sentence.
#[test]
fn every_emulated_note_renders_back_to_its_words() {
    use vike_venues::OrderEmulationKind;
    let mut built = BTreeSet::new();
    let mut waits = BTreeSet::new();
    for order_client_id in orders() {
        for venue in [Venue::Okx, Venue::Bybit] {
            for route in [OrderEmulationKind::Chase, OrderEmulationKind::Iceberg] {
                let note = match route {
                    OrderEmulationKind::Chase => {
                        NoteCoreEmulated::ArmedChase { order: order_client_id.clone(), venue }
                    }
                    OrderEmulationKind::Iceberg => {
                        NoteCoreEmulated::ArmedIceberg { order: order_client_id.clone(), venue }
                    }
                };
                renders!(note, format!("order {order_client_id} {}", route.note(venue)), built);
            }
        }
        // `drive_parent`'s waits and the restore's, each said inside the parent's line.
        let mut every_wait: Vec<(NoteCoreEmulatedWait, String)> = Vec::new();
        for route_key in routes() {
            every_wait.push((
                NoteCoreEmulatedWait::AccountDown { account: route_key },
                format!("its account {route_key} runs no engine on this node now"),
            ));
        }
        for mid in ["maker_a", "ЖЁЛТЫЙ_mount"] {
            let mid = MountId::new(mid);
            every_wait.push((
                NoteCoreEmulatedWait::NotMounted { mount: mid },
                format!("its strategy {mid} is not mounted"),
            ));
        }
        for symbol in symbols() {
            for venue in [Venue::Okx, Venue::Bybit] {
                let venue_word = venue.word().to_string();
                every_wait.push((
                    NoteCoreEmulatedWait::NoFreshTouch { symbol, venue },
                    format!(
                        "no fresh touch of {symbol} on {venue_word}: a chase follows the book and never \
                         prices off a stale or missing one"
                    ),
                ));
            }
        }
        for c in orders() {
            every_wait.push((
                NoteCoreEmulatedWait::ChildUnconfirmed { child: c.clone() },
                format!("waiting for the venue to confirm child {c} (a restart never cancels it)"),
            ));
        }
        for (wait, w) in every_wait {
            renders!(wait, w, waits);
            renders!(
                NoteCoreEmulated::Waits { order: order_client_id.clone(), wait },
                format!("emulated order {} waits: {w}", order_client_id),
                built
            );
        }
        let parent_name = order_client_id.clone();
        renders!(
            NoteCoreEmulated::StepUnknown { order: parent_name.clone() },
            format!("emulated step for {parent_name} not applied: no such emulated order"),
            built
        );
        for route_key in routes() {
            renders!(
                NoteCoreEmulated::ChildNotSent { order: parent_name.clone(), account: route_key },
                format!(
                    "emulated order {parent_name}: its account {route_key} runs no \
                     engine; the child verb is not sent"
                ),
                built
            );
            renders!(
                NoteCoreEmulated::EndedNoEngine { order: parent_name.clone(), account: route_key },
                format!(
                    "emulated order {order_client_id} ended (its account {} runs no engine)",
                    route_key
                ),
                built
            );
        }
        for child in orders() {
            renders!(
                NoteCoreEmulated::ChildPlaced { order: parent_name.clone(), child: child.clone() },
                format!("emulated order {parent_name}: child {child} placed"),
                built
            );
        }
        for k in 0..FIGURES.len() {
            let (filled, qty) = (figure(k, 0), figure(k, 1));
            let words = format!("FILLED: {} of {}", filled, qty);
            renders!(
                NoteCoreEmulated::Filled { order: order_client_id.clone(), filled, qty },
                format!("emulated order {order_client_id} {words}"),
                built
            );
            for cause in ["user", "", "ЖЁЛТЫЙ"] {
                let words = format!("ENDED: {} ({} of {} filled)", cause, filled, qty);
                renders!(
                    NoteCoreEmulated::Ended { order: order_client_id.clone(), cause, filled, qty },
                    format!("emulated order {order_client_id} {words}"),
                    built
                );
            }
        }
    }
    for keys in [vec![], vec![OrderClientId::new("vk-1")], orders().to_vec()] {
        renders!(
            NoteCoreEmulated::Restored {
                count: keys.len(),
                orders: List::texts(keys.iter().map(OrderClientId::as_str)),
            },
            format!(
                "RESTORE EMULATED: {} emulated order(s) worked again, each awaiting its child's confirmation \
                 ({})",
                keys.len(),
                keys.iter().map(OrderClientId::as_str).collect::<Vec<_>>().join(", ")
            ),
            built
        );
    }
    let every: BTreeSet<&'static str> =
        NoteCoreEmulatedId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every emulated id is built");
    assert_eq!(every.len(), 10, "the emulated family's 10 ids");
    // `emulated_views`' restored arm's words, said on its view alone.
    renders!(
        NoteCoreEmulatedWait::HeldForFirstPass,
        "restored: held until its account's first reconcile pass",
        waits
    );
    let every: BTreeSet<&'static str> =
        NoteCoreEmulatedWaitId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(waits, every, "every wait id is built");
    assert_eq!(every.len(), 5);
}
