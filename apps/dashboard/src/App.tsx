import { BrowserRouter, HashRouter } from 'react-router';
import { AppRoutes } from './app/AppRoutes';
import type { WorkspaceProps } from './app/types';

export function App(props: WorkspaceProps) {
  const Router = window.location.protocol === 'file:' ? HashRouter : BrowserRouter;
  return <Router useTransitions={false}><AppRoutes {...props} /></Router>;
}
