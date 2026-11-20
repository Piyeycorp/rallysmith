import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { fixture } from '@/fixtures/workspace.fixture';
import { CreatePanel } from './CreatePanel';

afterEach(cleanup);

test('new task generates UUIDs and preserves them when retrying unchanged fields', async () => {
  const team = fixture.projects[0].teams[0];
  const create = vi.fn().mockResolvedValue('Temporary failure');
  render(<CreatePanel teams={[{ ...team, view: team.view! }]} onClose={() => {}} onDirty={() => {}} onCreate={create} />);
  expect(screen.queryByLabelText(/Task ID/)).toBeNull();
  for (const [label, value] of [['Title', 'Readable title'], ['Goal', 'Readable goal'], ['Scope', 'One file'], ['Acceptance criteria (one per line, up to eight)', 'A verified result']]) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Create task' })); });
  const first = create.mock.calls[0][0];
  const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
  expect(first.task_id).toMatch(uuid);
  expect(first.request_id).toMatch(uuid);
  expect(first.task_id).not.toBe(first.request_id);
  expect(first.title).toBe('Readable title');
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Create task' })); });
  expect(create.mock.calls[1][0]).toEqual(first);
  fireEvent.change(screen.getByLabelText('Title'), { target: { value: 'Revised title' } });
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Create task' })); });
  expect(create.mock.calls[2][0].task_id).toMatch(uuid);
  expect(create.mock.calls[2][0].task_id).not.toBe(first.task_id);
});
