use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    io::Write,
    ops::Range,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Instant,
};

use editor::pen::{Pen, StrokeBuilder};
use hayro::{
    RenderCache, RenderSettings,
    hayro_interpret::{InterpreterSettings, util::TransformExt},
    hayro_syntax::Pdf,
    kurbo::Affine,
    render_into,
    vello_cpu::{
        self, Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit,
        color::palette::css::WHITE,
    },
};
use myelin_core::{
    camera::{Camera, Rect},
    doc::{Document, ElementHandle, LayerId},
    stroke::{P3, simplify},
    synth,
};
use ratex_layout::{LayoutOptions, layout as layout_box, to_display_list, validate_layout};
use ratex_parser::parser::parse;
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{color::Color, display_item::DisplayList, math_style::MathStyle};

#[path = "../src/ink.rs"]
#[allow(dead_code)]
mod ink;
#[path = "../src/blocks/pdf/parse.rs"]
mod parse;

use ink::{Ink, live_records, lod_level, visible_ranges};

static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            PEAK.fetch_max(CUR.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        CUR.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            CUR.fetch_sub(l.size(), Relaxed);
            PEAK.fetch_max(CUR.fetch_add(new, Relaxed) + new, Relaxed);
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

// Fixture shared with the TS benchmark so both sides ingest identical strokes.
// Format (LE): u32 count; per stroke: u8 color, f32 size, u32 n, n × (f32 x, f32 y, f32 pressure).
fn dump(path: &str, n: u32) {
    let mut out = Vec::new();
    out.extend_from_slice(&n.to_le_bytes());
    synth::generate(0, n, |pts, color| {
        let max_r = pts.iter().map(|p| p[2]).fold(0.0f32, f32::max).max(1e-3);
        out.push(color);
        out.extend_from_slice(&(max_r * 2.0).to_le_bytes());
        out.extend_from_slice(&(pts.len() as u32).to_le_bytes());
        for p in pts.iter() {
            for v in [p[0], p[1], p[2] / max_r] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    });
    std::fs::File::create(path)
        .and_then(|mut f| f.write_all(&out))
        .expect("write fixture");
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

struct Raw {
    color: u8,
    pts: Vec<P3>,
}

fn read_fixture(path: &str) -> Vec<Raw> {
    let b = std::fs::read(path).expect("read fixture");
    let mut at = 0;
    let u32_ = |at: &mut usize| {
        *at += 4;
        u32::from_le_bytes(b[*at - 4..*at].try_into().unwrap())
    };
    let count = u32_(&mut at);
    (0..count)
        .map(|_| {
            let color = b[at];
            at += 1;
            let size = f32::from_bits(u32_(&mut at));
            let n = u32_(&mut at);
            let pts = (0..n)
                .map(|_| {
                    let [x, y, p] = std::array::from_fn(|_| f32::from_bits(u32_(&mut at)));
                    [x, y, p * size / 2.0]
                })
                .collect();
            Raw { color, pts }
        })
        .collect()
}

fn emit(bench: &str, n: usize, ms: f64, unit: &str, extra: &str) {
    println!("{{\"bench\":\"{bench}\",\"n\":{n},\"ms\":{ms:.7},\"unit\":\"{unit}\"{extra}}}");
}

fn quantile(v: &mut [f64], q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn sample(reps: usize, mut f: impl FnMut(usize)) -> Vec<f64> {
    (0..reps)
        .map(|i| {
            let t = Instant::now();
            f(i);
            ms(t)
        })
        .collect()
}

fn median(v: &mut [f64]) -> f64 {
    quantile(v, 0.5)
}

fn build_ink(doc: &Document) -> Ink {
    let mut ink = Ink::default();
    for l in doc.layers() {
        let strokes = doc.strokes(l.id, 0);
        let entries: Vec<_> = strokes.iter().map(|s| Some(s.as_slice())).collect();
        ink.extend(&entries);
    }
    ink
}

fn ingest(raw: &[Raw]) -> (Document, LayerId, usize) {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let mut pts = Vec::new();
    let mut stored = 0;
    for r in raw {
        pts.clear();
        pts.extend_from_slice(&r.pts);
        let l0 = simplify(&mut pts, r.color);
        stored += l0.len();
        doc.add_stroke(layer, &l0);
    }
    (doc, layer, stored)
}

fn wave(n: usize) -> Vec<P3> {
    (0..n)
        .map(|i| [i as f32 * 1.5, 30.0 * (i as f32 * 0.05).sin(), 1.5])
        .collect()
}

fn content(doc: &Document) -> ([f32; 2], [f32; 2]) {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for l in doc.layers() {
        for s in l.stroke_bounds().iter().filter(|s| s[0].is_finite()) {
            b = [
                b[0].min(s[0]),
                b[1].min(s[1]),
                b[2].max(s[2]),
                b[3].max(s[3]),
            ];
        }
    }
    ([b[0], b[1]], [b[2], b[3]])
}

fn handle(layer: LayerId, doc: &Document, rng: &mut Rng) -> ElementHandle {
    ElementHandle::Stroke {
        layer,
        index: rng.below(doc.layers()[0].strokes() as usize) as u32,
    }
}

fn bench_size(raw: &[Raw]) {
    let n = raw.len();
    let t = Instant::now();
    let (doc, layer, stored) = ingest(raw);
    emit(
        "ingest",
        n,
        ms(t),
        "total ms",
        &format!(",\"stored_points\":{stored}"),
    );
    let t = Instant::now();
    let bytes = black_box(doc.encode());
    emit(
        "encode",
        n,
        ms(t),
        "total ms",
        &format!(",\"bytes\":{}", bytes.len()),
    );
    drop(doc);

    let before = CUR.load(Relaxed);
    PEAK.store(before, Relaxed);
    let t = Instant::now();
    let doc = Document::load(&bytes).expect("load");
    let load_doc = ms(t);
    let t = Instant::now();
    let mut ink = build_ink(&doc);
    let build_ink_ms = ms(t);
    let (heap, peak) = (CUR.load(Relaxed) - before, PEAK.load(Relaxed) - before);
    emit(
        "load",
        n,
        load_doc + build_ink_ms,
        "total ms",
        &format!(
            ",\"load_doc_ms\":{load_doc:.3},\"build_ink_ms\":{build_ink_ms:.3},\"heap_bytes\":{heap},\"peak_bytes\":{peak}"
        ),
    );

    let mut rng = Rng(0x9E3779B97F4A7C15);
    let (min, max) = content(&doc);
    let mut hits = 0;
    let mut v = sample(10_000, |_| {
        let p = [
            min[0] + rng.unit() * (max[0] - min[0]),
            min[1] + rng.unit() * (max[1] - min[1]),
        ];
        hits += black_box(doc.hit(p, 4.0, true, |_| true)).is_some() as usize;
    });
    emit(
        "hit",
        n,
        median(&mut v),
        "median ms/op",
        &format!(
            ",\"p95_ms\":{:.7},\"hit_rate\":{:.4}",
            quantile(&mut v, 0.95),
            hits as f64 / 10_000.0
        ),
    );

    let mut frame = Vec::<Range<u32>>::new();
    for zoom in [1.0f32, 0.25, 0.1] {
        let mut cam = Camera::default();
        cam.zoom = zoom;
        let view = [1920.0 / zoom, 1080.0 / zoom];
        let k = lod_level(zoom);
        let mut pts = 0u64;
        let mut v = sample(1000, |i| {
            let t = i as f32 / 999.0;
            cam.offset = [
                -(min[0] + t * (max[0] - min[0] - view[0]).max(0.0)),
                -(min[1] + t * (max[1] - min[1] - view[1]).max(0.0)),
            ];
            let Rect { min: lo, max: hi } = cam.visible(Rect::sized([1920.0, 1080.0]));
            visible_ranges(&ink.chunks, k, lo, hi, &mut frame);
            pts += frame.iter().map(|r| (r.end - r.start) as u64).sum::<u64>();
        });
        emit(
            "cull",
            n,
            median(&mut v),
            "median ms/frame",
            &format!(
                ",\"zoom\":{zoom},\"lod\":{k},\"avg_visible_points\":{:.0}",
                pts as f64 / 1000.0
            ),
        );
    }

    let mut doc = Document::load(&bytes).expect("load");
    let moved = |doc: &mut Document, rng: &mut Rng, f: fn([f32; 4]) -> [f32; 4]| {
        sample(1000, |_| {
            let h = handle(layer, doc, rng);
            let Some(b) = doc.bounds(&h) else { return };
            black_box(doc.set_rect(&h, f(b)));
        })
    };
    emit(
        "move",
        n,
        median(&mut moved(&mut doc, &mut rng, |b| {
            [b[0] + 10.0, b[1] + 5.0, b[2], b[3]]
        })),
        "median ms/op",
        "",
    );
    emit(
        "resize",
        n,
        median(&mut moved(&mut doc, &mut rng, |b| {
            [b[0], b[1], b[2] * 1.1, b[3] * 1.1]
        })),
        "median ms/op",
        "",
    );

    let mut doc = Document::load(&bytes).expect("load");
    let layer = doc.layers()[0].id;
    let mut v = sample(1000, |_| {
        let idx = rng.below(doc.layers()[0].strokes() as usize);
        doc.remove_stroke(layer, idx as u32);
        ink.remove(idx);
    });
    emit("delete", n, median(&mut v), "median ms/op", "");

    let mut a = Document::load(&bytes).expect("load");
    let mut b = Document::load(&bytes).expect("load");
    let layer = b.layers()[0].id;
    let (mut enc, mut apply, mut rebuild) = (Vec::new(), Vec::new(), Vec::new());
    let mut v = sample(20, |_| {
        let l0 = simplify(&mut wave(200), 0);
        b.add_stroke(layer, &l0);
        let t = Instant::now();
        let update = b.encode();
        enc.push(ms(t));
        let t = Instant::now();
        a.apply_snapshot(&update).expect("apply");
        apply.push(ms(t));
        let t = Instant::now();
        black_box(build_ink(&a));
        rebuild.push(ms(t));
    });
    let extra = format!(
        ",\"update\":\"full\",\"encode_ms\":{:.3},\"apply_ms\":{:.3},\"rebuild_ms\":{:.3}",
        median(&mut enc),
        median(&mut apply),
        median(&mut rebuild)
    );
    emit("remote_append", n, median(&mut v), "median ms/op", &extra);
}

fn live_stroke(n: usize) {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let pressure = |i: usize| 0.7 + 0.2 * (i as f32 * 0.1).sin();
    let mut builder = StrokeBuilder::new(Pen::default(), pressure(0));
    let (mut samples, mut frames, mut buf) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..2000 {
        let world = [i as f32 * 1.5, 40.0 * (i as f32 * 0.03).sin()];
        let t = Instant::now();
        builder.point(world, pressure(i), 1.0, false);
        samples.push(ms(t));
        if i % 4 == 3 {
            let t = Instant::now();
            live_records(builder.points(), 0, None, &mut buf);
            frames.push(ms(t));
            black_box(&buf);
        }
    }
    let t = Instant::now();
    let (l0, _) = builder.finish().unwrap();
    doc.add_stroke(layer, &l0);
    let commit = ms(t);
    emit(
        "live_sample",
        n,
        median(&mut samples),
        "median ms/sample",
        "",
    );
    let last = frames.len() - 50;
    emit(
        "live_frame",
        n,
        median(&mut frames.clone()),
        "median ms/frame",
        &format!(",\"last50_ms\":{:.7}", median(&mut frames[last..])),
    );
    emit(
        "live_commit",
        n,
        commit,
        "total ms",
        &format!(",\"stored_points\":{}", l0.len()),
    );
}

const FORMULAS: [&str; 10] = [
    "x^2+y^2=z^2",
    "\\frac{a}{b}",
    "\\int_0^1 x^2\\,dx",
    "\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}",
    "e^{i\\pi}+1=0",
    "\\sqrt{\\frac{a^2+b^2}{c}}",
    "\\begin{pmatrix}a&b\\\\c&d\\end{pmatrix}",
    "\\lim_{x\\to 0}\\frac{\\sin x}{x}=1",
    "\\nabla\\cdot\\mathbf{E}=\\frac{\\rho}{\\varepsilon_0}",
    "f(x)=\\begin{cases}1 & x>0\\\\0 & x\\le 0\\end{cases}",
];

const EM: f32 = 16.0;

fn layout(src: &str) -> Option<DisplayList> {
    catch_unwind(AssertUnwindSafe(|| {
        let ast = parse(src).ok()?;
        let opts = LayoutOptions::default()
            .with_style(MathStyle::Display)
            .with_color(Color::WHITE);
        let lbox = layout_box(&ast, &opts);
        validate_layout(&lbox).ok()?;
        Some(to_display_list(&lbox))
    }))
    .ok()?
}

fn rasterize(list: &DisplayList, bucket: i32) -> Option<Vec<u8>> {
    let s = 2f32.powi(bucket);
    let w = ((list.width as f32 * EM * s).ceil() as u32).max(1);
    let h = (((list.height + list.depth) as f32 * EM * s).ceil() as u32).max(1);
    let opts = SvgOptions {
        font_size: f64::from(EM),
        padding: 0.0,
        embed_glyphs: true,
        ..Default::default()
    };
    let svg = catch_unwind(AssertUnwindSafe(|| render_to_svg(list, &opts))).ok()?;
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    let t = resvg::tiny_skia::Transform::from_scale(
        w as f32 / tree.size().width(),
        h as f32 / tree.size().height(),
    );
    resvg::render(&tree, t, &mut pixmap.as_mut());
    Some(pixmap.take())
}

fn latex() {
    let (mut lay, mut ras, mut errors) = (0.0, 0.0, Vec::new());
    let mut ok = 0;
    for (i, src) in FORMULAS.iter().enumerate() {
        let Some(list) = layout(src) else {
            errors.push(i);
            continue;
        };
        ok += 1;
        lay += median(&mut sample(200, |_| drop(black_box(layout(src)))));
        ras += median(&mut sample(200, |_| drop(black_box(rasterize(&list, 1)))));
    }
    let extra = format!(",\"formulas\":{ok},\"errors\":{errors:?}");
    emit(
        "latex_layout",
        0,
        lay / ok as f64,
        "mean over formulas of median ms/op",
        &extra,
    );
    emit(
        "latex_raster",
        0,
        ras / ok as f64,
        "mean over formulas of median ms/op",
        &extra,
    );
}

fn render(pdf: &Pdf, page: usize, density: f32, px: [u32; 2]) -> Option<Vec<u8>> {
    let (w, h) = (u16::try_from(px[0]).ok()?, u16::try_from(px[1]).ok()?);
    catch_unwind(AssertUnwindSafe(|| {
        let page = pdf.pages().get(page)?;
        let cache = RenderCache::new();
        let mut ctx = RenderContext::new_with(
            w,
            h,
            vello_cpu::RenderSettings {
                num_threads: 0,
                ..Default::default()
            },
        );
        let mut pixmap = Pixmap::new(w, h);
        let transform =
            Affine::scale(f64::from(density)) * page.initial_transform(true).to_kurbo();
        render_into(
            page,
            &cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &mut ctx,
            transform,
        );
        ctx.flush();
        ctx.render_with(
            &mut pixmap,
            &mut Resources::default(),
            RasterizerSettings {
                target_init: TargetInit::Clear(WHITE),
                ..Default::default()
            },
        );
        Some(pixmap.data_as_u8_slice().to_vec())
    }))
    .ok()
    .flatten()
}

fn pdf(dir: &str) {
    for name in ["slides", "doc"] {
        let bytes: Arc<[u8]> = std::fs::read(format!("{dir}/{name}.pdf"))
            .expect("read pdf")
            .into();
        let mut sizes = Vec::new();
        let mut open = sample(20, |_| {
            sizes = black_box(parse::page_sizes(&bytes)).expect("pdf")
        });
        let pages = format!(",\"pages\":{}", sizes.len());
        emit(
            &format!("pdf_open_{name}"),
            0,
            median(&mut open),
            "median ms/op",
            &pages,
        );
        let doc = Pdf::new(Arc::new(bytes)).expect("pdf");
        let per_page: Vec<f64> = sizes
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let px = [(s[0] * 2.0).ceil() as u32, (s[1] * 2.0).ceil() as u32];
                median(&mut sample(10, |_| {
                    drop(black_box(render(&doc, i, 2.0, px)))
                }))
            })
            .collect();
        let mean = per_page.iter().sum::<f64>() / per_page.len() as f64;
        let extra =
            format!("{pages},\"mean_page_ms\":{mean:.3},\"per_page_ms\":{per_page:.2?}");
        emit(
            &format!("pdf_raster_{name}"),
            0,
            per_page[0],
            "page 0 median ms/op",
            &extra,
        );
    }
}

fn run(fixture: &str, pdf_dir: &str, sizes: &[usize]) {
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    println!(
        "{{\"bench\":\"meta\",\"impl\":\"rust\",\"threads\":{threads},\"commit\":\"{commit}\"}}"
    );
    let all = read_fixture(fixture);
    for &n in sizes {
        bench_size(&all[..n.min(all.len())]);
        live_stroke(n);
    }
    latex();
    pdf(pdf_dir);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.as_slice() {
        [_, cmd, path, n] if cmd == "dump" => dump(path, n.parse().expect("count")),
        [_, cmd, fixture, dir, rest @ ..] if cmd == "run" => {
            let sizes: Vec<usize> = match rest {
                [s] => s.split(',').map(|v| v.parse().expect("size")).collect(),
                _ => vec![10_000, 50_000, 100_000],
            };
            run(fixture, dir, &sizes);
        }
        _ => eprintln!("usage: dump <path> <count> | run <fixture> <pdf_dir> [sizes]"),
    }
}
