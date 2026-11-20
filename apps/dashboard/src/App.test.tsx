import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { App } from './App';
import { normalize } from './data/model';
import { fixture } from './fixtures/workspace.fixture';
import type { Session, Workspace } from './data/types';

declare const jsdom: { reconfigure(options: { url: string }): void };

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

describe("workspace", () => {
beforeAll(() => {
  Object.defineProperty(window, 'matchMedia', { configurable: true, value: (query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) });
});
afterEach(() => { cleanup(); window.history.replaceState(null, '', '/'); localStorage.clear(); vi.restoreAllMocks(); });

const clone = (): Workspace => normalize(structuredClone(fixture), null);
const session: Session = { mode: 'served', csrf: 'csrf-token' };
const nav = () => screen.getByRole('navigation', { name: 'Projects' });

test.each(['task', 'create'])('resumes polling after leaving a dirty %s editor for another team', async kind => {
  vi.useFakeTimers();
  const data = { ...structuredClone(fixture), read_only: false, mode: 'served' };
  const fetch = vi.fn().mockImplementation(async () => new Response(JSON.stringify(data)));
  vi.stubGlobal('fetch', fetch);
  try {
    render(<App initial={normalize(data, session)} session={session} />);
    fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
    if (kind === 'task') {
      fireEvent.click(screen.getByRole('button', { name: /^Project and team tree in the sidebar\./ }));
      const panel = screen.getByRole('complementary', { name: 'Task Project and team tree in the sidebar' });
      fireEvent.change(within(panel).getByRole('combobox', { name: 'Owner' }), { target: { value: 'a36f278f-4d97-4686-842b-c30213137207' } });
    } else {
      fireEvent.click(screen.getByRole('button', { name: 'New task' }));
      fireEvent.change(screen.getByLabelText('Title'), { target: { value: 'Unsaved task' } });
    }
    await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
    expect(fetch).not.toHaveBeenCalled();
    fireEvent.click(within(nav()).getByRole('link', { name: /^team2/ }));
    expect(screen.queryByRole('complementary')).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
    expect(fetch).toHaveBeenCalledWith('/api/workspace', expect.anything());
  } finally {
    cleanup();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

test('starts on the portfolio with what waits on the owner', () => {
  render(<App initial={clone()} session={null} />);
  expect(screen.getByRole('heading', { name: 'All projects' })).toBeTruthy();
  const waiting = screen.getByRole('region', { name: 'Waiting on you' });
  expect(within(waiting).getAllByRole('button')).toHaveLength(3);
  expect(within(waiting).getByText(/Codex wake after Windows sleep/).closest('button')!.textContent).toContain('Blocked');
  expect(screen.getByText('No runtime view')).toBeTruthy();
});

test('the sidebar tree opens a project and each team; the crumb returns to the project', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getByRole('link', { name: /^chats-test/ }));
  expect(screen.getByRole('heading', { name: 'chats-test' })).toBeTruthy();
  expect(screen.getByText('1 of 2 teams ready')).toBeTruthy();
  fireEvent.click(within(nav()).getByRole('link', { name: /^team2/ }));
  const crumbs = screen.getByRole('navigation', { name: 'Breadcrumb' });
  expect(within(crumbs).getByRole('heading').textContent).toBe('team2');
  expect(screen.getByRole('tab', { name: /Board/ }).textContent).toBe('Board2');
  fireEvent.click(within(crumbs).getByRole('link', { name: 'chats-test' }));
  expect(screen.getByRole('tab', { name: /Board/ }).textContent).toBe('Board15');
});

test('project tabs keep the same frame and header while changing the routed panel', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getByRole('link', { name: /^chats-test/ }));
  const header = screen.getByRole('banner');
  const frame = header.closest('.project-view');
  let panel = screen.getByRole('tabpanel', { name: /^Board/ });
  for (const tab of [/^Team/, /^Messages/, /^Activity/, /^Board/]) {
    fireEvent.click(screen.getByRole('tab', { name: tab }));
    expect(screen.getByRole('banner')).toBe(header);
    expect(header.closest('.project-view')).toBe(frame);
    const nextPanel = screen.getByRole('tabpanel', { name: tab });
    expect(nextPanel).not.toBe(panel);
    panel = nextPanel;
  }
});

test('the compact route selector filters messages and can restore all routes', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getByRole('link', { name: /^chats-test/ }));
  fireEvent.click(screen.getByRole('tab', { name: /^Messages/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Message list' }));
  const route = screen.getByRole<HTMLSelectElement>('combobox', { name: 'Route' });
  const review = within(route).getByRole<HTMLOptionElement>('option', { name: /Developer → Reviewer/ });
  const deliveryRows = () => screen.getAllByRole('list', { name: 'Delivery record' });
  expect(deliveryRows()).toHaveLength(3);
  fireEvent.change(route, { target: { value: review.value } });
  expect(deliveryRows()).toHaveLength(1);
  expect(screen.getByText(/Review request/i)).toBeTruthy();
  fireEvent.change(route, { target: { value: '' } });
  expect(deliveryRows()).toHaveLength(3);
  fireEvent.click(within(screen.getByRole('group', { name: 'Delivery status' })).getByRole('button', { name: 'Received' }));
  expect(deliveryRows()).toHaveLength(1);
  expect(screen.getByText(/Review request/i)).toBeTruthy();
});

test('Messages opens By sender before By recipient', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getByRole('link', { name: /^chats-test/ }));
  fireEvent.click(screen.getByRole('tab', { name: /^Messages/ }));
  const views = within(screen.getByRole('group', { name: 'Message views' }));
  expect(views.getAllByRole('button').map(button => button.textContent)).toEqual(['By sender', 'By recipient', 'Message list']);
  expect(views.getByRole('button', { name: 'By sender', pressed: true })).toBeTruthy();
});

test('members with no messages can be selected in both breakdowns', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('tab', { name: /^Messages/ }));
  const views = within(screen.getByRole('group', { name: 'Message views' }));
  for (const [direction, title] of [['By sender', 'Recipients for Designer'], ['By recipient', 'Senders to Designer']]) {
    fireEvent.click(views.getByRole('button', { name: direction }));
    fireEvent.click(screen.getByRole('button', { name: 'Designer 0 messages' }));
    expect(screen.getByRole('heading', { name: title })).toBeTruthy();
    const breakdown = within(screen.getByRole('region', { name: title }));
    expect(breakdown.queryByRole('table')).toBeNull();
    expect(breakdown.getByText('No messages.')).toBeTruthy();
  }
  expect(screen.getByRole('button', { name: 'Developer 1 message' })).toBeTruthy();
});

test('the roster stays visible when the project has no messages', () => {
  const data = clone();
  data.projects[0].messages = [];
  render(<App initial={data} session={null} />);
  fireEvent.click(within(nav()).getByRole('link', { name: /^chats-test/ }));
  fireEvent.click(screen.getByRole('tab', { name: /^Messages/ }));
  expect(screen.getByRole('button', { name: 'Developer 0 messages' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Reviewer 0 messages' })).toBeTruthy();
  expect(screen.queryByRole('table')).toBeNull();
});

test('lanes start folded and a blocked task badge opens its details', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  expect(screen.getByRole('button', { name: 'Expand Backlog, 2 tasks' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Expand Deferred, 1 task' })).toBeTruthy();
  const strip = screen.getByRole('region', { name: 'Blocked, 1' });
  const frame = strip.closest<HTMLElement>('.project-view')!;
  expect(within(frame).getByRole('tablist', { name: 'Workspace views' })).toBeTruthy();
  expect(within(frame).getByRole('group', { name: 'Quick filters' })).toBeTruthy();
  const badge = within(strip).getByRole('button', { name: /^Codex wake after Windows sleep\. In progress, blocked/ });
  expect(within(strip).getAllByRole('button')).toEqual([badge]);
  expect(badge.textContent).toBe('Codex wake after Windows sleep');
  expect(screen.getByRole('region', { name: 'In progress, 3 tasks' })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Expand Deferred, 1 task' }));
  expect(screen.getByRole('region', { name: 'Deferred, 1 task' })).toBeTruthy();
  expect(screen.queryByText('Review requested · no verdict recorded')).toBeNull();
  expect(screen.queryByText('Reported complete · not independently verified')).toBeNull();
  fireEvent.click(badge);
  expect(screen.getByRole('complementary', { name: 'Task Codex wake after Windows sleep' })).toBeTruthy();
});

test('each lane can collapse in place with its count and keyboard focus intact', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  for (const label of ['Todo', 'In progress', 'In review', 'Done']) {
    const lane = screen.getByRole('region', { name: new RegExp(`^${label}, `) });
    const toggle = within(lane).getByRole('button', { name: `Collapse ${label}` });
    toggle.focus();
    fireEvent.click(toggle);
    expect(within(lane).getByRole('button', { name: new RegExp(`^Expand ${label}, \\d+ tasks?$`) })).toBe(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(document.activeElement).toBe(toggle);
    expect(lane.querySelector('.lane-cards')).toBeNull();
    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(lane.querySelector('.lane-cards')).toBeTruthy();
  }
});

test('Columns hides lanes independently of collapse and restores all lanes', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('button', { name: 'Collapse Todo' }));
  fireEvent.keyDown(screen.getByRole('button', { name: 'Columns' }), { key: 'Enter' });
  const menu = screen.getByRole('menu');
  const checkbox = (name: string) => within(menu).getByRole('menuitemcheckbox', { name });
  expect(checkbox('Todo').getAttribute('aria-checked')).toBe('true');
  fireEvent.click(checkbox('Todo'));
  expect(checkbox('Todo').getAttribute('aria-checked')).toBe('false');
  expect(screen.queryByRole('region', { name: /^Todo, / })).toBeNull();
  fireEvent.click(checkbox('Todo'));
  expect(screen.getByRole('button', { name: /^Expand Todo, / })).toBeTruthy();
  for (const name of ['Backlog', 'Todo', 'In progress', 'In review', 'Done', 'Deferred']) {
    fireEvent.click(checkbox(name));
  }
  expect(screen.getByText('All columns are hidden.')).toBeTruthy();
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Show all columns' }));
  expect(screen.queryByText('All columns are hidden.')).toBeNull();
  expect(screen.getByRole('button', { name: /^Expand Todo, / })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Collapse Done' })).toBeTruthy();
});

test('untrusted text renders as text, never markup', () => {
  const data = clone();
  const view = data.projects[0].teams[0].view!;
  view.tasks[2].title = '<img src=x onerror=alert(1)>';
  view.roster[0].display_name = '</script><b>bold</b>';
  const { container } = render(<App initial={data} session={null} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  expect(screen.getByText('<img src=x onerror=alert(1)>')).toBeTruthy();
  expect(container.querySelector('img')).toBeNull();
  fireEvent.click(screen.getByRole('tab', { name: /Team/ }));
  expect(screen.getAllByText('</script><b>bold</b>').length).toBeGreaterThan(0);
  expect(container.querySelector('b')).toBeNull();
});

test('a read-only snapshot offers no editing', () => {
  render(<App initial={clone()} session={null} />);
  expect(screen.queryByRole('button', { name: /^Archive/ })).toBeNull();
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  expect(screen.queryByRole('button', { name: /New task/ })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Archive team' })).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: /^Project and team tree in the sidebar\./ }));
  expect(screen.getByRole('complementary', { name: 'Task Project and team tree in the sidebar' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Save changes' })).toBeNull();
  expect(within(nav()).getByText(/^Snapshot · /)).toBeTruthy();
});

test.each(['project', 'team'])('archives a %s and restores it from the archive page', async kind => {
  const data = structuredClone(fixture);
  const project = data.projects[0];
  const [team, ...otherTeams] = project.teams;
  const isTeam = kind === 'team';
  const teamId = isTeam ? team.team_id : null;
  const ref = { project: project.project_id, team: teamId };
  const archived = {
    ...data,
    projects: isTeam ? [{ ...project, teams: otherTeams }, ...data.projects.slice(1)] : data.projects.slice(1),
    archives: [{ project_id: project.project_id, project_name: 'chats-test',
      team_id: teamId, team_name: isTeam ? 'team1' : null }],
  };
  let current = data;
  const writes: unknown[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (url === '/api/archive') {
      const body = JSON.parse(String(init?.body));
      writes.push(body);
      current = body.archived ? archived : data;
      return new Response(JSON.stringify({ ok: true }));
    }
    return new Response(JSON.stringify({ ...current, read_only: false, mode: 'served' }));
  }));
  render(<App initial={normalize({ ...data, read_only: false, mode: 'served' }, session)} session={session} />);
  const archiveLink = (count: number) => within(nav()).getByRole('link', { name: `Archived (${count})` });
  expect(archiveLink(0).getAttribute('href')).toBe('/archived');
  const prefix = `/projects/${ref.project}/${isTeam ? `teams/${teamId}/` : 'board'}`;
  const activeLink = () => within(nav()).getAllByRole('link').find(link => link.getAttribute('href')?.startsWith(prefix));
  if (isTeam) fireEvent.click(activeLink()!);
  fireEvent.click(screen.getByRole('button', { name: isTeam ? 'Archive team' : 'Archive chats-test' }));
  const dialog = screen.getByRole('alertdialog');
  expect(writes).toEqual([]);
  fireEvent.click(within(dialog).getByRole('button', { name: isTeam ? 'Archive team' : 'Archive project' }));
  await waitFor(() => expect(activeLink()).toBeUndefined());
  fireEvent.click(archiveLink(1));
  expect(screen.getByRole('heading', { name: 'Archived', level: 1 })).toBeTruthy();
  expect(window.location.pathname).toBe('/archived');
  expect(archiveLink(1).getAttribute('aria-current')).toBe('page');
  expect(screen.queryByRole('button', { name: 'New task' })).toBeNull();
  const archive = screen.getByRole('region', { name: isTeam ? 'Archived teams' : 'Archived projects' });
  fireEvent.click(within(archive).getByRole('button', { name: isTeam ? 'Restore team1' : 'Restore chats-test' }));
  await waitFor(() => expect(activeLink()).toBeTruthy());
  expect(archiveLink(0).getAttribute('aria-current')).toBe('page');
  expect(screen.getByText('No archived projects or teams.')).toBeTruthy();
  expect(writes).toEqual([{ project: ref.project, ...(isTeam && { team: teamId }), archived: true }, { ...ref, archived: false }]);
});

test('an archive page opened directly shows read-only entries in a snapshot', () => {
  const data = clone();
  const [project, ...otherProjects] = data.projects;
  data.projects = otherProjects;
  data.archives = [
    { project_id: project.project_id, project_name: 'Archived fixture', team_id: null, team_name: null },
    { project_id: project.project_id, project_name: 'Archived fixture', team_id: project.teams[0].team_id, team_name: 'Hidden team' },
  ];
  window.history.replaceState(null, '', '/archived');
  render(<App initial={data} session={null} />);
  const archived = within(screen.getByRole('region', { name: 'Archived projects' }));
  expect(archived.getByText('Archived fixture')).toBeTruthy();
  expect(archived.queryByRole('link')).toBeNull();
  expect(archived.queryByRole('button')).toBeNull();
  expect(screen.queryByRole('region', { name: 'Archived teams' })).toBeNull();
});

test('removes the selected roster member through the owner session', async () => {
  const data = structuredClone(fixture);
  const project = data.projects[0];
  const team = project.teams[0];
  const view = team.view!;
  const developer = view.roster.find(member => member.role === 'developer')!;
  view.viewer = view.roster[0].participant_id;
  const protectedName = view.roster[0].display_name;
  const writes: RequestInit[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit) => {
    if (url === '/api/team/remove-member') {
      writes.push(init);
      view.roster = view.roster.filter(member => member !== developer);
      return new Response(JSON.stringify({ ok: true }));
    }
    return new Response(JSON.stringify({ ...data, read_only: false, mode: 'served' }));
  }));
  render(<App initial={normalize({ ...structuredClone(data), read_only: false, mode: 'served' }, session)} session={session} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('tab', { name: /Team/ }));
  expect(screen.queryByRole('button', { name: `Remove ${protectedName}` })).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Remove Developer' }));
  fireEvent.click(within(screen.getByRole('alertdialog', { name: 'Remove Developer?' })).getByRole('button', { name: 'Remove member' }));
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Remove Developer' })).toBeNull());
  expect(writes).toHaveLength(1);
  expect(writes[0].headers).toMatchObject({ 'X-Rallysmith-CSRF': session.csrf });
  expect(JSON.parse(String(writes[0].body))).toEqual({
    project: project.project_id, team: team.team_id, participant: developer.participant_id,
  });
});

test('sidebar team lists collapse independently of project navigation', () => {
  render(<App initial={clone()} session={null} />);
  const sidebar = within(nav());
  const toggle = sidebar.getByRole('button', { name: 'Toggle teams in chats-test' });
  expect(toggle.getAttribute('aria-expanded')).toBe('true');
  fireEvent.click(toggle);
  expect(toggle.getAttribute('aria-expanded')).toBe('false');
  expect(sidebar.queryByRole('group', { name: 'Teams in chats-test' })).toBeNull();
  expect(sidebar.getByRole('group', { name: 'Teams in Rallysmith core' })).toBeTruthy();
  expect(screen.getByRole('heading', { name: 'All projects' })).toBeTruthy();
  fireEvent.click(toggle);
  expect(sidebar.getByRole('group', { name: 'Teams in chats-test' })).toBeTruthy();
});

test('a project card context menu starts a task in the clicked project', () => {
  render(<App initial={normalize({ ...fixture, read_only: false, mode: 'served' }, session)} session={session} />);
  const card = within(screen.getByRole('region', { name: 'Projects' })).getByRole('link', { name: /^Rallysmith core/ });
  fireEvent.contextMenu(card);
  const menu = screen.getByRole('menu', { name: 'Rallysmith core actions' });
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'New task' }));
  expect(screen.getByRole('heading', { name: 'Rallysmith core' })).toBeTruthy();
  expect(screen.getByRole('complementary', { name: 'New task' })).toBeTruthy();
});

test('the desktop menu fallback allows project actions and archive can be cancelled', async () => {
  const abort = new AbortController();
  window.addEventListener('contextmenu', event => event.preventDefault(), { signal: abort.signal });
  try {
    const fetch = vi.fn();
    vi.stubGlobal('fetch', fetch);
    render(<App initial={normalize({ ...fixture, read_only: false, mode: 'served' }, session)} session={session} />);
    const link = within(nav()).getByRole('link', { name: /^chats-test/ });
    fireEvent.contextMenu(link);
    const menu = screen.getByRole('menu', { name: 'chats-test actions' });
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Archive project' }));
    const dialog = screen.getByRole('alertdialog', { name: 'Archive chats-test?' });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(link));
    expect(fetch).not.toHaveBeenCalled();
  } finally {
    abort.abort();
  }
});

test('the palette finds tasks across projects and opens them', () => {
  render(<App initial={clone()} session={null} />);
  fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
  const dialog = screen.getByRole('dialog', { name: 'Jump to' });
  fireEvent.change(within(dialog).getByRole('combobox'), { target: { value: 'contract' } });
  expect(within(dialog).getByRole('option', { name: /Contract v0\.9 draft/ })).toBeTruthy();
  fireEvent.keyDown(within(dialog).getByRole('combobox'), { key: 'Enter' });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(screen.getByRole('complementary', { name: 'Task Contract v0.9 draft' })).toBeTruthy();
});

test('the sidebar collapses and remembers it', () => {
  const { container } = render(<App initial={clone()} session={null} />);
  fireEvent.click(screen.getByRole('button', { name: 'Collapse sidebar' }));
  expect(container.querySelector('.app')!.getAttribute('data-collapsed')).toBe('true');
  expect(localStorage.getItem('rallysmith-sidebar')).toBe('collapsed');
});

test('owner edits are revision-checked and carry the CSRF header; Done needs evidence', async () => {
  const calls: { url: string; init: RequestInit }[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit = {}) => {
    calls.push({ url, init });
    if (url === '/api/task') return new Response(JSON.stringify({ ok: true, task: { revision: 4 }, notices: [{ recipient: 'a36f278f-4d97-4686-842b-c30213137207', state: 'stored' }] }));
    return new Response(JSON.stringify({ ...fixture, read_only: false, mode: 'served' }));
  }));
  render(<App initial={normalize({ ...structuredClone(fixture), read_only: false, mode: 'served' }, session)} session={session} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('button', { name: /^Project and team tree in the sidebar\./ }));
  const panel = screen.getByRole('complementary', { name: 'Task Project and team tree in the sidebar' });
  const status = within(panel).getByRole('combobox', { name: 'Status' }) as HTMLSelectElement;
  expect((within(status).getByRole('option', { name: /Done/ }) as HTMLOptionElement).disabled).toBe(true);
  fireEvent.change(within(panel).getByRole('combobox', { name: 'Owner' }), { target: { value: 'a36f278f-4d97-4686-842b-c30213137207' } });
  await act(async () => { fireEvent.click(within(panel).getByRole('button', { name: 'Save changes' })); });
  const write = calls.find(c => c.url === '/api/task')!;
  expect((write.init.headers as Record<string, string>)['X-Rallysmith-CSRF']).toBe('csrf-token');
  expect(JSON.parse(String(write.init.body))).toEqual({ project: '124f02fc-40fc-4ecd-a1d5-63a9e7f728a2', team: 'b1a4e99e-2e16-42b1-b743-e7e790f80a5c', task_id: '7f543c36-d01a-469f-a45e-05e47cc0a3f3', expected_revision: 3, owner: 'a36f278f-4d97-4686-842b-c30213137207', notify: true });
  expect(calls.some(c => c.url === '/api/workspace')).toBe(true);
  expect(await screen.findByText(/Saved Project and team tree in the sidebar \(revision 4\)\. Notice stored for Reviewer; not yet read\./)).toBeTruthy();
});

test('a reread announces what agents did since the last read, not the owner changes', async () => {
  const next = { ...structuredClone(fixture), read_only: false, mode: 'served' };
  next.projects[0].teams[0].view!.activity.push(
    { kind: 'task_report', state: 'in_review', actor: 'a36f278f-4d97-4686-842b-c30213137207', id: 'a16c49ac-c53e-4941-8b45-1b0df26475d1', task_id: '2aacf1b4-f450-4792-a1fd-23b5f1fdebda', at: new Date().toISOString(), source: 'authenticated_task_report' },
    { kind: 'message_stored', state: 'stored', actor: 'c7bd9f98-536d-4dd7-b35c-38e4cd944739', id: '7584a06f-e1d1-47c5-b3f3-6ad93d191acc', at: new Date().toISOString(), source: 'owner' },
  );
  vi.stubGlobal('fetch', vi.fn(async (url: string) => url === '/api/task'
    ? new Response(JSON.stringify({ ok: true, task: { revision: 4 }, notices: [] }))
    : new Response(JSON.stringify(next))));
  render(<App initial={normalize({ ...structuredClone(fixture), read_only: false, mode: 'served' }, session)} session={session} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('button', { name: /^Project and team tree in the sidebar\./ }));
  const panel = screen.getByRole('complementary', { name: 'Task Project and team tree in the sidebar' });
  fireEvent.change(within(panel).getByRole('combobox', { name: 'Owner' }), { target: { value: 'a36f278f-4d97-4686-842b-c30213137207' } });
  await act(async () => { fireEvent.click(within(panel).getByRole('button', { name: 'Save changes' })); });
  const notice = await screen.findByText('Reviewer · Task report · Copy for revision-conflict toasts · in review');
  expect(within(notice.closest('.toast') as HTMLElement).getByRole('button', { name: 'View' })).toBeTruthy();
  expect(screen.queryByText(/rallysmith-owner · Message stored/)).toBeNull();
  fireEvent.click(within(nav()).getByRole('link', { name: /^team2/ }));
  fireEvent.click(within(notice.closest('.toast') as HTMLElement).getByRole('button', { name: 'View' }));
  expect(screen.getByRole('complementary', { name: 'Task Copy for revision-conflict toasts' })).toBeTruthy();
});

test('project and team display names replace IDs everywhere and stay text', () => {
  const data = clone();
  data.projects[2].project_name = 'Launch Project';
  data.projects[2].teams[0].team_name = 'Design <Team>';
  render(<App initial={data} session={null} />);
  const item = within(nav()).getByRole('link', { name: /^Launch Project/ });
  expect(item).toBeTruthy();
  const team = within(nav()).getByRole('link', { name: /^Design <Team>/ });
  expect(team.textContent).toBe('Design <Team>unavailable');
  fireEvent.click(team);
  const crumbs = screen.getByRole('navigation', { name: 'Breadcrumb' });
  expect(within(crumbs).getByRole('link', { name: 'Launch Project' })).toBeTruthy();
  expect(within(crumbs).getByRole('heading').textContent).toBe('Design <Team>');
  expect(screen.getByText('Team view unavailable')).toBeTruthy();
});

test('a revision conflict shows why, rereads the workspace and keeps the panel usable', async () => {
  const calls: string[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    calls.push(url);
    return url === '/api/task'
      ? new Response(JSON.stringify({ ok: false, code: 'revision_conflict' }))
      : new Response(JSON.stringify({ ...fixture, read_only: false, mode: 'served' }));
  }));
  render(<App initial={normalize({ ...structuredClone(fixture), read_only: false, mode: 'served' }, session)} session={session} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('button', { name: /^Project and team tree in the sidebar\./ }));
  const panel = screen.getByRole('complementary', { name: 'Task Project and team tree in the sidebar' });
  fireEvent.change(within(panel).getByRole('combobox', { name: 'Owner' }), { target: { value: 'a36f278f-4d97-4686-842b-c30213137207' } });
  await act(async () => { fireEvent.click(within(panel).getByRole('button', { name: 'Save changes' })); });
  expect(within(panel).getByRole('alert').textContent).toMatch(/changed since it was loaded/);
  expect(calls).toContain('/api/workspace');
});

test('a live board offers New task and the editor lists all six lanes in board order', () => {
  render(<App initial={normalize({ ...structuredClone(fixture), read_only: false, mode: 'served' }, session)} session={session} />);
  fireEvent.click(within(nav()).getAllByRole('link', { name: /^team1/ })[0]);
  expect(screen.getByRole('button', { name: /New task/ })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: /^Retry budget for mailbox wake\./ }));
  const panel = screen.getByRole('complementary', { name: 'Task Retry budget for mailbox wake' });
  const status = within(panel).getByRole('combobox', { name: 'Status' }) as HTMLSelectElement;
  expect([...status.options].map(o => o.value)).toEqual(['backlog', 'todo', 'in_progress', 'in_review', 'done', 'deferred']);
});
});

describe("activity", () => {
const session: Session = { mode: 'served', csrf: 'test-token' };
const project = fixture.projects[0];
const team = project.teams[0];
const event = (n: number) => ({ kind: 'task_report', id: `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`,
  event_key: `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`, team_id: team.team_id,
  team: 'Readable team', state: `History item ${n}`, source: 'authenticated_task_report',
  at: new Date(Date.UTC(2026, 0, 1, 0, 0, 200 - n)).toISOString() });
const page = (events: ReturnType<typeof event>[], next: string | null = null) =>
  new Response(JSON.stringify({ ok: true, events, next_cursor: next, has_more: next !== null }));
function initial() {
  const data = structuredClone(fixture);
  data.projects = [data.projects[0]];
  data.projects[0].teams[0].view!.limits = { activity_truncated: true };
  return normalize({ ...data, mode: 'served', read_only: false }, session);
}
beforeAll(() => {
  Object.defineProperty(window, 'matchMedia', { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
});
afterEach(() => { cleanup(); window.history.replaceState(null, '', '/'); localStorage.clear(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

test('activity lazily reaches older than 100 records and keeps previous pages visible', async () => {
  const requests: URLSearchParams[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    expect(url.startsWith('/api/activity?')).toBe(true);
    const query = new URLSearchParams(url.split('?')[1]); requests.push(query);
    const cursor = query.get('cursor');
    if (!cursor) return page(Array.from({ length: 50 }, (_, i) => event(i)), 'page-two');
    if (cursor === 'page-two') return page(Array.from({ length: 50 }, (_, i) => event(i + 50)), 'page-three');
    expect(cursor).toBe('page-three');
    return page(Array.from({ length: 25 }, (_, i) => event(i + 100)));
  }));
  const { container } = render(<App initial={initial()} session={session} />);
  expect(screen.queryByText('Bounded snapshot')).toBeNull();
  expect(requests).toHaveLength(0);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  expect(await screen.findByText(/History item 0$/)).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Load more activity' }));
  expect(await screen.findByText(/History item 99$/)).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Load more activity' }));
  expect(await screen.findByText(/History item 124$/)).toBeTruthy();
  expect(screen.getByText(/History item 0$/)).toBeTruthy();
  expect(container.querySelectorAll('li.event')).toHaveLength(125);
  expect(screen.queryByRole('button', { name: 'Load more activity' })).toBeNull();
  expect(screen.getByText('All matching activity loaded.')).toBeTruthy();
  expect(requests.map(q => q.get('cursor'))).toEqual([null, 'page-two', 'page-three']);
  expect(requests.every(q => q.get('project') === project.project_id && q.get('limit') === '50')).toBe(true);
});

test('history filters request matching records from the server rather than only filtering the first page', async () => {
  const queries: URLSearchParams[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const query = new URLSearchParams(url.split('?')[1]); queries.push(query);
    return page(query.get('text') === 'older résumé' ? [{ ...event(180), state: 'older résumé' }] : [event(0)], query.get('text') ? null : 'older');
  }));
  render(<App initial={initial()} session={session} />);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  expect(await screen.findByText(/History item 0$/)).toBeTruthy();
  fireEvent.change(screen.getByRole('searchbox', { name: 'Search activity' }), { target: { value: 'older résumé' } });
  expect(await screen.findByText(/older résumé$/)).toBeTruthy();
  expect(screen.queryByText(/History item 0$/)).toBeNull();
  expect(queries.at(-1)!.get('text')).toBe('older résumé');
  expect(queries.at(-1)!.has('cursor')).toBe(false);
  fireEvent.click(screen.getByRole('button', { name: 'Messages' }));
  await act(async () => {});
  expect(queries.at(-1)!.get('group')).toBe('messages');
});

test('failed next page preserves loaded records and retries the same cursor without duplicates', async () => {
  let fail = true;
  const cursors: (string | null)[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const cursor = new URLSearchParams(url.split('?')[1]).get('cursor'); cursors.push(cursor);
    if (!cursor) return page([event(0)], 'older');
    if (fail) { fail = false; return new Response('{}', { status: 503 }); }
    return page([event(1)]);
  }));
  const { container } = render(<App initial={initial()} session={session} />);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  expect(await screen.findByText(/History item 0$/)).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Load more activity' }));
  expect(await screen.findByRole('button', { name: 'Retry activity' })).toBeTruthy();
  expect(screen.getByText(/History item 0$/)).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Retry activity' }));
  expect(await screen.findByText(/History item 1$/)).toBeTruthy();
  expect(cursors).toEqual([null, 'older', 'older']);
  expect(container.querySelectorAll('li.event')).toHaveLength(2);
});

test('a late response for another team cannot replace the current activity', async () => {
  let finishOld!: (value: Response) => void;
  vi.stubGlobal('fetch', vi.fn((url: string) => {
    const query = new URLSearchParams(url.split('?')[1]);
    if (!query.has('team')) return new Promise<Response>(resolve => { finishOld = resolve; });
    return Promise.resolve(page([{ ...event(3), state: 'Selected team activity' }]));
  }));
  render(<App initial={initial()} session={session} />);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  await act(async () => {});
  const projectTeamButton = screen.getAllByRole('link', { name: /^team1/ })[0];
  fireEvent.click(projectTeamButton);
  expect(await screen.findByText(/Selected team activity$/)).toBeTruthy();
  await act(async () => { finishOld(page([{ ...event(2), state: 'Outdated project activity' }])); });
  expect(screen.queryByText(/Outdated project activity$/)).toBeNull();
  expect(screen.getByText(/Selected team activity$/)).toBeTruthy();
});

test('refresh merges a burst across multiple pages without losing older loaded activity', async () => {
  vi.useFakeTimers();
  let refreshed = false;
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    if (url === '/api/workspace') { refreshed = true; return new Response(JSON.stringify(initial())); }
    const cursor = new URLSearchParams(url.split('?')[1]).get('cursor');
    if (!refreshed) return cursor ? page([event(100)]) : page([event(0)], 'oldest-page');
    return cursor === 'new-burst' ? page([event(52), event(0)], 'oldest-page')
      : page(Array.from({ length: 51 }, (_, i) => ({ ...event(i + 1), state: `New entry ${i}` })), 'new-burst');
  }));
  render(<App initial={initial()} session={session} />);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  await act(async () => {});
  fireEvent.click(screen.getByRole('button', { name: 'Load more activity' }));
  await act(async () => {});
  expect(screen.getByText(/History item 100$/)).toBeTruthy();
  await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
  expect(screen.getByText(/New entry 50$/)).toBeTruthy();
  expect(screen.getByText(/History item 52$/)).toBeTruthy();
  expect(screen.getByText(/History item 100$/)).toBeTruthy();
  expect(screen.getByText(/History item 0$/)).toBeTruthy();
});

test('scrolling to the activity sentinel requests one next page even if observed twice', async () => {
  let intersect!: (entries: { isIntersecting: boolean }[]) => void;
  vi.stubGlobal('IntersectionObserver', class {
    constructor(callback: typeof intersect) { intersect = callback; }
    observe() {}
    disconnect() {}
  });
  let finish!: (response: Response) => void;
  let nextRequests = 0;
  vi.stubGlobal('fetch', vi.fn((url: string) => {
    if (new URLSearchParams(url.split('?')[1]).has('cursor')) {
      nextRequests++;
      return new Promise<Response>(resolve => { finish = resolve; });
    }
    return Promise.resolve(page([event(0)], 'older'));
  }));
  render(<App initial={initial()} session={session} />);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  expect(await screen.findByText(/History item 0$/)).toBeTruthy();
  act(() => { intersect([{ isIntersecting: true }]); intersect([{ isIntersecting: true }]); });
  expect(nextRequests).toBe(1);
  await act(async () => { finish(page([event(1)])); });
  expect(await screen.findByText(/History item 1$/)).toBeTruthy();
  expect(screen.getByText('All matching activity loaded.')).toBeTruthy();
});

test('static exports keep their activity limitation local to Activity and make no requests', () => {
  const fetch = vi.fn(); vi.stubGlobal('fetch', fetch);
  render(<App initial={initial()} session={null} />);
  expect(screen.queryByText('Bounded snapshot')).toBeNull();
  expect(screen.queryByRole('note')).toBeNull();
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  expect(screen.getByRole('note', { name: 'Activity snapshot contains only recent entries' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Load more activity' })).toBeNull();
  expect(fetch).not.toHaveBeenCalled();
});

test('refresh inspects the full equal-time boundary before declaring history complete', async () => {
  vi.useFakeTimers();
  let inserted = false;
  const at = '2026-01-01T00:00:00.000Z';
  const history = Array.from({ length: 100 }, (_, i) => ({ ...event(i), at }));
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    if (url === '/api/workspace') { inserted = true; return new Response(JSON.stringify(initial())); }
    const cursor = new URLSearchParams(url.split('?')[1]).get('cursor');
    const rows = [...history];
    // A UUID/source-key tie breaker can place a new equal-time event below known rows.
    if (inserted) rows.splice(98, 0, { ...event(101), at });
    const offset = cursor ? Number(cursor) : 0;
    return page(rows.slice(offset, offset + 50), offset + 50 < rows.length ? String(offset + 50) : null);
  }));
  render(<App initial={initial()} session={session} />);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  await act(async () => {});
  fireEvent.click(screen.getByRole('button', { name: 'Load more activity' }));
  await act(async () => {});
  expect(screen.getByText('All matching activity loaded.')).toBeTruthy();
  await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
  expect(screen.getByText(/History item 101$/)).toBeTruthy();
  expect(document.querySelectorAll('li.event')).toHaveLength(101);
});

test('stopping the app preserves loaded activity and removes unavailable pagination actions', async () => {
  vi.stubGlobal('fetch', vi.fn(async (url: string) => url === '/api/stop'
    ? new Response(JSON.stringify({ ok: true, state: 'stopping' })) : page([event(0)], 'older')));
  render(<App initial={initial()} session={session} />);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  expect(await screen.findByText(/History item 0$/)).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Stop app' }));
  fireEvent.click(within(screen.getByRole('alertdialog', { name: 'Stop Rallysmith?' })).getByRole('button', { name: 'Stop app' }));
  expect(await screen.findByText('The app has stopped. Loaded activity is read-only.')).toBeTruthy();
  expect(screen.getByText(/History item 0$/)).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Load more activity' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Retry activity' })).toBeNull();
  expect(screen.queryByText('Loading activity…')).toBeNull();
});
});

describe("display names", () => {
beforeAll(() => {
  Object.defineProperty(window, 'matchMedia', { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
});
afterEach(() => { cleanup(); window.history.replaceState(null, '', '/'); localStorage.clear(); vi.restoreAllMocks(); });

const identifiers = /\b(?:[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}|(?:project|message|artifact|p|t)-[0-9a-f]{8,})\b/i;
function noVisibleIds() {
  const attributes = [...document.querySelectorAll('[title], [aria-label]')].flatMap(el => [el.getAttribute('title'), el.getAttribute('aria-label')]);
  const edits = [...document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input:not([type="hidden"]), textarea')].map(el => el.value);
  expect([document.body.textContent, ...attributes, ...edits].join(' ')).not.toMatch(identifiers);
}

test('all dashboard views show names and titles without IDs in text, tooltips or accessible labels', () => {
  const data = normalize(structuredClone(fixture), null);
  render(<App initial={data} session={null} />);
  noVisibleIds();
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Projects' })).getAllByRole('link', { name: /^team1/ })[0]);
  noVisibleIds();
  fireEvent.click(screen.getByRole('button', { name: /Owner reassignment writes an owner notice/ }));
  const panel = screen.getByRole('complementary', { name: /^Task / });
  for (const tab of ['Details', 'Evidence 2', 'Activity 1']) {
    fireEvent.click(within(panel).getByRole('tab', { name: tab }));
    noVisibleIds();
  }
  fireEvent.click(screen.getByRole('button', { name: 'Close task panel' }));
  fireEvent.click(screen.getByRole('tab', { name: /^Team/ }));
  for (const disclosure of screen.getAllByText(/Session binding|Connection details/)) fireEvent.click(disclosure);
  noVisibleIds();
  expect(screen.getAllByText('Developer').length).toBeGreaterThan(0);
  fireEvent.click(screen.getByRole('tab', { name: /^Messages/ }));
  for (const disclosure of document.querySelectorAll('details > summary')) fireEvent.click(disclosure);
  noVisibleIds();
  expect(screen.getAllByText('Reviewer').length).toBeGreaterThan(0);
  fireEvent.click(screen.getByRole('tab', { name: /^Activity/ }));
  noVisibleIds();
  fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
  fireEvent.change(within(screen.getByRole('dialog', { name: 'Jump to' })).getByRole('combobox'), { target: { value: 'notice' } });
  noVisibleIds();
});

test('reference text and editable blockers show names without silently rewriting stored content', async () => {
  const session: Session = { mode: 'served', csrf: 'test-token' };
  const data = normalize({ ...structuredClone(fixture), read_only: false, mode: 'served' }, session);
  const team = data.projects[0].teams[0];
  const reviewer = team.view!.roster.find(m => m.role === 'reviewer')!;
  const task = team.view!.tasks.find(t => t.title === 'Project and team tree in the sidebar')!;
  task.blocker = `Waiting for ${reviewer.participant_id}`;
  const calls: Record<string, unknown>[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit = {}) => {
    if (url === '/api/task') {
      calls.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify({ ok: true, task: { revision: 4 }, notices: [] }));
    }
    return new Response(JSON.stringify(data));
  }));
  render(<App initial={data} session={session} />);
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Projects' })).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('button', { name: /Project and team tree in the sidebar/ }));
  const panel = screen.getByRole('complementary', { name: /^Task / });
  expect((within(panel).getByLabelText('Blocker (leave empty to clear)') as HTMLTextAreaElement).value).toBe('Waiting for Reviewer');
  expect((within(panel).getByRole('button', { name: 'Save changes' }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(within(panel).getByRole('combobox', { name: 'Status' }), { target: { value: 'in_review' } });
  fireEvent.click(within(panel).getByRole('button', { name: 'Save changes' }));
  expect(await screen.findByText(/Saved Project and team tree in the sidebar/)).toBeTruthy();
  expect(calls[0]).not.toHaveProperty('blocker');
  expect(calls[0]).not.toHaveProperty('set_blocker');
  expect(task.blocker).toBe(`Waiting for ${reviewer.participant_id}`);
  noVisibleIds();
});

test('missing display names use readable fallbacks rather than identifiers', () => {
  const data = normalize(structuredClone(fixture), null);
  for (const p of data.projects) {
    p.project_name = p.project_id;
    for (const t of p.teams) {
      t.team_name = t.team_id;
      for (const m of t.view?.roster ?? []) m.display_name = m.participant_id;
    }
  }
  render(<App initial={data} session={null} />);
  noVisibleIds();
  expect(screen.getAllByText('Unnamed project').length).toBeGreaterThan(0);
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Projects' })).getAllByRole('link', { name: /^Unnamed team/ })[0]);
  noVisibleIds();
  fireEvent.click(screen.getByRole('tab', { name: /^Team/ }));
  noVisibleIds();
});

test('task creation and saved-change notices use names while requests keep UUID identities', async () => {
  const session: Session = { mode: 'served', csrf: 'test-token' };
  const data = normalize({ ...structuredClone(fixture), read_only: false, mode: 'served' }, session);
  const team = data.projects[0].teams[0];
  const reviewer = team.view!.roster.find(m => m.role === 'reviewer')!;
  const calls: Record<string, unknown>[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit = {}) => {
    if (url === '/api/task') {
      calls.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify({ ok: true, task: { revision: 4 }, notices: [{ recipient: reviewer.participant_id, state: 'stored' }] }));
    }
    return new Response(JSON.stringify(data));
  }));
  render(<App initial={data} session={session} />);
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Projects' })).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('button', { name: /Project and team tree in the sidebar/ }));
  const panel = screen.getByRole('complementary', { name: /^Task / });
  fireEvent.change(within(panel).getByRole('combobox', { name: 'Owner' }), { target: { value: reviewer.participant_id } });
  fireEvent.click(within(panel).getByRole('button', { name: 'Save changes' }));
  expect(await screen.findByText(/Notice stored for Reviewer; not yet read/)).toBeTruthy();
  expect(calls[0].owner).toBe(reviewer.participant_id);
  expect(calls[0].task_id).toBe(team.view!.tasks.find(t => t.title === 'Project and team tree in the sidebar')!.task_id);
  noVisibleIds();
  fireEvent.click(screen.getByRole('button', { name: 'Close task panel' }));
  fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  noVisibleIds();
});
});

describe("browser routes", () => {
const project = '124f02fc-40fc-4ecd-a1d5-63a9e7f728a2';
const team = 'b1a4e99e-2e16-42b1-b743-e7e790f80a5c';
const projectBoard = `/projects/${project}/board`;
const teamBoard = `/projects/${project}/teams/${team}/board`;
const teamMessages = `/projects/${project}/teams/${team}/messages`;

beforeAll(() => {
  Object.defineProperty(window, 'matchMedia', { configurable: true, value: (query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) });
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  window.history.replaceState(null, '', '/');
});

function showApp() {
  return render(<App initial={normalize(structuredClone(fixture), null)} session={null} />);
}

test('opens a bookmarked team view and restores it after a reload', () => {
  window.history.replaceState(null, '', teamMessages);
  const app = showApp();
  expect(within(screen.getByRole('navigation', { name: 'Breadcrumb' })).getByRole('heading').textContent).toBe('team1');
  expect(screen.getByRole('tab', { name: /Messages/ }).getAttribute('aria-selected')).toBe('true');
  app.unmount();
  showApp();
  expect(screen.getByRole('tab', { name: /Messages/ }).getAttribute('aria-selected')).toBe('true');
});

test('opens a bookmarked team view when the URL has a trailing slash', () => {
  window.history.replaceState(null, '', `${teamMessages}/`);
  showApp();
  expect(within(screen.getByRole('navigation', { name: 'Breadcrumb' })).getByRole('heading').textContent).toBe('team1');
  expect(screen.getByRole('tab', { name: /Messages/ }).getAttribute('aria-selected')).toBe('true');
});

test('navigation links update the address and browser history restores the selected view', async () => {
  showApp();
  const nav = screen.getByRole('navigation', { name: 'Projects' });
  const projectLink = within(nav).getByRole('link', { name: /^chats-test/ });
  expect(projectLink.getAttribute('href')).toBe(projectBoard);
  fireEvent.click(projectLink);
  const teamLink = within(nav).getAllByRole('link', { name: /^team1/ })[0];
  expect(teamLink.getAttribute('href')).toBe(teamBoard);
  fireEvent.click(teamLink);
  expect(window.location.pathname).toBe(teamBoard);
  const messages = screen.getByRole('tab', { name: /Messages/ });
  expect(messages.getAttribute('href')).toBe(teamMessages);
  fireEvent.click(messages);
  expect(window.location.pathname).toBe(teamMessages);
  await act(async () => { window.history.back(); });
  await waitFor(() => expect(screen.getByRole('tab', { name: /Board/ }).getAttribute('aria-selected')).toBe('true'));
  expect(window.location.pathname).toBe(teamBoard);
  await act(async () => { window.history.forward(); });
  await waitFor(() => expect(screen.getByRole('tab', { name: /Messages/ }).getAttribute('aria-selected')).toBe('true'));
});

test('switching views keeps the current search filter', () => {
  showApp();
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Projects' })).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.change(screen.getByRole('searchbox', { name: 'Search tasks' }), { target: { value: 'mailbox' } });
  fireEvent.click(screen.getByRole('tab', { name: /Team/ }));
  expect((screen.getByRole('searchbox', { name: 'Search members' }) as HTMLInputElement).value).toBe('mailbox');
});

test('browser history closes an open task panel', async () => {
  showApp();
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Projects' })).getAllByRole('link', { name: /^team1/ })[0]);
  fireEvent.click(screen.getByRole('button', { name: /^Project and team tree in the sidebar\./ }));
  expect(screen.getByRole('complementary', { name: 'Task Project and team tree in the sidebar' })).toBeTruthy();
  fireEvent.click(screen.getByRole('tab', { name: /Messages/ }));
  expect(screen.getByRole('tab', { name: /Messages/ }).getAttribute('aria-selected')).toBe('true');
  await act(async () => { window.history.back(); });
  await waitFor(() => expect(screen.getByRole('tab', { name: /Board/ }).getAttribute('aria-selected')).toBe('true'));
  await waitFor(() => expect(screen.queryByRole('complementary', { name: 'Task Project and team tree in the sidebar' })).toBeNull());
});

test('an unrecognized view shows a recoverable not-found page', () => {
  window.history.replaceState(null, '', `/projects/${project}/unknown`);
  showApp();
  expect(screen.getByRole('heading', { name: 'Page not found' })).toBeTruthy();
  fireEvent.click(within(screen.getByRole('navigation', { name: 'Projects' })).getByRole('link', { name: /^chats-test/ }));
  expect(window.location.pathname).toBe(projectBoard);
  expect(screen.getByRole('tab', { name: /Board/ }).getAttribute('aria-selected')).toBe('true');
});

test('a removed team falls back to its project without adding a history entry', async () => {
  window.history.replaceState(null, '', `/projects/${project}/teams/removed-team/messages`);
  showApp();
  await waitFor(() => expect(window.location.pathname).toBe(`/projects/${project}/messages`));
  expect(within(screen.getByRole('navigation', { name: 'Breadcrumb' })).getByRole('heading').textContent).toBe('chats-test');
  expect(screen.getByRole('tab', { name: /Messages/ }).getAttribute('aria-selected')).toBe('true');
});
});

describe("offline routes", () => {
const teamRoute = '#/projects/124f02fc-40fc-4ecd-a1d5-63a9e7f728a2/teams/b1a4e99e-2e16-42b1-b743-e7e790f80a5c/board';
const originalUrl = window.location.href;

afterEach(() => { cleanup(); jsdom.reconfigure({ url: originalUrl }); localStorage.clear(); });

test('a disconnected file snapshot can navigate, go back, and reopen a bookmarked view', async () => {
  jsdom.reconfigure({ url: 'file:///C:/Rallysmith/workspace.html' });
  expect(window.location.protocol).toBe('file:');
  window.location.hash = '/projects';
  const data = normalize(structuredClone(fixture), null);
  const app = render(<App initial={data} session={null} />);
  const nav = screen.getByRole('navigation', { name: 'Projects' });
  const team = within(nav).getAllByRole('link', { name: /^team1/ })[0];
  expect(team.getAttribute('href')).toBe(teamRoute);
  fireEvent.click(team);
  expect(window.location.hash).toBe(teamRoute);
  fireEvent.click(screen.getByRole('tab', { name: /Messages/ }));
  expect(window.location.hash).toBe(teamRoute.replace('/board', '/messages'));
  await act(async () => { window.history.back(); });
  await waitFor(() => expect(screen.getByRole('tab', { name: /Board/ }).getAttribute('aria-selected')).toBe('true'));
  app.unmount();
  render(<App initial={data} session={null} />);
  expect(within(screen.getByRole('navigation', { name: 'Breadcrumb' })).getByRole('heading').textContent).toBe('team1');
});

test('opening a task across projects in a file snapshot keeps the task panel open', async () => {
  jsdom.reconfigure({ url: 'file:///C:/Rallysmith/workspace.html#/projects' });
  render(<App initial={normalize(structuredClone(fixture), null)} session={null} />);
  fireEvent.click(within(screen.getByRole('region', { name: 'Waiting on you' })).getByRole('button', { name: /Codex wake after Windows sleep/ }));
  await waitFor(() => expect(screen.getByRole('complementary', { name: 'Task Codex wake after Windows sleep' })).toBeTruthy());
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  expect(screen.getByRole('complementary', { name: 'Task Codex wake after Windows sleep' })).toBeTruthy();
});

test('clicking the active tab in a file snapshot does not write browser history', () => {
  jsdom.reconfigure({ url: `file:///C:/Rallysmith/workspace.html${teamRoute}` });
  render(<App initial={normalize(structuredClone(fixture), null)} session={null} />);
  const replace = vi.spyOn(window.history, 'replaceState').mockImplementation(() => {});
  try {
    fireEvent.click(screen.getByRole('tab', { name: /Board/ }));
    expect(replace).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('tab', { name: /Messages/ }));
    expect(window.location.hash).toBe(teamRoute.replace('/board', '/messages'));
    fireEvent.click(screen.getByRole('tab', { name: /Messages/ }));
    expect(replace).not.toHaveBeenCalled();
  } finally {
    replace.mockRestore();
  }
});

test('a disconnected snapshot can recover from a removed team bookmark', async () => {
  jsdom.reconfigure({ url: 'file:///C:/Rallysmith/workspace.html#/projects/124f02fc-40fc-4ecd-a1d5-63a9e7f728a2/teams/removed-team/messages' });
  render(<App initial={normalize(structuredClone(fixture), null)} session={null} />);
  await waitFor(() => expect(window.location.hash).toBe('#/projects/124f02fc-40fc-4ecd-a1d5-63a9e7f728a2/messages'));
  expect(screen.getByRole('tab', { name: /Messages/ }).getAttribute('aria-selected')).toBe('true');
});
});
