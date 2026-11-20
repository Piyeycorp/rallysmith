import assert from 'node:assert/strict';
import { PassThrough } from 'node:stream';
import test from 'node:test';
import { stripVTControlCharacters } from 'node:util';
import { chooseSetupHosts, openSetupTerminal, shouldGuideSetup, supportsSetupScreen,
  waitForSetupDone, writeSetupInstall, writeSetupSummary } from '../setup-wizard.mjs';

const desktopReceipt = { installed: true, hosts: ['claude-desktop'] };

function terminal(env = { TERM: 'xterm-256color', NO_COLOR: '' }) {
  const input = new PassThrough();
  const output = new PassThrough();
  input.isTTY = output.isTTY = true;
  input.isRaw = false;
  input.setRawMode = value => { input.isRaw = value; };
  let transcript = '';
  output.on('data', bytes => { transcript += bytes; });
  return { input, output, env, transcript: () => transcript };
}

async function choose(options) {
  const session = openSetupTerminal(options);
  try {
    return await chooseSetupHosts(session, options);
  } finally {
    session.close();
  }
}

test('only bare interactive setup opens the wizard', () => {
  const io = terminal();
  assert.equal(shouldGuideSetup(['setup'], io), true);
  for (const args of [['setup', '--hosts', 'claude-code'], ['setup', '--json'], ['setup', '--home', '/test'], ['setup', '--help'], ['claude-code']]) {
    assert.equal(shouldGuideSetup(args, io), false);
  }
  assert.equal(shouldGuideSetup(['setup'], { ...io, env: { CI: 'true' } }), false);
  assert.equal(shouldGuideSetup(['setup'], { ...io, env: { TERM: 'dumb' } }), false);
  assert.equal(shouldGuideSetup(['setup'], { ...io, output: { isTTY: false } }), false);
});

test('alternate screen capability is independent of color and platform defaults', () => {
  const io = terminal();
  assert.equal(supportsSetupScreen({ ...io, platform: 'win32', env: { WT_SESSION: 'fixture', NO_COLOR: '' } }), true);
  assert.equal(supportsSetupScreen({ ...io, platform: 'darwin', env: { TERM: 'xterm-256color' } }), true);
  assert.equal(supportsSetupScreen({ ...io, platform: 'linux', env: { TERM: 'tmux-256color' } }), true);
  assert.equal(supportsSetupScreen({ ...io, platform: 'win32', env: {} }), false);
  assert.equal(supportsSetupScreen({ ...io, platform: 'linux', env: { TERM: 'linux' } }), false);
  assert.equal(supportsSetupScreen({ ...io, platform: 'win32', env: { TERM: 'dumb', WT_SESSION: 'fixture' } }), false);
  assert.equal(supportsSetupScreen({ ...io, platform: 'win32', output: { isTTY: false } }), false);
});

test('choose and review can go back before confirming both Claude registrations', async () => {
  const io = terminal();
  const selected = choose({ ...io, platform: 'win32', version: '0.1.7' });
  io.input.write(' \x1b[B\x1b[B \r');
  assert.match(io.transcript(), /Review/);
  assert.match(io.transcript(), /Claude Code CLI.*project tools/s);
  assert.match(io.transcript(), /Claude Desktop.*review connector/s);
  io.input.write('\r');
  assert.match(io.transcript(), /Choose apps to configure/);
  io.input.write('\r\x1b[C\r');
  assert.deepEqual(await selected, ['claude-code', 'claude-desktop']);
  assert.equal(io.input.isRaw, false);
  assert.doesNotMatch(io.transcript(), /\x1b\[[\d;]+m/);
});

test('Windows Terminal cancel restores the previous screen and listeners', async () => {
  const canceled = terminal({ WT_SESSION: 'fixture' });
  const choice = choose({ ...canceled, platform: 'win32', version: '0.1.7' });
  canceled.input.write('\rq');
  assert.equal(await choice, null);
  assert.equal(canceled.input.isRaw, false);
  assert.match(canceled.transcript(), /\x1b\[\?25l.*\x1b\[1;38;2;242;107;29m.*Review setup.*\x1b\[\?25h/s);
  assert.equal(canceled.output.listenerCount('resize'), 0);
  assert.match(canceled.transcript(), /^\x1b\[\?1049h.*\x1b\[\?1049l$/s);
  for (const event of ['data', 'keypress', 'end', 'close', 'error']) {
    assert.equal(canceled.input.listenerCount(event), 0, event);
  }
});

test('terminal EOF leaves no selection and restores the alternate screen where used', async () => {
  const alternate = terminal({ TERM: 'xterm' });
  const alternateChoice = choose({ ...alternate, platform: 'darwin', version: '0.1.7' });
  alternate.input.end();
  assert.equal(await alternateChoice, null);
  assert.equal(alternate.input.isRaw, false);
  assert.match(alternate.transcript(), /\x1b\[\?1049h.*\x1b\[\?1049l/s);

  const closed = terminal();
  const ended = choose({ ...closed, platform: 'linux', version: '0.1.7' });
  assert.doesNotMatch(closed.transcript(), /Claude Desktop/);
  closed.input.end();
  assert.equal(await ended, null);
  assert.equal(closed.input.isRaw, false);
});

test('Desktop alone requests shared Code project tools and local review', async () => {
  const io = terminal();
  const selected = choose({ ...io, platform: 'win32', version: '0.1.7' });
  io.input.write(' \x1b[B \x1b[B \r');
  assert.match(io.transcript(), /Shared project tools and skills for Desktop/);
  assert.match(io.transcript(), /Shared Code project tools and local review connector/);
  io.input.write('\x1b[C\r');
  assert.deepEqual(await selected, ['claude-code', 'claude-desktop']);
});

test('verified receipt is the default upgrade and requests no explicit hosts', async () => {
  const io = terminal();
  const selected = choose({ ...io, platform: 'win32', receipt: desktopReceipt, version: '0.1.7' });
  assert.match(io.transcript(), /› ✓ Keep existing registrations/);
  io.input.write('\r');
  assert.match(io.transcript(), /Reuse the host list and skill scope from the saved setup receipt\.\n\s+✓ Claude Desktop/);
  io.input.write('\x1b[C\r');
  assert.deepEqual(await selected, []);
});

test('keep existing is unavailable when the receipt is absent or unverified', async () => {
  for (const [receipt, reason] of [[{ installed: false }, 'No saved setup receipt'], [null, 'Could not verify the setup receipt']]) {
    const io = terminal();
    const selected = choose({ ...io, platform: 'win32', receipt, version: '0.1.7' });
    io.input.write('\x1b[A \r');
    assert.match(io.transcript(), new RegExp(reason));
    assert.match(io.transcript(), /--hosts codex,claude-code/);
    io.input.write('\x1b[C\r');
    assert.deepEqual(await selected, ['codex', 'claude-code']);
  }
});

test('narrow NO_COLOR screens wrap details and preserve actionable copy', async () => {
  const io = terminal();
  io.output.columns = 41;
  const choice = choose({ ...io, platform: 'win32', receipt: desktopReceipt, version: '0.1.7' });
  io.input.write('\r');
  io.input.write('q');
  assert.equal(await choice, null);
  writeSetupSummary({ title: '✓ Setup complete', receipt: {
    version: '0.1.7', hosts: ['codex', 'claude-desktop'], codexPlugin: null, project: null,
    dataDir: 'C:\\synthetic\\An example mailbox with an unusually long folder name\\mailbox',
  } }, io);
  assert.doesNotMatch(io.transcript(), /\x1b\[[\d;]+m/);
  assert.match(io.transcript(), /Keep existing registrations/);
  assert.match(io.transcript(), /✓ Claude Desktop/);
  assert.match(io.transcript(), /unusually long folder\s+name\\mailbox/);
  assert.match(io.transcript(), /Restart the configured apps/);
  assert.ok(stripVTControlCharacters(io.transcript()).split('\n').every(line => line.length < io.output.columns));
});

test('every setup screen fits a 20-column terminal with and without color', async () => {
  for (const env of [{ TERM: 'xterm' }, { TERM: 'xterm', NO_COLOR: '' }]) {
    const io = terminal(env);
    io.output.columns = 20;
    const choice = choose({ ...io, platform: 'win32', receipt: desktopReceipt, version: '0.1.7' });
    io.input.write('\r\t\r');
    assert.deepEqual(await choice, []);
    writeSetupInstall(io);
    writeSetupSummary({ title: '✓ Setup complete', receipt: { ...desktopReceipt,
      version: '0.1.7', codexPlugin: null, project: null,
      dataDir: 'C:\\東京東京東京東京東京東京\\mailbox',
    } }, io);
    const plain = stripVTControlCharacters(io.transcript());
    assert.match(plain, /› Install/);
    assert.match(plain, /✓ Claude Desktop/);
    for (const line of plain.split('\n')) {
      const width = line.length + (line.match(/[東京]/g)?.length ?? 0);
      assert.ok(width < io.output.columns, line);
    }
  }
});

test('one NO_COLOR screen spans choose, review, install and Done with no main-screen clearing', async () => {
  const io = terminal();
  const session = openSetupTerminal({ ...io, platform: 'win32' });
  const choice = chooseSetupHosts(session, { version: '0.1.7', receipt: desktopReceipt });
  io.input.write('\r\t\r');
  assert.deepEqual(await choice, []);
  assert.equal(io.input.isRaw, true);
  session.show(() => writeSetupInstall(session.io));
  const done = waitForSetupDone(session, { title: 'Synthetic setup failure', message: 'Readable diagnostic.' });
  assert.match(io.transcript(), /Synthetic setup failure.*Readable diagnostic.*Done.*Press Enter/s);
  assert.doesNotMatch(io.transcript(), /\x1b\[\?1049l/);
  io.input.write('\r');
  await done;
  session.close();
  session.close();
  const transcript = io.transcript();
  assert.equal((transcript.match(/\x1b\[\?1049h/g) || []).length, 1);
  assert.equal((transcript.match(/\x1b\[\?1049l/g) || []).length, 1);
  assert.match(transcript, /^\x1b\[\?1049h\x1b\[\?25l.*\x1b\[\?25h\x1b\[\?1049l$/s);
  assert.doesNotMatch(transcript, /\x1b\[[\d;]+m/);
  assert.equal(io.input.isRaw, false);
  assert.equal(io.input.isPaused(), true);
  assert.equal(io.output.listenerCount('resize'), 0);
});

test('an unsupported TTY uses the keyboard wizard and a plain summary without a Done prompt', async () => {
  const io = terminal({ TERM: 'vt100' });
  const session = openSetupTerminal({ ...io, platform: 'linux' });
  const choice = chooseSetupHosts(session, { version: '0.1.7' });
  io.input.write('\r\t\r');
  assert.deepEqual(await choice, ['codex', 'claude-code']);
  await waitForSetupDone(session, { title: 'Synthetic success' });
  session.close();
  assert.match(io.transcript(), /Synthetic success/);
  assert.doesNotMatch(io.transcript(), /Done|[\x1b]/);
});

test('a short screen keeps Done visible while long failure details scroll', async () => {
  const io = terminal();
  io.output.columns = 20;
  io.output.rows = 12;
  const session = openSetupTerminal({ ...io, platform: 'linux' });
  const done = waitForSetupDone(session, {
    title: 'Setup failed',
    details: Array.from({ length: 20 }, (_, index) => 'Diagnostic ' + (index + 1)),
  });
  const frame = () => stripVTControlCharacters(io.transcript().split('\x1b[2J\x1b[H').at(-1));
  assert.match(frame(), /Diagnostic 1\b/);
  assert.match(frame(), /Done · Enter/);
  io.input.write('\x1b[B'.repeat(20));
  assert.match(frame(), /Diagnostic 20\b/);
  assert.match(frame(), /Done · Enter/);
  assert.ok(frame().trimEnd().split('\n').length < io.output.rows);
  io.input.write('\r');
  await done;
  session.close();
});

function reviewFrame(io) {
  return stripVTControlCharacters(io.transcript().split('\x1b[2J\x1b[H').at(-1)).trimEnd();
}

function readReviewPages(io) {
  const scope = [];
  for (let page = 0; page < 30; page++) {
    const frame = reviewFrame(io).split('\n');
    assert.ok(frame.length < io.output.rows);
    scope.push(...frame.slice(1, -3));
    if (!frame.some(line => line.includes('↓ More'))) return scope.join(' ').replace(/\s+/g, ' ');
    io.input.write('\x1b[B');
  }
  assert.fail('Review never reached its confirmation page');
}

test('short reviews expose the package and all three apps before Install can be activated', async () => {
  for (const [columns, rows] of [[80, 12], [20, 8]]) {
    const io = terminal();
    Object.assign(io.output, { columns, rows });
    const choice = choose({ ...io, platform: 'win32', version: '0.1.7' });
    io.input.write('\x1b[B\x1b[B \r');
    const first = reviewFrame(io);
    assert.match(first, /Details 1\/[2-9]/);
    io.input.write('\t\r');
    assert.equal(reviewFrame(io), first);
    assert.equal(io.input.isRaw, true);
    const scope = readReviewPages(io);
    assert.match(scope, /Global npm package.*rallysmith@0\.1\.7/);
    assert.match(scope, /✓ Codex.*✓ Claude Code CLI.*✓ Claude Desktop/);
    assert.match(reviewFrame(io), /› Back\s+Install/);
    io.input.write('\t\r');
    assert.deepEqual(await choice, ['codex', 'claude-code', 'claude-desktop']);
  }
});

test('a saved receipt review resets on resize and a tiny window blocks confirmation', async () => {
  const io = terminal();
  Object.assign(io.output, { columns: 80, rows: 12 });
  const receipt = { installed: true, hosts: ['claude-code', 'claude-desktop'] };
  const choice = choose({ ...io, platform: 'win32', version: '0.1.7', receipt });
  io.input.write('\r');
  const firstScope = readReviewPages(io);
  assert.match(firstScope, /rallysmith@0\.1\.7.*saved setup receipt.*✓ Claude Code CLI.*✓ Claude Desktop/);
  io.input.write('\t');
  assert.match(reviewFrame(io), /› Install/);

  Object.assign(io.output, { columns: 20, rows: 8 });
  io.input.write('\r');
  assert.match(reviewFrame(io), /Details 1\//);
  io.input.write('\t\r');
  assert.match(reviewFrame(io), /Details 1\//);

  Object.assign(io.output, { columns: 14, rows: 6 });
  io.output.emit('resize');
  assert.match(reviewFrame(io), /Enlarge\s+terminal/);
  io.input.write('\x1b[B\t\r');
  assert.match(reviewFrame(io), /Enlarge\s+terminal/);
  assert.equal(io.input.isRaw, true);

  Object.assign(io.output, { columns: 20, rows: 8 });
  io.output.emit('resize');
  assert.match(reviewFrame(io), /Details 1\//);
  assert.match(readReviewPages(io), /✓ Claude Code CLI.*✓ Claude Desktop/);
  io.input.write('\t\r');
  assert.deepEqual(await choice, []);
});
