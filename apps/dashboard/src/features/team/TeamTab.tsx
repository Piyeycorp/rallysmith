import { formatTime, pretty, type RosterEntry } from '@/data/model';
import { matchesMember, matchesText, type Filters } from '@/app/filters';
import { Avatar } from '@/components/Avatar';
import { useName } from '@/hooks/useName';
import { useText } from '@/hooks/useText';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';

interface Props {
  entries: RosterEntry[];
  single: boolean;
  filters: Filters;
  onShowWork: (id: string) => void;
  onRemove?: (teamId: string, participantId: string) => void;
  administrationPending: boolean;
}

export function TeamTab({ entries, single, filters, onShowWork, onRemove, administrationPending }: Props) {
  const name = useName();
  const text = useText();
  const shown = entries.filter(({ member, team, status }) => {
    const state = status?.state ?? 'not_assessed';
    return matchesText(filters, name(member.participant_id), member.role, member.provider, state, team)
      && matchesMember(filters, member.participant_id)
      && (filters.chip.team !== 'not_ready' || state !== 'ready')
      && (filters.chip.team !== 'required' || member.required);
  });
  return (
    <div className="list-page">
      {!shown.length && <p className="empty">{entries.length ? 'No matching members.' : single ? 'No authorized team observations. Participants see only their own roster entry.' : 'No authorized team observations.'}</p>}
      {shown.map(({ member, team, teamId, status, removable }) => {
        const state = status?.state ?? 'not_assessed';
        return (
          <article key={`${teamId}/${member.participant_id}`} className="row-card">
            <div className="row-head">
              <Avatar id={member.participant_id} large />
              <div className="who"><strong>{name(member.participant_id)}</strong><span>{[pretty(member.role || 'no role recorded'), team].join(' · ')}</span></div>
              <Badge variant="secondary" className="flag h-auto w-auto justify-normal overflow-visible border-0 leading-[1.45]" data-tone={state === 'ready' ? 'ok' : 'warn'}>{pretty(state)}</Badge>
              <Button variant="secondary" type="button" className="btn font-normal leading-[1.45]" onClick={() => onShowWork(member.participant_id)}>Show their work</Button>
              {onRemove && removable && (
                <Button variant="secondary" type="button" className="btn font-normal leading-[1.45]"
                  disabled={administrationPending} aria-label={`Remove ${name(member.participant_id)}`}
                  onClick={() => onRemove(teamId, member.participant_id)}>Remove member</Button>
              )}
            </div>
            <dl className="kv">
              <div><dt>Host</dt><dd>{member.provider ? pretty(member.provider) : 'Not observed'}</dd></div>
              <div><dt>Chat</dt><dd>{pretty(member.chat_state)}</dd></div>
              <div><dt>Rules</dt><dd>{status ? pretty(status.rules_state) : 'Not in your view'}</dd></div>
              <div><dt>Membership</dt><dd>{member.required ? 'Required' : 'Optional'}</dd></div>
            </dl>
            <details>
              <summary>Connection details</summary>
              <dl className="facts" style={{ marginTop: 10 }}>
                <dt>Host chat</dt><dd>{member.host_chat_id ? 'Chat recorded' : 'No chat observed'}</dd>
                {member.binding_generation != null && <><dt>Binding generation</dt><dd>{member.binding_generation}</dd></>}
                {member.observed_at && <><dt>Observed</dt><dd>{formatTime(member.observed_at)}</dd></>}
                {member.note && <><dt>Note</dt><dd>{text(member.note)}</dd></>}
              </dl>
            </details>
          </article>
        );
      })}
    </div>
  );
}
