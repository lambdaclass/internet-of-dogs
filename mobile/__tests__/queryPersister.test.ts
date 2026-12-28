/** What is saved on the phone, for how long, and that signing out erases it. */

import { QueryClient } from '@tanstack/react-query';
import {
  persistQueryClientRestore,
  persistQueryClientSave,
} from '@tanstack/react-query-persist-client';

import { ApiError } from '../src/api/client';
import { queryKeys } from '../src/api/queryKeys';
import {
  createQueryPersister,
  persistOptions,
  QUERY_CACHE_KEY,
  QUERY_CACHE_MAX_AGE_MS,
} from '../src/state/queryPersister';
import {
  alert,
  communityPet,
  device,
  DEVICE_TOKEN,
  deviceConfig,
  fix,
  LUNA,
  REX,
} from '../test-utils/fixtures';
import { MemoryCacheStorage } from '../test-utils/services';

const NOW = Date.parse('2026-12-28T12:00:00Z');
const DEVICES = { devices: [device(LUNA, 'Luna'), device(REX, 'Rex')] };
const FIX = fix(LUNA, { recorded_at: '2026-12-28T11:58:00Z' });
const ALERTS = { device_id: LUNA, alerts: [alert('a1', LUNA)] };

beforeEach(() => jest.useFakeTimers({ now: NOW }));
afterEach(() => {
  jest.useRealTimers();
  jest.restoreAllMocks();
});

const newClient = () =>
  new QueryClient({
    defaultOptions: {
      queries: { gcTime: Infinity, retry: false },
      mutations: { gcTime: Infinity },
    },
  });

/** One run of the app over `storage`. */
function run(storage = new MemoryCacheStorage()) {
  const queryClient = newClient();
  const persister = createQueryPersister(storage);
  const options = { ...persistOptions(persister), queryClient };
  return {
    storage,
    queryClient,
    persister,
    save: () => persistQueryClientSave(options),
    restore: () => persistQueryClientRestore(options),
    saved: () => storage.items.get(QUERY_CACHE_KEY),
  };
}

function loadPets(queryClient: QueryClient) {
  queryClient.setQueryData(queryKeys.devices, DEVICES);
  queryClient.setQueryData(queryKeys.latestTelemetry(LUNA), FIX);
  // Rex has not sent a fix yet: that is an answer too.
  queryClient.setQueryData(queryKeys.latestTelemetry(REX), null);
  queryClient.setQueryData(queryKeys.alerts(LUNA, 50), ALERTS);
}

const keysOf = (queryClient: QueryClient) =>
  queryClient
    .getQueryCache()
    .getAll()
    .map(({ queryKey }) => queryKey);

it('brings back the devices, latest fixes and alerts after a restart', async () => {
  const first = run();
  loadPets(first.queryClient);
  await first.save();

  const second = run(first.storage);
  await second.restore();
  const { queryClient } = second;
  expect(queryClient.getQueryData(queryKeys.devices)).toEqual(DEVICES);
  expect(queryClient.getQueryData(queryKeys.latestTelemetry(LUNA))).toEqual(
    FIX,
  );
  expect(queryClient.getQueryData(queryKeys.latestTelemetry(REX))).toBeNull();
  expect(queryClient.getQueryData(queryKeys.alerts(LUNA, 50))).toEqual(ALERTS);
  // With their age, so they are fetched again once there is a connection.
  expect(queryClient.getQueryState(queryKeys.devices)?.dataUpdatedAt).toBe(NOW);
});

it('saves nothing else', async () => {
  const { queryClient, save, saved, storage } = run();
  queryClient.setQueryData(queryKeys.devices, DEVICES);
  for (const key of [
    queryKeys.device(LUNA),
    queryKeys.deviceConfig(LUNA),
    queryKeys.history(LUNA),
    queryKeys.safeZones(LUNA),
    queryKeys.providers,
    queryKeys.communityPets({ lost_only: false, areas: [] }),
    queryKeys.communityReport('r1'),
  ]) {
    queryClient.setQueryData(key, {
      config: deviceConfig(LUNA),
      pets: [communityPet('toby', 'Toby')],
    });
  }
  await save();

  expect(saved()).not.toContain('Toby');
  const restored = run(storage);
  await restored.restore();
  expect(keysOf(restored.queryClient)).toEqual([queryKeys.devices]);
});

it("never saves a collar's one-time token", async () => {
  const { queryClient, save, saved } = run();
  loadPets(queryClient);
  // Registering a collar answers with it; the result stays in the mutation.
  const register = queryClient.getMutationCache().build(queryClient, {
    mutationFn: async () => ({ token: DEVICE_TOKEN }),
  });
  await register.execute(undefined);
  await save();
  expect(saved()).toContain('Luna');
  expect(saved()).not.toContain('ptk_');
  expect(JSON.parse(saved() ?? '').clientState.mutations).toEqual([]);
});

it('a failed refetch keeps the last data, without the error', async () => {
  const { queryClient, save, saved, storage } = run();
  loadPets(queryClient);
  const failure = new ApiError({
    kind: 'http',
    status: 502,
    method: 'GET',
    path: '/api/v1/devices',
    message: 'Bad gateway',
    body: { error: 'upstream-7f3' },
  });
  const failing = (queryKey: readonly unknown[]) =>
    queryClient
      .fetchQuery({ queryKey, queryFn: () => Promise.reject(failure) })
      .catch(() => {});
  await failing(queryKeys.devices);
  // Never loaded: there is nothing to keep of it.
  await failing(queryKeys.alerts(REX, 50));
  expect(queryClient.getQueryState(queryKeys.devices)?.status).toBe('error');
  await save();
  expect(saved()).not.toContain('upstream-7f3');

  const restored = run(storage);
  await restored.restore();
  expect(restored.queryClient.getQueryState(queryKeys.devices)).toMatchObject({
    data: DEVICES,
    status: 'success',
    error: null,
    fetchFailureReason: null,
  });
  expect(keysOf(restored.queryClient)).not.toContainEqual(
    queryKeys.alerts(REX, 50),
  );
});

it('discards what was saved more than a day ago', async () => {
  const first = run();
  loadPets(first.queryClient);
  await first.save();

  jest.setSystemTime(NOW + QUERY_CACHE_MAX_AGE_MS);
  const nextDay = run(first.storage);
  await nextDay.restore();
  expect(keysOf(nextDay.queryClient)).toHaveLength(4);

  jest.setSystemTime(NOW + QUERY_CACHE_MAX_AGE_MS + 1);
  const later = run(first.storage);
  await later.restore();
  expect(keysOf(later.queryClient)).toEqual([]);
  expect(later.storage.items.size).toBe(0);
});

it('discards what another version of the app saved', async () => {
  const first = run();
  loadPets(first.queryClient);
  await first.save();
  const saved = JSON.parse(first.saved() ?? '');
  first.storage.items.set(
    QUERY_CACHE_KEY,
    JSON.stringify({ ...saved, buster: 'older' }),
  );

  const second = run(first.storage);
  await second.restore();
  expect(keysOf(second.queryClient)).toEqual([]);
  expect(second.storage.items.size).toBe(0);
});

describe('removeClient', () => {
  it('also drops a save that was waiting its turn', async () => {
    const { queryClient, persister, save, storage } = run();
    loadPets(queryClient);
    await save();
    // Within a second of the first one, so this one waits.
    save();
    await persister.removeClient();
    expect(storage.items.size).toBe(0);

    await jest.advanceTimersByTimeAsync(5_000);
    expect(storage.items.size).toBe(0);
    expect(storage.setItem).toHaveBeenCalledTimes(1);
  });

  it('leaves room for the next owner', async () => {
    const { queryClient, persister, save, saved } = run();
    loadPets(queryClient);
    await save();
    await persister.removeClient();
    queryClient.clear();

    queryClient.setQueryData(queryKeys.devices, {
      devices: [device(REX, 'Kira')],
    });
    save();
    await jest.advanceTimersByTimeAsync(5_000);
    expect(saved()).toContain('Kira');
    expect(saved()).not.toContain('Luna');
  });
});

it('leaves nothing on the phone once there is nothing to save', async () => {
  const { queryClient, save, storage } = run();
  loadPets(queryClient);
  await save();
  expect(storage.items.size).toBe(1);

  queryClient.removeQueries({ queryKey: queryKeys.devices });
  save();
  await jest.advanceTimersByTimeAsync(5_000);
  expect(storage.items.size).toBe(0);
});

it('uses AsyncStorage unless given another storage', async () => {
  const AsyncStorage = jest.requireMock(
    '@react-native-async-storage/async-storage',
  ).default;
  const queryClient = newClient();
  loadPets(queryClient);
  const persister = createQueryPersister();
  await persistQueryClientSave({ ...persistOptions(persister), queryClient });
  expect(await AsyncStorage.getItem(QUERY_CACHE_KEY)).toContain('Luna');
  await persister.removeClient();
  expect(await AsyncStorage.getItem(QUERY_CACHE_KEY)).toBeNull();
});
