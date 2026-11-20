import { Archive, ChevronRight } from 'lucide-react';
import { Collapsible } from 'radix-ui';
import { availableTeams, hasEvidence, isBlocked, projectSummary, teamNote } from '../data/model';
import { projectLabel, teamLabel } from '../data/names';
import { Link } from 'react-router';
import type { Project } from '../data/types';
import { archivedPath, prepareLink, routePath, type Nav, type Tab } from '../app/routes';
import { Icon } from './Icon';
import { Mark } from './Mark';
import { Button } from './ui/button';
import { ProjectContextMenu, type ProjectActions } from './ProjectContextMenu';

interface Props {
  projects: Project[];
  nav: Nav;
  tab: Tab;
  live: boolean;
  healthy: boolean;
  status: { text: string; alert: boolean };
  theme: 'dark' | 'light';
  collapsed: boolean;
  canStop: boolean;
  archiveCount: number;
  archiveOpen: boolean;
  projectActions?: (project: Project) => ProjectActions;
  onOpen: (project: string | null, scope?: string | null) => void;
  onPalette: () => void;
  onTheme: () => void;
  onCollapse: () => void;
  onStop: () => void;
}

/** Items that wait on the owner: blocked tasks, and reviews whose candidate has reported evidence. */
export const attentionCount = (projects: Project[]) => projects.flatMap(p => availableTeams(p).flatMap(t => t.view.tasks))
  .filter(t => isBlocked(t) || (t.status === 'in_review' && hasEvidence(t))).length;

export function Sidebar(props: Props) {
  const { projects, nav, tab, live, healthy, status, theme, collapsed, canStop, archiveCount, archiveOpen } = props;
  const attention = attentionCount(projects);
  return (
    <nav className="sidebar" id="sidebar" aria-label="Projects">
      <div className="brand">
        <Mark />
        <span className="brand-name collapsible-text">Rallysmith</span>
        <Button variant="ghost" size="icon" type="button" className="icon-btn sidebar-collapse" onClick={props.onCollapse}
          aria-label={collapsed ? 'Expand sidebar' : 'Collapse sidebar'} title={collapsed ? 'Expand sidebar' : 'Collapse sidebar'} aria-expanded={!collapsed}>
          <Icon name="panel" size={18} className="size-[18px]" />
        </Button>
      </div>

      <button type="button" className="jump" onClick={props.onPalette} aria-label="Jump to a project, team or task" title="Jump to (Ctrl K)">
        <Icon name="search" size={15} />
        <span className="spacer collapsible-text">Jump to…</span>
        <kbd className="collapsible-text">Ctrl K</kbd>
      </button>

      <div className="nav-group">
        <Link to={routePath({ project: null, scope: null, tab })} className="nav-item" aria-current={nav.project === null && !archiveOpen ? 'page' : undefined} onClick={e => prepareLink(e, () => props.onOpen(null))}>
          <span className="inline-flex text-[color:var(--muted)]"><Icon name="grid" /></span>
          <span className="name">All projects</span>
          {attention > 0 && <span className="count-badge" title="Blocked tasks and reviews with reported evidence">{attention}</span>}
        </Link>
      </div>

      <div className="nav-group sidebar-project-list" role="group" aria-label="Project list">
        <div className="nav-label">Projects <span style={{ letterSpacing: 0 }}>· {projects.length}</span></div>
        {!projects.length && <p className="filter-note" style={{ padding: '0 10px' }}>{archiveCount ? 'No active projects.' : 'No local projects yet.'}</p>}
        {projects.map(project => {
          const summary = projectSummary(project, live, healthy);
          const selected = nav.project === project.project_id;
          return (
            <Collapsible.Root key={project.project_id} defaultOpen>
              <div className="nav-project-row">
                {project.teams.length > 0 && (
                  <Collapsible.Trigger asChild>
                    <Button type="button" variant="ghost" size="icon-xs" className="nav-team-toggle" aria-label={`Toggle teams in ${projectLabel(project)}`}>
                      <ChevronRight size={14} aria-hidden="true" />
                    </Button>
                  </Collapsible.Trigger>
                )}
                <ProjectContextMenu label={projectLabel(project)} actions={props.projectActions?.(project)}>
                  <Link to={routePath({ project: project.project_id, scope: null, tab })} className="nav-item nav-project" aria-current={selected && !nav.scope ? 'page' : undefined}
                    onClick={e => prepareLink(e, () => props.onOpen(project.project_id, null))} title={summary.meta}>
                    <span className="dot" data-fresh={summary.fresh} data-tone={summary.blocked ? 'bad' : undefined} />
                    <span className="name">{projectLabel(project)}</span>
                    {summary.fresh === 'none' ? <span className="meta">No view</span>
                      : summary.blocked ? <span className="meta" data-tone="bad">{summary.blocked} blocked</span>
                        : <span className="meta">{summary.total}</span>}
                  </Link>
                </ProjectContextMenu>
              </div>
              {project.teams.length > 0 && (
                <Collapsible.Content className="nav-teams" role="group" aria-label={`Teams in ${projectLabel(project)}`}>
                  {project.teams.map(team => (
                    <Link key={team.team_id} to={routePath({ project: project.project_id, scope: team.team_id, tab })} className="nav-item"
                      aria-current={selected && nav.scope === team.team_id ? 'page' : undefined}
                      onClick={e => prepareLink(e, () => props.onOpen(project.project_id, team.team_id))}>
                      <span className="name">{teamLabel(team)}</span>
                      <span className="meta">{teamNote(team)}</span>
                    </Link>
                  ))}
                </Collapsible.Content>
              )}
            </Collapsible.Root>
          );
        })}
      </div>

      <div className="sidebar-bottom">
        {(live || archiveCount > 0 || archiveOpen) && (
          <Link to={archivedPath} className="nav-item sidebar-archive" aria-label={`Archived (${archiveCount})`}
            aria-current={archiveOpen ? 'page' : undefined} onClick={e => prepareLink(e, () => props.onOpen(null))}>
            <Archive size={16} aria-hidden="true" />
            <span className="name">Archived</span>
            <span className="meta">{archiveCount}</span>
          </Link>
        )}
        <div className="side-foot">
          <span className="status" role="status" data-alert={String(status.alert)} title={status.text}>
            <span className="dot" data-fresh={status.alert ? undefined : live ? 'fresh' : undefined} data-tone={status.alert ? 'bad' : undefined} />
            <span>{status.text}</span>
          </span>
          <button type="button" className="icon-btn" onClick={props.onTheme} aria-label={`Switch to ${theme === 'dark' ? 'light' : 'dark'} theme`} title="Switch theme">
            <Icon name={theme === 'dark' ? 'sun' : 'moon'} />
          </button>
          {canStop && (
            <button type="button" className="icon-btn" onClick={props.onStop} aria-label="Stop app" title="Stop app">
              <Icon name="power" />
            </button>
          )}
        </div>
      </div>
    </nav>
  );
}
