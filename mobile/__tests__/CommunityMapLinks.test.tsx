/** From one report on the community map to the one it is linked with. */

import React from 'react';
import { NavigationContainer } from '@react-navigation/native';
import {
  act,
  fireEvent,
  screen,
  userEvent,
  waitFor,
} from '@testing-library/react-native';
import { onlineManager } from '@tanstack/react-query';

import type { FetchResponse } from '../src/api/client';
import type { CommunityReport } from '../src/domain/types';
import { CommunityMapScreen } from '../src/screens/community/CommunityMapScreen';
import { reply, type Reply } from '../test-utils/fetch';
import { communityReport, reportDetail } from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import { renderWithServices } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

// See `CommunityMapScreen.test.tsx`.
jest.mock('../src/components/map/useTracksViewChanges', () => ({
  useTracksViewChanges: () => false,
}));

const camera: Record<'animateToRegion', jest.Mock> =
  jest.requireMock('react-native-maps').__camera;
beforeEach(() => jest.clearAllMocks());
afterEach(() => jest.restoreAllMocks());

const LIST = 'GET /api/v1/community/reports';
const GET_BOBBY = `${LIST}/bobby`;
const GET_STRAY = `${LIST}/stray`;

const BOBBY = communityReport('bobby');
/** About 300 km from `BOBBY`: never in the visible area. */
const STRAY = communityReport('stray', {
  kind: 'found',
  latitude: -32.95,
  longitude: -60.65,
});

const list = (...reports: CommunityReport[]) =>
  reply(200, { reports, lost_pets: [] });
/** `report`, with a link to `other` in its thread. */
const linkedTo = (
  report: CommunityReport,
  other: CommunityReport,
  overrides: Parameters<typeof reportDetail>[1] = {},
) =>
  reply(200, {
    report: reportDetail(report, {
      update_count: 1,
      updates: [
        {
          id: 'link',
          kind: 'match_link',
          author_name: 'Member',
          body: 'Same scarf',
          latitude: null,
          longitude: null,
          observed_at: null,
          created_at: new Date().toISOString(),
          linked_report: {
            id: other.id,
            kind: other.kind,
            status: other.status,
            pet_name: other.pet_name,
          },
        },
      ],
      ...overrides,
    }),
  });

async function start(routes: Record<string, Reply | Reply[]> = {}) {
  const context = createTestServices({
    routes: {
      'GET /api/v1/devices': reply(200, { devices: [] }),
      'GET /api/v1/community/pets': reply(200, { pets: [] }),
      [LIST]: list(BOBBY),
      [GET_BOBBY]: linkedTo(BOBBY, STRAY),
      [GET_STRAY]: linkedTo(STRAY, BOBBY),
      ...routes,
    },
  });
  await renderWithServices(
    <NavigationContainer>
      <CommunityMapScreen />
    </NavigationContainer>,
    context.services,
  );
  await fireEvent(screen.getByTestId('community-map'), 'regionChangeComplete', {
    latitude: -34.6,
    longitude: -58.4,
    latitudeDelta: 0.1,
    longitudeDelta: 0.1,
  });
  await fireEvent.press(await screen.findByTestId('report-bobby'));
  return { ...context, alerts: spyOnAlert(), user: userEvent.setup() };
}

const title = (name: string) => screen.findByRole('header', { name });
const openStray = () => screen.findByTestId('linked-report-stray');

it('opens it, and the map goes there, though it was not on it', async () => {
  const { user } = await start();
  expect(screen.queryByTestId('report-stray')).toBeNull();
  await user.press(await openStray());

  expect(await title('Found dog')).toBeOnTheScreen();
  expect(camera.animateToRegion.mock.calls).toEqual([
    [
      {
        latitude: -32.95,
        longitude: -60.65,
        latitudeDelta: 0.1,
        longitudeDelta: 0.1,
      },
      500,
    ],
  ]);
  expect(screen.getByTestId('report-stray')).toBeSelected();
  expect(screen.getByTestId('report-bobby')).not.toBeSelected();

  // And back, from its own side of the link.
  await user.press(screen.getByRole('button', { name: 'Bobby, Lost' }));
  expect(await title('Lost dog: Bobby')).toBeOnTheScreen();
  expect(camera.animateToRegion).toHaveBeenCalledTimes(2);
  expect(camera.animateToRegion.mock.lastCall[0]).toMatchObject({
    latitude: -34.6,
    longitude: -58.38,
  });
  expect(screen.queryByTestId('report-stray')).toBeNull();
});

it('goes there once: then the person moves the map', async () => {
  const { user, services } = await start({
    [GET_STRAY]: [
      linkedTo(STRAY, BOBBY),
      linkedTo({ ...STRAY, description: 'Moved to a shelter' }, BOBBY),
    ],
  });
  await user.press(await openStray());
  await title('Found dog');
  // As a live event about it does.
  await act(async () => {
    await services.queryClient.invalidateQueries();
  });
  expect(await screen.findByText('Moved to a shelter')).toBeOnTheScreen();
  expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
});

it('can be answered like any other, and stays open afterwards', async () => {
  const { user } = await start();
  await user.press(await openStray());
  await title('Found dog');
  await user.press(await screen.findByTestId('write-update'));
  expect(screen.getByTestId('report-update-form')).toBeOnTheScreen();
  await user.press(screen.getByTestId('cancel-update'));
  expect(await title('Found dog')).toBeOnTheScreen();
  expect(screen.getByTestId('report-stray')).toBeSelected();
  expect(camera.animateToRegion).toHaveBeenCalledTimes(1);

  await user.press(screen.getByTestId('close-report'));
  expect(screen.queryByTestId('report-stray')).toBeNull();
  expect(screen.getByTestId('report-dog')).toBeOnTheScreen();
});

it('is shown even when it is over, or left out by Lost only', async () => {
  const { user } = await start({
    [GET_STRAY]: linkedTo(STRAY, BOBBY, { status: 'reunited' }),
  });
  await user.press(screen.getByTestId('lost-only-toggle'));
  await user.press(await openStray());
  expect(await screen.findByText('This dog is back home.')).toBeOnTheScreen();
  expect(screen.getByTestId('report-stray')).toBeOnTheScreen();
  expect(screen.queryByTestId('write-update')).toBeNull();
});

it('says that it is loading, and can be closed meanwhile', async () => {
  let respond: (response: FetchResponse) => void = () => {};
  const { user } = await start({
    [GET_STRAY]: () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  });
  await user.press(await openStray());
  expect(screen.getByLabelText('Loading the linked report')).toBeOnTheScreen();
  await user.press(screen.getByRole('button', { name: 'Close the report' }));
  await act(async () => respond(linkedTo(STRAY, BOBBY)));
  expect(screen.getByTestId('report-dog')).toBeOnTheScreen();
  expect(camera.animateToRegion).not.toHaveBeenCalled();
});

it('says why it could not be loaded, and retries', async () => {
  const { user } = await start({
    [GET_STRAY]: [
      reply(404, { error: 'Report not found' }),
      linkedTo(STRAY, BOBBY),
    ],
  });
  await user.press(await openStray());
  expect(await screen.findByTestId('linked-report-error')).toHaveTextContent(
    'Could not load the linked report: Report not found',
  );
  await user.press(screen.getByTestId('linked-report-error-retry'));
  expect(await title('Found dog')).toBeOnTheScreen();
  expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
});

it('says so while offline', async () => {
  const { user } = await start();
  const button = await openStray();
  try {
    await act(async () => onlineManager.setOnline(false));
    await user.press(button);
    expect(await screen.findByTestId('linked-report-error')).toHaveTextContent(
      /You are offline/,
    );
  } finally {
    await act(async () => onlineManager.setOnline(true));
  }
  expect(await title('Found dog')).toBeOnTheScreen();
});

it('offers found dogs for a link, though Lost only hides them', async () => {
  const { user, fetch } = await start({
    [LIST]: async url => (/kind=found/.test(url) ? list(STRAY) : list(BOBBY)),
    'POST /api/v1/community/reports/bobby/updates': reply(404, {
      error: 'Linked report not found',
    }),
  });
  await user.press(screen.getByTestId('lost-only-toggle'));
  await user.press(await screen.findByTestId('write-update'));
  await user.press(screen.getByTestId('update-kind-match_link'));
  expect(await screen.findByTestId('link-stray')).toHaveTextContent(
    /^Found dog · 2\d\d\.\d km away$/,
  );
  // The keyboard leaves less room for the map: the choice stays.
  await user.press(screen.getByTestId('link-stray'));
  await fireEvent(screen.getByTestId('community-map'), 'regionChangeComplete', {
    latitude: -34.6,
    longitude: -58.4,
    latitudeDelta: 0.01,
    longitudeDelta: 0.1,
  });
  expect(screen.getByTestId('link-stray')).toBeChecked();
  // The map itself still has no pins for them.
  expect(screen.queryByTestId('report-stray')).toBeNull();
  await waitFor(() =>
    expect(
      fetch.requests(LIST).filter(({ url }) => /kind=found/.test(url)),
    ).toHaveLength(2),
  );
});
