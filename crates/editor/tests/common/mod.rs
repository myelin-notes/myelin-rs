#![allow(dead_code)]

use editor::blocks::page::{
    layout::{Geometry, Laid, ShapeCache, Shaper, layout_gaps},
    markdown::Para,
};
use myelin_core::table::Table;

pub fn layout(paras: Vec<Para>, tables: &[Table], g: &Geometry, shaper: &dyn Shaper, cache: &mut ShapeCache) -> Laid {
    layout_gaps(paras, tables, g, &[], shaper, cache)
}
