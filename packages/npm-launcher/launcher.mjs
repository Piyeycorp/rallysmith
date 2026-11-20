import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { copyFile, mkdir, readFile, readdir, realpath, rm, stat, writeFile } from 'node:fs/promises';
import { constants } from 'node:os';
import path from 'node:path';
import { promisify, stripVTControlCharacters } from 'node:util';
import { gunzip } from 'node:zlib';
import { createSetupStage } from './setup-stage.mjs';
import { chooseSetupHosts, openSetupTerminal, shouldGuideSetup, waitForSetupDone, writeSetupInstall } from './setup-wizard.mjs';

const platforms = ['win32', 'darwin', 'linux'];
const architectures = ['x64', 'arm64'];
const versionPattern = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const sha256Pattern = /^[0-9a-f]{64}$/;
const npmTimeout = 180_000;
const archiveLimit = 256 * 1024 * 1024;
const expandArchive = promisify(gunzip);
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const nativePackage = (platform = process.platform, arch = process.arch) => `@piyeycorp/rallysmith-${platform}-${arch}`;

export async function npmCli({ entry = process.env.npm_execpath, execPath = process.execPath } = {}) {
  const windows = process.platform === 'win32';
  // On Windows, path.isAbsolute also accepts paths rooted on the current drive.
  const localAbsolute = filename => windows ? /^[a-z]:[\\/]/i.test(filename) : path.isAbsolute(filename);
  const isFile = async filename => (await stat(filename).catch(() => null))?.isFile();

  if (entry && localAbsolute(entry) && path.basename(entry) === 'npm-cli.js') {
    const inherited = await realpath(entry).catch(() => null);
    if (inherited && localAbsolute(inherited) && path.basename(inherited) === 'npm-cli.js' && await isFile(inherited)) {
      return inherited;
    }
  }

  const node = localAbsolute(execPath) ? await realpath(execPath).catch(() => null) : null;
  if (node && localAbsolute(node)) {
    const layouts = ['node_modules/npm/bin/npm-cli.js', '../lib/node_modules/npm/bin/npm-cli.js'];
    if (!windows) layouts.push('../share/nodejs/npm/bin/npm-cli.js');
    for (const layout of layouts) {
      const candidate = path.resolve(path.dirname(node), layout);
      // A Node-relative layout must not redirect to another installation or the workspace.
      if (await realpath(candidate).catch(() => null) === candidate && await isFile(candidate)) return candidate;
    }
  }
  throw new Error('Cannot locate npm-cli.js. Use a Node.js installation that includes npm, or run setup through npx.');
}

async function nativePackageInfo({ platform = process.platform, arch = process.arch, packageRoot = import.meta.dirname } = {}) {
  if (!platforms.includes(platform) || !architectures.includes(arch)) throw new Error(`Unsupported Rallysmith target: ${platform}-${arch}. No architecture fallback or source build is available.`);
  const root = JSON.parse(await readFile(path.join(packageRoot, 'package.json'), 'utf8'));
  const name = nativePackage(platform, arch);
  let metadataPath, metadata;
  try {
    metadataPath = createRequire(path.join(packageRoot, 'package.json')).resolve(`${name}/package.json`);
    metadata = JSON.parse(await readFile(metadataPath, 'utf8'));
  }
  catch (error) {
    if (!['MODULE_NOT_FOUND', 'ENOENT'].includes(error.code)) throw error;
    throw new Error(`Missing optional native package ${name}@${root.version}. Reinstall with npm optional dependencies enabled (omit neither optional dependencies nor this target). This target may not have a published qualified package yet.`);
  }
  const relative = `bin/rallysmith${platform === 'win32' ? '.exe' : ''}`;
  if (root.name !== 'rallysmith' || typeof root.version !== 'string' || !versionPattern.test(root.version) || metadata.name !== name || metadata.version !== root.version || !Array.isArray(metadata.os) || metadata.os.length !== 1 || metadata.os[0] !== platform || !Array.isArray(metadata.cpu) || metadata.cpu.length !== 1 || metadata.cpu[0] !== arch || metadata.rallysmith?.executable !== relative) {
    throw new Error(`Invalid native package metadata or version mismatch for ${name}; expected ${root.version} and executable ${relative}. Reinstall matching npm packages.`);
  }
  const directory = await realpath(path.dirname(metadataPath));
  return { directory, name, relative, platform, manifest: metadata, metadata: metadata.rallysmith };
}

async function resolveExecutable({ directory, name }, relative) {
  const executable = await realpath(path.join(directory, relative)).catch(error => {
    if (error.code !== 'ENOENT') throw error;
    throw new Error(`Missing ${relative} in ${name}.`);
  });
  const contained = path.relative(directory, executable);
  if (contained.startsWith(`..${path.sep}`) || contained === '..' || path.isAbsolute(contained) || !(await stat(executable)).isFile()) throw new Error(`Native executable is outside its package containment boundary: ${name}`);
  return executable;
}

export async function resolveNative(options) {
  const pkg = await nativePackageInfo(options);
  return resolveExecutable(pkg, pkg.relative);
}

function setupDigests(pkg) {
  const desktop = `bin/rallysmith-desktop${pkg.platform === 'win32' ? '.exe' : ''}`;
  const { sha256, desktopSha256, desktopExecutable } = pkg.metadata;
  if (desktopExecutable !== desktop || ![sha256, desktopSha256].every(value => typeof value === 'string' && sha256Pattern.test(value))
      || sha256 === desktopSha256) {
    throw new Error(`Invalid server or desktop executable metadata in ${pkg.name}. Reinstall matching npm packages.`);
  }
  return { sha256, desktopSha256, desktop };
}

async function verifySetupPackage(pkg, expected) {
  const { sha256, desktopSha256, desktop } = setupDigests(pkg);
  const serverPath = await resolveExecutable(pkg, pkg.relative);
  const desktopPath = await resolveExecutable(pkg, desktop);
  if (sha256 !== expected.sha256 || await fileDigest(serverPath) !== expected.sha256) {
    throw new Error('The global Rallysmith server executable differs from the requested package.');
  }
  if (desktopSha256 !== expected.desktopSha256 || await fileDigest(desktopPath) !== expected.desktopSha256) {
    throw new Error('The global Rallysmith desktop executable differs from the requested package.');
  }
  return serverPath;
}

async function fileDigest(filename) {
  return sha256(await readFile(filename));
}

async function verifiedSetupServer(options) {
  const pkg = await nativePackageInfo(options);
  const { sha256: expected } = setupDigests(pkg);
  const executable = await resolveExecutable(pkg, pkg.relative);
  if (await fileDigest(executable) !== expected) throw new Error('The Rallysmith server differs from its package. Run setup to repair it.');
  return executable;
}

async function packageFiles(directory, manifest, skip = []) {
  const files = new Map();
  const root = await realpath(directory);
  const add = async relative => {
    if (!/^[a-z0-9_./-]+$/i.test(relative) ||
        relative.split('/').some(part => !part || part === '.' || part === '..' || part.toLowerCase() === 'node_modules')) {
      throw new Error('Invalid Rallysmith package file list.');
    }
    if (skip.includes(relative) || files.has(relative)) return;
    const filename = path.join(root, relative);
    if (await realpath(filename) !== filename) throw new Error('Unexpected path in the local Rallysmith package.');
    const info = await stat(filename);
    if (info.isDirectory()) {
      for (const item of await readdir(filename)) await add(relative + '/' + item);
    } else if (info.isFile()) {
      files.set(relative, await fileDigest(filename));
    } else {
      throw new Error('Unexpected file in the local Rallysmith package.');
    }
  };
  if (!Array.isArray(manifest.files)) throw new Error('Missing Rallysmith package file list.');
  for (const entry of ['package.json', ...manifest.files]) {
    if (typeof entry !== 'string') throw new Error('Invalid Rallysmith package file list.');
    await add(entry.replace(/\/$/, ''));
  }
  return files;
}

async function verifyPackageFiles(directory, manifest, expected, skip) {
  const actual = await packageFiles(directory, manifest, skip);
  if (actual.size !== expected.size || [...actual].some(([file, digest]) => expected.get(file) !== digest)) {
    throw new Error('Package contents differ from the running Rallysmith installation.');
  }
}

function tarball(directory, name, version) {
  return path.join(directory, `${name.replace(/^@/, '').replace('/', '-')}-${version}.tgz`);
}

// Accept only the known regular files and verify each payload before use.
async function verifyArchive(archive, expected, onVerifiedFile) {
  const info = await stat(archive);
  if (!info.isFile() || info.size > archiveLimit) throw new Error('Invalid Rallysmith package archive.');
  const bytes = await expandArchive(await readFile(archive), { maxOutputLength: archiveLimit });
  const remaining = new Map(expected);
  let offset = 0;
  while (offset + 512 <= bytes.length && bytes[offset] !== 0) {
    const header = bytes.subarray(offset, offset + 512);
    const name = header.toString('utf8', 0, 100).split('\0')[0];
    const relative = name.startsWith('package/') ? name.slice('package/'.length) : '';
    const encodedSize = header.toString('latin1', 124, 136);
    const encodedChecksum = header.toString('latin1', 148, 156);
    const checksum = header.reduce((sum, byte, index) => sum + (index >= 148 && index < 156 ? 32 : byte), 0);
    if (!remaining.has(relative) || ![0, 48].includes(header[156]) || header[345] !== 0 ||
        !/^[0-7]+[\0 ]*$/.test(encodedSize) || !/^[0-7]+[\0 ]*$/.test(encodedChecksum) ||
        Number.parseInt(encodedChecksum, 8) !== checksum) {
      throw new Error('Unexpected Rallysmith package archive entry.');
    }
    const size = Number.parseInt(encodedSize, 8);
    const first = offset + 512;
    offset = first + Math.ceil(size / 512) * 512;
    const contents = bytes.subarray(first, first + size);
    if (offset > bytes.length || sha256(contents) !== remaining.get(relative)) {
      throw new Error('Rallysmith package archive contents differ from the running installation.');
    }
    await onVerifiedFile?.(relative, contents);
    remaining.delete(relative);
  }
  if (remaining.size || bytes.length - offset < 1024 || bytes.subarray(offset).some(byte => byte !== 0)) {
    throw new Error('Incomplete or invalid Rallysmith package archive.');
  }
}

async function stagePackage(source, destination, files) {
  await mkdir(destination);
  for (const [relative, expected] of files) {
    const target = path.join(destination, relative);
    await mkdir(path.dirname(target), { recursive: true });
    await copyFile(path.join(source, relative), target);
    if (await fileDigest(target) !== expected) throw new Error('The Rallysmith package changed while being staged.');
  }
}

function runNpm(npm, args) {
  const result = spawnSync(process.execPath, [npm, ...args], {
    encoding: 'utf8', windowsHide: true, timeout: npmTimeout,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr.trim() || `npm ${args[0]} failed (${result.status})`);
  return result.stdout.trim();
}

function parseGlobalPackageRoot(globalRoot) {
  if (!path.isAbsolute(globalRoot) || /[\r\n]/.test(globalRoot)) throw new Error('npm returned an invalid global package directory');
  return path.join(globalRoot, 'rallysmith');
}

async function setupPackage() {
  const source = JSON.parse(await readFile(path.join(import.meta.dirname, 'package.json'), 'utf8'));
  if (source.name !== 'rallysmith' || typeof source.version !== 'string' || !versionPattern.test(source.version)) {
    throw new Error('Invalid Rallysmith package version');
  }
  return source;
}

async function setupReceiptStatus(version) {
  try {
    const executable = await verifiedSetupServer();
    const result = await runSetupChild(executable, ['setup-status', '--json'], 5000);
    if (result.code === 0 && !result.timedOut && !result.stdout.truncated) {
      const receipt = readSetupReceipt(result.stdout.output, version);
      if (!receipt?.installed || (typeof receipt.receiptSha256 === 'string' && sha256Pattern.test(receipt.receiptSha256))) return receipt;
    }
  } catch {
    // A failed status check leaves explicit host selection available.
  }
  return null;
}

async function globalSetupExecutable(source, run = runNpm) {
  if (!platforms.includes(process.platform) || !architectures.includes(process.arch)) {
    throw new Error(`Unsupported Rallysmith target: ${process.platform}-${process.arch}.`);
  }
  const sourceNative = await nativePackageInfo();
  const expected = setupDigests(sourceNative);
  const executables = [sourceNative.relative, expected.desktop];
  const rootFiles = await packageFiles(import.meta.dirname, source);
  const nativeFiles = await packageFiles(sourceNative.directory, sourceNative.manifest, ['bin', ...executables]);
  const completeNative = new Map([...nativeFiles, [sourceNative.relative, expected.sha256], [expected.desktop, expected.desktopSha256]]);
  const npm = await npmCli();
  const packageRoot = parseGlobalPackageRoot(await run(npm, ['root', '--global']));
  const installedVersion = async () => {
    const contents = await readFile(path.join(packageRoot, 'package.json'), 'utf8').catch(error => {
      if (error.code !== 'ENOENT') throw error;
      return null;
    });
    return contents === null ? null : JSON.parse(contents).version;
  };
  const sameVersion = await installedVersion() === source.version;
  const verifyInstalled = async () => {
    await verifyPackageFiles(packageRoot, source, rootFiles);
    const installed = await nativePackageInfo({ packageRoot });
    const root = await realpath(packageRoot);
    const nativeLocations = [path.join(root, 'node_modules', installed.name), path.join(path.dirname(root), installed.name)];
    if (!nativeLocations.includes(installed.directory)) {
      throw new Error('The native package is outside the global Rallysmith installation.');
    }
    await verifyPackageFiles(installed.directory, sourceNative.manifest, completeNative);
    return resolveExecutable(installed, installed.relative);
  };
  if (sameVersion) {
    const executable = await verifyInstalled().catch(() => null);
    if (executable) return executable;
  }

  const stage = await createSetupStage();
  try {
    const launcher = path.join(stage, 'launcher');
    const native = path.join(stage, 'native');
    const pack = ['pack', '--ignore-scripts', '--dry-run=false', '--pack-destination'];
    await stagePackage(import.meta.dirname, launcher, rootFiles);
    const intact = await verifySetupPackage(sourceNative, expected).catch(() => null);
    await stagePackage(sourceNative.directory, native, intact ? completeNative : nativeFiles);
    if (!intact) {
      const download = path.join(stage, 'download');
      await mkdir(download);
      await run(npm, [...pack, download, `${sourceNative.name}@${source.version}`]);
      await mkdir(path.join(native, 'bin'), { recursive: true });
      await verifyArchive(tarball(download, sourceNative.name, source.version), completeNative, async (relative, contents) => {
        if (executables.includes(relative)) {
          await writeFile(path.join(native, relative), contents, { mode: 0o755, flag: 'wx' });
        }
      });
    }
    await run(npm, [...pack, stage, '--offline', launcher, native]);
    const rootArchive = tarball(stage, source.name, source.version);
    const nativeArchive = tarball(stage, sourceNative.name, source.version);
    await verifyArchive(rootArchive, rootFiles);
    await verifyArchive(nativeArchive, completeNative);
    const install = ['install', '--global', '--offline', '--omit=optional', '--include=prod',
      '--ignore-scripts', '--no-audit', '--no-fund', '--dry-run=false'];
    if (sameVersion) install.push('--force');
    await run(npm, [...install, rootArchive, nativeArchive]);
    try {
      return await verifyInstalled();
    } catch (error) {
      throw new Error('Global Rallysmith repair could not be verified. ' + error.message, { cause: error });
    }
  } finally {
    await rm(stage, { recursive: true, force: true });
  }
}

function displayPath(value) {
  return value.replace(/[\p{Cc}\u202a-\u202e\u2066-\u2069]/gu, '�');
}

function captureSetupOutput(stream) {
  const limit = 256 * 1024;
  let output = '';
  let truncated = false;
  stream.setEncoding('utf8');
  stream.on('data', chunk => {
    const remaining = limit - output.length;
    output += chunk.slice(0, remaining);
    truncated ||= chunk.length > remaining;
  });
  return () => ({ output, truncated });
}

function runSetupChild(executable, args, timeout) {
  // Take the child out of the foreground terminal's signal group. Keep it referenced
  // and await close so an interruption cannot leave a package or host transaction running.
  const child = spawn(executable, args, {
    detached: true, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
  });
  const stdout = captureSetupOutput(child.stdout);
  const stderr = captureSetupOutput(child.stderr);
  return new Promise((resolve, reject) => {
    let timedOut = false;
    const timer = timeout === undefined ? undefined : setTimeout(() => {
      timedOut = true;
      child.kill('SIGKILL');
      // A descendant holding a pipe open must not delay cleanup after the deadline.
      child.stdout.destroy();
      child.stderr.destroy();
    }, timeout);
    child.once('error', error => {
      clearTimeout(timer);
      reject(error);
    });
    child.once('close', (code, signal) => {
      clearTimeout(timer);
      resolve({ code: code ?? (signal ? 128 + (constants.signals[signal] ?? 1) : 1),
        stdout: stdout(), stderr: stderr(), timedOut });
    });
  });
}

function readSetupReceipt(output, version) {
  try {
    const receipt = JSON.parse(output);
    if (receipt?.version !== version) return null;
    if (receipt.installed === false) return { installed: false };
    const validHosts = ['codex', 'claude-code', 'claude-desktop'];
    if (receipt.installed !== true || !Array.isArray(receipt.hosts)
      || !receipt.hosts.length || new Set(receipt.hosts).size !== receipt.hosts.length
      || !receipt.hosts.every(host => validHosts.includes(host))
      || typeof receipt.dataDir !== 'string' || !path.isAbsolute(receipt.dataDir)
      || (receipt.project !== null && typeof receipt.project !== 'string')
      || (receipt.codexPlugin !== null && (typeof receipt.codexPlugin !== 'string'
        || !receipt.codexPlugin || !receipt.hosts.includes('codex')))) return null;
    return { ...receipt, dataDir: displayPath(receipt.dataDir) };
  } catch {
    return null;
  }
}

function sameHostSet(actual, expected) {
  return actual.length === expected.length && actual.every(host => expected.includes(host));
}

function setupDetails(value) {
  return stripVTControlCharacters(value).split(/\r?\n/).map(line => displayPath(line.trim())).filter(Boolean);
}

async function uninstallGlobal(args) {
  const npm = await npmCli();
  const packageRoot = parseGlobalPackageRoot(runNpm(npm, ['root', '--global']));
  const installed = await realpath(packageRoot).catch(error => {
    if (error.code !== 'ENOENT') throw error;
    return null;
  });
  if (installed !== await realpath(import.meta.dirname)) {
    throw new Error('Run rallysmith uninstall from the global installation. A project or npx copy does not own that installation.');
  }

  const executable = await verifiedSetupServer({ packageRoot });
  const json = args.includes('--json') || !process.stdout.isTTY;
  const nativeArgs = args.includes('--json') ? args : [...args, '--json'];
  // Wait for the native executable to exit before replacing Windows package files.
  const result = spawnSync(executable, nativeArgs, {
    encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], windowsHide: !process.stdout.isTTY,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    process.exitCode = result.status ?? 1;
    return;
  }
  const report = JSON.parse(result.stdout);
  if (typeof report.removed !== 'boolean' || typeof report.dataPreserved !== 'string') {
    throw new Error('Rallysmith did not confirm host cleanup. Run rallysmith setup-status to inspect the installation.');
  }
  const mailbox = displayPath(report.dataPreserved);
  try {
    runNpm(npm, ['uninstall', '--global', 'rallysmith', nativePackage(),
      '--ignore-scripts', '--no-audit', '--no-fund', '--offline', '--dry-run=false']);
    for (const entry of [packageRoot, path.join(path.dirname(packageRoot), nativePackage())]) {
      const present = await stat(entry).catch(error => {
        if (error.code !== 'ENOENT') throw error;
        return null;
      });
      if (present) throw new Error('Rallysmith package files are still in the npm installation.');
    }
  } catch (error) {
    const integrations = report.removed ? 'Host registrations and skills were removed.' : 'No host registrations were present.';
    throw new Error(`${integrations}\nMailbox kept at ${mailbox}\nnpm could not remove the command. Close Rallysmith and its connected apps, then rerun uninstall.\n${error.message}`);
  }
  if (json) {
    console.log(JSON.stringify({ ...report, commandRemoved: true }));
  } else {
    const colors = !Object.hasOwn(process.env, 'NO_COLOR') && process.env.TERM !== 'dumb';
    const paint = (text, code) => colors ? `\u001b[${code}m${text}\u001b[0m` : text;
    const integrations = report.removed ? 'Registrations and skills removed' : 'No registered integrations';
    console.log([
      '',
      `  ${paint('Rallysmith', '1;33')}  ${paint('✓ Uninstalled', '1;32')}`,
      '',
      '  Command   Removed from this computer',
      `  Apps      ${integrations}`,
      `  Mailbox   ${mailbox}`,
      '',
      '  Your mailbox and saved location are ready for a future reinstall.',
      '',
    ].join('\n'));
  }
}

export function reportLaunchError(error) {
  console.error('Rallysmith error');
  for (const line of error.message.split(/\r?\n/)) console.error(`  ${displayPath(line)}`);
  process.exitCode = 1;
}

async function guidedSetup(terminal, installTimeout) {
  const source = await setupPackage();
  if (terminal.interrupted) return null;
  const receipt = await setupReceiptStatus(source.version);
  const selected = await chooseSetupHosts(terminal, { version: source.version, receipt });
  if (!selected || terminal.interrupted) return null;

  const approvedHosts = selected.length ? selected : receipt.hosts;
  const args = ['setup'];
  if (selected.length) {
    args.push('--hosts', selected.join(','));
  } else {
    const current = await setupReceiptStatus(source.version);
    if (terminal.interrupted) return null;
    if (!current?.installed || current.receiptSha256 !== receipt.receiptSha256 || !sameHostSet(current.hosts, approvedHosts)) {
      const reason = !current?.installed ? 'The saved setup receipt could not be verified.'
        : !sameHostSet(current.hosts, approvedHosts) ? 'The saved app list changed.' : 'The saved setup receipt changed.';
      return { code: 1, title: 'Setup stopped', message: reason + ' Global package preparation did not start.' };
    }
    args.push('--require-existing-receipt', '--expected-receipt-sha256', receipt.receiptSha256);
  }

  terminal.show(() => writeSetupInstall(terminal.io, { interrupted: terminal.interrupted }));
  let executable;
  try {
    executable = await globalSetupExecutable(source, async (npm, npmArgs) => {
      if (terminal.interrupted) throw new Error('Package preparation interrupted.');
      const query = npmArgs[0] === 'root';
      const timeout = query ? 5000 : npmArgs[0] === 'install' ? installTimeout : npmTimeout;
      const result = await runSetupChild(process.execPath, [npm, ...npmArgs], timeout);
      if (result.timedOut) throw new Error('npm ' + npmArgs[0] + ' timed out after ' + timeout + ' ms.');
      if (result.code !== 0) throw new Error(result.stderr.output.trim() || 'npm ' + npmArgs[0] + ' failed (' + result.code + ')');
      if (query && result.stdout.truncated) throw new Error('npm returned an invalid global package directory');
      return result.stdout.output.trim();
    });
  } catch (error) {
    return { code: 1, title: 'Package preparation failed', message: 'Host setup did not start.', details: setupDetails(error.message) };
  }
  if (terminal.interrupted) return null;

  terminal.show(() => writeSetupInstall(terminal.io, { interrupted: terminal.interrupted, registering: true }));
  let native;
  try {
    native = await runSetupChild(executable, [...args, '--codex-plugin', '--json']);
  } catch (error) {
    return { code: 1, title: 'Native setup could not start', message: 'The global package may have changed.', details: setupDetails(error.message) };
  }
  const details = setupDetails(native.stderr.output);
  if (native.stderr.truncated) details.push('Additional native diagnostics were truncated.');
  if (native.code !== 0) {
    return { code: native.code, title: 'Native setup did not complete', message: 'Run rallysmith setup-status before retrying.', details };
  }
  const actual = native.stdout.truncated ? null : readSetupReceipt(native.stdout.output, source.version);
  if (!actual?.installed || !sameHostSet(actual.hosts, approvedHosts)) {
    const next = 'Run rallysmith setup-status to check the current registration.';
    return { code: 1, title: 'Setup could not be verified',
      message: actual?.installed ? 'The configured apps differ from the approved list. ' + next : next, details };
  }
  const warnings = details.filter(line => line === 'Rallysmith updated its Codex registration. Codex could not clear the old plugin cache.');
  return { code: 0, title: '✓ Setup complete', receipt: actual, details: warnings };
}

async function launchGuided(io, installTimeout) {
  const terminal = openSetupTerminal(io);
  let status;
  try {
    const outcome = await guidedSetup(terminal, installTimeout).catch(error => ({
      code: 1, title: 'Setup could not start', details: setupDetails(error.message),
    }));
    if (outcome && !terminal.interrupted) {
      process.exitCode = outcome.code;
      await waitForSetupDone(terminal, outcome);
    }
    if (terminal.interrupted) {
      process.exitCode = terminal.interrupted;
      status = 'Setup interrupted. Run rallysmith setup-status to check the current registration.';
    } else if (!outcome) {
      status = 'Setup canceled.';
    } else if (terminal.io.fullScreen) {
      status = outcome.code === 0 ? 'Rallysmith setup complete.' : 'Rallysmith setup failed. See rallysmith setup-status.';
    }
  } finally {
    terminal.close();
  }
  if (status) terminal.io.output.write(status + '\n');
}

export async function launch(args = process.argv.slice(2), io = {}, { installTimeout = npmTimeout } = {}) {
  if (args[0] === 'uninstall') return uninstallGlobal(args);
  if (shouldGuideSetup(args, io)) return launchGuided(io, installTimeout);
  let executable;
  if (args[0] === 'setup') {
    executable = await globalSetupExecutable(await setupPackage());
  } else if (args[0] === 'setup-status') {
    executable = await verifiedSetupServer();
  } else {
    executable = await resolveNative();
  }
  if (args[0] === 'setup' && !args.includes('--codex-plugin')) args = [...args, '--codex-plugin'];
  // GUI MCP hosts use pipes; keep their child console hidden while retaining an attached terminal.
  const child = spawn(executable, args, { stdio: 'inherit', windowsHide: !process.stdin.isTTY && !process.stdout.isTTY });
  const handlers = new Map();
  // Relay signals and exit status for the native invocation.
  for (const signal of process.platform === 'win32' ? ['SIGINT', 'SIGTERM'] : ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    const handler = () => { if (child.exitCode === null && child.signalCode === null) child.kill(signal); };
    handlers.set(signal, handler);
    process.on(signal, handler);
  }
  const cleanup = () => { for (const [signal, handler] of handlers) process.removeListener(signal, handler); };
  child.once('error', error => {
    cleanup();
    reportLaunchError(error);
  });
  child.once('exit', (code, signal) => {
    cleanup();
    if (signal) process.kill(process.pid, signal);
    else process.exitCode = code ?? 1;
  });
  return child;
}
