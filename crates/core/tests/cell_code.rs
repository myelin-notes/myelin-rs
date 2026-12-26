use myelin_core::{
    block::{BlockId, BlockKind, Id, Page},
    code::{self, CodeAt},
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
    table::Table,
};
use yrs::{Any, Map, Out, ReadTxn, Text, Transact, Update, updates::decoder::Decode};

fn code(lang: &str) -> Kind {
    Kind::Code {
        lang: lang.into(),
        id: None,
    }
}

/// A page with a 2x2 table; cell (1, 0) holds a paragraph, then two bash blocks.
fn start() -> (Document, BlockId, String) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 600., 800.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_table(page, 0, 1, 2).unwrap();
    let col = table(&d, page).columns[0].clone();
    d.edit_table_cell(page, 0, 1, &col, 0..0, "intro");
    d.split_table_cell(page, 0, 1, &col, 5, &code("bash"));
    d.edit_table_cell(page, 0, 1, &col, 6..6, "one");
    d.split_table_cell(page, 0, 1, &col, 9, &code("bash"));
    d.edit_table_cell(page, 0, 1, &col, 10..10, "two");
    (d, page, col)
}

fn table(d: &Document, page: BlockId) -> &Table {
    let Some(Kind::Table(t)) = d
        .nodes(page)
        .iter()
        .map(|n| &n.kind)
        .find(|k| matches!(k, Kind::Table(_)))
    else {
        panic!("table")
    };
    t
}

/// The ids of every cell code block in document order.
fn ids(d: &Document, page: BlockId) -> Vec<Option<Id>> {
    table(d, page).code_blocks().map(|c| c.id).collect()
}

/// Sends `to` only what `f` added to `from`.
fn replicate(from: &mut Document, to: &mut Document, f: impl FnOnce(&mut Document)) {
    let before = from.session(Document::FORMAT).unwrap().state_vector();
    f(from);
    let update = from
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&before);
    to.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
}

#[test]
fn an_id_is_minted_once_and_reaches_a_reload_and_a_replica() {
    let (mut d, page, col) = start();
    let mut peer = Document::load(&d.encode()).unwrap();
    let mut ids_made = Vec::new();
    replicate(&mut d, &mut peer, |d| {
        for at in [6, 10] {
            ids_made.push(d.identify_table_cell_code(page, 0, 1, &col, at));
        }
    });
    assert!(ids_made.iter().all(Option::is_some) && ids_made[0] != ids_made[1]);
    for copy in [&d, &peer, &Document::load(&d.encode()).unwrap()] {
        assert_eq!(ids(copy, page), ids_made);
        assert_eq!(table(copy, page).cell(1, 0), Some("intro\none\ntwo"));
    }
    let before = d.encode();
    assert_eq!(d.identify_table_cell_code(page, 0, 1, &col, 7), ids_made[0]);
    assert_eq!(d.identify_table_cell_code(page, 0, 1, &col, 0), None);
    assert_eq!(d.encode(), before, "nothing is written again");
}

#[test]
fn the_id_lasts_as_long_as_the_block_is_code() {
    let (mut d, page, col) = start();
    d.enable_canvas_history();
    d.page_undo_boundary(page);
    let first = d.identify_table_cell_code(page, 0, 1, &col, 6);
    d.page_undo_boundary(page);
    let second = d.identify_table_cell_code(page, 0, 1, &col, 10);
    let both = vec![first, second];

    d.set_table_cell_kind(page, 0, 1, &col, 6, &code("python"));
    d.set_table_cell_kind(page, 0, 1, &col, 10, &code(""));
    d.edit_table_cell(page, 0, 1, &col, 6..6, "typed ");
    d.table_add_row(page, 0, 0);
    d.table_add_col(page, 0, 0);
    d.table_move_row(page, 0, 2, 0);
    d.table_move_col(page, 0, &col, 0);
    assert_eq!(ids(&d, page), both);

    // Splitting leaves the id with the first half, and joining the halves keeps it.
    d.split_table_cell(page, 0, 0, &col, 8, &code("python"));
    assert_eq!(ids(&d, page), [first, None, second]);
    d.edit_table_cell(page, 0, 0, &col, 8..9, "");
    assert_eq!(ids(&d, page), both);
    assert_eq!(ids(&Document::load(&d.encode()).unwrap(), page), both);

    d.page_undo_boundary(page);
    d.set_table_cell_kind(page, 0, 0, &col, 6, &Kind::Math);
    d.set_table_cell_kind(page, 0, 0, &col, 6, &code("bash"));
    assert_eq!(ids(&d, page), [None, second]);
    d.page_undo_boundary(page);
    assert!(d.page_undo(page, false));
    assert_eq!(ids(&d, page), both, "undo of the kind change");
    assert!(d.page_undo(page, true));
    assert_eq!(ids(&d, page), [None, second]);

    d.clear_table_cells(page, 0, &[(0, 0)]);
    assert!(ids(&d, page).is_empty());
}

#[test]
fn undo_and_redo_of_the_first_run_take_the_id_with_them() {
    let (mut d, page, col) = start();
    d.enable_canvas_history();
    d.page_undo_boundary(page);
    let id = d.identify_table_cell_code(page, 0, 1, &col, 10);
    assert!(d.page_undo(page, false));
    assert_eq!(ids(&d, page), [None, None]);
    assert_eq!(table(&d, page).cell(1, 0), Some("intro\none\ntwo"));
    assert!(d.page_undo(page, true));
    assert_eq!(ids(&d, page), [None, id]);
}

#[test]
fn a_repeated_id_names_the_first_block_in_document_order() {
    let (mut d, page, col) = start();
    let id = d.identify_table_cell_code(page, 0, 1, &col, 10).unwrap();
    let copied = table(&d, page).blocks(1, 0).pop().unwrap();
    let other = table(&d, page).columns[1].clone();
    d.replace_table_cell(page, 0, 0, &other, 0..0, &[copied])
        .unwrap();
    assert_eq!(ids(&d, page), [Some(id), None, Some(id)]);
    let found = |d: &Document| code::find(d.nodes(page), id).unwrap();
    let at = |row, col, at| CodeAt {
        node: 0,
        cell: Some((row, col, at)),
    };
    assert_eq!(found(&d), at(0, 1, 0));
    assert_eq!(found(&Document::load(&d.encode()).unwrap()), at(0, 1, 0));
    // Each copy still runs what precedes its own place.
    let source = |at| code::concat(d.nodes(page), at).unwrap().1;
    assert_eq!(source(at(0, 1, 0)), "two");
    assert_eq!(source(at(1, 0, 10)), "two\none\ntwo");
}

#[test]
fn nodes_and_cells_run_together_in_document_order() {
    let (mut d, page, _) = start();
    d.insert_node(page, 0, NodeData::plain(code("sh"), "before"));
    d.insert_node(page, 2, NodeData::plain(code("bash"), "after"));
    d.insert_node(page, 3, NodeData::plain(code("python"), "skip"));
    let nodes = d.nodes(page);
    let cell = CodeAt {
        node: 1,
        cell: Some((1, 0, 6)),
    };
    assert_eq!(code::concat(nodes, cell).unwrap().1, "before\none");
    assert_eq!(code::concat(nodes, 2).unwrap().1, "before\none\ntwo\nafter");
}

fn meet(a: &mut Document, b: &mut Document) {
    let (ua, ub) = (a.encode(), b.encode());
    a.apply_snapshot(&ub).unwrap();
    b.apply_snapshot(&ua).unwrap();
}

#[test]
fn peers_running_one_block_at_once_converge() {
    let (mut a, page, col) = start();
    a.set_table_cell_kind(page, 0, 0, &col, 0, &code("bash"));
    a.edit_table_cell(page, 0, 0, &col, 0..0, "head");
    let mut b = Document::load(&a.encode()).unwrap();
    let blocks = |d: &Document| table(d, page).blocks(1, 0).len();

    // First and later blocks alike: one of the two ids wins and no block is added.
    for (row, at) in [(0, 0), (1, 6)] {
        let mine = a.identify_table_cell_code(page, 0, row, &col, at);
        let theirs = b.identify_table_cell_code(page, 0, row, &col, at);
        meet(&mut a, &mut b);
        assert_eq!(table(&a, page), table(&b, page));
        let id = table(&a, page)
            .code_blocks()
            .find(|c| c.row == row)
            .unwrap()
            .id;
        assert!([mine, theirs].contains(&id));
    }
    assert_eq!(table(&a, page).cell(0, 0), Some("head"));
    assert_eq!(blocks(&a), 3);

    // Typing at the start of a block stays in it while the other peer runs it.
    a.identify_table_cell_code(page, 0, 1, &col, 10);
    b.edit_table_cell(page, 0, 1, &col, 10..10, "new ");
    meet(&mut a, &mut b);
    assert_eq!(table(&a, page).cell(1, 0), Some("intro\none\nnew two"));
    assert_eq!(table(&b, page), table(&a, page));
}

fn task(checked: bool) -> Kind {
    Kind::Task { level: 0, checked }
}

/// One cell of `blocks` task blocks with `text` in each.
fn checklist(blocks: usize, text: &str) -> (Document, BlockId, String) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 600., 800.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_table(page, 0, 0, 1).unwrap();
    let col = table(&d, page).columns[0].clone();
    d.set_table_cell_kind(page, 0, 0, &col, 0, &task(false));
    d.edit_table_cell(page, 0, 0, &col, 0..0, text);
    for i in 1..blocks {
        let end = table(&d, page).cell(0, 0).unwrap().len();
        d.split_table_cell(page, 0, 0, &col, end, &task(false));
        d.edit_table_cell(page, 0, 0, &col, end + 1..end + 1, text);
        assert_eq!(table(&d, page).blocks(0, 0).len(), i + 1);
    }
    (d, page, col)
}

fn kinds(d: &Document, page: BlockId) -> Vec<Kind> {
    table(d, page)
        .blocks(0, 0)
        .into_iter()
        .map(|b| b.kind)
        .collect()
}

#[test]
fn ticks_from_two_devices_add_no_block_and_keep_each_other() {
    // Empty blocks put the embeds side by side, where one peer's formatting meets the other's.
    for text in ["x", ""] {
        for round in 0..16 {
            let (mut a, page, col) = checklist(4, text);
            let mut b = Document::load(&a.encode()).unwrap();
            let start = |i: usize| i * (text.len() + 1);
            a.set_table_cell_kind(page, 0, 0, &col, start(1), &task(true));
            b.set_table_cell_kind(page, 0, 0, &col, start(1), &task(true));
            a.set_table_cell_kind(page, 0, 0, &col, start(2), &task(true));
            meet(&mut a, &mut b);
            let want = [false, true, true, false].map(task);
            assert_eq!(kinds(&a, page), want, "{text:?} {round}");
            assert_eq!(kinds(&b, page), want);

            // Neighbours ticked apart.
            a.set_table_cell_kind(page, 0, 0, &col, start(2), &task(false));
            b.set_table_cell_kind(page, 0, 0, &col, start(3), &task(true));
            meet(&mut a, &mut b);
            let want = [false, true, false, true].map(task);
            assert_eq!(kinds(&a, page), want, "{text:?} {round}");
            assert_eq!(kinds(&b, page), want);
        }
    }
}

#[test]
fn a_new_block_beside_a_changed_one_keeps_its_own_kind() {
    for round in 0..16 {
        let (mut a, page, col) = checklist(2, "");
        let mut b = Document::load(&a.encode()).unwrap();
        let mut c = Document::load(&a.encode()).unwrap();
        a.enable_canvas_history();
        a.page_undo_boundary(page);
        a.set_table_cell_kind(page, 0, 0, &col, 1, &task(true));
        // Two peers add a block right after it and type, while it is being changed.
        b.split_table_cell(page, 0, 0, &col, 1, &Kind::Para);
        b.edit_table_cell(page, 0, 0, &col, 2..2, "after");
        c.edit_table_cell(page, 0, 0, &col, 1..1, "in");
        c.split_table_cell(page, 0, 0, &col, 1, &code("sh"));
        meet(&mut a, &mut b);
        meet(&mut a, &mut c);
        meet(&mut b, &mut c);
        meet(&mut a, &mut b);
        let got = kinds(&a, page);
        assert_eq!(got.len(), 4, "round {round}");
        assert_eq!(
            got.iter().filter(|k| **k == task(true)).count(),
            1,
            "{got:?}"
        );
        assert!(
            got.contains(&Kind::Para) && got.contains(&code("sh")),
            "{got:?}"
        );
        assert_eq!(kinds(&b, page), got);
        assert_eq!(kinds(&c, page), got);

        assert!(a.page_undo(page, false));
        assert_eq!(
            kinds(&a, page).iter().filter(|k| **k == task(true)).count(),
            0
        );
        assert_eq!(kinds(&a, page).len(), 4);
        assert!(a.page_undo(page, true));
        assert_eq!(kinds(&a, page), got);
        assert_eq!(kinds(&Document::load(&a.encode()).unwrap(), page), got);
    }
}

#[test]
fn a_changed_block_survives_undo_redo_of_its_removal_and_a_layer_move() {
    let (mut d, page, col) = checklist(3, "x");
    d.enable_canvas_history();
    d.set_table_cell_kind(page, 0, 0, &col, 2, &task(true));
    d.page_undo_boundary(page);
    let ticked = [false, true, false].map(task);
    assert_eq!(kinds(&d, page), ticked);
    // Joining the ticked block to the one before removes its embed.
    d.edit_table_cell(page, 0, 0, &col, 1..2, "");
    assert_eq!(kinds(&d, page), [false, false].map(task));
    d.page_undo_boundary(page);
    assert!(d.page_undo(page, false));
    assert_eq!(kinds(&d, page), ticked);
    assert!(d.page_undo(page, true));
    assert!(d.page_undo(page, false));
    assert_eq!(kinds(&Document::load(&d.encode()).unwrap(), page), ticked);

    d.page_undo_boundary(page);
    d.set_table_cell_kind(page, 0, 0, &col, 2, &task(false));
    d.page_undo_boundary(page);
    assert!(d.page_undo(page, false));
    assert_eq!(kinds(&d, page), ticked, "undo of an untick");

    let layer = d.add_layer();
    assert!(d.move_to_layer(&ElementHandle::Block(page), layer));
    assert_eq!(kinds(&d, page), ticked);
}

/// Each run of every cell text, as (is a block embed, its `block:` attributes).
fn spilled(d: &Document) -> Vec<(bool, Vec<String>)> {
    fn walk(t: &impl ReadTxn, value: Out, out: &mut Vec<(bool, Vec<String>)>) {
        match value {
            Out::YMap(m) => m.iter(t).for_each(|(_, v)| walk(t, v, out)),
            Out::YText(x) => out.extend(x.diff(t, |_| ()).into_iter().map(|run| {
                let block =
                    matches!(&run.insert, Out::Any(Any::Map(m)) if m.contains_key("block"));
                let attrs = run.attributes.iter().flat_map(|a| a.keys());
                let keys = attrs.filter(|k| k.starts_with("block:"));
                (block, keys.map(|k| k.to_string()).collect())
            })),
            _ => {}
        }
    }
    let yd = yrs::Doc::new();
    let update = Update::decode_v1(&d.encode()[8..]).unwrap();
    yd.transact_mut().apply_update(update).unwrap();
    let buckets = yd.get_or_insert_map("buckets");
    let mut out = Vec::new();
    let t = yd.transact();
    walk(&t, Out::YMap(buckets), &mut out);
    out
}

/// How many block embeds carry their own change attribute.
fn attributes(d: &Document) -> usize {
    spilled(d)
        .iter()
        .filter(|(block, keys)| *block && !keys.is_empty())
        .count()
}

#[test]
fn text_and_blocks_added_beside_a_changed_block_take_nothing_from_it() {
    let (mut d, page, col) = checklist(3, "x");
    d.set_table_cell_kind(page, 0, 0, &col, 2, &task(true));
    // Just before the ticked block's embed, and just after it.
    d.edit_table_cell(page, 0, 0, &col, 1..1, "a");
    d.edit_table_cell(page, 0, 0, &col, 3..3, "b");
    assert_eq!(table(&d, page).cell(0, 0), Some("xa\nbx\nx"));
    d.split_table_cell(page, 0, 0, &col, 3, &Kind::Para);
    d.split_table_cell(page, 0, 0, &col, 2, &code("sh"));
    let want = [task(false), code("sh"), task(true), Kind::Para, task(false)];
    assert_eq!(kinds(&d, page), want);
    assert_eq!(attributes(&d), 1, "no other embed carries an attribute");
    let marked = table(&d, page).data(0, 0).unwrap().runs.len();
    assert_eq!(marked, 0, "the attribute is no mark");
}

#[test]
fn a_pasted_page_writes_fresh_embeds_with_the_current_kinds() {
    let (mut d, page, col) = checklist(3, "x");
    d.set_table_cell_kind(page, 0, 0, &col, 2, &task(true));
    let layer = d.layers()[0].id;
    // Typed text can end up inside the formatting; a copy leaves that behind too.
    d.edit_table_cell(page, 0, 0, &col, 2..2, "typed");
    let carrying = |d: &Document| spilled(d).iter().filter(|r| !r.1.is_empty()).count();
    let before = carrying(&d);
    assert!(before > 0);
    let clip = d.copy_elements(&[ElementHandle::Block(page)], &Default::default());
    let pasted = d.paste_elements(&clip, layer, [10., 10.]);
    let [ElementHandle::Block(copy)] = pasted[..] else {
        panic!("{pasted:?}")
    };
    assert_eq!(kinds(&d, copy), kinds(&d, page));
    assert_eq!(carrying(&d), before, "the copy has no attribute");
    d.set_table_cell_kind(copy, 0, 0, &col, 2, &task(false));
    assert_eq!(kinds(&d, copy)[1], task(false));
    assert_eq!(kinds(&d, page)[1], task(true));
}

#[test]
fn a_page_node_never_stores_the_id_of_the_cell_block_it_was_pasted_from() {
    let (mut d, page, col) = start();
    let id = d.identify_table_cell_code(page, 0, 1, &col, 6).unwrap();
    let block = table(&d, page).blocks(1, 0).remove(1);
    let stored = |d: &Document| {
        let id = id.to_string();
        d.encode()
            .windows(id.len())
            .filter(|w| *w == id.as_bytes())
            .count()
    };
    assert_eq!(stored(&d), 1);
    d.insert_node(page, 1, block).unwrap();
    assert_eq!(d.nodes(page)[1].kind, code("bash"));
    assert_eq!(stored(&d), 1);
}
