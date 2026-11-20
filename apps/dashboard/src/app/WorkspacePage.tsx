import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Outlet } from 'react-router';
import { post } from '@/data/api';
import {
  ERRORS, KINDS, availableTeams, boundNotices, columnLabel, oldestSnapshot, pretty,
  readiness, scopeData, taskKey, ageText, minutesSince,
} from '@/data/model';
import { displayText, projectLabel, taskLabel, teamLabel, workspaceLabels } from '@/data/names';
import type { ArchiveEntry, BoardTask, Project, Status } from '@/data/types';
import { useWorkspace, type LiveEvent } from '@/hooks/useWorkspace';
import { useActivity } from '@/hooks/useActivity';
import { Board } from '@/features/board/Board';
import { Header } from '@/components/Header';
import { Toolbar } from '@/components/Toolbar';
import type { Filters } from './filters';
import { Overview } from '@/features/projects/Overview';
import { ArchivedProjects } from '@/features/projects/ArchivedProjects';
import { Palette, type Command } from '@/features/search/Palette';
import { CreatePanel } from '@/features/tasks/CreatePanel';
import { TaskPanel } from '@/features/tasks/TaskPanel';
import { useTaskActions } from '@/hooks/useTaskActions';
import type { PanelState } from '@/features/tasks/types';
import { Sidebar } from '@/components/Sidebar';
import { ConfirmDialog, type Confirmation } from '@/components/ConfirmDialog';
import type { ProjectActions } from '@/components/ProjectContextMenu';
import { ActivityTab } from '@/features/activity/ActivityTab';
import { MessagesTab } from '@/features/messages/MessagesTab';
import { TeamTab } from '@/features/team/TeamTab';
import { Toasts, type ToastItem } from '@/components/Toasts';
import { Icon } from '@/components/Icon';
import { Mark } from '@/components/Mark';
import { NamesContext } from '@/contexts/NamesContext';
import { useDashboardPreferences } from '@/hooks/useDashboardPreferences';
import { useWorkspaceNavigation } from '@/hooks/useWorkspaceNavigation';
import type { Tab } from './routes';
import type { RouteKind, WorkspaceProps } from './types';

/** Sender ID the mailer uses for changes made in this app. */
const OWNER_ID = 'c7bd9f98-536d-4dd7-b35c-38e4cd944739';
const emptyFilters = (): Filters => ({ text: '', member: '', chip: { board: 'all', team: 'all', messages: 'all', activity: 'all' } });

export function WorkspacePage({ initial, session, previewMessageBodies, kind }: WorkspaceProps & { kind: RouteKind }) {
  const busyRef = useRef({ panelDirty: false, dragging: false, saving: false });
  const busy = useCallback(() => busyRef.current.panelDirty || busyRef.current.dragging || busyRef.current.saving, []);
  const ws = useWorkspace(initial, session, busy);
  const { data, stopped, lastError, lastRead } = ws;
  const projects = data.projects;
  const archives = useMemo(() => {
    const entries = data.archives ?? [];
    const archivedProjects = new Set(entries.filter(entry => !entry.team_id).map(entry => entry.project_id));
    return entries.filter(entry => !entry.team_id || !archivedProjects.has(entry.project_id));
  }, [data.archives]);
  const archiveOpen = kind === 'archived';
  const names = useMemo(() => workspaceLabels(projects), [projects]);
  const memberName = useCallback((id: string) => names.get(id) ?? 'Unknown member', [names]);
  const live = Boolean(session);
  const canEdit = live && !stopped;
  const { route, nav, navRef, tab, project, navigate, location, navigationType } = useWorkspaceNavigation(kind, projects);
  const [filters, setFilters] = useState<Filters>(emptyFilters);
  const [panel, setPanel] = useState<PanelState>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [navOpen, setNavOpen] = useState(false);
  const { collapsed, theme, toggleCollapsed, toggleTheme } = useDashboardPreferences();
  const [openLanes, setOpenLanes] = useState<Record<string, boolean>>({ backlog: false, deferred: false });
  const [hiddenLanes, setHiddenLanes] = useState<Partial<Record<Status, boolean>>>({});
  const [pending, setPending] = useState<Record<string, Status>>({});
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [administrationPending, setAdministrationPending] = useState(false);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const confirmationTrigger = useRef<HTMLElement | null>(null);
  const [, setTick] = useState(0);
  const searchRef = useRef<HTMLInputElement>(null);
  const previousLocation = useRef(location);

  useEffect(() => { const t = setInterval(() => setTick(n => n + 1), live ? 5000 : 30000); return () => clearInterval(t); }, [live]);
  useEffect(() => {
    const previous = previousLocation.current;
    if (navigationType === 'POP' && (previous.key !== location.key || previous.pathname !== location.pathname)) {
      setFilters(emptyFilters()); setPanel(null); busyRef.current.panelDirty = false; setNavOpen(false);
    }
    previousLocation.current = location;
  }, [location, navigationType]);

  const toast = useCallback((text: string, tone?: 'bad', action?: ToastItem['action']) => {
    const id = crypto.randomUUID();
    setToasts(list => [...list.slice(-2), { id, text, tone, action }]);
    setTimeout(() => setToasts(list => list.filter(t => t.id !== id)), 7000);
  }, []);

  const scope = useMemo(() => project ? scopeData(project, nav.scope) : null, [project, nav.scope]);
  const tasks = useMemo<BoardTask[]>(() => (scope?.tasks ?? []).map(t => pending[taskKey(t)] ? { ...t, status: pending[taskKey(t)] } : t), [scope, pending]);

  const prepareView = useCallback((projectId: string | null, scopeId: string | null = null) => {
    if (nav.project !== projectId || nav.scope !== scopeId) { setFilters(emptyFilters()); setPanel(null); busyRef.current.panelDirty = false; }
    setNavOpen(false);
  }, [nav.project, nav.scope]);

  const openView = useCallback((projectId: string | null, scopeId: string | null = null) => {
    prepareView(projectId, scopeId);
    navigate({ project: projectId, scope: scopeId, tab });
  }, [prepareView, navigate, tab]);

  const openTask = useCallback((projectId: string, task: { team_id: string; task_id: string }, preset?: Status) => {
    const current = navRef.current;
    const scopeId = current.project === projectId && (!current.scope || current.scope === task.team_id) ? current.scope : null;
    navigate({ project: projectId, scope: scopeId, tab: 'board' });
    setPanel({ kind: 'task', key: taskKey(task), preset });
  }, [navigate]);

  const setTab = useCallback((next: Tab) => navigate({ ...nav, tab: next }), [nav.project, nav.scope, navigate]);

  // Show what agents did since the last read, one notice per refresh.
  useEffect(() => {
    // The owner's own changes already raised a confirmation; announce only what agents did.
    const event: LiveEvent | undefined = ws.fresh.find(e => e.kind !== 'owner_action' && e.actor !== OWNER_ID);
    if (!event) return;
    const subject = event.task_id ? displayText(event.task_id, 'Task unavailable', names) : '';
    const text = `${event.actor ? memberName(event.actor) : 'Team update'} · ${KINDS[event.kind] ?? pretty(event.kind)}${subject ? ' · ' + subject : ''}${event.state ? ' · ' + displayText(pretty(event.state), 'Updated', names) : ''}`;
    const p = projects.find(x => x.project_id === event.project);
    const team = p?.teams.find(t => t.team_id === event.team_id);
    const action = event.task_id && p && team ? { label: 'View', run: () => openTask(p.project_id, { team_id: team.team_id, task_id: event.task_id! }) } : undefined;
    toast(text, undefined, action);
    // Only new events should raise a notice, not every render.
  }, [ws.fresh]);

  const { moveTask, saveTask, createTask } = useTaskActions({
    session, project, busyRef, refresh: ws.refresh, setPending, setOpenLanes, setPanel, openTask, toast, memberName,
  });

  const stopApp = useCallback(async () => {
    if (!session) return;
    const result = await post(session, '/api/stop', {});
    if (result.ok && result.state === 'stopping') { ws.markStopped(); setPanel(null); toast('Shutdown accepted. You can close this tab.'); }
    else toast('Could not confirm shutdown. Try again or stop the app from its terminal.', 'bad');
  }, [session, ws, toast]);

  async function administer(path: string, body: unknown, completed: string) {
    if (!session || !canEdit) return;
    if (busy()) {
      toast('Finish or close the current edit first.', 'bad');
      return;
    }
    busyRef.current.saving = true;
    setAdministrationPending(true);
    try {
      const result = await post(session, path, body);
      if (result.ok) {
        await ws.refresh(true);
        toast(completed);
      } else {
        toast(ERRORS[result.code ?? ''] ?? 'The change could not be saved.', 'bad');
      }
    } finally {
      busyRef.current.saving = false;
      setAdministrationPending(false);
    }
  }

  function askConfirmation(action: Confirmation, trigger = document.activeElement) {
    confirmationTrigger.current = trigger instanceof HTMLElement ? trigger : null;
    setConfirmation(action);
  }

  function archive(projectId: string, label: string, teamId?: string, trigger?: HTMLElement | null) {
    askConfirmation({
      title: `Archive ${label}?`,
      description: 'You can restore it from Archived in the sidebar. Messages, artifacts and chats will be kept.',
      actionLabel: teamId ? 'Archive team' : 'Archive project',
      run: () => { void administer('/api/archive', { project: projectId, team: teamId, archived: true }, `${label} archived.`); },
    }, trigger);
  }

  function archiveCurrent() {
    if (!project) return;
    const team = project.teams.find(t => t.team_id === nav.scope);
    archive(project.project_id, team ? teamLabel(team) : projectLabel(project), team?.team_id);
  }

  function restore(entry: ArchiveEntry) {
    const label = displayText(entry.team_name ?? entry.project_name, 'Archived item');
    void administer('/api/archive', { project: entry.project_id, team: entry.team_id, archived: false }, `${label} restored.`);
  }

  function removeMember(teamId: string, participant: string) {
    if (!project) return;
    const label = memberName(participant);
    askConfirmation({
      title: `Remove ${label}?`,
      description: 'This ends their Rallysmith access and removes them from the active roster. Their history and chat will be kept.',
      actionLabel: 'Remove member',
      destructive: true,
      run: () => { void administer('/api/team/remove-member', { project: project.project_id, team: teamId, participant }, `${label} removed.`); },
    });
  }

  const canCreate = canEdit && Boolean(scope?.teams.some(t => t.view.roster.length));
  const startCreate = useCallback(() => { if (canCreate) { setTab('board'); setPanel({ kind: 'create' }); } }, [canCreate, setTab]);

  function projectActions(p: Project): ProjectActions {
    return {
      archive: trigger => archive(p.project_id, projectLabel(p), undefined, trigger),
      createTask: availableTeams(p).some(t => t.view.roster.length) ? () => {
        if (busy()) {
          toast('Finish or close the current edit before starting a new task.', 'bad');
          return;
        }
        prepareView(p.project_id);
        navigate({ project: p.project_id, scope: null, tab: 'board' });
        setPanel({ kind: 'create' });
      } : undefined,
    };
  }

  // Ctrl/Cmd+K opens the palette anywhere; "/" focuses the search box.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (confirmation) return;
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') { event.preventDefault(); setPaletteOpen(o => !o); return; }
      const target = event.target as HTMLElement | null;
      const typing = target && ['INPUT', 'SELECT', 'TEXTAREA'].includes(target.tagName);
      if (event.key === '/' && !typing && !paletteOpen) { event.preventDefault(); searchRef.current?.focus(); }
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [paletteOpen, confirmation]);

  // Status line: quiet while the local app is healthy.
  const status = (() => {
    if (live) {
      const seconds = Math.max(0, Math.floor((Date.now() - lastRead) / 1000));
      const ago = seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min`;
      return { text: stopped ? 'App stopped' : lastError ? `Not responding · last read ${ago} ago` : 'Local app', alert: stopped || lastError };
    }
    const stamp = scope ? oldestSnapshot(scope.teams) : oldestSnapshot(projects.flatMap(p => availableTeams(p)));
    return { text: Number.isFinite(stamp) ? `Snapshot · ${ageText(minutesSince(stamp))}` : 'Read-only snapshot', alert: false };
  })();

  const selected = panel?.kind === 'task' ? tasks.find(t => taskKey(t) === panel.key) ?? null : null;
  useEffect(() => {
    if (panel?.kind === 'task' && scope && !selected) {
      busyRef.current.panelDirty = false;
      setPanel(null);
    }
  }, [panel, scope, selected]);

  const commands = useMemo<Command[]>(() => {
    const list: Command[] = [];
    list.push({ group: 'Go to', label: 'All projects', hint: `${projects.length} projects`, run: () => openView(null) });
    for (const p of projects) {
      list.push({ group: 'Go to', label: projectLabel(p), hint: `${p.teams.length} ${p.teams.length === 1 ? 'team' : 'teams'}`, run: () => openView(p.project_id) });
      for (const t of p.teams) list.push({ group: 'Go to', label: `${projectLabel(p)} / ${teamLabel(t)}`, run: () => openView(p.project_id, t.team_id) });
    }
    for (const p of projects) for (const t of availableTeams(p)) for (const task of t.view.tasks) {
      list.push({
        group: 'Tasks', label: taskLabel(task), hint: columnLabel(task.status), dot: `var(--s-${task.status})`,
        keywords: `${memberName(task.owner)} ${teamLabel(t)} ${projectLabel(p)}`, run: () => openTask(p.project_id, { team_id: task.team_id || t.team_id, task_id: task.task_id }),
      });
    }
    if (canCreate) list.push({ group: 'Actions', label: 'New task', run: startCreate });
    list.push({ group: 'Actions', label: theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme', run: toggleTheme });
    list.push({ group: 'Actions', label: collapsed ? 'Expand sidebar' : 'Collapse sidebar', run: toggleCollapsed });
    return list;
  }, [projects, canCreate, startCreate, theme, toggleTheme, collapsed, toggleCollapsed, openView, openTask, memberName]);

  const activity = useActivity(project ? { project: project.project_id, team: nav.scope,
    text: filters.text.trim(), member: filters.member, group: filters.chip.activity } : null,
  live && !stopped && tab === 'activity', lastRead);
  const notices = project && scope ? boundNotices(data, project, scope.teams, false) : [];
  const ready = project ? readiness(project, nav.scope) : null;
  const standalone = !route ? (
    <div className="content"><div className="page"><h1>Page not found</h1><p>Select a project or team to continue.</p></div></div>
  ) : archiveOpen ? (
    <ArchivedProjects entries={archives} onRestore={canEdit ? restore : undefined} administrationPending={administrationPending} />
  ) : (
    <Overview projects={projects} live={live} healthy={!lastError && !stopped} onOpen={prepareView} onTask={openTask}
      onArchive={canEdit ? p => archive(p.project_id, projectLabel(p)) : undefined}
      projectActions={canEdit && !administrationPending ? projectActions : undefined}
      hasArchives={archives.length > 0} administrationPending={administrationPending} />
  );
  let tabContent;
  if (project && scope) {
    switch (tab) {
      case 'board':
        tabContent = <Board
          tasks={tasks} multiTeam={scope.multiTeam} noView={!scope.teams.length} filters={filters}
          canEdit={canEdit} openLanes={openLanes} hiddenLanes={hiddenLanes}
          selectedKey={panel?.kind === 'task' ? panel.key : null} pending={pending}
          onToggleLane={id => setOpenLanes(lanes => ({ ...lanes, [id]: lanes[id] === false }))}
          onColumnVisibility={(id, visible) => setHiddenLanes(lanes => ({ ...lanes, [id]: !visible }))}
          onShowAllColumns={() => setHiddenLanes({})}
          onSelect={t => setPanel({ kind: 'task', key: taskKey(t) })} onMove={moveTask}
          onDragState={d => { busyRef.current.dragging = d; }}
        />;
        break;
      case 'team':
        tabContent = <TeamTab entries={scope.roster} single={Boolean(data.single)} filters={filters}
          onShowWork={id => { setFilters(f => ({ ...f, member: id })); setTab('board'); }}
          onRemove={canEdit ? removeMember : undefined} administrationPending={administrationPending} />;
        break;
      case 'messages':
        tabContent = <MessagesTab key={`${project.project_id}:${nav.scope}`} project={project.project_id}
          memberIds={scope.roster.map(({ member }) => member.participant_id)}
          messages={scope.messages} live={live && !stopped} filters={filters} previewBodies={previewMessageBodies}
          onStatusChange={messages => setFilters(f => ({ ...f, chip: { ...f.chip, messages } }))} />;
        break;
      case 'activity':
        tabContent = <ActivityTab events={live ? activity.events : scope.events} artifacts={scope.artifacts}
          multiTeam={scope.multiTeam} filters={filters} page={live ? activity : undefined}
          truncated={!live && scope.teams.some(t => t.view.limits?.activity_truncated)} />;
        break;
    }
  }
  return (
    <NamesContext.Provider value={names}>
    <div className="app" data-collapsed={String(collapsed)} data-nav-open={String(navOpen)}>
      <Sidebar
        projects={projects} nav={nav} tab={tab} live={live} healthy={!lastError && !stopped} status={status}
        theme={theme} collapsed={collapsed} canStop={canEdit}
        archiveCount={archives.length} archiveOpen={archiveOpen}
        projectActions={canEdit && !administrationPending ? projectActions : undefined}
        onOpen={prepareView} onPalette={() => setPaletteOpen(true)} onTheme={toggleTheme} onCollapse={toggleCollapsed}
        onStop={() => askConfirmation({ title: 'Stop Rallysmith?', description: 'This ends the current dashboard session.',
          actionLabel: 'Stop app', run: () => { void stopApp(); } })}
      />
      <div className="main">
        <div className="mobile-bar">
          <button type="button" className="icon-btn" aria-label="Open navigation" aria-expanded={navOpen} onClick={() => setNavOpen(o => !o)}><Icon name="menu" /></button>
          <Mark size={24} />
          <span className="brand-name">Rallysmith</span>
          <button type="button" className="icon-btn" aria-label="Jump to" onClick={() => setPaletteOpen(true)}><Icon name="search" /></button>
        </div>
        {!project || !scope || !ready ? (
          <Outlet context={standalone} />
        ) : (
          <>
            <div className="project-view" data-board={tab === 'board'}>
              <Header
                project={project} scope={nav.scope} readiness={ready} tab={tab} counts={{
                    board: tasks.length, team: scope.roster.length, messages: scope.messages.length,
                    activity: live && activity.ready ? activity.events.length : scope.events.length,
                }}
                activityHasMore={live && activity.ready ? activity.hasMore : scope.teams.some(t => t.view.limits?.activity_truncated)}
                canCreate={canCreate} onTab={setTab} onOpen={prepareView} onCreate={startCreate}
                onArchive={canEdit ? archiveCurrent : undefined} administrationPending={administrationPending}
              />
              <Toolbar tab={tab} filters={filters} setFilters={setFilters} scope={scope} tasks={tasks} searchRef={searchRef} />
              <div key={tab} className="content" role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`}>
                {notices.length > 0 && (
                  <div className="notice" role="note"><strong>Bounded snapshot</strong>{notices.map(n => <div key={n}>{n}</div>)}<div>Some records are outside this snapshot; this does not describe the full history.</div></div>
                )}
                <Outlet context={tabContent} />
              </div>
            </div>
            {panel?.kind === 'task' && selected && (
              <TaskPanel
                key={panel.key + ':' + selected.revision} task={selected} preset={panel.preset} canEdit={canEdit} multiTeam={scope.multiTeam}
                roster={scope.teams.find(t => t.team_id === selected.team_id)?.view.roster ?? []}
                events={scope.events.filter(e => e.task_id === selected.task_id)}
                onClose={() => { busyRef.current.panelDirty = false; setPanel(null); }}
                onDirty={d => { busyRef.current.panelDirty = d; }} onSave={change => saveTask(selected, change)}
              />
            )}
            {panel?.kind === 'create' && canCreate && (
              <CreatePanel teams={scope.teams.filter(t => t.view.roster.length)} onClose={() => { busyRef.current.panelDirty = false; setPanel(null); }}
                onDirty={d => { busyRef.current.panelDirty = d; }} onCreate={createTask} />
            )}
          </>
        )}
      </div>
      {paletteOpen && <Palette commands={commands} onClose={() => setPaletteOpen(false)} />}
      <ConfirmDialog action={confirmation} onClose={() => setConfirmation(null)} returnFocus={confirmationTrigger.current} />
      <Toasts items={toasts} onDismiss={id => setToasts(list => list.filter(t => t.id !== id))} />
      {navOpen && <div className="scrim" style={{ zIndex: 30, padding: 0 }} onClick={() => setNavOpen(false)} aria-hidden="true" />}
    </div>
    </NamesContext.Provider>
  );
}
