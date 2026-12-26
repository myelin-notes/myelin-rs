import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import * as Y from 'yjs';
import { initProseMirrorDoc, relativePositionToAbsolutePosition, ySyncPluginKey } from 'y-prosemirror';
import type { Node as PMNode } from 'prosemirror-model';
import { EditorState } from 'prosemirror-state';
import { fixTables, TableMap } from 'prosemirror-tables';
import { CanvasDocumentBinding } from '@myelin/editor/canvas-document-binding';
import { getCanvasStyleOverride } from '@myelin/editor/canvas-style';
import { getElementDescriptor } from '@myelin/editor/elements/element-descriptors';
import { resolveAnchorPosition } from '@myelin/editor/page-frame/pm/anchoring';
import { schema } from '@myelin/editor/page-frame/pm/schema';
import { YDocManager } from '@myelin/editor/ydoc-manager';
import { migratePageFrame } from '@/lib/sync/page-frame-migration/migrate';
import { schemaV2 } from '@/lib/sync/page-frame-migration/schema-v2';

export const OUT = path.join(__dirname, '../../fixtures/tauri');

let uuidCounter = 0;
let seed = '';
export function reseed(name: string): void {
  seed = name;
  uuidCounter = 0;
  crypto.randomUUID = () => {
    const h = createHash('sha256').update(`${seed}/${uuidCounter++}`).digest('hex');
    return `${h.slice(0, 8)}-${h.slice(8, 12)}-4${h.slice(13, 16)}-a${h.slice(17, 20)}-${h.slice(20, 32)}`;
  };
  let state = 0x2545f491;
  Math.random = () => {
    state = (Math.imul(state, 48271) >>> 0) % 0x7fffffff;
    return state / 0x7fffffff;
  };
}

export function newDoc(clientID: number): Y.Doc {
  const doc = new Y.Doc();
  doc.clientID = clientID;
  return doc;
}

export function create(type: number, uuid: string): any {
  return getElementDescriptor(type)!.create(uuid);
}

export function bindingFor(ydoc: YDocManager): CanvasDocumentBinding {
  return new CanvasDocumentBinding({
    ydoc,
    createElementFromYMap: (yMap) => {
      const type = yMap.get('type');
      const uuid = yMap.get('uuid');
      if (typeof type !== 'number' || typeof uuid !== 'string' || !getElementDescriptor(type)) return null;
      try {
        const element = create(type, uuid);
        element.bindToYMap(yMap);
        return element;
      } catch {
        return null;
      }
    },
    initializeElement: (element: any, yMap) => {
      element.bindToYMap(yMap);
      if (element.type === 4) element.bindSharedYState(ydoc);
    },
    onChange() {},
    onRemoteChange() {},
    onElementRemoved() {},
  });
}

export function sha256(bytes: Uint8Array): string {
  return createHash('sha256').update(bytes).digest('hex');
}

// JSON cannot say NaN, infinities, -0 or bytes.
function neutral(value: unknown): unknown {
  if (typeof value === 'number') {
    if (Object.is(value, -0)) return { $num: '-0' };
    return Number.isFinite(value) ? value : { $num: String(value) };
  }
  if (typeof value === 'bigint') return { $bigint: String(value) };
  if (value instanceof Uint8Array) return { $bytes: value.length, sha256: sha256(value) };
  if (Array.isArray(value)) return value.map(neutral);
  if (value instanceof Y.AbstractType) return neutral((value as any).toJSON());
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value).filter(([, v]) => v !== undefined).map(([k, v]) => [k, neutral(v)]),
    );
  }
  return value;
}

// Reading an old frame with the current schema would delete what it cannot parse.
export function frameFormat(doc: Y.Doc, frameId: string): number {
  for (const map of doc.getArray<any>('elements')) {
    if (map instanceof Y.Map && map.get('uuid') === frameId) {
      const format = map.get('contentFormat');
      return typeof format === 'number' ? format : 1;
    }
  }
  return 3;
}

export function textState(doc: Y.Doc, frameId: string) {
  const type = doc.getXmlFragment(`pf-${frameId}`);
  const { doc: pm, mapping } = initProseMirrorDoc(type, frameFormat(doc, frameId) < 3 ? schemaV2 : schema);
  const state: any = { doc: pm, [(ySyncPluginKey as any).key]: { doc, type, binding: { mapping } } };
  return { state, pm, mapping, type };
}

function inlineOffset(block: PMNode, parentOffset: number): { offset: number; insideAtom?: number } {
  let pos = 0;
  let units = 0;
  for (let i = 0; i < block.childCount; i++) {
    const child = block.child(i);
    if (pos + child.nodeSize > parentOffset) {
      if (child.isText) return { offset: units + parentOffset - pos };
      return parentOffset === pos ? { offset: units } : { offset: units, insideAtom: parentOffset - pos - 1 };
    }
    pos += child.nodeSize;
    units += child.isText ? child.nodeSize : 1;
  }
  return { offset: units };
}

// Position -> (top-level block, table cell, block in cell, UTF-16 offset with inline atoms as 1).
export function place(pm: PMNode, position: number): Record<string, unknown> {
  const $pos = pm.resolve(position);
  if ($pos.depth === 0) {
    const index = $pos.index(0);
    return index === pm.childCount ? { endOfDocument: true } : { beforeBlock: index };
  }
  const blockIndex = $pos.index(0);
  const block = $pos.node(1);
  if (block.type.name !== 'table') {
    if ($pos.parent.type.name === 'mathInline') {
      const math = $pos.depth - 1;
      const before = inlineOffset($pos.node(math), $pos.before($pos.depth) - $pos.start(math));
      return { blockIndex, kind: block.type.name, offset: before.offset, insideAtom: $pos.parentOffset };
    }
    return { blockIndex, kind: block.type.name, ...inlineOffset($pos.parent, $pos.parentOffset) };
  }
  if ($pos.depth < 3) return { blockIndex, kind: 'table', structural: $pos.depth };
  const map = TableMap.get(block);
  const rect = map.findCell($pos.before(3) - $pos.start(1));
  const cell = { row: rect.top, column: rect.left };
  if ($pos.depth < 4) return { blockIndex, kind: 'table', cell, structural: $pos.depth };
  const cellNode = $pos.node(3);
  const cellBlock = $pos.index(3);
  let preceding = 0;
  for (let i = 0; i < cellBlock; i++) {
    preceding += inlineOffset(cellNode.child(i), cellNode.child(i).content.size).offset + 1;
  }
  const inner = inlineOffset($pos.node(4), $pos.pos - $pos.start(4));
  return { blockIndex, kind: 'table', cell, cellBlock, ...inner, cellOffset: preceding + inner.offset };
}

function tables(pm: PMNode) {
  const out: unknown[] = [];
  pm.forEach((node, _offset, blockIndex) => {
    if (node.type.name !== 'table') return;
    const map = TableMap.get(node);
    const cells = [...new Set(map.map)].map((pos) => {
      const rect = map.findCell(pos);
      const cell = node.nodeAt(pos)!;
      return {
        row: rect.top, column: rect.left, rows: rect.bottom - rect.top, columns: rect.right - rect.left,
        header: cell.type.name === 'table_header', colwidth: cell.attrs.colwidth,
        blocks: cell.content.content.map((b) => ({ kind: b.type.name, text: b.textContent })),
      };
    });
    out.push({ blockIndex, width: map.width, height: map.height, colRatios: node.attrs.colRatios, cells });
  });
  return out;
}

function fixed(pm: PMNode) {
  const tr = fixTables(EditorState.create({ doc: pm }));
  return { doc: tr ? tr.doc : pm, mapping: tr?.mapping };
}

function resolves(doc: Y.Doc, frameId: string, bytes: unknown): boolean {
  if (!Array.isArray(bytes)) return false;
  const { mapping, type } = textState(doc, frameId);
  try {
    return relativePositionToAbsolutePosition(doc, type, Y.decodeRelativePosition(Uint8Array.from(bytes)), mapping) !== null;
  } catch {
    return false;
  }
}

function textAnchor(doc: Y.Doc, anchor: any) {
  const { state } = textState(doc, anchor.frameId);
  const resolvedBy = resolves(doc, anchor.frameId, anchor.position)
    ? 'position'
    : resolves(doc, anchor.frameId, anchor.blockPosition) ? 'blockPosition' : 'none';
  try {
    const raw = resolveAnchorPosition(state, anchor.position, anchor.blockPosition);
    const { doc: pm, mapping } = fixed(state.doc);
    return { resolvedBy, place: place(pm, mapping ? mapping.map(raw) : raw) };
  } catch {
    return { resolvedBy, error: 'Tauri throws while resolving this anchor' };
  }
}

function content(element: any, yMap: Y.Map<unknown>): Record<string, unknown> {
  const e = element;
  switch (element.type) {
    case 0:
      return { style: e.style, hasPressure: e.hasPressure, points: e.points };
    case 1:
      return { text: e._text, style: e._style, boxWidth: e._boxWidth, boxHeight: e._boxHeight, richText: e._richText.toJSON() };
    case 2:
      return {
        natural: [e._naturalWidth, e._naturalHeight], crop: [e._cropX, e._cropY, e._cropW, e._cropH],
        sourceUrl: e._sourceUrl, image: yMap.get('imageData'),
      };
    case 3:
      return {
        displayName: e._displayName, pageWidth: e._pageWidth, pageHeight: e._pageHeight, pageMargin: e._pageMargin,
        pagePreset: e._pagePreset, pageLayout: e._pageLayout, showPageNumbers: e._showPageNumbers,
        lineSpacing: e._lineSpacing, contentFormat: yMap.get('contentFormat') ?? 1,
      };
    case 4: {
      const pages = Array.from({ length: e.pageCount }, (_, i) => {
        const b = e.getPageBounds(i);
        const local = e.model.layout.pages[i];
        return {
          kind: local.kind, originalIndex: local.originalIndex, id: local.id,
          local: [local.localLeft, local.localTop, local.size.w, local.size.h],
          world: [b.x, b.y, b.width, b.height],
        };
      });
      return {
        fileName: e.fileName, pageLayout: e.pageLayout, pageOrderCustom: e.model.metadata.pageOrderCustom,
        pageSizes: e.model.metadata.pageSizes, pages, pageText: e._pageTexts, pdf: yMap.get('pdfData'),
      };
    }
    case 5:
      return { shapeType: e.shapeType, geom: e.geom, style: e.style, filled: e.filled };
    case 6:
      return { latex: e.latex };
    case 7:
      return {
        fileName: e._fileName, mimeType: e._mimeType, duration: e.duration, transcriptSegments: e._segments,
        creatorPeerId: e._creatorPeerId, transcribingPeerId: e._transcribingPeerId, audio: e.audioData,
      };
    case 8:
      return {
        frameUuid: e.frameUuid, blockId: e.blockId, detached: e._detached, savedOutput: e._savedOutput,
        autoSize: e._autoSize, width: e._width, height: e._height,
      };
    case 9:
      return { label: e.label, flagTypeId: e.flagTypeId };
    case 10:
      return { html: e._html, state: e._state.value, autoSize: e._autoSize, width: e._width, height: e._height };
    default:
      return {};
  }
}

/** The document as the Tauri reader presents it, from stored bytes (base first, then deltas). */
export function view(updates: Uint8Array[]): unknown {
  const doc = new Y.Doc();
  doc.clientID = 1;
  for (const update of updates) Y.applyUpdate(doc, update);
  const orphanFragments = [...doc.share.keys()]
    .filter((key) => key.startsWith('pf-') && doc.getXmlFragment(key).length > 0)
    .map((key) => key.slice(3));
  const ydoc = new YDocManager(doc);
  const refused: unknown[] = [];
  const safe: Y.Map<unknown>[] = [];
  ydoc.elements.forEach((value: any, arrayIndex) => {
    if (value instanceof Y.Map) safe.push(value);
    else refused.push({ arrayIndex, reason: 'not a map: Tauri fails to open the canvas' });
  });
  const binding = bindingFor(
    refused.length ? ({ elements: { length: safe.length, get: (i: number) => safe[i], observeDeep() {} }, doc } as any) : ydoc,
  );
  binding.hydrate();
  const elements = binding.elements;
  const created = new Set(elements.map((e: any) => e.yMap));
  ydoc.elements.forEach((value: any, arrayIndex) => {
    if (value instanceof Y.Map && !created.has(value)) {
      const type = value.get('type');
      const known = typeof type === 'number' && typeof value.get('uuid') === 'string' && getElementDescriptor(type);
      const shadowed = known && elements.some((e) => e.uuid === value.get('uuid'));
      refused.push({
        arrayIndex,
        reason: shadowed
          ? 'duplicate uuid: Tauri draws the later element twice instead'
          : known ? 'constructor throws: Tauri fails to open the canvas' : 'element not created',
        map: value.toJSON(),
      });
    }
  });
  const pdfs = new Map(elements.filter((e) => e.type === 4).map((e: any) => [e.uuid, e]));
  const frames = elements.filter((e) => e.type === 3).map((e) => e.uuid);
  const pages: Record<string, unknown> = {};
  const seen = elements.map((element: any, paintIndex) => {
    const yMap: Y.Map<unknown> = element.yMap;
    const anchor = element.pageAnchor ?? null;
    let anchorView: unknown;
    if (anchor?.kind === 'pdf') {
      const pdf: any = pdfs.get(anchor.frameId);
      if (pdf) element.anchorOrigin = () => pdf.getAnchorOrigin(anchor);
      const origin = pdf?.getAnchorOrigin(anchor) ?? null;
      anchorView = { ...anchor, pageFound: origin !== null, pageOrigin: origin };
    } else if (anchor && typeof anchor !== 'object') {
      anchorView = { kind: 'malformed', value: anchor };
    } else if (anchor) {
      const { position, blockPosition, ...rest } = anchor;
      const frameFound = frames.includes(anchor.frameId);
      anchorView = { kind: 'text', ...rest, frameFound, ...(frameFound ? textAnchor(doc, anchor) : {}) };
    }
    return {
      paintIndex,
      arrayIndex: ydoc.elements.toArray().indexOf(yMap),
      type: element.type,
      uuid: element.uuid,
      keys: [...yMap.keys()].sort(),
      zOrder: yMap.get('zOrder'),
      locked: element.locked,
      offset: element.offset,
      scale: element.scale,
      rotation: element.rotation,
      ...(anchor !== null || yMap.has('pageAnchor') ? { anchor: anchorView ?? null, makesSpace: element.makesSpace } : {}),
      ...content(element, yMap),
    };
  });
  for (const uuid of frames) {
    const format = frameFormat(doc, uuid);
    const { pm } = textState(doc, uuid);
    if (format < 3) {
      // What Tauri's one-off format migration turns it into.
      const copy = new Y.Doc();
      copy.clientID = 1;
      Y.applyUpdate(copy, Y.encodeStateAsUpdate(doc));
      const map = copy.getArray<Y.Map<unknown>>('elements').toArray().find((m) => m.get('uuid') === uuid)!;
      migratePageFrame(map, copy.getXmlFragment(`pf-${uuid}`));
      pages[uuid] = { format, doc: pm.toJSON(), migrated: textState(copy, uuid).pm.toJSON() };
      continue;
    }
    const after = fixed(pm).doc;
    pages[uuid] = {
      doc: after.toJSON(),
      ...(after === pm ? {} : { docBeforeFixTables: pm.toJSON() }),
      tables: tables(after),
    };
  }
  return neutral({
    canvasStyle: getCanvasStyleOverride(doc),
    elements: seen,
    refused,
    pages,
    orphanFragments: orphanFragments.filter((id) => !frames.includes(id)),
  });
}

export function emit(name: string, base: Uint8Array, deltas: Uint8Array[] = [], media: Uint8Array[] = []): void {
  mkdirSync(OUT, { recursive: true });
  writeFileSync(path.join(OUT, `${name}.yjs`), base);
  deltas.forEach((d, i) => writeFileSync(path.join(OUT, `${name}.${i + 1}.update`), d));
  for (const bytes of media) {
    mkdirSync(path.join(OUT, `${name}.media`), { recursive: true });
    writeFileSync(path.join(OUT, `${name}.media`, `${sha256(bytes)}.media`), bytes);
  }
  const resolved = media.length ? [inline(base, name), ...deltas] : [base, ...deltas];
  writeFileSync(path.join(OUT, `${name}.json`), `${JSON.stringify(view(resolved), null, 1)}\n`);
}

const PREFIX = Buffer.from('\0myelin-media:');

// Port of the walk in src-tauri/src/repository_engine/media.rs `rewrite`: values change, struct ids do not.
export function rewriteBinary(update: Uint8Array, replace: (bytes: Uint8Array) => Uint8Array | null): Uint8Array {
  let next = 0;
  const byte = () => update[next++];
  const num = () => {
    let value = 0;
    let scale = 1;
    let b: number;
    do {
      b = byte();
      value += (b & 0x7f) * scale;
      scale *= 128;
    } while (b >= 128);
    return value;
  };
  const buf = () => {
    const length = num();
    next += length;
    return update.subarray(next - length, next);
  };
  const parts: Uint8Array[] = [];
  let copied = 0;
  const clients = num();
  for (let c = 0; c < clients; c++) {
    const structs = num();
    num(); num();
    for (let s = 0; s < structs; s++) {
      const info = byte();
      if (info === 0 || info === 10) { num(); continue; }
      if (info & 0x80) { num(); num(); }
      if (info & 0x40) { num(); num(); }
      if (!(info & 0xc0)) {
        if (num() === 1) buf();
        else { num(); num(); }
        if (info & 0x20) buf();
      }
      const kind = info & 0x0f;
      if (kind === 1) num();
      else if (kind === 3) {
        const start = next;
        const bytes = buf();
        const replacement = replace(bytes);
        if (replacement) {
          const length: number[] = [];
          for (let n = replacement.length; ; n = Math.floor(n / 128)) {
            length.push(n >= 128 ? (n % 128) | 0x80 : n);
            if (n < 128) break;
          }
          parts.push(update.subarray(copied, start), Uint8Array.from(length), replacement);
          copied = next;
        }
      } else if (kind === 4 || kind === 5) buf();
      else if (kind === 6) { buf(); buf(); }
      else if (kind === 7) { if (byte() === 3) buf(); }
      else if (kind === 8) {
        const decoder = { arr: update, pos: next };
        const count = num();
        decoder.pos = next;
        for (let i = 0; i < count; i++) readAny(decoder);
        next = decoder.pos;
      } else throw new Error(`unexpected content ${kind}`);
    }
  }
  parts.push(update.subarray(copied));
  return new Uint8Array(Buffer.concat(parts));
}

function readAny(decoder: { arr: Uint8Array; pos: number }): void {
  const num = () => {
    let value = 0;
    let scale = 1;
    let b: number;
    do { b = decoder.arr[decoder.pos++]; value += (b & 0x7f) * scale; scale *= 128; } while (b >= 128);
    return value;
  };
  const skip = () => { const n = num(); decoder.pos += n; };
  const tag = decoder.arr[decoder.pos++];
  if (tag === 125) { while (decoder.arr[decoder.pos++] >= 128); }
  else if (tag === 124) decoder.pos += 4;
  else if (tag === 123 || tag === 122) decoder.pos += 8;
  else if (tag === 119 || tag === 116) skip();
  else if (tag === 118) { for (let n = num(); n > 0; n--) { skip(); readAny(decoder); } }
  else if (tag === 117) { for (let n = num(); n > 0; n--) readAny(decoder); }
}

export function extract(update: Uint8Array, min = 64 * 1024) {
  const media: Uint8Array[] = [];
  const document = rewriteBinary(update, (bytes) => {
    if (bytes.length < min) return null;
    media.push(bytes.slice());
    return Buffer.concat([PREFIX, Buffer.from(sha256(bytes))]);
  });
  return { document, media };
}

export function inline(update: Uint8Array, name: string): Uint8Array {
  return rewriteBinary(update, (bytes) => {
    if (bytes.length !== PREFIX.length + 64 || !PREFIX.equals(bytes.subarray(0, PREFIX.length))) return null;
    const hash = Buffer.from(bytes.subarray(PREFIX.length)).toString();
    return new Uint8Array(readFileSync(path.join(OUT, `${name}.media`, `${hash}.media`)));
  });
}
