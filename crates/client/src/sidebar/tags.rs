//! The tags under the tree, which filter it.

use super::*;

/// Tauri's key for the height.
pub const TAGS_HEIGHT: &str = "sidebar-tags-height";
pub const MIN_HEIGHT: f32 = 80.;
pub const MAX_HEIGHT: f32 = 400.;
const DEFAULT_HEIGHT: f32 = 180.;
const TAG_ROW: f32 = 26.;
const PAGE_TAGS_MAX: f32 = 300.;

struct TagRow {
    tag: SharedString,
    label: SharedString,
    count: u32,
    depth: u16,
    children: bool,
}

struct Adding {
    /// The tag the new one goes under, empty for a root tag.
    parent: String,
    input: Entity<EditableTextState>,
    _blur: Subscription,
}

pub(super) struct Tags {
    list: Vec<TagEntry>,
    /// `list` without what is under a collapsed tag.
    rows: Vec<TagRow>,
    /// The tags the tree is filtered to.
    pub(super) active: Vec<String>,
    collapsed: HashSet<String>,
    open: bool,
    height: f32,
    /// Pointer and height when a resize drag began.
    grab: Option<(f32, f32)>,
    adding: Option<Adding>,
    scroll: UniformListScrollHandle,
}

struct Resize;

fn stored_height(cx: &App) -> f32 {
    cx.try_global::<Prefs>()
        .and_then(|p| p.get::<f32>(TAGS_HEIGHT))
        .map_or(DEFAULT_HEIGHT, |h| h.clamp(MIN_HEIGHT, MAX_HEIGHT))
}

impl Tags {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            list: Vec::new(),
            rows: Vec::new(),
            active: Vec::new(),
            collapsed: HashSet::new(),
            open: false,
            height: stored_height(cx),
            grab: None,
            adding: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn flatten(&mut self) {
        self.rows.clear();
        let mut hidden_below = u16::MAX;
        for (i, entry) in self.list.iter().enumerate() {
            if entry.depth > hidden_below {
                continue;
            }
            hidden_below = u16::MAX;
            let children = self.list.get(i + 1).is_some_and(|n| n.depth > entry.depth);
            if children && self.collapsed.contains(&entry.tag) {
                hidden_below = entry.depth;
            }
            self.rows.push(TagRow {
                tag: entry.tag.clone().into(),
                label: entry.label().to_owned().into(),
                count: entry.count,
                depth: entry.depth,
                children,
            });
        }
    }

    /// Where the new tag's field goes among the rows.
    fn adding_at(&self) -> Option<usize> {
        let parent = &self.adding.as_ref()?.parent;
        let under = self.rows.iter().position(|r| *r.tag == *parent);
        Some(under.map_or(0, |at| at + 1))
    }
}

fn tag_button(
    id: String,
    label: SharedString,
    glyph: &'static str,
    color: gpui::Hsla,
    th: &Theme,
    cx: &App,
) -> gpui::Stateful<Div> {
    let id = SharedString::from(id);
    ui::focusable(ui::named(div(), Role::Button, id.clone(), label), th)
        .track_focus(&ui::focus_handle(&id.into(), cx))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover_style({
            let hover = th.tokens.palette.hover;
            move |s| s.bg(hover)
        })
        .child(icon(glyph, px(12.), color))
}

impl Sidebar {
    /// The tags the tree is filtered to.
    pub fn active_tags(&self) -> &[String] {
        &self.tags.active
    }

    pub fn tags_height(&self) -> f32 {
        self.tags.height
    }

    /// Recounts the tags, dropping filters for any that no longer exist.
    pub(super) fn refresh_tags(&mut self, cx: &App) {
        let store = self.store.read(cx);
        let Some(library) = store.library() else {
            self.tags.list.clear();
            self.tags.rows.clear();
            return;
        };
        self.tags.list = library.tag_list(store.tag_registry());
        let list = &self.tags.list;
        self.tags
            .active
            .retain(|a| list.iter().any(|t| t.tag == *a));
        self.tags.flatten();
    }

    /// Call when the active tags changed.
    pub(super) fn filter_changed(&mut self, cx: &mut Context<Self>) {
        self.collapsed_results.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.rebuild(cx);
    }

    pub fn toggle_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        match self.tags.active.iter().position(|t| t == tag) {
            Some(at) => {
                self.tags.active.remove(at);
            }
            None => self.tags.active.push(tag.to_owned()),
        }
        self.filter_changed(cx);
    }

    fn toggle_tag_children(&mut self, tag: &str, cx: &mut Context<Self>) {
        if !self.tags.collapsed.remove(tag) {
            self.tags.collapsed.insert(tag.to_owned());
        }
        self.tags.flatten();
        cx.notify();
    }

    fn start_add_tag(&mut self, parent: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.end_add_tag(true, cx);
        self.tags.open = true;
        if self.tags.collapsed.remove(parent) {
            self.tags.flatten();
        }
        let input = cx.new(|cx| EditableTextState::new(StringStorage::from(""), cx));
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
        let blur = cx.on_blur(&handle, window, |this, _, cx| this.end_add_tag(true, cx));
        self.tags.adding = Some(Adding {
            parent: parent.to_owned(),
            input,
            _blur: blur,
        });
        if let Some(at) = self.tags.adding_at() {
            self.tags.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        // On the page the panel is at the end, where the keyboard would cover it.
        self.page.reveal_tags();
        cx.notify();
    }

    pub(super) fn adding_tag(&self) -> bool {
        self.tags.adding.is_some()
    }

    pub(super) fn end_add_tag(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(adding) = self.tags.adding.take() else {
            return;
        };
        let typed = normalize_tag(adding.input.read(cx).as_str());
        if commit && !typed.is_empty() {
            let tag = normalize_tag(&format!("{}/{typed}", adding.parent));
            self.store
                .update(cx, |s, cx| s.add_registry_tags(vec![tag], cx));
        }
        cx.notify();
    }

    fn delete_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let count = self
            .tags
            .list
            .iter()
            .find(|t| t.tag == tag)
            .map(|t| t.count);
        match count {
            Some(0) => self.store.update(cx, |s, cx| s.delete_tag(tag, cx)),
            Some(count) => self
                .dialogs
                .update(cx, |d, cx| d.confirm_tag_delete(tag.to_owned(), count, cx)),
            None => {}
        }
    }

    fn resize_tags(&mut self, height: f32, cx: &mut Context<Self>) {
        self.tags.height = height.clamp(MIN_HEIGHT, MAX_HEIGHT);
        cx.notify();
    }

    fn store_tags_height(&mut self, cx: &mut Context<Self>) {
        if cx.has_global::<Prefs>() && stored_height(cx) != self.tags.height {
            cx.global_mut::<Prefs>().set(TAGS_HEIGHT, self.tags.height);
        }
    }

    fn tags_handle(&self, th: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let id = "sidebar-tags-resize";
        let handle = ui::focus_handle(&id.into(), cx);
        let focused = handle.is_focused(window) && window.last_input_was_keyboard();
        let line = th.tokens.palette.signal_ink;
        let height = self.tags.height;
        let me = cx.entity();
        let release = cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
            if this.tags.grab.take().is_some() {
                this.store_tags_height(cx);
                cx.notify();
            }
        });
        let release_out = cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
            if this.tags.grab.take().is_some() {
                this.store_tags_height(cx);
                cx.notify();
            }
        });
        ui::named(div(), Role::Splitter, id, ui::t!(cx, sidebar.resizeTags))
            .aria_numeric_value(f64::from(height))
            .aria_min_numeric_value(f64::from(MIN_HEIGHT))
            .aria_max_numeric_value(f64::from(MAX_HEIGHT))
            .track_focus(&handle)
            .tab_index(0)
            .group(id)
            .flex_none()
            .h(px(6.))
            .w_full()
            .cursor_row_resize()
            .child(
                div()
                    .w_full()
                    .h(px(1.))
                    .bg(if self.tags.grab.is_some() || focused {
                        line
                    } else {
                        th.tokens.palette.border
                    })
                    .group_hover_style(id, move |s| s.bg(line)),
            )
            .on_a11y_action(AccessibleAction::SetValue, move |data, _, cx| {
                if let Some(ActionData::NumericValue(v)) = data {
                    me.update(cx, |this, cx| {
                        this.resize_tags(*v as f32, cx);
                        this.store_tags_height(cx);
                    });
                }
            })
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let by = match e.keystroke.key.as_str() {
                    "up" => KEY_STEP,
                    "down" => -KEY_STEP,
                    _ => return,
                };
                cx.stop_propagation();
                this.resize_tags(this.tags.height + by, cx);
                this.store_tags_height(cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    this.tags.grab = Some((e.position.y.as_f32(), this.tags.height));
                    cx.notify();
                }),
            )
            .on_drag(Resize, |_, _, _, cx| cx.new(|_| Empty))
            // Dragging up grows the panel.
            .on_drag_move::<Resize>(cx.listener(
                |this, e: &gpui::DragMoveEvent<Resize>, _, cx| {
                    if let Some((from, start)) = this.tags.grab {
                        this.resize_tags(start + from - e.event.position.y.as_f32(), cx);
                    }
                },
            ))
            .on_mouse_up(MouseButton::Left, release)
            .on_mouse_up_out(MouseButton::Left, release_out)
            .into_any_element()
    }

    pub(super) fn tags_panel(
        &self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &th.tokens.palette;
        // The page's panel has no fold or resize: it is as tall as its tags, up to a limit.
        let paged = self.page.shown;
        let open = paged || self.tags.open;
        let title = ui::t!(cx, sidebar.tags);
        let toggle = ui::focusable(
            ui::named(div(), Role::Button, "sidebar-tags-toggle", title.clone()),
            th,
        )
        .track_focus(&ui::focus_handle(&"sidebar-tags-toggle".into(), cx))
        .aria_expanded(open)
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(GAP))
        .h(px(30.))
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover_style({
            let hover = p.hover;
            move |s| s.bg(hover)
        })
        .child(icon(
            if open {
                icons::DOWN
            } else {
                icons::CHEVRON_RIGHT
            },
            px(CHEVRON),
            p.muted,
        ))
        .child(icon(icons::HASH, px(13.), p.muted))
        .child(
            th.text(div(), &th.recipes.text.eyebrow)
                .child(SharedString::from(title.to_uppercase())),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.end_add_tag(true, cx);
            this.tags.open = !this.tags.open;
            cx.notify();
        }));
        let toggle = if paged {
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap(px(GAP))
                .h(px(30.))
                .px(px(8.))
                .child(icon(icons::HASH, px(13.), p.muted))
                .child(
                    th.text(div(), &th.recipes.text.eyebrow)
                        .child(SharedString::from(title.to_uppercase())),
                )
                .into_any_element()
        } else {
            toggle.into_any_element()
        };
        let clear = (!self.tags.active.is_empty()).then(|| {
            header_button(
                "sidebar-tags-clear",
                ui::t!(cx, common.clear),
                icons::CLOSE,
                th,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.tags.active.clear();
                this.filter_changed(cx);
            }))
        });
        let add = header_button(
            "sidebar-tags-add",
            ui::t!(cx, library.semanticTags.addTag),
            icons::PLUS,
            th,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.start_add_tag("", window, cx)));
        let bar = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .py(px(4.))
            .child(toggle)
            .children(clear)
            .child(
                div()
                    .px(px(2.))
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(self.tags.list.len().to_string()),
            )
            .child(add);
        let top = (open && !paged).then(|| self.tags_handle(th, window, cx));
        let list = open.then(|| self.tag_body(th, window, cx));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .when(!open && !paged, |d| d.border_t_1().border_color(p.border))
            .children(top)
            .child(bar)
            .children(list)
    }

    fn tag_body(&self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let label = ui::t!(cx, sidebar.tags);
        let height = match self.page.shown {
            false => Some(self.tags.height),
            true if self.tags.list.is_empty() && self.tags.adding.is_none() => None,
            true => {
                let len = self.tags.rows.len() + usize::from(self.tags.adding.is_some());
                Some((len as f32 * TAG_ROW + 6.).min(PAGE_TAGS_MAX))
            }
        };
        let body = div()
            .when_some(height, |d, h| d.h(px(h)))
            .flex()
            .flex_col()
            .px(px(5.))
            .pb(px(6.));
        if self.tags.list.is_empty() && self.tags.adding.is_none() {
            let add = ui::button_with_icon(
                "sidebar-tags-empty-add",
                ui::t!(cx, library.semanticTags.addTag),
                Some(icons::PLUS),
                false,
                th,
            )
            .on_click(cx.listener(|this, _, window, cx| this.start_add_tag("", window, cx)));
            return body
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_center()
                .child(icon(icons::HASH, px(18.), p.muted))
                .child(
                    div()
                        .text_color(p.fg_soft)
                        .child(ui::t!(cx, library.semanticTags.empty)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(ui::t!(cx, library.semanticTags.emptyHint)),
                )
                .child(add);
        }
        let len = self.tags.rows.len() + usize::from(self.tags.adding.is_some());
        let handle = self.tags.scroll.0.borrow().base_handle.clone();
        let bar = ui::scrollbar::scrollbar(
            "sidebar-tags-scrollbar",
            label.clone(),
            &handle,
            th,
            window,
            cx,
        );
        let rows = uniform_list("sidebar-tags-rows", len, cx.processor(Self::tag_rows))
            .track_scroll(&self.tags.scroll)
            .size_full();
        body.relative()
            .child(
                ui::named(div(), Role::List, "sidebar-tags-list", label)
                    .size_full()
                    .child(rows),
            )
            .children(bar)
    }

    fn tag_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let th = Theme::get(cx);
        let adding_at = self.tags.adding_at();
        range
            .filter_map(|at| {
                if adding_at == Some(at) {
                    return Some(self.tag_field(&th, cx));
                }
                let row = at - usize::from(adding_at.is_some_and(|a| at > a));
                Some(self.tag_row(self.tags.rows.get(row)?, &th, cx))
            })
            .collect()
    }

    fn tag_field(&self, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let p = &th.tokens.palette;
        let Some(adding) = &self.tags.adding else {
            return div().into_any_element();
        };
        let leaf = adding.parent.rsplit('/').next().unwrap_or_default();
        let (depth, prefix) = if adding.parent.is_empty() {
            (0, "#".to_owned())
        } else {
            let parent = self.tags.rows.iter().find(|r| *r.tag == *adding.parent);
            (parent.map_or(0, |r| r.depth + 1), format!("#{leaf}/"))
        };
        ui::named(
            div(),
            Role::TextInput,
            "sidebar-tag-input",
            ui::t!(cx, library.semanticTags.addTag),
        )
        .flex()
        .items_center()
        .gap(px(2.))
        .h(px(TAG_ROW))
        .pl(px(PADDING + f32::from(depth) * INDENT + CHEVRON + GAP))
        .pr(px(8.))
        .text_size(px(11.5))
        .child(div().flex_none().text_color(p.muted).child(prefix))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .border_b_1()
                .border_color(p.signal_ink)
                .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                    cx.stop_propagation();
                    this.end_add_tag(true, cx);
                    ui::focus(&"sidebar-tags-add".into(), window, cx);
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    this.end_add_tag(false, cx);
                    ui::focus(&"sidebar-tags-add".into(), window, cx);
                }))
                .child(
                    text_input("sidebar-tag-input-text")
                        .state(adding.input.downgrade())
                        .placeholder(ui::t!(cx, library.semanticTags.placeholder))
                        .placeholder_color(p.muted)
                        .caret_color(th.recipes.field.caret)
                        .selection_color(th.recipes.field.selection)
                        .whitespace_nowrap()
                        .w_full(),
                ),
        )
        .into_any_element()
    }

    fn tag_row(&self, row: &TagRow, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let p = &th.tokens.palette;
        let tag = row.tag.clone();
        let active = self.tags.active.iter().any(|t| *t == *tag);
        let expander = if row.children {
            let collapsed = self.tags.collapsed.contains(&*tag);
            let name = tag.clone();
            tag_button(
                format!("sidebar-tag-toggle-{tag}"),
                ui::t!(cx, library.semanticTags.toggleChildren, tag = tag),
                if collapsed {
                    icons::CHEVRON_RIGHT
                } else {
                    icons::DOWN
                },
                p.muted,
                th,
                cx,
            )
            .aria_expanded(!collapsed)
            .size(px(CHEVRON))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_tag_children(&name, cx)))
            .into_any_element()
        } else {
            div().flex_none().w(px(CHEVRON)).into_any_element()
        };
        let chip_id = SharedString::from(format!("sidebar-tag-{tag}"));
        let name = tag.clone();
        let (bg, fg) = match active {
            true => (p.deep, p.on_deep),
            false => (p.tag, p.tag_text),
        };
        let chip = ui::focusable(
            ui::named(
                div(),
                Role::Button,
                chip_id.clone(),
                SharedString::from(format!("#{tag} {}", row.count)),
            ),
            th,
        )
        .track_focus(&ui::focus_handle(&chip_id.into(), cx))
        .aria_selected(active)
        .flex()
        .items_center()
        .gap(px(5.))
        .min_w_0()
        .h(px(22.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(SharedString::from(format!("#{}", row.label))),
        )
        .child(
            div()
                .flex_none()
                .font_family(th.tokens.fonts.mono.clone())
                .text_size(px(11.))
                .child(row.count.to_string()),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_tag(&name, cx)));
        let (under, gone) = (tag.clone(), tag.clone());
        let add = tag_button(
            format!("sidebar-tag-child-{tag}"),
            ui::t!(cx, library.semanticTags.addChild, tag = tag),
            icons::PLUS,
            p.muted,
            th,
            cx,
        )
        .on_click(
            cx.listener(move |this, _, window, cx| this.start_add_tag(&under, window, cx)),
        );
        let delete = tag_button(
            format!("sidebar-tag-delete-{tag}"),
            ui::t!(cx, library.semanticTags.deleteTag, tag = tag),
            icons::CLOSE,
            p.muted,
            th,
            cx,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            // The row goes, so focus moves off it; a confirmation takes it from there.
            ui::focus(&"sidebar-tags-toggle".into(), window, cx);
            this.delete_tag(&gone, cx)
        }));
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .w_full()
            .h(px(TAG_ROW))
            .pl(px(PADDING + f32::from(row.depth) * INDENT))
            .child(expander)
            .child(chip)
            .child(div().flex_1())
            .child(add)
            .child(delete)
            .into_any_element()
    }
}
