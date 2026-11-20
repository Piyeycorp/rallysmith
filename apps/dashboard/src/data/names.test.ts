import { fixture } from '../fixtures/workspace.fixture';
import { displayText, projectLabel, taskLabel, teamLabel, workspaceLabels } from './names';

test('display text resolves known identifiers and hides unknown references', () => {
  const project = fixture.projects[0];
  const labels = workspaceLabels(fixture.projects);
  expect(displayText(`Project ${project.project_id}`, 'Unavailable', labels)).toBe(`Project ${projectLabel(project)}`);
  expect(displayText('00000000-0000-4000-8000-000000000000', 'Unavailable')).toBe('Unavailable');
  expect(displayText('See 00000000-0000-4000-8000-000000000000')).toBe('See reference');
  expect(displayText('  ', 'Unavailable')).toBe('Unavailable');
});

test('workspace labels include project, team, member, and task names', () => {
  const project = fixture.projects[0];
  const team = project.teams[0];
  const member = team.view!.roster[0];
  const task = team.view!.tasks[0];
  const labels = workspaceLabels(fixture.projects);
  expect(labels.get(project.project_id)).toBe(projectLabel(project));
  expect(labels.get(team.team_id)).toBe(teamLabel(team));
  expect(labels.get(member.participant_id)).toBe(member.display_name);
  expect(labels.get(task.task_id)).toBe(taskLabel(task));
});
