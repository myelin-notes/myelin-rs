//! The gpui-free half of split panes: the tree of splits and where it puts each pane.

/// The least either side of a split can be given.
pub const MIN: f32 = 0.15;
const DIVIDER: f32 = 1.;
/// How far in from an edge a dropped tab still splits, as a part of the pane's shorter side.
const EDGE: f32 = 0.38;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaneId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SplitId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side.
    Row,
    /// Stacked.
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Rect {
    pub fn contains(&self, p: [f32; 2]) -> bool {
        (0..2).all(|i| p[i] >= self.min[i] && p[i] < self.max[i])
    }

    pub fn size(&self) -> [f32; 2] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1]]
    }
}

/// What releasing a tab over a pane does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drop {
    Center,
    /// Splits the pane, the new one before or after it.
    Edge {
        axis: Axis,
        before: bool,
    },
}

/// The nearest edge if the point is close to one, else the centre.
pub fn drop_at(rect: Rect, at: [f32; 2]) -> Drop {
    let [w, h] = rect.size();
    let edges = [
        (at[0] - rect.min[0], Axis::Row, true),
        (rect.max[0] - at[0], Axis::Row, false),
        (at[1] - rect.min[1], Axis::Column, true),
        (rect.max[1] - at[1], Axis::Column, false),
    ];
    let (distance, axis, before) = edges
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .expect("four edges");
    if distance > w.min(h) * EDGE {
        Drop::Center
    } else {
        Drop::Edge { axis, before }
    }
}

enum Node {
    Leaf(PaneId),
    Split {
        id: SplitId,
        axis: Axis,
        /// The first child's part of the split.
        at: f32,
        children: Box<[Node; 2]>,
    },
}

#[derive(Debug)]
pub struct Divider {
    pub split: SplitId,
    pub axis: Axis,
    pub at: f32,
    pub line: Rect,
    /// What the split divides.
    pub area: Rect,
}

#[derive(Debug, Default)]
pub struct Frame {
    pub panes: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
}

pub struct Panes {
    root: Node,
    next: u64,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            root: Node::Leaf(PaneId(0)),
            next: 1,
        }
    }
}

impl Panes {
    pub fn ids(&self) -> Vec<PaneId> {
        fn walk(node: &Node, out: &mut Vec<PaneId>) {
            match node {
                Node::Leaf(id) => out.push(*id),
                Node::Split { children, .. } => children.iter().for_each(|c| walk(c, out)),
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// Halves `pane`, and returns the new one beside it.
    pub fn split(&mut self, pane: PaneId, axis: Axis, before: bool) -> Option<PaneId> {
        let (new, id) = (PaneId(self.next), SplitId(self.next + 1));
        let node = leaf(&mut self.root, pane)?;
        let children = if before { [new, pane] } else { [pane, new] };
        *node = Node::Split {
            id,
            axis,
            at: 0.5,
            children: Box::new(children.map(Node::Leaf)),
        };
        self.next += 2;
        Some(new)
    }

    /// Its sibling takes the split's place. The last pane stays.
    pub fn remove(&mut self, pane: PaneId) -> bool {
        fn walk(node: &mut Node, pane: PaneId) -> bool {
            let Node::Split { children, .. } = node else {
                return false;
            };
            let gone = |c: &Node| matches!(c, Node::Leaf(id) if *id == pane);
            if let Some(i) = children.iter().position(gone) {
                *node = std::mem::replace(&mut children[1 - i], Node::Leaf(pane));
                return true;
            }
            children.iter_mut().any(|c| walk(c, pane))
        }
        walk(&mut self.root, pane)
    }

    pub fn resize(&mut self, split: SplitId, to: f32) -> bool {
        fn walk(node: &mut Node, split: SplitId, to: f32) -> bool {
            let Node::Split {
                id, at, children, ..
            } = node
            else {
                return false;
            };
            if *id == split {
                return std::mem::replace(at, to) != to;
            }
            children.iter_mut().any(|c| walk(c, split, to))
        }
        to.is_finite() && walk(&mut self.root, split, to.clamp(MIN, 1. - MIN))
    }

    /// Divides `rect` among the panes, with edges on device pixels.
    pub fn frame(&self, rect: Rect, scale: f32) -> Frame {
        fn walk(node: &Node, rect: Rect, snap: &impl Fn(f32) -> f32, out: &mut Frame) {
            match node {
                Node::Leaf(id) => out.panes.push((*id, rect)),
                Node::Split {
                    id,
                    axis,
                    at,
                    children,
                } => {
                    let i = (*axis == Axis::Column) as usize;
                    let (start, end) = (rect.min[i], rect.max[i]);
                    let from = snap(start + (end - start - DIVIDER).max(0.) * at);
                    let to = snap(from + DIVIDER).min(end);
                    let [mut first, mut line, mut second] = [rect; 3];
                    (first.max[i], line.min[i], line.max[i], second.min[i]) =
                        (from, from, to, to);
                    out.dividers.push(Divider {
                        split: *id,
                        axis: *axis,
                        at: *at,
                        line,
                        area: rect,
                    });
                    walk(&children[0], first, snap, out);
                    walk(&children[1], second, snap, out);
                }
            }
        }
        let snap = |v: f32| (v * scale).round() / scale;
        let rect = Rect {
            min: rect.min.map(snap),
            max: rect.max.map(snap),
        };
        let mut out = Frame::default();
        walk(&self.root, rect, &snap, &mut out);
        out
    }

    pub fn top_left(&self) -> PaneId {
        corner(&self.root, |_| 0)
    }

    pub fn top_right(&self) -> PaneId {
        corner(&self.root, |axis| (axis == Axis::Row) as usize)
    }
}

fn leaf(node: &mut Node, pane: PaneId) -> Option<&mut Node> {
    match node {
        Node::Leaf(id) if *id == pane => Some(node),
        Node::Leaf(_) => None,
        Node::Split { children, .. } => children.iter_mut().find_map(|c| leaf(c, pane)),
    }
}

fn corner(node: &Node, side: fn(Axis) -> usize) -> PaneId {
    match node {
        Node::Leaf(id) => *id,
        Node::Split { axis, children, .. } => corner(&children[side(*axis)], side),
    }
}
