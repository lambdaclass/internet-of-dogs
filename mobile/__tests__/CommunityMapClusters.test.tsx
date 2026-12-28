/** The community map seen from far away: one pin for what is close together. */

import React from 'react';
import { NavigationContainer } from '@react-navigation/native';
import { fireEvent, screen } from '@testing-library/react-native';

import { boundsForCoordinates, type MapRegion } from '../src/domain/geo';
import { CommunityMapScreen } from '../src/screens/community/CommunityMapScreen';
import { reply } from '../test-utils/fetch';
import {
  communityPet,
  communityReport,
  reportDetail,
} from '../test-utils/fixtures';
import { renderWithServices } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

// See `CommunityMapScreen.test.tsx`.
jest.mock('../src/components/map/useTracksViewChanges', () => ({
  useTracksViewChanges: () => false,
}));

const camera: Record<'animateToRegion', jest.Mock> =
  jest.requireMock('react-native-maps').__camera;
beforeEach(() => jest.clearAllMocks());

const TOBY = communityPet('toby', 'Toby');
const KIRA = communityPet('kira', 'Kira', { is_lost: true, latitude: -34.61 });
const STRAY = communityReport('stray', { kind: 'found', latitude: -34.62 });
/** In Rosario, about 280 km away. */
const NINA = communityPet('nina', 'Nina', {
  latitude: -32.95,
  longitude: -60.65,
});

const FAR: MapRegion = {
  latitude: -34,
  longitude: -59.5,
  latitudeDelta: 6,
  longitudeDelta: 4,
};
const NEAR: MapRegion = {
  latitude: -34.61,
  longitude: -58.38,
  latitudeDelta: 0.1,
  longitudeDelta: 0.07,
};

async function start(pets = [TOBY, KIRA, NINA]) {
  const { services } = createTestServices({
    routes: {
      'GET /api/v1/devices': reply(200, { devices: [] }),
      'GET /api/v1/community/pets': reply(200, { pets }),
      'GET /api/v1/community/reports': reply(200, {
        reports: [STRAY],
        lost_pets: [],
      }),
      'GET /api/v1/community/reports/stray': reply(200, {
        report: reportDetail(STRAY),
      }),
    },
  });
  await renderWithServices(
    <NavigationContainer>
      <CommunityMapScreen />
    </NavigationContainer>,
    services,
  );
}

const moveMap = (region: MapRegion) =>
  fireEvent(
    screen.getByTestId('community-map'),
    'regionChangeComplete',
    region,
  );
const cluster = () => screen.getByTestId('community-cluster');

it('counts pets and reports in one pin, and still says how many there are', async () => {
  await start();
  await moveMap(FAR);
  expect(await screen.findByTestId('community-nina')).toBeOnTheScreen();
  expect(cluster()).toHaveTextContent('3');
  expect(cluster()).toHaveProp(
    'accessibilityLabel',
    '3 pets and reported dogs here, 1 lost. Zoom in to see them',
  );
  expect(cluster()).toHaveProp('coordinate', {
    latitude: expect.closeTo(-34.61, 9),
    longitude: expect.closeTo(-58.38, 9),
  });
  for (const pin of ['community-toby', 'community-kira', 'report-stray']) {
    expect(screen.queryByTestId(pin)).not.toBeOnTheScreen();
  }
  // Nor the area of an approximate position.
  expect(screen.queryByTestId('community-area-toby')).not.toBeOnTheScreen();
  expect(screen.getByTestId('community-summary')).toHaveTextContent(
    '3 community pets in this area, 1 lost',
  );
  expect(screen.getByTestId('reports-summary')).toHaveTextContent(
    '1 found dog reported in this area',
  );
});

it('zooms in to what the pin stands for when it is pressed', async () => {
  await start();
  await moveMap(FAR);
  await screen.findByTestId('community-nina');
  await fireEvent.press(cluster());
  expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
  expect(camera.animateToRegion.mock.lastCall[0]).toEqual(
    boundsForCoordinates([TOBY, KIRA, STRAY]),
  );

  // Where the camera ends up.
  await moveMap(NEAR);
  expect(screen.queryByTestId('community-cluster')).not.toBeOnTheScreen();
  for (const pin of ['community-toby', 'community-kira', 'report-stray']) {
    expect(screen.getByTestId(pin)).toBeOnTheScreen();
  }
});

it('keeps the pin of the report whose card is open', async () => {
  await start();
  await moveMap(NEAR);
  await fireEvent.press(await screen.findByTestId('report-stray'));
  await moveMap(FAR);
  expect(screen.getByTestId('report-stray')).toBeSelected();
  expect(cluster()).toHaveTextContent('2');
  expect(
    await screen.findByRole('button', { name: 'Flag this report as abuse' }),
  ).toBeOnTheScreen();

  await fireEvent.press(screen.getByTestId('close-report'));
  expect(cluster()).toHaveTextContent('3');
  expect(screen.queryByTestId('report-stray')).not.toBeOnTheScreen();
});

it('does not call anybody lost without a reason', async () => {
  await start([TOBY]);
  await moveMap(FAR);
  expect(await screen.findByTestId('community-cluster')).toHaveProp(
    'accessibilityLabel',
    '2 pets and reported dogs here. Zoom in to see them',
  );
});
