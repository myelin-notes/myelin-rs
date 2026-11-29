use gpui::{Hsla, hsla_to_rgba};
use ui::theme::{Fill, Look, States, Surface, TextStyle, Theme, dark, light};

type Rgb = [f32; 3];

fn parts(c: Hsla) -> (Rgb, f32) {
    let c = hsla_to_rgba(c);
    ([c.color.red, c.color.green, c.color.blue], c.alpha)
}

fn over(top: Hsla, under: Rgb) -> Rgb {
    let (t, a) = parts(top);
    [0, 1, 2].map(|i| t[i] * a + under[i] * (1. - a))
}

fn luminance(c: Rgb) -> f32 {
    let lin = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

fn ratio(a: Rgb, b: Rgb) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn needed(t: &TextStyle) -> f32 {
    let large = f32::from(t.size) >= 18. || (f32::from(t.size) >= 14. && t.weight.0 >= 700.);
    if large { 3. } else { 4.5 }
}

fn fills(f: &Fill, backdrop: Rgb) -> Vec<Rgb> {
    match f {
        Fill::None => vec![backdrop],
        Fill::Solid(c) => vec![over(*c, backdrop)],
        Fill::Vertical(a, b) => vec![over(*a, backdrop), over(*b, backdrop)],
    }
}

fn check(theme: &Theme, name: &str, text: &TextStyle, surface: &Surface, bad: &mut Vec<String>) {
    let p = &theme.tokens.palette;
    for (bn, backdrop) in [("page", p.page), ("card", p.card), ("surface", p.surface), ("sidebar", p.sidebar)] {
        let base = parts(backdrop).0;
        for fill in fills(&surface.fill, base) {
            let fg = over(text.color, fill);
            let r = ratio(fg, fill);
            if r < needed(text) {
                bad.push(format!("{} {name} on {bn}: {r:.2}:1, needs {}", theme.name, needed(text)));
            }
        }
    }
}

fn states(theme: &Theme, name: &str, s: &States<Look>, bad: &mut Vec<String>) {
    for (n, l) in [("rest", &s.rest), ("hover", &s.hover), ("active", &s.active), ("focus", &s.focus), ("selected", &s.selected)] {
        check(theme, &format!("{name}.{n}"), &l.text, &l.surface, bad);
    }
}

#[test]
fn text_on_fill_meets_wcag_in_every_theme() {
    let mut bad = Vec::new();
    for theme in [light(), dark()] {
        let r = &theme.recipes;
        for (i, v) in r.button.variants.iter().enumerate() {
            states(&theme, &format!("button[{i}]"), v, &mut bad);
        }
        states(&theme, "toolbar.item", &r.toolbar.item, &mut bad);
        states(&theme, "menu.item", &r.menu.item, &mut bad);
        states(&theme, "menu.destructive", &r.menu.destructive, &mut bad);
        states(&theme, "segmented.item", &r.segmented.item, &mut bad);
        states(&theme, "tabs.item", &r.tabs.item, &mut bad);
        states(&theme, "row.item", &r.row.item, &mut bad);
        states(&theme, "tag", &r.tag, &mut bad);
        for (n, l) in [
            ("app", &r.app),
            ("kbd", &r.kbd),
            ("chip.neutral", &r.chip.neutral),
            ("chip.accent", &r.chip.accent),
            ("chip.destructive", &r.chip.destructive),
            ("chip.success", &r.chip.success),
            ("tooltip", &r.tooltip.look),
        ] {
            check(&theme, n, &l.text, &l.surface, &mut bad);
        }
        let kbd = &r.tooltip.kbd;
        let Fill::Solid(kbd_fill) = &kbd.surface.fill else { panic!("tooltip kbd fill is solid") };
        let under = parts(theme.tokens.palette.tooltip).0;
        let (bg, fg) = (over(*kbd_fill, under), over(kbd.text.color, over(*kbd_fill, under)));
        if ratio(fg, bg) < needed(&kbd.text) {
            bad.push(format!("{} tooltip.kbd: {:.2}:1", theme.name, ratio(fg, bg)));
        }
        check(&theme, "menu.label", &r.menu.label, &r.menu.surface, &mut bad);
        check(&theme, "menu.shortcut", &r.menu.shortcut, &r.menu.surface, &mut bad);
        check(&theme, "dialog.title", &r.dialog.title, &r.dialog.surface, &mut bad);
        check(&theme, "dialog.description", &r.dialog.description, &r.dialog.surface, &mut bad);
        check(&theme, "toast.text", &r.toast.text, &r.toast.surface, &mut bad);
        check(&theme, "toast.action", &r.toast.action, &r.toast.surface, &mut bad);
        for (n, s) in [("rest", &r.field.surface.rest), ("hover", &r.field.surface.hover), ("focus", &r.field.surface.focus)] {
            check(&theme, &format!("field.{n}"), &r.field.text, s, &mut bad);
            check(&theme, &format!("field.placeholder.{n}"), &r.field.text.clone().color(r.field.placeholder), s, &mut bad);
        }
    }
    assert!(bad.is_empty(), "text below WCAG contrast:\n{}", bad.join("\n"));
}
