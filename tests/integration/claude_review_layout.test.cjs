// Real layout checks in an isolated headless browser; no live review or mailbox.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');

const browserPath = process.env.RALLYSMITH_TEST_BROWSER || [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
].find(file => fs.existsSync(file));
assert.ok(browserPath, 'Set RALLYSMITH_TEST_BROWSER to an installed Chromium browser');
const card = fs.readFileSync(path.join(__dirname, '../../apps/server/src/claude_review.html'), 'utf8');
const proposal = 'Project: Synthetic layout test\n' + 'Long rule: café 🦆 preserve the approved scope.\n'.repeat(200);
const fixture = `<!doctype html><meta charset="utf-8"><style>html,body{margin:0;height:100%}iframe{width:100%;height:100%;border:0}</style>
<iframe id="card"></iframe><script>
const frame=document.getElementById('card');
window.addEventListener('message', event => {
  if(event.source!==frame.contentWindow) return;
  const message=event.data;
  if(message.method==='ui/initialize') frame.contentWindow.postMessage({jsonrpc:'2.0',id:message.id,result:{}},'*');
  if(message.method==='ui/notifications/initialized') frame.contentWindow.postMessage({jsonrpc:'2.0',method:'ui/notifications/tool-result',params:{_meta:{rallysmithReview:{title:'Review your team',message:${JSON.stringify(proposal)},review_id:'e96fcd36-688b-421f-83d3-921d30b68c18',proof:'${'a'.repeat(64)}'}}}},'*');
});
frame.srcdoc=${JSON.stringify(card).replaceAll('<', '\\u003c')};
</script>`;
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'rallysmith-review-layout-'));
const browser = spawn(browserPath, ['--headless=new', '--remote-debugging-port=0',
  '--user-data-dir=' + profile, '--disable-background-networking', '--disable-component-update',
  '--no-first-run', '--disable-extensions', 'about:blank'], { windowsHide: true, stdio: 'ignore' });
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
async function until(check) {
  for (let attempt = 0; attempt < 120; attempt++) {
    const value = await check();
    if (value) return value;
    await pause(100);
  }
  throw Error('Isolated browser check timed out');
}

async function test_actions_remain_visible_with_long_proposal(send, width, height) {
  await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url: 'data:text/html;charset=utf-8;base64,' + Buffer.from(fixture).toString('base64') });
  const evaluate = async expression => {
    const result = await send('Runtime.evaluate', { expression, returnByValue: true });
    assert.equal(result.exceptionDetails, undefined);
    return result.result.value;
  };
  await until(() => evaluate(`!!document.querySelector('iframe')?.contentDocument?.getElementById('approve') && !document.querySelector('iframe').contentDocument.getElementById('approve').disabled`));
  assert.equal(await evaluate("document.querySelector('iframe').contentDocument.getElementById('approve').textContent"), 'Approve proposal');
  for (const changesOpen of [false, true]) {
    const metrics = await evaluate(`(() => {
      const doc=document.querySelector('iframe').contentDocument, win=doc.defaultView;
      doc.getElementById('changes-form').hidden=${!changesOpen};
      const proposal=doc.getElementById('proposal'), actions=doc.getElementById('review-actions');
      return {height:win.innerHeight, bodyHeight:doc.documentElement.scrollHeight,
        proposalHeight:proposal.clientHeight, proposalScroll:proposal.scrollHeight,
        actionsTop:actions.getBoundingClientRect().top, actionsBottom:actions.getBoundingClientRect().bottom,
        approveTop:doc.getElementById('approve').getBoundingClientRect().top,
        approveBottom:doc.getElementById('approve').getBoundingClientRect().bottom,
        text:proposal.textContent};
    })()`);
    assert.ok(metrics.proposalHeight > 0, JSON.stringify(metrics));
    assert.ok(metrics.proposalScroll > metrics.proposalHeight, 'Rules must scroll independently');
    assert.ok(metrics.actionsTop >= 0 && metrics.actionsBottom <= metrics.height + 1, JSON.stringify(metrics));
    assert.ok(metrics.approveTop >= 0 && metrics.approveBottom <= metrics.height, 'Approval button clipped');
    assert.ok(metrics.bodyHeight <= metrics.height + 1, 'Whole card must not scroll past its actions');
    assert.ok(metrics.text === proposal, 'The complete Unicode proposal must be preserved');
  }
  console.log(`test_actions_remain_visible_with_long_proposal: ${width}x${height} passed`);
}

(async () => {
  let socket;
  try {
    const port = await until(() => {
      try { return Number(fs.readFileSync(path.join(profile, 'DevToolsActivePort'), 'utf8').split(/\r?\n/)[0]); }
      catch { return 0; }
    });
    const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    socket = new WebSocket(targets.find(target => target.type === 'page').webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
    let id = 0;
    const pending = new Map();
    socket.onmessage = ({ data }) => {
      const response = JSON.parse(data), request = pending.get(response.id);
      if (!request) return;
      pending.delete(response.id);
      response.error ? request.reject(Error(response.error.message)) : request.resolve(response.result);
    };
    const send = (method, params = {}) => new Promise((resolve, reject) => {
      const requestId = ++id;
      pending.set(requestId, { resolve, reject });
      socket.send(JSON.stringify({ id: requestId, method, params }));
    });
    for (const [width, height] of [[720, 400], [360, 320], [1000, 700]]) {
      await test_actions_remain_visible_with_long_proposal(send, width, height);
    }
  } finally {
    socket?.close();
    browser.kill();
    if (browser.exitCode === null) await Promise.race([new Promise(resolve => browser.once('exit', resolve)), pause(3000)]);
    // Only remove the unique disposable profile created by this test.
    assert.equal(path.dirname(profile), os.tmpdir());
    assert.ok(path.basename(profile).startsWith('rallysmith-review-layout-'));
    fs.rmSync(profile, { recursive: true, force: true, maxRetries: 8, retryDelay: 150 });
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
