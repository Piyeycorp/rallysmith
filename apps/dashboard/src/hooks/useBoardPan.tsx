import { useCallback, useEffect, useRef, useState, type PointerEvent } from 'react';

interface Gesture {
  pointer: number;
  x: number;
  left: number;
  element: HTMLDivElement;
  moved: boolean;
}

/** Mouse panning covers the board viewport, including empty space below its lanes. */
export function useBoardPan(enabled: boolean, onActiveChange: (active: boolean) => void) {
  const gesture = useRef<Gesture | null>(null);
  const notify = useRef(onActiveChange);
  notify.current = onActiveChange;
  const [panning, setPanning] = useState(false);

  const finish = useCallback(() => {
    const current = gesture.current;
    gesture.current = null;
    if (!current) return;
    if (current.element.hasPointerCapture(current.pointer)) current.element.releasePointerCapture(current.pointer);
    if (current.moved) {
      setPanning(false);
      notify.current(false);
    }
  }, []);

  useEffect(() => finish, [enabled, finish]);

  const end = (event: PointerEvent<HTMLDivElement>) => {
    if (gesture.current?.pointer === event.pointerId) finish();
  };

  return {
    panning,
    handlers: {
      onPointerDown: (event: PointerEvent<HTMLDivElement>) => {
        if (!enabled || gesture.current || event.pointerType !== 'mouse' || event.button !== 0 || !event.isPrimary
          || event.ctrlKey || event.shiftKey || event.altKey || event.metaKey) return;
        const target = event.target;
        if (!(target instanceof Element)
          || target.closest('button, a, input, textarea, select, [role="button"], [role="checkbox"], [role="radio"], [contenteditable]:not([contenteditable="false"])')) return;
        const element = event.currentTarget;
        if (element.scrollWidth <= element.clientWidth) return;
        gesture.current = { pointer: event.pointerId, x: event.clientX, left: element.scrollLeft, element, moved: false };
        element.setPointerCapture(event.pointerId);
        event.preventDefault();
      },
      onPointerMove: (event: PointerEvent<HTMLDivElement>) => {
        const current = gesture.current;
        if (!current || current.pointer !== event.pointerId) return;
        const distance = event.clientX - current.x;
        if (!current.moved && Math.abs(distance) < 6) return;
        if (!current.moved) {
          current.moved = true;
          setPanning(true);
          notify.current(true);
        }
        current.element.scrollLeft = current.left - distance;
        event.preventDefault();
      },
      onPointerUp: end,
      onPointerCancel: end,
      onLostPointerCapture: end,
    },
  };
}
