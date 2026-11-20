import { useCallback, useEffect, useRef, useState } from 'react';
import { fetchWorkspace } from '@/data/api';
import { availableTeams, eventKey, normalize } from '@/data/model';
import { teamLabel } from '@/data/names';
import type { ActivityEvent, Session, Workspace } from '@/data/types';

export interface LiveEvent extends ActivityEvent { team: string; team_id: string; project: string }

export interface WorkspaceState {
  data: Workspace;
  lastRead: number;
  lastError: boolean;
  stopped: boolean;
  /** Events that appeared since the previous read, newest first. */
  fresh: LiveEvent[];
}

const REFRESH_MS = 15000;

const allEvents = (data: Workspace): LiveEvent[] =>
  data.projects.flatMap(p => availableTeams(p).flatMap(t =>
    t.view.activity.map(e => ({ ...e, team: teamLabel(t), team_id: t.team_id, project: p.project_id }))));

/**
 * Holds the workspace and rereads it while the local app runs. `busy()` lets editors and
 * drags hold refreshes so a reread never replaces what the owner is in the middle of.
 */
export function useWorkspace(initial: Workspace, session: Session | null, busy: () => boolean) {
  const [state, setState] = useState<WorkspaceState>({ data: initial, lastRead: Date.now(), lastError: false, stopped: false, fresh: [] });
  const generation = useRef(0);
  const known = useRef(new Set(allEvents(initial).map(eventKey)));
  const stoppedRef = useRef(false);

  const refresh = useCallback(async (force = false) => {
    if (!session || stoppedRef.current || (!force && busy())) return;
    const mine = ++generation.current;
    try {
      const next = normalize(await fetchWorkspace(), session);
      if (mine !== generation.current || stoppedRef.current) return;
      const events = allEvents(next);
      const fresh = events.filter(e => !known.current.has(eventKey(e)))
        .sort((a, b) => String(b.at ?? '').localeCompare(String(a.at ?? '')));
      known.current = new Set(events.map(eventKey));
      setState(s => ({ ...s, data: next, lastRead: Date.now(), lastError: false, fresh }));
    } catch {
      if (mine === generation.current && !stoppedRef.current) setState(s => ({ ...s, lastError: true }));
    }
  }, [session, busy]);

  useEffect(() => {
    if (!session) return;
    const timer = setInterval(() => { void refresh(false); }, REFRESH_MS);
    return () => clearInterval(timer);
  }, [session, refresh]);

  const markStopped = useCallback(() => { stoppedRef.current = true; setState(s => ({ ...s, stopped: true })); }, []);
  return { ...state, refresh, markStopped };
}
