import type { RefObject } from 'react';
import { Avatar } from '@/components/Avatar';
import type { Message } from '@/data/types';
import { useName } from '@/hooks/useName';

export type MessageDirection = 'recipient' | 'sender';

const messageColumns = [
  ['all', 'All messages'],
  ['stored', 'Awaiting receipt'],
  ['received', 'Awaiting ack'],
  ['acknowledged', 'Acknowledged'],
] as const;
type MessageDrillStatus = (typeof messageColumns)[number][0];

export interface MessageDrill {
  sender: string;
  recipient: string;
  status: MessageDrillStatus;
}

interface PendingFilters {
  members: boolean;
  routes: boolean;
}

const emptyCounts = { all: 0, stored: 0, received: 0, acknowledged: 0 };
type MessageCounts = typeof emptyCounts;

const countWords: Record<MessageDrillStatus, [string, string]> = {
  all: ['', ''],
  stored: ['', ' awaiting receipt'],
  received: ['', ' awaiting ack'],
  acknowledged: [' acknowledged', ''],
};

export function messageCountLabel(count: number, status: MessageDrillStatus) {
  const [before, after] = countWords[status];
  const unit = count === 1 ? 'message' : 'messages';
  return count + before + ' ' + unit + after;
}

function countMessage(counts: MessageCounts, state: string) {
  counts.all += 1;
  if (state === 'stored' || state === 'received' || state === 'acknowledged') counts[state] += 1;
}

function countFor(counts: MessageCounts, status: 'all' | 'pending') {
  return status === 'pending' ? counts.stored + counts.received : counts[status];
}

export function MessageBreakdown({ direction, memberIds, messages, member, onSelect, onView, selectedRef, pendingOnly, onPendingOnlyChange }: {
  direction: MessageDirection;
  memberIds: readonly string[];
  messages: Message[];
  member: string;
  onSelect: (id: string) => void;
  onView: (drill: MessageDrill) => void;
  selectedRef: RefObject<HTMLButtonElement | null>;
  pendingOnly: PendingFilters;
  onPendingOnlyChange: (filters: PendingFilters) => void;
}) {
  const name = useName();
  const groups = new Map<string, { counts: MessageCounts; routes: Map<string, MessageCounts> }>();
  const counterpart = direction === 'sender' ? 'recipient' : 'sender';
  for (const message of messages) {
    const primary = message[direction];
    const peer = message[counterpart];
    const group = groups.get(primary) ?? { counts: { ...emptyCounts }, routes: new Map() };
    const route = group.routes.get(peer) ?? { ...emptyCounts };
    countMessage(group.counts, message.state);
    countMessage(route, message.state);
    group.routes.set(peer, route);
    groups.set(primary, group);
  }

  const memberStatus = pendingOnly.members ? 'pending' : 'all';
  const ranked = [...new Set([...memberIds, ...groups.keys()])].map(id => ({
    id, count: countFor(groups.get(id)?.counts ?? emptyCounts, memberStatus),
  })).filter(entry => !pendingOnly.members || entry.count > 0)
    .sort((a, b) => b.count - a.count || name(a.id).localeCompare(name(b.id)));
  const activeMember = ranked.find(entry => entry.id === member)?.id ?? ranked[0]?.id;
  const active = activeMember === undefined ? undefined : groups.get(activeMember);

  const routes = [...(active?.routes ?? [])]
    .filter(([, counts]) => !pendingOnly.routes || countFor(counts, 'pending') > 0)
    .sort(([a, left], [b, right]) => right.all - left.all || name(a).localeCompare(name(b)));

  const isSender = direction === 'sender';
  const membersTitle = isSender ? 'Senders' : 'Recipients';
  const routesTitle = isSender ? 'Recipients' : 'Senders';
  const activeTitle = activeMember === undefined ? routesTitle : routesTitle + (isSender ? ' for ' : ' to ') + name(activeMember);

  return (
    <div className="message-breakdown">
      <section className="message-members" aria-labelledby="message-members-title">
        <div className="message-section-toolbar">
          <h2 id="message-members-title">{membersTitle}</h2>
          <label className="message-pending-filter">
            Pending only
            <input type="checkbox" role="switch" aria-label={'Pending only for ' + membersTitle.toLowerCase()}
              checked={pendingOnly.members} onChange={event => onPendingOnlyChange({ ...pendingOnly, members: event.target.checked })} />
          </label>
        </div>
        <div className="message-member-list">
          {ranked.map(({ id, count }) => (
            <button key={id} type="button" className="message-member" aria-pressed={id === activeMember}
              ref={id === activeMember ? selectedRef : undefined} onClick={() => onSelect(id)}>
              <Avatar id={id} />
              <span className="message-member-name">{name(id)}</span>{' '}
              <span className="message-member-count">{pendingOnly.members ? count + ' pending' : messageCountLabel(count, 'all')}</span>
            </button>
          ))}
          {!ranked.length && <p className="empty">{pendingOnly.members ? 'No participants with pending messages.' : 'No participants in this view.'}</p>}
        </div>
      </section>
      <section className="message-counterparts" aria-labelledby="message-counterparts-title">
        <div className="message-section-toolbar">
          <div>
            <h2 id="message-counterparts-title">{activeTitle}</h2>
            {activeMember !== undefined && (
              <p className="filter-note" aria-live="polite">
                {messageCountLabel(active?.counts.all ?? 0, 'all')} · <span className="message-pending-count">{countFor(active?.counts ?? emptyCounts, 'pending')} pending</span>
              </p>
            )}
          </div>
          <label className="message-pending-filter">
            Pending only
            <input type="checkbox" role="switch" aria-label="Pending only for message routes"
              checked={pendingOnly.routes} onChange={event => onPendingOnlyChange({ ...pendingOnly, routes: event.target.checked })} />
          </label>
        </div>
        {activeMember !== undefined && (routes.length ? (
          <div className="message-route-table">
            <table className="message-breakdown-table">
              <thead>
                <tr>
                  <th scope="col">{isSender ? 'Recipient' : 'Sender'}</th>
                  {messageColumns.map(([status, label]) => <th key={status} scope="col">{label}</th>)}
                </tr>
              </thead>
              <tbody>
                {routes.map(([id, counts]) => {
                  const sender = isSender ? activeMember : id;
                  const recipient = isSender ? id : activeMember;
                  return (
                    <tr key={id}>
                      <th scope="row">{name(id)}</th>
                      {messageColumns.map(([status]) => {
                        const count = counts[status];
                        return (
                          <td key={status}>
                            {count > 0 ? (
                              <button type="button" className="message-action message-count-badge" data-status={status}
                                aria-label={'View ' + messageCountLabel(count, status) + ' from ' + name(sender) + ' to ' + name(recipient)}
                                onClick={() => onView({ sender, recipient, status })}>{count}</button>
                            ) : <span className="filter-note">0</span>}
                          </td>
                        );
                      })}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : <p className="empty">{pendingOnly.routes ? 'No pending messages.' : 'No messages.'}</p>)}
      </section>
    </div>
  );
}
