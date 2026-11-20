import { act, renderHook } from '@testing-library/react';
import { useState } from 'react';
import type { BoardTask, Status } from '@/data/types';
import { fixture } from '@/fixtures/workspace.fixture';
import type { PanelState } from '@/features/tasks/types';
import { useTaskActions } from './useTaskActions';

afterEach(() => vi.unstubAllGlobals());

test('a stale task edit reports the conflict and refreshes the workspace', async () => {
  const project = fixture.projects[0];
  const team = project.teams[0];
  const task: BoardTask = { ...team.view!.tasks[0], team_label: team.team_name ?? 'Unnamed team' };
  const refresh = vi.fn(async (_force?: boolean) => {});
  const fetch = vi.fn(async () => new Response(JSON.stringify({ ok: false, code: 'revision_conflict' })));
  vi.stubGlobal('fetch', fetch);
  const busyRef = { current: { panelDirty: true, dragging: false, saving: false } };
  const { result } = renderHook(() => {
    const [, setPending] = useState<Record<string, Status>>({});
    const [, setOpenLanes] = useState<Record<string, boolean>>({});
    const [, setPanel] = useState<PanelState>(null);
    return useTaskActions({
      session: { mode: 'served', csrf: 'csrf-token' }, project, busyRef, refresh,
      setPending, setOpenLanes, setPanel, openTask: vi.fn(), toast: vi.fn(), memberName: id => id,
    });
  });

  let error: string | null = null;
  await act(async () => { error = await result.current.saveTask(task, { status: 'in_progress', notify: false }); });

  expect(error).toMatch(/changed since it was loaded/i);
  expect(refresh).toHaveBeenCalledWith(true);
  expect(busyRef.current).toMatchObject({ panelDirty: false, saving: false });
  expect(fetch).toHaveBeenCalledWith('/api/task', expect.objectContaining({
    headers: expect.objectContaining({ 'X-Rallysmith-CSRF': 'csrf-token' }),
    body: expect.stringContaining(`"expected_revision":${task.revision}`),
  }));
});
