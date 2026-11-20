import type { MouseEvent } from 'react';
export type Tab = 'board' | 'team' | 'messages' | 'activity';

export interface Nav { project: string | null; scope: string | null }
export interface Route extends Nav { tab: Tab }

export const tabs = new Set<string>(['board', 'team', 'messages', 'activity']);
export const archivedPath = '/archived';

export function routePath({ project, scope, tab }: Route): string {
  if (!project) return '/projects';
  const base = `/projects/${encodeURIComponent(project)}`;
  return `${base}${scope ? `/teams/${encodeURIComponent(scope)}` : ''}/${tab}`;
}

/** Only clear the current view when the link will navigate this window. */
export function prepareLink(event: MouseEvent<HTMLAnchorElement>, action: () => void) {
  if (!event.defaultPrevented && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) action();
}
