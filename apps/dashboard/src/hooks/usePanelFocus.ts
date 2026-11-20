import { useEffect, useRef, type KeyboardEvent } from 'react';

export function usePanelFocus(onClose: () => void) {
  const ref = useRef<HTMLElement>(null);
  useEffect(() => { ref.current?.querySelector<HTMLElement>('[data-autofocus]')?.focus(); }, []);
  const onKeyDown = (event: KeyboardEvent) => { if (event.key === 'Escape') { event.preventDefault(); onClose(); } };
  return { ref, onKeyDown };
}
