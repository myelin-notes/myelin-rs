//! What the independent reader sees, as text a person can check.
use super::raw::{Anchor, Block, Canvas, Id, Ink, Item, Runs, Spot, Table, id_text};
use std::{collections::BTreeMap, fmt::Write};
use yrs::Any;

/// `#1f` for a fixture's made-up UUID.
fn id(v: Id) -> String {
    if v >> 32 == 0x4000_8000_0000 {
        format!("#{:x}", v as u32)
    } else {
        id_text(v)
    }
}

/// Swaps the made-up UUIDs inside a string for their short names.
fn text(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find("00000000-0000-4000-8000-0000") {
        let end = at + 36;
        let Some(short) = rest.get(at + 28..end) else {
            break;
        };
        let _ = write!(out, "{}#{}", &rest[..at], short.trim_start_matches('0'));
        rest = &rest[end..];
    }
    out + rest
}

fn any(v: &Any) -> String {
    match v {
        Any::String(s) => format!("{:?}", text(s)),
        Any::Number(n) => n.as_f64().map_or("invalid".into(), |n| n.to_string()),
        Any::Bool(b) => b.to_string(),
        Any::Buffer(b) => {
            let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
            match hex.strip_prefix("4d59454c494e2d4d4544494101") {
                Some(digest) => format!("media {}..", &digest[..8.min(digest.len())]),
                None => format!("<{hex}>"),
            }
        }
        Any::Array(a) => format!("[{}]", a.iter().map(any).collect::<Vec<_>>().join(", ")),
        Any::Map(m) => fields(&m.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()),
        Any::Null => "null".into(),
        v => format!("{v:?}"),
    }
}

fn fields(f: &BTreeMap<String, Any>) -> String {
    let all: Vec<_> = f
        .iter()
        .map(|(k, v)| format!("{}: {}", text(k), any(v)))
        .collect();
    format!("{{{}}}", all.join(", "))
}

fn runs(r: &Runs) -> String {
    let all: Vec<_> = r
        .iter()
        .map(|(what, marks)| {
            let what = match what {
                Ok(s) => format!("{:?}", text(s)),
                Err(embed) => any(embed),
            };
            if marks.is_empty() {
                what
            } else {
                what + &fields(marks)
            }
        })
        .collect();
    all.join(" ")
}

fn ink(i: &Ink) -> String {
    let mut out = id(i.id);
    for a in &i.aliases {
        let _ = write!(out, " also {}", id(*a));
    }
    let mut last = None;
    for p in &i.points {
        if last != Some((p.palette, p.radius)) {
            let _ = write!(out, " [palette {} radius {}]", p.palette, p.radius);
            last = Some((p.palette, p.radius));
        }
        let join = if p.connected { "-" } else { " " };
        let _ = write!(out, "{join}({}, {})", p.at[0], p.at[1]);
    }
    for (on, name) in [
        (i.dashed, "dashed"),
        (i.locked, "locked"),
        (!i.drawn, "not drawn"),
    ] {
        if on {
            let _ = write!(out, " {name}");
        }
    }
    if let Some(t) = i.thickness {
        let _ = write!(out, " thickness {t}");
    }
    if let Some((h, samples)) = &i.pen {
        let _ = write!(
            out,
            " pen(pipeline {} pressure {} width {} streamline {} zoom {} scale {} map {:?} samples {samples:?})",
            h.pipeline, h.pressure, h.width, h.streamline, h.zoom, h.scale, h.map
        );
    }
    out
}

fn table(out: &mut String, t: &Table) {
    let columns: Vec<_> = t.columns.iter().map(|c| text(c)).collect();
    let style: Vec<_> = t.style.iter().map(fields).collect();
    let _ = writeln!(
        out,
        "        columns {} align {:?} ratios {:?} style {} widths {:?}",
        columns.join(" "),
        t.align,
        t.ratios,
        style.join(" "),
        t.widths
    );
    for (r, row) in t.cells.iter().enumerate() {
        let name = t.rows.get(r).map_or("blank".into(), |v| id(*v));
        let head = if t.head.contains(&r) { " head" } else { "" };
        let _ = writeln!(out, "        row {name}{head}");
        for c in row {
            let _ = write!(out, "          span {:?}", c.span);
            if !c.runs.is_empty() {
                let _ = write!(out, " {}", runs(&c.runs));
            }
            if let Some(h) = c.header {
                let _ = write!(out, " header {h}");
            }
            if let Some(s) = &c.spacing {
                let _ = write!(out, " spacing {s}");
            }
            if let Some(k) = &c.kind {
                let _ = write!(out, " kind {}", any(k));
            }
            out.push('\n');
        }
    }
}

fn held(out: &mut String, spot: &Option<Spot>) {
    if let Some((cell, at, drop)) = spot {
        let _ = writeln!(
            out,
            "      at byte {at} of cell {cell:?}, line {drop} below"
        );
    }
}

fn block(out: &mut String, b: &Block) {
    let _ = write!(out, "  {} {} at {:?}", b.kind, id(b.id), b.rect);
    if b.locked {
        out.push_str(" locked");
    }
    if (b.translation, b.scale, b.rotation) != ([0.; 2], [1.; 2], 0.) {
        let _ = write!(
            out,
            " moved {:?} scaled {:?} turned {}",
            b.translation, b.scale, b.rotation
        );
    }
    let _ = writeln!(out, "{}", others(&b.fields));
    if !b.text.is_empty() {
        let _ = writeln!(out, "    text {}", runs(&b.text));
    }
    for n in &b.nodes {
        let _ = write!(
            out,
            "    {} {} level {}{}",
            n.kind,
            id(n.id),
            n.level,
            others(&n.fields)
        );
        for (what, said) in [("", &n.runs), ("caption ", &n.caption)] {
            if !said.is_empty() {
                let _ = write!(out, " {what}{}", runs(said));
            }
        }
        out.push('\n');
        if let Some(t) = &n.table {
            table(out, t);
        }
    }
    for (page, source, size) in &b.pages {
        let _ = writeln!(
            out,
            "    page {} source {source:?} size {size:?}",
            id(*page)
        );
    }
    if !b.page_text.is_empty() {
        let _ = writeln!(out, "    page text {}", fields(&b.page_text));
    }
    for (key, time, said) in &b.captions {
        let _ = writeln!(out, "    caption {} {time:?} {said:?}", id(*key));
    }
    match &b.anchor {
        Some(Anchor::Text {
            frame,
            node,
            spot,
            gap,
            before,
            shared,
            at,
            world,
        }) => {
            let _ = writeln!(
                out,
                "    hangs in {} before node {node:?} gap {gap:?} before {before} shared {:?} at {at:?} world {world:?}",
                id(*frame),
                shared.map(id)
            );
            held(out, spot);
        }
        Some(Anchor::Pdf {
            frame,
            page,
            at,
            reference,
            world,
        }) => {
            let reference = match reference {
                [x, y] if x == y => x.to_string(),
                both => format!("{both:?}"),
            };
            let _ = writeln!(
                out,
                "    hangs on {} page {} at {at:?} reference {reference} world {world:?}",
                id(*frame),
                id(*page)
            );
        }
        None => {}
    }
    for i in &b.ink {
        let _ = writeln!(
            out,
            "    ink {} | before node {} gap {:?} before {} order {} shared {:?}",
            ink(&i.ink),
            i.node,
            i.gap,
            i.before,
            i.order,
            i.shared.map(id)
        );
        held(out, &i.spot);
    }
}

/// The fields that the rest of a line does not already show.
fn others(f: &BTreeMap<String, Any>) -> String {
    let shown = [
        "kind",
        "x",
        "y",
        "w",
        "h",
        "locked",
        "level",
        "placement",
        "anchorTarget",
    ];
    let left: BTreeMap<_, _> = f
        .iter()
        .filter(|(k, _)| !shown.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if left.is_empty() {
        String::new()
    } else {
        format!(" {}", fields(&left))
    }
}

pub fn describe(c: &Canvas) -> String {
    let mut out = String::new();
    for l in &c.layers {
        let _ = writeln!(
            out,
            "layer {} visible {} locked {}",
            id(l.id),
            l.visible,
            l.locked
        );
        for item in &l.items {
            match item {
                Item::Block(b) => block(&mut out, b),
                Item::Stroke(s) => _ = writeln!(out, "  stroke {}", ink(s)),
                Item::Attached(a) => _ = writeln!(out, "  attached {}", id(*a)),
            }
        }
    }
    for (frame, i) in &c.pdf_ink {
        let _ = writeln!(out, "on PDF {} {}", id(*frame), ink(i));
    }
    for (layer, i) in &c.fallback {
        let _ = writeln!(out, "fallback in {} {}", id(*layer), ink(i));
    }
    let _ = writeln!(out, "style {}", fields(&c.style));
    let _ = writeln!(out, "palette {:?}", c.palette);
    out
}
