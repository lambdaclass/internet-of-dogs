/**
 * The last known pets, saved on the phone, so the app has something to show
 * when it starts without a connection: the device list, each pet's latest fix
 * and its alerts, written about a second after they change and read back on
 * start (`PersistQueryClientProvider` in `App.tsx`).
 *
 * Nothing else is saved: not the rest of the cache (routes, other owners'
 * pets), not why a request failed, and no mutation, whose result may be a
 * collar's one-time token. The data belongs to the session: whatever ends it
 * calls `removeClient` (`./authStore.ts`).
 */

import AsyncStorage from '@react-native-async-storage/async-storage';
import { createAsyncStoragePersister } from '@tanstack/query-async-storage-persister';
import type { Query } from '@tanstack/react-query';
import type {
  PersistedClient,
  Persister,
  PersistQueryClientOptions,
} from '@tanstack/react-query-persist-client';

import { queryKeys } from '../api/queryKeys';

export const QUERY_CACHE_KEY = 'org.internetofdogs.query-cache';

/** Data saved longer ago than this is discarded instead of shown. */
export const QUERY_CACHE_MAX_AGE_MS = 24 * 60 * 60_000;

/**
 * Change it when `Device`, `TelemetryPoint` or `Alert` change shape: what an
 * older version of the app saved is then discarded.
 */
const QUERY_CACHE_VERSION = '1';

/** The part of `AsyncStorage` used here. */
export type CacheStorage = Pick<
  typeof AsyncStorage,
  'getItem' | 'setItem' | 'removeItem'
>;

/**
 * Whether to save a query: the devices, latest fixes and alerts that have
 * loaded. One whose last refetch failed still counts, with what it had: a
 * server that is down must not erase the last known pets.
 */
export function shouldDehydrateQuery({
  queryKey,
  state,
}: Pick<Query, 'queryKey' | 'state'>): boolean {
  const [scope, deviceId, kind] = queryKey;
  return (
    state.data !== undefined &&
    scope === queryKeys.devices[0] &&
    (deviceId === undefined || kind === 'latest' || kind === 'alerts')
  );
}

type SavedQuery = PersistedClient['clientState']['queries'][number];

/** The query as it was when its data loaded, without any later failure. */
const asLoaded = (query: SavedQuery): SavedQuery => ({
  ...query,
  state: {
    ...query.state,
    status: 'success',
    fetchStatus: 'idle',
    error: null,
    errorUpdateCount: 0,
    errorUpdatedAt: 0,
    fetchFailureCount: 0,
    fetchFailureReason: null,
  },
});

/** An empty string when there is nothing to save. */
function serialize(client: PersistedClient): string {
  const { queries } = client.clientState;
  return queries.length === 0
    ? ''
    : JSON.stringify({
        ...client,
        clientState: { mutations: [], queries: queries.map(asLoaded) },
      });
}

const emptyClient = (): PersistedClient => ({
  buster: QUERY_CACHE_VERSION,
  timestamp: Date.now(),
  clientState: { mutations: [], queries: [] },
});

/**
 * `AsyncStorage` here is the library's original storage: iOS leaves it out of
 * backups, like the session token, but not the ones of `createAsyncStorage`.
 */
export function createQueryPersister(
  storage: CacheStorage = AsyncStorage,
): Persister {
  const persister = createAsyncStoragePersister({
    key: QUERY_CACHE_KEY,
    serialize,
    storage: {
      getItem: storage.getItem,
      setItem: (key, value) =>
        value === '' ? storage.removeItem(key) : storage.setItem(key, value),
      removeItem: storage.removeItem,
    },
  });
  return {
    ...persister,
    removeClient: () => {
      // Saves are throttled, and one still waiting would bring the data back
      // after it was removed: this takes its place.
      persister.persistClient(emptyClient());
      return persister.removeClient();
    },
  };
}

/** How `App` saves the query cache with `persister`, and restores it. */
export function persistOptions(
  persister: Persister,
): Omit<PersistQueryClientOptions, 'queryClient'> {
  return {
    persister,
    maxAge: QUERY_CACHE_MAX_AGE_MS,
    buster: QUERY_CACHE_VERSION,
    dehydrateOptions: {
      shouldDehydrateQuery,
      shouldDehydrateMutation: () => false,
    },
  };
}
