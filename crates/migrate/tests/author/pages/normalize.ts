// Regenerate ../tests/fixtures/normalize.json: see run.sh
import { writeFileSync } from 'node:fs';
import type { Node as PMNode } from 'prosemirror-model';
import { prosemirrorToYXmlFragment, yXmlFragmentToProseMirrorRootNode } from 'y-prosemirror';
import * as Y from 'yjs';
import { migratePageFrame } from 'myelin/src/lib/sync/page-frame-migration/migrate';
import { schemaV2 as v2 } from 'myelin/src/lib/sync/page-frame-migration/schema-v2';
import { schema } from 'myelin/packages/editor/src/page-frame/pm/schema';
import { parseInlineMarkdown } from 'myelin/packages/editor/src/page-frame/pm/markdown/parse-inline';

let seed = 12345;
const rnd = (n: number) => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return Math.floor((seed / 4294967296) * n);
};
const pick = <T,>(xs: T[]) => xs[rnd(xs.length)];

const PIECES = [
  'a', 'b', 'word', ' ', ' ', ' ', '  ', '\t', '*', '*', '**', '**', '***', '`', '`', '$', '$', '$$', '\\$', '\\', '[[', ']]', '[', ']', '!', '(', ')', '![', '](', '"', ' "', '.',
  '中文', 'é', '\u00a0', '\u3000', '\ufeff', '\u0085', '\ufffc', '[!note]', '[!Warn-x]+', '![a](b.png)', '![](x y.png "c \\" d")', '![b]( u.png  "cap $y$ [[z]]" )', '$x^2$', '[[Note]]', '```', 'py', '*it*', '**bo**', '`co`', '5',
];
const text = (max: number) => Array.from({ length: 1 + rnd(max) }, () => pick(PIECES)).join('');

const markSets = [
  [], [], [], [], [], [],
  [['bold']], [['italic']], [['code']], [['underline']], [['strikethrough']], [['bold'], ['italic']],
  [['noteLink', { title: 'T', noteId: 'n1', pageFrameId: 'f1' }]],
  [['noteLink', { title: 'T', noteId: 'n2', pageFrameId: null }]],
  [['link', { href: 'u', title: null }]], [['textColor', { color: '#ff0000' }]], [['fontSize', { size: 18 }]], [['fontFamily', { family: 'mono' }]],
] as [string, object?][][];

const t = (s: string, marks: [string, object?][] = []) => v2.text(s, marks.map(([n, a]) => v2.mark(n, a)));
const br = () => v2.nodes.hardBreak.create();
const node = (name: string, attrs: object | null, content?: PMNode | PMNode[] | null) => v2.nodes[name].create(attrs, content);
const p = (...c: (string | PMNode)[]) => node('paragraph', null, c.map((x) => (typeof x === 'string' ? t(x) : x)));
const q = (...c: (string | PMNode)[]) => node('blockquote', null, c.map((x) => (typeof x === 'string' ? t(x) : x)));

function inline(): PMNode[] {
  const out: PMNode[] = [];
  for (let n = rnd(5) + 1; n > 0; n--) {
    const r = rnd(12);
    if (r === 0) out.push(br());
    else if (r === 1) out.push(node('mention', { id: 'm', label: 'M' }));
    else if (r === 2) out.push(t('[[' + pick(['A', 'B/C#d', '中', ' x ']) + ']]', pick(markSets)));
    else out.push(t(text(7), pick(markSets)));
  }
  return out;
}

function textblock(): PMNode {
  switch (rnd(8)) {
    case 0: return node('heading', { level: 1 + rnd(3) }, inline());
    case 1: return node('bulletListItem', { indent: rnd(3) }, inline());
    case 2: return node('orderedListItem', { order: 1 + rnd(3) }, inline());
    case 3: return node('checkListItem', { checked: !!rnd(2) }, inline());
    case 4: {
      const lead = pick(['[!note]', '[!TIP]- Title', '[!a_b-c] \t**t** $x$  ', '[!note]\n', '[!x]+   ', '[!1]', ' [!note]', '']);
      return node('blockquote', null, lead ? [t(lead, pick(markSets)), ...(rnd(2) ? [br()] : []), ...inline()] : inline());
    }
    case 5: return node('codeBlock', { blockId: rnd(2) ? 'id' : null }, t(fenced(pick(['```', '```py', '```a b', '``', '````', '```中', 'x']), '```')));
    case 6: return node('mathBlock', null, t(fenced(pick(['$$', '$$', ' $$', '$$x', 'y']), '$$')));
    default: return node('paragraph', null, inline());
  }
}

function fenced(open: string, close: string): string {
  const body = Array.from({ length: rnd(3) }, () => pick(['x = 1', '', ' ```', ' $$', '中', 'a`b']));
  if (rnd(6) === 0) body.push(close, 'after');
  const lines = [open, ...body];
  if (rnd(4)) lines.push(close);
  if (rnd(8) === 0) lines.push('');
  return lines.join('\n') || 'z';
}

function block(): PMNode {
  const r = rnd(14);
  if (r === 0) return node('horizontalRule', null);
  if (r === 1) return node('pageBreak', null);
  if (r === 2) return node('figure', { src: 'a.png', alt: rnd(2) ? 'al' : null }, inline().filter((x) => x.isText));
  if (r === 3) {
    const cell = (kind: string) => node(kind, null, Array.from({ length: 1 + rnd(2) }, textblock));
    return node('table', null, [node('table_row', null, [cell('table_header'), cell('table_cell')]), node('table_row', null, [cell('table_cell')])]);
  }
  if (r === 4) return p(pick(['![a](b.png)', ' ![](c d.png "cap (1) **x** [[n]]") ', '![a](b.png "x \\" y")', '![a](b(.png)', '![a](b.png "u" "v")', '![a](  b.png   "")', '![a](b.png "tail\\")']));
  return textblock();
}

// Compact form: a node is [name, attrs, children], a text [text, marks].
const DEFAULTS: Record<string, unknown> = { level: 1, indent: 0, order: 1, checked: false, width: 1, colspan: 1, rowspan: 1 };
function attrsOf(attrs: object) {
  return Object.fromEntries(Object.entries(attrs).filter(([k, v]) => v !== null && DEFAULTS[k] !== v));
}
function pack(n: PMNode): unknown {
  if (n.isText) return [n.text, Object.fromEntries(n.marks.map((m) => [m.type.name, attrsOf(m.attrs)]))];
  const children: unknown[] = [];
  n.forEach((c) => children.push(pack(c)));
  return [n.type.name, attrsOf(n.attrs), children];
}

// The inputs Tauri loses text on, where the port deliberately differs.
function differs(doc: PMNode, format: number): string | null {
  let why: string | null = null;
  doc.descendants((n, _pos, parent) => {
    if (n.type.name === 'codeBlock') {
      const lines = n.textContent.split('\n');
      const open = /^```([^\s`]*)$/;
      if (open.test(lines[0]) && lines[1] !== undefined && open.test(lines[1])) why = 'nested fence';
    }
    if (n.type.name === 'mathBlock') {
      const lines = n.textContent.split('\n');
      if (lines[0] === '$$' && lines.slice(1).filter((l) => l === '$$').length > 1) why = 'nested fence';
    }
    if (!n.isTextblock || n.type.spec.code) return;
    let chars = '';
    n.forEach((c) => (chars += c.isText ? c.text : c.type.name === 'hardBreak' ? '\n' : '\ufffc'));
    if (format < 2) {
      let masked = '';
      n.forEach((c) => (masked += c.isText ? (v2.marks.code.isInSet(c.marks) ? '\ufffc'.repeat(c.nodeSize) : c.text) : c.type.name === 'hardBreak' ? '\n' : '\ufffc'));
      const rs = parseInlineMarkdown(masked).ranges;
      if (rs.some((r) => r.kind === 'italic' && rs.some((b) => b.kind === 'bold' && b.contentFrom === r.contentFrom))) why = 'triple asterisk';
    }
    const images = chars.match(/!\[[^\]\n]*\]\([^)\n]+\)/g);
    if (parent === doc && images) {
      let mention = false;
      let loose = '';
      n.forEach((c) => {
        if (c.type.name === 'mention') mention = true;
        else if (c.isText) loose += c.text;
      });
      // Text or a link keeps the block; only a mention with nothing else is dropped.
      const other = !/^\s*$/.test(loose.replace(/!\[[^\]\n]*\]\([^)\n]+\)/g, ''));
      if (mention && !other) why ??= 'image beside only a mention';
      let at = 0;
      n.forEach((c) => {
        const end = at + (c.isText ? c.nodeSize : 1);
        if (v2.marks.code.isInSet(c.marks))
          for (const m of chars.matchAll(/!\[[^\]\n]*\]\([^)\n]+\)/g))
            if (m.index < end && m.index + m[0].length > at) why ??= 'inline code inside an image';
        at = end;
      });
    }
  });
  return why;
}

const cases: unknown[] = [];
const skipped: Record<string, number> = {};
function add(blocks: PMNode[], format: number, required = false) {
  const doc = v2.nodes.doc.create(null, blocks);
  const why = differs(doc, format);
  if (why) {
    if (required) console.log('required case differs', why, JSON.stringify(doc.toJSON()));
    skipped[why] = (skipped[why] ?? 0) + 1;
    return false;
  }
  const ydoc = new Y.Doc();
  const map = ydoc.getMap<unknown>('frame');
  const fragment = ydoc.getXmlFragment('content');
  ydoc.transact(() => {
    map.set('contentFormat', format);
    prosemirrorToYXmlFragment(doc, fragment);
  });
  // The input is what is stored, which is what the port reads.
  const stored = yXmlFragmentToProseMirrorRootNode(fragment, v2);
  try {
    migratePageFrame(map, fragment);
  } catch (e) {
    skipped['throws'] = (skipped['throws'] ?? 0) + 1;
    return false;
  }
  const out = yXmlFragmentToProseMirrorRootNode(fragment, schema);
  cases.push([format, (pack(stored) as unknown[])[2], (pack(out) as unknown[])[2]]);
  return true;
}

// transform.test.ts
const code = (s: string, attrs: object | null = null) => node('codeBlock', attrs, t(s));
add([code('```py\nx = 1\nprint(x)\n```', { blockId: 'run-1' })], 2, true);
add([code('```\nplain\n```')], 2, true);
add([node('mathBlock', null, t('$$\n\\frac{a}{b}\n$$'))], 2, true);
add([q('[!warning] Careful', br(), 'Body')], 2, true);
add([q('[!note]\nBody')], 2, true);
add([q('Just a quote')], 2, true);
add([p('Price \\$5, area $\\pi r^2$, code ', t('$a$', [['code']]))], 2, true);
add([p('See ', t('[[Folder/Alpha#Draft]]', [['noteLink', { title: 'Folder/Alpha#Draft', noteId: 'note-1', pageFrameId: 'frame-1' }]]), '.')], 2, true);
add([p('Look: ![cat](cat.png) and more')], 2, true);
add([node('table', null, [node('table_row', null, [node('table_cell', null, p('$x$ ![a](b.png)'))])])], 2, true);
add([p('a **b** c')], 1, true);
add([p('Intro'), code('```ts\nconst a = 1;\n```'), node('mathBlock', null, t('$$\nx\n$$'))], 2, true);

// parse-inline.test.ts, as ranges and as page text in both formats
const INLINE = ['[[note]]', '***both***', '***both*** **bold** *italic*', '[[note]] *italic*', '$x^2$', '$a$ b $c$', 'costs $100 and $200 total', '$a $b$', '\\$5 and \\$10', '`$x$`', '[[a $b$ c]]', '$a\nb$', 'a $$ b', '$$x$$', 'paid $5'];
for (const s of INLINE) for (const f of [1, 2]) add([p(s)], f);
for (const s of ['[[Note]] ![a](b.png)', '![a](b.png)[[A|]]', '![a](b.png) $x$']) add([p(s)], 2, true);

const parse: unknown[] = [];
const addParse = (s: string) =>
  parse.push([s, parseInlineMarkdown(s).ranges.map((r) => [r.kind, r.open.from, r.open.to, r.contentFrom, r.contentTo, r.close.from, r.close.to])]);
INLINE.forEach(addParse);
for (let i = 0; i < 700; i++) addParse(text(14) + (rnd(3) ? '' : '\n' + text(6)));

for (let made = 0; made < 650; ) {
  const blocks = Array.from({ length: 1 + rnd(3) }, block);
  if (add(blocks, 1 + rnd(2))) made++;
}

const json = JSON.stringify({ cases, parse }).replaceAll('],[', '],\n[');
writeFileSync('../../fixtures/normalize.json', json + '\n');
console.log(cases.length, 'cases', parse.length, 'parses', json.length, 'bytes; skipped', skipped);
