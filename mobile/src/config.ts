/**
 * Build-time configuration.
 *
 * `API_BASE_URL`, `WS_BASE_URL`, `GOOGLE_MAPS_API_KEY` and `EXPO_PROJECT_ID`
 * are read from the environment of the Metro bundler (or Jest) and inlined
 * into the bundle by `babel-plugin-transform-inline-environment-variables`
 * (allow-listed in `babel.config.js`, so no other variable can leak into the
 * app). Metro caches transformed files: restart it with
 * `npm start -- --reset-cache` after changing them.
 *
 * Without `API_BASE_URL`, debug builds talk to a backend on the developer's
 * machine (`docker compose up` in `backend/`, port 8080):
 * - iOS Simulator shares the Mac's network, so `localhost` works;
 * - Android Emulator reaches the host loopback through `10.0.2.2`.
 * A physical device needs `API_BASE_URL` pointing at the Mac's LAN address
 * (or an HTTPS deployment).
 */

import { Platform } from 'react-native';

/** The backend's default `API_PORT` (`backend/docker-compose.yml`). */
export const DEFAULT_API_PORT = 8080;

export const DEV_API_BASE_URLS = {
  ios: `http://localhost:${DEFAULT_API_PORT}`,
  android: `http://10.0.2.2:${DEFAULT_API_PORT}`,
} as const;

/** The environment variables the app reads. Blank values count as unset. */
export interface ConfigEnv {
  API_BASE_URL?: string;
  WS_BASE_URL?: string;
  GOOGLE_MAPS_API_KEY?: string;
  EXPO_PROJECT_ID?: string;
}

export interface AppConfig {
  /** Origin of the REST API, without a trailing slash, e.g. `https://api.example.com`. */
  apiBaseUrl: string;
  /** Origin of the WebSocket routes (`/api/v1/ws`), `ws://` or `wss://`, no trailing slash. */
  wsBaseUrl: string;
  /** Optional Google Maps key (Android maps; iOS uses Apple Maps). `null` when unset. */
  googleMapsApiKey: string | null;
  /**
   * The EAS project that holds the push credentials, a UUID. `null` when
   * unset: the build has no push notifications.
   */
  expoProjectId: string | null;
  /** Whether `apiBaseUrl` came from `API_BASE_URL` or the per-platform dev default. */
  apiBaseUrlSource: 'env' | 'default';
}

/** The dev backend URL for a platform: Android Emulator, else iOS Simulator. */
export function defaultApiBaseUrl(os: string): string {
  return os === 'android' ? DEV_API_BASE_URLS.android : DEV_API_BASE_URLS.ios;
}

/** `http(s)://host[:port][/prefix]` to the matching `ws(s)://` URL. */
export function toWsBaseUrl(httpBaseUrl: string): string {
  const match = /^(https?):\/\/(.*)$/i.exec(httpBaseUrl);
  if (!match) {
    throw new Error(`Cannot derive a WebSocket URL from "${httpBaseUrl}"`);
  }
  const [, scheme = '', rest = ''] = match;
  return `${scheme.toLowerCase() === 'https' ? 'wss' : 'ws'}://${rest}`;
}

function blankToUndefined(value: string | undefined): string | undefined {
  const trimmed = value?.trim();
  return trimmed ? trimmed : undefined;
}

/**
 * Check that `raw` is an absolute URL with one of `schemes`, a host, and no
 * query or fragment, and drop trailing slashes. Throws on anything else:
 * a misconfigured build should fail at startup, not on the first request.
 */
function normalizeBaseUrl(
  raw: string,
  name: string,
  schemes: readonly string[],
): string {
  const url = raw.replace(/\/+$/, '');
  const match = /^([a-z][a-z0-9+.-]*):\/\/([^/?#\s]+)([^?#\s]*)$/i.exec(url);
  const scheme = match?.[1]?.toLowerCase();
  if (scheme === undefined || !schemes.includes(scheme)) {
    throw new Error(
      `${name} must be an absolute ${schemes.join(
        '/',
      )} URL without query or fragment, got "${raw}"`,
    );
  }
  return url;
}

const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * The id of an EAS project. Throws on anything else, such as the project's
 * name: Expo would refuse it only when the phone asks for its push token.
 */
function checkExpoProjectId(raw: string): string {
  if (!UUID_PATTERN.test(raw)) {
    throw new Error(
      `EXPO_PROJECT_ID must be the UUID of an EAS project, got "${raw}"`,
    );
  }
  return raw;
}

/** Resolve the configuration for `os` (`Platform.OS`) from `env`. */
export function resolveConfig(env: ConfigEnv, os: string): AppConfig {
  const apiFromEnv = blankToUndefined(env.API_BASE_URL);
  const apiBaseUrl =
    apiFromEnv === undefined
      ? defaultApiBaseUrl(os)
      : normalizeBaseUrl(apiFromEnv, 'API_BASE_URL', ['http', 'https']);

  const wsFromEnv = blankToUndefined(env.WS_BASE_URL);
  const wsBaseUrl =
    wsFromEnv === undefined
      ? toWsBaseUrl(apiBaseUrl)
      : normalizeBaseUrl(wsFromEnv, 'WS_BASE_URL', ['ws', 'wss']);

  const expoProjectId = blankToUndefined(env.EXPO_PROJECT_ID);

  return {
    apiBaseUrl,
    wsBaseUrl,
    googleMapsApiKey: blankToUndefined(env.GOOGLE_MAPS_API_KEY) ?? null,
    expoProjectId:
      expoProjectId === undefined ? null : checkExpoProjectId(expoProjectId),
    apiBaseUrlSource: apiFromEnv === undefined ? 'default' : 'env',
  };
}

// There is no `process.env` at runtime: Babel replaces each literal
// `process.env.NAME` below with its build-time value, so keep them literal.
// Declared here (not globally) so the app never relies on Node's `process`.
declare const process: { readonly env: Readonly<ConfigEnv> };

export const config: AppConfig = resolveConfig(
  {
    API_BASE_URL: process.env.API_BASE_URL,
    WS_BASE_URL: process.env.WS_BASE_URL,
    GOOGLE_MAPS_API_KEY: process.env.GOOGLE_MAPS_API_KEY,
    EXPO_PROJECT_ID: process.env.EXPO_PROJECT_ID,
  },
  Platform.OS,
);
