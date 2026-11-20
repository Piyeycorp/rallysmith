import { useRef, type ReactElement } from 'react';
import { Archive, Plus } from 'lucide-react';
import { ContextMenu } from 'radix-ui';

export interface ProjectActions {
  archive: (trigger: HTMLElement | null) => void;
  createTask?: () => void;
}

export function ProjectContextMenu({ children, actions, label }: {
  children: ReactElement;
  actions?: ProjectActions;
  label: string;
}) {
  const trigger = useRef<HTMLElement>(null);
  const selected = useRef(false);
  if (!actions) return children;
  return (
    <ContextMenu.Root onOpenChange={open => { if (open) selected.current = false; }}>
      <ContextMenu.Trigger asChild ref={trigger}>{children}</ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content className="project-menu" aria-label={`${label} actions`} onCloseAutoFocus={event => {
          event.preventDefault();
          if (!selected.current) trigger.current?.focus();
        }}>
          <ContextMenu.Item className="project-menu-item" disabled={!actions.createTask} onSelect={() => {
            selected.current = true;
            actions.createTask?.();
          }}>
            <Plus size={16} aria-hidden="true" /> New task
          </ContextMenu.Item>
          <ContextMenu.Separator className="project-menu-separator" />
          <ContextMenu.Item className="project-menu-item" onSelect={() => {
            selected.current = true;
            actions.archive(trigger.current);
          }}>
            <Archive size={16} aria-hidden="true" /> Archive project
          </ContextMenu.Item>
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}
