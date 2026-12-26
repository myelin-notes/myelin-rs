//! Dragging rows onto folders and the space below them.

use super::*;

/// How long a closed folder is hovered before it opens.
pub const HOVER_OPEN: Duration = Duration::from_millis(600);
const EDGE: f32 = 28.;
/// Scroll per tick at the very edge.
const SPEED: f32 = 12.;
const TICK: Duration = Duration::from_millis(16);

pub(super) struct DragRows {
    pub(super) id: Arc<str>,
}

pub(super) struct Drag {
    /// Every node being moved.
    ids: Vec<String>,
    /// The row the drag started on.
    pub(super) origin: Arc<str>,
    /// Where a release would put them: a folder, or `None` inside for the root.
    pub(super) over: Option<Option<Arc<str>>>,
    pointer: Point<Pixels>,
    /// The closed folder waiting to open.
    hover: Option<(Arc<str>, Task<()>)>,
    scroll: Option<Task<()>>,
}

pub(super) struct DragImage {
    label: SharedString,
    glyph: &'static str,
    color: Option<[u8; 3]>,
    /// From the row's corner to where it was pressed, which the pill's left end sits at instead.
    offset: Point<Pixels>,
}

impl Render for DragImage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let tint = match self.color {
            Some([r, g, b]) => {
                let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
                gpui::rgb_to_hsla(gpui::Rgba::new(r, g, b, 1.0))
            }
            None if self.glyph == icons::FOLDER => p.folder[0],
            None => p.muted,
        };
        div()
            .pl((self.offset.x - px(16.)).max(px(0.)))
            .pt((self.offset.y - px(15.)).max(px(0.)))
            .font_family(th.tokens.fonts.ui.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .max_w(px(280.))
                    .px(px(14.))
                    .py(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.card)
                    .shadow(
                        th.tokens
                            .shadows
                            .elevated
                            .iter()
                            .map(|s| s.to_gpui())
                            .collect(),
                    )
                    .text_color(p.fg)
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(self.glyph, px(14.), tint))
                    .child(div().min_w_0().truncate().child(self.label.clone())),
            )
    }
}

impl Sidebar {
    /// Where a release would move the dragged rows now; `Some(None)` is the root.
    pub fn drop_target(&self) -> Option<Option<&str>> {
        Some(self.drag.as_ref()?.over.as_ref()?.as_deref())
    }

    pub(super) fn begin_drag(
        &mut self,
        id: &str,
        offset: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Entity<DragImage> {
        let targets = self.tree.targets(id);
        let row = self.tree.index_of(id).map(|at| &self.tree.rows()[at]);
        let label = match (row, targets.len()) {
            (Some(row), 1) => row.name.clone().into(),
            (_, n) => ui::t!(cx, library.explorerTree.selectedCount, count = n),
        };
        let image = DragImage {
            label,
            glyph: row.map_or(icons::PAGE, |r| r.glyph),
            color: row.and_then(|r| r.color),
            offset,
        };
        self.drag = Some(Drag {
            ids: targets.iter().map(|id| id.to_string()).collect(),
            origin: id.into(),
            over: None,
            pointer: Point::default(),
            hover: None,
            scroll: None,
        });
        cx.notify();
        cx.new(|_| image)
    }

    pub(super) fn cancel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.stop_active_drag(window);
            cx.notify();
        }
    }

    /// The row under `pointer`, if it is over the list.
    fn row_at(&self, pointer: Point<Pixels>) -> Option<usize> {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let list = handle.bounds();
        if pointer.y < list.top() || pointer.y >= list.bottom() || self.tree.rows().is_empty() {
            return None;
        }
        let at = ((pointer.y - list.top() - handle.offset().y).as_f32() / ROW_HEIGHT) as usize;
        (at < self.tree.rows().len()).then_some(at)
    }

    fn aim(&mut self, cx: &mut Context<Self>) {
        let Some(pointer) = self.drag.as_ref().map(|d| d.pointer) else {
            return;
        };
        let inside = self.tree_bounds.get().contains(&pointer);
        let at = self.row_at(pointer).filter(|_| inside);
        let row = at.map(|at| &self.tree.rows()[at]);
        let folder = match (at, row) {
            (_, Some(row)) if row.id.as_ref() == TEMPLATES_PLACEHOLDER => None,
            (_, Some(row)) if row.folder => Some(row.id.clone()),
            (Some(at), Some(_)) => self
                .tree
                .parent_of(at)
                .map(|p| self.tree.rows()[p].id.clone()),
            _ => None,
        };
        let closed = row
            .filter(|r| r.folder && !r.expanded && r.id.as_ref() != TEMPLATES_PLACEHOLDER)
            .map(|r| r.id.clone());
        // Search results have no root to drop on.
        let root_allowed = !self.filter().active();
        let store = self.store.read(cx);
        let Some(drag) = &mut self.drag else { return };
        let over = store
            .library()
            .filter(|_| inside && (folder.is_some() || root_allowed))
            .filter(|l| drag.ids.iter().any(|id| l.can_move(id, folder.as_deref())))
            .map(|_| folder);
        let closed = closed.filter(|id| !drag.ids.iter().any(|d| **d == **id));
        if drag.over != over {
            drag.over = over;
            cx.notify();
        }
        if drag.hover.as_ref().map(|h| &h.0) != closed.as_ref() {
            drag.hover = closed.map(|id| {
                let open = id.clone();
                let task = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HOVER_OPEN).await;
                    this.update(cx, |this, cx| {
                        if cx.has_active_drag() && this.drag.is_some() {
                            this.toggle_folder(&open, cx);
                            this.aim(cx);
                        }
                    })
                    .ok();
                });
                (id, task)
            });
        }
    }

    /// How far to scroll this tick, for a pointer by the list's top or bottom edge.
    fn edge_speed(&self) -> f32 {
        let Some(pointer) = self.drag.as_ref().map(|d| d.pointer) else {
            return 0.;
        };
        let list = self.scroll.0.borrow().base_handle.bounds();
        if !self.tree_bounds.get().contains(&pointer) {
            return 0.;
        }
        let above = (pointer.y - list.top()).as_f32();
        let below = (list.bottom() - pointer.y).as_f32();
        if above < EDGE {
            -SPEED * (1. - above.max(0.) / EDGE)
        } else if below < EDGE {
            SPEED * (1. - below.max(0.) / EDGE)
        } else {
            0.
        }
    }

    fn scroll_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let speed = self.edge_speed();
        let handle = self.scroll.0.borrow().base_handle.clone();
        let offset = handle.offset();
        let to = (offset.y - px(speed))
            .max(-handle.max_offset().y)
            .min(px(0.));
        if speed == 0. || !cx.has_active_drag() || to == offset.y {
            if let Some(drag) = &mut self.drag {
                drag.scroll = None;
            }
            return false;
        }
        handle.set_offset(point(offset.x, to));
        self.aim(cx);
        cx.notify();
        true
    }

    pub(super) fn drag_moved(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        drag.pointer = pointer;
        self.aim(cx);
        let speed = self.edge_speed();
        if let Some(drag) = &mut self.drag
            && drag.scroll.is_none()
            && speed != 0.
        {
            drag.scroll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if !this.update(cx, Self::scroll_drag).unwrap_or(false) {
                        break;
                    }
                }
            }));
        }
    }

    pub(super) fn drop_rows(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if let Some(over) = drag.over {
            self.store
                .update(cx, |s, cx| s.move_nodes(drag.ids, over.as_deref(), cx));
        }
        cx.notify();
    }
}
