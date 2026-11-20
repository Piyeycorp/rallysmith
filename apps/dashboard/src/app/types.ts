import type { Session, Workspace } from '@/data/types';

export type WorkspaceProps = {
  initial: Workspace;
  session: Session | null;
  previewMessageBodies?: ReadonlyMap<string, string>;
};
export type RouteKind = 'initial' | 'overview' | 'archived' | 'project' | 'team' | 'invalid';
