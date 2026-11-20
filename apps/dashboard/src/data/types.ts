// Shapes of the v0.8 runtime contract as the UI reads them. Every string here comes from
// agents or the mailbox and is untrusted: render it as text only, never as HTML.

export type Status = 'backlog' | 'todo' | 'in_progress' | 'in_review' | 'done' | 'deferred';

export interface EvidenceRef {
  kind: string;
  id: string;
  candidate?: string | null;
  content_sha256?: string | null;
}

export interface Task {
  task_id: string;
  team_id: string;
  revision: number;
  status: Status;
  title: string;
  goal: string;
  scope: string;
  owner: string;
  reported_by: string;
  reported_via?: string | null;
  acceptance_criteria?: string[];
  blocker?: string | null;
  candidate?: string | null;
  evidence?: EvidenceRef[];
  hidden_evidence_count?: number;
  updated_at?: string | null;
}

export interface Member {
  participant_id: string;
  display_name: string;
  provider?: string | null;
  role?: string | null;
  required?: boolean;
  chat_state?: string | null;
  host_chat_id?: string | null;
  binding_generation?: number | null;
  observed_at?: string | null;
  note?: string | null;
}

export interface MemberStatus {
  participant_id: string;
  state: string;
  rules_state?: string | null;
}

export interface TeamStatus {
  ready_for_assignment: boolean;
  members?: MemberStatus[];
}

export interface Message {
  message_id: string;
  sender: string;
  recipient: string;
  kind?: string | null;
  state: string;
  stored_at?: string | null;
  receipt_at?: string | null;
  acknowledged_at?: string | null;
  team_ids?: string[];
}

export interface ActivityEvent {
  kind: string;
  event_key?: string;
  state?: string | null;
  actor?: string | null;
  recipient?: string | null;
  id?: string | null;
  task_id?: string | null;
  at?: string | null;
  source?: string | null;
  code?: string | null;
  revision?: number | null;
}

export interface ActivityItem extends ActivityEvent { team_id: string; team: string; event_key: string }
export interface ActivityPage {
  ok: true;
  events: ActivityItem[];
  next_cursor: string | null;
  has_more: boolean;
}

export interface Artifact {
  artifact_id: string;
  candidate: string;
  producer: string;
  recipient: string;
  content_sha256: string;
}

export interface RuntimeView {
  contract_version: '0.8';
  project_id: string;
  project_name?: string | null;
  team_id: string;
  team_name?: string | null;
  viewer?: string;
  read_only: true;
  freshness: { generated_at?: string | null };
  team_status?: TeamStatus | null;
  roster: Member[];
  tasks: Task[];
  messages?: Message[];
  artifacts?: Artifact[];
  activity: ActivityEvent[];
  limits?: Record<string, boolean>;
  limitations?: string[];
}

export interface TeamEntry {
  team_id: string;
  team_name?: string | null;
  state: 'available' | string;
  code?: string;
  view?: RuntimeView;
}

export interface Project {
  project_id: string;
  project_name?: string | null;
  state: string;
  teams_truncated?: boolean;
  teams: TeamEntry[];
  messages: Message[];
  member_names?: Record<string, string>;
}

export interface ArchiveEntry {
  project_id: string;
  project_name: string;
  team_id: string | null;
  team_name: string | null;
}

export interface Workspace {
  kind: 'workspace';
  single?: boolean;
  viewer?: string;
  mode?: string;
  read_only?: boolean;
  generated_at?: string;
  projects: Project[];
  archives?: ArchiveEntry[];
  limits?: Record<string, boolean>;
  limitations?: string[];
}

export interface Session {
  mode: 'served';
  csrf: string;
}

/** A task merged into a project or team board, with the team it came from. */
export interface BoardTask extends Task {
  team_label: string;
}

export interface AvailableTeam extends TeamEntry {
  view: RuntimeView;
}
