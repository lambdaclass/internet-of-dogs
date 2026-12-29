/**
 * App services wired to fakes: a scripted `fetch`, in-memory storage of the
 * session and the saved queries, a scripted system browser, a phone with (or,
 * by default, without) push notifications, a fake location, photo library and
 * network, fake WebSockets and `AppState`.
 */

import { QueryClient } from '@tanstack/react-query';

import { createApiClient } from '../src/api/client';
import type { ConnectivityAdapter } from '../src/api/connectivity';
import type { LocationAdapter, LocationResult } from '../src/api/location';
import type {
  PhotoPickerAdapter,
  PhotoPickerResult,
  PhotoSource,
} from '../src/api/photoPicker';
import {
  unavailablePush,
  type PushAdapter,
  type PushChannel,
  type PushPermission,
} from '../src/api/pushNotifications';
import type { SessionStorage } from '../src/api/sessionStorage';
import { LiveSocketClient } from '../src/api/ws';
import type { Owner, SessionResponse } from '../src/domain/types';
import { createAppServices } from '../src/services';
import type { AuthBrowser, AuthBrowserResult } from '../src/state/authStore';
import { shouldRetry } from '../src/state/queryClient';
import type { CacheStorage } from '../src/state/queryPersister';
import { FakeAppState, fakeSockets } from './fakeWebSocket';
import { routedFetch, type Reply } from './fetch';

export const BASE_URL = 'http://10.0.2.2:8080';
export const TOKEN = `pts_${'1a'.repeat(32)}`;
export const OTHER_TOKEN = `pts_${'2b'.repeat(32)}`;
export const MOBILE_CODE = `ptm_${'3c'.repeat(32)}`;
/** The verifier and S256 challenge of RFC 7636, Appendix B. */
export const CODE_VERIFIER = 'dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk';
export const CODE_CHALLENGE = 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM';

export const OWNER: Owner = {
  id: '5c1d7a7e-2b9f-4d55-9f43-0f8c2a6d9e11',
  email: 'ana@example.com',
  display_name: 'Ana',
  community_handle: null,
  role: 'owner',
  created_at: '2026-12-22T10:00:00.000Z',
};

export function session(
  token: string = TOKEN,
  owner: Owner = OWNER,
): SessionResponse {
  return { owner, session_token: token };
}

export class MemoryStorage implements SessionStorage {
  token: string | null;
  saves: string[] = [];
  clears = 0;
  failSave = false;

  constructor(token: string | null = null) {
    this.token = token;
  }

  loadToken = jest.fn(async () => this.token);

  saveToken = jest.fn(async (token: string) => {
    if (this.failSave) {
      throw new Error('Keychain unavailable');
    }
    this.saves.push(token);
    this.token = token;
  });

  clearToken = jest.fn(async () => {
    this.clears += 1;
    this.token = null;
  });

  pushTokenId: string | null = null;

  loadPushTokenId = jest.fn(async () => this.pushTokenId);

  savePushTokenId = jest.fn(async (id: string) => {
    if (this.failSave) {
      throw new Error('Keychain unavailable');
    }
    this.pushTokenId = id;
  });

  clearPushTokenId = jest.fn(async () => {
    this.pushTokenId = null;
  });
}

/** `AsyncStorage`; pass the same one again to start the app a second time. */
export class MemoryCacheStorage implements CacheStorage {
  readonly items = new Map<string, string>();

  getItem = jest.fn(async (key: string) => this.items.get(key) ?? null);

  setItem = jest.fn(async (key: string, value: string) => {
    this.items.set(key, value);
  });

  removeItem = jest.fn(async (key: string) => {
    this.items.delete(key);
  });
}

/** Where the person is, once they let the app know. */
export const ME_AT = { latitude: -34.6083, longitude: -58.3712 };

/** A phone that answers `result` when asked where it is. */
export class FakeLocation implements LocationAdapter {
  result: LocationResult = { status: 'located', coordinate: ME_AT };

  locate = jest.fn(async () => this.result);
}

/** A person who closes the picker, unless `result` says what they chose. */
export class FakePhotoPicker implements PhotoPickerAdapter {
  result: PhotoPickerResult = { status: 'cancelled' };

  pick = jest.fn(async (_source: PhotoSource, _limit: number) => this.result);
}

export const PUSH_TOKEN = 'ExponentPushToken[abc123]';

/** A phone whose person answers `answer` when asked for the permission. */
export class FakePush implements PushAdapter {
  available = true;
  permission: PushPermission = 'undetermined';
  answer: PushPermission = 'granted';
  channels: PushChannel[] = [];
  /** The `data` of the notification that launched the app. */
  launchedBy: unknown;
  private readonly listeners = new Set<(data: unknown) => void>();

  constructor(
    overrides: Partial<Pick<FakePush, 'answer' | 'permission'>> = {},
  ) {
    Object.assign(this, overrides);
  }

  isAvailable = jest.fn(async () => this.available);

  createChannel = jest.fn(async (channel: PushChannel) => {
    this.channels.push(channel);
  });

  getPermission = jest.fn(async () => this.permission);

  requestPermission = jest.fn(async () => {
    this.permission = this.answer;
    return this.permission;
  });

  getToken = jest.fn(async () => PUSH_TOKEN);

  onTap = (listener: (data: unknown) => void) => {
    this.listeners.add(listener);
    if (this.launchedBy !== undefined) {
      listener(this.launchedBy);
    }
    return () => {
      this.listeners.delete(listener);
    };
  };

  /** The person taps a notification with this `data`. */
  tap(data: unknown): void {
    for (const listener of [...this.listeners]) {
      listener(data);
    }
  }
}

/** A phone that reports nothing until its network changes. */
export class FakeNetwork implements ConnectivityAdapter {
  private readonly listeners = new Set<() => void>();

  onNetworkChange(listener: () => void) {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  get listenerCount(): number {
    return this.listeners.size;
  }

  change(): void {
    for (const listener of [...this.listeners]) {
      listener();
    }
  }
}

export function fakeBrowser(
  ...results: (AuthBrowserResult | Error)[]
): AuthBrowser & {
  openAuth: jest.Mock<Promise<AuthBrowserResult>, [string, string]>;
  isAvailable: jest.Mock<Promise<boolean>, []>;
} {
  const queue = [...results];
  return {
    isAvailable: jest.fn(async () => true),
    openAuth: jest.fn(async (_url: string, _redirectUrl: string) => {
      const next: AuthBrowserResult | Error = queue.shift() ?? {
        type: 'cancel',
      };
      if (next instanceof Error) {
        throw next;
      }
      return next;
    }),
  };
}

export interface TestServiceOptions {
  /** `"METHOD /path"` -> answers (see `routedFetch`). */
  routes?: Record<string, Reply | Reply[]>;
  storedToken?: string | null;
  /** Defaults to an empty one. */
  cacheStorage?: MemoryCacheStorage;
  browser?: AuthBrowser;
  /** Defaults to a build without push notifications. */
  pushAdapter?: PushAdapter;
}

export function createTestServices(options: TestServiceOptions = {}) {
  const fetch = routedFetch(options.routes);
  const client = createApiClient({
    baseUrl: BASE_URL,
    fetchImpl: fetch.fetchImpl,
  });
  const storage = new MemoryStorage(options.storedToken ?? null);
  const cacheStorage = options.cacheStorage ?? new MemoryCacheStorage();
  const browser = options.browser ?? fakeBrowser();
  const location = new FakeLocation();
  const photoPicker = new FakePhotoPicker();
  const sockets = fakeSockets();
  const reportsSockets = fakeSockets();
  const appState = new FakeAppState();
  const network = new FakeNetwork();
  const liveSocket = new LiveSocketClient({
    url: 'ws://10.0.2.2:8080/api/v1/ws',
    createSocket: sockets.createSocket,
    appState,
    heartbeatIntervalMs: 0,
    random: () => 0,
  });
  const reportsSocket = new LiveSocketClient({
    url: 'ws://10.0.2.2:8080/api/v1/community/ws',
    createSocket: reportsSockets.createSocket,
    appState,
    heartbeatIntervalMs: 0,
    random: () => 0,
  });
  const queryClient = new QueryClient({
    defaultOptions: {
      // No retry delays in tests; the retry policy itself is unit-tested.
      queries: {
        retry: (count, error) => count < 1 && shouldRetry(count, error),
        retryDelay: 0,
        gcTime: Infinity,
      },
      // Its timer would keep Jest running for minutes after the last test.
      mutations: { gcTime: Infinity, networkMode: 'always' },
    },
  });
  const services = createAppServices({
    client,
    queryClient,
    storage,
    cacheStorage,
    browser,
    // Whatever `EXPO_PROJECT_ID` Jest was started with.
    pushAdapter: options.pushAdapter ?? unavailablePush,
    location,
    photoPicker,
    liveSocket,
    reportsSocket,
    connectivityAdapter: network,
    appState,
  });
  return {
    services,
    fetch,
    storage,
    cacheStorage,
    browser,
    location,
    photoPicker,
    sockets,
    /** Of the public Lost & Found feed. */
    reportsSockets,
    appState,
    network,
  };
}
