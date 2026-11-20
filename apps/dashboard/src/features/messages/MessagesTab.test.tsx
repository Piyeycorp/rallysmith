import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { Filters } from '@/app/filters';
import { NamesContext } from '@/contexts/NamesContext';
import type { Message } from '@/data/types';
import { MessagesTab } from './MessagesTab';

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

const project = crypto.randomUUID();
const filters: Filters = { text: '', member: '', chip: { board: 'all', team: 'all', messages: 'all', activity: 'all' } };
const view = (label: string) => fireEvent.click(within(screen.getByRole('group', { name: 'Message views' })).getByRole('button', { name: label }));
const onStatusChange = vi.fn();

function renderBreakdown() {
  const mara = crypto.randomUUID(), nico = crypto.randomUUID(), sora = crypto.randomUUID(), iris = crypto.randomUUID();
  const names = new Map([[mara, 'Mara'], [nico, 'Nico'], [sora, 'Sora'], [iris, 'Iris']]);
  const message = (sender: string, recipient: string, state: string): Message => ({
    message_id: crypto.randomUUID(), sender, recipient, state,
    receipt_at: state === 'stored' ? null : '2026-11-20T20:00:00Z',
    acknowledged_at: state === 'acknowledged' ? '2026-11-20T20:00:01Z' : null,
  });
  const messages = [
    ...Array.from({ length: 3 }, () => message(mara, nico, 'received')),
    ...Array.from({ length: 2 }, () => message(sora, nico, 'received')),
    message(mara, nico, 'stored'),
    message(mara, nico, 'acknowledged'),
    message(mara, sora, 'received'),
    message(mara, iris, 'acknowledged'),
    message(nico, iris, 'stored'),
  ];
  const { container } = render(
    <NamesContext.Provider value={names}>
      <MessagesTab project={project} memberIds={[mara, nico, sora, iris]} messages={messages} live={false} filters={filters} onStatusChange={onStatusChange} />
    </NamesContext.Provider>,
  );
  return () => container.querySelectorAll('details.row-card');
}

test('delivery count badges open the exact route and state', () => {
  const rows = renderBreakdown();
  const badgeCases = [
    ['View 5 messages from Mara to Nico', '5 messages', [2, 2, 2, 1, 3]],
    ['View 1 message awaiting receipt from Mara to Nico', '1 message awaiting receipt', [1]],
    ['View 3 messages awaiting ack from Mara to Nico', '3 messages awaiting ack', [2, 2, 2]],
    ['View 1 acknowledged message from Mara to Nico', '1 acknowledged message', [3]],
  ] as const;
  expect(screen.getByRole('heading', { name: 'Recipients for Mara' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Mara 7 messages' })).toBeTruthy();
  for (const [label, summary, completedSteps] of badgeCases) {
    const badge = screen.getByRole('button', { name: label });
    expect(badge.textContent).toBe(String(completedSteps.length));
    fireEvent.click(badge);
    expect(document.activeElement).toBe(screen.getByRole('heading', { name: 'Mara → Nico' }));
    expect(within(screen.getByRole('heading', { name: 'Mara → Nico' }).parentElement!).getByText(summary)).toBeTruthy();
    expect([...rows()].map(row => row.querySelectorAll('li[data-done="true"]').length)).toEqual(completedSteps);
    fireEvent.click(screen.getByRole('button', { name: 'Back to senders' }));
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Mara 7 messages' }));
  }
  view('By recipient');
  expect(screen.getByRole('heading', { name: 'Senders to Nico' })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'View 2 messages awaiting ack from Sora to Nico' }));
  expect(screen.getByRole('heading', { name: 'Sora → Nico' })).toBeTruthy();
  expect(rows()).toHaveLength(2);
});

test('a breakdown shows only peers with a message on the selected route', () => {
  renderBreakdown();
  fireEvent.click(screen.getByRole('button', { name: 'Nico 1 message' }));
  expect(screen.getAllByRole('rowheader').map(row => row.textContent)).toEqual(['Iris']);
  expect(screen.getByRole('button', { name: 'View 1 message awaiting receipt from Nico to Iris' })).toBeTruthy();
  view('By recipient');
  fireEvent.click(screen.getByRole('button', { name: 'Iris 2 messages' }));
  expect(screen.getAllByRole('rowheader').map(row => row.textContent)).toEqual(['Mara', 'Nico']);
  expect(screen.getByRole('button', { name: 'View 1 acknowledged message from Mara to Iris' })).toBeTruthy();
});

test('pending filters affect participant and route lists independently', () => {
  const rows = renderBreakdown();
  const people = () => screen.getByRole('switch', { name: 'Pending only for senders' });
  const routes = () => screen.getByRole('switch', { name: 'Pending only for message routes' });
  const columns = () => screen.getAllByRole('columnheader').map(header => header.textContent);
  const allColumns = ['Recipient', 'All messages', 'Awaiting receipt', 'Awaiting ack', 'Acknowledged'];
  expect(columns()).toEqual(allColumns);
  expect(screen.getByRole('button', { name: 'Iris 0 messages' })).toBeTruthy();
  expect(screen.getByRole('rowheader', { name: 'Iris' })).toBeTruthy();

  fireEvent.click(routes());
  expect(screen.getByRole('button', { name: 'Iris 0 messages' })).toBeTruthy();
  expect(screen.queryByRole('rowheader', { name: 'Iris' })).toBeNull();
  expect(columns()).toEqual(allColumns);
  const nico = within(screen.getByRole('rowheader', { name: 'Nico' }).closest('tr')!);
  expect(nico.getAllByRole('cell').map(cell => cell.textContent)).toEqual(['5', '1', '3', '1']);
  fireEvent.click(nico.getByRole('button', { name: 'View 5 messages from Mara to Nico' }));
  expect(rows()).toHaveLength(5);
  fireEvent.click(screen.getByRole('button', { name: 'Back to senders' }));

  fireEvent.click(people());
  expect(screen.queryByRole('button', { name: /^Iris / })).toBeNull();
  expect(screen.getByRole('button', { name: 'Mara 5 pending' })).toBeTruthy();
  fireEvent.click(routes());
  expect(screen.getByRole('rowheader', { name: 'Iris' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'View 1 acknowledged message from Mara to Iris' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: /^Iris / })).toBeNull();
});

test('message pagination reaches the entire history and filters search all pages', () => {
  const sender = crypto.randomUUID(), recipient = crypto.randomUUID();
  const messages = Array.from({ length: 151 }, (_, i) => ({
    message_id: crypto.randomUUID(), sender, recipient, state: 'stored',
    kind: i === 150 ? 'coordination' : 'handoff',
  }));
  const { container, rerender } = render(<MessagesTab project={project} memberIds={[sender, recipient]} messages={messages} live={false} filters={filters} onStatusChange={onStatusChange} />);
  view('Message list');
  expect(container.querySelectorAll('details.row-card')).toHaveLength(50);
  expect(screen.getByText('1–50 of 151')).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Next messages' }));
  fireEvent.click(screen.getByRole('button', { name: 'Next messages' }));
  fireEvent.click(screen.getByRole('button', { name: 'Next messages' }));
  expect(container.querySelectorAll('details.row-card')).toHaveLength(1);
  expect(screen.getByText('151–151 of 151')).toBeTruthy();
  expect((screen.getByRole('button', { name: 'Next messages' }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(screen.getByRole('button', { name: 'Previous messages' }));
  expect(screen.getByText('101–150 of 151')).toBeTruthy();
  rerender(<MessagesTab project={project} memberIds={[sender, recipient]} messages={messages} live={false} filters={{ ...filters, text: 'coordination' }} onStatusChange={onStatusChange} />);
  expect(container.querySelectorAll('details.row-card')).toHaveLength(1);
  expect(screen.queryByRole('navigation', { name: 'Message pages' })).toBeNull();
  expect(screen.queryByText('No matching messages.')).toBeNull();
});

test('the live message body loads on expansion, retries, and renders literal text', async () => {
  const message = { message_id: crypto.randomUUID(), sender: crypto.randomUUID(), recipient: crypto.randomUUID(), state: 'stored' };
  const body = 'Line one\n  <img src=x onerror=alert(1)>\n';
  const request = vi.fn()
    .mockResolvedValueOnce(new Response(null, { status: 503 }))
    .mockResolvedValueOnce(new Response(JSON.stringify({ body })));
  vi.stubGlobal('fetch', request);

  const { container } = render(<MessagesTab project={project} memberIds={[message.sender, message.recipient]} messages={[message]} live filters={filters} onStatusChange={onStatusChange} />);
  view('Message list');
  expect(request).not.toHaveBeenCalled();
  const summary = screen.getByText('View message').closest('summary')!;
  fireEvent.click(summary);
  await screen.findByText('Could not load the message.');
  expect(request).toHaveBeenCalledWith(`/api/messages/${project}/${message.message_id}`, expect.objectContaining({
    credentials: 'same-origin', cache: 'no-store', signal: expect.any(AbortSignal),
  }));
  fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
  expect((await screen.findByLabelText('Message body')).textContent).toBe(body);
  expect(container.querySelector('img')).toBeNull();
  expect(screen.getByText('No receipt recorded')).toBeTruthy();
  expect(screen.getByText('No acknowledgment recorded')).toBeTruthy();

  fireEvent.click(summary);
  await waitFor(() => expect(screen.queryByLabelText('Message body')).toBeNull());
  expect(request.mock.calls[1][1].signal.aborted).toBe(true);
});

test('a read-only development message opens without an API call', async () => {
  const message = { message_id: crypto.randomUUID(), sender: crypto.randomUUID(), recipient: crypto.randomUUID(), state: 'stored' };
  const preview = 'Sample assignment.\nCheck the result.';
  const request = vi.fn();
  vi.stubGlobal('fetch', request);

  render(<MessagesTab project={project} memberIds={[message.sender, message.recipient]} messages={[message]} live={false} filters={filters} onStatusChange={onStatusChange}
    previewBodies={new Map([[message.message_id, preview]])} />);
  view('Message list');
  fireEvent.click(screen.getByText('View message').closest('summary')!);
  expect((await screen.findByLabelText('Message body')).textContent).toBe(preview);
  expect(request).not.toHaveBeenCalled();
});
