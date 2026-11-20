import { useCallback, type Dispatch, type SetStateAction } from 'react';
import { post } from '@/data/api';
import { ERRORS, columnLabel, taskKey } from '@/data/model';
import { taskLabel } from '@/data/names';
import type { BoardTask, Project, Session, Status } from '@/data/types';
import type { NewTask, PanelState, TaskChange } from '@/features/tasks/types';

type BusyRef = { current: { panelDirty: boolean; dragging: boolean; saving: boolean } };
type TaskActionsOptions = {
  session: Session | null;
  project: Project | null;
  busyRef: BusyRef;
  refresh: (force?: boolean) => Promise<void>;
  setPending: Dispatch<SetStateAction<Record<string, Status>>>;
  setOpenLanes: Dispatch<SetStateAction<Record<string, boolean>>>;
  setPanel: Dispatch<SetStateAction<PanelState>>;
  openTask: (project: string, task: { team_id: string; task_id: string }, preset?: Status) => void;
  toast: (text: string, tone?: 'bad') => void;
  memberName: (id: string) => string;
};

export function useTaskActions({ session, project, busyRef, refresh, setPending, setOpenLanes, setPanel, openTask, toast, memberName }: TaskActionsOptions) {
  const afterWrite = useCallback(async () => {
    busyRef.current.saving = false;
    await refresh(true);
    setPending({});
  }, [refresh]);

  const moveTask = useCallback(async (task: BoardTask, status: Status) => {
    if (!session || !project || task.status === status) return;
    if (status === 'deferred' && !task.blocker) { openTask(project.project_id, task, 'deferred'); return; }
    const key = taskKey(task);
    setPending(p => ({ ...p, [key]: status }));
    setOpenLanes(o => ({ ...o, [status]: true }));
    busyRef.current.saving = true;
    const result = await post(session, '/api/task', { project: project.project_id, team: task.team_id, task_id: task.task_id, expected_revision: task.revision, status });
    if (result.ok) toast(`Moved ${taskLabel(task)} to ${columnLabel(status)}.`);
    else {
      setPending(p => { const next = { ...p }; delete next[key]; return next; });
      toast(ERRORS[result.code ?? ''] ?? 'Move could not be confirmed. Refresh the workspace before retrying.', 'bad');
    }
    await afterWrite();
  }, [session, project, openTask, toast, afterWrite]);

  const saveTask = useCallback(async (task: BoardTask, change: TaskChange): Promise<string | null> => {
    if (!session || !project) return ERRORS.session_expired;
    busyRef.current.saving = true;
    const result = await post(session, '/api/task', { project: project.project_id, team: task.team_id, task_id: task.task_id, expected_revision: task.revision, ...change });
    if (result.ok) {
      if (change.status) setOpenLanes(o => ({ ...o, [change.status!]: true }));
      const notices = result.notices ?? [];
      const stored = notices.filter(n => n.state === 'stored').map(n => memberName(n.recipient));
      const skipped = notices.filter(n => n.state !== 'stored').map(n => memberName(n.recipient));
      toast(`Saved ${taskLabel(task)} (revision ${result.task?.revision ?? '?'}).`
        + (stored.length ? ` Notice stored for ${stored.join(', ')}; not yet read.` : '')
        + (skipped.length ? ` No notice for ${skipped.join(', ')}: owner grant revoked.` : ''));
      busyRef.current.panelDirty = false;
      await afterWrite();
      return null;
    }
    busyRef.current.saving = false;
    if (result.code === 'revision_conflict') { busyRef.current.panelDirty = false; await afterWrite(); }
    return ERRORS[result.code ?? ''] ?? `The change was not saved (${result.code ?? 'unknown error'}).`;
  }, [session, project, toast, afterWrite, memberName]);

  const createTask = useCallback(async (payload: NewTask): Promise<string | null> => {
    if (!session || !project) return ERRORS.session_expired;
    busyRef.current.saving = true;
    const result = await post(session, '/api/task/create', { project: project.project_id, ...payload });
    if (result.ok) {
      setOpenLanes(o => ({ ...o, [payload.status]: true }));
      toast(`Created ${taskLabel(payload)} in ${columnLabel(payload.status)}.`);
      busyRef.current.panelDirty = false;
      setPanel({ kind: 'task', key: `${payload.team}/${payload.task_id}` });
      await afterWrite();
      return null;
    }
    busyRef.current.saving = false;
    if (result.code === 'revision_conflict') return 'That task already exists in this team. Refresh before retrying.';
    if (result.code === 'network') return 'Creation could not be confirmed. Retry without changing the fields to avoid a duplicate.';
    return ERRORS[result.code ?? ''] ?? `The task was not created (${result.code ?? 'unknown error'}).`;
  }, [session, project, toast, afterWrite]);

  return { moveTask, saveTask, createTask };
}
