// 本体（src/ と ui/）が医療の見本（examples/medical/）に依存していないことを確かめる。
// 本人の判断（2026-12-10）：医療の見本は本体に置くが、本体は医療に依存させない。
// 組み立てが見本に依存しないことは、CI で examples/medical を外して cargo build する手順で確かめる。
// ここでは、実行時にパスとして参照していないこと（試験のコードを除く）を確かめる。
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';

const root = path.resolve(import.meta.dirname, '..');
const MEDICAL = /examples\/medical|medical_examples\(/;

function files(dir, ext) {
  return fs.readdirSync(path.join(root, dir), { withFileTypes: true, recursive: true })
    .filter(e => e.isFile() && ext.some(x => e.name.endsWith(x)))
    .map(e => path.relative(root, path.join(e.parentPath, e.name)));
}

/** Rust のファイルのうち、最初の #[cfg(test)] より前（試験でないコード）にある参照の行。 */
export function productionReferences(text) {
  const lines = text.split('\n');
  const testStart = lines.findIndex(l => l.trim() === '#[cfg(test)]');
  const end = testStart === -1 ? lines.length : testStart;
  return lines.slice(0, end).map((l, i) => [i + 1, l]).filter(([, l]) => MEDICAL.test(l));
}

test('src の試験でないコードは医療の見本を参照しない', () => {
  const found = files('src', ['.rs']).flatMap(f => productionReferences(fs.readFileSync(path.join(root, f), 'utf8')).map(([n]) => `${f}:${n}`));
  assert.deepEqual(found, []);
});

test('ui は医療の見本を参照しない', () => {
  const found = files('ui', ['.js', '.html', '.css']).filter(f => MEDICAL.test(fs.readFileSync(path.join(root, f), 'utf8')));
  assert.deepEqual(found, []);
});

test('判定のしかた：試験のモジュールより後の参照は数えない', () => {
  assert.deepEqual(productionReferences('fn a() {}\n#[cfg(test)]\nmod tests { const P: &str = "examples/medical/x"; }'), []);
  assert.deepEqual(productionReferences('const P: &str = "examples/medical/x";\n#[cfg(test)]\nmod tests {}').map(([n]) => n), [1]);
});
