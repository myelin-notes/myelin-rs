pub struct Item {
    /// Space above, dropped at the top of a page.
    pub gap: f32,
    /// Each line's height; at least one unless `page_break`.
    pub lines: Vec<f32>,
    /// Stays on the page of the block after it.
    pub keep_next: bool,
    pub page_break: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct At {
    pub page: u32,
    /// From the top of the page's content area.
    pub y: f32,
}

pub struct Flow {
    /// Per item, per line.
    pub at: Vec<Vec<At>>,
    pub pages: u32,
    /// Bottom of the content on the last page.
    pub end: f32,
}

// The follower's first line is the smallest piece that must share a page with a keep_next run.
fn run_fits(items: &[Item], i: usize, top: f32, content_h: f32) -> bool {
    let mut bottom = top + items[i].lines.iter().sum::<f32>();
    for next in &items[i + 1..] {
        if next.page_break {
            return true;
        }
        bottom += next.gap;
        if !next.keep_next {
            bottom += next.lines[0];
            break;
        }
        bottom += next.lines.iter().sum::<f32>();
    }
    // A run that cannot share a page with its follower anyway gains nothing from moving.
    bottom <= content_h || bottom - top > content_h
}

/// Flows `items` onto pages of `content_h`; unpaged keeps everything on one tall page.
pub fn paginate(items: &[Item], content_h: f32, paged: bool) -> Flow {
    let (mut page, mut y, mut force) = (0u32, 0.0f32, false);
    let mut at = Vec::with_capacity(items.len());
    for (i, it) in items.iter().enumerate() {
        if it.page_break {
            force |= paged;
            at.push(Vec::new());
            continue;
        }
        let top = if y > 0.0 { y + it.gap } else { 0.0 };
        let moves = paged
            && y > 0.0
            && (force
                || top + it.lines[0] > content_h
                || (it.keep_next && !run_fits(items, i, top, content_h)));
        if moves {
            page += 1;
            y = 0.0;
        } else {
            y = top;
        }
        force = false;
        let mut lines = Vec::with_capacity(it.lines.len());
        for &h in &it.lines {
            if paged && y > 0.0 && y + h > content_h {
                page += 1;
                y = 0.0;
            }
            lines.push(At { page, y });
            if paged && h > content_h {
                let n = (h / content_h).ceil();
                page += n as u32 - 1;
                y = h - (n - 1.0) * content_h;
            } else {
                y += h;
            }
        }
        at.push(lines);
    }
    Flow {
        at,
        pages: page + 1,
        end: y,
    }
}
