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
import type { CommunityPet, CommunityReport } from '../src/domain/types';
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
  REX,
} from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import { applyToCache, renderWithServices } from '../test-utils/render';
import { createTestServices, TOKEN } from '../test-utils/services';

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
  pet_name: 'Bobby',
  contact_note: 'Call 555-0100',
  reporter_handle: 'leo_ba',
  created_at: minutesAgo(12),
});
const STRAY = communityReport('stray', {
  kind: 'found',
  description: 'Small and white, no collar',
  latitude: -34.62,
  is_mine: true,
  created_at: minutesAgo(3),
});
const reports = (...list: CommunityReport[]) =>
  reply(200, { reports: list, truncated: false });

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
      ...routes,
    },
  });
  const { queryClient, liveSocket } = context.services;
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

describe('reports of dogs without a collar', () => {
  const RESOLVE = 'POST /api/v1/community/reports/stray/resolve';
  const resolved: CommunityReport = {
    ...STRAY,
    status: 'resolved',
    resolved_at: minutesAgo(0),
  };
  const summary = () => screen.getByTestId('reports-summary');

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

  it('say who reported them, when, and how to reach them', async () => {
    const { user } = await start({ [REPORTS]: reports(BOBBY, STRAY) });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-bobby'));

    const card = screen.getByTestId('report-card');
    expect(card).toHaveTextContent(/Lost dog: Bobby/);
    expect(card).toHaveTextContent(/Reported by leo_ba 12 min ago/);
    expect(card).toHaveTextContent(/Brown, medium sized, red scarf/);
    expect(card).toHaveTextContent(/Contact: Call 555-0100/);
    expect(screen.getByTestId('report-bobby')).toBeSelected();
    // Somebody else's: only they can resolve it.
    expect(screen.queryByTestId('resolve-report')).not.toBeOnTheScreen();

    await fireEvent.press(screen.getByTestId('report-stray'));
    expect(screen.getByTestId('report-card')).toHaveTextContent(
      /Found dog.*Reported by you 3 min ago.*Small and white, no collar/,
    );
    expect(screen.getByTestId('report-card')).not.toHaveTextContent(/Contact/);
    expect(screen.getByTestId('report-bobby')).not.toBeSelected();

    await user.press(screen.getByRole('button', { name: 'Close the report' }));
    expect(screen.queryByTestId('report-card')).not.toBeOnTheScreen();
    expect(summary()).toBeOnTheScreen();
  });

  it('leave the reporter out when they have no handle', async () => {
    await start({ [REPORTS]: reports({ ...BOBBY, reporter_handle: null }) });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-bobby'));
    expect(screen.getByText('Reported 12 min ago')).toBeOnTheScreen();
  });

  it('can be resolved by who made them', async () => {
    const answer = pending();
    const { user, fetch } = await start({
      [REPORTS]: [reports(STRAY, BOBBY), reports(BOBBY)],
      [RESOLVE]: answer.route,
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-stray'));
    const resolve = screen.getByRole('button', { name: 'Mark as resolved' });
    await user.press(resolve);
    expect(resolve).toBeDisabled();

    await answer.respond(reply(200, resolved));
    await waitFor(() =>
      expect(screen.queryByTestId('report-stray')).not.toBeOnTheScreen(),
    );
    expect(screen.queryByTestId('report-card')).not.toBeOnTheScreen();
    expect(screen.getByTestId('report-bobby')).toBeOnTheScreen();
    expect(summary()).toHaveTextContent('1 lost dog reported in this area');
    expect(fetch.requests(RESOLVE)).toHaveLength(1);
    // The rest of the list is brought up to date.
    await waitFor(() => expect(fetch.requests(REPORTS)).toHaveLength(2));
  });

  it('stay when they could not be resolved, and says why', async () => {
    const { user, alerts } = await start({
      [REPORTS]: reports(STRAY),
      [RESOLVE]: reply(500, { error: 'Internal server error' }),
    });
    await moveMap(BUENOS_AIRES);
    await fireEvent.press(await screen.findByTestId('report-stray'));
    await user.press(screen.getByTestId('resolve-report'));
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenCalledWith(
        'Could not resolve the report',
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
    await start({
      [REPORTS]: reply(200, { reports: [BOBBY], truncated: true }),
    });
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
});

describe('reporting a dog', () => {
  const created = (overrides: Partial<CommunityReport> = {}) =>
    reply(
      201,
      communityReport('new', {
        description: 'Black, limping',
        is_mine: true,
        ...overrides,
      }),
    );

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
  const describeDog = (text: string) =>
    fireEvent.changeText(screen.getByTestId('report-description'), text);
  const tapMap = (latitude: number, longitude: number) =>
    fireEvent(screen.getByTestId('report-map'), 'press', {
      nativeEvent: { coordinate: { latitude, longitude } },
    });

  it('a lost one at the center of the map, with only a description', async () => {
    const { user, fetch } = await openForm({
      [REPORTS]: [
        reports(),
        reports(communityReport('new', { is_mine: true })),
      ],
      [SEND_REPORT]: created(),
    });
    expect(screen.getByTestId('report-map')).toHaveProp(
      'initialRegion',
      BUENOS_AIRES,
    );
    expect(screen.getByTestId('report-place')).toHaveProp('coordinate', {
      latitude: -34.6,
      longitude: -58.4,
    });

    // The description is required.
    expect(send()).toBeDisabled();
    await describeDog('   ');
    expect(send()).toBeDisabled();
    await describeDog(' Black, limping ');
    await user.press(send());

    // Back on the map, with the new report on it.
    expect(await screen.findByTestId('report-new')).toBeOnTheScreen();
    expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen();
    expect(fetch.requests(SEND_REPORT).map(({ json }) => json)).toEqual([
      {
        kind: 'lost',
        pet_name: null,
        description: 'Black, limping',
        contact_note: null,
        latitude: -34.6,
        longitude: -58.4,
      },
    ]);
    await waitFor(() => expect(fetch.requests(REPORTS)).toHaveLength(2));
  });

  it('a found one where the map is tapped, with every detail', async () => {
    const { user, fetch } = await openForm({ [SEND_REPORT]: created() });
    expect(screen.getByText(/where the dog was last seen/)).toBeOnTheScreen();
    await user.press(screen.getByTestId('report-kind-found'));
    expect(screen.getByText(/where you found the dog/)).toBeOnTheScreen();

    await tapMap(-34.61234567, -418.41);
    expect(screen.getByTestId('report-place')).toHaveProp('coordinate', {
      latitude: -34.61234567,
      longitude: -418.41,
    });
    await user.type(screen.getByLabelText('Pet name, optional'), 'Toto');
    await user.type(screen.getByLabelText('Description'), 'Black, limping');
    await user.type(
      screen.getByLabelText('Contact note, optional'),
      'At the vet',
    );
    await user.press(send());

    await waitFor(() =>
      expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen(),
    );
    expect(fetch.requests(SEND_REPORT)[0]?.json).toEqual({
      kind: 'found',
      pet_name: 'Toto',
      description: 'Black, limping',
      contact_note: 'At the vet',
      latitude: -34.612346,
      longitude: -58.41,
    });
  });

  it('needs a place while the map has none', async () => {
    const { user, fetch } = await start({ [SEND_REPORT]: created() });
    await user.press(screen.getByRole('button', { name: 'Report dog' }));
    await describeDog('Black, limping');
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
    await describeDog('Black, limping');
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
    await answer.respond(created());
    await waitFor(() =>
      expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen(),
    );
    expect(fetch.requests(SEND_REPORT)).toHaveLength(1);
  });

  it('keeps what was written when it fails, and can be repeated', async () => {
    const { user, fetch } = await openForm({
      [SEND_REPORT]: [
        reply(400, { error: 'description is too long' }),
        created(),
      ],
    });
    await describeDog('Black, limping');
    await user.press(send());
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Could not send the report: description is too long',
    );
    expect(screen.getByTestId('report-description')).toHaveProp(
      'value',
      'Black, limping',
    );
    await user.press(send());
    await waitFor(() =>
      expect(screen.queryByTestId('report-map')).not.toBeOnTheScreen(),
    );
    expect(fetch.requests(SEND_REPORT)).toHaveLength(2);
  });
});
