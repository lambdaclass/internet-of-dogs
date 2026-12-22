import React from 'react';
import {
  act,
  fireEvent,
  screen,
  userEvent,
  waitFor,
} from '@testing-library/react-native';
import { onlineManager } from '@tanstack/react-query';

import type { FetchResponse } from '../src/api/client';
import { syncQueryCache } from '../src/api/wsCacheSync';
import type { MapRegion } from '../src/domain/geo';
import type { CommunityPet } from '../src/domain/types';
import { REGION_DEBOUNCE_MS } from '../src/hooks/useCommunityPets';
import { CommunityMapScreen } from '../src/screens/community/CommunityMapScreen';
import { reply, type Reply } from '../test-utils/fetch';
import {
  communityPet,
  device,
  fix,
  LUNA,
  minutesAgo,
  REX,
} from '../test-utils/fixtures';
import { applyToCache, renderWithServices } from '../test-utils/render';
import { createTestServices, TOKEN } from '../test-utils/services';

const PETS = 'GET /api/v1/community/pets';
const DEVICES = 'GET /api/v1/devices';

const camera: Record<'animateToRegion', jest.Mock> =
  jest.requireMock('react-native-maps').__camera;

beforeEach(() => jest.clearAllMocks());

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
      ...routes,
    },
  });
  const { queryClient, liveSocket } = context.services;
  syncQueryCache(liveSocket, queryClient);
  liveSocket.connect(TOKEN);
  await renderWithServices(<CommunityMapScreen />, context.services);
  return {
    ...context,
    user: userEvent.setup(),
    receive: (frame: unknown) =>
      applyToCache(() => context.sockets.last().receive(frame)),
    /** The query parameters of every community request so far. */
    queries: () =>
      context.fetch
        .requests(PETS)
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
