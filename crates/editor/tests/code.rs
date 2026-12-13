use editor::blocks::code::{
    Poll, RawItem,
    card::{attached_pos, detach, ensure_card, find_card, fit},
    store::Store,
};
use myelin_core::{
    block::{BlockKind, Id, Page},
    code::{Lang, RunItem, Stream},
    doc::{Document, ElementHandle},
};

fn id(n: u32) -> Id {
    Id { counter: n, client: 1 }
}

fn line(text: &str) -> RunItem {
    RunItem::Line { stream: Stream::Stdout, text: text.into() }
}

fn poll(items: Vec<RawItem>, skipped: u64, finished: bool, exit_code: Option<i32>) -> Poll {
    Poll { items, next_cursor: 0, skipped, finished, exit_code, error: None }
}

fn texts(s: &Store, n: Id) -> Vec<String> {
    s.get(n).unwrap().output.items.iter().map(|i| match i {
        RunItem::Line { text, .. } => text.clone(),
        RunItem::Display { .. } => "<display>".into(),
    }).collect()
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
    assert_eq!(texts(&s, id(1)), ["… 7 lines skipped", "<display>", "[unreadable display output]"]);
    assert!(s.get(id(1)).unwrap().running());

    s.cancel(id(1));
    assert!(s.apply_poll(id(1), poll(vec![], 0, true, Some(2))));
    let o = &s.get(id(1)).unwrap().output;
    assert_eq!(texts(&s, id(1)).last().unwrap(), "Process exited with code 2");
    let r = o.result.as_ref().unwrap();
    assert_eq!((r.exit_code, r.cancelled, r.error.as_deref()), (Some(2), true, None));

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
    let page = d.add_block(l, [100.0, 50.0, 800.0, 1000.0], BlockKind::Page(Page::custom())).unwrap();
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
    assert_eq!(attached_pos([100.0, 50.0, 800.0, 1000.0], 300.0), [924.0, 300.0]);
}

#[test]
fn moving_an_attached_card_detaches_its_position() {
    let (mut d, page) = setup();
    let c = ensure_card(&mut d, page, id(5), 300.0).unwrap();
    let r = d.find_block(c).unwrap().1.rect;
    d.set_rect(&ElementHandle::Block(c), [r[0] + 10.0, r[1], r[2], r[3]]);
    assert!(matches!(d.find_block(c).unwrap().1.kind, BlockKind::CodeOutput { detached: true, .. }));
}

#[test]
fn detach_saves_trimmed_output_and_refuses_while_running() {
    let (mut d, page) = setup();
    let mut s = Store::default();
    s.start(id(5), Lang::Python);
    let c = ensure_card(&mut d, page, id(5), 300.0).unwrap();
    let shown = [924.0, 310.0, 400.0, 250.0];
    assert!(!detach(&mut d, &s, c, shown));

    let rich = RawItem::Display { bundle: r#"{"data":{"text/plain":"t","text/html":"<i>"}}"#.into() };
    s.apply_poll(id(5), poll(vec![rich], 0, false, None));
    s.end(id(5), Some(0), None);
    assert!(detach(&mut d, &s, c, shown));

    let b = d.find_block(c).unwrap().1;
    assert_eq!(b.rect, [948.0, 334.0, 400.0, 250.0]);
    let BlockKind::CodeOutput { frame: None, node: None, detached: true, saved: Some(out), auto_size: true } = &b.kind else { panic!("{:?}", b.kind) };
    assert_eq!(out.items.len(), 1);
    let RunItem::Display { data, .. } = &out.items[0] else { panic!() };
    assert_eq!(data.keys().collect::<Vec<_>>(), ["text/html"]);
    // The unlinked card no longer matches its node, so the next run spawns a fresh one.
    assert_ne!(ensure_card(&mut d, page, id(5), 300.0), Some(c));
}

#[test]
fn fit_clamps_grows_while_running_and_respects_manual_size() {
    assert_eq!(fit([360.0, 220.0], [100.0, 10.0], false, true), Some([360.0, 96.0]));
    assert_eq!(fit([360.0, 220.0], [5000.0, 5000.0], false, true), Some([720.0, 520.0]));
    assert_eq!(fit([500.0, 300.0], [400.0, 100.0], true, true), None);
    assert_eq!(fit([500.0, 300.0], [600.0, 100.0], true, true), Some([600.0, 300.0]));
    assert_eq!(fit([500.0, 300.0], [600.0, 100.0], false, false), None);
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
        buf.poll(0).items.iter().map(|i| match i {
            RawItem::Line { text, .. } => text.clone(),
            RawItem::Display { bundle } => format!("D:{bundle}"),
        }).collect()
    }

    #[test]
    fn display_marker_survives_line_cap_and_keeps_order() {
        let json = format!("{{\"data\":{{\"text/html\":\"{}\"}}}}", "x".repeat(8 * 1024 * 4));
        let mut input = b"before\n".to_vec();
        input.extend_from_slice(DISPLAY_PREFIX);
        input.extend_from_slice(json.as_bytes());
        input.extend_from_slice(b"\x07\nafter\n");
        assert_eq!(lines(&drain(Stream::Stdout, &input)), ["before".to_string(), format!("D:{json}"), "after".to_string()]);
    }

    #[test]
    fn display_marker_on_stderr_is_plain_text() {
        let mut input = DISPLAY_PREFIX.to_vec();
        input.extend_from_slice(b"{}\x07\n");
        assert!(matches!(drain(Stream::Stderr, &input).poll(0).items[0], RawItem::Line { .. }));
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
        assert!(l[0].starts_with("yyy") && l[0].ends_with(" … [truncated]") && l[0].len() < 8300);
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
        assert_eq!(start("nim", "").err().unwrap(), "Cannot run 'nim' — unsupported language.");
    }

    fn has(program: &str) -> bool {
        std::process::Command::new(program).arg("--version").output().is_ok()
    }

    fn wait(run: &editor::blocks::code::runner::Run, limit: Duration) -> editor::blocks::code::Poll {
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
        let mut got: Vec<_> = p.items.iter().map(|i| match i {
            RawItem::Line { stream, text } => (*stream == Stream::Stderr, text.as_str()),
            RawItem::Display { .. } => unreachable!(),
        }).collect();
        got.sort();
        assert_eq!(got, [(false, "out"), (true, "err")]);
    }

    #[test]
    fn cancel_kills_a_long_run_promptly() {
        if !has("bash") {
            return;
        }
        let run = start("bash", "exec sleep 30").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        run.cancel();
        let p = wait(&run, Duration::from_secs(10));
        assert!(p.finished && t.elapsed() < Duration::from_secs(3));
    }
}
