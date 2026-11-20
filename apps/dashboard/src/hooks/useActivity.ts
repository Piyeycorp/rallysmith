import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { fetchActivity, type ActivityQuery } from '@/data/api';
import type { ActivityItem } from '@/data/types';

export interface ActivityState {
  available: boolean;
  events: ActivityItem[];
  ready: boolean;
  loading: boolean;
  hasMore: boolean;
  error: string | null;
  loadMore: () => void;
  retry: () => void;
}
type View = Omit<ActivityState, 'loadMore' | 'retry' | 'available'> & { key: string };
const identity = (event: ActivityItem) => `${event.team_id}/${event.event_key}`;

/** One request generation per scope/filter. Older pages survive a refresh of the head. */
export function useActivity(query: ActivityQuery | null, active: boolean, refreshToken: number): ActivityState {
  const key = JSON.stringify(query);
  const stableQuery = useMemo(() => JSON.parse(key) as ActivityQuery | null, [key]);
  const [view, setView] = useState<View>({ key: '', events: [], ready: false, loading: false, hasMore: false, error: null });
  const current = useRef<{ more: () => void; retry: () => void; refresh: () => void } | null>(null);

  useEffect(() => {
    if (!stableQuery || !active) { current.current = null; return; }
    const controller = new AbortController();
    let disposed = false, inFlight = false, ready = false, loading = false;
    let cursor: string | null = null, headCursor: string | null = null;
    let headBoundary = '';
    let events: ActivityItem[] = [], error: string | null = null;
    let retry: () => Promise<void> = async () => {};
    const publish = () => {
      if (!disposed) setView({ key, events, ready, loading, hasMore: Boolean(cursor || headCursor), error });
    };
    const merge = (incoming: ActivityItem[]) => {
      const items = new Map(events.map(event => [identity(event), event]));
      for (const event of incoming) items.set(identity(event), event);
      events = [...items.values()].sort((a, b) => String(b.at ?? '').localeCompare(String(a.at ?? '')) || identity(a).localeCompare(identity(b)));
    };
    const run = async (work: () => Promise<void>, isRefresh: boolean) => {
      if (disposed || inFlight) return;
      inFlight = true; loading = !isRefresh; error = null; retry = () => run(work, isRefresh); publish();
      try { await work(); }
      catch { if (!disposed) error = 'Activity could not be loaded. Your existing activity is still shown.'; }
      finally { inFlight = false; loading = false; publish(); }
    };
    const older = async () => {
      const page = await fetchActivity(stableQuery, cursor, controller.signal);
      if (disposed) return;
      merge(page.events); cursor = page.next_cursor; ready = true;
    };
    const head = async () => {
      if (!ready || !events.length) { await older(); return; }
      if (!headCursor) headBoundary = String(events[0].at ?? '');
      const known = new Set(events.map(identity));
      // Keep automatic refresh work bounded. A large burst continues next refresh or Load more.
      for (let pages = 0; pages < 5; pages++) {
        const page = await fetchActivity(stableQuery, headCursor, controller.signal);
        if (disposed) return;
        // Equal-time inserts can sort below known rows. Finish that entire boundary
        // before stopping, since UUID/source tie breakers are not insertion ranks.
        const overlaps = page.events.some(event => known.has(identity(event)) && String(event.at ?? '') < headBoundary);
        merge(page.events);
        headCursor = overlaps ? null : page.next_cursor;
        publish();
        if (!headCursor) break;
      }
    };
    current.current = {
      more: () => { if (!ready || cursor || headCursor) void run(headCursor ? head : older, false); },
      retry: () => { void retry(); },
      refresh: () => { void run(head, true); },
    };
    publish();
    void run(older, false);
    return () => { disposed = true; controller.abort(); current.current = null; };
  }, [key, stableQuery, active]);

  useEffect(() => { if (active) current.current?.refresh(); }, [refreshToken, active]);
  const loadMore = useCallback(() => current.current?.more(), []);
  const retry = useCallback(() => current.current?.retry(), []);
  return { ...(view.key === key ? view : { events: [], ready: false, loading: active, hasMore: false, error: null }),
    loading: active && view.key === key && view.loading, available: active, loadMore, retry };
}
