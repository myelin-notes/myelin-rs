import { deflateSync } from 'node:zlib';
import * as Y from 'yjs';
import { prosemirrorToYXmlFragment } from 'y-prosemirror';
import type { Schema } from 'prosemirror-model';
import { restoreCanvasStyleOverride, setCanvasStyle } from '@myelin/editor/canvas-style';
import { AudioElement } from '@myelin/editor/elements/audio/element';
import { CodeOutputElement } from '@myelin/editor/elements/code-output/element';
import { FlagElement } from '@myelin/editor/elements/flag-element';
import { ImageElement } from '@myelin/editor/elements/image-element';
import { LatexElement } from '@myelin/editor/elements/latex/element';
import { PageFrameElement } from '@myelin/editor/elements/page-frame-element';
import { PdfElement } from '@myelin/editor/elements/pdf';
import { ShapeElement } from '@myelin/editor/elements/shape-element';
import { StrokeElement } from '@myelin/editor/elements/stroke-element';
import { TextElement } from '@myelin/editor/elements/text/element';
import { applyDocumentStyle, docFromText, getDocText, textSchema } from '@myelin/editor/elements/text/rich-text';
import { WidgetElement } from '@myelin/editor/elements/widget/element';
import { PageFrameAnchoring } from '@myelin/editor/page-frame/anchoring';
import { codeRunStore } from '@myelin/editor/page-frame/pm/code-block/run-store';
import { encodeAnchorPosition } from '@myelin/editor/page-frame/pm/anchoring';
import { schema } from '@myelin/editor/page-frame/pm/schema';
import { EraserTool } from '@myelin/editor/tools/eraser-tool';
import { HighlighterTool } from '@myelin/editor/tools/highlighter-tool';
import { YDocManager } from '@myelin/editor/ydoc-manager';
import { EditorState } from 'prosemirror-state';
import { schemaV2 } from '@/lib/sync/page-frame-migration/schema-v2';
import { bindingFor, emit, extract, newDoc, reseed, textState } from './harness';

interface Fixture {
  ydoc: YDocManager;
  binding: ReturnType<typeof bindingFor>;
  canvas: any;
  add<T>(make: (uuid: string) => T, at?: [number, number]): T;
  frame(content: any[], options?: { at?: [number, number]; name?: string; schema?: Schema }): PageFrameElement;
}

function start(number: number, name: string): Fixture {
  reseed(name);
  const ydoc = new YDocManager(newDoc(1000 + number));
  const binding = bindingFor(ydoc);
  binding.hydrate();
  const canvas = {
    get elements() { return binding.elements; },
    addElement: (make: any, position?: number) => binding.addElement(make, position),
    removeElement: (element: any) => binding.removeElement(element),
    transact: (fn: () => void) => binding.transact(fn),
  };
  const add = <T>(make: (uuid: string) => T, at: [number, number] = [0, 0]): T =>
    binding.addElement((uuid) => {
      const element = make(uuid) as any;
      element.setOffset(...at);
      return element;
    }, undefined) as T;
  return {
    ydoc,
    binding,
    canvas,
    add,
    frame(content, options = {}) {
      const frame = add((id) => new PageFrameElement(id, options.name ?? 'Notes'), options.at ?? [0, 0]);
      const used = options.schema ?? schema;
      ydoc.transact(() => {
        prosemirrorToYXmlFragment(used.nodeFromJSON({ type: 'doc', content }), ydoc.getXmlFragment(frame.uuid));
      });
      return frame;
    },
  };
}

const save = (f: Fixture, name: string) => emit(name, f.ydoc.encodeState());

// Page content builders.
const mark = (type: string, attrs?: object) => (attrs ? { type, attrs } : { type });
const t = (text: string, ...marks: object[]) => ({ type: 'text', text, ...(marks.length ? { marks } : {}) });
const node = (type: string, content: any[] = [], attrs?: object) => ({
  type, ...(attrs ? { attrs } : {}), ...(content.length ? { content } : {}),
});
const p = (...content: any[]) => node('paragraph', content);
const cell = (content: any[], attrs?: object) => node('table_cell', content, attrs);
const head = (content: any[], attrs?: object) => node('table_header', content, attrs);
const row = (...cells: any[]) => node('table_row', cells);
const math = (source: string) => node('mathInline', [t(source)]);

const PRESSURE = (s: StrokeElement, points: [number, number, number][]) => {
  for (const [x, y, pressure] of points) s.addPoint(x, y, pressure);
  s.commit();
};

const pen = (f: Fixture, points: [number, number, number][], style: object = {}, at?: [number, number]) => {
  const stroke = f.add(
    (id) => new StrokeElement(id, [], false, { color: '#191c1e', size: 8, stabilization: 0.5, ...style }),
    at,
  );
  PRESSURE(stroke, points);
  return stroke;
};

const wave = (n: number, x0: number, y0: number, pressure: (i: number) => number): [number, number, number][] =>
  Array.from({ length: n }, (_, i) => [x0 + i * 7.3, y0 + Math.sin(i / 2) * 11.7, pressure(i)]);

const shape = (
  f: Fixture,
  type: 'line' | 'rect' | 'ellipse' | 'triangle',
  geom: number[],
  at: [number, number],
  style: object = {},
) => f.add((id) => new ShapeElement(id, type, geom, { color: '#191c1e', size: 4, ...style }), at);

function textBox(f: Fixture, text: string, at: [number, number], style: object = {}, rich?: object, width = 200, height = 80) {
  return f.add((id) => {
    const element = new TextElement(id, text, style, width, height) as any;
    if (rich) {
      element._richText = textSchema.nodeFromJSON(rich);
      element._text = getDocText(element._richText);
    }
    return element as TextElement;
  }, at);
}

function png(width: number, height: number, seed = 1): Uint8Array<ArrayBuffer> {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const chunk = (type: string, data: Buffer) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    let crc = 0xffffffff;
    for (const b of body) crc = crcTable[(crc ^ b) & 0xff] ^ (crc >>> 8);
    const out = Buffer.alloc(data.length + 12);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE((crc ^ 0xffffffff) >>> 0, data.length + 8);
    return out;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2, 0, 0, 0], 8);
  const raw = Buffer.alloc(height * (width * 3 + 1));
  let state = seed;
  for (let y = 0; y < height; y++) {
    for (let x = 1; x <= width * 3; x++) {
      state = (Math.imul(state, 1103515245) + 12345) >>> 0;
      raw[y * (width * 3 + 1) + x] = state >>> 24;
    }
  }
  return new Uint8Array(Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', header),
    chunk('IDAT', deflateSync(raw, { level: 0 })),
    chunk('IEND', Buffer.alloc(0)),
  ]));
}

function pdf(sizes: { w: number; h: number }[]): Uint8Array<ArrayBuffer> {
  const kids = sizes.map((_, i) => `${3 + i * 2} 0 R`).join(' ');
  const objects = ['<< /Type /Catalog /Pages 2 0 R >>', `<< /Type /Pages /Kids [${kids}] /Count ${sizes.length} >>`];
  const font = `<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>`;
  sizes.forEach(({ w, h }, i) => {
    const stream = `BT /F1 24 Tf 72 ${h - 72} Td (Page ${i + 1}) Tj ET`;
    objects.push(`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${w} ${h}] /Resources << /Font << /F1 ${font} >> >> /Contents ${4 + i * 2} 0 R >>`);
    objects.push(`<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`);
  });
  let out = '%PDF-1.4\n';
  const offsets = objects.map((body, i) => {
    const at = out.length;
    out += `${i + 1} 0 obj\n${body}\nendobj\n`;
    return at;
  });
  const xref = out.length;
  out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  out += offsets.map((at) => `${String(at).padStart(10, '0')} 00000 n \n`).join('');
  out += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return new Uint8Array(Buffer.from(out));
}

async function image(f: Fixture, bytes: Uint8Array<ArrayBuffer>, at: [number, number], sourceUrl?: string) {
  const element = f.add((id) => new ImageElement(id), at);
  await element.setImageData(bytes.buffer, sourceUrl);
  return element;
}

function addPdf(f: Fixture, name: string, sizes: { w: number; h: number }[], at: [number, number]) {
  return f.add((id) => {
    const element = new PdfElement(id);
    element.setInitialPdfData(pdf(sizes), name, sizes);
    return element;
  }, at);
}

// Text position helpers over the frame as the editor sees it.
function positions(f: Fixture, frame: { uuid: string }) {
  const { state, pm } = textState(f.ydoc.doc, frame.uuid);
  const block = (index: number) => {
    let pos = 0;
    for (let i = 0; i < index; i++) pos += pm.child(i).nodeSize;
    return pos;
  };
  const find = (needle: string, delta = 0) => {
    let found = -1;
    pm.descendants((n, pos) => {
      if (found < 0 && n.isText && n.text!.includes(needle)) found = pos + n.text!.indexOf(needle) + delta;
    });
    if (found < 0) throw new Error(`no ${needle}`);
    return found;
  };
  // What PageFrameAnchoring.attachAtPosition stores, without the layout it measures x and y from.
  const anchor = (pos: number, x: number, y: number, spaceBefore = 0) => {
    const resolved = state.doc.resolve(pos);
    return {
      frameId: frame.uuid,
      spaceBefore,
      position: encodeAnchorPosition(state, pos),
      blockPosition: encodeAnchorPosition(state, resolved.depth > 0 ? resolved.before(1) : pos),
      x,
      y,
    };
  };
  return { pm, block, find, anchor, end: pm.content.size };
}

it('01 empty', () => {
  save(start(1, '01-empty'), '01-empty');
});

it('02 canvas style', () => {
  const partial = start(2, '02-canvas-style-partial');
  restoreCanvasStyleOverride(partial.ydoc.doc, { pattern: 'lines', patternColor: '#3366cc', patternColorMode: 'custom' });
  save(partial, '02-canvas-style-partial');
  const f = start(2, '02-canvas-style-image');
  const src = `data:image/png;base64,${Buffer.from(png(4, 4)).toString('base64')}`;
  setCanvasStyle(f.ydoc.doc, {
    pattern: 'image', backgroundColorMode: 'custom', backgroundColor: '#102030',
    image: { src, width: 32, height: 24.5 },
  });
  save(f, '02-canvas-style-image');
});

it('03 pen strokes', () => {
  const f = start(3, '03-strokes');
  pen(f, wave(14, 10.03, 20.07, (i) => 0.15 + (i % 7) * 0.11));
  pen(f, wave(10, 10, 80, () => 0.5));
  const highlighter = new HighlighterTool(() => ({}) as any);
  highlighter.start(f.canvas, {} as PointerEvent);
  PRESSURE((highlighter as any).currentStroke, [[10, 130, 0], [90, 132, 0], [50, 128, 0], [120, 130, 0]]);
  pen(f, wave(12, 10, 180, () => 0.7), { dashed: true, size: 4 });
  pen(f, wave(12, 10, 230, () => 0.7), { dashed: true, size: 40 });
  pen(f, [[200, 20, 0.4]]);
  pen(f, [[220, 20, 0.3], [260, 44, 0.9]]);
  pen(f, wave(8, 0, 0, () => 0.6), { simulatePressure: false, color: '#e03131' }, [300, 40]).setRotation(0.7);
  pen(f, wave(8, 0, 0, () => 0.6), { color: '#1971c2' }, [300, 140]).setScale(-1, 1);
  pen(f, wave(8, 0, 0, () => 0.6), {}, [300, 240]).setScale(2.5, 0.75);
  save(f, '03-strokes');
});

it('04 eraser fragments', () => {
  const f = start(4, '04-eraser');
  const eraser = new EraserTool(() => ({}) as any) as any;
  const long = pen(f, wave(30, 0, 0, (i) => 0.3 + (i % 5) * 0.1), {}, [20, 20]);
  const box = shape(f, 'rect', [0, 0, 120, 0, 120, 70, 0, 70], [20, 80]);
  shape(f, 'ellipse', [0, 0, 40, 40], [200, 80]);
  const hit = long.xyPoints;
  eraser.eraseStrokePoints(f.canvas, long, { x: 20 + hit[10][0], y: 20 + hit[10][1] }, 9);
  eraser.eraseStrokePoints(f.canvas, long, { x: 20 + hit[1][0], y: 20 + hit[1][1] }, 2);
  eraser.eraseShape(f.canvas, box, { x: 80, y: 80 }, 12);
  save(f, '04-eraser');
});

it('05 shapes', () => {
  const f = start(5, '05-shapes');
  shape(f, 'line', [0, 0, 90, 30], [10, 10]);
  shape(f, 'line', [0, 0, 90, 0], [10, 60], { dashed: true, size: 2 });
  shape(f, 'rect', [0, 0, 100, 0, 100, 50, 0, 50], [120, 10]);
  shape(f, 'rect', [0, 0, 60, 40], [240, 10], { color: '#2f9e44' }).setFilled(true);
  const edited = shape(f, 'rect', [0, 0, 100, 0, 100, 50, 0, 50], [120, 100]);
  edited.setGeom([-15, -8, 100, 4, 90, 70, 0, 50]);
  shape(f, 'ellipse', [0, 0, 80, 50], [10, 100], { dashed: true });
  shape(f, 'ellipse', [0, 0, 50, 50], [10, 180], { color: 'rgba(250,204,21,0.3)', size: 36 }).setFilled(true);
  shape(f, 'triangle', [40, 0, 80, 60, 0, 60], [240, 100]);
  const tri = shape(f, 'triangle', [40, 0, 80, 60, 0, 60], [120, 200]);
  tri.setGeom([40, -20, 95, 60, 0, 60]);
  tri.setRotation(Math.PI / 6);
  shape(f, 'rect', [0, 0, 60, 0, 60, 30, 0, 30], [240, 200]).setScale(1.5, 2);
  const locked = shape(f, 'line', [0, 0, 40, 40], [320, 10]);
  locked.setLocked(true);
  save(f, '05-shapes');
});

it('06 text boxes', () => {
  const f = start(6, '06-text');
  textBox(f, 'plain text\nsecond line', [10, 10]);
  textBox(f, '', [10, 100], { color: '#e03131', fontSize: 32, fontFamily: 'Caveat', bold: true, italic: true });
  textBox(f, 'bold box that wraps over a narrow width', [260, 10], { bold: true }, undefined, 120, 90);
  textBox(f, '', [10, 220], {}, {
    type: 'doc',
    content: [
      t('red ', mark('textStyle', { color: '#e03131', fontSize: null, fontFamily: null, bold: null, italic: null })),
      t('big bold ', mark('textStyle', { color: null, fontSize: 40, fontFamily: null, bold: true, italic: null })),
      { type: 'hardBreak' },
      t('mono not italic', mark('textStyle', { color: null, fontSize: null, fontFamily: 'monospace', bold: false, italic: false })),
    ],
  });
  const whole = textSchema.nodes.doc.create(null, docFromText('styled as a whole').content);
  const state = EditorState.create({ schema: textSchema, doc: whole });
  textBox(f, '', [260, 220], { italic: true }, state.apply(applyDocumentStyle(state, { color: '#1971c2' })).doc.toJSON());
  textBox(f, 'scaled', [10, 320], {}).setScale(2, 1.5);
  textBox(f, 'mirrored and rotated', [260, 320], {}).setScale(-1.25, 1);
  save(f, '06-text');
});

it('07 page with every node and mark', () => {
  const f = start(7, '07-page-nodes');
  const data = `data:image/png;base64,${Buffer.from(png(6, 4)).toString('base64')}`;
  const frame = f.frame([
    node('heading', [t('Title')], { level: 1 }),
    node('heading', [t('Sub')], { level: 2 }),
    node('heading', [t('Deeper')], { level: 3 }),
    node('paragraph', [
      t('bold', mark('bold')), t(' italic', mark('italic')), t(' under', mark('underline')),
      t(' strike', mark('strikethrough')), t(' code', mark('code')),
      t(' serif', mark('fontFamily', { family: 'serif' })), t(' big', mark('fontSize', { size: 24 })),
      t(' ink', mark('textColor', { color: '#191c1e' })), t(' red', mark('textColor', { color: '#e03131' })),
      t(' link', mark('link', { href: 'https://example.com/', title: 'Example' })),
      t(' all', mark('bold'), mark('italic'), mark('underline'), mark('strikethrough')),
    ], { lineSpacing: 'double' }),
    p(t('a'), { type: 'hardBreak' }, t('b '), math('x^2'), node('mathInline'),
      { type: 'mention', attrs: { id: 'u1', label: 'Ada' } },
      { type: 'noteLink', attrs: { title: 'Other#Page', noteId: 'note-1', pageFrameId: 'frame-1' } },
      { type: 'noteLink', attrs: { title: 'Unresolved', noteId: null, pageFrameId: null } }),
    node('bulletListItem', [t('bullet')]),
    node('bulletListItem', [t('nested')], { indent: 2, lineSpacing: 'compact' }),
    node('orderedListItem', [t('first')], { order: 1 }),
    node('orderedListItem', [t('second')], { order: 2 }),
    node('orderedListItem', [t('seventh')], { order: 7, indent: 1 }),
    node('checkListItem', [t('done')], { checked: true }),
    node('checkListItem', [t('todo')]),
    node('blockquote', [t('quote')]),
    node('blockquote', [t('callout body')], { calloutType: 'warning' }),
    node('codeBlock', [t('def f():\n    return 1\n')], { language: 'python', blockId: crypto.randomUUID() }),
    node('codeBlock', [t('plain')]),
    node('codeBlock', [t('graph TD; A-->B')], { language: 'mermaid' }),
    node('mathBlock', [t('\\int_0^1 x\\,dx')]),
    { type: 'horizontalRule' },
    node('figure', [t('a caption', mark('italic'))], { src: data, alt: 'dot', width: 0.5, aspect: 1.5 }),
    node('figure', [], { src: '/Pictures/pic.png' }),
    node('figure', [], { src: 'https://example.com/a.png', alt: 'remote' }),
    { type: 'pageBreak' },
    node('paragraph'),
  ]);
  frame.setPagePreset('a4');
  frame.setShowPageNumbers(true);
  frame.setLineSpacing('relaxed');
  const second = f.frame([p(t('continuous page'))], { at: [900, 0], name: 'Scroll' });
  second.setPageLayout('continuous');
  second.setPageMargin(96);
  second.setScale(1.25, 1.25);
  save(f, '07-page-nodes');
});

it('08 tables', () => {
  const f = start(8, '08-tables');
  f.frame([
    p(t('merged and headers')),
    node('table', [
      row(head([p(t('H1'))], { colwidth: [120] }), head([p(t('H2 wide'))], { colspan: 2 })),
      row(cell([p(t('tall'))], { rowspan: 2 }), cell([p(t('b'))]), cell([p(t('c'))])),
      row(cell([p(t('e'))]), head([p(t('header in body'))])),
    ], { colRatios: [0.5, 0.3, 0.2] }),
    p(t('short rows at the end')),
    node('table', [
      row(cell([p(t('a'))]), cell([p(t('b'))]), cell([p(t('c'))])),
      row(cell([p(t('d'))])),
      row(cell([p(t('e'))]), cell([p(t('f'))])),
    ]),
    p(t('short first row')),
    node('table', [
      row(head([p(t('H'))])),
      row(cell([p(t('d'))]), cell([p(t('e'))])),
    ]),
    p(t('rich cells')),
    node('table', [
      row(
        cell([
          node('heading', [t('In cell')], { level: 2 }),
          node('bulletListItem', [t('item '), math('y')]),
          node('checkListItem', [t('tick')], { checked: true }),
          node('orderedListItem', [t('three')], { order: 3 }),
          node('blockquote', [t('q')], { calloutType: 'note' }),
          p(t('bold', mark('bold')), { type: 'hardBreak' }, t('after break')),
        ], { colwidth: [240] }),
        cell([node('codeBlock', [t('a = 1\nb = 2')], { language: 'python' }), node('mathBlock', [t('z^2')])]),
      ),
      row(cell([p()]), cell([p(t('last'))])),
    ]),
    p(t('after')),
  ]);
  save(f, '08-tables');
});

it('09 multilingual and emoji', () => {
  const f = start(9, '09-unicode');
  f.frame([
    node('heading', [t('多言語 🌍 العربية')], { level: 1 }),
    p(t('日本語のテキスト、中文，한국어. '), t('太字', mark('bold')), t('です')),
    p(t('שלום עולם and مرحبا بالعالم mixed 123')),
    p(t('e\u0301 n\u0303 a\u030a combining; precomposed é ñ')),
    p(t('👨‍👩‍👧‍👦 family 🇺🇸🇯🇵 flags 👍🏽 tone'), t(' 😀', mark('italic')), t('x')),
    p(t('😀 '), math('x'), t(' end 𝔘𝔫𝔦 '), { type: 'noteLink', attrs: { title: 'Nöte 📎', noteId: null, pageFrameId: null } }, t(' tail')),
    node('codeBlock', [t('print("héllo 🌊")')]),
    node('table', [row(cell([p(t('🧪'))]), cell([p(t('ß Ω'))]))]),
  ], { name: 'Ünïcode 🌈' });
  textBox(f, 'emoji 🎉 box\nΑλφάβητο', [800, 0]);
  f.add((id) => new FlagElement(id, 'vérifier ✅', 'review'), [800, 200]);
  save(f, '09-unicode');
});

it('10 text anchors', () => {
  const f = start(10, '10-anchors');
  const data = `data:image/png;base64,${Buffer.from(png(2, 2)).toString('base64')}`;
  const frame = f.frame([
    p(t('Hello 😀 world')),
    p(),
    node('heading', [t('Heading here')], { level: 2 }),
    node('codeBlock', [t('line one\nline two')]),
    node('mathBlock', [t('E=mc^2')]),
    node('codeBlock', [t('graph TD; A-->B')], { language: 'mermaid' }),
    node('figure', [t('caption text')], { src: data }),
    node('table', [
      row(cell([p(t('merged cell'))], { colspan: 2 })),
      row(cell([p(t('first block')), node('bulletListItem', [t('second block')])]), cell([p()])),
    ]),
    p(t('before '), math('a+b'), t(' mid'), { type: 'hardBreak' }, t('after '),
      { type: 'noteLink', attrs: { title: 'T', noteId: null, pageFrameId: null } }, t(' tail')),
    p(t('this paragraph is deleted')),
    p(t('part of this text is removed')),
    node('table', [row(cell([p(t('doomed table'))]))]),
    p(t('End')),
  ], { at: [100, 40] });
  const q = positions(f, frame);
  const stray = new Y.Doc();
  stray.clientID = 999_999;
  stray.getXmlFragment(`pf-${frame.uuid}`).insert(0, [new Y.XmlText('gone')]);
  const unknown = Array.from(Y.encodeRelativePosition(
    Y.createRelativePositionFromTypeIndex(stray.getXmlFragment(`pf-${frame.uuid}`).get(0) as Y.XmlText, 2),
  ));
  const places: [string, number, boolean][] = [
    ['start of text', q.find('Hello'), false],
    ['after emoji', q.find('world'), false],
    ['end of text', q.find('world', 5), false],
    ['empty paragraph', q.block(1) + 1, false],
    ['heading middle', q.find('here'), false],
    ['code', q.find('line two'), false],
    ['math block', q.find('mc^2'), false],
    ['mermaid', q.find('A-->B'), false],
    ['figure caption', q.find('text', 0), false],
    ['merged cell', q.find('cell', 2), false],
    ['cell block two', q.find('second block', 3), false],
    ['empty cell', q.find('second block', 12) + 4, false],
    ['after inline math', q.find(' mid', 2), false],
    ['inside inline math', q.find('a+b', 1), false],
    ['after break', q.find('after '), false],
    ['after note link', q.find(' tail', 1), false],
    ['paragraph to delete', q.find('is deleted'), false],
    ['deleted characters', q.find('text is removed'), false],
    ['table to delete', q.find('doomed', 3), false],
    ['between blocks, space', q.block(2), true],
    ['space inside text', q.block(2) + 1, true],
    ['space end of document', q.end, true],
    ['end of document', q.end, false],
  ];
  let y = 0;
  for (const [label, pos, makesSpace] of places) {
    y += 30;
    const box = textBox(f, label, [520, y], { fontSize: 14 }, undefined, 140, 20);
    box.setMakesSpace(makesSpace);
    box.setPageAnchor(q.anchor(pos, 420 + 0.5, 4.25, makesSpace ? 6 : 0));
  }
  const inside = () => q.find('Hello', 2);
  const ink = pen(f, wave(6, 0, 0, () => 0.6), {}, [130, 90]);
  ink.setPageAnchor(q.anchor(inside(), 30, -6.5));
  const spaceInk = pen(f, wave(20, 0, 0, () => 0.6), {}, [130, 160]);
  spaceInk.setMakesSpace(true);
  spaceInk.setPageAnchor(q.anchor(q.block(3), 30, 12, 12));
  const drawing = shape(f, 'rect', [0, 0, 80, 0, 80, 30, 0, 30], [150, 240]);
  drawing.setPageAnchor(q.anchor(q.block(4), 50, 10, 10));
  const flag = f.add((id) => new FlagElement(id, 'anchored flag', 'review'), [90, 80]);
  flag.setPageAnchor(q.anchor(q.find('Heading'), -10, 8));
  const dead = shape(f, 'ellipse', [0, 0, 20, 20], [200, 500]);
  dead.setPageAnchor({ ...q.anchor(q.find('End'), 100, 0), position: unknown, blockPosition: unknown });
  const orphan = shape(f, 'ellipse', [0, 0, 20, 20], [240, 500]);
  orphan.setPageAnchor({ ...q.anchor(q.find('End'), 100, 0), frameId: crypto.randomUUID() });
  // Splitting space-making ink gives its fragments one shared gap.
  const eraser = new EraserTool(() => ({}) as any) as any;
  const at = spaceInk.xyPoints[9];
  eraser.eraseStrokePoints(f.canvas, spaceInk, { x: 130 + at[0], y: 160 + at[1] }, 6);

  const fragment = f.ydoc.getXmlFragment(frame.uuid);
  f.ydoc.transact(() => {
    fragment.delete(11, 1);
    ((fragment.get(10) as Y.XmlElement).get(0) as Y.XmlText).delete(8, 12);
    fragment.delete(9, 1);
  });
  save(f, '10-anchors');
});

const SIZES = [{ w: 612, h: 792 }, { w: 792, h: 612 }, { w: 595, h: 842 }, { w: 300, h: 300 }];

it('11 pdf', () => {
  const f = start(11, '11-pdf');
  const element = addPdf(f, 'three.pdf', SIZES.slice(0, 3), [50, 60]) as any;
  element.syncToYMap({ pdfText: ['Page 1', 'Page 2', 'Page 3'] });
  save(f, '11-pdf');
});

it('12 pdf with edited pages and anchors', () => {
  const f = start(12, '12-pdf-pages');
  const anchoring = new PageFrameAnchoring(f.canvas);
  const build = (name: string, at: [number, number], horizontal: boolean) => {
    const element = addPdf(f, name, SIZES, at) as any;
    element.insertBlankPage(1);
    element.deletePage(3);
    const order = element.model.pageEntries;
    element.model.setPageOrder([order[2], order[0], order[1], order[3]], true);
    element.syncToYMap({ ...element.model.metadata });
    if (horizontal) {
      element.setPageLayout('horizontal');
    }
    return element as PdfElement;
  };
  for (const [name, at, horizontal] of [['v.pdf', [0, 0], false], ['h.pdf', [1500, 100], true]] as const) {
    const element = build(name, [at[0], at[1]], horizontal);
    for (const position of [0, 2]) {
      const b = element.getPageBounds(position)!;
      const ink = pen(f, wave(6, 0, 0, () => 0.6), {}, [b.x + 40, b.y + 50]);
      anchoring.attach(ink, element, { x: b.x + 40, y: b.y + 50 });
      const box = textBox(f, `on page ${position}`, [b.x + 60, b.y + 100]);
      anchoring.attach(box, element, { x: b.x + 60, y: b.y + 100 });
      const rect = shape(f, 'rect', [0, 0, 40, 0, 40, 20, 0, 20], [b.x + 80, b.y + 150]);
      anchoring.attach(rect, element, { x: b.x + 80, y: b.y + 150 });
    }
    // Original page 2 was removed; a concurrent edit can leave ink pointing at it.
    const lost = pen(f, wave(5, 0, 0, () => 0.6), {}, [at[0] + 30, at[1] + 40]);
    lost.setPageAnchor({ kind: 'pdf', frameId: element.uuid, page: 2, x: 30, y: 40, scaleX: 1, scaleY: 1 });
    const blank = textBox(f, 'removed blank', [at[0] + 30, at[1] + 90]);
    blank.setPageAnchor({ kind: 'pdf', frameId: element.uuid, page: crypto.randomUUID(), x: 30, y: 90, scaleX: 1, scaleY: 1 });
    // Stretched after annotating, so anchored elements stretch with their page.
    if (horizontal) element.setScale(1.5, 2);
  }
  save(f, '12-pdf-pages');
});

it('13 images', async () => {
  const f = start(13, '13-images');
  const bytes = () => png(12, 9);
  await image(f, bytes(), [10, 10]);
  const cropped = (await image(f, bytes(), [60, 10], 'https://example.com/source.png')) as any;
  cropped._cropX = 1.3; cropped._cropY = 0.7; cropped._cropW = 8.45; cropped._cropH = 6.2;
  cropped.syncToYMap({ cropX: 1.3, cropY: 0.7, cropW: 8.45, cropH: 6.2 });
  (await image(f, bytes(), [120, 10])).setScale(-3, 3);
  (await image(f, bytes(), [180, 10])).setRotation(-1.1);
  const both = await image(f, bytes(), [240, 10]);
  both.setScale(4, -2.5);
  both.setRotation(0.4);
  both.setLocked(true);
  save(f, '13-images');
});

it('14 latex', () => {
  const f = start(14, '14-latex');
  f.add((id) => new LatexElement(id, '\\sum_{i=0}^{n} i^2'), [10, 10]);
  f.add((id) => new LatexElement(id, ''), [10, 80]);
  f.add((id) => new LatexElement(id, '\\frac{a}{b}'), [10, 150]).setFontSize(48);
  const turned = f.add((id) => new LatexElement(id, '\\notamacro{x}'), [10, 240]);
  turned.setScale(2, 2);
  turned.setRotation(0.25);
  save(f, '14-latex');
});

it('15 audio', () => {
  const f = start(15, '15-audio');
  const webm = Uint8Array.from([0x1a, 0x45, 0xdf, 0xa3, ...Array.from({ length: 200 }, (_, i) => i % 251)]);
  const audio = (at: [number, number]) => f.add((id) => new AudioElement(id, 'peer-a'), at);
  const spoken = audio([10, 10]);
  spoken.setAudioData(webm, 'recording.webm', 3.25, 'audio/webm;codecs=opus', new Float32Array(4));
  spoken.claimTranscription();
  spoken.setTranscript([
    { startSeconds: 0, endSeconds: 1.5, text: 'hello there' },
    { startSeconds: 1.5, endSeconds: 3.25, text: 'second segment 👋' },
  ]);
  audio([10, 100]).setAudioData(webm.slice(0, 40), 'clip.m4a', 0.5, 'audio/mp4', new Float32Array(4));
  audio([10, 190]).claimTranscription();
  audio([10, 280]);
  save(f, '15-audio');
});

it('16 code outputs', () => {
  const f = start(16, '16-code-output');
  const blockId = crypto.randomUUID();
  const frame = f.frame([node('codeBlock', [t('print(1)')], { language: 'python', blockId })]);
  const card = (block: string, at: [number, number]) => f.add((id) => new CodeOutputElement(id, frame.uuid, block), at);
  card(blockId, [720, 0]);
  card(crypto.randomUUID(), [720, 260]);
  card(blockId, [720, 520]).translate(180, 40);
  const run = crypto.randomUUID();
  codeRunStore.start(run, 'python', () => {});
  codeRunStore.appendItems(run, [
    { kind: 'line', stream: 'stdout', text: 'one' },
    { kind: 'line', stream: 'stderr', text: 'warning ⚠' },
    { kind: 'display', data: { 'text/plain': '<Figure>', 'image/png': Buffer.from(png(3, 3)).toString('base64') }, metadata: {} },
    { kind: 'display', data: { 'text/html': '<b>inert</b>' }, metadata: {} },
    { kind: 'display', data: { 'application/vnd.dataresource+json': { schema: { fields: [{ name: 'a', type: 'integer' }] }, data: [{ a: 1 }] } }, metadata: {} },
    { kind: 'display', data: { 'image/svg+xml': '<svg xmlns="http://www.w3.org/2000/svg"/>' }, metadata: {} },
  ] as any);
  codeRunStore.finish(run, { exitCode: 0, durationMs: 12, error: null, cancelled: false } as any);
  card(run, [720, 780]).detachFromBlock();
  codeRunStore.remove(run);
  const resized = card(blockId, [720, 1040]) as any;
  resized.beginResize();
  resized.applyResize({
    handle: { scaleX: true, scaleY: true, anchorFx: 0, anchorFy: 0, anchorPad: { x: 0, y: 0 } },
    originalScale: { x: 1, y: 1 }, originalOffset: { x: 720, y: 1040 }, ratioX: 1.4, ratioY: 0.8, anchorWorld: { x: 720, y: 1040 },
  });
  save(f, '16-code-output');
});

it('17 flags and widgets', () => {
  const f = start(17, '17-flags-widgets');
  f.add((id) => new FlagElement(id, 'Ask about this', 'question'), [10, 40]);
  f.add((id) => new FlagElement(id), [60, 40]);
  f.add((id) => new FlagElement(id, 'locked', 'deleted-type'), [110, 40]).setLocked(true);
  const widget = (html: string, at: [number, number]) =>
    f.add((id) => {
      const element = new WidgetElement(id) as any;
      element._html = html;
      return element as WidgetElement;
    }, at);
  const HTML = '<!doctype html><p>inert</p><script>window.myelin.setState({})</script>';
  widget(HTML, [10, 100]);
  const stateful = widget(HTML, [700, 100]) as any;
  stateful._state.setFromFrame(JSON.stringify({ count: 3, note: 'é' }));
  stateful._state.flush();
  const resized = widget('<p>resized</p>', [10, 600]) as any;
  resized.beginResize();
  resized.applyResize({
    handle: { scaleX: true, scaleY: true, anchorFx: 0, anchorFy: 0, anchorPad: { x: 0, y: 0 } },
    originalScale: { x: 1, y: 1 }, originalOffset: { x: 10, y: 600 }, ratioX: 0.5, ratioY: 0.75, anchorWorld: { x: 10, y: 600 },
  });
  widget('<p>group scaled</p>', [700, 600]).setScale(1.5, 1.5);
  save(f, '17-flags-widgets');
});

it('18 z-order', () => {
  const f = start(18, '18-z-order');
  const rect = (i: number) => shape(f, 'rect', [0, 0, 60, 0, 60, 60, 0, 60], [i * 30, i * 10]);
  const z: (number | undefined | string)[] = [2.5, -3, 1, 1, 0.125, undefined, 'top', NaN, -Infinity, 1000, -3];
  const shapes = z.map((_, i) => rect(i));
  z.forEach((value, i) => {
    const map = shapes[i].yMap!;
    if (value === undefined) map.delete('zOrder');
    else map.set('zOrder', value);
  });
  const low = f.frame([p(t('background, zOrder 500'))], { at: [0, 200], name: 'High' });
  low.yMap!.set('zOrder', 500);
  const tied = addPdf(f, 'back.pdf', SIZES.slice(0, 1), [0, 1200]);
  tied.yMap!.set('zOrder', 500);
  f.frame([p(t('no zOrder'))], { at: [800, 200], name: 'Unset' }).yMap!.delete('zOrder');
  shapes[0].setLocked(true);
  low.setLocked(true);
  tied.setLocked(true);
  save(f, '18-z-order');
});

it('19 old content formats', () => {
  const f = start(19, '19-content-formats');
  const data = `data:image/png;base64,${Buffer.from(png(2, 2)).toString('base64')}`;
  const link = mark('noteLink', { title: 'Folder/Note', noteId: 'note-9', pageFrameId: null });
  const two = f.frame([
    node('heading', [t('Format two')], { level: 2 }),
    p(t('😀 $x$ end')),
    p(t('plain '), t('[[Folder/Note]]', link), t(' and [[Bare]] and \\$5 and $a+b$')),
    p(t(`![alt](${data} "caption")`)),
    node('codeBlock', [t('```python\nprint(1)\n```')]),
    node('mathBlock', [t('$$\nx^2\n$$')]),
    node('blockquote', [t('[!note] Callout title')]),
    node('bulletListItem', [t('bold', mark('bold'))]),
  ], { schema: schemaV2, name: 'Two' });
  two.yMap!.set('contentFormat', 2);
  const one = f.frame([
    node('heading', [t('Format one')], { level: 1 }),
    p(t('**bold** *italic* ***both*** `code` [[Target]]')),
    p(t(`![only an image](${data})`)),
    node('codeBlock', [t('```\nplain\n```')]),
    p(t('$y$ and text')),
  ], { schema: schemaV2, name: 'One', at: [800, 0] });
  one.yMap!.delete('contentFormat');
  const q = positions(f, two);
  textBox(f, 'anchored in format two', [500, 30]).setPageAnchor(q.anchor(q.find(' end', 1), 500, 0));
  save(f, '19-content-formats');
});

it('20 media references', async () => {
  const f = start(20, '20-media');
  await image(f, png(160, 160, 7), [10, 10]);
  await image(f, png(8, 8, 9), [200, 10]);
  const { document, media } = extract(f.ydoc.encodeState());
  expect(media).toHaveLength(1);
  expect(document.length).toBeLessThan(4096);
  emit('20-media', document, [], media);
});

it('21 concurrent history', () => {
  const f = start(21, '21-history');
  const moved = shape(f, 'rect', [0, 0, 50, 0, 50, 50, 0, 50], [10, 10]);
  const doomed = pen(f, wave(8, 0, 0, () => 0.6), {}, [100, 10]);
  const contested = shape(f, 'ellipse', [0, 0, 30, 30], [200, 10]);
  const frame = f.frame([p(t('shared paragraph')), p(t('to be removed'))], { at: [0, 100] });
  const base = f.ydoc.encodeState();
  const vector = f.ydoc.encodeStateVector();

  const other = new YDocManager(newDoc(2021));
  other.applyUpdate(base);
  const binding = bindingFor(other);
  binding.hydrate();
  const find = (uuid: string) => binding.getElementByUuid(uuid) as any;

  const text = (ydoc: YDocManager) =>
    (ydoc.getXmlFragment(frame.uuid).get(0) as Y.XmlElement).get(0) as Y.XmlText;

  f.ydoc.undoManager.stopCapturing();
  pen(f, wave(5, 0, 0, () => 0.7), {}, [300, 10]);
  f.ydoc.transact(() => text(f.ydoc).insert(0, 'A: '));
  f.binding.removeElement(doomed);
  f.binding.removeElement(contested);
  f.ydoc.undoManager.stopCapturing();
  moved.setOffset(400, 400);
  f.ydoc.undoManager.stopCapturing();
  f.ydoc.undoManager.undo();

  other.transact(() => {
    text(other).insert(text(other).length, ' (B)');
    other.getXmlFragment(frame.uuid).delete(1, 1);
  });
  find(contested.uuid).setOffset(222, 33);
  find(moved.uuid).setStrokeStyle?.({ color: '#e03131' });
  binding.addElement((id) => new FlagElement(id, 'from B', 'review'), undefined);

  emit('21-history', base, [f.ydoc.encodeDiff(vector), other.encodeDiff(vector)]);
});

it('22 rich note', async () => {
  const f = start(22, '22-rich');
  restoreCanvasStyleOverride(f.ydoc.doc, { pattern: 'grid' });
  const blockId = crypto.randomUUID();
  const frame = f.frame([
    node('heading', [t('Lecture 3 📚')], { level: 1 }),
    p(t('Energy is '), math('E=mc^2'), t(' for '), t('rest mass', mark('bold')), t('.')),
    node('checkListItem', [t('revise')]),
    node('table', [row(head([p(t('q'))]), head([p(t('v'))])), row(cell([p(t('m'))]), cell([p(t('1'))]))]),
    node('codeBlock', [t('print(2)')], { language: 'python', blockId }),
  ]);
  const q = positions(f, frame);
  const underline = pen(f, wave(10, 0, 0, () => 0.55), { color: '#e03131' }, [60, 100]);
  underline.setPageAnchor(q.anchor(q.find('rest'), 60, 14));
  textBox(f, 'margin note', [720, 80]).setPageAnchor(q.anchor(q.find('revise'), 720, 0));
  shape(f, 'triangle', [20, 0, 40, 30, 0, 30], [720, 200]);
  await image(f, png(10, 6), [720, 300]);
  const doc = addPdf(f, 'slides.pdf', SIZES.slice(0, 2), [900, 0]) as PdfElement;
  const b = doc.getPageBounds(1)!;
  const note = pen(f, wave(5, 0, 0, () => 0.6), {}, [b.x + 30, b.y + 30]);
  new PageFrameAnchoring(f.canvas).attach(note, doc, { x: b.x + 30, y: b.y + 30 });
  f.add((id) => new LatexElement(id, '\\nabla \\cdot E'), [720, 420]);
  f.add((id) => new AudioElement(id, 'peer-a'), [720, 480]).setAudioData(
    Uint8Array.from([1, 2, 3, 4]), 'recording.webm', 1, 'audio/webm', new Float32Array(1),
  );
  f.add((id) => new CodeOutputElement(id, frame.uuid, blockId), [720, 560]);
  f.add((id) => new FlagElement(id, 'exam', 'important'), [0, 700]);
  f.add((id) => new WidgetElement(id), [0, 760]);
  save(f, '22-rich');
});

// Raw writes: nothing in Tauri produces these.
it('23 invalid values', () => {
  const f = start(23, '23-invalid');
  const good = shape(f, 'rect', [0, 0, 10, 0, 10, 10, 0, 10], [0, 0]);
  const raw = (entries: Record<string, unknown>) => {
    const map = new Y.Map<unknown>();
    for (const [key, value] of Object.entries(entries)) map.set(key, value);
    f.ydoc.elements.push([map]);
  };
  const base = { offsetX: 1, offsetY: 2, scaleX: 1, scaleY: 1 };
  const rect = { ...base, type: 5, shapeType: 'rect', geom: [0, 0, 5, 0, 5, 5, 0, 5], color: '#000000', size: 2 };
  const id = () => crypto.randomUUID();
  raw({ ...rect, uuid: id(), offsetX: '12', offsetY: null, scaleX: true, rotation: '1', locked: 'yes' });
  raw({ ...rect, uuid: id(), offsetX: NaN, offsetY: Infinity, scaleX: 0, zOrder: NaN });
  raw({ ...rect, uuid: id(), type: 11 });
  raw({ ...rect, uuid: id(), type: '5' });
  raw({ ...rect, uuid: id(), type: 3.5 });
  raw({ ...rect });
  raw({ ...rect, uuid: 42 });
  raw({ ...rect, uuid: 'ELEMENT-1 not a uuid' });
  raw({ ...rect, uuid: id().toUpperCase() });
  raw({ ...rect, uuid: id(), shapeType: 'hexagon', geom: [0, 0, 1], size: -4 });
  raw({ ...base, type: 0, uuid: id(), color: 'not-a-colour', size: NaN, hasPressure: false, points: [0, 0, 0, null, null, 0, 5, 5] });
  raw({ ...base, type: 0, uuid: id(), color: 7, size: 0, hasPressure: 'no', points: [] });
  raw({ ...rect, uuid: id(), pageAnchor: 'nowhere' });
  raw({ ...rect, uuid: id(), pageAnchor: { frameId: good.uuid, position: [255, 255], blockPosition: 'x', x: 'a', y: null } });
  raw({ ...rect, uuid: good.uuid, offsetX: 100 });
  const frame = f.frame([p(t('frame'))], { at: [100, 100] });
  textBox(f, 'bad anchor bytes', [0, 200]).yMap!.set('pageAnchor', {
    frameId: frame.uuid, position: [9, 9, 9], blockPosition: [], spaceBefore: -5, x: 0, y: 0,
  });
  textBox(f, 'bad rich text', [0, 300]).yMap!.set('richText', { type: 'doc', content: [{ type: 'table' }] });
  save(f, '23-invalid');
  // Separate file: this one stops the whole canvas from opening.
  const g = start(23, '23-invalid-null-points');
  shape(g, 'line', [0, 0, 5, 5], [0, 0]);
  const map = new Y.Map<unknown>();
  Object.entries({ ...base, type: 0, uuid: crypto.randomUUID(), points: null }).forEach(([k, v]) => map.set(k, v));
  g.ydoc.elements.push([map]);
  save(g, '23-invalid-null-points');
});

// Keys and types of src-tauri/src/repository_engine/onenote.rs push_element.
it('24 OneNote import', () => {
  const f = start(24, '24-onenote');
  const push = (type: number, props: Record<string, unknown>) => {
    const map = new Y.Map<unknown>();
    map.set('type', type);
    map.set('uuid', crypto.randomUUID());
    for (const [key, value] of Object.entries(props)) map.set(key, value);
    f.ydoc.elements.insert(0, [map]);
  };
  const base = { offsetX: 0, offsetY: 0, scaleX: 1, scaleY: 1 };
  const points = (values: (number | null)[]) => values;
  push(1, { ...base, offsetX: 200, offsetY: 90, text: 'Imported\ntext', color: '#000000', fontSize: 14.666666984558105, fontFamily: 'Calibri', boxWidth: 400, boxHeight: 0 });
  push(2, { ...base, offsetX: 170, offsetY: 300, scaleX: 2.5, scaleY: 3.25, naturalWidth: 8, naturalHeight: 8, cropX: 0, cropY: 0, cropW: 8, cropH: 8, imageData: png(8, 8) });
  push(0, { ...base, color: '#1f4e79', size: 1.3333333730697632, hasPressure: false, points: points([170, 90, 0, 171.5, 95.25, 0, 180, 99, 0, 190, 100, 0]) });
  push(0, { ...base, color: '#000000', size: 2, hasPressure: false, points: points([160, 80, 0, null, 82, 0, 164, null, 0, 168, 86, 0]) });
  push(0, { ...base, color: 'rgba(255,255,0,0.3)', size: 20, hasPressure: false, simulatePressure: false, points: points([170, 200, 0, 300, 200, 0, 170, 200, 0]) });
  save(f, '24-onenote');
});
