use std::rc::Rc;

use gpui::{
    App, Context, Div, ElementId, Entity, Focusable, Hsla, Render, Role, SharedString,
    Subscription, Window, div, hsla, linear_color_stop, linear_gradient, prelude::*, px,
    relative, white,
};
use gpui_elements::editable_text::{EditableTextState, StringStorage, text_input};

use crate::{
    Layout, Theme,
    controls::slider_value,
    track::{Track, on_set_value, pointer_track},
};

const AREA_HEIGHT: f32 = 128.;
const THUMB: f32 = 14.;

pub fn hsv_to_rgb([h, s, v]: [f32; 3]) -> [u8; 3] {
    let f = |n: f32| {
        let k = (n + h / 60.).rem_euclid(6.);
        v - v * s * k.min(4. - k).clamp(0., 1.)
    };
    [f(5.), f(3.), f(1.)].map(|c| (c * 255.).round() as u8)
}

pub fn rgb_to_hsv(rgb: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let sector = if d == 0. {
        0.
    } else if max == r {
        ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    [sector * 60., if max == 0. { 0. } else { d / max }, max]
}

pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim().trim_start_matches('#');
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(digits, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

pub fn to_hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn srgb(rgb: [u8; 3]) -> Hsla {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.);
    gpui::rgb_to_hsla(gpui::Rgba::new(r, g, b, 1.))
}

fn solid(hsv: [f32; 3]) -> Hsla {
    srgb(hsv_to_rgb(hsv))
}

fn thumb(fill: Hsla) -> Div {
    div()
        .absolute()
        .size(px(THUMB))
        .ml(px(-THUMB / 2.))
        .mt(px(-THUMB / 2.))
        .rounded_full()
        .bg(fill)
        .border_2()
        .border_color(white())
}

fn sub_id(id: &ElementId, part: &str) -> ElementId {
    ElementId::from(SharedString::from(format!("{id}.{part}")))
}

/// A saturation/value square over a hue bar; `hsv` is hue in degrees, then saturation and value in 0..=1.
fn sv_and_hue(
    id: &ElementId,
    hsv: [f32; 3],
    th: &Theme,
    cx: &App,
    on_change: impl Fn([f32; 3], &mut Window, &mut App) + 'static,
) -> Div {
    let [h, s, v] = hsv;
    let on_change = Rc::new(on_change);

    let area_id = sub_id(id, "area");
    let area_track = Track::default();
    let by_area = on_change.clone();
    let area = crate::named(
        div(),
        Role::Slider,
        area_id.clone(),
        crate::t!(cx, colorPicker.saturation),
    );
    let area = pointer_track(area, area_id, &area_track, move |[x, y], w, cx| {
        by_area([h, x, 1. - y], w, cx)
    })
    .relative()
    .w_full()
    .h(px(AREA_HEIGHT))
    .rounded(px(8.))
    .cursor_pointer()
    .bg(linear_gradient(
        90.,
        linear_color_stop(white(), 0.),
        linear_color_stop(solid([h, 1., 1.]), 1.),
    ))
    .child(
        div()
            .absolute()
            .size_full()
            .rounded(px(8.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(hsla(0., 0., 0., 0.), 0.),
                linear_color_stop(hsla(0., 0., 0., 1.), 1.),
            )),
    )
    .child(area_track.measure())
    .child(thumb(solid(hsv)).left(relative(s)).top(relative(1. - v)));

    let hue_id = sub_id(id, "hue");
    let hue_track = Track::default();
    let (by_bar, by_a11y) = (on_change.clone(), on_change);
    let sectors = (0..6).map(|i| {
        let at = |k: u32| solid([k as f32 * 60., 1., 1.]);
        // gpui clips to rectangles, so the bar's ends round themselves.
        div()
            .flex_1()
            .h_full()
            .when(i == 0, |d| d.rounded_l_full())
            .when(i == 5, |d| d.rounded_r_full())
            .bg(linear_gradient(
                90.,
                linear_color_stop(at(i), 0.),
                linear_color_stop(at(i + 1), 1.),
            ))
    });
    let track = div()
        .absolute()
        .left(px(THUMB / 2.))
        .right(px(THUMB / 2.))
        .top_0()
        .bottom_0()
        .child(hue_track.measure())
        .child(
            div()
                .absolute()
                .top(px((THUMB - 10.) / 2.))
                .w_full()
                .h(px(10.))
                .flex()
                .rounded_full()
                .overflow_hidden()
                .children(sectors),
        )
        .child(
            thumb(solid([h, 1., 1.]))
                .left(relative(h / 360.))
                .top(px(THUMB / 2.)),
        );
    let bar = crate::named(
        div(),
        Role::Slider,
        hue_id.clone(),
        crate::t!(cx, colorPicker.hue),
    )
    .aria_numeric_value(f64::from(h))
    .aria_min_numeric_value(0.)
    .aria_max_numeric_value(360.);
    let bar = on_set_value(bar, move |deg, w, cx| {
        by_a11y([(deg as f32).clamp(0., 360.), s, v], w, cx)
    });
    let bar = pointer_track(bar, hue_id, &hue_track, move |[x, _], w, cx| {
        by_bar([slider_value(x, 0., 1., 0., 360., 0.), s, v], w, cx)
    });

    div()
        .flex()
        .flex_col()
        .gap(th.tokens.space.sm)
        .child(area)
        .child(
            bar.relative()
                .w_full()
                .h(px(THUMB))
                .cursor_pointer()
                .child(track),
        )
}

/// A colour chooser: saturation/value square, hue bar and hex field kept in sync; read the result with `rgb`.
pub struct ColorPicker {
    id: ElementId,
    hsv: [f32; 3],
    text: Entity<EditableTextState>,
    /// The field's text as the picker last agreed on it, so only the user's edits are parsed back.
    seen: String,
    focus_pending: bool,
    _observe: Subscription,
}

impl ColorPicker {
    /// Controls get ids `{id}.area`, `{id}.hue`, `{id}.hex` and `{id}.preview`; the hex field takes focus on the first frame.
    pub fn new(id: impl Into<ElementId>, hsv: [f32; 3], cx: &mut App) -> Entity<Self> {
        let id = id.into();
        cx.new(|cx| {
            let seen = to_hex(hsv_to_rgb(hsv));
            // Selected, so typing or pasting a color replaces it.
            let text = cx.new(|cx| {
                let mut text = EditableTextState::new(StringStorage::from(seen.as_str()), cx);
                text.select_document(cx);
                text
            });
            let observe = cx.observe(&text, |this: &mut Self, text, cx| {
                let typed = text.read(cx).as_str().to_owned();
                if this.seen == typed {
                    return;
                }
                this.seen.clone_from(&typed);
                if let Some(rgb) = parse_hex(&typed).filter(|rgb| *rgb != hsv_to_rgb(this.hsv))
                {
                    this.hsv = rgb_to_hsv(rgb);
                }
                cx.notify();
            });
            Self {
                id,
                hsv,
                text,
                seen,
                focus_pending: true,
                _observe: observe,
            }
        })
    }

    pub fn rgb(&self) -> [u8; 3] {
        hsv_to_rgb(self.hsv)
    }

    fn set(&mut self, hsv: [f32; 3], window: &mut Window, cx: &mut Context<Self>) {
        self.hsv = hsv;
        let text = to_hex(hsv_to_rgb(hsv));
        self.seen.clone_from(&text);
        self.text.update(cx, |t, cx| t.emplace(&text, cx));
        window.focus(&self.text.read(cx).focus_handle(cx), cx);
        cx.notify();
    }
}

impl gpui::Focusable for ColorPicker {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.text.read(cx).focus_handle(cx)
    }
}

impl Render for ColorPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let me = cx.entity();
        // Focus waits for the first frame so whatever hosts the picker can note what had focus before it.
        if std::mem::take(&mut self.focus_pending) {
            let handle = self.text.read(cx).focus_handle(cx);
            window.on_next_frame(move |window, cx| window.focus(&handle, cx));
        }
        let picker = sv_and_hue(&self.id, self.hsv, &th, cx, move |hsv, w, cx| {
            me.update(cx, |this, cx| this.set(hsv, w, cx))
        });
        let preview = crate::controls::swatch(
            sub_id(&self.id, "preview"),
            crate::t!(cx, canvas.toolOptions.newColorPreview),
            solid(self.hsv),
            false,
            &th,
            layout,
        );
        let field = th
            .text(
                Theme::surface(div(), &th.recipes.field.surface.rest),
                &th.recipes.text.mono,
            )
            .flex_1()
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(th.tokens.palette.fg)
            .child(
                text_input(sub_id(&self.id, "hex"))
                    .state(self.text.downgrade())
                    .caret_color(th.tokens.palette.fg)
                    .selection_color(th.tokens.palette.halo)
                    .w_full(),
            );
        let hex = div()
            .flex()
            .items_center()
            .gap(th.tokens.space.sm)
            .child(
                th.text(div(), &th.recipes.text.muted)
                    .child(crate::t!(cx, colorPicker.hex)),
            )
            .child(field)
            .child(preview);
        div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .child(picker)
            .child(hex)
    }
}
