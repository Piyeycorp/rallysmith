import { act, renderHook } from '@testing-library/react';
import type { PropsWithChildren } from 'react';
import { MemoryRouter } from 'react-router';
import { fixture } from '@/fixtures/workspace.fixture';
import { useWorkspaceNavigation } from './useWorkspaceNavigation';

test('workspace navigation opens the requested project view', () => {
  const wrapper = ({ children }: PropsWithChildren) => <MemoryRouter initialEntries={['/projects']}>{children}</MemoryRouter>;
  const { result } = renderHook(() => useWorkspaceNavigation('overview', fixture.projects), { wrapper });
  const project = fixture.projects[0].project_id;

  act(() => result.current.navigate({ project, scope: null, tab: 'messages' }));

  expect(result.current.location.pathname).toBe(`/projects/${project}/messages`);
});
