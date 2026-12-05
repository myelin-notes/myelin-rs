use super::*;
use gpui::{ColorExt as _, Hsla, Motion, ease_in_out, ease_out_quint, rgb, rgba};
use std::time::Duration;

fn c(hex: u32) -> Hsla {
    gpui::rgb_to_hsla(rgb(hex))
}

fn ca(hex: u32) -> Hsla {
    gpui::rgb_to_hsla(rgba(hex))
}

fn folder() -> [Hsla; 8] {
    [0xfbbf24, 0xef4444, 0xf97316, 0x22c55e, 0x14b8a6, 0x3b82f6, 0x8b5cf6, 0xec4899].map(c)
}

pub fn light() -> Theme {
    build("Myelin", false, Palette {
        page: c(0xf7f9fb),
        surface: c(0xf2f4f6),
        sidebar: c(0xe0e3e5),
        card: c(0xffffff),
        field: c(0xeef1f4),
        control: c(0xe8ecf0),
        fg: c(0x191c1e),
        fg_soft: c(0x43474a),
        muted: c(0x5b6677),
        border: c(0xe3e7eb),
        border_strong: c(0xd5dae0),
        divider: c(0xeef1f4),
        hover: c(0xf2f4f6),
        primary: c(0x1c2738),
        primary_hi: c(0x2a3a50),
        on_primary: c(0xffffff),
        accent: c(0x6ffbbe),
        on_accent: c(0x005236),
        marker: c(0x1abd84),
        halo: ca(0x6ffbbe73),
        off: c(0xcdd3da),
        destructive: c(0xef4444),
        destructive_soft: c(0xf7e6e4),
        destructive_text: c(0x8a2a2a),
        success: c(0x1f5b3f),
        tag: c(0xd0e1fb),
        tag_text: c(0x54647a),
        scrim: ca(0x191c1e59),
        tooltip: c(0x1c2738),
        on_tooltip: c(0xffffff),
        edge: c(0x0e1520),
        highlight: ca(0xffffff24),
        canvas_grid: ca(0xa4a8ac59),
        selection: c(0x2f3e46),
        folder: folder(),
    })
}

pub fn dark() -> Theme {
    build("Myelin Dark", true, Palette {
        page: c(0x0e1216),
        surface: c(0x191e25),
        sidebar: c(0x121620),
        card: c(0x1e242c),
        field: c(0x191e25),
        control: c(0x232830),
        fg: c(0xe4e7e9),
        fg_soft: c(0xb8bdc2),
        muted: c(0x8b95a3),
        border: ca(0xffffff1f),
        border_strong: ca(0xffffff2e),
        divider: ca(0xffffff14),
        hover: ca(0xffffff12),
        primary: c(0xc8d2e0),
        primary_hi: c(0xe3e8ef),
        on_primary: c(0x11161d),
        accent: c(0x6ffbbe),
        on_accent: c(0x00301f),
        marker: c(0x6ffbbe),
        halo: ca(0x6ffbbe55),
        off: c(0x3a424d),
        destructive: c(0xf87171),
        destructive_soft: c(0x2c1818),
        destructive_text: c(0xf1a3a3),
        success: c(0x6ee7a8),
        tag: c(0x25344a),
        tag_text: c(0x9fb0c4),
        scrim: ca(0x000000a6),
        tooltip: c(0xe4e7e9),
        on_tooltip: c(0x11161d),
        edge: ca(0x00000066),
        highlight: ca(0xffffff80),
        canvas_grid: ca(0xffffff14),
        selection: c(0x9fb0c4),
        folder: folder(),
    })
}

fn build(name: &'static str, dark: bool, p: Palette) -> Theme {
    let ink = if dark { gpui::black() } else { c(0x1c2738) };
    let elevated = vec![Shadow::drop(18., 40., -24., ink.opacity(if dark { 0.7 } else { 0.32 }))];
    let tokens = Tokens {
        fonts: Fonts { ui: "Hanken Grotesk".into(), heading: "Newsreader".into(), mono: "JetBrains Mono".into() },
        text: TypeScale { micro: px(10.), caption: px(11.), small: px(12.), body: px(13.), field: px(14.), large: px(16.), title: px(22.) },
        radius: Radii { xs: px(4.), sm: px(7.), md: px(8.), lg: px(10.), xl: px(12.), xxl: px(16.), full: px(999.) },
        space: Space {
            xs: px(4.), sm: px(8.), md: px(12.), lg: px(16.), xl: px(24.),
            control_xs: px(24.), control_sm: px(28.), control: px(32.), control_lg: px(36.),
            field: px(38.), gap: px(6.), pad: px(14.), row: px(30.), icon: px(16.), icon_sm: px(14.),
        },
        comfortable: Space {
            xs: px(6.), sm: px(10.), md: px(14.), lg: px(18.), xl: px(28.),
            control_xs: px(36.), control_sm: px(40.), control: px(44.), control_lg: px(48.),
            field: px(44.), gap: px(8.), pad: px(16.), row: px(44.), icon: px(18.), icon_sm: px(16.),
        },
        shadows: Shadows {
            elevated: elevated.clone(),
            ambient: vec![Shadow::drop(0., 32., 0., ink.opacity(0.06))],
            thumb: vec![Shadow::drop(1., 2., 0., ink.opacity(0.2))],
        },
        motion: MotionTokens {
            snappy: Motion::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
            smooth: Motion::new(Duration::from_millis(200)).with_easing(ease_in_out),
            slide: px(4.),
        },
        palette: p,
    };
    let recipes = recipes(&tokens, dark, elevated);
    Theme { name, dark, tokens, recipes }
}

fn recipes(t: &Tokens, dark: bool, elevated: Vec<Shadow>) -> Recipes {
    let p = &t.palette;
    let r = &t.radius;
    let lift = |col: Hsla, by: f32| {
        let mut c = col;
        c.color.lightness = (c.color.lightness + by).clamp(0., 1.);
        c
    };
    let solid = |col: Hsla, radius: Pixels| Surface::new(Fill::Solid(col), radius);
    let clear = |radius: Pixels| Surface::new(Fill::None, radius);
    let ui = |size: Pixels, w: FontWeight, col: Hsla| TextStyle::new(FontFamily::Ui, size, w, col);
    let mono = |size: Pixels, w: FontWeight, col: Hsla| TextStyle::new(FontFamily::Mono, size, w, col);
    let hair = Stroke::solid(1., p.border);
    let look = |surface: Surface, text: TextStyle| Look { surface, text };

    let body = ui(t.text.body, FontWeight::NORMAL, p.fg);
    let medium = body.clone().weight(FontWeight::MEDIUM);
    let strong = body.clone().weight(FontWeight::SEMIBOLD);
    let accent_hover = if dark { 0.06 } else { -0.05 };

    let primary_hi = lift(p.primary_hi, if dark { -0.04 } else { 0.05 });
    let primary_lo = lift(p.primary, if dark { -0.04 } else { 0.05 });
    let primary_shadows = vec![
        Shadow::inset(1., p.highlight),
        Shadow::edge(1., p.edge),
        Shadow::drop(6., 14., -8., p.primary.opacity(0.55)),
    ];
    let primary = |hi: Hsla, lo: Hsla, shadows: Vec<Shadow>| {
        look(Surface::new(Fill::Vertical(hi, lo), r.lg).shadows(shadows), strong.clone().color(p.on_primary))
    };
    let mut default_states = States::all(primary(p.primary_hi, p.primary, primary_shadows.clone()));
    default_states.hover = primary(primary_hi, primary_lo, primary_shadows.clone());
    default_states.active = primary(p.primary, p.primary, vec![Shadow::edge(1., p.edge)]);
    default_states.selected = default_states.hover.clone();

    let outline_rest = look(
        solid(p.card, r.lg).border(Stroke::solid(1., p.border_strong)).shadows(vec![Shadow::edge(1., p.border)]),
        medium.clone(),
    );
    let mut outline = States::all(outline_rest.clone());
    outline.hover.surface.fill = Fill::Solid(p.surface);
    outline.active.surface.fill = Fill::Solid(p.control);
    outline.selected.surface.fill = Fill::Solid(p.control);

    let mut secondary = States::all(look(solid(p.control, r.lg), medium.clone()));
    secondary.hover.surface.fill = Fill::Solid(lift(p.control, accent_hover));
    secondary.active.surface.fill = Fill::Solid(lift(p.control, accent_hover * 1.6));
    secondary.selected.surface.fill = secondary.hover.surface.fill.clone();

    let mut ghost = States::all(look(clear(r.lg), medium.clone().color(p.fg_soft)));
    ghost.hover = look(solid(p.hover, r.lg), medium.clone());
    ghost.active = look(solid(p.control, r.lg), medium.clone());
    ghost.selected = ghost.hover.clone();

    let mut destructive = States::all(look(solid(p.destructive_soft, r.lg), strong.clone().color(p.destructive_text)));
    destructive.hover.surface.fill = Fill::Solid(lift(p.destructive_soft, accent_hover));
    destructive.active.surface.fill = Fill::Solid(lift(p.destructive_soft, accent_hover * 1.6));

    let mut linkv = States::all(look(clear(r.lg), medium.clone().color(p.primary)));
    linkv.hover = look(solid(p.accent, r.lg), medium.clone().color(p.on_accent));

    let marker = Marker { kind: MarkerKind::Segment, color: p.marker, long: px(14.), short: px(3.) };

    let mut menu_item = States::all(look(clear(r.md), body.clone()));
    menu_item.hover = look(solid(p.hover, r.md), body.clone());
    menu_item.active = look(solid(p.control, r.md), body.clone());
    menu_item.selected = look(solid(p.hover, r.md), medium.clone());
    let mut menu_destructive = States::all(look(clear(r.md), medium.clone().color(p.destructive_text)));
    menu_destructive.hover = look(solid(p.destructive_soft, r.md), medium.clone().color(p.destructive_text));
    menu_destructive.selected = menu_destructive.hover.clone();
    menu_destructive.active = menu_destructive.hover.clone();

    let mut tool = States::all(look(clear(r.lg), body.clone().color(p.fg_soft)));
    tool.hover = look(solid(p.hover, r.lg), body.clone());
    tool.active = look(solid(p.control, r.lg), body.clone());
    tool.selected = look(solid(p.primary, r.lg), body.clone().color(p.on_primary));

    let mut seg_item = States::all(look(clear(r.sm), ui(t.text.small, FontWeight::MEDIUM, p.fg_soft)));
    seg_item.hover.text.color = p.fg;
    seg_item.selected = look(
        solid(p.card, r.sm).shadows(vec![Shadow::drop(1., 2., 0., p.fg.opacity(0.12))]),
        ui(t.text.small, FontWeight::SEMIBOLD, if dark { p.fg } else { p.primary }),
    );

    let mut tab = States::all(look(clear(r.md), medium.clone().color(p.muted)));
    tab.hover.text.color = p.fg;
    tab.selected = look(clear(r.md), strong.clone());

    let mut row = States::all(look(clear(r.md), body.clone()));
    row.hover = look(solid(p.hover, r.md), body.clone());
    row.active = look(solid(p.control, r.md), body.clone());
    row.selected = look(solid(p.card, r.md), medium.clone());

    let mut tag = States::all(look(solid(p.tag, r.full), ui(t.text.small, FontWeight::MEDIUM, p.tag_text)));
    tag.selected = look(solid(p.primary, r.full), ui(t.text.small, FontWeight::MEDIUM, p.on_primary));
    tag.hover = look(solid(lift(p.tag, accent_hover), r.full), ui(t.text.small, FontWeight::MEDIUM, p.fg_soft));

    let field_rest = solid(p.field, r.lg).border(Stroke::solid(1., gpui::transparent_black()));
    let field_focus = solid(p.card, r.lg)
        .border(Stroke::solid(1., p.primary))
        .shadows(vec![Shadow::ring(3., p.halo)]);
    let mut field = States::all(field_rest.clone());
    field.hover = solid(lift(p.field, accent_hover * 0.4), r.lg).border(Stroke::solid(1., gpui::transparent_black()));
    field.focus = field_focus;
    field.selected = field.focus.clone();

    Recipes {
        app: look(solid(p.page, px(0.)), body.clone()),
        focus: Stroke::solid(3., p.halo),
        button: ButtonRecipe { variants: [default_states, outline, secondary, ghost, destructive, linkv] },
        toolbar: ToolbarRecipe {
            surface: solid(p.card.opacity(0.86), r.xl + px(2.)).border(hair.clone()).shadows(elevated.clone()),
            item: tool,
            marker: Marker { kind: MarkerKind::Underline, color: p.accent, long: px(12.), short: px(3.) },
            item_size: px(36.),
            pad: px(5.),
        },
        menu: MenuRecipe {
            surface: solid(p.card, r.xl).border(hair.clone()).shadows(elevated.clone()),
            pad: px(5.),
            item: menu_item,
            destructive: menu_destructive,
            item_radius: r.md,
            label: TextStyle { upper: true, tracking: px(1.), ..mono(t.text.micro, FontWeight::MEDIUM, p.muted) },
            shortcut: mono(t.text.caption, FontWeight::NORMAL, p.muted),
            marker: marker.clone(),
            min_width: px(180.),
        },
        popover: solid(p.card, r.xl).border(hair.clone()).shadows(elevated.clone()),
        dialog: DialogRecipe {
            surface: solid(p.card, r.xxl).border(hair.clone()).shadows(elevated.clone()),
            title: TextStyle::new(FontFamily::Heading, t.text.title, FontWeight::MEDIUM, p.fg),
            description: ui(t.text.body, FontWeight::NORMAL, p.fg_soft),
            scrim: p.scrim,
            width: px(440.),
        },
        sheet: SheetRecipe {
            surface: solid(p.card, r.xxl).border(hair.clone()).shadows(elevated.clone()),
            handle: p.border_strong,
        },
        tooltip: TooltipRecipe {
            look: look(solid(p.tooltip, r.md), ui(t.text.small, FontWeight::MEDIUM, p.on_tooltip)),
            kbd: look(solid(p.on_tooltip.opacity(0.1), r.xs), mono(t.text.micro, FontWeight::MEDIUM, if dark { p.on_accent } else { p.accent })),
        },
        toast: ToastRecipe {
            surface: solid(p.card, r.xl).border(hair.clone()).shadows(elevated),
            text: body.clone(),
            action: strong.clone().size(t.text.small).color(p.primary),
            marker: Marker { kind: MarkerKind::Segment, color: p.marker, long: px(16.), short: px(3.) },
            error: p.destructive,
            success: p.marker,
            info: p.muted,
        },
        switch: SwitchRecipe {
            thumb: ThumbShape::Capsule,
            track_on: solid(p.primary, r.full),
            track_off: solid(p.off, r.full),
            thumb_on: solid(p.accent, r.full),
            thumb_off: solid(if dark { p.fg } else { p.card }, r.full).shadows(t.shadows.thumb.clone()),
            width: px(40.),
            height: px(22.),
            thumb_w: px(22.),
            thumb_h: px(16.),
            pad: px(3.),
        },
        check: CheckRecipe {
            off: solid(p.field, px(5.)).border(Stroke::solid(1., p.border_strong)),
            on: solid(p.primary, px(5.)).border(Stroke::solid(1., p.primary)),
            mark: p.on_primary,
            size: px(18.),
        },
        segmented: SegmentedRecipe { track: solid(p.control, r.lg), item: seg_item, pad: px(3.) },
        field: FieldRecipe {
            shape: FieldShape::Filled,
            surface: States { rest: field.rest, hover: field.hover, active: field.active, focus: field.focus, disabled: field_rest, selected: field.selected },
            text: ui(t.text.field, FontWeight::NORMAL, p.fg),
            placeholder: p.muted,
            label: ui(t.text.small, FontWeight::MEDIUM, p.fg_soft),
            halo: Stroke::solid(3., p.halo),
            caret: p.fg,
            selection: p.halo,
        },
        slider: SliderRecipe {
            track: solid(if dark { p.off } else { p.control }, r.full),
            fill: p.primary,
            thumb: solid(p.card, r.full).border(Stroke::solid(2., p.primary)).shadows(t.shadows.thumb.clone()),
            thickness: px(4.),
            thumb_size: px(16.),
        },
        kbd: look(
            solid(if dark { gpui::white().opacity(0.06) } else { gpui::black().opacity(0.04) }, r.xs)
                .border(Stroke::solid(1., if dark { gpui::white().opacity(0.12) } else { gpui::black().opacity(0.08) })),
            mono(t.text.micro, FontWeight::MEDIUM, p.fg_soft),
        ),
        chip: {
            let chip = |fill: Hsla, text: Hsla| look(solid(fill, r.full), ui(t.text.small, FontWeight::MEDIUM, text));
            ChipRecipe {
                neutral: chip(p.control, p.fg_soft),
                accent: chip(p.accent, p.on_accent),
                destructive: chip(p.destructive_soft, p.destructive_text),
                success: chip(p.accent.opacity(if dark { 0.15 } else { 0.35 }), p.success),
            }
        },
        tag,
        tabs: TabsRecipe { list: clear(px(0.)), item: tab, marker: Marker { kind: MarkerKind::Underline, color: p.marker, long: px(16.), short: px(2.) } },
        card: solid(p.card, r.xl).border(hair),
        row: RowRecipe { item: row, marker },
        separator: p.divider,
        scroll: ScrollRecipe { thumb: p.muted.opacity(0.4), width: px(6.) },
        link: Stroke::solid(3., p.accent),
        text: {
            let heading = |size: Pixels, w: FontWeight| TextStyle::new(FontFamily::Heading, size, w, p.fg);
            let eyebrow = |size: Pixels, w: FontWeight, track: f32| TextStyle { upper: true, tracking: px(track), ..mono(size, w, p.muted) };
            TextRecipe {
                display: heading(t.text.title * 2., FontWeight::EXTRA_LIGHT),
                display_compact: heading(t.text.title * 1.5, FontWeight::EXTRA_LIGHT),
                page_title: heading(t.text.title * 1.6, FontWeight::NORMAL),
                title: heading(t.text.title, FontWeight::NORMAL),
                heading: heading(t.text.large, FontWeight::NORMAL),
                strong: ui(t.text.large, FontWeight::SEMIBOLD, p.fg),
                eyebrow: eyebrow(t.text.micro, FontWeight::NORMAL, 1.2),
                action: TextStyle { upper: true, tracking: px(1.), ..ui(t.text.small, FontWeight::MEDIUM, p.muted) },
                label: ui(t.text.field, FontWeight::MEDIUM, p.fg),
                lead: ui(t.text.field, FontWeight::NORMAL, p.muted),
                muted: ui(t.text.small, FontWeight::NORMAL, p.muted),
                caption: ui(t.text.caption, FontWeight::MEDIUM, p.fg),
                mono: mono(t.text.field, FontWeight::NORMAL, p.muted),
            }
        },
    }
}
