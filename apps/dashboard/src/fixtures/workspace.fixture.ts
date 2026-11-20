// Synthetic workspace for `pnpm dev` and tests. Not shipped: main.tsx only loads it in dev.
import type { RuntimeView, Status, Task, Workspace } from '../data/types';

const ago = (minutes: number) => new Date(Date.now() - minutes * 60000).toISOString();
const members: Record<string, string> = {"manager": "bb0cb4a8-af1a-43da-84a7-f4a096fea807", "architect": "19221a2a-c24d-439c-9311-153c2460bb8f", "designer": "85799700-99f3-412d-b76d-18f9d41c87d5", "developer": "3ccdce0f-2739-4b0a-a24c-d992b15813c0", "reviewer": "a36f278f-4d97-4686-842b-c30213137207", "tester": "498362e5-cadc-458c-b5ae-2be7907d9a10", "rallysmith-owner": "c7bd9f98-536d-4dd7-b35c-38e4cd944739"};
const roles = ['architect', 'designer', 'developer', 'reviewer', 'tester'];

export const messageBodies: ReadonlyMap<string, string> = new Map([
  ['bb11b743-1321-4d84-84a6-f875a80c835c',
    'Please check the mailbox wake retry budget.\n\nCover the successful retry and the case where the budget is exhausted. Send the results when both are tested.'],
  ['3b082fe0-9e95-4863-96b4-e932774a7d21',
    `The owner reassignment change is ready for review.

Candidate: cand-14
Task: Owner reassignment writes an owner notice

The change records the new owner on the task and sends them a separate message. The activity entry should identify who made the reassignment, record both owners, and show the same revision as the task. Please use the sample project so the review starts with a known roster and task history.

Review checklist

1. Open the task and note the current owner, lane, and revision.
2. Choose a different owner from the same team and save the change.
3. Confirm the task card and the details panel show the new owner.
4. Check that the task stays in the same lane.
5. Confirm the activity entry names the previous owner and the new owner.
6. Open Messages and find the notice addressed to the new owner.
7. Expand the notice and compare its revision with the task revision.
8. Confirm the body keeps its original paragraphs and indentation.
9. Refresh the dashboard and inspect the same task and notice again.
10. Try the same scenario with the new owner's mailbox grant revoked. Record what the dashboard reports for that notice.

Expected delivery record

    Stored         The notice is present in the local mailbox.
    Received       The recipient has recorded receipt.
    Acknowledged   The recipient has recorded acknowledgment.

Opening the notice in the dashboard should leave these timestamps as recorded. If a timestamp changes, note the operation you performed immediately before the change and whether you had a second app window open.

Please also check a stale task edit. Open the same task in two windows, save a change in the first, and then try to save the earlier revision from the second. The second window should report the revision conflict and show the current owner when you reload. Record the visible message and whether either window listed a duplicate notice.

The review evidence can be saved under this deliberately long sample filename:

cand-14-owner-reassignment-delivery-and-revision-verification-synthetic-mailbox-dashboard-review-evidence-viewport-resize-and-scroll-regression-check.txt

When you report the results, include the candidate ID, the starting and ending revisions, and the delivery states you observed. For any failure, include the smallest set of steps that reproduced it, the expected result, and the actual result. A short excerpt from the notice is enough to show whether spacing or punctuation changed.

End of review request.`],
  ['67141bd4-eefd-48f4-83be-f88caefe72da',
    'The dashboard layout is ready for a resize check.\n\nPlease try a narrow window and scroll one lane at a time.'],
]);

function task(team: string, id: string, status: Status, title: string, owner: string, minutes: number, extra: Partial<Task> = {}): Task {
  return {
    task_id: id, team_id: team, revision: 3, status, title, owner: members[owner], reported_by: members.manager,
    goal: `Deliver: ${title.toLowerCase()}.`, scope: 'Changes limited to the files named in the task.',
    acceptance_criteria: ['Behaviour is covered by a test', 'Docs mention the change'],
    blocker: null, candidate: null, evidence: [], updated_at: ago(minutes), ...extra,
  };
}

function view(project: string, team: string, tasks: Task[], ready: boolean): RuntimeView {
  return {
    contract_version: '0.8', project_id: project, team_id: team, viewer: members.manager, read_only: true,
    freshness: { generated_at: ago(0) },
    team_status: { ready_for_assignment: ready, members: roles.map(r => ({ participant_id: members[r], state: ready || r !== 'tester' ? 'ready' : 'awaiting_rules', rules_state: 'adopted' })) },
    roster: roles.map(r => ({ participant_id: members[r], display_name: r[0].toUpperCase() + r.slice(1), provider: r === 'developer' ? 'codex' : 'claude', role: r, required: r !== 'designer', chat_state: 'created', host_chat_id: `chat-${r}`, binding_generation: 1 })),
    tasks,
    messages: [
      { message_id: 'bb11b743-1321-4d84-84a6-f875a80c835c', sender: 'bb0cb4a8-af1a-43da-84a7-f4a096fea807', recipient: '3ccdce0f-2739-4b0a-a24c-d992b15813c0', kind: 'assignment', state: 'acknowledged', stored_at: ago(300), receipt_at: ago(290), acknowledged_at: ago(288) },
      { message_id: '3b082fe0-9e95-4863-96b4-e932774a7d21', sender: '3ccdce0f-2739-4b0a-a24c-d992b15813c0', recipient: 'a36f278f-4d97-4686-842b-c30213137207', kind: 'review_request', state: 'received', stored_at: ago(25), receipt_at: ago(20) },
      { message_id: '67141bd4-eefd-48f4-83be-f88caefe72da', sender: 'c7bd9f98-536d-4dd7-b35c-38e4cd944739', recipient: '498362e5-cadc-458c-b5ae-2be7907d9a10', kind: 'owner_notice', state: 'stored', stored_at: ago(3) },
    ],
    artifacts: [{ artifact_id: 'd48aadc5-6391-4fb6-8d2c-5b92fa00562d', candidate: 'cand-14', producer: '3ccdce0f-2739-4b0a-a24c-d992b15813c0', recipient: 'a36f278f-4d97-4686-842b-c30213137207', content_sha256: '9f2c1e0b7d4a…' }],
    activity: tasks.map(t => ({ kind: 'task_report', state: t.status, actor: t.owner, id: crypto.randomUUID(), task_id: t.task_id, at: t.updated_at, source: 'authenticated_task_report', revision: t.revision })),
    limits: {}, limitations: [],
  };
}

const t1 = 'b1a4e99e-2e16-42b1-b743-e7e790f80a5c';
const team1 = view('124f02fc-40fc-4ecd-a1d5-63a9e7f728a2', t1, [
  task(t1, '74426d7c-81ab-46a1-811f-3b546c3b27f8', 'backlog', 'Export the board as a Markdown summary', 'architect', 4300),
  task(t1, 'fc7dcccf-4ef4-4beb-81ed-6db9ac5552d6', 'backlog', 'Per-team colour in the sidebar', 'designer', 5000),
  task(t1, '2f123f70-9bb0-4d56-a84c-3688809ffbcb', 'todo', 'Retry budget for mailbox wake', 'developer', 60),
  task(t1, 'd949df23-4d7a-4aa4-9e30-05ff81591bd0', 'todo', 'Explain invitation codes in the join guide', 'architect', 180),
  task(t1, '819992aa-65b1-48a4-a0bb-dab0ee312059', 'todo', 'Keyboard shortcuts for lane moves', 'designer', 300),
  task(t1, '7f543c36-d01a-469f-a45e-05e47cc0a3f3', 'in_progress', 'Project and team tree in the sidebar', 'developer', 2),
  task(t1, '2aacf1b4-f450-4792-a1fd-23b5f1fdebda', 'in_progress', 'Copy for revision-conflict toasts', 'designer', 40),
  task(t1, '759ac54c-9436-4def-a438-317a18e976bb', 'in_progress', 'Codex wake after Windows sleep', 'tester', 2900, { blocker: 'Waiting on a host capability test for sleep and resume.' }),
  task(t1, '3dee026d-dcd1-4490-a723-7b0d5a428857', 'in_review', 'Owner reassignment writes an owner notice', 'developer', 1,
    { candidate: 'cand-14', evidence: [{ kind: 'artifact', id: 'd48aadc5-6391-4fb6-8d2c-5b92fa00562d', candidate: 'cand-14', content_sha256: '9f2c1e0b7d4a…' }, { kind: 'message', id: '3b082fe0-9e95-4863-96b4-e932774a7d21' }] }),
  task(t1, '66ed85d2-5d33-4fa2-8dfd-239493db638e', 'in_review', 'Notice when a snapshot is truncated', 'developer', 25, { candidate: 'cand-15' }),
  task(t1, '29ecd104-647d-4a23-9802-12b5a0761020', 'done', 'Forge glow icon in the plugin package', 'designer', 1500, { candidate: 'cand-9', evidence: [{ kind: 'artifact', id: '673e397f-bedc-40eb-a07b-32bd8837cb8a', candidate: 'cand-9' }] }),
  task(t1, '9d11556f-adda-4fa9-a591-4b08dfbe5f44', 'done', 'Idle shutdown for the local app', 'developer', 2900),
  task(t1, '5e66be0d-8eff-4708-b344-f93aaab1e23f', 'deferred', 'macOS service install', 'architect', 20000, { blocker: 'Out of scope until Windows ships.' }),
], true);
const team2 = view('124f02fc-40fc-4ecd-a1d5-63a9e7f728a2', 'f950b7db-9a93-46ed-9880-c1bc83b9dbd8', [
  task('f950b7db-9a93-46ed-9880-c1bc83b9dbd8', 'eae57136-667d-40f3-b62b-7c8159c2aadb', 'todo', 'Draft onboarding checklist', 'architect', 600),
  task('f950b7db-9a93-46ed-9880-c1bc83b9dbd8', '6bf4c2b4-d186-418f-a28c-b77dfa3a67dc', 'in_progress', 'Rules adoption report', 'reviewer', 90),
], false);
const core = view('c1fa77bd-6094-49c7-8e50-45f4539147b2', '7b4277f1-6e98-4f95-b1e9-1a78436503a6', [
  task('7b4277f1-6e98-4f95-b1e9-1a78436503a6', 'ee73c95c-53f1-453f-86d3-02560224376a', 'in_review', 'Contract v0.9 draft', 'architect', 12, { candidate: 'c31', evidence: [{ kind: 'artifact', id: '3d617a07-879d-4af0-8085-30a8335cd855', candidate: 'c31' }] }),
  task('7b4277f1-6e98-4f95-b1e9-1a78436503a6', '5da9cd30-352f-4779-ab9c-ad552d1a047b', 'in_progress', 'Mailbox data_version watcher', 'developer', 30),
  task('7b4277f1-6e98-4f95-b1e9-1a78436503a6', '4a3b86c5-6b89-4a45-b82c-a347fd231075', 'done', 'Backup restore across versions', 'tester', 3000),
], true);

function ownerMessages(...views: RuntimeView[]) {
  const messages = new Map<string, NonNullable<RuntimeView['messages']>[number]>();
  for (const v of views) for (const m of v.messages ?? []) {
    const teams = messages.get(m.message_id)?.team_ids ?? [];
    messages.set(m.message_id, { ...m, team_ids: [...teams, v.team_id] });
  }
  return [...messages.values()];
}

export const fixture: Workspace & { contract_version: '0.8' } = {
  contract_version: '0.8', kind: 'workspace', read_only: true, generated_at: ago(0), limits: { projects_truncated: false }, limitations: [],
  projects: [
    { project_id: '124f02fc-40fc-4ecd-a1d5-63a9e7f728a2', project_name: 'chats-test', state: 'available', messages: ownerMessages(team1, team2), teams: [{ team_id: 'b1a4e99e-2e16-42b1-b743-e7e790f80a5c', team_name: 'team1', state: 'available', view: team1 }, { team_id: 'f950b7db-9a93-46ed-9880-c1bc83b9dbd8', team_name: 'team2', state: 'available', view: team2 }] },
    { project_id: 'c1fa77bd-6094-49c7-8e50-45f4539147b2', project_name: 'Rallysmith core', state: 'available', messages: ownerMessages(core), teams: [{ team_id: '7b4277f1-6e98-4f95-b1e9-1a78436503a6', team_name: 'Core', state: 'available', view: core }] },
    { project_id: '7fa6d260-de98-4a35-b105-1872482e4011', project_name: 'desktop-team', state: 'available', messages: [], teams: [{ team_id: 'b1a4e99e-2e16-42b1-b743-e7e790f80a5c', team_name: 'team1', state: 'unavailable', code: 'unauthorized' }] },
  ],
};
