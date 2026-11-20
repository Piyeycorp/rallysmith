import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useLocation, useNavigate, useNavigationType, useParams } from 'react-router';
import { routePath, tabs, type Nav, type Route, type Tab } from '@/app/routes';
import type { RouteKind } from '@/app/types';
import { availableTeams } from '@/data/model';
import type { Project } from '@/data/types';

export function useWorkspaceNavigation(kind: RouteKind, projects: Project[]) {
  const params = useParams();
  const location = useLocation();
  const navigationType = useNavigationType();
  const routerNavigate = useNavigate();
  const navigationRef = useRef({ pathname: location.pathname, navigate: routerNavigate });
  useLayoutEffect(() => { navigationRef.current = { pathname: location.pathname, navigate: routerNavigate }; }, [location.pathname, routerNavigate]);

  const [initialNav] = useState<Nav>(() => projects.length > 1
    ? { project: null, scope: null }
    : { project: (projects.find(p => availableTeams(p).length) ?? projects[0])?.project_id ?? null, scope: null });
  const route: Route | null = kind === 'initial' ? { ...initialNav, tab: 'board' }
    : (kind === 'overview' || kind === 'archived') ? { project: null, scope: null, tab: 'board' }
      : (kind === 'project' || kind === 'team') && params.projectId && params.tab && tabs.has(params.tab)
        ? { project: params.projectId, scope: params.teamId ?? null, tab: params.tab as Tab }
        : null;
  const navigate = useCallback((next: Route, replace = false) => {
    const path = routePath(next);
    const current = navigationRef.current;
    if (current.pathname === path) return;
    try {
      current.navigate(path, { replace });
    } catch (error) {
      // File URL environments may reject history.replaceState; a hash replacement stays in the snapshot.
      if (replace && window.location.protocol === 'file:' && error instanceof DOMException && error.name === 'SecurityError') {
        window.location.replace(`#${path}`);
      } else throw error;
    }
  }, []);
  const nav: Nav = route ?? { project: null, scope: null };
  const navRef = useRef(nav);
  useLayoutEffect(() => { navRef.current = nav; }, [nav.project, nav.scope]);
  const tab: Tab = route?.tab ?? 'board';
  const project = nav.project ? projects.find(p => p.project_id === nav.project) ?? null : null;

  // A refresh can remove the open project or team; fall back rather than show an empty board.
  useEffect(() => {
    if (nav.project && !project) navigate({ project: null, scope: null, tab }, true);
    else if (project && nav.scope && !project.teams.some(t => t.team_id === nav.scope)) navigate({ project: project.project_id, scope: null, tab }, true);
  }, [nav.project, nav.scope, project, tab, navigate]);

  return { route, nav, navRef, tab, project, navigate, location, navigationType };
}
