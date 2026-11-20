import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { Icon } from '@/components/Icon';
import { Input } from '@/components/ui/input';

export interface Command {
  group: 'Go to' | 'Tasks' | 'Actions';
  label: string;
  hint?: string;
  dot?: string;
  keywords?: string;
  run: () => void;
}

const LIMIT = { 'Go to': 8, Tasks: 12, Actions: 6 } as const;

/** Ctrl+K: one box to jump to any project, team or task, or run an action. */
export function Palette({ commands, onClose }: { commands: Command[]; onClose: () => void }) {
  const [query, setQuery] = useState('');
  const [index, setIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const previous = useRef<Element | null>(null);

  useEffect(() => {
    previous.current = document.activeElement;
    input.current?.focus();
    return () => { (previous.current as HTMLElement | null)?.focus?.(); };
  }, []);

  const results = useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    const hits = commands.filter(c => {
      const hay = `${c.label} ${c.keywords ?? ''} ${c.hint ?? ''}`.toLowerCase();
      return words.every(w => hay.includes(w));
    });
    const out: Command[] = [];
    for (const group of ['Tasks', 'Go to', 'Actions'] as const) {
      // Without a query, lead with places; tasks appear once the owner types.
      if (!words.length && group === 'Tasks') continue;
      out.push(...hits.filter(c => c.group === group).slice(0, LIMIT[group]));
    }
    return out;
  }, [commands, query]);

  useEffect(() => { setIndex(0); }, [query]);
  useEffect(() => { list.current?.querySelector(`[data-index="${index}"]`)?.scrollIntoView?.({ block: 'nearest' }); }, [index]);

  const run = (command?: Command) => { if (!command) return; onClose(); command.run(); };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Escape') { event.preventDefault(); onClose(); }
    else if (event.key === 'ArrowDown') { event.preventDefault(); setIndex(i => Math.min(results.length - 1, i + 1)); }
    else if (event.key === 'ArrowUp') { event.preventDefault(); setIndex(i => Math.max(0, i - 1)); }
    else if (event.key === 'Enter') { event.preventDefault(); run(results[index]); }
    else if (event.key === 'Tab') event.preventDefault();
  };

  let lastGroup = '';
  return (
    <div className="scrim" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="palette" role="dialog" aria-modal="true" aria-label="Jump to" onKeyDown={onKeyDown}>
        <label className="palette-input">
          <Icon name="search" size={18} />
          <span className="sr-only">Search projects, teams, tasks and actions</span>
          <Input className="px-[2px] py-px leading-[1.45] placeholder:text-[revert] focus-visible:ring-0" ref={input} type="text" role="combobox" aria-expanded="true" aria-controls="palette-results"
            aria-activedescendant={results[index] ? `palette-${index}` : undefined}
            placeholder="Search projects, teams, tasks or actions…" value={query} onChange={e => setQuery(e.target.value)} />
          <kbd>Esc</kbd>
        </label>
        <div className="palette-list" id="palette-results" role="listbox" ref={list} aria-label="Results">
          {!results.length && <p className="filter-note" style={{ padding: '12px 10px', margin: 0 }}>No matches.</p>}
          {results.map((c, i) => {
            const header = c.group !== lastGroup ? <div className="palette-group" role="presentation">{c.group}</div> : null;
            lastGroup = c.group;
            return (
              <div key={`${c.group}:${c.label}:${i}`} role="presentation">
                {header}
                <button type="button" id={`palette-${i}`} role="option" className="palette-item" data-index={i} aria-selected={i === index}
                  tabIndex={-1} onMouseEnter={() => setIndex(i)} onClick={() => run(c)}>
                  {c.dot && <span className="lane-dot" style={{ background: c.dot }} />}
                  <span className="label">{c.label}</span>
                  {c.hint && <span className="hint">{c.hint}</span>}
                </button>
              </div>
            );
          })}
        </div>
        <div className="palette-foot"><span>↑ ↓ to move</span><span>Enter to open</span><span>Esc to close</span></div>
      </div>
    </div>
  );
}
