import type { Tab } from './routes';

export interface Filters { text: string; member: string; chip: Record<Tab, string> }

export const CHIPS: Record<Tab, [string, string][]> = {
  board: [['all', 'All tasks'], ['blocked', 'Blocked only'], ['evidence', 'Has evidence']],
  team: [['all', 'Everyone'], ['not_ready', 'Not ready'], ['required', 'Required']],
  messages: [['all', 'All'], ['unacknowledged', 'Not acknowledged'], ['stored', 'Stored'], ['received', 'Received'], ['acknowledged', 'Acknowledged']],
  activity: [['all', 'All events'], ['tasks', 'Tasks'], ['messages', 'Messages'], ['team', 'Team']],
};
export const SEARCH: Record<Tab, string> = { board: 'Search tasks', team: 'Search members', messages: 'Search messages', activity: 'Search activity' };

export const matchesText = (filters: Filters, ...values: unknown[]) => {
  const query = filters.text.trim().toLowerCase();
  return !query || values.filter(Boolean).join(' ').toLowerCase().includes(query);
};
export const matchesMember = (filters: Filters, ...ids: (string | null | undefined)[]) => !filters.member || ids.includes(filters.member);
