import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readFile, readdir, rm, stat, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { buildRelease } from '../../../packaging/build-release.mjs';
import { npmCli, noticeFiles, packNpm, prepareNpm, repository } from '../../../packaging/prepare-npm.mjs';
import { skillFiles } from '../../../packaging/prepare-native-resources.mjs';

async function packNativeFixture(base, executable, platform, arch) {
  const server = await readFile(executable);
  const headerLength = platform === 'win32' ? server.readUInt32LE(0x3c) + 6 : 64;
  const desktop = Buffer.concat([server.subarray(0, headerLength), Buffer.from('desktop fixture')]);
  const desktopExecutable = path.join(base, 'desktop-header-fixture');
  await writeFile(desktopExecutable, desktop);
  const digest = bytes => createHash('sha256').update(bytes).digest('hex');
  return buildRelease({ out: path.join(base, 'output'), nativeBuild: { executable, desktopExecutable,
    platform, arch, version: '0.1.8', sha256: digest(server), desktopSha256: digest(desktop) } });
}

async function fixture(t) {
  const base = await mkdtemp(path.join(os.tmpdir(), 'rallysmith-package-'));
  t.after(() => rm(base, { recursive: true, force: true }));
  const env = { ...process.env, npm_config_cache: path.join(base, 'npm-cache'), npm_config_userconfig: path.join(base, 'npmrc'), npm_config_globalconfig: path.join(base, 'global-npmrc'), npm_config_update_notifier: 'false' };
  const npm = await npmCli();
  const run = (args, cwd = base) => {
    const result = spawnSync(process.execPath, [npm, ...args], { cwd, env, encoding: 'utf8', timeout: 60_000, maxBuffer: 8 * 1024 * 1024 });
    assert.ifError(result.error);
    return result;
  };
  return { base, env, run };
}

test('root npm archive includes the thin launcher, five skills and notices without the legacy installer', async t => {
  const f = await fixture(t);
  const staged = await prepareNpm({ out: path.join(f.base, 'output'), pack: false, env: f.env });
  await writeFile(path.join(staged.rootDirectory, 'skills/start-team/.env'), 'ignored fixture');
  await writeFile(path.join(staged.rootDirectory, 'skills/start-team/references/local-note.md'), 'local fixture');
  const packed = await packNpm(staged.rootDirectory, path.join(f.base, 'output'), f.env);
  const names = packed.files.map(file => file.path);
  assert.ok(names.includes('cli.mjs'));
  assert.ok(names.includes('launcher.mjs'));
  assert.ok(names.includes('setup-wizard.mjs'));
  assert.ok(names.includes('setup-stage.mjs'));
  assert.ok(names.includes('README.md'));
  assert.equal(await readFile(path.join(staged.rootDirectory, 'README.md'), 'utf8'),
    await readFile(path.join(repository, 'packages/npm-launcher/README.md'), 'utf8'));
  assert.ok(!names.includes('packaging/build-native.mjs'));
  assert.ok(names.includes('LICENSE'));
  for (const filename of noticeFiles) assert.ok(names.includes(filename), `archive must include ${filename}`);
  for (const name of ['distribution', 'usage', 'host-support', 'release-policy', 'server', 'dashboard']) assert.ok(names.includes(`docs/${name}.md`));
  assert.ok(!names.some(name => /^(?:apps|packages|packaging|web|mailer|ui|tests|\.github|\.codegraph)\//.test(name)), 'published archive must use public artifact paths rather than source subtrees');
  for (const name of ['start-team', 'scoped-delegation', 'independent-review', 'submission-handoff', 'team-coordination']) assert.ok(names.includes(`skills/${name}/SKILL.md`));
  assert.ok(names.includes('skills/start-team/references/cli-workflow.md'));
  assert.deepEqual(names.filter(name => name.startsWith('skills/')).sort(), skillFiles.map(name => `skills/${name}`).sort());
  assert.ok(!names.some(name => /installer|posix-acl|installation\.json|(?:^|\/)(?:tests?|node_modules|\.git|\.codex|\.claude)(?:\/|$)/.test(name)));
  const root = JSON.parse(await readFile(path.join(staged.rootDirectory, 'package.json'), 'utf8'));
  assert.equal(root.scripts, undefined);
  assert.equal(root.rallysmith, undefined);
  assert.equal(root.name, 'rallysmith');
  assert.equal(root.private, undefined);
  assert.deepEqual(root.bin, { rallysmith: 'cli.mjs' });
  const workspace = JSON.parse(await readFile(path.join(repository, 'package.json'), 'utf8'));
  assert.equal(workspace.private, true);
  assert.equal(workspace.bin, undefined);
  assert.equal(workspace.optionalDependencies, undefined);
  const notices = await readFile(path.join(staged.rootDirectory, 'notices/THIRD-PARTY-NOTICES.md'), 'utf8');
  assert.ok(notices.includes('[Apache-2.0](../LICENSE)'));
  assert.ok(notices.includes('../docs/dashboard.md'));
  assert.ok(!notices.includes('../../apps/'));
  for (const filename of names.filter(name => name.endsWith('.md'))) {
    const document = await readFile(path.join(staged.rootDirectory, filename), 'utf8');
    for (const [, target] of document.matchAll(/\[[^\]]*\]\(([^\s)]+)\)/g)) {
      if (/^[a-z][a-z\d+.-]*:/i.test(target) || target.startsWith('#')) continue;
      const resolved = path.resolve(staged.rootDirectory, path.dirname(filename), target.split('#')[0]);
      assert.ok(await stat(resolved).catch(() => null), `${filename} must resolve archive link ${target}`);
    }
  }
  assert.equal(Object.keys(root.optionalDependencies).length, 6);
  assert.ok(Object.values(root.optionalDependencies).every(version => version === root.version));
  assert.deepEqual(await readdir(path.join(f.base, 'output')), ['distribution', 'rallysmith-0.1.8.tgz', 'root']);
  await writeFile(path.join(staged.rootDirectory, 'skills/start-team/stale.md'), 'previous candidate');
  await prepareNpm({ out: path.join(f.base, 'output'), pack: false });
  await assert.rejects(readFile(path.join(staged.rootDirectory, 'skills/start-team/stale.md')), { code: 'ENOENT' });
});

test('standalone npm archive retains its compatibility manifests while catalogs select the Windows marketplace package', async t => {
  const f = await fixture(t);
  const staged = await prepareNpm({ out: path.join(f.base, 'output'), pack: false, env: f.env });
  const packed = await packNpm(staged.rootDirectory, path.join(f.base, 'output'), f.env);
  const names = packed.files.map(file => file.path);
  for (const host of ['codex', 'claude']) {
    const manifestPath = `.${host}-plugin/plugin.json`;
    assert.ok(names.includes(manifestPath), `npm archive must contain ${manifestPath}`);
    const manifest = JSON.parse(await readFile(path.join(staged.rootDirectory, manifestPath), 'utf8'));
    assert.equal(manifest.version, '0.1.8');
    assert.equal(manifest.skills, './skills/');
    assert.equal(manifest.mcpServers, `./.${host}-plugin/mcp.json`);
    assert.ok(names.includes(manifest.mcpServers.slice(2)));
    if (host === 'codex') {
      for (const field of ['logo', 'composerIcon']) {
        assert.match(manifest.interface[field], /^\.\/assets\//);
        assert.ok(names.includes(manifest.interface[field].slice(2)), `archive must include ${field}`);
      }
    } else {
      assert.match(manifest.icon, /^\.\/assets\//);
      assert.ok(names.includes(manifest.icon.slice(2)), 'archive must include the Claude listing icon');
    }
    for (const skill of ['start-team', 'scoped-delegation', 'independent-review', 'submission-handoff', 'team-coordination']) {
      assert.ok(names.includes(`skills/${skill}/agents/openai.yaml`));
      assert.ok(names.includes(`skills/${skill}/assets/icon.svg`));
    }
    const mcp = JSON.parse(await readFile(path.join(staged.rootDirectory, manifest.mcpServers), 'utf8'));
    assert.deepEqual(mcp.mcpServers.rallysmith, { command: 'npx', args: ['-y', 'rallysmith@0.1.8', host === 'claude' ? 'claude-code' : host] });
    const catalogPath = host === 'codex' ? '.agents/plugins/marketplace.json' : '.claude-plugin/marketplace.json';
    const catalog = JSON.parse(await readFile(path.join(staged.distributionDirectory, catalogPath), 'utf8'));
    assert.deepEqual(catalog.plugins[0].source, {
      source: 'npm', package: '@piyeycorp/rallysmith-marketplace-win32-x64', version: '0.1.8', registry: 'https://registry.npmjs.org',
    });
    assert.ok(!names.includes(catalogPath), 'catalog belongs in the distribution artifact, not the plugin package');
    await assert.rejects(readFile(new URL(`../../../${manifestPath}`, import.meta.url)), { code: 'ENOENT' });
    await assert.rejects(readFile(new URL(`../../../${catalogPath}`, import.meta.url)), { code: 'ENOENT' });
  }
  assert.ok(!names.some(name => name.startsWith('packages/plugin/')));
  assert.deepEqual(await readdir(staged.distributionDirectory), ['.agents', '.claude-plugin']);
});

test('offline npm installs generated target and root tarballs and runs the real launcher using a Node-executable fixture', async t => {
  const f = await fixture(t);
  const built = await packNativeFixture(f.base, process.execPath, process.platform, process.arch);
  const installed = path.join(f.base, 'installed'); await mkdir(installed);
  const result = f.run(['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', '--no-package-lock', '--prefix', installed, built.rootTarball, built.platformTarball]);
  assert.equal(result.status, 0, result.stderr);
  const cli = path.join(installed, 'node_modules/rallysmith/cli.mjs');
  const nativeName = `@piyeycorp/rallysmith-${process.platform}-${process.arch}`;
  const native = JSON.parse(await readFile(path.join(installed, 'node_modules', nativeName, 'package.json'), 'utf8'));
  assert.deepEqual(native.os, [process.platform]); assert.deepEqual(native.cpu, [process.arch]);
  assert.equal(native.version, '0.1.8');
  const script = path.join(f.base, 'echo.cjs');
  await writeFile(script, "let input='';process.stdin.on('data',d=>input+=d);process.stdin.on('end',()=>console.log(JSON.stringify({args:process.argv.slice(2),input})));process.exitCode=17;");
  const launched = spawnSync(process.execPath, [cli, script, 'setup', '--home', 'space path', 'codex', 'claude', '--ui'], { cwd: installed, env: f.env, input: 'stdio fixture\n', encoding: 'utf8', timeout: 10_000 });
  assert.ifError(launched.error);
  assert.equal(launched.status, 17, launched.stderr);
  assert.deepEqual(JSON.parse(launched.stdout), { args: ['setup', '--home', 'space path', 'codex', 'claude', '--ui'], input: 'stdio fixture\n' });
  const viaBin = f.run(['exec', '--offline', '--', 'rallysmith', script, '--help'], installed);
  assert.equal(viaBin.status, 17, viaBin.stderr);
  assert.deepEqual(JSON.parse(viaBin.stdout), { args: ['--help'], input: '' });
  // Removing only npm's platform package produces an actionable error; no downloader runs.
  await rm(path.join(installed, 'node_modules', nativeName), { recursive: true });
  const missing = spawnSync(process.execPath, [cli, '--help'], { cwd: installed, env: f.env, encoding: 'utf8', timeout: 10_000 });
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /Missing optional native package.*npm optional dependencies/);
});

test('npm rejects a generated incompatible OS package from header fixtures without installing another architecture', async t => {
  const f = await fixture(t);
  const platform = process.platform === 'win32' ? 'linux' : 'win32';
  const bytes = Buffer.alloc(128);
  if (platform === 'win32') { bytes.write('MZ'); bytes.writeUInt32LE(64, 0x3c); bytes.write('PE\0\0', 64); bytes.writeUInt16LE(0x8664, 68); }
  else { bytes.set([0x7f, 0x45, 0x4c, 0x46, 2, 1]); bytes.writeUInt16LE(62, 18); }
  const executable = path.join(f.base, 'header-only-fixture'); await writeFile(executable, bytes);
  const built = await packNativeFixture(f.base, executable, platform, 'x64');
  const result = f.run(['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', '--no-package-lock', '--prefix', path.join(f.base, 'installed'), built.platformTarball]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /EBADPLATFORM|Unsupported platform/);
});

test('npm rejects same-OS wrong-CPU package metadata from header fixtures', async t => {
  const f = await fixture(t);
  const arch = process.arch === 'x64' ? 'arm64' : 'x64';
  const bytes = Buffer.alloc(128);
  if (process.platform === 'win32') { bytes.write('MZ'); bytes.writeUInt32LE(64, 0x3c); bytes.write('PE\0\0', 64); bytes.writeUInt16LE(arch === 'arm64' ? 0xaa64 : 0x8664, 68); }
  else if (process.platform === 'linux') { bytes.set([0x7f, 0x45, 0x4c, 0x46, 2, 1]); bytes.writeUInt16LE(arch === 'arm64' ? 183 : 62, 18); }
  else { bytes.writeUInt32LE(0xfeedfacf); bytes.writeUInt32LE(arch === 'arm64' ? 0x0100000c : 0x01000007, 4); }
  const executable = path.join(f.base, 'header-only-fixture'); await writeFile(executable, bytes);
  const built = await packNativeFixture(f.base, executable, process.platform, arch);
  const result = f.run(['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', '--no-package-lock', '--prefix', path.join(f.base, 'installed'), built.platformTarball]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /EBADPLATFORM|Unsupported platform/);
});
