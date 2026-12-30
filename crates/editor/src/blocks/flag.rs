use gpui::{App, Global, SharedString, Task};
use myelin_core::{
    block::{BlockId, BlockKind},
    repository::new_uuid,
};
use serde_json::Value;

use super::{PrepareCtx, page::widget};
use crate::{
    Gate,
    render::Quad,
    textures::{Raster, bucket},
};

const DEFAULT_COLOR: [u8; 3] = [0xef, 0x44, 0x44];
/// Screen px around the pole's foot, which sits on the flag's point.
const SCREEN_BOX: [f32; 4] = [-1.5, -25.5, 22.5, 27.0];
/// `SCREEN_BOX` in the icon's own units, at the pinned scale of 1.2 with the foot at (4, 22).
const VIEW_BOX: &str = "2.75 0.75 18.75 22.5";
const PATH: &str = "M4 22V4a1 1 0 0 1 .4-.8A6 6 0 0 1 8 2c3 0 5 2 7.333 2q2 0 3.067-.8A1 1 0 0 1 20 4v10a1 1 0 0 1-.4.8A6 6 0 0 1 16 16c-3 0-5-2-8-2a6 6 0 0 0-4 1.528";

#[derive(Clone, Debug, PartialEq)]
pub struct FlagType {
    pub id: String,
    pub name: String,
    pub color: String,
}

/// The repository's `flag_types` setting, as the app last read it.
#[derive(Default)]
struct Definitions(Value);

impl Global for Definitions {}

/// Publishes the repository's definitions; canvases redraw without being rewritten.
pub fn set_flag_types(value: Value, cx: &mut App) {
    if cx.try_global::<Definitions>().is_none_or(|d| d.0 != value) {
        cx.set_global(Definitions(value));
    }
}

/// Installed by the app where a repository keeps the definitions and other canvases' flags.
#[derive(Clone, Copy)]
pub struct FlagHost {
    pub save_types: fn(Value, &mut App),
    /// Saved flags, as (canvas, block), whose type id passes the test.
    pub used: fn(TypeTest, &mut App) -> Task<Result<Used, FlagError>>,
    pub remove: fn(Used, &mut App) -> Task<Result<(), FlagError>>,
}

/// Why flags across notes were left alone.
#[derive(Clone, Debug, PartialEq)]
pub enum FlagError {
    /// Names the notes that can't be read.
    Unreadable(Vec<String>),
    Failed(String),
}

impl FlagError {
    /// Tells the user an edit was not made.
    pub fn show(&self, cx: &mut App) {
        let text = match self {
            Self::Unreadable(names) => format!(
                "{}. {}",
                ui::t!(cx, unreadableNotes.title),
                ui::t!(cx, unreadableNotes.description, names = names.join(", "))
            ),
            Self::Failed(e) => format!("{}: {e}", ui::t!(cx, flagsPage.editFailed)),
        };
        ui::toast_error(text, cx);
    }
}

/// Flags as (canvas id, block id).
pub type Used = Vec<(String, BlockId)>;
pub type TypeTest = Box<dyn Fn(&str) -> bool + Send>;

impl Global for FlagHost {}

pub const COLORS: [&str; 7] = [
    "#ef4444", "#f97316", "#eab308", "#22c55e", "#3b82f6", "#a855f7", "#6b7280",
];
const FREE_TYPES: usize = 2;
pub const MAX_TYPES: usize = 8;
const FREE_PER_NOTE: usize = 25;

fn is_free(cx: &App) -> bool {
    cx.try_global::<Gate>().is_some_and(|g| !(g.0)(cx))
}

/// How many flags the plan lets a note have, if it limits them.
pub(crate) fn note_limit(cx: &App) -> Option<usize> {
    is_free(cx).then_some(FREE_PER_NOTE)
}

/// Adds a type in an unused colour. Past the plan's limit it adds nothing and returns what to tell the user.
pub fn add_type(cx: &mut App) -> Result<FlagType, SharedString> {
    let mut types = types(cx);
    // ponytail: a short notice stands in for Tauri's upgrade dialog; builds without a gate allow it.
    if types.len() >= if is_free(cx) { FREE_TYPES } else { MAX_TYPES } {
        return Err(ui::t!(cx, plan.features.limits.description));
    }
    let color = COLORS
        .into_iter()
        .find(|c| types.iter().all(|t| t.color != *c))
        .unwrap_or(COLORS[0]);
    let added = FlagType {
        id: new_uuid(),
        name: ui::t!(cx, canvas.flagTypes.newFlag).to_string(),
        color: color.into(),
    };
    types.push(added.clone());
    save_types(&types, cx);
    Ok(added)
}

/// Keeps the old name if the new one is blank.
pub fn rename_type(id: &str, name: &str, cx: &mut App) {
    let name = name.trim();
    let mut types = types(cx);
    if let Some(t) = types.iter_mut().find(|t| t.id == id)
        && !name.is_empty()
        && name != t.name
    {
        t.name = name.to_owned();
        save_types(&types, cx);
    }
}

pub fn recolor_type(id: &str, color: &str, cx: &mut App) {
    let mut types = types(cx);
    if let Some(t) = types.iter_mut().find(|t| t.id == id) {
        t.color = color.into();
        save_types(&types, cx);
    }
}

pub fn drop_type(id: &str, cx: &mut App) {
    let mut types = types(cx);
    types.retain(|t| t.id != id);
    save_types(&types, cx);
}

/// The saved flags that deleting type `id` takes with it. `None` if that can't be known, which the user is told.
pub fn users_of(id: &str, cx: &mut App) -> Task<Option<Used>> {
    let Some(host) = cx.try_global::<FlagHost>().copied() else {
        return Task::ready(Some(Vec::new()));
    };
    let (types, target) = (types(cx), id.to_owned());
    let used = (host.used)(
        Box::new(move |of| resolve(&types, of).is_some_and(|t| t.id == target)),
        cx,
    );
    cx.spawn(async move |cx| match used.await {
        Ok(used) => Some(used),
        Err(FlagError::Unreadable(names)) => {
            cx.update(|cx| {
                let names = names.join(", ");
                let kept = ui::t!(cx, canvas.flagTypes.kept);
                let why = ui::t!(cx, canvas.flagTypes.keptDescription, names = names);
                ui::toast_error(format!("{kept}. {why}"), cx);
            });
            None
        }
        Err(e) => {
            cx.update(|cx| e.show(cx));
            None
        }
    })
}

/// Removes saved flags, telling the user if it couldn't; returns whether it did.
pub fn remove_flags(flags: Used, cx: &mut App) -> Task<bool> {
    let Some(host) = cx.try_global::<FlagHost>().copied() else {
        return Task::ready(true);
    };
    let removed = (host.remove)(flags, cx);
    cx.spawn(async move |cx| match removed.await {
        Ok(()) => true,
        Err(e) => {
            cx.update(|cx| e.show(cx));
            false
        }
    })
}

fn save_types(types: &[FlagType], cx: &mut App) {
    let value = types
        .iter()
        .map(|t| serde_json::json!({ "id": t.id, "name": t.name, "color": t.color }))
        .collect();
    match cx.try_global::<FlagHost>().copied() {
        Some(host) => (host.save_types)(value, cx),
        None => set_flag_types(value, cx),
    }
}

pub fn observe<T: 'static>(cx: &mut gpui::Context<T>) {
    cx.observe_global::<Definitions>(|_, cx| cx.notify())
        .detach();
}

/// Never empty: the localized defaults stand in until the user first edits the list.
pub fn types(cx: &App) -> Vec<FlagType> {
    let stored = cx
        .try_global::<Definitions>()
        .map(|d| parse(&d.0))
        .unwrap_or_default();
    if !stored.is_empty() {
        return stored;
    }
    // Fixed ids so flags placed before the list is first saved keep their type.
    [
        ("review", ui::t!(cx, canvas.flagTypes.review), "#eab308"),
        ("todo", ui::t!(cx, canvas.flagTypes.todo), "#ef4444"),
    ]
    .map(|(id, name, color)| FlagType {
        id: id.into(),
        name: name.to_string(),
        color: color.into(),
    })
    .into()
}

pub fn parse(value: &Value) -> Vec<FlagType> {
    let text = |v: &Value, key| v.get(key).and_then(Value::as_str).map(str::to_owned);
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            Some(FlagType {
                id: text(v, "id")?,
                name: text(v, "name").unwrap_or_default(),
                color: text(v, "color").unwrap_or_default(),
            })
        })
        .collect()
}

/// Unknown ids (deleted elsewhere, flags from before types) fall back to the first type.
pub fn resolve<'a>(types: &'a [FlagType], id: &str) -> Option<&'a FlagType> {
    types.iter().find(|t| t.id == id).or_else(|| types.first())
}

pub fn color(types: &[FlagType], id: &str) -> [u8; 3] {
    resolve(types, id)
        .and_then(|t| ui::color_picker::parse_hex(&t.color))
        .unwrap_or(DEFAULT_COLOR)
}

/// World rect of the icon for a flag at `point`: the same size on screen at every zoom.
pub fn bounds(point: [f32; 4], zoom: f32) -> [f32; 4] {
    let [x, y, w, h] = SCREEN_BOX.map(|v| v / zoom);
    [point[0] + x, point[1] + y, w, h]
}

fn render(color: [u8; 3], scale: f32) -> Option<Raster> {
    let [r, g, b] = color;
    let (w, h) = (
        (SCREEN_BOX[2] * scale).ceil() as u32,
        (SCREEN_BOX[3] * scale).ceil() as u32,
    );
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="{VIEW_BOX}" preserveAspectRatio="none"><path d="{PATH}" fill="#{r:02x}{g:02x}{b:02x}" stroke="#{r:02x}{g:02x}{b:02x}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
    );
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, Default::default(), &mut pixmap.as_mut());
    Some(Raster {
        width: w,
        height: h,
        rgba: pixmap.take(),
    })
}

pub(crate) fn prepare(ctx: &mut PrepareCtx<'_>, types: &[FlagType]) {
    for block in ctx.blocks {
        let BlockKind::Flag { type_id, .. } = &block.el.kind else {
            continue;
        };
        let color = color(types, type_id);
        let key = widget::key("flag", &ui::color_picker::to_hex(color), false);
        let (scale, level) = (ctx.scale, bucket(ctx.scale));
        ctx.textures
            .request(key, level, move || render(color, scale));
        if let Some(entry) = ctx.textures.best(key, level) {
            ctx.quads
                .push(Quad::textured(bounds(block.rect, ctx.zoom), entry.key, 1.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dangling_type_takes_the_first_definition_and_a_bad_color_the_default() {
        let types = parse(&serde_json::json!([
            {"name": "no id"},
            {"id": "a", "name": "A", "color": "#010203"},
            {"id": "b", "name": "B", "color": "nonsense"},
        ]));
        assert_eq!(color(&types, "a"), [1, 2, 3]);
        assert_eq!(color(&types, "deleted"), [1, 2, 3]);
        assert_eq!(color(&types, "b"), DEFAULT_COLOR);
        assert_eq!(color(&[], "a"), DEFAULT_COLOR);
    }

    #[test]
    fn the_icon_renders_with_its_pole_foot_on_the_point() {
        let raster = render([255, 0, 0], 2.0).unwrap();
        let alpha = |x: f32, y: f32| {
            let at = ((y * 2.0) as u32 * raster.width + (x * 2.0) as u32) as usize;
            raster.rgba[at * 4 + 3]
        };
        assert!(alpha(1.5, 25.0) > 200);
        assert_eq!(alpha(20.0, 25.0), 0);
        assert_eq!(
            bounds([10.0, 40.0, 0.0, 0.0], 0.5),
            [7.0, -11.0, 45.0, 54.0]
        );
    }
}
