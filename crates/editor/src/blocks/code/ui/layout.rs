use myelin_core::{
    block::{BlockId, Id},
    code::{RunItem, RunOutput},
};

use super::{Card, HEADER_H, Kind, Media, OutputId, PAD, TABLE_HEAD_H, card, media};
use crate::blocks::code::html::Key;

pub(super) struct Viewport {
    pub offset: [f32; 2],
    pub zoom: f32,
    pub size: [f32; 2],
    pub advance: f32,
}

impl Viewport {
    pub fn screen(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        [
            (x + self.offset[0]) * self.zoom,
            (y + self.offset[1]) * self.zoom,
            w * self.zoom,
            h * self.zoom,
        ]
    }

    pub fn visible(&self, rect: [f32; 4]) -> bool {
        let [x, y, w, h] = self.screen(rect);
        x <= self.size[0] && y <= self.size[1] && x + w >= 0.0 && y + h >= 0.0
    }
}

pub(super) struct CardInput<'a> {
    pub id: BlockId,
    pub node: Option<Id>,
    pub rect: [f32; 4],
    pub output: &'a RunOutput,
    pub output_id: OutputId,
    pub running: bool,
}

pub(super) struct VisibleUnit {
    pub index: usize,
    pub top: f32,
    pub unit: media::Unit,
}

pub(super) struct FramePlan<'a> {
    pub key: Key,
    pub html: &'a str,
    pub placement: Option<([f32; 4], f32)>,
}

pub(super) struct CardPlan<'a> {
    pub input: CardInput<'a>,
    pub bounds: [f32; 4],
    /// Screen pixels per card unit: a card can be scaled on its own.
    pub zoom: f32,
    pub empty: bool,
    pub rows: Vec<card::Row>,
    pub visible: Vec<VisibleUnit>,
    pub frames: Vec<FramePlan<'a>>,
}

// Native bounds are in screen pixels. The clipped amount is in the webview's CSS pixels.
fn frame_placement(
    [x, y, _, h]: [f32; 4],
    z: f32,
    top: f32,
    unit: &media::Unit,
) -> Option<([f32; 4], f32)> {
    let clip_top = y + (1.0 + HEADER_H) * z;
    let origin = clip_top + (top + 1.0) * z;
    let start = origin.max(clip_top);
    let end = (origin + (unit.h - 2.0) * z).min(y + h - z);
    let bounds = [
        x + (PAD[0] + 2.0) * z,
        start,
        (unit.w - 2.0) * z,
        end - start,
    ];
    (bounds[3] >= 1.0).then_some((bounds, (start - origin) / z))
}

pub(super) fn layout_card<'a>(
    input: CardInput<'a>,
    card: &mut Card,
    view: &Viewport,
    height: impl Fn(Key) -> f32,
) -> CardPlan<'a> {
    let out = input.output;
    let avail = input.rect[2] - 2.0 - 2.0 * PAD[0];
    let body_h = input.rect[3] - 2.0 - HEADER_H;
    let key = |i: usize| (input.id, input.output_id, out.dropped + i as u64);
    let rows = card::rows(&out.items, (avail / view.advance).floor().max(1.0) as usize);
    let layout = media::layout(
        &out.items,
        &rows,
        out.dropped > 0,
        avail,
        out.dropped,
        &card.media,
        |i| height(key(i)),
    );
    card.content = Some([
        card::content_width(layout.width),
        card::content_height(layout.height),
    ]);
    card.max_scroll = (layout.height + 2.0 * PAD[1] - body_h).max(0.0);
    card.scroll = if card.follow {
        card.max_scroll
    } else {
        card.scroll.clamp(0.0, card.max_scroll)
    };

    let bounds = view.screen(input.rect);
    let empty = layout.units.is_empty();
    let mut frames = Vec::new();
    let mut visible = Vec::new();
    for (index, unit) in layout.units.into_iter().enumerate() {
        let top = PAD[1] + unit.y - card.scroll;
        let seen = top + unit.h > 0.0 && top < body_h;
        if let Kind::Item(i) = unit.kind {
            let key = key(i);
            match card.media.get_mut(&key.2) {
                Some(Media::Table(t)) => {
                    let (vw, vh) = (unit.w - 2.0, unit.h - 2.0 - TABLE_HEAD_H);
                    t.max = [(t.width() - vw).max(0.0), (t.body_h() - vh).max(0.0)];
                    t.scroll = [
                        t.scroll[0].clamp(0.0, t.max[0]),
                        t.scroll[1].clamp(0.0, t.max[1]),
                    ];
                }
                Some(Media::Html) => {
                    let html = match &out.items[i] {
                        RunItem::Display { data, .. } => data
                            .get("text/html")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default(),
                        RunItem::Line { .. } => "",
                    };
                    let placement = frame_placement(bounds, view.zoom, top, &unit);
                    frames.push(FramePlan {
                        key,
                        html,
                        placement,
                    });
                }
                _ => {}
            }
        }
        if seen {
            visible.push(VisibleUnit { index, top, unit });
        }
    }
    CardPlan {
        input,
        bounds,
        zoom: view.zoom,
        empty,
        rows,
        visible,
        frames,
    }
}

#[test]
fn frame_is_clipped_to_the_zoomed_body_in_css_coordinates() {
    let bounds = [20., 30., 400., 200.];
    let unit = media::Unit {
        y: 0.,
        w: 178.,
        h: 150.,
        kind: Kind::Item(0),
    };
    assert_eq!(
        frame_placement(bounds, 2., -11., &unit),
        Some(([44., 94., 352., 134.], 10.))
    );
    assert_eq!(frame_placement(bounds, 2., -151., &unit), None);
    assert_eq!(frame_placement(bounds, 2., 67., &unit), None);
}

#[test]
fn layout_follows_the_tail_until_scrolled_and_keeps_original_row_indices() {
    use myelin_core::code::{Lang, Stream};
    let view = Viewport {
        offset: [-5., 10.],
        zoom: 2.,
        size: [800., 600.],
        advance: 8.,
    };
    let output = RunOutput {
        language: Lang::Bash,
        items: vec![RunItem::Line {
            stream: Stream::Stdout,
            text: "a\nb\nc\nd".into(),
        }],
        dropped: 0,
        result: None,
    };
    let input = || CardInput {
        id: BlockId::from_u128(3),
        node: None,
        rect: [15., 5., 200., 73.],
        output: &output,
        output_id: OutputId::Saved,
        running: false,
    };
    let mut card = Card::default();
    let plan = layout_card(input(), &mut card, &view, |_| unreachable!());
    assert_eq!(plan.bounds, [20., 30., 400., 146.]);
    assert_eq!((card.scroll, card.max_scroll), (48., 48.));
    assert_eq!(
        plan.visible
            .iter()
            .map(|v| (v.index, v.top))
            .collect::<Vec<_>>(),
        [(2, -4.), (3, 14.)]
    );
    card.follow = false;
    card.scroll = 0.;
    let plan = layout_card(input(), &mut card, &view, |_| unreachable!());
    assert_eq!(
        plan.visible
            .iter()
            .map(|v| (v.index, v.top))
            .collect::<Vec<_>>(),
        [(0, 8.), (1, 26.)]
    );
}
