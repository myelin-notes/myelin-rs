use std::{borrow::Cow, collections::BTreeMap};

use gpui::{App, Global, Keystroke, Modifiers, MouseButton, NavigationDirection, SharedString};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::session::Tool;

// As in `Modifiers::secondary`, so a label never names a key that does nothing.
const MAC: bool = cfg!(target_os = "macos");

/// A key or mouse button and its modifiers, in Tauri's stored shape: `key` is the DOM's name for the key, or `Mouse` and the DOM's button number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Combo {
    /// A letter is in lower case, whatever Shift does to it.
    #[serde(deserialize_with = "stored_key")]
    pub(crate) key: Cow<'static, str>,
    #[serde(default, rename = "mod", skip_serializing_if = "std::ops::Not::not")]
    secondary: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    shift: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    alt: bool,
}

fn stored_key<'de, D: Deserializer<'de>>(d: D) -> Result<Cow<'static, str>, D::Error> {
    Ok(letter_lowered(String::deserialize(d)?).into())
}

fn letter_lowered(key: String) -> String {
    match key.chars().count() {
        1 => key.to_lowercase(),
        _ => key,
    }
}

const fn key(key: &'static str) -> Combo {
    Combo {
        key: Cow::Borrowed(key),
        secondary: false,
        shift: false,
        alt: false,
    }
}

const fn secondary(key: &'static str) -> Combo {
    Combo {
        key: Cow::Borrowed(key),
        secondary: true,
        shift: false,
        alt: false,
    }
}

const fn secondary_shift(key: &'static str) -> Combo {
    Combo {
        key: Cow::Borrowed(key),
        secondary: true,
        shift: true,
        alt: false,
    }
}

impl From<&Keystroke> for Combo {
    fn from(k: &Keystroke) -> Self {
        let key = match k.key.as_str() {
            "space" => " ".into(),
            "left" => "ArrowLeft".into(),
            "right" => "ArrowRight".into(),
            "up" => "ArrowUp".into(),
            "down" => "ArrowDown".into(),
            "pageup" => "PageUp".into(),
            "pagedown" => "PageDown".into(),
            other => {
                let mut chars = other.chars();
                match (chars.next(), chars.as_str()) {
                    (Some(first), rest) if !rest.is_empty() => {
                        format!("{}{rest}", first.to_uppercase()).into()
                    }
                    _ => letter_lowered(other.to_owned()).into(),
                }
            }
        };
        Self::with(key, &k.modifiers)
    }
}

impl Combo {
    fn with(key: Cow<'static, str>, m: &Modifiers) -> Self {
        Self {
            key,
            secondary: m.secondary(),
            shift: m.shift,
            alt: m.alt,
        }
    }

    /// `None` for the left button, which can't be bound.
    pub fn mouse(button: MouseButton, m: &Modifiers) -> Option<Self> {
        let key = match button {
            MouseButton::Left => return None,
            MouseButton::Middle => "Mouse1",
            MouseButton::Right => "Mouse2",
            MouseButton::Navigate(NavigationDirection::Back) => "Mouse3",
            MouseButton::Navigate(NavigationDirection::Forward) => "Mouse4",
        };
        Some(Self::with(key.into(), m))
    }

    /// Whether the modifiers this needs are all in `m`.
    pub fn held_by(&self, m: &Modifiers) -> bool {
        (!self.secondary || m.secondary()) && (!self.shift || m.shift) && (!self.alt || m.alt)
    }

    /// What to print on each keycap.
    pub fn parts(&self) -> Vec<SharedString> {
        let [secondary, shift, alt] = if MAC {
            ["⌘", "⇧", "⌥"]
        } else {
            ["Ctrl", "Shift", "Alt"]
        };
        let name = match &*self.key {
            " " => "Space".into(),
            "Mouse1" => "Middle Click".into(),
            "Mouse2" => "Right Click".into(),
            // The side buttons go by their 1-based names.
            "Mouse3" => "Mouse 4".into(),
            "Mouse4" => "Mouse 5".into(),
            k if k.chars().count() == 1 => k.to_uppercase().into(),
            k => k.to_owned().into(),
        };
        [
            (self.secondary, secondary),
            (self.shift, shift),
            (self.alt, alt),
        ]
        .into_iter()
        .filter(|m| m.0)
        .map(|m| m.1.into())
        .chain([name])
        .collect()
    }

    pub fn label(&self) -> SharedString {
        self.parts().join(if MAC { " " } else { "+" }).into()
    }
}

/// Who an action is for, and with that what may be bound to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// The user can't rebind it, so settings leaves it out.
    Locked,
    Canvas,
    /// Text formatting is for typing only, so a mouse button can't stand for it.
    Text,
}

struct Info {
    action: Action,
    id: &'static str,
    group: Group,
    defaults: &'static [Combo],
}

macro_rules! actions {
    ($($action:ident $id:literal $group:ident = $($default:expr),+;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Action {
            $($action),*
        }

        static ACTIONS: &[Info] = &[$(Info {
            action: Action::$action,
            id: $id,
            group: Group::$group,
            defaults: &[$($default),+],
        }),*];
    };
}

// Tauri's ids, which are also the stored and the translation keys. Its command palette and tool wheel join when they are ported.
actions! {
    CloseTab "tab:close" Locked = secondary("w");
    Undo "canvas:undo" Locked = secondary("z");
    Redo "canvas:redo" Locked = secondary_shift("z");
    SelectAll "canvas:select-all" Locked = secondary("a");
    Find "canvas:find" Canvas = secondary("f");
    Pan "canvas:pan" Canvas = key(" ");
    Delete "canvas:delete" Canvas = key("Backspace"), key("Delete");
    Select "canvas:tool-select" Canvas = key("v");
    Pen "canvas:tool-pen" Canvas = key("p");
    Highlighter "canvas:tool-highlighter" Canvas = key("h");
    Eraser "canvas:tool-eraser" Canvas = key("e");
    Text "canvas:tool-text" Canvas = key("t");
    Flag "canvas:tool-flag" Canvas = key("b");
    PreviousFlag "canvas:flag-previous" Canvas = key("[");
    NextFlag "canvas:flag-next" Canvas = key("]");
    InsertPage "canvas:insert-frame" Canvas = key("f");
    InsertEmbed "canvas:insert-embed" Canvas = key("m");
    Bold "editor:bold" Text = secondary("b");
    Italic "editor:italic" Text = secondary("i");
    Underline "editor:underline" Text = secondary("u");
    Strikethrough "editor:strikethrough" Text = secondary_shift("s");
    Code "editor:code" Text = secondary("e");
}

impl Action {
    fn info(self) -> &'static Info {
        &ACTIONS[self as usize]
    }

    pub fn id(self) -> &'static str {
        self.info().id
    }

    pub fn group(self) -> Group {
        self.info().group
    }

    /// The tool this picks.
    pub fn tool(self) -> Option<Tool> {
        Some(match self {
            Self::Select => Tool::Select,
            Self::Pen => Tool::Pen,
            Self::Highlighter => Tool::Highlighter,
            Self::Eraser => Tool::Eraser,
            Self::Text => Tool::Text,
            Self::Flag => Tool::Flag,
            Self::InsertPage => Tool::Page,
            _ => return None,
        })
    }

    pub fn for_tool(tool: Tool) -> Option<Self> {
        ACTIONS
            .iter()
            .map(|a| a.action)
            .find(|a| a.tool() == Some(tool))
    }

    fn locked(self) -> bool {
        self.group() == Group::Locked
    }

    pub fn takes_mouse(self) -> bool {
        self.group() != Group::Text
    }
}

impl Group {
    /// In the order settings lists them.
    pub fn actions(self) -> impl Iterator<Item = Action> {
        ACTIONS
            .iter()
            .filter(move |a| a.group == self)
            .map(|a| a.action)
    }
}

/// The combos the user picked over the defaults. Two actions may share one, and then both run, as in Tauri.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keybinds {
    /// By id, so one that this build doesn't know survives a save.
    overrides: BTreeMap<String, Combo>,
}

impl Global for Keybinds {}

impl Keybinds {
    pub fn get(cx: &App) -> &Self {
        static DEFAULTS: Keybinds = Keybinds {
            overrides: BTreeMap::new(),
        };
        cx.try_global().unwrap_or(&DEFAULTS)
    }

    /// Entries that aren't combos are dropped.
    pub fn from_json(stored: &Value) -> Self {
        let overrides = stored
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, combo)| Some((id.clone(), Combo::deserialize(combo).ok()?)))
            .collect();
        Self { overrides }
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!(self.overrides)
    }

    pub fn combos(&self, action: Action) -> &[Combo] {
        self.overrides
            .get(action.id())
            .filter(|_| !action.locked())
            .map_or(action.info().defaults, std::slice::from_ref)
    }

    /// The combo to show for `action`.
    pub fn combo(&self, action: Action) -> &Combo {
        &self.combos(action)[0]
    }

    pub fn pressed<'a>(&'a self, press: &'a Combo) -> impl Iterator<Item = Action> + 'a {
        ACTIONS
            .iter()
            .map(|a| a.action)
            .filter(move |&a| self.combos(a).contains(press))
    }

    /// Whether a locked action has `combo`. It would run as well, or instead, so nothing else may take it.
    pub fn is_locked(combo: &Combo) -> bool {
        Group::Locked
            .actions()
            .any(|a| a.info().defaults.contains(combo))
    }

    pub fn is_rebound(&self) -> bool {
        ACTIONS
            .iter()
            .any(|a| a.group != Group::Locked && self.overrides.contains_key(a.id))
    }

    pub fn rebind(&mut self, action: Action, combo: Combo) {
        if !action.locked() {
            self.overrides.insert(action.id().to_owned(), combo);
        }
    }

    pub fn reset(&mut self) {
        self.overrides.clear();
    }
}
