#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { cp, mkdir, mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { repository, skillFiles, stageSkills } from './prepare-native-resources.mjs';
import { npmCli } from '../packages/npm-launcher/launcher.mjs';

export { repository, npmCli };
export const noticeFiles = ['THIRD-PARTY-NOTICES.md', 'MCP-SDK-LICENSE', 'RUST-1.97.1-COPYRIGHT-library.html', 'preview-dependency-notices.zip', 'preview-notice-inventory.tsv'].map(name => `notices/${name}`);
export const targets = ['win32', 'darwin', 'linux'].flatMap(platform => ['x64', 'arm64'].map(arch => ({ platform, arch, name: `@piyeycorp/rallysmith-${platform}-${arch}` })));
export const marketplacePackage = '@piyeycorp/rallysmith-marketplace-win32-x64';
async function copyPublicDocument(relative, destination, files) {
  const text = await readFile(path.join(repository, relative), 'utf8');
  const normalized = text.replace(/(\[[^\]]*\]\()([^\s)]+)(\))/g, (match, opening, target, closing) => {
    if (/^[a-z][a-z\d+.-]*:/i.test(target) || target.startsWith('#')) return match;
    const [link, ...fragment] = target.split('#');
    const source = path.posix.normalize(path.posix.join(path.posix.dirname(relative), link));
    const suffix = fragment.length ? `#${fragment.join('#')}` : '';
    const artifact = source.startsWith('packages/skills/') ? source.slice('packages/'.length)
      : source.startsWith('packaging/notices/') ? source.slice('packaging/'.length)
      : source === 'apps/dashboard/README.md' ? 'docs/dashboard.md'
      : files.includes(source) ? source : null;
    const href = artifact ? path.posix.relative(path.posix.dirname(relative), artifact) + suffix
      : `https://github.com/Piyeycorp/rallysmith/${link.endsWith('/') ? 'tree' : 'blob'}/main/${source}${suffix}`;
    return opening + href + closing;
  });
  await mkdir(path.dirname(destination), { recursive: true });
  await writeFile(destination, normalized);
}

export async function copyNotice(relative, destination, { publicDocs = true } = {}) {
  let bytes = await readFile(path.join(repository, 'packaging', relative));
  if (relative === 'notices/THIRD-PARTY-NOTICES.md') {
    bytes = Buffer.from(bytes.toString('utf8').replaceAll('../../LICENSE', '../LICENSE')
      .replaceAll('../../apps/dashboard/README.md', publicDocs ? '../docs/dashboard.md'
        : 'https://github.com/Piyeycorp/rallysmith/blob/main/docs/dashboard.md'));
  }
  await mkdir(path.dirname(destination), { recursive: true });
  await writeFile(destination, bytes);
}

export async function packageMetadata(version) {
  const metadata = JSON.parse(await readFile(path.join(repository, 'packages/npm-launcher/package.json'), 'utf8'));
  version ??= metadata.version;
  const semver = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*)?$/;
  if (!semver.test(version) || version !== metadata.version) throw new Error(`Release version must match packages/npm-launcher/package.json (${metadata.version}) and be a valid semantic version`);
  const optionalDependencies = Object.fromEntries(targets.map(target => [target.name, version]));
  if (JSON.stringify(metadata.optionalDependencies) !== JSON.stringify(optionalDependencies)) {
    const entries = Object.entries(metadata.optionalDependencies ?? {});
    if (entries.length !== targets.length || entries.some(([name, value]) => optionalDependencies[name] !== value)) throw new Error('Root optional dependencies must name all six targets at the exact root version');
  }
  if (metadata.scripts?.postinstall || metadata.scripts?.install || metadata.scripts?.preinstall) throw new Error('The npm launcher must not have install-time lifecycle scripts');
  return { ...metadata, optionalDependencies };
}

export function outputDirectory(out) {
  if (!out || !path.isAbsolute(out)) throw new Error('An absolute output directory is required');
  const selected = path.resolve(out);
  const relative = path.relative(selected, repository);
  if (relative === '' || (!relative.startsWith(`..${path.sep}`) && relative !== '..' && !path.isAbsolute(relative))) throw new Error('Output must not be the repository or one of its ancestors');
  return selected;
}

export async function packNpm(directory, out, env = process.env) {
  const result = spawnSync(process.execPath, [await npmCli(), 'pack', '--offline', '--ignore-scripts', '--json', '--pack-destination', out], {
    cwd: directory, encoding: 'utf8', timeout: 60_000, maxBuffer: 4 * 1024 * 1024,
    env: { ...env, npm_config_cache: env.npm_config_cache ?? env.NPM_CONFIG_CACHE ?? path.join(out, '.npm-cache'), npm_config_update_notifier: 'false' },
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`npm pack failed: ${result.stderr}`);
  const details = JSON.parse(result.stdout)[0];
  return { tarball: path.join(out, details.filename), files: details.files };
}

export async function prepareNpm({ out, version, pack = true, env = process.env } = {}) {
  out = outputDirectory(out);
  const metadata = await packageMetadata(version);
  const rootDirectory = path.join(out, 'root');
  const existing = await readFile(path.join(rootDirectory, 'package.json'), 'utf8').catch(error => { if (error.code !== 'ENOENT') throw error; return null; });
  if (existing && (JSON.parse(existing).name !== metadata.name || JSON.parse(existing).version !== metadata.version)) throw new Error('Output root contains another release version or package');
  await mkdir(out, { recursive: true });
  const staging = await mkdtemp(path.join(out, '.root-staging-'));
  const { scripts, ...shipped } = metadata;
  shipped.files = metadata.files.flatMap(relative => relative === 'skills/' ? skillFiles.map(file => `skills/${file}`) : [relative]);
  try {
    await writeFile(path.join(staging, 'package.json'), JSON.stringify(shipped, null, 2) + '\n');
    const generatedFiles = new Set(['.codex-plugin/plugin.json', '.codex-plugin/mcp.json', '.claude-plugin/plugin.json', '.claude-plugin/mcp.json', 'assets/']);
    for (const relative of new Set(['README.md', ...metadata.files])) {
      if (path.isAbsolute(relative) || relative.split(/[\\/]/).includes('..') || /[*?]/.test(relative)) throw new Error(`Unsafe package allowlist entry: ${relative}`);
      if (generatedFiles.has(relative)) continue;
      if (noticeFiles.includes(relative)) { await copyNotice(relative, path.join(staging, relative)); continue; }
      if (relative.startsWith('docs/')) { await copyPublicDocument(relative, path.join(staging, relative), metadata.files); continue; }
      if (relative === 'skills/') { await stageSkills(repository, path.join(staging, relative)); continue; }
      const source = ['README.md', 'cli.mjs', 'launcher.mjs', 'setup-wizard.mjs', 'setup-stage.mjs'].includes(relative)
        ? `packages/npm-launcher/${relative}`
        : relative;
      await cp(path.join(repository, source), path.join(staging, relative), { recursive: true });
    }
    await mkdir(path.join(staging, 'assets'));
    for (const name of ['rallysmith-icon.png', 'rallysmith-icon.svg']) {
      await cp(path.join(repository, 'assets/brand', name), path.join(staging, 'assets', name));
    }
    for (const host of ['codex', 'claude']) {
      const plugin = JSON.parse(await readFile(path.join(repository, 'packages/plugin', host, 'plugin.json'), 'utf8'));
      plugin.version = metadata.version;
      const mcp = JSON.parse(await readFile(path.join(repository, 'packages/plugin', host, 'mcp.json'), 'utf8'));
      mcp.mcpServers.rallysmith.args = ['-y', `${metadata.name}@${metadata.version}`, host === 'claude' ? 'claude-code' : host];
      await mkdir(path.join(staging, `.${host}-plugin`));
      await writeFile(path.join(staging, `.${host}-plugin/plugin.json`), JSON.stringify(plugin, null, 2) + '\n');
      await writeFile(path.join(staging, `.${host}-plugin/mcp.json`), JSON.stringify(mcp, null, 2) + '\n');
    }
    // Rebuild the owned output from current source, so deleted skills cannot leak from an older candidate.
    if (existing) await rm(rootDirectory, { recursive: true });
    await rename(staging, rootDirectory);
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
  const rootTarball = pack ? (await packNpm(rootDirectory, out, env)).tarball : undefined;
  const distributionDirectory = path.join(out, 'distribution');
  for (const host of ['codex', 'claude']) {
    const catalog = JSON.parse(await readFile(path.join(repository, 'packages/plugin', host, 'marketplace.json'), 'utf8'));
    if (host === 'claude') { catalog.version = metadata.version; catalog.plugins[0].version = metadata.version; }
    catalog.plugins[0].source = { source: 'npm', package: marketplacePackage, version: metadata.version, registry: 'https://registry.npmjs.org' };
    const directory = path.join(distributionDirectory, host === 'codex' ? '.agents/plugins' : '.claude-plugin');
    await mkdir(directory, { recursive: true });
    await writeFile(path.join(directory, 'marketplace.json'), JSON.stringify(catalog, null, 2) + '\n');
  }
  return { rootDirectory, rootTarball, distributionDirectory };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const options = {};
  for (let index = 2; index < process.argv.length; index += 2) {
    const key = { '--out': 'out', '--version': 'version' }[process.argv[index]];
    if (!key || !process.argv[index + 1]) throw new Error(`Unknown or incomplete option: ${process.argv[index]}`);
    options[key] = process.argv[index + 1];
  }
  prepareNpm(options).then(result => console.log(JSON.stringify(result))).catch(error => { console.error(error.message); process.exitCode = 1; });
}
