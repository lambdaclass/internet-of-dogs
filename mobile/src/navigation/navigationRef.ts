/** Navigation from outside the screens: a tapped notification has no `navigation` prop. */

import { createNavigationContainerRef } from '@react-navigation/native';

import type { Uuid } from '../domain/types';
import type { MapStore } from '../state/mapStore';
import type { RootStackParamList } from './types';

/** Attached to the app's `NavigationContainer` (`./RootNavigator.tsx`). */
export const navigationRef = createNavigationContainerRef<RootStackParamList>();

/**
 * Show a pet on the live map, from any screen. While the session is still
 * being restored there is nothing to navigate: the app will open on the map
 * instead of the pets, as one is selected (`MainTabs`).
 */
export function showPetOnMap(mapStore: MapStore, deviceId: Uuid): void {
  const { exitHistory, selectDevice } = mapStore.getState();
  exitHistory();
  selectDevice(deviceId);
  openMap();
}

/** Replay a pet's route on the map, from any screen. */
export function showPetHistory(mapStore: MapStore, deviceId: Uuid): void {
  mapStore.getState().enterHistory(deviceId);
  openMap();
}

function openMap(): void {
  if (navigationRef.isReady()) {
    // `pop`: back to the tabs under a collar's screen, not a second copy.
    navigationRef.navigate('Main', { screen: 'Map' }, { pop: true });
  }
}
