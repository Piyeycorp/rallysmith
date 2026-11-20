import type { Dispatch, RefObject, SetStateAction } from 'react';
import { CHIPS, SEARCH, type Filters } from '@/app/filters';
import type { Tab } from '@/app/routes';
import type { ScopeData } from '@/data/model';
import type { BoardTask } from '@/data/types';
import { useName } from '@/hooks/useName';
import { Icon } from './Icon';

interface ToolbarProps {
  tab: Tab;
  filters: Filters;
  setFilters: Dispatch<SetStateAction<Filters>>;
  scope: ScopeData;
  tasks: BoardTask[];
  searchRef: RefObject<HTMLInputElement | null>;
}

export function Toolbar({ tab, filters, setFilters, scope, tasks, searchRef }: ToolbarProps) {
  const memberName = useName();
  const known = new Map<string, string | null>();
  for (const { member } of scope.roster) if (!known.has(member.participant_id)) known.set(member.participant_id, member.display_name);
  for (const id of [...tasks.map(t => t.owner), ...scope.messages.flatMap(m => [m.sender, m.recipient])]) if (id && !known.has(id)) known.set(id, null);
  const active = Boolean(filters.text.trim() || filters.member || filters.chip[tab] !== 'all');
  return (
    <div className="toolbar">
      <label className="search">
        <Icon name="search" size={14} />
        <span className="sr-only">{SEARCH[tab]}</span>
        <input ref={searchRef} type="search" placeholder={`${SEARCH[tab]}  ( / )`} value={filters.text}
          onChange={e => { const text = e.target.value; setFilters(f => ({ ...f, text })); }} />
      </label>
      <label>
        <span className="sr-only">Filter by member</span>
        <select className="select" value={known.has(filters.member) ? filters.member : ''} onChange={e => { const member = e.target.value; setFilters(f => ({ ...f, member })); }}>
          <option value="">All members</option>
          {[...known].map(([id]) => <option key={id} value={id}>{memberName(id)}</option>)}
        </select>
      </label>
      {tab !== 'messages' && <div role="group" aria-label="Quick filters" style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
        {CHIPS[tab].map(([value, label]) => (
          <button key={value} type="button" className="chip" aria-pressed={filters.chip[tab] === value}
            onClick={() => setFilters(f => ({ ...f, chip: { ...f.chip, [tab]: value } }))}>{label}</button>
        ))}
      </div>}
      {active && (
        <button type="button" className="btn btn-ghost" onClick={() => setFilters(f => ({ ...f, text: '', member: '', chip: { ...f.chip, [tab]: 'all' } }))}>Clear filters</button>
      )}
    </div>
  );
}
