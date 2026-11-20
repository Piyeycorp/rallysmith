// Untrusted agent text must only ever reach the page as text. React escapes it; this keeps
// the app's own code from opting out.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';

const files = (dir: string): string[] => readdirSync(dir).flatMap(name => {
  const path = join(dir, name);
  return statSync(path).isDirectory() ? files(path) : /\.(tsx?|css)$/.test(name) && !name.endsWith('.test.ts') ? [path] : [];
});

test('app source never writes raw HTML or evaluates strings', () => {
  const banned = /dangerouslySetInnerHTML|innerHTML|outerHTML|insertAdjacentHTML|document\.write|\beval\(|new Function\(/;
  const offenders = files('src').filter(f => banned.test(readFileSync(f, 'utf8')));
  expect(offenders).toEqual([]);
});

test('app source makes no network requests beyond the local app API', () => {
  const offenders = files('src').filter(f => /https?:\/\//.test(readFileSync(f, 'utf8').replace(/http:\/\/www\.w3\.org\/2000\/svg/g, '')));
  expect(offenders).toEqual([]);
});
