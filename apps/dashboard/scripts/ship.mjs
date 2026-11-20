// Updates bundled notices and stages the finished dashboard for the native build:
//   dist/page/runtime.html, runtime.js  -> ../../dist/native-resources/dashboard/
//   dist/page/bundled-notices.md        -> ../../packaging/notices/THIRD-PARTY-NOTICES.md (between markers)
// Run through `pnpm ship`, which builds first.
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const NOTICES = fileURLToPath(new URL('../../../packaging/notices/THIRD-PARTY-NOTICES.md', import.meta.url));
const BEGIN = '<!-- BEGIN generated: web bundled notices -->';
const END = '<!-- END generated: web bundled notices -->';
const doc = readFileSync(NOTICES, 'utf8');
const start = doc.indexOf(BEGIN);
const end = doc.indexOf(END);
if (start < 0 || end < start) throw new Error(`${NOTICES} lacks the generated-notices markers`);
const eol = doc.includes('\r\n') ? '\r\n' : '\n';
const body = readFileSync('dist/page/bundled-notices.md', 'utf8').trim().replace(/\r?\n/g, eol);
writeFileSync(NOTICES, doc.slice(0, start + BEGIN.length) + eol + eol + body + eol + eol + doc.slice(end));
execFileSync(process.execPath, [fileURLToPath(new URL('../../../packaging/prepare-native-resources.mjs', import.meta.url))], { stdio: 'inherit' });
console.log('shipped: dist/native-resources/dashboard, packaging/notices/THIRD-PARTY-NOTICES.md');
