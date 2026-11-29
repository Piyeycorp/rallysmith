import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, writeFile, rm } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import os from 'node:os';
import path from 'node:path';
import { prepareRelease, publishNpm } from './publish-release.mjs';

const version = '1.2.3';
const nativeNames = ['@piyeycorp/rallysmith-win32-x64', '@piyeycorp/rallysmith-linux-x64'];
const dependencies = Object.fromEntries(nativeNames.map(name => [name, version]));

async function fixtures(t, { linuxVersion = version, launcherDependencies = dependencies } = {}) {
  const base = await mkdtemp(path.join(os.tmpdir(), 'rallysmith-publish-'));
  t.after(() => rm(base, { recursive: true, force: true }));
  const { join } = path;
  const artifacts = join(base, 'artifacts');
  const out = join(base, 'release');
  async function pack(runner, name, fields) {
    const folder = join(base, 'src', 'package');
    await mkdir(folder, { recursive: true });
    await writeFile(join(folder, 'package.json'), JSON.stringify({ name, version, ...fields }));
    const assetDir = join(artifacts, 'rallysmith-npm-' + runner);
    await mkdir(assetDir, { recursive: true });
    const tarball = join(assetDir, name.replace('@', '').replace('/', '-') + '-' + version + '.tgz');
    const bytes = execFileSync('tar', ['-czf', '-', 'package'], { cwd: path.dirname(folder) });
    await writeFile(tarball, bytes);
  }
  await pack('windows-latest', nativeNames[0], { os: ['win32'], cpu: ['x64'] });
  await pack('ubuntu-latest', nativeNames[1], { version: linuxVersion, os: ['linux'], cpu: ['x64'] });
  await pack('ubuntu-latest', 'rallysmith', { optionalDependencies: launcherDependencies });
  return { artifacts, out, version };
}

test('stages one qualified tarball per native target and exactly one launcher, in publication order', async t => {
  const plan = await prepareRelease(await fixtures(t));
  assert.deepEqual(plan.map(entry => entry.name), [...nativeNames, 'rallysmith']);
  assert.ok(plan.every(entry => entry.integrity.startsWith('sha512-')));
});

test('fails before publication if a native artifact has the wrong version', async t => {
  await assert.rejects(prepareRelease(await fixtures(t, { linuxVersion: '1.2.2' })), /expected.*1\.2\.3/i);
});

test('rejects a launcher that points to a different native version', async t => {
  await assert.rejects(prepareRelease(await fixtures(t, { launcherDependencies: { ...dependencies, [nativeNames[0]]: '1.2.2' } })), /must pin/i);
});

test('retries skip already-published bytes and publish the launcher last', async () => {
  const plan = [...nativeNames, 'rallysmith'].map((name, i) => ({ name, version, integrity: 'digest-' + i, file: 'file-' + i }));
  const existing = new Map([[nativeNames[0], 'digest-0']]);
  const writes = [];
  await publishNpm(plan, {
    integrity: async entry => existing.get(entry.name),
    latest: async () => '1.2.2',
    publish: async entry => { existing.set(entry.name, entry.integrity); writes.push(entry.name); },
  });
  assert.deepEqual(writes, [nativeNames[1], 'rallysmith']);
});

test('an existing version with different bytes blocks all writes', async () => {
  const plan = [...nativeNames, 'rallysmith'].map(name => ({ name, version, integrity: 'expected' }));
  await assert.rejects(publishNpm(plan, {
    integrity: async entry => entry.name === 'rallysmith' ? 'other' : undefined,
    latest: async () => undefined,
    publish: async () => assert.fail('publish called before checking the whole plan'),
  }), /different bytes/i);
});

test('does not move latest backwards when resuming a missing version', async () => {
  const plan = [{ name: 'rallysmith', version, integrity: 'expected' }];
  await assert.rejects(publishNpm(plan, {
    integrity: async () => undefined,
    latest: async () => '1.10.0',
    publish: async () => assert.fail('would move latest backwards'),
  }), /newer version/i);
});
