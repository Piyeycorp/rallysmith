import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { inflateRawSync } from 'node:zlib';
import { binaryTarget, buildRelease } from './build-release.mjs';
import { noticeFiles, packNpm } from './prepare-npm.mjs';

function pe() {
  const bytes = Buffer.alloc(128);
  bytes.write('MZ'); bytes.writeUInt32LE(64, 0x3c); bytes.write('PE\0\0', 64); bytes.writeUInt16LE(0x8664, 68);
  return bytes;
}
async function fixture(t) {
  const base = await mkdtemp(path.join(os.tmpdir(), 'rallysmith-release-'));
  t.after(() => rm(base, { recursive: true, force: true }));
  const executable = path.join(base, 'input.exe'); await writeFile(executable, pe());
  const desktopExecutable = path.join(base, 'desktop.exe');
  await writeFile(desktopExecutable, Buffer.concat([pe(), Buffer.from('desktop')]));
  const sha256 = file => readFile(file).then(bytes => createHash('sha256').update(bytes).digest('hex'));
  return { nativeBuild: { executable, desktopExecutable, platform: 'win32', arch: 'x64', version: '0.1.8',
    sha256: await sha256(executable), desktopSha256: await sha256(desktopExecutable) }, out: path.join(base, 'output'), pack: false };
}

test('header fixture platform packages retain exact bytes, SHA, strict version and OS/CPU metadata', async t => {
  const options = await fixture(t);
  const result = await buildRelease(options);
  const metadata = JSON.parse(await readFile(path.join(result.platformDirectory, 'package.json'), 'utf8'));
  const bytes = await readFile(options.nativeBuild.executable);
  assert.deepEqual(await readFile(path.join(result.platformDirectory, 'bin/rallysmith.exe')), bytes);
  assert.equal(metadata.name, '@piyeycorp/rallysmith-win32-x64');
  assert.equal(metadata.version, '0.1.8');
  assert.deepEqual(metadata.os, ['win32']); assert.deepEqual(metadata.cpu, ['x64']);
  assert.equal(metadata.rallysmith.sha256, createHash('sha256').update(bytes).digest('hex'));
  const desktopBytes = await readFile(options.nativeBuild.desktopExecutable);
  assert.equal(metadata.rallysmith.desktopExecutable, 'bin/rallysmith-desktop.exe');
  assert.deepEqual(await readFile(path.join(result.platformDirectory, metadata.rallysmith.desktopExecutable)), desktopBytes);
  assert.equal(metadata.rallysmith.desktopSha256, createHash('sha256').update(desktopBytes).digest('hex'));
  assert.equal(await readFile(path.join(result.platformDirectory, 'LICENSE'), 'utf8'), await readFile(new URL('../LICENSE', import.meta.url), 'utf8'));
  for (const filename of noticeFiles) {
    const platformBytes = await readFile(path.join(result.platformDirectory, filename));
    const rootBytes = await readFile(path.join(result.rootDirectory, filename));
    if (filename === 'notices/THIRD-PARTY-NOTICES.md') {
      assert.equal(platformBytes.toString('utf8'), rootBytes.toString('utf8').replaceAll('../docs/dashboard.md', 'https://github.com/Piyeycorp/rallysmith/blob/main/docs/dashboard.md'));
    } else assert.deepEqual(platformBytes, rootBytes);
    if (filename.endsWith('.md')) {
      for (const [, target] of platformBytes.toString('utf8').matchAll(/\[[^\]]*\]\(([^\s)]+)\)/g)) {
        if (/^[a-z][a-z\d+.-]*:/i.test(target) || target.startsWith('#')) continue;
        const resolved = path.resolve(result.platformDirectory, path.dirname(filename), target.split('#')[0]);
        assert.ok(await stat(resolved).catch(() => null), `${filename} must resolve native archive link ${target}`);
      }
    }
  }
  assert.ok(metadata.files.includes('notices/THIRD-PARTY-NOTICES.md'));
  assert.ok(!metadata.files.some(filename => filename.startsWith('packaging/')));
  const root = JSON.parse(await readFile(path.join(result.rootDirectory, 'package.json'), 'utf8'));
  assert.equal(Object.keys(root.optionalDependencies).length, 6);
  assert.ok(Object.values(root.optionalDependencies).every(v => v === root.version));
  assert.equal(result.distributionDirectory, path.join(options.out, 'distribution'));
  const catalog = JSON.parse(await readFile(path.join(result.distributionDirectory, '.agents/plugins/marketplace.json'), 'utf8'));
  assert.deepEqual(catalog.plugins[0].source, {
    source: 'npm', package: '@piyeycorp/rallysmith-marketplace-win32-x64', version: '0.1.8', registry: 'https://registry.npmjs.org',
  });
});

test('header fixtures cannot be mislabeled, duplicate packages overwritten, or versions mixed', async t => {
  const options = await fixture(t);
  const withBuild = fields => buildRelease({ ...options, nativeBuild: { ...options.nativeBuild, ...fields } });
  await assert.rejects(withBuild({ platform: 'linux' }), /does not match/);
  await assert.rejects(withBuild({ version: '../../escape' }), /version/i);
  await assert.rejects(withBuild({ version: '0.2.0' }), /version/i);
  const wrongDesktop = Buffer.from(pe());
  wrongDesktop.writeUInt16LE(0xaa64, 68);
  const desktopPath = options.nativeBuild.desktopExecutable;
  const desktopBytes = await readFile(desktopPath);
  await writeFile(desktopPath, wrongDesktop);
  await assert.rejects(buildRelease(options), /rallysmith-desktop does not match/);
  await writeFile(desktopPath, desktopBytes);
  const first = await buildRelease(options); const before = await readFile(path.join(first.platformDirectory, 'package.json'));
  await assert.rejects(buildRelease(options), /already exists/);
  assert.deepEqual(await readFile(path.join(first.platformDirectory, 'package.json')), before);
});

test('Windows marketplace package carries the same release binary for both hosts', async t => {
  const options = await fixture(t);
  const result = await buildRelease(options);
  assert.ok(result.marketplaceDirectory);
  const readJson = async filename => JSON.parse(await readFile(path.join(result.marketplaceDirectory, filename), 'utf8'));
  const manifest = await readJson('package.json');
  assert.equal(manifest.name, '@piyeycorp/rallysmith-marketplace-win32-x64');
  assert.deepEqual(manifest.os, ['win32']);
  assert.deepEqual(manifest.cpu, ['x64']);
  assert.equal(manifest.optionalDependencies, undefined);
  assert.equal(manifest.scripts, undefined);
  const codex = (await readJson('mcp.json')).mcpServers.rallysmith;
  const claude = (await readJson('.claude-plugin/mcp.json')).mcpServers.rallysmith;
  assert.deepEqual(codex, { type: 'stdio', command: './runtime/rallysmith.exe', args: ['codex-marketplace'] });
  const codexManifest = await readJson('.codex-plugin/plugin.json');
  assert.equal(codexManifest.mcpServers, './.codex-plugin/mcp.json');
  const codexOverlay = (await readJson(codexManifest.mcpServers)).mcpServers.rallysmith;
  assert.deepEqual(codexOverlay, {
    command: codex.command, args: codex.args, cwd: '.',
    env_vars: ['CODEX_HOME', 'RALLYSMITH_DATA_DIR'],
  });
  assert.deepEqual(claude, { command: '${CLAUDE_PLUGIN_ROOT}/runtime/rallysmith.exe', args: ['claude-code'] });
  assert.deepEqual(await readFile(path.join(result.marketplaceDirectory, codex.command)), await readFile(options.nativeBuild.executable));
  assert.deepEqual(await readFile(path.join(result.marketplaceDirectory, 'runtime/rallysmith-desktop.exe')), await readFile(options.nativeBuild.desktopExecutable));
  const packed = await packNpm(result.marketplaceDirectory, options.out);
  const names = packed.files.map(file => file.path);
  for (const name of ['plugin.json', 'mcp.json', '.codex-plugin/plugin.json', '.codex-plugin/mcp.json',
    '.claude-plugin/plugin.json', '.claude-plugin/mcp.json',
    'runtime/rallysmith.exe', 'runtime/rallysmith-desktop.exe', 'LICENSE', ...noticeFiles]) assert.ok(names.includes(name), name);
  assert.ok(!names.some(name => /(?:^|\/)(?:node_modules|launcher\.mjs|cli\.mjs)(?:\/|$)/.test(name)));
  for (const catalog of ['.agents/plugins/marketplace.json', '.claude-plugin/marketplace.json']) {
    const entry = JSON.parse(await readFile(path.join(result.distributionDirectory, catalog), 'utf8')).plugins[0];
    assert.equal(entry.source.package, manifest.name);
    assert.equal(entry.source.version, manifest.version);
  }
});

test('Windows x64 release emits a separate native Claude Desktop review bundle', async t => {
  const options = await fixture(t);
  const result = await buildRelease({ ...options, pack: true });
  assert.equal(result.claudeReviewBundle, path.join(options.out, 'rallysmith-review-0.1.8-win32-x64.mcpb'));
  const archive = await readFile(result.claudeReviewBundle);
  assert.equal(result.claudeReviewSha256, createHash('sha256').update(archive).digest('hex'));

  const entries = new Map();
  let offset = 0;
  while (archive.readUInt32LE(offset) === 0x04034b50) {
    const method = archive.readUInt16LE(offset + 8);
    const compressedSize = archive.readUInt32LE(offset + 18);
    const nameSize = archive.readUInt16LE(offset + 26);
    const extraSize = archive.readUInt16LE(offset + 28);
    const nameStart = offset + 30;
    const name = archive.toString('utf8', nameStart, nameStart + nameSize);
    const start = nameStart + nameSize + extraSize;
    const compressed = archive.subarray(start, start + compressedSize);
    assert.ok(method === 0 || method === 8, 'standard ZIP compression method');
    assert.ok(!entries.has(name), 'archive names are unique');
    entries.set(name, method === 8 ? inflateRawSync(compressed) : compressed);
    offset = start + compressedSize;
  }
  assert.equal(archive.readUInt32LE(offset), 0x02014b50);
  assert.deepEqual([...entries.keys()].sort(), [
    'LICENSE', 'assets/rallysmith-icon.png', 'bin/rallysmith.exe', 'manifest.json', ...noticeFiles,
  ].sort());
  const manifest = JSON.parse(entries.get('manifest.json'));
  assert.equal(manifest.manifest_version, '0.3');
  assert.equal(manifest.name, 'rallysmith-review');
  assert.equal(manifest.display_name, 'Rallysmith Review');
  assert.equal(manifest.version, '0.1.8');
  assert.deepEqual(manifest.compatibility.platforms, ['win32']);
  assert.deepEqual(manifest.server, {
    type: 'binary',
    entry_point: 'bin/rallysmith.exe',
    mcp_config: {
      command: '${__dirname}/bin/rallysmith.exe',
      args: ['claude-review', '--mailbox-dir', '${user_config.mailbox_folder}'],
    },
  });
  assert.equal(manifest.user_config.mailbox_folder.type, 'directory');
  assert.equal(manifest.user_config.mailbox_folder.required, false);
  assert.deepEqual(entries.get(manifest.server.entry_point), await readFile(options.nativeBuild.executable));
  for (const filename of ['LICENSE', ...noticeFiles]) {
    assert.deepEqual(entries.get(filename), await readFile(path.join(result.platformDirectory, filename)), filename);
  }
  assert.deepEqual(entries.get(manifest.icon), await readFile(path.join(result.rootDirectory, 'assets/rallysmith-icon.png')));
  assert.equal(await stat(path.join(result.marketplaceDirectory, path.basename(result.claudeReviewBundle))).catch(() => null), null);
});

test('binary header detection distinguishes supported targets and rejects malformed formats', () => {
  assert.deepEqual(binaryTarget(pe()), { platform: 'win32', arch: 'x64' });
  for (const [machine, arch] of [[62, 'x64'], [183, 'arm64']]) {
    const elf = Buffer.alloc(64); elf.set([0x7f, 0x45, 0x4c, 0x46, 2, 1]); elf.writeUInt16LE(machine, 18);
    assert.deepEqual(binaryTarget(elf), { platform: 'linux', arch });
  }
  for (const [cpu, arch] of [[0x01000007, 'x64'], [0x0100000c, 'arm64']]) {
    const macho = Buffer.alloc(32); macho.writeUInt32LE(0xfeedfacf); macho.writeUInt32LE(cpu, 4);
    assert.deepEqual(binaryTarget(macho), { platform: 'darwin', arch });
  }
  assert.throws(() => binaryTarget(Buffer.from('script fixture is not a native release')), /Unsupported/);
  const invalid = pe(); invalid.writeUInt32LE(1024, 0x3c);
  assert.throws(() => binaryTarget(invalid), /Invalid PE/);
});

test('release packaging refuses loose binaries and rejects substituted build outputs', async t => {
  const options = await fixture(t);
  const { nativeBuild } = options;
  await assert.rejects(buildRelease({ ...nativeBuild, out: options.out }), /native build manifest/i);
  await writeFile(nativeBuild.desktopExecutable, pe());
  await assert.rejects(buildRelease(options), /desktop.*digest/i);
  nativeBuild.desktopSha256 = nativeBuild.sha256;
  await assert.rejects(buildRelease(options), /distinct/i);
});


test('packaging rejects native fixtures containing private compiler cache paths before staging', async t => {
  const options = await fixture(t);
  await writeFile(options.nativeBuild.executable, Buffer.concat([pe(), Buffer.from(String.raw`C:\Users\Build User\.cargo\registry\src\crate\lib.rs`)]));
  await assert.rejects(buildRelease(options), /local.*path|source.*path/i);
  const { stat } = await import('node:fs/promises');
  assert.equal(await stat(options.out).catch(() => null), null);
});
