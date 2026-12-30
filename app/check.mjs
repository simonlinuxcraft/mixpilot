// Checks no compiler does: every UI text has an English version, and the numbers that must agree
// across files do. Run from the repository root: node app/check.mjs
import { readFileSync } from 'node:fs';

const read = (p) => readFileSync(new URL(`../${p}`, import.meta.url), 'utf8');
const fails = [];

// i18n: German texts are the keys, see app/ui/i18n.js
const { EN, SAME } = new Function('window', 'navigator', 'document', `${read('app/ui/i18n.js')}; return { EN, SAME };`)({}, { language: 'de' }, {});
const texts = new Set();
for (const f of ['app/ui/app.js', 'app/ui/bugreport.js']) {
  for (const m of read(f).matchAll(/\bt\(\s*'((?:[^'\\]|\\.)*)'/g)) texts.add(m[1].replace(/\\(.)/g, '$1'));
}
for (const f of ['app/ui/index.html', 'app/ui/bugreport.html']) {
  const html = read(f).replace(/<!--[\s\S]*?-->|<(script|style)[\s\S]*?<\/\1>/g, '');
  for (const m of html.matchAll(/\s(?:title|aria-label|placeholder)="([^"]*)"/g)) texts.add(m[1]);
  for (const m of html.matchAll(/>([^<]+)</g)) texts.add(m[1].trim());
}
const decode = (s) => s.replace(/&amp;/g, '&').replace(/&quot;/g, '"').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&nbsp;/g, ' ');
for (const raw of texts) {
  const s = decode(raw);
  // numbers, units and symbols need no translation
  if (/\p{L}{3}/u.test(s) && !(s in EN) && !SAME.has(s)) fails.push(`no English text for: ${s}`);
}

// one version everywhere, and a what's new entry for it
const versions = {
  'core/Cargo.toml': read('core/Cargo.toml').match(/^version = "(.+)"/m)?.[1],
  'app/Cargo.toml': read('app/Cargo.toml').match(/^version = "(.+)"/m)?.[1],
  'app/tauri.conf.json': JSON.parse(read('app/tauri.conf.json')).version,
  'snap/snapcraft.yaml': read('snap/snapcraft.yaml').match(/^version: '(.+)'/m)?.[1],
  'NEWS in app/ui/app.js': read('app/ui/app.js').match(/const NEWS = \[[\s\S]*?version: '(.+)'/)?.[1],
  'CHANGELOG.md': read('CHANGELOG.md').match(/^## (\S+) - /m)?.[1],
};
if (new Set(Object.values(versions)).size !== 1) fails.push(`versions differ: ${JSON.stringify(versions)}`);

// the app replaces a core whose state protocol differs, so both must name the same one
const proto = ['core', 'app'].map((d) => read(`${d}/src/main.rs`).match(/const STATE_PROTO: u(?:32|64) = (\d+);/)?.[1]);
if (!proto[0] || proto[0] !== proto[1]) fails.push(`STATE_PROTO differs: core ${proto[0]}, app ${proto[1]}`);

for (const f of fails) console.error(f);
console.log(fails.length ? `${fails.length} FAILED` : `ok: ${texts.size} texts, version ${versions['core/Cargo.toml']}, proto ${proto[0]}`);
process.exit(fails.length ? 1 : 0);
