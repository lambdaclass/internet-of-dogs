/** Taking one's own report off the community map asks first. */

import React from 'react';
import { act, screen, userEvent, waitFor } from '@testing-library/react-native';

import { CommunityReportCard } from '../src/components/map/CommunityReportCard';
import { reply } from '../test-utils/fetch';
import { communityReport, reportDetail } from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import { renderWithServices } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

const REPORT = communityReport('bobby');
const MINE = reportDetail(REPORT, { can_manage: true });
const GET_REPORT = 'GET /api/v1/community/reports/bobby';
const RESOLVE = 'POST /api/v1/community/reports/bobby/resolve';

afterEach(() => jest.restoreAllMocks());

async function start(detail = MINE) {
  const context = createTestServices({
    routes: {
      [GET_REPORT]: reply(200, { report: detail }),
      [RESOLVE]: reply(200, { report: { ...MINE, status: 'reunited' } }),
    },
  });
  await renderWithServices(
    <CommunityReportCard report={REPORT} now={Date.now()} onClose={() => {}} />,
    context.services,
  );
  return { ...context, alerts: spyOnAlert(), user: userEvent.setup() };
}

it('says what it does, and does nothing until it is confirmed', async () => {
  const { user, alerts, fetch } = await start();
  await user.press(await screen.findByTestId('resolve-report'));

  expect(alerts.alert).toHaveBeenCalledTimes(1);
  expect(alerts.alert).toHaveBeenCalledWith(
    'Mark this report as resolved?',
    'This removes the report from the community map and cannot be undone.',
    [
      expect.objectContaining({ text: 'Cancel', style: 'cancel' }),
      expect.objectContaining({ text: 'Mark as resolved' }),
    ],
  );
  expect(fetch.requests(RESOLVE)).toHaveLength(0);

  await act(async () => alerts.button('Mark as resolved').onPress?.());
  await waitFor(() => expect(fetch.requests(RESOLVE)).toHaveLength(1));
});

it('Cancel leaves the report as it is', async () => {
  const { user, alerts, fetch } = await start();
  await user.press(await screen.findByTestId('resolve-report'));
  await act(async () => alerts.button('Cancel').onPress?.());

  expect(fetch.requests(RESOLVE)).toHaveLength(0);
  expect(screen.getByTestId('resolve-report')).toBeEnabled();
});

it("is not offered for somebody else's report", async () => {
  await start(reportDetail(REPORT, { contact_info: '555-0100' }));
  expect(await screen.findByText('Contact: 555-0100')).toBeOnTheScreen();
  expect(screen.queryByTestId('resolve-report')).not.toBeOnTheScreen();
});
