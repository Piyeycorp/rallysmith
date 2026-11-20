#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { chmod, copyFile, cp, mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { copyNotice, marketplacePackage, noticeFiles, outputDirectory, packageMetadata, packNpm, prepareNpm, repository, targets } from './prepare-npm.mjs';
import { assertNoBuildPaths } from './build-native.mjs';
import { packClaudeReview } from './claude-review-bundle.mjs';

export function binaryTarget(bytes) {
  if (bytes.subarray(0, 2).toString() === 'MZ' && bytes.length >= 64) {
    const offset = bytes.readUInt32LE(0x3c);
    if (offset + 6 > bytes.length || bytes.subarray(offset, offset + 4).toString() !== 'PE\0\0') throw new Error('Invalid PE executable');
    const machine = bytes.readUInt16LE(offset + 4);
    return { platform: 'win32', arch: machine === 0x8664 ? 'x64' : machine === 0xaa64 ? 'arm64' : 'unsupported' };
  }
  if (bytes.length >= 20 && bytes.subarray(0, 4).equals(Buffer.from([0x7f, 0x45, 0x4c, 0x46]))) {
    if (bytes[4] !== 2 || bytes[5] !== 1) throw new Error('Only 64-bit little-endian ELF assets are supported');
    const machine = bytes.readUInt16LE(18);
    return { platform: 'linux', arch: machine === 62 ? 'x64' : machine === 183 ? 'arm64' : 'unsupported' };
  }
  if (bytes.length >= 8 && bytes.readUInt32LE(0) === 0xfeedfacf) {
    const cpu = bytes.readUInt32LE(4);
    return { platform: 'darwin', arch: cpu === 0x01000007 ? 'x64' : cpu === 0x0100000c ? 'arm64' : 'unsupported' };
  }
  throw new Error('Unsupported native executable format');
}

async function stageWindowsMarketplace({ out, rootDirectory, server, desktop, pack, env }) {
  const marketplaceDirectory = path.join(out, 'marketplace-win32-x64');
  await mkdir(marketplaceDirectory);
  const shared = ['LICENSE', 'assets', 'docs', 'notices', 'skills'];
  for (const name of shared) {
    await cp(path.join(rootDirectory, name), path.join(marketplaceDirectory, name), { recursive: true });
  }
  const readJson = async relative => JSON.parse(await readFile(path.join(rootDirectory, relative), 'utf8'));
  const writeJson = (relative, value) => writeFile(path.join(marketplaceDirectory, relative), JSON.stringify(value, null, 2) + '\n');
  const codex = await readJson('.codex-plugin/plugin.json');
  const claude = await readJson('.claude-plugin/plugin.json');
  const files = [...shared, 'README.md', 'plugin.json', 'mcp.json', '.codex-plugin/plugin.json', '.codex-plugin/mcp.json',
    '.claude-plugin/plugin.json', '.claude-plugin/mcp.json',
    'runtime/rallysmith.exe', 'runtime/rallysmith-desktop.exe'];
  await writeJson('package.json', {
    name: marketplacePackage, version: codex.version, description: `${codex.description} Windows x64.`,
    license: codex.license, os: ['win32'], cpu: ['x64'], files,
  });
  await writeFile(path.join(marketplaceDirectory, 'README.md'), [
    '# Rallysmith for Windows x64', '', codex.description, '',
    'Add the Rallysmith marketplace in your host, then install Rallysmith from the catalog.',
    'Update or remove the plugin through the host that installed it.', '',
    'See the [distribution guide](docs/distribution.md) for host setup and the Claude Desktop review connector.', '',
  ].join('\n'));
  const { name, version, description, author, homepage, repository: source, license, keywords, interface: presentation } = codex;
  await writeJson('plugin.json', {
    $schema: 'https://agent-plugins.org/schemas/1.0.0/plugin.schema.json',
    name, version, description, author, homepage, repository: source, license, keywords,
    extensions: { 'com.openai': { interface: presentation } },
  });
  const codexServer = { command: './runtime/rallysmith.exe', args: ['codex-marketplace'] };
  await writeJson('mcp.json', {
    $schema: 'https://agent-plugins.org/schemas/1.0.0/mcp.schema.json',
    mcpServers: { rallysmith: { type: 'stdio', ...codexServer } },
  });
  // Codex reads env_vars from this overlay while the shared MCP schema stays portable.
  await mkdir(path.join(marketplaceDirectory, '.codex-plugin'));
  await writeJson('.codex-plugin/plugin.json', codex);
  await writeJson('.codex-plugin/mcp.json', {
    mcpServers: {
      rallysmith: {
        ...codexServer,
        cwd: '.',
        env_vars: ['CODEX_HOME', 'RALLYSMITH_DATA_DIR'],
      },
    },
  });
  await mkdir(path.join(marketplaceDirectory, '.claude-plugin'));
  await writeJson('.claude-plugin/plugin.json', claude);
  await writeJson('.claude-plugin/mcp.json', {
    mcpServers: { rallysmith: { command: '${CLAUDE_PLUGIN_ROOT}/runtime/rallysmith.exe', args: ['claude-code'] } },
  });
  await mkdir(path.join(marketplaceDirectory, 'runtime'));
  await writeFile(path.join(marketplaceDirectory, 'runtime/rallysmith.exe'), server.bytes, { mode: 0o755 });
  await writeFile(path.join(marketplaceDirectory, 'runtime/rallysmith-desktop.exe'), desktop.bytes, { mode: 0o755 });
  const marketplaceTarball = pack ? (await packNpm(marketplaceDirectory, out, env)).tarball : undefined;
  return { marketplaceDirectory, marketplaceTarball };
}

export async function buildRelease({ nativeBuild, out, pack = true, env = process.env }) {
  const { executable, sha256, desktopExecutable, desktopSha256, platform, arch, version } = nativeBuild ?? {};
  if (![executable, desktopExecutable].every(file => typeof file === 'string' && path.isAbsolute(file))
      || ![sha256, desktopSha256].every(digest => typeof digest === 'string' && /^[0-9a-f]{64}$/.test(digest))
      || typeof version !== 'string') throw new Error('A native build manifest from packaging/build-native.mjs is required');
  if (sha256 === desktopSha256) throw new Error('The server and desktop must be distinct executables');
  const metadata = await packageMetadata(version);
  out = outputDirectory(out);
  const target = targets.find(target => target.platform === platform && target.arch === arch);
  if (!target) throw new Error('A supported platform/architecture is required');
  const suffix = platform === 'win32' ? '.exe' : '';
  async function asset(source, name, expectedDigest) {
    const bytes = await readFile(source);
    const actual = binaryTarget(bytes);
    if (actual.platform !== platform || actual.arch !== arch) throw new Error(`${name} does not match the selected OS/CPU`);
    assertNoBuildPaths(bytes);
    const sha256 = createHash('sha256').update(bytes).digest('hex');
    if (sha256 !== expectedDigest) throw new Error(`${name} digest does not match the native build manifest`);
    return { bytes, relative: `bin/${name}${suffix}`, sha256 };
  }
  const server = await asset(executable, 'rallysmith', sha256);
  const desktop = await asset(desktopExecutable, 'rallysmith-desktop', desktopSha256);
  const platformDirectory = path.join(out, 'platforms', `${platform}-${arch}`);
  // Never overwrite a previously staged platform candidate, including an active Windows executable.
  try { await mkdir(platformDirectory, { recursive: false }); }
  catch (error) {
    if (error.code === 'ENOENT') { await mkdir(path.dirname(platformDirectory), { recursive: true }); await mkdir(platformDirectory); }
    else if (error.code === 'EEXIST') throw new Error('Platform package already exists; select a fresh output directory');
    else throw error;
  }
  const native = {
    name: target.name, version, description: `Rallysmith server and desktop app for ${platform}-${arch}`,
    license: metadata.license, repository: metadata.repository, homepage: metadata.homepage, bugs: metadata.bugs,
    os: [platform], cpu: [arch], files: ['bin/', 'LICENSE', ...noticeFiles],
    rallysmith: { executable: server.relative, sha256: server.sha256,
      desktopExecutable: desktop.relative, desktopSha256: desktop.sha256 },
  };
  await mkdir(path.join(platformDirectory, 'bin'));
  for (const { bytes, relative } of [server, desktop]) {
    await writeFile(path.join(platformDirectory, relative), bytes, { mode: 0o755, flag: 'wx' });
    await chmod(path.join(platformDirectory, relative), 0o755);
  }
  await writeFile(path.join(platformDirectory, 'package.json'), JSON.stringify(native, null, 2) + '\n');
  for (const filename of ['LICENSE', ...noticeFiles]) {
    await mkdir(path.dirname(path.join(platformDirectory, filename)), { recursive: true });
    if (noticeFiles.includes(filename)) await copyNotice(filename, path.join(platformDirectory, filename), { publicDocs: false });
    else await copyFile(path.join(repository, filename), path.join(platformDirectory, filename));
  }
  const platformTarball = pack ? (await packNpm(platformDirectory, out, env)).tarball : undefined;
  const root = await prepareNpm({ out, version, pack, env });
  const windowsX64 = platform === 'win32' && arch === 'x64';
  const marketplace = windowsX64
    ? await stageWindowsMarketplace({ out, rootDirectory: root.rootDirectory, server, desktop, pack, env })
    : {};
  const review = windowsX64 && pack
    ? await packClaudeReview({ out, rootDirectory: root.rootDirectory, platformDirectory, version, executable: server.bytes })
    : {};
  return { ...root, ...marketplace, ...review, platformDirectory, platformTarball, sha256: server.sha256, desktopSha256: desktop.sha256 };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const options = {};
  for (let index = 2; index < process.argv.length; index += 2) {
    const key = { '--native-build': 'manifestPath', '--out': 'out' }[process.argv[index]];
    if (!key || !process.argv[index + 1]) throw new Error(`Unknown or incomplete option: ${process.argv[index]}`);
    options[key] = process.argv[index + 1];
  }
  const { manifestPath, out } = options;
  try {
    if (!manifestPath) throw new Error('Usage: node packaging/build-release.mjs --native-build MANIFEST_PATH --out ABSOLUTE_OUTPUT');
    const nativeBuild = JSON.parse(await readFile(manifestPath, 'utf8'));
    console.log(JSON.stringify(await buildRelease({ nativeBuild, out })));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
