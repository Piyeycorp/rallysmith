import { act, renderHook } from '@testing-library/react';
import { useDashboardPreferences } from './useDashboardPreferences';

afterEach(() => { localStorage.clear(); delete document.documentElement.dataset.theme; });

test('restores and updates the saved theme and sidebar preference', () => {
  localStorage.setItem('rallysmith-theme', 'light');
  localStorage.setItem('rallysmith-sidebar', 'collapsed');
  const { result } = renderHook(() => useDashboardPreferences());

  expect(result.current.theme).toBe('light');
  expect(result.current.collapsed).toBe(true);
  expect(document.documentElement.dataset.theme).toBe('light');
  act(() => { result.current.toggleTheme(); result.current.toggleCollapsed(); });
  expect(localStorage.getItem('rallysmith-theme')).toBe('dark');
  expect(localStorage.getItem('rallysmith-sidebar')).toBe('expanded');
  expect(document.documentElement.dataset.theme).toBe('dark');
});
