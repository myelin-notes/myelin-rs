mod common;

use common::new_page;
use myelin_core::{
    block::{AudioSource, BlockKind, ImageBlock, sha256_hex},
    doc::{CanvasStyleEdit, CanvasTile, Document, ElementHandle, LinkTarget},
    extract::{media_references, note_links, search_text, update_media_references},
    node::{InlineObject, Kind, MarkEdit, NodeData, OBJECT, Pos},
    table::{CellData, Table},
};

fn link(title: &str) -> InlineObject {
    InlineObject::NoteLink {
        title: title.into(),
        note_id: Some("target".into()),
        page_frame_id: None,
    }
}

/// `text` with each `@` standing for the next of `inline`.
fn rich(kind: Kind, text: &str, inline: Vec<InlineObject>) -> NodeData {
    let offsets: Vec<_> = text.match_indices('@').map(|m| m.0).collect();
    let mut data = NodeData::plain(kind, &text.replace('@', &OBJECT.to_string()));
    data.inline = offsets.into_iter().zip(inline).collect();
    data
}

#[test]
fn links_carry_the_snippet_of_their_own_block() {
    let (mut d, page) = new_page(&["unrelated"]);
    let paragraph = rich(
        Kind::Para,
        "Read  @@next @",
        vec![
            link("Folder/A\\#1#Draft"),
            InlineObject::HardBreak,
            link("Folder/Target| my alias "),
        ],
    );
    d.insert_node(page, 1, paragraph).unwrap();
    let mut cell = CellData::new(1, 0);
    let code = || Kind::Code {
        lang: String::new(),
        id: None,
    };
    cell.breaks = vec![(5, Kind::Para), (12, code())];
    cell.inline = vec![(11, link("InCell")), (18, link("InCellCode"))];
    let table = Table {
        columns: vec!["a".into()],
        align: vec![Default::default()],
        header: vec!["head".into()],
        rows: vec![vec![format!("first\nCell {OBJECT}\ncode {OBJECT}")]],
        col_style: vec![Default::default()],
        cells: vec![cell],
        ..Table::default()
    };
    d.insert_node(page, 2, NodeData::new(Kind::Table(Box::new(table))))
        .unwrap();
    let figure = Kind::Figure {
        src: "https://a.b/c.png".into(),
        alt: String::new(),
        width: None,
        aspect: None,
        caption: Box::new(rich(Kind::Para, "Caption @", vec![link("InCaption")])),
    };
    d.insert_node(page, 3, NodeData::new(figure)).unwrap();
    d.insert_node(page, 4, rich(code(), "[[Code]] @", vec![link("InCode")]))
        .unwrap();
    let long = format!("{}@", "é".repeat(200));
    d.insert_node(page, 5, rich(Kind::Para, &long, vec![link("Long")]))
        .unwrap();
    d.insert_node(page, 6, rich(Kind::Para, "@", vec![link("")]))
        .unwrap();

    let found: Vec<_> = note_links(&d)
        .into_iter()
        .map(|l| {
            assert_eq!(l.frame, page);
            assert_eq!(l.note_id.as_deref(), Some("target"));
            (l.title, l.snippet)
        })
        .collect();
    let truncated = format!("{}...", "é".repeat(177));
    let paragraph = "Read Folder/A#1 › Draft next my alias";
    let expected = [
        ("Folder/A\\#1#Draft", paragraph),
        ("Folder/Target| my alias ", paragraph),
        ("InCell", "Cell InCell"),
        ("InCaption", "Caption InCaption"),
        ("Long", truncated.as_str()),
    ];
    assert_eq!(found, expected.map(|(t, s)| (t.to_string(), s.to_string())));
}

#[test]
fn search_text_groups_by_element_and_keeps_removed_pages_and_hidden_layers() {
    let (mut d, page) = new_page(&["alpha"]);
    let mut formula = rich(Kind::Para, "see@now@", vec![link("Hidden title")]);
    formula.inline[0].0 = 3;
    formula.objects = vec![(7, "x^2".into())];
    formula.inline.truncate(1);
    d.insert_node(page, 1, formula).unwrap();
    let layer = d.add_layer();
    let pdf = d.blobs.insert(b"pdf".to_vec().into());
    let kind = BlockKind::Pdf {
        blob: pdf,
        pages: vec![[1.0, 1.0], [1.0, 1.0]],
    };
    let pdf = d.add_block(layer, [0.0, 0.0, 10.0, 20.0], kind).unwrap();
    let pages = d.pdf_original_pages(pdf).unwrap();
    assert!(d.set_pdf_extracted_text(
        pdf,
        &[
            (pages[0].id, "one\npage".into()),
            (pages[1].id, "two".into())
        ]
    ));
    assert!(d.remove_pdf_page(pdf, pages[0].id));
    d.set_visible(layer, false);

    assert_eq!(search_text(&d), "alpha see now x^2\n\none page\n\ntwo");
}

fn image(d: &mut Document, bytes: &[u8]) {
    let layer = d.layers()[0].id;
    let blob = d.blobs.insert(bytes.to_vec().into());
    let kind = BlockKind::Image(ImageBlock {
        blob,
        source_size: [1, 1],
        crop: [0.0, 0.0, 1.0, 1.0],
        source_url: None,
    });
    d.add_block(layer, [0.0, 0.0, 1.0, 1.0], kind).unwrap();
}

#[test]
fn media_is_found_in_every_holder_and_in_pending_updates() {
    let mut d = Document::new();
    let layer = d.add_layer();
    image(&mut d, b"image");
    let pdf = d.blobs.insert(b"pdf".to_vec().into());
    let kind = BlockKind::Pdf {
        blob: pdf,
        pages: vec![[1.0, 1.0]],
    };
    d.add_block(layer, [0.0, 0.0, 10.0, 10.0], kind).unwrap();
    let empty = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    let audio = d.add_block(layer, [0.0, 0.0, 280.0, 64.0], empty).unwrap();
    let blob = d.blobs.insert(b"audio".to_vec().into());
    let source = AudioSource {
        blob,
        codec: "encoded".into(),
        mime_type: "audio/mpeg".into(),
        file_name: "memo.mp3".into(),
        duration: 1.0,
    };
    assert!(d.set_audio_source(audio, source));
    let tile = d.blobs.insert(b"tile".to_vec().into());
    assert!(
        d.edit_canvas_style(CanvasStyleEdit::Tile(Some(Some(CanvasTile {
            blob: tile,
            world_size: [8.0, 8.0],
        }))))
    );
    let mut behind = Document::load(&d.encode()).unwrap();
    image(&mut d, b"never delivered");
    let state = d.state_vector();
    image(&mut d, b"pending");
    let delta = d.update_since(&state);
    behind.apply_remote(&delta).unwrap();

    let hashes = |names: &[&str]| names.iter().map(|n| sha256_hex(n.as_bytes())).collect();
    assert_eq!(
        media_references(&behind.encode()).unwrap(),
        hashes(&["image", "pdf", "audio", "tile", "pending"])
    );
    assert_eq!(
        update_media_references(&delta).unwrap(),
        hashes(&["pending"])
    );
    assert!(media_references(&delta).is_err());
}

#[test]
fn renaming_a_note_retitles_its_links_everywhere_in_a_locked_page() {
    let (mut d, page) = new_page(&["unrelated"]);
    let other = InlineObject::NoteLink {
        title: "Other".into(),
        note_id: Some("other".into()),
        page_frame_id: None,
    };
    d.insert_node(
        page,
        1,
        rich(
            Kind::Para,
            "é @ and @ and @",
            vec![link("Old"), other, link("Old|x")],
        ),
    )
    .unwrap();
    d.set_marks(
        page,
        Pos { node: 1, at: 0 },
        Pos { node: 1, at: 6 },
        &MarkEdit::Bold(true),
    );
    let mut cell = CellData::new(1, 0);
    cell.inline = vec![(0, link("Old"))];
    let table = Table {
        columns: vec!["a".into()],
        align: vec![Default::default()],
        header: vec!["head".into()],
        rows: vec![vec![OBJECT.to_string()]],
        col_style: vec![Default::default()],
        cells: vec![cell],
        ..Table::default()
    };
    d.insert_node(page, 2, NodeData::new(Kind::Table(Box::new(table))))
        .unwrap();
    assert!(d.set_locked(&ElementHandle::Block(page), true));
    let marks = |d: &Document| d.nodes(page)[1].marks.clone();
    let before = marks(&d);

    let count = d.change_links(|link| {
        (link.note_id.as_deref() == Some("target")).then(|| LinkTarget {
            title: link.title.replace("Old", "New"),
            ..link.clone()
        })
    });
    assert_eq!(count, 3);
    let titles = |d: &Document| {
        note_links(d)
            .into_iter()
            .map(|l| l.title)
            .collect::<Vec<_>>()
    };
    assert_eq!(titles(&d), ["New", "Other", "New|x", "New"]);
    assert_eq!(marks(&d), before);
    assert_eq!(titles(&Document::load(&d.encode()).unwrap()), titles(&d));
    assert_eq!(d.change_links(|link| Some(link.clone())), 0);
}
