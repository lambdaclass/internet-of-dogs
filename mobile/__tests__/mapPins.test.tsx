/** Where the pins of the community map touch it, on Apple's map and on Google's. */

import React from 'react';
import { Platform, StyleSheet } from 'react-native';
import { render, screen } from '@testing-library/react-native';

import { ClusterMarker } from '../src/components/map/ClusterMarker';
import { CommunityMarker } from '../src/components/map/CommunityMarker';
import { CommunityReportMarker } from '../src/components/map/CommunityReportMarker';
import { communityPet, communityReport } from '../test-utils/fixtures';

// See `CommunityMapScreen.test.tsx`.
jest.mock('../src/components/map/useTracksViewChanges', () => ({
  useTracksViewChanges: () => false,
}));

afterEach(() => jest.restoreAllMocks());

const PET = communityPet('toby', 'Toby');
const REPORT = communityReport('stray', { kind: 'found' });
const PINS = [
  ['a pet', 'community-toby', <CommunityMarker pet={PET} age="now" />, 48],
  [
    'a report',
    'report-stray',
    <CommunityReportMarker
      report={REPORT}
      selected={false}
      onSelect={() => {}}
    />,
    54,
  ],
] as const;

/** The marker, and the height that its view asks for. */
async function pin(element: React.ReactElement, testID: string) {
  await render(element);
  const marker = screen.getByTestId(testID);
  const view = marker.children[0];
  if (view === undefined || typeof view === 'string') {
    throw new Error('The marker has no view');
  }
  return { marker, height: StyleSheet.flatten(view.props.style).height };
}

it.each(PINS)(
  'on iOS, the tip of the pin of %s is on its place',
  async (_what, testID, element, height) => {
    const { marker, ...view } = await pin(element, testID);
    // Apple's map puts the middle of the view there, whatever the `anchor`.
    expect(view.height).toBe(height);
    expect(marker).toHaveProp('centerOffset', { x: 0, y: -height / 2 });
    expect(marker).toHaveProp('anchor', { x: 0.5, y: 1 });
  },
);

it.each(PINS)(
  "on Android, the `anchor` of the pin of %s is enough, at the view's own height",
  async (_what, testID, element) => {
    jest.replaceProperty(Platform, 'OS', 'android');
    const { marker, ...view } = await pin(element, testID);
    expect(view.height).toBeUndefined();
    expect(marker.props.centerOffset).toBeUndefined();
    expect(marker).toHaveProp('anchor', { x: 0.5, y: 1 });
  },
);

it('a pin for several stays centered', async () => {
  await render(
    <ClusterMarker
      cluster={{
        id: 'cell',
        coordinate: { latitude: -34.6, longitude: -58.38 },
        items: [PET, REPORT],
      }}
      onPress={() => {}}
    />,
  );
  const marker = screen.getByTestId('community-cluster');
  expect(marker).toHaveProp('anchor', { x: 0.5, y: 0.5 });
  expect(marker.props.centerOffset).toBeUndefined();
});
