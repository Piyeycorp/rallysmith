import { useState } from 'react';
import { DndContext, DragOverlay, PointerSensor, useDraggable, useDroppable, useSensor, useSensors, type Announcements, type DragEndEvent, type DragStartEvent } from '@dnd-kit/core';
import { LayoutGroup, motion } from 'motion/react';
import { Check, Columns3, PanelLeftClose, PanelLeftOpen } from 'lucide-react';
import { DropdownMenu } from 'radix-ui';
import { COLUMNS, columnLabel, hasEvidence, isBlocked, relative, taskKey, type Column } from '@/data/model';
import { taskLabel } from '@/data/names';
import type { BoardTask, Status } from '@/data/types';
import { matchesMember, matchesText, type Filters } from '@/app/filters';
import { Avatar } from '@/components/Avatar';
import { useName } from '@/hooks/useName';
import { useText } from '@/hooks/useText';
import { useBoardPan } from '@/hooks/useBoardPan';
import { LaneBar, laneColor } from './LaneBar';

interface Props {
  tasks: BoardTask[];
  multiTeam: boolean;
  noView: boolean;
  filters: Filters;
  canEdit: boolean;
  openLanes: Partial<Record<Status, boolean>>;
  hiddenLanes: Partial<Record<Status, boolean>>;
  selectedKey: string | null;
  pending: Record<string, Status>;
  onToggleLane: (id: Status) => void;
  onColumnVisibility: (id: Status, visible: boolean) => void;
  onShowAllColumns: () => void;
  onSelect: (task: BoardTask) => void;
  onMove: (task: BoardTask, status: Status) => void;
  onDragState: (dragging: boolean) => void;
}

/** Why a lane refuses a drop, or null when the move may be sent to the server. */
export function refusal(task: BoardTask, status: Status): string | null {
  if (task.status === status) return 'same';
  if (status === 'done' && !hasEvidence(task)) return 'Done needs reported evidence for the task candidate.';
  return null;
}

export function Board(props: Props) {
  const { tasks, filters, canEdit, hiddenLanes } = props;
  const name = useName();
  const [dragging, setDragging] = useState<BoardTask | null>(null);
  const pan = useBoardPan(true, props.onDragState);
  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 6 } }));

  const visible = tasks.filter(t =>
    matchesText(filters, taskLabel(t), t.goal, name(t.owner), name(t.reported_by), t.blocker, t.candidate, t.scope, t.team_label)
    && matchesMember(filters, t.owner, t.reported_by)
    && (filters.chip.board !== 'blocked' || isBlocked(t))
    && (filters.chip.board !== 'evidence' || (t.evidence ?? []).length > 0));
  const blocked = visible.filter(isBlocked);
  const flowing = visible.filter(t => !isBlocked(t));
  const counts = Object.fromEntries(COLUMNS.map(c => [c.id, tasks.filter(t => t.status === c.id).length])) as Record<Status, number>;
  const filtered = visible.length !== tasks.length;
  const columns = COLUMNS.filter(column => !hiddenLanes[column.id]);

  // Screen-reader announcements in plain words instead of internal IDs.
  const taskName = (id: unknown) => { const task = tasks.find(t => taskKey(t) === id); return task ? taskLabel(task) : 'Task'; };
  const laneName = (id: unknown) => (id ? columnLabel(String(id)) : 'no lane');
  const announcements: Announcements = {
    onDragStart: ({ active }) => `Picked up ${taskName(active.id)}.`,
    onDragOver: ({ active, over }) => `${taskName(active.id)} is over ${laneName(over?.id)}.`,
    onDragEnd: ({ active, over }) => over ? `${taskName(active.id)} dropped on ${laneName(over.id)}.` : `${taskName(active.id)} was not moved.`,
    onDragCancel: ({ active }) => `Moving ${taskName(active.id)} was cancelled.`,
  };
  const onStart = (event: DragStartEvent) => { setDragging(tasks.find(t => taskKey(t) === event.active.id) ?? null); props.onDragState(true); };
  const onEnd = (event: DragEndEvent) => {
    const task = dragging;
    setDragging(null); props.onDragState(false);
    const status = event.over?.id as Status | undefined;
    if (!task || !status) return;
    if (refusal(task, status) === null) props.onMove(task, status);
  };

  return (
    <DndContext sensors={sensors} accessibility={{ announcements }} onDragStart={onStart} onDragEnd={onEnd} onDragCancel={() => { setDragging(null); props.onDragState(false); }}>
      <LayoutGroup>
        <div className="summary">
          <span><strong>{tasks.length}</strong> {tasks.length === 1 ? 'task' : 'tasks'}{filtered ? ` · showing ${visible.length}` : ''}</span>
          <LaneBar counts={counts} />
          <span>{counts.in_progress} in progress · {counts.in_review} in review · {counts.done} done</span>
          {canEdit && tasks.length > 0 && <span className="filter-note">Drag a card to another lane, or open it to edit.</span>}
          <ColumnMenu hiddenLanes={hiddenLanes} onColumnVisibility={props.onColumnVisibility} onShowAllColumns={props.onShowAllColumns} />
        </div>

        {blocked.length > 0 && (
          <section className="blocked-strip" aria-label={`Blocked, ${blocked.length}`}>
            <span className="blocked-label">Blocked</span>
            <motion.div layoutScroll className="blocked-list">
              {blocked.map(t => <TaskCard key={taskKey(t)} task={t} compact {...props} />)}
            </motion.div>
          </section>
        )}

        {columns.length ? (
          <motion.div layoutScroll className="board-scroll" data-panning={pan.panning} {...pan.handlers}>
            <div className="lanes">
              {columns.map(column => (
                <Lane key={column.id} column={column} cards={flowing.filter(t => t.status === column.id)}
                  blockedHere={blocked.filter(t => t.status === column.id).length} dragging={dragging} filtered={filtered} {...props} />
              ))}
            </div>
          </motion.div>
        ) : (
          <div className="empty">
            <p>All columns are hidden.</p>
            <button type="button" className="btn" onClick={props.onShowAllColumns}>Show all columns</button>
          </div>
        )}
      </LayoutGroup>
      <DragOverlay dropAnimation={null}>
        {dragging ? <div className="drag-overlay"><CardBody task={dragging} multiTeam={props.multiTeam} /></div> : null}
      </DragOverlay>
    </DndContext>
  );
}

function ColumnMenu({ hiddenLanes, onColumnVisibility, onShowAllColumns }: Pick<Props, 'hiddenLanes' | 'onColumnVisibility' | 'onShowAllColumns'>) {
  const hiddenCount = COLUMNS.filter(column => hiddenLanes[column.id]).length;
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger className="btn board-columns">
        <Columns3 size={14} aria-hidden="true" /> Columns
        {hiddenCount > 0 && <span className="filter-note">{hiddenCount} hidden</span>}
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content className="project-menu" align="end" sideOffset={6}>
          {COLUMNS.map(column => (
            <DropdownMenu.CheckboxItem key={column.id} className="project-menu-item" checked={!hiddenLanes[column.id]}
              onSelect={event => event.preventDefault()} onCheckedChange={visible => onColumnVisibility(column.id, visible)}>
              <span className="column-check">
                <DropdownMenu.ItemIndicator><Check size={15} aria-hidden="true" /></DropdownMenu.ItemIndicator>
              </span>
              <span className="lane-dot" style={{ background: laneColor(column.id) }} />
              {column.label}
            </DropdownMenu.CheckboxItem>
          ))}
          <DropdownMenu.Separator className="project-menu-separator" />
          <DropdownMenu.Item className="project-menu-item" disabled={!hiddenCount} onSelect={onShowAllColumns}>Show all columns</DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

function Lane({ column, cards, blockedHere, dragging, filtered, ...props }: Props & { column: Column; cards: BoardTask[]; blockedHere: number; dragging: BoardTask | null; filtered: boolean }) {
  const collapsed = props.openLanes[column.id] === false;
  const refused = dragging ? refusal(dragging, column.id) : null;
  const { setNodeRef, isOver } = useDroppable({ id: column.id, disabled: !props.canEdit || Boolean(refused) });
  const count = cards.length + blockedHere;
  const label = `${column.label}, ${count} ${count === 1 ? 'task' : 'tasks'}`;
  const ToggleIcon = collapsed ? PanelLeftOpen : PanelLeftClose;
  return (
    <section ref={setNodeRef} className={collapsed ? 'lane lane-folded' : 'lane'} aria-label={label}
      data-over={String(isOver && !refused)} data-refuse={String(Boolean(dragging) && Boolean(refused) && refused !== 'same')}
      title={dragging && refused && refused !== 'same' ? refused : undefined}>
      <div className="lane-head">
        <span className="lane-dot" style={{ background: laneColor(column.id) }} />
        <h2>{column.label}</h2>
        <span className="n">{count}</span>
        {!collapsed && blockedHere > 0 && <span className="flag" data-tone="bad">{blockedHere} blocked</span>}
        <button type="button" className="icon-btn lane-toggle"
          aria-label={collapsed ? `Expand ${label}` : `Collapse ${column.label}`}
          title={collapsed ? `Expand ${column.label}` : `Collapse ${column.label}`}
          aria-expanded={!collapsed} onClick={() => props.onToggleLane(column.id)}>
          <ToggleIcon size={15} aria-hidden="true" />
        </button>
      </div>
      {!collapsed && <motion.div layoutScroll className="lane-cards">
        {cards.map(t => <TaskCard key={taskKey(t)} task={t} {...props} />)}
        {!cards.length && (
          <p className="lane-empty">{props.noView ?'No snapshot for this view' : filtered ? 'No matching tasks' : blockedHere ? 'Only blocked tasks' : 'No tasks reported'}</p>
        )}
      </motion.div>}
    </section>
  );
}

function TaskCard({ task, compact = false, ...props }: Props & { task: BoardTask; compact?: boolean }) {
  const name = useName();
  const key = taskKey(task);
  const title = taskLabel(task);
  const { setNodeRef, listeners, isDragging } = useDraggable({ id: key, disabled: !props.canEdit });
  return (
    <motion.div layout="position" layoutId={key} transition={{ type: 'spring', stiffness: 520, damping: 42 }}>
      <button ref={setNodeRef} type="button" {...(props.canEdit ? listeners : {})}
        className={compact ? 'blocked-badge' : 'card'} aria-pressed={props.selectedKey === key}
        data-dragging={String(isDragging)} data-pending={String(Boolean(props.pending[key]))}
        title={compact ? title : undefined}
        aria-label={`${title}. ${columnLabel(task.status)}${compact ? ', blocked' : ''}. Owner ${name(task.owner)}.`}
        onClick={() => props.onSelect(task)}>
        {compact ? <><span className="dot" data-tone="bad" /><span className="blocked-title">{title}</span></>
          : <CardBody task={task} multiTeam={props.multiTeam} />}
      </button>
    </motion.div>
  );
}

function CardBody({ task, multiTeam }: { task: BoardTask; multiTeam: boolean }) {
  const name = useName();
  const text = useText();
  const blocked = isBlocked(task);
  const refs = (task.evidence ?? []).length;
  return (
    <>
      <span className="card-top">
        {multiTeam && <span>{task.team_label}</span>}
        <span className="spacer" />
        {blocked ? <span className="flag" data-tone="bad">Blocked · {columnLabel(task.status)}</span>
          : task.status === 'in_review' ? <span className="flag" data-tone="violet">{hasEvidence(task) ? 'Evidence reported' : 'Review requested'}</span> : null}
      </span>
      <span className="card-title">{taskLabel(task)}</span>
      {blocked && task.blocker ? <span className="card-goal" style={{ color: 'var(--bad-text)' }}>{text(task.blocker)}</span>
        : task.goal ? <span className="card-goal">{text(task.goal)}</span> : null}
      {task.status === 'done' && <span className="card-note">Completion reported · not independently verified</span>}
      <span className="card-foot">
        <Avatar id={task.owner} />
        <span title={name(task.owner)} style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', minWidth: 0 }}>{name(task.owner)}</span>
        <span className="spacer" />
        {refs > 0 && <span title="Evidence references">{refs} {refs === 1 ? 'ref' : 'refs'}</span>}
        <span style={{ color: 'var(--faint)', whiteSpace: 'nowrap' }}>{relative(task.updated_at)}</span>
      </span>
    </>
  );
}
