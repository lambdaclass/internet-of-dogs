/** The adapter over `@react-native-community/geolocation`, on each system. */

import { PermissionsAndroid, Platform } from 'react-native';

import {
  createGeolocationAdapter,
  LOCATION_TIMEOUT_MS,
} from '../src/api/location';

const native: Record<
  'setRNConfiguration' | 'requestAuthorization' | 'getCurrentPosition',
  jest.Mock
> = jest.requireMock('@react-native-community/geolocation').default;

const LOCATED = {
  status: 'located',
  coordinate: { latitude: -34.6083, longitude: -58.3712 },
};
const failure = (code: number) => ({
  code,
  message: 'Failed',
  PERMISSION_DENIED: 1,
  POSITION_UNAVAILABLE: 2,
  TIMEOUT: 3,
});
const failWith = (code: number) => (_success: unknown, error: Function) =>
  error(failure(code));

const FINE = PermissionsAndroid.PERMISSIONS.ACCESS_FINE_LOCATION;
const COARSE = PermissionsAndroid.PERMISSIONS.ACCESS_COARSE_LOCATION;

beforeEach(() => jest.clearAllMocks());
afterEach(() => {
  jest.useRealTimers();
  jest.restoreAllMocks();
});

it('asks nothing until it is used', () => {
  createGeolocationAdapter();
  expect(native.setRNConfiguration).not.toHaveBeenCalled();
  expect(native.requestAuthorization).not.toHaveBeenCalled();
  expect(native.getCurrentPosition).not.toHaveBeenCalled();
});

describe('iOS', () => {
  it('asks for the permission while the app is in use, then the position', async () => {
    await expect(createGeolocationAdapter().locate()).resolves.toEqual(LOCATED);
    expect(native.setRNConfiguration).toHaveBeenCalledWith(
      expect.objectContaining({
        authorizationLevel: 'whenInUse',
        skipPermissionRequests: false,
      }),
    );
    expect(native.requestAuthorization).toHaveBeenCalledTimes(1);
  });

  it('says so when it is denied', async () => {
    native.requestAuthorization.mockImplementationOnce(failWith(1));
    await expect(createGeolocationAdapter().locate()).resolves.toEqual({
      status: 'denied',
    });
    expect(native.getCurrentPosition).not.toHaveBeenCalled();
  });

  it('does not wait for a second answer, which iOS never gives', async () => {
    const adapter = createGeolocationAdapter();
    native.requestAuthorization.mockImplementationOnce(failWith(1));
    await adapter.locate();

    // Still denied: `getCurrentPosition` says it.
    native.getCurrentPosition.mockImplementationOnce(failWith(1));
    await expect(adapter.locate()).resolves.toEqual({ status: 'denied' });
    // Allowed meanwhile in the system settings.
    await expect(adapter.locate()).resolves.toEqual(LOCATED);
    expect(native.requestAuthorization).toHaveBeenCalledTimes(1);
  });
});

describe('Android', () => {
  const { GRANTED, DENIED, NEVER_ASK_AGAIN } = PermissionsAndroid.RESULTS;

  function android(
    granted: boolean,
    answers: Partial<Record<string, string>> = {},
  ) {
    jest.replaceProperty(Platform, 'OS', 'android');
    const check = jest
      .spyOn(PermissionsAndroid, 'check')
      .mockResolvedValue(granted);
    const request = jest
      .spyOn(PermissionsAndroid, 'requestMultiple')
      .mockResolvedValue(
        answers as Awaited<
          ReturnType<typeof PermissionsAndroid.requestMultiple>
        >,
      );
    return { adapter: createGeolocationAdapter(), check, request };
  }

  it('asks for the exact and the approximate location at once', async () => {
    const { adapter, request } = android(false, {
      [FINE]: GRANTED,
      [COARSE]: GRANTED,
    });
    await expect(adapter.locate()).resolves.toEqual(LOCATED);
    expect(request).toHaveBeenCalledWith([FINE, COARSE]);
    // The library does not ask a second time.
    expect(native.requestAuthorization).not.toHaveBeenCalled();
    expect(native.setRNConfiguration).toHaveBeenCalledWith(
      expect.objectContaining({ skipPermissionRequests: true }),
    );
  });

  it('is content with the approximate one', async () => {
    const { adapter } = android(false, { [FINE]: DENIED, [COARSE]: GRANTED });
    await expect(adapter.locate()).resolves.toEqual(LOCATED);
  });

  it('does not ask again once allowed', async () => {
    const { adapter, request } = android(true);
    await expect(adapter.locate()).resolves.toEqual(LOCATED);
    expect(request).not.toHaveBeenCalled();
  });

  it.each([DENIED, NEVER_ASK_AGAIN])('says so when it is %s', async answer => {
    const { adapter } = android(false, { [FINE]: answer, [COARSE]: answer });
    await expect(adapter.locate()).resolves.toEqual({ status: 'denied' });
    expect(native.getCurrentPosition).not.toHaveBeenCalled();
  });
});

describe('without a position', () => {
  it.each([
    ['is not known', 2],
    ['takes too long', 3],
  ])('it is unavailable when it %s', async (_name, code) => {
    native.getCurrentPosition.mockImplementationOnce(failWith(code));
    await expect(createGeolocationAdapter().locate()).resolves.toEqual({
      status: 'unavailable',
    });
  });

  it('gives up when the library never answers', async () => {
    jest.useFakeTimers();
    native.getCurrentPosition.mockImplementationOnce(() => {});
    const located = createGeolocationAdapter().locate();
    await jest.advanceTimersByTimeAsync(LOCATION_TIMEOUT_MS);
    await expect(located).resolves.toEqual({ status: 'unavailable' });
  });

  it('is unavailable in a build without the native library', async () => {
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    native.setRNConfiguration.mockImplementationOnce(() => {
      throw new Error("doesn't seem to be linked");
    });
    await expect(createGeolocationAdapter().locate()).resolves.toEqual({
      status: 'unavailable',
    });
    expect(warn).toHaveBeenCalledTimes(1);
  });
});
