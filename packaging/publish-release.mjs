#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const stable = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const registry = 'https://registry.npmjs.org/';
const targets = [
  { runner: 'windows-latest', name: '@piyeycorp/rallysmith-win32-x64', os: 'win32' },
  { runner: 'ubuntu-latest', name: '@piyeycorp/rallysmith-linux-x64', os: 'linux' },
];

export async function prepareRelease({ artifacts, out, version }) {
  if (!stable.test(version)) throw new Error('Expected a stable package version (X.Y.Z)');
  const packages = [...targets, { runner: 'ubuntu-latest', name: 'rallysmith' }];
  const plan = [];
  await mkdir(out);
  for (const { runner, name, os } of packages) {
    const filename = name.replace(/^@/, '').replace('/', '-') + '-' + version + '.tgz';
    const source = path.join(artifacts, 'rallysmith-npm-' + runner, filename);
    // GNU tar interprets Windows drive letters in archive filenames as remote hosts.
    const bytes = await readFile(source);
    const pkg = JSON.parse(execFileSync('tar', ['-xzOf', '-', 'package/package.json'],
      { input: bytes, encoding: 'utf8', maxBuffer: 1024 * 1024 }));
    if (pkg.name !== name || pkg.version !== version) throw new Error('Expected ' + name + '@' + version + ' in ' + filename);
    if (os && (JSON.stringify(pkg.os) !== JSON.stringify([os]) || JSON.stringify(pkg.cpu) !== '["x64"]')) {
      throw new Error('Unexpected native platform in ' + filename);
    }
    if (!os) {
      for (const target of targets) {
        if (pkg.optionalDependencies?.[target.name] !== version) throw new Error('Launcher must pin ' + target.name + '@' + version);
      }
    }
    await writeFile(path.join(out, filename), bytes);
    plan.push({ name, version, file: filename,
      integrity: 'sha512-' + createHash('sha512').update(bytes).digest('base64'),
      sha256: createHash('sha256').update(bytes).digest('hex') });
  }
  await writeFile(path.join(out, 'SHA256SUMS.txt'), plan.map(p => p.sha256 + '  ' + p.file).join('\n') + '\n');
  return plan;
}

function isNewer(installed, candidate) {
  // npm can set latest to a prerelease; compare its numeric core in that case.
  const core = installed.split(/[-+]/, 1)[0];
  if (!stable.test(core)) throw new Error('Unexpected latest version: ' + installed);
  const parts = core.split('.').map(BigInt);
  const expected = candidate.split('.').map(BigInt);
  const first = parts.findIndex((part, i) => part !== expected[i]);
  return first !== -1 && parts[first] > expected[first];
}

export async function publishNpm(plan, client) {
  const missing = [];
  for (const entry of plan) {
    const existing = await client.integrity(entry);
    if (existing === entry.integrity) continue;
    if (existing !== undefined) throw new Error(entry.name + '@' + entry.version + ' already exists with different bytes');
    const latest = await client.latest(entry);
    if (latest !== undefined && isNewer(latest, entry.version)) throw new Error(entry.name + ' has a newer version tagged latest: ' + latest);
    missing.push(entry);
  }
  for (const entry of missing) {
    await client.publish(entry);
    if (await client.integrity(entry, true) !== entry.integrity) {
      throw new Error('Could not verify registry integrity for ' + entry.name + '@' + entry.version);
    }
  }
}

function registryValue(spec, field) {
  let result;
  try {
    result = execFileSync('npm', ['view', spec, field, '--json', '--prefer-online', '--registry=' + registry],
      { encoding: 'utf8', timeout: 45_000, stdio: ['ignore', 'pipe', 'pipe'] });
  } catch (error) {
    if (/\bnpm (?:error|ERR!) code E404\b/.test(String(error.stderr))) return undefined;
    throw error;
  }
  if (result.trim() === '') return undefined;
  const value = JSON.parse(result);
  if (typeof value !== 'string') throw new Error('Unexpected npm metadata for ' + spec + ' (' + field + ')');
  return value;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [, , mode, artifacts, out, version] = process.argv;
  if (!['check', 'npm'].includes(mode) || !artifacts || !out || !version) {
    throw new Error('Usage: node packaging/publish-release.mjs <check|npm> ARTIFACTS OUT VERSION');
  }
  const plan = await prepareRelease({ artifacts, out, version });
  for (const entry of plan) console.log(entry.name + '@' + entry.version + ' ' + entry.sha256);
  if (mode === 'npm') {
    if (process.env.GITHUB_ACTIONS !== 'true' || process.env.GITHUB_EVENT_NAME !== 'push'
        || process.env.GITHUB_REF !== 'refs/tags/v' + version || process.env.GITHUB_REPOSITORY !== 'Piyeycorp/rallysmith') {
      throw new Error('npm publication is only allowed from a matching release tag in Piyeycorp/rallysmith');
    }
    await publishNpm(plan, {
      latest: entry => registryValue(entry.name + '@latest', 'version'),
      integrity: async (entry, wait = false) => {
        for (let attempt = 0; ; attempt++) {
          const integrity = registryValue(entry.name + '@' + entry.version, 'dist.integrity');
          if (integrity !== undefined || !wait || attempt >= 5) return integrity;
          await new Promise(resolve => setTimeout(resolve, 3000));
        }
      },
      publish: entry => execFileSync('npm', ['publish', path.resolve(out, entry.file),
        '--access=public', '--tag=latest', '--ignore-scripts', '--registry=' + registry], { stdio: 'inherit', timeout: 120_000 }),
    });
  }
}
