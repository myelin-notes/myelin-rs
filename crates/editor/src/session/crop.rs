use myelin_core::{
    block::{BlockId, BlockKind, ImageBlock},
    doc::{Document, ElementHandle},
};

use super::{Session, Tool, selection::Gesture};
use crate::blocks::image;

/// The image whose crop handles are up.
pub(super) struct Crop {
    pub id: BlockId,
    /// Frame and crop as they were on entry, restored on cancel.
    rect: [f32; 4],
    crop: [f32; 4],
    /// Entered from the toolbar button, so leaving by deselection cancels; a double-click entry commits.
    toolbar: bool,
    /// The crop under a handle drag; pointer moves never write the document.
    pub preview: Option<[f32; 4]>,
}

fn image_of(doc: &Document, id: BlockId) -> Option<([f32; 4], &ImageBlock)> {
    let (_, block) = doc.find_block(id)?;
    match &block.kind {
        BlockKind::Image(image) => Some((block.rect, image)),
        _ => None,
    }
}

impl Session {
    fn selected_image(&self, doc: &Document) -> Option<BlockId> {
        match self.selected {
            Some(ElementHandle::Block(id)) if image_of(doc, id).is_some() => Some(id),
            _ => None,
        }
    }

    fn croppable(&self, doc: &Document, id: BlockId) -> bool {
        !doc.is_locked(&ElementHandle::Block(id))
            && image_of(doc, id).is_some_and(|(_, i)| doc.blobs.get(&i.blob).is_some())
    }

    pub fn cropping(&self) -> Option<BlockId> {
        self.crop.as_ref().map(|c| c.id)
    }

    /// The crop to draw when `id` is being cropped.
    pub(crate) fn crop_of(&self, doc: &Document, id: BlockId) -> Option<[f32; 4]> {
        let c = self.crop.as_ref().filter(|c| c.id == id)?;
        c.preview.or_else(|| image_of(doc, id).map(|(_, i)| i.crop))
    }

    /// The toolbar's crop button for the selection: pressed while cropping.
    pub fn crop_ui(&self, doc: &Document) -> Option<bool> {
        let id = self.selected_image(doc)?;
        self.croppable(doc, id).then(|| self.cropping() == Some(id))
    }

    pub fn toggle_crop(&mut self, doc: &mut Document) {
        if self.crop.is_some() {
            self.end_crop(doc, true);
        } else if let Some(id) = self.selected_image(doc) {
            self.enter_crop(doc, id, true);
        }
    }

    fn enter_crop(&mut self, doc: &mut Document, id: BlockId, toolbar: bool) {
        if !self.croppable(doc, id) {
            return;
        }
        let Some((rect, image)) = image_of(doc, id) else {
            return;
        };
        self.crop = Some(Crop {
            id,
            rect,
            crop: image.crop,
            toolbar,
            preview: None,
        });
        doc.canvas_undo_boundary();
    }

    /// Leaves crop mode, keeping the edited crop or putting back the frame and crop from entry.
    pub fn end_crop(&mut self, doc: &mut Document, commit: bool) {
        let Some(c) = self.crop.take() else {
            return;
        };
        if matches!(self.sel.gesture, Gesture::Drag(_)) {
            self.sel.gesture = Gesture::Idle;
        }
        doc.canvas_undo_boundary();
        if !commit
            && let Some((_, image)) = image_of(doc, c.id)
            && !doc.is_locked(&ElementHandle::Block(c.id))
        {
            let kind = BlockKind::Image(ImageBlock {
                crop: c.crop,
                ..image.clone()
            });
            doc.set_kind(c.id, kind);
            doc.set_rect(&ElementHandle::Block(c.id), c.rect);
            doc.canvas_undo_boundary();
        }
    }

    /// A press outside the image being cropped leaves the mode the way its entry calls for.
    pub(super) fn leave_crop(&mut self, doc: &mut Document) {
        if let Some(toolbar) = self.crop.as_ref().map(|c| c.toolbar) {
            self.end_crop(doc, !toolbar);
        }
    }

    pub(super) fn sync_crop(&mut self, doc: &mut Document) {
        let Some(id) = self.cropping() else {
            return;
        };
        if !self.croppable(doc, id) {
            self.crop = None;
        } else if self.tool != Tool::Select || self.selected_image(doc) != Some(id) {
            self.leave_crop(doc);
        }
    }

    pub(super) fn double_click_image(&mut self, doc: &mut Document, id: BlockId) {
        // A second double-click applies; after a toolbar entry it starts over, as the pinned editor does.
        match self.crop.as_ref() {
            Some(c) if c.id == id && !c.toolbar => self.end_crop(doc, true),
            _ => {
                self.end_crop(doc, false);
                self.select(doc, Some(ElementHandle::Block(id)));
                self.enter_crop(doc, id, false);
            }
        }
        self.sel.gesture = Gesture::Idle;
    }

    pub(super) fn commit_crop(&mut self, doc: &mut Document, id: BlockId) {
        let Some(crop) = self
            .crop
            .as_mut()
            .filter(|c| c.id == id)
            .and_then(|c| c.preview.take())
        else {
            return;
        };
        if let Some((_, image)) = image_of(doc, id) {
            let kind = BlockKind::Image(ImageBlock {
                crop,
                ..image.clone()
            });
            doc.set_kind(id, kind);
        }
    }

    /// The selected image's source link; only web URLs are ever opened.
    pub fn source_url(&self, doc: &Document) -> Option<String> {
        let (_, image) = image_of(doc, self.selected_image(doc)?)?;
        let url = image.source_url.as_ref()?;
        let lower = url.to_ascii_lowercase();
        (lower.starts_with("http://") || lower.starts_with("https://")).then(|| url.clone())
    }
}

/// The frame a handle drag gives while cropping `id`, keeping its crop for the release.
pub(super) fn drag(
    crop: &mut Option<Crop>,
    doc: &Document,
    id: BlockId,
    rect: [f32; 4],
    handle: super::Handle,
    d: [f32; 2],
) -> Option<[f32; 4]> {
    let c = crop.as_mut().filter(|c| c.id == id)?;
    let (_, image) = image_of(doc, id)?;
    let (rect, crop) = image::crop_resize(rect, image.crop, image.source_size, handle, d);
    c.preview = Some(crop);
    Some(rect)
}
