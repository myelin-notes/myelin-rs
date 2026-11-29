use super::{ClickHandler, Handler, IconButton, Kbd, Size, eid};
use crate::{Icon, Layout, icon, theme::Theme};
use gpui::{
    App, ClickEvent, ColorExt as _, Div, FontWeight, HighlightStyle, Hsla, MouseButton, Pixels, Point, Role, SharedString, StyledText, Window, div,
    prelude::*,
};
use std::{ops::Range, rc::Rc};

/// `text` with the `hits` byte ranges marked as search matches.
pub fn highlighted(text: impl Into<SharedString>, hits: &[Range<usize>], th: &Theme) -> StyledText {
    let text = StyledText::new(text);
    if hits.is_empty() {
        return text;
    }
    let p = &th.tokens.palette;
    let mark = HighlightStyle { background_color: Some(p.accent.opacity(0.3)), color: Some(p.fg), font_weight: Some(FontWeight::MEDIUM), ..Default::default() };
    text.with_highlights(hits.iter().map(|r| (r.clone(), mark)))
}

const MAX_TAGS: usize = 2;

fn tag_chips(tags: &[SharedString], th: &Theme) -> Option<Div> {
    if tags.is_empty() {
        return None;
    }
    let sp = &th.tokens.space;
    let rest = &th.recipes.tag.rest;
    let mut row = div().flex().flex_wrap().items_center().min_w_0().gap(sp.xs);
    for t in tags.iter().take(MAX_TAGS) {
        row = row.child(th.look(div().px(sp.sm).text_size(th.tokens.text.micro), rest).child(format!("#{t}")));
    }
    if tags.len() > MAX_TAGS {
        row = row.child(th.text(div(), &crate::theme::TextStyle::new(crate::theme::Family::Ui, th.tokens.text.micro, FontWeight::NORMAL, th.tokens.palette.muted)).child(format!("+{}", tags.len() - MAX_TAGS)));
    }
    Some(row)
}

pub type ContextHandler = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// Right click opens the menu at the pointer; touch layouts get a trailing button instead, as there is no right click.
fn context(el: gpui::Stateful<Div>, id: &SharedString, on_context: Option<ContextHandler>, cx: &App) -> gpui::Stateful<Div> {
    let Some(f) = on_context else { return el };
    let g = f.clone();
    let el = el.on_mouse_down(MouseButton::Right, move |e, w, cx| g(e.position, w, cx));
    if !Layout::get(cx).touch() {
        return el;
    }
    let more = IconButton::new(format!("{id}.more"), Icon::Ellipsis, "More").size(Size::Sm).on_click(move |e, w, cx| {
        cx.stop_propagation();
        f(e.position(), w, cx)
    });
    el.child(div().absolute().top_0().right_0().child(more))
}

/// One row of the library explorer list: icon, highlighted name, tag chips and an optional content snippet.
#[derive(IntoElement)]
pub struct ExplorerRow {
    id: SharedString,
    label: SharedString,
    icon: Icon,
    icon_color: Option<Hsla>,
    name: SharedString,
    hits: Vec<Range<usize>>,
    snippet: Option<(SharedString, Vec<Range<usize>>)>,
    tags: Vec<SharedString>,
    folder: bool,
    on_context: Option<ContextHandler>,
    on_click: Option<ClickHandler>,
}

impl ExplorerRow {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, icon: Icon, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon,
            icon_color: None,
            name: name.into(),
            hits: Vec::new(),
            snippet: None,
            tags: Vec::new(),
            folder: false,
            on_context: None,
            on_click: None,
        }
    }

    pub fn icon_color(mut self, c: Hsla) -> Self {
        self.icon_color = Some(c);
        self
    }

    pub fn folder(mut self) -> Self {
        self.folder = true;
        self
    }

    pub fn hits(mut self, hits: Vec<Range<usize>>) -> Self {
        self.hits = hits;
        self
    }

    pub fn snippet(mut self, text: impl Into<SharedString>, hits: Vec<Range<usize>>) -> Self {
        self.snippet = Some((text.into(), hits));
        self
    }

    pub fn tags(mut self, tags: Vec<SharedString>) -> Self {
        self.tags = tags;
        self
    }

    pub fn on_context(mut self, f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_context = Some(Rc::new(f));
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ExplorerRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.clone();
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.row.item;
        let hover = r.hover.clone();
        let active = r.active.clone();
        let p = &th.tokens.palette;
        let tint = self.icon_color.unwrap_or(p.muted);
        let name_color = if self.folder { p.fg } else { p.fg_soft };
        let weight = if self.folder { FontWeight::MEDIUM } else { FontWeight::NORMAL };
        let top = self.snippet.is_some();
        let tags = tag_chips(&self.tags, &th);
        let name = div()
            .min_w_0()
            .truncate()
            .text_size(th.tokens.text.field)
            .font_weight(weight)
            .text_color(name_color)
            .child(highlighted(self.name, &self.hits, &th));
        let mut text = div().flex().flex_col().gap(sp.xs / 2.).flex_1().min_w_0().child(
            div().flex().items_center().gap(sp.sm).min_w_0().child(name).when_some(tags, |e, t| e.child(t)),
        );
        if let Some((s, hits)) = self.snippet {
            text = text.child(
                div()
                    .line_clamp(1)
                    .text_size(th.tokens.text.small)
                    .text_color(p.muted)
                    .child(highlighted(s, &hits, &th)),
            );
        }
        let el = div()
            .id(eid(&self.id))
            .role(Role::ListBoxOption)
            .aria_label(self.label)
            .accessibility_id(self.id)
            .relative()
            .flex()
            .gap(sp.md)
            .items_center()
            .when(top, |e| e.items_start())
            .w_full()
            .min_h(sp.row + sp.sm)
            .px(sp.lg)
            .py(if self.folder { sp.sm + sp.xs / 2. } else { sp.sm })
            .rounded(th.tokens.radius.lg)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .hover_style(move |s| Theme::state(s, &hover))
            .active_style(move |s| Theme::state(s, &active))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .child(div().flex_none().when(top, |e| e.mt(sp.xs)).child(icon(self.icon).size(if self.folder { sp.icon } else { sp.icon_sm }).text_color(tint)))
            .child(text);
        context(el, &id, self.on_context, cx)
    }
}

/// What a card shows above its title.
pub enum CardMedia {
    Icon(Icon),
    Folder(Hsla),
}

/// A grid card: media panel over a title, tags and an optional meta line.
#[derive(IntoElement)]
pub struct ItemCard {
    id: SharedString,
    label: SharedString,
    media: CardMedia,
    name: SharedString,
    hits: Vec<Range<usize>>,
    snippet: Option<(SharedString, Vec<Range<usize>>)>,
    meta: Option<SharedString>,
    tags: Vec<SharedString>,
    media_height: Option<gpui::Pixels>,
    featured: bool,
    on_context: Option<ContextHandler>,
    on_click: Option<ClickHandler>,
}

impl ItemCard {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, media: CardMedia, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            media,
            name: name.into(),
            hits: Vec::new(),
            snippet: None,
            meta: None,
            tags: Vec::new(),
            media_height: None,
            featured: false,
            on_context: None,
            on_click: None,
        }
    }

    pub fn hits(mut self, hits: Vec<Range<usize>>) -> Self {
        self.hits = hits;
        self
    }

    pub fn snippet(mut self, text: impl Into<SharedString>, hits: Vec<Range<usize>>) -> Self {
        self.snippet = Some((text.into(), hits));
        self
    }

    /// A mono caption above the title and a fixed-height media panel, as on the recent cards.
    pub fn meta(mut self, meta: impl Into<SharedString>, media_height: gpui::Pixels) -> Self {
        self.meta = Some(meta.into());
        self.media_height = Some(media_height);
        self
    }

    pub fn featured(mut self) -> Self {
        self.featured = true;
        self
    }

    pub fn tags(mut self, tags: Vec<SharedString>) -> Self {
        self.tags = tags;
        self
    }

    pub fn on_context(mut self, f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_context = Some(Rc::new(f));
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ItemCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.clone();
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let ambient = th.tokens.shadows.ambient.clone();
        let hover_fill = p.card;
        let recent = self.meta.is_some();

        let media = div().relative().w_full().flex_none().overflow_hidden().bg(p.surface).flex().items_center().justify_center();
        let media = match self.media_height {
            Some(h) => media.h(h),
            None => media.aspect_ratio(1.6),
        };
        let media = media.child(match self.media {
            CardMedia::Icon(i) => icon(i).size(sp.xl + sp.md).text_color(p.border_strong).into_any_element(),
            CardMedia::Folder(c) => Theme::surface(div().size(sp.xl * 3.).flex().items_center().justify_center(), &th.recipes.card)
                .rounded(th.tokens.radius.xxl)
                .child(icon(Icon::Folder).size(sp.xl * 2.).text_color(c))
                .into_any_element(),
        });

        let title = div()
            .when(recent, |e| e.truncate())
            .when(!recent, |e| e.line_clamp(2))
            .when(recent, |e| e.font_family(th.tokens.fonts.heading.clone()).text_size(th.tokens.text.large + gpui::px(2.)))
            .when(!recent, |e| e.text_size(th.tokens.text.field + gpui::px(1.)))
            .text_color(p.fg)
            .child(highlighted(self.name, &self.hits, &th));
        let mut body = div().flex().flex_col().flex_1().min_w_0().gap(sp.sm).px(sp.lg).pt(sp.md).pb(sp.lg);
        if let Some(m) = self.meta {
            body = body.child(
                div()
                    .text_size(th.tokens.text.micro)
                    .font_family(th.tokens.fonts.mono.clone())
                    .text_color(p.muted)
                    .text_transform(gpui::TextTransform::Uppercase)
                    .child(m),
            );
        }
        body = body.child(title);
        if let Some((s, hits)) = self.snippet {
            body = body.child(div().line_clamp(2).text_size(th.tokens.text.caption).text_color(p.muted).child(highlighted(s, &hits, &th)));
        }
        if let Some(t) = tag_chips(&self.tags, &th) {
            body = body.child(div().mt_auto().child(t));
        }

        let card = Theme::surface(
            div()
                .id(eid(&self.id))
                .role(Role::ListBoxOption)
                .aria_label(self.label)
                .accessibility_id(self.id)
                .relative()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .when(recent, |e| e.h_full().min_h(gpui::px(188.)))
                .cursor_pointer()
                .focusable()
                .tab_stop(true),
            &th.recipes.card,
        )
        .rounded(th.tokens.radius.xxl)
        .when(self.featured, |e| e.bg(p.card))
        .when(!self.featured, |e| e.bg(p.card.opacity(0.75)))
        .hover_style(move |s| s.bg(hover_fill).shadow(ambient.iter().map(|x| x.to_gpui()).collect()))
        .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
        .child(media)
        .child(body);
        context(card, &id, self.on_context, cx)
    }
}

/// A two-line result with an icon tile, as in the command palette.
#[derive(IntoElement)]
pub struct ResultRow {
    id: SharedString,
    title: SharedString,
    description: SharedString,
    icon: Icon,
    shortcut: Option<SharedString>,
    active: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
    on_hover: Option<Handler>,
}

impl ResultRow {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>, description: impl Into<SharedString>, icon: Icon) -> Self {
        Self { id: id.into(), title: title.into(), description: description.into(), icon, shortcut: None, active: false, disabled: false, on_click: None, on_hover: None }
    }

    pub fn shortcut(mut self, s: impl Into<SharedString>) -> Self {
        self.shortcut = Some(s.into());
        self
    }

    pub fn active(mut self, a: bool) -> Self {
        self.active = a;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Called when the pointer moves over a row that is not active.
    pub fn on_hover(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ResultRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let r = &th.recipes.row.item;
        let look = if self.active { &r.hover } else { &r.rest };
        let active = self.active;
        let tile = div()
            .size(sp.control_sm + sp.xs)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(th.tokens.radius.md)
            .bg(p.control)
            .child(icon(self.icon).size(sp.icon).text_color(p.fg_soft));
        let text = div()
            .flex_1()
            .min_w_0()
            .child(div().truncate().text_size(th.tokens.text.field).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(self.title.clone()))
            .child(div().truncate().text_size(th.tokens.text.small).text_color(p.muted).child(self.description));
        let el = div()
            .id(eid(&self.id))
            .role(Role::ListBoxOption)
            .aria_label(self.title)
            .accessibility_id(self.id)
            .aria_selected(active)
            .flex()
            .items_center()
            .gap(sp.md)
            .w_full()
            .px(sp.md)
            .py(sp.sm + sp.xs / 2.)
            .cursor_pointer()
            .when(self.disabled, |e| e.opacity(0.5).cursor_not_allowed());
        let mut el = th.look(el, look);
        el = el.rounded(th.tokens.radius.xl);
        if let Some(f) = self.on_hover.filter(|_| !active && !self.disabled) {
            el = el.on_mouse_move(move |_, w, cx| f(w, cx));
        }
        el.when_some(self.on_click.filter(|_| !self.disabled), |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .child(tile)
            .child(text)
            .when_some(self.shortcut, |e, k| e.child(Kbd::new(k)))
    }
}


/// A full-width card that opens something: icon tile, title, description and an arrow.
#[derive(IntoElement)]
pub struct LinkCard {
    id: SharedString,
    icon: Icon,
    title: SharedString,
    description: SharedString,
    on_click: Option<ClickHandler>,
}

impl LinkCard {
    pub fn new(id: impl Into<SharedString>, icon: Icon, title: impl Into<SharedString>, description: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon, title: title.into(), description: description.into(), on_click: None }
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for LinkCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let hover = p.card;
        Theme::surface(
            div()
                .id(eid(&self.id))
                .role(Role::Button)
                .aria_label(self.title.clone())
                .accessibility_id(self.id)
                .flex()
                .items_center()
                .gap(sp.md)
                .w_full()
                .px(sp.lg)
                .py(sp.md)
                .cursor_pointer()
                .focusable()
                .tab_stop(true),
            &th.recipes.card,
        )
        .rounded(th.tokens.radius.xxl)
        .bg(p.card.opacity(0.75))
        .hover_style(move |s| s.bg(hover))
        .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
        .child(
            div()
                .size(sp.control_lg)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(th.tokens.radius.xl)
                .bg(p.control)
                .child(icon(self.icon).size(sp.icon).text_color(p.muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(th.tokens.text.field).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(self.title))
                .child(div().text_size(th.tokens.text.small).text_color(p.muted).child(self.description)),
        )
        .child(icon(Icon::ArrowUpRight).size(sp.icon).text_color(p.muted))
    }
}
