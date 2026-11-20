import type { KeyboardEvent } from 'react';
import { Link } from 'react-router';
import type { Readiness } from '@/data/model';
import { projectLabel, teamLabel } from '@/data/names';
import type { Project } from '@/data/types';
import { prepareLink, routePath, type Tab } from '@/app/routes';
import { Icon } from './Icon';

const TABS: [Tab, string][] = [['board', 'Board'], ['team', 'Team'], ['messages', 'Messages'], ['activity', 'Activity']];
interface HeaderProps {
  project: Project;
  scope: string | null;
  readiness: Readiness;
  tab: Tab;
  counts: Record<Tab, number>;
  activityHasMore?: boolean;
  canCreate: boolean;
  onTab: (tab: Tab) => void;
  onOpen: (project: string | null, scope?: string | null) => void;
  onCreate: () => void;
  onArchive?: () => void;
  administrationPending: boolean;
}

export function Header({ project, scope, readiness, tab, counts, activityHasMore, canCreate, onTab, onOpen, onCreate, onArchive, administrationPending }: HeaderProps) {
  const team = scope ? project.teams.find(t => t.team_id === scope) : null;
  const onKey = (event: KeyboardEvent, index: number) => {
    if (event.key === ' ') { event.preventDefault(); onTab(TABS[index][0]); return; }
    const next = ({ ArrowRight: index + 1, ArrowLeft: index - 1, Home: 0, End: TABS.length - 1 } as Record<string, number>)[event.key];
    if (next === undefined) return;
    event.preventDefault();
    const target = TABS[(next + TABS.length) % TABS.length][0];
    onTab(target);
    document.getElementById(`tab-${target}`)?.focus();
  };
  return (
    <header className="header">
      <nav className="crumbs" aria-label="Breadcrumb">
        <Link to={routePath({ project: null, scope: null, tab })} className="link" onClick={e => prepareLink(e, () => onOpen(null))}>All projects</Link>
        <span className="sep" aria-hidden="true">/</span>
        {team ? (
          <>
            <Link to={routePath({ project: project.project_id, scope: null, tab })} className="link" onClick={e => prepareLink(e, () => onOpen(project.project_id, null))}>{projectLabel(project)}</Link>
            <span className="sep" aria-hidden="true">/</span>
            <h1 aria-current="page">{teamLabel(team)}</h1>
          </>
        ) : <h1 aria-current="page">{projectLabel(project)}</h1>}
      </nav>
      <span className="readiness" data-tone={readiness.tone}>{readiness.text}</span>
      <div className="tabs" role="tablist" aria-label="Workspace views">
        {TABS.map(([id, label], index) => (
          <Link key={id} id={`tab-${id}`} to={routePath({ project: project.project_id, scope, tab: id })} role="tab" className="tab" aria-selected={tab === id}
            aria-controls={tab === id ? `panel-${id}` : undefined}
            tabIndex={tab === id ? 0 : -1} onKeyDown={e => onKey(e, index)}
            onClick={tab === id ? e => prepareLink(e, () => e.preventDefault()) : undefined}>
            {label}<span className="n" title={id === 'activity' && activityHasMore ? 'Loaded activity; more entries are available' : undefined}>{counts[id]}{id === 'activity' && activityHasMore ? '+' : ''}</span>
          </Link>
        ))}
      </div>
      <span className="spacer" />
      {onArchive && <button type="button" className="btn" disabled={administrationPending} onClick={onArchive}>{team ? 'Archive team' : 'Archive project'}</button>}
      {canCreate && <button type="button" className="btn btn-primary" onClick={onCreate}><Icon name="plus" size={14} />New task</button>}
    </header>
  );
}
