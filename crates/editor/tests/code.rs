mod common;

use editor::blocks::code::{
    Poll, RawItem,
    card::{Row, attached_pos, detach, ensure_card, find_card, fit, rows},
    html::{Msg, parse_msg},
    media::{Kind as Slot, Media, TableView, image_width, layout},
    runs::Runs,
    store::Store,
};
use editor::session::{Phase, Session, Tool};
use myelin_core::{
    block::{BlockKind, Id, OutputEdit, OutputPlacement, OutputSource, Page, Sizing},
    code::{Lang, RunItem, Stream, Table},
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
};

fn id(n: u32) -> Id {
    Id::from_u128(u128::from(n) + 1)
}

fn line(text: &str) -> RunItem {
    RunItem::Line {
        stream: Stream::Stdout,
        text: text.into(),
    }
}

fn poll(items: Vec<RawItem>, skipped: u64, finished: bool, exit_code: Option<i32>) -> Poll {
    Poll {
        items,
        next_cursor: 0,
        skipped,
        finished,
        exit_code,
        error: None,
    }
}

fn texts(s: &Store, n: Id) -> Vec<String> {
    s.get(n)
        .unwrap()
        .output
        .items
        .iter()
        .map(|i| match i {
            RunItem::Line { text, .. } => text.clone(),
            RunItem::Display { .. } => "<display>".into(),
        })
        .collect()
}

#[test]
fn store_drops_from_the_front_past_the_cap_and_counts() {
    let mut s = Store::default();
    s.start(id(1), Lang::Bash);
    s.append(id(1), (0..1990).map(|i| line(&i.to_string())));
    s.append(id(1), (1990..2015).map(|i| line(&i.to_string())));
    let o = &s.get(id(1)).unwrap().output;
    assert_eq!((o.items.len(), o.dropped), (2000, 15));
    assert_eq!(texts(&s, id(1))[0], "15");
}

#[test]
fn poll_steps_note_skips_bad_displays_and_failures() {
    let mut s = Store::default();
    s.start(id(1), Lang::Python);
    let bundle = |b: &str| RawItem::Display { bundle: b.into() };
    let items = vec![bundle(r#"{"data":{"text/plain":"ok"}}"#), bundle("garbage")];
    assert!(!s.apply_poll(id(1), poll(items, 7, true, Some(2))));
    assert_eq!(
        texts(&s, id(1)),
        [
            "… 7 lines skipped",
            "<display>",
            "[unreadable display output]"
        ]
    );
    assert!(s.get(id(1)).unwrap().running());

    s.cancel(id(1));
    assert!(s.apply_poll(id(1), poll(vec![], 0, true, Some(2))));
    let o = &s.get(id(1)).unwrap().output;
    assert_eq!(
        texts(&s, id(1)).last().unwrap(),
        "Process exited with code 2"
    );
    let r = o.result.as_ref().unwrap();
    assert_eq!(
        (r.exit_code, r.cancelled, r.error.as_deref()),
        (Some(2), true, None)
    );

    s.start(id(2), Lang::Go);
    assert!(s.apply_poll(id(2), poll(vec![], 0, true, Some(0))));
    assert!(texts(&s, id(2)).is_empty());
    s.start(id(3), Lang::Go);
    s.end(id(3), None, Some("`go` not found".into()));
    assert_eq!(texts(&s, id(3)), ["`go` not found"]);
}

fn setup() -> (Document, myelin_core::block::BlockId) {
    let mut d = Document::new();
    let l = d.add_layer();
    let page = d
        .add_block(
            l,
            [100.0, 50.0, 800.0, 1000.0],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    (d, page)
}

#[test]
fn card_spawns_once_per_node_beside_the_page() {
    let (mut d, page) = setup();
    let a = ensure_card(&mut d, page, id(5), 300.0).unwrap();
    assert_eq!(d.find_block(a).unwrap().1.rect[..2], [924.0, 300.0]);
    assert_eq!(ensure_card(&mut d, page, id(5), 999.0), Some(a));
    assert_ne!(ensure_card(&mut d, page, id(6), 400.0), Some(a));
    assert_eq!(find_card(&d, page, id(5)), Some(a));
    assert_eq!(
        attached_pos([100.0, 50.0, 800.0, 1000.0], 300.0),
        [924.0, 300.0]
    );
}

#[test]
fn moving_keeps_the_live_link_until_detach_saves_the_card_in_place() {
    let (mut d, page) = setup();
    let c = ensure_card(&mut d, page, id(5), 300.0).unwrap();
    let mut shown = d.find_block(c).unwrap().1.rect;
    shown[0] += 100.0;
    d.set_output_rect(c, shown, OutputEdit::Pin);
    assert!(matches!(
        d.find_block(c).unwrap().1.kind,
        BlockKind::CodeOutput {
            source: OutputSource::Live {
                placement: OutputPlacement::Pinned,
                ..
            },
            ..
        }
    ));
    assert_eq!(ensure_card(&mut d, page, id(5), 500.0), Some(c));

    let mut store = Store::default();
    store.start(id(5), Lang::Python);
    store.end(id(5), Some(1), Some("failed".into()));
    shown[3] += 80.0;
    assert!(detach(&mut d, &store, c, shown));

    let mut reopened = Document::load(&d.encode()).unwrap();
    let snapshot = reopened.find_block(c).unwrap().1;
    assert_eq!(snapshot.rect, shown);
    let BlockKind::CodeOutput {
        source: OutputSource::Snapshot(output),
        ..
    } = &snapshot.kind
    else {
        panic!()
    };
    assert_eq!(output, &store.get(id(5)).unwrap().output);
    assert_ne!(ensure_card(&mut reopened, page, id(5), 500.0), Some(c));
}

#[test]
fn detach_saves_trimmed_output_and_refuses_while_running() {
    let (mut d, page) = setup();
    let mut s = Store::default();
    s.start(id(5), Lang::Python);
    let c = ensure_card(&mut d, page, id(5), 300.0).unwrap();
    let shown = [924.0, 310.0, 400.0, 250.0];
    assert!(!detach(&mut d, &s, c, shown));

    let rich = RawItem::Display {
        bundle: r#"{"data":{"text/plain":"t","text/html":"<i>"}}"#.into(),
    };
    s.apply_poll(id(5), poll(vec![rich], 0, false, None));
    s.end(id(5), Some(0), None);
    let before = d.blocks_rev();
    assert!(detach(&mut d, &s, c, shown));
    assert_eq!(d.blocks_rev(), before + 1);

    let b = d.find_block(c).unwrap().1;
    assert_eq!(b.rect, [948.0, 334.0, 400.0, 250.0]);
    let BlockKind::CodeOutput {
        source: OutputSource::Snapshot(out),
        sizing: Sizing::Automatic,
    } = &b.kind
    else {
        panic!("{:?}", b.kind)
    };
    assert_eq!(out.items.len(), 1);
    let RunItem::Display { data, .. } = &out.items[0] else {
        panic!()
    };
    assert_eq!(data.keys().collect::<Vec<_>>(), ["text/html"]);
    // The unlinked card no longer matches its node, so the next run spawns a fresh one.
    assert_ne!(ensure_card(&mut d, page, id(5), 300.0), Some(c));
}

#[test]
fn fit_clamps_grows_while_running_and_respects_manual_size() {
    assert_eq!(
        fit([360.0, 220.0], [100.0, 10.0], false, Sizing::Automatic),
        Some([360.0, 96.0])
    );
    assert_eq!(
        fit([360.0, 220.0], [5000.0, 5000.0], false, Sizing::Automatic),
        Some([720.0, 520.0])
    );
    assert_eq!(
        fit([500.0, 300.0], [400.0, 100.0], true, Sizing::Automatic),
        None
    );
    assert_eq!(
        fit([500.0, 300.0], [600.0, 100.0], true, Sizing::Automatic),
        Some([600.0, 300.0])
    );
    assert_eq!(
        fit([500.0, 300.0], [600.0, 100.0], false, Sizing::Manual),
        None
    );
}

fn row(item: usize, start: usize, end: usize) -> Row {
    Row { item, start, end }
}

#[test]
fn rows_wrap_at_the_column_and_keep_empty_lines() {
    let items = [line("abcdefg"), line(""), line("abcd"), line("ab\ncd")];
    assert_eq!(
        rows(&items, 3),
        [
            row(0, 0, 3),
            row(0, 3, 6),
            row(0, 6, 7),
            row(1, 0, 0),
            row(2, 0, 3),
            row(2, 3, 4),
            row(3, 0, 2),
            row(3, 3, 5)
        ]
    );
    assert_eq!(
        rows(&[line("héllo")], 2)
            .iter()
            .map(|r| &"héllo"[r.start..r.end])
            .collect::<Vec<_>>(),
        ["hé", "ll", "o"]
    );
}

type BlockId = myelin_core::block::BlockId;

fn attached_card() -> (Document, Session, BlockId, BlockId, Id) {
    let mut d = Document::new();
    let l = d.add_layer();
    let page = d
        .add_block(l, [0.0, 0.0, 600.0, 800.0], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(
        page,
        0,
        NodeData::plain(
            Kind::Code {
                lang: "bash".into(),
                id: None,
            },
            "echo",
        ),
    )
    .unwrap();
    let node = d.nodes(page)[0].id;
    let card = ensure_card(&mut d, page, node, 900.0).unwrap();
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    s.flow.set_shaper(std::rc::Rc::new(common::Mono));
    let mut runs = Runs::default();
    runs.cards.entry(card).or_default().content = Some([400.0, 120.0]);
    assert!(runs.layout_cards(&d, &mut s));
    (d, s, page, card, node)
}

fn drag(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(d, 1, Phase::Moved, to, 0.5, false);
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
}

fn card_state(d: &Document, card: BlockId) -> ([f32; 4], OutputPlacement, Sizing) {
    let (_, b) = d.find_block(card).unwrap();
    let BlockKind::CodeOutput { source, sizing } = &b.kind else {
        panic!("not a card")
    };
    (b.rect, source.placement(), *sizing)
}

#[test]
fn fitted_output_hit_testing_and_drag_preview_are_local_to_the_session() {
    let (mut d, mut s, _, card, _) = attached_card();
    let target = ElementHandle::Block(card);
    let stored = d.bounds(&target).unwrap();
    let shown = s.rect(&d, &target).unwrap();
    assert_ne!(stored, shown);
    assert_eq!(Session::default().rect(&d, &target), Some(stored));
    assert_eq!(
        Document::load(&d.encode()).unwrap().bounds(&target),
        Some(stored)
    );

    let at = [shown[0] + 380.0, shown[1] + 50.0];
    s.pointer(&mut d, 1, Phase::Started, at, 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, [at[0] + 30.0, at[1]], 0.5, false);
    let preview = [shown[0] + 30.0, shown[1], shown[2], shown[3]];
    assert_eq!(s.selected_rect(&d), Some((target.clone(), preview)));
    assert_eq!(s.block_rect(d.find_block(card).unwrap().1), preview);
    assert_eq!(d.bounds(&target), Some(stored));
    s.pointer(&mut d, 1, Phase::Cancelled, at, 0.5, false);
    assert_eq!(s.rect(&d, &target), Some(shown));

    let old = [stored[0] + 20.0, stored[1] + 20.0];
    drag(&mut s, &mut d, old, old);
    assert_ne!(s.selected, Some(target));
}

#[test]
fn sweeping_and_moving_a_group_uses_the_fitted_output_bounds() {
    let (mut d, mut s, page, card, _) = attached_card();
    let shown = s.block_rect(d.find_block(card).unwrap().1);
    let at = [shown[0] + 20.0, shown[1] + 20.0];
    drag(
        &mut s,
        &mut d,
        [shown[0] + shown[2] + 50.0, -10.0],
        [-10.0, 810.0],
    );
    assert!(s.group().contains(&ElementHandle::Block(page)));
    assert!(s.group().contains(&ElementHandle::Block(card)));
    assert_eq!(s.group_rect(&d).unwrap()[2], shown[0] + shown[2]);

    s.pointer(&mut d, 1, Phase::Started, at, 0.5, false);
    let to = [at[0] + 20.0, at[1] + 40.0];
    s.pointer(&mut d, 1, Phase::Moved, to, 0.5, false);
    let mut runs = Runs::default();
    runs.cards.entry(card).or_default().content = Some([shown[2], shown[3]]);
    runs.layout_cards(&d, &mut s);
    let moved = [shown[0] + 20.0, shown[1] + 40.0, shown[2], shown[3]];
    assert_eq!(s.block_rect(d.find_block(card).unwrap().1), moved);
    s.pointer(&mut d, 1, Phase::Ended, to, 0.5, false);
    assert_eq!(
        card_state(&d, card),
        (moved, OutputPlacement::Pinned, Sizing::Automatic)
    );
}

#[test]
fn detaching_saves_the_session_layout_with_the_snapshot() {
    let (mut d, s, _, card, node) = attached_card();
    let mut store = Store::default();
    store.start(node, Lang::Bash);
    store.end(node, Some(0), None);
    let shown = s.block_rect(d.find_block(card).unwrap().1);
    assert!(detach(&mut d, &store, card, shown));
    let loaded = Document::load(&d.encode()).unwrap();
    let nudge = myelin_core::code::DETACH_NUDGE;
    assert_eq!(
        card_state(&loaded, card),
        (
            [shown[0] + nudge, shown[1] + nudge, shown[2], shown[3]],
            OutputPlacement::Pinned,
            Sizing::Automatic
        )
    );
}

#[test]
fn dragging_an_attached_card_starts_from_where_it_is_shown_and_pins_it_there() {
    let (mut d, mut s, _, card, _) = attached_card();
    let shown = s.block_rect(d.find_block(card).unwrap().1);
    let at = [shown[0] + 50.0, shown[1] + 50.0];
    drag(&mut s, &mut d, at, [at[0] + 40.0, at[1]]);
    assert_eq!(
        card_state(&d, card),
        (
            [shown[0] + 40.0, shown[1], 400.0, 120.0],
            OutputPlacement::Pinned,
            Sizing::Automatic
        )
    );
}

#[test]
fn resizing_an_attached_card_keeps_it_attached_but_stops_auto_fit() {
    let (mut d, mut s, _, card, _) = attached_card();
    let shown = s.block_rect(d.find_block(card).unwrap().1);
    s.selected = Some(ElementHandle::Block(card));
    let corner = [shown[0] + shown[2] + 4.0, shown[1] + shown[3] + 4.0];
    // Shift frees the corner from the card's aspect.
    s.shift = true;
    drag(&mut s, &mut d, corner, [corner[0] + 30.0, corner[1] + 20.0]);
    assert_eq!(
        card_state(&d, card),
        (
            [shown[0], shown[1], 430.0, 140.0],
            OutputPlacement::Attached,
            Sizing::Manual
        )
    );
}

#[test]
fn runs_drop_sessions_of_vanished_nodes_and_stop_marks_cancelled() {
    let (mut d, _, page, _, node) = attached_card();
    let mut runs = Runs::default();
    runs.store.start(node, Lang::Bash);
    runs.prune(&d);
    assert!(runs.store.get(node).is_some());
    runs.stop(node);
    assert!(runs.store.get(node).unwrap().cancelled());
    d.remove_node(page, 0);
    runs.prune(&d);
    assert!(runs.store.get(node).is_none());
}

#[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
mod runner {
    use std::{
        io::Cursor,
        path::Path,
        sync::Mutex,
        time::{Duration, Instant},
    };

    use editor::blocks::code::{
        RawItem,
        runner::{DISPLAY_PREFIX, RunBuffer, drain_reader, resolve_plan, start},
    };
    use myelin_core::code::Stream;

    fn drain(stream: Stream, input: &[u8]) -> RunBuffer {
        let buf = Mutex::new(RunBuffer::default());
        drain_reader(Cursor::new(input.to_vec()), stream, &buf);
        buf.into_inner().unwrap()
    }

    fn lines(buf: &RunBuffer) -> Vec<String> {
        buf.poll(0)
            .items
            .iter()
            .map(|i| match i {
                RawItem::Line { text, .. } => text.clone(),
                RawItem::Display { bundle } => format!("D:{bundle}"),
            })
            .collect()
    }

    #[test]
    fn display_marker_survives_line_cap_and_keeps_order() {
        let json = format!(
            "{{\"data\":{{\"text/html\":\"{}\"}}}}",
            "x".repeat(8 * 1024 * 4)
        );
        let mut input = b"before\n".to_vec();
        input.extend_from_slice(DISPLAY_PREFIX);
        input.extend_from_slice(json.as_bytes());
        input.extend_from_slice(b"\x07\nafter\n");
        assert_eq!(
            lines(&drain(Stream::Stdout, &input)),
            [
                "before".to_string(),
                format!("D:{json}"),
                "after".to_string()
            ]
        );
    }

    #[test]
    fn display_marker_on_stderr_is_plain_text() {
        let mut input = DISPLAY_PREFIX.to_vec();
        input.extend_from_slice(b"{}\x07\n");
        assert!(matches!(
            drain(Stream::Stderr, &input).poll(0).items[0],
            RawItem::Line { .. }
        ));
    }

    #[test]
    fn carriage_returns_split_lines_and_crlf_counts_once() {
        let buf = drain(Stream::Stdout, b"a\r\nb\rc\nd\r\n\r\ne");
        assert_eq!(lines(&buf), ["a", "b", "c", "d", "", "e"]);
    }

    #[test]
    fn long_lines_are_truncated() {
        let mut input = "y".repeat(9000).into_bytes();
        input.push(b'\n');
        let l = lines(&drain(Stream::Stdout, &input));
        assert_eq!(l.len(), 1);
        assert!(
            l[0].starts_with("yyy") && l[0].ends_with(" … [truncated]") && l[0].len() < 8300
        );
    }

    #[test]
    fn ring_eviction_reports_skipped_and_cursor_resumes() {
        let input: String = (0..10_050).map(|i| format!("{i}\n")).collect();
        let buf = drain(Stream::Stdout, input.as_bytes());
        let p = buf.poll(0);
        assert_eq!(p.skipped, 50);
        assert_eq!(p.items.len(), 2000);
        let next = buf.poll(p.next_cursor);
        assert_eq!((next.skipped, next.next_cursor), (0, 2050 + 2000));
        assert!(matches!(&next.items[0], RawItem::Line { text, .. } if text == "2050"));
    }

    #[test]
    fn unsupported_language_has_no_plan_and_cpp_tries_c_plus_plus_first() {
        assert!(resolve_plan("nim", Path::new("/tmp/run")).is_none());
        let plan = resolve_plan("cpp", Path::new("/tmp/run")).unwrap();
        let programs: Vec<&str> = plan.build.iter().map(|c| c.program.as_str()).collect();
        assert_eq!(programs, ["c++", "clang++", "g++", "cl"]);
        assert_eq!(
            start("nim", "").err().unwrap(),
            "Cannot run 'nim' — unsupported language."
        );
    }

    fn has(program: &str) -> bool {
        std::process::Command::new(program)
            .arg("--version")
            .output()
            .is_ok()
    }

    fn wait(
        run: &editor::blocks::code::runner::Run,
        limit: Duration,
    ) -> editor::blocks::code::Poll {
        let t = Instant::now();
        loop {
            let p = run.poll(0);
            if p.finished || t.elapsed() > limit {
                return p;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn bash_streams_both_pipes_and_reports_the_exit_code() {
        if !has("bash") {
            return;
        }
        let run = start("bash", "echo out\necho err >&2\nexit 3").unwrap();
        let p = wait(&run, Duration::from_secs(10));
        assert!(p.finished && p.error.is_none());
        assert_eq!(p.exit_code, Some(3));
        let mut got: Vec<_> = p
            .items
            .iter()
            .map(|i| match i {
                RawItem::Line { stream, text } => (*stream == Stream::Stderr, text.as_str()),
                RawItem::Display { .. } => unreachable!(),
            })
            .collect();
        got.sort();
        assert_eq!(got, [(false, "out"), (true, "err")]);
    }

    #[test]
    fn cancel_kills_a_long_run_promptly() {
        if !has("bash") {
            return;
        }
        let run = start("bash", "sleep 30; echo done").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        run.cancel();
        let p = wait(&run, Duration::from_secs(10));
        assert!(p.finished && t.elapsed() < Duration::from_secs(3));
    }
}

fn table_item() -> RunItem {
    let RunItem::Display { data, metadata } = serde_json::from_value::<RunItem>(serde_json::json!({"kind": "display", "data": {"application/vnd.dataresource+json": {
        "schema": {"fields": [{"name": "a", "type": "integer"}, {"name": "b"}]}, "data": [{"a": 3, "b": "x"}, {"a": 1, "b": "yy"}, {"a": 2}]
    }}, "metadata": {"application/vnd.dataresource+json": {"totalRows": 9}}})).unwrap() else { panic!() };
    RunItem::Display { data, metadata }
}

#[test]
fn layout_collapses_rich_margins_into_neighbours_and_reports_the_widest_fixed_item() {
    let items = [
        line("a"),
        table_item(),
        RunItem::Display {
            data: serde_json::from_str(r#"{"text/html":"<i>"}"#).unwrap(),
            metadata: Default::default(),
        },
        line("b"),
    ];
    let rows = rows(&items, 80);
    assert_eq!(rows.iter().map(|r| r.item).collect::<Vec<_>>(), [0, 3]);
    let table = TableView::new(Table::from_item(&items[1]).unwrap(), 7.0);
    let th = table.height();
    let tw = table.width() + 2.0;
    let media = std::collections::HashMap::from([(11, Media::Table(table)), (12, Media::Html)]);
    let l = layout(&items, &rows, true, 300.0, 10, &media, |_| 100.0);
    let at: Vec<_> = l.units.iter().map(|u| (u.y, u.h)).collect();
    assert_eq!(
        at,
        [
            (0.0, 18.0),
            (18.0, 18.0),
            (40.0, th),
            (44.0 + th, 102.0),
            (150.0 + th, 18.0)
        ]
    );
    assert_eq!(
        l.units.iter().map(|u| &u.kind).collect::<Vec<_>>(),
        [
            &Slot::Dropped,
            &Slot::Row(0),
            &Slot::Item(1),
            &Slot::Item(2),
            &Slot::Row(1)
        ]
    );
    assert_eq!(l.height, 168.0 + th);
    assert_eq!(l.width, tw.max(640.0));
    let text_only = layout(
        &[line("a")],
        &rows[..1],
        false,
        300.0,
        0,
        &Default::default(),
        |_| 0.0,
    );
    assert_eq!((text_only.height, text_only.width), (18.0, 0.0));
}

#[test]
fn a_table_is_as_tall_as_its_rows_up_to_the_cap_and_cycles_through_sorts() {
    let mut t = TableView::new(Table::from_item(&table_item()).unwrap(), 7.0);
    assert_eq!(t.height(), 25.5 + 3.0 * 23.5 + 24.5 + 2.0);
    assert!(t.note());
    assert_eq!(t.width(), (3 + 3) as f32 * 7.0 * 11.0 / 12.0 + 2.0 * 16.0);
    t.cycle(0);
    assert_eq!((t.sort, t.order.clone()), (Some((0, false)), vec![1, 2, 0]));
    t.cycle(0);
    assert_eq!(t.order, [0, 2, 1]);
    t.cycle(0);
    assert_eq!((t.sort, t.order.clone()), (None, vec![0, 1, 2]));
    t.cycle(1);
    t.cycle(0);
    assert_eq!(t.sort, Some((0, false)));
}

#[test]
fn image_width_prefers_a_valid_metadata_width_over_the_natural_one() {
    assert_eq!(image_width(Some(320.0), 640.0), 320.0);
    for bad in [Some(0.0), Some(-4.0), Some(f64::NAN), None] {
        assert_eq!(image_width(bad, 640.0), 640.0);
    }
}

#[test]
fn the_frame_only_accepts_ready_and_clamped_height_messages() {
    assert_eq!(parse_msg(r#"{"type":"ready"}"#), Some(Msg::Ready));
    assert_eq!(
        parse_msg(r#"{"type":"height","height":300.5}"#),
        Some(Msg::Height(300.5))
    );
    assert_eq!(
        parse_msg(r#"{"type":"height","height":5}"#),
        Some(Msg::Height(24.0))
    );
    assert_eq!(
        parse_msg(r#"{"type":"height","height":99999}"#),
        Some(Msg::Height(800.0))
    );
    let huge = format!(r#"{{"type":"ready","pad":"{}"}}"#, "x".repeat(200));
    for bad in [
        "",
        "ready",
        "[]",
        r#"{"type":"height"}"#,
        r#"{"type":"height","height":"9"}"#,
        r#"{"type":"height","height":null}"#,
        r#"{"type":"eval","js":"1"}"#,
        r#"{"type":3}"#,
        huge.as_str(),
    ] {
        assert_eq!(parse_msg(bad), None, "{bad}");
    }
}
