import { KINDS, availableTeams, columnLabel, hasEvidence, isBlocked, pretty, projectSummary, relative, teamNote } from '@/data/model';
import { projectLabel, taskLabel, teamLabel } from '@/data/names';
import { Link } from 'react-router';
import type { Project, Status } from '@/data/types';
import { LaneBar } from '@/features/board/LaneBar';
import { useName } from '@/hooks/useName';
import { useText } from '@/hooks/useText';
import { Badge } from '@/components/ui/badge';
import { ProjectContextMenu, type ProjectActions } from '@/components/ProjectContextMenu';
import { prepareLink, routePath } from '@/app/routes';

interface Props {
  projects: Project[];
  live: boolean;
  healthy: boolean;
  onOpen: (project: string | null, scope?: string | null) => void;
  onTask: (project: string, task: { team_id: string; task_id: string }) => void;
  hasArchives: boolean;
  onArchive?: (project: Project) => void;
  projectActions?: (project: Project) => ProjectActions;
  administrationPending: boolean;
}

/** The portfolio: what waits on the owner first, then one card per project. */
export function Overview({ projects, live, healthy, onOpen, onTask, hasArchives, onArchive, projectActions, administrationPending }: Props) {
  const name = useName();
  const text = useText();
  const attention = projects.flatMap(p => availableTeams(p).flatMap(t => t.view.tasks
    .filter(task => isBlocked(task) || (task.status === 'in_review' && hasEvidence(task)))
    .map(task => ({ project: p, team: t, task: { ...task, team_id: task.team_id || t.team_id } }))));
  attention.sort((a, b) => Number(isBlocked(b.task)) - Number(isBlocked(a.task)));
  const teamCount = projects.reduce((n, p) => n + p.teams.length, 0);

  return (
    <div className="content">
      <div className="page">
        <header className="page-head">
          <h1>All projects</h1>
          <p>{projects.length} {projects.length === 1 ? 'project' : 'projects'} · {teamCount} {teamCount === 1 ? 'team' : 'teams'}
            {attention.length ? ` · ${attention.length} waiting on you` : ''}</p>
        </header>

        {attention.length > 0 && (
          <section aria-labelledby="needs-you" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <h2 className="section-title" id="needs-you">Waiting on you</h2>
            <div className="grid">
              {attention.slice(0, 12).map(({ project, team, task }) => {
                const blocked = isBlocked(task);
                return (
                  <button key={`${project.project_id}/${task.team_id}/${task.task_id}`} type="button" className="attention"
                    data-tone={blocked ? 'bad' : undefined} onClick={() => onTask(project.project_id, task)}>
                    <span className="lane-dot" style={{ background: blocked ? 'var(--bad)' : 'var(--s-in_review)' }} />
                    <span className="what">
                      {blocked ? `Blocked · ${columnLabel(task.status)} lane` :'In review · evidence reported, no verdict recorded'}
                      <span style={{ display: 'block', fontSize: 12.5, color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{taskLabel(task)}</span>
                    </span>
                    <span className="where">{projectLabel(project)} / {teamLabel(team)}</span>
                  </button>
                );
              })}
            </div>
          </section>
        )}

        <section aria-label="Projects" className="grid">
          {projects.map(project => {
            const summary = projectSummary(project, live, healthy);
            const teams = availableTeams(project);
            const latest = teams.flatMap(t => t.view.activity).sort((a, b) => String(b.at ?? '').localeCompare(String(a.at ?? '')))[0];
            const stats: [string, number | string, boolean?][] = summary.fresh === 'none'
              ? [['Todo', '–'], ['In progress', '–'], ['In review', '–'], ['Blocked', '–']]
              : [['Todo', summary.counts.todo], ['In progress', summary.counts.in_progress], ['In review', summary.counts.in_review], ['Blocked', summary.blocked, summary.blocked > 0]];
            return (
              <article key={project.project_id} className="project-card">
                <ProjectContextMenu label={projectLabel(project)} actions={projectActions?.(project)}>
                  <Link to={routePath({ project: project.project_id, scope: null, tab: 'board' })} className="project-card-link" onClick={e => prepareLink(e, () => onOpen(project.project_id))}>
                    <span className="title">
                      <span className="dot" data-fresh={summary.fresh} data-tone={summary.blocked ? 'bad' : undefined} />
                      <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>{projectLabel(project)}</span>
                      <span style={{ fontSize: 12, fontWeight: 500, color: summary.blocked ? 'var(--bad-text)' : 'var(--faint)' }}>
                        {summary.fresh === 'none' ? 'No runtime view' : summary.blocked ? `${summary.blocked} blocked` : `${summary.total} tasks`}
                      </span>
                    </span>
                    <LaneBar counts={summary.counts as Record<Status, number>} />
                    <span className="stats">
                      {stats.map(([label, n, bad]) => <span key={label} className={bad ? 'bad' : undefined}><b>{n}</b><span>{label}</span></span>)}
                    </span>
                    <span className="tags">
                      {project.teams.map(t => <Badge variant="secondary" key={t.team_id} className="tag block h-auto w-auto border-0 overflow-visible whitespace-normal font-normal leading-[1.45]">{teamLabel(t)} · {teamNote(t)}</Badge>)}
                    </span>
                    <span className="last">
                      {latest ? `${latest.actor ? name(latest.actor) : 'Team update'} · ${KINDS[latest.kind] ?? text(pretty(latest.kind))}${latest.task_id ? ' · ' + text(latest.task_id, 'Task unavailable') : ''}${latest.at ? ' · ' + relative(latest.at) : ''}`
                        : summary.fresh === 'none' ? 'Team views unavailable' : 'No activity recorded'}
                    </span>
                  </Link>
                </ProjectContextMenu>
                {onArchive && <button type="button" className="btn project-card-archive" disabled={administrationPending}
                  aria-label={`Archive ${projectLabel(project)}`} onClick={() => onArchive(project)}>Archive</button>}
              </article>
            );
          })}
          {!projects.length && <p className="empty">{hasArchives ? 'No active projects.' : live ? 'No local projects yet. This view refreshes while the app runs.' : 'No local projects were found when this workspace was exported.'}</p>}
        </section>
      </div>
    </div>
  );
}
