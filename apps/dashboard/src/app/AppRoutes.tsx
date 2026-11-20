import { matchRoutes, Route, Routes, useLocation, useOutletContext } from 'react-router';
import type { ReactNode } from 'react';
import { WorkspacePage } from './WorkspacePage';
import { archivedPath } from './routes';
import type { RouteKind, WorkspaceProps } from './types';

const workspaceRoutes = [
  { path: '/', kind: 'initial' },
  { path: '/projects', kind: 'overview' },
  { path: archivedPath, kind: 'archived' },
  { path: '/projects/:projectId/:tab', kind: 'project' },
  { path: '/projects/:projectId/teams/:teamId/:tab', kind: 'team' },
  { path: '*', kind: 'invalid' },
] satisfies { path: string; kind: RouteKind }[];

function WorkspaceContent() {
  return useOutletContext<ReactNode>();
}

export function AppRoutes(props: WorkspaceProps) {
  const kind = matchRoutes(workspaceRoutes, useLocation())?.[0].route.kind ?? 'invalid';
  return (
    <Routes>
      <Route element={<WorkspacePage {...props} kind={kind} />}>
        {workspaceRoutes.map(({ path }) => <Route key={path} path={path} element={<WorkspaceContent />} />)}
      </Route>
    </Routes>
  );
}
