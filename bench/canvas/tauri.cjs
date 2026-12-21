// Run from myelin-rs with a dependency-installed sibling myelin checkout.
const assert = require("node:assert/strict");
const path = require("node:path");
const fs = require("node:fs");
const source = path.resolve(__dirname, "../../../myelin/packages/editor/src");
const fromEditor = require("node:module").createRequire(path.join(source, "index.ts"));
const { DOMRect, Path2D } = fromEditor("@napi-rs/canvas");
Object.assign(globalThis, { DOMRect, Path2D });

function loadEditor() {
  const result = fromEditor("esbuild").buildSync({
    stdin: {
      resolveDir: source,
      contents: `
        ${process.env.SPLIT ? 'export { EraserTool } from "./tools/eraser-tool";' : ''}
        export * as Y from "yjs";
        export { CanvasDocumentBinding } from "./canvas-document-binding";
        export { YDocManager } from "./ydoc-manager";
        export { StrokeElement } from "./elements/stroke-element";
      `,
    },
    define: { "import.meta.env": "{}" },
    bundle: true, format: "cjs", platform: "node", write: false,
  });
  const mod = { exports: {} };
  new Function("module", "exports", "require", result.outputFiles[0].text)(mod, mod.exports, fromEditor);
  return mod.exports;
}

const { Y, CanvasDocumentBinding, YDocManager, StrokeElement, EraserTool } = loadEditor();

function open(bytes) {
  const ydoc = new YDocManager();
  if (bytes) Y.applyUpdate(ydoc.doc, bytes);
  const binding = new CanvasDocumentBinding({
    ydoc,
    createElementFromYMap(map) {
      const stroke = new StrokeElement(map.get("uuid"), [], false, { color: "#000000", size: 2 });
      stroke.bindToYMap(map);
      return stroke;
    },
    initializeElement: (stroke, map) => stroke.bindToYMap(map),
    onChange() {},
    onRemoteChange() {},
    onElementRemoved() {},
  });
  binding.hydrate();
  return binding;
}

const [n, p, f] = process.argv.slice(2).map(Number);
assert(Number.isSafeInteger(n) && n >= 100 && [12, 96].includes(p) && [0, 10, 50].includes(f));
const result = { n, p, f, model: "T" };
function measure(key, fn) {
  const before = performance.now();
  const value = fn();
  result[key + "_ms"] = performance.now() - before;
  return value;
}

// V8 reports backing stores separately. Native canvas objects contribute only to RSS.
function memory(prefix) {
  global.gc();
  const { rss, heapUsed, arrayBuffers } = process.memoryUsage();
  result[prefix + "rss"] = rss;
  result[prefix + "alloc"] = heapUsed + arrayBuffers;
}

function key(i) {
  return "12345678-9abc-4def-8123-" + (i + 1).toString(16).padStart(12, "0");
}
function points(i, count = p, dy = 0) {
  const out = [];
  for (let j = 0; j < count; j++) {
    out.push((i % 50) * 240 + j * 2 + 0.25, Math.floor(i / 50) * 40 + ((j * 7 + i) % 13) * 0.5 + 0.25 + dy, 0.5);
  }
  return out;
}

function append(binding, i) {
  const stroke = binding.addElement(id => new StrokeElement(id, points(i), false, {
    color: "#111111", size: 2, simulatePressure: false,
  }));
  assert.equal(stroke.uuid, key(i));
  return stroke;
}

function project(binding) {
  for (const stroke of binding.elements) void stroke.boundingBox;
  return binding;
}

function save(binding) {
  return Y.encodeStateAsUpdate(binding.ydocManager.doc);
}

function build() {
  const canvas = measure("build", () => {
    const binding = open();
    for (let i = 0; i < n; i++) append(binding, i);
    return project(binding);
  });
  if (f) {
    const start = n - n * f / 100;
    measure("move_bulk", () => canvas.transact(() => {
      for (let i = start; i < n; i++) {
        const stroke = canvas.elements[i];
        stroke.translate(8, 4);
        void stroke.boundingBox;
      }
    }));
    measure("color_bulk", () => canvas.transact(() => {
      for (let i = start; i < n; i++) canvas.elements[i].setStrokeStyle({ color: "#3366ff" });
    }));
  } else {
    result.move_bulk_ms = result.color_bulk_ms = 0;
  }
  const bytes = measure("save", () => save(canvas));
  result.bytes = bytes.length;
  canvas.destroy();
  canvas.ydocManager.doc.destroy();
  return bytes;
}

function run() {
  memory("base_");
  const { SNAP_IN, SNAP_OUT } = process.env;
  assert(!(SNAP_IN && SNAP_OUT));
  let next = SNAP_IN ? n : 0;
  crypto.randomUUID = () => key(next++);
  let bytes = SNAP_IN ? new Uint8Array(fs.readFileSync(SNAP_IN)) : build();
  result.bytes = bytes.length;
  if (SNAP_OUT) {
    fs.writeFileSync(SNAP_OUT, bytes);
    console.log(JSON.stringify(result));
    return;
  }
  memory("saved_");
  const canvas = measure("load", () => project(open(bytes)));
  const { doc, undoManager } = canvas.ydocManager;
  assert.equal(canvas.elements.length, n);
  let original = canvas.elements[n - 1];
  assert.equal(original.uuid, key(n - 1));
  assert.equal(original.offset.x, f ? 8 : 0);
  assert.equal(original.strokeStyle.color, f ? "#3366ff" : "#111111");
  assert.deepEqual(original.yMap.get("points"), points(n - 1));
  original = null;
  memory("");
  const peer = project(open(bytes));
  bytes = null;
  memory("peer_");

  function op(name, edit, count = n + 1) {
    undoManager.stopCapturing();
    const sv = Y.encodeStateVector(doc);
    measure(name, () => {
      edit();
      void canvas.elements;
    });
    const delta = Y.encodeStateAsUpdate(doc, sv);
    result[name + "_bytes"] = delta.length;
    measure(name + "_remote", () => {
      Y.applyUpdate(peer.ydocManager.doc, delta);
      void peer.elements;
    });
    for (const binding of [canvas, peer]) assert.equal(binding.elements.length, count);
  }

  op("append", () => append(canvas, n));
  const tail = () => canvas.elements.slice(n - 100, n);
  op("move", () => canvas.transact(() => {
    for (const stroke of tail()) stroke.translate(4, 2);
  }));
  op("color", () => canvas.transact(() => {
    for (const stroke of tail()) stroke.setStrokeStyle({ color: "#cc2233" });
  }));
  op("replace", () => canvas.elements[n - 1].replacePoints(points(n - 1, p, 2)));
  op("erase", () => canvas.elements[n - 1].replacePoints(points(n - 1, p * 3 / 4, 2)));
  const check = binding => {
    const last = binding.getElementByUuid(key(n - 1));
    assert.equal(last.offset.x, f ? 12 : 4);
    assert.equal(last.strokeStyle.color, "#cc2233");
    assert.deepEqual(last.yMap.get("points"), points(n - 1, p * 3 / 4, 2));
  };
  check(canvas);
  check(peer);
  memory("history_");
  op("delete", () => canvas.deleteElements(tail()), n - 99);
  memory("delete_");
  result.deleted_bytes = save(canvas).length;
  op("undo", () => undoManager.undo());
  check(peer);
  check(canvas);
  memory("undo_");
  op("redo", () => undoManager.redo(), n - 99);
  memory("redo_");
  for (const binding of [canvas, peer]) {
    assert.equal(binding.getElementByUuid(key(n - 1)), null);
    assert.equal(binding.elements.at(-1).uuid, key(n));
  }
  if (process.env.SPLIT) {
    const mid = Math.floor(n / 4);
    const samples = points(mid);
    const eraser = new EraserTool(() => "");
    eraser.radius = 2;
    eraser.eraserStyle = "precise";
    eraser.growWhenScrubbing = false;
    const xy = { x: samples[3*p/2], y: samples[3*p/2+1] };
    op("split", () => eraser.update(canvas, {}, xy), n - 98);
    for (const binding of [canvas, peer]) {
      assert.equal(binding.elements[mid].uuid,key(mid));
      assert.equal(binding.elements[mid+2].uuid,key(mid+1));
    }
  }
  undoManager.clear();
  memory("cleared_");
  result.cleared_bytes = save(canvas).length;
  measure("paths", () => {
    for (const stroke of canvas.elements) void stroke.paintPath;
  });
  memory("paths_");
  // Concurrent, independent property edits on one surviving stroke.
  const a = canvas.elements[0], b = peer.elements[0];
  const state = Y.encodeStateVector(doc);
  a.translate(5, 7);
  b.setStrokeStyle({ color: "#abcdef" });
  const left = Y.encodeStateAsUpdate(doc, state);
  const right = Y.encodeStateAsUpdate(peer.ydocManager.doc, state);
  Y.applyUpdate(doc, right);
  Y.applyUpdate(peer.ydocManager.doc, left);
  for (const stroke of [a, b]) {
    assert.equal(stroke.offset.x, 5);
    assert.equal(stroke.strokeStyle.color, "#abcdef");
  }
  console.log(JSON.stringify(result));
}
run();
