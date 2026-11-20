import { useEffect, useRef } from 'react';
import { KINDS, KIND_GROUPS, parseDate, pretty } from '@/data/model';
import type { ActivityEvent, Artifact } from '@/data/types';
import { matchesMember, matchesText, type Filters } from '@/app/filters';
import { useName } from '@/hooks/useName';
import { useText } from '@/hooks/useText';
import { Button } from '@/components/ui/button';
import type { ActivityState } from '@/hooks/useActivity';

export function ActivityTab({ events, artifacts, multiTeam, filters, page, truncated }: {
  events: (ActivityEvent & { team: string; team_id?: string })[]; artifacts: Artifact[]; multiTeam: boolean;
  filters: Filters; page?: ActivityState; truncated?: boolean;
}) {
  const name = useName();
  const text = useText();
  const chip = filters.chip.activity;
  const shown = page ? events : events.filter(e => matchesText(filters, e.kind, KINDS[e.kind], text(e.state), name(e.actor ?? ''), name(e.recipient ?? ''), e.task_id ? text(e.task_id, 'Task unavailable') : '', e.source, e.code, e.team)
    && matchesMember(filters, e.actor, e.recipient)
    && (chip === 'all' || (KIND_GROUPS[e.kind] ?? 'other') === chip));
  const days: { label: string; items: typeof shown }[] = [];
  const more = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!page?.available || !page.hasMore || page.loading || page.error || !more.current || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(entries => { if (entries.some(entry => entry.isIntersecting)) page.loadMore(); },
      { root: more.current.closest('.content'), rootMargin: '150px' });
    observer.observe(more.current);
    return () => observer.disconnect();
  }, [page?.available, page?.hasMore, page?.loading, page?.error, page?.loadMore]);
  for (const e of shown) {
    const date = parseDate(e.at);
    const label = date ? date.toLocaleDateString(undefined, { weekday: 'short', year: 'numeric', month: 'short', day: 'numeric' }) : 'Time not recorded';
    if (days.at(-1)?.label !== label) days.push({ label, items: [] });
    days.at(-1)!.items.push(e);
  }
  return (
    <div className="list-page">
      {truncated && <span role="note" title="This exported snapshot contains recent activity only. Open the live app to browse earlier entries." aria-label="Activity snapshot contains only recent entries">ⓘ</span>}
      {!shown.length && (!page || page.ready) && !page?.loading && !page?.error && <p className="empty">{events.length ? 'No matching activity.' : 'No authorized activity recorded.'}</p>}
      {page?.loading && <p role="status">Loading activity…</p>}
      {days.map(day => (
        <section key={day.label}>
          <h3 className="day">{day.label}</h3>
          <ol style={{ listStyle: 'none', margin: 0, padding: 0 }}>
            {day.items.map((e, i) => {
              const date = parseDate(e.at);
              return (
                <li key={`${e.team_id ?? e.team}/${e.event_key ?? `${e.kind}/${e.id ?? i}/${e.state}/${e.at}/${e.revision ?? ''}`}`} className="event">
                  <time dateTime={date ? e.at! : undefined}>{date ? date.toLocaleTimeString() : e.at ? 'Invalid recorded time' : 'Event time unavailable'}</time>
                  <div>
                    <strong>{KINDS[e.kind] ?? text(pretty(e.kind))}</strong>{e.state ? <span className="filter-note"> · {text(pretty(e.state))}</span> : null}
                    <p>{[e.actor ? name(e.actor) : null, e.recipient ? `→ ${name(e.recipient)}` : null, e.task_id ? text(e.task_id, 'Task unavailable') : null, multiTeam ? text(e.team, 'Unnamed team') : null].filter(Boolean).join(' · ')}</p>
                    {e.code && <p>{text(pretty(e.code))}</p>}
                    <p>Source: {pretty(e.source)}{e.revision ? ` · revision ${e.revision}` : ''}</p>
                  </div>
                </li>
              );
            })}
          </ol>
        </section>
      ))}
      {page && <div ref={more} aria-label="Activity pagination">
        {!page.available && <p className="filter-note" role="status">The app has stopped. Loaded activity is read-only.</p>}
        {page.available && page.error && <><p role="status">{page.error}</p><Button variant="secondary" type="button" className="btn font-normal leading-[1.45]" onClick={page.retry}>Retry activity</Button></>}
        {page.available && !page.error && page.hasMore && <Button variant="secondary" type="button" className="btn font-normal leading-[1.45]" disabled={page.loading} onClick={page.loadMore}>Load more activity</Button>}
        {page.available && page.ready && !page.hasMore && !page.error && <p className="filter-note" role="status">All matching activity loaded.</p>}
      </div>}
      <section className="row-card" style={{ marginTop: 12 }}>
        <p className="section-title">Authorized artifact references</p>
        {!artifacts.length && <p className="filter-note" style={{ margin: 0 }}>No authorized artifacts recorded.</p>}
        {artifacts.map(a => (
          <div key={a.artifact_id} style={{ fontSize: 13 }}>
            <strong>Evidence artifact · {text(a.candidate, 'Candidate recorded')}</strong>
            <div className="filter-note">{name(a.producer)} → {name(a.recipient)}</div>
          </div>
        ))}
      </section>
    </div>
  );
}
