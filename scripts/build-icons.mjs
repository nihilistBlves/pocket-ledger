// Regenerates src-tauri/icons, public/favicon.ico and public/logo.svg (title bar) from assets/. Run: node scripts/build-icons.mjs
// Sizes up to 32 px come from the simplified drawing; fine details blur below that.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';

const ICONS = 'src-tauri/icons';
const TMP = 'tmp/icons';
const cli = createRequire(import.meta.url).resolve('@tauri-apps/cli/tauri.js');

function generate(source, out) {
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  execFileSync(process.execPath, [cli, 'icon', source, '--output', out], { stdio: 'pipe' });
}

function readIco(file) {
  const b = readFileSync(file);
  return Array.from({ length: b.readUInt16LE(4) }, (_, i) => {
    const head = b.subarray(6 + i * 16, 22 + i * 16);
    const offset = head.readUInt32LE(12);
    return { size: head[0] || 256, head: Buffer.from(head), data: b.subarray(offset, offset + head.readUInt32LE(8)) };
  });
}

function writeIco(file, entries) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(entries.length, 4);
  let offset = 6 + entries.length * 16;
  for (const e of entries) {
    e.head.writeUInt32LE(offset, 12);
    offset += e.data.length;
  }
  writeFileSync(file, Buffer.concat([header, ...entries.map((e) => e.head), ...entries.map((e) => e.data)]));
}

generate('assets/icon-source.svg', join(TMP, 'full'));
generate('assets/icon-source-small.svg', join(TMP, 'small'));

// Desktop files only; the android/ and ios/ folders are not used
for (const name of readdirSync(join(TMP, 'full'))) {
  if (statSync(join(TMP, 'full', name)).isFile()) copyFileSync(join(TMP, 'full', name), join(ICONS, name));
}
copyFileSync(join(TMP, 'small/32x32.png'), join(ICONS, '32x32.png'));

const small = readIco(join(TMP, 'small/icon.ico'));
const merged = readIco(join(TMP, 'full/icon.ico')).map((e) => (e.size <= 32 ? small.find((s) => s.size === e.size) : e));
writeIco(join(ICONS, 'icon.ico'), merged);
copyFileSync(join(ICONS, 'icon.ico'), 'public/favicon.ico');
copyFileSync('assets/icon-source-small.svg', 'public/logo.svg');
rmSync(TMP, { recursive: true, force: true });
console.log(`icons written; icon.ico sizes: ${merged.map((e) => e.size).join(', ')}`);
