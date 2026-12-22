//! Ink attached to a page or PDF takes part in the stacking order (D109).
use myelin_core::{
    block::*,
    doc::*,
    node::*,
    stroke::{Geometry, pack},
};

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    vec![pack([x, y, 2.], 1, false), pack([x + 40., y, 2.], 1, true)]
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind_ {
    Text,
    Pdf,
}

struct Canvas {
    d: Document,
    layer: LayerId,
    other: LayerId,
    frame: BlockId,
    kind: Kind_,
}

fn canvas(kind: Kind_) -> Canvas {
    let mut d = Document::new();
    let layer = d.add_layer();
    let other = d.add_layer();
    let frame = match kind {
        Kind_::Text => {
            let page = BlockKind::Page(Page::preset(Preset::A4));
            let frame = d.add_block(layer, [0., 0., 300., 400.], page).unwrap();
            d.insert_node(frame, 0, NodeData::plain(Kind::Para, "text"));
            frame
        }
        Kind_::Pdf => {
            let blob = d.blobs.insert(b"pdf".as_slice().into());
            let pdf = BlockKind::Pdf {
                blob,
                pages: vec![[300., 400.]; 2],
            };
            d.add_block(layer, [0., 0., 300., 800.], pdf).unwrap()
        }
    };
    d.enable_canvas_history();
    Canvas {
        d,
        layer,
        other,
        frame,
        kind,
    }
}

impl Canvas {
    fn image(&mut self, layer: LayerId) -> Id {
        let blob = self.d.blobs.insert(b"image".as_slice().into());
        let image = BlockKind::Image(ImageBlock {
            blob,
            source_size: [10, 10],
            crop: [0., 0., 10., 10.],
            source_url: None,
        });
        self.d
            .add_block(layer, [20., 20., 100., 100.], image)
            .unwrap()
    }

    fn pen(&mut self) -> Id {
        let points = line(30., 40.);
        let ink = match self.kind {
            Kind_::Text => self
                .d
                .add_anchored_stroke(self.frame, &points, 0, [0.; 2], false, 0.),
            Kind_::Pdf => {
                let page = self.d.pdf_pages(self.frame).unwrap()[0].id;
                let layer = self.d.layers()[0].id;
                self.d
                    .add_pdf_ink(self.frame, page, layer, &Geometry::Packed(points))
            }
        };
        match ink {
            Some(ElementHandle::Ink { id, .. }) => id,
            other => panic!("{other:?}"),
        }
    }

    fn free(&mut self, layer: LayerId) -> Id {
        self.d.add_stroke(layer, &line(30., 40.));
        let l = self.d.layers().iter().find(|l| l.id == layer).unwrap();
        self.d.stroke_id(layer, l.strokes() - 1).unwrap()
    }

    fn stroke(&self, id: Id) -> ElementHandle {
        let (layer, index) = self
            .d
            .layers()
            .iter()
            .find_map(|l| Some((l.id, l.stroke_index(id)?)))
            .unwrap();
        ElementHandle::Stroke { layer, index }
    }

    fn ink(&self, id: Id) -> ElementHandle {
        ElementHandle::Ink {
            page: self.frame,
            id,
        }
    }

    fn attach(&mut self, id: Id) {
        let stroke = self.stroke(id);
        let done = match self.kind {
            Kind_::Text => self.d.anchor(&stroke, self.frame, 0, [0.; 2], false),
            Kind_::Pdf => {
                let page = self.d.pdf_pages(self.frame).unwrap()[0].id;
                self.d.anchor_ink_to_pdf(&stroke, self.frame, page)
            }
        };
        assert!(done.is_some());
    }

    fn release(&mut self, id: Id) {
        assert!(self.d.unanchor(&self.ink(id)).is_some());
    }

    fn hit(&self) -> Option<Id> {
        match self.d.hit([50., 40.], 3., true, |_| true)? {
            ElementHandle::Block(id) | ElementHandle::Ink { id, .. } => Some(id),
            ElementHandle::Stroke { layer, index } => self.d.stroke_id(layer, index),
        }
    }

    fn reorder(&mut self, layer: LayerId, id: Id, higher: bool) {
        let element = if self.d.find_block(id).is_some() {
            ElementHandle::Block(id)
        } else if let Some(l) = self
            .d
            .layers()
            .iter()
            .find(|l| l.stroke_index(id).is_some())
        {
            ElementHandle::Stroke {
                layer: l.id,
                index: l.stroke_index(id).unwrap(),
            }
        } else {
            self.ink(id)
        };
        assert!(self.d.reorder(layer, &[element], higher));
    }

    /// What a layer paints, bottom to top, the same after a reload.
    fn order(&self, layer: LayerId) -> Vec<Id> {
        let of = |d: &Document| -> Vec<Id> {
            let l = d.layers().iter().find(|l| l.id == layer).unwrap();
            l.paint_order()
                .into_iter()
                .flat_map(|run| match run {
                    PaintRun::Block(id) => vec![id],
                    PaintRun::Strokes(r) => r.filter_map(|i| d.stroke_id(layer, i)).collect(),
                    PaintRun::Ink(_, ids) => ids.to_vec(),
                })
                .collect()
        };
        let live = of(&self.d);
        assert_eq!(
            live,
            of(&Document::load(&self.d.encode()).unwrap()),
            "reload"
        );
        live
    }
}

#[test]
fn ink_drawn_over_an_image_is_on_top_and_can_be_lowered() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let image = c.image(c.layer);
        let ink = c.pen();
        assert_eq!(c.order(c.layer), [c.frame, image, ink], "{kind:?}");
        assert_eq!(c.hit(), Some(ink));
        c.d.canvas_undo_boundary();
        c.reorder(c.layer, ink, false);
        assert_eq!(c.order(c.layer), [c.frame, ink, image]);
        assert_eq!(c.hit(), Some(image));
        assert!(c.d.canvas_undo(false));
        assert_eq!(c.order(c.layer), [c.frame, image, ink]);
        c.reorder(c.layer, image, true);
        assert_eq!(c.order(c.layer), [c.frame, ink, image]);
    }
}

#[test]
fn attaching_and_releasing_keep_the_visual_order() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let under = c.image(c.layer);
        let stroke = c.free(c.layer);
        let over = c.image(c.layer);
        let expected = [c.frame, under, stroke, over];
        c.attach(stroke);
        assert_eq!(c.order(c.layer), expected, "{kind:?}");
        c.release(stroke);
        assert_eq!(c.order(c.layer), expected);
        // A marker it got from reordering stays too.
        c.reorder(c.layer, stroke, false);
        let expected = [c.frame, stroke, under, over];
        assert_eq!(c.order(c.layer), expected);
        c.attach(stroke);
        assert_eq!(c.order(c.layer), expected);
        c.release(stroke);
        assert_eq!(c.order(c.layer), expected);
    }
}

#[test]
fn ink_of_a_frame_moved_to_another_layer_lies_on_the_frame_until_ordered() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let image = c.image(c.other);
        let ink = c.pen();
        let second = c.pen();
        assert!(c.d.move_to_layer(&ElementHandle::Block(c.frame), c.other));
        assert_eq!(c.order(c.other), [c.frame, ink, second, image], "{kind:?}");
        assert_eq!(c.hit(), Some(image));
        // New ink goes on top of what shows there.
        let drawn = c.pen();
        assert_eq!(c.order(c.other), [c.frame, ink, second, image, drawn]);
        assert_eq!(c.hit(), Some(drawn));
        c.reorder(c.other, second, true);
        assert_eq!(c.order(c.other), [c.frame, ink, image, second, drawn]);
        c.reorder(c.other, image, false);
        assert_eq!(c.order(c.other), [c.frame, image, ink, second, drawn]);
        // Back where its records are, the slots and markers of that layer decide again.
        assert!(c.d.move_to_layer(&ElementHandle::Block(c.frame), c.layer));
        assert_eq!(c.order(c.layer), [c.frame, ink, second, drawn], "{kind:?}");
        assert!(c.order(c.other) == [image]);
    }
}

#[test]
fn releasing_ink_that_lies_on_its_frame_keeps_it_there() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let image = c.image(c.other);
        let ink = c.pen();
        let second = c.pen();
        assert!(c.d.move_to_layer(&ElementHandle::Block(c.frame), c.other));
        c.release(ink);
        assert_eq!(c.order(c.other), [c.frame, ink, second, image], "{kind:?}");
        c.release(second);
        assert_eq!(c.order(c.other), [c.frame, ink, second, image]);
    }
}

#[test]
fn ink_attached_from_another_layer_lands_on_top() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let image = c.image(c.layer);
        let stroke = c.free(c.other);
        c.attach(stroke);
        assert_eq!(c.order(c.layer), [c.frame, image, stroke], "{kind:?}");
        assert!(c.order(c.other).is_empty());
        c.reorder(c.layer, stroke, false);
        assert_eq!(c.order(c.layer), [c.frame, stroke, image]);
    }
}

#[test]
fn ink_reattached_to_a_frame_in_another_layer_lands_on_top() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let ink = c.pen();
        let image = c.image(c.other);
        let (frame, sheet) = match kind {
            Kind_::Text => {
                let page = BlockKind::Page(Page::preset(Preset::A4));
                let frame = c.d.add_block(c.other, [0., 0., 300., 400.], page).unwrap();
                c.d.insert_node(frame, 0, NodeData::plain(Kind::Para, "text"));
                (frame, None)
            }
            Kind_::Pdf => {
                let blob = c.d.blobs.insert(b"pdf".as_slice().into());
                let pdf = BlockKind::Pdf {
                    blob,
                    pages: vec![[300., 400.]],
                };
                let frame = c.d.add_block(c.other, [0., 0., 300., 400.], pdf).unwrap();
                (frame, Some(c.d.pdf_pages(frame).unwrap()[0].id))
            }
        };
        // The new frame is added after the image and so lies above it.
        let above = c.image(c.other);
        let element = c.ink(ink);
        let moved = match sheet {
            None => c.d.anchor(&element, frame, 0, [0.; 2], false),
            Some(sheet) => c.d.anchor_ink_to_pdf(&element, frame, sheet),
        };
        assert!(moved.is_some());
        let order = c.order(c.other);
        assert_eq!(order[order.len() - 1], ink, "{kind:?} {image:?} {above:?}");
    }
}

#[test]
fn hidden_and_locked_frame_layers_govern_their_ink() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let ink = c.pen();
        c.d.set_layer_locked(c.layer, true);
        assert!(!c.d.reorder(c.layer, &[c.ink(ink)], false), "{kind:?}");
        assert!(c.d.is_locked(&c.ink(ink)));
        c.d.set_layer_locked(c.layer, false);
        c.d.set_visible(c.layer, false);
        assert_eq!(c.hit(), None);
    }
}

#[test]
fn erased_pieces_keep_their_place_in_the_stack() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let ink = c.pen();
        let image = c.image(c.layer);
        c.d.cut_registered_ink(c.frame, ink, &[([50., 40.], 3.)]);
        let order = c.order(c.layer);
        assert_eq!(order.len(), 4, "{kind:?} {order:?}");
        assert_eq!((order[0], order[1], order[3]), (c.frame, ink, image));
        let piece = order[2];
        c.reorder(c.layer, piece, true);
        assert_eq!(c.order(c.layer), [c.frame, ink, image, piece]);
    }
}

#[test]
fn ink_without_its_page_falls_back_and_returns_to_its_place() {
    let mut c = canvas(Kind_::Pdf);
    let ink = c.pen();
    let image = c.image(c.layer);
    let page = c.d.pdf_pages(c.frame).unwrap()[0].id;
    c.d.canvas_undo_boundary();
    assert!(c.d.remove_pdf_page(c.frame, page));
    assert_eq!(c.order(c.layer), [c.frame, image]);
    assert_eq!(c.d.fallback_ink()[0].id, ink);
    assert_eq!(c.hit(), Some(ink));
    assert!(c.d.canvas_undo(false));
    assert_eq!(c.order(c.layer), [c.frame, ink, image]);
}

#[test]
fn a_pasted_frame_keeps_its_ink_between_the_things_around_it() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let first = c.pen();
        let image = c.image(c.layer);
        let second = c.pen();
        let clip = c.d.copy_elements(
            &[ElementHandle::Block(c.frame), ElementHandle::Block(image)],
            &Default::default(),
        );
        let before = c.order(c.layer);
        assert_eq!(before, [c.frame, first, image, second], "{kind:?}");
        let pasted = c.d.paste_elements(&clip, c.other, [500., 0.]);
        let order = c.order(c.other);
        assert_eq!(order.len(), 4);
        let [ElementHandle::Block(frame), ElementHandle::Block(picture)] = pasted[..] else {
            panic!("{pasted:?}");
        };
        assert_eq!((order[0], order[2]), (frame, picture));
    }
}

#[test]
fn deleting_the_frame_takes_its_ink_and_undo_restores_the_order() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let ink = c.pen();
        let image = c.image(c.layer);
        c.reorder(c.layer, ink, true);
        c.d.canvas_undo_boundary();
        c.d.remove_block(c.frame);
        assert_eq!(c.order(c.layer), [image], "{kind:?}");
        assert!(c.d.canvas_undo(false));
        assert_eq!(c.order(c.layer), [c.frame, image, ink]);
    }
}

#[test]
fn a_reorder_and_an_attach_made_apart_converge() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let stroke = c.free(c.layer);
        let image = c.image(c.layer);
        let mut peer = Canvas {
            d: Document::load(&c.d.encode()).unwrap(),
            ..c
        };
        peer.reorder(c.layer, stroke, true);
        c.attach(stroke);
        let (a, b) = (c.d.encode(), peer.d.encode());
        c.d.apply_snapshot(&b).unwrap();
        peer.d.apply_snapshot(&a).unwrap();
        assert_eq!(c.order(c.layer), peer.order(c.layer), "{kind:?}");
        assert_eq!(c.order(c.layer), [c.frame, image, stroke]);
    }
}

#[test]
fn erasing_reordered_ink_leaves_its_pieces_where_it_was() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        let ink = c.pen();
        let image = c.image(c.layer);
        c.reorder(c.layer, ink, true);
        assert_eq!(c.order(c.layer), [c.frame, image, ink], "{kind:?}");
        c.d.cut_registered_ink(c.frame, ink, &[([50., 40.], 3.)]);
        let order = c.order(c.layer);
        assert_eq!(order.len(), 4, "{kind:?} {order:?}");
        assert_eq!((order[0], order[1], order[2]), (c.frame, image, ink));
    }
}

#[test]
fn neighbouring_ink_of_one_frame_paints_as_one_run() {
    for kind in [Kind_::Text, Kind_::Pdf] {
        let mut c = canvas(kind);
        for _ in 0..3 {
            c.pen();
        }
        let runs = c.d.layers()[0].paint_order();
        assert_eq!(runs.len(), 2, "{kind:?} {runs:?}");
    }
}

/// Local page changes write outside the observer, so each must leave the stack as a reload reads it.
#[test]
fn pdf_page_changes_keep_the_stack() {
    let mut c = canvas(Kind_::Pdf);
    let ink = c.pen();
    let image = c.image(c.layer);
    let expected = [c.frame, ink, image];
    let first = c.d.pdf_pages(c.frame).unwrap()[0].id;
    assert!(c.d.insert_pdf_blank(c.frame, 0, [300., 400.]).is_some());
    assert_eq!(c.order(c.layer), expected);
    assert!(c.d.move_pdf_page(c.frame, first, 2));
    assert_eq!(c.order(c.layer), expected);
    assert!(c.d.set_pdf_horizontal(c.frame, true));
    assert_eq!(c.order(c.layer), expected);
    let frame = ElementHandle::Block(c.frame);
    assert!(c.d.set_rect(&frame, [0., 0., 600., 400.]).is_some());
    assert_eq!(c.order(c.layer), expected);
    // Another file has other pages, so the ink falls back.
    let blob = c.d.blobs.insert(b"other".as_slice().into());
    let pages = vec![[300., 400.]];
    c.d.set_kind(c.frame, BlockKind::Pdf { blob, pages });
    assert_eq!(c.order(c.layer), [c.frame, image]);
    assert_eq!(c.d.fallback_ink()[0].id, ink);
}
