import { existsSync, readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { inline, OUT, reseed, view } from './harness';

const names = readdirSync(OUT).filter((f) => f.endsWith('.yjs')).map((f) => f.slice(0, -4)).sort();

describe('every fixture reloads in the Tauri reader and matches its JSON', () => {
  it.each(names)('%s', (name) => {
    reseed(`verify/${name}`);
    const read = (file: string) => new Uint8Array(readFileSync(path.join(OUT, file)));
    let base = read(`${name}.yjs`);
    if (existsSync(path.join(OUT, `${name}.media`))) base = inline(base, name);
    const updates = [base];
    for (let i = 1; existsSync(path.join(OUT, `${name}.${i}.update`)); i++) updates.push(read(`${name}.${i}.update`));
    expect(view(updates)).toEqual(JSON.parse(readFileSync(path.join(OUT, `${name}.json`), 'utf8')));
  });
});
