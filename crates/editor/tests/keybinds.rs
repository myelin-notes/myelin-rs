use editor::keybinds::{Action, Combo, Group, Keybinds};
use gpui::{Keystroke, Modifiers, MouseButton, NavigationDirection};
use serde_json::json;
use ui::i18n::Messages;

fn press(keys: &str) -> Combo {
    (&Keystroke::parse(keys).unwrap()).into()
}

fn pressed(binds: &Keybinds, keys: &str) -> Vec<Action> {
    binds.pressed(&press(keys)).collect()
}

#[test]
fn a_stored_combo_replaces_every_default_and_wants_exactly_its_modifiers() {
    let stored = json!({
        "canvas:delete": {"key": "ArrowLeft", "mod": true},
        "canvas:undo": {"key": "u"},
        "canvas:tool-wheel": {"key": "Mouse2"},
        "canvas:tool-pen": {"shift": true},
        "canvas:tool-text": {"key": "T", "shift": true},
    });
    let binds = Keybinds::from_json(&stored);
    assert_eq!(pressed(&binds, "secondary-left"), [Action::Delete]);
    assert_eq!(pressed(&binds, "left"), []);
    assert_eq!(pressed(&binds, "secondary-shift-left"), []);
    assert_eq!(pressed(&binds, "backspace"), []);
    assert_eq!(pressed(&binds, "delete"), []);
    assert_eq!(pressed(&binds, "secondary-z"), [Action::Undo], "locked");
    assert_eq!(pressed(&binds, "p"), [Action::Pen], "an unreadable entry");
    assert_eq!(pressed(&binds, "shift-t"), [Action::Text], "a DOM capital");
    assert_eq!(
        binds.to_json()["canvas:tool-wheel"],
        json!({"key": "Mouse2"}),
        "an action from another version is kept"
    );
}

#[test]
fn rebinding_survives_a_save_and_a_shared_combo_runs_both() {
    let mut binds = Keybinds::default();
    assert_eq!(pressed(&binds, "space"), [Action::Pan]);
    binds.rebind(Action::Pan, press("v"));
    binds.rebind(Action::Redo, press("r"));
    assert!(binds.is_rebound());
    let mut binds = Keybinds::from_json(&binds.to_json());
    assert_eq!(pressed(&binds, "v"), [Action::Pan, Action::Select]);
    assert_eq!(pressed(&binds, "space"), []);
    assert_eq!(pressed(&binds, "r"), []);
    binds.reset();
    assert_eq!(binds, Keybinds::default());
}

#[test]
fn mouse_buttons_bind_by_their_dom_number() {
    let binds = Keybinds::from_json(&json!({"canvas:pan": {"key": "Mouse3", "alt": true}}));
    let back = MouseButton::Navigate(NavigationDirection::Back);
    let run = |button, m: Modifiers| -> Vec<_> {
        let combo = Combo::mouse(button, &m);
        combo.iter().flat_map(|c| binds.pressed(c)).collect()
    };
    assert_eq!(run(back, Modifiers::alt()), [Action::Pan]);
    assert_eq!(run(back, Modifiers::none()), []);
    assert_eq!(run(MouseButton::Right, Modifiers::alt()), []);
    assert_eq!(Combo::mouse(MouseButton::Left, &Modifiers::alt()), None);
}

// The names are looked up by id at run time, so the build doesn't catch a wrong one.
#[test]
fn every_action_in_settings_has_its_words() {
    let path = format!(
        "{}/../ui/assets/locales/en.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let en = Messages::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    for action in Group::Canvas.actions().chain(Group::Text.actions()) {
        let id = action.id();
        for key in [
            format!("actions.{id}.label"),
            format!("actions.{id}.description"),
        ] {
            assert!(
                en.get(&format!("settings.keybinds.{key}")).is_some(),
                "{key}"
            );
        }
    }
}
