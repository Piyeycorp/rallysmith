import { useEffect, useState, type FormEvent } from 'react';
import { COLUMNS, ERRORS, KINDS, columnLabel, formatTime, hasEvidence, isBlocked, pretty, relative } from '@/data/model';
import { taskLabel } from '@/data/names';
import type { ActivityEvent, BoardTask, Member, Status } from '@/data/types';
import { Avatar } from '@/components/Avatar';
import { Icon } from '@/components/Icon';
import { laneColor } from '@/features/board/LaneBar';
import { useName } from '@/hooks/useName';
import { useText } from '@/hooks/useText';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { usePanelFocus } from '@/hooks/usePanelFocus';
import type { TaskChange } from './types';

interface TaskPanelProps {
  task: BoardTask;
  preset?: Status;
  canEdit: boolean;
  multiTeam: boolean;
  roster: Member[];
  events: (ActivityEvent & { team: string })[];
  onClose: () => void;
  onDirty: (dirty: boolean) => void;
  onSave: (change: TaskChange) => Promise<string | null>;
}

export function TaskPanel({ task, preset, canEdit, multiTeam, roster, events, onClose, onDirty, onSave }: TaskPanelProps) {
  const { ref, onKeyDown } = usePanelFocus(onClose);
  const name = useName();
  const text = useText();
  const [section, setSection] = useState<'details' | 'evidence' | 'activity'>('details');
  const [status, setStatus] = useState<Status>(preset ?? task.status);
  const [owner, setOwner] = useState(task.owner);
  const originalBlocker = text(task.blocker, '') || null;
  const [blocker, setBlocker] = useState(originalBlocker ?? '');
  const [notify, setNotify] = useState(true);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const refs = task.evidence ?? [];
  const doneLocked = !hasEvidence(task) && task.status !== 'done';
  const nextBlocker = blocker.trim() || null;
  const dirty = status !== task.status || owner !== task.owner || nextBlocker !== originalBlocker;
  useEffect(() => { onDirty(dirty); }, [dirty, onDirty]);
  useEffect(() => { if (preset === 'deferred' && !task.blocker) setError(ERRORS.blocker_required); }, [preset, task.blocker]);
  const owners = [...new Set([task.owner, ...roster.map(m => m.participant_id)])];

  const save = async (event: FormEvent) => {
    event.preventDefault();
    if (saving) return;
    const change: TaskChange = { notify };
    if (status !== task.status) change.status = status;
    if (owner !== task.owner) change.owner = owner;
    if (nextBlocker !== originalBlocker) { change.set_blocker = true; change.blocker = nextBlocker; }
    if (!change.status && !change.owner && !change.set_blocker) { setError(ERRORS.no_change); return; }
    setSaving(true); setError('Saving…');
    const failure = await onSave(change);
    setSaving(false);
    setError(failure ?? '');
  };

  return (
    <aside ref={ref} className="panel" aria-label={`Task ${taskLabel(task)}`} onKeyDown={onKeyDown}>
      <div className="panel-head">
        <Badge variant="secondary" className="lane-pill w-auto justify-normal overflow-visible border-0 leading-[1.45]"><span className="lane-dot" style={{ background: laneColor(task.status) }} />{columnLabel(task.status)}</Badge>
        {isBlocked(task) && <Badge variant="secondary" className="flag h-auto w-auto justify-normal overflow-visible border-0 leading-[1.45]" data-tone="bad">Blocked</Badge>}
        <span className="spacer" />
        <span className="filter-note">rev {task.revision}</span>
        <button type="button" className="icon-btn" aria-label="Close task panel" onClick={onClose} data-autofocus><Icon name="close" /></button>
      </div>
      <div className="panel-body">
        <h2>{taskLabel(task)}</h2>
        {task.goal && <p style={{ margin: 0, color: 'var(--text-2)' }}>{text(task.goal)}</p>}
        {isBlocked(task) && <div className="callout" data-tone="bad"><strong>Blocker</strong>{text(task.blocker)}</div>}
        {task.status === 'deferred' && task.blocker && <div className="callout"><strong>Deferred because</strong>{text(task.blocker)}</div>}
        {task.status === 'in_review' && <div className="callout"><strong>Review</strong>Review requested{task.candidate ? ` for ${text(task.candidate, 'the recorded candidate')}` : ''} · no verdict recorded</div>}
        {task.status === 'done' && <div className="callout"><strong>Completion</strong>Completion reported · not independently verified</div>}
        <dl className="facts">
          <dt>Owner</dt><dd><Avatar id={task.owner} />{name(task.owner)}</dd>
          {multiTeam && <><dt>Team</dt><dd>{task.team_label}</dd></>}
          <dt>Reported</dt><dd>By {name(task.reported_by)} · {relative(task.updated_at) || formatTime(task.updated_at)}</dd>
          {task.candidate && <><dt>Candidate</dt><dd>{text(task.candidate, 'Candidate recorded')}</dd></>}
          {task.reported_via === 'owner_workspace' && <><dt>Last change</dt><dd>By the owner in the workspace app</dd></>}
        </dl>

        <div className="subtabs" role="tablist" aria-label="Task sections">
          {([['details', 'Details'], ['evidence', `Evidence ${refs.length}`], ['activity', `Activity ${events.length}`]] as const).map(([id, label]) => (
            <button key={id} type="button" role="tab" className="subtab" aria-selected={section === id} onClick={() => setSection(id)}>{label}</button>
          ))}
        </div>
        {section === 'details' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div><p className="section-title">Scope</p><p style={{ margin: '6px 0 0' }}>{text(task.scope)}</p></div>
            <div><p className="section-title">Acceptance criteria</p>
              <ul className="plain-list" style={{ marginTop: 6 }}>{(task.acceptance_criteria ?? []).map((c, i) => <li key={i}>{text(c)}</li>)}</ul></div>
          </div>
        )}
        {section === 'evidence' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
            {!refs.length && <p className="filter-note" style={{ margin: 0 }}>No evidence reported.</p>}
            <ul className="plain-list">{refs.map((r, i) => <li key={i}>{pretty(r.kind)} evidence{r.candidate ? ` · ${text(r.candidate, 'Candidate recorded')}` : ''}</li>)}</ul>
            {task.hidden_evidence_count ? <p className="filter-note" style={{ margin: 0 }}>Additional evidence is outside your current access.</p> : null}
            <p className="filter-note" style={{ margin: 0 }}>Verification: not independently verified.</p>
          </div>
        )}
        {section === 'activity' && (
          <ol className="timeline">
            {!events.length && <li className="filter-note">No activity recorded for this task in this snapshot.</li>}
            {events.map((e, i) => (
              <li key={i}>
                <Avatar id={e.actor ?? '?'} />
                <div><div className="what"><strong>{name(e.actor ?? '')}</strong> · {KINDS[e.kind] ?? text(pretty(e.kind))}{e.state ? ` · ${text(pretty(e.state))}` : ''}</div>
                  <div className="when">{formatTime(e.at)}{e.revision ? ` · revision ${e.revision}` : ''}</div></div>
              </li>
            ))}
          </ol>
        )}

        {canEdit && (
          <form id="task-change" className="form" onSubmit={save} aria-label={`Change ${taskLabel(task)}`} style={{ borderTop: '1px solid var(--line)', paddingTop: 16 }}>
            <p className="section-title">Change</p>
            <Label className="field items-stretch select-auto font-normal leading-[1.45]">Status
              <select value={status} onChange={e => setStatus(e.target.value as Status)}>
                {COLUMNS.map(c => <option key={c.id} value={c.id} disabled={c.id === 'done' && doneLocked}>{c.label}{c.id === 'done' && doneLocked ? ' (needs reported evidence)' : ''}</option>)}
              </select>
            </Label>
            <Label className="field items-stretch select-auto font-normal leading-[1.45]">Owner
              <select value={owner} onChange={e => setOwner(e.target.value)}>{owners.map(id => <option key={id} value={id}>{name(id)}</option>)}</select>
            </Label>
            <Label className="field items-stretch select-auto font-normal leading-[1.45]">Blocker (leave empty to clear)
              <Textarea className="block field-sizing-fixed leading-[1.45] focus-visible:ring-0" value={blocker} maxLength={1024} rows={2} onChange={e => setBlocker(e.target.value)} />
            </Label>
            <label className="check"><input type="checkbox" checked={notify} onChange={e => setNotify(e.target.checked)} />Store a notice for the affected member</label>
            <p className="form-error" role="alert">{error}</p>
          </form>
        )}
      </div>
      {canEdit && (
        <div className="panel-foot">
          <Button type="submit" form="task-change" className="btn btn-primary leading-[1.45]" style={{ flex: 1 }} disabled={saving || !dirty}>Save changes</Button>
          <Button variant="secondary" type="button" className="btn font-normal leading-[1.45]" onClick={() => { setStatus(task.status); setOwner(task.owner); setBlocker(originalBlocker ?? ''); setError(''); }} disabled={saving || !dirty}>Reset</Button>
        </div>
      )}
    </aside>
  );
}
