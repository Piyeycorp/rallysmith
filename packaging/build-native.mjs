#!/usr/bin/env node
// Author-side release build. This helper is not shipped in the npm launcher.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFile, realpath } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { packageMetadata, repository } from './prepare-npm.mjs';
import { prepareNativeResources } from './prepare-native-resources.mjs';

const nativeDirectory = path.join(repository, 'apps/server');

const destinations = { home: '/build-home', repository: '/rallysmith', target: '/build-target', cargo: '/cargo', rust: '/rust' };
const hosts = {
  win32: { x64: 'x86_64-pc-windows-msvc', arm64: 'aarch64-pc-windows-msvc' },
  darwin: { x64: 'x86_64-apple-darwin', arm64: 'aarch64-apple-darwin' },
  linux: { x64: 'x86_64-unknown-linux-gnu', arm64: 'aarch64-unknown-linux-gnu' },
};

function mappings(roots, platform) {
  const paths = platform === 'win32' ? path.win32 : path.posix;
  const entries = new Map();
  for (const [kind, values] of Object.entries(roots)) {
    if (!destinations[kind]) throw new Error('Unknown source-path root');
    for (const value of Array.isArray(values) ? values : [values]) {
      if (typeof value !== 'string' || /[\x00-\x1f\x7f]/.test(value) || !paths.isAbsolute(value)) throw new Error('Source-path roots must be absolute paths without control characters');
      const normalized = paths.resolve(value);
      if (normalized === paths.parse(normalized).root) throw new Error('A filesystem root is too broad for source-path remapping');
      if (normalized === destinations[kind]) continue;
      const spellings = platform === 'win32' ? [normalized.replaceAll('\\', '/'), normalized.replaceAll('/', '\\')] : [normalized];
      for (const from of spellings) entries.set(from, { from, to: destinations[kind], kind });
    }
  }
  // rustc applies the last matching prefix: specific roots follow their parents.
  return [...entries.values()].sort((a, b) => a.from.length - b.from.length || a.from.localeCompare(b.from));
}

export function remapConfiguration(roots, platform = process.platform) {
  const flags = mappings(roots, platform).map(({ from, to }) => `--remap-path-prefix=${from}=${to}`);
  // Matching cfg flags join existing target flags, including Windows +crt-static.
  return `target.'cfg(all())'.rustflags=${JSON.stringify(flags)}`;
}

export function assertControlledFlags(env) {
  for (const name of Object.keys(env)) {
    if (name.toUpperCase() === 'RALLYSMITH_NATIVE_RESOURCES') {
      throw new Error(`Clear ${name}; the release build uses only the staged native resources`);
    }
    if (['RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS'].includes(name.toUpperCase()) || /^CARGO_TARGET_.+_RUSTFLAGS$/i.test(name)) {
      throw new Error(`Clear ${name} for a controlled release build; it can override source remapping or native linker settings`);
    }
  }
}

export function assertNoBuildPaths(bytes, roots = { home: os.homedir(), repository }, platform = process.platform) {
  // Check both UTF-16 alignments as well as UTF-8, without printing matched paths.
  const views = [bytes.toString('utf8'), bytes.toString('utf16le'), bytes.subarray(1).toString('utf16le')];
  const fold = value => platform === 'win32' ? value.toLowerCase() : value;
  for (const { from, kind } of mappings(roots, platform)) {
    if (views.some(text => fold(text).includes(fold(from)))) throw new Error(`Release binary contains a local ${kind} path; rebuild with packaging/build-native.mjs`);
  }
  // Also catch user-owned Rust caches from a prebuilt asset's different machine.
  const userCache = /(?:[a-z]:[\\/]+Users[\\/]+[^\x00\r\n\\/]{1,200}[\\/]+\.(?:cargo|rustup)[\\/]|\/(?:home|Users)\/[^\x00\r\n/]{1,200}\/\.(?:cargo|rustup)\/)/i;
  if (views.some(text => userCache.test(text))) throw new Error('Release binary contains a local compiler source path; rebuild with packaging/build-native.mjs');
}

function capture(program, args, env) {
  const result = spawnSync(program, args, { cwd: nativeDirectory, env, encoding: 'utf8', windowsHide: true, timeout: 30_000, maxBuffer: 16 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${program} failed (${result.status}): ${result.stderr}`);
  return result.stdout.trim();
}

async function buildExecutable(name, manifest, target, host, roots, env) {
  const args = ['build', ...manifest, '--bin', name, '--target-dir', target,
    '--release', '--target', host, '--config', remapConfiguration(roots), '--message-format=json-render-diagnostics'];
  const result = spawnSync('cargo', args, { cwd: nativeDirectory, env, encoding: 'utf8', windowsHide: true, stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 16 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${name} release build failed (${result.status})`);
  const artifacts = result.stdout.split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line))
    .filter(row => row.reason === 'compiler-artifact' && row.target.name === name && row.executable);
  if (artifacts.length !== 1) throw new Error(`Cargo did not report exactly one ${name} executable`);
  const executable = await realpath(artifacts[0].executable);
  const bytes = await readFile(executable);
  assertNoBuildPaths(bytes, roots);
  return { executable, sha256: createHash('sha256').update(bytes).digest('hex') };
}

export async function buildNative({ offline = false, env = process.env } = {}) {
  assertControlledFlags(env);
  const release = await packageMetadata();
  await prepareNativeResources();
  const rustc = env.RUSTC || 'rustc';
  const info = capture(rustc, ['-vV'], env);
  const version = /^release: (.+)$/m.exec(info)?.[1];
  const host = /^host: (.+)$/m.exec(info)?.[1];
  if (version !== '1.97.1') throw new Error('Release builds require Rust 1.97.1 to match the bundled toolchain notices');
  if (host !== hosts[process.platform]?.[process.arch]) throw new Error('The Rust host must match this native OS/CPU and supported toolchain');
  const flags = ['--locked', ...(offline ? ['--offline'] : [])];
  const manifest = ['--manifest-path', path.join(nativeDirectory, 'Cargo.toml'), ...flags];
  const desktopManifest = ['--manifest-path', path.join(repository, 'apps/desktop/src-tauri/Cargo.toml'), ...flags];
  const metadata = JSON.parse(capture('cargo', ['metadata', ...manifest, '--no-deps', '--format-version', '1'], env));
  const target = metadata.target_directory;
  const home = env[process.platform === 'win32' ? 'USERPROFILE' : 'HOME'] || os.homedir();
  const roots = { home, repository, target,
    cargo: path.resolve(nativeDirectory, env.CARGO_HOME || path.join(home, '.cargo')), rust: capture(rustc, ['--print', 'sysroot'], env) };
  for (const [kind, value] of Object.entries(roots)) roots[kind] = [...new Set([value, await realpath(value).catch(error => { if (error.code === 'ENOENT') return value; throw error; })])];
  const server = await buildExecutable('rallysmith', manifest, target, host, roots, env);
  const desktop = await buildExecutable('rallysmith-desktop', desktopManifest, target, host, roots, env);
  if (capture(server.executable, ['--version'], env) !== release.version) throw new Error('Server executable version does not match the npm package');
  if (capture(desktop.executable, ['--version'], env) !== `rallysmith-desktop ${release.version}`) throw new Error('Desktop executable identity or version does not match the npm package');
  return { ...server, desktopExecutable: desktop.executable, desktopSha256: desktop.sha256,
    platform: process.platform, arch: process.arch, version: release.version, pathScan: 'passed' };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  if (args.length > 1 || (args.length === 1 && args[0] !== '--offline')) throw new Error('Usage: node packaging/build-native.mjs [--offline]');
  buildNative({ offline: args.length === 1 }).then(result => console.log(JSON.stringify(result))).catch(error => { console.error(error.message); process.exitCode = 1; });
}
