/** The community map and, over it, the screen that reports a dog. */

import React from 'react';
import {
  act,
  fireEvent,
  screen,
  userEvent,
  waitFor,
} from '@testing-library/react-native';
import { NavigationContainer } from '@react-navigation/native';
import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { onlineManager } from '@tanstack/react-query';

import type { FetchResponse } from '../src/api/client';
import { syncQueryCache } from '../src/api/wsCacheSync';
import type { MapRegion } from '../src/domain/geo';
import type {
  CommunityPet,
  CommunityReport,
  CommunityReportDetail,
} from '../src/domain/types';
import { REGION_DEBOUNCE_MS } from '../src/hooks/useVisibleAreas';
import type { RootStackParamList } from '../src/navigation/types';
import { CommunityMapScreen } from '../src/screens/community/CommunityMapScreen';
import { ReportDogScreen } from '../src/screens/community/ReportDogScreen';
import { reply, type Reply } from '../test-utils/fetch';
import {
  communityPet,
  communityReport,
  device,
  fix,
  LUNA,
  minutesAgo,
  reportDetail,
  REX,
} from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import { applyToCache, renderWithServices } from '../test-utils/render';
import {
  BASE_URL,
  createTestServices,
  ME_AT,
  TOKEN,
} from '../test-utils/services';

// Its timer outlives the short tests but not the long ones, where it would set
// state outside `act`. Nothing here looks at how often a marker is redrawn.
jest.mock('../src/components/map/useTracksViewChanges', () => ({
  useTracksViewChanges: () => false,
}));

const PETS = 'GET /api/v1/community/pets';
const REPORTS = 'GET /api/v1/community/reports';
const SEND_REPORT = 'POST /api/v1/community/reports';
const DEVICES = 'GET /api/v1/devices';

const camera: Record<'animateToRegion', jest.Mock> =
  jest.requireMock('react-native-maps').__camera;

const Stack = createNativeStackNavigator<RootStackParamList>();

beforeEach(() => jest.clearAllMocks());
afterEach(() => jest.restoreAllMocks());

const TOBY = communityPet('toby', 'Toby', {
  owner_handle: 'ana_bsas',
  recorded_at: minutesAgo(4),
});
const KIRA = communityPet('kira', 'Kira', {
  is_lost: true,
  latitude: -34.61,
  recorded_at: minutesAgo(1),
});
const pets = (...list: CommunityPet[]) => reply(200, { pets: list });

const BOBBY = communityReport('bobby', {
  created_at: minutesAgo(12),
  observed_at: minutesAgo(180),
});
const STRAY = communityReport('stray', {
  kind: 'found',
  size: 'small',
  colors: 'White',
  has_collar: 'no',
  custody_state: 'with_finder',
  description: 'Friendly, limping',
  latitude: -34.62,
  created_at: minutesAgo(3),
});
/** `STRAY`, as whoever posted it sees it. */
const MINE = reportDetail(STRAY, { can_manage: true });
const GET_BOBBY = `${REPORTS}/bobby`;
const GET_STRAY = `${REPORTS}/stray`;
const reports = (...list: CommunityReport[]) =>
  reply(200, { reports: list, lost_pets: [] });
const detail = (report: CommunityReportDetail) => reply(200, { report });

const BUENOS_AIRES: MapRegion = {
  latitude: -34.6,
  longitude: -58.4,
  latitudeDelta: 0.2,
  longitudeDelta: 0.4,
};

async function start(routes: Record<string, Reply | Reply[]> = {}) {
  const context = createTestServices({
    routes: {
      [DEVICES]: reply(200, { devices: [] }),
      [PETS]: pets(TOBY, KIRA),
      [REPORTS]: reports(),
      [GET_BOBBY]: detail(reportDetail(BOBBY)),
      [GET_STRAY]: detail(MINE),
      ...routes,
    },
  });
  const { authStore, queryClient, liveSocket } = context.services;
  authStore.setState({ token: TOKEN });
  syncQueryCache(liveSocket, queryClient);
  liveSocket.connect(TOKEN);
  await renderWithServices(
    <NavigationContainer>
      <Stack.Navigator>
        <Stack.Screen name="Main" component={CommunityMapScreen} />
        <Stack.Screen name="ReportDog" component={ReportDogScreen} />
      </Stack.Navigator>
    </NavigationContainer>,
    context.services,
  );
  return {
    ...context,
    alerts: spyOnAlert(),
    user: userEvent.setup(),
    receive: (frame: unknown) =>
      applyToCache(() => context.sockets.last().receive(frame)),
    /** From the public feed of the reports. */
    receiveReport: (frame: unknown) =>
      applyToCache(() => context.reportsSockets.last().receive(frame)),
    /** The query parameters of every request so far for pets, or `route`. */
    queries: (route = PETS) =>
      context.fetch
        .requests(route)
        .map(({ url }) =>
          Object.fromEntries(
            (url.split('?')[1] ?? '').split('&').map(pair => pair.split('=')),
          ),
        ),
  };
}

const moveMap = (region: MapRegion) =>
  fireEvent(
    screen.getByTestId('community-map'),
    'regionChangeComplete',
    region,
  );

/** A route that answers when told to. */
function pending() {
  let respond: (response: FetchResponse) => void = () => {};
  return {
    route: () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
    respond: (response: FetchResponse) => act(async () => respond(response)),
  };
}

const debounce = () =>
  act(
    () =>
      new Promise<void>(resolve => {
        setTimeout(resolve, REGION_DEBOUNCE_MS + 50);
      }),
  );

it('asks for the visible area, once the map stops moving', async () => {
  const { queries } = await start();
  await debounce();
  expect(queries()).toEqual([]);

  await moveMap({ ...BUENOS_AIRES, latitude: -30 });
  await moveMap({ ...BUENOS_AIRES, latitude: -33 });
  await moveMap(BUENOS_AIRES);
  expect(queries()).toEqual([]);

  expect(await screen.findByTestId('community-toby')).toBeOnTheScreen();
  expect(queries()).toEqual([
    {
      lost_only: 'false',
      limit: '200',
      min_lat: '-34.7',
      max_lat: '-34.5',
      min_lng: '-58.6',
      max_lng: '-58.2',
    },
  ]);
});

it('shows an approximate pet as an area, and a lost one as an urgent pin', async () => {
  await start();
  await moveMap(BUENOS_AIRES);

  const toby = await screen.findByTestId('community-toby');
  expect(toby).toHaveProp('coordinate', { latitude: -34.6, longitude: -58.38 });
  expect(toby).toHaveProp('title', 'Toby');
  expect(toby).toHaveProp(
    'description',
    'Owned by ana_bsas · Around here 4 min ago',
  );
  const area = screen.getByTestId('community-area-toby');
  expect(area).toHaveProp('radius', 150);
  expect(area).toHaveProp('center', { latitude: -34.6, longitude: -58.38 });
  expect(area).toHaveProp('lineDashPattern', [6, 6]);

  const kira = screen.getByLabelText('Kira, lost pet');
  expect(kira).toHaveTextContent('LOST Kira');
  // Without a handle, nothing about the owner.
  expect(kira).toHaveProp('description', 'Seen here 1 min ago');
  expect(screen.queryByTestId('community-area-kira')).not.toBeOnTheScreen();
  expect(screen.getByTestId('community-summary')).toHaveTextContent(
    '2 community pets in this area, 1 lost',
  );
});

it('asks twice across the antimeridian, and shows each pet once', async () => {
  const east = communityPet('bula', 'Bula', {
    latitude: -17,
    longitude: 179.5,
    recorded_at: minutesAgo(10),
  });
  // It crossed between the two replies.
  const west = { ...east, longitude: -179.9, recorded_at: minutesAgo(1) };
  const { queries } = await start({
    [PETS]: [pets(east), pets(west, communityPet('nadi', 'Nadi'))],
  });
  await moveMap({
    latitude: -17,
    longitude: 179,
    latitudeDelta: 2,
    longitudeDelta: 6,
  });

  expect(await screen.findByTestId('community-nadi')).toBeOnTheScreen();
  expect(screen.getAllByTestId('community-bula')).toHaveLength(1);
  expect(screen.getByTestId('community-bula')).toHaveProp('coordinate', {
    latitude: -17,
    longitude: -179.9,
  });
  expect(queries().map(({ min_lng, max_lng }) => [min_lng, max_lng])).toEqual([
    ['176', '180'],
    ['-180', '-178'],
  ]);
});

it('filters the lost pets at once, then asks the server for them', async () => {
  const { user, queries, fetch } = await start();
  await moveMap(BUENOS_AIRES);
  await screen.findByTestId('community-toby');
  let respond: (response: FetchResponse) => void = () => {};
  fetch.route(
    PETS,
    () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  );

  const toggle = screen.getByRole('switch', { name: 'Show only lost pets' });
  expect(toggle).not.toBeChecked();
  await user.press(toggle);
  expect(toggle).toBeChecked();
  expect(screen.queryByTestId('community-toby')).not.toBeOnTheScreen();
  expect(screen.getByTestId('community-kira')).toBeOnTheScreen();

  const max = communityPet('max', 'Max', { is_lost: true });
  await act(async () => respond(pets(KIRA, max)));
  expect(await screen.findByTestId('community-max')).toBeOnTheScreen();
  expect(queries()[1]).toMatchObject({ lost_only: 'true', min_lat: '-34.7' });
  expect(screen.getByTestId('community-summary')).toHaveTextContent(
    '2 lost pets in this area',
  );
});

it('keeps the pins while the next area loads', async () => {
  const { fetch } = await start();
  await moveMap(BUENOS_AIRES);
  await screen.findByTestId('community-toby');

  let respond: (response: FetchResponse) => void = () => {};
  fetch.route(
    PETS,
    () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  );
  await moveMap({ ...BUENOS_AIRES, latitude: -34.5 });
  await debounce();
  expect(fetch.requests(PETS)).toHaveLength(2);
  expect(screen.getByTestId('community-toby')).toBeOnTheScreen();

  await act(async () => respond(pets()));
  await waitFor(() =>
    expect(screen.queryByTestId('community-toby')).not.toBeOnTheScreen(),
  );
  expect(screen.getByTestId('community-summary')).toHaveTextContent(
    'No community pets in this area.',
  );
});

it('follows live events without asking again', async () => {
  const { receive, fetch } = await start();
  await moveMap(BUENOS_AIRES);
  await screen.findByTestId('community-toby');

  // Toby is reported lost: exact position, no area.
  await receive({
    type: 'community_pet_updated',
    pet: communityPet('toby', 'Toby', { is_lost: true, latitude: -34.62 }),
  });
  expect(screen.getByLabelText('Toby, lost pet')).toHaveProp(
    'coordinate',
    expect.objectContaining({ latitude: -34.62 }),
  );
  expect(screen.queryByTestId('community-area-toby')).not.toBeOnTheScreen();

  // A new pet nearby appears; one somewhere else does not.
  await receive({
    type: 'community_pet_updated',
    pet: communityPet('milo', 'Milo'),
  });
  await receive({
    type: 'community_pet_updated',
    pet: communityPet('faro', 'Faro', { latitude: 40 }),
  });
  expect(screen.getByTestId('community-milo')).toBeOnTheScreen();
  expect(screen.queryByTestId('community-faro')).not.toBeOnTheScreen();

  await receive({ type: 'community_pet_removed', pet_id: 'kira' });
  expect(screen.queryByTestId('community-kira')).not.toBeOnTheScreen();
  expect(fetch.requests(PETS)).toHaveLength(1);
});

it('says when an area has more pets than were sent', async () => {
  const many = Array.from({ length: 200 }, (_, index) =>
    communityPet(`p${index}`, `Pet ${index}`),
  );
  await start({ [PETS]: pets(...many) });
  await moveMap(BUENOS_AIRES);
  expect(await screen.findByText(/Zoom in to see the rest/)).toBeOnTheScreen();
});

it('says when the pets could not be loaded, and retries', async () => {
  const { user, fetch } = await start({
    [PETS]: reply(500, { error: 'Internal server error' }),
  });
  await moveMap(BUENOS_AIRES);
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Could not load the community pets: Internal server error',
  );
  fetch.route(PETS, pets(TOBY));
  await user.press(screen.getByRole('button', { name: 'Retry' }));
  expect(await screen.findByTestId('community-toby')).toBeOnTheScreen();
});

it('offline, says that another area has not loaded, until it does', async () => {
  await start();
  await moveMap(BUENOS_AIRES);
  await screen.findByTestId('community-toby');
  await act(() => onlineManager.setOnline(false));
  // This area did load.
  expect(screen.getByTestId('community-summary')).toBeOnTheScreen();

  await moveMap({ ...BUENOS_AIRES, latitude: -34.7 });
  expect(await screen.findByTestId('community-error')).toHaveTextContent(
    /You are offline/,
  );
  expect(screen.queryByTestId('community-summary')).not.toBeOnTheScreen();
  expect(screen.getByTestId('community-toby')).toBeOnTheScreen();

  await act(() => onlineManager.setOnline(true));
  expect(await screen.findByTestId('community-summary')).toBeOnTheScreen();
});

describe('the first view', () => {
  const withPets = {
    [DEVICES]: reply(200, {
      devices: [device(LUNA, 'Luna'), device(REX, 'Rex')],
    }),
    [`GET /api/v1/devices/${LUNA}/latest`]: reply(404, {
      error: 'No telemetry found for device',
    }),
    [`GET /api/v1/devices/${REX}/latest`]: reply(200, {
      telemetry: fix(REX, { latitude: -34.65, longitude: -58.45 }),
    }),
  };

  it('is around the own pets, once their fixes load', async () => {
    await start(withPets);
    await waitFor(() =>
      expect(camera.animateToRegion).toHaveBeenCalledTimes(1),
    );
    expect(camera.animateToRegion.mock.lastCall[0]).toEqual({
      latitude: -34.65,
      longitude: -58.45,
      latitudeDelta: 0.1,
      longitudeDelta: 0.1,
    });
  });

  it('is left alone when the person has moved the map first', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    const { fetch } = await start({
      ...withPets,
      [DEVICES]: () =>
        new Promise<FetchResponse>(resolve => {
          respond = resolve;
        }),
    });
    await fireEvent(screen.getByTestId('community-map'), 'panDrag', {});
    await act(async () => respond(withPets[DEVICES] as FetchResponse));
    await waitFor(() =>
      expect(fetch.requests(`GET /api/v1/devices/${REX}/latest`)).toHaveLength(
        1,
      ),
    );
    await debounce();
    expect(camera.animateToRegion).not.toHaveBeenCalled();
  });
});

describe('Center on me', () => {
  const AROUND_ME = { ...ME_AT, latitudeDelta: 0.1, longitudeDelta: 0.1 };
  const button = () => screen.getByRole('button', { name: 'Center on me' });

  it('goes to the person and loads what is around', async () => {
    const { user, location, queries } = await start();
    const map = screen.getByTestId('community-map');
    expect(location.locate).not.toHaveBeenCalled();
    expect(map).toHaveProp('showsUserLocation', false);

    await user.press(button());
    expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
    expect(camera.animateToRegion.mock.lastCall[0]).toEqual(AROUND_ME);
    expect(screen.getByTestId('community-map')).toHaveProp(
      'showsUserLocation',
      true,
    );
    expect(await screen.findByTestId('community-toby')).toBeOnTheScreen();
    expect(queries()).toEqual([
      {
        lost_only: 'false',
        limit: '200',
        min_lat: '-34.6583',
        max_lat: '-34.5583',
        min_lng: '-58.4212',
        max_lng: '-58.3212',
      },
    ]);
  });

  it('is not undone by the pets that load later', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    const { user, fetch } = await start({
      [DEVICES]: () =>
        new Promise<FetchResponse>(resolve => {
          respond = resolve;
        }),
      [`GET /api/v1/devices/${REX}/latest`]: reply(200, {
        telemetry: fix(REX),
      }),
    });
    await user.press(button());
    await act(async () =>
      respond(reply(200, { devices: [device(REX, 'Rex')] })),
    );
    await waitFor(() =>
      expect(fetch.requests(`GET /api/v1/devices/${REX}/latest`)).toHaveLength(
        1,
      ),
    );
    await debounce();
    expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
  });

  it('says why it could not', async () => {
    const { user, location, alerts } = await start();
    location.result = { status: 'denied' };
    await user.press(button());
    expect(alerts.alert).toHaveBeenCalledWith(
      'Location is off',
      expect.stringMatching(/system settings/),
    );
    expect(camera.animateToRegion).not.toHaveBeenCalled();
    expect(screen.getByTestId('community-map')).toHaveProp(
      'showsUserLocation',
      false,
    );
  });
});

describe('reports of lost and found dogs', () => {
  const RESOLVE = 'POST /api/v1/community/reports/stray/resolve';
  const REUNITED = detail({ ...MINE, status: 'reunited' });
  const summary = () => screen.getByTestId('reports-summary');
  const card = () => screen.getByTestId('report-card');

  it('are asked for with the visible area, and marked by kind', async () => {
    const { queries } = await start({ [REPORTS]: reports(BOBBY, STRAY) });
    await moveMap(BUENOS_AIRES);

    const bobby = await screen.findByLabelText('Bobby, lost dog report');
    expect(bobby).toHaveProp('coordinate', {
      latitude: -34.6,
      longitude: -58.38,
    });
    expect(bobby).toHaveTextContent('LOST Bobby?');
    expect(screen.getByLabelText('Found dog, report')).toHaveTextContent(
      'FOUND dog✓',
    );
    expect(summary()).toHaveTextContent(
      '1 lost and 1 found dogs reported in this area',
    );
    expect(queries(REPORTS)).toEqual([
      {
        limit: '200',
        min_lat: '-34.7',
        max_lat: '-34.5',
        min_lng: '-58.6',
        max_lng: '-58.2',
      },
    ]);
  });

  it('show what was reported, then how to reach who did it', async () => {
    const answer = pending();
    const { user } = await start({
      [REPORTS]: reports({ ...BOBBY, location_note: 'By the lake' }, STRAY),
      [GET_BOBBY]: answer.route,
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-bobby'));

    // The list has no contact details.
    expect(card()).toHaveTextContent(/Lost dog: Bobby/);
    expect(card()).toHaveTextContent(/Last seen 3 h ago · By the lake/);
    expect(card()).toHaveTextContent(
      /Medium · Brown · Not sure about a collar/,
    );
    expect(card()).toHaveTextContent(/Shy, with a red scarf/);
    expect(card()).toHaveTextContent(/Reported 12 min ago/);
    expect(card()).not.toHaveTextContent(/Contact/);
    expect(
      screen.getByLabelText('Loading the contact details'),
    ).toBeOnTheScreen();

    await answer.respond(
      detail(
        reportDetail(BOBBY, { contact_name: 'Leo', contact_info: '555-0100' }),
      ),
    );
    expect(await screen.findByText('Contact: Leo, 555-0100')).toBeOnTheScreen();
    expect(screen.getByTestId('report-bobby')).toBeSelected();
    // Somebody else's: only they can say that the dog is back.
    expect(screen.queryByTestId('resolve-report')).not.toBeOnTheScreen();

    await fireEvent.press(screen.getByTestId('report-stray'));
    expect(await screen.findByText(/^Reported by you/)).toBeOnTheScreen();
    expect(card()).toHaveTextContent(
      /Found dog.*Small · White · No collar.*Safe with the person who found it.*Friendly, limping/,
    );
    expect(card()).not.toHaveTextContent(/Contact/);
    expect(screen.getByTestId('report-bobby')).not.toBeSelected();

    await user.press(screen.getByRole('button', { name: 'Close the report' }));
    expect(screen.queryByTestId('report-card')).not.toBeOnTheScreen();
    expect(summary()).toBeOnTheScreen();
  });

  it('show their photos and what others added', async () => {
    const url = '/api/v1/community/reports/bobby/photos/p1';
    const withPhoto: CommunityReport = {
      ...BOBBY,
      photos: [{ id: 'p1', content_type: 'image/jpeg', url }],
      update_count: 2,
    };
    await start({
      [REPORTS]: reports(withPhoto),
      [GET_BOBBY]: detail(
        reportDetail(withPhoto, {
          updates: [
            {
              id: 'u1',
              kind: 'comment',
              author_name: 'Ana',
              body: 'Shared it with my neighbors',
              latitude: null,
              longitude: null,
              observed_at: null,
              created_at: minutesAgo(9),
              linked_report: null,
            },
            {
              id: 'u2',
              kind: 'sighting',
              author_name: 'Member',
              body: 'Running north',
              latitude: -34.61,
              longitude: -58.39,
              observed_at: minutesAgo(7),
              created_at: minutesAgo(2),
              linked_report: null,
            },
          ],
        }),
      ),
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-bobby'));
    expect(screen.getByLabelText('Photo 1 of the dog')).toHaveProp('source', {
      uri: `${BASE_URL}${url}`,
    });
    expect(await screen.findByTestId('report-update-u1')).toHaveTextContent(
      /Ana commented 9 min ago.*Shared it with my neighbors/,
    );
    expect(screen.getByTestId('report-update-u2')).toHaveTextContent(
      /Member saw the dog 7 min ago.*Running north/,
    );
  });

  it('say when the contact details could not be loaded, and retry', async () => {
    const { user, fetch } = await start({
      [REPORTS]: reports(BOBBY),
      [GET_BOBBY]: reply(500, { error: 'Internal server error' }),
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-bobby'));
    expect(await screen.findByTestId('report-error')).toHaveTextContent(
      'Could not load the contact details: Internal server error',
    );
    fetch.route(
      GET_BOBBY,
      detail(reportDetail(BOBBY, { contact_info: '555-0100' })),
    );
    await user.press(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('Contact: 555-0100')).toBeOnTheScreen();
  });

  it('leave the map once whoever made them says the dog is back', async () => {
    const answer = pending();
    const { user, alerts, fetch } = await start({
      [REPORTS]: reports(STRAY, BOBBY),
      [RESOLVE]: answer.route,
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-stray'));
    const resolve = await screen.findByRole('button', {
      name: 'Mark as reunited',
    });
    await user.press(resolve);
    expect(resolve).toBeEnabled();
    await act(async () => alerts.button('Mark as resolved').onPress?.());
    await waitFor(() => expect(resolve).toBeDisabled());

    await answer.respond(REUNITED);
    await waitFor(() =>
      expect(screen.queryByTestId('report-stray')).not.toBeOnTheScreen(),
    );
    expect(screen.queryByTestId('report-card')).not.toBeOnTheScreen();
    expect(screen.getByTestId('report-bobby')).toBeOnTheScreen();
    expect(summary()).toHaveTextContent('1 lost dog reported in this area');
    expect(fetch.requests(RESOLVE)).toHaveLength(1);
  });

  it('can be edited by whoever made them, and show the change', async () => {
    const PATCH = 'PATCH /api/v1/community/reports/stray';
    const { user, fetch } = await start({
      [REPORTS]: reports(STRAY),
      [PATCH]: detail({ ...MINE, colors: 'Grey', latitude: -34.63 }),
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-stray'));
    await user.press(
      await screen.findByRole('button', { name: 'Edit your report' }),
    );
    expect(await screen.findByTestId('report-map')).toHaveProp(
      'initialRegion',
      {
        latitude: -34.62,
        longitude: -58.38,
        latitudeDelta: 0.1,
        longitudeDelta: 0.1,
      },
    );
    await fireEvent.changeText(screen.getByTestId('report-colors'), 'Grey');
    await user.press(screen.getByRole('button', { name: 'Save changes' }));

    // Back on the map, with its card still open.
    await waitFor(() => expect(card()).toHaveTextContent(/Small · Grey/));
    expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen();
    expect(screen.getByTestId('report-stray')).toHaveProp(
      'coordinate',
      expect.objectContaining({ latitude: -34.63 }),
    );
    expect(fetch.requests(PATCH).map(({ json }) => json)).toEqual([
      { colors: 'Grey' },
    ]);
    // From the reply, without asking for the list again.
    expect(fetch.requests(REPORTS)).toHaveLength(1);
  });

  it('stay when that could not be saved, and say why', async () => {
    const { user, alerts } = await start({
      [REPORTS]: reports(STRAY),
      [RESOLVE]: reply(500, { error: 'Internal server error' }),
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-stray'));
    await user.press(await screen.findByTestId('resolve-report'));
    await act(async () => alerts.button('Mark as resolved').onPress?.());
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenCalledWith(
        'Could not mark the dog as reunited',
        'Internal server error',
      ),
    );
    expect(screen.getByTestId('resolve-report')).toBeEnabled();
    expect(screen.getByTestId('report-stray')).toBeOnTheScreen();
  });

  it('Lost only leaves out the found ones', async () => {
    const { user, queries } = await start({
      [REPORTS]: [reports(BOBBY, STRAY), reports(BOBBY)],
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-stray'));

    await user.press(screen.getByTestId('lost-only-toggle'));
    expect(screen.queryByTestId('report-stray')).not.toBeOnTheScreen();
    expect(screen.queryByTestId('report-card')).not.toBeOnTheScreen();
    expect(screen.getByTestId('report-bobby')).toBeOnTheScreen();
    await waitFor(() =>
      expect(queries(REPORTS)[1]).toMatchObject({ kind: 'lost' }),
    );
    expect(summary()).toHaveTextContent('1 lost dog reported in this area');
  });

  it('are asked for twice across the antimeridian, each shown once', async () => {
    const edge = communityReport('edge', { latitude: -17, longitude: 180 });
    const west = communityReport('west', { latitude: -17, longitude: -179 });
    const { queries } = await start({
      [REPORTS]: [reports(edge), reports(edge, west)],
    });
    await moveMap({
      latitude: -17,
      longitude: 179,
      latitudeDelta: 2,
      longitudeDelta: 6,
    });
    expect(await screen.findByTestId('report-west')).toBeOnTheScreen();
    expect(screen.getAllByTestId('report-edge')).toHaveLength(1);
    expect(
      queries(REPORTS).map(({ min_lng, max_lng }) => [min_lng, max_lng]),
    ).toEqual([
      ['176', '180'],
      ['-180', '-178'],
    ]);
  });

  it('say when the area has more than were sent', async () => {
    const many = Array.from({ length: 200 }, (_, index) =>
      communityReport(`r${index}`),
    );
    await start({ [REPORTS]: reports(...many) });
    await moveMap(BUENOS_AIRES);
    expect(
      await screen.findByText(/Zoom in to see the rest/),
    ).toBeOnTheScreen();
  });

  it('that fail to load do not hide the pets, and can be retried', async () => {
    const { user, fetch } = await start({
      [REPORTS]: reply(500, { error: 'Internal server error' }),
    });
    await moveMap(BUENOS_AIRES);
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Could not load the reported dogs: Internal server error',
    );
    expect(screen.getByTestId('community-toby')).toBeOnTheScreen();
    expect(screen.queryByTestId('reports-summary')).not.toBeOnTheScreen();

    fetch.route(REPORTS, reports(BOBBY));
    await user.press(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByTestId('report-bobby')).toBeOnTheScreen();
    // The pets had loaded: only what failed is asked for again.
    expect(fetch.requests(PETS)).toHaveLength(1);
  });

  it('says it once when neither the pets nor the reports load', async () => {
    const failure = reply(500, { error: 'Internal server error' });
    await start({ [PETS]: failure, [REPORTS]: failure });
    await moveMap(BUENOS_AIRES);
    expect(
      await screen.findByText(
        /^Could not load the community pets and the reported dogs/,
      ),
    ).toBeOnTheScreen();
  });

  it('follow their public feed without asking for the list again', async () => {
    const { receiveReport, fetch, reportsSockets } = await start({
      [REPORTS]: reports(BOBBY),
      [GET_BOBBY]: [
        detail(reportDetail(BOBBY)),
        detail(reportDetail(BOBBY, { contact_info: '555-0199' })),
      ],
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-bobby'));
    await waitFor(() => expect(fetch.requests(GET_BOBBY)).toHaveLength(1));
    expect(reportsSockets.last().url).toMatch(/\/api\/v1\/community\/ws$/);

    await receiveReport({ type: 'community_report_created', report: STRAY });
    expect(screen.getByTestId('report-stray')).toBeOnTheScreen();

    // Edited: the event has no contact details, so they are asked for again.
    await receiveReport({
      type: 'community_report_updated',
      report: { ...BOBBY, colors: 'Black' },
    });
    expect(card()).toHaveTextContent(/Medium · Black/);
    expect(await screen.findByText('Contact: 555-0199')).toBeOnTheScreen();

    await receiveReport({
      type: 'community_report_resolved',
      report_id: 'bobby',
      status: 'reunited',
    });
    expect(screen.queryByTestId('report-bobby')).not.toBeOnTheScreen();
    expect(screen.queryByTestId('report-card')).not.toBeOnTheScreen();
    expect(fetch.requests(REPORTS)).toHaveLength(1);
  });
});

describe('a sighting', () => {
  const ADD = `POST /api/v1/community/reports/bobby/updates`;
  const tapMap = (latitude: number, longitude: number, action = 'press') =>
    fireEvent(screen.getByTestId('community-map'), 'press', {
      nativeEvent: { action, coordinate: { latitude, longitude } },
    });
  const pin = () => screen.queryByTestId('sighting-place');

  async function openForm(routes: Record<string, Reply | Reply[]> = {}) {
    const context = await start({
      [REPORTS]: reports(BOBBY, STRAY),
      ...routes,
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-bobby'));
    await context.user.press(await screen.findByTestId('write-update'));
    return context;
  }

  it('is pinned with a tap on the map, and shown once it is posted', async () => {
    const { user, fetch } = await openForm({
      [ADD]: reply(201, {
        update: {
          id: 'u1',
          kind: 'sighting',
          author_name: 'Member',
          body: 'Running north',
          latitude: -34.612346,
          longitude: -58.41,
          observed_at: new Date().toISOString(),
          created_at: new Date().toISOString(),
          linked_report: null,
        },
      }),
    });
    // A comment has no place.
    await tapMap(-34.7, -58.5);
    expect(pin()).toBeNull();

    await user.press(screen.getByTestId('update-kind-sighting'));
    await user.type(screen.getByTestId('update-body'), 'Running north');
    expect(screen.getByTestId('post-update')).toBeDisabled();
    // On another pin, on Android.
    await tapMap(-34.7, -58.5, 'marker-press');
    expect(pin()).toBeNull();

    await tapMap(-34.7, -58.5);
    await tapMap(-34.61234567, -418.41);
    expect(pin()).toHaveProp('coordinate', {
      latitude: -34.61234567,
      longitude: -418.41,
    });
    await user.press(screen.getByTestId('post-update'));

    expect(await screen.findByTestId('report-update-u1')).toHaveTextContent(
      /Member saw the dog.*Running north/,
    );
    expect(pin()).toBeNull();
    expect(fetch.requests(ADD).map(({ json }) => json)).toEqual([
      {
        kind: 'sighting',
        body: 'Running north',
        author_name: null,
        latitude: -34.612346,
        longitude: -58.41,
        observed_at: null,
      },
    ]);
  });

  it('is kept when the map moves away from the report', async () => {
    const { user, fetch } = await openForm({
      [REPORTS]: [reports(BOBBY, STRAY), reports()],
    });
    await user.press(screen.getByTestId('update-kind-sighting'));
    await user.type(screen.getByTestId('update-body'), 'Running north');
    await moveMap({ ...BUENOS_AIRES, latitude: -35.6 });
    await waitFor(() => expect(fetch.requests(REPORTS)).toHaveLength(2));
    await waitFor(() =>
      expect(screen.queryByTestId('report-bobby')).not.toBeOnTheScreen(),
    );
    expect(screen.getByTestId('update-body')).toHaveProp(
      'value',
      'Running north',
    );
    await tapMap(-35.6, -58.4);
    expect(pin()).toHaveProp('coordinate', {
      latitude: -35.6,
      longitude: -58.4,
    });

    // Given up: its report is not in this area.
    await user.press(screen.getByTestId('cancel-update'));
    expect(pin()).toBeNull();
    expect(screen.queryByTestId('report-card')).not.toBeOnTheScreen();
  });

  it('is given up for another report, but not for the same one', async () => {
    const { user } = await openForm();
    await user.press(screen.getByTestId('update-kind-sighting'));
    await tapMap(-34.7, -58.5);
    await fireEvent.press(screen.getByTestId('report-bobby'));
    expect(pin()).toBeOnTheScreen();

    await fireEvent.press(screen.getByTestId('report-stray'));
    expect(pin()).toBeNull();
    expect(screen.queryByTestId('report-update-form')).toBeNull();
    expect(await screen.findByTestId('write-update')).toBeOnTheScreen();
  });
});

describe('reporting a dog', () => {
  const NEW = communityReport('new');
  const created = reply(201, {
    report: reportDetail(NEW, { can_manage: true }),
  });

  /** From the map of Buenos Aires to the form. */
  async function openForm(routes: Record<string, Reply | Reply[]> = {}) {
    const context = await start(routes);
    await moveMap(BUENOS_AIRES);
    await screen.findByTestId('reports-summary');
    await context.user.press(
      screen.getByRole('button', { name: 'Report dog' }),
    );
    await screen.findByTestId('report-map');
    return context;
  }

  const send = () => screen.getByRole('button', { name: 'Send report' });
  const write = (field: string, text: string) =>
    fireEvent.changeText(screen.getByTestId(`report-${field}`), text);
  /** What a lost dog's report needs, beyond its place. */
  async function describeDog() {
    await write('pet-name', 'Toto');
    await write('colors', 'Black');
    await write('description', 'Limping');
  }
  const tapMap = (latitude: number, longitude: number) =>
    fireEvent(screen.getByTestId('report-map'), 'press', {
      nativeEvent: { coordinate: { latitude, longitude } },
    });
  const minutesSince = (iso: string) => (Date.now() - Date.parse(iso)) / 60_000;

  it('a lost one at the center of the map, with only what is required', async () => {
    const { user, fetch } = await openForm({ [SEND_REPORT]: created });
    expect(screen.getByTestId('report-map')).toHaveProp(
      'initialRegion',
      BUENOS_AIRES,
    );
    expect(screen.getByTestId('report-place')).toHaveProp('coordinate', {
      latitude: -34.6,
      longitude: -58.4,
    });
    expect(screen.getByText(/anyone can see it.*30 days/)).toBeOnTheScreen();

    expect(send()).toBeDisabled();
    await write('description', ' Limping ');
    await write('colors', ' Black ');
    expect(send()).toBeDisabled();
    await write('pet-name', '   ');
    expect(send()).toBeDisabled();
    await write('pet-name', 'Toto');
    await user.press(send());

    // Back on the map, with the new report on it.
    expect(await screen.findByTestId('report-new')).toBeOnTheScreen();
    expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen();
    const sent = fetch.requests(SEND_REPORT).map(({ json }) => json);
    expect(sent).toEqual([
      {
        kind: 'lost',
        pet_name: 'Toto',
        size: 'unknown',
        colors: 'Black',
        breed: null,
        has_collar: 'unknown',
        custody_state: null,
        description: 'Limping',
        latitude: -34.6,
        longitude: -58.4,
        location_note: null,
        observed_at: expect.any(String),
        contact_name: null,
        contact_info: null,
        photos: [],
      },
    ]);
    const { observed_at } = sent[0] as { observed_at: string };
    expect(minutesSince(observed_at)).toBeLessThan(1);
  });

  it('a found one where the map is tapped, with every detail', async () => {
    const { user, fetch } = await openForm({ [SEND_REPORT]: created });
    expect(screen.getByText(/where the dog was last seen/)).toBeOnTheScreen();
    expect(screen.queryByTestId('report-custody-roaming')).toBeNull();
    await user.press(screen.getByTestId('report-kind-found'));
    expect(screen.getByText(/where you found the dog/)).toBeOnTheScreen();

    await tapMap(-34.61234567, -418.41);
    expect(screen.getByTestId('report-place')).toHaveProp('coordinate', {
      latitude: -34.61234567,
      longitude: -418.41,
    });
    await user.type(
      screen.getByLabelText('About the place, optional'),
      'By the lake',
    );
    await user.press(screen.getByRole('radio', { name: 'How long ago: 6 h' }));
    await user.press(screen.getByRole('radio', { name: 'Size: Small' }));
    await user.type(screen.getByLabelText('Colors'), 'Black');
    // Nobody knows its name: not required.
    expect(send()).toBeDisabled();
    await user.type(screen.getByLabelText('Description'), 'Limping');
    expect(send()).toBeEnabled();
    await user.type(screen.getByLabelText('Pet name, optional'), 'Toto');
    await user.type(screen.getByLabelText('Breed, optional'), 'Beagle');
    await user.press(screen.getByTestId('report-collar-yes'));
    await user.press(screen.getByTestId('report-custody-with_finder'));
    await user.type(screen.getByLabelText('Your name, optional'), 'Ana');
    await user.type(
      screen.getByLabelText('Phone or email, optional'),
      '555-0100',
    );
    await user.press(send());

    await waitFor(() =>
      expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen(),
    );
    const sent = fetch.requests(SEND_REPORT)[0]?.json as {
      observed_at: string;
    };
    expect(sent).toEqual({
      kind: 'found',
      pet_name: 'Toto',
      size: 'small',
      colors: 'Black',
      breed: 'Beagle',
      has_collar: 'yes',
      custody_state: 'with_finder',
      description: 'Limping',
      latitude: -34.612346,
      longitude: -58.41,
      location_note: 'By the lake',
      observed_at: expect.any(String),
      contact_name: 'Ana',
      contact_info: '555-0100',
      photos: [],
    });
    expect(Math.round(minutesSince(sent.observed_at))).toBe(360);
  });

  it('forgets where a found dog is when it was a lost one after all', async () => {
    const { user, fetch } = await openForm({ [SEND_REPORT]: created });
    await user.press(screen.getByTestId('report-kind-found'));
    await user.press(screen.getByTestId('report-custody-roaming'));
    await user.press(screen.getByTestId('report-kind-lost'));
    await describeDog();
    await user.press(send());
    await waitFor(() =>
      expect(fetch.requests(SEND_REPORT)[0]?.json).toMatchObject({
        kind: 'lost',
        custody_state: null,
      }),
    );
  });

  it('needs a place while the map has none', async () => {
    const { user, fetch } = await start({ [SEND_REPORT]: created });
    await user.press(screen.getByRole('button', { name: 'Report dog' }));
    await describeDog();
    expect(screen.queryByTestId('report-place')).not.toBeOnTheScreen();
    expect(send()).toBeDisabled();

    await tapMap(40.4, -3.7);
    await user.press(send());
    await waitFor(() =>
      expect(fetch.requests(SEND_REPORT)[0]?.json).toMatchObject({
        latitude: 40.4,
        longitude: -3.7,
      }),
    );
  });

  it('is sent once, and cannot be changed on its way', async () => {
    const answer = pending();
    const { user, fetch } = await openForm({ [SEND_REPORT]: answer.route });
    await describeDog();
    await user.press(send());
    expect(send()).toBeBusy();
    await user.press(send());
    await tapMap(-34.7, -58.5);
    expect(screen.getByTestId('report-place')).toHaveProp('coordinate', {
      latitude: -34.6,
      longitude: -58.4,
    });
    expect(screen.getByTestId('report-description')).toHaveProp(
      'editable',
      false,
    );
    await answer.respond(created);
    await waitFor(() =>
      expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen(),
    );
    expect(fetch.requests(SEND_REPORT)).toHaveLength(1);
  });

  it('keeps what was written when it fails, and can be repeated', async () => {
    const { user, fetch } = await openForm({
      [SEND_REPORT]: [
        reply(400, {
          error: 'contact_info must be 3 to 160 characters long',
        }),
        created,
      ],
    });
    await describeDog();
    await write('contact-info', '55');
    await user.press(send());
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Could not send the report: contact_info must be 3 to 160 characters long',
    );
    expect(screen.getByTestId('report-description')).toHaveProp(
      'value',
      'Limping',
    );
    await write('contact-info', '555-0100');
    await user.press(send());
    await waitFor(() =>
      expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen(),
    );
    expect(fetch.requests(SEND_REPORT)).toHaveLength(2);
  });

  it('pauses the feed of the reports, and catches up on the way back', async () => {
    const { user, fetch, reportsSockets } = await openForm({
      [SEND_REPORT]: created,
      [REPORTS]: [reports(), reports(NEW, BOBBY)],
    });
    expect(reportsSockets.sockets).toHaveLength(1);
    expect(reportsSockets.last().closedByClient).toBe(true);

    await describeDog();
    await user.press(send());
    expect(await screen.findByTestId('report-new')).toBeOnTheScreen();
    expect(reportsSockets.sockets).toHaveLength(2);
    await applyToCache(() => reportsSockets.last().accept());
    // Reported by somebody else in the meantime.
    expect(await screen.findByTestId('report-bobby')).toBeOnTheScreen();
    expect(fetch.requests(REPORTS)).toHaveLength(2);
  });
});
