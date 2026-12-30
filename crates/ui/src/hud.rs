use std::borrow::Cow;

use gpui::{
    AnyView, App, AssetRegistry, Context, Div, Hsla, IntoElement, Pixels, Render, Role,
    SharedString, Stateful, Svg, Window, div, prelude::*, px, svg,
};

use crate::{
    Layout, Theme,
    theme::{Look, States},
};

macro_rules! icons {
    ($($name:ident = $file:literal),* $(,)?) => {
        pub mod icons {
            $(pub const $name: &str = concat!("icons/", $file, ".svg");)*
        }
        pub(crate) const ALL: &[(&str, &str)] = &[$((icons::$name, include_str!(concat!("../assets/icons/", $file, ".svg")))),*];
    };
}

icons! {
    PEN = "pen",
    HIGHLIGHTER = "highlighter",
    ERASER = "eraser",
    SPLINE_POINTER = "spline-pointer",
    POINTER = "mouse-pointer-2",
    TEXT = "type",
    SIGMA = "sigma",
    PAGE = "file-text",
    FOLDER = "folder",
    FOLDER_PLUS = "folder-plus",
    PANEL_LEFT = "panel-left",
    SEARCH = "search",
    CHEVRON_RIGHT = "chevron-right",
    SORT_A_Z = "arrow-down-a-z",
    SORT_Z_A = "arrow-down-z-a",
    CLOCK = "clock",
    CALENDAR_PLUS = "calendar-plus",
    REFRESH = "refresh-cw",
    CANVAS = "layout-grid",
    TEMPLATE = "layout-template",
    PICTURE = "image",
    TABLE = "table-2",
    FILM = "film",
    PLUS = "plus",
    CORNER = "corner",
    CROSSHAIR = "crosshair",
    LOCK = "lock",
    UNLOCK = "lock-open",
    LAYERS = "layers",
    IMPORT = "file-up",
    FLAG = "flag",
    FLAG_FILLED = "flag-filled",
    CROP = "crop",
    IMAGE = "image-plus",
    PASTE = "clipboard-paste",
    EYE = "eye",
    EYE_OFF = "eye-off",
    UP = "chevron-up",
    DOWN = "chevron-down",
    CLOSE = "x",
    ANCHOR = "anchor",
    UNLINK = "unlink",
    ROWS = "rows-3",
    COLUMNS_2 = "columns-2",
    ROWS_2 = "rows-2",
    TRASH = "trash-2",
    ELLIPSIS = "ellipsis",
    FILL = "paint-bucket",
    LASSO = "lasso",
    MARQUEE = "square-dashed",
    RULER = "ruler",
    MIC = "mic",
    DOWNLOAD = "download",
    CAPTIONS = "captions",
    LOADER = "loader-circle",
    SQUARE = "square",
    PLAY = "play",
    PAUSE = "pause",
    SETTINGS = "settings",
    MINIMIZE = "minus",
    MAXIMIZE = "window-maximize",
    RESTORE = "window-restore",
    SUN = "sun",
    MOON = "moon",
    MONITOR = "monitor",
    BRUSH = "brush",
    LANGUAGES = "languages",
    HAND = "pointer",
    INFO = "info",
    CLOUD = "cloud",
    HARD_DRIVE = "hard-drive",
    GITHUB = "github",
    EXTERNAL_LINK = "external-link",
    LOG_OUT = "log-out",
    CHECK = "check",
    CIRCLE_ALERT = "circle-alert",
    BOOK = "book",
    GIT_BRANCH = "git-branch",
    USER = "user",
    BUILDING = "building-2",
    COPY = "copy",
    CUT = "scissors",
    PENCIL = "pencil",
    FOLDER_INPUT = "folder-input",
    TAG = "tag",
    PALETTE = "palette",
    HASH = "hash",
    ARROW_UP = "arrow-up",
    ARROW_DOWN = "arrow-down",
    LINK = "link",
    HOUSE = "house",
    FILE_QUESTION = "file-question",
    LIST = "list",
    KEYBOARD = "keyboard",
    RESET = "rotate-ccw",
    PAN = "hand",
    PEN_TOOL = "pen-tool",
    BOLD = "bold",
    ITALIC = "italic",
    UNDERLINE = "underline",
    STRIKETHROUGH = "strikethrough",
    CODE = "code",
}

pub fn assets() -> AssetRegistry {
    ALL.iter()
        .chain(crate::i18n::CATALOGS)
        .map(|(path, data)| (*path, Cow::Borrowed(data.as_bytes())))
        .collect()
}

pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    [
        &include_bytes!("../assets/fonts/HankenGrotesk.ttf")[..],
        &include_bytes!("../assets/fonts/Newsreader.ttf")[..],
        &include_bytes!("../assets/fonts/JetBrainsMono.ttf")[..],
    ]
    .map(Cow::Borrowed)
    .into()
}

pub fn icon(path: &'static str, size: Pixels, color: Hsla) -> Svg {
    svg().path(path).size(size).flex_none().text_color(color)
}

/// The surface every floating HUD group sits on.
pub fn float(th: &Theme) -> Div {
    Theme::surface(div().occlude(), &th.recipes.toolbar.surface)
}

pub fn bar(th: &Theme, vertical: bool) -> Div {
    let t = &th.recipes.toolbar;
    let d = float(th).flex().items_center().gap(px(2.)).p(t.pad);
    if vertical {
        d.flex_col()
            .gap(px(3.))
            .px(px(6.))
            .py(px(8.))
            .rounded(px(14.))
    } else {
        d
    }
}

pub fn divider(th: &Theme, vertical: bool) -> Div {
    let d = div().flex_none().bg(th.tokens.palette.border_strong);
    if vertical {
        d.w(px(22.)).h(px(1.)).my(px(4.))
    } else {
        d.h(px(20.)).w(px(1.)).mx(px(5.))
    }
}

fn press(base: Stateful<Div>, selected: bool, scale: f32, th: &Theme) -> Stateful<Div> {
    let base = Theme::fade(base, &th.tokens.motion.snappy);
    if selected {
        return base.active_style(move |s| s.scale(scale));
    }
    let t = &th.recipes.toolbar;
    let (hover, active) = (t.item.hover.clone(), t.item.active.clone());
    base.hover_style(move |s| Theme::state(s, &hover))
        .active_style(move |s| Theme::state(s, &active).scale(scale))
}

#[allow(clippy::too_many_arguments)]
fn item(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    glyph: Option<&'static str>,
    selected: bool,
    rail: bool,
    tint: Option<Hsla>,
    th: &Theme,
    size: Pixels,
    glyph_px: Pixels,
) -> Stateful<Div> {
    let t = &th.recipes.toolbar;
    let look = if selected {
        &t.item.selected
    } else {
        &t.item.rest
    };
    let color = match (selected, rail, tint) {
        (false, _, Some(c)) => c,
        (false, false, None) => th.tokens.palette.muted,
        _ => look.text.color,
    };
    crate::focusable(
        crate::named(
            Theme::surface(div(), &look.surface),
            Role::Button,
            id,
            label,
        ),
        th,
    )
    .aria_selected(selected)
    .relative()
    .flex()
    .items_center()
    .justify_center()
    .size(size)
    .rounded(if rail {
        th.tokens.radius.lg
    } else {
        th.tokens.radius.sm
    })
    .flex_none()
    .cursor_pointer()
    .children(glyph.map(|g| icon(g, glyph_px, color)))
}

/// A rail button.
pub fn tool_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    glyph: &'static str,
    selected: bool,
    th: &Theme,
    layout: Layout,
) -> Stateful<Div> {
    let size = if layout.comfortable() {
        th.tokens.comfortable.control
    } else {
        th.recipes.toolbar.item_size
    };
    press(
        item(
            id,
            label,
            Some(glyph),
            selected,
            true,
            None,
            th,
            size,
            th.space(layout).icon + px(2.),
        ),
        selected,
        0.92,
        th,
    )
}

/// A small button for status pills and list rows.
pub fn mini_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    glyph: &'static str,
    selected: bool,
    th: &Theme,
    layout: Layout,
) -> Stateful<Div> {
    let s = th.space(layout);
    press(
        item(
            id,
            label,
            Some(glyph),
            selected,
            false,
            None,
            th,
            s.control_sm,
            s.icon_sm + px(1.),
        ),
        selected,
        0.92,
        th,
    )
}

/// An icon button for selection toolbars, or an empty one to put a child in; a disabled one is dimmed and inert, and `tint` recolours the glyph at rest.
#[allow(clippy::too_many_arguments)]
pub fn bar_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    glyph: Option<&'static str>,
    selected: bool,
    disabled: bool,
    tint: Option<Hsla>,
    th: &Theme,
    layout: Layout,
) -> Stateful<Div> {
    let s = th.space(layout);
    let b = item(
        id,
        label,
        glyph,
        selected,
        false,
        tint,
        th,
        s.control_sm,
        s.icon_sm + px(1.),
    );
    let b = Theme::fade(b, &th.tokens.motion.snappy);
    if disabled {
        b.aria_disabled(true)
            .tab_stop(false)
            .opacity(0.35)
            .cursor_default()
    } else {
        press(b, selected, 0.92, th)
    }
}

/// Where a floating bar of `size` goes for `target` (x, y, w, h) inside `area`: centred above it, below when the top has no room,
/// and kept `margin` inside the area.
pub fn place_beside(
    target: [f32; 4],
    area: [f32; 4],
    size: [f32; 2],
    margin: f32,
    gap: f32,
) -> [f32; 2] {
    let [ax, ay, aw, ah] = area;
    let (min_x, min_y) = (ax + margin, ay + margin);
    let max_x = (ax + aw - margin - size[0]).max(min_x);
    let max_y = (ay + ah - margin - size[1]).max(min_y);
    let above = target[1] - size[1] - gap;
    let y = if above >= min_y {
        above
    } else {
        target[1] + target[3] + gap
    };
    [
        (target[0] + (target[2] - size[0]) / 2.0).clamp(min_x, max_x),
        y.clamp(min_y, max_y),
    ]
}

/// A text button for selection toolbars.
pub fn label_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    th: &Theme,
    layout: Layout,
) -> Stateful<Div> {
    let t = &th.recipes.toolbar;
    let s = th.space(layout);
    let look = if selected {
        &t.item.selected
    } else {
        &t.item.rest
    };
    let label: SharedString = label.into();
    let base = crate::focusable(
        th.look(crate::named(div(), Role::Button, id, label.clone()), look),
        th,
    )
    .flex()
    .items_center()
    .flex_none()
    .h(s.control_sm.max(s.control_xs))
    .px(px(10.))
    .cursor_pointer()
    .child(label);
    press(base, selected, 0.97, th)
}

/// Puts a shortcut in `el`. The mono font squeezes macOS's modifier symbols into a letter's width, so those take the system's.
pub fn key_text(el: Div, keys: SharedString) -> Div {
    el.when(keys.contains(['⌘', '⇧', '⌥']), |d| {
        d.font_family(".SystemUIFont").text_size(px(13.))
    })
    .child(keys)
}

pub fn keycap(keys: SharedString, look: &Look, th: &Theme) -> Div {
    let cap = div().flex().items_center().justify_center();
    key_text(th.look(cap, look), keys)
}

struct Tip {
    label: SharedString,
    key: Option<SharedString>,
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let t = &th.recipes.tooltip;
        let el = crate::enter(
            div(),
            "tooltip",
            crate::EnterAnimation::Slide(-4.),
            &th,
            window,
            cx,
        );
        th.look(
            el.flex()
                .items_center()
                .gap(px(8.))
                .pl(px(10.))
                .pr(px(8.))
                .py(px(6.)),
            &t.look,
        )
        .child(self.label.clone())
        .children(
            self.key
                .clone()
                .map(|k| keycap(k, &t.kbd, &th).min_w(px(18.)).h(px(18.)).px(px(5.))),
        )
    }
}

pub fn tip(
    label: impl Into<SharedString>,
    key: Option<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    move |_, cx| {
        cx.new(|_| Tip {
            label: label.clone(),
            key: key.clone(),
        })
        .into()
    }
}

pub fn menu(th: &Theme) -> Div {
    let m = &th.recipes.menu;
    Theme::surface(
        div()
            .occlude()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(m.pad)
            .min_w(m.min_width),
        &m.surface,
    )
}

pub fn menu_label(th: &Theme, text: impl Into<SharedString>) -> Div {
    th.text(
        div().px(px(10.)).pt(px(6.)).pb(px(4.)),
        &th.recipes.menu.label,
    )
    .child(text.into())
}

pub fn menu_item(
    id: impl Into<gpui::ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    th: &Theme,
    cx: &App,
) -> Stateful<Div> {
    menu_item_with(
        id,
        icon(
            glyph,
            th.tokens.space.icon_sm,
            th.recipes.menu.item.rest.text.color,
        ),
        label,
        th,
        cx,
    )
}

/// A menu item for an action that removes something.
pub fn menu_item_danger(
    id: impl Into<gpui::ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    th: &Theme,
    cx: &App,
) -> Stateful<Div> {
    let m = &th.recipes.menu.destructive;
    let leading = icon(glyph, th.tokens.space.icon_sm, m.rest.text.color);
    menu_row(id.into(), leading, label.into(), m, th, cx)
}

pub fn menu_item_with(
    id: impl Into<gpui::ElementId>,
    leading: impl IntoElement,
    label: impl Into<SharedString>,
    th: &Theme,
    cx: &App,
) -> Stateful<Div> {
    let m = &th.recipes.menu.item;
    menu_row(id.into(), leading, label.into(), m, th, cx)
}

fn menu_row(
    id: gpui::ElementId,
    leading: impl IntoElement,
    label: SharedString,
    m: &States<Look>,
    th: &Theme,
    cx: &App,
) -> Stateful<Div> {
    let (hover, active, focus) = (m.hover.clone(), m.active.clone(), m.hover.clone());
    let item = Theme::fade(
        th.look(
            crate::named(div(), Role::MenuItem, id.clone(), label.clone()),
            &m.rest,
        ),
        &th.tokens.motion.snappy,
    )
    .flex()
    .items_center()
    .gap(px(10.))
    .px(px(10.))
    .py(px(8.))
    .cursor_pointer()
    .hover_style(move |s| Theme::state(s, &hover))
    .active_style(move |s| Theme::state(s, &active))
    .child(leading)
    .child(label);
    crate::focus::menu_choice(item, &id, move |s| Theme::state(s, &focus), cx)
}
