import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Icon } from '@/components/Icon';
import { fetchMessageBody } from '@/data/api';
import { formatTime, pretty } from '@/data/model';
import type { Message } from '@/data/types';
import { CHIPS, matchesMember, matchesText, type Filters } from '@/app/filters';
import { useName } from '@/hooks/useName';
import { Button } from '@/components/ui/button';
import { MessageBreakdown, messageCountLabel, type MessageDirection, type MessageDrill } from './MessageBreakdown';

const MESSAGE_VIEWS = [['sender', 'By sender'], ['recipient', 'By recipient'], ['list', 'Message list']] as const;
type MessageView = MessageDirection | 'list';

export function MessagesTab({ project, memberIds, messages, live, filters, onStatusChange, previewBodies }: {
  project: string; memberIds: readonly string[]; messages: Message[]; live: boolean; filters: Filters;
  previewBodies?: ReadonlyMap<string, string>;
  onStatusChange: (status: string) => void;
}) {
  const name = useName();
  const [view, setView] = useState<MessageView>('sender');
  const [members, setMembers] = useState<Record<MessageDirection, string>>({ recipient: '', sender: '' });
  const [pendingOnly, setPendingOnly] = useState({ members: false, routes: false });
  const [drill, setDrill] = useState<(MessageDrill & { fromView: MessageDirection }) | null>(null);
  const focusTarget = useRef<'results' | 'member' | null>(null);
  const resultsRef = useRef<HTMLHeadingElement>(null);
  const selectedRef = useRef<HTMLButtonElement>(null);
  const [selectedRoute, setRoute] = useState('');
  const [pagination, setPagination] = useState({ key: '', page: 0 });
  const base = messages.filter(m => matchesText(filters, name(m.sender), name(m.recipient), m.kind, m.state)
    && matchesMember(filters, m.sender, m.recipient));
  const routes = new Map<string, number>();
  for (const m of messages) routes.set(`${m.sender}>${m.recipient}`, (routes.get(`${m.sender}>${m.recipient}`) ?? 0) + 1);
  const route = routes.has(selectedRoute) ? selectedRoute : '';
  const chip = filters.chip.messages;
  const pageKey = JSON.stringify([filters.text, filters.member, drill ?? [chip, route]]);
  const shown = base.filter(m => drill
    ? drill.sender === m.sender && drill.recipient === m.recipient
      && (drill.status === 'all' || m.state === drill.status)
    : (chip === 'all' || (chip === 'unacknowledged' ? !m.acknowledged_at : m.state === chip))
      && (!route || `${m.sender}>${m.recipient}` === route));
  const pageCount = Math.max(1, Math.ceil(shown.length / 50));
  const page = pagination.key === pageKey ? Math.min(pagination.page, pageCount - 1) : 0;
  const counts = { stored: 0, received: 0, acknowledged: 0 } as Record<string, number>;
  for (const m of messages) if (m.state in counts) counts[m.state] += 1;

  useLayoutEffect(() => {
    if (focusTarget.current === 'results') resultsRef.current?.focus();
    if (focusTarget.current === 'member') selectedRef.current?.focus();
    focusTarget.current = null;
  }, [view, drill]);

  return (
    <div className="list-page messages-page">
      <div className="message-list-toolbar">
        <div className="message-views" role="group" aria-label="Message views">
          {MESSAGE_VIEWS.map(([id, label]) => (
            <button key={id} type="button" aria-pressed={view === id}
              onClick={() => { setView(id); setDrill(null); }}>{label}</button>
          ))}
        </div>
        <p className="filter-note">
          {messages.length} {messages.length === 1 ? 'message' : 'messages'} {live ? 'recorded' : 'in this snapshot'}
          {messages.length > 0 && <> · <span className="message-pending-count">{counts.stored + counts.received} pending</span> · {counts.acknowledged} acknowledged</>}
        </p>
      </div>
      {view !== 'list' ? (
        <MessageBreakdown direction={view} memberIds={memberIds} messages={base} member={members[view]} selectedRef={selectedRef}
          pendingOnly={pendingOnly} onPendingOnlyChange={setPendingOnly}
          onSelect={id => setMembers(previous => ({ ...previous, [view]: id }))}
          onView={filter => {
            focusTarget.current = 'results';
            setDrill({ ...filter, fromView: view });
            setView('list');
          }} />
      ) : <>
        {drill ? (
          <div className="message-list-toolbar message-results">
            <div>
              <h2 tabIndex={-1} ref={resultsRef}>{name(drill.sender)} → {name(drill.recipient)}</h2>
              <p className="filter-note">{messageCountLabel(shown.length, drill.status)}</p>
            </div>
            <button className="message-action" type="button" onClick={() => {
              focusTarget.current = 'member';
              setView(drill.fromView);
              setDrill(null);
            }}><Icon name="chevronLeft" size={14} />Back to {drill.fromView === 'recipient' ? 'recipients' : 'senders'}</button>
          </div>
        ) : (
          <div className="message-list-toolbar">
            <div className="message-status-filters" role="group" aria-label="Delivery status">
              {CHIPS.messages.map(([value, label]) => (
                <button key={value} type="button" className="chip" aria-pressed={chip === value}
                  onClick={() => onStatusChange(value)}>{label}</button>
              ))}
            </div>
            {(routes.size > 1 || route) && (
              <label className="message-route">
                <span className="filter-note">Route</span>
                <select className="select" value={route} onChange={event => setRoute(event.target.value)}>
                  <option value="">All routes ({routes.size})</option>
                  {[...routes].sort((a, b) => b[1] - a[1]).map(([key, count]) => {
                    const [from, to] = key.split('>');
                    return <option key={key} value={key}>{name(from)} → {name(to)} · {count}</option>;
                  })}
                </select>
              </label>
            )}
          </div>
        )}
        {!shown.length && <p className="empty">{messages.length ? 'No matching messages.' : 'No authorized messages in this snapshot.'}</p>}
        {shown.length > 50 && (
          <nav aria-label="Message pages" style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
            <Button variant="secondary" type="button" className="btn font-normal leading-[1.45]" disabled={page === 0} onClick={() => setPagination({ key: pageKey, page: page - 1 })}>Previous messages</Button>
            <span aria-live="polite">{page * 50 + 1}–{Math.min((page + 1) * 50, shown.length)} of {shown.length}</span>
            <Button variant="secondary" type="button" className="btn font-normal leading-[1.45]" disabled={page + 1 === pageCount} onClick={() => setPagination({ key: pageKey, page: page + 1 })}>Next messages</Button>
          </nav>
        )}
        {shown.slice(page * 50, (page + 1) * 50).map(m => (
          <MessageRow key={m.message_id} message={m} project={project} live={live} previewBody={previewBodies?.get(m.message_id)} />
        ))}
      </>}
    </div>
  );
}

function MessageRow({ message: m, project, live, previewBody }: { message: Message; project: string; live: boolean; previewBody?: string }) {
  const name = useName();
  const [open, setOpen] = useState(false);
  return (
    <details className="row-card" onToggle={event => setOpen(event.currentTarget.open)}>
      <summary className="message-summary">
        <span style={{ flex: 1, minWidth: 200 }}><strong>{name(m.sender)}</strong> → <strong>{name(m.recipient)}</strong>
          <span className="filter-note"> · {m.kind ? pretty(m.kind) : 'Message'}</span></span>
        <ol className="track" aria-label="Delivery record">
          {([['Stored', true], ['Received', Boolean(m.receipt_at)], ['Acknowledged', Boolean(m.acknowledged_at)]] as const).map(([label, done]) => <li key={label} data-done={String(done)}>{label}</li>)}
        </ol>
        {(live || previewBody !== undefined) && <span className="message-action message-action-view">
          <Icon name="chat" size={14} />{open ? 'Hide message' : 'View message'}
        </span>}
      </summary>
      <div className="message-details">
        {open && (live ? <MessageBody project={project} message={m.message_id} />
          : previewBody !== undefined && <MessageText body={previewBody} />)}
        <dl className="facts">
          <dt>Stored</dt><dd>{m.stored_at ? formatTime(m.stored_at) : 'Stored; time not recorded'}</dd>
          <dt>Receipt</dt><dd>{m.receipt_at ? formatTime(m.receipt_at) : 'No receipt recorded'}</dd>
          <dt>Acknowledgment</dt><dd>{m.acknowledged_at ? formatTime(m.acknowledged_at) : 'No acknowledgment recorded'}</dd>
        </dl>
      </div>
    </details>
  );
}

function MessageBody({ project, message }: { project: string; message: string }) {
  const [attempt, setAttempt] = useState(0);
  const [body, setBody] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const request = new AbortController();
    fetchMessageBody(project, message, request.signal).then(
      text => { if (!request.signal.aborted) setBody(text); },
      () => { if (!request.signal.aborted) setFailed(true); },
    );
    return () => request.abort();
  }, [project, message, attempt]);

  if (failed) return (
    <div role="status" className="message-error">
      <span>Could not load the message.</span>
      <Button variant="secondary" type="button" onClick={() => { setFailed(false); setAttempt(n => n + 1); }}>Retry</Button>
    </div>
  );
  if (body === null) return <div role="status" className="filter-note">Loading message…</div>;
  return <MessageText body={body} />;
}

function MessageText({ body }: { body: string }) {
  return body ? <pre className="message-body" tabIndex={0} aria-label="Message body">{body}</pre>
    : <div className="filter-note">Message is empty.</div>;
}
