use std::sync::Arc;

use gpui::{
    App, Bounds, Context, Div, FontWeight, Hsla, ObjectFit, PaintQuad, Pixels, RenderImage,
    Role, SharedString, Stateful, Window, canvas, div, img, point, prelude::*, px, size,
};
use image::{RgbaImage, imageops, imageops::FilterType};
use myelin_core::{block::BlobId, doc::CanvasPattern};
use ui::{Theme, color_picker::srgb, icon, icons};

use super::{CanvasStyleEditor, ColorField};
use crate::{blocks::page::widget, canvas_style::Resolved};

const SWATCH_RADIUS: Pixels = px(9.);
// The swatches' 4:3 at about twice the size settings shows them.
const PREVIEW_PX: [u32; 2] = [320, 240];

/// The background image tiled for its swatch.
#[derive(Default)]
pub(super) struct TilePreview {
    /// The image to show; `image` is still the one before it while this decodes, so the swatch never blinks.
    wanted: Option<BlobId>,
    image: Option<Arc<RenderImage>>,
}

impl TilePreview {
    /// Decodes `tile` off the main thread, once per image.
    pub fn follow(
        &mut self,
        tile: Option<(BlobId, Arc<[u8]>)>,
        cx: &mut Context<CanvasStyleEditor>,
    ) {
        if self.wanted.as_ref() == tile.as_ref().map(|t| &t.0) {
            return;
        }
        let Some((blob, bytes)) = tile else {
            self.wanted = None;
            if let Some(old) = self.image.take() {
                // This frame's window is being drawn and would be skipped.
                cx.defer(move |cx| cx.drop_image(old, None));
            }
            return;
        };
        self.wanted = Some(blob.clone());
        cx.spawn(async move |this, cx| {
            let image = cx
                .background_executor()
                .spawn(async move { tiled_preview(&bytes) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.preview.wanted.as_ref() == Some(&blob) {
                    this.preview.release(cx);
                    this.preview.image = image;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Frees the image's texture.
    pub fn release(&mut self, cx: &mut App) {
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
    }
}

impl CanvasStyleEditor {
    pub(super) fn pattern_swatch(
        &self,
        pattern: CanvasPattern,
        look: &Resolved,
        th: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &th.tokens.palette;
        let selected = look.pattern == pattern;
        let label = match pattern {
            CanvasPattern::Grid => ui::t!(cx, settings.canvasStyle.options.grid),
            CanvasPattern::Dots => ui::t!(cx, settings.canvasStyle.options.dots),
            CanvasPattern::Lines => ui::t!(cx, settings.canvasStyle.options.lines),
            CanvasPattern::Blank => ui::t!(cx, settings.canvasStyle.options.blank),
            CanvasPattern::Image => ui::t!(cx, settings.canvasStyle.options.image),
        };
        let shown =
            |field: ColorField| field.of(look).custom().map_or(field.inherited(th), srgb);
        let color = shown(ColorField::Pattern);
        let content = match pattern {
            CanvasPattern::Blank => None,
            CanvasPattern::Image if self.preview.wanted.is_none() => {
                Some(icon(icons::IMAGE, px(20.), p.muted).into_any_element())
            }
            CanvasPattern::Image => self.preview.image.clone().map(|image| {
                img(image)
                    .absolute()
                    .size_full()
                    .rounded(SWATCH_RADIUS)
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            }),
            _ => Some(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| paint_pattern(pattern, color, bounds, window),
                )
                .absolute()
                .size_full()
                .into_any_element(),
            ),
        };
        let id = self.pattern_id(pattern);
        let snappy = &th.tokens.motion.snappy;
        let layer = |part: &str| {
            div()
                .id(SharedString::from(format!("{id}-{part}")))
                .absolute()
                .size_full()
                .rounded(SWATCH_RADIUS)
        };
        let fill = Theme::fade(layer("fill"), snappy)
            .bg(shown(ColorField::Background))
            .flex()
            .items_center()
            .justify_center()
            .children(content);
        let edge = p.control_edge;
        // The edge and ring are layers of their own, so selecting never moves the pattern.
        let rest = Theme::fade(layer("edge"), snappy)
            .border_1()
            .border_color(p.border_strong)
            .group_hover_style(id.clone(), move |s| s.border_color(edge));
        let handle = ui::focus_handle(&id.clone().into(), cx);
        let focused = handle.is_focused(window) && window.last_input_was_keyboard();
        let selection = &th.recipes.selected;
        let offset = selection.width * 2.;
        let ring = Theme::fade(layer("ring"), snappy)
            .size_auto()
            .inset(-offset)
            .rounded(SWATCH_RADIUS + offset)
            .border(selection.width)
            .border_color(if focused {
                th.recipes.focus.color
            } else {
                selection.color
            })
            .opacity(if selected || focused { 1. } else { 0. });
        let surface = div()
            .relative()
            .w_full()
            .aspect_ratio(4. / 3.)
            .child(fill)
            .child(rest)
            .child(ring);
        let hover = p.fg;
        let el = ui::named(div(), Role::Button, id.clone(), label.clone()).track_focus(&handle);
        // The tile would cover the usual focus ring, so its own ring shows focus instead.
        let el = ui::focusable(el, th).focus_visible_style(|s| s);
        th.text(Theme::fade(el, snappy), &th.recipes.text.caption)
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected { p.fg } else { p.muted })
            .hover_style(move |s| s.text_color(hover))
            .active_style(|s| s.scale(0.97))
            .group(id)
            .aria_selected(selected)
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .rounded(SWATCH_RADIUS)
            .cursor_pointer()
            .child(surface)
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.pick_pattern(pattern, cx)
            }))
    }
}

/// Centres the marks at least half a step from the edges, so none reaches past the rounded corners.
fn paint_pattern(
    pattern: CanvasPattern,
    color: Hsla,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let dots = pattern == CanvasPattern::Dots;
    let step = if dots { 10. } else { 12. };
    let marks = |start: Pixels, len: Pixels| {
        let len = len.as_f32();
        let n = (len / step).floor();
        let first = (len - (n - 1.) * step) / 2.;
        (0..n as usize).map(move |i| start + px((first + i as f32 * step).round()))
    };
    // Inside the ring drawn over it.
    let bounds = bounds.inset(px(1.));
    let (origin, area) = (bounds.origin, bounds.size);
    if dots {
        for x in marks(origin.x, area.width) {
            for y in marks(origin.y, area.height) {
                let dot = Bounds::centered_at(point(x, y), size(px(2.), px(2.)));
                window.paint_quad(PaintQuad::new(dot).background(color).corner_radii(px(1.)));
            }
        }
        return;
    }
    for y in marks(origin.y, area.height) {
        let line = Bounds::new(point(origin.x, y), size(area.width, px(1.)));
        window.paint_quad(PaintQuad::new(line).background(color));
    }
    if pattern == CanvasPattern::Grid {
        for x in marks(origin.x, area.width) {
            let line = Bounds::new(point(x, origin.y), size(px(1.), area.height));
            window.paint_quad(PaintQuad::new(line).background(color));
        }
    }
}

/// The image repeated from the top left at half the swatch's height, as in Tauri's preview.
fn tiled_preview(png: &[u8]) -> Option<Arc<RenderImage>> {
    let tile = widget::decode_oriented(png)?;
    let [w, h] = PREVIEW_PX;
    let scale = f64::from(h / 2) / f64::from(tile.height());
    // Cropped first: a strip only a few pixels high would grow very wide.
    let tile = tile.crop_imm(0, 0, (f64::from(w) / scale).ceil() as u32, tile.height());
    let width = (f64::from(tile.width()) * scale).round().max(1.0) as u32;
    let tile = tile
        .resize_exact(width, h / 2, FilterType::Triangle)
        .into_rgba8();
    let mut out = RgbaImage::new(w, h);
    imageops::tile(&mut out, &tile);
    // gpui draws BGRA.
    out.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(out)])))
}
