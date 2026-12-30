use super::*;
use gpui::{ColorExt as _, Hsla, Motion, rgb, rgba};
use std::time::Duration;

// Close to the artifact's cubic-bezier(.16,1,.3,1).
fn ease_out_expo(t: f32) -> f32 {
    if t >= 1. {
        1.
    } else {
        1. - 2f32.powf(-10. * t)
    }
}

fn c(hex: u32) -> Hsla {
    gpui::rgb_to_hsla(rgb(hex))
}

fn ca(hex: u32) -> Hsla {
    gpui::rgb_to_hsla(rgba(hex))
}

fn folder() -> [Hsla; 8] {
    [
        0xfbbf24, 0xef4444, 0xf97316, 0x22c55e, 0x14b8a6, 0x3b82f6, 0x8b5cf6, 0xec4899,
    ]
    .map(c)
}

pub fn light() -> Theme {
    build(
        "Myelin",
        false,
        Palette {
            page: c(0xf7f9fb),
            surface: c(0xf2f4f6),
            sidebar: c(0xe3e6e9),
            card: c(0xffffff),
            field: c(0xffffff),
            control: c(0xf2f4f6),
            fg: c(0x191c1e),
            fg_soft: c(0x43474a),
            muted: c(0x5b6677),
            border: ca(0x1c273817),
            border_strong: ca(0x1c27382b),
            divider: ca(0x1c273817),
            hover: ca(0x191c1e0d),
            primary: c(0x1c2738),
            primary_hi: c(0x2a3a50),
            on_primary: c(0xffffff),
            accent: c(0x6ffbbe),
            on_accent: c(0x00704a),
            marker: c(0x00704a),
            halo: ca(0x6ffbbe52),
            off: c(0x7d8797),
            destructive: c(0xb42318),
            destructive_soft: c(0xf7e6e4),
            destructive_text: c(0xb42318),
            success: c(0x1f5b3f),
            tag: c(0xd0e1fb),
            tag_text: c(0x46566d),
            scrim: ca(0x11161d52),
            tooltip: c(0x191c1e),
            on_tooltip: c(0xf7f9fb),
            control_edge: c(0x7d8797),
            signal_ink: c(0x00704a),
            deep: c(0x1c2738),
            on_deep: c(0xffffff),
            press: ca(0x191c1e17),
            canvas_grid: ca(0x1c273833),
            selection: c(0x00704a),
            folder: folder(),
        },
    )
}

pub fn dark() -> Theme {
    build(
        "Myelin Dark",
        true,
        Palette {
            page: c(0x0e1216),
            surface: c(0x191e25),
            sidebar: c(0x121620),
            card: c(0x1e242c),
            field: c(0x1e242c),
            control: c(0x191e25),
            fg: c(0xe4e7e9),
            fg_soft: c(0xb8bdc2),
            muted: c(0x8f99a7),
            border: ca(0xffffff12),
            border_strong: ca(0xffffff24),
            divider: ca(0xffffff12),
            hover: ca(0xffffff0f),
            primary: c(0xe3e8ef),
            primary_hi: c(0xc8d2e0),
            on_primary: c(0x11161d),
            accent: c(0x6ffbbe),
            on_accent: c(0x00301f),
            marker: c(0x6ffbbe),
            halo: ca(0x6ffbbe29),
            off: c(0x6b7684),
            destructive: c(0xf1a3a3),
            destructive_soft: c(0x2c1818),
            destructive_text: c(0xf1a3a3),
            success: c(0x6ee7a8),
            tag: c(0x25344a),
            tag_text: c(0xa9b9cc),
            scrim: ca(0x0000008c),
            tooltip: c(0xe4e7e9),
            on_tooltip: c(0x0e1216),
            control_edge: c(0x6b7684),
            signal_ink: c(0x6ffbbe),
            deep: c(0x34465e),
            on_deep: c(0xffffff),
            press: ca(0xffffff1a),
            canvas_grid: ca(0xffffff21),
            selection: c(0x6ffbbe),
            folder: folder(),
        },
    )
}

fn build(name: &'static str, dark: bool, p: Palette) -> Theme {
    let ink = if dark { gpui::black() } else { c(0x1c2738) };
    let edge = if dark { gpui::black() } else { c(0x191c1e) };
    let elevated = vec![
        Shadow::drop(28., 56., -28., ink.opacity(if dark { 0.85 } else { 0.38 })),
        Shadow::drop(2., 8., -2., edge.opacity(if dark { 0.5 } else { 0.08 })),
    ];
    let card = vec![
        Shadow::drop(1., 2., 0., edge.opacity(if dark { 0.4 } else { 0.06 })),
        Shadow::drop(8., 18., -12., edge.opacity(if dark { 0.7 } else { 0.22 })),
    ];
    let tokens = Tokens {
        fonts: Fonts {
            ui: "Hanken Grotesk".into(),
            heading: "Newsreader".into(),
            mono: "JetBrains Mono".into(),
        },
        text: TypeScale {
            micro: px(10.),
            caption: px(11.),
            small: px(12.),
            body: px(13.),
            field: px(14.),
            large: px(16.),
            title: px(22.),
        },
        radius: Radii {
            xs: px(4.),
            sm: px(7.),
            md: px(8.),
            lg: px(10.),
            xl: px(12.),
            xxl: px(16.),
            full: px(999.),
        },
        space: Space {
            xs: px(4.),
            sm: px(8.),
            md: px(12.),
            lg: px(16.),
            xl: px(24.),
            control_xs: px(24.),
            control_sm: px(28.),
            control: px(32.),
            control_lg: px(36.),
            field: px(38.),
            gap: px(6.),
            pad: px(14.),
            row: px(30.),
            icon: px(16.),
            icon_sm: px(14.),
        },
        comfortable: Space {
            xs: px(6.),
            sm: px(10.),
            md: px(14.),
            lg: px(18.),
            xl: px(28.),
            control_xs: px(36.),
            control_sm: px(40.),
            control: px(44.),
            control_lg: px(48.),
            field: px(44.),
            gap: px(8.),
            pad: px(16.),
            row: px(44.),
            icon: px(18.),
            icon_sm: px(16.),
        },
        shadows: Shadows {
            elevated: elevated.clone(),
            ambient: vec![Shadow::drop(0., 32., 0., ink.opacity(0.06))],
            card,
            thumb: vec![Shadow::drop(1., 2., 0., ink.opacity(0.2))],
        },
        motion: {
            let ms = |n: u64| Motion::new(Duration::from_millis(n)).with_easing(ease_out_expo);
            MotionTokens {
                snappy: ms(150),
                smooth: ms(150),
                pop: ms(180),
                panel: ms(240),
                rise: ms(280),
                knob: ms(250),
                fade: ms(400),
            }
        },
        palette: p,
    };
    let recipes = recipes(&tokens, dark, elevated);
    Theme {
        name,
        dark,
        tokens,
        recipes,
    }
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
    let ui =
        |size: Pixels, w: FontWeight, col: Hsla| TextStyle::new(FontFamily::Ui, size, w, col);
    let mono =
        |size: Pixels, w: FontWeight, col: Hsla| TextStyle::new(FontFamily::Mono, size, w, col);
    let look = |surface: Surface, text: TextStyle| Look { surface, text };

    let body = ui(t.text.body, FontWeight::NORMAL, p.fg);
    let medium = body.clone().weight(FontWeight::MEDIUM);
    let strong = body.clone().weight(FontWeight::SEMIBOLD);
    let accent_hover = if dark { 0.06 } else { -0.05 };

    let flat = |fill: Hsla| look(solid(fill, r.md), strong.clone().color(p.on_primary));
    let mut default_states = States::all(flat(p.primary));
    default_states.hover = flat(p.primary_hi);
    default_states.active = flat(p.primary_hi);
    default_states.selected = default_states.hover.clone();

    let outline_rest = look(
        clear(r.md).border(Stroke::solid(1., p.border_strong)),
        medium.clone().color(p.fg_soft),
    );
    let mut outline = States::all(outline_rest.clone());
    outline.hover = look(
        solid(p.hover, r.md).border(Stroke::solid(1., p.border_strong)),
        medium.clone(),
    );
    outline.active = look(
        solid(p.press, r.md).border(Stroke::solid(1., p.border_strong)),
        medium.clone(),
    );
    outline.selected = outline.hover.clone();

    let mut secondary = States::all(look(solid(p.control, r.md), medium.clone()));
    secondary.hover.surface.fill = Fill::Solid(lift(p.control, accent_hover));
    secondary.active.surface.fill = Fill::Solid(lift(p.control, accent_hover * 1.6));
    secondary.selected.surface.fill = secondary.hover.surface.fill.clone();

    let mut ghost = States::all(look(clear(r.md), medium.clone().color(p.fg_soft)));
    ghost.hover = look(solid(p.hover, r.md), medium.clone());
    ghost.active = look(solid(p.press, r.md), medium.clone());
    ghost.selected = ghost.hover.clone();

    let mut destructive = States::all(look(
        solid(p.destructive, r.md),
        strong.clone().color(p.card),
    ));
    destructive.hover.surface.fill = Fill::Solid(lift(p.destructive, accent_hover));
    destructive.active.surface.fill = Fill::Solid(lift(p.destructive, accent_hover * 1.6));

    let mut linkv = States::all(look(clear(r.md), medium.clone().color(p.primary)));
    linkv.hover = look(solid(p.accent, r.md), medium.clone().color(p.on_accent));

    let marker = Marker {
        kind: MarkerKind::Segment,
        color: p.marker,
        long: px(14.),
        short: px(3.),
    };

    let mut menu_item = States::all(look(clear(r.sm), body.clone().color(p.fg_soft)));
    menu_item.hover = look(solid(p.hover, r.sm), body.clone());
    menu_item.active = look(solid(p.press, r.sm), body.clone());
    menu_item.selected = look(solid(p.hover, r.sm), medium.clone());
    let mut menu_destructive =
        States::all(look(clear(r.sm), medium.clone().color(p.destructive_text)));
    menu_destructive.hover = look(
        solid(p.destructive_soft, r.sm),
        medium.clone().color(p.destructive_text),
    );
    menu_destructive.selected = menu_destructive.hover.clone();
    menu_destructive.active = menu_destructive.hover.clone();

    let mut tool = States::all(look(clear(r.lg), body.clone().color(p.fg_soft)));
    tool.hover = look(solid(p.hover, r.lg), body.clone());
    tool.active = look(solid(p.press, r.lg), body.clone());
    tool.selected = look(solid(p.deep, r.lg), body.clone().color(p.on_deep));

    let mut seg_item = States::all(look(
        clear(r.sm),
        ui(t.text.small, FontWeight::MEDIUM, p.muted),
    ));
    seg_item.hover.text.color = p.fg;
    seg_item.selected = look(
        solid(p.card, r.sm).shadows(t.shadows.card.clone()),
        ui(t.text.small, FontWeight::MEDIUM, p.fg),
    );

    let mut tab = States::all(look(clear(r.md), medium.clone().color(p.muted)));
    tab.hover.text.color = p.fg;
    tab.selected = look(clear(r.md), strong.clone());

    let mut row = States::all(look(clear(r.md), body.clone()));
    row.hover = look(solid(p.hover, r.md), body.clone());
    row.active = look(solid(p.press, r.md), body.clone());
    row.selected = look(
        solid(p.card, r.md).shadows(t.shadows.card.clone()),
        medium.clone(),
    );

    let mut tag = States::all(look(
        solid(p.tag, r.full),
        ui(t.text.small, FontWeight::MEDIUM, p.tag_text),
    ));
    tag.selected = look(
        solid(p.deep, r.full),
        ui(t.text.small, FontWeight::MEDIUM, p.on_deep),
    );
    tag.hover = look(
        solid(lift(p.tag, accent_hover), r.full),
        ui(t.text.small, FontWeight::MEDIUM, p.fg_soft),
    );

    let field_rest = solid(p.field, r.lg).border(Stroke::solid(1., p.control_edge));
    let field_focus = solid(p.card, r.lg)
        .border(Stroke::solid(1., p.signal_ink))
        .shadows(vec![Shadow::ring(3., p.halo)]);
    let mut field = States::all(field_rest.clone());
    field.hover = field_rest.clone();
    field.focus = field_focus;
    field.selected = field.focus.clone();

    Recipes {
        app: look(solid(p.page, px(0.)), body.clone()),
        focus: Stroke::solid(2., p.signal_ink),
        selected: Stroke::solid(2., p.primary),
        button: ButtonRecipe {
            variants: [
                default_states,
                outline,
                secondary,
                ghost,
                destructive,
                linkv,
            ],
        },
        toolbar: ToolbarRecipe {
            surface: solid(p.card, r.xl).shadows(elevated.clone()),
            item: tool,
            item_size: px(38.),
            pad: px(4.),
        },
        menu: MenuRecipe {
            surface: solid(p.card, r.xl).shadows(elevated.clone()),
            pad: px(6.),
            item: menu_item,
            destructive: menu_destructive,
            item_radius: r.md,
            label: TextStyle {
                upper: true,
                tracking: px(1.1),
                ..ui(t.text.caption, FontWeight::SEMIBOLD, p.muted)
            },
            shortcut: mono(t.text.caption, FontWeight::NORMAL, p.muted),
            marker: marker.clone(),
            min_width: px(200.),
        },
        popover: solid(p.card, r.xl).shadows(elevated.clone()),
        dialog: DialogRecipe {
            surface: solid(p.card, r.xxl).shadows(elevated.clone()),
            title: TextStyle::new(FontFamily::Heading, t.text.title, FontWeight::MEDIUM, p.fg),
            description: ui(t.text.body, FontWeight::NORMAL, p.fg_soft),
            scrim: p.scrim,
            width: px(440.),
        },
        sheet: SheetRecipe {
            surface: solid(p.card, r.xxl).shadows(elevated.clone()),
            handle: p.border_strong,
        },
        tooltip: TooltipRecipe {
            look: look(
                solid(p.tooltip, r.md),
                ui(t.text.small, FontWeight::MEDIUM, p.on_tooltip),
            ),
            kbd: look(
                solid(p.on_tooltip.opacity(0.14), r.xs),
                mono(t.text.micro, FontWeight::MEDIUM, p.on_tooltip),
            ),
        },
        toast: ToastRecipe {
            surface: solid(p.card, r.xl).shadows(elevated),
            text: body.clone(),
            error: p.destructive,
            success: p.signal_ink,
        },
        switch: SwitchRecipe {
            thumb: ThumbShape::Circle,
            track_on: solid(p.deep, r.full),
            track_off: solid(p.off, r.full),
            thumb_on: solid(p.accent, r.full),
            thumb_off: solid(p.card, r.full).shadows(t.shadows.thumb.clone()),
            width: px(36.),
            height: px(20.),
            thumb_w: px(14.),
            thumb_h: px(14.),
            pad: px(3.),
        },
        check: CheckRecipe {
            off: solid(p.card, px(4.)).border(Stroke::solid(1.5, p.control_edge)),
            on: solid(p.deep, px(4.)).border(Stroke::solid(1.5, p.deep)),
            mark: p.on_deep,
            size: px(16.),
        },
        segmented: SegmentedRecipe {
            track: solid(p.control, px(9.)),
            item: seg_item,
            pad: px(3.),
        },
        field: FieldRecipe {
            shape: FieldShape::Filled,
            surface: States {
                rest: field.rest,
                hover: field.hover,
                active: field.active,
                focus: field.focus,
                disabled: field_rest,
                selected: field.selected,
            },
            text: ui(t.text.field, FontWeight::NORMAL, p.fg),
            placeholder: p.muted,
            label: ui(t.text.small, FontWeight::MEDIUM, p.fg_soft),
            halo: Stroke::solid(3., p.halo),
            caret: p.fg,
            selection: p.halo,
        },
        slider: SliderRecipe {
            track: solid(p.border_strong, r.full),
            fill: p.deep,
            thumb: solid(p.deep, r.full)
                .border(Stroke::solid(2., p.card))
                .shadows(vec![Shadow::ring(1., p.border_strong)]),
            thickness: px(4.),
            thumb_size: px(16.),
        },
        kbd: look(
            solid(p.hover, px(5.)).border(Stroke::solid(1., p.border_strong)),
            mono(t.text.micro, FontWeight::MEDIUM, p.fg_soft),
        ),
        chip: {
            let chip = |fill: Hsla, text: Hsla| {
                look(
                    solid(fill, r.full),
                    ui(t.text.small, FontWeight::MEDIUM, text),
                )
            };
            ChipRecipe {
                neutral: chip(p.control, p.fg_soft),
                accent: chip(p.accent, p.on_accent),
                destructive: chip(p.destructive_soft, p.destructive_text),
                success: chip(p.accent.opacity(if dark { 0.15 } else { 0.35 }), p.success),
            }
        },
        tag,
        tabs: TabsRecipe {
            list: clear(px(0.)),
            item: tab,
            marker: Marker {
                kind: MarkerKind::Underline,
                color: p.marker,
                long: px(16.),
                short: px(2.),
            },
        },
        card: solid(p.card, r.xl).shadows(t.shadows.card.clone()),
        row: RowRecipe { item: row, marker },
        separator: p.divider,
        scroll: ScrollRecipe {
            thumb: p.muted.opacity(0.4),
            width: px(6.),
        },
        link: Stroke::solid(3., p.accent),
        text: {
            let heading = |size: Pixels, w: FontWeight| {
                TextStyle::new(FontFamily::Heading, size, w, p.fg)
            };
            let eyebrow = |size: Pixels, w: FontWeight, track: f32| TextStyle {
                upper: true,
                tracking: px(track),
                ..ui(size, w, p.muted)
            };
            TextRecipe {
                display: heading(t.text.title * 2., FontWeight::EXTRA_LIGHT),
                display_compact: heading(t.text.title * 1.5, FontWeight::EXTRA_LIGHT),
                page_title: heading(t.text.title * 1.6, FontWeight::NORMAL),
                title: heading(t.text.title, FontWeight::NORMAL),
                heading: heading(t.text.large, FontWeight::NORMAL),
                strong: ui(t.text.large, FontWeight::SEMIBOLD, p.fg),
                eyebrow: eyebrow(t.text.caption, FontWeight::SEMIBOLD, 1.1),
                action: TextStyle {
                    upper: true,
                    tracking: px(1.),
                    ..ui(t.text.small, FontWeight::MEDIUM, p.muted)
                },
                label: ui(t.text.field, FontWeight::MEDIUM, p.fg),
                lead: ui(t.text.field, FontWeight::NORMAL, p.muted),
                muted: ui(t.text.small, FontWeight::NORMAL, p.muted),
                caption: ui(t.text.caption, FontWeight::MEDIUM, p.fg),
                mono: mono(t.text.field, FontWeight::NORMAL, p.muted),
            }
        },
    }
}
