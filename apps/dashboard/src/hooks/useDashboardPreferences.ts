import { useCallback, useEffect, useState } from 'react';

const store = {
  get: (key: string) => { try { return localStorage.getItem(key); } catch { return null; } },
  set: (key: string, value: string) => { try { localStorage.setItem(key, value); } catch { /* storage unavailable */ } },
};

export function useDashboardPreferences() {
  const [collapsed, setCollapsed] = useState(() => store.get('rallysmith-sidebar') === 'collapsed');
  const [theme, setTheme] = useState<'dark' | 'light'>(() => {
    const saved = store.get('rallysmith-theme');
    if (saved === 'dark' || saved === 'light') return saved;
    try { return matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'; } catch { return 'dark'; }
  });

  useEffect(() => { document.documentElement.dataset.theme = theme; }, [theme]);
  const toggleCollapsed = useCallback(() => setCollapsed(c => { store.set('rallysmith-sidebar', c ? 'expanded' : 'collapsed'); return !c; }), []);
  const toggleTheme = useCallback(() => setTheme(t => { const next = t === 'dark' ? 'light' : 'dark'; store.set('rallysmith-theme', next); return next; }), []);
  return { collapsed, theme, toggleCollapsed, toggleTheme };
}
