import { AlertDialog } from 'radix-ui';
import { Button } from './ui/button';

export interface Confirmation {
  title: string;
  description: string;
  actionLabel: string;
  destructive?: boolean;
  run: () => void;
}

export function ConfirmDialog({ action, onClose, returnFocus }: {
  action: Confirmation | null;
  onClose: () => void;
  returnFocus: HTMLElement | null;
}) {
  return (
    <AlertDialog.Root open={Boolean(action)} onOpenChange={open => { if (!open) onClose(); }}>
      {action && <AlertDialog.Portal>
        <AlertDialog.Overlay className="confirmation-overlay" />
        <AlertDialog.Content className="confirmation-dialog" onCloseAutoFocus={event => {
          event.preventDefault();
          if (returnFocus?.isConnected) returnFocus.focus();
        }}>
          <AlertDialog.Title>{action.title}</AlertDialog.Title>
          <AlertDialog.Description>{action.description}</AlertDialog.Description>
          <div className="confirmation-actions">
            <AlertDialog.Cancel asChild><Button variant="secondary">Cancel</Button></AlertDialog.Cancel>
            <AlertDialog.Action asChild>
              <Button variant={action.destructive ? 'destructive' : 'default'} onClick={action.run}>{action.actionLabel}</Button>
            </AlertDialog.Action>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>}
    </AlertDialog.Root>
  );
}
