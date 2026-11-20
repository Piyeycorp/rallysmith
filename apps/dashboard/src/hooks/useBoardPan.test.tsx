import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useBoardPan } from './useBoardPan';

class TestPointerEvent extends MouseEvent {
  pointerId: number;
  pointerType: string;
  isPrimary: boolean;
  constructor(type: string, init: PointerEventInit = {}) {
    super(type, init);
    this.pointerId = init.pointerId ?? 1;
    this.pointerType = init.pointerType ?? 'mouse';
    this.isPrimary = init.isPrimary ?? true;
  }
}

beforeAll(() => { vi.stubGlobal('PointerEvent', TestPointerEvent); });
afterAll(() => { vi.unstubAllGlobals(); });
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

function Fixture({ enabled = true, change = (_active: boolean) => {} }) {
  const pan = useBoardPan(enabled, change);
  return <div data-testid="scroll" data-panning={pan.panning} {...pan.handlers}>
    <div className="lanes"><section><span data-testid="blank">No tasks reported</span>
      <button onClick={() => change(false)}>Task card</button><button>Expand lane</button>
      <input aria-label="Control" /><a href="#help">Help</a>
    </section></div><span data-testid="outside">Outside the board</span>
  </div>;
}

function setup(enabled = true) {
  const change = vi.fn();
  const view = render(<Fixture enabled={enabled} change={change} />);
  const scroll = screen.getByTestId('scroll');
  Object.defineProperties(scroll, { scrollWidth: { value: 1000, configurable: true }, clientWidth: { value: 400, configurable: true } });
  scroll.scrollLeft = 100;
  scroll.scrollTop = 40;
  scroll.setPointerCapture = vi.fn();
  scroll.hasPointerCapture = vi.fn(() => true);
  scroll.releasePointerCapture = vi.fn();
  return { scroll, change, ...view };
}

test('blank board space pans horizontally after the threshold and releases on pointer up', () => {
  const { scroll, change } = setup();
  fireEvent.pointerDown(screen.getByTestId('blank'), { button: 0, clientX: 200, pointerId: 7 });
  fireEvent.pointerMove(scroll, { clientX: 197, pointerId: 7 });
  expect(scroll.scrollLeft).toBe(100);
  expect(change).not.toHaveBeenCalled();
  fireEvent.pointerMove(scroll, { clientX: 140, pointerId: 7 });
  expect(scroll.scrollLeft).toBe(160);
  expect(scroll.scrollTop).toBe(40);
  expect(scroll.dataset.panning).toBe('true');
  expect(change).toHaveBeenCalledExactlyOnceWith(true);
  fireEvent.pointerUp(scroll, { pointerId: 7 });
  expect(scroll.dataset.panning).toBe('false');
  expect(change).toHaveBeenLastCalledWith(false);
  expect(scroll.releasePointerCapture).toHaveBeenCalledWith(7);
  fireEvent.pointerMove(scroll, { clientX: 80, pointerId: 7 });
  expect(scroll.scrollLeft).toBe(160);
});

test('task cards and other interactive controls keep their pointer and click behavior', () => {
  const { scroll, change } = setup();
  for (const target of [screen.getByText('Task card'), screen.getByText('Expand lane'), screen.getByLabelText('Control'), screen.getByText('Help')]) {
    fireEvent.pointerDown(target, { button: 0, clientX: 200 });
    fireEvent.pointerMove(scroll, { clientX: 90 });
    fireEvent.pointerUp(scroll);
  }
  expect(scroll.scrollLeft).toBe(100);
  expect(scroll.setPointerCapture).not.toHaveBeenCalled();
  expect(change).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText('Task card'));
  expect(change).toHaveBeenCalledExactlyOnceWith(false);
});

test('empty viewport space below the lanes also pans the board', () => {
  const { scroll } = setup();
  fireEvent.pointerDown(scroll, { button: 0, clientX: 240 });
  fireEvent.pointerMove(scroll, { clientX: 120 });
  expect(scroll.scrollLeft).toBe(220);
  fireEvent.pointerUp(scroll);
  fireEvent.pointerDown(screen.getByTestId('outside'), { button: 0, clientX: 240 });
  fireEvent.pointerMove(scroll, { clientX: 180 });
  expect(scroll.scrollLeft).toBe(280);
  fireEvent.pointerUp(scroll);
});

test('native touch gestures, modified clicks and secondary pointers are left alone', () => {
  const { scroll, change } = setup();
  for (const options of [{ pointerType: 'touch' }, { button: 1 }, { button: 2 }, { isPrimary: false }, { ctrlKey: true }, { shiftKey: true }, { altKey: true }, { metaKey: true }]) {
    fireEvent.pointerDown(screen.getByTestId('blank'), { button: 0, clientX: 200, ...options });
    fireEvent.pointerMove(scroll, { clientX: 90 });
    fireEvent.pointerUp(scroll);
  }
  expect(scroll.scrollLeft).toBe(100);
  expect(change).not.toHaveBeenCalled();
});

test('capture loss and cancellation stop panning without accepting a different pointer', () => {
  const { scroll, change } = setup();
  for (const end of ['pointerCancel', 'lostPointerCapture'] as const) {
    fireEvent.pointerDown(screen.getByTestId('blank'), { button: 0, clientX: 200, pointerId: 7 });
    fireEvent.pointerMove(scroll, { clientX: 10, pointerId: 8 });
    expect(scroll.dataset.panning).toBe('false');
    fireEvent.pointerMove(scroll, { clientX: 160, pointerId: 7 });
    fireEvent[end](scroll, { pointerId: 7 });
    const position = scroll.scrollLeft;
    expect(scroll.dataset.panning).toBe('false');
    expect(change).toHaveBeenLastCalledWith(false);
    fireEvent.pointerMove(scroll, { clientX: 10, pointerId: 7 });
    expect(scroll.scrollLeft).toBe(position);
  }
});

test('a board that fits and non-board tabs do not capture dragging', () => {
  const { scroll, change, rerender } = setup();
  Object.defineProperty(scroll, 'scrollWidth', { value: 400 });
  fireEvent.pointerDown(screen.getByTestId('blank'), { button: 0, clientX: 200 });
  fireEvent.pointerMove(scroll, { clientX: 90 });
  expect(scroll.scrollLeft).toBe(100);
  expect(scroll.setPointerCapture).not.toHaveBeenCalled();
  Object.defineProperty(scroll, 'scrollWidth', { value: 1000 });
  rerender(<Fixture enabled={false} change={change} />);
  fireEvent.pointerDown(screen.getByTestId('blank'), { button: 0, clientX: 200 });
  fireEvent.pointerMove(scroll, { clientX: 90 });
  expect(scroll.scrollLeft).toBe(100);
});

test('leaving the board or unmounting clears active panning', () => {
  const { scroll, change, rerender, unmount } = setup();
  fireEvent.pointerDown(screen.getByTestId('blank'), { button: 0, clientX: 200 });
  fireEvent.pointerMove(scroll, { clientX: 90 });
  rerender(<Fixture enabled={false} change={change} />);
  expect(change).toHaveBeenLastCalledWith(false);
  expect(scroll.dataset.panning).toBe('false');
  rerender(<Fixture change={change} />);
  fireEvent.pointerDown(screen.getByTestId('blank'), { button: 0, clientX: 200 });
  fireEvent.pointerMove(scroll, { clientX: 90 });
  unmount();
  expect(change).toHaveBeenLastCalledWith(false);
});
