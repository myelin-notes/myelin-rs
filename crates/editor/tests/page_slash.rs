mod common;

use common::Rig;
use editor::blocks::page::slash::{self, Action};
use myelin_core::node::{Kind, Pos};

fn at(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

fn open(r: &Rig) -> Option<(slash::Active, Vec<&'static slash::Item>)> {
    r.ed.slash(&r.doc)
}

fn titles(r: &Rig) -> Vec<&'static str> {
    open(r)
        .map(|(_, i)| i.iter().map(|i| i.title).collect())
        .unwrap_or_default()
}

fn pick(r: &mut Rig, title: &str) {
    let (a, items) = open(r).unwrap();
    let item = items.iter().find(|i| i.title == title).unwrap();
    r.ed.pick_slash(&mut r.doc, &a, item);
    r.relayout();
}

#[test]
fn the_menu_opens_on_a_slash_filters_by_title_and_keywords_and_closes_on_whitespace() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("/");
    assert_eq!(
        titles(&r).len(),
        slash::items().len(),
        "a bare slash lists everything"
    );
    r.typ("head");
    assert_eq!(titles(&r), ["Heading 1", "Heading 2", "Heading 3"]);
    r.typ("x");
    assert!(open(&r).is_none(), "nothing matches");
    r.back_to("/");
    r.typ(" ");
    assert!(open(&r).is_none(), "whitespace ends the query");
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("a b /co");
    let names = titles(&r);
    assert!(
        names.contains(&"Inline code") && !names.contains(&"Code block"),
        "{names:?}: after other text only inline actions apply"
    );
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("1/2");
    assert!(open(&r).is_none(), "a slash inside a word is no command");
    let mut r = Rig::new(&[(
        Kind::Code {
            lang: String::new(),
            id: None,
        },
        "",
    )]);
    r.typ("/");
    assert!(open(&r).is_none(), "not in code");
}

impl Rig {
    fn back_to(&mut self, text: &str) {
        let n = self.ed.head.node;
        let len = self.texts()[n].len();
        self.ed.select(&mut self.doc, at(n, text.len()), at(n, len));
        self.ed.delete(
            &mut self.doc,
            true,
            editor::blocks::page::input::Unit::Grapheme,
        );
    }
}

#[test]
fn a_command_retypes_the_node_and_clears_the_slash_as_one_undo_step() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("/head");
    pick(&mut r, "Heading 2");
    assert_eq!(
        (r.kinds(), r.texts(), r.ed.head),
        ([Kind::Heading(2)].to_vec(), vec![String::new()], at(0, 0))
    );
    r.undo();
    assert_eq!(
        (r.kinds(), r.texts()),
        ([Kind::Para].to_vec(), vec!["/head".to_string()])
    );

    for (query, title, kind) in [
        ("/quo", "Quote", Kind::Quote { callout: None }),
        (
            "/call",
            "Callout",
            Kind::Quote {
                callout: Some("note".into()),
            },
        ),
        ("/bul", "Bullet list", Kind::Bullet { level: 0 }),
        (
            "/num",
            "Numbered list",
            Kind::Ordered { level: 0, start: 1 },
        ),
        (
            "/chec",
            "Checklist",
            Kind::Task {
                level: 0,
                checked: false,
            },
        ),
        (
            "/code",
            "Code block",
            Kind::Code {
                lang: String::new(),
                id: None,
            },
        ),
        ("/diag", "Diagram", Kind::Mermaid),
        ("/math", "Math block", Kind::Math),
    ] {
        let mut r = Rig::new(&[(Kind::Para, "")]);
        r.typ(query);
        pick(&mut r, title);
        assert_eq!(r.kinds(), [kind], "{title}");
    }
    let mut r = Rig::new(&[(Kind::Heading(1), "")]);
    r.typ("/para");
    pick(&mut r, "Paragraph");
    assert_eq!(r.kinds(), [Kind::Para]);
}

#[test]
fn text_after_the_slash_stays_in_the_retyped_node() {
    let mut r = Rig::new(&[(Kind::Para, "tail")]);
    r.at(0, 0);
    r.typ("/h1");
    r.ed.select(&mut r.doc, at(0, 3), at(0, 3));
    pick(&mut r, "Heading 1");
    assert_eq!(
        (r.kinds(), r.texts()),
        ([Kind::Heading(1)].to_vec(), vec!["tail".to_string()])
    );
}

#[test]
fn a_table_replaces_an_empty_paragraph_and_the_caret_is_in_its_first_cell() {
    let mut r = Rig::new(&[(Kind::Para, "a"), (Kind::Para, "")]);
    r.typ("/tab");
    pick(&mut r, "Table");
    let kinds = r.kinds();
    assert!(
        matches!(&kinds[1], Kind::Table(t) if t.columns.len() == 2 && t.rows.len() == 1),
        "{kinds:?}"
    );
    assert_eq!(
        (
            kinds.len(),
            r.ed.cell.as_ref().map(|c| (c.node, c.row, c.col))
        ),
        (2, Some((1, 0, 0)))
    );
    r.undo();
    assert_eq!(
        (r.kinds(), r.texts()),
        (
            [Kind::Para, Kind::Para].to_vec(),
            ["a", "/tab"].map(String::from).to_vec()
        )
    );
}

#[test]
fn page_break_image_and_inline_commands() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("/page");
    pick(&mut r, "Page break");
    assert_eq!(
        (r.kinds(), r.ed.head),
        ([Kind::Break, Kind::Para].to_vec(), at(1, 0))
    );

    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("/imag");
    pick(&mut r, "Image");
    assert!(
        matches!(r.kinds()[0], Kind::Figure { .. }) && r.ed.nested(&r.doc).is_some(),
        "the new figure opens to be filled in"
    );

    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("x /bol");
    pick(&mut r, "Bold");
    r.typ("y");
    let n = &r.doc.nodes(r.id)[0];
    assert_eq!(
        (
            n.text.as_str(),
            n.marks.iter().map(|m| (m.0, m.1.bold)).collect::<Vec<_>>()
        ),
        ("x y", vec![(2, false), (1, true)]),
        "typing goes on with the mark"
    );

    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("/link");
    pick(&mut r, "Link");
    assert_eq!(
        (r.texts(), r.ed.nested(&r.doc).map(|n| n.text)),
        (vec!["link".to_string()], Some(String::new())),
        "the placeholder text is selected and asks for an address"
    );
}

#[test]
fn dates_insert_text_and_the_formatter_is_a_calendar() {
    assert_eq!(slash::date_text(0, 0, false), "January 1, 1970");
    assert_eq!(
        slash::date_text(86_400 * 59 + 3600 * 13 + 60 * 7, 1, true),
        "March 2, 1970 at 13:07 UTC"
    );
    assert_eq!(slash::date_text(951_782_400, 0, false), "February 29, 2000");
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("/tod");
    pick(&mut r, "Today");
    assert!(r.texts()[0].contains(", 20"), "{:?}", r.texts());
    assert!(matches!(
        slash::items()
            .iter()
            .find(|i| i.title == "Today")
            .unwrap()
            .action,
        Action::Date(0, false)
    ));
}

#[test]
fn escape_dismisses_the_menu_until_another_slash() {
    let mut r = Rig::new(&[(Kind::Para, "")]);
    r.typ("/he");
    r.ed.dismiss_slash(&r.doc);
    assert!(open(&r).is_none());
    r.typ("a");
    assert!(
        open(&r).is_none(),
        "still dismissed while typing in the same slash"
    );
    r.typ(" /");
    assert!(open(&r).is_some(), "a new slash opens it again");
}
