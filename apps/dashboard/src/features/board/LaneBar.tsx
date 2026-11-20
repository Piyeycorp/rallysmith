import { COLUMNS } from '@/data/model';

export const laneColor = (status: string) => `var(--s-${status})`;

/** Proportion of tasks in each lane, in lane order. */
export function LaneBar({ counts, width }: { counts: Record<string, number>; width?: string }) {
  const parts = COLUMNS.map(c => ({ id: c.id, n: counts[c.id] ?? 0, color: laneColor(c.id) })).filter(p => p.n > 0);
  return (
    <span className="lanebar" style={width ? { width } : undefined} aria-hidden="true">
      {parts.length ? parts.map((p, i) => <span key={i} style={{ flex: `${p.n} 1 0`, background: p.color }} />)
        : <span style={{ flex: 1, background: 'var(--line-2)' }} />}
    </span>
  );
}
