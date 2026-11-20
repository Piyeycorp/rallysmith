// Pure functions over the snapshot: validation, merging a scope's teams and the labels the
// board shows. Ported from the previous vanilla renderer; keep its honesty rules.
import type {
  ActivityEvent, Artifact, AvailableTeam, BoardTask, Member, MemberStatus, Message, Project,
  RuntimeView, Session, Status, Task, TeamEntry, Workspace,
} from './types';
import { teamLabel } from './names';

export interface Column {
  id: Status;
  label: string;
}

export const COLUMNS: Column[] = [
  { id: 'backlog', label: 'Backlog' },
  { id: 'todo', label: 'Todo' },
  { id: 'in_progress', label: 'In progress' },
  { id: 'in_review', label: 'In review' },
  { id: 'done', label: 'Done' },
  { id: 'deferred', label: 'Deferred' },
];
export const columnLabel = (id: string) => COLUMNS.find(c => c.id === id)?.label ?? pretty(id);

export const pretty = (value: unknown) => String(value ?? 'Not observed').replaceAll('_', ' ');

export const parseDate = (value?: string | null) => {
  if (!value) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date;
};
export const formatTime = (value?: string | null) => {
  if (!value) return 'Event time unavailable';
  const date = parseDate(value);
  return date ? date.toLocaleString() : 'Invalid recorded time';
};
/** "just now", "4 min ago", "3 h ago", "2 d ago" */
export const relative = (value?: string | null, now = Date.now()) => {
  const date = parseDate(value);
  if (!date) return '';
  const minutes = Math.max(0, Math.floor((now - date.getTime()) / 60000));
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)} h ago`;
  return `${Math.floor(minutes / 1440)} d ago`;
};
export const ageText = (minutes: number) =>
  minutes < 1 ? 'just now' : minutes < 60 ? `${minutes} min old`
    : minutes < 1440 ? `${Math.floor(minutes / 60)} h old`
      : `${Math.floor(minutes / 1440)} ${Math.floor(minutes / 1440) === 1 ? 'day' : 'days'} old`;
export const minutesSince = (stamp: number) => Math.max(0, Math.floor((Date.now() - stamp) / 60000));

export const KINDS: Record<string, string> = {
  owner_action: 'Owner action', task_report: 'Task report', assignment_question: 'Assignment question',
  chat_observation: 'Chat observation', rules_adoption: 'Rules adoption', onboarding_observation: 'Onboarding observation',
  review_message: 'Review message stored', message_stored: 'Message stored', message_receipt: 'Message receipt',
  message_ack: 'Message acknowledgment',
};
export const KIND_GROUPS: Record<string, 'tasks' | 'messages' | 'team'> = {
  owner_action: 'tasks', task_report: 'tasks', assignment_question: 'tasks', review_message: 'messages',
  message_stored: 'messages', message_receipt: 'messages', message_ack: 'messages', chat_observation: 'team',
  rules_adoption: 'team', onboarding_observation: 'team',
};

export const ERRORS: Record<string, string> = {
  revision_conflict: 'This task changed since it was loaded. The latest version is now shown; try again.',
  completion_evidence_required: 'Done needs a reported artifact for the task candidate. The owner cannot supply evidence.',
  blocker_required: 'Deferred needs a reason in the blocker field.',
  review_candidate_required: 'In review needs a named candidate reported by the task owner.',
  invalid_task_owner: 'That member is not active in this team.',
  no_change: 'Nothing changed.',
  team_not_found: 'This team is no longer available.',
  project_not_found: 'This project is no longer available.',
  archived_scope: 'Restore this project or team before making changes.',
  member_not_found: 'This member is no longer in the selected team.',
  manager_removal_not_supported: 'Managers cannot be removed from the dashboard.',
  roster_revision_conflict: 'The roster could not be updated.',
  owner_sender_conflict: 'A participant uses the reserved owner ID, so no notice can be stored.',
  invalid_request: 'The change was rejected as invalid.',
  task_not_found: 'This task no longer exists.',
  session_expired: 'This dashboard session has ended. Reopen Rallysmith.',
  network: 'The local app did not respond. Is it still running?',
};

/** Identifies a task across the teams merged into one board. */
export const taskKey = (t: { team_id: string; task_id: string }) => `${t.team_id}/${t.task_id}`;

export const isBlocked =(task: Task) => Boolean(task.blocker) && task.status !== 'done' && task.status !== 'deferred';
export const hasEvidence = (task: Task) =>
  Boolean(task.candidate) && (task.evidence ?? []).some(e => e.kind === 'artifact' && e.candidate === task.candidate);

const validView = (v: unknown): v is RuntimeView => {
  const view = v as RuntimeView | null;
  return Boolean(view) && view!.contract_version === '0.8' && view!.read_only === true && Array.isArray(view!.tasks)
    && Array.isArray(view!.roster) && Array.isArray(view!.activity) && Boolean(view!.freshness);
};

/** Accepts a v0.8 workspace or a single-team runtime view; anything else throws. */
export function normalize(data: unknown, session: Session | null): Workspace {
  const raw = data as Workspace & RuntimeView;
  if (raw?.kind === 'workspace') {
    const readOnlyOk = raw.read_only === true || (Boolean(session) && raw.mode === 'served' && raw.read_only === false);
    if ((raw as { contract_version?: string }).contract_version !== '0.8' || !readOnlyOk || !Array.isArray(raw.projects)) {
      throw new Error('invalid workspace');
    }
    for (const project of raw.projects) {
      if (!Array.isArray(project.teams) || !Array.isArray(project.messages)) throw new Error('invalid project');
      for (const team of project.teams) if (team.state === 'available' && !validView(team.view)) throw new Error('invalid team view');
    }
    return raw;
  }
  if (!validView(raw)) throw new Error('invalid snapshot');
  return {
    kind: 'workspace', single: true, viewer: raw.viewer,
    projects: [{
      project_id: raw.project_id, project_name: raw.project_name, state: 'available',
      messages: (raw.messages ?? []).map(m => ({ ...m, team_ids: [raw.team_id] })),
      teams: [{ team_id: raw.team_id, team_name: raw.team_name, state: 'available', view: raw }],
    }],
    limits: {}, limitations: raw.limitations ?? [],
  };
}

export const availableTeams = (project: Project, scope?: string | null): AvailableTeam[] =>
  project.teams.filter((t): t is AvailableTeam => t.state === 'available' && Boolean(t.view) && (!scope || t.team_id === scope));

export const oldestSnapshot = (teams: AvailableTeam[]) => {
  const stamps = teams.map(t => Date.parse(t.view.freshness.generated_at ?? '')).filter(Number.isFinite);
  return stamps.length ? Math.min(...stamps) : NaN;
};

export function teamNote(team: TeamEntry) {
  if (team.state !== 'available' || !team.view) {
    return 'unavailable';
  }
  const status = team.view.team_status;
  if (!status) return 'limited view';
  if (status.ready_for_assignment) return 'ready';
  const members = status.members ?? [];
  return `${members.filter(m => m.state === 'ready').length} of ${members.length} ready`;
}

export interface RosterEntry {
  member: Member;
  team: string;
  teamId: string;
  status?: MemberStatus;
  removable: boolean;
}
export interface ScopeData {
  teams: AvailableTeam[];
  tasks: BoardTask[];
  roster: RosterEntry[];
  messages: Message[];
  events: (ActivityEvent & { team: string })[];
  artifacts: Artifact[];
  multiTeam: boolean;
}

export const eventKey = (e: ActivityEvent) => [e.kind, e.id, e.state, e.at, e.actor].join('|');

/** Merges the snapshots of every available team in scope, de-duplicating shared records. */
export function scopeData(project: Project, scope: string | null): ScopeData {
  const teams = availableTeams(project, scope);
  const tasks = teams.flatMap(t => t.view.tasks.map(task => ({ ...task, team_id: task.team_id || t.team_id, team_label: teamLabel(t) })));
  const roster = teams.flatMap(t => t.view.roster.map(member => ({
    member, team: teamLabel(t), teamId: t.team_id,
    removable: Boolean(t.view.viewer) && member.participant_id !== t.view.viewer,
    status: t.view.team_status?.members?.find(m => m.participant_id === member.participant_id),
  })));
  const messages = project.messages.filter(m => !scope || m.team_ids?.includes(scope));
  const seenEvents = new Set<string>();
  const events: (ActivityEvent & { team: string })[] = [];
  for (const t of teams) for (const e of t.view.activity) {
    const key = eventKey(e);
    if (!seenEvents.has(key)) { seenEvents.add(key); events.push({ ...e, team: teamLabel(t) }); }
  }
  events.sort((a, b) => String(b.at ?? '').localeCompare(String(a.at ?? '')));
  const seenArtifacts = new Set<string>();
  const artifacts: Artifact[] = [];
  for (const t of teams) for (const a of t.view.artifacts ?? []) if (!seenArtifacts.has(a.artifact_id)) { seenArtifacts.add(a.artifact_id); artifacts.push(a); }
  return { teams, tasks, roster, messages, events, artifacts, multiTeam: !scope && teams.length > 1 };
}

export interface Readiness { text: string; tone: 'ok' | 'bad' | 'limited' }
export function readiness(project: Project, scope: string | null): Readiness {
  const teams = availableTeams(project, scope);
  if (scope) {
    const team = project.teams.find(t => t.team_id === scope);
    if (!team || team.state !== 'available' || !team.view) return { text: 'Team view unavailable', tone: 'bad' };
    if (!team.view.team_status) return { text: 'Limited participant view', tone: 'limited' };
    const ready = team.view.team_status.ready_for_assignment === true;
    return { text: ready ? 'Ready for assignment' : 'Team not ready', tone: ready ? 'ok' : 'bad' };
  }
  const withStatus = teams.filter(t => t.view.team_status);
  const ready = withStatus.filter(t => t.view.team_status!.ready_for_assignment === true).length;
  if (!teams.length) return { text: 'No runtime view', tone: 'bad' };
  if (!withStatus.length) return { text: 'Limited participant view', tone: 'limited' };
  if (project.teams.length === 1) return { text: ready ? 'Ready for assignment' : 'Team not ready', tone: ready ? 'ok' : 'bad' };
  return { text: `${ready} of ${project.teams.length} teams ready`, tone: ready === project.teams.length ? 'ok' : 'bad' };
}

export interface ProjectSummary { fresh: 'fresh' | 'stale' | 'none'; blocked: number; meta: string; counts: Record<Status, number>; total: number }
export function projectSummary(project: Project, live: boolean, healthy: boolean): ProjectSummary {
  const teams = availableTeams(project);
  const tasks = teams.flatMap(t => t.view.tasks);
  const stamp = oldestSnapshot(teams);
  const fresh = !teams.length ? 'none' : live ? (healthy ? 'fresh' : 'stale') : Number.isFinite(stamp) && minutesSince(stamp) < 1 ? 'fresh' : 'stale';
  const count = project.teams.length === 1 ? '1 team' : `${project.teams.length} teams`;
  const age = live || !teams.length || !Number.isFinite(stamp) ? '' : ` · ${ageText(minutesSince(stamp))}`;
  const counts = Object.fromEntries(COLUMNS.map(c => [c.id, 0])) as Record<Status, number>;
  for (const t of tasks) if (t.status in counts) counts[t.status] += 1;
  return { fresh, blocked: tasks.filter(isBlocked).length, meta: count + age, counts, total: tasks.length };
}

const BOUND_NOTES: Record<string, string> = {
  tasks_truncated: 'only part of the task list fits',
  activity_truncated: 'activity is limited to 100 entries',
  message_scan_limit_reached: 'at most 100 messages are shown',
  artifact_scan_limit_reached: 'at most 100 artifacts are shown',
};
/** Notices shown only when the snapshot was cut off. */
export function boundNotices(workspace: Workspace, project: Project, teams: AvailableTeam[], includeActivity = true) {
  const lines: string[] = [];
  if (workspace.limits?.projects_truncated) lines.push('Only the first 32 projects are included.');
  if (project.teams_truncated) lines.push('Only the first 32 teams of this project are included.');
  for (const t of teams) for (const [key, value] of Object.entries(t.view.limits ?? {})) {
    if (key === 'activity_truncated' && !includeActivity) continue;
    if (key === 'message_scan_limit_reached' && !workspace.single) continue;
    if (value === true) lines.push(`${teamLabel(t)}: ${BOUND_NOTES[key] ?? pretty(key)}.`);
  }
  return lines;
}

const HUES = 6;
export const hue = (id: string) => { let h = 0; for (const c of String(id)) h = (h * 31 + c.codePointAt(0)!) >>> 0; return h % HUES; };
export const initials = (id: string) => {
  const parts = String(id || '?').split(/[-_.\s]+/).filter(Boolean);
  return ((parts[0]?.[0] ?? '?') + (parts[1]?.[0] ?? parts[0]?.[1] ?? '')).toUpperCase();
};
