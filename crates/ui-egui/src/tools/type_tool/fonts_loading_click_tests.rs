//! A click made while the installed fonts are still being scanned must not be lost when the scan
//! finishes under it. The font menus replace one "Loading fonts…" box then, and egui drops a click
//! whose widget id is gone by the release: the controls after the menus have to keep their ids.

use egui::accesskit::{Role, Toggled};
use egui::{Event, Modifiers, PointerButton, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use super::fonts::pretend_fonts_loading;
use crate::MagicpicApp;
use crate::state::Tool;

/// `draw` with the font scan still running; [`loaded`] finishes it.
fn loading(app: MagicpicApp, draw: fn(&mut MagicpicApp, &mut egui::Ui)) -> Harness<'static, MagicpicApp> {
    // The real scan is over, so only the pretended one decides what the controls draw.
    let _ = magicpic_text::shared();
    let mut h = Harness::builder().with_size(vec2(1400.0, 800.0)).build_ui_state(
        move |ui, app| {
            if ui.ctx().fonts(|f| f.families().contains(&egui::FontFamily::Name("medium".into()))) {
                draw(app, ui);
            }
        },
        app,
    );
    MagicpicApp::setup_context(&h.ctx, Default::default());
    pretend_fonts_loading(&h.ctx, true);
    h.run_steps(4);
    assert!(is_loading(&h), "the placeholder is shown");
    h
}

fn is_loading(h: &Harness<'static, MagicpicApp>) -> bool {
    h.query_all_by_role(Role::ComboBox).any(|n| n.accesskit_node().value().is_some_and(|v| v == "Loading fonts…"))
}

fn loaded(h: &mut Harness<'static, MagicpicApp>) {
    pretend_fonts_loading(&h.ctx, false);
}

fn options_bar(app: &mut MagicpicApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| super::options_bar(app, ui));
}

fn character_panel(app: &mut MagicpicApp, ui: &mut egui::Ui) {
    ui.set_width(340.0);
    super::character_panel(app, ui, false);
}

fn app(tool: Tool) -> MagicpicApp {
    let mut app = MagicpicApp::new(magicpic_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 800, "height": 400})).unwrap();
    app.sync_views();
    app.ui.tool = tool;
    app
}

/// A click on the button `label`, one event a frame, with the font scan finishing before event
/// `at`: 0 the move, 1 the press, 2 the release.
fn click_while_the_scan_finishes(h: &mut Harness<'static, MagicpicApp>, label: &str, at: usize) {
    let pos = h.get_by_role_and_label(Role::Button, label).rect().center();
    let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for (i, event) in [Event::PointerMoved(pos), button(true), button(false)].into_iter().enumerate() {
        if i == at {
            loaded(h);
        }
        h.event(event);
        h.step();
    }
    h.step();
    assert!(!is_loading(h), "the font menus are shown");
}

#[test]
fn a_click_in_the_options_bar_survives_the_end_of_the_font_scan() {
    for tool in [Tool::VerticalTypeMask, Tool::Type] {
        let label = if tool == Tool::Type { "Right align text" } else { "Bottom align text" };
        for at in 0..3 {
            let mut h = loading(app(tool), options_bar);
            click_while_the_scan_finishes(&mut h, label, at);
            assert_eq!(h.state().ui.tool_options.type_align, "right", "{tool:?}: the scan finished before event {at}");
        }
    }
}

/// A press aimed at a button must meet it there, too.
#[test]
fn the_options_bar_does_not_move_when_the_font_scan_finishes() {
    let mut h = loading(app(Tool::Type), options_bar);
    let labels = ["Left align text", "Right align text", "Set the text color", "Create warped text"];
    let rects = |h: &Harness<'static, MagicpicApp>| labels.map(|l| h.get_by_role_and_label(Role::Button, l).rect());
    let before = rects(&h);
    loaded(&mut h);
    h.run_steps(2);
    assert!(!is_loading(&h));
    assert_eq!(rects(&h), before);
}

/// Clicks `label` in the Character panel's rows below the font menus as the scan finishes.
fn faux_bold_clicked(draw: fn(&mut MagicpicApp, &mut egui::Ui), at: usize) -> bool {
    let mut app = app(Tool::Type);
    app.run("type.create", json!({"text": "Sample", "font": "Inter", "size": 18})).unwrap();
    let mut h = loading(app, draw);
    let on = |h: &Harness<'static, MagicpicApp>| h.get_by_role_and_label(Role::Button, "Faux Bold").accesskit_node().toggled() == Some(Toggled::True);
    assert!(!on(&h));
    click_while_the_scan_finishes(&mut h, "Faux Bold", at);
    on(&h)
}

/// A guard, so it passes without the change too: each row of the panel is one widget to the rows
/// after it, whatever it holds.
#[test]
fn a_click_in_the_character_panel_survives_the_end_of_the_font_scan() {
    for at in 1..3 {
        assert!(faux_bold_clicked(character_panel, at), "the scan finished before event {at}");
    }
}

/// The scan also brings the sliders of a variable font, above the rest of the panel. No bundled
/// font is variable, so the rows are drawn from an axis given here.
#[test]
fn a_click_below_the_variable_font_sliders_survives_their_arrival() {
    fn sliders_and_panel(app: &mut MagicpicApp, ui: &mut egui::Ui) {
        let scanning = super::fonts::fonts_are_pretend_loading(ui.ctx());
        let axes = if scanning { vec![] } else { vec![("wght".to_string(), 100.0, 400.0, 900.0), ("wdth".to_string(), 75.0, 100.0, 100.0)] };
        super::fonts::axis_rows(app, ui, &Default::default(), &axes);
        character_panel(app, ui);
    }
    for at in 1..3 {
        assert!(faux_bold_clicked(sliders_and_panel, at), "the sliders arrived before event {at}");
    }
}
