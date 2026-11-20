import { AnimatePresence, motion } from 'motion/react';
import { Icon } from './Icon';

export interface ToastItem { id: string; text: string; tone?: 'bad'; action?: { label: string; run: () => void } }

export function Toasts({ items, onDismiss }: { items: ToastItem[]; onDismiss: (id: string) => void }) {
  return (
    <div className="toasts" role="status" aria-live="polite">
      <AnimatePresence initial={false}>
        {items.map(t => (
          <motion.div key={t.id} className="toast" data-tone={t.tone} layout
            initial={{ opacity: 0, y: 12 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: 8 }} transition={{ duration: 0.18 }}>
            <span style={{ flex: 1 }}>{t.text}</span>
            {t.action && <button type="button" className="link" onClick={() => { t.action!.run(); onDismiss(t.id); }}>{t.action.label}</button>}
            <button type="button" className="icon-btn" style={{ width: 28, height: 28 }} aria-label="Dismiss" onClick={() => onDismiss(t.id)}><Icon name="close" size={14} /></button>
          </motion.div>
        ))}
      </AnimatePresence>
    </div>
  );
}
