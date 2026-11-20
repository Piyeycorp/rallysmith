import { useEffect, useRef, useState, type FormEvent } from 'react';
import { teamLabel } from '@/data/names';
import type { AvailableTeam, Status } from '@/data/types';
import { Icon } from '@/components/Icon';
import { useName } from '@/hooks/useName';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { usePanelFocus } from '@/hooks/usePanelFocus';
import type { NewTask } from './types';

interface CreatePanelProps {
  teams: AvailableTeam[];
  onClose: () => void;
  onDirty: (dirty: boolean) => void;
  onCreate: (task: NewTask) => Promise<string | null>;
}

export function CreatePanel({ teams, onClose, onDirty, onCreate }: CreatePanelProps) {
  const name = useName();
  const { ref, onKeyDown } = usePanelFocus(onClose);
  const [team, setTeam] = useState(teams[0]?.team_id ?? '');
  const roster = teams.find(t => t.team_id === team)?.view.roster ?? [];
  const [owner, setOwner] = useState(roster[0]?.participant_id ?? '');
  const [fields, setFields] = useState({ title: '', goal: '', scope: '', criteria: '' });
  const [status, setStatus] = useState<Status>('todo');
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const request = useRef<{ fingerprint: string; id: string; taskId: string } | null>(null);
  const dirty = Object.values(fields).some(v => v.trim());
  useEffect(() => { onDirty(dirty); }, [dirty, onDirty]);
  // Switching team resets the owner to someone on that team's roster.
  useEffect(() => { if (!roster.some(m => m.participant_id === owner)) setOwner(roster[0]?.participant_id ?? ''); }, [team, roster, owner]);
  const set = (key: keyof typeof fields) => (e: { target: { value: string } }) => setFields(f => ({ ...f, [key]: e.target.value }));

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (saving) return;
    const criteria = fields.criteria.split(/\r?\n/).map(x => x.trim()).filter(Boolean);
    const payload = { team, title: fields.title.trim(), goal: fields.goal.trim(), owner, scope: fields.scope.trim(), acceptance_criteria: criteria, status };
    if (!payload.title || !payload.goal || !payload.scope || !criteria.length || criteria.length > 8 || criteria.some(x => new TextEncoder().encode(x).length > 512)) {
      setError('Enter a title, goal, scope and one to eight short acceptance criteria.'); return;
    }
    // Retrying the same fields reuses the request ID so the server can reject a duplicate.
    const fingerprint = JSON.stringify(payload);
    if (request.current?.fingerprint !== fingerprint) request.current = { fingerprint, id: crypto.randomUUID(), taskId: crypto.randomUUID() };
    setSaving(true); setError('Creating…');
    const failure = await onCreate({ ...payload, request_id: request.current.id, task_id: request.current.taskId });
    setSaving(false);
    setError(failure ?? '');
  };

  return (
    <aside ref={ref} className="panel" aria-label="New task" onKeyDown={onKeyDown}>
      <div className="panel-head">
        <strong style={{ flex: 1 }}>New task</strong>
        <button type="button" className="icon-btn" aria-label="Close new task" onClick={onClose}><Icon name="close" /></button>
      </div>
      <form className="panel-body form" onSubmit={submit} id="create-task">
        <p className="filter-note" style={{ margin: 0 }}>Creates a task in Backlog or Todo. No mailbox notice is sent.</p>
        {teams.length > 1 && (
          <Label className="field items-stretch select-auto font-normal leading-[1.45]">Team
            <select value={team} onChange={e => setTeam(e.target.value)}>{teams.map(t => <option key={t.team_id} value={t.team_id}>{teamLabel(t)}</option>)}</select>
          </Label>
        )}
        <Label className="field items-stretch select-auto font-normal leading-[1.45]">Title<Input className="h-auto leading-[1.45] focus-visible:ring-0" data-autofocus required maxLength={160} value={fields.title} onChange={set('title')} /></Label>
        <Label className="field items-stretch select-auto font-normal leading-[1.45]">Goal<Textarea className="block field-sizing-fixed leading-[1.45] focus-visible:ring-0" required maxLength={1024} rows={2} value={fields.goal} onChange={set('goal')} /></Label>
        <Label className="field items-stretch select-auto font-normal leading-[1.45]">Scope<Textarea className="block field-sizing-fixed leading-[1.45] focus-visible:ring-0" required maxLength={2048} rows={2} value={fields.scope} onChange={set('scope')} /></Label>
        <Label className="field items-stretch select-auto font-normal leading-[1.45]">Acceptance criteria (one per line, up to eight)<Textarea className="block field-sizing-fixed leading-[1.45] focus-visible:ring-0" required maxLength={4103} rows={3} value={fields.criteria} onChange={set('criteria')} /></Label>
        <Label className="field items-stretch select-auto font-normal leading-[1.45]">Owner
          <select value={owner} onChange={e => setOwner(e.target.value)}>
            {roster.map(m => <option key={m.participant_id} value={m.participant_id}>{name(m.participant_id)}</option>)}
          </select>
        </Label>
        <Label className="field items-stretch select-auto font-normal leading-[1.45]">Starting lane
          <select value={status} onChange={e => setStatus(e.target.value as Status)}><option value="todo">Todo</option><option value="backlog">Backlog</option></select>
        </Label>
        <p className="form-error" role="alert">{error}</p>
      </form>
      <div className="panel-foot">
        <Button type="submit" form="create-task" className="btn btn-primary leading-[1.45]" style={{ flex: 1 }} disabled={saving}>Create task</Button>
        <Button variant="secondary" type="button" className="btn font-normal leading-[1.45]" onClick={onClose} disabled={saving}>Cancel</Button>
      </div>
    </aside>
  );
}
