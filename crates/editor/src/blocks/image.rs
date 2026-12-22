use std::{path::PathBuf, sync::Arc};

use futures::future::BoxFuture;
use gpui::{ClipboardEntry, Context, Global, Window};
use myelin_core::doc::{ElementHandle, LayerId};
use myelin_core::{
    block::{BlockId, BlockKind, ImageBlock},
    doc::Document,
};

use super::{PrepareCtx, audio, page::widget};
use crate::{
    render::Quad,
    session::{Handle, Session},
    textures::TextureKey,
    view::CanvasView,
};

/// Share of the viewport a new image may fill.
const VIEWPORT_FIT: f32 = 0.8;
const CROP_DIM: f32 = 0.4;
const MIN_CROP: f32 = 1.0;
/// Caps on a downloaded image, which is untrusted.
pub const MAX_URL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_URL_PIXELS: u64 = 100_000_000;

/// The answer to a web address; `body` may be left empty when `mime` is not an image.
pub struct Fetched {
    pub mime: String,
    pub body: Vec<u8>,
}

/// Installed by the app, so the editor holds no network code; `None` is any failure.
pub struct ImageFetcher(pub fn(String) -> BoxFuture<'static, Option<Fetched>>);

impl Global for ImageFetcher {}

/// The address as typed, trimmed, when it is one the app fetches.
pub(crate) fn web_url(input: &str) -> Option<&str> {
    let url = input.trim();
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))?;
    rest.starts_with(|c: char| !c.is_whitespace())
        .then_some(url)
}

/// The host shown for a `web_url`; `None` with credentials, which would be stored in the document.
pub(crate) fn url_host(url: &str) -> Option<String> {
    let authority = url
        .split_once("://")?
        .1
        .split(['/', '?', '#', '\\'])
        .next()?;
    if authority.contains('@') {
        return None;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

pub(crate) enum UrlError {
    Fetch,
    NotImage(String),
    Undecodable,
}

/// A downloaded picture that passed every check, not yet in the document.
pub(crate) struct Downloaded {
    pub bytes: Arc<[u8]>,
    size: [u32; 2],
    url: String,
}

/// Decodes, so run it off the UI thread.
pub(crate) fn check_download(
    url: String,
    got: Option<Fetched>,
) -> Result<Downloaded, UrlError> {
    let Fetched { mime, body } = got.ok_or(UrlError::Fetch)?;
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !mime.starts_with("image/") {
        return Err(UrlError::NotImage(mime));
    }
    if body.len() as u64 > MAX_URL_BYTES {
        return Err(UrlError::Fetch);
    }
    // The header's dimensions are read first: a small file can ask for gigabytes.
    let small = image::ImageReader::new(std::io::Cursor::new(&body))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .is_some_and(|(w, h)| u64::from(w) * u64::from(h) <= MAX_URL_PIXELS);
    let size = small
        .then(|| natural_size(&body))
        .flatten()
        .ok_or(UrlError::Undecodable)?;
    Ok(Downloaded {
        bytes: body.into(),
        size,
        url,
    })
}

/// Draws the image, or a box where it is missing or does not decode; `cropping` is the crop being edited.
pub(crate) fn prepare(ctx: &mut PrepareCtx<'_>, cropping: Option<[f32; 4]>) {
    for block in ctx.blocks {
        let BlockKind::Image(image) = &block.el.kind else {
            continue;
        };
        let key = widget::key("image", &image.blob, false);
        if let Some(bytes) = ctx.blobs.get(&image.blob) {
            ctx.textures
                .request(key, 0, move || widget::decode_raster(&bytes));
        }
        let texture = ctx.textures.best(key, 0).map(|e| e.key);
        let soft = ctx.soft.map(|v| v * 0.13);
        ctx.quads
            .extend(quads(block.rect, image, cropping, texture, soft));
    }
}

fn quads(
    rect: [f32; 4],
    image: &ImageBlock,
    cropping: Option<[f32; 4]>,
    texture: Option<TextureKey>,
    soft: [f32; 4],
) -> Vec<Quad> {
    let shown = ImageBlock {
        crop: cropping.unwrap_or(image.crop),
        ..image.clone()
    };
    let (Some(uv), Some(key)) = (shown.crop_uv(), texture) else {
        return vec![Quad::rounded(rect, 3.0, soft)];
    };
    let mut out = Vec::new();
    if cropping.is_some() {
        let [x, y, w, h] = shown.crop;
        let [sw, sh] = shown.source_size.map(|v| v as f32);
        let (sx, sy) = (rect[2] / w, rect[3] / h);
        out.push(Quad::textured(
            [rect[0] - x * sx, rect[1] - y * sy, sw * sx, sh * sy],
            key,
            CROP_DIM,
        ));
    }
    out.push(Quad {
        uv,
        ..Quad::textured(rect, key, 1.0)
    });
    out
}

/// The original size in pixels as displayed, or `None` when the bytes do not decode.
pub fn natural_size(bytes: &[u8]) -> Option<[u32; 2]> {
    widget::decode_oriented(bytes).map(|i| [i.width(), i.height()])
}

/// Adds the image to the active layer, centred on `at` (screen px) and fitted within the viewport; bytes that are not an image are ignored.
pub fn insert(
    session: &mut Session,
    doc: &mut Document,
    bytes: Arc<[u8]>,
    at: [f32; 2],
    viewport: [f32; 2],
) -> Option<BlockId> {
    let size = natural_size(&bytes)?;
    place(session, doc, bytes, size, None, at, viewport)
}

fn place(
    session: &mut Session,
    doc: &mut Document,
    bytes: Arc<[u8]>,
    size: [u32; 2],
    source_url: Option<String>,
    at: [f32; 2],
    viewport: [f32; 2],
) -> Option<BlockId> {
    let [w, h] = size.map(|v| v as f32);
    let zoom = session.camera.zoom;
    let scale = (VIEWPORT_FIT * viewport[0] / zoom / w)
        .min(VIEWPORT_FIT * viewport[1] / zoom / h)
        .min(1.0);
    let [x, y] = session.camera.screen_to_world(at);
    doc.canvas_undo_boundary();
    let layer = session.active_layer(doc).unwrap_or_else(|| doc.add_layer());
    session.set_active_layer(doc, layer);
    let rect = [
        x - w * scale / 2.0,
        y - h * scale / 2.0,
        w * scale,
        h * scale,
    ];
    let id = add(doc, layer, rect, bytes, size, source_url);
    doc.canvas_undo_boundary();
    id
}

/// An image pasted while editing a page: fitted to its content box, hung at world `at` (the caret) and given room, as the pin does.
pub fn insert_in_page(
    session: &mut Session,
    doc: &mut Document,
    bytes: Arc<[u8]>,
    page: BlockId,
    at: [f32; 2],
) -> Option<BlockId> {
    let size = natural_size(&bytes)?;
    let (_, el) = doc.find_block(page)?;
    let BlockKind::Page(p) = &el.kind else {
        return None;
    };
    let fit = [el.rect[2], p.page_h].map(|v| v - 2.0 * p.margin);
    let [w, h] = size.map(|v| v as f32);
    let scale = (fit[0] / w).min(fit[1] / h).min(1.0);
    let rect = [at[0], at[1], w * scale, h * scale];
    doc.canvas_undo_boundary();
    let layer = session.active_layer(doc).unwrap_or_else(|| doc.add_layer());
    let id = add(doc, layer, rect, bytes, size, None)?;
    session.attach(doc, &ElementHandle::Block(id), page, at, true);
    doc.canvas_undo_boundary();
    Some(id)
}

fn add(
    doc: &mut Document,
    layer: LayerId,
    rect: [f32; 4],
    bytes: Arc<[u8]>,
    size: [u32; 2],
    source_url: Option<String>,
) -> Option<BlockId> {
    let blob = doc.blobs.insert(bytes);
    let [w, h] = size.map(|v| v as f32);
    doc.add_block(
        layer,
        rect,
        BlockKind::Image(ImageBlock {
            blob,
            source_size: size,
            crop: [0.0, 0.0, w, h],
            source_url,
        }),
    )
}

/// Where a handle drag by `d` leaves the frame and crop: the pixel scale holds and the opposite side stays put.
pub fn crop_resize(
    rect: [f32; 4],
    crop: [f32; 4],
    source: [u32; 2],
    handle: Handle,
    d: [f32; 2],
) -> ([f32; 4], [f32; 4]) {
    let at = handle.at();
    let mut ratio = [0, 1].map(|i| (rect[2 + i] + (2.0 * at[i] - 1.0) * d[i]) / rect[2 + i]);
    // Corners keep the crop's shape.
    if at[0] != 0.5 && at[1] != 0.5 {
        let uniform = if ratio[0].abs() > ratio[1].abs() {
            ratio[0]
        } else {
            ratio[1]
        };
        ratio = [uniform; 2];
    }
    let (mut out_rect, mut out) = (rect, crop);
    for i in 0..2 {
        if at[i] == 0.5 {
            continue;
        }
        let fixed = 1.0 - at[i];
        let (scale, natural) = (rect[2 + i] / crop[2 + i], source[i] as f32);
        let anchor = crop[i] + crop[2 + i] * fixed;
        let max = if fixed == 1.0 {
            anchor
        } else {
            natural - anchor
        };
        let mut size = crop[2 + i];
        if max >= MIN_CROP {
            size = (ratio[i].abs() * crop[2 + i]).max(MIN_CROP).min(max);
        }
        let start = if fixed == 1.0 {
            (anchor - size).max(0.0)
        } else {
            anchor
        };
        // Core compares in f64, so an f32 sum rounded past the edge would be refused.
        while f64::from(start) + f64::from(size) > f64::from(natural) {
            size = size.next_down();
        }
        out[i] = start;
        out[2 + i] = size;
        out_rect[i] = rect[i] + rect[2 + i] * fixed - (anchor - start) * scale;
        out_rect[2 + i] = size * scale;
    }
    (out_rect, out)
}

impl CanvasView {
    /// Prompts for image files and adds them at the centre of the view.
    pub(crate) fn import_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        let center = center(window);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.add_image_files(paths, center, window, cx)
            });
        })
        .detach();
    }

    pub(crate) fn add_image_files(
        &mut self,
        paths: Vec<PathBuf>,
        at: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for path in paths {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if let Some(mime) = audio::mime_of(&ext) {
                self.add_audio_file(path, mime, at, cx);
                continue;
            }
            let load = cx.background_executor().spawn(async move {
                if image::ImageFormat::from_extension(&ext).is_none() {
                    return Err(Some(ext));
                }
                std::fs::read(&path).map(Arc::from).map_err(|_| None)
            });
            self.add_loaded(load, at, window, cx);
        }
    }

    /// `Err(Some)` is an unsupported type, `Err(None)` a file that could not be read.
    fn add_loaded(
        &mut self,
        load: gpui::Task<Result<Arc<[u8]>, Option<String>>>,
        at: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vp = window.viewport_size();
        let vp = [vp.width.as_f32(), vp.height.as_f32()];
        cx.spawn(async move |this, cx| {
            let loaded = match load.await {
                Ok(bytes) => cx
                    .background_executor()
                    .spawn(async move { natural_size(&bytes).map(|size| (bytes, size)) })
                    .await
                    .ok_or(None),
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |view, cx| {
                match loaded {
                    Ok((bytes, size)) => {
                        place(&mut view.session, &mut view.doc, bytes, size, None, at, vp);
                    }
                    Err(Some(kind)) => ui::toast_error(
                        ui::i18n::keys::canvas::embedComposer::errors::unsupportedDesc
                            .get(cx, &[("type", &kind)]),
                        cx,
                    ),
                    Err(None) => {
                        ui::toast_error(ui::t!(cx, canvas.embedComposer.errors.embedFailed), cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Adds a downloaded picture at the centre of the view, keeping its address.
    pub(crate) fn embed_download(
        &mut self,
        got: &Downloaded,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vp = window.viewport_size();
        let placed = place(
            &mut self.session,
            &mut self.doc,
            got.bytes.clone(),
            got.size,
            Some(got.url.clone()),
            center(window),
            [vp.width.as_f32(), vp.height.as_f32()],
        );
        if placed.is_none() {
            ui::toast_error(ui::t!(cx, canvas.embedComposer.errors.embedFailed), cx);
        }
        cx.notify();
    }

    /// Adds the clipboard's images and image files at the centre of the view; false when it holds none.
    pub(crate) fn paste_images(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let at = center(window);
        let mut any = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(i) => {
                    let load = gpui::Task::ready(Ok(Arc::from(i.bytes.as_slice())));
                    self.add_loaded(load, at, window, cx);
                    any = true;
                }
                ClipboardEntry::ExternalPaths(p) => {
                    self.add_image_files(p.paths().to_vec(), at, window, cx);
                    any = true;
                }
                ClipboardEntry::String(_) => {}
            }
        }
        any
    }
}

fn center(window: &Window) -> [f32; 2] {
    let vp = window.viewport_size();
    [vp.width.as_f32() / 2.0, vp.height.as_f32() / 2.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_picture_is_a_visible_box_and_cropping_dims_the_rest() {
        let image = ImageBlock {
            blob: "a".into(),
            source_size: [200, 100],
            crop: [50.0, 0.0, 100.0, 100.0],
            source_url: None,
        };
        let rect = [10.0, 20.0, 50.0, 50.0];
        let soft = [0.1; 4];
        let missing = quads(rect, &image, None, None, soft);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].rect, rect);
        let shown = quads(rect, &image, None, Some((1, 0)), soft);
        assert_eq!((shown.len(), shown[0].uv), (1, [0.25, 0.0, 0.75, 1.0]));
        let cropping = quads(rect, &image, Some(image.crop), Some((1, 0)), soft);
        assert_eq!(cropping[0].rect, [-15.0, 20.0, 100.0, 50.0]);
        assert_eq!(cropping[1].rect, rect);
    }
}
