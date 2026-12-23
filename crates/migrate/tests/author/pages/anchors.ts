import * as Y from 'yjs';
import * as YP from 'y-prosemirror';
import { TableMap } from 'prosemirror-tables';
import { schema } from 'myelin/packages/editor/src/page-frame/pm/schema';
import * as fs from 'fs';

const n = schema.nodes, m = schema.marks;
const t = (s: string, ...marks: any[]) => schema.text(s, marks);
const P = (...c: any[]) => n.paragraph.create(null, c);
const png = 'data:image/png;base64,iVBORw0KGgo=';
const cell = (a: any, ...c: any[]) => n.table_cell.create(a, c);
const doc = n.doc.create(null, [
  P(t('aé中😀é '), t('bold', m.bold.create()), t('it', m.italic.create()), n.hardBreak.create(), t('x😀y'),
    n.mathInline.create(null, t('e^x')), n.mention.create({ id: 'u1', label: 'Ann' }), n.noteLink.create({ title: 'Note' }), t('tail')),
  P(),
  n.heading.create({ level: 2 }, [t('Head', m.underline.create(), m.strikethrough.create())]),
  n.bulletListItem.create({ indent: 1 }, [t('code', m.code.create()), t('fam', m.fontFamily.create({ family: 'serif' }))]),
  n.orderedListItem.create({ order: 3 }, [t('size', m.fontSize.create({ size: 18 })), t('col', m.textColor.create({ color: '#ff0000' }))]),
  n.orderedListItem.create({ order: 4 }, [t('link', m.link.create({ href: 'https://e.org', title: 'T' }))]),
  n.checkListItem.create({ checked: true }, [t('done')]),
  n.blockquote.create({ calloutType: 'note' }, [t('quoted')]),
  n.codeBlock.create({ language: 'rust', blockId: '00000000-0000-4000-8000-0000000000cc' }, t('l1\nl2😀z')),
  n.codeBlock.create({ language: 'Mermaid' }, t('graph TD')),
  n.mathBlock.create(null, t('a^2')),
  n.horizontalRule.create(),
  n.figure.create({ src: png }, [t('cap😀')]),
  n.pageBreak.create(),
  n.table.create(null, [
    n.table_row.create(null, [n.table_header.create(null, [P(t('h1'))]), n.table_header.create(null, [P(t('h2'))]), n.table_header.create(null, [P()])]),
    n.table_row.create(null, [cell({ colspan: 2 }, P(t('wide😀'), n.hardBreak.create()), n.bulletListItem.create(null, [t('二 second')])), cell({ rowspan: 2 }, P(t('tall')))]),
    n.table_row.create(null, [cell(null, P(t('c'))), cell(null, n.codeBlock.create(null, t('k\nv')))]),
  ]),
  P(t('doomed paragraph')),
  P(t('last')),
]);

const bytes = (s: string) => Buffer.byteLength(s);
// Bytes in a textblock's Rust text before PM offset `off`: atoms take one.
function within(block: any, off: number) {
  let at = 0, pos = 0;
  block.forEach((c: any) => {
    if (pos >= off) return;
    // A position inside a surrogate pair hangs before the character.
    if (c.isText) at += bytes(c.text.slice(0, off - pos).replace(/[\uD800-\uDBFF]$/, ''));
    else if (pos + c.nodeSize <= off) at += 1;
    pos += c.nodeSize;
  });
  return at;
}
const spotless = (b: any) => b.type.name === 'figure' || b.type.name === 'mathBlock' || String(b.attrs.language).toLowerCase() === 'mermaid';

function expected(pm: any, pos: number) {
  const $p = pm.resolve(pos);
  const node = $p.index(0);
  if ($p.depth === 0) return { node, cell: null, at: null };
  const top = pm.child(node);
  if (top.type.name !== 'table') {
    const off = $p.depth === 1 ? $p.parentOffset : $p.before(2) - $p.start(1);
    return { node, cell: null, at: spotless(top) ? null : within(top, off) };
  }
  const map = TableMap.get(top);
  const cells: any[] = [];
  const seen = new Set<number>();
  map.map.forEach((p: number, i: number) => {
    if (!seen.has(p)) { seen.add(p); cells.push({ p, r: Math.floor(i / map.width), c: i % map.width, node: top.nodeAt(p) }); }
  });
  const start = (cellNode: any, upto: number) => {
    let at = 0;
    for (let k = 0; k < upto; k++) at += within(cellNode.child(k), cellNode.child(k).content.size) + (k + 1 < cellNode.childCount ? 1 : 0);
    return at;
  };
  const out = (k: number) => k < cells.length
    ? { node, cell: [cells[k].r, cells[k].c], at: 0 }
    : (() => { const l = cells[cells.length - 1]; return { node, cell: [l.r, l.c], at: start(l.node, l.node.childCount) }; })();
  const firstOfRow = (r: number) => { const k = cells.findIndex(c => c.r >= r); return k < 0 ? cells.length : k; };
  if ($p.depth === 1) return out(firstOfRow($p.index(1)));
  const row = $p.index(1);
  if ($p.depth === 2) {
    const own = cells.filter(c => c.r === row);
    const i = $p.index(2);
    return out(i < own.length ? cells.indexOf(own[i]) : firstOfRow(row + 1));
  }
  const rel = $p.before(3) - $p.start(1);
  const k = cells.findIndex(c => c.p === rel);
  const cellNode = cells[k].node, block = $p.index(3);
  if ($p.depth === 3) return block < cellNode.childCount ? { node, cell: [cells[k].r, cells[k].c], at: start(cellNode, block) } : out(k + 1);
  const off = $p.depth === 4 ? $p.parentOffset : $p.before(5) - $p.start(4);
  return { node, cell: [cells[k].r, cells[k].c], at: start(cellNode, block) + within(cellNode.child(block), off) };
}

const name = 'pf-00000000-0000-4000-8000-000000000001';
const ydoc = new Y.Doc(); ydoc.clientID = 7;
const frag = ydoc.getXmlFragment(name);
YP.prosemirrorToYXmlFragment(doc, frag);
const first = YP.initProseMirrorDoc(frag, schema);
const encode = (pos: number) => Y.encodeRelativePosition(YP.absolutePositionToRelativePosition(pos, frag, first.mapping));
const saved: { position: Uint8Array; block: Uint8Array }[] = [];
for (let pos = 0; pos <= first.doc.content.size; pos++) {
  const $p = first.doc.resolve(pos);
  saved.push({ position: encode(pos), block: encode($p.depth ? $p.before(1) : pos) });
}
function state() {
  const pm = YP.initProseMirrorDoc(frag, schema);
  const find = (b: Uint8Array) => YP.relativePositionToAbsolutePosition(ydoc, frag, Y.decodeRelativePosition(b), pm.mapping);
  const cases = saved.map(s => {
    const pos = Math.max(0, Math.min(pm.doc.content.size, find(s.position) ?? find(s.block) ?? 0));
    return { position: Array.from(s.position), block: Array.from(s.block), ...expected(pm.doc, pos) };
  });
  return { update: Array.from(Y.encodeStateAsUpdate(ydoc)), cases };
}
const intact = state();
// Delete the doomed paragraph, part of the first one, and a table row.
(frag.get(0).get(0) as any).delete(1, 4);
frag.delete(15, 1);
const edited = state();
fs.writeFileSync('../../fixtures/anchors.json', JSON.stringify({ intact, edited }));
console.log(intact.cases.length, frag.length);
