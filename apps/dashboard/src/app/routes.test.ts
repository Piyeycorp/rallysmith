import type { MouseEvent } from 'react';
import { prepareLink, routePath } from './routes';

test('workspace routes encode project and team identifiers', () => {
  expect(routePath({ project: null, scope: null, tab: 'board' })).toBe('/projects');
  expect(routePath({ project: 'project / one', scope: 'team & two', tab: 'messages' }))
    .toBe('/projects/project%20%2F%20one/teams/team%20%26%20two/messages');
});

test('preparing a link leaves modified clicks and prevented navigation alone', () => {
  const action = vi.fn();
  const event = { defaultPrevented: false, button: 0, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false };
  prepareLink(event as MouseEvent<HTMLAnchorElement>, action);
  prepareLink({ ...event, ctrlKey: true } as MouseEvent<HTMLAnchorElement>, action);
  prepareLink({ ...event, defaultPrevented: true } as MouseEvent<HTMLAnchorElement>, action);
  expect(action).toHaveBeenCalledTimes(1);
});
