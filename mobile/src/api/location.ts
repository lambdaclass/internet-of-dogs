/**
 * Where the phone is, to center a map on the person. Asked for only when they
 * press "Center on me", and never sent anywhere by itself.
 *
 * Behind `LocationAdapter`, so the screens do not depend on the native library
 * (`@react-native-community/geolocation`) and tests pass a fake.
 */

import { PermissionsAndroid, Platform } from 'react-native';
import Geolocation, {
  type GeolocationError,
} from '@react-native-community/geolocation';

import type { Coordinate } from '../domain/geo';

export type LocationResult =
  | { status: 'located'; coordinate: Coordinate }
  /** The person, or the phone's settings, do not let the app know. */
  | { status: 'denied' }
  /** Allowed, but the phone could not tell where it is. */
  | { status: 'unavailable' };

/** The phone's location, as the maps need it. */
export interface LocationAdapter {
  /** Asks for the permission if it is needed, then for the position. Never rejects. */
  locate(): Promise<LocationResult>;
}

export const LOCATION_TIMEOUT_MS = 15_000;
/** A position this recent is as good as a new one. */
const LOCATION_MAX_AGE_MS = 30_000;

const { PERMISSIONS, RESULTS } = PermissionsAndroid;

/** Exact or approximate: Android 12 and later let the person choose. */
async function requestAndroidPermission(): Promise<boolean> {
  const approximate = PERMISSIONS.ACCESS_COARSE_LOCATION;
  if (await PermissionsAndroid.check(approximate)) {
    return true;
  }
  // Both at once: Android 12 may ignore a request for the exact one alone.
  const answers = await PermissionsAndroid.requestMultiple([
    PERMISSIONS.ACCESS_FINE_LOCATION,
    approximate,
  ]);
  return answers[approximate] === RESULTS.GRANTED;
}

const requestIosPermission = () =>
  new Promise<boolean>(resolve => {
    Geolocation.requestAuthorization(
      () => resolve(true),
      () => resolve(false),
    );
  });

function currentPosition(): Promise<LocationResult> {
  return new Promise(resolve => {
    // Not every provider of Android's keeps to the library's own `timeout`.
    const timer = setTimeout(
      () => resolve({ status: 'unavailable' }),
      LOCATION_TIMEOUT_MS,
    );
    const settle = (result: LocationResult) => {
      clearTimeout(timer);
      resolve(result);
    };
    Geolocation.getCurrentPosition(
      ({ coords: { latitude, longitude } }) =>
        settle({ status: 'located', coordinate: { latitude, longitude } }),
      ({ code, PERMISSION_DENIED }: GeolocationError) =>
        settle({
          status: code === PERMISSION_DENIED ? 'denied' : 'unavailable',
        }),
      {
        enableHighAccuracy: true,
        timeout: LOCATION_TIMEOUT_MS,
        maximumAge: LOCATION_MAX_AGE_MS,
      },
    );
  });
}

/** The adapter over `@react-native-community/geolocation`. */
export function createGeolocationAdapter(): LocationAdapter {
  const android = Platform.OS === 'android';
  let configured = false;
  let askedIos = false;

  async function requestPermission(): Promise<boolean> {
    if (android) {
      return requestAndroidPermission();
    }
    // iOS only reports an answer when it changes, so asking again would wait
    // forever. `getCurrentPosition` knows the latest one.
    if (askedIos) {
      return true;
    }
    const granted = await requestIosPermission();
    askedIos = true;
    return granted;
  }

  return {
    locate: async () => {
      try {
        if (!configured) {
          Geolocation.setRNConfiguration({
            // On Android it would insist on the exact location every time.
            skipPermissionRequests: android,
            authorizationLevel: 'whenInUse',
            // Finds an approximate location too, and works indoors.
            locationProvider: 'playServices',
          });
          configured = true;
        }
        return (await requestPermission())
          ? await currentPosition()
          : { status: 'denied' };
      } catch (error) {
        console.warn('Could not ask for the location', error);
        return { status: 'unavailable' };
      }
    },
  };
}
