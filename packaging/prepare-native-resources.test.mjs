import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { prepareNativeResources, skillFiles } from './prepare-native-resources.mjs';

async function fixture(t) {
  const root = await mkdtemp(path.join(os.tmpdir(), 'rallysmith-resources-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  async function write(relative, bytes) {
    const filename = path.join(root, relative);
    await mkdir(path.dirname(filename), { recursive: true });
    await writeFile(filename, bytes);
  }
  await write('apps/dashboard/dist/page/runtime.html', '<main>current dashboard</main>');
  await write('apps/dashboard/dist/page/runtime.js', 'currentDashboard();');
  for (const relative of skillFiles) await write(`packages/skills/${relative}`, relative);
  await write('packages/skills/start-team/agents/openai.yaml', 'display_name: Start team');
  await write('assets/brand/rallysmith-icon.svg', '<svg>brand</svg>');
  return { root, write };
}

test('native resources use dashboard build and shared source packages, replacing stale assets', async t => {
  const f = await fixture(t);
  await f.write('ui/runtime.html', 'obsolete root dashboard');
  await f.write('packages/skills/start-team/references/local-note.md', 'private fixture');
  await f.write('packages/skills/start-team/.env', 'ignored fixture');
  const output = await prepareNativeResources({ root: f.root });
  assert.equal(await readFile(path.join(output, 'dashboard/runtime.html'), 'utf8'), '<main>current dashboard</main>');
  assert.equal(await readFile(path.join(output, 'dashboard/runtime.js'), 'utf8'), 'currentDashboard();');
  assert.equal(await readFile(path.join(output, 'skills/start-team/agents/openai.yaml'), 'utf8'), 'display_name: Start team');
  await assert.rejects(readFile(path.join(output, 'skills/start-team/references/local-note.md')), { code: 'ENOENT' });
  await assert.rejects(readFile(path.join(output, 'skills/start-team/.env')), { code: 'ENOENT' });
  assert.equal(await readFile(path.join(output, 'brand/rallysmith-icon.svg'), 'utf8'), '<svg>brand</svg>');
  await writeFile(path.join(output, 'stale-resource'), 'previous candidate');
  await prepareNativeResources({ root: f.root });
  await assert.rejects(readFile(path.join(output, 'stale-resource')), { code: 'ENOENT' });
});

test('missing dashboard build fails clearly without accepting legacy UI or altering the prior bundle', async t => {
  const f = await fixture(t);
  const output = await prepareNativeResources({ root: f.root });
  await rm(path.join(f.root, 'apps/dashboard/dist/page/runtime.js'));
  await f.write('ui/runtime.js', 'obsoleteDashboard();');
  await assert.rejects(prepareNativeResources({ root: f.root }), /Missing dashboard build runtime.js.*npm run build:dashboard/);
  assert.equal(await readFile(path.join(output, 'dashboard/runtime.js'), 'utf8'), 'currentDashboard();');
});
