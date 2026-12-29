/**
 * The app's long-lived services, created once and shared through React
 * context: the API client and endpoints, the query cache, the session and
 * map stores, push notifications, the phone's location and photos, the
 * live-updates sockets and whether the server can be reached. Tests build their own with
 * fakes (`createAppServices`) and pass them to `<App services={...} />`.
 */

import * as Notifications from 'expo-notifications';
import React, { createContext, useContext, type ReactNode } from 'react';
import { AppState, Platform } from 'react-native';
import InAppBrowser from 'react-native-inappbrowser-reborn';
import type { QueryClient } from '@tanstack/react-query';
import type { Persister } from '@tanstack/react-query-persist-client';

import { apiClient, type ApiClient } from './api/client';
import {
  createConnectivity,
  netInfoAdapter,
  type Connectivity,
  type ConnectivityAdapter,
} from './api/connectivity';
import { createApi, type Api } from './api/endpoints';
import { createExpoPushAdapter } from './api/expoPushAdapter';
import { createGeolocationAdapter, type LocationAdapter } from './api/location';
import {
  createPhotoPickerAdapter,
  type PhotoPickerAdapter,
} from './api/photoPicker';
import {
  createPushNotifications,
  unavailablePush,
  type PushAdapter,
  type PushNotifications,
} from './api/pushNotifications';
import {
  sessionStorage as keychainSessionStorage,
  type SessionStorage,
} from './api/sessionStorage';
import { LiveSocketClient, reportsFeedUrl, type AppStateLike } from './api/ws';
import { config } from './config';
import { PUSH_DEVICE_LABEL_MAX_LENGTH } from './domain/limits';
import {
  createAuthStore,
  type AuthBrowser,
  type AuthStore,
} from './state/authStore';
import { createMapStore, type MapStore } from './state/mapStore';
import { createQueryClient } from './state/queryClient';
import {
  createQueryPersister,
  type CacheStorage,
} from './state/queryPersister';

export interface AppServices {
  client: ApiClient;
  api: Api;
  queryClient: QueryClient;
  /** Keeps the last known pets on the phone, for as long as the session. */
  queryPersister: Persister;
  authStore: AuthStore;
  mapStore: MapStore;
  push: PushNotifications;
  location: LocationAdapter;
  photoPicker: PhotoPickerAdapter;
  liveSocket: LiveSocketClient;
  /** The public Lost & Found feed, connected while the community map is open. */
  reportsSocket: LiveSocketClient;
  connectivity: Connectivity;
  /** The `AppState` that drives TanStack Query's focus manager. */
  appState: AppStateLike;
}

export interface AppServiceOverrides {
  client?: ApiClient;
  queryClient?: QueryClient;
  storage?: SessionStorage;
  cacheStorage?: CacheStorage;
  browser?: AuthBrowser;
  pushAdapter?: PushAdapter;
  location?: LocationAdapter;
  photoPicker?: PhotoPickerAdapter;
  liveSocket?: LiveSocketClient;
  reportsSocket?: LiveSocketClient;
  connectivityAdapter?: ConnectivityAdapter;
  appState?: AppServices['appState'];
}

/** The system browser sign-in, as the auth store needs it. */
const systemBrowser: AuthBrowser = {
  isAvailable: () => InAppBrowser.isAvailable(),
  openAuth: (url, redirectUrl) =>
    InAppBrowser.openAuth(url, redirectUrl, {
      // iOS: share Safari's cookies, so an existing Google or Apple
      // sign-in is reused (ASWebAuthenticationSession asks first).
      ephemeralWebSession: false,
      // Android: Chrome Custom Tabs.
      showTitle: true,
      enableUrlBarHiding: true,
      enableDefaultShare: false,
    }),
};

/**
 * The phone's push notifications, in builds with an `EXPO_PROJECT_ID`.
 *
 * `setNotificationHandler` is not called on purpose: by default
 * `expo-notifications` also shows the ones that arrive while the app is open,
 * with a banner and a sound, as an alert about a pet should be.
 */
const systemPush: PushAdapter =
  config.expoProjectId === null
    ? unavailablePush
    : createExpoPushAdapter(Notifications, { projectId: config.expoProjectId });

/** `Google Pixel 9`, `iPhone`: which phone a push token belongs to. */
function deviceLabel(): string {
  const label =
    Platform.OS === 'android'
      ? `${Platform.constants.Manufacturer} ${Platform.constants.Model}`
      : Platform.OS === 'ios' && Platform.isPad
      ? 'iPad'
      : 'iPhone';
  return label.slice(0, PUSH_DEVICE_LABEL_MAX_LENGTH);
}

export function createAppServices(
  overrides: AppServiceOverrides = {},
): AppServices {
  const client = overrides.client ?? apiClient;
  const api = createApi(client);
  const storage = overrides.storage ?? keychainSessionStorage;
  const queryPersister = createQueryPersister(overrides.cacheStorage);
  const push = createPushNotifications({
    adapter: overrides.pushAdapter ?? systemPush,
    api,
    storage,
    platform: Platform.OS === 'android' ? 'android' : 'ios',
    deviceLabel: deviceLabel(),
  });
  const liveSocket = overrides.liveSocket ?? new LiveSocketClient();
  const appState = overrides.appState ?? AppState;
  return {
    client,
    api,
    queryClient: overrides.queryClient ?? createQueryClient(),
    queryPersister,
    authStore: createAuthStore({
      client,
      api,
      storage,
      browser: overrides.browser ?? systemBrowser,
      push,
      queryPersister,
    }),
    mapStore: createMapStore(),
    push,
    location: overrides.location ?? createGeolocationAdapter(),
    photoPicker: overrides.photoPicker ?? createPhotoPickerAdapter(),
    liveSocket,
    reportsSocket:
      overrides.reportsSocket ??
      new LiveSocketClient({ url: reportsFeedUrl() }),
    connectivity: createConnectivity({
      adapter: overrides.connectivityAdapter ?? netInfoAdapter,
      client,
      api,
      liveSocket,
      appState,
    }),
    appState,
  };
}

let shared: AppServices | undefined;

/** The app-wide services (created on first use). */
export function getAppServices(): AppServices {
  shared ??= createAppServices();
  return shared;
}

const ServicesContext = createContext<AppServices | null>(null);

export function ServicesProvider({
  services,
  children,
}: {
  services: AppServices;
  children: ReactNode;
}) {
  return (
    <ServicesContext.Provider value={services}>
      {children}
    </ServicesContext.Provider>
  );
}

export function useServices(): AppServices {
  const services = useContext(ServicesContext);
  if (services === null) {
    throw new Error('useServices must be used inside <ServicesProvider>');
  }
  return services;
}
