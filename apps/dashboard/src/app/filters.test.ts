import { matchesMember, matchesText, type Filters } from './filters';

const filters: Filters = { text: '  REVIEW ', member: 'member-1', chip: { board: 'all', team: 'all', messages: 'all', activity: 'all' } };

test('text filtering ignores surrounding whitespace and letter case', () => {
  expect(matchesText(filters, 'Ready for review')).toBe(true);
  expect(matchesText(filters, 'Ready to start')).toBe(false);
});

test('member filtering matches any relevant participant', () => {
  expect(matchesMember(filters, 'member-2', 'member-1')).toBe(true);
  expect(matchesMember(filters, 'member-2')).toBe(false);
  expect(matchesMember({ ...filters, member: '' }, null)).toBe(true);
});
