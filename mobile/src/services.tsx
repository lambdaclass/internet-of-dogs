/**
 * The app's long-lived services, created once and shared through React
 * context: the API client and endpoints, the query cache, the session and
 * map stores and the live-updates socket. Tests build their own with fakes
 * (`createAppServices`) and pass them to `<App services={...} />`.
 */

import React, { createContext, useContext, type ReactNode } from 'react';
import { AppState } from 'react-native';
import InAppBrowser from 'react-native-inappbrowser-reborn';
import type { QueryClient } from '@tanstack/react-query';

import { apiClient, type ApiClient } from './api/client';
import { createApi, type Api } from './api/endpoints';
import {
  sessionStorage as keychainSessionStorage,
  type SessionStorage,
} from './api/sessionStorage';
import { LiveSocketClient, type AppStateLike } from './api/ws';
import {
  createAuthStore,
  type AuthBrowser,
  type AuthStore,
} from './state/authStore';
import { createMapStore, type MapStore } from './state/mapStore';
import { createQueryClient } from './state/queryClient';

export interface AppServices {
  client: ApiClient;
  api: Api;
  queryClient: QueryClient;
  authStore: AuthStore;
  mapStore: MapStore;
  liveSocket: LiveSocketClient;
  /** The `AppState` that drives TanStack Query's focus manager. */
  appState: AppStateLike;
}

export interface AppServiceOverrides {
  client?: ApiClient;
  queryClient?: QueryClient;
  storage?: SessionStorage;
  browser?: AuthBrowser;
  liveSocket?: LiveSocketClient;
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

export function createAppServices(
  overrides: AppServiceOverrides = {},
): AppServices {
  const client = overrides.client ?? apiClient;
  const api = createApi(client);
  return {
    client,
    api,
    queryClient: overrides.queryClient ?? createQueryClient(),
    authStore: createAuthStore({
      client,
      api,
      storage: overrides.storage ?? keychainSessionStorage,
      browser: overrides.browser ?? systemBrowser,
    }),
    mapStore: createMapStore(),
    liveSocket: overrides.liveSocket ?? new LiveSocketClient(),
    appState: overrides.appState ?? AppState,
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
