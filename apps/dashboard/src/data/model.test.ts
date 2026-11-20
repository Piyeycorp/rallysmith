import { availableTeams, boundNotices, hasEvidence, isBlocked, normalize, projectSummary, readiness, scopeData } from './model';
import { fixture } from '../fixtures/workspace.fixture';
import type { Task } from './types';

const t = (extra: Partial<Task>): Task => ({ task_id: 'x', team_id: 't', revision: 1, status: 'todo', title: '', goal: '', scope: '', owner: 'o', reported_by: 'm', ...extra });

test('normalize accepts a workspace and a single-team view, rejects anything else', () => {
  expect(normalize(fixture, null).projects).toHaveLength(3);
  const single = normalize(fixture.projects[0].teams[0].view, null);
  expect(single.single).toBe(true);
  expect(single.projects[0].teams[0].team_id).toBe('b1a4e99e-2e16-42b1-b743-e7e790f80a5c');
  expect(() => normalize({ kind: 'workspace', contract_version: '0.7', read_only: true, projects: [] }, null)).toThrow();
  expect(() => normalize({ ...fixture, read_only: false }, null)).toThrow();
  expect(() => normalize({ hello: 'world' }, null)).toThrow();
  // A served workspace may be writable only inside a session.
  expect(normalize({ ...fixture, read_only: false, mode: 'served' }, { mode: 'served', csrf: 'x' }).projects).toHaveLength(3);
});

test('blocked and evidence rules match the contract', () => {
  expect(isBlocked(t({ blocker: 'wait' }))).toBe(true);
  expect(isBlocked(t({ blocker: 'wait', status: 'deferred' }))).toBe(false);
  expect(isBlocked(t({ blocker: 'wait', status: 'done' }))).toBe(false);
  expect(hasEvidence(t({ candidate: 'c', evidence: [{ kind: 'artifact', id: 'a', candidate: 'c' }] }))).toBe(true);
  expect(hasEvidence(t({ candidate: 'c', evidence: [{ kind: 'message', id: 'm' }] }))).toBe(false);
  expect(hasEvidence(t({ candidate: 'c', evidence: [{ kind: 'artifact', id: 'a', candidate: 'other' }] }))).toBe(false);
});

test('a project scope merges its teams; a team scope shows one team', () => {
  const project = fixture.projects[0];
  const all = scopeData(project, null);
  expect(all.multiTeam).toBe(true);
  expect(all.tasks).toHaveLength(15);
  expect(new Set(all.messages.map(m => m.message_id)).size).toBe(all.messages.length);
  const one = scopeData(project, 'f950b7db-9a93-46ed-9880-c1bc83b9dbd8');
  expect(one.multiTeam).toBe(false);
  expect(one.tasks.map(x => x.task_id)).toEqual(['eae57136-667d-40f3-b62b-7c8159c2aadb', '6bf4c2b4-d186-418f-a28c-b77dfa3a67dc']);
  expect(readiness(project, null).text).toBe('1 of 2 teams ready');
  expect(readiness(project, 'b1a4e99e-2e16-42b1-b743-e7e790f80a5c').text).toBe('Ready for assignment');
  expect(readiness(fixture.projects[2], 'b1a4e99e-2e16-42b1-b743-e7e790f80a5c').text).toBe('Team view unavailable');
  expect(projectSummary(fixture.projects[2], false, true).fresh).toBe('none');
  expect(projectSummary(project, false, true).blocked).toBe(1);
});

test('owner messages include every pair once and team filters include cross-team routes', () => {
  const project = structuredClone(fixture.projects[0]);
  const [first, second] = project.teams;
  const privateMessage = { message_id: crypto.randomUUID(), sender: crypto.randomUUID(), recipient: crypto.randomUUID(), state: 'stored', team_ids: [first.team_id] };
  const exchange = { message_id: crypto.randomUUID(), sender: crypto.randomUUID(), recipient: crypto.randomUUID(), state: 'received', team_ids: [first.team_id, second.team_id] };
  project.messages = [privateMessage, exchange];
  expect(scopeData(project, null).messages.map(m => m.message_id)).toEqual([privateMessage.message_id, exchange.message_id]);
  expect(scopeData(project, first.team_id).messages).toEqual([privateMessage, exchange]);
  expect(scopeData(project, second.team_id).messages).toEqual([exchange]);
  first.state = 'unavailable';
  delete first.view;
  expect(scopeData(project, null).messages).toEqual([privateMessage, exchange]);
});

test('agent message scan limits do not claim the complete owner history is truncated', () => {
  const workspace = structuredClone(fixture);
  const project = workspace.projects[0];
  project.teams[0].view!.limits = { message_scan_limit_reached: true };
  expect(boundNotices(workspace, project, availableTeams(project)).some(n => n.includes('100 messages'))).toBe(false);
  const single = normalize(project.teams[0].view!, null);
  expect(boundNotices(single, single.projects[0], availableTeams(single.projects[0])).some(n => n.includes('100 messages'))).toBe(true);
});
