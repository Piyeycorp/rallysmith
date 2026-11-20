import { emitKeypressEvents } from 'node:readline';
import { PassThrough } from 'node:stream';

const hosts = [
  { id: 'codex', label: 'Codex', hint: 'Local plugin when supported, direct setup otherwise.' },
  { id: 'claude-code', label: 'Claude Code CLI', hint: 'Direct project tools and skills.' },
  { id: 'claude-desktop', label: 'Claude Desktop', hint: 'Shared Code project tools and local review connector.' },
];

const tones = {
  brand: '1;38;2;242;107;29',
  title: '1',
  active: '1;38;2;21;24;29;48;2;242;107;29',
  accent: '1;38;2;242;107;29',
};

function palette(env) {
  const color = !Object.hasOwn(env, 'NO_COLOR');
  const paint = (tone, text) => color && tones[tone] ? `\x1b[${tones[tone]}m${text}\x1b[0m` : text;
  return { color, paint };
}

function cellWidth(character) {
  return /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\uff01-\uff60\uffe0-\uffe6]/u.test(character)
    ? 2 : character.length;
}

function textWidth(text) {
  return Array.from(text).reduce((width, character) => width + cellWidth(character), 0);
}

function wrap(text, width) {
  const lines = [];
  let line = '';
  let used = 0;
  function flush() {
    lines.push(line.trimEnd());
    line = '';
    used = 0;
  }
  for (const word of text.split(' ')) {
    if (line && used + textWidth(word) + 1 > width) flush();
    if (line) {
      line += ' ';
      used++;
    }
    for (const character of word) {
      const cells = cellWidth(character);
      if (line && used + cells > width) flush();
      line += character;
      used += cells;
    }
  }
  return [...lines, line.trimEnd()];
}

function screen(phase, title, { output = process.stdout, env = process.env, fullScreen = false } = {}, version) {
  const { paint } = palette(fullScreen ? env : { NO_COLOR: '' });
  const columns = output.columns || 76;
  const gutter = ' '.repeat(columns >= 40 ? 2 : 0);
  const width = Math.max(1, Math.min(72, columns - gutter.length - 1));
  const lines = [];
  let focus = 0;
  function line(text = '', { indent = 0, tone, target = lines } = {}) {
    if (tone === 'active' && target === lines) focus = lines.length;
    const pad = Math.min(indent, Math.floor(width / 4));
    for (const row of wrap(text, width - pad)) {
      target.push(row ? gutter + ' '.repeat(pad) + paint(tone, row) : '');
    }
  }
  line(version && width >= 26 ? `◆ RALLYSMITH  ·  v${version}` : '◆ RALLYSMITH', { tone: 'brand' });
  const steps = ['Choose', 'Review', 'Install', 'Summary'];
  line(width < 40 ? phase : steps.map(step => step === phase ? `[${step}]` : step).join('  ›  '));
  line('━'.repeat(width), { tone: 'accent' });
  line(title, { tone: 'title' });
  line();
  const header = lines.length;
  const capacity = output.rows == null ? Infinity : output.rows - 1;
  function draw(rows) {
    output.write((fullScreen ? '\x1b[2J\x1b[H' : '\n') + rows.join('\n') + '\n');
  }
  return {
    line,
    width,
    writeReview(page, action) {
      if (capacity < 6 || width < 16 || output.columns === 0) {
        const notice = [];
        line('Enlarge terminal', { tone: 'title', target: notice });
        line('b Back · Esc', { target: notice });
        draw(notice.slice(0, Math.max(1, capacity)));
        return { ready: false, more: false };
      }
      // Reserve the same footer height on every page, including the confirmation page.
      const footerHeight = 3;
      const paged = lines.length + footerHeight > capacity;
      const top = paged ? [gutter + paint('title', title)] : lines.slice(0, header);
      const body = lines.slice(header);
      const room = capacity - top.length - footerHeight;
      const pages = paged ? Math.ceil(body.length / room) : 1;
      const ready = page === pages - 1;
      const footer = [];
      if (ready) {
        const back = action === 0 ? paint('active', '› Back') : '  Back';
        const install = action === 1 ? paint('active', '› Install') : '  Install';
        footer.push(gutter + back + ' ' + install);
        line('Tab Move · Enter', { target: footer });
        line(paged ? '↑ Earlier · Esc' : 'Esc Cancel', { target: footer });
      } else {
        line('Details ' + (page + 1) + '/' + pages, { target: footer });
        line('↓ More · b Back', { target: footer });
        line('Esc Cancel', { target: footer });
      }
      const details = paged ? body.slice(page * room, (page + 1) * room) : body;
      draw([...top, ...details, ...footer]);
      return { ready, more: !ready };
    },
    write({ footer = [], offset } = {}) {
      const bottom = [];
      for (const text of footer) line(text, { target: bottom });
      let visible = lines;
      if (fullScreen && output.rows && lines.length + bottom.length >= output.rows) {
        if (offset !== undefined) line('↑↓ Scroll', { target: bottom });
        const top = Math.min(header, Math.max(0, output.rows - bottom.length - 4));
        const room = Math.max(1, output.rows - top - bottom.length - 1);
        const last = Math.max(top, lines.length - room);
        const start = Math.min(last, offset === undefined ? Math.max(top, focus - room + 1) : top + offset);
        visible = [...lines.slice(0, top), ...lines.slice(start, start + room)];
      }
      draw([...visible, ...bottom]);
    },
  };
}

export function shouldGuideSetup(args, { input = process.stdin, output = process.stdout, env = process.env } = {}) {
  return args.length === 1 && args[0] === 'setup' && Boolean(input.isTTY && output.isTTY)
    && typeof input.setRawMode === 'function' && !env.CI && !env.GITHUB_ACTIONS && env.TERM !== 'dumb';
}

export function supportsSetupScreen({ input = process.stdin, output = process.stdout,
  env = process.env, platform = process.platform } = {}) {
  if (!input.isTTY || !output.isTTY || env.TERM === 'dumb' || !['win32', 'darwin', 'linux'].includes(platform)
    || (output.rows > 0 && output.rows < 8)) return false;
  return (platform === 'win32' && Boolean(env.WT_SESSION))
    || /^(xterm|screen|tmux|rxvt|alacritty|kitty|foot|wezterm|vte|ghostty)(-|$)/i.test(env.TERM || '');
}

export function openSetupTerminal({ input = process.stdin, output = process.stdout,
  env = process.env, platform = process.platform } = {}) {
  const fullScreen = supportsSetupScreen({ input, output, env, platform });
  const io = { input, output, env, platform, fullScreen };
  const keys = new PassThrough();
  const raw = Boolean(input.isRaw);
  const wasFlowing = input.readableFlowing === true;
  const signals = [['SIGINT', 130], ['SIGTERM', 143]];
  if (platform !== 'win32') signals.push(['SIGHUP', 129]);
  const signalHandlers = signals.map(([name, code]) => [name, () => interrupt(code)]);
  let interruption = 0;
  let unavailable = input.destroyed || input.readableEnded;
  let pending;
  let render;
  let entered = false;
  let closed = false;

  const forward = chunk => keys.write(chunk);
  const onEnd = () => inputUnavailable();
  const onError = error => inputUnavailable(error);
  const onOutputError = error => {
    render = undefined;
    inputUnavailable(error);
  };
  function restoreInputMode() {
    if (!input.destroyed && Boolean(input.isRaw) !== raw) input.setRawMode(raw);
  }
  function inputUnavailable(error) {
    unavailable = true;
    try { restoreInputMode(); }
    catch (restoreError) { error ??= restoreError; }
    pending?.finish(null, error);
  }
  function redraw() {
    try { render?.(); }
    catch (error) { onOutputError(error); }
  }
  function interrupt(code) {
    if (interruption) return;
    interruption = code;
    if (pending) pending.finish(null);
    else if (render) redraw();
  }
  function onKey(_, key = {}) {
    if (key.ctrl && key.name === 'c') return interrupt(130);
    try { pending?.key(key); }
    catch (error) { inputUnavailable(error); }
  }
  function show(nextRender) {
    render = nextRender;
    redraw();
  }
  function wait(nextRender, keyHandler) {
    if (interruption || unavailable) return Promise.resolve(null);
    return new Promise((resolve, reject) => {
      function finish(value, error) {
        pending = undefined;
        render = undefined;
        if (error) reject(error);
        else resolve(value);
      }
      pending = { finish, key: key => keyHandler(key, finish, redraw) };
      show(nextRender);
    });
  }
  function close() {
    if (closed) return;
    closed = true;
    pending?.finish(null);
    input.off('data', forward);
    input.off('end', onEnd);
    input.off('close', onEnd);
    input.off('error', onError);
    output.off('resize', redraw);
    output.off('error', onOutputError);
    for (const [name, handler] of signalHandlers) process.off(name, handler);
    keys.off('keypress', onKey);
    keys.destroy();
    try {
      restoreInputMode();
    } finally {
      if (!wasFlowing) input.pause();
      if (entered && !output.destroyed) output.write('\x1b[?25h\x1b[?1049l');
    }
  }
  try {
    for (const [name, handler] of signalHandlers) process.on(name, handler);
    if (!unavailable) {
      input.setRawMode(true);
      emitKeypressEvents(keys);
      keys.on('keypress', onKey);
      input.on('data', forward);
      input.once('end', onEnd);
      input.once('close', onEnd);
      input.once('error', onError);
      output.on('resize', redraw);
      output.on('error', onOutputError);
      if (fullScreen) {
        entered = true;
        output.write('\x1b[?1049h\x1b[?25l');
      }
      input.resume();
    }
  } catch (error) {
    close();
    throw error;
  }
  return { io, show, wait, close, get interrupted() { return interruption; } };
}

export function writeSetupInstall(io, { interrupted, registering } = {}) {
  const ui = screen('Install', 'Installing Rallysmith', io);
  if (interrupted) {
    ui.line('Finishing the current step safely.');
    ui.line('The installer will then exit.');
  } else if (registering) {
    ui.line('Registering the approved apps.');
  } else {
    ui.line('Preparing the global npm package.');
    ui.line('Native setup will register the selected apps.');
  }
  ui.write();
}

export function writeSetupSummary({ title, message, receipt, details = [] }, io, offset) {
  const ui = screen('Summary', title, io, receipt?.version);
  if (receipt) {
    ui.line('Configured apps', { tone: 'title' });
    for (const id of receipt.hosts) {
      const { label } = hosts.find(host => host.id === id);
      const route = id === 'codex' ? (receipt.codexPlugin ? ' · Local plugin' : ' · Direct registration') : '';
      ui.line('✓ ' + label + route, { indent: 2 });
    }
    ui.line();
    ui.line('Mailbox', { tone: 'title' });
    ui.line(receipt.dataDir, { indent: 2 });
    ui.line();
    ui.line('Next', { tone: 'title' });
    ui.line('Restart the configured apps to load Rallysmith.', { indent: 2 });
    if (receipt.codexPlugin) ui.line('In Codex, open Plugins to find Rallysmith.', { indent: 2 });
    if (receipt.hosts.includes('codex') && !receipt.codexPlugin && !receipt.project) {
      ui.line();
      ui.line('Plugin setup requires a newer Codex CLI on PATH.');
    }
  }
  if (message) ui.line(message);
  for (const detail of details) ui.line(detail, { indent: 2 });
  const footer = offset === undefined ? [] : [ui.width < 26 ? '› Done · Enter' : '› Done  ·  Press Enter'];
  ui.write({ footer, offset });
}

export async function waitForSetupDone(terminal, outcome) {
  const { io } = terminal;
  if (!io.fullScreen) {
    writeSetupSummary(outcome, io);
    return;
  }
  let offset = 0;
  await terminal.wait(() => writeSetupSummary(outcome, io, offset), (key, finish, redraw) => {
    if (['return', 'enter', 'space', 'escape', 'q'].includes(key.name)) return finish(true);
    if (key.name === 'up') offset = Math.max(0, offset - 1);
    else if (key.name === 'down') offset++;
    else return;
    redraw();
  });
}

export function chooseSetupHosts(terminal, { version, receipt }) {
  const { io } = terminal;
  const { platform } = io;
  const availableHosts = platform === 'win32' || platform === 'darwin' ? hosts : hosts.slice(0, 2);
  const canKeep = receipt?.installed === true;
  const keepOption = {
    id: 'keep',
    label: 'Keep existing registrations',
    hint: canKeep ? 'Use the host list and skill scope already saved by native setup.'
      : receipt?.installed === false ? 'Unavailable. No saved setup receipt.'
        : 'Unavailable. Could not verify the setup receipt.',
  };
  const options = [...availableHosts, keepOption];
  const selected = new Set(['codex', 'claude-code']);
  let keepExisting = canKeep;
  let focus = canKeep ? options.length - 1 : 0;
  let review = false;
  let action = 0;
  let feedback = '';
  let reviewPage = 0;
  let reviewSize;
  let reviewLayout;
  const size = () => io.output.columns + 'x' + io.output.rows;

  function nativeHosts() {
    if (keepExisting) return [];
    return availableHosts.filter(({ id }) => selected.has(id)
      || (id === 'claude-code' && selected.has('claude-desktop'))).map(({ id }) => id);
  }

  function render() {
    const ui = screen(review ? 'Review' : 'Choose', review ? 'Review setup' : 'Welcome to Rallysmith', io, version);
    if (review) {
      if (reviewSize !== size()) {
        reviewSize = size();
        reviewPage = 0;
        action = 0;
      }
      const requested = nativeHosts();
      ui.line('Global npm package', { tone: 'title' });
      ui.line(`Install or reuse rallysmith@${version}.`, { indent: 2 });
      ui.line('Host registrations', { tone: 'title' });
      if (keepExisting) {
        ui.line('Reuse the host list and skill scope from the saved setup receipt.', { indent: 2 });
        for (const id of receipt.hosts) {
          ui.line('✓ ' + hosts.find(host => host.id === id).label, { indent: 2 });
        }
      } else {
        for (const { id, label, hint } of availableHosts.filter(host => requested.includes(host.id))) {
          const detail = id === 'claude-code' && !selected.has(id)
            ? 'Claude Code · Shared project tools and skills for Desktop.' : `${label} · ${hint}`;
          ui.line('✓ ' + detail, { indent: 2 });
        }
        ui.line(`--hosts ${requested.join(',')}`, { indent: 2 });
      }
      ui.line();
      ui.line('Keeps the saved mailbox location. An app may ask for confirmation.');
      ui.line();
      reviewLayout = ui.writeReview(reviewPage, action);
      return;
    } else {
      ui.line('Choose apps to configure', { tone: 'title' });
      for (let index = 0; index < options.length; index++) {
        const { id, label, hint } = options[index];
        const checked = keepExisting ? id === keepOption.id : selected.has(id);
        const mark = checked ? '✓' : id === keepOption.id && !canKeep ? '–' : '○';
        if (index === focus) ui.line(`› ${mark} ${label}`, { tone: 'active' });
        else ui.line(`${mark} ${label}`, { indent: 2, tone: 'title' });
        ui.line(hint, { indent: 4 });
      }
      ui.line();
      if (feedback) ui.line(feedback, { tone: 'title' });
    }
    ui.write({ footer: ['↑↓  Move · Space  Toggle', 'Enter  Review · Esc  Cancel'] });
  }

  return terminal.wait(render, ({ name }, finish, redraw) => {
    if (name === 'escape' || name === 'q') return finish(null);
    const enter = name === 'return' || name === 'enter';
    if (review) {
      if (reviewSize !== size()) return redraw();
      if (name === 'backspace' || name === 'b') review = false;
      else if ((name === 'up' || name === 'pageup') && reviewPage > 0) {
        reviewPage--;
        action = 0;
      } else if ((name === 'down' || name === 'pagedown') && reviewLayout.more) reviewPage++;
      else if (!reviewLayout.ready) return;
      else if (name === 'tab' || name === 'left' || name === 'right') action = 1 - action;
      else if (enter && action === 0) review = false;
      else if (enter) return finish(nativeHosts());
      else return;
    } else {
      if (name === 'up') focus = (focus + options.length - 1) % options.length;
      else if (name === 'down') focus = (focus + 1) % options.length;
      else if (name === 'space') {
        const { id } = options[focus];
        if (id === keepOption.id) {
          if (canKeep) keepExisting = !keepExisting;
        } else {
          if (keepExisting) selected.clear();
          keepExisting = false;
          if (!selected.delete(id)) selected.add(id);
        }
        feedback = '';
      } else if (enter) {
        review = keepExisting || selected.size > 0;
        reviewPage = 0;
        action = 0;
        feedback = review ? '' : 'Select at least one host to continue.';
      } else return;
    }
    redraw();
  });
}
