import { useEffect, useRef, useState } from 'react';
import { Alert } from 'react-native';
import { useStore } from 'zustand';

import type { Coordinate } from '../domain/geo';
import { useServices } from '../services';

export interface CenterOnMe {
  /** The app may show where the person is (`showsUserLocation`). */
  userLocationGranted: boolean;
  /** Waiting for the permission or for the position. */
  locating: boolean;
  /** Ask where the person is, then hand it to `onLocated`, or say why not. */
  centerOnMe: () => Promise<void>;
}

/**
 * Finds the person for a map, only when they ask for it: nothing here asks
 * for the permission before `centerOnMe` is called.
 */
export function useCenterOnMe(
  onLocated: (coordinate: Coordinate) => void,
): CenterOnMe {
  const { location, mapStore } = useServices();
  const userLocationGranted = useStore(
    mapStore,
    state => state.userLocationGranted,
  );
  const [locating, setLocating] = useState(false);

  // Signing out takes the map away while the phone looks for its position.
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const centerOnMe = async () => {
    setLocating(true);
    const result = await location.locate();
    if (!mounted.current) {
      return;
    }
    setLocating(false);
    mapStore.getState().setUserLocationGranted(result.status !== 'denied');
    switch (result.status) {
      case 'located':
        onLocated(result.coordinate);
        return;
      case 'denied':
        Alert.alert(
          'Location is off',
          'To center the map on you, allow Internet of Dogs to use your location in the system settings.',
        );
        return;
      case 'unavailable':
        Alert.alert(
          'Could not find your location',
          'Check that location services are on, and try again.',
        );
        return;
    }
  };

  return { userLocationGranted, locating, centerOnMe };
}
