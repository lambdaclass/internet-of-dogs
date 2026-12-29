/** What can be done with a report: edit or resolve one's own, answer, link or flag one. */

import React, { useState } from 'react';
import {
  act,
  screen,
  userEvent,
  waitFor,
  within,
} from '@testing-library/react-native';

import { CommunityReportCard } from '../src/components/map/CommunityReportCard';
import type { UpdateDraft } from '../src/components/map/ReportUpdateForm';
import type {
  CommunityReport,
  CommunityReportDetail,
  CommunityReportUpdate,
} from '../src/domain/types';
import type { FetchResponse } from '../src/api/client';
import { queryKeys } from '../src/api/queryKeys';
import { applyWsEvent } from '../src/api/wsCacheSync';
import { reply, type Reply } from '../test-utils/fetch';
import {
  communityReport,
  minutesAgo,
  reportDetail,
} from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import { applyToCache, renderWithServices } from '../test-utils/render';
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
const onSelectReport = jest.fn();
beforeEach(() => jest.clearAllMocks());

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
      onSelectReport={onSelectReport}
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

describe('a link with another report', () => {
  const LIST = 'GET /api/v1/community/reports';
  const found = (id: string, overrides: Partial<CommunityReport> = {}) =>
    communityReport(id, { kind: 'found', ...overrides });
  // `REPORT` is a lost dog at -34.6. A hundredth of a degree is 1.11 km.
  const FAR = found('far', { latitude: -34.7 });
  const NEAR = found('near', { latitude: -34.601 });
  const NAMED = found('named', { latitude: -34.61, pet_name: 'Bobby?' });
  const answer = (...reports: CommunityReport[]) =>
    reply(200, { reports, lost_pets: [] });
  const LINK = update('new', {
    kind: 'match_link',
    linked_report: {
      id: 'near',
      kind: 'found',
      status: 'active',
      pet_name: null,
    },
  });

  async function startLink(routes: Record<string, Reply | Reply[]> = {}) {
    const context = await start(THEIRS, {
      [LIST]: answer(FAR, NEAR, NAMED),
      ...routes,
    });
    await context.user.press(await screen.findByTestId('write-update'));
    await context.user.press(
      screen.getByRole('radio', { name: 'What to add: Same dog' }),
    );
    return context;
  }
  const options = () =>
    within(screen.getByLabelText('Matching found report')).getAllByRole(
      'radio',
    );

  it('offers the active reports of the other kind, the nearest first', async () => {
    const { fetch } = await startLink({
      [LIST]: answer(
        FAR,
        communityReport('another-lost', { latitude: -34.6001 }),
        NEAR,
        found('over', { latitude: -34.6001, status: 'reunited' }),
        NAMED,
      ),
    });
    expect(await screen.findByTestId('link-near')).toBeOnTheScreen();
    expect(options()).toHaveLength(3);
    [
      'Found dog · 111 m away',
      'Bobby? · 1.11 km away',
      'Found dog · 11.1 km away',
    ].forEach((text, index) =>
      expect(options()[index]).toHaveTextContent(text),
    );
    // Those around the report, and the latest ones anywhere.
    const asked = fetch
      .requests(LIST)
      .map(({ url }) => decodeURIComponent(url.split('?')[1] ?? ''));
    expect(asked).toEqual([
      expect.stringMatching(/kind=found.*min_lat=-35\.1.*max_lat=-34\.1/),
      expect.stringMatching(/kind=found.*min_lat=-90.*max_lat=90/),
    ]);
  });

  it('asks for them only once they are needed', async () => {
    const { user, fetch } = await start(THEIRS, { [LIST]: answer(NEAR) });
    await user.press(await screen.findByTestId('write-update'));
    await user.press(screen.getByTestId('update-kind-sighting'));
    expect(fetch.requests(LIST)).toHaveLength(0);
  });

  it('needs a report and a message, then shows the link at once', async () => {
    const { user, fetch, services } = await startLink({
      [ADD]: reply(201, { update: LINK }),
    });
    services.queryClient.setQueryData(
      queryKeys.communityReport('near'),
      reportDetail(NEAR),
    );
    const submit = () => screen.getByRole('button', { name: 'Link reports' });
    await user.press(await screen.findByTestId('link-far'));
    expect(screen.getByTestId('link-far')).toBeChecked();
    expect(submit()).toBeDisabled();
    await user.press(screen.getByTestId('link-near'));
    expect(screen.getByTestId('link-near')).toBeChecked();
    expect(screen.getByTestId('link-far')).not.toBeChecked();
    await user.type(screen.getByTestId('update-body'), '  ');
    expect(submit()).toBeDisabled();
    await user.type(screen.getByTestId('update-body'), 'Same scarf ');
    await user.type(screen.getByTestId('update-author'), 'Ana');
    await user.press(submit());

    expect(await screen.findByTestId('report-update-new')).toHaveTextContent(
      /^Member linked another report/,
    );
    expect(screen.queryByTestId('report-update-form')).toBeNull();
    expect(fetch.requests(ADD).map(({ json }) => json)).toEqual([
      {
        kind: 'match_link',
        body: 'Same scarf',
        author_name: 'Ana',
        linked_report_id: 'near',
      },
    ]);
    // The other report shows the link too: what is known of it is out of date.
    const stale = (id: string) =>
      services.queryClient.getQueryState(queryKeys.communityReport(id))
        ?.isInvalidated;
    expect(stale('near')).toBe(true);
    expect(stale('bobby')).toBe(false);
  });

  it('cannot be sent without choosing a report', async () => {
    const { user } = await startLink();
    await screen.findByTestId('link-near');
    await user.type(screen.getByTestId('update-body'), 'Same scarf');
    expect(post()).toBeDisabled();
  });

  it('is sent once, and cannot be changed on its way', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    const { user, fetch } = await startLink({
      [ADD]: () =>
        new Promise<FetchResponse>(resolve => {
          respond = resolve;
        }),
    });
    await user.press(await screen.findByTestId('link-near'));
    await user.type(screen.getByTestId('update-body'), 'Same scarf');
    await user.press(post());
    expect(post()).toBeBusy();
    expect(post()).toHaveTextContent('Linking...');
    expect(screen.getByTestId('link-far')).toBeDisabled();
    await user.press(post());
    expect(fetch.requests(ADD)).toHaveLength(1);

    await act(async () => respond(reply(201, { update: LINK })));
    expect(await screen.findByTestId('report-update-new')).toBeOnTheScreen();
  });

  it('needs another report when the chosen one is over', async () => {
    const { user, services } = await startLink();
    await user.press(await screen.findByTestId('link-near'));
    await user.type(screen.getByTestId('update-body'), 'Same scarf');
    expect(post()).toBeEnabled();

    await applyToCache(() =>
      applyWsEvent(services.queryClient, {
        type: 'community_report_resolved',
        report_id: 'near',
        status: 'reunited',
      }),
    );
    expect(screen.queryByTestId('link-near')).toBeNull();
    expect(post()).toBeDisabled();
    await user.press(screen.getByTestId('link-named'));
    expect(post()).toBeEnabled();
  });

  it('says why it failed, and asks for the reports again', async () => {
    const { user, alerts } = await startLink({
      [LIST]: [answer(NEAR, FAR), answer(NEAR, FAR), answer(FAR)],
      [ADD]: reply(404, { error: 'Linked report not found' }),
    });
    await user.press(await screen.findByTestId('link-near'));
    await user.type(screen.getByTestId('update-body'), 'Same scarf');
    await user.press(post());
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenCalledWith(
        'Could not link the reports',
        'Linked report not found',
      ),
    );
    await waitFor(() => expect(screen.queryByTestId('link-near')).toBeNull());
    expect(screen.getByTestId('link-far')).not.toBeChecked();
    expect(screen.getByTestId('update-body')).toHaveProp('value', 'Same scarf');
  });

  it('says when there are none', async () => {
    const { user } = await startLink({
      [LIST]: answer(communityReport('another-lost')),
    });
    expect(
      await screen.findByText('There are no found reports'),
    ).toBeOnTheScreen();
    await user.type(screen.getByTestId('update-body'), 'Same scarf');
    expect(post()).toBeDisabled();
  });

  it('does not say so when they could not be loaded', async () => {
    await startLink({ [LIST]: reply(400, { error: 'Bad area' }) });
    expect(
      await screen.findByText('Could not load the found reports.'),
    ).toBeOnTheScreen();
    expect(screen.queryByText('There are no found reports')).toBeNull();
  });

  describe('that somebody added', () => {
    const linked = (
      id: string,
      overrides: Partial<NonNullable<CommunityReportUpdate['linked_report']>>,
    ) =>
      update(id, {
        kind: 'match_link',
        linked_report: {
          id: `other-${id}`,
          kind: 'found',
          status: 'active',
          pet_name: null,
          ...overrides,
        },
      });

    it('opens the other report', async () => {
      const { user } = await start(
        reportDetail(REPORT, {
          updates: [
            linked('one', {}),
            linked('two', {
              kind: 'lost',
              pet_name: 'Rocky',
              status: 'reunited',
            }),
          ],
        }),
      );
      await user.press(
        await screen.findByRole('button', {
          name: 'Could be the same dog, Found',
        }),
      );
      expect(onSelectReport.mock.calls).toEqual([['other-one']]);
      await user.press(screen.getByRole('button', { name: 'Rocky, Lost' }));
      expect(onSelectReport).toHaveBeenLastCalledWith('other-two');
    });

    it('says that the other report was removed', async () => {
      await start(
        reportDetail(REPORT, {
          updates: [
            { ...linked('gone', {}), linked_report: null },
            linked('removed', { status: 'removed' }),
            update('comment'),
          ],
        }),
      );
      expect(await screen.findByTestId('report-update-gone')).toHaveTextContent(
        /The linked report was removed\.$/,
      );
      expect(
        screen.getAllByText('The linked report was removed.'),
      ).toHaveLength(2);
      expect(screen.queryByTestId(/^linked-report-/)).toBeNull();
    });
  });
});

describe('one that is over', () => {
  it.each([
    ['reunited', 'This dog is back home.', false],
    ['expired', 'This report has expired.', true],
  ] as const)('says so: %s', async (status, text, resolvable) => {
    await start({ ...MINE, status });
    expect(await screen.findByText(text)).toBeOnTheScreen();
    expect(screen.queryAllByTestId('resolve-report')).toHaveLength(
      resolvable ? 1 : 0,
    );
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
