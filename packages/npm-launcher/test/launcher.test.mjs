import assert from 'node:assert/strict';
import { chmod, copyFile, mkdir, mkdtemp, readFile, realpath, rm, stat, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import test from 'node:test';
import { gzipSync } from 'node:zlib';
import { npmCli, resolveNative } from '../launcher.mjs';

const repository = path.resolve(import.meta.dirname, '../../..');

test('npm lookup uses the inherited CLI or a known layout relative to Node', async t => {
  const base = await mkdtemp(path.join(os.tmpdir(), 'rallysmith-npm-lookup-'));
  t.after(() => rm(base, { recursive: true, force: true }));
  const node = path.join(base, 'node', 'bin', path.basename(process.execPath));
  const inherited = path.join(base, 'npm-cli.js');
  const bundled = path.resolve(path.dirname(node), 'node_modules/npm/bin/npm-cli.js');
  const wrongName = path.join(base, 'npm.js');
  const directory = path.join(base, 'directory', 'npm-cli.js');
  await mkdir(path.dirname(node), { recursive: true });
  await mkdir(path.dirname(bundled), { recursive: true });
  await mkdir(directory, { recursive: true });
  await Promise.all([node, inherited, bundled, wrongName].map(file => writeFile(file, '')));

  assert.equal(await npmCli({ entry: inherited, execPath: node }), await realpath(inherited));
  for (const entry of ['', 'npm-cli.js', wrongName, directory, path.join(base, 'missing', 'npm-cli.js')]) {
    assert.equal(await npmCli({ entry, execPath: node }), await realpath(bundled));
  }
  const sibling = path.resolve(path.dirname(node), '../lib/node_modules/npm/bin/npm-cli.js');
  await rm(bundled);
  await mkdir(path.dirname(sibling), { recursive: true });
  await writeFile(sibling, '');
  assert.equal(await npmCli({ entry: '', execPath: node }), await realpath(sibling));

  const distro = path.resolve(path.dirname(node), '../share/nodejs/npm/bin/npm-cli.js');
  await rm(sibling);
  await mkdir(path.dirname(distro), { recursive: true });
  await writeFile(distro, '');
  if (process.platform === 'win32') {
    await assert.rejects(npmCli({ entry: '', execPath: node }), /Cannot locate npm-cli\.js/);
  } else {
    assert.equal(await npmCli({ entry: '', execPath: node }), await realpath(distro));
  }
});

test('npm lookup rejects partial paths and npm layouts redirected outside Node', async t => {
  const base = await mkdtemp(path.join(os.tmpdir(), 'rallysmith-npm-lookup-'));
  t.after(() => rm(base, { recursive: true, force: true }));
  const bin = path.join(base, 'node', 'bin');
  const node = path.join(bin, path.basename(process.execPath));
  const external = path.join(base, 'external');
  const externalCli = path.join(external, 'bin', 'npm-cli.js');
  const layout = process.platform === 'win32' ? 'node_modules' : '../lib/node_modules';
  const bundled = path.resolve(bin, layout, 'npm/bin/npm-cli.js');
  await mkdir(bin, { recursive: true });
  await mkdir(path.dirname(bundled), { recursive: true });
  await mkdir(path.dirname(externalCli), { recursive: true });
  await Promise.all([node, externalCli].map(file => writeFile(file, '')));

  const entries = ['', 'npm-cli.js', path.join(external, 'bin', 'npm.js')];
  if (process.platform === 'win32') {
    const drive = path.parse(externalCli).root;
    entries.push(externalCli.slice(drive.length - 1), drive.slice(0, 2) + 'npm-cli.js');
  }
  for (const entry of entries) {
    await assert.rejects(npmCli({ entry, execPath: node }), /Cannot locate npm-cli\.js.*npx/);
  }
  await symlink(externalCli, bundled);
  await assert.rejects(npmCli({ entry: '', execPath: node }), /Cannot locate npm-cli\.js.*npx/);
});

async function fixture(t) {
  const base = await mkdtemp(path.join(os.tmpdir(), 'rallysmith-launcher-'));
  t.after(() => rm(base, { recursive: true, force: true }));
  const root = path.join(base, 'node_modules/rallysmith');
  const native = path.join(base, `node_modules/@piyeycorp/rallysmith-${process.platform}-${process.arch}`);
  const relative = `bin/rallysmith${process.platform === 'win32' ? '.exe' : ''}`;
  const desktopRelative = `bin/rallysmith-desktop${process.platform === 'win32' ? '.exe' : ''}`;
  const desktopBytes = Buffer.from('synthetic desktop executable bytes');
  const sha = buffer => createHash('sha256').update(buffer).digest('hex');
  await mkdir(root, { recursive: true });
  await mkdir(path.join(native, 'bin'), { recursive: true });
  const launcherFiles = ['cli.mjs', 'launcher.mjs', 'setup-wizard.mjs', 'setup-stage.mjs'];
  await writeFile(path.join(root, 'package.json'), JSON.stringify({ name: 'rallysmith', version: '0.1.0',
    files: launcherFiles, optionalDependencies: { [path.basename(path.dirname(native)) + '/' + path.basename(native)]: '0.1.0' } }));
  const metadata = { name: `@piyeycorp/rallysmith-${process.platform}-${process.arch}`, version: '0.1.0',
    os: [process.platform], cpu: [process.arch], files: ['bin/'], rallysmith: { executable: relative,
      sha256: sha(await readFile(process.execPath)), desktopExecutable: desktopRelative, desktopSha256: sha(desktopBytes) } };
  await writeFile(path.join(native, 'package.json'), JSON.stringify(metadata));
  await copyFile(process.execPath, path.join(native, relative));
  await chmod(path.join(native, relative), 0o755);
  await writeFile(path.join(native, desktopRelative), desktopBytes);
  for (const name of launcherFiles) await copyFile(path.join(repository, 'packages/npm-launcher', name), path.join(root, name));
  return { base, root, native, metadata, executable: path.join(native, relative),
    desktop: path.join(native, desktopRelative), desktopBytes, cli: path.join(root, 'cli.mjs') };
}

function tarEntry(filename, bytes) {
  const header = Buffer.alloc(512);
  header.write('package/' + filename);
  header.write(bytes.length.toString(8).padStart(11, '0'), 124);
  header[156] = 48;
  header.fill(32, 148, 156);
  const checksum = header.reduce((sum, byte) => sum + byte, 0);
  header.write(checksum.toString(8).padStart(6, '0') + '\0 ', 148);
  return [header, bytes, Buffer.alloc((512 - bytes.length % 512) % 512)];
}

function mockOfflinePack() {
  return `
    if (args[0] === 'pack' && args.includes('--offline')) {
      const path = require('node:path');
      const { gzipSync } = require('node:zlib');
      ${tarEntry.toString()}
      const stage = args[args.indexOf('--pack-destination') + 1];
      for (const directory of args.slice(-2)) {
        const { name, version } = JSON.parse(fs.readFileSync(path.join(directory, 'package.json')));
        const filename = name.replace(/^@/, '').replace('/', '-') + '-' + version + '.tgz';
        const files = fs.readdirSync(directory, { recursive: true })
          .filter(file => fs.statSync(path.join(directory, file)).isFile())
          .map(file => file.split(path.sep).join('/'));
        const entries = files.flatMap(file => {
          const altered = process.env.SETUP_REPAIR_BAD === 'packed-root' && name === 'rallysmith' && file === 'launcher.mjs';
          const bytes = altered ? Buffer.from('inert substituted package bytes') : fs.readFileSync(path.join(directory, file));
          return tarEntry(file, bytes);
        });
        const archive = gzipSync(Buffer.concat([...entries, Buffer.alloc(1024)]), { level: 0 });
        fs.writeFileSync(path.join(stage, filename), archive);
        console.log(filename);
      }
      process.exit(0);
    }
  `;
}

test('launcher resolves only the matching exact-version optional package', async t => {
  const f = await fixture(t);
  assert.equal(await resolveNative({ packageRoot: f.root }), await realpath(f.executable));
  await rm(f.desktop);
  assert.equal(await resolveNative({ packageRoot: f.root }), await realpath(f.executable));
  await assert.rejects(resolveNative({ packageRoot: f.root, platform: 'freebsd' }), /Unsupported.*freebsd/);
  await assert.rejects(resolveNative({ packageRoot: f.root, arch: 'ia32' }), /Unsupported.*ia32/);
  await rm(f.native, { recursive: true });
  await assert.rejects(resolveNative({ packageRoot: f.root }), /optional.*package.*npm.*optional/i);
});

test('launcher rejects version, identity, target and executable path mismatches', async t => {
  const f = await fixture(t);
  for (const change of [{ version: '0.2.0' }, { name: '@piyeycorp/other' }, { os: ['other'] }, { cpu: ['other'] }, { rallysmith: { executable: '../../outside' } }]) {
    await writeFile(path.join(f.native, 'package.json'), JSON.stringify({ ...f.metadata, ...change }));
    await assert.rejects(resolveNative({ packageRoot: f.root }), /Invalid|mismatch|version|executable/i);
  }
  await writeFile(path.join(f.native, 'package.json'), JSON.stringify(f.metadata));
  await rm(f.executable);
  await symlink(process.execPath, f.executable);
  await assert.rejects(resolveNative({ packageRoot: f.root }), /outside|contain/i);
});

test('setup reuses exact packages and verifies replacement bytes before touching the global package', async t => {
  const f = await fixture(t);
  const npm = path.join(f.base, 'npm-cli.js');
  const npmLog = path.join(f.base, 'npm-install.log');
  const nativeLog = path.join(f.base, 'native-setup.log');
  const fetchLog = path.join(f.base, 'npm-fetch.log');
  const filename = f.metadata.name.slice(1).replace('/', '-') + '-0.1.0.tgz';
  const original = path.join(f.base, filename);
  const packed = spawnSync(process.execPath, [await npmCli(), 'pack', '--offline', '--ignore-scripts',
    '--cache', path.join(f.base, 'cache'), '--pack-destination', f.base, f.native], {
    cwd: f.base, encoding: 'utf8', timeout: 30_000,
  });
  assert.ifError(packed.error);
  assert.equal(packed.status, 0, packed.stderr);
  const manifest = Buffer.from(JSON.stringify({ ...f.metadata, description: 'different metadata' }));
  const changed = path.join(f.base, 'changed.tgz');
  await writeFile(changed, gzipSync(Buffer.concat([...tarEntry('package.json', manifest), Buffer.alloc(1024)])));
  await writeFile(path.join(f.base, 'setup'), `require('node:fs').appendFileSync(${JSON.stringify(nativeLog)}, 'setup\\n');`);
  await writeFile(npm, `
    const fs = require('node:fs');
    const path = require('node:path');
    const args = process.argv.slice(2);
    ${mockOfflinePack()}
    if (args.join(' ') === 'root --global') {
      console.log(${JSON.stringify(path.dirname(f.root))});
    } else if (args[0] === 'pack' && args.at(-1) === ${JSON.stringify(f.metadata.name + '@0.1.0')}) {
      fs.appendFileSync(${JSON.stringify(fetchLog)}, args.at(-1) + '\\n');
      fs.copyFileSync(process.env.SETUP_REPAIR_BAD === 'archive' ? ${JSON.stringify(changed)} : ${JSON.stringify(original)},
        path.join(args[args.indexOf('--pack-destination') + 1], ${JSON.stringify(filename)}));
    } else if (args[0] === 'install') {
      const archives = args.slice(-2);
      const stage = path.dirname(archives[0]);
      fs.appendFileSync(${JSON.stringify(npmLog)}, JSON.stringify([...args.slice(0, -2), ...archives.map(file => path.basename(file))]) + '\\n');
      if (!archives.every(file => path.isAbsolute(file) && path.dirname(file) === stage && fs.existsSync(file))) process.exit(19);
      fs.cpSync(path.join(stage, 'native', 'bin'), path.join(${JSON.stringify(f.native)}, 'bin'), { recursive: true });
      if (process.env.SETUP_REPAIR_BAD === 'installed') fs.writeFileSync(${JSON.stringify(f.desktop)}, 'wrong installed bytes');
    } else process.exit(19);
  `);
  const run = (bad = '', operation = 'setup') => spawnSync(process.execPath, [f.cli, operation, '--json'], {
    cwd: f.base, env: { ...process.env, npm_execpath: npm, SETUP_REPAIR_BAD: bad },
    encoding: 'utf8', timeout: 12_000,
  });
  const reuse = run();
  assert.ifError(reuse.error);
  assert.equal(reuse.status, 0, reuse.stderr);
  await assert.rejects(stat(npmLog), { code: 'ENOENT' });
  await assert.rejects(stat(fetchLog), { code: 'ENOENT' });

  await rm(f.desktop);
  const repaired = run();
  assert.ifError(repaired.error);
  assert.equal(repaired.status, 0, repaired.stderr);
  assert.deepEqual(await readFile(f.desktop), f.desktopBytes);
  const expectedArgs = ['install', '--global', '--offline', '--omit=optional', '--include=prod', '--ignore-scripts', '--no-audit',
    '--no-fund', '--dry-run=false', '--force', 'rallysmith-0.1.0.tgz', filename];
  assert.deepEqual(JSON.parse(await readFile(npmLog, 'utf8')), expectedArgs);

  await rm(f.executable);
  await writeFile(f.executable, 'inert corrupt server bytes');
  const status = run('', 'setup-status');
  assert.equal(status.status, 1);
  assert.match(status.stderr, /server differs from its package/);
  const serverRepaired = run();
  assert.ifError(serverRepaired.error);
  assert.equal(serverRepaired.status, 0, serverRepaired.stderr);
  assert.equal(createHash('sha256').update(await readFile(f.executable)).digest('hex'), f.metadata.rallysmith.sha256);

  await writeFile(f.desktop, 'tampered companion');
  const nativeBefore = await readFile(nativeLog, 'utf8');
  const globalBefore = await readFile(npmLog, 'utf8');
  const badArchive = run('archive');
  assert.ifError(badArchive.error);
  assert.equal(badArchive.status, 1, badArchive.stderr);
  assert.match(badArchive.stderr, /archive contents differ from the running installation/);
  assert.equal(await readFile(npmLog, 'utf8'), globalBefore);
  assert.equal(await readFile(nativeLog, 'utf8'), nativeBefore);
  const badRepack = run('packed-root');
  assert.ifError(badRepack.error);
  assert.equal(badRepack.status, 1, badRepack.stderr);
  assert.match(badRepack.stderr, /archive contents differ from the running installation/);
  assert.equal(await readFile(npmLog, 'utf8'), globalBefore);
  assert.equal(await readFile(nativeLog, 'utf8'), nativeBefore);
  const failed = run('installed');
  assert.ifError(failed.error);
  assert.equal(failed.status, 1);
  assert.match(failed.stderr, /repair could not be verified.*contents differ/);
  assert.equal(await readFile(nativeLog, 'utf8'), nativeBefore);

  const metadata = { ...f.metadata, rallysmith: { ...f.metadata.rallysmith, desktopExecutable: '../../outside' } };
  await writeFile(path.join(f.native, 'package.json'), JSON.stringify(metadata));
  const rejected = run();
  assert.equal(rejected.status, 1);
  assert.match(rejected.stderr, /Invalid server or desktop executable metadata/);
});

test('noninteractive launcher Node-executable fixture forwards arguments, cwd, environment, stdio and exit status', async t => {
  const f = await fixture(t);
  const script = path.join(f.base, 'echo.cjs');
  await writeFile(script, "let input='';process.stdin.on('data',d=>input+=d);process.stdin.on('end',()=>{console.log(JSON.stringify({args:process.argv.slice(2),input,cwd:process.cwd(),sentinel:process.env.RALLYSMITH_LAUNCH_TEST}));console.error('native stderr');process.exitCode=23;});");
  const args = ['setup', '--home', 'spaces and 日本語', 'setup-status', 'uninstall', 'install', 'update', 'status', 'codex', 'claude', '--ui', '--help', '--version'];
  const result = spawnSync(process.execPath, [f.cli, script, ...args], { cwd: f.base, env: { ...process.env, RALLYSMITH_LAUNCH_TEST: 'preserved' }, input: 'MCP bytes\n', encoding: 'utf8', timeout: 10_000 });
  assert.ifError(result.error);
  assert.equal(result.status, 23, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), { args, input: 'MCP bytes\n', cwd: f.base, sentinel: 'preserved' });
  assert.equal(result.stderr, 'native stderr\n');
});

test('fresh setup installs the staged launcher and native packages with the registry offline', async t => {
  const f = await fixture(t);
  const prefix = path.join(f.base, 'disposable-prefix');
  const global = path.join(prefix, process.platform === 'win32' ? 'node_modules' : 'lib/node_modules');
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^npm_config_/i.test(key)));
  const npm = await npmCli();
  const run = (cli, command) => spawnSync(process.execPath, [cli, command, '--json'], {
    cwd: f.base, env: { ...env, npm_execpath: npm, npm_config_prefix: prefix,
      npm_config_cache: path.join(f.base, 'cache'), npm_config_registry: 'http://127.0.0.1:1',
      npm_config_userconfig: path.join(f.base, 'user.npmrc'), npm_config_globalconfig: path.join(f.base, 'global.npmrc'),
      npm_config_offline: 'true' }, encoding: 'utf8', timeout: 20_000,
  });
  await mkdir(prefix);
  await writeFile(path.join(f.base, 'setup'), "console.log('verified fixture started');");
  const result = run(f.cli, 'setup');
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), 'verified fixture started');
  assert.deepEqual(await readFile(path.join(global, 'rallysmith', 'launcher.mjs')), await readFile(path.join(f.root, 'launcher.mjs')));
  assert.deepEqual(await readFile(path.join(global, f.metadata.name, f.metadata.rallysmith.desktopExecutable)), f.desktopBytes);

  await writeFile(path.join(f.base, 'uninstall'), "console.log(JSON.stringify({ removed: true, dataPreserved: 'synthetic mailbox' }));");
  const removed = run(path.join(global, 'rallysmith', 'cli.mjs'), 'uninstall');
  assert.ifError(removed.error);
  assert.equal(removed.status, 0, removed.stderr);
  assert.deepEqual(JSON.parse(removed.stdout), { removed: true, dataPreserved: 'synthetic mailbox', commandRemoved: true });
  await assert.rejects(stat(path.join(global, 'rallysmith')), { code: 'ENOENT' });
  await assert.rejects(stat(path.join(global, f.metadata.name)), { code: 'ENOENT' });
});

test('canceling or interrupting interactive setup restores state before npm starts', async t => {
  const f = await fixture(t);
  const npm = path.join(f.base, 'npm-cli.js');
  const invoked = path.join(f.base, 'npm-invoked');
  await writeFile(npm, `require('node:fs').writeFileSync(${JSON.stringify(invoked)}, 'unexpected'); process.exitCode = 19;`);
  const script = path.join(f.root, 'cancel-setup.mjs');
  await writeFile(script, `
    import { PassThrough } from 'node:stream';
    import assert from 'node:assert/strict';
    import { launch } from './launcher.mjs';
    const input = new PassThrough();
    input.isTTY = true;
    input.setRawMode = value => { input.isRaw = value; };
    const output = new PassThrough();
    output.isTTY = true;
    output.pipe(process.stdout);
    const signals = ['SIGINT', 'SIGTERM'];
    const listeners = signals.map(signal => process.listeners(signal));
    const event = process.env.SETUP_CANCEL_EVENT;
    const pending = setTimeout(() => {}, 1000);
    output.on('data', chunk => {
      if (!chunk.toString().includes('Choose apps to configure')) return;
      setImmediate(() => {
        if (!signals.includes(event)) input.write(event === 'Ctrl+C' ? '\\x03' : 'q');
        else if (process.platform === 'win32') process.emit(event);
        else process.kill(process.pid, event);
      });
    });
    await launch(['setup'], { input, output });
    clearTimeout(pending);
    assert.equal(input.isRaw, false);
    assert.deepEqual(signals.map(signal => process.listeners(signal)), listeners);
  `);
  for (const [event, code] of [['q', 0], ['Ctrl+C', 130], ['SIGINT', 130], ['SIGTERM', 143]]) {
    const result = spawnSync(process.execPath, [script], {
      cwd: f.base, env: { ...process.env, CI: '', GITHUB_ACTIONS: '', TERM: 'xterm', NO_COLOR: '1',
        npm_execpath: npm, SETUP_CANCEL_EVENT: event },
      encoding: 'utf8', timeout: 5000,
    });
    assert.ifError(result.error);
    assert.equal(result.status, code, `${event}: ${result.stderr}`);
    assert.match(result.stdout, code === 0 ? /Setup canceled/ : /Setup interrupted/);
    assert.equal((result.stdout.match(/\x1b\[\?1049h/g) || []).length, 1);
    assert.equal((result.stdout.match(/\x1b\[\?1049l/g) || []).length, 1);
  }
  await assert.rejects(stat(invoked), { code: 'ENOENT' });
});

test('confirmed setup forwards selected hosts and explicit setup keeps native arguments and output', async t => {
  const f = await fixture(t);
  const npm = path.join(f.base, 'npm-cli.js');
  await writeFile(npm, `
    if (process.argv.slice(2).join(' ') !== 'root --global') process.exit(19);
    const fs = require('node:fs');
    fs.appendFileSync('npm-calls', 'root --global\\n');
    if (process.env.SETUP_FIXTURE_EXIT === '43') fs.writeFileSync('receipt.json', '{"installed":false}');
    if (process.env.SETUP_FIXTURE_EXIT === '52') {
      const saved = JSON.parse(fs.readFileSync('receipt.json', 'utf8'));
      fs.writeFileSync('receipt.json', JSON.stringify({ ...saved, project: saved.dataDir, receiptSha256: 'b'.repeat(64) }));
    }
    if (process.env.SETUP_FIXTURE_EXIT === '44') {
      console.error('synthetic npm package error');
      process.exit(19);
    }
    console.log(${JSON.stringify(path.dirname(f.root))});
  `);
  const argumentsFile = path.join(f.base, 'setup-arguments.json');
  const mailbox = path.join(path.parse(f.base).root, 'Synthetic mailbox');
  await writeFile(path.join(f.base, 'setup'), `
    const fs = require('node:fs');
    const args = process.argv.slice(2);
    fs.writeFileSync('setup-arguments.json', JSON.stringify(args));
    if (JSON.parse(process.env.SETUP_FIXTURE_ARGS).length !== 1) {
      console.log(JSON.stringify(args));
      process.exit(0);
    }
    if (process.env.SETUP_FIXTURE_EXIT === '13') {
      console.error('synthetic native setup error');
      process.exit(13);
    }
    if (!args.includes('--json')) process.exit(39);
    const receipt = { installed: true, version: '0.1.0', hosts: ['codex', 'claude-code'],
      dataDir: ${JSON.stringify(mailbox)}, project: null, codexPlugin: null };
    if (process.env.SETUP_FIXTURE_EXIT === '45') receipt.hosts = ['unrecognized'];
    if (process.env.SETUP_FIXTURE_EXIT === '47') receipt.hosts.push('claude-desktop');
    if (process.env.SETUP_FIXTURE_EXIT === '48') receipt.hosts.pop();
    if (process.env.SETUP_FIXTURE_EXIT === '46') {
      receipt.codexPlugin = 'rallysmith@rallysmith';
      console.error('synthetic routine diagnostic');
      console.error('Rallysmith updated its Codex registration. Codex could not clear the old plugin cache.');
    }
    console.log(JSON.stringify(receipt));
  `);
  const script = path.join(f.root, 'guided-setup.mjs');
  await writeFile(script, `
    import { PassThrough } from 'node:stream';
    import { launch } from './launcher.mjs';
    const input = new PassThrough();
    input.isTTY = true;
    input.setRawMode = () => {};
    const output = new PassThrough();
    output.isTTY = true;
    output.pipe(process.stdout);
    const args = JSON.parse(process.env.SETUP_FIXTURE_ARGS);
    let chose = false;
    let finished = false;
    output.on('data', chunk => {
      const frame = chunk.toString();
      if (!chose && frame.includes('Choose apps to configure')) {
        chose = true;
        setImmediate(() => input.write(process.env.SETUP_FIXTURE_KEYS));
      }
      if (!finished && frame.includes('Done  ·  Press Enter')) {
        finished = true;
        setImmediate(() => input.write('\\r'));
      }
    });
    await launch(args, { input, output });
  `);
  const run = (args, exit = '0', keys = '\r\x1b[C\r') => spawnSync(process.execPath, [script], {
    cwd: f.base, env: { ...process.env, CI: '', GITHUB_ACTIONS: '', TERM: 'xterm', NO_COLOR: '1',
      npm_execpath: npm, SETUP_FIXTURE_ARGS: JSON.stringify(args), SETUP_FIXTURE_EXIT: exit, SETUP_FIXTURE_KEYS: keys },
    encoding: 'utf8', timeout: 5000,
  });
  const confirmed = run(['setup']);
  assert.ifError(confirmed.error);
  assert.equal(confirmed.status, 0, confirmed.stderr);
  assert.match(confirmed.stdout, /Review setup/);
  assert.match(confirmed.stdout, /Installing Rallysmith.*Preparing the global npm package/s);
  assert.deepEqual(JSON.parse(await readFile(argumentsFile, 'utf8')), ['--hosts', 'codex,claude-code', '--codex-plugin', '--json']);
  assert.equal((confirmed.stdout.match(/✓ Setup complete/g) || []).length, 1);
  assert.match(confirmed.stdout, /^\x1b\[\?1049h.*Review setup.*Installing Rallysmith.*Setup complete.*Done.*\x1b\[\?1049lRallysmith setup complete\.\r?\n$/s);
  assert.equal((confirmed.stdout.match(/\x1b\[\?1049[hl]/g) || []).length, 2);
  assert.match(confirmed.stdout, /Configured apps.*✓ Codex · Direct registration.*✓ Claude Code CLI.*Mailbox.*Synthetic mailbox.*Restart the configured apps/s);
  assert.match(confirmed.stdout, /Plugin setup requires a newer Codex CLI/);
  assert.ok(confirmed.stdout.includes(mailbox));
  assert.doesNotMatch(confirmed.stdout, /"installed"|"dataDir"|^\s*\{.*\}\s*$/m);
  assert.ok(!confirmed.stdout.includes(path.dirname(f.root)));

  const failed = run(['setup'], '13');
  assert.ifError(failed.error);
  assert.equal(failed.status, 13, failed.stderr);
  assert.match(failed.stdout, /Native setup did not complete.*synthetic native setup error.*Done.*\x1b\[\?1049lRallysmith setup failed/s);

  const npmFailed = run(['setup'], '44');
  assert.ifError(npmFailed.error);
  assert.equal(npmFailed.status, 1, npmFailed.stderr);
  assert.match(npmFailed.stdout, /Package preparation failed.*synthetic npm package error/s);

  const invalidReceipt = run(['setup'], '45');
  assert.ifError(invalidReceipt.error);
  assert.equal(invalidReceipt.status, 1, invalidReceipt.stderr);
  assert.match(invalidReceipt.stdout, /Setup could not be verified.*rallysmith setup-status/s);
  assert.doesNotMatch(invalidReceipt.stdout, /unrecognized|"dataDir"|Setup complete/);

  for (const scenario of ['47', '48']) {
    const mismatch = run(['setup'], scenario);
    assert.ifError(mismatch.error);
    assert.equal(mismatch.status, 1, mismatch.stderr);
    assert.match(mismatch.stdout, /configured apps differ from the approved list/);
    assert.doesNotMatch(mismatch.stdout, /"dataDir"|Setup complete/);
  }

  const plugin = run(['setup'], '46');
  assert.ifError(plugin.error);
  assert.equal(plugin.status, 0, plugin.stderr);
  assert.match(plugin.stdout, /✓ Codex · Local plugin.*In Codex, open Plugins/s);
  assert.match(plugin.stdout, /Codex\s+could\s+not\s+clear\s+the\s+old\s+plugin\s+cache/);
  assert.doesNotMatch(plugin.stdout, /newer Codex CLI|"codexPlugin"|synthetic routine diagnostic/);

  const explicit = run(['setup', '--hosts', 'codex', '--json', '--data-dir', f.base]);
  assert.ifError(explicit.error);
  assert.equal(explicit.status, 0, explicit.stderr);
  assert.deepEqual(JSON.parse(explicit.stdout), ['--hosts', 'codex', '--json', '--data-dir', f.base, '--codex-plugin']);

  const receiptFile = path.join(f.base, 'receipt.json');
  const saved = { installed: true, version: '0.1.0', hosts: ['claude-desktop'],
    dataDir: mailbox, project: null, codexPlugin: null, receiptSha256: 'a'.repeat(64) };
  await writeFile(receiptFile, JSON.stringify(saved));
  await writeFile(path.join(f.base, 'setup-status'), `
    const fs = require('node:fs');
    const saved = JSON.parse(fs.readFileSync('receipt.json', 'utf8'));
    console.log(JSON.stringify(saved));
    if (process.env.SETUP_FIXTURE_EXIT === '42') fs.writeFileSync('receipt.json', '{"installed":false,"version":"0.1.0"}');
    if (process.env.SETUP_FIXTURE_EXIT === '49') {
      fs.writeFileSync('receipt.json', JSON.stringify({ ...saved, hosts: ['claude-code'] }));
    }
  `);
  await writeFile(path.join(f.base, 'setup'), `
    const receipt = JSON.parse(require('node:fs').readFileSync('receipt.json', 'utf8'));
    const args = process.argv.slice(2);
    if (args.includes('--hosts') || !args.includes('--require-existing-receipt')) process.exit(41);
    if (!receipt.installed) {
      console.error('native fixture: a saved setup receipt is required');
      process.exit(1);
    }
    const fingerprint = args.indexOf('--expected-receipt-sha256');
    if (fingerprint < 0 || args[fingerprint + 1] !== receipt.receiptSha256) {
      console.error('native fixture: the approved setup receipt changed');
      process.exit(1);
    }
    require('node:fs').writeFileSync('setup-arguments.json', JSON.stringify(args));
    if (process.env.SETUP_FIXTURE_EXIT === '50') receipt.hosts.push('claude-code');
    if (process.env.SETUP_FIXTURE_EXIT === '51') receipt.hosts.pop();
    console.log(JSON.stringify(receipt));
  `);
  const upgrade = run(['setup'], '0', '\r\x1b[C\r');
  assert.ifError(upgrade.error);
  assert.equal(upgrade.status, 0, upgrade.stderr);
  assert.match(upgrade.stdout, /saved setup receipt/);
  assert.deepEqual(JSON.parse(await readFile(argumentsFile, 'utf8')), [
    '--require-existing-receipt', '--expected-receipt-sha256', saved.receiptSha256, '--codex-plugin', '--json',
  ]);
  assert.match(upgrade.stdout, /Configured apps\s*\n\s*✓ Claude Desktop\s*\n/);

  const disappeared = run(['setup'], '42', '\r\x1b[C\r');
  assert.ifError(disappeared.error);
  assert.equal(disappeared.status, 1, disappeared.stderr);
  assert.match(disappeared.stdout, /receipt could not be verified\. Global package\s+preparation did not start/);

  await writeFile(receiptFile, JSON.stringify(saved));
  const npmLog = path.join(f.base, 'npm-calls');
  const npmCalls = await readFile(npmLog, 'utf8');
  const changedBeforeNpm = run(['setup'], '49');
  assert.ifError(changedBeforeNpm.error);
  assert.equal(changedBeforeNpm.status, 1, changedBeforeNpm.stderr);
  assert.match(changedBeforeNpm.stdout, /The saved app list changed/);
  assert.equal(await readFile(npmLog, 'utf8'), npmCalls);

  await writeFile(receiptFile, JSON.stringify(saved));
  const disappearedDuringNpm = run(['setup'], '43', '\r\x1b[C\r');
  assert.ifError(disappearedDuringNpm.error);
  assert.equal(disappearedDuringNpm.status, 1, disappearedDuringNpm.stderr);
  assert.match(disappearedDuringNpm.stdout, /Installing Rallysmith.*Preparing the global npm package/s);
  assert.match(disappearedDuringNpm.stdout, /Native setup did not complete.*native fixture: a saved setup receipt is required/s);

  await writeFile(receiptFile, JSON.stringify(saved));
  const previousArgs = await readFile(argumentsFile, 'utf8');
  const changedScopeDuringNpm = run(['setup'], '52');
  assert.ifError(changedScopeDuringNpm.error);
  assert.equal(changedScopeDuringNpm.status, 1, changedScopeDuringNpm.stderr);
  assert.match(changedScopeDuringNpm.stdout, /the approved setup receipt changed/);
  assert.equal(await readFile(argumentsFile, 'utf8'), previousArgs);

  for (const [scenario, hosts] of [['50', ['claude-desktop']], ['51', ['claude-desktop', 'claude-code']]]) {
    await writeFile(receiptFile, JSON.stringify({ ...saved, hosts }));
    const mismatch = run(['setup'], scenario);
    assert.ifError(mismatch.error);
    assert.equal(mismatch.status, 1, mismatch.stderr);
    assert.match(mismatch.stdout, /configured apps differ from the approved list/);
    assert.doesNotMatch(mismatch.stdout, /"dataDir"|Setup complete/);
  }
});

test('Ctrl+C waits for active package or native setup work before restoring the screen', async t => {
  const f = await fixture(t);
  const npm = path.join(f.base, 'npm-cli.js');
  await writeFile(npm, `
    const fs = require('node:fs');
    const args = process.argv.slice(2);
    ${mockOfflinePack()}
    const stage = process.env.SETUP_TEST_STAGE;
    if (process.argv[2] === 'root') {
      console.log(stage === 'npm' ? ${JSON.stringify(path.join(f.base, 'empty-global'))} : ${JSON.stringify(path.dirname(f.root))});
    } else if (process.argv[2] === 'install' && stage === 'npm') {
      fs.writeFileSync('npm.started', '');
      setTimeout(() => fs.writeFileSync('npm.finished', ''), 350);
    } else process.exit(19);
  `);
  await writeFile(path.join(f.base, 'setup'), `
    const fs = require('node:fs');
    fs.writeFileSync('native.started', '');
    setTimeout(() => {
      fs.writeFileSync('native.finished', '');
      console.log(JSON.stringify({ installed: true, version: '0.1.0', hosts: ['codex', 'claude-code'],
        dataDir: ${JSON.stringify(f.base)}, project: null, codexPlugin: null }));
    }, 350);
  `);
  const script = path.join(f.root, 'interrupt-setup.mjs');
  await writeFile(script, `
    import assert from 'node:assert/strict';
    import { existsSync } from 'node:fs';
    import { PassThrough } from 'node:stream';
    import { launch } from './launcher.mjs';
    const input = new PassThrough();
    input.isTTY = true;
    input.setRawMode = value => { input.isRaw = value; };
    const output = new PassThrough();
    output.isTTY = true;
    output.pipe(process.stdout);
    let selected = false;
    output.on('data', chunk => {
      if (selected || !chunk.toString().includes('Choose apps to configure')) return;
      selected = true;
      setImmediate(() => input.write('\\r\\t\\r'));
    });
    const stage = process.env.SETUP_TEST_STAGE;
    const timer = setInterval(() => {
      if (!existsSync(stage + '.started')) return;
      clearInterval(timer);
      assert.equal(existsSync(stage + '.finished'), false);
      input.write('\\x03');
    }, 10);
    await launch(['setup'], { input, output });
    clearInterval(timer);
    assert.equal(existsSync(stage + '.finished'), true);
    assert.equal(input.isRaw, false);
    assert.equal(input.listenerCount('data'), 0);
    assert.equal(output.listenerCount('resize'), 0);
  `);
  for (const stage of ['npm', 'native']) {
    const result = spawnSync(process.execPath, [script], {
      cwd: f.base, env: { ...process.env, CI: '', GITHUB_ACTIONS: '', TERM: 'xterm', NO_COLOR: '1',
        npm_execpath: npm, SETUP_TEST_STAGE: stage }, encoding: 'utf8', timeout: 7000,
    });
    assert.ifError(result.error);
    assert.equal(result.status, 130, result.stderr);
    assert.match(result.stdout, /Finishing the current step safely\..*\x1b\[\?1049lSetup interrupted/s);
    assert.doesNotMatch(result.stdout, /Setup complete|Done.*Press Enter/);
    assert.equal((result.stdout.match(/\x1b\[\?1049[hl]/g) || []).length, 2);
    if (stage === 'npm') await assert.rejects(stat(path.join(f.base, 'native.started')), { code: 'ENOENT' });
  }
});

test('stuck npm installs time out, including after Ctrl+C, without starting native setup', async t => {
  const f = await fixture(t);
  const npm = path.join(f.base, 'npm-cli.js');
  await writeFile(npm, `
    const fs = require('node:fs');
    const args = process.argv.slice(2);
    ${mockOfflinePack()}
    if (process.argv[2] === 'root') {
      console.log(${JSON.stringify(path.join(f.base, 'empty-global'))});
    } else if (process.argv[2] === 'install') {
      fs.writeFileSync(process.env.SETUP_TEST_PID, String(process.pid));
      setInterval(() => {}, 1000);
    } else process.exit(19);
  `);
  const nativeMarker = path.join(f.base, 'native-started');
  await writeFile(path.join(f.base, 'setup'), "require('node:fs').writeFileSync('native-started', '');");
  const script = path.join(f.root, 'timeout-setup.mjs');
  await writeFile(script, `
    import assert from 'node:assert/strict';
    import { existsSync } from 'node:fs';
    import { PassThrough } from 'node:stream';
    import { launch } from './launcher.mjs';
    const input = new PassThrough();
    input.isTTY = true;
    input.setRawMode = value => { input.isRaw = value; };
    const output = new PassThrough();
    output.isTTY = true;
    output.pipe(process.stdout);
    let selected = false;
    let done = false;
    output.on('data', chunk => {
      const frame = chunk.toString();
      if (!selected && frame.includes('Choose apps to configure')) {
        selected = true;
        setImmediate(() => input.write('\\r\\t\\r'));
      }
      if (!done && frame.includes('Done  ·  Press Enter')) {
        done = true;
        setImmediate(() => input.write('\\r'));
      }
    });
    const watch = process.env.SETUP_TEST_INTERRUPT === '1' ? setInterval(() => {
      if (!existsSync(process.env.SETUP_TEST_PID)) return;
      clearInterval(watch);
      input.write('\\x03');
    }, 10) : undefined;
    await launch(['setup'], { input, output }, { installTimeout: 1100 });
    clearInterval(watch);
    assert.equal(input.isRaw, false);
    assert.equal(input.listenerCount('data'), 0);
    assert.equal(output.listenerCount('resize'), 0);
  `);
  for (const interrupted of ['0', '1']) {
    const pidFile = path.join(f.base, 'npm-' + interrupted + '.pid');
    const result = spawnSync(process.execPath, [script], {
      cwd: f.base, env: { ...process.env, CI: '', GITHUB_ACTIONS: '', TERM: 'xterm', NO_COLOR: '1',
        npm_execpath: npm, SETUP_TEST_INTERRUPT: interrupted, SETUP_TEST_PID: pidFile },
      encoding: 'utf8', timeout: 7000,
    });
    assert.ifError(result.error);
    assert.equal(result.status, interrupted === '1' ? 130 : 1, result.stderr);
    const npmPid = Number(await readFile(pidFile, 'utf8'));
    assert.ok(Number.isSafeInteger(npmPid) && npmPid > 0);
    assert.throws(() => process.kill(npmPid, 0), { code: 'ESRCH' });
    assert.equal((result.stdout.match(/\x1b\[\?1049[hl]/g) || []).length, 2);
    if (interrupted === '1') assert.match(result.stdout, /Finishing the current step safely.*Setup interrupted/s);
    else assert.match(result.stdout, /npm install timed out after 1100 ms.*Done.*Rallysmith setup failed/s);
    await assert.rejects(stat(nativeMarker), { code: 'ENOENT' });
  }
});

test('POSIX launcher forwards termination to the child', { skip: process.platform === 'win32' }, async t => {
  const f = await fixture(t);
  const script = path.join(f.base, 'signal.cjs');
  await writeFile(script, "process.on('SIGTERM',()=>{console.error('child terminated');process.exit(42)});console.log('ready');setInterval(()=>{},1000);");
  const child = spawn(process.execPath, [f.cli, script], { stdio: ['pipe', 'pipe', 'pipe'] });
  t.after(() => child.kill('SIGKILL'));
  await new Promise((resolve, reject) => { child.once('error', reject); child.stdout.once('data', resolve); });
  let stderr = ''; child.stderr.on('data', data => { stderr += data; });
  const closed = new Promise(resolve => child.once('exit', (code, signal) => resolve({ code, signal })));
  child.kill('SIGTERM');
  assert.deepEqual(await closed, { code: 42, signal: null });
  assert.match(stderr, /child terminated/);
});
