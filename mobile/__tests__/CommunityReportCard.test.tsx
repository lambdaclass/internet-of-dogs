/** What can be done with a report: edit or resolve one's own, answer one, flag one. */

import React, { useState } from 'react';
import { act, screen, userEvent, waitFor } from '@testing-library/react-native';

import { CommunityReportCard } from '../src/components/map/CommunityReportCard';
import type { UpdateDraft } from '../src/components/map/ReportUpdateForm';
import type {
  CommunityReportDetail,
  CommunityReportUpdate,
} from '../src/domain/types';
import type { FetchResponse } from '../src/api/client';
import { queryKeys } from '../src/api/queryKeys';
import { reply, type Reply } from '../test-utils/fetch';
import {
  communityReport,
  minutesAgo,
  reportDetail,
} from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import { renderWithServices } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

const REPORT = communityReport('bobby');
const MINE = reportDetail(REPORT, { can_manage: true });
const GET_REPORT = 'GET /api/v1/community/reports/bobby';
const RESOLVE = 'POST /api/v1/community/reports/bobby/resolve';
const ADD = 'POST /api/v1/community/reports/bobby/updates';
const FLAG = 'POST /api/v1/community/reports/bobby/flag';
const THEIRS = reportDetail(REPORT, { contact_info: '555-0100' });
const PLACE = { latitude: -34.61234567, longitude: -418.39 };

const update = (
  id: string,
  overrides: Partial<CommunityReportUpdate> = {},
): CommunityReportUpdate => ({
  id,
  kind: 'comment',
  author_name: 'Member',
  body: 'Shared it',
  latitude: null,
  longitude: null,
  observed_at: null,
  created_at: new Date().toISOString(),
  linked_report: null,
  ...overrides,
});

const onEdit = jest.fn();
beforeEach(() => onEdit.mockClear());

/** The card with the part of the map screen that keeps the draft. */
function Card({ place }: { place: typeof PLACE | null }) {
  const [draft, setDraft] = useState<UpdateDraft | null>(null);
  return (
    <CommunityReportCard
      report={REPORT}
      now={Date.now()}
      draft={draft && { ...draft, place }}
      onDraftChange={setDraft}
      onEdit={onEdit}
      onClose={() => {}}
    />
  );
}

afterEach(() => jest.restoreAllMocks());

async function start(
  detail = MINE,
  routes: Record<string, Reply | Reply[]> = {},
  place: typeof PLACE | null = null,
) {
  const context = createTestServices({
    routes: {
      [GET_REPORT]: reply(200, { report: detail }),
      [RESOLVE]: reply(200, { report: { ...MINE, status: 'reunited' } }),
      ...routes,
    },
  });
  await renderWithServices(<Card place={place} />, context.services);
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
  // Over, once the answer is in: there is nothing more to add to it.
  await waitFor(() => expect(screen.queryByTestId('write-update')).toBeNull());
});

it('Cancel leaves the report as it is', async () => {
  const { user, alerts, fetch } = await start();
  await user.press(await screen.findByTestId('resolve-report'));
  await act(async () => alerts.button('Cancel').onPress?.());

  expect(fetch.requests(RESOLVE)).toHaveLength(0);
  expect(screen.getByTestId('resolve-report')).toBeEnabled();
});

it("is not offered for somebody else's report", async () => {
  await start(THEIRS);
  expect(await screen.findByText('Contact: 555-0100')).toBeOnTheScreen();
  expect(screen.queryByTestId('resolve-report')).not.toBeOnTheScreen();
});

describe('editing', () => {
  const edit = () => screen.findByRole('button', { name: 'Edit your report' });

  it("is offered for one's own report, with what only its detail has", async () => {
    const mine = { ...MINE, contact_info: '555-0100' };
    const { user } = await start(mine);
    await user.press(await edit());
    expect(onEdit).toHaveBeenCalledTimes(1);
    expect(onEdit).toHaveBeenCalledWith(mine);
  });

  it('is offered for an expired one, which it brings back', async () => {
    await start({ ...MINE, status: 'expired' });
    expect(await edit()).toBeEnabled();
    expect(screen.queryByTestId('write-update')).toBeNull();
  });

  it("is not offered once the dog is back, nor for somebody else's", async () => {
    await start({ ...MINE, status: 'reunited' });
    expect(await screen.findByText(/^Reported by you/)).toBeOnTheScreen();
    expect(screen.queryByTestId('edit-report')).toBeNull();
    await screen.unmount();

    await start(THEIRS);
    expect(await screen.findByText('Contact: 555-0100')).toBeOnTheScreen();
    expect(screen.queryByTestId('edit-report')).toBeNull();
  });
});

const cached = (services: ReturnType<typeof createTestServices>['services']) =>
  services.queryClient.getQueryData<CommunityReportDetail>(
    queryKeys.communityReport('bobby'),
  );
const post = () => screen.getByTestId('post-update');

describe('a comment', () => {
  it('is posted, and shown at once without asking for the report again', async () => {
    const { user, fetch, services } = await start(
      reportDetail(REPORT, { updates: [update('old')], update_count: 1 }),
      { [ADD]: reply(201, { update: update('new', { body: 'Seen it?' }) }) },
    );
    await user.press(
      await screen.findByRole('button', {
        name: 'Add a comment or a sighting',
      }),
    );
    expect(screen.getByText(/Everyone can read this/)).toBeOnTheScreen();
    expect(screen.queryByTestId('update-hours-ago-0')).toBeNull();
    expect(post()).toBeDisabled();
    await user.type(screen.getByLabelText('Message'), '   ');
    expect(post()).toBeDisabled();
    await user.type(screen.getByLabelText('Message'), 'Seen it? ');
    await user.press(screen.getByRole('button', { name: 'Post comment' }));

    expect(await screen.findByTestId('report-update-new')).toHaveTextContent(
      /Member commented.*Seen it\?/,
    );
    expect(screen.getByTestId('report-update-old')).toBeOnTheScreen();
    expect(screen.queryByTestId('report-update-form')).toBeNull();
    expect(fetch.requests(ADD).map(({ json }) => json)).toEqual([
      { kind: 'comment', body: 'Seen it?', author_name: null },
    ]);
    expect(cached(services)).toMatchObject({
      update_count: 2,
      updates: [{ id: 'old' }, { id: 'new' }],
    });
    expect(fetch.requests(GET_REPORT)).toHaveLength(1);
  });

  it('is signed with a name when one is given', async () => {
    const { user, fetch } = await start(MINE, {
      [ADD]: reply(201, { update: update('new') }),
    });
    await user.press(await screen.findByTestId('write-update'));
    await user.type(screen.getByTestId('update-body'), 'Thank you');
    await user.type(screen.getByLabelText('Your name, optional'), ' Ana ');
    await user.press(post());
    await waitFor(() =>
      expect(fetch.requests(ADD)[0]?.json).toMatchObject({
        author_name: 'Ana',
      }),
    );
    expect(await screen.findByTestId('report-update-new')).toBeOnTheScreen();
  });

  it('is not shown twice when the live feed was faster', async () => {
    const { user, services } = await start(THEIRS, {
      [ADD]: reply(201, { update: update('new') }),
    });
    await user.press(await screen.findByTestId('write-update'));
    await user.type(screen.getByTestId('update-body'), 'Shared it');
    await act(async () => {
      services.queryClient.setQueryData(queryKeys.communityReport('bobby'), {
        ...THEIRS,
        updates: [update('new')],
        update_count: 1,
      });
    });
    await user.press(post());
    expect(await screen.findByTestId('report-update-new')).toBeOnTheScreen();
    expect(cached(services)).toMatchObject({
      update_count: 1,
      updates: [{ id: 'new' }],
    });
  });

  it('is sent once, and cannot be changed on its way', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    const { user, fetch } = await start(THEIRS, {
      [ADD]: () =>
        new Promise<FetchResponse>(resolve => {
          respond = resolve;
        }),
    });
    await user.press(await screen.findByTestId('write-update'));
    await user.type(screen.getByTestId('update-body'), 'Shared it');
    await user.press(post());
    expect(post()).toBeBusy();
    expect(screen.getByTestId('update-body')).toHaveProp('editable', false);
    expect(screen.getByTestId('cancel-update')).toBeDisabled();
    await user.press(post());
    expect(fetch.requests(ADD)).toHaveLength(1);

    // Left without an answer, it would time out after the end of the tests.
    await act(async () => respond(reply(201, { update: update('new') })));
    expect(await screen.findByTestId('report-update-new')).toBeOnTheScreen();
    expect(fetch.requests(ADD)).toHaveLength(1);
  });

  it('keeps what was written when it fails', async () => {
    const { user, alerts } = await start(THEIRS, {
      [ADD]: [
        reply(429, { error: 'Too many' }, { 'retry-after': '60' }),
        reply(201, { update: update('new') }),
      ],
    });
    await user.press(await screen.findByTestId('write-update'));
    await user.type(screen.getByTestId('update-body'), 'Shared it');
    await user.press(post());
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenCalledWith(
        'Could not post your comment',
        'Too many posts from here. Try again in 1 min.',
      ),
    );
    await waitFor(() => expect(post()).toBeEnabled());
    expect(screen.getByTestId('update-body')).toHaveProp('value', 'Shared it');
    await user.press(post());
    expect(await screen.findByTestId('report-update-new')).toBeOnTheScreen();
  });

  it('says that the report is over, and then shows it so', async () => {
    const { user, alerts } = await start(THEIRS, {
      [GET_REPORT]: [
        reply(200, { report: THEIRS }),
        reply(200, {
          report: { ...THEIRS, status: 'expired', contact_info: null },
        }),
      ],
      [ADD]: reply(409, { error: 'This report is no longer active' }),
    });
    await user.press(await screen.findByTestId('write-update'));
    await user.type(screen.getByTestId('update-body'), 'Shared it');
    await user.press(post());
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenCalledWith(
        'Could not post your comment',
        'This report is no longer active',
      ),
    );
    await waitFor(() =>
      expect(screen.queryByTestId('report-update-form')).toBeNull(),
    );
    expect(screen.queryByTestId('write-update')).toBeNull();
    expect(screen.queryByTestId('flag-report')).toBeNull();
  });

  it('can be given up', async () => {
    const { user, fetch } = await start(THEIRS);
    await user.press(await screen.findByTestId('write-update'));
    await user.type(screen.getByTestId('update-body'), 'Shared it');
    await user.press(screen.getByTestId('cancel-update'));
    expect(screen.getByText('Contact: 555-0100')).toBeOnTheScreen();
    expect(fetch.requests(ADD)).toHaveLength(0);
  });
});

describe('a sighting', () => {
  it('needs a place on the map', async () => {
    const { user } = await start(THEIRS);
    await user.press(await screen.findByTestId('write-update'));
    await user.press(
      screen.getByRole('radio', { name: 'What to add: I saw it' }),
    );
    await user.type(screen.getByTestId('update-body'), 'Running north');
    expect(screen.getByText(/^Tap the map where you saw/)).toBeOnTheScreen();
    expect(
      screen.getByRole('button', { name: 'Post sighting' }),
    ).toBeDisabled();
  });

  it('is sent with its place and how long ago it was', async () => {
    const seen = update('new', {
      kind: 'sighting',
      observed_at: minutesAgo(360),
    });
    const { user, fetch } = await start(
      THEIRS,
      { [ADD]: reply(201, { update: seen }) },
      PLACE,
    );
    await user.press(await screen.findByTestId('write-update'));
    await user.press(screen.getByTestId('update-kind-sighting'));
    await user.press(
      screen.getByRole('radio', { name: 'Seen how long ago: 6 h' }),
    );
    await user.type(screen.getByTestId('update-body'), 'Running north');
    await user.press(screen.getByRole('button', { name: 'Post sighting' }));

    expect(await screen.findByTestId('report-update-new')).toHaveTextContent(
      /Member saw the dog 6 h ago/,
    );
    const sent = fetch.requests(ADD)[0]?.json as { observed_at: string };
    expect(sent).toEqual({
      kind: 'sighting',
      body: 'Running north',
      author_name: null,
      latitude: -34.612346,
      longitude: -58.39,
      observed_at: expect.any(String),
    });
    expect(
      Math.round((Date.now() - Date.parse(sent.observed_at)) / 60_000),
    ).toBe(360);
  });
});

describe('flagging', () => {
  const flag = () => screen.findByRole('button', { name: /^Flag this report/ });

  it('asks first, then thanks and cannot be repeated', async () => {
    const { user, alerts, fetch } = await start(THEIRS, {
      [FLAG]: reply(200, { flagged: true }),
    });
    await user.press(await flag());
    expect(alerts.alert).toHaveBeenLastCalledWith(
      'Flag this report?',
      'Flag spam, scams or abuse. An administrator will review it.',
      [
        expect.objectContaining({ text: 'Cancel', style: 'cancel' }),
        expect.objectContaining({ text: 'Flag report' }),
      ],
    );
    await act(async () => alerts.button('Cancel').onPress?.());
    expect(fetch.requests(FLAG)).toHaveLength(0);

    await act(async () => alerts.button('Flag report').onPress?.());
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenLastCalledWith(
        'Thank you',
        'An administrator will review this report.',
      ),
    );
    expect(fetch.requests(FLAG).map(({ body }) => body)).toEqual([undefined]);
    expect(
      await screen.findByRole('button', { name: 'Report flagged' }),
    ).toBeDisabled();
  });

  it.each([
    [404, 'Report not found', {}, 'Report not found', 2],
    [
      409,
      'This report is no longer active',
      {},
      'This report is no longer active',
      2,
    ],
    [
      429,
      'Too many requests, try again later',
      { 'retry-after': '3000' },
      'Too many posts from here. Try again in 50 min.',
      1,
    ],
  ])(
    'says why it failed (%i)',
    async (status, error, headers, message, loads) => {
      const { user, alerts, fetch } = await start(THEIRS, {
        [FLAG]: reply(status, { error }, headers),
      });
      await user.press(await flag());
      await act(async () => alerts.button('Flag report').onPress?.());
      await waitFor(() =>
        expect(alerts.alert).toHaveBeenLastCalledWith(
          'Could not flag the report',
          message,
        ),
      );
      // Over or gone: what is shown of it is asked for again.
      await waitFor(() =>
        expect(fetch.requests(GET_REPORT)).toHaveLength(loads),
      );
      await waitFor(() =>
        expect(screen.getByTestId('flag-report')).toBeEnabled(),
      );
    },
  );

  it("is not offered for one's own report, nor for one that is over", async () => {
    await start(MINE);
    expect(await screen.findByTestId('write-update')).toBeOnTheScreen();
    expect(screen.queryByTestId('flag-report')).toBeNull();
    await screen.unmount();

    await start({ ...THEIRS, status: 'reunited' });
    expect(await screen.findByText('Contact: 555-0100')).toBeOnTheScreen();
    expect(screen.queryByTestId('flag-report')).toBeNull();
    expect(screen.queryByTestId('write-update')).toBeNull();
  });
});
