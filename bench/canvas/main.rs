extern crate self as editor;
mod cross_layer;
mod deep_cuts;
mod history;
#[path = "../../crates/editor/src/ink.rs"]
pub mod ink;
mod memory;
mod ordering;
mod page_heavy;
mod pdf_scale;
mod pen;
// The bench drives only part of it.
#[allow(dead_code)]
#[path = "../../crates/editor/src/pen.rs"]
mod pen_source;
mod placement;
use myelin_core::stroke;
use std::time::Instant;
type Metrics = std::collections::BTreeMap<&'static str, f64>;
type Words = Vec<[u32; 2]>;
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.
}
fn points(i: usize, p: usize, dy: f32) -> Words {
    (0..p)
        .map(|j| {
            stroke::pack(
                [
                    ((i % 50) * 240 + j * 2) as f32 + 0.25,
                    (i / 50 * 40) as f32 + ((j * 7 + i) % 13) as f32 * 0.5 + 0.25 + dy,
                    1.,
                ],
                1,
                j != 0,
            )
        })
        .collect()
}
fn mem(out: &mut Metrics, prefix: &str) {
    let (rss, alloc) = memory::memory();
    let (r, a) = match prefix {
        "base" => ("base_rss", "base_alloc"),
        "loaded" => ("rss", "alloc"),
        "peer" => ("peer_rss", "peer_alloc"),
        "history" => ("history_rss", "history_alloc"),
        "delete" => ("delete_rss", "delete_alloc"),
        "undo" => ("undo_rss", "undo_alloc"),
        "cleared" => ("cleared_rss", "cleared_alloc"),
        "redo" => ("redo_rss", "redo_alloc"),
        _ => panic!("{prefix}"),
    };
    out.insert(r, rss as f64);
    out.insert(a, alloc as f64);
}
mod candidate;
mod rust;
mod workload;
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args[1] == "pen" {
        return pen::run(&args);
    }
    if args[1] == "cross-layer" {
        return cross_layer::run();
    }
    if args[1] == "ink-conversion" {
        return cross_layer::conversion();
    }
    if args[1] == "density" {
        return placement::density(args[2].parse().unwrap(), args[3].parse().unwrap());
    }
    if args[1] == "placement" {
        return placement::run();
    }
    if args[1] == "insertion" {
        return ordering::insertion();
    }
    if args[1] == "ordering" {
        return ordering::run();
    }
    if args[1] == "history" {
        return history::run(&args);
    }
    if args[1] == "leftovers" {
        return history::leftovers(&args);
    }
    if args[1] == "deep-cuts" {
        return deep_cuts::run(&args);
    }
    if args[1] == "page-heavy" {
        return page_heavy::run(&args);
    }
    if args[1] == "pdf-scale" {
        return pdf_scale::run(&args);
    }
    if args[1] == "check" {
        rust::check();
        candidate::check();
        return;
    }
    let model = &args[1];
    let [n, p, f] = std::array::from_fn(|i| args[i + 2].parse::<usize>().unwrap());
    let mut out = Metrics::new();
    mem(&mut out, "base");
    match model.as_str() {
        "R" => rust::run(n, p, f, &mut out),
        "A" | "B" | "C" => candidate::run(model.as_str(), n, p, f, &mut out),
        _ => panic!(),
    }
    let mut json = serde_json::to_value(out).unwrap();
    json["model"] = model.clone().into();
    json["n"] = n.into();
    json["p"] = p.into();
    json["f"] = f.into();
    println!("{json}");
}
