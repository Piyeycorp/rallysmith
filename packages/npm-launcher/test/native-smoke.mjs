#!/usr/bin/env node
// Install both locally built npm packages and exercise the real native server.
// All npm state, host settings, data and setup receipts stay in a disposable account.
import assert from 'node:assert/strict';
import { execFile, spawn, spawnSync } from 'node:child_process';
import { randomUUID, createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import { createServer } from 'node:http';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { promisify } from 'node:util';
import { buildRelease } from '../../../packaging/build-release.mjs';
import { npmCli, resolveNative } from '../launcher.mjs';

const repository = path.resolve(import.meta.dirname, '../../..');
const args = process.argv.slice(2);
assert.ok((args.length === 2 || (args.length === 4 && args[2] === '--release-dir')) && args[0] === '--native-build',
  'Usage: native-smoke.mjs --native-build PATH [--release-dir PATH]');
const nativeBuild = JSON.parse(await fs.readFile(args[1], 'utf8'));
const source = await fs.realpath(nativeBuild.executable);
const desktopSource = await fs.realpath(nativeBuild.desktopExecutable);
const releaseDirectory = args[3] ? path.resolve(args[3]) : null;
const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), 'rallysmith-native-smoke-')));
const home = path.join(base, 'account');
const data = path.join(base, 'mailbox', 'Rallysmith');
const env = { ...process.env, HOME: home, USERPROFILE: home,
  CODEX_HOME: path.join(home, '.codex'), CLAUDE_CONFIG_DIR: path.join(home, '.claude'),
  XDG_DATA_HOME: path.join(home, '.local', 'share'), RALLYSMITH_DATA_DIR: data,
  NPM_CONFIG_USERCONFIG: path.join(base, 'npmrc'), NPM_CONFIG_GLOBALCONFIG: path.join(base, 'global-npmrc'),
  NPM_CONFIG_CACHE: path.join(base, 'npm-cache'), NPM_CONFIG_UPDATE_NOTIFIER: 'false' };
// Simulate the selected host's account paths. Windows-only overrides on POSIX
// would intentionally select a different runtime root from isolated --home setup.
if (process.platform === 'win32') {
  env.APPDATA = path.join(home, 'AppData', 'Roaming');
  env.LOCALAPPDATA = path.join(home, 'AppData', 'Local');
} else {
  delete env.APPDATA;
  delete env.LOCALAPPDATA;
}
for (const key of ['RALLYSMITH_MCP_LOG', 'RALLYSMITH_PILOT_CHECKPOINT',
  'CLAUDE_CODE_SESSION_ID', 'CODEX_THREAD_ID']) delete env[key];
const read = filename => fs.readFile(filename, 'utf8');
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
async function write(filename, text) {
  await fs.mkdir(path.dirname(filename), { recursive: true, mode: 0o700 });
  await fs.writeFile(filename, text, { mode: 0o600 });
}
function run(program, arguments_, input, cwd = base) {
  const result = spawnSync(program, arguments_, { cwd, env, input, encoding: 'utf8', timeout: 60_000, maxBuffer: 8 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.status, 0, `${program} ${arguments_.join(' ')}\n${result.stderr}\n${result.stdout}`);
  return result.stdout;
}
async function bootstrap(npm, metadata, built, options) {
  const platformName = `@piyeycorp/rallysmith-${process.platform}-${process.arch}`;
  const tarballs = await Promise.all([built.rootTarball, built.platformTarball].map(file => fs.readFile(file)));
  const packages = new Map([[metadata.name, { ...metadata }], [platformName, {
    name: platformName, version: metadata.version, os: [process.platform], cpu: [process.arch],
  }]]);
  let registry;
  let downloads = 0;
  const server = createServer((request, response) => {
    const target = decodeURIComponent(request.url);
    const tarball = target === '/root.tgz' ? tarballs[0] : target === '/native.tgz' ? tarballs[1] : null;
    if (tarball) {
      downloads++;
      response.writeHead(200, { 'Content-Type': 'application/octet-stream' }).end(tarball);
    } else if (packages.has(target.slice(1))) {
      const pkg = packages.get(target.slice(1));
      const version = { ...pkg, dist: {
        tarball: `${registry}/${pkg.name === metadata.name ? 'root' : 'native'}.tgz`,
        integrity: `sha512-${createHash('sha512').update(tarballs[pkg.name === metadata.name ? 0 : 1]).digest('base64')}`,
      } };
      response.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify({
        name: pkg.name, versions: { [pkg.version]: version }, 'dist-tags': { latest: pkg.version },
      }));
    } else response.writeHead(404).end();
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  registry = `http://127.0.0.1:${server.address().port}`;
  try {
    const { stdout } = await promisify(execFile)(process.execPath,
      [path.join(path.dirname(npm), 'npx-cli.js'), '--yes', `${metadata.name}@${metadata.version}`, 'setup', ...options], {
        cwd: base, env: { ...env, npm_config_registry: registry, npm_config_offline: 'false', npm_config_fetch_retries: '0', npm_config_audit: 'false', npm_config_fund: 'false' },
        encoding: 'utf8', timeout: 60_000,
      });
    assert.ok(downloads >= 2, 'The isolated registry must serve both packages');
    return JSON.parse(stdout);
  } finally {
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
}
class Mcp {
  constructor(executable, arguments_, connectionEnv = env) {
    this.next = 0; this.pending = new Map(); this.stderr = '';
    this.child = spawn(executable, arguments_, { cwd: home, env: connectionEnv, stdio: ['pipe', 'pipe', 'pipe'] });
    this.child.stderr.on('data', chunk => { this.stderr += chunk; });
    this.exited = new Promise(resolve => this.child.once('close', resolve));
    const fail = error => { for (const pending of this.pending.values()) { clearTimeout(pending.timer); pending.reject(error); } this.pending.clear(); };
    readline.createInterface({ input: this.child.stdout }).on('line', line => {
      let message;
      try { message = JSON.parse(line); } catch { fail(new Error('Invalid MCP JSON')); this.child.kill(); return; }
      const pending = this.pending.get(message.id); if (!pending) return;
      this.pending.delete(message.id); clearTimeout(pending.timer);
      if (message.error) pending.reject(new Error(JSON.stringify(message.error))); else pending.resolve(message.result);
    });
    this.child.once('error', fail);
    this.child.once('close', code => fail(new Error(`MCP exited (${code}): ${this.stderr}`)));
  }
  request(method, params) {
    const id = ++this.next;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error(`MCP timed out: ${method}\n${this.stderr}`)); }, 20_000);
      this.pending.set(id, { resolve, reject, timer });
      this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }
  async initialize() {
    const result = await this.request('initialize', { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'installed-package-test', version: '1' } });
    assert.ok(result.serverInfo);
    this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' })}\n`);
    assert.ok((await this.request('tools/list', {})).tools.some(tool => tool.name === 'send_message'));
  }
  async tool(name, arguments_) {
    const result = await this.request('tools/call', { name, arguments: arguments_ });
    assert.ok(!result.isError, JSON.stringify(result));
    return JSON.parse(result.content.find(item => item.type === 'text').text);
  }
  async close() {
    this.child.stdin.end();
    let timeout;
    try { const code = await Promise.race([this.exited, new Promise((_, reject) => { timeout = setTimeout(() => reject(new Error('MCP did not stop at EOF')), 5000); })]); assert.equal(code, 0, this.stderr); }
    finally { clearTimeout(timeout); if (this.child.exitCode === null) this.child.kill(); }
  }
}
try {
  if (process.platform === 'win32') {
    // Protect only this newly created fixture; existing account ACLs stay untouched.
    const script = `$ErrorActionPreference='Stop';$p=$env:RALLYSMITH_SMOKE_ROOT;$user=[Security.Principal.WindowsIdentity]::GetCurrent().User;$acl=New-Object Security.AccessControl.DirectorySecurity;$acl.SetOwner($user);$acl.SetAccessRuleProtection($true,$false);foreach($sid in @($user,(New-Object Security.Principal.SecurityIdentifier('S-1-5-18')),(New-Object Security.Principal.SecurityIdentifier('S-1-5-32-544')))){$rule=New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow');$acl.AddAccessRule($rule)};[IO.Directory]::SetAccessControl($p,$acl)`;
    const childEnv = Object.fromEntries(Object.entries(env).filter(([key]) => key.toLowerCase() !== 'psmodulepath'));
    childEnv.PSModulePath = path.join(process.env.SystemRoot || 'C:\\Windows', 'System32/WindowsPowerShell/v1.0/Modules');
    const result = spawnSync(path.join(process.env.SystemRoot || 'C:\\Windows', 'System32/WindowsPowerShell/v1.0/powershell.exe'), ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(script, 'utf16le').toString('base64')],
      { env: { ...childEnv, RALLYSMITH_SMOKE_ROOT: base }, encoding: 'utf8', timeout: 20_000 });
    assert.ifError(result.error); assert.equal(result.status, 0, result.stderr);
  }
  await fs.mkdir(home, { recursive: true, mode: 0o700 });
  await write(env.NPM_CONFIG_USERCONFIG, ''); await write(env.NPM_CONFIG_GLOBALCONFIG, '');
  const codexConfig = path.join(home, '.codex/config.toml');
  const claudeConfig = path.join(home, '.claude.json');
  const codexText = '# keep this owner comment\nmodel = "fixture-model"\n\n[mcp_servers.fixture]\ncommand = "fixture-only-never-launched"\n';
  const claudeSettings = { theme: 'dark', mcpServers: { fixture: { command: 'fixture-only-never-launched' } } };
  await write(codexConfig, codexText); await write(claudeConfig, JSON.stringify(claudeSettings));
  const desktopConfig = process.platform === 'win32' ? path.join(env.APPDATA, 'Claude/claude_desktop_config.json')
    : process.platform === 'darwin' ? path.join(home, 'Library/Application Support/Claude/claude_desktop_config.json') : null;
  if (desktopConfig) await write(desktopConfig, JSON.stringify(claudeSettings));
  const hosts = ['codex', 'claude-code', ...(desktopConfig ? ['claude-desktop'] : [])];
  const seed = { project_name: 'Installed package café', participant_names: ['Alice', 'Bob'], grants: [
    ...['send', 'artifact_write'].map(action => ({ principal: 'Alice', peer: 'Bob', action })),
    ...['read', 'receipt', 'ack', 'artifact_read'].map(action => ({ principal: 'Bob', peer: 'Alice', action }))] };
  const first = JSON.parse(run(source, ['init-local'], JSON.stringify(seed)));
  const ids = Object.fromEntries(first.participants.map(row => [row.display_name, row.participant_id]));
  const token = path.join(data, 'mailboxes', first.project_id, 'credentials', `${ids.Bob}.token`);
  const tokenBefore = await fs.readFile(token); const sentinel = path.join(data, 'owner-note'); await write(sentinel, 'preserve owner data');
  const metadata = JSON.parse(await read(path.join(repository, 'packages/npm-launcher/package.json')));
  assert.equal(run(source, ['--version']).trim(), metadata.version);
  assert.equal(run(desktopSource, ['--version']).trim(), `rallysmith-desktop ${metadata.version}`);
  assert.equal(nativeBuild.platform, process.platform); assert.equal(nativeBuild.arch, process.arch);
  assert.equal(nativeBuild.version, metadata.version);
  const platformName = `rallysmith-${process.platform}-${process.arch}`;
  const built = releaseDirectory ? {
    platformTarball: path.join(releaseDirectory, `piyeycorp-${platformName}-${metadata.version}.tgz`),
    rootTarball: path.join(releaseDirectory, `rallysmith-${metadata.version}.tgz`),
  } : await buildRelease({ nativeBuild, out: path.join(base, 'packages'), env });
  const npm = await npmCli();
  for (const key of Object.keys(env)) if (key.toLowerCase() === 'npm_config_prefix') delete env[key];
  env.npm_config_prefix = path.join(base, 'npm-install');
  const globalRoot = run(process.execPath, [npm, 'root', '--global']).trim();
  const globalPath = path.relative(env.npm_config_prefix, globalRoot);
  assert.ok(globalPath && !path.isAbsolute(globalPath) && !globalPath.startsWith('..'));
  const options = ['--home', home, '--data-dir', data];
  const setup = await bootstrap(npm, metadata, built, [...options, '--hosts', hosts.join(',')]);
  assert.equal(setup.installed, true); assert.equal(setup.dataDir, data);
  if (process.env.RALLYSMITH_TEST_CODEX_PLUGIN === '1') {
    assert.equal(setup.codexPlugin, 'rallysmith@rallysmith');
  }
  env.npm_config_offline = 'true';
  env.npm_config_registry = 'http://127.0.0.1:1';
  const install = () => run(process.execPath, [npm, 'install', '--global', built.platformTarball, built.rootTarball, '--ignore-scripts', '--no-audit', '--no-fund', '--offline']);
  const installedServer = await resolveNative({ packageRoot: path.join(globalRoot, metadata.name) });
  const platformDirectory = path.dirname(path.dirname(installedServer));
  const platformMetadata = JSON.parse(await read(path.join(platformDirectory, 'package.json')));
  const installedDesktop = path.join(platformDirectory, platformMetadata.rallysmith.desktopExecutable);
  assert.equal(platformMetadata.rallysmith.sha256, nativeBuild.sha256);
  assert.equal(platformMetadata.rallysmith.desktopSha256, nativeBuild.desktopSha256);
  assert.equal(digest(await fs.readFile(installedServer)), nativeBuild.sha256);
  assert.equal(digest(await fs.readFile(installedDesktop)), nativeBuild.desktopSha256);
  assert.equal(run(installedDesktop, ['--version']).trim(), `rallysmith-desktop ${metadata.version}`);
  const cli = path.join(globalRoot, metadata.name, metadata.bin.rallysmith);
  const command = (action, extra = [], input) => run(process.execPath, [cli, action, ...extra], input);
  assert.equal(command('--version').trim(), metadata.version);
  assert.equal(JSON.parse(command('setup-status', ['--home', home])).installed, true);
  const config = JSON.parse(await read(claudeConfig));
  assert.equal(config.theme, 'dark'); assert.deepEqual(config.mcpServers.fixture, claudeSettings.mcpServers.fixture);
  assert.deepEqual(config.mcpServers.rallysmith.args, ['claude-code']);
  assert.equal(await fs.realpath(config.mcpServers.rallysmith.command), await fs.realpath(installedServer));
  assert.deepEqual(config.mcpServers.rallysmith.env, { RALLYSMITH_DATA_DIR: data });
  if (desktopConfig) {
    const desktop = JSON.parse(await read(desktopConfig)).mcpServers;
    assert.equal(desktop.rallysmith, undefined);
    assert.deepEqual(desktop['rallysmith-review'], { ...config.mcpServers.rallysmith, args: ['claude-review'] });
  }
  const codexSettings = await read(codexConfig);
  const codexEntry = codexSettings.match(/^rallysmith = \{ command = (.+?), args = (\[.*?\]), env = \{ RALLYSMITH_DATA_DIR = (.+?) \} \}/m);
  let codexMcp, ownedSkill;
  if (setup.codexPlugin) {
    assert.equal(setup.codexPlugin, 'rallysmith@rallysmith');
    assert.equal(codexEntry, null, 'the Codex plugin owns the only MCP route');
    const codexHome = path.join(home, '.codex');
    const installed = path.join(codexHome, 'plugins/cache/rallysmith/rallysmith', metadata.version);
    const manifest = JSON.parse(await read(path.join(installed, '.codex-plugin/plugin.json')));
    assert.equal(manifest.interface.displayName, 'Rallysmith');
    assert.ok((await fs.stat(path.join(installed, manifest.interface.logo))).isFile());
    codexMcp = JSON.parse(await read(path.join(installed, manifest.mcpServers))).mcpServers.rallysmith;
    ownedSkill = path.join(codexHome, 'rallysmith-marketplace/plugin/skills/start-team/SKILL.md');
    assert.ok((await read(ownedSkill)).includes('name: start-team'));
  } else {
    assert.ok(codexEntry, 'older Codex uses a direct MCP registration');
    const tomlString = value => value.startsWith("'") ? value.slice(1, -1) : JSON.parse(value);
    codexMcp = {command:tomlString(codexEntry[1]), args:JSON.parse(codexEntry[2]), env:{RALLYSMITH_DATA_DIR:tomlString(codexEntry[3])}};
    ownedSkill = path.join(home, '.codex/skills/rallysmith-start-team/SKILL.md');
    assert.ok((await read(ownedSkill)).includes('name: rallysmith-start-team'));
  }
  assert.equal(await fs.realpath(codexMcp.command), await fs.realpath(installedServer));
  assert.deepEqual(codexMcp.args, ['codex']);
  assert.deepEqual(codexMcp.env, {RALLYSMITH_DATA_DIR:data});
  const offlineEnv = Object.fromEntries(Object.entries(env).filter(([key]) => key.toLowerCase() !== 'path'));
  for (const [executable, args] of [[codexMcp.command, codexMcp.args], [config.mcpServers.rallysmith.command, config.mcpServers.rallysmith.args]]) {
    const registered = new Mcp(executable, args, { ...offlineEnv, PATH: '' });
    try { await registered.initialize(); }
    finally { await registered.close(); }
  }
  // Every subsequent process must recover the selected data root without the override.
  delete env.RALLYSMITH_DATA_DIR;
  const second = JSON.parse(command('init-local', [], JSON.stringify({ ...seed, project_name: 'Second installed project' })));
  assert.notEqual(second.project_id, first.project_id); assert.deepEqual(await fs.readFile(token), tokenBefore);
  const message = { project: first.project_id, sender: ids.Alice, recipient: ids.Bob,
    message_id: randomUUID(), dedupe_key: randomUUID(), body: 'Installed native message café → 🦆' };
  const artifactId = randomUUID(); const payload = Buffer.from('Installed artifact café → 🦆\n');
  const sender = new Mcp(process.execPath, [cli, 'serve-local', first.project_id, ids.Alice]);
  const recipient = new Mcp(process.execPath, [cli, 'serve-local', first.project_id, ids.Bob]);
  try {
    await sender.initialize(); await recipient.initialize();
    assert.equal((await sender.tool('put_artifact', { project: first.project_id, artifact_id: artifactId, recipient: ids.Bob,
      candidate: 'package-smoke', artifact_type: 'evidence', content_hex: payload.toString('hex') })).state, 'stored');
    assert.equal((await sender.tool('send_message', message)).state, 'stored');
    const reference = { project: first.project_id, message_id: message.message_id };
    assert.equal((await recipient.tool('read_message', reference)).body, message.body);
    const artifact = await recipient.tool('get_artifact', { project: first.project_id, artifact_id: artifactId });
    assert.deepEqual(Buffer.from(artifact.content_hex, 'hex'), payload); assert.equal(artifact.artifact.content_sha256, digest(payload));
    assert.equal((await recipient.tool('mark_received', reference)).state, 'received');
    assert.equal((await recipient.tool('ack_message', reference)).state, 'acknowledged');
  } finally { await Promise.all([sender.close(), recipient.close()]); }
  // npm owns package repair/upgrades. Windows clients are closed before file replacement.
  install();
  assert.equal(JSON.parse(command('setup', [...options, '--hosts', hosts.join(',')])).installed, true);
  const recovered = new Mcp(process.execPath, [cli, 'serve-local', first.project_id, ids.Bob]);
  try { await recovered.initialize(); const saved = await recovered.tool('read_message', { project: first.project_id, message_id: message.message_id }); assert.equal(saved.body, message.body); assert.equal(saved.receipt_recorded, true); assert.equal(saved.acknowledged, true); }
  finally { await recovered.close(); }
  const databaseBefore = digest(await fs.readFile(path.join(data, 'rallysmith.sqlite')));
  const skill = await fs.readFile(ownedSkill, 'utf8');
  await write(ownedSkill, skill + '\nOwner edit\n');
  const refused = spawnSync(process.execPath, [cli, 'uninstall', '--home', home], { cwd: base, env, encoding: 'utf8', timeout: 20_000 });
  assert.ifError(refused.error);
  assert.equal(refused.status, 1, refused.stderr);
  assert.equal(await fs.readFile(ownedSkill, 'utf8'), skill + '\nOwner edit\n');
  assert.equal(command('--version').trim(), metadata.version);
  await write(ownedSkill, skill);

  const shim = process.platform === 'win32' ? path.join(env.npm_config_prefix, 'rallysmith.cmd')
    : path.join(env.npm_config_prefix, 'bin/rallysmith');
  const uninstall = label => {
    const result = process.platform === 'win32'
      ? spawnSync(process.env.ComSpec || 'cmd.exe', ['/d', '/s', '/c', '""%RALLYSMITH_TEST_SHIM%" uninstall --home "%RALLYSMITH_TEST_HOME%""'], {
        cwd: base, env: { ...env, RALLYSMITH_TEST_SHIM: shim, RALLYSMITH_TEST_HOME: home },
        encoding: 'utf8', timeout: 60_000, windowsVerbatimArguments: true,
      })
      : spawnSync(shim, ['uninstall', '--home', home], { cwd: base, env, encoding: 'utf8', timeout: 60_000 });
    assert.ifError(result.error);
    assert.equal(result.status, 0, `${label}: ${result.stderr}`);
    assert.equal(result.stderr.trim(), '', label);
    return JSON.parse(result.stdout);
  };
  assert.deepEqual(uninstall('registered uninstall'), { removed: true, dataPreserved: data, commandRemoved: true });
  assert.equal(await fs.stat(shim).catch(() => null), null);
  assert.equal(await fs.stat(cli).catch(() => null), null);
  assert.equal(await fs.stat(installedServer).catch(() => null), null);
  assert.equal(await fs.stat(ownedSkill).catch(() => null), null);
  assert.equal(await fs.stat(setup.receiptPath).catch(() => null), null);
  assert.equal(await read(codexConfig), codexText); assert.deepEqual(JSON.parse(await read(claudeConfig)), claudeSettings);
  if (desktopConfig) assert.deepEqual(JSON.parse(await read(desktopConfig)), claudeSettings);
  assert.equal(await read(sentinel), 'preserve owner data'); assert.deepEqual(await fs.readFile(token), tokenBefore);
  assert.equal(digest(await fs.readFile(path.join(data, 'rallysmith.sqlite'))), databaseBefore);
  install();
  const removed = JSON.parse(command('setup-status', ['--home', home]));
  assert.equal(removed.installed, false); assert.equal(removed.dataDir, data);
  assert.deepEqual(uninstall('unregistered uninstall'), { removed: false, dataPreserved: data, commandRemoved: true });
  assert.equal(await fs.stat(shim).catch(() => null), null);
  assert.deepEqual(await fs.readFile(token), tokenBefore);
  console.log(`Native npm-platform smoke passed for ${process.platform}/${process.arch}: one-command setup, offline host startup, binary identity and digests, data preservation, npm repair and cleanup`);
} finally { await fs.rm(base, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 }); }
