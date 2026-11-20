import type { Status } from '@/data/types';

export type PanelState = { kind: 'task'; key: string; preset?: Status } | { kind: 'create' } | null;

export interface TaskChange { status?: Status; owner?: string; set_blocker?: boolean; blocker?: string | null; notify: boolean }
export interface NewTask {
  team: string; task_id: string; title: string; goal: string; owner: string; scope: string;
  acceptance_criteria: string[]; status: Status; request_id: string;
}
