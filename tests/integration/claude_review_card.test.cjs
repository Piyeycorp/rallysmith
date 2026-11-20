const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

const html = fs.readFileSync(path.join(__dirname, '../../apps/server/src/claude_review.html'), 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)[1];

async function exercise(reply, { decision = 'approve', teardown = false } = {}) {
  const timers = new Map();
  let timerId = 0;
  const elements = Object.fromEntries(['approve', 'revise', 'proposal', 'changes-form', 'changes', 'status', 'review-title'].map(id => [id, {
    disabled: true, hidden: false, value: '', textContent: '',
    addEventListener(name, handler) { this[name] = handler; }, focus() {}
  }]));
  const sent = [];
  let onMessage;
  const host = { postMessage(message) { sent.push(message); } };
  const window = { parent: host, addEventListener(name, handler) { if (name === 'message') onMessage = handler; } };
  const context = { window, document: { getElementById: id => elements[id], body: {}, documentElement: {} },
    navigator: { userActivation: { isActive: true } }, ResizeObserver: class { observe() {} },
    setTimeout: fn => { timers.set(++timerId, fn); return timerId; },
    clearTimeout: id => timers.delete(id), console };
  vm.runInNewContext(script, context);
  const deliver = data => onMessage({ source: host, data: { jsonrpc: '2.0', ...data } });
  const init = sent.shift();
  deliver({ id: init.id, result: { hostCapabilities: { message: { text: {} } } } });
  await Promise.resolve();
  deliver({ method: 'ui/notifications/tool-result', params: { _meta: { rallysmithReview: {
    title: 'Review', message: 'Exact proposal', review_id: 'e96fcd36-688b-421f-83d3-921d30b68c18', proof: 'a'.repeat(64)
  } } } });
  assert.equal(elements.approve.disabled, false);
  const promise = decision === 'approve' ? elements.approve.click({ isTrusted: true }) : (() => {
    elements.revise.click({ isTrusted: true });
    elements.changes.value = 'Change the team name.';
    return elements['changes-form'].submit({ isTrusted: true, preventDefault() {} });
  })();
  const request = sent.find(message => message.method === 'tools/call');
  assert.equal(request.params.name, 'record_rallysmith_decision');
  assert.equal(request.params.arguments.decision, decision);
  assert.equal(request.params.arguments.review_id, 'e96fcd36-688b-421f-83d3-921d30b68c18');
  if (teardown) deliver({ method: 'ui/resource-teardown', id: 1000 });
  if (reply === 'timeout') timers.get(Math.max(...timers.keys()))();
  else deliver({ id: request.id, ...reply });
  await Promise.resolve();
  assert.equal(sent.some(message => message.method === 'ui/message'), false, 'The card must leave the composer alone');
  await promise;
  return { status: elements.status.textContent, approveDisabled: elements.approve.disabled };
}

async function test_rejected_decision_keeps_controls_available() {
  for (const result of [{ isError: true, content: [{ text: 'This review is no longer available.' }] }, {}]) {
    const rejected = await exercise({ result });
    assert.match(rejected.status, /did not record.*expired/);
    assert.equal(rejected.approveDisabled, false);
  }
}

(async () => {
  const approval = { result: { content: [{ text: 'Approval recorded.' }] } };
  const accepted = await exercise(approval);
  assert.equal(accepted.status, 'Approval recorded.');
  assert.equal(accepted.approveDisabled, true);
  const changes = await exercise({ result: { content: [{ text: 'Changes requested.' }] } }, { decision: 'request_changes' });
  assert.equal(changes.status, 'Changes requested.');
  const closed = await exercise(approval, { teardown: true });
  assert.equal(closed.approveDisabled, true);
  assert.doesNotMatch(closed.status, /Approval recorded/);
  const rejected = await exercise({ error: { code: -32603, message: 'private details' } });
  assert.match(rejected.status, /rejected.*-32603/);
  assert.doesNotMatch(rejected.status, /private details/);
  assert.equal(rejected.approveDisabled, false);
  const timeout = await exercise('timeout');
  assert.match(timeout.status, /did not respond/);
  assert.equal(timeout.approveDisabled, false);
  await test_rejected_decision_keeps_controls_available();
  console.log('Claude review card host submission and rejection handling passed');
})().catch(error => { console.error(error); process.exitCode = 1; });
