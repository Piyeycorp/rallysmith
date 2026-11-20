#!/usr/bin/env node
import { copyFile, cp, lstat, mkdir, mkdtemp, readFile, realpath, rename, rm } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const repository = path.resolve(import.meta.dirname, '..');
export const skillFiles = (await readFile(path.join(repository, 'packages/skills-files.txt'), 'utf8')).trim().split(/\r?\n/);

export async function stageSkills(root, destination) {
  const source = path.join(await realpath(root), 'packages/skills');
  for (const relative of skillFiles) {
    if (!/^(?:[\w.-]+\/)+[\w.-]+$/.test(relative) || relative.split('/').some(part => part === '.' || part === '..')) {
      throw new Error(`Invalid skill file path: ${relative}`);
    }
    const filename = path.join(source, relative);
    if (!(await lstat(filename)).isFile() || await realpath(filename) !== filename) {
      throw new Error(`Expected a regular skill file at ${relative}`);
    }
    const target = path.join(destination, relative);
    await mkdir(path.dirname(target), { recursive: true });
    await copyFile(filename, target);
  }
}

// The native build consumes this generated bundle, never legacy source-root UI copies.
export async function prepareNativeResources({ root = repository } = {}) {
  if (!path.isAbsolute(root)) throw new Error('The resource source root must be absolute');
  const page = path.join(root, 'apps/dashboard/dist/page');
  for (const name of ['runtime.html', 'runtime.js']) {
    try { await readFile(path.join(page, name)); }
    catch (error) {
      if (error.code !== 'ENOENT') throw error;
      throw new Error(`Missing dashboard build ${name}; run npm run build:dashboard before preparing native resources`);
    }
  }
  await readFile(path.join(root, 'assets/brand/rallysmith-icon.svg'));
  const dist = path.join(root, 'dist');
  const output = path.join(dist, 'native-resources');
  await mkdir(dist, { recursive: true });
  const staging = await mkdtemp(path.join(dist, '.native-resources-'));
  try {
    await mkdir(path.join(staging, 'dashboard'));
    for (const name of ['runtime.html', 'runtime.js']) await cp(path.join(page, name), path.join(staging, 'dashboard', name));
    await stageSkills(root, path.join(staging, 'skills'));
    await mkdir(path.join(staging, 'brand'));
    await cp(path.join(root, 'assets/brand/rallysmith-icon.svg'), path.join(staging, 'brand/rallysmith-icon.svg'));
    // Replace the complete owned bundle so removed skill assets cannot survive rebuilds.
    await rm(output, { recursive: true, force: true });
    await rename(staging, output);
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
  return output;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.length !== 2) throw new Error('Usage: node packaging/prepare-native-resources.mjs');
  prepareNativeResources().then(output => console.log(output)).catch(error => { console.error(error.message); process.exitCode = 1; });
}
