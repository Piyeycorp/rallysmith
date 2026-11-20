import type { Project, Task, TeamEntry } from './types';

const IDENTIFIER = /\b(?:[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}|(?:project|message|artifact|p|t)-[0-9a-f]{8,}|[0-9a-f]{32,})\b/gi;

/** Internal references stay in data and requests, never in presentation fallbacks. */
export function displayText(value: string | null | undefined, fallback = 'Not recorded', labels?: Map<string, string>): string {
  const text = value?.trim();
  if (!text) return fallback;
  if (labels?.has(text)) return labels.get(text)!;
  const matches = [...text.matchAll(IDENTIFIER)];
  if (matches.length === 1 && matches[0][0] === text) return fallback;
  return text.replace(IDENTIFIER, id => labels?.get(id) ?? 'reference');
}

export const projectLabel = (project: Project) => displayText(project.project_name, 'Unnamed project');
export const teamLabel = (team: TeamEntry) => displayText(team.team_name, 'Unnamed team');
export const taskLabel = (task: Pick<Task, 'title'>) => displayText(task.title, 'Untitled task');

export function workspaceLabels(projects: Project[]): Map<string, string> {
  const labels = new Map<string, string>([['c7bd9f98-536d-4dd7-b35c-38e4cd944739', 'You']]);
  const participants = new Set<string>();
  for (const project of projects) {
    labels.set(project.project_id, projectLabel(project));
    for (const [id, name] of Object.entries(project.member_names ?? {})) {
      if (!participants.has(id)) labels.set(id, displayText(name, 'Unnamed member'));
    }
    for (const team of project.teams) {
      labels.set(team.team_id, teamLabel(team));
      if (team.state !== 'available') continue;
      for (const member of team.view?.roster ?? []) if (!participants.has(member.participant_id)) {
        labels.set(member.participant_id, displayText(member.display_name, 'Unnamed member'));
        participants.add(member.participant_id);
      }
      for (const task of team.view?.tasks ?? []) labels.set(task.task_id, taskLabel(task));
      for (const message of team.view?.messages ?? []) labels.set(message.message_id, 'Message');
      for (const artifact of team.view?.artifacts ?? []) labels.set(artifact.artifact_id, 'Evidence artifact');
    }
  }
  return labels;
}
