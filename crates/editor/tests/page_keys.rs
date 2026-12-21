mod common;

use common::{Rig, new_page};
use editor::blocks::page::{
    input::{Dir, PageEdit, Unit},
    keys::Mark,
};
use myelin_core::{
    doc::Document,
    node::{Kind, Marks, Pos},
};

fn at(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

fn bullet() -> Kind {
    Kind::Bullet { level: 0 }
}

fn quote() -> Kind {
    Kind::Quote { callout: None }
}

fn code() -> Kind {
    Kind::Code {
        lang: String::new(),
    }
}

fn fig() -> Kind {
    Kind::Figure {
        src: "s".into(),
        alt: String::new(),
        caption: String::new(),
    }
}

impl Rig {
    fn enter(&mut self) {
        self.ed.enter(&mut self.doc, false);
        self.relayout();
    }

    fn back(&mut self) {
        self.ed.delete(&mut self.doc, true, Unit::Grapheme);
        self.relayout();
    }

    fn sel(&mut self, a: Pos, b: Pos) {
        self.ed.select(&mut self.doc, a, b);
        self.relayout();
    }
}

#[test]
fn enter_splits_paragraphs_and_continues_or_leaves_lists() {
    let mut r = Rig::new(&[(Kind::Para, "ab")]);
    r.at(0, 1);
    r.enter();
    assert_eq!(
        (r.texts(), r.ed.head),
        (["a", "b"].map(String::from).to_vec(), at(1, 0))
    );

    let mut r = Rig::new(&[(
        Kind::Task {
            level: 1,
            checked: true,
        },
        "done",
    )]);
    r.enter();
    assert_eq!(
        r.kinds(),
        [
            Kind::Task {
                level: 1,
                checked: true
            },
            Kind::Task {
                level: 1,
                checked: false
            }
        ],
        "the new item is not checked"
    );
    r.enter();
    assert_eq!(r.kinds()[1], Kind::Para, "an empty item leaves the list");
    assert_eq!(r.ed.head, at(1, 0));

    let mut r = Rig::new(&[
        (Kind::Ordered { level: 0, start: 1 }, "one"),
        (Kind::Ordered { level: 0, start: 1 }, "two"),
    ]);
    r.at(0, 3);
    r.enter();
    assert_eq!(r.kinds(), vec![Kind::Ordered { level: 0, start: 1 }; 3]);
    r.typ("x");
    assert_eq!(r.texts(), ["one", "x", "two"]);
}

#[test]
fn enter_in_headings_and_quotes_ends_in_a_paragraph_or_opens_one_above() {
    let mut r = Rig::new(&[(Kind::Heading(2), "title")]);
    r.enter();
    assert_eq!(
        r.kinds(),
        [Kind::Heading(2), Kind::Para],
        "a paragraph follows a heading"
    );
    let mut r = Rig::new(&[(Kind::Heading(2), "title")]);
    r.at(0, 0);
    r.enter();
    assert_eq!(
        (r.kinds(), r.ed.head),
        ([Kind::Para, Kind::Heading(2)].to_vec(), at(1, 0)),
        "at its start an empty paragraph goes above"
    );
    let mut r = Rig::new(&[(Kind::Heading(2), "title")]);
    r.at(0, 2);
    r.enter();
    assert_eq!(
        (r.kinds(), r.texts()),
        (
            [Kind::Heading(2), Kind::Heading(2)].to_vec(),
            ["ti", "tle"].map(String::from).to_vec()
        ),
        "in the middle the level stays"
    );

    let mut r = Rig::new(&[(quote(), "q")]);
    r.enter();
    assert_eq!(r.kinds(), [quote(), Kind::Para]);
    let mut r = Rig::new(&[(quote(), "")]);
    r.enter();
    assert_eq!(r.kinds(), [Kind::Para], "an empty quote leaves");
}

#[test]
fn a_callout_gains_lines_until_a_blank_one_leaves_it() {
    let mut r = Rig::new(&[(
        Kind::Quote {
            callout: Some("note".into()),
        },
        "title",
    )]);
    r.enter();
    r.typ("body");
    r.enter();
    assert_eq!(
        r.kinds(),
        [
            Kind::Quote {
                callout: Some("note".into())
            },
            quote(),
            quote()
        ]
    );
    r.enter();
    assert_eq!(
        r.kinds()[2],
        Kind::Para,
        "a blank last line leaves the callout"
    );
    r.back();
    assert_eq!(
        r.texts(),
        ["title", "body"],
        "backspace joins the paragraph into the line above"
    );
}

#[test]
fn enter_over_a_selection_deletes_it_first_then_splits_where_it_was() {
    let mut r = Rig::new(&[(Kind::Para, "abc"), (Kind::Para, "def")]);
    r.sel(at(0, 1), at(1, 2));
    r.enter();
    assert_eq!(
        (r.texts(), r.ed.head),
        (["a", "f"].map(String::from).to_vec(), at(1, 0))
    );
    r.undo();
    assert_eq!(r.texts(), ["abc", "def"], "one undo step");
}

#[test]
fn tab_nests_list_items_up_to_four_levels_and_leaves_other_nodes_alone() {
    let mut r = Rig::new(&[
        (Kind::Para, "p"),
        (bullet(), "a"),
        (
            Kind::Task {
                level: 0,
                checked: true,
            },
            "b",
        ),
    ]);
    r.sel(at(0, 0), at(2, 1));
    for _ in 0..6 {
        r.ed.tab(&mut r.doc, false);
    }
    assert_eq!(
        r.kinds(),
        [
            Kind::Para,
            Kind::Bullet { level: 4 },
            Kind::Task {
                level: 4,
                checked: true
            }
        ]
    );
    assert_eq!(r.ed.sel(), (at(0, 0), at(2, 1)), "the selection stays");
    r.ed.tab(&mut r.doc, true);
    assert_eq!(r.kinds()[1], Kind::Bullet { level: 3 });
    r.undo();
    assert_eq!(r.kinds()[1], Kind::Bullet { level: 4 });
}

#[test]
fn backspace_at_the_start_unwraps_a_block_then_joins_the_node_before() {
    let mut r = Rig::new(&[(Kind::Para, "a"), (Kind::Heading(1), "b"), (bullet(), "c")]);
    r.at(2, 0);
    r.back();
    assert_eq!(
        (r.kinds()[2].clone(), r.texts()),
        (Kind::Para, ["a", "b", "c"].map(String::from).to_vec())
    );
    r.back();
    assert_eq!(
        (r.kinds(), r.texts(), r.ed.head),
        (
            [Kind::Para, Kind::Heading(1)].to_vec(),
            ["a", "bc"].map(String::from).to_vec(),
            at(1, 1)
        )
    );
    r.at(1, 0);
    r.back();
    r.back();
    assert_eq!((r.texts(), r.ed.head), (vec!["abc".to_string()], at(0, 1)));
}

#[test]
fn a_join_keeps_the_marks_of_both_sides() {
    let (mut doc, id) = new_page(&[(Kind::Para, ""), (Kind::Para, "")]);
    let bold = Marks {
        bold: true,
        ..Marks::default()
    };
    doc.insert(id, at(0, 0), "a", &Marks::default()).unwrap();
    doc.insert(id, at(1, 0), "b", &bold).unwrap();
    doc.page_undo_boundary(id);
    let mut r = Rig::open(doc, id, Some(at(1, 0)));
    r.back();
    let n = &r.doc.nodes(id)[0];
    assert_eq!(
        (
            n.text.as_str(),
            n.marks.iter().map(|m| (m.0, m.1.bold)).collect::<Vec<_>>()
        ),
        ("ab", vec![(1, false), (1, true)])
    );
}

#[test]
fn backspace_and_delete_around_pictures_rules_and_breaks() {
    let mut r = Rig::new(&[
        (Kind::Para, "a"),
        (Kind::Break, ""),
        (Kind::Para, "b"),
        (fig(), ""),
        (Kind::Para, ""),
        (Kind::Rule, ""),
        (Kind::Para, "c"),
    ]);
    r.at(2, 0);
    r.back();
    assert_eq!(r.kinds().len(), 6, "a page break before the text goes");
    // 0 a, 1 b, 2 figure, 3 empty, 4 rule, 5 c
    r.at(3, 0);
    r.back();
    assert_eq!(
        (r.kinds().len(), r.ed.head),
        (5, at(2, 0)),
        "an empty paragraph after a picture goes and the caret is on the picture"
    );
    r.back();
    assert_eq!(
        (r.kinds().len(), r.ed.head),
        (4, at(1, 1)),
        "backspace on a picture removes it"
    );
    r.at(3, 0);
    r.back();
    assert_eq!(
        (r.kinds().len(), r.ed.head),
        (4, at(2, 0)),
        "text after a rule: the caret goes onto it first"
    );
    r.ed.delete(&mut r.doc, false, Unit::Grapheme);
    assert_eq!(r.kinds(), [Kind::Para, Kind::Para, Kind::Para]);
    assert_eq!(r.ed.head, at(2, 0));
    r.at(1, 1);
    r.ed.delete(&mut r.doc, false, Unit::Grapheme);
    assert_eq!(
        r.texts(),
        ["a", "bc"],
        "delete at the end merges the next paragraph"
    );
}

#[test]
fn delete_and_backspace_stay_inside_a_code_body() {
    let mut r = Rig::new(&[(code(), "x"), (Kind::Para, "p")]);
    r.at(0, 1);
    r.ed.delete(&mut r.doc, false, Unit::Grapheme);
    assert_eq!(r.texts(), ["x", "p"]);
    r.at(1, 0);
    r.back();
    assert_eq!(
        (r.texts(), r.ed.head),
        (["x", "p"].map(String::from).to_vec(), at(0, 1)),
        "backspace from below enters the block"
    );
    r.at(0, 0);
    r.back();
    assert_eq!(
        r.kinds()[0],
        Kind::Para,
        "at its start a code block becomes a paragraph"
    );
    let mut r = Rig::new(&[(code(), "")]);
    r.back();
    assert_eq!(r.kinds(), [Kind::Para]);
}

#[test]
fn a_typed_marker_stays_text_until_the_space_converts_the_node_and_undo_gives_the_text_back() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("##");
    assert_eq!(
        (r.kinds(), r.texts()),
        ([Kind::Para].to_vec(), vec!["##".to_string()])
    );
    r.typ(" ");
    assert_eq!(
        (r.kinds(), r.texts(), r.ed.head),
        ([Kind::Heading(2)].to_vec(), vec![String::new()], at(0, 0))
    );
    r.typ("x");
    r.undo();
    assert_eq!(
        (r.kinds(), r.texts()),
        ([Kind::Heading(2)].to_vec(), vec![String::new()]),
        "typing after the rule is its own step"
    );
    r.undo();
    assert_eq!(
        (r.kinds(), r.texts()),
        ([Kind::Para].to_vec(), vec!["## ".to_string()]),
        "one undo restores the text as typed"
    );
    r.undo();
    assert_eq!(r.texts(), [""], "one more removes the typed characters");
    r.redo();
    assert_eq!(r.texts(), ["## "]);
}

#[test]
fn input_rules_fire_in_plain_paragraphs_and_bullets_only() {
    let mut r = Rig::new(&[(Kind::Heading(1), "")]);
    r.typ("- ");
    assert_eq!(
        (r.kinds(), r.texts()),
        ([Kind::Heading(1)].to_vec(), vec!["- ".to_string()]),
        "a block marker in a heading is text"
    );
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("a # ");
    assert_eq!(r.kinds(), [Kind::Para], "a marker mid-text is text");
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("- [ ] ");
    assert_eq!(
        (r.kinds(), r.texts()),
        (
            [Kind::Task {
                level: 0,
                checked: false
            }]
            .to_vec(),
            vec![String::new()]
        )
    );
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("1. > ");
    assert_eq!(
        r.kinds(),
        [Kind::Ordered { level: 0, start: 1 }],
        "one rule per node"
    );
}

#[test]
fn closing_a_mark_turns_the_text_into_bold_and_typing_goes_on_plain() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("a **bo");
    r.typ("ld**");
    let n = &r.doc.nodes(r.id)[0];
    assert_eq!(
        (
            n.text.as_str(),
            n.marks.iter().map(|m| (m.0, m.1.bold)).collect::<Vec<_>>(),
            r.ed.head
        ),
        ("a bold", vec![(2, false), (4, true)], at(0, 6))
    );
    r.typ("!");
    assert!(
        !r.doc.nodes(r.id)[0].marks.last().unwrap().1.bold,
        "the caret left the bold"
    );
    r.undo();
    r.undo();
    assert_eq!(r.texts(), ["a **bold**"], "undo restores the markers");
}

#[test]
fn closing_a_dollar_makes_an_inline_formula_and_the_caret_goes_after_it() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("a $x^2$");
    let n = &r.doc.nodes(r.id)[0];
    assert_eq!(
        (n.text.as_str(), n.objects.clone(), r.ed.head),
        ("a \u{1}", vec![(2, "x^2".to_string())], at(0, 3))
    );
    assert!(r.ed.nested(&r.doc).is_none());
    r.undo();
    assert_eq!(r.texts(), ["a $x^2$"]);
}

#[test]
fn enter_after_a_fence_a_dollar_pair_or_dashes_converts_the_node() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("```rust");
    r.enter();
    assert_eq!(
        (r.kinds(), r.texts(), r.ed.head),
        (
            [Kind::Code {
                lang: "rust".into()
            }]
            .to_vec(),
            vec![String::new()],
            at(0, 0)
        )
    );
    let mut r = Rig::new(&[(Kind::Para, "```mermaid")]);
    r.enter();
    assert_eq!(r.kinds(), [Kind::Mermaid]);
    let mut r = Rig::new(&[(Kind::Para, "$$")]);
    r.enter();
    assert_eq!(
        (r.kinds(), r.texts()),
        ([Kind::Math].to_vec(), vec![String::new()])
    );
    assert!(
        r.ed.nested(&r.doc).is_some(),
        "the caret on the new formula opens it"
    );
    let mut r = Rig::new(&[(Kind::Para, "---")]);
    r.enter();
    assert_eq!(
        (r.kinds(), r.ed.head),
        ([Kind::Rule, Kind::Para].to_vec(), at(1, 0))
    );
    let mut r = Rig::new(&[(Kind::Para, "a---")]);
    r.enter();
    assert_eq!(r.kinds(), [Kind::Para, Kind::Para]);
}

#[test]
fn a_code_body_keeps_its_indent_leaves_after_two_blank_lines_and_tabs_its_lines() {
    let mut r = Rig::new(&[(code(), "  a")]);
    r.enter();
    r.typ("b");
    assert_eq!(r.texts(), ["  a\n  b"]);
    r.enter();
    r.enter();
    r.enter();
    assert_eq!(
        (r.texts(), r.kinds().len(), r.ed.head),
        (["  a\n  b", ""].map(String::from).to_vec(), 2, at(1, 0)),
        "three in a row leave and drop the blank lines"
    );
    r.back();
    assert_eq!(
        r.ed.head,
        at(0, 7),
        "backspace from the paragraph below goes back into the code"
    );
    r.sel(at(0, 0), at(0, 7));
    r.ed.tab(&mut r.doc, false);
    assert_eq!(
        (r.texts()[0].as_str(), r.ed.sel()),
        ("    a\n    b", (at(0, 2), at(0, 11)))
    );
    r.ed.tab(&mut r.doc, true);
    r.ed.tab(&mut r.doc, true);
    r.ed.tab(&mut r.doc, true);
    assert_eq!(r.texts()[0], "a\nb");
    r.at(0, 0);
    r.ed.exit_block(&mut r.doc);
    assert_eq!(r.ed.head, at(1, 0));
}

#[test]
fn plain_paste_keeps_markdown_syntax_literal() {
    let mut r = Rig::new(&[(code(), ""), (Kind::Para, "")]);
    r.at(0, 0);
    r.ed.paste(&mut r.doc, "# not a heading\n- x");
    assert_eq!(
        (r.kinds()[0].clone(), r.texts()[0].as_str()),
        (code(), "# not a heading\n- x")
    );
    r.at(1, 0);
    r.ed.paste(&mut r.doc, "# big\n\n- x");
    assert_eq!(&r.texts()[1..], ["# big", "", "- x"]);
}

#[test]
fn marks_toggle_on_a_range_and_off_again_and_a_collapsed_caret_stores_them() {
    let mut r = Rig::new(&[(Kind::Para, "one"), (Kind::Para, "two")]);
    r.sel(at(0, 1), at(1, 2));
    r.ed.toggle(&mut r.doc, Mark::Bold);
    r.ed.toggle(&mut r.doc, Mark::Italic);
    let bold_runs = |r: &Rig| -> Vec<Vec<(usize, bool, bool)>> {
        r.doc
            .nodes(r.id)
            .iter()
            .map(|n| {
                n.marks
                    .iter()
                    .map(|m| (m.0, m.1.bold, m.1.italic))
                    .collect()
            })
            .collect()
    };
    assert_eq!(
        bold_runs(&r),
        [
            vec![(1, false, false), (2, true, true)],
            vec![(2, true, true), (1, false, false)]
        ],
        "bold and italic are independent"
    );
    r.ed.toggle(&mut r.doc, Mark::Bold);
    assert_eq!(
        bold_runs(&r)[0],
        [(1, false, false), (2, false, true)],
        "the whole selection had it, so it is cleared"
    );
    r.ed.toggle(&mut r.doc, Mark::Bold);
    assert!(bold_runs(&r)[1][0].1, "a partly marked selection gets it");
    r.undo();
    assert!(!bold_runs(&r)[1][0].1);

    let mut r = Rig::new(&[(Kind::Para, "ab")]);
    r.ed.toggle(&mut r.doc, Mark::Bold);
    r.typ("c");
    r.ed.toggle(&mut r.doc, Mark::Bold);
    r.typ("d");
    let n = &r.doc.nodes(r.id)[0];
    assert_eq!(
        n.marks.iter().map(|m| (m.0, m.1.bold)).collect::<Vec<_>>(),
        [(2, false), (1, true), (1, false)]
    );
    r.ed.toggle(&mut r.doc, Mark::Code);
    r.ed.move_to(&mut r.doc, Dir::Left, false);
    assert!(
        !r.ed.marks.code,
        "moving the caret reseeds the stored marks"
    );
}

#[test]
fn links_are_set_from_a_selected_address_and_toggled_off() {
    let mut r = Rig::new(&[(Kind::Para, "see https://x.org now")]);
    r.sel(at(0, 4), at(0, 17));
    r.ed.link(&mut r.doc);
    let n = &r.doc.nodes(r.id)[0];
    assert_eq!(
        n.marks
            .iter()
            .map(|m| (m.0, m.1.link.is_some()))
            .collect::<Vec<_>>(),
        [(4, false), (13, true), (4, false)]
    );
    assert!(r.ed.nested(&r.doc).is_none());
    r.ed.link(&mut r.doc);
    assert!(
        r.doc.nodes(r.id)[0]
            .marks
            .iter()
            .all(|m| m.1.link.is_none())
    );

    r.sel(at(0, 0), at(0, 3));
    r.ed.link(&mut r.doc);
    let n =
        r.ed.nested(&r.doc)
            .expect("a selection that is no address asks for one");
    assert_eq!(n.text, "");
    r.ed.nested_replace(&mut r.doc, "https://y.org");
    r.ed.nested_exit(&mut r.doc);
    assert_eq!(
        r.doc.nodes(r.id)[0].marks[0],
        (
            3,
            Marks {
                link: Some("https://y.org".into()),
                ..Marks::default()
            }
        )
    );
    assert_eq!(r.ed.head, at(0, 3));
}

#[test]
fn blocks_change_kind_and_the_same_kind_again_goes_back() {
    let mut r = Rig::new(&[(bullet(), "a")]);
    r.ed.block(&mut r.doc, Kind::Heading(2));
    assert_eq!(r.kinds(), [Kind::Heading(2)]);
    r.ed.block(&mut r.doc, Kind::Heading(2));
    assert_eq!(r.kinds(), [Kind::Para]);
    r.undo();
    assert_eq!(r.kinds(), [Kind::Heading(2)]);
}

#[test]
fn typing_groups_into_one_undo_and_the_caret_follows_undo() {
    let mut r = Rig::new(&[(Kind::Para, "x")]);
    r.at(0, 1);
    r.typ("hello");
    r.back();
    assert_eq!(r.texts(), ["xhell"]);
    r.undo();
    assert_eq!(
        (r.texts(), r.ed.head),
        (vec!["x".to_string()], at(0, 1)),
        "typing and the backspace after it are one step"
    );
    r.redo();
    assert_eq!(
        (r.texts(), r.ed.head),
        (vec!["xhell".to_string()], at(0, 5))
    );
    r.enter();
    r.typ("y");
    r.undo();
    r.undo();
    assert_eq!(
        (r.texts(), r.ed.head),
        (vec!["xhell".to_string()], at(0, 5))
    );
}

fn remote(doc: &mut Document, f: impl FnOnce(&mut Document)) {
    let mut other = Document::new();
    other.apply_snapshot(&doc.encode()).unwrap();
    f(&mut other);
    doc.apply_snapshot(&other.encode()).unwrap();
}

#[test]
fn someone_elses_edit_is_not_undone_and_the_caret_stays_on_its_node() {
    let mut r = Rig::new(&[(Kind::Para, "one"), (Kind::Para, "two")]);
    r.at(1, 3);
    r.typ("!");
    let id = r.id;
    remote(&mut r.doc, |d| {
        d.insert(id, at(0, 3), "?", &Marks::default()).unwrap();
        d.insert_node(id, 0, myelin_core::node::NodeData::plain(Kind::Para, "new"))
            .unwrap();
    });
    r.relayout();
    assert_eq!(
        r.ed.head,
        at(2, 4),
        "the caret keeps its node when one is inserted above"
    );
    r.undo();
    assert_eq!(
        r.texts(),
        ["new", "one?", "two"],
        "only my typing is undone"
    );
}

#[test]
fn ime_composition_replaces_the_marked_range_until_committed() {
    let mut r = Rig::new(&[(Kind::Para, "ab")]);
    r.at(0, 1);
    r.ed.mark(&mut r.doc, None, "n", None);
    r.ed.mark(&mut r.doc, None, "ni", None);
    assert_eq!(
        (r.texts(), r.ed.marked.clone(), r.ed.head),
        (vec!["anib".to_string()], Some(1..3), at(0, 3))
    );
    r.ed.mark(&mut r.doc, None, "\u{4f60}", Some(0..3));
    assert_eq!(
        (r.texts(), r.ed.marked.clone()),
        (vec!["a\u{4f60}b".to_string()], Some(1..4))
    );
    r.ed.insert(&mut r.doc, Some(1..4), "\u{4f60}\u{597d}");
    assert_eq!(
        (r.texts(), r.ed.marked.clone(), r.ed.head),
        (vec!["a\u{4f60}\u{597d}b".to_string()], None, at(0, 7))
    );
}

fn png() -> std::sync::Arc<[u8]> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    b.extend([0; 16]);
    b.into()
}

#[test]
fn pasted_images_become_blob_figures_with_a_paragraph_after_and_other_bytes_are_ignored() {
    let mut r = Rig::new(&[(Kind::Para, "ab")]);
    r.at(0, 1);
    r.ed.paste_image(&mut r.doc, "my [pic]", png());
    let kinds = r.kinds();
    assert_eq!(
        (kinds.len(), r.texts()[0].as_str(), r.texts()[2].as_str()),
        (3, "a", "b"),
        "the paragraph is split around the figure"
    );
    let Kind::Figure { src, alt, .. } = &kinds[1] else {
        panic!("{kinds:?}")
    };
    let id = src.strip_prefix("blob:").unwrap();
    assert!(r.doc.blobs.get(id).is_some());
    assert_eq!(alt, "my pic");
    assert_eq!(r.ed.head, at(2, 0));
    let before = r.kinds();
    r.ed.paste_image(&mut r.doc, "x", vec![1, 2, 3].into());
    assert_eq!(r.kinds(), before);
    r.undo();
    assert_eq!(r.texts(), ["ab"]);
}

#[test]
fn a_page_ending_on_a_picture_always_has_a_way_to_go_on() {
    let mut r = Rig::new(&[(Kind::Para, "a"), (fig(), "")]);
    assert_eq!(r.ed.head, at(1, 0));
    r.ed.move_to(&mut r.doc, Dir::Down, false);
    assert_eq!((r.kinds().len(), r.ed.head), (3, at(2, 0)));
    r.typ("z");
    assert_eq!(r.texts(), ["a", "", "z"]);
    let mut r = Rig::new(&[(Kind::Para, "a"), (Kind::Rule, "")]);
    r.enter();
    assert_eq!(
        (r.kinds(), r.ed.head),
        ([Kind::Para, Kind::Rule, Kind::Para].to_vec(), at(2, 0))
    );
    let mut r = Rig::new(&[(Kind::Para, "a"), (Kind::Rule, "")]);
    r.typ("q");
    assert_eq!(
        (r.texts(), r.ed.head),
        (["a", "", "q"].map(String::from).to_vec(), at(2, 1)),
        "typing on a rule goes into a paragraph after it"
    );
}

#[test]
fn copy_inside_code_preserves_literal_text_and_whitespace() {
    let code = "  let s = \"λ`x`\";\n  next();\n";
    let mut r = Rig::new(&[
        (
            Kind::Code {
                lang: "rust".into(),
            },
            code,
        ),
        (Kind::Para, "after"),
    ]);
    r.sel(at(0, 0), at(0, code.len()));
    assert_eq!(r.ed.selected(&r.doc).unwrap().text().unwrap(), code);
    r.sel(at(0, code.len() - 1), at(0, 2));
    assert_eq!(
        r.ed.selected(&r.doc).unwrap().text().unwrap(),
        &code[2..code.len() - 1]
    );
    r.sel(at(0, 0), at(1, 5));
    assert_eq!(
        r.ed.selected(&r.doc).unwrap().text().unwrap(),
        format!("{code}\nafter")
    );
}

#[test]
fn a_rule_survives_copy_without_plain_text() {
    let mut r = Rig::new(&[(Kind::Rule, ""), (Kind::Para, "")]);
    r.sel(at(0, 0), at(1, 0));
    let item = r.ed.selected(&r.doc).unwrap();
    assert_eq!(item.text(), None);
    r.at(1, 0);
    r.ed.paste_clipboard(&mut r.doc, &item);
    assert_eq!(r.kinds()[1], Kind::Rule);
}

#[test]
fn rich_clipboard_uses_plain_text_in_code_and_when_metadata_is_stale() {
    let mut r = Rig::new(&[
        (Kind::Heading(2), "**literal**"),
        (code(), ""),
        (Kind::Para, ""),
    ]);
    r.sel(at(0, 0), at(0, 11));
    let item = r.ed.selected(&r.doc).unwrap();
    r.at(1, 0);
    r.ed.paste_clipboard(&mut r.doc, &item);
    assert_eq!(r.texts()[1], "**literal**");
    let stale = gpui::ClipboardItem::new_string_with_metadata(
        "# new".into(),
        item.metadata().unwrap().clone(),
    );
    r.at(2, 0);
    r.ed.paste_clipboard(&mut r.doc, &stale);
    assert_eq!(r.texts()[2], "# new");
    assert_eq!(r.kinds()[2], Kind::Para);
}

#[test]
fn copy_and_paste_round_trip_marks_kinds_and_tables_across_nodes() {
    let mut r = Rig::new(&[
        (Kind::Heading(2), "head"),
        (Kind::Para, "a b c"),
        (bullet(), "item"),
    ]);
    r.sel(at(1, 2), at(1, 3));
    r.ed.toggle(&mut r.doc, Mark::Bold);
    r.doc.insert_table(r.id, 2, 1, 2).unwrap();
    let Kind::Table(t) = r.kinds()[2].clone() else {
        panic!()
    };
    r.doc
        .edit_table_cell(r.id, 2, 1, &t.columns[0], 0..0, "cell")
        .unwrap();
    r.relayout();
    r.sel(at(0, 0), at(3, 4));
    let item = r.ed.selected(&r.doc).unwrap();
    let text = item.text().unwrap();
    assert_eq!(text, "head\na b c\n\t\ncell\t\nitem");
    r.doc
        .insert_node(r.id, 4, myelin_core::node::NodeData::new(Kind::Para))
        .unwrap();
    let n = r.doc.nodes(r.id).len();
    r.sel(at(4, 0), at(4, 0));
    r.ed.paste_clipboard(&mut r.doc, &item);
    let nodes = r.doc.nodes(r.id);
    assert!(nodes.len() > n + 2);
    let copies: Vec<_> = nodes
        .iter()
        .filter(|x| x.kind == Kind::Heading(2))
        .collect();
    assert_eq!(copies.len(), 2);
    assert!(
        nodes
            .iter()
            .filter(|x| x.text == "a b c")
            .all(|x| x.marks.iter().any(|m| m.1.bold))
    );
    assert_eq!(
        nodes
            .iter()
            .filter(|x| matches!(x.kind, Kind::Table(_)))
            .count(),
        2
    );
    r.undo();
    assert_eq!(r.doc.nodes(r.id).len(), n);
}

#[test]
fn deleting_and_pasting_across_nodes_makes_valid_edits_and_a_caret_that_rests() {
    let items = [
        (Kind::Para, "ab"),
        (Kind::Heading(1), "cd"),
        (fig(), ""),
        (Kind::Para, "ef"),
        (bullet(), "gh"),
    ];
    for a in 0..5usize {
        for b in a..5usize {
            let mut r = Rig::new(&items);
            let end = |n: usize| {
                if matches!(items[n].0, Kind::Figure { .. }) {
                    0
                } else {
                    1
                }
            };
            r.sel(at(a, 0), at(b, end(b)));
            r.ed.delete(&mut r.doc, true, Unit::Grapheme);
            let h = r.ed.head;
            assert!(
                h.node < r.kinds().len() && h.at <= r.doc.nodes(r.id)[h.node].text.len(),
                "{a}..{b}: {h:?}"
            );
            r.typ("x");
            r.ed.paste(&mut r.doc, "p *q*");
            r.undo();
            r.undo();
        }
    }
}

#[test]
fn typing_in_a_big_page_reshapes_only_the_node_typed_in() {
    use common::{G, Mono};
    use editor::blocks::page::{
        layout::{ShapeCache, ShapedLine, Shaper, layout_gaps},
        para::Style,
    };
    use std::cell::Cell;
    struct Count(Cell<usize>);
    impl Shaper for Count {
        fn shape(
            &self,
            t: &str,
            r: &[(usize, Style)],
            s: f32,
            h: f32,
            w: f32,
        ) -> Vec<ShapedLine> {
            self.0.set(self.0.get() + 1);
            Mono.shape(t, r, s, h, w)
        }
    }
    let items: Vec<_> = (0..5000)
        .map(|i| (Kind::Para, if i % 2 == 0 { "some text" } else { "more" }))
        .collect();
    let (mut doc, id) = new_page(&items);
    let mut ed = PageEdit::new(&mut doc, id, Some(at(2500, 3)));
    let (shaper, mut cache) = (Count(Cell::new(0)), ShapeCache::default());
    layout_gaps(doc.nodes(id), &G, &[], &shaper, &mut cache);
    shaper.0.take();
    for c in ["a", "b", "c"] {
        ed.insert(&mut doc, None, c);
        layout_gaps(doc.nodes(id), &G, &[], &shaper, &mut cache);
        assert_eq!(shaper.0.take(), 1);
    }
}
