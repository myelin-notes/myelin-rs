import path from 'node:path';
import { fileURLToPath } from 'node:url';

const M = process.env.MYELIN;
if (!M) throw new Error('set MYELIN to the Tauri checkout');
const here = path.dirname(fileURLToPath(import.meta.url));

// This folder lives outside the Tauri checkout, so its bare imports need the exact files Tauri loads.
const pkg = (name, entry) => ({ find: new RegExp(`^${name}$`), replacement: `${M}/node_modules/${name}/${entry}` });

export default {
  root: here,
  cacheDir: path.join(process.env.TMPDIR ?? '/tmp', 'myelin-fixtures-vite'),
  resolve: {
    dedupe: ['yjs'],
    alias: [
      pkg('yjs', 'dist/yjs.mjs'),
      pkg('y-prosemirror', 'src/y-prosemirror.js'),
      pkg('prosemirror-model', 'dist/index.js'),
      pkg('prosemirror-state', 'dist/index.js'),
      pkg('prosemirror-tables', 'dist/index.js'),
      { find: /^pdfjs-dist.*$/, replacement: path.join(here, 'pdf-stub.ts') },
      { find: /^@myelin\/editor\/(.*)$/, replacement: `${M}/packages/editor/src/$1` },
      { find: /^@myelin\/shared\/(.*)$/, replacement: `${M}/packages/shared/src/$1` },
      { find: /^@\/(.*)$/, replacement: `${M}/src/$1` },
    ],
  },
  define: { __MOBILE_BUILD__: 'false', __MOBILE_PLATFORM__: 'null' },
  server: { fs: { allow: [M, here] } },
  test: { environment: 'node', globals: true, fileParallelism: false, setupFiles: [path.join(here, 'setup.ts')], include: ['*.test.ts'] },
};
