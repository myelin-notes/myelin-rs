import { setPlatform } from '@myelin/editor/platform';

class Rect {
  left: number; top: number; right: number; bottom: number;
  constructor(public x = 0, public y = 0, public width = 0, public height = 0) {
    this.left = Math.min(x, x + width); this.top = Math.min(y, y + height);
    this.right = Math.max(x, x + width); this.bottom = Math.max(y, y + height);
  }
}
const g = globalThis as any;
g.DOMRect = Rect;
g.Path2D = class { moveTo() {} lineTo() {} quadraticCurveTo() {} closePath() {} };
// Only PNGs are decoded: the size is all the image element keeps.
g.createImageBitmap = async (blob: Blob) => {
  const view = new DataView(await blob.arrayBuffer());
  return { width: view.getUint32(16), height: view.getUint32(20), close() {} };
};
Date.now = () => 1_750_000_000_000;
// Formula boxes need a browser layout; the element stores no size.
vi.mock('@myelin/editor/page-frame/pm/math/latex-probe', () => ({
  mountLatexProbe: () => ({ node: { getBoundingClientRect: () => new Rect(0, 0, 80, 24) }, cleanup() {} }),
}));
// pdf.js is stubbed out, so every PDF load logs a failure.
console.error = () => {};
console.warn = () => {};
// Text boxes wrap on load for a cached box that is never stored.
g.OffscreenCanvas = class {
  getContext() { return { font: '', measureText: (text: string) => ({ width: text.length * 8 }) }; }
};
// No code runner: widget frames never load, so their HTML stays inert.
setPlatform({} as never);
