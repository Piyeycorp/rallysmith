import type { ActivityPage, Session } from './types';

export interface ApiResult {
  ok: boolean;
  code?: string;
  state?: string;
  task?: { revision: number };
  notices?: { recipient: string; state: string }[];
}

/** Writes need the session cookie (sent automatically) and the per-launch CSRF header. */
export async function post(session: Session, path: string, body: unknown): Promise<ApiResult> {
  try {
    const response = await fetch(path, {
      method: 'POST', credentials: 'same-origin', cache: 'no-store',
      headers: { 'Content-Type': 'application/json', 'X-Rallysmith-CSRF': session.csrf },
      body: JSON.stringify(body),
    });
    if (response.status === 401) return { ok: false, code: 'session_expired' };
    return await response.json() as ApiResult;
  } catch {
    return { ok: false, code: 'network' };
  }
}

export async function fetchWorkspace(): Promise<unknown> {
  const response = await fetch('/api/workspace', { credentials: 'same-origin', cache: 'no-store' });
  if (!response.ok) throw new Error('unavailable');
  return response.json();
}

export async function fetchMessageBody(project: string, message: string, signal: AbortSignal): Promise<string> {
  const response = await fetch(`/api/messages/${encodeURIComponent(project)}/${encodeURIComponent(message)}`, {
    credentials: 'same-origin', cache: 'no-store', signal,
  });
  if (!response.ok) throw new Error('Message unavailable');
  const data = await response.json() as { body?: unknown } | null;
  if (typeof data?.body !== 'string') throw new Error('Invalid message response');
  return data.body;
}

export interface ActivityQuery {
  project: string;
  team?: string | null;
  text: string;
  member: string;
  group: string;
}

export async function fetchActivity(query: ActivityQuery, cursor: string | null, signal: AbortSignal): Promise<ActivityPage> {
  const params = new URLSearchParams({ project: query.project, limit: '50', group: query.group });
  if (query.team) params.set('team', query.team);
  if (query.text) params.set('text', query.text);
  if (query.member) params.set('member', query.member);
  if (cursor) params.set('cursor', cursor);
  const response = await fetch(`/api/activity?${params}`, { credentials: 'same-origin', cache: 'no-store', signal });
  if (!response.ok) throw new Error('Activity unavailable');
  const page = await response.json() as ActivityPage;
  if (page.ok !== true || !Array.isArray(page.events) || typeof page.has_more !== 'boolean'
    || (page.next_cursor !== null && typeof page.next_cursor !== 'string')
    || page.has_more !== Boolean(page.next_cursor)
    || page.events.some(event => typeof event.kind !== 'string' || typeof event.team_id !== 'string' || typeof event.team !== 'string' || typeof event.event_key !== 'string')) {
    throw new Error('Invalid activity response');
  }
  return page;
}

/** Reads the JSON the mailer embedded in a <script type="application/json"> element. */
export function readEmbedded(id: string): unknown {
  const text = document.getElementById(id)?.textContent ?? '';
  if (!text.trim() || text.includes('<!--')) return null;
  return JSON.parse(text);
}

export function readSession(): Session | null {
  try {
    const value = readEmbedded('session') as Session | null;
    return value && value.mode === 'served' && typeof value.csrf === 'string' ? value : null;
  } catch {
    return null;
  }
}
