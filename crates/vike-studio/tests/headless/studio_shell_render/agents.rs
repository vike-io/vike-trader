//! The Agents page of the pages shell, drawn alone (it holds no state): words about controls that live in
//! other windows, and no control of its own.

use std::path::Path;

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::NodeT;
use vike_ui_theme::components::chip;

/// The desktop's Settings window, where "Connect Claude" is pressed.
const SETTINGS: &str = "../vike-app-core/src/ui/windows/settings.rs";

/// The Data Manager's Backend page, where a server is connected and its access list kept.
const BACKEND: &str = "../vike-app-core/src/ui/windows/backend/mod.rs";

/// Every control of another window the page names, with the file that draws it.
const NAMED: [(&str, &str); 8] = [
    ("Connect Claude", SETTINGS),
    ("Connect over ssh", BACKEND),
    ("Connect the server on this computer", BACKEND),
    ("Join", BACKEND),
    ("List", BACKEND),
    ("Invite", BACKEND),
    ("Set role", BACKEND),
    ("Revoke", BACKEND),
];

/// **The page names other windows' controls and pretends to open none.** Each control is a badge (a label
/// by role, standing alone) carrying the label its own window draws it with, read back from that window's source so a
/// renamed button reddens here; the three tiers are their chips; and the page offers no button and no link.
#[test]
fn agents_names_other_windows_controls_and_offers_no_control_of_its_own() {
    let mut h: Harness<'static> =
        Harness::builder().with_size(egui::vec2(1100.0, 960.0)).build_ui(|ui| {
            // The page draws an arrow; its face is bound only by the app's type.
            if vike_ui_theme::harness::type_ready(ui.ctx()) {
                vike_studio::agents_page_ui(ui);
            }
        });
    h.run();
    let labelled: Vec<String> = h
        .root()
        .children_recursive()
        .filter(|n| n.accesskit_node().role() == Role::Label)
        .filter_map(|n| n.accesskit_node().value().or_else(|| n.accesskit_node().label()))
        .map(|text| text.to_string())
        .collect();
    assert!(labelled.len() >= NAMED.len(), "the page was not drawn; labels: {labelled:?}");

    let clickable: Vec<String> = h
        .root()
        .children_recursive()
        .filter(|n| matches!(n.accesskit_node().role(), Role::Button | Role::Link))
        .map(|n| n.accesskit_node().label().unwrap_or_default().to_string())
        .collect();
    assert!(
        clickable.is_empty(),
        "the Agents page opens nothing, so it offers nothing: {clickable:?}"
    );

    for (control, file) in NAMED {
        assert!(labelled.iter().any(|l| l == control), "{control:?} is not named: {labelled:?}");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        let source = std::fs::read_to_string(&path).expect("the window's source");
        assert!(
            source.contains(&format!("\"{control}\"")),
            "{file} no longer draws a control labelled {control:?}: the Agents page names a control \
             that is gone"
        );
    }
    for tier in chip::TIERS_LISTED {
        let word = chip::tier_label(tier);
        assert!(labelled.iter().any(|l| l == word), "no {word} chip: {labelled:?}");
    }
}
